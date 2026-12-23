//! Makes what the [`Ladder`] wants so: runs its checks, keeps Flow running or stopped, switches
//! the way of Discord's connections, writes the status and the memory. One task for the proxy's
//! life; with the mode off it only waits for the config to change.

use super::check::{How, Net, part_name};
use super::dns::Doh;
use super::flow::{self, Client, Failure, Neighbours, Pipe};
use super::ladder::{Ask, Found, Ladder, Want};
use super::memory::Memory;
use super::report::{Report, step_name};
use super::{Active, network, set_active, shape};
use crate::{Proxy, bypass_voice};
use phoecord_bypass::{
    DNS_STEP, MEMORY_FILE, Part, Phase, STATUS_FILE, STATUS_STALE_SECS, Settings, Status, Step,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

const TICK: Duration = Duration::from_secs(2);
/// How often the network, and the running programs while no Flow can run, are looked at.
const LOOK: Duration = Duration::from_secs(10);
/// How often Flow is asked whether it still runs.
const FLOW_ALIVE: Duration = Duration::from_secs(10);
/// The status is written again this often when nothing changes.
const REFRESH: Duration = Duration::from_secs(STATUS_STALE_SECS / 4);
/// The flow service refused because of another tool: it is not asked again for this long, twice as
/// long each time up to the second. Asking again means a climb from the bottom.
const OTHER_TOOL: Duration = Duration::from_secs(5 * 60);
const OTHER_TOOL_MOST: Duration = Duration::from_secs(60 * 60);
/// The service says a strategy runs; its driver needs a moment to take the first packets.
const FLOW_BEGINS: Duration = Duration::from_secs(1);

/// Follows the config of `proxy` and runs the bypass while it is on.
pub(crate) fn spawn(proxy: &Arc<Proxy>) {
    let tls = proxy.upstream_tls.clone();
    let weak = Arc::downgrade(proxy);
    let reloads = proxy.reloads.subscribe();
    tokio::spawn(follow(weak, reloads, move || {
        Net::new(tls.clone(), Arc::new(Doh::new(tls.clone())))
    }));
}

/// `[bypass]`, off while an `upstream` proxy is set: that one wins.
fn settings(proxy: &Proxy) -> Settings {
    let cfg = proxy.cfg();
    if cfg
        .upstream
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return Settings::default();
    }
    cfg.bypass.clone()
}

pub(super) async fn follow(
    proxy: Weak<Proxy>,
    mut reloads: watch::Receiver<u64>,
    net: impl Fn() -> Net,
) {
    let mut first = true;
    loop {
        let Some(p) = proxy.upgrade() else { return };
        reloads.mark_unchanged();
        let (set, data) = (settings(&p), p.paths.data.clone());
        drop(p);
        if set.may_go_light() {
            let driver = Driver::new(net(), data, proxy.clone());
            if !driver.run(set, &mut reloads).await {
                return;
            }
        } else {
            if first {
                say_off(&data.join(STATUS_FILE)).await;
            }
            if reloads.changed().await.is_err() {
                return;
            }
        }
        first = false;
    }
}

/// A status left by an earlier run must not claim that something runs.
async fn say_off(path: &Path) {
    let old = tokio::fs::read(path).await.ok();
    let old = old.and_then(|b| serde_json::from_slice::<Status>(&b).ok());
    if let Some(Status { phase, report, .. }) = old
        && phase != Phase::Off
    {
        let status = Status {
            report,
            ..Status::default()
        };
        write_status(path, status).await;
    }
}

async fn write_status(path: &Path, mut status: Status) -> bool {
    status.at = epoch();
    let path = path.to_path_buf();
    let written = tokio::task::spawn_blocking(move || {
        phoecord_core::atomic::write(&path, &serde_json::to_vec_pretty(&status)?)
    });
    match written.await {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            tracing::debug!("bypass: status not written: {e}");
            false
        }
        Err(_) => false,
    }
}

