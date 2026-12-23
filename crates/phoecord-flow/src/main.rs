//! `phoecord-flow.exe`: the service itself (`service`, started by Windows), and the elevated steps
//! that install and remove it (`install <folder with the package>`, `uninstall`). Only Windows has it.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use phoecord_flow::{Exit, VERSION, package, setup, table, win};
    win::harden();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let root = win::root();
    let done = match (args.first().and_then(|a| a.to_str()), args.len(), root) {
        (Some("service"), 1, _) if win::service::dispatch() => Ok(()),
        (Some("install"), 2, Some(root)) => setup::install(
            &win::host::Windows,
            &root,
            std::path::Path::new(&args[1]),
            package::key(),
            VERSION,
            table::table(),
        ),
        (Some("uninstall"), 1, Some(root)) => setup::uninstall(&win::host::Windows, &root),
        _ => Err(Exit::Usage),
    };
    if let Err(e) = done {
        std::process::exit(e.code() as i32);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("PhoeCord Flow is not available on this system: it is for Windows.");
    std::process::exit(1);
}
