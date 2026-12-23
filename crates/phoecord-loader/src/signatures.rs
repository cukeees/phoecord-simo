//! `signatures/*.toml`: named AOB signatures per client build, and their resolution against the
//! bytes of the client's `.text` section. Format: `signatures/README.md`.
//!
//! ```toml
//! [build."0.0.123"]
//! theme_palette = { aob = "48 8D 0D ?? ?? ?? ?? E8", rip = 3 }
//! ```
//!
//! A signature resolves only if it matches exactly once; with `rip = N` the match is a
//! `rel32` operand at byte `N` of the match (instruction end = `N + 4`) and the result is the address
//! it points to, otherwise the result is the start of the match. Results are RVAs.

use crate::aob::Pattern;
use crate::version::ClientVersion;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt, fs, io,
    path::{Path, PathBuf},
};

/// The public signature tables compiled in (`signatures/phoenix.toml`, task 2.2.10): every user
/// has them without a download. A table of the same build key in [`default_dir`] replaces one of
/// these (a hot-fix).
/// Hooks that older tables list but the structural locators (`phoecord-sigs`) now find from code
/// flow on every build, so a table may leave them out.
pub const STRUCTURAL: &[&str] = &[
    "rust_alloc",
    "rust_dealloc",
    "http_poll",
    "http_send",
    "gateway_frame",
    "gateway_inflate",
    "gateway_send",
    "gateway_send_text",
    "frame_schedule",
    "app_notify",
    "bytes_static_vtable",
    "client_state",
];

pub const BUILTIN: &str = include_str!("../../../signatures/phoenix.toml");

/// Where the loader reads signatures: `%LOCALAPPDATA%\PhoeCord\signatures`, given the value of
/// `LOCALAPPDATA`. The installer writes hot-fixes to the same place (2.2.10).
pub fn default_dir(local_app_data: Option<OsString>) -> Option<PathBuf> {
    Some(
        PathBuf::from(local_app_data?)
            .join("PhoeCord")
            .join("signatures"),
    )
}

/// The `*.toml` files of `dir` in the order the loader reads them (by path, so a later file
/// replaces a build of the same key).
fn toml_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths: Vec<_> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    paths.sort();
    Ok(paths)
}

/// Lowercase hex SHA-256 over every `*.toml` file of `dir`, in the loader's read order: each
/// file's name and contents, length-prefixed so no two folders hash alike by moving bytes from one
/// file to the next. Any change the loader could see (a file added, removed, renamed or edited,
/// even a comment) changes it; a folder that does not exist hashes like an empty one. Part of the
/// key of the Phoenix check cache (2.2.8): a signature hot-fix (2.2.10) re-runs the check.
///
/// The PhoeCord release and its locators' code are part of it: most hooks are found by the
/// structural locators, not by a table, so what one release did not find (or failed with, the
/// "failed" mark) says nothing about the next one.
pub fn folder_hash(dir: &Path) -> io::Result<String> {
    folder_hash_as(dir, crate::structural::PHOECORD, phoecord_sigs::SOURCE)
}

/// [`folder_hash`] as release `phoecord` with the locator code `source` (tests).
fn folder_hash_as(dir: &Path, phoecord: &str, source: &str) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    let files = match toml_files(dir) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    let mut h = Sha256::new();
    for part in [phoecord, source] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    // The compiled-in tables count too: a PhoeCord update with new signatures re-runs the check.
    h.update((BUILTIN.len() as u64).to_le_bytes());
    h.update(BUILTIN.as_bytes());
    for p in files {
        let name = p
            .file_name()
            .map_or_else(Vec::new, |n| n.to_string_lossy().as_bytes().to_vec());
        let body = fs::read(&p)?;
        h.update((name.len() as u64).to_le_bytes());
        h.update(&name);
        h.update((body.len() as u64).to_le_bytes());
        h.update(&body);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Debug)]
pub enum SignatureError {
    Toml(String),
    Aob {
        build: String,
        name: String,
        error: String,
    },
    Io(io::Error),
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignatureError::Toml(e) => write!(f, "invalid signature file: {e}"),
            SignatureError::Aob { build, name, error } => {
                write!(f, "build {build}, signature {name}: {error}")
            }
            SignatureError::Io(e) => write!(f, "cannot read signature file: {e}"),
        }
    }
}

impl std::error::Error for SignatureError {}

