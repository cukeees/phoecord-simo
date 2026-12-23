//! The element ID recorder's protocol and bookkeeping, with no OS code: the control file
//! `phoecord theme elements` writes, the dump the loader writes, the paths it counts and how a
//! path is made from the window's ID stack. The hook that feeds it is
//! [`crate::hooks::element_ids`].
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! A container's path is the names on
//! the window's element ID stack from the root down, with a level for each container laid out
//! between them that has no ID of its own, so the dump shows what a selector such as
//! `#app-body > div > #sidebar-nav` would match.
//!
//! While recording, each container's entry also keeps what the layout made of it the last time it
//! was seen: its bounds in the window ([`Bounds`], read from GPUI's `layout_bounds` at prepaint),
//! the essentials of the style Discord gave it before any element rule ([`StyleSummary`]) and its
//! place among its parent `Div`'s children ([`Place`]). A container without an ID is recorded too
//! when it is at most [`UNNAMED_BELOW`] levels under a named one, as `div:nth-child(n)` when it
//! has a place, so [`tree`] shows the boxes between the named ones.
//!
//! Both ends live in PhoeCord's data folder (`Paths::resolve().data`), so the CLI reaches the
//! loader on every transport: the in-process launch has no pipe to the CLI at all.
//!
//! | File | Written by | What |
//! |:---|:---|:---|
//! | [`CONTROL_FILE`] | `phoecord theme elements` | [`Control`]: record or not, a dump and a reset asked for by serial |
//! | [`DUMP_FILE`] | the loader | [`Dump`]: every path seen, most often first |

use phoecord_sigs::locate::gpui_layout::StyleOffsets;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The control file in PhoeCord's data folder.
pub const CONTROL_FILE: &str = "element-ids-control.json";
/// The dump in PhoeCord's data folder.
pub const DUMP_FILE: &str = "element-ids.json";
/// How many paths a recording keeps (a name's numbers are left out, see [`normalize`], but
/// the other places of an ID can still differ).
pub const MOST_SEEN: usize = 8192;
/// The deepest path read; a deeper container is not counted.
pub const DEEPEST: usize = 128;
/// The longest name read.
pub const LONGEST: usize = 512;
/// The level a container without an ID stands for in a path (CSS's `div`).
pub const UNNAMED: &str = "div";
/// How many levels of containers without an ID under a named level are recorded as entries of
/// their own (`#app-body > div:nth-child(1) > div:nth-child(2)`).
pub const UNNAMED_BELOW: usize = 2;

/// What the CLI asks of the loader. A dump or reset is asked for by raising its serial, so asking
/// twice is two requests and an old request is never repeated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Control {
    /// Whether the container layout hook is in and counting.
    pub record: bool,
    /// Write [`DUMP_FILE`] once more when this changes.
    #[serde(default)]
    pub dump: u64,
    /// Forget what was counted when this changes.
    #[serde(default)]
    pub reset: u64,
}

/// One path seen while recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeenId {
    /// The container's own ID, the last of `path`.
    pub id: String,
    /// The names from the window's root down to it, [`UNNAMED`] for a container without an ID
    /// (`div:nth-child(n)` when it has a place among a `Div`'s children).
    pub path: Vec<String>,
    /// How many times it was laid out while recording.
    pub count: u64,
    /// Where it was laid out the last time it was seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
    /// The style Discord gave it, before any element rule, the last time it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<StyleSummary>,
    /// Its place among its parent `Div`'s children the last time it was seen; none when a
    /// component rendered it (it is in no `Div`'s children, so `:nth-child` never matches it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<Place>,
}

/// A container's place among its parent `Div`'s children, as `:nth-child` counts it: from 1, an
/// added `::before` and `::after` left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub nth: u32,
    /// How many children the parent has.
    pub of: u32,
}

/// A container's laid-out box in the window, in logical pixels (CSS pixels at Discord's zoom).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The essentials of a container's style as Discord set it: each field that it set, as CSS would
/// write it (`240px`, `1.5rem`, `100%`, `auto`); edges `top right bottom left`, `-` for a side
/// not set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_height: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shrink: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<String>,
}

