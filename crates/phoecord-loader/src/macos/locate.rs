//! The structural locators on macOS Phoenix's Mach-O file (P.89), cached per build as on Linux
//! (`locators.json` in the data folder).
//!
//! The build is the bundle's `CFBundleVersion` and the SHA-256 of its executable code as stored
//! in the file (every executable segment, in order), so a patched process still names the build
//! it was made from. Addresses the locators return are relative to `__TEXT`'s link address
//! ([`text_base`]), which is where the image's Mach header sits; at run time that is the header
//! dyld reports.

use crate::version::ClientVersion;

/// The cache in the data folder, the Linux loader's file (one cache per build key).
pub const CACHE_FILE: &str = "locators.json";
use phoecord_sigs::targets::Targets;
use sha2::{Digest, Sha256};
use std::path::Path;

/// The bundle version from the `Info.plist` of the app holding `exe`
/// (`…/Discord.app/Contents/MacOS/Discord`).
pub fn bundle_version(exe: &Path) -> Option<String> {
    let plist = exe.parent()?.parent()?.join("Info.plist");
    let text = std::fs::read_to_string(plist).ok()?;
    plist_string(&text, "CFBundleVersion")
        .or_else(|| plist_string(&text, "CFBundleShortVersionString"))
}

fn plist_string(text: &str, key: &str) -> Option<String> {
    let after = text.split(&format!("<key>{key}</key>")).nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    if after[..start].contains("<key>") {
        return None;
    }
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].trim().to_string())
}

/// `__TEXT`'s link address, where the Mach header sits: the base `LC_FUNCTION_STARTS` counts
/// from, or else the first code section's page-less start.
pub fn text_base(image: &phoecord_sigs::image::Image<'_>) -> Option<usize> {
    image
        .function_starts
        .as_ref()
        .map(|starts| starts.text)
        .or_else(|| code_start(image))
}

/// The first byte of code: the lowest instruction section (`__text`).
fn code_start(image: &phoecord_sigs::image::Image<'_>) -> Option<usize> {
    image
        .segments
        .iter()
        .filter(|s| s.executable)
        .map(|s| s.addr)
        .min()
}

fn parse<'a>(path: &Path, data: &'a [u8]) -> Result<phoecord_sigs::file::MachOFile<'a>, String> {
    let name = path.display().to_string();
    match phoecord_sigs::file::BinaryFile::parse(&name, data).map_err(|e| e.to_string())? {
        phoecord_sigs::file::BinaryFile::MachO(m) => Ok(m),
        _ => Err(format!("{name} is not a Mach-O file")),
    }
}

/// The build of the Mach-O at `path` and its code's hash, from the bytes already read.
pub fn version_of(path: &Path, data: &[u8]) -> Result<ClientVersion, String> {
    let file = parse(path, data)?;
    let base = text_base(&file.image).ok_or("no executable segment")?;
    let start = code_start(&file.image).ok_or("no executable segment")?;
    let mut hasher = Sha256::new();
    let mut end = start;
    for s in file.image.segments.iter().filter(|s| s.executable) {
        hasher.update(&s.bytes);
        end = end.max(s.addr + s.bytes.len());
    }
    Ok(ClientVersion {
        file_version: bundle_version(path),
        text_hash: hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        text_rva: u32::try_from(start - base).map_err(|_| "the code is past 4 GB")?,
        text_len: u32::try_from(end - start).map_err(|_| "the code is larger than 4 GB")?,
    })
}

/// Every structural target of the arm64 Mach-O in `data`.
pub fn locate(path: &Path, data: &[u8]) -> Result<Targets, String> {
    let file = parse(path, data)?;
    let ix = phoecord_sigs::index::Index::new(&file.image, phoecord_sigs::index::Isa::Aarch64);
    Ok(Targets::locate(&ix))
}

/// The build of `path` and its targets: from `cache` when this build was located by this locator
/// code before, else located now and remembered. `true` when they came from the cache.
pub fn cached_or_located(
    cache: Option<&Path>,
    path: &Path,
) -> Result<(ClientVersion, Targets, bool), String> {
    cached_or_located_with(cache, path, || {})
}

/// [`cached_or_located`], calling `slow` just before the locators run (the build is not in the
/// cache), so a caller can tell the user that a wait of seconds starts.
pub fn cached_or_located_with(
    cache: Option<&Path>,
    path: &Path,
    slow: impl FnOnce(),
) -> Result<(ClientVersion, Targets, bool), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v = version_of(path, &data)?;
    let mut error = None;
    let found = crate::structural::cached_or(cache, &crate::structural::build_key(&v), || {
        slow();
        locate(path, &data).map_err(|e| error = Some(e)).ok()
    });
    match found {
        Some((targets, cached)) => Ok((v, targets, cached)),
        None => Err(error.unwrap_or_else(|| "the locators did not run".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundle_version_comes_from_info_plist() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("Discord.app/Contents/MacOS/Discord");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(
            t.path().join("Discord.app/Contents/Info.plist"),
            "<dict><key>CFBundleShortVersionString</key><string>2.0</string>\
             <key>CFBundleVersion</key><string>2.0.101321</string></dict>",
        )
        .unwrap();
        assert_eq!(bundle_version(&exe).as_deref(), Some("2.0.101321"));
        assert_eq!(bundle_version(Path::new("/nowhere/x")), None);
    }
}
