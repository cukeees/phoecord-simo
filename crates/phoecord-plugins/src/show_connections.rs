//! ShowConnections: the linked accounts on a profile, one icon each (Vencord: ShowConnections).
//!
//! Ported from Vencord `src/plugins/showConnections/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author TheKodeToad). Vencord puts a row of icons into the
//! user popout and the DM sidebar: the icon of each account's service at `iconSize` pixels, a gap
//! of `iconSpacing` between them, a click opening the account's page when the service has one
//! and copying the account's name when it has not, a tooltip with the name and a verified mark.
//! Here the accounts are the ones in the client's own `GET /users/{id}/profile` answers (the
//! loader's profile surface keeps them) and this plugin gives that surface the pieces that are
//! Vencord's own: the settings ([`Options`], filled into [`shared_options`] while the plugin is
//! on), the service table ([`service`]) and the account's page ([`profile_url`]). Traffic is
//! never changed.
//!
//! Settings (`[plugins.show_connections]`): `iconSize` (pixels, default 20, at least 1) and
//! `iconSpacing` (`0` Compact, `1` Cozy, `2` Roomy; default Cozy). The gap is `spacing * 2 + 4`
//! pixels, as in Vencord.
//!
//! Icons: Vencord uses the client's own service icons, which Phoenix does not hand out. The
//! plugin bundles Simple Icons' marks (CC0, white, 128 px) and a globe for a domain
//! (`scripts/make_connection_icons.py`), and the profile draws [`icon_url`], an address on
//! `discord.com` that the proxy and the in-process `send` hook answer from the bundle
//! ([`local_icon`]); nothing is fetched. An account of a service without a mark (Amazon Music,
//! Xbox, one not known here) is left out of the row. Not ported: the tooltip (the UI kit has
//! none) and the light-theme icon (the profile is drawn for the dark theme only).

use crate::music_rich_presence::encode_component;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const PLUGIN_ID: &str = "show_connections";
/// The `iconSize` default. Vencord's is 32; the owner wants the smaller icons (2026-12-10).
pub const DEFAULT_SIZE: u32 = 20;
/// Where the icons are served: the client asks for `https://discord.com` + this + `<name>.png`
/// and the proxy and the in-process `send` hook answer from [`ICONS`], so no icon request ever
/// leaves the machine.
pub const ICON_PATH: &str = "/__phoecord/icons/";
const ICON_ORIGIN: &str = "https://discord.com";

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        /// The bundled icons: Simple Icons' marks (CC0) and a globe for `domain`, white on
        /// transparent, 128 px (`scripts/make_connection_icons.py`).
        pub const ICONS: &[(&str, &[u8])] = &[
            $(($name, include_bytes!(concat!("../assets/connections/", $name, ".png")))),*
        ];
    };
}

icons!(
    "battledotnet",
    "bluesky",
    "bungie",
    "crunchyroll",
    "domain",
    "ebay",
    "epicgames",
    "facebook",
    "github",
    "instagram",
    "leagueoflegends",
    "mastodon",
    "paypal",
    "playstation",
    "reddit",
    "riotgames",
    "roblox",
    "spotify",
    "steam",
    "tiktok",
    "twitch",
    "x",
    "youtube",
);

/// Vencord's `Spacing`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spacing {
    Compact,
    #[default]
    Cozy,
    Roomy,
}

impl Spacing {
    pub const ALL: [Spacing; 3] = [Spacing::Compact, Spacing::Cozy, Spacing::Roomy];

    /// The setting's value.
    pub fn value(self) -> i64 {
        self as i64
    }

    /// The gap between icons, in pixels: Vencord's `spacing * 2 + 4`.
    pub fn px(self) -> f32 {
        (self.value() * 2 + 4) as f32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// The side of an icon, in pixels.
    pub icon_size: u32,
    pub spacing: Spacing,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            icon_size: DEFAULT_SIZE,
            spacing: Spacing::default(),
        }
    }
}

