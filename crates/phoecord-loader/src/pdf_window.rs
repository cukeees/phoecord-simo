//! PdfPreview's window: a PDF attachment in a window of PhoeCord's own, drawn by the PDF viewer
//! of the WebView2 runtime (the one PictureInPicture's window uses, `webview`).
//!
//! The plugin fetches the file (Discord's attachment hosts only, at most
//! [`MAX_PDF`]) and hands over its bytes; this window never goes to the network. The bytes are
//! served to the web view from memory under one made-up address ([`address`], a name that cannot
//! exist), and:
//!
//! - every other request is answered 403 by us, so nothing in the file can load or tell anything;
//! - every navigation but that one is cancelled, new windows and links to other apps too, so a
//!   link in the file does nothing;
//! - scripts are off (the viewer reads the file's own as off as well), and so are script dialogs,
//!   web messages, developer tools, permissions and host objects;
//! - downloads are cancelled and the viewer's Save buttons are hidden;
//! - the web view is InPrivate, in PhoeCord's own folder: its cache lives in memory and goes with
//!   the window.
//!
//! A runtime that misses any of these ([`guard`](win)) shows no file: the window closes and the
//! link is opened in the browser, as it is where there is no runtime. One window at a time.
//! Windows x86-64 only.

use phoecord_plugins::outside::Pdf;

/// The largest file shown: the same as what a plugin may fetch.
pub const MAX_PDF: usize = 16 * 1024 * 1024;
/// The window's client size, logical px (less on a small screen).
pub const SIZE: (i32, i32) = (900, 1000);

/// Whether `data` is a PDF: its header within the first 1024 bytes, as PDF readers look for it.
pub fn is_pdf(data: &[u8]) -> bool {
    data[..data.len().min(1024)]
        .windows(5)
        .any(|w| w == b"%PDF-")
}

/// The address the file has inside the web view: a host under `.invalid` (reserved, it never
/// resolves), and the file's name for the viewer's title. Only letters, digits, `-` and `_` of
/// the name are kept.
pub fn address(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let safe: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(80)
        .collect();
    let safe = if safe.is_empty() { "file" } else { &safe };
    format!("https://pdf.phoecord.invalid/{safe}.pdf")
}

/// Whether the web view may go to or ask for `uri`: the file itself, nothing else. The viewer
/// may add a fragment (`#page=2`).
pub fn is_ours(uri: &str, address: &str) -> bool {
    uri.split('#').next() == Some(address)
}

