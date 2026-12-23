//! PhoeCord's theme by the time of day, or with Windows' light and dark: which theme of the themes
//! folder is shown now, from `[theme_schedule]` of `config.toml` and the Themes page.
//!
//! Discord's own "Sync with computer" switches Discord's appearance; it knows nothing of
//! PhoeCord's themes, which this does.
//!
//! ```toml
//! [theme_schedule]
//! mode = "time"          # "off" (default), "time", or "system" (Windows' app mode, Windows only)
//! day = "light"          # a theme of the themes folder: its file name without .toml
//! night = "midnight"
//! day_from = "07:00"     # local time, for mode = "time"
//! night_from = "20:00"
//! ```
//!
//! While it is on, the theme hook follows that theme's own file in the themes folder instead of
//! `theme.toml` ([`shown_path`]). Nothing is ever copied or written: the user's `theme.toml` stays
//! as it is and is shown again when the schedule is switched off, or when the scheduled theme's
//! file is gone. The live reload ([`crate::theme::RELOAD`], every 2 seconds) asks anew from the
//! clock on the wall each time and keeps no timer, so sleep, a changed clock, another time zone and
//! daylight saving time need nothing of their own.

use super::clock;
use super::themes::{self, ThemeError};
use crate::theme::{Theme, user_theme_path};
use phoecord_transport::config::Config;
use std::path::{Path, PathBuf};

/// The table in `config.toml`.
pub const TABLE: &str = "theme_schedule";
/// Minutes the page's − and + move a time by.
pub const STEP: i32 = 30;
const DAY: u16 = 24 * 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Mode {
    #[default]
    Off,
    Time,
    /// Windows' "Choose your default app mode".
    System,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Time => "time",
            Mode::System => "system",
        }
    }

    /// The modes this computer has.
    pub fn offered() -> &'static [Mode] {
        if cfg!(windows) {
            &[Mode::Off, Mode::Time, Mode::System]
        } else {
            &[Mode::Off, Mode::Time]
        }
    }
}

/// A half of the schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Day,
    Night,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    pub mode: Mode,
    /// Theme ids: the names of files in the themes folder.
    pub day: String,
    pub night: String,
    /// Minutes since midnight.
    pub day_from: u16,
    pub night_from: u16,
}

impl Default for Schedule {
    fn default() -> Schedule {
        Schedule {
            mode: Mode::Off,
            day: "light".into(),
            night: "default".into(),
            day_from: 7 * 60,
            night_from: 20 * 60,
        }
    }
}

