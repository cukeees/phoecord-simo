//! Vencord theme import (task 2.3.2): a Vencord / BetterDiscord CSS theme to a `theme.toml`.
//!
//! A Vencord theme is CSS for the web client. What carries over to a native palette are its colour
//! custom properties: `--background-primary: #313338;` and the like, set on `:root`, `.theme-dark`
//! or `.visual-refresh`. [`import`] reads every such declaration, resolves `var(--x)` references
//! inside the file, keeps the ones [`MAP`] knows (the last one wins, as in CSS; one set for the light
//! appearance only gives way to any other) and reports the
//! rest as unsupported. Everything else in the file (selectors, layouts, fonts, images) has no
//! counterpart and is not looked at.
//!
//! The palette fields are Phoenix's own tokens ([`super::tokens`]); [`MAP`] says which Discord
//! variable feeds which, and a test checks that every one is a real token. A variable that is
//! itself a token name (Discord's newer `--text-default`, `--control-primary-background-hover`, …)
//! feeds that token.
//!
//! Midnight (refact0r, MIT): a theme that `@import`s Midnight's module (`build/midnight.css`) gets
//! the module's own colour rules read first, from `midnight/module.css` (the module is never
//! fetched), and the theme file's variables (`--bg-4`, `--accent-2`, …) then override its
//! defaults, so `phoecord theme import midnight.theme.css` gives Midnight's palette with the
//! user's edits. Values CSS Color 4/5 writes (`oklch()`, `color-mix()`, `transparent`) are
//! written into the theme as `#rrggbb[aa]`.
//!
//! A theme in the Phoenix CSS dialect (system24's Phoenix version) declares its settings in its header as
//! `@param <name> <type> <default>` and reads them as `var(--param-<name>)`, a colour also with
//! two hex digits of alpha written after it (`var(--param-border)33`): [`import`] puts each
//! default in place first.

use super::css_color;
use super::parse::parse_color;
use super::tokens::token_index;
use std::collections::{BTreeMap, BTreeSet};

/// Discord CSS variable → Phoenix palette token. Several variables may feed one token; the one
/// that appears last in the file wins. The old `primary`/`secondary`/`tertiary` backgrounds map to
/// the `base-low`/`lower`/`lowest` tokens by the same surfaces (chat, channel list, server list).
pub const MAP: &[(&str, &str)] = &[
    ("background-primary", "background-base-low"),
    ("background-base-low", "background-base-low"),
    ("bg-base-primary", "background-base-low"),
    ("background-secondary", "background-base-lower"),
    ("background-base-lower", "background-base-lower"),
    ("bg-base-secondary", "background-base-lower"),
    ("background-tertiary", "background-base-lowest"),
    ("background-base-lowest", "background-base-lowest"),
    ("bg-base-tertiary", "background-base-lowest"),
    ("background-secondary-alt", "background-secondary-alt"),
    ("background-floating", "background-surface-high"),
    ("bg-surface-overlay", "background-surface-high"),
    ("text-normal", "text-default"),
    ("text-default", "text-default"),
    ("text-primary", "text-default"),
    ("text-muted", "text-muted"),
    ("text-secondary", "text-muted"),
    ("text-link", "text-link"),
    ("brand-experiment", "background-brand"),
    ("brand-500", "background-brand"),
    ("brand-new-500", "background-brand"),
    ("status-positive", "status-positive"),
    ("green-360", "status-online"),
    ("status-warning", "status-warning"),
    ("yellow-300", "status-warning"),
    ("status-danger", "status-danger"),
    ("red-400", "status-danger"),
];

/// What [`import`] made of a CSS file.
#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    /// Palette field → colour as written in the file (after `var()` resolution).
    pub colors: BTreeMap<String, String>,
    /// Colour variables with no palette field, in file order, once each.
    pub unsupported: Vec<String>,
    /// Mapped variables whose value is not a colour PhoeCord reads (`name: why`).
    pub bad: Vec<String>,
    /// Variables Midnight's module sets to a bare `lime`/`red`/`blue`/`yellow`/`magenta`: its own
    /// markers for "this element is not themed yet", left out on purpose.
    pub placeholders: Vec<String>,
}

