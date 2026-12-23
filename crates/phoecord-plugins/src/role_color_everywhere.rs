//! RoleColorEverywhere: the top role colour on names the client leaves plain (Vencord:
//! RoleColorEverywhere).
//!
//! Ported from Vencord `src/plugins/roleColorEverywhere/index.tsx` (GPL-3.0-or-later, Copyright
//! (c) 2022 Vendicated and contributors; authors KingFish, lewisakura, AutumnVN, Kyuuhachi,
//! jamesbt365). Vencord patches six places: `@mention`s in chat and in the message box, the
//! member list's role headers, the voice channel's user list, the reactors list, the poll
//! results, and (off by default) the text of each message.
//!
//! Here the plugin feeds the names model ([`crate::names`]) from the gateway and answers, for each
//! [`Surface`], which colour a name gets ([`user_color`], [`header_color`], [`message_color`]);
//! the loader's hooks draw it where the client's own view is found. The lookup itself is in
//! [`crate::role_colors`], which BetterRoleDot and ColorSighted share.
//!
//! Settings, as Vencord's: `chatMentions`, `memberList`, `voiceUsers`, `reactorsList`,
//! `pollResults` (default on), `colorChatMessages` (default off) and `messageSaturation` (0 to
//! 100, default 30). A name of a user with no coloured role, in a DM, or whom the model has not
//! seen keeps the client's colour.
//!
//! Not ported: the gradient role colours (`ENHANCED_ROLE_COLORS`): the model keeps the primary
//! colour only; the name colours EditUsers sets (`getNameColor`): here they are drawn in a message's
//! header only.

use crate::names::{Names, shared_names};
use crate::role_colors;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

const PLUGIN_ID: &str = "role_color_everywhere";

/// Where a name or a text is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    /// An `@mention` in a message or in the message box (`chatMentions`).
    Mention,
    /// A role's header in the member list (`memberList`).
    MemberListHeader,
    /// A user in a voice channel's list (`voiceUsers`).
    VoiceUser,
    /// A user in a reaction's list (`reactorsList`).
    Reactor,
    /// A voter in a poll's results (`pollResults`).
    PollResult,
    /// The text of a message (`colorChatMessages`, with `messageSaturation`).
    Message,
}

impl Surface {
    pub const ALL: [Surface; 6] = [
        Surface::Mention,
        Surface::MemberListHeader,
        Surface::VoiceUser,
        Surface::Reactor,
        Surface::PollResult,
        Surface::Message,
    ];
}

/// What Vencord's settings switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub chat_mentions: bool,
    pub member_list: bool,
    pub voice_users: bool,
    pub reactors_list: bool,
    pub poll_results: bool,
    pub color_chat_messages: bool,
    /// 0 to 100: how much of the role colour a message's text takes.
    pub message_saturation: u8,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            chat_mentions: true,
            member_list: true,
            voice_users: true,
            reactors_list: true,
            poll_results: true,
            color_chat_messages: false,
            message_saturation: 30,
        }
    }
}

impl Options {
    /// Whether `surface` is switched on.
    pub fn on(self, surface: Surface) -> bool {
        match surface {
            Surface::Mention => self.chat_mentions,
            Surface::MemberListHeader => self.member_list,
            Surface::VoiceUser => self.voice_users,
            Surface::Reactor => self.reactors_list,
            Surface::PollResult => self.poll_results,
            Surface::Message => self.color_chat_messages,
        }
    }

    /// The options in `host`'s settings: a switch not set to the opposite of its default keeps the
    /// default; the saturation is clamped to 0..=100.
    pub fn read(host: &dyn Host) -> Options {
        let flag = |key: &str, default: bool| {
            host.setting(key)
                .and_then(|v| v.as_bool())
                .unwrap_or(default)
        };
        let d = Options::default();
        Options {
            chat_mentions: flag("chatMentions", d.chat_mentions),
            member_list: flag("memberList", d.member_list),
            voice_users: flag("voiceUsers", d.voice_users),
            reactors_list: flag("reactorsList", d.reactors_list),
            poll_results: flag("pollResults", d.poll_results),
            color_chat_messages: flag("colorChatMessages", d.color_chat_messages),
            message_saturation: host
                .setting("messageSaturation")
                .and_then(|v| match v {
                    Val::Float(f) => Some(f),
                    other => other.as_i64().map(|n| n as f64),
                })
                .map_or(d.message_saturation, |n| n.clamp(0.0, 100.0).round() as u8),
        }
    }
}

/// The colour (`0xRRGGBB`) of `user`'s name at `surface` on server `guild` (`None`: a DM, no
/// colour). `None` too when the surface is off, is not a name ([`Surface::MemberListHeader`],
/// [`Surface::Message`]), or the user has no coloured role.
pub fn user_color(
    names: &Names,
    options: Options,
    surface: Surface,
    guild: Option<u64>,
    user: u64,
) -> Option<u32> {
    let a_name = matches!(
        surface,
        Surface::Mention | Surface::VoiceUser | Surface::Reactor | Surface::PollResult
    );
    (a_name && options.on(surface))
        .then(|| role_colors::member_color(names, guild, user))
        .flatten()
}

