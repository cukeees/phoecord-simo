//! A debug probe for where the composer keeps the draft (`PHOECORD_DEBUG_COMPOSER=<marker>`).
//!
//! Off unless that variable is set to a marker of at least four characters. On each render of the
//! composer (at most once in [`EVERY`]) it walks the composer view and the entity states reached
//! from it ([`ComposerField::reached`]), reads the first [`STATE`] bytes of each, follows each word
//! that looks like a pointer into a block of [`BLOCK`] bytes, and once more from that block, and
//! logs each place where the marker's UTF-8 or UTF-16 bytes are, with the whole path: offsets and
//! entity type words, then the pointer offsets, then the offset in the block and the words beside
//! the pointer (a `String`'s length and capacity sit there). Type the marker into the composer
//! after launching with the variable set; read the `composer probe:` lines in `loader.log`.
//! Each distinct hit is logged once. The first walk is a baseline (`BASELINE` lines: the process's
//! own copy of the variable); only `HIT` lines from later walks are the draft. The composer asks
//! to be rendered again every [`EVERY`] while the probe is on, since typing re-renders only the
//! editor's own entity.

use crate::hooks::abi::Memory;
use crate::hooks::guard::LogFn;
use crate::hooks::input::{ComposerField, Inputs};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// The variable naming the marker.
pub const VAR: &str = "PHOECORD_DEBUG_COMPOSER";
/// How often a walk runs.
pub const EVERY: Duration = Duration::from_secs(3);
/// How much of each state is read.
const STATE: usize = 0x400;
/// How much of each block a pointer leads to.
const BLOCK: usize = 0x200;
/// Entities reached, and how deep.
const NODES: usize = 200;
const DEPTH: usize = 4;
/// The most block reads in one walk.
const READS: usize = 300_000;
/// The most walks that log their summary.
const SUMMARIES: u32 = 40;

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn pointer_like(word: usize) -> bool {
    word > 0x1_0000 && word < 0x8000_0000_0000 && word.is_multiple_of(8)
}

/// The probe.
pub struct ComposerProbe {
    utf8: Vec<u8>,
    utf16: Vec<u8>,
    field: ComposerField,
    seen: HashSet<String>,
    last: Option<Instant>,
    summaries: u32,
}

impl ComposerProbe {
    /// The probe the environment asks for, if it does.
    pub fn from_env() -> Option<Self> {
        Self::new(&std::env::var(VAR).ok()?)
    }

    /// A probe for `marker`; `None` when it is under four characters.
    pub fn new(marker: &str) -> Option<Self> {
        (marker.chars().count() >= 4).then(|| ComposerProbe {
            utf8: marker.as_bytes().to_vec(),
            utf16: marker.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            field: ComposerField::default(),
            seen: HashSet::new(),
            last: None,
            summaries: 0,
        })
    }

    fn hits(&self, bytes: &[u8]) -> Vec<(usize, &'static str)> {
        let mut hits = Vec::new();
        if let Some(at) = find(bytes, &self.utf8) {
            hits.push((at, "utf8"));
        }
        if let Some(at) = find(bytes, &self.utf16) {
            hits.push((at, "utf16"));
        }
        hits
    }

