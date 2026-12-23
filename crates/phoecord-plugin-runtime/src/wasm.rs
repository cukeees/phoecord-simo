//! The WASM plugin backend: a [`WasmPlugin`] runs a `wasm32-wasip2` component built against
//! `wit/phoecord.wit` and implements [`Plugin`], so the [`crate::Chain`] treats it like a native one.
//!
//! Each plugin owns one wasmtime `Store` on its own worker thread. [`Plugin::on_event`] borrows
//! the host only for the duration of the call, which a `Store` (all of its data is `'static`) cannot
//! hold without `unsafe`; so the caller and the worker talk over channels instead. The worker sends
//! every `host` import the guest makes to the caller, who answers it with the real [`Host`].

use crate::package::{EventFilter, PackageManifest};
use crate::{StopKind, Stopped};
use phoecord_core::{
    Event, EventKind, FilePart, Host, HostResponse, Layer, Manifest, Plugin, Val, Verdict,
    plugin::API_VERSION,
};
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, ResourceLimiter, Store, Trap, UpdateDeadline};

mod bindings {
    wasmtime::component::bindgen!({
        path: "../../wit",
        world: "plugin",
    });
}
use bindings::phoecord::plugin::host as wit_host;
pub(crate) use bindings::phoecord::plugin::types as wit;

type Error = wasmtime::Error;

/// Deepest `Val` nesting accepted from a guest. Discord payloads are far shallower.
const MAX_DEPTH: usize = 256;

// ---------------------------------------------------------------------------------------------
// `Val` <-> `tree`
// ---------------------------------------------------------------------------------------------

pub(crate) fn val_to_tree(val: &Val) -> wit::Tree {
    fn push(nodes: &mut Vec<wit::Node>, val: &Val) -> u32 {
        let idx = nodes.len() as u32;
        nodes.push(wit::Node::Null);
        let node = match val {
            Val::Null => wit::Node::Null,
            Val::Bool(b) => wit::Node::Bool(*b),
            Val::Int(n) => wit::Node::Int(*n),
            Val::Big(n) => wit::Node::Big(((*n >> 64) as i64, *n as u64)),
            Val::Float(f) => wit::Node::Float(*f),
            Val::Str(s) => wit::Node::String(s.clone()),
            Val::Atom(s) => wit::Node::Atom(s.clone()),
            Val::Bin(b) => wit::Node::Bin(b.clone()),
            Val::Charlist(b) => wit::Node::Charlist(b.clone()),
            Val::List(items) => wit::Node::List(items.iter().map(|v| push(nodes, v)).collect()),
            Val::Tuple(items) => wit::Node::Tuple(items.iter().map(|v| push(nodes, v)).collect()),
            Val::Map(pairs) => wit::Node::Map(
                pairs
                    .iter()
                    .map(|(k, v)| {
                        let k = push(nodes, k);
                        (k, push(nodes, v))
                    })
                    .collect(),
            ),
        };
        nodes[idx as usize] = node;
        idx
    }
    let mut nodes = Vec::new();
    push(&mut nodes, val);
    wit::Tree { nodes }
}

/// Rebuild a [`Val`] from a guest's tree. The arena is untrusted: indices are bounds-checked, every
/// node may be used once (no sharing, so no exponential blow-up) and depth is capped.
pub(crate) fn tree_to_val(tree: &wit::Tree) -> Result<Val, String> {
    struct Walk<'a> {
        nodes: &'a [wit::Node],
        used: Vec<bool>,
    }
    impl Walk<'_> {
        fn take(&mut self, idx: u32, depth: usize) -> Result<Val, String> {
            if depth > MAX_DEPTH {
                return Err("value tree is nested too deeply".into());
            }
            let i = idx as usize;
            let node = self.nodes.get(i).ok_or("value tree index out of range")?;
            if std::mem::replace(&mut self.used[i], true) {
                return Err("value tree node is used twice".into());
            }
            Ok(match node {
                wit::Node::Null => Val::Null,
                wit::Node::Bool(b) => Val::Bool(*b),
                wit::Node::Int(n) => Val::Int(*n),
                wit::Node::Big((hi, lo)) => Val::Big((i128::from(*hi) << 64) | i128::from(*lo)),
                wit::Node::Float(f) => Val::Float(*f),
                wit::Node::String(s) => Val::Str(s.clone()),
                wit::Node::Atom(s) => Val::Atom(s.clone()),
                wit::Node::Bin(b) => Val::Bin(b.clone()),
                wit::Node::Charlist(b) => Val::Charlist(b.clone()),
                wit::Node::List(ids) => Val::List(self.take_all(ids, depth)?),
                wit::Node::Tuple(ids) => Val::Tuple(self.take_all(ids, depth)?),
                wit::Node::Map(pairs) => Val::Map(
                    pairs
                        .iter()
                        .map(|(k, v)| Ok((self.take(*k, depth + 1)?, self.take(*v, depth + 1)?)))
                        .collect::<Result<_, String>>()?,
                ),
            })
        }
        fn take_all(&mut self, ids: &[u32], depth: usize) -> Result<Vec<Val>, String> {
            ids.iter().map(|id| self.take(*id, depth + 1)).collect()
        }
    }
    if tree.nodes.is_empty() {
        return Err("value tree is empty".into());
    }
    let mut walk = Walk {
        nodes: &tree.nodes,
        used: vec![false; tree.nodes.len()],
    };
    walk.take(0, 0)
}

// ---------------------------------------------------------------------------------------------
// Other type conversions
// ---------------------------------------------------------------------------------------------

fn manifest_from_wit(m: wit::Manifest) -> Manifest {
    let mut mf = Manifest::new(m.id, m.name, m.version, m.description);
    mf.authors = m.authors;
    mf.vencord = m.vencord;
    mf.layers = m
        .layers
        .into_iter()
        .map(|l| match l {
            wit::Layer::Network => Layer::Network,
            wit::Layer::Theme => Layer::Theme,
            wit::Layer::Ui => Layer::Ui,
        })
        .collect();
    mf.api = m.api;
    mf
}

