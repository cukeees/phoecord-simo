//! FixImagesQuality's default mode on Phoenix (task 2.3.9): chat asks the media proxy for an
//! attached image at its original resolution instead of the size it is shown at.
//!
//! (Vencord: FixImagesQuality, by Nuckyz and Ven, GPL-3.0-or-later,
//! `src/plugins/fixImagesQuality/index.tsx`.) As there, an image larger than [`MAX_PIXELS`] is
//! asked for at that area, in its own shape. Not here: the image viewer loading the file from
//! the CDN, and the `animated` parameter, which the client sets itself.
//!
//! One function of Phoenix adds `format`, `quality`, `width`, `height` and `animated` to an
//! attachment's URL, fitting the original into the box it is drawn in; when the result is the
//! original size it leaves `width` and `height` out. Its detour calls the original with the same
//! arguments and then [`rewrite`]s the returned `String`, allocated by the client's own
//! allocator. Only a `media.discordapp.net/attachments/` URL that the client gave a size, with a
//! known original size, is changed; anything else, and any failure, keeps the client's URL.
//!
//! Windows x64, read statically on 0.1.0.2208 (private recon notes, 2.3.9) and **not run on
//! Phoenix** (2.5.1); `out` is the `String` record, which the function returns:
//!
//! | Where | Argument |
//! |:---|:---|
//! | `rcx` | `out` |
//! | `rdx`, `r8` | the URL (`ptr`, `len`) |
//! | `r9` | the original size, `Option<(u32, u32)>`: tag byte, width at 4, height at 8 |
//! | stack, four slots | the box, a scale, a flag and one more pointer; passed on untouched |
//!
//! On with `[plugins.fix_images_quality] enabled = true` unless `originalImagesInChat` is set
//! (then the network layer moves attachments to the CDN). Read once, when the loader starts.

use super::abi::Memory;
use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = "fix_images_quality";

/// Vencord's cap on what chat asks for: 2000 x 1200.
pub const MAX_PIXELS: u64 = 2000 * 1200;

const ATTACHMENTS: &str = "https://media.discordapp.net/attachments/";

/// Whether the user has the plugin on in its default mode.
pub fn wanted(cfg: &Config) -> bool {
    let original = cfg
        .plugins
        .get(ID)
        .and_then(|t| t.get("originalImagesInChat"))
        .and_then(|v| v.as_bool())
        == Some(true);
    cfg.is_enabled(ID) && !original
}

/// The original size at `ptr`, or `None` when the client does not know it or the record does
/// not look like one.
pub fn read_dims(mem: &dyn Memory, ptr: usize) -> Option<(u32, u32)> {
    let mut record = [0u8; 12];
    if ptr == 0 || !mem.read(ptr, &mut record) || record[0] != 1 {
        return None;
    }
    let word = |at: usize| u32::from_le_bytes(record[at..at + 4].try_into().unwrap_or_default());
    Some((word(4), word(8)))
}

