//! VolumeBooster in Phoenix's media engine (2.0.x): `discord_media_core.dll` turns a user's or a
//! stream's volume into a gain and caps it at 200 % ([`phoecord_sigs::media_gain`] says where),
//! after the client's own clamps that [`super::volume`] raises. Without this a slider above 200 %
//! plays as 200 %.
//!
//! The engine library is loaded later than the loader runs, when the client starts its voice
//! engine. A DLL load notification (`LdrRegisterDllNotification`) patches it as it is mapped,
//! before any of its code runs; one already loaded is patched at once. The four loads are pointed
//! at PhoeCord's own values, all or none, as in [`super::volume`]. When the engine runs out of
//! process (`discord_media.exe`), the DLL never loads here and nothing changes: the log then has
//! the "waiting" line only.

use super::volume::{self, PatchError, Slot};
use crate::log::Logger;
use phoecord_sigs::media_gain::{self, GainSites, Span};
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

/// The ceiling the patch gives, in percent; set once, before the notification can fire.
static CEILING: OnceLock<f32> = OnceLock::new();
/// The engine library is patched (or was tried) once per process.
static DONE: AtomicBool = AtomicBool::new(false);

/// `LDR_DLL_NOTIFICATION_REASON_LOADED`.
const REASON_LOADED: u32 = 1;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

/// `LDR_DLL_LOADED_NOTIFICATION_DATA` (the unloaded one has the same layout).
#[repr(C)]
struct LoadedData {
    flags: u32,
    full_dll_name: *const UnicodeString,
    base_dll_name: *const UnicodeString,
    dll_base: *mut c_void,
    size_of_image: u32,
}

type Notification = unsafe extern "system" fn(u32, *const LoadedData, *mut c_void);
type Register = unsafe extern "system" fn(u32, Notification, *mut c_void, *mut *mut c_void) -> i32;