/// `None` for an event kind the WIT contract has no case for: a guest never sees it.
fn kind_to_wit(kind: &EventKind) -> Option<wit::EventKind> {
    let rest = |method: &str, route: &str| wit::RestKind {
        method: method.into(),
        route: route.into(),
    };
    Some(match kind {
        EventKind::RestRequest { method, route } => {
            wit::EventKind::RestRequest(rest(method, route))
        }
        EventKind::RestResponse { method, route } => {
            wit::EventKind::RestResponse(rest(method, route))
        }
        EventKind::Dispatch { name } => wit::EventKind::Dispatch((*name).into()),
        EventKind::Send { op } => wit::EventKind::Send(*op),
        EventKind::Ui { name } => wit::EventKind::Ui((*name).into()),
        _ => return None,
    })
}

/// `None` for an event the WIT contract has no case for.
fn event_to_wit(event: &Event<'_>) -> Option<wit::Event> {
    Some(match event {
        Event::RestRequest {
            method,
            route,
            body,
        } => wit::Event::RestRequest(wit::RestRequest {
            method: (*method).into(),
            route: (*route).into(),
            body: body.as_deref().map(val_to_tree),
        }),
        Event::RestResponse {
            method,
            route,
            status,
            body,
        } => wit::Event::RestResponse(wit::RestResponse {
            method: (*method).into(),
            route: (*route).into(),
            status: *status,
            body: val_to_tree(body),
        }),
        Event::Dispatch { name, payload, .. } => wit::Event::Dispatch(wit::Dispatch {
            name: (*name).into(),
            payload: val_to_tree(payload),
        }),
        Event::Send { op, payload } => wit::Event::Send(wit::Send {
            op: *op,
            payload: val_to_tree(payload),
        }),
        Event::Ui(ui) => wit::Event::Ui(wit::UiEvent {
            name: ui.name().into(),
            payload: val_to_tree(&ui.to_val()),
        }),
        _ => return None,
    })
}

/// Takes the user's session secrets out of `event` ([`crate::secrets`]).
fn hide_secrets(event: &mut wit::Event) -> Vec<wit::Node> {
    let tree = match event {
        wit::Event::RestRequest(r) => r.body.as_mut(),
        wit::Event::RestResponse(r) => Some(&mut r.body),
        wit::Event::Dispatch(d) => Some(&mut d.payload),
        wit::Event::Send(s) => Some(&mut s.payload),
        wit::Event::Ui(_) => None,
    };
    tree.map(crate::secrets::hide).unwrap_or_default()
}

/// What a guest's [`wit::Outcome`] means, with its trees already decoded.
struct Decoded {
    verdict: Verdict,
    payload: Option<Val>,
    extra: Vec<Val>,
}

fn decode_outcome(o: wit::Outcome) -> Result<Decoded, String> {
    let verdict = match o.verdict {
        wit::Verdict::Pass => Verdict::Pass,
        wit::Verdict::Changed => Verdict::Changed,
        wit::Verdict::Drop => Verdict::Drop,
        wit::Verdict::Reply(r) => Verdict::Reply {
            status: r.status,
            body: r.body.as_ref().map(tree_to_val).transpose()?,
        },
    };
    Ok(Decoded {
        verdict,
        payload: o.payload.as_ref().map(tree_to_val).transpose()?,
        extra: o.extra.iter().map(tree_to_val).collect::<Result<_, _>>()?,
    })
}

// ---------------------------------------------------------------------------------------------
// The worker thread and its messages
// ---------------------------------------------------------------------------------------------

/// A `host` import the guest made, with its arguments decoded.
enum HostCall {
    Setting(String),
    KvGet(String),
    KvSet(String, Val),
    SelfId,
    Notify(String, String),
    Log(String),
    EmitSend(i64, Val),
    GuildEmojis(u64),
    ChannelGuild(u64),
    Fetch(String, String, Option<Val>),
    FetchWith(String, String, Vec<(String, String)>, Option<Val>),
    Rest(String, String, Option<Val>),
    RestFiles(String, String, Option<Val>, Vec<FilePart>),
    EmitDispatch(Val),
    PluginEnabled(String),
    SetPluginEnabled(String, bool),
    AppendData(String, String),
    T(String, Vec<(String, String)>),
    Schedule(u64, String),
    CancelSchedule(String),
    RequestQuery,
}

enum HostReply {
    Val(Option<Val>),
    Unit,
    Id(Option<u64>),
    Ids(Vec<u64>),
    Response(Result<HostResponse, String>),
    Flag(Option<bool>),
    Done(Result<(), String>),
    Text(String),
    MaybeText(Option<String>),
}

/// Caller to worker.
enum Down {
    Job(Box<Job>),
    Reply(HostReply),
}

/// Worker to caller.
enum Up {
    Host(HostCall),
    /// The outcome and how long the guest itself ran (host calls excluded).
    Done(Result<wit::Outcome, Fault>, Duration),
}

struct Job {
    kind: wit::EventKind,
    event: wit::Event,
}

/// Most table elements (function pointers) a guest may have in all its tables.
const MAX_TABLE_ELEMENTS: usize = 1 << 20;

/// What a guest may take of the host's memory: all its linear memories together, and all its
/// tables together (a component can declare many of each). Past a limit the guest traps.
struct Limits {
    memory: usize,
    memory_used: usize,
    elements_used: usize,
}

impl Limits {
    fn new(memory: usize) -> Limits {
        Limits {
            memory,
            memory_used: 0,
            elements_used: 0,
        }
    }
}

