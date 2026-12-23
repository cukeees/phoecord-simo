//! Theme engine (Phase 2, task 2.3.1), first part: the `theme.toml` format and live reload.
//!
//! A theme is a flat map of Phoenix palette tokens to colours, read from `theme.toml`:
//!
//! ```toml
//! name = "Midnight"
//!
//! [colors]
//! background-base-low = "#1e1f22"
//! text-default = "hsla(220, 13%, 91%, 1)"
//! text-link = "rgba(0, 168, 252, 1)"
//! ```
//!
//! A key must be one of the 749 real token names ([`tokens`]); any other key is skipped and
//! reported, like every bad entry, and the rest of the file still applies. Colours become [`Hsla`]
//! (hue, saturation, lightness, alpha, each `0.0..=1.0`), the colour type GPUI's palette uses
//! (`docs/research/gpui.md` §1).
//!
//! [`ThemeWatcher`] polls the file every [`POLL_INTERVAL`] and hands back the new theme when it
//! changed: "editing `theme.toml` changes the colours within 2 seconds".
//!
//! `themes/default.toml` is a true no-op: the client's own default values are not known yet (the
//! first live dump of 2.3.1's hook will show them), so it sets nothing rather than wrong colours.
//! `light.toml` and `high-contrast.toml` set real tokens.
//!
//! The anchor and the palette's own layout were found by `phoecord-recon` ("ManaTheme's colour
//! fields found", 2026-11-27): [`crate::locators::theme::find`] locates the accessor
//! (`App::global::<ManaTheme>()`); [`tokens`] has the 749 real token names, sorted in the order
//! the live palette indexes by (`u32 colours[749]`, `byte_offset = 4 * token_index`); and
//! [`crate::hooks::theme`] chases the accessor's return value to the live palette and writes a
//! loaded [`Theme`]'s colours into it by token name, from a detour on the accessor.

#[cfg(test)]
mod builtin_101989;
#[cfg(test)]
mod clearvision_elements;
mod css_color;
#[cfg(test)]
mod cyberpunk_elements;
pub mod elements;
pub mod import;
#[cfg(test)]
mod midnight_elements;
#[cfg(test)]
mod modern_glass_elements;
mod parse;
pub mod remap;
pub mod serve;
#[cfg(test)]
mod system24_elements;
pub mod tint;
pub mod tokens;

pub use parse::{ColorError, parse_color};
pub use remap::Remap;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

/// How often [`ThemeWatcher`] looks at the file.
pub const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Looks at the theme file now instead of at the watcher's next poll.
///
/// The themes picker writes `theme.toml` and the page is drawn again at once, but the watcher saw
/// the file up to [`POLL_INTERVAL`] later and asked for no frame: the theme went in at the
/// *next* draw, usually the next click, so the picker showed the theme picked before the current
/// one. The live reload registers its own poll here ([`Reload::set`]); the picker calls
/// [`Reload::now`] after it writes the file, so the theme is waiting before the frame the click
/// draws. The watcher shares that poll, so it does not apply the same file a second time.
pub struct Reload(OnceLock<Box<dyn Fn() + Send + Sync>>);

impl Reload {
    pub const fn new() -> Reload {
        Reload(OnceLock::new())
    }

    /// Registers the poll; `false` when one is registered already (the first one stays).
    pub fn set(&self, poll: Box<dyn Fn() + Send + Sync>) -> bool {
        self.0.set(poll).is_ok()
    }

    /// Runs the registered poll; nothing without one (no live reload, or not on Windows).
    pub fn now(&self) {
        if let Some(poll) = self.0.get() {
            poll();
        }
    }
}

impl Default for Reload {
    fn default() -> Reload {
        Reload::new()
    }
}

/// The live reload's [`Reload`], registered by `entry.rs`'s `watch_theme`.
pub static RELOAD: Reload = Reload::new();

/// The user's theme file: `theme.toml` next to `config.toml`. The themes picker (2.3.22) chooses
/// what is in it. The hook is put on whether or not the file exists ([`Theme::at_start`]), so a
/// first pick applies without a restart (2.3.22).
pub fn user_theme_path(config: &Path) -> PathBuf {
    config.with_file_name("theme.toml")
}

/// A colour as GPUI keeps it: hue, saturation, lightness and alpha, each `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsla {
    pub h: f32,
    pub s: f32,
    pub l: f32,
    pub a: f32,
}

impl Hsla {
    /// Packs this colour the way Phoenix's palette stores it (`phoecord-recon`, "ManaTheme's
    /// colour fields found", 2026-11-27): `0xRRGGBBAA` as a native `u32` — red in the top byte,
    /// alpha in the low byte.
    pub fn to_packed_rgba(self) -> u32 {
        let [r, g, b, a] = parse::hsla_to_rgb8(self);
        u32::from_be_bytes([r, g, b, a])
    }
}

