//! Room under the channel list, the DM list and the server list for what PhoeCord puts at the top
//! of the user area's panel stack (SpotifyControls' card, [`crate::hooks::user_stack`]).
//!
//! The stack floats over the foot of the sidebar, and the client pads the lists by a height it
//! keeps in an `Rc<Cell<Pixels>>` the root view and the panel's view share. It sets that height
//! from the bounds of the `user-panels` card *inside* the stack plus an extra the panel's render
//! writes for what lies above the card. PhoeCord's room is above the card, so neither number had
//! it and the card lay over the last channels.
//!
//! After each run of the panel's render this adds the room to the extra (the render writes it
//! anew each time, so it goes away with the card) and, when the room changed, moves the height
//! itself by the change: the client sets it only when the card's own bounds change. The lists
//! read the height as they render, so a change also asks for a full redraw
//! ([`crate::hooks::element_rules::refresh`]).
//!
//! Where the fields are is read from the render (`phoecord_sigs::locate::panel_height`, Windows
//! x86-64). Where that misses, or a field is not as expected at run time, nothing is written and
//! the card stays as it was.

use crate::hooks::abi::Memory;
use crate::hooks::guard::LogFn;
use phoecord_sigs::locate::panel_height::{BORROW, HEIGHT, PanelHeight};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The heights the client can have here; anything else is not the field looked for.
const HEIGHTS: std::ops::RangeInclusive<f32> = 0.0..=10_000.0;
/// A change of the room smaller than this is none.
const SAME: f32 = 0.01;

/// What was written last.
#[derive(Clone, Copy, Default)]
struct Applied {
    /// The shared height's `Rc` the room is in, and how much of it (in unzoomed pixels).
    height: usize,
    room: f32,
    /// The state's `Rc`, and its extra as read and as written.
    state: usize,
    extra: (f32, f32),
}

pub struct PanelRoom<M> {
    memory: M,
    at: PanelHeight,
    /// Asks for the lists to be drawn again.
    redraw: fn(),
    log: LogFn,
    applied: Mutex<Applied>,
    off: AtomicBool,
    told: AtomicBool,
}

impl<M: Memory> PanelRoom<M> {
    /// # Safety
    /// `at` is what `panel_height` read from the panel render this is used on.
    pub unsafe fn new(memory: M, at: PanelHeight, redraw: fn(), log: LogFn) -> PanelRoom<M> {
        PanelRoom {
            memory,
            at,
            redraw,
            log,
            applied: Mutex::new(Applied::default()),
            off: AtomicBool::new(false),
            told: AtomicBool::new(false),
        }
    }

    /// Before the render runs: the shared height's `Rc` its first argument holds, which the render
    /// takes away. `args` are its arguments after the return slot.
    pub fn before(&self, args: &[usize; 7]) -> Option<usize> {
        if self.off.load(Ordering::Acquire) {
            return None;
        }
        self.memory
            .word(args[0].checked_add(self.at.shared)?)
            .filter(|&rc| rc != 0 && rc.is_multiple_of(8))
    }

    /// After the render: gives the lists `room` pixels more (0 when nothing of PhoeCord's is in
    /// the stack). The client keeps these heights at 100 % zoom, as `room` is. `shared` is what [`PanelRoom::before`] returned for the same run.
    ///
    /// # Safety
    /// On the client's UI thread, right after the render `args` were given to returned, with its
    /// view and its arguments' owners alive.
    pub unsafe fn after(&self, args: &[usize; 7], shared: usize, room: f32) {
        if self.off.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: forwarded from the caller's contract.
        if let Err(why) = unsafe { self.give(args, shared, room) } {
            self.off.store(true, Ordering::Release);
            (self.log)(&format!(
                "panel room: off, the lists end under the card ({why})"
            ));
        }
    }

