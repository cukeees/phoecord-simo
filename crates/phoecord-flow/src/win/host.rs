//! [`crate::setup::Host`] on the real computer.

use super::acl::{self, Descriptor};
use super::driver::{self, Sc};
use super::{from_wide, wide};
use crate::setup::Host;
use phoecord_bypass::SERVICE;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_EXISTS,
    ERROR_SERVICE_MARKED_FOR_DELETE, GetLastError,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, SetFileSecurityW,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT, MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CreateServiceW, DeleteService, SC_MANAGER_CONNECT,
    SC_MANAGER_CREATE_SERVICE, SERVICE_ALL_ACCESS, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, SERVICE_DEMAND_START, SERVICE_DESCRIPTIONW,
    SERVICE_ERROR_NORMAL, SERVICE_QUERY_STATUS, SERVICE_REQUIRED_PRIVILEGES_INFOW, SERVICE_STOP,
    SERVICE_WIN32_OWN_PROCESS, SetServiceObjectSecurity,
};
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;

/// The rights the service keeps of SYSTEM's: loading WinDivert goes through the service manager,
/// winws2 gives up all it can by itself. Debug: to see whose programs have WinDivert loaded.
const PRIVILEGES: &str = "SeChangeNotifyPrivilege\0SeLoadDriverPrivilege\0SeDebugPrivilege\0\0";
const DELETE: u32 = 0x0001_0000;

/// Is the service there? Needs no rights.
pub fn service_exists() -> bool {
    let Ok(scm) = driver::manager(SC_MANAGER_CONNECT) else {
        return false;
    };
    match driver::open(&scm, SERVICE, SERVICE_QUERY_STATUS) {
        Ok(_) => true,
        Err(e) => !missing(&e),
    }
}

fn missing(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32)
}

fn last() -> String {
    io::Error::last_os_error().to_string()
}

pub struct Windows;

