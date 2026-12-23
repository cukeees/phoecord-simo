//! PermissionsViewer's button beside the client's own role pills (P.1), on the view-render wrap of
//! 2.3.10.
//!
//! Vencord puts a shield button after the roles of a member's profile; a click opens the member's
//! permissions. Phoenix builds the roles section of a profile with one function, the builder that
//! loads "Collapse Roles" ([`View::ProfileRoles`], signature `profile_roles_render`). It is no view
//! render but has a render's first arguments: `out`, then the `ProfileView` being drawn.
//!
//! * **Whose roles, 2.0.x:** the `ProfileView` holds the member it draws, its server (an
//!   `Option<u64>`, none for a profile opened outside a server) and the viewed user's id, at the
//!   offsets the roles builder itself reads them from
//!   ([`phoecord_sigs::locate::profile_roles::roles_member`]); they move with nearly every build
//!   and differ between Windows and Linux.
//! * **Whose roles, 0.1.0.x** (and a build whose builder does not tell): the `ProfileView` keeps the viewed user's id where the running build's
//!   layout says (`view_layout::current().profile_user`: `0x1018` on 0.1.0.2208, checked live on
//!   the member popout; `0x10a0` on 0.1.0.2498); a value that is no snowflake draws nothing. The server is the one the
//!   client's profile request named ([`crate::hooks::profile::seen`]); without one, nothing.
//! * **Drawing:** the builder writes the section's `AnyElement` (three words) and a flag byte at
//!   `+0x18` to `out`. After it, the section and a "🛡" button go into a row `div`, written over
//!   the three words; the flag stays as the builder left it.
//! * **A click** runs PermissionsViewer's user menu entry ("View Permissions"), which opens the
//!   member's window, through the profile's menu runner, on a thread of its own.
//!
//! Static RE on 0.1.0.2498 (the builder at 0x14215c8f2, its caller passing the `ProfileView`
//! that the profile header also reads at `+0x2ce1`, the output's layout). Not run on Phoenix
//! (2.5.1): the row's look beside the section wants a live look.
//!
//! Stable 2.0.101321 (static): the split builder at 0x1412033fd takes 13 arguments, `out` in
//! `rcx`, the `ProfileView` in `rdx` (one caller passes its own second argument on unchanged),
//! the profile in `r8` (its roles `Vec` at `+0x480`), the window and context as the 12th and
//! 13th (`rdi`, `r12`). It returns `out` after its last call writes the section's element there:
//! three words, then a zeroed fourth (`+0x18`), the four words both callers copy. The view wrap
//! passes all 13 on ([`crate::hooks::view_wrap::WORDS`]); this surface reads only `out` and the
//! `ProfileView` (`log_first_read`), never the window or context.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Block, Builders, Child, Click, ElementError, intern};
use crate::hooks::guard::LogFn;
use crate::hooks::profile::{ProfileMenu, is_snowflake};
use crate::hooks::style::{Align, Direction, Edges, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::actions::Actions;
use phoecord_sigs::locate::profile_roles::RolesMember;
use phoecord_transport::menu::MenuClick;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// The click keys of the buttons.
pub const ROLE_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (8 << 20);
/// The button's text: Vencord's shield.
pub const LABEL: &str = "🛡";
/// The words of the section's element the builder writes; its flag byte follows them.
const ELEMENT_WORDS: usize = 3;

/// The member whose permissions a button opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Member {
    pub user: u64,
    pub guild: u64,
}

impl Member {
    /// PermissionsViewer's user menu entry for this member.
    pub fn menu(self) -> (&'static str, &'static str, MenuClick) {
        (
            "permissions_viewer",
            phoecord_plugins::permissions_viewer::MENU_USER,
            MenuClick::User {
                user_id: self.user,
                guild_id: Some(self.guild),
                channel_id: None,
            },
        )
    }
}

