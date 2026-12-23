//! The Discord Phoenix build PhoeCord supports (task 2.4.22): `signatures/discord.json`, a
//! manifest with the supported version per OS (`desktop`) and, per OS and CPU, Discord's own
//! package of that build (`distros`: version, `full.distro` URL, SHA-256, size).
//!
//! The file in the repository is compiled in as the fallback ([`BUILTIN`]); the PhoeCord app reads
//! the same file from [`MANIFEST_URL`] so a new supported build reaches users without a release.
//! Nothing here touches the network: [`Manifest::parse`] takes the bytes, and [`Distro::check`]
//! refuses a package that is not on Discord's own download host, has no SHA-256 or an absurd size.
//!
//! The loader only compares: [`compare`] tells the running build from the supported one, and the
//! loader logs a line when they differ.

use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;

/// Where the PhoeCord app reads the current manifest. A single place so the owner can move it.
pub const MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/Nanda070/phoecord/main/signatures/discord.json";

/// The manifest compiled into this build: what is used when [`MANIFEST_URL`] cannot be read.
pub const BUILTIN: &str = include_str!("../../../signatures/discord.json");

/// The most a manifest may be (it is a few hundred bytes).
pub const MAX_MANIFEST: u64 = 64 * 1024;

/// Discord's packages are a few hundred MB: a wrong `size` cannot ask for more than this.
pub const MAX_SIZE: u64 = 1 << 30;

/// Hosts a package may come from: Discord's own download servers and their subdomains
/// (`development.dl2.discordapp.net`).
const HOSTS: [&str; 2] = ["dl.discordapp.net", "dl2.discordapp.net"];

/// This OS's key in `desktop`.
pub const OS: &str = if cfg!(windows) {
    "windows"
} else if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};

/// This OS and CPU's key in `distros` (`windows-x86_64`, `windows-aarch64`).
pub fn distro_key() -> String {
    format!("{OS}-{}", std::env::consts::ARCH)
}

/// `signatures/discord.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    /// The supported build per OS (`windows` -> `0.1.0.2498`).
    #[serde(default)]
    pub desktop: BTreeMap<String, String>,
    /// Discord's package of that build per OS and CPU.
    #[serde(default)]
    pub distros: BTreeMap<String, Distro>,
}

/// One of Discord's own packages, as its updater serves it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Distro {
    /// The file version of the client inside (`0.1.0.2498`).
    pub version: String,
    pub url: String,
    /// Lower-case hex.
    pub sha256: String,
    pub size: u64,
}

/// Why a manifest or one of its packages is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not JSON of the manifest's shape.
    Parse(String),
    /// A version that is not dotted numbers.
    Version(String),
    /// Not `https://` on Discord's download host.
    Url(String),
    Sha256,
    Size(u64),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::Parse(e) => write!(f, "discord.json does not parse: {e}"),
            Refused::Version(v) => write!(f, "discord.json lists an invalid version {v:?}"),
            Refused::Url(u) => write!(
                f,
                "discord.json lists a package outside Discord's host: {u}"
            ),
            Refused::Sha256 => f.write_str("discord.json lists a package without a valid SHA-256"),
            Refused::Size(s) => write!(f, "discord.json lists a package of {s} bytes"),
        }
    }
}

impl std::error::Error for Refused {}

impl Manifest {
    /// The manifest in `bytes`, with every version and package checked: one bad entry refuses the
    /// whole file, so a half-broken manifest never replaces the compiled-in one.
    pub fn parse(bytes: &[u8]) -> Result<Manifest, Refused> {
        let m: Manifest =
            serde_json::from_slice(bytes).map_err(|e| Refused::Parse(e.to_string()))?;
        for v in m.desktop.values() {
            parts(v).ok_or_else(|| Refused::Version(v.clone()))?;
        }
        for d in m.distros.values() {
            d.check()?;
        }
        Ok(m)
    }

    /// The compiled-in manifest.
    pub fn builtin() -> Manifest {
        Manifest::parse(BUILTIN.as_bytes()).expect("signatures/discord.json is valid")
    }

    /// The supported build on this OS.
    pub fn supported(&self) -> Option<&str> {
        self.desktop.get(OS).map(String::as_str)
    }

    /// Discord's package for this OS and CPU.
    pub fn distro(&self) -> Option<&Distro> {
        self.distros.get(&distro_key())
    }
}

