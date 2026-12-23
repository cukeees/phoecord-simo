//! QuickSwitcherFilter: people who are no friends of yours go last in the quick switcher (Ctrl+K),
//! or are left out (P.108; no Vencord plugin does this).
//!
//! Discord ranks everyone you share a server with next to your servers and channels, so a bot
//! named like a server stands above the server itself. With this plugin servers, channels,
//! friends and everyone you have a direct message with keep their places and the others follow
//! them ([`OTHERS`] = `lower`, the default) or are not listed (`hide`). A search that asks for
//! people (`@name`) is left as Discord makes it.
//!
//! The list is made in native code: the loader changes it as the client's search returns it
//! (`phoecord_loader::hooks::quick_switcher`, Windows x64). A row says whether its person has a
//! direct message; whether they are a friend it does not, so the plugin keeps the friends of your
//! accounts from the gateway ([`Friends`], ids only): `READY`'s `relationships` of type 1, then
//! `RELATIONSHIP_ADD` and `RELATIONSHIP_REMOVE`. While no `READY` was seen the list stays as it
//! is.
//!
//! `[plugins.quick_switcher_filter]`, off by default; switching it on needs a client restart.

use crate::state::{dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

pub const PLUGIN_ID: &str = "quick_switcher_filter";

/// The setting's key: what happens to other people.
pub const OTHERS: &str = "others";

const EVENTS: &[&str] = &[
    "READY",
    "RELATIONSHIP_ADD",
    "RELATIONSHIP_UPDATE",
    "RELATIONSHIP_REMOVE",
];

/// The relationship type of a friend.
const FRIEND: i64 = 1;

/// The most friends one [`Told`] carries, so a line to the loader stays small.
const TOLD_USERS: usize = 1_000;

/// What happens to people who are neither friends nor in your direct messages (`others`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Others {
    /// They follow everything else.
    #[default]
    Lower,
    /// They are not listed.
    Hide,
}

impl Others {
    /// The setting's value; anything unknown is the default.
    #[must_use]
    pub fn parse(value: Option<&str>) -> Others {
        match value {
            Some("hide") => Others::Hide,
            _ => Others::Lower,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Others::Lower => "lower",
            Others::Hide => "hide",
        }
    }
}

/// Some of an account's friends, as the proxy tells them to a loader whose observer went in after
/// the `READY`s ([`Friends::told`], [`Friends::learn`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Told {
    Friends { account: u64, users: Vec<u64> },
}

#[derive(Debug, Default)]
struct Known {
    /// By account: the client may hold several, each with its own friends.
    accounts: HashMap<u64, HashSet<u64>>,
    /// The accounts whose `READY` was seen here: what the proxy tells adds nothing to them.
    ready: HashSet<u64>,
}

/// The friends of your accounts, which the plugin fills and the loader's hook asks.
#[derive(Debug, Default)]
pub struct Friends(RwLock<Known>);

