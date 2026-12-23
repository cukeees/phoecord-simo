//! FakeDeafen: look muted and deafened to others while you still hear (Vencord userplugin: FakeDeafen).
//!
//! Ported from the owner's userplugin `FakeDeafen`
//! (https://github.com/Nanda070/vencord-plugins/tree/main/plugins/FakeDeafen, GPL-3.0-or-later per
//! the monorepo README, the files carry no header), modified for PhoeCord 2026-11-25.
//!
//! What the script does on the wire: while its switch is on, every outbound voice state update
//! (gateway op 4) is copied and gets `self_mute = true` (setting `fakeMute`) and `self_deaf = true`
//! (setting `fakeDeafen`) on top of whatever the client sent. Flipping the switch re-sends the
//! current voice state (guild, channel, real mute, deafen and video state, `flags: 0`) so the
//! change shows at once. Here the same rewrite is done on `Event::Send { op: 4 }`.
//!
//! Switching it on: `[plugins.fake_deafen] enabled = true` loads the plugin; the script's own
//! switch (the account-area button and Ctrl+Shift+Q) is `/phoecord fakedeafen [on|off]` (no
//! argument flips it) and starts off, like the script's `enabled = false`.
//!
//! Settings (`[plugins.fake_deafen]`, the script's names and defaults): `fakeMute` (`true`),
//! `fakeDeafen` (`true`), and the loader's `showButton` (`true`, the chat bar button).
//!
//! The refresh the script sends the moment the switch flips is sent by the command at once
//! (`emit_send` from a REST event goes out immediately). It carries your real state; the op 4
//! handler below sees it like any other send and puts the fake on top while the switch is on.
//!
//! The switch is also a button in the chat bar next to the client's own: its headphones, struck
//! with a red line while on, labelled by what a click does as its tooltip (`showButton = false`
//! hides it, at once from the settings page). Vencord has it on the account panel, whose layout
//! cannot be read on 0.1.0.2498.
//!
//! In a call it shows in the channel list too (task P.98, asked by bolty_): your own row under the
//! voice channel has the client's own muted and deafened marks while the fake is on
//! ([`own_voice`], read by the loader's `hooks::voice_mark`), and that row's right-click menu has
//! the switch ([`MENU_OWN`]). Both are for the account that is in the call, which is the one whose
//! voice state update joined it: with two accounts signed in, the other's row is left alone.
//!
//! Not ported: the keybind and `enableKeybind`.

use crate::commands::{Args, FnCmd, Subcommand};
use crate::state::{Shared, dispatch_data};
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

pub const PLUGIN_ID: &str = "fake_deafen";
/// The chat bar button's entry id.
pub const BUTTON: &str = "toggle";
/// The entry of your own voice row's menu; the loader offers it in no other user menu.
pub const MENU_OWN: &str = "toggle_own";
/// Gateway op 4: voice state update.
const VOICE_STATE_UPDATE: i64 = 4;

/// The last voice state the client itself sent (before any rewrite).
struct Real {
    guild_id: Val,
    channel_id: Val,
    self_mute: bool,
    self_deaf: bool,
    self_video: bool,
}

/// The switch, for the chat bar's button to read (the proxy tells a loader behind it).
pub fn shared_on() -> Arc<AtomicBool> {
    static SHARED: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// Your account in the call, and what of its last voice state sent to Discord was faked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnVoice {
    pub user: u64,
    /// `self_mute` was forced on.
    pub mute: bool,
    /// `self_deaf` was forced on.
    pub deaf: bool,
}

static OWN_VOICE: Mutex<Option<OwnVoice>> = Mutex::new(None);

