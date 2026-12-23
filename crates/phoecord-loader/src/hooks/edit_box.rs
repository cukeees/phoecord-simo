//! AddAttachments' button in the box a message is edited in (P.26), as Vencord's chat bar button
//! while editing.
//!
//! Phoenix draws that box with a component of its own,
//! `discord_desktop_chat_editor_view::edit_field::EditField`, not with the composer: its render is
//! [`View::EditField`] (`phoecord_sigs::locate::composer::edit_field`), `(out, &mut field, window,
//! app)`. What goes right of the text (the emoji button) comes with the field, ready made, as an
//! `AnyElement` in the field itself. So **before** the render the hook looks for that element
//! ([`trailing`]) and puts its button beside it ([`Builders::beside_named`]): the button is in the
//! row's flow, centred with the emoji button, and long text wraps before it. The field also has a
//! `Vec<AnyElement>`, which the render draws left of the text: that is not the place (seen live on
//! 2026-12-23, Stable 2.0.101989).
//!
//! Which message is edited is not a field the locator knows. The message's own row is drawn before
//! its editor, so the hook keeps the ids of the rows drawn lately ([`Rows`]) and looks for one of
//! them in the field and in what it points at ([`edited`]). The same component edits a scheduled
//! message in the inbox: that is no row of the chat, so it gets no button. Whatever is not found
//! leaves the box as the client drew it, with one line in `loader.log`.
//!
//! The button is there while the plugin's message menu entry is ([`offer`], from the list the chat
//! bar asks for every few seconds), with that entry's label, and a click is that entry's. Its icon
//! is a plus in a circle, as Vencord's.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::click::ROUTED_KEYS;
use crate::hooks::element::{Builders, Child, intern};
use crate::hooks::guard::LogFn;
use crate::hooks::header_name::{Image, element_at};
use crate::hooks::hover_card::{self, Tip};
use crate::hooks::icon_colour;
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::menu_sink::{Item, MenuSink};
use crate::hooks::message_row::row_message;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::actions::Actions;
use crate::ui::kit::{self, Hover, Node, Press};
use phoecord_core::MenuKind;
use phoecord_transport::menu::MenuClick;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// The click keys of the edit box: past the panel buttons'.
pub const EDIT_BOX_KEYS: usize = ROUTED_KEYS + (18 << 20);

/// AddAttachments, whose message menu entry (the same id) the button stands for.
const PLUGIN: &str = "add_attachments";

/// The button's element ID (element rules: `#phoecord-edit-box-buttons`).
const ID: &str = "phoecord-edit-box-buttons";
/// The prefix of the button's hover group (its key follows).
const TIP_GROUP: &str = "phoecord-edit-box-tip";
/// The client's own icon size, as in the chat bar.
const ICON_SIZE: f32 = 20.0;
/// The button's icon, the client's own.
const ICON: &str = "CirclePlus";
/// Pixels between the button and the client's, as between the chat input's: their icons are then
/// as far apart as Vencord's.
const GAP: f32 = 8.0;
const TIP_WIDTH: f32 = 144.0;

/// How much of the field is looked through: its size on Stable 2.0.101989. The closures that call
/// the render keep the field in a larger frame of their own, so a smaller field reads no further
/// than that.
const FIELD: usize = 0x128;
/// How much of what the field points at is looked through for the message's id.
const DEEP: usize = 0x60;
/// Rows remembered.
const ROWS: usize = 256;

/// The ids of the message rows drawn lately, the newest last.
#[derive(Default)]
struct Rows(VecDeque<u64>);

impl Rows {
    fn drawn(&mut self, id: u64) {
        if self.0.back() == Some(&id) {
            return;
        }
        self.0.retain(|&known| known != id);
        if self.0.len() == ROWS {
            self.0.pop_front();
        }
        self.0.push_back(id);
    }

    fn has(&self, id: u64) -> bool {
        self.0.contains(&id)
    }
}

/// The label of the entry the button stands for, while there is one.
static ENTRY: RwLock<Option<String>> = RwLock::new(None);

fn entry_of(items: &[Item]) -> Option<String> {
    items
        .iter()
        .find(|i| {
            i.plugin == PLUGIN
                && i.entry == PLUGIN
                && MenuKind::from_name(&i.menu) == Some(MenuKind::Message)
        })
        .map(|i| i.label.clone())
}