/// A loaded theme.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Theme {
    /// `name`, or the file name without `.toml`.
    pub name: String,
    /// Phoenix palette token name → colour, sorted by name.
    pub colors: BTreeMap<String, Hsla>,
    /// `[remap]`: colours outside the palette, hex → hex (3.1.4, [`remap`]).
    pub remap: Remap,
    /// `[background]`: a picture drawn behind the client (3.1.4).
    pub background: Option<Background>,
    /// ClientTheme's colour (2.4.15, [`tint`]): not read from the file but set by the loader from
    /// the plugin's setting. The client's grey shades are recoloured from it, and the file's own
    /// `[colors]` still win over them.
    pub tint: Option<tint::Tint>,
    /// `[elements]`: CSS rules that style the client's elements ([`elements`],
    /// `docs/element-rules.md`); `None` without the table or when it holds no rule and no
    /// `@font-face`.
    pub elements: Option<Arc<elements::Elements>>,
    /// The folder `[elements]`' `file` and its `@font-face` `url()`s resolve against: the theme
    /// file's own.
    pub elements_dir: Option<PathBuf>,
}

/// The most `[elements]` problems a theme reports.
const MOST_ELEMENT_PROBLEMS: usize = 100;

/// `[elements]` of `theme.toml`:
///
/// ```toml
/// [elements]
/// file = "islands.elements.css"   # optional: read first, next to theme.toml
/// css = '''
/// #sidebar-nav, #user-panels { border-radius: 16px; border: 1px solid #ffffff22; }
/// '''
/// ```
///
/// `var()` reads `palette` (the `[colors]` tokens as `--name`) under the CSS's own variables.
fn read_elements(
    table: &toml::Table,
    text: &str,
    base: Option<&Path>,
    palette: &BTreeMap<String, String>,
    problems: &mut Vec<Problem>,
) -> Option<Arc<elements::Elements>> {
    let mut problem = |reason: String| {
        problems.push(Problem {
            key: "elements".into(),
            reason,
        })
    };
    for key in table
        .keys()
        .filter(|k| !matches!(k.as_str(), "css" | "file"))
    {
        problem(format!("unknown key `{key}` (only `css` and `file`)"));
    }
    // Each text read, and how its problems are named: the file's name, or the line `css`'s
    // first line is on in theme.toml.
    let mut texts = Vec::new();
    let mut sources: Vec<(Option<String>, usize)> = Vec::new();
    match table.get("file") {
        None => {}
        Some(toml::Value::String(name)) if is_network_path(name) => {
            problem(format!("file: {} is on another computer", name.trim()));
        }
        Some(toml::Value::String(name)) if !name.trim().is_empty() => {
            let path = PathBuf::from(name.trim());
            let path = match base {
                Some(dir) if path.is_relative() => dir.join(path),
                _ => path,
            };
            match std::fs::read_to_string(&path) {
                Ok(css) => {
                    texts.push(css);
                    sources.push((Some(name.trim().to_owned()), 0));
                }
                Err(e) => problem(format!("file: cannot read {}: {e}", path.display())),
            }
        }
        Some(_) => problem("file: a file name, e.g. \"islands.elements.css\"".into()),
    }
    match table.get("css") {
        None => {}
        Some(toml::Value::String(css)) => {
            texts.push(css.clone());
            sources.push((None, css_first_line(text).saturating_sub(1)));
        }
        Some(_) => problem("css: CSS text, e.g. css = '''#sidebar-nav { gap: 4px; }'''".into()),
    }
    if texts.is_empty() {
        return None;
    }
    let read = elements::Elements::parse(&texts, palette);
    for p in read.problems.iter().take(MOST_ELEMENT_PROBLEMS) {
        let (file, offset) = &sources[p.text];
        problem(match file {
            Some(file) => format!("{file}: line {}: {}", p.line, p.why),
            None => format!("line {}: {}", p.line + offset, p.why),
        });
    }
    (!read.is_empty()).then(|| Arc::new(read))
}

/// The line of `theme.toml` that `[elements]`' `css` text starts on, counted from 1: the line
/// after `css = '''` when the string opens a line of its own, as TOML drops that newline, or the
/// key's own line.
fn css_first_line(text: &str) -> usize {
    let mut inside = false;
    for (number, line) in (1..).zip(text.lines()) {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line.trim_end_matches(|c: char| c != ']') == "[elements]";
            continue;
        }
        let Some(value) = line
            .strip_prefix("css")
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix('='))
            .map(str::trim)
        else {
            continue;
        };
        if inside {
            let opens_alone = ["'''", "\"\"\""].iter().any(|quote| {
                value
                    .strip_prefix(quote)
                    .is_some_and(|rest| rest.trim().is_empty())
            });
            return number + usize::from(opens_alone);
        }
    }
    1
}

/// Whether `path`, as a theme writes it, names another computer (`\\server\share\x.png`) or a
/// device. Windows signs the user in to that computer to read it, so whoever made the theme
/// would be sent the user's sign-in proof; a theme's files are the user's own.
pub fn is_network_path(path: &str) -> bool {
    let slash = |b: &u8| matches!(b, b'/' | b'\\');
    let b = path.trim().as_bytes();
    b.first().is_some_and(slash) && b.get(1).is_some_and(|c| slash(c) || *c == b'?')
}

/// `[background]` of `theme.toml`:
///
/// ```toml
/// [background]
/// image = "midnight.png"   # next to theme.toml or in the themes folder, or an absolute path
/// image = "https://example.com/picture.jpg"   # or an https link
/// fit = "cover"   # or "contain": bars where its shape is not the window's
/// ```
///
/// The picture is drawn as it is: the setup's "Save to PhoeCord" bakes the theme's blur and
/// brightness into it, since Phoenix cannot blur (docs/phase-3/ai/ledger.md, 3.1.4). The client's
/// surfaces cover it unless the theme makes their background tokens translucent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Background {
    /// The picture: a file, or an `https` link.
    pub image: Picture,
    /// How it fits the window (`fit`, default [`BackgroundFit::Cover`]).
    pub fit: BackgroundFit,
}

