//! FakeNitro's client themes (P.95): the colour theme picked without Nitro stays on this computer.
//!
//! Phoenix unlocks its theme editor by the account's Nitro tier, which `fake_nitro` already tells
//! it. The choice itself is part of the account's settings, and Discord keeps a Nitro theme only
//! for an account with Nitro. So, as Vencord's FakeNitro does (`handleProtoChange`,
//! `handleGradientThemeSelect`), the theme never goes to the account: it is taken out of the
//! settings upload, remembered here, and put back into the settings the client reads (the REST
//! answers, `READY` and `USER_SETTINGS_PROTO_UPDATE`).
//!
//! The settings are Discord's `PreloadedUserSettings` protobuf (`/users/@me/settings-proto/1`,
//! base64). Only `appearance` (field 13) is read, and in it `client_theme_settings` (field 3), kept
//! as opaque bytes. Field numbers as published in dolfies/discord-protos (MIT). Everything else is
//! copied byte for byte, and settings that do not parse are left as they are.

use crate::volume_booster::{base64, proto};
use phoecord_core::{Host, Val};

pub(crate) const ROUTE: &str = "/users/@me/settings-proto/1";
pub(crate) const UPDATE: &str = "USER_SETTINGS_PROTO_UPDATE";

/// `PreloadedUserSettings.appearance`.
const APPEARANCE: u64 = 13;
/// `AppearanceSettings.client_theme_settings`.
const CLIENT_THEME: u64 = 3;
/// The remembered themes: user id to base64 `ClientThemeSettings`.
const KV_THEMES: &str = "client_themes";

/// The message `number` of `buf` (repeats joined, which is how protobuf merges them) and the rest.
/// `None` if `buf` does not parse.
fn take(buf: &[u8], number: u64) -> Option<(Option<Vec<u8>>, Vec<u8>)> {
    let mut found: Option<Vec<u8>> = None;
    let mut rest = Vec::with_capacity(buf.len());
    for field in proto::fields(buf)? {
        if field.number == number && field.wire == proto::LEN {
            found.get_or_insert_default().extend_from_slice(field.data);
        } else {
            rest.extend_from_slice(field.raw);
        }
    }
    Some((found, rest))
}

/// What an upload says about the theme.
#[derive(Debug, PartialEq)]
enum Upload {
    /// It does not carry the appearance settings.
    Silent,
    /// The appearance without a client theme: a plain theme was picked.
    Plain,
    /// The client theme, and the settings without it.
    Themed { theme: Vec<u8>, settings: Vec<u8> },
}

fn read_upload(settings: &[u8]) -> Option<Upload> {
    let (Some(appearance), mut out) = take(settings, APPEARANCE)? else {
        return Some(Upload::Silent);
    };
    let (theme, appearance) = take(&appearance, CLIENT_THEME)?;
    Some(match theme {
        Some(theme) if !theme.is_empty() => {
            proto::put_message(&mut out, APPEARANCE, &appearance);
            Upload::Themed {
                theme,
                settings: out,
            }
        }
        _ => Upload::Plain,
    })
}

/// `settings` with the client theme `theme`. `partial` settings without the appearance stay as
/// they are: they say nothing about it.
fn with_theme(settings: &[u8], theme: &[u8], partial: bool) -> Option<Vec<u8>> {
    let (appearance, mut out) = take(settings, APPEARANCE)?;
    if appearance.is_none() && partial {
        return Some(settings.to_vec());
    }
    let (old, mut appearance) = take(&appearance.unwrap_or_default(), CLIENT_THEME)?;
    if old.as_deref() == Some(theme) {
        return Some(settings.to_vec());
    }
    proto::put_message(&mut appearance, CLIENT_THEME, theme);
    proto::put_message(&mut out, APPEARANCE, &appearance);
    Some(out)
}

/// The theme remembered for `user`; before the account is known, the only one there is.
fn remembered(host: &dyn Host, user: Option<u64>) -> Option<Vec<u8>> {
    let themes = host.kv_get(KV_THEMES)?;
    let theme = match (user, &themes) {
        (Some(id), _) => themes.get(&id.to_string())?,
        (None, Val::Map(entries)) if entries.len() == 1 => &entries[0].1,
        _ => return None,
    };
    base64::decode(theme.as_str()?).filter(|t| !t.is_empty())
}

/// Remembers `theme` for `user`, or forgets it.
fn remember(host: &mut dyn Host, user: u64, theme: Option<&[u8]>) {
    let mut themes = host
        .kv_get(KV_THEMES)
        .filter(|v| matches!(v, Val::Map(_)))
        .unwrap_or_else(Val::map);
    let key = user.to_string();
    match theme {
        Some(theme) => themes.set(&key, Val::Str(base64::encode(theme))),
        None if themes.get(&key).is_some() => {
            themes.remove(&key);
        }
        None => return,
    }
    host.kv_set(KV_THEMES, themes);
}

