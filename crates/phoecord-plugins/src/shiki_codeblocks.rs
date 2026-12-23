//! ShikiCodeblocks: VS Code-style code blocks (Vencord: ShikiCodeblocks).
//!
//! Ported from Vencord `src/plugins/shikiCodeblocks.desktop/` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; author Vap). Vencord replaces the client's code block with
//! one that Shiki highlights with a VS Code theme (`theme`, or `customTheme`: a link to a theme
//! file), with the language's icon (`useDevIcon`), a background of `bgOpacity` percent, and
//! Discord's own highlighter kept where `tryDiscordHighlighter` says so.
//!
//! Here the plugin learns the code blocks of new and edited messages and of loaded history
//! ([`shared_code`]) and says how they are to look; [`highlight`] colours them with a small
//! lexer of its own. Shiki's TextMate grammars and theme files are not ported: the lexer knows
//! the common languages' comments, strings, numbers, keywords, types and calls, and each named
//! theme has a palette of its own for the ones this table has ([`Palette::of_theme`]); the rest
//! take the dark or the light default. A UI hook in the same process (task 2.4.13) draws the
//! blocks as a themed copy under the message: the client's own block cannot be replaced.
//! `customTheme` (a theme file at a link) is read as a setting but not fetched.

use crate::bounded::Bounded;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Vencord's `HighlighterSetting`.
pub const NEVER: &str = "NEVER";
pub const SECONDARY: &str = "SECONDARY";
pub const PRIMARY: &str = "PRIMARY";
pub const ALWAYS: &str = "ALWAYS";
/// Vencord's `DeviconSetting`.
pub const ICON_DISABLED: &str = "DISABLED";
pub const ICON_GREYSCALE: &str = "GREYSCALE";
pub const ICON_COLOR: &str = "COLOR";

/// The most messages with code kept, blocks per message, characters per block, lines drawn.
const MAX_MESSAGES: usize = 5_000;
pub const MAX_BLOCKS: usize = 3;
const MAX_CODE_CHARS: usize = 4_000;
pub const MAX_LINES: usize = 60;

/// Vencord's theme list: the name and the file under `shikijs/textmate-grammars-themes`
/// (`MaterialCandy` has a link of its own).
pub const THEMES: &[(&str, &str)] = &[
    ("DarkPlus", "dark-plus"),
    ("MaterialCandy", ""),
    ("Andromeeda", "andromeeda"),
    ("AuroraX", "aurora-x"),
    ("AyuDark", "ayu-dark"),
    ("CatppuccinLatte", "catppuccin-latte"),
    ("CatppuccinFrappe", "catppuccin-frappe"),
    ("CatppuccinMacchiato", "catppuccin-macchiato"),
    ("CatppuccinMocha", "catppuccin-mocha"),
    ("DraculaSoft", "dracula-soft"),
    ("Dracula", "dracula"),
    ("EverforestDark", "everforest-dark"),
    ("EverforestLight", "everforest-light"),
    ("GithubDarkDefault", "github-dark-default"),
    ("GithubDarkDimmed", "github-dark-dimmed"),
    ("GithubDarkHighContrast", "github-dark-high-contrast"),
    ("GithubDark", "github-dark"),
    ("GithubLightDefault", "github-light-default"),
    ("GithubLightHighContrast", "github-light-high-contrast"),
    ("GithubLight", "github-light"),
    ("GruvBoxDarkHard", "gruvbox-dark-hard"),
    ("GruvBoxDarkMedium", "gruvbox-dark-medium"),
    ("GruvBoxDarkSoft", "gruvbox-dark-soft"),
    ("GruvBoxLightHard", "gruvbox-light-hard"),
    ("GruvBoxLightMedium", "gruvbox-light-medium"),
    ("GruvBoxLightSoft", "gruvbox-light-soft"),
    ("Houston", "houston"),
    ("KanagawaDragon", "kanagawa-dragon"),
    ("KanagawaLotus", "kanagawa-lotus"),
    ("KanagawaWave", "kanagawa-wave"),
    ("LaserWave", "laserwave"),
    ("LightPlus", "light-plus"),
    ("MaterialDarker", "material-theme-darker"),
    ("MaterialDefault", "material-theme"),
    ("MaterialLighter", "material-theme-lighter"),
    ("MaterialOcean", "material-theme-ocean"),
    ("MaterialPalenight", "material-theme-palenight"),
    ("MinDark", "min-dark"),
    ("MinLight", "min-light"),
    ("Monokai", "monokai"),
    ("NightOwl", "night-owl"),
    ("Nord", "nord"),
    ("OneDarkPro", "one-dark-pro"),
    ("OneLight", "one-light"),
    ("Plastic", "plastic"),
    ("Poimandres", "poimandres"),
    ("Red", "red"),
    ("RosePineDawn", "rose-pine-dawn"),
    ("RosePineMoon", "rose-pine-moon"),
    ("RosePine", "rose-pine"),
    ("SlackDark", "slack-dark"),
    ("SlackOchin", "slack-ochin"),
    ("SnazzyLight", "snazzy-light"),
    ("SolarizedDark", "solarized-dark"),
    ("SolarizedLight", "solarized-light"),
    ("Synthwave84", "synthwave-84"),
    ("TokyoNight", "tokyo-night"),
    ("Vesper", "vesper"),
    ("VitesseBlack", "vitesse-black"),
    ("VitesseDark", "vitesse-dark"),
    ("VitesseLight", "vitesse-light"),
];

