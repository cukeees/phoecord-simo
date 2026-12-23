//! Hashes the locators' and decoders' sources into `PHOECORD_SIGS_SOURCE`, so a saved locator
//! result is only reused by the code that found it, and emits the target groups the locators gate
//! on as cfgs, since `cfg` has no aliases.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    aliases();
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let root = manifest.join("src");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(&root, &mut files);
    files.sort();
    let hash = files.iter().fold(0xCBF2_9CE4_8422_2325_u64, |hash, path| {
        let name = path
            .strip_prefix(&manifest)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = fs::read(path).unwrap_or_default();
        fnv(fnv(hash, name.as_bytes()), &bytes)
    });
    println!("cargo:rustc-env=PHOECORD_SIGS_SOURCE={hash:016x}");
}

fn aliases() {
    println!("cargo::rerun-if-changed=build.rs");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("set by cargo");
    let os = env::var("CARGO_CFG_TARGET_OS").expect("set by cargo");
    let x86_desktop = arch == "x86_64" && matches!(os.as_str(), "windows" | "linux" | "macos");
    let arm64_desktop = arch == "aarch64" && matches!(os.as_str(), "macos" | "linux" | "windows");
    let desktop_locators = arch == "x86_64" || os == "macos" || arm64_desktop;
    for (name, on) in [
        ("x86_desktop", x86_desktop),
        ("arm64_desktop", arm64_desktop),
        ("desktop_locators", desktop_locators),
    ] {
        println!("cargo::rustc-check-cfg=cfg({name})");
        if on {
            println!("cargo::rustc-cfg={name}");
        }
    }
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    })
}
