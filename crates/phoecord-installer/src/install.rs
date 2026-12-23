//! The install steps in order: data folder and CA, trust, autostart. Each step is idempotent and
//! logged to `install.log`; see [`crate::uninstall::uninstall_all`] for the way back.
//!
//! The loader DLL (opt-in, Windows only) is a separate step: [`crate::loader::install_loader`] at
//! setup, and [`crate::loader::ensure_loader`] on every start to follow Discord's updates.

use crate::Channel;
use crate::autostart::install_autostart;
use crate::ca::ensure_ca;
use crate::log::{Entry, InstallLog};
use crate::shortcut::{Outcome, Target, install_target_shortcut};
use crate::system::{Env, Os, System};
use anyhow::Result;
use std::path::PathBuf;

#[derive(Debug)]
pub struct InstallReport {
    pub ca_pem: PathBuf,
    /// Everything now recorded in the log (earlier runs included).
    pub log: Vec<Entry>,
    /// Number of log lines this run added; 0 means everything was already in place.
    pub added: usize,
    /// What happened to the menu shortcut.
    pub shortcut: Outcome,
    /// What happened to "open Discord with PhoeCord at sign-in"; `None`: no install was chosen.
    pub discord_autostart: Option<crate::discord_autostart::Outcome>,
}

/// Create and trust the CA and register autostart. Stops at the first failing step; what was done
/// before it stays logged, so `uninstall_all` still undoes it.
pub fn install(env: &Env, sys: &dyn System) -> Result<InstallReport> {
    install_with(env, sys, None)
}

/// [`install`], and with a `channel` also a menu shortcut that starts that client through the proxy.
pub fn install_with(
    env: &Env,
    sys: &dyn System,
    channel: Option<Channel>,
) -> Result<InstallReport> {
    install_with_progress(env, sys, channel, &mut |_, _| {})
}

/// One step of [`install_with_progress`], in the order they run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Create the CA (if there is none) and add it to the OS trust stores.
    Certificate,
    /// Start the proxy at login.
    Autostart,
    /// The menu shortcut for the chosen channel.
    Shortcut,
    /// Windows: open Discord through PhoeCord at sign-in instead of Discord's own Run value.
    DiscordAutostart,
}

impl Phase {
    pub const ALL: [Phase; 4] = [
        Phase::Certificate,
        Phase::Autostart,
        Phase::Shortcut,
        Phase::DiscordAutostart,
    ];
}

/// Where a [`Phase`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhaseState {
    Started,
    Done,
    /// Nothing to do (no channel chosen, or no shortcut on this OS).
    Skipped,
    /// The step failed with this error; the install stops here.
    Failed(String),
}

/// [`install_with`], telling `on` when each [`Phase`] starts and ends (for a progress view).
pub fn install_with_progress(
    env: &Env,
    sys: &dyn System,
    channel: Option<Channel>,
    on: &mut dyn FnMut(Phase, PhaseState),
) -> Result<InstallReport> {
    let target = channel.map(|channel| Target {
        channel,
        root: None,
    });
    install_target_with_progress(env, sys, target.as_ref(), on)
}

