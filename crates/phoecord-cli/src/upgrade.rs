//! PhoeCord's own updates (task 2.4.5): `phoecord upgrade`, `phoecord stop`, and the automatic
//! update: at the start of `phoecord run`, before `phoecord launch` starts the client, and every
//! [`update::RECHECK_EVERY`] (an hour) in a running `phoecord run` while no Discord uses it (owner,
//! 2026-12-11). The logic is `phoecord_installer::update`; this file only prints.

use crate::tf;
use anyhow::Result;
use phoecord_i18n::Localizer;
use phoecord_installer::system::{Env, RealSystem};
use phoecord_installer::update::{self, Checked, HttpFetch, LaunchSkip, Relaunch, Updater, Who};
use phoecord_installer::update_splash;
use phoecord_proxy::config::{Config, Paths};
use std::path::PathBuf;

/// Set on the launch `phoecord resume-launch` starts after an install: it never installs again
/// (a setup that failed must not hold the user's click up a second time).
pub const ENV_RESUMED: &str = "PHOECORD_RESUMED";

/// The installer window, next to this binary.
pub(crate) fn window_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name(format!(
        "phoecord-installer{}",
        std::env::consts::EXE_SUFFIX
    ))
}

fn updater<'a>(paths: &Paths, fetch: &'a dyn update::Fetch) -> Updater<'a> {
    let exe = std::env::current_exe().unwrap_or_default();
    Updater::system(&paths.data, &exe, fetch)
}

fn auto_enabled(paths: &Paths) -> bool {
    Config::load(&paths.config).map_or(true, |c| update::auto_enabled(&c.extra))
}

fn autostart_installed() -> bool {
    Env::system()
        .ok()
        .as_ref()
        .is_some_and(phoecord_installer::autostart::is_installed)
}

/// Records an update that went in; one line about it. The window and Discord's toast tell the
/// user (and mark it shown).
fn say_applied(u: &Updater<'_>, l10n: &Localizer) {
    if let Ok(Some(a)) = u.settle() {
        println!(
            "{}",
            tf(
                l10n,
                "cli-upgrade-applied",
                &[("from", &a.from), ("to", &a.to)]
            )
        );
    }
}

/// Start of `phoecord run` (autostart): say what was updated, install a downloaded update, and
/// check for a new one in the background ([`watch_updates`]). `true`: an update is being
/// installed, exit now (the setup or launchd starts the new `phoecord run`).
pub fn at_run_start(paths: &Paths, l10n: &Localizer) -> bool {
    let fetch = HttpFetch;
    let u = updater(paths, &fetch);
    say_applied(&u, l10n);
    // A launch is putting it in. The setup ends this process and starts the new one; if it does
    // not come to that, this one serves as it is.
    let waited = u.being_applied();
    if waited {
        tracing::info!("another start is installing a PhoeCord update; waiting for it");
        u.wait_applied();
    }
    if !auto_enabled(paths) {
        return false;
    }
    let ready = if waited { Ok(None) } else { u.ready() };
    match ready {
        Ok(Some((p, file))) => {
            let actions = update::plan(
                &u.kind,
                &file,
                Who::Proxy,
                &window_exe(),
                autostart_installed(),
            );
            match actions.map(|a| (a, u.lock(&p))) {
                Some((_, None)) => tracing::info!("another start is installing the update"),
                Some((actions, Some(lock))) => {
                    println!(
                        "{}",
                        tf(l10n, "cli-upgrade-installing", &[("version", &p.version)])
                    );
                    let restart = || stop_all().map(|_| ());
                    let _ = u.begin_apply();
                    match update::execute(&actions, lock, &restart) {
                        Ok(_) => return true,
                        Err(e) => {
                            let why = format!("{e:#}");
                            let _ = u.record_error(&why);
                            eprintln!("{}", tf(l10n, "cli-upgrade-failed", &[("why", &why)]));
                        }
                    }
                }
                None => println!(
                    "{}",
                    tf(l10n, "cli-upgrade-use-window", &[("version", &p.version)])
                ),
            }
        }
        Ok(None) => {}
        Err(e) => tracing::warn!("update not applied: {e:#}"),
    }
    let paths = Paths {
        config: paths.config.clone(),
        data: paths.data.clone(),
    };
    std::thread::spawn(move || watch_updates(paths));
    false
}

