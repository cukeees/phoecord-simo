//! Which plugin menu entries a context menu draws for its target (a per-target predicate on top
//! of the entries a plugin declares in [`phoecord_core::Manifest::menu`]).
//!
//! A plugin declares an entry once, for every message or channel; the loader asks [`applies`]
//! when it builds the menu and leaves out the entries that do not apply, as Vencord's patches
//! only add them where they fit:
//!
//! * VoiceDownload's "Download voice message": voice messages only;
//! * MessageLogger's "Remove Deleted Message": messages it kept after their deletion; its
//!   "Clear Message Logs": messages it kept something of (an edit, a deletion), as the reference mod's
//!   `action_visible` has them;
//! * VoiceChatUtilities' "Voice Tools" and VoiceChannelLog's entry: voice and stage channels;
//! * StatusPresets' "Status presets…": your own user menu, of any account signed in here;
//! * ViewIcons' "View Server Avatar" and "View Avatar Decoration": users who have one;
//! * MessageLogger's "Clear Deleted Messages": users it kept a deleted message of in the channel;
//! * any entry that declares a condition ([`MenuEntry::when`](phoecord_core::MenuEntry), a
//!   [`MenuWhen`]): "Silent Delete" on your own messages, "Image File Names" on messages with an
//!   image, and so on. Those are decided from the flags PhoeCord keeps of every message it saw
//!   ([`phoecord_core::message_facts`]).
//!
//! The data is in the plugins' statics, so it is read in the process that runs the plugins:
//! the engine of an in-process launch, or the proxy. On the proxy transport the proxy pushes the
//! data itself to the loader ahead of time, as the sets of [`Kind`] ([`snapshot`], and a new one
//! after each [`changed`]), so that the loader decides from its own copy ([`answer_from`]) with no
//! round trip and the first frame of a menu is already right. An older proxy that pushes nothing
//! is asked per target over the pipe with [`code`] and [`answer`]. An entry nothing here knows is
//! always drawn.

use crate::{
    message_logger, status_presets, view_icons, voice_channel_log, voice_chat_utilities,
    voice_download,
};
use phoecord_core::MenuWhen;
use phoecord_core::message_facts::{self, bit};
use std::time::Duration;

/// One set of ids the menu gate decides from, as the proxy pushes it to the loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Voice messages seen (VoiceDownload): "Download voice message" is drawn on these.
    VoiceMessages = 1,
    /// Messages MessageLogger kept something of: its history entries are drawn on these.
    LoggedMessages = 2,
    /// Channels known not to be voice or stage channels: "Voice Tools" is left out on these (a
    /// channel never seen keeps it, as [`voice_chat_utilities::is_voice_channel`] says).
    NonVoiceChannels = 3,
    /// Messages you wrote ([`MenuWhen::OwnMessage`]).
    OwnMessages = 4,
    /// Messages with attachments ([`MenuWhen::HasAttachments`]).
    WithAttachments = 5,
    /// Messages with an image ([`MenuWhen::HasImages`]).
    WithImages = 6,
    /// Messages with a video ([`MenuWhen::HasVideos`]).
    WithVideos = 7,
    /// Messages with a text file ([`MenuWhen::HasTextFiles`]).
    WithTextFiles = 8,
    /// Messages with a custom emoji ([`MenuWhen::HasCustomEmoji`]).
    WithEmoji = 9,
    /// Messages with attachments, embeds, stickers or components ([`MenuWhen::HasMedia`]).
    WithMedia = 10,
    /// Messages MessageLogger kept after their deletion: "Remove Deleted Message" is drawn on
    /// these. A loader that does not know this kind leaves it out of its copy and asks per target.
    DeletedMessages = 11,
    /// This client's own accounts ([`message_facts::note_account`]): "Status presets…" is drawn on these users.
    OwnAccounts = 12,
    /// Messages with a PDF ([`MenuWhen::HasPdfs`]).
    WithPdfs = 13,
    /// Members with an avatar of their own in a server ([`pair`] of the user and the server):
    /// "View Server Avatar" is drawn on these.
    ServerAvatars = 14,
    /// Users with an avatar decoration: "View Avatar Decoration" is drawn on these.
    Decorations = 15,
    /// Users MessageLogger kept a deleted message of ([`pair`] of the user and the channel, and of
    /// the user and 0 for any channel): "Clear Deleted Messages" is drawn on these.
    DeletedFrom = 16,
}