/// Your account in the call with its fake flags; `None` while in no call, or when the call was
/// joined before the plugin was on and nothing about it was sent since.
pub fn own_voice() -> Option<OwnVoice> {
    *OWN_VOICE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Replaces [`own_voice`] (the loader, with what the proxy tells it); whether that changed it.
pub fn set_own_voice(now: Option<OwnVoice>) -> bool {
    let mut own = OWN_VOICE.lock().unwrap_or_else(PoisonError::into_inner);
    std::mem::replace(&mut *own, now) != now
}

#[derive(Default)]
struct State {
    /// The script's `enabled`.
    enabled: bool,
    last: Option<Real>,
    /// The voice session of the call in `last`, once Discord named it: another device of yours
    /// has one of its own.
    session: Option<String>,
    /// What [`own_voice`] says.
    own: Option<OwnVoice>,
    /// The next voice state is the refresh [`switch`] queued: it is about the call as it is, and
    /// is not sent for a known account, so the account in `own` stays.
    refreshing: bool,
}

pub struct FakeDeafen {
    manifest: Manifest,
    state: Shared<State>,
}

impl FakeDeafen {
    pub fn new() -> FakeDeafen {
        FakeDeafen {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "FakeDeafen",
                    env!("CARGO_PKG_VERSION"),
                    "Fake deafen yourself",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("FakeDeafen".into());
                m.menu = vec![
                    MenuEntry::new(BUTTON, "menu-on").in_menu(MenuKind::ChatBar),
                    MenuEntry::new(MENU_OWN, "menu-on")
                        .with_icon("HeadphonesSlash")
                        .in_menu(MenuKind::User),
                ];
                m
            },
            state: Shared::default(),
        }
    }

    /// The `/phoecord fakedeafen` command, sharing this plugin's switch. Register it with
    /// `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "fakedeafen",
            "Look deafened to others while you still hear",
            move |host, args: &Args| {
                let enabled = state.lock().enabled;
                let want = match args
                    .get("state")
                    .map(|s| s.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    None | Some("") => !enabled,
                    Some("on" | "true" | "1" | "yes") => true,
                    Some("off" | "false" | "0" | "no") => false,
                    Some(other) => {
                        return host.t("fake_deafen-unknown-state", &[("state", other)]);
                    }
                };
                switch(&state, host, want);
                host.t(
                    if want {
                        "fake_deafen-on"
                    } else {
                        "fake_deafen-off"
                    },
                    &[],
                )
            },
        )
        .option("state", "on or off; leave empty to flip", false)
        .boxed()
    }
}

/// Sets the script's switch and sends the current voice state again, so it shows at once.
fn switch(state: &Shared<State>, host: &mut dyn Host, want: bool) {
    let refresh = {
        let mut st = state.lock();
        st.enabled = want;
        // The script's `refresh_voice_state`; the Send handler adds the fake when on.
        let refresh = st.refresh_payload(&*host);
        st.refreshing = refresh.is_some();
        refresh
    };
    shared_on().store(want, Ordering::Relaxed);
    host.log(if want { "switched on" } else { "switched off" });
    if let Some(d) = refresh {
        host.emit_send(VOICE_STATE_UPDATE, d);
        host.log(if want {
            "voice state updated to fake deafen"
        } else {
            "voice state updated to normal"
        });
    }
}

impl Default for FakeDeafen {
    fn default() -> Self {
        Self::new()
    }
}

fn flag(host: &dyn Host, key: &str) -> bool {
    host.setting(key).and_then(|v| v.as_bool()) != Some(false)
}

fn bool_at(d: &Val, key: &str) -> bool {
    d.get(key).and_then(Val::as_bool) == Some(true)
}

/// The script's `hookedSend`: `self_mute` and `self_deaf` forced on. `true` if something changed.
fn fake(host: &dyn Host, d: &mut Val) -> bool {
    let mut changed = false;
    for (setting, field) in [("fakeMute", "self_mute"), ("fakeDeafen", "self_deaf")] {
        if flag(host, setting) && d.get(field) != Some(&Val::Bool(true)) {
            d.set(field, Val::Bool(true));
            changed = true;
        }
    }
    changed
}

