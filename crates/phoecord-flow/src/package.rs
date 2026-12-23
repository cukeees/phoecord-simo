//! The package `phoecord-flow-<version>.zip` of PhoeCord's own release: is it the signed one, and is
//! there nothing in it that should not be.

use crate::table::Table;
use crate::{EXE, files};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};

/// The release's checksum list and its signature (`phoecord_installer::update`).
pub const SUMS: &str = "SHA256SUMS";
pub const SUMS_SIG: &str = "SHA256SUMS.minisig";
/// Size limits: the list, the signature, the package, one file in it.
pub const SUMS_LIMIT: u64 = 1 << 20;
pub const SIG_LIMIT: u64 = 4 << 10;
pub const ZIP_LIMIT: u64 = 32 << 20;
const FILE_LIMIT: u64 = 16 << 20;

/// PhoeCord's release key (the second one: every release since 1.0.0 is signed with it).
const RELEASE_KEY: &str = include_str!("../../phoecord-installer/update-key-2.pub");

/// The key packages of this build must be signed with.
pub fn key() -> &'static str {
    if cfg!(feature = "test-key") {
        crate::test_key::PUBLIC
    } else {
        RELEASE_KEY
    }
}

pub fn asset_name(version: &str) -> String {
    format!("phoecord-flow-{version}.zip")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bad {
    Signature,
    /// Signed for another version; its trusted comment.
    Version(String),
    NotListed,
    Hash,
    Content(String),
}

impl std::fmt::Display for Bad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Bad::Signature => write!(f, "SHA256SUMS is not signed with PhoeCord's key"),
            Bad::Version(c) => write!(f, "SHA256SUMS is signed for another release ({c})"),
            Bad::NotListed => write!(f, "the package is not in SHA256SUMS"),
            Bad::Hash => write!(f, "the package does not match SHA256SUMS"),
            Bad::Content(why) => write!(f, "the package is wrong: {why}"),
        }
    }
}

impl std::error::Error for Bad {}

/// The package's hash, from a list signed with `key` for `version`.
pub fn signed_hash(key: &str, sums: &[u8], sig: &[u8], version: &str) -> Result<String, Bad> {
    let key = minisign_verify::PublicKey::decode(key).map_err(|_| Bad::Signature)?;
    let sig = std::str::from_utf8(sig).map_err(|_| Bad::Signature)?;
    let sig = minisign_verify::Signature::decode(sig).map_err(|_| Bad::Signature)?;
    // Prehashed (current minisign) signatures only, as for PhoeCord's own updates.
    key.verify(sums, &sig, false).map_err(|_| Bad::Signature)?;
    let comment = sig.trusted_comment().trim_end();
    if comment != format!("phoecord {version}") {
        return Err(Bad::Version(comment.to_string()));
    }
    let name = asset_name(version);
    std::str::from_utf8(sums)
        .map_err(|_| Bad::NotListed)?
        .lines()
        .find_map(|l| {
            let (hash, file) = l.trim().split_once(char::is_whitespace)?;
            let file = file.trim_start().trim_start_matches('*');
            (file == name && hash.len() == 64).then(|| hash.to_ascii_lowercase())
        })
        .ok_or(Bad::NotListed)
}

/// Is `zip` the package of `version`? All three files may come from anywhere.
pub fn verify(key: &str, sums: &[u8], sig: &[u8], zip: &[u8], version: &str) -> Result<(), Bad> {
    if signed_hash(key, sums, sig, version)? != files::sha256_hex(zip) {
        return Err(Bad::Hash);
    }
    Ok(())
}

/// The name of a licence or notice file: nothing runs it, but it must not leave the folder.
fn is_notice(name: &str) -> bool {
    let plain = |s: &str| {
        s.ends_with(".txt")
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b))
    };
    name == "THIRD-PARTY.txt" || name.strip_prefix("licenses/").is_some_and(plain)
}

