//! QuestMaster's windows: the quest picker, the dashboard and the consent prompt (the script's
//! `Logger.init` / `render` / `showEmptyState` / `showQuestPicker` and `Consent.ask`), built as
//! plain [`Modal`] data for the loader to draw.
//!
//! One window id ([`WINDOW`]) shows what the engine's phase calls for: the picker while it waits
//! for a selection, the task list while it runs, an empty state with RETRY when there is nothing
//! to show. While it is open it is drawn again whenever what it shows changes, at most every
//! [`REFRESH_MS`] (a trailing timer catches the last change); once the user closes it, it stays
//! closed until they open it again. The consent prompt is a window of its own ([`CONSENT`]) and
//! answers through the same path as `/phoecord quests consent` / `consent-always` / `deny`.
//!
//! What a plain modal draws decides the shapes: `Entry` lines (clickable, highlighted when
//! selected) for the quests to pick, the type filter and the run's options; `Flag` lines (a ✓ or
//! ✕ box, the label, a note under it) for the tasks; `Muted` text for the log in the side pane.
//! `Row` and `Choice` are drawn only on settings pages (a modal shows their label as plain text),
//! so they are not used.

use super::*;
use phoecord_core::modal::{MAX_ROWS, MAX_TEXT};
use phoecord_core::{ButtonTone, CloseReason, Modal, ModalButton, ModalItem, UiEvent};

/// The picker / dashboard window.
pub(super) const WINDOW: &str = "quest_master";
/// The consent prompt.
pub(super) const CONSENT: &str = "quest_master_consent";
/// The title bar button (the script's Vencord toolbox action).
pub(super) const TITLE_BUTTON: &str = "dashboard";
/// The settings page (the script's "Open QuestMaster" button on its settings).
pub(super) const PAGE: &str = "page";
/// The timer that draws a change the throttle held back.
pub(super) const TIMER_TAG: &str = "ui";
/// The shortest time between two draws of the open window (the script ticks every 1 s).
pub(super) const REFRESH_MS: u64 = 1500;
/// Log lines kept for the side pane: one `Muted` part each, so under the side pane's
/// [`phoecord_core::modal::MAX_PARTS`].
pub(super) const LOG_LINES: usize = 30;
/// Time between the claims of CLAIM ALL, as the request queue spaces its calls.
const CLAIM_GAP_MS: u64 = 1500;
/// The longest quest or app name shown; longer ones end in an ellipsis.
const NAME_CHARS: usize = 64;
const LOG_CHARS: usize = 300;
/// The longest list of names in one alert.
const NAMES_CHARS: usize = 600;
/// Task lines drawn: each may take a second line (its claim), both under [`MAX_ROWS`].
const MAX_TASKS: usize = MAX_ROWS / 2 - 8;
/// Quest lines drawn in the picker.
const MAX_PICKS: usize = MAX_ROWS - 16;
const KINDS: [Kind; 4] = [Kind::Video, Kind::Game, Kind::Stream, Kind::Achievement];
/// The colour of a claim line (the script's success green).
const CLAIM_GREEN: u32 = 0x3BA55C;
/// How large a window may be, roughly as JSON: the proxy hands a window to the loader as one line
/// of its pipe, at most 64 KiB, and refuses a larger one. [`fit`] keeps a margin under that.
pub(super) const WINDOW_BUDGET: usize = 48 * 1024;
/// What one item costs beyond its texts once encoded (field names, quotes, a colour, a flag).
const ITEM_COST: usize = 96;

/// About how many bytes `m` takes once encoded for the loader's pipe.
pub(super) fn window_bytes(m: &Modal) -> usize {
    let item = |i: &ModalItem| -> usize {
        ITEM_COST
            + match i {
                ModalItem::Text(t) | ModalItem::Muted(t) | ModalItem::Alert(t) => t.len(),
                ModalItem::Field { id, label } => id.len() + label.len(),
                ModalItem::Image { url, .. } => url.len(),
                ModalItem::Row {
                    action,
                    title,
                    detail,
                    tag,
                } => action.len() + title.len() + detail.len() + tag.len(),
                ModalItem::Choice {
                    action,
                    label,
                    options,
                    ..
                } => {
                    action.len() + label.len() + options.iter().map(|o| o.len() + 8).sum::<usize>()
                }
                ModalItem::Entry {
                    action,
                    label,
                    icon,
                    ..
                } => action.len() + label.len() + icon.as_ref().map_or(0, String::len),
                ModalItem::Flag {
                    label, info, note, ..
                } => {
                    label.len()
                        + info.as_ref().map_or(0, String::len)
                        + note.as_ref().map_or(0, String::len)
                }
                _ => 0,
            }
    };
    m.id.len()
        + m.title.len()
        + m.body.iter().chain(&m.side).map(item).sum::<usize>()
        + m.buttons
            .iter()
            .map(|b| ITEM_COST + b.id.len() + b.label.len())
            .sum::<usize>()
}

