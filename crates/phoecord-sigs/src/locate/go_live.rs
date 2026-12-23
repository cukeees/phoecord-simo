//! The client's own Go Live, which InstantScreenshare drives: opening its window, starting the
//! stream with a source the way a click on a source does, and stopping your own stream.
//!
//! Everything is one of the client's own actions, called with the arguments its listeners give:
//!
//! - **open**: `open(window, cx)`, the one caller of the window's opener (which loads "browser
//!   picker" and "go live", its two ways on) that asks for the screens tab, a word of 1 at
//!   [`TAB`] of the options it builds. It fills the window's state with your last quality and
//!   sound settings before it returns.
//! - **start**: `start_as(source: *mut Option<String>, pid_tag, pid, window, cx)`, what a click
//!   on a source calls: it takes the settings from that state, closes the "go-live" window and
//!   starts. It loads "go-live" and "LIBDISCORD_FAKE_SCREEN" as its sibling with settings of its
//!   own does; that one takes three arguments on the stack, this one only `cx`.
//! - **stop**: `stop_own_stream(voice, cx) -> bool`: ends your own stream and answers `true`, or
//!   does nothing when you do not stream. It is read from the voice panel's button, the function
//!   that calls it and, when it answered `false`, the opener named "voice::OpenGoLive". The two
//!   calls before it get the voice state it wants out of `cx`.
//! - **connected** and **own stream**: the first two calls of the stop function: the voice
//!   connection of this client and the key of your stream in its channel. Where they keep their
//!   answer is checked against how the stop function reads it.
//!
//! What a source is called was read from the client and from the engine beside it
//! (`discord_media_core.dll`), which both split the id at its first colon: `screen:{index}`,
//! `screen-handle:{HMONITOR}`, `window:{HWND}`, `camera:{device id}`, numbers in decimal. A click
//! on a screen or a window starts at once, `start_as(id, 0, 0, ..)`, so those two need nothing
//! more. A click on a capture device only selects it, and [`cameras`] finds what that click
//! calls: the client's list of devices, and the choice of the sound that goes with one.
//!
//! Windows x64 only: Stable 2.0.101989, Canary 2.0.102037, 2.0.102113, 2.0.102155 and 2.0.102168
//! (the cameras: all but 2.0.102113, which was not looked at); on Stable 2.0.101652
//! the start takes other arguments, a miss. On a build whose code has another shape every part is a miss.

use crate::{
    Found,
    index::{Func, Index, Isa, Op, Reg, Step, Value},
};
use std::collections::BTreeSet;

/// Where the window's options keep the tab to open on.
const TAB: isize = 0x60;
/// In what the connection getter writes: whether there is a channel, a `u32`.
pub const CONNECTED: usize = 0x10;
/// The channel's id.
pub const CHANNEL: usize = 0x18;
/// An `Option<String>` the reader must free.
pub const CONNECTION_TEXT: usize = 0x20;

/// The parts of the client's Go Live.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GoLive {
    /// `open(window, cx)`.
    pub open: usize,
    /// `start_as(source, pid_tag, pid, window, cx)`.
    pub start_as: usize,
    /// `voice_global(cx) -> &VoiceGlobal`.
    pub voice_global: usize,
    /// `voice_state(&VoiceGlobal) -> &Arc<VoiceState>`.
    pub voice_state: usize,
    /// `stop_own_stream(&Arc<VoiceState>, cx) -> bool`.
    pub stop_own: usize,
    /// `connection(out, &Arc<VoiceState>)`.
    pub connection: usize,
    /// `own_stream_key(out: *mut Option<String>, &Arc<VoiceState>, channel)`.
    pub own_stream: usize,
}

impl GoLive {
    /// Every address through `rva`.
    #[must_use]
    pub fn map(self, rva: impl Fn(usize) -> usize) -> GoLive {
        GoLive {
            open: rva(self.open),
            start_as: rva(self.start_as),
            voice_global: rva(self.voice_global),
            voice_state: rva(self.voice_state),
            stop_own: rva(self.stop_own),
            connection: rva(self.connection),
            own_stream: rva(self.own_stream),
        }
    }
}

