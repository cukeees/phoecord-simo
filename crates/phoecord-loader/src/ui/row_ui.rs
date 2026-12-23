//! What a message row shows for MessageLogger and Translate (task 2.4.9): the part that does not
//! depend on GPUI. [`plan`] turns what the plugins keep about one message into a [`RowPlan`]: how
//! the client's own element is wrapped (red text, a wash) or hidden, the [`Node`]s that go under
//! it, and a button pinned over it that shows while the row is hovered. `hooks::row_ui` draws it.
//!
//! What it shows follows Vencord's MessageLogger and Translate (GPL-3.0-or-later, by Vendicated
//! and contributors): `deleteStyle` (a red overlay over the whole message, Vencord's
//! `hsl(0 85% 61% / 15%)`, the default here; or red text), with no line of its own under a
//! deleted message; `inlineEdits` (earlier versions shown with the message, each with
//! "(edited)" as Vencord's `messagelogger-edited`; otherwise behind a "History" button) and
//! PhoeCord's `editStyle` (where and how: `below`, small and muted under the message's content
//! as the reference mod has them, the default; `above`, Vencord's, at the message's text size, faded,
//! above its text),
//! `collapseDeleted` (a deleted message folded into one line until shown), attachments an edit
//! removed, the
//! translation under the message with "Dismiss", and a "Translate" button on hover. Motion: what
//! appears fades in and slides up into place, a pill pops in, the overlay's tint eases in, and
//! "Translating…" pulses until the answer is drawn.
//!
//! AntiRickroll (task P.8): a message with a rickroll link gets the script's red line under it
//! ("⚠️ This link is a known rickroll."), and, where clicks reach PhoeCord, a "Details" link
//! that opens the plugin's Rickroll Check window.
//!
//! FakeNitro (task 2.4.11): a message whose links stand for emoji or stickers
//! ([`phoecord_plugins::fake_nitro_view`]) gets the pictures under it (2.4.10, with the client's
//! image element of 2.4.12; nothing where it is not located) and no words: the name and Vencord's
//! notice ("renders like a real emoji only for you") are in a tooltip over the picture the
//! pointer is on, as Vencord has them in the emoji's popout.

use super::actions::Actions;
use super::kit::{Axis, Hover, Node, Press, Size, Surface, Tone};
use super::labels::{FAKE_EMOJI_NOTICE, FAKE_STICKER_NOTICE};
use super::motion::{Ease, Key, Motions, POP, TINT, mix};
use super::translation;
use phoecord_i18n::{Args, Localizer};
use phoecord_plugins::anti_rickroll::Rickroll;
use phoecord_plugins::fake_nitro_view::Transformed;
use phoecord_plugins::message_logger::{Mark, rfc3339};
use phoecord_plugins::translate::MessageTranslation;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The hover group of a row PhoeCord composed.
pub const ROW_GROUP: &str = "phoecord-row";

/// Whether Translate's button is in the client's native hover bar (P.96). When it is, the row
/// does not draw its own floating button.
static NATIVE_TRANSLATE: AtomicBool = AtomicBool::new(false);

/// Says whether Translate's button is in the client's native hover bar.
pub fn set_native_translate(on: bool) {
    NATIVE_TRANSLATE.store(on, Ordering::Release);
}

/// Whether the native hover bar button is installed.
pub fn native_translate() -> bool {
    NATIVE_TRANSLATE.load(Ordering::Acquire)
}

/// The keys of the row's strings, so a test can check both languages have them.
pub const KEYS: &[&str] = &[
    "phoenix-message-deleted",
    "phoenix-message-edited",
    "phoenix-row-history",
    "phoenix-row-hide-history",
    "phoenix-row-deleted-at",
    "phoenix-row-edited-mark",
    "phoenix-row-removed-files",
    "phoenix-row-empty",
    "phoenix-row-hidden",
    "phoenix-row-show",
    "phoenix-row-hide",
    "phoenix-translate-original",
    "phoenix-translate-mark",
    "phoenix-translate-dismiss",
    "phoenix-translate-copy",
    "phoenix-translate-button",
    "phoenix-row-rickroll-known",
    "phoenix-row-rickroll-custom",
    "phoenix-row-rickroll-details",
    "phoenix-remove-deleted-button",
];

/// Vencord's `deleteStyle`. The overlay is the default here (the owner's ruling, 2026-12-13);
/// Vencord's own default is `text`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeleteStyle {
    /// The message's text in red.
    Text,
    /// A red tint over the whole message, its text in its own colour.
    #[default]
    Overlay,
}

impl DeleteStyle {
    /// `text` (any case, spaces around it) is the text style; anything else the overlay.
    pub fn parse(value: &str) -> DeleteStyle {
        if value.trim().eq_ignore_ascii_case("text") {
            DeleteStyle::Text
        } else {
            DeleteStyle::Overlay
        }
    }

    /// The setting's value, as `config.toml` keeps it.
    pub fn name(self) -> &'static str {
        match self {
            DeleteStyle::Text => "text",
            DeleteStyle::Overlay => "overlay",
        }
    }
}

/// The overlay's opacity: Vencord's `deleteStyleOverlay.css` tints with 15%.
pub const WASH: f32 = 0.15;

/// Where an edited message's earlier versions go, and how they look (`editStyle`, PhoeCord's
/// own key: Vencord has only the `above` look and no setting for it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditStyle {
    /// Under the message's content, small and muted, each with "(edited)" (the reference mod place,
    /// the layout since 1.0.4).
    #[default]
    Below,
    /// Above the message's current text, at its size and in its colour, faded, each with
    /// "(edited)": Vencord's `inlineEdits`, its `messagelogger-edited`.
    Above,
}

impl EditStyle {
    /// `above` (any case, spaces around it) is Vencord's look; anything else the default.
    pub fn parse(value: &str) -> EditStyle {
        if value.trim().eq_ignore_ascii_case("above") {
            EditStyle::Above
        } else {
            EditStyle::Below
        }
    }

    /// The setting's value, as `config.toml` keeps it.
    pub fn name(self) -> &'static str {
        match self {
            EditStyle::Below => "below",
            EditStyle::Above => "above",
        }
    }
}

/// How opaque an earlier version is in the `above` style: Vencord's dark theme draws
/// `messagelogger-edited` at `brightness(80%)`.
pub const EDITED_DIM: f32 = 0.8;

/// The row's settings, read from `[plugins.message_logger]` and `[plugins.translate]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowSettings {
    pub delete_style: DeleteStyle,
    pub inline_edits: bool,
    pub edit_style: EditStyle,
    pub collapse_deleted: bool,
    /// The "Translate" button on hover (Translate is on).
    pub translate_button: bool,
    /// Where the message's text starts, in pixels from the row's left edge: what is drawn
    /// under the message starts there too ([`RowPlan::indent`]). `0.0` on the builds whose row
    /// element is the text column itself.
    pub text_column: f32,
}

impl Default for RowSettings {
    fn default() -> Self {
        RowSettings {
            delete_style: DeleteStyle::Overlay,
            inline_edits: true,
            edit_style: EditStyle::Below,
            collapse_deleted: false,
            translate_button: true,
            text_column: 0.0,
        }
    }
}

