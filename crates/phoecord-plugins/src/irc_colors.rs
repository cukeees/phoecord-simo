//! IrcColors: each user's name in a colour of its own, picked from a hash of their id, as IRC
//! clients do (Vencord: IrcColors).
//!
//! Ported from Vencord `src/plugins/ircColors/index.ts` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; authors Grzesiek11, jamesbt365). Vencord's colour is
//! `hsl(xxh64(id) % 360, 100%, lightness%)`, with `xxh64` the 64-bit xxHash of the user id's
//! decimal string, seed 0 ([`name_color`]).
//!
//! Here the plugin feeds the names model ([`crate::names`]) from the gateway and keeps its
//! settings for the loader, which colours the author's name in each message's header (the row
//! hook, `hooks::row_ui`).
//!
//! Settings, as Vencord's: `lightness` (25 to 75, default 70),
//! `applyColorOnlyToUsersWithoutColor` and `applyColorOnlyInDms` (both off by default). Not ported:
//! `memberListColors` (the member list's names on Phoenix are not coloured by PhoeCord yet).

use crate::names::{Names, shared_names};
use crate::role_colors;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

pub const PLUGIN_ID: &str = "irc_colors";

/// The lightness slider's ends and default, in percent.
pub const LIGHTNESS_MIN: u8 = 25;
pub const LIGHTNESS_MAX: u8 = 75;
pub const LIGHTNESS_DEFAULT: u8 = 70;

/// What Vencord's settings set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// The colours' lightness in percent, [`LIGHTNESS_MIN`] to [`LIGHTNESS_MAX`].
    pub lightness: u8,
    /// Leave a name with a role colour as the client draws it.
    pub only_without_color: bool,
    /// Colour names in DMs only.
    pub only_in_dms: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            lightness: LIGHTNESS_DEFAULT,
            only_without_color: false,
            only_in_dms: false,
        }
    }
}

impl Options {
    /// The options in `host`'s settings: a switch not set keeps its default; the lightness is
    /// clamped to its slider.
    pub fn read(host: &dyn Host) -> Options {
        let flag = |key: &str, default: bool| {
            host.setting(key)
                .and_then(|v| v.as_bool())
                .unwrap_or(default)
        };
        let d = Options::default();
        Options {
            lightness: host
                .setting("lightness")
                .and_then(|v| match v {
                    Val::Float(f) => Some(f),
                    other => other.as_i64().map(|n| n as f64),
                })
                .map_or(d.lightness, |n| {
                    n.clamp(f64::from(LIGHTNESS_MIN), f64::from(LIGHTNESS_MAX))
                        .round() as u8
                }),
            only_without_color: flag("applyColorOnlyToUsersWithoutColor", d.only_without_color),
            only_in_dms: flag("applyColorOnlyInDms", d.only_in_dms),
        }
    }
}

