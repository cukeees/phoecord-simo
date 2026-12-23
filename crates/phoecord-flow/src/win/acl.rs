//! Who may do what, as SDDL. SY = SYSTEM, BA = administrators, BU = users, IU = a user signed in at
//! this computer (or over Remote Desktop), NU = from the network, AN = anonymous.

use super::wide;
use std::io;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

/// The folder and all in it: administrators write, users read (PhoeCord reads the version).
/// Nothing is inherited from above.
pub const FOLDER: &str = "O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)";

/// The service: the signed-in user may start it (RP) and see whether it runs (LC). Not stop it, not
/// change it, not read or change its rights.
pub const SERVICE: &str =
    "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;LCRP;;;IU)";

/// The pipe: the signed-in user reads and writes; nobody over the network, no guest; and no process
/// below medium integrity (a browser's sandbox).
pub const PIPE: &str =
    "D:P(D;;GA;;;NU)(D;;GA;;;AN)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)S:(ML;;NWNRNX;;;ME)";

/// A security descriptor made from SDDL.
pub struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub fn new(sddl: &str) -> io::Result<Descriptor> {
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let text = wide(sddl);
        // SAFETY: a NUL-terminated string and a valid out pointer.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Descriptor(sd))
    }

    pub fn as_ptr(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }

    /// For a Create call; the handle it makes is not inherited. Keep `self` alive meanwhile.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion with LocalAlloc.
        unsafe { LocalFree(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;

    fn round(sddl: &str) -> String {
        let d = Descriptor::new(sddl).unwrap();
        let mut p = std::ptr::null_mut();
        // Owner, group, DACL and label.
        // SAFETY: a valid descriptor and out pointer; the text is freed after copying.
        unsafe {
            assert_ne!(
                ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    d.as_ptr(),
                    SDDL_REVISION_1,
                    0x17,
                    &mut p,
                    std::ptr::null_mut(),
                ),
                0
            );
            let s = super::super::from_ptr(p).into_string().unwrap();
            LocalFree(p.cast());
            s
        }
    }

    fn aces(sddl: &str) -> Vec<String> {
        round(sddl)
            .split('(')
            .skip(1)
            .map(|a| a.split(')').next().unwrap().to_string())
            .collect()
    }

    #[test]
    fn users_may_only_read_the_folder() {
        assert!(round(FOLDER).starts_with("O:BAG:BAD:P"));
        let a = aces(FOLDER);
        assert_eq!(a.len(), 3);
        // Read and execute, on files and folders below too.
        assert_eq!(a[2], "A;OICI;0x1200a9;;;BU");
    }

    #[test]
    fn a_user_may_only_start_and_query_the_service() {
        let a = aces(SERVICE);
        assert_eq!(a.len(), 3);
        // LC = SERVICE_QUERY_STATUS, RP = SERVICE_START.
        assert_eq!(a[2], "A;;LCRP;;;IU");
    }

    #[test]
    fn the_pipe_is_for_this_computer() {
        let a = aces(PIPE);
        assert_eq!(a[0], "D;;GA;;;NU");
        assert_eq!(a[1], "D;;GA;;;AN");
        assert_eq!(a[4], "A;;GWGR;;;IU");
        assert!(a[5].starts_with("ML;;NW"), "{}", a[5]);
        assert!(!a.iter().any(|a| a.ends_with(";WD") || a.ends_with(";AU")));
    }
}
