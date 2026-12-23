//! oneko's cat on screen (P.79): a small window of PhoeCord's own over the client, not an
//! element of the client's views, so it needs no signature and costs the client no redraws.
//!
//! Vencord's oneko puts a `position: fixed` element over Discord's page and moves it every
//! 100 ms toward the last mouse position over the page. Here a layered, click-through popup
//! owned by the client's main window (so it stays above that window, hides and shows with it)
//! takes the same place: every 100 ms the cat ([`crate::ui::oneko::Neko`]) steps toward the
//! cursor as last seen inside the main window's client area, in its logical pixels, and the
//! window shows its picture there, scaled by the window's DPI. The sprite sheet is the one
//! Vencord loads (`oneko.gif` at adryd325/oneko.js `14bab15a…`), fetched once per run.
//!
//! Started at client start when `[plugins.oneko]` is on ([`start`]); turning it off needs a
//! restart, as the other start-time parts.

/// Vencord's sprite sheet: 8 by 4 pictures of 32 px.
pub const SHEET_URL: &str = "https://raw.githubusercontent.com/adryd325/oneko.js/14bab15a755d0e35cd4ae19c931d96d306f99f42/oneko.gif";
/// The plugin's table in `config.toml`.
pub const ID: &str = "oneko";

/// Starts the cat on a thread of its own. Logs one line when it starts or why it does not.
#[cfg(all(windows, feature = "dll"))]
pub fn start() {
    let spawned = std::thread::Builder::new()
        .name("phoecord-oneko".into())
        .spawn(|| {
            // A panic must never unwind into the client's process.
            let _ = std::panic::catch_unwind(|| {
                let log = crate::log::Logger::from_env();
                if let Err(e) = win::run(&log) {
                    log.log(&format!("oneko: off ({e})"));
                }
            });
        });
    if let Err(e) = spawned {
        crate::log::Logger::from_env().log(&format!("oneko: off (thread not started: {e})"));
    }
}

