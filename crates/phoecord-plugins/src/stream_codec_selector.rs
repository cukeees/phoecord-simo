//! StreamCodecSelector: choose the codecs your outgoing stream offers .
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The voice connection's codec list is written by the client itself and goes to the voice
//! server, which the proxy never sees, so the loader rewrites it in the client
//! (`phoecord_loader::hooks::codecs`): the preferred video codec first, then the fallback, with
//! the encoders of the other codecs turned off when `forceCodec` is on; the audio codec the same.
//! Only codecs the client already offers are used. This plugin is the switch and reacts to no
//! traffic.
//!
//! `[plugins.stream_codec_selector]`, off by default; read when the client starts, so a change
//! needs a client restart. Windows x64 and Linux x86-64.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

const PLUGIN_ID: &str = "stream_codec_selector";

pub struct StreamCodecSelector {
    manifest: Manifest,
}

impl StreamCodecSelector {
    pub fn new() -> StreamCodecSelector {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "StreamCodecSelector",
            env!("CARGO_PKG_VERSION"),
            "Choose the video and audio codecs your stream offers, and a fallback video codec (Phoenix)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into(), "xx8008".into()];
        StreamCodecSelector { manifest: m }
    }
}

impl Default for StreamCodecSelector {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for StreamCodecSelector {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader rewrites the client's codec list; nothing in the traffic changes.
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
    fn it_is_a_switch_only() {
        let p = StreamCodecSelector::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch {
            name: "VOICE_STATE_UPDATE"
        }));
    }
}
