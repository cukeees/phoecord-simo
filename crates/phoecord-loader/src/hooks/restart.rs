//! Phoenix's own restart (Ctrl+R, "Restart" after an update or a setting) keeps PhoeCord.
//!
//! Phoenix 0.1.0.2498 restarts by starting its own exe as `--phoenix-relaunch <pid> <args>`, which
//! waits for the old process and starts Phoenix again (seen live, 2026-12-08); the detour below
//! replaces that spawn. GPUI's own restart is caught too: it starts `powershell.exe` with a small script
//! and the variables `ZED_RESTART_PID`, `ZED_RESTART_EXECUTABLE` and `ZED_RESTART_ARGUMENTS`
//! (`GPUI_RESTART_…` from Canary 2.0.101722 on), then quits; the script waits for that process to be gone and `Start-Process`es the exe again (the
//! script's text is in the exe, next to "failed to restart: PowerShell is unavailable"). The new
//! process is started by PowerShell, not by `phoecord launch`, so it came back without the loader:
//! without the access gate's bypass (2.4.26), the UI layer and, on the proxy transport, the proxy
//! variables (tester, 2026-12-08, on 0.1.0.2498).
//!
//! The detour on kernelbase's `CreateProcessInternalW` (where `CreateProcessW`, Rust's
//! `std::process::Command` and `ShellExecuteExW` all end up) recognises that one spawn by its variables and starts
//! `phoecord launch --channel phoenix --after-exit <this process>` in its place, without a window,
//! exactly as the settings page's "Restart Discord" does (`ui::system`, 2.3.24): the new launch
//! waits for this process (and its launch's proxy) to be gone, picks the transport from
//! `config.toml` and injects the loader before Phoenix runs. Every other spawn passes through
//! untouched, except in portable mode, where a program of the PC (the browser) gets the PC's own
//! folders ([`super::portable_env`]). Phoenix's own restart arguments are not repeated (as with
//! "Restart Discord").
//!
//! Only a client a `phoecord launch` started is changed: without [`crate::choice::ENV_LAUNCHER`]
//! the restart goes through PowerShell as before. **Not run on Phoenix** (2.5.1).

use crate::choice::{ENV_CACHE, ENV_LAUNCHER, ENV_MODE, ENV_SIGNATURES_HASH};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The variables GPUI's restart script reads. Each is also read under its newer name, see
/// [`restart_var`].
pub const RESTART_PID: &str = "ZED_RESTART_PID";
pub const RESTART_EXECUTABLE: &str = "ZED_RESTART_EXECUTABLE";
pub const RESTART_ARGUMENTS: &str = "ZED_RESTART_ARGUMENTS";

/// What the names above start with, and what GPUI calls them from Canary 2.0.101722 on.
const OLD_PREFIX: &str = "ZED_";
const NEW_PREFIX: &str = "GPUI_";

/// Whether the variable `name` is the restart variable `var`, under either prefix.
pub(crate) fn restart_var(name: &str, var: &str) -> bool {
    let rest = var.strip_prefix(OLD_PREFIX).unwrap_or(var);
    [OLD_PREFIX, NEW_PREFIX].iter().any(|prefix| {
        name.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
            && name[prefix.len()..].eq_ignore_ascii_case(rest)
    })
}

/// The variables a relaunch does not pass on: the restart script's own, the ones the first launch
/// set for the loader (the new launch sets its own), and on the proxy transport the proxy ones
/// (the same list as `ui::system::relaunch`).
fn dropped(name: &str, proxy: bool) -> bool {
    let restart = [RESTART_PID, RESTART_EXECUTABLE, RESTART_ARGUMENTS];
    let always = [ENV_MODE, ENV_CACHE, ENV_SIGNATURES_HASH, ENV_LAUNCHER];
    let proxy_vars = ["HTTPS_PROXY", "NO_PROXY"];
    restart.iter().any(|v| restart_var(name, v))
        || always.iter().any(|v| v.eq_ignore_ascii_case(name))
        || (proxy && proxy_vars.iter().any(|v| v.eq_ignore_ascii_case(name)))
}