/// Where a surface reads the member of the `ProfileView` it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reads {
    /// Both the server and the user, where the roles builder reads them (2.0.x).
    Builder(RolesMember),
    /// The user at this offset (0: not decoded on this build), the server from the client's
    /// profile request.
    Profile(usize),
}

impl Reads {
    /// The running build's.
    pub(crate) fn current() -> Reads {
        let decoded = crate::structural::layouts()
            .and_then(|l| l.view_layout.as_ref().ok())
            .and_then(|v| v.roles_member.as_ref().ok());
        match decoded {
            Some(at) => Reads::Builder(*at),
            None => Reads::Profile(crate::hooks::view_layout::current().profile_user),
        }
    }

    /// The member `view` draws at `now_ms`; `guild_of` names the server where the view's is not
    /// known.
    pub(crate) fn member(
        self,
        mem: &dyn Memory,
        view: usize,
        now_ms: u64,
        guild_of: impl Fn(u64) -> Option<u64>,
    ) -> Option<Member> {
        match self {
            Reads::Builder(at) => member_at(mem, view, at, now_ms),
            Reads::Profile(user_at) => member(mem, view, user_at, now_ms, guild_of),
        }
    }

    fn user_at(self) -> usize {
        match self {
            Reads::Builder(at) => at.user,
            Reads::Profile(user_at) => user_at,
        }
    }
}

/// The member of `view`, its server and user where `at` says; `None` outside a server or when
/// either is no snowflake at `now_ms`.
fn member_at(mem: &dyn Memory, view: usize, at: RolesMember, now_ms: u64) -> Option<Member> {
    let guild_at = view.checked_add(at.guild)?;
    let mut tag = [0u8; 4];
    if !mem.read(guild_at, &mut tag) || u32::from_le_bytes(tag) != 1 {
        return None;
    }
    let id = |at: usize| {
        let id = mem.word(at)? as u64;
        is_snowflake(id, now_ms).then_some(id)
    };
    Some(Member {
        guild: id(guild_at.checked_add(8)?)?,
        user: id(view.checked_add(at.user)?)?,
    })
}

/// The member whose profile `view` (a `ProfileView`) shows, its id at `user_at` in the view (the
/// running build's, `view_layout::current().profile_user`; 0 when not decoded), with the server
/// `guild_of` names for that user, when the id is a snowflake at `now_ms`.
pub fn member(
    mem: &dyn Memory,
    view: usize,
    user_at: usize,
    now_ms: u64,
    guild_of: impl Fn(u64) -> Option<u64>,
) -> Option<Member> {
    if user_at == 0 {
        return None;
    }
    let user = mem.word(view.checked_add(user_at)?)? as u64;
    if !is_snowflake(user, now_ms) {
        return None;
    }
    Some(Member {
        user,
        guild: guild_of(user)?,
    })
}

/// Logs, once per surface (`logged`) for a profile it draws on and once for one it does not, what
/// it reads of the roles section builder's call: `out`
/// (argument 0, where the builder wrote the section's three words and a flag) and the
/// `ProfileView` (argument 1) with the viewed user's id where `reads` says. The other arguments (13 on
/// Stable 2.0.101321, its window and context the last two) are passed on by the view wrap and
/// never read here.
pub(crate) fn log_first_read(
    logged: &[AtomicBool; 2],
    log: &LogFn,
    surface: &str,
    mem: &dyn Memory,
    call: &RenderCall,
    reads: Reads,
    member: Option<Member>,
) {
    if logged[usize::from(member.is_some())].swap(true, Ordering::AcqRel) {
        return;
    }
    let user_at = reads.user_at();
    let user = match call.state.checked_add(user_at).and_then(|at| mem.word(at)) {
        _ if user_at == 0 => "not decoded on this build".to_string(),
        Some(user) if is_snowflake(user as u64, now_ms()) => "a user id".to_string(),
        Some(_) => "no user id".to_string(),
        None => "unreadable".to_string(),
    };
    let words = (0..ELEMENT_WORDS)
        .filter(|i| mem.word(call.out + 8 * i).is_some_and(|w| w != 0))
        .count();
    log(&format!(
        "{surface}: first roles builder call: out {:#x} (arg 0, {words} of {ELEMENT_WORDS} \
         section words set), ProfileView {:#x} (arg 1), +{user_at:#x} holds {user}, member {}",
        call.out,
        call.state,
        if member.is_some() {
            "with a known server"
        } else {
            "not drawn for (no server or no user)"
        },
    ));
}

