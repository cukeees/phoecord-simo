//! BetterRoleDot's dots under the client's own role pills (P.58), on the view-render wrap of
//! 2.3.10, beside PermissionsViewer's button ([`crate::hooks::role_button`]).
//!
//! Vencord makes the dot of a role pill copy the role's colour when clicked. Phoenix draws that
//! dot inside the pill's builder, which has no hook for a click, so a row of the viewed member's
//! role colours is added under the roles section instead: one round dot per coloured role,
//! highest role first, each a button that copies its colour (`#rrggbb`, or an embeddable
//! colour-image link with `copyRoleColorInEmbed`). It hooks the same builder as the permissions
//! button ([`View::ProfileRoles`], signature `profile_roles_render`), so the two stack.
//!
//! * **Whose roles:** as the button's ([`crate::hooks::role_button`]): the server and user the
//!   roles builder reads from the `ProfileView`. The colours come from the names model
//!   ([`phoecord_plugins::names::Names::role_colors`], fed by the plugin from the gateway); a
//!   member with no coloured role, or one whose roles are not known, gets nothing.
//! * **Drawing:** after the builder, the section and the row go into a column `div`, written over
//!   the three words the builder wrote; the flag byte stays as the builder left it.
//! * **A click** copies the text to the clipboard; there is no toast.
//!
//! Not run on Phoenix (2.5.1): the look of the row under the roles wants a live look.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Block, Builders, Child, Click, ElementError, intern};
use crate::hooks::guard::LogFn;
use crate::hooks::role_button::{Member, Reads, log_first_read, now_ms, profile_guild};
use crate::hooks::style::{Align, Direction, Edges, Hsla, Length, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::actions::Actions;
use phoecord_plugins::better_role_dot::{self as plugin, Options};
use phoecord_plugins::names::Names;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The click keys of the dots.
pub const DOT_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (13 << 20);
/// The words of the section's element the builder writes.
const ELEMENT_WORDS: usize = 3;
/// A dot's side, and the gap between dots, in pixels.
const SIDE: f32 = 14.0;
const GAP: f32 = 6.0;
/// The most dots drawn for one member.
const MOST: usize = 24;

/// The settings, from the `[plugins.better_role_dot]` table of `config.toml`.
pub fn options(table: Option<&toml::Table>) -> Options {
    let flag = |key: &str| table.and_then(|t| t.get(key)).and_then(|v| v.as_bool());
    Options::from_flags(flag(plugin::KEY_BOTH_STYLES), flag(plugin::KEY_EMBED))
}

/// What a click on a dot does: the colour it copies, as text, for [`DotClicks::press`]'s copier.
type Copier = Box<dyn Fn(&str) -> bool + Send + Sync>;

/// The click keys and the colours they copy, shared by the draws and the clicks.
pub struct DotClicks {
    actions: Mutex<Actions<u32>>,
    options: Options,
    copy: Copier,
}

impl DotClicks {
    pub fn new(options: Options, copy: Copier) -> Arc<DotClicks> {
        Arc::new(DotClicks {
            actions: Mutex::default(),
            options,
            copy,
        })
    }

    fn key(&self, color: u32) -> usize {
        self.actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .key(&color)
    }

    /// The click of `key` (less [`DOT_KEYS`]). `false` when the key means nothing now or the copy
    /// failed.
    pub fn press(&self, key: usize) -> bool {
        let color = self
            .actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .copied();
        match color {
            Some(color) => (self.copy)(&plugin::copied(color, self.options)),
            None => false,
        }
    }

    /// Routes the dots' clicks here.
    pub fn route(self: &Arc<DotClicks>) -> bool {
        let clicks = self.clone();
        crate::hooks::click::route(DOT_KEYS, move |key, _app| {
            clicks.press(key);
        })
    }
}

/// The colours to draw for `member`, highest role first, at most [`MOST`].
pub fn colors(names: &Names, member: Member) -> Vec<u32> {
    names
        .role_colors(member.guild, member.user)
        .into_iter()
        .map(|(_, color)| color)
        .take(MOST)
        .collect()
}

/// The dots surface.
pub struct RoleDots<M> {
    memory: M,
    builders: Builders,
    clicks: Arc<DotClicks>,
    names: Arc<Names>,
    log: LogFn,
    off: AtomicBool,
    logged: [AtomicBool; 2],
    /// A member with no colour to draw was reported (once).
    none_said: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static> RoleDots<M> {
    /// # Safety
    /// `builders` must be the client's own functions (with the text, style, layout and click
    /// functions), and the hook may run only around the roles section's builder, on the thread
    /// that draws it, with the [`RenderCall`] of that call.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        clicks: Arc<DotClicks>,
        names: Arc<Names>,
        log: LogFn,
    ) -> RoleDots<M> {
        RoleDots {
            memory,
            builders,
            clicks,
            names,
            log,
            off: AtomicBool::new(false),
            logged: Default::default(),
            none_said: AtomicBool::new(false),
        }
    }

    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("role dots: off ({why})"));
        }
    }

    /// # Safety
    /// As [`RoleDots::new`], right after the builder wrote `out`.
    unsafe fn draw(&self, out: usize, colors: &[u32]) -> Result<(), ElementError> {
        let mut words = [0usize; 4];
        for (i, word) in words.iter_mut().take(ELEMENT_WORDS).enumerate() {
            *word = self
                .memory
                .word(out + 8 * i)
                .ok_or(ElementError::Unreadable)?;
        }
        if words[..ELEMENT_WORDS].contains(&0) {
            return Err(ElementError::NotAnElement);
        }
        let mut dots = Vec::with_capacity(colors.len());
        for &color in colors {
            let key = self.clicks.key(color);
            let Some(id) = intern(&format!("phoecord-role-dot-{key}")) else {
                return Ok(());
            };
            let dot = Block {
                style: Style {
                    width: Some(Length::Px(SIDE)),
                    height: Some(Length::Px(SIDE)),
                    radius: Some(SIDE / 2.0),
                    background: Some(Hsla::rgb(color, 1.0)),
                    ..Style::default()
                },
                click: Some(Click {
                    id,
                    key: DOT_KEYS + key,
                }),
                children: &[],
                ..Block::default()
            };
            // SAFETY: forwarded from the caller's contract.
            let dot = unsafe { self.builders.block(&dot)? };
            if !dot.clickable {
                return Ok(());
            }
            dots.push(dot.element);
        }
        let strip = Block {
            style: Style {
                flex: Some(Direction::Row),
                wrap: true,
                align: Some(Align::Center),
                gap: Some(GAP),
                padding: Some(Edges {
                    top: 4.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
                ..Style::default()
            },
            children: &dots,
            ..Block::default()
        };
        // SAFETY: forwarded from the caller's contract; every dot is moved into the strip once.
        let strip = unsafe { self.builders.block(&strip)? };
        let column = Block {
            style: Style {
                flex: Some(Direction::Column),
                ..Style::default()
            },
            children: &[Child::Ready(words), strip.element],
            ..Block::default()
        };
        // SAFETY: forwarded from the caller's contract; the section is moved into the column once.
        let column = unsafe { self.builders.block(&column)? };
        let Child::Ready(words) = column.element else {
            return Err(ElementError::NotAnElement);
        };
        // SAFETY: `out` holds the section's three words the builder wrote and its caller owns;
        // the section now lives in the column, so they are written over without being dropped.
        unsafe { (out as *mut [usize; ELEMENT_WORDS]).write([words[0], words[1], words[2]]) };
        Ok(())
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for RoleDots<M> {
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) {
            return;
        }
        let reads = Reads::current();
        let found = reads.member(&self.memory, call.state, now_ms(), profile_guild);
        log_first_read(
            &self.logged,
            &self.log,
            "role dots",
            &self.memory,
            call,
            reads,
            found,
        );
        let Some(member) = found else {
            return;
        };
        let colors = colors(&self.names, member);
        if colors.is_empty() {
            if !self.none_said.swap(true, Ordering::AcqRel) {
                (self.log)(
                    "role dots: a member with no coloured role, or whose roles are not known, gets none",
                );
            }
            return;
        }
        // SAFETY: what `new` requires, right after the builder wrote `out`.
        if let Err(e) = unsafe { self.draw(call.out, &colors) } {
            self.turn_off(match e {
                ElementError::Unreadable => "the section cannot be read",
                ElementError::NotAnElement => "the section is not an element",
                ElementError::NoText => "no text element",
            });
        }
    }
}

/// Registers the surface on [`View::ProfileRoles`].
///
/// # Safety
/// As [`RoleDots::new`].
pub unsafe fn add<M: Memory + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    clicks: Arc<DotClicks>,
    names: Arc<Names>,
    log: LogFn,
) {
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { RoleDots::new(memory, builders, clicks, names, log) };
    hooks.add(View::ProfileRoles, hook);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn j(s: &str) -> phoecord_core::Val {
        phoecord_core::Val::from_json(serde_json::from_str(s).unwrap())
    }

    const G: u64 = 100_000_000_000_000_001;
    const BOB: u64 = 200_000_000_000_000_002;

    fn names() -> Names {
        let names = Names::default();
        names.observe(
            "READY",
            &j(&format!(
                r#"{{"user":{{"id":"7","username":"me"}},"guilds":[{{"id":"{G}",
                   "roles":[{{"id":"301","color":16711680,"position":2}},
                            {{"id":"302","color":255,"position":5}},
                            {{"id":"303","color":0,"position":9}}],
                   "members":[{{"user":{{"id":"{BOB}","username":"bob"}},
                                "roles":["301","302","303"]}}]}}]}}"#
            )),
        );
        names
    }

    #[test]
    fn a_member_gets_a_dot_per_coloured_role_highest_first() {
        let member = Member {
            user: BOB,
            guild: G,
        };
        assert_eq!(colors(&names(), member), vec![0x0000ff, 0xff0000]);
        let nobody = Member { user: 1, guild: G };
        assert!(colors(&names(), nobody).is_empty());
    }

    #[test]
    fn the_settings_come_from_the_plugins_table() {
        let table: toml::Table = "copyRoleColorInEmbed = true".parse().unwrap();
        assert_eq!(
            options(Some(&table)),
            Options {
                both_styles: false,
                copy_in_embed: true
            }
        );
        assert_eq!(options(None), Options::default());
    }

    #[test]
    fn a_click_copies_its_colour_and_a_stale_key_copies_nothing() {
        let copied = Arc::new(Mutex::new(Vec::new()));
        let seen = copied.clone();
        let clicks = DotClicks::new(
            Options::default(),
            Box::new(move |text| {
                seen.lock().unwrap().push(text.to_owned());
                true
            }),
        );
        let key = clicks.key(0x1abc9c);
        assert!(clicks.press(key));
        assert!(!clicks.press(key + 5));
        assert_eq!(*copied.lock().unwrap(), vec!["#1abc9c".to_owned()]);
    }

    #[test]
    fn the_embed_setting_copies_a_colour_image_link() {
        let copied = Arc::new(Mutex::new(Vec::new()));
        let seen = copied.clone();
        let clicks = DotClicks::new(
            Options::from_flags(None, Some(true)),
            Box::new(move |text| {
                seen.lock().unwrap().push(text.to_owned());
                true
            }),
        );
        let key = clicks.key(0xff0000);
        clicks.press(key);
        assert_eq!(
            *copied.lock().unwrap(),
            vec!["https://singlecolorimage.com/get/ff0000/80x80".to_owned()]
        );
    }

    #[test]
    fn the_key_base_is_its_own() {
        for other in [
            crate::hooks::role_button::ROLE_KEYS,
            crate::hooks::avatar::AVATAR_KEYS,
            crate::hooks::profile::PROFILE_KEYS,
            crate::hooks::message_click::ROW_CLICK_KEYS,
            crate::hooks::spotify_player::SPOTIFY_KEYS,
        ] {
            assert_ne!(DOT_KEYS, other);
        }
    }
}
