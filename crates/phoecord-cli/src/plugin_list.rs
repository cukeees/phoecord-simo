//! `phoecord plugins export <file>` and `phoecord plugins import <file> [--yes]`: the plugin list
//! file (`phoecord_installer::plugin_list`). Import shows what would change and asks first.

use anyhow::{Context, Result, bail};
use phoecord_catalog::store::Store;
use phoecord_i18n::{Args, Localizer};
use phoecord_installer::plugin_list::{self, KnownPlugin};
use phoecord_proxy::config::{Config, Paths};
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

fn tf(l: &Localizer, key: &str, vars: &[(&str, &str)]) -> String {
    let mut a = Args::new();
    for (k, v) in vars {
        a.set(*k, v.to_string());
    }
    l.t_args(key, &a)
}

/// Built-in plugins and installed packages with a readable manifest.
fn known(paths: &Paths, builtin: &[phoecord_core::plugin::Manifest]) -> Vec<KnownPlugin> {
    let mut out = plugin_list::known_of(builtin);
    let store = Store::new(&paths.data, &paths.config);
    let packages = store.list();
    out.extend(plugin_list::known_of(
        packages
            .iter()
            .filter_map(|p| p.manifest.as_ref().map(|m| &m.manifest)),
    ));
    out
}

pub fn export(
    paths: &Paths,
    l: &Localizer,
    builtin: &[phoecord_core::plugin::Manifest],
    file: &Path,
) -> Result<()> {
    let cfg = Config::load_or_init(&paths.config)?;
    let text = plugin_list::export(&cfg, &known(paths, builtin));
    let count = text.matches("\n[plugins.").count();
    std::fs::write(file, text).with_context(|| {
        tf(
            l,
            "cli-plist-write",
            &[("path", &file.display().to_string())],
        )
    })?;
    println!(
        "{}",
        tf(
            l,
            "cli-plist-exported",
            &[
                ("count", &count.to_string()),
                ("path", &file.display().to_string())
            ]
        )
    );
    Ok(())
}

pub fn import(
    paths: &Paths,
    l: &Localizer,
    builtin: &[phoecord_core::plugin::Manifest],
    file: &Path,
    yes: bool,
) -> Result<()> {
    let text = std::fs::read_to_string(file).with_context(|| {
        tf(
            l,
            "cli-plist-read",
            &[("path", &file.display().to_string())],
        )
    })?;
    let mut cfg = Config::load_or_init(&paths.config)?;
    let plan = plugin_list::plan(&text, &cfg, &known(paths, builtin))?;
    let t = |key: &str, vars: &[(&str, &str)]| tf(l, key, vars);
    for line in plugin_list::describe(&plan, &t) {
        println!("{line}");
    }
    if plan.is_empty() {
        return Ok(());
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("{}", l.t("cli-plist-needs-yes"));
        }
        print!("{} [y/N] ", l.t("cli-plist-confirm"));
        std::io::stdout().flush()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        if !matches!(
            line.trim().to_lowercase().as_str(),
            "y" | "yes" | "д" | "да" | "t" | "tak"
        ) {
            println!("{}", l.t("cli-plist-declined"));
            return Ok(());
        }
    }
    plugin_list::apply(&mut cfg, &plan)?;
    cfg.save(&paths.config)?;
    println!(
        "{}",
        tf(
            l,
            "cli-plist-done",
            &[("count", &plan.changes.len().to_string())]
        )
    );
    println!("{}", l.t("plist-restart"));
    Ok(())
}
