//! The ladder (`docs/BYPASS.md`) as a state machine without any I/O: events go in, [`Want`] says
//! what should be so now, and the driver makes it so. Time is the `now` of each event.

use super::memory::{Entry, Memory};
use phoecord_bypass::{DNS_STEP, Health, Part, Phase, Settings, Status, Step, VOICE_RECIPES};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

/// Time since the ladder began.
pub type Now = Duration;

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// No internet, or Discord itself is down: nothing to climb for.
    Offline,
    Parts {
        works: BTreeMap<Part, bool>,
        /// The system's DNS sends Discord's names elsewhere or nowhere.
        dns_lies: bool,
    },
}

/// What the driver has to find out. A finished job is reported with its `id`; one that is not
/// wanted any more is dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub ask: Ask,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Check Discord over the light recipe (`None`: direct), with [`Want::doh`] and
    /// [`Want::flow`] as they are.
    Check { light: Option<String> },
    /// Which strategies the flow service has.
    Strategies,
}

/// What should be so now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    /// The light recipe of Discord's own connections.
    pub light: Option<String>,
    pub doh: bool,
    /// The strategy Flow should run.
    pub flow: Option<String>,
    pub job: Option<Job>,
}

/// Failed connections within [`STRIKE_WINDOW`] that make a new check due.
const STRIKES: usize = 3;
const STRIKE_WINDOW: Duration = secs(60);
/// A voice failure this soon after a step changed is still the old step's.
const VOICE_GRACE: Duration = secs(4);
/// Quiet for this long, the pauses start from the shortest again.
const CALM: Duration = secs(30 * 60);
/// A step that carries only a part of Discord is looked at again after this long.
const PARTIAL_AGAIN: Duration = secs(30 * 60);

const AFTER_RECHECK: &[Duration] = &[secs(30), secs(60), secs(120), secs(300), secs(600)];
const AFTER_OFFLINE: &[Duration] = &[secs(5), secs(10), secs(20), secs(40), secs(60)];
const AFTER_FAILURE: &[Duration] = &[secs(60), secs(120), secs(300), secs(600), secs(1800)];
const AFTER_FLOW_LOST: &[Duration] = &[secs(5), secs(30), secs(120), secs(600)];
const AFTER_VOICE: &[Duration] = &[secs(60), secs(300), secs(900), secs(1800)];

const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A pause that grows each time.
#[derive(Clone, Copy, Debug, Default)]
struct Pause {
    level: usize,
    last: Now,
}

impl Pause {
    fn next(&mut self, steps: &[Duration], now: Now) -> Now {
        if now.saturating_sub(self.last) > CALM + steps[steps.len() - 1] {
            self.level = 0;
        }
        let pause = steps[self.level.min(steps.len() - 1)];
        self.level += 1;
        self.last = now;
        now + pause
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Off,
    Climbing,
    Settled { again: Option<Now> },
    Waiting { until: Now, why: Phase },
}

/// Why a job was started.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Why {
    Climb,
    /// Voice wants another Flow strategy: whether the rest still works with it. The step to go
    /// back to if not.
    Guard {
        back: Step,
    },
    /// Voice needs the list of strategies.
    Voice,
    /// A voice connection failed, which without internet it does too: whether the rest works.
    VoiceFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Flow {
    Unknown,
    Has(Vec<String>),
    /// Not installed, or it does not answer.
    Missing,
}

/// The best step of this climb.
#[derive(Clone, Debug)]
struct Best {
    score: u32,
    step: Step,
    works: BTreeMap<Part, bool>,
}

struct Voice {
    step: Step,
    tried: BTreeSet<Step>,
    /// It worked with this step on this network.
    worked: bool,
    /// A failure nothing was done about yet. The loader tells each step's outcome once.
    failed: bool,
    health: Health,
    /// Outcomes older than this are another step's.
    since: Now,
    not_before: Now,
    pause: Pause,
}

impl Voice {
    fn at(step: Step, since: Now) -> Voice {
        Voice {
            step,
            tried: BTreeSet::new(),
            worked: false,
            failed: false,
            health: Health::Unknown,
            since,
            not_before: Now::ZERO,
            pause: Pause::default(),
        }
    }
}

pub struct Ladder {
    set: Settings,
    light: Vec<String>,
    flow: Flow,
    memory: Memory,
    /// The memory changed since [`Ladder::memory_to_save`].
    changed: bool,
    network: String,
    /// Seconds since the epoch, for the memory.
    clock: u64,
    no_route: bool,
    other_tool: bool,
    game: bool,

    state: State,
    /// The step in use, or being tried.
    step: Step,
    /// The step last settled on, for when voice's search for another strategy fails.
    home: Step,
    score: u32,
    doh: bool,
    best: Option<Best>,
    tried: BTreeSet<Step>,
    health: BTreeMap<Part, Health>,
    strikes: VecDeque<Now>,
    recheck_not_before: Now,
    /// Flow broke down: it is not wanted before this.
    flow_not_before: Now,
    recheck: Pause,
    offline: Pause,
    failure: Pause,
    lost: Pause,
    voice: Voice,

    job: Option<(Job, Why)>,
    /// The step to try is a Flow one and a game runs.
    parked: bool,
    next_id: u64,
}

const FULL: u32 = 7;

/// Signing in counts most: without it the rest is out of reach.
fn score(works: &BTreeMap<Part, bool>) -> u32 {
    [(Part::Login, 4), (Part::Chat, 2), (Part::Media, 1)]
        .into_iter()
        .filter(|(p, _)| works.get(p) == Some(&true))
        .map(|(_, n)| n)
        .sum()
}

/// Signing in and chatting work.
fn usable(score: u32) -> bool {
    score >= 6
}

impl Ladder {
    /// A ladder that is off. `light` are the recipes in the order to try them.
    pub fn new(light: Vec<String>, memory: Memory) -> Ladder {
        Ladder {
            set: Settings::default(),
            light,
            flow: Flow::Unknown,
            memory,
            changed: false,
            network: String::new(),
            clock: 0,
            no_route: false,
            other_tool: false,
            game: false,
            state: State::Off,
            step: Step::Direct,
            home: Step::Direct,
            score: 0,
            doh: false,
            best: None,
            tried: BTreeSet::new(),
            health: BTreeMap::new(),
            strikes: VecDeque::new(),
            recheck_not_before: Now::ZERO,
            flow_not_before: Now::ZERO,
            recheck: Pause::default(),
            offline: Pause::default(),
            failure: Pause::default(),
            lost: Pause::default(),
            voice: Voice::at(Step::Direct, Now::ZERO),
            job: None,
            parked: false,
            next_id: 0,
        }
    }

    // What is so.

    pub fn want(&self) -> Want {
        Want {
            light: match self.live() {
                Step::Light(name) => Some(name),
                _ => None,
            },
            doh: self.doh,
            flow: self.flow_wanted(),
            job: self.job.as_ref().map(|(job, _)| job.clone()),
        }
    }

    /// The step of Discord's own connections: the best known, else the one being tried (better
    /// than one known to fail).
    fn live(&self) -> Step {
        match (&self.state, &self.best) {
            (State::Off, _) => Step::Direct,
            (State::Climbing, Some(best)) => best.step.clone(),
            _ => self.step.clone(),
        }
    }

