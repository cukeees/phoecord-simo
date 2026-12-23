//! Which parts of a plugin cannot run on the Discord build at hand (#1154).
//!
//! A plugin that draws into the client needs views of it to be wrapped, and on a build where a
//! locator misses that wrap stays off while the plugin's switch says "on". The loader writes the
//! wraps it could not put ([`Status`], `parts-off.json` of the data folder) and this module maps
//! them to plugins: [`REQUIRES`] is the one table, next to nothing else to keep in step. The
//! plugin list of the command line and the Plugins page both read it.
//!
//! A part can be drawn in more than one way: the member list's marks go through the member row
//! view's wrap on 0.1.0.x ([`MEMBER_ROW`]) and through the member name builder's node hooks on
//! Discord 2.0.x ([`MEMBER_NODES`]), whose rows are UI nodes. The part is off only when every way
//! the loader tried is off. Besides view signatures, `off` holds the names of the non-view hooks
//! the loader could not put ([`MEMBER_NODES`], [`MEMBER_HEADER`]).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The file in the data folder.
pub const FILE: &str = "parts-off.json";

/// The member row view's wrap (`View::MemberRow`), 0.1.0.x only.
pub const MEMBER_ROW: &str = "member_row_render";
/// The member list's node hooks on Discord 2.0.x (`hooks::member_nodes`): the member name
/// builder of `discord_desktop_channel_members_view::dom_list`'s rows (`member-{}-{}`) and the
/// calls adding the name to the row (`phoecord_sigs::table::views::member_nodes`).
pub const MEMBER_NODES: &str = "member_nodes";
/// The member list's role group header builder (`hooks::member_header`, structural target
/// `member_header`), RoleColorEverywhere's `memberList` on every build.
pub const MEMBER_HEADER: &str = "member_header";
/// The video player's wrap: on its view's render up to 2.0.100825, on the component's own render
/// from 2.0.101652 on (`phoecord_sigs::locate::video_player`), under this one name: the loader
/// writes it off only when neither was found.
pub const VIDEO_PLAYER: &str = "video_player_render";
/// ImageZoom's media viewer wrap, off on a build not checked yet (#1205). Recorded at runtime
/// with [`mark_off`], like the two below.
pub const IMAGE_VIEWER: &str = "image_viewer";
/// HideNitroClutter's Home / Shop / Quests rows, hidden before the client's main (Linux only
/// for now, #1205).
pub const NITRO_ROWS: &str = "nitro_rows";
/// The profile wrap's viewed user, whose offset a build may not have decoded: the profile
/// surface stays off there (#1205).
pub const PROFILE_USER: &str = "profile_user";

/// One part a plugin needs from the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub plugin: &'static str,
    /// The hooks that each draw the part (view wrap signatures, `View::signature`, or the hook
    /// names above): the part is off only when all of them are off.
    pub views: &'static [&'static str],
    /// The name of the part for the user: the suffix of `phoenix-parts-*` in the bundles.
    pub label: &'static str,
    /// The plugin does nothing without it (otherwise only a part of the plugin goes missing).
    pub whole: bool,
}

/// Plugin → the client parts it needs. **A plugin that draws into the member list, the video
/// player, ... belongs here.**
pub const REQUIRES: &[Part] = &[
    Part {
        plugin: "platform_indicators",
        views: &[MEMBER_ROW, MEMBER_NODES],
        label: "member-list",
        whole: true,
    },
    Part {
        plugin: "user_voice_show",
        views: &[MEMBER_ROW, MEMBER_NODES],
        label: "member-list",
        whole: false,
    },
    // `memberList` colours the role groups' headers, which only the header builder's hook does
    // (no build draws them through the member row).
    Part {
        plugin: "role_color_everywhere",
        views: &[MEMBER_HEADER],
        label: "member-list",
        whole: false,
    },
    Part {
        plugin: "picture_in_picture",
        views: &[VIDEO_PLAYER],
        label: "video-player",
        whole: false,
    },
    Part {
        plugin: "image_zoom",
        views: &[IMAGE_VIEWER],
        label: "image-viewer",
        whole: false,
    },
    Part {
        plugin: "hide_nitro_clutter",
        views: &[NITRO_ROWS],
        label: "nitro-rows",
        whole: false,
    },
    // The plugins the profile surface draws for (`phoecord_loader::ui::profile::PLUGINS`).
    Part {
        plugin: "show_connections",
        views: &[PROFILE_USER],
        label: "profile",
        whole: false,
    },
    Part {
        plugin: "user_voice_show",
        views: &[PROFILE_USER],
        label: "profile",
        whole: false,
    },
    Part {
        plugin: "platform_indicators",
        views: &[PROFILE_USER],
        label: "profile",
        whole: false,
    },
    Part {
        plugin: "mutual_group_dms",
        views: &[PROFILE_USER],
        label: "profile",
        whole: false,
    },
    Part {
        plugin: "review_db",
        views: &[PROFILE_USER],
        label: "profile",
        whole: false,
    },
    Part {
        plugin: "view_icons",
        views: &[PROFILE_USER],
        label: "profile",
        whole: false,
    },
    Part {
        plugin: "global_badges",
        views: &[PROFILE_USER],
        label: "profile",
        whole: false,
    },
    Part {
        plugin: "better_activities",
        views: &[PROFILE_USER],
        label: "profile",
        whole: false,
    },
];