/// The client's Go Live, or the part that was not found.
pub fn go_live(ix: &Index<'_>) -> Found<GoLive> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("go live: Windows x64 only".into());
    }
    let open = ix
        .literal(b"browser picker")
        .and(&ix.literal(b"go live"))
        .callers()
        .filter(|f| opens_on_screens(&f.steps()))
        .one("go live: the opener on the screens tab")?
        .start;
    let start_as = ix
        .literal(b"go-live")
        .and(&ix.literal(b"LIBDISCORD_FAKE_SCREEN"))
        .filter(|f| stack_args_before_first_call(&f.steps()) == [0x28])
        .one("go live: the start with a source")?
        .start;

    let stops = starts(ix.literal(b"stop stream").iter());
    let opens = starts(ix.literal(b"voice::OpenGoLive").iter());
    let mut buttons = ix
        .literal(b"voice::OpenGoLive")
        .callers()
        .iter()
        .filter_map(|f| button(&f.calls(), &stops, &opens))
        .collect::<Vec<_>>();
    buttons.sort_unstable();
    buttons.dedup();
    let [[voice_global, voice_state, stop_own]] = buttons[..] else {
        return Err(format!(
            "go live: {} voice panel buttons that stop or open, not 1",
            buttons.len()
        ));
    };
    let stop = ix.func(stop_own)?;
    let [connection, own_stream, ..] = stop.calls()[..] else {
        return Err(format!("go live: the stop {stop_own:#x} calls too little"));
    };
    if !reads_as_known(&stop.steps(), connection, own_stream) {
        return Err(format!(
            "go live: the stop {stop_own:#x} reads the connection in a way not known"
        ));
    }
    Ok(GoLive {
        open,
        start_as,
        voice_global,
        voice_state,
        stop_own,
        connection,
        own_stream,
    })
}

/// Where the Go Live window's state keeps the settings of the stream, which [`Cameras::select`]
/// changes and the start copies.
pub const SETTINGS: usize = 0x28;
/// The first word of those settings when there are none: the window is not open.
pub const NO_SETTINGS: usize = usize::MAX - 1;
/// In what [`Cameras::media`] writes: the `Vec` of microphones, the first of three alike.
pub const MICROPHONES: usize = 0x40;
/// The `Vec` of speakers.
const SPEAKERS: usize = 0x58;
/// The `Vec` of cameras and capture cards.
pub const CAMERAS: usize = 0x70;
/// Bytes of one device: its id and its name, a `String` each.
pub const DEVICE: usize = 0x30;
/// Where a device keeps its name.
pub const DEVICE_NAME: usize = 0x18;

/// What a camera or a capture card as the source needs besides [`GoLive`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cameras {
    /// `state(cx) -> Option<&State>`: the open Go Live window's state.
    pub state: usize,
    /// `media(out, &Arc<VoiceState>)`: the audio and video settings with the three lists of
    /// devices, what the client's device menus are drawn from.
    pub media: usize,
    /// Drops what `media` wrote.
    pub drop_media: usize,
    /// `select(&mut settings, source: *mut Option<String>, name, name_len, microphones, count,
    /// fallback, fallback_len, remembered, remembered_len)`: makes a device the source, with the
    /// microphone whose name is most like the device's as its sound.
    pub select: usize,
}

impl Cameras {
    /// Every address through `rva`.
    #[must_use]
    pub fn map(self, rva: impl Fn(usize) -> usize) -> Cameras {
        Cameras {
            state: rva(self.state),
            media: rva(self.media),
            drop_media: rva(self.drop_media),
            select: rva(self.select),
        }
    }
}