/// `Option<Length>`'s tags in a `StyleRefinement`, as the element rules engine writes them.
const PIXELS: u32 = 0;
const REMS: u32 = 1;
const FRACTION: u32 = 2;
const AUTO: u32 = 0xFFFF_FFFF;

impl StyleSummary {
    /// Reads a `StyleRefinement`'s bytes through the decoded field offsets. A field whose value is
    /// none of those the engine writes reads as not set.
    pub fn read(style: &[u8], at: &StyleOffsets) -> Self {
        let byte = |field: usize| style.get(field).copied();
        let word = |field: usize| {
            style
                .get(field..field + 8)
                .map(|w| u64::from_ne_bytes(w.try_into().unwrap_or_default()))
        };
        let length = |field: usize| word(field).and_then(length);
        let float = |field: usize| {
            word(field)
                .filter(|w| *w as u32 == 1)
                .map(|w| number(f32::from_bits((w >> 32) as u32)))
        };
        let edges = |fields: [usize; 4]| {
            let sides = fields.map(length);
            sides.iter().any(Option::is_some).then(|| {
                sides
                    .map(|side| side.unwrap_or_else(|| "-".to_owned()))
                    .join(" ")
            })
        };
        let pick = |field: usize, names: &[&str]| {
            byte(field)
                .and_then(|b| names.get(usize::from(b)))
                .map(|name| (*name).to_owned())
        };
        Self {
            position: pick(at.position, &["relative", "absolute"]),
            display: pick(at.display, &["block", "flex", "grid", "none"]),
            direction: pick(
                at.flex_direction,
                &["row", "column", "row-reverse", "column-reverse"],
            ),
            width: length(at.size[0]),
            height: length(at.size[1]),
            min_width: length(at.min_size[0]),
            min_height: length(at.min_size[1]),
            max_width: length(at.max_size[0]),
            max_height: length(at.max_size[1]),
            grow: at.flex_grow.and_then(float),
            shrink: float(at.flex_shrink),
            inset: edges(at.inset),
            margin: edges(at.margin),
            padding: edges(at.padding),
        }
    }

    /// One line, CSS-like: `absolute flex column w:240px h:100% m:0 - - 8px`.
    pub fn brief(&self) -> String {
        let mut out = String::new();
        for word in [&self.position, &self.display, &self.direction]
            .into_iter()
            .flatten()
        {
            let _ = write!(out, "{word} ");
        }
        for (name, value) in [
            ("w", &self.width),
            ("h", &self.height),
            ("min-w", &self.min_width),
            ("min-h", &self.min_height),
            ("max-w", &self.max_width),
            ("max-h", &self.max_height),
            ("grow", &self.grow),
            ("shrink", &self.shrink),
            ("inset", &self.inset),
            ("m", &self.margin),
            ("p", &self.padding),
        ] {
            if let Some(value) = value {
                let _ = write!(out, "{name}:{value} ");
            }
        }
        out.trim_end().to_owned()
    }
}

/// An `Option<Length>` word as CSS writes it, or `None` when it is not set.
fn length(word: u64) -> Option<String> {
    let value = f32::from_bits((word >> 32) as u32);
    match word as u32 {
        PIXELS => Some(format!("{}px", number(value))),
        REMS => Some(format!("{}rem", number(value))),
        FRACTION => Some(format!("{}%", number(value * 100.0))),
        AUTO if word >> 32 == 0 => Some("auto".to_owned()),
        _ => None,
    }
}

/// `value` with at most two decimals and none trailing.
fn number(value: f32) -> String {
    let text = format!("{:.2}", value);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.to_owned()
}

