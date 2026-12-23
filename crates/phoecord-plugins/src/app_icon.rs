//! AppIcon: Phoenix's icon in a colour of your choice, or your own picture (not a Vencord plugin).
//!
//! No icon is shipped: `phoecord launch` (`phoecord-cli`'s `app_icon`, Windows) reads the icon out
//! of the client's own exe on this PC, recolours it here and writes `<data>/app-icon/<name>.ico`.
//! The "Discord Phoenix (PhoeCord)" shortcuts (Start menu, desktop, a pin on the taskbar) and the
//! running window (`phoecord_loader::taskbar`) then show that file. Discord's own files and
//! shortcuts are not touched, and with the plugin off the client's icon comes back.
//!
//! The plugin is only the switch and its settings and reacts to no traffic. This module also has
//! the picture work, free of any Windows call, so it is tested everywhere.
//!
//! Settings (`[plugins.app_icon]`, off by default): `color` (one of [`COLORS`] or `custom`),
//! `customColor` (`#RRGGBB`) and `picture` (the path of a PNG, JPEG, GIF or ICO file, used instead
//! of the colour). Read when Discord is started through PhoeCord: a change needs a client restart.

use image::imageops::FilterType;
use image::{ImageFormat, RgbaImage};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};

pub const PLUGIN_ID: &str = "app_icon";

/// The folder of the made icons, in PhoeCord's data folder.
pub const FOLDER: &str = "app-icon";
/// What was applied last, in [`FOLDER`].
const APPLIED: &str = "applied.json";

/// The value of `color` that takes `customColor`.
pub const CUSTOM: &str = "custom";

/// The colours of the `color` setting, in the order the settings tab shows them.
pub const COLORS: [(&str, [u8; 3]); 10] = [
    ("red", [0xED, 0x42, 0x45]),
    ("orange", [0xF0, 0x76, 0x2B]),
    ("yellow", [0xE0, 0xA1, 0x00]),
    ("green", [0x23, 0xA5, 0x5A]),
    ("teal", [0x1A, 0xBC, 0x9C]),
    ("sky", [0x1E, 0x9B, 0xF0]),
    ("purple", [0x9B, 0x59, 0xB6]),
    ("pink", [0xEB, 0x45, 0x9E]),
    ("grey", [0x6D, 0x6F, 0x78]),
    ("black", [0x11, 0x12, 0x14]),
];

/// The sizes a made icon holds: what the taskbar, the Start menu and the desktop ask for at the
/// usual display scales.
const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

/// The largest side of a picture that is read.
const MAX_SIDE: u32 = 8192;
/// The largest side of an image in an icon, and how many of an `.ico` file's are looked at: its
/// entries may all name the same bytes, so the file's size limits neither.
const MAX_ICON_SIDE: u32 = 1024;
const MAX_ICONS: usize = 64;

pub struct AppIcon {
    manifest: Manifest,
}

impl AppIcon {
    pub fn new() -> AppIcon {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "AppIcon",
            env!("CARGO_PKG_VERSION"),
            "Phoenix's icon in another colour, or your own picture",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["ElPistoleroDev".into()];
        AppIcon { manifest: m }
    }
}

impl Default for AppIcon {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for AppIcon {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// `phoecord launch` and the loader do the work; nothing in the traffic changes.
    fn wants(&self, _: &EventKind) -> bool {
        false
    }

    fn on_event(&self, _: &mut dyn Host, _: Event<'_>) -> Verdict {
        Verdict::Pass
    }
}

/// What the settings ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub color: [u8; 3],
    /// Used instead of the colour when it can be read.
    pub picture: Option<PathBuf>,
}

