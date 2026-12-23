//! What the Bypass tab shows and writes (experimental, `docs/BYPASS.md`), without any drawing:
//! `bypass-status.json` read so that a newer version's values never break it, the texts for it,
//! and `[bypass]` written into `config.toml` with the rest of the file left as it is.

use anyhow::{Context as _, Result};
use phoecord_bypass::{Health, Mode, Part, Phase, STATUS_STALE_SECS, Settings, Step};
use serde_json::Value;
use std::path::Path;

/// A value of the status file: known, or from a newer version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Known<T> {
    Is(T),
    Newer,
}

/// The status file as far as this window understands it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub phase: Known<Phase>,
    pub step: Option<StepSeen>,
    pub voice_step: Option<StepSeen>,
    /// The parts of [`PARTS`], in that order.
    pub health: [Known<Health>; 4],
    pub tried: u32,
    pub of: u32,
    pub at: u64,
}

/// A step of the ladder, or what a newer version calls one this window does not know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepSeen {
    Is(Step),
    /// Its name as the file has it; may be empty.
    Newer(String),
}

fn step_seen(v: &Value) -> StepSeen {
    if let Known::Is(s) = known(v) {
        return StepSeen::Is(s);
    }
    let word = |k: &str| v.get(k).and_then(Value::as_str);
    let name = word("name").or_else(|| word("step")).or_else(|| v.as_str());
    StepSeen::Newer(name.unwrap_or_default().trim().to_string())
}

pub const PARTS: [(Part, &str, &str); 4] = [
    (Part::Login, "login", "gui-bypass-part-login"),
    (Part::Chat, "chat", "gui-bypass-part-chat"),
    (Part::Media, "media", "gui-bypass-part-media"),
    (Part::Voice, "voice", "gui-bypass-part-voice"),
];

fn known<T: serde::de::DeserializeOwned>(v: &Value) -> Known<T> {
    T::deserialize(v).map_or(Known::Newer, Known::Is)
}

/// Field by field, so one unknown value does not hide the rest. `None`: not a status at all.
pub fn parse(text: &str) -> Option<File> {
    let v: Value = serde_json::from_str(text).ok()?;
    let o = v.as_object()?;
    let step = |k: &str| o.get(k).filter(|v| !v.is_null()).map(step_seen);
    let num = |k: &str| o.get(k).and_then(Value::as_u64).unwrap_or(0);
    let small = |k: &str| u32::try_from(num(k)).unwrap_or(0);
    let health = o.get("health");
    Some(File {
        phase: o.get("phase").map_or(Known::Is(Phase::Off), known),
        step: step("step"),
        voice_step: step("voice_step"),
        health: PARTS.map(|(_, name, _)| {
            health
                .and_then(|h| h.get(name))
                .map_or(Known::Is(Health::Unknown), known)
        }),
        tried: small("tried"),
        of: small("of"),
        at: num("at"),
    })
}

/// The status file in PhoeCord's data folder; `None` when there is none or it is unreadable.
pub fn read(data: &Path) -> Option<File> {
    parse(&std::fs::read_to_string(data.join(phoecord_bypass::STATUS_FILE)).ok()?)
}

/// What the state card says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// Switched off here.
    Off,
    /// The user's own `upstream` proxy wins.
    Upstream,
    /// Not known yet: PhoeCord has not been looked for, or it runs and has not written a fresh
    /// status.
    Unknown,
    /// No PhoeCord runs.
    NotRunning,
    Live(File),
}

