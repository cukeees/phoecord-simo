//! WebView2 without its SDK: finding the runtime on the PC and the few COM pieces PhoeCord's own
//! windows need (`video_window`, PictureInPicture; `pdf_window`, PdfPreview).
//!
//! The runtime is the one Phoenix itself uses for its embeds; how it is found and how its
//! environment is made is in `video_window`'s docs. Vtable slots and interface ids are from the
//! WebView2 SDK's interface definitions.

/// The runtime DLL whose export makes an environment.
pub const MODULE: &str = "EmbeddedBrowserWebView.dll";
/// The export WebView2's loader calls.
pub const EXPORT: &str = "CreateWebViewEnvironmentWithOptionsInternal";
/// The WebView2 runtime's id in EdgeUpdate's registry keys (Microsoft's documented detection).
pub const RUNTIME_ID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

/// `name` if it is a version folder (`120.0.2210.91`): its numbers, to compare.
fn version_of(name: &str) -> Option<Vec<u32>> {
    let parts: Option<Vec<u32>> = name.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| p.len() >= 2)
}

/// The newest version folder among `names`.
pub fn newest_version<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    names
        .into_iter()
        .filter_map(|n| Some((version_of(n)?, n)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, n)| n)
}

/// [`MODULE`] inside the runtime's version folder `version_dir`.
pub fn client_dll(version_dir: &std::path::Path) -> std::path::PathBuf {
    version_dir.join("EBWebView").join("x64").join(MODULE)
}

/// [`MODULE`]'s path in the first of `installs` that has it: the registry's version, else the
/// newest version folder there. A folder that does not exist is passed over: the runtime may
/// be installed for the user alone.
pub fn find_dll(installs: Vec<(std::path::PathBuf, Option<String>)>) -> Option<std::path::PathBuf> {
    for (app, version) in installs {
        if let Some(v) = version {
            let dll = client_dll(&app.join(v));
            if dll.is_file() {
                return Some(dll);
            }
        }
        let Ok(folder) = std::fs::read_dir(&app) else {
            continue;
        };
        let names: Vec<String> = folder
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        if let Some(v) = newest_version(names.iter().map(String::as_str)) {
            let dll = client_dll(&app.join(v));
            if dll.is_file() {
                return Some(dll);
            }
        }
    }
    None
}