impl Imported {
    /// The `theme.toml` text: `name`, then `[colors]` in field order.
    pub fn to_toml(&self, name: &str) -> String {
        let mut out = format!("name = {}\n\n[colors]\n", toml_str(name));
        for (k, v) in &self.colors {
            let key = if k.contains('.') {
                toml_str(k)
            } else {
                k.clone()
            };
            out.push_str(&format!("{key} = {}\n", toml_str(v)));
        }
        out
    }
}

fn toml_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `/* ... */` removed, so a commented-out declaration is not read.
fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Every `--name: value` declaration, in file order, `!important` dropped.
fn declarations(css: &str) -> Vec<(String, String)> {
    let css = strip_comments(css);
    let mut out = Vec::new();
    for chunk in css.split(['{', '}', ';']) {
        let chunk = chunk.trim();
        let Some(rest) = chunk.strip_prefix("--") else {
            continue;
        };
        let Some((name, value)) = rest.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            continue;
        }
        let value = value.trim().trim_end_matches("!important").trim();
        if !value.is_empty() {
            out.push((name.to_ascii_lowercase(), value.to_string()));
        }
    }
    out
}

/// `value` with `var(--x)` / `var(--x, fallback)` replaced from `vars`, up to a few levels. The
/// names that were read are added to `used`.
fn resolve(value: &str, vars: &BTreeMap<String, String>, used: &mut BTreeSet<String>) -> String {
    let mut v = value.to_string();
    for _ in 0..16 {
        let Some(start) = v.find("var(") else {
            return v;
        };
        // The call's closing bracket, counting nested ones (a fallback may be `hsl(...)`).
        let mut depth = 0usize;
        let mut end = None;
        for (i, ch) in v[start + 3..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(start + 3 + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            return v;
        };
        let inner = &v[start + 4..end];
        let (name, fallback) = match inner.split_once(',') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (inner.trim(), None),
        };
        let name = name.trim_start_matches("--").to_ascii_lowercase();
        let with = match vars.get(&name) {
            Some(x) => {
                used.insert(name);
                x.clone()
            }
            None => match fallback {
                Some(f) => f.to_string(),
                None => return v,
            },
        };
        v.replace_range(start..=end, &with);
    }
    v
}

/// Looks like a colour value (so a non-colour variable such as `--font-display` is not listed as
/// unsupported).
fn colorish(v: &str) -> bool {
    let v = v.trim().to_ascii_lowercase();
    v.starts_with('#')
        || ["rgb(", "rgba(", "hsl(", "hsla(", "oklch(", "color-mix("]
            .iter()
            .any(|p| v.starts_with(p))
}

/// Midnight's module, read when a theme imports it (`midnight/module.css`).
const MIDNIGHT_MODULE: &str = include_str!("midnight/module.css");

/// Whether the file `@import`s Midnight's module (`…/midnight-discord/build/midnight.css`).
fn imports_midnight(css: &str) -> bool {
    strip_comments(css).lines().any(|l| {
        let l = l.trim().to_ascii_lowercase();
        l.starts_with("@import") && l.contains("midnight-discord/build/midnight.css")
    })
}

/// The palette field a variable feeds: [`MAP`], or the variable itself when it is a token name.
fn field_for(name: &str) -> Option<&str> {
    MAP.iter()
        .find(|(css, _)| *css == name)
        .map(|(_, field)| *field)
        .or_else(|| token_index(name).map(|_| name))
}

/// The five colour names Midnight's module uses as "not themed" markers.
fn is_placeholder(value: &str) -> bool {
    matches!(value, "lime" | "red" | "blue" | "yellow" | "magenta")
}

/// A colour value PhoeCord stores: as written when the plain reader knows it, else as `#rrggbb[aa]`.
fn stored(value: &str) -> Option<String> {
    let lower = value.trim().to_ascii_lowercase();
    if lower.starts_with("oklch(") || lower.starts_with("color-mix(") || lower == "transparent" {
        return css_color::parse(value).map(css_color::to_hex);
    }
    parse_color(value).ok().map(|_| value.trim().to_string())
}

