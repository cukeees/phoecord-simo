//! The profile's PhoeCord sections drawn with the UI kit (task 2.4.9): the part that does not
//! depend on GPUI. [`nodes`] turns [`Facts`] and the [`Section`]s of `ui::profile` into
//! [`Node`]s: a small heading per section, then
//!
//! * PlatformIndicators: a pill per platform, its status as a coloured dot (online green, idle
//!   yellow, do not disturb red), as Vencord's indicators;
//! * ViewIcons: a button per picture, which opens it at full size: in the plugin's image window
//!   where plugins' menu entries run in the client (2.4.16), else in the browser;
//! * every other section: its rows, the text and a muted detail.
//!
//! Each section fades in and slides into place a little after the one above it.

use super::actions::Actions;
use super::contrast::Palette;
use super::kit::{Node, Press, Size, Surface};
use super::motion::{ENTER, Entrance, Key, Motions};
use super::profile::{Action, Facts, Kind, Platform, Section, Status};
use phoecord_plugins::{show_connections, view_icons};
use phoecord_transport::menu::MenuClick;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// How much later each section starts entering than the one above it.
const STAGGER: Duration = Duration::from_millis(45);

/// The keys of these strings, so a test can check both languages have them.
pub const KEYS: &[&str] = &[];

/// What a click on the profile does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProfileAction {
    OpenUrl(String),
    /// Copy a text to the clipboard (ShowConnections: an account with no page).
    CopyText(String),
    /// Show all of a section of a user, or fold it again.
    Expand {
        plugin: &'static str,
        user: u64,
    },
    /// A picture of the user: ViewIcons' image window through its user menu entry, else `url`
    /// (the full-size link) in the browser.
    Picture {
        url: String,
        kind: Kind,
        user: u64,
        guild: Option<u64>,
    },
}

/// The user menu entry of ViewIcons that opens a picture of this kind, if there is one.
pub fn picture_entry(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Avatar => Some(view_icons::MENU_AVATAR),
        Kind::ServerAvatar => Some(view_icons::MENU_SERVER_AVATAR),
        Kind::Banner => Some(view_icons::MENU_BANNER),
        _ => None,
    }
}

/// The plugin, the menu entry and the menu's ids a click runs, for an action that runs one.
pub fn menu_of(action: &ProfileAction) -> Option<(&'static str, &'static str, MenuClick)> {
    let user = |user_id, guild_id| MenuClick::User {
        user_id,
        guild_id,
        channel_id: None,
    };
    match *action {
        ProfileAction::Picture {
            kind,
            user: id,
            guild,
            ..
        } => Some(("view_icons", picture_entry(kind)?, user(id, guild))),
        _ => None,
    }
}

/// What the user unfolded.
#[derive(Default)]
pub struct ProfileState {
    expanded: HashSet<(&'static str, u64)>,
}

impl ProfileState {
    pub fn toggle(&mut self, plugin: &'static str, user: u64) {
        if !self.expanded.remove(&(plugin, user)) {
            self.expanded.insert((plugin, user));
        }
    }

    pub fn is_expanded(&self, plugin: &'static str, user: u64) -> bool {
        self.expanded.contains(&(plugin, user))
    }
}

/// What the nodes are made with, for one draw.
pub struct Ctx<'a> {
    pub motions: &'a mut Motions,
    pub actions: &'a mut Actions<ProfileAction>,
    pub now: Instant,
    /// A string of PhoeCord's bundle with its values.
    pub ui: super::profile::Ui<'a>,
    pub clickable: bool,
    /// Plugins' menu entries can be run from a click (an in-process launch).
    pub menus: bool,
    /// The client's image element can be built; without it connections are not drawn.
    pub images: bool,
    /// What the sections are drawn on: the profile's theme `[primary, accent]`, or `None` for
    /// the client's own dark background (and for the opaque panel of a popout), where the kit's
    /// tones are right.
    pub theme: Option<[u32; 2]>,
}