/// What [`DUMP_FILE`] holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dump {
    /// Whether this build's container layout could be hooked.
    pub supported: bool,
    pub recording: bool,
    /// Why recording is off for this run, when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off: Option<String>,
    /// The [`Control::dump`] this answers.
    pub serial: u64,
    /// The client build, as the loader read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// Whether [`MOST_SEEN`] paths were reached, so new ones were not counted.
    pub full: bool,
    /// Why no entry has bounds, when none can (GPUI's layout bounds not located or not hooked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds_off: Option<String>,
    /// Every path seen, most often first.
    pub elements: Vec<SeenId>,
}

pub fn control_path(data: &Path) -> PathBuf {
    data.join(CONTROL_FILE)
}

pub fn dump_path(data: &Path) -> PathBuf {
    data.join(DUMP_FILE)
}

/// The control file as written, or the default (not recording) when it is missing or unreadable.
pub fn read_control(data: &Path) -> Control {
    std::fs::read(control_path(data))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes `what` to `path` through a file beside it, so a reader never sees half of it.
pub fn write_json<T: Serialize>(path: &Path, what: &T) -> std::io::Result<()> {
    let text = serde_json::to_vec_pretty(what).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// The paths counted so far, keyed by their names joined with [`SEP`].
#[derive(Default)]
pub struct Seen {
    keys: HashMap<String, usize>,
    entries: Vec<Entry>,
    full: bool,
    /// Counts [`Seen::clear`], so an entry's number from before is not taken for a new one.
    generation: u64,
}

/// What [`Seen`] keeps of one path.
struct Entry {
    key: String,
    count: u64,
    bounds: Option<Bounds>,
    style: Option<StyleSummary>,
    index: Option<Place>,
}

/// One level of a path: a name, and the place of the container it stands for among its parent
/// `Div`'s children, when it is a container that has one.
pub type Level<'a> = (&'a [u8], Option<Place>);

/// How often an entry's style is read again, in layouts.
const STYLE_AGAIN: u64 = 128;

/// Between a key's names; no element ID holds it.
const SEP: char = '\u{1f}';

/// The shortest run of digits taken for a snowflake or another ID, not a number in a name.
const LONG_NUMBER: usize = 5;

/// A name with the numbers that make one row different from the next left out, so one row type is
/// one path (the reference mod `{}-guild` for a name with a guild's ID in it):
///
/// - a run of [`LONG_NUMBER`] digits or more is `{}` (`member-avatar-{}`);
/// - a part between dots that is only a number is `{}`, and a run of them one `{}` (a child's
///   place in its parent: `chat-row-{}.{}.kembed-0.{}.r{}`);
/// - in a name with dots, a part that is a letter and a number (`r0`, `p12`: a repeat) keeps the letter, `p{}`.
///
/// A short number inside a name (`kembed-0`, `settings-category-anchor-2`) stays.
pub fn normalize(name: &str) -> String {
    let mut spaced = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if !c.is_ascii_digit() {
            spaced.push(c);
            continue;
        }
        let mut run = String::from(c);
        while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit()) {
            run.push(d);
            chars.next();
        }
        if run.len() >= LONG_NUMBER {
            spaced.push_str("{}");
        } else {
            spaced.push_str(&run);
        }
    }
    if !spaced.contains('.') {
        return spaced;
    }
    let mut out: Vec<String> = Vec::new();
    for part in spaced.split('.') {
        let mut letters = part.chars();
        let part = if !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()) {
            "{}".to_owned()
        } else if letters.next().is_some_and(|c| c.is_ascii_alphabetic())
            && part.len() > 1
            && part[1..].chars().all(|c| c.is_ascii_digit())
        {
            format!("{}{{}}", &part[..1])
        } else {
            part.to_owned()
        };
        if part == "{}" && out.last().is_some_and(|last| last == "{}") {
            continue;
        }
        out.push(part);
    }
    out.join(".")
}

