//! One administrator question (UAC).

use super::{Handle, wide};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, GetLastError, WAIT_OBJECT_0};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// The question and the work together. Windows takes an unanswered question back after two minutes.
const LIMIT: Duration = Duration::from_secs(5 * 60);
/// The work alone, in milliseconds.
const WORK_LIMIT: u32 = 3 * 60 * 1000;

#[derive(Debug)]
pub enum Failed {
    /// The user said no, or did not answer.
    Refused,
    TimedOut,
    Other(std::io::Error),
}

/// Runs `exe` as administrator, hidden, in System32, waits and gives its exit code.
pub fn run(exe: &Path, args: &OsStr) -> Result<u32, Failed> {
    let (exe, args): (PathBuf, OsString) = (exe.into(), args.into());
    let (say, hear) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = say.send(ask(&exe, &args));
    });
    hear.recv_timeout(LIMIT).unwrap_or(Err(Failed::TimedOut))
}

fn ask(exe: &Path, args: &OsStr) -> Result<u32, Failed> {
    let other = |code: u32| Failed::Other(std::io::Error::from_raw_os_error(code as i32));
    let (verb, exe, args) = (wide("runas"), wide(exe), wide(args));
    let dir = super::system32().map(wide).unwrap_or(vec![0]);
    // SAFETY: NUL-terminated strings that outlive the call; COM is left as it was found.
    unsafe {
        let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
        i.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        i.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        i.lpVerb = verb.as_ptr();
        i.lpFile = exe.as_ptr();
        i.lpParameters = args.as_ptr();
        i.lpDirectory = dir.as_ptr();
        i.nShow = SW_HIDE;
        let mode = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        let com = CoInitializeEx(std::ptr::null(), mode) >= 0;
        let ok = ShellExecuteExW(&mut i) != 0;
        let code = GetLastError();
        if com {
            CoUninitialize();
        }
        if !ok {
            return Err(match code {
                ERROR_CANCELLED => Failed::Refused,
                c => other(c),
            });
        }
        if i.hProcess.is_null() {
            return Err(Failed::Other(std::io::Error::other("no process")));
        }
        let process = Handle(i.hProcess);
        if WaitForSingleObject(process.0, WORK_LIMIT) != WAIT_OBJECT_0 {
            return Err(Failed::TimedOut);
        }
        let mut exit = 0;
        if GetExitCodeProcess(process.0, &mut exit) == 0 {
            return Err(other(GetLastError()));
        }
        Ok(exit)
    }
}
