//! GifNames: name your GIFs, then `:name:` in a message sends them (ported plugin, 2.4.27).
//!
//! The library is a name to link table kept in the plugin's store. `/phoecord gifname` manages it
//! (`action` save, remove, list or show, with `name` and `url`). With `replace` on (the default),
//! every `:name:` in a message you send or edit becomes the GIF's link, with a space kept on each
//! side, so Discord embeds the GIF; a custom emoji (`<:name:id>`) and a name that is not in the
//! library are left alone. Names are 1 to 32 letters, digits, `_` or `-`, kept lower case.
//!
//! Not ported: the library page, the "Name This GIF" entries on a message and in the GIF picker,
//! and the `:` autocomplete (they are Phase 2 UI).
//!
//! `[plugins.gif_names]`, off by default.

use crate::commands::{Args, FnCmd, Subcommand};
use phoecord_core::route::message_route_channel;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

const PLUGIN_ID: &str = "gif_names";
const KV_GIFS: &str = "gifs";
const LONGEST_NAME: usize = 32;

/// The library, sorted by name.
type Library = Vec<(String, String)>;

/// The name as saved, or why it cannot be one.
fn clean(name: &str) -> Result<String, &'static str> {
    let name = name.trim().trim_matches(':').to_lowercase();
    if name.is_empty() {
        return Err("gif_names-name-empty");
    }
    if name.len() > LONGEST_NAME {
        return Err("gif_names-name-long");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Err("gif_names-name-chars");
    }
    Ok(name)
}

fn is_link(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url.contains(char::is_whitespace)
}

fn lookup<'a>(gifs: &'a Library, name: &str) -> Option<&'a str> {
    let name = name.to_ascii_lowercase();
    gifs.iter()
        .find(|(n, _)| *n == name)
        .map(|(_, url)| url.as_str())
}

fn load(host: &dyn Host) -> Library {
    let Some(Val::Map(fields)) = host.kv_get(KV_GIFS) else {
        return Vec::new();
    };
    let mut gifs: Library = fields
        .iter()
        .filter_map(|(k, v)| Some((k.as_str()?.to_string(), v.as_str()?.to_string())))
        .collect();
    gifs.sort();
    gifs
}

fn store(host: &mut dyn Host, gifs: &Library) {
    let map = gifs
        .iter()
        .map(|(n, u)| (Val::Str(n.clone()), Val::Str(u.clone())))
        .collect();
    host.kv_set(KV_GIFS, Val::Map(map));
}