impl Ctx<'_> {
    fn press(&mut self, id: String, action: ProfileAction) -> Press {
        Press {
            id,
            key: self.actions.key(&action),
        }
    }

    /// The entrance of a section `index` places down.
    fn entrance(&mut self, user: u64, index: usize) -> Entrance {
        if !self.motions.animates() {
            return Entrance::SETTLED;
        }
        let key = Key::new("pf-section", user, index as u64);
        let delay = STAGGER * index as u32;
        let elapsed = self.motions.elapsed(key, self.now);
        let end = self.now + (delay + ENTER.duration).saturating_sub(elapsed);
        self.motions.hold(end);
        Entrance::at(ENTER.at(elapsed.saturating_sub(delay)))
    }
}

/// A platform's icon: the client's own vector tinted in the status colour (as Vencord's), its
/// glyph where it cannot be built.
fn platform_icon(platform: Platform, status: Status, palette: &Palette) -> Node {
    Node::Icon {
        path: crate::hooks::member_row::platform_icon(platform),
        size: 14.0,
        color: palette
            .status(status)
            .rgb()
            .unwrap_or(crate::hooks::member_nodes::status_rgba(status) >> 8),
        text: crate::hooks::member_row::platform_glyph(platform).to_owned(),
    }
}

/// The profile's sections of `user` as nodes, in order.
pub fn nodes(
    user: u64,
    facts: &Facts,
    sections: &[Section],
    _state: &ProfileState,
    ctx: &mut Ctx<'_>,
) -> Vec<Node> {
    let palette = Palette::for_theme(ctx.theme);
    let mut out = Vec::with_capacity(sections.len());
    for (index, section) in sections.iter().enumerate() {
        let body = match section.plugin {
            "platform_indicators" => platforms(facts, section, &palette),
            "view_icons" => pictures(user, facts, section, &palette, ctx),
            "show_connections" => connections(user, facts, section, &palette, ctx),
            "global_badges" => badges(user, section, &palette, ctx),
            _ => rows(section, &palette),
        };
        if body.is_empty() {
            continue;
        }
        let mut parts = vec![Node::row(6.0, body).wrap_children()];
        // Vencord's connections have no heading: the icons speak for themselves.
        if section.plugin != "show_connections" {
            let heading = Node::text(section.title.to_uppercase(), palette.muted, Size::Caption);
            parts.insert(0, heading);
        }
        let block = Node::column(6.0, parts);
        let entrance = ctx.entrance(user, index);
        out.push(block.motion(entrance));
    }
    out
}

fn platforms(facts: &Facts, section: &Section, palette: &Palette) -> Vec<Node> {
    facts
        .platforms
        .iter()
        .zip(&section.rows)
        .map(|(&(platform, status), row)| {
            let tone = palette.status(status);
            Node::row(
                6.0,
                vec![
                    platform_icon(platform, status, palette),
                    Node::text(row.text.clone(), palette.text, Size::Small),
                ],
            )
            .surface(Surface::Pill(tone))
        })
        .collect()
}

fn pictures(
    user: u64,
    facts: &Facts,
    section: &Section,
    palette: &Palette,
    ctx: &mut Ctx<'_>,
) -> Vec<Node> {
    if !ctx.clickable {
        return Vec::new();
    }
    section
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| match &row.action {
            Some(Action::OpenUrl(url)) => {
                // The rows are the pictures, in order.
                let kind = facts.pictures.get(i).map(|(kind, _)| *kind);
                let action = match kind {
                    Some(kind) if ctx.menus && picture_entry(kind).is_some() => {
                        ProfileAction::Picture {
                            url: url.clone(),
                            kind,
                            user,
                            guild: facts.guild,
                        }
                    }
                    _ => ProfileAction::OpenUrl(url.clone()),
                };
                let press = ctx.press(format!("pc-pf-pic-{user}-{i}"), action);
                Some(Node::button(
                    format!("🖼 {}", row.text),
                    palette.accent,
                    press,
                ))
            }
            _ => None,
        })
        .collect()
}