    fn flow_wanted(&self) -> Option<String> {
        if self.state == State::Off || !self.may_flow() || self.paused() {
            return None;
        }
        if self.flow_not_before > Now::ZERO {
            return None;
        }
        match (&self.step, &self.voice.step) {
            (Step::Flow(name), _) | (_, Step::Flow(name)) => Some(name.clone()),
            _ => None,
        }
    }

    fn may_flow(&self) -> bool {
        self.set.may_use_flow() && !self.other_tool
    }

    /// Flow has to stay out of a game's way.
    fn paused(&self) -> bool {
        self.game && self.set.pause_for_games && self.may_flow()
    }

    fn voice_step(&self) -> Step {
        match &self.step {
            // The driver takes the voice packets too.
            Step::Flow(_) => self.step.clone(),
            _ => self.voice.step.clone(),
        }
    }

    /// Whether the check wanted has to be sure of what fails: a climb begins with its answer.
    pub fn needs_to_be_sure(&self) -> bool {
        self.tried.len() <= 1
    }

    /// Whether the driver has to watch for games and other tools closely.
    pub fn may_run_flow(&self) -> bool {
        self.state != State::Off && self.set.may_use_flow()
    }

    pub fn is_off(&self) -> bool {
        self.state == State::Off
    }

    pub fn phase(&self) -> Phase {
        let needs_flow = self.parked
            || matches!(
                (&self.step, &self.voice.step),
                (Step::Flow(_), _) | (_, Step::Flow(_))
            );
        match self.state {
            State::Off => Phase::Off,
            _ if self.other_tool => Phase::OtherTool,
            _ if self.paused() && needs_flow => Phase::PausedForGame,
            State::Climbing => Phase::Checking,
            State::Settled { .. } => Phase::Working,
            State::Waiting { why, .. } => why,
        }
    }

    /// The status for the setup window, without its time.
    pub fn status(&self) -> Status {
        let phase = self.phase();
        if phase == Phase::Off {
            return Status::default();
        }
        let mut health = self.health.clone();
        health.insert(Part::Voice, self.voice.health);
        let of = 1
            + self.light.len()
            + match &self.flow {
                Flow::Has(names) if self.may_flow() => names.len(),
                _ => 0,
            };
        let climbing = self.state == State::Climbing;
        Status {
            phase,
            step: Some(self.shown(&self.live())),
            // While Flow is paused nothing carries voice; after it the loader judges it afresh.
            voice_step: Some(self.voice_step())
                .filter(|s| !(self.paused() && matches!(s, Step::Flow(_)))),
            health,
            tried: if climbing { self.tried.len() as u32 } else { 0 },
            of: if climbing { of as u32 } else { 0 },
            doh: self.doh,
            at: 0,
            report: Vec::new(),
        }
    }

    /// DNS-over-HTTPS is a light step of its own, or goes with one.
    fn shown(&self, step: &Step) -> Step {
        match step {
            Step::Direct if self.doh => Step::Light(DNS_STEP.into()),
            Step::Light(name) if self.doh => Step::Light(format!("{DNS_STEP}+{name}")),
            other => other.clone(),
        }
    }

