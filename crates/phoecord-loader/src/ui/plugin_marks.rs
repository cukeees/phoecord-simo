//! What the Plugins page remembers about plugins on this PC, in `plugins-page.toml` of the data
//! folder: the favourites (Vencord's star) and the plugins that were there at the last visit,
//! which is how "Show New" knows what was added since, and what came with a recent release.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The file's name in the data folder.
pub const FILE: &str = "plugins-page.toml";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Marks {
    pub favorites: BTreeSet<String>,
    /// The ids there were at the last visit; empty before the first one.
    pub seen: BTreeSet<String>,
    /// The chat bar buttons switched off ([`super::chat_buttons::id`]).
    pub hidden_buttons: BTreeSet<String>,
}

/// The PhoeCord version each plugin first shipped in, for the plugins added since 1.2.0. A
/// version above the running one is a plugin merged but not released yet. A plugin added to the
/// registry gets its line here (a test asks for it), else it is "new" only by the visit rule of
/// [`Marks::visit`].
pub const SHIPPED: &[(&str, &str)] = &[
    ("greet_sticker_picker", "1.2.0"),
    ("irc_colors", "1.2.0"),
    ("mention_avatars", "1.2.0"),
    ("no_system_badge", "1.2.0"),
    ("sticker_paste", "1.3.6"),
    ("better_upload_button", "1.3.7"),
    ("ignore_calls", "1.3.7"),
    ("stream_codec_selector", "1.3.7"),
    ("super_reaction_tweaks", "1.3.9"),
    ("game_activity_toggle", "1.4.1"),
    ("no_masked_url_paste", "1.4.2"),
    ("account_panel_server_profile", "1.4.3"),
    ("muted_servers_activity_badge", "1.4.3"),
    ("no_middle_click_paste", "1.4.3"),
    ("no_server_emojis", "1.4.3"),
    ("timezone_db", "1.4.3"),
    ("instant_screenshare", "1.4.4"),
    ("notification_volume", "1.4.4"),
    ("secret_ring_tone_enabler", "1.4.4"),
    ("soundboard_to_voice", "1.4.4"),
    ("active_account_notifications", "1.5.0"),
    ("custom_sounds", "1.5.0"),
    ("ansi_colors", "1.5.0"),
    ("normalize_message_links", "1.5.0"),
    ("loading_quotes", "1.5.0"),
    ("status_presets", "1.5.0"),
    ("edit_users", "1.5.0"),
    ("export_messages", "1.5.0"),
    ("pdf_preview", "1.5.0"),
    ("voice_channel_log", "1.5.0"),
    ("voice_rejoin", "1.5.0"),
    ("read_receipts", "1.5.2"),
    ("quick_switcher_filter", "1.5.3"),
    ("app_icon", "1.5.5"),
    ("better_role_context", "1.5.6"),
];

/// The releases the "New" filter looks back over: the running one and the two before it.
const RECENT_RELEASES: usize = 3;

/// Every release from 1.2.0 on, oldest first (a test asks for each of `docs/releases`). One above
/// the running version is not counted yet.
const RELEASES: &[&str] = &[
    "1.2.0", "1.3.0", "1.3.1", "1.3.2", "1.3.3", "1.3.4", "1.3.5", "1.3.6", "1.3.7", "1.3.8",
    "1.3.9", "1.4.0", "1.4.1", "1.4.2", "1.4.3", "1.4.4", "1.5.0", "1.5.1", "1.5.2", "1.5.3",
    "1.5.4", "1.5.5", "1.5.6",
];

