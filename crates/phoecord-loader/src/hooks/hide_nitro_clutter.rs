//! HideNitroClutter: the quest card above the account panel and the Nitro Home, Shop, Quests and
//! "In case you missed it" rows above the DM list leave the client.
//!
//! **The rows** are static `HomeNavSlot`s ([`phoecord_sigs::locate::home_nav`]) the client
//! registers when it starts and copies into its list; a slot's optional `visible(workspace, cx)`
//! function decides whether the row is in the list, room and all. Before the client's `main`
//! (`crate::linux::early`, from the cached structural result of this build), each row the user
//! hides gets [`hidden`] in that field, a function answering false: the client leaves the row out
//! as it does its own hidden rows. Nothing is written once `main` runs: the client has copied the
//! slots by then. Linux only: Windows has no pre-`main` place for it yet.
//!
//! **The quest card** is two views (`QuestBar`, `QuestBarBountyView`, found by type name); on the
//! view-render wrap, [`QuestCard`] puts an empty `div` in place of what they return, the element
//! the client's own render returns when there is no quest.
//!
//! Off until `[plugins.hide_nitro_clutter] enabled = true`; read when the client starts, so a
//! change needs a client restart. Every write is "exactly one match or off": a row whose slot was
//! not found, or whose `visible` field holds another value than the locator read on this build
//! (another mod, a stale cache), is left alone and logged.

use crate::found::View;
use crate::hooks::element::Builders;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use phoecord_plugins::hide_nitro_clutter::{PLUGIN_ID, SETTINGS};
use phoecord_sigs::{Found, locate::home_nav::NavSlot, targets::Tweaks};
use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = PLUGIN_ID;

/// One thing the plugin hides; the order of [`SETTINGS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    QuestCard,
    Nitro,
    Shop,
    Quests,
    Icymi,
}

impl Item {
    pub const ALL: [Item; 5] = [
        Item::QuestCard,
        Item::Nitro,
        Item::Shop,
        Item::Quests,
        Item::Icymi,
    ];

    /// Its setting and that setting's default.
    pub fn setting(self) -> (&'static str, bool) {
        SETTINGS[self as usize]
    }

    /// The row's slot as the locators found it; `None` for the quest card, which is no row.
    pub fn slot(self, tweaks: &Tweaks) -> Option<&Found<NavSlot>> {
        match self {
            Item::QuestCard => None,
            Item::Nitro => Some(&tweaks.nav_nitro),
            Item::Shop => Some(&tweaks.nav_shop),
            Item::Quests => Some(&tweaks.nav_quests),
            Item::Icymi => Some(&tweaks.nav_icymi),
        }
    }
}

/// What the user hides: nothing while the plugin is off; a setting missing from the table takes
/// its default.
pub fn wanted(cfg: &Config) -> Vec<Item> {
    if !cfg.is_enabled(ID) {
        return Vec::new();
    }
    Item::ALL
        .into_iter()
        .filter(|item| {
            let (key, default) = item.setting();
            cfg.plugins
                .get(ID)
                .and_then(|t| t.get(key))
                .and_then(|v| v.as_bool())
                .unwrap_or(default)
        })
        .collect()
}

/// A hidden row's `visible` function: the row is never in the list. The client calls it with
/// Rust's ABI, `fn(&Workspace, &App) -> bool`, which for two pointers and a `bool` is the C one.
pub extern "C" fn hidden(_workspace: usize, _cx: usize) -> bool {
    false
}

/// What to write for one row: the address of its `visible` field, the value the field must hold
/// now (the client's function or null, relocated by `bias`) and [`hidden`]'s address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowWrite {
    pub at: usize,
    pub shipped: usize,
    pub hidden: usize,
}

/// The write for a row's slot found at link addresses, in an image loaded `bias` higher.
pub fn row_write(slot: &NavSlot, bias: usize) -> RowWrite {
    RowWrite {
        at: bias + slot.slot + phoecord_sigs::locate::home_nav::SLOT_VISIBLE,
        shipped: if slot.visible == 0 {
            0
        } else {
            bias + slot.visible
        },
        hidden: hidden as *const () as usize,
    }
}

/// Puts [`hidden`] in the `visible` field of every row `wanted` names, in the running client;
/// one log line per row. Only from the constructor, while the process is single-threaded.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub fn install_rows(
    running: &crate::linux::running::Running,
    tweaks: &Tweaks,
    wanted: &[Item],
) -> Vec<String> {
    let image = running.image_range();
    let mut lines = Vec::new();
    for item in wanted.iter().copied() {
        let Some(slot) = item.slot(tweaks) else {
            continue;
        };
        let (key, _) = item.setting();
        let line = match slot {
            Err(e) => format!("{ID} {key}: off (not located: {e})"),
            Ok(slot) => {
                let w = row_write(slot, running.bias);
                let inside = image
                    .as_ref()
                    .is_some_and(|r| r.contains(&w.at) && r.contains(&(w.at + 7)));
                match crate::linux::memory::ProcessMemory.word(w.at) {
                    _ if !inside || !w.at.is_multiple_of(8) => {
                        format!("{ID} {key}: off (its slot is outside the image)")
                    }
                    Some(live) if live == w.shipped => {
                        // SAFETY: `w.at` is the aligned `visible` field of the row's static slot,
                        // the unique match of its locator in this image and inside it, still
                        // holding what the locator read; the process is single-threaded (the
                        // constructor runs before `main`), so nobody reads the word while it is
                        // written. `hidden` has the signature the client calls that field with.
                        match unsafe {
                            crate::linux::memory::write_protected(w.at, &w.hidden.to_le_bytes())
                        } {
                            Ok(()) => format!("{ID} {key}: hidden before the client started"),
                            Err(e) => format!("{ID} {key}: off ({e})"),
                        }
                    }
                    Some(live) => format!(
                        "{ID} {key}: off (its slot holds {live:#x}, not the {:#x} located on this \
                         build)",
                        w.shipped
                    ),
                    None => format!("{ID} {key}: off (its slot cannot be read)"),
                }
            }
        };
        lines.push(line);
    }
    lines
}