/// The running `phoecord run`'s background check: now, then every [`update::RECHECK_EVERY`]
/// ([`Updater::check`] reaches GitHub at most once per [`update::CHECK_EVERY`]). A ready download is installed
/// when nobody uses this proxy ([`apply_while_idle`]).
fn watch_updates(paths: Paths) {
    loop {
        let fetch = HttpFetch;
        let u = updater(&paths, &fetch);
        match u.check(update::now(), false) {
            Ok(Checked::Ready(p)) => {
                tracing::info!("PhoeCord {} is downloaded", p.version);
                apply_while_idle(&paths, &u);
            }
            Ok(Checked::Manual { version, page }) => {
                tracing::info!("PhoeCord {version} is out: {page}")
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("update check: {e:#}"),
        }
        std::thread::sleep(std::time::Duration::from_secs(update::RECHECK_EVERY));
    }
}

/// Installs the ready download from the running proxy when no Discord uses it
/// ([`update::proxy_may_apply`]). On success this process exits: the setup stops it anyway, and
/// the setup (`/LAUNCHPROXY`) or launchd starts the new `phoecord run`.
fn apply_while_idle(paths: &Paths, u: &Updater<'_>) {
    let auto = auto_enabled(paths);
    let loaders = phoecord_proxy::ipc::loader_connections();
    if !update::proxy_may_apply(auto, loaders, false) {
        return;
    }
    // `ready` hashes the file again and skips a download that failed to install twice.
    let Ok(Some((p, file))) = u.ready() else {
        return;
    };
    if !update::proxy_may_apply(auto, loaders, update::discord_running()) {
        tracing::info!(
            "PhoeCord {} waits: Discord is running; it installs once Discord is closed",
            p.version
        );
        return;
    }
    let Some(actions) = update::plan(
        &u.kind,
        &file,
        Who::Proxy,
        &window_exe(),
        autostart_installed(),
    ) else {
        return;
    };
    let Some(lock) = u.lock(&p) else {
        return;
    };
    tracing::info!("installing PhoeCord {}: no Discord is running", p.version);
    let restart = || stop_all().map(|_| ());
    let _ = u.begin_apply();
    match update::execute(&actions, lock, &restart) {
        Ok(_) => std::process::exit(0),
        Err(e) => {
            let why = format!("{e:#}");
            let _ = u.record_error(&why);
            tracing::warn!("the update could not be installed: {why}");
        }
    }
}

/// Start of `phoecord launch` (the "Discord Phoenix (PhoeCord)" shortcut): a downloaded, verified
/// update is installed first when no Discord runs ([`update::apply_at_launch`]); the setup then
/// starts this launch again through the new build (`/LAUNCHCLIENT`, [`resume_launch`]). `env` is
/// what picked the client and must come back with it. `true`: the setup took over, exit now.
/// Any failure is logged and kept for the window, and the client starts with this build.
pub fn at_launch_start(paths: &Paths, l10n: &Localizer, env: Vec<(String, String)>) -> bool {
    let fetch = HttpFetch;
    let u = updater(paths, &fetch);
    say_applied(&u, l10n);
    if std::env::var_os(ENV_RESUMED).is_some() {
        return false;
    }
    if u.being_applied() {
        return leave_to_running_setup(paths, l10n, &u, env);
    }
    let auto = auto_enabled(paths);
    let ready = if auto {
        u.ready().unwrap_or_else(|e| {
            tracing::warn!("update not applied: {e:#}");
            None
        })
    } else {
        None
    };
    // Listing the processes takes a moment: only when there is something to install.
    let running = ready.is_some() && update::discord_running();
    let (p, file) = match (
        update::apply_at_launch(auto, ready.is_some(), running),
        ready,
    ) {
        (Ok(()), Some(r)) => r,
        (Err(LaunchSkip::ClientRunning), Some((p, _))) => {
            println!(
                "{}",
                tf(
                    l10n,
                    "cli-upgrade-later-client-running",
                    &[("version", &p.version)]
                )
            );
            return false;
        }
        _ => return false,
    };
    let Some(actions) = update::plan(
        &u.kind,
        &file,
        Who::Launch,
        &window_exe(),
        autostart_installed(),
    ) else {
        return false;
    };
    let Some(lock) = u.lock(&p) else {
        // Another start was faster.
        return u.being_applied() && leave_to_running_setup(paths, l10n, &u, env);
    };
    if !keep_this_launch(paths, env) {
        return false;
    }
    println!(
        "{}",
        tf(
            l10n,
            "cli-upgrade-installing-launch",
            &[("version", &p.version)]
        )
    );
    let restart = || stop_all().map(|_| ());
    let _ = u.begin_apply();
    // A window that says so while the setup runs: it closes when the client starts
    // ([`splash_done`]). Only a setup shows one (Windows); a failure to open it is only logged.
    if matches!(u.kind, update::Kind::Nsis)
        && let Err(e) = update_splash::start(
            &paths.data,
            &window_exe(),
            &p.version,
            l10n.language(),
            update::now(),
        )
    {
        tracing::warn!("no update splash: {e:#}");
    }
    match update::execute(&actions, lock, &restart) {
        Ok(_) => true,
        Err(e) => {
            let why = format!("{e:#}");
            let _ = u.record_error(&why);
            let _ = update::take_relaunch(&paths.data, update::now());
            update_splash::finish(
                &paths.data,
                update::now(),
                &update_splash::Outcome::Failed { why: why.clone() },
            );
            eprintln!("{}", tf(l10n, "cli-upgrade-failed", &[("why", &why)]));
            false
        }
    }
}

/// Keeps this launch for the setup to start again (`/LAUNCHCLIENT`). `false`: it cannot be kept.
fn keep_this_launch(paths: &Paths, env: Vec<(String, String)>) -> bool {
    let Some(args) = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string().ok())
        .collect::<Option<Vec<_>>>()
    else {
        tracing::warn!("update not applied at launch: an argument is not Unicode");
        return false;
    };
    let relaunch = Relaunch {
        args,
        env,
        at: update::now(),
    };
    if let Err(e) = update::save_relaunch(&paths.data, &relaunch) {
        tracing::warn!("update not applied at launch: {e:#}");
        return false;
    }
    true
}

