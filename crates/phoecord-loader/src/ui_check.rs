//! The loader's UI check (task 2.4.34): a few lines in `loader.log` that say where the client's UI
//! is and whether the hooks on it run, so a live check of a new build tells "the hooks are
//! never entered" from "the window is not this process's".
//!
//! On Stable 2.0.101652 the menu hooks were in (their places read back as jumps), the client was
//! used, and none of them wrote a line; the element recorder of that process saw only the friends
//! page while the person right-clicked messages. Each line says: this process (pid, parent), its
//! visible top-level windows (class names, not titles), every other `Discord.exe` running (pid,
//! parent, folder) and the menu hooks' call counts. It is logged a few times in the first minutes,
//! from a thread of its own, and reads nothing of the client's memory.

use crate::log::Logger;
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
};

/// When the lines are written, counted from the loader's start.
const AT_SECONDS: [u64; 4] = [15, 45, 120, 300];

/// Starts the check's thread; nothing when it cannot be started.
pub fn start() {
    let _ = std::thread::Builder::new()
        .name("phoecord-ui-check".into())
        .spawn(|| {
            let log = Logger::from_env();
            let mut waited = 0;
            for at in AT_SECONDS {
                std::thread::sleep(Duration::from_secs(at - waited));
                waited = at;
                // A panic here must not reach anything: the line is only a diagnostic.
                let line = std::panic::catch_unwind(|| line(at))
                    .unwrap_or_else(|_| format!("ui check after {at} s: could not be made"));
                log.log(&line);
            }
        });
}

/// One check line.
fn line(at: u64) -> String {
    let me = std::process::id();
    let processes = processes();
    let parent = processes
        .iter()
        .find(|p| p.pid == me)
        .map_or(0, |p| p.parent);
    let parent_name = processes
        .iter()
        .find(|p| p.pid == parent)
        .map_or_else(|| "gone".to_owned(), |p| p.name.clone());
    let windows = windows_of(me);
    let others: Vec<String> = processes
        .iter()
        .filter(|p| p.pid != me && p.name.eq_ignore_ascii_case("Discord.exe"))
        .map(|p| {
            format!(
                "pid {} (parent {}) {}",
                p.pid,
                p.parent,
                folder_of(p.pid).unwrap_or_else(|| "?".to_owned())
            )
        })
        .collect();
    format!(
        "ui check after {at} s: this process pid {me} (parent {parent} {parent_name}) has {} visible top-level window(s) [{}]; other Discord.exe: [{}]; menu hooks entered: {}",
        windows.len(),
        windows.join(", "),
        others.join("; "),
        crate::hooks::context_menu::call_counts().unwrap_or_else(|| "not hooked".to_owned())
    )
}

struct Process {
    pid: u32,
    parent: u32,
    name: String,
}

/// Every process of the session: pid, parent, exe name.
fn processes() -> Vec<Process> {
    let mut out = Vec::new();
    // SAFETY: plain Toolhelp calls on a snapshot handle we own and close; the entry's size is set
    // before the first call, as the API asks.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let len = e
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(e.szExeFile.len());
            out.push(Process {
                pid: e.th32ProcessID,
                parent: e.th32ParentProcessID,
                name: String::from_utf16_lossy(&e.szExeFile[..len]),
            });
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

/// The folder of process `pid`'s exe (its last component, as `phoenix-2.0.101652`), when it can
/// be asked.
fn folder_of(pid: u32) -> Option<String> {
    // SAFETY: a limited query handle we own and close; the buffer and its length match.
    let path = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        String::from_utf16_lossy(&buf[..len as usize])
    };
    let path = std::path::Path::new(&path);
    path.parent()
        .and_then(|d| d.file_name())
        .map(|d| d.to_string_lossy().into_owned())
}

/// The class names of process `pid`'s visible top-level windows.
fn windows_of(pid: u32) -> Vec<String> {
    struct Ask {
        pid: u32,
        found: Vec<String>,
    }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> i32 {
        // SAFETY: `data` is the `Ask` `windows_of` passed, alive for the whole enumeration.
        let ask = unsafe { &mut *(data as *mut Ask) };
        let mut owner = 0u32;
        // SAFETY: plain queries on a window handle the enumeration handed us.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
            if owner == ask.pid && IsWindowVisible(hwnd) != 0 && ask.found.len() < 16 {
                let mut buf = [0u16; 128];
                let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                ask.found
                    .push(String::from_utf16_lossy(&buf[..n.max(0) as usize]));
            }
        }
        1
    }
    let mut ask = Ask {
        pid,
        found: Vec::new(),
    };
    // SAFETY: the callback reads `ask` through the pointer for the length of the call only.
    unsafe { EnumWindows(Some(each), &mut ask as *mut Ask as LPARAM) };
    ask.found
}
