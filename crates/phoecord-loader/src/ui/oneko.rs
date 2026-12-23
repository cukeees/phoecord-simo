//! oneko's cat (P.79), as plain data: where it is and which picture of the sprite sheet it shows,
//! one step every 100 ms. The window that draws it is [`crate::oneko_window`].
//!
//! A port of adryd325's `oneko.js` at the commit Vencord's oneko plugin runs
//! (`c4ee66353b11a44e4a5b7e914a81f8d33111555e`; Vencord `src/plugins/oneko/index.ts`,
//! GPL-3.0-or-later, Copyright (c) 2022 Vendicated and contributors; authors Ven, adryd). Same
//! speed (10 px a step), same 48 px reach, the same alert before running, the same idle
//! animations (sleeping and scratching, about one in 200 idle steps after 10) and the same
//! sprite table; Vencord turns the reduced-motion check off, and so does this. Positions are the
//! window's logical pixels; the cat starts at (32, 32).

/// One cell of the 8 by 4 sheet of 32 px pictures: column and row.
pub type Cell = (u8, u8);

/// Pixels a step.
pub const SPEED: f64 = 10.0;
/// Closer than this, the cat stays put.
pub const REACH: f64 = 48.0;
/// The size of one picture, in logical pixels.
pub const SIZE: f64 = 32.0;
/// The sheet's size in cells.
pub const COLUMNS: u8 = 8;
pub const ROWS: u8 = 4;

/// oneko.js' `spriteSets`, as cells (its pairs are negative background offsets).
pub fn sprites(name: &str) -> &'static [Cell] {
    match name {
        "idle" => &[(3, 3)],
        "alert" => &[(7, 3)],
        "scratchSelf" => &[(5, 0), (6, 0), (7, 0)],
        "scratchWallN" => &[(0, 0), (0, 1)],
        "scratchWallS" => &[(7, 1), (6, 2)],
        "scratchWallE" => &[(2, 2), (2, 3)],
        "scratchWallW" => &[(4, 0), (4, 1)],
        "tired" => &[(3, 2)],
        "sleeping" => &[(2, 0), (2, 1)],
        "N" => &[(1, 2), (1, 3)],
        "NE" => &[(0, 2), (0, 3)],
        "E" => &[(3, 0), (3, 1)],
        "SE" => &[(5, 1), (5, 2)],
        "S" => &[(6, 3), (7, 2)],
        "SW" => &[(5, 3), (6, 1)],
        "W" => &[(4, 2), (4, 3)],
        "NW" => &[(1, 0), (1, 1)],
        _ => &[(3, 3)],
    }
}

fn sprite(name: &str, frame: u64) -> Cell {
    let set = sprites(name);
    set[(frame % set.len() as u64) as usize]
}

/// The cat.
#[derive(Clone, Debug, PartialEq)]
pub struct Neko {
    pub x: f64,
    pub y: f64,
    frame_count: u64,
    idle_time: u64,
    idle_animation: Option<&'static str>,
    idle_animation_frame: u64,
    /// The picture shown now.
    pub cell: Cell,
}

impl Default for Neko {
    fn default() -> Self {
        Neko {
            x: 32.0,
            y: 32.0,
            frame_count: 0,
            idle_time: 0,
            idle_animation: None,
            idle_animation_frame: 0,
            cell: sprite("idle", 0),
        }
    }
}

