//! Client behaviour switches of the 2.4.23 plugins: one-instruction rewrites of Phoenix's code,
//! found by the structural locators ([`phoecord_sigs::targets::Tweaks`], cached per build with the
//! other structural targets).
//!
//! | Plugin | Switch | What changes |
//! |:---|:---|:---|
//! | SpotifyTweaks | `keepPlayingInVoice` | the function that pauses Spotify after 30 s of talking in voice returns at once |
//! | SpotifyTweaks | `keepActivityWhenIdle` | the presence builder keeps the Spotify activity while you are idle |
//! | MoreQuickReactions | `reactionCount` | the message hover bar's `take(3)` of your most used emojis takes 1 to 20 |
//! | HideComposerButtons | `gift` | the chat bar's branch past the Nitro gift button always jumps |
//! | AlwaysExpandRoles | (enabled) | the profile popout's role list draws every role, with no "View All Roles" button (two patches, written together) |
//! | DisableCallIdle | `dmCall` | the solo DM call's 3-minute disconnect timer ends its future at once |
//! | DisableCallIdle | `guildAfk` | the server AFK move and disconnect timers end their futures at once (two patches) |
//! | MutedServersActivityBadge | (enabled) | a muted server's activity summary no longer answers empty: its icon keeps the voice, stream, stage and activity badge (the `test al, al` behind the mute check becomes `xor al, al`, two bytes) |
//! | NoPendingCount | `hideFriendRequestsCount` | the friend requests count answers 0: the DM list's Friends row and badge, the inbox's Friends tab and the Home button's count and badge |
//! | NoOnboardingDelay | (enabled) | the onboarding page's two 3-second waits are zero (two patches, written together) |
//! | DontRoundMyTimestamps | (enabled) | relative timestamps round down: `relativeTime`'s six rounds and the next-change one call `floor`, whose `+ 0.5` becomes `+ 1.0` (eight patches, written together) |
//! | FakeNitro | `enableStreamQualityBypass` | every gated row of Phoenix's Go Live requirements tables is opened (four bytes per row, the premium tier, Source-only and premium-feature gates cleared), so any account passes the client's own quality check for every resolution and frame rate |
//! | FakeNitro | `enableStreamQualityBypass` | the premium check `can_use_hd_stream` answers true (four bytes at its entry), so the viewer tile's "HD" button is not greyed; logged as `enableStreamQualityBypass (HD button)` |
//! | SendAndForget | (enabled) | after a forward to one channel or DM, the function that opens it returns at once |
//! | BetterSettings | `disableFade` | the layer host draws every full-window layer (user, server and channel settings) as one with no motion: it shows at once when it opens and goes at once when it closes, and a settings view's sidebar does not fade in (three branches, written together) |
//! | ShowAllMessageButtons | (enabled) | the flag that gives a message's hover bar its extra buttons no longer needs Shift: an `and` with the row's "Shift is held" mark becomes a `nop`; no card on the Plugins page |
//! | ColorSighted | (enabled) | the function that cuts a status mark at rest and the one that shapes its animation see every status as online (three patches on Windows, written together): idle, do not disturb, offline and streaming marks are drawn with the online shape and keep their colour |
//! | AlwaysAnimate | (enabled) | the `animate_emoji` and `gif_auto_play` settings' getters answer true and the `animate_stickers` one "always animate" (four bytes at each entry), so emojis, GIFs and stickers animate whatever the account says; the account's settings and the settings page are left as they are; logged as `enabled (emoji)`, `enabled (GIFs)`, `enabled (stickers)` |
//! | AlwaysAnimate | (enabled) | the profile banner's hover gate asks the media policy for the DM's user profile panel too (its `or` of the panel's "hover only" flag becomes a `test`, two bytes), so the panel's animated banner plays without the pointer on it, as in popouts and the full profile (#1010); logged as `enabled (DM profile panel banner)` |
//!
//! The rule is the AOB table's, "exactly one match or off": a switch whose locator missed is off,
//! and so is one whose site no longer holds the bytes the locator read on this build (another mod
//! patched it, or a cached result from other code): nothing is ever written at a guessed place.
//! Each switch stands alone; a miss is logged and turns off only that switch. The switches are
//! read once, when the loader starts: a change needs a client restart (as with the other code
//! patches, [`super::behaviour`]).

use phoecord_sigs::{
    index::Isa,
    locate::reactions,
    targets::{Patch, Tweaks},
};
use phoecord_transport::config::Config;
use std::fmt;

/// SpotifyTweaks' table in `config.toml`.
pub const SPOTIFY_ID: &str = "spotify_tweaks";
/// SendAndForget's table in `config.toml`.
pub const FORWARD_ID: &str = "send_and_forget";
/// HideComposerButtons' table in `config.toml`.
pub const COMPOSER_ID: &str = "hide_composer_buttons";
/// AlwaysExpandRoles' table in `config.toml`.
pub const ROLES_ID: &str = "always_expand_roles";
/// DisableCallIdle's table in `config.toml`.
pub const CALL_IDLE_ID: &str = "disable_call_idle";
/// MutedServersActivityBadge's table in `config.toml` (P.62).
pub const MUTED_BADGE_ID: &str = "muted_servers_activity_badge";
/// NoPendingCount's table in `config.toml`.
pub const PENDING_ID: &str = "no_pending_count";
/// NoAnimations' table in `config.toml`.
pub const ANIMATIONS_ID: &str = "no_animations";
/// NoOnboardingDelay's table in `config.toml`.
pub const ONBOARDING_ID: &str = "no_onboarding_delay";
/// DontRoundMyTimestamps' table in `config.toml`.
pub const ROUND_DOWN_ID: &str = "dont_round_my_timestamps";
/// FakeNitro's table in `config.toml`.
pub const FAKE_NITRO_ID: &str = "fake_nitro";
/// MoreQuickReactions' table in `config.toml`.
pub const REACTIONS_ID: &str = "more_quick_reactions";
/// AlwaysAnimate's table in `config.toml` (P.46), the same plugin as the picture URL hook's
/// [`super::cdn::ANIMATE_PLUGIN`].
pub const ANIMATE_ID: &str = "always_animate";
/// BetterSettings' table in `config.toml` (P.76).
pub const BETTER_SETTINGS_ID: &str = "better_settings";
/// ColorSighted's table in `config.toml` (P.59).
pub const COLOR_SIGHTED_ID: &str = "color_sighted";
/// ShowAllMessageButtons' table in `config.toml` (2.3.20).
pub const MESSAGE_BUTTONS_ID: &str = "show_all_message_buttons";
/// How many quick reactions MoreQuickReactions shows when `reactionCount` is not set (Vencord's
/// default).
pub const REACTIONS_DEFAULT: u8 = 5;
/// The most quick reactions it shows: the hover bar has room for no more (Vencord allows 42).
pub const REACTIONS_MOST: u8 = 20;

