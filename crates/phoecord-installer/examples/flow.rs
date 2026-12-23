//! `phoecord_installer::flow` from the command line, for the "Flow" workflow
//! (`scripts/package/flow-check.ps1`): `install`, `uninstall`, `status` or `size`.

use phoecord_installer::flow;

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("install") => flow::install(&|p| println!("{p} %"))?,
        Some("uninstall") => match flow::remove()? {
            Some(folder) => println!("removed {}", folder.display()),
            None => println!("nothing to remove"),
        },
        Some("size") => {
            println!("{}", flow::package_size().unwrap_or(0));
            return Ok(());
        }
        Some("status") => {}
        _ => anyhow::bail!("usage: flow install|uninstall|status|size"),
    }
    println!(
        "installed: {}, outdated: {}, missing: {}",
        flow::installed().as_deref().unwrap_or("no"),
        flow::outdated(),
        flow::missing().as_deref().unwrap_or("nothing")
    );
    Ok(())
}
