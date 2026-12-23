//! Experiments: Discord experiments and developer features (Vencord: Experiments).
//!
//! Ported from Vencord `src/plugins/experiments/index.tsx` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; authors Megu, Ven, Nickyux, BanTheNons, Nuckyz). Vencord patches
//! the client so `isStaff` is true: that opens the hidden "Experiments" and "Developer options"
//! settings pages and the staff-only menus (setting `enableIsStaff`). The experiment assignments
//! themselves are ordinary data Discord sends.
//!
//! What this port does:
//! - It reads the experiment assignments from `READY` (`experiments`, `guild_experiments`,
//!   `apex_experiments`) and from `GET /experiments`.
//! - The "Experiments" page of PhoeCord's settings section (`MenuKind::SettingsPage`, entry
//!   `experiments`), as Vencord's tab: a warning, a search field, and a row per experiment with its
//!   name, id and whether it is an account's or a server's. A click on a row opens "Variant
//!   Override" (Not Eligible, Control, Variant 1..N) with what is assigned now.
//! - A picked variant is kept in the plugin's storage and rewritten into `READY` and
//!   `GET /experiments` on every start ([`crate::experiment_data`]), so the client takes it as its
//!   assignment. It applies after a restart of Discord. The server does not know: features it
//!   gates itself stay off.
//! - `/phoecord experiments [filter]` shows the counts, the staff flag and the assignments.
//!
//! Switching it on:
//! - `[plugins.experiments] enabled = true` (off by default, like every plugin). Without an
//!   override nothing is changed.
//! - RISK, second switch, also off by default: `enableIsStaff = true` (the Vencord setting name)
//!   rewrites your user object in `READY` and in `USER_UPDATE` about you, setting the `STAFF`
//!   flag (`flags |= 1`), so the client unlocks its staff and developer UI. This is the most
//!   ban-prone thing a plugin here can do: the client then calls staff-only endpoints, which
//!   answer with errors, and an account that behaves like a staff client without being one is
//!   exactly what Discord's abuse detection looks for. Leave it off unless you accept that.
//!
//! Not ported: Discord's own developer menu in the toolbar (`toolbarDevMenu`: the toolbar's help
//! button is not located, and the menu is the client's staff-only UI), `forceStagingBanner`, and
//! the variants' descriptions (the client's definitions are not read).

use crate::commands::{FnCmd, Subcommand};
use crate::experiment_data::{
    self as data, NOT_ELIGIBLE, Overrides, Seen, apply_ready, apply_rest, hash_of, names,
};
use crate::state::{Shared, is_one_of};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use phoecord_core::{
    ButtonTone, Event, EventKind, Host, HostResponse, Manifest, MenuEntry, MenuKind, Modal,
    ModalButton, ModalItem, Plugin, UiEvent, Val, Verdict,
};

const PLUGIN_ID: &str = "experiments";
/// Most assignments of each kind kept.
pub const MAX_EXPERIMENTS: usize = 3000;
const LIST_LIMIT: usize = 30;
/// User flag `STAFF`.
const STAFF: i64 = 1;

const EVENTS: &[&str] = &["READY", "USER_UPDATE"];

/// The entry of the Experiments page in the settings sidebar.
const BUTTON: &str = "experiments";
/// The Experiments window.
const WINDOW: &str = "experiments";
/// Its filter field.
const FIELD: &str = "filter";
const SEARCH: &str = "search";
const PREVIOUS: &str = "previous";
const NEXT: &str = "next";
const REFRESH: &str = "refresh";
const CLOSE: &str = "close";
const CLEAR: &str = "clear";
/// A row's click: `row:<hash>`.
const ROW: &str = "row:";
/// The dropdown: `var:<hash>` opens it, `var:<hash>:<option>` picks.
const VARIANT: &str = "var:";
/// The overrides in the plugin's storage: `{"<hash>": bucket}`.
const KV_OVERRIDES: &str = "overrides";
/// Experiments listed on one page of the window.
const PAGE: usize = 10;
/// Variants offered besides the one assigned or picked, when it is not higher.
const VARIANTS: i64 = 4;
/// What the client asks for the assignments.
const EXPERIMENTS_ROUTE: &str = "/experiments?with_guild_experiments=true";