/// `m` cut to [`WINDOW_BUDGET`]: the oldest log lines of the side pane go first (they are drawn
/// newest first), then the last lines of the body. The title and the buttons always stay.
pub(super) fn fit(mut m: Modal) -> Modal {
    while window_bytes(&m) > WINDOW_BUDGET {
        if m.side.pop().is_none() && m.body.pop().is_none() {
            break;
        }
    }
    m
}

/// The run's options the picker offers (the script's picker toggles), taken from the settings
/// each time a new picker opens and applied to the run on START.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Opts {
    pub(super) enroll: bool,
    pub(super) claim: bool,
    pub(super) delay: bool,
    pub(super) games: usize,
    pub(super) videos: usize,
    pub(super) hide: bool,
}

/// What the windows remember between draws.
#[derive(Default)]
pub(super) struct Ui {
    /// The user has the window open (and has not closed it since).
    pub(super) open: bool,
    /// The last window given to the host, and when.
    drawn: Option<Modal>,
    pub(super) drawn_at: Option<u64>,
    /// A [`TIMER_TAG`] timer is pending.
    pub(super) timer: bool,
    /// The picker's checked quests, and the picker they belong to.
    pub(super) picks: BTreeSet<String>,
    picks_for: Vec<String>,
    /// The picker's type filter; `None` is All.
    pub(super) filter: Option<Kind>,
    pub(super) opts: Opts,
    /// The last log lines, oldest first.
    pub(super) log: VecDeque<String>,
    /// The app the open consent prompt asks about.
    consent: Option<String>,
    /// The user asked for the window (a click or `open`), not `autoStart`: a window that cannot
    /// be shown is then also said in a notification, once.
    asked: bool,
}

impl Ui {
    /// A line the script would add to its log box (debug lines are not shown there).
    pub(super) fn note(&mut self, line: &str) {
        self.log.push_back(clip(line, LOG_CHARS));
        while self.log.len() > LOG_LINES {
            self.log.pop_front();
        }
    }
}

/// Whether to draw the open window now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Redraw {
    Now,
    /// After this many ms (a timer is set).
    Later(u64),
    Skip,
}

/// Draw at once when the user acted (`force`) or the last draw is [`REFRESH_MS`] old; otherwise
/// once the throttle allows, unless a timer for that is already pending. Nothing changed: skip.
pub(super) fn redraw(
    changed: bool,
    force: bool,
    now: u64,
    last: Option<u64>,
    timer: bool,
) -> Redraw {
    if !changed {
        return Redraw::Skip;
    }
    match last.map(|at| now.saturating_sub(at)) {
        _ if force => Redraw::Now,
        None => Redraw::Now,
        Some(since) if since >= REFRESH_MS => Redraw::Now,
        Some(_) if timer => Redraw::Skip,
        Some(since) => Redraw::Later(REFRESH_MS - since),
    }
}

/// A button of the consent prompt: `(yes, remember)`.
pub(super) fn consent_choice(action: &str) -> Option<(bool, bool)> {
    match action {
        "yes" => Some((true, false)),
        "always" => Some((true, true)),
        "no" => Some((false, false)),
        _ => None,
    }
}

/// The consent prompt closed: Escape or a click outside is Cancel (the script's overlay); a
/// button already answered, a replacement is not an answer.
pub(super) fn consent_closed(reason: CloseReason) -> Option<(bool, bool)> {
    match reason {
        CloseReason::Escape | CloseReason::Outside => Some((false, false)),
        _ => None,
    }
}

/// One line of text at most `max` characters long: whitespace runs (line breaks included)
/// become one space, and a longer text is cut at a word boundary when one is near, with `…`.
pub(super) fn clip(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        return s;
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    let base = match cut.rfind(' ') {
        Some(i) if cut[..i].chars().count() >= max / 2 => &cut[..i],
        _ => cut.as_str(),
    };
    format!("{}…", base.trim_end())
}

/// How a task card reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    Running,
    Queued,
    Waiting,
    Done,
    Claimable,
    Claiming,
    Claimed,
    Failed,
    Action(Hint),
}

/// What an "action required" task needs from the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hint {
    Enroll,
    Captcha,
    Consent,
}

