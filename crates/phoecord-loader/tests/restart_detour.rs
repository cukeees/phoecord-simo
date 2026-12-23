//! The restart detour (`hooks::restart`) live on this test process's own kernelbase. A binary of
//! its own: the detour patches `CreateProcessW` for the whole process, which must not happen
//! under the library's 800 tests running in parallel (one hung Windows CI with it there).
#![cfg(all(windows, target_arch = "x86_64"))]

use phoecord_loader::hook::HookSet;
use phoecord_loader::hooks::restart::{RESTART_EXECUTABLE, RESTART_PID, prepare};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// What a child wrote, stdout and stderr together (the detour passes the caller's handles on).
fn output(c: &mut Command) -> String {
    let out = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A spawn carrying GPUI's restart variables starts the launcher instead; any other spawn is
/// untouched.
#[test]
fn the_restart_spawn_starts_the_launcher_and_others_pass() {
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    // A harmless stand-in for `phoecord.exe`: `where launch --channel …` looks for files and
    // exits, reading no input and changing nothing.
    let launcher = system.join("where.exe");
    let whoami = || Command::new(system.join("whoami.exe"));
    let plain = output(&mut whoami());

    let mut set = HookSet::new();
    prepare(&mut set, Some(launcher), true, None, None).unwrap();
    set.install_all().unwrap();
    let restart = output(
        whoami()
            .env(RESTART_EXECUTABLE, r"C:\Discord.exe")
            .env(RESTART_PID, std::process::id().to_string()),
    );
    let other = output(&mut whoami());
    set.uninstall_all().unwrap();

    assert_eq!(other, plain, "a plain spawn is untouched");
    assert_ne!(
        restart, plain,
        "the restart spawn ran whoami, not the launcher"
    );
    // `where launch --channel phoenix …` finds no such files: it says so, never the user name.
    assert!(
        !plain.trim().is_empty() && !restart.contains(plain.trim()),
        "the restart spawn printed whoami's answer: {restart}"
    );
}