/// `proxy`: whether PhoeCord runs, `None` before the first look.
pub fn shown(
    settings: &Settings,
    upstream: Option<&str>,
    proxy: Option<bool>,
    file: Option<File>,
    now: u64,
) -> Shown {
    if settings.mode == Mode::Off {
        return Shown::Off;
    }
    if upstream.is_some_and(|u| !u.trim().is_empty()) {
        return Shown::Upstream;
    }
    match (proxy, file) {
        // A fresh file may be left by a PhoeCord that was closed a moment ago: look first.
        (None, _) => Shown::Unknown,
        (Some(false), _) => Shown::NotRunning,
        // `abs_diff`: a time in the future (the clock was set back) is as wrong as an old one.
        (Some(true), Some(f)) if f.at.abs_diff(now) <= STATUS_STALE_SECS => Shown::Live(f),
        (Some(true), _) => Shown::Unknown,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Good,
    Busy,
    Warn,
    Bad,
    Quiet,
}

/// The card's title, the line under it, and how it looks.
pub struct Words {
    pub mood: Mood,
    pub title: &'static str,
    pub sub: &'static str,
}

/// `more`: the user could still allow Flow (after every allowed step failed).
pub fn words(s: &Shown, more: bool) -> Words {
    let w = |mood, title, sub| Words { mood, title, sub };
    let f = match s {
        Shown::Off => return w(Mood::Quiet, "gui-bypass-off", "gui-bypass-off-sub"),
        Shown::Upstream => {
            return w(
                Mood::Quiet,
                "gui-bypass-upstream",
                "gui-bypass-upstream-sub",
            );
        }
        Shown::Unknown => return w(Mood::Busy, "gui-bypass-unknown", "gui-bypass-unknown-sub"),
        Shown::NotRunning => {
            return w(
                Mood::Quiet,
                "gui-bypass-not-running",
                "gui-bypass-not-running-sub",
            );
        }
        Shown::Live(f) => f,
    };
    let Known::Is(phase) = &f.phase else {
        return w(Mood::Quiet, "gui-bypass-newer", "gui-bypass-newer-sub");
    };
    match phase {
        // Switched on here a moment ago: PhoeCord has not read the config yet.
        Phase::Off => w(Mood::Busy, "gui-bypass-starting", "gui-bypass-starting-sub"),
        Phase::Checking if counts(f) => {
            w(Mood::Busy, "gui-bypass-checking", "gui-bypass-checking-of")
        }
        Phase::Checking => w(Mood::Busy, "gui-bypass-checking", "gui-bypass-checking-sub"),
        Phase::Working => w(Mood::Good, "gui-bypass-working", "gui-bypass-working-sub"),
        Phase::Failed if more => w(Mood::Bad, "gui-bypass-failed", "gui-bypass-failed-more"),
        Phase::Failed => w(Mood::Bad, "gui-bypass-failed", "gui-bypass-failed-sub"),
        Phase::Offline => w(Mood::Warn, "gui-bypass-offline", "gui-bypass-offline-sub"),
        Phase::OtherTool => w(
            Mood::Warn,
            "gui-bypass-other-tool",
            "gui-bypass-other-tool-sub",
        ),
        Phase::PausedForGame => w(Mood::Warn, "gui-bypass-paused", "gui-bypass-paused-sub"),
    }
}

/// Whether "trying N of M" makes sense.
fn counts(f: &File) -> bool {
    f.tried > 0 && f.tried <= f.of
}

pub fn health_words(part: Part, h: &Known<Health>) -> (Mood, &'static str) {
    match h {
        Known::Is(Health::Works) => (Mood::Good, "gui-bypass-health-works"),
        Known::Is(Health::Blocked) => (Mood::Bad, "gui-bypass-health-blocked"),
        Known::Is(Health::Unknown) if part == Part::Voice => {
            (Mood::Quiet, "gui-bypass-health-voice-unknown")
        }
        Known::Is(Health::Unknown) => (Mood::Quiet, "gui-bypass-health-unknown"),
        Known::Newer => (Mood::Quiet, "gui-bypass-health-newer"),
    }
}

/// The step's text and the name that goes into it. The names are the ladder's own and new ones
/// may come, so they are shown as they are.
pub fn step_words(s: &StepSeen) -> (&'static str, &str) {
    match s {
        StepSeen::Is(Step::Direct) => ("gui-bypass-step-direct", ""),
        StepSeen::Is(Step::Light(n)) if n.is_empty() => ("gui-bypass-step-light-plain", ""),
        StepSeen::Is(Step::Light(n)) => ("gui-bypass-step-light", n),
        StepSeen::Is(Step::Flow(n)) => ("gui-bypass-step-flow", n),
        StepSeen::Newer(n) if n.is_empty() => ("gui-bypass-step-newer", ""),
        StepSeen::Newer(n) => ("gui-bypass-step-other", n),
    }
}

/// What the Flow card is busy with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Job {
    #[default]
    None,
    /// Download and installation in one, percent done.
    Installing(u8),
    Removing,
}