impl Neko {
    /// One step (oneko.js' `frame`): toward `mouse` in a `width` by `height` window. `random`
    /// gives a number in `[0, 1)`, as `Math.random`.
    pub fn step(
        &mut self,
        mouse: (f64, f64),
        width: f64,
        height: f64,
        random: &mut dyn FnMut() -> f64,
    ) {
        self.frame_count += 1;
        let dx = self.x - mouse.0;
        let dy = self.y - mouse.1;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance < SPEED || distance < REACH {
            self.idle(width, height, random);
            return;
        }
        self.idle_animation = None;
        self.idle_animation_frame = 0;
        if self.idle_time > 1 {
            self.cell = sprite("alert", 0);
            // Count down after being alerted before moving.
            self.idle_time = self.idle_time.min(7) - 1;
            return;
        }
        let mut direction = String::new();
        if dy / distance > 0.5 {
            direction.push('N');
        }
        if dy / distance < -0.5 {
            direction.push('S');
        }
        if dx / distance > 0.5 {
            direction.push('W');
        }
        if dx / distance < -0.5 {
            direction.push('E');
        }
        self.cell = sprite(&direction, self.frame_count);
        self.x -= dx / distance * SPEED;
        self.y -= dy / distance * SPEED;
        self.x = self.x.max(16.0).min(width - 16.0);
        self.y = self.y.max(16.0).min(height - 16.0);
    }

    fn reset_idle_animation(&mut self) {
        self.idle_animation = None;
        self.idle_animation_frame = 0;
    }

    fn idle(&mut self, width: f64, height: f64, random: &mut dyn FnMut() -> f64) {
        self.idle_time += 1;
        // Every ~20 seconds.
        if self.idle_time > 10 && (random() * 200.0).floor() == 0.0 && self.idle_animation.is_none()
        {
            let mut available = vec!["sleeping", "scratchSelf"];
            if self.x < 32.0 {
                available.push("scratchWallW");
            }
            if self.y < 32.0 {
                available.push("scratchWallN");
            }
            if self.x > width - 32.0 {
                available.push("scratchWallE");
            }
            if self.y > height - 32.0 {
                available.push("scratchWallS");
            }
            let pick =
                ((random() * available.len() as f64).floor() as usize).min(available.len() - 1);
            self.idle_animation = Some(available[pick]);
        }
        match self.idle_animation {
            Some("sleeping") => {
                if self.idle_animation_frame < 8 {
                    self.cell = sprite("tired", 0);
                } else {
                    self.cell = sprite("sleeping", self.idle_animation_frame / 4);
                    if self.idle_animation_frame > 192 {
                        self.reset_idle_animation();
                    }
                }
            }
            Some(scratch) => {
                self.cell = sprite(scratch, self.idle_animation_frame);
                if self.idle_animation_frame > 9 {
                    self.reset_idle_animation();
                }
            }
            None => {
                self.cell = sprite("idle", 0);
                return;
            }
        }
        self.idle_animation_frame += 1;
    }

    /// The picture's top-left corner, in the window's logical pixels.
    pub fn corner(&self) -> (f64, f64) {
        (self.x - SIZE / 2.0, self.y - SIZE / 2.0)
    }
}

