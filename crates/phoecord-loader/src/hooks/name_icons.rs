//! The marks after a name in the member list (task 2.3.13), on the view-render wrap of 2.3.10:
//! after `MemberRowView`'s render, the icons [`crate::ui::name::style`] gives for the row's user
//! (ForceOwnerCrown's crown, ShowHiddenThings' timeout mark) are pinned over the row.
//!
//! The row gives the user ([`member_user`]) and its element (`member_element`,
//! `+0x40`), both from 2.4.9's member row, which pins PlatformIndicators' pills the same way
//! (seen live on 0.1.0.2208, `phoecord-recon` #9). It does not give the server: that is the one
//! the server list has open ([`crate::hooks::open_server::current`]); none, and no mark that
//! needs one, while it is not known.
//!
//! BetterActivities' activity icons (P.70) go first in the same row: a picture per activity
//! ([`phoecord_plugins::better_activities::Activities::icons`]), `iconSize` pixels square, or a
//! glyph for the default and the Twitch icon.
//!
//! Pinned at the row's bottom-right, clear of the pills at its top-right, so the row's layout does
//! not move. The marks are text glyphs. Not run on Phoenix (2.5.1).

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Composed, Placement};
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::member_row::member_user;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::kit::{Axis, Node, Size, Tone};
use crate::ui::name::{Icon, Models, On, style};
use phoecord_plugins::better_activities::{Activities, ActivityIcon, IconOptions};
use phoecord_plugins::names::{Names, Place};
use phoecord_plugins::show_hidden_things::Hidden;
use std::sync::Arc;

/// At the row's bottom-right: the pills are at its top-right.
const AT: Placement = Placement {
    top: 2.0,
    right: 8.0,
    from_bottom: true,
    from_left: false,
};

/// The icons as a row of glyphs.
pub fn icons(icons: &[Icon]) -> Node {
    row(&[], 0.0, icons)
}

/// The glyph of an activity icon with no picture: Twitch's, or the default one.
pub fn activity_glyph(icon: &ActivityIcon) -> &'static str {
    if icon.twitch { "📺" } else { "🎮" }
}

/// The activity icons (`size` pixels) and then the marks, as one row.
pub fn row(activities: &[ActivityIcon], size: f32, marks: &[Icon]) -> Node {
    let pictures = activities.iter().map(|a| match &a.url {
        Some(url) => Node::Image {
            url: url.clone(),
            width: size,
            height: size,
        },
        None => Node::text(activity_glyph(a), Tone::Text, Size::Caption),
    });
    let glyphs = marks
        .iter()
        .map(|i| Node::text(i.glyph(), Tone::Text, Size::Caption));
    Node::stack(Axis::Row, 3.0, pictures.chain(glyphs).collect())
}

/// BetterActivities' part of the row: its model, how it picks icons and their size.
pub struct ActivityRow {
    pub model: Arc<Activities>,
    pub options: IconOptions,
    pub size: f32,
}

/// `iconSize` kept within the userplugin's slider (10 to 20 pixels), 15 when unset.
pub fn icon_size(value: Option<f64>) -> f32 {
    match value {
        Some(v) if v.is_finite() => v.clamp(10.0, 20.0) as f32,
        _ => 15.0,
    }
}

/// The member-list surface for the name plugins.
pub struct NameIconsHook<M> {
    memory: M,
    builders: Builders,
    names: Arc<Names>,
    hidden: Arc<Hidden>,
    on: On,
    activities: Option<ActivityRow>,
    /// The server whose member list is shown ([`crate::hooks::open_server::current`]).
    guild: fn() -> Option<u64>,
}

impl<M: Memory + Send + Sync + 'static> NameIconsHook<M> {
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), and the
    /// hook's `after` may run only right after `MemberRowView`'s render, on the thread that drew
    /// it, with the [`RenderCall`] of that render.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        names: Arc<Names>,
        hidden: Arc<Hidden>,
        on: On,
        activities: Option<ActivityRow>,
    ) -> Self {
        NameIconsHook {
            memory,
            builders,
            names,
            hidden,
            on,
            activities,
            guild: crate::hooks::open_server::current,
        }
    }
}

