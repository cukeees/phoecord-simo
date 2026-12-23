//! SpotifyTweaks: Spotify keeps playing while you talk in voice, and your activity keeps showing
//! what you listen to while you are idle.
//!
//! No Vencord original in its official list; a 2.4.23 port of the reused code's plugin (behaviour
//! and setting keys kept). Phoenix pauses Spotify after 30 s of talking in voice, and its presence
//! builder drops the Spotify activity once you go idle. Both are changed in the client's code by
//! the loader, one instruction each, found by the structural locators
//! (`phoecord_loader::hooks::tweaks`); this plugin is the switch and its settings, and reacts to
//! no traffic.
//!
//! A third setting, `freeListenAlong`, is traffic: Listen Along on a free Spotify account (a port of
//! The reference mod `spotify-tweaks` 0.3.0 and Vencord's SpotifyCrack). The client reads the Spotify
//! profile (`GET https://api.spotify.com/v1/me`) and offers Listen Along only when its `product` is
//! `premium`, so the plugin answers that read with `product: "premium"`. Turning repeat off before
//! following the host (`PUT /v1/me/player/repeat`) fails on a free account, and Listen Along then
//! does not follow the host, so that one is answered here with the empty `204` Spotify documents
//! (the call itself is not sent; a Premium user who sets this loses that repeat change). The
//! proxy opens `api.spotify.com` up only while this plugin is on with the setting on
//! (`Config::intercepts`); in-process the client's own requests pass the hook as they are. The
//! routes are `/v1/me` behind the proxy and `/me` in-process (the hook drops the version).
//!
//! Settings (`[plugins.spotify_tweaks]`, off by default): `keepPlayingInVoice` (`true`),
//! `keepActivityWhenIdle` (`true`), `freeListenAlong` (`false`). Read when the client starts: a
//! change needs a client restart.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

const PLUGIN_ID: &str = "spotify_tweaks";

pub struct SpotifyTweaks {
    manifest: Manifest,
}

impl SpotifyTweaks {
    pub fn new() -> SpotifyTweaks {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "SpotifyTweaks",
            env!("CARGO_PKG_VERSION"),
            "Keeps Spotify playing while you talk in voice, keeps its activity while you are idle, and can offer Listen Along without Premium (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        SpotifyTweaks { manifest: m }
    }
}

impl Default for SpotifyTweaks {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SpotifyTweaks {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader patches the client; only Free Listen Along looks at the traffic.
    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => is_repeat(method, route),
            EventKind::RestResponse { method, route } => is_profile(method, route),
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if !host
            .setting("freeListenAlong")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            return Verdict::Pass;
        }
        match event {
            Event::RestRequest { method, route, .. } if is_repeat(method, route) => {
                Verdict::Reply {
                    status: 204,
                    body: None,
                }
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } if is_profile(method, route) => premium(body),
            _ => Verdict::Pass,
        }
    }
}

/// Spotify's profile read: `/v1/me` as the proxy names it, `/me` in-process.
fn is_profile(method: &str, route: &str) -> bool {
    method == "GET" && matches!(route, "/v1/me" | "/me")
}

/// Setting repeat, which Listen Along does before it follows the host.
fn is_repeat(method: &str, route: &str) -> bool {
    method == "PUT" && matches!(route, "/v1/me/player/repeat" | "/me/player/repeat")
}

/// Sets a Spotify profile's `product` to `premium`. Only a Spotify user object counts (its `uri`
/// is `spotify:user:…`), so no other `/me` is touched.
fn premium(body: &mut Val) -> Verdict {
    if !body
        .str_at(&["uri"])
        .is_some_and(|u| u.starts_with("spotify:user:"))
        || body.str_at(&["product"]) == Some("premium")
        || body.get("product").is_none()
    {
        return Verdict::Pass;
    }
    body.set("product", Val::Str("premium".into()));
    Verdict::Changed
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::testutil::{Cfg, j};

    #[test]
    fn it_wants_only_the_two_spotify_calls() {
        let p = SpotifyTweaks::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/v1/me"
        }));
        assert!(p.wants(&EventKind::RestRequest {
            method: "PUT",
            route: "/me/player/repeat"
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/users/@me"
        }));
    }

    fn profile(p: &SpotifyTweaks, h: &mut Cfg, route: &str, body: &mut Val) -> Verdict {
        p.on_event(
            h,
            Event::RestResponse {
                method: "GET",
                route,
                status: 200,
                body,
            },
        )
    }

    #[test]
    fn a_free_profile_reads_as_premium_only_with_the_setting_on() {
        let p = SpotifyTweaks::new();
        let free = r#"{"uri":"spotify:user:a","product":"free","country":"TR"}"#;
        let mut body = j(free);
        let mut off = Cfg::default();
        assert_eq!(profile(&p, &mut off, "/v1/me", &mut body), Verdict::Pass);
        assert_eq!(body.str_at(&["product"]), Some("free"));
        let mut on = Cfg::default().with("freeListenAlong", Val::Bool(true));
        assert_eq!(profile(&p, &mut on, "/v1/me", &mut body), Verdict::Changed);
        assert_eq!(body.str_at(&["product"]), Some("premium"));
        assert_eq!(body.str_at(&["country"]), Some("TR"));
        let mut again = j(free);
        assert_eq!(profile(&p, &mut on, "/me", &mut again), Verdict::Changed);
        assert_eq!(profile(&p, &mut on, "/me", &mut body), Verdict::Pass);
        let mut other = j(r#"{"id":"1","product":"free"}"#);
        assert_eq!(profile(&p, &mut on, "/me", &mut other), Verdict::Pass);
        let mut error = j(r#"{"error":{"status":401}}"#);
        assert_eq!(profile(&p, &mut on, "/me", &mut error), Verdict::Pass);
    }

    #[test]
    fn repeat_is_answered_empty_with_the_setting_on() {
        let p = SpotifyTweaks::new();
        let ask = |h: &mut Cfg| {
            p.on_event(
                h,
                Event::RestRequest {
                    method: "PUT",
                    route: "/v1/me/player/repeat",
                    body: None,
                },
            )
        };
        assert_eq!(ask(&mut Cfg::default()), Verdict::Pass);
        let mut on = Cfg::default().with("freeListenAlong", Val::Bool(true));
        assert_eq!(
            ask(&mut on),
            Verdict::Reply {
                status: 204,
                body: None
            }
        );
    }
}
