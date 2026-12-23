//! MutualGroupDMs: the group DMs you share with a user (Vencord: MutualGroupDMs).
//!
//! Ported from Vencord `src/plugins/mutualGroupDMs/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author amia). Vencord filters the client's private channels
//! for group DMs (type 3) whose recipients include the profile's user and lists them in a new
//! profile tab. This is the data part: the plugin keeps its own copy of your group DMs from
//! `READY`, `CHANNEL_CREATE`, `CHANNEL_UPDATE`, `CHANNEL_DELETE`, `CHANNEL_RECIPIENT_ADD` and
//! `CHANNEL_RECIPIENT_REMOVE` (ids, names and recipient ids only), and
//! `/phoecord mutualgdms <user>` answers the question.
//!
//! Switching it on: `[plugins.mutual_group_dms] enabled = true`, or
//! `/phoecord toggle mutual_group_dms`. It only knows group DMs it saw arrive, so switch it on
//! and reload the client (so `READY` passes through PhoeCord) before asking.
//!
//! `<user>` is a user id or a mention (`<@123>`): the Plugin API has no way to search users by
//! name. A group DM with no name of its own is shown by its members' names (from `state::Users`,
//! or `<@id>` for people not seen yet), as Vencord does.
//!
//! The profile section (P.2): the loader's profile reads [`shared_groups`], the model this plugin
//! fills, through [`Groups::mutual`]; its heading is Vencord's "N Mutual Groups" tab label.
//! Each group's icon is its `icon` hash as a `channel-icons` URL (the client's own picture);
//! a group without one gets none. Not ported: click-to-open (no hook opens a channel).
//!
//! Phoenix 0.1.0.2498 keeps its DMs in its own cache and says so in `IDENTIFY`
//! (`client_state.private_channels_version`), so its `READY` carries an empty `private_channels`
//! (seen live, 2026-12-10). When `READY` names no group DM, the plugin asks
//! `GET /users/@me/channels` itself on a timer ([`FETCH_ROUTE`], a few tries while the host has no
//! session yet). The `CHANNEL_*` events keep the list current after that.
//!
//! On a proxy launch the loader's observer has no network and no timers, so the proxy's copy of
//! the plugin does the fetch and writes the list to its store ([`KV_GROUPS`], what
//! [`Groups::saved`] gives); the loader reads it back into [`shared_groups`] with
//! [`Groups::load_saved`], as PinDMs does with its DMs.

use crate::commands::{FnCmd, Subcommand};
use crate::state::{Users, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, TIMER_EVENT, Val, Verdict};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub const PLUGIN_ID: &str = "mutual_group_dms";
/// Every DM channel of the signed-in user, group DMs included.
pub const FETCH_ROUTE: &str = "/users/@me/channels";
/// The store key of the group list the loader reads ([`Groups::saved`]).
pub const KV_GROUPS: &str = "groups";
/// The timer tag of a fetch.
const FETCH_TAG: &str = "mutual_group_dms:fetch";
/// From `READY` to the first fetch: the client's own first REST calls give the host its session.
const FETCH_AFTER_MS: u64 = 3_000;
/// Between tries when a fetch failed (no session yet, a rate limit, a network error).
const RETRY_MS: u64 = 10_000;
/// Fetches tried after one `READY`, the first included.
const FETCH_TRIES: u32 = 5;
/// Channel type of a group DM.
const GROUP_DM: i64 = 3;
/// Bound on tracked group DMs (Discord limits how many a user can be in).
const MAX_GROUPS: usize = 2000;
/// Lines shown by one command.
const SHOW: usize = 25;

const OWN_EVENTS: &[&str] = &[
    "READY",
    "CHANNEL_CREATE",
    "CHANNEL_UPDATE",
    "CHANNEL_DELETE",
    "CHANNEL_RECIPIENT_ADD",
    "CHANNEL_RECIPIENT_REMOVE",
];

fn interesting(name: &str) -> bool {
    is_one_of(name, OWN_EVENTS) || is_one_of(name, Users::EVENTS)
}

