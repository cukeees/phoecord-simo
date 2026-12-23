//! The socket calls of Phoenix's voice engine, for the bypass's light step ([`crate::voice_flow`],
//! `docs/BYPASS.md`): fake packets right before each IP discovery packet, and whether the voice
//! server answers it.
//!
//! The engine is `discord_media_core.dll`, in the client's own process, and it imports `sendto`,
//! `WSASendMsg` and `recvfrom` from `ws2_32.dll` by name (2.0.101989). Those three slots of its
//! import table are swapped, so nobody else's sockets are touched: not the client's own QUIC and
//! HTTP (`Discord.exe` has its own import table), not another DLL's. With the engine in a process
//! of its own (`discord_media.exe`) the library never comes and nothing is hooked.
//!
//! Each hook makes the engine's own call with the engine's own arguments and returns its result
//! and its error. A packet costs one comparison of its length more, and one of 74 bytes a look at
//! its first eight. Only for a discovery packet anything else is done: the fakes go out with the
//! saved `sendto`, and whatever that says is ignored.

use crate::log::Logger;
use crate::voice_flow::{
    DISCOVERY_LEN, Event, Events, Files, Judge, RECIPES, answer_ssrc, recipe_of, request_ssrc,
};
use phoecord_transport::config::Paths;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::Networking::WinSock::{SOCKADDR, SOCKET, WSAMSG};
use windows_sys::Win32::System::IO::OVERLAPPED;
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW, GetModuleHandleW,
};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

/// The voice engine's library.
const MODULE: &str = phoecord_sigs::media_gain::MODULE;

type SendTo = unsafe extern "system" fn(SOCKET, *const u8, i32, i32, *const SOCKADDR, i32) -> i32;
type RecvFrom =
    unsafe extern "system" fn(SOCKET, *mut u8, i32, i32, *mut SOCKADDR, *mut i32) -> i32;
/// The last argument is the completion routine, passed on as it came.
type SendMsg =
    unsafe extern "system" fn(SOCKET, *const WSAMSG, u32, *mut u32, *mut OVERLAPPED, usize) -> i32;

/// One import: its name, the engine's own function (set before its slot is) and the slot.
struct Import {
    name: &'static str,
    original: AtomicUsize,
    slot: AtomicUsize,
}

impl Import {
    const fn new(name: &'static str) -> Import {
        Import {
            name,
            original: AtomicUsize::new(0),
            slot: AtomicUsize::new(0),
        }
    }
}

static SEND_TO: Import = Import::new("sendto");
static SEND_MSG: Import = Import::new("WSASendMsg");
static RECV_FROM: Import = Import::new("recvfrom");

/// The recipe in use: its place in [`RECIPES`] plus one, 0 for none.
static RECIPE: AtomicUsize = AtomicUsize::new(0);
/// The discovery packets seen, for [`Judge`].
static EVENTS: Events = Events::new();

fn now_ms() -> u64 {
    // SAFETY: no arguments; reads a counter the system keeps mapped, without a lock.
    unsafe { GetTickCount64() }
}

/// Which fakes go out from now on.
pub fn set_recipe(recipe: Option<usize>) {
    RECIPE.store(recipe.map_or(0, |i| i + 1), Ordering::Relaxed);
}

/// The first eight bytes of a packet of the discovery's length.
///
/// # Safety
/// `packet` is null or readable for `len` bytes.
#[inline]
unsafe fn head(packet: *const u8, len: usize) -> Option<[u8; 8]> {
    if len != DISCOVERY_LEN || packet.is_null() {
        return None;
    }
    // SAFETY: 74 readable bytes (caller's contract); no alignment is asked of them.
    Some(unsafe { packet.cast::<[u8; 8]>().read_unaligned() })
}

