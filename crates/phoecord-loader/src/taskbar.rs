//! Taskbar pins of a running Phoenix start through PhoeCord (issue #416).
//!
//! Desktop Phoenix gets the loader only when `phoecord launch --channel phoenix` starts it. If a
//! user pins the running window to the taskbar, Windows pins plain `Discord.exe`, and every start
//! from that pin comes without the loader (and without the access gate's bypass, 2.4.26).
//!
//! The fix: once the client's main window exists, the loader sets that window's AppUserModel
//! properties (`RelaunchCommand`, `RelaunchDisplayNameResource`, `RelaunchIconResource`, then
//! `ID`). A pin made from the window afterwards runs `phoecord launch --channel phoenix`.
//!
//! A window with an explicit ID takes its taskbar icon from a Start menu shortcut with the same
//! ID, so the "Discord Phoenix (PhoeCord)" shortcuts `phoecord` makes carry [`APP_ID`] and the
//! client's icon (`phoecord_installer::shortcut::brand`); `RelaunchIconResource` is the fallback.
//!
//! With the AppIcon plugin on, `phoecord launch` made an icon for this client
//! (`phoecord_plugins::app_icon::Applied`): the relaunch icon and the window's own (`WM_SETICON`:
//! Alt+Tab, the title) are that file.
//!
//! Plan §2.4 item 6 stays: Discord's own files and shortcuts are not touched, and there is no
//! IFEO. Only pins made after this change are affected; an older pin keeps starting plain
//! `Discord.exe`. Only a client a `phoecord launch` started is changed
//! ([`crate::choice::ENV_LAUNCHER`] names the launcher).
//!
//! Known gap: Microsoft recommends clearing these properties before the window is destroyed. We
//! do not subclass the client's window, so they are left to the shell.
//!
//! **Not run on Phoenix** (2.5.1).

use std::path::Path;

/// The AppUserModel ID given to the Phoenix window, and to the Start menu shortcuts that start it.
pub const APP_ID: &str = "PhoeCord.DiscordPhoenix";

/// The name a pin shows: the same as the Start menu shortcut `phoecord install` creates.
pub const DISPLAY_NAME: &str = "Discord Phoenix (PhoeCord)";

/// The command a pin runs: `"<launcher>" launch --channel phoenix`. `None` when the path is not
/// valid Unicode or holds a `"`, which cannot be quoted.
pub fn relaunch_command(launcher: &Path) -> Option<String> {
    let path = launcher.to_str()?;
    if path.contains('"') {
        return None;
    }
    Some(format!("\"{path}\" launch --channel phoenix"))
}

/// The pin's icon in the "standard resource format" Microsoft documents for
/// `System.AppUserModel.RelaunchIconResource`: `<exe>,-<id>`, the `-` before the resource id of
/// an icon group being required. (`<exe>,0` is the form for a bare `.ico` file; on an exe the
/// shell took it for nothing and the taskbar drew a blank page.) `None` when the path is not
/// valid Unicode.
pub fn icon_resource(exe: &Path, id: u16) -> Option<String> {
    Some(format!("{},-{id}", exe.to_str()?))
}

/// [`icon_resource`] for an `.ico` file: `<file>,0`.
pub fn icon_file_resource(file: &Path) -> Option<String> {
    Some(format!("{},0", file.to_str()?))
}

/// The icon group to show among the integer ids of an exe's `RT_GROUP_ICON` resources: the lowest,
/// which is the icon Explorer draws for the file. `None` when the exe has none.
pub fn main_icon_id(ids: &[u16]) -> Option<u16> {
    ids.iter().copied().filter(|&id| id != 0).min()
}

/// `s` as a NUL-terminated UTF-16 buffer.
#[cfg(any(test, all(windows, feature = "dll")))]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Sets the window's properties on a thread of our own (never the loader worker, never the
/// client's). Logs one line either way.
#[cfg(all(windows, feature = "dll"))]
pub fn start(launcher: std::path::PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("phoecord-taskbar".into())
        .spawn(move || {
            // A panic must never unwind into the client's process.
            let _ = std::panic::catch_unwind(move || {
                let log = crate::log::Logger::from_env();
                match win::run(&launcher) {
                    Ok(()) => log.log(&format!(
                        "taskbar: pins of this window start through {}",
                        launcher.display()
                    )),
                    Err(e) => log.log(&format!("taskbar: off ({e})")),
                }
            });
        });
    if let Err(e) = spawned {
        crate::log::Logger::from_env().log(&format!("taskbar: off (thread not started: {e})"));
    }
}