struct Group {
    /// Your accounts that are in it (`None`: the account was not known, or a loaded list).
    accounts: BTreeSet<Option<u64>>,
    name: Option<String>,
    /// Everyone but the signed-in user.
    recipients: Vec<u64>,
    /// The icon's hash, if the group has one.
    icon: Option<String>,
}

#[derive(Default)]
struct State {
    users: Users,
    groups: BTreeMap<u64, Group>,
    ready: bool,
    /// Fetches tried since the last `READY`, per account.
    fetch_tries: HashMap<Option<u64>, u32>,
}

/// Recipient ids of a channel object: `recipient_ids` (list of ids) or `recipients` (user objects).
fn recipients_of(ch: &Val) -> Option<Vec<u64>> {
    if let Some(ids) = ch.get("recipient_ids") {
        return Some(ids.as_list().iter().filter_map(Val::snowflake).collect());
    }
    ch.get("recipients").map(|l| {
        l.as_list()
            .iter()
            .filter_map(|u| u.id_at(&["id"]).or_else(|| u.snowflake()))
            .collect()
    })
}

/// The `icon` of a channel object: `Some(None)` when it says there is none, `None` when the object
/// does not mention it (an update keeps the icon it had).
fn icon_of(ch: &Val) -> Option<Option<String>> {
    let icon = ch.get("icon")?;
    Some(icon.as_str().filter(|s| !s.is_empty()).map(str::to_string))
}

/// A group icon's URL, 64 px.
pub fn icon_url(channel_id: u64, hash: &str) -> String {
    format!("https://cdn.discordapp.com/channel-icons/{channel_id}/{hash}.png?size=64")
}

fn group_name(ch: &Val) -> Option<String> {
    group_name_at(ch, "name")
}