/// Tells the edit box which plugin entries there are now.
pub fn offer(items: &[Item]) {
    let now = entry_of(items);
    let mut entry = ENTRY.write().unwrap_or_else(PoisonError::into_inner);
    if *entry != now {
        *entry = now;
    }
}

/// The id of the message `field` edits: the first word in it, else in what it points at, that is
/// the id of a row drawn lately.
fn edited(memory: &impl Memory, field: usize, rows: &Rows) -> Option<u64> {
    let words = |at: usize, len: usize| {
        (0..len)
            .step_by(8)
            .map_while(move |o| memory.word(at.checked_add(o)?))
            .collect::<Vec<_>>()
    };
    let own = words(field, FIELD);
    let row = |word: &usize| Some(*word as u64).filter(|&id| rows.has(id));
    own.iter().find_map(row).or_else(|| {
        own.iter()
            .filter(|&&p| (0x1_0000..0x8000_0000_0000).contains(&p) && p.is_multiple_of(8))
            .find_map(|&p| words(p, DEEP).iter().find_map(row))
    })
}

/// The address of the element right of the text (the emoji button): the one `AnyElement` of the
/// client's kept in `field` itself. `Err` with the offsets seen when there is not exactly one.
fn trailing(memory: &impl Memory, image: Image, field: usize) -> Result<usize, Vec<usize>> {
    let seen: Vec<usize> = (0..=FIELD - 32)
        .step_by(8)
        .filter(|o| element_at(memory, image, field + o).is_some())
        .collect();
    match seen[..] {
        [o] => Ok(field + o),
        _ => Err(seen),
    }
}

/// The button of the message with click key `key`, as the client draws its own icons: grey, and
/// brighter while the pointer is on it.
fn button(key: usize, group: &'static str, label: &str) -> Option<Node> {
    let path = kit::icon_path(ICON)?;
    let icon = |color| Node::Icon {
        path,
        size: ICON_SIZE,
        color,
        text: kit::icon_fallback(label),
    };
    let lit = Node::row(0.0, vec![icon(icon_colour::hover())])
        .surface(kit::Surface::Over)
        .hover(Hover::Reveal { group, until: 0.0 });
    let glyph = Node::row(0.0, vec![icon(icon_colour::rest()), lit]);
    Some(
        Node::stack(kit::Axis::Row, 0.0, vec![glyph])
            .surface(kit::Surface::IconButton)
            .press(Press {
                id: format!("edit-box-{key}"),
                key,
            }),
    )
}

/// What the draws and the clicks share.
#[derive(Default)]
struct Shared {
    rows: Mutex<Rows>,
    keys: Mutex<Actions<u64>>,
    /// What was logged: a button drawn, a box with no known message, a box with no
    /// element to go beside.
    said: [AtomicBool; 3],
}

/// Remembers the message rows drawn.
struct RowsHook<M> {
    memory: M,
    shared: Arc<Shared>,
}

impl<M: Memory + Send + Sync + 'static> ViewHook for RowsHook<M> {
    fn before(&self, call: &RenderCall) {
        if let Some(id) = row_message(&self.memory, call.state) {
            self.shared
                .rows
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .drawn(id);
        }
    }
}

/// The hook on [`View::EditField`].
struct EditBoxHook<M> {
    memory: M,
    builders: Builders,
    image: Image,
    shared: Arc<Shared>,
    log: LogFn,
}