/// What a camera as the source needs, or the part that was not found. All of it is read from the
/// click on a source, the caller of `go.start_as` that asks for the devices.
pub fn cameras(ix: &Index<'_>, go: &GoLive) -> Found<Cameras> {
    let start = ix.func(go.start_as)?;
    let state = state_getter(&start.steps())
        .ok_or("go live: the start reads the window's settings in a way not known")?;

    let click = start
        .callers()
        .filter(|f| after_voice(&f.calls(), go).is_some())
        .one("go live: the click on a source")?;
    let media = after_voice(&click.calls(), go).ok_or("go live: the click reads no devices")?;
    let steps = click.steps();
    let mut selects = click
        .calls_at()
        .into_iter()
        .filter(|&(site, _)| passes_settings(&steps, site))
        .map(|(_, callee)| callee)
        .filter(|&callee| {
            ix.func(callee).is_ok_and(|f| {
                let args = stack_args_before_first_call(&f.steps());
                [0x28, 0x30, 0x48].iter().all(|at| args.contains(at))
            })
        })
        .collect::<Vec<_>>();
    selects.sort_unstable();
    selects.dedup();
    let [select] = selects[..] else {
        return Err(format!(
            "go live: {} selections in the click on a source, not 1",
            selects.len()
        ));
    };

    let mut drops = ix
        .func(media)?
        .callers()
        .iter()
        .flat_map(Func::calls)
        .collect::<Vec<_>>();
    drops.sort_unstable();
    drops.dedup();
    drops.retain(|&callee| drops_devices(ix, callee));
    let [drop_media] = drops[..] else {
        return Err(format!(
            "go live: {} drops of the three lists of devices, not 1",
            drops.len()
        ));
    };
    Ok(Cameras {
        state,
        media,
        drop_media,
        select,
    })
}

/// The first function the start calls, when what it answers is the window's state: the second
/// call copies the settings at [`SETTINGS`], and [`NO_SETTINGS`] in their first word ends it.
fn state_getter(steps: &[Step]) -> Option<usize> {
    let calls = steps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match s.op {
            Op::Call(to) => Some((i, to)),
            _ => None,
        })
        .take(3)
        .collect::<Vec<_>>();
    let [(first, getter), (second, _), (third, _)] = calls[..] else {
        return None;
    };
    let field = steps[first..second]
        .iter()
        .any(|s| matches!(s.op, Op::Offset { offset, .. } if offset == SETTINGS.cast_signed()));
    let none = steps[second..third]
        .iter()
        .any(|s| matches!(s.op, Op::CmpMem { size: 8, value, .. } if value == NO_SETTINGS as u64));
    (field && none).then_some(getter)
}

/// What is called next after the two getters of the voice state.
fn after_voice(calls: &[usize], go: &GoLive) -> Option<usize> {
    calls
        .windows(3)
        .find(|w| w[0] == go.voice_global && w[1] == go.voice_state)
        .map(|w| w[2])
}

/// Whether the call at `site` gets [`SETTINGS`] of something as its first argument.
fn passes_settings(steps: &[Step], site: usize) -> bool {
    let arg = Isa::X86_64 { win64: true }.arg(0);
    let Some(at) = steps.iter().position(|s| s.at == site) else {
        return false;
    };
    steps[..at]
        .iter()
        .rev()
        .take_while(|s| !matches!(s.op, Op::Call(_)))
        .find(|s| arg.is_some_and(|reg| s.writes & (1 << reg) != 0))
        .is_some_and(
            |s| matches!(s.op, Op::Offset { offset, .. } if offset == SETTINGS.cast_signed()),
        )
}

/// Whether `func` drops the three lists of devices at their places, each with the one function
/// that drops a `Vec` of two `String`s an element.
fn drops_devices(ix: &Index<'_>, func: usize) -> bool {
    let Ok(func) = ix.func(func) else {
        return false;
    };
    let Some(list) = three_lists(&func.steps()) else {
        return false;
    };
    let Ok(list) = ix.func(list) else {
        return false;
    };
    // The elements' drop is a function of its own, or in the list's.
    std::iter::once(list.steps())
        .chain(
            list.calls()
                .first()
                .and_then(|&f| ix.func(f).ok())
                .map(|f| f.steps()),
        )
        .any(|steps| {
            let has = |by: usize| {
                steps.iter().any(
                    |s| matches!(s.op, Op::Offset { offset, .. } if offset == by.cast_signed()),
                )
            };
            has(DEVICE) && has(DEVICE_NAME)
        })
}

