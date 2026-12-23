//! What PhoeCord adds to a user's profile (task 2.3.14): the part that does not depend on GPUI.
//!
//! [`sections`] turns what is known about one user ([`Facts`]) into the sections and rows the
//! enabled plugins put on the profile, as plain data. The sections are those of the v1.0 plugins
//! that show something there: ShowConnections, UserVoiceShow, PlatformIndicators,
//! MutualGroupDMs, ReviewDB (reading only), ViewIcons, ShowHiddenThings' moderator view and BetterActivities' activities (what
//! they show follows Vencord's plugins of the same names, GPL-3.0-or-later, by Vendicated and
//! contributors).
//! PermissionsViewer's permissions are here too (task 2.4.9).
//!
//! # The hook, and what is still missing
//!
//! [`ProfileHook`] runs on the view-render wrap of task 2.3.10 (`View::Profile`, signature
//! `profile_render`): after the client's render it asks a [`ProfileClient`] for the viewed user's
//! [`Facts`] and hands it the [`sections`] to append. On Phoenix the client is
//! [`crate::hooks::profile::PhoenixProfile`], which writes them as text ([`lines`]). Still
//! missing:
//!
//! 1. **Style and clicks:** no colour, size or layout setter and no click handler is read, so the
//!    lines are unstyled and nothing can be clicked.
//! 2. **Some facts:** [`Seen`] keeps the linked accounts of the client's own profile answers and
//!    the server a profile was asked for; platforms, pictures, permissions and reviews (2.4.23)
//!    come from the plugins' shared models ([`Models`]). Where the user is in voice is
//!    UserVoiceShow's (P.82); the group DMs are MutualGroupDMs' (P.2).
//! 3. **The popout and the full-profile modal:** whether they are the same view with the same
//!    layout is not checked; the popout has no located render function of its own.

use crate::found::View;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::labels;
use phoecord_core::Val;
use phoecord_plugins::better_activities::{Activities, Activity, shared_activities};
use phoecord_plugins::mutual_group_dms::{Groups, shared_groups};
use phoecord_plugins::permissions_viewer::{Permissions, shared_permissions};
use phoecord_plugins::platform_indicators::{Presences, shared_presences};
use phoecord_plugins::review_db::{Reviews, shared_reviews};
use phoecord_plugins::show_connections::{
    Model as ConnectionModel, profile_url, service, shared_options,
};
use phoecord_plugins::show_hidden_things::{Hidden, ModView, shared_hidden};
use phoecord_plugins::user_voice_show::{Voice as VoiceModel, shared_voice};
use phoecord_plugins::view_icons::{Icons, shared_icons};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

pub use phoecord_plugins::platform_indicators::{Platform, Status};
pub use phoecord_plugins::view_icons::Kind;

/// One linked account, from `connected_accounts` of the profile answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    /// Discord's service id (`github`, `steam`, ...).
    pub kind: String,
    /// The account's id at the service (some services' pages are by id).
    pub id: String,
    pub name: String,
    pub verified: bool,
}

/// A badge GlobalBadges put into the profile answer: its name and its picture's address (the
/// client cannot draw another host's picture, so the name is what shows).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub name: String,
    pub link: String,
}

/// The start of the ids GlobalBadges gives its badges.
const BADGE_ID_PREFIX: &str = "phoecord_global_";

/// A group DM you share with the user (MutualGroupDMs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub channel_id: u64,
    pub title: String,
    pub members: usize,
    /// The group's icon URL, if it has one.
    pub icon: Option<String>,
}

/// One review (ReviewDB). `author` and `text` are other people's words, shown as they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub author: String,
    pub text: String,
}

/// Where the user is in voice (UserVoiceShow).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voice {
    pub channel_id: u64,
    pub label: String,
}

/// One permission the user has in the server (PermissionsViewer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub bit: u8,
    /// The role that gives it.
    pub role: String,
}

/// Everything known about the user whose profile is open. A part nothing filled in stays empty,
/// and its section is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The server the profile was opened in; `None` outside one.
    pub guild: Option<u64>,
    pub connections: Vec<Connection>,
    /// Other client mods' badges (GlobalBadges).
    pub badges: Vec<Badge>,
    /// ShowConnections' `iconSize` and `iconSpacing`; the defaults until [`Models::fill`] reads
    /// them for a user with linked accounts.
    pub connection_options: ConnectionOptions,
    /// Full-size picture links (ViewIcons).
    pub pictures: Vec<(Kind, String)>,
    /// The user owns that server (PermissionsViewer).
    pub owner: bool,
    pub permissions: Vec<Permission>,
    pub voice: Option<Voice>,
    /// Where the user is online (PlatformIndicators).
    pub platforms: Vec<(Platform, Status)>,
    pub mutual_groups: Vec<Group>,
    /// `None`: not fetched. An empty list: fetched, and there are none.
    pub reviews: Option<Vec<Review>>,
    /// The member's moderator view in `guild` (ShowHiddenThings); `None` outside a server.
    pub mod_view: Option<ModView>,
    /// Every activity but the custom status (BetterActivities' `userPopout`, P.70).
    pub activities: Vec<Activity>,
    /// The profile's Nitro theme, `[primary, accent]` as `0xRRGGBB` (the member's own in a server
    /// before the account's): what the sections' colours have to read on.
    pub theme: Option<[u32; 2]>,
}

