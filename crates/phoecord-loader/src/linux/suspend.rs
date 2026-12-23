//! Every other thread of the client held still around a patch, on Linux (task 3.4.3).
//!
//! Windows has `SuspendThread` and `GetThreadContext`; Linux has neither for threads of one's own
//! process. The same effect: each other thread (`/proc/self/task`) is sent a real-time signal with
//! `tgkill`; its handler records the thread's id and instruction pointer, then spins until the
//! round is released. Once every thread signalled has checked in, no thread runs client code, and
//! [`Suspended::any_inside`] can tell whether one was stopped inside a patch site, exactly as on
//! Windows (`hook::Suspended`).
//!
//! - The signal is a real-time one nobody handles (default disposition) when the first round
//!   runs; the handler stays installed afterwards, since a late copy of the signal reaching a
//!   default disposition would end the process. Outside a round it returns at once.
//! - A thread that blocks the signal (its `SigBlk` in `/proc`) is left running: it would never
//!   take it, and such threads (drivers, helpers) run none of the UI code the hooks patch. They
//!   are named for the log ([`left_running`]); the main thread, which runs the UI, never is. A
//!   thread that exits mid-round is not waited for. A thread seen blocking it is read again a
//!   few times first, since glibc blocks every signal for a moment around `pthread_create`.
//! - The threads are listed again once the ones known are stopped, until a list holds no new one:
//!   a thread not yet stopped may have started another. With all of them stopped none can.
//! - A thread that does not check in within [`ARRIVAL`] fails the round: the others are released
//!   and the error names it ([`HookError::Stuck`]); `hook::while_suspended` tries again a few
//!   times with a growing pause.
//! - The handler only touches atomics and makes `gettid` / `sched_yield` system calls, all of them
//!   async-signal-safe; it saves and restores `errno`.
//! - Nothing in the window may wait for a lock a stopped thread could hold, `malloc`'s included:
//!   [`super::detour`] prepares everything (the trampoline, the protection to put back) before,
//!   and its patch is two `mprotect` calls and a 5-byte copy. The later lists are read with plain
//!   system calls into a buffer made before ([`Tasks`]).

use crate::hook::HookError;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Most threads one round records; a client with more fails the round instead of guessing.
const MAX_THREADS: usize = 2048;
/// How long the stopping thread waits for every other one to check in, per attempt
/// (`hook::while_suspended` tries again).
const ARRIVAL: Duration = Duration::from_millis(500);
/// How long it waits for them to leave the handler once released.
const DEPARTURE: Duration = Duration::from_millis(500);

/// The round in progress, or the last one; 0 before the first.
static ROUND: AtomicU64 = AtomicU64::new(0);
/// The last round released: a handler of a round at or below it returns.
static RELEASED: AtomicU64 = AtomicU64::new(0);
/// Slots taken this round.
static ARRIVED: AtomicUsize = AtomicUsize::new(0);
/// Handlers that left this round.
static DEPARTED: AtomicUsize = AtomicUsize::new(0);
#[allow(clippy::declare_interior_mutable_const)]
const NO_TID: AtomicI32 = AtomicI32::new(0);
#[allow(clippy::declare_interior_mutable_const)]
const NO_IP: AtomicU64 = AtomicU64::new(0);
/// Per slot: the thread that took it (written last, so its instruction pointer is visible).
static TIDS: [AtomicI32; MAX_THREADS] = [NO_TID; MAX_THREADS];
static IPS: [AtomicU64; MAX_THREADS] = [NO_IP; MAX_THREADS];

fn gettid() -> i32 {
    // SAFETY: `gettid` takes no arguments and cannot fail.
    unsafe { libc::syscall(libc::SYS_gettid) as i32 }
}