#[cfg(all(windows, feature = "dll"))]
mod win {
    use crate::log::Logger;
    use crate::ui::oneko::{Neko, SIZE, frame_bgra};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        HWND, LPARAM, LRESULT, POINT, RECT, SIZE as WSIZE, WPARAM,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDC, HDC, HGDIOBJ, ReleaseDC, SelectObject,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, GW_OWNER,
        GetClientRect, GetCursorPos, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
        IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, RegisterClassExW, SW_HIDE,
        SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow,
        WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        WS_POPUP,
    };

    /// One step of the cat, as oneko.js' animation throttle.
    const TICK: Duration = Duration::from_millis(100);
    /// How long the main window is waited for.
    const WINDOW_WAIT: Duration = Duration::from_secs(120);
    /// The sheet's largest size taken.
    const MAX_SHEET: u64 = 1 << 20;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The sheet as RGBA pixels and its width.
    fn sheet() -> Result<(Vec<u8>, u32), String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        let mut resp = agent
            .get(super::SHEET_URL)
            .call()
            .map_err(|e| format!("sprite sheet not fetched: {e}"))?;
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(MAX_SHEET)
            .read_to_vec()
            .map_err(|e| format!("sprite sheet not read: {e}"))?;
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Gif)
            .map_err(|e| format!("sprite sheet not decoded: {e}"))?
            .to_rgba8();
        let width = img.width();
        Ok((img.into_raw(), width))
    }

    struct Search {
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` is the `&mut Search` `main_window` passed to `EnumWindows`.
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut pid = 0u32;
        // SAFETY: plain Win32 calls on a handle `EnumWindows` gave.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == search.pid
                && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null()
            {
                search.found = hwnd;
                return 0;
            }
        }
        1
    }

    /// This process's visible top-level window without an owner: the client's main window.
    fn main_window() -> Option<HWND> {
        let mut search = Search {
            // SAFETY: no arguments.
            pid: unsafe { GetCurrentProcessId() },
            found: std::ptr::null_mut(),
        };
        // SAFETY: `visit` only uses `lparam` as the `Search` that outlives this call.
        unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
        (!search.found.is_null()).then_some(search.found)
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: the default handling of a message the system sent this window.
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    /// The main window's client area on screen (physical pixels) and its scale.
    fn client(main: HWND) -> Option<(POINT, i32, i32, f64)> {
        let mut rect = RECT::default();
        let mut origin = POINT { x: 0, y: 0 };
        // SAFETY: plain Win32 calls on a live window handle.
        unsafe {
            if GetClientRect(main, &mut rect) == 0 || ClientToScreen(main, &mut origin) == 0 {
                return None;
            }
            let dpi = GetDpiForWindow(main);
            let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };
            Some((
                origin,
                rect.right - rect.left,
                rect.bottom - rect.top,
                scale,
            ))
        }
    }

    /// A 32-bit top-down DIB of `side` pixels in a memory DC, for `UpdateLayeredWindow`.
    struct Canvas {
        dc: HDC,
        bitmap: HGDIOBJ,
        old: HGDIOBJ,
        bits: *mut u8,
        side: i32,
    }

    impl Canvas {
        fn new(side: i32) -> Option<Canvas> {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: side,
                    biHeight: -side,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            // SAFETY: a screen-compatible memory DC and a DIB section selected into it; both are
            // released in `drop`.
            unsafe {
                let dc = CreateCompatibleDC(std::ptr::null_mut());
                if dc.is_null() {
                    return None;
                }
                let bitmap = CreateDIBSection(
                    dc,
                    &info,
                    DIB_RGB_COLORS,
                    &mut bits,
                    std::ptr::null_mut(),
                    0,
                );
                if bitmap.is_null() || bits.is_null() {
                    DeleteDC(dc);
                    return None;
                }
                let old = SelectObject(dc, bitmap);
                Some(Canvas {
                    dc,
                    bitmap,
                    old,
                    bits: bits.cast(),
                    side,
                })
            }
        }

        fn paint(&mut self, pixels: &[u8]) {
            let len = (self.side * self.side * 4) as usize;
            // SAFETY: the DIB section holds `side * side` 32-bit pixels.
            let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
            dst.copy_from_slice(&pixels[..len.min(pixels.len())]);
        }
    }

    impl Drop for Canvas {
        fn drop(&mut self) {
            // SAFETY: the objects `new` made, put back and deleted once.
            unsafe {
                SelectObject(self.dc, self.old);
                DeleteObject(self.bitmap);
                DeleteDC(self.dc);
            }
        }
    }

    /// A tiny xorshift for the idle animations' rolls (`Math.random` in oneko.js).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    pub fn run(log: &Logger) -> Result<(), String> {
        let (sheet, width) = sheet()?;
        let started = Instant::now();
        let main = loop {
            if let Some(main) = main_window() {
                break main;
            }
            if started.elapsed() > WINDOW_WAIT {
                return Err("the client's main window did not show".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        let class = wide("PhoeCordOneko");
        // SAFETY: a window class of this module, registered once per process run.
        let window = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                32,
                32,
                main,
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return Err("its window was not made".into());
        }
        log.log("oneko: the cat is on");
        let mut neko = Neko::default();
        let mut mouse = (0.0, 0.0);
        let mut canvas: Option<Canvas> = None;
        let mut shown = false;
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ started.elapsed().as_nanos() as u64 | 1);
        let mut msg = MSG::default();
        loop {
            // SAFETY: the message pump of this thread's own window.
            unsafe {
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if IsWindow(main) == 0 {
                    DestroyWindow(window);
                    return Ok(());
                }
            }
            // SAFETY: plain Win32 calls on live handles.
            let hidden = unsafe { IsIconic(main) != 0 || IsWindowVisible(main) == 0 };
            match (hidden, client(main)) {
                (false, Some((origin, w, h, scale))) => {
                    let mut cursor = POINT { x: 0, y: 0 };
                    // SAFETY: an out pointer to a local.
                    if unsafe { GetCursorPos(&mut cursor) } != 0 {
                        let (cx, cy) = (cursor.x - origin.x, cursor.y - origin.y);
                        // As `mousemove`, only while the cursor is over the page.
                        if (0..w).contains(&cx) && (0..h).contains(&cy) {
                            mouse = (f64::from(cx) / scale, f64::from(cy) / scale);
                        }
                    }
                    let (lw, lh) = (f64::from(w) / scale, f64::from(h) / scale);
                    neko.step(mouse, lw, lh, &mut || rng.next());
                    let side = (SIZE * scale).round().max(1.0) as i32;
                    if canvas.as_ref().is_none_or(|c| c.side != side) {
                        canvas = Canvas::new(side);
                    }
                    if let Some(canvas) = canvas.as_mut() {
                        canvas.paint(&frame_bgra(&sheet, width, neko.cell, side as u32));
                        let (lx, ly) = neko.corner();
                        let at = POINT {
                            x: origin.x + (lx * scale).round() as i32,
                            y: origin.y + (ly * scale).round() as i32,
                        };
                        let size = WSIZE { cx: side, cy: side };
                        let from = POINT { x: 0, y: 0 };
                        let blend = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: 255,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        // SAFETY: the layered window, the screen DC and the canvas's DC.
                        unsafe {
                            let screen = GetDC(std::ptr::null_mut());
                            UpdateLayeredWindow(
                                window, screen, &at, &size, canvas.dc, &from, 0, &blend, ULW_ALPHA,
                            );
                            ReleaseDC(std::ptr::null_mut(), screen);
                            if !shown {
                                ShowWindow(window, SW_SHOWNOACTIVATE);
                                shown = true;
                            }
                        }
                    }
                }
                _ => {
                    if shown {
                        // SAFETY: our own window.
                        unsafe { ShowWindow(window, SW_HIDE) };
                        shown = false;
                    }
                }
            }
            std::thread::sleep(TICK);
        }
    }
}