/// `HH:MM` as minutes since midnight.
fn parse_time(s: &str) -> Option<u16> {
    let (h, m) = s.trim().split_once(':')?;
    let digits = |s: &str| (1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || !digits(m) {
        return None;
    }
    let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

pub fn time_text(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// What the user changed on the page.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Edit {
    Mode(Mode),
    Theme(Slot, String),
    /// Moves the start of a half by so many minutes, around midnight.
    Move(Slot, i32),
}

impl Schedule {
    /// The schedule of `config`; a value that does not read is its default, and an unknown mode
    /// is off.
    pub fn read(config: &Config) -> Schedule {
        let d = Schedule::default();
        let Some(t) = config.extra.get(TABLE).and_then(|t| t.as_table()) else {
            return d;
        };
        let text = |key: &str| t.get(key).and_then(|v| v.as_str());
        let theme = |key: &str, default: String| match text(key) {
            Some(id) if themes::is_bare_id(id) => id.to_string(),
            _ => default,
        };
        let time = |key: &str, default| text(key).and_then(parse_time).unwrap_or(default);
        Schedule {
            mode: match text("mode") {
                Some("time") => Mode::Time,
                Some("system") => Mode::System,
                _ => Mode::Off,
            },
            day: theme("day", d.day),
            night: theme("night", d.night),
            day_from: time("day_from", d.day_from),
            night_from: time("night_from", d.night_from),
        }
    }

    fn write(&self, config: &mut Config) {
        let table = config
            .extra
            .entry(TABLE)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if !table.is_table() {
            *table = toml::Value::Table(toml::Table::new());
        }
        let Some(t) = table.as_table_mut() else {
            return;
        };
        for (key, value) in [
            ("mode", self.mode.name().to_string()),
            ("day", self.day.clone()),
            ("night", self.night.clone()),
            ("day_from", time_text(self.day_from)),
            ("night_from", time_text(self.night_from)),
        ] {
            t.insert(key.into(), toml::Value::String(value));
        }
    }

    /// `edit` applied to `config`.
    pub fn apply(config: &mut Config, edit: &Edit) {
        let mut s = Schedule::read(config);
        match edit {
            Edit::Mode(mode) => s.mode = *mode,
            Edit::Theme(Slot::Day, id) => s.day = id.clone(),
            Edit::Theme(Slot::Night, id) => s.night = id.clone(),
            Edit::Move(slot, by) => {
                let at = match slot {
                    Slot::Day => &mut s.day_from,
                    Slot::Night => &mut s.night_from,
                };
                *at = (i32::from(*at) + by).rem_euclid(i32::from(DAY)) as u16;
            }
        }
        s.write(config);
    }

    pub fn theme(&self, slot: Slot) -> &str {
        match slot {
            Slot::Day => &self.day,
            Slot::Night => &self.night,
        }
    }

    /// The half that holds at `now`; `None` when the schedule is off or the computer does not say.
    pub fn slot(&self, now: Now) -> Option<Slot> {
        let day = match self.mode {
            Mode::Off => return None,
            Mode::System => now.light?,
            Mode::Time => {
                let since = |from: u16| (now.minute + DAY - from) % DAY;
                // The half that started last; two halves that start together are all day.
                since(self.day_from) <= since(self.night_from)
            }
        };
        Some(if day { Slot::Day } else { Slot::Night })
    }
}

/// What the schedule goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    /// Minutes since the local midnight, on the clock on the wall.
    pub minute: u16,
    /// Whether Windows shows apps light; `None` where nothing says.
    pub light: Option<bool>,
}

impl Now {
    pub fn read() -> Now {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        Now {
            minute: minute_of(secs, &clock::local_offset_at),
            light: system_light(),
        }
    }
}

fn minute_of(secs: i64, offset: &dyn Fn(i64) -> i64) -> u16 {
    ((secs + offset(secs)).rem_euclid(86_400) / 60) as u16
}

/// Windows' app mode; light when Windows has none written down, as Windows itself takes it.
#[cfg(windows)]
fn system_light() -> Option<bool> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("AppsUseLightTheme");
    let mut value = 1u32;
    let mut size = 4u32;
    // SAFETY: both strings end in a zero, and `value` has the four bytes `size` says.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    Some(status != 0 || value != 0)
}

#[cfg(not(windows))]
fn system_light() -> Option<bool> {
    None
}

/// The scheduled theme at `now`, when its file is in `dir`.
fn scheduled(dir: &Path, schedule: &Schedule, now: Now) -> Option<(Slot, PathBuf)> {
    let slot = schedule.slot(now)?;
    let path = dir.join(format!("{}.toml", schedule.theme(slot)));
    path.is_file().then_some((slot, path))
}

/// The theme file to show at `now`: the scheduled theme's own file in `dir`, else `theme.toml` next
/// to the config at `config`.
pub fn shown_path(config: &Path, dir: &Path, schedule: &Schedule, now: Now) -> PathBuf {
    scheduled(dir, schedule, now).map_or_else(|| user_theme_path(config), |(_, path)| path)
}

/// The theme file the client starts with. A scheduled one that does not load is left for
/// `theme.toml`, so that a broken file cannot switch the theme hook off.
pub fn path_at_start(config: &Path, dir: &Path, log: &mut dyn FnMut(&str)) -> PathBuf {
    let own = user_theme_path(config);
    let schedule =
        Config::load(config).map_or_else(|_| Schedule::default(), |c| Schedule::read(&c));
    let path = shown_path(config, dir, &schedule, Now::read());
    if path == own {
        return own;
    }
    match Theme::load(&path) {
        Ok(_) => {
            log(&format!("theme schedule: {} at start", path.display()));
            path
        }
        Err(e) => {
            log(&format!(
                "theme schedule: {}: {e} (theme.toml instead)",
                path.display()
            ));
            own
        }
    }
}

/// The user picked theme `id` of `dir`. While a scheduled theme is shown, the pick goes into the
/// half of the schedule that holds now and `theme.toml` is not touched: the answer is that edit,
/// for the caller to write. Otherwise the theme goes to `theme.toml` ([`themes::select`]).
pub fn pick(
    config: &Config,
    config_path: &Path,
    dir: &Path,
    id: &str,
    now: Now,
) -> Result<Option<Edit>, ThemeError> {
    match Schedule::read(config).slot(now) {
        Some(_) if !themes::is_bare_id(id) || !dir.join(format!("{id}.toml")).is_file() => {
            Err(ThemeError::NotFound(id.to_string()))
        }
        Some(slot) => Ok(Some(Edit::Theme(slot, id.to_string()))),
        None => themes::select(dir, id, &user_theme_path(config_path)).map(|()| None),
    }
}