impl Look {
    fn key(self) -> &'static str {
        match self {
            Look::Running => "qm-ui-st-running",
            Look::Queued => "qm-ui-st-queued",
            Look::Waiting => "qm-ui-st-waiting",
            Look::Done => "qm-ui-st-done",
            Look::Claimable => "qm-ui-st-claimable",
            Look::Claiming => "qm-ui-st-claiming",
            Look::Claimed => "qm-ui-st-claimed",
            Look::Failed => "qm-ui-st-failed",
            Look::Action(_) => "qm-ui-st-action",
        }
    }

    /// The task's box: ✓ when its quest is done, ✕ when it failed.
    fn mark(self) -> Option<bool> {
        match self {
            Look::Done | Look::Claimable | Look::Claiming | Look::Claimed => Some(true),
            Look::Action(Hint::Captcha) => Some(true),
            Look::Failed => Some(false),
            _ => None,
        }
    }
}

/// A card's status, the script's order of checks: enrolment, claim, then the task's state. A
/// task waiting for the consent prompt needs the user too.
pub(super) fn look(c: &Card, consent: bool) -> Look {
    if c.enroll_required {
        return Look::Action(Hint::Enroll);
    }
    if consent {
        return Look::Action(Hint::Consent);
    }
    if c.claimable {
        return match c.claim {
            ClaimState::Failed => Look::Action(Hint::Captcha),
            ClaimState::Waiting => Look::Claiming,
            ClaimState::None => Look::Claimable,
        };
    }
    match c.status {
        Status::Queue => Look::Queued,
        Status::Pending => Look::Waiting,
        Status::Running => Look::Running,
        Status::Completed => Look::Done,
        Status::Claimed => Look::Claimed,
        Status::Failed => Look::Failed,
    }
}

/// The dashboard's order: running by progress, then queued, failed, done; ties by age.
pub(super) fn sorted_cards(cards: &BTreeMap<String, Card>) -> Vec<(&String, &Card)> {
    let mut out: Vec<(&String, &Card)> = cards.iter().collect();
    let rank = |c: &Card| match c.status {
        Status::Completed | Status::Claimed => 3,
        Status::Failed => 2,
        Status::Queue | Status::Pending => 1,
        Status::Running => 0,
    };
    let pct = |c: &Card| if c.max > 0.0 { c.cur / c.max } else { 0.0 };
    out.sort_by(|a, b| {
        rank(a.1)
            .cmp(&rank(b.1))
            .then(
                pct(b.1)
                    .partial_cmp(&pct(a.1))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
            .then(a.1.order.cmp(&b.1.order))
    });
    out
}

/// Tasks whose reward can be claimed now, in the dashboard's order.
pub(super) fn claimable(st: &Engine) -> Vec<String> {
    sorted_cards(&st.cards)
        .into_iter()
        .filter(|(_, c)| c.claimable && c.claim == ClaimState::None)
        .map(|(id, _)| id.clone())
        .collect()
}

/// `45% · 6/15 min`: minutes for whole-minute targets of two minutes or more, seconds
/// otherwise, a plain count for achievements. A done task is full.
pub(super) fn progress(host: &dyn Host, kind: Kind, cur: f64, max: f64, done: bool) -> String {
    let max = max.max(0.0);
    let cur = if done { max } else { cur.clamp(0.0, max) };
    let pct = if done {
        100
    } else if max > 0.0 {
        ((cur / max) * 100.0).floor() as u32
    } else {
        0
    };
    let (key, cur, max) = if kind == Kind::Achievement {
        ("qm-ui-progress-count", cur.floor(), max.round())
    } else if max >= 120.0 && max % 60.0 == 0.0 {
        ("qm-ui-progress-min", (cur / 60.0).floor(), max / 60.0)
    } else {
        ("qm-ui-progress-sec", cur.floor(), max.round())
    };
    host.t(
        key,
        &[
            ("pct", &pct.to_string()),
            ("cur", &n(cur)),
            ("max", &n(max)),
        ],
    )
}

fn kind_key(kind: Kind) -> &'static str {
    match kind {
        Kind::Video => "qm-ui-type-video",
        Kind::Game => "qm-ui-type-game",
        Kind::Stream => "qm-ui-type-stream",
        Kind::Activity => "qm-ui-type-activity",
        Kind::Achievement => "qm-ui-type-achievement",
    }
}

fn kind_named(name: &str) -> Option<Kind> {
    KINDS
        .into_iter()
        .find(|k| k.label().eq_ignore_ascii_case(name))
}

/// The picker's dot: the script's colour of the reward type.
fn reward_color(label: &str) -> u32 {
    match label {
        "IN-GAME" => 0xE67E22,
        "AVATAR DECORATION" => 0xA358F2,
        "ORBS" => 0x5865F2,
        _ => 0x949BA4,
    }
}

