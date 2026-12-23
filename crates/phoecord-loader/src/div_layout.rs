//! Where the running build keeps what PhoeCord writes into the `Div`s it builds.
//!
//! The functions those `Div`s are made with are found by structure, wherever their fields sit, so
//! that they were found says nothing about the offsets PhoeCord writes at. An offset is the one
//! decoded from the build's code ([`phoecord_sigs::table::elements::ElementWrites`]); without one,
//! that of a build it was read on ([`KNOWN`]); on any other build there is none, and what needs it
//! stays off.

use crate::structural::Structural;
use phoecord_sigs::table::Layouts;
use phoecord_sigs::table::elements::ElementWrites;
use std::ops::{Range, RangeInclusive};

/// In a `Div`'s interactivity: its group's name, its group hover style's name, and the byte that
/// keeps a hit from what is under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Groups {
    pub group: usize,
    pub hover: usize,
    pub blocks_hits: usize,
}

/// From the group's name to the group hover style's: one `SharedString`.
pub const NAME_LEN: usize = 24;

/// The offsets of [`KNOWN`] builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    pub click_listeners: usize,
    pub element_id: usize,
    pub groups: Groups,
}

/// 0.1.0.2208's, read live there and in 0.1.0.2498's code (`docs/re/notes`,
/// `re-2-3-4-style-and-hover-2026-11-30.md` and `re-2-4-18-click-event-2026-12-06.md`).
pub const FIRST: Known = Known {
    click_listeners: 0x2e8,
    element_id: 0x390,
    groups: Groups {
        group: 0x3b8,
        hover: 0x3d0,
        blocks_hits: 0x4df,
    },
};

/// The builds these offsets were read on, first and last of each stretch between which nothing
/// moved. The struct is Rust's own on every 64-bit system, so they hold for Linux and macOS builds
/// of the same version.
///
/// - 0.1.0.2208 to 0.1.0.2498: [`FIRST`].
/// - 2.0.101321 to 2.0.101652: decoded on Windows at both ends (`phoecord sigs`).
/// - 2.0.101989 to 2.0.102113: decoded on Windows Stable 2.0.101989, Linux Stable 2.0.101989 and
///   the Canaries 2.0.102020, 2.0.102028 and 2.0.102113.
const KNOWN: &[(RangeInclusive<[u32; 4]>, Known)] = &[
    ([0, 1, 0, 2208]..=[0, 1, 0, 2498], FIRST),
    (
        [2, 0, 101_321, 0]..=[2, 0, 101_652, 0],
        Known {
            groups: Groups {
                blocks_hits: 0x4e7,
                ..FIRST.groups
            },
            ..FIRST
        },
    ),
    (
        [2, 0, 101_989, 0]..=[2, 0, 102_113, 0],
        Known {
            element_id: 0x3c8,
            groups: Groups {
                group: 0x3f0,
                hover: 0x408,
                blocks_hits: 0x4ef,
            },
            ..FIRST
        },
    ),
];

/// The builds whose style and `Div` are laid out as PhoeCord writes them: those of [`KNOWN`], the
/// same on every one, and those between 2.0.101321 and 2.0.102113, at both ends of which they are.
const SAME_DIV: [RangeInclusive<[u32; 4]>; 2] = [
    [0, 1, 0, 2208]..=[0, 1, 0, 2498],
    [2, 0, 101_321, 0]..=[2, 0, 102_113, 0],
];

/// `2.0.101989` or `0.1.0.2498` as numbers.
fn version(build: &str) -> Option<[u32; 4]> {
    let mut version = [0u32; 4];
    let mut parts = build.split('.');
    for (slot, part) in version.iter_mut().zip(&mut parts) {
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

/// The offsets read on `build`, if it is one of [`KNOWN`].
pub fn known(build: &str) -> Option<&'static Known> {
    let version = version(build)?;
    KNOWN
        .iter()
        .find(|(builds, _)| builds.contains(&version))
        .map(|(_, known)| known)
}

/// Where a decoded interactivity field may be: inside the box, 8-byte aligned.
const FIELDS: Range<usize> = 0x100..0x1000;

fn field(at: &usize) -> bool {
    FIELDS.contains(at) && at.is_multiple_of(8)
}

/// The click listeners' `Vec` in the interactivity of `build`.
pub fn click_listeners(layouts: &Layouts, build: &str) -> Result<usize, String> {
    let decoded = layouts
        .element
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|e| e.click_listeners.clone());
    pick(decoded, known(build).map(|k| k.click_listeners))
}

