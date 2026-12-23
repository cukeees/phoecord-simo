//! ServerListIndicators: online friend and server counts under Home in the server list (Vencord:
//! ServerListIndicators; ported plugin, 2.4.27).
//!
//! The counts come from the gateway: friends from `READY`'s `relationships` (type 1, kept by
//! `RELATIONSHIP_ADD` and `RELATIONSHIP_REMOVE`), who of them is online from `merged_presences`
//! and `PRESENCE_UPDATE`, servers from the guild tracker. The text sits in a button under Home
//! (`MenuKind::ServerList`, entry [`BUTTON`]; the loader reads [`shared_text`] for its label), one
//! line per count shown. A click does nothing: the counts follow the traffic.
//!
//! `mode` (Vencord's `mode`): `friends` (default), `servers` or `both`. `[plugins.
//! server_list_indicators]`, off by default.

use crate::state::{Guilds, Shared, dispatch_data};
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

const PLUGIN_ID: &str = "server_list_indicators";
/// The button's entry id.
pub const BUTTON: &str = "counts";

const EVENTS: &[&str] = &[
    "READY",
    "READY_SUPPLEMENTAL",
    "PRESENCES_REPLACE",
    "PRESENCE_UPDATE",
    "RELATIONSHIP_ADD",
    "RELATIONSHIP_REMOVE",
];

/// The button's text, which the loader reads for its label: empty until the first count.
pub fn shared_text() -> Arc<Mutex<String>> {
    static SHARED: OnceLock<Arc<Mutex<String>>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Friends,
    Servers,
    Both,
}

impl Mode {
    fn of(host: &dyn Host) -> Mode {
        match host.setting("mode").as_ref().and_then(Val::as_str) {
            Some("servers") => Mode::Servers,
            Some("both") => Mode::Both,
            _ => Mode::Friends,
        }
    }
}

#[derive(Default)]
struct State {
    guilds: Guilds,
    /// By account: the client may hold several, each with its own friends.
    accounts: HashMap<Option<u64>, Friends>,
}

/// One account's friends.
#[derive(Default)]
struct Friends {
    friends: HashSet<u64>,
    /// Other relationships (blocked, pending): never counted, whatever presences say.
    others: HashSet<u64>,
    online: HashSet<u64>,
}

impl Friends {
    fn presence(&mut self, user: Option<u64>, status: &str) {
        let Some(user) = user else { return };
        if status == "offline" || status == "invisible" {
            self.online.remove(&user);
        } else {
            self.online.insert(user);
        }
    }

    /// The friends and who is online in one list of presences (`merged_presences.friends`, a
    /// `PRESENCES_REPLACE`): everyone in `merged_presences.friends` is a friend, whatever the
    /// relationships say.
    fn presences(&mut self, list: Option<&Val>, friends: bool) {
        for p in list.map(Val::as_list).unwrap_or(&[]) {
            let status = p.str_at(&["status"]).unwrap_or("online").to_string();
            let user = p.id_at(&["user_id"]).or_else(|| p.id_at(&["user", "id"]));
            if friends && let Some(id) = user.filter(|id| !self.others.contains(id)) {
                self.friends.insert(id);
            }
            self.presence(user, &status);
        }
    }

    fn relationship(&mut self, r: &Val) {
        let Some(id) = r
            .id_at(&["id"])
            .or_else(|| r.id_at(&["user_id"]))
            .or_else(|| r.id_at(&["user", "id"]))
        else {
            return;
        };
        if r.get("type").and_then(Val::as_i64) == Some(1) {
            self.others.remove(&id);
            self.friends.insert(id);
        } else {
            self.friends.remove(&id);
            self.others.insert(id);
        }
    }

    fn observe(&mut self, name: &str, d: &Val) {
        match name {
            "READY" | "READY_SUPPLEMENTAL" => {
                // Only a READY starts over: the supplemental one adds to it, whichever of the
                // two carries the presences.
                if name == "READY" {
                    self.friends.clear();
                    self.others.clear();
                    self.online.clear();
                }
                for r in d.get("relationships").map(Val::as_list).unwrap_or(&[]) {
                    self.relationship(r);
                }
                self.presences(d.at(&["merged_presences", "friends"]), true);
            }
            "PRESENCES_REPLACE" => {
                self.online.clear();
                self.presences(Some(d), false);
            }
            "RELATIONSHIP_ADD" => self.relationship(d),
            "RELATIONSHIP_REMOVE" => {
                if let Some(id) = d.id_at(&["id"]).or_else(|| d.id_at(&["user_id"])) {
                    self.friends.remove(&id);
                    self.others.remove(&id);
                    self.online.remove(&id);
                }
            }
            // Guild presences carry the user too; only friends count. A friend's presence has
            // no `guild_id`, or a null one.
            "PRESENCE_UPDATE" if d.get("guild_id").is_none_or(|g| g.snowflake().is_none()) => {
                let status = d.str_at(&["status"]).unwrap_or("offline").to_string();
                self.presence(d.id_at(&["user", "id"]), &status);
            }
            _ => {}
        }
    }
}