/// The URL to use instead of `url`, or `None` to keep it. `original` is the image's own size.
pub fn rewrite(url: &str, original: Option<(u32, u32)>) -> Option<String> {
    let (width, height) = original.filter(|(w, h)| *w > 0 && *h > 0)?;
    if !url.starts_with(ATTACHMENTS) {
        return None;
    }
    let (url, fragment) = url.find('#').map_or((url, ""), |at| url.split_at(at));
    let (path, query) = url.split_once('?')?;
    let is_size = |p: &&str| p.starts_with("width=") || p.starts_with("height=");
    if !query.split('&').any(|p| is_size(&p)) {
        return None;
    }
    let mut params: Vec<String> = query
        .split('&')
        .filter(|p| !is_size(p))
        .map(str::to_string)
        .collect();
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        let shrink = (pixels as f64 / MAX_PIXELS as f64).sqrt();
        let side = |s: u32| (f64::from(s) / shrink).round().max(1.0) as u64;
        params.push(format!("width={}", side(width)));
        params.push(format!("height={}", side(height)));
    }
    let mark = if params.is_empty() { "" } else { "?" };
    Some(format!("{path}{mark}{}{fragment}", params.join("&")))
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{read_dims, rewrite};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use crate::hooks::gateway_send::{put_string, read_frame};
    use crate::hooks::guard::{Breaker, LogFn};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct State {
        /// The client's `__rust_alloc` and `__rust_dealloc`.
        allocator: (usize, usize),
        log: LogFn,
        breaker: Breaker,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static REFUSED: AtomicBool = AtomicBool::new(false);

    /// The four stack slots are words: only the callee knows what is in their upper bytes.
    type FormatFn = unsafe extern "C-unwind" fn(
        *mut usize,
        *const u8,
        usize,
        *const u8,
        usize,
        usize,
        usize,
        usize,
    ) -> *mut usize;

    /// Prepares the detour over the formatter at `target` (not active until the set is
    /// installed). Works once per process.
    ///
    /// # Safety
    /// `allocator` is the client's `__rust_alloc` / `__rust_dealloc`, and `target` is the entry
    /// of the attachment URL formatter, located by its signature, with enough relocatable bytes
    /// at its start.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        allocator: (usize, usize),
        log: LogFn,
    ) -> Result<(), HookError> {
        let state = State {
            allocator,
            log,
            breaker: Breaker::new(super::ID),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour(
                "the attachment URL detour is already prepared".into(),
            ));
        }
        // SAFETY: forwarded from the caller's contract; `format_url` has the signature and ABI
        // of the function it covers and passes every argument to it.
        let hook = unsafe { set.add(target as *const (), format_url as FormatFn as *const ()) }?;
        // Stored before the set is installed, so the detour never runs without it.
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    unsafe extern "C-unwind" fn format_url(
        out: *mut usize,
        url: *const u8,
        url_len: usize,
        dims: *const u8,
        area: usize,
        scale: usize,
        flag: usize,
        extra: usize,
    ) -> *mut usize {
        // Read before the call: the record is the caller's and is only borrowed for it.
        let original_size = read_dims(&ProcessMemory, dims as usize);
        // SAFETY: the trampoline of the function this detour covers, stored before the detour
        // was enabled; the arguments are the client's own.
        let returned = unsafe {
            let original: FormatFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(out, url, url_len, dims, area, scale, flag, extra)
        };
        replace(out as usize, original_size);
        returned
    }

    /// Rewrites the `String` the original just built at `out`.
    fn replace(out: usize, original_size: Option<(u32, u32)>) {
        let Some(state) = STATE.get() else { return };
        state.breaker.guard(
            &state.log,
            || (),
            || {
                let Some((cap, ptr, text)) = read_frame(&ProcessMemory, out) else {
                    return;
                };
                let Some(url) = std::str::from_utf8(&text)
                    .ok()
                    .and_then(|u| rewrite(u, original_size))
                else {
                    return;
                };
                let (alloc, dealloc) = state.allocator;
                // SAFETY: the client's allocator shims (`prepare`); `out` is the `String` the
                // original just wrote, owned by its caller; a rewritten URL is never empty.
                let put = unsafe { put_string(alloc, dealloc, out, cap, ptr, url.as_bytes()) };
                if !put && !REFUSED.swap(true, Ordering::Relaxed) {
                    (state.log)(&format!(
                        "{}: the client's allocator refused a URL; its own is kept",
                        super::ID
                    ));
                }
            },
        );
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::alloc::Layout;
        use std::hint::black_box;
        use std::sync::{Arc, Mutex};

        /// The allocation size to refuse; 0 refuses none.
        static REFUSE: AtomicUsize = AtomicUsize::new(0);

        extern "C" fn alloc(size: usize, align: usize) -> *mut u8 {
            if size == REFUSE.load(Ordering::Relaxed) {
                return std::ptr::null_mut();
            }
            // SAFETY: the test asks for non-zero sizes only.
            unsafe { std::alloc::alloc(Layout::from_size_align(size, align).unwrap()) }
        }

        extern "C" fn dealloc(ptr: *mut u8, size: usize, align: usize) {
            // SAFETY: every buffer here came from `alloc` with this layout.
            unsafe { std::alloc::dealloc(ptr, Layout::from_size_align(size, align).unwrap()) }
        }

        /// A stand-in with the formatter's signature: the URL, then the stack arguments (so the
        /// test sees they arrived) and a size.
        #[inline(never)]
        unsafe extern "C-unwind" fn stand_in(
            out: *mut usize,
            url: *const u8,
            url_len: usize,
            _dims: *const u8,
            area: usize,
            scale: usize,
            flag: usize,
            extra: usize,
        ) -> *mut usize {
            // SAFETY: the test passes a live string.
            let url = unsafe { std::slice::from_raw_parts(url, url_len) };
            let url = std::str::from_utf8(url).unwrap();
            let text = black_box(format!(
                "{url}?a={area}&s={scale}&f={flag}&x={extra}&width=4&height=3"
            ));
            let p = alloc(text.len(), 1);
            assert!(!p.is_null());
            // SAFETY: `p` holds `text.len()` bytes and `out` is a three-word record.
            unsafe {
                std::ptr::copy_nonoverlapping(text.as_ptr(), p, text.len());
                out.write(text.len());
                out.add(1).write(p as usize);
                out.add(2).write(text.len());
            }
            out
        }

        /// Calls the formatter for `url` and takes the `String` it left.
        fn formatted(url: &str, dims: Option<(u32, u32)>) -> String {
            let mut size = [0u32; 3];
            if let Some((w, h)) = dims {
                size = [1, w, h];
            }
            let f = black_box(stand_in as FormatFn);
            let mut record = [0usize; 3];
            let out = record.as_mut_ptr();
            // SAFETY: the stand-in reads the URL and writes the record.
            let returned = unsafe {
                f(
                    out,
                    url.as_ptr(),
                    url.len(),
                    size.as_ptr().cast(),
                    11,
                    22,
                    33,
                    44,
                )
            };
            assert_eq!(returned, out);
            let [cap, ptr, len] = record;
            // SAFETY: the record describes a live buffer of the test allocator.
            let text = unsafe {
                String::from_utf8(std::slice::from_raw_parts(ptr as *const u8, len).to_vec())
            }
            .unwrap();
            dealloc(ptr as *mut u8, cap, 1);
            text
        }

        /// The detour's state is one per process, so one test walks through every case.
        #[test]
        fn the_detour_rewrites_attachment_urls_and_is_removed() {
            let lines = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = lines.clone();
            let log: LogFn = Arc::new(move |l| sink.lock().unwrap().push(l.to_string()));
            let shims = (alloc as *const () as usize, dealloc as *const () as usize);
            let mut set = HookSet::new();
            // SAFETY: the stand-in has the formatter's signature.
            unsafe {
                prepare(&mut set, stand_in as FormatFn as usize, shims, log.clone()).unwrap();
                assert!(prepare(&mut set, 1, shims, log).is_err());
            }
            set.install_all().unwrap();

            let attachment = "https://media.discordapp.net/attachments/1/2/a.png";
            let rewritten = format!("{attachment}?a=11&s=22&f=33&x=44");
            let untouched = format!("{rewritten}&width=4&height=3");
            assert_eq!(formatted(attachment, Some((800, 600))), rewritten);
            assert_eq!(formatted(attachment, None), untouched);
            let other = "https://example.org/a.png";
            assert_eq!(
                formatted(other, Some((800, 600))),
                format!("{other}?a=11&s=22&f=33&x=44&width=4&height=3")
            );

            // The allocator refuses the rewritten URL's size only: the client keeps its own,
            // and it is logged once.
            assert!(lines.lock().unwrap().is_empty());
            REFUSE.store(rewritten.len(), Ordering::Relaxed);
            for _ in 0..2 {
                assert_eq!(formatted(attachment, Some((800, 600))), untouched);
            }
            REFUSE.store(0, Ordering::Relaxed);
            assert_eq!(lines.lock().unwrap().len(), 1);

            set.uninstall_all().unwrap();
            assert_eq!(formatted(attachment, Some((800, 600))), untouched);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::abi::Memory;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const BASE: &str = "https://media.discordapp.net/attachments/1/2/a.png";

    fn url(query: &str) -> String {
        format!("{BASE}{query}")
    }

    #[test]
    fn up_to_the_area_cap_the_size_is_dropped_and_the_rest_kept() {
        let got = rewrite(
            &url("?ex=1&is=2&hm=3&format=webp&quality=lossless&width=400&height=300#f"),
            Some((2000, 1200)),
        );
        assert_eq!(
            got,
            Some(url("?ex=1&is=2&hm=3&format=webp&quality=lossless#f"))
        );
    }

    #[test]
    fn a_query_that_was_only_the_size_goes_whole() {
        assert_eq!(
            rewrite(&url("?width=4&height=3"), Some((800, 600))),
            Some(url(""))
        );
    }

    #[test]
    fn above_the_cap_the_size_is_the_cap_s_area_in_the_original_s_shape() {
        // 4000 x 2400 is four times the cap: each side halves.
        assert_eq!(
            rewrite(
                &url("?ex=1&width=400&height=240&animated=true"),
                Some((4000, 2400))
            ),
            Some(url("?ex=1&animated=true&width=2000&height=1200"))
        );
    }

    #[test]
    fn extreme_shapes_never_ask_for_nothing() {
        let got = rewrite(&url("?width=4&height=1"), Some((u32::MAX, 1))).unwrap();
        assert!(
            got.ends_with("&height=1") || got.ends_with("?height=1"),
            "{got}"
        );
        assert!(!got.contains("width=0&"), "{got}");
        assert!(rewrite(&url("?width=4&height=3"), Some((u32::MAX, u32::MAX))).is_some());
    }

    #[test]
    fn anything_else_is_left_alone() {
        let sized = url("?width=4&height=3");
        assert_eq!(rewrite(&sized, None), None, "no original size");
        assert_eq!(rewrite(&sized, Some((0, 600))), None);
        assert_eq!(rewrite(&sized, Some((800, 0))), None);
        // The client asked for no size: nothing is added, not even above the cap.
        assert_eq!(rewrite(&url("?ex=1"), Some((8000, 6000))), None);
        assert_eq!(rewrite(&url(""), Some((800, 600))), None);
        // Another parameter that only ends like one of ours.
        assert_eq!(rewrite(&url("?maxwidth=4"), Some((800, 600))), None);
        for other in [
            "https://images-ext-1.discordapp.net/external/x/a.png?width=4&height=3",
            "https://cdn.discordapp.com/attachments/1/2/a.png?width=4&height=3",
            "https://media.discordapp.net/stickers/1.png?width=4&height=3",
        ] {
            assert_eq!(rewrite(other, Some((800, 600))), None, "{other}");
        }
    }

    struct Fake(Vec<u8>);
    impl Memory for Fake {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let Some(src) = addr
                .checked_sub(0x1000)
                .and_then(|off| self.0.get(off..off.checked_add(buf.len())?))
            else {
                return false;
            };
            buf.copy_from_slice(src);
            true
        }
    }

    #[test]
    fn the_original_size_is_read_only_when_it_is_there() {
        let record = |tag: u8| {
            // The bytes after the tag are padding and may hold anything.
            let mut r = vec![tag, 0xAA, 0xBB, 0xCC];
            r.extend(800u32.to_le_bytes());
            r.extend(600u32.to_le_bytes());
            Fake(r)
        };
        assert_eq!(read_dims(&record(1), 0x1000), Some((800, 600)));
        assert_eq!(read_dims(&record(0), 0x1000), None);
        assert_eq!(read_dims(&record(7), 0x1000), None, "not a tag");
        assert_eq!(read_dims(&record(1), 0x1001), None, "unreadable");
        assert_eq!(read_dims(&record(1), 0), None);
    }

    #[test]
    fn it_runs_with_the_plugin_on_and_its_default_mode() {
        fn config(text: &str) -> Config {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "phoecord-attachment-size-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.toml");
            std::fs::write(&path, text).unwrap();
            Config::load(&path).unwrap()
        }
        assert!(!wanted(&config("")));
        assert!(wanted(&config(
            "[plugins.fix_images_quality]\nenabled = true\n"
        )));
        assert!(!wanted(&config(
            "[plugins.fix_images_quality]\nenabled = true\noriginalImagesInChat = true\n"
        )));
    }
}
