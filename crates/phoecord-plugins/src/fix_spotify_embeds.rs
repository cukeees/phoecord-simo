//! FixSpotifyEmbeds: Spotify embeds play at the volume you choose (Vencord: FixSpotifyEmbeds).
//!
//! Adapted from Vencord `src/plugins/fixSpotifyEmbeds.desktop` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author Ven). Spotify's embeds are very loud, so Vencord
//! patches `Audio.prototype.play` in `https://open.spotify.com/embed/` frames to set the volume
//! first. Here (task P.50) that is a frame script ([`Manifest::frames`], run by the loader's
//! `hooks/frame_scripts.rs` in the client's WebView2 pages): `assets/fix_spotify_embeds.js`,
//! handed the `volume` setting (0 to 100 percent, default 10; the script clamps it).
//!
//! The plugin itself reacts to no traffic. The scripts are read when the loader starts, so a
//! change of the switch or the volume needs a client restart (an embed already open keeps its
//! volume). Not run on Phoenix (2.5.1).
//!
//! `[plugins.fix_spotify_embeds]`, off by default.

use phoecord_core::{Event, EventKind, FrameScript, Host, Layer, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "fix_spotify_embeds";

/// The script, with `settings.volume` in scope.
pub const SCRIPT: &str = include_str!("../assets/fix_spotify_embeds.js");

pub struct FixSpotifyEmbeds {
    manifest: Manifest,
}

impl FixSpotifyEmbeds {
    pub fn new() -> FixSpotifyEmbeds {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "FixSpotifyEmbeds",
            env!("CARGO_PKG_VERSION"),
            "Fixes Spotify embeds being incredibly loud by letting you customise the volume",
        );
        m.authors = vec!["Ven".into()];
        m.vencord = Some("FixSpotifyEmbeds".into());
        m.layers = vec![Layer::Ui];
        m.frames = vec![
            FrameScript::new("https://open.spotify.com", "/embed/", SCRIPT)
                .with_settings(["volume"]),
        ];
        FixSpotifyEmbeds { manifest: m }
    }
}

impl Default for FixSpotifyEmbeds {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for FixSpotifyEmbeds {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader runs the script in the embeds; nothing in the traffic changes.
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
    use crate::settings;

    #[test]
    fn manifest_declares_one_frame_script_with_the_volume() {
        let p = FixSpotifyEmbeds::new();
        let m = p.manifest();
        assert_eq!(m.id, PLUGIN_ID);
        assert_eq!(m.vencord.as_deref(), Some("FixSpotifyEmbeds"));
        assert_eq!(m.layers, vec![Layer::Ui]);
        assert_eq!(m.frames.len(), 1);
        let f = &m.frames[0];
        assert_eq!(f.origin, "https://open.spotify.com");
        assert_eq!(f.path, "/embed/");
        assert_eq!(f.settings, vec!["volume".to_string()]);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }

    #[test]
    fn the_frame_script_passes_the_loaders_check_with_the_settings_specs() {
        let p = FixSpotifyEmbeds::new();
        let specs = settings::specs(PLUGIN_ID);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].key, "volume");
        assert_eq!(p.manifest().frames[0].problem(&specs), None);
        // Without the spec, the script would be refused.
        assert!(p.manifest().frames[0].problem(&[]).is_some());
    }

    #[test]
    fn the_built_in_manifest_keeps_the_script_and_gets_the_setting() {
        let plugins = crate::builtin();
        let m = plugins
            .iter()
            .map(|p| p.manifest())
            .find(|m| m.id == PLUGIN_ID)
            .expect("registered");
        assert_eq!(m.frames.len(), 1);
        assert_eq!(m.frames[0].problem(&m.settings), None);
    }

    #[test]
    fn the_script_sets_the_volume_before_playing_and_clamps_it() {
        assert!(SCRIPT.contains("Audio.prototype.play"));
        assert!(SCRIPT.contains("settings.volume"));
        assert!(SCRIPT.contains("this.volume = volume"));
        assert!(SCRIPT.contains("Math.min(100, Math.max(0"));
        assert!(SCRIPT.contains("/ 100"));
        assert!(SCRIPT.contains("original.apply(this, arguments)"));
        assert!(SCRIPT.contains("GPL-3.0-or-later"));
    }
}
