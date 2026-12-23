//! Holding every other thread of the process while code is patched, on macOS (P.89): Mach's own
//! `thread_suspend`, as `SuspendThread` on Windows, with each thread's `pc` read by
//! `thread_get_state`.
//!
//! `task_threads` is a snapshot: a thread started after it was taken (by a thread not yet
//! suspended) would keep running through the patch, and on macOS the patched page is not
//! executable while it is written, so such a thread fetching code from it dies of `SIGBUS`. The
//! list is therefore taken again after each round of suspensions, until a round finds no thread
//! it did not already hold: with every thread held, none can start another.
//!
//! Nothing here allocates from the heap: the lists are Mach allocations (`task_threads` hands
//! them back as out-of-line memory, no `malloc` lock involved), kept in a fixed array and freed
//! after the last thread is resumed. An entry not held (the caller's own thread, one that ended
//! before it could be suspended, one an earlier round already holds) has its port released at
//! once and is set to `MACH_PORT_NULL`, so every non-null entry is a thread this guard holds.

use super::mach;

/// Most lists one hold takes; a process that keeps starting threads past it fails the hold.
const ROUNDS: usize = 16;
const MACH_PORT_NULL: mach::mach_port_t = 0;

/// The other threads of this process, suspended; resumed on drop.
pub struct Suspended {
    /// The lists `task_threads` gave, as (memory, length); the first `rounds` are in use.
    lists: [(*mut mach::mach_port_t, usize); ROUNDS],
    rounds: usize,
    me: mach::mach_port_t,
}

// SAFETY: the lists are Mach allocations owned by the guard; thread ports are plain integers.
unsafe impl Send for Suspended {}

impl Suspended {
    /// Suspends every thread but the caller's, those started meanwhile included.
    pub fn all_other_threads() -> Option<Suspended> {
        // SAFETY: the caller's own thread port; one more send right, released in `drop`.
        let me = unsafe { mach::mach_thread_self() };
        let mut guard = Suspended {
            lists: [(std::ptr::null_mut(), 0); ROUNDS],
            rounds: 0,
            me,
        };
        let task = mach::task();
        loop {
            if guard.rounds == ROUNDS {
                return None;
            }
            let mut list: *mut mach::mach_port_t = std::ptr::null_mut();
            let mut count: mach::mach_msg_type_number_t = 0;
            // SAFETY: `task_threads` fills `list` with a fresh Mach allocation of `count` ports.
            let kr = unsafe { libc::task_threads(task, &mut list, &mut count) };
            if kr != mach::KERN_SUCCESS || list.is_null() {
                return None;
            }
            let count = count as usize;
            let round = guard.rounds;
            guard.lists[round] = (list, count);
            guard.rounds += 1;
            let mut new = false;
            for i in 0..count {
                // SAFETY: `i < count`, inside the list just taken.
                let entry = unsafe { list.add(i) };
                // SAFETY: as above.
                let thread = unsafe { *entry };
                // A thread that ended since the list was taken fails the call and is skipped.
                let held = thread != me
                    && !guard.held_before(round, thread)
                    // SAFETY: a thread port of this task.
                    && unsafe { mach::thread_suspend(thread) } == mach::KERN_SUCCESS;
                if held {
                    new = true;
                    // `thread_suspend` only asks: a thread inside a system call (one starting
                    // a thread, say) finishes it first. Reading its state waits until it has
                    // stopped, so a thread it started is in the next list.
                    let _ = state(thread);
                } else {
                    // SAFETY: the reference this list holds, released once; the entry no longer
                    // names it.
                    unsafe {
                        mach::mach_port_deallocate(task, thread);
                        *entry = MACH_PORT_NULL;
                    }
                }
            }
            if !new {
                return Some(guard);
            }
        }
    }

    /// True if a list before `round` holds `thread`.
    fn held_before(&self, round: usize, thread: mach::mach_port_t) -> bool {
        self.lists[..round].iter().any(|&(list, count)| {
            // SAFETY: a list `task_threads` returned, `count` entries long.
            (0..count).any(|i| unsafe { *list.add(i) } == thread)
        })
    }

    /// The threads this guard holds.
    fn held(&self) -> impl Iterator<Item = mach::mach_port_t> + '_ {
        self.lists[..self.rounds]
            .iter()
            .flat_map(|&(list, count)| {
                // SAFETY: a list `task_threads` returned, `count` entries long.
                (0..count).map(move |i| unsafe { *list.add(i) })
            })
            .filter(|&t| t != MACH_PORT_NULL)
    }

    /// True if any held thread's `pc` is within `span` bytes after one of `sites`; also true when
    /// a thread's state cannot be read (assume the worst).
    pub fn any_inside(&self, sites: &[usize], span: usize) -> bool {
        self.held().any(|thread| {
            let Some(pc) = state(thread).map(|s| s.pc as usize) else {
                return true;
            };
            sites.iter().any(|&s| pc >= s && pc < s + span)
        })
    }
}

