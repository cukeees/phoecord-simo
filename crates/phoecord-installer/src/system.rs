//! The part of the machine the installer cannot undo by deleting files: trust stores, the Windows
//! registry, launchd and systemd. Everything goes through [`System`] so tests use a fake and never
//! touch the real machine; [`RealSystem`] is the only implementation that does.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Which OS's rules to follow. A parameter (not a `cfg`) so every OS's code runs in tests everywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// Where the installer works. [`Env::system`] resolves the real folders.
#[derive(Clone, Debug)]
pub struct Env {
    pub os: Os,
    /// PhoeCord's data folder (`ca.pem`, `ca.key`, `install.log`).
    pub data_dir: PathBuf,
    /// The user's home folder (macOS LaunchAgents live under it).
    pub home: PathBuf,
    /// The user's config folder (`$XDG_CONFIG_HOME`; Linux systemd user units live under it).
    pub config_home: PathBuf,
    /// The `phoecord` binary that autostart runs as `phoecord run`.
    pub proxy_exe: PathBuf,
    /// Windows: the user's Start Menu `Programs` folder.
    pub start_menu: PathBuf,
    /// Linux: the user's `applications` folder (`$XDG_DATA_HOME/applications`).
    pub applications_dir: PathBuf,
    /// Portable mode (`phoecord_core::portable`): nothing is written to the PC (the registry,
    /// shortcuts, Discord's own settings, the system updater). Set by [`Env::system`] from the
    /// running executable; a field so tests inject it.
    pub portable: bool,
}

impl Env {
    /// Portable mode's guard: `true` when `what` must not be done on the PC. The first time per
    /// process it also logs `portable: skipped <what>`.
    pub fn skip_host_write(&self, what: &str) -> bool {
        if !self.portable {
            return false;
        }
        if let Some(line) = phoecord_core::portable::note_skipped(what) {
            tracing::info!("{line}");
        }
        true
    }

    pub fn system() -> Result<Env> {
        let home = dirs::home_dir().context("cannot find the home folder")?;
        Ok(Env {
            os: Os::current(),
            data_dir: phoecord_proxy::config::Paths::resolve().data,
            config_home: dirs::config_dir().unwrap_or_else(|| home.join(".config")),
            proxy_exe: std::env::current_exe().context("cannot find the phoecord binary")?,
            start_menu: dirs::data_dir()
                .unwrap_or_else(|| home.join("AppData/Roaming"))
                .join("Microsoft/Windows/Start Menu/Programs"),
            applications_dir: dirs::data_dir()
                .unwrap_or_else(|| home.join(".local/share"))
                .join("applications"),
            portable: phoecord_core::portable::current().is_some(),
            home,
        })
    }
}

/// Everything that changes state outside plain files.
pub trait System {
    /// Add the CA in `ca_pem` to the OS trust stores.
    fn trust_ca(&self, ca_pem: &Path) -> Result<()>;
    fn untrust_ca(&self) -> Result<()>;
    /// Is the exact certificate in `ca_pem` (not just one with the same name) in the OS trust stores?
    fn is_trusted(&self, ca_pem: &Path) -> Result<bool>;
    /// Windows: set `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\<name>`.
    fn run_key_set(&self, name: &str, value: &str) -> Result<()>;
    /// Windows: delete that value; one that is not there is `Ok`.
    fn run_key_delete(&self, name: &str) -> Result<()>;
    /// Windows: every string (`REG_SZ`) value of that Run key as (name, value). Values of other
    /// kinds are left out: they cannot be put back exactly the way a string can.
    fn run_key_list(&self) -> Result<Vec<(String, String)>>;
    /// Windows: the binary values of `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\
    /// StartupApproved\Run` as (name, bytes): Task Manager's enabled (`02...`) / disabled (`03...`)
    /// state of each Run value.
    fn startup_approved_list(&self) -> Result<Vec<(String, Vec<u8>)>>;
    fn startup_approved_set(&self, name: &str, bytes: &[u8]) -> Result<()>;
    fn startup_approved_delete(&self, name: &str) -> Result<()>;
    /// macOS: `launchctl load -w <plist>`.
    fn launchctl_load(&self, plist: &Path) -> Result<()>;
    fn launchctl_unload(&self, plist: &Path) -> Result<()>;
    /// Linux: `systemctl --user enable --now <unit>`.
    fn systemd_enable(&self, unit: &str) -> Result<()>;
    fn systemd_disable(&self, unit: &str) -> Result<()>;
    /// Linux: `systemctl --user restart <unit>` (starts it when it does not run).
    fn systemd_restart(&self, unit: &str) -> Result<()>;
    /// Stop the PhoeCord proxy processes (`<exe> run` or `<exe> launch ...`) of the binaries in
    /// `exes`, except the calling process. Returns the process ids stopped; none running is `Ok([])`.
    fn stop_proxies(&self, exes: &[PathBuf]) -> Result<Vec<u32>>;
    /// Windows: take the flow service with its driver off ([`crate::flow`]; asks for administrator
    /// rights when it is there). The folder that was removed.
    fn remove_flow(&self) -> Result<Option<PathBuf>> {
        Ok(None)
    }
    /// Windows: create (or overwrite) the shortcut `lnk` that runs `target` with `args`.
    fn shortcut_create(
        &self,
        lnk: &Path,
        target: &Path,
        args: &str,
        description: &str,
    ) -> Result<()>;
    /// Windows: give the existing shortcut `lnk` the icon (index 0 of `icon`, when given) and the
    /// AppUserModel ID `app_id`, so a window with that ID shows the icon in the taskbar.
    fn shortcut_brand(&self, lnk: &Path, icon: Option<&Path>, app_id: &str) -> Result<()>;
}