fn epoch() -> u64 {
    SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs()
}

/// A finished piece of work.
enum Done {
    /// What was checked and what each part did, in words.
    Checked(u64, Found, String),
    Flow(Option<Client<Pipe>>, Act, Result<Vec<String>, Failure>),
    Network(Option<Vec<u8>>),
    Neighbours(Neighbours),
}

/// What the flow service is asked, one thing at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Act {
    Start(String),
    Strategies(u64),
    Alive(String),
}

async fn act(client: Option<Client<Pipe>>, act: Act) -> Done {
    let mut client = match client {
        Some(client) => client,
        None => match flow::connect().await {
            Ok(client) => client,
            Err(e) => return Done::Flow(None, act, Err(e)),
        },
    };
    let result = match &act {
        Act::Start(name) => {
            let started = client.start(name).await.map(|()| Vec::new());
            if started.is_ok() {
                tokio::time::sleep(FLOW_BEGINS).await;
            }
            started
        }
        Act::Strategies(_) => client.strategies().await,
        Act::Alive(name) => match client.runs(name).await {
            true => Ok(Vec::new()),
            false => Err(Failure::Gone("it stopped".into())),
        },
    };
    // After "gone" the connection is of no use.
    let keep = !matches!(result, Err(Failure::Gone(_)));
    Done::Flow(keep.then_some(client), act, result)
}

/// A task that ends with its owner.
struct Task(AbortHandle);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Driver {
    ladder: Ladder,
    net: Arc<Net>,
    proxy: Weak<Proxy>,
    began: Instant,
    status_path: PathBuf,
    memory_path: PathBuf,

    strikes: (mpsc::UnboundedSender<Part>, mpsc::UnboundedReceiver<Part>),
    done: (mpsc::UnboundedSender<Done>, mpsc::UnboundedReceiver<Done>),

    /// The way in use: the recipe and DNS, and Flow's strategy.
    way: Option<(How, Option<String>)>,
    /// The check under way.
    check: Option<(u64, Task)>,
    /// The connection to the service while nothing is asked over it.
    client: Option<Client<Pipe>>,
    asking: Option<(Act, Task)>,
    /// The strategy that runs.
    running: Option<String>,
    alive_at: Instant,
    /// When the service saw another tool, which may go by a name not known here, and for how long
    /// that is believed.
    other_tool: Option<(Instant, Duration)>,

    looked_network: Option<Instant>,
    looked_neighbours: Option<Instant>,
    voice_seen: Option<Instant>,
    written: Option<(Status, Instant)>,
    report: Report,
    /// The phase and the steps the report has last.
    said: Option<(Phase, Option<Step>, Option<Step>)>,
}