const MATERIAL_CANDY: &str =
    "https://raw.githubusercontent.com/millsp/material-candy/master/material-candy.json";

/// Vencord's `shikiRepoTheme`, at its pinned commit.
pub fn theme_url(file: &str) -> String {
    format!(
        "https://cdn.jsdelivr.net/gh/shikijs/textmate-grammars-themes@bc5436518111d87ea58eb56d97b3f9bec30e6b83/packages/tm-themes/themes/{file}.json"
    )
}

/// The `theme` setting's values, as Vencord has them (the links), in its order.
pub fn theme_values() -> Vec<String> {
    THEMES
        .iter()
        .map(|(_, file)| {
            if file.is_empty() {
                MATERIAL_CANDY.to_string()
            } else {
                theme_url(file)
            }
        })
        .collect()
}

/// What a token is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Comment,
    Str,
    Number,
    Keyword,
    Type,
    Function,
    Constant,
}

/// A theme's colours, `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: u32,
    pub foreground: u32,
    pub comment: u32,
    pub string: u32,
    pub number: u32,
    pub keyword: u32,
    pub ty: u32,
    pub function: u32,
    pub constant: u32,
}

const fn pal(c: [u32; 9]) -> Palette {
    Palette {
        background: c[0],
        foreground: c[1],
        comment: c[2],
        string: c[3],
        number: c[4],
        keyword: c[5],
        ty: c[6],
        function: c[7],
        constant: c[8],
    }
}

const DARK_PLUS: Palette = pal([
    0x1E1E1E, 0xD4D4D4, 0x6A9955, 0xCE9178, 0xB5CEA8, 0x569CD6, 0x4EC9B0, 0xDCDCAA, 0x4FC1FF,
]);
const LIGHT_PLUS: Palette = pal([
    0xFFFFFF, 0x000000, 0x008000, 0xA31515, 0x098658, 0x0000FF, 0x267F99, 0x795E26, 0x0070C1,
]);

/// The palettes this port has, by the theme's file name.
const PALETTES: &[(&str, Palette)] = &[
    ("dark-plus", DARK_PLUS),
    ("light-plus", LIGHT_PLUS),
    (
        "dracula",
        pal([
            0x282A36, 0xF8F8F2, 0x6272A4, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0x50FA7B,
            0xBD93F9,
        ]),
    ),
    (
        "monokai",
        pal([
            0x272822, 0xF8F8F2, 0x88846F, 0xE6DB74, 0xAE81FF, 0xF92672, 0x66D9EF, 0xA6E22E,
            0xAE81FF,
        ]),
    ),
    (
        "one-dark-pro",
        pal([
            0x282C34, 0xABB2BF, 0x5C6370, 0x98C379, 0xD19A66, 0xC678DD, 0xE5C07B, 0x61AFEF,
            0xD19A66,
        ]),
    ),
    (
        "github-dark",
        pal([
            0x24292E, 0xE1E4E8, 0x6A737D, 0x9ECBFF, 0x79B8FF, 0xF97583, 0x79B8FF, 0xB392F0,
            0x79B8FF,
        ]),
    ),
    (
        "github-light",
        pal([
            0xFFFFFF, 0x24292E, 0x6A737D, 0x032F62, 0x005CC5, 0xD73A49, 0x005CC5, 0x6F42C1,
            0x005CC5,
        ]),
    ),
    (
        "nord",
        pal([
            0x2E3440, 0xD8DEE9, 0x616E88, 0xA3BE8C, 0xB48EAD, 0x81A1C1, 0x8FBCBB, 0x88C0D0,
            0xB48EAD,
        ]),
    ),
    (
        "night-owl",
        pal([
            0x011627, 0xD6DEEB, 0x637777, 0xECC48D, 0xF78C6C, 0xC792EA, 0x7FDBCA, 0x82AAFF,
            0xF78C6C,
        ]),
    ),
    (
        "solarized-dark",
        pal([
            0x002B36, 0x839496, 0x586E75, 0x2AA198, 0xD33682, 0x859900, 0xB58900, 0x268BD2,
            0xCB4B16,
        ]),
    ),
    (
        "solarized-light",
        pal([
            0xFDF6E3, 0x657B83, 0x93A1A1, 0x2AA198, 0xD33682, 0x859900, 0xB58900, 0x268BD2,
            0xCB4B16,
        ]),
    ),
    (
        "tokyo-night",
        pal([
            0x1A1B26, 0xA9B1D6, 0x51597D, 0x9ECE6A, 0xFF9E64, 0xBB9AF7, 0x2AC3DE, 0x7AA2F7,
            0xFF9E64,
        ]),
    ),
    (
        "catppuccin-mocha",
        pal([
            0x1E1E2E, 0xCDD6F4, 0x6C7086, 0xA6E3A1, 0xFAB387, 0xCBA6F7, 0xF9E2AF, 0x89B4FA,
            0xFAB387,
        ]),
    ),
];

