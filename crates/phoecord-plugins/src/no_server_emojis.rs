//! NoServerEmojis: server emoji are left out of the `:` autocomplete (Vencord: NoServerEmojis,
//! P.39).
//!
//! Ported from Vencord `src/plugins/noServerEmojis/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author UlyssesZhan). Vencord skips a server (guild, type 1)
//! emoji while the client's emoji search folds its matches, by the `shownEmojis` setting:
//! `onlyUnicode` (the default) skips every server emoji, `currentServer` keeps those of the
//! channel's server (none in a DM), `all` keeps them all (Discord's own behaviour). The setting's
//! key and values are Vencord's, so `phoecord import-vencord` maps them.
//!
//! Phoenix's autocomplete is native code: the loader does the work
//! (`phoecord_loader::hooks::no_server_emojis`, Windows x64), taking the custom emoji out of the
//! emoji search's matches just before the chat autocomplete collects them into suggestions.
//! The emoji picker, reactions and typed `:name:` text are left as they are, as in Vencord. The
//! plugin is only the switch and its setting and reacts to no traffic; a change needs a client
//! restart.
//!
//! `[plugins.no_server_emojis]`, off by default.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub const PLUGIN_ID: &str = "no_server_emojis";

/// The setting's key, Vencord's.
pub const SHOWN: &str = "shownEmojis";

/// Which emoji the autocomplete keeps (`shownEmojis`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    /// Unicode emoji only: every server emoji is left out (Vencord's default).
    #[default]
    OnlyUnicode,
    /// Unicode emoji and the current server's own.
    CurrentServer,
    /// Everything, as Discord shows it.
    All,
}

impl Shown {
    /// The setting's value; anything unknown is the default, as Vencord's select falls back.
    #[must_use]
    pub fn parse(value: Option<&str>) -> Shown {
        match value {
            Some("currentServer") => Shown::CurrentServer,
            Some("all") => Shown::All,
            _ => Shown::OnlyUnicode,
        }
    }

    /// The setting's value as Vencord writes it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Shown::OnlyUnicode => "onlyUnicode",
            Shown::CurrentServer => "currentServer",
            Shown::All => "all",
        }
    }

    /// Vencord's `shouldSkip`: whether an emoji of `emoji_guild` (`None` for a Unicode emoji)
    /// is left out in a channel of `channel_guild` (`None` in a DM).
    #[must_use]
    pub fn skips(self, emoji_guild: Option<u64>, channel_guild: Option<u64>) -> bool {
        let Some(guild) = emoji_guild else {
            return false;
        };
        match self {
            Shown::OnlyUnicode => true,
            Shown::CurrentServer => channel_guild != Some(guild),
            Shown::All => false,
        }
    }
}

pub struct NoServerEmojis {
    manifest: Manifest,
}

impl NoServerEmojis {
    pub fn new() -> NoServerEmojis {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "NoServerEmojis",
            env!("CARGO_PKG_VERSION"),
            "Server emoji are left out of the emoji autocomplete",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["UlyssesZhan".into()];
        m.vencord = Some("NoServerEmojis".into());
        NoServerEmojis { manifest: m }
    }
}

impl Default for NoServerEmojis {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NoServerEmojis {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The loader's hook does the work; nothing in the traffic changes.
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
    fn the_setting_reads_vencords_values() {
        for shown in [Shown::OnlyUnicode, Shown::CurrentServer, Shown::All] {
            assert_eq!(Shown::parse(Some(shown.as_str())), shown);
        }
        assert_eq!(Shown::parse(None), Shown::OnlyUnicode);
        assert_eq!(Shown::parse(Some("everything")), Shown::OnlyUnicode);
    }

    #[test]
    fn unicode_emoji_are_always_kept() {
        for shown in [Shown::OnlyUnicode, Shown::CurrentServer, Shown::All] {
            assert!(!shown.skips(None, Some(1)));
            assert!(!shown.skips(None, None));
        }
    }

    #[test]
    fn only_unicode_skips_every_server_emoji() {
        assert!(Shown::OnlyUnicode.skips(Some(1), Some(1)));
        assert!(Shown::OnlyUnicode.skips(Some(2), None));
    }

    #[test]
    fn current_server_keeps_only_the_channels_own() {
        assert!(!Shown::CurrentServer.skips(Some(1), Some(1)));
        assert!(Shown::CurrentServer.skips(Some(2), Some(1)));
        // A DM has no server, so every server emoji goes, as Vencord's `null` guild.
        assert!(Shown::CurrentServer.skips(Some(1), None));
    }

    #[test]
    fn all_keeps_everything() {
        assert!(!Shown::All.skips(Some(1), Some(2)));
        assert!(!Shown::All.skips(Some(1), None));
    }

    #[test]
    fn the_plugin_takes_no_traffic() {
        let plugin = NoServerEmojis::new();
        assert_eq!(plugin.manifest().id, PLUGIN_ID);
        assert!(!plugin.wants(&EventKind::RestRequest {
            method: "POST",
            route: "/channels/1/messages"
        }));
    }
}
