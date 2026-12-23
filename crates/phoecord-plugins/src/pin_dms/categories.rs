//! PinDMs' categories (Vencord: PinDMs' `data.ts`), as plain data.
//!
//! Adapted from Vencord `src/plugins/pinDms/data.ts`, `constants.ts` and
//! `components/contextMenu.tsx` (GPL-3.0-or-later, Copyright (c) 2024 Vendicated and
//! contributors; authors Ven, Aria). Vencord keeps an ordered list of categories, each
//! `{id, name, color, channels, collapsed}`; a DM is pinned when it is in one of them, a new
//! category is called "Pin Category N" in Vencord's default colour, and the DM menu's "Pin DMs"
//! submenu offers "Add Category" and one line per category, or "Unpin DM" on a pinned DM.
//!
//! Here the list is stored as JSON in the plugin's key/value store ([`categories_value`],
//! [`categories_of`]: the same shape as Vencord's, ids as strings, the colour a number), and
//! every change is a pure function of the list, so the loader (which applies a click at once)
//! and the plugin (which writes the store) reach the same list from the same click. The ids are
//! the smallest unused positive number ([`next_id`]), not Vencord's random ones, for that reason;
//! ids read from Vencord's data are kept as they are.
//!
//! The flat pin list of before (`pinned`, and Vencord's older `pinnedDMs` setting) becomes one
//! category, [`MIGRATED_NAME`] ([`migrate`]), so nobody loses a pin.

use phoecord_core::Val;

/// Vencord's `DEFAULT_COLOR` (`#99AAB5`).
pub const DEFAULT_COLOR: u32 = 10_070_709;
/// Vencord's `SWATCHES`, the colours its category dialog offers.
pub const SWATCHES: [u32; 20] = [
    1_752_220, 3_066_993, 3_447_003, 10_181_046, 15_277_667, 15_844_367, 15_105_570, 15_158_332,
    9_807_270, 6_323_595, 1_146_986, 2_067_276, 2_123_412, 7_419_530, 11_342_935, 12_745_742,
    11_027_200, 10_038_562, 9_936_031, 5_533_306,
];
/// The name of the category the flat pins of before go into.
pub const MIGRATED_NAME: &str = "Pinned";
/// The most categories kept.
pub const MAX_CATEGORIES: usize = 50;
/// The most channels pinned, over all categories.
pub const MAX_PINNED: usize = 100;
/// The longest category name kept, in characters.
pub const MAX_NAME: usize = 64;

/// One category of pinned DMs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    pub id: String,
    pub name: String,
    /// `0xRRGGBB`.
    pub color: u32,
    pub collapsed: bool,
    /// In pin order.
    pub channels: Vec<u64>,
}

impl Category {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Category {
        Category {
            id: id.into(),
            name: name.into(),
            color: DEFAULT_COLOR,
            collapsed: false,
            channels: Vec::new(),
        }
    }
}

/// Every pinned channel, category by category, each in pin order.
pub fn flatten(cats: &[Category]) -> Vec<u64> {
    cats.iter()
        .flat_map(|c| c.channels.iter().copied())
        .collect()
}

/// The category `channel` is pinned in.
pub fn category_of(cats: &[Category], channel: u64) -> Option<usize> {
    cats.iter().position(|c| c.channels.contains(&channel))
}

pub fn is_pinned(cats: &[Category], channel: u64) -> bool {
    category_of(cats, channel).is_some()
}

/// The smallest positive number not used as an id.
pub fn next_id(cats: &[Category]) -> String {
    (1..)
        .map(|n: u64| n.to_string())
        .find(|id| cats.iter().all(|c| &c.id != id))
        .unwrap_or_default()
}

/// The number in a new category's default name: Vencord's `categoryLen() + 1`.
pub fn next_number(cats: &[Category]) -> usize {
    cats.len() + 1
}