impl ResourceLimiter for Limits {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _: Option<usize>,
    ) -> Result<bool, Error> {
        let used = self
            .memory_used
            .saturating_add(desired.saturating_sub(current));
        if used > self.memory {
            return Err(Error::msg(format!(
                "over the limit of {} bytes of memory",
                self.memory
            )));
        }
        self.memory_used = used;
        Ok(true)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        _: Option<usize>,
    ) -> Result<bool, Error> {
        let used = self
            .elements_used
            .saturating_add(desired.saturating_sub(current));
        if used > MAX_TABLE_ELEMENTS {
            return Err(Error::msg(format!(
                "over the limit of {MAX_TABLE_ELEMENTS} table elements"
            )));
        }
        self.elements_used = used;
        Ok(true)
    }
}

/// The data of one plugin's `Store`.
struct State {
    up: Sender<Up>,
    down: Receiver<Down>,
    limits: Limits,
    /// When the current job started, and how long it has spent waiting for the host since.
    started: Instant,
    host_wait: Duration,
    /// The hard ceiling: past this the guest is interrupted.
    hard_timeout: Duration,
    rights: Vec<Right>,
    /// Rights a call was refused for, so each is logged once.
    refused: Vec<Right>,
    /// Whether there is a caller to answer host calls: not while the guest is instantiated and
    /// asked for its manifest, where waiting for an answer would never end.
    serving: bool,
    /// The guest called the host before `serving`; said once at its first event.
    called_early: bool,
    /// The last line it logged before `serving`: where it panicked, if it does not start.
    early_log: Option<String>,
}

/// What a host call answers while the plugin starts, and the log line about it.
const TOO_EARLY: &str = "the host answers no calls while the plugin starts (its `new` and `manifest`): call it from `on_event`";

impl State {
    /// Ask the caller to run a host call and wait for its answer.
    fn call(&mut self, call: HostCall) -> Result<HostReply, String> {
        const GONE: &str = "the host went away";
        if !self.serving {
            self.called_early = true;
            return Err(TOO_EARLY.into());
        }
        let asked = Instant::now();
        self.up.send(Up::Host(call)).map_err(|_| GONE)?;
        let reply = self.down.recv();
        // Time the host spends answering is not the guest's.
        self.host_wait += asked.elapsed();
        match reply {
            Ok(Down::Reply(r)) => Ok(r),
            _ => Err(GONE.into()),
        }
    }

    /// Check a right. A refusal is an error for the guest and a log line (once per right).
    fn allow(&mut self, right: Right) -> Result<(), String> {
        if self.rights.contains(&right) {
            return Ok(());
        }
        let msg = format!(
            "this plugin has no `{}` right (add it to `rights` in plugin.toml)",
            right.name()
        );
        if self.serving && !self.refused.contains(&right) {
            self.refused.push(right);
            let _ = self.call_unit(HostCall::Log(msg.clone()));
        }
        Err(msg)
    }

    fn call_val(&mut self, call: HostCall) -> Option<Val> {
        match self.call(call) {
            Ok(HostReply::Val(v)) => v,
            _ => None,
        }
    }

    fn call_unit(&mut self, call: HostCall) -> Result<(), String> {
        self.call(call).map(|_| ())
    }

    /// A call whose answer is the host's own `Result`.
    fn call_done(&mut self, call: HostCall) -> Result<(), String> {
        match self.call(call)? {
            HostReply::Done(r) => r,
            _ => Err("unexpected host reply".into()),
        }
    }

    fn call_response(&mut self, call: HostCall) -> Result<wit::HostResponse, String> {
        match self.call(call)? {
            HostReply::Response(r) => r.map(|r| wit::HostResponse {
                status: r.status,
                body: r.body.as_ref().map(val_to_tree),
                text: r.text,
                headers: r.headers,
                bytes: r.bytes,
            }),
            _ => Err("unexpected host reply".into()),
        }
    }
}

impl wit::Host for State {}