pub use phoecord_plugins::show_connections::Options as ConnectionOptions;

/// What a click on a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenUrl(String),
    /// Copy this text (an account with no page to open: its name).
    CopyText(String),
    OpenChannel(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    /// The second, dimmer line or tag.
    pub detail: Option<String>,
    pub action: Option<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// The id of the plugin that adds it, as in `config.toml`.
    pub plugin: &'static str,
    pub title: String,
    pub rows: Vec<Row>,
}

/// The plugins with a section on the profile, as their ids in `config.toml`.
pub const PLUGINS: &[&str] = &[
    "show_connections",
    "user_voice_show",
    "platform_indicators",
    "mutual_group_dms",
    "review_db",
    "view_icons",
    "global_badges",
    "better_activities",
];

/// A string of PhoeCord's bundle with its `{ $name }` values.
pub type Ui<'a> = &'a dyn Fn(&str, &[(&str, &str)]) -> String;

/// The keys of these strings, so a test can check both languages have them.
pub const KEYS: &[&str] = &[
    "phoenix-profile-connections",
    "phoenix-profile-verified",
    "phoenix-profile-voice",
    "phoenix-profile-voice-in",
    "phoenix-profile-voice-call",
    "phoenix-profile-platforms",
    "phoenix-profile-platform-desktop",
    "phoenix-profile-platform-mobile",
    "phoenix-profile-platform-web",
    "phoenix-profile-status-online",
    "phoenix-profile-status-idle",
    "phoenix-profile-status-dnd",
    "phoenix-profile-groups",
    "phoenix-profile-group-members",
    "phoenix-profile-reviews",
    "phoenix-profile-reviews-none",
    "phoenix-profile-pictures",
    "phoenix-profile-view-avatar",
    "phoenix-profile-view-banner",
    "phoenix-profile-permissions",
    "phoenix-profile-owner",
    "phoenix-profile-granted-by",
    "phoenix-profile-mod-view",
    "phoenix-profile-mod-timeout",
    "phoenix-profile-mod-joined",
    "phoenix-profile-activities",
    "phoenix-activity-0",
    "phoenix-activity-1",
    "phoenix-activity-2",
    "phoenix-activity-3",
    "phoenix-activity-5",
    "phoenix-profile-mod-rejoined",
    "phoenix-profile-mod-onboarded",
    "phoenix-profile-mod-bypasses",
    "phoenix-profile-mod-quarantined",
    "phoenix-profile-mod-unusual-dms",
    "phoenix-profile-badges",
];

impl Facts {
    /// What the answer to `GET /users/{id}/profile` itself says: linked accounts.
    pub fn from_profile(body: &Val) -> Facts {
        let connections = body
            .get("connected_accounts")
            .map(Val::as_list)
            .unwrap_or_default()
            .iter()
            .filter_map(|account| {
                Some(Connection {
                    kind: account.str_at(&["type"])?.to_string(),
                    id: account.str_at(&["id"]).unwrap_or_default().to_string(),
                    name: account.str_at(&["name"])?.to_string(),
                    verified: account.get("verified").and_then(Val::as_bool) == Some(true),
                })
            })
            .collect();
        let badges = body
            .get("badges")
            .map(Val::as_list)
            .unwrap_or_default()
            .iter()
            .filter(|b| {
                b.str_at(&["id"])
                    .is_some_and(|id| id.starts_with(BADGE_ID_PREFIX))
            })
            .filter_map(|b| {
                Some(Badge {
                    name: b.str_at(&["description"])?.to_string(),
                    link: b.str_at(&["link"]).unwrap_or_default().to_string(),
                })
            })
            .collect();
        let theme = ["guild_member_profile", "user_profile"]
            .iter()
            .find_map(|key| {
                let colors = body.at(&[key, "theme_colors"])?.as_list();
                super::contrast::theme_of(colors)
            });
        Facts {
            connections,
            badges,
            theme,
            ..Facts::default()
        }
    }
}

/// The plugins' models the profile reads: what each learnt from what the client received.
#[derive(Clone, Default)]
pub struct Models {
    pub presences: Arc<Presences>,
    pub icons: Arc<Icons>,
    pub permissions: Arc<Permissions>,
    pub reviews: Arc<Reviews>,
    pub connections: Arc<ConnectionModel>,
    /// Who is in voice (UserVoiceShow, P.82).
    pub voice: VoiceModel,
    /// Your group DMs (MutualGroupDMs, P.2).
    pub groups: Arc<Groups>,
    /// Timeouts and moderator view fields (ShowHiddenThings, P.3).
    pub hidden: Arc<Hidden>,
    /// Each member's activities (BetterActivities, P.70).
    pub activities: Arc<Activities>,
}

impl Models {
    /// The models the built-in plugins of this process fill.
    pub fn shared() -> Models {
        Models {
            presences: shared_presences(),
            icons: shared_icons(),
            permissions: shared_permissions(),
            reviews: shared_reviews(),
            connections: shared_options(),
            voice: shared_voice(),
            groups: shared_groups(),
            hidden: shared_hidden(),
            activities: shared_activities(),
        }
    }