/// A picker quest: id, name, type, reward type, reward.
type Item = (String, String, Kind, &'static str, String);

/// The quests of the open picker that are still open.
fn pick_items(st: &Engine) -> Vec<Item> {
    st.picker_items()
        .into_iter()
        .filter(|i| st.picker.contains(&i.0))
        .collect()
}

fn visible<'a>(st: &Engine, items: &'a [Item]) -> Vec<&'a Item> {
    items
        .iter()
        .filter(|i| st.ui.filter.is_none_or(|k| i.2 == k))
        .collect()
}

fn title(host: &dyn Host) -> String {
    host.t("qm-ui-title", &[("version", PLUGIN_VERSION)])
}

fn names(cards: &[&Card]) -> String {
    let list: Vec<String> = cards
        .iter()
        .map(|c| format!("\"{}\"", clip(&c.name, NAME_CHARS)))
        .collect();
    clip(&list.join(", "), NAMES_CHARS)
}

fn entry(action: String, label: String, color: Option<u32>, selected: bool) -> ModalItem {
    ModalItem::Entry {
        action,
        label: clip(&label, MAX_TEXT),
        color,
        icon: None,
        selected,
    }
}

/// The log, newest first (the pane opens at its top).
fn with_log(mut m: Modal, st: &Engine, host: &dyn Host) -> Modal {
    if st.ui.log.is_empty() {
        return m.with_side(ModalItem::Muted(host.t("qm-ui-log-empty", &[])));
    }
    for line in st.ui.log.iter().rev() {
        m = m.with_side(ModalItem::Muted(line.clone()));
    }
    m
}

fn close_button(host: &dyn Host) -> ModalButton {
    ModalButton::new("close", host.t("qm-ui-close", &[])).tone(ButtonTone::Corner)
}

/// The window for the engine's phase.
pub(super) fn window(st: &Engine, host: &dyn Host) -> Modal {
    // RETRY stops, then opens again 1.1 s later: loading in between, not "not running".
    let reopening = st.tags.iter().any(|t| t.split('|').nth(1) == Some("open"));
    match st.phase {
        Phase::Idle if !reopening => empty_state(st, host, "qm-ui-empty-stopped"),
        Phase::Idle | Phase::Loading => with_log(
            Modal::new(WINDOW, title(host))
                .with(ModalItem::Muted(host.t("qm-ui-phase-loading", &[])))
                .button(close_button(host)),
            st,
            host,
        ),
        Phase::Picker => picker(st, host),
        Phase::Running => dashboard(st, host),
        Phase::Finished if st.cards.values().any(|c| c.claimable) => dashboard(st, host),
        Phase::Finished => {
            let key = if st.selected.is_empty() {
                nothing_to_pick(st)
            } else if !st.skipped.is_empty() {
                "qm-ui-empty-failed"
            } else {
                "qm-ui-empty-finished"
            };
            empty_state(st, host, key)
        }
    }
}

/// Why the picker never opened.
fn nothing_to_pick(st: &Engine) -> &'static str {
    if st.quests.is_empty() {
        "qm-ui-empty-no-quests"
    } else if !st.open_quests().is_empty() && st.picker_items().is_empty() {
        "qm-ui-empty-unsupported"
    } else {
        "qm-ui-empty-none"
    }
}

/// The script's `showEmptyState`: why there is nothing to show, and RETRY.
fn empty_state(st: &Engine, host: &dyn Host, key: &str) -> Modal {
    let phase = match st.phase {
        Phase::Idle => host.t("qm-ui-phase-idle", &[]),
        _ => host.t("qm-ui-phase-finished", &[("n", &st.loop_n.to_string())]),
    };
    let mut m = Modal::new(WINDOW, title(host))
        .with(ModalItem::Muted(phase))
        .text(host.t(key, &[]))
        .button(
            ModalButton::new("retry", host.t("qm-ui-retry", &[]))
                .tone(ButtonTone::Primary)
                .keep_open(),
        );
    if st.active() {
        m = m.button(ModalButton::new("stop", host.t("qm-ui-stop", &[])).tone(ButtonTone::Danger));
    }
    with_log(m.button(close_button(host)), st, host)
}