impl wit_host::Host for State {
    fn setting(&mut self, key: String) -> Option<wit::Tree> {
        self.call_val(HostCall::Setting(key))
            .as_ref()
            .map(val_to_tree)
    }
    fn kv_get(&mut self, key: String) -> Result<Option<wit::Tree>, String> {
        self.allow(Right::Kv)?;
        match self.call(HostCall::KvGet(key))? {
            HostReply::Val(v) => Ok(v.as_ref().map(val_to_tree)),
            _ => Err("unexpected host reply".into()),
        }
    }
    fn kv_set(&mut self, key: String, value: wit::Tree) -> Result<(), String> {
        self.allow(Right::Kv)?;
        self.call_unit(HostCall::KvSet(key, tree_to_val(&value)?))
    }
    fn self_id(&mut self) -> Option<u64> {
        match self.call(HostCall::SelfId) {
            Ok(HostReply::Id(id)) => id,
            _ => None,
        }
    }
    fn notify(&mut self, title: String, body: String) -> Result<(), String> {
        self.allow(Right::Notify)?;
        self.call_unit(HostCall::Notify(title, body))
    }
    fn log(&mut self, message: String) {
        if !self.serving {
            self.early_log = Some(message.clone());
        }
        let _ = self.call_unit(HostCall::Log(message));
    }
    fn emit_send(&mut self, op: i64, payload: wit::Tree) -> Result<(), String> {
        self.allow(Right::EmitSend)?;
        self.call_unit(HostCall::EmitSend(op, tree_to_val(&payload)?))
    }
    fn guild_emojis(&mut self, guild_id: u64) -> Result<Vec<u64>, String> {
        self.allow(Right::Guilds)?;
        match self.call(HostCall::GuildEmojis(guild_id))? {
            HostReply::Ids(ids) => Ok(ids),
            _ => Ok(Vec::new()),
        }
    }
    fn channel_guild(&mut self, channel_id: u64) -> Result<Option<u64>, String> {
        self.allow(Right::Guilds)?;
        match self.call(HostCall::ChannelGuild(channel_id))? {
            HostReply::Id(id) => Ok(id),
            _ => Ok(None),
        }
    }
    fn fetch(
        &mut self,
        method: String,
        url: String,
        body: Option<wit::Tree>,
    ) -> Result<wit::HostResponse, String> {
        self.allow(Right::Fetch)?;
        let body = body.as_ref().map(tree_to_val).transpose()?;
        self.call_response(HostCall::Fetch(method, url, body))
    }
    fn rest(
        &mut self,
        method: String,
        route: String,
        body: Option<wit::Tree>,
    ) -> Result<wit::HostResponse, String> {
        self.allow(Right::Rest)?;
        let body = body.as_ref().map(tree_to_val).transpose()?;
        self.call_response(HostCall::Rest(method, route, body))
    }
    fn rest_files(
        &mut self,
        method: String,
        route: String,
        payload: Option<wit::Tree>,
        files: Vec<wit::FilePart>,
    ) -> Result<wit::HostResponse, String> {
        self.allow(Right::Rest)?;
        let payload = payload.as_ref().map(tree_to_val).transpose()?;
        let files = files
            .into_iter()
            .map(|f| FilePart {
                filename: f.filename,
                content_type: f.content_type,
                data: f.data,
            })
            .collect();
        self.call_response(HostCall::RestFiles(method, route, payload, files))
    }
    fn emit_dispatch(&mut self, payload: wit::Tree) -> Result<(), String> {
        self.allow(Right::EmitDispatch)?;
        self.call_done(HostCall::EmitDispatch(tree_to_val(&payload)?))
    }
    fn plugin_enabled(&mut self, id: String) -> Result<Option<bool>, String> {
        self.allow(Right::Plugins)?;
        match self.call(HostCall::PluginEnabled(id))? {
            HostReply::Flag(on) => Ok(on),
            _ => Err("unexpected host reply".into()),
        }
    }
    fn set_plugin_enabled(&mut self, id: String, on: bool) -> Result<(), String> {
        self.allow(Right::Plugins)?;
        self.call_done(HostCall::SetPluginEnabled(id, on))
    }
    fn append_data(&mut self, file: String, line: String) -> Result<(), String> {
        self.allow(Right::Data)?;
        self.call_done(HostCall::AppendData(file, line))
    }
    fn t(&mut self, key: String, args: Vec<(String, String)>) -> String {
        // No right needed: a plugin may always read its own strings. On a host failure the key
        // is the answer, the same as for a missing translation.
        match self.call(HostCall::T(key.clone(), args)) {
            Ok(HostReply::Text(text)) => text,
            _ => key,
        }
    }
    fn schedule(&mut self, after_ms: u64, tag: String) -> Result<(), String> {
        // No right needed: a timer only ever wakes this plugin, and only for events it lets in.
        self.call_done(HostCall::Schedule(after_ms, tag))
    }
    fn cancel_schedule(&mut self, tag: String) {
        let _ = self.call_unit(HostCall::CancelSchedule(tag));
    }
    fn request_query(&mut self) -> Option<String> {
        // No right needed: it is part of the event the plugin is already handling.
        match self.call(HostCall::RequestQuery) {
            Ok(HostReply::MaybeText(q)) => q,
            _ => None,
        }
    }
    fn fetch_with(
        &mut self,
        method: String,
        url: String,
        headers: Vec<(String, String)>,
        body: Option<wit::Tree>,
    ) -> Result<wit::HostResponse, String> {
        self.allow(Right::Fetch)?;
        let body = body.as_ref().map(tree_to_val).transpose()?;
        self.call_response(HostCall::FetchWith(method, url, headers, body))
    }
}

/// What every guest's `HashMap` and `HashSet` are seeded with: the same in every run, so it is no
/// source of randomness and nothing secret may come from it.
const HASH_SEED: (u64, u64) = (0x70_686f_6563_6f72, 0x6420_706c_7567_696e);

/// `wasi:random/insecure-seed`, the one WASI call a guest gets: without it the first `HashMap` of
/// a Rust plugin would stop it. The component names the version of WASI it was built for.
fn define_hash_seed(linker: &mut Linker<State>, component: &Component) -> Result<(), Error> {
    let ty = component.component_type();
    for (name, _) in ty.imports(component.engine()) {
        if name.starts_with("wasi:random/insecure-seed@0.2.") {
            linker
                .instance(name)?
                .func_wrap("insecure-seed", |_, ()| Ok((HASH_SEED,)))?;
        }
    }
    Ok(())
}

/// The [`Stopped`] of an error the guest's call ended with.
fn stopped_by(e: &Error) -> Stopped {
    let cause = e.root_cause().to_string();
    let kind = if matches!(e.downcast_ref::<Trap>(), Some(Trap::Interrupt)) {
        StopKind::Endless
    } else if ["forcing trap when growing", "over the limit of"]
        .iter()
        .any(|limit| cause.starts_with(limit))
    {
        StopKind::Memory
    } else {
        StopKind::Trap
    };
    Stopped {
        kind,
        detail: cause.lines().next().unwrap_or_default().to_string(),
    }
}

/// Why a job has no outcome: what the user is told, and the whole text for the log.
struct Fault {
    stopped: Stopped,
    log: String,
}

impl Fault {
    fn new(kind: StopKind, why: String) -> Fault {
        Fault {
            stopped: Stopped {
                kind,
                detail: why.clone(),
            },
            log: why,
        }
    }
}

/// Start the clock for one guest call.
fn begin_job(store: &mut Store<State>) {
    let s = store.data_mut();
    s.started = Instant::now();
    s.host_wait = Duration::ZERO;
    store.set_epoch_deadline(1);
}