/// The one model of the process.
pub fn shared_friends() -> Arc<Friends> {
    static SHARED: OnceLock<Arc<Friends>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// The user a relationship is with.
fn user_of(r: &Val) -> Option<u64> {
    r.id_at(&["id"])
        .or_else(|| r.id_at(&["user_id"]))
        .or_else(|| r.id_at(&["user", "id"]))
}

fn is_friendship(r: &Val) -> bool {
    r.get("type").and_then(Val::as_i64) == Some(FRIEND)
}

impl Friends {
    /// Takes a dispatch of `account`'s connection.
    pub fn observe(&self, name: &str, d: &Val, account: Option<u64>) {
        if name == "READY" {
            let Some(account) = d.id_at(&["user", "id"]).or(account) else {
                return;
            };
            let list = d.get("relationships").map(Val::as_list).unwrap_or_default();
            let friends = list.iter().filter(|r| is_friendship(r));
            let friends = friends.filter_map(user_of).collect();
            let mut known = self.0.write().unwrap_or_else(PoisonError::into_inner);
            known.accounts.insert(account, friends);
            known.ready.insert(account);
            return;
        }
        let (Some(user), Some(account)) = (user_of(d), account) else {
            return;
        };
        let mut known = self.0.write().unwrap_or_else(PoisonError::into_inner);
        // Before the account's `READY` one friend is not the list: it stays unknown.
        let Some(friends) = known.accounts.get_mut(&account) else {
            return;
        };
        match name {
            "RELATIONSHIP_ADD" if is_friendship(d) => {
                friends.insert(user);
            }
            "RELATIONSHIP_UPDATE" if d.get("type").is_none() => {}
            "RELATIONSHIP_UPDATE" if is_friendship(d) => {
                friends.insert(user);
            }
            _ => {
                friends.remove(&user);
            }
        }
    }

    /// Whether any account's friends are known yet.
    #[must_use]
    pub fn known(&self) -> bool {
        let known = self.0.read().unwrap_or_else(PoisonError::into_inner);
        !known.accounts.is_empty()
    }

    /// Whether `user` is a friend of one of your accounts.
    #[must_use]
    pub fn is_friend(&self, user: u64) -> bool {
        let known = self.0.read().unwrap_or_else(PoisonError::into_inner);
        known
            .accounts
            .values()
            .any(|friends| friends.contains(&user))
    }

    /// Everything known, in pieces of a bounded size.
    #[must_use]
    pub fn told(&self) -> Vec<Told> {
        let known = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let mut out = Vec::new();
        for (&account, friends) in &known.accounts {
            let friends = friends.iter().copied().collect::<Vec<_>>();
            // An account without friends is known too.
            if friends.is_empty() {
                out.push(Told::Friends {
                    account,
                    users: Vec::new(),
                });
            }
            out.extend(friends.chunks(TOLD_USERS).map(|users| Told::Friends {
                account,
                users: users.to_vec(),
            }));
        }
        out
    }

    /// Takes what the proxy told of the accounts whose `READY` was not seen here.
    pub fn learn(&self, told: &[Told]) {
        let mut known = self.0.write().unwrap_or_else(PoisonError::into_inner);
        for Told::Friends { account, users } in told {
            if !known.ready.contains(account) {
                known.accounts.entry(*account).or_default().extend(users);
            }
        }
    }
}

pub struct QuickSwitcherFilter {
    manifest: Manifest,
    friends: Arc<Friends>,
}

impl QuickSwitcherFilter {
    /// The built-in one, filling [`shared_friends`].
    pub fn builtin() -> QuickSwitcherFilter {
        QuickSwitcherFilter::with_friends(shared_friends())
    }

    pub fn with_friends(friends: Arc<Friends>) -> QuickSwitcherFilter {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "QuickSwitcherFilter",
            env!("CARGO_PKG_VERSION"),
            "Servers, channels and friends stand above other people in the quick switcher",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        QuickSwitcherFilter {
            manifest: m,
            friends,
        }
    }
}

impl Plugin for QuickSwitcherFilter {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if is_one_of(name, EVENTS))
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event {
            self.friends
                .observe(name, dispatch_data(payload), host.self_id());
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const READY: &str = r#"{"user":{"id":"7"},"relationships":[
        {"id":"1","type":1},{"id":"2","type":2},{"user_id":"3","type":1},{"id":"4","type":3}]}"#;

    fn known() -> Friends {
        let friends = Friends::default();
        friends.observe("READY", &j(READY), None);
        friends
    }

    #[test]
    fn the_setting_reads_its_values() {
        for others in [Others::Lower, Others::Hide] {
            assert_eq!(Others::parse(Some(others.as_str())), others);
        }
        assert_eq!(Others::parse(None), Others::Lower);
        assert_eq!(Others::parse(Some("away")), Others::Lower);
    }

    #[test]
    fn friends_come_from_ready() {
        assert!(!Friends::default().known());
        let friends = known();
        assert!(friends.known());
        assert!(friends.is_friend(1) && friends.is_friend(3));
        assert!(!friends.is_friend(2), "blocked");
        assert!(!friends.is_friend(4), "a request");
    }

    #[test]
    fn a_new_friend_and_a_lost_one_follow_the_traffic() {
        let friends = known();
        friends.observe("RELATIONSHIP_ADD", &j(r#"{"id":"4","type":1}"#), Some(7));
        friends.observe("RELATIONSHIP_REMOVE", &j(r#"{"id":"1","type":1}"#), Some(7));
        friends.observe(
            "RELATIONSHIP_UPDATE",
            &j(r#"{"id":"3","nickname":"x"}"#),
            Some(7),
        );
        assert!(friends.is_friend(4) && friends.is_friend(3));
        assert!(!friends.is_friend(1));
        // Blocking a friend sends their relationship again with another type.
        friends.observe("RELATIONSHIP_ADD", &j(r#"{"id":"3","type":2}"#), Some(7));
        assert!(!friends.is_friend(3));
    }

    #[test]
    fn every_account_has_its_own_friends() {
        let friends = known();
        friends.observe(
            "READY",
            &j(r#"{"user":{"id":"8"},"relationships":[{"id":"1","type":1}]}"#),
            None,
        );
        friends.observe("RELATIONSHIP_REMOVE", &j(r#"{"id":"1","type":1}"#), Some(7));
        assert!(friends.is_friend(1), "still the other account's");
        friends.observe("RELATIONSHIP_REMOVE", &j(r#"{"id":"1","type":1}"#), Some(8));
        assert!(!friends.is_friend(1));
    }

    #[test]
    fn a_change_before_ready_is_no_list() {
        let friends = Friends::default();
        friends.observe("RELATIONSHIP_ADD", &j(r#"{"id":"4","type":1}"#), Some(7));
        assert!(!friends.known());
    }

    #[test]
    fn what_the_proxy_tells_fills_only_what_was_missed() {
        let many = (0..2_500).map(|n| format!(r#"{{"id":"{}","type":1}}"#, 100 + n));
        let ready = format!(
            r#"{{"user":{{"id":"9"}},"relationships":[{}]}}"#,
            many.collect::<Vec<_>>().join(",")
        );
        let proxy = known();
        proxy.observe("READY", &j(&ready), None);
        proxy.observe("READY", &j(r#"{"user":{"id":"10"}}"#), None);
        let told = proxy.told();
        assert_eq!(told.len(), 5, "1 + 3 + 1 pieces");
        let wire = serde_json::to_string(&told).unwrap();

        let late = Friends::default();
        late.observe("READY", &j(r#"{"user":{"id":"7"}}"#), None);
        late.learn(&serde_json::from_str::<Vec<Told>>(&wire).unwrap());
        assert!(late.is_friend(100) && late.is_friend(2_599));
        assert!(!late.is_friend(1), "this account's own READY had none");

        let none = Friends::default();
        none.learn(&[Told::Friends {
            account: 10,
            users: Vec::new(),
        }]);
        assert!(none.known());
    }

    #[test]
    fn the_plugin_feeds_its_model_and_changes_nothing() {
        let friends = Arc::new(Friends::default());
        let plugin = QuickSwitcherFilter::with_friends(friends.clone());
        assert_eq!(plugin.manifest().id, PLUGIN_ID);
        assert!(plugin.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(!plugin.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        let mut payload = j(&format!(r#"{{"op":0,"t":"READY","d":{READY}}}"#));
        let before = payload.clone();
        let mut extra = Vec::new();
        let verdict = plugin.on_event(
            &mut Rec::default(),
            Event::Dispatch {
                name: "READY",
                payload: &mut payload,
                extra: &mut extra,
            },
        );
        assert!(matches!(verdict, Verdict::Pass));
        assert_eq!(payload, before);
        assert!(extra.is_empty() && friends.is_friend(1));
    }
}
