//! The statements and declarations of a stylesheet, each with where it starts, so that a mistake
//! is reported at its line; the blocks of a mode (`:root`, `.theme-dark`, `.theme-light`,
//! `@media (prefers-color-scheme)`); and the variables `var()` reads.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The theme metadata, `@param`s and token
//! reader are left out: PhoeCord's tokens come from `theme.toml`'s `[colors]`.

use super::ThemeMode;
use std::collections::BTreeMap;
use std::ops::Range;

/// `head;` or `head { body }`, with the byte offsets they start at.
pub struct Statement<'a> {
    pub head: &'a str,
    pub at: usize,
    pub body: Option<(&'a str, usize)>,
}

/// Line numbers by byte offset.
#[derive(Default)]
pub struct Lines(Vec<usize>);

impl Lines {
    pub fn of(text: &str) -> Self {
        Self(text.match_indices('\n').map(|(at, _)| at).collect())
    }

    pub fn at(&self, offset: usize) -> usize {
        self.0.partition_point(|&newline| newline < offset) + 1
    }
}

/// Past what starts at byte `at`: a string, an unquoted `url(…)`, whose address is anything up to
/// its `)`, or that byte alone. One that does not close on its line is neither, so a mistake
/// spoils no more than it must. `unclosed` keeps how far each close was looked for in vain, since
/// no later start before there finds one either.
fn past(bytes: &[u8], at: usize, unclosed: &mut [usize; 3]) -> usize {
    let (close, unclosed) = match bytes[at] {
        b'"' => (b'"', &mut unclosed[0]),
        b'\'' => (b'\'', &mut unclosed[1]),
        b'u' | b'U' if unquoted_url(bytes, at) => (b')', &mut unclosed[2]),
        _ => return at + 1,
    };
    if at < *unclosed {
        return at + 1;
    }
    let mut end = at + 1;
    while let Some(&byte) = bytes.get(end) {
        end += match byte {
            b'\\' => 2,
            b'\n' => break,
            _ if byte == close => return end + 1,
            _ => 1,
        };
    }
    *unclosed = end;
    at + 1
}

fn unquoted_url(bytes: &[u8], at: usize) -> bool {
    let in_name = bytes[..at].last().is_some_and(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') || !byte.is_ascii()
    });
    !in_name
        && starts(&bytes[at..], b"url(")
        && !matches!(bytes[at + 4..].trim_ascii_start(), [b'"' | b'\'', ..])
}

fn starts(text: &[u8], word: &[u8]) -> bool {
    text.get(..word.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(word))
}

/// Where each comment of `css` is, also one that is never closed. The code of a `@shader` block
/// has `//` comments too, which may hold a lone brace.
pub fn comments(css: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let bytes = css.as_bytes();
    let mut at = 0;
    let mut shader = None;
    let mut unclosed = [0; 3];
    std::iter::from_fn(move || {
        while let Some(&byte) = bytes.get(at) {
            let start = at;
            let rest = &bytes[at..];
            let close = match (byte, shader) {
                (b'/', _) if rest.starts_with(b"/*") => Some("*/"),
                (b'/', Some(1..)) if rest.starts_with(b"//") => Some("\n"),
                _ => None,
            };
            if let Some(close) = close {
                let inside = start + 2;
                at = css[inside..]
                    .find(close)
                    .map_or(css.len(), |len| inside + len + close.len());
                return Some(start..at);
            }
            shader = match (byte, shader) {
                (b'@', None) if starts(rest, b"@shader") => Some(0_usize),
                (b'{', Some(open)) => Some(open + 1),
                (b'}', Some(open)) => open.checked_sub(1).filter(|&open| open > 0),
                _ => shader,
            };
            at = past(bytes, at, &mut unclosed);
        }
        None
    })
}