impl Driver {
    fn new(net: Net, data: PathBuf, proxy: Weak<Proxy>) -> Driver {
        let recipes = shape::RECIPES.iter().map(|r| r.name.to_string()).collect();
        let memory_path = data.join(MEMORY_FILE);
        let status_path = data.join(STATUS_FILE);
        Driver {
            ladder: Ladder::new(recipes, Memory::load(&memory_path)),
            net: Arc::new(net),
            proxy,
            began: Instant::now(),
            report: Report::load(&status_path),
            said: None,
            status_path,
            memory_path,
            strikes: mpsc::unbounded_channel(),
            done: mpsc::unbounded_channel(),
            way: None,
            check: None,
            client: None,
            asking: None,
            running: None,
            alive_at: Instant::now(),
            other_tool: None,
            looked_network: None,
            looked_neighbours: None,
            voice_seen: bypass_voice::latest().map(|o| o.at),
            written: None,
        }
    }

    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    /// Until the mode is off (`true`) or the proxy is gone (`false`).
    async fn run(mut self, set: Settings, reloads: &mut watch::Receiver<u64>) -> bool {
        // Where are we, and who else is here: the ladder starts right with that. A router that
        // does not answer is not waited for.
        self.report.begin(&set);
        self.look(true);
        let known = tokio::time::Instant::now() + Duration::from_secs(3);
        for _ in 0..2 {
            match tokio::time::timeout_at(known, self.done.1.recv()).await {
                Ok(Some(done)) => self.finish(done),
                _ => break,
            }
        }
        self.ladder.tick(self.now(), epoch());
        self.ladder.settings(set, self.now());
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let alive = loop {
            self.follow_ladder();
            self.write().await;
            if self.ladder.is_off() {
                break true;
            }
            tokio::select! {
                changed = reloads.changed() => {
                    let Some(proxy) = self.proxy.upgrade().filter(|_| changed.is_ok()) else {
                        break false;
                    };
                    let set = settings(&proxy);
                    self.report.settings(&set);
                    self.ladder.settings(set, self.now());
                }
                Some(part) = self.strikes.1.recv() => {
                    if self.ladder.strike(part, self.now()) {
                        let part = part_name(part);
                        self.report.add(&format!("a connection for {part} died like a blocked one"));
                    }
                }
                Some(done) = self.done.1.recv() => self.finish(done),
                _ = tick.tick() => {
                    self.ladder.tick(self.now(), epoch());
                    self.hear_voice();
                    self.look(false);
                }
            }
        };
        set_active(None);
        if !alive {
            let status = Status {
                report: self.report.lines(),
                ..Status::default()
            };
            write_status(&self.status_path, status).await;
        }
        alive
    }

    /// Asks which network this is and which programs run, when it is time to.
    fn look(&mut self, at_once: bool) {
        let due = |last: Option<Instant>, every| last.is_none_or(|t: Instant| t.elapsed() >= every);
        if at_once || due(self.looked_network, LOOK) {
            self.looked_network = Some(Instant::now());
            let done = self.done.0.clone();
            tokio::task::spawn_blocking(move || {
                let _ = done.send(Done::Network(network::traits()));
            });
        }
        let every = match self.ladder.may_run_flow() {
            true => Duration::ZERO,
            false => LOOK,
        };
        if at_once || (cfg!(windows) && due(self.looked_neighbours, every)) {
            self.looked_neighbours = Some(Instant::now());
            let done = self.done.0.clone();
            tokio::task::spawn_blocking(move || {
                let _ = done.send(Done::Neighbours(flow::neighbours()));
            });
        }
    }

    fn hear_voice(&mut self) {
        let Some(outcome) = bypass_voice::latest() else {
            return;
        };
        if self.voice_seen != Some(outcome.at) {
            self.voice_seen = Some(outcome.at);
            let at = outcome.at.saturating_duration_since(self.began);
            let step = self.ladder.status().voice_step;
            if self.ladder.voice(outcome.works, at, self.now()) {
                let step = step.as_ref().map_or("direct".into(), step_name);
                self.report.add(&format!(
                    "voice with {step}: the server {}",
                    if outcome.works {
                        "answers"
                    } else {
                        "does not answer"
                    }
                ));
            }
        }
    }