/// The wraps the loader could not put on this build.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// The client's version the wraps were tried on.
    pub build: String,
    /// Signatures of the views that are off.
    pub off: Vec<String>,
}

/// What is off for one plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The plugin is on but does nothing on this build.
    Inactive { build: String, labels: Vec<String> },
    /// Some part of the plugin is off.
    Partly { labels: Vec<String> },
}

impl State {
    /// The labels (`phoenix-parts-*` suffixes) of the missing parts.
    pub fn labels(&self) -> &[String] {
        match self {
            State::Inactive { labels, .. } | State::Partly { labels } => labels,
        }
    }
}

/// What is off for `plugin` under `status`, `None` when all it needs is there.
pub fn state(plugin: &str, status: &Status) -> Option<State> {
    let off: Vec<&Part> = REQUIRES
        .iter()
        .filter(|p| {
            p.plugin == plugin
                && p.views
                    .iter()
                    .all(|view| status.off.iter().any(|v| v == view))
        })
        .collect();
    if off.is_empty() {
        return None;
    }
    let mut labels: Vec<String> = Vec::new();
    for p in &off {
        if !labels.iter().any(|l| l == p.label) {
            labels.push(p.label.to_string());
        }
    }
    Some(if off.iter().any(|p| p.whole) {
        State::Inactive {
            build: status.build.clone(),
            labels,
        }
    } else {
        State::Partly { labels }
    })
}

impl Status {
    /// `build` with the hooks in `off`, each named once and in the order first seen.
    pub fn new(build: String, off: Vec<String>) -> Status {
        Status {
            build,
            off: dedupe(off),
        }
    }
}