impl Distro {
    /// `https://` on one of Discord's download hosts with no user, port or odd characters, a
    /// 64-digit hex SHA-256, a size between 1 byte and [`MAX_SIZE`], a dotted version.
    pub fn check(&self) -> Result<(), Refused> {
        parts(&self.version).ok_or_else(|| Refused::Version(self.version.clone()))?;
        if !url_allowed(&self.url) {
            return Err(Refused::Url(self.url.clone()));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Refused::Sha256);
        }
        if self.size == 0 || self.size > MAX_SIZE {
            return Err(Refused::Size(self.size));
        }
        Ok(())
    }
}

/// Whether `url` is `https://<Discord's download host>/<path>`.
pub fn url_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    let host_ok = HOSTS
        .iter()
        .any(|h| host == *h || host.strip_suffix(h).is_some_and(|sub| sub.ends_with('.')));
    host_ok
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && !path.is_empty()
        && !path.split('/').any(|seg| seg == "..")
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'\\' && b != b'@')
}

/// A dotted version's numbers (`0.1.0.2498`), `None` when it is not one.
pub fn parts(version: &str) -> Option<Vec<u32>> {
    let p: Option<Vec<u32>> = version
        .split('.')
        .map(|part| {
            (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
        })
        .collect();
    p.filter(|p| !p.is_empty())
}

/// Orders two dotted versions part by part; `None` when either is not one.
pub fn compare(installed: &str, supported: &str) -> Option<Ordering> {
    Some(parts(installed)?.cmp(&parts(supported)?))
}

/// The loader's log line when the running build is not the supported one, `None` when it is (or
/// nothing is listed for this OS). English, like the rest of the loader's log.
pub fn mismatch_line(installed: Option<&str>, m: &Manifest) -> Option<String> {
    let supported = m.supported()?;
    // Phoenix 2.0.x builds (`2.0.101989`) are numbered by the app, not by the desktop module the
    // manifest names (`0.1.0.2498`): the two cannot be ordered, and the structural locators cover
    // those builds, so there is nothing to warn of (#1151).
    if let (Some(i), Some(s)) = (installed.and_then(parts), parts(supported))
        && i.first() != s.first()
    {
        return None;
    }
    let how = match installed.and_then(|i| compare(i, supported)) {
        Some(Ordering::Equal) => return None,
        Some(Ordering::Less) => "older than",
        Some(Ordering::Greater) => "newer than",
        None => "not",
    };
    Some(format!(
        "warning: Discord build {} is {how} the build this PhoeCord supports ({supported}); \
         hooks whose signatures miss stay off (the structural locators still apply). The PhoeCord \
         app can download the supported build.",
        installed.unwrap_or("unknown"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distro(url: &str, sha: &str, size: u64) -> Distro {
        Distro {
            version: "0.1.0.2498".into(),
            url: url.into(),
            sha256: sha.into(),
            size,
        }
    }

    const SHA: &str = "b059a27c8e245642946211e5d485df316e1b1e0dbb448ed145083e64baaab67a";
    const URL: &str = "https://development.dl2.discordapp.net/distro/phoenix/development/win/x64/2.0.1/full.distro";

    #[test]
    fn the_builtin_manifest_is_valid_and_names_windows() {
        let m = Manifest::builtin();
        assert_eq!(
            m.desktop.get("windows").map(String::as_str),
            Some("0.1.0.2498")
        );
        let x64 = &m.distros["windows-x86_64"];
        assert_eq!(x64.sha256, SHA);
        assert_eq!(x64.size, 230_508_740);
        assert_eq!(x64.url, URL);
        let arm = &m.distros["windows-aarch64"];
        assert_eq!(arm.size, 214_619_611);
        assert_eq!(
            arm.sha256,
            "2978eda4d6492d249e2dc701496cd706f685f72862fac44b800d258f881857ac"
        );
        for d in m.distros.values() {
            assert_eq!(
                Some(d.version.as_str()),
                m.desktop.get("windows").map(String::as_str)
            );
        }
    }

    #[test]
    fn only_discords_download_host_over_https() {
        assert!(url_allowed(URL));
        assert!(url_allowed("https://dl2.discordapp.net/a/full.distro"));
        assert!(url_allowed("https://dl.discordapp.net/a"));
        for bad in [
            "http://development.dl2.discordapp.net/x",
            "https://evil.com/dl2.discordapp.net/x",
            "https://dl2.discordapp.net.evil.com/x",
            "https://evildl2.discordapp.net/x",
            "https://media.discordapp.net/attachments/x",
            "https://cdn.discordapp.com/x",
            "https://user@dl2.discordapp.net/x",
            "https://dl2.discordapp.net:8443/x",
            "https://dl2.discordapp.net/",
            "https://dl2.discordapp.net",
            "https://dl2.discordapp.net/a/../b",
            "https://dl2.discordapp.net/a b",
            "ftp://dl2.discordapp.net/x",
            "",
        ] {
            assert!(!url_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn a_package_needs_a_hash_and_a_sane_size() {
        assert_eq!(distro(URL, SHA, 1).check(), Ok(()));
        assert_eq!(distro(URL, &SHA[1..], 1).check(), Err(Refused::Sha256));
        assert_eq!(
            distro(URL, &SHA.replace('b', "z"), 1).check(),
            Err(Refused::Sha256)
        );
        assert_eq!(distro(URL, SHA, 0).check(), Err(Refused::Size(0)));
        assert_eq!(
            distro(URL, SHA, MAX_SIZE + 1).check(),
            Err(Refused::Size(MAX_SIZE + 1))
        );
        assert!(matches!(
            distro("https://example.com/x", SHA, 1).check(),
            Err(Refused::Url(_))
        ));
        let mut d = distro(URL, SHA, 1);
        d.version = "../../x".into();
        assert!(matches!(d.check(), Err(Refused::Version(_))));
    }

    #[test]
    fn one_bad_entry_refuses_the_whole_manifest() {
        let ok = format!(
            r#"{{"desktop":{{"windows":"0.1.0.2498"}},"distros":{{"windows-x86_64":{{"version":"0.1.0.2498","url":"{URL}","sha256":"{SHA}","size":5}}}}}}"#
        );
        assert!(Manifest::parse(ok.as_bytes()).is_ok());
        let bad = ok.replace("\"size\":5", "\"size\":0");
        assert!(Manifest::parse(bad.as_bytes()).is_err());
        let bad = ok.replace("\"windows\":\"0.1.0.2498\"", "\"windows\":\"latest\"");
        assert!(matches!(
            Manifest::parse(bad.as_bytes()),
            Err(Refused::Version(_))
        ));
        assert!(matches!(Manifest::parse(b"<html>"), Err(Refused::Parse(_))));
        // Unknown keys (an `android` block) are ignored; missing blocks are empty.
        let m = Manifest::parse(br#"{"android":{"versionCode":1}}"#).unwrap();
        assert_eq!(m, Manifest::default());
    }

    #[test]
    fn the_log_line_names_both_builds() {
        let mut m = Manifest::default();
        m.desktop.insert(OS.into(), "0.1.0.2498".into());
        assert_eq!(mismatch_line(Some("0.1.0.2498"), &m), None);
        let older = mismatch_line(Some("0.1.0.2208"), &m).unwrap();
        assert!(older.contains("0.1.0.2208 is older than") && older.contains("(0.1.0.2498)"));
        assert!(
            mismatch_line(Some("0.1.0.3000"), &m)
                .unwrap()
                .contains("newer than")
        );
        assert!(mismatch_line(None, &m).unwrap().contains("unknown is not"));
        // A Phoenix 2.0.x build is numbered by the app, not the module: no warning (#1151).
        assert_eq!(mismatch_line(Some("2.0.101989"), &m), None);
        assert_eq!(mismatch_line(Some("1.0"), &Manifest::default()), None);
    }

    #[test]
    fn orders_versions() {
        assert_eq!(compare("0.1.0.2208", "0.1.0.2498"), Some(Ordering::Less));
        assert_eq!(compare("0.1.0.2498", "0.1.0.2498"), Some(Ordering::Equal));
        assert_eq!(compare("0.1.1.0", "0.1.0.2498"), Some(Ordering::Greater));
        assert_eq!(compare("0.1.0-dev", "0.1.0.2498"), None);
        assert_eq!(parts("0.1.0.2498.partial"), None);
        assert_eq!(parts(""), None);
        assert_eq!(parts("1..2"), None);
        assert_eq!(parts("+1"), None);
    }
}