/// The instruction pointer the interrupted thread will return to.
///
/// # Safety
/// `ctx` is the `ucontext_t` the kernel handed a `SA_SIGINFO` handler.
#[cfg(target_arch = "x86_64")]
unsafe fn interrupted_ip(ctx: *mut libc::c_void) -> u64 {
    // SAFETY: forwarded: a valid `ucontext_t` for the duration of the handler.
    unsafe { (*ctx.cast::<libc::ucontext_t>()).uc_mcontext.gregs[libc::REG_RIP as usize] as u64 }
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn interrupted_ip(_ctx: *mut libc::c_void) -> u64 {
    0
}

extern "C" fn on_signal(_sig: libc::c_int, _info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
    // SAFETY: `__errno_location` returns this thread's `errno`, valid for the thread's life.
    let errno = unsafe { libc::__errno_location() };
    // SAFETY: as above.
    let saved = unsafe { *errno };
    let round = ROUND.load(Ordering::Acquire);
    if round != 0 && RELEASED.load(Ordering::Acquire) < round {
        let slot = ARRIVED.fetch_add(1, Ordering::AcqRel);
        if slot < MAX_THREADS {
            // SAFETY: the kernel hands an `SA_SIGINFO` handler its `ucontext_t`.
            IPS[slot].store(unsafe { interrupted_ip(ctx) }, Ordering::Relaxed);
            TIDS[slot].store(gettid(), Ordering::Release);
        }
        while RELEASED.load(Ordering::Acquire) < round {
            std::hint::spin_loop();
            // SAFETY: plain system call, async-signal-safe.
            unsafe { libc::sched_yield() };
        }
        DEPARTED.fetch_add(1, Ordering::AcqRel);
    }
    // SAFETY: as above.
    unsafe { *errno = saved };
}

/// The signal the rounds use, its handler installed on first use; `None` when every candidate
/// is taken by the client.
fn signal() -> Option<libc::c_int> {
    static SIGNAL: OnceLock<Option<libc::c_int>> = OnceLock::new();
    *SIGNAL.get_or_init(|| {
        // glibc keeps the first real-time signals for itself; the next ones are free for use.
        let (low, high) = (libc::SIGRTMIN() + 3, libc::SIGRTMAX() - 1);
        (low..=high).rev().find(|&sig| {
            // SAFETY: `sigaction` with a null new action only reads the current one into `old`,
            // a zeroed plain-data struct.
            let free = unsafe {
                let mut old: libc::sigaction = std::mem::zeroed();
                libc::sigaction(sig, std::ptr::null(), &mut old) == 0
                    && old.sa_sigaction == libc::SIG_DFL
            };
            free && install(sig)
        })
    })
}

fn install(sig: libc::c_int) -> bool {
    // SAFETY: `act` is fully initialised: the handler has the `SA_SIGINFO` signature, every other
    // signal is blocked while it runs (no nested handler on a stopped thread), and interrupted
    // system calls restart.
    unsafe {
        let mut act: libc::sigaction = std::mem::zeroed();
        let handler: extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void) =
            on_signal;
        act.sa_sigaction = handler as libc::sighandler_t;
        act.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
        libc::sigfillset(&mut act.sa_mask);
        libc::sigaction(sig, &act, std::ptr::null_mut()) == 0
    }
}

/// What `/proc/self/task/<tid>/status` says of a thread: its name, its state letter, and its
/// blocked and ignored signal masks.
struct Status {
    name: String,
    state: char,
    blocked: u64,
}

fn status(tid: i32) -> Option<Status> {
    let text = std::fs::read_to_string(format!("/proc/self/task/{tid}/status")).ok()?;
    parse_status(&text)
}

fn parse_status(text: &str) -> Option<Status> {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .map(str::trim)
    };
    Some(Status {
        name: field("Name:").unwrap_or("?").to_string(),
        state: field("State:")?.chars().next()?,
        blocked: u64::from_str_radix(field("SigBlk:")?, 16).ok()?,
    })
}

/// Whether `mask` (a `SigBlk` / `SigIgn` word) holds `sig`.
fn masks(mask: u64, sig: libc::c_int) -> bool {
    (1..=64).contains(&sig) && mask & (1 << (sig - 1)) != 0
}

