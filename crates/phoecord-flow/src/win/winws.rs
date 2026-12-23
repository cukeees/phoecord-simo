//! Running winws2.

use super::{driver, pipe::Event};
use crate::server::Runner;
use crate::{files, table::table};
use phoecord_bypass::FLOW_OTHER_TOOL;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// winws2 prints this once the driver runs with our filter.
const READY: &str = "capture is started";
const START_LIMIT: Duration = Duration::from_secs(15);
/// It reads its Lua after [`READY`]; one that is still there after this has got through it.
const SETTLE: Duration = Duration::from_millis(400);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The service process and all it starts end together: a job that kills everything in it when its last
/// handle closes. The handle is left open for as long as the process lives.
pub fn bind_children() -> std::io::Result<()> {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: an unnamed job with default rights; the structure's size is given.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut l: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        l.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if job.is_null()
            || SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const l).cast(),
                size_of_val(&l) as u32,
            ) == 0
            || AssignProcessToJobObject(job, GetCurrentProcess()) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

pub struct Winws {
    /// The protected folder, and the folder in it with winws2.
    root: PathBuf,
    bin: PathBuf,
    now: Option<(String, Child)>,
    /// winws2 has run since the driver was last unloaded.
    driver: bool,
}

impl Winws {
    pub fn new(root: PathBuf) -> Winws {
        Winws {
            bin: root.join(crate::BIN),
            root,
            now: None,
            driver: false,
        }
    }

    fn kill(&mut self) {
        if let Some((_, mut child)) = self.now.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn spawn(&mut self, name: &str) -> Result<(), String> {
        if let Some(who) = driver::other_user(&self.root) {
            return Err(format!("{FLOW_OTHER_TOOL}: {who}"));
        }
        let args = table().args(name).ok_or("unknown-strategy")?;
        let system = super::system32().ok_or("no System32")?;
        // Held until winws2 runs: what was checked is what is loaded.
        let held = files::check_all(&self.bin, table()).map_err(|e| format!("files: {}", e.why))?;
        self.driver = true;
        let mut child = Command::new(self.bin.join("winws2.exe"))
            .args(args)
            .current_dir(&self.bin)
            .env_clear()
            .env("SystemRoot", system.parent().unwrap_or(&system))
            .env("PATH", &system)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| match files::blocked("winws2.exe", &e) {
                Some(why) => format!("files: {why}"),
                None => format!("winws2 cannot be started: {e}"),
            })?;
        let (say, hear) = channel();
        forward(child.stdout.take(), say.clone());
        forward(child.stderr.take(), say);
        let started = wait_ready(&mut child, &hear, SETTLE);
        drop(held);
        match started {
            Ok(()) => {
                self.now = Some((name.to_string(), child));
                Ok(())
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                // Taken away while it started: that is the reason, not what winws2 said.
                match files::check_all(&self.bin, table()) {
                    Err(b) => Err(format!("files: {}", b.why)),
                    Ok(_) => Err(e),
                }
            }
        }
    }
}

/// Reads to the end, so winws2 never waits for a full pipe; the lines go to whoever still listens.
fn forward(from: Option<impl Read + Send + 'static>, to: Sender<String>) {
    let Some(from) = from else { return };
    std::thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut line = Vec::new();
        while from
            .by_ref()
            .take(4096)
            .read_until(b'\n', &mut line)
            .is_ok_and(|n| n > 0)
        {
            let _ = to.send(String::from_utf8_lossy(&line).trim().to_string());
            line.clear();
        }
    });
}

/// In winws2's words when Windows does not load the driver (its error 1275).
const DRIVER_BLOCKED: &str = "blocked by security software";

