//! TypingTweaks: avatars and role colours in the typing line (Vencord: TypingTweaks).
//!
//! Ported from Vencord `src/plugins/typingTweaks/index.tsx` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; author zt). Vencord draws each typing user's avatar before their
//! name, colours the name with their highest coloured role, and, when more than three people type,
//! names two of them and counts the rest instead of the client's "Several people are typing".
//!
//! Here the plugin builds that line ([`line`]) from who the client's own typing indicator lists
//! (the loader reads them from `chat::typing::TypingIndicator`, task 2.3.15) and the names model
//! ([`crate::names`]), which it feeds from the gateway while it is on. The loader draws the line in
//! place of the client's. A typer the model has never seen leaves the client's line as it is.
//!
//! Settings, as Vencord: `showAvatars`, `showRoleColors`, `alternativeFormatting` (all default
//! `true`).
//!
//! Not ported: clicking a name to open the profile, and the typing dots next to the line (the
//! client's line, dots included, is replaced while someone the model knows types).

use crate::names::{Names, shared_names};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

const PLUGIN_ID: &str = "typing_tweaks";

/// More typers than this is "several": the client says so, Vencord names two and counts the rest.
const NAMED: usize = 3;

/// What Vencord's settings switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub avatars: bool,
    pub role_colors: bool,
    pub alternative: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            avatars: true,
            role_colors: true,
            alternative: true,
        }
    }
}

/// The words of the line, in the user's language. Spaces are added around them here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phrases {
    /// "and".
    pub and: String,
    /// "is typing…".
    pub is_typing: String,
    /// "are typing…".
    pub are_typing: String,
    /// "{$count} others", with `{count}` for the number.
    pub others: String,
    /// "Several people are typing…".
    pub several: String,
}

impl Default for Phrases {
    fn default() -> Self {
        Phrases {
            and: "and".into(),
            is_typing: "is typing…".into(),
            are_typing: "are typing…".into(),
            others: "{count} others".into(),
            several: "Several people are typing…".into(),
        }
    }
}

impl Phrases {
    /// The words in the user's language, from the typing line's strings.
    pub(crate) fn read(host: &dyn Host) -> Phrases {
        Phrases {
            and: host.t("tt-and", &[]),
            is_typing: host.t("tt-is-typing", &[]),
            are_typing: host.t("tt-are-typing", &[]),
            others: host.t("tt-others", &[("count", "{count}")]),
            several: host.t("tt-several", &[]),
        }
    }
}

/// One piece of the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// A typing user: the name shown, its role colour (`0xRRGGBB`) and avatar address when asked.
    Person {
        name: String,
        color: Option<u32>,
        avatar: Option<String>,
    },
    /// Words between the names.
    Text(String),
}

/// The CDN address of `user`'s avatar at 32 px: their own picture, or Discord's default one.
pub fn avatar_url(user: u64, hash: Option<&str>) -> String {
    match hash {
        Some(h) => {
            let ext = if h.starts_with("a_") { "gif" } else { "png" };
            format!("https://cdn.discordapp.com/avatars/{user}/{h}.{ext}?size=32")
        }
        None => format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (user >> 22) % 6
        ),
    }
}

/// The typing line for `typers` on `guild` (`None`: a DM). `None` when nobody types or a typer
/// is unknown to `names`: then the client's own line stays.
pub fn line(
    names: &Names,
    guild: Option<u64>,
    typers: &[u64],
    options: Options,
    phrases: &Phrases,
) -> Option<Vec<Part>> {
    if typers.is_empty() {
        return None;
    }
    if typers.len() > NAMED && !options.alternative {
        return Some(vec![Part::Text(phrases.several.clone())]);
    }
    let shown = if typers.len() > NAMED {
        2
    } else {
        typers.len()
    };
    let mut people = Vec::with_capacity(shown);
    for &user in &typers[..shown] {
        let who = names.who(guild, user)?;
        people.push(Part::Person {
            name: who.shown().to_string(),
            color: guild
                .filter(|_| options.role_colors)
                .and_then(|g| names.role_color(g, user)),
            avatar: options
                .avatars
                .then(|| avatar_url(user, names.avatar(user).as_deref())),
        });
    }
    let rest = typers.len() - shown;
    let mut parts = Vec::with_capacity(2 * shown + 2);
    let last = people.len() - 1;
    for (i, person) in people.into_iter().enumerate() {
        if i > 0 {
            let joint = if i == last && rest == 0 {
                format!(" {} ", phrases.and)
            } else {
                ", ".to_string()
            };
            parts.push(Part::Text(joint));
        }
        parts.push(person);
    }
    if rest > 0 {
        let others = phrases.others.replace("{count}", &rest.to_string());
        parts.push(Part::Text(format!(" {} {}", phrases.and, others)));
    }
    let verb = if typers.len() == 1 {
        &phrases.is_typing
    } else {
        &phrases.are_typing
    };
    parts.push(Part::Text(format!(" {verb}")));
    Some(parts)
}