/// Every other live thread of this process that can be stopped, and a note on the ones that
/// cannot: a thread that blocks the round's signal (driver and helper threads often block every
/// signal) is left running, since it never takes the signal and runs none of the client's UI
/// code a hook patches; one that is exiting is not waited for. Read before the round, so the
/// window allocates nothing for it. A thread that vanishes while the folder is read is skipped.
/// The ones left running come with their id and a name for the log.
#[allow(clippy::type_complexity)]
fn other_threads(sig: libc::c_int) -> Result<(Vec<i32>, Vec<(i32, String)>), HookError> {
    let me = gettid();
    // SAFETY: plain system call.
    let main = unsafe { libc::getpid() };
    let mut stop = Vec::new();
    let mut left = Vec::new();
    let dir = std::fs::read_dir("/proc/self/task")
        .map_err(|e| HookError::Stuck(format!("cannot list /proc/self/task: {e}")))?;
    for e in dir.flatten() {
        let Some(tid) = e.file_name().to_str().and_then(|t| t.parse::<i32>().ok()) else {
            continue;
        };
        if tid == me {
            continue;
        }
        match settled_status(tid, sig) {
            // Gone already.
            None => {}
            Some(st) if matches!(st.state, 'Z' | 'X') => {}
            // The main thread runs the client's UI, the code the hooks patch: never left running.
            Some(st) if masks(st.blocked, sig) && tid == main => {
                return Err(HookError::Stuck(
                    "the main thread blocks the stop signal".into(),
                ));
            }
            Some(st) if masks(st.blocked, sig) => {
                left.push((tid, format!("{tid} ({})", st.name)));
            }
            Some(_) => stop.push(tid),
        }
    }
    Ok((stop, left))
}

/// How many times a thread that blocks the round's signal is read again before it is left
/// running, and the pause between reads.
const BLOCK_RECHECKS: u32 = 5;
const BLOCK_RECHECK_PAUSE: Duration = Duration::from_millis(1);

/// A thread's status, read again a few times while it blocks `sig`: glibc blocks every signal in
/// a thread for the moment it spends in `pthread_create` (and in the new thread until its start
/// routine runs), which must not leave it running or, for the main thread, fail the round.
fn settled_status(tid: i32, sig: libc::c_int) -> Option<Status> {
    let mut st = status(tid)?;
    for _ in 0..BLOCK_RECHECKS {
        if !masks(st.blocked, sig) {
            break;
        }
        std::thread::sleep(BLOCK_RECHECK_PAUSE);
        st = status(tid)?;
    }
    Some(st)
}

/// Most times one round lists the threads; a process that keeps starting some past it fails it.
const LISTS: usize = 16;
/// How many times, a millisecond apart, a thread first seen while the others are stopped is read
/// again while it blocks the signal: it has most likely only just been started
/// ([`settled_status`]).
const NEW_RECHECKS: u32 = 50;

/// `/proc/self/task`, read with system calls only: nothing here allocates or takes a lock once it
/// is open, so it may be read while the other threads are stopped.
struct Tasks {
    dir: libc::c_int,
    /// `linux_dirent64` records, which are aligned to 8.
    entries: Vec<u64>,
}

impl Tasks {
    fn open() -> Option<Tasks> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        // SAFETY: a NUL-terminated path.
        let dir = unsafe { libc::open(c"/proc/self/task".as_ptr(), flags) };
        (dir >= 0).then(|| Tasks {
            dir,
            entries: vec![0; 4096],
        })
    }

    /// Calls `each` with every thread listed now; `false` when the folder could not be read.
    fn each(&mut self, mut each: impl FnMut(i32)) -> bool {
        // SAFETY: plain system call on a descriptor of ours.
        if unsafe { libc::lseek(self.dir, 0, libc::SEEK_SET) } != 0 {
            return false;
        }
        let size = std::mem::size_of_val(self.entries.as_slice());
        loop {
            // SAFETY: the kernel writes at most `size` bytes into the buffer.
            let got = unsafe {
                libc::syscall(
                    libc::SYS_getdents64,
                    self.dir,
                    self.entries.as_mut_ptr(),
                    size,
                )
            };
            let Ok(got) = usize::try_from(got) else {
                return false;
            };
            if got == 0 {
                return true;
            }
            // SAFETY: the bytes just written, inside the buffer.
            let bytes = unsafe {
                std::slice::from_raw_parts(self.entries.as_ptr().cast::<u8>(), got.min(size))
            };
            task_ids(bytes, &mut each);
        }
    }
}

