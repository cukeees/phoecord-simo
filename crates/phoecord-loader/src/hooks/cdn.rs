//! The picture URL hook (task 2.3.8): another picture for a user's banner and for an avatar
//! decoration; and (P.46, AlwaysAnimate) animated avatars, banners, group chat icons, server
//! icons and server banners.
//!
//! Phoenix builds a picture's URL with one function per kind of asset. Two are detoured. Each
//! detour calls the original with the same arguments and then, if
//! [`PictureOverrides`] has a URL for that user or asset, puts it in place of the returned
//! `String`, allocated by the client's own allocator. Without one, or when anything fails, the
//! client keeps what the original built.
//!
//! Windows x64, read statically on 0.1.0.2208 (private recon notes, 2.3.8) and **not run on
//! Phoenix** (2.5.1); `out` is the `String` record, which the function returns:
//!
//! | Builder | Arguments |
//! |:---|:---|
//! | user banner | `out, media_config, user_id, hash_ptr, hash_len, options` |
//! | avatar decoration | `out, media_config, asset_ptr, asset_len, options` |
//!
//! Open: whether the client asks for the banner of a user who has none (2.5.1).
//!
//! **Animated banners (#987).** Most of the client's banner surfaces (the profile's URL cache,
//! the popout and others) call the user banner builder twice: once for the still, and, only when
//! the hash starts with `a_` (and animation is allowed), once more with `+8` set; the picture
//! element then gets an animated source with the still as its fallback. With any other hash
//! there is no second call, and a GIF shows as a still. The detour swaps both URLs alike (it does
//! not look at the options), so USRBG gives its users an `a_` stand-in hash. Read statically on
//! Stable 2.0.101652 (the `a_` test is a `starts_with` on a two-byte literal right before the
//! second call).
//!
//! **AlwaysAnimate (P.46).** The avatar, user banner and channel icon builders take an options
//! record (`+0` size, `+4` scale, `+8` a byte: animation allowed, so an animated hash gives a
//! `.gif`; read statically, private recon notes, 2.3.8). With the `always_animate` plugin on at
//! start, their detours pass the original a copy of that record with `+8` set, so the client asks
//! for the animated picture everywhere, not only on hover. The client's own record is never
//! written. Not run on Phoenix (2.5.1).
//!
//! | Builder | Arguments |
//! |:---|:---|
//! | avatar | `out, media_config, user_id, hash_ptr, hash_len, discriminator_ptr, discriminator_len, options` |
//! | channel icon | `out, media_config, channel_id, hash_ptr, hash_len, options` |
//! | server icon | `out, media_config, guild_id, hash_ptr, hash_len, options, lossless: u8` |
//! | server banner | `out, media_config, guild_id, hash_ptr, hash_len, scale: f32, animated: u8` |
//!
//! The server icon builder (the rail, server cards, the server's own header) passes its options
//! record on to the shared URL formatter, which reads `+8` as the others do; its last byte asks
//! for a lossless WebP. The server banner builder makes its record itself, with its `animated`
//! argument at `+8`, so its detour passes `1` there. Read statically on 2.0.101321 (the
//! formatter's `cmp byte [options + 8], 1` before the `.gif` or `&animated=true` suffix).
//!
//! The URLs are not the whole story (#1010): `BaseUserProfileBanner` holds a still source and an
//! animated one and draws the animated one only while hovered. The still source is an image the
//! client does not tell to play, so it shows one frame whatever URL this hook handed out; the
//! profile header puts the animated picture there (an image told to play, the still as its
//! fallback) only when Phoenix's media policy says "play", and it asks the policy only when the
//! surface is not "hover only". The DM's user profile panel is hover only while it is not
//! hovered, so its banner stayed still. AlwaysAnimate's fourth tweak (`hooks::tweaks`,
//! `locate::animate::hover_patch`) makes the policy's hover gate ignore that flag.
//!
//! **EditUsers.** With the `edit_users` plugin on at start the avatar builder is detoured too, and
//! the avatar and banner set for a user go before every other picture of theirs. The avatar
//! builder also makes Discord's default avatar (a null hash), so a user without one is covered.
//! A server's own avatar has another builder: the plugin takes that hash out of what the client is
//! given instead. The pictures are read from the plugin's settings in this process
//! ([`PictureOverrides::set_edited`]), so nothing comes over the pipe for them.
//!
//! The USRBG and Decor plugins (task 3.2.7) fill the overrides from their databases while the
//! client runs, so the hook is installed when either is on at start, even with nothing to show
//! yet; the loader then marks the overrides hooked (`PictureOverrides::mark_hooked`), which lets
//! those plugins give users a banner or decoration in the client's data. Pictures can also be
//! named by hand in `config.toml`, read once, when the loader starts:
//!
//! ```toml
//! [plugins.picture_hook]
//! enabled = true
//! banners = { "123456789012345678" = "https://example.org/banner.png" }
//! decorations = { "an_asset" = "https://example.org/decoration.png" }
//! ```