/// To the account: takes the client theme out of the base64 settings in `value` and remembers it.
/// Returns whether `value` changed.
pub(crate) fn keep_here(host: &mut dyn Host, user: u64, value: &mut Val) -> bool {
    let upload = value
        .as_str()
        .and_then(base64::decode)
        .and_then(|settings| read_upload(&settings));
    match upload {
        Some(Upload::Themed { theme, settings }) => {
            remember(host, user, Some(&theme));
            *value = Val::Str(base64::encode(&settings));
            true
        }
        Some(Upload::Plain) => {
            remember(host, user, None);
            false
        }
        Some(Upload::Silent) | None => false,
    }
}

/// From the account: puts the remembered client theme into the base64 settings in `value`.
/// Returns whether `value` changed.
pub(crate) fn put_back(host: &dyn Host, user: Option<u64>, value: &mut Val, partial: bool) -> bool {
    let Some(theme) = remembered(host, user) else {
        return false;
    };
    let Some(settings) = value.as_str().and_then(base64::decode) else {
        return false;
    };
    match with_theme(&settings, &theme, partial) {
        Some(new) if new != settings => {
            *value = Val::Str(base64::encode(&new));
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ClientThemeSettings { background_gradient_preset_id: 7 }`.
    const THEME: &[u8] = &[0x12, 0x02, 0x08, 0x07];
    /// `versions { client_version: 5 }`, before the appearance.
    const BEFORE: &[u8] = &[0x0A, 0x02, 0x08, 0x05];
    /// An unknown field, 999, after it.
    const AFTER: &[u8] = &[0xB8, 0x3E, 0x01];

    fn message(number: u64, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        proto::put_message(&mut out, number, data);
        out
    }

    /// `AppearanceSettings { theme: DARK, client_theme_settings, developer_mode: true }`.
    fn appearance(theme: Option<&[u8]>) -> Vec<u8> {
        let mut a = vec![0x08, 0x01];
        if let Some(theme) = theme {
            a.extend(message(CLIENT_THEME, theme));
        }
        a.extend([0x10, 0x01]);
        a
    }

    fn settings(appearance: Option<Vec<u8>>) -> Vec<u8> {
        let mut s = BEFORE.to_vec();
        if let Some(a) = appearance {
            s.extend(message(APPEARANCE, &a));
        }
        s.extend(AFTER);
        s
    }

    fn theme_of(settings: &[u8]) -> Option<Vec<u8>> {
        let (appearance, _) = take(settings, APPEARANCE).unwrap();
        take(&appearance?, CLIENT_THEME).unwrap().0
    }

    #[test]
    fn an_upload_gives_its_theme_and_keeps_the_rest() {
        let Some(Upload::Themed { theme, settings: s }) =
            read_upload(&settings(Some(appearance(Some(THEME)))))
        else {
            panic!("no theme");
        };
        assert_eq!(theme, THEME);
        let (a, rest) = take(&s, APPEARANCE).unwrap();
        assert_eq!(a.unwrap(), appearance(None));
        assert_eq!(rest, [BEFORE, AFTER].concat());
    }

    #[test]
    fn an_upload_without_a_theme_is_told_from_one_without_the_appearance() {
        assert_eq!(read_upload(&settings(None)), Some(Upload::Silent));
        let plain = settings(Some(appearance(None)));
        assert_eq!(read_upload(&plain), Some(Upload::Plain));
        // Clearing the theme may leave the message there, empty.
        let cleared = settings(Some(appearance(Some(&[]))));
        assert_eq!(read_upload(&cleared), Some(Upload::Plain));
    }

    #[test]
    fn the_theme_goes_back_in() {
        for have in [None, Some(appearance(None)), Some(appearance(Some(&[])))] {
            let new = with_theme(&settings(have), THEME, false).unwrap();
            assert_eq!(theme_of(&new).as_deref(), Some(THEME));
        }
        // Another one is replaced, not merged with.
        let other = settings(Some(appearance(Some(&[0x12, 0x02, 0x08, 0x09]))));
        let new = with_theme(&other, THEME, false).unwrap();
        assert_eq!(theme_of(&new).as_deref(), Some(THEME));
        // The same one leaves the bytes alone.
        let same = settings(Some(appearance(Some(THEME))));
        assert_eq!(with_theme(&same, THEME, false), Some(same));
    }

    #[test]
    fn a_partial_update_about_something_else_is_left_alone() {
        let s = settings(None);
        assert_eq!(with_theme(&s, THEME, true), Some(s));
        let s = settings(Some(appearance(None)));
        let new = with_theme(&s, THEME, true).unwrap();
        assert_eq!(theme_of(&new).as_deref(), Some(THEME));
    }

    #[test]
    fn settings_that_do_not_parse_are_refused() {
        let cut = [0x6A, 0x20, 0x08];
        assert_eq!(read_upload(&cut), None);
        assert_eq!(with_theme(&cut, THEME, false), None);
    }
}