impl State {
    fn observe(&mut self, name: &str, d: &Val, me: Option<u64>) {
        self.guilds.observe(name, d);
        self.accounts.entry(me).or_default().observe(name, d);
    }

    /// Everyone online who is a friend of any of your accounts.
    fn online_friends(&self) -> usize {
        self.accounts
            .values()
            .flat_map(|a| a.online.intersection(&a.friends))
            .collect::<HashSet<_>>()
            .len()
    }

    fn text(&self, mode: Mode) -> String {
        let mut lines = Vec::new();
        if matches!(mode, Mode::Friends | Mode::Both) {
            lines.push(format!("{} online", self.online_friends()));
        }
        if matches!(mode, Mode::Servers | Mode::Both) {
            let n = self.guilds.guilds().len();
            lines.push(format!("{n} server{}", if n == 1 { "" } else { "s" }));
        }
        lines.join("\n")
    }
}

pub struct ServerListIndicators {
    manifest: Manifest,
    state: Shared<State>,
    text: Arc<Mutex<String>>,
}

impl ServerListIndicators {
    pub fn new() -> ServerListIndicators {
        ServerListIndicators::with_text(shared_text())
    }

    /// A plugin writing its button's text into `text` ([`shared_text`] for the built-in one).
    pub fn with_text(text: Arc<Mutex<String>>) -> ServerListIndicators {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ServerListIndicators",
            env!("CARGO_PKG_VERSION"),
            "Online friend and server counts under Home in the server list",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("ServerListIndicators".into());
        m.menu = vec![MenuEntry::new(BUTTON, "server-list-counts").in_menu(MenuKind::ServerList)];
        ServerListIndicators {
            manifest: m,
            state: Shared::default(),
            text,
        }
    }
}