use super::abi::Memory;
use crate::found::{LocatorError, PictureUrl, Scan};
use phoecord_plugins::picture_overrides::{Picture, PictureOverrides};
use phoecord_transport::config::Config;

/// The hook's table in `config.toml`.
pub const ID: &str = "picture_hook";

/// The longest decoration asset read; anything longer is a wrong reading.
const MAX_ASSET: usize = 256;

/// One detoured function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builder {
    UserBanner,
    Decoration,
    /// For AlwaysAnimate (P.46) and EditUsers.
    Avatar,
    /// For AlwaysAnimate only (P.46).
    ChannelIcon,
    /// For AlwaysAnimate only (P.46): the server icon of the rail and elsewhere.
    GuildIcon,
    /// For AlwaysAnimate only (P.46): the server banner over the channel list.
    GuildBanner,
}

impl Builder {
    /// The builders that swap pictures (USRBG, Decor, the config's table).
    pub const ALL: [Builder; 2] = [Builder::UserBanner, Builder::Decoration];
    /// The builders AlwaysAnimate needs.
    pub const ANIMATE: [Builder; 5] = [
        Builder::Avatar,
        Builder::UserBanner,
        Builder::ChannelIcon,
        Builder::GuildIcon,
        Builder::GuildBanner,
    ];

    /// The kind of picture this builder swaps; `None` for the ones only AlwaysAnimate detours.
    pub fn picture(self) -> Option<Picture> {
        match self {
            Builder::UserBanner => Some(Picture::Banner),
            Builder::Decoration => Some(Picture::Decoration),
            Builder::Avatar | Builder::ChannelIcon | Builder::GuildIcon | Builder::GuildBanner => {
                None
            }
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Builder::UserBanner => "user banner",
            Builder::Decoration => "avatar decoration",
            Builder::Avatar => "avatar",
            Builder::ChannelIcon => "channel icon",
            Builder::GuildIcon => "server icon",
            Builder::GuildBanner => "server banner",
        }
    }

    /// The entry of this builder in this build.
    pub fn locate(self, scan: &Scan<'_>) -> Result<u32, LocatorError> {
        let builds = match self {
            Builder::UserBanner => PictureUrl::UserBanner,
            Builder::Decoration => PictureUrl::DecorationPreset,
            Builder::Avatar => PictureUrl::Avatar,
            Builder::ChannelIcon => PictureUrl::ChannelIcon,
            Builder::GuildIcon => PictureUrl::GuildIcon,
            Builder::GuildBanner => PictureUrl::GuildBanner,
        };
        scan.picture_url(builds).map(|found| found.rva)
    }
}

/// The AlwaysAnimate plugin (P.46), which installs the hook on its own.
pub const ANIMATE_PLUGIN: &str = "always_animate";

/// The size of a builder's options record read and copied (`+0` u32, `+4` f32, `+8`, `+9`
/// bytes, padded to 4).
pub const OPTIONS: usize = 12;
/// The byte of the options record that allows an animated picture.
pub const ANIMATE_AT: usize = 8;

/// A copy of the options record `options` with animation allowed.
pub fn animated(mut options: [u8; OPTIONS]) -> [u8; OPTIONS] {
    options[ANIMATE_AT] = 1;
    options
}

/// The server banner's `animated` argument: allowed with AlwaysAnimate on, the client's own
/// otherwise.
pub fn banner_animated(client: u8, animate: bool) -> u8 {
    if animate { 1 } else { client }
}

/// The builders to detour for `cfg`: the swapping ones when a picture may be swapped, the avatar's
/// when users' avatars may be (`avatars`), the AlwaysAnimate ones when it is on; each once.
pub fn builders(swap: bool, avatars: bool, animate: bool) -> Vec<Builder> {
    let mut out: Vec<Builder> = Vec::new();
    let wanted = swap
        .then_some(Builder::ALL.as_slice())
        .into_iter()
        .chain(avatars.then_some([Builder::Avatar].as_slice()))
        .chain(animate.then_some(Builder::ANIMATE.as_slice()))
        .flatten();
    for b in wanted {
        if !out.contains(b) {
            out.push(*b);
        }
    }
    out
}

/// The built-in plugins that fill the overrides (task 3.2.7, EditUsers).
pub const PLUGINS: [&str; 3] = ["usrbg", "decor", EDIT_USERS];
/// The plugin that also changes avatars.
pub const EDIT_USERS: &str = phoecord_plugins::edit_users::PLUGIN_ID;

/// Whether one of [`PLUGINS`] is on.
pub fn plugins_on(cfg: &Config) -> bool {
    PLUGINS.iter().any(|id| cfg.is_enabled(id))
}

/// Whether the user switched the hook on, or a plugin that fills it, or AlwaysAnimate.
pub fn wanted(cfg: &Config) -> bool {
    cfg.is_enabled(ID) || plugins_on(cfg) || cfg.is_enabled(ANIMATE_PLUGIN)
}

/// How many of the configured pictures were taken.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Filled {
    pub accepted: usize,
    pub refused: usize,
}