    /// Adds to `facts` what the models know about `user`, in the server `facts.guild`.
    pub fn fill(&self, facts: &mut Facts, user: u64) {
        facts.voice = self.voice.channel_of(user).map(|channel_id| Voice {
            channel_id,
            // Empty for a call, which has no server channel to name.
            label: if self.voice.in_call(user) {
                String::new()
            } else {
                self.voice.label(channel_id)
            },
        });
        facts.mutual_groups = self
            .groups
            .mutual(user)
            .into_iter()
            .map(|g| Group {
                channel_id: g.channel_id,
                title: g.title,
                members: g.members,
                icon: g.icon,
            })
            .collect();
        facts.mod_view = facts
            .guild
            .and_then(|guild| self.hidden.mod_view(guild, user));
        facts.activities = self.activities.profile(user);
        if !facts.connections.is_empty() {
            facts.connection_options = self.connections.options();
        }
        facts.platforms = self
            .presences
            .indicators(user)
            .into_iter()
            .map(|i| (i.platform, i.status))
            .collect();
        facts.pictures = self
            .icons
            .user(user, facts.guild)
            .into_iter()
            .map(|e| (e.kind, e.picture.original))
            .collect();
        facts.reviews = self.reviews.user(user).map(|list| {
            list.into_iter()
                .map(|r| Review {
                    author: r.author,
                    text: r.text,
                })
                .collect()
        });
        let permissions = facts
            .guild
            .and_then(|guild| self.permissions.user(guild, user));
        if let Some(found) = permissions {
            facts.owner = found.owner;
            facts.permissions = found
                .granted
                .iter()
                .filter_map(|g| {
                    Some(Permission {
                        bit: g.bit,
                        role: found.holders.get(g.by)?.name.clone()?,
                    })
                })
                .collect();
        }
    }
}

/// The most users [`Seen`] keeps; the one seen longest ago goes first.
pub const SEEN_USERS: usize = 256;

/// The facts of the client's own profile answers, by user.
#[derive(Default)]
pub struct Seen {
    facts: HashMap<u64, Facts>,
    order: VecDeque<u64>,
}

impl Seen {
    /// Keeps the facts of a successful `GET /users/{id}/profile` answer; every other answer is
    /// ignored without being parsed.
    pub fn observe(&mut self, method: &str, url: &str, status: u16, body: &[u8]) {
        if method != "GET" || !(200..300).contains(&status) {
            return;
        }
        let Some(user) = profile_user(url) else {
            return;
        };
        let guild = url.split_once('?').and_then(|(_, query)| {
            phoecord_core::route::query_pairs(query)
                .into_iter()
                .find(|(key, _)| key == "guild_id")?
                .1
                .parse()
                .ok()
        });
        let Ok(body) = serde_json::from_slice(body) else {
            return;
        };
        let body = Val::from_json(body);
        if body.id_at(&["user", "id"]) != Some(user) {
            return;
        }
        let facts = Facts {
            guild,
            ..Facts::from_profile(&body)
        };
        if self.facts.insert(user, facts).is_none() {
            self.order.push_back(user);
        }
        if self.order.len() > SEEN_USERS
            && let Some(oldest) = self.order.pop_front()
        {
            self.facts.remove(&oldest);
        }
    }

    pub fn facts(&self, user: u64) -> Option<Facts> {
        self.facts.get(&user).cloned()
    }
}

/// The user of `https://discord.com/api/v<n>/users/<id>/profile`, with or without a query.
fn profile_user(url: &str) -> Option<u64> {
    let path = url.strip_prefix("https://discord.com/api/v")?;
    let path = path.split('?').next()?;
    let (_version, path) = path.split_once("/users/")?;
    path.strip_suffix("/profile")?.parse().ok()
}

/// What the profile hook needs from its surroundings. The rules of [`ViewHook`] apply to every
/// method (UI thread, quick, never blocking).
pub trait ProfileClient: Send + Sync + 'static {
    /// What is known about the user the view shows, `None` when that is not known.
    fn facts(&self, call: &RenderCall) -> Option<Facts>;
    /// A string of PhoeCord's bundle, as [`Ui`].
    fn text(&self, key: &str, args: &[(&str, &str)]) -> String;
    /// Whether the plugin of this id is on.
    fn enabled(&self, plugin: &str) -> bool;
    /// Adds `sections` to the element the client's render wrote into [`RenderCall::out`].
    fn append(&self, call: &RenderCall, sections: &[Section]);
    /// As [`ProfileClient::append`], with the facts they were made from: a client that draws
    /// more than text (2.4.9's kit) uses them. By default the text.
    fn append_facts(&self, call: &RenderCall, _facts: &Facts, sections: &[Section]) {
        self.append(call, sections);
    }
}

/// The profile surface on [`View::Profile`]: after the client's render, appends [`sections`].
pub struct ProfileHook<C>(pub C);

impl<C: ProfileClient> ViewHook for ProfileHook<C> {
    fn after(&self, call: &RenderCall) {
        let client = &self.0;
        let Some(facts) = client.facts(call) else {
            return;
        };
        let added = sections(&facts, &|key, args| client.text(key, args), &|plugin| {
            client.enabled(plugin)
        });
        if !added.is_empty() {
            client.append_facts(call, &facts, &added);
        }
    }
}