/// The picture at `cell` of an RGBA `sheet` (`width` pixels wide, 32 px cells) scaled to
/// `side` by `side` pixels with the nearest pixel (the sheet is pixel art), as the
/// premultiplied BGRA rows a layered window takes, top row first.
pub fn frame_bgra(sheet: &[u8], width: u32, cell: Cell, side: u32) -> Vec<u8> {
    let cell_px = SIZE as u32;
    let mut out = vec![0u8; (side * side * 4) as usize];
    if side == 0 {
        return out;
    }
    for y in 0..side {
        for x in 0..side {
            let sx = u32::from(cell.0) * cell_px + x * cell_px / side;
            let sy = u32::from(cell.1) * cell_px + y * cell_px / side;
            let at = ((sy * width + sx) * 4) as usize;
            let Some(px) = sheet.get(at..at + 4) else {
                continue;
            };
            let a = u32::from(px[3]);
            let premul = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
            let o = ((y * side + x) * 4) as usize;
            out[o] = premul(px[2]);
            out[o + 1] = premul(px[1]);
            out[o + 2] = premul(px[0]);
            out[o + 3] = px[3];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> impl FnMut() -> f64 {
        || 0.99
    }

    #[test]
    fn it_starts_idle_at_32_32() {
        let n = Neko::default();
        assert_eq!((n.x, n.y, n.cell), (32.0, 32.0, (3, 3)));
        assert_eq!(n.corner(), (16.0, 16.0));
    }

    #[test]
    fn it_runs_toward_the_mouse_ten_pixels_a_step() {
        let mut n = Neko::default();
        n.step((332.0, 32.0), 800.0, 600.0, &mut never());
        assert_eq!((n.x, n.y), (42.0, 32.0));
        assert_eq!(n.cell, (3, 1), "running east, second picture");
        n.step((42.0, 332.0), 800.0, 600.0, &mut never());
        assert!(n.y > 32.0 && sprites("S").contains(&n.cell));
    }

    #[test]
    fn close_to_the_mouse_it_idles_and_after_a_while_it_is_alerted_first() {
        let mut n = Neko::default();
        for _ in 0..5 {
            n.step((40.0, 40.0), 800.0, 600.0, &mut never());
        }
        assert_eq!(n.cell, (3, 3));
        let before = (n.x, n.y);
        n.step((400.0, 400.0), 800.0, 600.0, &mut never());
        assert_eq!(n.cell, (7, 3), "alert");
        assert_eq!((n.x, n.y), before, "an alerted cat does not move yet");
        for _ in 0..4 {
            n.step((400.0, 400.0), 800.0, 600.0, &mut never());
        }
        assert_ne!((n.x, n.y), before, "then it runs");
    }

    #[test]
    fn it_stays_inside_the_window() {
        let mut n = Neko::default();
        for _ in 0..200 {
            n.step((-500.0, -500.0), 800.0, 600.0, &mut never());
        }
        assert_eq!((n.x, n.y), (16.0, 16.0));
    }

    #[test]
    fn a_long_idle_may_fall_asleep_tired_first() {
        let mut n = Neko::default();
        // A roll of 0 picks an animation (1 in 200), then the first one, "sleeping".
        let mut random = || 0.0;
        for _ in 0..12 {
            n.step((32.0, 32.0), 800.0, 600.0, &mut random);
        }
        assert_eq!(n.cell, (3, 2), "tired");
        for _ in 0..10 {
            n.step((32.0, 32.0), 800.0, 600.0, &mut random);
        }
        assert!(sprites("sleeping").contains(&n.cell));
    }

    #[test]
    fn every_cell_is_on_the_sheet() {
        for name in [
            "idle",
            "alert",
            "scratchSelf",
            "scratchWallN",
            "scratchWallS",
            "scratchWallE",
            "scratchWallW",
            "tired",
            "sleeping",
            "N",
            "NE",
            "E",
            "SE",
            "S",
            "SW",
            "W",
            "NW",
        ] {
            for &(c, r) in sprites(name) {
                assert!(c < COLUMNS && r < ROWS, "{name}");
            }
        }
    }

    #[test]
    fn a_frame_is_cut_scaled_and_premultiplied() {
        // A 256 by 128 sheet: cell (1, 0) red at half alpha, the rest clear.
        let (w, h) = (256u32, 128u32);
        let mut sheet = vec![0u8; (w * h * 4) as usize];
        for y in 0..32 {
            for x in 32..64 {
                let at = ((y * w + x) * 4) as usize;
                sheet[at..at + 4].copy_from_slice(&[255, 0, 0, 128]);
            }
        }
        let one = frame_bgra(&sheet, w, (1, 0), 32);
        assert_eq!(&one[..4], &[0, 0, 128, 128], "BGRA, premultiplied");
        let double = frame_bgra(&sheet, w, (1, 0), 64);
        assert_eq!(double.len(), 64 * 64 * 4);
        assert_eq!(&double[(63 * 64 + 63) * 4..], &[0, 0, 128, 128]);
        let clear = frame_bgra(&sheet, w, (0, 0), 32);
        assert!(clear.iter().all(|&b| b == 0));
    }
}
