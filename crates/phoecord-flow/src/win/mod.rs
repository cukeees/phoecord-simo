//! Windows: the pipe, the service, winws2 and the driver, the protected folder, asking for rights.

pub mod acl;
pub mod driver;
pub mod elevate;
pub mod host;
pub mod pipe;
pub mod service;
pub mod winws;

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramFilesX64, FOLDERID_System, SHGetKnownFolderPath,
};
use windows_sys::core::GUID;

/// NUL-terminated UTF-16.
pub(crate) fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// The text up to the first NUL.
pub(crate) fn from_wide(s: &[u16]) -> OsString {
    let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    OsString::from_wide(&s[..end])
}

/// # Safety
/// `p` is null or a NUL-terminated string.
pub(crate) unsafe fn from_ptr(p: *const u16) -> OsString {
    if p.is_null() {
        return OsString::new();
    }
    let mut n = 0;
    // SAFETY: the caller's promise.
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        OsString::from_wide(std::slice::from_raw_parts(p, n))
    }
}

/// A kernel handle, closed on drop.
pub(crate) struct Handle(pub HANDLE);

// SAFETY: a kernel handle may be used from any thread.
unsafe impl Send for Handle {}
// SAFETY: as above.
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: an open handle this value owns.
        unsafe { CloseHandle(self.0) };
    }
}

/// A folder as Windows knows it, not as an environment variable of the user's says.
fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut p = std::ptr::null_mut();
    // SAFETY: the out pointer is freed below, also after an error, as documented.
    unsafe {
        let ok = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) >= 0;
        let path = ok.then(|| PathBuf::from(from_ptr(p)));
        CoTaskMemFree(p.cast());
        path.filter(|p| p.is_absolute())
    }
}

/// `%ProgramFiles%\PhoeCord Flow`.
pub fn root() -> Option<PathBuf> {
    Some(known_folder(&FOLDERID_ProgramFilesX64)?.join(crate::FOLDER))
}

pub fn system32() -> Option<PathBuf> {
    known_folder(&FOLDERID_System)
}

/// The machine itself is ARM64: WinDivert has no driver for it.
pub fn arm64() -> bool {
    use windows_sys::Win32::System::SystemInformation::IMAGE_FILE_MACHINE_ARM64;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
    let (mut process, mut native) = (0, 0);
    // SAFETY: both out pointers are valid.
    let known = unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, &mut native) != 0 };
    known && native == IMAGE_FILE_MACHINE_ARM64
}

/// For `phoecord-flow.exe`, before anything else: DLLs come from System32 only, now and later, and
/// the current folder is System32 too.
pub fn harden() {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories, SetDllDirectoryW,
    };
    // SAFETY: plain calls with constant arguments.
    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        SetDllDirectoryW([0].as_ptr());
    }
    if let Some(s) = system32() {
        let _ = std::env::set_current_dir(s);
    }
}