fn open(zip: &[u8]) -> Result<zip::ZipArchive<Cursor<&[u8]>>, Bad> {
    zip::ZipArchive::new(Cursor::new(zip)).map_err(|e| Bad::Content(e.to_string()))
}

/// PhoeCord's own program out of a package that passed [`verify`]. What else is in there is checked
/// by that program, which has the hashes; the installer carries none of them.
pub fn service(zip: &[u8]) -> Result<Vec<u8>, Bad> {
    let mut archive = open(zip)?;
    let f = archive
        .by_name(EXE)
        .map_err(|_| Bad::Content(format!("{EXE} is missing")))?;
    let mut bytes = Vec::new();
    f.take(FILE_LIMIT)
        .read_to_end(&mut bytes)
        .map_err(|e| Bad::Content(format!("{EXE}: {e}")))?;
    Ok(bytes)
}

/// The names of the package's files without the licences, sorted: the elevated step names a blocked
/// one by its place in here ([`crate::Exit::Blocked`]).
pub fn parts<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut v: Vec<String> = names
        .into_iter()
        .filter(|n| !is_notice(n) && !n.ends_with('/'))
        .map(str::to_string)
        .collect();
    v.sort();
    v
}

/// [`parts`] of a package.
pub fn parts_of(zip: &[u8]) -> Vec<String> {
    let Ok(archive) = open(zip) else {
        return vec![];
    };
    let names: Vec<_> = archive.file_names().flatten().collect();
    parts(names.iter().map(|n| n.as_ref()))
}