/// Shows `pdf` in the window (closing an open one); `false` when it is not a PDF, is too large,
/// the runtime is not found, or this is not Windows. The window is made on its own thread; a
/// failure there is logged, closes it and opens the file's link in the browser.
pub fn open(pdf: Pdf) -> bool {
    if pdf.data.len() > MAX_PDF || !is_pdf(&pdf.data) {
        return false;
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        win::open(pdf)
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        false
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod win {
    use super::{SIZE, address, is_ours};
    use crate::webview::com::{
        CreateEnv, IID_CONTROLLER_DONE, IID_ENV_DONE, callback, create_env, handler, query,
        refcount, slot, wide,
    };
    use phoecord_plugins::outside::Pdf;
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use windows_sys::Win32::Foundation::{GlobalFree, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetMessageW, IDC_ARROW, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
        RegisterClassW, SPI_GETWORKAREA, SystemParametersInfoW, TranslateMessage, WM_CLOSE,
        WM_DESTROY, WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };
    use windows_sys::core::{GUID, HRESULT};

    const IID_ENV10: GUID = GUID::from_u128(0xee0eb9df_6f12_46ce_b53f_3f47b9c928e0);
    const IID_WEBVIEW4: GUID = GUID::from_u128(0x20d02d59_6df2_42dc_bd06_f98a694b1302);
    const IID_WEBVIEW18: GUID = GUID::from_u128(0x7a626017_28be_49b2_b865_3ba2b3522d90);
    const IID_SETTINGS7: GUID = GUID::from_u128(0x488dc902_35ef_42d2_bc7d_94b65c4bc49c);
    const IID_SETTINGS8: GUID = GUID::from_u128(0x9e6b0e8f_86ad_4e81_8147_a9b5edb68650);
    const IID_ON_NAVIGATION: GUID = GUID::from_u128(0x9adbe429_f36d_432b_9ddc_f8881fbd76e3);
    const IID_ON_NEW_WINDOW: GUID = GUID::from_u128(0xd4c185fe_c81c_4989_97af_2d3fa7ab5651);
    const IID_ON_PERMISSION: GUID = GUID::from_u128(0x15e1c6a3_c72a_4df3_91d7_d097fbec6bfd);
    const IID_ON_RESOURCE: GUID = GUID::from_u128(0xab00b74c_15f1_4646_80e8_e76341d25d71);
    const IID_ON_DOWNLOAD: GUID = GUID::from_u128(0xefedc989_c396_41ca_83f7_07f845a55724);
    const IID_ON_SCHEME: GUID = GUID::from_u128(0x74f712e0_8165_43a9_a13f_0cce597e75df);

    /// `ICoreWebView2Environment::CreateWebResourceResponse`; `…Environment10`'s
    /// `CreateCoreWebView2ControllerOptions` and `CreateCoreWebView2ControllerWithOptions`.
    const ENV_RESPONSE: usize = 4;
    const ENV10_OPTIONS: usize = 20;
    const ENV10_CREATE_CONTROLLER: usize = 21;
    /// `ICoreWebView2ControllerOptions::put_IsInPrivateModeEnabled`.
    const OPTIONS_PUT_IN_PRIVATE: usize = 6;
    /// `ICoreWebView2Controller::put_Bounds`, `Close`, `get_CoreWebView2`.
    const CONTROLLER_PUT_BOUNDS: usize = 6;
    const CONTROLLER_CLOSE: usize = 24;
    const CONTROLLER_CORE_WEBVIEW: usize = 25;
    /// `ICoreWebView2`, `…_4` and `…_18`.
    const WEBVIEW_SETTINGS: usize = 3;
    const WEBVIEW_NAVIGATE: usize = 5;
    const WEBVIEW_ON_NAVIGATION: usize = 7;
    const WEBVIEW_ON_PERMISSION: usize = 23;
    const WEBVIEW_ON_NEW_WINDOW: usize = 44;
    const WEBVIEW_ON_RESOURCE: usize = 55;
    const WEBVIEW_RESOURCE_FILTER: usize = 57;
    const WEBVIEW4_ON_DOWNLOAD: usize = 75;
    const WEBVIEW18_ON_SCHEME: usize = 117;
    /// `ICoreWebView2Settings`' `put_` of what is switched off: scripts, web messages, script
    /// dialogs, the status bar, developer tools, context menus, host objects.
    const SETTINGS_OFF: [usize; 7] = [4, 6, 8, 10, 12, 14, 16];
    /// `…Settings7::put_HiddenPdfToolbarItems`, and Save | SaveAs.
    const SETTINGS7_HIDE_PDF_ITEMS: usize = 34;
    const HIDDEN_ITEMS: i32 = 1 | 4;
    /// `…Settings8::put_IsReputationCheckingRequired`: SmartScreen would be asked about an
    /// address that does not exist.
    const SETTINGS8_REPUTATION: usize = 36;
    /// The events' arguments: `get_Uri` or `get_Request`, then what refuses it.
    const ARGS_FIRST: usize = 3;
    const NAVIGATION_CANCEL: usize = 8;
    const NEW_WINDOW_HANDLED: usize = 6;
    const PERMISSION_STATE: usize = 7;
    const PERMISSION_DENY: i32 = 2;
    const RESOURCE_RESPONSE: usize = 5;
    const DOWNLOAD_CANCEL: usize = 5;
    const DOWNLOAD_HANDLED: usize = 9;
    const SCHEME_CANCEL: usize = 7;

    const CLASS: &str = "PhoeCordPdfPreview";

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

    /// A COM object this holds a reference to.
    struct Com(*mut c_void);

    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: a live object whose reference is ours.
            unsafe { refcount(self.0, 2) };
        }
    }

    /// `fn(this, *mut Interface)`: a getter's object.
    ///
    /// # Safety
    /// `obj` is live and its `at` is a method with that signature.
    unsafe fn get(obj: *mut c_void, at: usize) -> Result<Com, HRESULT> {
        type F = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
        let mut out = std::ptr::null_mut();
        // SAFETY: the caller's contract.
        let hr = unsafe {
            let f: F = std::mem::transmute(slot(obj, at));
            f(obj, &mut out)
        };
        if hr < 0 || out.is_null() {
            Err(hr)
        } else {
            Ok(Com(out))
        }
    }

    /// `fn(this, i32)`: a `BOOL` or an enum put.
    ///
    /// # Safety
    /// As [`get`].
    unsafe fn put(obj: *mut c_void, at: usize, value: i32) -> Result<(), HRESULT> {
        type F = unsafe extern "system" fn(*mut c_void, i32) -> HRESULT;
        // SAFETY: the caller's contract.
        let hr = unsafe {
            let f: F = std::mem::transmute(slot(obj, at));
            f(obj, value)
        };
        if hr < 0 { Err(hr) } else { Ok(()) }
    }

    /// `fn(this, LPWSTR*)`: the text, freed.
    ///
    /// # Safety
    /// As [`get`].
    unsafe fn text(obj: *mut c_void, at: usize) -> Option<String> {
        type F = unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT;
        let mut out: *mut u16 = std::ptr::null_mut();
        // SAFETY: the caller's contract; the string ends with a 0 and is ours to free.
        unsafe {
            let f: F = std::mem::transmute(slot(obj, at));
            if f(obj, &mut out) < 0 || out.is_null() {
                return None;
            }
            let len = (0..).take_while(|&i| *out.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(out, len));
            CoTaskMemFree(out.cast());
            Some(s)
        }
    }

    /// `add_X(this, handler, *mut token)`.
    ///
    /// # Safety
    /// `obj` is live and its `at` adds a handler of `iid`.
    unsafe fn on(
        obj: *mut c_void,
        at: usize,
        iid: GUID,
        run: impl Fn(*mut c_void) + 'static,
    ) -> Result<(), HRESULT> {
        type F = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT;
        let ours = Com(handler(iid, run));
        let mut token = 0;
        // SAFETY: the caller's contract; the web view takes its own reference.
        let hr = unsafe {
            let f: F = std::mem::transmute(slot(obj, at));
            f(obj, ours.0, &mut token)
        };
        if hr < 0 { Err(hr) } else { Ok(()) }
    }

    /// `data` as an `IStream` of its own copy.
    fn stream(data: &[u8]) -> Option<Com> {
        // SAFETY: a new block of `data`'s size, written while locked; the stream takes it over
        // (it frees it with its last reference), or it is freed here.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
            if block.is_null() {
                return None;
            }
            let to = GlobalLock(block);
            if to.is_null() {
                GlobalFree(block);
                return None;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), to.cast::<u8>(), data.len());
            GlobalUnlock(block);
            let mut out = std::ptr::null_mut();
            if CreateStreamOnHGlobal(block, 1, &mut out) < 0 || out.is_null() {
                GlobalFree(block);
                return None;
            }
            Some(Com(out))
        }
    }

    /// `env`'s answer with this status, headers and body.
    fn response(
        env: *mut c_void,
        body: Option<&Com>,
        (status, reason): (i32, &str),
        headers: &str,
    ) -> Option<Com> {
        type F = unsafe extern "system" fn(
            *mut c_void,
            *mut c_void,
            i32,
            *const u16,
            *const u16,
            *mut *mut c_void,
        ) -> HRESULT;
        let (reason, headers) = (wide(reason), wide(headers));
        let mut out = std::ptr::null_mut();
        // SAFETY: a live environment; the strings end with a 0 and outlive the call.
        let hr = unsafe {
            let f: F = std::mem::transmute(slot(env, ENV_RESPONSE));
            f(
                env,
                body.map_or(std::ptr::null_mut(), |b| b.0),
                status,
                reason.as_ptr(),
                headers.as_ptr(),
                &mut out,
            )
        };
        (hr >= 0 && !out.is_null()).then_some(Com(out))
    }

    /// Answers one request of the web view: the file under its address, 403 for all else.
    fn answer(env: *mut c_void, pdf: &Pdf, ours: &str, args: *mut c_void) {
        // SAFETY: the event's live arguments (`ICoreWebView2WebResourceRequestedEventArgs`).
        let uri = unsafe {
            get(args, ARGS_FIRST)
                .ok()
                .and_then(|r| text(r.0, ARGS_FIRST))
        };
        let file = uri
            .filter(|u| is_ours(u, ours))
            .and_then(|_| stream(&pdf.data))
            .and_then(|body| {
                let headers = format!(
                    "Content-Type: application/pdf\r\nContent-Length: {}\r\n\
                     Cache-Control: no-store\r\nX-Content-Type-Options: nosniff",
                    pdf.data.len()
                );
                response(env, Some(&body), (200, "OK"), &headers)
            });
        let given = file.or_else(|| response(env, None, (403, "Forbidden"), ""));
        if let Some(r) = given {
            type F = unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT;
            // SAFETY: the live arguments take their own reference to the response.
            unsafe {
                let f: F = std::mem::transmute(slot(args, RESOURCE_RESPONSE));
                f(args, r.0);
            }
        }
    }

    /// Everything that keeps the file in (the module docs), then the file. Any part missing is
    /// an error, and the file is not shown.
    fn show(env: *mut c_void, webview: *mut c_void, pdf: Rc<Pdf>) -> Result<(), HRESULT> {
        let ours = address(&pdf.name);
        // SAFETY: a live web view and its settings, called by the slots of their interfaces; the
        // handlers only use the arguments they are given, and `env`, whose reference they hold.
        unsafe {
            let settings = get(webview, WEBVIEW_SETTINGS)?;
            for off in SETTINGS_OFF {
                put(settings.0, off, 0)?;
            }
            // These two are comfort, not safety: a download is cancelled below in any case.
            if let Some(s) = query(settings.0, &IID_SETTINGS7).map(Com) {
                let _ = put(s.0, SETTINGS7_HIDE_PDF_ITEMS, HIDDEN_ITEMS);
            }
            if let Some(s) = query(settings.0, &IID_SETTINGS8).map(Com) {
                let _ = put(s.0, SETTINGS8_REPUTATION, 0);
            }

            let at = ours.clone();
            on(
                webview,
                WEBVIEW_ON_NAVIGATION,
                IID_ON_NAVIGATION,
                move |args| {
                    if !text(args, ARGS_FIRST).is_some_and(|u| is_ours(&u, &at)) {
                        let _ = put(args, NAVIGATION_CANCEL, 1);
                        log("pdf preview: a link in the file was not followed");
                    }
                },
            )?;
            on(webview, WEBVIEW_ON_NEW_WINDOW, IID_ON_NEW_WINDOW, |args| {
                let _ = put(args, NEW_WINDOW_HANDLED, 1);
                log("pdf preview: a link in the file was not followed");
            })?;
            on(webview, WEBVIEW_ON_PERMISSION, IID_ON_PERMISSION, |args| {
                let _ = put(args, PERMISSION_STATE, PERMISSION_DENY);
            })?;
            let v4 = query(webview, &IID_WEBVIEW4).map(Com).ok_or(-1)?;
            on(v4.0, WEBVIEW4_ON_DOWNLOAD, IID_ON_DOWNLOAD, |args| {
                let _ = put(args, DOWNLOAD_CANCEL, 1);
                let _ = put(args, DOWNLOAD_HANDLED, 1);
            })?;
            // An older runtime has no such event; the cancelled navigation covers it there.
            if let Some(v18) = query(webview, &IID_WEBVIEW18).map(Com) {
                on(v18.0, WEBVIEW18_ON_SCHEME, IID_ON_SCHEME, |args| {
                    let _ = put(args, SCHEME_CANCEL, 1);
                })?;
            }

            refcount(env, 1);
            let env = Com(env);
            let at = ours.clone();
            on(webview, WEBVIEW_ON_RESOURCE, IID_ON_RESOURCE, move |args| {
                answer(env.0, &pdf, &at, args)
            })?;
            type Filter = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HRESULT;
            let filter: Filter = std::mem::transmute(slot(webview, WEBVIEW_RESOURCE_FILTER));
            let hr = filter(webview, wide("*").as_ptr(), 0);
            if hr < 0 {
                return Err(hr);
            }
            type Navigate = unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT;
            let navigate: Navigate = std::mem::transmute(slot(webview, WEBVIEW_NAVIGATE));
            let hr = navigate(webview, wide(&ours).as_ptr());
            if hr < 0 { Err(hr) } else { Ok(()) }
        }
    }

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

    /// No preview here: says why, closes the window and opens the link in the browser instead.
    fn give_up(hwnd: HWND, pdf: &Pdf, why: &str, hr: HRESULT) {
        log(&format!(
            "pdf preview: {why} ({hr:#x}); opened in the browser"
        ));
        crate::shell::open_url(&pdf.url);
        // SAFETY: this thread's window.
        unsafe { DestroyWindow(hwnd) };
    }

    /// The controller arrived: keep it, fit it and show the file.
    fn on_controller(hwnd: HWND, env: &Com, pdf: Rc<Pdf>, hr: HRESULT, controller: *mut c_void) {
        if hr < 0 || controller.is_null() {
            return give_up(hwnd, &pdf, "no web view", hr);
        }
        // SAFETY: the runtime hands over a live controller; the reference is the window's.
        unsafe { refcount(controller, 1) };
        CONTROLLER.with(|c| c.set(controller));
        fit(hwnd);
        // SAFETY: a live controller.
        let shown = unsafe { get(controller, CONTROLLER_CORE_WEBVIEW) }
            .and_then(|webview| show(env.0, webview.0, pdf.clone()));
        match shown {
            Ok(()) => log(&format!("pdf preview: shown ({} bytes)", pdf.data.len())),
            Err(hr) => give_up(hwnd, &pdf, "the runtime misses a protection", hr),
        }
    }

    /// The environment arrived: ask it for an InPrivate controller in `hwnd`.
    fn on_environment(hwnd: HWND, pdf: Rc<Pdf>, hr: HRESULT, env: *mut c_void) {
        if hr < 0 || env.is_null() {
            return give_up(hwnd, &pdf, "no WebView2 environment", hr);
        }
        let asked = || -> Result<(), HRESULT> {
            type Create =
                unsafe extern "system" fn(*mut c_void, HWND, *mut c_void, *mut c_void) -> HRESULT;
            // SAFETY: a live environment, called by its interfaces' slots; it takes its own
            // reference to the callback, which holds one to it.
            unsafe {
                let env10 = query(env, &IID_ENV10).map(Com).ok_or(-1)?;
                let options = get(env10.0, ENV10_OPTIONS)?;
                put(options.0, OPTIONS_PUT_IN_PRIVATE, 1)?;
                refcount(env, 1);
                let (held, file) = (Com(env), pdf.clone());
                let done = Com(callback(IID_CONTROLLER_DONE, move |hr, controller| {
                    on_controller(hwnd, &held, file, hr, controller)
                }));
                let create: Create = std::mem::transmute(slot(env10.0, ENV10_CREATE_CONTROLLER));
                let hr = create(env10.0, hwnd, options.0, done.0);
                if hr < 0 { Err(hr) } else { Ok(()) }
            }
        };
        if let Err(hr) = asked() {
            give_up(hwnd, &pdf, "no private web view", hr);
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

    /// The window, in the middle of the work area; null when it was not made.
    fn window(instance: *mut c_void, title: &str) -> HWND {
        // SAFETY: plain Win32 queries; `area` and `frame` are ours; the strings end with a 0.
        unsafe {
            let dpi = GetDpiForSystem().max(96) as i32;
            let px = |n: i32| n * dpi / 96;
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: px(SIZE.0),
                bottom: px(SIZE.1),
            };
            AdjustWindowRectEx(&mut frame, style, 0, 0);
            let (mut w, mut h) = (frame.right - frame.left, frame.bottom - frame.top);
            let mut area = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let (mut x, mut y) = (px(24), px(24));
            if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) != 0 {
                w = w.min(area.right - area.left);
                h = h.min(area.bottom - area.top);
                x = area.left + (area.right - area.left - w) / 2;
                y = area.top + (area.bottom - area.top - h) / 2;
            }
            let (class, title) = (wide(CLASS), wide(title));
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                x,
                y,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        }
    }

    /// The window's thread: the window, the environment, the message loop.
    fn run(create: CreateEnv, pdf: Pdf) {
        // SAFETY: this thread is new; it becomes a single-threaded apartment, as WebView2 needs.
        unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        // SAFETY: the loader's own module, for the window class.
        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
        let hwnd = if register_class(instance) {
            window(instance, &pdf.name)
        } else {
            std::ptr::null_mut()
        };
        if hwnd.is_null() {
            log("pdf preview: the window was not created; opened in the browser");
            crate::shell::open_url(&pdf.url);
            // SAFETY: pairs with the call above.
            unsafe { CoUninitialize() };
            return;
        }
        let old = WINDOW.swap(hwnd, Ordering::AcqRel);
        if !old.is_null() {
            // SAFETY: asks the other window's thread to close it.
            unsafe { PostMessageW(old, WM_CLOSE, 0, 0) };
        }

        let data = crate::webview::data_folder();
        let _ = std::fs::create_dir_all(&data);
        let data = wide(&data.to_string_lossy());
        let pdf = Rc::new(pdf);
        let file = pdf.clone();
        let done = Com(callback(IID_ENV_DONE, move |hr, env| {
            on_environment(hwnd, file, hr, env)
        }));
        // SAFETY: the runtime's export, with WebView2's loader's arguments (`video_window`); it
        // takes its own reference to `done`.
        let hr = unsafe { create(1, 0, data.as_ptr(), std::ptr::null_mut(), done.0) };
        drop(done);
        if hr < 0 {
            give_up(hwnd, &pdf, "no WebView2 environment", hr);
        }
        drop(pdf);

        // SAFETY: this thread's message loop; it ends with `PostQuitMessage` on `WM_DESTROY`.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            CoUninitialize();
        }
    }

    pub fn open(pdf: Pdf) -> bool {
        let Some(create) = create_env() else {
            log("pdf preview: the WebView2 runtime was not found");
            return false;
        };
        std::thread::Builder::new()
            .name("phoecord-pdf".into())
            .spawn(move || run(create, pdf))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pdf_of_a_fair_size_is_shown() {
        assert!(is_pdf(b"%PDF-1.7\n..."));
        assert!(is_pdf(b"\xef\xbb\xbf\n%PDF-1.4"));
        assert!(!is_pdf(b"<html>%PDF"));
        assert!(!is_pdf(b""));
        let mut late = vec![b' '; 2000];
        late.extend_from_slice(b"%PDF-1.7");
        assert!(!is_pdf(&late));
        let pdf = |data: Vec<u8>| Pdf {
            name: "a.pdf".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/a.pdf".into(),
            data,
        };
        assert!(!open(pdf(b"<html>".to_vec())));
        let mut big = b"%PDF-1.7".to_vec();
        big.resize(MAX_PDF + 1, 0);
        assert!(!open(pdf(big)));
    }

    #[test]
    fn the_file_has_an_address_that_cannot_exist_and_no_other_is_let_through() {
        let at = address("My report (1).pdf");
        assert_eq!(at, "https://pdf.phoecord.invalid/Myreport1.pdf");
        assert_eq!(
            address("../..\\?#.pdf"),
            "https://pdf.phoecord.invalid/file.pdf"
        );
        assert_eq!(
            address("отчёт.pdf"),
            "https://pdf.phoecord.invalid/file.pdf"
        );
        assert!(is_ours(&at, &at));
        assert!(is_ours(&format!("{at}#page=2"), &at));
        assert!(!is_ours(&format!("{at}?x=1"), &at));
        assert!(!is_ours(
            "https://example.com/#https://pdf.phoecord.invalid/",
            &at
        ));
        assert!(!is_ours("file:///C:/Windows/win.ini", &at));
        assert!(!is_ours("javascript:alert(1)", &at));
        assert!(!is_ours("", &at));
    }
}