impl State {
    fn remember(&mut self, d: &Val) {
        self.last = Some(Real {
            guild_id: d.get("guild_id").cloned().unwrap_or(Val::Null),
            channel_id: d.get("channel_id").cloned().unwrap_or(Val::Null),
            self_mute: bool_at(d, "self_mute"),
            self_deaf: bool_at(d, "self_deaf"),
            self_video: bool_at(d, "self_video"),
        });
    }

    /// Discord's word on where you are, which the client sends nothing about: someone moved or
    /// disconnected you, or you joined from another device. Without it the switch's refresh would
    /// take you back to the channel you were in.
    fn follow(&mut self, host: &dyn Host, d: &Val) {
        let user = d.id_at(&["user_id"]);
        if user.is_none() || user != self.own.map(|own| own.user).or(host.self_id()) {
            return;
        }
        let Some(last) = self.last.as_mut() else {
            return;
        };
        let (known, now) = (last.channel_id.snowflake(), d.id_at(&["channel_id"]));
        let theirs = d.str_at(&["session_id"]);
        let same_session = self.session.is_some() && self.session.as_deref() == theirs;
        if now.is_some() && now == known {
            self.session = theirs.map(str::to_string);
        } else if now.is_none() {
            if same_session || self.session.is_none() {
                last.channel_id = Val::Null;
            }
        } else if same_session {
            last.channel_id = d.get("channel_id").cloned().unwrap_or(Val::Null);
            last.guild_id = d.get("guild_id").cloned().unwrap_or(Val::Null);
        } else if self.session.is_some() {
            last.channel_id = Val::Null;
        }
    }

    /// Keeps which account the voice state `d` (as the client sent it) puts in a call and tells
    /// the loader, with what of it is `faked` (mute, deafen).
    fn publish(&mut self, host: &dyn Host, d: &Val, faked: (bool, bool)) {
        let refreshing = std::mem::take(&mut self.refreshing);
        let (known, sender) = (self.own.map(|own| own.user), host.self_id());
        let user = if matches!(d.get("channel_id"), None | Some(Val::Null)) {
            // The other account leaving its own call says nothing about this one's.
            known.filter(|_| sender.is_some() && sender != known)
        } else if refreshing && known.is_some() {
            known
        } else {
            sender
        };
        self.own = user.map(|user| OwnVoice {
            user,
            mute: faked.0,
            deaf: faked.1,
        });
        set_own_voice(self.own);
    }

    /// The script's `refresh_voice_state`: nothing when not in a voice channel.
    fn refresh_payload(&self, host: &dyn Host) -> Option<Val> {
        let last = self.last.as_ref()?;
        if matches!(last.channel_id, Val::Null) {
            return None;
        }
        let guild = last
            .channel_id
            .snowflake()
            .and_then(|c| host.channel_guild(c))
            .map(|g| Val::Str(g.to_string()))
            .unwrap_or_else(|| last.guild_id.clone());
        let mut d = Val::map();
        d.set("guild_id", guild);
        d.set("channel_id", last.channel_id.clone());
        d.set("self_mute", Val::Bool(last.self_mute));
        d.set("self_deaf", Val::Bool(last.self_deaf));
        d.set("self_video", Val::Bool(last.self_video));
        d.set("flags", Val::Int(0));
        Some(d)
    }
}