/// The server the client's profile request for `user` named.
pub(crate) fn profile_guild(user: u64) -> Option<u64> {
    crate::hooks::profile::seen()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .facts(user)?
        .guild
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The click keys and the members they open, shared by the draws and the clicks.
#[derive(Default)]
pub struct RoleClicks {
    actions: Mutex<Actions<Member>>,
    menu: OnceLock<ProfileMenu>,
}

impl RoleClicks {
    pub fn new() -> Arc<RoleClicks> {
        Arc::default()
    }

    /// Runs PermissionsViewer's entry through `menu` from now on. The first one set stays.
    pub fn set_menu(&self, menu: ProfileMenu) {
        let _ = self.menu.set(menu);
    }

    pub fn has_menu(&self) -> bool {
        self.menu.get().is_some()
    }

    fn key(&self, member: &Member) -> usize {
        self.actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .key(member)
    }

    /// The click of `key` (less [`ROLE_KEYS`]).
    pub fn press(&self, key: usize) {
        let member = self
            .actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .copied();
        if let (Some(member), Some(menu)) = (member, self.menu.get()) {
            let (plugin, entry, click) = member.menu();
            menu(plugin, entry, click);
        }
    }

    /// Routes the buttons' clicks here.
    pub fn route(self: &Arc<RoleClicks>) -> bool {
        let clicks = self.clone();
        crate::hooks::click::route(ROLE_KEYS, move |key, _app| clicks.press(key))
    }
}

/// The button surface.
pub struct RoleButton<M> {
    memory: M,
    builders: Builders,
    clicks: Arc<RoleClicks>,
    log: LogFn,
    off: AtomicBool,
    logged: [AtomicBool; 2],
}

impl<M: Memory + Send + Sync + 'static> RoleButton<M> {
    /// # Safety
    /// `builders` must be the client's own functions (with the text, style, layout and click
    /// functions), and the hook may run only around the roles section's builder, on the thread
    /// that draws it, with the [`RenderCall`] of that call.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        clicks: Arc<RoleClicks>,
        log: LogFn,
    ) -> RoleButton<M> {
        RoleButton {
            memory,
            builders,
            clicks,
            log,
            off: AtomicBool::new(false),
            logged: Default::default(),
        }
    }

    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("role pills button: off ({why})"));
        }
    }

    /// The section's element at `out`, as a [`Child::Ready`] (its fourth word zero).
    fn section(&self, out: usize) -> Result<[usize; 4], ElementError> {
        let mut words = [0usize; 4];
        for (i, word) in words.iter_mut().take(ELEMENT_WORDS).enumerate() {
            *word = self
                .memory
                .word(out + 8 * i)
                .ok_or(ElementError::Unreadable)?;
        }
        if words[..ELEMENT_WORDS].contains(&0) {
            return Err(ElementError::NotAnElement);
        }
        Ok(words)
    }

    /// # Safety
    /// As [`RoleButton::new`], right after the builder wrote `out`.
    unsafe fn draw(&self, out: usize, member: Member) -> Result<(), ElementError> {
        let section = self.section(out)?;
        let key = self.clicks.key(&member);
        let Some(id) = intern(&format!("phoecord-role-perms-{key}")) else {
            return Ok(());
        };
        let button = Block {
            style: Style {
                padding: Some(Edges {
                    top: 2.0,
                    right: 6.0,
                    bottom: 2.0,
                    left: 6.0,
                }),
                radius: Some(4.0),
                ..Style::default()
            },
            click: Some(Click {
                id,
                key: ROLE_KEYS + key,
            }),
            children: &[Child::Text(LABEL)],
            ..Block::default()
        };
        // SAFETY: forwarded from the caller's contract.
        let button = unsafe { self.builders.block(&button)? };
        if !button.clickable {
            return Ok(());
        }
        let row = Block {
            style: Style {
                flex: Some(Direction::Row),
                align: Some(Align::Start),
                gap: Some(6.0),
                ..Style::default()
            },
            children: &[Child::Ready(section), button.element],
            ..Block::default()
        };
        // SAFETY: forwarded from the caller's contract; the section is moved into the row once.
        let row = unsafe { self.builders.block(&row)? };
        let Child::Ready(words) = row.element else {
            return Err(ElementError::NotAnElement);
        };
        // SAFETY: `out` holds the section's three words the builder wrote and its caller owns;
        // the section now lives in the row, so they are written over without being dropped. The
        // flag byte past them is left alone.
        unsafe { (out as *mut [usize; ELEMENT_WORDS]).write([words[0], words[1], words[2]]) };
        Ok(())
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for RoleButton<M> {
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) || !self.clicks.has_menu() {
            return;
        }
        let reads = Reads::current();
        let found = reads.member(&self.memory, call.state, now_ms(), profile_guild);
        log_first_read(
            &self.logged,
            &self.log,
            "role pills button",
            &self.memory,
            call,
            reads,
            found,
        );
        let Some(member) = found else {
            return;
        };
        // SAFETY: what `new` requires, right after the builder wrote `out`.
        if let Err(e) = unsafe { self.draw(call.out, member) } {
            self.turn_off(match e {
                ElementError::Unreadable => "the section cannot be read",
                ElementError::NotAnElement => "the section is not an element",
                ElementError::NoText => "no text element",
            });
        }
    }
}

