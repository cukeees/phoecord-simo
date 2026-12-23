//! What was tried and how it ended, in words: the `report` of the status file. A tester sends that
//! one file, so a line holds no address and no network name. Every line is logged too.

use phoecord_bypass::{Mode, Settings, Status, Step};
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use time::OffsetDateTime;

/// The lines kept: some four rounds over every step, Flow's included.
const MOST: usize = 250;
/// The longest line; what winws2 said last may be long.
const LONGEST: usize = 400;

#[derive(Default)]
pub struct Report {
    lines: VecDeque<String>,
}

impl Report {
    /// Goes on after the lines an earlier run left in the status file at `path`.
    pub fn load(path: &Path) -> Report {
        let status = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Status>(&b).ok())
            .unwrap_or_default();
        let mut lines = VecDeque::from(status.report);
        lines.drain(..lines.len().saturating_sub(MOST));
        Report { lines }
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }

    /// The first line of a run: when, what, and what it may do.
    pub fn begin(&mut self, set: &Settings) {
        let day = OffsetDateTime::now_utc().date();
        self.add(&format!(
            "PhoeCord {} on {} {}, {day}, times are UTC",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
        ));
        self.settings(set);
    }

    pub fn settings(&mut self, set: &Settings) {
        let mode = match set.mode {
            Mode::Off => "off",
            Mode::Light => "light",
            Mode::Auto => "auto",
        };
        self.add(&format!(
            "settings: mode {mode}, driver {}, pause for games {}, picked again {} times",
            if set.driver { "allowed" } else { "not allowed" },
            if set.pause_for_games { "on" } else { "off" },
            set.pick
        ));
    }

    pub fn add(&mut self, line: &str) {
        let line = clean(line);
        tracing::info!("bypass: {line}");
        let (h, m, s) = OffsetDateTime::now_utc().to_hms();
        self.lines.push_back(format!("{h:02}:{m:02}:{s:02} {line}"));
        if self.lines.len() > MOST {
            self.lines.pop_front();
        }
    }
}

/// A step as the status and the setup window name it.
pub fn step_name(step: &Step) -> String {
    match step {
        Step::Direct => "direct".into(),
        Step::Light(name) => name.clone(),
        Step::Flow(name) => format!("flow {name}"),
    }
}

/// One line without addresses: another program's words may hold one.
fn clean(line: &str) -> String {
    let address = |word: &str| {
        let word = word.trim_matches(|c: char| !c.is_ascii_hexdigit() && !"[]:".contains(c));
        word.parse::<SocketAddr>().is_ok()
            || word.trim_end_matches(':').parse::<IpAddr>().is_ok()
            || word.parse::<IpAddr>().is_ok()
    };
    let words = line.split_whitespace().map(|word| match address(word) {
        true => "<address>",
        false => word,
    });
    let line = words.collect::<Vec<_>>().join(" ");
    line.chars().take(LONGEST).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_lines_over_a_restart() {
        let dir = std::env::temp_dir().join(format!("phoecord-bypass-rep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.json");
        let mut report = Report::load(&path);
        for i in 0..MOST + 5 {
            report.add(&format!("line {i}"));
        }
        assert_eq!(report.lines().len(), MOST);
        assert!(report.lines()[0].ends_with(" line 5"));
        let status = Status {
            report: report.lines(),
            ..Status::default()
        };
        std::fs::write(&path, serde_json::to_vec(&status).unwrap()).unwrap();
        assert_eq!(Report::load(&path).lines(), report.lines());
        // An older version's status has none.
        std::fs::write(&path, r#"{"phase":"working"}"#).unwrap();
        assert!(Report::load(&path).lines().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_address_gets_in() {
        assert_eq!(
            clean("winws2 ended: 192.168.1.7, (10.0.0.1:443) fe80::1 [::1]:80\nbad filter 2:3"),
            "winws2 ended: <address> <address> <address> <address> bad filter 2:3"
        );
        assert_eq!(clean(&"x".repeat(1000)).len(), LONGEST);
    }
}
