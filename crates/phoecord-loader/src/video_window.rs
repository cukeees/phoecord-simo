//! PictureInPicture's window (task 2.3.18): a message's video in a small window of PhoeCord's
//! own, over the others, as Vencord's plugin gets from the browser's picture-in-picture.
//!
//! Phoenix draws its videos itself, so there is no browser video to hand over. [`open`] makes a
//! plain Win32 window instead (always on top, a tool window's small title bar, movable and
//! resizable, placed at the bottom right of the work area) on a thread of its own, and fills it
//! with a WebView2 page holding a `<video>` with the browser's own controls ([`page`]).
//!
//! WebView2 is the runtime Phoenix itself uses for its embeds: the client links the loader
//! statically and calls the runtime's `EmbeddedBrowserWebView.dll` (private recon note
//! `re-2-3-18-viewer-2498-2026-12-08.md` §6). [`open`] takes that DLL where the client already
//! loaded it, else where Microsoft's documented registry value says the runtime is (`pv` under
//! EdgeUpdate's `Clients\{F3017226-…}`), else the newest version folder of the runtime. The
//! environment is made with that DLL's `CreateWebViewEnvironmentWithOptionsInternal`, with the
//! arguments WebView2's own loader passes (`checkRunningInstance` true, the installed runtime, a
//! user data folder, no options), in a folder of PhoeCord's own (`<data>/webview`), so the
//! client's cookies and storage are never shared. A frame scripts hook (`hooks::frame_scripts`)
//! sees this environment too; its scripts only run in their own origins.
//!
//! Only videos on Discord's own hosts are played ([`allowed`]); the page allows media from those
//! and nothing else. One window at a time: a new video closes the open one. The window starts
//! the video at its beginning: the client's own player is not paused and its position is not
//! read (neither is located).
//!
//! Two processes open it: the loader inside the client on the in-process transport
//! (`entry.rs`), and `phoecord.exe` on the proxy transport, where the client's message menu runs
//! plugins in the proxy (`phoecord-cli`'s `main.rs`, the `player` feature). In the second the
//! client's copy of the runtime DLL is not loaded, so the registry or the folder finds it.
//!
//! **Not run on Phoenix** (2.5.1).

use phoecord_plugins::outside::Video;

/// The window's longer side, logical px (a browser's picture-in-picture window is about this).
pub const SIDE: u32 = 480;
/// The window's shorter side is never below this, so the controls fit.
pub const MIN_SIDE: u32 = 160;

