//! Test helpers shared by the plugins' unit tests.

use phoecord_core::{Host, Val};
use std::collections::HashMap;

/// A [`Host`] with settings, a log and a plugin on/off table, nothing else.
#[derive(Default)]
pub struct Cfg {
    pub settings: HashMap<String, Val>,
    pub logs: Vec<String>,
    pub plugins: HashMap<String, bool>,
    /// The signed-in user's id, for plugins that treat "me" differently.
    pub me: Option<u64>,
    /// The query of the request being handled.
    pub query: Option<String>,
}

impl Cfg {
    pub fn with(mut self, key: &str, val: Val) -> Cfg {
        self.settings.insert(key.into(), val);
        self
    }
}

impl Host for Cfg {
    fn setting(&self, key: &str) -> Option<Val> {
        self.settings.get(key).cloned()
    }
    fn kv_get(&self, _: &str) -> Option<Val> {
        None
    }
    fn kv_set(&mut self, _: &str, _: Val) {}
    fn self_id(&self) -> Option<u64> {
        self.me
    }
    fn request_query(&self) -> Option<String> {
        self.query.clone()
    }
    fn notify(&mut self, _: &str, _: &str) {}
    fn log(&mut self, message: &str) {
        self.logs.push(message.into());
    }
    fn t(&self, key: &str, args: &[(&str, &str)]) -> String {
        tr("", key, args)
    }
    fn emit_send(&mut self, _: i64, _: Val) {}
    fn guild_emojis(&self, _: u64) -> Vec<u64> {
        Vec::new()
    }
    fn channel_guild(&self, _: u64) -> Option<u64> {
        None
    }
    fn plugin_enabled(&self, id: &str) -> Option<bool> {
        self.plugins.get(id).copied()
    }
}

impl phoecord_core::ChainHost for Cfg {}

/// What `Host::t` answers for `key` in `lang` (`""` = English): the first built-in plugin bundle
/// that has the key, else the key. Keys are unique across the bundles that tests meet.
pub fn tr(lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    use std::sync::OnceLock;
    static STRINGS: OnceLock<phoecord_i18n::PluginStrings> = OnceLock::new();
    let strings = STRINGS.get_or_init(|| {
        let s = phoecord_i18n::PluginStrings::new();
        crate::register_strings(&s);
        s
    });
    let lang = if lang.is_empty() { "en" } else { lang };
    for (id, _, _) in crate::I18N {
        let text = strings.t(id, lang, key, args);
        if text != key {
            return text;
        }
    }
    key.to_string()
}

/// A value from JSON text.
pub fn j(s: &str) -> Val {
    Val::from_json(serde_json::from_str(s).unwrap())
}

/// Runs inside a scripted network call, told what is asked.
pub type OnCall = Box<dyn Fn(&str) + Send + Sync>;

/// One recorded `fetch_with` call: `("METHOD url", headers, body)`.
pub type FetchCall = (String, Vec<(String, String)>, Option<Val>);

