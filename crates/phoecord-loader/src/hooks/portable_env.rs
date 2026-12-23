//! Portable mode: a program of the PC that the client starts gets the PC's own folders.
//!
//! `phoecord launch` starts a portable client with `LOCALAPPDATA`, `APPDATA`, `TEMP` and `TMP`
//! inside the portable folder (`phoecord_core::portable`), and every program the client starts
//! inherits them. A browser finds its profile, and through it its running window, by them:
//! Chromium builds its profile path from the `LOCALAPPDATA` variable
//! (`chrome/install_static/user_data_dir.cc`), Opera keeps its own under `APPDATA`. So a link
//! clicked in Discord opened a second browser with a fresh profile inside the portable folder
//! (reported on Opera GX, whose `Opera Software` folder was in `<root>\data\roaming`).
//!
//! The detour on `CreateProcessInternalW` ([`super::restart`]) asks [`Outside::environment`] about
//! every spawn that is not Phoenix's restart. A program that [`Outside::keeps`] does not claim
//! starts with the PC's values of the four variables and without `PHOECORD_*`, `LIBDISCORD_*` and,
//! on the proxy transport, the proxy variables the launch set. A variable whose value is not
//! inside the portable folder is the caller's own choice and stays.
//!
//! What keeps the portable environment: every program inside the portable folder or the client's
//! own folder (its relaunch, crash handler, helpers), Phoenix's updater files in the PC's
//! `DiscordPhoenix` folders, the WebView2 runtime (a part of whoever embeds it), and a script host
//! that is to start one of those (a restart through PowerShell or `cmd`).
//!
//! The PC's values come from the launcher (`PHOECORD_PC_*`, `Portable::pc_env`), else from the
//! known folders, which Windows answers from the user's registry whatever the variables say.
//! Nothing redirects known folders inside the client: [`super::portable`] hooks only the exe's
//! Credential Manager imports.

use super::restart::{RESTART_EXECUTABLE, restart_var};
use phoecord_core::portable::{Portable, REDIRECTED, is_within, pc_var};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The hosts that run a command given to them. Their own environment reaches what they start.
const SCRIPT_HOSTS: [&str; 5] = ["cmd", "powershell", "pwsh", "wscript", "cscript"];

/// What a script host may start, by extension.
const PROGRAMS: [&str; 5] = [".exe", ".cmd", ".bat", ".ps1", ".lnk"];

/// The WebView2 runtime's process.
const WEBVIEW: &str = "msedgewebview2.exe";

/// How many of an unquoted command line's words may be the program's path.
const PATH_WORDS: usize = 16;

/// Which spawns of a portable client leave the portable folder, and what they get instead.
#[derive(Clone, Debug)]
pub struct Outside {
    portable: Portable,
    /// Folders outside the root whose programs are Discord's too.
    own: Vec<PathBuf>,
    /// The PC's value of each of [`REDIRECTED`] that is known.
    pc: Vec<(&'static str, OsString)>,
    /// The launch set the proxy variables.
    proxy: bool,
}

impl Outside {
    /// `client` is the folder of the client's exe, `get` reads the client's environment and
    /// `known` asks Windows for the user's `(local, roaming)` app data folders.
    pub fn new(
        portable: Portable,
        client: Option<PathBuf>,
        proxy: bool,
        get: impl Fn(&str) -> Option<OsString>,
        known: (Option<PathBuf>, Option<PathBuf>),
    ) -> Outside {
        let (local, roaming) = known;
        let pc = REDIRECTED
            .into_iter()
            .filter_map(|name| {
                let handed =
                    get(&pc_var(name)).filter(|v| !v.is_empty() && !portable.holds(Path::new(v)));
                let value = handed.or_else(|| match name {
                    "LOCALAPPDATA" => local.clone().map(PathBuf::into_os_string),
                    "APPDATA" => roaming.clone().map(PathBuf::into_os_string),
                    _ => local.as_ref().map(|l| l.join("Temp").into_os_string()),
                })?;
                Some((name, value))
            })
            .collect();
        // A client in a drive's top folder would claim the whole drive.
        let client = client.filter(|c| c.parent().is_some());
        let phoenix = [local, roaming]
            .into_iter()
            .flatten()
            .map(|d| d.join("DiscordPhoenix"));
        Outside {
            own: client.into_iter().chain(phoenix).collect(),
            portable,
            pc,
            proxy,
        }
    }