/// Answer one host call with the real [`Host`].
fn serve(host: &mut dyn Host, call: HostCall) -> HostReply {
    match call {
        HostCall::Setting(k) => HostReply::Val(host.setting(&k)),
        HostCall::KvGet(k) => HostReply::Val(host.kv_get(&k)),
        HostCall::KvSet(k, v) => {
            host.kv_set(&k, v);
            HostReply::Unit
        }
        HostCall::SelfId => HostReply::Id(host.self_id()),
        HostCall::Notify(t, b) => {
            host.notify(&t, &b);
            HostReply::Unit
        }
        HostCall::Log(m) => {
            host.log(&m);
            HostReply::Unit
        }
        HostCall::EmitSend(op, p) => {
            host.emit_send(op, p);
            HostReply::Unit
        }
        HostCall::GuildEmojis(g) => HostReply::Ids(host.guild_emojis(g)),
        HostCall::ChannelGuild(c) => HostReply::Id(host.channel_guild(c)),
        HostCall::Fetch(m, u, b) => HostReply::Response(host.fetch(&m, &u, b.as_ref())),
        HostCall::FetchWith(m, u, h, b) => {
            let h: Vec<(&str, &str)> = h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            HostReply::Response(host.fetch_with(&m, &u, &h, b.as_ref()))
        }
        HostCall::Rest(m, r, b) => HostReply::Response(host.rest(&m, &r, b.as_ref())),
        HostCall::RestFiles(m, r, p, f) => {
            HostReply::Response(host.rest_files(&m, &r, p.as_ref(), &f))
        }
        HostCall::EmitDispatch(p) => {
            host.emit_dispatch(p);
            HostReply::Done(Ok(()))
        }
        HostCall::PluginEnabled(id) => HostReply::Flag(host.plugin_enabled(&id)),
        HostCall::SetPluginEnabled(id, on) => HostReply::Done(host.set_plugin_enabled(&id, on)),
        HostCall::AppendData(f, l) => HostReply::Done(host.append_data(&f, &l)),
        HostCall::T(key, args) => {
            let args: Vec<(&str, &str)> =
                args.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            HostReply::Text(host.t(&key, &args))
        }
        HostCall::Schedule(after_ms, tag) => HostReply::Done(host.schedule(after_ms, &tag)),
        HostCall::CancelSchedule(tag) => {
            host.cancel_schedule(&tag);
            HostReply::Unit
        }
        HostCall::RequestQuery => HostReply::MaybeText(host.request_query()),
    }
}

// ---------------------------------------------------------------------------------------------
// Runtime and plugin
// ---------------------------------------------------------------------------------------------

/// Limits applied to every WASM plugin.
#[derive(Clone, Copy, Debug)]
pub struct WasmLimits {
    /// Soft limit: time one event may take in the guest (time spent in host calls does not count).
    /// An event that takes longer is an *overrun*: it is logged with the measured time and counts
    /// as a strike (see `max_overruns`), but the event is still answered. Measured as wall time,
    /// so a loaded machine can inflate it; that is why one overrun is not fatal.
    pub event_timeout: Duration,
    /// Hard ceiling: a guest still running after this long is interrupted and disabled at once
    /// (an endless loop). Enforced with epoch interruption, accurate to about a millisecond.
    pub hard_timeout: Duration,
    /// Overruns within `overrun_window` that disable the plugin.
    pub max_overruns: usize,
    /// How far back overruns count.
    pub overrun_window: Duration,
    /// Most linear memory a guest may grow to, in bytes, all its memories together.
    pub memory: usize,
}

impl Default for WasmLimits {
    fn default() -> Self {
        WasmLimits {
            event_timeout: Duration::from_millis(50),
            hard_timeout: Duration::from_secs(1),
            max_overruns: 3,
            overrun_window: Duration::from_secs(60),
            memory: 32 << 20,
        }
    }
}

/// How often the engine's epoch advances while a guest runs. The event timeout is checked on every
/// tick.
const TICK: Duration = Duration::from_millis(1);

/// What the epoch clock follows: it ticks only while a guest runs, so a PhoeCord without WASM
/// packages (or with ones that have nothing to do) does not wake up a thousand times a second.
#[derive(Default)]
struct Clock {
    state: Mutex<ClockState>,
    changed: Condvar,
}

#[derive(Default)]
struct ClockState {
    /// Guests running now.
    running: usize,
    stop: bool,
    ticks: u64,
}

impl Clock {
    /// Keeps the clock ticking until the guard is dropped.
    fn run(self: &Arc<Self>) -> Running {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.running += 1;
        let first = s.running == 1;
        drop(s);
        if first {
            self.changed.notify_one();
        }
        Running(self.clone())
    }

    fn stop(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stop = true;
        self.changed.notify_one();
    }

    /// The clock's thread: one `tick` every [`TICK`] while a guest runs.
    fn drive(&self, tick: impl Fn()) {
        loop {
            let mut s = self
                .changed
                .wait_while(
                    self.state.lock().unwrap_or_else(PoisonError::into_inner),
                    |s| s.running == 0 && !s.stop,
                )
                .unwrap_or_else(PoisonError::into_inner);
            if s.stop {
                return;
            }
            s.ticks += 1;
            drop(s);
            std::thread::sleep(TICK);
            tick();
        }
    }
}

/// A guest is running (see [`Clock::run`]).
struct Running(Arc<Clock>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .running -= 1;
    }
}

/// One wasmtime engine shared by all WASM plugins, and the clock that drives epoch interruption.
pub struct WasmRuntime {
    engine: Engine,
    limits: WasmLimits,
    clock: Arc<Clock>,
}

impl WasmRuntime {
    pub fn new() -> Result<Arc<WasmRuntime>, Error> {
        Self::with_limits(WasmLimits::default())
    }