/// Two ids as the one number a set holds.
pub fn pair(a: u64, b: u64) -> u64 {
    a.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(31) ^ b
}

/// What the set of a user menu's entry holds for this user, server and channel; `None` for an
/// entry that is drawn for every user.
pub fn user_target(
    plugin: &str,
    entry: &str,
    user: u64,
    guild: Option<u64>,
    channel: Option<u64>,
) -> Option<u64> {
    match code(plugin, entry)? {
        6 => Some(pair(user, guild.unwrap_or(0))),
        8 => Some(pair(user, channel.unwrap_or(0))),
        _ => Some(user),
    }
}

/// The first [`code`] of a condition: the code of [`Kind`] `k` (4 and up) is `k + 12`.
const WHEN_CODE: u8 = 12;

impl Kind {
    pub const ALL: [Kind; 16] = [
        Kind::VoiceMessages,
        Kind::LoggedMessages,
        Kind::NonVoiceChannels,
        Kind::OwnMessages,
        Kind::WithAttachments,
        Kind::WithImages,
        Kind::WithVideos,
        Kind::WithTextFiles,
        Kind::WithEmoji,
        Kind::WithMedia,
        Kind::DeletedMessages,
        Kind::OwnAccounts,
        Kind::WithPdfs,
        Kind::ServerAvatars,
        Kind::Decorations,
        Kind::DeletedFrom,
    ];

    /// The kind of message flag this is, `None` for the sets that are not of messages' flags.
    pub fn flag(self) -> Option<u16> {
        Some(match self {
            Kind::OwnMessages => bit::OWN,
            Kind::WithAttachments => bit::ATTACHMENTS,
            Kind::WithImages => bit::IMAGES,
            Kind::WithVideos => bit::VIDEOS,
            Kind::WithTextFiles => bit::TEXT_FILES,
            Kind::WithEmoji => bit::EMOJI,
            Kind::WithMedia => bit::MEDIA,
            Kind::WithPdfs => bit::PDFS,
            _ => return None,
        })
    }

    /// The set a condition is decided by; `None` for [`MenuWhen::Always`].
    pub fn of_when(when: MenuWhen) -> Option<Kind> {
        let flag = message_facts::bit_of(when)?;
        Kind::ALL.into_iter().find(|k| k.flag() == Some(flag))
    }

    /// The kind of its number on the pipe.
    pub fn from_u8(n: u8) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| *k as u8 == n)
    }

    /// The entry of [`code`] `code` is decided by this kind.
    pub fn of_code(code: u8) -> Option<Kind> {
        match code {
            1 => Some(Kind::VoiceMessages),
            2 => Some(Kind::DeletedMessages),
            3 => Some(Kind::LoggedMessages),
            4 => Some(Kind::NonVoiceChannels),
            5 => Some(Kind::OwnAccounts),
            6 => Some(Kind::ServerAvatars),
            7 => Some(Kind::Decorations),
            8 => Some(Kind::DeletedFrom),
            c if c > WHEN_CODE => Kind::from_u8(c - WHEN_CODE).filter(|k| k.flag().is_some()),
            _ => None,
        }
    }

    /// The most ids the loader keeps of this kind (the oldest go first). The proxy keeps fewer of
    /// the messages (4096 voice messages, MessageLogger's `cache_size`); channels are all of the
    /// account's servers.
    pub fn cap(self) -> usize {
        match self {
            Kind::VoiceMessages => 8_192,
            Kind::LoggedMessages | Kind::DeletedMessages => 20_000,
            Kind::ServerAvatars | Kind::Decorations => 20_000,
            Kind::DeletedFrom => 40_000,
            Kind::NonVoiceChannels => 50_000,
            Kind::OwnAccounts => 64,
            _ => message_facts::KEPT,
        }
    }
}