/// `text` with every `:name:` of the library replaced by its link.
fn replace_names(text: &str, gifs: &Library) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(':') {
        let after = &rest[start + 1..];
        let end = after.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')));
        let emoji = rest[..start].ends_with('<') || rest[..start].ends_with("<a");
        let found = end
            .filter(|&end| end > 0 && after[end..].starts_with(':') && !emoji)
            .and_then(|end| lookup(gifs, &after[..end]).map(|url| (url, end)));
        match found {
            Some((url, end)) => {
                out.push_str(&rest[..start]);
                if out.chars().next_back().is_some_and(|c| !c.is_whitespace()) {
                    out.push(' ');
                }
                out.push_str(url);
                rest = &after[end + 1..];
                if rest.chars().next().is_some_and(|c| !c.is_whitespace()) {
                    out.push(' ');
                }
            }
            None => {
                out.push_str(&rest[..=start]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `POST /channels/{id}/messages` or `PATCH /channels/{id}/messages/{id}`.
fn is_message_send(method: &str, route: &str) -> bool {
    match method {
        "POST" => {
            message_route_channel(route).is_some() && route.trim_matches('/').ends_with("messages")
        }
        "PATCH" => {
            message_route_channel(route).is_some() && !route.trim_matches('/').ends_with("messages")
        }
        _ => false,
    }
}

pub struct GifNames {
    manifest: Manifest,
}

impl GifNames {
    pub fn new() -> GifNames {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "GifNames",
            env!("CARGO_PKG_VERSION"),
            "Name your GIFs so :name: in a message sends them",
        );
        m.authors = vec!["Cheterin Group".into()];
        GifNames { manifest: m }
    }

    /// `/phoecord gifname`. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        FnCmd::new(
            PLUGIN_ID,
            "gifname",
            "Name your GIFs so :name: in a message sends them",
            manage,
        )
        .option("action", "save, remove, list or show", true)
        .option("name", "the GIF's name", false)
        .option("url", "the GIF's link (save)", false)
        .boxed()
    }
}

impl Default for GifNames {
    fn default() -> Self {
        Self::new()
    }
}

fn manage(host: &mut dyn Host, args: &Args) -> String {
    let mut gifs = load(host);
    let action = args.get("action").unwrap_or("").to_ascii_lowercase();
    let name = args.get("name").unwrap_or("");
    match action.as_str() {
        "list" => {
            if gifs.is_empty() {
                return host.t("gif_names-none", &[]);
            }
            gifs.iter()
                .map(|(n, u)| format!(":{n}: {u}"))
                .collect::<Vec<_>>()
                .join("\n")
        }
        "show" | "remove" | "save" => {
            let name = match clean(name) {
                Ok(n) => n,
                Err(key) => return host.t(key, &[]),
            };
            match action.as_str() {
                "show" => match lookup(&gifs, &name) {
                    Some(url) => url.to_string(),
                    None => host.t("gif_names-missing", &[("name", &name)]),
                },
                "remove" => {
                    let before = gifs.len();
                    gifs.retain(|(n, _)| *n != name);
                    if gifs.len() == before {
                        return host.t("gif_names-missing", &[("name", &name)]);
                    }
                    store(host, &gifs);
                    host.t("gif_names-removed", &[("name", &name)])
                }
                _ => {
                    let url = args.get("url").unwrap_or("").trim();
                    if !is_link(url) {
                        return host.t("gif_names-need-url", &[]);
                    }
                    let replaced = gifs.iter().any(|(n, _)| *n == name);
                    gifs.retain(|(n, _)| *n != name);
                    gifs.push((name.clone(), url.to_string()));
                    gifs.sort();
                    store(host, &gifs);
                    host.t(
                        if replaced {
                            "gif_names-replaced"
                        } else {
                            "gif_names-saved"
                        },
                        &[("name", &name)],
                    )
                }
            }
        }
        _ => host.t("gif_names-bad-action", &[("action", &action)]),
    }
}

impl Plugin for GifNames {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestRequest { method, route } if is_message_send(method, route))
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::RestRequest {
            method,
            route,
            body: Some(body),
        } = event
        else {
            return Verdict::Pass;
        };
        if !is_message_send(method, route)
            || host.setting("replace").and_then(|v| v.as_bool()) == Some(false)
        {
            return Verdict::Pass;
        }
        let Some(content) = body.get_mut("content") else {
            return Verdict::Pass;
        };
        let Some(old) = content.as_str() else {
            return Verdict::Pass;
        };
        if !old.contains(':') {
            return Verdict::Pass;
        }
        let new = replace_names(old, &load(host));
        if new == old {
            return Verdict::Pass;
        }
        *content = content.str_like(&new);
        Verdict::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn library() -> Library {
        vec![
            ("jolly".to_string(), "https://tenor.com/jolly".to_string()),
            ("no-way".to_string(), "https://x.test/a.gif".to_string()),
        ]
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean(" :Jolly: "), Ok("jolly".to_string()));
        assert_eq!(clean(""), Err("gif_names-name-empty"));
        assert_eq!(clean("a b"), Err("gif_names-name-chars"));
        assert_eq!(clean(&"x".repeat(33)), Err("gif_names-name-long"));
    }

    #[test]
    fn a_name_becomes_its_link_with_spaces_kept() {
        let g = library();
        assert_eq!(
            replace_names("look:jolly:now", &g),
            "look https://tenor.com/jolly now"
        );
        assert_eq!(replace_names(":jolly:", &g), "https://tenor.com/jolly");
        assert_eq!(
            replace_names("a :JOLLY: b :no-way:", &g),
            "a  https://tenor.com/jolly  b https://x.test/a.gif".replace("  ", " ")
        );
    }

    #[test]
    fn emoji_unknown_names_and_plain_colons_stay() {
        let g = library();
        assert_eq!(replace_names("<:jolly:123>", &g), "<:jolly:123>");
        assert_eq!(replace_names("<a:jolly:123>", &g), "<a:jolly:123>");
        assert_eq!(replace_names(":nope: 12:30 ::", &g), ":nope: 12:30 ::");
    }

    #[test]
    fn only_message_sends_and_edits_match() {
        assert!(is_message_send("POST", "/channels/1/messages"));
        assert!(is_message_send("PATCH", "/channels/1/messages/2"));
        assert!(!is_message_send("GET", "/channels/1/messages"));
        assert!(!is_message_send("POST", "/channels/1/typing"));
    }

    fn send(p: &GifNames, h: &mut Rec, route: &str, content: &str) -> (Verdict, String) {
        let mut body = j(&format!(r#"{{"content":"{content}"}}"#));
        let v = p.on_event(
            h,
            Event::RestRequest {
                method: "POST",
                route,
                body: Some(&mut body),
            },
        );
        (v, body.str_at(&["content"]).unwrap_or("").to_string())
    }

    #[test]
    fn the_library_round_trips_through_the_command_and_the_send() {
        let p = GifNames::new();
        let mut h = Rec::default();
        let run = |h: &mut Rec, action: &str, name: &str, url: &str| {
            p.command().run(
                h,
                &Args {
                    options: vec![
                        ("action".into(), action.into()),
                        ("name".into(), name.into()),
                        ("url".into(), url.into()),
                    ],
                },
            )
        };
        assert_eq!(
            run(&mut h, "save", "Jolly", "nope"),
            "Give a link starting with https:// as `url`."
        );
        assert_eq!(
            run(&mut h, "save", "Jolly", "https://tenor.com/jolly"),
            "Saved :jolly:."
        );
        assert_eq!(run(&mut h, "show", "jolly", ""), "https://tenor.com/jolly");
        let (v, text) = send(&p, &mut h, "/channels/9/messages", "hi :jolly:");
        assert_eq!(v, Verdict::Changed);
        assert_eq!(text, "hi https://tenor.com/jolly");
        assert_eq!(run(&mut h, "remove", "jolly", ""), "Removed :jolly:.");
        let (v, text) = send(&p, &mut h, "/channels/9/messages", "hi :jolly:");
        assert_eq!((v, text.as_str()), (Verdict::Pass, "hi :jolly:"));
    }
}