/// Puts the profile surface into the view-render wrap.
pub fn register(hooks: &mut ViewHooks, client: impl ProfileClient) {
    hooks.add(View::Profile, ProfileHook(client));
}

/// The sections for `facts`, in the order they are shown, for the plugins `enabled` names.
pub fn sections(facts: &Facts, ui: Ui<'_>, enabled: &dyn Fn(&str) -> bool) -> Vec<Section> {
    let reviews = facts.reviews.as_ref().map(|r| review_rows(r, ui));
    [
        // First: right under the profile's own content, where Vencord puts the icons.
        (
            "show_connections",
            "phoenix-profile-connections",
            connection_rows(&facts.connections, ui),
        ),
        (
            "global_badges",
            "phoenix-profile-badges",
            badge_rows(&facts.badges),
        ),
        (
            "user_voice_show",
            "phoenix-profile-voice",
            voice_rows(facts.voice.as_ref(), ui),
        ),
        (
            "platform_indicators",
            "phoenix-profile-platforms",
            platform_rows(&facts.platforms, ui),
        ),
        (
            "review_db",
            "phoenix-profile-reviews",
            reviews.unwrap_or_default(),
        ),
        (
            "view_icons",
            "phoenix-profile-pictures",
            picture_rows(&facts.pictures, ui),
        ),
    ]
    .into_iter()
    // PermissionsViewer and ShowHiddenThings have no section of their own on a profile: the
    // roles button (P.1) is beside the client's own roles, and the profile's content is the
    // client's alone.
    .filter(|(plugin, _, rows)| !rows.is_empty() && enabled(plugin))
    .map(|(plugin, title, rows)| Section {
        plugin,
        // MutualGroupDMs' heading is Vencord's tab label, "N Mutual Groups".
        title: if plugin == "mutual_group_dms" {
            ui(title, &[("count", &rows.len().to_string())])
        } else {
            ui(title, &[])
        },
        rows,
    })
    .collect()
}

/// `sections` as lines of plain text, in order: each section's title, then a line for each row,
/// its detail after a `·`. Text elements cannot be clicked yet, so a row that is only a button
/// for a link ([`Action::OpenUrl`]) is left out, and with it a section of nothing else.
pub fn lines(sections: &[Section]) -> Vec<String> {
    let mut out = Vec::new();
    for section in sections {
        let mut rows = section
            .rows
            .iter()
            .filter(|row| {
                !matches!(row.action, Some(Action::OpenUrl(_)))
                    || matches!(section.plugin, "show_connections" | "global_badges")
            })
            .map(|row| match &row.detail {
                Some(detail) => format!("{} · {detail}", row.text),
                None => row.text.clone(),
            })
            .peekable();
        if rows.peek().is_some() {
            out.push(section.title.clone());
            out.extend(rows);
        }
    }
    out
}

fn plain_row(text: String, detail: Option<String>) -> Row {
    Row {
        text,
        detail,
        action: None,
    }
}

fn badge_rows(badges: &[Badge]) -> Vec<Row> {
    badges
        .iter()
        .map(|b| Row {
            text: b.name.clone(),
            detail: None,
            action: (!b.link.is_empty()).then(|| Action::OpenUrl(b.link.clone())),
        })
        .collect()
}

fn connection_rows(connections: &[Connection], ui: Ui<'_>) -> Vec<Row> {
    connections
        .iter()
        .map(|c| {
            let service = service(&c.kind).map_or(c.kind.as_str(), |s| s.name);
            let detail = if c.verified {
                format!("{service} · {}", ui("phoenix-profile-verified", &[]))
            } else {
                service.to_string()
            };
            // Vencord: a link to the account's page, or a click that copies its name.
            let action = match profile_url(&c.kind, &c.id, &c.name) {
                Some(url) => Action::OpenUrl(url),
                None => Action::CopyText(c.name.clone()),
            };
            Row {
                text: c.name.clone(),
                detail: Some(detail),
                action: Some(action),
            }
        })
        .collect()
}

fn voice_rows(voice: Option<&Voice>, ui: Ui<'_>) -> Vec<Row> {
    voice
        .into_iter()
        .map(|v| Row {
            text: format!(
                "{} {}",
                phoecord_plugins::user_voice_show::icon(None).0,
                if v.label.is_empty() {
                    ui("phoenix-profile-voice-call", &[])
                } else {
                    ui("phoenix-profile-voice-in", &[("channel", &v.label)])
                }
            ),
            detail: None,
            action: Some(Action::OpenChannel(v.channel_id)),
        })
        .collect()
}

fn platform_rows(platforms: &[(Platform, Status)], ui: Ui<'_>) -> Vec<Row> {
    platforms
        .iter()
        .map(|&(platform, status)| {
            plain_row(
                ui(labels::platform(platform), &[]),
                Some(ui(labels::status(status), &[])),
            )
        })
        .collect()
}

fn review_rows(reviews: &[Review], ui: Ui<'_>) -> Vec<Row> {
    if reviews.is_empty() {
        return vec![plain_row(ui("phoenix-profile-reviews-none", &[]), None)];
    }
    reviews
        .iter()
        .map(|r| plain_row(r.text.clone(), Some(r.author.clone())))
        .collect()
}