/// [`install_with_progress`] for one exact install: a [`Target`] with a folder gets the shortcut
/// that starts that folder, not the one of the channel's first install.
pub fn install_target_with_progress(
    env: &Env,
    sys: &dyn System,
    target: Option<&Target>,
    on: &mut dyn FnMut(Phase, PhaseState),
) -> Result<InstallReport> {
    fn step<T>(
        on: &mut dyn FnMut(Phase, PhaseState),
        phase: Phase,
        f: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        on(phase, PhaseState::Started);
        match f() {
            Ok(v) => {
                on(phase, PhaseState::Done);
                Ok(v)
            }
            Err(e) => {
                on(phase, PhaseState::Failed(format!("{e:#}")));
                Err(e)
            }
        }
    }
    let log = InstallLog::in_dir(&env.data_dir);
    let before = log.read()?.len();
    let ca_pem = step(on, Phase::Certificate, || ensure_ca(env, sys, &log))?;
    if env.portable {
        install_autostart(env, sys, &log)?; // logs the skip, writes nothing
        on(Phase::Autostart, PhaseState::Skipped);
    } else if !step(on, Phase::Autostart, || install_autostart(env, sys, &log))? {
        on(Phase::Autostart, PhaseState::Skipped);
    }
    let shortcut = match target {
        Some(_) if env.portable => {
            env.skip_host_write("shortcuts (Start menu, desktop, .desktop entries)");
            on(Phase::Shortcut, PhaseState::Skipped);
            Outcome::Unsupported(env.os)
        }
        Some(t) => {
            let o = step(on, Phase::Shortcut, || {
                install_target_shortcut(env, sys, &log, t)
            })?;
            if matches!(o, Outcome::Unsupported(_)) {
                on(Phase::Shortcut, PhaseState::Skipped);
            }
            o
        }
        None => {
            on(Phase::Shortcut, PhaseState::Skipped);
            Outcome::NotRequested
        }
    };
    // The chosen install, opened at sign-in instead of Discord's own Run value. On by default; the
    // user's "off" (the Settings switch, `--no-discord-autostart`) is kept and respected.
    let discord_autostart = match target {
        Some(t)
            if env.os == Os::Windows
                && !env.portable
                && !crate::discord_autostart::opted_out(env) =>
        {
            Some(step(on, Phase::DiscordAutostart, || {
                crate::discord_autostart::enable(env, sys, &log, t)
            })?)
        }
        _ => {
            on(Phase::DiscordAutostart, PhaseState::Skipped);
            None
        }
    };
    let entries = log.read()?;
    Ok(InstallReport {
        ca_pem,
        added: entries.len() - before,
        shortcut,
        discord_autostart,
        log: entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Step;
    use crate::system::{
        Os,
        fake::{FakeSystem, env},
    };

    fn run(os: Os) -> (tempfile::TempDir, Env, FakeSystem, InstallReport) {
        let t = tempfile::tempdir().unwrap();
        let e = env(os, t.path());
        let sys = FakeSystem::default();
        let r = install(&e, &sys).unwrap();
        (t, e, sys, r)
    }

    #[test]
    fn linux_writes_unit_and_logs_every_step() {
        let (_t, e, sys, r) = run(Os::Linux);
        assert!(e.data_dir.join("ca.pem").is_file() && e.data_dir.join("ca.key").is_file());
        let unit =
            std::fs::read_to_string(e.config_home.join("systemd/user/phoecord.service")).unwrap();
        assert!(unit.contains("phoecord\" run"));
        assert_eq!(
            sys.calls(),
            vec![
                format!("trust_ca {}", e.data_dir.join("ca.pem").display()),
                "systemd_enable phoecord.service".to_string()
            ]
        );
        let steps: Vec<_> = r.log.iter().map(|e| &e.step).collect();
        assert!(steps.contains(&&Step::SystemdUnit {
            unit: "phoecord.service".into()
        }));
        assert!(steps.iter().any(|s| matches!(s, Step::CaTrusted { .. })));
        // Folders the installer made are logged, outermost first.
        let first = steps
            .iter()
            .position(|s| matches!(s, Step::Dir { .. }))
            .unwrap();
        assert_eq!(first, 0);
    }

    #[test]
    fn windows_sets_run_key() {
        let (_t, e, sys, _r) = run(Os::Windows);
        let want = format!("run_key_set PhoeCord \"{}\" run", e.proxy_exe.display());
        assert!(sys.calls().contains(&want), "{:?}", sys.calls());
    }

    #[test]
    fn macos_writes_plist_and_loads_it() {
        let (_t, e, sys, _r) = run(Os::MacOs);
        let plist = crate::autostart::plist_path(&e);
        let text = std::fs::read_to_string(&plist).unwrap();
        assert!(text.contains("dev.phoecord.proxy") && text.contains("<string>run</string>"));
        assert!(
            sys.calls()
                .contains(&format!("launchctl_load {}", plist.display()))
        );
    }

    #[test]
    fn second_run_changes_nothing() {
        for os in [Os::Windows, Os::MacOs, Os::Linux] {
            let (_t, e, sys, first) = run(os);
            let calls = sys.calls().len();
            let again = install(&e, &sys).unwrap();
            assert_eq!(again.added, 0, "{os:?}");
            assert_eq!(again.log, first.log, "{os:?}");
            // macOS reloads its LaunchAgent so the proxy that runs is this build's; nothing else repeats.
            let extra = if os == Os::MacOs { 2 } else { 0 };
            assert_eq!(
                sys.calls().len(),
                calls + extra,
                "{os:?}: no system call repeated"
            );
        }
    }

    #[test]
    fn a_linux_without_systemd_is_set_up_without_autostart() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Linux, t.path());
        let sys = FakeSystem::default();
        *sys.no_systemd.borrow_mut() = true;
        let mut seen = Vec::new();
        let r = install_with_progress(&e, &sys, None, &mut |p, s| seen.push((p, s))).unwrap();
        assert!(seen.contains(&(Phase::Autostart, PhaseState::Skipped)));
        assert!(
            seen.contains(&(Phase::Shortcut, PhaseState::Skipped)),
            "went on"
        );
        assert!(
            !r.log
                .iter()
                .any(|e| matches!(e.step, Step::SystemdUnit { .. }))
        );
        // Any other failure still stops the setup.
        let t = tempfile::tempdir().unwrap();
        let sys = FakeSystem::default();
        *sys.fail_on.borrow_mut() = Some("systemd_enable".into());
        assert!(install(&env(Os::Linux, t.path()), &sys).is_err());
    }

    #[test]
    fn linux_repeat_runs_a_moved_phoecord_and_a_deleted_unit() {
        let again = [
            "systemd_enable phoecord.service".to_string(),
            "systemd_restart phoecord.service".to_string(),
        ];
        let (_t, mut e, sys, first) = run(Os::Linux);
        let before = sys.calls().len();
        e.proxy_exe = e.home.join("moved/phoecord");
        let r = install(&e, &sys).unwrap();
        assert_eq!(sys.calls()[before..], again);
        assert_eq!(r.log, first.log);
        std::fs::remove_file(crate::autostart::unit_path(&e)).unwrap();
        let before = sys.calls().len();
        install(&e, &sys).unwrap();
        assert_eq!(sys.calls()[before..], again);
    }

    #[test]
    fn macos_repeat_reloads_the_launch_agent_unload_first() {
        let (_t, e, sys, _r) = run(Os::MacOs);
        let plist = crate::autostart::plist_path(&e);
        let before = sys.calls().len();
        install(&e, &sys).unwrap();
        let calls = sys.calls();
        assert_eq!(
            calls[before..],
            [
                format!("launchctl_unload {}", plist.display()),
                format!("launchctl_load {}", plist.display())
            ]
        );
    }

    #[test]
    fn existing_ca_is_not_claimed_by_the_log() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Linux, t.path());
        phoecord_proxy::ca::Authority::load_or_create(&e.data_dir).unwrap();
        let r = install(&e, &FakeSystem::default()).unwrap();
        assert!(!r.log.iter().any(|e| matches!(&e.step, Step::File { path } if path.ends_with("ca.pem") || path.ends_with("ca.key"))));
    }

    #[test]
    fn progress_reports_every_phase_in_order() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Linux, t.path());
        let mut seen = Vec::new();
        install_with_progress(&e, &FakeSystem::default(), None, &mut |p, s| {
            seen.push((p, s))
        })
        .unwrap();
        assert_eq!(
            seen,
            vec![
                (Phase::Certificate, PhaseState::Started),
                (Phase::Certificate, PhaseState::Done),
                (Phase::Autostart, PhaseState::Started),
                (Phase::Autostart, PhaseState::Done),
                (Phase::Shortcut, PhaseState::Skipped),
                (Phase::DiscordAutostart, PhaseState::Skipped),
            ]
        );
    }

    #[test]
    fn progress_reports_the_failing_phase() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Linux, t.path());
        let sys = FakeSystem::default();
        *sys.fail_on.borrow_mut() = Some("trust_ca".into());
        let mut last = None;
        assert!(install_with_progress(&e, &sys, None, &mut |p, s| last = Some((p, s))).is_err());
        assert!(matches!(
            last,
            Some((Phase::Certificate, PhaseState::Failed(_)))
        ));
    }

    #[test]
    fn failed_trust_leaves_no_false_log_line() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Linux, t.path());
        let sys = FakeSystem::default();
        *sys.fail_on.borrow_mut() = Some("trust_ca".into());
        assert!(install(&e, &sys).is_err());
        let log = InstallLog::in_dir(&e.data_dir).read().unwrap();
        assert!(!log.iter().any(|e| matches!(e.step, Step::CaTrusted { .. })));
        assert!(log.iter().any(|e| matches!(e.step, Step::File { .. })));
    }

    /// Portable mode (`Env::portable`, injected here): nothing but the CA step reaches the PC.
    /// The CA is M3's (the trust is made and removed by the launch there).
    mod portable {
        use super::*;
        use crate::discord_autostart as da;
        use crate::early_access;
        use crate::shortcut::Target;

        fn portable_env(os: Os) -> (tempfile::TempDir, Env, FakeSystem, InstallLog) {
            let t = tempfile::tempdir().unwrap();
            let mut e = env(os, t.path());
            e.portable = true;
            let log = InstallLog::in_dir(&e.data_dir);
            (t, e, FakeSystem::default(), log)
        }

        fn only_trust(sys: &FakeSystem) -> bool {
            sys.calls().iter().all(|c| c.starts_with("trust_ca"))
        }

        #[test]
        fn setup_registers_no_autostart_and_no_shortcut() {
            for os in [Os::Windows, Os::MacOs, Os::Linux] {
                let (_t, e, sys, _log) = portable_env(os);
                let target = Target {
                    channel: crate::Channel::Phoenix,
                    root: None,
                };
                let mut phases = Vec::new();
                let r = install_target_with_progress(&e, &sys, Some(&target), &mut |p, s| {
                    phases.push((p, s))
                })
                .unwrap();
                assert!(only_trust(&sys), "{os:?}: {:?}", sys.calls());
                assert!(sys.run_values.borrow().is_empty());
                assert!(r.discord_autostart.is_none());
                assert!(!matches!(r.shortcut, Outcome::Created { .. }));
                assert!(!crate::autostart::is_installed(&e), "{os:?}");
                assert!(!e.start_menu.exists() && !e.applications_dir.exists());
                assert!(phases.contains(&(Phase::Autostart, PhaseState::Skipped)));
                assert!(phases.contains(&(Phase::Shortcut, PhaseState::Skipped)));
            }
        }

        #[test]
        fn discord_autostart_is_not_touched() {
            let (_t, e, sys, log) = portable_env(Os::Windows);
            let target = Target {
                channel: crate::Channel::Phoenix,
                root: None,
            };
            sys.run_values
                .borrow_mut()
                .push(("Discord".into(), "C:/Discord/Update.exe".into()));
            assert_eq!(
                da::enable(&e, &sys, &log, &target).unwrap(),
                da::Outcome::Portable
            );
            assert!(da::enforce(&e, &sys).unwrap().is_empty());
            da::disable(&e, &sys, &log).unwrap();
            assert!(sys.calls().is_empty(), "{:?}", sys.calls());
            assert_eq!(sys.run_values.borrow().len(), 1);
            assert!(!e.data_dir.join(da::OPT_OUT_FILE).exists());
        }

        #[test]
        fn no_shortcut_of_any_kind() {
            let (t, e, sys, log) = portable_env(Os::Windows);
            let desktop = t.path().join("Desktop");
            std::fs::create_dir_all(&desktop).unwrap();
            let target = Target {
                channel: crate::Channel::Phoenix,
                root: None,
            };
            assert!(matches!(
                crate::shortcut::install_target_shortcut(&e, &sys, &log, &target).unwrap(),
                Outcome::Unsupported(_)
            ));
            assert!(
                early_access::ensure_shortcuts(&e, &sys, Some(&desktop), Some(t.path()))
                    .unwrap()
                    .is_empty()
            );
            assert!(
                crate::phoenix_release::create_shortcuts(&e, &sys, Some(&desktop))
                    .unwrap()
                    .is_empty()
            );
            let (none, mut applied) = Default::default();
            assert!(
                early_access::repair_shortcut_icons(
                    &e,
                    &sys,
                    Some(&desktop),
                    &[],
                    &none,
                    false,
                    &mut applied
                )
                .is_empty()
            );
            let (_t2, linux, sys2, _) = portable_env(Os::Linux);
            assert!(
                early_access::linux_shortcuts(&linux, &[])
                    .unwrap()
                    .is_empty()
            );
            assert!(sys.calls().is_empty() && sys2.calls().is_empty());
            assert_eq!(std::fs::read_dir(&desktop).unwrap().count(), 0);
            assert!(!e.start_menu.exists() && !linux.applications_dir.exists());
        }

        #[test]
        fn the_real_system_refuses_what_a_guard_missed() {
            assert!(crate::system::host_write(true, "the Run key").is_err());
            assert!(crate::system::host_write(false, "the Run key").is_ok());
        }
    }
}