    pub fn with_limits(limits: WasmLimits) -> Result<Arc<WasmRuntime>, Error> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config)?;
        let clock = Arc::new(Clock::default());
        {
            let (engine, clock) = (engine.clone(), clock.clone());
            std::thread::Builder::new()
                .name("phoecord-wasm-clock".into())
                .spawn(move || clock.drive(|| engine.increment_epoch()))?;
        }
        Ok(Arc::new(WasmRuntime {
            engine,
            limits,
            clock,
        }))
    }

    pub fn limits(&self) -> WasmLimits {
        self.limits
    }
}

impl Drop for WasmRuntime {
    fn drop(&mut self) {
        self.clock.stop();
    }
}

struct Worker {
    down: Option<Sender<Down>>,
    up: Receiver<Up>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing the channel ends the worker's loop.
        self.down = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Worker {
    fn send(&self, msg: Down) -> Result<(), String> {
        self.down
            .as_ref()
            .and_then(|d| d.send(msg).ok())
            .ok_or_else(|| "the plugin worker is gone".to_string())
    }
}

/// A group of `Host` methods a plugin must be granted in its `plugin.toml` (`rights = [...]`).
/// `setting`, `self_id` and `log` need no right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Right {
    /// `kv_get`, `kv_set`.
    Kv,
    /// `notify`.
    Notify,
    /// `emit_send`.
    EmitSend,
    /// `guild_emojis`, `channel_guild`.
    Guilds,
    /// `fetch`, `fetch_with`.
    Fetch,
    /// `rest`.
    Rest,
    /// `emit_dispatch`.
    EmitDispatch,
    /// `plugin_enabled`, `set_plugin_enabled`: reading and toggling other plugins.
    Plugins,
    /// `append_data`.
    Data,
}

impl Right {
    pub const ALL: [Right; 9] = [
        Right::Kv,
        Right::Notify,
        Right::EmitSend,
        Right::Guilds,
        Right::Fetch,
        Right::Rest,
        Right::EmitDispatch,
        Right::Plugins,
        Right::Data,
    ];

    /// The name used in `plugin.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Right::Kv => "kv",
            Right::Notify => "notify",
            Right::EmitSend => "emit_send",
            Right::Guilds => "guilds",
            Right::Fetch => "fetch",
            Right::Rest => "rest",
            Right::EmitDispatch => "emit_dispatch",
            Right::Plugins => "plugins",
            Right::Data => "data",
        }
    }

    pub fn parse(name: &str) -> Option<Right> {
        Right::ALL.into_iter().find(|r| r.name() == name)
    }
}

/// What a plugin is allowed and expected to be, beyond the component itself.
#[derive(Clone, Debug)]
pub struct Setup {
    /// Overrides the guest's own manifest (a package's `plugin.toml` wins).
    pub manifest: Option<Manifest>,
    /// Events delivered to the plugin; the rest never reach it.
    pub events: EventFilter,
    /// `Host` methods the plugin may call.
    pub rights: Vec<Right>,
}

impl Default for Setup {
    /// The guest's own manifest, every event and every right.
    fn default() -> Self {
        Setup {
            manifest: None,
            events: EventFilter::all(),
            rights: Right::ALL.to_vec(),
        }
    }
}

