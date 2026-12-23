//! Switches for finding which half of PhoeCord's settings section a client crash needs (task
//! 2.3.24, live runs beside another mod): `PHOECORD_DIAG_SIDEBAR` and `PHOECORD_DIAG_RENDER`, each
//! `off` (the hook is not installed), `pass` (installed, logs, changes nothing) or anything else
//! or unset (on). They are read once per process and are not documented for users.

use std::sync::OnceLock;

/// What one of the two hooks does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Installed and doing its work.
    On,
    /// Installed and logging, but leaving everything as the client made it.
    Pass,
    /// Not installed.
    Off,
}

/// The mode a variable's value asks for.
pub fn parse(value: Option<&str>) -> Mode {
    match value.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("off") => Mode::Off,
        Some(v) if v.eq_ignore_ascii_case("pass") => Mode::Pass,
        _ => Mode::On,
    }
}

fn from_env(name: &str) -> Mode {
    parse(std::env::var(name).ok().as_deref())
}

/// The sidebar list hook's mode.
pub fn sidebar() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| from_env("PHOECORD_DIAG_SIDEBAR"))
}

/// The section render hook's mode.
pub fn render() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| from_env("PHOECORD_DIAG_RENDER"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_picks_the_mode_and_anything_else_is_on() {
        assert_eq!(parse(None), Mode::On);
        assert_eq!(parse(Some("")), Mode::On);
        assert_eq!(parse(Some("yes")), Mode::On);
        assert_eq!(parse(Some("off")), Mode::Off);
        assert_eq!(parse(Some(" OFF ")), Mode::Off);
        assert_eq!(parse(Some("Pass")), Mode::Pass);
    }
}