/// Puts `channel` into the category at `index` (out of any other first), at its end. Whether
/// anything changed.
pub fn pin_to(cats: &mut [Category], index: usize, channel: u64) -> bool {
    if channel == 0 || index >= cats.len() || cats[index].channels.contains(&channel) {
        return false;
    }
    let moving = is_pinned(cats, channel);
    if !moving && flatten(cats).len() >= MAX_PINNED {
        return false;
    }
    unpin(cats, channel);
    cats[index].channels.push(channel);
    true
}

/// A new category named `name` holding `channel`, at the end: Vencord's "Add Category". Nothing
/// when the channel is pinned already (a click applied twice adds one category) or there are
/// [`MAX_CATEGORIES`]. Its index.
pub fn new_category(cats: &mut Vec<Category>, channel: u64, name: &str) -> Option<usize> {
    if channel == 0
        || is_pinned(cats, channel)
        || cats.len() >= MAX_CATEGORIES
        || flatten(cats).len() >= MAX_PINNED
    {
        return None;
    }
    let mut cat = Category::new(next_id(cats), clean_name(name)?);
    cat.channels.push(channel);
    cats.push(cat);
    Some(cats.len() - 1)
}

/// Takes `channel` out of its category; the category stays, as Vencord's does. Whether it was
/// pinned.
pub fn unpin(cats: &mut [Category], channel: u64) -> bool {
    let mut found = false;
    for c in cats.iter_mut() {
        let before = c.channels.len();
        c.channels.retain(|&id| id != channel);
        found |= c.channels.len() != before;
    }
    found
}

/// Removes the category at `index` and with it its pins: Vencord's "Delete Category".
pub fn remove(cats: &mut Vec<Category>, index: usize) -> bool {
    if index < cats.len() {
        cats.remove(index);
        true
    } else {
        false
    }
}

/// Moves the category at `index` one place up (`-1`) or down (`1`): Vencord's "Move Up" and
/// "Move Down". Its new index, `None` when it cannot move that way.
pub fn move_by(cats: &mut [Category], index: usize, step: i8) -> Option<usize> {
    let to = match step {
        -1 => index.checked_sub(1)?,
        1 => index + 1,
        _ => return None,
    };
    if index >= cats.len() || to >= cats.len() {
        return None;
    }
    cats.swap(index, to);
    Some(to)
}

/// Whether the category at `index` can move one place by `step`.
pub fn can_move(cats: &[Category], index: usize, step: i8) -> bool {
    match step {
        -1 => index > 0 && index < cats.len(),
        1 => index + 1 < cats.len(),
        _ => false,
    }
}

/// Collapses or opens the category `channel` is in. Whether that changed anything.
pub fn set_collapsed(cats: &mut [Category], channel: u64, collapsed: bool) -> bool {
    match category_of(cats, channel) {
        Some(i) if cats[i].collapsed != collapsed => {
            cats[i].collapsed = collapsed;
            true
        }
        _ => false,
    }
}

/// A name as kept: trimmed, at most [`MAX_NAME`] characters, no line breaks; `None` when empty.
pub fn clean_name(name: &str) -> Option<String> {
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// A colour as typed: `#RRGGBB`, `RRGGBB`, `#RGB`, or the decimal number Vencord stores.
pub fn parse_color(text: &str) -> Option<u32> {
    let t = text.trim();
    let hex = t.strip_prefix('#').unwrap_or(t);
    let is_hex = hex.chars().all(|c| c.is_ascii_hexdigit());
    match hex.len() {
        6 if is_hex => u32::from_str_radix(hex, 16).ok(),
        3 if is_hex => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xF, (v >> 4) & 0xF, v & 0xF);
            Some(((r * 0x11) << 16) | ((g * 0x11) << 8) | (b * 0x11))
        }
        _ if !t.starts_with('#') && t.chars().all(|c| c.is_ascii_digit()) => {
            t.parse::<u32>().ok().filter(|&v| v <= 0xFF_FFFF)
        }
        _ => None,
    }
}

/// `#RRGGBB`.
pub fn color_text(color: u32) -> String {
    format!("#{:06X}", color & 0xFF_FFFF)
}