impl Options {
    /// The two settings; a value Vencord does not take keeps the default.
    pub fn read(host: &dyn Host) -> Options {
        let size = host
            .setting("iconSize")
            .and_then(|v| match v {
                Val::Int(n) => Some(n),
                Val::Float(f) if f.fract() == 0.0 => Some(f as i64),
                Val::Str(s) => s.trim().parse().ok(),
                _ => None,
            })
            .filter(|n| (1..=1024).contains(n));
        let spacing = host.setting("iconSpacing").and_then(|v| {
            let n = v
                .as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))?;
            Spacing::ALL.into_iter().find(|s| s.value() == n)
        });
        Options {
            icon_size: size.map_or(DEFAULT_SIZE, |n| n as u32),
            spacing: spacing.unwrap_or_default(),
        }
    }
}

/// The options the plugin last read, for the profile to draw with. They are the defaults until
/// the plugin has seen an event.
#[derive(Default)]
pub struct Model(Mutex<Options>);

impl Model {
    fn lock(&self) -> MutexGuard<'_, Options> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn options(&self) -> Options {
        *self.lock()
    }

    pub fn set(&self, options: Options) {
        *self.lock() = options;
    }
}

/// The process's model; the built-in plugin fills it.
pub fn shared_options() -> Arc<Model> {
    static MODEL: std::sync::OnceLock<Arc<Model>> = std::sync::OnceLock::new();
    MODEL.get_or_init(Arc::default).clone()
}

/// A service Discord links accounts of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Service {
    /// Discord's id for it (`type` of the account).
    pub id: &'static str,
    pub name: &'static str,
    /// The name of its bundled icon ([`ICONS`]); `None` where there is no mark, and the account
    /// is left out of the row.
    pub icon: Option<&'static str>,
}

const fn svc(id: &'static str, name: &'static str, icon: Option<&'static str>) -> Service {
    Service { id, name, icon }
}

/// Discord's services. Names are not translated.
pub const SERVICES: &[Service] = &[
    svc("amazon-music", "Amazon Music", None),
    svc("battlenet", "Battle.net", Some("battledotnet")),
    svc("bluesky", "Bluesky", Some("bluesky")),
    svc("bungie", "Bungie.net", Some("bungie")),
    svc("crunchyroll", "Crunchyroll", Some("crunchyroll")),
    svc("domain", "Domain", Some("domain")),
    svc("ebay", "eBay", Some("ebay")),
    svc("epicgames", "Epic Games", Some("epicgames")),
    svc("facebook", "Facebook", Some("facebook")),
    svc("github", "GitHub", Some("github")),
    svc("instagram", "Instagram", Some("instagram")),
    svc(
        "leagueoflegends",
        "League of Legends",
        Some("leagueoflegends"),
    ),
    svc("mastodon", "Mastodon", Some("mastodon")),
    svc("paypal", "PayPal", Some("paypal")),
    svc("playstation", "PlayStation Network", Some("playstation")),
    svc("reddit", "Reddit", Some("reddit")),
    svc("riotgames", "Riot Games", Some("riotgames")),
    svc("roblox", "Roblox", Some("roblox")),
    svc("spotify", "Spotify", Some("spotify")),
    svc("steam", "Steam", Some("steam")),
    svc("tiktok", "TikTok", Some("tiktok")),
    svc("twitch", "Twitch", Some("twitch")),
    svc("twitter", "X (Twitter)", Some("x")),
    svc("xbox", "Xbox", None),
    svc("youtube", "YouTube", Some("youtube")),
];

/// The service of an account's `type`; Vencord's `useLegacyPlatformType` maps the old Twitter
/// type to the current one.
pub fn service(kind: &str) -> Option<&'static Service> {
    let kind = if kind == "twitter_legacy" {
        "twitter"
    } else {
        kind
    };
    SERVICES.iter().find(|s| s.id == kind)
}

/// The link the profile gives the image element for a service's icon, `None` for a service
/// with no icon (the account is left out). [`local_icon`] answers it.
pub fn icon_url(kind: &str) -> Option<String> {
    let name = service(kind)?.icon?;
    ICONS
        .iter()
        .any(|(n, _)| *n == name)
        .then(|| format!("{ICON_ORIGIN}{ICON_PATH}{name}.png"))
}