impl Seen {
    /// Counts one layout of the container at `path`, root first, its own level last: the entry's
    /// number for [`Seen::set_bounds`] and [`Seen::set_style`], or `None` once [`MOST_SEEN`] paths
    /// were reached and this one is new.
    pub fn count<'a>(&mut self, path: impl IntoIterator<Item = Level<'a>>) -> Option<usize> {
        let mut key = String::new();
        let mut own = None;
        for (i, (name, place)) in path.into_iter().enumerate() {
            if i > 0 {
                key.push(SEP);
            }
            match place {
                Some(place) if name == UNNAMED.as_bytes() => {
                    let _ = write!(key, "{UNNAMED}:nth-child({})", place.nth);
                }
                _ => key.push_str(&normalize(&String::from_utf8_lossy(name))),
            }
            own = place;
        }
        let at = match self.keys.get(&key) {
            Some(&at) => at,
            None if self.entries.len() < MOST_SEEN => {
                self.entries.push(Entry {
                    key: key.clone(),
                    count: 0,
                    bounds: None,
                    style: None,
                    index: None,
                });
                self.keys.insert(key, self.entries.len() - 1);
                self.entries.len() - 1
            }
            None => {
                self.full = true;
                return None;
            }
        };
        let entry = &mut self.entries[at];
        entry.count += 1;
        entry.index = own;
        Some(at)
    }

    /// Whether entry `at`'s style is to be read on this layout: not read yet, or not lately.
    pub fn wants_style(&self, at: usize) -> bool {
        self.entries
            .get(at)
            .is_some_and(|e| e.style.is_none() || e.count % STYLE_AGAIN == 0)
    }

    pub fn set_style(&mut self, at: usize, style: StyleSummary) {
        if let Some(entry) = self.entries.get_mut(at) {
            entry.style = Some(style);
        }
    }

    /// Entry `at` was laid out at `bounds`, if it is of `generation`.
    pub fn set_bounds(&mut self, generation: u64, at: usize, bounds: Bounds) {
        if generation == self.generation
            && let Some(entry) = self.entries.get_mut(at)
        {
            entry.bounds = Some(bounds);
        }
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.entries.clear();
        self.full = false;
        self.generation += 1;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    /// Every path, most often first, then by path.
    pub fn elements(&self) -> Vec<SeenId> {
        let mut out = self
            .entries
            .iter()
            .map(|entry| {
                let path: Vec<String> = entry.key.split(SEP).map(str::to_owned).collect();
                SeenId {
                    id: path.last().cloned().unwrap_or_default(),
                    path,
                    count: entry.count,
                    bounds: entry.bounds,
                    style: entry.style.clone(),
                    index: entry.index,
                }
            })
            .collect::<Vec<_>>();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.path.cmp(&b.path)));
        out
    }
}

/// Whether a container whose path is `path` gets an entry: a named one always, one without an ID
/// when it is at most [`UNNAMED_BELOW`] levels under a name.
pub fn recorded(path: &[Level<'_>]) -> bool {
    let trailing = path
        .iter()
        .rev()
        .take_while(|(name, _)| *name == UNNAMED.as_bytes())
        .count();
    trailing == 0 || (trailing <= UNNAMED_BELOW && trailing < path.len())
}

/// One container whose layout is under way on the UI thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    /// The window's ID stack's length with this container's own entry on it.
    pub id_len: usize,
    /// Its own ID has a name: the stack's last entry.
    pub named: bool,
    /// Its place among its parent `Div`'s children, when it is one of them.
    pub place: Option<Place>,
    /// The `Div`'s address, for its children's places; 0 when unknown.
    pub div: usize,
}

/// The path of the container whose frame is the last of `frames`, through `name(index)`, the
/// name of the stack's entry `index` if it has one: each frame's entries above its parent's, and
/// [`UNNAMED`] for a frame without a name of its own. A frame's own level (its own name, the last
/// of its entries, or [`UNNAMED`]) has its place. `None` when it is deeper than [`DEEPEST`].
pub fn path<'a>(
    frames: &[Frame],
    stack_len: usize,
    name: impl Fn(usize) -> Option<&'a [u8]>,
) -> Option<Vec<Level<'a>>> {
    let mut out = Vec::new();
    let mut start = 0;
    for frame in frames {
        let end = frame.id_len.clamp(start, stack_len);
        out.extend((start..end).filter_map(&name).map(|name| (name, None)));
        if !frame.named {
            out.push((UNNAMED.as_bytes(), None));
        }
        // The frame's own level is the one it added last: its name, or `div`.
        let own = !frame.named || (end > start && name(end - 1).is_some());
        if own && let Some(last) = out.last_mut() {
            last.1 = frame.place;
        }
        if out.len() > DEEPEST {
            return None;
        }
        start = end;
    }
    Some(out)
}