/// What a click on the row does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowAction {
    Dismiss(u64),
    Translate {
        message: u64,
        channel: u64,
    },
    /// Open or close a message's history.
    History(u64),
    /// Show or fold a collapsed deleted message.
    Reveal(u64),
    /// Take a deleted message MessageLogger kept off the screen and out of its log (P.101).
    RemoveDeleted {
        message: u64,
        channel: u64,
    },
    /// Open AntiRickroll's window for a message.
    Rickroll {
        message: u64,
        channel: u64,
    },
    /// Put the translated text on the clipboard.
    CopyTranslation {
        message: u64,
        text: String,
    },
}

/// What the user opened, by message.
#[derive(Default)]
pub struct RowState {
    open_history: HashSet<u64>,
    revealed: HashSet<u64>,
}

impl RowState {
    pub fn toggle_history(&mut self, id: u64) {
        if !self.open_history.remove(&id) {
            self.open_history.insert(id);
        }
    }

    pub fn open_history_contains(&self, id: u64) -> bool {
        self.open_history.contains(&id)
    }

    pub fn toggle_revealed(&mut self, id: u64) {
        if !self.revealed.remove(&id) {
            self.revealed.insert(id);
        }
    }
}

/// What is known about one row's message.
#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    pub id: u64,
    pub mark: Option<&'a Mark>,
    pub translation: Option<&'a MessageTranslation>,
    /// Its channel, for the "Translate" button; `None` hides it.
    pub channel: Option<u64>,
    /// Its links FakeNitro draws as emoji or stickers.
    pub fake: Option<&'a Transformed>,
    /// Its rickroll link, as AntiRickroll found it.
    pub rickroll: Option<&'a Rickroll>,
    /// RoleColorEverywhere's colour for the message's text (P.57), already mixed.
    pub role_color: Option<u32>,
}

/// What a plan is made with, for one draw.
pub struct Ctx<'a> {
    pub motions: &'a mut Motions,
    pub actions: &'a mut Actions<RowAction>,
    pub now: Instant,
    pub tr: &'a Localizer,
    /// An ISO time as a short local one.
    pub time: &'a dyn Fn(&str) -> Option<String>,
    /// Clicks reach PhoeCord: else no button is drawn.
    pub clickable: bool,
}

/// How the client's element is wrapped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Around {
    /// The text colour of everything in it.
    pub text: Option<Tone>,
    /// A tint behind it, and how opaque.
    pub wash: Option<(Tone, f32)>,
}

/// What to do with one row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowPlan {
    pub around: Option<Around>,
    /// Leave the client's element out.
    pub hide: bool,
    /// MessageLogger's earlier versions (or its "History" controls): right under the message's
    /// content, in the row (owner's ruling after 1.0.6: never above the header); otherwise
    /// first under the message. Right above the content with [`RowPlan::edits_above`].
    pub edits: Option<Node>,
    /// `editStyle = "above"`: [`RowPlan::edits`] go right above the message's content (its
    /// body, under the header), Vencord's place, instead of under it.
    pub edits_above: bool,
    /// The message's text as the client draws it.
    pub content: Option<String>,
    /// The names the author's header may show.
    pub names: Vec<String>,
    /// Translate's card (translating, translation or error): right under the message's body
    /// (the source message), else under the row.
    pub translation: Option<Node>,
    pub below: Vec<Node>,
    /// Pixels what is under the message is moved right: the message text's column.
    pub indent: f32,
    /// Shown over the row's top right while it is hovered.
    pub pinned: Option<Node>,
    /// Something below is shown only while the row is hovered: the row is the hover group.
    pub reveals: bool,
    /// Something shown changes once a second (a countdown): the row is drawn again at the next
    /// whole second.
    pub counts: bool,
    /// A deleted message shown (not folded): its media get MessageLogger's red, in both
    /// `deleteStyle`s.
    pub deleted: bool,
}

impl RowPlan {
    pub fn is_empty(&self) -> bool {
        self.around.is_none()
            && !self.hide
            && self.edits.is_none()
            && self.translation.is_none()
            && self.below.is_empty()
            && self.pinned.is_none()
    }
}

/// The most emoji and stickers FakeNitro draws in a row (2.4.10), and their sizes.
const FAKE_EMOJI_IMAGES: usize = crate::ipc::FAKE_EMOJIS;
const FAKE_STICKER_IMAGES: usize = crate::ipc::FAKE_STICKERS;
const FAKE_EMOJI_PX: f32 = 32.0;
const FAKE_STICKER_PX: f32 = 160.0;

/// How long one pulse of "Translating…" takes.
const PULSE: Duration = Duration::from_millis(1200);
/// The longest text of an earlier version shown on a line.
const VERSION_CHARS: usize = 400;

impl Ctx<'_> {
    fn t(&self, key: &str) -> String {
        self.tr.t(key)
    }

    fn t1(&self, key: &str, name: &str, value: &str) -> String {
        let mut args = Args::new();
        args.set(name.to_string(), value.to_string());
        self.tr.t_args(key, &args)
    }

    fn press(&mut self, kind: &str, id: u64, action: RowAction) -> Press {
        Press {
            id: format!("pc-row-{kind}-{id}"),
            key: self.actions.key(&action),
        }
    }

    /// The entrance of `key` as a node's motion.
    fn enter(&mut self, node: Node, key: Key) -> Node {
        let entrance = self.motions.entrance(key, self.now);
        node.motion(entrance)
    }

    /// A pop-in: fades in and slides a little more, past its place and back.
    fn pop(&mut self, node: Node, key: Key) -> Node {
        let p = self.motions.progress(key, POP, self.now);
        node.motion(super::motion::Entrance {
            opacity: p.clamp(0.0, 1.0),
            offset: 4.0 * (1.0 - p),
        })
    }
}

/// The plan for `row`; empty when neither plugin has something to show.
pub fn plan(row: &Row<'_>, s: &RowSettings, state: &RowState, ctx: &mut Ctx<'_>) -> RowPlan {
    let mut out = RowPlan {
        indent: s.text_column,
        ..RowPlan::default()
    };
    if let Some(mark) = row.mark {
        logged(row.id, mark, s, state, ctx, &mut out);
    }
    // The author's role colour on the text, unless a deleted message is already drawn red.
    if let Some(rgb) = row.role_color
        && out.around.as_ref().is_none_or(|a| a.text.is_none())
    {
        let around = out.around.get_or_insert(Around {
            text: None,
            wash: None,
        });
        around.text = Some(Tone::Rgb(rgb));
    }
    if let Some(fake) = row.fake.filter(|f| !f.is_empty())
        && !out.hide
    {
        out.below.extend(fake_nitro(fake, ctx));
    }
    if let Some(hit) = row.rickroll
        && !out.hide
    {
        out.below.push(rickroll(row.id, hit, ctx));
    }
    let deleted = row.mark.is_some_and(|mark| mark.deleted);
    match row.translation.filter(|_| !deleted) {
        Some(shown) => out.translation = Some(translated(row.id, shown, ctx)),
        None => {
            if let (true, true, Some(channel)) = (s.translate_button, ctx.clickable, row.channel)
                && !native_translate()
                && !deleted
            {
                let press = ctx.press(
                    "translate",
                    row.id,
                    RowAction::Translate {
                        message: row.id,
                        channel,
                    },
                );
                let button = Node::button(ctx.t("phoenix-translate-button"), Tone::Accent, press)
                    .hover(Hover::Reveal {
                        group: ROW_GROUP,
                        until: 0.0,
                    });
                out.pinned = Some(button);
            }
        }
    }
    // P.101, as Vencord's trash button on a deleted message: shown while the row is hovered,
    // beside "Translate" when that is there.
    if let (true, true, true, Some(channel)) = (
        row.mark.is_some_and(|m| m.deleted),
        !out.hide,
        ctx.clickable,
        row.channel,
    ) {
        let press = ctx.press(
            "remove",
            row.id,
            RowAction::RemoveDeleted {
                message: row.id,
                channel,
            },
        );
        let button = Node::button(ctx.t("phoenix-remove-deleted-button"), Tone::Danger, press)
            .hover(Hover::Reveal {
                group: ROW_GROUP,
                until: 0.0,
            });
        out.pinned = Some(match out.pinned.take() {
            Some(translate) => Node::row(6.0, vec![button, translate]),
            None => button,
        });
    }
    out
}