impl Palette {
    /// The palette for a `theme` value (a theme file's link): the one of that theme when this
    /// port has it, else the dark or the light default by the theme's name.
    pub fn of_theme(value: &str) -> Palette {
        let file = value
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .trim_end_matches(".json");
        if let Some((_, palette)) = PALETTES.iter().find(|(name, _)| *name == file) {
            return *palette;
        }
        let light = [
            "light", "latte", "dawn", "lotus", "lighter", "snazzy", "ochin",
        ]
        .iter()
        .any(|word| file.contains(word));
        if light { LIGHT_PLUS } else { DARK_PLUS }
    }

    pub fn color(&self, kind: Kind) -> u32 {
        match kind {
            Kind::Plain => self.foreground,
            Kind::Comment => self.comment,
            Kind::Str => self.string,
            Kind::Number => self.number,
            Kind::Keyword => self.keyword,
            Kind::Type => self.ty,
            Kind::Function => self.function,
            Kind::Constant => self.constant,
        }
    }
}

/// One fenced block of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The language after the opening fence, lowercased; empty when there is none.
    pub lang: String,
    pub code: String,
}

/// The blocks of `content`, as Discord reads fences: a language on the opening line when it is
/// one word of ASCII, the code up to the closing fence without the empty lines around it. A fence
/// that is never closed is plain text there.
pub fn extract_blocks(content: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let Some(end) = after.find("```") else {
            break;
        };
        let (inner, next) = (&after[..end], &after[end + 3..]);
        let (lang, code) = match inner.split_once('\n') {
            Some((first, code))
                if !first.is_empty()
                    && first.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '.' | '-' | '_')
                    }) =>
            {
                (first.to_lowercase(), code)
            }
            Some((first, code)) if first.trim().is_empty() => (String::new(), code),
            _ => (String::new(), inner),
        };
        let code = code.trim_matches('\n');
        if !code.trim().is_empty() {
            blocks.push(Block {
                lang,
                code: code.chars().take(MAX_CODE_CHARS).collect(),
            });
            if blocks.len() == MAX_BLOCKS {
                break;
            }
        }
        rest = next;
    }
    blocks
}

/// How a message's blocks are to be drawn, from the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub palette: Palette,
    /// `bgOpacity`, 0 to 100.
    pub opacity: u8,
    /// `useDevIcon` is not disabled: the block names its language.
    pub language_label: bool,
    pub tried: String,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            palette: DARK_PLUS,
            opacity: 100,
            language_label: true,
            tried: SECONDARY.into(),
        }
    }
}

/// The languages the client's own highlighter colours (highlight.js's common set), which
/// `tryDiscordHighlighter` can prefer.
const DISCORD_LANGS: &[&str] = &[
    "bash",
    "sh",
    "c",
    "cpp",
    "cs",
    "csharp",
    "css",
    "diff",
    "go",
    "html",
    "xml",
    "java",
    "js",
    "javascript",
    "json",
    "kotlin",
    "md",
    "markdown",
    "php",
    "py",
    "python",
    "rb",
    "ruby",
    "rs",
    "rust",
    "sql",
    "swift",
    "ts",
    "typescript",
    "yaml",
    "yml",
    "toml",
    "ini",
];

impl Look {
    /// Whether a block in `lang` is drawn: Vencord's `tryDiscordHighlighter`. `Never` and
    /// `Secondary` always use Shiki, `Primary` only where Discord's highlighter has no
    /// grammar, `Always` never.
    pub fn draws(&self, lang: &str) -> bool {
        match self.tried.as_str() {
            ALWAYS => false,
            PRIMARY => !DISCORD_LANGS.contains(&lang),
            _ => true,
        }
    }
}