/// The function called with [`MICROPHONES`], [`SPEAKERS`] and [`CAMERAS`] of one thing, in turn.
fn three_lists(steps: &[Step]) -> Option<usize> {
    let arg = Isa::X86_64 { win64: true }.arg(0);
    let mut at = None;
    let mut calls = Vec::new();
    for s in steps {
        match s.op {
            Op::Offset { reg, offset, .. } if Some(reg) == arg => at = Some(offset),
            Op::Call(to) => calls.push((at.take(), to)),
            _ => {}
        }
    }
    let want = [MICROPHONES, SPEAKERS, CAMERAS].map(|at| Some(at.cast_signed()));
    calls
        .windows(3)
        .find(|w| w[0].1 == w[1].1 && w[1].1 == w[2].1 && [w[0].0, w[1].0, w[2].0] == want)
        .map(|w| w[0].1)
}

fn starts<'a, 'ix: 'a>(funcs: impl Iterator<Item = &'a Func<'ix>>) -> BTreeSet<usize> {
    funcs.map(|f| f.start).collect()
}

/// The voice global, voice state and stop of the voice panel's button: it calls, in this order,
/// the two getters, a stop and an opener.
fn button(calls: &[usize], stops: &BTreeSet<usize>, opens: &BTreeSet<usize>) -> Option<[usize; 3]> {
    match *calls {
        [global, state, stop, open, ..] if stops.contains(&stop) && opens.contains(&open) => {
            Some([global, state, stop])
        }
        _ => None,
    }
}

/// Whether these steps write the word 1 (the screens tab) at [`TAB`] of the options.
fn opens_on_screens(steps: &[Step]) -> bool {
    steps.iter().any(|s| {
        matches!(
            s.op,
            Op::Store {
                value: Value::Imm(1),
                offset: TAB,
                size: 2,
                ..
            }
        )
    })
}

/// The arguments a function loads from its caller's stack before its first call, as offsets
/// from the stack pointer at entry (0x28 is the fifth argument).
fn stack_args_before_first_call(steps: &[Step]) -> Vec<isize> {
    let win64 = Isa::X86_64 { win64: true };
    let sp = win64.sp();
    // The stack pointer now, and the frame pointer once set, against the entry's.
    let mut depth = 0;
    let mut frame: Option<(Reg, isize)> = None;
    let mut args = Vec::new();
    for step in steps {
        match step.op {
            Op::Call(_) => break,
            Op::Offset { reg, base, offset } if base == sp => {
                if reg == sp {
                    depth += offset;
                } else if frame.is_none() {
                    frame = Some((reg, depth + offset));
                }
            }
            Op::Load { base, offset, .. } => {
                if let Some((_, at)) = frame.filter(|&(reg, _)| reg == base)
                    && at + offset > 0
                {
                    args.push(at + offset);
                }
            }
            _ => {}
        }
        if let Some((reg, by)) = step.writeback
            && reg == sp
        {
            depth += by;
        }
    }
    args.sort_unstable();
    args.dedup();
    args
}