impl Drop for Tasks {
    fn drop(&mut self) {
        // SAFETY: the descriptor `open` gave, closed once.
        unsafe { libc::close(self.dir) };
    }
}

/// The names of `linux_dirent64` records that are numbers: inode and offset (8 bytes each), the
/// record's length (2), a type byte, the NUL-terminated name.
fn task_ids(mut records: &[u8], each: &mut impl FnMut(i32)) {
    const LENGTH: usize = 16;
    const NAME: usize = 19;
    while let Some(&[a, b]) = records.get(LENGTH..LENGTH + 2) {
        let len = usize::from(u16::from_ne_bytes([a, b]));
        let Some(name) = records.get(NAME..len) else {
            return;
        };
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        if let Some(tid) = std::str::from_utf8(&name[..end])
            .ok()
            .and_then(|name| name.parse().ok())
        {
            each(tid);
        }
        records = &records[len..];
    }
}

/// Whether thread `tid` blocks `sig` now; `None` when it is gone or ending. [`status`] without
/// allocating.
fn blocks(tid: i32, sig: libc::c_int) -> Option<bool> {
    use std::io::Write;
    let mut path = [0u8; 64];
    // One byte is left for the NUL.
    write!(&mut path[..63], "/proc/self/task/{tid}/status").ok()?;
    let mut text = [0u8; 4096];
    // SAFETY: a NUL-terminated path; the read stays inside `text`; the descriptor is closed once.
    let got = unsafe {
        let file = libc::open(path.as_ptr().cast(), libc::O_RDONLY | libc::O_CLOEXEC);
        if file < 0 {
            return None;
        }
        let got = libc::read(file, text.as_mut_ptr().cast(), text.len());
        libc::close(file);
        got
    };
    blocks_in(text.get(..usize::try_from(got).ok()?)?, sig)
}

/// [`blocks`], from the bytes of the `status` file.
fn blocks_in(text: &[u8], sig: libc::c_int) -> Option<bool> {
    let field = |key: &[u8]| {
        text.split(|&b| b == b'\n')
            .find_map(|line| line.strip_prefix(key))
            .and_then(|value| std::str::from_utf8(value).ok())
            .map(str::trim)
    };
    if matches!(field(b"State:")?.as_bytes().first(), Some(b'Z' | b'X')) {
        return None;
    }
    let mask = u64::from_str_radix(field(b"SigBlk:")?, 16).ok()?;
    Some(masks(mask, sig))
}

/// Whether a thread first seen while the others are stopped takes `sig`; `None` when it is gone.
fn new_one_stops(tid: i32, sig: libc::c_int) -> Option<bool> {
    for _ in 0..NEW_RECHECKS {
        if !blocks(tid, sig)? {
            return Some(true);
        }
        std::thread::sleep(BLOCK_RECHECK_PAUSE);
    }
    blocks(tid, sig).map(|blocks| !blocks)
}

/// Whether thread `tid` of this process still exists: signal 0 checks without sending, and
/// allocates nothing.
fn alive(tid: i32) -> bool {
    // SAFETY: plain system calls; signal 0 only checks that the thread exists.
    unsafe { libc::syscall(libc::SYS_tgkill, libc::getpid(), tid, 0) == 0 }
}

/// The threads the last round left running because they block its signal, for the log.
static LEFT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The threads the last round left running (they block its signal), as `tid (name)`.
pub fn left_running() -> Vec<String> {
    LEFT.lock().map(|l| l.clone()).unwrap_or_default()
}