/// How a [`Background`] picture fits the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackgroundFit {
    /// Fills the window, cut where its shape is not the window's (CSS `background-size: cover`).
    #[default]
    Cover,
    /// Shown whole, with bars where its shape is not the window's (CSS `contain`).
    Contain,
}

/// Where a [`Background`] picture comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picture {
    /// A file, resolved against the theme file's folder; served by the loader's loopback server
    /// ([`serve`]).
    File(PathBuf),
    /// An `https` link the client's image element loads itself, as it loads avatars and banners
    /// ([`is_picture_link`]).
    Url(String),
}

/// Whether `url` is a link the client's image element is given: `https`, at most 2048 bytes, no
/// spaces or control characters (the rules plugins' pictures follow, `hooks::image::takes`).
pub fn is_picture_link(url: &str) -> bool {
    url.strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty())
        && url.len() <= 2048
        && !url.bytes().any(|b| b.is_ascii_control() || b == b' ')
}

impl std::fmt::Display for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Picture::File(path) => write!(f, "{}", path.display()),
            Picture::Url(url) => f.write_str(url),
        }
    }
}

/// Picture formats the background accepts (what the client's image element decodes).
pub const BACKGROUND_FORMATS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];

impl Background {
    fn from_table(
        table: &toml::Table,
        base: Option<&Path>,
        problems: &mut Vec<Problem>,
    ) -> Option<Background> {
        let mut problem = |key: &str, reason: &str| {
            problems.push(Problem {
                key: format!("background.{key}"),
                reason: reason.into(),
            })
        };
        for key in table.keys().filter(|k| *k != "image" && *k != "fit") {
            problem(key, "unknown key (only `image` and `fit`)");
        }
        let fit = match table.get("fit") {
            None => BackgroundFit::Cover,
            Some(toml::Value::String(s)) if s.trim().eq_ignore_ascii_case("cover") => {
                BackgroundFit::Cover
            }
            Some(toml::Value::String(s)) if s.trim().eq_ignore_ascii_case("contain") => {
                BackgroundFit::Contain
            }
            Some(_) => {
                problem("fit", "\"cover\" or \"contain\"");
                BackgroundFit::Cover
            }
        };
        let image = match table.get("image") {
            None => return None,
            Some(toml::Value::String(s)) if s.trim().starts_with("https://") => {
                let url = s.trim();
                if !is_picture_link(url) {
                    problem("image", "not a link the client loads (https, no spaces)");
                    return None;
                }
                return Some(Background {
                    image: Picture::Url(url.to_string()),
                    fit,
                });
            }
            Some(toml::Value::String(s)) if is_network_path(s) => {
                problem(
                    "image",
                    "a picture on another computer: copy it next to the theme",
                );
                return None;
            }
            Some(toml::Value::String(s)) if !s.trim().is_empty() => PathBuf::from(s.trim()),
            Some(_) => {
                problem(
                    "image",
                    "a file name, e.g. \"background.png\", or an https link",
                );
                return None;
            }
        };
        let known = image
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| BACKGROUND_FORMATS.contains(&e.to_ascii_lowercase().as_str()));
        if !known {
            problem("image", "not a picture (png, jpg, webp or gif)");
            return None;
        }
        let image = match base {
            Some(dir) if image.is_relative() => dir.join(image),
            _ => image,
        };
        Some(Background {
            image: Picture::File(image),
            fit,
        })
    }
}

/// An entry of `theme.toml` that was skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The key under `[colors]`, or the top-level key.
    pub key: String,
    pub reason: String,
}

/// Why a theme file could not be read at all.
#[derive(Debug)]
pub enum ThemeError {
    Io(std::io::Error),
    /// Not TOML, or `colors` is not a table.
    Format(String),
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThemeError::Io(e) => write!(f, "cannot read the theme: {e}"),
            ThemeError::Format(e) => write!(f, "not a theme file: {e}"),
        }
    }
}

impl std::error::Error for ThemeError {}

/// Whether `key` can be a palette field name.
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
}

impl Theme {
    /// Read a theme from TOML text; `fallback_name` names it when the file has no `name`.
    pub fn from_toml(text: &str, fallback_name: &str) -> Result<(Theme, Vec<Problem>), ThemeError> {
        Theme::from_toml_at(text, fallback_name, None)
    }

