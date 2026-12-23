//! Handing a link to Windows (the browser, or an app's scheme): what the profile's buttons and the
//! plugins' menu entries open, in the client (an in-process launch) and in `phoecord.exe` (the
//! proxy transport, through the `player` feature).

use crate::ui::clipboard::{copy_text, paste_text};

/// Sets what plugins' menu entries do outside the client: open links and apps, copy texts, save
/// files and play videos. Called by whichever process runs the plugins: the DLL on an in-process
/// launch, `phoecord launch` on the proxy transport.
pub fn register_outside() {
    // ViewIcons' menu entries open their picture in the browser, as the profile's buttons do.
    phoecord_plugins::view_icons::set_opener(open_url);
    // The 2.4.14 entries: links open in the browser, texts go to the clipboard.
    phoecord_plugins::outside::set_opener(open_url);
    phoecord_plugins::outside::set_copier(copy_text);
    // P.42: QuickMention's mention goes into the message box, when the client is in front.
    phoecord_plugins::outside::set_paster(paste_text);
    // P.49: DirectFileDownload saves attachments to the Downloads folder.
    phoecord_plugins::outside::set_downloader(crate::download::start);
    // 2.3.18: PictureInPicture plays a video in a window of PhoeCord's own.
    phoecord_plugins::outside::set_player(crate::video_window::open);
    // ExportMessages writes its files to the Downloads folder and shows them there.
    phoecord_plugins::outside::set_exporter(crate::export_file::start);
    phoecord_plugins::outside::set_revealer(reveal);
    std::thread::spawn(|| {
        crate::export_file::clean(&crate::export_file::folder(), std::time::SystemTime::now())
    });
    // PdfPreview shows a PDF in a window of PhoeCord's own (WebView2's viewer: Windows only).
    #[cfg(all(windows, target_arch = "x86_64"))]
    phoecord_plugins::outside::set_pdf_viewer(crate::pdf_window::open);
    // P.26: AddAttachments asks for files in the system's open dialog.
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    phoecord_plugins::outside::set_picker(pick_files);
}

/// Shows the open dialog on a thread of its own (it waits for the user) and hands `done` the
/// files, read whole when they are at most `max` bytes together.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn pick_files(title: &str, max: u64, done: phoecord_plugins::outside::Picked) -> bool {
    let title = title.to_string();
    std::thread::Builder::new()
        .name("phoecord-pick-file".into())
        .spawn(move || {
            let paths = crate::ui::file_dialog::open_many(&title, ("All files", "*.*"));
            done(read_picked(&paths, max));
        })
        .is_ok()
}

/// The files at `paths` as [`pick_files`] hands them: none is read past `max` bytes in all, and one
/// that cannot be sent keeps the others back.
pub fn read_picked(paths: &[std::path::PathBuf], max: u64) -> phoecord_plugins::outside::Pick {
    use phoecord_plugins::outside::Pick;
    let mut files = Vec::new();
    let mut left = max;
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        let Ok(meta) = std::fs::metadata(path) else {
            return Pick::Unreadable { name };
        };
        if meta.len() > max {
            return Pick::TooLarge { name };
        }
        if meta.len() > left {
            return Pick::TooLargeTogether;
        }
        let Ok(data) = std::fs::read(path) else {
            return Pick::Unreadable { name };
        };
        // It may have grown since.
        let Some(rest) = left.checked_sub(data.len() as u64) else {
            return Pick::TooLargeTogether;
        };
        left = rest;
        files.push((name, data));
    }
    if files.is_empty() {
        Pick::Cancelled
    } else {
        Pick::Files(files)
    }
}

/// Shows the file at `path` in the system's file manager, selected where that is possible; on a
/// thread of its own. `false` when there is no such file.
pub fn reveal(path: &str) -> bool {
    let path = std::path::PathBuf::from(path);
    path.is_file()
        && std::thread::Builder::new()
            .name("phoecord-reveal".into())
            .spawn(move || show_in_folder(&path))
            .is_ok()
}

#[cfg(windows)]
fn show_in_folder(path: &std::path::Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: this thread is new and becomes an apartment, as the shell wants; the path ends with
    // a 0 and the item list is freed once used.
    unsafe {
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let item = ILCreateFromPathW(wide.as_ptr());
        if !item.is_null() {
            SHOpenFolderAndSelectItems(item, 0, std::ptr::null(), 0);
            ILFree(item);
        }
        if com {
            CoUninitialize();
        }
    }
}