/// All other threads of this process held in the handler; released on drop.
pub(crate) struct Suspended {
    round: u64,
    tids: Vec<i32>,
}

impl Suspended {
    /// Stops every other thread. Fails, with every thread running again, when one cannot be
    /// signalled or does not check in.
    pub(crate) fn all_other_threads() -> Result<Suspended, HookError> {
        let sig = signal().ok_or(HookError::Stuck("no free real-time signal".into()))?;
        let (candidates, left) = other_threads(sig)?;
        if candidates.len() > MAX_THREADS {
            return Err(HookError::Stuck(format!("{} threads", candidates.len())));
        }
        // Made before the round: in it nothing may allocate.
        let mut tasks =
            Tasks::open().ok_or_else(|| HookError::Stuck("cannot open /proc/self/task".into()))?;
        let mut running: Vec<i32> = Vec::with_capacity(MAX_THREADS);
        running.extend(left.iter().map(|&(tid, _)| tid).take(MAX_THREADS));
        if let Ok(mut l) = LEFT.lock() {
            *l = left.into_iter().map(|(_, name)| name).collect();
        }
        let round = ROUND.load(Ordering::Acquire) + 1;
        for t in &TIDS {
            t.store(0, Ordering::Relaxed);
        }
        ARRIVED.store(0, Ordering::Release);
        DEPARTED.store(0, Ordering::Release);
        ROUND.store(round, Ordering::Release);
        let mut guard = Suspended {
            round,
            tids: Vec::with_capacity(MAX_THREADS),
        };
        for tid in candidates {
            if !guard.stop(tid, sig) {
                drop(guard);
                return Err(HookError::Stuck(format!("tgkill {tid} refused")));
            }
        }
        let me = gettid();
        for _ in 0..LISTS {
            if !guard.arrived() {
                return Err(guard.stuck());
            }
            let (mut new, mut refused) = (false, None);
            let listed = tasks.each(|tid| {
                if tid == me || guard.tids.contains(&tid) || running.contains(&tid) {
                    return;
                }
                match new_one_stops(tid, sig) {
                    None => {}
                    // As in the first list: a helper thread that never takes the signal.
                    Some(false) if running.len() < MAX_THREADS => running.push(tid),
                    Some(true) if guard.tids.len() < MAX_THREADS && guard.stop(tid, sig) => {
                        new = true;
                    }
                    Some(_) => refused = Some(tid),
                }
            });
            if !listed || refused.is_some() {
                drop(guard);
                return Err(HookError::Stuck(match refused {
                    Some(tid) => format!("thread {tid}, started meanwhile, not stopped"),
                    None => "cannot list /proc/self/task again".into(),
                }));
            }
            if !new {
                return Ok(guard);
            }
        }
        drop(guard);
        Err(HookError::Stuck("new threads kept starting".into()))
    }

    /// Sends `tid` the signal; `false` when it is refused. A thread that is gone is skipped.
    /// `tids` has room for [`MAX_THREADS`], so nothing is allocated.
    fn stop(&mut self, tid: i32, sig: libc::c_int) -> bool {
        // SAFETY: `tgkill` to a thread of our own process with the signal whose handler is
        // installed; a thread that exited meanwhile gives `ESRCH`.
        let sent = unsafe { libc::syscall(libc::SYS_tgkill, libc::getpid(), tid, sig) } == 0;
        if sent {
            self.tids.push(tid);
        }
        sent || std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }

