//! What RoleColorEverywhere's `voiceUsers` hooks in Discord's new channel list (P.97): the render
//! of a voice user's name there (`discord_desktop_channel_list::mana_list`). The classic list's
//! rows are built by [`super::voice_user_row`]. Read on Stable 2.0.101989 (probe v30, 2026-12-22);
//! Canary 2.0.102113 has the same code. Stable 2.0.101652 has no such function.
//!
//! - it is the one function loading `voice-user-name-leaf` without `voice-user-name-box`;
//! - `render(out, self, window, cx) -> out`, all in registers. Its first call is the theme lookup
//!   the row builder calls first too, here with the fourth argument itself as the context;
//! - `self` holds the user's id at [`USER_AT`] and the server's at [`SERVER_AT`];
//! - right after the lookup it picks the palette by the theme's tag as the row builder does, but
//!   takes the address of the name's colour in each of the three (`lea`) and loads it where they
//!   meet. The colour is copied into the name's element during this call. A highlighted name and a
//!   hovered one take other slots (`+0x6ac`, `+0x6b4`).
//!
//! All addresses are image addresses; [`crate::targets::Targets`] turns them into RVAs.

use crate::{
    Found,
    index::{Index, Isa, Op, Reg, Step},
    locate::{
        stack_arity,
        voice_user_row::{NAME_BOX, NAME_LEAF, VoiceUserRow},
    },
};

/// Where the view holds its user's id.
pub const USER_AT: usize = 0x80;
/// Where the view holds its server's id.
pub const SERVER_AT: usize = 0x88;

/// Why a build without the new channel list misses, which is no fault of the locator.
pub const NO_VIEW: &str = "this build's channel list has no voice name view";

/// Where the palettes of the three theme tags sit from the inner pointer.
const PALETTES: [usize; 3] = [0, 0x70, 0x10];
/// How many steps after the theme lookup the colour's addresses are taken in.
const PICK_REACH: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceNameView {
    /// `render(out, self, window, cx) -> out`.
    pub render: usize,
    /// `theme(cx) -> &Theme`: the render's first call.
    pub theme: usize,
    /// The byte offset in the palette of the name's colour, the row builder's.
    pub name_at: usize,
}

/// The name view's render. `row` tells the theme lookup and the name's colour, which are checked
/// here: without the row builder there is no telling the name's slot from the highlight's.
///
/// x86-64 Windows only: the arguments are read as Win64 passes them.
pub fn voice_name_view(ix: &Index<'_>, row: &Found<VoiceUserRow>) -> Found<VoiceNameView> {
    if ix.isa != (Isa::X86_64 { win64: true }) {
        return Err("read on Windows x86-64 only".into());
    }
    let row = row
        .as_ref()
        .map_err(|e| format!("needs the voice user row builder: {e}"))?;
    let boxed = ix.literal(NAME_BOX);
    let views = ix
        .literal(NAME_LEAF)
        .filter(|f| boxed.iter().all(|b| b.start != f.start));
    if views.is_empty() {
        return Err(NO_VIEW.into());
    }
    let func = views.one("voice name view (voice-user-name-leaf, no voice-user-name-box)")?;
    let render = func.start;
    if let Some(args) = stack_arity(ix, &func) {
        return Err(format!(
            "the voice name view {render:#x} takes {args} arguments, not four"
        ));
    }
    let args = ix
        .isa
        .arg(0)
        .zip(ix.isa.arg(1))
        .zip(ix.isa.arg(3))
        .ok_or("no argument registers")?;
    let ((first, this), cx) = args;
    let steps = func.steps();
    if !asks_theme(&steps, row.theme, first, cx) {
        return Err(format!(
            "the voice name view {render:#x} does not ask {:#x} for its context's theme first",
            row.theme
        ));
    }
    if !takes_colour(&steps, row.theme, row.name_at) {
        return Err(format!(
            "the voice name view {render:#x} does not take the name's colour at palette +{:#x}",
            row.name_at
        ));
    }
    if !holds_ids(&steps, this) {
        return Err(format!(
            "the voice name view {render:#x} does not read its user and server where expected"
        ));
    }
    Ok(VoiceNameView {
        render,
        theme: row.theme,
        name_at: row.name_at,
    })
}

/// Whether the first call of `steps` is `theme`, with the argument `cx` as its `first`.
fn asks_theme(steps: &[Step], theme: usize, first: Reg, cx: Reg) -> bool {
    let Some(call) = steps.iter().position(|s| matches!(s.op, Op::Call(_))) else {
        return false;
    };
    let given = steps[..call]
        .iter()
        .rfind(|s| s.writes & (1 << first) != 0)
        .map(|s| s.op);
    steps[call].op == Op::Call(theme)
        && given
            == Some(Op::Move {
                dst: first,
                src: cx,
            })
}

/// Whether the colour at `name_at` is taken from each of the three palettes, into one register,
/// right after `theme` was asked for.
fn takes_colour(steps: &[Step], theme: usize, name_at: usize) -> bool {
    let Some(call) = steps.iter().position(|s| s.op == Op::Call(theme)) else {
        return false;
    };
    let taken: Vec<(Reg, Reg, isize)> = steps[call + 1..]
        .iter()
        .take(PICK_REACH)
        .filter_map(|s| match s.op {
            Op::Offset { reg, base, offset } => Some((reg, base, offset)),
            _ => None,
        })
        .collect();
    taken.iter().any(|&(to, from, _)| {
        PALETTES.iter().all(|by| {
            taken
                .iter()
                .any(|&(reg, base, at)| (reg, base) == (to, from) && at == (name_at + by) as isize)
        })
    })
}

