//! `phoecord dev record-fixtures --out <dir>` (task 2.1.10): a proxy with no plugins that saves one
//! decoded `<EVENT>.json` per wanted gateway event ([`phoecord_proxy::record`]), optionally
//! starting the client to record. `tests/fixtures/README.md` has the whole procedure.

use crate::{ChannelArg, tf};
use anyhow::{Context, Result, bail};
use phoecord_i18n::Localizer;
use phoecord_installer::Channel;
use phoecord_installer::launch::Occupant;
use phoecord_plugin_runtime::Chain;
use phoecord_proxy::config::{Config, Paths};
use phoecord_proxy::record::{InsideRepository, Recorder};
use phoecord_proxy::{Proxy, server};
use std::path::PathBuf;

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, value_name = "DIR")]
    out: PathBuf,
    #[arg(
        long,
        value_enum,
        conflicts_with = "command",
        hide_possible_values = true
    )]
    channel: Option<ChannelArg>,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    command: Vec<String>,
}

pub fn run(args: Args, paths: &Paths, l10n: &Localizer) -> Result<()> {
    tokio::runtime::Runtime::new()?.block_on(record(args, paths, l10n))
}

async fn record(args: Args, paths: &Paths, l10n: &Localizer) -> Result<()> {
    let mut cfg = Config::load_or_init(&paths.config)?;
    // The client's traffic stays as it is: no plugins, and Phoenix keeps its partial READY.
    cfg.phoenix.full_ready = false;
    let listen = cfg.listen.clone();
    // A proxy that already serves the port would take the client's traffic and record nothing.
    if phoecord_installer::launch::probe_proxy(&listen) != Occupant::Nobody {
        bail!(tf(l10n, "dev-record-err-port", &[("listen", &listen)]));
    }
    // The client is chosen before anything is written: a wrong choice must change nothing.
    let client = if args.channel.is_some() || !args.command.is_empty() {
        let clients = phoecord_installer::discover::discover_with(&cfg.clients);
        Some(phoecord_installer::launch::command(
            &args.command,
            args.channel.map(Channel::from),
            &clients,
            &listen,
        )?)
    } else {
        None
    };
    let recorder = Recorder::new(args.out).map_err(|e| match e.downcast::<InsideRepository>() {
        Ok(r) => anyhow::anyhow!(tf(
            l10n,
            "dev-record-err-in-repo",
            &[("path", &r.0.display().to_string())]
        )),
        Err(e) => e,
    })?;
    let dir = recorder.dir().display().to_string();
    let own_paths = Paths {
        config: paths.config.clone(),
        data: paths.data.clone(),
    };
    let ca_dir = crate::ca_dir(&own_paths)?;
    let proxy = Proxy::with_ca_dir(own_paths, cfg, Chain::new(Vec::new()), false, &ca_dir)?;
    if let Some(w) = crate::ca_warning(&proxy.ca.ca_pem_path, l10n) {
        eprintln!("{w}");
    }
    let listener = server::bind(&listen)
        .await
        .with_context(|| tf(l10n, "cli-err-listen", &[("listen", &listen)]))?;
    proxy.record_into(recorder);
    println!(
        "{}",
        tf(
            l10n,
            "dev-record-listening",
            &[("listen", &listen), ("path", &dir)]
        )
    );
    let server = tokio::spawn(server::serve(proxy.clone(), listener));
    if let Some(mut cmd) = client {
        cmd.spawn()
            .with_context(|| l10n.t("cli-err-start-discord"))?;
    }
    tokio::select! {
        r = server => r??,
        _ = crate::interrupted() => {}
    }
    println!("{}", tf(l10n, "dev-record-done", &[("path", &dir)]));
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::Cli;
    use clap::Parser;

    #[test]
    fn takes_a_folder_and_a_channel_or_a_command() {
        let ok = |line: &[&str]| {
            let mut args = vec!["phoecord", "dev", "record-fixtures"];
            args.extend(line);
            Cli::try_parse_from(args).is_ok()
        };
        assert!(ok(&["--out", "x"]));
        assert!(ok(&["--out", "x", "--channel", "phoenix"]));
        assert!(ok(&["--out", "x", "--", "chrome.exe", "--no-first-run"]));
        assert!(!ok(&[]), "the folder is required");
        assert!(!ok(&[
            "--out",
            "x",
            "--channel",
            "stable",
            "--",
            "chrome.exe"
        ]));
    }
}