/// Puts the pictures of `config.toml` into `model`, only while `[plugins.picture_hook]` is
/// enabled (USRBG or Decor alone install the hook, but never bring back pictures kept in a
/// switched-off table). A bad entry is counted and left out.
pub fn fill(cfg: &Config, model: &PictureOverrides) -> Filled {
    let mut filled = Filled::default();
    if !cfg.is_enabled(ID) {
        return filled;
    }
    let Some(table) = cfg.plugins.get(ID) else {
        return filled;
    };
    for key in ["banners", "decorations"] {
        let Some(value) = table.get(key) else {
            continue;
        };
        let Some(entries) = value.as_table() else {
            filled.refused += 1;
            continue;
        };
        for (name, url) in entries {
            let taken = url.as_str().is_some_and(|url| match key {
                "banners" => name.parse().is_ok_and(|user| model.set_banner(user, url)),
                _ => model.set_decoration(name, url),
            });
            if taken {
                filled.accepted += 1;
            } else {
                filled.refused += 1;
            }
        }
    }
    filled
}

/// Marks hooked the kind of each swapping builder whose detour is in, and only those.
pub fn mark_hooked(model: &PictureOverrides, on: &[Builder]) {
    for picture in on.iter().filter_map(|b| b.picture()) {
        model.mark_hooked(picture);
    }
}

