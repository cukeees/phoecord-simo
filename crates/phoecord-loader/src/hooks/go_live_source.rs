//! What InstantScreenshare shares (P.94): the setting read into a [`Source`], and the screen,
//! window or camera it names looked up at the moment of the start.
//!
//! The choices are kinds and names, not handles, because a window's or a monitor's handle is
//! another one after a restart:
//!
//! - **a screen by number**, counted from left to right, then from top to bottom, as the monitors
//!   are placed in Windows; the main screen is a choice of its own and the default;
//! - **the window in front**: the active one, or, while Discord itself is active, the next one
//!   below it;
//! - **a window by a part of its title**, the topmost one that has it;
//! - **a camera or capture card by its name**, or the first one when no name is given.
//!
//! What is not there is an error with its reason and nothing is shared: another screen or window
//! than the one asked for must never be shown instead. The reasons name no window titles, since
//! people post their `loader.log`.
//!
//! The ids are Discord's own (`phoecord_sigs::locate::go_live`): `screen-handle:{HMONITOR}`,
//! `window:{HWND}` and `camera:{device id}`.

// Looking a source up is Windows only, as Go Live is; the choosing is tested everywhere.
#![cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]

use phoecord_plugins::instant_screenshare::{
    SOURCE_CAMERA, SOURCE_FRONT, SOURCE_MAIN, SOURCE_SCREENS, SOURCE_TITLE,
};

/// What to share, as the settings say it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    MainScreen,
    /// The screen with this number, from 1.
    Screen(usize),
    /// The active window that is not Discord's.
    FrontWindow,
    /// The topmost window with this in its title.
    Titled(String),
    /// The camera or capture card with this name; empty for the first one.
    Camera(String),
    /// A value the setting does not have.
    Unknown,
}

impl Source {
    /// The source the settings `source` and `sourceName` name.
    pub fn of(kind: &str, name: &str) -> Source {
        let name = name.trim();
        match kind {
            SOURCE_MAIN => Source::MainScreen,
            SOURCE_FRONT => Source::FrontWindow,
            SOURCE_TITLE => Source::Titled(name.to_string()),
            SOURCE_CAMERA => Source::Camera(name.to_string()),
            _ => SOURCE_SCREENS
                .iter()
                .position(|&s| s == kind)
                .map_or(Source::Unknown, |at| Source::Screen(at + 1)),
        }
    }
}

/// A screen: its place on the desktop and its handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub left: i32,
    pub top: i32,
    pub handle: isize,
}

/// Screen number `n` of `screens`, from 1, counted from left to right.
pub fn screen(mut screens: Vec<Screen>, n: usize) -> Result<isize, String> {
    screens.sort_by_key(|s| (s.left, s.top));
    n.checked_sub(1)
        .and_then(|at| screens.get(at))
        .map(|s| s.handle)
        .ok_or_else(|| format!("there is no screen {n}, only {}", screens.len()))
}

/// The topmost of `windows` (handle and title, from top to bottom) with `part` in its title, in
/// any case.
pub fn titled(windows: &[(isize, String)], part: &str) -> Result<isize, String> {
    if part.is_empty() {
        return Err("no part of a window's title is set (sourceName)".into());
    }
    let part = part.to_lowercase();
    windows
        .iter()
        .find(|(_, title)| title.to_lowercase().contains(&part))
        .map(|&(handle, _)| handle)
        .ok_or_else(|| "no open window has the text of sourceName in its title".into())
}