/// A suspended thread's registers, read once it has actually stopped.
fn state(thread: mach::mach_port_t) -> Option<mach::ArmThreadState64> {
    let mut state = mach::ArmThreadState64::default();
    let mut words = mach::ARM_THREAD_STATE64_COUNT;
    // SAFETY: `state` is `arm_thread_state64_t`, `words` its size in 32-bit words; the thread is
    // suspended.
    let kr = unsafe {
        mach::thread_get_state(
            thread,
            mach::ARM_THREAD_STATE64,
            std::ptr::from_mut(&mut state).cast::<libc::c_uint>(),
            &mut words,
        )
    };
    (kr == mach::KERN_SUCCESS).then_some(state)
}

impl Drop for Suspended {
    fn drop(&mut self) {
        let task = mach::task();
        for thread in self.held() {
            // SAFETY: a thread this guard suspended, and the port reference its list holds.
            unsafe {
                mach::thread_resume(thread);
                mach::mach_port_deallocate(task, thread);
            }
        }
        // SAFETY: the caller's thread port from `mach_thread_self`, and the lists' own memory.
        unsafe {
            mach::mach_port_deallocate(task, self.me);
            for &(list, count) in &self.lists[..self.rounds] {
                libc::vm_deallocate(
                    task,
                    list as libc::vm_address_t,
                    count * std::mem::size_of::<mach::mach_port_t>(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    };

    #[test]
    fn held_threads_stop_and_run_again() {
        let ticks = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let (ticks, stop) = (ticks.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    ticks.fetch_add(1, Ordering::Relaxed);
                }
            })
        };
        while ticks.load(Ordering::Relaxed) == 0 {
            std::thread::yield_now();
        }
        {
            // Two threads holding "every other thread" at once hold each other: the hook
            // engine's lock keeps this test and the detour test apart, as it does the loader.
            #[cfg(all(target_arch = "aarch64", feature = "dll"))]
            let _serial = crate::hook::serial();
            let held = Suspended::all_other_threads().expect("threads");
            let before = ticks.load(Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(20));
            assert_eq!(ticks.load(Ordering::Relaxed), before);
            // Not `any_inside`: it says yes for a thread whose state cannot be read, and another
            // test's thread may be ending right now.
            let inside = |t| state(t).is_some_and(|s| (0x10..0x20).contains(&s.pc));
            assert!(!held.held().any(inside));
        }
        let after = ticks.load(Ordering::Relaxed);
        while ticks.load(Ordering::Relaxed) == after {
            std::thread::yield_now();
        }
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
    }

    /// A thread that keeps starting others while the hold is taken: the ones it started after
    /// the first list are held too, so nothing runs while the others are held.
    #[test]
    fn threads_started_during_the_hold_are_held_too() {
        let ticks = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let spawner = {
            let (ticks, stop) = (ticks.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut children: Vec<std::thread::JoinHandle<()>> = Vec::new();
                while !stop.load(Ordering::Relaxed) {
                    // Short-lived threads, so new ones keep starting for the whole test.
                    children.retain(|c| !c.is_finished());
                    if children.len() < 16 {
                        let (ticks, stop) = (ticks.clone(), stop.clone());
                        children.push(std::thread::spawn(move || {
                            for _ in 0..200 {
                                if stop.load(Ordering::Relaxed) {
                                    break;
                                }
                                ticks.fetch_add(1, Ordering::Relaxed);
                                std::thread::yield_now();
                            }
                        }));
                    } else {
                        std::thread::yield_now();
                    }
                }
                for c in children {
                    c.join().unwrap();
                }
            })
        };
        while ticks.load(Ordering::Relaxed) == 0 {
            std::thread::yield_now();
        }
        for _ in 0..20 {
            #[cfg(all(target_arch = "aarch64", feature = "dll"))]
            let _serial = crate::hook::serial();
            let held = Suspended::all_other_threads().expect("threads");
            let before = ticks.load(Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(2));
            assert_eq!(
                ticks.load(Ordering::Relaxed),
                before,
                "a thread ran while held"
            );
            drop(held);
        }
        stop.store(true, Ordering::Relaxed);
        spawner.join().unwrap();
    }
}