/// The decoration asset the client passed, or `None` when it cannot be one.
pub fn read_asset(mem: &dyn Memory, ptr: usize, len: usize) -> Option<String> {
    if ptr == 0 || len == 0 || len > MAX_ASSET {
        return None;
    }
    let mut bytes = vec![0u8; len];
    if !mem.read(ptr, &mut bytes) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{attach, prepare, set_modes};

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{Builder, OPTIONS, animated, read_asset};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    use crate::hooks::abi::Memory;
    use crate::hooks::gateway_send::{put_string, read_frame};
    use crate::hooks::guard::{Breaker, LogFn};
    use phoecord_plugins::picture_overrides::PictureOverrides;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, OnceLock};

    struct State {
        model: Arc<PictureOverrides>,
        /// The client's `__rust_alloc` and `__rust_dealloc`.
        allocator: (usize, usize),
        log: LogFn,
        breaker: Breaker,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static BANNER: AtomicUsize = AtomicUsize::new(0);
    static DECORATION: AtomicUsize = AtomicUsize::new(0);
    static AVATAR: AtomicUsize = AtomicUsize::new(0);
    static CHANNEL_ICON: AtomicUsize = AtomicUsize::new(0);
    static GUILD_ICON: AtomicUsize = AtomicUsize::new(0);
    static GUILD_BANNER: AtomicUsize = AtomicUsize::new(0);
    static REFUSED: AtomicBool = AtomicBool::new(false);
    /// The first banner URL the client built, and the first override served, were logged (one
    /// line each for a live check, #978).
    static BANNER_BUILT: AtomicBool = AtomicBool::new(false);
    static BANNER_SERVED: AtomicBool = AtomicBool::new(false);
    /// The first avatar of EditUsers was logged.
    static AVATAR_SERVED: AtomicBool = AtomicBool::new(false);
    /// Whether AlwaysAnimate is on (set once, before the hooks are installed).
    static ANIMATE: AtomicBool = AtomicBool::new(false);
    /// Whether the banner detour swaps pictures (USRBG, Decor, the table).
    static SWAP: AtomicBool = AtomicBool::new(true);

    type BannerFn = unsafe extern "C-unwind" fn(
        *mut usize,
        *const u8,
        u64,
        *const u8,
        usize,
        *const u8,
    ) -> *mut usize;

    type DecorationFn = unsafe extern "C-unwind" fn(
        *mut usize,
        *const u8,
        *const u8,
        usize,
        *const u8,
    ) -> *mut usize;

    type AvatarFn = unsafe extern "C-unwind" fn(
        *mut usize,
        *const u8,
        u64,
        *const u8,
        usize,
        *const u8,
        usize,
        *const u8,
    ) -> *mut usize;

    type GuildIconFn = unsafe extern "C-unwind" fn(
        *mut usize,
        *const u8,
        u64,
        *const u8,
        usize,
        *const u8,
        u8,
    ) -> *mut usize;

    type GuildBannerFn = unsafe extern "C-unwind" fn(
        *mut usize,
        *const u8,
        u64,
        *const u8,
        usize,
        f32,
        u8,
    ) -> *mut usize;

    /// Sets what the detours do besides swapping: AlwaysAnimate (`animate`), and whether the
    /// banner's picture may be swapped at all (`swap`). Call before the set is installed.
    pub fn set_modes(animate: bool, swap: bool) {
        ANIMATE.store(animate, Ordering::Release);
        SWAP.store(swap, Ordering::Release);
    }

    /// `options` itself, or, with AlwaysAnimate on, a copy of it in `copy` with animation
    /// allowed. The client's record is only read.
    fn options_for(options: *const u8, copy: &mut [u8; OPTIONS]) -> *const u8 {
        if options.is_null() || !ANIMATE.load(Ordering::Acquire) {
            return options;
        }
        let mut read = [0u8; OPTIONS];
        if !ProcessMemory.read(options as usize, &mut read) {
            return options;
        }
        *copy = animated(read);
        copy.as_ptr()
    }

    /// Gives the detours what they need. The first call wins; returns whether this was it.
    pub fn attach(allocator: (usize, usize), model: Arc<PictureOverrides>, log: LogFn) -> bool {
        STATE
            .set(State {
                model,
                allocator,
                log,
                breaker: Breaker::new(super::ID),
            })
            .is_ok()
    }

    /// Prepares the detour of `builder` over the function at `target` (not active until the set
    /// is installed).
    ///
    /// # Safety
    /// [`attach`] was called with the client's own allocator shims, and `target` is the entry of
    /// `builder`'s function, located by its signature, with enough relocatable bytes at its start.
    pub unsafe fn prepare(
        set: &mut HookSet,
        builder: Builder,
        target: usize,
    ) -> Result<(), HookError> {
        let (detour, original) = match builder {
            Builder::UserBanner => (user_banner as BannerFn as *const (), &BANNER),
            Builder::Decoration => (decoration as DecorationFn as *const (), &DECORATION),
            Builder::Avatar => (avatar as AvatarFn as *const (), &AVATAR),
            Builder::ChannelIcon => (channel_icon as BannerFn as *const (), &CHANNEL_ICON),
            Builder::GuildIcon => (guild_icon as GuildIconFn as *const (), &GUILD_ICON),
            Builder::GuildBanner => (guild_banner as GuildBannerFn as *const (), &GUILD_BANNER),
        };
        if original.load(Ordering::Acquire) != 0 {
            return Err(HookError::Detour(format!(
                "the {} detour is already prepared",
                builder.name()
            )));
        }
        // SAFETY: forwarded from the caller's contract; each detour has the signature and ABI of
        // the function it covers and passes every argument to it.
        let hook = unsafe { set.add(target as *const (), detour) }?;
        // Stored before the set is installed, so a detour never runs without it.
        original.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    unsafe extern "C-unwind" fn user_banner(
        out: *mut usize,
        config: *const u8,
        user: u64,
        hash: *const u8,
        hash_len: usize,
        options: *const u8,
    ) -> *mut usize {
        let mut copy = [0u8; OPTIONS];
        let options = options_for(options, &mut copy);
        // SAFETY: the trampoline of the function this detour covers, stored before the detour
        // was enabled; the arguments are the client's own, `options` or a copy of its record
        // that lives through the call.
        let returned = unsafe {
            let original: BannerFn = std::mem::transmute(BANNER.load(Ordering::Acquire));
            original(out, config, user, hash, hash_len, options)
        };
        if SWAP.load(Ordering::Acquire) {
            if !BANNER_BUILT.swap(true, Ordering::Relaxed) {
                say(&format!(
                    "{}: the client built a user banner URL (first: user {user}, hash of {hash_len} bytes)",
                    super::ID
                ));
            }
            if replace(out as usize, |model| model.banner(user))
                && !BANNER_SERVED.swap(true, Ordering::Relaxed)
            {
                say(&format!(
                    "{}: picture URL served: user {user}'s banner override",
                    super::ID
                ));
            }
        }
        returned
    }

    /// One line in the hook's log, if the hook is attached; a logger that panics stays inside.
    fn say(line: &str) {
        if let Some(state) = STATE.get() {
            state.breaker.guard(&state.log, || (), || (state.log)(line));
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn avatar(
        out: *mut usize,
        config: *const u8,
        user: u64,
        hash: *const u8,
        hash_len: usize,
        discriminator: *const u8,
        discriminator_len: usize,
        options: *const u8,
    ) -> *mut usize {
        let mut copy = [0u8; OPTIONS];
        let options = options_for(options, &mut copy);
        // SAFETY: as in `user_banner`.
        let returned = unsafe {
            let original: AvatarFn = std::mem::transmute(AVATAR.load(Ordering::Acquire));
            original(
                out,
                config,
                user,
                hash,
                hash_len,
                discriminator,
                discriminator_len,
                options,
            )
        };
        if replace(out as usize, |model| model.avatar(user))
            && !AVATAR_SERVED.swap(true, Ordering::Relaxed)
        {
            say(&format!("{}: an edited user's avatar served", super::ID));
        }
        returned
    }

    unsafe extern "C-unwind" fn channel_icon(
        out: *mut usize,
        config: *const u8,
        channel: u64,
        hash: *const u8,
        hash_len: usize,
        options: *const u8,
    ) -> *mut usize {
        let mut copy = [0u8; OPTIONS];
        let options = options_for(options, &mut copy);
        // SAFETY: as in `user_banner`.
        unsafe {
            let original: BannerFn = std::mem::transmute(CHANNEL_ICON.load(Ordering::Acquire));
            original(out, config, channel, hash, hash_len, options)
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn guild_icon(
        out: *mut usize,
        config: *const u8,
        guild: u64,
        hash: *const u8,
        hash_len: usize,
        options: *const u8,
        lossless: u8,
    ) -> *mut usize {
        let mut copy = [0u8; OPTIONS];
        let options = options_for(options, &mut copy);
        // SAFETY: as in `user_banner`.
        unsafe {
            let original: GuildIconFn = std::mem::transmute(GUILD_ICON.load(Ordering::Acquire));
            original(out, config, guild, hash, hash_len, options, lossless)
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn guild_banner(
        out: *mut usize,
        config: *const u8,
        guild: u64,
        hash: *const u8,
        hash_len: usize,
        scale: f32,
        animated: u8,
    ) -> *mut usize {
        let animated = super::banner_animated(animated, ANIMATE.load(Ordering::Acquire));
        // SAFETY: as in `user_banner`; the record the original builds holds `animated` at `+8`.
        unsafe {
            let original: GuildBannerFn = std::mem::transmute(GUILD_BANNER.load(Ordering::Acquire));
            original(out, config, guild, hash, hash_len, scale, animated)
        }
    }

    unsafe extern "C-unwind" fn decoration(
        out: *mut usize,
        config: *const u8,
        asset: *const u8,
        asset_len: usize,
        options: *const u8,
    ) -> *mut usize {
        // SAFETY: as in `user_banner`.
        let returned = unsafe {
            let original: DecorationFn = std::mem::transmute(DECORATION.load(Ordering::Acquire));
            original(out, config, asset, asset_len, options)
        };
        replace(out as usize, |model| {
            model.decoration(&read_asset(&ProcessMemory, asset as usize, asset_len)?)
        });
        returned
    }

    /// Puts the override `find` knows, if any, into the `String` the original just built at `out`.
    /// Returns whether it did.
    fn replace(out: usize, find: impl FnOnce(&PictureOverrides) -> Option<String>) -> bool {
        let Some(state) = STATE.get() else {
            return false;
        };
        state.breaker.guard(
            &state.log,
            || false,
            || {
                let Some(url) = find(&state.model) else {
                    return false;
                };
                let Some((cap, ptr, _)) = read_frame(&ProcessMemory, out) else {
                    return false;
                };
                let (alloc, dealloc) = state.allocator;
                // SAFETY: the client's allocator shims (`attach`); `out` is the `String` the
                // original just wrote, owned by its caller; an accepted URL is never empty.
                let put = unsafe { put_string(alloc, dealloc, out, cap, ptr, url.as_bytes()) };
                if !put && !REFUSED.swap(true, Ordering::Relaxed) {
                    (state.log)(&format!(
                        "{}: the client's allocator refused a URL; its own is kept",
                        super::ID
                    ));
                }
                put
            },
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::alloc::Layout;
        use std::hint::black_box;
        use std::sync::Mutex;

        /// The allocation size to refuse; 0 refuses none.
        static REFUSE: AtomicUsize = AtomicUsize::new(0);
        static FREED: AtomicUsize = AtomicUsize::new(0);
        /// [`FREED`] and the detours are one per process: the tests that install them run one
        /// at a time, or one counts the other's frees.
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

        fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
            ONE_AT_A_TIME
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        extern "C" fn alloc(size: usize, align: usize) -> *mut u8 {
            if size == REFUSE.load(Ordering::Relaxed) {
                return std::ptr::null_mut();
            }
            // SAFETY: the test asks for non-zero sizes only.
            unsafe { std::alloc::alloc(Layout::from_size_align(size, align).unwrap()) }
        }

        extern "C" fn dealloc(ptr: *mut u8, size: usize, align: usize) {
            FREED.fetch_add(1, Ordering::Relaxed);
            // SAFETY: every buffer here came from `alloc` with this layout.
            unsafe { std::alloc::dealloc(ptr, Layout::from_size_align(size, align).unwrap()) }
        }

        /// What a client builder does: a `String` in its allocator, written to `out`.
        fn build(out: *mut usize, text: &str) -> *mut usize {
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

        // Stand-ins with the client functions' signatures.
        #[inline(never)]
        unsafe extern "C-unwind" fn banner_stand_in(
            out: *mut usize,
            _config: *const u8,
            user: u64,
            _hash: *const u8,
            hash_len: usize,
            options: *const u8,
        ) -> *mut usize {
            let text = format!("cdn/banner/{user}/{hash_len}/{}", options as usize);
            build(out, black_box(&text))
        }

        #[allow(clippy::too_many_arguments)]
        #[inline(never)]
        unsafe extern "C-unwind" fn avatar_stand_in(
            out: *mut usize,
            _config: *const u8,
            user: u64,
            _hash: *const u8,
            hash_len: usize,
            _discriminator: *const u8,
            discriminator_len: usize,
            options: *const u8,
        ) -> *mut usize {
            let text = format!(
                "cdn/avatar/{user}/{hash_len}/{discriminator_len}/{}",
                options as usize
            );
            build(out, black_box(&text))
        }

        fn avatar_of(user: u64) -> String {
            let f = black_box(avatar_stand_in as AvatarFn);
            let null = std::ptr::null();
            // SAFETY: the stand-in only writes the record.
            taken(|out| unsafe { f(out, null, user, null, 0, null, 4, 5 as *const u8) })
        }

        #[inline(never)]
        unsafe extern "C-unwind" fn decoration_stand_in(
            out: *mut usize,
            _config: *const u8,
            _asset: *const u8,
            asset_len: usize,
            options: *const u8,
        ) -> *mut usize {
            let text = format!("cdn/decoration/{asset_len}/{}", options as usize);
            build(out, black_box(&text))
        }

        /// Calls a builder and takes the `String` it left, freeing it as the client would.
        fn taken(call: impl FnOnce(*mut usize) -> *mut usize) -> String {
            let mut record = [0usize; 3];
            let out = record.as_mut_ptr();
            assert_eq!(call(out), out);
            let [cap, ptr, len] = record;
            // SAFETY: the record describes a live buffer of the test allocator.
            let text = unsafe {
                String::from_utf8(std::slice::from_raw_parts(ptr as *const u8, len).to_vec())
            }
            .unwrap();
            dealloc(ptr as *mut u8, cap, 1);
            text
        }

        fn banner(user: u64) -> String {
            let f = black_box(banner_stand_in as BannerFn);
            let null = std::ptr::null();
            // SAFETY: the stand-in only writes the record.
            taken(|out| unsafe { f(out, null, user, null, 3, 5 as *const u8) })
        }

        fn decoration_of(asset: &[u8], len: usize) -> String {
            let f = black_box(decoration_stand_in as DecorationFn);
            let null = std::ptr::null();
            // SAFETY: the stand-in only writes the record.
            taken(|out| unsafe { f(out, null, asset.as_ptr(), len, 5 as *const u8) })
        }

        #[inline(never)]
        unsafe extern "C-unwind" fn guild_icon_stand_in(
            out: *mut usize,
            _config: *const u8,
            guild: u64,
            _hash: *const u8,
            hash_len: usize,
            options: *const u8,
            lossless: u8,
        ) -> *mut usize {
            // SAFETY: the test passes a live 12-byte record.
            let animate = unsafe { *options.add(super::super::ANIMATE_AT) };
            let text = format!("cdn/icon/{guild}/{hash_len}/{animate}/{lossless}");
            build(out, black_box(&text))
        }

        #[inline(never)]
        unsafe extern "C-unwind" fn guild_banner_stand_in(
            out: *mut usize,
            _config: *const u8,
            guild: u64,
            _hash: *const u8,
            hash_len: usize,
            scale: f32,
            animated: u8,
        ) -> *mut usize {
            let text = format!("cdn/guild-banner/{guild}/{hash_len}/{scale}/{animated}");
            build(out, black_box(&text))
        }

        /// The server icon and banner detours pass every argument, the stack ones included, and
        /// allow animation in a copy of the record or in the banner's own argument. The client's
        /// record is left as it was. Needs no `attach`: neither swaps a picture.
        #[test]
        fn the_server_detours_allow_animation_and_pass_every_argument() {
            let _one = one_at_a_time();
            let mut set = HookSet::new();
            // SAFETY: each stand-in has its builder's signature.
            unsafe {
                prepare(
                    &mut set,
                    Builder::GuildIcon,
                    guild_icon_stand_in as GuildIconFn as usize,
                )
                .unwrap();
                prepare(
                    &mut set,
                    Builder::GuildBanner,
                    guild_banner_stand_in as GuildBannerFn as usize,
                )
                .unwrap();
            }
            set.install_all().unwrap();
            let record = [0x50u8, 0, 0, 0, 0, 0, 0x80, 0x3f, 0, 1, 0, 0];
            let icon = black_box(guild_icon_stand_in as GuildIconFn);
            let banner = black_box(guild_banner_stand_in as GuildBannerFn);
            let null = std::ptr::null();
            // SAFETY: the stand-ins only read the record and write the `String`.
            let call_icon =
                || taken(|out| unsafe { icon(out, null, 42, null, 34, record.as_ptr(), 1) });
            // SAFETY: as above.
            let call_banner = || taken(|out| unsafe { banner(out, null, 42, null, 34, 1.5, 0) });
            // AlwaysAnimate is off until `set_modes` says so: the client's own values.
            assert_eq!(call_icon(), "cdn/icon/42/34/0/1");
            assert_eq!(call_banner(), "cdn/guild-banner/42/34/1.5/0");
            ANIMATE.store(true, Ordering::Release);
            assert_eq!(call_icon(), "cdn/icon/42/34/1/1");
            assert_eq!(call_banner(), "cdn/guild-banner/42/34/1.5/1");
            assert_eq!(
                record[super::super::ANIMATE_AT],
                0,
                "the client's record is only read"
            );
            ANIMATE.store(false, Ordering::Release);
            set.uninstall_all().unwrap();
        }

        /// The detours' state is one per process, so one test walks through every case.
        #[test]
        fn the_detours_replace_only_what_has_an_override_and_are_removed() {
            let _one = one_at_a_time();
            let model = Arc::new(PictureOverrides::default());
            assert!(model.set_banner(7, "https://example.org/a-much-longer-banner-url.png"));
            assert!(model.set_decoration("a_asset", "https://e.org/d.png"));
            model.set_edited([(9, (Some("https://e.org/avatar.png".into()), None))].into());
            let lines = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = lines.clone();
            let log: LogFn = Arc::new(move |l| sink.lock().unwrap().push(l.to_string()));
            assert!(attach(
                (alloc as *const () as usize, dealloc as *const () as usize),
                model,
                log
            ));

            let mut set = HookSet::new();
            // SAFETY: each stand-in has its builder's signature.
            unsafe {
                prepare(
                    &mut set,
                    Builder::UserBanner,
                    banner_stand_in as BannerFn as usize,
                )
                .unwrap();
                prepare(
                    &mut set,
                    Builder::Decoration,
                    decoration_stand_in as DecorationFn as usize,
                )
                .unwrap();
                prepare(
                    &mut set,
                    Builder::Avatar,
                    avatar_stand_in as AvatarFn as usize,
                )
                .unwrap();
                assert!(prepare(&mut set, Builder::UserBanner, 1).is_err());
            }
            set.install_all().unwrap();

            // An override replaces the URL and frees the original's buffer (plus the caller's own).
            let before = FREED.load(Ordering::Relaxed);
            assert_eq!(
                banner(7),
                "https://example.org/a-much-longer-banner-url.png"
            );
            assert_eq!(FREED.load(Ordering::Relaxed), before + 2);
            assert_eq!(decoration_of(b"a_asset", 7), "https://e.org/d.png");

            // No override: every argument reached the original and its answer stays.
            let before = FREED.load(Ordering::Relaxed);
            assert_eq!(banner(8), "cdn/banner/8/3/5");
            assert_eq!(FREED.load(Ordering::Relaxed), before + 1);
            assert_eq!(decoration_of(b"other", 5), "cdn/decoration/5/5");
            // A length that cannot be an asset's is not read.
            assert_eq!(
                decoration_of(b"a_asset", usize::MAX),
                format!("cdn/decoration/{}/5", usize::MAX)
            );
            // One line each, once: the first banner built and the first override served.
            {
                let mut said = lines.lock().unwrap();
                assert_eq!(said.len(), 2, "{said:?}");
                assert!(said[0].contains("built a user banner URL (first: user 7"));
                assert!(said[1].contains("picture URL served: user 7's banner override"));
                said.clear();
            }
            // An edited user's avatar, a user without one of their own (a null hash) too.
            assert_eq!(avatar_of(9), "https://e.org/avatar.png");
            assert_eq!(avatar_of(8), "cdn/avatar/8/0/4/5");
            {
                let mut said = lines.lock().unwrap();
                assert_eq!(said.len(), 1, "{said:?}");
                assert!(!said[0].contains('9'), "no user id: {said:?}");
                said.clear();
            }

            // The allocator refuses the override's size only (the original's is another): the
            // client keeps its own URL, and it is logged once.
            REFUSE.store("https://e.org/d.png".len(), Ordering::Relaxed);
            for _ in 0..2 {
                assert_eq!(decoration_of(b"a_asset", 7), "cdn/decoration/7/5");
            }
            REFUSE.store(0, Ordering::Relaxed);
            assert_eq!(lines.lock().unwrap().len(), 1);

            set.uninstall_all().unwrap();
            assert_eq!(banner(7), "cdn/banner/7/3/5");
            assert_eq!(decoration_of(b"a_asset", 7), "cdn/decoration/7/5");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::abi::Memory;
    use crate::signatures::SignatureSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn config(text: &str) -> Config {
        // Tests run in parallel: each call needs its own directory.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "phoecord-cdn-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        Config::load(&path).unwrap()
    }

    #[test]
    fn the_hook_is_off_unless_switched_on() {
        assert!(!wanted(&config("")));
        assert!(!wanted(&config(
            "[plugins.picture_hook]\nbanners = { \"7\" = \"https://e.org/b.png\" }\n"
        )));
        assert!(wanted(&config("[plugins.picture_hook]\nenabled = true\n")));
        // USRBG or Decor fill it themselves.
        for id in PLUGINS {
            let cfg = config(&format!("[plugins.{id}]\nenabled = true\n"));
            assert!(wanted(&cfg) && plugins_on(&cfg), "{id}");
        }
        assert!(!plugins_on(&config(
            "[plugins.picture_hook]\nenabled = true\n"
        )));
    }

    #[test]
    fn the_config_fills_the_model_and_counts_what_it_refuses() {
        let cfg = config(concat!(
            "[plugins.picture_hook]\nenabled = true\n",
            "banners = { \"7\" = \"https://e.org/b.png\", \"bob\" = \"https://e.org/x.png\", ",
            "\"8\" = \"http://e.org/x.png\", \"9\" = 5 }\n",
            "decorations = { a_asset = \"https://e.org/d.png\" }\n",
        ));
        let model = PictureOverrides::default();
        assert_eq!(
            fill(&cfg, &model),
            Filled {
                accepted: 2,
                refused: 3
            }
        );
        assert_eq!(model.banner(7).as_deref(), Some("https://e.org/b.png"));
        assert_eq!(model.banner(8), None);
        assert_eq!(
            model.decoration("a_asset").as_deref(),
            Some("https://e.org/d.png")
        );
    }

    #[test]
    fn a_switched_off_table_fills_nothing_even_with_usrbg_on() {
        let cfg = config(concat!(
            "[plugins.picture_hook]\nenabled = false\n",
            "banners = { \"7\" = \"https://e.org/b.png\" }\n",
            "[plugins.usrbg]\nenabled = true\n",
        ));
        assert!(wanted(&cfg), "USRBG still installs the hook");
        let model = PictureOverrides::default();
        assert_eq!(fill(&cfg, &model), Filled::default());
        assert_eq!(model.banner(7), None);
    }

    #[test]
    fn always_animate_sets_one_byte_of_a_copy_and_adds_its_builders() {
        let record = [0x50, 0, 0, 0, 0, 0, 0x80, 0x3f, 0, 1, 0, 0];
        let copy = animated(record);
        assert_eq!(copy[ANIMATE_AT], 1);
        assert_eq!(copy[..ANIMATE_AT], record[..ANIMATE_AT]);
        assert_eq!(copy[ANIMATE_AT + 1..], record[ANIMATE_AT + 1..]);
        assert_eq!(builders(true, false, false), Builder::ALL);
        assert_eq!(
            builders(false, false, true),
            [
                Builder::Avatar,
                Builder::UserBanner,
                Builder::ChannelIcon,
                Builder::GuildIcon,
                Builder::GuildBanner
            ]
        );
        assert_eq!(
            builders(true, false, true),
            [
                Builder::UserBanner,
                Builder::Decoration,
                Builder::Avatar,
                Builder::ChannelIcon,
                Builder::GuildIcon,
                Builder::GuildBanner
            ]
        );
        assert_eq!(banner_animated(0, true), 1);
        assert_eq!(banner_animated(0, false), 0);
        assert_eq!(banner_animated(1, false), 1);
        assert!(Builder::GuildIcon.picture().is_none() && Builder::GuildBanner.picture().is_none());
        assert_eq!(
            builders(true, true, false),
            [Builder::UserBanner, Builder::Decoration, Builder::Avatar]
        );
        assert!(builders(false, false, false).is_empty());
        assert!(wanted(&config(
            "[plugins.always_animate]\nenabled = true\n"
        )));
        assert!(!wanted(&config(
            "[plugins.always_animate]\nenabled = false\n"
        )));
        let model = PictureOverrides::default();
        mark_hooked(&model, &[Builder::Avatar, Builder::ChannelIcon]);
        assert!(!model.hooked(Picture::Banner));
    }

    #[test]
    fn only_the_builders_that_are_on_are_marked_hooked() {
        let model = PictureOverrides::default();
        mark_hooked(&model, &[Builder::UserBanner]);
        assert!(model.hooked(Picture::Banner));
        assert!(!model.hooked(Picture::Decoration));
        mark_hooked(&model, &[Builder::Decoration]);
        assert!(model.hooked(Picture::Decoration));
    }

    #[test]
    fn tables_of_the_wrong_type_are_refused_not_fatal() {
        let cfg = config("[plugins.picture_hook]\nenabled = true\nbanners = \"no\"\n");
        let model = PictureOverrides::default();
        assert_eq!(
            fill(&cfg, &model),
            Filled {
                accepted: 0,
                refused: 1
            }
        );
        assert!(model.is_empty());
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
    fn an_asset_is_read_only_when_it_is_sane() {
        let mem = Fake(b"a_asset\xff".to_vec());
        assert_eq!(read_asset(&mem, 0x1000, 7).as_deref(), Some("a_asset"));
        assert_eq!(read_asset(&mem, 0x1000, 0), None);
        assert_eq!(read_asset(&mem, 0x1000, 8), None, "not UTF-8");
        assert_eq!(read_asset(&mem, 0x1000, 9), None, "unreadable");
        assert_eq!(read_asset(&mem, 0x1000, usize::MAX), None, "huge");
        assert_eq!(read_asset(&mem, 0, 7), None, "null");
    }

    #[test]
    fn each_builder_is_located_by_its_own_signature() {
        let set =
            SignatureSet::parse("[build.\"1\"]\npicture_url_user_banner = { aob = \"11\" }\n")
                .unwrap();
        let version = crate::version::ClientVersion {
            file_version: Some("1".into()),
            text_hash: "00".into(),
            text_rva: 0x1000,
            text_len: 0,
        };
        let (_, sigs) = set.select(&version).unwrap();
        let scan = Scan {
            sigs,
            text: &[0u8, 0x11],
            text_rva: 0x1000,
            image_len: 0x2000,
            structural: None,
            build: "",
        };
        assert_eq!(Builder::UserBanner.locate(&scan), Ok(0x1001));
        assert_eq!(
            Builder::Decoration.locate(&scan),
            Err(LocatorError::Missing("picture_url_decoration"))
        );
    }
}