/// A packet of the discovery's length is about to leave `socket` for `to`: when it is a discovery
/// packet, the recipe's fakes leave first.
///
/// # Safety
/// `to` and `to_len` are what the engine gave its own send, for the length of this call.
#[cold]
unsafe fn before_send(socket: SOCKET, head: [u8; 8], to: *const SOCKADDR, to_len: i32) {
    let Some(ssrc) = request_ssrc(head) else {
        return;
    };
    EVENTS.push(Event {
        answer: false,
        ssrc,
        at: now_ms(),
    });
    let recipe = RECIPE.load(Ordering::Relaxed);
    let Some(recipe) = recipe.checked_sub(1).and_then(|i| RECIPES.get(i)) else {
        return;
    };
    // SAFETY: the original is `sendto`, stored before any slot was swapped. The fakes are statics
    // of their own length; socket and address are the engine's, valid for its call. The thread's
    // last error is put back, so the engine cannot see that anything was sent.
    unsafe {
        let send: SendTo = std::mem::transmute(SEND_TO.original.load(Ordering::Relaxed));
        let error = GetLastError();
        for (fake, times) in recipe.fakes {
            for _ in 0..*times {
                send(socket, fake.as_ptr(), fake.len() as i32, 0, to, to_len);
            }
        }
        SetLastError(error);
    }
}

unsafe extern "system" fn send_to(
    socket: SOCKET,
    buf: *const u8,
    len: i32,
    flags: i32,
    to: *const SOCKADDR,
    to_len: i32,
) -> i32 {
    // SAFETY: the arguments are the engine's own, valid as `sendto` asks; the original is that
    // import, stored before this function could be called.
    unsafe {
        if let Some(head) = head(buf, len as usize) {
            before_send(socket, head, to, to_len);
        }
        let send: SendTo = std::mem::transmute(SEND_TO.original.load(Ordering::Relaxed));
        send(socket, buf, len, flags, to, to_len)
    }
}

unsafe extern "system" fn send_msg(
    socket: SOCKET,
    msg: *const WSAMSG,
    flags: u32,
    sent: *mut u32,
    overlapped: *mut OVERLAPPED,
    done: usize,
) -> i32 {
    // SAFETY: the arguments are the engine's own, valid as `WSASendMsg` asks (a message with its
    // buffers); the original is that import, stored before this function could be called.
    unsafe {
        if let Some(m) = msg.as_ref()
            && m.dwBufferCount == 1
            && let Some(b) = m.lpBuffers.as_ref()
            && let Some(head) = head(b.buf, b.len as usize)
        {
            before_send(socket, head, m.name, m.namelen);
        }
        let send: SendMsg = std::mem::transmute(SEND_MSG.original.load(Ordering::Relaxed));
        send(socket, msg, flags, sent, overlapped, done)
    }
}

unsafe extern "system" fn recv_from(
    socket: SOCKET,
    buf: *mut u8,
    len: i32,
    flags: i32,
    from: *mut SOCKADDR,
    from_len: *mut i32,
) -> i32 {
    // SAFETY: the arguments are the engine's own, valid as `recvfrom` asks; the original is that
    // import, stored before this function could be called. It wrote `got` bytes to `buf`.
    unsafe {
        let receive: RecvFrom = std::mem::transmute(RECV_FROM.original.load(Ordering::Relaxed));
        let got = receive(socket, buf, len, flags, from, from_len);
        if let Some(ssrc) = head(buf, got as usize).and_then(answer_ssrc) {
            EVENTS.push(Event {
                answer: true,
                ssrc,
                at: now_ms(),
            });
        }
        got
    }
}

/// Whether `address` is in a loaded module: an import the system has filled in, not the name it
/// stood for before.
fn in_a_module(address: usize) -> bool {
    let mut module = std::ptr::null_mut();
    // SAFETY: with `FROM_ADDRESS` the "name" is only an address to look up, never read; the
    // reference count stays as it is.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        ) != 0
    }
}