/// A [`Host`] that records everything: settings, a working KV store, notifications, logs,
/// queued sends and dispatches, and `rest` calls answered from a script. For the data parts of
/// UI plugins (stages 1.2.16 and 1.2.18), which talk to the user and to the API.
#[derive(Default)]
pub struct Rec {
    pub settings: HashMap<String, Val>,
    /// `(key, value)` pairs passed to `set_setting`, in order (`settings` is not changed, as the
    /// real host applies the file later).
    pub written: Vec<(String, Val)>,
    pub kv: HashMap<String, Val>,
    pub notes: Vec<(String, String)>,
    pub logs: Vec<String>,
    pub sent: Vec<(i64, Val)>,
    pub dispatched: Vec<Val>,
    pub self_id: Option<u64>,
    /// The client's other accounts (`Host::self_ids` adds them to `self_id`).
    pub other_accounts: Vec<u64>,
    /// The accounts on screen (`Host::shown_accounts`).
    pub shown: Vec<u64>,
    pub plugins: HashMap<String, bool>,
    /// `"METHOD route"` -> answer; a call with no entry gets status 404.
    pub rest_answers: HashMap<String, phoecord_core::plugin::HostResponse>,
    /// Every `rest` call as `("METHOD route", body)`.
    pub rest_calls: Vec<(String, Option<Val>)>,
    /// `rest` answers given once each, in order, before [`Rec::rest_answers`] (by
    /// `"METHOD route"`): a route that answers differently on each call.
    pub rest_queue:
        HashMap<String, std::collections::VecDeque<phoecord_core::plugin::HostResponse>>,
    /// Called with `"METHOD route"` on each `rest`: what happens while the answer is awaited.
    pub on_rest: Option<OnCall>,
    /// Why `rest` refuses, when it does (the host's own limits); such a call is not in
    /// [`Rec::rest_calls`].
    pub rest_refused: Option<String>,
    /// Language `Host::t` answers in (`""` = English).
    pub lang: &'static str,
    /// Every `schedule` call as `(after_ms, tag)`, in order (cancelled ones stay listed).
    pub scheduled: Vec<(u64, String)>,
    /// Every `cancel_schedule` tag, in order.
    pub cancelled: Vec<String>,
    /// `"METHOD url"` -> `fetch_with` answer; a call with no entry gets status 404.
    pub fetch_answers: HashMap<String, phoecord_core::plugin::HostResponse>,
    /// Every `fetch_with` call as `("METHOD url", headers, body)`.
    pub fetch_calls: Vec<FetchCall>,
    /// Whether `open_modal` succeeds, as on a host that draws the client's UI.
    pub draws_modals: bool,
    /// Every modal opened (when [`Rec::draws_modals`]), in order.
    pub modals: Vec<phoecord_core::Modal>,
    /// Every `close_modal` id, in order.
    pub closed_modals: Vec<String>,
    /// The query of the request being handled.
    pub query: Option<String>,
    /// Which server each channel is in, for `channel_guild`.
    pub channel_guilds: HashMap<u64, u64>,
    /// Every `message_command` the host ran, in order.
    pub message_commands: Vec<(phoecord_core::MessageCommand, u64)>,
    /// Every link `open_link_in_client` took, in order.
    pub client_links: Vec<phoecord_core::client_link::ClientLink>,
    /// Why `message_command` refuses, when it does.
    pub commands_refused: Option<String>,
    /// What `guild_emojis` answers, by guild.
    pub emojis: HashMap<u64, Vec<u64>>,
    /// Every `rest_files` call as `("METHOD route", payload, files)`; answered from
    /// [`Rec::rest_answers`] as `rest` is.
    pub uploads: Vec<(String, Option<Val>, Vec<phoecord_core::plugin::FilePart>)>,
}

impl Rec {
    /// A due timer: the `PHOECORD_TIMER` frame the proxy delivers for `tag`.
    pub fn timer_frame(tag: &str) -> Val {
        j(&format!(
            r#"{{"op":0,"t":"PHOECORD_TIMER","d":{{"tag":{}}}}}"#,
            serde_json::to_string(tag).unwrap()
        ))
    }

    pub fn with(mut self, key: &str, val: Val) -> Rec {
        self.settings.insert(key.into(), val);
        self
    }
    /// Script a `fetch_with` answer with a JSON body.
    pub fn answer_fetch(mut self, method: &str, url: &str, status: u16, body: &str) -> Rec {
        self.fetch_answers.insert(format!("{method} {url}"), {
            let mut r = phoecord_core::plugin::HostResponse::new(status);
            r.body = Some(j(body));
            r
        });
        self
    }
    /// Script the next `rest` answer of a route, used once (answers queue in call order).
    pub fn answer_once(mut self, method: &str, route: &str, status: u16, body: &str) -> Rec {
        let mut r = phoecord_core::plugin::HostResponse::new(status);
        r.body = Some(j(body));
        self.rest_queue
            .entry(format!("{method} {route}"))
            .or_default()
            .push_back(r);
        self
    }
    /// Script a `rest` answer with a JSON body.
    pub fn answer(mut self, method: &str, route: &str, status: u16, body: &str) -> Rec {
        self.rest_answers.insert(format!("{method} {route}"), {
            let mut r = phoecord_core::plugin::HostResponse::new(status);
            r.body = Some(j(body));
            r
        });
        self
    }
}