    fn finish(&mut self, done: Done) {
        let now = self.now();
        match done {
            Done::Checked(id, found, said) => {
                self.report.add(&said);
                self.ladder.checked(id, found, now);
            }
            Done::Network(traits) => {
                let name = traits.map(|t| self.ladder.memory().name_of(&t));
                let known = name
                    .as_ref()
                    .is_some_and(|n| self.ladder.memory().networks.contains_key(n));
                if self.ladder.network(name, now) {
                    self.report.add(match known {
                        true => "a network that is known from before",
                        false => "a network that is new",
                    });
                }
            }
            Done::Neighbours(seen) => {
                let told = self
                    .other_tool
                    .is_some_and(|(at, believed)| at.elapsed() < believed);
                self.ladder.other_tool(seen.other_tool || told, now);
                self.ladder.game(seen.game, now);
            }
            Done::Flow(client, act, result) => {
                // An answer to a question taken back.
                if self.asking.as_ref().is_none_or(|(asked, _)| *asked != act) {
                    return;
                }
                self.asking = None;
                self.client = client;
                match (&act, &result) {
                    (Act::Strategies(_), Ok(names)) => {
                        self.report
                            .add(&format!("flow has {} strategies", names.len()));
                    }
                    (_, Err(e)) => self.report.add(&format!("flow: {act:?}: {e:?}")),
                    _ => {}
                }
                match (act, result) {
                    (Act::Start(name), Ok(_)) => {
                        self.running = Some(name);
                        self.alive_at = Instant::now();
                    }
                    (Act::Start(_), Err(Failure::OtherTool)) => {
                        let last = self.other_tool.map(|(at, b)| (at.elapsed(), b));
                        self.other_tool = Some((Instant::now(), believed(last)));
                        self.ladder.other_tool(true, now);
                    }
                    (Act::Start(name), Err(e)) => {
                        self.running = None;
                        self.ladder
                            .flow_failed(&name, matches!(e, Failure::Gone(_)), now);
                    }
                    (Act::Strategies(id), names) => {
                        self.ladder.strategies(id, names.ok(), now);
                    }
                    (Act::Alive(_), Ok(_)) => self.alive_at = Instant::now(),
                    (Act::Alive(_), Err(_)) => {
                        self.running = None;
                        self.client = None;
                        self.ladder.flow_lost(now);
                    }
                }
            }
        }
    }

    /// Brings everything in line with what the ladder wants now.
    fn follow_ladder(&mut self) {
        let want = self.ladder.want();
        self.follow_flow(&want);
        self.follow_way(&want);
        self.follow_job(&want);
    }

    fn follow_flow(&mut self, want: &Want) {
        let lists = matches!(want.job.as_ref().map(|j| &j.ask), Some(Ask::Strategies));
        let Some(name) = &want.flow else {
            // Closing the connection stops Flow, also in the middle of a start.
            self.running = None;
            if !lists {
                self.asking = None;
                self.client = None;
            }
            return;
        };
        if self.running.as_ref() == Some(name) {
            if self.asking.is_none() && !lists && self.alive_at.elapsed() >= FLOW_ALIVE {
                self.ask_flow(Act::Alive(name.clone()));
            }
            return;
        }
        self.running = None;
        let start = Act::Start(name.clone());
        if self
            .asking
            .as_ref()
            .is_none_or(|(asked, _)| *asked != start)
        {
            self.asking = None;
            self.ask_flow(start);
        }
    }

    fn ask_flow(&mut self, what: Act) {
        let (client, done) = (self.client.take(), self.done.0.clone());
        let asked = what.clone();
        let task = tokio::spawn(async move {
            let _ = done.send(act(client, what).await);
        });
        self.asking = Some((asked, Task(task.abort_handle())));
    }

    fn follow_way(&mut self, want: &Want) {
        if self.ladder.is_off() {
            self.way = None;
            set_active(None);
            return;
        }
        let how = how(want.light.as_deref(), want.doh, self.running.is_some());
        let way = Some((how, self.running.clone()));
        if self.way == way {
            return;
        }
        let first = self.way.is_none();
        self.way = way;
        set_active(Some(Active {
            how,
            doh: self.net.doh.clone(),
            strikes: self.strikes.0.clone(),
        }));
        // What was opened the old way may be frozen. The very first way changes nothing yet.
        if (!first || how != How::default())
            && let Some(proxy) = self.proxy.upgrade()
        {
            proxy.pool.forget_kept();
        }
    }

