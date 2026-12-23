//! The voice channel join a sidebar click reaches, which VoiceChatDoubleClick takes (third-party
//! code, EUPL-1.2: see LICENSES/).
//!
//! A sidebar voice channel click reaches one function that loads the `"join voice"` label. From
//! 2.0 that function starts the `run<account_join_op_then<join_voice_channel_with>>` op itself, a
//! few calls up from the op, and takes the channel id as `arg1`. Before 2.0 it calls a direct
//! `join_voice_channel` function, two calls up from its `account_op_async` op, which takes the
//! channel id as `arg4`. Either returns `()` and owns nothing, so returning early cancels the
//! join.

use std::collections::{BTreeSet, HashSet};

use crate::{
    Found,
    index::{Func, Index},
    locate::stack_arity,
};

/// Prefix of the `run<account_join_op_then<join_voice_channel_with<...>>>` type name, from 2.0.
const JOIN_VOICE_RUN_OP: &[u8] = b"discord_desktop_voice::voice::op_runner::run<discord_desktop_voice::voice::op_runner::account_join_op_then<discord_desktop_voice::voice::joins::join_voice_channel_with";
/// Prefix of the `account_op_async<join_voice_channel<...>>` type name, before 2.0.
const JOIN_VOICE_OP: &[u8] = b"discord_desktop_voice::voice::op_runner::account_op_async<discord_desktop_voice::voice::joins::join_voice_channel";
/// Prefix of the `account_op_async<account_op_then<join_voice_channel<...>>>` type name, before
/// 2.0.
const JOIN_VOICE_THEN_OP: &[u8] = b"discord_desktop_voice::voice::op_runner::account_op_async<discord_desktop_voice::voice::op_runner::account_op_then<discord_desktop_voice::voice::joins::join_voice_channel";
/// The location string passed by user-initiated voice channel joins.
const JOIN_VOICE_LABEL: &[u8] = b"join voice";
/// Calls between the 2.0 op and the function loading the label: three on Windows and Linux, four
/// on macOS arm64.
const MAX_RUN_HOPS: usize = 4;
/// Most argument words the loader's detour forwards.
pub const MAX_JOIN_ARGS: usize = 6;

/// The join functions a sidebar voice channel click reaches.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceJoin {
    /// Join functions taking at most six arguments, as RVAs once [`crate::targets::Targets`]
    /// has them; the target channel id is the argument at `channel_arg`.
    pub joins: Vec<usize>,
    /// Argument index of the channel id: 1 from 2.0, 4 before.
    pub channel_arg: usize,
}

/// Locates the join functions a sidebar voice channel click reaches.
pub fn voice_join(ix: &Index<'_>) -> Found<VoiceJoin> {
    let labelled = ix
        .literal(JOIN_VOICE_LABEL)
        .iter()
        .map(|func| func.start)
        .collect::<HashSet<_>>();
    if labelled.is_empty() {
        return Err("no function loads the \"join voice\" label".to_owned());
    }
    let joins = run_joins(ix, &labelled)?;
    if !joins.is_empty() {
        return Ok(VoiceJoin {
            joins,
            channel_arg: 1,
        });
    }
    let joins = async_joins(ix, &labelled)?;
    if !joins.is_empty() {
        return Ok(VoiceJoin {
            joins,
            channel_arg: 4,
        });
    }
    Err("no \"join voice\" function reaches a join_voice_channel op".to_owned())
}

/// From 2.0, the functions loading the label found by walking up from the op, stopping at each.
fn run_joins(ix: &Index<'_>, labelled: &HashSet<usize>) -> Found<Vec<usize>> {
    let mut joins = BTreeSet::new();
    let mut seen = HashSet::new();
    let mut frontier = ix
        .literal(JOIN_VOICE_RUN_OP)
        .iter()
        .copied()
        .collect::<Vec<_>>();
    for _ in 0..MAX_RUN_HOPS {
        let mut next = Vec::new();
        for func in &frontier {
            for caller in func.callers().iter() {
                if !seen.insert(caller.start) {
                    continue;
                }
                if labelled.contains(&caller.start) {
                    check_arity(ix, caller)?;
                    joins.insert(caller.start);
                } else {
                    next.push(*caller);
                }
            }
        }
        frontier = next;
    }
    Ok(joins.into_iter().collect())
}

