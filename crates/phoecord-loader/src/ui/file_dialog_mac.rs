//! The open and save dialogs and message boxes of PhoeCord's settings section on macOS (P.89): the
//! system's own, asked for through `osascript` (AppleScript's `choose file`, `choose file name`
//! and `display dialog`), so the loader links no AppKit. Each call blocks until the user answers,
//! so call them on a thread of PhoeCord's, never the client's UI thread. A dialog that cannot be
//! shown (no `osascript`) is `None`, as a cancel.

use std::path::PathBuf;
use std::process::Command;

/// What a dialog offers: a name and its patterns, such as `("CSS theme", "*.css")`.
pub type Kind<'a> = (&'a str, &'a str);

/// `text` as an AppleScript string literal.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The file extension a pattern like `*.css` names; `None` for `*.*` and anything else.
fn extension_of(patterns: &str) -> Option<&str> {
    let ext = patterns
        .split([';', ',', ' '])
        .find_map(|p| p.strip_prefix("*."))?;
    (!ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())).then_some(ext)
}

/// The AppleScript of an open dialog.
fn open_script(title: &str, (_, patterns): Kind<'_>) -> String {
    let of_type = extension_of(patterns)
        .map(|e| format!(" of type {{{}}}", quoted(e)))
        .unwrap_or_default();
    format!(
        "POSIX path of (choose file with prompt {}{of_type})",
        quoted(title)
    )
}

/// The AppleScript of an open dialog for several files, printed one a line.
fn open_many_script(title: &str) -> String {
    format!(
        "set out to \"\"\n\
         repeat with f in (choose file with prompt {} with multiple selections allowed)\n\
         set out to out & POSIX path of f & linefeed\n\
         end repeat\n\
         out",
        quoted(title)
    )
}

/// The AppleScript of a save dialog offering `name`.
fn save_script(title: &str, name: &str) -> String {
    format!(
        "POSIX path of (choose file name with prompt {} default name {})",
        quoted(title),
        quoted(name)
    )
}

/// Runs `script`; what it printed (without the line end), `None` on cancel or when it cannot run.
fn run(script: &str) -> Option<String> {
    let out = Command::new("osascript")
        .args(["-e", script])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.trim_end_matches(['\n', '\r']);
    (!text.is_empty()).then(|| text.to_owned())
}

/// The existing file the user picks, `None` on cancel.
pub fn open(title: &str, kind: Kind<'_>) -> Option<PathBuf> {
    run(&open_script(title, kind)).map(PathBuf::from)
}

/// The existing files the user picks, none on cancel; of any kind.
pub fn open_many(title: &str, _kind: Kind<'_>) -> Vec<PathBuf> {
    let printed = run(&open_many_script(title)).unwrap_or_default();
    printed.lines().map(PathBuf::from).collect()
}

/// Where the user wants a new file, offering `name`; `extension` (without the dot) is added to a
/// name typed without one. The system asks before an existing file is picked. `None` on cancel.
pub fn save(_title: &str, _kind: Kind<'_>, name: &str, extension: &str) -> Option<PathBuf> {
    let path = PathBuf::from(run(&save_script(_title, name))?);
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

/// A message, with an OK button.
pub fn tell(title: &str, body: &str) {
    let _ = run(&format!(
        "display dialog {} with title {} buttons {{\"OK\"}} default button \"OK\"",
        quoted(body),
        quoted(title)
    ));
}

/// Yes or no; `false` when no box can be shown. "No" is the default button.
pub fn ask(title: &str, body: &str) -> bool {
    run(&format!(
        "display dialog {} with title {} buttons {{\"No\", \"Yes\"}} default button \"No\" \
         cancel button \"No\"",
        quoted(body),
        quoted(title)
    ))
    .is_some_and(|answer| answer.contains("button returned:Yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_quoted_for_applescript() {
        assert_eq!(quoted(r#"a "b" \ c"#), r#""a \"b\" \\ c""#);
        assert_eq!(quoted("x\ny"), "\"x\\ny\"");
    }

    #[test]
    fn an_extension_comes_from_a_plain_pattern_only() {
        assert_eq!(extension_of("*.css"), Some("css"));
        assert_eq!(extension_of("*.*"), None);
        assert_eq!(extension_of("*.png;*.jpg"), Some("png"));
        assert_eq!(extension_of(""), None);
    }

    #[test]
    fn the_scripts_name_the_prompt_and_the_type() {
        assert_eq!(
            open_script("Pick \"one\"", ("CSS", "*.css")),
            "POSIX path of (choose file with prompt \"Pick \\\"one\\\"\" of type {\"css\"})"
        );
        assert_eq!(
            open_script("Pick", ("All", "*.*")),
            "POSIX path of (choose file with prompt \"Pick\")"
        );
        assert!(
            open_many_script("Pick")
                .contains("(choose file with prompt \"Pick\" with multiple selections allowed)\n")
        );
        assert!(save_script("Save", "backup.toml").contains("default name \"backup.toml\""));
    }

    #[test]
    fn a_saved_name_gets_its_extension_once() {
        assert_eq!(
            with_extension(PathBuf::from("/Users/u/backup"), "toml"),
            PathBuf::from("/Users/u/backup.toml")
        );
        assert_eq!(
            with_extension(PathBuf::from("/Users/u/backup.toml"), "toml"),
            PathBuf::from("/Users/u/backup.toml")
        );
    }
}
