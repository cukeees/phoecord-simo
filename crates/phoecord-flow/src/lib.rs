//! PhoeCord Flow (experimental, `docs/BYPASS.md`): the Windows service `PhoeCordFlow` that runs
//! Flowseal's `winws2.exe` for Discord's traffic, and what installs and removes it.
//!
//! It runs as SYSTEM and is reached by a normal user's programs, so everything here assumes that the
//! other end of the pipe, and every file outside the protected folder, is hostile.
//! `docs/BYPASS.md`, "Threat model", says what is defended and what is not.

pub mod files;
pub mod package;
pub mod server;
pub mod setup;
#[cfg(test)]
#[path = "../examples/test_sign.rs"]
#[allow(dead_code)]
mod signer;
pub mod table;
#[doc(hidden)]
pub mod test_key;
#[cfg(windows)]
pub mod win;

/// The folder under `%ProgramFiles%`.
pub const FOLDER: &str = "PhoeCord Flow";
/// In [`FOLDER`]: everything the service runs and loads.
pub const BIN: &str = "bin";
/// In [`FOLDER`]: the version and the revision, written last. No such file: not installed.
pub const VERSION_FILE: &str = "version.txt";
pub const EXE: &str = "phoecord-flow.exe";
/// The version of this build.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `revision` of `packaging/flow/flow.json`, for PhoeCord's own programs: they carry nothing of that
/// file (`scripts/package/flow-outside.py` checks the finished installers).
pub const REVISION: u32 = 1;

/// The text of [`VERSION_FILE`]; `files` are the names in [`BIN`] that Flow needs.
pub fn version_text<'a>(
    version: &str,
    revision: u32,
    files: impl IntoIterator<Item = &'a str>,
) -> String {
    let mut t = format!("{version}\nrevision {revision}\n");
    for f in files {
        t.push_str(&format!("file {f}\n"));
    }
    t
}

/// The first file named in [`VERSION_FILE`]'s text that is no longer in `bin`.
pub fn missing_file(text: &str, bin: &std::path::Path) -> Option<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("file "))
        .find(|f| !bin.join(f).is_file())
        .map(str::to_string)
}

/// The version and the revision in [`VERSION_FILE`]. A revision that cannot be read is 0: old.
pub fn parse_version(text: &str) -> Option<(String, u32)> {
    let mut lines = text.lines();
    let version = lines.next()?.trim();
    if version.is_empty() || version.len() > 64 {
        return None;
    }
    let revision = lines
        .next()
        .and_then(|l| l.trim().strip_prefix("revision "))
        .and_then(|r| r.parse().ok())
        .unwrap_or(0);
    Some((version.to_string(), revision))
}

/// How the elevated step ended. It has no window and writes nothing into the user's folders, so it
/// answers with its exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Usage,
    NotAdmin,
    /// The files could not be copied into the protected folder.
    Copy,
    /// Not signed by PhoeCord, or for another version.
    Signature,
    /// The package is not the signed one, or holds something it should not.
    Package,
    /// The protected folder could not be made or replaced.
    Folder,
    /// The service of an older version does not stop.
    Stop,
    /// Windows did not take the service.
    Service,
    /// Something stayed behind.
    Remove,
    /// The downloaded package cannot be read any more, most likely because of an antivirus.
    Taken,
    /// As [`Exit::Taken`], for one file of the package: its place in [`package::parts`].
    Blocked(u8),
}

impl Exit {
    const ALL: [Exit; 10] = [
        Exit::Usage,
        Exit::NotAdmin,
        Exit::Copy,
        Exit::Signature,
        Exit::Package,
        Exit::Folder,
        Exit::Stop,
        Exit::Service,
        Exit::Remove,
        Exit::Taken,
    ];
    /// The codes from here on name a file.
    const FIRST_BLOCKED: u32 = 100;

    pub fn code(self) -> u32 {
        match self {
            Exit::Blocked(n) => Self::FIRST_BLOCKED + u32::from(n),
            e => 10 + Exit::ALL.iter().position(|a| *a == e).unwrap_or(0) as u32,
        }
    }

    pub fn from_code(code: u32) -> Option<Exit> {
        if let Some(n) = code.checked_sub(Self::FIRST_BLOCKED) {
            return u8::try_from(n).ok().map(Exit::Blocked);
        }
        Exit::ALL.into_iter().find(|e| e.code() == code)
    }

    pub fn text(self) -> &'static str {
        match self {
            Exit::Usage => "wrong arguments",
            Exit::NotAdmin => "no administrator rights",
            Exit::Copy => "the files could not be copied into Program Files",
            Exit::Signature => "the package is not signed by PhoeCord for this version",
            Exit::Package => "the package is damaged or was changed",
            Exit::Folder => "the folder in Program Files could not be written",
            Exit::Stop => "the old Flow service does not stop; restart Windows and try again",
            Exit::Service => "Windows did not accept the service; restart Windows and try again",
            Exit::Remove => "some of Flow could not be removed; restart Windows and try again",
            Exit::Taken => {
                "the downloaded package was blocked or removed, most likely by an antivirus"
            }
            Exit::Blocked(_) => "a file was blocked or removed, most likely by an antivirus",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_file_reads_back() {
        let t = version_text("1.5.0", 3, ["a.exe", "b.sys"]);
        assert_eq!(parse_version(&t), Some(("1.5.0".into(), 3)));
        assert_eq!(parse_version("1.5.0"), Some(("1.5.0".into(), 0)));
        assert_eq!(parse_version("\n"), None);
        assert_eq!(parse_version(""), None);
        assert_eq!(REVISION, table::table().revision);
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.exe"), "").unwrap();
        assert_eq!(missing_file(&t, d.path()).as_deref(), Some("b.sys"));
        std::fs::write(d.path().join("b.sys"), "").unwrap();
        assert_eq!(missing_file(&t, d.path()), None);
    }

    #[test]
    fn every_exit_code_reads_back() {
        for e in Exit::ALL.into_iter().chain([0, 7, 155].map(Exit::Blocked)) {
            assert_eq!(Exit::from_code(e.code()), Some(e));
            assert!(!e.text().is_empty());
        }
        assert_eq!(Exit::from_code(0), None);
        assert_eq!(Exit::from_code(1), None);
    }
}