struct Notes {
    blocks: Bounded<u64, Vec<Block>>,
    look: Look,
}

pub struct Code {
    notes: Mutex<Notes>,
}

impl Default for Code {
    fn default() -> Self {
        Code {
            notes: Mutex::new(Notes {
                blocks: Bounded::new(MAX_MESSAGES),
                look: Look::default(),
            }),
        }
    }
}

impl Code {
    fn lock(&self) -> MutexGuard<'_, Notes> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The blocks to draw under `message`, with how.
    pub fn of_message(&self, message: u64) -> Option<(Vec<Block>, Look)> {
        let notes = self.lock();
        let blocks: Vec<Block> = notes
            .blocks
            .get(&message)?
            .iter()
            .filter(|b| notes.look.draws(&b.lang))
            .cloned()
            .collect();
        (!blocks.is_empty()).then(|| (blocks, notes.look.clone()))
    }

    fn set_look(&self, look: Look) {
        self.lock().look = look;
    }

    fn set(&self, message: u64, blocks: Vec<Block>) {
        let mut notes = self.lock();
        if blocks.is_empty() {
            notes.blocks.remove(&message);
        } else {
            notes.blocks.insert(message, blocks);
        }
    }
}

/// The notes of the built-in plugin, which a UI hook in the same process reads.
pub fn shared_code() -> Arc<Code> {
    static SHARED: OnceLock<Arc<Code>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// A line of `(text, kind)` runs, of [`highlight`].
pub type Line = Vec<(String, Kind)>;

/// The words a language reads as keywords, constants and builtin types.
struct Grammar {
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    keywords: &'static [&'static str],
    constants: &'static [&'static str],
    types: &'static [&'static str],
    quotes: &'static [char],
    ignore_case: bool,
    /// A word before `:` is a key, drawn as a type (JSON, YAML, TOML).
    keys: bool,
    /// Python's triple quotes.
    triple_quotes: bool,
    /// `$name` is a variable (shells).
    dollar_words: bool,
}

const C_LIKE: Grammar = Grammar {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "if",
        "else",
        "for",
        "while",
        "do",
        "return",
        "break",
        "continue",
        "switch",
        "case",
        "default",
        "class",
        "struct",
        "enum",
        "interface",
        "new",
        "this",
        "import",
        "export",
        "from",
        "package",
        "namespace",
        "using",
        "public",
        "private",
        "protected",
        "static",
        "const",
        "final",
        "void",
        "try",
        "catch",
        "finally",
        "throw",
        "throws",
        "extends",
        "implements",
        "abstract",
        "override",
        "virtual",
        "func",
        "go",
        "defer",
        "chan",
        "select",
        "range",
        "map",
        "var",
        "let",
        "val",
        "fun",
        "in",
        "is",
        "as",
        "async",
        "await",
        "function",
        "typeof",
        "instanceof",
        "delete",
        "yield",
        "type",
        "readonly",
        "of",
        "typedef",
        "sizeof",
        "extern",
        "unsigned",
        "signed",
        "template",
        "typename",
        "include",
        "define",
        "foreach",
        "echo",
        "elif",
        "def",
    ],
    constants: &[
        "true",
        "false",
        "null",
        "nil",
        "undefined",
        "NaN",
        "nullptr",
        "NULL",
    ],
    types: &[
        "int", "long", "short", "char", "float", "double", "bool", "boolean", "string", "byte",
        "number", "any", "object", "uint", "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64",
        "usize", "isize", "f32", "f64", "str",
    ],
    quotes: &['"', '\'', '`'],
    ignore_case: false,
    keys: false,
    triple_quotes: false,
    dollar_words: false,
};

const RUST: Grammar = Grammar {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "use", "mod", "match", "if",
        "else", "for", "while", "loop", "return", "self", "crate", "as", "in", "ref", "move",
        "async", "await", "dyn", "where", "const", "static", "type", "unsafe", "extern", "break",
        "continue", "super",
    ],
    constants: &["true", "false", "None", "Some", "Ok", "Err", "Self"],
    types: &[
        "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
        "f32", "f64", "bool", "char", "str", "String", "Vec", "Option", "Result", "Box",
    ],
    quotes: &['"'],
    ignore_case: false,
    keys: false,
    triple_quotes: false,
    dollar_words: false,
};