/// The colour (`0xRRGGBB`) of `user`'s name under a voice channel in the channel list
/// (`voiceUsers`, P.97): the row's builder knows the user, and the server is the one of the voice
/// channel they are in ([`Names::voice_guild`]). `None` with `voiceUsers` off, for a user not in a
/// server's voice channel, or one with no coloured role there.
pub fn voice_user_color(names: &Names, options: Options, user: u64) -> Option<u32> {
    let guild = names.voice_guild(user)?;
    user_color(names, options, Surface::VoiceUser, Some(guild), user)
}

/// The colour of the member list's header of role `role` on server `guild`.
pub fn header_color(names: &Names, options: Options, guild: u64, role: u64) -> Option<u32> {
    options
        .on(Surface::MemberListHeader)
        .then(|| role_colors::role_color(names, guild, role))
        .flatten()
}

/// The colour of the member list's header of role `role`, on whichever server has it: the header
/// builder gets the group's key, not its server.
pub fn header_color_of_role(names: &Names, options: Options, role: u64) -> Option<u32> {
    options
        .on(Surface::MemberListHeader)
        .then(|| names.role_color_anywhere(role))
        .flatten()
}

/// The colour of the text of message `message`: its author's role colour mixed into `base`, the
/// client's own text colour, by the saturation, as Vencord's
/// `color-mix(in oklab, <role> <saturation>%, var(--text-default))`. `None` with the setting off
/// or a saturation of 0, for a message whose author the model does not know, or one that failed
/// to send (`failed`: Vencord leaves it plain so it still looks failed).
pub fn message_color(
    names: &Names,
    options: Options,
    message: u64,
    base: u32,
    failed: bool,
) -> Option<u32> {
    if !options.on(Surface::Message) || options.message_saturation == 0 || failed {
        return None;
    }
    let role = role_colors::message_author_color(names, message)?;
    Some(role_colors::mix(role, base, options.message_saturation))
}

/// What the plugin last read, for the loader's surfaces. `None` before it ran.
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

/// The settings of the built-in plugin, which the loader's surfaces read.
pub fn shared_options() -> Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct RoleColorEverywhere {
    manifest: Manifest,
    names: Arc<Names>,
    shared: Arc<Shared>,
}

impl RoleColorEverywhere {
    pub fn new() -> RoleColorEverywhere {
        RoleColorEverywhere::with(shared_names(), shared_options())
    }

    /// The plugin, feeding `names` and keeping its settings in `shared`.
    pub fn with(names: Arc<Names>, shared: Arc<Shared>) -> RoleColorEverywhere {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "RoleColorEverywhere",
            env!("CARGO_PKG_VERSION"),
            "The top role colour on names the client leaves plain",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec![
            "KingFish".into(),
            "lewisakura".into(),
            "AutumnVN".into(),
            "Kyuuhachi".into(),
            "jamesbt365".into(),
        ];
        m.vencord = Some("RoleColorEverywhere".into());
        RoleColorEverywhere {
            manifest: m,
            names,
            shared,
        }
    }
}