/// 64-bit xxHash (XXH64) of `input` with `seed`, as `@intrnl/xxhash64` (Vencord's `h64`).
pub fn xxh64(input: &[u8], seed: u64) -> u64 {
    const P1: u64 = 0x9E37_79B1_85EB_CA87;
    const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    const P3: u64 = 0x1656_67B1_9E37_79F9;
    const P4: u64 = 0x85EB_CA77_C2B2_AE63;
    const P5: u64 = 0x27D4_EB2F_1656_67C5;
    let word = |b: &[u8]| u64::from_le_bytes(b[..8].try_into().unwrap_or_default());
    let round = |acc: u64, lane: u64| {
        acc.wrapping_add(lane.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1)
    };
    let merge = |acc: u64, val: u64| (acc ^ round(0, val)).wrapping_mul(P1).wrapping_add(P4);
    let mut rest = input;
    let mut h = if input.len() >= 32 {
        let mut v = [
            seed.wrapping_add(P1).wrapping_add(P2),
            seed.wrapping_add(P2),
            seed,
            seed.wrapping_sub(P1),
        ];
        while rest.len() >= 32 {
            for (i, acc) in v.iter_mut().enumerate() {
                *acc = round(*acc, word(&rest[8 * i..]));
            }
            rest = &rest[32..];
        }
        let mut h = v[0]
            .rotate_left(1)
            .wrapping_add(v[1].rotate_left(7))
            .wrapping_add(v[2].rotate_left(12))
            .wrapping_add(v[3].rotate_left(18));
        for lane in v {
            h = merge(h, lane);
        }
        h
    } else {
        seed.wrapping_add(P5)
    };
    h = h.wrapping_add(input.len() as u64);
    while rest.len() >= 8 {
        h = (h ^ round(0, word(rest)))
            .rotate_left(27)
            .wrapping_mul(P1)
            .wrapping_add(P4);
        rest = &rest[8..];
    }
    if rest.len() >= 4 {
        let lane = u64::from(u32::from_le_bytes(rest[..4].try_into().unwrap_or_default()));
        h = (h ^ lane.wrapping_mul(P1))
            .rotate_left(23)
            .wrapping_mul(P2)
            .wrapping_add(P3);
        rest = &rest[4..];
    }
    for &b in rest {
        h = (h ^ u64::from(b).wrapping_mul(P5))
            .rotate_left(11)
            .wrapping_mul(P1);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^ (h >> 32)
}

/// The hue (0 to 359) of `user`'s colour: `xxh64` of the id's decimal string, modulo 360.
pub fn hue(user: u64) -> u16 {
    (xxh64(user.to_string().as_bytes(), 0) % 360) as u16
}

/// `hsl(hue, 100%, lightness%)` as `0xRRGGBB`.
pub fn hsl(hue: u16, lightness: u8) -> u32 {
    let l = f64::from(lightness.min(100)) / 100.0;
    let a = l.min(1.0 - l);
    let h = f64::from(hue % 360);
    let channel = |n: f64| {
        let k = (n + h / 30.0) % 12.0;
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round().clamp(0.0, 255.0) as u32
    };
    (channel(0.0) << 16) | (channel(8.0) << 8) | channel(4.0)
}

/// The colour (`0xRRGGBB`) of `user`'s name on server `guild` (`None`: a DM). `None` when the
/// options leave it to the client: a server with `only_in_dms`, or a member with a coloured role
/// with `only_without_color`.
pub fn user_color(names: &Names, options: Options, guild: Option<u64>, user: u64) -> Option<u32> {
    if options.only_in_dms && guild.is_some() {
        return None;
    }
    if options.only_without_color && role_colors::member_color(names, guild, user).is_some() {
        return None;
    }
    Some(hsl(hue(user), options.lightness))
}

/// The colour of the author's name of message `message`, by [`user_color`]. `None` for a
/// message whose author the model does not know.
pub fn message_color(names: &Names, options: Options, message: u64) -> Option<u32> {
    let (guild, author) = names.author_of(message)?;
    user_color(names, options, guild, author)
}

/// What the plugin last read, for the loader. `None` before it ran.
#[derive(Default)]
pub struct Shared {
    options: Mutex<Option<Options>>,
}

impl Shared {
    /// The settings the plugin last read; the defaults before it ran.
    pub fn options(&self) -> Options {
        self.options
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unwrap_or_default()
    }

    fn set(&self, options: Options) {
        *self.options.lock().unwrap_or_else(PoisonError::into_inner) = Some(options);
    }
}

/// The settings of the built-in plugin, which the loader reads.
pub fn shared_options() -> Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct IrcColors {
    manifest: Manifest,
    names: Arc<Names>,
    shared: Arc<Shared>,
}

impl IrcColors {
    pub fn new() -> IrcColors {
        IrcColors::with(shared_names(), shared_options())
    }

    /// The plugin, feeding `names` and keeping its settings in `shared`.
    pub fn with(names: Arc<Names>, shared: Arc<Shared>) -> IrcColors {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "IrcColors",
            env!("CARGO_PKG_VERSION"),
            "Makes username colors in chat unique, like in IRC clients",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Grzesiek11".into(), "jamesbt365".into()];
        m.vencord = Some("IrcColors".into());
        IrcColors {
            manifest: m,
            names,
            shared,
        }
    }
}

impl Default for IrcColors {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for IrcColors {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => crate::state::is_one_of(name, crate::names::EVENTS),
            // The authors of a channel's history.
            EventKind::RestResponse { method, route } => Names::reads_rest(method, route),
            _ => false,
        }
    }

    /// The authors and role colours come from the gateway: without this the loader never decodes
    /// it.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } => {
                self.names.observe(name, payload);
                self.shared.set(Options::read(host));
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } => self.names.observe_rest(method, route, body),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xxh64_matches_the_reference() {
        // The reference implementation's vectors, seed 0.
        assert_eq!(xxh64(b"", 0), 0xEF46_DB37_51D8_E999);
        assert_eq!(xxh64(b"a", 0), 0xD24E_C4F1_A98C_6E5B);
        assert_eq!(xxh64(b"abc", 0), 0x44BC_2CF5_AD77_0999);
        // Past one 32-byte stripe, and with a seed.
        assert_eq!(
            xxh64(b"Nobody inspects the spammish repetition", 0),
            0xFBCE_A83C_8A37_8BF1
        );
    }

    #[test]
    fn hsl_matches_css() {
        assert_eq!(hsl(0, 50), 0xFF0000);
        assert_eq!(hsl(120, 50), 0x00FF00);
        assert_eq!(hsl(240, 50), 0x0000FF);
        assert_eq!(hsl(0, 100), 0xFFFFFF);
        assert_eq!(hsl(0, 0), 0x000000);
        // hsl(60, 100%, 70%): rgb(255, 255, 102).
        assert_eq!(hsl(60, 70), 0xFFFF66);
    }

    #[test]
    fn a_user_keeps_one_hue() {
        let id = 343_383_572_805_058_560;
        assert_eq!(hue(id), hue(id));
        assert!(hue(id) < 360);
        assert_eq!(hue(id), (xxh64(b"343383572805058560", 0) % 360) as u16);
    }

    #[test]
    fn the_options_decide_where_a_name_is_coloured() {
        let names = Names::default();
        let user = 42;
        let all = Options::default();
        assert_eq!(
            user_color(&names, all, Some(1), user),
            Some(hsl(hue(user), LIGHTNESS_DEFAULT))
        );
        assert!(user_color(&names, all, None, user).is_some());
        let dms = Options {
            only_in_dms: true,
            ..all
        };
        assert_eq!(user_color(&names, dms, Some(1), user), None);
        assert!(user_color(&names, dms, None, user).is_some());
        // A member the model has no role colour for keeps the hash colour.
        let plain_only = Options {
            only_without_color: true,
            ..all
        };
        assert!(user_color(&names, plain_only, Some(1), user).is_some());
        // An unknown message has no author to colour.
        assert_eq!(message_color(&names, all, 7), None);
    }

    #[test]
    fn the_settings_are_read_and_clamped() {
        let mut host = crate::testutil::Rec::default();
        assert_eq!(Options::read(&host), Options::default());
        host.settings.insert("lightness".into(), Val::Int(90));
        host.settings
            .insert("applyColorOnlyInDms".into(), Val::Bool(true));
        let read = Options::read(&host);
        assert_eq!(read.lightness, LIGHTNESS_MAX);
        assert!(read.only_in_dms);
        assert!(!read.only_without_color);
    }
}