/// [`install_rows`] on macOS (P.89 follow-up): the same write, from the constructor, into the
/// client's mapped image at `header` (rows read from the cached structural result by the bundle's
/// version). `image` is the image's span, `header..header + len`.
#[cfg(target_os = "macos")]
pub fn install_rows_macos(
    header: usize,
    image: std::ops::Range<usize>,
    tweaks: &Tweaks,
    wanted: &[Item],
) -> Vec<String> {
    use crate::macos::{detour::write_data, memory::ProcessMemory};
    let mut lines = Vec::new();
    for item in wanted.iter().copied() {
        let Some(slot) = item.slot(tweaks) else {
            continue;
        };
        let (key, _) = item.setting();
        let line = match slot {
            Err(e) => format!("{ID} {key}: off (not located: {e})"),
            Ok(slot) => {
                let w = row_write(slot, header);
                let inside = image.contains(&w.at) && image.contains(&(w.at + 7));
                match ProcessMemory.word(w.at) {
                    _ if !inside || !w.at.is_multiple_of(8) => {
                        format!("{ID} {key}: off (its slot is outside the image)")
                    }
                    Some(live) if live == w.shipped => {
                        // SAFETY: `w.at` is the aligned `visible` field of the row's static slot,
                        // the unique match of its locator in this image and inside it, still
                        // holding what the locator read; the constructor runs before the client's
                        // `main`, single-threaded, so nobody reads the word while it is written.
                        // `hidden` has the signature the client calls that field with.
                        match unsafe { write_data(w.at, &w.hidden.to_le_bytes()) } {
                            Ok(()) => format!("{ID} {key}: hidden before the client started"),
                            Err(e) => format!("{ID} {key}: off ({e:?})"),
                        }
                    }
                    Some(live) => format!(
                        "{ID} {key}: off (its slot holds {live:#x}, not the {:#x} located on this \
                         build)",
                        w.shipped
                    ),
                    None => format!("{ID} {key}: off (its slot cannot be read)"),
                }
            }
        };
        lines.push(line);
    }
    lines
}

/// The quest card's views: after the client's render, an empty `div` in place of the card.
pub struct QuestCard {
    builders: Builders,
}

impl ViewHook for QuestCard {
    fn after(&self, call: &RenderCall) {
        // SAFETY: the builders are the client's own (the contract of `add`), and `out` is the
        // element the client's render has just written, owned by this call until it returns. An
        // `Err` leaves the card as the client drew it.
        let _ = unsafe { self.builders.blank(&crate::hooks::ProcessMemory, call.out) };
    }
}

/// Hooks both quest card views.
///
/// # Safety
/// `builders` must be the client's own element functions in this process.
pub unsafe fn add(hooks: &mut ViewHooks, builders: Builders) {
    for view in [View::QuestBar, View::QuestBarBounty] {
        hooks.add(view, QuestCard { builders });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn config(text: &str) -> Config {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "phoecord-clutter-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        let cfg = Config::load(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        cfg
    }

    #[test]
    fn nothing_is_hidden_while_the_plugin_is_off() {
        assert!(wanted(&config("")).is_empty());
        assert!(wanted(&config("[plugins.hide_nitro_clutter]\nenabled = false")).is_empty());
    }

    #[test]
    fn the_defaults_hide_all_but_icymi_and_each_setting_turns_one_off_or_on() {
        assert_eq!(
            wanted(&config("[plugins.hide_nitro_clutter]\nenabled = true")),
            [Item::QuestCard, Item::Nitro, Item::Shop, Item::Quests]
        );
        assert_eq!(
            wanted(&config(
                "[plugins.hide_nitro_clutter]\nenabled = true\nquestCard = false\nshop = false\n\
                 icymi = true"
            )),
            [Item::Nitro, Item::Quests, Item::Icymi]
        );
    }

    #[test]
    fn a_row_write_is_relocated_and_keeps_a_null_field_null() {
        let bias = 0x7f00_0000_0000;
        let with = row_write(
            &NavSlot {
                slot: 0x1000,
                visible: 0x500,
            },
            bias,
        );
        assert_eq!(with.at, bias + 0x1010);
        assert_eq!(with.shipped, bias + 0x500);
        let without = row_write(
            &NavSlot {
                slot: 0x2000,
                visible: 0,
            },
            bias,
        );
        assert_eq!((without.at, without.shipped), (bias + 0x2010, 0));
        assert!(!hidden(1, 2));
    }

    #[test]
    fn the_quest_card_is_no_row() {
        let tweaks = Tweaks::missed("x");
        assert!(Item::QuestCard.slot(&tweaks).is_none());
        assert!(Item::ALL[1..].iter().all(|i| i.slot(&tweaks).is_some()));
    }
}