/// The variables of a `CREATE_UNICODE_ENVIRONMENT` block, in order. A name may start with `=`
/// (Windows' per-drive folders, `=C:=C:\…`): the separator is the first `=` after the first
/// character. Reading stops at the empty entry that ends the block.
pub fn parse_block(units: &[u16]) -> Vec<(OsString, OsString)> {
    use std::os::windows::ffi::OsStringExt;
    let mut vars = Vec::new();
    for entry in units.split(|&u| u == 0) {
        if entry.is_empty() {
            break;
        }
        let eq = entry
            .iter()
            .skip(1)
            .position(|&u| u == u16::from(b'='))
            .map(|i| i + 1);
        let (name, value) = match eq {
            Some(i) => (&entry[..i], &entry[i + 1..]),
            None => (entry, &[][..]),
        };
        vars.push((OsString::from_wide(name), OsString::from_wide(value)));
    }
    vars
}

/// The block for `vars`, in their order, each `NAME=value` NUL-terminated, ended by one more NUL.
pub fn encode_block(vars: &[(OsString, OsString)]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut block = Vec::new();
    for (n, v) in vars {
        block.extend(n.encode_wide());
        block.push(u16::from(b'='));
        block.extend(v.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// The restart variable `name` of `vars`, under either prefix.
fn get<'a>(vars: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsString> {
    vars.iter()
        .find(|(n, _)| n.to_str().is_some_and(|n| restart_var(n, name)))
        .map(|(_, v)| v)
}

/// What to start instead of the restart script.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub exe: PathBuf,
    pub command_line: String,
    /// Its folder, as the start menu shortcut and "Restart Discord" start it.
    pub folder: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
    /// Phoenix's own restart arguments, dropped (for the log line).
    pub dropped_arguments: Option<String>,
}

/// The relaunch for a spawn with `vars`, or `None` when the spawn is not this process's GPUI
/// restart (no `ZED_RESTART_EXECUTABLE` under either prefix, or a `ZED_RESTART_PID` that is another process).
pub fn plan(vars: &[(OsString, OsString)], launcher: &Path, pid: u32, proxy: bool) -> Option<Plan> {
    get(vars, RESTART_EXECUTABLE)?;
    if let Some(p) = get(vars, RESTART_PID)
        && p.to_str().and_then(|p| p.trim().parse::<u32>().ok()) != Some(pid)
    {
        return None;
    }
    let dropped_arguments = get(vars, RESTART_ARGUMENTS)
        .map(|a| a.to_string_lossy().into_owned())
        .filter(|a| !a.trim().is_empty());
    Some(relaunch(vars, launcher, pid, proxy, dropped_arguments))
}

/// The flag of Phoenix's own relauncher: on 0.1.0.2498 Ctrl+R starts its exe again as
/// `Discord.exe --phoenix-relaunch <this process> <its own arguments>`, which waits for this
/// process to end and starts Phoenix with those arguments (seen live, 2026-12-08); no PowerShell.
pub const RELAUNCH_FLAG: &str = "--phoenix-relaunch";

/// How a spawn that was not taken for the restart is named in the log: a shell or the client
/// itself, by its file's name, and whether it carried [`RELAUNCH_FLAG`]; `None` for any other
/// program. The rest of the line is not logged: it can hold a link or a message.
pub fn shell_started(app: &str, line: &str) -> Option<String> {
    let line_program = match line.trim_start().strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => line.split_whitespace().next(),
    };
    let program = if app.is_empty() {
        line_program.unwrap_or_default()
    } else {
        app
    };
    let name = program.rsplit(['\\', '/']).next()?.to_ascii_lowercase();
    let shell = ["powershell", "pwsh", "cmd", "discord"]
        .iter()
        .any(|s| name.strip_suffix(".exe").unwrap_or(&name) == *s);
    let flag = if line.contains(RELAUNCH_FLAG) {
        "with"
    } else {
        "without"
    };
    shell.then(|| format!("{name}, {flag} {RELAUNCH_FLAG}"))
}