/// Waits until winws2 captures. The error holds the last thing it said.
fn wait_ready(child: &mut Child, hear: &Receiver<String>, settle: Duration) -> Result<(), String> {
    let end = Instant::now() + START_LIMIT;
    let mut last = String::new();
    let mut ended = |last: &str| match child.try_wait() {
        Ok(None) => Ok(()),
        _ => Err(format!("winws2 ended: {last}")),
    };
    loop {
        match hear.recv_timeout(Duration::from_millis(100)) {
            Ok(l) if l.contains(READY) => break,
            Ok(l) if l.is_empty() => {}
            Ok(l) if l.contains(DRIVER_BLOCKED) => {
                return Err(
                    "files: Windows or an antivirus blocked the driver WinDivert64.sys".into(),
                );
            }
            Ok(l) => last = l.chars().take(200).collect(),
            Err(RecvTimeoutError::Timeout) => ended(&last)?,
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(Duration::from_millis(100));
                ended(&last)?;
            }
        }
        if Instant::now() > end {
            return Err(format!("winws2 does not start: {last}"));
        }
    }
    let settled = Instant::now() + settle;
    while Instant::now() < settled && ended("").is_ok() {
        std::thread::sleep(Duration::from_millis(20));
    }
    // What it said at its end comes a moment after it.
    std::thread::sleep(Duration::from_millis(50));
    while let Ok(l) = hear.try_recv() {
        if !l.is_empty() {
            last = l.chars().take(200).collect();
        }
    }
    ended(&last)
}

impl Runner for Winws {
    fn start(&mut self, name: &str) -> Result<(), String> {
        self.kill();
        // A failed start leaves no driver behind.
        self.spawn(name).inspect_err(|_| self.stop())
    }

    fn stop(&mut self) {
        self.kill();
        if self.driver {
            driver::unload(&self.root);
            self.driver = false;
        }
    }

    fn running(&mut self) -> Option<String> {
        let (name, child) = self.now.as_mut()?;
        if matches!(child.try_wait(), Ok(None)) {
            return Some(name.clone());
        }
        self.now = None;
        None
    }
}

/// The service's work, from its start to its end.
pub fn serve(root: PathBuf, stop: &Event, idle: u32) -> std::io::Result<()> {
    bind_children()?;
    // Left from a service that was killed.
    driver::end_strays(&root);
    driver::unload(&root);
    let mut winws = Winws::new(root);
    super::pipe::run(
        phoecord_bypass::PIPE,
        super::acl::PIPE,
        stop,
        idle,
        &mut winws,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(script: &str, settle: Duration) -> Result<(), String> {
        let mut child = Command::new("cmd")
            .args(["/d", "/c", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let (tx, rx) = channel();
        forward(child.stdout.take(), tx.clone());
        forward(child.stderr.take(), tx);
        let r = wait_ready(&mut child, &rx, settle);
        let _ = child.kill();
        let _ = child.wait();
        r
    }

    #[test]
    fn ready_is_the_line_and_staying_alive() {
        let line = "echo windivert initialized. capture is started.";
        // Long, for a busy PC where a short program takes its time to end.
        let long = Duration::from_secs(20);
        let stays = format!("{line}& ping -n 9 127.0.0.1 >nul");
        assert_eq!(say(&stays, SETTLE), Ok(()));
        // Its Lua failed after the driver was up.
        let e = say(&format!("{line}& echo LUA ERROR 1>&2"), long).unwrap_err();
        assert!(e.contains("ended"), "{e}");
        let e = say(
            "echo the WinDivert driver is blocked by security software; or 1>&2& exit 1",
            long,
        );
        assert!(e.unwrap_err().starts_with("files: "));
        let e = say("echo bad filter 1>&2& exit 1", long).unwrap_err();
        assert!(e.contains("bad filter"), "{e}");
    }

    #[test]
    fn files_that_are_not_there_start_nothing() {
        let d = tempfile::tempdir().unwrap();
        let mut w = Winws::new(d.path().to_path_buf());
        let e = w.start("TR1").unwrap_err();
        // A PC with its own zapret says so first.
        assert!(
            e.starts_with("files: ") || e.starts_with(FLOW_OTHER_TOOL),
            "{e}"
        );
        assert_eq!(w.running(), None);
    }
}