impl<M> NameIconsHook<M> {
    /// The hook reading the shown server from `guild` instead.
    #[cfg(test)]
    fn with_guild(mut self, guild: fn() -> Option<u64>) -> Self {
        self.guild = guild;
        self
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for NameIconsHook<M> {
    fn after(&self, call: &RenderCall) {
        let Some(user) = member_user(&self.memory, call.state) else {
            return;
        };
        let guild = (self.guild)();
        let models = Models {
            names: &self.names,
            hidden: &self.hidden,
        };
        let marks = style(models, self.on, Place::MemberList, guild, user).icons;
        let (pictures, size) = match &self.activities {
            Some(a) => (a.model.icons(user, a.options), a.size),
            None => (Vec::new(), 0.0),
        };
        if marks.is_empty() && pictures.is_empty() {
            return;
        }
        let kit = KitDraw {
            builders: &self.builders,
            // Nothing here is clickable; keep it clear of the routed ranges.
            key_base: 0,
        };
        // SAFETY: what `new` requires of the builders and of when this runs.
        let Some(pinned) = (unsafe { kit.draw(&row(&pictures, size, &marks)) }) else {
            return;
        };
        let children = [pinned];
        let composed = Composed {
            pinned: Some((&children, AT)),
            ..Composed::default()
        };
        let Some(out) = call
            .out
            .checked_add(crate::hooks::view_layout::current().member_element)
        else {
            return;
        };
        // SAFETY: as above. A refusal leaves the row as the client drew it.
        let _ = unsafe { self.builders.compose(&self.memory, out, &composed) };
    }
}

/// Registers the surface on [`View::MemberRow`].
///
/// # Safety
/// As [`NameIconsHook::new`].
pub unsafe fn add<M: Memory + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    names: Arc<Names>,
    hidden: Arc<Hidden>,
    on: On,
    activities: Option<ActivityRow>,
) {
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { NameIconsHook::new(memory, builders, names, hidden, on, activities) };
    hooks.add(View::MemberRow, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use crate::hooks::member_row::{MEMBER_ELEMENT, MEMBER_USER_ID};
    use phoecord_core::Val;
    use std::collections::HashMap;

    const STATE: usize = 0x4000;
    const G: u64 = 100_000_000_000_000_001;
    const OWNER: u64 = 1_315_719_335_662_190_733;
    const OTHER: u64 = 1_315_719_335_662_190_734;
    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];
    const WORDS: usize = MEMBER_ELEMENT / 8;

    #[derive(Default)]
    struct Words(HashMap<usize, u64>);
    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.chunks_mut(8).enumerate().all(|(i, chunk)| {
                self.0.get(&(addr + i * 8)).is_some_and(|w| {
                    chunk.copy_from_slice(&w.to_le_bytes()[..chunk.len()]);
                    true
                })
            })
        }
    }

    /// The names model, and the server the member list shows: G when `open`, else none.
    fn names(open: bool) -> (Arc<Names>, fn() -> Option<u64>) {
        let names = Names::default();
        let json = format!(r#"{{"id":"{G}","owner_id":"{OWNER}","roles":[]}}"#);
        names.observe(
            "GUILD_CREATE",
            &Val::from_json(serde_json::from_str(&json).unwrap()),
        );
        fn shown() -> Option<u64> {
            Some(G)
        }
        fn none() -> Option<u64> {
            None
        }
        (Arc::new(names), if open { shown } else { none })
    }

    const CROWN: On = On {
        show_me_your_name: false,
        force_owner_crown: true,
        show_hidden_things: false,
    };

    const TIMEOUTS: On = On {
        show_me_your_name: false,
        force_owner_crown: false,
        show_hidden_things: true,
    };

    /// OTHER is timed out in G until 2999.
    fn hidden() -> Arc<Hidden> {
        use phoecord_core::{Event, Plugin};
        use phoecord_plugins::show_hidden_things::ShowHiddenThings;
        let model = Arc::new(Hidden::default());
        let json = format!(
            r#"{{"d":{{"guild_id":"{G}","user":{{"id":"{OTHER}"}},
               "communication_disabled_until":"2999-01-01T00:00:00+00:00"}}}}"#
        );
        let mut payload = Val::from_json(serde_json::from_str(&json).unwrap());
        ShowHiddenThings::with_model(model.clone()).on_event(
            &mut phoecord_plugin_runtime::NullHost::default(),
            Event::Dispatch {
                name: "GUILD_MEMBER_UPDATE",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        model
    }

    fn run(names: (Arc<Names>, fn() -> Option<u64>), on: On, user: u64) -> ([u64; 4], Vec<String>) {
        run_with(names, on, user, None)
    }

    fn run_with(
        (names, guild): (Arc<Names>, fn() -> Option<u64>),
        on: On,
        user: u64,
        activities: Option<ActivityRow>,
    ) -> ([u64; 4], Vec<String>) {
        let mut out = [0u64; WORDS + 4];
        out[WORDS..].copy_from_slice(&ORIGINAL);
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE + MEMBER_USER_ID, user);
        for (i, w) in out.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe {
            NameIconsHook::new(words, stand_in::BUILDERS, names, hidden(), on, activities)
        }
        .with_guild(guild);
        hook.after(&RenderCall {
            view: View::MemberRow,
            out: at,
            state: STATE,
            window: 0,
            cx: 0,
        });
        assert_eq!(
            out[..WORDS],
            [0u64; WORDS],
            "the words before the element stay"
        );
        let glyphs = stand_in::take()
            .into_iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        (out[WORDS..].try_into().unwrap(), glyphs)
    }

    #[test]
    fn it_registers_on_the_member_row_only() {
        let mut hooks = ViewHooks::new();
        // SAFETY: stand-in builders, nothing runs the hook.
        unsafe {
            add(
                &mut hooks,
                Words::default(),
                stand_in::BUILDERS,
                names(true).0,
                hidden(),
                CROWN,
                None,
            )
        };
        assert_eq!(hooks.views(), [View::MemberRow]);
    }

    #[test]
    fn the_owner_of_the_listed_server_gets_the_crown() {
        let (out, glyphs) = run(names(true), CROWN, OWNER);
        assert_ne!(out, ORIGINAL, "the row was composed");
        assert_eq!(glyphs, ["👑"]);
    }

    #[test]
    fn a_timed_out_member_of_the_listed_server_gets_the_timeout_mark() {
        let (out, glyphs) = run(names(true), TIMEOUTS, OTHER);
        assert_ne!(out, ORIGINAL, "the row was composed");
        assert_eq!(glyphs, ["⏱"]);
        let (out, glyphs) = run(names(true), TIMEOUTS, OWNER);
        assert_eq!(out, ORIGINAL, "not timed out");
        assert!(glyphs.is_empty());
        let (out, _) = run(names(false), TIMEOUTS, OTHER);
        assert_eq!(out, ORIGINAL, "no open server: no mark");
    }

    #[test]
    fn others_an_unknown_list_and_the_plugin_off_leave_the_row() {
        for (names, on, user) in [
            (names(true), CROWN, OTHER),
            (names(false), CROWN, OWNER),
            (names(true), On::default(), OWNER),
        ] {
            let (out, glyphs) = run(names, on, user);
            assert_eq!(out, ORIGINAL);
            assert!(glyphs.is_empty());
        }
    }

    /// `user` plays a detected game: no assets, and no application icon known.
    fn activities(user: u64) -> ActivityRow {
        use phoecord_core::{Event, Plugin};
        use phoecord_plugins::better_activities::BetterActivities;
        let model = Arc::new(Activities::default());
        let json = format!(
            r#"{{"d":{{"user":{{"id":"{user}"}},"status":"online","activities":[
               {{"type":0,"name":"Game","application_id":"9"}}]}}}}"#
        );
        let mut payload = Val::from_json(serde_json::from_str(&json).unwrap());
        BetterActivities::with_model(model.clone()).on_event(
            &mut phoecord_plugin_runtime::NullHost::default(),
            Event::Dispatch {
                name: "PRESENCE_UPDATE",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        ActivityRow {
            model,
            options: IconOptions::default(),
            size: 15.0,
        }
    }

    #[test]
    fn activity_icons_come_before_the_marks() {
        let node = row(
            &[
                ActivityIcon {
                    url: Some("https://i.scdn.co/image/abc".into()),
                    label: "Spotify".into(),
                    twitch: false,
                },
                ActivityIcon {
                    url: None,
                    label: "Live".into(),
                    twitch: true,
                },
            ],
            15.0,
            &[Icon::Crown],
        );
        let Node::Box(b) = node else { panic!("a row") };
        assert_eq!(
            b.children[0],
            Node::Image {
                url: "https://i.scdn.co/image/abc".into(),
                width: 15.0,
                height: 15.0
            }
        );
        assert_eq!(b.children[1], Node::text("📺", Tone::Text, Size::Caption));
        assert_eq!(b.children[2], Node::text("👑", Tone::Text, Size::Caption));
    }

    #[test]
    fn a_member_with_activities_gets_their_icons_without_any_mark() {
        // A detected game whose application icon is unknown gets the default glyph.
        let (out, glyphs) = run_with(names(true), On::default(), OTHER, Some(activities(OTHER)));
        assert_ne!(out, ORIGINAL, "the row was composed");
        assert!(glyphs.contains(&"🎮".to_string()), "{glyphs:?}");
        let (out, _) = run_with(names(true), On::default(), OWNER, Some(activities(OTHER)));
        assert_eq!(out, ORIGINAL, "nothing for someone with no activity");
    }

    #[test]
    fn the_icon_size_stays_within_the_slider() {
        assert_eq!(icon_size(None), 15.0);
        assert_eq!(icon_size(Some(30.0)), 20.0);
        assert_eq!(icon_size(Some(2.0)), 10.0);
        assert_eq!(icon_size(Some(12.5)), 12.5);
        assert_eq!(icon_size(Some(f64::NAN)), 15.0);
    }
}