fn picture_rows(pictures: &[(Kind, String)], ui: Ui<'_>) -> Vec<Row> {
    pictures
        .iter()
        .map(|(kind, url)| Row {
            text: ui(labels::picture(*kind), &[]),
            detail: None,
            action: Some(Action::OpenUrl(url.clone())),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_i18n::{Args, Localizer};
    use phoecord_plugins::show_hidden_things::MemberFlag;
    use std::sync::{Arc, Mutex};

    fn val(json: &str) -> Val {
        Val::from_json(serde_json::from_str(json).unwrap())
    }

    /// The key and its values, so tests see which string was asked for.
    fn keys(key: &str, args: &[(&str, &str)]) -> String {
        args.iter()
            .fold(key.to_string(), |s, (k, v)| format!("{s} {k}={v}"))
    }

    fn everything() -> Facts {
        Facts {
            badges: Vec::new(),
            theme: None,
            guild: Some(3),
            owner: false,
            permissions: vec![Permission {
                bit: 10,
                role: "Mod".into(),
            }],
            connections: vec![Connection {
                kind: "github".into(),
                id: "9".into(),
                name: "octocat".into(),
                verified: true,
            }],
            connection_options: ConnectionOptions::default(),
            pictures: vec![(
                Kind::Avatar,
                "https://cdn.discordapp.com/avatars/1/ab.png?size=4096".into(),
            )],
            voice: Some(Voice {
                channel_id: 5,
                label: "Guild / #talk".into(),
            }),
            platforms: vec![(Platform::Mobile, Status::DoNotDisturb)],
            mutual_groups: vec![Group {
                channel_id: 9,
                title: "Raid night".into(),
                members: 3,
                icon: Some("https://cdn.discordapp.com/channel-icons/9/abc.png?size=64".into()),
            }],
            reviews: Some(vec![Review {
                author: "ann".into(),
                text: "nice".into(),
            }]),
            mod_view: Some(ModView {
                timeout_until: Some("2999-02-02T10:00:00+00:00".into()),
                joined_at: Some("2024-05-06T07:08:09.000000+00:00".into()),
                flags: vec![MemberFlag::DidRejoin],
                unusual_dm_until: None,
            }),
            activities: vec![Activity {
                kind: 0,
                name: "Game".into(),
                details: Some("Ranked".into()),
                state: Some("In a match".into()),
                ..Activity::default()
            }],
        }
    }

    fn row(text: &str, detail: Option<&str>, action: Option<Action>) -> Row {
        Row {
            text: text.into(),
            detail: detail.map(Into::into),
            action,
        }
    }

    #[test]
    fn the_profile_answer_gives_connections() {
        let facts = Facts::from_profile(&val(
            r#"{"user":{"id":"42","avatar":"a_0f9","banner":"beef"},
            "connected_accounts":[
                {"type":"github","id":"9","name":"octocat","verified":true},
                {"type":"steam","name":"gabe"},
                {"type":"x"},
                {"name":"no type"},
                7]}"#,
        ));
        assert_eq!(
            facts.connections,
            [
                Connection {
                    kind: "github".into(),
                    id: "9".into(),
                    name: "octocat".into(),
                    verified: true,
                },
                Connection {
                    kind: "steam".into(),
                    id: String::new(),
                    name: "gabe".into(),
                    verified: false,
                },
            ]
        );
        assert!(facts.pictures.is_empty(), "the ViewIcons model has those");
        assert_eq!(facts.voice, None);
        assert_eq!(facts.reviews, None);
    }

    fn answer(user: u64, name: &str) -> Vec<u8> {
        format!(
            r#"{{"user":{{"id":"{user}"}},"connected_accounts":[{{"type":"steam","name":"{name}"}}]}}"#
        )
        .into_bytes()
    }

    fn profile_url(user: u64) -> String {
        format!("https://discord.com/api/v9/users/{user}/profile?with_mutual_guilds=true")
    }

    #[test]
    fn the_clients_profile_answers_are_kept_by_user() {
        let mut seen = Seen::default();
        seen.observe("GET", &profile_url(7), 200, &answer(7, "old"));
        seen.observe("GET", &profile_url(7), 200, &answer(7, "new"));
        assert_eq!(seen.facts(7).unwrap().connections[0].name, "new");
        assert_eq!(seen.facts(8), None);
    }

    #[test]
    fn other_answers_are_ignored() {
        let mut seen = Seen::default();
        for (method, url, status, body) in [
            ("PATCH", profile_url(7), 200, answer(7, "x")),
            ("GET", profile_url(7), 403, answer(7, "x")),
            (
                "GET",
                "https://discord.com/api/v9/users/7".into(),
                200,
                answer(7, "x"),
            ),
            (
                "GET",
                "https://example.com/api/v9/users/7/profile".into(),
                200,
                answer(7, "x"),
            ),
            (
                "GET",
                "https://discord.com/api/v9/users/@me/profile".into(),
                200,
                answer(7, "x"),
            ),
            // The answer must be about the user asked for.
            ("GET", profile_url(7), 200, answer(8, "x")),
            ("GET", profile_url(7), 200, b"not json".to_vec()),
        ] {
            seen.observe(method, &url, status, &body);
            assert_eq!(seen.facts(7), None, "{method} {url} {status}");
            assert_eq!(seen.facts(8), None);
        }
    }

    #[test]
    fn only_so_many_users_are_kept() {
        let mut seen = Seen::default();
        let last = SEEN_USERS as u64 + 10;
        for user in 1..=last {
            seen.observe("GET", &profile_url(user), 200, &answer(user, "n"));
        }
        assert_eq!(seen.facts.len(), SEEN_USERS);
        assert_eq!(seen.facts(10), None);
        assert!(seen.facts(11).is_some() && seen.facts(last).is_some());
    }

    #[test]
    fn the_server_a_profile_was_asked_for_is_kept() {
        let mut seen = Seen::default();
        let url = format!("{}&guild_id=33", profile_url(7));
        seen.observe("GET", &url, 200, &answer(7, "n"));
        assert_eq!(seen.facts(7).unwrap().guild, Some(33));
        seen.observe("GET", &profile_url(7), 200, &answer(7, "n"));
        assert_eq!(seen.facts(7).unwrap().guild, None);
    }

    #[test]
    fn the_voice_model_fills_a_channel_or_a_call() {
        let models = Models::default();
        let see = |name: &str, d: &str| {
            let d = Val::from_json(serde_json::from_str(d).unwrap());
            models.voice.observe(name, &d);
        };
        see(
            "GUILD_CREATE",
            r#"{"id":"3","name":"Guild","channels":[{"id":"5","name":"talk","type":2}],
               "voice_states":[{"user_id":"7","channel_id":"5"}]}"#,
        );
        see("VOICE_STATE_UPDATE", r#"{"user_id":"8","channel_id":"40"}"#);
        let voice = |user| {
            let mut facts = Facts::default();
            models.fill(&mut facts, user);
            facts.voice
        };
        let expect = |channel_id, label: &str| {
            Some(Voice {
                channel_id,
                label: label.into(),
            })
        };
        assert_eq!(voice(7), expect(5, "Guild / #talk"));
        assert_eq!(voice(8), expect(40, ""));
        assert_eq!(voice(9), None);
        let rows = voice_rows(voice(8).as_ref(), &|key, _| key.to_string());
        assert_eq!(rows[0].text, "🔊 phoenix-profile-voice-call");
    }

    #[test]
    fn the_review_model_fills_the_reviews() {
        use phoecord_plugins::review_db::ProfileReview;
        let models = Models::default();
        let mut facts = Facts::default();
        models.fill(&mut facts, 5);
        assert_eq!(facts.reviews, None, "not fetched");
        models.reviews.set(
            5,
            vec![ProfileReview {
                author: "ann".into(),
                text: "nice".into(),
            }],
        );
        models.reviews.set(6, Vec::new());
        models.fill(&mut facts, 5);
        assert_eq!(
            facts.reviews,
            Some(vec![Review {
                author: "ann".into(),
                text: "nice".into()
            }])
        );
        models.fill(&mut facts, 6);
        assert_eq!(facts.reviews, Some(Vec::new()));
    }

    #[test]
    fn the_hidden_model_fills_the_mod_view_in_a_server_only() {
        use phoecord_plugin_runtime::Chain;
        use phoecord_plugins::show_hidden_things::ShowHiddenThings;
        let models = Models::default();
        let chain = Chain::new(vec![Box::new(ShowHiddenThings::with_model(
            models.hidden.clone(),
        ))]);
        let mut host = phoecord_plugin_runtime::NullHost::default();
        // A whole gateway frame: the plugin reads its `d`.
        let mut d = val(r#"{"d":{"guild_id":"3","user":{"id":"7"},"flags":4,
                "joined_at":"2024-05-06T07:08:09.000000+00:00"}}"#);
        chain.dispatch(&mut host, "GUILD_MEMBER_ADD", &mut d, &mut Vec::new());
        let mut facts = Facts::default();
        models.fill(&mut facts, 7);
        assert_eq!(facts.mod_view, None, "outside a server");
        facts.guild = Some(3);
        models.fill(&mut facts, 7);
        let view = facts.mod_view.clone().unwrap();
        assert_eq!(view.flags, [MemberFlag::BypassesVerification]);
        // The model is kept for the member list's marks; no profile section draws it.
        let all = sections(&facts, &keys, &|_| true);
        assert!(
            all.iter().all(|s| s.plugin != "show_hidden_things"),
            "{all:?}"
        );
    }

    #[test]
    fn the_group_model_fills_the_mutual_groups_but_draws_no_section() {
        use phoecord_plugin_runtime::Chain;
        use phoecord_plugins::mutual_group_dms::MutualGroupDms;
        let models = Models::default();
        let chain = Chain::new(vec![Box::new(MutualGroupDms::with_model(
            models.groups.clone(),
        ))]);
        let mut host = phoecord_plugin_runtime::NullHost::default();
        // A whole gateway frame: the plugin reads its `d`.
        let mut d = val(r#"{"d":{"private_channels":[
                {"id":"100","type":3,"name":"Raid night","recipient_ids":["5","6"]},
                {"id":"101","type":3,"recipients":[{"id":"5","username":"ann"}]},
                {"id":"102","type":1,"recipient_ids":["5"]}]}}"#);
        chain.dispatch(&mut host, "READY", &mut d, &mut Vec::new());
        let mut facts = Facts::default();
        models.fill(&mut facts, 5);
        assert_eq!(
            facts.mutual_groups,
            [
                Group {
                    channel_id: 100,
                    title: "Raid night".into(),
                    members: 3,
                    icon: None,
                },
                Group {
                    channel_id: 101,
                    title: "ann".into(),
                    members: 2,
                    icon: None,
                },
            ]
        );
        // The popout draws no section for them: Phoenix's own profile has a Mutual Groups tab.
        assert!(sections(&facts, &keys, &|_| true).is_empty());
        models.fill(&mut facts, 9);
        assert!(facts.mutual_groups.is_empty(), "nothing shared");
    }

    #[test]
    fn the_plugins_models_fill_platforms_pictures_and_permissions() {
        use phoecord_plugin_runtime::Chain;
        use phoecord_plugins::{permissions_viewer, platform_indicators, view_icons};
        let models = Models::default();
        let chain = Chain::new(vec![
            Box::new(platform_indicators::PlatformIndicators::with_model(
                models.presences.clone(),
            )),
            Box::new(view_icons::ViewIcons::with_model(models.icons.clone())),
            Box::new(permissions_viewer::PermissionsViewer::with_model(
                models.permissions.clone(),
            )),
        ]);
        let mut host = phoecord_plugin_runtime::NullHost::default();
        for (name, d) in [
            (
                "READY",
                r#"{"user":{"id":"1"},"guilds":[{"id":"3","owner_id":"7","roles":[
                    {"id":"3","name":"@everyone","position":0,"permissions":"1024"}]}]}"#,
            ),
            (
                "GUILD_MEMBERS_CHUNK",
                r#"{"guild_id":"3","members":[{"user":{"id":"7","avatar":"ab"},"roles":[]}]}"#,
            ),
            (
                "PRESENCE_UPDATE",
                r#"{"user":{"id":"7"},"client_status":{"vr":"idle"}}"#,
            ),
        ] {
            let mut d = val(d);
            chain.dispatch(&mut host, name, &mut d, &mut Vec::new());
        }
        let mut facts = Facts::default();
        models.fill(&mut facts, 7);
        assert_eq!(facts.platforms, [(Platform::Vr, Status::Idle)]);
        assert_eq!(
            facts.pictures,
            [(
                Kind::Avatar,
                "https://cdn.discordapp.com/avatars/7/ab.webp?size=4096".into()
            )]
        );
        assert!(!facts.owner && facts.permissions.is_empty(), "no server");
        facts.guild = Some(3);
        models.fill(&mut facts, 7);
        assert!(facts.owner);
        assert_eq!(
            facts.permissions,
            [Permission {
                bit: 10,
                role: "@everyone".into()
            }]
        );
        let mut nobody = Facts::default();
        models.fill(&mut nobody, 8);
        assert_eq!(nobody, Facts::default());
    }

    #[test]
    fn every_plugin_gets_its_own_section_in_a_fixed_order() {
        let out = sections(&everything(), &keys, &|_| true);
        assert_eq!(
            out.iter()
                .map(|s| (s.plugin, s.title.as_str()))
                .collect::<Vec<_>>(),
            [
                ("show_connections", "phoenix-profile-connections"),
                ("user_voice_show", "phoenix-profile-voice"),
                ("platform_indicators", "phoenix-profile-platforms"),
                ("review_db", "phoenix-profile-reviews"),
                ("view_icons", "phoenix-profile-pictures"),
            ]
        );
        let rows: Vec<Vec<Row>> = out.into_iter().map(|s| s.rows).collect();
        assert_eq!(
            rows,
            [
                vec![row(
                    "octocat",
                    Some("GitHub · phoenix-profile-verified"),
                    Some(Action::OpenUrl("https://github.com/octocat".into()))
                )],
                vec![row(
                    "🔊 phoenix-profile-voice-in channel=Guild / #talk",
                    None,
                    Some(Action::OpenChannel(5))
                )],
                vec![row(
                    "phoenix-profile-platform-mobile",
                    Some("phoenix-profile-status-dnd"),
                    None
                )],
                vec![row("nice", Some("ann"), None)],
                vec![row(
                    "phoenix-profile-view-avatar",
                    None,
                    Some(Action::OpenUrl(
                        "https://cdn.discordapp.com/avatars/1/ab.png?size=4096".into()
                    ))
                )],
            ]
        );
    }

    #[test]
    fn the_sections_read_as_a_title_and_a_line_for_each_row() {
        let section = |title: &str, rows: Vec<Row>| Section {
            plugin: "p",
            title: title.into(),
            rows,
        };
        let link = || Some(Action::OpenUrl("https://x".into()));
        let out = lines(&[
            section("Connections", vec![row("octocat", Some("GitHub"), None)]),
            // A button that nothing could click is not written.
            section("Pictures", vec![row("View avatar", None, link())]),
            section(
                "Voice",
                vec![
                    row("🔊 In #talk", None, Some(Action::OpenChannel(5))),
                    row("View", None, link()),
                ],
            ),
        ]);
        assert_eq!(
            out,
            ["Connections", "octocat · GitHub", "Voice", "🔊 In #talk"]
        );
    }

    #[test]
    fn a_plugin_that_is_off_adds_nothing() {
        let only = sections(&everything(), &keys, &|id| id == "review_db");
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].plugin, "review_db");
        assert!(sections(&everything(), &keys, &|_| false).is_empty());
    }

    #[test]
    fn nothing_known_means_no_sections() {
        assert!(sections(&Facts::default(), &keys, &|_| true).is_empty());
    }

    #[test]
    fn permissions_and_the_mod_view_have_no_profile_section() {
        let facts = Facts {
            guild: Some(3),
            owner: true,
            permissions: vec![Permission {
                bit: 10,
                role: "@everyone".into(),
            }],
            ..everything()
        };
        let out = sections(&facts, &keys, &|_| true);
        assert!(
            out.iter()
                .all(|s| !matches!(s.plugin, "permissions_viewer" | "show_hidden_things")),
            "{out:?}"
        );
        let member = Facts {
            guild: Some(3),
            ..Facts::default()
        };
        assert!(sections(&member, &keys, &|_| true).is_empty());
    }

    #[test]
    fn fetched_reviews_with_none_say_so() {
        let facts = Facts {
            reviews: Some(Vec::new()),
            ..Facts::default()
        };
        let out = sections(&facts, &keys, &|_| true);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].rows,
            [row("phoenix-profile-reviews-none", None, None)]
        );
    }

    #[test]
    fn an_unknown_service_keeps_its_id_and_both_pictures_get_buttons() {
        let facts = Facts {
            connections: vec![Connection {
                kind: "newthing".into(),
                id: "1".into(),
                name: "me".into(),
                verified: false,
            }],
            pictures: vec![(Kind::Avatar, "a".into()), (Kind::Banner, "b".into())],
            ..Facts::default()
        };
        let out = sections(&facts, &keys, &|_| true);
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0].rows,
            [row(
                "me",
                Some("newthing"),
                Some(Action::CopyText("me".into()))
            )]
        );
        assert_eq!(out[1].rows.len(), 2);
        assert_eq!(out[1].rows[1].action, Some(Action::OpenUrl("b".into())));
    }

    /// Each append: the output it went to and the plugins of its sections.
    type Appended = Arc<Mutex<Vec<(usize, Vec<&'static str>)>>>;

    /// A stand-in for Phoenix: `facts` is what it knows about the view's user.
    #[derive(Default)]
    struct Client {
        facts: Option<Facts>,
        off: bool,
        appended: Appended,
    }

    impl ProfileClient for Client {
        fn facts(&self, _call: &RenderCall) -> Option<Facts> {
            self.facts.clone()
        }
        fn text(&self, key: &str, args: &[(&str, &str)]) -> String {
            keys(key, args)
        }
        fn enabled(&self, _plugin: &str) -> bool {
            !self.off
        }
        fn append(&self, call: &RenderCall, sections: &[Section]) {
            let plugins = sections.iter().map(|s| s.plugin).collect();
            self.appended.lock().unwrap().push((call.out, plugins));
        }
    }

    const CALL: RenderCall = RenderCall {
        view: View::Profile,
        out: 0x10,
        window: 0x20,
        state: 0x30,
        cx: 0x40,
    };

    #[test]
    fn the_surface_registers_on_the_profile_view_only() {
        let mut hooks = ViewHooks::new();
        register(&mut hooks, Client::default());
        assert_eq!(hooks.views(), [View::Profile]);
    }

    #[test]
    fn the_sections_are_appended_after_the_clients_render() {
        let client = Client {
            facts: Some(Facts {
                reviews: Some(Vec::new()),
                ..Facts::default()
            }),
            ..Client::default()
        };
        let appended = client.appended.clone();
        let hook = ProfileHook(client);
        hook.before(&CALL);
        assert!(appended.lock().unwrap().is_empty(), "nothing before render");
        hook.after(&CALL);
        assert_eq!(*appended.lock().unwrap(), [(0x10, vec!["review_db"])]);
    }

    #[test]
    fn nothing_is_appended_without_a_known_user_or_a_section() {
        for client in [
            Client::default(),
            Client {
                facts: Some(Facts::default()),
                ..Client::default()
            },
            Client {
                facts: Some(everything()),
                off: true,
                ..Client::default()
            },
        ] {
            let appended = client.appended.clone();
            ProfileHook(client).after(&CALL);
            assert!(appended.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn every_string_exists_in_both_languages_and_takes_its_values() {
        for lang in ["en", "ru"] {
            let tr = Localizer::new(lang);
            for key in KEYS {
                assert!(tr.try_t(key).is_some(), "{lang}: {key} missing");
            }
            let ui = |key: &str, args: &[(&str, &str)]| {
                let mut fluent = Args::new();
                for (k, v) in args {
                    fluent.set(k.to_string(), v.to_string());
                }
                tr.t_args(key, &fluent)
            };
            let all = format!("{:?}", sections(&everything(), &ui, &|_| true));
            assert!(all.contains("Guild / #talk"), "{lang}: {all}");
            assert!(!all.contains("phoenix-"), "{lang}: {all}");
            assert!(!all.contains("{$"), "{lang}: {all}");
        }
    }
}