/// The script's `showQuestPicker`: the quests (all checked at first), the type filter and the
/// run's options in the side pane, START.
fn picker(st: &Engine, host: &dyn Host) -> Modal {
    let ui = &st.ui;
    let items = pick_items(st);
    let shown = visible(st, &items);
    let picked = shown.iter().filter(|i| ui.picks.contains(&i.0)).count();
    let mut m = Modal::new(WINDOW, title(host))
        .with(ModalItem::Muted(host.t("qm-ui-phase-picker", &[])))
        .with(ModalItem::Muted(host.t(
            "qm-ui-picker-count",
            &[
                ("shown", &shown.len().to_string()),
                ("picked", &picked.to_string()),
            ],
        )));
    for (id, name, kind, label, reward) in shown.iter().take(MAX_PICKS).copied() {
        let on = ui.picks.contains(id);
        let key = if on {
            "qm-ui-picker-line-on"
        } else {
            "qm-ui-picker-line"
        };
        let line = host.t(
            key,
            &[
                ("name", &clip(name, NAME_CHARS)),
                ("type", &host.t(kind_key(*kind), &[])),
                ("reward", &clip(reward, NAME_CHARS)),
            ],
        );
        m = m.with(entry(
            format!("pick:{id}"),
            line,
            Some(reward_color(label)),
            on,
        ));
    }
    if shown.len() > MAX_PICKS {
        let more = (shown.len() - MAX_PICKS).to_string();
        m = m.with(ModalItem::Muted(
            host.t("qm-ui-picker-more", &[("count", &more)]),
        ));
    }
    if shown.is_empty() {
        m = m.with(ModalItem::Muted(host.t("qm-ui-picker-none-type", &[])));
    } else if picked == 0 {
        m = m.with(ModalItem::Muted(host.t("qm-ui-picker-none-picked", &[])));
    }
    // The type filter, only when there is more than one type (as the script's).
    let kinds: Vec<Kind> = KINDS
        .into_iter()
        .filter(|k| items.iter().any(|i| i.2 == *k))
        .collect();
    if kinds.len() > 1 {
        m = m
            .with_side(ModalItem::Muted(host.t("qm-ui-filter-title", &[])))
            .with_side(entry(
                "filter:all".into(),
                host.t("qm-ui-type-all", &[("count", &items.len().to_string())]),
                None,
                ui.filter.is_none(),
            ));
        for k in kinds {
            let count = items.iter().filter(|i| i.2 == k).count().to_string();
            let line = host.t(
                "qm-ui-filter-line",
                &[("type", &host.t(kind_key(k), &[])), ("count", &count)],
            );
            m = m.with_side(entry(
                format!("filter:{}", k.label().to_ascii_lowercase()),
                line,
                None,
                ui.filter == Some(k),
            ));
        }
    }
    m = m.with_side(ModalItem::Muted(host.t("qm-ui-options-title", &[])));
    // The settings' own names, in the settings' order.
    for (key, label, on) in [
        ("enroll", "setting-auto-enroll", ui.opts.enroll),
        ("claim", "setting-auto-claim", ui.opts.claim),
        ("delay", "setting-random-delay", ui.opts.delay),
    ] {
        let label = host.t(label, &[]);
        let line = if on {
            host.t("qm-ui-opt-on", &[("label", &label)])
        } else {
            label
        };
        m = m.with_side(entry(format!("opt:{key}"), line, None, on));
    }
    // The two limits: a click steps the number up, from the most back to 1.
    for (key, label, n) in [
        ("games", "setting-concurrent-games", ui.opts.games),
        ("videos", "setting-concurrent-videos", ui.opts.videos),
    ] {
        let line = host.t(
            "qm-ui-opt-number",
            &[("label", &host.t(label, &[])), ("n", &n.to_string())],
        );
        m = m.with_side(entry(format!("opt:{key}"), line, None, false));
    }
    let label = host.t("setting-hide-activity", &[]);
    let line = if ui.opts.hide {
        host.t("qm-ui-opt-on", &[("label", &label)])
    } else {
        label
    };
    m = m.with_side(entry("opt:hide".into(), line, None, ui.opts.hide));
    let all_on = !shown.is_empty() && picked == shown.len();
    let toggle = if all_on {
        "qm-ui-select-none"
    } else {
        "qm-ui-select-all"
    };
    m.button(
        ModalButton::new(
            "start",
            host.t("qm-ui-start", &[("count", &picked.to_string())]),
        )
        .tone(ButtonTone::Primary)
        .keep_open(),
    )
    .button(ModalButton::new("all", host.t(toggle, &[])).keep_open())
    .button(close_button(host))
}