#[derive(Clone, Debug, PartialEq)]
struct UserExp {
    hash: i64,
    revision: Option<i64>,
    bucket: Option<i64>,
    override_bucket: Option<i64>,
    population: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
struct GuildExp {
    hash: Option<u32>,
    key: String,
    revision: Option<i64>,
    populations: usize,
}

#[derive(Default)]
struct State {
    me: Option<u64>,
    user_flags: Option<i64>,
    /// The STAFF flag was added by us.
    forced: bool,
    user: Vec<UserExp>,
    guild: Vec<GuildExp>,
    /// What `READY` assigned, by hash, before any override.
    seen: HashMap<u32, Seen>,
    /// The account's server ids, for a server experiment's override.
    servers: Vec<Val>,
    /// An override was changed: it applies after a restart.
    changed: bool,
    window: Window,
}

/// Where the Experiments window is.
#[derive(Default)]
struct Window {
    /// The filter in use (lower case; empty: everything).
    filter: String,
    /// What was typed in the filter field before the click being handled.
    typed: Option<String>,
    /// The page shown, from 0.
    page: usize,
    /// The answer of the last Refresh, shown once.
    note: Option<String>,
    /// The experiment whose row is open.
    open: Option<u32>,
    /// Its dropdown is open.
    menu: bool,
}

fn int_at(l: &[Val], i: usize) -> Option<i64> {
    l.get(i).and_then(Val::as_i64)
}

/// `[hash, revision, bucket, override, population, ...]` or `{hash|id, revision, bucket, ...}`.
fn user_exp(v: &Val) -> Option<UserExp> {
    if let Val::List(l) | Val::Tuple(l) = v {
        return Some(UserExp {
            hash: int_at(l, 0)?,
            revision: int_at(l, 1),
            bucket: int_at(l, 2),
            override_bucket: int_at(l, 3),
            population: int_at(l, 4),
        });
    }
    let get = |k: &str| v.get(k).and_then(Val::as_i64);
    Some(UserExp {
        hash: get("hash").or_else(|| get("id"))?,
        revision: get("revision"),
        bucket: get("bucket"),
        override_bucket: get("override").or_else(|| get("override_bucket")),
        population: get("population"),
    })
}

/// `[hash, hash_key, revision, populations, overrides, ...]` or an object.
fn guild_exp(v: &Val) -> Option<GuildExp> {
    if let Val::List(l) | Val::Tuple(l) = v {
        let key = match l.get(1) {
            Some(Val::Str(s)) if !s.is_empty() => s.clone(),
            _ => int_at(l, 0)?.to_string(),
        };
        return Some(GuildExp {
            hash: l.first().and_then(hash_of),
            key,
            revision: int_at(l, 2),
            populations: l.get(3).map(|p| p.as_list().len()).unwrap_or(0),
        });
    }
    let key = v
        .str_at(&["hash_key"])
        .or_else(|| v.str_at(&["name"]))
        .map(str::to_string)
        .or_else(|| v.get("hash").and_then(Val::as_i64).map(|h| h.to_string()))?;
    Some(GuildExp {
        hash: v
            .get("hash")
            .and_then(hash_of)
            .or_else(|| Some(data::murmur3(key.as_bytes()))),
        key,
        revision: v.get("revision").and_then(Val::as_i64),
        populations: v.get("populations").map(|p| p.as_list().len()).unwrap_or(0),
    })
}

impl State {
    fn learn(&mut self, user: &[Val], guild: &[Val]) {
        if !user.is_empty() {
            self.user = user
                .iter()
                .filter_map(user_exp)
                .take(MAX_EXPERIMENTS)
                .collect();
        }
        if !guild.is_empty() {
            self.guild = guild
                .iter()
                .filter_map(guild_exp)
                .take(MAX_EXPERIMENTS)
                .collect();
        }
    }

    /// READY / USER_UPDATE. `true` if the payload was rewritten.
    fn dispatch(&mut self, name: &str, d: &mut Val, me: Option<u64>, staff: bool) -> bool {
        if me.is_some() {
            self.me = me;
        }
        let user_obj = match name {
            "READY" => {
                let user = d
                    .get("experiments")
                    .map(Val::as_list)
                    .unwrap_or(&[])
                    .to_vec();
                let guild = d
                    .get("guild_experiments")
                    .map(Val::as_list)
                    .unwrap_or(&[])
                    .to_vec();
                self.learn(&user, &guild);
                if let Some(id) = d.id_at(&["user", "id"]) {
                    self.me = Some(id);
                }
                d.get_mut("user")
            }
            // Only about yourself.
            "USER_UPDATE" if d.id_at(&["id"]).is_some() && d.id_at(&["id"]) == self.me => Some(d),
            _ => None,
        };
        let Some(u) = user_obj.filter(|u| matches!(u, Val::Map(_))) else {
            return false;
        };
        let flags = u.get("flags").and_then(Val::as_i64).unwrap_or(0);
        self.user_flags = Some(flags);
        self.forced = false;
        if staff && flags & STAFF == 0 {
            u.set("flags", Val::Int(flags | STAFF));
            self.user_flags = Some(flags | STAFF);
            self.forced = true;
            return true;
        }
        false
    }

