//! Who uses WinDivert, and unloading it.
//!
//! WinDivert.dll loads its driver as a service of its own when winws2 starts, and marks it to be
//! deleted; it stays loaded until somebody stops it. PhoeCord stops only a driver loaded from its own
//! folder, and only when no other program uses WinDivert.

use super::{Handle, from_ptr, from_wide, wide};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, PROCESSENTRY32W,
    Process32FirstW, Process32NextW, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, ENUM_SERVICE_STATUSW, EnumServicesStatusW, OpenSCManagerW,
    OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_CONTROL_STOP,
    SERVICE_KERNEL_DRIVER, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_STATUS,
    SERVICE_STOP, SERVICE_STOPPED,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};

/// A service control manager or service handle.
pub(crate) struct Sc(pub SC_HANDLE);

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: an open handle this value owns.
        unsafe { CloseServiceHandle(self.0) };
    }
}

pub(crate) fn manager(access: u32) -> std::io::Result<Sc> {
    // SAFETY: this computer, the default database.
    let h = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), access) };
    if h.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Sc(h))
}

pub(crate) fn open(scm: &Sc, name: &str, access: u32) -> std::io::Result<Sc> {
    let n = wide(name);
    // SAFETY: an open manager and a NUL-terminated name.
    let h = unsafe { OpenServiceW(scm.0, n.as_ptr(), access) };
    if h.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Sc(h))
}

/// Does `path` (also in a driver's form, `\??\C:\…`) lie in `folder`?
pub(crate) fn inside(path: &str, folder: &Path) -> bool {
    let norm = |s: &str| s.replace('/', "\\").to_lowercase();
    let path = norm(path);
    let path = path.trim_matches('"');
    let path = path
        .strip_prefix(r"\??\")
        .or_else(|| path.strip_prefix(r"\\?\"))
        .unwrap_or(path);
    let folder = norm(&folder.to_string_lossy());
    path.strip_prefix(folder.trim_end_matches('\\'))
        .is_some_and(|rest| rest.starts_with('\\') && !rest.contains(r"\..\"))
}

fn is_windivert(name: &str) -> bool {
    name.to_lowercase().starts_with("windivert")
}

/// The loaded WinDivert drivers: the service's name and the driver's file.
fn loaded() -> Vec<(String, String)> {
    let Ok(scm) = manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE) else {
        return Vec::new();
    };
    // 256 KB is the most Windows takes for one call; u64s for the alignment.
    let mut buf = vec![0u64; (256 << 10) / 8];
    let (mut needed, mut count, mut resume) = (0, 0, 0);
    // SAFETY: the buffer's real size is given; the entries point into it.
    let names: Vec<String> = unsafe {
        EnumServicesStatusW(
            scm.0,
            SERVICE_KERNEL_DRIVER,
            SERVICE_ACTIVE,
            buf.as_mut_ptr().cast(),
            (buf.len() * 8) as u32,
            &mut needed,
            &mut count,
            &mut resume,
        );
        std::slice::from_raw_parts(buf.as_ptr().cast::<ENUM_SERVICE_STATUSW>(), count as usize)
            .iter()
            .map(|e| from_ptr(e.lpServiceName).to_string_lossy().into_owned())
            .filter(|n| is_windivert(n))
            .collect()
    };
    names
        .into_iter()
        .map(|n| {
            let path = open(&scm, &n, SERVICE_QUERY_CONFIG)
                .ok()
                .and_then(|s| binary_path(&s))
                .unwrap_or_default();
            (n, path)
        })
        .collect()
}

fn binary_path(service: &Sc) -> Option<String> {
    let mut buf = vec![0u64; 1024];
    let mut needed = 0;
    // SAFETY: 8 KB is the most this call returns; the strings point into the buffer.
    unsafe {
        let q: *mut QUERY_SERVICE_CONFIGW = buf.as_mut_ptr().cast();
        (QueryServiceConfigW(service.0, q, 8192, &mut needed) != 0).then(|| {
            from_ptr((*q).lpBinaryPathName)
                .to_string_lossy()
                .into_owned()
        })
    }
}

struct Process {
    id: u32,
    name: String,
}

impl Process {
    fn path(&self) -> Option<PathBuf> {
        let mut buf = vec![0u16; 32 << 10];
        let mut len = buf.len() as u32;
        // SAFETY: the buffer's real length is given; the handle is closed by its owner.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, self.id);
            if h.is_null() {
                return None;
            }
            let h = Handle(h);
            if QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) == 0
            {
                return None;
            }
        }
        Some(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
    }

    fn in_folder(&self, folder: &Path) -> bool {
        self.path()
            .is_some_and(|p| inside(&p.to_string_lossy(), folder))
    }

    /// Has it loaded a WinDivert DLL?
    fn uses_windivert(&self) -> bool {
        // SAFETY: the snapshot is owned and closed; the entry's size is set as required.
        unsafe {
            let s = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, self.id);
            if s == INVALID_HANDLE_VALUE {
                return false;
            }
            let s = Handle(s);
            let mut e: MODULEENTRY32W = std::mem::zeroed();
            e.dwSize = size_of::<MODULEENTRY32W>() as u32;
            let mut more = Module32FirstW(s.0, &mut e) != 0;
            while more {
                if is_windivert(&from_wide(&e.szModule).to_string_lossy()) {
                    return true;
                }
                more = Module32NextW(s.0, &mut e) != 0;
            }
        }
        false
    }
}

fn processes() -> Vec<Process> {
    let mut out = Vec::new();
    // SAFETY: as in `uses_windivert`.
    unsafe {
        let s = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if s == INVALID_HANDLE_VALUE {
            return out;
        }
        let s = Handle(s);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(s.0, &mut e) != 0;
        while more {
            out.push(Process {
                id: e.th32ProcessID,
                name: from_wide(&e.szExeFile).to_string_lossy().into_owned(),
            });
            more = Process32NextW(s.0, &mut e) != 0;
        }
    }
    out
}

fn is_known_tool(name: &str) -> bool {
    ["winws.exe", "winws2.exe", "goodbyedpi.exe"].contains(&name.to_lowercase().as_str())
}

/// The name of a program, not from `ours`, that is a known tool or uses WinDivert.
pub fn other_user(ours: &Path) -> Option<String> {
    let all = processes();
    let known = |p: &&Process| is_known_tool(&p.name) && !p.in_folder(ours);
    if let Some(p) = all.iter().find(known) {
        return Some(p.name.clone());
    }
    // Looking into every process takes a moment, and only matters while a driver is loaded.
    if loaded().is_empty() {
        return None;
    }
    let me = std::process::id();
    all.iter()
        .find(|p| p.id > 4 && p.id != me && p.uses_windivert() && !p.in_folder(ours))
        .map(|p| p.name.clone())
}

/// Ends a winws2 from `ours` that nobody watches any more.
pub fn end_strays(ours: &Path) {
    let winws = |p: &&Process| p.name.eq_ignore_ascii_case("winws2.exe") && p.in_folder(ours);
    for p in processes().iter().filter(winws) {
        // SAFETY: a process of our own folder; the handle is closed by its owner.
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, p.id);
            if !h.is_null() {
                let h = Handle(h);
                TerminateProcess(h.0, 1);
                WaitForSingleObject(h.0, 5_000);
            }
        }
    }
}

