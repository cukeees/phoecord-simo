//! The last profile answers the client got, for the loader: on the proxy transport it never sees
//! them, and its profile sections (ShowConnections, GlobalBadges) are made from them.

use phoecord_core::Val;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

/// The most users kept; the one answered longest ago goes first.
const MAX_USERS: usize = 64;
/// What of an answer the loader's sections use.
const KEPT: [&str; 3] = ["user", "connected_accounts", "badges"];

struct Entry {
    user: u64,
    url: String,
    body: String,
}

static CACHE: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());

/// The user of `/users/{id}/profile`.
fn profile_user(path: &str) -> Option<u64> {
    path.trim_end_matches('/')
        .strip_suffix("/profile")?
        .rsplit_once("/users/")?
        .1
        .parse()
        .ok()
}

/// Keeps `answer` (as the plugins left it) when `path` is a profile's.
pub fn remember(path: &str, query: Option<&str>, answer: &Val) {
    let Some(user) = profile_user(path) else {
        return;
    };
    let mut kept = Val::map();
    for key in KEPT {
        if let Some(value) = answer.get(key) {
            kept.set(key, value.clone());
        }
    }
    // The Nitro theme's colours, which the sections' text is made readable on.
    for key in ["user_profile", "guild_member_profile"] {
        if let Some(colors) = answer.at(&[key, "theme_colors"]) {
            let mut only_colors = Val::map();
            only_colors.set("theme_colors", colors.clone());
            kept.set(key, only_colors);
        }
    }
    // The `user` object only has to say whose it is.
    let mut only_id = Val::map();
    if let Some(id) = answer.str_at(&["user", "id"]) {
        only_id.set("id", Val::Str(id.to_string()));
    }
    kept.set("user", only_id);
    let query = query.map(|q| format!("?{q}")).unwrap_or_default();
    let entry = Entry {
        user,
        url: format!("https://discord.com/api/v9/users/{user}/profile{query}"),
        body: kept.to_json().to_string(),
    };
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    cache.retain(|e| e.user != user);
    cache.push_back(entry);
    if cache.len() > MAX_USERS {
        cache.pop_front();
    }
}

/// The URL and body kept for `user`.
pub fn get(user: u64) -> Option<(String, String)> {
    let cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let e = cache.iter().find(|e| e.user == user)?;
    Some((e.url.clone(), e.body.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn val(s: &str) -> Val {
        Val::from_json(serde_json::from_str(s).unwrap())
    }

    #[test]
    fn keeps_what_the_sections_use_of_a_profile_answer() {
        let body = val(
            r#"{"user":{"id":"918273","username":"x"},"connected_accounts":[1],"mutual_guilds":[2]}"#,
        );
        remember("/api/v9/users/918273/profile", Some("guild_id=3"), &body);
        let (url, kept) = get(918273).unwrap();
        assert_eq!(
            url,
            "https://discord.com/api/v9/users/918273/profile?guild_id=3"
        );
        assert_eq!(
            val(&kept),
            val(r#"{"user":{"id":"918273"},"connected_accounts":[1]}"#)
        );
        // The profile's own colours stay, without the bio beside them.
        let themed = val(
            r#"{"user":{"id":"918275"},"user_profile":{"bio":"b","theme_colors":[1,2]},"guild_member_profile":{"theme_colors":null}}"#,
        );
        remember("/api/v9/users/918275/profile", None, &themed);
        assert_eq!(
            val(&get(918275).unwrap().1),
            val(
                r#"{"user":{"id":"918275"},"user_profile":{"theme_colors":[1,2]},"guild_member_profile":{"theme_colors":null}}"#
            )
        );
        remember("/api/v9/users/918274/notes", None, &body);
        assert_eq!(get(918274), None);
    }
}