/// The script's `render`: the phase, what needs the user, one line per task, the log.
fn dashboard(st: &Engine, host: &dyn Host) -> Modal {
    let phase = match st.phase {
        Phase::Finished => "qm-ui-phase-finished",
        _ => "qm-ui-phase-running",
    };
    let mut m = Modal::new(WINDOW, title(host)).with(ModalItem::Muted(
        host.t(phase, &[("n", &st.loop_n.to_string())]),
    ));
    let waiting = st.consent_wait.as_ref().map(|(qid, _)| qid.as_str());
    if let Some((_, app)) = &st.consent_wait {
        let label = app_label(st, host, app);
        m = m.with(ModalItem::Alert(
            host.t("qm-ui-alert-consent", &[("app", &label)]),
        ));
    }
    let cards = sorted_cards(&st.cards);
    let enroll: Vec<&Card> = cards
        .iter()
        .filter(|(_, c)| c.enroll_required)
        .map(|(_, c)| *c)
        .collect();
    if !enroll.is_empty() {
        m = m.with(ModalItem::Alert(
            host.t("qm-ui-alert-enroll", &[("names", &names(&enroll))]),
        ));
    }
    let captcha: Vec<&Card> = cards
        .iter()
        .filter(|(_, c)| c.claimable && c.claim == ClaimState::Failed)
        .map(|(_, c)| *c)
        .collect();
    if !captcha.is_empty() {
        m = m.with(ModalItem::Alert(
            host.t("qm-ui-alert-captcha", &[("names", &names(&captcha))]),
        ));
    }
    if cards.is_empty() {
        m = m.with(ModalItem::Muted(host.t("qm-ui-waiting", &[])));
    }
    for (id, c) in cards.iter().take(MAX_TASKS) {
        let look = look(c, waiting == Some(id.as_str()));
        let name = clip(&c.name, NAME_CHARS);
        let label = host.t(
            "qm-ui-task-line",
            &[("status", &host.t(look.key(), &[])), ("name", &name)],
        );
        let kind = host.t(kind_key(c.kind), &[]);
        let done = look.mark() == Some(true);
        let prog = progress(host, c.kind, c.cur, c.max, done);
        let note = match look {
            Look::Action(hint) => {
                let hint = match hint {
                    Hint::Enroll => "qm-ui-hint-enroll",
                    Hint::Captcha => "qm-ui-hint-captcha",
                    Hint::Consent => "qm-ui-hint-consent",
                };
                host.t(
                    "qm-ui-task-note-hint",
                    &[
                        ("type", &kind),
                        ("progress", &prog),
                        ("hint", &host.t(hint, &[])),
                    ],
                )
            }
            _ => host.t("qm-ui-task-note", &[("type", &kind), ("progress", &prog)]),
        };
        m = m.with(ModalItem::Flag {
            label: clip(&label, MAX_TEXT),
            state: look.mark(),
            info: None,
            note: Some(clip(&note, MAX_TEXT)),
        });
        if look == Look::Claimable {
            m = m.with(entry(
                format!("claim:{id}"),
                host.t("qm-ui-claim-line", &[("name", &name)]),
                Some(CLAIM_GREEN),
                false,
            ));
        }
    }
    if cards.len() > MAX_TASKS {
        let more = (cards.len() - MAX_TASKS).to_string();
        m = m.with(ModalItem::Muted(host.t("qm-ui-more", &[("count", &more)])));
    }
    let claim = claimable(st).len();
    if claim > 0 {
        m = m.button(
            ModalButton::new(
                "claim_all",
                host.t("qm-ui-claim-all", &[("count", &claim.to_string())]),
            )
            .tone(ButtonTone::Primary)
            .keep_open(),
        );
    }
    let m = m
        .button(ModalButton::new("retry", host.t("qm-ui-retry", &[])).keep_open())
        .button(ModalButton::new("stop", host.t("qm-ui-stop", &[])).tone(ButtonTone::Danger))
        .button(close_button(host));
    with_log(m, st, host)
}

/// `Name (id)` when the app's name is known, else `App id` (the script's label).
fn app_label(st: &Engine, host: &dyn Host, app: &str) -> String {
    let name = st
        .consent_wait
        .as_ref()
        .and_then(|(qid, _)| st.runs.get(qid))
        .and_then(|r| r.bypass.as_ref())
        .and_then(|b| b.app_name.clone());
    match name {
        Some(name) => host.t(
            "qm-ui-consent-app-named",
            &[("name", &clip(&name, NAME_CHARS)), ("id", app)],
        ),
        None => host.t("qm-ui-consent-app-id", &[("id", app)]),
    }
}

/// The script's `Consent.ask` overlay.
pub(super) fn consent(st: &Engine, host: &dyn Host, app: &str) -> Modal {
    let scopes = bypass::SCOPES.join(", ");
    Modal::new(CONSENT, host.t("qm-consent-title", &[]))
        .text(host.t("qm-ui-consent-intro", &[]))
        .text(app_label(st, host, app))
        .with(ModalItem::Muted(
            host.t("qm-ui-consent-scopes", &[("scopes", &scopes)]),
        ))
        .with(ModalItem::Alert(host.t("qm-ui-consent-warning", &[])))
        .with(ModalItem::Muted(host.t("qm-ui-consent-timeout", &[])))
        .button(ModalButton::new("yes", host.t("qm-ui-consent-yes", &[])).tone(ButtonTone::Primary))
        .button(ModalButton::new(
            "always",
            host.t("qm-ui-consent-always", &[]),
        ))
        .button(ModalButton::new("no", host.t("qm-ui-consent-no", &[])))
}

