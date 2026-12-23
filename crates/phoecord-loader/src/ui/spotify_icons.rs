//! The icons of the SpotifyControls card's buttons. The client has none for a previous or a next
//! track (its `SkipBackward` and `SkipForward` say "10", for seconds), nor for shuffle and repeat,
//! so the card draws Vencord's: `src/plugins/spotifyControls/PlayerComponent.tsx`, (c) Vendicated
//! and contributors, GPL-3.0-or-later, from Google's Material Icons (Apache-2.0).
//!
//! Each is a white picture of 96 pixels a side for a 24 pixel icon, given its colour here and
//! handed to the client's image element over loopback ([`crate::theme::serve::serve_icons`]).

use image::{ImageFormat, RgbaImage};
use std::io::Cursor;
use std::sync::OnceLock;

/// An icon's name and its white picture.
const MASKS: [(&str, &[u8]); 7] = [
    (
        "shuffle",
        include_bytes!("../../assets/spotify/shuffle.png"),
    ),
    (
        "previous",
        include_bytes!("../../assets/spotify/previous.png"),
    ),
    ("toggle", include_bytes!("../../assets/spotify/pause.png")),
    ("play", include_bytes!("../../assets/spotify/play.png")),
    ("next", include_bytes!("../../assets/spotify/next.png")),
    ("repeat", include_bytes!("../../assets/spotify/repeat.png")),
    ("single", include_bytes!("../../assets/spotify/single.png")),
];

/// What the icons' URLs begin with; `None` when they could not be served.
static SERVED: OnceLock<Option<String>> = OnceLock::new();

/// Starts serving the icons, once. Without it the card draws the client's nearest ones.
pub fn start() -> Result<(), String> {
    let mut failed = None;
    SERVED.get_or_init(|| {
        crate::theme::serve::serve_icons(picture)
            .map_err(|e| failed = Some(e.to_string()))
            .ok()
    });
    failed.map_or(Ok(()), Err)
}

/// Where the client loads `name`'s icon in `color` (`0xRRGGBB`) from.
pub fn url(name: &str, color: u32) -> Option<String> {
    let base = SERVED.get()?.as_ref()?;
    Some(format!("{base}{name}-{:06x}.png", color & 0xff_ff_ff))
}

/// The PNG of a file name of [`url`]'s: the mask in that colour.
fn picture(file: &str) -> Option<Vec<u8>> {
    let (name, color) = file.strip_suffix(".png")?.split_once('-')?;
    if color.len() != 6 || !color.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(color, 16).ok()?.to_be_bytes();
    let (_, mask) = MASKS.iter().find(|(own, _)| *own == name)?;
    let mut icon: RgbaImage = image::load_from_memory_with_format(mask, ImageFormat::Png)
        .ok()?
        .to_rgba8();
    for pixel in icon.pixels_mut() {
        pixel.0 = [r, g, b, pixel.0[3]];
    }
    let mut png = Cursor::new(Vec::new());
    icon.write_to(&mut png, ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_button_has_an_icon_in_the_asked_colour() {
        let buttons = crate::hooks::spotify_player::BUTTONS.map(|button| button.0);
        for action in buttons.into_iter().chain(["play", "single"]) {
            let png = picture(&format!("{action}-abacb2.png")).expect(action);
            let icon = image::load_from_memory(&png).unwrap().to_rgba8();
            assert_eq!(icon.dimensions(), (96, 96), "{action}");
            assert!(icon.pixels().all(|p| p.0[..3] == [0xab, 0xac, 0xb2]));
            assert!(icon.pixels().any(|p| p.0[3] == 255), "{action}");
            assert_eq!(icon.get_pixel(0, 0).0[3], 0, "{action}");
        }
    }

    #[test]
    fn other_names_and_colours_make_nothing() {
        for file in [
            "",
            "next",
            "next.png",
            "next-abacb2",
            "next-abacb.png",
            "next-+bacb2.png",
            "other-abacb2.png",
            "../next-abacb2.png",
        ] {
            assert!(picture(file).is_none(), "{file}");
        }
    }
}