/// `css` with each comment made spaces, newlines kept, and where a comment that is never closed
/// starts.
pub fn blank_comments(css: &str) -> (String, Option<usize>) {
    let mut out = String::with_capacity(css.len());
    let mut unclosed = None;
    let mut kept = 0;
    for at in comments(css) {
        out.push_str(&css[kept..at.start]);
        kept = at.end;
        let comment = &css[at];
        if comment
            .strip_prefix("/*")
            .is_some_and(|inside| !inside.ends_with("*/"))
        {
            unclosed = Some(out.len());
        }
        out.extend(comment.chars().map(|c| if c == '\n' { '\n' } else { ' ' }));
    }
    out.push_str(&css[kept..]);
    (out, unclosed)
}

/// Each byte of `text` outside strings and parentheses, a `)` that closes none, and each brace
/// outside strings: a `(` that is never closed ends with its block.
pub fn bare(text: &str) -> impl Iterator<Item = (usize, u8)> + '_ {
    let bytes = text.as_bytes();
    let mut next = 0;
    let mut depth = 0usize;
    let mut unclosed = [0; 3];
    std::iter::from_fn(move || {
        while let Some(&byte) = bytes.get(next) {
            let at = next;
            next = past(bytes, at, &mut unclosed);
            match byte {
                b'"' | b'\'' => {}
                b'(' => depth += 1,
                b')' if depth > 0 => depth -= 1,
                b'{' | b'}' => {
                    depth = 0;
                    return Some((at, byte));
                }
                _ if depth == 0 => return Some((at, byte)),
                _ => {}
            }
        }
        None
    })
}

/// The parts of a value, split by whitespace outside quotes and parentheses, so that
/// `rgb(1, 2, 3)` is one.
pub fn words(text: &str) -> Vec<&str> {
    let mut start = 0;
    let cuts = bare(text)
        .filter(|(_, byte)| byte.is_ascii_whitespace())
        .map(|(at, _)| at);
    cuts.chain([text.len()])
        .filter_map(|end| {
            let word = &text[start..end];
            start = end + 1;
            (!word.is_empty()).then_some(word)
        })
        .collect()
}

/// `text` before and after its first `byte` outside strings and parentheses: after a `(`, its
/// `)`.
pub fn split_once(text: &str, byte: u8) -> Option<(&str, &str)> {
    let (at, _) = bare(text).find(|&(_, found)| found == byte)?;
    Some((&text[..at], &text[at + 1..]))
}

/// The items of a comma-separated list, split outside strings and parentheses.
pub fn list(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let (item, after) = split_once(rest?, b',').map_or((rest?, None), |(a, b)| (a, Some(b)));
        rest = after;
        Some(item.trim())
    })
}

/// The statements of `text`, which starts at byte `base` of its file, and where a block that is
/// never closed starts.
pub fn statements(text: &str, base: usize) -> (Vec<Statement<'_>>, Option<usize>) {
    let mut found = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut open = 0;
    for (at, byte) in bare(text) {
        match byte {
            b';' if depth == 0 => {
                push(&mut found, text, base, start, at, None);
                start = at + 1;
            }
            b'{' => {
                if depth == 0 {
                    open = at;
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    let body = (&text[open + 1..at], base + open + 1);
                    push(&mut found, text, base, start, open, Some(body));
                    start = at + 1;
                }
            }
            _ => {}
        }
    }
    if depth > 0 {
        let body = (&text[open + 1..], base + open + 1);
        push(&mut found, text, base, start, open, Some(body));
        return (found, Some(base + open));
    }
    if !text[start..].trim().is_empty() {
        push(&mut found, text, base, start, text.len(), None);
    }
    (found, None)
}

fn push<'a>(
    found: &mut Vec<Statement<'a>>,
    text: &'a str,
    base: usize,
    start: usize,
    end: usize,
    body: Option<(&'a str, usize)>,
) {
    let raw = &text[start..end];
    let head = raw.trim();
    if head.is_empty() && body.is_none() {
        return;
    }
    let at = base + start + (raw.len() - raw.trim_start().len());
    found.push(Statement { head, at, body });
}