/// The `Option<ElementId>` in the interactivity of `build`; `layout` is what layout's own check
/// of it gave (`element_ids`), asked first.
pub fn element_id(layouts: &Layouts, layout: Option<usize>, build: &str) -> Result<usize, String> {
    if let Some(at) = layout.filter(field) {
        return Ok(at);
    }
    let decoded = layouts
        .element
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|e| e.element_id.clone());
    pick(decoded, known(build).map(|k| k.element_id))
}

fn pick(decoded: Result<usize, String>, known: Option<usize>) -> Result<usize, String> {
    match (decoded, known) {
        (Ok(at), _) if field(&at) => Ok(at),
        (_, Some(at)) => Ok(at),
        (Ok(at), None) => Err(format!("{at:#x} is no field of it")),
        (Err(why), None) => Err(why),
    }
}

/// The group fields in the interactivity of `build`.
pub fn groups(layouts: &Layouts, build: &str) -> Result<Groups, String> {
    let decoded = layouts.interactivity.as_ref().map_err(Clone::clone);
    let decoded = decoded.and_then(|at| {
        // The hover name right after the name, the byte past the hover style's box.
        let fits = field(&at.group)
            && at.group_hover == at.group + NAME_LEN
            && (at.group_hover + NAME_LEN + 8..FIELDS.end).contains(&at.blocks_hits);
        fits.then_some(Groups {
            group: at.group,
            hover: at.group_hover,
            blocks_hits: at.blocks_hits,
        })
        .ok_or_else(|| format!("laid out as no build before: {at:x?}"))
    });
    decoded.or_else(|why| known(build).map(|k| k.groups).ok_or(why))
}