    fn follow_job(&mut self, want: &Want) {
        let Some(job) = &want.job else {
            self.check = None;
            return;
        };
        match &job.ask {
            Ask::Strategies => {
                self.check = None;
                if self.asking.is_none() {
                    self.ask_flow(Act::Strategies(job.id));
                }
            }
            Ask::Check { light } => {
                if self.check.as_ref().is_some_and(|(id, _)| *id == job.id) {
                    return;
                }
                self.check = None;
                // Not before Flow is as the check needs it.
                if want.flow != self.running {
                    return;
                }
                let how = how(light.as_deref(), want.doh, want.flow.is_some());
                let (net, done, id) = (self.net.clone(), self.done.0.clone(), job.id);
                let steps = [
                    want.doh.then(|| DNS_STEP.to_string()),
                    light.clone(),
                    want.flow.as_ref().map(|name| format!("flow {name}")),
                ];
                let mut name = steps.into_iter().flatten().collect::<Vec<_>>().join("+");
                if name.is_empty() {
                    name = "direct".into();
                }
                let sure = self.ladder.needs_to_be_sure();
                let task = tokio::spawn(async move {
                    let began = Instant::now();
                    let (found, said) = net.look(how, sure).await;
                    let took = began.elapsed().as_secs_f32();
                    let said = format!("tried {name} ({took:.1} s): {said}");
                    let _ = done.send(Done::Checked(id, found, said));
                });
                self.check = Some((id, Task(task.abort_handle())));
            }
        }
    }

    async fn write(&mut self) {
        if let Some(memory) = self.ladder.memory_to_save() {
            let (memory, path) = (memory.clone(), self.memory_path.clone());
            let saved = tokio::task::spawn_blocking(move || memory.save(&path)).await;
            if let Ok(Err(e)) = saved {
                tracing::warn!("bypass: what worked is not remembered: {e}");
            }
        }
        let mut status = self.ladder.status();
        let now = (status.phase, status.step.clone(), status.voice_step.clone());
        // While it climbs, each step has a line of its own once it was checked.
        if self
            .said
            .as_ref()
            .is_none_or(|said| said.0 != now.0 || (now.0 != Phase::Checking && *said != now))
        {
            let name = |s: &Option<Step>| s.as_ref().map_or("none".into(), step_name);
            self.report.add(&match status.phase {
                Phase::Off | Phase::Checking => format!("now {:?}", now.0),
                phase => format!(
                    "now {phase:?}, step {}, voice {}",
                    name(&now.1),
                    name(&now.2)
                ),
            });
            self.said = Some(now);
        }
        status.report = self.report.lines();
        let told = self.written.as_ref();
        if told.is_some_and(|(old, at)| *old == status && at.elapsed() < REFRESH) {
            return;
        }
        if write_status(&self.status_path, status.clone()).await {
            self.written = Some((status, Instant::now()));
        }
    }
}

/// How long the service's word on another tool is believed; `last`: how long ago it said so before,
/// and how long that was believed.
fn believed(last: Option<(Duration, Duration)>) -> Duration {
    match last {
        // Said again soon after it was asked again.
        Some((ago, believed)) if ago < believed + OTHER_TOOL_MOST => {
            (believed * 2).min(OTHER_TOOL_MOST)
        }
        _ => OTHER_TOOL,
    }
}

fn how(light: Option<&str>, doh: bool, stamps: bool) -> How {
    How {
        recipe: light.and_then(shape::recipe),
        doh,
        stamps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_tools_word_is_believed_longer_each_time() {
        let mut pauses = vec![believed(None)];
        for _ in 0..5 {
            let last = *pauses.last().unwrap();
            pauses.push(believed(Some((last + Duration::from_secs(90), last))));
        }
        assert_eq!(
            pauses.iter().map(|p| p.as_secs() / 60).collect::<Vec<_>>(),
            [5, 10, 20, 40, 60, 60]
        );
        let long_ago = Duration::from_secs(5 * 3600);
        assert_eq!(believed(Some((long_ago, OTHER_TOOL_MOST))), OTHER_TOOL);
    }
}