/// The dump's entries as an indented tree, one line per level: its name, then for an entry its
/// bounds (`@x,y width x height`), its place (`nth n/of`), Discord's style and how often it was
/// laid out. With `under`, only the subtrees under each level of that name (an ID, `#` optional),
/// each after a line with the path to it.
pub fn tree(elements: &[SeenId], under: Option<&str>) -> Vec<String> {
    #[derive(Default)]
    struct Node<'a> {
        name: String,
        entry: Option<&'a SeenId>,
        children: Vec<usize>,
    }
    let mut nodes = vec![Node::default()];
    for seen in elements {
        let mut at = 0;
        for name in &seen.path {
            let found = nodes[at]
                .children
                .iter()
                .copied()
                .find(|&child| nodes[child].name == *name);
            at = found.unwrap_or_else(|| {
                nodes.push(Node {
                    name: name.clone(),
                    ..Node::default()
                });
                let child = nodes.len() - 1;
                nodes[at].children.push(child);
                child
            });
        }
        nodes[at].entry = Some(seen);
    }
    // Children in their places, then by position on screen, then by name.
    let order = |node: &Node<'_>| {
        let place = node.entry.and_then(|e| e.index).map_or(u32::MAX, |p| p.nth);
        let bounds = node.entry.and_then(|e| e.bounds).unwrap_or_default();
        (place, bounds.y, bounds.x, node.name.clone())
    };
    for at in 0..nodes.len() {
        let mut children = std::mem::take(&mut nodes[at].children);
        children.sort_by(|&a, &b| {
            order(&nodes[a])
                .partial_cmp(&order(&nodes[b]))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        nodes[at].children = children;
    }
    let line = |node: &Node<'_>, depth: usize| {
        let mut out = format!("{}{}", "  ".repeat(depth), node.name);
        if let Some(seen) = node.entry {
            if let Some(b) = seen.bounds {
                let _ = write!(
                    out,
                    "  @{},{} {}x{}",
                    number(b.x),
                    number(b.y),
                    number(b.width),
                    number(b.height)
                );
            }
            if let Some(place) = seen.index {
                let _ = write!(out, "  nth {}/{}", place.nth, place.of);
            }
            if let Some(style) = seen.style.as_ref().map(StyleSummary::brief)
                && !style.is_empty()
            {
                let _ = write!(out, "  [{style}]");
            }
            let _ = write!(out, "  x{}", seen.count);
        }
        out
    };
    let mut out = Vec::new();
    let mut walk = vec![];
    let mut roots = Vec::new();
    match under.map(|id| normalize(id.trim_start_matches('#'))) {
        None => roots.extend(nodes[0].children.iter().map(|&c| (c, Vec::new()))),
        Some(id) => {
            let mut stack = vec![(0, Vec::<String>::new())];
            while let Some((at, path)) = stack.pop() {
                for &child in nodes[at].children.iter().rev() {
                    let mut path = path.clone();
                    path.push(nodes[child].name.clone());
                    if nodes[child].name == id {
                        roots.push((child, path));
                    } else {
                        stack.push((child, path));
                    }
                }
            }
        }
    }
    for (root, path) in roots {
        if !path.is_empty() {
            out.push(format!("# {}", path.join(" > ")));
        }
        walk.push((root, 0));
        while let Some((at, depth)) = walk.pop() {
            out.push(line(&nodes[at], depth));
            walk.extend(nodes[at].children.iter().rev().map(|&c| (c, depth + 1)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_has_the_names_and_a_level_for_each_unnamed_container() {
        // The window's stack: app, a component's name, the container's own ID, and an ID with no
        // name (an integer) of a component under it.
        let names: [Option<&[u8]>; 4] = [Some(b"app"), Some(b"mana::Avatar"), Some(b"face"), None];
        let place = |nth| Some(Place { nth, of: 3 });
        let frames = [
            Frame {
                id_len: 1,
                named: true,
                ..Frame::default()
            },
            Frame {
                id_len: 1,
                named: false,
                place: place(2),
                ..Frame::default()
            },
            Frame {
                id_len: 3,
                named: true,
                place: place(3),
                ..Frame::default()
            },
        ];
        let path = path(&frames, names.len(), |i| names[i]).expect("path");
        let levels: Vec<(&str, Option<Place>)> = path
            .iter()
            .map(|(n, place)| (std::str::from_utf8(n).unwrap(), *place))
            .collect();
        // A component's name pushed between has no place; each container's own level has its own.
        assert_eq!(
            levels,
            [
                ("app", None),
                ("div", place(2)),
                ("mana::Avatar", None),
                ("face", place(3))
            ]
        );
    }

    #[test]
    fn a_frame_past_the_stack_reads_only_what_is_there() {
        let names: [Option<&[u8]>; 1] = [Some(b"root")];
        let frames = [Frame {
            id_len: 5,
            named: true,
            ..Frame::default()
        }];
        let path = path(&frames, 1, |i| names[i]).expect("path");
        assert_eq!(path, [(b"root".as_slice(), None)]);
    }

    #[test]
    fn a_path_deeper_than_the_limit_is_not_read() {
        let frames = vec![Frame::default(); DEEPEST + 1];
        assert!(path(&frames, 0, |_| None).is_none());
        let frames = vec![Frame::default(); DEEPEST];
        assert_eq!(path(&frames, 0, |_| None).map(|p| p.len()), Some(DEEPEST));
    }

    /// Levels without places.
    fn names<'a>(names: &[&'a [u8]]) -> Vec<Level<'a>> {
        names.iter().map(|&name| (name, None)).collect()
    }

    #[test]
    fn seen_counts_most_often_first_and_stops_at_the_cap() {
        let mut seen = Seen::default();
        for _ in 0..3 {
            seen.count(names(&[b"app", b"sidebar-nav"]));
        }
        seen.count(names(&[b"app", b"div", b"user-panels"]));
        let elements = seen.elements();
        assert_eq!(elements[0].id, "sidebar-nav");
        assert_eq!(elements[0].count, 3);
        assert_eq!(elements[1].path, ["app", "div", "user-panels"]);
        for i in 0..MOST_SEEN + 10 {
            seen.count(names(&[format!("x{i}").as_bytes()]));
        }
        assert_eq!(seen.len(), MOST_SEEN);
        assert!(seen.is_full());
        // A path already counted still counts once the cap is reached.
        assert!(seen.count(names(&[b"app", b"sidebar-nav"])).is_some());
        assert!(seen.count(names(&[b"new"])).is_none());
        assert_eq!(seen.elements()[0].count, 4);
        seen.clear();
        assert!(seen.is_empty() && !seen.is_full());
    }

    #[test]
    fn numbers_that_tell_rows_apart_are_left_out_of_a_name() {
        // Real names from a live dump (Phoenix 2.0.101321).
        for (name, want) in [
            (
                "chat-row-1582195764396826777.2.0.0.kembed-0.1.0.0.3.0.1.0.0.0.r0",
                "chat-row-{}.{}.kembed-0.{}.r{}",
            ),
            (
                "chat-row-1582562791959826453.1.0.0.kembed-0.1.0.0.2.0.3.0.r1.p2",
                "chat-row-{}.{}.kembed-0.{}.r{}.p{}",
            ),
            ("member-avatar-1038821078304292914", "member-avatar-{}"),
            (
                "embed-title-1582562791959826453-0.p10",
                "embed-title-{}-0.p{}",
            ),
            (
                "profile-mutual-servers-1038821078304292914",
                "profile-mutual-servers-{}",
            ),
            (
                "mh.0.kmember-list-rows.k1219803151180370021.kmb-1219803151180370021.2.0.0.0.1",
                "mh.{}.kmember-list-rows.k{}.kmb-{}.{}",
            ),
            (
                "mh.0.kmember-list-rows.k4663210253020576469.0",
                "mh.{}.kmember-list-rows.k{}.{}",
            ),
            ("mana-tooltip-of:360584325266127183", "mana-tooltip-of:{}"),
            ("reaction-1581710672025354301-❤️-n", "reaction-{}-❤️-n"),
            // Short numbers in a name stay; so do names Discord already gave a `{}`.
            ("x12", "x12"),
            ("settings-category-anchor-2", "settings-category-anchor-2"),
            ("a11y-announcer-polite", "a11y-announcer-polite"),
            ("{}-guild-icon", "{}-guild-icon"),
            ("app-body", "app-body"),
            ("", ""),
        ] {
            assert_eq!(normalize(name), want, "{name}");
        }
    }

    #[test]
    fn rows_that_differ_by_an_id_are_one_path() {
        let mut seen = Seen::default();
        seen.count(names(&[
            b"member-list",
            b"member-avatar-1038821078304292914",
        ]));
        seen.count(names(&[
            b"member-list",
            b"member-avatar-1219803151180370021",
        ]));
        seen.count(names(&[
            b"member-list",
            b"member-avatar-337654182095880205",
        ]));
        let elements = seen.elements();
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0].count, 3);
        assert_eq!(elements[0].id, "member-avatar-{}");
        assert_eq!(elements[0].path, ["member-list", "member-avatar-{}"]);
    }

    /// A container without an ID is told apart from its siblings by its place, and an entry keeps
    /// its last place, bounds and style; bounds of an entry from before a reset are dropped.
    #[test]
    fn an_entry_keeps_its_place_bounds_and_style() {
        let mut seen = Seen::default();
        let place = |nth| Some(Place { nth, of: 2 });
        let first = seen.count([(b"app-body".as_slice(), None), (b"div", place(1))]);
        let second = seen.count([(b"app-body".as_slice(), None), (b"div", place(2))]);
        let nav = seen
            .count([
                (b"app-body".as_slice(), None),
                (b"div", place(1)),
                (b"sidebar-nav", place(2)),
            ])
            .expect("counted");
        assert_ne!(first, second);
        assert!(seen.wants_style(nav));
        seen.set_style(
            nav,
            StyleSummary {
                position: Some("relative".into()),
                ..StyleSummary::default()
            },
        );
        assert!(!seen.wants_style(nav));
        let bounds = Bounds {
            x: 72.0,
            y: 48.0,
            width: 240.0,
            height: 900.0,
        };
        seen.set_bounds(seen.generation(), nav, bounds);
        let elements = seen.elements();
        let nav = elements
            .iter()
            .find(|e| e.id == "sidebar-nav")
            .expect("nav");
        assert_eq!(nav.path, ["app-body", "div:nth-child(1)", "sidebar-nav"]);
        assert_eq!(nav.index, place(2));
        assert_eq!(nav.bounds, Some(bounds));
        assert_eq!(
            nav.style.as_ref().and_then(|s| s.position.as_deref()),
            Some("relative")
        );
        let old = seen.generation();
        seen.clear();
        let again = seen.count(names(&[b"x"])).expect("counted");
        seen.set_bounds(old, again, bounds);
        assert_eq!(seen.elements()[0].bounds, None, "an old layout's bounds");
    }

    #[test]
    fn unnamed_containers_are_recorded_only_just_under_a_name() {
        let path = |levels: &[&'static [u8]]| names(levels);
        assert!(recorded(&path(&[b"app", b"nav"])));
        assert!(recorded(&path(&[b"app", b"div"])));
        assert!(recorded(&path(&[b"app", b"div", b"div"])));
        assert!(!recorded(&path(&[b"app", b"div", b"div", b"div"])));
        assert!(!recorded(&path(&[b"div"])));
    }

    /// The summary reads lengths, keywords and edges where the refinement keeps them, as the
    /// element rules engine writes them, and leaves out what is not set.
    #[test]
    fn a_style_summary_reads_what_discord_set() {
        let at = crate::hooks::element_rules::layout::tests::offsets();
        let mut bytes = vec![0xEEu8; at.bytes];
        let put = |bytes: &mut [u8], field: usize, word: u64| {
            bytes[field..field + 8].copy_from_slice(&word.to_ne_bytes());
        };
        let px = |v: f32| u64::from(v.to_bits()) << 32;
        put(&mut bytes, at.size[0], px(240.0));
        put(
            &mut bytes,
            at.size[1],
            (u64::from(1.0f32.to_bits()) << 32) | 2,
        );
        put(&mut bytes, at.min_size[0], 0xFFFF_FFFF);
        put(
            &mut bytes,
            at.margin[3],
            (u64::from(0.5f32.to_bits()) << 32) | 1,
        );
        put(&mut bytes, at.margin[0], px(0.0));
        bytes[at.position] = 1;
        bytes[at.flex_direction] = 1;
        bytes[at.display] = 1;
        let summary = StyleSummary::read(&bytes, at);
        assert_eq!(summary.width.as_deref(), Some("240px"));
        assert_eq!(summary.height.as_deref(), Some("100%"));
        assert_eq!(summary.min_width.as_deref(), Some("auto"));
        assert_eq!(summary.max_width, None, "not set");
        assert_eq!(summary.margin.as_deref(), Some("0px - - 0.5rem"));
        assert_eq!(summary.padding, None);
        assert_eq!(
            summary.brief(),
            "absolute flex column w:240px h:100% min-w:auto m:0px - - 0.5rem"
        );
        // A refinement shorter than its offsets reads as nothing set.
        assert_eq!(StyleSummary::read(&[], at), StyleSummary::default());
    }

    #[test]
    fn the_tree_nests_paths_and_shows_what_was_seen() {
        let seen = |path: &[&str], bounds: Option<Bounds>, nth: Option<u32>| SeenId {
            id: path.last().unwrap().to_string(),
            path: path.iter().map(|s| s.to_string()).collect(),
            count: 1,
            bounds,
            style: None,
            index: nth.map(|nth| Place { nth, of: 2 }),
        };
        let b = |x: f32| {
            Some(Bounds {
                x,
                y: 0.0,
                width: 10.5,
                height: 20.0,
            })
        };
        let elements = [
            seen(&["root", "app-body", "div:nth-child(2)"], b(80.0), Some(2)),
            seen(&["root", "app-body", "div:nth-child(1)"], b(0.0), Some(1)),
            seen(&["root", "app-body"], b(0.0), None),
            seen(
                &["root", "app-body", "div:nth-child(1)", "sidebar-nav"],
                None,
                None,
            ),
        ];
        assert_eq!(
            tree(&elements, Some("#app-body")),
            [
                "# root > app-body",
                "app-body  @0,0 10.5x20  x1",
                "  div:nth-child(1)  @0,0 10.5x20  nth 1/2  x1",
                "    sidebar-nav  x1",
                "  div:nth-child(2)  @80,0 10.5x20  nth 2/2  x1",
            ]
        );
        assert_eq!(tree(&elements, None)[0], "root");
        assert!(tree(&elements, Some("nowhere")).is_empty());
    }

    #[test]
    fn the_control_file_reads_as_not_recording_when_missing_or_broken() {
        let dir = std::env::temp_dir().join(format!("phoecord-eid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_control(&dir), Control::default());
        std::fs::write(control_path(&dir), b"{not json").unwrap();
        assert_eq!(read_control(&dir), Control::default());
        let want = Control {
            record: true,
            dump: 2,
            reset: 1,
        };
        write_json(&control_path(&dir), &want).unwrap();
        assert_eq!(read_control(&dir), want);
        // An older file without the serials is still read.
        std::fs::write(control_path(&dir), br#"{"record":true}"#).unwrap();
        assert!(read_control(&dir).record);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
