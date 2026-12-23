//! The service's pipe: one instance, one client at a time, every wait ends when the service stops.

use super::acl::Descriptor;
use super::{Handle, wide};
use std::io::{self, Read, Write};
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};

/// A client that does not read its answers is given this long, in milliseconds.
const WRITE_LIMIT: u32 = 5_000;
const BUFFER: u32 = 4096;

/// A manual-reset event.
pub struct Event(Handle);

impl Event {
    pub fn new() -> io::Result<Event> {
        // SAFETY: no attributes, no name.
        let h = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Event(Handle(h)))
    }

    pub fn set(&self) {
        // SAFETY: an open event.
        unsafe { SetEvent(self.0.0) };
    }
}

pub struct Pipe<'a> {
    pipe: Handle,
    done: Event,
    stop: &'a Event,
}

impl<'a> Pipe<'a> {
    /// Makes the pipe. Fails when any pipe of this name exists: somebody else would be answering, or
    /// listening.
    pub fn create(name: &str, sddl: &str, stop: &'a Event) -> io::Result<Pipe<'a>> {
        let sd = Descriptor::new(sddl)?;
        let name = wide(name);
        // SAFETY: a NUL-terminated name and attributes that outlive the call.
        let h = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER,
                BUFFER,
                0,
                &sd.attributes(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Pipe {
            pipe: Handle(h),
            done: Event::new()?,
            stop,
        })
    }

    /// Runs one overlapped call to its end. The service stopping, or `limit` milliseconds, cancels it.
    fn finish(&self, limit: u32, call: impl FnOnce(*mut OVERLAPPED) -> i32) -> io::Result<usize> {
        // SAFETY: zeroes are a valid OVERLAPPED.
        let mut o: OVERLAPPED = unsafe { std::mem::zeroed() };
        o.hEvent = self.done.0.0;
        let mut n = 0;
        // SAFETY: `o`, and the caller's buffer, live until the call has ended: a cancelled one is
        // waited for as well.
        unsafe {
            if call(&mut o) == 0 {
                match GetLastError() {
                    ERROR_IO_PENDING => {}
                    ERROR_PIPE_CONNECTED => return Ok(0),
                    e => return Err(io::Error::from_raw_os_error(e as i32)),
                }
            }
            let events = [self.done.0.0, self.stop.0.0];
            let why = WaitForMultipleObjects(2, events.as_ptr(), 0, limit);
            if why != WAIT_OBJECT_0 {
                CancelIoEx(self.pipe.0, &o);
            }
            if GetOverlappedResult(self.pipe.0, &o, &mut n, 1) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(n as usize)
    }

    /// Waits for a client. `false` when none came in `limit` milliseconds or the service stops.
    pub fn connect(&self, limit: u32) -> bool {
        // SAFETY: an open pipe and an OVERLAPPED that `finish` keeps alive.
        self.finish(limit, |o| unsafe { ConnectNamedPipe(self.pipe.0, o) })
            .is_ok()
    }

    /// Lets the client go, so the next one can connect.
    pub fn disconnect(&self) {
        // SAFETY: an open pipe.
        unsafe { DisconnectNamedPipe(self.pipe.0) };
    }
}

impl Read for Pipe<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let (p, len) = (buf.as_mut_ptr(), buf.len() as u32);
        // SAFETY: `buf` outlives the call, see `finish`.
        let r = self.finish(INFINITE, |o| unsafe {
            ReadFile(self.pipe.0, p, len, std::ptr::null_mut(), o)
        });
        match r {
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => Ok(0),
            other => other,
        }
    }
}

impl Write for Pipe<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let (p, len) = (buf.as_ptr(), buf.len() as u32);
        // SAFETY: as for `read`.
        self.finish(WRITE_LIMIT, |o| unsafe {
            WriteFile(self.pipe.0, p, len, std::ptr::null_mut(), o)
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Serves clients one after another until the service stops, or until nobody has come for `idle`
/// milliseconds.
pub fn run(
    name: &str,
    sddl: &str,
    stop: &Event,
    idle: u32,
    runner: &mut dyn crate::server::Runner,
) -> io::Result<()> {
    let mut pipe = Pipe::create(name, sddl, stop)?;
    while pipe.connect(idle) {
        crate::server::serve(&mut pipe, runner, crate::table::table());
        pipe.disconnect();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::tests::Fake;
    use phoecord_bypass::FlowReply;
    use std::io::{BufRead, BufReader};
    use std::time::{Duration, Instant};

    /// The rights of the test's own user besides the signed-in user's: CI may run as a service.
    /// Never the real name.
    const TEST_ACL: &str = "D:P(D;;GA;;;NU)(A;;GA;;;OW)(A;;GRGW;;;IU)S:(ML;;NWNRNX;;;ME)";

    fn name(what: &str) -> String {
        format!(r"\\.\pipe\phoecord-flow-test-{}-{what}", std::process::id())
    }

    fn open(name: &str) -> std::fs::File {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            match std::fs::File::options().read(true).write(true).open(name) {
                Ok(f) => return f,
                Err(e) if Instant::now() > end => panic!("{name}: {e}"),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    fn ask(f: &std::fs::File, line: &str) -> FlowReply {
        let mut w = f;
        w.write_all(line.as_bytes()).unwrap();
        let mut answer = String::new();
        BufReader::new(f).read_line(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    }

    #[test]
    fn a_client_starts_a_strategy_and_leaving_stops_it() {
        let n = name("talk");
        let stop = Event::new().unwrap();
        let mut fake = Fake::default();
        std::thread::scope(|s| {
            let server = s.spawn(|| run(&n, TEST_ACL, &stop, 20_000, &mut fake));
            let a = open(&n);
            let r = ask(&a, "{\"do\":\"start\",\"strategy\":\"TR1\"}\n");
            assert_eq!(r.running.as_deref(), Some("TR1"));
            // One client at a time: ERROR_PIPE_BUSY.
            let second = std::fs::File::options().read(true).write(true).open(&n);
            assert_eq!(second.unwrap_err().raw_os_error(), Some(231));
            drop(a);
            let b = open(&n);
            assert_eq!(ask(&b, "{\"do\":\"status\"}\n").running, None);
            // The service stops while a client is connected and silent.
            stop.set();
            server.join().unwrap().unwrap();
        });
        assert_eq!(fake.log, ["start TR1", "stop", "stop"]);
    }

    #[test]
    fn nobody_coming_ends_it() {
        let stop = Event::new().unwrap();
        let t = Instant::now();
        run(&name("idle"), TEST_ACL, &stop, 100, &mut Fake::default()).unwrap();
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_pipe_somebody_else_made_is_not_shared() {
        let n = name("squat");
        let stop = Event::new().unwrap();
        let first = Pipe::create(&n, TEST_ACL, &stop).unwrap();
        assert!(Pipe::create(&n, TEST_ACL, &stop).is_err());
        drop(first);
        assert!(Pipe::create(&n, TEST_ACL, &stop).is_ok());
    }

    #[test]
    fn the_real_rights_are_accepted_by_windows() {
        let stop = Event::new().unwrap();
        Pipe::create(&name("rights"), super::super::acl::PIPE, &stop).unwrap();
    }
}