/// A launch while the setup of an update runs (a second click, sign-in): a client started now would
/// lose PhoeCord when the setup replaces it. The setup starts this launch when it is done, also when
/// it ends this process on its way. If it does not, this process does, through the build that is
/// there then. `false`: the setup takes too long, start with this build.
fn leave_to_running_setup(
    paths: &Paths,
    l10n: &Localizer,
    u: &Updater<'_>,
    env: Vec<(String, String)>,
) -> bool {
    let version = u.state().pending.map(|p| p.version).unwrap_or_default();
    println!(
        "{}",
        tf(
            l10n,
            "cli-upgrade-installing-launch",
            &[("version", &version)]
        )
    );
    if !keep_this_launch(paths, env) {
        return false;
    }
    if u.wait_applied() {
        // Does nothing when the setup has started it already.
        return resume_launch(paths, l10n)
            .inspect_err(|e| tracing::warn!("the launch did not go on after the update: {e:#}"))
            .is_ok();
    }
    tracing::warn!("the PhoeCord update is still being installed; starting without it");
    update::take_relaunch(&paths.data, update::now()).is_none()
}

/// The client of `phoecord launch` is starting: closes the update splash, if one is up
/// ([`update_splash::finish`] does nothing otherwise).
pub fn splash_done(paths: &Paths) {
    update_splash::finish(&paths.data, update::now(), &update_splash::Outcome::Started);
}

