//! UnlockedAvatarZoom (P.56, Vencord: UnlockedAvatarZoom, by nakoyasha, GPL-3.0-or-later), the
//! pure parts: a higher maximum for the avatar crop window's zoom slider.
//!
//! Phoenix builds the slider with its generic range constructor (`xmm1` = min, `xmm2` = max,
//! `xmm3` = value), loading `1.0` and `2.0` from shared literals just before the call
//! ([`crate::found::AvatarCropZoom`]). The literal `2.0` is used by many other places, so it is
//! never changed: as for VolumeBooster ([`crate::ui::voice`]), the hook (`hooks::volume`) points
//! the `movss xmm2` at a value of PhoeCord's own.
//!
//! ```toml
//! [plugins.unlocked_avatar_zoom]
//! enabled = true
//! zoomMultiplier = 4   # 2 to 16: the slider's highest zoom
//! ```
//!
//! Since Canary 2.0.101584 the slider's state is built apart, and its range is one immediate,
//! `mov r64, 0x40000000_3F800000` (`1.0` low, `2.0` high), stored into both fields at once.
//! There the maximum's half of the immediate itself is rewritten ([`packed_max`]): it belongs to
//! that one instruction, so nothing else changes with it.
//!
//! **Not checked live.** Found from probe v6's bytes (buslan, 2026-12-09, phoecord-recon
//! `re-2-3-18-viewer-2498-2026-12-08.md` §7); whether the crop clamps the zoom again further down
//! (the picture uploaded) is not established.

use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = "unlocked_avatar_zoom";
/// The setting Vencord calls the same.
pub const SETTING: &str = "zoomMultiplier";
/// The slider's own minimum and maximum on Phoenix 0.1.0.2498.
pub const NATIVE_MIN: f32 = 1.0;
pub const NATIVE_MAX: f32 = 2.0;
/// Vencord's default and range (`makeRange(2, 16)`).
pub const DEFAULT_ZOOM: f64 = 4.0;
pub const MAX_ZOOM: f64 = 16.0;

/// `movss xmm1, [rip+disp32]`: the minimum's load, right before the maximum's.
pub const MIN_LOAD: [u8; 4] = [0xF3, 0x0F, 0x10, 0x0D];
/// `movss xmm2, [rip+disp32]`: the maximum's load, the one patched.
pub const MAX_LOAD: [u8; 4] = [0xF3, 0x0F, 0x10, 0x15];

/// `mov r64, imm64`'s length: a REX.W prefix, `B8+r` and the immediate.
pub const PACKED_LEN: usize = 10;
/// Where the maximum's half (`2.0`) of the packed range starts in that instruction.
pub const PACKED_MAX_OFFSET: usize = 6;
/// The packed range, `1.0` in the low half and `2.0` in the high half.
pub const PACKED_RANGE: u64 = (NATIVE_MAX.to_bits() as u64) << 32 | NATIVE_MIN.to_bits() as u64;

/// Whether `code` is `mov r64, PACKED_RANGE` (`48 B8+r` or `49 B8+r`, then the immediate).
pub fn packed_max(code: [u8; PACKED_LEN]) -> bool {
    matches!(code[0], 0x48 | 0x49)
        && (0xB8..=0xBF).contains(&code[1])
        && code[2..]
            .iter()
            .rev()
            .fold(0u64, |acc, &b| acc << 8 | u64::from(b))
            == PACKED_RANGE
}

/// The highest zoom the user asked for: `None` unless the plugin is on and it would be above the
/// client's own.
pub fn max_zoom(cfg: &Config) -> Option<f32> {
    if !cfg.is_enabled(ID) {
        return None;
    }
    let zoom = cfg
        .plugins
        .get(ID)
        .and_then(|t| t.get(SETTING))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .filter(|z| z.is_finite())
        .unwrap_or(DEFAULT_ZOOM)
        .clamp(f64::from(NATIVE_MAX), MAX_ZOOM) as f32;
    (zoom > NATIVE_MAX).then_some(zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(zoom: Option<&str>, enabled: bool) -> Config {
        let mut text = format!("[plugins.unlocked_avatar_zoom]\nenabled = {enabled}\n");
        if let Some(z) = zoom {
            text.push_str(&format!("zoomMultiplier = {z}\n"));
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, text).unwrap();
        Config::load(&file).unwrap()
    }

    #[test]
    fn the_packed_range_of_canary_is_recognised() {
        // `mov rax, 0x400000003F800000` (Canary 2.0.101917, 0x14e596b36).
        let rax = [0x48, 0xB8, 0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x00, 0x40];
        assert!(packed_max(rax));
        assert_eq!(
            rax[PACKED_MAX_OFFSET..],
            NATIVE_MAX.to_le_bytes(),
            "the maximum's half"
        );
        // `mov r9, …` takes REX.WB.
        let mut r9 = rax;
        r9[0] = 0x49;
        r9[1] = 0xB9;
        assert!(packed_max(r9));
        // Another range, or `mov r32, imm32` followed by other bytes.
        let mut other = rax;
        other[9] = 0x41;
        assert!(!packed_max(other));
        let mut narrow = rax;
        narrow[0] = 0x40;
        assert!(!packed_max(narrow));
    }

    #[test]
    fn off_until_enabled_then_vencords_default() {
        assert_eq!(max_zoom(&Config::default()), None);
        assert_eq!(max_zoom(&config(Some("8"), false)), None);
        assert_eq!(max_zoom(&config(None, true)), Some(4.0));
    }

    #[test]
    fn the_zoom_is_bounded_like_vencords_slider() {
        assert_eq!(max_zoom(&config(Some("8"), true)), Some(8.0));
        assert_eq!(max_zoom(&config(Some("2.5"), true)), Some(2.5));
        assert_eq!(max_zoom(&config(Some("100"), true)), Some(16.0));
        // Nothing to lift.
        assert_eq!(max_zoom(&config(Some("2"), true)), None);
        assert_eq!(max_zoom(&config(Some("-3"), true)), None);
        // Not a number: the default.
        assert_eq!(max_zoom(&config(Some("\"far\""), true)), Some(4.0));
        assert_eq!(max_zoom(&config(Some("nan"), true)), Some(4.0));
    }
}