impl Host for Rec {
    fn open_modal(&mut self, modal: phoecord_core::Modal) -> Result<(), String> {
        modal.check().map_err(|e| e.to_string())?;
        if !self.draws_modals {
            return Err("no modals on this host".into());
        }
        self.modals.push(modal);
        Ok(())
    }
    fn close_modal(&mut self, id: &str) {
        self.closed_modals.push(id.into());
    }
    fn setting(&self, key: &str) -> Option<Val> {
        self.settings.get(key).cloned()
    }
    fn kv_get(&self, key: &str) -> Option<Val> {
        self.kv.get(key).cloned()
    }
    fn kv_set(&mut self, key: &str, value: Val) {
        self.kv.insert(key.into(), value);
    }
    fn set_setting(&mut self, key: &str, value: Val) -> Result<(), String> {
        self.written.push((key.into(), value));
        Ok(())
    }
    fn self_id(&self) -> Option<u64> {
        self.self_id
    }
    fn self_ids(&self) -> Vec<u64> {
        self.self_id
            .into_iter()
            .chain(self.other_accounts.iter().copied())
            .collect()
    }
    fn shown_accounts(&self) -> Vec<u64> {
        self.shown.clone()
    }
    fn request_query(&self) -> Option<String> {
        self.query.clone()
    }
    fn notify(&mut self, title: &str, body: &str) {
        self.notes.push((title.into(), body.into()));
    }
    fn log(&mut self, message: &str) {
        self.logs.push(message.into());
    }
    fn t(&self, key: &str, args: &[(&str, &str)]) -> String {
        tr(self.lang, key, args)
    }
    fn emit_send(&mut self, op: i64, payload: Val) {
        self.sent.push((op, payload));
    }
    fn schedule(&mut self, after_ms: u64, tag: &str) -> Result<(), String> {
        self.scheduled.push((after_ms, tag.to_string()));
        Ok(())
    }
    fn cancel_schedule(&mut self, tag: &str) {
        self.cancelled.push(tag.to_string());
    }
    fn guild_emojis(&self, guild: u64) -> Vec<u64> {
        self.emojis.get(&guild).cloned().unwrap_or_default()
    }
    fn channel_guild(&self, channel: u64) -> Option<u64> {
        self.channel_guilds.get(&channel).copied()
    }
    fn open_link_in_client(&mut self, url: &str) -> Result<(), String> {
        let link = phoecord_core::client_link::ClientLink::parse(url).ok_or("not a link")?;
        self.client_links.push(link);
        Ok(())
    }
    fn message_command(
        &mut self,
        command: phoecord_core::MessageCommand,
        message_id: u64,
    ) -> Result<(), String> {
        if let Some(why) = &self.commands_refused {
            return Err(why.clone());
        }
        self.message_commands.push((command, message_id));
        Ok(())
    }
    fn rest(
        &mut self,
        method: &str,
        route: &str,
        body: Option<&Val>,
    ) -> Result<phoecord_core::plugin::HostResponse, String> {
        if let Some(why) = &self.rest_refused {
            return Err(why.clone());
        }
        let key = format!("{method} {route}");
        self.rest_calls.push((key.clone(), body.cloned()));
        if let Some(f) = &self.on_rest {
            f(&key);
        }
        if let Some(r) = self.rest_queue.get_mut(&key).and_then(|q| q.pop_front()) {
            return Ok(r);
        }
        Ok(self
            .rest_answers
            .get(&key)
            .cloned()
            .unwrap_or(phoecord_core::plugin::HostResponse::new(404)))
    }
    fn rest_files(
        &mut self,
        method: &str,
        route: &str,
        payload: Option<&Val>,
        files: &[phoecord_core::plugin::FilePart],
    ) -> Result<phoecord_core::plugin::HostResponse, String> {
        let key = format!("{method} {route}");
        self.uploads
            .push((key.clone(), payload.cloned(), files.to_vec()));
        Ok(self
            .rest_answers
            .get(&key)
            .cloned()
            .unwrap_or(phoecord_core::plugin::HostResponse::new(404)))
    }
    fn emit_dispatch(&mut self, payload: Val) {
        self.dispatched.push(payload);
    }
    fn plugin_enabled(&self, id: &str) -> Option<bool> {
        self.plugins.get(id).copied()
    }
    fn fetch_with(
        &mut self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&Val>,
    ) -> Result<phoecord_core::plugin::HostResponse, String> {
        let key = format!("{method} {url}");
        let headers = headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        self.fetch_calls.push((key.clone(), headers, body.cloned()));
        Ok(self
            .fetch_answers
            .get(&key)
            .cloned()
            .unwrap_or(phoecord_core::plugin::HostResponse::new(404)))
    }
}