/// From this percent on `phoecord_installer::flow::install` has the package and asks Windows for
/// administrator rights.
pub const ASKS_FROM: u8 = 70;

/// Why the last job on Flow failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// An antivirus took a file: its name, empty when it is not known.
    Blocked(String),
    Install(String),
    Remove(String),
}

/// `ERROR_VIRUS_INFECTED` and `ERROR_VIRUS_DELETED`: Windows' own words for the same.
const VIRUS: [i32; 2] = [225, 226];

/// What went wrong while installing Flow.
pub fn install_failure(e: &anyhow::Error) -> Failure {
    if let Some(b) = e.downcast_ref::<phoecord_installer::flow::BlockedFile>() {
        return Failure::Blocked(b.0.clone());
    }
    let virus = e.chain().any(|c| {
        c.downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::raw_os_error)
            .is_some_and(|n| VIRUS.contains(&n))
    });
    if virus {
        Failure::Blocked(String::new())
    } else {
        Failure::Install(format!("{e:#}"))
    }
}

/// The Flow card's one button besides "Remove".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    Nothing,
    /// Not there: "Download Flow".
    Download,
    /// The last try failed: "Try again".
    Again,
    /// There, but not allowed in the config.
    Allow,
}

/// The Flow card: its title and the line under it with what goes into them, and what it offers.
#[derive(Debug, PartialEq, Eq)]
pub struct Card<'a> {
    pub mood: Mood,
    pub title: (&'static str, &'a str),
    pub sub: (&'static str, &'a str),
    pub offer: Offer,
    pub remove: bool,
    /// Percent done of a running job.
    pub progress: Option<u8>,
}

/// Every message of the card takes one variable, `$x`.
pub fn flow_card<'a>(
    job: Job,
    installed: Option<&'a str>,
    allowed: bool,
    failed: Option<&'a Failure>,
    now: &'a Shown,
) -> Card<'a> {
    let card = |mood, title, sub| Card {
        mood,
        title,
        sub,
        offer: Offer::Nothing,
        remove: false,
        progress: None,
    };
    match job {
        Job::Installing(p) if p < ASKS_FROM => {
            return Card {
                progress: Some(p),
                ..card(
                    Mood::Busy,
                    ("gui-bypass-flow-downloading", ""),
                    ("gui-bypass-flow-downloading-sub", ""),
                )
            };
        }
        Job::Installing(p) => {
            return Card {
                progress: Some(p),
                ..card(
                    Mood::Busy,
                    ("gui-bypass-flow-installing", ""),
                    ("gui-bypass-flow-installing-sub", ""),
                )
            };
        }
        Job::Removing => {
            return card(
                Mood::Busy,
                ("gui-bypass-flow-removing", ""),
                ("gui-bypass-flow-removing-sub", ""),
            );
        }
        Job::None => {}
    }
    let Some(version) = installed else {
        let again = |title, sub| Card {
            offer: Offer::Again,
            ..card(Mood::Bad, title, sub)
        };
        return match failed {
            Some(Failure::Blocked(f)) if f.is_empty() => again(
                ("gui-bypass-flow-blocked-some", ""),
                ("gui-bypass-flow-blocked-sub", ""),
            ),
            Some(Failure::Blocked(f)) => again(
                ("gui-bypass-flow-blocked", f),
                ("gui-bypass-flow-blocked-sub", ""),
            ),
            Some(Failure::Install(why)) => again(
                ("gui-bypass-flow-failed", ""),
                ("gui-bypass-flow-failed-sub", why),
            ),
            // Removed in the end, whatever the step before said.
            Some(Failure::Remove(_)) | None => Card {
                offer: Offer::Download,
                ..card(
                    Mood::Quiet,
                    ("gui-bypass-flow-none", ""),
                    ("gui-bypass-flow-none-sub", ""),
                )
            },
        };
    };
    let (mood, sub) = if let Some(Failure::Remove(why)) = failed {
        (Mood::Bad, ("gui-bypass-flow-remove-failed", why.as_str()))
    } else if !allowed {
        (Mood::Quiet, ("gui-bypass-flow-unused", ""))
    } else if let Some(name) = running(now) {
        (Mood::Good, ("gui-bypass-flow-running", name))
    } else if matches!(now, Shown::Unknown)
        || matches!(now, Shown::Live(f) if f.phase == Known::Is(Phase::Off))
    {
        (Mood::Busy, ("gui-bypass-flow-checking", ""))
    } else if matches!(now, Shown::Live(f) if f.phase == Known::Is(Phase::PausedForGame)) {
        (Mood::Warn, ("gui-bypass-flow-paused", ""))
    } else {
        (Mood::Quiet, ("gui-bypass-flow-idle", ""))
    };
    Card {
        offer: if allowed {
            Offer::Nothing
        } else {
            Offer::Allow
        },
        remove: true,
        ..card(mood, ("gui-bypass-flow-installed", version), sub)
    }
}

