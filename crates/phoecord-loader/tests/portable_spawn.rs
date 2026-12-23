//! Portable mode's environment for the programs a client starts (`hooks::portable_env`), live on
//! a process of its own: [`portable_client`] runs this binary again as "the client", with the
//! portable variables `phoecord launch` sets, and starts `cmd /c set` the ways a client starts
//! programs, before and after the detour is in.
#![cfg(all(windows, target_arch = "x86_64"))]

use phoecord_core::portable::Portable;
use phoecord_loader::hook::HookSet;
use phoecord_loader::hooks::{portable_env, restart};
use std::collections::BTreeMap;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

type Vars = BTreeMap<String, String>;

fn parse(out: &str) -> Vars {
    out.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(n, v)| (n.to_uppercase(), v.trim_end().to_string()))
        .collect()
}

fn system_cmd() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe")
}

/// `cmd /c set` through Rust's `Command`: `with` passes a block of its own, else it inherits.
fn by_command(cmd: &Path, with: Option<(&str, &str)>) -> Vars {
    let mut c = Command::new(cmd);
    c.args(["/d", "/c", "set"]);
    c.envs(with);
    parse(&String::from_utf8_lossy(&c.output().unwrap().stdout))
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// `cmd /c set > out` through `ShellExecuteExW`, as a link starts the browser.
fn by_shell(cmd: &Path, out: &Path) -> Vars {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    let file = wide(cmd.as_os_str());
    let params = wide(format!("/d /c set > \"{}\"", out.display()).as_ref());
    // SAFETY: an all-zero SHELLEXECUTEINFOW is valid (null pointers, no flags).
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    // SAFETY: the strings are NUL-terminated and outlive the call; the process handle it returns
    // is waited for and closed once.
    unsafe {
        assert_ne!(ShellExecuteExW(&mut info), 0);
        assert!(!info.hProcess.is_null());
        WaitForSingleObject(info.hProcess, INFINITE);
        CloseHandle(info.hProcess);
    }
    parse(&String::from_utf8_lossy(&std::fs::read(out).unwrap()))
}

/// `cmd /c set > out` through `CreateProcessA` with an ANSI block of `vars`.
fn by_ansi(cmd: &Path, out: &Path, vars: &Vars) -> Vars {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CreateProcessA, INFINITE, PROCESS_INFORMATION, STARTUPINFOA,
        WaitForSingleObject,
    };
    let mut line =
        format!("\"{}\" /d /c set > \"{}\"\0", cmd.display(), out.display()).into_bytes();
    let mut block: Vec<u8> = vars
        .iter()
        .filter(|(n, v)| n.is_ascii() && v.is_ascii())
        .flat_map(|(n, v)| format!("{n}={v}\0").into_bytes())
        .collect();
    block.push(0);
    // SAFETY: both structs are valid all zero; every buffer is NUL-terminated, writable where the
    // call wants it and outlives it; the two handles are closed once.
    unsafe {
        let mut si: STARTUPINFOA = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOA>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessA(
            std::ptr::null(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NO_WINDOW,
            block.as_ptr().cast(),
            std::ptr::null(),
            &si,
            &mut pi,
        );
        assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
        WaitForSingleObject(pi.hProcess, INFINITE);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }
    parse(&String::from_utf8_lossy(&std::fs::read(out).unwrap()))
}

fn is_portable(vars: &Vars, root: &Path, how: &str) {
    let p = Portable::at(root);
    for (name, dir) in [
        ("LOCALAPPDATA", p.local()),
        ("APPDATA", p.roaming()),
        ("TEMP", p.temp()),
        ("TMP", p.temp()),
        ("PHOECORD_PORTABLE_ROOT", root.to_path_buf()),
    ] {
        assert_eq!(vars[name], dir.display().to_string(), "{how}: {name}");
    }
}

fn is_the_pcs(vars: &Vars, how: &str) {
    for name in ["LOCALAPPDATA", "APPDATA", "TEMP", "TMP"] {
        assert_eq!(vars[name], format!(r"C:\Pc\{name}"), "{how}: {name}");
    }
    let ours: Vec<_> = vars
        .keys()
        .filter(|n| n.starts_with("PHOECORD_") || n.starts_with("LIBDISCORD_"))
        .chain(vars.get_key_value("HTTPS_PROXY").map(|(n, _)| n))
        .collect();
    assert!(ours.is_empty(), "{how}: still has {ours:?}");
    assert!(vars.contains_key("PATH"), "{how}: the rest is there");
}

/// "The client": only as [`programs_of_the_pc_get_its_folders`] starts it.
#[test]
#[ignore = "run by programs_of_the_pc_get_its_folders with a portable environment"]
fn portable_client() {
    let root = PathBuf::from(std::env::var_os("PHOECORD_PORTABLE_ROOT").unwrap());
    let out = PathBuf::from(std::env::var_os("SPAWN_OUT").unwrap()).join("set.txt");
    let (outer, inner) = (system_cmd(), root.join(r"app\cmd.exe"));
    let full = by_command(&outer, None);

    // The bug: every way of starting a program hands the portable folders on.
    is_portable(&full, &root, "inherited, no detour");
    is_portable(&by_shell(&outer, &out), &root, "shell, no detour");

    let mut set = HookSet::new();
    let outside = portable_env::from_env(true).unwrap();
    restart::prepare(&mut set, None, true, Some(outside), None).unwrap();
    set.install_all().unwrap();
    let block = Some(("EXTRA", "1"));
    let results = [
        ("inherited", by_command(&outer, None)),
        ("own block", by_command(&outer, block)),
        ("shell", by_shell(&outer, &out)),
        ("ansi", by_ansi(&outer, &out, &full)),
    ];
    let inside = [
        ("inside, inherited", by_command(&inner, None)),
        ("inside, own block", by_command(&inner, block)),
        ("inside, shell", by_shell(&inner, &out)),
        ("inside, ansi", by_ansi(&inner, &out, &full)),
    ];
    // A program that is not there still fails with its own error.
    let missing = Command::new(r"C:\no\such.exe").spawn().unwrap_err();
    set.uninstall_all().unwrap();

    for (how, vars) in &results {
        is_the_pcs(vars, how);
    }
    assert_eq!(
        results[1].1["EXTRA"], "1",
        "the caller's own variable stays"
    );
    for (how, vars) in &inside {
        is_portable(vars, &root, how);
    }
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn programs_of_the_pc_get_its_folders() {
    let dir = tempfile::tempdir().unwrap();
    let (root, out) = (dir.path().join("Phoe Cord"), dir.path().join("out"));
    let p = Portable::at(&root);
    p.create_dirs().unwrap();
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    // A program inside the portable folder.
    std::fs::copy(system_cmd(), root.join(r"app\cmd.exe")).unwrap();

    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "portable_client", "--ignored", "--nocapture"])
        .envs(p.child_env(&p.config_file(), &p.phoecord_data()))
        .envs(p.pc_env(|name| (!name.contains('_')).then(|| format!(r"C:\Pc\{name}"))))
        .env("LIBDISCORD_DATA_DIR", p.phoenix_data())
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("SPAWN_OUT", &out)
        // CREATE_NO_WINDOW: nothing of this shows on the desktop.
        .creation_flags(0x0800_0000);
    let done = c.output().unwrap();
    assert!(
        done.status.success(),
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(
        String::from_utf8_lossy(&done.stdout).contains("1 passed"),
        "the client part ran"
    );
}