/// One switch of one plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// SpotifyTweaks `keepPlayingInVoice`.
    SpotifyAutoPause,
    /// SpotifyTweaks `keepActivityWhenIdle`.
    SpotifyIdleActivity,
    /// SendAndForget, which has no switch but `enabled`.
    StayAfterForward,
    /// HideComposerButtons `gift`.
    ComposerGift,
    /// AlwaysExpandRoles, which has no switch but `enabled`.
    ExpandRoles,
    /// DisableCallIdle `dmCall`: no disconnect after 3 minutes alone in a DM call.
    CallIdleDm,
    /// DisableCallIdle `guildAfk`: no move or disconnect by a server's AFK timeout.
    CallIdleAfk,
    /// NoPendingCount `hideFriendRequestsCount`: no count for incoming friend requests.
    NoFriendCount,
    /// NoAnimations `messageFade`: new and deleted messages show at once.
    NoMessageFade,
    /// NoOnboardingDelay, which has no switch but `enabled`: no 3-second waits in a server's
    /// onboarding.
    NoOnboardingDelay,
    /// DontRoundMyTimestamps, which has no switch but `enabled`: relative timestamps round down.
    RoundDown,
    /// FakeNitro `enableStreamQualityBypass`: Go Live at any resolution and frame rate (Vencord's
    /// default is on).
    StreamQuality,
    /// FakeNitro `enableStreamQualityBypass`, the other half: the premium check behind the stream
    /// tile's "HD" button answers true. A switch of its own, so that a miss of one half leaves the
    /// other on.
    StreamHd,
    /// AlwaysAnimate, which has no switch but `enabled`: animated emojis animate whatever the
    /// account's `animate_emoji` says.
    AnimateEmoji,
    /// AlwaysAnimate: GIFs play whatever the account's `gif_auto_play` says.
    AnimateGifs,
    /// AlwaysAnimate: stickers animate whatever the account's `animate_stickers` says.
    AnimateStickers,
    /// AlwaysAnimate: the DM's user profile panel plays its animated banner without the pointer
    /// on it (#1010), as the other profile surfaces do.
    AnimateHover,
    /// BetterSettings `disableFade`: the settings layers show and go with no fade.
    SettingsFade,
    /// ColorSighted, which has no switch but `enabled`: every status mark has the online shape.
    StatusShape,
    /// MutedServersActivityBadge, which has no switch but `enabled`: a muted server keeps its
    /// activity badge.
    MutedBadge,
    /// ShowAllMessageButtons, which has no switch but `enabled`: a message's hover bar shows its
    /// extra buttons without Shift.
    MessageButtons,
    /// MoreQuickReactions `reactionCount`: how many quick reactions, 1 to [`REACTIONS_MOST`].
    QuickReactions(u8),
}

impl Switch {
    /// The plugins' boolean switches, in the order they are applied and logged.
    pub const SWITCHES: [Switch; 21] = [
        Switch::SpotifyAutoPause,
        Switch::SpotifyIdleActivity,
        Switch::StayAfterForward,
        Switch::ComposerGift,
        Switch::ExpandRoles,
        Switch::CallIdleDm,
        Switch::CallIdleAfk,
        Switch::NoFriendCount,
        Switch::NoMessageFade,
        Switch::NoOnboardingDelay,
        Switch::RoundDown,
        Switch::StreamQuality,
        Switch::StreamHd,
        Switch::AnimateEmoji,
        Switch::AnimateGifs,
        Switch::AnimateStickers,
        Switch::AnimateHover,
        Switch::SettingsFade,
        Switch::StatusShape,
        Switch::MutedBadge,
        Switch::MessageButtons,
    ];