impl Wanted {
    /// Reads the settings through `get` (the text of a key). An unknown colour, or a
    /// `customColor` that is none, is the first of [`COLORS`].
    pub fn from_settings(get: impl Fn(&str) -> Option<String>) -> Wanted {
        let name = get("color").unwrap_or_default();
        let color = if name == CUSTOM {
            get("customColor").as_deref().and_then(parse_color)
        } else {
            COLORS.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
        };
        // Explorer's "Copy as path" puts the path in quotes.
        let picture = get("picture")
            .map(|p| p.trim().trim_matches('"').trim().to_string())
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        Wanted {
            color: color.unwrap_or(COLORS[0].1),
            picture,
        }
    }
}

/// `#RRGGBB` or `#RGB`, the `#` optional.
pub fn parse_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    match s.len() {
        6 => Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]),
        3 => Some([n >> 8, n >> 4, n].map(|d| (d & 0xF) as u8 * 17)),
        _ => None,
    }
}

/// What the last launch applied, so the next one knows what to change back, and the loader which
/// icon its window gets. `<data>/app-icon/applied.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Applied {
    /// A client's exe and the icon made for it.
    pub clients: BTreeMap<PathBuf, PathBuf>,
    /// A shortcut and the icon it was given.
    pub shortcuts: BTreeMap<PathBuf, PathBuf>,
}

impl Applied {
    /// Empty when there is no file or it cannot be read.
    pub fn load(data: &Path) -> Applied {
        std::fs::read(data.join(FOLDER).join(APPLIED))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, data: &Path) -> std::io::Result<()> {
        let dir = data.join(FOLDER);
        std::fs::create_dir_all(&dir)?;
        // Swapped in whole: a half-written list would leave the shortcuts with their icon for good.
        let part = dir.join("applied.part");
        std::fs::write(&part, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(part, dir.join(APPLIED))
    }

    /// The icon made for the client `exe` (Windows paths: the case does not matter).
    pub fn icon_of(&self, exe: &Path) -> Option<&Path> {
        let lower = |p: &Path| p.to_string_lossy().to_lowercase();
        let exe = lower(exe);
        self.clients
            .iter()
            .find(|(e, _)| lower(e) == exe)
            .map(|(_, icon)| icon.as_path())
    }
}

/// The client's icon (`images`, its sizes) in `color`, as an `.ico` file.
pub fn from_client(mut images: Vec<RgbaImage>, color: [u8; 3]) -> Result<Vec<u8>, String> {
    recolor(&mut images, color)?;
    let largest = images
        .iter()
        .max_by_key(|i| i.width())
        .ok_or("the client has no icon")?;
    let all: Vec<RgbaImage> = SIZES
        .iter()
        .map(|&s| {
            images
                .iter()
                .find(|i| i.dimensions() == (s, s))
                .cloned()
                .unwrap_or_else(|| resized(largest, s))
        })
        .collect();
    encode_ico(&all)
}

/// The user's own picture as an `.ico` file: its middle square, and round like the client's icon
/// unless it has see-through parts of its own.
pub fn from_picture(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let picture = decode_picture(bytes)?;
    let side = picture.width().min(picture.height());
    if side == 0 {
        return Err("the picture is empty".into());
    }
    let (x, y) = ((picture.width() - side) / 2, (picture.height() - side) / 2);
    let square = image::imageops::crop_imm(&picture, x, y, side, side).to_image();
    let mut large = resized(&square, 256);
    if large.pixels().all(|p| p.0[3] == 255) {
        round(&mut large);
    }
    let all: Vec<RgbaImage> = SIZES.iter().map(|&s| resized(&large, s)).collect();
    encode_ico(&all)
}

fn decode_picture(bytes: &[u8]) -> Result<RgbaImage, String> {
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return decode_ico(bytes)
            .max_by_key(RgbaImage::width)
            .ok_or_else(|| "no image in the .ico file can be read".into());
    }
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    decode(reader, MAX_SIDE).map_err(|e| e.to_string())
}

/// The image of `reader`; an error for one with a side over `max`.
fn decode(
    mut reader: image::ImageReader<Cursor<&[u8]>>,
    max: u32,
) -> image::ImageResult<RgbaImage> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max);
    limits.max_image_height = Some(max);
    reader.limits(limits);
    Ok(reader.decode()?.into_rgba8())
}