/// `css` with each `@param` setting's `var(--param-<name>)` replaced by the default its header's
/// `@param <name> <type> <default>` gives; a name with no `@param` is left as written.
fn with_param_defaults(css: &str) -> String {
    let mut params: Vec<(String, String)> = Vec::new();
    for line in css.lines() {
        let line = line.trim().trim_start_matches('*').trim();
        let Some(rest) = line.strip_prefix("@param ") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        if let (Some(name), Some(_kind), Some(default)) = (words.next(), words.next(), words.next())
        {
            params.push((format!("var(--param-{name})"), default.to_string()));
        }
    }
    // Longest name first, so `--param-bg_1` never eats the start of a longer one.
    params.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    let mut out = css.to_string();
    for (name, default) in params {
        out = out.replace(&name, &default);
    }
    out
}

/// `css` without its blocks for the light appearance only (`.theme-light`,
/// `@media (prefers-color-scheme: light)`), and those blocks.
fn split_light(css: &str) -> (String, String) {
    use super::elements::ThemeMode;
    use super::elements::read;
    let (clean, _) = read::blank_comments(css);
    let (mut rest, mut light) = (String::with_capacity(clean.len()), String::new());
    let mut kept = 0;
    for statement in read::statements(&clean, 0).0 {
        let Some((body, start)) = statement.body else {
            continue;
        };
        let scope = if statement.head.starts_with('@') {
            read::classify_media(statement.head)
        } else {
            read::global_scope(statement.head)
        };
        if scope.is_some_and(|s| !s.includes(ThemeMode::Dark)) {
            let end = (start + body.len() + 1).min(clean.len());
            rest.push_str(&clean[kept..statement.at]);
            light.push_str(&clean[statement.at..end]);
            kept = end;
        }
    }
    rest.push_str(&clean[kept..]);
    (rest, light)
}