/// `off` without repeats (a hook can be listed by more than one check), first occurrence kept.
pub fn dedupe(off: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(off.len());
    for name in off {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

static RUNTIME_OFF: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A part a plugin leaves off at runtime (build not checked yet, an OS-only part, a state it
/// cannot read): the loader's surfaces call this where they log it, and the status written at
/// the end of the wraps ([`runtime_off`]) carries it, so the plugin list marks it too (#1205).
pub fn mark_off(part: &str) {
    if let Ok(mut off) = RUNTIME_OFF.lock()
        && !off.iter().any(|p| p == part)
    {
        off.push(part.to_string());
    }
}

/// What [`mark_off`] has recorded so far.
pub fn runtime_off() -> Vec<String> {
    RUNTIME_OFF.lock().map(|o| o.clone()).unwrap_or_default()
}

pub fn path(data: &Path) -> PathBuf {
    data.join(FILE)
}

/// Writes `status` for the command line; a failure only means no hint is shown.
pub fn write(data: &Path, status: &Status) {
    let status = Status::new(status.build.clone(), status.off.clone());
    if let Ok(text) = serde_json::to_string(&status) {
        let _ = std::fs::create_dir_all(data);
        let _ = std::fs::write(path(data), text);
    }
}

/// What the loader last wrote, `None` before the first start or when the file is unreadable.
pub fn read(data: &Path) -> Option<Status> {
    serde_json::from_slice(&std::fs::read(path(data)).ok()?).ok()
}

static CURRENT: OnceLock<Status> = OnceLock::new();

/// Makes `status` the one of the running client (once, at the loader's start).
pub fn set_current(status: Status) {
    let _ = CURRENT.set(Status::new(status.build, status.off));
}

/// The running client's, empty outside the loader.
pub fn current() -> Option<&'static Status> {
    CURRENT.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(off: &[&str]) -> Status {
        Status {
            build: "2.0.101989".into(),
            off: off.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn nothing_off_says_nothing() {
        assert_eq!(state("platform_indicators", &status(&[])), None);
        assert_eq!(state("clear_urls", &status(&[MEMBER_ROW])), None);
    }

    #[test]
    fn a_plugin_that_is_only_that_part_is_inactive() {
        assert_eq!(
            state("platform_indicators", &status(&[MEMBER_ROW, MEMBER_NODES])),
            Some(State::Inactive {
                build: "2.0.101989".into(),
                labels: vec!["member-list".into()]
            })
        );
    }

    #[test]
    fn a_plugin_with_other_parts_is_partly_off() {
        assert_eq!(
            state("picture_in_picture", &status(&[VIDEO_PLAYER])),
            Some(State::Partly {
                labels: vec!["video-player".into()]
            })
        );
        assert!(matches!(
            state("user_voice_show", &status(&[MEMBER_NODES, MEMBER_ROW])),
            Some(State::Partly { .. })
        ));
        assert!(matches!(
            state("role_color_everywhere", &status(&[MEMBER_HEADER])),
            Some(State::Partly { .. })
        ));
    }

    /// Discord 2.0.x has no member row view, but its member list is drawn by the node hooks
    /// (#1154): no warning while they are in. 0.1.0.x the other way round.
    #[test]
    fn one_way_of_drawing_the_member_list_is_enough() {
        for off in [&[MEMBER_ROW][..], &[MEMBER_NODES][..]] {
            for plugin in [
                "platform_indicators",
                "user_voice_show",
                "role_color_everywhere",
            ] {
                assert_eq!(state(plugin, &status(off)), None, "{plugin} {off:?}");
            }
        }
    }

    #[test]
    fn the_role_headers_do_not_hang_on_the_member_row() {
        assert_eq!(
            state(
                "role_color_everywhere",
                &status(&[MEMBER_ROW, MEMBER_NODES])
            ),
            None
        );
        assert_eq!(
            state("platform_indicators", &status(&[MEMBER_HEADER])),
            None
        );
    }

    #[test]
    fn the_same_hook_is_listed_once() {
        let s = Status::new(
            "2.0.101989".into(),
            ["member_row_render", "avatar_render_2", "member_row_render"]
                .map(String::from)
                .to_vec(),
        );
        assert_eq!(s.off, ["member_row_render", "avatar_render_2"]);
        let dir = std::env::temp_dir().join(format!("phoecord-parts-dup-{}", std::process::id()));
        write(
            &dir,
            &Status {
                build: "b".into(),
                off: vec![MEMBER_ROW.into(), MEMBER_ROW.into()],
            },
        );
        assert_eq!(read(&dir).unwrap().off, [MEMBER_ROW]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_part_marked_at_runtime_reaches_the_plugin() {
        mark_off(IMAGE_VIEWER);
        mark_off(IMAGE_VIEWER);
        mark_off(PROFILE_USER);
        let off = runtime_off();
        assert_eq!(off.iter().filter(|p| *p == IMAGE_VIEWER).count(), 1);
        let status = Status::new("2.0.101989".into(), off);
        assert_eq!(
            state("image_zoom", &status),
            Some(State::Partly {
                labels: vec!["image-viewer".into()]
            })
        );
        assert!(matches!(
            state("show_connections", &status),
            Some(State::Partly { .. })
        ));
        assert_eq!(state("hide_nitro_clutter", &status), None);
        assert_eq!(state("clear_urls", &status), None);
    }

    #[test]
    fn the_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("phoecord-parts-{}", std::process::id()));
        let s = status(&[VIDEO_PLAYER]);
        write(&dir, &s);
        assert_eq!(read(&dir), Some(s));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read(&dir), None);
    }

    #[test]
    fn every_listed_plugin_is_a_built_in_one() {
        let ids: Vec<String> = phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().id.clone())
            .collect();
        for p in REQUIRES {
            assert!(ids.iter().any(|i| i == p.plugin), "{}", p.plugin);
        }
    }
}