const PYTHON: Grammar = Grammar {
    line_comments: &["#"],
    block_comment: None,
    keywords: &[
        "def", "class", "if", "elif", "else", "for", "while", "return", "import", "from", "as",
        "with", "try", "except", "finally", "raise", "lambda", "pass", "break", "continue", "in",
        "is", "not", "and", "or", "yield", "async", "await", "global", "nonlocal", "del", "assert",
    ],
    constants: &["True", "False", "None", "self"],
    types: &[
        "int", "str", "float", "bool", "list", "dict", "set", "tuple", "bytes",
    ],
    quotes: &['"', '\''],
    ignore_case: false,
    keys: false,
    triple_quotes: true,
    dollar_words: false,
};

const SHELL: Grammar = Grammar {
    line_comments: &["#"],
    block_comment: None,
    keywords: &[
        "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac",
        "function", "in", "return", "export", "local", "source", "exit", "set", "unset",
    ],
    constants: &["true", "false"],
    types: &[],
    quotes: &['"', '\''],
    ignore_case: false,
    keys: false,
    triple_quotes: false,
    dollar_words: true,
};

const SQL: Grammar = Grammar {
    line_comments: &["--"],
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "select",
        "from",
        "where",
        "insert",
        "into",
        "values",
        "update",
        "set",
        "delete",
        "create",
        "table",
        "drop",
        "alter",
        "join",
        "left",
        "right",
        "inner",
        "outer",
        "on",
        "group",
        "by",
        "order",
        "having",
        "limit",
        "and",
        "or",
        "not",
        "as",
        "distinct",
        "union",
        "index",
        "primary",
        "key",
        "foreign",
        "references",
        "default",
        "in",
        "is",
        "like",
        "between",
        "exists",
        "case",
        "when",
        "then",
        "else",
        "end",
        "offset",
        "with",
    ],
    constants: &["null", "true", "false"],
    types: &[
        "int",
        "integer",
        "text",
        "varchar",
        "char",
        "boolean",
        "date",
        "timestamp",
        "float",
        "double",
        "decimal",
        "bigint",
        "serial",
    ],
    quotes: &['\'', '"'],
    ignore_case: true,
    keys: false,
    triple_quotes: false,
    dollar_words: false,
};

const DATA: Grammar = Grammar {
    line_comments: &["#"],
    block_comment: None,
    keywords: &[],
    constants: &["true", "false", "null", "yes", "no", "on", "off"],
    types: &[],
    quotes: &['"', '\''],
    ignore_case: false,
    keys: true,
    triple_quotes: false,
    dollar_words: false,
};

const JSON: Grammar = Grammar {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    keywords: &[],
    constants: &["true", "false", "null"],
    types: &[],
    quotes: &['"'],
    ignore_case: false,
    keys: true,
    triple_quotes: false,
    dollar_words: false,
};

const MARKUP: Grammar = Grammar {
    line_comments: &[],
    block_comment: Some(("<!--", "-->")),
    keywords: &[],
    constants: &[],
    types: &[],
    quotes: &['"', '\''],
    ignore_case: false,
    keys: false,
    triple_quotes: false,
    dollar_words: false,
};

/// The grammar of a language name or alias; `None` for one this lexer does not know.
fn grammar(lang: &str) -> Option<&'static Grammar> {
    Some(match lang {
        "rust" | "rs" => &RUST,
        "python" | "py" | "python3" | "gdscript" => &PYTHON,
        "bash" | "sh" | "shell" | "zsh" | "fish" | "console" | "powershell" | "ps1" | "batch"
        | "bat" | "makefile" | "dockerfile" => &SHELL,
        "sql" | "mysql" | "pgsql" | "postgresql" | "sqlite" => &SQL,
        "json" | "jsonc" | "json5" => &JSON,
        "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "env" | "properties" => &DATA,
        "html" | "xml" | "svg" | "xhtml" | "vue" | "svelte" => &MARKUP,
        "js" | "javascript" | "jsx" | "mjs" | "cjs" | "ts" | "typescript" | "tsx" | "c" | "h"
        | "cpp" | "c++" | "cc" | "hpp" | "cs" | "csharp" | "c#" | "java" | "go" | "golang"
        | "kotlin" | "kt" | "swift" | "php" | "dart" | "scala" | "groovy" | "css" | "scss"
        | "less" | "glsl" | "hlsl" | "lua" | "zig" | "v" | "objc" | "objective-c" => &C_LIKE,
        _ => return None,
    })
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Appends `text` as `kind`, cutting at each line break and merging with the run before it.
fn push(lines: &mut Vec<Line>, text: &str, kind: Kind) {
    for (i, part) in text.split('\n').enumerate() {
        if i > 0 {
            lines.push(Vec::new());
        }
        if part.is_empty() {
            continue;
        }
        let line = lines.last_mut().expect("a line is always open");
        match line.last_mut() {
            Some((last, k)) if *k == kind => last.push_str(part),
            _ => line.push((part.to_string(), kind)),
        }
    }
}

