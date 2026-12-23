//! FakeNitro (emoji part): use any emoji without Nitro (Vencord: FakeNitro). Emoji the account
//! cannot send for real are swapped for a small linked image just before the message leaves, so
//! they show up for everyone. The client is told you have Nitro so its pickers offer every emoji.
//!
//! Ported from the v0 implementation. The real Nitro tier is remembered here and never sent upstream: the plugin only edits
//! what the client *receives*, and a user who really has Nitro is left completely alone.
//!
//! Settings (`[plugins.fake_nitro]`): `emoji_size` (default 48), `hyperlinks` (default `true`:
//! send `[name](link)` instead of the bare link), `unlock_pickers` (default `true`).
//!
//! `enableStreamQualityBypass` (default `true`, as Vencord's; restart needed) is Go Live at higher
//! resolution and frame rate without Nitro. It is not done here: the loader opens the gates of
//! Phoenix's `ApplicationStreamSettingRequirements` tables in memory when it starts
//! (`phoecord_loader::hooks::tweaks`, `phoecord_sigs::locate::stream::requirement_gates`; the
//! exe on disk is never touched), so the client's own check passes for every preset. The "HD" button of a running stream's tile and popout reads another check, `can_use_hd_stream`, which the loader makes answer true the same way (`locate::stream::hd_gate_patch`; its own log line). Discord's
//! servers may still cap what is sent; see `docs/PLUGINS.md`.
//!
//! The client decides its other premium features by the same tier, so unlocking the pickers opens
//! the client themes and the app icons too (P.95). An app icon is the client's own choice; a theme
//! is an account setting Discord keeps only for Nitro, so it is kept on this computer
//! (`fake_nitro_theme`).
//!
//! The plugin learns your tier from `READY`, so after switching it on press Ctrl+R once; until
//! then it does nothing. The tier is also kept in the plugin's store: a client that goes on with
//! its session after PhoeCord was restarted (`RESUME`) gets no second `READY`.
//!
//! What a UI draws in place of received fake emoji and sticker links (Vencord's
//! `transformEmojis`, `transformStickers`, `transformCompoundSentence`) is kept in
//! [`crate::fake_nitro_view`] (task 2.4.9).

use crate::fake_nitro_theme;
use crate::fake_nitro_view::{self, Rules, View};
use crate::reveal_all_spoilers::code_ranges;
use crate::state::{dispatch_data, dispatch_data_mut};
use phoecord_core::route::message_route_channel;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What the client is told its tier is while the pickers are unlocked (Nitro).
const FAKE_PREMIUM: i64 = 2;
const DEFAULT_EMOJI_SIZE: u32 = 48;

#[derive(Default)]
struct State {
    /// The account of the newest `READY`.
    user_id: Option<u64>,
    /// Each account's real tier (0 = none), as seen in `READY` / `USER_UPDATE` before this plugin
    /// edits them.
    tiers: HashMap<u64, i64>,
}

impl State {
    /// The account `host` speaks for, and its real tier once known.
    fn account(&self, host: &dyn Host) -> (Option<u64>, Option<i64>) {
        let user = host.self_id().or(self.user_id);
        (user, user.and_then(|id| self.tier(host, id)))
    }

    /// The real tier of account `id`: seen in this run, or kept from the last one.
    fn tier(&self, host: &dyn Host, id: u64) -> Option<i64> {
        let kept = || host.kv_get(&tier_key(id))?.as_i64();
        self.tiers.get(&id).copied().or_else(kept)
    }

    /// Remembers the real tier of account `id`, also for the next run.
    fn learn(&mut self, host: &mut dyn Host, id: u64, tier: i64) {
        self.tiers.insert(id, tier);
        let (key, tier) = (tier_key(id), Val::Int(tier));
        if host.kv_get(&key).as_ref() != Some(&tier) {
            host.kv_set(&key, tier);
        }
    }
}

/// Where the store keeps the real tier of account `id`.
fn tier_key(id: u64) -> String {
    format!("tier.{id}")
}

pub struct FakeNitro {
    manifest: Manifest,
    state: Mutex<State>,
    view: Arc<View>,
}

impl FakeNitro {
    pub fn new() -> FakeNitro {
        FakeNitro::with_view(Arc::default())
    }