    /// The PC's values, for the log.
    pub fn describe(&self) -> String {
        self.pc
            .iter()
            .map(|(n, v)| format!("{n}={}", v.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn holds(&self, path: &Path) -> bool {
        self.portable.holds(path) || self.own.iter().any(|d| is_within(path, d))
    }

    /// Whether `program`, started with `line` and `vars`, keeps the portable environment.
    pub fn keeps(&self, program: &Path, line: &str, vars: &[(OsString, OsString)]) -> bool {
        if self.holds(program) {
            return true;
        }
        let name = program
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if name == WEBVIEW {
            return true;
        }
        let stem = name.strip_suffix(".exe").unwrap_or(&name);
        SCRIPT_HOSTS.contains(&stem)
            && (vars.iter().any(|(n, _)| {
                n.to_str()
                    .is_some_and(|n| restart_var(n, RESTART_EXECUTABLE))
            }) || self.starts_own(line))
    }

    /// Whether a script host's command line names a program of the portable run.
    fn starts_own(&self, line: &str) -> bool {
        let line = line.replace('/', "\\").to_lowercase();
        self.portable.own_dirs().iter().chain(&self.own).any(|dir| {
            let dir = dir.to_string_lossy().replace('/', "\\").to_lowercase();
            let dir = format!("{}\\", dir.trim_end_matches('\\'));
            line.match_indices(&dir).any(|(at, _)| {
                let rest = &line[at + dir.len()..];
                let path = rest.split(['"', '\'']).next().unwrap_or(rest);
                PROGRAMS.iter().any(|p| path.contains(p))
            })
        })
    }

    /// `vars` as a program of the PC gets them, or `None` when nothing in them is ours.
    pub fn clean(&self, vars: &[(OsString, OsString)]) -> Option<Vec<(OsString, OsString)>> {
        let mut changed = false;
        let mut out = Vec::with_capacity(vars.len());
        for (name, value) in vars {
            let upper = name.to_string_lossy().to_uppercase();
            if upper.starts_with("PHOECORD_")
                || upper.starts_with("LIBDISCORD_")
                || (self.proxy && ["HTTPS_PROXY", "NO_PROXY"].contains(&upper.as_str()))
            {
                changed = true;
                continue;
            }
            let pc = self
                .pc
                .iter()
                .find(|(n, _)| *n == upper)
                .filter(|_| self.portable.holds(Path::new(value)));
            changed |= pc.is_some();
            out.push((name.clone(), pc.map_or(value, |(_, v)| v).clone()));
        }
        changed.then_some(out)
    }

    /// The program of a spawn and the environment it gets instead of `vars`; `None` leaves the
    /// spawn as it is. `app` and `line` are the call's own (`app` empty when it passed none).
    pub fn environment(
        &self,
        app: &str,
        line: &str,
        vars: &[(OsString, OsString)],
    ) -> Option<(PathBuf, Vec<(OsString, OsString)>)> {
        let cleaned = self.clean(vars)?;
        let mut dirs = self.own.first().cloned().into_iter().collect::<Vec<_>>();
        dirs.extend(std::env::current_dir().ok());
        let program = program(app, line, &dirs, Path::is_file);
        // The second look sees through short names, junctions and `subst` drives.
        if self.keeps(&program, line, vars)
            || std::fs::canonicalize(&program).is_ok_and(|p| self.holds(&p))
        {
            return None;
        }
        Some((program, cleaned))
    }
}

/// The program `CreateProcessW` runs for `app` and `line`: `app` when given, else the line's
/// first word, or, unquoted, the shortest start of the line that is a file. A name without a
/// folder is looked for in `dirs`, and stays a bare name when it is in none (Windows finds it in
/// its own folders or on `PATH`).
pub fn program(
    app: &str,
    line: &str,
    dirs: &[PathBuf],
    is_file: impl Fn(&Path) -> bool,
) -> PathBuf {
    let find = |name: &str| {
        let exe = format!("{name}.exe");
        [name, exe.as_str()].into_iter().find_map(|n| {
            let path = Path::new(n);
            if path.is_absolute() {
                return is_file(path).then(|| path.to_path_buf());
            }
            dirs.iter().map(|d| d.join(path)).find(|p| is_file(p))
        })
    };
    if !app.is_empty() {
        return find(app).unwrap_or_else(|| app.into());
    }
    let line = line.trim_start();
    if let Some(quoted) = line.strip_prefix('"') {
        let name = quoted.split('"').next().unwrap_or(quoted);
        return find(name).unwrap_or_else(|| name.into());
    }
    let ends = line.match_indices([' ', '\t']).map(|(at, _)| at);
    ends.take(PATH_WORDS)
        .chain([line.len()])
        .find_map(|end| find(&line[..end]))
        .unwrap_or_else(|| line.split([' ', '\t']).next().unwrap_or(line).into())
}

/// The user's own app data folders `(local, roaming)`, from Windows and not from the variables.
#[cfg(feature = "dll")]
pub fn known_folders() -> (Option<PathBuf>, Option<PathBuf>) {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    };
    let ask = |id| {
        let mut p = std::ptr::null_mut::<u16>();
        // SAFETY: `id` and `p` are valid for the call; a null token is the current user. On
        // success `p` is a NUL-terminated string read up to its end; it is freed once either way,
        // as the API asks (freeing null does nothing).
        unsafe {
            let ok =
                SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT as u32, std::ptr::null_mut(), &mut p)
                    >= 0
                    && !p.is_null();
            let path = ok.then(|| {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(p, n)))
            });
            CoTaskMemFree(p.cast());
            path
        }
    };
    (ask(FOLDERID_LocalAppData), ask(FOLDERID_RoamingAppData))
}