/// Before 2.0, `op -> builder -> join`, where the join's only caller loads the label.
fn async_joins(ix: &Index<'_>, labelled: &HashSet<usize>) -> Found<Vec<usize>> {
    let mut joins = BTreeSet::new();
    for op in ix
        .literal(JOIN_VOICE_OP)
        .iter()
        .chain(ix.literal(JOIN_VOICE_THEN_OP).iter())
    {
        for builder in op.callers().iter() {
            for join in builder.callers().iter() {
                let parents = join.callers();
                if !parents
                    .iter()
                    .any(|parent| labelled.contains(&parent.start))
                {
                    continue;
                }
                if parents.len() != 1 {
                    return Err(format!(
                        "voice join at {:#x} has {} callers, refusing a shared target",
                        join.start,
                        parents.len()
                    ));
                }
                check_arity(ix, join)?;
                joins.insert(join.start);
            }
        }
    }
    Ok(joins.into_iter().collect())
}

fn check_arity(ix: &Index<'_>, func: &Func<'_>) -> Found<()> {
    match stack_arity(ix, func) {
        Some(arity) if arity > MAX_JOIN_ARGS => Err(format!(
            "voice join at {:#x} takes {arity} arguments, expected at most {MAX_JOIN_ARGS}",
            func.start
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{DataHits, Format, Image, Pdata, Segment};
    use crate::index::Isa;
    use std::borrow::Cow;

    const BASE: usize = 0x1_4000_0000;
    const TEXT: usize = BASE + 0x1000;
    const DATA: usize = BASE + 0x8000;
    const PDATA: usize = BASE + 0x9000;
    /// Room for one stand-in function per slot.
    const SLOT: usize = 0x80;
    /// Where each string sits in the data segment, far enough apart to be separate literals.
    const RUN_AT: usize = 0x000;
    const LABEL_AT: usize = 0x400;
    const OP_AT: usize = 0x800;
    const THEN_AT: usize = 0xC00;

    /// Code with `rel32` operands resolved against where it sits.
    struct Code {
        at: usize,
        bytes: Vec<u8>,
    }

    impl Code {
        fn new(slot: usize) -> Code {
            Code {
                at: TEXT + slot * SLOT,
                bytes: Vec::new(),
            }
        }
        fn rel(mut self, opcode: &[u8], target: usize) -> Code {
            self.bytes.extend_from_slice(opcode);
            let next = self.at + self.bytes.len() + 4;
            self.bytes
                .extend((target as i64 - next as i64).to_le_bytes()[..4].iter());
            self
        }
        fn call(self, slot: usize) -> Code {
            self.rel(&[0xE8], TEXT + slot * SLOT)
        }
        /// `lea rdx, [rip + target]`.
        fn lea(self, data_at: usize) -> Code {
            self.rel(&[0x48, 0x8D, 0x15], DATA + data_at)
        }
        fn ret(mut self) -> Code {
            self.bytes.push(0xC3);
            self
        }
    }

    /// A stand-in client: `funcs` laid out one per slot, the four strings in data.
    fn index(funcs: Vec<Code>) -> &'static Index<'static> {
        let mut text = vec![0xCCu8; funcs.len() * SLOT];
        let mut pdata = Vec::new();
        for f in &funcs {
            let off = f.at - TEXT;
            text[off..off + f.bytes.len()].copy_from_slice(&f.bytes);
            pdata.extend(((f.at - BASE) as u32).to_le_bytes());
            pdata.extend(((f.at + f.bytes.len() - BASE) as u32).to_le_bytes());
            pdata.extend(0u32.to_le_bytes());
        }
        let mut data = vec![0u8; 0x1000];
        for (at, s) in [
            (RUN_AT, JOIN_VOICE_RUN_OP),
            (LABEL_AT, JOIN_VOICE_LABEL),
            (OP_AT, JOIN_VOICE_OP),
            (THEN_AT, JOIN_VOICE_THEN_OP),
        ] {
            data[at..at + s.len()].copy_from_slice(s);
        }
        let len = pdata.len();
        let seg = |addr, bytes: Vec<u8>, executable| Segment {
            addr,
            bytes: Cow::Owned(bytes),
            executable,
            writable: false,
        };
        let image = Box::leak(Box::new(Image {
            path: "mock.exe".into(),
            format: Format::Pe,
            build_id: None,
            segments: vec![
                seg(TEXT, text, true),
                seg(DATA, data, false),
                seg(PDATA, pdata, false),
            ],
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: Pdata::new(0x8664, BASE, PDATA, len),
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        }));
        Box::leak(Box::new(Index::new(image, Isa::X86_64 { win64: true })))
    }

    fn addr(slot: usize) -> usize {
        TEXT + slot * SLOT
    }

    /// Phoenix 2.0.x: the label function calls the run op through two hops.
    fn run_client(extra: Vec<Code>) -> &'static Index<'static> {
        let mut funcs = vec![
            // 0: the op
            Code::new(0).lea(RUN_AT).ret(),
            // 1, 2: hops
            Code::new(1).call(0).ret(),
            Code::new(2).call(1).ret(),
            // 3: the join, which loads the label
            Code::new(3).lea(LABEL_AT).call(2).ret(),
            // 4: the sidebar click
            Code::new(4).call(3).ret(),
            // 5: another function that loads the label and reaches no op
            Code::new(5).lea(LABEL_AT).ret(),
        ];
        funcs.extend(extra);
        index(funcs)
    }

    #[test]
    fn from_two_zero_the_join_is_the_label_function_above_the_run_op() {
        let found = voice_join(run_client(Vec::new())).unwrap();
        assert_eq!(
            found,
            VoiceJoin {
                joins: vec![addr(3)],
                channel_arg: 1
            }
        );
    }

    #[test]
    fn the_walk_stops_at_the_label_function() {
        // A second label function above the first is never taken: the walk stops at the lower.
        let ix = run_client(vec![Code::new(6).lea(LABEL_AT).call(3).ret()]);
        assert_eq!(voice_join(ix).unwrap().joins, vec![addr(3)]);
    }

    #[test]
    fn a_label_with_no_op_is_a_miss_with_its_reason() {
        let ix = index(vec![Code::new(0).lea(LABEL_AT).ret()]);
        let err = voice_join(ix).unwrap_err();
        assert!(err.contains("reaches a join_voice_channel op"), "{err}");
    }

    #[test]
    fn no_label_is_a_miss() {
        let ix = index(vec![Code::new(0).lea(RUN_AT).ret()]);
        let err = voice_join(ix).unwrap_err();
        assert!(err.contains("\"join voice\" label"), "{err}");
    }

    /// Before 2.0: `op -> builder -> join`, and the join's one caller loads the label.
    fn async_client(parents: usize) -> &'static Index<'static> {
        let mut funcs = vec![
            Code::new(0).lea(OP_AT).ret(),
            Code::new(1).call(0).ret(),
            Code::new(2).call(1).ret(),
            Code::new(3).lea(LABEL_AT).call(2).ret(),
        ];
        for slot in 4..3 + parents {
            funcs.push(Code::new(slot).lea(LABEL_AT).call(2).ret());
        }
        index(funcs)
    }

    #[test]
    fn before_two_zero_the_join_is_found_with_the_channel_at_argument_four() {
        let found = voice_join(async_client(1)).unwrap();
        assert_eq!(
            found,
            VoiceJoin {
                joins: vec![addr(2)],
                channel_arg: 4
            }
        );
    }

    #[test]
    fn a_shared_join_is_refused() {
        let err = voice_join(async_client(2)).unwrap_err();
        assert!(err.contains("2 callers"), "{err}");
    }
}