#[cfg(all(windows, feature = "dll"))]
mod win {
    use super::{
        APP_ID, DISPLAY_NAME, icon_file_resource, icon_resource, main_icon_id, relaunch_command,
        wide,
    };
    use std::ffi::c_void;
    use std::path::Path;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY};
    use windows_sys::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::LibraryLoader::EnumResourceNamesW;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::System::Variant::VT_LPWSTR;
    use windows_sys::Win32::UI::Shell::PropertiesSystem::SHGetPropertyStoreForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetSystemMetrics, GetWindow, GetWindowThreadProcessId, ICON_BIG,
        ICON_SMALL, IMAGE_ICON, IsWindowVisible, LR_LOADFROMFILE, LoadImageW, RT_GROUP_ICON,
        SM_CXICON, SM_CXSMICON, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETICON,
    };
    use windows_sys::core::{GUID, HRESULT};

    /// How long the main window is waited for, and how often it is looked for.
    const WINDOW_WAIT: Duration = Duration::from_secs(60);
    const POLL: Duration = Duration::from_millis(500);

    /// `IID_IPropertyStore`.
    const IID_IPROPERTY_STORE: GUID = GUID {
        data1: 0x886D8EEB,
        data2: 0x8CF2,
        data3: 0x4446,
        data4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99],
    };

    /// The format id of the `PKEY_AppUserModel_*` keys.
    const APP_USER_MODEL: GUID = GUID {
        data1: 0x9F4C2855,
        data2: 0x9F79,
        data3: 0x4B39,
        data4: [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3],
    };
    const PID_RELAUNCH_COMMAND: u32 = 2;
    const PID_RELAUNCH_ICON_RESOURCE: u32 = 3;
    const PID_RELAUNCH_DISPLAY_NAME_RESOURCE: u32 = 4;
    const PID_ID: u32 = 5;

    /// `IPropertyStore`'s vtable (propsys.h); windows-sys has no COM interfaces. Only `release`
    /// and `set_value` and `commit` are called; the rest keep the layout right.
    #[repr(C)]
    struct PropertyStoreVtbl {
        query_interface:
            unsafe extern "system" fn(*mut PropertyStore, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut PropertyStore) -> u32,
        release: unsafe extern "system" fn(*mut PropertyStore) -> u32,
        get_count: unsafe extern "system" fn(*mut PropertyStore, *mut u32) -> HRESULT,
        get_at: unsafe extern "system" fn(*mut PropertyStore, u32, *mut PROPERTYKEY) -> HRESULT,
        get_value: unsafe extern "system" fn(
            *mut PropertyStore,
            *const PROPERTYKEY,
            *mut PROPVARIANT,
        ) -> HRESULT,
        set_value: unsafe extern "system" fn(
            *mut PropertyStore,
            *const PROPERTYKEY,
            *const PROPVARIANT,
        ) -> HRESULT,
        commit: unsafe extern "system" fn(*mut PropertyStore) -> HRESULT,
    }

    #[repr(C)]
    struct PropertyStore {
        vtbl: *const PropertyStoreVtbl,
    }

    /// An owned `IPropertyStore`, released on drop.
    struct Store(*mut PropertyStore);

    impl Drop for Store {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a live interface pointer we own one reference to.
            unsafe { ((*(*self.0).vtbl).release)(self.0) };
        }
    }

    impl Store {
        /// Sets one string property. `SetValue` copies the value, so `text` only has to outlive
        /// the call.
        fn set_string(&self, pid: u32, text: &str) -> Result<(), String> {
            let key = PROPERTYKEY {
                fmtid: APP_USER_MODEL,
                pid,
            };
            let mut buf = wide(text);
            let mut value = PROPVARIANT::default();
            // SAFETY: a zeroed PROPVARIANT is VT_EMPTY; we set the type and the pointer into
            // `buf`, which stays alive and unmoved until after `SetValue` returns.
            let hr = unsafe {
                value.Anonymous.Anonymous.vt = VT_LPWSTR;
                value.Anonymous.Anonymous.Anonymous.pwszVal = buf.as_mut_ptr();
                ((*(*self.0).vtbl).set_value)(self.0, &key, &value)
            };
            check(hr, &format!("SetValue({pid})"))
        }

        fn commit(&self) -> Result<(), String> {
            // SAFETY: `self.0` is a live interface pointer.
            let hr = unsafe { ((*(*self.0).vtbl).commit)(self.0) };
            check(hr, "Commit")
        }
    }

    fn check(hr: HRESULT, what: &str) -> Result<(), String> {
        if hr < 0 {
            Err(format!("{what} failed: 0x{:08X}", hr as u32))
        } else {
            Ok(())
        }
    }

    struct Search {
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` is the `&mut Search` `find_window` passed to `EnumWindows`.
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut pid = 0u32;
        // SAFETY: plain Win32 calls on a window handle `EnumWindows` gave us.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == search.pid
                && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null()
            {
                search.found = hwnd;
                return 0;
            }
        }
        1
    }

    /// This process's visible top-level window without an owner, if there is one yet.
    fn find_window(pid: u32) -> Option<HWND> {
        let mut search = Search {
            pid,
            found: std::ptr::null_mut(),
        };
        // SAFETY: `visit` only uses `lparam` as the `Search` that outlives this call.
        unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
        (!search.found.is_null()).then_some(search.found)
    }

    /// Polls for the main window, up to [`WINDOW_WAIT`].
    fn wait_for_window() -> Option<HWND> {
        // SAFETY: no arguments.
        let pid = unsafe { GetCurrentProcessId() };
        let started = Instant::now();
        loop {
            if let Some(hwnd) = find_window(pid) {
                return Some(hwnd);
            }
            if started.elapsed() >= WINDOW_WAIT {
                return None;
            }
            std::thread::sleep(POLL);
        }
    }

    unsafe extern "system" fn collect_icon(
        _module: windows_sys::Win32::Foundation::HMODULE,
        _kind: windows_sys::core::PCWSTR,
        name: windows_sys::core::PCWSTR,
        lparam: isize,
    ) -> i32 {
        // An integer id is a pointer value below 0x10000 (`IS_INTRESOURCE`); a named group is a
        // real string pointer and has no `-id` form.
        let id = name as usize;
        if id != 0 && id <= usize::from(u16::MAX) {
            // SAFETY: `lparam` is the `Vec<u16>` `icon_group_ids` passed to `EnumResourceNamesW`.
            unsafe { (*(lparam as *mut Vec<u16>)).push(id as u16) };
        }
        1
    }

    /// The integer ids of the icon groups of the process's own exe (the client).
    fn icon_group_ids() -> Vec<u16> {
        let mut ids: Vec<u16> = Vec::new();
        // SAFETY: a null module is this process's exe; `collect_icon` only uses `lparam` as the
        // `ids` that outlives the call.
        unsafe {
            EnumResourceNamesW(
                std::ptr::null_mut(),
                RT_GROUP_ICON,
                Some(collect_icon),
                &mut ids as *mut Vec<u16> as isize,
            )
        };
        ids
    }

    /// The icon the AppIcon plugin made for this client, if it is on.
    fn custom_icon(exe: &Path) -> Option<std::path::PathBuf> {
        let data = phoecord_transport::config::Paths::resolve().data;
        phoecord_plugins::app_icon::Applied::load(&data)
            .icon_of(exe)
            .filter(|f| f.is_file())
            .map(Path::to_path_buf)
    }

    /// Gives the window the icon in `file`, at the two sizes Windows asks a window for.
    fn set_window_icon(hwnd: HWND, file: &Path) -> Result<(), String> {
        let path = wide(file.to_str().ok_or("the icon's path is not Unicode")?);
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            // SAFETY: `path` is a NUL-terminated buffer that outlives the call; a null module goes
            // with `LR_LOADFROMFILE`.
            let icon = unsafe {
                let side = GetSystemMetrics(metric);
                LoadImageW(
                    std::ptr::null_mut(),
                    path.as_ptr(),
                    IMAGE_ICON,
                    side,
                    side,
                    LR_LOADFROMFILE,
                )
            };
            if icon.is_null() {
                return Err(format!("{} cannot be loaded", file.display()));
            }
            // SAFETY: a plain message to a window of this process. The window does not own the
            // icon; it is never destroyed, so the handle stays good for as long as it is shown.
            // The timeout keeps this thread from waiting for a client that hangs.
            let sent = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    WM_SETICON,
                    kind as usize,
                    icon as isize,
                    SMTO_ABORTIFHUNG,
                    5000,
                    std::ptr::null_mut(),
                )
            };
            if sent == 0 {
                return Err("the window did not answer".into());
            }
        }
        Ok(())
    }

    /// Finds the window and sets its relaunch properties. The first failure is the error.
    pub fn run(launcher: &Path) -> Result<(), String> {
        let command = relaunch_command(launcher).ok_or("launcher path cannot be quoted")?;
        let exe = std::env::current_exe().map_err(|e| format!("client exe unknown: {e}"))?;
        let custom = custom_icon(&exe);
        // No icon group found: the property is left out and the shell uses the launcher's icon.
        let icon = match &custom {
            Some(file) => icon_file_resource(file),
            None => main_icon_id(&icon_group_ids()).and_then(|id| icon_resource(&exe, id)),
        };
        let hwnd = wait_for_window().ok_or("no main window in 60 s")?;
        if let Some(file) = &custom {
            let log = crate::log::Logger::from_env();
            match set_window_icon(hwnd, file) {
                Ok(()) => log.log(&format!("app icon: {}", file.display())),
                Err(e) => log.log(&format!("app icon: the window keeps its own ({e})")),
            }
        }

        // SAFETY: balanced with `CoUninitialize` below when it succeeds (S_OK or S_FALSE).
        let init = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        let result = apply(hwnd, &command, icon.as_deref());
        if init >= 0 {
            // SAFETY: the matching call for the successful `CoInitializeEx` above; every COM
            // pointer (the store) was released inside `apply`.
            unsafe { CoUninitialize() };
        }
        result
    }

    fn apply(hwnd: HWND, command: &str, icon: Option<&str>) -> Result<(), String> {
        let mut ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: `ptr` receives an owned interface pointer on success.
        let hr = unsafe { SHGetPropertyStoreForWindow(hwnd, &IID_IPROPERTY_STORE, &mut ptr) };
        check(hr, "SHGetPropertyStoreForWindow")?;
        if ptr.is_null() {
            return Err("SHGetPropertyStoreForWindow returned no store".into());
        }
        let store = Store(ptr.cast());
        store.set_string(PID_RELAUNCH_COMMAND, command)?;
        store.set_string(PID_RELAUNCH_DISPLAY_NAME_RESOURCE, DISPLAY_NAME)?;
        if let Some(icon) = icon {
            store.set_string(PID_RELAUNCH_ICON_RESOURCE, icon)?;
        }
        // Last: Windows ignores the relaunch values of a window without an ID.
        store.set_string(PID_ID, APP_ID)?;
        store.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn command_quotes_the_path() {
        let p = PathBuf::from(r"C:\Program Files\PhoeCord\phoecord.exe");
        assert_eq!(
            relaunch_command(&p).as_deref(),
            Some(r#""C:\Program Files\PhoeCord\phoecord.exe" launch --channel phoenix"#)
        );
    }

    #[test]
    fn command_without_spaces_is_still_quoted() {
        let p = PathBuf::from(r"C:\pc\phoecord.exe");
        assert_eq!(
            relaunch_command(&p).as_deref(),
            Some(r#""C:\pc\phoecord.exe" launch --channel phoenix"#)
        );
    }

    #[test]
    fn command_refuses_a_quote_in_the_path() {
        assert_eq!(relaunch_command(&PathBuf::from("C:\\a\"b\\p.exe")), None);
    }

    #[test]
    fn icon_is_a_negative_resource_id_of_the_exe() {
        let p = PathBuf::from(r"C:\Users\me\AppData\Local\Discord Phoenix\Discord.exe");
        assert_eq!(
            icon_resource(&p, 101).as_deref(),
            Some(r"C:\Users\me\AppData\Local\Discord Phoenix\Discord.exe,-101")
        );
    }

    #[test]
    fn an_icon_file_is_its_first_icon() {
        let p = PathBuf::from(r"C:\d\app-icon\1.ico");
        assert_eq!(
            icon_file_resource(&p).as_deref(),
            Some(r"C:\d\app-icon\1.ico,0")
        );
    }

    #[test]
    fn the_main_icon_is_the_lowest_group() {
        assert_eq!(main_icon_id(&[7, 101, 3]), Some(3));
        assert_eq!(main_icon_id(&[0, 5]), Some(5));
        assert_eq!(main_icon_id(&[]), None);
    }

    #[test]
    fn wide_is_nul_terminated() {
        assert_eq!(wide("aé"), vec![0x61, 0xe9, 0]);
        assert_eq!(wide(""), vec![0]);
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_paths_are_refused() {
        use std::os::unix::ffi::OsStrExt;
        let p = Path::new(std::ffi::OsStr::from_bytes(b"/x/\xff/phoecord"));
        assert_eq!(relaunch_command(p), None);
        assert_eq!(icon_resource(p, 1), None);
    }
}
