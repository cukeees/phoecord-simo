//! MentionAvatars (task P.36): a user's avatar beside their @mention in messages.
//!
//! The chat model's markup walk (`phoecord_sigs::locate::mention_avatars`, read on Stable
//! 2.0.101321) turns a message's markup into text runs. A user mention becomes one run, `@name`,
//! pushed with `run(builder, text, len, style, link)`, whose link is `{kind: 6, id: user}` (0x40
//! bytes). A custom emoji becomes an inline item pushed with `inline(builder, item, style)`: the
//! 0x48-byte item is `{u64::MAX, name: String, id, animated: u8}`, which the walk moves into the
//! builder with the object replacement character in the text. The row's render draws such an
//! item as a picture from the custom emoji URL `url(out, media, id, animated, options) -> out`.
//!
//! The run detour pushes, before a user mention's run, an inline item of that kind whose id is
//! the user's (an empty name, animated, so it is drawn from `url`), with the mention's own style,
//! and notes the id ([`Avatars::show`]). The URL detour lets the original build its `String`, then
//! puts the avatar URL in its place for a noted id ([`Avatars::shown_url`]); every other id, a real
//! emoji's, keeps its URL. Snowflakes are unique across Discord, so a user id is never an emoji's.
//!
//! The run detour also carries RoleColorEverywhere's `chatMentions` ([`super::mention_colour`]).
//!
//! Checked live on Stable 2.0.101652 (proxy launch): the user's avatar is drawn before the
//! mention, real custom emoji keep their pictures. Not checked: what copying such a message's
//! text gives, and clicking the avatar. Off until `[plugins.mention_avatars] enabled = true`. Read when the client starts: a
//! change needs a client restart.

use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = "mention_avatars";

/// A user mention's link kind (`phoecord_sigs::locate::mention_avatars::USER_LINK`).
pub const USER_LINK: u64 = 6;

/// The bytes of an inline item.
pub const ITEM: usize = 0x48;

/// Whether the user switched it on.
pub fn wanted(cfg: &Config) -> bool {
    cfg.is_enabled(ID)
}

/// RoleColorEverywhere's `chatMentions` on at start (P.102): the same run push carries the
/// colour, so one detour serves both plugins.
pub fn colour_wanted(cfg: &Config) -> bool {
    cfg.is_enabled(COLOUR_ID) && crate::worker::plugin_flag(cfg, COLOUR_ID, "chatMentions", true)
}

/// RoleColorEverywhere's table in `config.toml`.
pub const COLOUR_ID: &str = "role_color_everywhere";

/// The user a run's link names, if it is a user mention's `{kind, id}`.
pub fn user_of(kind: u64, id: u64) -> Option<u64> {
    (kind == USER_LINK && id != 0).then_some(id)
}

/// The inline item of a custom emoji whose id is `user`: the custom-emoji niche (`u64::MAX`), an
/// empty name (`String { cap: 0, ptr: dangling 1, len: 0 }`, nothing to free), the id, animated.
pub fn avatar_item(user: u64) -> [u8; ITEM] {
    let mut item = [0u8; ITEM];
    let words: [u64; 5] = [u64::MAX, 0, 1, 0, user];
    for (slot, word) in item.as_chunks_mut::<8>().0.iter_mut().zip(words) {
        *slot = word.to_le_bytes();
    }
    item[0x28] = 1;
    item
}

#[cfg(all(native_hooks, target_arch = "x86_64"))]
pub use install::{Fns, attach, installed, prepare, prepare_configured};

#[cfg(all(native_hooks, target_arch = "x86_64", target_os = "linux"))]
mod highlight;
#[cfg(all(native_hooks, target_arch = "x86_64", target_os = "linux"))]
mod round;