/// Colours `code` as `lang`: one [`Line`] per source line, runs of one kind merged. A language
/// this lexer does not know stays [`Kind::Plain`].
pub fn highlight(lang: &str, code: &str) -> Vec<Line> {
    let Some(g) = grammar(lang) else {
        let mut lines = vec![Vec::new()];
        push(&mut lines, code, Kind::Plain);
        return lines;
    };
    let chars: Vec<char> = code.chars().collect();
    let mut lines: Vec<Line> = vec![Vec::new()];
    let starts = |at: usize, pat: &str| {
        pat.chars()
            .enumerate()
            .all(|(i, c)| chars.get(at + i) == Some(&c))
    };
    let text = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if g.line_comments.iter().any(|p| starts(i, p)) {
            let end = chars[i..]
                .iter()
                .position(|&c| c == '\n')
                .map_or(chars.len(), |p| i + p);
            push(&mut lines, &text(i, end), Kind::Comment);
            i = end;
            continue;
        }
        if let Some((open, close)) = g.block_comment
            && starts(i, open)
        {
            let mut end = i + open.chars().count();
            while end < chars.len() && !starts(end, close) {
                end += 1;
            }
            end = (end + close.chars().count()).min(chars.len());
            push(&mut lines, &text(i, end), Kind::Comment);
            i = end;
            continue;
        }
        // A quote to its pair (a backslash skips a character); Python's triple quote to its pair.
        if g.quotes.contains(&c) {
            let triple_mark = c.to_string().repeat(3);
            let triple = g.triple_quotes && starts(i, &triple_mark);
            let mut end = i + if triple { 3 } else { 1 };
            while end < chars.len() {
                if chars[end] == '\\' {
                    end += 2;
                } else if triple && starts(end, &triple_mark) {
                    end += 3;
                    break;
                } else if !triple && chars[end] == '\n' {
                    break;
                } else if !triple && chars[end] == c {
                    end += 1;
                    break;
                } else {
                    end += 1;
                }
            }
            let end = end.min(chars.len());
            let key = g.keys && chars[end..].iter().find(|c| !c.is_whitespace()) == Some(&':');
            push(
                &mut lines,
                &text(i, end),
                if key { Kind::Type } else { Kind::Str },
            );
            i = end;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let mut end = i + 1;
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric() || chars[end] == '.' || chars[end] == '_')
            {
                end += 1;
            }
            push(&mut lines, &text(i, end), Kind::Number);
            i = end;
            continue;
        }
        if is_word(c) || (c == '$' && g.dollar_words) {
            let mut end = i + 1;
            while end < chars.len() && is_word(chars[end]) {
                end += 1;
            }
            let word = text(i, end);
            let probe = if g.ignore_case {
                word.to_lowercase()
            } else {
                word.clone()
            };
            let next = chars[end..].iter().find(|c| **c != ' ' && **c != '\t');
            let capitalized =
                !g.keys && word.len() > 1 && word.chars().next().is_some_and(char::is_uppercase);
            let kind = if g.keywords.contains(&probe.as_str()) {
                Kind::Keyword
            } else if g.constants.contains(&probe.as_str()) || word.starts_with('$') {
                Kind::Constant
            } else if g.types.contains(&probe.as_str()) || capitalized {
                Kind::Type
            } else if next == Some(&'(') {
                Kind::Function
            } else if g.keys && next == Some(&':') {
                Kind::Type
            } else {
                Kind::Plain
            };
            push(&mut lines, &word, kind);
            i = end;
            continue;
        }
        push(&mut lines, &c.to_string(), Kind::Plain);
        i += 1;
    }
    lines
}

pub struct ShikiCodeblocks {
    manifest: Manifest,
    code: Arc<Code>,
}

impl ShikiCodeblocks {
    pub fn new() -> ShikiCodeblocks {
        ShikiCodeblocks::with_store(Arc::default())
    }

    /// A plugin that writes its notes to `code`.
    pub fn with_store(code: Arc<Code>) -> ShikiCodeblocks {
        let mut manifest = Manifest::new(
            "shiki_codeblocks",
            "ShikiCodeblocks",
            env!("CARGO_PKG_VERSION"),
            "Brings vscode-style codeblocks into Discord, powered by Shiki",
        );
        manifest.layers = vec![phoecord_core::Layer::Ui];
        manifest.authors = vec!["Vap".into()];
        manifest.vencord = Some("ShikiCodeblocks".into());
        ShikiCodeblocks { manifest, code }
    }

