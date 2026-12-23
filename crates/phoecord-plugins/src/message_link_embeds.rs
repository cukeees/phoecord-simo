//! MessageLinkEmbeds: previews of linked Discord messages.
//!
//! Ported from Vencord `src/plugins/messageLinkEmbeds/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; authors TheSun, Ven, RyanCaoDev). Vencord renders the linked
//! message inside the client with its own message component. PhoeCord has no message component to
//! borrow yet, so the data part attaches an ordinary rich **embed** to the message that contains
//! the link: author name and avatar, the text (cut to 600 characters, or "[no content, N
//! attachments]"), the first image attachment, the original timestamp, and a footer with the
//! channel and message ids. Every client draws that without changes. It is the same thing Vencord's
//! "automod embed" mode shows.
//!
//! **Under the message (P.6).** Where PhoeCord draws the message rows in this process (the
//! loader's row UI, [`Previews::show_in_rows`]), no embed is added: the plugin keeps a
//! [`Preview`] per link ([`Previews::of_message`]) and the row draws it under the message the
//! way Vencord's accessory does: a panel with the place ("Server · #channel", "Direct Message"),
//! then the linked message, its author's avatar, name and time, its text and its pictures (at
//! most 400 by 300 pixels). `messageBackgroundColor` gives the linked message its own panel;
//! `automodEmbeds` (`never`, the default, `prefer`, `always`) picks Vencord's smaller look
//! without the avatar (with `prefer` only when the message has nothing but text and pictures).
//! The plugin learns server and channel names from the gateway (`READY`, `GUILD_*`,
//! `CHANNEL_*`).
//!
//! How it works: a message (new, edited, or a page of history) is scanned for
//! `https://discord.com/channels/{guild|@me}/{channel}/{message}` links (also `ptb.`, `canary.`
//! and `discordapp.com`; `<link>` with angle brackets is left alone, as Vencord does). The
//! linked message is loaded with `GET /channels/{id}/messages?limit=1&around={id}` through
//! `Host::rest`, so only what your account may read is shown; a 403 or 404 is remembered and the
//! link is skipped. Up to `max_links` (default 3) links per message, `max_per_minute` lookups in
//! total (default 20), 200 embeds cached in memory.
//!
//! Settings (`[plugins.message_link_embeds]`), names as in Vencord: `listMode` (`blacklist`, the
//! default, or `whitelist`) and `idList` (comma-separated guild, channel or author ids);
//! `messageBackgroundColor` and `automodEmbeds` for the previews under the message.
//!
//! `/phoecord linkembeds [clear]` shows how many linked messages are cached; `clear` empties the
//! cache (Vencord's "Clear the linked message cache" button).

use crate::commands::{FnCmd, Subcommand};
use crate::late::{self, Late};
use crate::state::{Bounded, Guilds, Shared, dispatch_data, dispatch_data_mut, is_one_of};
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

const PLUGIN_ID: &str = "message_link_embeds";
const DEFAULT_MAX_LINKS: i64 = 3;
const DEFAULT_PER_MINUTE: i64 = 20;
const CACHE_CAP: usize = 200;
const MAX_TEXT: usize = 600;
const EMBED_COLOR: i64 = 0x2b2d31;
/// When the lookups go on after a limit stopped them.
const RETRY_MS: u64 = 5200;
/// The most messages whose previews are kept for the rows.
const MAX_MESSAGES: usize = 2000;
/// Vencord's largest picture in a preview.
const MAX_WIDTH: u32 = 400;
const MAX_HEIGHT: u32 = 300;
/// Vencord's at most five previews under one message.
const MAX_PREVIEWS: usize = 5;

/// Where the linked message is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A server channel: the names when the plugin has seen them.
    Server {
        guild: Option<String>,
        channel: Option<String>,
    },
    DirectMessage,
}

/// One picture of a preview, sized as Vencord's `computeWidthAndHeight`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

/// What the row draws for one linked message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub url: String,
    pub place: Place,
    pub author: String,
    /// The author's avatar, 64 pixels (the default one when they have none).
    pub avatar: String,
    /// The linked message's time, as Discord sends it (ISO 8601).
    pub time: Option<String>,
    /// Its text, cut to 600 characters; empty when it has none.
    pub text: String,
    /// With no text: how many attachments and embeds it has (Vencord's "[no content, …]").
    pub attachments: usize,
    pub embeds: usize,
    pub pictures: Vec<Picture>,
    /// Vencord's automod look: no avatar, smaller.
    pub compact: bool,
    /// `messageBackgroundColor`: the linked message on a panel of its own.
    pub background: bool,
}

/// The previews the row UI draws, per message that links others.
pub struct Previews {
    in_rows: AtomicBool,
    messages: Mutex<Bounded<u64, Vec<Preview>>>,
    redraw: OnceLock<fn(u64)>,
}

impl Default for Previews {
    fn default() -> Self {
        Previews {
            in_rows: AtomicBool::new(false),
            messages: Mutex::new(Bounded::new(MAX_MESSAGES)),
            redraw: OnceLock::new(),
        }
    }
}