/// Whether `url` may be played: `https` on Discord's attachment hosts (`cdn.discordapp.com`,
/// `media.discordapp.net`) or its media proxy for embeds (`images-ext-N.discordapp.net`), with no
/// spaces, quotes, angle brackets or control characters.
pub fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let proxy = host
        .strip_prefix("images-ext-")
        .and_then(|r| r.strip_suffix(".discordapp.net"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let known = matches!(host.as_str(), "cdn.discordapp.com" | "media.discordapp.net") || proxy;
    known
        && !url
            .chars()
            .any(|c| c.is_control() || matches!(c, ' ' | '"' | '\'' | '<' | '>' | '\\' | '`'))
}

/// The window's client size, logical px: the video's shape with its longer side at [`SIDE`]
/// (16:9 when its size is not known), neither side below [`MIN_SIDE`].
pub fn window_size(size: Option<(u32, u32)>) -> (u32, u32) {
    let Some((w, h)) = size.filter(|&(w, h)| w > 0 && h > 0) else {
        return (SIDE, SIDE * 9 / 16);
    };
    let long = f64::from(w.max(h));
    let scale =
        |n: u32| ((f64::from(n) * f64::from(SIDE) / long).round() as u32).clamp(MIN_SIDE, SIDE);
    (scale(w), scale(h))
}

/// `text` for a double-quoted HTML attribute.
fn attribute(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// The page of the window: the video filling it on black, with the browser's controls, playing
/// at once (muted if the browser refuses sound before a click), looping with `looping`. Its
/// content security policy allows media from Discord's hosts, its own inline style and script,
/// and nothing else.
pub fn page(url: &str, looping: bool) -> String {
    let looping = if looping { " loop" } else { "" };
    format!(
        concat!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\">",
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; ",
            "media-src https://cdn.discordapp.com https://media.discordapp.net ",
            "https://*.discordapp.net; style-src 'unsafe-inline'; script-src 'unsafe-inline'\">",
            "<style>html,body{{margin:0;height:100%;background:#000;overflow:hidden}}",
            "video{{display:block;width:100%;height:100%;object-fit:contain}}</style></head>",
            "<body><video id=\"v\" src=\"{url}\" controls autoplay playsinline{looping}></video>",
            "<script>const v=document.getElementById(\"v\");",
            "v.play().catch(()=>{{v.muted=true;v.play().catch(()=>{{}})}});</script>",
            "</body></html>"
        ),
        url = attribute(url),
        looping = looping,
    )
}

/// Opens `video` in the window (closing an open one); `false` when it is not allowed, the
/// runtime is not found, or this is not Windows. The window itself is made on its own thread;
/// a failure there is logged and closes it.
pub fn open(video: &Video) -> bool {
    if !allowed(&video.url) {
        return false;
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win::open(video)
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        false
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::{Video, page, window_size};
    use crate::webview::com::{
        CreateEnv, IID_CONTROLLER_DONE, IID_ENV_DONE, callback, create_env, refcount, slot, wide,
    };
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetMessageW, IDC_ARROW, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
        RegisterClassW, SPI_GETWORKAREA, SystemParametersInfoW, TranslateMessage, WM_CLOSE,
        WM_DESTROY, WM_SIZE, WNDCLASSW, WS_CAPTION, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPED,
        WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
    };
    use windows_sys::core::HRESULT;

    /// `ICoreWebView2Environment::CreateCoreWebView2Controller`.
    const ENV_CREATE_CONTROLLER: usize = 3;
    /// `ICoreWebView2Controller::put_Bounds`, `Close`, `get_CoreWebView2`.
    const CONTROLLER_PUT_BOUNDS: usize = 6;
    const CONTROLLER_CLOSE: usize = 24;
    const CONTROLLER_CORE_WEBVIEW: usize = 25;
    /// `ICoreWebView2::NavigateToString`.
    const WEBVIEW_NAVIGATE_TO_STRING: usize = 6;

    const CLASS: &str = "PhoeCordPictureInPicture";
    /// Space between the window and the work area's corner, logical px.
    const MARGIN: i32 = 24;

    /// The open window, null when none.
    static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static REGISTERED: AtomicBool = AtomicBool::new(false);

    thread_local! {
        /// The window's controller (on the window's thread), null until it arrives.
        static CONTROLLER: Cell<*mut c_void> = const { Cell::new(std::ptr::null_mut()) };
    }

    fn log(line: &str) {
        crate::log::Logger::from_env().log(line);
    }

    // ---- the window ----

    /// Fits the web view to the window's client area.
    fn fit(hwnd: HWND) {
        let controller = CONTROLLER.with(Cell::get);
        if controller.is_null() {
            return;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        type PutBounds = unsafe extern "system" fn(*mut c_void, RECT) -> HRESULT;
        // SAFETY: `hwnd` is this thread's window; `controller` a live controller we hold.
        unsafe {
            if GetClientRect(hwnd, &mut rect) == 0 {
                return;
            }
            let put: PutBounds = std::mem::transmute(slot(controller, CONTROLLER_PUT_BOUNDS));
            put(controller, rect);
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_SIZE => fit(hwnd),
            WM_DESTROY => {
                let controller = CONTROLLER.with(|c| c.replace(std::ptr::null_mut()));
                if !controller.is_null() {
                    type Close = unsafe extern "system" fn(*mut c_void) -> HRESULT;
                    // SAFETY: a live controller this thread holds a reference to.
                    unsafe {
                        let close: Close = std::mem::transmute(slot(controller, CONTROLLER_CLOSE));
                        close(controller);
                        refcount(controller, 2);
                    }
                }
                let _ = WINDOW.compare_exchange(
                    hwnd,
                    std::ptr::null_mut(),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
                return 0;
            }
            _ => {}
        }
        // SAFETY: the default handling of a message of this thread's window.
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    /// The controller arrived: keep it, fit it and show the page.
    fn on_controller(hwnd: HWND, page: &[u16], hr: HRESULT, controller: *mut c_void) {
        if hr < 0 || controller.is_null() {
            log(&format!("picture in picture: no web view ({hr:#x})"));
            // SAFETY: this thread's window.
            unsafe { DestroyWindow(hwnd) };
            return;
        }
        // SAFETY: the runtime hands over a live controller; the reference is the window's.
        unsafe { refcount(controller, 1) };
        CONTROLLER.with(|c| c.set(controller));
        fit(hwnd);
        type GetWebView = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
        type Navigate = unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT;
        let mut webview = std::ptr::null_mut();
        // SAFETY: a live controller; the web view it gives is released once used.
        unsafe {
            let get: GetWebView = std::mem::transmute(slot(controller, CONTROLLER_CORE_WEBVIEW));
            if get(controller, &mut webview) < 0 || webview.is_null() {
                log("picture in picture: the controller has no web view");
                return;
            }
            let navigate: Navigate = std::mem::transmute(slot(webview, WEBVIEW_NAVIGATE_TO_STRING));
            let hr = navigate(webview, page.as_ptr());
            if hr < 0 {
                log(&format!(
                    "picture in picture: the page was refused ({hr:#x})"
                ));
            }
            refcount(webview, 2);
        }
    }

    /// The environment arrived: ask it for a controller in `hwnd`.
    fn on_environment(hwnd: HWND, page: Vec<u16>, hr: HRESULT, env: *mut c_void) {
        if hr < 0 || env.is_null() {
            log(&format!(
                "picture in picture: no WebView2 environment ({hr:#x})"
            ));
            // SAFETY: this thread's window.
            unsafe { DestroyWindow(hwnd) };
            return;
        }
        let done = callback(IID_CONTROLLER_DONE, move |hr, controller| {
            on_controller(hwnd, &page, hr, controller)
        });
        type Create = unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> HRESULT;
        // SAFETY: a live environment; it takes its own reference to `done`, ours is dropped.
        unsafe {
            let create: Create = std::mem::transmute(slot(env, ENV_CREATE_CONTROLLER));
            let hr = create(env, hwnd, done);
            refcount(done, 2);
            if hr < 0 {
                log(&format!("picture in picture: no controller ({hr:#x})"));
                DestroyWindow(hwnd);
            }
        }
    }

    fn register_class(instance: *mut c_void) -> bool {
        if REGISTERED.load(Ordering::Acquire) {
            return true;
        }
        let class = wide(CLASS);
        // SAFETY: a class of this module, its name kept alive by the leak below.
        let atom = unsafe {
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.leak().as_ptr(),
            };
            RegisterClassW(&wc)
        };
        REGISTERED.store(atom != 0, Ordering::Release);
        atom != 0
    }

    /// The window's thread: the window, the environment, the message loop.
    fn run(create: CreateEnv, video: Video) {
        // SAFETY: this thread is new; it becomes a single-threaded apartment, as WebView2 needs.
        unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        // SAFETY: the loader's own module, for the window class.
        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
        if !register_class(instance) {
            log("picture in picture: the window class was not registered");
            // SAFETY: pairs with the call above.
            unsafe { CoUninitialize() };
            return;
        }
        let (w, h) = window_size(video.size);
        // SAFETY: plain Win32 queries; `area` and `frame` are ours.
        let hwnd = unsafe {
            let dpi = GetDpiForSystem().max(96) as i32;
            let px = |n: i32| n * dpi / 96;
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_VISIBLE;
            let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: px(w as i32),
                bottom: px(h as i32),
            };
            AdjustWindowRectEx(&mut frame, style, 0, ex);
            let (fw, fh) = (frame.right - frame.left, frame.bottom - frame.top);
            let mut area = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let (x, y) =
                if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0)
                    != 0
                {
                    (area.right - fw - px(MARGIN), area.bottom - fh - px(MARGIN))
                } else {
                    (px(MARGIN), px(MARGIN))
                };
            let class = wide(CLASS);
            let title = wide(&video.title);
            CreateWindowExW(
                ex,
                class.as_ptr(),
                title.as_ptr(),
                style,
                x,
                y,
                fw,
                fh,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            log("picture in picture: the window was not created");
            // SAFETY: pairs with the call above.
            unsafe { CoUninitialize() };
            return;
        }
        let old = WINDOW.swap(hwnd, Ordering::AcqRel);
        if !old.is_null() {
            // SAFETY: asks the other window's thread to close it.
            unsafe { PostMessageW(old, WM_CLOSE, 0, 0) };
        }

        let page = wide(&page(&video.url, video.looping));
        let data = crate::webview::data_folder();
        let _ = std::fs::create_dir_all(&data);
        let data = wide(&data.to_string_lossy());
        let done = callback(IID_ENV_DONE, move |hr, env| {
            on_environment(hwnd, page, hr, env)
        });
        // SAFETY: the runtime's export, with WebView2's loader's arguments: check for a running
        // instance, the installed runtime, our folder, no options; it takes its own reference
        // to `done`.
        let hr = unsafe { create(1, 0, data.as_ptr(), std::ptr::null_mut(), done) };
        // SAFETY: our reference to `done`.
        unsafe { refcount(done, 2) };
        if hr < 0 {
            log(&format!(
                "picture in picture: no WebView2 environment ({hr:#x})"
            ));
            // SAFETY: this thread's window.
            unsafe { DestroyWindow(hwnd) };
        }

        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: this thread's message loop; it ends with `PostQuitMessage` on `WM_DESTROY`.
        unsafe {
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            CoUninitialize();
        }
    }

    pub fn open(video: &Video) -> bool {
        let Some(create) = create_env() else {
            log("picture in picture: the WebView2 runtime was not found");
            return false;
        };
        let video = video.clone();
        std::thread::Builder::new()
            .name("phoecord-pip".into())
            .spawn(move || run(create, video))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_videos_on_discords_hosts_are_played() {
        assert!(allowed(
            "https://cdn.discordapp.com/attachments/1/2/clip.mp4?ex=1&is=2&hm=3"
        ));
        assert!(allowed(
            "https://media.discordapp.net/attachments/1/2/clip.webm"
        ));
        assert!(allowed(
            "https://images-ext-1.discordapp.net/external/x/https/media.tenor.com/a.mp4"
        ));
        assert!(allowed("https://CDN.discordapp.com/a.mp4"));
        assert!(!allowed("http://cdn.discordapp.com/a.mp4"));
        assert!(!allowed("https://cdn.discordapp.com.evil.example/a.mp4"));
        assert!(!allowed("https://images-ext-x.discordapp.net/a.mp4"));
        assert!(!allowed("https://media.tenor.com/a.mp4"));
        assert!(!allowed("https://cdn.discordapp.com/a.mp4\"><script>"));
        assert!(!allowed("https://cdn.discordapp.com/a b.mp4"));
    }

    #[test]
    fn the_window_takes_the_videos_shape() {
        assert_eq!(window_size(Some((1920, 1080))), (480, 270));
        assert_eq!(window_size(Some((720, 1280))), (270, 480));
        assert_eq!(window_size(Some((320, 240))), (480, 360));
        assert_eq!(window_size(Some((4000, 100))), (480, MIN_SIDE));
        assert_eq!(window_size(None), (480, 270));
        assert_eq!(window_size(Some((0, 10))), (480, 270));
    }

    #[test]
    fn the_page_plays_the_video_and_allows_only_discords_media() {
        let p = page("https://cdn.discordapp.com/a.mp4?ex=1&is=2", true);
        assert!(
            p.contains(r#"src="https://cdn.discordapp.com/a.mp4?ex=1&amp;is=2""#),
            "{p}"
        );
        assert!(p.contains(" controls autoplay playsinline loop>"));
        assert!(p.contains("default-src 'none'"));
        assert!(p.contains("media-src https://cdn.discordapp.com https://media.discordapp.net"));
        assert!(!page("https://cdn.discordapp.com/a.mp4", false).contains(" loop"));
        assert_eq!(attribute(r#"a"<b>&"#), "a&quot;&lt;b&gt;&amp;");
    }
}
