//! The keys of PhoeCord's strings for what the plugins' models hand a UI (task 2.4.9): platforms,
//! pictures, permissions and FakeNitro's notices. The models say what there is; these name it, in
//! the bundle of `phoecord-i18n` (`main.ftl`, en and ru).

use phoecord_plugins::platform_indicators::{Platform, Status};
use phoecord_plugins::view_icons::Kind;

/// The notice on a link drawn as an emoji (`fake_nitro_view`).
pub const FAKE_EMOJI_NOTICE: &str = "phoenix-fake-nitro-emoji";
/// The notice on a link drawn as a sticker.
pub const FAKE_STICKER_NOTICE: &str = "phoenix-fake-nitro-sticker";

/// A platform's name, an indicator's tooltip.
pub fn platform(platform: Platform) -> &'static str {
    match platform {
        Platform::Desktop => "phoenix-profile-platform-desktop",
        Platform::Mobile => "phoenix-profile-platform-mobile",
        Platform::Web => "phoenix-profile-platform-web",
        Platform::Embedded => "phoenix-profile-platform-embedded",
        Platform::Vr => "phoenix-profile-platform-vr",
    }
}

pub fn status(status: Status) -> &'static str {
    match status {
        Status::Online => "phoenix-profile-status-online",
        Status::Idle => "phoenix-profile-status-idle",
        Status::DoNotDisturb => "phoenix-profile-status-dnd",
    }
}

/// The button or menu entry that opens a picture.
pub fn picture(kind: Kind) -> &'static str {
    match kind {
        Kind::Avatar => "phoenix-profile-view-avatar",
        Kind::ServerAvatar => "phoenix-profile-view-server-avatar",
        Kind::Decoration => "phoenix-profile-view-decoration",
        Kind::Banner => "phoenix-profile-view-banner",
        Kind::ServerBanner => "phoenix-profile-view-server-banner",
        Kind::ServerIcon | Kind::GroupIcon => "phoenix-view-icon",
    }
}

/// A permission's name (`phoenix-permission-view-channel`); a bit newer than the plugin's table
/// has `phoenix-permission-unknown`, which takes `{ $bit }`.
pub fn permission(bit: u8) -> String {
    match phoecord_plugins::permissions_viewer::permission_id(bit) {
        Some(id) => format!(
            "phoenix-permission-{}",
            id.to_ascii_lowercase().replace('_', "-")
        ),
        None => "phoenix-permission-unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_i18n::Localizer;

    #[test]
    fn every_label_exists_in_both_languages() {
        let mut keys: Vec<String> = vec![
            FAKE_EMOJI_NOTICE.into(),
            FAKE_STICKER_NOTICE.into(),
            permission(63),
        ];
        keys.extend(Platform::ALL.map(|p| platform(p).to_string()));
        keys.extend(
            [Status::Online, Status::Idle, Status::DoNotDisturb].map(|s| status(s).to_string()),
        );
        keys.extend(
            [
                Kind::Avatar,
                Kind::ServerAvatar,
                Kind::Decoration,
                Kind::Banner,
                Kind::ServerBanner,
                Kind::ServerIcon,
                Kind::GroupIcon,
            ]
            .map(|k| picture(k).to_string()),
        );
        keys.extend(phoecord_plugins::permissions_viewer::known_bits().map(permission));
        for lang in ["en", "ru"] {
            let tr = Localizer::new(lang);
            for key in &keys {
                if key != "phoenix-permission-unknown" {
                    assert!(tr.try_t(key).is_some(), "{lang}: {key} missing");
                }
            }
        }
        assert_eq!(permission(10), "phoenix-permission-view-channel");
    }
}