/// Registers the surface on [`View::ProfileRoles`].
///
/// # Safety
/// As [`RoleButton::new`].
pub unsafe fn add<M: Memory + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    clicks: Arc<RoleClicks>,
    log: LogFn,
) {
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { RoleButton::new(memory, builders, clicks, log) };
    hooks.add(View::ProfileRoles, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::profile::USER_ID_OFFSET;
    use std::collections::HashMap;

    /// 2026-12-10 in Unix milliseconds.
    const NOW: u64 = 1_796_860_800_000;
    const USER: u64 = 715_548_813_896_581_222;
    const VIEW: usize = 0x10_000;

    #[derive(Default)]
    struct Bytes(HashMap<usize, u8>);

    impl Memory for Bytes {
        fn read(&self, at: usize, out: &mut [u8]) -> bool {
            for (i, b) in out.iter_mut().enumerate() {
                match self.0.get(&(at + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    fn view(user: u64) -> Bytes {
        let mut mem = Bytes::default();
        for (i, b) in user.to_le_bytes().into_iter().enumerate() {
            mem.0.insert(VIEW + USER_ID_OFFSET + i, b);
        }
        mem
    }

    #[test]
    fn the_member_is_the_viewed_user_in_the_profile_server() {
        let got = member(&view(USER), VIEW, USER_ID_OFFSET, NOW, |u| {
            (u == USER).then_some(3)
        });
        assert_eq!(
            got,
            Some(Member {
                user: USER,
                guild: 3
            })
        );
    }

    #[test]
    fn no_snowflake_or_no_server_draws_nothing() {
        assert_eq!(
            member(&view(42), VIEW, USER_ID_OFFSET, NOW, |_| Some(3)),
            None
        );
        assert_eq!(
            member(&view(USER), VIEW, USER_ID_OFFSET, NOW, |_| None),
            None
        );
        assert_eq!(
            member(&Bytes::default(), VIEW, USER_ID_OFFSET, NOW, |_| Some(3)),
            None
        );
        // A build whose profile layout was not decoded reads nothing.
        assert_eq!(member(&view(USER), VIEW, 0, NOW, |_| Some(3)), None);
    }

    const GUILD: u64 = 600_000_000_000_000_003;
    /// Where Stable 2.0.101989's roles builder reads them.
    const AT: RolesMember = RolesMember {
        guild: 0,
        user: 0x2660,
    };

    /// A 2.0.x `ProfileView`: its server's tag and id, then the user's.
    fn view_2_0(tag: u64, guild: u64, user: u64) -> Bytes {
        let mut mem = Bytes::default();
        for (at, word) in [(0, tag), (8, guild), (AT.user, user)] {
            for (i, b) in word.to_le_bytes().into_iter().enumerate() {
                mem.0.insert(VIEW + at + i, b);
            }
        }
        mem
    }

    #[test]
    fn the_roles_builders_own_offsets_give_the_member_without_a_profile_request() {
        let got = Reads::Builder(AT).member(&view_2_0(1, GUILD, USER), VIEW, NOW, |_| None);
        assert_eq!(
            got,
            Some(Member {
                user: USER,
                guild: GUILD
            })
        );
    }

    #[test]
    fn a_profile_outside_a_server_or_with_no_ids_has_no_member() {
        let read = |mem: &Bytes| Reads::Builder(AT).member(mem, VIEW, NOW, |_| Some(GUILD));
        assert_eq!(read(&view_2_0(0, GUILD, USER)), None);
        assert_eq!(read(&view_2_0(1, 42, USER)), None);
        assert_eq!(read(&view_2_0(1, GUILD, 0)), None);
        assert_eq!(read(&Bytes::default()), None);
    }

    #[test]
    fn a_drawn_and_a_left_out_profile_are_logged_once_each() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let log: LogFn = Arc::new(move |line: &str| seen.lock().unwrap().push(line.to_owned()));
        let logged = Default::default();
        let call = RenderCall {
            view: View::ProfileRoles,
            out: 0,
            state: VIEW,
            window: 0,
            cx: 0,
        };
        for tag in [0, 1, 0, 1] {
            let mem = view_2_0(tag, GUILD, USER);
            let reads = Reads::Builder(AT);
            let found = reads.member(&mem, VIEW, NOW, |_| None);
            log_first_read(&logged, &log, "role dots", &mem, &call, reads, found);
        }
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("+0x2660 holds a user id, member not drawn for"));
        assert!(lines[1].contains("+0x2660 holds a user id, member with a known server"));
        // No id is ever written to the log.
        assert!(lines.iter().all(|l| !l.contains(&USER.to_string())));
    }

    #[test]
    fn a_click_runs_permissions_viewers_user_entry() {
        let (plugin, entry, click) = Member {
            user: USER,
            guild: 3,
        }
        .menu();
        assert_eq!(plugin, "permissions_viewer");
        assert_eq!(entry, phoecord_plugins::permissions_viewer::MENU_USER);
        assert_eq!(
            click,
            MenuClick::User {
                user_id: USER,
                guild_id: Some(3),
                channel_id: None,
            }
        );
    }

    #[test]
    fn clicks_go_to_the_menu_once_it_is_set() {
        let clicks = RoleClicks::new();
        let member = Member {
            user: USER,
            guild: 3,
        };
        let key = clicks.key(&member);
        clicks.press(key);
        let ran = Arc::new(Mutex::new(Vec::new()));
        let seen = ran.clone();
        clicks.set_menu(Box::new(move |plugin, entry, click| {
            seen.lock().unwrap().push((plugin, entry, click));
        }));
        assert!(clicks.has_menu());
        clicks.press(key);
        clicks.press(key + 1);
        assert_eq!(ran.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_keys_are_their_own() {
        for other in [
            crate::hooks::avatar::AVATAR_KEYS,
            crate::hooks::profile::PROFILE_KEYS,
            crate::hooks::message_click::ROW_CLICK_KEYS,
            crate::hooks::server_list::RAIL_KEYS,
            crate::hooks::spotify_player::SPOTIFY_KEYS,
        ] {
            assert_ne!(ROLE_KEYS, other);
        }
    }
}
