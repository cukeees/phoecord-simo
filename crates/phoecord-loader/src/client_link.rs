//! `Host::open_link_in_client` in the client's own process: a channel or message link is handed to
//! the client the way Windows hands it one, by starting the client's exe with `--url -- <link>`.
//! A second start gives its arguments to the running client (`app.port` in its data folder names
//! the listener), lets it take the foreground and ends; the running client opens the link on its
//! own UI thread, in the window used last, as a click on such a link does. Nothing of the client
//! is hooked, located or called. How it was read: `docs/re/notes/re-navigation-2026-12-22.md`.
//!
//! From inside the client the exe, the environment and with them the data folder are the running
//! client's own (Stable or Canary, portable or not), so the link reaches this client and no other.
//! A client that would not take it ([`blocked`]) is never started a second time: that start would
//! come up as a Discord of its own, without PhoeCord.
//!
//! Windows only: Linux and macOS hand links over in other ways, which were not read.
//! **Not run on Phoenix yet.**

use phoecord_core::client_link::ClientLink;
use phoecord_transport::client_link::{Asked, ClientLinkSink, on_screen};
use std::path::Path;

/// The client's own switches that keep a start by itself: a client started with one holds no
/// hand-off for later starts.
const ALONE: [&str; 6] = [
    "--multi-instance",
    "--logout",
    "--bench",
    "--account",
    "--parity",
    "--parity-specs",
];

/// The variable that does the same as `--multi-instance`; a second start inherits it.
const ALONE_VAR: &str = "DISCORD_DESKTOP_MULTI_INSTANCE";

/// The file in the client's data folder that says where it listens for later starts.
const HAND_OFF: &str = "app.port";

/// Why the client with these arguments and this data folder takes no link from a second start.
pub fn blocked<S: AsRef<str>>(
    args: impl IntoIterator<Item = S>,
    alone_var: bool,
    files: Option<&Path>,
) -> Option<&'static str> {
    if alone_var || args.into_iter().any(|a| ALONE.contains(&a.as_ref())) {
        return Some("this Discord was started to run beside others and takes no links");
    }
    if !files.is_some_and(|dir| dir.join(HAND_OFF).is_file()) {
        return Some("this Discord does not say where it takes links");
    }
    None
}

/// The arguments of the start that hands `link` over: what Discord registers for `discord://`.
pub fn arguments(link: &ClientLink) -> [String; 3] {
    ["--url".into(), "--".into(), link.app_url()]
}

/// Opens links in the client this runs in.
pub struct Here;

impl ClientLinkSink for Here {
    fn go(&self, plugin: &str, asked: Asked) -> Result<(), String> {
        if !cfg!(windows) {
            return Err("opening a link in the client works on Windows only".into());
        }
        let files = phoecord_transport::phoenix_store::data_dir_here();
        let args = std::env::args_os().map(|a| a.to_string_lossy().into_owned());
        let alone = std::env::var_os(ALONE_VAR).is_some();
        if let Some(why) = blocked(args.skip(1), alone, files.as_deref()) {
            return Err(why.into());
        }
        on_screen(files.as_deref(), &asked)?;
        start(plugin, &asked.link)
    }
}

/// How long the second start may take to hand the link over before the log says it did not.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);

/// Starts the client's exe with `link` on a thread of its own and says in the log how it ended.
/// The link itself is not logged.
fn start(plugin: &str, link: &ClientLink) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("the client's exe: {e}"))?;
    let mut command = std::process::Command::new(&exe);
    command.args(arguments(link));
    if let Some(folder) = exe.parent() {
        command.current_dir(folder);
    }
    let plugin = plugin.to_string();
    std::thread::Builder::new()
        .name("phoecord-client-link".into())
        .spawn(move || {
            let how = match command.spawn() {
                Ok(child) => ended(child),
                Err(e) => format!("not started ({e})"),
            };
            crate::log::Logger::from_env().log(&format!("client link: {plugin}: {how}"));
        })
        .map(drop)
        .map_err(|e| format!("no thread to open the link: {e}"))
}

/// How `child` ended, for the log.
fn ended(mut child: std::process::Child) -> String {
    let since = std::time::Instant::now();
    while since.elapsed() < PATIENCE {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return format!("handed over in {} ms", since.elapsed().as_millis());
            }
            Ok(Some(status)) => return format!("not handed over ({status})"),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(e) => return format!("not known how it ended ({e})"),
        }
    }
    format!(
        "the second start (process {}) did not end: a Discord without PhoeCord may be open",
        child.id()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: [&str; 0] = [];

    #[test]
    fn a_link_is_handed_over_as_windows_does_it() {
        let link = ClientLink::parse("https://discord.com/channels/@me/2/3").unwrap();
        assert_eq!(
            arguments(&link),
            ["--url", "--", "discord://-/channels/@me/2/3"]
        );
    }

    #[test]
    fn a_client_that_would_not_take_it_is_not_started_again() {
        let files = std::env::temp_dir().join(format!("phoecord-handoff-{}", std::process::id()));
        std::fs::create_dir_all(&files).unwrap();
        assert!(blocked(NONE, false, Some(&files)).is_some(), "no app.port");
        std::fs::write(files.join(HAND_OFF), "1").unwrap();
        assert_eq!(blocked(NONE, false, Some(&files)), None);
        let plain = ["--start-minimized", "--url", "--", "discord://-/"];
        assert_eq!(blocked(plain, false, Some(&files)), None);
        assert!(blocked(NONE, false, None).is_some());
        assert!(blocked(NONE, true, Some(&files)).is_some());
        for alone in ALONE {
            assert!(blocked([alone], false, Some(&files)).is_some(), "{alone}");
        }
        let _ = std::fs::remove_dir_all(&files);
    }
}