/// The bundled icon `url` (or a bare path) asks for, if it is one of [`icon_url`]'s; the query
/// is ignored. What the proxy and the in-process `send` hook answer a `GET` of it with.
pub fn local_icon(url: &str) -> Option<&'static [u8]> {
    let url = url.split(['?', '#']).next().unwrap_or("");
    let path = match url.strip_prefix(ICON_ORIGIN) {
        Some(path) => path,
        None if url.starts_with('/') => url,
        None => return None,
    };
    let name = path.strip_prefix(ICON_PATH)?.strip_suffix(".png")?;
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// The page of an account, as the client's own `getPlatformUserUrl` of each service gives it
/// (`id` is the account's id at the service, `name` its name there). `None` where the service has
/// no page to open: a click copies the name instead.
pub fn profile_url(kind: &str, id: &str, name: &str) -> Option<String> {
    let by_name = |base: &str| Some(format!("{base}{}", encode_component(name)));
    let by_id = |base: &str| Some(format!("{base}{}", encode_component(id)));
    match service(kind)?.id {
        "amazon-music" => by_id("https://music.amazon.com/user-profiles/"),
        "bluesky" => by_name("https://bsky.app/profile/"),
        "bungie" => by_id("https://www.bungie.net/7/en/User/Profile/254/"),
        "domain" => {
            let ok = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
            ok.then(|| format!("https://{name}"))
        }
        "ebay" => by_name("https://www.ebay.com/usr/"),
        "facebook" => by_id("https://www.facebook.com/"),
        "github" => by_name("https://github.com/"),
        "instagram" => by_name("https://www.instagram.com/"),
        "mastodon" => {
            let (user, host) = name.trim_start_matches('@').split_once('@')?;
            let ok = !user.is_empty()
                && !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
            ok.then(|| format!("https://{host}/@{}", encode_component(user)))
        }
        "reddit" => by_name("https://www.reddit.com/user/"),
        "roblox" => Some(format!(
            "https://www.roblox.com/users/{}/profile",
            encode_component(id)
        )),
        "spotify" => by_id("https://open.spotify.com/user/"),
        "steam" => by_id("https://steamcommunity.com/profiles/"),
        "tiktok" => Some(format!(
            "https://www.tiktok.com/@{}",
            encode_component(name)
        )),
        "twitch" => by_name("https://twitch.tv/"),
        "twitter" => by_name("https://twitter.com/"),
        "youtube" => by_id("https://www.youtube.com/channel/"),
        // Battle.net, Crunchyroll, Epic Games, League of Legends, PayPal, PlayStation, Riot
        // Games and Xbox have no page.
        _ => None,
    }
}

/// `GET /users/{id}/profile`, with any query string.
fn is_profile(method: &str, route: &str) -> bool {
    method == "GET"
        && route
            .trim_end_matches('/')
            .strip_prefix("/users/")
            .and_then(|r| r.strip_suffix("/profile"))
            .is_some_and(|id| id.parse::<u64>().is_ok())
}

pub struct ShowConnections {
    manifest: Manifest,
    model: Arc<Model>,
}

impl ShowConnections {
    pub fn new() -> ShowConnections {
        ShowConnections::with_model(Arc::default())
    }

    /// The plugin, keeping the options it reads in `model`.
    pub fn with_model(model: Arc<Model>) -> ShowConnections {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ShowConnections",
            env!("CARGO_PKG_VERSION"),
            "Show connected accounts in user popouts and the DM sidebar",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["TheKodeToad".into()];
        m.vencord = Some("ShowConnections".into());
        ShowConnections { manifest: m, model }
    }
}