/// After the client of `phoecord launch` is running: when the last look for a PhoeCord release is
/// an hour or more old ([`update::launch_check_due`]; the shortcut may be the only thing that
/// starts PhoeCord for hours), look now with a short budget ([`update::LaunchFetch`]), on a thread
/// of its own. Never before the client starts (2026-12-12: the check held Discord's window by up
/// to 5 s). A release found is downloaded and verified here and installed by the next launch
/// ([`at_launch_start`]) or `phoecord run`; a lookup that fails or times out is only logged.
pub fn spawn_launch_check(paths: &Paths) -> std::thread::JoinHandle<()> {
    let paths = Paths {
        config: paths.config.clone(),
        data: paths.data.clone(),
    };
    std::thread::spawn(move || {
        let fetch = HttpFetch;
        let u = updater(&paths, &fetch);
        if !update::launch_check_due(auto_enabled(&paths), &u.state(), update::now()) {
            return;
        }
        let began = std::time::Instant::now();
        let quick = update::LaunchFetch::new();
        let q = updater(&paths, &quick);
        match q.check(update::now(), false) {
            Ok(Checked::Ready(p)) => tracing::info!("PhoeCord {} is downloaded", p.version),
            Ok(Checked::Manual { version, page }) => {
                tracing::info!("PhoeCord {version} is out: {page}")
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("update check at launch: {e:#}"),
        }
        tracing::info!(
            "launch timing: update check after the client started: {} ms (off the start path)",
            began.elapsed().as_millis()
        );
    })
}

/// `phoecord resume-launch` (the setup's `/LAUNCHCLIENT`): start the launch that handed over to
/// the update, with its arguments and environment, through this (new) build. It never installs
/// an update itself ([`ENV_RESUMED`]).
pub fn resume_launch(paths: &Paths, l10n: &Localizer) -> Result<()> {
    let Some(r) = update::take_relaunch(&paths.data, update::now())
        .filter(|r| r.args.iter().any(|a| a == "launch"))
    else {
        println!("{}", l10n.t("cli-resume-launch-none"));
        return Ok(());
    };
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(&r.args).envs(r.env).env(ENV_RESUMED, "1");
    phoecord_proxy::process::hide_console(&mut cmd);
    cmd.spawn()?;
    Ok(())
}

/// `phoecord upgrade`: check now (ignoring the hourly limit) and download a newer release.
pub fn run(paths: &Paths, l10n: &Localizer) -> Result<()> {
    let fetch = HttpFetch;
    let u = updater(paths, &fetch);
    if let Some(a) = u.settle()? {
        println!(
            "{}",
            tf(
                l10n,
                "cli-upgrade-applied",
                &[("from", &a.from), ("to", &a.to)]
            )
        );
    }
    let current = update::current_version().to_string();
    match u.check(update::now(), true) {
        Ok(Checked::Portable) => println!("{}", l10n.t("cli-upgrade-portable")),
        Ok(Checked::UpToDate | Checked::NotDue) => {
            println!(
                "{}",
                tf(l10n, "cli-upgrade-up-to-date", &[("version", &current)])
            );
        }
        Ok(Checked::Ready(p)) => {
            println!(
                "{}",
                tf(l10n, "cli-upgrade-ready", &[("version", &p.version)])
            );
            if !auto_enabled(paths) {
                println!("{}", l10n.t("cli-upgrade-auto-off"));
            }
        }
        Ok(Checked::Manual { version, page }) => {
            println!(
                "{}",
                tf(
                    l10n,
                    "cli-upgrade-manual",
                    &[("version", &version), ("page", &page)]
                )
            );
        }
        Err(e) => {
            let key = if e.downcast_ref::<update::Refused>().is_some() {
                "cli-upgrade-refused"
            } else {
                "cli-upgrade-check-failed"
            };
            anyhow::bail!(tf(l10n, key, &[("why", &format!("{e:#}"))]))
        }
    }
    Ok(())
}

fn stop_all() -> Result<Vec<u32>> {
    let env = Env::system()?;
    phoecord_installer::uninstall::stop_proxies(&env, &RealSystem)
}

/// `phoecord stop`: stop the running proxies of this install (the Windows setup runs it before it
/// replaces files).
pub fn stop(l10n: &Localizer) -> Result<()> {
    let pids = stop_all()?;
    if pids.is_empty() {
        println!("{}", l10n.t("cli-stop-none"));
    }
    for pid in pids {
        println!(
            "{}",
            tf(l10n, "cli-uninstall-stopped", &[("pid", &pid.to_string())])
        );
    }
    Ok(())
}
