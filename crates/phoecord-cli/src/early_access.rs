//! `run` and `launch`'s side of early-access Phoenix inside ordinary Stable Discord
//! (`phoecord_installer::early_access`): adopt PhoeCord's own install into `clients` once, keep
//! the "Discord Phoenix (PhoeCord)" shortcut for the early-access Phoenix, and start the early
//! access Phoenix when ordinary Discord is switched to it. Nothing of PhoeCord's is placed in
//! Discord's folder: PhoeCord loads through `phoecord launch` only.

use crate::tf;
use phoecord_i18n::Localizer;
use phoecord_installer::discover;
use phoecord_installer::early_access;
use phoecord_installer::log::{InstallLog, Step};
use phoecord_installer::system::{Env, RealSystem};
use phoecord_plugins::app_icon::Applied;
use phoecord_proxy::config::{Config, Paths};
use std::path::{Path, PathBuf};

/// Where Phoenix lives: `%LOCALAPPDATA%`, or `<root>\phoenix` in portable mode (never the PC's own
/// Discord or Phoenix).
fn local_app_data() -> Option<PathBuf> {
    phoecord_core::portable::phoenix_local_app_data().map(PathBuf::from)
}

/// Portable mode adopts nothing, looks for no Discord of the PC and makes no shortcut: `true`
/// (and `portable: skipped ...` said once in the log) when `portable`.
fn skip_in_portable(portable: bool) -> bool {
    if portable
        && let Some(line) = phoecord_core::portable::note_skipped(
            "early-access setup (adopting an install, Phoenix shortcuts)",
        )
    {
        tracing::info!("{line}");
    }
    portable
}

/// Once per start of `run`, `launch` or `setup` (Windows): moves PhoeCord's own Phoenix install
/// into `clients` the first time (saving the config), and, on a PC where PhoeCord is set up and
/// has an early-access Phoenix, makes sure the "Discord Phoenix (PhoeCord)" shortcut is there
/// (also when an earlier build removed or retargeted it). Returns the config to go on with when
/// it changed.
pub(crate) fn startup(paths: &Paths, cfg: &Config, l10n: &Localizer) -> Option<Config> {
    if skip_in_portable(phoecord_core::portable::current().is_some()) {
        return None;
    }
    if cfg!(target_os = "linux") {
        linux_startup(cfg);
        return None;
    }
    if !cfg!(windows) {
        return None;
    }
    let local = local_app_data()?;
    let mut changed = None;
    let mut clients = cfg.clients.clone();
    if early_access::adopt_phoecord_install(&local, &paths.data, &mut clients) {
        let mut moved = cfg.clone();
        moved.clients = clients;
        match moved.save(&paths.config) {
            Ok(()) => {
                let app = discover::phoenix_app_dir(&local);
                println!(
                    "{}",
                    tf(
                        l10n,
                        "cli-phoenix-install-adopted",
                        &[("path", &app.display().to_string())]
                    )
                );
                changed = Some(moved);
            }
            Err(e) => tracing::warn!("{}: {e:#}", paths.config.display()),
        }
    }
    let cfg = changed.as_ref().unwrap_or(cfg);
    let discord_dir = discover::early_access_dir(&local);
    if let Ok(env) = Env::system() {
        let log = InstallLog::in_dir(&env.data_dir);
        let set_up = log.read().is_ok_and(|e| {
            e.iter()
                .any(|e| matches!(e.step, Step::CaTrusted { .. } | Step::RunKey { .. }))
        });
        if set_up {
            if discover::early_access_in(&discord_dir).is_some() {
                shortcuts(&env, cfg);
            }
            shortcut_icons(&env, cfg);
        }
    }
    changed
}

/// Linux: on a PC where PhoeCord is set up (its install log has entries) and a Phoenix is found,
/// keeps the "Discord Phoenix (PhoeCord)" `.desktop` entries in `~/.local/share/applications`.
fn linux_startup(cfg: &Config) {
    let Ok(env) = Env::system() else { return };
    if !InstallLog::in_dir(&env.data_dir)
        .read()
        .is_ok_and(|e| !e.is_empty())
    {
        return;
    }
    let clients = discover::discover_with(&cfg.clients);
    match early_access::linux_shortcuts(&env, &clients) {
        Ok(files) if !files.is_empty() => tracing::info!("Phoenix entries: {files:?}"),
        Ok(_) => {}
        Err(e) => tracing::warn!("Phoenix .desktop entries: {e:#}"),
    }
}

/// Phoenix shortcuts of an earlier build get the client's icon and PhoeCord's AppUserModel ID, so
/// the running window's taskbar button shows Discord's icon, not a blank page. Only a shortcut
/// that lacks them is touched. With the AppIcon plugin on they get its icon, and the client's
/// again once it is off; what was applied is kept for the next start and for the loader, which
/// gives the window the same icon.
fn shortcut_icons(env: &Env, cfg: &Config) {
    let clients = discover::discover_with(&cfg.clients);
    let before = Applied::load(&env.data_dir);
    let mut applied = before.clone();
    applied.clients = crate::app_icon::icons(&env.data_dir, cfg, &clients);
    let files = early_access::repair_shortcut_icons(
        env,
        &RealSystem,
        early_access::desktop_dir_if_enabled(&cfg.extra).as_deref(),
        &clients,
        &applied.clients,
        !before.clients.is_empty(),
        &mut applied.shortcuts,
    );
    if !files.is_empty() {
        tracing::info!("Phoenix shortcuts got their icon: {files:?}");
    }
    if applied != before
        && let Err(e) = applied.save(&env.data_dir)
    {
        tracing::warn!("app icon: {e}");
    }
}

/// The "Discord Phoenix (PhoeCord)" shortcut for the early-access Phoenix, and a second one for
/// PhoeCord's own install when that is still listed.
fn shortcuts(env: &Env, cfg: &Config) {
    let clients = discover::discover_with(&cfg.clients);
    let own = clients
        .iter()
        .find(|c| discover::is_phoecord_install(c))
        .map(|c| c.root.clone());
    // #845: with the settings window's "Desktop shortcut" switched off, never put the desktop
    // one back, so deleting it by hand actually sticks instead of the next start recreating it.
    let desktop = early_access::desktop_dir_if_enabled(&cfg.extra);
    match early_access::ensure_shortcuts(env, &RealSystem, desktop.as_deref(), own.as_deref()) {
        Ok(files) if !files.is_empty() => {
            tracing::info!("Phoenix shortcuts for early access: {files:?}");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("Phoenix shortcuts: {e:#}"),
    }
}

/// The early-access Phoenix that a Stable launch stands for (`launcher_settings.toml` says
/// `distribution = "phoenix"`), said in the launch log. `None`: start Electron as always.
pub(crate) fn stable_runs_phoenix(
    client: &discover::Client,
    l10n: &Localizer,
) -> Option<discover::Client> {
    let phoenix = discover::switched_to_phoenix(client)?;
    let dir = client.root.parent().unwrap_or(Path::new(""));
    println!(
        "{}",
        tf(
            l10n,
            "cli-stable-is-phoenix",
            &[
                ("path", &dir.display().to_string()),
                ("version", phoenix.version.as_deref().unwrap_or("?")),
            ]
        )
    );
    Some(phoenix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_mode_skips_the_early_access_setup() {
        assert!(skip_in_portable(true));
        assert!(!skip_in_portable(false));
    }
}