    /// The plugin, keeping what a UI draws in `view`.
    pub fn with_view(view: Arc<View>) -> FakeNitro {
        FakeNitro {
            manifest: {
                let mut m = Manifest::new(
                    "fake_nitro",
                    "FakeNitro",
                    env!("CARGO_PKG_VERSION"),
                    "Send any emoji without Nitro (as linked images)",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("FakeNitro".into());
                m
            },
            state: Mutex::new(State::default()),
            view,
        }
    }
}

impl Default for FakeNitro {
    fn default() -> Self {
        Self::new()
    }
}

/// The matching rule for REST: sending or editing a message.
fn matches_request(method: &str, route: &str) -> bool {
    matches!(method, "POST" | "PATCH") && message_route_channel(route).is_some()
}

/// The matching rule for the gateway: the events that carry your own user object.
fn matches_dispatch(name: &str) -> bool {
    matches!(name, "READY" | "USER_UPDATE")
}

/// Your own user object over REST: what the client reads, and the answer to a profile edit.
fn matches_self(method: &str, route: &str) -> bool {
    matches!(method, "GET" | "PATCH") && route == "/users/@me"
}

/// The account settings that carry the client theme.
fn matches_settings(method: &str, route: &str) -> bool {
    matches!(method, "GET" | "PATCH") && route == fake_nitro_theme::ROUTE
}

/// `GET /channels/{id}/messages`: history the client loaded, which a UI shows too.
fn matches_history(method: &str, route: &str) -> bool {
    method == "GET"
        && route.trim_end_matches('/').ends_with("/messages")
        && message_route_channel(route).is_some()
}

/// Rewrite `<:name:id>` / `<a:name:id>` emoji that `usable(animated, id)` rejects.
fn rewrite(
    content: &str,
    usable: impl Fn(bool, u64) -> bool,
    size: u32,
    hyperlinks: bool,
) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    let code = code_ranges(content);
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let at = content.len() - tail.len();
        let in_code = code.iter().any(|&(from, to)| (from..to).contains(&at));
        // In code it is text, not an emoji.
        match parse_emoji(tail).filter(|_| !in_code) {
            Some((animated, name, id, len)) => {
                if usable(animated, id) {
                    out.push_str(&tail[..len]);
                } else {
                    let ext = if animated { "gif" } else { "webp" };
                    let url = format!(
                        "https://cdn.discordapp.com/emojis/{id}.{ext}?size={size}&name={name}"
                    );
                    if hyperlinks {
                        out.push_str(&format!("[{name}]({url})"));
                    } else {
                        // As Vencord: text right against a bare link would become part of it.
                        let joins = |c: char| !c.is_whitespace() && !matches!(c, '<' | '>');
                        if out.chars().next_back().is_some_and(joins) {
                            out.push(' ');
                        }
                        out.push_str(&url);
                        let next = tail[len..].chars().next();
                        if next.is_some_and(|c| c == '<' || joins(c)) {
                            out.push(' ');
                        }
                    }
                }
                rest = &tail[len..];
            }
            None => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parse `<a?:name:id>` at the start of `s`: `(animated, name, id, byte length)`.
/// `name` is 1-64 of `[A-Za-z0-9_~]`, `id` is 5-25 digits.
fn parse_emoji(s: &str) -> Option<(bool, &str, u64, usize)> {
    let b = s.as_bytes();
    let mut i = 1;
    let animated = b.get(i) == Some(&b'a');
    if animated {
        i += 1;
    }
    if b.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    let name_start = i;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'~') {
        i += 1;
    }
    let name_len = i - name_start;
    if !(1..=64).contains(&name_len) || b.get(i) != Some(&b':') {
        return None;
    }
    let name = &s[name_start..i];
    i += 1;
    let id_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if !(5..=25).contains(&(i - id_start)) || b.get(i) != Some(&b'>') {
        return None;
    }
    let id = s[id_start..i].parse().unwrap_or(0);
    Some((animated, name, id, i + 1))
}

/// Your user object inside a `READY` or `USER_UPDATE` frame (`{"op":0,"t":..,"d":..}`).
fn user_of<'a>(name: &str, frame: &'a mut Val) -> Option<&'a mut Val> {
    let d = frame.get_mut("d")?;
    if name == "READY" {
        d.get_mut("user")
    } else {
        Some(d)
    }
}