impl phoecord_core::ChainHost for Rec {}

/// A [`Host`] over a [`Rec`] that runs `during` while a `fetch_with` is in flight, as another
/// event arriving on another thread would, then answers from the [`Rec`].
pub struct DuringFetch<'a> {
    pub rec: &'a mut Rec,
    pub during: Box<dyn FnMut(&mut Rec) + 'a>,
}

impl Host for DuringFetch<'_> {
    fn setting(&self, key: &str) -> Option<Val> {
        self.rec.setting(key)
    }
    fn kv_get(&self, key: &str) -> Option<Val> {
        self.rec.kv_get(key)
    }
    fn kv_set(&mut self, key: &str, value: Val) {
        self.rec.kv_set(key, value)
    }
    fn set_setting(&mut self, key: &str, value: Val) -> Result<(), String> {
        self.rec.set_setting(key, value)
    }
    fn self_id(&self) -> Option<u64> {
        self.rec.self_id()
    }
    fn self_ids(&self) -> Vec<u64> {
        self.rec.self_ids()
    }
    fn notify(&mut self, title: &str, body: &str) {
        self.rec.notify(title, body)
    }
    fn log(&mut self, message: &str) {
        self.rec.log(message)
    }
    fn emit_send(&mut self, op: i64, payload: Val) {
        self.rec.emit_send(op, payload)
    }
    fn guild_emojis(&self, guild: u64) -> Vec<u64> {
        self.rec.guild_emojis(guild)
    }
    fn channel_guild(&self, channel: u64) -> Option<u64> {
        self.rec.channel_guild(channel)
    }
    fn schedule(&mut self, after_ms: u64, tag: &str) -> Result<(), String> {
        self.rec.schedule(after_ms, tag)
    }
    fn fetch_with(
        &mut self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&Val>,
    ) -> Result<phoecord_core::plugin::HostResponse, String> {
        (self.during)(self.rec);
        self.rec.fetch_with(method, url, headers, body)
    }
}

/// Hands `p` the dispatch `name` with the data `d` as one of the account `me`; the host it saw.
pub(crate) fn as_account(p: &dyn phoecord_core::Plugin, me: u64, name: &str, d: &str) -> Rec {
    let mut h = Rec {
        self_id: Some(me),
        ..Rec::default()
    };
    let event = phoecord_core::Event::Dispatch {
        name,
        payload: &mut j(&format!(r#"{{"op":0,"d":{d}}}"#)),
        extra: &mut Vec::new(),
    };
    p.on_event(&mut h, event);
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rec_records_timers_and_builds_timer_frames() {
        use phoecord_core::Host;
        let mut h = Rec::default();
        h.schedule(600, "step").unwrap();
        h.cancel_schedule("step");
        assert_eq!(h.scheduled, vec![(600, "step".to_string())]);
        assert_eq!(h.cancelled, vec!["step".to_string()]);
        let f = Rec::timer_frame("step");
        assert_eq!(f.str_at(&["t"]), Some(phoecord_core::TIMER_EVENT));
        assert_eq!(f.str_at(&["d", "tag"]), Some("step"));
    }

    #[test]
    fn rec_answers_scripted_rest_and_records_calls() {
        let mut h = Rec::default().with("x", Val::Bool(true)).answer(
            "GET",
            "/users/1",
            200,
            r#"{"id":"1"}"#,
        );
        assert_eq!(h.setting("x"), Some(Val::Bool(true)));
        let ok = h.rest("GET", "/users/1", None).unwrap();
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body, Some(j(r#"{"id":"1"}"#)));
        let missing = h.rest("POST", "/users/2", Some(&j("{}"))).unwrap();
        assert_eq!(missing.status, 404);
        assert_eq!(h.rest_calls.len(), 2);
        assert_eq!(h.rest_calls[1].0, "POST /users/2");
    }
}