/// AntiRickroll's line: the script's warning in red, and a "Details" link to its window when
/// clicks reach PhoeCord.
fn rickroll(id: u64, hit: &Rickroll, ctx: &mut Ctx<'_>) -> Node {
    let key = if hit.custom {
        "phoenix-row-rickroll-custom"
    } else {
        "phoenix-row-rickroll-known"
    };
    let warning = Node::text(ctx.t(key), Tone::Danger, Size::Small);
    if !ctx.clickable {
        return warning;
    }
    let press = ctx.press(
        "rickroll",
        id,
        RowAction::Rickroll {
            message: id,
            channel: hit.channel,
        },
    );
    let details = Node::link(ctx.t("phoenix-row-rickroll-details"), Tone::Accent, press);
    Node::row(6.0, vec![warning, details]).wrap_children()
}

/// FakeNitro's pictures (2.4.10): the emoji, then the stickers, each with its name and Vencord's
/// notice in a tooltip over it. `None` for a message with none.
fn fake_nitro(fake: &Transformed, ctx: &Ctx<'_>) -> Option<Node> {
    let emojis = fake.emojis.iter().take(FAKE_EMOJI_IMAGES).map(|e| {
        // The proxy sends no names.
        let name = (!e.name.is_empty()).then(|| format!(":{}:", e.name));
        (e.image_url(64), FAKE_EMOJI_PX, name, FAKE_EMOJI_NOTICE)
    });
    let stickers = fake.stickers.iter().take(FAKE_STICKER_IMAGES).map(|s| {
        let name = (!s.name.is_empty()).then(|| s.name.clone());
        (s.image_url(160), FAKE_STICKER_PX, name, FAKE_STICKER_NOTICE)
    });
    let pictures: Vec<Node> = emojis
        .chain(stickers)
        .zip(fake_groups())
        .map(|((url, side, name, notice), group)| {
            let mut lines = Vec::new();
            lines.extend(name.map(|name| Node::text(name, Tone::Rgb(TIP_NAME), Size::Small)));
            lines.push(Node::text(
                ctx.t(notice),
                Tone::Rgb(TIP_TEXT),
                Size::Caption,
            ));
            let tip = Node::column(2.0, lines)
                .surface(Surface::Tip { above: side })
                .hover(Hover::Reveal { group, until: 0.0 });
            Node::row(0.0, vec![Node::image(url, side, side), tip]).hover(Hover::Group(group))
        })
        .collect();
    (!pictures.is_empty()).then(|| Node::row(4.0, pictures).wrap_children())
}

/// The hover groups of [`fake_nitro`]'s pictures, one each: only the picture under the pointer
/// shows its tooltip.
fn fake_groups() -> impl Iterator<Item = &'static str> {
    static NAMES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            (0..FAKE_EMOJI_IMAGES + FAKE_STICKER_IMAGES)
                .map(|i| &*Box::leak(format!("phoecord-fake-{i}").into_boxed_str()))
                .collect()
        })
        .iter()
        .copied()
}

/// A tooltip's name and text, on [`Surface::Tip`].
const TIP_NAME: u32 = 0x00ff_ffff;
const TIP_TEXT: u32 = 0x00db_dee1;

/// The reference mod red (`#F23F43`) for a deleted message's text and lines.
pub const DELETED_RED: Tone = Tone::Rgb(phoecord_plugins::message_logger::RED & 0x00FF_FFFF);

/// MessageLogger's row as Vencord draws it: a deleted message keeps its avatar, name and text
/// in place, under a red overlay (or with its text in red), and gets no line of its own; the
/// earlier versions go under its content, small and muted (`editStyle` `below`), or above it at
/// the text's size, faded (`above`), red once deleted in the text style, each with "(edited)". A collapsed deleted message is one line, "Deleted · 12:34", until shown.
fn logged(
    id: u64,
    mark: &Mark,
    s: &RowSettings,
    state: &RowState,
    ctx: &mut Ctx<'_>,
    out: &mut RowPlan,
) {
    let collapsed = mark.deleted && s.collapse_deleted && !state.revealed.contains(&id);
    if mark.deleted {
        if collapsed {
            out.hide = true;
        } else {
            out.deleted = true;
            let tint = ctx
                .motions
                .progress(Key::new("ml-tint", id, 0), TINT, ctx.now);
            out.around = Some(match s.delete_style {
                DeleteStyle::Text => Around {
                    text: Some(DELETED_RED),
                    wash: None,
                },
                DeleteStyle::Overlay => Around {
                    text: None,
                    wash: Some((DELETED_RED, mix(0.0, WASH, tint))),
                },
            });
        }
    }
    if !collapsed && !mark.changes.is_empty() {
        let open = s.inline_edits || state.open_history.contains(&id);
        let edits = if open {
            let red = mark.deleted && s.delete_style == DeleteStyle::Text;
            // Shown at once on a click: an entrance here read as a lag (owner, live 2026-12-13).
            let mut parts = vec![match s.edit_style {
                EditStyle::Below => {
                    history_lines(mark, if red { DELETED_RED } else { Tone::Muted }, ctx)
                }
                EditStyle::Above => {
                    versions_above(mark, if red { DELETED_RED } else { Tone::Text }, ctx)
                }
            }];
            if !s.inline_edits && ctx.clickable {
                let press = ctx.press("history", id, RowAction::History(id));
                parts.push(Node::link(
                    ctx.t("phoenix-row-hide-history"),
                    Tone::Muted,
                    press,
                ));
            }
            Node::column(4.0, parts)
        } else {
            // No "Edited" pill: the client already shows "(edited)" after the text (Vencord
            // adds nothing there). Only the muted, small "History (n)" link.
            if ctx.clickable {
                let count = mark.changes.len().to_string();
                let label = ctx.t1("phoenix-row-history", "count", &count);
                let press = ctx.press("history", id, RowAction::History(id));
                Node::row(6.0, vec![Node::link(label, Tone::Muted, press)])
            } else {
                Node::row(6.0, vec![])
            }
        };
        out.edits = Some(edits);
        out.edits_above = s.edit_style == EditStyle::Above;
        out.content = Some(mark.current.content.clone()).filter(|c| !c.trim().is_empty());
        out.names = mark.names.clone();
    }
    if collapsed {
        let at = mark
            .deleted_at
            .and_then(|ms| (ctx.time)(&rfc3339(ms / 1000)));
        let text = match at {
            Some(at) => ctx.t1("phoenix-row-deleted-at", "time", &at),
            None => ctx.t("phoenix-message-deleted"),
        };
        let deleted = Node::text(text, DELETED_RED, Size::Small);
        let mut line = vec![
            ctx.pop(deleted, Key::new("ml-deleted", id, 0)),
            Node::text(ctx.t("phoenix-row-hidden"), Tone::Muted, Size::Small),
        ];
        if ctx.clickable {
            let press = ctx.press("reveal", id, RowAction::Reveal(id));
            line.push(Node::link(ctx.t("phoenix-row-show"), Tone::Accent, press));
        }
        out.below.push(Node::row(6.0, line));
    } else if mark.deleted && s.collapse_deleted && ctx.clickable {
        // Shown again: a link folds it back.
        let press = ctx.press("reveal", id, RowAction::Reveal(id));
        out.below
            .push(Node::link(ctx.t("phoenix-row-hide"), Tone::Accent, press));
    }
}