/// ShowConnections: one icon per account, `iconSize` pixels with `iconSpacing` between them, as
/// Vencord's row. A click opens the account's page, or copies its name where the service has
/// none. An account of a service without a mark is left out, and so is the whole row for a
/// client with no image element: no placeholders. Vencord's tooltip (name, verified mark) has no
/// counterpart in the kit.
fn connections(
    user: u64,
    facts: &Facts,
    section: &Section,
    palette: &Palette,
    ctx: &mut Ctx<'_>,
) -> Vec<Node> {
    let options = facts.connection_options;
    let size = options.icon_size as f32;
    let images = ctx.images;
    let icons: Vec<Node> = facts
        .connections
        .iter()
        .zip(&section.rows)
        .enumerate()
        .filter_map(|(i, (account, row))| {
            let url = show_connections::icon_url(&account.kind).filter(|_| images)?;
            Some((i, row, Node::image(url, size, size)))
        })
        .map(|(i, row, icon)| {
            // The marks are white: on a light theme they sit on a dark backing.
            let node = match palette.backing {
                Some(tone) => Node::row(0.0, vec![icon]).surface(Surface::Backing(tone)),
                None => Node::row(0.0, vec![icon]),
            };
            let action = match &row.action {
                Some(Action::OpenUrl(url)) => Some(ProfileAction::OpenUrl(url.clone())),
                Some(Action::CopyText(text)) => Some(ProfileAction::CopyText(text.clone())),
                _ => None,
            };
            match action {
                Some(action) if ctx.clickable => {
                    let press = ctx.press(format!("pc-pf-conn-{user}-{i}"), action);
                    node.press(press)
                }
                _ => node,
            }
        })
        .collect();
    if icons.is_empty() {
        return icons;
    }
    vec![Node::row(options.spacing.px(), icons).wrap_children()]
}

/// GlobalBadges: each badge's name; a click opens its picture.
fn badges(user: u64, section: &Section, palette: &Palette, ctx: &mut Ctx<'_>) -> Vec<Node> {
    let buttons: Vec<Node> = section
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| match &row.action {
            Some(Action::OpenUrl(url)) if ctx.clickable => {
                let press = ctx.press(
                    format!("pc-pf-badge-{user}-{i}"),
                    ProfileAction::OpenUrl(url.clone()),
                );
                Node::button(row.text.clone(), palette.accent, press)
            }
            _ => Node::pill(row.text.clone(), palette.muted),
        })
        .collect();
    vec![Node::row(6.0, buttons).wrap_children()]
}

