//! Which plugins take effect only after Discord restarts (2.3.24, the tester's report on
//! 0.9.2): their switch is read once, when the loader puts its patches and surfaces into the
//! client at start (`entry.rs`, `hooks::*`), so turning them on or off in the settings section
//! changes nothing until the next start. Vencord asks to restart for a plugin with patches; the
//! Plugins page does the same for these ([`needs_restart`]).
//!
//! A plugin that only works on traffic (FakeDeafen, ClearURLs, ...) is switched live by the
//! engine or the proxy and is not listed. **Keep this list in step with the start-time checks:**
//! a new `config.is_enabled(..)` read at start belongs here. The tests below look for one that was
//! forgotten, in the plugins' own docs and in the ids the start code names.
//!
//! The plugins of [`IN_ROWS`] need it only when the message rows were not hooked at start
//! ([`message_rows_are_in`]): the hook is there for any one of the plugins that draw in it.

use crate::hooks::{attachment_size, calls, cdn};
use crate::hooks::{tweaks, voice_join};
use std::sync::atomic::{AtomicBool, Ordering};

/// The plugins of the Plugins page whose switch the loader reads at client start. The loader's
/// own sections that are no plugin (`always_trust`, `picture_hook`, `quick_toggles`, `toolbox`,
/// ...) have no card there and are left out.
pub const AT_START: &[&str] = &[
    // Patches of the client's code (`hooks::tweaks`, `behaviour`, ...).
    tweaks::SPOTIFY_ID,
    tweaks::FORWARD_ID,
    tweaks::COMPOSER_ID,
    tweaks::ROLES_ID,
    tweaks::CALL_IDLE_ID,
    tweaks::PENDING_ID,
    tweaks::MUTED_BADGE_ID,
    tweaks::ANIMATIONS_ID,
    tweaks::ONBOARDING_ID,
    tweaks::ROUND_DOWN_ID,
    tweaks::REACTIONS_ID,
    tweaks::BETTER_SETTINGS_ID,
    tweaks::COLOR_SIGHTED_ID,
    crate::hooks::no_mosaic::ID,
    crate::hooks::no_server_emojis::ID,
    // The detour on the quick switcher's search (`hooks::quick_switcher`); its setting is live.
    crate::hooks::quick_switcher::ID,
    // The picker's first tab and the upload button's clicks (`hooks::gif_picker_start`,
    // `hooks::upload_button`).
    crate::hooks::gif_picker_start::ID,
    // The filters in the search box's menu (`hooks::search_menu`); typed ones work at once.
    crate::hooks::search_menu::ID,
    crate::hooks::upload_button::ID,
    // The rows the client copies into its list as it starts, and the quest card's view.
    "hide_nitro_clutter",
    // Linux: the hook on the middle click's paste (`hooks::middle_paste`).
    "no_middle_click_paste",
    // FakeNitro's `enableStreamQualityBypass` patches the client's table at start.
    tweaks::FAKE_NITRO_ID,
    // The icon is made by `phoecord launch` and set as the window opens (`taskbar`).
    phoecord_plugins::app_icon::PLUGIN_ID,
    // StreamCodecSelector's detour on the voice codec list (`hooks::codecs`).
    crate::hooks::codecs::ID,
    // The detour on the sound commands (`hooks::sounds`) of NotificationVolume,
    // SecretRingToneEnabler and CustomSounds; their other settings are live.
    crate::hooks::sounds::ID,
    crate::hooks::sounds::RING_ID,
    crate::hooks::sounds::CUSTOM_ID,
    // The account panel is read for the account on screen (`hooks::shown_account`).
    phoecord_plugins::active_account_notifications::PLUGIN_ID,
    // LoadingQuotes' detour on the loading tips (`hooks::loading_tip`); its settings are live.
    crate::hooks::loading_tip::ID,
    // SoundboardToVoice's detour in the voice engine (`hooks::mic_block`); its settings are live.
    phoecord_plugins::soundboard_to_voice::PLUGIN_ID,
    crate::oneko_window::ID,
    calls::ID,
    voice_join::ID,
    attachment_size::ID,
    // Pictures (`hooks::cdn`).
    cdn::ANIMATE_PLUGIN,
    cdn::PLUGINS[0],
    cdn::PLUGINS[1],
    // Surfaces drawn into the client's views, registered at start.
    super::call_timer::ID,
    super::spotify_player::ID,
    super::voice::ID,
    super::avatar_zoom::ID,
    "message_logger",
    "translate",
    "platform_indicators",
    "show_me_your_name",
    "force_owner_crown",
    "role_color_everywhere",
    "irc_colors",
    // The colour (`hooks::header_nodes`) and the pictures (`hooks::cdn`); names are live.
    "edit_users",
    "user_voice_show",
    "pin_dms",
    "typing_tweaks",
    "no_typing_animation",
    "radial_status",
    "plain_folder_icon",
    "no_system_badge",
    "mention_avatars",
    "typing_indicator",
    "no_f1",
    "gif_paste",
    "super_reaction_tweaks",
    "ctrl_enter_send",
    "composer_select",
    "no_masked_url_paste",
    "view_icons",
    "message_click_actions",
    "show_connections",
    "global_badges",
    "mutual_group_dms",
    "show_hidden_things",
    "better_activities",
    "review_db",
    "permissions_viewer",
    "read_all_notifications_button",
    "server_list_indicators",
    "member_count",
    // The account panel's clicks (`hooks::account_profile`).
    "account_panel_server_profile",
    // The entries of the role menus (`hooks::role_menu`); switching it off is live.
    crate::hooks::role_menu::ID,
    // The colour dots of a profile (`hooks::role_dots`).
    "better_role_dot",
    // The provider selector in the GIF picker; the answers themselves are switched live.
    "gif_provider_switcher",
    // The media viewer's zoom (`hooks::image_zoom`); the message menu's window is live.
    "image_zoom",
    // The buttons on voice messages and videos (`hooks::media_buttons`).
    "voice_download",
    "picture_in_picture",
    // The buttons in the title bar (`hooks::title_bar`).
    "rmcord",
    "quest_master",
    // Marks in a message's header: which of them are drawn is read when the rows are hooked.
    "message_latency",
    "timezone_db",
    "user_messages_pronouns",
    // Registered on the composer when the loader starts, and not at all while the plugin is off
    // (`hooks::character_counter`, #1154).
    "character_counter",
    // Its draft is read the same way (`hooks::draft`); its window needs no restart.
    "preview_message",
    // Frame scripts, read when the loader starts (`hooks::frame_scripts`).
    "fix_spotify_embeds",
    // Scripts of embedded pages, added when the loader starts (`hooks::frame_scripts`).
    "better_youtube_embeds",
];