#[cfg(not(windows))]
fn show_in_folder(path: &std::path::Path) {
    let mut command = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg("-R").arg(path);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path.parent().unwrap_or(path));
        c
    };
    let _ = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Whether `url` has no spaces or control characters.
fn plain(url: &str) -> bool {
    !url.chars().any(|c| c.is_control() || c == ' ')
}

/// Whether [`open_url`] opens `url`: an `https` link without spaces or control characters.
pub fn may_open(url: &str) -> bool {
    url.starts_with("https://") && plain(url)
}

/// Opens `url` in the default browser: what [`may_open`] lets through only (a picture of
/// Discord's CDN, as ViewIcons gives them, a page). `false` when refused.
pub fn open_url(url: &str) -> bool {
    may_open(url) && shell_open(url)
}

/// Opens the `track`, `artist` or `album` (`kind`) with this Spotify ID in Spotify's app, or on its
/// website where Windows knows no app for it (elsewhere always there: whether there is one cannot
/// be told). `false` when it failed.
#[cfg(feature = "dll")]
pub fn open_spotify(kind: &str, id: &str) -> bool {
    let (app, page) = spotify_links(kind, id);
    (has_spotify() && shell_open(&app)) || open_url(&page)
}

#[cfg(feature = "dll")]
fn spotify_links(kind: &str, id: &str) -> (String, String) {
    (
        format!("spotify:{kind}:{id}"),
        format!("https://open.spotify.com/{kind}/{id}"),
    )
}

/// Whether an app is registered for `spotify:` links.
#[cfg(feature = "dll")]
fn has_spotify() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{
            HKEY_CLASSES_ROOT, KEY_READ, RegCloseKey, RegOpenKeyExW,
        };
        let name: Vec<u16> = "spotify".encode_utf16().chain([0]).collect();
        let mut key = std::ptr::null_mut();
        // SAFETY: the name is NUL-terminated and lives through the call; the key is closed once.
        unsafe {
            let found = RegOpenKeyExW(HKEY_CLASSES_ROOT, name.as_ptr(), 0, KEY_READ, &mut key) == 0;
            if found {
                RegCloseKey(key);
            }
            found
        }
    }
    #[cfg(not(windows))]
    false
}

/// Hands `url` to the shell; `false` when it failed.
fn shell_open(url: &str) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (verb, target) = (wide("open"), wide(url));
        // SAFETY: both strings are NUL-terminated and live through the call; no window owns it.
        let done = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        done as usize > 32
    }
    // Linux (3.4.4): the desktop's opener, `xdg-open`, which hands the link to the default
    // browser or app and returns at once.
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .envs(crate::ui::clipboard::desktop_env())
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
    // macOS (P.89): `open` hands the link to the default browser or app and returns at once.
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = url;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugins::outside::Pick;

    #[cfg(feature = "dll")]
    #[test]
    fn a_spotify_link_opens_the_app_or_the_same_page() {
        let (app, page) = spotify_links("album", "A1");
        assert_eq!(app, "spotify:album:A1");
        assert_eq!(page, "https://open.spotify.com/album/A1");
        assert!(may_open(&page) && !may_open(&app));
    }

    #[test]
    fn picked_files_are_read_whole_unless_too_large() {
        let dir = std::env::temp_dir().join(format!("phoecord-pick-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.txt");
        std::fs::write(&path, b"hello").unwrap();
        let other = dir.join("b.txt");
        std::fs::write(&other, b"you").unwrap();
        let note = ("note.txt".to_string(), b"hello".to_vec());
        let one = [path.clone()];
        let both = [path.clone(), other];
        assert_eq!(read_picked(&[], 5), Pick::Cancelled);
        assert_eq!(read_picked(&one, 5), Pick::Files(vec![note.clone()]));
        assert_eq!(
            read_picked(&one, 4),
            Pick::TooLarge {
                name: "note.txt".into()
            }
        );
        assert_eq!(
            read_picked(&both, 8),
            Pick::Files(vec![note, ("b.txt".into(), b"you".to_vec())])
        );
        assert_eq!(read_picked(&both, 7), Pick::TooLargeTogether);
        assert_eq!(
            read_picked(&[path, dir.join("gone.txt")], 9),
            Pick::Unreadable {
                name: "gone.txt".into()
            }
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