/// The rule for this client, or `None` when `phoecord launch` did not start it in portable mode.
#[cfg(feature = "dll")]
pub fn from_env(proxy: bool) -> Option<Outside> {
    let root = std::env::var_os(phoecord_core::portable::ENV_ROOT).filter(|r| !r.is_empty())?;
    let client = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf));
    Some(Outside::new(
        Portable::at(root),
        client,
        proxy,
        |name| std::env::var_os(name),
        known_folders(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "https://example.com/a?b=C:\\x";

    fn vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(n, v)| ((*n).into(), (*v).into()))
            .collect()
    }

    /// A client in `D:\Phoe` that was handed the values of `handed`.
    fn outside(proxy: bool, handed: &[(&str, &str)]) -> Outside {
        let handed = vars(handed);
        Outside::new(
            Portable::at(r"D:\Phoe"),
            Some(r"D:\Phoe\phoenix\DiscordPhoenix\app".into()),
            proxy,
            |n| handed.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone()),
            (
                Some(r"C:\Known\Local".into()),
                Some(r"C:\Known\Roaming".into()),
            ),
        )
    }

    fn client_env() -> Vec<(OsString, OsString)> {
        vars(&[
            ("=C:", r"C:\x"),
            ("AppData", r"D:\Phoe\data\roaming"),
            ("HTTPS_PROXY", "http://127.0.0.1:18463"),
            ("LIBDISCORD_DATA_DIR", r"D:\Phoe\data\phoenix\local"),
            ("LOCALAPPDATA", r"D:\Phoe\data\local"),
            ("NO_PROXY", "localhost"),
            ("PATH", r"C:\bin"),
            ("PHOECORD_PC_TEMP", r"C:\Pc\T"),
            ("PHOECORD_PORTABLE_ROOT", r"D:\Phoe"),
            ("TEMP", r"D:\Phoe\data\temp"),
            ("TMP", r"d:\phoe\data\temp"),
        ])
    }

    #[test]
    fn a_browser_gets_the_pcs_folders_and_nothing_of_ours() {
        let o = outside(
            true,
            &[
                ("PHOECORD_PC_LOCALAPPDATA", r"C:\Pc\Local"),
                ("PHOECORD_PC_APPDATA", r"C:\Pc\Roaming"),
                ("PHOECORD_PC_TEMP", r"C:\Pc\T"),
                ("PHOECORD_PC_TMP", r"C:\Pc\T2"),
            ],
        );
        let line = format!(r#""C:\Opera GX\opera.exe" -- "{LINK}""#);
        let (program, env) = o.environment("", &line, &client_env()).unwrap();
        assert_eq!(program, Path::new(r"C:\Opera GX\opera.exe"));
        assert_eq!(
            env,
            vars(&[
                ("=C:", r"C:\x"),
                ("AppData", r"C:\Pc\Roaming"),
                ("LOCALAPPDATA", r"C:\Pc\Local"),
                ("PATH", r"C:\bin"),
                ("TEMP", r"C:\Pc\T"),
                ("TMP", r"C:\Pc\T2"),
            ])
        );
        // In-process the launch set no proxy: one that is there is the user's.
        let env = outside(false, &[]).clean(&client_env()).unwrap();
        assert!(env.iter().any(|(n, _)| n == "HTTPS_PROXY"));
        assert!(env.iter().any(|(n, _)| n == "NO_PROXY"));
    }

    #[test]
    fn without_handed_values_windows_known_folders_are_used() {
        // A value inside the portable folder is a nested start's mistake, not the PC's.
        let o = outside(false, &[("PHOECORD_PC_APPDATA", r"D:\Phoe\data\roaming")]);
        let env = o.clean(&client_env()).unwrap();
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("LOCALAPPDATA").unwrap(), r"C:\Known\Local");
        assert_eq!(get("AppData").unwrap(), r"C:\Known\Roaming");
        assert_eq!(get("TEMP").unwrap(), r"C:\Known\Local\Temp");
        assert_eq!(get("TMP").unwrap(), r"C:\Known\Local\Temp");
    }

    #[test]
    fn a_callers_own_values_stay() {
        let o = outside(false, &[]);
        let own = vars(&[("TEMP", r"C:\Mine"), ("PATH", "x")]);
        assert_eq!(
            o.clean(&own),
            None,
            "nothing of ours: the spawn is untouched"
        );
        let mixed = vars(&[("TEMP", r"C:\Mine"), ("APPDATA", r"D:\Phoe\data\roaming")]);
        assert_eq!(
            o.clean(&mixed).unwrap(),
            vars(&[("TEMP", r"C:\Mine"), ("APPDATA", r"C:\Known\Roaming")])
        );
    }

    #[test]
    fn discords_and_phoecords_own_programs_keep_the_portable_folders() {
        let o = outside(false, &[]);
        let env = client_env();
        for own in [
            r"D:\Phoe\phoenix\DiscordPhoenix\app\Discord.exe",
            r"D:\Phoe\phoenix\DiscordPhoenix\app\Discord Phoenix Crash Handler.exe",
            r"d:\phoe\app\phoecord.exe",
            r"D:\Phoe\data\temp\update\setup.exe",
            r"C:\Known\Local\DiscordPhoenix\update\setup.exe",
            r"C:\Program Files (x86)\Microsoft\EdgeWebView\Application\1\msedgewebview2.exe",
        ] {
            let line = format!("\"{own}\" --flag");
            assert_eq!(o.environment("", &line, &env), None, "{own}");
            assert_eq!(o.environment(own, "", &env), None, "{own}");
        }
        assert!(
            o.environment(r"C:\Known\Local\Opera GX\opera.exe", "", &env)
                .is_some()
        );
    }

    #[test]
    fn a_client_kept_outside_the_root_is_discords_too() {
        let o = Outside::new(
            Portable::at(r"D:\Phoe"),
            Some(r"C:\Other\app".into()),
            false,
            |_| None,
            (None, None),
        );
        assert!(o.keeps(Path::new(r"C:\Other\app\Discord.exe"), "", &[]));
        let top = Outside::new(
            Portable::at(r"D:\Phoe"),
            Some(r"C:\".into()),
            false,
            |_| None,
            (None, None),
        );
        assert!(!top.keeps(Path::new(r"C:\Opera\opera.exe"), "", &[]));
        // Nothing known: the value stays rather than going missing.
        let v = vars(&[("APPDATA", r"D:\Phoe\data\roaming")]);
        assert_eq!(top.clean(&v), None);
    }

    #[test]
    fn a_script_host_keeps_them_only_to_start_one_of_our_programs() {
        let o = outside(false, &[]);
        let env = client_env();
        let kept = |line: &str| o.environment("", line, &env).is_none();
        assert!(kept(
            r#"cmd.exe /c start "" "D:\Phoe\phoenix\DiscordPhoenix\app\Discord.exe""#
        ));
        assert!(kept(
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe -Command Start-Process 'd:/phoe/app/phoecord.exe'"
        ));
        assert!(!kept(&format!(r#"cmd /c start "" "{LINK}""#)));
        assert!(!kept(
            r#"cmd /c start "" "D:\Phoe\data\temp\page.html" "C:\x\y.exe""#
        ));
        assert!(!kept(&format!(
            "rundll32.exe url.dll,FileProtocolHandler {LINK}"
        )));
        assert!(!kept(r"explorer.exe /select,D:\Phoe\app\phoecord.exe"));
        // GPUI's restart names the exe in its variables, not on the line.
        for name in ["ZED_RESTART_EXECUTABLE", "GPUI_RESTART_EXECUTABLE"] {
            let mut env = client_env();
            env.push((name.into(), r"D:\Phoe\phoenix\Discord.exe".into()));
            assert_eq!(o.environment("", "powershell.exe -c x", &env), None);
        }
    }

    #[test]
    fn the_program_is_found_as_windows_does() {
        let files = [r"C:\Opera GX\opera.exe", r"D:\app\helper.exe"];
        let is_file = |p: &Path| files.iter().any(|f| Path::new(f) == p);
        let dirs = [PathBuf::from(r"D:\app")];
        let find = |app: &str, line: &str| program(app, line, &dirs, is_file);
        let opera = Path::new(r"C:\Opera GX\opera.exe");
        assert_eq!(find("", r"C:\Opera GX\opera.exe https://x y"), opera);
        assert_eq!(find("", r"C:\Opera GX\opera https://x"), opera);
        assert_eq!(find("", r#""C:\Opera GX\opera.exe" -- "https://x""#), opera);
        assert_eq!(find(r"C:\Opera GX\opera.exe", "anything"), opera);
        assert_eq!(find("", "helper --x"), Path::new(r"D:\app\helper.exe"));
        assert_eq!(find("", "cmd /c x"), Path::new("cmd"));
        assert_eq!(find("", ""), Path::new(""));
    }
}