impl Default for ShowConnections {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ShowConnections {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => name == &"READY",
            EventKind::RestResponse { method, route } => is_profile(method, route),
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        // The settings can change at any time, and a profile is opened after the answer that
        // tells the options; reading on each is cheap.
        if matches!(event, Event::Dispatch { .. } | Event::RestResponse { .. }) {
            self.model.set(Options::read(host));
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Cfg;

    #[test]
    fn the_settings_are_vencords_and_a_bad_value_keeps_the_default() {
        assert_eq!(Options::read(&Cfg::default()), Options::default());
        let h = Cfg::default()
            .with("iconSize", Val::Int(48))
            .with("iconSpacing", Val::Int(2));
        assert_eq!(
            Options::read(&h),
            Options {
                icon_size: 48,
                spacing: Spacing::Roomy
            }
        );
        let h = Cfg::default()
            .with("iconSize", Val::Int(0))
            .with("iconSpacing", Val::Int(7));
        assert_eq!(Options::read(&h), Options::default());
        let h = Cfg::default().with("iconSize", Val::Str("20".into()));
        assert_eq!(Options::read(&h).icon_size, 20);
    }

    #[test]
    fn the_gap_is_spacing_times_two_plus_four() {
        let gaps: Vec<f32> = Spacing::ALL.into_iter().map(Spacing::px).collect();
        assert_eq!(gaps, [4.0, 6.0, 8.0]);
        assert_eq!(Spacing::default(), Spacing::Cozy);
    }

    #[test]
    fn accounts_link_to_their_pages() {
        let url = |kind: &str, id: &str, name: &str| profile_url(kind, id, name);
        assert_eq!(
            url("github", "1", "octo cat"),
            Some("https://github.com/octo%20cat".into())
        );
        assert_eq!(
            url("steam", "7656", "x"),
            Some("https://steamcommunity.com/profiles/7656".into())
        );
        assert_eq!(
            url("twitter_legacy", "1", "jack"),
            Some("https://twitter.com/jack".into())
        );
        assert_eq!(
            url("mastodon", "1", "ann@mastodon.social"),
            Some("https://mastodon.social/@ann".into())
        );
        assert_eq!(url("mastodon", "1", "nobody"), None);
        assert_eq!(
            url("domain", "1", "example.com"),
            Some("https://example.com".into())
        );
        assert_eq!(url("domain", "1", "evil.com/x?y"), None);
        // No page: a click copies the name.
        assert_eq!(url("xbox", "1", "gamer"), None);
        assert_eq!(url("paypal", "1", "p"), None);
        assert_eq!(url("nonexistent", "1", "n"), None);
    }

    #[test]
    fn every_link_is_https() {
        for s in SERVICES {
            if let Some(url) = profile_url(s.id, "123", "name@host.example") {
                assert!(url.starts_with("https://"), "{}", s.id);
            }
        }
    }

    #[test]
    fn icons_come_from_the_table() {
        assert_eq!(
            icon_url("github").as_deref(),
            Some("https://discord.com/__phoecord/icons/github.png")
        );
        assert_eq!(
            icon_url("twitter_legacy").as_deref(),
            Some("https://discord.com/__phoecord/icons/x.png")
        );
        assert_eq!(icon_url("xbox"), None);
        assert_eq!(icon_url("unknown"), None);
        let mut ids: Vec<_> = SERVICES.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SERVICES.len());
    }

    #[test]
    fn the_plugin_keeps_the_options_it_reads() {
        let model = Arc::new(Model::default());
        let plugin = ShowConnections::with_model(model.clone());
        assert!(plugin.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(!plugin.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        assert!(plugin.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/users/5/profile"
        }));
        assert!(!plugin.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/users/@me"
        }));
        let mut h = Cfg::default().with("iconSize", Val::Int(40));
        let mut d = Val::Null;
        plugin.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/users/5/profile",
                status: 200,
                body: &mut d,
            },
        );
        assert_eq!(model.options().icon_size, 40);
    }

    #[test]
    fn every_service_with_an_icon_has_a_png_that_is_served_locally() {
        for service in SERVICES {
            let Some(url) = icon_url(service.id) else {
                continue;
            };
            let png = local_icon(&url).unwrap_or_else(|| panic!("{} is not served", service.id));
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "{}", service.id);
        }
        // Every bundled file is named by a service, and the badge is only for a service with none.
        for (name, _) in ICONS {
            assert!(SERVICES.iter().any(|s| s.icon == Some(*name)), "{name}");
        }
        for service in SERVICES {
            if let Some(name) = service.icon {
                assert!(
                    ICONS.iter().any(|(n, _)| *n == name),
                    "{name} is not bundled"
                );
            }
        }
    }

    #[test]
    fn only_the_bundled_icons_are_answered() {
        let github = icon_url("github").unwrap();
        assert!(local_icon(&github).is_some());
        assert!(local_icon(&format!("{github}?size=64")).is_some());
        assert!(local_icon("/__phoecord/icons/github.png").is_some());
        assert!(local_icon("https://discord.com/__phoecord/icons/nope.png").is_none());
        assert!(local_icon("https://discord.com/__phoecord/icons/../x.png").is_none());
        // Another host is never answered.
        assert!(local_icon("https://example.com/__phoecord/icons/github.png").is_none());
        assert!(local_icon("https://discord.com/api/v9/users/@me").is_none());
    }
}