impl Default for RoleColorEverywhere {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for RoleColorEverywhere {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => crate::state::is_one_of(name, crate::names::EVENTS),
            // The authors of a channel's history, for the message colouring.
            EventKind::RestResponse { method, route } => Names::reads_rest(method, route),
            _ => false,
        }
    }

    /// The names come from the gateway: without this the loader never decodes it.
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
    use crate::testutil::j;

    const G: u64 = 100_000_000_000_000_001;
    const ANN: u64 = 200_000_000_000_000_001;
    const BOB: u64 = 200_000_000_000_000_002;

    fn model() -> Names {
        let names = Names::default();
        names.observe(
            "GUILD_CREATE",
            &j(&format!(
                r#"{{"id":"{G}","roles":[{{"id":"301","color":16711680,"position":2}}],
                  "members":[{{"user":{{"id":"{ANN}","username":"ann"}},"roles":["301"]}},
                             {{"user":{{"id":"{BOB}","username":"bob"}},"roles":[]}}]}}"#
            )),
        );
        names.observe(
            "MESSAGE_CREATE",
            &j(&format!(
                r#"{{"id":"900","guild_id":"{G}","author":{{"id":"{ANN}","username":"ann"}}}}"#
            )),
        );
        names
    }

    #[test]
    fn a_voice_user_takes_the_colour_of_their_voice_channels_server() {
        let names = model();
        let o = Options::default();
        // Not in voice yet.
        assert_eq!(voice_user_color(&names, o, ANN), None);
        let join = |user: u64, channel: &str| {
            j(&format!(
                r#"{{"guild_id":"{G}","user_id":"{user}","channel_id":{channel}}}"#
            ))
        };
        names.observe("VOICE_STATE_UPDATE", &join(ANN, r#""50""#));
        names.observe("VOICE_STATE_UPDATE", &join(BOB, r#""50""#));
        assert_eq!(voice_user_color(&names, o, ANN), Some(0xFF0000));
        assert_eq!(voice_user_color(&names, o, BOB), None);
        let off = Options {
            voice_users: false,
            ..o
        };
        assert_eq!(voice_user_color(&names, off, ANN), None);
        // Left voice.
        names.observe("VOICE_STATE_UPDATE", &join(ANN, "null"));
        assert_eq!(voice_user_color(&names, o, ANN), None);
        // A server's own list of voice states.
        names.observe(
            "GUILD_CREATE",
            &j(&format!(
                r#"{{"id":"{G}","roles":[{{"id":"301","color":16711680,"position":1}}],
                  "voice_states":[{{"user_id":"{ANN}","channel_id":"50"}}]}}"#
            )),
        );
        assert_eq!(voice_user_color(&names, o, ANN), Some(0xFF0000));
    }

    #[test]
    fn the_defaults_are_vencords() {
        let o = Options::default();
        for s in Surface::ALL {
            assert_eq!(o.on(s), s != Surface::Message, "{s:?}");
        }
        assert_eq!(o.message_saturation, 30);
    }

    #[test]
    fn a_name_gets_its_role_colour_where_the_surface_is_on() {
        let names = model();
        let o = Options::default();
        for s in [
            Surface::Mention,
            Surface::VoiceUser,
            Surface::Reactor,
            Surface::PollResult,
        ] {
            assert_eq!(
                user_color(&names, o, s, Some(G), ANN),
                Some(0xFF0000),
                "{s:?}"
            );
            // No coloured role, a DM, a stranger.
            assert_eq!(user_color(&names, o, s, Some(G), BOB), None);
            assert_eq!(user_color(&names, o, s, None, ANN), None);
            assert_eq!(user_color(&names, o, s, Some(G), 1), None);
        }
        let off = Options {
            voice_users: false,
            ..o
        };
        assert_eq!(
            user_color(&names, off, Surface::VoiceUser, Some(G), ANN),
            None
        );
        assert_eq!(
            user_color(&names, off, Surface::Mention, Some(G), ANN),
            Some(0xFF0000)
        );
        // A header and a message are not names.
        assert_eq!(
            user_color(&names, o, Surface::MemberListHeader, Some(G), ANN),
            None
        );
        assert_eq!(user_color(&names, o, Surface::Message, Some(G), ANN), None);
    }

    #[test]
    fn a_header_finds_its_role_on_any_server() {
        let names = model();
        assert_eq!(
            header_color_of_role(&names, Options::default(), 301),
            Some(0xFF0000)
        );
        // No colour, never seen.
        assert_eq!(header_color_of_role(&names, Options::default(), 302), None);
        assert_eq!(header_color_of_role(&names, Options::default(), 9), None);
        let off = Options {
            member_list: false,
            ..Options::default()
        };
        assert_eq!(header_color_of_role(&names, off, 301), None);
    }

    #[test]
    fn a_header_has_its_roles_colour() {
        let names = model();
        assert_eq!(
            header_color(&names, Options::default(), G, 301),
            Some(0xFF0000)
        );
        assert_eq!(header_color(&names, Options::default(), G, 302), None);
        let off = Options {
            member_list: false,
            ..Options::default()
        };
        assert_eq!(header_color(&names, off, G, 301), None);
    }

    #[test]
    fn a_message_is_coloured_only_when_asked_and_by_the_saturation() {
        let names = model();
        let on = Options {
            color_chat_messages: true,
            ..Options::default()
        };
        let base = 0xDBDEE1;
        assert_eq!(
            message_color(&names, Options::default(), 900, base, false),
            None
        );
        let c = message_color(&names, on, 900, base, false).unwrap();
        assert_eq!(c, role_colors::mix(0xFF0000, base, 30));
        assert_ne!(c, base);
        let full = Options {
            message_saturation: 100,
            ..on
        };
        assert_eq!(
            message_color(&names, full, 900, base, false),
            Some(0xFF0000)
        );
        let none = Options {
            message_saturation: 0,
            ..on
        };
        assert_eq!(message_color(&names, none, 900, base, false), None);
        // A failed send stays plain, an unknown message too.
        assert_eq!(message_color(&names, on, 900, base, true), None);
        assert_eq!(message_color(&names, on, 901, base, false), None);
    }

    #[test]
    fn the_settings_are_read_with_vencords_defaults_and_the_slider_clamped() {
        use crate::testutil::Rec;
        let mut host = Rec::default();
        assert_eq!(Options::read(&host), Options::default());
        host.settings
            .insert("colorChatMessages".into(), phoecord_core::Val::Bool(true));
        host.settings
            .insert("memberList".into(), phoecord_core::Val::Bool(false));
        host.settings
            .insert("messageSaturation".into(), phoecord_core::Val::Int(250));
        let o = Options::read(&host);
        assert!(o.color_chat_messages && !o.member_list);
        assert_eq!(o.message_saturation, 100);
    }
}
