//! RadialStatus: the status as a coloured ring around the avatar (BetterDiscord: RadialStatus).
//!
//! A port of the idea of Gibbu's RadialStatus theme for BetterDiscord, asked for in PhoeCord's
//! #feature-request (task P.85). The theme hides the small status dot on an avatar and draws the
//! status as a ring around the whole avatar instead: green online, yellow idle, red do not
//! disturb. Phoenix has no CSS, so here it is a plugin: the loader (`hooks::radial_status`) hooks
//! the client's one avatar component. Before an avatar is drawn it tells the client to draw no
//! status dot, and after it pins a ring of the status colour over the avatar, wherever the avatar
//! is (the member list, the DM list, messages, profiles).
//!
//! The status comes from PlatformIndicators' presence model
//! ([`crate::platform_indicators::shared_presences`]), which this plugin feeds from the gateway
//! while PlatformIndicators is off. A user with no presence seen (offline, or not in a list the
//! client loaded) keeps the client's own avatar and dot. Someone who streams needs nothing
//! of the model: the client gives that avatar the status byte 4, and its ring is purple. Not done:
//! avatars without a picture of their own (Discord's default ones name no user). Needs a client
//! restart.

use crate::platform_indicators::{EVENTS, Presences, Status, shared_presences};
use crate::state::{dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
use std::sync::Arc;

pub const PLUGIN_ID: &str = "radial_status";

/// The ring's colour for `status`, `0xRRGGBB`: Discord's own status colours.
pub fn color(status: Status) -> u32 {
    match status {
        Status::Online => 0x23a55a,
        Status::Idle => 0xf0b232,
        Status::DoNotDisturb => 0xf23f43,
    }
}

/// What a ring shows: the presence model's statuses, and the two more the client's own avatar
/// can say (offline, streaming), as Gibbu's theme draws them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Online,
    Idle,
    DoNotDisturb,
    Offline,
    Streaming,
}

impl Tone {
    /// The ring's colour, `0xRRGGBB`: Discord's own status colours.
    pub fn rgb(self) -> u32 {
        match self {
            Tone::Online => color(Status::Online),
            Tone::Idle => color(Status::Idle),
            Tone::DoNotDisturb => color(Status::DoNotDisturb),
            // Gibbu's offline grey (`--rs-offline-color`).
            Tone::Offline => 0x80848e,
            Tone::Streaming => 0x593695,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Tone::Online => "online",
            Tone::Idle => "idle",
            Tone::DoNotDisturb => "dnd",
            Tone::Offline => "offline",
            Tone::Streaming => "streaming",
        }
    }
}

impl From<Status> for Tone {
    fn from(status: Status) -> Tone {
        match status {
            Status::Online => Tone::Online,
            Status::Idle => Tone::Idle,
            Status::DoNotDisturb => Tone::DoNotDisturb,
        }
    }
}

/// The ring's width for an avatar of `side` pixels: Gibbu's `--rs-width`, 2 px, thinner on the
/// smallest avatars.
pub fn width(side: u16) -> f32 {
    if side >= 32 { 2.0 } else { 1.5 }
}

/// The gap between the ring and the picture: Gibbu's `--rs-small-spacing` (2 px), and
/// `--rs-large-spacing` (3 px) on the popouts' and profiles' avatars (80 px and more).
pub fn gap(side: u16) -> f32 {
    if side >= 80 { 3.0 } else { 2.0 }
}

/// The side the picture is drawn at inside an avatar box of `side` pixels, as Gibbu's theme
/// insets it (the ring on the box's edge, then the gap): `side - 2 * (width + gap)`.
pub fn picture(side: u16) -> f32 {
    f32::from(side) - 2.0 * (width(side) + gap(side))
}

pub struct RadialStatus {
    manifest: Manifest,
    presences: Arc<Presences>,
}

impl RadialStatus {
    pub fn new() -> RadialStatus {
        RadialStatus::with_model(shared_presences())
    }