/// The process ids in `listing` (lines of pid, a tab or space, command line) that run one of `exes` as a proxy:
/// the command is `<exe> run` or `<exe> launch ...`, possibly after global options. `own` is skipped.
pub fn select_proxy_pids(listing: &str, exes: &[PathBuf], os: Os, own: u32) -> Vec<u32> {
    let norm = |s: &str| {
        let s = s.trim().trim_matches('"').to_string();
        if os == Os::Windows {
            s.to_lowercase().replace('/', "\\")
        } else {
            s
        }
    };
    let exes: Vec<String> = exes
        .iter()
        .map(|e| norm(&e.display().to_string()))
        .collect();
    let mut pids = Vec::new();
    for line in listing.lines() {
        let Some((pid, cmd)) = line.trim().split_once(|c: char| c.is_whitespace()) else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        let cmd = cmd.trim_start();
        // The command line starts with the exe, quoted or not; paths may hold spaces.
        let (prog, rest) = if let Some(q) = cmd.strip_prefix('"') {
            match q.split_once('"') {
                Some((p, r)) => (norm(p), r.to_string()),
                None => continue,
            }
        } else {
            let n = norm(cmd);
            match exes.iter().find(|e| n.starts_with(e.as_str())) {
                Some(e) => (e.clone(), n[e.len()..].to_string()),
                None => continue,
            }
        };
        if pid == own || !exes.contains(&prog) {
            continue;
        }
        let mut words = rest.split_whitespace();
        let mut first = words.next();
        while first.is_some_and(|w| w == "--lang") {
            words.next();
            first = words.next();
        }
        if matches!(first, Some("run" | "launch")) {
            pids.push(pid);
        }
    }
    pids
}

/// The (name, value) lines of [`System::run_key_list`]'s PowerShell output: name, a tab, value.
pub fn parse_run_listing(text: &str) -> Vec<(String, String)> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|l| l.trim_end_matches('\r').split_once('\t'))
        .filter(|(n, _)| !n.is_empty())
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}

/// Lower-case hex of `bytes`.
pub fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes of a hex string; `None` when it is not even-length hex.
pub fn bytes_of(hex: &str) -> Option<Vec<u8>> {
    let h = hex.trim();
    if !h.len().is_multiple_of(2) || !h.is_ascii() {
        return None;
    }
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok())
        .collect()
}