    /// One walk, when [`EVERY`] has passed since the last.
    ///
    /// # Safety
    /// As [`ComposerField::read`]: `view`, `app` and `window` are those of the composer's render
    /// now running, and `inputs` are the client's own functions.
    pub unsafe fn run(
        &mut self,
        inputs: &Inputs,
        mem: &dyn Memory,
        (view, app, window): (usize, usize, usize),
        log: &LogFn,
    ) {
        if self.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        // SAFETY: the caller's contract.
        let nodes = match unsafe {
            self.field
                .reached(inputs, mem, view, app, window, (DEPTH, NODES, STATE))
        } {
            Ok(nodes) => nodes,
            Err(why) => {
                if self.seen.insert(why.clone()) {
                    log(&format!("composer probe: {why}"));
                }
                return;
            }
        };
        let (mut blocks, mut reads, mut found) = (HashSet::new(), 0usize, 0usize);
        // The first walk is taken before the marker is typed: whatever it finds is the marker's
        // other copies (the process's own environment), not the draft.
        let tag = if self.summaries == 0 {
            "BASELINE (before typing: the environment's copy, not the draft)"
        } else {
            "HIT"
        };
        let mut state = vec![0u8; STATE];
        let mut block = vec![0u8; BLOCK];
        let mut inner = vec![0u8; BLOCK];
        for (label, base) in &nodes {
            if !mem.read(*base, &mut state) {
                continue;
            }
            let report = |how: String, seen: &mut HashSet<String>, found: &mut usize| {
                *found += 1;
                if seen.insert(how.clone()) {
                    log(&format!("composer probe: {tag} {how}"));
                }
            };
            for (at, form) in self.hits(&state) {
                report(
                    format!("{form} inside {label} state at +{at:#x}"),
                    &mut self.seen,
                    &mut found,
                );
            }
            for slot in (0..STATE).step_by(8) {
                let word = usize::from_le_bytes(state[slot..slot + 8].try_into().unwrap());
                if !pointer_like(word) || !blocks.insert(word) || reads >= READS {
                    continue;
                }
                reads += 1;
                if !mem.read(word, &mut block) {
                    continue;
                }
                let beside = |at: usize| {
                    let w = |i: usize| {
                        state
                            .get(i..i + 8)
                            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
                    };
                    format!(
                        "words around the pointer: [-8]={:x?} [+8]={:x?} [+16]={:x?}",
                        at.checked_sub(8).and_then(w),
                        w(at + 8),
                        w(at + 16)
                    )
                };
                for (at, form) in self.hits(&block) {
                    report(
                        format!(
                            "{form} in the block pointed to at {label} +{slot:#x}, block +{at:#x}; {}",
                            beside(slot)
                        ),
                        &mut self.seen,
                        &mut found,
                    );
                }
                for inner_slot in (0..BLOCK).step_by(8) {
                    let word2 =
                        usize::from_le_bytes(block[inner_slot..inner_slot + 8].try_into().unwrap());
                    if !pointer_like(word2) || !blocks.insert(word2) || reads >= READS {
                        continue;
                    }
                    reads += 1;
                    if !mem.read(word2, &mut inner) {
                        continue;
                    }
                    for (at, form) in self.hits(&inner) {
                        report(
                            format!(
                                "{form} two pointers deep: {label} +{slot:#x} -> block +{inner_slot:#x} -> +{at:#x}"
                            ),
                            &mut self.seen,
                            &mut found,
                        );
                    }
                }
            }
        }
        self.summaries += 1;
        if self.summaries <= SUMMARIES {
            log(&format!(
                "composer probe: walk {}: {} states, {} blocks read, {found} hits{}",
                self.summaries,
                nodes.len(),
                reads,
                if reads >= READS { " (read limit)" } else { "" }
            ));
            if self.summaries == 1 {
                for (label, base) in &nodes {
                    log(&format!("composer probe: state {base:#x} = {label}"));
                }
            }
        }
    }
}

/// The dump of the composer's `RichTextState` (`PHOECORD_DEBUG_COMPOSER` set to anything): every
/// [`DUMP_EVERY`], hex of the state, of what each pointer-like word in it points at, and of the
/// block at `+0xb8` with what its pointers point at, 32 bytes a line, as `composer dump:` lines.
pub struct ComposerDump {
    field: ComposerField,
    last: Option<Instant>,
    runs: u32,
}

/// How often the dump is made, and how many times.
const DUMP_EVERY: Duration = Duration::from_secs(5);
const DUMPS: u32 = 12;
/// The state's bytes dumped, the bytes behind each pointer, the block's bytes.
const DUMP_STATE: usize = 0x200;
const DUMP_BEHIND: usize = 0x40;
/// Where the state holds the block the draft was seen behind.
const DUMP_BLOCK_AT: usize = 0xb8;

impl ComposerDump {
    /// The dump the environment asks for: the variable set to anything non-empty.
    pub fn from_env() -> Option<Self> {
        std::env::var(VAR).ok().filter(|v| !v.is_empty())?;
        Some(ComposerDump {
            field: ComposerField::default(),
            last: None,
            runs: 0,
        })
    }

    /// Hex lines of `len` bytes at `addr`, 32 a line; `??` where unreadable.
    fn hex(mem: &dyn Memory, addr: usize, len: usize) -> Vec<String> {
        (0..len)
            .step_by(32)
            .map(|at| {
                let mut line = [0u8; 32];
                let n = 32.min(len - at);
                let text = if mem.read(addr + at, &mut line[..n]) {
                    line[..n]
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                } else {
                    "??".repeat(n)
                };
                format!("{:#x}+{at:#05x}: {text}", addr)
            })
            .collect()
    }