/// Unloads the driver when it came from `ours` and nobody else uses it.
pub fn unload(ours: &Path) {
    let mine: Vec<_> = loaded()
        .into_iter()
        .filter(|(_, path)| inside(path, ours))
        .collect();
    if mine.is_empty() || other_user(ours).is_some() {
        return;
    }
    let Ok(scm) = manager(SC_MANAGER_CONNECT) else {
        return;
    };
    for (name, _) in mine {
        if let Ok(s) = open(&scm, &name, SERVICE_STOP | SERVICE_QUERY_STATUS) {
            let _ = stop(&s, Duration::from_secs(5));
        }
    }
}

/// Stops a service or driver and waits until it has.
pub(crate) fn stop(service: &Sc, limit: Duration) -> Result<(), String> {
    let end = Instant::now() + limit;
    // SAFETY: an open service and a valid out pointer.
    unsafe {
        let mut st: SERVICE_STATUS = std::mem::zeroed();
        // Refused when it is stopped or stopping already: the loop sees which.
        ControlService(service.0, SERVICE_CONTROL_STOP, &mut st);
        loop {
            if QueryServiceStatus(service.0, &mut st) == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            if st.dwCurrentState == SERVICE_STOPPED {
                return Ok(());
            }
            if Instant::now() > end {
                return Err("does not stop".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_in_the_folder_are_ours() {
        let f = Path::new(r"C:\Program Files\PhoeCord Flow");
        for yes in [
            r"\??\C:\Program Files\PhoeCord Flow\bin\WinDivert64.sys",
            r"C:\PROGRAM FILES\phoecord flow\bin\winws2.exe",
            r#""C:\Program Files\PhoeCord Flow\bin\phoecord-flow.exe""#,
        ] {
            assert!(inside(yes, f), "{yes}");
        }
        for no in [
            "",
            r"C:\zapret\bin\WinDivert64.sys",
            r"C:\Program Files\PhoeCord Flow",
            r"C:\Program Files\PhoeCord Flow 2\WinDivert64.sys",
            r"C:\Program Files\PhoeCord Flow\..\x\WinDivert64.sys",
        ] {
            assert!(!inside(no, f), "{no}");
        }
    }

    /// Reads this computer's processes and drivers; changes nothing.
    #[test]
    fn this_process_is_seen_and_is_no_tool() {
        let me = std::process::id();
        let all = processes();
        let p = all.iter().find(|p| p.id == me).unwrap();
        assert!(!p.uses_windivert() && !is_known_tool(&p.name));
        let exe = std::env::current_exe().unwrap();
        assert!(p.in_folder(exe.parent().unwrap()));
        assert!(is_known_tool("WinWS.exe"));
        let _ = loaded();
    }
}