    fn render(&self, filter: Option<&str>, staff_rewrite: bool) -> String {
        let f = filter.map(str::to_lowercase).filter(|s| !s.is_empty());
        let hit = |s: &str| f.as_ref().is_none_or(|f| s.to_lowercase().contains(f));
        let overridden = |e: &UserExp| e.override_bucket.is_some_and(|o| o >= 0);
        let mut out = format!(
            "Experiments: {} for you ({} overridden), {} for servers.",
            self.user.len(),
            self.user.iter().filter(|e| overridden(e)).count(),
            self.guild.len()
        );
        out.push_str(match self.user_flags {
            Some(fl) if fl & STAFF != 0 && self.forced => "\nStaff flag: set (by `enableIsStaff`).",
            Some(fl) if fl & STAFF != 0 => "\nStaff flag: set by Discord.",
            Some(_) => "\nStaff flag: not set.",
            None => "\nStaff flag: unknown (no READY seen).",
        });
        out.push_str(if staff_rewrite {
            "\n`enableIsStaff` is **on**: your user flags are rewritten."
        } else {
            "\n`enableIsStaff` is off: nothing is rewritten."
        });
        let mut lines: Vec<String> = Vec::new();
        for e in self.user.iter() {
            let name = u32::try_from(e.hash).ok().and_then(|h| names().get(&h));
            if !hit(&e.hash.to_string()) && !name.is_some_and(|n| hit(n)) {
                continue;
            }
            let mut l = format!("- user {}", e.hash);
            if let Some(n) = name {
                l.push_str(&format!(" ({n})"));
            }
            if let Some(b) = e.bucket {
                l.push_str(&format!(": bucket {b}"));
            }
            if let Some(p) = e.population {
                l.push_str(&format!(", population {p}"));
            }
            if overridden(e) {
                l.push_str(&format!(", override {}", e.override_bucket.unwrap_or(0)));
            }
            lines.push(l);
        }
        for e in self.guild.iter().filter(|e| hit(&e.key)) {
            let mut l = format!("- server {}", e.key);
            if let Some(r) = e.revision {
                l.push_str(&format!(" (revision {r}, {} populations)", e.populations));
            }
            lines.push(l);
        }
        let total = lines.len();
        for l in lines.iter().take(LIST_LIMIT) {
            out.push('\n');
            out.push_str(l);
        }
        if total > LIST_LIMIT {
            out.push_str(&format!(
                "\n... and {} more (use a filter)",
                total - LIST_LIMIT
            ));
        }
        out
    }
}

/// The overrides kept in the plugin's storage.
fn load_overrides(host: &dyn Host) -> Overrides {
    match host.kv_get(KV_OVERRIDES) {
        Some(Val::Map(pairs)) => pairs
            .iter()
            .filter_map(|(k, v)| Some((k.as_str()?.parse().ok()?, v.as_i64()?)))
            .collect(),
        _ => Overrides::new(),
    }
}

fn save_overrides(host: &mut dyn Host, overrides: &Overrides) {
    host.kv_set(
        KV_OVERRIDES,
        Val::Map(
            overrides
                .iter()
                .map(|(h, b)| (Val::Str(h.to_string()), Val::Int(*b)))
                .collect(),
        ),
    );
}

/// What the dropdown's option `i` means: no override, Not Eligible, Control, Variant 1..
fn bucket_of(option: usize) -> Option<i64> {
    (option > 0).then(|| option as i64 - 2)
}

fn option_of(bucket: i64) -> usize {
    usize::try_from(bucket + 2).unwrap_or(0)
}

fn variant_label(host: &dyn Host, bucket: i64) -> String {
    match bucket {
        NOT_ELIGIBLE => host.t("experiments-window-not-eligible", &[]),
        0 => host.t("experiments-window-control", &[]),
        n => host.t("experiments-window-variant", &[("number", &n.to_string())]),
    }
}

impl State {
    /// Whether `hash` is a server's experiment, an account's, or unknown.
    fn kind(&self, hash: u32) -> Option<bool> {
        let seen = self.seen.get(&hash);
        if seen.is_some_and(|s| s.guild) || self.guild.iter().any(|g| g.hash == Some(hash)) {
            return Some(true);
        }
        let user = self.user.iter().any(|u| u.hash == i64::from(hash));
        (user || seen.is_some()).then_some(false)
    }

    /// What Discord assigned the account.
    fn assigned(&self, hash: u32) -> Option<i64> {
        self.seen
            .get(&hash)
            .and_then(|s| s.assigned)
            .or_else(|| {
                let u = self.user.iter().find(|u| u.hash == i64::from(hash))?;
                u.bucket
            })
            .filter(|b| *b >= 0)
    }