fn parse(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// The ids among `ids` that first shipped in one of the last [`RECENT_RELEASES`] releases up to
/// `current` (or in a release after it), by [`SHIPPED`]. Unlike [`Marks::visit`] this does not
/// depend on what was seen, so such a plugin stays "new" over any number of visits.
pub fn shipped_recently<'a>(
    ids: impl IntoIterator<Item = &'a str>,
    current: &str,
) -> BTreeSet<String> {
    let Some(current) = parse(current) else {
        return BTreeSet::new();
    };
    let mut releases: Vec<_> = RELEASES
        .iter()
        .filter_map(|v| parse(v))
        .filter(|v| *v <= current)
        .collect();
    releases.push(current);
    releases.sort();
    releases.dedup();
    let threshold = releases[releases.len().saturating_sub(RECENT_RELEASES)..][0];
    ids.into_iter()
        .filter(|id| {
            SHIPPED
                .iter()
                .find(|(shipped, _)| shipped == id)
                .and_then(|(_, v)| parse(v))
                .is_some_and(|v| v >= threshold)
        })
        .map(str::to_string)
        .collect()
}

pub fn path(data: &Path) -> PathBuf {
    data.join(FILE)
}

impl Marks {
    /// The marks in `path`; none for a file that is not there or holds no marks. An error when
    /// the file is there and could not be read: saving over it would lose what it has.
    pub fn load(path: &Path) -> std::io::Result<Marks> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(std::str::from_utf8(&bytes)
                .ok()
                .and_then(|text| toml::from_str(text).ok())
                .unwrap_or_default()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Marks::default()),
            Err(e) => Err(e),
        }
    }

    /// Makes one change to the marks in `path` as they are now: another Discord may have saved
    /// its own since these were read. When the file cannot be read only these change.
    pub fn change(&mut self, path: &Path, change: impl FnOnce(&mut Marks)) -> std::io::Result<()> {
        let read = Marks::load(path).map(|now| *self = now);
        change(self);
        read?;
        self.save(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        phoecord_core::atomic::write(path, text.as_bytes())
    }

    /// A visit to the page that shows the plugins `ids`: those not seen before, which are then
    /// seen. The first visit has none, since every plugin would be.
    pub fn visit<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
        let now: BTreeSet<String> = ids.into_iter().map(str::to_string).collect();
        let new = if self.seen.is_empty() {
            BTreeSet::new()
        } else {
            now.difference(&self.seen).cloned().collect()
        };
        self.seen.extend(now);
        new
    }

    /// Makes `id` a favourite, or no longer one.
    pub fn toggle(&mut self, id: &str) {
        if !self.favorites.remove(id) {
            self.favorites.insert(id.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_is_what_the_last_visit_did_not_have() {
        let mut marks = Marks::default();
        assert!(marks.visit(["a", "b"]).is_empty(), "the first visit");
        assert!(marks.visit(["a", "b"]).is_empty());
        assert_eq!(
            marks.visit(["a", "b", "c"]).into_iter().collect::<Vec<_>>(),
            ["c"]
        );
        assert!(
            marks.visit(["a", "c"]).is_empty(),
            "removed, then nothing new"
        );
        assert!(marks.visit(["b"]).is_empty(), "back is not new");
    }

    #[test]
    fn two_discords_keep_each_others_favourites() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(dir.path());
        let mut one = Marks::load(&path).unwrap();
        let mut two = one.clone();
        one.change(&path, |m| m.toggle("a")).unwrap();
        two.change(&path, |m| m.toggle("b")).unwrap();
        one.change(&path, |m| {
            m.hidden_buttons.insert("c".into());
        })
        .unwrap();
        let saved = Marks::load(&path).unwrap();
        assert_eq!(saved.favorites.into_iter().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(saved.hidden_buttons.len(), 1);
    }

    #[test]
    fn marks_that_cannot_be_read_are_not_saved_over() {
        let dir = tempfile::tempdir().unwrap();
        // A folder in the file's place: there, and not readable as a file.
        let path = path(dir.path());
        std::fs::create_dir(&path).unwrap();
        assert!(Marks::load(&path).is_err());
        let mut marks = Marks::default();
        assert!(marks.change(&path, |m| m.toggle("a")).is_err());
        assert!(marks.favorites.contains("a"), "for this run");
    }

    #[test]
    fn recent_releases_stay_new_over_visits() {
        let ids = [
            "mention_avatars",
            "sticker_paste",
            "better_upload_button",
            "clear_urls",
        ];
        let new = |current| {
            shipped_recently(ids, current)
                .into_iter()
                .collect::<Vec<_>>()
        };
        // The three last releases and what is not out yet; 1.2.0 is too old.
        assert_eq!(new("1.3.6"), ["better_upload_button", "sticker_paste"]);
        assert_eq!(new("1.3.6"), new("1.3.6"), "the same on every visit");
        assert_eq!(new("1.3.7"), ["better_upload_button", "sticker_paste"]);
        assert_eq!(new("1.3.8"), ["better_upload_button", "sticker_paste"]);
        assert_eq!(new("1.3.9"), ["better_upload_button"]);
        // A version not in RELEASES yet is the newest of the three.
        assert!(new("99.0.0").is_empty());
        assert!(new("garbage").is_empty());
    }

    /// The tables ended at 1.3.7 and 1.3.9: 1.4.3 called plugins of 1.3.6 new and none of its own.
    #[test]
    fn the_last_releases_have_their_plugins() {
        let builtin = builtin_ids();
        let new = shipped_recently(builtin.iter().map(String::as_str), "1.4.3");
        for id in ["game_activity_toggle", "no_masked_url_paste", "timezone_db"] {
            assert!(new.contains(id), "{id}");
        }
        assert!(new.contains("soundboard_to_voice"), "not out yet");
        assert!(!new.contains("super_reaction_tweaks"), "1.3.9 is too old");
    }

    fn builtin_ids() -> BTreeSet<String> {
        phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().id.clone())
            .collect()
    }

    /// Adding a plugin: give it its line in [`SHIPPED`], with the version it will ship in.
    #[test]
    fn every_plugin_since_1_2_0_says_when_it_shipped() {
        let before: BTreeSet<&str> = BEFORE_1_2_0.split_whitespace().collect();
        let builtin = builtin_ids();
        for id in &builtin {
            let shipped = SHIPPED.iter().filter(|(s, _)| s == id).count();
            assert_eq!(
                shipped,
                usize::from(!before.contains(id.as_str())),
                "{id}: a plugin newer than 1.1.1 needs one line in SHIPPED"
            );
        }
        for (id, _) in SHIPPED {
            let archived = phoecord_core::archived::reason(id).is_some();
            assert!(builtin.contains(*id) || archived, "{id} is no plugin");
        }
    }

    /// Writing `docs/releases/<version>.md`: add the version to [`RELEASES`] too.
    #[test]
    fn every_release_since_1_2_0_is_known() {
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        let first = parse(RELEASES[0]).unwrap();
        let files = std::fs::read_dir(docs.join("releases")).unwrap();
        let mut found: Vec<String> = files
            .filter_map(|f| f.ok()?.file_name().into_string().ok())
            .filter_map(|name| name.strip_suffix(".md").map(str::to_owned))
            .collect();
        let changelog = std::fs::read_to_string(docs.join("CHANGELOG.md")).unwrap();
        found.extend(
            changelog
                .lines()
                .filter_map(|l| l.strip_prefix("## [")?.split(']').next())
                .map(str::to_owned),
        );
        let mut seen = 0;
        for v in &found {
            if parse(v).is_some_and(|p| p >= first) {
                seen += 1;
                assert!(RELEASES.contains(&v.as_str()), "{v} is not in RELEASES");
            }
        }
        assert!(seen >= RELEASES.len(), "the docs were not read");
        assert!(RELEASES.is_sorted_by_key(|v| parse(v)));
        for (id, v) in SHIPPED {
            // A plugin on its way may name the next version before that has its notes.
            let next = parse(v) > parse(RELEASES[RELEASES.len() - 1]);
            assert!(next || RELEASES.contains(v), "{id}: no release {v}");
        }
    }

    /// The plugins 1.1.1 had. Never added to.
    const BEFORE_1_2_0: &str = "\
        add_attachments always_animate always_expand_roles anonymise_file_names \
        anti_rickroll better_activities better_gif_alt_text better_gif_picker \
        better_role_dot better_search better_sessions better_settings better_youtube_embeds \
        bigger_stream_preview block_keywords call_timer character_counter clear_urls \
        client_theme color_sighted commands composer_select copy_emoji_markdown \
        copy_file_contents copy_user_urls ctrl_enter_send custom_commands dearrow decor \
        direct_file_download disable_call_idle dont_round_my_timestamps experiments \
        expression_manager fake_deafen fake_nitro fake_profile_themes favorite_emoji_first \
        fix_codeblock_gap fix_embeds fix_images_quality fix_spotify_embeds follow_user \
        force_owner_crown friend_invites full_search_context gif_names gif_paste \
        gif_provider_switcher global_badges hide_composer_buttons hide_media \
        hide_nitro_clutter i_love_spam image_filename image_link image_zoom \
        implicit_relationships jump_to_top keyword_notify member_count message_click_actions \
        message_latency message_link_embeds message_logger more_quick_reactions \
        music_rich_presence mutual_group_dms new_guild_settings no_accidental_calls \
        no_animations no_blocked_messages no_f1 no_mosaic no_onboarding_delay \
        no_pending_count no_profile_themes no_reply_mention no_track no_typing_animation \
        one_ping_per_dm oneko override_forum_defaults pause_invites_forever \
        permission_free_will permissions_viewer petpet picture_in_picture pin_dms \
        plain_folder_icon platform_indicators preview_message quest_master quick_mention \
        quick_reply radial_status read_all_notifications_button relationship_notifier \
        replace_google_search reply_timestamp reveal_all_spoilers reverse_image_search \
        review_db rmcord role_color_everywhere send_and_forget send_timestamps \
        server_list_indicators shiki_codeblocks show_connections show_hidden_things \
        show_me_your_name show_timeout_duration silent_delete silent_message_toggle \
        silent_typing sort_friend_requests spoiler_mode spotify_controls \
        spotify_share_commands spotify_tweaks streamer_mode_on_stream text_replace translate \
        typing_indicator typing_tweaks unindent unlocked_avatar_zoom unsuppress_embeds \
        user_messages_pronouns user_voice_show usrbg valid_reply valid_user view_icons \
        view_raw voice_chat_double_click voice_chat_utilities voice_download voice_messages \
        volume_booster who_reacted";

    #[test]
    fn old_seen_list_is_read_and_does_not_hide_a_recent_plugin() {
        let old: Marks =
            toml::from_str("seen = [\"sticker_paste\", \"clear_urls\"]\nfavorites = [\"x\"]")
                .unwrap();
        assert_eq!(old.seen.len(), 2);
        let mut marks = old;
        let mut new = marks.visit(["sticker_paste", "clear_urls"]);
        assert!(new.is_empty(), "the visit rule has nothing");
        new.extend(shipped_recently(["sticker_paste", "clear_urls"], "1.3.6"));
        assert_eq!(new.into_iter().collect::<Vec<_>>(), ["sticker_paste"]);
    }

    #[test]
    fn shipped_table_is_in_order_of_known_versions() {
        for (_, v) in SHIPPED {
            assert!(parse(v).is_some(), "{v}");
        }
    }

    #[test]
    fn favourites_toggle_and_survive_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = path(&dir.path().join("data"));
        assert_eq!(Marks::load(&path).unwrap(), Marks::default());
        let mut marks = Marks::default();
        marks.toggle("clear_urls");
        marks.toggle("no_track");
        marks.toggle("no_track");
        marks.save(&path).unwrap();
        let read = Marks::load(&path).unwrap();
        assert_eq!(
            read.favorites.into_iter().collect::<Vec<_>>(),
            ["clear_urls"]
        );
    }
}
