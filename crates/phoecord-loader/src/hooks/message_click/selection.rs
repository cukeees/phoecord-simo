//! Linux selects a word on the second mouse-down, before the row gets its click on mouse-up.
//! Ask the proxy for the command at that earlier point, but only after an actual row click.
//! Only the selectable text listener sees a single press; the row still gets the original
//! double click and runs the command on release. No synthetic input or clipboard writes.

use super::{Press, click, double_click_time};
use crate::hook::{HookError, HookSet};
use crate::hooks::message_command;
use phoecord_core::MessageCommand;
use std::cell::Cell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

#[derive(Clone, Copy)]
struct First {
    message: u64,
    window: usize,
    position: (f32, f32),
    when: Instant,
}

type Answer = Result<Vec<(MessageCommand, u64)>, String>;

struct Decision {
    window: usize,
    press: Press,
    answer: Answer,
}

thread_local! {
    static FIRST: Cell<Option<First>> = const { Cell::new(None) };
    static DECISION: Cell<Option<Decision>> = const { Cell::new(None) };
}

pub(super) fn first_click(message: u64, when: Instant) {
    DECISION.set(None);
    FIRST.set(
        click::last_context()
            .zip(click::last_position())
            .map(|((window, _), position)| First {
                message,
                window,
                position,
                when,
            }),
    );
}

/// Only reuse the answer for the original row and modifiers. A drag or a click elsewhere
/// must never run a pending command; only the normal GPUI row listener calls this.
pub(crate) fn take(window: usize, press: Press) -> Option<Answer> {
    let decision = DECISION.take()?;
    (window == decision.window && press == decision.press).then_some(decision.answer)
}

// MouseDownEvent, Linux x86-64: position, count, left button (2), five modifiers,
// first_mouse and padding. Copy even the opaque tail without reading padding as data.
#[derive(Clone, Copy)]
#[repr(C)]
struct Down {
    x: f32,
    y: f32,
    count: usize,
    button: u8,
    modifiers: [u8; 5],
    tail: [MaybeUninit<u8>; 2],
}

fn for_row(first: First, window: usize, event: &Down, now: Instant) -> Option<Press> {
    // Two nearby clicks can span a row boundary. Require both Phoenix's double-click
    // count and a recent click at the same spot in this window, allowing a little jitter.
    if event.button != 2
        || event.count != 2
        || event.modifiers.iter().any(|&m| m > 1)
        || first.window != window
        || now.duration_since(first.when) > double_click_time()
        || !((event.x - first.position.0).abs() <= 4.0 && (event.y - first.position.1).abs() <= 4.0)
    {
        return None;
    }
    Some(Press {
        message: first.message,
        count: 2,
        ctrl: event.modifiers[0] == 1,
        shift: event.modifiers[2] == 1,
        backspace: false,
    })
}

fn should_collapse(event: &Down, window: usize) -> bool {
    let Some(first) = FIRST.take() else {
        return false;
    };
    let Some(press) = for_row(first, window, event, Instant::now()) else {
        return false;
    };
    if !message_command::shared().has_handle() || crate::worker::in_process().is_some() {
        return false;
    }
    // This path can never request Backspace/delete. The proxy only decides Reply/Edit;
    // disabled actions, missing permissions, etc. leave the native selection alone.
    decide(window, press, crate::worker::message_click_waiting(press))
}

fn decide(window: usize, press: Press, answer: Answer) -> bool {
    let collapse = matches!(answer.as_deref(),
        Ok([(MessageCommand::Reply | MessageCommand::Edit, id)]) if *id == press.message);
    DECISION.set(Some(Decision {
        window,
        press,
        answer,
    }));
    collapse
}

type Listener = unsafe extern "C-unwind" fn(usize, *const Down, u8, usize, usize);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// `at` must be the selectable mouse-down listener located in the running Linux image.
pub(crate) unsafe fn prepare(set: &mut HookSet, at: usize) -> Result<(), HookError> {
    // SAFETY: the locator checked the listener's ABI. The set is not installed until later.
    let hook = unsafe { set.add(at as *const (), down as Listener as *const ()) }?;
    ORIGINAL.store(hook.original() as usize, Ordering::Release);
    Ok(())
}

unsafe extern "C-unwind" fn down(
    data: usize,
    event: *const Down,
    phase: u8,
    window: usize,
    app: usize,
) {
    // SAFETY: `prepare` saves this listener's trampoline before installing the detour.
    let original: Listener = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    // SAFETY: GPUI lends its mouse-down event for the duration of this listener call.
    let event = unsafe { &*event };
    // Capture precedes all bubble listeners. If the last release was cancelled (a drag,
    // for instance), its answer is no longer eligible for a subsequent mouse-up.
    if phase == 1 {
        DECISION.set(None);
    }
    let mut single;
    let forwarded = if phase == 0
        && std::panic::catch_unwind(|| should_collapse(event, window)).unwrap_or(false)
    {
        single = *event;
        single.count = 1;
        single.modifiers[2] = 0; // no Shift-extend in the selector; the real click keeps Shift
        &single
    } else {
        event
    };
    // SAFETY: unchanged listener arguments except the borrowed copy valid throughout the call.
    unsafe { original(data, forwarded, phase, window, app) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_press_needs_a_recent_row_click_at_the_same_spot() {
        let now = Instant::now();
        let first = First {
            message: 42,
            window: 7,
            position: (80., 30.),
            when: now,
        };
        let event = Down {
            x: 81.,
            y: 30.,
            count: 2,
            button: 2,
            modifiers: [1, 0, 1, 0, 0],
            tail: [MaybeUninit::uninit(); 2],
        };
        let press = for_row(first, 7, &event, now).unwrap();
        assert!(press.shift && press.ctrl && !press.backspace);
        assert!(for_row(first, 8, &event, now).is_none());
        assert!(for_row(first, 7, &event, now + std::time::Duration::from_secs(1)).is_none());
        for other in [
            Down { count: 1, ..event },
            Down { count: 3, ..event },
            Down { button: 1, ..event },
            Down { y: 60., ..event },
            Down {
                x: f32::NAN,
                ..event
            },
        ] {
            assert!(for_row(first, 7, &other, now).is_none());
        }
    }

    #[test]
    fn only_a_confirmed_action_suppresses_selection_and_only_its_release_reuses_it() {
        let press = Press {
            message: 42,
            count: 2,
            ctrl: false,
            shift: false,
            backspace: false,
        };
        for action in [MessageCommand::Reply, MessageCommand::Edit] {
            let answer = Ok(vec![(action, 42)]);
            assert!(decide(7, press, answer.clone()));
            assert_eq!(take(7, press), Some(answer.clone()));
            assert_eq!(take(7, press), None);
            for other in [
                Press {
                    message: 43,
                    ..press
                },
                Press {
                    shift: true,
                    ..press
                },
                Press {
                    backspace: true,
                    ..press
                },
            ] {
                decide(7, press, answer.clone());
                assert!(take(7, other).is_none());
            }
        }
        for answer in [
            Ok(vec![]),
            Err("offline".into()),
            Ok(vec![(MessageCommand::Reply, 43)]),
        ] {
            assert!(!decide(7, press, answer));
            assert!(take(8, press).is_none());
        }
    }
}