    /// The experiments whose name or id contains `filter` (lower case; empty: all of them):
    /// the named ones, newest first, then those Discord sent without a name here.
    fn rows(&self, filter: &str) -> Vec<u32> {
        let mut all: BTreeSet<u32> = names().keys().copied().collect();
        all.extend(self.user.iter().filter_map(|u| u32::try_from(u.hash).ok()));
        all.extend(self.guild.iter().filter_map(|g| g.hash));
        all.extend(self.seen.keys().copied());
        let hit = |s: &str| s.to_lowercase().contains(filter);
        let keys: BTreeMap<u32, &str> = self
            .guild
            .iter()
            .filter_map(|g| Some((g.hash?, g.key.as_str())))
            .collect();
        let mut rows: Vec<u32> = all
            .into_iter()
            .filter(|h| {
                filter.is_empty()
                    || hit(&h.to_string())
                    || names().get(h).is_some_and(|n| hit(n))
                    || keys.get(h).is_some_and(|k| hit(k))
            })
            .collect();
        rows.sort_by(|a, b| match (names().get(a), names().get(b)) {
            (Some(x), Some(y)) => y.cmp(x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.cmp(b),
        });
        rows
    }
}

/// One experiment's row, and its dropdown while the row is open.
fn row(host: &dyn Host, st: &State, overrides: &Overrides, hash: u32, mut m: Modal) -> Modal {
    let id = hash.to_string();
    let (title, detail) = match names().get(&hash) {
        Some(name) => (name.to_string(), id.clone()),
        None => (
            host.t("experiments-window-unnamed", &[("id", &id)]),
            String::new(),
        ),
    };
    let mut tags = Vec::new();
    match st.kind(hash) {
        Some(true) => tags.push(host.t("experiments-window-guild", &[])),
        Some(false) => tags.push(host.t("experiments-window-user", &[])),
        None => {}
    }
    let picked = overrides.get(&hash).copied();
    if let Some(b) = picked {
        let label = variant_label(host, b);
        tags.push(host.t("experiments-window-override", &[("variant", &label)]));
    }
    let open = st.window.open == Some(hash);
    m = m.with(ModalItem::Row {
        action: format!("{ROW}{hash}"),
        title,
        detail,
        tag: tags.join(" \u{b7} "),
    });
    if !open {
        return m;
    }
    let assigned = st.assigned(hash);
    let now = match assigned {
        Some(b) => {
            let label = variant_label(host, b);
            host.t("experiments-window-assigned", &[("variant", &label)])
        }
        None => host.t("experiments-window-unassigned", &[]),
    };
    let last = VARIANTS.max(assigned.unwrap_or(0)).max(picked.unwrap_or(0));
    let mut options = vec![host.t("experiments-window-no-override", &[])];
    options.extend((NOT_ELIGIBLE..=last).map(|b| variant_label(host, b)));
    let index = picked.map_or(0, option_of);
    m.with(ModalItem::Muted(
        host.t("experiments-window-variant-override", &[]),
    ))
    .with(ModalItem::Muted(now))
    .with(ModalItem::Choice {
        action: format!("{VARIANT}{hash}"),
        label: options.get(index).cloned().unwrap_or_default(),
        open: st.window.menu,
        options,
        picked: Some(index),
    })
}

/// The Experiments window for `st`, at its filter and page (the page is clamped here).
fn window(host: &dyn Host, st: &mut State, overrides: &Overrides, staff_rewrite: bool) -> Modal {
    let mut m = Modal::new(WINDOW, host.t("experiments-window-title", &[]))
        .with(ModalItem::Alert(host.t("experiments-window-warning", &[])));
    if staff_rewrite {
        m = m.with(ModalItem::Alert(host.t("experiments-window-staff-on", &[])));
    }
    if st.changed {
        m = m.with(ModalItem::Alert(host.t("experiments-window-restart", &[])));
    }
    if let Some(note) = st.window.note.take() {
        m = m.with(ModalItem::Muted(note));
    }
    let staff = match st.user_flags {
        Some(fl) if fl & STAFF != 0 && st.forced => "experiments-window-staff-forced",
        Some(fl) if fl & STAFF != 0 => "experiments-window-staff-set",
        Some(_) => "experiments-window-staff-unset",
        None => "experiments-window-staff-unknown",
    };
    m = m.with(ModalItem::Muted(host.t(staff, &[])));
    let filter = st.window.filter.clone();
    let rows = st.rows(&filter);
    let pages = rows.len().div_ceil(PAGE).max(1);
    let page = st.window.page.min(pages - 1);
    st.window.page = page;
    m = m
        .with(ModalItem::Field {
            id: FIELD.into(),
            label: host.t("experiments-window-field", &[]),
        })
        .with(ModalItem::Muted(host.t(
            "experiments-window-counts",
            &[
                ("count", &rows.len().to_string()),
                ("overridden", &overrides.len().to_string()),
                ("filter", &filter),
                ("page", &(page + 1).to_string()),
                ("pages", &pages.to_string()),
            ],
        )));
    if rows.is_empty() {
        m = m.with(ModalItem::Muted(host.t("experiments-window-no-match", &[])));
    }
    for &hash in rows.iter().skip(page * PAGE).take(PAGE) {
        m = row(host, st, overrides, hash, m);
    }
    m = m.button(
        ModalButton::new(SEARCH, host.t("experiments-window-search", &[]))
            .tone(ButtonTone::Primary)
            .keep_open(),
    );
    if pages > 1 {
        m = m
            .button(
                ModalButton::new(PREVIOUS, host.t("experiments-window-previous", &[])).keep_open(),
            )
            .button(ModalButton::new(NEXT, host.t("experiments-window-next", &[])).keep_open());
    }
    m = m.button(ModalButton::new(REFRESH, host.t("experiments-window-refresh", &[])).keep_open());
    if !overrides.is_empty() {
        m = m.button(
            ModalButton::new(CLEAR, host.t("experiments-window-clear", &[]))
                .tone(ButtonTone::Danger)
                .keep_open(),
        );
    }
    m.button(ModalButton::new(
        CLOSE,
        host.t("experiments-window-close", &[]),
    ))
}

fn is_experiments_route(method: &str, route: &str) -> bool {
    method == "GET" && route.trim_matches('/').split('?').next() == Some("experiments")
}

fn staff_on(host: &dyn Host) -> bool {
    host.setting("enableIsStaff").and_then(|v| v.as_bool()) == Some(true)
}

pub struct Experiments {
    manifest: Manifest,
    state: Shared<State>,
}

impl Experiments {
    pub fn new() -> Experiments {
        Experiments {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "Experiments",
                    env!("CARGO_PKG_VERSION"),
                    "Discord experiments and developer features",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("Experiments".into());
                m.menu = vec![
                    MenuEntry::new(BUTTON, "settings-page-experiments")
                        .in_menu(MenuKind::SettingsPage),
                ];
                m
            },
            state: Shared::default(),
        }
    }

    /// The `/phoecord experiments` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let st = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "experiments",
            "Show your Discord experiment assignments",
            move |host, args| st.lock().render(args.get("filter"), staff_on(host)),
        )
        .option("filter", "Part of an experiment id or name", false)
        .boxed()
    }
}

impl Experiments {
    /// Draw the window at its filter and page; where the host draws no windows, the
    /// `/phoecord experiments` answer for the filter comes as a notification.
    fn show(&self, host: &mut dyn Host) {
        let staff = staff_on(host);
        let overrides = load_overrides(host);
        let mut st = self.state.lock();
        let modal = window(host, &mut st, &overrides, staff);
        if host.open_modal(modal).is_err() {
            let filter = st.window.filter.clone();
            let text = st.render(Some(&filter), staff);
            drop(st);
            host.notify("Experiments", &text);
        }
    }