impl Previews {
    /// The message rows draw the previews: no embed is added to the messages from now on.
    pub fn show_in_rows(&self) {
        self.in_rows.store(true, Ordering::Release);
    }

    /// `redraw` has a message's row drawn again: its previews came after it.
    pub fn redraw_with(&self, redraw: fn(u64)) {
        let _ = self.redraw.set(redraw);
    }

    fn in_rows(&self) -> bool {
        self.in_rows.load(Ordering::Acquire)
    }

    /// The previews under message `id`, in the order of its links.
    pub fn of_message(&self, id: u64) -> Vec<Preview> {
        self.lock().get(&id).cloned().unwrap_or_default()
    }

    fn set(&self, id: u64, previews: Vec<Preview>) {
        let mut messages = self.lock();
        if previews.is_empty() {
            messages.remove(&id);
        } else {
            messages.insert(id, previews);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Bounded<u64, Vec<Preview>>> {
        self.messages.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The previews of the built-in plugin, which the row UI in the same process reads.
pub fn shared_previews() -> Arc<Previews> {
    static SHARED: OnceLock<Arc<Previews>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

#[derive(Default)]
struct Budget {
    start: Option<Instant>,
    used: i64,
}

impl Budget {
    fn take(&mut self, per_minute: i64) -> bool {
        let now = Instant::now();
        if self
            .start
            .is_none_or(|s| now.duration_since(s) >= Duration::from_secs(60))
        {
            self.start = Some(now);
            self.used = 0;
        }
        if self.used >= per_minute {
            return false;
        }
        self.used += 1;
        true
    }
}

/// Link -> the linked message (`None`: not readable, do not ask again).
#[derive(Default)]
struct State {
    cache: HashMap<(u64, u64), Option<Val>>,
    order: VecDeque<(u64, u64)>,
    budget: Budget,
    guilds: Guilds,
}

impl State {
    fn remember(&mut self, key: (u64, u64), linked: Option<Val>) {
        if self.cache.insert(key, linked).is_none() {
            self.order.push_back(key);
            while self.order.len() > CACHE_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.cache.remove(&old);
                }
            }
        }
    }
}

pub struct MessageLinkEmbeds {
    manifest: Manifest,
    state: Shared<State>,
    previews: Arc<Previews>,
    late: Arc<Late>,
}

impl MessageLinkEmbeds {
    pub fn new() -> MessageLinkEmbeds {
        MessageLinkEmbeds::with_previews(shared_previews())
    }

    /// A plugin that keeps its previews in `previews`.
    pub fn with_previews(previews: Arc<Previews>) -> MessageLinkEmbeds {
        MessageLinkEmbeds {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "MessageLinkEmbeds",
                    env!("CARGO_PKG_VERSION"),
                    "Previews of linked Discord messages",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("MessageLinkEmbeds".into());
                m
            },
            state: Shared::default(),
            previews,
            late: late::shared(),
        }
    }

    /// `/phoecord linkembeds [clear]`. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "linkembeds",
            "Show or clear the cache of linked message previews",
            move |_host, args| {
                let mut st = state.lock();
                let n = st.cache.values().filter(|e| e.is_some()).count();
                if args.get("action").map(str::trim) == Some("clear") {
                    st.cache.clear();
                    st.order.clear();
                    format!("Cleared the linked message cache ({n} previews).")
                } else {
                    format!(
                        "{n} linked message previews cached ({} links unreadable). Use `clear` to empty it.",
                        st.cache.len() - n
                    )
                }
            },
        )
        .option("action", "`clear` to empty the cache", false)
        .boxed()
    }
}

impl Default for MessageLinkEmbeds {
    fn default() -> Self {
        Self::new()
    }
}

fn is_history(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or("");
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    method == "GET" && matches!(seg.as_slice(), ["channels", _, "messages"])
}

fn is_message_event(name: &str) -> bool {
    matches!(name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
}

/// One message link found in text.
#[derive(Clone, Debug, PartialEq)]
struct Link {
    url: String,
    guild: Option<u64>,
    channel: u64,
    message: u64,
}

fn is_discord_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    ["discord.com", "discordapp.com"]
        .iter()
        .any(|d| h == *d || h.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
}

fn snowflake(s: &str) -> Option<u64> {
    (17..=20)
        .contains(&s.len())
        .then(|| s.parse().ok())
        .flatten()
}

/// Message links in `content`, in order, without duplicates.
fn find_links(content: &str, max: usize) -> Vec<Link> {
    let mut out: Vec<Link> = Vec::new();
    for (start, _) in content.match_indices("http") {
        if out.len() >= max {
            break;
        }
        // `<https://…>` is how Discord writes "no embed"; Vencord skips it too.
        if content[..start].ends_with('<') {
            continue;
        }
        let tail = &content[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | ')' | ']' | '|' | '"'))
            .unwrap_or(tail.len());
        let url = &tail[..end];
        let Some(rest) = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
        else {
            continue;
        };
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        if !is_discord_host(host) {
            continue;
        }
        let path = path.split(['?', '#']).next().unwrap_or("");
        let seg: Vec<&str> = path.split('/').collect();
        let ["channels", g, c, m, ..] = seg.as_slice() else {
            continue;
        };
        let (guild, ok) = match *g {
            "@me" => (None, true),
            g => (snowflake(g), snowflake(g).is_some()),
        };
        let (Some(channel), Some(message)) = (snowflake(c), snowflake(m)) else {
            continue;
        };
        if !ok {
            continue;
        }
        if out.iter().any(|l| l.message == message) {
            continue;
        }
        out.push(Link {
            url: url.to_string(),
            guild,
            channel,
            message,
        });
    }
    out
}