fn rows(section: &Section, palette: &Palette) -> Vec<Node> {
    let lines = section
        .rows
        .iter()
        .map(|row| {
            let mut parts = vec![Node::text(row.text.clone(), palette.text, Size::Small)];
            if let Some(detail) = &row.detail {
                parts.push(Node::text(detail.clone(), palette.muted, Size::Caption));
            }
            Node::row(6.0, parts)
        })
        .collect();
    vec![Node::column(4.0, lines)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::kit::Tone;
    use crate::ui::profile::{Row, Status, sections};

    struct Fixture {
        motions: Motions,
        actions: Actions<ProfileAction>,
        menus: bool,
    }

    fn keys(key: &str, args: &[(&str, &str)]) -> String {
        args.iter()
            .fold(key.to_string(), |s, (k, v)| format!("{s} {k}={v}"))
    }

    fn draw(f: &mut Fixture, facts: &Facts, state: &ProfileState, now: Instant) -> Vec<Node> {
        draw_on(f, facts, state, now, None)
    }

    fn draw_on(
        f: &mut Fixture,
        facts: &Facts,
        state: &ProfileState,
        now: Instant,
        theme: Option<[u32; 2]>,
    ) -> Vec<Node> {
        let all = sections(facts, &keys, &|_| true);
        let mut ctx = Ctx {
            motions: &mut f.motions,
            actions: &mut f.actions,
            now,
            ui: &keys,
            clickable: true,
            menus: f.menus,
            images: true,
            theme,
        };
        nodes(7, facts, &all, state, &mut ctx)
    }

    fn fixture(frames: bool) -> Fixture {
        Fixture {
            motions: Motions::new(frames),
            actions: Actions::default(),
            menus: false,
        }
    }

    fn account(kind: &str, id: &str, name: &str) -> crate::ui::profile::Connection {
        crate::ui::profile::Connection {
            kind: kind.into(),
            id: id.into(),
            name: name.into(),
            verified: false,
        }
    }

    /// The icon row of a ShowConnections section.
    fn icon_row(out: &[Node]) -> &Vec<Node> {
        &out[0].boxed().unwrap().children[0]
            .boxed()
            .unwrap()
            .children[0]
            .boxed()
            .unwrap()
            .children
    }

    #[test]
    fn connections_are_one_icon_each_that_open_the_page_or_copy_the_name() {
        let facts = Facts {
            connections: vec![
                account("github", "1", "octocat"),
                account("xbox", "2", "gamer"),
                account("domain", "3", "example.com"),
            ],
            ..Facts::default()
        };
        let mut f = fixture(false);
        let out = draw(&mut f, &facts, &ProfileState::default(), Instant::now());
        let icons = icon_row(&out);
        // The Xbox account has no mark and is left out.
        assert_eq!(icons.len(), 2);
        // The defaults: 20 px, Cozy (6 px apart).
        // No heading, no text: the icons and nothing else.
        assert_eq!(out[0].boxed().unwrap().children.len(), 1);
        assert!(out[0].texts().is_empty());
        let gap = out[0].boxed().unwrap().children[0]
            .boxed()
            .unwrap()
            .children[0]
            .boxed()
            .unwrap()
            .gap;
        assert_eq!(gap, 6.0);
        let image = |n: &Node| n.boxed().unwrap().children[0].clone();
        assert_eq!(
            image(&icons[0]),
            Node::image(
                "https://discord.com/__phoecord/icons/github.png",
                20.0,
                20.0
            )
        );
        assert_eq!(
            image(&icons[1]),
            Node::image(
                "https://discord.com/__phoecord/icons/domain.png",
                20.0,
                20.0
            )
        );
        let actions: Vec<_> = out[0]
            .presses()
            .iter()
            .map(|p| f.actions.get(p.key).cloned())
            .collect();
        assert_eq!(
            actions,
            [
                Some(ProfileAction::OpenUrl("https://github.com/octocat".into())),
                Some(ProfileAction::OpenUrl("https://example.com".into())),
            ]
        );
    }

    #[test]
    fn the_icon_size_and_spacing_settings_change_the_row() {
        let facts = Facts {
            connections: vec![account("github", "1", "octocat")],
            connection_options: crate::ui::profile::ConnectionOptions {
                icon_size: 48,
                spacing: show_connections::Spacing::Roomy,
            },
            ..Facts::default()
        };
        let out = draw(
            &mut fixture(false),
            &facts,
            &ProfileState::default(),
            Instant::now(),
        );
        let row = out[0].boxed().unwrap().children[0]
            .boxed()
            .unwrap()
            .children[0]
            .boxed()
            .unwrap();
        assert_eq!(row.gap, 8.0);
        assert_eq!(
            row.children[0].boxed().unwrap().children[0],
            Node::image(
                "https://discord.com/__phoecord/icons/github.png",
                48.0,
                48.0
            )
        );
    }

    #[test]
    fn without_clicks_the_icons_are_still_drawn() {
        let facts = Facts {
            connections: vec![account("github", "1", "octocat")],
            ..Facts::default()
        };
        let mut f = fixture(false);
        let all = sections(&facts, &keys, &|_| true);
        let mut ctx = Ctx {
            motions: &mut f.motions,
            actions: &mut f.actions,
            now: Instant::now(),
            ui: &keys,
            clickable: false,
            menus: false,
            images: true,
            theme: None,
        };
        let out = nodes(7, &facts, &all, &ProfileState::default(), &mut ctx);
        assert_eq!(icon_row(&out).len(), 1);
        assert!(out[0].presses().is_empty());
    }

    #[test]
    fn platforms_are_pills_in_the_status_tone() {
        let facts = Facts {
            platforms: vec![
                (Platform::Desktop, Status::Online),
                (Platform::Mobile, Status::DoNotDisturb),
            ],
            ..Facts::default()
        };
        let out = draw(
            &mut fixture(false),
            &facts,
            &ProfileState::default(),
            Instant::now(),
        );
        assert_eq!(out.len(), 1);
        let body = &out[0].boxed().unwrap().children[1];
        let pills = &body.boxed().unwrap().children;
        let surfaces: Vec<_> = pills.iter().map(|p| p.boxed().unwrap().surface).collect();
        assert_eq!(
            surfaces,
            [Surface::Pill(Tone::Success), Surface::Pill(Tone::Danger)]
        );
        assert_eq!(
            out[0].texts(),
            [
                "PHOENIX-PROFILE-PLATFORMS",
                "phoenix-profile-platform-desktop",
                "phoenix-profile-platform-mobile"
            ]
        );
    }

    #[test]
    fn pictures_are_buttons_that_open_their_link() {
        let facts = Facts {
            pictures: vec![(
                crate::ui::profile::Kind::Avatar,
                "https://cdn.discordapp.com/avatars/7/a.png?size=4096".into(),
            )],
            ..Facts::default()
        };
        let mut f = fixture(false);
        let out = draw(&mut f, &facts, &ProfileState::default(), Instant::now());
        let press = out[0].presses()[0].clone();
        assert_eq!(
            f.actions.get(press.key),
            Some(&ProfileAction::OpenUrl(
                "https://cdn.discordapp.com/avatars/7/a.png?size=4096".into()
            ))
        );
        assert_eq!(out[0].texts()[1], "🖼 phoenix-profile-view-avatar");
    }

    #[test]
    fn with_menus_a_picture_opens_the_plugins_window_and_no_permissions_section_is_drawn() {
        let avatar = "https://cdn.discordapp.com/avatars/7/a.png?size=4096";
        let decoration = "https://cdn.discordapp.com/avatar-decoration-presets/d.png";
        let facts = Facts {
            guild: Some(3),
            pictures: vec![
                (Kind::Avatar, avatar.into()),
                (Kind::Decoration, decoration.into()),
            ],
            ..Facts::default()
        };
        let mut f = fixture(false);
        f.menus = true;
        let out = draw(&mut f, &facts, &ProfileState::default(), Instant::now());
        let pictures = out[0].presses();
        let avatar_action = f.actions.get(pictures[0].key).cloned().unwrap();
        assert_eq!(
            avatar_action,
            ProfileAction::Picture {
                url: avatar.into(),
                kind: Kind::Avatar,
                user: 7,
                guild: Some(3),
            }
        );
        assert_eq!(
            menu_of(&avatar_action),
            Some((
                "view_icons",
                "view_avatar",
                MenuClick::User {
                    user_id: 7,
                    guild_id: Some(3),
                    channel_id: None
                }
            ))
        );
        // ViewIcons has no menu entry for a decoration: it opens in the browser.
        assert_eq!(
            f.actions.get(pictures[1].key),
            Some(&ProfileAction::OpenUrl(decoration.into()))
        );
        assert_eq!(menu_of(&ProfileAction::OpenUrl(avatar.into())), None);
    }

    #[test]
    fn other_sections_are_rows_with_a_muted_detail() {
        let section = Section {
            plugin: "show_connections",
            title: "Connections".into(),
            rows: vec![Row {
                text: "ken".into(),
                detail: Some("GitHub".into()),
                action: None,
            }],
        };
        let out = rows(&section, &Palette::DEFAULT);
        assert_eq!(out[0].texts(), ["ken", "GitHub"]);
    }

    /// Every text colour in `node`, the unset ones (the client's own) as `None`.
    fn text_tones(node: &Node, out: &mut Vec<Tone>) {
        match node {
            Node::Text { tone, .. } => out.push(*tone),
            Node::Box(b) => b.children.iter().for_each(|c| text_tones(c, out)),
            _ => {}
        }
    }

    fn themed_facts() -> Facts {
        Facts {
            connections: vec![
                account("steam", "1", "gabe"),
                account("github", "2", "octo"),
            ],
            badges: vec![crate::ui::profile::Badge {
                name: "Dev".into(),
                link: String::new(),
            }],
            ..Facts::default()
        }
    }

    #[test]
    fn on_a_light_theme_text_is_dark_and_the_white_icons_get_a_backing() {
        use crate::ui::contrast::{TEXT_RATIO, ratio};
        let pale = 0xFFF7B0;
        let mut f = fixture(false);
        let out = draw_on(
            &mut f,
            &themed_facts(),
            &ProfileState::default(),
            Instant::now(),
            Some([pale, pale]),
        );
        let mut tones = Vec::new();
        out.iter().for_each(|n| text_tones(n, &mut tones));
        assert!(!tones.is_empty());
        for tone in tones {
            let rgb = tone.rgb().expect("a fixed colour on a theme");
            assert!(ratio(rgb, pale) >= TEXT_RATIO, "{rgb:06x}");
        }
        // The connections' icons each sit on a backing.
        let icons = icon_row(&out);
        assert_eq!(icons.len(), 2);
        assert!(
            icons
                .iter()
                .all(|i| matches!(i.boxed().unwrap().surface, Surface::Backing(_)))
        );
    }

    #[test]
    fn on_a_dark_theme_or_none_the_icons_are_bare_and_none_keeps_the_kits_tones() {
        let mut f = fixture(false);
        let dark = draw_on(
            &mut f,
            &themed_facts(),
            &ProfileState::default(),
            Instant::now(),
            Some([0x1E1F22, 0x2B2D31]),
        );
        assert!(
            icon_row(&dark)
                .iter()
                .all(|i| i.boxed().unwrap().surface == Surface::Plain)
        );
        let none = draw(
            &mut f,
            &themed_facts(),
            &ProfileState::default(),
            Instant::now(),
        );
        let mut tones = Vec::new();
        none.iter().for_each(|n| text_tones(n, &mut tones));
        assert!(tones.iter().all(|t| matches!(t, Tone::Muted | Tone::Text)));
    }

    #[test]
    fn the_theme_of_a_profile_answer_is_kept_and_a_members_own_wins() {
        use phoecord_core::Val;
        let body = |json: &str| Val::from_json(serde_json::from_str(json).unwrap());
        let account_only = Facts::from_profile(&body(
            r#"{"user_profile":{"theme_colors":[16775088,16775088]}}"#,
        ));
        assert_eq!(account_only.theme, Some([0xFFF7B0, 0xFFF7B0]));
        let member = Facts::from_profile(&body(
            r#"{"user_profile":{"theme_colors":[1,2]},
            "guild_member_profile":{"theme_colors":[3,4]}}"#,
        ));
        assert_eq!(member.theme, Some([3, 4]));
        let none = Facts::from_profile(&body(r#"{"user_profile":{"theme_colors":null}}"#));
        assert_eq!(none.theme, None);
    }

    #[test]
    fn sections_enter_one_after_another() {
        let facts = Facts {
            platforms: vec![(Platform::Web, Status::Idle)],
            pictures: vec![(crate::ui::profile::Kind::Avatar, "https://x/a.png".into())],
            ..Facts::default()
        };
        let mut f = fixture(true);
        let t0 = Instant::now();
        let out = draw(&mut f, &facts, &ProfileState::default(), t0 + STAGGER / 2);
        let first = out[0].boxed().unwrap().motion.opacity;
        let second = out[1].boxed().unwrap().motion.opacity;
        assert!(first >= second, "{first} {second}");
        assert!(f.motions.moving(t0));
        let later = draw(
            &mut f,
            &facts,
            &ProfileState::default(),
            t0 + ENTER.duration * 3,
        );
        assert!(later.iter().all(|n| n.boxed().unwrap().motion.is_settled()));
    }

    #[test]
    fn both_languages_have_every_key() {
        for lang in ["en", "ru"] {
            let tr = phoecord_i18n::Localizer::new(lang);
            for key in KEYS {
                assert!(tr.try_t(key).is_some(), "{lang}: {key}");
            }
        }
    }

    #[test]
    fn without_the_image_element_connections_are_not_drawn_and_badges_are_named_buttons() {
        let facts = Facts {
            connections: vec![account("github", "1", "octocat")],
            badges: vec![crate::ui::profile::Badge {
                name: "Vencord Contributor".into(),
                link: "https://badges.vencord.dev/a.png".into(),
            }],
            ..Facts::default()
        };
        let mut f = fixture(false);
        let all = sections(&facts, &keys, &|_| true);
        let mut ctx = Ctx {
            motions: &mut f.motions,
            actions: &mut f.actions,
            now: Instant::now(),
            ui: &keys,
            clickable: true,
            menus: false,
            images: false,
            theme: None,
        };
        let out = nodes(7, &facts, &all, &ProfileState::default(), &mut ctx);
        // No letter placeholders and no account names in place of the icons.
        let texts: Vec<_> = out.iter().flat_map(Node::texts).collect();
        assert!(!texts.contains(&"G"), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("octocat")), "{texts:?}");
        assert!(texts.contains(&"Vencord Contributor"), "{texts:?}");
        let actions: Vec<_> = out
            .iter()
            .flat_map(Node::presses)
            .map(|p| f.actions.get(p.key).cloned())
            .collect();
        assert_eq!(
            actions,
            [Some(ProfileAction::OpenUrl(
                "https://badges.vencord.dev/a.png".into()
            ))]
        );
    }
}
