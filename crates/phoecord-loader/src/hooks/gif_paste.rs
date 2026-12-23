//! GifPaste: the picker's GIF send is taken, and the link goes into the message box instead.
//!
//! The hook point is
//! `ChatPaneView::chat_send_gif_link`, found by `phoecord_sigs::locate::gif_send`. Its third
//! argument points at the chosen link, a Rust `String` (capacity, bytes, length). The reference mod then
//! calls Phoenix's own insert into the message box, whose offsets nothing here has checked;
//! instead the link is put on the clipboard and Ctrl+V is sent to the client, which still has the
//! keyboard in the message box (`ui::clipboard::paste_text`, shared with QuickMention). The link stays on the clipboard afterwards. The send owns its
//! arguments and would drop them: not calling it leaks the link and a few of the GIF's strings,
//! once per chosen GIF.
//!
//! `[plugins.gif_paste]`, read once when the loader starts.

/// The plugin's table in `config.toml`.
pub const ID: &str = "gif_paste";
/// Longer than any GIF link the picker offers.
const LINK_MAX: usize = 4096;

/// The text a send of a `String` (`capacity`, `ptr`, `len` at `link`) would paste: a link
/// followed by a space. `None` when it does not read as a link.
///
/// # Safety
/// `link` is null, or points at a live `String`.
pub unsafe fn pasted(link: *const [usize; 3]) -> Option<String> {
    if link.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    let [capacity, ptr, len] = unsafe { link.read() };
    if ptr == 0 || len == 0 || len > LINK_MAX || len > capacity {
        return None;
    }
    // SAFETY: a live `String` holds `len` initialized bytes at `ptr`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
    let text = std::str::from_utf8(bytes).ok()?;
    text.starts_with("https://").then(|| format!("{text} "))
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use crate::hook::{HookError, HookSet};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// `chat_send_gif_link`'s argument words: more than it has on every desktop.
    type SendFn =
        unsafe extern "C" fn(usize, usize, *const [usize; 3], usize, usize, usize, usize, usize);

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn send(
        pane: usize,
        a1: usize,
        link: *const [usize; 3],
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
    ) {
        let taken = std::panic::catch_unwind(|| {
            // SAFETY: Phoenix passes the chosen GIF's link.
            let text = unsafe { super::pasted(link) }?;
            // The clipboard is set on this thread, before anything else can use it; Ctrl+V
            // follows once the picker has closed.
            crate::ui::clipboard::paste_text(&text).then_some(())
        })
        .ok()
        .flatten()
        .is_some();
        if !taken {
            // SAFETY: stored by `prepare` before the hook was installed; the original is run
            // with Phoenix's own arguments.
            unsafe {
                let original: SendFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
                original(pane, a1, link, a3, a4, a5, a6, a7);
            }
        }
    }

    /// Prepares the detour over the GIF send at `target`.
    ///
    /// # Safety
    /// `target` must be the entry of the GIF send, located by the structural locator, with
    /// enough relocatable bytes at its start.
    pub unsafe fn prepare(set: &mut HookSet, target: usize) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller's contract; `send` takes and passes on every
        // argument word.
        let hook = unsafe { set.add(target as *const (), send as SendFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Option<String> {
        let link = [text.len(), text.as_ptr() as usize, text.len()];
        // SAFETY: the words describe `text`, which lives through the call.
        unsafe { pasted(&link) }
    }

    #[test]
    fn a_link_is_pasted_with_a_space_and_anything_else_is_not_taken() {
        assert_eq!(
            read("https://tenor.com/view/x"),
            Some("https://tenor.com/view/x ".to_owned())
        );
        assert_eq!(read("javascript:alert(1)"), None);
        assert_eq!(read(""), None);
        // SAFETY: null is allowed.
        assert_eq!(unsafe { pasted(std::ptr::null()) }, None);
    }
}
