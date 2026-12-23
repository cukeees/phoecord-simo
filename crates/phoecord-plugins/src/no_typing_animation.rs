//! NoTypingAnimation: the typing dots stand still (Vencord: NoTypingAnimation).
//!
//! Ported from Vencord `src/plugins/noTypingAnimation/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author AutumnVN). Vencord patches the client's typing dots so
//! they never cycle, which saves the CPU their animation costs.
//!
//! Here (task P.40) Phoenix's dots are one element with the words of its typing line, so they
//! cannot be stopped alone. While this plugin is on at start, the loader (`hooks::typing`) draws
//! the line in place of the client's, as it does for TypingTweaks: three dots that stand still,
//! then who types, and no ticker renders it again. With TypingTweaks on the line is TypingTweaks'
//! own; without it the line is the client's, plain ([`typing_tweaks::plain_line`]): the names
//! without role colours or avatars, and "Several people are typing…" past three. The dots of
//! TypingIndicator's channel rows (P.80) stand still too. A typer the names model has never seen
//! leaves the client's line, dots moving, as it is.
//!
//! The plugin feeds the names model from the gateway while TypingTweaks does not, and hands the
//! loader the line's words in the user's language. Needs a client restart.

use crate::names::{Names, shared_names};
use crate::typing_tweaks::{self, Part, Phrases};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

pub const PLUGIN_ID: &str = "no_typing_animation";

/// The words the plugin last read, for the loader's plain line. `None` before it ran.
#[derive(Default)]
pub struct Still {
    phrases: Mutex<Option<Phrases>>,
}

impl Still {
    fn set(&self, phrases: Phrases) {
        *self.phrases.lock().unwrap_or_else(PoisonError::into_inner) = Some(phrases);
    }

    /// The plain line for `typers`, in the plugin's words (English before it ran).
    pub fn line(&self, names: &Names, guild: Option<u64>, typers: &[u64]) -> Option<Vec<Part>> {
        let phrases = self
            .phrases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or_default();
        typing_tweaks::plain_line(names, guild, typers, &phrases)
    }
}

/// The words of the built-in plugin, which the loader's typing line reads.
pub fn shared_still() -> Arc<Still> {
    static SHARED: OnceLock<Arc<Still>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct NoTypingAnimation {
    manifest: Manifest,
    names: Arc<Names>,
    still: Arc<Still>,
}

impl NoTypingAnimation {
    pub fn new() -> NoTypingAnimation {
        NoTypingAnimation::with(shared_names(), shared_still())
    }

    /// The plugin, feeding `names` and keeping its words in `still`.
    pub fn with(names: Arc<Names>, still: Arc<Still>) -> NoTypingAnimation {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoTypingAnimation",
            env!("CARGO_PKG_VERSION"),
            "Disables the CPU-intensive typing dots animation",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["AutumnVN".into()];
        m.vencord = Some("NoTypingAnimation".into());
        NoTypingAnimation {
            manifest: m,
            names,
            still,
        }
    }
}

impl Default for NoTypingAnimation {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoTypingAnimation {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if crate::state::is_one_of(name, crate::names::EVENTS))
    }

    /// The names come from the gateway: without this the loader never decodes it.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event {
            // TypingTweaks feeds the same model while it is on.
            if host.plugin_enabled("typing_tweaks") != Some(true) {
                self.names.observe(name, payload);
            }
            self.still.set(Phrases::read(host));
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_plugin_runtime::Chain;

    const G: u64 = 1_324_239_354_154_975_252;
    const ANN: u64 = 168_290_535_847_493_632;
    const BOB: u64 = 336_081_411_050_045_440;
    const CAT: u64 = 616_804_948_604_223_520;
    const DAN: u64 = 1_218_022_995_025_592_330;

    fn texts(parts: &[Part]) -> String {
        parts
            .iter()
            .map(|p| match p {
                Part::Person { name, .. } => name.as_str(),
                Part::Text(t) => t.as_str(),
            })
            .collect()
    }

    fn fed() -> (Arc<Names>, Arc<Still>, Rec) {
        let names = Arc::new(Names::default());
        let still = Arc::new(Still::default());
        let chain = Chain::new(vec![Box::new(NoTypingAnimation::with(
            names.clone(),
            still.clone(),
        ))]);
        let mut h = Rec {
            lang: "ru",
            ..Rec::default()
        };
        let mut d = j(&format!(
            r#"{{"id":"{G}","roles":[{{"id":"301","color":16711680,"position":2}}],
                "members":[
                  {{"user":{{"id":"{ANN}","username":"ann","avatar":"0123"}},"nick":"Annie","roles":["301"]}},
                  {{"user":{{"id":"{BOB}","username":"bob"}},"roles":[]}},
                  {{"user":{{"id":"{CAT}","username":"cat"}},"roles":[]}},
                  {{"user":{{"id":"{DAN}","username":"dan"}},"roles":[]}}]}}"#
        ));
        chain.dispatch(&mut h, "GUILD_CREATE", &mut d, &mut Vec::new());
        (names, still, h)
    }

    #[test]
    fn the_plain_line_has_no_colour_or_avatar_in_the_users_words() {
        let (names, still, _) = fed();
        let parts = still.line(&names, Some(G), &[ANN]).unwrap();
        assert_eq!(
            parts[0],
            Part::Person {
                name: "Annie".into(),
                color: None,
                avatar: None,
            }
        );
        assert_eq!(texts(&parts), "Annie печатает…");
        assert_eq!(
            texts(&still.line(&names, Some(G), &[ANN, BOB]).unwrap()),
            "Annie и bob печатают…"
        );
    }

    #[test]
    fn past_three_it_says_several_as_the_client_does() {
        let (names, still, _) = fed();
        assert_eq!(
            texts(&still.line(&names, Some(G), &[ANN, BOB, CAT, DAN]).unwrap()),
            "Несколько человек печатают…"
        );
    }

    #[test]
    fn a_stranger_or_nobody_leaves_the_clients_line() {
        let (names, still, _) = fed();
        assert_eq!(still.line(&names, Some(G), &[]), None);
        assert_eq!(
            still.line(&names, Some(G), &[ANN, 1_000_000_000_000_000_000]),
            None
        );
        // Before the plugin ran, the words are English.
        let fresh = Still::default();
        assert_eq!(
            texts(&fresh.line(&names, Some(G), &[BOB]).unwrap()),
            "bob is typing…"
        );
    }
}