/// The categories as stored: a list of `{id, name, color, collapsed, channels}`, channel ids as
/// strings (Vencord's shape).
pub fn categories_value(cats: &[Category]) -> Val {
    Val::List(
        cats.iter()
            .map(|c| {
                let mut v = Val::map();
                v.set("id", Val::Str(c.id.clone()));
                v.set("name", Val::Str(c.name.clone()));
                v.set("color", Val::Int(i64::from(c.color)));
                v.set("collapsed", Val::Bool(c.collapsed));
                v.set(
                    "channels",
                    Val::List(
                        c.channels
                            .iter()
                            .map(|id| Val::Str(id.to_string()))
                            .collect(),
                    ),
                );
                v
            })
            .collect(),
    )
}

/// The categories in a stored value; `None` when it is not a list. A category without an id or
/// a name is dropped, a channel pinned twice is kept where it was first, and the counts are
/// held to [`MAX_CATEGORIES`] and [`MAX_PINNED`].
pub fn categories_of(v: &Val) -> Option<Vec<Category>> {
    let Val::List(items) = v else { return None };
    let mut out: Vec<Category> = Vec::new();
    let mut pinned = 0;
    for item in items {
        if out.len() >= MAX_CATEGORIES {
            break;
        }
        let id = match item.get("id") {
            Some(Val::Str(s)) if !s.is_empty() => s.clone(),
            Some(Val::Int(n)) => n.to_string(),
            _ => continue,
        };
        if out.iter().any(|c| c.id == id) {
            continue;
        }
        let Some(name) = item.get("name").and_then(Val::as_str).and_then(clean_name) else {
            continue;
        };
        let color = item
            .get("color")
            .and_then(Val::as_i64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n <= 0xFF_FFFF)
            .unwrap_or(DEFAULT_COLOR);
        let mut cat = Category {
            id,
            name,
            color,
            collapsed: item.get("collapsed").and_then(Val::as_bool) == Some(true),
            channels: Vec::new(),
        };
        for ch in item.get("channels").map(Val::as_list).unwrap_or_default() {
            let Some(id) = ch.snowflake().filter(|&id| id != 0) else {
                continue;
            };
            if pinned < MAX_PINNED
                && !cat.channels.contains(&id)
                && out.iter().all(|c| !c.channels.contains(&id))
            {
                cat.channels.push(id);
                pinned += 1;
            }
        }
        out.push(cat);
    }
    Some(out)
}