/// The plugins of [`AT_START`] whose settings, too, are read only at start.
pub const SETTINGS_AT_START: &[&str] = &[phoecord_plugins::app_icon::PLUGIN_ID];

/// The plugins the message rows ask at every draw: switched live while the rows are hooked.
pub const IN_ROWS: &[&str] = &[
    "anti_rickroll",
    "show_timeout_duration",
    "who_reacted",
    "reply_timestamp",
    "shiki_codeblocks",
];

/// Whether the message rows' hook went in at this start.
static ROWS_ARE_IN: AtomicBool = AtomicBool::new(false);

/// Said once the hook on the message rows is in place.
pub fn message_rows_are_in() {
    ROWS_ARE_IN.store(true, Ordering::Relaxed);
}

/// Whether switching plugin `id` on or off applies only after Discord restarts.
pub fn needs_restart(id: &str) -> bool {
    needs_restart_with(id, ROWS_ARE_IN.load(Ordering::Relaxed))
}

fn needs_restart_with(id: &str, rows_are_in: bool) -> bool {
    // Linux draws WhoReacted in the client's own reaction buttons, hooked at start.
    let own_hook = cfg!(target_os = "linux") && id == "who_reacted";
    AT_START.contains(&id) || (IN_ROWS.contains(&id) && (!rows_are_in || own_hook))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_plugin_is_a_built_in_one_and_listed_once() {
        let ids: Vec<String> = phoecord_plugins::builtin()
            .iter()
            .map(|p| p.manifest().id.clone())
            .collect();
        let all = [AT_START, IN_ROWS].concat();
        for (i, id) in all.iter().enumerate() {
            // An archived plugin stays listed here for the day it comes back.
            let known =
                ids.iter().any(|b| b == id) || phoecord_core::archived::reason(id).is_some();
            assert!(known, "{id} is not a built-in plugin");
            assert!(!all[..i].contains(id), "{id} twice");
        }
    }

    #[test]
    fn a_plugin_whose_settings_wait_for_a_start_waits_itself() {
        assert!(SETTINGS_AT_START.iter().all(|id| AT_START.contains(id)));
    }

    #[test]
    fn the_profile_plugins_are_all_listed() {
        for id in super::super::profile::PLUGINS {
            assert!(needs_restart(id), "{id}");
        }
    }

    #[test]
    fn a_plugin_of_the_rows_applies_at_once_while_they_are_hooked() {
        for id in ["anti_rickroll", "show_timeout_duration"] {
            assert!(needs_restart_with(id, false), "{id}");
            assert!(!needs_restart_with(id, true), "{id}");
        }
        assert_eq!(
            needs_restart_with("who_reacted", true),
            cfg!(target_os = "linux")
        );
        // Which clocks a header gets is read once, whatever else the rows draw.
        assert!(needs_restart_with("message_latency", true));
        assert!(!needs_restart_with("no_track", false));
    }

    /// A plugin whose own docs say it is read when the client starts is listed.
    #[test]
    fn a_plugin_that_documents_a_restart_is_listed() {
        const SAYS: &[&str] = &[
            "client restart",
            "restart of the client",
            "when the client starts",
            "when the loader starts",
        ];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../phoecord-plugins/src");
        let mut checked = 0;
        for plugin in phoecord_plugins::builtin() {
            let id = &plugin.manifest().id;
            // One file or folder per plugin, named by its id but for a few.
            let Ok(text) = std::fs::read_to_string(src.join(format!("{id}.rs")))
                .or_else(|_| std::fs::read_to_string(src.join(id).join("mod.rs")))
            else {
                continue;
            };
            checked += 1;
            let docs: Vec<&str> = text
                .lines()
                .map_while(|l| l.strip_prefix("//!"))
                .map(str::trim)
                .collect();
            let docs = docs.join(" ");
            if let Some(says) = SAYS.iter().find(|s| docs.contains(**s)) {
                assert!(
                    needs_restart_with(id, false),
                    "{id}: its docs say {says:?}, AT_START does not list it"
                );
            }
        }
        assert!(checked > 100, "only {checked} plugin sources were found");
    }

    /// A plugin the start code names by its id is listed, or here with the reason it need not be.
    #[test]
    fn a_plugin_the_start_code_names_is_listed() {
        const LIVE: &[(&str, &str)] = &[
            (
                "fake_deafen",
                "its microphone button asks the running plugin",
            ),
            (
                "quick_reply",
                "only decides whose Ctrl+Up and Ctrl+Down are",
            ),
            ("silent_message_toggle", "its chat bar button is asked live"),
            ("silent_typing", "its chat bar button is asked live"),
            ("spoiler_mode", "its chat bar button is asked live"),
        ];
        let sources = [
            include_str!("../worker.rs"),
            include_str!("../entry.rs"),
            include_str!("../linux/entry.rs"),
            include_str!("../macos/entry.rs"),
        ];
        let code: String = sources
            .iter()
            .map(|s| s.split("\nmod tests").next().unwrap_or_default())
            .flat_map(str::lines)
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        for plugin in phoecord_plugins::builtin() {
            let id = plugin.manifest().id.as_str();
            // PhoeCord's own commands are no switch.
            if id == "settings" || !code.contains(&format!("\"{id}\"")) {
                continue;
            }
            let live = LIVE.iter().any(|(live, _)| *live == id);
            assert!(
                live != needs_restart_with(id, false),
                "{id}: read at start and not listed, or listed twice"
            );
        }
    }

    #[test]
    fn a_plugin_of_traffic_alone_applies_at_once() {
        // The tester's case on 0.9.2: FakeDeafen is switched live (its fake state is the
        // `/phoecord fakedeafen` command's), so it must not ask for a restart.
        for id in ["fake_deafen", "clear_urls", "no_track"] {
            assert!(!needs_restart(id), "{id}");
        }
    }
}

#[cfg(test)]
mod counter_tests {
    #[test]
    fn the_character_counter_asks_for_a_restart() {
        // #1154: it is registered at start only, so switching it on at run time did nothing.
        assert!(super::needs_restart("character_counter"));
    }
}