    /// # Safety
    /// As [`PanelRoom::after`].
    unsafe fn give(&self, args: &[usize; 7], shared: usize, room: f32) -> Result<(), String> {
        let word = |at: usize, what: &str| {
            self.memory
                .word(at)
                .ok_or_else(|| format!("{what} is not readable"))
        };
        let float = |at: usize, what: &str| {
            let mut b = [0u8; 4];
            let value = self
                .memory
                .read(at, &mut b)
                .then(|| f32::from_le_bytes(b))
                .ok_or_else(|| format!("{what} is not readable"))?;
            HEIGHTS
                .contains(&value)
                .then_some(value)
                .ok_or_else(|| format!("{what} is {value}"))
        };
        let holder = *args
            .get(self.at.state_arg.wrapping_sub(1))
            .ok_or("no such argument")?;
        let state = word(holder, "the state's pointer")?;
        if state == 0 || !state.is_multiple_of(8) {
            return Err("the state's pointer is none".into());
        }
        if word(state + BORROW, "the state")? != 0 {
            return Err("the state is borrowed".into());
        }
        // The render has just put a clone of the height it was given there.
        if word(state + self.at.height, "the state's height")? != shared {
            return Err("the state does not hold the shared height".into());
        }
        let extra_at = state + self.at.extra;
        let height_at = shared + HEIGHT;
        let read = float(extra_at, "the extra")?;
        let height = float(height_at, "the height")?;
        let room = room.max(0.0);

        let mut applied = self
            .applied
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A render that did not refill the state left what was written there: never add twice.
        let (was, wrote) = applied.extra;
        let extra = if applied.state == state && wrote != was && read == wrote {
            was
        } else {
            read
        };
        let given = if applied.height == shared {
            applied.room
        } else {
            0.0
        };
        let changed = (room - given).abs() > SAME;
        let moved = height + room - given;
        if changed && !HEIGHTS.contains(&moved) {
            return Err(format!("the height would be {moved}"));
        }
        // SAFETY: both are `f32` fields just read: the extra in the state's `RefCell`, which
        // nothing borrows, and the value of the shared `Cell`, on the UI thread that owns them.
        unsafe {
            if extra + room != read {
                (extra_at as *mut f32).write(extra + room);
            }
            if changed {
                (height_at as *mut f32).write(moved);
            }
        }
        *applied = Applied {
            height: shared,
            room: if changed { room } else { given },
            state,
            extra: (extra, extra + room),
        };
        drop(applied);
        if changed {
            (self.redraw)();
            if !self.told.swap(true, Ordering::AcqRel) {
                (self.log)(&format!(
                    "panel room: the lists leave {room} more under them (height {height} -> {moved}, extra {extra})"
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;

    /// This test process's own memory: every address the tests hand out is live.
    struct Live;

    impl Memory for Live {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            // SAFETY: the tests only give addresses inside their own leaked boxes.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len());
            }
            true
        }
    }

    const AT: PanelHeight = PanelHeight {
        state_arg: 4,
        extra: 0x68,
        height: 0x60,
        shared: 0x78,
        scale: 0,
        scale_key: 0,
    };

    /// A stand-in of the client: the shared height, the state and the render's arguments.
    struct Client {
        height: usize,
        state: usize,
        args: [usize; 7],
    }

    fn leak<const N: usize>(words: [usize; N]) -> usize {
        Box::leak(Box::new(words)).as_ptr() as usize
    }

    impl Client {
        fn new(height: f32) -> Client {
            let height = leak([3, 1, height.to_bits() as usize]);
            let state = leak([0usize; 0x70 / 8]);
            let mut given = [0usize; 0x80 / 8];
            given[AT.shared / 8] = height;
            let mut args = [0; 7];
            args[0] = leak(given);
            args[AT.state_arg - 1] = leak([state]);
            Client {
                height,
                state,
                args,
            }
        }

        fn float(at: usize) -> f32 {
            // SAFETY: a field of a leaked box.
            unsafe { (at as *const f32).read() }
        }

        fn height(&self) -> f32 {
            Self::float(self.height + HEIGHT)
        }

        fn extra(&self) -> f32 {
            Self::float(self.state + AT.extra)
        }

        /// The render: refills the state with the height and `extra`.
        fn render(&self, room: &PanelRoom<Live>, extra: f32, pixels: f32) {
            let shared = room.before(&self.args).unwrap();
            // SAFETY: fields of a leaked box; `after`'s arguments are this stand-in's.
            unsafe {
                ((self.state + AT.height) as *mut usize).write(self.height);
                ((self.state + AT.extra) as *mut f32).write(extra);
                room.after(&self.args, shared, pixels);
            }
        }

        /// The handler of the card's bounds.
        fn measured(&self, pixels: f32) {
            // SAFETY: as above.
            unsafe { ((self.height + HEIGHT) as *mut f32).write(pixels + self.extra()) };
        }
    }

    fn room(redraw: fn()) -> (PanelRoom<Live>, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: LogFn = Arc::new(move |line: &str| sink.lock().unwrap().push(line.into()));
        // SAFETY: the offsets are the stand-in's.
        (unsafe { PanelRoom::new(Live, AT, redraw, log) }, lines)
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }

    #[test]
    fn the_room_comes_with_the_card_and_goes_with_it() {
        static REDRAWS: AtomicU32 = AtomicU32::new(0);
        let (room, lines) = room(|| {
            REDRAWS.fetch_add(1, Ordering::AcqRel);
        });
        let client = Client::new(58.0);
        client.render(&room, 0.0, 0.0);
        assert_eq!((client.height(), client.extra()), (58.0, 0.0));
        assert_eq!(REDRAWS.load(Ordering::Acquire), 0);
        for _ in 0..3 {
            client.render(&room, 0.0, 100.0);
            assert!(near(client.height(), 158.0), "{}", client.height());
            assert!(near(client.extra(), 100.0));
        }
        assert_eq!(REDRAWS.load(Ordering::Acquire), 1, "once per change");
        client.render(&room, 0.0, 0.0);
        assert!(near(client.height(), 58.0));
        assert_eq!(client.extra(), 0.0);
        assert_eq!(REDRAWS.load(Ordering::Acquire), 2);
        assert_eq!(lines.lock().unwrap().len(), 1, "said once");
    }

    #[test]
    fn a_panel_that_grows_under_the_card_keeps_the_room() {
        let (room, _) = room(|| {});
        let client = Client::new(58.0);
        client.render(&room, 0.0, 100.0);
        // The voice panel opens: the client measures its card again.
        client.measured(150.0);
        assert!(near(client.height(), 250.0));
        client.render(&room, 0.0, 100.0);
        assert!(near(client.height(), 250.0));
        client.render(&room, 0.0, 0.0);
        assert!(near(client.height(), 150.0));
    }

    #[test]
    fn the_clients_own_extra_is_kept() {
        let (room, _) = room(|| {});
        let client = Client::new(88.0);
        client.render(&room, 30.0, 100.0);
        assert!(near(client.extra(), 130.0));
        assert!(near(client.height(), 188.0));
    }

    #[test]
    fn a_state_the_render_did_not_refill_is_not_added_to_twice() {
        let (room, _) = room(|| {});
        let client = Client::new(58.0);
        client.render(&room, 0.0, 100.0);
        // SAFETY: the stand-in's own arguments.
        unsafe { room.after(&client.args, client.height, 100.0) };
        assert!(near(client.extra(), 100.0));
        assert!(near(client.height(), 158.0));
    }

    #[test]
    fn a_new_panel_view_gets_the_room_once() {
        let (room, _) = room(|| {});
        let first = Client::new(58.0);
        first.render(&room, 0.0, 100.0);
        let second = Client::new(58.0);
        second.render(&room, 0.0, 100.0);
        second.render(&room, 0.0, 100.0);
        assert!(near(second.height(), 158.0));
    }

    #[test]
    fn a_state_that_is_not_as_expected_turns_it_off_and_writes_nothing() {
        let (room, lines) = room(|| {});
        let client = Client::new(58.0);
        let shared = room.before(&client.args).unwrap();
        // Not refilled at all: the state does not hold the height.
        // SAFETY: the stand-in's own arguments.
        unsafe { room.after(&client.args, shared, 100.0) };
        assert_eq!((client.height(), client.extra()), (58.0, 0.0));
        assert_eq!(room.before(&client.args), None, "off for the run");
        assert_eq!(lines.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_borrowed_state_is_left_alone() {
        let (room, _) = room(|| {});
        let client = Client::new(58.0);
        // SAFETY: a field of a leaked box.
        unsafe { ((client.state + BORROW) as *mut usize).write(usize::MAX) };
        client.render(&room, 0.0, 100.0);
        assert_eq!((client.height(), client.extra()), (58.0, 0.0));
    }
}