/// Whether PhoeCord may write at its own offsets into what a structurally located function of
/// `build` makes: a [`SAME_DIV`] build, or one whose decoded layout `check` finds nothing wrong with
/// (it answers with what moved). Without the structural locators everything comes from the
/// signature table, whose entries are of 0.1.0.x builds.
pub fn confirm(
    structural: Option<&Structural>,
    build: &str,
    check: impl FnOnce(&ElementWrites) -> Option<String>,
) -> Result<(), String> {
    let Some(s) = structural else {
        return Ok(());
    };
    if version(build).is_some_and(|v| SAME_DIV.iter().any(|builds| builds.contains(&v))) {
        return Ok(());
    }
    match &s.targets.layouts.element {
        Ok(at) => check(at).map_or(Ok(()), Err),
        Err(why) => Err(format!("its layout was not decoded ({why})")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use phoecord_sigs::locate::gpui_layout::{DivLayout, StyleOffsets, TextLine};
    use phoecord_sigs::table::elements::InteractivityLayout;

    /// A build nobody read.
    pub(crate) const NEW: &str = "2.0.109999";

    /// What the code of Stable 2.0.101989 and of Canary 2.0.102113 decodes to.
    pub(crate) fn stable() -> ElementWrites {
        ElementWrites {
            style: StyleOffsets {
                bytes: 0x280,
                font_size: 0x38,
                line_height: 0x58,
                font_family: 0x60,
                font_weight: Some(0x30),
                text_color: 0x88,
                white_space: 0xcd,
                font_style: Some(0xcc),
                underline: Some(TextLine {
                    at: 0xb0,
                    thickness: 0x14,
                    color: 0,
                    wavy: Some(0x18),
                }),
                strikethrough: Some(TextLine {
                    at: 0x40,
                    thickness: 0x14,
                    color: 0,
                    wavy: None,
                }),
                flex_shrink: 0xf8,
                flex_grow: Some(0xf0),
                opacity: 0x100,
                background: 0x150,
                border_color: 0x250,
                overflow_x: 0x270,
                restrict_scroll: Some(0x274),
                overflow_y: 0x271,
                position: 0x275,
                flex_wrap: 0x276,
                display: 0x277,
                flex_direction: 0x278,
                align_items: 0x279,
                align_self: 0x27a,
                justify_content: 0x27c,
                mouse_cursor: 0x27d,
                border_widths: [0x110, 0x118, 0x120, 0x128],
                corner_radii: [0x130, 0x138, 0x140, 0x148],
                padding: [0x198, 0x1a0, 0x1a8, 0x1b0],
                margin: [0x218, 0x220, 0x228, 0x230],
                inset: [0x1c8, 0x1d0, 0x1d8, 0x1e0],
                gap: [0x1b8, 0x1c0],
                size: [0x1e8, 0x1f0],
                min_size: [0x1f8, 0x200],
                max_size: [0x208, 0x210],
            },
            div: DivLayout {
                size: 0x88,
                children: 0x40,
                interactivity: 8,
                interactivity_size: 0x4f8,
                base_style: 0x448,
            },
            click_listeners: Ok(0x2e8),
            element_id: Ok(0x3c8),
        }
    }

    pub(crate) fn layouts(element: Result<ElementWrites, String>) -> Layouts {
        Layouts {
            element,
            ..Layouts::missed("not in this test")
        }
    }

    #[test]
    fn the_known_builds_are_the_ones_read() {
        for build in ["0.1.0.2208", "0.1.0.2498"] {
            assert_eq!(known(build), Some(&FIRST), "{build}");
        }
        for build in ["2.0.101321", "2.0.101584", "2.0.101652"] {
            let k = known(build).unwrap();
            assert_eq!((k.element_id, k.groups.group), (0x390, 0x3b8), "{build}");
            assert_eq!(k.groups.blocks_hits, 0x4e7, "{build}");
        }
        for build in ["2.0.101989", "2.0.102028", "2.0.102113"] {
            let k = known(build).unwrap();
            assert_eq!((k.element_id, k.groups.group), (0x3c8, 0x3f0), "{build}");
        }
        // Between the stretches the fields moved, and past them nobody looked.
        for build in ["2.0.101722", "2.0.102114", NEW, "", "unknown", "2.0.1.2.3"] {
            assert_eq!(known(build), None, "{build}");
        }
    }

    #[test]
    fn a_moved_field_is_followed_and_an_undecoded_one_is_not_guessed() {
        let mut moved = stable();
        moved.click_listeners = Ok(0x300);
        moved.element_id = Ok(0x3e0);
        let moved = layouts(Ok(moved));
        assert_eq!(click_listeners(&moved, NEW), Ok(0x300));
        assert_eq!(element_id(&moved, None, NEW), Ok(0x3e0));
        assert_eq!(element_id(&moved, Some(0x3d8), NEW), Ok(0x3d8));
        let missed = layouts(Err("missed".into()));
        assert_eq!(click_listeners(&missed, NEW), Err("missed".into()));
        assert_eq!(element_id(&missed, None, NEW), Err("missed".into()));
        assert_eq!(click_listeners(&missed, "2.0.101989"), Ok(0x2e8));
        assert_eq!(element_id(&missed, None, "2.0.101652"), Ok(0x390));
        // A decoded offset that is no aligned field is not written at.
        let mut odd = stable();
        odd.click_listeners = Ok(0x2ea);
        assert!(click_listeners(&layouts(Ok(odd)), NEW).is_err());
    }

    #[test]
    fn the_groups_are_the_decoded_ones_or_a_read_builds() {
        let with = |group, group_hover, blocks_hits| Layouts {
            interactivity: Ok(InteractivityLayout {
                blocks_hits,
                group,
                group_hover,
            }),
            ..layouts(Err("missed".into()))
        };
        assert_eq!(
            groups(&with(0x400, 0x418, 0x4ff), NEW),
            Ok(Groups {
                group: 0x400,
                hover: 0x418,
                blocks_hits: 0x4ff,
            })
        );
        // Not laid out as before: nothing is written on a new build.
        assert!(groups(&with(0x400, 0x420, 0x4ff), NEW).is_err());
        assert!(groups(&with(0x400, 0x418, 0x420), NEW).is_err());
        let missed = layouts(Err("missed".into()));
        assert!(groups(&missed, NEW).is_err());
        assert_eq!(groups(&missed, "0.1.0.2498"), Ok(FIRST.groups));
        assert_eq!(groups(&missed, "2.0.101989").unwrap().group, 0x3f0);
    }
}