/// The client's own line, plain (NoTypingAnimation without TypingTweaks, P.40): the names
/// without role colours or avatars, and "Several people are typing…" past three, as the client
/// says it.
pub fn plain_line(
    names: &Names,
    guild: Option<u64>,
    typers: &[u64],
    phrases: &Phrases,
) -> Option<Vec<Part>> {
    let plain = Options {
        avatars: false,
        role_colors: false,
        alternative: false,
    };
    line(names, guild, typers, plain, phrases)
}

/// What the plugin last read, for the loader's typing line. `None` before it ran.
#[derive(Default)]
pub struct Shared {
    state: Mutex<Option<(Options, Phrases)>>,
}

impl Shared {
    /// The settings and words the plugin last read.
    pub fn get(&self) -> Option<(Options, Phrases)> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, options: Options, phrases: Phrases) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = Some((options, phrases));
    }

    /// The line for `typers`, with the plugin's settings and words (the defaults before it ran).
    pub fn line(&self, names: &Names, guild: Option<u64>, typers: &[u64]) -> Option<Vec<Part>> {
        let (options, phrases) = self.get().unwrap_or_default();
        line(names, guild, typers, options, &phrases)
    }
}

/// The settings of the built-in plugin, which the loader's typing line reads.
pub fn shared_typing() -> Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct TypingTweaks {
    manifest: Manifest,
    names: Arc<Names>,
    shared: Arc<Shared>,
}

impl TypingTweaks {
    pub fn new() -> TypingTweaks {
        TypingTweaks::with(shared_names(), shared_typing())
    }

    /// The plugin, feeding `names` and keeping its settings in `shared`.
    pub fn with(names: Arc<Names>, shared: Arc<Shared>) -> TypingTweaks {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "TypingTweaks",
            env!("CARGO_PKG_VERSION"),
            "Avatars and role colours in the typing line",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["zt".into()];
        m.vencord = Some("TypingTweaks".into());
        TypingTweaks {
            manifest: m,
            names,
            shared,
        }
    }

    fn options(host: &dyn Host) -> Options {
        let on = |key: &str| host.setting(key).and_then(|v| v.as_bool()) != Some(false);
        Options {
            avatars: on("showAvatars"),
            role_colors: on("showRoleColors"),
            alternative: on("alternativeFormatting"),
        }
    }
}