    /// The memory, if it changed since the last call.
    pub fn memory_to_save(&mut self) -> Option<&Memory> {
        std::mem::take(&mut self.changed).then_some(&self.memory)
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    // What happens.

    /// The live settings (off also while an `upstream` proxy is set).
    pub fn settings(&mut self, set: Settings, now: Now) {
        let paused = self.paused();
        let old = std::mem::replace(&mut self.set, set);
        if !self.set.may_go_light() {
            self.stop();
            return;
        }
        let picked = self.memory.pick != self.set.pick;
        if picked {
            self.memory.pick = self.set.pick;
            self.memory.networks.remove(&self.network);
            self.changed = true;
        }
        if self.state == State::Off || picked {
            self.start(now);
            return;
        }
        if old.may_use_flow() == self.set.may_use_flow() {
            self.follow_pause(paused, now);
            return;
        }
        self.flow = Flow::Unknown;
        if self.set.may_use_flow() {
            self.voice.tried.clear();
            self.voice.not_before = Now::ZERO;
            // A new way up, unless all is well.
            if !(matches!(self.state, State::Settled { .. }) && self.score == FULL) {
                self.begin(None, now);
            }
        } else {
            self.leave_flow(now);
        }
    }

    /// The network in use, by its hashed name; `None` while there is none. Whether it is another
    /// one than before.
    pub fn network(&mut self, name: Option<String>, now: Now) -> bool {
        let Some(name) = name else {
            self.no_route = true;
            return false;
        };
        let back = std::mem::take(&mut self.no_route);
        if name != self.network {
            self.network = name;
            if self.state != State::Off {
                self.start(now);
            }
            return true;
        }
        if back
            && matches!(
                self.state,
                State::Waiting {
                    why: Phase::Offline,
                    ..
                }
            )
        {
            self.begin(Some(self.step.clone()), now);
        }
        false
    }

    /// Another zapret, GoodbyeDPI or the like runs. The light steps go on: they only touch
    /// PhoeCord's own connections.
    pub fn other_tool(&mut self, runs: bool, now: Now) {
        if std::mem::replace(&mut self.other_tool, runs) == runs || self.state == State::Off {
            return;
        }
        if runs {
            self.leave_flow(now);
        } else if self.set.may_use_flow() {
            self.start(now);
        }
    }

    pub fn game(&mut self, runs: bool, now: Now) {
        let before = self.paused();
        self.game = runs;
        self.follow_pause(before, now);
    }

    /// A game or the setting for games changed; `before`: whether Flow was paused until now.
    fn follow_pause(&mut self, before: bool, now: Now) {
        if before == self.paused() || self.state == State::Off {
            return;
        }
        if self.paused() {
            // A check that needs Flow cannot go on.
            if matches!(self.step, Step::Flow(_)) && self.job.is_some() {
                self.job = None;
                self.state = State::Climbing;
                self.parked = true;
            } else if let Some((_, Why::Guard { back })) = self
                .job
                .take_if(|(_, why)| matches!(why, Why::Guard { .. }))
            {
                self.voice.step = back;
            }
            return;
        }
        if matches!(self.voice_step(), Step::Flow(_)) {
            // What was seen of voice until now was without Flow.
            self.voice.since = now;
            self.voice.health = Health::Unknown;
        }
        if self.parked {
            self.parked = false;
            self.attempt(self.step.clone());
        } else if matches!(self.step, Step::Flow(_)) {
            self.begin(Some(self.step.clone()), now);
        }
    }

    /// The clock moved on.
    pub fn tick(&mut self, now: Now, epoch: u64) {
        self.clock = epoch;
        if self.flow_not_before > Now::ZERO && now >= self.flow_not_before {
            self.flow_not_before = Now::ZERO;
            self.voice.since = now;
            self.voice.failed = false;
        }
        match self.state {
            State::Waiting { until, why } if now >= until => {
                // After a full round the ladder starts from the bottom.
                let first = (why != Phase::Failed).then(|| self.step.clone());
                if why == Phase::Failed {
                    self.flow = Flow::Unknown;
                    self.doh = false;
                }
                self.begin(first, now);
            }
            // The step in use first: Discord keeps it while the others are tried.
            State::Settled { again: Some(at) } if now >= at => {
                self.begin(Some(self.step.clone()), now);
            }
            _ => {}
        }
        self.judge_voice(now);
    }

    /// When [`Ladder::tick`] has something to do next; the driver ticks every two seconds anyway.
    #[cfg(test)]
    pub fn wake(&self) -> Option<Now> {
        let hold = (self.flow_not_before > Now::ZERO).then_some(self.flow_not_before);
        let state = match self.state {
            State::Waiting { until, .. } => Some(until),
            State::Settled { again } => again,
            _ => None,
        };
        let voice = self.voice.failed.then_some(self.voice.not_before);
        hold.into_iter().chain(state).chain(voice).min()
    }

    /// One of Discord's own connections (to a host of `part`) died the way blocked ones do.
    /// Whether that is news.
    pub fn strike(&mut self, part: Part, now: Now) -> bool {
        if !matches!(self.state, State::Settled { .. }) || self.job.is_some() {
            return false;
        }
        // Known to be blocked with the best step there is: no news.
        if self.health.get(&part) == Some(&Health::Blocked) {
            return false;
        }
        self.strikes.push_back(now);
        while self
            .strikes
            .front()
            .is_some_and(|t| now - *t > STRIKE_WINDOW)
        {
            self.strikes.pop_front();
        }
        if self.strikes.len() >= STRIKES && now >= self.recheck_not_before {
            self.recheck_not_before = self.recheck.next(AFTER_RECHECK, now);
            self.begin(Some(self.step.clone()), now);
        }
        true
    }

    /// A check is done.
    pub fn checked(&mut self, id: u64, found: Found, now: Now) {
        let Some(why) = self.finish(id) else { return };
        match (why, found) {
            (why @ (Why::Climb | Why::VoiceFailed), Found::Offline) => {
                // A step that worked is not blamed for a dead network. One that never did stays
                // suspect: the loader does not say it twice.
                if self.voice.worked {
                    self.voice.failed = false;
                }
                if why == Why::Climb && self.tried.len() > 1 {
                    // The steps before this one may have failed for the same reason: this one is
                    // no better than they are.
                    let known = self.memory.networks.get(&self.network);
                    let known = known.filter(|k| self.allowed(&k.step));
                    self.doh = known.is_some_and(|k| k.doh);
                    self.step = known.map_or(Step::Direct, |k| k.step.clone());
                }
                let until = self.offline.next(AFTER_OFFLINE, now);
                self.health.clear();
                self.state = State::Waiting {
                    until,
                    why: Phase::Offline,
                };
            }
            (Why::Climb, Found::Parts { works, dns_lies }) => {
                self.offline = Pause::default();
                let score = score(&works);
                self.health = health(&works);
                if score == FULL {
                    self.settle(score, None, now);
                    return;
                }
                if score > self.best.as_ref().map_or(0, |b| b.score) {
                    self.best = Some(Best {
                        score,
                        step: self.step.clone(),
                        works,
                    });
                }
                if dns_lies && !self.doh {
                    // Every step tried so far went to the wrong place: the same ones again, with
                    // true addresses.
                    self.doh = true;
                    let step = self.step.clone();
                    self.begin(Some(step), now);
                    return;
                }
                self.climb(now);
            }
            // Not the strategy's fault: the strikes will tell if anything is wrong.
            (Why::Guard { .. }, Found::Offline) => {
                self.voice.since = now;
                self.voice.failed = false;
            }
            (Why::Guard { back }, Found::Parts { works, .. }) => {
                if score(&works) >= self.score {
                    self.voice.since = now;
                    self.voice.failed = false;
                    if matches!(self.step, Step::Flow(_)) {
                        self.home = self.step.clone();
                        self.remember();
                    }
                } else {
                    self.go_back(back, now);
                }
            }
            (Why::VoiceFailed, Found::Parts { works, .. }) => {
                if score(&works) >= self.score {
                    self.voice.worked = false;
                    self.voice.tried.insert(self.voice_step());
                    self.climb_voice(now);
                } else {
                    // More than voice is wrong; voice's turn comes after.
                    self.begin(Some(self.step.clone()), now);
                }
            }
            (Why::Voice, _) => {}
        }
    }

    /// The flow service's answer to [`Ask::Strategies`]; `None` when it cannot be used.
    pub fn strategies(&mut self, id: u64, names: Option<Vec<String>>, now: Now) {
        let Some(why) = self.finish(id) else { return };
        self.flow = names.map_or(Flow::Missing, Flow::Has);
        match why {
            Why::Voice => self.climb_voice(now),
            _ => self.climb(now),
        }
    }

    /// Flow did not start with `strategy`; `gone`: the service itself cannot be used.
    pub fn flow_failed(&mut self, strategy: &str, gone: bool, now: Now) {
        if self.flow_wanted().as_deref() != Some(strategy) {
            return;
        }
        if gone {
            self.flow = Flow::Missing;
        }
        self.drop_strategy(now);
    }

    /// Flow ran and is gone: it is started again after a growing pause.
    pub fn flow_lost(&mut self, now: Now) {
        if self.flow_wanted().is_none() {
            return;
        }
        self.flow_not_before = self.lost.next(AFTER_FLOW_LOST, now);
        if matches!(self.step, Step::Flow(_)) {
            self.job = None;
            self.state = State::Waiting {
                until: self.flow_not_before,
                why: Phase::Checking,
            };
        }
    }

    /// How a voice connection that began to be judged at `at` ended. Whether it counts for the
    /// step in use.
    pub fn voice(&mut self, works: bool, at: Now, now: Now) -> bool {
        let grace = if works { Duration::ZERO } else { VOICE_GRACE };
        if self.state == State::Off || at < self.voice.since + grace {
            return false;
        }
        if self.paused() && matches!(self.voice_step(), Step::Flow(_)) {
            // Says nothing about the strategy, which does not run.
            self.voice.health = if works {
                Health::Works
            } else {
                Health::Blocked
            };
            return false;
        }
        if works {
            let step = self.voice_step();
            let news = !self.voice.worked || self.voice.health != Health::Works;
            self.voice.health = Health::Works;
            self.voice.worked = true;
            self.voice.failed = false;
            self.voice.tried.clear();
            if news && matches!(self.state, State::Settled { .. }) {
                self.voice.step = match step {
                    // Voice alone does not ask for Flow while the rest has it anyway.
                    Step::Flow(_) if self.step == step => self.voice.step.clone(),
                    other => other,
                };
                self.remember();
            }
            return true;
        }
        self.voice.health = Health::Blocked;
        self.voice.failed = true;
        self.judge_voice(now);
        true
    }

    /// Climbs for a voice failure once it means something: not while the rest is not well, Flow
    /// is down, or the last full round is too fresh.
    fn judge_voice(&mut self, now: Now) {
        if !self.voice.failed
            || now < self.voice.not_before
            || !matches!(self.state, State::Settled { .. })
            || self.job.is_some()
            || self.flow_not_before > Now::ZERO
            || (self.paused() && self.voice_needs_flow())
        {
            return;
        }
        self.check(Why::VoiceFailed);
    }

    // How it climbs.

    fn stop(&mut self) {
        self.state = State::Off;
        self.job = None;
        self.parked = false;
        self.doh = false;
        self.best = None;
        self.step = Step::Direct;
        self.health.clear();
        self.voice = Voice::at(Step::Direct, Now::ZERO);
        self.flow = Flow::Unknown;
        self.flow_not_before = Now::ZERO;
    }

    fn allowed(&self, step: &Step) -> bool {
        match step {
            Step::Direct => true,
            Step::Light(name) => self.light.contains(name),
            Step::Flow(_) => self.may_flow(),
        }
    }

    /// Starts afresh on this network: what worked here before goes first.
    fn start(&mut self, now: Now) {
        self.stop();
        self.recheck = Pause::default();
        self.offline = Pause::default();
        self.failure = Pause::default();
        self.lost = Pause::default();
        self.recheck_not_before = Now::ZERO;
        let known = self.memory.networks.get(&self.network).cloned();
        self.voice.since = now;
        let mut first = None;
        if let Some(known) = known {
            self.doh = known.doh;
            first = Some(known.step).filter(|s| self.allowed(s));
            if let Some(step) = known.voice.filter(|s| match s {
                Step::Light(name) => VOICE_RECIPES.contains(&name.as_str()),
                _ => self.allowed(s),
            }) {
                self.voice.step = step;
                self.voice.worked = true;
            }
        }
        self.begin(first, now);
    }

    /// Climbs from the bottom, `first` before everything else.
    fn begin(&mut self, first: Option<Step>, now: Now) {
        self.state = State::Climbing;
        self.job = None;
        self.parked = false;
        self.best = None;
        self.flow_not_before = Now::ZERO;
        self.tried.clear();
        self.strikes.clear();
        match first {
            Some(step) => self.attempt(step),
            None => self.climb(now),
        }
    }

    fn attempt(&mut self, step: Step) {
        self.state = State::Climbing;
        self.step = step;
        if matches!(self.step, Step::Flow(_)) && self.paused() {
            self.parked = true;
            return;
        }
        self.tried.insert(self.step.clone());
        self.check(Why::Climb);
    }

    fn check(&mut self, why: Why) {
        let light = match &self.step {
            Step::Light(name) => Some(name.clone()),
            _ => None,
        };
        self.ask(Ask::Check { light }, why);
    }

    fn ask(&mut self, ask: Ask, why: Why) {
        self.next_id += 1;
        let id = self.next_id;
        self.job = Some((Job { id, ask }, why));
    }

    fn finish(&mut self, id: u64) -> Option<Why> {
        self.job
            .take_if(|(job, _)| job.id == id)
            .map(|(_, why)| why)
    }

    /// The strategies known, as steps.
    fn flows(&self) -> Vec<Step> {
        match &self.flow {
            Flow::Has(names) if self.may_flow() => names.iter().cloned().map(Step::Flow).collect(),
            _ => Vec::new(),
        }
    }

    /// The next step not tried yet.
    fn climb(&mut self, now: Now) {
        self.state = State::Climbing;
        let next = std::iter::once(Step::Direct)
            .chain(self.light.iter().cloned().map(Step::Light))
            .chain(self.flows())
            .find(|s| !self.tried.contains(s));
        if let Some(step) = next {
            self.attempt(step);
        } else if self.may_flow() && self.flow == Flow::Unknown {
            self.ask(Ask::Strategies, Why::Climb);
        } else {
            self.top(now);
        }
    }

    /// Everything was tried.
    fn top(&mut self, now: Now) {
        match self.best.take() {
            Some(best) if usable(best.score) => {
                self.step = best.step;
                self.health = health(&best.works);
                self.settle(best.score, Some(now + PARTIAL_AGAIN), now);
            }
            best => {
                let until = self.failure.next(AFTER_FAILURE, now);
                let (step, works) =
                    best.map_or((Step::Direct, BTreeMap::new()), |b| (b.step, b.works));
                self.step = step;
                self.health = health(&works);
                self.state = State::Waiting {
                    until,
                    why: Phase::Failed,
                };
            }
        }
    }

    fn settle(&mut self, score: u32, again: Option<Now>, now: Now) {
        self.state = State::Settled { again };
        self.best = None;
        self.score = score;
        self.home = self.step.clone();
        self.failure = Pause::default();
        self.offline = Pause::default();
        self.voice.since = self.voice.since.max(now);
        self.remember();
    }

    fn remember(&mut self) {
        if self.network.is_empty() {
            return;
        }
        let voice = self.voice.worked.then(|| self.voice.step.clone());
        let known = self.memory.networks.get(&self.network);
        let entry = Entry {
            step: self.home.clone(),
            voice: voice.or_else(|| known.and_then(|k| k.voice.clone())),
            doh: self.doh,
            at: self.clock,
        };
        // Its time alone is not worth a write.
        if known.is_some_and(|k| {
            Entry {
                at: k.at,
                ..entry.clone()
            } == *k
        }) {
            return;
        }
        self.memory.put(&self.network, entry);
        self.changed = true;
    }

    /// Flow is not allowed any more.
    fn leave_flow(&mut self, now: Now) {
        if matches!(self.voice.step, Step::Flow(_)) {
            self.voice = Voice::at(first_voice_step(), now);
        }
        self.flow_not_before = Now::ZERO;
        let climbing_flow = self.parked
            || matches!(
                self.job,
                Some((
                    Job {
                        ask: Ask::Strategies,
                        ..
                    },
                    _
                ))
            );
        if matches!(self.step, Step::Flow(_)) {
            self.begin(None, now);
        } else if climbing_flow {
            let voice = matches!(self.job, Some((_, Why::Voice)));
            self.job = None;
            self.parked = false;
            if !voice {
                self.climb(now);
            }
        } else if matches!(self.job, Some((_, Why::Guard { .. }))) {
            self.job = None;
        }
    }

    // Voice climbs by itself, one step for each connection that failed.

    /// The steps voice may try, in order.
    fn voice_steps(&self) -> Vec<Step> {
        let mut steps = Vec::new();
        if !matches!(self.step, Step::Flow(_)) {
            steps.push(Step::Direct);
            steps.extend(VOICE_RECIPES.map(|name| Step::Light(name.into())));
        }
        steps.extend(self.flows());
        steps
    }

    /// Whether voice is on Flow, or comes to it next.
    fn voice_needs_flow(&self) -> bool {
        let here = self.voice_step();
        let mut steps = self.voice_steps().into_iter();
        matches!(here, Step::Flow(_))
            || match steps.find(|s| *s != here && !self.voice.tried.contains(s)) {
                Some(next) => matches!(next, Step::Flow(_)),
                None => self.may_flow() && self.flow == Flow::Unknown,
            }
    }

    fn climb_voice(&mut self, now: Now) {
        let with_flow = matches!(self.step, Step::Flow(_));
        let mut steps = self.voice_steps().into_iter();
        let next = steps.find(|s| !self.voice.tried.contains(s));
        match next {
            Some(Step::Flow(_)) if self.paused() => {}
            Some(step @ Step::Flow(_)) => {
                let back = if with_flow {
                    std::mem::replace(&mut self.step, step.clone())
                } else {
                    std::mem::replace(&mut self.voice.step, step.clone())
                };
                self.voice.tried.insert(step);
                // Flow takes chat's packets too: they have to live with this strategy.
                self.check(Why::Guard { back });
            }
            Some(step) => {
                self.voice.step = step;
                self.voice.failed = false;
                self.voice.since = now;
            }
            None if self.may_flow() && self.flow == Flow::Unknown => {
                self.ask(Ask::Strategies, Why::Voice);
            }
            None => {
                self.voice.tried.clear();
                self.voice.failed = false;
                self.voice.since = now;
                self.voice.not_before = self.voice.pause.next(AFTER_VOICE, now);
                self.voice.step = first_voice_step();
                if with_flow && self.step != self.home {
                    self.step = self.home.clone();
                }
            }
        }
    }

    /// The strategy just tried for voice is no good: the next one.
    fn go_back(&mut self, back: Step, now: Now) {
        if matches!(self.step, Step::Flow(_)) {
            self.step = back;
        } else {
            self.voice.step = back;
        }
        self.climb_voice(now);
    }

    /// The strategy in [`Want::flow`] cannot run.
    fn drop_strategy(&mut self, now: Now) {
        match self.job.take() {
            Some((_, Why::Guard { back })) => self.go_back(back, now),
            _ if matches!(self.step, Step::Flow(_)) => {
                if matches!(self.state, State::Climbing) {
                    self.climb(now);
                } else {
                    self.begin(None, now);
                }
            }
            job => {
                // Only voice asked for it (it was remembered).
                self.voice = Voice {
                    pause: self.voice.pause,
                    ..Voice::at(first_voice_step(), now)
                };
                self.job = job;
            }
        }
    }
}

/// What voice goes back to when nothing helps: it costs nothing.
fn first_voice_step() -> Step {
    Step::Light(VOICE_RECIPES[0].into())
}

fn health(works: &BTreeMap<Part, bool>) -> BTreeMap<Part, Health> {
    [Part::Login, Part::Chat, Part::Media]
        .into_iter()
        .map(|p| {
            let works = works.get(&p) == Some(&true);
            (
                p,
                if works {
                    Health::Works
                } else {
                    Health::Blocked
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_bypass::Mode;

    fn s(n: u64) -> Now {
        secs(n)
    }

    fn light() -> Settings {
        Settings {
            mode: Mode::Light,
            ..Settings::default()
        }
    }

    fn auto() -> Settings {
        Settings {
            mode: Mode::Auto,
            driver: true,
            pause_for_games: true,
            ..Settings::default()
        }
    }

    fn begun(set: Settings) -> Ladder {
        let mut l = Ladder::new(vec!["a".into(), "b".into()], Memory::default());
        l.network(Some("home".into()), s(0));
        l.settings(set, s(0));
        l
    }

    fn parts(login: bool, chat: bool, media: bool) -> Found {
        Found::Parts {
            works: BTreeMap::from([
                (Part::Login, login),
                (Part::Chat, chat),
                (Part::Media, media),
            ]),
            dns_lies: false,
        }
    }

    fn all() -> Found {
        parts(true, true, true)
    }

    fn none() -> Found {
        parts(false, false, false)
    }

    fn lies() -> Found {
        match none() {
            Found::Parts { works, .. } => Found::Parts {
                works,
                dns_lies: true,
            },
            other => other,
        }
    }

    /// Answers the job wanted now, a check of `light` with `flow`.
    #[track_caller]
    fn answer(l: &mut Ladder, light: Option<&str>, flow: Option<&str>, found: Found, now: u64) {
        let want = l.want();
        let job = want.job.expect("a job");
        assert_eq!(
            job.ask,
            Ask::Check {
                light: light.map(Into::into)
            }
        );
        assert_eq!(want.flow.as_deref(), flow);
        l.checked(job.id, found, s(now));
    }

    #[track_caller]
    fn list(l: &mut Ladder, names: Option<&[&str]>, now: u64) {
        let job = l.want().job.expect("a job");
        assert_eq!(job.ask, Ask::Strategies);
        let names = names.map(|n| n.iter().map(|s| s.to_string()).collect());
        l.strategies(job.id, names, s(now));
    }

    /// A voice connection fails at `now`, and the rest is found well over `light` and `flow`.
    #[track_caller]
    fn no_voice(l: &mut Ladder, light: Option<&str>, flow: Option<&str>, now: u64) {
        l.voice(false, s(now), s(now));
        answer(l, light, flow, all(), now);
    }

    fn flow(name: &str) -> Step {
        Step::Flow(name.into())
    }

    /// A ladder that settled on `flow`'s first strategy.
    fn on_flow() -> Ladder {
        let mut l = begun(auto());
        answer(&mut l, None, None, none(), 1);
        answer(&mut l, Some("a"), None, none(), 2);
        answer(&mut l, Some("b"), None, none(), 3);
        list(&mut l, Some(&["X", "Y"]), 4);
        answer(&mut l, None, Some("X"), all(), 5);
        l
    }

    #[test]
    fn off_wants_nothing() {
        let mut l = begun(Settings::default());
        let nothing = Want {
            light: None,
            doh: false,
            flow: None,
            job: None,
        };
        assert_eq!(l.want(), nothing);
        l.tick(s(10_000), 1);
        l.strike(Part::Chat, s(10_000));
        l.voice(false, s(10_000), s(10_000));
        l.game(true, s(10_001));
        l.other_tool(true, s(10_002));
        l.network(Some("work".into()), s(10_003));
        assert_eq!(l.want(), nothing);
        assert_eq!(l.status(), Status::default());
        assert_eq!(l.wake(), None);
        assert!(l.memory_to_save().is_none());
    }

    #[test]
    fn direct_is_enough() {
        let mut l = begun(auto());
        assert_eq!(l.phase(), Phase::Checking);
        answer(&mut l, None, None, all(), 1);
        assert_eq!(l.phase(), Phase::Working);
        assert_eq!(l.want().job, None);
        assert_eq!(l.want().flow, None);
        assert_eq!(l.memory().networks["home"].step, Step::Direct);
    }

    #[test]
    fn climbs_and_remembers() {
        let mut l = begun(light());
        answer(&mut l, None, None, none(), 1);
        // Nothing better is known than the one being tried.
        assert_eq!(l.want().light.as_deref(), Some("a"));
        answer(&mut l, Some("a"), None, parts(true, false, false), 2);
        // While `b` is tried, Discord keeps the best known.
        assert_eq!(l.want().light.as_deref(), Some("a"));
        answer(&mut l, Some("b"), None, all(), 3);
        assert_eq!(l.want().light.as_deref(), Some("b"));
        let memory = l.memory_to_save().unwrap().clone();
        assert!(l.memory_to_save().is_none());

        let mut l = Ladder::new(vec!["a".into(), "b".into()], memory);
        l.network(Some("home".into()), s(0));
        l.settings(light(), s(0));
        answer(&mut l, Some("b"), None, all(), 1);
        assert!(l.memory_to_save().is_none(), "nothing new");
        // Elsewhere it begins at the bottom, and back home it knows.
        l.network(Some("work".into()), s(2));
        answer(&mut l, None, None, all(), 3);
        l.network(Some("home".into()), s(4));
        answer(&mut l, Some("b"), None, none(), 5);
        answer(&mut l, None, None, none(), 6);
        answer(&mut l, Some("a"), None, all(), 7);
        assert_eq!(l.phase(), Phase::Working);
    }

    #[test]
    fn a_new_pick_forgets_this_network_only() {
        let mut l = begun(light());
        answer(&mut l, None, None, none(), 1);
        answer(&mut l, Some("a"), None, all(), 2);
        l.network(Some("work".into()), s(3));
        answer(&mut l, None, None, none(), 4);
        answer(&mut l, Some("a"), None, all(), 5);
        l.settings(Settings { pick: 1, ..light() }, s(6));
        assert!(!l.memory().networks.contains_key("work"));
        assert!(l.memory().networks.contains_key("home"));
        answer(&mut l, None, None, all(), 7);
        // The same number again is not another "pick again".
        l.settings(Settings { pick: 1, ..light() }, s(8));
        assert_eq!(l.want().job, None);
    }

    #[test]
    fn lying_dns_is_answered_with_true_addresses() {
        let mut l = begun(light());
        answer(&mut l, None, None, lies(), 1);
        assert!(l.want().doh);
        // The same step again, now with true addresses, and cut all the same (Turkey does both).
        answer(&mut l, None, None, none(), 2);
        answer(&mut l, Some("a"), None, all(), 3);
        let status = l.status();
        assert!(status.doh);
        assert_eq!(status.step, Some(Step::Light("dns+a".into())));
        assert!(l.memory().networks["home"].doh);

        let mut l = begun(light());
        answer(&mut l, None, None, lies(), 1);
        answer(&mut l, None, None, all(), 2);
        assert_eq!(l.status().step, Some(Step::Light("dns".into())));
        // Another network's DNS is not suspected.
        l.network(Some("work".into()), s(3));
        assert!(!l.want().doh);
        l.network(Some("home".into()), s(4));
        assert!(l.want().doh);
        // A lie told again changes nothing: no loop.
        answer(&mut l, None, None, lies(), 5);
        assert_eq!(l.want().light.as_deref(), Some("a"));
    }

    #[test]
    fn offline_waits_and_a_network_wakes_it() {
        let mut l = begun(auto());
        let mut now = 0;
        let mut pauses = Vec::new();
        for _ in 0..7 {
            answer(&mut l, None, None, Found::Offline, now);
            assert_eq!(l.phase(), Phase::Offline);
            assert_eq!(l.want().job, None);
            let at = l.wake().unwrap().as_secs();
            pauses.push(at - now);
            l.tick(s(at - 1), 0);
            assert_eq!(l.want().job, None);
            l.tick(s(at), 0);
            now = at;
        }
        assert_eq!(pauses, [5, 10, 20, 40, 60, 60, 60]);
        answer(&mut l, None, None, Found::Offline, now);
        l.network(None, s(now + 1));
        assert_eq!(l.want().job, None);
        l.network(Some("home".into()), s(now + 2));
        answer(&mut l, None, None, all(), now + 3);
        assert_eq!(l.phase(), Phase::Working);
    }

    #[test]
    fn failing_everywhere_pauses_longer_each_time() {
        let mut l = begun(light());
        let mut now = 1;
        let mut pauses = Vec::new();
        for _ in 0..6 {
            answer(&mut l, None, None, none(), now);
            answer(&mut l, Some("a"), None, none(), now);
            answer(&mut l, Some("b"), None, none(), now);
            assert_eq!(l.phase(), Phase::Failed);
            assert_eq!(l.want().light, None);
            for _ in 0..10 {
                l.strike(Part::Login, s(now));
            }
            assert_eq!(l.want().job, None);
            let at = l.wake().unwrap().as_secs();
            pauses.push(at - now);
            l.tick(s(at), 0);
            now = at;
        }
        assert_eq!(pauses, [60, 120, 300, 600, 1800, 1800]);
    }

    #[test]
    fn a_step_for_a_part_is_kept_and_looked_at_later() {
        let mut l = begun(light());
        answer(&mut l, None, None, parts(true, true, false), 1);
        answer(&mut l, Some("a"), None, none(), 2);
        answer(&mut l, Some("b"), None, parts(true, false, true), 3);
        assert_eq!(l.phase(), Phase::Working);
        assert_eq!(l.want().light, None);
        assert_eq!(l.status().health[&Part::Media], Health::Blocked);
        assert_eq!(l.status().health[&Part::Chat], Health::Works);
        // Pictures failing is no news.
        for _ in 0..9 {
            l.strike(Part::Media, s(4));
        }
        assert_eq!(l.want().job, None);
        l.tick(s(3 + 1800), 0);
        answer(&mut l, None, None, all(), 1900);
    }

    #[test]
    fn dying_connections_start_a_check_but_never_a_tight_loop() {
        let mut l = begun(light());
        answer(&mut l, None, None, all(), 0);
        l.strike(Part::Chat, s(10));
        l.strike(Part::Chat, s(80));
        l.strike(Part::Chat, s(90));
        assert_eq!(l.want().job, None, "too far apart");
        let mut checks = Vec::new();
        for now in 100..3700 {
            l.strike(Part::Chat, s(now));
            if l.want().job.is_some() {
                checks.push(now);
                answer(&mut l, None, None, all(), now);
            }
        }
        assert!((5..12).contains(&checks.len()), "{checks:?}");
        assert!(checks[0] < 103);
        assert!(checks.last().unwrap() - checks[checks.len() - 2] >= 600);
    }

    #[test]
    fn flow_only_with_leave() {
        let mut l = begun(Settings {
            driver: false,
            ..auto()
        });
        answer(&mut l, None, None, none(), 1);
        answer(&mut l, Some("a"), None, none(), 2);
        answer(&mut l, Some("b"), None, none(), 3);
        assert_eq!(l.phase(), Phase::Failed);
        // The user allows it: at once, not after the pause.
        l.settings(auto(), s(4));
        answer(&mut l, None, None, none(), 5);
        answer(&mut l, Some("a"), None, none(), 6);
        answer(&mut l, Some("b"), None, none(), 7);
        list(&mut l, Some(&["X"]), 8);
        answer(&mut l, None, Some("X"), all(), 9);
        assert_eq!(l.status().voice_step, Some(flow("X")));
        assert_eq!(l.memory().networks["home"].step, flow("X"));
        // And takes it back.
        l.settings(light(), s(10));
        assert_eq!(l.want().flow, None);
        answer(&mut l, None, None, all(), 11);
        l.settings(Settings::default(), s(12));
        assert_eq!(l.phase(), Phase::Off);
    }

    #[test]
    fn without_the_service_it_fails_and_asks_again_later() {
        let mut l = begun(auto());
        for (i, light) in [None, Some("a"), Some("b")].into_iter().enumerate() {
            answer(&mut l, light, None, none(), i as u64);
        }
        list(&mut l, None, 4);
        assert_eq!(l.phase(), Phase::Failed);
        l.tick(l.wake().unwrap(), 0);
        for light in [None, Some("a"), Some("b")] {
            answer(&mut l, light, None, none(), 70);
        }
        list(&mut l, Some(&["X", "Y"]), 71);
        // One that does not start is passed over.
        assert_eq!(l.want().flow.as_deref(), Some("X"));
        l.flow_failed("X", false, s(72));
        answer(&mut l, None, Some("Y"), all(), 73);
    }

    #[test]
    fn a_lost_flow_comes_back_with_pauses() {
        let mut l = on_flow();
        let mut now = 10;
        let mut pauses = Vec::new();
        for _ in 0..5 {
            l.flow_lost(s(now));
            assert_eq!(l.want().flow, None);
            assert_eq!(l.want().job, None);
            let at = l.wake().unwrap().as_secs();
            pauses.push(at - now);
            l.tick(s(at), 0);
            answer(&mut l, None, Some("X"), all(), at);
            now = at;
        }
        assert_eq!(pauses, [5, 30, 120, 600, 600]);
    }

    #[test]
    fn a_game_pauses_flow() {
        let mut l = on_flow();
        l.game(true, s(6));
        assert_eq!(l.phase(), Phase::PausedForGame);
        assert_eq!(l.want().flow, None);
        assert_eq!(l.want().job, None);
        l.game(false, s(7));
        answer(&mut l, None, Some("X"), all(), 8);
        // In the middle of a check too.
        for _ in 0..3 {
            l.strike(Part::Chat, s(9));
        }
        assert!(l.want().job.is_some());
        l.game(true, s(10));
        assert_eq!((l.want().flow, l.want().job), (None, None));
        l.game(false, s(11));
        answer(&mut l, None, Some("X"), all(), 12);
        // Not asked for: nothing changes.
        l.settings(
            Settings {
                pause_for_games: false,
                ..auto()
            },
            s(13),
        );
        l.game(true, s(14));
        assert_eq!(l.want().flow.as_deref(), Some("X"));
        // The light steps do not mind a game.
        let mut l = begun(auto());
        l.game(true, s(0));
        answer(&mut l, None, None, none(), 1);
        answer(&mut l, Some("a"), None, all(), 2);
        assert_eq!(l.phase(), Phase::Working);
    }

    #[test]
    fn another_tool_keeps_flow_away() {
        let mut l = on_flow();
        l.other_tool(true, s(6));
        assert_eq!(l.want().flow, None);
        assert_eq!(l.phase(), Phase::OtherTool);
        answer(&mut l, None, None, none(), 7);
        answer(&mut l, Some("a"), None, none(), 8);
        answer(&mut l, Some("b"), None, none(), 9);
        assert_eq!(l.want().job, None);
        assert_eq!(l.want().flow, None);
        assert_eq!(l.phase(), Phase::OtherTool);
        l.other_tool(false, s(10));
        answer(&mut l, None, Some("X"), all(), 11);
        assert_eq!(l.phase(), Phase::Working);
    }

    #[test]
    fn voice_climbs_alone() {
        let mut l = begun(auto());
        answer(&mut l, None, None, all(), 1);
        assert_eq!(l.status().voice_step, Some(Step::Direct));
        no_voice(&mut l, None, None, 20);
        assert_eq!(l.status().voice_step, Some(first_voice_step()));
        assert_eq!(l.status().step, Some(Step::Direct));
        // The old step's failure, reported late.
        l.voice(false, s(19), s(21));
        l.voice(false, s(22), s(22));
        assert_eq!(l.status().voice_step, Some(first_voice_step()));
        for (i, name) in VOICE_RECIPES.iter().enumerate() {
            assert_eq!(l.status().voice_step, Some(Step::Light((*name).into())));
            assert_eq!(l.want().job, None);
            no_voice(&mut l, None, None, 26 + 4 * i as u64);
        }
        list(&mut l, Some(&["X", "Y", "Z"]), 41);
        // Chat does not live with X: Y.
        answer(&mut l, None, Some("X"), parts(true, false, true), 42);
        answer(&mut l, None, Some("Y"), all(), 43);
        no_voice(&mut l, None, Some("Y"), 60);
        answer(&mut l, None, Some("Z"), all(), 61);
        l.voice(true, s(80), s(80));
        let known = &l.memory().networks["home"];
        assert_eq!(
            (&known.step, &known.voice),
            (&Step::Direct, &Some(flow("Z")))
        );
        assert_eq!(l.status().health[&Part::Voice], Health::Works);
        // The next start has Flow for voice from the beginning.
        l.settings(Settings::default(), s(100));
        assert_eq!(l.want().flow, None);
        l.settings(auto(), s(101));
        answer(&mut l, None, Some("Z"), all(), 102);
    }

    #[test]
    fn voice_that_fails_everywhere_pauses_and_gives_chat_its_step_back() {
        let mut l = on_flow();
        no_voice(&mut l, None, Some("X"), 20);
        answer(&mut l, None, Some("Y"), all(), 21);
        no_voice(&mut l, None, Some("Y"), 30);
        assert_eq!(l.want().job, None);
        assert_eq!(
            l.want().flow.as_deref(),
            Some("Y"),
            "Y carries chat as well"
        );
        assert_eq!(l.status().health[&Part::Voice], Health::Blocked);
        // The loader says it once; after the pause it is acted on.
        l.voice(false, s(40), s(40));
        l.tick(s(60), 0);
        assert_eq!(l.want().job, None, "a pause");
        assert_eq!(l.wake(), Some(s(90)));
        l.tick(s(90), 0);
        answer(&mut l, None, Some("Y"), all(), 90);
        answer(&mut l, None, Some("X"), parts(true, false, false), 101);
        assert_eq!(l.want().flow.as_deref(), Some("Y"), "X broke chat");
    }

    #[test]
    fn voice_without_internet_climbs_nothing() {
        let mut l = begun(light());
        answer(&mut l, None, None, all(), 1);
        l.voice(true, s(5), s(5));
        l.voice(false, s(20), s(20));
        answer(&mut l, None, None, Found::Offline, 21);
        assert_eq!(l.phase(), Phase::Offline);
        assert_eq!(l.status().voice_step, Some(Step::Direct));
        l.tick(l.wake().unwrap(), 0);
        answer(&mut l, None, None, all(), 27);
        l.tick(s(60), 0);
        assert_eq!(l.want().job, None, "direct worked here");
        assert_eq!(l.status().voice_step, Some(Step::Direct));
    }

    #[test]
    fn voice_waits_for_the_end_of_a_game_without_checking() {
        let mut l = begun(auto());
        answer(&mut l, None, None, all(), 1);
        l.game(true, s(2));
        // The light steps do not mind the game; after the last of them comes Flow.
        for now in [20, 26, 30, 34] {
            no_voice(&mut l, None, None, now);
        }
        l.voice(false, s(38), s(38));
        for now in 38..4000 {
            l.tick(s(now), 0);
            assert_eq!(l.want().job, None, "at {now}");
        }
        l.game(false, s(4000));
        l.tick(s(4002), 0);
        answer(&mut l, None, None, all(), 4003);
        list(&mut l, Some(&["X"]), 4004);
        answer(&mut l, None, Some("X"), all(), 4005);
    }

    #[test]
    fn the_pause_for_games_switched_while_a_game_runs() {
        let no_pause = Settings {
            pause_for_games: false,
            ..auto()
        };
        let mut l = on_flow();
        for _ in 0..3 {
            l.strike(Part::Chat, s(9));
        }
        l.game(true, s(10));
        assert_eq!((l.want().flow, l.want().job), (None, None));
        l.settings(no_pause, s(11));
        answer(&mut l, None, Some("X"), all(), 12);
        // And on again in the middle of a check: it would be one without Flow.
        for _ in 0..3 {
            l.strike(Part::Chat, s(100));
        }
        assert!(l.want().job.is_some());
        l.settings(auto(), s(101));
        assert_eq!((l.want().flow, l.want().job), (None, None));
        l.game(false, s(102));
        answer(&mut l, None, Some("X"), all(), 103);
    }

    #[test]
    fn voice_failing_while_flow_is_paused_is_not_the_strategys_fault() {
        // Flow for everything, and Flow for voice alone.
        let mut alone = begun(auto());
        alone.voice.step = flow("X");
        alone.voice.worked = true;
        answer(&mut alone, None, Some("X"), all(), 5);
        for (mut l, checks) in [(on_flow(), true), (alone, false)] {
            l.voice(true, s(6), s(6));
            l.game(true, s(10));
            // The loader judges what comes after the game afresh.
            assert_eq!(l.status().voice_step, None);
            l.voice(false, s(20), s(20));
            assert_eq!(l.status().health[&Part::Voice], Health::Blocked);
            l.game(false, s(30));
            if checks {
                answer(&mut l, None, Some("X"), all(), 31);
            }
            l.tick(s(40), 0);
            assert_eq!(l.want().job, None);
            assert_eq!(l.status().voice_step, Some(flow("X")));
            no_voice(&mut l, None, Some("X"), 50);
        }
    }

    #[test]
    fn looking_for_a_better_step_keeps_the_one_in_use() {
        let mut l = begun(light());
        answer(&mut l, None, None, none(), 1);
        answer(&mut l, Some("a"), None, parts(true, true, false), 2);
        answer(&mut l, Some("b"), None, none(), 3);
        assert_eq!(l.phase(), Phase::Working);
        l.tick(s(3 + 1800), 0);
        assert_eq!(l.want().light.as_deref(), Some("a"));
        answer(&mut l, Some("a"), None, parts(true, true, false), 1804);
        for step in [None, Some("b")] {
            assert_eq!(l.want().light.as_deref(), Some("a"));
            answer(&mut l, step, None, none(), 1805);
        }
        assert_eq!(l.want().light.as_deref(), Some("a"));
    }

    #[test]
    fn a_climb_cut_short_by_a_dead_network_begins_anew() {
        let mut l = begun(light());
        // The network dies under the first check and is back before `a` would be judged.
        answer(&mut l, None, None, parts(true, false, false), 1);
        answer(&mut l, Some("a"), None, Found::Offline, 2);
        l.tick(l.wake().unwrap(), 0);
        answer(&mut l, None, None, all(), 8);
        assert_eq!(l.memory().networks["home"].step, Step::Direct);
        // A step that is known to work here is what it begins with.
        l.network(Some("work".into()), s(9));
        answer(&mut l, None, None, none(), 10);
        answer(&mut l, Some("a"), None, all(), 11);
        for _ in 0..3 {
            l.strike(Part::Chat, s(12));
        }
        answer(&mut l, Some("a"), None, parts(true, false, false), 13);
        answer(&mut l, None, None, Found::Offline, 14);
        l.tick(l.wake().unwrap(), 0);
        answer(&mut l, Some("a"), None, all(), 20);
    }

    #[test]
    fn an_old_answer_is_not_listened_to() {
        let mut l = begun(light());
        let old = l.want().job.unwrap().id;
        l.network(Some("work".into()), s(1));
        l.checked(old, all(), s(2));
        assert_eq!(l.phase(), Phase::Checking);
        l.strategies(old, None, s(2));
        l.flow_failed("X", true, s(2));
        l.flow_lost(s(2));
        answer(&mut l, None, None, all(), 3);
    }

    /// Any order of events: no panic, off is off, and time alone never makes it spin.
    #[test]
    fn whatever_happens_it_holds() {
        let mut seed = 7u64;
        let mut dice = move |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let mut l = begun(auto());
        let mut now = 0;
        let mut jobs = 0;
        let mut last = 0;
        for _ in 0..200_000 {
            now += dice(20);
            l.tick(s(now), now);
            let want = l.want();
            match dice(40) {
                0 => {
                    let set = match dice(6) {
                        0 | 1 => light(),
                        2 => Settings {
                            pause_for_games: false,
                            ..auto()
                        },
                        _ => auto(),
                    };
                    l.settings(set, s(now));
                }
                1 => l.settings(Settings::default(), s(now)),
                2 => {
                    let names = [None, Some("home".into()), Some("work".into())];
                    l.network(names[dice(3) as usize].clone(), s(now));
                }
                3 => l.game(dice(2) == 0, s(now)),
                4 => l.other_tool(dice(2) == 0, s(now)),
                5 | 6 => {
                    l.voice(dice(3) == 0, s(now), s(now));
                }
                7..=12 => {
                    l.strike(Part::Chat, s(now));
                }
                13 => l.flow_lost(s(now)),
                14 => {
                    if let Some(name) = want.flow {
                        l.flow_failed(&name, dice(2) == 0, s(now));
                    }
                }
                _ => {
                    if let Some(job) = want.job {
                        if job.id != last {
                            jobs += 1;
                            last = job.id;
                        }
                        match job.ask {
                            Ask::Strategies => {
                                let names = (dice(3) > 0).then(|| vec!["X".into(), "Y".into()]);
                                l.strategies(job.id, names, s(now));
                            }
                            Ask::Check { .. } => {
                                let found = match dice(6) {
                                    0 => Found::Offline,
                                    1 => all(),
                                    2 => lies(),
                                    3 => parts(true, true, false),
                                    _ => none(),
                                };
                                l.checked(job.id, found, s(now));
                            }
                        }
                    }
                }
            }
            let want = l.want();
            if l.is_off() {
                assert_eq!(
                    (want.light, want.flow, want.job, want.doh),
                    (None, None, None, false)
                );
            } else {
                assert!(l.wake().is_none_or(|w| w > s(now) || l.voice.failed));
                // It never stands still for good: it works, asks something, or waits for a time
                // or the end of a game.
                assert!(
                    want.job.is_some()
                        || l.wake().is_some()
                        || matches!(l.state, State::Settled { .. })
                        || l.parked,
                    "stuck in {:?}",
                    l.state
                );
                if !l.set.may_use_flow() || l.other_tool {
                    assert_eq!(want.flow, None);
                }
            }
            if l.parked {
                assert!(l.paused());
            }
        }
        assert!(jobs > 1000);
    }
}