/// The relaunch for a spawn whose command line is Phoenix's relauncher of this process (`pid`),
/// or `None` for any other command line. The arguments after the pid are Phoenix's own, dropped.
pub fn plan_relauncher(
    line: &str,
    vars: &[(OsString, OsString)],
    launcher: &Path,
    pid: u32,
    proxy: bool,
) -> Option<Plan> {
    let mut words = line.split_whitespace();
    words.find(|w| *w == RELAUNCH_FLAG)?;
    if words.next()?.parse::<u32>().ok()? != pid {
        return None;
    }
    let rest: Vec<&str> = words.collect();
    let dropped = (!rest.is_empty()).then(|| rest.join(" "));
    Some(relaunch(vars, launcher, pid, proxy, dropped))
}

/// `phoecord launch --channel phoenix --after-exit <pid>` with `vars` less the dropped ones.
fn relaunch(
    vars: &[(OsString, OsString)],
    launcher: &Path,
    pid: u32,
    proxy: bool,
    dropped_arguments: Option<String>,
) -> Plan {
    let env = vars
        .iter()
        .filter(|(n, _)| !n.to_str().is_some_and(|n| dropped(n, proxy)))
        .cloned()
        .collect();
    Plan {
        exe: launcher.to_path_buf(),
        // The arguments are fixed tokens; only the path needs quotes (no `"` in a Windows path).
        command_line: format!(
            "\"{}\" launch --channel phoenix --after-exit {pid}",
            launcher.display()
        ),
        folder: launcher.parent().map(Path::to_path_buf),
        env,
        dropped_arguments,
    }
}

#[cfg(all(windows, target_arch = "x86_64", feature = "dll"))]
pub use imp::*;

#[cfg(all(windows, target_arch = "x86_64", feature = "dll"))]
mod imp {
    use super::{Plan, encode_block, parse_block, plan, plan_relauncher, shell_started};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::portable_env::Outside;
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::Foundation::{FALSE, HANDLE};
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::Environment::{
        FreeEnvironmentStringsW, GetEnvironmentStringsW,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_CONSOLE, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, DETACHED_PROCESS,
        PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
    };
    use windows_sys::core::BOOL;