impl Engine {
    /// A click on the title bar button or the settings page, or `/phoecord quests open`: show
    /// the window, starting QuestMaster (the picker) when it is not running.
    pub(super) fn ui_show(&mut self, host: &mut dyn Host) {
        self.ui_show_as(host, false);
    }

    fn ui_show_as(&mut self, host: &mut dyn Host, asked: bool) {
        self.ui.open = true;
        self.ui.asked = asked;
        self.ui.drawn = None;
        // The first draw is never held back by the throttle of an earlier one.
        self.ui.drawn_at = None;
        // Another account is on screen now: its quests, unless a run is on.
        let me = host.self_id();
        if matches!(self.phase, Phase::Picker | Phase::Finished)
            && me.is_some()
            && me != self.listed_for
        {
            self.stop(host);
            self.ui.open = true;
        }
        if !self.active() {
            self.open(host, None);
        }
    }

    /// The user asked for the window: [`Engine::ui_show`], and a notification if it cannot be
    /// shown.
    pub(super) fn ui_ask(&mut self, host: &mut dyn Host, from: &str) {
        // Said for the live checks: a click that reached the plugin (one per click).
        let line = host.t("qm-ui-asked", &[("from", from)]);
        host.log(&line);
        self.ui_show_as(host, true);
    }

    pub(super) fn ui_event(&mut self, host: &mut dyn Host, event: UiEvent<'_>) {
        match event {
            UiEvent::TitleBarAction {
                entry: TITLE_BUTTON,
                ..
            } => self.ui_ask(host, "title_bar"),
            UiEvent::SettingsPageAction { entry: PAGE } => self.ui_ask(host, "settings_page"),
            UiEvent::ModalAction {
                modal: WINDOW,
                action,
            } => self.ui_press(host, action),
            UiEvent::ModalAction {
                modal: CONSENT,
                action,
            } => {
                if let Some(answer) = consent_choice(action) {
                    self.ui.consent = None;
                    self.ui_consent(host, answer);
                }
            }
            UiEvent::ModalClosed {
                modal: WINDOW,
                reason,
            } if reason != CloseReason::Replaced => {
                self.ui.open = false;
                self.ui.drawn = None;
            }
            UiEvent::ModalClosed {
                modal: CONSENT,
                reason,
            } if reason != CloseReason::Replaced => {
                self.ui.consent = None;
                if let Some(answer) = consent_closed(reason) {
                    self.ui_consent(host, answer);
                }
            }
            _ => return,
        }
        self.ui_sync(host, true);
    }

    /// A button or a line of the window.
    fn ui_press(&mut self, host: &mut dyn Host, action: &str) {
        match action {
            "close" => {
                self.ui.open = false;
                self.ui.drawn = None;
            }
            "stop" => {
                self.ui.open = false;
                self.ui.drawn = None;
                self.stop(host);
            }
            "retry" => {
                self.pending.push(Cmd::Retry);
                self.run_cmds(host);
            }
            "start" => self.ui_start(host),
            "all" => {
                let items = pick_items(self);
                let shown: Vec<String> = visible(self, &items)
                    .into_iter()
                    .map(|i| i.0.clone())
                    .collect();
                if shown.iter().all(|id| self.ui.picks.contains(id)) {
                    for id in &shown {
                        self.ui.picks.remove(id);
                    }
                } else {
                    self.ui.picks.extend(shown);
                }
            }
            "claim_all" => {
                for (i, id) in claimable(self).into_iter().enumerate() {
                    self.ui_claim(host, &id, i as u64 * CLAIM_GAP_MS);
                }
            }
            other => {
                if let Some(id) = other.strip_prefix("pick:") {
                    if !self.ui.picks.remove(id) && self.picker.iter().any(|p| p == id) {
                        self.ui.picks.insert(id.to_string());
                    }
                } else if let Some(name) = other.strip_prefix("filter:") {
                    self.ui.filter = kind_named(name);
                } else if let Some(opt) = other.strip_prefix("opt:") {
                    let o = &mut self.ui.opts;
                    match opt {
                        "enroll" => o.enroll = !o.enroll,
                        "claim" => o.claim = !o.claim,
                        "delay" => o.delay = !o.delay,
                        "hide" => o.hide = !o.hide,
                        "games" => o.games = o.games % MAX_GAMES + 1,
                        "videos" => o.videos = o.videos % MAX_VIDEOS + 1,
                        _ => {}
                    }
                } else if let Some(id) = other.strip_prefix("claim:") {
                    self.ui_claim(host, id, 0);
                }
            }
        }
    }