/// Changes the icon's one colour to `to`. Every pixel of it is a mix of white (the figure) and
/// that colour (the ground); the mix stays, so smooth edges stay smooth. On a very light ground the
/// figure is dark, as white could not be seen. An error when the images have no colour.
fn recolor(images: &mut [RgbaImage], to: [u8; 3]) -> Result<(), String> {
    let largest = images
        .iter()
        .max_by_key(|i| i.width())
        .ok_or("the client has no icon")?;
    let from = main_color(largest).ok_or("the client's icon has no colour to change")?;
    let axis = from.map(|c| 255.0 - f32::from(c));
    let length: f32 = axis.iter().map(|a| a * a).sum();
    let [r, g, b] = to.map(f32::from);
    let light = 0.299 * r + 0.587 * g + 0.114 * b > 200.0;
    let figure = if light { 30.0 } else { 255.0 };
    for p in images.iter_mut().flat_map(|i| i.pixels_mut()) {
        let along: f32 = (0..3).map(|c| (255.0 - f32::from(p.0[c])) * axis[c]).sum();
        // Above 1 for a pixel darker than the ground.
        let share = (along / length).clamp(0.0, 1.3);
        for (c, to) in to.into_iter().enumerate() {
            p.0[c] = (figure - share * (figure - f32::from(to)))
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    Ok(())
}

/// The middle value of each channel over the clearly coloured, solid pixels.
fn main_color(image: &RgbaImage) -> Option<[u8; 3]> {
    let colored: Vec<[u8; 3]> = image
        .pixels()
        .map(|p| p.0)
        .filter(|&[r, g, b, a]| a > 200 && r.max(g).max(b) - r.min(g).min(b) >= 60)
        .map(|[r, g, b, _]| [r, g, b])
        .collect();
    if colored.is_empty() {
        return None;
    }
    Some([0, 1, 2].map(|c| {
        let mut channel: Vec<u8> = colored.iter().map(|p| p[c]).collect();
        channel.sort_unstable();
        channel[channel.len() / 2]
    }))
}

/// `image` at `side` × `side`. Colours are weighted by how solid they are, so the see-through
/// surroundings leave no dark rim.
fn resized(image: &RgbaImage, side: u32) -> RgbaImage {
    if image.dimensions() == (side, side) {
        return image.clone();
    }
    let mut weighted = image.clone();
    for p in weighted.pixels_mut() {
        let a = u32::from(p.0[3]);
        for c in &mut p.0[..3] {
            *c = ((u32::from(*c) * a + 127) / 255) as u8;
        }
    }
    let mut out = image::imageops::resize(&weighted, side, side, FilterType::CatmullRom);
    for p in out.pixels_mut() {
        let a = u32::from(p.0[3]);
        for c in &mut p.0[..3] {
            *c = (u32::from(*c) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }
    out
}

/// Cuts a circle out of a square image, with a smooth edge.
fn round(image: &mut RgbaImage) {
    let radius = image.width() as f32 / 2.0;
    for (x, y, p) in image.enumerate_pixels_mut() {
        let (dx, dy) = (x as f32 + 0.5 - radius, y as f32 + 0.5 - radius);
        let inside = (radius + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
        p.0[3] = (f32::from(p.0[3]) * inside).round() as u8;
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The images of an `.ico` file that can be read ([`decode_image`]), each decoded when asked for.
fn decode_ico(b: &[u8]) -> impl Iterator<Item = RgbaImage> {
    let count = usize::from(u16_at(b, 4).unwrap_or(0)).min(MAX_ICONS);
    (0..count).filter_map(|i| {
        let size = u32_at(b, 6 + 16 * i + 8)? as usize;
        let at = u32_at(b, 6 + 16 * i + 12)? as usize;
        decode_image(b.get(at..at.checked_add(size)?)?)
    })
}

/// One image of an icon, as an `.ico` file and an exe's `RT_ICON` resource hold it: a PNG, or a
/// bitmap without its file header, 32 bits per pixel. `None` for any other bitmap, and for a side
/// over [`MAX_ICON_SIDE`].
pub fn decode_image(b: &[u8]) -> Option<RgbaImage> {
    if b.starts_with(b"\x89PNG") {
        let reader = image::ImageReader::with_format(Cursor::new(b), ImageFormat::Png);
        return decode(reader, MAX_ICON_SIDE).ok();
    }
    let header = u32_at(b, 0)? as usize;
    let (width, height) = (u32_at(b, 4)?, u32_at(b, 8)? / 2);
    let (bits, compression) = (u16_at(b, 14)?, u32_at(b, 16)?);
    if header < 40 || bits != 32 || compression != 0 {
        return None;
    }
    if [width, height]
        .iter()
        .any(|s| !(1..=MAX_ICON_SIDE).contains(s))
    {
        return None;
    }
    let row = width as usize * 4;
    let pixels = b.get(header..)?.get(..row * height as usize)?;
    // Blue, green, red, alpha, from the bottom row up.
    let rgba: Vec<u8> = pixels
        .chunks_exact(row)
        .rev()
        .flat_map(|r| r.as_chunks::<4>().0)
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    RgbaImage::from_raw(width, height, rgba)
}

/// An `.ico` file of `images` (at most 256 × 256 each), every one a PNG, as Windows reads them
/// since Vista.
fn encode_ico(images: &[RgbaImage]) -> Result<Vec<u8>, String> {
    let mut head = vec![0, 0, 1, 0];
    head.extend((images.len() as u16).to_le_bytes());
    let mut body = Vec::new();
    let start = 6 + 16 * images.len();
    for i in images {
        let mut png = Vec::new();
        i.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        // 256 is written as 0.
        head.extend([i.width() as u8, i.height() as u8, 0, 0, 1, 0, 32, 0]);
        head.extend((png.len() as u32).to_le_bytes());
        head.extend(((start + body.len()) as u32).to_le_bytes());
        body.extend(png);
    }
    head.extend(body);
    Ok(head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const GROUND: [u8; 3] = [0x40, 0x50, 0xE0];

    /// A round icon of our own: a white square on a coloured ground.
    fn icon(side: u32) -> RgbaImage {
        let mut i = RgbaImage::from_fn(side, side, |x, y| {
            let middle = side / 3..side - side / 3;
            if middle.contains(&x) && middle.contains(&y) {
                Rgba([255; 4])
            } else {
                Rgba([GROUND[0], GROUND[1], GROUND[2], 255])
            }
        });
        round(&mut i);
        i
    }

    /// `image` as an exe's resource holds it: a bitmap, bottom row first, then the mask.
    fn bitmap(image: &RgbaImage) -> Vec<u8> {
        let (w, h) = image.dimensions();
        let mut b = Vec::new();
        for v in [40, w, h * 2, 1 | (32 << 16), 0, 0, 0, 0, 0, 0] {
            b.extend(v.to_le_bytes());
        }
        for y in (0..h).rev() {
            for x in 0..w {
                let [r, g, bl, a] = image.get_pixel(x, y).0;
                b.extend([bl, g, r, a]);
            }
        }
        b.extend(vec![0; (w.div_ceil(32) * 4 * h) as usize]);
        b
    }

    #[test]
    fn it_is_a_switch_only() {
        let p = AppIcon::new();
        assert_eq!(p.manifest().id, PLUGIN_ID);
        assert!(!p.wants(&EventKind::Dispatch { name: "READY" }));
    }

    #[test]
    fn the_settings_tab_offers_every_colour() {
        let specs = crate::settings::specs(PLUGIN_ID);
        let keys: Vec<&str> = specs.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["color", "customColor", "picture"]);
        let mut names: Vec<phoecord_core::Val> = COLORS
            .iter()
            .map(|(n, _)| phoecord_core::Val::Str((*n).into()))
            .collect();
        names.push(phoecord_core::Val::Str(CUSTOM.into()));
        assert_eq!(specs[0].options, names);
    }

    #[test]
    fn colours_are_read_with_and_without_the_sign() {
        assert_eq!(parse_color("#ED4245"), Some([0xED, 0x42, 0x45]));
        assert_eq!(parse_color(" 0f8 "), Some([0x00, 0xFF, 0x88]));
        for bad in ["", "#", "red", "#12345", "+12345", "#1234567"] {
            assert_eq!(parse_color(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn settings_become_what_is_wanted() {
        let read = |set: &[(&str, &str)]| {
            Wanted::from_settings(|k| {
                set.iter()
                    .find(|(key, _)| *key == k)
                    .map(|(_, v)| (*v).to_string())
            })
        };
        assert_eq!(read(&[]).color, COLORS[0].1);
        assert_eq!(read(&[("color", "green")]).color, [0x23, 0xA5, 0x5A]);
        let custom = [("color", "custom"), ("customColor", "#010203")];
        assert_eq!(read(&custom).color, [1, 2, 3]);
        assert_eq!(read(&[("color", "custom")]).color, COLORS[0].1);
        assert_eq!(read(&[("picture", "  ")]).picture, None);
        assert_eq!(
            read(&[("picture", "\"C:\\a b\\c.png\"")]).picture,
            Some(PathBuf::from("C:\\a b\\c.png"))
        );
    }

    #[test]
    fn a_bitmap_and_a_png_are_read_the_same() {
        let i = icon(32);
        assert_eq!(decode_image(&bitmap(&i)).as_ref(), Some(&i));
        let ico = encode_ico(&[icon(16), i.clone()]).unwrap();
        assert_eq!(decode_ico(&ico).collect::<Vec<_>>(), [icon(16), i]);
    }

    #[test]
    fn a_broken_image_is_none() {
        let whole = bitmap(&icon(16));
        for cut in [0, 3, 39, 40, 500] {
            assert_eq!(decode_image(&whole[..cut]), None, "{cut}");
        }
        let mut huge = whole;
        huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode_image(&huge), None);
        assert_eq!(decode_ico(&[0, 0, 1, 0, 9, 0, 1]).count(), 0);
    }

    #[test]
    fn an_ico_file_cannot_ask_for_more_than_a_few_images() {
        let mut png = Vec::new();
        icon(16)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        // Every entry names the one image behind them.
        let count = 1000u16;
        let mut ico = vec![0, 0, 1, 0];
        ico.extend(count.to_le_bytes());
        for _ in 0..count {
            ico.extend([0; 8]);
            ico.extend((png.len() as u32).to_le_bytes());
            ico.extend((6 + 16 * u32::from(count)).to_le_bytes());
        }
        ico.extend(&png);
        assert_eq!(decode_ico(&ico).count(), MAX_ICONS);
        assert!(from_picture(&ico).is_ok());
        // Nor for a huge one.
        for (side, read) in [(MAX_ICON_SIDE, true), (MAX_ICON_SIDE + 1, false)] {
            let ico = encode_ico(&[RgbaImage::new(side, 1)]).unwrap();
            assert_eq!(decode_ico(&ico).count() == 1, read, "{side}");
        }
    }

    #[test]
    fn the_ground_changes_and_the_figure_and_the_shape_stay() {
        let to = [0xED, 0x42, 0x45];
        let ico = from_client(vec![icon(16), icon(256)], to).unwrap();
        let made: Vec<RgbaImage> = decode_ico(&ico).collect();
        let sides: Vec<u32> = made.iter().map(RgbaImage::width).collect();
        assert_eq!(sides, SIZES);
        let large = made.last().unwrap();
        assert_eq!(large.get_pixel(128, 128).0, [255; 4], "the figure");
        assert_eq!(large.get_pixel(128, 10).0, [0xED, 0x42, 0x45, 255]);
        assert_eq!(large.get_pixel(0, 0).0[3], 0, "still round");
        // A size the client does not have: no dark rim from the see-through corners.
        let small = &made[2];
        assert_eq!(small.width(), 24);
        for p in small.pixels().filter(|p| p.0[3] > 40) {
            assert!(p.0[0] > 200, "{p:?}");
        }
    }

    #[test]
    fn a_mix_of_both_colours_stays_a_mix() {
        let half = GROUND.map(|c| ((u16::from(c) + 255) / 2) as u8);
        let mut i = icon(32);
        i.put_pixel(16, 3, Rgba([half[0], half[1], half[2], 255]));
        let mut all = [i];
        recolor(&mut all, [0, 0, 0]).unwrap();
        let p = all[0].get_pixel(16, 3).0;
        assert!((126..=129).contains(&p[0]), "{p:?}");
    }

    #[test]
    fn the_figure_is_dark_on_a_very_light_ground() {
        for (to, figure) in [([255; 3], 30), (COLORS[2].1, 255)] {
            let mut all = [icon(32)];
            recolor(&mut all, to).unwrap();
            assert_eq!(all[0].get_pixel(16, 16).0, [figure, figure, figure, 255]);
            let ground = all[0].get_pixel(16, 3).0;
            assert_eq!(ground, [to[0], to[1], to[2], 255]);
        }
    }

    #[test]
    fn an_icon_without_a_colour_is_an_error() {
        let grey = RgbaImage::from_pixel(32, 32, Rgba([90, 90, 90, 255]));
        assert!(from_client(vec![grey], [1, 2, 3]).is_err());
        assert!(from_client(Vec::new(), [1, 2, 3]).is_err());
    }

    #[test]
    fn an_own_picture_is_cropped_and_made_round() {
        let png = |i: &RgbaImage| {
            let mut b = Vec::new();
            i.write_to(&mut Cursor::new(&mut b), ImageFormat::Png)
                .unwrap();
            b
        };
        // Wide: green in the middle square, red at both ends.
        let wide = RgbaImage::from_fn(300, 100, |x, _| {
            if (100..200).contains(&x) {
                Rgba([0, 200, 0, 255])
            } else {
                Rgba([200, 0, 0, 255])
            }
        });
        let made = from_picture(&png(&wide)).unwrap();
        let large = decode_ico(&made).last().unwrap();
        assert_eq!(large.dimensions(), (256, 256));
        assert_eq!(large.get_pixel(128, 128).0, [0, 200, 0, 255]);
        assert_eq!(large.get_pixel(0, 0).0[3], 0, "round");
        // One with see-through parts keeps its own shape.
        let mut own = RgbaImage::from_pixel(64, 64, Rgba([9, 9, 9, 255]));
        for x in 20..40 {
            for y in 20..40 {
                own.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            }
        }
        let made = from_picture(&png(&own)).unwrap();
        let large = decode_ico(&made).last().unwrap();
        assert_eq!(large.get_pixel(1, 1).0[3], 255, "not cut");
        assert_eq!(large.get_pixel(120, 120).0[3], 0);
        // An `.ico` works too, and what is no picture is an error.
        assert!(from_picture(&encode_ico(&[icon(48)]).unwrap()).is_ok());
        assert!(from_picture(b"not a picture").is_err());
    }

    #[test]
    fn what_was_applied_is_kept_and_found_in_any_case() {
        let dir = std::env::temp_dir().join(format!("phoecord-app-icon-{}", std::process::id()));
        assert_eq!(Applied::load(&dir), Applied::default());
        let mut a = Applied::default();
        a.clients
            .insert("C:/D/Discord.exe".into(), "C:/x/1.ico".into());
        a.save(&dir).unwrap();
        let back = Applied::load(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(back, a);
        let icon = back.icon_of(Path::new("c:/d/discord.exe"));
        assert_eq!(icon, Some(Path::new("C:/x/1.ico")));
        assert_eq!(back.icon_of(Path::new("C:/other.exe")), None);
    }
}