/// The Flow card before this PC was looked at: whether Flow is there is not known.
pub fn flow_card_unknown() -> Card<'static> {
    Card {
        mood: Mood::Busy,
        title: ("gui-bypass-unknown", ""),
        sub: ("gui-bypass-flow-checking", ""),
        offer: Offer::Nothing,
        remove: false,
        progress: None,
    }
}

/// The Flow strategy that runs now, by what the proxy last said.
fn running(s: &Shown) -> Option<&str> {
    let Shown::Live(f) = s else { return None };
    if !matches!(f.phase, Known::Is(Phase::Working | Phase::Checking)) {
        return None;
    }
    [&f.step, &f.voice_step].into_iter().find_map(|s| match s {
        Some(StepSeen::Is(Step::Flow(n))) => Some(n.as_str()),
        _ => None,
    })
}

/// Bytes as whole megabytes, for the download button.
pub fn megabytes(bytes: u64) -> String {
    (bytes.saturating_add(500_000) / 1_000_000)
        .max(1)
        .to_string()
}

/// The mode after Flow was installed: the user just asked for it, so it may be used. A bypass that
/// is off stays off.
pub fn mode_with_flow(m: Mode) -> Mode {
    if m == Mode::Off { m } else { Mode::Auto }
}

/// The mode the main switch turns on: all the way when the driver is already allowed.
pub fn mode_when_on(s: &Settings) -> Mode {
    if s.driver { Mode::Auto } else { Mode::Light }
}