impl Default for TypingTweaks {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for TypingTweaks {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if crate::state::is_one_of(name, crate::names::EVENTS))
    }

    /// The names come from the gateway: without this the loader never decodes it.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event {
            self.names.observe(name, payload);
            self.shared.set(Self::options(host), Phrases::read(host));
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_core::Val;
    use phoecord_plugin_runtime::Chain;

    const G: u64 = 1_324_239_354_154_975_252;
    const ANN: u64 = 168_290_535_847_493_632;
    const BOB: u64 = 336_081_411_050_045_440;
    const CAT: u64 = 616_804_948_604_223_520;
    const DAN: u64 = 1_218_022_995_025_592_330;
    const HASH: &str = "0123456789abcdef0123456789abcdef";

    fn model() -> Names {
        let names = Names::default();
        names.observe(
            "GUILD_CREATE",
            &j(&format!(
                r#"{{"id":"{G}","owner_id":"{ANN}",
                    "roles":[{{"id":"301","color":16711680,"position":2}}],
                    "members":[
                      {{"user":{{"id":"{ANN}","username":"ann","avatar":"{HASH}"}},"nick":"Annie","roles":["301"]}},
                      {{"user":{{"id":"{BOB}","username":"bob","global_name":"Bob","avatar":null}},"roles":[]}},
                      {{"user":{{"id":"{CAT}","username":"cat"}},"roles":[]}},
                      {{"user":{{"id":"{DAN}","username":"dan"}},"roles":[]}}]}}"#
            )),
        );
        names
    }

    fn texts(parts: &[Part]) -> String {
        parts
            .iter()
            .map(|p| match p {
                Part::Person { name, .. } => name.as_str(),
                Part::Text(t) => t.as_str(),
            })
            .collect()
    }

    fn of(typers: &[u64], options: Options) -> Option<Vec<Part>> {
        line(&model(), Some(G), typers, options, &Phrases::default())
    }

    #[test]
    fn one_typer_gets_the_role_colour_and_avatar() {
        let parts = of(&[ANN], Options::default()).unwrap();
        assert_eq!(texts(&parts), "Annie is typing…");
        assert_eq!(
            parts[0],
            Part::Person {
                name: "Annie".into(),
                color: Some(0xFF0000),
                avatar: Some(format!(
                    "https://cdn.discordapp.com/avatars/{ANN}/{HASH}.png?size=32"
                )),
            }
        );
    }

    #[test]
    fn a_user_without_an_avatar_gets_the_default_one() {
        let parts = of(&[BOB], Options::default()).unwrap();
        let Part::Person { avatar, color, .. } = &parts[0] else {
            panic!("{parts:?}")
        };
        assert_eq!(color, &None, "no coloured role");
        assert_eq!(
            avatar.as_deref(),
            Some(
                format!(
                    "https://cdn.discordapp.com/embed/avatars/{}.png",
                    (BOB >> 22) % 6
                )
                .as_str()
            )
        );
        assert!(avatar_url(1, Some("a_x")).ends_with(".gif?size=32"));
    }

    #[test]
    fn names_are_joined_as_a_sentence() {
        assert_eq!(
            texts(&of(&[ANN, BOB], Options::default()).unwrap()),
            "Annie and Bob are typing…"
        );
        assert_eq!(
            texts(&of(&[ANN, BOB, CAT], Options::default()).unwrap()),
            "Annie, Bob and cat are typing…"
        );
    }

    #[test]
    fn several_typers_are_named_and_counted_or_left_several() {
        let all = [ANN, BOB, CAT, DAN];
        assert_eq!(
            texts(&of(&all, Options::default()).unwrap()),
            "Annie, Bob and 2 others are typing…"
        );
        let plain = Options {
            alternative: false,
            ..Options::default()
        };
        assert_eq!(
            texts(&of(&all, plain).unwrap()),
            "Several people are typing…"
        );
    }

    #[test]
    fn switched_off_parts_are_left_out() {
        let bare = Options {
            avatars: false,
            role_colors: false,
            alternative: true,
        };
        assert_eq!(
            of(&[ANN], bare).unwrap()[0],
            Part::Person {
                name: "Annie".into(),
                color: None,
                avatar: None,
            }
        );
        // In a DM there is no role colour.
        let dm = line(
            &model(),
            None,
            &[ANN],
            Options::default(),
            &Phrases::default(),
        )
        .unwrap();
        assert!(matches!(&dm[0], Part::Person { name, color: None, .. } if name == "ann"));
    }

    #[test]
    fn nobody_or_a_stranger_leaves_the_clients_line() {
        assert_eq!(of(&[], Options::default()), None);
        assert_eq!(
            of(&[ANN, 1_000_000_000_000_000_000], Options::default()),
            None
        );
    }

    #[test]
    fn the_plugin_feeds_the_model_and_keeps_its_settings_in_russian() {
        let names = Arc::new(Names::default());
        let shared = Arc::new(Shared::default());
        let chain = Chain::new(vec![Box::new(TypingTweaks::with(
            names.clone(),
            shared.clone(),
        ))]);
        let mut h = Rec {
            lang: "ru",
            ..Rec::default()
        };
        h.settings.insert("showAvatars".into(), Val::Bool(false));
        let mut d = j(&format!(
            r#"{{"guild_id":"{G}","author":{{"id":"{ANN}","username":"ann"}}}}"#
        ));
        chain.dispatch(&mut h, "MESSAGE_CREATE", &mut d, &mut Vec::new());
        let (options, phrases) = shared.get().unwrap();
        assert!(!options.avatars && options.role_colors && options.alternative);
        let parts = shared.line(&names, Some(G), &[ANN, ANN]).unwrap();
        assert_eq!(texts(&parts), format!("ann и ann {}", phrases.are_typing));
        assert_ne!(
            phrases.are_typing, "tt-are-typing",
            "the Russian words are there"
        );
        assert!(phrases.others.contains("{count}"));
    }
}
