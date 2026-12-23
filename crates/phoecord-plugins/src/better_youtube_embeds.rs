//! BetterYouTubeEmbeds: no ads in YouTube embeds, and embeds the video's owner blocked for
//! Discord play again (P.48, ported from Vencord's `betterYoutubeEmbeds.desktop`, authors
//! coolelectronics, ImLvna and Ven).
//!
//! Phoenix draws YouTube embeds as WebView2 pages, so the work is a page script
//! (`better_youtube_embeds.js`, adapted from Vencord's `playerFilter.js` and `recoverEmbed.js`)
//! that the loader adds to the `/embed/` pages of `www.youtube.com` and `www.youtube-nocookie.com`
//! (`Manifest::frames`, `phoecord_loader::hooks::frame_scripts`). `blockAds` drops the ad fields
//! from direct `/youtubei/v1/player` responses and players prefetched by
//! `/youtubei/v1/navigation/resolve_url`; `fixBlockedEmbeds` moves a blocked embed to
//! `youtube-nocookie.com`. This plugin is the switch and the settings and reacts to no traffic;
//! the loader reads both when it starts, so a change needs a client restart.
//!
//! `[plugins.better_youtube_embeds]`, off by default.

use phoecord_core::{Event, EventKind, FrameScript, Host, Layer, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "better_youtube_embeds";
/// The page script, the same one for both YouTube hosts.
const SCRIPT: &str = include_str!("../better_youtube_embeds.js");
/// The settings the script reads, keys of `settings::specs`.
const SETTINGS: [&str; 2] = ["fixBlockedEmbeds", "blockAds"];

pub struct BetterYouTubeEmbeds {
    manifest: Manifest,
}

impl BetterYouTubeEmbeds {
    pub fn new() -> BetterYouTubeEmbeds {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterYouTubeEmbeds",
            env!("CARGO_PKG_VERSION"),
            "Block ads in YouTube embeds and bypass blocks on them (Phoenix)",
        );
        m.authors = vec!["coolelectronics".into(), "ImLvna".into(), "Ven".into()];
        m.vencord = Some("BetterYouTubeEmbeds".into());
        m.layers = vec![Layer::Ui];
        m.frames = [
            "https://www.youtube.com",
            "https://www.youtube-nocookie.com",
        ]
        .into_iter()
        .map(|origin| FrameScript::new(origin, "/embed/", SCRIPT).with_settings(SETTINGS))
        .collect();
        BetterYouTubeEmbeds { manifest: m }
    }
}

impl Default for BetterYouTubeEmbeds {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterYouTubeEmbeds {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader runs the page scripts; nothing in the traffic changes.
    fn wants(&self, _: &EventKind) -> bool {
        false
    }

    fn on_event(&self, _: &mut dyn Host, _: Event<'_>) -> Verdict {
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_declares_its_frames_and_reacts_to_no_traffic() {
        let p = crate::builtin()
            .into_iter()
            .find(|p| p.manifest().id == PLUGIN_ID)
            .expect("built in");
        let m = p.manifest();
        assert_eq!(m.vencord.as_deref(), Some("BetterYouTubeEmbeds"));
        assert_eq!(m.layers, vec![Layer::Ui]);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        let origins: Vec<&str> = m.frames.iter().map(|f| f.origin.as_str()).collect();
        assert_eq!(
            origins,
            [
                "https://www.youtube.com",
                "https://www.youtube-nocookie.com"
            ]
        );
        for f in &m.frames {
            assert_eq!(f.path, "/embed/");
            assert_eq!(f.settings, SETTINGS);
            assert_eq!(f.problem(&m.settings), None);
        }
    }

    #[test]
    fn the_script_reads_both_settings_and_the_ad_fields() {
        for needle in [
            "settings.blockAds",
            "settings.fixBlockedEmbeds",
            "adPlacements",
            "playerAds",
            "adSlots",
            "/youtubei/v1/player",
            "/youtubei/v1/navigation/resolve_url",
            "unserializedPrefetchData",
            "playerResponse",
            "EMBEDDER_IDENTITY_DENIED",
            "emb_err_woyt",
            "www.youtube-nocookie.com",
        ] {
            assert!(SCRIPT.contains(needle), "{needle}");
        }
    }
}