impl Default for ServerListIndicators {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ServerListIndicators {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                crate::state::is_one_of(name, EVENTS)
                    || crate::state::is_one_of(name, Guilds::EVENTS)
            }
            EventKind::Ui { name } => *name == "server_list_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } => {
                let mut st = self.state.lock();
                st.observe(name, dispatch_data(payload), host.self_id());
                *self.text.lock().unwrap_or_else(|e| e.into_inner()) = st.text(Mode::of(host));
            }
            // A click does nothing: the counts follow the traffic.
            Event::Ui(UiEvent::ServerListAction { .. }) => {}
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn dispatch(p: &ServerListIndicators, h: &mut Rec, name: &'static str, frame: &str) {
        let mut payload = j(frame);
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

    fn ready(p: &ServerListIndicators, h: &mut Rec) {
        dispatch(
            p,
            h,
            "READY",
            r#"{"op":0,"t":"READY","d":{
                "guilds":[{"id":"10","name":"a"},{"id":"11","name":"b"}],
                "relationships":[{"id":"1","type":1},{"id":"2","type":1},{"id":"3","type":2}],
                "merged_presences":{"friends":[
                    {"user_id":"1","status":"online"},{"user_id":"2","status":"offline"},
                    {"user_id":"3","status":"online"}]}}}"#,
        );
    }

    #[test]
    fn counts_online_friends_not_other_relationships() {
        let text = Arc::new(Mutex::new(String::new()));
        let p = ServerListIndicators::with_text(text.clone());
        let mut h = Rec::default();
        ready(&p, &mut h);
        assert_eq!(*text.lock().unwrap(), "1 online");
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"d":{"user":{"id":"2"},"status":"idle"}}"#,
        );
        assert_eq!(*text.lock().unwrap(), "2 online");
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"d":{"user":{"id":"1"},"status":"offline"}}"#,
        );
        assert_eq!(*text.lock().unwrap(), "1 online");
        // A guild presence is not a friend's.
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"d":{"guild_id":"10","user":{"id":"1"},"status":"online"}}"#,
        );
        assert_eq!(*text.lock().unwrap(), "1 online");
        dispatch(
            &p,
            &mut h,
            "RELATIONSHIP_REMOVE",
            r#"{"d":{"id":"2","type":1}}"#,
        );
        assert_eq!(*text.lock().unwrap(), "0 online");
    }

    #[test]
    fn a_friends_presence_with_a_null_guild_id_counts() {
        let text = Arc::new(Mutex::new(String::new()));
        let p = ServerListIndicators::with_text(text.clone());
        let mut h = Rec::default();
        ready(&p, &mut h);
        // The client's wire form: the key is there, null (JSON) or `nil` (ETF).
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"d":{"guild_id":null,"user":{"id":"2"},"status":"online"}}"#,
        );
        assert_eq!(*text.lock().unwrap(), "2 online");
        let mut payload = j(r#"{"d":{"user":{"id":"1"},"status":"offline"}}"#);
        payload
            .get_mut("d")
            .unwrap()
            .set("guild_id", Val::Atom("nil".into()));
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "PRESENCE_UPDATE",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(*text.lock().unwrap(), "1 online");
    }

    #[test]
    fn presences_that_come_in_the_supplemental_ready_or_without_relationships_count() {
        let text = Arc::new(Mutex::new(String::new()));
        let p = ServerListIndicators::with_text(text.clone());
        let mut h = Rec::default();
        // READY without the presences, then READY_SUPPLEMENTAL with them: the second adds, it
        // does not start over.
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"d":{"relationships":[{"id":"1","type":1}]}}"#,
        );
        assert_eq!(*text.lock().unwrap(), "0 online");
        dispatch(
            &p,
            &mut h,
            "READY_SUPPLEMENTAL",
            r#"{"d":{"merged_presences":{"friends":[
                {"user_id":"1","status":"dnd"},{"user_id":"9","status":"online"}]}}}"#,
        );
        // 9 is in the friends' list of presences: a friend whatever the relationships say.
        assert_eq!(*text.lock().unwrap(), "2 online");
        dispatch(
            &p,
            &mut h,
            "PRESENCES_REPLACE",
            r#"{"d":[{"user":{"id":"9"},"status":"online"}]}"#,
        );
        assert_eq!(*text.lock().unwrap(), "1 online");
        // A new READY forgets both.
        dispatch(&p, &mut h, "READY", r#"{"d":{}}"#);
        assert_eq!(*text.lock().unwrap(), "0 online");
    }

    #[test]
    fn the_mode_picks_the_lines() {
        let text = Arc::new(Mutex::new(String::new()));
        let p = ServerListIndicators::with_text(text.clone());
        let mut h = Rec::default();
        h.settings.insert("mode".into(), Val::Str("both".into()));
        ready(&p, &mut h);
        assert_eq!(*text.lock().unwrap(), "1 online\n2 servers");
        h.settings.insert("mode".into(), Val::Str("servers".into()));
        ready(&p, &mut h);
        assert_eq!(*text.lock().unwrap(), "2 servers");
    }

    #[test]
    fn it_declares_a_server_list_button_and_ignores_its_click() {
        let p = ServerListIndicators::new();
        assert_eq!(p.manifest().menu.len(), 1);
        assert_eq!(p.manifest().menu[0].menu, MenuKind::ServerList);
        assert!(p.wants(&EventKind::Ui {
            name: "server_list_action"
        }));
        let mut h = Rec::default();
        let v = p.on_event(
            &mut h,
            Event::Ui(UiEvent::ServerListAction { entry: BUTTON }),
        );
        assert_eq!(v, Verdict::Pass);
    }

    #[test]
    fn friends_of_every_account_count_once() {
        let mut st = State::default();
        let ready = |friends: &[u64]| {
            let list: Vec<_> = friends
                .iter()
                .map(|id| format!(r#"{{"user_id":"{id}","status":"online"}}"#))
                .collect();
            j(&format!(
                r#"{{"merged_presences":{{"friends":[{}]}}}}"#,
                list.join(",")
            ))
        };
        st.observe("READY", &ready(&[10, 11]), Some(1));
        st.observe("READY", &ready(&[11, 12]), Some(2));
        assert_eq!(st.online_friends(), 3);
        st.observe("READY", &ready(&[]), Some(1));
        assert_eq!(st.online_friends(), 2);
    }
}