    /// The picker's START: the checked quests the filter shows, with the picker's options.
    fn ui_start(&mut self, host: &mut dyn Host) {
        if self.phase != Phase::Picker {
            return;
        }
        let items = pick_items(self);
        let chosen: BTreeSet<String> = visible(self, &items)
            .into_iter()
            .filter(|i| self.ui.picks.contains(&i.0))
            .map(|i| i.0.clone())
            .collect();
        if chosen.is_empty() {
            return;
        }
        let o = self.ui.opts;
        self.auto_enroll = o.enroll;
        self.auto_claim = o.claim;
        self.random_delay = o.delay;
        self.games_at_once = o.games;
        self.videos_at_once = o.videos;
        self.spoof.lock().hide_activity = o.hide;
        self.choose(host, Sel::Many(chosen));
    }

    /// CLAIM REWARD on one task, now (the `claim` command's path) or after `delay` ms.
    fn ui_claim(&mut self, host: &mut dyn Host, id: &str, delay: u64) {
        let Some(c) = self.cards.get_mut(id) else {
            return;
        };
        if !c.claimable || c.claim != ClaimState::None {
            return;
        }
        c.claim = ClaimState::Waiting;
        if delay == 0 {
            self.pending.push(Cmd::Claim(id.to_string()));
            self.run_cmds(host);
        } else {
            let name = c.name.clone();
            self.claims
                .insert(id.to_string(), ClaimJob { name, manual: true });
            self.after(host, delay, "claim", id);
        }
    }

    /// The consent prompt's answer, through the `consent` command's path.
    fn ui_consent(&mut self, host: &mut dyn Host, (yes, remember): (bool, bool)) {
        let Some((_, app)) = self.consent_wait.clone() else {
            return;
        };
        self.pending.push(Cmd::Consent {
            app: Some(app),
            yes,
            remember,
        });
        self.run_cmds(host);
    }

    /// A new picker: every quest checked, no filter, the options from the settings.
    fn ui_sync_picker(&mut self) {
        if self.ui.picks_for == self.picker {
            return;
        }
        self.ui.picks_for = self.picker.clone();
        self.ui.picks = self.picker.iter().cloned().collect();
        self.ui.filter = None;
        self.ui.opts = Opts {
            enroll: self.auto_enroll,
            claim: self.auto_claim,
            delay: self.random_delay,
            games: self.games_at_once,
            videos: self.videos_at_once,
            hide: self.spoof.lock().hide_activity,
        };
    }

    /// The consent prompt follows the engine: open while it waits, gone once answered.
    fn ui_sync_consent(&mut self, host: &mut dyn Host) {
        let want = self.consent_wait.as_ref().map(|(_, app)| app.clone());
        if want == self.ui.consent {
            return;
        }
        match want {
            None => {
                host.close_modal(CONSENT);
                self.ui.consent = None;
            }
            Some(app) => {
                let modal = consent(self, &*host, &app);
                match host.open_modal(modal) {
                    Ok(()) => self.ui.consent = Some(app),
                    // The `consent` command still answers; the engine already logged the ask.
                    Err(e) => self.say(host, Lvl::Warn, "qm-ui-no-window", &[("error", &e)]),
                }
            }
        }
    }

    /// After every event: the consent prompt, then the open window when it changed.
    pub(super) fn ui_sync(&mut self, host: &mut dyn Host, force: bool) {
        self.ui_sync_consent(host);
        if !self.ui.open || self.ui.consent.is_some() {
            return;
        }
        self.ui_sync_picker();
        let modal = fit(window(self, &*host));
        let changed = self.ui.drawn.as_ref() != Some(&modal);
        let now = self.now();
        match redraw(changed, force, now, self.ui.drawn_at, self.ui.timer) {
            Redraw::Skip => {}
            Redraw::Later(ms) => {
                if host.schedule(ms, TIMER_TAG).is_ok() {
                    self.ui.timer = true;
                }
            }
            Redraw::Now => match host.open_modal(modal.clone()) {
                Ok(()) => {
                    self.ui.drawn = Some(modal);
                    self.ui.drawn_at = Some(now);
                    // Once per ask, for the live checks: the window left the plugin.
                    if std::mem::take(&mut self.ui.asked) {
                        let line = host.t("qm-ui-window-sent", &[]);
                        host.log(&line);
                    }
                }
                // The host draws no windows: the commands and the log remain. Say why, once per
                // try, so a window that never shows is not silent.
                Err(e) => {
                    self.ui.open = false;
                    self.ui.drawn = None;
                    self.say(host, Lvl::Warn, "qm-ui-no-window", &[("error", &e)]);
                    if std::mem::take(&mut self.ui.asked) {
                        let title = host.t("qm-notify-title", &[]);
                        let body = host.t("qm-ui-no-window", &[("error", &e)]);
                        host.notify(&title, &body);
                    }
                }
            },
        }
    }
}