    /// Ask Discord for the assignments again, as the client does; the answer is read the same
    /// way as the client's own.
    fn refresh(&self, host: &mut dyn Host) {
        let note = match host.rest("GET", EXPERIMENTS_ROUTE, None) {
            Ok(HostResponse {
                status: 200,
                body: Some(body),
                ..
            }) => {
                let user = body.get("assignments").map(Val::as_list).unwrap_or(&[]);
                let guild = body
                    .get("guild_experiments")
                    .map(Val::as_list)
                    .unwrap_or(&[]);
                self.state.lock().learn(user, guild);
                host.t("experiments-window-refreshed", &[])
            }
            Ok(r) => host.t(
                "experiments-window-refresh-failed",
                &[("error", &format!("HTTP {}", r.status))],
            ),
            Err(e) => host.t("experiments-window-refresh-failed", &[("error", &e)]),
        };
        self.state.lock().window.note = Some(note);
    }

    /// One of the page's buttons, rows or options; whether it is to be drawn again.
    fn press(&self, host: &mut dyn Host, action: &str) -> bool {
        if let Some(rest) = action.strip_prefix(VARIANT) {
            let (hash, option) = rest
                .split_once(':')
                .map_or((rest, None), |(h, o)| (h, Some(o)));
            let Ok(hash) = hash.parse::<u32>() else {
                return false;
            };
            let Some(option) = option else {
                let mut st = self.state.lock();
                st.window.menu = !st.window.menu;
                return true;
            };
            let Ok(option) = option.parse::<usize>() else {
                return false;
            };
            let mut overrides = load_overrides(host);
            let before = overrides.get(&hash).copied();
            let now = bucket_of(option);
            match now {
                Some(b) => overrides.insert(hash, b),
                None => overrides.remove(&hash),
            };
            let mut st = self.state.lock();
            st.window.menu = false;
            if now != before {
                st.changed = true;
                drop(st);
                save_overrides(host, &overrides);
            }
            return true;
        }
        if action == CLEAR {
            if !load_overrides(host).is_empty() {
                save_overrides(host, &Overrides::new());
                self.state.lock().changed = true;
            }
            return true;
        }
        let mut st = self.state.lock();
        let typed = st.window.typed.take();
        let w = &mut st.window;
        w.menu = false;
        if let Some(hash) = action.strip_prefix(ROW) {
            let Ok(hash) = hash.parse() else {
                return false;
            };
            w.open = (w.open != Some(hash)).then_some(hash);
            return true;
        }
        match action {
            // An empty field sends nothing: Search then shows everything.
            SEARCH => {
                w.filter = typed.unwrap_or_default();
                w.page = 0;
                w.open = None;
            }
            PREVIOUS => w.page = w.page.saturating_sub(1),
            NEXT => w.page += 1,
            REFRESH => {}
            _ => return false,
        }
        true
    }

    fn on_ui(&self, host: &mut dyn Host, ui: UiEvent<'_>) {
        match ui {
            UiEvent::SettingsPageAction { entry: BUTTON } => {
                {
                    let mut st = self.state.lock();
                    st.window.typed = None;
                    st.window.note = None;
                }
                self.show(host);
            }
            UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD,
                value,
            } => self.state.lock().window.typed = Some(value.trim().to_lowercase()),
            UiEvent::ModalAction {
                modal: WINDOW,
                action,
            } => {
                if !self.press(host, action) {
                    return;
                }
                if action == REFRESH {
                    self.refresh(host);
                }
                self.show(host);
            }
            UiEvent::ModalClosed { modal: WINDOW, .. } => {
                self.state.lock().window.typed = None;
            }
            _ => {}
        }
    }
}