impl Setup {
    pub fn from_package(package: PackageManifest) -> Result<Setup, String> {
        let rights = package
            .rights
            .iter()
            .map(|name| {
                Right::parse(name).ok_or_else(|| {
                    let known: Vec<_> = Right::ALL.iter().map(|r| r.name()).collect();
                    format!("unknown right {name:?} (known: {})", known.join(", "))
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Setup {
            manifest: Some(package.manifest),
            events: package.events,
            rights,
        })
    }
}

/// A plugin that is a WASM component.
pub struct WasmPlugin {
    /// Keeps the epoch clock's thread for as long as the plugin lives.
    _runtime: Arc<WasmRuntime>,
    manifest: Manifest,
    events: EventFilter,
    worker: Mutex<Worker>,
    /// Set once a fault switched the plugin off.
    stopped: OnceLock<Stopped>,
    limits: WasmLimits,
    /// When recent overruns happened.
    overruns: Mutex<VecDeque<Instant>>,
}

impl WasmPlugin {
    /// [`WasmPlugin::new`] with the guest's own manifest and every event.
    pub fn from_bytes(runtime: &Arc<WasmRuntime>, wasm: &[u8]) -> Result<WasmPlugin, Error> {
        WasmPlugin::new(runtime, wasm, Setup::default())
    }

    /// Compile `wasm` (a component) and start its worker.
    pub fn new(runtime: &Arc<WasmRuntime>, wasm: &[u8], setup: Setup) -> Result<WasmPlugin, Error> {
        let component = Component::new(&runtime.engine, wasm)?;
        let mut linker: Linker<State> = Linker::new(&runtime.engine);
        // The guest links `std`, which imports WASI. No WASI is provided but the seed of `std`'s
        // hash maps ([`define_hash_seed`]): any other call traps. These
        // stubs go in first and the real `host` interface shadows its own entry.
        linker.allow_shadowing(true);
        linker.define_unknown_imports_as_traps(&component)?;
        define_hash_seed(&mut linker, &component)?;
        wit_host::add_to_linker::<State, HasSelf<State>>(&mut linker, |s| s)?;
        // A component built against another WIT (a package for PhoeCord 0.5 or earlier, before
        // the v1 freeze added the `ui` event) fails these type checks.
        let pre = linker
            .instantiate_pre(&component)
            .and_then(bindings::PluginPre::new)
            .map_err(|e| {
                e.context(
                    "the plugin was not built against Plugin API v1 (wit/phoecord.wit); rebuild it with the current phoecord-plugin-sdk",
                )
            })?;
        let engine = runtime.engine.clone();
        let clock = runtime.clock.clone();
        let limits = runtime.limits;
        let rights = setup.rights.clone();

        let (down_tx, down_rx) = channel();
        let (up_tx, up_rx) = channel();
        let (ready_tx, ready_rx) = channel::<Result<wit::Manifest, String>>();
        let thread = std::thread::Builder::new()
            .name("phoecord-wasm".into())
            .spawn(move || {
                let mut store = Store::new(
                    &engine,
                    State {
                        up: up_tx,
                        down: down_rx,
                        limits: Limits::new(limits.memory),
                        started: Instant::now(),
                        host_wait: Duration::ZERO,
                        hard_timeout: limits.hard_timeout,
                        rights,
                        refused: Vec::new(),
                        serving: false,
                        called_early: false,
                        early_log: None,
                    },
                );
                store.limiter(|s| &mut s.limits);
                // Runs on every epoch tick the guest is executing through: trap once the guest
                // itself has used up its hard ceiling.
                store.epoch_deadline_callback(|ctx| {
                    let s = ctx.data();
                    if s.started.elapsed().saturating_sub(s.host_wait) > s.hard_timeout {
                        Err(Trap::Interrupt.into())
                    } else {
                        Ok(UpdateDeadline::Continue(1))
                    }
                });
                let running = clock.run();
                begin_job(&mut store);
                let instance = match pre.instantiate(&mut store) {
                    Ok(i) => i,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("{e:#}")));
                        return;
                    }
                };
                begin_job(&mut store);
                match instance.call_manifest(&mut store) {
                    Ok(m) => {
                        let _ = ready_tx.send(Ok(m));
                    }
                    Err(e) => {
                        let said = store.data_mut().early_log.take();
                        let said = said.map(|s| format!("{s}: ")).unwrap_or_default();
                        let _ = ready_tx.send(Err(format!("{said}{e:#}")));
                        return;
                    }
                }
                drop(running);
                store.data_mut().serving = true;
                while let Ok(Down::Job(job)) = store.data().down.recv() {
                    let running = clock.run();
                    begin_job(&mut store);
                    if std::mem::take(&mut store.data_mut().called_early) {
                        let _ = store.data_mut().call_unit(HostCall::Log(TOO_EARLY.into()));
                    }
                    let result = instance
                        .call_wants(&mut store, &job.kind)
                        .and_then(|wanted| {
                            if wanted {
                                instance.call_on_event(&mut store, &job.event)
                            } else {
                                Ok(wit::Outcome {
                                    verdict: wit::Verdict::Pass,
                                    payload: None,
                                    extra: Vec::new(),
                                })
                            }
                        })
                        .map_err(|e| Fault {
                            stopped: stopped_by(&e),
                            log: format!("{e:#}"),
                        });
                    drop(running);
                    let failed = result.is_err();
                    let s = store.data();
                    let guest_time = s.started.elapsed().saturating_sub(s.host_wait);
                    if s.up.send(Up::Done(result, guest_time)).is_err() || failed {
                        break;
                    }
                }
            })?;
        let guest_manifest = match ready_rx.recv() {
            Ok(Ok(m)) => manifest_from_wit(m),
            Ok(Err(e)) => return Err(Error::msg(e)),
            Err(_) => return Err(Error::msg("the plugin worker failed to start")),
        };
        let manifest = setup.manifest.unwrap_or(guest_manifest);
        if manifest.api != API_VERSION {
            return Err(Error::msg(format!(
                "plugin {} targets Plugin API v{}, this host speaks v{API_VERSION}",
                manifest.id, manifest.api
            )));
        }
        Ok(WasmPlugin {
            _runtime: runtime.clone(),
            manifest,
            events: setup.events,
            worker: Mutex::new(Worker {
                down: Some(down_tx),
                up: up_rx,
                thread: Some(thread),
            }),
            stopped: OnceLock::new(),
            limits,
            overruns: Mutex::new(VecDeque::new()),
        })
    }

    /// Whether a fault (trap, limit, bad answer) switched this plugin off.
    pub fn is_disabled(&self) -> bool {
        self.stopped.get().is_some()
    }

    /// Why it is switched off, if it is.
    pub fn stopped(&self) -> Option<Stopped> {
        self.stopped.get().cloned()
    }

    /// Send one job to the worker and serve its host calls until it answers.
    fn run_job(&self, host: &mut dyn Host, job: Job) -> Result<wit::Outcome, Fault> {
        let (outcome, guest_time) = self.run_timed(host, job)?;
        if guest_time > self.limits.event_timeout {
            self.overrun(host, guest_time)
                .map_err(|why| Fault::new(StopKind::Slow, why))?;
        }
        Ok(outcome)
    }

    /// Count an overrun; `Err` once there are too many in the window.
    fn overrun(&self, host: &mut dyn Host, took: Duration) -> Result<(), String> {
        let now = Instant::now();
        let mut recent = self.overruns.lock().unwrap();
        while recent
            .front()
            .is_some_and(|t| now.duration_since(*t) > self.limits.overrun_window)
        {
            recent.pop_front();
        }
        recent.push_back(now);
        let (n, max) = (recent.len(), self.limits.max_overruns);
        host.log(&format!(
            "plugin {} took {:.1?} for one event (limit {:.1?}), overrun {n} of {max}",
            self.manifest.id, took, self.limits.event_timeout
        ));
        if n >= max {
            Err(format!(
                "{n} overruns within {:.0?} (limit {:.1?} per event)",
                self.limits.overrun_window, self.limits.event_timeout
            ))
        } else {
            Ok(())
        }
    }

    fn run_timed(&self, host: &mut dyn Host, job: Job) -> Result<(wit::Outcome, Duration), Fault> {
        let gone = |why: String| Fault::new(StopKind::Trap, why);
        let worker = self
            .worker
            .lock()
            .map_err(|_| gone("worker lock poisoned".to_string()))?;
        worker.send(Down::Job(Box::new(job))).map_err(gone)?;
        loop {
            match worker.up.recv() {
                Ok(Up::Host(call)) => worker.send(Down::Reply(serve(host, call))).map_err(gone)?,
                Ok(Up::Done(result, took)) => return result.map(|o| (o, took)),
                Err(_) => return Err(gone("the plugin worker is gone".into())),
            }
        }
    }

