//! The structural locators on a Linux Phoenix's ELF file, cached per build (task 3.4.3, on top of
//! 3.4.2's ELF support in `phoecord-sigs`).
//!
//! Both `phoecord launch` (before the client starts, so the constructor's early hooks find the
//! result, as `warm_structural` does on Windows) and the loader's worker (when the launch did not)
//! run the same code here: the ELF file read whole, `phoecord_sigs::file::ElfFile` (segments at
//! their link addresses with the relative relocations applied), the System V index and
//! `Targets::locate`. An ELF is a PIE linked at 0, so the results are link addresses: the running
//! address is the load bias plus that ([`crate::linux::elf::load_bias`]).
//!
//! The build is told by its install folder (`phoenix-2.0.101321`) and the SHA-256 of its code
//! segment as stored in the file ([`version_of_file`]), so the launcher and the loader key the
//! cache ([`crate::structural::Cache`], `locators.json` in PhoeCord's data folder) the same way.

use super::elf;
use crate::version::ClientVersion;
use phoecord_sigs::targets::Targets;
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The cache's file name in PhoeCord's data folder (the Windows loader's is in
/// `%LOCALAPPDATA%\PhoeCord`).
pub const CACHE_FILE: &str = "locators.json";

/// `locators.json` in `data_dir`.
pub fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CACHE_FILE)
}

/// The ELF a client start runs: `exe` itself when it is one, else (Discord's `Discord` launcher
/// script) `bin/discord-phoenix` in `root`.
pub fn elf_exe(exe: &Path, root: &Path) -> Option<PathBuf> {
    let is_elf = |p: &Path| {
        let mut magic = [0u8; 4];
        std::fs::File::open(p)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok_and(|()| &magic == b"\x7fELF")
    };
    if is_elf(exe) {
        return Some(exe.to_path_buf());
    }
    let inside = root.join("bin").join("discord-phoenix");
    is_elf(&inside).then_some(inside)
}

/// The file's ELF and program headers.
fn programs_of(f: &mut std::fs::File) -> Result<Vec<elf::Program>, String> {
    let mut head = [0u8; 64];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    let h = elf::header(&head).map_err(|e| e.to_string())?;
    let end = h.programs_end().ok_or("the program headers overflow")?;
    if end > 1 << 20 {
        return Err("the program headers are too large".into());
    }
    let mut b = vec![0u8; end];
    f.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    elf::programs(&h, &b).map_err(|e| e.to_string())
}

/// The build of the ELF at `path`: version from its folder, hash of its code as stored in the file.
pub fn version_of_file(path: &Path) -> Result<ClientVersion, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let programs = programs_of(&mut f)?;
    let code = elf::loads(&programs)
        .filter(|p| p.executable())
        .max_by_key(|p| p.memsz)
        .ok_or("no executable segment")?;
    let rva = u32::try_from(code.vaddr).map_err(|_| "the code is above 4 GB")?;
    let len = u32::try_from(code.memsz).map_err(|_| "the code is larger than 4 GB")?;
    f.seek(SeekFrom::Start(code.offset))
        .map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut left = code.filesz;
    while left > 0 {
        let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        let n = f.read(&mut buf[..want]).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("the file ends inside its code".into());
        }
        hasher.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(ClientVersion {
        file_version: elf::build_from_path(path),
        text_hash: hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        text_rva: rva,
        text_len: len,
    })
}

/// Every target's locator on the ELF at `path` (seconds on a 400 MB client, and its size in memory
/// while it runs).
pub fn locate_file(path: &Path) -> Result<Targets, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = path.display().to_string();
    let elf = phoecord_sigs::file::ElfFile::parse(&name, &data).map_err(|e| e.to_string())?;
    if elf.image.eh_frame_hdr.is_none() {
        return Err(format!("{name} has no .eh_frame_hdr: no function bounds"));
    }
    let ix = phoecord_sigs::index::Index::new(
        &elf.image,
        phoecord_sigs::index::Isa::X86_64 { win64: false },
    );
    Ok(Targets::locate(&ix))
}

/// The targets of the ELF at `path`, from `cache` when this locator code found them on this build
/// before, else located now and kept there. Returns the build, the targets and whether they came
/// from the cache.
pub fn cached_or_located(
    cache: Option<&Path>,
    path: &Path,
) -> Result<(ClientVersion, Targets, bool), String> {
    let v = version_of_file(path)?;
    let mut error = None;
    let found = crate::structural::cached_or(cache, &crate::structural::build_key(&v), || {
        locate_file(path).map_err(|e| error = Some(e)).ok()
    });
    match found {
        Some((targets, cached)) => Ok((v, targets, cached)),
        None => Err(error.unwrap_or_else(|| "the locators did not run".into())),
    }
}

/// What a cached result says about a build by version alone, for the constructor: hashing the
/// code takes too long before the client's first frames (as on Windows, `structural::early_tables`).
pub fn cached_by_version(cache: &Path, version: &str) -> Option<Targets> {
    crate::structural::Cache::load(cache)
        .get_by_version(version, phoecord_sigs::SOURCE)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linux::elf::{PF_R, PF_X, tests};

    #[test]
    fn the_build_is_its_folder_and_the_hash_of_its_code() {
        let dir = std::env::temp_dir()
            .join(format!("pc-elf-{}", std::process::id()))
            .join("phoenix-2.0.101321")
            .join("bin");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("discord-phoenix");
        let mut b = tests::sample(
            elf::ET_DYN,
            &[
                tests::load(PF_R, 0, 0, 0x100),
                tests::load(PF_R | PF_X, 0x100, 0x1100, 4),
            ],
        );
        b.resize(0x100, 0);
        b.extend_from_slice(b"abcd");
        std::fs::write(&path, &b).unwrap();
        let v = version_of_file(&path).unwrap();
        assert_eq!(v.file_version.as_deref(), Some("2.0.101321"));
        assert_eq!((v.text_rva, v.text_len), (0x1100, 4));
        // sha256("abcd")
        assert_eq!(
            v.text_hash,
            "88d4266fd4e6338d13b845fcf289579d209c897823b9217da3e161936f031589"
        );
        assert_eq!(elf_exe(&path, Path::new("/nowhere")), Some(path.clone()));
        let script = dir.parent().unwrap().join("Discord");
        std::fs::write(&script, "#!/bin/sh\nexec bin/discord-phoenix\n").unwrap();
        assert_eq!(elf_exe(&script, dir.parent().unwrap()), Some(path.clone()));
        assert_eq!(elf_exe(&script, Path::new("/nowhere")), None);
        std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn a_file_that_is_not_an_elf_is_refused() {
        let path = std::env::temp_dir().join(format!("pc-notelf-{}", std::process::id()));
        std::fs::write(&path, vec![b'M'; 128]).unwrap();
        assert!(version_of_file(&path).is_err());
        assert!(locate_file(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