/// Reads a Vencord CSS theme. What it sets for the light appearance only counts where nothing
/// else in the file sets it, so a theme with both keeps its dark colours.
pub fn import(css: &str) -> Imported {
    let css = &with_param_defaults(css);
    let (rest, light) = split_light(css);
    let user = declarations(&rest);
    let mut decls: Vec<(String, String, bool)> = declarations(&light)
        .into_iter()
        .map(|(n, v)| (n, v, false))
        .collect();
    // Midnight's module first (its colour rules are on unless the theme says `--colors: off`), so
    // the theme file's own variables come last and win.
    if imports_midnight(css)
        && !user
            .iter()
            .rev()
            .find(|(n, _)| n == "colors")
            .is_some_and(|(_, v)| v == "off")
    {
        decls.extend(
            declarations(MIDNIGHT_MODULE)
                .into_iter()
                .map(|(n, v)| (n, v, true)),
        );
    }
    decls.extend(user.into_iter().map(|(n, v)| (n, v, false)));
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    for (n, v, _) in &decls {
        vars.insert(n.clone(), v.clone());
    }
    let mut out = Imported::default();
    let mut used = BTreeSet::new();
    let mut unmapped = Vec::new();
    for (name, raw, from_module) in &decls {
        let value = resolve(raw, &vars, &mut used);
        match field_for(name) {
            Some(field) => {
                if *from_module && is_placeholder(&value) {
                    if !out.placeholders.contains(name) {
                        out.placeholders.push(name.clone());
                    }
                } else if value.contains("gradient(") {
                    let n = format!("--{name}");
                    if !out.unsupported.contains(&n) {
                        out.unsupported.push(n);
                    }
                } else {
                    match stored(&value) {
                        Some(v) => {
                            out.colors.insert(field.to_string(), v);
                        }
                        None => {
                            let why = parse_color(&value).err().map_or_else(
                                || format!("`{value}` is not a colour"),
                                |e| e.to_string(),
                            );
                            out.bad.push(format!("--{name}: {why}"));
                        }
                    }
                }
            }
            None if !from_module && colorish(&value) => unmapped.push(name.clone()),
            None => {}
        }
    }
    // A variable a mapped colour was built from (`--bg-4`, `--accent-2`) is used, not unsupported.
    for name in unmapped {
        let n = format!("--{name}");
        if !used.contains(&name) && !out.unsupported.contains(&n) {
            out.unsupported.push(n);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    const CSS: &str = r#"
/**
 * @name Midnight
 * @author someone
 */
@import url("https://example.com/base.css");
:root {
    --accent: #ff0080;
    --background-primary: #000;   /* the main panel */
    --background-secondary: rgb(10, 10, 12) !important;
    --text-normal: var(--accent);
    --text-link: var(--missing, #00f);
    --brand-500: var(--missing);
    --font-display: "gg sans";
    --custom-glow: hsl(300 100% 50%);
    /* --background-tertiary: #fff; */
}
.theme-dark { --background-primary: #050505; --status-danger: banana; }
"#;

    #[test]
    fn maps_resolves_and_reports() {
        let r = import(CSS);
        assert_eq!(
            r.colors.get("background-base-low").map(String::as_str),
            Some("#050505")
        );
        assert_eq!(
            r.colors.get("background-base-lower").map(String::as_str),
            Some("rgb(10, 10, 12)")
        );
        assert_eq!(
            r.colors.get("text-default").map(String::as_str),
            Some("#ff0080")
        );
        assert_eq!(r.colors.get("text-link").map(String::as_str), Some("#00f"));
        assert!(
            !r.colors.contains_key("background-base-lowest"),
            "commented out"
        );
        // `--accent` feeds `--text-normal`, so it is used, not unsupported.
        assert_eq!(r.unsupported, ["--custom-glow"]);
        assert_eq!(r.bad.len(), 2, "{:?}", r.bad);
        assert!(r.bad.iter().any(|b| b.starts_with("--brand-500")));
        assert!(r.bad.iter().any(|b| b.starts_with("--status-danger")));
    }

    /// Discord's own order, and most themes': the dark block, then the light one.
    #[test]
    fn a_theme_with_dark_and_light_colours_keeps_the_dark_ones() {
        let light = ".theme-light { --bg: #ffffff; --background-primary: var(--bg); \
                     --text-link: #0000ff; }";
        let media = "@media (prefers-color-scheme: light) { :root { --text-normal: #000; } }";
        let r = import(&format!(
            ".theme-dark {{ --bg: #101010; --background-primary: var(--bg); \
             --text-normal: #eee; }} /* light */ {light} {media}"
        ));
        assert_eq!(r.colors["background-base-low"], "#101010");
        assert_eq!(r.colors["text-default"], "#eee");
        // Set for light only: still read, as in a theme that is light only.
        assert_eq!(r.colors["text-link"], "#0000ff");
        assert_eq!(import(light).colors["background-base-low"], "#ffffff");
        // A block for both appearances is not a light one.
        let both = import(
            ".theme-dark { --text-link: #111; } .theme-dark, .theme-light { --text-link: #222; }",
        );
        assert_eq!(both.colors["text-link"], "#222");
    }

    #[test]
    fn the_toml_loads_back_as_a_theme() {
        let text = import(CSS).to_toml("Mid\"night");
        let (theme, problems) = Theme::from_toml(&text, "x").unwrap();
        assert_eq!(theme.name, "Mid\"night");
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.colors.len(), 4);
    }

    #[test]
    fn every_mapped_field_is_a_real_phoenix_token() {
        for (var, field) in MAP {
            assert!(
                crate::theme::tokens::token_index(field).is_some(),
                "--{var} -> {field}"
            );
        }
    }

    #[test]
    fn an_empty_or_odd_file_gives_nothing() {
        assert_eq!(import(""), Imported::default());
        assert_eq!(import("a { color: red } /* unclosed"), Imported::default());
        let r = import("--x: var(--x); --text-muted: var(--x);");
        assert!(r.colors.is_empty());
    }

    // --- Midnight (refact0r, MIT, 2.1.1) ---

    const MIDNIGHT_THEME: &str = include_str!("midnight/midnight.theme.css");
    const MIDNIGHT_REFERENCE: &str = include_str!("midnight/reference.txt");
    const MIDNIGHT_TOML: &str = include_str!("../../../../themes/midnight.toml");

    /// The one colour the shipped Midnight and system24 do not take from the original: the
    /// critical notice is there drawn in the panels' colour under text of nearly the same colour
    /// (contrast 1.1). An import keeps the original's.
    fn with_readable_notice(want: &str) -> String {
        let line = want
            .lines()
            .find(|l| l.starts_with("notice-background-critical = "))
            .unwrap();
        want.replace(line, "notice-background-critical = \"#ca6e8c\"")
    }

    /// The `[colors]` text `phoecord theme import midnight.theme.css` makes.
    fn midnight_import_toml() -> String {
        import(MIDNIGHT_THEME).to_toml("Midnight")
    }

    /// `text` without its leading `#` comment lines.
    fn without_header(text: &str) -> String {
        let lines: Vec<&str> = text.lines().collect();
        let first = lines.iter().position(|l| !l.starts_with('#')).unwrap_or(0);
        lines[first..].join("\n") + "\n"
    }

    #[test]
    fn midnight_reads_cleanly_and_matches_what_chrome_paints() {
        use crate::theme::parse::hsla_to_rgb8;
        let r = import(MIDNIGHT_THEME);
        assert!(r.bad.is_empty(), "{:?}", r.bad);
        // No flat colour: the four gradient backgrounds. Theme variables nothing maps from
        // (`--streaming`, `--active-2`, the darker greens, ...) are listed after them.
        for gradient in [
            "--message-highlight-background-default",
            "--message-highlight-background-hover",
            "--message-mentioned-background-default",
            "--message-mentioned-background-hover",
        ] {
            assert!(r.unsupported.contains(&gradient.to_string()), "{gradient}");
        }
        assert!(r.unsupported.contains(&"--streaming".to_string()));
        assert!(
            !r.unsupported.contains(&"--bg-4".to_string()),
            "--bg-4 is used by the mapping"
        );
        let mut checked = 0;
        for line in MIDNIGHT_REFERENCE.lines().filter(|l| !l.starts_with('#')) {
            let (token, hex) = line.split_once(' ').unwrap();
            let mine = r
                .colors
                .get(token)
                .unwrap_or_else(|| panic!("{token} is not in the import"));
            let got = hsla_to_rgb8(parse_color(mine).unwrap());
            let want = hsla_to_rgb8(parse_color(hex).unwrap());
            for i in 0..4 {
                assert!(
                    got[i].abs_diff(want[i]) <= 1,
                    "{token}: {mine} is {got:?}, Chrome paints {want:?}"
                );
            }
            checked += 1;
        }
        assert_eq!(checked, 273);
        // Nothing beyond the reference, except the legacy aliases of tokens already in it.
        assert_eq!(r.colors.len(), checked);
        // The "not themed yet" markers are left out and named.
        assert!(r.placeholders.contains(&"chat-background".to_string()));
        assert!(!r.colors.contains_key("chat-background"));
    }

    #[test]
    fn midnight_edits_in_the_theme_file_reach_the_palette() {
        let css = format!(
            "{MIDNIGHT_THEME}\n:root {{ --bg-4: #101010; --accent-2: oklch(70% 0.1 30); }}\n"
        );
        let r = import(&css);
        assert_eq!(r.colors["background-base-low"], "#101010");
        assert_eq!(r.colors["background-brand"], "#d58679");
        // `color-mix` follows the edited accent, keeping its alpha.
        assert_eq!(r.colors["mention-background"], "#d586791a");
        // `--colors: off` is Midnight's switch back to Discord's own colours.
        let off = import(&format!("{MIDNIGHT_THEME}\n:root {{ --colors: off; }}\n"));
        assert!(off.colors.is_empty(), "{:?}", off.colors);
    }

    #[test]
    fn a_theme_that_does_not_import_midnight_gets_none_of_its_rules() {
        let r = import(":root { --bg-4: #101010; --text-3: #fff; }");
        assert!(r.colors.is_empty());
    }

    #[test]
    fn color_functions_in_a_plain_theme_are_stored_as_hex() {
        let r = import(
            ":root { --accent: oklch(70% 0.1 215); --text-link: var(--accent); \
             --text-muted: color-mix(in srgb, #ffffff, transparent 50%); \
             --status-danger: var(--missing, hsl(0 70% 50% / 0.5)); }",
        );
        assert_eq!(r.colors["text-link"], "#46aec5");
        assert_eq!(r.colors["text-muted"], "#ffffff80");
        assert_eq!(r.colors["status-danger"], "hsl(0 70% 50% / 0.5)");
        assert!(r.bad.is_empty() && r.unsupported.is_empty(), "{r:?}");
    }

    /// `text` split before its `[elements]` table: the generated part (header and `[colors]`),
    /// and the hand-written table with everything after it, which regeneration keeps.
    fn split_elements(text: &str) -> (&str, &str) {
        text.find("\n[elements]\n")
            .map_or((text, ""), |at| (&text[..=at], &text[at + 1..]))
    }

    #[test]
    fn the_shipped_midnight_theme_is_what_the_import_makes() {
        let want = with_readable_notice(&midnight_import_toml());
        let (generated, elements) = split_elements(MIDNIGHT_TOML);
        if std::env::var_os("PHOECORD_REGEN_MIDNIGHT").is_some() {
            let header = generated
                .lines()
                .take_while(|l| l.starts_with('#'))
                .map(|l| format!("{l}\n"))
                .collect::<String>();
            let elements = if elements.is_empty() {
                String::new()
            } else {
                format!("\n{elements}")
            };
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../themes/midnight.toml");
            std::fs::write(path, format!("{header}\n{want}{elements}")).unwrap();
        }
        assert_eq!(
            without_header(generated).trim(),
            want.trim(),
            "run the tests once with PHOECORD_REGEN_MIDNIGHT=1 to rewrite themes/midnight.toml"
        );
        assert!(
            elements.starts_with("[elements]\n"),
            "themes/midnight.toml keeps its [elements] table after [colors]"
        );
    }

    #[test]
    fn regenerating_midnight_keeps_its_elements_table() {
        let text = "# head\n\nname = \"M\"\n\n[colors]\na = \"#000\"\n\n[elements]\ncss = 'x'\n";
        let (generated, elements) = split_elements(text);
        assert!(generated.ends_with("a = \"#000\"\n\n"));
        assert_eq!(elements, "[elements]\ncss = 'x'\n");
        assert_eq!(split_elements("[colors]\n"), ("[colors]\n", ""));
    }

    // --- system24 (refact0r, MIT), its Discord Phoenix version ---

    const SYSTEM24_THEME: &str = include_str!("system24/system24.theme.css");
    const SYSTEM24_TOML: &str = include_str!("../../../../themes/system24.toml");

    #[test]
    fn params_take_their_defaults() {
        let css = "/**\n * @param bg_1 color #303030 a\n * @param bg_10 color #ffffff b\n */\n\
                   :root { --background-base-low: var(--param-bg_1); \
                   --border-subtle: var(--param-bg_10)33; --text-muted: var(--param-nope); }";
        let r = import(css);
        assert_eq!(r.colors["background-base-low"], "#303030");
        assert_eq!(r.colors["border-subtle"], "#ffffff33");
        assert!(!r.colors.contains_key("text-muted"));
    }

    #[test]
    fn system24_reads_cleanly() {
        let r = import(SYSTEM24_THEME);
        assert!(r.bad.is_empty(), "{:?}", r.bad);
        assert!(r.placeholders.is_empty());
        // Its own element-rule palette (`--system24-*`) is no token; nothing else is left over.
        assert!(
            r.unsupported.iter().all(|v| v.starts_with("--system24-")),
            "{:?}",
            r.unsupported
        );
        assert_eq!(r.colors["background-base-low"], "#141414");
        assert_eq!(r.colors["border-subtle"], "#6f6f6f33");
        assert_eq!(r.colors["text-link"], "#c598e7");
    }

    #[test]
    fn the_shipped_system24_theme_is_what_the_import_makes() {
        let want = with_readable_notice(&import(SYSTEM24_THEME).to_toml("system24"));
        let (generated, elements) = split_elements(SYSTEM24_TOML);
        if std::env::var_os("PHOECORD_REGEN_SYSTEM24").is_some() {
            let header = generated
                .lines()
                .take_while(|l| l.starts_with('#'))
                .map(|l| format!("{l}\n"))
                .collect::<String>();
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../themes/system24.toml");
            std::fs::write(path, format!("{header}\n{want}\n{elements}")).unwrap();
        }
        assert_eq!(
            without_header(generated).trim(),
            want.trim(),
            "run the tests once with PHOECORD_REGEN_SYSTEM24=1 to rewrite themes/system24.toml"
        );
        assert!(
            elements.starts_with("[elements]\n"),
            "themes/system24.toml keeps its [elements] table after [colors]"
        );
    }
}