    fn disable(&self, host: &mut dyn Host, fault: Fault) {
        let _ = self.stopped.set(fault.stopped);
        host.log(&format!(
            "plugin {} is disabled until restart: {}",
            self.manifest.id, fault.log
        ));
    }
}

impl Plugin for WasmPlugin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        !self.is_disabled() && self.events.matches(event)
    }

    fn wants_gateway(&self) -> bool {
        !self.is_disabled() && self.events.wants_gateway()
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if self.is_disabled() {
            return Verdict::Pass;
        }
        let kind = event.kind();
        if !self.events.matches(&kind) {
            return Verdict::Pass;
        }
        let (Some(kind), Some(mut wit_event)) = (kind_to_wit(&kind), event_to_wit(&event)) else {
            return Verdict::Pass;
        };
        let hidden = hide_secrets(&mut wit_event);
        let job = Job {
            kind,
            event: wit_event,
        };
        let answer = self.run_job(host, job).map(|mut outcome| {
            if let Some(payload) = &mut outcome.payload {
                crate::secrets::restore(payload, &hidden);
            }
            outcome
        });
        let decoded = match answer
            .and_then(|o| decode_outcome(o).map_err(|why| Fault::new(StopKind::BadAnswer, why)))
        {
            Ok(d) => d,
            Err(fault) => {
                self.disable(host, fault);
                return Verdict::Pass;
            }
        };
        let changed = matches!(decoded.verdict, Verdict::Changed);
        match event {
            Event::RestRequest {
                body: Some(body), ..
            } => {
                if let (true, Some(new)) = (changed, decoded.payload) {
                    *body = new;
                }
            }
            Event::Dispatch { payload, extra, .. } => {
                if let (true, Some(new)) = (changed, decoded.payload) {
                    *payload = new;
                }
                extra.extend(decoded.extra);
            }
            Event::RestResponse { body, .. } | Event::Send { payload: body, .. } => {
                if let (true, Some(new)) = (changed, decoded.payload) {
                    *body = new;
                }
            }
            _ => {}
        }
        decoded.verdict
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_roundtrip_keeps_every_variant() {
        let v = Val::Map(vec![
            (
                Val::Str("a".into()),
                Val::List(vec![Val::Int(-1), Val::Null]),
            ),
            (
                Val::Atom("b".into()),
                Val::Tuple(vec![Val::Bool(true), Val::Float(1.5)]),
            ),
            (Val::Int(7), Val::Big(-(1i128 << 100) - 5)),
            (Val::Bin(vec![1, 2]), Val::Charlist(vec![104, 105])),
        ]);
        assert_eq!(tree_to_val(&val_to_tree(&v)).unwrap(), v);
    }

    /// Instantiates the module `wat` under a 32 MiB limit.
    fn instantiate(wat: &str) -> Result<(), String> {
        let engine = Engine::default();
        let module = wasmtime::Module::new(&engine, wat).map_err(|e| format!("{e:#}"))?;
        let mut store = Store::new(&engine, Limits::new(32 << 20));
        store.limiter(|l| l);
        wasmtime::Instance::new(&mut store, &module, &[])
            .map(drop)
            .map_err(|e| format!("{e:#}"))
    }

    #[test]
    fn the_memory_limit_is_for_all_memories_and_tables_together() {
        // 20 MiB is 320 pages.
        assert_eq!(instantiate("(module (memory 320))"), Ok(()));
        let two = instantiate("(module (memory 320) (memory 320))").unwrap_err();
        assert!(two.contains("bytes of memory"), "{two}");
        assert_eq!(instantiate("(module (table 1000 funcref))"), Ok(()));
        let table = instantiate("(module (table 5000000 funcref))").unwrap_err();
        assert!(table.contains("table elements"), "{table}");
    }

    /// The clock used to tick a thousand times a second for the life of the process, WASM plugins
    /// or not: 2.4 s of CPU in the first 12 minutes of a real proxy without one.
    #[test]
    fn the_clock_ticks_only_while_a_guest_runs() {
        let ticks = |rt: &WasmRuntime| rt.clock.state.lock().unwrap().ticks;
        let rt = WasmRuntime::new().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(ticks(&rt), 0, "nothing runs");
        let running = rt.clock.run();
        let started = Instant::now();
        while ticks(&rt) < 5 {
            assert!(started.elapsed() < Duration::from_secs(10), "no ticks");
            std::thread::sleep(TICK);
        }
        drop(running);
        std::thread::sleep(Duration::from_millis(100));
        let after = ticks(&rt);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(ticks(&rt), after, "nothing runs any more");
    }

    #[test]
    fn hostile_trees_are_rejected() {
        let empty = wit::Tree { nodes: vec![] };
        assert!(tree_to_val(&empty).is_err());
        let out_of_range = wit::Tree {
            nodes: vec![wit::Node::List(vec![5])],
        };
        assert!(tree_to_val(&out_of_range).is_err());
        let shared = wit::Tree {
            nodes: vec![wit::Node::List(vec![1, 1]), wit::Node::Null],
        };
        assert!(tree_to_val(&shared).is_err());
        let cycle = wit::Tree {
            nodes: vec![wit::Node::List(vec![0])],
        };
        assert!(tree_to_val(&cycle).is_err());
        let deep = wit::Tree {
            nodes: (0..1000)
                .map(|i| wit::Node::List(vec![i + 1]))
                .chain([wit::Node::Null])
                .collect(),
        };
        assert!(tree_to_val(&deep).is_err());
    }
}