/// Raises the engine's cap to `ceiling` percent: now if the DLL is loaded, else when it loads.
/// Logs which.
pub fn watch(log: &Logger, ceiling: f32) {
    let _ = CEILING.set(ceiling);
    let name = wide(media_gain::MODULE);
    // SAFETY: a NUL-terminated module name; only asks whether it is loaded.
    let base = unsafe { GetModuleHandleW(name.as_ptr()) } as usize;
    if base != 0 {
        log.log(
            "volume_booster: engine gain: discord_media_core.dll already loaded, patching it now",
        );
        patch_once(log, base);
        return;
    }
    match register() {
        Ok(()) => log.log("volume_booster: engine gain: waiting for discord_media_core.dll"),
        Err(e) => log.log(&format!("volume_booster: engine gain unchanged ({e})")),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn register() -> Result<(), String> {
    let ntdll = wide("ntdll.dll");
    // SAFETY: ntdll is mapped in every process; the name is NUL-terminated.
    let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
    if module.is_null() {
        return Err("ntdll not found".into());
    }
    // SAFETY: a NUL-terminated export name of a loaded module.
    let Some(proc) =
        (unsafe { GetProcAddress(module, c"LdrRegisterDllNotification".as_ptr().cast()) })
    else {
        return Err("no LdrRegisterDllNotification".into());
    };
    // SAFETY: the export has this signature on every Windows since Vista.
    let register: Register = unsafe { std::mem::transmute(proc) };
    let mut cookie = std::ptr::null_mut();
    // SAFETY: a static callback that lives for the process; the cookie is never unregistered.
    let status = unsafe { register(0, on_load, std::ptr::null_mut(), &mut cookie) };
    if status < 0 {
        return Err(format!("LdrRegisterDllNotification failed ({status:#x})"));
    }
    Ok(())
}

/// Runs under the loader lock for every DLL the process loads; only the engine library is read.
unsafe extern "system" fn on_load(reason: u32, data: *const LoadedData, _: *mut c_void) {
    if reason != REASON_LOADED || data.is_null() || DONE.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: the loader hands valid notification data for the duration of the call.
    let data = unsafe { &*data };
    // SAFETY: as above; the name is a counted UTF-16 string.
    let Some(name) = (unsafe { data.base_dll_name.as_ref() }) else {
        return;
    };
    if name.buffer.is_null() {
        return;
    }
    // SAFETY: `length` bytes of UTF-16 at `buffer`, owned by the loader during the call.
    let name = unsafe { std::slice::from_raw_parts(name.buffer, usize::from(name.length) / 2) };
    if !String::from_utf16_lossy(name).eq_ignore_ascii_case(media_gain::MODULE) {
        return;
    }
    let log = Logger::from_env();
    let base = data.dll_base as usize;
    // A panic must not unwind into the loader.
    if std::panic::catch_unwind(|| patch_once(&log, base)).is_err() {
        log.log("volume_booster: engine gain unchanged (the patch panicked)");
    }
}

fn patch_once(log: &Logger, base: usize) {
    if DONE.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(&ceiling) = CEILING.get() else {
        return;
    };
    let started = Instant::now();
    match patch(base, ceiling) {
        Ok(()) => log.log(&format!(
            "volume_booster: engine gain ceiling {ceiling} % in {} (user and stream volume; {} ms)",
            media_gain::MODULE,
            started.elapsed().as_millis()
        )),
        Err(e) => log.log(&format!("volume_booster: engine gain unchanged ({e})")),
    }
}

/// Locates the four loads in the module at `base` and points them at the new values.
fn patch(base: usize, ceiling: f32) -> Result<(), String> {
    // SAFETY: `base` is a module mapped in this process (the loader's notification, or
    // `GetModuleHandleW`); its first page holds the headers, and `SizeOfImage` bytes from the
    // base are mapped. Only sections are read, through the headers' own table.
    let image = unsafe {
        let len = crate::pe::Pe::image_size(std::slice::from_raw_parts(base as *const u8, 0x1000))
            .map_err(|e| e.to_string())?;
        std::slice::from_raw_parts(base as *const u8, len)
    };
    let pe = crate::pe::Pe::parse_mapped(image).map_err(|e| e.to_string())?;
    const EXECUTE: u32 = 0x2000_0000;
    const READ: u32 = 0x4000_0000;
    const WRITE: u32 = 0x8000_0000;
    let spans: Vec<Span<'_>> = pe
        .sections
        .iter()
        .filter(|s| s.characteristics & READ != 0)
        .filter(|s| s.characteristics & EXECUTE != 0 || s.characteristics & WRITE == 0)
        .filter_map(|s| {
            Some(Span {
                addr: base + s.virtual_address as usize,
                bytes: pe.section_data(s)?,
                executable: s.characteristics & EXECUTE != 0,
            })
        })
        .collect();
    let sites = media_gain::gain_sites(&spans).map_err(|e| format!("not located: {e}"))?;
    let range = base..base + image.len();
    let percent = Slot::near(base, ceiling).map_err(|e| e.to_string())?;
    let gain = Slot::near(base, ceiling / 100.0).map_err(|e| e.to_string())?;
    // SAFETY: the image is mapped for the life of the process; each address is the unique match
    // of the locator, and the engine has not run it yet (the DLL is being mapped) or, when it
    // was loaded before, runs it only when a volume is set.
    unsafe { lift_sites(range, &sites, &percent, &gain) }.map_err(|e| e.to_string())
}

/// Points every site at its slot, or none.
///
/// # Safety
/// [`volume::lift_value`]'s contract for every site.
unsafe fn lift_sites(
    image: std::ops::Range<usize>,
    sites: &GainSites,
    percent: &Slot,
    gain: &Slot,
) -> Result<(), PatchError> {
    let mut done = Vec::new();
    for (at, expected) in sites.loads() {
        let slot = if expected == media_gain::VOLUME_CEILING {
            percent
        } else {
            gain
        };
        if !(image.start..image.end.saturating_sub(4)).contains(&at) {
            return Err(PatchError::OutOfImage);
        }
        // SAFETY: inside the mapped image (checked above).
        let opcode = unsafe { (at as *const [u8; 4]).read_unaligned() };
        // SAFETY: forwarded from the caller's contract.
        match unsafe { volume::lift_value(image.clone(), at, opcode, expected, slot) } {
            Ok(lifted) => done.push(lifted),
            Err(e) => {
                for lifted in done {
                    // SAFETY: as above; a refused restore leaves that one lifted.
                    let _ = unsafe { lifted.restore() };
                }
                return Err(e);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualProtect,
    };

    /// A page with four `movss xmm0, [rip+disp32]` at 0, 8, 16 and 24, each loading the constant
    /// at 0x100 + 4 * its index: `200.0, 2.0, 2.0, last`.
    fn stand_in(last: f32) -> (usize, GainSites) {
        let mut page = vec![0xCCu8; 0x1000];
        for (i, value) in [200.0f32, 2.0, 2.0, last].into_iter().enumerate() {
            let at = i * 8;
            let constant = 0x100 + i * 4;
            let disp = (constant - (at + 8)) as i32;
            page[at..at + 4].copy_from_slice(&[0xF3, 0x0F, 0x10, 0x05]);
            page[at + 4..at + 8].copy_from_slice(&disp.to_le_bytes());
            page[constant..constant + 4].copy_from_slice(&value.to_le_bytes());
        }
        // SAFETY: a fresh page, written within its size, then made executable.
        let base = unsafe {
            let p = VirtualAlloc(
                std::ptr::null(),
                0x1000,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            assert!(!p.is_null());
            std::ptr::copy_nonoverlapping(page.as_ptr(), p.cast::<u8>(), page.len());
            let mut old = 0;
            assert_ne!(VirtualProtect(p, 0x1000, PAGE_EXECUTE_READ, &mut old), 0);
            p as usize
        };
        let sites = GainSites {
            conversion: base,
            set_gain: base + 8,
            rebind: base + 16,
            create: base + 24,
        };
        (base, sites)
    }

    fn loaded(at: usize) -> f32 {
        // SAFETY: `at` is one of the stand-in's loads, inside its page.
        let code = unsafe { (at as *const [u8; 8]).read_unaligned() };
        let from = crate::ui::voice::loaded_from(code, [0xF3, 0x0F, 0x10, 0x05], at).unwrap();
        // SAFETY: the slot or the stand-in's constant, both mapped.
        unsafe { (from as *const f32).read_unaligned() }
    }

    #[test]
    fn all_four_loads_get_their_value() {
        let (base, sites) = stand_in(2.0);
        let percent = Slot::near(base, 400.0).unwrap();
        let gain = Slot::near(base, 4.0).unwrap();
        // SAFETY: the stand-in page is the image; nothing runs it.
        unsafe { lift_sites(base..base + 0x1000, &sites, &percent, &gain) }.unwrap();
        assert_eq!(loaded(sites.conversion), 400.0);
        for at in [sites.set_gain, sites.rebind, sites.create] {
            assert_eq!(loaded(at), 4.0);
        }
    }

    #[test]
    fn one_unexpected_load_leaves_all_unchanged() {
        let (base, sites) = stand_in(3.0);
        let percent = Slot::near(base, 400.0).unwrap();
        let gain = Slot::near(base, 4.0).unwrap();
        // SAFETY: as above.
        let refused = unsafe { lift_sites(base..base + 0x1000, &sites, &percent, &gain) };
        assert_eq!(refused, Err(PatchError::UnexpectedCeiling));
        assert_eq!(loaded(sites.conversion), 200.0);
        assert_eq!(loaded(sites.set_gain), 2.0);
        assert_eq!(loaded(sites.rebind), 2.0);
    }

    /// The real engine library, mapped without running it: `PHOECORD_MEDIA_DLL` names it
    /// (`...\phoenix-2.0.101321\discord_media_core.dll`).
    #[test]
    #[ignore = "needs PHOECORD_MEDIA_DLL"]
    fn the_real_engine_library_is_patched() {
        let path = std::env::var("PHOECORD_MEDIA_DLL").expect("PHOECORD_MEDIA_DLL");
        let name = wide(&path);
        // SAFETY: maps the DLL as an image without resolving imports or calling `DllMain`.
        let module = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                DONT_RESOLVE_DLL_REFERENCES,
            )
        };
        assert!(!module.is_null(), "{path} not loaded");
        patch(module as usize, 400.0).unwrap();
        // A second patch finds the loads already moved.
        assert!(patch(module as usize, 400.0).is_err());
    }
}