/// One declaration of a block, where it starts: its name and value, or why it is none.
pub struct Said<'a> {
    pub at: usize,
    pub said: Result<(&'a str, &'a str), String>,
}

/// The declarations of a block body starting at byte `base`. A block inside it is none, whatever
/// it holds.
pub fn declarations(body: &str, base: usize) -> impl Iterator<Item = Said<'_>> {
    let (found, _) = statements(body, base);
    found.into_iter().map(|Statement { head, at, body }| {
        let said = match head.split_once(':') {
            _ if body.is_some() => {
                Err("a block holds declarations, not rules: there is no nesting".to_owned())
            }
            Some((name, value)) if !name.trim().is_empty() && !value.trim().is_empty() => {
                Ok((name.trim(), value.trim()))
            }
            _ => Err(format!("{head:?} is not `property: value`")),
        };
        Said { at, said }
    })
}

/// The modes a block of variables (and of rules) is read in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Both,
    Dark,
    Light,
}

impl Scope {
    pub const fn includes(self, mode: ThemeMode) -> bool {
        matches!(
            (self, mode),
            (Self::Both, _) | (Self::Dark, ThemeMode::Dark) | (Self::Light, ThemeMode::Light)
        )
    }
}

/// Whether a single simple selector token is a global/root or Discord theme scope token.
fn is_global_token(token: &str) -> bool {
    matches!(
        token,
        ":root"
            | "html"
            | "body"
            | "*"
            | "#app-mount"
            | ".theme-dark"
            | ".theme-light"
            | ".theme-darker"
            | ".theme-midnight"
            | ".visual-refresh"
            | ".app-focused"
    )
}

/// The scope of one selector made only of global or theme tokens (`:root.theme-dark`,
/// `html body.theme-light`), or `None` if it names an element.
fn classify_single_selector(selector: &str) -> Option<Scope> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut has_dark = false;
    let mut has_light = false;
    let mut any_token = false;
    for part in trimmed.split_ascii_whitespace() {
        if matches!(part, ">" | "+" | "~") {
            return None;
        }
        let lower = part.to_ascii_lowercase();
        let mut start = 0usize;
        let bytes = lower.as_bytes();
        for i in 1..bytes.len() {
            if matches!(bytes[i], b'.' | b'#' | b':') {
                let tok = &lower[start..i];
                if !is_global_token(tok) {
                    return None;
                }
                has_dark |= matches!(tok, ".theme-dark" | ".theme-darker" | ".theme-midnight");
                has_light |= tok == ".theme-light";
                start = i;
            }
        }
        let last = &lower[start..];
        if !is_global_token(last) {
            return None;
        }
        has_dark |= matches!(last, ".theme-dark" | ".theme-darker" | ".theme-midnight");
        has_light |= last == ".theme-light";
        any_token = true;
    }
    if !any_token {
        return None;
    }
    match (has_dark, has_light) {
        (true, false) => Some(Scope::Dark),
        (false, true) => Some(Scope::Light),
        _ => Some(Scope::Both),
    }
}

/// The scope of a block whose every selector is a global or theme scope.
pub fn global_scope(selector_list: &str) -> Option<Scope> {
    selector_list
        .split(',')
        .all(|selector| classify_single_selector(selector).is_some())
        .then(|| classify_selector(selector_list))
        .flatten()
}

fn classify_selector(selector_list: &str) -> Option<Scope> {
    let mut want_dark = false;
    let mut want_light = false;
    for part in selector_list.split(',') {
        match classify_single_selector(part) {
            Some(Scope::Both) => {
                want_dark = true;
                want_light = true;
            }
            Some(Scope::Dark) => want_dark = true,
            Some(Scope::Light) => want_light = true,
            None => {}
        }
    }
    match (want_dark, want_light) {
        (true, true) => Some(Scope::Both),
        (true, false) => Some(Scope::Dark),
        (false, true) => Some(Scope::Light),
        (false, false) => None,
    }
}