    /// The plugin's table in `config.toml`.
    pub fn plugin(self) -> &'static str {
        match self {
            Switch::SpotifyAutoPause | Switch::SpotifyIdleActivity => SPOTIFY_ID,
            Switch::QuickReactions(_) => REACTIONS_ID,
            Switch::ComposerGift => COMPOSER_ID,
            Switch::StayAfterForward => FORWARD_ID,
            Switch::ExpandRoles => ROLES_ID,
            Switch::CallIdleDm | Switch::CallIdleAfk => CALL_IDLE_ID,
            Switch::NoFriendCount => PENDING_ID,
            Switch::NoMessageFade => ANIMATIONS_ID,
            Switch::NoOnboardingDelay => ONBOARDING_ID,
            Switch::StatusShape => COLOR_SIGHTED_ID,
            Switch::MutedBadge => MUTED_BADGE_ID,
            Switch::MessageButtons => MESSAGE_BUTTONS_ID,
            Switch::RoundDown => ROUND_DOWN_ID,
            Switch::StreamQuality | Switch::StreamHd => FAKE_NITRO_ID,
            Switch::AnimateEmoji
            | Switch::AnimateGifs
            | Switch::AnimateStickers
            | Switch::AnimateHover => ANIMATE_ID,
            Switch::SettingsFade => BETTER_SETTINGS_ID,
        }
    }

    /// The setting that turns it on, the reused plugin's key.
    pub fn setting(self) -> &'static str {
        match self {
            Switch::SpotifyAutoPause => "keepPlayingInVoice",
            Switch::SpotifyIdleActivity => "keepActivityWhenIdle",
            Switch::QuickReactions(_) => "reactionCount",
            Switch::ComposerGift => "gift",
            Switch::StayAfterForward
            | Switch::ExpandRoles
            | Switch::NoOnboardingDelay
            | Switch::StatusShape
            | Switch::MutedBadge
            | Switch::MessageButtons
            | Switch::RoundDown
            | Switch::AnimateEmoji
            | Switch::AnimateGifs
            | Switch::AnimateStickers
            | Switch::AnimateHover => "enabled",
            Switch::CallIdleDm => "dmCall",
            Switch::CallIdleAfk => "guildAfk",
            Switch::NoFriendCount => "hideFriendRequestsCount",
            Switch::NoMessageFade => "messageFade",
            Switch::StreamQuality | Switch::StreamHd => "enableStreamQualityBypass",
            Switch::SettingsFade => "disableFade",
        }
    }

    /// What the log calls it: the setting, and for [`Switch::StreamHd`] which half of it this is.
    pub fn label(self) -> &'static str {
        match self {
            Switch::StreamHd => "enableStreamQualityBypass (HD button)",
            Switch::AnimateEmoji => "enabled (emoji)",
            Switch::AnimateGifs => "enabled (GIFs)",
            Switch::AnimateStickers => "enabled (stickers)",
            Switch::AnimateHover => "enabled (DM profile panel banner)",
            _ => self.setting(),
        }
    }

    /// The patches it writes, in the order to write them, as the locators found them on this
    /// build. A switch of several patches gets all of them or none: one miss is a miss of the
    /// switch.
    pub fn patches(self, tweaks: &Tweaks) -> Result<Vec<Patch>, String> {
        if self == Switch::RoundDown {
            return tweaks
                .round_down
                .as_ref()
                .map(|all| all.to_vec())
                .map_err(|e| format!("locator missed: {e}"));
        }
        if self == Switch::SettingsFade {
            return tweaks
                .settings_fade
                .as_ref()
                .map(|all| all.to_vec())
                .map_err(|e| format!("locator missed: {e}"));
        }
        if self == Switch::StreamQuality {
            return tweaks
                .stream_gates
                .clone()
                .map_err(|e| format!("locator missed: {e}"));
        }
        if self == Switch::StatusShape {
            return tweaks
                .status_shape
                .clone()
                .map_err(|e| format!("locator missed: {e}"));
        }
        if self == Switch::NoFriendCount {
            return tweaks
                .no_friend_count
                .clone()
                .map_err(|e| format!("locator missed: {e}"));
        }
        let pair = match self {
            Switch::ExpandRoles => Some(&tweaks.expand_roles),
            Switch::CallIdleAfk => Some(&tweaks.call_idle_afk),
            Switch::NoMessageFade => Some(&tweaks.no_message_fade),
            Switch::NoOnboardingDelay => Some(&tweaks.onboarding_delay),
            _ => None,
        };
        if let Some(pair) = pair {
            return pair
                .as_ref()
                .map(|pair| pair.to_vec())
                .map_err(|e| format!("locator missed: {e}"));
        }
        self.patch(tweaks).map(|patch| vec![patch])
    }

    /// The patch of a one-patch switch, as the locators found it on this build.
    fn patch(self, tweaks: &Tweaks) -> Result<Patch, String> {
        let found = match self {
            Switch::ExpandRoles
            | Switch::CallIdleAfk
            | Switch::NoMessageFade
            | Switch::NoOnboardingDelay => {
                return Err("a switch of two patches".into());
            }
            Switch::RoundDown => {
                return Err("a switch of eight patches".into());
            }
            Switch::SettingsFade => {
                return Err("a switch of three patches".into());
            }
            Switch::StreamQuality | Switch::NoFriendCount | Switch::StatusShape => {
                return Err("a switch of many patches".into());
            }
            Switch::StreamHd => &tweaks.stream_hd,
            Switch::MutedBadge => &tweaks.muted_badge,
            Switch::MessageButtons => &tweaks.message_buttons,
            Switch::AnimateEmoji => &tweaks.animate_emoji,
            Switch::AnimateGifs => &tweaks.animate_gifs,
            Switch::AnimateStickers => &tweaks.animate_stickers,
            Switch::AnimateHover => &tweaks.animate_hover,
            Switch::CallIdleDm => &tweaks.call_idle_dm,
            Switch::SpotifyAutoPause => &tweaks.spotify_auto_pause,
            Switch::SpotifyIdleActivity => &tweaks.spotify_idle_activity,
            Switch::ComposerGift => &tweaks.composer_gift,
            Switch::StayAfterForward => &tweaks.stay_after_forward,
            Switch::QuickReactions(count) => {
                return tweaks
                    .quick_reactions
                    .as_ref()
                    .map(|&(site, code)| reactions_patch(site, code, count))
                    .map_err(|e| format!("locator missed: {e}"));
            }
        };
        found
            .as_ref()
            .copied()
            .map_err(|e| format!("locator missed: {e}"))
    }
}

/// The count at `site`, whose located bytes are `code`, rewritten from Phoenix's 3 to `count`. The
/// count is an `imm32` on x86-64 and a `movz` immediate on arm64, so the located bytes are the
/// shipped bytes and [`reactions::with_count`] rewrites them for this build's ISA. The loader
/// analyses its own process image, so the running architecture is the image's.
fn reactions_patch(site: usize, code: [u8; 4], count: u8) -> Patch {
    let isa = if cfg!(target_arch = "aarch64") {
        Isa::Aarch64
    } else {
        Isa::X86_64 { win64: true }
    };
    let wide = |four: [u8; 4]| {
        let mut b = [0; 8];
        b[..4].copy_from_slice(&four);
        b
    };
    Patch {
        site,
        len: 4,
        shipped: wide(code),
        patched: wide(reactions::with_count(isa, code, count)),
    }
}

/// MoreQuickReactions' count: `reactionCount` rounded into 1..=[`REACTIONS_MOST`], or the default.
fn reaction_count(cfg: &Config) -> u8 {
    let value = cfg
        .plugins
        .get(REACTIONS_ID)
        .and_then(|t| t.get("reactionCount"))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)));
    match value {
        Some(v) if v.is_finite() => v.round().clamp(1.0, f64::from(REACTIONS_MOST)) as u8,
        _ => REACTIONS_DEFAULT,
    }
}

/// The switches the user turned on: none of a plugin that is not enabled; a switch missing from
/// the table takes its default (every switch here defaults to on, as in the reused plugins).
pub fn wanted(cfg: &Config) -> Vec<Switch> {
    let reactions = cfg
        .is_enabled(REACTIONS_ID)
        .then(|| Switch::QuickReactions(reaction_count(cfg)));
    Switch::SWITCHES
        .into_iter()
        .filter(|s| cfg.is_enabled(s.plugin()))
        .filter(|s| {
            cfg.plugins
                .get(s.plugin())
                .and_then(|t| t.get(s.setting()))
                .and_then(|v| v.as_bool())
                .unwrap_or(true)
        })
        .chain(reactions)
        .collect()
}