impl<M: Memory + Send + Sync + 'static> EditBoxHook<M> {
    fn say(&self, what: usize, line: &str) {
        if !self.shared.said[what].swap(true, Ordering::Relaxed) {
            (self.log)(line);
        }
    }

    /// The button at the click key `key`, with its tooltip, and an empty box after it: the row they
    /// go in puts its gap between its own children only, so the box is what keeps [`GAP`] pixels
    /// between the button and the client's element.
    ///
    /// # Safety
    /// As [`add`], during a draw; the element is to be used once.
    unsafe fn draw(&self, key: usize, label: &str) -> Option<[Child; 2]> {
        let group = intern(&format!("{TIP_GROUP}-{key}"))?;
        let kit = KitDraw {
            builders: &self.builders,
            key_base: EDIT_BOX_KEYS,
        };
        // SAFETY: forwarded from the caller's contract.
        let element = unsafe { kit.draw(&button(key, group, label)?) }?;
        // SAFETY: as above.
        let space = unsafe { kit.draw(&Node::row(0.0, Vec::new())) }?;
        // SAFETY: as above; the element is used once.
        let tipped = unsafe {
            hover_card::tipped(
                &self.builders,
                &self.memory,
                element,
                &Tip {
                    group,
                    text: label,
                    width: TIP_WIDTH,
                    top: -34.0,
                },
            )
        };
        Some([tipped, space])
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for EditBoxHook<M> {
    fn before(&self, call: &RenderCall) {
        // A frame never waits for the list of entries.
        let Some(label) = ENTRY.try_read().ok().and_then(|e| e.clone()) else {
            return;
        };
        let message = edited(
            &self.memory,
            call.state,
            &self
                .shared
                .rows
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let Some(message) = message else {
            return self.say(1, "edit box: no button (no message row's id in the field)");
        };
        let slot = match trailing(&self.memory, self.image, call.state) {
            Ok(slot) => slot,
            Err(seen) => {
                return self.say(
                    2,
                    &format!("edit box: no button (elements in the field at {seen:x?}, not one)"),
                );
            }
        };
        let key = self
            .shared
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .key(&message);
        // SAFETY: what `add` requires: the client's builders, inside a draw on its UI thread.
        let Some(elements) = (unsafe { self.draw(key, &label) }) else {
            return;
        };
        // SAFETY: as above. `slot` holds an `AnyElement` the field owns; it is moved into the row
        // that takes its place, and the render that follows moves that row out of the field. A
        // refusal leaves the field as it was.
        let placed = unsafe {
            self.builders
                .beside_named(&self.memory, slot, &elements, GAP, ID)
        };
        match placed {
            Ok(true) => self.say(0, "edit box: AddAttachments' button drawn"),
            Ok(false) => self.say(0, "edit box: no button (no styling)"),
            Err(e) => self.say(0, &format!("edit box: no button ({e:?})")),
        }
    }
}

/// The channel of `message`: as the gateway said, else the one shown.
fn channel_of(message: u64) -> Option<u64> {
    phoecord_plugins::translate::shared_translations()
        .channel_of(message)
        .or_else(crate::hooks::typing::shown_channel)
        .or_else(crate::hooks::row_ui::last_channel)
}

/// What a click on `message`'s button is: the plugin's menu entry on that message.
fn click_of(message: u64, channel: Option<u64>) -> Option<MenuClick> {
    Some(MenuClick::Message {
        channel_id: channel?,
        message_id: message,
    })
}

/// Registers the button on [View::EditField], and what tells it the message on
/// [`View::MessageRow`]. `sink` takes the clicks. `false`: the clicks could not be routed, and
/// nothing was registered.
///
/// # Safety
/// `builders` must be the client's own functions (or stand-ins with their effects), and the hooks
/// may run only around the renders of those two views, on the thread that draws them.
pub unsafe fn add<M: Memory + Clone + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    image: Image,
    sink: Arc<dyn MenuSink>,
    log: LogFn,
) -> bool {
    let shared = Arc::new(Shared::default());
    let clicked = shared.clone();
    let say = log.clone();
    let routed = crate::hooks::click::route(EDIT_BOX_KEYS, move |key, _app| {
        let message = clicked
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .copied();
        let Some(message) = message else { return };
        let Some(click) = click_of(message, channel_of(message)) else {
            return say("edit box: click ignored (the message's channel is not known)");
        };
        let sink = sink.clone();
        // The plugin asks Discord for the message: never on the UI thread.
        let spawned = std::thread::Builder::new()
            .name("phoecord-edit-box-click".into())
            .spawn(move || sink.click(PLUGIN, PLUGIN, click));

        if let Err(e) = spawned {
            say(&format!("edit box: no thread for the click ({e})"));
        }
    });
    if !routed {
        return false;
    }
    hooks.add(
        View::MessageRow,
        RowsHook {
            memory: memory.clone(),
            shared: shared.clone(),
        },
    );
    hooks.add(
        View::EditField,
        EditBoxHook {
            memory,
            builders,
            image,
            shared,
            log,
        },
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use std::sync::mpsc;

    const MESSAGE: u64 = 1_324_239_354_708_754_475;
    const CHANNEL: u64 = 1_324_239_354_708_000_000;

    /// Reads this process's memory, only inside the given ranges.
    #[derive(Clone)]
    struct Real(Vec<(usize, usize)>);
    impl Memory for Real {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let inside = self
                .0
                .iter()
                .any(|&(at, len)| addr >= at && addr + buf.len() <= at + len);
            if inside {
                // SAFETY: inside a live buffer of the test.
                unsafe {
                    std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len());
                }
            }
            inside
        }
    }

    fn range<T>(of: &[T]) -> (usize, usize) {
        (of.as_ptr() as usize, std::mem::size_of_val(of))
    }

    /// Where the test's field keeps the emoji button, in words (0xD0, as Stable 2.0.101989).
    const EMOJI: usize = 26;

    /// An edit box's field with the emoji button in it, a list of one element (what goes left of
    /// the text), and the message's id either in the field or in what it points at.
    struct Field {
        words: Vec<u64>,
        list: Vec<u64>,
        data: Vec<u64>,
        vtable: Vec<u64>,
        boxed: Vec<u64>,
    }

    impl Field {
        fn new(message: u64, deep: bool) -> Field {
            let mut f = Field {
                words: vec![0; FIELD / 8],
                list: vec![0; 4],
                data: vec![7; 4],
                vtable: vec![0, 32, 8, 0],
                boxed: vec![0; DEEP / 8],
            };
            f.list = vec![1, f.data.as_ptr() as u64, f.vtable.as_ptr() as u64, 0];
            f.words[9] = 1;
            f.words[10] = f.list.as_ptr() as u64;
            f.words[11] = 1;
            f.words[EMOJI..EMOJI + 4].copy_from_slice(&[
                2,
                f.data.as_ptr() as u64,
                f.vtable.as_ptr() as u64,
                0,
            ]);
            f.words[31] = f.boxed.as_ptr() as u64;
            if deep {
                f.boxed[3] = message;
            } else {
                f.words[13] = message;
            }
            f
        }

        fn memory(&self) -> Real {
            Real(vec![
                range(&self.words),
                range(&self.list),
                range(&self.data),
                range(&self.vtable),
                range(&self.boxed),
            ])
        }

        fn image(&self) -> Image {
            let (base, len) = range(&self.vtable);
            Image { base, len }
        }

        fn at(&self) -> usize {
            self.words.as_ptr() as usize
        }
    }

    fn item(plugin: &str, menu: &str, icon: Option<&str>) -> Item {
        Item {
            plugin: plugin.into(),
            entry: plugin.into(),
            label: "Add Attachments".into(),
            menu: menu.into(),
            icon: icon.map(Into::into),
            when: None,
        }
    }

    #[test]
    fn only_the_plugins_message_entry_gives_a_button() {
        assert_eq!(entry_of(&[]), None);
        assert_eq!(entry_of(&[item("other", "message", Some("Image"))]), None);
        assert_eq!(entry_of(&[item(PLUGIN, "user", Some("Image"))]), None);
        assert_eq!(
            entry_of(&[item(PLUGIN, "message", Some("Image"))]).as_deref(),
            Some("Add Attachments")
        );
    }

    #[test]
    fn the_edited_message_is_a_row_drawn_lately() {
        let mut rows = Rows::default();
        for deep in [false, true] {
            let field = Field::new(MESSAGE, deep);
            assert_eq!(edited(&field.memory(), field.at(), &Rows::default()), None);
            rows.drawn(MESSAGE);
            assert_eq!(edited(&field.memory(), field.at(), &rows), Some(MESSAGE));
        }
        // The oldest row makes room, a row drawn again stays.
        for id in 1..ROWS as u64 {
            rows.drawn(id);
        }
        rows.drawn(MESSAGE);
        rows.drawn(5000);
        assert!(rows.has(MESSAGE) && rows.has(5000) && !rows.has(1));
        assert_eq!(rows.0.len(), ROWS);
    }

    #[test]
    fn the_emoji_button_is_the_one_element_in_the_field_itself() {
        let mut field = Field::new(MESSAGE, false);
        let find = |f: &Field| trailing(&f.memory(), f.image(), f.at());
        assert_eq!(find(&field), Ok(field.at() + 8 * EMOJI));
        // A vtable outside the client's image is no element of the client's.
        let nowhere = Image { base: 0, len: 0 };
        assert_eq!(
            trailing(&field.memory(), nowhere, field.at()),
            Err(Vec::new())
        );
        // Two of them: which one is right of the text is not known.
        let emoji: [u64; 4] = field.words[EMOJI..EMOJI + 4].try_into().unwrap();
        field.words[2..6].copy_from_slice(&emoji);
        assert_eq!(find(&field), Err(vec![0x10, 8 * EMOJI]));
    }

    /// One test for what goes through [`ENTRY`], which is the process's own.
    #[test]
    fn the_button_goes_beside_the_emoji_button_and_its_click_is_the_entrys() {
        struct Sink(Mutex<mpsc::Sender<(String, String, MenuClick)>>);
        impl MenuSink for Sink {
            fn items(&self) -> Vec<Item> {
                Vec::new()
            }
            fn click(&self, plugin: &str, entry: &str, click: MenuClick) {
                let _ = self
                    .0
                    .lock()
                    .unwrap()
                    .send((plugin.into(), entry.into(), click));
            }
        }
        let shared = Arc::new(Shared::default());
        shared.rows.lock().unwrap().drawn(MESSAGE);
        let draw = |field: &Field| {
            stand_in::take();
            EditBoxHook {
                memory: field.memory(),
                builders: stand_in::BUILDERS,
                image: field.image(),
                shared: shared.clone(),
                log: Arc::new(|_: &str| {}),
            }
            .before(&RenderCall {
                view: View::EditField,
                out: 0,
                state: field.at(),
                window: 0,
                cx: 0,
            });
            stand_in::take()
        };

        // The plugin is off: the field is not touched.
        offer(&[]);
        let field = Field::new(MESSAGE, false);
        let (words, list) = (field.words.clone(), field.list.clone());
        assert!(draw(&field).is_empty());
        assert_eq!(field.words, words);

        // On: the emoji button is moved into a new row, after the button; what goes left of the
        // text is left alone.
        offer(&[item(PLUGIN, "message", Some("Image"))]);
        let calls = draw(&field);
        assert_ne!(field.words[EMOJI..EMOJI + 4], words[EMOJI..EMOJI + 4]);
        assert_eq!(field.words[..EMOJI], words[..EMOJI]);
        assert_eq!(field.list, list);
        let pushes: Vec<(usize, [u64; 4])> = calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Push { children, child } => Some((*children, *child)),
                _ => None,
            })
            .collect();
        let [.., button, space, ours, client] = pushes[..] else {
            panic!("{calls:?}");
        };
        assert_eq!(client.1, words[EMOJI..EMOJI + 4], "{calls:?}");
        // The gap is only between children of one row: the empty box after the button makes it.
        assert_eq!(button.0, space.0, "{calls:?}");
        assert_eq!(ours.0, client.0, "{calls:?}");
        assert_ne!(space.0, ours.0, "{calls:?}");

        // A message that is no row here (a scheduled one): nothing.
        let other = Field::new(MESSAGE + 1, false);
        let words = other.words.clone();
        assert!(draw(&other).is_empty());
        assert_eq!(other.words, words);
        offer(&[]);

        // A click goes to the plugin's entry with the message and its channel.
        phoecord_plugins::translate::shared_translations().put_channel(MESSAGE, CHANNEL);
        assert_eq!(channel_of(MESSAGE), Some(CHANNEL));
        let (tx, rx) = mpsc::channel();
        let mut hooks = ViewHooks::new();
        // SAFETY: stand-in builders, and nothing is drawn with these hooks but the row below.
        let added = unsafe {
            add(
                &mut hooks,
                Real(Vec::new()),
                stand_in::BUILDERS,
                field.image(),
                Arc::new(Sink(Mutex::new(tx))),
                Arc::new(|_: &str| {}),
            )
        };
        assert!(added);
        assert_eq!(hooks.views(), [View::MessageRow, View::EditField]);
        // No button was drawn with these hooks yet: its key is nobody's.
        crate::hooks::click::stand_in::press(EDIT_BOX_KEYS, 0x71, 0xA9);
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(50))
                .is_err()
        );
    }

    #[test]
    fn a_click_is_the_menu_entrys_on_that_message() {
        assert_eq!(
            click_of(MESSAGE, Some(CHANNEL)),
            Some(MenuClick::Message {
                channel_id: CHANNEL,
                message_id: MESSAGE,
            })
        );
        assert_eq!(click_of(MESSAGE, None), None, "no channel, no click");
    }
}