/// The ids of `kind` this process knows now.
pub fn snapshot(kind: Kind) -> Vec<u64> {
    match kind {
        Kind::VoiceMessages => voice_download::shared_voice().ids(),
        Kind::LoggedMessages => message_logger::shared_marks().ids(),
        Kind::DeletedMessages => message_logger::shared_marks().deleted_ids(),
        Kind::NonVoiceChannels => voice_chat_utilities::non_voice_channels(),
        Kind::OwnAccounts => message_facts::accounts(),
        Kind::ServerAvatars => view_icons::shared_icons().server_avatars(),
        Kind::Decorations => view_icons::shared_icons().decorated(),
        Kind::DeletedFrom => message_logger::shared_marks().deleted_from(),
        other => other
            .flag()
            .map(|f| message_facts::shared().ids(f))
            .unwrap_or_default(),
    }
}

/// [`answer`] from the sets of [`Kind`]: `contains(kind, id)` says whether `id` is in that set.
/// The loader's copy of the sets answers so.
pub fn answer_from(code: u8, target: u64, contains: impl Fn(Kind, u64) -> bool) -> bool {
    match Kind::of_code(code) {
        Some(Kind::NonVoiceChannels) => !contains(Kind::NonVoiceChannels, target),
        Some(kind) => contains(kind, target),
        None => true,
    }
}

/// Says that a set of [`Kind`] may have changed: the proxy pushes the difference to the loader.
pub fn changed() {
    message_facts::changed_now();
}

/// The number of changes so far.
pub fn generation() -> u64 {
    message_facts::generation()
}

/// Waits up to `limit` for a change after generation `seen`; returns the generation then.
pub fn wait_changed(seen: u64, limit: Duration) -> u64 {
    message_facts::wait_changed(seen, limit)
}

/// `plugin`'s `entry` as the number the loader sends over its pipe; `None` for an entry that is
/// always drawn. This is the entries that decide for themselves ([`code_for`] adds the condition
/// an entry declares).
pub fn code(plugin: &str, entry: &str) -> Option<u8> {
    match (plugin, entry) {
        (voice_download::PLUGIN_ID, voice_download::MENU_DOWNLOAD) => Some(1),
        ("message_logger", message_logger::MENU_REMOVE_DELETED) => Some(2),
        ("message_logger", message_logger::MENU_CLEAR_LOGS) => Some(3),
        (voice_chat_utilities::PLUGIN_ID, voice_chat_utilities::MENU_TOOLS)
        | (voice_channel_log::PLUGIN_ID, voice_channel_log::MENU_LOG) => Some(4),
        (status_presets::ID, status_presets::MENU) => Some(5),
        (view_icons::PLUGIN_ID, view_icons::MENU_SERVER_AVATAR) => Some(6),
        (view_icons::PLUGIN_ID, view_icons::MENU_DECORATION) => Some(7),
        (message_logger::PLUGIN_ID, message_logger::MENU_CLEAR_DELETED) => Some(8),
        _ => None,
    }
}

/// [`code`], or else the code of the condition the entry declares; `None` for an entry that is
/// always drawn.
pub fn code_for(plugin: &str, entry: &str, when: MenuWhen) -> Option<u8> {
    code(plugin, entry).or_else(|| Kind::of_when(when).map(|k| k as u8 + WHEN_CODE))
}

/// Whether the entry of [`code`] `code` is drawn for the message or channel `target`.
pub fn answer(code: u8, target: u64) -> bool {
    match code {
        1 => voice_download::is_voice(target),
        2 => message_logger::shared_marks().is_deleted(target),
        3 => message_logger::shared_marks().get(target).is_some(),
        4 => voice_chat_utilities::is_voice_channel(target),
        5 => message_facts::is_account(target),
        6 => snapshot(Kind::ServerAvatars).contains(&target),
        7 => snapshot(Kind::Decorations).contains(&target),
        8 => snapshot(Kind::DeletedFrom).contains(&target),
        c => Kind::of_code(c)
            .and_then(Kind::flag)
            .is_none_or(|f| message_facts::shared().has(target, f)),
    }
}

/// [`answer`] for an entry by name that declares no condition.
pub fn applies(plugin: &str, entry: &str, target: u64) -> bool {
    applies_when(plugin, entry, MenuWhen::Always, target)
}

