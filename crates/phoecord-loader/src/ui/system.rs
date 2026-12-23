//! What PhoeCord's settings pages ask of Windows (task 2.3.24): open a folder or a link, and
//! restart the client. Behind [`System`], so the pages' models are tested without either.
//!
//! **Restart.** Phoenix gets PhoeCord only when `phoecord launch` injects the loader (2.1.7), so
//! a process that merely starts its own exe again would come back without PhoeCord. The launcher
//! tells the loader where it is ([`ENV_LAUNCHER`]); [`Desktop`] starts it again with
//! `--after-exit <this process>` and ends the client. The new launch waits for the old process to
//! be gone, so Phoenix's single-instance check does not hand it back to the old one, and then
//! picks the transport from `config.toml` as every launch does. Options given to the first
//! launch on its command line (`--transport`, `--also-inject`) are not repeated. **Not run on
//! Phoenix** (2.5.1).

use crate::choice::{ENV_CACHE, ENV_LAUNCHER, ENV_MODE, ENV_SIGNATURES_HASH, Launched, Mode};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Why the client could not be restarted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestartError {
    /// This client was not started by a `phoecord launch` that said where it is.
    NoLauncher,
    /// The launcher did not start.
    Failed(String),
}

pub trait System {
    /// Shows `target`, a folder or an `https://` link, in the program Windows has for it.
    fn open(&self, target: &OsStr) -> Result<(), String>;
    /// Starts the client again with PhoeCord and ends this one. On success it does not return
    /// on the real system.
    fn restart_client(&self) -> Result<(), RestartError>;
}

/// The real one.
pub struct Desktop;

impl System for Desktop {
    fn open(&self, target: &OsStr) -> Result<(), String> {
        Command::new(opener()?)
            .arg(target)
            .spawn()
            .map(drop)
            .map_err(|e| e.to_string())
    }

    fn restart_client(&self) -> Result<(), RestartError> {
        let launcher = std::env::var_os(ENV_LAUNCHER)
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .ok_or(RestartError::NoLauncher)?;
        let mode = Launched::from_env().map(|l| l.mode);
        let mut command = relaunch(&launcher, std::process::id(), mode);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::{
                CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
            };
            command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        command
            .spawn()
            .map_err(|e| RestartError::Failed(e.to_string()))?;
        std::process::exit(0)
    }
}

/// The program that shows a folder or a link.
fn opener() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        // By full path: a bare "explorer" would be looked for beside the client's exe first.
        let windows = std::env::var_os("SystemRoot").ok_or("SystemRoot is not set")?;
        Ok(PathBuf::from(windows).join("explorer.exe"))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(PathBuf::from("/usr/bin/open"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Ok(PathBuf::from("xdg-open"))
    }
}

/// `phoecord launch --channel phoenix --after-exit <pid>`, without the variables the first launch
/// set for this client (its own in `proxy` mode include the proxy ones).
fn relaunch(launcher: &std::path::Path, pid: u32, mode: Option<Mode>) -> Command {
    let mut c = Command::new(launcher);
    c.args(["launch", "--channel", "phoenix", "--after-exit"])
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in [ENV_MODE, ENV_CACHE, ENV_SIGNATURES_HASH, ENV_LAUNCHER] {
        c.env_remove(name);
    }
    if mode == Some(Mode::Proxy) {
        for name in [
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
        ] {
            c.env_remove(name);
        }
    }
    c
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::cell::RefCell;

    /// Notes what it was asked; `restart` is its answer to a restart.
    pub struct Fake {
        pub opened: RefCell<Vec<String>>,
        pub restarts: RefCell<u32>,
        pub restart: Result<(), RestartError>,
    }

    impl Default for Fake {
        fn default() -> Fake {
            Fake {
                opened: RefCell::default(),
                restarts: RefCell::default(),
                restart: Ok(()),
            }
        }
    }

    impl System for Fake {
        fn open(&self, target: &OsStr) -> Result<(), String> {
            self.opened
                .borrow_mut()
                .push(target.to_string_lossy().into_owned());
            Ok(())
        }

        fn restart_client(&self) -> Result<(), RestartError> {
            *self.restarts.borrow_mut() += 1;
            self.restart.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_open_with_the_systems_own_opener() {
        let name = if cfg!(windows) {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        assert_eq!(opener().unwrap().file_name().unwrap(), name);
    }

    fn removed(c: &Command) -> Vec<String> {
        c.get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn the_relaunch_waits_for_this_client_and_drops_the_launch_variables() {
        let c = relaunch("phoecord.exe".as_ref(), 42, Some(Mode::InProcess));
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(
            args,
            ["launch", "--channel", "phoenix", "--after-exit", "42"]
        );
        let gone = removed(&c);
        assert!(gone.iter().any(|k| k == ENV_MODE));
        assert!(
            !gone.iter().any(|k| k.eq_ignore_ascii_case("https_proxy")),
            "in-process: a proxy variable is the user's own"
        );
        let c = relaunch("phoecord.exe".as_ref(), 42, Some(Mode::Proxy));
        for name in ["https_proxy", "all_proxy"] {
            assert!(
                removed(&c).iter().any(|k| k.eq_ignore_ascii_case(name)),
                "{name}"
            );
        }
    }
}