    /// kernelbase's `CreateProcessInternalW`: `CreateProcessW` with the user token first and the
    /// new token last. Every way of starting a process ends here (`CreateProcessW`,
    /// `CreateProcessAsUserW`, `ShellExecuteExW`); a detour on `CreateProcessW` alone missed
    /// Phoenix's restart live on 0.1.0.2498 (2026-12-08).
    type CreateProcessInternalW = unsafe extern "system" fn(
        HANDLE,
        *const u16,
        *mut u16,
        *const SECURITY_ATTRIBUTES,
        *const SECURITY_ATTRIBUTES,
        BOOL,
        PROCESS_CREATION_FLAGS,
        *const c_void,
        *const u16,
        *const STARTUPINFOW,
        *mut PROCESS_INFORMATION,
        *mut HANDLE,
    ) -> BOOL;

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    /// What the detour does, set once at [`prepare`].
    struct Setup {
        /// Who relaunches this client; `None` leaves its restarts alone.
        launcher: Option<PathBuf>,
        proxy: bool,
        /// Portable mode: what a program of the PC gets.
        outside: Option<Outside>,
        log: Option<PathBuf>,
    }
    static SETUP: OnceLock<Setup> = OnceLock::new();

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain([0]).collect()
    }

    /// The variables the spawn gets: its own block when it passes one, else this process's.
    ///
    /// # Safety
    /// `env` is null or a block of the kind `flags` says (`CREATE_UNICODE_ENVIRONMENT`: UTF-16).
    unsafe fn spawn_vars(
        env: *const c_void,
        flags: PROCESS_CREATION_FLAGS,
    ) -> Option<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
        if env.is_null() {
            // Not `std::env::vars_os()`: Rust's `Command::spawn` may hold its environment lock
            // around this very call, and a reader queued behind a waiting writer would never get
            // it (a deadlock seen in CI). Windows' own copy takes no Rust lock.
            // SAFETY: returns this process's block (freed below) or null.
            let own = unsafe { GetEnvironmentStringsW() };
            if own.is_null() {
                return None;
            }
            // SAFETY: Windows' block is UTF-16, NUL-terminated as `read_block` expects.
            let vars = unsafe { parse_block(read_block(own)) };
            // SAFETY: `own` came from `GetEnvironmentStringsW` and is not used after this.
            unsafe { FreeEnvironmentStringsW(own) };
            return Some(vars);
        }
        if flags & CREATE_UNICODE_ENVIRONMENT == 0 {
            // An ANSI block: not what Rust's `Command` passes, so not GPUI's restart.
            return None;
        }
        // SAFETY: the caller's UTF-16 block, as the flag says.
        Some(parse_block(unsafe { read_block(env.cast::<u16>()) }))
    }

    /// The units of the block at `p`, up to and including the empty entry that ends it.
    ///
    /// # Safety
    /// `p` is a UTF-16 environment block ended by two NULs in a row, alive while the slice is used.
    unsafe fn read_block<'a>(p: *const u16) -> &'a [u16] {
        // A few MB is far past any real environment.
        let mut n = 0usize;
        // SAFETY: reading stops at the block's end, as the caller promises one.
        unsafe {
            while n < (4 << 20) && !(*p.add(n) == 0 && (n == 0 || *p.add(n - 1) == 0)) {
                n += 1;
            }
            std::slice::from_raw_parts(p, n + 1)
        }
    }

    /// The variables of the ANSI block at `p`; `None` when Windows cannot convert it.
    ///
    /// # Safety
    /// `p` is an environment block in the system's code page, ended by two NULs in a row.
    unsafe fn ansi_vars(p: *const u8) -> Option<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
        let mut n = 0usize;
        // SAFETY: reading stops at the block's end, as the caller promises one.
        let bytes = unsafe {
            while n < (4 << 20) && !(*p.add(n) == 0 && (n == 0 || *p.add(n - 1) == 0)) {
                n += 1;
            }
            std::slice::from_raw_parts(p, n + 1)
        };
        let len = i32::try_from(bytes.len()).ok()?;
        // A character of a code page is never more UTF-16 units than bytes.
        let mut units = vec![0u16; bytes.len()];
        // SAFETY: both buffers live through the call and their lengths are passed.
        let n =
            unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, units.as_mut_ptr(), len) };
        (n > 0).then(|| parse_block(&units[..n as usize]))
    }

    /// Portable mode: the program and the UTF-16 block a spawn gets instead of its own
    /// environment, when it is a program of the PC ([`Outside::environment`]).
    ///
    /// # Safety
    /// As [`spawn_vars`], also for an ANSI block; `app` and `cmd` are null or NUL-terminated.
    unsafe fn pc_environment(
        app: *const u16,
        cmd: *const u16,
        env: *const c_void,
        flags: PROCESS_CREATION_FLAGS,
    ) -> Option<(PathBuf, Vec<u16>)> {
        let outside = SETUP.get()?.outside.as_ref()?;
        // SAFETY: forwarded.
        let (app, line, vars) = unsafe {
            let vars = if env.is_null() || flags & CREATE_UNICODE_ENVIRONMENT != 0 {
                spawn_vars(env, flags)
            } else {
                ansi_vars(env.cast())
            }?;
            (line_of(app), line_of(cmd), vars)
        };
        let (program, vars) = outside.environment(&app, &line, &vars)?;
        Some((program, encode_block(&vars)))
    }

    /// Programs logged as started with the PC's folders: the first few say enough.
    static OUTSIDE_LOGGED: AtomicUsize = AtomicUsize::new(0);

    /// The relaunch for this spawn, if it is the restart.
    ///
    /// # Safety
    /// As [`spawn_vars`].
    unsafe fn decide(env: *const c_void, flags: PROCESS_CREATION_FLAGS, cmd: &str) -> Option<Plan> {
        let setup = SETUP.get()?;
        let launcher = setup.launcher.as_deref()?;
        // SAFETY: forwarded.
        let vars = unsafe { spawn_vars(env, flags) }?;
        let pid = std::process::id();
        plan_relauncher(cmd, &vars, launcher, pid, setup.proxy)
            .or_else(|| plan(&vars, launcher, pid, setup.proxy))
    }

    fn log(line: &str) {
        if let Some(s) = SETUP.get() {
            crate::log::Logger::new(s.log.clone()).log(line);
        }
    }

    /// The whole command line.
    ///
    /// # Safety
    /// `p` is null or a NUL-terminated wide string.
    unsafe fn line_of(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut n = 0usize;
        // SAFETY: reading stops at the terminator; 32767 is Windows' limit for a command line.
        unsafe {
            while n < 32_768 && *p.add(n) != 0 {
                n += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
        }
    }

    /// Spawns of a shell logged, so a restart that is not caught says what it was.
    static SHELLS_LOGGED: AtomicUsize = AtomicUsize::new(0);

    #[allow(clippy::too_many_arguments)]
    unsafe extern "system" fn on_create_process(
        token: HANDLE,
        app: *const u16,
        cmd: *mut u16,
        pa: *const SECURITY_ATTRIBUTES,
        ta: *const SECURITY_ATTRIBUTES,
        inherit: BOOL,
        flags: PROCESS_CREATION_FLAGS,
        env: *const c_void,
        cwd: *const u16,
        si: *const STARTUPINFOW,
        pi: *mut PROCESS_INFORMATION,
        new_token: *mut HANDLE,
    ) -> BOOL {
        let original = ORIGINAL.load(Ordering::Acquire);
        if original == 0 {
            return FALSE;
        }
        // SAFETY: the trampoline of kernelbase's `CreateProcessInternalW`, same signature.
        let original: CreateProcessInternalW = unsafe { std::mem::transmute(original) };
        // A panic must never unwind into the client: then the spawn passes through.
        // SAFETY: `env` and `flags` are the caller's own arguments.
        // SAFETY: the caller's command line, NUL-terminated or null.
        let found = std::panic::catch_unwind(|| unsafe { decide(env, flags, &line_of(cmd)) })
            .ok()
            .flatten();
        let Some(p) = found else {
            // A shell not taken for the restart is logged (the first few), so a restart that
            // still comes back without PhoeCord says how it was started.
            let _ = std::panic::catch_unwind(|| {
                // SAFETY: the caller's own strings, NUL-terminated or null.
                let (a, c) = unsafe { (line_of(app), line_of(cmd)) };
                if let Some(what) = shell_started(&a, &c)
                    && SHELLS_LOGGED.fetch_add(1, Ordering::Relaxed) < 8
                {
                    log(&format!(
                        "restart: a shell or the client itself was started and passed through: {what}, environment {}",
                        if env.is_null() {
                            "inherited"
                        } else {
                            "its own"
                        }
                    ));
                }
            });
            // A panic here also leaves the spawn as it came.
            let outside = std::panic::catch_unwind(|| {
                // SAFETY: the caller's own strings and block, as its flags describe them.
                let (program, block) = unsafe { pc_environment(app, cmd, env, flags) }?;
                // Before the spawn, so writing the log cannot change its last error. Only the
                // program's name: the line holds the link.
                if OUTSIDE_LOGGED.fetch_add(1, Ordering::Relaxed) < 8 {
                    log(&format!(
                        "portable: {} starts with the PC's own folders",
                        program.file_name().unwrap_or_default().to_string_lossy()
                    ));
                }
                Some(block)
            })
            .ok()
            .flatten();
            // `outside` lives until the call returns; its block is UTF-16, as the flag then says.
            let (env, flags) = match &outside {
                Some(block) => (block.as_ptr().cast(), flags | CREATE_UNICODE_ENVIRONMENT),
                None => (env, flags),
            };
            // SAFETY: the caller's own arguments, unchanged but for a valid environment block.
            return unsafe {
                original(
                    token, app, cmd, pa, ta, inherit, flags, env, cwd, si, pi, new_token,
                )
            };
        };
        let exe = wide(p.exe.as_os_str());
        let mut line = wide(OsStr::new(&p.command_line));
        let block = encode_block(&p.env);
        let folder = p.folder.as_ref().map(|f| wide(f.as_os_str()));
        // Without a window, as "Restart Discord": a console flag would contradict it.
        let ours = (flags & !(CREATE_NEW_CONSOLE | DETACHED_PROCESS))
            | CREATE_NO_WINDOW
            | CREATE_UNICODE_ENVIRONMENT;
        // SAFETY: every buffer is NUL-terminated and lives until the call returns; `line` is
        // writable as `CreateProcessW` wants; `block` is a UTF-16 block matching the flag; the
        // caller's security attributes, handle inheritance, startup info and out-struct are
        // passed on as they came.
        let ok = unsafe {
            original(
                token,
                exe.as_ptr(),
                line.as_mut_ptr(),
                pa,
                ta,
                inherit,
                ours,
                block.as_ptr().cast(),
                folder.as_ref().map_or(std::ptr::null(), |f| f.as_ptr()),
                si,
                pi,
                new_token,
            )
        };
        let dropped = p
            .dropped_arguments
            .map(|a| format!(" (Phoenix's arguments {a:?} not repeated)"))
            .unwrap_or_default();
        if ok != 0 {
            log(&format!(
                "restart: Phoenix restarts through {}{dropped}",
                p.command_line
            ));
            ok
        } else {
            let e = std::io::Error::last_os_error();
            log(&format!(
                "restart: could not start {} ({e}); Phoenix restarts without PhoeCord",
                p.command_line
            ));
            // SAFETY: the caller's own arguments, unchanged: its restart still happens.
            unsafe {
                original(
                    token, app, cmd, pa, ta, inherit, flags, env, cwd, si, pi, new_token,
                )
            }
        }
    }

    /// kernelbase's `CreateProcessInternalW`, where every way of starting a process ends up.
    fn target() -> Result<usize, String> {
        let name = wide(OsStr::new("kernelbase.dll"));
        // SAFETY: kernelbase is mapped in every Win32 process for its whole life; the names are
        // NUL-terminated.
        unsafe {
            let m = GetModuleHandleW(name.as_ptr());
            if m.is_null() {
                return Err("kernelbase.dll is not loaded".into());
            }
            GetProcAddress(m, c"CreateProcessInternalW".as_ptr().cast())
                .map(|f| f as usize)
                .ok_or_else(|| "kernelbase.dll has no CreateProcessInternalW".into())
        }
    }

    /// Prepares the detour (active after `set.install_all()`): restarts of this process go through
    /// `launcher`, and in portable mode programs of the PC get what `outside` says. `proxy` drops
    /// the proxy variables from the relaunch; `log` is `loader.log`.
    pub fn prepare(
        set: &mut HookSet,
        launcher: Option<PathBuf>,
        proxy: bool,
        outside: Option<Outside>,
        log: Option<PathBuf>,
    ) -> Result<(), String> {
        let target = target()?;
        SETUP
            .set(Setup {
                launcher,
                proxy,
                outside,
                log,
            })
            .map_err(|_| "already prepared".to_string())?;
        // SAFETY: `target` is the exported entry of `CreateProcessW`, a normal function with a
        // relocatable prologue; the detour has its exact signature and ABI.
        let hook = unsafe { set.add(target as *const (), on_create_process as *const ()) }
            .map_err(|e: HookError| e.to_string())?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(n, v)| ((*n).into(), (*v).into()))
            .collect()
    }

    #[test]
    fn phoenixs_relauncher_of_this_process_is_replaced() {
        let l = Path::new("C:\\P\\phoecord.exe");
        let vars = vars(&[("PATH", "x"), (ENV_MODE, "proxy"), ("HTTPS_PROXY", "h")]);
        let line = r#""C:\Users\U\AppData\Local\DiscordPhoenix\app\Discord.exe" --phoenix-relaunch 16964 --proxy-server=http://127.0.0.1:18463"#;
        let p = plan_relauncher(line, &vars, l, 16964, true).unwrap();
        assert_eq!(
            p.command_line,
            "\"C:\\P\\phoecord.exe\" launch --channel phoenix --after-exit 16964"
        );
        assert_eq!(
            p.dropped_arguments.as_deref(),
            Some("--proxy-server=http://127.0.0.1:18463")
        );
        assert_eq!(p.env, self::vars(&[("PATH", "x")]));
        // Another process's relauncher, and any other start of the client, pass through.
        assert_eq!(plan_relauncher(line, &vars, l, 1, true), None);
        let plain = r#""C:\x\Discord.exe" --proxy-server=http://127.0.0.1:18463"#;
        assert_eq!(plan_relauncher(plain, &vars, l, 16964, true), None);
        assert_eq!(
            plan_relauncher("x --phoenix-relaunch", &vars, l, 16964, true),
            None
        );
    }

    #[test]
    fn a_shell_in_the_log_is_its_name_and_never_its_line() {
        let link = "https://example.org/get/discord.exe?key=1";
        let browser = format!("\"C:\\B\\browser.exe\" {link}");
        assert_eq!(shell_started("", &browser), None, "a link is no shell");
        let shell = format!("\"C:\\W\\System32\\cmd.exe\" /c start {link}");
        let said = shell_started("", &shell).unwrap();
        assert_eq!(said, "cmd.exe, without --phoenix-relaunch");
        assert_eq!(
            shell_started("C:\\D\\Discord.exe", "x --phoenix-relaunch 5").as_deref(),
            Some("discord.exe, with --phoenix-relaunch")
        );
        assert_eq!(
            shell_started("", "powershell -Command x").as_deref(),
            Some("powershell, without --phoenix-relaunch")
        );
        assert_eq!(shell_started("", ""), None);
    }

    #[test]
    fn a_block_reads_back_in_order_with_drive_folders() {
        let v = vars(&[("=C:", "C:\\x"), ("PATH", "a;b"), ("EMPTY", "")]);
        let block = encode_block(&v);
        assert_eq!(&block[block.len() - 2..], &[0, 0]);
        assert_eq!(parse_block(&block), v);
        assert!(parse_block(&[0, 0]).is_empty());
        assert_eq!(encode_block(&[]), vec![0, 0]);
    }

    /// Canary 2.0.101722 names the variables `GPUI_RESTART_…`: the restart is still recognised,
    /// and none of them reaches the new launch.
    #[test]
    fn a_restart_under_the_newer_names_is_replaced_too() {
        let l = Path::new("C:\\phoecord.exe");
        let renamed = |pid| {
            vars(&[
                ("PATH", "x"),
                ("GPUI_RESTART_EXECUTABLE", "C:\\Discord.exe"),
                ("GPUI_RESTART_PID", pid),
                ("GPUI_RESTART_ARGUMENTS", "--foo"),
            ])
        };
        let p = plan(&renamed("42"), l, 42, false).unwrap();
        assert_eq!(p.env, vars(&[("PATH", "x")]));
        assert_eq!(p.dropped_arguments.as_deref(), Some("--foo"));
        assert_eq!(plan(&renamed("7"), l, 42, false), None);
        let near = vars(&[("XGPUI_RESTART_EXECUTABLE", "D.exe")]);
        assert_eq!(plan(&near, l, 42, false), None);
    }

    #[test]
    fn only_this_processes_gpui_restart_is_replaced() {
        let l = Path::new("C:\\Users\\U\\AppData\\Local\\PhoeCord\\phoecord.exe");
        assert_eq!(plan(&vars(&[("PATH", "x")]), l, 42, false), None);
        let other = vars(&[(RESTART_EXECUTABLE, "D.exe"), (RESTART_PID, "7")]);
        assert_eq!(
            plan(&other, l, 42, false),
            None,
            "another process's restart"
        );

        let mine = vars(&[
            ("=C:", "C:\\x"),
            ("PATH", "x"),
            ("zed_restart_executable", "C:\\Discord.exe"),
            (RESTART_PID, "42"),
            (RESTART_ARGUMENTS, "--foo"),
            (ENV_MODE, "proxy"),
            (ENV_LAUNCHER, "C:\\phoecord.exe"),
            ("HTTPS_PROXY", "http://127.0.0.1:18463"),
            ("https_proxy", "http://127.0.0.1:18463"),
            ("NO_PROXY", "localhost"),
        ]);
        let p = plan(&mine, l, 42, true).unwrap();
        assert_eq!(p.exe, l);
        assert_eq!(
            p.command_line,
            "\"C:\\Users\\U\\AppData\\Local\\PhoeCord\\phoecord.exe\" launch --channel phoenix --after-exit 42"
        );
        assert_eq!(
            p.folder.as_deref(),
            Some(Path::new("C:\\Users\\U\\AppData\\Local\\PhoeCord"))
        );
        assert_eq!(p.env, vars(&[("=C:", "C:\\x"), ("PATH", "x")]));
        assert_eq!(p.dropped_arguments.as_deref(), Some("--foo"));

        // In-process: no proxy variables were set by the launch, any the user has stay.
        let p = plan(&mine, l, 42, false).unwrap();
        assert!(p.env.iter().any(|(n, _)| n == "HTTPS_PROXY"));
    }
}