    fn look(host: &dyn Host) -> Look {
        let text = |key| {
            host.setting(key)
                .and_then(|v| v.as_str().map(str::to_string))
        };
        let custom = text("customTheme").filter(|t| !t.trim().is_empty());
        // A custom theme is a link to a file this port does not fetch: its name picks the
        // palette, as for the themes without a table entry.
        let theme = custom
            .or_else(|| text("theme"))
            .unwrap_or_else(|| theme_url("dark-plus"));
        let opacity = host
            .setting("bgOpacity")
            .and_then(|v| v.as_i64())
            .unwrap_or(100)
            .clamp(0, 100) as u8;
        Look {
            palette: Palette::of_theme(&theme),
            opacity,
            language_label: text("useDevIcon").as_deref() != Some(ICON_DISABLED),
            tried: text("tryDiscordHighlighter").unwrap_or_else(|| SECONDARY.into()),
        }
    }

    fn see(&self, message: &Val) {
        let (Some(id), Some(content)) = (message.id_at(&["id"]), message.str_at(&["content"]))
        else {
            // An edit that carries no text says nothing about the code.
            return;
        };
        self.code.set(id, extract_blocks(content));
    }
}

impl Default for ShikiCodeblocks {
    fn default() -> Self {
        Self::new()
    }
}

/// `GET /channels/{id}/messages`: the history the client loads.
fn is_history(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or_default();
    let mut parts = path.trim_matches('/').split('/');
    method == "GET"
        && parts.next() == Some("channels")
        && parts.next().is_some()
        && parts.next() == Some("messages")
        && parts.next().is_none()
}