impl Plugin for FakeNitro {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => {
                matches_request(method, route)
                    || *method == "PATCH" && *route == fake_nitro_theme::ROUTE
            }
            EventKind::RestResponse { method, route } => {
                matches_history(method, route)
                    || matches_self(method, route)
                    || matches_settings(method, route)
            }
            EventKind::Dispatch { name } => {
                fake_nitro_view::EVENTS.contains(name) || *name == fake_nitro_theme::UPDATE
            }
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } if matches_request(method, route) => rewrite_message(self, host, route, body),
            Event::RestRequest {
                method: "PATCH",
                route: fake_nitro_theme::ROUTE,
                body: Some(body),
            } => keep_theme_here(self, host, body),
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if matches_settings(method, route) => {
                put_theme_back(self, host, body.get_mut("settings"), false)
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if matches_history(method, route) => {
                let rules = Rules::read(host);
                for message in body.as_list() {
                    self.view.observe_message(message, rules);
                }
                let mut changed = false;
                for message in body.as_list_mut().into_iter().flatten() {
                    changed |= self.view.hide_embeds(message);
                }
                if changed {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if matches_self(method, route) => {
                let unlock = unlocks(host);
                unlock_user(&mut self.state.lock().unwrap(), host, unlock, body)
            }
            Event::Dispatch {
                name: fake_nitro_theme::UPDATE,
                payload,
                ..
            } => {
                let data = dispatch_data_mut(payload);
                let partial = data.get("partial").and_then(Val::as_bool).unwrap_or(false);
                // Type 1 is the settings with the appearance.
                let settings = data
                    .get_mut("settings")
                    .filter(|s| s.get("type").and_then(Val::as_i64) == Some(1))
                    .and_then(|s| s.get_mut("proto"));
                put_theme_back(self, host, settings, partial)
            }
            Event::Dispatch { name, payload, .. } if fake_nitro_view::EVENTS.contains(&name) => {
                // Before `unlock_pickers` rewrites the tier.
                self.view
                    .observe(name, dispatch_data(payload), Rules::read(host));
                if matches_dispatch(name) {
                    let unlocked = unlock_pickers(self, host, name, payload);
                    let settings = dispatch_data_mut(payload).get_mut("user_settings_proto");
                    match put_theme_back(self, host, settings, false) {
                        Verdict::Pass => unlocked,
                        themed => themed,
                    }
                } else if matches!(name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
                    && self.view.hide_embeds(dispatch_data_mut(payload))
                {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            _ => Verdict::Pass,
        }
    }
}

fn rewrite_message(p: &FakeNitro, host: &dyn Host, route: &str, body: &mut Val) -> Verdict {
    // Until READY has been seen the account is unknown: leave messages alone.
    let (_, premium) = p.state.lock().unwrap().account(host);
    if host.self_id().is_none() || premium.is_none_or(|t| t > 0) {
        return Verdict::Pass;
    }
    let Some(channel) = message_route_channel(route) else {
        return Verdict::Pass;
    };
    // Still emoji of the server the message goes to are free to use; animated ones need
    // Nitro even there, and in DMs nothing is free.
    let allowed = host
        .channel_guild(channel)
        .map(|g| host.guild_emojis(g))
        .unwrap_or_default();
    let Some(text) = body.str_at(&["content"]) else {
        return Verdict::Pass;
    };
    let size = host
        .setting("emoji_size")
        .and_then(|v| v.as_i64())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_EMOJI_SIZE);
    let hyperlinks = host
        .setting("hyperlinks")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let fixed = rewrite(
        text,
        |animated, id| !animated && allowed.contains(&id),
        size,
        hyperlinks,
    );
    if fixed == text {
        return Verdict::Pass;
    }
    body.set("content", Val::Str(fixed));
    Verdict::Changed
}

/// The settings on their way to the account: an account without Nitro keeps its client theme here.
fn keep_theme_here(p: &FakeNitro, host: &mut dyn Host, body: &mut Val) -> Verdict {
    let user = match p.state.lock().unwrap().account(&*host) {
        (user, Some(0)) => user,
        _ => None,
    };
    let (Some(user), Some(settings)) = (user, body.get_mut("settings")) else {
        return Verdict::Pass;
    };
    if unlocks(host) && fake_nitro_theme::keep_here(host, user, settings) {
        Verdict::Changed
    } else {
        Verdict::Pass
    }
}

/// The settings on their way to the client: the theme kept here goes back in. The client may ask
/// for them before `READY` tells the tier; there is a theme to put back only if it was faked.
fn put_theme_back(
    p: &FakeNitro,
    host: &dyn Host,
    settings: Option<&mut Val>,
    partial: bool,
) -> Verdict {
    let (user, premium) = p.state.lock().unwrap().account(host);
    let Some(settings) = settings else {
        return Verdict::Pass;
    };
    if premium.is_none_or(|t| t == 0)
        && unlocks(host)
        && fake_nitro_theme::put_back(host, user, settings, partial)
    {
        Verdict::Changed
    } else {
        Verdict::Pass
    }
}

/// The `unlock_pickers` setting: whether the client is told you have Nitro.
fn unlocks(host: &dyn Host) -> bool {
    host.setting("unlock_pickers")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

fn unlock_pickers(p: &FakeNitro, host: &mut dyn Host, name: &str, frame: &mut Val) -> Verdict {
    let unlock = unlocks(host);
    let mut st = p.state.lock().unwrap();
    let Some(user) = user_of(name, frame) else {
        return Verdict::Pass;
    };
    let id = user.id_at(&["id"]);
    if name == "READY" {
        st.user_id = id;
        if let Some(id) = id {
            st.tiers.insert(id, 0); // until the user object says more
        }
    } else if id.is_none_or(|id| st.tier(host, id).is_none()) {
        return Verdict::Pass; // somebody else's USER_UPDATE
    }
    unlock_user(&mut st, host, unlock, user)
}

/// Remembers your real tier from your user object, and gives an account without Nitro the faked
/// one. Phoenix decides every premium feature (the pickers, the client themes, the app icons) by
/// these fields, so each copy of the object it reads has to say the same.
fn unlock_user(st: &mut State, host: &mut dyn Host, unlock: bool, user: &mut Val) -> Verdict {
    let Some(id) = user.id_at(&["id"]) else {
        return Verdict::Pass;
    };
    // Remember the real tier before anything is edited; never send it anywhere.
    let told = user.at(&["premium_type"]).and_then(Val::as_i64);
    if let Some(tier) = told.or_else(|| st.tier(host, id)) {
        st.learn(host, id, tier);
    }
    if unlock && st.tiers.get(&id) == Some(&0) {
        user.set("premium_type", Val::Int(FAKE_PREMIUM));
        // Phoenix's premium check reads the server's `perks` before the tier, and an account
        // without Nitro gets ones with nothing in them; without them it goes by the tier.
        user.remove("perks");
        if user.get("premium").is_some() {
            user.set("premium", Val::Bool(true));
        }
        return Verdict::Changed;
    }
    Verdict::Pass
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugin_runtime::{Chain, NullHost, Outcome};

    fn json(s: &str) -> Val {
        Val::from_json(serde_json::from_str(s).unwrap())
    }

    /// A host that knows one account: user 1, guild 10 with emoji 111111, channel 11 in it.
    #[derive(Default)]
    struct TestHost {
        settings: Vec<(&'static str, Val)>,
        signed_in: bool,
        /// Account 2 is the one asked for instead of 1.
        second: bool,
        kv: Vec<(String, Val)>,
    }

    impl Host for TestHost {
        fn setting(&self, key: &str) -> Option<Val> {
            self.settings
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone())
        }
        fn kv_get(&self, key: &str) -> Option<Val> {
            self.kv
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        }
        fn kv_set(&mut self, key: &str, val: Val) {
            self.kv.retain(|(k, _)| k != key);
            self.kv.push((key.into(), val));
        }
        fn self_id(&self) -> Option<u64> {
            self.signed_in.then_some(if self.second { 2 } else { 1 })
        }
        fn notify(&mut self, _: &str, _: &str) {}
        fn log(&mut self, _: &str) {}
        fn emit_send(&mut self, _: i64, _: Val) {}
        fn guild_emojis(&self, guild_id: u64) -> Vec<u64> {
            if guild_id == 10 { vec![111111] } else { vec![] }
        }
        fn channel_guild(&self, channel_id: u64) -> Option<u64> {
            (channel_id == 11).then_some(10)
        }
    }

    impl phoecord_core::ChainHost for TestHost {}

    fn ready(premium: i64) -> Val {
        json(&format!(
            r#"{{"op":0,"t":"READY","d":{{"user":{{"id":"1","premium_type":{premium}}}}}}}"#
        ))
    }

    #[test]
    fn an_animated_emoji_of_the_own_server_is_linked_too() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        chain.dispatch(&mut host, "READY", &mut ready(0), &mut Vec::new());
        // Channel 11 is in guild 10, which owns emoji 111111.
        let content = "<:a:111111> <a:b:111111>";
        let (_, body) = send(&chain, &mut host, "/channels/11/messages", content);
        let text = body.str_at(&["content"]).unwrap();
        assert!(text.starts_with("<:a:111111> [b]("), "{text}");
    }

    #[test]
    fn unlocking_drops_the_perks_the_client_reads_first() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost::default();
        let mut r = json(
            r#"{"op":0,"t":"READY","d":{"user":{"id":"1","premium_type":0,"premium":false,"perks":{}}}}"#,
        );
        chain.dispatch(&mut host, "READY", &mut r, &mut Vec::new());
        assert_eq!(r.at(&["d", "user", "perks"]), None);
        assert_eq!(r.at(&["d", "user", "premium"]), Some(&Val::Bool(true)));
        assert_eq!(r.at(&["d", "user", "premium_type"]), Some(&Val::Int(2)));
    }

    #[test]
    fn your_user_over_rest_is_unlocked_too() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost::default();
        chain.dispatch(&mut host, "READY", &mut ready(0), &mut Vec::new());
        for method in ["GET", "PATCH"] {
            let mut me = json(r#"{"id":"1","premium_type":0,"perks":{}}"#);
            chain.rest_response(&mut host, method, "/users/@me", 200, &mut me);
            assert_eq!(me.at(&["premium_type"]), Some(&Val::Int(2)), "{method}");
            assert_eq!(me.at(&["perks"]), None, "{method}");
        }
        let mut other = json(r#"{"id":"7","premium_type":0}"#);
        chain.rest_response(&mut host, "GET", "/users/7", 200, &mut other);
        assert_eq!(other.at(&["premium_type"]), Some(&Val::Int(0)));
        let mut failed = json(r#"{"message":"401: Unauthorized"}"#);
        chain.rest_response(&mut host, "GET", "/users/@me", 401, &mut failed);
        assert_eq!(failed.at(&["premium_type"]), None);
    }

    #[test]
    fn a_real_tier_over_rest_is_left_alone() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost::default();
        chain.dispatch(&mut host, "READY", &mut ready(0), &mut Vec::new());
        // Nitro bought since.
        let mut me = json(r#"{"id":"1","premium_type":2,"perks":{"1":true}}"#);
        chain.rest_response(&mut host, "GET", "/users/@me", 200, &mut me);
        assert!(me.at(&["perks"]).is_some());
    }

    const SETTINGS: &str = "/users/@me/settings-proto/1";
    /// `appearance { theme: DARK, client_theme_settings { background_gradient_preset_id: 7 } }`.
    const THEMED: &str = "aggIARoEEgIIBw==";
    /// `appearance { theme: DARK }`.
    const PLAIN: &str = "agIIAQ==";

    fn upload(chain: &Chain, host: &mut TestHost, settings: &str) -> Val {
        let mut body = json(&format!(r#"{{"settings":"{settings}"}}"#));
        chain.rest_request(host, "PATCH", SETTINGS, Some(&mut body));
        body.get("settings").unwrap().clone()
    }

    fn answer(chain: &Chain, host: &mut TestHost, method: &str, settings: &str) -> Val {
        let mut body = json(&format!(r#"{{"settings":"{settings}"}}"#));
        chain.rest_response(host, method, SETTINGS, 200, &mut body);
        body.get("settings").unwrap().clone()
    }

    #[test]
    fn a_theme_picked_without_nitro_stays_here_and_survives_a_restart() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost::default();
        chain.dispatch(&mut host, "READY", &mut ready(0), &mut Vec::new());
        // The account is never asked for it; the client still reads it.
        assert_eq!(upload(&chain, &mut host, THEMED).as_str(), Some(PLAIN));
        assert_eq!(
            answer(&chain, &mut host, "PATCH", PLAIN).as_str(),
            Some(THEMED)
        );
        // The next start: the settings may come before READY, or in it, or from another client.
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        assert_eq!(
            answer(&chain, &mut host, "GET", PLAIN).as_str(),
            Some(THEMED)
        );
        let mut r = json(&format!(
            r#"{{"op":0,"t":"READY","d":{{"user":{{"id":"1","premium_type":0}},"user_settings_proto":"{PLAIN}"}}}}"#
        ));
        chain.dispatch(&mut host, "READY", &mut r, &mut Vec::new());
        assert_eq!(r.str_at(&["d", "user_settings_proto"]), Some(THEMED));
        assert_eq!(r.at(&["d", "user", "premium_type"]), Some(&Val::Int(2)));
        for (kind, want) in [(1, THEMED), (2, PLAIN)] {
            let mut u = json(&format!(
                r#"{{"op":0,"t":"USER_SETTINGS_PROTO_UPDATE","d":{{"partial":true,"settings":{{"type":{kind},"proto":"{PLAIN}"}}}}}}"#
            ));
            chain.dispatch(
                &mut host,
                "USER_SETTINGS_PROTO_UPDATE",
                &mut u,
                &mut Vec::new(),
            );
            assert_eq!(u.str_at(&["d", "settings", "proto"]), Some(want));
        }
        // A plain theme picked: forgotten.
        assert_eq!(upload(&chain, &mut host, PLAIN).as_str(), Some(PLAIN));
        assert_eq!(
            answer(&chain, &mut host, "GET", PLAIN).as_str(),
            Some(PLAIN)
        );
    }

    #[test]
    fn a_theme_is_its_accounts_own() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost::default();
        chain.dispatch(&mut host, "READY", &mut ready(0), &mut Vec::new());
        upload(&chain, &mut host, THEMED);
        let mut other = json(r#"{"op":0,"t":"READY","d":{"user":{"id":"2","premium_type":0}}}"#);
        chain.dispatch(&mut host, "READY", &mut other, &mut Vec::new());
        assert_eq!(
            answer(&chain, &mut host, "GET", PLAIN).as_str(),
            Some(PLAIN)
        );
    }

    #[test]
    fn with_nitro_or_the_unlock_off_the_settings_are_the_accounts() {
        for (tier, unlock) in [(2, true), (0, false)] {
            let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
            let mut host = TestHost {
                settings: vec![("unlock_pickers", Val::Bool(unlock))],
                ..TestHost::default()
            };
            chain.dispatch(&mut host, "READY", &mut ready(tier), &mut Vec::new());
            assert_eq!(upload(&chain, &mut host, THEMED).as_str(), Some(THEMED));
            // No theme is kept, only the tier.
            assert_eq!(host.kv, [(tier_key(1), Val::Int(tier))]);
            assert_eq!(
                answer(&chain, &mut host, "GET", PLAIN).as_str(),
                Some(PLAIN)
            );
        }
    }

    fn send(chain: &Chain, host: &mut TestHost, route: &str, content: &str) -> (Outcome, Val) {
        let mut body = json(&format!(r#"{{"content":"{content}","nonce":"1"}}"#));
        let out = chain.rest_request(host, "POST", route, Some(&mut body));
        (out, body)
    }

    #[test]
    fn matching_rules() {
        assert!(matches_request("POST", "/channels/11/messages"));
        assert!(matches_request("PATCH", "/channels/11/messages/5"));
        assert!(!matches_request("GET", "/channels/11/messages"));
        assert!(!matches_request("POST", "/channels/11/typing"));
        assert!(matches_dispatch("READY"));
        assert!(matches_dispatch("USER_UPDATE"));
        assert!(!matches_dispatch("MESSAGE_CREATE"));
    }

    #[test]
    fn rewrites_only_unusable_emoji() {
        let s = "hi <:ember:111111> and <a:spin:222222>";
        let out = rewrite(s, |_, id| id == 111111, 48, true);
        assert_eq!(
            out,
            "hi <:ember:111111> and [spin](https://cdn.discordapp.com/emojis/222222.gif?size=48&name=spin)"
        );
        assert_eq!(
            rewrite("<:x:333333>", |_, _| false, 64, false),
            "https://cdn.discordapp.com/emojis/333333.webp?size=64&name=x"
        );
    }

    #[test]
    fn a_bare_link_is_kept_apart_from_the_text_and_the_next_one() {
        let url =
            |id, name| format!("https://cdn.discordapp.com/emojis/{id}.webp?size=48&name={name}");
        assert_eq!(
            rewrite("hi<:x:333333><:y:444444>!", |_, _| false, 48, false),
            format!("hi {} {} !", url(333333, "x"), url(444444, "y"))
        );
    }

    #[test]
    fn leaves_lookalikes_alone() {
        for s in [
            "<:x:123>", // id too short
            "<:bad name:12345>",
            "<::12345>",
            "<@123456> <#123456>",
            "<:x:12345",
            "a < b > c <",
            "<é:x:12345>",
            "`<:x:12345>` and ```\n<a:y:23456>\n```",
        ] {
            assert_eq!(rewrite(s, |_, _| false, 48, true), s);
        }
        assert_eq!(
            rewrite("<<:x:12345>>", |_, _| false, 48, false),
            "<https://cdn.discordapp.com/emojis/12345.webp?size=48&name=x>"
        );
    }

    #[test]
    fn chain_end_to_end() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        // READY: pickers are unlocked, the real tier is kept.
        let mut r = ready(0);
        let mut extra = Vec::new();
        assert_eq!(
            chain.dispatch(&mut host, "READY", &mut r, &mut extra),
            Outcome::Changed
        );
        assert_eq!(r.at(&["d", "user", "premium_type"]), Some(&Val::Int(2)));
        // Outgoing message: the foreign emoji becomes a link, the guild's own stays.
        let (out, body) = send(
            &chain,
            &mut host,
            "/channels/11/messages",
            "<:ember:111111> <:other:999999>",
        );
        assert_eq!(out, Outcome::Changed);
        let c = body.str_at(&["content"]).unwrap();
        assert!(c.starts_with("<:ember:111111> [other]("), "{c}");
        // In a DM nothing is usable.
        let (out, body) = send(
            &chain,
            &mut host,
            "/channels/99/messages",
            "<:ember:111111>",
        );
        assert_eq!(out, Outcome::Changed);
        assert!(body.str_at(&["content"]).unwrap().starts_with("[ember]("));
        // Plain text is untouched.
        let (out, _) = send(&chain, &mut host, "/channels/11/messages", "hello");
        assert_eq!(out, Outcome::Untouched);
    }

    #[test]
    fn settings_are_read() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost {
            signed_in: true,
            settings: vec![
                ("emoji_size", Val::Int(96)),
                ("hyperlinks", Val::Bool(false)),
                ("unlock_pickers", Val::Bool(false)),
            ],
            ..TestHost::default()
        };
        let mut r = ready(0);
        let mut extra = Vec::new();
        // unlock_pickers off: READY is left as is.
        assert_eq!(
            chain.dispatch(&mut host, "READY", &mut r, &mut extra),
            Outcome::Untouched
        );
        let (_, body) = send(&chain, &mut host, "/channels/11/messages", "<:x:333333>");
        assert_eq!(
            body.str_at(&["content"]),
            Some("https://cdn.discordapp.com/emojis/333333.webp?size=96&name=x")
        );
    }

    #[test]
    fn real_nitro_is_never_touched() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        let mut r = ready(2);
        let mut extra = Vec::new();
        assert_eq!(
            chain.dispatch(&mut host, "READY", &mut r, &mut extra),
            Outcome::Untouched
        );
        let (out, body) = send(
            &chain,
            &mut host,
            "/channels/11/messages",
            "<:other:999999>",
        );
        assert_eq!(out, Outcome::Untouched);
        assert_eq!(body.str_at(&["content"]), Some("<:other:999999>"));
    }

    #[test]
    fn each_account_goes_by_its_own_tier() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        chain.dispatch(&mut host, "READY", &mut ready(2), &mut Vec::new());
        host.second = true;
        let mut other = json(r#"{"op":0,"t":"READY","d":{"user":{"id":"2","premium_type":0}}}"#);
        chain.dispatch(&mut host, "READY", &mut other, &mut Vec::new());
        let route = "/channels/11/messages";
        assert_eq!(
            send(&chain, &mut host, route, "<:other:999999>").0,
            Outcome::Changed
        );
        host.second = false;
        assert_eq!(
            send(&chain, &mut host, route, "<:other:999999>").0,
            Outcome::Untouched,
            "account 1 has Nitro"
        );
    }

    #[test]
    fn user_update_only_for_me() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        let mut extra = Vec::new();
        let mut r = ready(0);
        chain.dispatch(&mut host, "READY", &mut r, &mut extra);
        let mut other = json(r#"{"op":0,"t":"USER_UPDATE","d":{"id":"7","premium_type":0}}"#);
        assert_eq!(
            chain.dispatch(&mut host, "USER_UPDATE", &mut other, &mut extra),
            Outcome::Untouched
        );
        let mut me = json(r#"{"op":0,"t":"USER_UPDATE","d":{"id":"1","premium_type":0}}"#);
        assert_eq!(
            chain.dispatch(&mut host, "USER_UPDATE", &mut me, &mut extra),
            Outcome::Changed
        );
        assert_eq!(me.at(&["d", "premium_type"]), Some(&Val::Int(2)));
    }

    #[test]
    fn the_view_gets_the_real_tier_and_the_fake_links_of_what_arrives() {
        let view = Arc::new(View::default());
        let chain = Chain::new(vec![Box::new(FakeNitro::with_view(view.clone()))]);
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        let mut extra = Vec::new();
        chain.dispatch(&mut host, "READY", &mut ready(0), &mut extra);
        assert_eq!(
            view.real_premium(),
            Some(0),
            "not the tier the client is told"
        );
        let link = "https://cdn.discordapp.com/emojis/222222.png";
        let mut created = json(&format!(
            r#"{{"op":0,"t":"MESSAGE_CREATE","d":{{"id":"5","content":"{link}"}}}}"#
        ));
        assert_eq!(
            chain.dispatch(&mut host, "MESSAGE_CREATE", &mut created, &mut extra),
            Outcome::Untouched
        );
        assert_eq!(view.message(5).unwrap().emojis[0].id, 222222);
        let mut history = json(&format!(r#"[{{"id":"6","content":"{link}"}}]"#));
        chain.rest_response(&mut host, "GET", "/channels/11/messages", 200, &mut history);
        assert!(view.message(6).is_some());
    }

    #[test]
    fn once_rows_draw_the_images_their_embeds_are_hidden() {
        let view = Arc::new(View::default());
        let chain = Chain::new(vec![Box::new(FakeNitro::with_view(view.clone()))]);
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        let mut extra = Vec::new();
        chain.dispatch(&mut host, "READY", &mut ready(0), &mut extra);
        let link = "https://cdn.discordapp.com/emojis/222222.png";
        let frame = |id: u32, content: &str| {
            json(&format!(
                r#"{{"op":0,"t":"MESSAGE_UPDATE","d":{{"id":"{id}",{content}"embeds":[
                {{"type":"image","url":"{link}"}},{{"type":"rich","url":"https://example.com"}}]}}}}"#
            ))
        };
        // Before: the client keeps its embeds.
        let mut created = frame(5, &format!(r#""content":"{link}","#));
        let out = chain.dispatch(&mut host, "MESSAGE_UPDATE", &mut created, &mut extra);
        assert_eq!(out, Outcome::Untouched);
        // After: the link's embed goes, the other stays; an embed update without text too.
        view.show_images();
        let mut later = frame(5, "");
        let out = chain.dispatch(&mut host, "MESSAGE_UPDATE", &mut later, &mut extra);
        assert_ne!(out, Outcome::Untouched);
        let embeds = later.at(&["d", "embeds"]).unwrap().as_list();
        assert_eq!(embeds.len(), 1);
        assert_eq!(embeds[0].str_at(&["type"]), Some("rich"));
        // And in the history.
        let mut history = json(&format!(
            r#"[{{"id":"6","content":"{link}","embeds":[{{"url":"{link}"}}]}}]"#
        ));
        chain.rest_response(&mut host, "GET", "/channels/11/messages", 200, &mut history);
        assert!(
            history.as_list()[0]
                .get("embeds")
                .unwrap()
                .as_list()
                .is_empty()
        );
        let e = &view.message(6).unwrap().emojis[0];
        assert_eq!(
            e.image_url(48),
            "https://cdn.discordapp.com/emojis/222222.webp?size=48"
        );
    }

    #[test]
    fn a_resumed_session_goes_by_the_tier_of_the_last_run() {
        let (route, text) = ("/channels/11/messages", "<:other:999999>");
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        let first = Chain::new(vec![Box::new(FakeNitro::new())]);
        first.dispatch(&mut host, "READY", &mut ready(0), &mut Vec::new());
        assert_eq!(send(&first, &mut host, route, text).0, Outcome::Changed);

        // PhoeCord starts again and the client resumes: no READY, the account is known.
        let next = Chain::new(vec![Box::new(FakeNitro::new())]);
        assert_eq!(send(&next, &mut host, route, text).0, Outcome::Changed);
        // Nitro bought meanwhile is noticed, and nobody else's update is taken for it.
        let mut other = json(r#"{"op":0,"t":"USER_UPDATE","d":{"id":"7","premium_type":0}}"#);
        next.dispatch(&mut host, "USER_UPDATE", &mut other, &mut Vec::new());
        assert_eq!(other.at(&["d", "premium_type"]), Some(&Val::Int(0)));
        let mut me = json(r#"{"op":0,"t":"USER_UPDATE","d":{"id":"1","premium_type":2}}"#);
        next.dispatch(&mut host, "USER_UPDATE", &mut me, &mut Vec::new());
        assert_eq!(send(&next, &mut host, route, text).0, Outcome::Untouched);
        // Another account's tier says nothing about this one's.
        host.second = true;
        assert_eq!(send(&next, &mut host, route, text).0, Outcome::Untouched);
    }

    #[test]
    fn does_nothing_before_ready() {
        let chain = Chain::new(vec![Box::new(FakeNitro::new())]);
        let mut host = NullHost::default();
        let mut body = json(r#"{"content":"<:other:999999>"}"#);
        assert_eq!(
            chain.rest_request(&mut host, "POST", "/channels/11/messages", Some(&mut body)),
            Outcome::Untouched
        );
        // Signed in per the host, but this plugin has not seen READY: tier unknown, so no edit.
        let mut host = TestHost {
            signed_in: true,
            ..TestHost::default()
        };
        let (out, _) = send(
            &chain,
            &mut host,
            "/channels/11/messages",
            "<:other:999999>",
        );
        assert_eq!(out, Outcome::Untouched);
    }
}