/// The earlier versions, oldest first, one line each as Vencord's `messagelogger-edited`: the
/// old text then "(edited)"; "Removed a.png" for attachments an edit removed; "(empty)" for an
/// empty version.
fn history_lines(mark: &Mark, tone: Tone, ctx: &mut Ctx<'_>) -> Node {
    let mut lines = Vec::new();
    for change in &mark.changes {
        let text = if change.removed {
            ctx.t1("phoenix-row-removed-files", "files", &change.text)
        } else {
            let mut body: String = change.text.chars().take(VERSION_CHARS).collect();
            if change.text.chars().count() > VERSION_CHARS {
                body.push('…');
            }
            if body.trim().is_empty() {
                body = ctx.t("phoenix-row-empty");
            }
            format!("{body} {}", ctx.t("phoenix-row-edited-mark"))
        };
        for part in translation::wrapped(&text) {
            lines.push(Node::text(part, tone, Size::Small));
        }
    }
    Node::column(2.0, lines)
}

/// The earlier versions, oldest first, as Vencord's `inlineEdits` draws them above the text
/// (`editStyle = "above"`): each version a block of its own at the message's text size and in
/// `tone` (the client's text colour, or the deleted red), faded to [`EDITED_DIM`] as Vencord's
/// `messagelogger-edited`, its last line followed by a small muted "(edited)" as the client's
/// own marker; "Removed a.png" for attachments an edit removed.
fn versions_above(mark: &Mark, tone: Tone, ctx: &mut Ctx<'_>) -> Node {
    let mut versions = Vec::new();
    for change in &mark.changes {
        let mut lines: Vec<Node> = if change.removed {
            let text = ctx.t1("phoenix-row-removed-files", "files", &change.text);
            translation::wrapped(&text)
                .into_iter()
                .map(|part| Node::text(part, Tone::Muted, Size::Body))
                .collect()
        } else {
            let mut body: String = change.text.chars().take(VERSION_CHARS).collect();
            if change.text.chars().count() > VERSION_CHARS {
                body.push('…');
            }
            if body.trim().is_empty() {
                body = ctx.t("phoenix-row-empty");
            }
            let mut lines: Vec<Node> = translation::wrapped(&body)
                .into_iter()
                .map(|part| Node::text(part, tone, Size::Body))
                .collect();
            let mark = Node::text(ctx.t("phoenix-row-edited-mark"), Tone::Muted, Size::Caption);
            match lines.pop() {
                Some(last) => lines.push(Node::row(4.0, vec![last, mark])),
                None => lines.push(mark),
            }
            lines
        };
        if lines.len() == 1 {
            versions.push(lines.remove(0).dim(EDITED_DIM));
        } else {
            versions.push(Node::column(0.0, lines).dim(EDITED_DIM));
        }
    }
    Node::column(2.0, versions)
}

/// What goes under a message Translate keeps something for.
fn translated(id: u64, shown: &MessageTranslation, ctx: &mut Ctx<'_>) -> Node {
    let dismiss = |ctx: &mut Ctx<'_>| {
        ctx.clickable.then(|| {
            let press = ctx.press("dismiss", id, RowAction::Dismiss(id));
            Node::link(ctx.t("phoenix-translate-dismiss"), Tone::Muted, press)
        })
    };
    match shown {
        MessageTranslation::Translating => {
            let key = Key::new("tr-pulse", id, 0);
            let t = ctx.motions.elapsed(key, ctx.now);
            ctx.motions.hold(ctx.now + Duration::from_millis(50));
            let phase = (t.as_secs_f32() / PULSE.as_secs_f32()).fract();
            let glow = Ease::InOutSine.at(1.0 - (2.0 * phase - 1.0).abs());
            let dot = Node::dot(Tone::Accent, 6.0).dim(mix(0.35, 1.0, glow));
            let line = Node::row(
                6.0,
                vec![
                    dot,
                    Node::text(
                        ctx.t("phoenix-translate-translating"),
                        Tone::Muted,
                        Size::Small,
                    ),
                ],
            );
            let quote = Node::stack(Axis::Column, 2.0, vec![line])
                .surface(Surface::Quote(Tone::Accent))
                .fill();
            ctx.enter(quote, Key::new("tr", id, 0))
        }
        MessageTranslation::Translated { native: true, .. } => {
            Node::text(ctx.t("phoenix-translate-mark"), Tone::Muted, Size::Caption)
        }
        MessageTranslation::Translated {
            text,
            source_language,
            ..
        } => {
            let mut lines: Vec<Node> =
                translation::wrapped(&phoecord_plugins::translate::row_text(text))
                    .into_iter()
                    .map(|line| Node::text(line, Tone::Text, Size::Body))
                    .collect();
            let mut foot = vec![Node::text(
                ctx.t1("phoenix-translate-from", "language", source_language),
                Tone::Muted,
                Size::Caption,
            )];
            if ctx.clickable {
                let press = ctx.press(
                    "copy",
                    id,
                    RowAction::CopyTranslation {
                        message: id,
                        text: text.clone(),
                    },
                );
                foot.push(Node::link(
                    ctx.t("phoenix-translate-copy"),
                    Tone::Muted,
                    press,
                ));
            }
            foot.extend(dismiss(ctx));
            lines.push(Node::row(8.0, foot));
            let quote = Node::column(4.0, lines)
                .surface(Surface::Quote(Tone::Accent))
                .fill();
            ctx.enter(quote, Key::new("tr", id, 1))
        }
        MessageTranslation::Sent {
            source_language, ..
        } => {
            let mut foot = vec![Node::text(
                ctx.t1("phoenix-translate-from", "language", source_language),
                Tone::Muted,
                Size::Caption,
            )];
            foot.extend(dismiss(ctx));
            ctx.enter(Node::row(8.0, foot), Key::new("tr", id, 2))
        }
        MessageTranslation::Failed { error } => {
            let mut lines: Vec<Node> =
                translation::wrapped(&ctx.t1("phoenix-translate-failed", "error", error))
                    .into_iter()
                    .map(|line| Node::text(line, Tone::Danger, Size::Small))
                    .collect();
            lines.extend(dismiss(ctx));
            let quote = Node::column(4.0, lines)
                .surface(Surface::Quote(Tone::Danger))
                .fill();
            ctx.enter(quote, Key::new("tr", id, 3))
        }
    }
}

