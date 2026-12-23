//! The open and save dialogs of PhoeCord's settings section on Linux (task 3.4.4): the desktop's
//! own, through `zenity` (GNOME and most others) or else `kdialog` (KDE). Both block until the
//! user answers, so call them on a thread of PhoeCord's, never the client's UI thread. Without
//! either program a dialog is `None`, as a cancel, and says so once in `loader.log`.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a dialog offers: a name and its patterns, such as `("CSS theme", "*.css")`.
pub type Kind<'a> = (&'a str, &'a str);

/// The existing file the user picks, `None` on cancel.
pub fn open(title: &str, kind: Kind<'_>) -> Option<PathBuf> {
    run(&zenity(title, kind, None), &kdialog(title, kind, None))
        .into_iter()
        .next()
}

/// The existing files the user picks, none on cancel.
pub fn open_many(title: &str, kind: Kind<'_>) -> Vec<PathBuf> {
    let (first, second) = many(title, kind);
    run(&first, &second)
}

/// `zenity`'s and `kdialog`'s arguments for several files, printed one a line.
fn many(title: &str, kind: Kind<'_>) -> (Vec<String>, Vec<String>) {
    let mut first = zenity(title, kind, None);
    first.extend(["--multiple".into(), "--separator=\n".into()]);
    let mut second = kdialog(title, kind, None);
    second.extend(["--multiple".into(), "--separate-output".into()]);
    (first, second)
}

/// Where the user wants a new file, offering `name`; `extension` (without the dot) is added to a
/// name typed without one. `None` on cancel.
pub fn save(title: &str, kind: Kind<'_>, name: &str, extension: &str) -> Option<PathBuf> {
    let path = run(
        &zenity(title, kind, Some(name)),
        &kdialog(title, kind, Some(name)),
    )
    .into_iter()
    .next()?;
    Some(with_extension(path, extension))
}

/// `path` with `.extension` added when its name has none.
fn with_extension(path: PathBuf, extension: &str) -> PathBuf {
    if path.extension().is_some() || extension.is_empty() {
        path
    } else {
        let mut name = path.into_os_string();
        name.push(".");
        name.push(extension);
        PathBuf::from(name)
    }
}

/// `zenity`'s arguments: a file selection, with `name` a save one.
fn zenity(title: &str, (kind, patterns): Kind<'_>, name: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "zenity".to_string(),
        "--file-selection".into(),
        format!("--title={title}"),
        format!("--file-filter={kind} | {patterns}"),
    ];
    if let Some(name) = name {
        args.push("--save".into());
        args.push("--confirm-overwrite".into());
        args.push(format!("--filename={name}"));
    }
    args
}

/// `kdialog`'s arguments.
fn kdialog(title: &str, (kind, patterns): Kind<'_>, name: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "kdialog".to_string(),
        "--title".into(),
        title.into(),
        if name.is_some() {
            "--getsavefilename".into()
        } else {
            "--getopenfilename".into()
        },
        name.unwrap_or(".").into(),
        format!("{patterns}|{kind}"),
    ];
    args.shrink_to_fit();
    args
}

static NONE_SAID: AtomicBool = AtomicBool::new(false);

/// The paths the first program that runs prints, one a line; none on cancel or when neither runs.
fn run(first: &[String], second: &[String]) -> Vec<PathBuf> {
    for args in [first, second] {
        match Command::new(&args[0]).args(&args[1..]).output() {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
                return lines.map(PathBuf::from).collect();
            }
            // Ran, and the user cancelled.
            Ok(_) => return Vec::new(),
            Err(_) => continue,
        }
    }
    if !NONE_SAID.swap(true, Ordering::Relaxed) {
        crate::log::Logger::from_env()
            .log("file dialog: neither zenity nor kdialog runs; install one to pick files");
    }
    Vec::new()
}

/// A message, with an OK button.
pub fn tell(title: &str, body: &str) {
    let _ = Command::new("zenity")
        .args([
            "--info",
            &format!("--title={title}"),
            &format!("--text={body}"),
        ])
        .status()
        .or_else(|_| {
            Command::new("kdialog")
                .args(["--title", title, "--msgbox", body])
                .status()
        });
}

/// Yes or no; `false` when no box can be shown.
pub fn ask(title: &str, body: &str) -> bool {
    Command::new("zenity")
        .args([
            "--question",
            "--default-cancel",
            &format!("--title={title}"),
            &format!("--text={body}"),
        ])
        .status()
        .or_else(|_| {
            Command::new("kdialog")
                .args(["--title", title, "--warningyesno", body])
                .status()
        })
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_name_gets_its_extension_once() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(
            with_extension(p("/home/u/backup"), "toml"),
            p("/home/u/backup.toml")
        );
        assert_eq!(
            with_extension(p("/home/u/b.toml"), "toml"),
            p("/home/u/b.toml")
        );
    }

    #[test]
    fn the_dialogs_are_asked_for_by_kind() {
        let z = zenity("Pick", ("CSS", "*.css"), None);
        assert!(z.contains(&"--file-filter=CSS | *.css".to_string()));
        assert!(!z.contains(&"--save".to_string()));
        let k = kdialog("Save", ("Backup", "*.toml"), Some("b.toml"));
        assert_eq!(k[3], "--getsavefilename");
        assert_eq!(k[5], "*.toml|Backup");
        let (z, k) = many("Pick", ("All files", "*.*"));
        assert_eq!(z[z.len() - 2..], ["--multiple", "--separator=\n"]);
        assert_eq!(k[k.len() - 2..], ["--multiple", "--separate-output"]);
    }
}