/// The folder PhoeCord's own web views keep their data in: never the client's.
pub fn data_folder() -> std::path::PathBuf {
    phoecord_transport::config::Paths::resolve()
        .data
        .join("webview")
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub mod com {
    use super::{EXPORT, MODULE, RUNTIME_ID, find_dll};
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::core::{GUID, HRESULT};

    pub const S_OK: HRESULT = 0;
    pub const E_POINTER: HRESULT = 0x8000_4003_u32 as HRESULT;
    pub const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as HRESULT;
    pub const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
    pub const IID_ENV_DONE: GUID = GUID::from_u128(0x4e8a3389_c9d8_4bd2_b6b5_124fee6cc14d);
    pub const IID_CONTROLLER_DONE: GUID = GUID::from_u128(0x6c4819f3_c9b7_4260_8127_c9f5bde7f68c);

    /// The runtime's [`EXPORT`].
    pub type CreateEnv =
        unsafe extern "system" fn(i32, i32, *const u16, *mut c_void, *mut c_void) -> HRESULT;

    fn log(line: &str) {
        crate::log::Logger::from_env().log(line);
    }

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn eq(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    /// The function in `slot` of the vtable of the COM object `obj`.
    ///
    /// # Safety
    /// `obj` must be a live COM object whose vtable has at least `slot + 1` entries.
    pub unsafe fn slot(obj: *mut c_void, slot: usize) -> usize {
        // SAFETY: forwarded from the caller's contract.
        unsafe { *(*(obj as *const *const usize)).add(slot) }
    }

    /// `IUnknown::AddRef` (slot 1) or `Release` (slot 2).
    ///
    /// # Safety
    /// `obj` must be a live COM object (for `Release`, one the caller holds a reference to).
    pub unsafe fn refcount(obj: *mut c_void, which: usize) {
        type F = unsafe extern "system" fn(*mut c_void) -> u32;
        // SAFETY: slots 1 and 2 of every COM vtable are `AddRef` and `Release`.
        unsafe {
            let f: F = std::mem::transmute(slot(obj, which));
            f(obj);
        }
    }

    /// `IUnknown::QueryInterface`: the object as `iid`, with a reference the caller releases.
    ///
    /// # Safety
    /// `obj` must be a live COM object.
    pub unsafe fn query(obj: *mut c_void, iid: &GUID) -> Option<*mut c_void> {
        type Qi = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
        let mut out = std::ptr::null_mut();
        // SAFETY: slot 0 of every COM vtable is `QueryInterface`.
        let hr = unsafe {
            let qi: Qi = std::mem::transmute(slot(obj, 0));
            qi(obj, iid, &mut out)
        };
        (hr >= 0 && !out.is_null()).then_some(out)
    }

    // ---- a completed handler of PhoeCord's own ----

    /// What a callback runs with the result.
    type Done = Box<dyn FnOnce(HRESULT, *mut c_void)>;

    /// `Invoke(HRESULT, Interface*)` runs `done` once.
    #[repr(C)]
    struct Callback {
        vtbl: *const CallbackVtbl,
        refs: AtomicU32,
        iid: GUID,
        done: Cell<Option<Done>>,
    }

    #[repr(C)]
    struct CallbackVtbl {
        query: unsafe extern "system" fn(*mut Callback, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut Callback) -> u32,
        release: unsafe extern "system" fn(*mut Callback) -> u32,
        invoke: unsafe extern "system" fn(*mut Callback, HRESULT, *mut c_void) -> HRESULT,
    }

    static CALLBACK_VTBL: CallbackVtbl = CallbackVtbl {
        query: cb_query,
        add_ref: cb_add_ref,
        release: cb_release,
        invoke: cb_invoke,
    };

    unsafe extern "system" fn cb_query(
        this: *mut Callback,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: COM passes a valid `iid` and `out`; `this` is a live callback of ours.
        unsafe {
            if !iid.is_null() && (eq(&*iid, &IID_IUNKNOWN) || eq(&*iid, &(*this).iid)) {
                cb_add_ref(this);
                *out = this.cast();
                return S_OK;
            }
            *out = std::ptr::null_mut();
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn cb_add_ref(this: *mut Callback) -> u32 {
        // SAFETY: `this` is a live callback of ours.
        unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe extern "system" fn cb_release(this: *mut Callback) -> u32 {
        // SAFETY: `this` is a live callback of ours; the last reference frees it, once.
        unsafe {
            let left = (*this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
            if left == 0 {
                drop(Box::from_raw(this));
            }
            left
        }
    }

    unsafe extern "system" fn cb_invoke(
        this: *mut Callback,
        hr: HRESULT,
        result: *mut c_void,
    ) -> HRESULT {
        // SAFETY: `this` is a live callback of ours, invoked on the thread that made it.
        let done = unsafe { (*this).done.take() };
        if let Some(done) = done {
            let run = std::panic::AssertUnwindSafe(|| done(hr, result));
            if std::panic::catch_unwind(run).is_err() {
                log("webview: a WebView2 callback panicked");
            }
        }
        S_OK
    }

    /// A new callback for `iid`, with one reference for the caller.
    pub fn callback(iid: GUID, done: impl FnOnce(HRESULT, *mut c_void) + 'static) -> *mut c_void {
        let cb = Box::new(Callback {
            vtbl: &CALLBACK_VTBL,
            refs: AtomicU32::new(1),
            iid,
            done: Cell::new(Some(Box::new(done))),
        });
        Box::into_raw(cb).cast()
    }

    // ---- an event handler of PhoeCord's own ----

    /// What an event runs with its arguments object (borrowed: the runtime keeps it).
    pub type OnEvent = Box<dyn Fn(*mut c_void)>;

    /// `Invoke(sender, args)` runs `on` each time.
    #[repr(C)]
    struct Handler {
        vtbl: *const HandlerVtbl,
        refs: AtomicU32,
        iid: GUID,
        on: OnEvent,
    }

    #[repr(C)]
    struct HandlerVtbl {
        query: unsafe extern "system" fn(*mut Handler, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut Handler) -> u32,
        release: unsafe extern "system" fn(*mut Handler) -> u32,
        invoke: unsafe extern "system" fn(*mut Handler, *mut c_void, *mut c_void) -> HRESULT,
    }

    static HANDLER_VTBL: HandlerVtbl = HandlerVtbl {
        query: ev_query,
        add_ref: ev_add_ref,
        release: ev_release,
        invoke: ev_invoke,
    };

    unsafe extern "system" fn ev_query(
        this: *mut Handler,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: COM passes a valid `iid` and `out`; `this` is a live handler of ours.
        unsafe {
            if !iid.is_null() && (eq(&*iid, &IID_IUNKNOWN) || eq(&*iid, &(*this).iid)) {
                ev_add_ref(this);
                *out = this.cast();
                return S_OK;
            }
            *out = std::ptr::null_mut();
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn ev_add_ref(this: *mut Handler) -> u32 {
        // SAFETY: `this` is a live handler of ours.
        unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe extern "system" fn ev_release(this: *mut Handler) -> u32 {
        // SAFETY: `this` is a live handler of ours; the last reference frees it, once.
        unsafe {
            let left = (*this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
            if left == 0 {
                drop(Box::from_raw(this));
            }
            left
        }
    }

    unsafe extern "system" fn ev_invoke(
        this: *mut Handler,
        _sender: *mut c_void,
        args: *mut c_void,
    ) -> HRESULT {
        // SAFETY: `this` is a live handler of ours, invoked on the thread that made it.
        let on = unsafe { &(*this).on };
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| on(args))).is_err() {
            log("webview: a WebView2 event handler panicked");
        }
        S_OK
    }

    /// A new event handler for `iid`, with one reference for the caller.
    pub fn handler(iid: GUID, on: impl Fn(*mut c_void) + 'static) -> *mut c_void {
        Box::into_raw(Box::new(Handler {
            vtbl: &HANDLER_VTBL,
            refs: AtomicU32::new(1),
            iid,
            on: Box::new(on),
        }))
        .cast()
    }

    // ---- finding the runtime ----

    /// A `REG_SZ` value.
    fn registry_string(root: HKEY, key: &str, value: &str) -> Option<String> {
        let (key, value) = (wide(key), wide(value));
        let mut buf = [0u16; 260];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: the buffer and its length in bytes are ours; the strings end with a 0.
        let err = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if err != 0 {
            return None;
        }
        let n = (len as usize / 2).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
            .filter(|s| !s.is_empty() && !s.contains(['\\', '/']))
    }

    /// Where the runtime may be: `(Application folder, version from the registry)`, the
    /// machine-wide install first.
    fn installs() -> Vec<(PathBuf, Option<String>)> {
        let machine = format!(r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{RUNTIME_ID}");
        let user = format!(r"Software\Microsoft\EdgeUpdate\Clients\{RUNTIME_ID}");
        let app = |base: Option<std::ffi::OsString>| {
            base.map(|b| PathBuf::from(b).join(r"Microsoft\EdgeWebView\Application"))
        };
        let mut out = Vec::new();
        if let Some(dir) = app(std::env::var_os("ProgramFiles(x86)")) {
            out.push((dir, registry_string(HKEY_LOCAL_MACHINE, &machine, "pv")));
        }
        // The user's own folder, not `LOCALAPPDATA`: portable mode points that at its own folder
        // for the client, and the WebView2 runtime is the PC's.
        let profile = std::env::var_os("USERPROFILE")
            .map(|p| PathBuf::from(p).join(r"AppData\Local").into_os_string());
        for base in [std::env::var_os("LOCALAPPDATA"), profile] {
            if let Some(dir) = app(base)
                && !out.iter().any(|(d, _)| *d == dir)
            {
                out.push((dir, registry_string(HKEY_CURRENT_USER, &user, "pv")));
            }
        }
        out
    }

    /// [`EXPORT`] of the runtime the client loaded, else of one found on disk.
    pub fn create_env() -> Option<CreateEnv> {
        let module = wide(MODULE);
        let export = format!("{EXPORT}\0");
        // SAFETY: plain module lookups with 0-terminated names.
        unsafe {
            let mut h = GetModuleHandleW(module.as_ptr());
            if h.is_null() {
                let path = find_dll(installs())?;
                let path = wide(&path.to_string_lossy());
                h = LoadLibraryW(path.as_ptr());
            }
            if h.is_null() {
                return None;
            }
            let f = GetProcAddress(h, export.as_ptr())?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                CreateEnv,
            >(f))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a runtime for the whole PC the search stopped at its missing folder.
    #[test]
    fn a_runtime_of_the_user_alone_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        let dll = client_dll(&user.join("120.0.2210.91"));
        std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
        std::fs::write(&dll, b"").unwrap();
        let machine = dir.path().join("no such folder");
        let installs = |version: Option<&str>| {
            vec![
                (machine.clone(), None),
                (user.clone(), version.map(str::to_owned)),
            ]
        };
        assert_eq!(find_dll(installs(None)), Some(dll.clone()));
        assert_eq!(find_dll(installs(Some("120.0.2210.91"))), Some(dll.clone()));
        assert_eq!(find_dll(installs(Some("119.0.0.0"))), Some(dll));
        assert_eq!(find_dll(vec![(machine, None)]), None);
    }

    #[test]
    fn the_newest_runtime_folder_is_found_by_its_numbers() {
        let names = [
            "119.0.2151.97",
            "SetupMetrics",
            "120.0.2210.91",
            "120.0.999.1",
            "x.y",
        ];
        assert_eq!(newest_version(names), Some("120.0.2210.91"));
        assert_eq!(newest_version(["Installer"]), None);
        assert_eq!(
            client_dll(std::path::Path::new("A/120.0.2210.91")),
            std::path::Path::new("A/120.0.2210.91/EBWebView/x64/EmbeddedBrowserWebView.dll")
        );
    }
}
