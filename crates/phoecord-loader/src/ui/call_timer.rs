//! CallTimer on the account panel (task 2.3.16; Vencord: CallTimer) as plain data: the time as
//! the short strings it is drawn from, and the format the user chose. The hook that draws it is
//! [`crate::hooks::call_timer`].
//!
//! ```toml
//! [plugins.call_timer]
//! enabled = true
//! format = 0   # 0 stopwatch: 1:23:45; 1 human: 1h 23m 45s
//! ```
//!
//! A text element keeps a pointer to its string and the client never says when it is done with
//! it, so a time that changes every second cannot be a new string each time: it is drawn as a
//! row of pieces, each of them one of the fixed strings below (two digits, one or two, a unit).

use phoecord_transport::config::Config;

/// The table in `config.toml`.
pub const ID: &str = "call_timer";
/// The largest number of days drawn; a call is never that long.
const MAX_DAYS: u64 = 99;

/// How the time is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// `1:23:45`, or `4:05` under an hour, with the days in front when there are any.
    #[default]
    Stopwatch,
    /// `1h 23m 45s`: from the first unit that is not zero.
    Human,
}

/// The format of `config`; `None` unless the table is enabled.
pub fn wanted(config: &Config) -> Option<Format> {
    if !config.is_enabled(ID) {
        return None;
    }
    let chosen = config
        .plugins
        .get(ID)
        .and_then(|table| table.get("format"))
        .and_then(|value| value.as_integer());
    Some(match chosen {
        Some(1) => Format::Human,
        _ => Format::Stopwatch,
    })
}

/// `00` to `99`.
static PADDED: [&str; 100] = [
    "00", "01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12", "13", "14", "15",
    "16", "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31",
    "32", "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47",
    "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61", "62", "63",
    "64", "65", "66", "67", "68", "69", "70", "71", "72", "73", "74", "75", "76", "77", "78", "79",
    "80", "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94", "95",
    "96", "97", "98", "99",
];
/// `0` to `99`.
static PLAIN: [&str; 100] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32",
    "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48",
    "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61", "62", "63", "64",
    "65", "66", "67", "68", "69", "70", "71", "72", "73", "74", "75", "76", "77", "78", "79", "80",
    "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94", "95", "96",
    "97", "98", "99",
];

pub(crate) fn padded(n: u64) -> &'static str {
    PADDED[n.min(99) as usize]
}

pub(crate) fn plain(n: u64) -> &'static str {
    PLAIN[n.min(99) as usize]
}

/// The pieces of `secs` in `format`, in the order they are drawn side by side.
pub fn pieces(secs: u64, format: Format) -> Vec<&'static str> {
    let days = (secs / 86_400).min(MAX_DAYS);
    let (hours, minutes, seconds) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    match format {
        Format::Stopwatch if days > 0 => vec![
            plain(days),
            "d ",
            padded(hours),
            ":",
            padded(minutes),
            ":",
            padded(seconds),
        ],
        Format::Stopwatch if hours > 0 => {
            vec![plain(hours), ":", padded(minutes), ":", padded(seconds)]
        }
        Format::Stopwatch => vec![padded(minutes), ":", padded(seconds)],
        Format::Human => {
            let units = [(days, "d "), (hours, "h "), (minutes, "m "), (seconds, "s")];
            // From the first unit that is not zero, and at least the seconds.
            let first = units.iter().position(|(n, _)| *n > 0).unwrap_or(3);
            units[first..]
                .iter()
                .flat_map(|(n, unit)| [plain(*n), *unit])
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(secs: u64, format: Format) -> String {
        pieces(secs, format).concat()
    }

    #[test]
    fn the_stopwatch_shows_the_units_it_needs() {
        assert_eq!(text(0, Format::Stopwatch), "00:00");
        assert_eq!(text(65, Format::Stopwatch), "01:05");
        assert_eq!(text(3600, Format::Stopwatch), "1:00:00");
        assert_eq!(text(3600 * 23 + 62, Format::Stopwatch), "23:01:02");
        assert_eq!(
            text(86_400 * 30 + 3600 * 23 + 42, Format::Stopwatch),
            "30d 23:00:42"
        );
    }

    #[test]
    fn the_human_format_starts_at_the_first_unit_that_is_not_zero() {
        assert_eq!(text(0, Format::Human), "0s");
        assert_eq!(text(7, Format::Human), "7s");
        assert_eq!(text(75, Format::Human), "1m 15s");
        assert_eq!(text(3600, Format::Human), "1h 0m 0s");
        assert_eq!(
            text(86_400 * 2 + 3 * 3600 + 4 * 60 + 5, Format::Human),
            "2d 3h 4m 5s"
        );
    }

    #[test]
    fn a_time_is_always_drawn_from_the_fixed_strings() {
        // The strings are `'static` and few: nothing is made per second.
        let mut seen = std::collections::HashSet::new();
        for secs in (0..200_000u64).step_by(7) {
            for format in [Format::Stopwatch, Format::Human] {
                seen.extend(pieces(secs, format));
            }
        }
        assert!(seen.len() <= 100 + 100 + 6, "{}", seen.len());
        // Absurd times are held at the largest day count.
        assert!(text(u64::MAX, Format::Stopwatch).starts_with("99d "));
    }

    #[test]
    fn the_format_is_the_configs_and_the_table_must_be_enabled() {
        let config = |text: &str| -> Config { toml::from_str(text).unwrap() };
        assert_eq!(wanted(&Config::default()), None);
        assert_eq!(wanted(&config("[plugins.call_timer]\nformat = 1")), None);
        assert_eq!(
            wanted(&config("[plugins.call_timer]\nenabled = true")),
            Some(Format::Stopwatch)
        );
        assert_eq!(
            wanted(&config("[plugins.call_timer]\nenabled = true\nformat = 1")),
            Some(Format::Human)
        );
        assert_eq!(
            wanted(&config(
                "[plugins.call_timer]\nenabled = true\nformat = \"x\""
            )),
            Some(Format::Stopwatch)
        );
    }
}