/// Whether the ids at [`USER_AT`] and [`SERVER_AT`] are read from the argument `this`, in the
/// register it is kept in.
fn holds_ids(steps: &[Step], this: Reg) -> bool {
    let Some(kept) = steps.iter().find_map(|s| match s.op {
        Op::Move { dst, src } if src == this => Some(dst),
        _ => None,
    }) else {
        return false;
    };
    [USER_AT, SERVER_AT].iter().all(|&at| {
        steps.iter().any(|s| {
            matches!(s.op, Op::Load { base, offset, size: 8, .. }
                if base == kept && usize::try_from(offset) == Ok(at))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{DataHits, Format, Image, Segment};
    use std::borrow::Cow;

    const TEXT: usize = 0x10_0000;
    const ISA: Isa = Isa::X86_64 { win64: true };
    /// `mov rdi,rdx`, `mov r15,rcx`, `mov rcx,r9`, `call`: how the render opens on 2.0.101989.
    const OPENS: &[u8] = &[
        0x48, 0x89, 0xD7, 0x49, 0x89, 0xCF, 0x4C, 0x89, 0xC9, 0xE8, 0, 0, 0, 0,
    ];
    /// What `OPENS` calls: the next instruction, the displacement being zero.
    const THEME: usize = TEXT + OPENS.len();
    /// The three ways to the colours, without the compares and jumps between them:
    /// `lea rcx,[rax+71Ch]`, `lea rdx,[rax+26Ch]`, `lea rcx,[rax+6BCh]`, `lea rdx,[rax+20Ch]`,
    /// `lea rcx,[rax+6ACh]`, `lea rdx,[rax+1FCh]`.
    const PICKS: &[u8] = &[
        0x48, 0x8D, 0x88, 0x1C, 0x07, 0, 0, 0x48, 0x8D, 0x90, 0x6C, 0x02, 0, 0, //
        0x48, 0x8D, 0x88, 0xBC, 0x06, 0, 0, 0x48, 0x8D, 0x90, 0x0C, 0x02, 0, 0, //
        0x48, 0x8D, 0x88, 0xAC, 0x06, 0, 0, 0x48, 0x8D, 0x90, 0xFC, 0x01, 0, 0,
    ];
    /// `mov r13,[rdi+80h]`, `mov rax,[rdi+88h]`.
    const IDS: &[u8] = &[
        0x4C, 0x8B, 0xAF, 0x80, 0, 0, 0, 0x48, 0x8B, 0x87, 0x88, 0, 0, 0,
    ];

    fn steps(code: &[&[u8]]) -> Vec<Step> {
        let code = code.concat();
        let end = TEXT + code.len();
        let image = Image {
            path: "mock.exe".into(),
            format: Format::Pe,
            build_id: None,
            segments: vec![Segment {
                addr: TEXT,
                bytes: Cow::Owned(code),
                executable: true,
                writable: false,
            }],
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        crate::index::op::decode_head(&image, ISA, TEXT, end, 100)
    }

    fn arg(n: usize) -> Reg {
        ISA.arg(n).unwrap()
    }

    #[test]
    fn the_theme_is_asked_for_with_the_fourth_argument() {
        // What is called has to be code, so a `ret` stands there.
        let opens = steps(&[OPENS, &[0xC3]]);
        assert!(asks_theme(&opens, THEME, arg(0), arg(3)));
        assert!(!asks_theme(&opens, THEME + 1, arg(0), arg(3)), "another");
        // `mov rcx,[r9]` instead: the argument points to the context, as in the row builder.
        let behind: &[u8] = &[0x49, 0x8B, 0x09, 0xE8, 0, 0, 0, 0];
        let theme = TEXT + behind.len();
        assert!(!asks_theme(
            &steps(&[behind, &[0xC3]]),
            theme,
            arg(0),
            arg(3)
        ));
        assert!(!asks_theme(&steps(&[&OPENS[..9]]), THEME, arg(0), arg(3)));
    }

    #[test]
    fn the_colour_is_taken_from_all_three_palettes() {
        let view = steps(&[OPENS, PICKS]);
        assert!(takes_colour(&view, THEME, 0x1fc));
        assert!(!takes_colour(&view, THEME, 0x200));
        // Without the last palette's.
        let two = steps(&[OPENS, &PICKS[..PICKS.len() - 7]]);
        assert!(!takes_colour(&two, THEME, 0x1fc));
        assert!(!takes_colour(&steps(&[PICKS]), THEME, 0x1fc), "no lookup");
    }

    #[test]
    fn the_ids_are_read_from_the_view() {
        assert!(holds_ids(&steps(&[OPENS, IDS]), arg(1)));
        assert!(!holds_ids(&steps(&[OPENS, &IDS[..7]]), arg(1)), "no server");
        assert!(!holds_ids(&steps(&[OPENS, IDS]), arg(2)), "not the view");
    }
}
