//! The role-colour lookup the role-colour plugins share (RoleColorEverywhere P.57, BetterRoleDot
//! P.58, ColorSighted P.59): one place that says which colour a member's name or a role has, so
//! the three plugins and the loader's surfaces read it the same way.
//!
//! Everything reads the names model ([`crate::names`]), which the gateway fills. Colours are
//! `0xRRGGBB`; `None` is "no colour of its own" (the client's own text colour stays).

use crate::names::Names;

/// The colour of `user`'s name on server `guild`: their highest coloured role. `None` in a DM
/// (`guild` is `None`), for a member with no coloured role, or one the model has not seen.
pub fn member_color(names: &Names, guild: Option<u64>, user: u64) -> Option<u32> {
    names.role_color(guild?, user)
}

/// The colour of role `role` on server `guild`, `None` when it has none or was never seen.
pub fn role_color(names: &Names, guild: u64, role: u64) -> Option<u32> {
    names.role_color_of(guild, role)
}

/// The colour of the author of message `message`: [`member_color`] of whoever wrote it, on the
/// server it was sent to. `None` for a message the model has not seen.
pub fn message_author_color(names: &Names, message: u64) -> Option<u32> {
    let (guild, author) = names.author_of(message)?;
    member_color(names, guild, author)
}

/// `color` as the three sRGB components in `0..=1`.
fn channels(color: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| ((color >> shift) & 0xff) as f32 / 255.0)
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB to Oklab, as CSS Color 4 defines it.
fn to_oklab(color: u32) -> [f32; 3] {
    let [r, g, b] = channels(color).map(to_linear);
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn from_oklab([lab_l, a, b]: [f32; 3]) -> u32 {
    let l = (lab_l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lab_l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lab_l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let linear = [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ];
    let [r, g, b] = linear.map(|c| (to_srgb(c.clamp(0.0, 1.0)) * 255.0).round() as u32);
    r << 16 | g << 8 | b
}

/// CSS's `color-mix(in oklab, <color> <percent>%, <base>)`: `percent` of `color` and the rest of
/// `base`. Vencord's RoleColorEverywhere colours a message's text this way, with the client's
/// own text colour as `base`.
pub fn mix(color: u32, base: u32, percent: u8) -> u32 {
    let p = f32::from(percent.min(100)) / 100.0;
    let (a, b) = (to_oklab(color), to_oklab(base));
    from_oklab([0, 1, 2].map(|i| a[i] * p + b[i] * (1.0 - p)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    const G: u64 = 100_000_000_000_000_001;
    const ANN: u64 = 200_000_000_000_000_001;

    fn model() -> Names {
        let names = Names::default();
        names.observe(
            "GUILD_CREATE",
            &j(&format!(
                r#"{{"id":"{G}","roles":[{{"id":"301","color":16711680,"position":2}},
                    {{"id":"302","color":0,"position":3}}],
                  "members":[{{"user":{{"id":"{ANN}","username":"ann"}},"roles":["301","302"]}}]}}"#
            )),
        );
        names.observe(
            "MESSAGE_CREATE",
            &j(&format!(
                r#"{{"id":"900","guild_id":"{G}","author":{{"id":"{ANN}","username":"ann"}}}}"#
            )),
        );
        names.observe(
            "MESSAGE_CREATE",
            &j(&format!(
                r#"{{"id":"901","author":{{"id":"{ANN}","username":"ann"}}}}"#
            )),
        );
        names
    }

    #[test]
    fn a_member_has_their_highest_coloured_role_and_a_role_its_own() {
        let names = model();
        assert_eq!(member_color(&names, Some(G), ANN), Some(0xFF0000));
        assert_eq!(member_color(&names, None, ANN), None);
        assert_eq!(member_color(&names, Some(G), 5), None);
        assert_eq!(role_color(&names, G, 301), Some(0xFF0000));
        // A role of no colour has none, whatever its position.
        assert_eq!(role_color(&names, G, 302), None);
        assert_eq!(role_color(&names, G, 999), None);
    }

    #[test]
    fn a_message_has_its_authors_colour_only_on_a_server() {
        let names = model();
        assert_eq!(message_author_color(&names, 900), Some(0xFF0000));
        // 901 was sent in a DM: no server, no role.
        assert_eq!(message_author_color(&names, 901), None);
        assert_eq!(message_author_color(&names, 902), None);
    }

    #[test]
    fn the_mix_runs_from_the_base_to_the_colour() {
        assert_eq!(mix(0xFF0000, 0xFFFFFF, 0), 0xFFFFFF);
        assert_eq!(mix(0xFF0000, 0xFFFFFF, 100), 0xFF0000);
        assert_eq!(mix(0x123456, 0xABCDEF, 100), 0x123456);
        // Half way is neither end, and between them in lightness.
        let half = mix(0x000000, 0xFFFFFF, 50);
        assert!(half > 0x000000 && half < 0xFFFFFF);
        // CSS: color-mix(in oklab, black 50%, white) is srgb ~ #636363.
        assert_eq!(half, 0x636363);
        // More than a hundred is a hundred.
        assert_eq!(mix(0xFF0000, 0xFFFFFF, 200), 0xFF0000);
    }
}