#[derive(Debug, PartialEq, Eq)]
pub enum ResolveError {
    NotFound,
    Ambiguous(usize),
    /// The `rip` operand lies outside the scanned bytes or the target is outside the module.
    BadRip,
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::NotFound => f.write_str("no match"),
            ResolveError::Ambiguous(n) => write!(f, "ambiguous: {n}+ matches"),
            ResolveError::BadRip => f.write_str("rip operand out of range"),
        }
    }
}

#[derive(Deserialize)]
struct RawFile {
    #[serde(default)]
    build: BTreeMap<String, BTreeMap<String, RawEntry>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    aob: String,
    rip: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Signature {
    pub name: String,
    pub pattern: Pattern,
    pub rip: Option<usize>,
}

impl Signature {
    /// Resolves against `.text` bytes; `text_rva` is where `.text` starts in the module.
    pub fn resolve(&self, text: &[u8], text_rva: u32) -> Result<u32, ResolveError> {
        let mut it = self.pattern.find_all(text);
        let at = it.next().ok_or(ResolveError::NotFound)?;
        if it.next().is_some() {
            return Err(ResolveError::Ambiguous(2 + it.count()));
        }
        let rva = i64::from(text_rva) + at as i64;
        let target = match self.rip {
            None => rva,
            Some(n) => {
                let op = at.checked_add(n).ok_or(ResolveError::BadRip)?;
                let disp = text
                    .get(op..op + 4)
                    .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .ok_or(ResolveError::BadRip)?;
                rva + n as i64 + 4 + i64::from(disp)
            }
        };
        u32::try_from(target).map_err(|_| ResolveError::BadRip)
    }
}

/// All signatures from one or more files, keyed by build key.
#[derive(Debug, Default)]
pub struct SignatureSet {
    builds: BTreeMap<String, Vec<Signature>>,
}

impl SignatureSet {
    pub fn parse(toml_text: &str) -> Result<SignatureSet, SignatureError> {
        let raw: RawFile =
            toml::from_str(toml_text).map_err(|e| SignatureError::Toml(e.to_string()))?;
        let mut set = SignatureSet::default();
        for (build, entries) in raw.build {
            let mut sigs = Vec::with_capacity(entries.len());
            for (name, e) in entries {
                let pattern = Pattern::parse(&e.aob).map_err(|err| SignatureError::Aob {
                    build: build.clone(),
                    name: name.clone(),
                    error: err.to_string(),
                })?;
                sigs.push(Signature {
                    name,
                    pattern,
                    rip: e.rip,
                });
            }
            set.builds.insert(build, sigs);
        }
        Ok(set)
    }

    /// Loads every `*.toml` in `dir` (sorted by name; a later file replaces a build of the same
    /// key). Files that fail to parse are skipped and reported in the second element.
    pub fn load_dir(dir: &Path) -> io::Result<(SignatureSet, Vec<(String, SignatureError)>)> {
        let mut all = SignatureSet::default();
        let mut errors = Vec::new();
        for p in toml_files(dir)? {
            let label = p
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into());
            match fs::read_to_string(&p)
                .map_err(SignatureError::Io)
                .and_then(|t| SignatureSet::parse(&t))
            {
                Ok(s) => all.builds.extend(s.builds),
                Err(e) => errors.push((label, e)),
            }
        }
        Ok((all, errors))
    }