/// Changes `[bypass]` of the config at `path`. Everything else in the file, comments included,
/// stays as it is, and so do keys of `[bypass]` this version does not know.
/// (`Config::save` writes the whole file anew and drops the user's comments.)
pub fn write(path: &Path, change: impl FnOnce(&mut Settings)) -> Result<()> {
    use phoecord_proxy::config::Config;
    // Creates the file first when there is none; refuses a file PhoeCord cannot read.
    let mut s = Config::load_or_init(path)?.bypass;
    change(&mut s);
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("parsing {}", path.display()))?;
    let mode = match s.mode {
        Mode::Off => "off",
        Mode::Light => "light",
        Mode::Auto => "auto",
    };
    let table = doc
        .entry("bypass")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .context("[bypass] is not a table")?;
    let mut set = |key: &str, value: toml_edit::Value| match table.get_mut(key) {
        // Keeps the comment at the end of the line.
        Some(toml_edit::Item::Value(old)) => {
            let decor = old.decor().clone();
            *old = value;
            *old.decor_mut() = decor;
        }
        _ => {
            table.insert(key, toml_edit::value(value));
        }
    };
    set("mode", mode.into());
    set("driver", s.driver.into());
    set("pause_for_games", s.pause_for_games.into());
    set("pick", i64::from(s.pick).into());
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, doc.to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Tr;
    use phoecord_bypass::Status;
    use phoecord_proxy::config::Config;

    const NOW: u64 = 1_800_000_000;

    fn on() -> Settings {
        Settings {
            mode: Mode::Auto,
            ..Settings::default()
        }
    }

    fn live(text: &str) -> Shown {
        shown(&on(), None, Some(true), parse(text), NOW)
    }

    #[test]
    fn a_status_the_proxy_writes_reads_back() {
        let s = Status {
            phase: Phase::Checking,
            step: Some(Step::Light("split".into())),
            voice_step: Some(Step::Flow("ALT4".into())),
            health: [(Part::Login, Health::Works), (Part::Voice, Health::Blocked)].into(),
            tried: 3,
            of: 12,
            at: NOW,
            ..Status::default()
        };
        let f = parse(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(f.phase, Known::Is(Phase::Checking));
        assert_eq!(f.step, Some(StepSeen::Is(Step::Light("split".into()))));
        assert_eq!(f.voice_step, Some(StepSeen::Is(Step::Flow("ALT4".into()))));
        assert_eq!(
            f.health,
            [
                Known::Is(Health::Works),
                Known::Is(Health::Unknown),
                Known::Is(Health::Unknown),
                Known::Is(Health::Blocked)
            ]
        );
        assert_eq!((f.tried, f.of, f.at), (3, 12, NOW));
        // The names in PARTS are the ones the file uses.
        for (part, name, _) in PARTS {
            assert_eq!(serde_json::to_value(part).unwrap(), name);
        }
    }

    #[test]
    fn newer_and_older_files_still_read() {
        let f = parse(
            r#"{"phase":"dreaming","step":{"step":"tunnel","name":"x"},"voice_step":{"step":"direct"},
                "health":{"chat":"slow","login":"works","screen":"works"},"tried":-1,"of":"many","extra":[1]}"#,
        )
        .unwrap();
        assert_eq!(f.phase, Known::Newer);
        assert_eq!(f.step, Some(StepSeen::Newer("x".into())));
        assert_eq!(f.voice_step, Some(StepSeen::Is(Step::Direct)));
        assert_eq!(f.health[0], Known::Is(Health::Works));
        assert_eq!(f.health[1], Known::Newer);
        assert_eq!((f.tried, f.of, f.at), (0, 0, 0));
        // An older file without most fields.
        let f = parse(r#"{"phase":"working"}"#).unwrap();
        assert_eq!(f.phase, Known::Is(Phase::Working));
        assert!(f.step.is_none());
        // Half-written or foreign files are no status.
        for bad in ["", "{\"phase\":", "[]", "7"] {
            assert!(parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn not_running_is_said_only_when_no_phoecord_is_found() {
        let file = |at| parse(&format!(r#"{{"phase":"working","at":{at}}}"#));
        let s = on();
        assert!(matches!(
            shown(&s, None, Some(true), file(NOW - 5), NOW),
            Shown::Live(_)
        ));
        for (proxy, f) in [
            (Some(true), file(NOW - STATUS_STALE_SECS - 1)),
            (Some(true), file(NOW + STATUS_STALE_SECS + 1)),
            (Some(true), None),
            (None, file(0)),
            (None, file(NOW)),
        ] {
            assert_eq!(shown(&s, None, proxy, f, NOW), Shown::Unknown);
        }
        for f in [file(NOW), None] {
            assert_eq!(shown(&s, None, Some(false), f, NOW), Shown::NotRunning);
        }
        assert_eq!(
            shown(&Settings::default(), None, Some(true), file(NOW), NOW),
            Shown::Off
        );
        assert_eq!(
            shown(&s, Some("socks5://h:1"), Some(true), file(NOW), NOW),
            Shown::Upstream
        );
        assert!(matches!(
            shown(&s, Some(" "), Some(true), file(NOW), NOW),
            Shown::Live(_)
        ));
    }

    #[test]
    fn every_state_has_words_in_every_language() {
        let at = |phase: &str| live(&format!(r#"{{"phase":"{phase}","at":{NOW}}}"#));
        let mut states = vec![
            Shown::Off,
            Shown::Upstream,
            Shown::Unknown,
            Shown::NotRunning,
        ];
        states.extend(
            [
                "off",
                "checking",
                "working",
                "failed",
                "offline",
                "other-tool",
                "paused-for-game",
                "dreaming",
            ]
            .map(at),
        );
        states.push(live(&format!(
            r#"{{"phase":"checking","tried":3,"of":12,"at":{NOW}}}"#
        )));
        for lang in phoecord_i18n::SUPPORTED {
            let l = phoecord_i18n::Localizer::new(lang);
            let mut titles = std::collections::BTreeSet::new();
            for s in &states {
                for more in [false, true] {
                    let w = words(s, more);
                    assert!(l.try_t(w.title).is_some(), "{lang}: {}", w.title);
                    assert!(l.try_t(w.sub).is_some(), "{lang}: {}", w.sub);
                    titles.insert(w.title);
                }
            }
            // Only the two kinds of "checking" share a title.
            assert_eq!(titles.len(), states.len() - 1);
        }
    }

    #[test]
    fn the_count_is_shown_only_when_it_makes_sense() {
        let sub = |tried, of| {
            words(
                &live(&format!(
                    r#"{{"phase":"checking","tried":{tried},"of":{of},"at":{NOW}}}"#
                )),
                false,
            )
            .sub
        };
        assert_eq!(sub(3, 12), "gui-bypass-checking-of");
        assert_eq!(sub(0, 12), "gui-bypass-checking-sub");
        assert_eq!(sub(13, 12), "gui-bypass-checking-sub");
        let t = Tr::new(Some("en")).f("gui-bypass-checking-of", &[("n", "3"), ("total", "12")]);
        let plain: String = t.chars().filter(|c| c.is_ascii()).collect();
        assert!(plain.contains("3 of 12"), "{t}");
    }

    #[test]
    fn a_step_never_heard_of_is_shown_by_its_name() {
        let en = Tr::new(Some("en"));
        let say = |step: &str| {
            let f = parse(&format!(r#"{{"step":{step}}}"#)).unwrap();
            let step = f.step.unwrap();
            let (key, name) = step_words(&step);
            en.f(key, &[("name", name)])
                .replace(['\u{2068}', '\u{2069}'], "")
        };
        assert_eq!(
            say(r#"{"step":"light","name":"dns+split"}"#),
            "without a driver (dns+split)"
        );
        assert_eq!(say(r#"{"step":"light","name":""}"#), "without a driver");
        assert_eq!(say(r#"{"step":"dns"}"#), "another method (dns)");
        assert_eq!(
            say(r#"{"step":"dns","name":"quad9"}"#),
            "another method (quad9)"
        );
        assert_eq!(say("\"dns\""), "another method (dns)");
        assert_eq!(say("{}"), "a method this window does not know");
    }

    #[test]
    fn the_texts_name_no_country() {
        for lang in phoecord_i18n::SUPPORTED {
            let l = phoecord_i18n::Localizer::new(lang);
            for key in [
                "gui-bypass-title",
                "gui-bypass-sub",
                "gui-bypass-experimental-body",
                "gui-bypass-failed-sub",
                "gui-bypass-far-hint",
            ] {
                let t = l.t(key).to_lowercase();
                for word in ["russia", "росси", "turk", "турц", "rosj", "turc", "rusia"] {
                    assert!(!t.contains(word), "{lang}: {key}");
                }
            }
        }
    }

    #[test]
    fn the_flow_card_goes_from_download_to_installed_and_back() {
        let off = Shown::Off;
        let card =
            |job, installed, allowed, failed| flow_card(job, installed, allowed, failed, &off);
        let c = card(Job::None, None, false, None);
        assert_eq!((c.offer, c.remove), (Offer::Download, false));
        assert_eq!(c.title.0, "gui-bypass-flow-none");
        // One flow: the download, then Windows' question, in the same place.
        let c = card(Job::Installing(35), None, false, None);
        assert_eq!(
            (c.title.0, c.progress),
            ("gui-bypass-flow-downloading", Some(35))
        );
        let c = card(Job::Installing(ASKS_FROM), None, false, None);
        assert_eq!(c.title.0, "gui-bypass-flow-installing");
        assert_eq!(c.offer, Offer::Nothing);
        let c = card(Job::None, Some("1.5.0"), true, None);
        assert_eq!(c.title, ("gui-bypass-flow-installed", "1.5.0"));
        assert_eq!((c.offer, c.remove), (Offer::Nothing, true));
        let c = card(Job::None, Some("1.5.0"), false, None);
        assert_eq!((c.sub.0, c.offer), ("gui-bypass-flow-unused", Offer::Allow));
        let why = Failure::Remove("busy".into());
        let c = card(Job::None, Some("1.5.0"), false, Some(&why));
        assert_eq!(c.sub, ("gui-bypass-flow-remove-failed", "busy"));
        assert!(c.remove);
        // Gone after all.
        assert_eq!(
            card(Job::None, None, false, Some(&why)).offer,
            Offer::Download
        );
    }

    #[test]
    fn the_flow_card_says_whether_it_runs_and_how() {
        let sub = |body: &str| {
            let s = live(&format!(r#"{{"at":{NOW},{body}}}"#));
            let c = flow_card(Job::None, Some("1"), true, None, &s);
            (c.sub.0, c.sub.1.to_string())
        };
        let flow = r#""step":{"step":"flow","name":"ALT4"}"#;
        let voice = r#""voice_step":{"step":"flow","name":"ALT"},"step":{"step":"direct"}"#;
        let run = |n: &str| ("gui-bypass-flow-running", n.to_string());
        assert_eq!(sub(&format!(r#""phase":"working",{flow}"#)), run("ALT4"));
        assert_eq!(sub(&format!(r#""phase":"checking",{voice}"#)), run("ALT"));
        assert_eq!(
            sub(&format!(r#""phase":"paused-for-game",{flow}"#)).0,
            "gui-bypass-flow-paused"
        );
        for idle in [
            format!(r#""phase":"failed",{flow}"#),
            r#""phase":"working","step":{"step":"light","name":"dns"}"#.into(),
            r#""phase":"dreaming""#.into(),
        ] {
            assert_eq!(sub(&idle).0, "gui-bypass-flow-idle", "{idle}");
        }
        assert_eq!(
            flow_card(Job::None, Some("1"), true, None, &Shown::NotRunning)
                .sub
                .0,
            "gui-bypass-flow-idle"
        );
        for s in [
            Shown::Unknown,
            live(&format!(r#"{{"phase":"off","at":{NOW}}}"#)),
        ] {
            let c = flow_card(Job::None, Some("1"), true, None, &s);
            assert_eq!(c.sub.0, "gui-bypass-flow-checking");
        }
    }

    #[test]
    fn a_file_an_antivirus_took_is_named() {
        use anyhow::Context as _;
        use phoecord_installer::flow::BlockedFile;
        let named: anyhow::Error = BlockedFile("winws2.exe".into()).into();
        let f = install_failure(&named.context("installing"));
        assert_eq!(f, Failure::Blocked("winws2.exe".into()));
        let c = flow_card(Job::None, None, false, Some(&f), &Shown::Off);
        assert_eq!(c.title, ("gui-bypass-flow-blocked", "winws2.exe"));
        assert_eq!(c.offer, Offer::Again);
        let by_windows = Err::<(), _>(std::io::Error::from_raw_os_error(225))
            .context("writing the package")
            .unwrap_err();
        assert_eq!(
            install_failure(&by_windows),
            Failure::Blocked(String::new())
        );
        let other = install_failure(&anyhow::anyhow!("no connection"));
        assert_eq!(other, Failure::Install("no connection".into()));
    }

    #[test]
    fn the_flow_texts_exist_and_never_ask_to_weaken_an_antivirus() {
        let ftl = [
            include_str!("../../phoecord-i18n/i18n/en/main.ftl"),
            include_str!("../../phoecord-i18n/i18n/ru/main.ftl"),
            include_str!("../../phoecord-i18n/i18n/pl/main.ftl"),
            include_str!("../../phoecord-i18n/i18n/es/main.ftl"),
            include_str!("../../phoecord-i18n/i18n/tr/main.ftl"),
        ];
        let keys = |t: &str| {
            t.lines()
                .filter(|l| l.starts_with("gui-bypass-"))
                .filter_map(|l| l.split_once(" = "))
                .map(|(k, _)| k.to_string())
                .collect::<Vec<_>>()
        };
        for t in ftl {
            assert_eq!(keys(t), keys(ftl[0]));
            for l in t.lines().filter(|l| l.starts_with("gui-bypass-")) {
                let l = l.to_lowercase();
                for word in [
                    "exclusion",
                    "whitelist",
                    "исключени",
                    "отключите",
                    "wyjątk",
                    "exclusi",
                    "istisna",
                    "dışlama",
                    "hariç tut",
                ] {
                    assert!(!l.contains(word), "{l}");
                }
            }
        }
    }

    #[test]
    fn sizes_and_modes() {
        assert_eq!(megabytes(2_100_000), "2");
        assert_eq!(megabytes(2_500_000), "3");
        assert_eq!(megabytes(10), "1");
        assert_eq!(mode_with_flow(Mode::Off), Mode::Off);
        assert_eq!(mode_with_flow(Mode::Light), Mode::Auto);
    }

    #[test]
    fn writing_keeps_other_keys_and_comments() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("config.toml");
        std::fs::write(
            &path,
            "# mine\nlanguage = \"ru\" # stays\nfuture = 7\n\n[bypass]\n# how far\nmode = \"light\" # for now\nlater = true\n\n[plugins.fake_nitro]\n# big\nemoji_size = 64\n",
        )
        .unwrap();
        write(&path, |s| {
            s.mode = Mode::Auto;
            s.driver = true;
            s.pause_for_games = true;
            s.pick += 1;
        })
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        for kept in [
            "# mine\n",
            "language = \"ru\" # stays",
            "future = 7",
            "# how far\n",
            "mode = \"auto\" # for now",
            "later = true",
            "# big\nemoji_size = 64",
        ] {
            assert!(text.contains(kept), "{kept:?} is gone:\n{text}");
        }
        assert_eq!(
            Config::load(&path).unwrap().bypass,
            Settings {
                mode: Mode::Auto,
                driver: true,
                pause_for_games: true,
                pick: 1
            }
        );
        // Back to the defaults: everything is off.
        write(&path, |s| *s = Settings::default()).unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(c.bypass, Settings::default());
        assert_eq!(c.language.as_deref(), Some("ru"));
    }

    #[test]
    fn writing_starts_from_nothing_and_refuses_a_broken_file() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("new/config.toml");
        write(&path, |s| s.mode = Mode::Light).unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(c.bypass.mode, Mode::Light);
        assert!(c.is_enabled("no_track"));
        // An inline table is changed in place.
        std::fs::write(&path, "bypass = { pick = 4 }\n").unwrap();
        write(&path, |s| s.pick += 1).unwrap();
        assert_eq!(Config::load(&path).unwrap().bypass.pick, 5);
        // A file with a mistake is left alone.
        std::fs::write(&path, "listen = \n").unwrap();
        assert!(write(&path, |s| s.mode = Mode::Auto).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "listen = \n");
    }

    #[test]
    fn the_main_switch_goes_as_far_as_the_user_already_allowed() {
        assert_eq!(mode_when_on(&Settings::default()), Mode::Light);
        assert_eq!(
            mode_when_on(&Settings {
                driver: true,
                ..Settings::default()
            }),
            Mode::Auto
        );
    }
}