    /// As [`Theme::from_toml`], with `[background]`'s relative paths resolved against `base`
    /// (the theme file's folder).
    pub fn from_toml_at(
        text: &str,
        fallback_name: &str,
        base: Option<&Path>,
    ) -> Result<(Theme, Vec<Problem>), ThemeError> {
        let table: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| ThemeError::Format(e.message().to_string()))?;
        let mut problems = Vec::new();
        let name = match table.get("name") {
            Some(toml::Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
            Some(_) => {
                problems.push(Problem {
                    key: "name".into(),
                    reason: "not a text".into(),
                });
                fallback_name.to_string()
            }
            None => fallback_name.to_string(),
        };
        for key in table.keys() {
            if !matches!(
                key.as_str(),
                "name" | "colors" | "remap" | "background" | "elements"
            ) {
                problems.push(Problem {
                    key: key.clone(),
                    reason: "unknown key (only `name`, `[colors]`, `[remap]`, `[background]` \
                             and `[elements]`)"
                        .into(),
                });
            }
        }
        let mut colors = BTreeMap::new();
        // The tokens as `var()` in `[elements]` reads them.
        let mut palette = BTreeMap::new();
        match table.get("colors") {
            None => {}
            Some(toml::Value::Table(entries)) => {
                for (key, value) in entries {
                    let problem = |reason: String| Problem {
                        key: key.clone(),
                        reason,
                    };
                    if !valid_key(key) {
                        problems.push(problem(
                            "not a field name (lower case, digits, `_`, `.`, `-`)".into(),
                        ));
                        continue;
                    }
                    if tokens::token_index(key).is_none() {
                        problems.push(problem(
                            "not a Phoenix palette token (skipped; see docs/plugins/themes.md)"
                                .into(),
                        ));
                        continue;
                    }
                    match value {
                        toml::Value::String(s) => match parse_color(s) {
                            Ok(c) => {
                                colors.insert(key.clone(), c);
                                palette.insert(format!("--{key}"), s.trim().to_owned());
                            }
                            Err(e) => problems.push(problem(e.to_string())),
                        },
                        _ => problems.push(problem("a colour is text, e.g. \"#1e1f22\"".into())),
                    }
                }
            }
            Some(_) => return Err(ThemeError::Format("`colors` must be a table".into())),
        }
        let remap = match table.get("remap") {
            None => Remap::default(),
            Some(toml::Value::Table(t)) => Remap::from_table(t, &mut problems),
            Some(_) => return Err(ThemeError::Format("`remap` must be a table".into())),
        };
        let background = match table.get("background") {
            None => None,
            Some(toml::Value::Table(t)) => Background::from_table(t, base, &mut problems),
            Some(_) => return Err(ThemeError::Format("`background` must be a table".into())),
        };
        let elements = match table.get("elements") {
            None => None,
            Some(toml::Value::Table(t)) => read_elements(t, text, base, &palette, &mut problems),
            Some(_) => return Err(ThemeError::Format("`elements` must be a table".into())),
        };
        let elements_dir = elements.as_ref().and(base.map(Path::to_path_buf));
        Ok((
            Theme {
                name,
                colors,
                remap,
                background,
                tint: None,
                elements,
                elements_dir,
            },
            problems,
        ))
    }

    /// Read a theme file.
    pub fn load(path: &Path) -> Result<(Theme, Vec<Problem>), ThemeError> {
        #[cfg(feature = "dll")]
        let themes = Some(
            phoecord_transport::config::Paths::resolve()
                .data
                .join("themes"),
        );
        // Only the client's loader draws the picture.
        #[cfg(not(feature = "dll"))]
        let themes: Option<PathBuf> = None;
        Theme::load_with(path, themes.as_deref())
    }

    /// [`Theme::load`], a picture that is not next to the file looked for in `themes`: the picker
    /// copies only the theme file out of PhoeCord's themes folder, and what the setup saves
    /// ("Save to PhoeCord") keeps its picture there.
    fn load_with(path: &Path, themes: Option<&Path>) -> Result<(Theme, Vec<Problem>), ThemeError> {
        let text = std::fs::read_to_string(path).map_err(ThemeError::Io)?;
        let fallback = path
            .file_stem()
            .map_or_else(|| "theme".into(), |s| s.to_string_lossy().into_owned());
        let (mut theme, problems) = Theme::from_toml_at(&text, &fallback, path.parent())?;
        if let Some(Background {
            image: Picture::File(file),
            ..
        }) = &mut theme.background
            && let Some(themes) = themes
            && !file.is_file()
            && let Some(name) = path.parent().and_then(|dir| file.strip_prefix(dir).ok())
        {
            let there = themes.join(name);
            if there.is_file() {
                *file = there;
            }
        }
        Ok((theme, problems))
    }

    /// The theme the hook starts with: the file at `path`, or an empty theme (the client's own
    /// colours) when there is no file yet. The hook goes on either way and the watcher picks up
    /// the file when the themes picker writes it, so the first pick applies without a restart
    /// (2.3.22). A file that is there but cannot be read or parsed is an empty theme too, with the
    /// reason as its problem: the hook goes on, so mending the file or picking a theme applies.
    pub fn at_start(path: &Path) -> (Theme, Vec<Problem>) {
        match Theme::load(path) {
            Ok(read) => read,
            Err(ThemeError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                (Theme::default(), Vec::new())
            }
            Err(e) => {
                let problem = Problem {
                    key: "not applied".into(),
                    reason: e.to_string(),
                };
                (Theme::default(), vec![problem])
            }
        }
    }
}

/// Watches one theme file and reloads it when it changes.
pub struct ThemeWatcher {
    path: PathBuf,
    /// Modification time and length last seen; `None` before the first look or while missing.
    seen: Option<(SystemTime, u64)>,
}

/// What [`ThemeWatcher::poll`] found.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Change {
    /// The file is new or changed: the theme, or why it could not be read.
    Loaded(Result<(Theme, Vec<Problem>), String>),
    /// The file was there and is gone: go back to the client's own colours.
    Removed,
}

