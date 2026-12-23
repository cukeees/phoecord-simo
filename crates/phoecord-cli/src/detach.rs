//! No console window for `run` and `launch` (owner, 2026-12-08: "it must not be visible").
//!
//! `phoecord.exe` is a console program, so Windows opens a console window for it whenever it is
//! not started from a terminal: the "Discord Phoenix (PhoeCord)" shortcut, autostart (`run`), a
//! double click. Such a window has no other process on it. Then `run` and `launch` start
//! themselves again with the same arguments and no window ([`ENV`] marks the copy, so it never
//! does this twice), their output going to `<data>/phoecord.log`, and the first copy exits at
//! once: the window closes. Started from a terminal (another process shares the console) they
//! stay where they are, so their output is seen as before. The installer window and Phoenix's own
//! restart already start them without a console.

use std::path::Path;
#[cfg(any(windows, test))]
use std::path::PathBuf;

/// Set on the copy started without a window.
#[cfg(windows)]
pub const ENV: &str = "PHOECORD_DETACHED";
/// Where the copy without a window writes what it would have printed.
#[cfg(any(windows, test))]
pub const LOG: &str = "phoecord.log";

/// Whether this process should start again without a window: it has a console that no other
/// process uses, and it is not that copy already.
#[cfg(any(windows, test))]
pub fn wanted(console_processes: Option<u32>, already: bool) -> bool {
    !already && console_processes == Some(1)
}

/// Whether the copy's mark ([`ENV`]) still counts: a mark that is set but whose process sits on
/// a visible console was inherited (from the `phoecord launch` that started the setup that started
/// this) and not set by [`relaunch_hidden`], whose copy has a console without a window.
#[cfg(any(windows, test))]
pub fn already_hidden(marked: bool, console_visible: bool) -> bool {
    marked && !console_visible
}

/// The log file of the copy without a window.
#[cfg(any(windows, test))]
pub fn log_path(data: &Path) -> PathBuf {
    data.join(LOG)
}

/// The log, emptied and opened for appending: the proxy and `launch` may both write to it, and
/// without that the older one went on at its old place in the file the newer one had emptied (a
/// hole of zero bytes, and lines of one over the other's).
#[cfg(any(windows, test))]
fn open_log(file: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::create(file)?;
    std::fs::OpenOptions::new().append(true).open(file)
}

/// How many processes use this process's console (`None`: it has none, or Windows cannot say).
#[cfg(windows)]
fn console_processes() -> Option<u32> {
    let mut ids = [0u32; 4];
    // SAFETY: `ids` holds 4 ids, the count passed; the call writes at most that many.
    let n = unsafe {
        windows_sys::Win32::System::Console::GetConsoleProcessList(
            ids.as_mut_ptr(),
            ids.len() as u32,
        )
    };
    (n > 0).then_some(n)
}

/// Whether this process was opened by a double click: its console is its own (no other process
/// shares it).
#[cfg(windows)]
pub fn opened_by_double_click() -> bool {
    console_processes() == Some(1)
}

#[cfg(not(windows))]
pub fn opened_by_double_click() -> bool {
    false
}

/// Whether this is the copy without a window ([`relaunch_hidden`]), or was started by it the same
/// way: nobody sees what it prints. Not when the mark was only inherited into a terminal, which
/// may have no window of its own (Windows Terminal) but shares its console with the shell.
#[cfg(windows)]
pub fn is_hidden_copy() -> bool {
    hidden_copy(
        std::env::var_os(ENV).is_some(),
        console_visible(),
        console_processes(),
    )
}

#[cfg(not(windows))]
pub fn is_hidden_copy() -> bool {
    false
}

#[cfg(any(windows, test))]
fn hidden_copy(marked: bool, console_visible: bool, console_processes: Option<u32>) -> bool {
    already_hidden(marked, console_visible) && console_processes.is_none_or(|n| n == 1)
}

/// Whether this process's console has a window the user can see.
#[cfg(windows)]
fn console_visible() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    // SAFETY: both calls take no pointers; a null window is "no console window".
    unsafe {
        let w = GetConsoleWindow();
        !w.is_null() && IsWindowVisible(w) != 0
    }
}

/// Starts this program again without a window when [`wanted`], and then returns `true`: the
/// caller exits. Any failure leaves this process running in its window, as before.
#[cfg(windows)]
pub fn relaunch_hidden(data: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
    let already = already_hidden(std::env::var_os(ENV).is_some(), console_visible());
    if !wanted(console_processes(), already) {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let file = log_path(data);
    let Ok(out) = std::fs::create_dir_all(data).and_then(|()| open_log(&file)) else {
        return false;
    };
    let Ok(err) = out.try_clone() else {
        return false;
    };
    std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(ENV, "1")
        .env(crate::timing::ENV_T0, crate::timing::epoch_ms().to_string())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err)
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .is_ok()
}

#[cfg(not(windows))]
pub fn relaunch_hidden(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_copies_writing_one_log_do_not_break_it() {
        use std::io::Write;
        let t = tempfile::tempdir().unwrap();
        let file = log_path(t.path());
        let mut run = open_log(&file).unwrap();
        run.write_all(b"run: started, a long first line\n").unwrap();
        let mut launch = open_log(&file).unwrap();
        launch.write_all(b"launch\n").unwrap();
        run.write_all(b"run: again\n").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"launch\nrun: again\n");
    }

    #[test]
    fn only_a_window_of_its_own_is_left() {
        assert!(wanted(Some(1), false), "shortcut, autostart, double click");
        assert!(!wanted(Some(2), false), "a terminal shares the console");
        assert!(
            !wanted(None, false),
            "no console at all (the installer window, a restart)"
        );
        assert!(!wanted(Some(1), true), "the copy never starts another");
        assert!(already_hidden(true, false), "the copy's own hidden console");
        assert!(
            !already_hidden(true, true),
            "a mark inherited into a visible console"
        );
        assert!(!already_hidden(false, false));
        assert!(hidden_copy(true, false, Some(1)), "the copy");
        assert!(hidden_copy(true, false, None), "no console at all");
        assert!(
            !hidden_copy(true, false, Some(2)),
            "a mark inherited into a terminal"
        );
        assert!(!hidden_copy(true, true, Some(1)));
        assert!(!hidden_copy(false, false, Some(1)), "a terminal, a script");
        assert_eq!(
            log_path(Path::new("d")),
            Path::new("d").join("phoecord.log")
        );
    }
}