/// `value` without a trailing `!important` outside quotes and parentheses.
pub fn strip_important(value: &str) -> &str {
    let value = value.trim();
    bare(value)
        .filter(|&(_, byte)| byte == b'!')
        .last()
        .filter(|&(bang, _)| value[bang + 1..].trim().eq_ignore_ascii_case("important"))
        .map_or(value, |(bang, _)| value[..bang].trim())
}

/// The mode of an `@media` that asks for one color scheme and nothing else.
pub fn classify_media(selector: &str) -> Option<Scope> {
    let query = selector.to_ascii_lowercase();
    let query = query
        .strip_prefix("@media")?
        .replace(|c: char| c.is_ascii_whitespace(), "");
    match query.as_str() {
        "(prefers-color-scheme:dark)" => Some(Scope::Dark),
        "(prefers-color-scheme:light)" => Some(Scope::Light),
        _ => None,
    }
}

/// How deep blocks of a mode are read.
pub const MAX_MEDIA_DEPTH: usize = 8;

/// The variables a stylesheet declares in its blocks of a mode: those of both modes, of dark and
/// of light.
#[derive(Default)]
pub struct Declared {
    pub root: BTreeMap<String, String>,
    pub dark: BTreeMap<String, String>,
    pub light: BTreeMap<String, String>,
}

impl Declared {
    /// Adds the variables of `css` to those read before; a later one wins.
    pub fn read(&mut self, css: &str) {
        let (clean, _) = blank_comments(css);
        self.blocks(&clean, 0, None);
    }

    fn blocks(&mut self, clean: &str, depth: usize, forced: Option<Scope>) {
        if depth > MAX_MEDIA_DEPTH {
            return;
        }
        for Statement { head, body, .. } in statements(clean, 0).0 {
            let (selector, Some((body, _))) = (head, body) else {
                continue;
            };
            if selector.starts_with('@') {
                if depth < MAX_MEDIA_DEPTH
                    && body.contains('{')
                    && let Some(media) = classify_media(selector)
                {
                    let combined = match (forced, media) {
                        (None, s) => Some(s),
                        (Some(prev), s) if prev == s => Some(s),
                        _ => None,
                    };
                    if let Some(next) = combined {
                        self.blocks(body, depth + 1, Some(next));
                    }
                }
                continue;
            }
            let Some(scope) = classify_selector(selector) else {
                continue;
            };
            let effective = match (forced, scope) {
                (None, s) => Some(s),
                (Some(f), Scope::Both) => Some(f),
                (Some(f), s) if f == s => Some(f),
                _ => None,
            };
            let target = match effective {
                None => continue,
                Some(Scope::Both) => &mut self.root,
                Some(Scope::Dark) => &mut self.dark,
                Some(Scope::Light) => &mut self.light,
            };
            for (name, raw) in declarations(body, 0).filter_map(|said| said.said.ok()) {
                if !name.starts_with("--")
                    || name.contains([' ', '\t', '\r', '\n', '{', '}', '(', ')'])
                {
                    continue;
                }
                let value = strip_important(raw);
                if !value.is_empty() {
                    target.insert(name.to_ascii_lowercase(), value.to_owned());
                }
            }
        }
    }

    /// The variables of `mode`: `under` (the theme's palette tokens), then those of both modes,
    /// then the mode's own.
    pub fn vars(
        &self,
        mode: ThemeMode,
        under: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let mut raw = under.clone();
        raw.extend(self.root.iter().map(|(k, v)| (k.clone(), v.clone())));
        let scoped = match mode {
            ThemeMode::Dark => &self.dark,
            ThemeMode::Light => &self.light,
        };
        raw.extend(scoped.iter().map(|(k, v)| (k.clone(), v.clone())));
        raw
    }
}

const MAX_VAR_DEPTH: usize = 16;
const MAX_VAR_BYTES: usize = 16_384;