/// Blacklist / whitelist check against `idList` for guild, channel and author.
fn allowed(host: &dyn Host, link: &Link, author: Option<u64>) -> bool {
    let list = host
        .setting("idList")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    let ids: Vec<u64> = list
        .split([',', ' ', '\n'])
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let listed = [link.guild, Some(link.channel), author]
        .into_iter()
        .flatten()
        .any(|id| ids.contains(&id));
    match host
        .setting("listMode")
        .and_then(|v| v.as_str().map(str::to_string))
    {
        Some(m) if m == "whitelist" => listed,
        _ => !listed,
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push('…');
    t
}

/// The embed that stands for `linked` (a message object) behind `link`.
fn build_embed(link: &Link, linked: &Val) -> Val {
    let attachments = linked.get("attachments").map(Val::as_list).unwrap_or(&[]);
    let embeds = linked.get("embeds").map(Val::as_list).unwrap_or(&[]);
    let text = linked.str_at(&["content"]).unwrap_or("");
    let description = if text.is_empty() {
        match (attachments.len(), embeds.len()) {
            (0, 0) => String::new(),
            (a, 0) => format!("[no content, {a} attachment{}]", plural(a)),
            (0, e) => format!("[no content, {e} embed{}]", plural(e)),
            (a, e) => format!(
                "[no content, {a} attachment{} and {e} embed{}]",
                plural(a),
                plural(e)
            ),
        }
    } else {
        truncate(text, MAX_TEXT)
    };
    let name = linked
        .str_at(&["author", "global_name"])
        .filter(|s| !s.is_empty())
        .or_else(|| linked.str_at(&["author", "username"]))
        .unwrap_or("Unknown user");
    let mut author = Val::map();
    author.set("name", Val::Str(name.to_string()));
    author.set("url", Val::Str(link.url.clone()));
    if let (Some(uid), Some(hash)) = (
        linked.str_at(&["author", "id"]),
        linked.str_at(&["author", "avatar"]),
    ) {
        author.set(
            "icon_url",
            Val::Str(format!(
                "https://cdn.discordapp.com/avatars/{uid}/{hash}.png?size=64"
            )),
        );
    }
    let mut footer = Val::map();
    footer.set(
        "text",
        Val::Str(format!(
            "Linked message · {} / {}",
            link.channel, link.message
        )),
    );
    let mut e = Val::map();
    e.set("type", Val::Str("rich".into()));
    e.set("url", Val::Str(link.url.clone()));
    e.set("color", Val::Int(EMBED_COLOR));
    e.set("author", author);
    if !description.is_empty() {
        e.set("description", Val::Str(description));
    }
    e.set("footer", footer);
    if let Some(ts) = linked.str_at(&["timestamp"]) {
        e.set("timestamp", Val::Str(ts.to_string()));
    }
    let image = attachments.iter().find(|a| {
        a.str_at(&["content_type"])
            .is_some_and(|t| t.starts_with("image/"))
    });
    if let Some(url) = image.and_then(|a| a.str_at(&["url"])) {
        let mut img = Val::map();
        img.set("url", Val::Str(url.to_string()));
        e.set("image", img);
    }
    e
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Vencord's `computeWidthAndHeight`: at most 400 wide and 300 high, the shape kept.
fn fit(width: u32, height: u32) -> (u32, u32) {
    let ratio = |a: u32, b: u32, c: u32| {
        ((u64::from(a) * u64::from(c)) as f64 / f64::from(b.max(1))).round() as u32
    };
    if width > height {
        let w = width.min(MAX_WIDTH);
        (w, ratio(height, width, w))
    } else {
        let h = height.min(MAX_HEIGHT);
        (ratio(width, height, h), h)
    }
}

fn is_tenor(url: &str) -> bool {
    url.starts_with("https://tenor.com/") || url.starts_with("https://www.tenor.com/")
}

/// Vencord's `getImages`: the image attachments and image embeds, sized.
fn pictures(linked: &Val) -> Vec<Picture> {
    let mut out = Vec::new();
    let mut push = |o: &Val| {
        let (Some(url), Some(w), Some(h)) = (
            o.str_at(&["proxy_url"]).or_else(|| o.str_at(&["url"])),
            o.get("width").and_then(Val::as_i64),
            o.get("height").and_then(Val::as_i64),
        ) else {
            return;
        };
        if w <= 0 || h <= 0 || !url.starts_with("https://") {
            return;
        }
        let (width, height) = fit(w as u32, h as u32);
        out.push(Picture {
            url: url.to_string(),
            width,
            height,
        });
    };
    for a in linked.get("attachments").map(Val::as_list).unwrap_or(&[]) {
        if a.str_at(&["content_type"])
            .is_some_and(|t| t.starts_with("image/"))
        {
            push(a);
        }
    }
    for e in linked.get("embeds").map(Val::as_list).unwrap_or(&[]) {
        if e.str_at(&["type"]) == Some("image")
            && let Some(o) = e.get("image").or_else(|| e.get("thumbnail"))
        {
            push(o);
        }
    }
    out
}

/// Vencord's `requiresRichEmbed`: components, a file that is not a picture, or an embed that is
/// not a picture or a GIF.
fn requires_rich(linked: &Val) -> bool {
    let list = |k| linked.get(k).map(Val::as_list).unwrap_or(&[]);
    !list("components").is_empty()
        || list("attachments").iter().any(|a| {
            !a.str_at(&["content_type"])
                .is_some_and(|t| t.starts_with("image/"))
        })
        || list("embeds").iter().any(|e| match e.str_at(&["type"]) {
            Some("image") => false,
            Some("gifv") => e.str_at(&["url"]).is_none_or(is_tenor),
            _ => true,
        })
}

/// The preview of `linked` behind `link`.
fn build_preview(host: &dyn Host, guilds: &Guilds, link: &Link, linked: &Val) -> Preview {
    let place = match link.guild {
        None => Place::DirectMessage,
        Some(guild) => Place::Server {
            guild: guilds
                .guild(guild)
                .map(|g| g.name.clone())
                .filter(|n| !n.is_empty()),
            channel: guilds
                .channel(link.channel)
                .map(|c| c.name.clone())
                .filter(|n| !n.is_empty()),
        },
    };
    let author = linked
        .str_at(&["author", "global_name"])
        .filter(|s| !s.is_empty())
        .or_else(|| linked.str_at(&["author", "username"]))
        .unwrap_or("Unknown user")
        .to_string();
    let uid = linked.id_at(&["author", "id"]).unwrap_or(0);
    let avatar = match linked.str_at(&["author", "avatar"]) {
        Some(hash) => format!("https://cdn.discordapp.com/avatars/{uid}/{hash}.png?size=64"),
        None => format!(
            "https://cdn.discordapp.com/embed/avatars/{}.png",
            (uid >> 22) % 6
        ),
    };
    let count = |k| linked.get(k).map(Val::as_list).unwrap_or(&[]).len();
    let mode = host
        .setting("automodEmbeds")
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    Preview {
        url: link.url.clone(),
        place,
        author,
        avatar,
        time: linked.str_at(&["timestamp"]).map(str::to_string),
        text: truncate(linked.str_at(&["content"]).unwrap_or(""), MAX_TEXT),
        attachments: count("attachments"),
        embeds: count("embeds"),
        pictures: pictures(linked),
        compact: mode == "always" || (mode == "prefer" && !requires_rich(linked)),
        background: host
            .setting("messageBackgroundColor")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

/// How the lookups of a message's links ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// What can be known is known.
    Done,
    /// `max_per_minute` or the host's limit: the rest can be asked for later.
    Limited,
}

/// Loads the linked messages that are not known yet. Asks without holding `state`: the gateway
/// must not wait for it.
fn ask(host: &mut dyn Host, state: &Shared<State>, links: &[Link]) -> Asked {
    let per_minute = host
        .setting("max_per_minute")
        .and_then(|v| v.as_i64())
        .filter(|n| *n >= 0)
        .unwrap_or(DEFAULT_PER_MINUTE);
    for link in links {
        let key = (link.channel, link.message);
        {
            let mut st = state.lock();
            if st.cache.contains_key(&key) {
                continue;
            }
            if !st.budget.take(per_minute) {
                return Asked::Limited;
            }
        }
        let route = format!(
            "/channels/{}/messages?limit=1&around={}",
            link.channel, link.message
        );
        match host.rest("GET", &route, None) {
            Ok(r) if r.status == 200 => {
                let first = r.body.as_ref().and_then(|b| b.as_list().first().cloned());
                let linked = first.filter(|m| m.id_at(&["id"]) == Some(link.message));
                state.lock().remember(key, linked);
            }
            Ok(r) if r.status == 403 || r.status == 404 => state.lock().remember(key, None),
            Ok(r) if r.status == 429 => return Asked::Limited,
            Ok(_) => return Asked::Done,
            Err(e) => {
                host.log(&format!("linked message lookup skipped: {e}"));
                return if e.starts_with("rate limited") {
                    Asked::Limited
                } else {
                    Asked::Done
                };
            }
        }
    }
    Asked::Done
}

/// The links of `msg` that get a preview and have none yet; `None` without a text.
fn links_of(host: &dyn Host, rows: bool, msg: &Val) -> Option<Vec<Link>> {
    let content = msg.str_at(&["content"])?;
    if !content.contains("/channels/") {
        return Some(Vec::new());
    }
    let max = host
        .setting("max_links")
        .and_then(|v| v.as_i64())
        .filter(|n| *n >= 0)
        .unwrap_or(DEFAULT_MAX_LINKS) as usize;
    let max = if rows { max.min(MAX_PREVIEWS) } else { max };
    let author = msg.id_at(&["author", "id"]);
    let embeds = msg.get("embeds").map(Val::as_list).unwrap_or_default();
    let have = |url: &str| {
        embeds
            .iter()
            .any(|e| e.str_at(&["type"]) == Some("rich") && e.str_at(&["url"]) == Some(url))
    };
    let mut links = find_links(content, max);
    links.retain(|link| (rows || !have(&link.url)) && allowed(host, link, author));
    Some(links)
}

/// Adds the embeds of `msg`'s links that are known, or, when the rows draw them, keeps their
/// previews. Whether `msg` changed, and the links still to be asked for.
fn fix_message(
    host: &dyn Host,
    st: &State,
    previews: &Previews,
    msg: &mut Val,
) -> (bool, Vec<Link>) {
    let rows = previews.in_rows();
    let Some(links) = links_of(host, rows, msg) else {
        return (false, Vec::new());
    };
    let mut add = Vec::new();
    let mut shown = Vec::new();
    let mut unknown = Vec::new();
    for link in links {
        match st.cache.get(&(link.channel, link.message)) {
            Some(Some(m)) if rows => shown.push(build_preview(host, &st.guilds, &link, m)),
            Some(Some(m)) => add.push(build_embed(&link, m)),
            Some(None) => {}
            None => unknown.push(link),
        }
    }
    if rows {
        if let Some(id) = msg.id_at(&["id"]) {
            // None: also an edit that took the links out.
            previews.set(id, shown);
        }
        return (false, unknown);
    }
    if add.is_empty() {
        return (false, unknown);
    }
    if let Some(list) = msg.get_mut("embeds").and_then(Val::as_list_mut) {
        list.extend(add);
    } else {
        msg.set("embeds", Val::List(add));
    }
    (true, unknown)
}

impl MessageLinkEmbeds {
    /// The timer: loads the messages linked in those that wait, and gives the client the
    /// previews.
    fn look_up_late(&self, host: &mut dyn Host) {
        let rows = self.previews.in_rows();
        let mut again = false;
        // All lookups first: what is sent leaves only after this whole round, and by then the
        // client may have got a newer version of a message settled before a slow lookup.
        let mut round = Vec::new();
        for (id, msg) in self.late.of(host, PLUGIN_ID) {
            let links = links_of(host, rows, &msg).unwrap_or_default();
            round.push((id, ask(host, &self.state, &links)));
        }
        for (id, asked) in round {
            self.late.settle(PLUGIN_ID, id, |msg| {
                let (changed, unknown) = fix_message(host, &self.state.lock(), &self.previews, msg);
                if changed || rows {
                    // With the rows on the embeds are the same: the row is drawn again.
                    host.emit_dispatch(late::update(msg, &["embeds"]));
                }
                if rows && let Some(redraw) = self.previews.redraw.get() {
                    redraw(id);
                }
                let wait = asked == Asked::Limited && !unknown.is_empty();
                again |= wait;
                wait
            });
        }
        if again {
            self.late.come_back(host, PLUGIN_ID, RETRY_MS);
        }
    }
}

impl Plugin for MessageLinkEmbeds {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                is_message_event(name) || is_one_of(name, Guilds::EVENTS) || *name == TIMER_EVENT
            }
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } if is_one_of(name, Guilds::EVENTS) => {
                self.state
                    .lock()
                    .guilds
                    .observe(name, dispatch_data(payload));
                Verdict::Pass
            }
            Event::Dispatch { name, payload, .. } if name == TIMER_EVENT => {
                if self.late.is_due(host, PLUGIN_ID, name, payload) {
                    self.look_up_late(host);
                }
                Verdict::Pass
            }
            Event::Dispatch { name, payload, .. } if is_message_event(name) => {
                let msg = dispatch_data_mut(payload);
                let (changed, unknown) = fix_message(host, &self.state.lock(), &self.previews, msg);
                if !unknown.is_empty() {
                    // The message does not wait for the lookup.
                    self.late.wait(host, PLUGIN_ID, msg, late::SOON_MS);
                }
                if changed {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } if is_history(method, route) => {
                let Some(list) = body.as_list_mut() else {
                    return Verdict::Pass;
                };
                let rows = self.previews.in_rows();
                let mut changed = false;
                for msg in list.iter_mut() {
                    let links = links_of(host, rows, msg).unwrap_or_default();
                    ask(host, &self.state, &links);
                    changed |= fix_message(host, &self.state.lock(), &self.previews, msg).0;
                }
                if changed {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::{Rec, j};

    const LINK: &str =
        "https://discord.com/channels/111111111111111111/222222222222222222/333333333333333333";
    const ROUTE: &str = "/channels/222222222222222222/messages?limit=1&around=333333333333333333";
    const LINKED: &str = r#"[{"id":"333333333333333333","content":"hello world","timestamp":"2026-01-01T00:00:00.000000+00:00",
        "author":{"id":"5","username":"zed","global_name":"Zed","avatar":"abc"},
        "attachments":[{"url":"https://cdn/x.png","content_type":"image/png"}]}]"#;

    const LINKED_PICTURE: &str = r#"[{"id":"333333333333333333","content":"hello world","timestamp":"2026-01-01T00:00:00.000000+00:00",
        "author":{"id":"5","username":"zed","global_name":"Zed","avatar":"abc"},
        "attachments":[{"url":"https://cdn/x.png","proxy_url":"https://media/x.png","content_type":"image/png","width":800,"height":400}]}]"#;

    fn event(p: &MessageLinkEmbeds, h: &mut Rec, name: &str, payload: &mut Val) -> Verdict {
        let mut extra = Vec::new();
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload,
                extra: &mut extra,
            },
        )
    }

    fn tick(p: &MessageLinkEmbeds, h: &mut Rec) {
        event(p, h, TIMER_EVENT, &mut j(r#"{"d":{"tag":"late:0"}}"#));
    }

    /// The message as the client has it in the end: the event, then its late update.
    fn create(p: &MessageLinkEmbeds, h: &mut Rec, payload: &mut Val) -> Verdict {
        let asked = h.rest_calls.len();
        let verdict = event(p, h, "MESSAGE_CREATE", payload);
        assert_eq!(h.rest_calls.len(), asked, "the gateway does not wait");
        tick(p, h);
        let Some(update) = h.dispatched.pop() else {
            return verdict;
        };
        let d = update.get("d").unwrap();
        assert!(d.get("content").is_none(), "only the embeds");
        payload.set("embeds", d.get("embeds").unwrap().clone());
        Verdict::Changed
    }

    #[test]
    fn a_link_edited_out_meanwhile_gets_no_preview_and_a_limit_is_waited_out() {
        let p = MessageLinkEmbeds::new();
        let mut h = Rec::default().answer("GET", ROUTE, 429, "{}");
        event(&p, &mut h, "MESSAGE_CREATE", &mut msg(LINK));
        tick(&p, &mut h);
        assert_eq!(h.scheduled.last().unwrap().0, RETRY_MS);
        let mut h = h.answer("GET", ROUTE, 200, LINKED);
        p.late.saw(
            "MESSAGE_UPDATE",
            &j(r#"{"id":"1","content":"gone","embeds":[]}"#),
        );
        tick(&p, &mut h);
        assert!(h.dispatched.is_empty() && p.late.is_empty());
        assert_eq!(h.rest_calls.len(), 1);
    }

    #[test]
    fn a_preview_and_a_calmer_title_that_come_late_both_stay() {
        let p = MessageLinkEmbeds::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, LINKED);
        let mut m = msg(LINK);
        event(&p, &mut h, "MESSAGE_CREATE", &mut m);
        // What Dearrow's late update did to the shared copy.
        p.late.wait(&mut h, "dearrow", &m, late::SOON_MS);
        p.late.settle("dearrow", 1, |m| {
            m.set("embeds", j(r#"[{"title":"calm"}]"#));
            false
        });
        tick(&p, &mut h);
        let sent = h.dispatched[0].at(&["d", "embeds"]).unwrap().as_list();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].str_at(&["title"]), Some("calm"));
    }

    #[test]
    fn an_embed_that_comes_while_another_message_is_looked_up_stays() {
        let p = MessageLinkEmbeds::new();
        let other = LINK.replace("333333333333333333", "444444444444444444");
        let mut h = Rec::default().answer("GET", ROUTE, 200, LINKED);
        let late = p.late.clone();
        h.on_rest = Some(Box::new(move |call| {
            if call.contains("around=444444444444444444") {
                late.saw(
                    "MESSAGE_UPDATE",
                    &j(r#"{"id":"1","embeds":[{"title":"discord's own"}]}"#),
                );
            }
        }));
        event(&p, &mut h, "MESSAGE_CREATE", &mut msg(LINK));
        let mut second = msg(&other);
        second.set("id", Val::Str("2".into()));
        event(&p, &mut h, "MESSAGE_CREATE", &mut second);
        tick(&p, &mut h);
        assert_eq!(h.rest_calls.len(), 2);
        let sent = h.dispatched[0].at(&["d", "embeds"]).unwrap().as_list();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].str_at(&["title"]), Some("discord's own"));
    }

    fn msg(content: &str) -> Val {
        let mut m = j(r#"{"id":"1","channel_id":"7","author":{"id":"9"},"embeds":[]}"#);
        m.set("content", Val::Str(content.into()));
        m
    }

    #[test]
    fn finds_links_and_skips_suppressed_ones() {
        let c = format!(
            "see {LINK} and <{LINK}> and https://ptb.discord.com/channels/@me/444444444444444444/555555555555555555?x=1 and https://example.com/channels/1/2/3"
        );
        let found = find_links(&c, 5);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].guild, Some(111111111111111111));
        assert_eq!(found[1].guild, None);
        assert!(find_links("no link /channels/1/2/3", 5).is_empty());
        assert_eq!(find_links(&format!("{LINK} {LINK}"), 5).len(), 1);
    }

    #[test]
    fn link_gets_an_embed() {
        let p = MessageLinkEmbeds::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, LINKED);
        let mut m = msg(&format!("look {LINK}"));
        assert_eq!(create(&p, &mut h, &mut m), Verdict::Changed);
        let e = &m.get("embeds").unwrap().as_list()[0];
        assert_eq!(e.str_at(&["description"]), Some("hello world"));
        assert_eq!(e.str_at(&["author", "name"]), Some("Zed"));
        assert_eq!(e.str_at(&["image", "url"]), Some("https://cdn/x.png"));
        // Same link again: from the cache, and not twice on the same message.
        let mut again = msg(LINK);
        assert_eq!(create(&p, &mut h, &mut again), Verdict::Changed);
        assert_eq!(h.rest_calls.len(), 1);
        assert_eq!(
            create(&p, &mut h, &mut m),
            Verdict::Pass,
            "already embedded"
        );
    }

    #[test]
    fn link_in_a_real_gateway_frame_gets_an_embed() {
        use phoecord_plugin_runtime::{Chain, Outcome};
        let chain = Chain::new(vec![Box::new(MessageLinkEmbeds::new())]);
        let mut h = Rec::default().answer("GET", ROUTE, 200, LINKED);
        let mut frame = j(
            r#"{"op":0,"t":"MESSAGE_CREATE","s":1,"d":{"id":"1","channel_id":"7","author":{"id":"9"},"embeds":[]}}"#,
        );
        frame
            .get_mut("d")
            .unwrap()
            .set("content", Val::Str(format!("look {LINK}")));
        let out = chain.dispatch(&mut h, "MESSAGE_CREATE", &mut frame, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched, "it goes on at once");
        let mut tick = j(r#"{"op":0,"d":{"tag":"late:0"}}"#);
        chain.dispatch(&mut h, TIMER_EVENT, &mut tick, &mut Vec::new());
        let update = &h.dispatched[0];
        assert_eq!(update.str_at(&["t"]), Some("MESSAGE_UPDATE"));
        let e = &update.at(&["d", "embeds"]).unwrap().as_list()[0];
        assert_eq!(e.str_at(&["description"]), Some("hello world"));
    }

    #[test]
    fn unreadable_blacklisted_and_junk_are_skipped() {
        let p = MessageLinkEmbeds::new();
        let mut h = Rec::default().answer("GET", ROUTE, 403, "{}");
        let mut m = msg(LINK);
        assert_eq!(create(&p, &mut h, &mut m), Verdict::Pass);
        assert_eq!(create(&p, &mut h, &mut m), Verdict::Pass);
        assert_eq!(h.rest_calls.len(), 1, "403 is remembered");
        // Blacklisted channel: no lookup at all.
        let mut h = Rec::default()
            .answer("GET", ROUTE, 200, LINKED)
            .with("idList", Val::Str("222222222222222222".into()));
        let mut m = msg(LINK);
        assert_eq!(create(&p, &mut h, &mut m), Verdict::Pass);
        assert!(h.rest_calls.is_empty());
        // Whitelist mode with that id lets it through (fresh plugin: empty cache).
        let p = MessageLinkEmbeds::new();
        let mut h = h.with("listMode", Val::Str("whitelist".into()));
        let mut m = msg(LINK);
        assert_eq!(create(&p, &mut h, &mut m), Verdict::Changed);
        // Content that is not text.
        let mut odd = j(r#"{"content":5,"embeds":"x"}"#);
        assert_eq!(create(&p, &mut h, &mut odd), Verdict::Pass);
    }

    fn dispatch(
        p: &MessageLinkEmbeds,
        h: &mut Rec,
        name: &str,
        mut payload: Val,
    ) -> (Verdict, Val) {
        let mut frame = Val::map();
        frame.set("op", Val::Int(0));
        frame.set("t", Val::Str(name.into()));
        payload = {
            frame.set("d", payload);
            frame
        };
        let verdict = p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        (verdict, payload)
    }

    #[test]
    fn with_the_rows_on_a_preview_is_kept_instead_of_an_embed() {
        let previews = Arc::new(Previews::default());
        previews.show_in_rows();
        let p = MessageLinkEmbeds::with_previews(previews.clone());
        let mut h = Rec::default().answer("GET", ROUTE, 200, LINKED_PICTURE);
        let guild = j(
            r#"{"id":"111111111111111111","name":"Dev","channels":[{"id":"222222222222222222","name":"general","type":0}]}"#,
        );
        assert!(p.wants(&EventKind::Dispatch {
            name: "GUILD_CREATE"
        }));
        dispatch(&p, &mut h, "GUILD_CREATE", guild);
        let (verdict, frame) = dispatch(&p, &mut h, "MESSAGE_CREATE", msg(&format!("look {LINK}")));
        assert_eq!(verdict, Verdict::Pass, "the message is left as it is");
        static REDRAWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        previews.redraw_with(|id| REDRAWN.store(id, Ordering::Relaxed));
        assert!(previews.of_message(1).is_empty());
        tick(&p, &mut h);
        assert_eq!(REDRAWN.load(Ordering::Relaxed), 1, "its row is drawn again");
        assert!(frame.at(&["d", "embeds"]).unwrap().as_list().is_empty());
        let shown = previews.of_message(1);
        assert_eq!(shown.len(), 1);
        let preview = &shown[0];
        assert_eq!(
            preview.place,
            Place::Server {
                guild: Some("Dev".into()),
                channel: Some("general".into())
            }
        );
        assert_eq!(preview.author, "Zed");
        assert_eq!(
            preview.avatar,
            "https://cdn.discordapp.com/avatars/5/abc.png?size=64"
        );
        assert_eq!(preview.text, "hello world");
        assert_eq!(
            preview.time.as_deref(),
            Some("2026-01-01T00:00:00.000000+00:00")
        );
        assert_eq!(
            preview.pictures,
            [Picture {
                url: "https://media/x.png".into(),
                width: 400,
                height: 200
            }]
        );
        assert!(!preview.compact && !preview.background);
        // Settings: the automod look when only pictures, and the panel.
        let mut h = h
            .with("automodEmbeds", Val::Str("prefer".into()))
            .with("messageBackgroundColor", Val::Bool(true));
        dispatch(&p, &mut h, "MESSAGE_UPDATE", msg(&format!("edited {LINK}")));
        let preview = &previews.of_message(1)[0];
        assert!(preview.compact && preview.background);
        assert_eq!(h.rest_calls.len(), 1, "the linked message is cached");
        // An edit that takes the link out takes the preview away.
        dispatch(&p, &mut h, "MESSAGE_UPDATE", msg("no link now"));
        assert!(previews.of_message(1).is_empty());
    }

    #[test]
    fn pictures_fit_in_400_by_300_and_only_text_and_pictures_take_the_small_look() {
        assert_eq!(fit(800, 400), (400, 200));
        assert_eq!(fit(300, 100), (300, 100));
        assert_eq!(fit(600, 900), (200, 300));
        assert_eq!(fit(50, 50), (50, 50));
        assert!(!requires_rich(&j(
            r#"{"attachments":[{"content_type":"image/png"}],"embeds":[{"type":"image"}]}"#
        )));
        assert!(requires_rich(&j(
            r#"{"attachments":[{"content_type":"text/plain"}]}"#
        )));
        assert!(requires_rich(&j(r#"{"embeds":[{"type":"rich"}]}"#)));
        assert!(requires_rich(&j(
            r#"{"embeds":[{"type":"gifv","url":"https://tenor.com/x"}]}"#
        )));
        assert!(!requires_rich(&j(
            r#"{"embeds":[{"type":"gifv","url":"https://example.com/x.gif"}]}"#
        )));
        assert!(requires_rich(&j(r#"{"components":[{"type":1}]}"#)));
        // A DM link, an author with no avatar.
        let link = &find_links(
            "https://discord.com/channels/@me/444444444444444444/555555555555555555",
            1,
        )[0];
        let linked = j(
            r#"{"author":{"id":"4194304","username":"amy"},"content":"","attachments":[{"content_type":"text/plain"}]}"#,
        );
        let preview = build_preview(&Rec::default(), &Guilds::default(), link, &linked);
        assert_eq!(preview.place, Place::DirectMessage);
        assert_eq!(
            preview.avatar,
            "https://cdn.discordapp.com/embed/avatars/1.png"
        );
        assert_eq!(
            (preview.text.as_str(), preview.attachments, preview.embeds),
            ("", 1, 0)
        );
    }

    #[test]
    fn command_reports_and_clears() {
        let p = MessageLinkEmbeds::new();
        let mut h = Rec::default().answer("GET", ROUTE, 200, LINKED);
        create(&p, &mut h, &mut msg(LINK));
        let cmd = p.command();
        let none = Args { options: vec![] };
        assert!(
            cmd.run(&mut h, &none)
                .starts_with("1 linked message previews")
        );
        let clear = Args {
            options: vec![("action".into(), "clear".into())],
        };
        assert!(cmd.run(&mut h, &clear).starts_with("Cleared"));
        assert!(cmd.run(&mut h, &none).starts_with("0 linked"));
    }
}