/// The flat pins of before as one category, [`MIGRATED_NAME`]; none when there are no pins.
pub fn migrate(ids: Vec<u64>) -> Vec<Category> {
    if ids.is_empty() {
        return Vec::new();
    }
    let mut cat = Category::new("1", MIGRATED_NAME);
    cat.channels = ids.into_iter().take(MAX_PINNED).collect();
    vec![cat]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat(id: &str, channels: &[u64]) -> Category {
        let mut c = Category::new(id, format!("Cat {id}"));
        c.channels = channels.to_vec();
        c
    }

    #[test]
    fn a_new_category_takes_the_dm_and_the_smallest_free_id() {
        let mut cats = vec![cat("2", &[20])];
        assert_eq!(new_category(&mut cats, 10, "Pin Category 2"), Some(1));
        assert_eq!(cats[1].id, "1");
        assert_eq!(cats[1].name, "Pin Category 2");
        assert_eq!(cats[1].color, DEFAULT_COLOR);
        assert_eq!(cats[1].channels, [10]);
        assert_eq!(
            new_category(&mut cats, 10, "again"),
            None,
            "a click applied twice adds one category"
        );
        assert_eq!(new_category(&mut cats, 30, "  "), None, "no name");
        assert_eq!(next_id(&cats), "3");
        assert_eq!(next_number(&cats), 3);
    }

    #[test]
    fn pinning_to_a_category_moves_the_dm_and_is_idempotent() {
        let mut cats = vec![cat("1", &[10]), cat("2", &[])];
        assert!(pin_to(&mut cats, 1, 30));
        assert!(!pin_to(&mut cats, 1, 30), "twice");
        assert!(pin_to(&mut cats, 1, 10), "moved");
        assert_eq!(flatten(&cats), [30, 10]);
        assert!(cats[0].channels.is_empty(), "the category stays");
        assert!(!pin_to(&mut cats, 5, 40), "no such category");
        assert!(unpin(&mut cats, 30));
        assert!(!unpin(&mut cats, 30));
        assert_eq!(flatten(&cats), [10]);
    }

    #[test]
    fn categories_move_collapse_and_go() {
        let mut cats = vec![cat("1", &[10]), cat("2", &[20]), cat("3", &[])];
        assert!(!can_move(&cats, 0, -1));
        assert!(can_move(&cats, 0, 1));
        assert!(!can_move(&cats, 2, 1));
        assert_eq!(move_by(&mut cats, 0, 1), Some(1));
        assert_eq!(flatten(&cats), [20, 10]);
        assert_eq!(move_by(&mut cats, 2, 1), None);
        assert_eq!(move_by(&mut cats, 0, -1), None);
        assert!(set_collapsed(&mut cats, 10, true));
        assert!(!set_collapsed(&mut cats, 10, true), "already");
        assert!(cats[1].collapsed);
        assert!(!set_collapsed(&mut cats, 99, true), "not pinned");
        assert!(remove(&mut cats, 1));
        assert!(!is_pinned(&cats, 10), "its pins go with it");
        assert!(!remove(&mut cats, 9));
    }

    #[test]
    fn the_stored_form_round_trips_and_reads_vencords() {
        let mut a = cat("1", &[10, 11]);
        a.color = 0x5865F2;
        a.collapsed = true;
        let cats = vec![a, cat("x7", &[])];
        assert_eq!(categories_of(&categories_value(&cats)), Some(cats));
        // Vencord's own: ids strings, colour a number, `collapsed` optional.
        let v = crate::testutil::j(
            r#"[{"id":"k3j","name":"Test","color":3447003,"channels":["10","20"]},
                {"id":"k3j","name":"dup","color":1,"channels":[]},
                {"name":"no id","color":1,"channels":["30"]},
                {"id":"q","name":"Two","color":-5,"channels":["20","40","x"]}]"#,
        );
        let read = categories_of(&v).unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!(read[0].color, 3447003);
        assert!(!read[0].collapsed);
        assert_eq!(read[1].color, DEFAULT_COLOR, "a bad colour");
        assert_eq!(read[1].channels, [40], "20 stays where it was first");
        assert_eq!(categories_of(&Val::Str("x".into())), None);
    }

    #[test]
    fn the_flat_pins_become_one_category() {
        assert!(migrate(Vec::new()).is_empty());
        let cats = migrate(vec![5, 6]);
        assert_eq!(cats.len(), 1);
        assert_eq!(cats[0].name, MIGRATED_NAME);
        assert_eq!(cats[0].channels, [5, 6]);
    }

    #[test]
    fn colours_and_names_are_read_as_typed() {
        assert_eq!(parse_color("#5865F2"), Some(0x5865F2));
        assert_eq!(parse_color("5865f2"), Some(0x5865F2));
        assert_eq!(parse_color(" #fff "), Some(0xFFFFFF));
        assert_eq!(parse_color("10070709"), Some(DEFAULT_COLOR));
        assert_eq!(parse_color("#12"), None);
        assert_eq!(parse_color("red"), None);
        assert_eq!(parse_color("99999999"), None);
        assert_eq!(color_text(DEFAULT_COLOR), "#99AAB5");
        assert_eq!(clean_name("  Work\nstuff "), Some("Work stuff".into()));
        assert_eq!(clean_name(&"x".repeat(100)).unwrap().len(), MAX_NAME);
        assert_eq!(clean_name("\t"), None);
    }

    #[test]
    fn the_pin_limit_holds_but_a_move_is_always_allowed() {
        let mut cats = vec![cat("1", &(1..=MAX_PINNED as u64).collect::<Vec<_>>())];
        cats.push(cat("2", &[]));
        assert!(!pin_to(&mut cats, 1, 9999));
        assert_eq!(new_category(&mut cats, 9999, "n"), None);
        assert!(pin_to(&mut cats, 1, 1), "moving one is fine");
    }
}
