//! Portable mode's credential redirect (PhoeCord Portable, M8), as import-table hooks on the
//! client's own exe.
//!
//! * **M8, sign-in only in the folder.** Phoenix keeps its token in Windows Credential Manager,
//!   generic credentials whose target contains `com.discord.libdiscord.storage`. `CredReadW`,
//!   `CredWriteW`, `CredDeleteW` and `CredFree` (advapi32; the client imports no `CredEnumerateW`)
//!   are redirected for such targets to `<root>\data\phoecord\credentials.bin`
//!   ([`crate::portable_store`]); any other target goes to the real function untouched. The real
//!   store is never read or written for ours.
//!
//! Why the import table and not inline detours: the client calls these through its own IAT
//! (checked on 2.0.101321), a slot write is atomic and needs no thread suspension, only the
//! client's calls are affected, and `advapi32!Cred*` are forwarders into `sechost` whose first
//! bytes are not worth relocating. Installed from `DllMain`, before the client's code runs
//! (imports are snapped by then); only with `PHOECORD_PORTABLE_ROOT` set, otherwise no hook at
//! all.

#[cfg(all(windows, target_arch = "x86_64"))]
pub use imp::*;

#[cfg(all(windows, target_arch = "x86_64"))]
mod imp {
    use crate::portable_store::{self as store, Attribute, Credential, Store};
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock, PoisonError};
    use windows_sys::Win32::Foundation::SetLastError;
    use windows_sys::Win32::Security::Credentials::{CREDENTIAL_ATTRIBUTEW, CREDENTIALW};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    use windows_sys::core::BOOL;

    /// `ERROR_GEN_FAILURE`, for a store that could not be written.
    const ERROR_GEN_FAILURE: u32 = 31;

    type ReadFn = unsafe extern "system" fn(*const u16, u32, u32, *mut *mut CREDENTIALW) -> BOOL;
    type WriteFn = unsafe extern "system" fn(*const CREDENTIALW, u32) -> BOOL;
    type DeleteFn = unsafe extern "system" fn(*const u16, u32, u32) -> BOOL;
    type FreeFn = unsafe extern "system" fn(*const c_void);

    static ORIG_READ: AtomicUsize = AtomicUsize::new(0);
    static ORIG_WRITE: AtomicUsize = AtomicUsize::new(0);
    static ORIG_DELETE: AtomicUsize = AtomicUsize::new(0);
    static ORIG_FREE: AtomicUsize = AtomicUsize::new(0);
    static CREDS_ON: AtomicBool = AtomicBool::new(false);
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    /// Serialises read-modify-write of the file.
    static FILE_LOCK: Mutex<()> = Mutex::new(());
    /// The `CREDENTIALW` blocks handed out, by address, so `CredFree` knows them.
    static HANDED_OUT: Mutex<Option<HashMap<usize, Vec<u64>>>> = Mutex::new(None);

    /// Installs the hooks when this is a portable launch. Called from `DllMain`: no logging here,
    /// [`report`] says it later from the worker.
    pub fn early_install() {
        let Some(root) = std::env::var_os(phoecord_core::portable::ENV_ROOT) else {
            return;
        };
        if root.is_empty() {
            return;
        }
        let _ = ROOT.set(PathBuf::from(root));
        let _ = std::panic::catch_unwind(install);
    }

    /// One line per active redirect, for the worker's log.
    pub fn report(log: &crate::log::Logger) {
        if CREDS_ON.load(Ordering::Relaxed)
            && let Some(root) = ROOT.get()
        {
            log.log(&format!(
                "portable: credentials kept in {}",
                store::store_path(root).display()
            ));
        }
    }

    fn install() {
        // SAFETY: a null module name returns the host exe's base, mapped for the life of the
        // process; its first page holds the PE headers and `SizeOfImage` bytes are mapped.
        let (base, image) = unsafe {
            let base = GetModuleHandleW(std::ptr::null()) as *const u8;
            if base.is_null() {
                return;
            }
            let Ok(size) = crate::pe::Pe::image_size(std::slice::from_raw_parts(base, 0x1000))
            else {
                return;
            };
            (base, std::slice::from_raw_parts(base, size))
        };
        let slot = |dll, func| crate::iat::import_slot(image, dll, func);
        // The credential calls go in together or not at all: a half redirect would write a token
        // that `CredFree` or a read then looks for in the wrong place.
        if let (Some(r), Some(w), Some(d), Some(f)) = (
            slot("advapi32.dll", "CredReadW"),
            slot("advapi32.dll", "CredWriteW"),
            slot("advapi32.dll", "CredDeleteW"),
            slot("advapi32.dll", "CredFree"),
        ) {
            // SAFETY: each slot is the IAT entry of that very function in the host exe (found by
            // name), and each hook has the function's exact signature and calling convention.
            unsafe {
                ORIG_READ.store(
                    patch(base, r, cred_read as *const () as usize),
                    Ordering::SeqCst,
                );
                ORIG_WRITE.store(
                    patch(base, w, cred_write as *const () as usize),
                    Ordering::SeqCst,
                );
                ORIG_DELETE.store(
                    patch(base, d, cred_delete as *const () as usize),
                    Ordering::SeqCst,
                );
                ORIG_FREE.store(
                    patch(base, f, cred_free as *const () as usize),
                    Ordering::SeqCst,
                );
            }
            CREDS_ON.store(true, Ordering::SeqCst);
        }
    }

    /// Writes `new` into the IAT slot at `rva` and returns what it held.
    ///
    /// # Safety
    /// `base + rva` must be an IAT slot of the module at `base`, and `new` a function with the
    /// signature of the import.
    unsafe fn patch(base: *const u8, rva: u32, new: usize) -> usize {
        // SAFETY: the slot is 8 aligned bytes inside the mapped image (caller's contract); its
        // page is made writable for the swap and restored. The original is stored by the caller
        // right after, and the hooks only run after the client's code does, which is after
        // `DllMain` returns.
        unsafe {
            let slot = base.add(rva as usize) as *mut usize;
            let mut old_protect = 0;
            VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old_protect);
            let old = std::ptr::read(slot);
            std::ptr::write(slot, new);
            let mut ignored = 0;
            VirtualProtect(slot.cast(), 8, old_protect, &mut ignored);
            old
        }
    }

    /// Reads a NUL-terminated UTF-16 string.
    ///
    /// # Safety
    /// `p` null or a valid NUL-terminated string.
    unsafe fn wstr(p: *const u16) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: caller's contract; the scan stops at the terminator.
        let units = unsafe {
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            std::slice::from_raw_parts(p, n)
        };
        Some(String::from_utf16_lossy(units))
    }

    fn store_file() -> Option<PathBuf> {
        ROOT.get().map(|r| store::store_path(r))
    }

    /// `f` on the store; `None`, `f` not run and nothing written, when it cannot be read.
    fn with_store<R>(f: impl FnOnce(&mut Store, &std::path::Path) -> R) -> Option<R> {
        let path = store_file()?;
        let _guard = FILE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let mut s = Store::load(&path).ok()?;
        Some(f(&mut s, &path))
    }

    // --- CredReadW ---------------------------------------------------------------------------

    unsafe extern "system" fn cred_read(
        target: *const u16,
        kind: u32,
        flags: u32,
        out: *mut *mut CREDENTIALW,
    ) -> BOOL {
        // SAFETY: the client passes a valid target string (or null) as the API requires.
        let name = unsafe { wstr(target) };
        match name {
            Some(n) if store::is_ours(&n) && !out.is_null() => {
                let found =
                    std::panic::catch_unwind(|| with_store(|s, _| s.read(&n, kind).cloned()))
                        .ok()
                        .flatten();
                // SAFETY: `SetLastError` has no preconditions.
                unsafe {
                    match found {
                        Some(Some(c)) => {
                            *out = hand_out(&c);
                            1
                        }
                        Some(None) => {
                            SetLastError(store::ERROR_NOT_FOUND);
                            0
                        }
                        // The store cannot be read now: not the same as no such login.
                        None => {
                            SetLastError(ERROR_GEN_FAILURE);
                            0
                        }
                    }
                }
            }
            _ => {
                // SAFETY: the saved import has this signature; arguments are the caller's own.
                unsafe {
                    let f: ReadFn = std::mem::transmute(ORIG_READ.load(Ordering::SeqCst));
                    f(target, kind, flags, out)
                }
            }
        }
    }

    /// Builds a `CREDENTIALW` in one block (structs, strings, blob) that `cred_free` releases.
    fn build(c: &Credential) -> Vec<u64> {
        use std::mem::size_of;
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
        let blob = store::unhex(&c.blob).unwrap_or_default();
        let attrs: Vec<(Vec<u16>, &Attribute, Vec<u8>)> = c
            .attributes
            .iter()
            .map(|a| {
                (
                    wide(&a.keyword),
                    a,
                    store::unhex(&a.value).unwrap_or_default(),
                )
            })
            .collect();
        let strings = [
            Some(&c.target),
            c.comment.as_ref(),
            c.alias.as_ref(),
            c.user.as_ref(),
        ];
        let wides: Vec<Option<Vec<u16>>> = strings.iter().map(|s| s.map(|s| wide(s))).collect();
        let mut need = size_of::<CREDENTIALW>()
            + attrs.len() * size_of::<CREDENTIAL_ATTRIBUTEW>()
            + blob.len()
            + 64;
        need += wides
            .iter()
            .flatten()
            .map(|w| w.len() * 2 + 2)
            .sum::<usize>();
        need += attrs
            .iter()
            .map(|(k, _, v)| k.len() * 2 + v.len() + 4)
            .sum::<usize>();
        let mut buf = vec![0u64; need.div_ceil(8)];
        let base = buf.as_mut_ptr() as *mut u8;
        let mut cursor =
            size_of::<CREDENTIALW>() + attrs.len() * size_of::<CREDENTIAL_ATTRIBUTEW>();
        let attrs_at = size_of::<CREDENTIALW>();
        // SAFETY: `buf` was sized above for the structs plus every string and blob with slack;
        // `cursor` only advances by what is copied, each copy stays inside `need`, and strings
        // are 2-aligned (wide strings are placed first, at even offsets).
        unsafe {
            let mut put_wide = |w: &Vec<u16>| -> *mut u16 {
                let p = base.add(cursor) as *mut u16;
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                cursor += w.len() * 2;
                p
            };
            let ptrs: Vec<*mut u16> = wides
                .iter()
                .map(|w| w.as_ref().map_or(std::ptr::null_mut(), &mut put_wide))
                .collect();
            let kw: Vec<*mut u16> = attrs.iter().map(|(k, _, _)| put_wide(k)).collect();
            cursor = cursor.next_multiple_of(8);
            let mut put_bytes = |b: &[u8]| -> *mut u8 {
                let p = base.add(cursor);
                std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
                cursor += b.len().max(1);
                p
            };
            let blob_ptr = if blob.is_empty() {
                std::ptr::null_mut()
            } else {
                put_bytes(&blob)
            };
            for (i, (_, a, v)) in attrs.iter().enumerate() {
                let slot = base.add(attrs_at + i * size_of::<CREDENTIAL_ATTRIBUTEW>())
                    as *mut CREDENTIAL_ATTRIBUTEW;
                std::ptr::write(
                    slot,
                    CREDENTIAL_ATTRIBUTEW {
                        Keyword: kw[i],
                        Flags: a.flags,
                        ValueSize: v.len() as u32,
                        Value: if v.is_empty() {
                            std::ptr::null_mut()
                        } else {
                            put_bytes(v)
                        },
                    },
                );
            }
            std::ptr::write(
                base as *mut CREDENTIALW,
                CREDENTIALW {
                    Flags: c.flags,
                    Type: c.kind,
                    TargetName: ptrs[0],
                    Comment: ptrs[1],
                    LastWritten: windows_sys::Win32::Foundation::FILETIME {
                        dwLowDateTime: c.last_written as u32,
                        dwHighDateTime: (c.last_written >> 32) as u32,
                    },
                    CredentialBlobSize: blob.len() as u32,
                    CredentialBlob: blob_ptr,
                    Persist: c.persist,
                    AttributeCount: attrs.len() as u32,
                    Attributes: if attrs.is_empty() {
                        std::ptr::null_mut()
                    } else {
                        base.add(attrs_at) as *mut CREDENTIAL_ATTRIBUTEW
                    },
                    TargetAlias: ptrs[2],
                    UserName: ptrs[3],
                },
            );
        }
        buf
    }

    fn hand_out(c: &Credential) -> *mut CREDENTIALW {
        let buf = build(c);
        let ptr = buf.as_ptr() as usize;
        HANDED_OUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(HashMap::new)
            .insert(ptr, buf);
        ptr as *mut CREDENTIALW
    }

    // --- CredWriteW --------------------------------------------------------------------------

    /// Copies a `CREDENTIALW` the client passes into a [`Credential`].
    ///
    /// # Safety
    /// `c` valid as the API requires.
    unsafe fn read_cred(c: &CREDENTIALW) -> Option<Credential> {
        // SAFETY: caller's contract: every pointer is null or valid for its stated length.
        unsafe {
            let blob = if c.CredentialBlob.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
            };
            let attributes = if c.Attributes.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(c.Attributes, c.AttributeCount as usize)
                    .iter()
                    .map(|a| Attribute {
                        keyword: wstr(a.Keyword).unwrap_or_default(),
                        flags: a.Flags,
                        value: store::hex(if a.Value.is_null() {
                            &[]
                        } else {
                            std::slice::from_raw_parts(a.Value, a.ValueSize as usize)
                        }),
                    })
                    .collect()
            };
            Some(Credential {
                target: wstr(c.TargetName)?,
                kind: c.Type,
                flags: c.Flags,
                persist: c.Persist,
                comment: wstr(c.Comment),
                alias: wstr(c.TargetAlias),
                user: wstr(c.UserName),
                last_written: u64::from(c.LastWritten.dwLowDateTime)
                    | u64::from(c.LastWritten.dwHighDateTime) << 32,
                blob: store::hex(blob),
                attributes,
            })
        }
    }

    unsafe extern "system" fn cred_write(cred: *const CREDENTIALW, flags: u32) -> BOOL {
        // SAFETY: the client passes a valid `CREDENTIALW` (or null) as the API requires.
        let ours = unsafe { cred.as_ref().and_then(|c| wstr(c.TargetName)) }
            .is_some_and(|t| store::is_ours(&t));
        if !ours {
            // SAFETY: the saved import has this signature; arguments are the caller's own.
            return unsafe {
                let f: WriteFn = std::mem::transmute(ORIG_WRITE.load(Ordering::SeqCst));
                f(cred, flags)
            };
        }
        // SAFETY: `ours` implies `cred` is non-null and valid.
        let ok = std::panic::catch_unwind(|| unsafe {
            let mut c = read_cred(&*cred)?;
            if c.last_written == 0 {
                c.last_written = filetime_now();
            }
            with_store(|s, path| {
                s.write(c);
                s.save(path).is_ok()
            })
        })
        .ok()
        .flatten()
        .unwrap_or(false);
        // SAFETY: `SetLastError` has no preconditions.
        unsafe {
            if !ok {
                SetLastError(ERROR_GEN_FAILURE);
            }
        }
        BOOL::from(ok)
    }

    fn filetime_now() -> u64 {
        // 100 ns ticks from 1601 to 1970.
        const EPOCH: u64 = 116_444_736_000_000_000;
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        EPOCH + since.as_nanos() as u64 / 100
    }

    // --- CredDeleteW / CredFree --------------------------------------------------------------

    unsafe extern "system" fn cred_delete(target: *const u16, kind: u32, flags: u32) -> BOOL {
        // SAFETY: the client passes a valid target string (or null).
        let name = unsafe { wstr(target) };
        match name {
            Some(n) if store::is_ours(&n) => {
                let removed = std::panic::catch_unwind(|| {
                    with_store(|s, path| {
                        if !s.delete(&n, kind) {
                            return Err(store::ERROR_NOT_FOUND);
                        }
                        s.save(path).map_err(|_| ERROR_GEN_FAILURE)
                    })
                })
                .ok()
                .flatten()
                .unwrap_or(Err(ERROR_GEN_FAILURE));
                // SAFETY: `SetLastError` has no preconditions.
                unsafe {
                    if let Err(code) = removed {
                        SetLastError(code);
                    }
                }
                BOOL::from(removed.is_ok())
            }
            _ => {
                // SAFETY: the saved import has this signature; arguments are the caller's own.
                unsafe {
                    let f: DeleteFn = std::mem::transmute(ORIG_DELETE.load(Ordering::SeqCst));
                    f(target, kind, flags)
                }
            }
        }
    }

    unsafe extern "system" fn cred_free(buffer: *const c_void) {
        let ours = HANDED_OUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .and_then(|m| m.remove(&(buffer as usize)))
            .is_some();
        if !ours {
            // SAFETY: the saved import has this signature; the buffer is the caller's own.
            unsafe {
                let f: FreeFn = std::mem::transmute(ORIG_FREE.load(Ordering::SeqCst));
                f(buffer);
            }
        }
    }
}