    /// The plugin, feeding `presences`.
    pub fn with_model(presences: Arc<Presences>) -> RadialStatus {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "RadialStatus",
            env!("CARGO_PKG_VERSION"),
            "The status as a coloured ring around the avatar",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Gibbu".into()];
        RadialStatus {
            manifest: m,
            presences,
        }
    }
}

impl Default for RadialStatus {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for RadialStatus {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if is_one_of(name, EVENTS))
    }

    /// The presences come from the gateway: without this the loader never decodes it.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event
            && is_one_of(name, EVENTS)
            // PlatformIndicators feeds the same model while it is on.
            && host.plugin_enabled("platform_indicators") != Some(true)
        {
            let me = host.self_id();
            self.presences.observe(name, dispatch_data(payload), me);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_plugin_runtime::Chain;

    const ANN: u64 = 168_290_535_847_493_632;
    const BOB: u64 = 336_081_411_050_045_440;

    fn presence(user: u64, desktop: &str, mobile: Option<&str>) -> String {
        let mobile = mobile.map_or(String::new(), |m| format!(r#","mobile":"{m}""#));
        format!(
            r#"{{"user":{{"id":"{user}"}},"status":"{desktop}","client_status":{{"desktop":"{desktop}"{mobile}}}}}"#
        )
    }

    fn fed(platform_indicators_on: bool) -> Arc<Presences> {
        let model = Arc::new(Presences::default());
        let chain = Chain::new(vec![Box::new(RadialStatus::with_model(model.clone()))]);
        let mut h = Rec::default();
        h.plugins
            .insert("platform_indicators".into(), platform_indicators_on);
        for (user, desktop, mobile) in [(ANN, "dnd", Some("online")), (BOB, "idle", None)] {
            let mut d = j(&presence(user, desktop, mobile));
            chain.dispatch(&mut h, "PRESENCE_UPDATE", &mut d, &mut Vec::new());
        }
        model
    }

    #[test]
    fn the_plugin_feeds_the_presences_and_the_shown_status_wins() {
        let model = fed(false);
        // The presence's own status, as the client shows it: do not disturb, though the phone
        // is online.
        assert_eq!(model.status(ANN), Some(Status::DoNotDisturb));
        assert_eq!(model.status(BOB), Some(Status::Idle));
        assert_eq!(model.status(1), None);
    }

    #[test]
    fn bots_get_their_status_too() {
        let model = Arc::new(Presences::default());
        let chain = Chain::new(vec![Box::new(RadialStatus::with_model(model.clone()))]);
        let mut h = Rec::default();
        h.plugins.insert("platform_indicators".into(), false);
        // A bot's presence from the member list: a status, no `client_status`.
        let mut d = j(
            r#"{"guild_id":"1","ops":[{"op":"SYNC","items":[{"member":{"user":{"id":"77","bot":true},
               "presence":{"user":{"id":"77"},"status":"online","client_status":{}}}}]}]}"#,
        );
        chain.dispatch(&mut h, "GUILD_MEMBER_LIST_UPDATE", &mut d, &mut Vec::new());
        assert_eq!(model.status(77), Some(Status::Online));
        // Offline: no status, no ring.
        let mut d = j(r#"{"user":{"id":"77"},"status":"offline","client_status":{}}"#);
        chain.dispatch(&mut h, "PRESENCE_UPDATE", &mut d, &mut Vec::new());
        assert_eq!(model.status(77), None);
    }

    #[test]
    fn with_platform_indicators_on_it_leaves_the_model_to_it() {
        assert_eq!(fed(true).status(BOB), None);
    }

    #[test]
    fn the_rings_colours_and_widths() {
        assert_eq!(color(Status::Online), 0x23a55a);
        assert_eq!(color(Status::Idle), 0xf0b232);
        assert_eq!(color(Status::DoNotDisturb), 0xf23f43);
        assert_eq!(width(40), 2.0);
        assert_eq!(width(24), 1.5);
    }
}
