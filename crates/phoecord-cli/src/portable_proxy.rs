//! Portable mode's own proxy (PhoeCord Portable M7).
//!
//! An installed PhoeCord (or any other PhoeCord proxy) may listen on the default port with the
//! PC's config and plugins. A portable launch must never go through it: it starts its own proxy on
//! a free loopback port, writes `<data>\proxy.port` (`<port> <pid>`), and a second launch from the
//! same folder reuses only a proxy that record names, if the port still answers as a PhoeCord proxy
//! and the process that wrote it still lives. The record goes when that proxy ends; one a crash
//! left is stale and ignored.

use anyhow::{Context, Result};
use phoecord_installer::launch::Occupant;
use std::path::{Path, PathBuf};

/// The record's name in the data folder.
pub const RECORD: &str = "proxy.port";

/// A portable proxy's loopback port and the process that runs it.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Record {
    pub port: u16,
    pub pid: u32,
}

impl Record {
    /// `127.0.0.1:<port>`: what the client is told.
    pub fn addr(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn parse(text: &str) -> Option<Record> {
        let mut it = text.split_whitespace();
        let port: u16 = it.next()?.parse().ok()?;
        let pid: u32 = it.next()?.parse().ok()?;
        (port != 0 && it.next().is_none()).then_some(Record { port, pid })
    }
}

/// `<data>\proxy.port`.
pub fn record_path(data: &Path) -> PathBuf {
    data.join(RECORD)
}

/// What the record in `data` says (`None` when missing or damaged).
pub fn read_record(data: &Path) -> Option<Record> {
    Record::parse(&std::fs::read_to_string(record_path(data)).ok()?)
}

/// The proxy of this folder that still runs, if any. `probe` asks who answers on an address and
/// `alive` whether a process exists: a record whose port answers as someone else's proxy (the
/// installed PhoeCord took the port after a crash) or whose process is gone is stale.
pub fn own_running(
    data: &Path,
    probe: impl Fn(&str) -> Occupant,
    alive: impl Fn(u32) -> bool,
) -> Option<Record> {
    let rec = read_record(data)?;
    (alive(rec.pid) && matches!(probe(&rec.addr()), Occupant::PhoeCord(_))).then_some(rec)
}

/// A loopback port nothing listens on right now (the OS picks it).
pub fn free_port() -> Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").context("finding a free port")?;
    Ok(l.local_addr()?.port())
}

/// Where a portable launch listens: its own running proxy (`reuse` true) or a new one on a free
/// port.
pub fn choose(
    data: &Path,
    probe: impl Fn(&str) -> Occupant,
    alive: impl Fn(u32) -> bool,
    free: impl Fn() -> Result<u16>,
) -> Result<(String, bool)> {
    match own_running(data, probe, alive) {
        Some(rec) => Ok((rec.addr(), true)),
        None => Ok((format!("127.0.0.1:{}", free()?), false)),
    }
}

/// Holds `<data>\proxy.port` for the proxy this process runs and removes it when dropped (only if
/// it still names this process).
pub struct Published {
    data: PathBuf,
    rec: Record,
}

impl Published {
    pub fn write(data: &Path, port: u16) -> Result<Published> {
        let rec = Record {
            port,
            pid: std::process::id(),
        };
        std::fs::create_dir_all(data).ok();
        std::fs::write(record_path(data), format!("{} {}\n", rec.port, rec.pid))
            .with_context(|| format!("writing {}", record_path(data).display()))?;
        Ok(Published {
            data: data.to_path_buf(),
            rec,
        })
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        if read_record(&self.data) == Some(self.rec) {
            let _ = std::fs::remove_file(record_path(&self.data));
        }
    }
}

/// Does process `pid` run?
#[cfg(windows)]
pub fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: plain calls; the handle is checked for null before use and closed once.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok != 0 && code == STILL_ACTIVE
    }
}

/// Portable mode is Windows only: elsewhere no record is ever trusted.
#[cfg(not(windows))]
pub fn process_alive(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("phoecord-pp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn phoecord(_: &str) -> Occupant {
        Occupant::PhoeCord("1.0.3".into())
    }
    fn nobody(_: &str) -> Occupant {
        Occupant::Nobody
    }

    #[test]
    fn a_foreign_proxy_on_the_default_port_is_never_reused() {
        let d = dir("foreign");
        // No record: the installed PhoeCord answers everywhere, the portable one still starts new.
        let (addr, reuse) = choose(&d, phoecord, |_| true, || Ok(40001)).unwrap();
        assert_eq!((addr.as_str(), reuse), ("127.0.0.1:40001", false));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn the_own_recorded_proxy_that_is_alive_is_reused() {
        let d = dir("own");
        std::fs::write(record_path(&d), "40002 777\n").unwrap();
        let (addr, reuse) = choose(&d, phoecord, |pid| pid == 777, || Ok(1)).unwrap();
        assert_eq!((addr.as_str(), reuse), ("127.0.0.1:40002", true));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_stale_record_starts_a_new_proxy() {
        let d = dir("stale");
        std::fs::write(record_path(&d), "40003 777\n").unwrap();
        // Nothing answers on the port.
        let (a, r) = choose(&d, nobody, |_| true, || Ok(40010)).unwrap();
        assert_eq!((a.as_str(), r), ("127.0.0.1:40010", false));
        // The writer is gone, though a PhoeCord proxy (the installed one) took the port.
        let (a, r) = choose(&d, phoecord, |_| false, || Ok(40011)).unwrap();
        assert_eq!((a.as_str(), r), ("127.0.0.1:40011", false));
        // Something else holds the port.
        let (a, r) = choose(&d, |_| Occupant::Other, |_| true, || Ok(40012)).unwrap();
        assert_eq!((a.as_str(), r), ("127.0.0.1:40012", false));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_damaged_record_is_ignored() {
        let d = dir("damaged");
        for bad in ["", "abc", "0 5", "40000", "40000 x", "40000 5 6"] {
            std::fs::write(record_path(&d), bad).unwrap();
            assert_eq!(read_record(&d), None, "{bad:?}");
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn the_record_is_written_and_taken_back_only_by_its_owner() {
        let d = dir("publish");
        let p = Published::write(&d, 40004).unwrap();
        assert_eq!(
            read_record(&d),
            Some(Record {
                port: 40004,
                pid: std::process::id()
            })
        );
        drop(p);
        assert_eq!(read_record(&d), None);
        // Another process's record is left alone.
        let p = Published::write(&d, 40005).unwrap();
        std::fs::write(record_path(&d), "40006 1\n").unwrap();
        drop(p);
        assert_eq!(
            read_record(&d),
            Some(Record {
                port: 40006,
                pid: 1
            })
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_free_port_can_be_bound_and_this_process_is_alive() {
        let port = free_port().unwrap();
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
        #[cfg(windows)]
        assert!(process_alive(std::process::id()));
    }
}
