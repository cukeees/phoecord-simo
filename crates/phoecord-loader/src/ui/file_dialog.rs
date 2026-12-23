//! Windows' open and save dialogs for the pages of PhoeCord's settings section (task 2.3.24):
//! the same dialog 2.3.3's install picks a package with. `comdlg32` is loaded from `System32` at
//! the first use only: the loader sideloads as a system DLL and must not add imports. Both calls
//! block until the user answers, so call them on a thread of PhoeCord's, never the client's UI
//! thread.

use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

type FileDialogFn = unsafe extern "system" fn(*mut OPENFILENAMEW) -> i32;

/// What a dialog offers: a name and its patterns, such as `("CSS theme", "*.css")`.
pub type Kind<'a> = (&'a str, &'a str);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// The existing file the user picks, `None` on cancel.
pub fn open(title: &str, kind: Kind<'_>) -> Option<PathBuf> {
    show(
        "GetOpenFileNameW\0",
        title,
        kind,
        "",
        None,
        OFN_FILEMUSTEXIST,
        std::ptr::null_mut(),
    )
    .and_then(|file| Some(PathBuf::from(text(file.split(|c| *c == 0).next()?))))
}

/// The existing files the user picks, none on cancel. The dialog stays over the other windows: on
/// the proxy transport `phoecord.exe` shows it, and Windows would leave it behind the client.
pub fn open_many(title: &str, kind: Kind<'_>) -> Vec<PathBuf> {
    let class = wide("STATIC");
    // SAFETY: the class is Windows' own and its name is NUL-terminated; no other pointer is given.
    // The window is never shown, only its place over the others counts for the dialog it owns.
    let owner = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    let file = show(
        "GetOpenFileNameW\0",
        title,
        kind,
        "",
        None,
        OFN_FILEMUSTEXIST | OFN_ALLOWMULTISELECT,
        owner,
    );
    if !owner.is_null() {
        // SAFETY: made above on this thread, and the dialog it owned is closed.
        unsafe { DestroyWindow(owner) };
    }
    file.map(|file| many(&file)).unwrap_or_default()
}

/// The files in what a dialog for several wrote: one whole path, or their folder and then each
/// name, every part NUL-terminated and the last followed by one more NUL.
fn many(file: &[u16]) -> Vec<PathBuf> {
    let mut parts = file.split(|c| *c == 0).take_while(|part| !part.is_empty());
    let Some(first) = parts.next() else {
        return Vec::new();
    };
    let first = PathBuf::from(text(first));
    let names: Vec<PathBuf> = parts.map(|name| first.join(text(name))).collect();
    if names.is_empty() { vec![first] } else { names }
}

fn text(wide: &[u16]) -> std::ffi::OsString {
    std::ffi::OsString::from_wide(wide)
}

/// Where the user wants a new file, offering `name`; `extension` (without the dot) is added to a
/// name typed without one. Windows asks before an existing file is picked. `None` on cancel.
pub fn save(title: &str, kind: Kind<'_>, name: &str, extension: &str) -> Option<PathBuf> {
    show(
        "GetSaveFileNameW\0",
        title,
        kind,
        name,
        Some(extension),
        OFN_OVERWRITEPROMPT,
        std::ptr::null_mut(),
    )
    .and_then(|file| Some(PathBuf::from(text(file.split(|c| *c == 0).next()?))))
}

/// What the dialog wrote, `None` on cancel.
fn show(
    function: &'static str,
    title: &str,
    (kind, patterns): Kind<'_>,
    name: &str,
    extension: Option<&str>,
    flags: u32,
    owner: HWND,
) -> Option<Vec<u16>> {
    let library = wide("comdlg32.dll");
    // SAFETY: both strings are NUL-terminated; the library is taken from `System32` only and
    // stays loaded.
    let address = unsafe {
        let module = LoadLibraryExW(
            library.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if module.is_null() {
            return None;
        }
        GetProcAddress(module, function.as_ptr())?
    };
    // SAFETY: `GetOpenFileNameW` and `GetSaveFileNameW` both have this signature.
    let dialog: FileDialogFn = unsafe { std::mem::transmute(address) };
    let title = wide(title);
    // Pairs of a name and its patterns, each NUL-terminated, then one more NUL.
    let filter = wide(&format!("{kind}\0{patterns}\0"));
    let extension = extension.map(wide);
    let mut file = vec![0u16; 32 * 1024];
    for (to, from) in file.iter_mut().zip(name.encode_utf16().take(255)) {
        *to = from;
    }
    // SAFETY: this thread is PhoeCord's own; the dialog's shell parts want an apartment. A
    // failure only means one was set already.
    unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    // SAFETY: an all-zero `OPENFILENAMEW` is its empty form.
    let mut ask: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ask.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ask.hwndOwner = owner;
    ask.lpstrTitle = title.as_ptr();
    ask.lpstrFilter = filter.as_ptr();
    ask.lpstrFile = file.as_mut_ptr();
    ask.nMaxFile = file.len() as u32;
    if let Some(e) = &extension {
        ask.lpstrDefExt = e.as_ptr();
    }
    ask.Flags = OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | flags;
    // SAFETY: every pointer in `ask` is to a buffer that outlives the call, of the length
    // given.
    if unsafe { dialog(&mut ask) } == 0 {
        return None;
    }
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_files_come_with_their_folder_first() {
        let paths = |s: &str| many(&s.encode_utf16().collect::<Vec<_>>());
        assert_eq!(
            paths("C:\\a b\\c.png\0\0\0"),
            [PathBuf::from("C:\\a b\\c.png")]
        );
        assert_eq!(
            paths("C:\\a b\0c.png\0d.txt\0\0\0"),
            [
                PathBuf::from("C:\\a b\\c.png"),
                PathBuf::from("C:\\a b\\d.txt")
            ]
        );
        assert!(paths("\0\0").is_empty());
    }
}