/// The (name, bytes) lines of [`System::startup_approved_list`]'s PowerShell output: name, a tab, hex.
pub fn parse_approved_listing(text: &str) -> Vec<(String, Vec<u8>)> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|l| l.trim_end_matches('\r').split_once('\t'))
        .filter(|(n, _)| !n.is_empty())
        .filter_map(|(n, h)| Some((n.to_string(), bytes_of(h)?)))
        .collect()
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Lists the `phoecord.exe` processes (pid, tab, command line). In UTF-8: PowerShell prints in the
/// console code page otherwise, and a user name with non-Latin letters in the path never matches.
const LIST_PROXIES: &str = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
    Get-CimInstance Win32_Process -Filter \"Name='phoecord.exe'\" | \
    ForEach-Object { \"$($_.ProcessId)`t$($_.CommandLine)\" }";

fn run(cmd: &mut Command) -> Result<()> {
    let what = format!("{cmd:?}");
    let out = cmd.output().with_context(|| format!("running {what}"))?;
    if !out.status.success() {
        bail!(
            "{what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// `reg delete` fails for a value that is not there (the user or a cleaner took it out), which is
/// what the caller wants. `deleted` stays an error while the value is there, and when the key
/// cannot be read at all: then nobody knows.
fn gone_is_deleted(
    deleted: Result<()>,
    value_there: impl Fn() -> bool,
    key_readable: impl Fn() -> bool,
) -> Result<()> {
    match deleted {
        Err(_) if !value_there() && key_readable() => Ok(()),
        other => other,
    }
}

/// Last line of defence of portable mode: [`RealSystem`] refuses to write the registry, a
/// shortcut, a launchd or systemd entry. The callers guard first (`Env::skip_host_write`), so this
/// only fires for a path that was missed, and says so as an error instead of writing to the PC.
pub(crate) fn host_write(portable: bool, what: &str) -> Result<()> {
    if portable {
        bail!("portable mode does not write to the PC ({what})");
    }
    Ok(())
}

fn host_write_now(what: &str) -> Result<()> {
    host_write(phoecord_core::portable::current().is_some(), what)
}

/// The real machine. Never constructed by tests.
pub struct RealSystem;

impl System for RealSystem {
    fn trust_ca(&self, ca_pem: &Path) -> Result<()> {
        phoecord_proxy::trust::install(ca_pem)
    }

    fn untrust_ca(&self) -> Result<()> {
        phoecord_proxy::trust::uninstall()
    }

    fn is_trusted(&self, ca_pem: &Path) -> Result<bool> {
        phoecord_proxy::trust::is_trusted(ca_pem)
    }

    fn run_key_set(&self, name: &str, value: &str) -> Result<()> {
        host_write_now("the Run key")?;
        run(phoecord_proxy::process::command("reg").args([
            "add", RUN_KEY, "/v", name, "/t", "REG_SZ", "/d", value, "/f",
        ]))
    }

    fn run_key_delete(&self, name: &str) -> Result<()> {
        host_write_now("the Run key")?;
        let reg = |args: &[&str]| run(phoecord_proxy::process::command("reg").args(args));
        gone_is_deleted(
            reg(&["delete", RUN_KEY, "/v", name, "/f"]),
            || reg(&["query", RUN_KEY, "/v", name]).is_ok(),
            || reg(&["query", RUN_KEY]).is_ok(),
        )
    }

    fn run_key_list(&self) -> Result<Vec<(String, String)>> {
        // PowerShell with UTF-8 output: `reg query` prints in the console code page, which would
        // mangle a user name with non-Latin letters in a path we are going to write back.
        let script = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
            $k = Get-Item 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run'; \
            foreach ($n in $k.GetValueNames()) { \
              if ($k.GetValueKind($n) -eq 'String') { \"$n`t$($k.GetValue($n))\" } }";
        let out = phoecord_proxy::process::command("powershell")
            .args(["-NoProfile", "-Command", script])
            .output()
            .context("reading the Run key")?;
        if !out.status.success() {
            bail!(
                "reading the Run key failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(parse_run_listing(&String::from_utf8_lossy(&out.stdout)))
    }

    fn startup_approved_list(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let script = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
            $k = Get-Item 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run' \
              -ErrorAction SilentlyContinue; \
            if ($k) { foreach ($n in $k.GetValueNames()) { \
              if ($k.GetValueKind($n) -eq 'Binary') { \
                \"$n`t$(($k.GetValue($n) | ForEach-Object { $_.ToString('x2') }) -join '')\" } } }";
        let out = phoecord_proxy::process::command("powershell")
            .args(["-NoProfile", "-Command", script])
            .output()
            .context("reading StartupApproved\\Run")?;
        if !out.status.success() {
            bail!(
                "reading StartupApproved\\Run failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(parse_approved_listing(&String::from_utf8_lossy(
            &out.stdout,
        )))
    }

    fn startup_approved_set(&self, name: &str, bytes: &[u8]) -> Result<()> {
        host_write_now("StartupApproved")?;
        run(phoecord_proxy::process::command("reg").args([
            "add",
            APPROVED_KEY,
            "/v",
            name,
            "/t",
            "REG_BINARY",
            "/d",
            &hex_of(bytes),
            "/f",
        ]))
    }

    fn startup_approved_delete(&self, name: &str) -> Result<()> {
        host_write_now("StartupApproved")?;
        run(phoecord_proxy::process::command("reg").args([
            "delete",
            APPROVED_KEY,
            "/v",
            name,
            "/f",
        ]))
    }

    fn launchctl_load(&self, plist: &Path) -> Result<()> {
        host_write_now("launchd")?;
        run(phoecord_proxy::process::command("launchctl")
            .args(["load", "-w"])
            .arg(plist))
    }

    fn launchctl_unload(&self, plist: &Path) -> Result<()> {
        host_write_now("launchd")?;
        run(phoecord_proxy::process::command("launchctl")
            .args(["unload", "-w"])
            .arg(plist))
    }

    fn systemd_enable(&self, unit: &str) -> Result<()> {
        host_write_now("systemd")?;
        run(phoecord_proxy::process::command("systemctl").args(["--user", "daemon-reload"]))?;
        run(phoecord_proxy::process::command("systemctl").args(["--user", "enable", "--now", unit]))
    }

    fn systemd_disable(&self, unit: &str) -> Result<()> {
        host_write_now("systemd")?;
        run(phoecord_proxy::process::command("systemctl")
            .args(["--user", "disable", "--now", unit]))
    }

    fn systemd_restart(&self, unit: &str) -> Result<()> {
        host_write_now("systemd")?;
        run(phoecord_proxy::process::command("systemctl").args(["--user", "restart", unit]))
    }

    fn remove_flow(&self) -> Result<Option<PathBuf>> {
        crate::flow::remove()
    }

    fn shortcut_create(
        &self,
        lnk: &Path,
        target: &Path,
        args: &str,
        description: &str,
    ) -> Result<()> {
        host_write_now("a shortcut")?;
        run(phoecord_proxy::process::command("powershell").args([
            "-NoProfile",
            "-Command",
            &crate::shortcut::lnk_script(lnk, target, args, description),
        ]))
    }

    fn shortcut_brand(&self, lnk: &Path, icon: Option<&Path>, app_id: &str) -> Result<()> {
        host_write_now("a shortcut")?;
        run(phoecord_proxy::process::command("powershell").args([
            "-NoProfile",
            "-EncodedCommand",
            &crate::shortcut::encoded_command(&crate::shortcut::brand_script(lnk, icon, app_id)),
        ]))
    }

    fn stop_proxies(&self, exes: &[PathBuf]) -> Result<Vec<u32>> {
        let os = Os::current();
        let out = if os == Os::Windows {
            phoecord_proxy::process::command("powershell")
                .args(["-NoProfile", "-Command", LIST_PROXIES])
                .output()
        } else {
            phoecord_proxy::process::command("ps")
                .args(["-eo", "pid=,args="])
                .output()
        }
        .context("listing processes")?;
        let listing = String::from_utf8_lossy(&out.stdout);
        let pids = select_proxy_pids(&listing, exes, os, std::process::id());
        for pid in &pids {
            if os == Os::Windows {
                run(phoecord_proxy::process::command("taskkill").args([
                    "/PID",
                    &pid.to_string(),
                    "/F",
                ]))?;
            } else {
                run(phoecord_proxy::process::command("kill").arg(pid.to_string()))?;
            }
        }
        Ok(pids)
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::cell::RefCell;

    /// Records calls instead of changing anything; can be told to fail one operation.
    #[derive(Default)]
    pub struct FakeSystem {
        pub calls: RefCell<Vec<String>>,
        pub fail_on: RefCell<Option<String>>,
        /// Process ids `stop_proxies` finds running (and stops).
        pub running: RefCell<Vec<u32>>,
        /// SHA-256 fingerprints of the certificates "in the store": `trust_ca` adds the one of the
        /// file it is given, `untrust_ca` empties the store, `is_trusted` looks one up.
        pub store: RefCell<Vec<String>>,
        /// When set, `is_trusted` fails.
        pub check_fails: RefCell<bool>,
        /// The Run key "in the registry": `run_key_set` and `run_key_delete` change it.
        pub run_values: RefCell<Vec<(String, String)>>,
        /// `systemctl` is not there.
        pub no_systemd: RefCell<bool>,
        /// `StartupApproved\Run` "in the registry".
        pub approved: RefCell<Vec<(String, Vec<u8>)>>,
        /// The flow service's folder, when it is "installed".
        pub flow: RefCell<Option<PathBuf>>,
    }

    impl FakeSystem {
        fn hit(&self, call: String) -> Result<()> {
            if self.fail_on.borrow().as_deref() == Some(call.split(' ').next().unwrap()) {
                bail!("fake failure: {call}");
            }
            self.calls.borrow_mut().push(call);
            Ok(())
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl System for FakeSystem {
        fn remove_flow(&self) -> Result<Option<PathBuf>> {
            if self.flow.borrow().is_some() {
                self.hit("remove_flow".into())?;
            }
            Ok(self.flow.borrow_mut().take())
        }
        fn trust_ca(&self, ca_pem: &Path) -> Result<()> {
            self.hit(format!("trust_ca {}", ca_pem.display()))?;
            let fp = phoecord_proxy::trust::fingerprint(ca_pem)?;
            self.store.borrow_mut().push(fp);
            Ok(())
        }
        fn untrust_ca(&self) -> Result<()> {
            self.store.borrow_mut().clear();
            self.hit("untrust_ca".into())
        }
        fn is_trusted(&self, ca_pem: &Path) -> Result<bool> {
            if *self.check_fails.borrow() {
                bail!("fake failure: is_trusted");
            }
            let fp = phoecord_proxy::trust::fingerprint(ca_pem)?;
            Ok(self.store.borrow().contains(&fp))
        }
        fn run_key_set(&self, name: &str, value: &str) -> Result<()> {
            self.hit(format!("run_key_set {name} {value}"))?;
            let mut v = self.run_values.borrow_mut();
            v.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            v.push((name.to_string(), value.to_string()));
            Ok(())
        }
        fn run_key_delete(&self, name: &str) -> Result<()> {
            self.hit(format!("run_key_delete {name}"))?;
            self.run_values
                .borrow_mut()
                .retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            Ok(())
        }
        fn run_key_list(&self) -> Result<Vec<(String, String)>> {
            self.hit("run_key_list".into())?;
            Ok(self.run_values.borrow().clone())
        }
        fn startup_approved_list(&self) -> Result<Vec<(String, Vec<u8>)>> {
            self.hit("startup_approved_list".into())?;
            Ok(self.approved.borrow().clone())
        }
        fn startup_approved_set(&self, name: &str, bytes: &[u8]) -> Result<()> {
            self.hit(format!("startup_approved_set {name} {}", hex_of(bytes)))?;
            let mut v = self.approved.borrow_mut();
            v.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            v.push((name.to_string(), bytes.to_vec()));
            Ok(())
        }
        fn startup_approved_delete(&self, name: &str) -> Result<()> {
            self.hit(format!("startup_approved_delete {name}"))?;
            self.approved
                .borrow_mut()
                .retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            Ok(())
        }
        fn launchctl_load(&self, plist: &Path) -> Result<()> {
            self.hit(format!("launchctl_load {}", plist.display()))
        }
        fn launchctl_unload(&self, plist: &Path) -> Result<()> {
            self.hit(format!("launchctl_unload {}", plist.display()))
        }
        fn systemd_enable(&self, unit: &str) -> Result<()> {
            if *self.no_systemd.borrow() {
                return Err(std::io::Error::from(std::io::ErrorKind::NotFound))
                    .context("running systemctl");
            }
            self.hit(format!("systemd_enable {unit}"))
        }
        fn systemd_disable(&self, unit: &str) -> Result<()> {
            self.hit(format!("systemd_disable {unit}"))
        }
        fn systemd_restart(&self, unit: &str) -> Result<()> {
            self.hit(format!("systemd_restart {unit}"))
        }
        fn shortcut_create(
            &self,
            lnk: &Path,
            target: &Path,
            args: &str,
            _description: &str,
        ) -> Result<()> {
            self.hit(format!(
                "shortcut_create {} {} {args}",
                lnk.display(),
                target.display()
            ))?;
            // Stand-in for the .lnk the real system makes, so that uninstall has a file to remove.
            std::fs::write(lnk, b"lnk")?;
            Ok(())
        }
        fn shortcut_brand(&self, lnk: &Path, icon: Option<&Path>, app_id: &str) -> Result<()> {
            let icon = icon.map(|i| i.display().to_string()).unwrap_or_default();
            self.hit(format!("shortcut_brand {} {icon} {app_id}", lnk.display()))?;
            // Stand-in for what the shell writes into the file (UTF-16), so `is_branded` can read it.
            let mut bytes = std::fs::read(lnk).unwrap_or_default();
            for s in [icon.as_str(), app_id] {
                bytes.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
            }
            std::fs::write(lnk, bytes)?;
            Ok(())
        }
        fn stop_proxies(&self, exes: &[PathBuf]) -> Result<Vec<u32>> {
            let list: Vec<_> = exes.iter().map(|e| e.display().to_string()).collect();
            self.hit(format!("stop_proxies {}", list.join(",")))?;
            Ok(std::mem::take(&mut *self.running.borrow_mut()))
        }
    }

    /// An `Env` rooted in a temporary folder.
    pub fn env(os: Os, root: &Path) -> Env {
        Env {
            os,
            data_dir: root.join("data/phoecord"),
            home: root.join("home"),
            config_home: root.join("home/.config"),
            proxy_exe: root.join("bin/phoecord"),
            start_menu: root.join("appdata/Start Menu/Programs"),
            applications_dir: root.join("home/.local/share/applications"),
            portable: false,
        }
    }

    #[test]
    fn finds_the_proxy_under_a_cyrillic_user_name() {
        assert!(LIST_PROXIES.starts_with("[Console]::OutputEncoding = [Text.Encoding]::UTF8;"));
        let exe = "C:\\Users\\Имя\\AppData\\Local\\PhoeCord\\phoecord.exe";
        let listing = format!("10\t\"{exe}\" run\r\n");
        assert_eq!(
            select_proxy_pids(&listing, &[PathBuf::from(exe)], Os::Windows, 1),
            vec![10]
        );
    }

    #[test]
    fn a_run_value_that_is_gone_counts_as_deleted() {
        let failed = || Err(anyhow::anyhow!("reg failed"));
        assert!(gone_is_deleted(Ok(()), || true, || true).is_ok());
        assert!(gone_is_deleted(failed(), || false, || true).is_ok());
        assert!(gone_is_deleted(failed(), || true, || true).is_err());
        assert!(gone_is_deleted(failed(), || false, || false).is_err());
    }

    #[test]
    fn selects_only_proxy_processes_of_our_binaries() {
        let exes = [
            PathBuf::from("C:/Users/a b/phoecord.exe"),
            PathBuf::from("D:/x/phoecord.exe"),
        ];
        let listing = [
            r#"10	"C:\Users\a b\phoecord.exe" run"#,
            r"11	C:\Users\a b\phoecord.exe launch --channel canary",
            r#"12	"c:\users\a b\PHOECORD.EXE" --lang ru run"#,
            r#"13	"C:\Users\a b\phoecord.exe" uninstall"#,
            r#"14	"E:\other\phoecord.exe" run"#,
            r#"15	"D:\x\phoecord.exe" run"#,
            r#"99	"D:\x\phoecord.exe" run"#,
        ]
        .join("\n");
        assert_eq!(
            select_proxy_pids(&listing, &exes, Os::Windows, 99),
            vec![10, 11, 12, 15]
        );
        let ps = " 7 /home/u/bin/phoecord run\n 8 /home/u/bin/phoecord plugins\n 9 /usr/bin/phoecord run\n";
        assert_eq!(
            select_proxy_pids(ps, &[PathBuf::from("/home/u/bin/phoecord")], Os::Linux, 1),
            vec![7]
        );
    }
}