/// A device of Discord's own list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// The one of `cameras` called `name`, in any case, else the first with `name` in its own; the
/// first of all for an empty `name`.
pub fn camera<'a>(cameras: &'a [Device], name: &str) -> Result<&'a Device, String> {
    let name = name.to_lowercase();
    let is = |whole: bool| {
        cameras.iter().find(|c| {
            let own = c.name.to_lowercase();
            if whole {
                own == name
            } else {
                own.contains(&name)
            }
        })
    };
    is(true).or_else(|| is(false)).ok_or_else(|| {
        format!(
            "Discord lists {} cameras and none has the name in sourceName",
            cameras.len()
        )
    })
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use win::on_desktop;

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::{Screen, Source, screen, titled};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GA_ROOT, GWL_EXSTYLE, GetAncestor, GetForegroundWindow, GetShellWindow,
        GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };

    /// The id of a screen or window `source`; a camera is Discord's to look up.
    pub fn on_desktop(source: &Source) -> Result<String, String> {
        match source {
            Source::MainScreen => {
                main_screen().ok_or_else(|| "Windows names no main screen".into())
            }
            Source::Screen(n) => screen(screens(), *n).map(screen_id),
            Source::FrontWindow => front().map(window_id),
            Source::Titled(part) => titled(&windows(), part).map(window_id),
            Source::Camera(_) => Err("a camera is no window".into()),
            Source::Unknown => Err("the setting `source` has a value that is not known".into()),
        }
    }

    fn screen_id(handle: isize) -> String {
        format!("screen-handle:{handle}")
    }

    fn window_id(handle: isize) -> String {
        format!("window:{handle}")
    }

    /// The main screen as Discord's own list of screens names it.
    pub(super) fn main_screen() -> Option<String> {
        // SAFETY: a plain query; the main monitor is the one that holds the origin.
        let monitor =
            unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) } as isize;
        (monitor > 0).then(|| screen_id(monitor))
    }

    fn screens() -> Vec<Screen> {
        unsafe extern "system" fn visit(
            monitor: HMONITOR,
            _: HDC,
            place: *mut RECT,
            list: LPARAM,
        ) -> i32 {
            // SAFETY: `list` is the `Vec` `screens` passed, `place` the monitor's rectangle.
            unsafe {
                (*(list as *mut Vec<Screen>)).push(Screen {
                    left: (*place).left,
                    top: (*place).top,
                    handle: monitor as isize,
                });
            }
            1
        }
        let mut list: Vec<Screen> = Vec::new();
        // SAFETY: `visit` uses its `LPARAM` only as the `Vec`, which outlives this call.
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(visit),
                &mut list as *mut Vec<Screen> as LPARAM,
            );
        }
        list
    }

    /// The title of a window that can be shared: another program's, shown, not minimized, with a
    /// title, and none of the helpers that lie over the screen without being a window to people
    /// (tool windows, overlays the mouse goes through, hidden store apps, the desktop).
    fn title(hwnd: HWND) -> Option<String> {
        let mut pid = 0;
        let mut cloaked = 0u32;
        let mut text = [0u16; 512];
        // SAFETY: plain queries on a window handle, each into a local of the size it is told. The
        // title is asked for only of another process's window, where Windows answers it itself.
        let len = unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if hwnd.is_null()
                || pid == GetCurrentProcessId()
                || hwnd == GetShellWindow()
                || IsWindowVisible(hwnd) == 0
                || IsIconic(hwnd) != 0
                || style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT) != 0
            {
                return None;
            }
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                return None;
            }
            GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32)
        };
        let len = usize::try_from(len).ok().filter(|&len| len > 0)?;
        Some(String::from_utf16_lossy(&text[..len.min(text.len())]))
    }

    /// The windows that can be shared, from top to bottom.
    pub(super) fn windows() -> Vec<(isize, String)> {
        unsafe extern "system" fn visit(hwnd: HWND, list: LPARAM) -> i32 {
            if let Some(title) = title(hwnd) {
                // SAFETY: `list` is the `Vec` `windows` passed.
                unsafe { (*(list as *mut Vec<(isize, String)>)).push((hwnd as isize, title)) };
            }
            1
        }
        let mut list: Vec<(isize, String)> = Vec::new();
        // SAFETY: `visit` uses its `LPARAM` only as the `Vec`, which outlives this call.
        unsafe {
            EnumWindows(
                Some(visit),
                &mut list as *mut Vec<(isize, String)> as LPARAM,
            )
        };
        list
    }

    /// The active window, or the topmost one when Discord or nothing that can be shared is active.
    fn front() -> Result<isize, String> {
        // SAFETY: plain queries; a null handle is asked about in `title`.
        let active = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) };
        if title(active).is_some() {
            return Ok(active as isize);
        }
        windows()
            .first()
            .map(|&(handle, _)| handle)
            .ok_or_else(|| "no window of another program is open".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_names_the_source() {
        assert_eq!(Source::of("main", "x"), Source::MainScreen);
        assert_eq!(Source::of("screen1", ""), Source::Screen(1));
        assert_eq!(Source::of("screen3", ""), Source::Screen(3));
        assert_eq!(Source::of("window", ""), Source::FrontWindow);
        assert_eq!(Source::of("title", " OBS "), Source::Titled("OBS".into()));
        assert_eq!(Source::of("camera", ""), Source::Camera(String::new()));
        // A typo must not share the main screen.
        assert_eq!(Source::of("screen9", ""), Source::Unknown);
        assert_eq!(Source::of("", ""), Source::Unknown);
    }

    #[test]
    fn screens_are_counted_from_left_to_right() {
        let at = |left, top, handle| Screen { left, top, handle };
        let all = vec![
            at(0, 0, 10),
            at(1920, 0, 30),
            at(-1280, 0, 20),
            at(0, -900, 40),
        ];
        let pick = |n| screen(all.clone(), n);
        assert_eq!(pick(1), Ok(20));
        assert_eq!(pick(2), Ok(40), "above the main one");
        assert_eq!(pick(3), Ok(10));
        assert_eq!(pick(4), Ok(30));
        assert_eq!(pick(5), Err("there is no screen 5, only 4".into()));
        assert!(pick(0).is_err());
    }

    #[test]
    fn the_topmost_window_with_the_text_is_taken() {
        let all = [
            (1, "Notes".to_string()),
            (2, "Блокнот - План".to_string()),
            (3, "My notes 2".to_string()),
        ];
        assert_eq!(titled(&all, "NOTES"), Ok(1));
        assert_eq!(titled(&all, "notes 2"), Ok(3));
        assert_eq!(titled(&all, "план"), Ok(2));
        assert!(titled(&all, "Paint").is_err());
        assert!(titled(&all, "").is_err(), "not just any window");
    }

    #[test]
    fn a_camera_is_found_by_its_name() {
        let device = |id: &str, name: &str| Device {
            id: id.into(),
            name: name.into(),
        };
        let all = [
            device("a", "Elgato HD60 X Audio"),
            device("b", "Elgato HD60 X"),
            device("c", "Webcam"),
        ];
        let id = |name| camera(&all, name).map(|c| c.id.as_str());
        assert_eq!(id("elgato hd60 x"), Ok("b"), "the whole name goes first");
        assert_eq!(id("Elgato"), Ok("a"));
        assert_eq!(id("webcam"), Ok("c"));
        assert_eq!(id(""), Ok("a"), "the first one");
        assert!(id("OBS").is_err());
        assert!(camera(&[], "").is_err());
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn the_desktop_is_read_without_harm() {
        // A session without a screen (a service) has none of these.
        if let Some(id) = win::main_screen() {
            let handle = id.strip_prefix("screen-handle:").unwrap();
            assert!(handle.parse::<i64>().is_ok_and(|h| h > 0), "{id}");
            assert!(on_desktop(&Source::Screen(1)).is_ok());
        }
        assert!(on_desktop(&Source::Screen(99)).is_err());
        assert!(win::windows().iter().all(|(_, title)| !title.is_empty()));
        assert!(on_desktop(&Source::Unknown).is_err());
        if let Ok(id) = on_desktop(&Source::FrontWindow) {
            let handle = id.strip_prefix("window:").unwrap();
            assert!(handle.parse::<i64>().is_ok(), "{id}");
        }
    }
}