/// Finds the first ASCII-case-insensitive `var(` call in `s`.
fn find_var_call(s: &str) -> Option<usize> {
    s.as_bytes()
        .windows(4)
        .position(|w| w.eq_ignore_ascii_case(b"var("))
}

/// Why a `var()` has no value.
enum Unread {
    Why(String),
    /// More than `MAX_VAR_DEPTH` variables deep from where it was read, which a read from nearer
    /// the top may not be, so it is not kept and takes no fallback.
    Deep,
}

impl Unread {
    fn why(self) -> String {
        match self {
            Self::Why(why) => why,
            Self::Deep => format!("var() is not read more than {MAX_VAR_DEPTH} deep"),
        }
    }
}

/// A mode's variables with `var()` put in, as CSS reads them: one that refers to itself or to one
/// without a value has none, so `var()` takes its fallback.
pub struct Vars<'a> {
    raw: &'a BTreeMap<String, String>,
    read: BTreeMap<String, Result<String, String>>,
    /// The least number of variables above it each was too deep under.
    deep: BTreeMap<String, usize>,
    /// The variables being read, each for the one before it.
    open: Vec<String>,
}

impl<'a> Vars<'a> {
    pub const fn new(raw: &'a BTreeMap<String, String>) -> Self {
        Self {
            raw,
            read: BTreeMap::new(),
            deep: BTreeMap::new(),
            open: Vec::new(),
        }
    }

    /// `text` with each `var(--name, fallback)` put in.
    pub fn expand(&mut self, text: &str) -> Result<String, String> {
        self.text(text, 0).map_err(Unread::why)
    }

    fn value(&mut self, name: &str) -> Result<String, Unread> {
        if let Some(at) = self.open.iter().position(|open| open == name) {
            for name in &self.open[at..] {
                self.read
                    .insert(name.clone(), Err(format!("{name} refers to itself")));
            }
        }
        if let Some(read) = self.read.get(name) {
            return read.clone().map_err(Unread::Why);
        }
        let raw = self
            .raw
            .get(name)
            .ok_or_else(|| Unread::Why(format!("no :root or [colors] defines {name}")))?;
        let above = self.open.len();
        if above >= self.deep.get(name).copied().unwrap_or(MAX_VAR_DEPTH) {
            return Err(Unread::Deep);
        }
        self.open.push(name.to_owned());
        let value = self.text(raw, 0);
        self.open.pop();
        match value {
            Err(Unread::Deep) => {
                self.deep.insert(name.to_owned(), above);
                Err(Unread::Deep)
            }
            value => {
                let value = value.map_err(Unread::why);
                self.read
                    .entry(name.to_owned())
                    .or_insert(value)
                    .clone()
                    .map_err(Unread::Why)
            }
        }
    }

    /// `text`, inside `nest` fallbacks.
    fn text(&mut self, text: &str, nest: usize) -> Result<String, Unread> {
        if nest == MAX_VAR_DEPTH {
            return Err(Unread::Why(Unread::Deep.why()));
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = find_var_call(rest) {
            out.push_str(&rest[..at]);
            let (inside, after) = split_once(&rest[at + 4..], b')')
                .ok_or_else(|| Unread::Why("`var(` without its `)`".to_owned()))?;
            let (name, fallback) = split_once(inside, b',')
                .map_or((inside, None), |(name, fallback)| (name, Some(fallback)));
            let value = self.value(&name.trim().to_ascii_lowercase());
            out.push_str(&match (value, fallback) {
                (Err(Unread::Why(_)), Some(fallback)) => self.text(fallback.trim(), nest + 1)?,
                (value, _) => value?,
            });
            if out.len() > MAX_VAR_BYTES {
                return Err(Unread::Why(format!(
                    "a value longer than {} KB",
                    MAX_VAR_BYTES / 1024
                )));
            }
            rest = after;
        }
        out.push_str(rest);
        Ok(out)
    }
}
