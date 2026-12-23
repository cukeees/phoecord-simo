//! `PhoeCordFlow` as Windows' service manager sees it.

use super::pipe::Event;
use super::{wide, winws};
use phoecord_bypass::SERVICE;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING, SERVICE_STOPPED,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};

/// Without a client for this long the service ends; PhoeCord starts it again when it needs it.
const IDLE: u32 = 30_000;

static STOP: OnceLock<Event> = OnceLock::new();
static STATUS: OnceLock<usize> = OnceLock::new();

fn tell(state: u32, exit: u32) {
    let Some(h) = STATUS.get() else { return };
    let running = state == SERVICE_RUNNING;
    let pending = state == SERVICE_STOP_PENDING;
    let s = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if running {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: exit,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: pending.into(),
        dwWaitHint: if pending { 20_000 } else { 0 },
    };
    // SAFETY: the handle Windows gave this service, and a filled structure.
    unsafe { SetServiceStatus(*h as SERVICE_STATUS_HANDLE, &s) };
}

unsafe extern "system" fn control(
    code: u32,
    _: u32,
    _: *mut core::ffi::c_void,
    _: *mut core::ffi::c_void,
) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            tell(SERVICE_STOP_PENDING, NO_ERROR);
            if let Some(e) = STOP.get() {
                e.set();
            }
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

/// The arguments come from whoever started the service: they are not looked at.
unsafe extern "system" fn main(_: u32, _: *mut windows_sys::core::PWSTR) {
    let Ok(stop) = Event::new() else { return };
    let stop = STOP.get_or_init(|| stop);
    let name = wide(SERVICE);
    // SAFETY: a NUL-terminated name and a handler that lives as long as the program.
    let h =
        unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), std::ptr::null()) };
    if h.is_null() {
        return;
    }
    let _ = STATUS.set(h as usize);
    tell(SERVICE_RUNNING, NO_ERROR);
    // This program must be the one in the protected folder.
    let served = match (super::root(), std::env::current_exe()) {
        (Some(root), Ok(exe)) if super::driver::inside(&exe.to_string_lossy(), &root) => {
            winws::serve(root, stop, IDLE)
        }
        _ => Err(std::io::ErrorKind::PermissionDenied.into()),
    };
    let exit = match served {
        Ok(()) => NO_ERROR,
        Err(e) => e.raw_os_error().map_or(1, |c| c as u32),
    };
    tell(SERVICE_STOPPED, exit);
}

/// Runs as the service. `false` when this program was not started by the service manager.
pub fn dispatch() -> bool {
    let mut name = wide(SERVICE);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(main),
        },
        // SAFETY: the table ends with an empty entry.
        unsafe { std::mem::zeroed() },
    ];
    // SAFETY: a table that outlives the call, which returns when the service has ended.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) != 0 }
}