/// Swaps `slot` from `old` to `new`; `false` when it holds something else or cannot be written.
///
/// # Safety
/// `slot` is an import slot of a module that stays loaded, and `new` has its function's signature.
unsafe fn swap(slot: usize, old: usize, new: usize) -> bool {
    let mut before = 0;
    // SAFETY: eight aligned bytes of a mapped image (caller's contract), written atomically while
    // the page is writable: a thread that calls through the slot reads the old or the new one.
    unsafe {
        if VirtualProtect(slot as *const _, 8, PAGE_READWRITE, &mut before) == 0 {
            return false;
        }
        let done = AtomicUsize::from_ptr(slot as *mut usize)
            .compare_exchange(old, new, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        let mut ignored = 0;
        VirtualProtect(slot as *const _, 8, before, &mut ignored);
        done
    }
}

/// Puts the hooks into the import table of the module at `base`: all three or none, once per
/// process.
///
/// # Safety
/// `base` is a loaded module that stays loaded for the life of the process.
pub unsafe fn install(base: usize) -> Result<(), String> {
    static DONE: AtomicBool = AtomicBool::new(false);
    // SAFETY: a loaded module (caller's contract): its first page holds the PE headers and
    // `SizeOfImage` bytes from its base are mapped.
    let image = unsafe {
        let headers = std::slice::from_raw_parts(base as *const u8, 0x1000);
        let size = crate::pe::Pe::image_size(headers).map_err(|e| e.to_string())?;
        std::slice::from_raw_parts(base as *const u8, size)
    };
    let hooks = [
        (&SEND_TO, send_to as *const () as usize),
        (&SEND_MSG, send_msg as *const () as usize),
        (&RECV_FROM, recv_from as *const () as usize),
    ];
    let mut found = [(0, 0); 3];
    for ((import, _), found) in hooks.iter().zip(&mut found) {
        let rva = crate::iat::import_slot(image, "ws2_32.dll", import.name)
            .ok_or_else(|| format!("it does not import {}", import.name))?;
        let slot = base + rva as usize;
        if !slot.is_multiple_of(8) || rva as usize + 8 > image.len() {
            return Err(format!("{}'s import slot is not one", import.name));
        }
        // SAFETY: an aligned slot inside the mapped image; the system may be filling it in.
        let now = unsafe { AtomicUsize::from_ptr(slot as *mut usize) }.load(Ordering::SeqCst);
        if !in_a_module(now) {
            return Err(format!("{} is not filled in", import.name));
        }
        *found = (slot, now);
    }
    if DONE.swap(true, Ordering::SeqCst) {
        return Err("hooked already".into());
    }
    // Every original first: the send hooks use `sendto`'s, whichever of them is called.
    for ((import, _), (_, original)) in hooks.iter().zip(found) {
        import.original.store(original, Ordering::SeqCst);
    }
    for ((import, hook), (slot, original)) in hooks.iter().zip(found) {
        // SAFETY: the slot of that very import (found by name) in a module that stays loaded, and
        // a hook with its signature.
        if !unsafe { swap(slot, original, *hook) } {
            uninstall();
            return Err(format!("{}'s import slot cannot be written", import.name));
        }
        import.slot.store(slot, Ordering::SeqCst);
    }
    Ok(())
}

/// Puts the engine's own functions back (this DLL is being unloaded).
pub fn uninstall() {
    for (import, hook) in [
        (&SEND_TO, send_to as *const () as usize),
        (&SEND_MSG, send_msg as *const () as usize),
        (&RECV_FROM, recv_from as *const () as usize),
    ] {
        let slot = import.slot.swap(0, Ordering::SeqCst);
        if slot != 0 {
            // SAFETY: the slot `install` swapped, in a module that stays loaded, gets back what
            // it held; one that another hook has taken since is left alone.
            unsafe { swap(slot, hook, import.original.load(Ordering::SeqCst)) };
        }
    }
}

/// How often the library is looked for: a call can start right after it loads.
const LOOK: Duration = Duration::from_millis(200);
/// How often the files and the events are looked at.
const TICK: Duration = Duration::from_secs(1);
/// How often a library that is not ready yet is tried.
const TRIES: u32 = 25;

/// The engine's library, once it is loaded; it then stays loaded.
fn wait_for_engine() -> usize {
    let name: Vec<u16> = MODULE.encode_utf16().chain(Some(0)).collect();
    loop {
        // SAFETY: a NUL-terminated module name; only asks whether it is loaded.
        if !unsafe { GetModuleHandleW(name.as_ptr()) }.is_null() {
            let mut module = std::ptr::null_mut();
            // SAFETY: as above, and a place for the handle; pinning keeps the module mapped for
            // the life of the process, which the hooks need.
            let pinned = unsafe {
                GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN, name.as_ptr(), &mut module)
            };
            if pinned != 0 && !module.is_null() {
                return module as usize;
            }
        }
        std::thread::sleep(LOOK);
    }
}