    /// The compiled-in tables ([`BUILTIN`]), then every `*.toml` of `dir` on top (a table of the
    /// same build key replaces the compiled-in one). A missing folder is no error: the compiled-in
    /// tables alone. Files that fail to parse are skipped and reported.
    pub fn load_with_builtin(dir: Option<&Path>) -> (SignatureSet, Vec<(String, SignatureError)>) {
        let mut errors = Vec::new();
        let mut all = match SignatureSet::parse(BUILTIN) {
            Ok(s) => s,
            Err(e) => {
                errors.push(("(built in)".to_string(), e));
                SignatureSet::default()
            }
        };
        if let Some(dir) = dir {
            match SignatureSet::load_dir(dir) {
                Ok((folder, mut errs)) => {
                    all.builds.extend(folder.builds);
                    errors.append(&mut errs);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => errors.push((dir.display().to_string(), SignatureError::Io(e))),
            }
        }
        (all, errors)
    }

    /// One warning per hot-fix table in `dir` that replaces a compiled-in table with fewer
    /// entries than it has (2.4.22): the built-in entries it leaves out are not looked for at all,
    /// so their features stay off. A file that does not parse is left to the load's own errors.
    pub fn shrinking_hot_fixes(dir: &Path) -> Vec<String> {
        let Ok(builtin) = SignatureSet::parse(BUILTIN) else {
            return Vec::new();
        };
        let Ok(files) = toml_files(dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for path in files {
            let Ok(set) = fs::read_to_string(&path)
                .map_err(SignatureError::Io)
                .and_then(|t| SignatureSet::parse(&t))
            else {
                continue;
            };
            let file = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            for (build, sigs) in &set.builds {
                if let Some(built_in) = builtin.builds.get(build)
                    && sigs.len() < built_in.len()
                {
                    out.push(format!(
                        "hot-fix table {file} for {build} has {} entries, the built-in had {}; \
                         the built-in entries it leaves out stay off",
                        sigs.len(),
                        built_in.len()
                    ));
                }
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.builds.is_empty()
    }

    /// Every build key with the number of signatures in its table.
    pub fn builds(&self) -> impl Iterator<Item = (&str, usize)> {
        self.builds.iter().map(|(k, s)| (k.as_str(), s.len()))
    }

    /// The hooks the fullest table names that the table of `version` lacks. `None`: no table
    /// for that version. Used to tell "checked on this build" from "listed, but partly checked".
    ///
    /// The transport hooks in [`STRUCTURAL`] are found from code flow and need no table entry.
    pub fn missing_for(&self, version: &str) -> Option<Vec<String>> {
        let own = self.builds.iter().find(|(k, _)| {
            k.as_str() == version || k.split_once('+').is_some_and(|(v, _)| v == version)
        })?;
        let fullest = self.builds.values().max_by_key(|s| s.len())?;
        let have: std::collections::BTreeSet<&str> =
            own.1.iter().map(|s| s.name.as_str()).collect();
        Some(
            fullest
                .iter()
                .filter(|s| {
                    !have.contains(s.name.as_str()) && !STRUCTURAL.contains(&s.name.as_str())
                })
                .map(|s| s.name.clone())
                .collect(),
        )
    }

    /// Picks the table for a client: first `"<version>+<hash prefix>"` (prefix of at least 8 hex
    /// digits of the `.text` hash), then plain `"<version>"`. Returns the matching key too.
    pub fn select(&self, v: &ClientVersion) -> Option<(&str, &[Signature])> {
        let version = v.file_version.as_deref()?;
        let by_hash = self.builds.iter().find(|(k, _)| {
            k.split_once('+').is_some_and(|(ver, h)| {
                ver == version && h.len() >= 8 && v.text_hash.starts_with(&h.to_ascii_lowercase())
            })
        });
        by_hash
            .or_else(|| self.builds.get_key_value(version))
            .map(|(k, s)| (k.as_str(), s.as_slice()))
    }
}

/// Resolves every signature; each result is independent, so one miss disables only its feature.
pub fn resolve_all<'a>(
    sigs: &'a [Signature],
    text: &[u8],
    text_rva: u32,
) -> Vec<(&'a str, Result<u32, ResolveError>)> {
    sigs.iter()
        .map(|s| (s.name.as_str(), s.resolve(text, text_rva)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ver(v: &str, hash: &str) -> ClientVersion {
        ClientVersion {
            file_version: Some(v.into()),
            text_hash: hash.into(),
            text_rva: 0x1000,
            text_len: 0,
        }
    }

    const TOML: &str = r#"
        [build."1.0.0.1"]
        plain = { aob = "55 8B EC" }
        via_rip = { aob = "48 8D 0D ?? ?? ?? ?? E8", rip = 3 }

        [build."1.0.0.2"]
        plain = { aob = "55 8B EC" }

        [build."1.0.0.2+deadbeef"]
        plain = { aob = "CC CC CC" }
    "#;

    #[test]
    fn parses_and_selects() {
        let set = SignatureSet::parse(TOML).unwrap();
        let (k, s) = set.select(&ver("1.0.0.1", "00")).unwrap();
        assert_eq!((k, s.len()), ("1.0.0.1", 2));
        // The hash-qualified key wins over the plain version key.
        let (k, _) = set.select(&ver("1.0.0.2", "deadbeef0000")).unwrap();
        assert_eq!(k, "1.0.0.2+deadbeef");
        let (k, _) = set.select(&ver("1.0.0.2", "0123abcd")).unwrap();
        assert_eq!(k, "1.0.0.2");
        assert!(set.select(&ver("9.9.9.9", "00")).is_none());
        assert!(
            set.select(&ClientVersion {
                file_version: None,
                text_hash: "00".into(),
                text_rva: 0,
                text_len: 0
            })
            .is_none()
        );
    }

    #[test]
    fn rejects_bad_input() {
        assert!(SignatureSet::parse("[build.\"1\"]\nx = { aob = \"ZZ\" }").is_err());
        assert!(SignatureSet::parse("[build.\"1\"]\nx = { aob = \"?? ??\" }").is_err());
        assert!(SignatureSet::parse("[build.\"1\"]\nx = { aob = \"55\", typo = 1 }").is_err());
        assert!(SignatureSet::parse("not toml [").is_err());
    }

    #[test]
    fn plain_and_rip_resolution() {
        let set = SignatureSet::parse(TOML).unwrap();
        let (_, sigs) = set.select(&ver("1.0.0.1", "00")).unwrap();
        // text: pad, `lea rcx,[rip+0x10]; call`, pad ... target = 0x10 past the lea's end.
        let mut text = vec![0u8; 0x40];
        text[4..7].copy_from_slice(&[0x48, 0x8D, 0x0D]);
        text[7..11].copy_from_slice(&0x10i32.to_le_bytes());
        text[11] = 0xE8;
        text[0x20..0x23].copy_from_slice(&[0x55, 0x8B, 0xEC]);
        let r = resolve_all(sigs, &text, 0x1000);
        let get = |n: &str| r.iter().find(|(k, _)| *k == n).unwrap().1.as_ref().copied();
        assert_eq!(get("plain"), Ok(0x1020));
        // match at 4, operand at 7, instruction end at 11, target = 11 + 0x10.
        assert_eq!(get("via_rip"), Ok(0x1000 + 11 + 0x10));
    }

    #[test]
    fn negative_rip_displacement() {
        let sig = Signature {
            name: "x".into(),
            pattern: Pattern::parse("E8 ?? ?? ?? ??").unwrap(),
            rip: Some(1),
        };
        let mut text = vec![0u8; 0x20];
        text[0x10] = 0xE8;
        text[0x11..0x15].copy_from_slice(&(-0x10i32).to_le_bytes());
        // end = 0x15, target = 0x05.
        assert_eq!(sig.resolve(&text, 0x2000), Ok(0x2005));
    }

    #[test]
    fn misses_are_distinguished() {
        let p = |s| Signature {
            name: "x".into(),
            pattern: Pattern::parse(s).unwrap(),
            rip: None,
        };
        let text = [1u8, 2, 3, 1, 2, 3];
        assert_eq!(p("09 09").resolve(&text, 0), Err(ResolveError::NotFound));
        assert_eq!(
            p("01 02").resolve(&text, 0),
            Err(ResolveError::Ambiguous(2))
        );
        let near_end = Signature {
            rip: Some(4),
            ..p("03")
        };
        assert_eq!(near_end.resolve(&[0, 3], 0), Err(ResolveError::BadRip));
        let before_zero = Signature {
            rip: Some(1),
            ..p("E8 ?? ?? ?? ??")
        };
        let t = [0xE8, 0, 0, 0, 0x80]; // disp = i32::MIN
        assert_eq!(before_zero.resolve(&t, 0), Err(ResolveError::BadRip));
    }

    /// The same logical function, located by one signature in two adjacent builds where its
    /// absolute position and the surrounding addresses differ.
    #[test]
    fn same_signature_finds_function_in_two_builds() {
        let set = SignatureSet::parse(
            "[build.\"1\"]\nf = { aob = \"48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B D8\", rip = 3 }\n\
             [build.\"2\"]\nf = { aob = \"48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B D8\", rip = 3 }",
        )
        .unwrap();
        let func = [0x55u8, 0x48, 0x89, 0xE5, 0x5D, 0xC3];
        let build = |pad: usize, call_disp: i32| {
            let mut t = vec![0xCCu8; pad];
            // lea rcx,[rip+0x30]; call rel32; mov rbx,rax. The lea ends 0x30 bytes before the
            // function.
            t.extend([0x48, 0x8D, 0x0D]);
            t.extend(0x30i32.to_le_bytes());
            let target = t.len() + 0x30;
            t.push(0xE8);
            t.extend(call_disp.to_le_bytes());
            t.extend([0x48, 0x8B, 0xD8]);
            t.resize(target, 0xCC);
            t.extend(func);
            (t, target as u32)
        };
        for (key, pad, disp) in [("1", 0x20usize, 0x1234), ("2", 0x91, -0x777)] {
            let (text, expected) = build(pad, disp);
            let (_, sigs) = set
                .select(&ver(key, "00"))
                .map(|(k, s)| (k.to_owned(), s))
                .unwrap();
            let rva = sigs[0].resolve(&text, 0x1000).unwrap();
            assert_eq!(rva, 0x1000 + expected);
            assert_eq!(&text[expected as usize..][..func.len()], &func);
        }
    }

    #[test]
    fn load_dir_skips_bad_files() {
        let dir = std::env::temp_dir().join(format!("phoecord-sig-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.toml"), TOML).unwrap();
        std::fs::write(dir.join("b.toml"), "garbage [").unwrap();
        std::fs::write(dir.join("c.txt"), "ignored").unwrap();
        let (set, errors) = SignatureSet::load_dir(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!set.is_empty());
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, "b.toml");
    }

    #[test]
    fn folder_hash_follows_every_toml_file_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("phoecord-sig-hash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A missing folder hashes like an empty one.
        let missing = folder_hash(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let empty = folder_hash(&dir).unwrap();
        assert_eq!(missing, empty);
        std::fs::write(dir.join("a.toml"), TOML).unwrap();
        let one = folder_hash(&dir).unwrap();
        assert_ne!(one, empty);
        // Files the loader does not read change nothing.
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert_eq!(folder_hash(&dir).unwrap(), one);
        // A comment is a change; so is a rename and a second file.
        std::fs::write(dir.join("a.toml"), format!("# hot-fix\n{TOML}")).unwrap();
        let edited = folder_hash(&dir).unwrap();
        assert_ne!(edited, one);
        std::fs::rename(dir.join("a.toml"), dir.join("b.toml")).unwrap();
        assert_ne!(folder_hash(&dir).unwrap(), edited);
        std::fs::write(dir.join("c.toml"), "# c").unwrap();
        let two = folder_hash(&dir).unwrap();
        assert_ne!(two, edited);
        // Moving bytes from one file into the next is not the same folder.
        std::fs::write(dir.join("b.toml"), "ab").unwrap();
        std::fs::write(dir.join("c.toml"), "c").unwrap();
        let before = folder_hash(&dir).unwrap();
        std::fs::write(dir.join("b.toml"), "a").unwrap();
        std::fs::write(dir.join("c.toml"), "bc").unwrap();
        assert_ne!(folder_hash(&dir).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What an older release did not find, or failed with, is checked again by the next one even
    /// when no signature table changed.
    #[test]
    fn folder_hash_changes_with_the_release_and_its_locators() {
        let dir = tempfile::tempdir().unwrap();
        let old = folder_hash_as(dir.path(), "1.4.3", "aa").unwrap();
        assert_eq!(folder_hash_as(dir.path(), "1.4.3", "aa").unwrap(), old);
        assert_ne!(folder_hash_as(dir.path(), "1.4.4", "aa").unwrap(), old);
        assert_ne!(folder_hash_as(dir.path(), "1.4.3", "bb").unwrap(), old);
        let here = folder_hash_as(
            dir.path(),
            crate::structural::PHOECORD,
            phoecord_sigs::SOURCE,
        );
        assert_eq!(folder_hash(dir.path()).unwrap(), here.unwrap());
    }

    /// A hot-fix table that replaces a compiled-in one with fewer entries is reported, by file,
    /// build and both counts; one with at least as many, or for another build, is not.
    #[test]
    fn a_hot_fix_with_fewer_entries_than_the_built_in_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("network.toml"),
            "[build.\"0.1.0.2208\"]\nhttp_send = { aob = \"55 8B EC\" }\n\
             [build.\"9.9.9.9\"]\nx = { aob = \"55\" }\n",
        )
        .unwrap();
        let built_in = SignatureSet::parse(BUILTIN)
            .unwrap()
            .builds
            .get("0.1.0.2208")
            .map(Vec::len)
            .unwrap();
        let warnings = SignatureSet::shrinking_hot_fixes(dir.path());
        assert_eq!(
            warnings,
            [format!(
                "hot-fix table network.toml for 0.1.0.2208 has 1 entries, the built-in had \
                 {built_in}; the built-in entries it leaves out stay off"
            )]
        );
        assert!(SignatureSet::shrinking_hot_fixes(&dir.path().join("absent")).is_empty());
    }
}