    /// Waits until every thread signalled has checked in; `false` when one did not in time.
    fn arrived(&mut self) -> bool {
        let until = Instant::now() + ARRIVAL;
        loop {
            // A thread that exited after the signal was sent never checks in: not waited for.
            self.tids.retain(|&t| alive(t));
            if self.all_in() {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::yield_now();
        }
    }

    /// Releases the threads and names those that did not check in.
    fn stuck(self) -> HookError {
        let mut missing = [0; 8];
        let mut count = 0;
        let n = self.slots();
        for &tid in &self.tids {
            let here = TIDS[..n].iter().any(|s| s.load(Ordering::Acquire) == tid);
            if !here && count < missing.len() {
                missing[count] = tid;
                count += 1;
            }
        }
        // Released first: what follows allocates and reads files.
        drop(self);
        let named: Vec<String> = missing[..count]
            .iter()
            .map(|&t| match status(t) {
                Some(st) => format!("{t} ({}, state {})", st.name, st.state),
                None => format!("{t} (gone)"),
            })
            .collect();
        HookError::Stuck(format!(
            "thread(s) did not stop within {} ms: {}",
            ARRIVAL.as_millis(),
            named.join(", ")
        ))
    }

    fn slots(&self) -> usize {
        ARRIVED.load(Ordering::Acquire).min(MAX_THREADS)
    }

    fn all_in(&self) -> bool {
        let n = self.slots();
        self.tids
            .iter()
            .all(|&t| TIDS[..n].iter().any(|s| s.load(Ordering::Acquire) == t))
    }

    /// True if any stopped thread is executing within `span` bytes after one of `sites`.
    pub(crate) fn any_inside(&self, sites: &[usize], span: usize) -> bool {
        let n = self.slots();
        (0..n).any(|i| {
            let tid = TIDS[i].load(Ordering::Acquire);
            if !self.tids.contains(&tid) {
                return false;
            }
            let ip = IPS[i].load(Ordering::Relaxed) as usize;
            sites.iter().any(|&s| ip >= s && ip < s + span)
        })
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        RELEASED.store(self.round, Ordering::Release);
        // Waits for the handlers to leave, so the next round's reset never races one of them.
        let arrived = self.slots();
        let until = Instant::now() + DEPARTURE;
        while DEPARTED.load(Ordering::Acquire) < arrived && Instant::now() < until {
            std::hint::spin_loop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    /// A round, tried again a few times as `hook::while_suspended` does: the test harness's own
    /// threads come and go.
    fn hold() -> Result<Suspended, HookError> {
        let mut last = None;
        for _ in 0..3 {
            match Suspended::all_other_threads() {
                Ok(s) => return Ok(s),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(last.expect("tried at least once"))
    }

    #[test]
    fn a_thread_s_status_and_masks_read() {
        let st = parse_status(
            "Name:\tGFX worker\nUmask:\t0022\nState:\tS (sleeping)\nSigBlk:\tfffffffe7ffbfeff\n",
        )
        .unwrap();
        assert_eq!(st.name, "GFX worker");
        assert_eq!(st.state, 'S');
        assert!(masks(st.blocked, 60), "every real-time signal blocked");
        assert!(!masks(0, 60));
        assert!(!masks(u64::MAX, 0));
        assert!(parse_status("Name:\tx\n").is_none());
    }

    /// A thread that blocks the round's signal is left running instead of failing the round.
    #[test]
    fn a_thread_blocking_the_signal_is_left_running() {
        let _serial = crate::hook::serial();
        let sig = signal().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let blocker = std::thread::spawn(move || {
            // SAFETY: a local signal set, blocking one signal on this thread only.
            unsafe {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, sig);
                libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            }
            tx.send(gettid()).unwrap();
            while !stop2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let tid = rx.recv().unwrap();
        let held = hold().expect("the blocker does not fail the round");
        drop(held);
        assert!(
            left_running()
                .iter()
                .any(|l| l.starts_with(&tid.to_string()))
        );
        stop.store(true, Ordering::Relaxed);
        blocker.join().unwrap();
    }

    #[test]
    fn the_raw_reads_say_what_the_files_do() {
        let mut tasks = Tasks::open().unwrap();
        // Twice: the second list starts over.
        for _ in 0..2 {
            let mut seen = Vec::new();
            assert!(tasks.each(|tid| seen.push(tid)));
            assert!(seen.contains(&gettid()), "{seen:?}");
        }
        assert_eq!(blocks(gettid(), signal().unwrap()), Some(false));
        assert_eq!(blocks(i32::MAX, 60), None);
        let status = b"Name:\tw\xff\nState:\tS (sleeping)\nSigBlk:\tfffffffe7ffbfeff\n";
        assert_eq!(blocks_in(status, 60), Some(true));
        assert_eq!(blocks_in(b"State:\tZ (zombie)\nSigBlk:\t0\n", 60), None);
        assert_eq!(blocks_in(b"State:\tS\n", 60), None);
    }

    #[test]
    fn the_names_that_are_numbers_are_read_from_the_records() {
        let record = |name: &str| {
            let len = (19 + name.len() + 1).next_multiple_of(8);
            let mut record = vec![0u8; len];
            record[16..18].copy_from_slice(&(len as u16).to_ne_bytes());
            record[19..19 + name.len()].copy_from_slice(name.as_bytes());
            record
        };
        let mut bytes = [record("."), record(".."), record("7"), record("1234567")].concat();
        let read = |bytes: &[u8]| {
            let mut ids: Vec<i32> = Vec::new();
            task_ids(bytes, &mut |tid| ids.push(tid));
            ids
        };
        assert_eq!(read(&bytes), [7, 1_234_567]);
        // A record cut short, and one of no length, end the list.
        bytes.truncate(bytes.len() - 8);
        assert_eq!(read(&bytes), [7]);
        assert!(read(&[0; 64]).is_empty());
    }

    /// A thread that keeps starting others while the round is made: those it started after the
    /// first list are held too.
    #[test]
    fn threads_started_during_the_round_are_held_too() {
        let _serial = crate::hook::serial();
        let (ticks, stop) = (AtomicU64::new(0), AtomicBool::new(false));
        let ran = std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::scope(|s| {
                        for _ in 0..4 {
                            s.spawn(|| {
                                let born = Instant::now();
                                while born.elapsed() < Duration::from_millis(5) {
                                    ticks.fetch_add(1, Ordering::Relaxed);
                                }
                            });
                        }
                    });
                }
            });
            while ticks.load(Ordering::Relaxed) == 0 {
                std::thread::yield_now();
            }
            // Counted while held, asserted after: a panic there would allocate.
            let mut ran = Vec::with_capacity(20);
            for _ in 0..20 {
                let held = hold();
                let before = ticks.load(Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(2));
                let moved = ticks.load(Ordering::Relaxed) != before;
                ran.push((moved, held.err()));
            }
            stop.store(true, Ordering::Relaxed);
            ran
        });
        for (moved, failed) in ran {
            assert!(failed.is_none(), "{failed:?}");
            assert!(!moved, "a thread ran while held");
        }
    }

    /// Busy threads stop and go on; the counter does not move while they are held.
    #[test]
    fn busy_threads_are_held_and_released() {
        let _serial = crate::hook::serial();
        let stop = Arc::new(AtomicBool::new(false));
        let count = Arc::new(AtomicU64::new(0));
        let started = Arc::new(AtomicUsize::new(0));
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let (stop, count, started) = (stop.clone(), count.clone(), started.clone());
                std::thread::spawn(move || {
                    started.fetch_add(1, Ordering::AcqRel);
                    while !stop.load(Ordering::Relaxed) {
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                })
            })
            .collect();
        // Every worker in its loop first: glibc starts a thread with every signal blocked until
        // its start routine runs, and a round leaves such a thread running.
        while started.load(Ordering::Acquire) < 4 || count.load(Ordering::Relaxed) < 1000 {
            std::thread::yield_now();
        }
        for _ in 0..20 {
            let held = hold().expect("every thread checks in");
            let before = count.load(Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(5));
            assert_eq!(
                count.load(Ordering::Relaxed),
                before,
                "nothing ran while held"
            );
            assert!(!held.any_inside(&[0x10], 16));
            drop(held);
        }
        let after = count.load(Ordering::Relaxed);
        while count.load(Ordering::Relaxed) == after {
            std::thread::yield_now();
        }
        stop.store(true, Ordering::Relaxed);
        for w in workers {
            w.join().unwrap();
        }
    }
}