#[cfg(all(native_hooks, target_arch = "x86_64"))]
mod install {
    use super::{ITEM, avatar_item, user_of};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    #[cfg(windows)]
    use crate::hooks::abi::Memory;
    use crate::hooks::client_string::{put_string, read_frame};
    use crate::hooks::guard::{Breaker, LogFn};
    use crate::hooks::mention_colour::StyleBuf;
    use crate::log::Logger;
    use phoecord_plugins::mention_avatars::{Avatars, shared_avatars};
    use phoecord_sigs::locate::mention_avatars::MentionAvatars;
    use phoecord_transport::config::{Config, Paths};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, OnceLock};

    /// `run(builder, text, len, style, link)`.
    type RunFn =
        unsafe extern "C-unwind" fn(*mut u8, *const u8, usize, *const u8, *const u8) -> usize;
    /// `inline(builder, item, style)`, moving the item.
    type InlineFn = unsafe extern "C-unwind" fn(*mut u8, *const u8, *const u8);
    /// `url(out, media, id, animated, options) -> out`.
    type UrlFn =
        unsafe extern "C-unwind" fn(*mut usize, *const u8, u64, u8, *const u8) -> *mut usize;

    /// The client's functions, as addresses in this process.
    #[derive(Clone, Copy, Debug)]
    pub struct Fns {
        pub inline: usize,
        /// `__rust_alloc` and `__rust_dealloc`.
        pub allocator: (usize, usize),
    }

    struct State {
        model: Arc<Avatars>,
        fns: Fns,
        log: LogFn,
        breaker: Breaker,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static RUN: AtomicUsize = AtomicUsize::new(0);
    static URL: AtomicUsize = AtomicUsize::new(0);
    static REFUSED: AtomicBool = AtomicBool::new(false);
    /// Which plugins the run detour serves: MentionAvatars, RoleColorEverywhere's `chatMentions`.
    static AVATARS: AtomicBool = AtomicBool::new(false);
    static COLOUR: AtomicBool = AtomicBool::new(false);
    static LOGGED: AtomicUsize = AtomicUsize::new(0);
    /// The resolver's colour slot on this build ([`crate::hooks::mention_colour::slot`]).
    static SLOT: AtomicUsize = AtomicUsize::new(0);

    /// A buffer with the alignment the client's values have.
    #[repr(C, align(16))]
    struct Buf([u8; ITEM]);

    /// Add both hooks to the caller's set. Linux installs them alongside the other UI hooks.
    /// Call [`installed`] only after the set has been installed successfully.
    ///
    /// # Safety
    /// `scan` must describe the running client mapped at `base`.
    pub unsafe fn prepare_configured(
        log: &Logger,
        set: &mut HookSet,
        scan: &crate::found::Scan<'_>,
        base: usize,
    ) -> Option<MentionAvatars> {
        let id = super::ID;
        let cfg = Config::load(&Paths::resolve().config).ok();
        let avatars = !crate::hooks::skip::skipped(id) && cfg.as_ref().is_some_and(super::wanted);
        // The colour was read on Windows only, on one build.
        let mut colour = cfg!(windows)
            && !crate::hooks::skip::skipped("mention_colour")
            && cfg.as_ref().is_some_and(super::colour_wanted);
        let slot = crate::hooks::mention_colour::slot(scan.build);
        SLOT.store(slot.unwrap_or(0), Ordering::Relaxed);
        if colour && slot.is_none() {
            log.log(&format!(
                "{}: chatMentions off (the client's colour method was not read on build {})",
                super::COLOUR_ID,
                scan.build
            ));
            colour = false;
        }
        if !avatars && !colour {
            return None;
        }
        let m = match scan.structural.map(|s| &s.targets.mention_avatars) {
            Some(Ok(m)) => *m,
            Some(Err(e)) => {
                log.log(&format!("{id}: off ({e})"));
                return None;
            }
            None => {
                log.log(&format!("{id}: off (no structural locators on this build)"));
                return None;
            }
        };
        let allocator = match scan.allocator() {
            Ok(found) => found,
            Err(e) => {
                log.log(&format!("{id}: off (no allocator: {e})"));
                return None;
            }
        };
        let fns = Fns {
            inline: base + m.inline_push,
            allocator: (
                base + allocator.rva as usize,
                base + allocator.target.dealloc_rva as usize,
            ),
        };
        let hook_log: LogFn = Arc::new(|line| Logger::from_env().log(line));
        if !attach(fns, shared_avatars(), hook_log, avatars, colour) {
            return None;
        }
        let before = set.len();
        // SAFETY: the structural locator identified the entries and checked their arguments;
        // `attach` has the matching inline push and allocator in this image.
        if let Err(e) = unsafe {
            prepare(
                set,
                base + m.run_push,
                avatars.then_some(base + m.emoji_url),
                colour.then_some(base + m.walk),
            )
        } {
            let _ = set.roll_back(before);
            log.log(&format!("{id}: not installed ({e})"));
            return None;
        }
        #[cfg(target_os = "linux")]
        if avatars
            && !crate::hooks::skip::skipped("mention_round")
            && scan.element_layout().is_ok()
            && let Some(img) = scan
                .structural
                .and_then(|s| s.targets.tweaks.img.as_ref().ok())
        {
            if let Some(at) = img.inline_media {
                // SAFETY: the optional preview renderer and Img style slot were located in this build.
                match unsafe { super::round::prepare(set, base + at, img.style_box, None) } {
                    Ok(()) => log.log("mention_avatars: prepared round inline images"),
                    Err(e) => log.log(&format!("{id}: keeping native preview sizing ({e})")),
                }
            }
            if let Some(chat) = m
                .chat
                .filter(|c| c.size == img.size && c.style_box == img.style_box)
            {
                // SAFETY: the chat renderer's square setter and conversion agree with
                // the GPUI Img layout. The source vtable belongs to this running image.
                match unsafe {
                    super::round::prepare(
                        set,
                        base + chat.render,
                        img.style_box,
                        Some(base + chat.source_vtable),
                    )
                } {
                    Ok(()) => {
                        log.log("mention_avatars: prepared round message images");
                        if !crate::hooks::skip::skipped("mention_highlight") {
                            // SAFETY: InlineBox, its collector and the checked Img are from this ELF.
                            unsafe {
                                super::highlight::prepare(set, log, base, m.highlight, img.size)
                            };
                        }
                    }
                    Err(e) => log.log(&format!("{id}: keeping native message sizing ({e})")),
                }
            } else {
                log.log("mention_avatars: no matching message image layout; keeping native message sizing");
            }
        }
        Some(m)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn model() -> Option<&'static Avatars> {
        STATE.get().map(|s| s.model.as_ref())
    }

    /// Report success only after both hooks went in.
    pub fn installed(log: &Logger, m: MentionAvatars) {
        if AVATARS.load(Ordering::Relaxed) {
            shared_avatars().mark_hooked();
            if crate::worker::in_process().is_none() {
                super::history::start(log);
            }
        }
        if COLOUR.load(Ordering::Relaxed) {
            log.log(&format!(
                "role_color_everywhere: chatMentions patched (walk {:#x}, run push {:#x})",
                m.walk, m.run_push
            ));
        }
        if AVATARS.load(Ordering::Relaxed) {
            log.log(&format!(
                "{}: patched (run push {:#x}, {} user runs, inline push {:#x}, emoji URL {:#x})",
                super::ID,
                m.run_push,
                m.user_runs,
                m.inline_push,
                m.emoji_url
            ));
        }
    }

    /// Gives the detours what they need. The first call wins; returns whether this was it.
    pub fn attach(fns: Fns, model: Arc<Avatars>, log: LogFn, avatars: bool, colour: bool) -> bool {
        AVATARS.store(avatars, Ordering::Relaxed);
        COLOUR.store(colour, Ordering::Relaxed);
        STATE
            .set(State {
                model,
                fns,
                log,
                breaker: Breaker::new(super::ID),
            })
            .is_ok()
    }

    /// Prepares the run detour, the URL detour (MentionAvatars) and the walk detour
    /// (`chatMentions`, Windows); not active until the set is installed.
    ///
    /// # Safety
    /// [`attach`] was called with the client's inline push and allocator shims; `run`, `url` and
    /// `walk` are the run push, the custom emoji URL and the markup walk the structural locator
    /// found in this image, checked for their arguments (the walk's six words were read on
    /// Windows only).
    pub unsafe fn prepare(
        set: &mut HookSet,
        run: usize,
        url: Option<usize>,
        walk: Option<usize>,
    ) -> Result<(), HookError> {
        if URL.load(Ordering::Acquire) != 0 || RUN.load(Ordering::Acquire) != 0 {
            return Err(HookError::Detour("already prepared".into()));
        }
        // The URL detour first: alone (the run's add failing, the set installed later by another
        // hook) it swaps nothing, as no id is noted. Each original is stored right after its add,
        // before any install, so a detour never runs without it.
        if let Some(url) = url {
            // SAFETY: forwarded from the caller's contract; each detour has the signature and ABI
            // of the function it covers and passes every argument on.
            let url_hook = unsafe { set.add(url as *const (), url_detour as UrlFn as *const ()) }?;
            URL.store(url_hook.original() as usize, Ordering::Release);
        }
        // The walk before the run push: without a walk there is no resolver, and no colour.
        #[cfg(all(windows, target_arch = "x86_64"))]
        if let Some(walk) = walk {
            use crate::hooks::mention_colour::{WalkFn, set_walk, walk_detour};
            // SAFETY: as above; the detour passes all six words and the result on.
            let hook = unsafe { set.add(walk as *const (), walk_detour as WalkFn as *const ()) }?;
            set_walk(hook.original() as usize);
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        let _ = walk;
        // SAFETY: as above.
        let run_hook = unsafe { set.add(run as *const (), run_detour as RunFn as *const ()) }?;
        RUN.store(run_hook.original() as usize, Ordering::Release);
        Ok(())
    }

    unsafe extern "C-unwind" fn run_detour(
        builder: *mut u8,
        text: *const u8,
        len: usize,
        style: *const u8,
        link: *const u8,
    ) -> usize {
        // The style the original gets: the run's own, or (chatMentions) a copy in a role colour.
        let mut coloured: Option<StyleBuf> = None;
        if let Some(state) = STATE.get() {
            state.breaker.guard(
                &state.log,
                || (),
                || {
                    let at = link as usize;
                    let (Some(kind), Some(id)) =
                        (ProcessMemory.word(at), ProcessMemory.word(at + 8))
                    else {
                        return;
                    };
                    let Some(user) = user_of(kind as u64, id as u64) else {
                        return;
                    };
                    if AVATARS.load(Ordering::Relaxed) {
                        state.model.show(user);
                        let item = Buf(avatar_item(user));
                        // SAFETY: the client's inline push for this builder type (the walk calls
                        // both on the same builder); the item is a custom emoji's, owning
                        // nothing, moved by the push; `style` is the run's, which both pushes
                        // only read, and the avatar gets it unchanged.
                        unsafe {
                            let inline: InlineFn = std::mem::transmute(state.fns.inline);
                            inline(builder, item.0.as_ptr(), style);
                        }
                    }
                    if COLOUR.load(Ordering::Relaxed) {
                        coloured = mention_style(style, user);
                        // The first few mentions say what the hook saw, for the live check.
                        if LOGGED.fetch_add(1, Ordering::Relaxed) < 8 {
                            (state.log)(&format!(
                                "role_color_everywhere: chatMentions walk {:#x}, recoloured {}",
                                crate::hooks::mention_colour::current(),
                                coloured.is_some()
                            ));
                        }
                    }
                },
            );
        }
        let style = coloured.as_ref().map_or(style, |c| c.0.as_ptr());
        // SAFETY: the trampoline of the run push, stored before the detour was enabled, with the
        // client's own arguments; a coloured copy of the style lives until the call returns.
        unsafe {
            let original: RunFn = std::mem::transmute(RUN.load(Ordering::Acquire));
            original(builder, text, len, style, link)
        }
    }

    /// The style of the user's mention drawn in their role colour, when `chatMentions` is on and
    /// the client's resolver has a colour for them.
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn mention_style(style: *const u8, user: u64) -> Option<StyleBuf> {
        use crate::hooks::mention_colour::{STYLE, colour_of, recoloured};
        use phoecord_plugins::role_color_everywhere::shared_options;
        if !shared_options().options().chat_mentions {
            return None;
        }
        let mut bytes = [0u8; STYLE];
        if !ProcessMemory.read(style as usize, &mut bytes) {
            return None;
        }
        recoloured(&bytes, colour_of(SLOT.load(Ordering::Relaxed), user)?)
    }

    #[cfg(not(all(windows, target_arch = "x86_64")))]
    fn mention_style(_style: *const u8, _user: u64) -> Option<StyleBuf> {
        None
    }

    unsafe extern "C-unwind" fn url_detour(
        out: *mut usize,
        media: *const u8,
        id: u64,
        animated: u8,
        options: *const u8,
    ) -> *mut usize {
        // SAFETY: the trampoline of the URL builder, stored before the detour was enabled, with
        // the client's own arguments.
        let returned = unsafe {
            let original: UrlFn = std::mem::transmute(URL.load(Ordering::Acquire));
            original(out, media, id, animated, options)
        };
        replace(out as usize, id);
        returned
    }

    /// Puts `id`'s avatar URL into the `String` at `out`, when `id` is a mention's avatar.
    fn replace(out: usize, id: u64) {
        let Some(state) = STATE.get() else { return };
        state.breaker.guard(
            &state.log,
            || (),
            || {
                let Some(url) = state.model.shown_url(id) else {
                    return;
                };
                let Some((cap, ptr, _)) = read_frame(&ProcessMemory, out) else {
                    return;
                };
                let (alloc, dealloc) = state.fns.allocator;
                // SAFETY: the client's allocator shims (`attach`); `out` is the `String` the
                // original just wrote, owned by its caller; the URL is never empty.
                let put = unsafe { put_string(alloc, dealloc, out, cap, ptr, url.as_bytes()) };
                if !put && !REFUSED.swap(true, Ordering::Relaxed) {
                    (state.log)(&format!(
                        "{}: the client's allocator refused a URL; the emoji's is kept",
                        super::ID
                    ));
                }
            },
        );
    }
}

#[cfg(all(native_hooks, target_arch = "x86_64"))]
mod history;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_user_link_names_a_user() {
        assert_eq!(user_of(6, 42), Some(42));
        assert_eq!(user_of(7, 42), None, "@everyone");
        assert_eq!(user_of(3, 42), None);
        assert_eq!(user_of(6, 0), None);
    }

    #[test]
    fn the_item_is_an_animated_custom_emoji_with_the_user_id_and_no_name() {
        let item = avatar_item(0x1122_3344_5566_7788);
        let word = |at: usize| u64::from_le_bytes(item[at..at + 8].try_into().unwrap());
        assert_eq!(word(0), u64::MAX, "the custom emoji niche");
        assert_eq!(
            (word(8), word(0x10), word(0x18)),
            (0, 1, 0),
            "an empty String"
        );
        assert_eq!(word(0x20), 0x1122_3344_5566_7788);
        assert_eq!(item[0x28], 1);
        assert!(item[0x29..].iter().all(|&b| b == 0));
    }
}