/// The package's files. Every pinned file is there with its hash, PhoeCord's own program too, and
/// apart from the licences there is nothing else.
pub fn unpack(zip: &[u8], table: &Table) -> Result<BTreeMap<String, Vec<u8>>, Bad> {
    let bad = |why: String| Bad::Content(why);
    let mut archive = open(zip)?;
    if archive.len() > 200 {
        return Err(bad("too many files".into()));
    }
    let mut out = BTreeMap::new();
    for i in 0..archive.len() {
        let mut f = archive.by_index(i).map_err(|e| bad(e.to_string()))?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().map_err(|e| bad(e.to_string()))?.into_owned();
        let pinned = table.files.iter().find(|p| p.name == name);
        if pinned.is_none() && name != EXE && !is_notice(&name) {
            return Err(bad(format!("{name:?} does not belong there")));
        }
        let mut bytes = Vec::new();
        f.by_ref()
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| bad(format!("{name}: {e}")))?;
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(bad(format!("{name} is too big")));
        }
        if pinned.is_some_and(|p| p.sha256 != files::sha256_hex(&bytes)) {
            return Err(bad(format!("{name} is not the pinned file")));
        }
        if out.insert(name.clone(), bytes).is_some() {
            return Err(bad(format!("{name} is there twice")));
        }
    }
    let needed = table.files.iter().map(|p| p.name.as_str()).chain([EXE]);
    for n in needed {
        if !out.contains_key(n) {
            return Err(bad(format!("{n} is missing")));
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::signer;
    use crate::table::PinnedFile;
    use std::io::Write;

    pub(crate) const V: &str = "1.5.0";

    pub(crate) fn small_table() -> Table {
        Table {
            revision: 4,
            common: vec![],
            strategies: vec![],
            files: vec![PinnedFile {
                name: "winws2.exe".into(),
                sha256: files::sha256_hex(b"winws"),
            }],
        }
    }

    pub(crate) fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (n, b) in entries {
            z.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    pub(crate) fn good_zip() -> Vec<u8> {
        zip_of(&[
            ("winws2.exe", b"winws"),
            (EXE, b"service"),
            ("licenses/zlib.txt", b"zlib"),
        ])
    }

    /// SHA256SUMS of `zip` as `version`'s package, and its signature.
    pub(crate) fn signed(zip: &[u8], version: &str) -> (Vec<u8>, Vec<u8>) {
        let sums = format!("{}  {}\n", files::sha256_hex(zip), asset_name(version)).into_bytes();
        let sig = signer::sign(crate::test_key::SEED, &sums, &format!("phoecord {version}"));
        (sums, sig)
    }

    #[test]
    fn only_the_package_signed_for_this_version_passes() {
        let key = crate::test_key::PUBLIC;
        let zip = good_zip();
        let (sums, sig) = signed(&zip, V);
        assert_eq!(verify(key, &sums, &sig, &zip, V), Ok(()));
        // PhoeCord's real key did not sign this.
        assert_eq!(
            verify(RELEASE_KEY, &sums, &sig, &zip, V),
            Err(Bad::Signature)
        );
        let other = signer::sign(8, &sums, "phoecord 1.5.0");
        assert_eq!(verify(key, &sums, &other, &zip, V), Err(Bad::Signature));
        assert_eq!(verify(key, &sums, b"", &zip, V), Err(Bad::Signature));
        assert_eq!(verify(key, b"x", &sig, &zip, V), Err(Bad::Signature));
        assert_eq!(
            verify(key, &sums, &sig, &zip, "1.4.0"),
            Err(Bad::Version("phoecord 1.5.0".into()))
        );
        let mut changed = zip.clone();
        changed[40] ^= 1;
        assert_eq!(verify(key, &sums, &sig, &changed, V), Err(Bad::Hash));
        let sums = b"00  something-else\n";
        let sig = signer::sign(crate::test_key::SEED, sums, "phoecord 1.5.0");
        assert_eq!(verify(key, sums, &sig, &zip, V), Err(Bad::NotListed));
    }

    #[test]
    fn the_test_key_is_the_examples_and_not_the_releases() {
        assert_eq!(
            signer::public(crate::test_key::SEED).trim(),
            crate::test_key::PUBLIC.trim()
        );
        assert_ne!(crate::test_key::PUBLIC.trim(), RELEASE_KEY.trim());
        minisign_verify::PublicKey::decode(RELEASE_KEY).unwrap();
        #[cfg(not(feature = "test-key"))]
        assert_eq!(key(), RELEASE_KEY);
    }

    #[test]
    fn a_package_with_anything_else_in_it_is_refused() {
        let t = small_table();
        let all = unpack(&good_zip(), &t).unwrap();
        assert_eq!(all.len(), 3);
        // Both sides of the administrator question count the same way.
        assert_eq!(parts_of(&good_zip()), [EXE, "winws2.exe"]);
        assert_eq!(parts(all.keys().map(String::as_str)), parts_of(&good_zip()));
        assert_eq!(service(&good_zip()).unwrap(), b"service");
        // A folder's own entry does not move the places.
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        z.add_directory("licenses", o).unwrap();
        for (n, b) in [("winws2.exe", &b"winws"[..]), (EXE, b"service")] {
            z.start_file(n, o).unwrap();
            z.write_all(b).unwrap();
        }
        let zip = z.finish().unwrap().into_inner();
        let all = unpack(&zip, &t).unwrap();
        assert_eq!(parts(all.keys().map(String::as_str)), parts_of(&zip));
        assert!(service(&zip_of(&[("winws2.exe", b"winws")])).is_err());
        let base: [(&str, &[u8]); 2] = [("winws2.exe", b"winws"), (EXE, b"service")];
        for bad in [
            "version.dll",
            "../evil.txt",
            "..\\evil.txt",
            "licenses/../evil.txt",
            "licenses/a/b.txt",
            "licenses/a:b.txt",
            "licenses/x.dll",
            "C:/evil.txt",
            "/evil.txt",
            "WINWS2.EXE",
        ] {
            let mut e = base.to_vec();
            e.push((bad, b"x"));
            assert!(unpack(&zip_of(&e), &t).is_err(), "{bad}");
        }
        for (missing, changed) in [(0, false), (1, false), (0, true)] {
            let mut e = base.to_vec();
            if changed {
                e[missing].1 = b"other";
            } else {
                e.remove(missing);
            }
            assert!(unpack(&zip_of(&e), &t).is_err());
        }
        assert!(unpack(b"not a zip", &t).is_err());
    }
}