/// Whether the stop function reads the connection's answer at [`CONNECTED`], [`CHANNEL`] and
/// [`CONNECTION_TEXT`], and the own stream's as an `Option<String>` (`-1` for none).
fn reads_as_known(steps: &[Step], connection: usize, own_stream: usize) -> bool {
    let call = |to| steps.iter().position(|s| s.op == Op::Call(to));
    let (Some(first), Some(second)) = (call(connection), call(own_stream)) else {
        return false;
    };
    if first >= second {
        return false;
    }
    let win64 = Isa::X86_64 { win64: true };
    // `lea reg, [frame + at]`, the last before the call at `end` that is not an argument moved.
    let slots = |range: std::ops::Range<usize>| {
        steps[range]
            .iter()
            .filter_map(|s| match s.op {
                Op::Offset { reg, base, offset } if base != win64.sp() => Some((reg, base, offset)),
                _ => None,
            })
            .next_back()
    };
    let (Some((reg, frame, out)), Some((key_reg, key_frame, key))) =
        (slots(0..first), slots(first..second))
    else {
        return false;
    };
    let field = |n: usize| out + n.cast_signed();
    let between = &steps[first..second];
    let after = &steps[second..];
    let tested = between.iter().any(|s| {
        matches!(s.op, Op::CmpMem { base, offset, size: 4, value: 1 }
            if (base == reg && offset == CONNECTED.cast_signed())
                || (base == frame && offset == field(CONNECTED)))
    });
    let channel = between.iter().any(|s| {
        matches!(s.op, Op::Load { reg, base, offset, size: 8 }
            if Some(reg) == win64.arg(2) && base == frame && offset == field(CHANNEL))
    });
    let none_at = |at: isize| {
        after.iter().any(|s| {
            matches!(s.op, Op::CmpMem { base, offset, size: 8, value: u64::MAX }
                if base == frame && offset == at)
        })
    };
    tested
        && channel
        && Some(key_reg) == win64.arg(0)
        && key_frame == frame
        && none_at(key)
        && none_at(field(CONNECTION_TEXT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, image},
        },
    };

    fn steps(bytes: &[u8]) -> Vec<Step> {
        let img = image(Format::Pe, bytes.to_vec());
        op::decode(&img, Isa::X86_64 { win64: true }, BASE, BASE + bytes.len())
    }

    #[test]
    fn only_a_word_of_one_opens_the_screens() {
        // mov word [rcx+60h], imm16
        assert!(opens_on_screens(&steps(&[0x66, 0xc7, 0x41, 0x60, 1, 0])));
        assert!(!opens_on_screens(&steps(&[0x66, 0xc7, 0x41, 0x60, 0, 0])));
        assert!(!opens_on_screens(&steps(&[0x66, 0xc7, 0x41, 0x50, 1, 0])));
    }

    /// `push rbp; push rbx; sub rsp, 88h; lea rbp, [rsp+80h]`, then `mov rbx, [rbp+disp]` for
    /// each of `args` and a call.
    fn prologue(args: &[u32]) -> Vec<u8> {
        let mut code = vec![0x55, 0x53, 0x48, 0x81, 0xec, 0x88, 0, 0, 0];
        code.extend([0x48, 0x8d, 0xac, 0x24, 0x80, 0, 0, 0]);
        for at in args {
            code.extend([0x48, 0x8b, 0x9d]);
            code.extend(at.to_le_bytes());
        }
        code.extend([0xe8, 0, 0, 0, 0]);
        code
    }

    #[test]
    fn stack_arguments_are_counted_from_the_entry() {
        // Entry sp is rbp + 18h, so the fifth argument is at rbp + 40h.
        let args = |at: &[u32]| stack_args_before_first_call(&steps(&prologue(at)));
        assert_eq!(args(&[0x40]), [0x28]);
        assert_eq!(args(&[0x40, 0x48, 0x50]), [0x28, 0x30, 0x38]);
        assert!(args(&[]).is_empty());
        // A local below the entry is no argument.
        assert!(args(&[0x10]).is_empty());
    }

    #[test]
    fn the_button_is_getters_then_stop_then_open() {
        let stops = BTreeSet::from([3, 9]);
        let opens = BTreeSet::from([4]);
        assert_eq!(button(&[1, 2, 3, 4, 5], &stops, &opens), Some([1, 2, 3]));
        assert_eq!(button(&[1, 2, 4, 3], &stops, &opens), None);
        assert_eq!(button(&[1, 3, 4], &stops, &opens), None);
        assert_eq!(button(&[], &stops, &opens), None);
    }

    /// The stop function's reads, its two calls going to `BASE + 100h` and `BASE + 200h`.
    /// `flag` and `channel` are the displacements it reads them at.
    fn stop(flag: u8, channel: u8) -> Vec<u8> {
        let mut code = Vec::new();
        let call = |code: &mut Vec<u8>, to: usize| {
            let rel = (to as i64 - (code.len() as i64 + 5)) as i32;
            code.push(0xe8);
            code.extend(rel.to_le_bytes());
        };
        code.extend([0x48, 0x8d, 0x5d, 0xa0]); // lea rbx, [rbp-60h]
        code.extend([0x48, 0x89, 0xd9]); // mov rcx, rbx
        call(&mut code, 0x100);
        code.extend([0x83, 0x7b, flag, 0x01]); // cmp dword [rbx+flag], 1
        code.extend([0x4c, 0x8b, 0x45, channel]); // mov r8, [rbp+channel]
        code.extend([0x48, 0x8d, 0x4d, 0x20]); // lea rcx, [rbp+20h]
        call(&mut code, 0x200);
        code.extend([0x48, 0x83, 0x7d, 0x20, 0xff]); // cmp qword [rbp+20h], -1
        code.extend([0x48, 0x83, 0x7d, 0xc0, 0xff]); // cmp qword [rbp-40h], -1
        // The callees must be code of the image to count as calls.
        code.resize(0x300, 0xc3);
        code
    }

    #[test]
    fn the_connections_layout_is_the_one_the_stop_reads() {
        let known = |flag, channel| {
            reads_as_known(&steps(&stop(flag, channel)), BASE + 0x100, BASE + 0x200)
        };
        // -48h is -60h + 18h.
        assert!(known(0x10, 0xb8));
        assert!(!known(0x18, 0xb8), "the flag moved");
        assert!(!known(0x10, 0xc8), "the channel moved");
    }

    /// `call to` at the end of `code`, which starts at `BASE`.
    fn call(code: &mut Vec<u8>, to: usize) {
        let rel = (to as i64 - (code.len() as i64 + 5)) as i32;
        code.push(0xe8);
        code.extend(rel.to_le_bytes());
    }

    fn padded(mut code: Vec<u8>) -> Vec<Step> {
        // The callees must be code of the image to count as calls.
        code.resize(0x400, 0xc3);
        steps(&code)
    }

    #[test]
    fn the_start_names_the_getter_of_the_windows_state() {
        let start = |field: u8, none: u8| {
            let mut code = Vec::new();
            call(&mut code, 0x100);
            code.extend([0x48, 0x83, 0xc0, field]); // add rax, field
            code.extend([0x48, 0x8d, 0x4d, 0x40, 0x48, 0x89, 0xc2]); // lea rcx, [rbp+40h]; mov rdx, rax
            call(&mut code, 0x200);
            code.extend([0x48, 0x83, 0x7d, 0x40, none]); // cmp qword [rbp+40h], none
            call(&mut code, 0x300);
            state_getter(&padded(code))
        };
        assert_eq!(start(0x28, 0xfe), Some(BASE + 0x100));
        assert_eq!(start(0x30, 0xfe), None, "the settings moved");
        assert_eq!(start(0x28, 0xff), None, "none is said another way");
    }

    #[test]
    fn the_selection_gets_the_windows_settings() {
        // lea rcx, [rdi+at]; mov r8, rax; call
        let passes = |at: u8, back: bool| {
            let mut code = vec![0x48, 0x8d, 0x4f, at, 0x49, 0x89, 0xc0];
            if back {
                code.extend([0x48, 0x89, 0xd9]); // mov rcx, rbx
            }
            let site = BASE + code.len();
            call(&mut code, 0x100);
            passes_settings(&padded(code), site)
        };
        assert!(passes(0x28, false));
        assert!(!passes(0x30, false));
        assert!(!passes(0x28, true), "overwritten before the call");
    }

    #[test]
    fn three_lists_are_dropped_by_one_function() {
        let drop = |places: [u8; 3], last: usize| {
            let mut code = Vec::new();
            for (at, to) in places.into_iter().zip([0x100, 0x100, last]) {
                code.extend([0x48, 0x8d, 0x48, at]); // lea rcx, [rax+at]
                call(&mut code, to);
            }
            three_lists(&padded(code))
        };
        assert_eq!(drop([0x40, 0x58, 0x70], 0x100), Some(BASE + 0x100));
        assert_eq!(drop([0x40, 0x58, 0x78], 0x100), None);
        assert_eq!(drop([0x40, 0x58, 0x70], 0x200), None);
    }

    #[test]
    fn what_follows_the_voice_state_is_the_list_of_devices() {
        let go = GoLive {
            open: 0,
            start_as: 0,
            voice_global: 5,
            voice_state: 6,
            stop_own: 0,
            connection: 0,
            own_stream: 0,
        };
        assert_eq!(after_voice(&[1, 5, 6, 7, 8], &go), Some(7));
        assert_eq!(after_voice(&[5, 1, 6, 7], &go), None);
        assert_eq!(after_voice(&[5, 6], &go), None);
    }
}
