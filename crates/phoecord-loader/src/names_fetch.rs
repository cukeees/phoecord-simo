//! What the observer's models missed of the logins (servers, roles, nicknames; your friends' ids
//! for QuickSwitcherFilter), asked of the proxy once.
//!
//! On the first start of a build (after a Discord or PhoeCord update) the structural locators run
//! for many seconds, and the read-only gateway hook goes in after the accounts' `READY`s have
//! passed. The proxy's plugins read each dispatch before the client gets it, so its answer to a
//! `names.get` sent once the hook is in covers every dispatch the hook missed.

use crate::ipc::{CONNECT_DELAYS_MS, Msg};
use crate::log::Logger;
use phoecord_plugins::names::{Fact, Names, shared_names};
use phoecord_plugins::quick_switcher_filter::{self, Friends, shared_friends};
use std::fmt;
use std::io;
use std::time::Duration;

/// How much an answer told, for the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Told {
    pub accounts: usize,
    pub servers: usize,
    pub roles: usize,
    pub members: usize,
    pub users: usize,
}

impl Told {
    fn count(&mut self, fact: &Fact) {
        match fact {
            Fact::Account { .. } => self.accounts += 1,
            Fact::Server { roles, .. } => {
                self.servers += 1;
                self.roles += roles.len();
            }
            Fact::Member { .. } => self.members += 1,
            Fact::User { .. } => self.users += 1,
        }
    }
}

impl fmt::Display for Told {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} account(s), {} server(s), {} role(s), {} member(s), {} user(s)",
            self.accounts, self.servers, self.roles, self.members, self.users
        )
    }
}

/// Asks the proxy on pipe `pipe` and puts its answer into `names` and `friends`, where it only
/// fills gaps. An answer cut short changes nothing. An older proxy closes the connection: an
/// error.
pub fn ask(pipe: &str, names: &Names, friends: &Friends) -> io::Result<Told> {
    let lines = crate::pipe::request_until(pipe, &Msg::NamesGet { id: 1 }, |m| {
        !matches!(m, Msg::NamesValue { more: true, .. })
    })?;
    let mut told = Told::default();
    for line in lines {
        let Msg::NamesValue { facts, .. } = line else {
            return Err(io::Error::other("not an answer to names.get"));
        };
        let of_friends = facts
            .iter()
            .filter_map(|f| serde_json::from_value(f.clone()).ok())
            .collect::<Vec<quick_switcher_filter::Told>>();
        friends.learn(&of_friends);
        let facts: Vec<Fact> = facts
            .into_iter()
            .filter_map(|f| serde_json::from_value(f).ok())
            .collect();
        facts.iter().for_each(|f| told.count(f));
        // A line at a time, so a drawing thread never waits for the whole answer.
        names.learn(&facts);
    }
    Ok(told)
}

/// Asks on a thread of its own, a few times while the proxy does not answer. Call it once the
/// gateway hook is in, not before.
pub fn start() {
    let log = |line: &str| Logger::from_env().log(line);
    let spawned = std::thread::Builder::new()
        .name("phoecord-names".into())
        .spawn(move || {
            let mut last = None;
            for delay in CONNECT_DELAYS_MS {
                std::thread::sleep(Duration::from_millis(delay));
                match crate::pipe::current_pipe_name()
                    .and_then(|n| ask(&n, &shared_names(), &shared_friends()))
                {
                    Ok(told) => {
                        return log(&format!("gateway observer: names from the proxy: {told}"));
                    }
                    Err(e) => last = Some(e),
                }
            }
            if let Some(e) = last {
                log(&format!("gateway observer: no names from the proxy ({e})"));
            }
        });
    if let Err(e) = spawned {
        log(&format!("gateway observer: no names thread ({e})"));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::ipc;
    use phoecord_core::Val;
    use std::io::{BufRead, BufReader, Write};

    fn ready(user: u64, server: u64) -> Val {
        Val::from_json(serde_json::json!({
            "user": { "id": user.to_string(), "username": "me" },
            "guilds": [{
                "id": server.to_string(),
                "owner_id": user.to_string(),
                "roles": [{ "id": (server + 1).to_string(), "color": 255, "position": 1 }],
                "members": [{
                    "user": { "id": user.to_string(), "username": "me" },
                    "nick": format!("nick {server}"),
                    "roles": [(server + 1).to_string()],
                }],
            }],
        }))
    }

    /// A proxy that reads one line and answers with `lines`, then closes.
    fn proxy(tag: &str, lines: Vec<Msg>) -> (String, std::thread::JoinHandle<()>) {
        let name = format!(r"\\.\pipe\phoecord-names-{tag}-{}", std::process::id());
        let mut server = crate::pipe::PipeServer::bind(&name).unwrap();
        let served = std::thread::spawn(move || {
            let conn = server.accept().unwrap();
            let mut asked = String::new();
            BufReader::new(&conn).read_line(&mut asked).unwrap();
            assert_eq!(
                ipc::decode_line(asked.as_bytes()).unwrap(),
                Msg::NamesGet { id: 1 }
            );
            for line in &lines {
                (&conn).write_all(&ipc::encode_line(line).unwrap()).unwrap();
            }
            // The client reads all of an answer before the pipe goes; an older proxy just closes.
            if !lines.is_empty() {
                let _ = BufReader::new(&conn).read_line(&mut asked);
            }
        });
        (name, served)
    }

    #[test]
    fn an_observer_that_missed_every_ready_gets_both_accounts() {
        let told = Names::default();
        told.observe("READY", &ready(101, 11));
        told.observe("READY", &ready(202, 22));
        let mut facts: Vec<_> = told
            .facts()
            .iter()
            .map(|f| serde_json::to_value(f).unwrap())
            .collect();
        let friends = Friends::default();
        let mut known = ready(101, 11);
        let list = serde_json::json!([{ "id": "5", "type": 1 }, { "id": "6", "type": 2 }]);
        known.set("relationships", Val::from_json(list));
        friends.observe("READY", &known, None);
        let friends = friends.told();
        facts.extend(friends.iter().map(|f| serde_json::to_value(f).unwrap()));
        // A kind a newer proxy may add.
        facts.push(serde_json::json!({ "later": { "id": 1 } }));
        // One fact a line: what a big answer looks like.
        let n = facts.len();
        let lines = facts.into_iter().enumerate().map(|(i, f)| Msg::NamesValue {
            id: 1,
            facts: vec![f],
            more: i + 1 < n,
        });
        let (name, served) = proxy("both", lines.collect());
        let late = Names::default();
        let late_friends = Friends::default();
        let got = ask(&name, &late, &late_friends).unwrap();
        served.join().unwrap();
        assert!(late_friends.is_friend(5) && !late_friends.is_friend(6));
        assert_eq!(
            got.to_string(),
            "2 account(s), 2 server(s), 2 role(s), 2 member(s), 2 user(s)"
        );
        for (user, server) in [(101, 11), (202, 22)] {
            assert_eq!(late.owner(server), Some(user));
            assert_eq!(late.role_color(server, user), Some(255));
            assert_eq!(late.role_color_anywhere(server + 1), Some(255));
            let who = late.who(Some(server), user).unwrap();
            assert_eq!(who.shown(), format!("nick {server}"));
        }
    }

    #[test]
    fn an_older_proxy_closes_the_connection_and_the_model_stays_as_it_was() {
        let (name, served) = proxy("older", Vec::new());
        let names = Names::default();
        names.observe("READY", &ready(101, 11));
        assert!(ask(&name, &names, &Friends::default()).is_err());
        served.join().unwrap();
        assert_eq!(names.owner(11), Some(101));
    }
}