    /// The pointer-like words of the first `len` bytes at `addr`, each once.
    fn pointers(
        mem: &dyn Memory,
        addr: usize,
        len: usize,
        seen: &mut HashSet<usize>,
    ) -> Vec<usize> {
        (0..len)
            .step_by(8)
            .filter_map(|at| mem.word(addr + at).map(|w| (at, w)))
            .filter(|(_, w)| *w > 0x1_0000 && *w < 0x8000_0000_0000 && seen.insert(*w))
            .map(|(_, w)| w)
            .collect()
    }

    /// One dump, when [`DUMP_EVERY`] has passed.
    ///
    /// # Safety
    /// As [`ComposerProbe::run`].
    pub unsafe fn run(
        &mut self,
        inputs: &Inputs,
        mem: &dyn Memory,
        (view, app, window): (usize, usize, usize),
        log: &LogFn,
    ) {
        if self.runs >= DUMPS || self.last.is_some_and(|t| t.elapsed() < DUMP_EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        // SAFETY: the caller's contract.
        let read = unsafe { self.field.read(inputs, mem, view, app, window) };
        // SAFETY: as above.
        let Some(state) = (unsafe { self.field.rich_state(mem, view, app) }) else {
            log(&format!(
                "composer dump: no rich text state yet ({read:?}; path {:?})",
                self.field.describe()
            ));
            return;
        };
        self.runs += 1;
        let mut out = vec![format!(
            "composer dump {}: rich text state at {state:#x}, path {:?}, read {read:?}",
            self.runs,
            self.field.describe()
        )];
        let mut seen = HashSet::new();
        out.push("-- state".to_owned());
        out.extend(Self::hex(mem, state, DUMP_STATE));
        for target in Self::pointers(mem, state, DUMP_STATE, &mut seen) {
            out.push(format!("-- behind a pointer in the state: {target:#x}"));
            out.extend(Self::hex(mem, target, DUMP_BEHIND));
        }
        if let Some(block) = mem.word(state + DUMP_BLOCK_AT).filter(|b| *b > 0x1_0000) {
            out.push(format!("-- block at state+{DUMP_BLOCK_AT:#x}: {block:#x}"));
            out.extend(Self::hex(mem, block, DUMP_STATE));
            for target in Self::pointers(mem, block, DUMP_STATE, &mut seen) {
                out.push(format!("-- behind a pointer in the block: {target:#x}"));
                out.extend(Self::hex(mem, target, DUMP_BEHIND));
            }
        } else {
            out.push(format!("-- no block at state+{DUMP_BLOCK_AT:#x}"));
        }
        for line in out {
            log(&format!("composer dump: {line}"));
        }
        if self.runs <= STATES_RUNS {
            // SAFETY: as above.
            unsafe { self.states(inputs, mem, (view, app, window), log) };
        }
    }

    /// Every entity state reached from the view ([`STATES_DEPTH`] deep, [`STATES_NODES`] at most):
    /// its first [`STATES_BYTES`] bytes, and 0x40 bytes behind each word that points into the
    /// same heap region as the state (once each), so that two dumps, one with the composer empty
    /// and one with text typed, can be diffed for the words that changed.
    ///
    /// # Safety
    /// As [`ComposerDump::run`].
    unsafe fn states(
        &mut self,
        inputs: &Inputs,
        mem: &dyn Memory,
        (view, app, window): (usize, usize, usize),
        log: &LogFn,
    ) {
        // SAFETY: the caller's contract.
        let nodes = match unsafe {
            self.field.reached(
                inputs,
                mem,
                view,
                app,
                window,
                (STATES_DEPTH, STATES_NODES, STATES_BYTES),
            )
        } {
            Ok(nodes) => nodes,
            Err(why) => return log(&format!("composer dump: states: {why}")),
        };
        let mut seen = HashSet::new();
        for (label, state) in &nodes {
            log(&format!(
                "composer dump: == entity state {state:#x} ({label}), dump {}",
                self.runs
            ));
            for line in Self::hex(mem, *state, STATES_BYTES) {
                log(&format!("composer dump: {line}"));
            }
            for target in Self::pointers(mem, *state, STATES_BYTES, &mut seen) {
                if target >> 32 != state >> 32 {
                    continue;
                }
                log(&format!(
                    "composer dump: -- behind {target:#x} (from {state:#x})"
                ));
                for line in Self::hex(mem, target, DUMP_BEHIND) {
                    log(&format!("composer dump: {line}"));
                }
            }
        }
    }
}

/// One place the marker probe found the typed text: the entity (its label with each type cut to
/// eight hex digits), then the offset in its state of a pointer to a block, the offset in that
/// block of a pointer to the final data, and the offset in the final data the marker was seen at.
struct Target {
    entity: &'static str,
    state_at: usize,
    block_at: usize,
    data_at: usize,
}

const TARGETS: [Target; 7] = [
    Target {
        entity: "view +0x0 => ent b32932c3",
        state_at: 0x150,
        block_at: 0x130,
        data_at: 0x160,
    },
    Target {
        entity: "view +0x0 => ent b32932c3",
        state_at: 0x250,
        block_at: 0x30,
        data_at: 0x1c0,
    },
    Target {
        entity: "view +0x0 => ent b32932c3",
        state_at: 0x250,
        block_at: 0x98,
        data_at: 0x180,
    },
    Target {
        entity: "view +0x0 => ent b32932c3 +0x30 => ent 8814a353",
        state_at: 0x210,
        block_at: 0x88,
        data_at: 0x10,
    },
    Target {
        entity: "view +0x0 => ent b32932c3 +0x30 => ent 8814a353",
        state_at: 0x210,
        block_at: 0x70,
        data_at: 0xf0,
    },
    Target {
        entity: "view +0x60 => ent c3d07de2",
        state_at: 0x18,
        block_at: 0x18,
        data_at: 0x141,
    },
    Target {
        entity: "view +0x0 => ent b32932c3 +0x1b8 => ent 3e09c2ee",
        state_at: 0x3e8,
        block_at: 0x8,
        data_at: 0x48,
    },
];

/// A label with every entity type word cut to its first eight hex digits.
fn short_label(label: &str) -> String {
    let mut after_ent = false;
    label
        .split(' ')
        .map(|t| {
            let cut = if after_ent {
                t.split('/').next().unwrap_or(t).chars().take(8).collect()
            } else {
                t.to_owned()
            };
            after_ent = t == "ent";
            cut
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The targeted dump (`PHOECORD_DEBUG_COMPOSER` set): every [`EVERY`], for each of [`TARGETS`]
/// (the entity re-resolved from the live view each round), the block the state points at
/// (0x200 bytes), the three words before the final pointer's slot (length, capacity, count),
/// the final data's bytes and whether they start with the marker, as `composer targeted:` lines.
pub struct ComposerTargeted {
    field: ComposerField,
    marker: String,
    last: Option<Instant>,
    runs: u32,
}

/// How many rounds are logged.
const TARGETED_RUNS: u32 = 40;
/// Bytes of the final data dumped.
const FINAL: usize = 0x80;

impl ComposerTargeted {
    /// The dump the environment asks for: the variable set to anything non-empty (the marker).
    pub fn from_env() -> Option<Self> {
        let marker = std::env::var(VAR).ok().filter(|v| !v.is_empty())?;
        Some(ComposerTargeted {
            field: ComposerField::default(),
            marker,
            last: None,
            runs: 0,
        })
    }

    /// One round, when [`EVERY`] has passed.
    ///
    /// # Safety
    /// As [`ComposerProbe::run`].
    pub unsafe fn run(
        &mut self,
        inputs: &Inputs,
        mem: &dyn Memory,
        (view, app, window): (usize, usize, usize),
        log: &LogFn,
    ) {
        if self.runs >= TARGETED_RUNS || self.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        // SAFETY: the caller's contract.
        let nodes = match unsafe {
            self.field
                .reached(inputs, mem, view, app, window, (DEPTH, NODES, 0x400))
        } {
            Ok(nodes) => nodes,
            Err(why) => return log(&format!("composer targeted: {why}")),
        };
        self.runs += 1;
        let n = self.runs;
        let utf8 = self.marker.as_bytes().to_vec();
        let utf16: Vec<u8> = self
            .marker
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        log(&format!(
            "composer targeted: round {n}, view {view:#x}, {} entities reached",
            nodes.len()
        ));
        for (i, t) in TARGETS.iter().enumerate() {
            let tag = format!(
                "composer targeted: round {n} path {i} [{} +{:#x} -> block +{:#x} -> +{:#x}]",
                t.entity, t.state_at, t.block_at, t.data_at
            );
            let Some((_, state)) = nodes.iter().find(|(l, _)| short_label(l) == t.entity) else {
                log(&format!("{tag}: entity not reached"));
                continue;
            };
            let Some(block) = mem.word(state + t.state_at).filter(|b| *b > 0x1_0000) else {
                log(&format!(
                    "{tag}: no block pointer at state+{:#x}",
                    t.state_at
                ));
                continue;
            };
            let Some(data) = mem.word(block + t.block_at).filter(|b| *b > 0x1_0000) else {
                log(&format!(
                    "{tag}: no data pointer at block+{:#x}",
                    t.block_at
                ));
                continue;
            };
            let mut bytes = [0u8; FINAL];
            let readable = mem.read(data + t.data_at, &mut bytes);
            let form = if !readable {
                "unreadable"
            } else if bytes.starts_with(&utf8) {
                "STARTS WITH MARKER (utf8)"
            } else if bytes.starts_with(&utf16) {
                "STARTS WITH MARKER (utf16)"
            } else if find(&bytes, &utf8).is_some() || find(&bytes, &utf16).is_some() {
                "marker later in the bytes"
            } else {
                "no marker"
            };
            let before: Vec<String> = (1..=3)
                .rev()
                .map(|k| {
                    mem.word(block + t.block_at - 8 * k.min(t.block_at / 8))
                        .map_or("??".to_owned(), |w| format!("{w:#x}"))
                })
                .collect();
            log(&format!(
                "{tag}: state {state:#x} block {block:#x} data {data:#x}; {form}; \
                 words before the slot (-0x18,-0x10,-0x8): {}",
                before.join(" ")
            ));
            log(&format!("{tag}: block"));
            for line in ComposerDump::hex(mem, block, BLOCK) {
                log(&format!("composer targeted: {line}"));
            }
            log(&format!("{tag}: final bytes"));
            for line in ComposerDump::hex(mem, data + t.data_at, FINAL) {
                log(&format!("composer targeted: {line}"));
            }
        }
    }
}

/// The entity-states dump: how deep, how many states, bytes of each, and for how many dumps.
const STATES_DEPTH: usize = 3;
const STATES_NODES: usize = 60;
const STATES_BYTES: usize = 0x400;
const STATES_RUNS: u32 = 6;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_under_four_characters_leaves_the_probe_off() {
        assert!(ComposerProbe::new("abc").is_none());
        assert!(ComposerProbe::new("zzqq1234").is_some());
    }

    #[test]
    fn the_marker_is_found_as_utf8_and_as_utf16() {
        let probe = ComposerProbe::new("zzqq").unwrap();
        let mut bytes = vec![0u8; 16];
        bytes.extend(b"zzqq");
        assert_eq!(probe.hits(&bytes), [(16, "utf8")]);
        let wide: Vec<u8> = "xzzqq".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(probe.hits(&wide), [(2, "utf16")]);
        assert!(probe.hits(&[0u8; 32]).is_empty());
    }

    #[test]
    fn labels_are_cut_to_eight_hex_digits_per_type() {
        assert_eq!(
            short_label(
                "view +0x0 => ent b32932c3c66b4677/4a155302d871b266 +0x30 => ent 8814a3531c102f7d/ab5a00f760e83a32"
            ),
            "view +0x0 => ent b32932c3 +0x30 => ent 8814a353"
        );
        assert_eq!(short_label("view"), "view");
    }

    #[test]
    fn hex_lines_are_32_bytes_and_pointers_are_found_once() {
        struct All;
        impl Memory for All {
            fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
                // SAFETY: the test reads its own array.
                unsafe {
                    std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
                };
                true
            }
        }
        let words = [0x1122u64, 0x7000_0000_1000, 0x7000_0000_1000, 0];
        let at = words.as_ptr() as usize;
        let lines = ComposerDump::hex(&All, at, 32);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("2211000000000000"));
        let mut seen = HashSet::new();
        assert_eq!(
            ComposerDump::pointers(&All, at, 32, &mut seen),
            [0x7000_0000_1000]
        );
    }
}