/// Waits for the engine on a thread of its own, puts the hooks in, then follows the ladder's step
/// and tells the proxy whether voice works.
pub fn watch(log: &Logger) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new()
        .name("phoecord-voice-flow".into())
        .spawn(|| {
            let log = Logger::from_env();
            let done = panic::catch_unwind(AssertUnwindSafe(|| run(&log)));
            // Nobody follows the ladder any more: no fakes either.
            set_recipe(None);
            match done {
                Ok(Err(e)) => log.log(&format!("voice flow: off ({e})")),
                Ok(Ok(())) => {}
                Err(_) => log.log("voice flow: off (it panicked)"),
            }
        });
    match started {
        Ok(_) => log.log(&format!("voice flow: waiting for {MODULE}")),
        Err(e) => log.log(&format!("voice flow: off (no thread: {e})")),
    }
}

fn run(log: &Logger) -> Result<(), String> {
    let base = wait_for_engine();
    let mut follow = Follow::new(Files::new(&Paths::resolve()));
    // Before the hooks: the first call of all gets the fakes too.
    follow.step(log);
    let mut tries = 0;
    // SAFETY: the library is loaded and was pinned.
    while let Err(e) = unsafe { install(base) } {
        tries += 1;
        if tries == TRIES {
            return Err(e);
        }
        std::thread::sleep(LOOK);
    }
    log.log(&format!("voice flow: in {MODULE}"));
    let mut unreachable = false;
    loop {
        std::thread::sleep(TICK);
        follow.step(log);
        let Some(works) = follow.outcome() else {
            continue;
        };
        let sent = crate::pipe::current_pipe_name()
            .and_then(|name| crate::pipe::send_all(&name, &[outcome(works)]));
        match sent {
            Ok(()) => {
                follow.judge.reported();
                unreachable = false;
                log.log(if works {
                    "voice flow: the voice server answers"
                } else {
                    "voice flow: the voice server does not answer"
                });
            }
            Err(e) if !unreachable => {
                unreachable = true;
                log.log(&format!("voice flow: the proxy cannot be told yet ({e})"));
            }
            Err(_) => {}
        }
    }
}

fn outcome(works: bool) -> crate::ipc::Msg {
    crate::ipc::Msg::VoiceOutcome { works }
}

/// The ladder's step on one side, the engine's packets on the other.
pub struct Follow {
    files: Files,
    judge: Judge,
    read: usize,
    recipe: Option<usize>,
}

impl Follow {
    pub fn new(files: Files) -> Follow {
        Follow {
            files,
            judge: Judge::default(),
            read: 0,
            recipe: None,
        }
    }

    /// One look at the files and the events.
    pub fn step(&mut self, log: &Logger) {
        let wanted = self.files.read();
        let recipe = recipe_of(wanted.step.as_ref());
        if recipe != self.recipe {
            self.recipe = recipe;
            log.log(&match recipe {
                Some(i) => format!("voice flow: fakes \"{}\"", RECIPES[i].name),
                None => "voice flow: no fakes".to_string(),
            });
        }
        set_recipe(recipe);
        let now = now_ms();
        let events = EVENTS.drain(&mut self.read, now);
        // These packets left, or came, under the step known until now: they are its own, and say
        // nothing about a new one.
        events.into_iter().for_each(|e| self.judge.see(e));
        self.judge.set_step(wanted.step);
        if wanted.on {
            self.judge.tick(now);
        } else {
            self.judge = Judge::default();
        }
    }

    /// What the proxy has to be told.
    pub fn outcome(&self) -> Option<bool> {
        self.judge.to_report()
    }
}