fn group_name_at(ch: &Val, key: &str) -> Option<String> {
    ch.str_at(&[key])
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl State {
    fn learn_recipients(&mut self, ch: &Val) {
        for u in ch.get("recipients").map(Val::as_list).unwrap_or(&[]) {
            self.users.learn(u);
        }
    }

    /// Takes `account` out of every group; one none of your accounts is in goes.
    fn leave_all(&mut self, account: Option<u64>) {
        self.groups.retain(|_, g| {
            g.accounts.remove(&account);
            g.accounts.remove(&None);
            !g.accounts.is_empty()
        });
    }

    fn put(&mut self, ch: &Val, account: Option<u64>) {
        if ch.get("type").and_then(Val::as_i64) != Some(GROUP_DM) {
            return;
        }
        let Some(id) = ch.id_at(&["id"]) else { return };
        self.learn_recipients(ch);
        let known = self.groups.contains_key(&id);
        if !known && self.groups.len() >= MAX_GROUPS {
            return;
        }
        let name = group_name(ch);
        let recipients = recipients_of(ch);
        let icon = icon_of(ch);
        match self.groups.get_mut(&id) {
            // An update may carry only some fields: keep what it does not mention.
            Some(g) => {
                g.accounts.insert(account);
                g.name = name;
                if let Some(r) = recipients {
                    g.recipients = r;
                }
                if let Some(icon) = icon {
                    g.icon = icon;
                }
            }
            None => {
                self.groups.insert(
                    id,
                    Group {
                        accounts: BTreeSet::from([account]),
                        name,
                        recipients: recipients.unwrap_or_default(),
                        icon: icon.flatten(),
                    },
                );
            }
        }
    }

    /// `account` is the one the event came for.
    fn observe(&mut self, name: &str, d: &Val, account: Option<u64>) {
        self.users.observe(name, d);
        match name {
            "READY" => {
                self.leave_all(account);
                for ch in d.get("private_channels").map(Val::as_list).unwrap_or(&[]) {
                    self.put(ch, account);
                }
                self.ready = true;
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.put(d, account),
            "CHANNEL_DELETE" => {
                if let Some(id) = d.id_at(&["id"])
                    && let Some(g) = self.groups.get_mut(&id)
                {
                    g.accounts.remove(&account);
                    g.accounts.remove(&None);
                    if g.accounts.is_empty() {
                        self.groups.remove(&id);
                    }
                }
            }
            "CHANNEL_RECIPIENT_ADD" | "CHANNEL_RECIPIENT_REMOVE" => {
                let (Some(ch), Some(user)) = (d.id_at(&["channel_id"]), d.id_at(&["user", "id"]))
                else {
                    return;
                };
                if let Some(u) = d.get("user") {
                    self.users.learn(u);
                }
                if let Some(g) = self.groups.get_mut(&ch) {
                    g.recipients.retain(|r| *r != user);
                    if name == "CHANNEL_RECIPIENT_ADD" {
                        g.recipients.push(user);
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether a `READY`'s `d` names any group DM (Phoenix's names none, see the module notes).
    fn names_groups(d: &Val) -> bool {
        d.get("private_channels")
            .map(Val::as_list)
            .unwrap_or(&[])
            .iter()
            .any(|ch| ch.get("type").and_then(Val::as_i64) == Some(GROUP_DM))
    }

    /// The group DMs of `account`'s `GET /users/@me/channels` answer replace the ones known of it.
    fn replace(&mut self, channels: &[Val], account: Option<u64>) {
        self.leave_all(account);
        for ch in channels {
            self.put(ch, account);
        }
        self.ready = true;
    }

    /// The list for [`KV_GROUPS`]: each group's id, title, icon hash and recipient ids.
    fn saved(&self) -> Val {
        let list: Vec<serde_json::Value> = self
            .groups
            .iter()
            .map(|(id, g)| {
                serde_json::json!({
                    "id": id.to_string(),
                    "title": self.title(g),
                    "icon": g.icon,
                    "recipients": g.recipients.iter().map(u64::to_string).collect::<Vec<_>>(),
                })
            })
            .collect();
        Val::from_json(serde_json::Value::Array(list))
    }

    /// The groups of a [`State::saved`] list; `false` when `v` is not one.
    fn load(&mut self, v: &Val) -> bool {
        let Val::List(list) = v else { return false };
        self.groups.clear();
        for g in list.iter().take(MAX_GROUPS) {
            let Some(id) = g.id_at(&["id"]) else { continue };
            self.groups.insert(
                id,
                Group {
                    accounts: BTreeSet::from([None]),
                    // The title as the proxy made it, member names included.
                    name: group_name_at(g, "title"),
                    recipients: g
                        .get("recipients")
                        .map(Val::as_list)
                        .unwrap_or(&[])
                        .iter()
                        .filter_map(Val::snowflake)
                        .collect(),
                    icon: g
                        .str_at(&["icon"])
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                },
            );
        }
        self.ready = true;
        true
    }

    fn title(&self, g: &Group) -> String {
        match &g.name {
            Some(n) => n.clone(),
            None => g
                .recipients
                .iter()
                .map(|r| self.users.display(*r))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

/// `123`, `<@123>` and `<@!123>`.
fn parse_user(arg: &str) -> Option<u64> {
    let t = arg.trim();
    let t = t
        .strip_prefix("<@")
        .and_then(|s| s.strip_suffix('>'))
        .map(|s| s.trim_start_matches('!'))
        .unwrap_or(t);
    t.parse().ok()
}

/// A group DM shared with a user, as a UI shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MutualGroup {
    pub channel_id: u64,
    /// Its name, or its members' names when it has none (Vencord's fallback).
    pub title: String,
    /// Members, you included.
    pub members: usize,
    /// The group's icon ([`icon_url`]), if it has one.
    pub icon: Option<String>,
}

/// Your group DMs: the model a UI reads.
#[derive(Default)]
pub struct Groups(Mutex<State>);

impl Groups {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The group DMs you share with `user`, oldest first (by channel id).
    pub fn mutual(&self, user: u64) -> Vec<MutualGroup> {
        let st = self.lock();
        st.groups
            .iter()
            .filter(|(_, g)| g.recipients.contains(&user))
            .map(|(id, g)| MutualGroup {
                channel_id: *id,
                title: st.title(g),
                members: g.recipients.len() + 1,
                icon: g.icon.as_deref().map(|hash| icon_url(*id, hash)),
            })
            .collect()
    }

    /// The group list as [`KV_GROUPS`] keeps it.
    pub fn saved(&self) -> Val {
        self.lock().saved()
    }

    /// Takes the groups of a [`KV_GROUPS`] value the proxy wrote. `None` (nothing written yet) and
    /// a value that is not a list keep the groups known; whether they were replaced.
    pub fn load_saved(&self, v: Option<Val>) -> bool {
        match v {
            Some(v) => self.lock().load(&v),
            None => false,
        }
    }
}

/// The model the built-in plugin fills, which a UI hook in the same process reads.
pub fn shared_groups() -> Arc<Groups> {
    static SHARED: OnceLock<Arc<Groups>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct MutualGroupDms {
    manifest: Manifest,
    state: Arc<Groups>,
}

impl MutualGroupDms {
    pub fn new() -> MutualGroupDms {
        MutualGroupDms::with_model(Arc::default())
    }

    /// The plugin, keeping what it learns in `model`.
    pub fn with_model(model: Arc<Groups>) -> MutualGroupDms {
        MutualGroupDms {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "MutualGroupDMs",
                    env!("CARGO_PKG_VERSION"),
                    "Lists the group DMs you share with a user",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("MutualGroupDMs".into());
                m
            },
            state: model,
        }
    }

    /// The `/phoecord mutualgdms` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "mutualgdms",
            "List the group DMs you share with a user",
            move |_, args| {
                let Some(user) = args.get("user").and_then(parse_user) else {
                    return "Give a user id or mention, e.g. `/phoecord mutualgdms 123456789`.".into();
                };
                let mutual = state.mutual(user);
                let st = state.lock();
                let mut out = String::new();
                out.push_str(&format!(
                    "{} Mutual Group{} with {}",
                    if mutual.is_empty() { "No".to_string() } else { mutual.len().to_string() },
                    if mutual.len() == 1 { "" } else { "s" },
                    st.users.display(user)
                ));
                for g in mutual.iter().take(SHOW) {
                    out.push_str(&format!(
                        "\n- {} ({} members, channel {})",
                        g.title, g.members, g.channel_id
                    ));
                }
                if mutual.len() > SHOW {
                    out.push_str(&format!("\n...and {} more", mutual.len() - SHOW));
                }
                if !st.ready {
                    out.push_str("\nNote: no READY seen yet; reload the client so your group DMs are tracked.");
                }
                out
            },
        )
        .option("user", "User id or mention", true)
        .boxed()
    }
}

impl Default for MutualGroupDms {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for MutualGroupDms {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if interesting(name) || *name == TIMER_EVENT)
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::Dispatch { name, payload, .. } = event else {
            return Verdict::Pass;
        };
        if name == TIMER_EVENT {
            let tag = payload
                .str_at(&["d", "tag"])
                .or_else(|| payload.str_at(&["tag"]));
            if tag == Some(FETCH_TAG) {
                self.fetch(host);
            }
            return Verdict::Pass;
        }
        let Some(d) = payload.get("d").filter(|_| interesting(name)) else {
            return Verdict::Pass;
        };
        let mut st = self.state.lock();
        let account = host.self_id();
        // Servers' channels come through the same events and change nothing here.
        let id = d.id_at(&["channel_id"]).or_else(|| d.id_at(&["id"]));
        let group = d.get("type").and_then(Val::as_i64) == Some(GROUP_DM)
            || id.is_some_and(|id| st.groups.contains_key(&id));
        st.observe(name, d, account);
        if name == "READY" {
            st.fetch_tries.remove(&account);
            if State::names_groups(d) {
                let saved = st.saved();
                drop(st);
                host.kv_set(KV_GROUPS, saved);
            } else {
                drop(st);
                // A host without timers (the loader's observer) reads the proxy's list instead.
                let _ = host.schedule_as_event(FETCH_AFTER_MS, FETCH_TAG);
            }
        } else if name.starts_with("CHANNEL_") && group && st.ready {
            let saved = st.saved();
            drop(st);
            host.kv_set(KV_GROUPS, saved);
        }
        Verdict::Pass
    }
}

impl MutualGroupDms {
    /// One try of [`FETCH_ROUTE`]: the group DMs it names replace the known ones and go to the
    /// store; a failure is tried again later, up to [`FETCH_TRIES`] times per `READY`. Logs counts
    /// only, never names or ids.
    fn fetch(&self, host: &mut dyn Host) {
        let account = host.self_id();
        let tries = {
            let mut st = self.state.lock();
            let tries = st.fetch_tries.entry(account).or_default();
            *tries += 1;
            *tries
        };
        let why = match host.rest("GET", FETCH_ROUTE, None) {
            Ok(r) if (200..300).contains(&r.status) => match &r.body {
                Some(Val::List(channels)) => {
                    let (saved, groups) = {
                        let mut st = self.state.lock();
                        st.replace(channels, account);
                        (st.saved(), st.groups.len())
                    };
                    host.kv_set(KV_GROUPS, saved);
                    host.log(&format!(
                        "mutual_group_dms: {groups} group DM(s) from {FETCH_ROUTE}"
                    ));
                    return;
                }
                _ => "the answer is not a list".to_string(),
            },
            Ok(r) => format!("HTTP {}", r.status),
            Err(e) => e,
        };
        if tries < FETCH_TRIES && host.schedule_as_event(RETRY_MS, FETCH_TAG).is_ok() {
            host.log(&format!(
                "mutual_group_dms: {FETCH_ROUTE} failed ({why}), try {tries} of {FETCH_TRIES}"
            ));
        } else {
            host.log(&format!(
                "mutual_group_dms: {FETCH_ROUTE} failed ({why}); group DMs stay as READY and the CHANNEL_ events give them"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::{Rec, j};

    fn feed(p: &MutualGroupDms, name: &str, json: &str) -> Verdict {
        let mut payload = j(json);
        let mut extra = Vec::new();
        p.on_event(
            &mut Rec::default(),
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut extra,
            },
        )
    }

    fn ask(p: &MutualGroupDms, user: &str) -> String {
        p.command().run(
            &mut Rec::default(),
            &Args {
                options: vec![("user".into(), user.into())],
            },
        )
    }

    const READY: &str = r#"{"d":{"private_channels":[
        {"id":"100","type":3,"name":"Raid night","recipient_ids":["5","6"]},
        {"id":"101","type":3,"name":null,"recipients":[{"id":"5","username":"ann"},{"id":"7","username":"bob","global_name":"Bob"}]},
        {"id":"102","type":1,"recipient_ids":["5"]}]}}"#;

    #[test]
    fn finds_mutual_groups_from_ready_and_ignores_plain_dms() {
        let p = MutualGroupDms::new();
        feed(&p, "READY", READY);
        let out = ask(&p, "5");
        assert!(out.starts_with("2 Mutual Groups with ann"), "{out}");
        assert!(out.contains("Raid night (3 members, channel 100)"));
        assert!(out.contains("ann, Bob (3 members, channel 101)"));
        assert!(!out.contains("channel 102"));
        assert!(ask(&p, "<@!7>").starts_with("1 Mutual Group with Bob"));
        assert!(ask(&p, "999").starts_with("No Mutual Groups"));
    }

    #[test]
    fn follows_create_recipient_changes_and_delete() {
        let p = MutualGroupDms::new();
        feed(&p, "READY", READY);
        feed(
            &p,
            "CHANNEL_CREATE",
            r#"{"d":{"id":"200","type":3,"recipients":[{"id":"8","username":"cy"}]}}"#,
        );
        assert!(ask(&p, "8").contains("channel 200"));
        feed(
            &p,
            "CHANNEL_RECIPIENT_ADD",
            r#"{"d":{"channel_id":"100","user":{"id":"8","username":"cy"}}}"#,
        );
        assert!(ask(&p, "8").starts_with("2 Mutual Groups"));
        feed(
            &p,
            "CHANNEL_RECIPIENT_REMOVE",
            r#"{"d":{"channel_id":"100","user":{"id":"5","username":"ann"}}}"#,
        );
        assert!(!ask(&p, "5").contains("channel 100"));
        feed(
            &p,
            "CHANNEL_UPDATE",
            r#"{"d":{"id":"101","type":3,"name":"Renamed"}}"#,
        );
        let out = ask(&p, "7");
        assert!(
            out.contains("Renamed (3 members"),
            "recipients kept on update: {out}"
        );
        feed(&p, "CHANNEL_DELETE", r#"{"d":{"id":"101","type":3}}"#);
        assert!(ask(&p, "7").starts_with("No Mutual Groups"));
    }

    #[test]
    fn bad_input_and_disabled_plugin() {
        let p = MutualGroupDms::new();
        feed(&p, "READY", r#"{"d":{"private_channels":"x"}}"#);
        feed(&p, "CHANNEL_CREATE", r#"{"d":{"type":3}}"#);
        feed(&p, "CHANNEL_RECIPIENT_ADD", r#"{"d":{}}"#);
        feed(&p, "CHANNEL_DELETE", r#"{"nod":1}"#);
        assert!(ask(&p, "not-a-user").starts_with("Give a user id"));
        let mut h = Rec::default();
        h.plugins.insert(PLUGIN_ID.into(), false);
        let out = p.command().run(
            &mut h,
            &Args {
                options: vec![("user".into(), "5".into())],
            },
        );
        assert!(out.contains("is off"));
    }

    #[test]
    fn the_shared_model_lists_a_users_groups_for_the_profile() {
        let model = Arc::new(Groups::default());
        let p = MutualGroupDms::with_model(model.clone());
        feed(&p, "READY", READY);
        assert_eq!(
            model.mutual(5),
            vec![
                MutualGroup {
                    channel_id: 100,
                    title: "Raid night".into(),
                    members: 3,
                    icon: None,
                },
                MutualGroup {
                    channel_id: 101,
                    title: "ann, Bob".into(),
                    members: 3,
                    icon: None,
                },
            ]
        );
        assert_eq!(model.mutual(7).len(), 1);
        assert!(model.mutual(999).is_empty());
        feed(&p, "CHANNEL_DELETE", r#"{"d":{"id":"100","type":3}}"#);
        assert_eq!(model.mutual(6), Vec::new());
    }

    #[test]
    fn a_groups_icon_is_kept_changed_and_removed() {
        let model = Arc::new(Groups::default());
        let p = MutualGroupDms::with_model(model.clone());
        feed(&p, "READY", READY);
        feed(
            &p,
            "CHANNEL_UPDATE",
            r#"{"d":{"id":"100","type":3,"name":"Raid night","icon":"abc"}}"#,
        );
        let icon = |m: &Groups| m.mutual(5)[0].icon.clone();
        assert_eq!(
            icon(&model).as_deref(),
            Some("https://cdn.discordapp.com/channel-icons/100/abc.png?size=64")
        );
        // An update that does not mention the icon keeps it.
        feed(
            &p,
            "CHANNEL_UPDATE",
            r#"{"d":{"id":"100","type":3,"name":"Raid night"}}"#,
        );
        assert!(icon(&model).is_some());
        feed(
            &p,
            "CHANNEL_UPDATE",
            r#"{"d":{"id":"100","type":3,"name":"Raid night","icon":null}}"#,
        );
        assert_eq!(icon(&model), None);
    }

    fn feed_on(h: &mut Rec, p: &MutualGroupDms, name: &str, json: &str) {
        let mut payload = j(json);
        let mut extra = Vec::new();
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut extra,
            },
        );
    }

    fn timer(h: &mut Rec, p: &MutualGroupDms) {
        let json = format!(r#"{{"op":0,"t":"{TIMER_EVENT}","d":{{"tag":"{FETCH_TAG}"}}}}"#);
        feed_on(h, p, TIMER_EVENT, &json);
    }

    /// What Phoenix 0.1.0.2498 sends: no DM channel at all.
    const PHOENIX_READY: &str = r#"{"d":{"private_channels":[]}}"#;

    const CHANNELS: &str = r#"[
        {"id":"300","type":3,"name":null,"icon":"ic","recipients":[{"id":"5","username":"ann"},{"id":"7","username":"bob","global_name":"Bob"}]},
        {"id":"301","type":3,"name":"Squad","icon":null,"recipients":[{"id":"5","username":"ann"}]},
        {"id":"302","type":1,"recipients":[{"id":"5","username":"ann"}]}]"#;

    fn answer(status: u16, body: &str) -> phoecord_core::plugin::HostResponse {
        let mut r = phoecord_core::plugin::HostResponse::new(status);
        r.body = Some(j(body));
        r
    }

    fn route() -> String {
        format!("GET {FETCH_ROUTE}")
    }

    #[test]
    fn a_ready_without_group_dms_fetches_them_over_rest() {
        let model = Arc::new(Groups::default());
        let p = MutualGroupDms::with_model(model.clone());
        let mut h = Rec::default();
        feed_on(&mut h, &p, "READY", PHOENIX_READY);
        assert_eq!(h.scheduled, vec![(FETCH_AFTER_MS, FETCH_TAG.to_string())]);
        assert!(
            h.rest_calls.is_empty(),
            "nothing asked on the gateway's thread"
        );
        assert!(model.mutual(5).is_empty());

        h.rest_answers.insert(route(), answer(200, CHANNELS));
        timer(&mut h, &p);
        assert_eq!(h.rest_calls.len(), 1);
        let five = model.mutual(5);
        assert_eq!(five.len(), 2, "plain DMs are not groups: {five:?}");
        assert_eq!(five[0].title, "ann, Bob");
        assert_eq!(five[0].members, 3);
        assert_eq!(
            five[0].icon.as_deref(),
            Some("https://cdn.discordapp.com/channel-icons/300/ic.png?size=64")
        );
        assert_eq!(five[1].title, "Squad");
        assert_eq!(model.mutual(7).len(), 1);
        assert!(h.kv.contains_key(KV_GROUPS), "the list goes to the store");
        assert!(
            h.logs.iter().any(|l| l.contains("2 group DM(s)")),
            "{:?}",
            h.logs
        );
        assert!(
            !h.logs
                .iter()
                .any(|l| l.contains("Bob") || l.contains("300")),
            "no names or ids in logs"
        );
    }

    /// The second account signs in: the first one's groups stay, each account's list replaces
    /// its own ones only.
    #[test]
    fn each_account_keeps_its_groups() {
        let model = Arc::new(Groups::default());
        let p = MutualGroupDms::with_model(model.clone());
        let mut h = Rec::default();
        for (me, group) in [(1, 100), (2, 200)] {
            h.self_id = Some(me);
            feed_on(&mut h, &p, "READY", PHOENIX_READY);
            let list = format!(r#"[{{"id":"{group}","type":3,"recipient_ids":["5"]}}]"#);
            h.rest_answers.insert(route(), answer(200, &list));
            timer(&mut h, &p);
        }
        let ids = || {
            let groups = model.mutual(5);
            groups.iter().map(|g| g.channel_id).collect::<Vec<_>>()
        };
        assert_eq!(ids(), [100, 200]);
        h.rest_answers.insert(route(), answer(200, "[]"));
        timer(&mut h, &p);
        assert_eq!(ids(), [100], "the second account left its group");
    }

    #[test]
    fn a_failed_fetch_is_tried_again_a_few_times() {
        let p = MutualGroupDms::new();
        let mut h = Rec::default();
        feed_on(&mut h, &p, "READY", PHOENIX_READY);
        h.scheduled.clear();
        // No answer set: the test host says 404.
        for _ in 0..FETCH_TRIES {
            timer(&mut h, &p);
        }
        assert_eq!(h.rest_calls.len(), FETCH_TRIES as usize);
        assert_eq!(
            h.scheduled.len(),
            FETCH_TRIES as usize - 1,
            "the last try schedules no other"
        );
        assert!(h.scheduled.iter().all(|(ms, _)| *ms == RETRY_MS));
        assert!(h.logs.last().unwrap().contains("HTTP 404"));
        assert!(!h.kv.contains_key(KV_GROUPS));

        // A new READY starts the count again, and a later answer is taken.
        feed_on(&mut h, &p, "READY", PHOENIX_READY);
        h.rest_answers.insert(route(), answer(200, CHANNELS));
        timer(&mut h, &p);
        assert!(h.kv.contains_key(KV_GROUPS));
    }

    #[test]
    fn a_ready_that_names_group_dms_is_kept_without_a_fetch() {
        let model = Arc::new(Groups::default());
        let p = MutualGroupDms::with_model(model.clone());
        let mut h = Rec::default();
        feed_on(&mut h, &p, "READY", READY);
        assert!(h.scheduled.is_empty());
        assert!(h.kv.contains_key(KV_GROUPS));
        assert_eq!(model.mutual(5).len(), 2);
    }

    #[test]
    fn channel_events_after_a_fetch_update_the_store() {
        let p = MutualGroupDms::new();
        let mut h = Rec::default();
        feed_on(&mut h, &p, "READY", PHOENIX_READY);
        h.rest_answers.insert(route(), answer(200, CHANNELS));
        timer(&mut h, &p);
        feed_on(
            &mut h,
            &p,
            "CHANNEL_CREATE",
            r#"{"d":{"id":"400","type":3,"name":"New","recipients":[{"id":"8","username":"cy"}]}}"#,
        );
        let into = Arc::new(Groups::default());
        assert!(into.load_saved(h.kv.get(KV_GROUPS).cloned()));
        assert_eq!(into.mutual(8).len(), 1);
    }

    /// A bot that renames server channels all day does not have the store written each time.
    #[test]
    fn a_servers_channel_does_not_write_the_store() {
        let p = MutualGroupDms::new();
        let mut h = Rec::default();
        feed_on(&mut h, &p, "READY", READY);
        assert!(h.kv.remove(KV_GROUPS).is_some());
        let server = r#"{"d":{"id":"900","type":2,"guild_id":"1","name":"Members: 5"}}"#;
        feed_on(&mut h, &p, "CHANNEL_UPDATE", server);
        assert!(!h.kv.contains_key(KV_GROUPS));
        feed_on(&mut h, &p, "CHANNEL_DELETE", r#"{"d":{"id":"100"}}"#);
        assert!(h.kv.contains_key(KV_GROUPS));
    }

    #[test]
    fn the_saved_list_loads_into_another_model() {
        let from = Arc::new(Groups::default());
        let p = MutualGroupDms::with_model(from.clone());
        let mut h = Rec::default();
        feed_on(&mut h, &p, "READY", READY);
        let into = Groups::default();
        assert!(
            !into.load_saved(None),
            "nothing written yet: nothing changes"
        );
        assert!(!into.load_saved(Some(j(r#"{"x":1}"#))));
        assert!(into.load_saved(Some(from.saved())));
        assert_eq!(into.mutual(5), from.mutual(5));
        assert_eq!(into.mutual(7), from.mutual(7));
        // An empty list (no group DMs left) empties the model.
        assert!(into.load_saved(Some(j("[]"))));
        assert!(into.mutual(5).is_empty());
    }

    #[test]
    fn group_count_is_bounded() {
        let mut st = State::default();
        for i in 0..(MAX_GROUPS as u64 + 50) {
            let group = format!(r#"{{"id":"{}","type":3,"recipient_ids":["1"]}}"#, i + 1);
            st.put(&j(&group), None);
        }
        assert_eq!(st.groups.len(), MAX_GROUPS);
    }
}