/// [`answer`] for an entry by name and the condition it declares.
pub fn applies_when(plugin: &str, entry: &str, when: MenuWhen, target: u64) -> bool {
    code_for(plugin, entry, when).is_none_or(|c| answer(c, target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_entries_are_always_drawn() {
        assert!(applies("view_raw", "view_raw", 1));
        assert_eq!(code("view_raw", "view_raw"), None);
    }

    #[test]
    fn each_gated_entry_has_a_code() {
        for (p, e) in [
            ("voice_download", "voice_download"),
            ("message_logger", "remove_deleted_message"),
            ("message_logger", "clear_message_logs"),
            ("voice_chat_utilities", "voice_tools"),
            ("status_presets", "status_presets"),
            ("voice_channel_log", "voice_channel_log"),
            ("view_icons", "view_server_avatar"),
            ("view_icons", "view_avatar_decoration"),
            ("message_logger", "clear_deleted_messages"),
        ] {
            assert!(code(p, e).is_some(), "{p}/{e}");
        }
    }

    #[test]
    fn status_presets_are_in_the_menus_of_your_own_accounts_only() {
        let (mine, second, friend) = (7_100_001, 7_100_002, 7_100_003);
        message_facts::note_account(mine);
        message_facts::note_account(second);
        let code = code("status_presets", "status_presets").unwrap();
        for (user, shown) in [(mine, true), (second, true), (friend, false)] {
            assert_eq!(answer(code, user), shown);
            let pushed = snapshot(Kind::OwnAccounts);
            assert_eq!(answer_from(code, user, |_, id| pushed.contains(&id)), shown);
        }
    }

    #[test]
    fn a_user_entry_is_told_by_the_user_and_where_the_menu_is() {
        let target = |plugin, entry, guild, channel| user_target(plugin, entry, 5, guild, channel);
        assert_eq!(
            target("view_icons", "view_server_avatar", Some(10), Some(20)),
            Some(pair(5, 10))
        );
        assert_eq!(
            target("view_icons", "view_avatar_decoration", Some(10), None),
            Some(5)
        );
        assert_eq!(
            target(
                "message_logger",
                "clear_deleted_messages",
                Some(10),
                Some(20)
            ),
            Some(pair(5, 20))
        );
        assert_eq!(
            target("message_logger", "clear_deleted_messages", None, None),
            Some(pair(5, 0))
        );
        assert_eq!(
            target("status_presets", "status_presets", None, None),
            Some(5)
        );
        assert_eq!(target("view_icons", "view_avatar", Some(10), None), None);
        assert_ne!(pair(5, 10), pair(10, 5));
        assert_ne!(pair(5, 10), pair(5, 11));
    }

    #[test]
    fn the_sets_decide_as_the_plugins_do() {
        let sets = |kind: Kind, id: u64| match kind {
            Kind::VoiceMessages => id == 10,
            Kind::LoggedMessages => id == 20 || id == 21,
            Kind::DeletedMessages => id == 21,
            Kind::NonVoiceChannels => id == 30,
            Kind::OwnMessages => id == 40,
            _ => false,
        };
        assert!(answer_from(1, 10, sets));
        assert!(!answer_from(1, 20, sets));
        assert!(
            !answer_from(2, 20, sets),
            "an edited message is not deleted"
        );
        assert!(answer_from(2, 21, sets));
        assert!(answer_from(3, 20, sets));
        assert!(answer_from(3, 21, sets));
        assert!(!answer_from(3, 10, sets));
        // Voice Tools: left out on a known text channel, kept on any other.
        assert!(!answer_from(4, 30, sets));
        assert!(answer_from(4, 31, sets));
        assert!(answer_from(99, 1, sets));
        // A condition: the set of its flag decides.
        let own = code_for("silent_delete", "silent_delete", MenuWhen::OwnMessage).unwrap();
        assert!(answer_from(own, 40, sets));
        assert!(!answer_from(own, 41, sets));
    }

    #[test]
    fn kinds_round_trip_their_numbers() {
        for k in Kind::ALL {
            assert_eq!(Kind::from_u8(k as u8), Some(k));
        }
        assert_eq!(Kind::from_u8(0), None);
        for code in 1..=8 {
            assert!(Kind::of_code(code).is_some());
        }
    }

    #[test]
    fn each_condition_has_a_set_a_code_and_a_flag() {
        assert_eq!(Kind::of_when(MenuWhen::Always), None);
        for when in MenuWhen::ALL.into_iter().filter(|w| *w != MenuWhen::Always) {
            let kind = Kind::of_when(when).unwrap_or_else(|| panic!("{when:?}"));
            let code = code_for("p", "e", when).unwrap();
            assert_eq!(Kind::of_code(code), Some(kind), "{when:?}");
            assert_eq!(kind.flag(), message_facts::bit_of(when));
        }
        assert_eq!(code_for("p", "e", MenuWhen::Always), None);
        // An entry that decides for itself keeps its own code whatever it declares.
        assert_eq!(
            code_for("voice_download", "voice_download", MenuWhen::OwnMessage),
            Some(1)
        );
        // Every kind has its own number.
        let mut seen: Vec<u8> = Kind::ALL.iter().map(|k| *k as u8).collect();
        seen.dedup();
        assert_eq!(seen.len(), Kind::ALL.len());
    }

    #[test]
    fn the_entries_that_fit_some_messages_declare_it() {
        use phoecord_core::Plugin;
        let when = |p: &dyn Plugin| p.manifest().menu[0].when;
        assert_eq!(
            when(&crate::silent_delete::SilentDelete::new()),
            MenuWhen::OwnMessage
        );
        assert_eq!(
            when(&crate::image_filename::ImageFilename::new()),
            MenuWhen::HasImages
        );
        assert_eq!(
            when(&crate::copy_file_contents::CopyFileContents::new()),
            MenuWhen::HasTextFiles
        );
        assert_eq!(
            when(&crate::pdf_preview::PdfPreview::new()),
            MenuWhen::HasPdfs
        );
        assert_eq!(
            when(&crate::hide_media::HideMedia::new()),
            MenuWhen::HasMedia
        );
        assert_eq!(
            when(&crate::picture_in_picture::PictureInPicture::new()),
            MenuWhen::HasVideos
        );
        assert_eq!(
            when(&crate::copy_emoji_markdown::CopyEmojiMarkdown::new()),
            MenuWhen::HasCustomEmoji
        );
        assert_eq!(
            when(&crate::expression_manager::ExpressionManager::new()),
            MenuWhen::HasCustomEmoji
        );
        assert_eq!(
            when(&crate::direct_file_download::DirectFileDownload::new()),
            MenuWhen::HasAttachments
        );
        // An entry that fits every message says nothing.
        assert_eq!(
            when(&crate::quick_mention::QuickMention::new()),
            MenuWhen::Always
        );
    }

    #[test]
    fn a_condition_is_decided_from_the_message_facts() {
        let id = 8_300_001u64;
        let other = id + 1;
        let m = |id: u64, extra: &str| {
            phoecord_core::Val::from_json(
                serde_json::from_str(&format!(r#"{{"id":"{id}","author":{{"id":"77"}}{extra}}}"#))
                    .unwrap(),
            )
        };
        message_facts::shared().see(&m(id, r#","attachments":[{"filename":"a.png"}]"#), Some(77));
        message_facts::shared().see(&m(other, r#","content":"hi""#), Some(78));
        let shown = |when, id| applies_when("p", "e", when, id);
        assert!(shown(MenuWhen::Always, other));
        assert!(shown(MenuWhen::OwnMessage, id));
        assert!(!shown(MenuWhen::OwnMessage, other));
        assert!(shown(MenuWhen::HasImages, id));
        assert!(!shown(MenuWhen::HasImages, other));
        assert!(!shown(MenuWhen::HasVideos, id));
        // A message never seen fits no condition but Always.
        assert!(!shown(MenuWhen::HasImages, 8_399_999));
        assert!(shown(MenuWhen::Always, 8_399_999));
        // The proxy pushes the set of a flag.
        assert!(snapshot(Kind::WithImages).contains(&id));
        assert!(!snapshot(Kind::WithImages).contains(&other));
    }

    #[test]
    fn a_change_wakes_the_waiter() {
        let seen = generation();
        let waiter = std::thread::spawn(move || wait_changed(seen, Duration::from_secs(10)));
        std::thread::sleep(Duration::from_millis(20));
        changed();
        assert_ne!(waiter.join().unwrap(), seen);
    }

    #[test]
    fn a_message_with_nothing_kept_has_no_history_entries() {
        assert!(!applies(
            "message_logger",
            "remove_deleted_message",
            777_001
        ));
        assert!(!applies("message_logger", "clear_message_logs", 777_001));
    }
}