impl Default for Experiments {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for Experiments {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, EVENTS),
            EventKind::RestResponse { method, route } => is_experiments_route(method, route),
            EventKind::Ui { name } => matches!(
                *name,
                "settings_page_action" | "modal_field" | "modal_action" | "modal_closed"
            ),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(ui) => {
                self.on_ui(host, ui);
                Verdict::Pass
            }
            Event::Dispatch { name, payload, .. } if is_one_of(name, EVENTS) => {
                let Some(d) = payload.get_mut("d") else {
                    return Verdict::Pass;
                };
                let staff = staff_on(host);
                let me = host.self_id();
                let ready = name == "READY";
                let overrides = if ready {
                    load_overrides(host)
                } else {
                    Overrides::new()
                };
                let mut st = self.state.lock();
                if ready {
                    // Before anything is rewritten: what Discord itself says.
                    st.seen = data::learn(d);
                    st.servers = data::guilds_of(d);
                    st.changed = false;
                }
                let mut changed = st.dispatch(name, d, me, staff);
                if ready {
                    changed |= apply_ready(d, &overrides, &st.seen, st.me);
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
            } if is_experiments_route(method, route) => {
                let user = body.get("assignments").map(Val::as_list).unwrap_or(&[]);
                let guild = body
                    .get("guild_experiments")
                    .map(Val::as_list)
                    .unwrap_or(&[]);
                let overrides = load_overrides(host);
                let mut st = self.state.lock();
                st.learn(user, guild);
                if apply_rest(body, &overrides, &st.seen, &st.servers) {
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
    use phoecord_plugin_runtime::{Chain, Outcome};

    const READY: &str = r#"{"op":0,"t":"READY","d":{"user":{"id":"5","flags":0},
        "experiments":[[2354, 3, 1, -1, 0, 123, 0, 0],[777, 1, 2, 4, 1, 9, 0, 0],"junk"],
        "guild_experiments":[[111, "2021-03_thing", 7, [[[1,2]]], [], [], null, null, 0],[222, null, 1, [], [], [], null, null, 0]]}}"#;

    fn pair() -> (Chain, Experiments) {
        let p = Experiments::new();
        let probe = Experiments {
            manifest: p.manifest.clone(),
            state: p.state.clone(),
        };
        (Chain::new(vec![Box::new(p)]), probe)
    }

    fn ready(chain: &Chain, h: &mut Rec) -> (Outcome, Val) {
        let mut p = j(READY);
        let out = chain.dispatch(h, "READY", &mut p, &mut Vec::new());
        (out, p)
    }

    fn text(probe: &Experiments, h: &mut Rec, filter: Option<&str>) -> String {
        let args = Args {
            options: filter
                .map(|f| vec![("filter".to_string(), f.to_string())])
                .unwrap_or_default(),
        };
        probe.command().run(h, &args)
    }

    #[test]
    fn collects_assignments_without_touching_the_payload() {
        let (chain, probe) = pair();
        let mut h = Rec::default();
        let (out, p) = ready(&chain, &mut h);
        assert_eq!(out, Outcome::Untouched);
        assert_eq!(p.at(&["d", "user", "flags"]).and_then(Val::as_i64), Some(0));
        let t = text(&probe, &mut h, None);
        assert!(t.contains("2 for you (1 overridden), 2 for servers"), "{t}");
        assert!(t.contains("- user 777: bucket 2, population 1, override 4"));
        assert!(t.contains("- server 2021-03_thing (revision 7, 1 populations)"));
        assert!(t.contains("- server 222"));
        assert!(t.contains("Staff flag: not set."));
        assert!(t.contains("`enableIsStaff` is off"));
        let f = text(&probe, &mut h, Some("2021"));
        assert!(f.contains("2021-03_thing") && !f.contains("user 777"));
    }

    #[test]
    fn staff_rewrite_is_opt_in_and_only_about_yourself() {
        let (chain, probe) = pair();
        let mut h = Rec::default().with("enableIsStaff", Val::Bool(true));
        let (out, p) = ready(&chain, &mut h);
        assert_eq!(out, Outcome::Changed);
        assert_eq!(p.at(&["d", "user", "flags"]).and_then(Val::as_i64), Some(1));
        assert!(text(&probe, &mut h, None).contains("Staff flag: set (by `enableIsStaff`)"));
        // Already staff: nothing to change. Other users: untouched.
        let mut own = j(r#"{"d":{"id":"5","flags":1}}"#);
        assert_eq!(
            chain.dispatch(&mut h, "USER_UPDATE", &mut own, &mut Vec::new()),
            Outcome::Untouched
        );
        let mut mine = j(r#"{"d":{"id":"5","flags":64}}"#);
        assert_eq!(
            chain.dispatch(&mut h, "USER_UPDATE", &mut mine, &mut Vec::new()),
            Outcome::Changed
        );
        assert_eq!(mine.at(&["d", "flags"]).and_then(Val::as_i64), Some(65));
        let mut other = j(r#"{"d":{"id":"6","flags":0}}"#);
        assert_eq!(
            chain.dispatch(&mut h, "USER_UPDATE", &mut other, &mut Vec::new()),
            Outcome::Untouched
        );
    }

    #[test]
    fn rest_experiments_answer_is_read() {
        let (chain, probe) = pair();
        let mut h = Rec::default();
        let mut body = j(r#"{"fingerprint":"1.x","assignments":[[10,1,3,-1,0,5,0,0]],
            "guild_experiments":[{"hash_key":"2022-01_x","revision":2,"populations":[[]]}]}"#);
        let out = chain.rest_response(
            &mut h,
            "GET",
            "/experiments?with_guild_experiments=true",
            200,
            &mut body,
        );
        assert_eq!(out, Outcome::Untouched);
        let t = text(&probe, &mut h, None);
        assert!(t.contains("- user 10: bucket 3"), "{t}");
        assert!(t.contains("- server 2022-01_x (revision 2, 1 populations)"));
        // An error answer or another route is ignored.
        assert!(!probe.wants(&EventKind::RestResponse {
            method: "POST",
            route: "/experiments"
        }));
    }

    #[test]
    fn malformed_payloads_and_off_plugin() {
        let (chain, probe) = pair();
        let mut h = Rec::default().with("enableIsStaff", Val::Bool(true));
        for (n, b) in [
            ("READY", "{}"),
            (
                "READY",
                r#"{"d":{"experiments":"x","guild_experiments":[[],[{}],5],"user":7}}"#,
            ),
            ("USER_UPDATE", r#"{"d":{}}"#),
        ] {
            let mut p = j(b);
            assert_eq!(
                chain.dispatch(&mut h, n, &mut p, &mut Vec::new()),
                Outcome::Untouched
            );
        }
        h.plugins.insert(PLUGIN_ID.into(), false);
        assert!(text(&probe, &mut h, None).contains("is off"));
        assert!(!probe.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }

    fn ui(p: &Experiments, h: &mut Rec, event: UiEvent<'_>) {
        assert_eq!(p.on_event(h, Event::Ui(event)), Verdict::Pass);
    }

    fn press(p: &Experiments, h: &mut Rec, action: &str) {
        ui(
            p,
            h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action,
            },
        );
    }

    fn open(p: &Experiments, h: &mut Rec) {
        ui(p, h, UiEvent::SettingsPageAction { entry: BUTTON });
    }

    fn texts(m: &Modal) -> Vec<String> {
        m.body
            .iter()
            .filter_map(|i| match i {
                ModalItem::Text(t) | ModalItem::Muted(t) | ModalItem::Alert(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    /// The rows as `title | detail | tag`.
    fn rows(m: &Modal) -> Vec<String> {
        m.body
            .iter()
            .filter_map(|i| match i {
                ModalItem::Row {
                    title, detail, tag, ..
                } => Some(format!("{title} | {detail} | {tag}")),
                _ => None,
            })
            .collect()
    }

    fn choice(m: &Modal) -> Option<(String, bool, Vec<String>, Option<usize>)> {
        m.body.iter().find_map(|i| match i {
            ModalItem::Choice {
                label,
                open,
                options,
                picked,
                ..
            } => Some((label.clone(), *open, options.clone(), *picked)),
            _ => None,
        })
    }

    fn button_ids(m: &Modal) -> Vec<&str> {
        m.buttons.iter().map(|b| b.id.as_str()).collect()
    }

    fn drawing() -> Rec {
        Rec {
            draws_modals: true,
            ..Rec::default()
        }
    }

    fn search(p: &Experiments, h: &mut Rec, text: &str) {
        ui(
            p,
            h,
            UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD,
                value: text,
            },
        );
        press(p, h, SEARCH);
    }

    fn last(h: &Rec) -> &Modal {
        h.modals.last().unwrap()
    }

    #[test]
    fn button_is_declared_under_home() {
        let p = Experiments::new();
        assert!(
            p.manifest()
                .menu
                .iter()
                .any(|e| e.id == BUTTON && e.menu == MenuKind::SettingsPage)
        );
        for name in [
            "settings_page_action",
            "modal_field",
            "modal_action",
            "modal_closed",
        ] {
            assert!(p.wants(&EventKind::Ui { name }), "{name}");
        }
    }

    #[test]
    fn window_shows_the_warning_search_and_named_rows() {
        let (chain, probe) = pair();
        let mut h = drawing();
        ready(&chain, &mut h);
        open(&probe, &mut h);
        let m = &h.modals[0];
        assert!(m.check().is_ok());
        assert_eq!(m.title, "Experiments");
        assert!(
            matches!(&m.body[0], ModalItem::Alert(t) if t.starts_with("Experiments are Discord features"))
        );
        assert!(
            m.body
                .iter()
                .any(|i| matches!(i, ModalItem::Field { id, .. } if id == FIELD))
        );
        assert_eq!(rows(m).len(), PAGE);
        assert!(rows(m)[0].starts_with("2026-12-"), "{:?}", rows(m));
        assert!(choice(m).is_none());
        assert_eq!(button_ids(m), [SEARCH, PREVIOUS, NEXT, REFRESH, CLOSE]);
        // Looking changes nothing and asks Discord nothing.
        assert!(h.rest_calls.is_empty() && h.sent.is_empty() && h.kv.is_empty());
    }

    #[test]
    fn staff_switch_is_warned_about_in_the_window() {
        let (chain, probe) = pair();
        let mut h = drawing().with("enableIsStaff", Val::Bool(true));
        ready(&chain, &mut h);
        open(&probe, &mut h);
        let m = &h.modals[0];
        assert!(matches!(&m.body[1], ModalItem::Alert(t) if t.contains("riskiest")));
        assert!(
            texts(m)
                .contains(&"Staff flag: set by PhoeCord (\"Act as Discord staff\").".to_string())
        );
    }

    #[test]
    fn search_finds_by_name_and_id_and_an_empty_search_clears() {
        let (chain, probe) = pair();
        let mut h = drawing();
        ready(&chain, &mut h);
        open(&probe, &mut h);
        search(&probe, &mut h, " account-popout ");
        assert_eq!(
            rows(last(&h)),
            [format!(
                "2026-12-account-popout-cleanup | {} | ",
                data::murmur3(b"2026-12-account-popout-cleanup")
            )]
        );
        search(&probe, &mut h, "777");
        assert!(
            rows(last(&h))
                .iter()
                .any(|r| r == "Unknown experiment 777 |  | User"),
            "{:?}",
            rows(last(&h))
        );
        search(&probe, &mut h, "2021-03_thing");
        assert_eq!(rows(last(&h)), ["Unknown experiment 111 |  | Guild"]);
        search(&probe, &mut h, "nothing-like-this");
        assert!(texts(last(&h)).contains(&"No experiment matches the search.".to_string()));
        // Search with the field left empty: everything again.
        press(&probe, &mut h, SEARCH);
        assert_eq!(rows(last(&h)).len(), PAGE);
        press(&probe, &mut h, NEXT);
        assert!(texts(last(&h)).iter().any(|t| t.contains("Page 2 of")));
        press(&probe, &mut h, PREVIOUS);
        assert!(texts(last(&h)).iter().any(|t| t.contains("Page 1 of")));
        // Close and other windows' clicks draw nothing.
        let n = h.modals.len();
        press(&probe, &mut h, CLOSE);
        ui(
            &probe,
            &mut h,
            UiEvent::ModalAction {
                modal: "other",
                action: NEXT,
            },
        );
        assert_eq!(h.modals.len(), n);
    }

    #[test]
    fn a_picked_variant_is_kept_and_applied_to_the_next_ready() {
        let (chain, probe) = pair();
        let mut h = drawing();
        ready(&chain, &mut h);
        open(&probe, &mut h);
        search(&probe, &mut h, "777");
        press(&probe, &mut h, "row:777");
        let m = last(&h);
        assert!(texts(m).contains(&"Variant Override".to_string()));
        assert!(texts(m).contains(&"Currently assigned: Variant 2".to_string()));
        let (label, open_now, options, picked) = choice(m).unwrap();
        assert_eq!(
            (label.as_str(), open_now, picked),
            ("No override", false, Some(0))
        );
        assert_eq!(
            options,
            [
                "No override",
                "Not Eligible",
                "Control",
                "Variant 1",
                "Variant 2",
                "Variant 3",
                "Variant 4"
            ]
        );
        press(&probe, &mut h, "var:777");
        assert!(choice(last(&h)).unwrap().1);
        press(&probe, &mut h, "var:777:5");
        let (label, open_now, ..) = choice(last(&h)).unwrap();
        assert_eq!((label.as_str(), open_now), ("Variant 3", false));
        assert!(texts(last(&h)).contains(&"Restart Discord to apply your changes.".to_string()));
        assert!(button_ids(last(&h)).contains(&CLEAR));
        assert!(
            rows(last(&h))
                .iter()
                .any(|r| r.contains("User \u{b7} override: Variant 3"))
        );

        // A new start of Discord: the same storage, a fresh plugin.
        let (chain, probe) = pair();
        let mut h2 = drawing();
        h2.kv = h.kv.clone();
        let (out, p) = ready(&chain, &mut h2);
        assert_eq!(out, Outcome::Changed);
        let second = &p.at(&["d", "experiments"]).unwrap().as_list()[1];
        assert_eq!(second.as_list()[2].as_i64(), Some(3));
        // The page still says what Discord assigned.
        open(&probe, &mut h2);
        search(&probe, &mut h2, "777");
        press(&probe, &mut h2, "row:777");
        assert!(texts(last(&h2)).contains(&"Currently assigned: Variant 2".to_string()));
        assert!(!texts(last(&h2)).iter().any(|t| t.starts_with("Restart")));

        press(&probe, &mut h2, CLEAR);
        let (chain, _) = pair();
        let mut h3 = drawing();
        h3.kv = h2.kv.clone();
        assert_eq!(ready(&chain, &mut h3).0, Outcome::Untouched);
    }

    #[test]
    fn an_unassigned_experiment_says_so() {
        let p = Experiments::new();
        let mut h = drawing();
        open(&p, &mut h);
        search(&p, &mut h, "account-popout");
        let id = data::murmur3(b"2026-12-account-popout-cleanup");
        press(&p, &mut h, &format!("row:{id}"));
        assert!(texts(last(&h)).contains(&"Currently unassigned".to_string()));
        // A second click closes the row.
        press(&p, &mut h, &format!("row:{id}"));
        assert!(choice(last(&h)).is_none());
    }

    #[test]
    fn refresh_asks_discord_and_says_how_it_went() {
        let p = Experiments::new();
        let mut h = drawing().answer(
            "GET",
            EXPERIMENTS_ROUTE,
            200,
            r#"{"assignments":[[10,1,3,-1,0,5,0,0]],
                "guild_experiments":[{"hash_key":"2022-01_x","revision":2,"populations":[[]]}]}"#,
        );
        open(&p, &mut h);
        press(&p, &mut h, REFRESH);
        assert_eq!(h.rest_calls[0].0, format!("GET {EXPERIMENTS_ROUTE}"));
        let t = texts(h.modals.last().unwrap());
        assert!(t.contains(&"Updated from Discord.".to_string()), "{t:?}");
        search(&p, &mut h, "2022-01_x");
        assert_eq!(rows(last(&h)).len(), 1);
        // The note is shown once.
        press(&p, &mut h, SEARCH);
        assert!(!texts(h.modals.last().unwrap()).contains(&"Updated from Discord.".to_string()));
        // An error answer keeps what was known.
        let mut h2 = drawing();
        h2.rest_answers = std::mem::take(&mut h.rest_answers);
        h2.rest_answers.clear();
        press(&p, &mut h2, REFRESH);
        let t = texts(h2.modals.last().unwrap());
        assert!(
            t.contains(&"Could not ask Discord: HTTP 404".to_string()),
            "{t:?}"
        );
    }

    #[test]
    fn without_windows_the_answer_comes_as_a_notification() {
        let (chain, probe) = pair();
        let mut h = Rec::default();
        ready(&chain, &mut h);
        open(&probe, &mut h);
        assert!(h.modals.is_empty());
        let (title, body) = &h.notes[0];
        assert_eq!(title, "Experiments");
        assert!(
            body.contains("2 for you (1 overridden), 2 for servers"),
            "{body}"
        );
    }

    #[test]
    fn window_in_russian() {
        let (chain, probe) = pair();
        let mut h = Rec {
            draws_modals: true,
            lang: "ru",
            ..Rec::default()
        };
        ready(&chain, &mut h);
        open(&probe, &mut h);
        let m = &h.modals[0];
        assert_eq!(m.title, "Эксперименты");
        assert_eq!(m.buttons[0].label, "Найти");
    }
}