/// Why a patch was not written.
#[derive(Debug, PartialEq, Eq)]
pub enum TweakError {
    /// The site is not inside the image.
    OutOfImage,
    /// The site holds other bytes than the locator read on this build.
    Changed(Vec<u8>),
    /// A patch of a length the writer does not handle.
    Length(usize),
    /// A patch that crosses a cache line: only a store inside one cache line is indivisible
    /// (a thread sees the old or the new instruction whole, never a mix, see [`write::apply`]),
    /// so a locator bug that lands here is refused instead of silently writing a torn
    /// instruction.
    Unaligned,
    /// Windows refused to change the page protection.
    Protect,
}

impl fmt::Display for TweakError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TweakError::OutOfImage => f.write_str("the site is outside the image"),
            TweakError::Changed(found) => write!(
                f,
                "the site holds {found:02x?}, not the bytes this build ships; left alone"
            ),
            TweakError::Length(n) => write!(f, "a {n}-byte patch is not written"),
            TweakError::Unaligned => f.write_str("the patch crosses a cache line"),
            TweakError::Protect => f.write_str("the page protection could not be changed"),
        }
    }
}

impl std::error::Error for TweakError {}

/// Whether a store of `len` bytes at `addr` stays inside one 64-byte cache line, which x86 does
/// as one indivisible store even when it is not aligned to its own width. An image is mapped at a
/// 64 KiB boundary, so an RVA says the same.
pub fn one_line(addr: usize, len: usize) -> bool {
    addr % 64 + len <= 64
}

/// Whether `patch` may be written over `live`, the bytes now at its site: `Ok(true)` to write,
/// `Ok(false)` when they already are the patched ones (a second loader start in the same process),
/// an error for anything else.
pub fn check(patch: &Patch, live: &[u8]) -> Result<bool, TweakError> {
    // Windows writes 1, 2 or 4 bytes in one store; Linux up to 8 with the threads held.
    if !matches!(patch.len, 1..=8) {
        return Err(TweakError::Length(patch.len));
    }
    if live == patch.patched() {
        return Ok(false);
    }
    if live != patch.shipped() {
        return Err(TweakError::Changed(live.to_vec()));
    }
    Ok(true)
}

/// The most lines one call-idle timer writes in a run.
const IDLE_LINES: u32 = 20;