impl Windows {
    /// `None` when there is no service.
    fn service(access: u32) -> Result<Option<Sc>, String> {
        let scm = driver::manager(SC_MANAGER_CONNECT).map_err(|e| e.to_string())?;
        match driver::open(&scm, SERVICE, access) {
            Ok(s) => Ok(Some(s)),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

impl Host for Windows {
    fn protect(&self, root: &Path) -> io::Result<()> {
        let sd = Descriptor::new(acl::FOLDER)?;
        let path = wide(root);
        // SAFETY: a NUL-terminated path and attributes that outlive the call.
        if unsafe { CreateDirectoryW(path.as_ptr(), &sd.attributes()) } != 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
            return Err(e);
        }
        // Only an administrator can have made it (Program Files), but its rights are ours again.
        let meta = std::fs::symlink_metadata(root)?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("a link or a file is in the way"));
        }
        let what = OWNER_SECURITY_INFORMATION
            | GROUP_SECURITY_INFORMATION
            | DACL_SECURITY_INFORMATION
            | PROTECTED_DACL_SECURITY_INFORMATION;
        // SAFETY: a NUL-terminated path and a valid descriptor.
        if unsafe { SetFileSecurityW(path.as_ptr(), what, sd.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn stop_service(&self) -> Result<(), String> {
        match Self::service(SERVICE_STOP | SERVICE_QUERY_STATUS)? {
            Some(s) => driver::stop(&s, Duration::from_secs(30)),
            None => Ok(()),
        }
    }

    fn delete_service(&self) -> Result<(), String> {
        let Some(s) = Self::service(DELETE)? else {
            return Ok(());
        };
        // SAFETY: an open service.
        unsafe {
            if DeleteService(s.0) != 0 || GetLastError() == ERROR_SERVICE_MARKED_FOR_DELETE {
                return Ok(());
            }
        }
        Err(last())
    }

    fn create_service(&self, exe: &Path) -> Result<(), String> {
        let scm = driver::manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)
            .map_err(|e| e.to_string())?;
        // Quoted: the path has a space in it.
        let command = wide(format!("\"{}\" service", exe.display()));
        let (name, display) = (wide(SERVICE), wide("PhoeCord Flow"));
        let null = std::ptr::null();
        // SAFETY: NUL-terminated strings; LocalSystem (no account name); no dependencies.
        let made = unsafe {
            CreateServiceW(
                scm.0,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                command.as_ptr(),
                null,
                std::ptr::null_mut(),
                null,
                null,
                null,
            )
        };
        let service = if !made.is_null() {
            Sc(made)
        } else {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(ERROR_SERVICE_EXISTS as i32) {
                return Err(e.to_string());
            }
            let s = driver::open(&scm, SERVICE, SERVICE_ALL_ACCESS).map_err(|e| e.to_string())?;
            let system = wide("LocalSystem");
            // SAFETY: as above.
            let ok = unsafe {
                ChangeServiceConfigW(
                    s.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_DEMAND_START,
                    SERVICE_ERROR_NORMAL,
                    command.as_ptr(),
                    null,
                    std::ptr::null_mut(),
                    null,
                    system.as_ptr(),
                    null,
                    display.as_ptr(),
                )
            };
            if ok == 0 {
                return Err(last());
            }
            s
        };
        let sd = Descriptor::new(acl::SERVICE).map_err(|e| e.to_string())?;
        let mut text = wide(
            "Runs winws2 for Discord while PhoeCord asks for it. Experimental; switched on in PhoeCord's setup.",
        );
        let mut privileges = wide(PRIVILEGES);
        let about = SERVICE_DESCRIPTIONW {
            lpDescription: text.as_mut_ptr(),
        };
        let keep = SERVICE_REQUIRED_PRIVILEGES_INFOW {
            pmszRequiredPrivileges: privileges.as_mut_ptr(),
        };
        // SAFETY: an open service; the structures and their strings outlive the calls.
        unsafe {
            if SetServiceObjectSecurity(service.0, DACL_SECURITY_INFORMATION, sd.as_ptr()) == 0
                || ChangeServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
                    (&raw const keep).cast(),
                ) == 0
            {
                return Err(last());
            }
            ChangeServiceConfig2W(
                service.0,
                SERVICE_CONFIG_DESCRIPTION,
                (&raw const about).cast(),
            );
        }
        Ok(())
    }

    fn clean_up(&self, root: &Path) {
        driver::end_strays(root);
        driver::unload(root);
    }

    fn remove(&self, root: &Path) -> io::Result<()> {
        let there = || root.symlink_metadata().is_ok();
        if !there() {
            return Ok(());
        }
        // A running program cannot be deleted, but it can be moved: it goes to Windows' own Temp
        // with its rights (administrators only) and is deleted at the next restart.
        if let Ok(me) = std::env::current_exe()
            && driver::inside(&me.to_string_lossy(), root)
        {
            let aside = windows_temp()?.join(format!("phoecord-flow-{}.old", std::process::id()));
            std::fs::rename(&me, &aside)?;
            let aside = wide(&aside);
            // SAFETY: a NUL-terminated path; no target means delete.
            unsafe {
                MoveFileExW(
                    aside.as_ptr(),
                    std::ptr::null(),
                    MOVEFILE_DELAY_UNTIL_REBOOT,
                )
            };
        }
        // Files of a process that has just ended stay locked for a moment.
        let mut tries = 0;
        while let Err(e) = std::fs::remove_dir_all(root) {
            tries += 1;
            if !there() {
                break;
            }
            if tries == 20 {
                return Err(e);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}

fn windows_temp() -> io::Result<std::path::PathBuf> {
    let mut buf = [0u16; 260];
    // SAFETY: the buffer's real length is given.
    if unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Path::new(&from_wide(&buf)).join("Temp"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_service_and_no_folder_are_fine() {
        // Reads only, whether Flow is installed here or not.
        let there = Windows::service(SERVICE_QUERY_STATUS).unwrap().is_some();
        assert_eq!(there, service_exists());
        let d = tempfile::tempdir().unwrap();
        Windows.remove(&d.path().join("nothing")).unwrap();
        let there = d.path().join("there");
        std::fs::create_dir_all(there.join("bin")).unwrap();
        std::fs::write(there.join("bin/x"), "x").unwrap();
        Windows.remove(&there).unwrap();
        assert!(!there.exists());
    }

    #[test]
    fn the_privilege_list_is_a_double_terminated_list() {
        let names: Vec<_> = PRIVILEGES.split('\0').collect();
        assert_eq!(names[names.len() - 2..], ["", ""]);
        assert!(names[..names.len() - 2].iter().all(|n| n.starts_with("Se")));
    }
}