/// What the Themes page shows of the schedule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub schedule: Schedule,
    /// The half shown now, when its theme's file is there.
    pub now: Option<Slot>,
}

impl View {
    pub fn read(config: &Path, dir: &Path) -> View {
        let schedule =
            Config::load(config).map_or_else(|_| Schedule::default(), |c| Schedule::read(&c));
        View::at(schedule, dir, Now::read())
    }

    fn at(schedule: Schedule, dir: &Path, now: Now) -> View {
        let now = scheduled(dir, &schedule, now).map(|(slot, _)| slot);
        View { schedule, now }
    }

    /// Marks the scheduled theme as the active one, while one is shown.
    pub fn mark(&self, entries: &mut [themes::Entry]) {
        if let Some(slot) = self.now {
            for entry in entries {
                entry.active = entry.id == self.schedule.theme(slot);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hm: &str) -> Now {
        Now {
            minute: parse_time(hm).unwrap(),
            light: None,
        }
    }

    fn by_time(day: &str, night: &str) -> Schedule {
        Schedule {
            mode: Mode::Time,
            day_from: parse_time(day).unwrap(),
            night_from: parse_time(night).unwrap(),
            ..Schedule::default()
        }
    }

    fn themes_dir() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("themes");
        std::fs::create_dir(&dir).unwrap();
        for id in ["light", "default", "midnight"] {
            std::fs::write(dir.join(format!("{id}.toml")), format!("name = \"{id}\"\n")).unwrap();
        }
        let config = root.path().join("config.toml");
        (root, dir, config)
    }

    #[test]
    fn each_half_starts_at_its_time_whichever_comes_first() {
        let s = by_time("07:00", "20:00");
        for (hm, want) in [
            ("06:59", Slot::Night),
            ("07:00", Slot::Day),
            ("19:59", Slot::Day),
            ("20:00", Slot::Night),
            ("23:59", Slot::Night),
            ("00:00", Slot::Night),
        ] {
            assert_eq!(s.slot(at(hm)), Some(want), "{hm}");
        }
        // The day half over midnight, for someone who works at night.
        let s = by_time("22:00", "06:00");
        for (hm, want) in [
            ("21:59", Slot::Night),
            ("22:00", Slot::Day),
            ("00:00", Slot::Day),
            ("06:00", Slot::Night),
        ] {
            assert_eq!(s.slot(at(hm)), Some(want), "{hm}");
        }
        assert_eq!(by_time("08:00", "08:00").slot(at("03:00")), Some(Slot::Day));
        assert_eq!(Schedule::default().slot(at("12:00")), None);
    }

    /// The hour that comes twice and the one that is left out, a changed zone, a clock before 1970:
    /// only what the clock on the wall says counts.
    #[test]
    fn the_minute_is_the_wall_clocks() {
        // Berlin, 2026-10-25: 03:00 is 02:00 again at 01:00 UTC.
        let change = 1_792_890_000;
        let berlin = |s: i64| if s < change { 7200 } else { 3600 };
        assert_eq!(minute_of(change - 60, &berlin), 2 * 60 + 59);
        assert_eq!(minute_of(change, &berlin), 2 * 60);
        assert_eq!(minute_of(change, &|_| -5 * 3600), 20 * 60);
        assert_eq!(minute_of(-60, &|_| 0), 23 * 60 + 59);
        assert!(Now::read().minute < DAY);
    }

    #[test]
    fn windows_mode_follows_light_and_dark_and_nothing_where_unknown() {
        let s = Schedule {
            mode: Mode::System,
            ..Schedule::default()
        };
        let light = |light| Now {
            light,
            ..at("12:00")
        };
        assert_eq!(s.slot(light(Some(true))), Some(Slot::Day));
        assert_eq!(s.slot(light(Some(false))), Some(Slot::Night));
        assert_eq!(s.slot(light(None)), None);
        assert_eq!(Now::read().light.is_some(), cfg!(windows));
        assert_eq!(Mode::offered().contains(&Mode::System), cfg!(windows));
    }

    #[test]
    fn the_config_reads_leniently_and_keeps_the_rest() {
        let mut c: Config = toml::from_str(
            "[theme_schedule]\nmode = \"time\"\nday = \"../config\"\nnight = \"midnight\"\n\
             day_from = \"25:00\"\nnight_from = \"9:05\"\nlater = 1\n[update]\nauto = false\n",
        )
        .unwrap();
        let s = Schedule::read(&c);
        assert_eq!((s.day.as_str(), s.night.as_str()), ("light", "midnight"));
        assert_eq!((s.day_from, s.night_from), (7 * 60, 9 * 60 + 5));
        Schedule::apply(&mut c, &Edit::Move(Slot::Day, -8 * 60));
        Schedule::apply(&mut c, &Edit::Theme(Slot::Night, "system24".into()));
        let c: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        let s = Schedule::read(&c);
        assert_eq!((s.day_from, s.night.as_str()), (23 * 60, "system24"));
        assert_eq!(s.mode, Mode::Time);
        assert_eq!(c.extra[TABLE]["later"].as_integer(), Some(1));
        assert!(!super::super::phoecord_page::auto_update(&c));
        for bad in ["mode = 5", "mode = \"noon\"", ""] {
            let c: Config = toml::from_str(&format!("[theme_schedule]\n{bad}\n")).unwrap();
            assert_eq!(Schedule::read(&c), Schedule::default());
        }
        let c: Config = toml::from_str("theme_schedule = 3\n").unwrap();
        assert_eq!(Schedule::read(&c), Schedule::default());
    }

    #[test]
    fn the_users_own_theme_is_shown_when_off_or_gone_and_never_written() {
        let (_root, dir, config) = themes_dir();
        let own = user_theme_path(&config);
        std::fs::write(&own, "name = \"mine, edited by hand\"\n").unwrap();
        let s = by_time("07:00", "20:00");
        let shown = |s: &Schedule, hm: &str| shown_path(&config, &dir, s, at(hm));
        assert_eq!(shown(&s, "12:00"), dir.join("light.toml"));
        assert_eq!(shown(&s, "21:00"), dir.join("default.toml"));
        assert_eq!(shown(&Schedule::default(), "12:00"), own);
        std::fs::remove_file(dir.join("light.toml")).unwrap();
        assert_eq!(shown(&s, "12:00"), own);
        // A pick while a scheduled half holds edits the schedule.
        let mut c = Config::default();
        s.write(&mut c);
        let edit = pick(&c, &config, &dir, "midnight", at("21:00")).unwrap();
        assert_eq!(edit, Some(Edit::Theme(Slot::Night, "midnight".into())));
        assert!(pick(&c, &config, &dir, "gone", at("21:00")).is_err());
        assert!(pick(&c, &config, &dir, "../config", at("21:00")).is_err());
        let text = std::fs::read_to_string(&own).unwrap();
        assert_eq!(text, "name = \"mine, edited by hand\"\n");
        // With the schedule off it is the plain pick.
        let none = pick(&Config::default(), &config, &dir, "midnight", at("21:00")).unwrap();
        assert_eq!(none, None);
        assert!(std::fs::read_to_string(&own).unwrap().contains("midnight"));
    }

    #[test]
    fn a_broken_scheduled_theme_does_not_keep_the_client_from_its_own() {
        let (_root, dir, config) = themes_dir();
        let mut c = Config::default();
        // Both halves the same, so the hour of the test does not matter.
        let mut s = by_time("07:00", "20:00");
        (s.day, s.night) = ("midnight".into(), "midnight".into());
        s.write(&mut c);
        c.save(&config).unwrap();
        let mut lines = Vec::new();
        let path = path_at_start(&config, &dir, &mut |l| lines.push(l.to_string()));
        assert_eq!(path, dir.join("midnight.toml"));
        std::fs::write(dir.join("midnight.toml"), "[colors\n").unwrap();
        let path = path_at_start(&config, &dir, &mut |l| lines.push(l.to_string()));
        assert_eq!(path, user_theme_path(&config));
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn the_scheduled_theme_is_the_marked_one() {
        let (_root, dir, _) = themes_dir();
        let mut entries = themes::page(&dir, &dir.join("none.toml")).entries;
        let view = View::at(by_time("07:00", "20:00"), &dir, at("12:00"));
        view.mark(&mut entries);
        let active: Vec<_> = entries.iter().filter(|e| e.active).map(|e| &e.id).collect();
        assert_eq!(active, ["light"]);
        let before = entries.clone();
        View::at(Schedule::default(), &dir, at("12:00")).mark(&mut entries);
        assert_eq!(entries, before);
    }
}