/// GPUI content for the Windows hover component.
#[cfg(any(test, all(native_hooks, feature = "dll")))]
pub(crate) fn quick_button(press: Press, label: String, tone: Tone, translated: bool) -> Node {
    let icon = Node::Icon {
        path: if translated {
            "icons/Undo.svg"
        } else {
            "icons/Language.svg"
        },
        size: 20.0,
        color: tone.rgb().unwrap_or_default(),
        text: if translated { "↶" } else { "文" }.into(),
    };
    const HINT: &str = "pc-translate-hint";
    let hint = Node::row(
        0.0,
        vec![Node::text(label, Tone::Rgb(0xffffff), Size::Small)],
    )
    .surface(Surface::ActionHint)
    .hover(Hover::Reveal {
        group: HINT,
        until: 0.0,
    });
    Node::row(0.0, vec![icon, hint])
        .surface(Surface::IconButton)
        .press(press)
        .hover(Hover::Group(HINT))
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugins::message_logger::{Change, Version};

    const ID: u64 = 1_576_002_719_922_262_037;

    struct Fixture {
        motions: Motions,
        actions: Actions<RowAction>,
        tr: Localizer,
        clickable: bool,
    }

    impl Fixture {
        fn new(frames: bool) -> Fixture {
            Fixture {
                motions: Motions::new(frames),
                actions: Actions::default(),
                tr: Localizer::new("en"),
                clickable: true,
            }
        }

        fn plan(&mut self, row: &Row<'_>, s: &RowSettings, state: &RowState) -> RowPlan {
            self.plan_at(row, s, state, Instant::now())
        }

        fn plan_at(
            &mut self,
            row: &Row<'_>,
            s: &RowSettings,
            state: &RowState,
            now: Instant,
        ) -> RowPlan {
            let time = |iso: &str| iso.get(11..16).map(str::to_string);
            let mut ctx = Ctx {
                motions: &mut self.motions,
                actions: &mut self.actions,
                now,
                tr: &self.tr,
                time: &time,
                clickable: self.clickable,
            };
            plan(row, s, state, &mut ctx)
        }
    }

    fn row<'a>(mark: Option<&'a Mark>, tr: Option<&'a MessageTranslation>) -> Row<'a> {
        Row {
            id: ID,
            mark,
            translation: tr,
            channel: None,
            fake: None,
            rickroll: None,
            role_color: None,
        }
    }

    fn fake(emojis: &[&str], stickers: &[&str]) -> Transformed {
        use phoecord_plugins::fake_nitro_view::{FakeEmoji, FakeSticker};
        Transformed {
            emojis: emojis
                .iter()
                .enumerate()
                .map(|(i, name)| FakeEmoji {
                    range: 0..1,
                    id: i as u64 + 1,
                    name: name.to_string(),
                    animated: false,
                })
                .collect(),
            stickers: stickers
                .iter()
                .enumerate()
                .map(|(i, name)| FakeSticker {
                    range: None,
                    id: i as u64 + 100,
                    name: name.to_string(),
                    gif: false,
                })
                .collect(),
            hidden: Vec::new(),
        }
    }

    /// The pictures of a FakeNitro row: each one's address, its tooltip's texts and its group.
    fn pictures(below: &Node) -> Vec<(String, Vec<String>, &'static str)> {
        let row = below.boxed().expect("a row of pictures");
        row.children
            .iter()
            .map(|one| {
                let one = one.boxed().expect("a picture and its tooltip");
                let [Node::Image { url, .. }, tip] = &one.children[..] else {
                    panic!("not a picture and a tooltip: {one:?}");
                };
                let Hover::Group(group) = one.hover else {
                    panic!("no hover group: {one:?}");
                };
                let boxed = tip.boxed().unwrap();
                assert!(matches!(boxed.surface, Surface::Tip { .. }));
                assert_eq!(boxed.hover, Hover::Reveal { group, until: 0.0 });
                let texts = tip.texts().into_iter().map(str::to_owned).collect();
                (url.clone(), texts, group)
            })
            .collect()
    }

    fn fake_row(fake: &Transformed) -> Row<'_> {
        Row {
            fake: Some(fake),
            rickroll: None,
            role_color: None,
            ..row(None, None)
        }
    }

    #[test]
    fn fake_nitro_shows_only_pictures_and_names_them_in_their_own_tooltips() {
        let mut f = Fixture::new(true);
        let fake = fake(&["wave", "cat"], &["Wumpus"]);
        let out = f.plan(
            &fake_row(&fake),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert!(!out.reveals, "nothing waits on the row's own hover");
        assert_eq!(out.below.len(), 1);
        let shown = pictures(&out.below[0]);
        assert_eq!(shown.len(), 3);
        assert!(
            shown[0]
                .0
                .starts_with("https://cdn.discordapp.com/emojis/1.")
        );
        for (picture, name, notice) in [
            (0, ":wave:", "FakeNitro emoji"),
            (1, ":cat:", "FakeNitro emoji"),
            (2, "Wumpus", "FakeNitro sticker"),
        ] {
            let texts = &shown[picture].1;
            assert_eq!(texts[0], name);
            assert!(texts[1].contains(notice), "{texts:?}");
        }
        assert_ne!(shown[0].2, shown[1].2, "one tooltip at a time");
    }

    #[test]
    fn fake_nitro_without_a_name_has_only_the_notice_and_nothing_for_no_pictures() {
        let mut f = Fixture::new(false);
        let (s, state) = (RowSettings::default(), RowState::default());
        let nameless = fake(&[""], &[]);
        let out = f.plan(&fake_row(&nameless), &s, &state);
        assert_eq!(pictures(&out.below[0])[0].1.len(), 1);
        let many = vec!["a"; FAKE_EMOJI_IMAGES + 4];
        let many = fake(&many, &["s"; FAKE_STICKER_IMAGES + 1]);
        let out = f.plan(&fake_row(&many), &s, &state);
        assert_eq!(
            pictures(&out.below[0]).len(),
            FAKE_EMOJI_IMAGES + FAKE_STICKER_IMAGES
        );
        assert!(
            f.plan(&fake_row(&fake(&[], &[])), &s, &state).is_empty(),
            "no pictures, nothing drawn"
        );
    }

    #[test]
    fn a_folded_deleted_message_shows_no_fake_nitro_pictures() {
        let mut f = Fixture::new(false);
        let mark = deleted();
        let fake = fake(&["wave"], &[]);
        let r = Row {
            fake: Some(&fake),
            rickroll: None,
            role_color: None,
            ..row(Some(&mark), None)
        };
        let s = RowSettings {
            collapse_deleted: true,
            ..RowSettings::default()
        };
        let out = f.plan(&r, &s, &RowState::default());
        assert!(out.hide);
        assert!(!format!("{:?}", out.below).contains("Tip"));
    }

    /// 2026-12-02 10:31:00 and 10:00:00 / 10:01:00 UTC, in milliseconds.
    const DELETED_AT: u64 = 1_796_207_460_000;
    const EDITED_AT: u64 = 1_796_205_600_000;

    fn deleted() -> Mark {
        Mark {
            deleted: true,
            deleted_at: Some(DELETED_AT),
            channel_id: 9,
            posted_at: Some("2026-12-02T10:31:00+00:00".into()),
            ..Mark::default()
        }
    }

    fn edited() -> Mark {
        Mark {
            channel_id: 9,
            posted_at: Some("2026-12-02T10:00:00+00:00".into()),
            changes: vec![Change {
                text: "helo".into(),
                removed: false,
                at: EDITED_AT,
            }],
            history: vec![Version {
                content: "helo".into(),
                at: Some("2026-12-02T10:00:00Z".into()),
            }],
            current: Version {
                content: "hello".into(),
                at: Some("2026-12-02T10:01:00+00:00".into()),
            },
            ..Mark::default()
        }
    }

    /// The earlier versions, then the translation and what is under the message.
    fn texts(plan: &RowPlan) -> Vec<String> {
        plan.edits
            .iter()
            .chain(&plan.translation)
            .chain(&plan.below)
            .flat_map(|n| n.texts())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn nothing_known_is_an_empty_plan() {
        let mut f = Fixture::new(true);
        let plan = f.plan(
            &row(None, None),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert!(plan.is_empty());
    }

    /// Vencord's overlay, the default: the message stays as it is under a red tint, with no
    /// line of its own.
    #[test]
    fn a_deleted_message_gets_the_red_overlay_and_no_line() {
        let mut f = Fixture::new(false);
        let mark = deleted();
        let plan = f.plan(
            &row(Some(&mark), None),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert_eq!(RowSettings::default().delete_style, DeleteStyle::Overlay);
        assert_eq!(DELETED_RED, Tone::Rgb(0xF2_3F43));
        assert_eq!(
            plan.around,
            Some(Around {
                text: None,
                wash: Some((DELETED_RED, WASH)),
            })
        );
        assert!(!plan.hide);
        assert!(texts(&plan).is_empty(), "{:?}", texts(&plan));
    }

    /// The text style: the text in red, and no line either.
    #[test]
    fn the_text_style_reddens_the_text_without_a_line() {
        let mut f = Fixture::new(false);
        let mark = deleted();
        let s = RowSettings {
            delete_style: DeleteStyle::Text,
            ..RowSettings::default()
        };
        let plan = f.plan(&row(Some(&mark), None), &s, &RowState::default());
        assert_eq!(
            plan.around,
            Some(Around {
                text: Some(DELETED_RED),
                wash: None
            })
        );
        assert!(texts(&plan).is_empty());
    }

    /// The reference mod keys and values still read; anything but `text` is the overlay.
    #[test]
    fn delete_style_parses_vencords_values_with_the_overlay_as_default() {
        assert_eq!(DeleteStyle::parse("text"), DeleteStyle::Text);
        assert_eq!(DeleteStyle::parse("overlay"), DeleteStyle::Overlay);
        assert_eq!(DeleteStyle::parse(""), DeleteStyle::Overlay);
        // A hand-edited `config.toml`.
        assert_eq!(DeleteStyle::parse(" Text "), DeleteStyle::Text);
    }

    /// The tint is clearly visible on Discord's dark theme (12% was not, live on 2.0.101321):
    /// Vencord's 15%, eased in from nothing.
    #[test]
    fn the_overlay_style_eases_a_visible_red_wash_in() {
        let mut f = Fixture::new(true);
        let mark = deleted();
        let s = RowSettings {
            delete_style: DeleteStyle::Overlay,
            ..RowSettings::default()
        };
        let t0 = Instant::now();
        let first = f.plan_at(&row(Some(&mark), None), &s, &RowState::default(), t0);
        let wash = |p: &RowPlan| p.around.unwrap().wash.unwrap().1;
        assert_eq!(wash(&first), 0.0);
        assert!(f.motions.moving(t0));
        let later = f.plan_at(
            &row(Some(&mark), None),
            &s,
            &RowState::default(),
            t0 + Duration::from_secs(1),
        );
        assert!((wash(&later) - WASH).abs() < 1e-6);
        const { assert!(WASH >= 0.15, "Vencord's hsl(0 85% 61% / 15%)") };
        assert_eq!(later.around.unwrap().text, None);
    }

    /// What goes under the message starts in its text column, past the avatar's gutter.
    #[test]
    fn what_is_under_the_message_starts_in_the_text_column() {
        let mut f = Fixture::new(false);
        let mark = edited();
        let s = RowSettings {
            text_column: 72.0,
            ..RowSettings::default()
        };
        let plan = f.plan(&row(Some(&mark), None), &s, &RowState::default());
        assert_eq!(plan.indent, 72.0);
        let plan = f.plan(&row(None, None), &s, &RowState::default());
        assert_eq!(plan.indent, 72.0);
        assert!(plan.is_empty(), "an indent alone is nothing to draw");
        assert_eq!(RowSettings::default().text_column, 0.0);
    }

    #[test]
    fn a_collapsed_deleted_message_is_one_line_until_shown() {
        let mut f = Fixture::new(false);
        let mark = deleted();
        let s = RowSettings {
            collapse_deleted: true,
            ..RowSettings::default()
        };
        let mut state = RowState::default();
        let plan = f.plan(&row(Some(&mark), None), &s, &state);
        assert!(plan.hide && plan.around.is_none());
        assert_eq!(texts(&plan), ["Deleted · 10:31", "Deleted message", "Show"]);
        let key = plan.below[0].presses()[0].key;
        assert_eq!(f.actions.get(key), Some(&RowAction::Reveal(ID)));
        state.toggle_revealed(ID);
        let plan = f.plan(&row(Some(&mark), None), &s, &state);
        assert!(!plan.hide && plan.around.is_some());
        assert_eq!(texts(&plan).last().map(String::as_str), Some("Hide"));
    }

    /// Vencord's `messagelogger-edited`: each earlier text then "(edited)", muted, with the
    /// message's current text (`content`), red once deleted only in the text style.
    #[test]
    fn edits_show_each_earlier_version_with_edited() {
        let mut f = Fixture::new(false);
        let mark = edited();
        let plan = f.plan(
            &row(Some(&mark), None),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert_eq!(plan.around, None);
        assert!(plan.below.is_empty(), "nothing under the message");
        assert_eq!(texts(&plan), ["helo (edited)"]);
        assert_eq!(plan.content.as_deref(), Some("hello"));
        let tone_of = |plan: &RowPlan| {
            fn first(node: &Node) -> Option<Tone> {
                match node {
                    Node::Text { tone, .. } => Some(*tone),
                    Node::Box(b) => b.children.iter().find_map(first),
                    _ => None,
                }
            }
            first(plan.edits.as_ref().unwrap()).unwrap()
        };
        assert_eq!(tone_of(&plan), Tone::Muted);
        let deleted = Mark {
            deleted: true,
            deleted_at: Some(DELETED_AT),
            ..edited()
        };
        let plan = f.plan(
            &row(Some(&deleted), None),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert_eq!(texts(&plan), ["helo (edited)"]);
        assert_eq!(tone_of(&plan), Tone::Muted, "the overlay keeps the colours");
        let s = RowSettings {
            delete_style: DeleteStyle::Text,
            ..RowSettings::default()
        };
        let plan = f.plan(&row(Some(&deleted), None), &s, &RowState::default());
        assert_eq!(tone_of(&plan), DELETED_RED);
    }

    /// `editStyle`: `above` in any case is Vencord's look; anything else, unset included, the
    /// layout since 1.0.4.
    #[test]
    fn edit_style_parses_above_with_below_as_default() {
        assert_eq!(EditStyle::parse("above"), EditStyle::Above);
        assert_eq!(EditStyle::parse(" Above "), EditStyle::Above);
        assert_eq!(EditStyle::parse("below"), EditStyle::Below);
        assert_eq!(EditStyle::parse(""), EditStyle::Below);
        assert_eq!(EditStyle::parse("vencord"), EditStyle::Below);
        assert_eq!(RowSettings::default().edit_style, EditStyle::Below);
        assert_eq!(EditStyle::Above.name(), "above");
        assert_eq!(EditStyle::Below.name(), "below");
    }

    /// Every text node of `node`, depth first, with its tone and size.
    fn text_nodes(node: &Node) -> Vec<(String, Tone, Size)> {
        match node {
            Node::Text { text, tone, size } => vec![(text.clone(), *tone, *size)],
            Node::Box(b) => b.children.iter().flat_map(text_nodes).collect(),
            _ => Vec::new(),
        }
    }

    /// The default, the reference mod place: under the content, small and muted, the marker in the line.
    #[test]
    fn below_the_earlier_versions_are_small_and_muted_under_the_content() {
        let mut f = Fixture::new(false);
        let mark = edited();
        let plan = f.plan(
            &row(Some(&mark), None),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert!(!plan.edits_above);
        assert_eq!(
            text_nodes(plan.edits.as_ref().unwrap()),
            [("helo (edited)".to_string(), Tone::Muted, Size::Small)]
        );
    }

    /// Vencord's `inlineEdits`: above the content, oldest first, at the message's text size in
    /// the client's text colour, each version faded to 80% (`messagelogger-edited`'s
    /// `brightness(80%)`), with a small muted "(edited)" after it.
    #[test]
    fn above_the_earlier_versions_are_full_size_faded_and_oldest_first() {
        let mut f = Fixture::new(false);
        let mark = Mark {
            changes: vec![
                Change {
                    text: "hi".into(),
                    removed: false,
                    at: EDITED_AT,
                },
                Change {
                    text: "helo".into(),
                    removed: false,
                    at: EDITED_AT,
                },
            ],
            ..edited()
        };
        let s = RowSettings {
            edit_style: EditStyle::Above,
            ..RowSettings::default()
        };
        let plan = f.plan(&row(Some(&mark), None), &s, &RowState::default());
        assert!(plan.edits_above);
        assert!(plan.below.is_empty());
        assert_eq!(
            plan.content.as_deref(),
            Some("hello"),
            "the current text last"
        );
        let edits = plan.edits.as_ref().unwrap();
        assert_eq!(
            text_nodes(edits),
            [
                ("hi".to_string(), Tone::Text, Size::Body),
                ("(edited)".to_string(), Tone::Muted, Size::Caption),
                ("helo".to_string(), Tone::Text, Size::Body),
                ("(edited)".to_string(), Tone::Muted, Size::Caption),
            ]
        );
        // The history's column holds one block per version, each faded.
        let column = edits.boxed().unwrap().children[0].boxed().unwrap();
        assert_eq!(column.children.len(), 2);
        for version in &column.children {
            assert_eq!(version.boxed().unwrap().dim, EDITED_DIM);
        }
        assert_eq!(Size::Body.px(), 14.0, "the message's own text size");
        // Deleted in the text style: the old text is red too, the marker stays muted.
        let deleted = Mark {
            deleted: true,
            deleted_at: Some(DELETED_AT),
            ..edited()
        };
        let s = RowSettings {
            delete_style: DeleteStyle::Text,
            ..s
        };
        let plan = f.plan(&row(Some(&deleted), None), &s, &RowState::default());
        assert_eq!(
            text_nodes(plan.edits.as_ref().unwrap()),
            [
                ("helo".to_string(), DELETED_RED, Size::Body),
                ("(edited)".to_string(), Tone::Muted, Size::Caption),
            ]
        );
        // Without `inlineEdits` the "History (n)" link goes above as well.
        let s = RowSettings {
            inline_edits: false,
            edit_style: EditStyle::Above,
            ..RowSettings::default()
        };
        let plan = f.plan(&row(Some(&mark), None), &s, &RowState::default());
        assert!(plan.edits_above);
        assert_eq!(texts(&plan), ["History (2)"]);
    }

    #[test]
    fn without_inline_edits_the_history_opens_with_a_button() {
        let mut f = Fixture::new(false);
        let mark = edited();
        let s = RowSettings {
            inline_edits: false,
            ..RowSettings::default()
        };
        let mut state = RowState::default();
        let plan = f.plan(&row(Some(&mark), None), &s, &state);
        assert_eq!(texts(&plan), ["History (1)"]);
        state.toggle_history(ID);
        let plan = f.plan(&row(Some(&mark), None), &s, &state);
        assert_eq!(texts(&plan), ["helo (edited)", "Hide history"]);
    }

    #[test]
    fn removed_attachments_and_empty_versions_have_their_lines() {
        let mut f = Fixture::new(false);
        let mark = Mark {
            changes: vec![
                Change {
                    text: "cat.png".into(),
                    removed: true,
                    at: EDITED_AT,
                },
                Change {
                    text: " ".into(),
                    removed: false,
                    at: EDITED_AT,
                },
            ],
            ..edited()
        };
        let plan = f.plan(
            &row(Some(&mark), None),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert_eq!(texts(&plan), ["Removed cat.png", "(empty) (edited)"]);
    }

    #[test]
    fn a_translation_enters_under_the_message_with_dismiss() {
        let mut f = Fixture::new(true);
        let shown = MessageTranslation::Translated {
            native: false,
            text: "Hello".into(),
            source_language: "French".into(),
        };
        let t0 = Instant::now();
        let plan = f.plan_at(
            &row(None, Some(&shown)),
            &RowSettings::default(),
            &RowState::default(),
            t0,
        );
        assert_eq!(
            texts(&plan),
            ["Hello", "Translated from French", "Copy", "Dismiss"]
        );
        assert!(plan.below.is_empty());
        let tr = plan.translation.as_ref().unwrap();
        let quote = tr.boxed().unwrap();
        assert_eq!(quote.surface, Surface::Quote(Tone::Accent));
        assert_eq!(quote.motion.opacity, 0.0, "it starts entering");
        assert!(
            tr.presses()
                .iter()
                .any(|p| f.actions.get(p.key) == Some(&RowAction::Dismiss(ID))),
            "Dismiss link"
        );
        assert!(
            tr.presses().iter().any(|p| matches!(
                f.actions.get(p.key),
                Some(RowAction::CopyTranslation { text, .. }) if text == "Hello"
            )),
            "Copy link"
        );
        assert!(
            plan.pinned.is_none(),
            "no quick action without a known channel"
        );
    }

    #[test]
    fn translating_pulses_and_keeps_frames_coming() {
        let mut f = Fixture::new(true);
        let t0 = Instant::now();
        let shown = MessageTranslation::Translating;
        let r = row(None, Some(&shown));
        let s = RowSettings::default();
        let dim_at = |f: &mut Fixture, at| {
            let plan = f.plan_at(&r, &s, &RowState::default(), at);
            let quote = plan.translation.as_ref().unwrap().boxed().unwrap();
            let line = quote.children[0].boxed().unwrap();
            line.children[0].boxed().unwrap().dim
        };
        let a = dim_at(&mut f, t0);
        let b = dim_at(&mut f, t0 + PULSE / 2);
        assert!(a < 0.4 && b > 0.95, "{a} {b}");
        assert!(f.motions.moving(t0 + PULSE / 2));
    }

    #[test]
    fn a_failed_translation_is_red() {
        let mut f = Fixture::new(false);
        let shown = MessageTranslation::Failed {
            error: "offline".into(),
        };
        let plan = f.plan(
            &row(None, Some(&shown)),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert_eq!(texts(&plan), ["Could not translate: offline", "Dismiss"]);
        let quote = plan.translation.as_ref().unwrap().boxed().unwrap();
        assert_eq!(quote.surface, Surface::Quote(Tone::Danger));
    }

    /// P.101: a kept deleted message can be removed but cannot be translated.
    #[test]
    fn a_deleted_message_has_a_remove_button_on_hover() {
        let mut f = Fixture::new(false);
        let mark = deleted();
        let mut r = row(Some(&mark), None);
        let s = RowSettings::default();
        // The remove action needs the message's channel.
        assert!(f.plan(&r, &s, &RowState::default()).pinned.is_none());
        r.channel = Some(9);
        let plan = f.plan(&r, &s, &RowState::default());
        let pinned = plan.pinned.unwrap();
        assert_eq!(pinned.texts(), ["Remove"]);
        let key = pinned.presses()[0].key;
        assert_eq!(
            f.actions.get(key),
            Some(&RowAction::RemoveDeleted {
                message: ID,
                channel: 9
            })
        );
        r.translation = Some(&MessageTranslation::Translating);
        assert!(f.plan(&r, &s, &RowState::default()).translation.is_none());
        // Not on a message that is not deleted, nor where clicks do not reach PhoeCord.
        let live = edited();
        let r = Row {
            channel: Some(9),
            ..row(Some(&live), None)
        };
        let plan = f.plan(&r, &s, &RowState::default());
        assert_eq!(plan.pinned.unwrap().texts(), ["Translate"]);
        f.clickable = false;
        let r = Row {
            channel: Some(9),
            ..row(Some(&mark), None)
        };
        assert!(f.plan(&r, &s, &RowState::default()).pinned.is_none());
    }

    #[test]
    fn the_translate_button_shows_on_hover_when_the_channel_is_known() {
        let mut f = Fixture::new(false);
        let mut r = row(None, None);
        let s = RowSettings::default();
        assert!(f.plan(&r, &s, &RowState::default()).pinned.is_none());
        r.channel = Some(9);
        let plan = f.plan(&r, &s, &RowState::default());
        let button = plan.pinned.unwrap();
        assert_eq!(button.texts(), ["Translate"]);
        assert_eq!(
            button.boxed().unwrap().hover,
            Hover::Reveal {
                group: ROW_GROUP,
                until: 0.0
            }
        );
        let key = button.presses()[0].key;
        assert_eq!(
            f.actions.get(key),
            Some(&RowAction::Translate {
                message: ID,
                channel: 9
            })
        );
        f.clickable = false;
        assert!(f.plan(&r, &s, &RowState::default()).pinned.is_none());
    }

    #[test]
    fn quick_actions_keep_the_same_transparent_surface() {
        for (restore, path) in [(false, "icons/Language.svg"), (true, "icons/Undo.svg")] {
            let node = quick_button(
                Press {
                    id: "test".into(),
                    key: 1,
                },
                "test".into(),
                Tone::Muted,
                restore,
            );
            let block = node.boxed().unwrap();
            assert_eq!(block.surface, Surface::IconButton);
            assert!(matches!(block.children.first(),Some(Node::Icon{path:p,..}) if *p==path));
            assert_eq!(block.hover, Hover::Group("pc-translate-hint"));
        }
    }

    #[test]
    fn both_languages_have_every_key() {
        for lang in ["en", "ru"] {
            let tr = Localizer::new(lang);
            for key in KEYS {
                assert!(tr.try_t(key).is_some(), "{lang}: {key}");
            }
        }
    }

    /// P.57: the author's role colour becomes the row's text colour; a deleted message keeps
    /// its own.
    #[test]
    fn a_role_colour_is_the_rows_text_colour() {
        let mut f = Fixture::new(false);
        let r = Row {
            role_color: Some(0x11_2233),
            ..row(None, None)
        };
        let out = f.plan(&r, &RowSettings::default(), &RowState::default());
        assert_eq!(out.around.and_then(|a| a.text), Some(Tone::Rgb(0x11_2233)));
        let plain = f.plan(
            &row(None, None),
            &RowSettings::default(),
            &RowState::default(),
        );
        assert!(plain.around.is_none());
    }

    /// P.8: the script's red line under a rickroll, by kind, with "Details" only where clicks
    /// reach PhoeCord.
    #[test]
    fn a_rickroll_gets_the_warning_and_a_details_link() {
        let known = Rickroll {
            channel: 9,
            url: "https://youtu.be/dQw4w9WgXcQ".into(),
            custom: false,
        };
        let mut f = Fixture::new(true);
        let r = Row {
            rickroll: Some(&known),
            role_color: None,
            ..row(None, None)
        };
        let out = f.plan(&r, &RowSettings::default(), &RowState::default());
        let texts = out.below[0].texts();
        assert_eq!(
            texts,
            ["⚠️ This link is a known rickroll.", "Details"],
            "{texts:?}"
        );
        let press = out.below[0].presses()[0].clone();
        assert_eq!(
            f.actions.get(press.key),
            Some(&RowAction::Rickroll {
                message: ID,
                channel: 9
            })
        );

        let custom = Rickroll {
            custom: true,
            ..known
        };
        let mut f = Fixture::new(true);
        f.clickable = false;
        let r = Row {
            rickroll: Some(&custom),
            role_color: None,
            ..row(None, None)
        };
        let out = f.plan(&r, &RowSettings::default(), &RowState::default());
        assert_eq!(
            out.below[0].texts(),
            ["⚠️ This link is matching one of your filters for rickrolls."]
        );
        assert!(out.below[0].presses().is_empty(), "no clicks: no link");
    }
}
