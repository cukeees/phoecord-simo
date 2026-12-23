//! Install step: start the proxy at login, the way each OS does it for one user (no admin rights).
//!
//! * Windows: a value in `HKCU\...\CurrentVersion\Run`.
//! * macOS: a LaunchAgent plist in `~/Library/LaunchAgents`.
//! * Linux: a systemd user unit in `$XDG_CONFIG_HOME/systemd/user`.

use crate::ca::create_dir_logged;
use crate::log::{InstallLog, Step};
use crate::system::{Env, Os, System};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub const RUN_KEY_NAME: &str = "PhoeCord";
pub const LAUNCH_AGENT_LABEL: &str = "dev.phoecord.proxy";
pub const SYSTEMD_UNIT: &str = "phoecord.service";

/// Where the LaunchAgent plist goes.
pub fn plist_path(env: &Env) -> PathBuf {
    env.home
        .join("Library/LaunchAgents")
        .join(format!("{LAUNCH_AGENT_LABEL}.plist"))
}

/// Where the systemd user unit goes.
pub fn unit_path(env: &Env) -> PathBuf {
    env.config_home.join("systemd/user").join(SYSTEMD_UNIT)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(crate) fn plist_text(exe: &Path) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key>\n\t<string>{LAUNCH_AGENT_LABEL}</string>\n\
         \t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t\t<string>run</string>\n\t</array>\n\
         \t<key>RunAtLoad</key>\n\t<true/>\n\
         \t<key>KeepAlive</key>\n\t<true/>\n\
         </dict>\n</plist>\n",
        xml_escape(&exe.display().to_string())
    )
}

pub(crate) fn unit_text(exe: &Path) -> String {
    format!(
        "[Unit]\nDescription=PhoeCord local proxy\n\n\
         [Service]\nExecStart=\"{}\" run\nRestart=on-failure\n\n\
         [Install]\nWantedBy=default.target\n",
        exe.display()
    )
}

/// Does the install log hold an autostart entry (Run key, LaunchAgent or systemd unit)? The
/// updater starts the proxy again after an update only then.
pub fn is_installed(env: &Env) -> bool {
    InstallLog::in_dir(&env.data_dir)
        .read()
        .is_ok_and(|entries| {
            entries.iter().any(|e| {
                matches!(
                    e.step,
                    Step::RunKey { .. } | Step::LaunchAgent { .. } | Step::SystemdUnit { .. }
                )
            })
        })
}

/// Write `text` to `path` and log the file if it did not exist before.
fn write_logged(log: &InstallLog, path: &Path, text: &str) -> Result<()> {
    let existed = path.exists();
    if let Some(dir) = path.parent() {
        create_dir_logged(log, dir)?;
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    if !existed {
        log.record(Step::File {
            path: path.to_path_buf(),
        })?;
    }
    Ok(())
}

/// Register autostart for `env.os`. Safe to repeat: files are rewritten, nothing is logged twice, and
/// the OS registration is only made the first time (Linux: also when the unit file changed or was
/// gone). `false` when there is none here: portable mode, or a Linux without systemd, where
/// `phoecord launch` starts the proxy.
pub fn install_autostart(env: &Env, sys: &dyn System, log: &InstallLog) -> Result<bool> {
    if env.skip_host_write("autostart (Run key, launch agent, systemd unit)") {
        return Ok(false);
    }
    match env.os {
        Os::Windows => {
            let value = format!("\"{}\" run", env.proxy_exe.display());
            let step = Step::RunKey {
                name: RUN_KEY_NAME.into(),
                value: value.clone(),
            };
            if !log.contains(&step)? {
                sys.run_key_set(RUN_KEY_NAME, &value)?;
                log.record(step)?;
            }
        }
        Os::MacOs => {
            let plist = plist_path(env);
            write_logged(log, &plist, &plist_text(&env.proxy_exe))?;
            let step = Step::LaunchAgent {
                label: LAUNCH_AGENT_LABEL.into(),
                plist: plist.clone(),
            };
            if !log.contains(&step)? {
                sys.launchctl_load(&plist)?;
                log.record(step)?;
            } else {
                // Repair, or a new PhoeCord.app over an old one: launchd keeps running the program
                // it loaded first (an old build, or one at a path that is gone), whatever the
                // rewritten plist says. Unload and load it again so the proxy that runs is this
                // build's. A failed unload (it was not loaded) is no reason to stop.
                let _ = sys.launchctl_unload(&plist);
                sys.launchctl_load(&plist)?;
            }
        }
        Os::Linux => {
            let (path, text) = (unit_path(env), unit_text(&env.proxy_exe));
            let same = std::fs::read_to_string(&path).is_ok_and(|old| old == text);
            write_logged(log, &path, &text)?;
            let step = Step::SystemdUnit {
                unit: SYSTEMD_UNIT.into(),
            };
            let known = log.contains(&step)?;
            if known && same {
                return Ok(true);
            }
            match sys.systemd_enable(SYSTEMD_UNIT) {
                Err(e) if no_program(&e) => {
                    tracing::warn!("no autostart: this system has no systemd ({e:#})");
                    return Ok(false);
                }
                other => other?,
            }
            if known {
                // `enable --now` leaves a unit that runs alone, whatever its file says now.
                sys.systemd_restart(SYSTEMD_UNIT)?;
            } else {
                log.record(step)?;
            }
        }
    }
    Ok(true)
}

/// Whether `e` is that the program to run does not exist.
fn no_program(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}