/// The line for the `nth` run (from 0) of the call-idle timer at `index`: 0 is the DM call's,
/// 1 and 2 are the server AFK's. `None` once it has written [`IDLE_LINES`].
pub fn idle_line(index: usize, nth: u32) -> Option<String> {
    let timer = ["dmCall", "guildAfk 1", "guildAfk 2"].get(index)?;
    (nth < IDLE_LINES).then(|| {
        format!(
            "disable_call_idle: the {timer} timer ran and was ended without acting (run {})",
            nth + 1
        )
    })
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use idle::trace;

/// DisableCallIdle's timers, detoured rather than patched so that each run is logged
/// (2026-12-10: the plugin was seen not to work, and a patch cannot say whether the client ever
/// runs the timer). The detour answers what the patch answers, 0, and never calls the original.
#[cfg(all(windows, target_arch = "x86_64"))]
mod idle {
    use super::{Switch, check, idle_line};
    use crate::hook::HookSet;
    use phoecord_sigs::targets::Patch;
    use std::ops::Range;
    use std::sync::atomic::{AtomicU32, Ordering};

    static RUNS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

    extern "C" fn ended<const I: usize>() -> u64 {
        let nth = RUNS[I].fetch_add(1, Ordering::Relaxed);
        let _ = std::panic::catch_unwind(|| {
            if let Some(line) = idle_line(I, nth) {
                crate::log::Logger::from_env().log(&line);
            }
        });
        0
    }

    /// Detours the timers of a call-idle switch. `false` when it is another switch or a detour
    /// could not go in, and then the caller patches as before; no detour stays half way.
    ///
    /// # Safety
    /// As [`super::apply`], for each of `patches`.
    pub unsafe fn trace(
        switch: Switch,
        image: Range<usize>,
        base: usize,
        patches: &[Patch],
    ) -> bool {
        let first = match switch {
            Switch::CallIdleDm => 0,
            Switch::CallIdleAfk => 1,
            _ => return false,
        };
        let detours: [extern "C" fn() -> u64; 3] = [ended::<0>, ended::<1>, ended::<2>];
        let Ok(mut set) = crate::hook::global().lock() else {
            return false;
        };
        let had = set.len();
        let added = patches
            .iter()
            .zip(&detours[first..])
            .all(|(patch, &detour)| {
                let Some(at) = base
                    .checked_add(patch.site)
                    .filter(|&at| at >= image.start && at.saturating_add(patch.len) <= image.end)
                else {
                    return false;
                };
                // SAFETY: inside the mapped image (checked above).
                let live = unsafe { std::slice::from_raw_parts(at as *const u8, patch.len) };
                // SAFETY: the entry of the function the locators found, its bytes as read; the
                // detour takes nothing and answers in `rax`, as the patch does.
                check(patch, live) == Ok(true)
                    && unsafe { set.add(at as *const (), detour as *const ()) }.is_ok()
            });
        if added && install(&set) {
            return true;
        }
        let _ = set.roll_back(had);
        false
    }

    fn install(set: &HookSet) -> bool {
        set.install_all().is_ok()
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use linux_write::apply_all;
#[cfg(all(windows, target_arch = "x86_64"))]
pub use write::{apply, verify};

/// Linux (3.4.4): a switch's patches checked whole against the running code, then written with
/// the other threads held, one patch at a time ([`crate::linux::detour::patch_code`]): no store
/// needs to be indivisible, so a patch may be up to 8 bytes (AlwaysExpandRoles' `movzx`).
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux_write {
    use super::{TweakError, check};
    use phoecord_sigs::targets::Patch;
    use std::ops::Range;

    /// Writes every one of `patches` at `base + site` after checking all of them.
    ///
    /// # Safety
    /// `image` must be the client's mapped range and `base` its load bias; `patches` must be what
    /// the structural locators found on this very build.
    pub unsafe fn apply_all(
        image: Range<usize>,
        base: usize,
        patches: &[Patch],
    ) -> Result<(), TweakError> {
        let mut writes = Vec::new();
        for patch in patches {
            let at = base
                .checked_add(patch.site)
                .filter(|&at| at >= image.start && at.saturating_add(patch.len) <= image.end)
                .ok_or(TweakError::OutOfImage)?;
            let mut live = vec![0u8; patch.len.min(8)];
            if !crate::linux::memory::ProcessMemory.read(at, &mut live) {
                return Err(TweakError::OutOfImage);
            }
            if check(patch, &live)? {
                writes.push((at, patch.patched().to_vec()));
            }
        }
        for (at, bytes) in writes {
            // SAFETY: `at` holds the shipped bytes of one whole instruction the locators found
            // (checked above); the patch is whole instructions of the same length.
            unsafe { crate::linux::detour::patch_code(at, at, &bytes) }
                .map_err(|_| TweakError::Protect)?;
        }
        Ok(())
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod write {
    use super::{TweakError, check};
    use phoecord_sigs::targets::Patch;
    use std::ops::Range;
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// Whether every one of `patches` could be written now ([`apply`]'s checks, nothing written):
    /// a switch of several patches is checked whole first, so a site that no longer holds the
    /// bytes the locator read leaves all of them alone instead of the first ones written.
    ///
    /// # Safety
    /// As [`apply`].
    pub unsafe fn verify(
        image: Range<usize>,
        base: usize,
        patches: &[Patch],
    ) -> Result<(), TweakError> {
        for patch in patches {
            let len = patch.len;
            let at = base
                .checked_add(patch.site)
                .filter(|&at| at >= image.start && at.saturating_add(len) <= image.end)
                .ok_or(TweakError::OutOfImage)?;
            if !matches!(len, 1 | 2 | 4) {
                return Err(TweakError::Length(len));
            }
            if !super::one_line(at, len) {
                return Err(TweakError::Unaligned);
            }
            // SAFETY: `at..at + len` lies inside the mapped image (checked above).
            let live = unsafe { std::slice::from_raw_parts(at as *const u8, len) };
            check(patch, live)?;
        }
        Ok(())
    }

    /// Writes `patch` into the running image at `base + patch.site`, after [`check`]ing the bytes
    /// there. One store of the patch's width, so a thread running the code sees the old or the
    /// new instruction whole: refused when the patch crosses a cache line ([`one_line`]), since
    /// only a store inside one line is guaranteed indivisible (a 2-byte patch on an odd address,
    /// as AlwaysExpandRoles' branch is on Phoenix 0.1.0.2498, is fine inside a line), and the
    /// locators are trusted but not proven to keep every patch inside one line.
    ///
    /// # Safety
    /// `image` must be the host exe's mapped range and `base` its start; `patch` must be what the
    /// structural locators found on this very build.
    pub unsafe fn apply(image: Range<usize>, base: usize, patch: &Patch) -> Result<(), TweakError> {
        let len = patch.len;
        let at = base
            .checked_add(patch.site)
            .filter(|&at| at >= image.start && at.saturating_add(len) <= image.end)
            .ok_or(TweakError::OutOfImage)?;
        if !matches!(len, 1 | 2 | 4) {
            return Err(TweakError::Length(len));
        }
        if !super::one_line(at, len) {
            return Err(TweakError::Unaligned);
        }
        // SAFETY: `at..at + len` lies inside the mapped image (checked above).
        let live = unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec();
        if !check(patch, &live)? {
            return Ok(());
        }
        let mut old = 0;
        // SAFETY: changes the protection of the page(s) holding the patch's bytes, in the image.
        if unsafe { VirtualProtect(at as *const _, len, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
            return Err(TweakError::Protect);
        }
        let p = patch.patched;
        // SAFETY: the bytes are writable now; one store of the patch's width.
        unsafe {
            match len {
                1 => (at as *mut u8).write_volatile(p[0]),
                2 => (at as *mut u16).write_unaligned(u16::from_le_bytes([p[0], p[1]])),
                _ => (at as *mut u32).write_unaligned(u32::from_le_bytes([p[0], p[1], p[2], p[3]])),
            }
        }
        let mut ignored = 0;
        // SAFETY: puts back the protection the page(s) had.
        unsafe { VirtualProtect(at as *const _, len, old, &mut ignored) };
        // SAFETY: tells the processor that this process's code changed.
        unsafe { FlushInstructionCache(GetCurrentProcess(), at as *const _, len) };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn config(text: &str) -> Config {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "phoecord-tweaks-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        let cfg = Config::load(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        cfg
    }

    fn patch(shipped: &[u8], patched: &[u8]) -> Patch {
        let mut p = Patch {
            site: 0x1000,
            len: shipped.len(),
            shipped: [0; 8],
            patched: [0; 8],
        };
        p.shipped[..shipped.len()].copy_from_slice(shipped);
        p.patched[..patched.len()].copy_from_slice(patched);
        p
    }

    #[test]
    fn a_call_idle_timer_is_logged_a_bounded_number_of_times() {
        assert!(idle_line(0, 0).unwrap().contains("dmCall"));
        assert!(idle_line(2, 1).unwrap().contains("guildAfk 2"));
        assert_eq!(idle_line(0, IDLE_LINES), None);
        assert_eq!(idle_line(3, 0), None);
    }

    #[test]
    fn nothing_is_wanted_while_the_plugin_is_off() {
        assert!(wanted(&config("")).is_empty());
        assert!(
            wanted(&config(
                "[plugins.spotify_tweaks]\nenabled = false\nkeepPlayingInVoice = true"
            ))
            .is_empty()
        );
    }

    #[test]
    fn switches_default_on_and_turn_off_one_by_one() {
        assert_eq!(
            wanted(&config("[plugins.spotify_tweaks]\nenabled = true")),
            vec![Switch::SpotifyAutoPause, Switch::SpotifyIdleActivity]
        );
        assert_eq!(
            wanted(&config(
                "[plugins.spotify_tweaks]\nenabled = true\nkeepPlayingInVoice = false"
            )),
            vec![Switch::SpotifyIdleActivity]
        );
    }

    #[test]
    fn a_plugin_without_settings_is_its_enabled_switch() {
        assert_eq!(
            wanted(&config("[plugins.send_and_forget]\nenabled = true")),
            vec![Switch::StayAfterForward]
        );
    }

    #[test]
    fn the_reaction_count_is_clamped_and_defaults_to_five() {
        let on = |extra: &str| {
            wanted(&config(&format!(
                "[plugins.more_quick_reactions]\nenabled = true\n{extra}"
            )))
        };
        assert_eq!(on(""), vec![Switch::QuickReactions(5)]);
        assert_eq!(on("reactionCount = 8"), vec![Switch::QuickReactions(8)]);
        assert_eq!(on("reactionCount = 7.6"), vec![Switch::QuickReactions(8)]);
        assert_eq!(on("reactionCount = 0"), vec![Switch::QuickReactions(1)]);
        assert_eq!(on("reactionCount = 42"), vec![Switch::QuickReactions(20)]);
        assert!(wanted(&config("[plugins.more_quick_reactions]\nenabled = false")).is_empty());
    }

    #[test]
    fn the_reaction_patch_rewrites_only_the_count() {
        let mut t = Tweaks::missed("x");
        assert!(Switch::QuickReactions(8).patch(&t).is_err());
        // The located count is an `imm32` on x86-64 and a `movz` immediate on arm64; the loader
        // patches its own image, so the patch is built for the running architecture.
        let isa = if cfg!(target_arch = "aarch64") {
            Isa::Aarch64
        } else {
            Isa::X86_64 { win64: true }
        };
        let base = if isa == Isa::Aarch64 {
            [0x00, 0x00, 0x80, 0x52] // movz w0, #0
        } else {
            [0, 0, 0, 0]
        };
        let shipped = reactions::with_count(isa, base, reactions::SHIPPED);
        assert_eq!(reactions::count(isa, shipped), Some(reactions::SHIPPED));
        t.quick_reactions = Ok((0x2a40, shipped));
        let p = Switch::QuickReactions(8).patch(&t).unwrap();
        assert_eq!(p.site, 0x2a40);
        assert_eq!(p.shipped(), &shipped[..]);
        assert_eq!(
            reactions::count(isa, <[u8; 4]>::try_from(p.patched()).unwrap()),
            Some(8)
        );
        assert_eq!(check(&p, &shipped), Ok(true));
        // Phoenix's own count is nothing to write.
        let same = Switch::QuickReactions(3).patch(&t).unwrap();
        assert_eq!(check(&same, &shipped), Ok(false));
    }

    #[test]
    fn no_onboarding_delay_is_two_patches_all_or_none() {
        let mut t = Tweaks::missed("not found");
        assert!(Switch::NoOnboardingDelay.patches(&t).is_err());
        let wait = patch(&[3], &[0]);
        t.onboarding_delay = Ok([wait, wait]);
        assert_eq!(Switch::NoOnboardingDelay.patches(&t), Ok(vec![wait, wait]));
        assert_eq!(
            wanted(&config(
                "[plugins.no_onboarding_delay]
enabled = true"
            )),
            vec![Switch::NoOnboardingDelay]
        );
    }

    #[test]
    fn color_sighted_is_three_patches_all_or_none() {
        let mut t = Tweaks::missed("not found");
        assert!(Switch::StatusShape.patches(&t).is_err());
        let kept = patch(&[0x44, 0x89, 0xc3, 0x48], &[0x31, 0xdb, 0x90, 0x48]);
        let tested = patch(&[0x45, 0x84, 0xc0, 0x40], &[0x45, 0x31, 0xc0, 0x40]);
        let hole = patch(&[0x0f, 0xb6, 0xc2, 0x48], &[0x31, 0xc0, 0x90, 0x48]);
        t.status_shape = Ok(vec![hole, kept, tested]);
        assert_eq!(
            Switch::StatusShape.patches(&t),
            Ok(vec![hole, kept, tested])
        );
        assert!(Switch::StatusShape.patch(&t).is_err());
        assert_eq!(
            wanted(&config(
                "[plugins.color_sighted]
enabled = true"
            )),
            vec![Switch::StatusShape]
        );
        assert!(wanted(&config("[plugins.color_sighted]\nenabled = false")).is_empty());
    }

    #[test]
    fn show_all_message_buttons_is_one_patch_off_until_enabled() {
        let mut t = Tweaks::missed("not found");
        assert!(Switch::MessageButtons.patches(&t).is_err());
        let and = patch(&[0x44, 0x22, 0x79, 0x41], &[0x0f, 0x1f, 0x40, 0x00]);
        t.message_buttons = Ok(and);
        assert_eq!(Switch::MessageButtons.patches(&t), Ok(vec![and]));
        assert_eq!(check(&and, &[0x44, 0x22, 0x79, 0x41]), Ok(true));
        assert_eq!(
            wanted(&config(
                "[plugins.show_all_message_buttons]\nenabled = true"
            )),
            vec![Switch::MessageButtons]
        );
        assert!(wanted(&config("[plugins.always_trust]\nenabled = true")).is_empty());
    }

    #[test]
    fn rounding_down_is_eight_patches_all_or_none() {
        let mut t = Tweaks::missed("not found");
        assert!(Switch::RoundDown.patches(&t).is_err());
        let call = patch(&[0xe2, 0xbe, 0xee, 0x10], &[0xe2, 0x35, 0xee, 0x10]);
        t.round_down = Ok([call; 8]);
        assert_eq!(Switch::RoundDown.patches(&t), Ok(vec![call; 8]));
        assert_eq!(
            wanted(&config(
                "[plugins.dont_round_my_timestamps]
enabled = true"
            )),
            vec![Switch::RoundDown]
        );
    }

    #[test]
    fn expanding_roles_is_two_patches_all_or_none() {
        let mut t = Tweaks::missed("not found");
        assert!(Switch::ExpandRoles.patches(&t).is_err());
        let (a, b) = (patch(&[0x74], &[0x90]), patch(&[0x0f, 0x84], &[0x90, 0xe9]));
        t.expand_roles = Ok([a, b]);
        assert_eq!(Switch::ExpandRoles.patches(&t), Ok(vec![a, b]));
        assert!(Switch::StayAfterForward.patches(&t).is_err());
        assert_eq!(
            wanted(&config(
                "[plugins.always_expand_roles]
enabled = true"
            )),
            vec![Switch::ExpandRoles]
        );
        assert!(wanted(&config("")).is_empty());
    }

    #[test]
    fn call_idle_has_a_switch_for_each_timer_and_both_default_on() {
        let on = |extra: &str| {
            wanted(&config(&format!(
                "[plugins.disable_call_idle]\nenabled = true\n{extra}"
            )))
        };
        assert_eq!(on(""), vec![Switch::CallIdleDm, Switch::CallIdleAfk]);
        assert_eq!(on("dmCall = false"), vec![Switch::CallIdleAfk]);
        assert_eq!(on("guildAfk = false"), vec![Switch::CallIdleDm]);
        let mut t = Tweaks::missed("not found");
        let ready = patch(&[0x48, 0x89, 0x5c, 0x24], &[0x31, 0xc0, 0xc3, 0x90]);
        t.call_idle_dm = Ok(ready);
        assert_eq!(Switch::CallIdleDm.patches(&t), Ok(vec![ready]));
        assert!(Switch::CallIdleAfk.patches(&t).is_err());
        t.call_idle_afk = Ok([ready, ready]);
        assert_eq!(Switch::CallIdleAfk.patches(&t), Ok(vec![ready, ready]));
        assert_eq!(check(&ready, &[0x48, 0x89, 0x5c, 0x24]), Ok(true));
    }

    #[test]
    fn no_animations_is_one_switch_of_two_patches_on_by_default() {
        let on = |extra: &str| {
            wanted(&config(&format!(
                "[plugins.no_animations]
enabled = true
{extra}"
            )))
        };
        assert_eq!(on(""), vec![Switch::NoMessageFade]);
        assert!(on("messageFade = false").is_empty());
        let mut t = Tweaks::missed("not found");
        assert!(Switch::NoMessageFade.patches(&t).is_err());
        let site = patch(&[0xE8, 1, 2, 3], &[0xB0, 0x01, 0xEB, 0x01]);
        t.no_message_fade = Ok([site, site]);
        assert_eq!(Switch::NoMessageFade.patches(&t), Ok(vec![site, site]));
    }

    #[test]
    fn better_settings_is_one_switch_of_three_patches_on_by_default() {
        let on = |extra: &str| {
            wanted(&config(&format!(
                "[plugins.better_settings]\nenabled = true\n{extra}"
            )))
        };
        assert_eq!(on(""), vec![Switch::SettingsFade]);
        assert!(on("disableFade = false").is_empty());
        assert!(wanted(&config("[plugins.better_settings]\nenabled = false")).is_empty());
        let mut t = Tweaks::missed("not found");
        assert!(Switch::SettingsFade.patches(&t).is_err());
        let open = patch(&[0x0F, 0x84, 0xDA, 0], &[0, 0, 0, 0]);
        let close = patch(&[0x0F, 0x85], &[0x90, 0xE9]);
        let sidebar = patch(&[0x74], &[0xEB]);
        t.settings_fade = Ok([open, close, sidebar]);
        assert_eq!(
            Switch::SettingsFade.patches(&t),
            Ok(vec![open, close, sidebar])
        );
        assert_eq!(Switch::SettingsFade.label(), "disableFade");
    }

    #[test]
    fn no_pending_count_is_one_switch_on_by_default() {
        let on = |extra: &str| {
            wanted(&config(&format!(
                "[plugins.no_pending_count]\nenabled = true\n{extra}"
            )))
        };
        assert_eq!(on(""), vec![Switch::NoFriendCount]);
        assert!(on("hideFriendRequestsCount = false").is_empty());
        let mut t = Tweaks::missed("not found");
        assert!(Switch::NoFriendCount.patches(&t).is_err());
        let zero = patch(&[0x48, 0x89, 0x5c, 0x24], &[0x31, 0xc0, 0xc3, 0x90]);
        t.no_friend_count = Ok(vec![zero]);
        assert_eq!(Switch::NoFriendCount.patches(&t), Ok(vec![zero]));
    }

    #[test]
    fn the_stream_bypass_is_one_switch_of_many_patches_on_by_default() {
        let on = |extra: &str| {
            wanted(&config(&format!(
                "[plugins.fake_nitro]\nenabled = true\n{extra}"
            )))
        };
        assert_eq!(on(""), vec![Switch::StreamQuality, Switch::StreamHd]);
        assert_eq!(
            on("emoji_size = 64"),
            vec![Switch::StreamQuality, Switch::StreamHd],
            "FakeNitro's other settings leave it on"
        );
        assert!(on("enableStreamQualityBypass = false").is_empty());
        assert!(wanted(&config("[plugins.fake_nitro]\nenabled = false")).is_empty());
        assert_eq!(Switch::StreamQuality.plugin(), "fake_nitro");
        assert_eq!(Switch::StreamQuality.setting(), "enableStreamQualityBypass");
        let mut t = Tweaks::missed("not found");
        let err = Switch::StreamQuality.patches(&t).unwrap_err();
        assert!(err.contains("not found"), "{err}");
        let row = patch(&[1, 2, 0, 1], &[0, 2, 0, 0]);
        t.stream_gates = Ok(vec![row, row, row]);
        assert_eq!(Switch::StreamQuality.patches(&t), Ok(vec![row; 3]));
        // Bytes that are not the shipped ones leave the site alone, the open ones are no write.
        assert_eq!(check(&row, &[1, 2, 0, 1]), Ok(true));
        assert_eq!(check(&row, &[0, 2, 0, 0]), Ok(false));
        assert!(check(&row, &[1, 2, 1, 1]).is_err());
    }

    #[test]
    fn the_hd_button_check_is_a_switch_of_its_own_under_the_same_setting() {
        let on = |extra: &str| {
            wanted(&config(&format!(
                "[plugins.fake_nitro]\nenabled = true\n{extra}"
            )))
        };
        assert!(on("enableStreamQualityBypass = false").is_empty());
        assert_eq!(Switch::StreamHd.plugin(), "fake_nitro");
        assert_eq!(Switch::StreamHd.setting(), "enableStreamQualityBypass");
        assert_ne!(Switch::StreamHd.label(), Switch::StreamQuality.label());
        assert!(Switch::StreamHd.label().contains("HD button"));
        let mut t = Tweaks::missed("shape changed");
        let err = Switch::StreamHd.patches(&t).unwrap_err();
        assert!(err.contains("shape changed"), "{err}");
        // A miss of the tables leaves the HD button's check on, and the other way round.
        let allow = patch(&[0x56, 0x57, 0x53, 0x48], &[0x6A, 0x01, 0x58, 0xC3]);
        t.stream_hd = Ok(allow);
        assert_eq!(Switch::StreamHd.patches(&t), Ok(vec![allow]));
        assert!(Switch::StreamQuality.patches(&t).is_err());
        assert_eq!(check(&allow, &[0x56, 0x57, 0x53, 0x48]), Ok(true));
        assert_eq!(check(&allow, &[0x6A, 0x01, 0x58, 0xC3]), Ok(false));
        assert!(check(&allow, &[0x90, 0x90, 0x90, 0x90]).is_err());
    }

    #[test]
    fn always_animate_is_four_switches_each_alone() {
        let on = wanted(&config("[plugins.always_animate]\nenabled = true"));
        let all = [
            Switch::AnimateEmoji,
            Switch::AnimateGifs,
            Switch::AnimateStickers,
            Switch::AnimateHover,
        ];
        assert_eq!(on, all);
        assert!(wanted(&config("[plugins.always_animate]\nenabled = false")).is_empty());
        let mut labels = all.map(Switch::label).to_vec();
        labels.dedup();
        assert_eq!(labels.len(), 4, "each switch logs under its own name");
        assert!(
            all.iter()
                .all(|s| s.plugin() == super::super::cdn::ANIMATE_PLUGIN)
        );
        // A miss of one getter leaves the others on.
        let mut t = Tweaks::missed("shape changed");
        let yes = patch(&[0x83, 0xB9, 0x30, 0x14], &[0x6A, 0x01, 0x58, 0xC3]);
        let always = patch(&[0x83, 0xB9, 0x30, 0x14], &[0x6A, 0x00, 0x58, 0xC3]);
        t.animate_emoji = Ok(yes);
        t.animate_stickers = Ok(always);
        assert_eq!(Switch::AnimateEmoji.patches(&t), Ok(vec![yes]));
        assert_eq!(Switch::AnimateStickers.patches(&t), Ok(vec![always]));
        let err = Switch::AnimateGifs.patches(&t).unwrap_err();
        assert!(err.contains("shape changed"), "{err}");
        // The hover gate's `or dl, al` made `test al, al`, alone too.
        assert!(Switch::AnimateHover.patches(&t).is_err());
        let gate = patch(&[0x08, 0xC2], &[0x84, 0xC0]);
        t.animate_hover = Ok(gate);
        assert_eq!(Switch::AnimateHover.patches(&t), Ok(vec![gate]));
        assert_eq!(check(&gate, &[0x08, 0xC2]), Ok(true));
        assert_eq!(check(&gate, &[0x84, 0xC0]), Ok(false));
        assert_eq!(check(&yes, &[0x83, 0xB9, 0x30, 0x14]), Ok(true));
        assert_eq!(check(&yes, &[0x6A, 0x01, 0x58, 0xC3]), Ok(false));
    }

    #[test]
    fn a_missed_locator_is_an_error_of_that_switch_only() {
        let mut t = Tweaks::missed("not found");
        t.spotify_idle_activity = Ok(patch(&[0x85], &[0x39]));
        assert!(Switch::SpotifyAutoPause.patch(&t).is_err());
        assert_eq!(
            Switch::SpotifyIdleActivity.patch(&t),
            Ok(patch(&[0x85], &[0x39]))
        );
    }

    #[test]
    fn only_the_shipped_bytes_are_overwritten() {
        let p = patch(&[0x0f, 0x85], &[0x90, 0xe9]);
        assert_eq!(check(&p, &[0x0f, 0x85]), Ok(true));
        assert_eq!(check(&p, &[0x90, 0xe9]), Ok(false), "already patched");
        assert_eq!(
            check(&p, &[0xe9, 0x00]),
            Err(TweakError::Changed(vec![0xe9, 0x00])),
            "another mod's bytes"
        );
        // Any length up to 8 is checked here; Windows' writer takes 1, 2 or 4 only.
        let odd = patch(&[1, 2, 3], &[4, 5, 6]);
        assert_eq!(check(&odd, &[1, 2, 3]), Ok(true));
        let mut long = patch(&[1; 8], &[2; 8]);
        long.len = 9;
        assert_eq!(check(&long, &[1; 8]), Err(TweakError::Length(9)));
    }

    /// The bytes of `pe` (a file) at `rva`.
    fn at<'a>(pe: &crate::pe::Pe<'a>, rva: usize, len: usize) -> &'a [u8] {
        let s = pe
            .sections
            .iter()
            .find(|s| {
                let start = s.virtual_address as usize;
                (start..start + s.virtual_size as usize).contains(&rva)
            })
            .expect("rva in a section");
        let off = rva - s.virtual_address as usize;
        &pe.section_data(s).expect("section bytes")[off..off + len]
    }

    /// Every tweak resolves on real builds, and its site holds the bytes it ships. Runs only when
    /// `PHOECORD_PHOENIX_EXE` names local `Discord.exe` files (separated like `PATH`): client
    /// binaries never go into the repository.
    #[test]
    fn the_tweaks_resolve_on_the_given_builds() {
        let Some(paths) = std::env::var_os("PHOECORD_PHOENIX_EXE") else {
            eprintln!("PHOECORD_PHOENIX_EXE is not set: nothing to check");
            return;
        };
        for path in std::env::split_paths(&paths) {
            let name = path.display().to_string();
            let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            let pe = crate::pe::Pe::parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
            let targets = crate::structural::locate(&pe, pe.image_base as usize, None)
                .unwrap_or_else(|| panic!("{name}: no function table"));
            assert!(
                targets.resolve_font.is_ok(),
                "{name}: resolve_font: {:?}",
                targets.resolve_font
            );
            assert!(
                targets.sounds.is_ok(),
                "{name}: sounds: {:?}",
                targets.sounds
            );
            let tweaks = &targets.tweaks;
            for (tweak, found) in tweaks.report() {
                assert!(found.is_ok(), "{name}: {tweak}: {found:?}");
            }
            for s in Switch::SWITCHES
                .into_iter()
                .chain([Switch::QuickReactions(8)])
            {
                for p in s.patches(tweaks).unwrap() {
                    assert_eq!(check(&p, at(&pe, p.site, p.len)), Ok(true), "{name}: {s:?}");
                    assert!(
                        one_line(p.site, p.len),
                        "{name}: {s:?}: crosses a cache line, apply refuses it ({p:?})"
                    );
                }
            }
        }
    }
}