impl Plugin for FakeDeafen {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Send { op } => *op == VOICE_STATE_UPDATE,
            EventKind::Dispatch { name } => *name == "VOICE_STATE_UPDATE",
            EventKind::Ui { name } => matches!(*name, "chat_bar_action" | "user_menu_action"),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn menu_label(&self, entry: &str) -> Option<&'static str> {
        (matches!(entry, BUTTON | MENU_OWN) && self.state.lock().enabled).then_some("menu-off")
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Send {
                op: VOICE_STATE_UPDATE,
                payload,
            } => {
                let Some(d) = payload.get_mut("d") else {
                    return Verdict::Pass;
                };
                if !matches!(d, Val::Map(_)) {
                    return Verdict::Pass;
                }
                let mut st = self.state.lock();
                st.remember(d);
                let faked = |key| st.enabled && flag(&*host, key);
                let faked = (faked("fakeMute"), faked("fakeDeafen"));
                st.publish(&*host, d, faked);
                let changed = st.enabled && fake(&*host, d);
                if changed {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            Event::Dispatch {
                name: "VOICE_STATE_UPDATE",
                payload,
                ..
            } => {
                self.state.lock().follow(&*host, dispatch_data(payload));
                Verdict::Pass
            }
            Event::Ui(
                UiEvent::ChatBarAction { entry: BUTTON }
                | UiEvent::UserMenuAction {
                    entry: MENU_OWN, ..
                },
            ) => {
                let want = !self.state.lock().enabled;
                switch(&self.state, host, want);
                Verdict::Pass
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    fn setup() -> (Chain, Box<dyn Subcommand>) {
        let p = FakeDeafen::new();
        let cmd = p.command();
        (Chain::new(vec![Box::new(p)]), cmd)
    }

    fn args(state: Option<&str>) -> Args {
        Args {
            options: state
                .map(|s| vec![("state".to_string(), s.to_string())])
                .unwrap_or_default(),
        }
    }

    fn op4(chain: &Chain, h: &mut Rec, json: &str) -> (Outcome, Val) {
        let mut f = j(json);
        let out = chain.send(h, 4, &mut f);
        (out, f)
    }

    const REAL: &str = r#"{"op":4,"d":{"guild_id":"9","channel_id":"20","self_mute":false,"self_deaf":false,"self_video":false}}"#;

    #[test]
    fn off_by_default_and_nothing_changes() {
        let (chain, _cmd) = setup();
        let mut h = Rec::default();
        let (out, f) = op4(&chain, &mut h, REAL);
        assert_eq!(out, Outcome::Untouched);
        assert_eq!(f, j(REAL));
    }

    #[test]
    fn switched_on_it_forces_mute_and_deafen_on_the_wire() {
        let (chain, cmd) = setup();
        let mut h = Rec::default();
        assert!(cmd.run(&mut h, &args(Some("on"))).contains("on"));
        let (out, f) = op4(&chain, &mut h, REAL);
        assert_eq!(out, Outcome::Changed);
        assert_eq!(f.at(&["d", "self_mute"]), Some(&Val::Bool(true)));
        assert_eq!(f.at(&["d", "self_deaf"]), Some(&Val::Bool(true)));
        assert_eq!(f.str_at(&["d", "channel_id"]), Some("20"));
        // Leaving voice is rewritten too, like the script (any op 4 with data).
        let (out, f) = op4(
            &chain,
            &mut h,
            r#"{"op":4,"d":{"guild_id":"9","channel_id":null}}"#,
        );
        assert_eq!(out, Outcome::Changed);
        assert_eq!(f.at(&["d", "self_deaf"]), Some(&Val::Bool(true)));
    }

    #[test]
    fn settings_pick_what_is_faked() {
        let (chain, cmd) = setup();
        let mut h = Rec::default()
            .with("fakeMute", Val::Bool(false))
            .with("fakeDeafen", Val::Bool(true));
        cmd.run(&mut h, &args(Some("on")));
        let (_, f) = op4(&chain, &mut h, REAL);
        assert_eq!(f.at(&["d", "self_mute"]), Some(&Val::Bool(false)));
        assert_eq!(f.at(&["d", "self_deaf"]), Some(&Val::Bool(true)));
        let mut none = Rec::default()
            .with("fakeMute", Val::Bool(false))
            .with("fakeDeafen", Val::Bool(false));
        let (out, _) = op4(&chain, &mut none, REAL);
        assert_eq!(out, Outcome::Untouched);
    }

    #[test]
    fn flipping_the_switch_sends_the_real_state_at_once_and_the_chain_fakes_it() {
        let (chain, cmd) = setup();
        let mut h = Rec::default();
        // No voice channel known yet: nothing to refresh.
        cmd.run(&mut h, &args(Some("on")));
        assert!(h.sent.is_empty());
        cmd.run(&mut h, &args(Some("off")));
        op4(&chain, &mut h, REAL);
        h.sent.clear();
        // Flip on: the command itself queues the refresh, with the real state.
        assert!(cmd.run(&mut h, &args(None)).contains("on"));
        assert_eq!(h.sent.len(), 1);
        let (op, d) = h.sent[0].clone();
        assert_eq!(op, 4);
        assert_eq!(d.str_at(&["channel_id"]), Some("20"));
        assert_eq!(d.at(&["self_mute"]), Some(&Val::Bool(false)));
        assert_eq!(d.at(&["flags"]), Some(&Val::Int(0)));
        // The queued send passes the Send chain once, and that is what puts the fake on top.
        let mut frame = j(r#"{"op":4,"d":{}}"#);
        frame.set("d", d);
        assert_eq!(chain.send(&mut h, 4, &mut frame), Outcome::Changed);
        assert_eq!(frame.at(&["d", "self_mute"]), Some(&Val::Bool(true)));
        assert_eq!(frame.at(&["d", "self_deaf"]), Some(&Val::Bool(true)));
        assert_eq!(frame.str_at(&["d", "channel_id"]), Some("20"));
        // Nothing is queued twice, and the fake did not become the remembered real state.
        assert_eq!(h.sent.len(), 1);
        cmd.run(&mut h, &args(None));
        assert_eq!(h.sent.len(), 2);
        assert_eq!(h.sent[1].1.at(&["self_deaf"]), Some(&Val::Bool(false)));
        let mut off = j(r#"{"op":4,"d":{}}"#);
        off.set("d", h.sent[1].1.clone());
        assert_eq!(chain.send(&mut h, 4, &mut off), Outcome::Untouched);
    }

    #[test]
    fn the_refresh_goes_where_a_moderator_moved_you_and_nowhere_once_disconnected() {
        let (chain, cmd) = setup();
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        let told = |h: &mut Rec, session: &str, channel: &str| {
            let mut f = j(&format!(
                r#"{{"op":0,"t":"VOICE_STATE_UPDATE","d":{{"user_id":"1","guild_id":"9","session_id":"{session}","channel_id":{channel}}}}}"#
            ));
            chain.dispatch(h, "VOICE_STATE_UPDATE", &mut f, &mut Vec::new());
        };
        op4(&chain, &mut h, REAL);
        told(&mut h, "pc", r#""20""#);
        told(&mut h, "pc", r#""21""#);
        cmd.run(&mut h, &args(None));
        assert_eq!(h.sent[0].1.str_at(&["channel_id"]), Some("21"));
        told(&mut h, "pc", "null");
        cmd.run(&mut h, &args(None));
        assert_eq!(h.sent.len(), 1, "in no call: nothing to send");

        // Joining on the phone takes the call from this client.
        op4(&chain, &mut h, REAL);
        told(&mut h, "pc", r#""20""#);
        told(&mut h, "phone", r#""30""#);
        cmd.run(&mut h, &args(None));
        assert_eq!(h.sent.len(), 1);
    }

    #[test]
    fn the_chat_bar_button_and_your_voice_rows_entry_flip_it() {
        let p = FakeDeafen::new();
        let menus: Vec<_> = p
            .manifest()
            .menu
            .iter()
            .map(|e| (e.id.as_str(), e.menu))
            .collect();
        assert_eq!(
            menus,
            [(BUTTON, MenuKind::ChatBar), (MENU_OWN, MenuKind::User)]
        );
        let (chain, _cmd) = setup();
        let mut h = Rec::default();
        op4(&chain, &mut h, REAL);
        for event in [
            UiEvent::ChatBarAction { entry: BUTTON },
            UiEvent::UserMenuAction {
                entry: MENU_OWN,
                user_id: 1,
                guild_id: Some(9),
                channel_id: None,
            },
        ] {
            assert!(chain.ui_to(&mut h, PLUGIN_ID, event).is_some());
            for entry in [BUTTON, MENU_OWN] {
                assert_eq!(chain.menu_label(PLUGIN_ID, entry), Some("menu-off"));
            }
            assert_eq!(op4(&chain, &mut h, REAL).0, Outcome::Changed);
            assert!(chain.ui_to(&mut h, PLUGIN_ID, event).is_some());
            assert_eq!(chain.menu_label(PLUGIN_ID, MENU_OWN), None);
            assert_eq!(op4(&chain, &mut h, REAL).0, Outcome::Untouched);
        }
    }

    #[test]
    fn the_account_in_the_call_is_the_one_that_joined_it() {
        const LEFT: &str = r#"{"op":4,"d":{"guild_id":null,"channel_id":null}}"#;
        let p = FakeDeafen::new();
        let (state, cmd) = (p.state.clone(), p.command());
        let chain = Chain::new(vec![Box::new(p)]);
        let own = || state.lock().own;
        let is = |user, mute, deaf| Some(OwnVoice { user, mute, deaf });
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        }
        .with("fakeMute", Val::Bool(false));
        assert_eq!(own(), None);
        op4(&chain, &mut h, REAL);
        assert_eq!(own(), is(1, false, false));
        // The switch's refresh is sent for no known account: the newest READY's is named (2).
        h.self_id = Some(2);
        cmd.run(&mut h, &args(Some("on")));
        let (_, d) = h.sent.pop().expect("a refresh");
        let mut frame = j(r#"{"op":4}"#);
        frame.set("d", d);
        chain.send(&mut h, 4, &mut frame);
        assert_eq!(own(), is(1, false, true), "only what is faked");
        // Account 2 leaves a call of its own, then joins; account 1's leaving comes late.
        op4(&chain, &mut h, LEFT);
        assert_eq!(own().map(|o| o.user), Some(1));
        op4(&chain, &mut h, REAL);
        assert_eq!(own().map(|o| o.user), Some(2));
        h.self_id = Some(1);
        op4(&chain, &mut h, LEFT);
        assert_eq!(own().map(|o| o.user), Some(2));
        h.self_id = Some(2);
        op4(&chain, &mut h, LEFT);
        assert_eq!(own(), None);
    }

    #[test]
    fn its_own_catalogs_have_every_menu_label() {
        // Strings are looked up per plugin: the command's live in `commands.ftl`, not here.
        for ftl in [
            include_str!("../i18n/en/fake_deafen.ftl"),
            include_str!("../i18n/ru/fake_deafen.ftl"),
            include_str!("../i18n/pl/fake_deafen.ftl"),
            include_str!("../i18n/es/fake_deafen.ftl"),
            include_str!("../i18n/tr/fake_deafen.ftl"),
        ] {
            for key in ["menu-on", "menu-off"] {
                assert!(
                    ftl.lines().any(|l| l.starts_with(&format!("{key} = "))),
                    "{key}"
                );
            }
        }
    }

    #[test]
    fn malformed_frames_and_bad_state_do_not_panic() {
        let (chain, cmd) = setup();
        let mut h = Rec::default();
        cmd.run(&mut h, &args(Some("on")));
        for f in [r#"{"op":4}"#, r#"{"op":4,"d":null}"#, r#"{"op":4,"d":5}"#] {
            assert_eq!(op4(&chain, &mut h, f).0, Outcome::Untouched);
        }
        assert!(cmd.run(&mut h, &args(Some("maybe"))).contains("maybe"));
        h.plugins.insert(PLUGIN_ID.into(), false);
        assert!(cmd.run(&mut h, &args(None)).contains("is off"));
    }
}