impl ThemeWatcher {
    pub fn new(path: impl Into<PathBuf>) -> ThemeWatcher {
        ThemeWatcher {
            path: path.into(),
            seen: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Watches `path` from now on. The next [`ThemeWatcher::poll`] loads it, or says it is gone.
    pub fn follow(&mut self, path: PathBuf) {
        self.path = path;
        self.seen = Some((SystemTime::UNIX_EPOCH, u64::MAX));
    }

    /// Look at the file once (call every [`POLL_INTERVAL`]); `None` when nothing changed.
    pub fn poll(&mut self) -> Option<Change> {
        let stamp = std::fs::metadata(&self.path)
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        match (stamp, self.seen) {
            (None, None) => None,
            (None, Some(_)) => {
                self.seen = None;
                Some(Change::Removed)
            }
            (Some(now), Some(before)) if now == before => None,
            (Some(now), _) => {
                self.seen = Some(now);
                Some(Change::Loaded(
                    Theme::load(&self.path).map_err(|e| e.to_string()),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hsla(h: f32, s: f32, l: f32, a: f32) -> Hsla {
        Hsla { h, s, l, a }
    }

    #[test]
    fn a_theme_reads_no_file_of_another_computer() {
        for path in [
            r"\\server\share\x.png",
            "//server/share/x.png",
            r"\/server\share\x.png",
            r" \\server@80\x.png",
            r"\\?\UNC\server\share\x.png",
            r"\??\UNC\server\share\x.png",
        ] {
            assert!(is_network_path(path), "{path}");
            let text = format!("[background]\nimage = '{path}'\n[elements]\nfile = '{path}'\n");
            let (theme, problems) = Theme::from_toml(&text, "t").unwrap();
            assert!(theme.background.is_none() && theme.elements.is_none());
            assert_eq!(problems.len(), 2, "{problems:?}");
        }
        for path in [
            "x.png",
            r"C:\pictures\x.png",
            "/home/a/x.png",
            r"\x.png",
            "a//b.png",
        ] {
            assert!(!is_network_path(path), "{path}");
        }
    }

    #[test]
    fn reads_a_theme_and_reports_bad_entries() {
        let (theme, problems) = Theme::from_toml(
            r##"
            name = "Midnight"
            extra = 1
            [colors]
            background-base-low = "#000000"
            text-default = "hsla(0, 0%, 100%, 0.5)"
            text-link = "#fff"
            Border = "#123456"
            border = "pink"
            border-normal = "pink"
            text-muted = 5
            "##,
            "file",
        )
        .unwrap();
        assert_eq!(theme.name, "Midnight");
        assert_eq!(theme.colors.len(), 3);
        assert_eq!(
            theme.colors["background-base-low"],
            hsla(0.0, 0.0, 0.0, 1.0)
        );
        assert_eq!(theme.colors["text-default"], hsla(0.0, 0.0, 1.0, 0.5));
        assert_eq!(theme.colors["text-link"], hsla(0.0, 0.0, 1.0, 1.0));
        let keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["extra", "Border", "border", "border-normal", "text-muted"]
        );
    }

    #[test]
    fn a_name_that_is_not_a_phoenix_token_is_skipped_and_reported() {
        let (theme, problems) =
            Theme::from_toml("[colors]\nbackground = \"#000\"\nwhite = \"#fff\"\n", "t").unwrap();
        assert_eq!(theme.colors.keys().collect::<Vec<_>>(), ["white"]);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].key, "background");
        assert!(problems[0].reason.contains("not a Phoenix palette token"));
    }

    /// The shipped `themes/default.toml` (task 2.3.1) is a real no-op: it loads with no problem
    /// and sets nothing, until the client's own defaults are read (2.5.1).
    #[test]
    fn the_shipped_default_theme_is_a_no_op() {
        let text = include_str!("../../../../themes/default.toml");
        let (theme, problems) = Theme::from_toml(text, "default").unwrap();
        assert_eq!(theme.name, "Discord (default)");
        assert!(problems.is_empty(), "{problems:?}");
        assert!(theme.colors.is_empty(), "{:?}", theme.colors);
    }

    /// The two other built-in themes (2.3.2) load with every key a real Phoenix token.
    #[test]
    fn the_shipped_light_and_high_contrast_themes_use_real_tokens() {
        for (text, name) in [
            (
                include_str!("../../../../themes/light.toml"),
                "Discord Light",
            ),
            (
                include_str!("../../../../themes/high-contrast.toml"),
                "High Contrast",
            ),
        ] {
            let (theme, problems) = Theme::from_toml(text, "x").unwrap();
            assert_eq!(theme.name, name);
            assert!(problems.is_empty(), "{name}: {problems:?}");
            assert!(theme.colors.len() >= 10, "{name}");
            for key in theme.colors.keys() {
                assert!(tokens::token_index(key).is_some(), "{name}: {key}");
            }
        }
    }

    /// The two palette-wide built-in themes paint every main surface, not only the chat: the
    /// three `background-base-*` (rail, channel list, title bar, chat, members) and the chat
    /// input, menus and selected row, so one side of the window cannot stay the client's own grey.
    #[test]
    fn the_shipped_light_and_high_contrast_themes_cover_every_main_surface() {
        const SURFACES: [&str; 12] = [
            "background-base-low",
            "background-base-lower",
            "background-base-lowest",
            "background-surface-high",
            "background-surface-higher",
            "background-surface-highest",
            "background-secondary-alt",
            "chat-input-background",
            "channeltextarea-background",
            "input-background-default",
            "interactive-background-hover",
            "interactive-background-selected",
        ];
        for (text, name) in [
            (include_str!("../../../../themes/light.toml"), "light"),
            (
                include_str!("../../../../themes/high-contrast.toml"),
                "high-contrast",
            ),
        ] {
            let (theme, _) = Theme::from_toml(text, "x").unwrap();
            for key in SURFACES {
                assert!(theme.colors.contains_key(key), "{name} misses {key}");
            }
        }
    }

    /// WCAG contrast of two opaque tokens of `theme`.
    fn contrast(theme: &Theme, text: &str, back: &str) -> f64 {
        let light = |key: &str| {
            let [r, g, b, _] = parse::hsla_to_rgb8(theme.colors[key]).map(|v| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(text), light(back));
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_on_coloured_backgrounds_and_the_plain_themes_is_readable() {
        macro_rules! built_in {
            ($id:literal) => {
                Theme::from_toml(
                    include_str!(concat!("../../../../themes/", $id, ".toml")),
                    $id,
                )
                .unwrap()
                .0
            };
        }
        let check = |theme: &Theme, text: &str, back: &str, least: f64| {
            let got = contrast(theme, text, back);
            assert!(got >= least, "{}: {text} on {back}: {got:.2}", theme.name);
        };
        for theme in [built_in!("midnight"), built_in!("system24")] {
            check(
                &theme,
                "notice-text-critical",
                "notice-background-critical",
                4.5,
            );
        }
        for theme in [
            built_in!("catppuccin-mocha"),
            built_in!("catppuccin-macchiato"),
            built_in!("catppuccin-frappe"),
        ] {
            check(
                &theme,
                "badge-notification-text",
                "badge-notification-background",
                4.5,
            );
            for state in ["default", "hover", "active"] {
                // Frappé's pressed blue is the darkest: 4.05.
                let least = if state == "active" { 4.0 } else { 4.5 };
                for control in ["control-primary", "control-connected"] {
                    for on in ["text", "icon"] {
                        check(
                            &theme,
                            &format!("{control}-{on}-{state}"),
                            &format!("{control}-background-{state}"),
                            least,
                        );
                    }
                }
            }
        }
        let contrasty = built_in!("high-contrast");
        for state in ["default", "hover", "active"] {
            let back = format!("control-primary-background-{state}");
            check(
                &contrasty,
                &format!("control-primary-text-{state}"),
                &back,
                7.0,
            );
        }
        for (theme, least) in [(contrasty, 7.0), (built_in!("light"), 4.5)] {
            for text in [
                "text-strong",
                "text-subtle",
                "chat-text-muted",
                "channels-default",
                "redesign-channel-name-text",
                "interactive-text-default",
                "interactive-text-hover",
                "interactive-text-active",
                "icon-default",
                "input-text-default",
                "input-placeholder-text-default",
                "channel-text-area-placeholder",
                "text-code",
            ] {
                for back in [
                    "background-base-lower",
                    "background-base-lowest",
                    "background-surface-highest",
                    "input-background-default",
                    "interactive-background-selected",
                    "background-code",
                ] {
                    check(&theme, text, back, least);
                }
            }
        }
    }

    #[test]
    fn the_user_theme_sits_next_to_the_config() {
        assert_eq!(
            user_theme_path(Path::new("cfg/phoecord/config.toml")),
            Path::new("cfg/phoecord/theme.toml")
        );
    }

    #[test]
    fn at_start_a_missing_or_broken_file_is_an_empty_theme() {
        let dir = std::env::temp_dir().join(format!("phoecord-theme-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("theme.toml");

        let (theme, problems) = Theme::at_start(&path);
        assert_eq!(theme, Theme::default());
        assert!(problems.is_empty());

        std::fs::write(&path, "name = \"Mine\"\n[colors]\nwhite = \"#000\"\n").unwrap();
        let (theme, _) = Theme::at_start(&path);
        assert_eq!(theme.name, "Mine");
        assert_eq!(theme.colors.len(), 1);

        std::fs::write(&path, "not toml [").unwrap();
        let (theme, problems) = Theme::at_start(&path);
        assert_eq!(theme, Theme::default());
        assert_eq!(problems.len(), 1, "{problems:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Save to PhoeCord" puts `<id>.bg.png` beside `<id>.toml` in the themes folder; the picked
    /// theme is a copy next to `config.toml`, without the picture.
    #[test]
    fn a_picked_themes_picture_is_found_in_the_themes_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (cfg, themes) = (dir.path().join("cfg"), dir.path().join("themes"));
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&themes).unwrap();
        let path = cfg.join("theme.toml");
        std::fs::write(&path, "[background]\nimage = \"mine.bg.png\"\n").unwrap();
        let picture = || {
            let (theme, _) = Theme::load_with(&path, Some(&themes)).unwrap();
            theme.background.unwrap().image
        };
        // Nowhere: the place the documentation names is the one the log then gives.
        assert_eq!(picture(), Picture::File(cfg.join("mine.bg.png")));
        std::fs::write(themes.join("mine.bg.png"), b"x").unwrap();
        assert_eq!(picture(), Picture::File(themes.join("mine.bg.png")));
        // One next to the theme file wins.
        std::fs::write(cfg.join("mine.bg.png"), b"x").unwrap();
        assert_eq!(picture(), Picture::File(cfg.join("mine.bg.png")));
    }

    #[test]
    fn a_file_without_a_name_or_colors_still_loads() {
        let (theme, problems) = Theme::from_toml("", "plain").unwrap();
        assert_eq!(theme.name, "plain");
        assert!(theme.colors.is_empty() && problems.is_empty());
        assert!(Theme::from_toml("colors = 5", "x").is_err());
        assert!(Theme::from_toml("not toml [", "x").is_err());
    }

    #[test]
    fn reload_runs_the_registered_poll_and_nothing_without_one() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let reload = Reload::new();
        reload.now();
        let polls = Arc::new(AtomicUsize::new(0));
        let counted = polls.clone();
        assert!(reload.set(Box::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        })));
        assert!(!reload.set(Box::new(|| panic!("a second poll is never run"))));
        reload.now();
        reload.now();
        assert_eq!(polls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_shared_watcher_applies_a_picked_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        let mut watcher = ThemeWatcher::new(&path);
        assert!(watcher.poll().is_none());
        std::fs::write(&path, "name = \"Light\"\n").unwrap();
        // The picker's poll right after it wrote the file loads it...
        assert!(matches!(
            watcher.poll(),
            Some(Change::Loaded(Ok((ref t, _)))) if t.name == "Light"
        ));
        // ...so the background poll that shares the watcher does not load it again.
        assert!(watcher.poll().is_none());
    }

    #[test]
    fn a_watcher_told_to_follow_another_file_loads_it_or_says_it_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let (own, night) = (dir.path().join("theme.toml"), dir.path().join("night.toml"));
        std::fs::write(&night, "name = \"Night\"\n").unwrap();
        let mut w = ThemeWatcher::new(&own);
        assert!(w.poll().is_none());
        w.follow(night.clone());
        assert!(matches!(w.poll(), Some(Change::Loaded(Ok((t, _)))) if t.name == "Night"));
        assert!(w.poll().is_none());
        w.follow(own);
        assert!(matches!(w.poll(), Some(Change::Removed)));
        assert!(w.poll().is_none());
    }

    #[test]
    fn the_watcher_reports_new_changed_and_removed_files() {
        let dir = std::env::temp_dir().join(format!("phoecord-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("theme.toml");
        let _ = std::fs::remove_file(&path);
        let mut w = ThemeWatcher::new(&path);
        assert!(w.poll().is_none(), "missing from the start: nothing to do");

        std::fs::write(&path, "[colors]\nwhite = \"#000\"\n").unwrap();
        match w.poll() {
            Some(Change::Loaded(Ok((t, _)))) => assert_eq!(t.name, "theme"),
            other => panic!("{other:?}"),
        }
        assert!(w.poll().is_none(), "unchanged");

        // A different length is seen even within the file system's time resolution.
        std::fs::write(&path, "name = \"B\"\n[colors]\nwhite = \"#ffffff\"\n").unwrap();
        match w.poll() {
            Some(Change::Loaded(Ok((t, _)))) => assert_eq!(t.name, "B"),
            other => panic!("{other:?}"),
        }
        std::fs::write(&path, "colors = 7 # broken while typing\n").unwrap();
        assert!(matches!(w.poll(), Some(Change::Loaded(Err(_)))));

        std::fs::remove_file(&path).unwrap();
        assert!(matches!(w.poll(), Some(Change::Removed)));
        assert!(w.poll().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_remap_and_background_and_resolves_the_picture_next_to_the_file() {
        let base = Path::new("/themes");
        let (theme, problems) = Theme::from_toml_at(
            r##"
            name = "Night"
            [remap]
            "#1a1a1e" = "#101014"
            [background]
            image = "night.webp"
            "##,
            "file",
            Some(base),
        )
        .unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.remap.apply(0x1a1a1eff), 0x101014ff);
        assert_eq!(
            theme.background,
            Some(Background {
                image: Picture::File(base.join("night.webp")),
                fit: BackgroundFit::Cover,
            })
        );
    }

    #[test]
    fn a_background_can_be_an_https_link() {
        let (theme, problems) = Theme::from_toml_at(
            "[background]\nimage = \"https://example.com/a.jpg\"\n",
            "t",
            Some(Path::new("/themes")),
        )
        .unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            theme.background.unwrap().image,
            Picture::Url("https://example.com/a.jpg".into())
        );
        for bad in ["https://", "https://a b.jpg"] {
            let text = format!("[background]\nimage = \"{bad}\"\n");
            let (theme, problems) = Theme::from_toml(&text, "t").unwrap();
            assert_eq!(problems[0].key, "background.image", "{bad}");
            assert!(theme.background.is_none(), "{bad}");
        }
    }

    #[test]
    fn fit_is_cover_or_contain_and_a_bad_one_is_reported() {
        let fit = |text: &str| {
            let (theme, problems) = Theme::from_toml(text, "t").unwrap();
            (theme.background.unwrap().fit, problems)
        };
        let (f, p) = fit("[background]\nimage = \"a.png\"\n");
        assert_eq!((f, p.len()), (BackgroundFit::Cover, 0));
        let (f, p) = fit("[background]\nimage = \"a.png\"\nfit = \"contain\"\n");
        assert_eq!((f, p.len()), (BackgroundFit::Contain, 0));
        let (f, p) = fit("[background]\nimage = \"a.png\"\nfit = \"Cover\"\n");
        assert_eq!((f, p.len()), (BackgroundFit::Cover, 0));
        let (f, p) = fit("[background]\nimage = \"a.png\"\nfit = \"stretch\"\n");
        assert_eq!(
            (f, p[0].key.as_str()),
            (BackgroundFit::Cover, "background.fit")
        );
    }

    #[test]
    fn a_bad_background_is_reported_and_dropped() {
        for (text, key) in [
            ("[background]\nimage = \"notes.txt\"\n", "background.image"),
            ("[background]\nimage = 3\n", "background.image"),
            (
                "[background]\nimage = \"a.png\"\nblur = 4\n",
                "background.blur",
            ),
        ] {
            let (theme, problems) = Theme::from_toml(text, "t").unwrap();
            assert_eq!(problems[0].key, key, "{text}");
            if key == "background.blur" {
                assert!(theme.background.is_some());
            } else {
                assert!(theme.background.is_none());
            }
        }
        assert!(Theme::from_toml("background = 1\n", "t").is_err());
        assert!(Theme::from_toml("remap = 1\n", "t").is_err());
    }

    /// The sample of `docs/element-rules.md`: two containers rounded with a border, one of them
    /// recoloured under the pointer, read from `theme.toml`'s `[elements]`.
    #[test]
    fn reads_element_rules_from_the_elements_table() {
        use elements::props::{Block, Edges, Len, Prop};
        let text = r##"name = "Islands"

[colors]
background-base-low = "#102030"

[elements]
css = '''
#sidebar-nav, #user-panels { border-radius: 16px; border: 1px solid #ffffff22; }
#sidebar-nav:hover { border-color: #46aec5; }
#chat-pane { background: var(--background-base-low); colour: red; }
'''
"##;
        let (theme, problems) = Theme::from_toml_at(text, "t", Some(Path::new("/themes"))).unwrap();
        let elements = theme.elements.as_deref().expect("element rules");
        assert_eq!(theme.elements_dir.as_deref(), Some(Path::new("/themes")));
        let rules = &elements.dark.rules;
        assert_eq!(rules.len(), 4);
        for rule in &rules[..2] {
            assert_eq!(rule.block, Block::Set);
            for side in 0..4 {
                assert!(
                    rule.props
                        .contains(&Prop::Edge(Edges::Radius, side, Len::Px(16.0)))
                );
                assert!(
                    rule.props
                        .contains(&Prop::Edge(Edges::BorderWidth, side, Len::Px(1.0)))
                );
            }
            assert!(
                rule.props
                    .contains(&Prop::BorderColor(parse_color("#ffffff22").unwrap()))
            );
        }
        assert_eq!(rules[2].block, Block::Hover);
        assert_eq!(
            *rules[2].props,
            [Prop::BorderColor(parse_color("#46aec5").unwrap())]
        );
        assert_eq!(
            *rules[3].props,
            [Prop::Background(parse_color("#102030").unwrap())]
        );
        // `colour` is on the CSS's third line, line 10 of theme.toml.
        assert_eq!(
            problems,
            [Problem {
                key: "elements".into(),
                reason: "line 10: unknown property \"colour\"".into()
            }]
        );
    }

    #[test]
    fn element_rules_come_from_a_file_next_to_the_theme_first() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("islands.css"),
            ":root { --line: #333; }\n#a { gap: 1px; }\n#b { colour: red; }\n",
        )
        .unwrap();
        let text = "[elements]\nfile = \"islands.css\"\ncss = \"#c { border-color: var(--line); }\"\nextra = 1\n";
        let (theme, problems) = Theme::from_toml_at(text, "t", Some(dir.path())).unwrap();
        let elements = theme.elements.expect("element rules");
        assert_eq!(
            elements.dark.rules.len(),
            3,
            "#a, #b without its one declaration, #c"
        );
        let reasons = problems
            .iter()
            .map(|p| p.reason.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            reasons,
            [
                "unknown key `extra` (only `css` and `file`)",
                "islands.css: line 3: unknown property \"colour\""
            ]
        );
        let (theme, problems) =
            Theme::from_toml_at("[elements]\nfile = \"gone.css\"\n", "t", Some(dir.path()))
                .unwrap();
        assert!(theme.elements.is_none());
        assert!(
            problems[0].reason.starts_with("file: cannot read"),
            "{problems:?}"
        );
    }

    #[test]
    fn an_elements_table_without_rules_is_none() {
        let (theme, problems) = Theme::from_toml("[elements]\ncss = \"\"\n", "t").unwrap();
        assert!(theme.elements.is_none() && theme.elements_dir.is_none());
        assert!(problems.is_empty(), "{problems:?}");
        assert!(Theme::from_toml("elements = 1\n", "t").is_err());
        assert_eq!(css_first_line("[elements]\ncss = \"#a { }\"\n"), 2);
        assert_eq!(
            css_first_line("css = 1\n[elements]\n  css   = '''\n#a {}\n'''"),
            4
        );
    }
}
