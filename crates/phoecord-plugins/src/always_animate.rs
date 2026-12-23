//! AlwaysAnimate: animate what can be animated (Vencord: AlwaysAnimate).
//!
//! Ported from Vencord `src/plugins/alwaysAnimate/index.ts` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; author FieryFlames). Vencord makes every `canAnimate` of the
//! client true, so animated avatars, server icons and banners move without a hover, and also
//! animates status emojis, the server banner of discovery, gradient role colours and nameplates.
//!
//! Here (task P.46), with this plugin on at start (a change needs a client restart):
//!
//! - the loader's picture URL hook (`hooks::cdn`) passes the avatar, user banner, group chat
//!   icon and server icon builders a copy of their options with animation allowed, and the
//!   server banner builder its `animated` argument set, so the client asks for the animated
//!   picture (`.gif`, or WebP with `animated=true`) of an animated hash wherever it draws one;
//! - three loader patches (`hooks::tweaks`, located by `phoecord_sigs::locate::animate`): the
//!   getters of the account's `animate_emoji`, `gif_auto_play` and `animate_stickers` settings
//!   answer "animate" (true, and "always animate" for stickers), so animated emojis, GIFs and
//!   stickers move whatever the account says, while the settings page and what the client saves
//!   keep the account's values;
//! - a fourth loader patch (#1010, `locate::animate::hover_patch`): the DM's user profile panel
//!   asked Phoenix's media policy whether to play its banner only while the panel was hovered;
//!   its hover gate now asks the policy there too, so the panel's animated banner plays as in
//!   popouts and the full profile;
//! - Game Mode is off: Discord's experiment `2026-08-game-mode` turns emojis, GIFs and stickers
//!   off in the views on its own ("This is temporarily off while Game Mode is active"), so this
//!   plugin rewrites its assignment in `READY` and `GET /experiments` to "Not Eligible", the same
//!   rewrite the Experiments page makes for a picked variant ([`crate::experiment_data`],
//!   owner's decision 2026-12-12). The Experiments plugin runs after this one, so a variant the
//!   user picked there for this experiment still wins. Off, the plugin changes nothing.
//!
//! Each loader part turns off alone, logged, when its locator misses on a build. Not ported:
//! status emojis, gradient role colours, nameplates and profile effects (no hook on them yet).
//! Vencord's plugin has no settings, nor has this one.

use crate::experiment_data::{self as data, NOT_ELIGIBLE, Overrides, Seen};
use crate::state::dispatch_data_mut;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

const PLUGIN_ID: &str = "always_animate";
/// Discord's Game Mode experiment, which turns animations off.
pub const GAME_MODE: &str = "2026-08-game-mode";

/// The assignments the client gets: Game Mode not eligible.
fn overrides() -> Overrides {
    Overrides::from([(data::murmur3(GAME_MODE.as_bytes()), NOT_ELIGIBLE)])
}

fn is_experiments_route(method: &str, route: &str) -> bool {
    method == "GET" && route.trim_matches('/').split('?').next() == Some("experiments")
}

/// What `READY` said, for `GET /experiments` later.
#[derive(Default)]
struct Known {
    seen: HashMap<u32, Seen>,
    guilds: Vec<Val>,
}

pub struct AlwaysAnimate {
    manifest: Manifest,
    known: Mutex<Known>,
}

impl AlwaysAnimate {
    pub fn new() -> AlwaysAnimate {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "AlwaysAnimate",
            env!("CARGO_PKG_VERSION"),
            "Animates anything that can be animated",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["FieryFlames".into()];
        m.vencord = Some("AlwaysAnimate".into());
        AlwaysAnimate {
            manifest: m,
            known: Mutex::default(),
        }
    }
}

impl Default for AlwaysAnimate {
    fn default() -> Self {
        Self::new()
    }
}

fn verdict(host: &mut dyn Host, changed: bool, place: &str) -> Verdict {
    if !changed {
        return Verdict::Pass;
    }
    host.log(&format!(
        "always_animate: Game Mode ({GAME_MODE}) set to Not Eligible in {place}"
    ));
    Verdict::Changed
}

impl Plugin for AlwaysAnimate {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => *name == "READY",
            EventKind::RestResponse { method, route } => is_experiments_route(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch {
                name: "READY",
                payload,
                ..
            } => {
                let d = dispatch_data_mut(payload);
                let seen = data::learn(d);
                let changed = data::apply_ready(d, &overrides(), &seen, host.self_id());
                *self.known.lock().unwrap_or_else(PoisonError::into_inner) = Known {
                    seen,
                    guilds: data::guilds_of(d),
                };
                verdict(host, changed, "READY")
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } if is_experiments_route(method, route) => {
                let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
                let changed = data::apply_rest(body, &overrides(), &known.seen, &known.guilds);
                drop(known);
                verdict(host, changed, "GET /experiments")
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const HASH: i64 = 3_719_136_239;

    fn ready(p: &AlwaysAnimate, h: &mut Rec, payload: &mut Val) -> Verdict {
        p.on_event(
            h,
            Event::Dispatch {
                name: "READY",
                payload,
                extra: &mut Vec::new(),
            },
        )
    }

    #[test]
    fn the_hash_is_discords() {
        assert_eq!(i64::from(data::murmur3(GAME_MODE.as_bytes())), HASH);
    }

    #[test]
    fn game_mode_is_not_eligible_in_ready_and_the_rest_answer() {
        let p = AlwaysAnimate::new();
        let mut h = Rec::default();
        assert!(p.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        let mut payload = j(&format!(
            r#"{{"op":0,"t":"READY","d":{{"user":{{"id":"5"}},"experiments":[[{HASH},0,1,-1,0],[7,0,2,-1,0]]}}}}"#
        ));
        assert_eq!(ready(&p, &mut h, &mut payload), Verdict::Changed);
        let list = payload
            .at(&["d", "experiments"])
            .unwrap()
            .as_list()
            .to_vec();
        let bucket = |hash: i64| {
            list.iter()
                .map(Val::as_list)
                .find(|e| e[0].as_i64() == Some(hash))
                .map(|e| (e[2].as_i64(), e[3].as_i64()))
        };
        // Bucket and override "Not Eligible", as the Experiments page writes them.
        assert_eq!(bucket(HASH), Some((Some(-1), Some(-1))));
        assert_eq!(
            bucket(7),
            Some((Some(2), Some(-1))),
            "the other experiment stays"
        );
        assert!(h.logs.iter().any(|l| l.contains("Not Eligible in READY")));

        let route = "/experiments?with_guild_experiments=true";
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route
        }));
        let mut body = j(&format!(r#"{{"assignments":[[{HASH},0,1,-1,0]]}}"#));
        let v = p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route,
                status: 200,
                body: &mut body,
            },
        );
        assert_eq!(v, Verdict::Changed);
        let entry = body.get("assignments").unwrap().as_list()[0]
            .as_list()
            .to_vec();
        assert_eq!(entry[2].as_i64(), Some(-1));
    }

    #[test]
    fn without_game_mode_nothing_changes() {
        let p = AlwaysAnimate::new();
        let mut h = Rec::default();
        let mut payload = j(r#"{"op":0,"t":"READY","d":{"experiments":[[7,0,2,-1,0]]}}"#);
        let before = payload.clone();
        assert_eq!(ready(&p, &mut h, &mut payload), Verdict::Pass);
        assert_eq!(payload, before);
        assert!(h.logs.is_empty());
    }
}