impl Plugin for ShikiCodeblocks {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => matches!(*name, "MESSAGE_CREATE" | "MESSAGE_UPDATE"),
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        self.code.set_look(Self::look(host));
        match event {
            Event::RestResponse {
                method,
                route,
                body,
                ..
            } if is_history(method, route) => body.as_list().iter().for_each(|m| self.see(m)),
            Event::Dispatch { name, payload, .. } => {
                if let Some(d) = payload.get("d")
                    && matches!(name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
                {
                    self.see(d);
                }
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};

    fn kinds(lang: &str, code: &str) -> Vec<(String, Kind)> {
        highlight(lang, code).into_iter().flatten().collect()
    }

    fn send(p: &ShikiCodeblocks, h: &mut Cfg, name: &'static str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    #[test]
    fn every_theme_of_the_dropdown_has_a_name_in_both_languages() {
        for ftl in [
            include_str!("../i18n/en/shiki_codeblocks.ftl"),
            include_str!("../i18n/ru/shiki_codeblocks.ftl"),
        ] {
            for value in theme_values() {
                // The settings page names an option by the link's file.
                let file = value.rsplit('/').next().unwrap_or_default();
                let key = format!(
                    "setting-shiki-theme-option-{} = ",
                    file.trim_end_matches(".json")
                );
                assert!(ftl.lines().any(|l| l.starts_with(&key)), "{key}");
            }
        }
    }

    #[test]
    fn fences_give_a_language_and_the_code() {
        let blocks = extract_blocks("look:\n```rust\nfn main() {}\n```\nand\n```\nplain\n```");
        assert_eq!(
            blocks,
            [
                Block {
                    lang: "rust".into(),
                    code: "fn main() {}".into()
                },
                Block {
                    lang: String::new(),
                    code: "plain".into()
                }
            ]
        );
        // One line between the fences is code, not a language; an empty block is nothing.
        assert_eq!(extract_blocks("```hello world```")[0].lang, "");
        assert!(extract_blocks("``` ```").is_empty());
        assert!(
            extract_blocks("```py\nx = 1").is_empty(),
            "Discord shows an unclosed fence as text"
        );
        assert_eq!(extract_blocks(&"```a\nb```".repeat(5)).len(), MAX_BLOCKS);
    }

    #[test]
    fn rust_words_strings_comments_and_numbers_get_their_kinds() {
        let line = kinds(
            "rust",
            "let x: u32 = 42; // note\nfn go() -> Foo { \"hi\" }",
        );
        let has = |text: &str, kind| line.iter().any(|(t, k)| t == text && *k == kind);
        assert!(has("let", Kind::Keyword));
        assert!(has("u32", Kind::Type));
        assert!(has("42", Kind::Number));
        assert!(has("// note", Kind::Comment));
        assert!(has("fn", Kind::Keyword));
        assert!(has("go", Kind::Function));
        assert!(has("Foo", Kind::Type));
        assert!(has("\"hi\"", Kind::Str));
    }

    #[test]
    fn a_block_comment_and_a_triple_quote_span_lines() {
        let lines = highlight("c", "a /* one\ntwo */ b");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].last().unwrap().1, Kind::Comment);
        assert_eq!(lines[1][0], ("two */".to_string(), Kind::Comment));
        let lines = highlight("py", "s = \"\"\"a\nb\"\"\"\nx");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1][0].1, Kind::Str);
    }

    #[test]
    fn sql_is_case_blind_and_json_keys_are_not_strings() {
        assert!(kinds("sql", "SELECT 1").contains(&("SELECT".into(), Kind::Keyword)));
        let json = kinds("json", r#"{"a": "b", "n": 1, "t": true}"#);
        assert!(json.contains(&("\"a\"".into(), Kind::Type)));
        assert!(json.contains(&("\"b\"".into(), Kind::Str)));
        assert!(json.contains(&("true".into(), Kind::Constant)));
    }

    #[test]
    fn an_unknown_language_stays_plain_and_keeps_its_lines() {
        let lines = highlight("brainfuck", "+-\n>>");
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().flatten().all(|(_, k)| *k == Kind::Plain));
        assert_eq!(highlight("rust", "").len(), 1);
    }

    #[test]
    fn themes_have_links_and_palettes() {
        let values = theme_values();
        assert_eq!(values.len(), THEMES.len());
        let mut sorted = values.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), values.len(), "duplicate theme links");
        assert_eq!(values[0], theme_url("dark-plus"));
        assert_eq!(
            Palette::of_theme(&theme_url("dracula")).background,
            0x282A36
        );
        assert_eq!(Palette::of_theme(&theme_url("rose-pine-dawn")), LIGHT_PLUS);
        assert_eq!(Palette::of_theme(&theme_url("vesper")), DARK_PLUS);
        assert_eq!(Palette::of_theme(MATERIAL_CANDY), DARK_PLUS);
    }

    #[test]
    fn the_settings_decide_what_is_drawn_and_how() {
        let store = Arc::new(Code::default());
        let p = ShikiCodeblocks::with_store(store.clone());
        let d = r#"{"id":"10","content":"```rs\nlet a = 1;\n```\n```brainfuck\n+\n```"}"#;
        let mut h = Cfg::default();
        send(&p, &mut h, "MESSAGE_CREATE", d);
        let (blocks, look) = store.of_message(10).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!((look.opacity, look.language_label), (100, true));
        // Primary leaves Rust to Discord's highlighter, Always leaves everything.
        let mut h = Cfg::default()
            .with("tryDiscordHighlighter", Val::Str(PRIMARY.into()))
            .with("bgOpacity", Val::Int(40))
            .with("useDevIcon", Val::Str(ICON_DISABLED.into()))
            .with("theme", Val::Str(theme_url("nord")));
        send(&p, &mut h, "MESSAGE_CREATE", d);
        let (blocks, look) = store.of_message(10).unwrap();
        assert_eq!(
            blocks.iter().map(|b| b.lang.as_str()).collect::<Vec<_>>(),
            ["brainfuck"]
        );
        assert_eq!((look.opacity, look.language_label), (40, false));
        assert_eq!(look.palette.background, 0x2E3440);
        let mut h = Cfg::default().with("tryDiscordHighlighter", Val::Str(ALWAYS.into()));
        send(&p, &mut h, "MESSAGE_CREATE", d);
        assert!(store.of_message(10).is_none());
    }

    #[test]
    fn an_edit_replaces_the_blocks_and_one_without_text_keeps_them() {
        let store = Arc::new(Code::default());
        let p = ShikiCodeblocks::with_store(store.clone());
        let mut h = Cfg::default();
        send(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"10","content":"```js\nx\n```"}"#,
        );
        send(&p, &mut h, "MESSAGE_UPDATE", r#"{"id":"10","embeds":[]}"#);
        assert!(store.of_message(10).is_some());
        send(
            &p,
            &mut h,
            "MESSAGE_UPDATE",
            r#"{"id":"10","content":"no code"}"#,
        );
        assert!(store.of_message(10).is_none());
    }

    #[test]
    fn the_first_line_keeps_its_indentation_and_its_word() {
        let code = |text: &str| extract_blocks(text)[0].clone();
        assert_eq!(code("```\n    a\n    b```").code, "    a\n    b");
        assert_eq!(code("```rs\n\n  a\n```").code, "  a");
        // Discord takes only ASCII for a language: this line is code.
        let russian = code("```привет\nмир```");
        assert_eq!(
            (russian.lang.as_str(), russian.code.as_str()),
            ("", "привет\nмир")
        );
    }
}
