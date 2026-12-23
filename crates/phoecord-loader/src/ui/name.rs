//! How a user's name is drawn (task 2.3.13), as plain data: what the name plugins change about
//! one name in one place. The hooks on the renders that draw names (`RowView`, `MemberRowView`,
//! the DM header, mentions) ask [`style`] and draw what it says.
//!
//! The plugins and the model they fill are in `phoecord_plugins`: [`Names`] (what users are
//! called, role colours, owners, from the gateway), and per plugin what it does with them:
//!
//! * ShowMeYourName: nothing here. It writes `username (Nickname)` into the nicknames the client
//!   is sent (`phoecord_plugins::show_me_your_name`), and the client draws that itself;
//! * ForceOwnerCrown ([`force_owner_crown::crown`]): a crown after the name, in the member list.
//! * ShowHiddenThings ([`Hidden::timed_out`], P.3): a timeout mark after a timed-out member's
//!   name, in the member list, with its `showTimeouts` on.
//!
//! A plugin counts when it was on at start ([`On`]), like the loader's other surfaces; its
//! settings are the ones it last read, so a change applies at the next draw.

use phoecord_plugins::force_owner_crown;
use phoecord_plugins::names::{Names, Place};
use phoecord_plugins::show_hidden_things::Hidden;

/// Which name plugins were on at start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct On {
    pub show_me_your_name: bool,
    pub force_owner_crown: bool,
    pub show_hidden_things: bool,
}

impl On {
    /// Whether any of them is on: without one, no name surface is hooked.
    pub fn any(self) -> bool {
        self.show_me_your_name || self.force_owner_crown || self.show_hidden_things
    }
}

/// A mark drawn after a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// The server owner's crown (ForceOwnerCrown).
    Crown,
    /// The member is timed out (ShowHiddenThings).
    Timeout,
}

impl Icon {
    /// The glyph drawn for the icon: text, not the client's own image.
    pub fn glyph(self) -> &'static str {
        match self {
            Icon::Crown => "👑",
            Icon::Timeout => "⏱",
        }
    }
}

/// What the plugins change about one name; empty leaves the client's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameStyle {
    /// Marks after the name, in order.
    pub icons: Vec<Icon>,
}

impl NameStyle {
    /// Whether nothing changes.
    pub fn is_plain(&self) -> bool {
        self.icons.is_empty()
    }
}

/// The plugins' models a name reads.
#[derive(Clone, Copy)]
pub struct Models<'a> {
    pub names: &'a Names,
    pub hidden: &'a Hidden,
}

/// What the plugins that were on at start change about `user`'s name at `place`, on server
/// `guild` (`None` outside one). A user the models never saw is left as the client draws them.
pub fn style(models: Models<'_>, on: On, place: Place, guild: Option<u64>, user: u64) -> NameStyle {
    let mut style = NameStyle::default();
    if on.force_owner_crown
        && place == Place::MemberList
        && let Some(guild) = guild
        && models.names.owner(guild).is_none()
    {
        // No crown can be drawn on this server's list: say why, once.
        crate::hooks::open_server::owner_unknown(guild, models.names.owner_missing(guild));
        // The proxy reads REST answers too; ask it, off this thread, once per server.
        #[cfg(not(test))]
        crate::owner_fetch::want(guild);
    }
    if on.force_owner_crown && force_owner_crown::crown(models.names, place, guild, user) {
        style.icons.push(Icon::Crown);
    }
    if on.show_hidden_things
        && place == Place::MemberList
        && guild.is_some_and(|guild| models.hidden.timed_out(guild, user))
    {
        style.icons.push(Icon::Timeout);
    }
    style
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::Val;

    const G: u64 = 100_000_000_000_000_001;
    const BOB: u64 = 200_000_000_000_000_002;
    const STRANGER: u64 = 200_000_000_000_000_009;

    fn names() -> Names {
        let names = Names::default();
        let json = format!(
            r#"{{"id":"{G}","owner_id":"{BOB}",
               "roles":[{{"id":"301","color":16711680,"position":1}}],
               "members":[{{"user":{{"id":"{BOB}","username":"bob"}},"nick":"Bobby","roles":["301"]}}]}}"#
        );
        let payload = Val::from_json(serde_json::from_str(&json).unwrap());
        names.observe("GUILD_CREATE", &payload);
        names
    }

    const ALL: On = On {
        show_me_your_name: true,
        force_owner_crown: true,
        show_hidden_things: true,
    };

    fn models<'a>(names: &'a Names, hidden: &'a Hidden) -> Models<'a> {
        Models { names, hidden }
    }

    /// BOB is timed out in G until 2999.
    fn hidden() -> std::sync::Arc<Hidden> {
        use phoecord_core::{Event, Plugin};
        use phoecord_plugins::show_hidden_things::ShowHiddenThings;
        let model = std::sync::Arc::new(Hidden::default());
        let plugin = ShowHiddenThings::with_model(model.clone());
        let json = format!(
            r#"{{"d":{{"guild_id":"{G}","user":{{"id":"{BOB}"}},
               "communication_disabled_until":"2999-01-01T00:00:00+00:00"}}}}"#
        );
        let mut payload = Val::from_json(serde_json::from_str(&json).unwrap());
        plugin.on_event(
            &mut phoecord_plugin_runtime::NullHost::default(),
            Event::Dispatch {
                name: "GUILD_MEMBER_UPDATE",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        model
    }

    #[test]
    fn each_place_gets_what_its_plugins_change() {
        let names = names();
        let hidden = hidden();
        // ShowMeYourName changes the traffic, not the drawing; the client colours an author.
        assert!(style(models(&names, &hidden), ALL, Place::Chat, Some(G), BOB).is_plain());

        assert!(style(models(&names, &hidden), ALL, Place::Mention, Some(G), BOB).is_plain());

        let list = style(
            models(&names, &hidden),
            ALL,
            Place::MemberList,
            Some(G),
            BOB,
        );
        assert_eq!(list.icons, [Icon::Crown, Icon::Timeout]);
        assert!(
            style(models(&names, &hidden), ALL, Place::MemberList, None, BOB).is_plain(),
            "no server, no timeout"
        );

        assert!(style(models(&names, &hidden), ALL, Place::DmHeader, None, BOB).is_plain());
    }

    #[test]
    fn plugins_that_were_off_and_users_never_seen_change_nothing() {
        let names = names();
        let hidden = hidden();
        for place in [Place::Chat, Place::Mention, Place::MemberList] {
            assert!(style(models(&names, &hidden), On::default(), place, Some(G), BOB).is_plain());
            assert!(style(models(&names, &hidden), ALL, place, Some(G), STRANGER).is_plain());
        }
        assert!(!On::default().any());
        assert!(ALL.any());
    }
}
