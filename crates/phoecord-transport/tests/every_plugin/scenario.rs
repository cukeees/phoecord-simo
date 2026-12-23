//! A day in a client, in the shape Discord's frames and answers were recorded in
//! (`tests/fixtures/phoenix`), with invented ids, names and texts.

use phoecord_core::Val;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

/// A snowflake whose lower 22 bits are free, so every id below is of the same millisecond.
const BASE: u64 = 1_300_000_000_000_000_000 >> 22 << 22;
const PER_CAST: u64 = 64;

/// Who and what a scenario is about. Each cast has ids of its own: the plugins keep some state for
/// the whole process, and no test may see another's.
#[derive(Clone, Copy)]
pub struct Cast(u64);

impl Cast {
    pub fn new() -> Cast {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!((n + 1) * PER_CAST < 1 << 22, "more casts than ids");
        Cast(BASE + n * PER_CAST)
    }
    pub fn id(self, n: u64) -> u64 {
        assert!(n < PER_CAST);
        self.0 + n
    }
    pub fn me(self) -> u64 {
        self.id(1)
    }
    pub fn friend(self) -> u64 {
        self.id(2)
    }
    pub fn other(self) -> u64 {
        self.id(3)
    }
    pub fn guild(self) -> u64 {
        self.id(10)
    }
    pub fn text(self) -> u64 {
        self.id(11)
    }
    pub fn voice(self) -> u64 {
        self.id(12)
    }
    pub fn dm(self) -> u64 {
        self.id(14)
    }
    pub fn group(self) -> u64 {
        self.id(15)
    }
    pub fn role(self) -> u64 {
        self.id(20)
    }

    /// `text` with this cast's ids written as `#n`, so that two casts' results compare.
    pub fn anonymous(self, text: &str) -> String {
        let text = &text.replace(&self.token(), "TOKEN");
        let mut out = String::with_capacity(text.len());
        let mut digits = String::new();
        for c in text.chars().chain(['\0']) {
            if c.is_ascii_digit() {
                digits.push(c);
                continue;
            }
            match digits.parse::<u64>() {
                Ok(n) if (self.0..self.0 + PER_CAST).contains(&n) => {
                    out.push_str(&format!("#{}", n - self.0));
                }
                _ => out.push_str(&digits),
            }
            digits.clear();
            if c != '\0' {
                out.push(c);
            }
        }
        out
    }
}

/// One thing that happens, as a transport hands it to the engine.
#[derive(Clone, Debug)]
pub enum Step {
    Dispatch(&'static str, Value),
    Send(i64, Value),
    Request(&'static str, String, Option<&'static str>, Option<Value>),
    Response(&'static str, String, Option<&'static str>, Value),
    /// Every timer that is pending fires.
    Timers,
}

fn s(id: u64) -> String {
    id.to_string()
}

fn user(id: u64, name: &str) -> Value {
    json!({"id": s(id), "username": name, "global_name": format!("{name} G"), "discriminator": "0",
           "avatar": "a1b2c3d4e5f60718293a4b5c6d7e8f90", "bot": false, "public_flags": 64,
           "avatar_decoration_data": null, "primary_guild": null})
}

/// Words that may never leave a plugin for the log.
pub const SECRETS: &[&str] = &["Zanzibar", "Quokka", "Marzipan", "Tangerine"];

impl Cast {
    pub fn token(self) -> String {
        const SET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for part in s(self.me()).as_bytes().chunks(3) {
            let n = part.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - part.len()));
            for i in 0..=part.len() {
                out.push(SET[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        format!("{out}.not.real")
    }

    fn channels(self) -> Value {
        json!([
            {"id": s(self.id(13)), "type": 4, "name": "category", "position": 0, "permission_overwrites": []},
            {"id": s(self.text()), "type": 0, "name": "general", "position": 1, "topic": "topic",
             "parent_id": s(self.id(13)), "last_message_id": s(self.id(29)), "rate_limit_per_user": 0,
             "permission_overwrites": [{"id": s(self.guild()), "type": 0, "allow": "0", "deny": "1024"}]},
            {"id": s(self.voice()), "type": 2, "name": "voice", "position": 2, "bitrate": 64000,
             "user_limit": 0, "permission_overwrites": []},
        ])
    }

    pub fn guild_create(self) -> Value {
        json!({"id": s(self.guild()), "name": "Server", "owner_id": s(self.other()), "member_count": 3,
               "icon": null, "joined_at": "2025-01-01T00:00:00+00:00", "large": false, "premium_tier": 0,
               "features": [], "threads": [], "stickers": [], "channels": self.channels(),
               "roles": [
                   {"id": s(self.guild()), "name": "@everyone", "permissions": "1071698660929", "position": 0,
                    "color": 0, "colors": {"primary_color": 0}, "hoist": false, "managed": false, "mentionable": false},
                   {"id": s(self.role()), "name": "Role", "permissions": "8", "position": 1, "color": 1752220,
                    "colors": {"primary_color": 1752220}, "hoist": true, "managed": false, "mentionable": true}],
               "emojis": [{"id": s(self.id(21)), "name": "blob", "animated": false, "available": true, "roles": []}],
               "members": [self.member(self.me(), "Me"), self.member(self.other(), "Other")],
               "voice_states": [{"user_id": s(self.other()), "channel_id": s(self.voice()), "session_id": "v",
                    "deaf": false, "mute": false, "self_deaf": false, "self_mute": true, "self_video": false,
                    "suppress": false}],
               "presences": [{"user": {"id": s(self.other())}, "status": "online", "client_status": {"mobile": "online"},
                    "activities": []}]})
    }

    fn member(self, id: u64, name: &str) -> Value {
        json!({"user": user(id, name), "nick": format!("{name} nick"), "roles": [s(self.role())], "flags": 0,
               "joined_at": "2025-01-01T00:00:00+00:00", "premium_since": null, "pending": false,
               "communication_disabled_until": null, "deaf": false, "mute": false, "avatar": null})
    }

    pub fn ready(self) -> Value {
        json!({"v": 9, "session_id": "session", "user": {"id": s(self.me()), "username": "me", "global_name": "Me G",
                    "discriminator": "0", "avatar": null, "premium_type": 0, "flags": 0, "verified": true, "locale": "en-US"},
               "guilds": [self.guild_create()],
               "private_channels": [
                   {"id": s(self.dm()), "type": 1, "recipients": [user(self.friend(), "friend")], "last_message_id": s(self.id(28))},
                   {"id": s(self.group()), "type": 3, "name": "Group", "owner_id": s(self.friend()),
                    "recipients": [user(self.friend(), "friend"), user(self.other(), "other")], "last_message_id": null}],
               "relationships": [
                   {"id": s(self.friend()), "type": 1, "user": user(self.friend(), "friend"), "nickname": null,
                    "since": "2025-01-01T00:00:00+00:00"},
                   {"id": s(self.id(4)), "type": 2, "user": user(self.id(4), "blocked"), "nickname": null},
                   {"id": s(self.id(5)), "type": 3, "user": user(self.id(5), "asks"), "nickname": null}],
               "users": [user(self.friend(), "friend"), user(self.other(), "other")],
               "read_state": {"version": 1, "partial": false, "entries": [
                   {"id": s(self.text()), "last_message_id": s(self.id(27)), "mention_count": 1, "read_state_type": 0}]},
               "user_guild_settings": {"version": 1, "partial": false, "entries": [
                   {"guild_id": s(self.guild()), "muted": false, "message_notifications": 0, "channel_overrides": []}]},
               "sessions": [{"session_id": "session", "status": "online", "client_info": {"client": "desktop", "os": "windows", "version": 0},
                    "activities": []}],
               "experiments": [], "guild_experiments": [], "user_settings_proto": "", "presences": [],
               "merged_members": [], "connected_accounts": [], "tutorial": null})
    }

    /// A message of `author` in `channel`; `text` goes into its content.
    pub fn message(self, id: u64, author: u64, channel: u64, text: &str) -> Value {
        let mut m = json!({"id": s(id), "channel_id": s(channel), "type": 0, "tts": false, "pinned": false, "flags": 0,
               "timestamp": "2026-12-22T03:04:05.678000+00:00", "edited_timestamp": null, "content": text,
               "author": user(author, "writer"), "mentions": [user(self.me(), "me")], "mention_roles": [],
               "mention_everyone": false, "attachments": [], "embeds": [], "components": [], "nonce": s(self.id(60))});
        if channel == self.text() {
            m["guild_id"] = json!(s(self.guild()));
            m["channel_type"] = json!(0);
            m["member"] = json!({"nick": "Writer nick", "roles": [s(self.role())], "flags": 0, "mute": false, "deaf": false,
                                 "joined_at": "2025-01-01T00:00:00+00:00", "communication_disabled_until": null});
        }
        m
    }

    fn rich_message(self) -> Value {
        let text = format!(
            "Zanzibar <@{}> ```rust\nfn main() {{}}\n``` ||spoiler|| <:blob:{}> https://example.com/?utm_source=x \
             https://discord.com/channels/{}/{}/{} https://www.youtube.com/watch?v=dQw4w9WgXcQ `10:00`",
            self.me(),
            self.id(21),
            self.guild(),
            self.text(),
            self.id(30)
        );
        let mut m = self.message(self.id(31), self.other(), self.text(), &text);
        m["attachments"] = json!([{"id": s(self.id(40)), "filename": "image.png", "size": 1234, "width": 64, "height": 64,
            "content_type": "image/png", "url": "https://cdn.discordapp.com/attachments/1/2/image.png",
            "proxy_url": "https://media.discordapp.net/attachments/1/2/image.png"},
            {"id": s(self.id(41)), "filename": "notes.txt", "size": 12, "content_type": "text/plain; charset=utf-8",
             "url": "https://cdn.discordapp.com/attachments/1/3/notes.txt", "proxy_url": "https://media.discordapp.net/attachments/1/3/notes.txt"}]);
        m["embeds"] = json!([{"type": "video", "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "title": "Title",
            "description": "Quokka", "color": 1752220, "provider": {"name": "YouTube", "url": "https://www.youtube.com"},
            "author": {"name": "Channel", "url": "https://www.youtube.com/channel/x"}, "fields": [],
            "thumbnail": {"url": "https://i.ytimg.com/vi/dQw4w9WgXcQ/maxresdefault.jpg", "proxy_url": "https://images-ext-1.discordapp.net/x", "width": 64, "height": 64},
            "video": {"url": "https://www.youtube.com/embed/dQw4w9WgXcQ", "width": 64, "height": 64}}]);
        m["message_reference"] = json!({"type": 0, "channel_id": s(self.text()), "message_id": s(self.id(30)), "guild_id": s(self.guild())});
        m["type"] = json!(19);
        m["referenced_message"] = self.message(self.id(30), self.me(), self.text(), "Marzipan");
        m["reactions"] = json!([{"emoji": {"id": null, "name": "👍"}, "count": 1, "me": false, "burst_count": 0, "me_burst": false}]);
        m
    }

    /// What the gateway brings after the login.
    pub fn events(self) -> Vec<Step> {
        use Step::{Dispatch as D, Timers};
        let place = |extra: Value| {
            let mut v = json!({"channel_id": s(self.text()), "guild_id": s(self.guild())});
            let map = v.as_object_mut().unwrap();
            map.extend(extra.as_object().unwrap().clone());
            v
        };
        let mut edited = self.message(self.id(30), self.other(), self.text(), "Zanzibar edited");
        edited["edited_timestamp"] = json!("2026-12-22T03:05:05.678000+00:00");
        let me_in_voice = |channel: Value| {
            json!({"user_id": s(self.me()), "guild_id": s(self.guild()), "channel_id": channel, "session_id": "session",
                   "deaf": false, "mute": false, "self_deaf": false, "self_mute": false, "self_video": false,
                   "suppress": false, "member": self.member(self.me(), "Me")})
        };
        vec![
            D(
                "READY_SUPPLEMENTAL",
                json!({"guilds": [{"id": s(self.guild()), "voice_states": []}], "merged_members": [[]],
                "merged_presences": {"guilds": [[]], "friends": [{"user_id": s(self.friend()), "status": "idle",
                    "client_status": {"web": "idle"}, "activities": []}]}, "lazy_private_channels": []}),
            ),
            D(
                "SESSIONS_REPLACE",
                json!([{"session_id": "session", "status": "online", "active": true,
                "client_info": {"client": "desktop", "os": "windows", "version": 0}, "activities": [
                    {"type": 2, "name": "Spotify", "id": "spotify:1", "details": "Song", "state": "Artist",
                     "party": {"id": "spotify:1"}, "sync_id": "abc", "timestamps": {"start": 1, "end": 200000},
                     "assets": {"large_image": "spotify:abc", "large_text": "Album"}, "flags": 48, "session_id": "x"}]}]),
            ),
            D(
                "MESSAGE_CREATE",
                self.message(self.id(30), self.other(), self.text(), "Zanzibar plain"),
            ),
            D("MESSAGE_CREATE", self.rich_message()),
            D(
                "MESSAGE_CREATE",
                self.message(self.id(32), self.friend(), self.dm(), "Tangerine in a DM"),
            ),
            D(
                "MESSAGE_CREATE",
                self.message(self.id(33), self.me(), self.text(), "Marzipan of mine"),
            ),
            D(
                "MESSAGE_CREATE",
                self.message(
                    self.id(34),
                    self.id(4),
                    self.text(),
                    "Quokka of a blocked one",
                ),
            ),
            D(
                "MESSAGE_CREATE",
                self.message(
                    self.id(35),
                    self.friend(),
                    self.group(),
                    "Tangerine in a group",
                ),
            ),
            Timers,
            D("MESSAGE_UPDATE", edited),
            D(
                "MESSAGE_REACTION_ADD",
                place(
                    json!({"user_id": s(self.other()), "message_id": s(self.id(30)), "type": 0, "burst": false,
                "emoji": {"id": null, "name": "👍"}, "member": self.member(self.other(), "Other")}),
                ),
            ),
            D(
                "MESSAGE_REACTION_REMOVE",
                place(
                    json!({"user_id": s(self.other()), "message_id": s(self.id(30)), "type": 0,
                "burst": false, "emoji": {"id": null, "name": "👍"}}),
                ),
            ),
            D(
                "TYPING_START",
                place(
                    json!({"user_id": s(self.other()), "timestamp": 1_766_372_645, "member": self.member(self.other(), "Other")}),
                ),
            ),
            D(
                "PRESENCE_UPDATE",
                json!({"user": {"id": s(self.other())}, "guild_id": s(self.guild()), "status": "dnd",
                "client_status": {"desktop": "dnd"}, "activities": [{"type": 0, "name": "Game", "id": "1", "created_at": 1,
                    "application_id": s(self.id(50)), "timestamps": {"start": 1}}]}),
            ),
            D("GUILD_MEMBER_UPDATE", {
                let mut m = self.member(self.other(), "Other");
                m["guild_id"] = json!(s(self.guild()));
                m["communication_disabled_until"] = json!("2099-01-01T00:00:00+00:00");
                m
            }),
            D(
                "GUILD_MEMBERS_CHUNK",
                json!({"guild_id": s(self.guild()), "chunk_index": 0, "chunk_count": 1, "not_found": [],
                "members": [self.member(self.friend(), "Friend")], "presences": []}),
            ),
            D(
                "GUILD_MEMBER_LIST_UPDATE",
                json!({"guild_id": s(self.guild()), "id": "everyone", "online_count": 2, "member_count": 3,
                "groups": [{"id": "online", "count": 2}], "ops": [{"op": "SYNC", "range": [0, 99], "items": [
                    {"group": {"id": "online", "count": 2}}, {"member": self.member(self.other(), "Other")}]}]}),
            ),
            D("VOICE_STATE_UPDATE", me_in_voice(json!(s(self.voice())))),
            D(
                "VOICE_SERVER_UPDATE",
                json!({"guild_id": s(self.guild()), "token": "Tangerine", "endpoint": "voice.example.invalid"}),
            ),
            D(
                "CALL_CREATE",
                json!({"channel_id": s(self.dm()), "message_id": s(self.id(36)), "region": "x",
                "ringing": [s(self.me())], "voice_states": []}),
            ),
            D(
                "CALL_UPDATE",
                json!({"channel_id": s(self.dm()), "message_id": s(self.id(36)), "region": "x", "ringing": []}),
            ),
            D("CALL_DELETE", json!({"channel_id": s(self.dm())})),
            D("VOICE_STATE_UPDATE", me_in_voice(Value::Null)),
            D(
                "CHANNEL_CREATE",
                json!({"id": s(self.id(16)), "type": 0, "name": "new", "guild_id": s(self.guild()), "position": 3, "permission_overwrites": []}),
            ),
            D(
                "CHANNEL_UPDATE",
                json!({"id": s(self.id(16)), "type": 0, "name": "renamed", "guild_id": s(self.guild()), "position": 3, "permission_overwrites": []}),
            ),
            D(
                "THREAD_CREATE",
                json!({"id": s(self.id(17)), "type": 11, "name": "thread", "guild_id": s(self.guild()), "parent_id": s(self.text()),
                "owner_id": s(self.other()), "thread_metadata": {"archived": false, "locked": false, "auto_archive_duration": 60, "archive_timestamp": "2026-12-22T03:04:05+00:00"}}),
            ),
            D(
                "THREAD_LIST_SYNC",
                json!({"guild_id": s(self.guild()), "threads": [], "members": [], "most_recent_messages": []}),
            ),
            D(
                "THREAD_DELETE",
                json!({"id": s(self.id(17)), "type": 11, "guild_id": s(self.guild()), "parent_id": s(self.text())}),
            ),
            D(
                "CHANNEL_DELETE",
                json!({"id": s(self.id(16)), "type": 0, "name": "renamed", "guild_id": s(self.guild()), "position": 3}),
            ),
            D(
                "GUILD_ROLE_UPDATE",
                json!({"guild_id": s(self.guild()), "role": {"id": s(self.role()), "name": "Role 2", "permissions": "0",
                "position": 1, "color": 1, "colors": {"primary_color": 1}, "hoist": false, "managed": false, "mentionable": false}}),
            ),
            D(
                "RELATIONSHIP_ADD",
                json!({"id": s(self.id(6)), "type": 3, "user": user(self.id(6), "newcomer"), "should_notify": true, "nickname": null}),
            ),
            D(
                "RELATIONSHIP_REMOVE",
                json!({"id": s(self.friend()), "type": 1, "nickname": null}),
            ),
            D(
                "CHANNEL_RECIPIENT_REMOVE",
                json!({"channel_id": s(self.group()), "user": user(self.other(), "other")}),
            ),
            D(
                "USER_UPDATE",
                json!({"id": s(self.me()), "username": "me", "global_name": "Renamed", "discriminator": "0", "avatar": null,
                "premium_type": 2, "flags": 0}),
            ),
            D(
                "USER_GUILD_SETTINGS_UPDATE",
                json!({"guild_id": s(self.guild()), "muted": true, "message_notifications": 1, "channel_overrides": []}),
            ),
            D(
                "USER_SETTINGS_PROTO_UPDATE",
                json!({"settings": {"type": 1, "proto": "CgIYAQ=="}, "partial": true}),
            ),
            D(
                "MESSAGE_ACK",
                json!({"channel_id": s(self.text()), "message_id": s(self.id(31)), "version": 2, "mention_count": 0}),
            ),
            D(
                "GUILD_SOUNDBOARD_SOUND_UPDATE",
                json!({"guild_id": s(self.guild()), "sound_id": s(self.id(51)), "name": "sound", "volume": 1.0,
                "emoji_id": null, "emoji_name": null, "available": true, "user_id": s(self.other())}),
            ),
            Timers,
            D("MESSAGE_DELETE", place(json!({"id": s(self.id(30))}))),
            D(
                "MESSAGE_DELETE",
                json!({"id": s(self.id(32)), "channel_id": s(self.dm())}),
            ),
            D(
                "MESSAGE_DELETE_BULK",
                place(json!({"ids": [s(self.id(31)), s(self.id(34))]})),
            ),
            D(
                "GUILD_MEMBER_REMOVE",
                json!({"guild_id": s(self.guild()), "user": user(self.other(), "other")}),
            ),
            D(
                "CHANNEL_RECIPIENT_REMOVE",
                json!({"channel_id": s(self.group()), "user": user(self.me(), "me")}),
            ),
            D(
                "CHANNEL_DELETE",
                json!({"id": s(self.group()), "type": 3, "recipients": []}),
            ),
            Timers,
            D(
                "GUILD_DELETE",
                json!({"id": s(self.guild()), "unavailable": true}),
            ),
            D("GUILD_CREATE", self.guild_create()),
        ]
    }

    /// What the client says and asks.
    pub fn client(self) -> Vec<Step> {
        use Step::{Request as Q, Response as A, Send, Timers};
        let (text, dm, guild) = (self.text(), self.dm(), self.guild());
        let mut sent = json!({"content": "Zanzibar :blob: https://example.com/?utm_source=x sent", "nonce": s(self.id(61)), "tts": false, "flags": 0,
            "message_reference": {"channel_id": s(text), "message_id": s(self.id(30)), "guild_id": s(guild)}});
        sent["attachments"] =
            json!([{"id": "0", "filename": "image.png", "uploaded_filename": "x/image.png"}]);
        let page = json!([
            self.rich_message(),
            self.message(self.id(30), self.other(), text, "Zanzibar plain"),
            self.message(self.id(34), self.id(4), text, "Quokka of a blocked one")
        ]);
        vec![
            Send(
                3,
                json!({"status": "online", "since": 0, "activities": [], "afk": false}),
            ),
            Send(
                4,
                json!({"guild_id": s(guild), "channel_id": s(self.voice()), "self_mute": true, "self_deaf": true, "self_video": false, "flags": 2}),
            ),
            Send(
                14,
                json!({"guild_id": s(guild), "typing": true, "activities": true, "threads": true, "channels": {s(text): [[0, 99]]}}),
            ),
            Q(
                "GET",
                format!("/channels/{text}/messages"),
                Some("limit=50"),
                None,
            ),
            A(
                "GET",
                format!("/channels/{text}/messages"),
                Some("limit=50"),
                page.clone(),
            ),
            A(
                "GET",
                format!("/channels/{dm}/messages"),
                Some("limit=50"),
                json!([self.message(self.id(32), self.friend(), dm, "Tangerine in a DM")]),
            ),
            A("GET", format!("/channels/{text}/pins"), None, page.clone()),
            A(
                "GET",
                format!("/guilds/{guild}/messages/search"),
                Some("content=Zanzibar"),
                json!({"total_results": 1, "messages": [page]}),
            ),
            Q("POST", format!("/channels/{text}/typing"), None, None),
            Q(
                "POST",
                format!("/channels/{text}/messages"),
                None,
                Some(sent.clone()),
            ),
            A(
                "POST",
                format!("/channels/{text}/messages"),
                None,
                self.message(self.id(37), self.me(), text, "Zanzibar sent"),
            ),
            Q(
                "PATCH",
                format!("/channels/{text}/messages/{}", self.id(37)),
                None,
                Some(json!({"content": "Zanzibar again"})),
            ),
            Q(
                "POST",
                format!("/channels/{text}/attachments"),
                None,
                Some(json!({"files": [{"filename": "secret.png", "file_size": 3, "id": "1"}]})),
            ),
            Q(
                "POST",
                format!("/channels/{text}/messages/{}/ack", self.id(37)),
                None,
                Some(json!({"token": null})),
            ),
            Q(
                "DELETE",
                format!("/channels/{text}/messages/{}", self.id(37)),
                None,
                None,
            ),
            Q(
                "POST",
                "/science".into(),
                None,
                Some(json!({"token": "x", "events": []})),
            ),
            Q(
                "GET",
                "/gifs/search".into(),
                Some("q=Marzipan&media_format=mp4&provider=tenor&locale=en-US"),
                None,
            ),
            A(
                "GET",
                "/gifs/search".into(),
                Some("q=Marzipan&media_format=mp4&provider=tenor&locale=en-US"),
                json!([{"id": "1", "title": "", "url": "https://tenor.com/view/x-1", "src": "https://media.tenor.co/x.mp4", "gif_src": "https://media.tenor.co/x.gif", "width": 1, "height": 1, "preview": "https://media.tenor.co/x.png"}]),
            ),
            A(
                "GET",
                format!("/users/{}/profile", self.other()),
                Some("with_mutual_guilds=true"),
                json!({"user": user(self.other(), "other"),
                "user_profile": {"bio": "Quokka", "accent_color": null, "pronouns": "they/them", "theme_colors": [1, 2], "banner": null},
                "badges": [], "guild_badges": [], "mutual_guilds": [{"id": s(guild), "nick": null}], "connected_accounts": [{"type": "github", "id": "1", "name": "x", "verified": true}],
                "premium_type": 0, "premium_since": null, "legacy_username": null}),
            ),
            A("GET", format!("/guilds/{guild}"), None, self.guild_create()),
            A(
                "GET",
                "/auth/sessions".into(),
                None,
                json!({"user_sessions": [{"id_hash": "abc", "approx_last_used_time": "2026-12-22T03:04:05+00:00",
                "client_info": {"os": "Windows", "platform": "Discord Client", "location": "Marzipan"}}]}),
            ),
            Q("GET", "/users/@me/affinities/users".into(), None, None),
            A(
                "GET",
                "/users/@me/affinities/users".into(),
                None,
                json!({"user_affinities": [{"user_id": s(self.other()), "affinity": 1.0}], "inverse_user_affinities": []}),
            ),
            Q(
                "POST",
                "/read-states/ack-bulk".into(),
                None,
                Some(
                    json!({"read_states": [{"channel_id": s(text), "message_id": s(self.id(31)), "read_state_type": 0}]}),
                ),
            ),
            A(
                "GET",
                "/quests/@me".into(),
                None,
                json!({"quests": [], "excluded_quests": [], "quest_enrollment_blocked_until": null}),
            ),
            A(
                "GET",
                "/users/@me/relationships".into(),
                None,
                json!([{"id": s(self.friend()), "type": 1, "user": user(self.friend(), "friend"), "nickname": null}]),
            ),
            Timers,
        ]
    }

    pub fn identify(self) -> Step {
        Step::Send(
            2,
            json!({"token": self.token(), "capabilities": 16381, "properties": {"os": "Windows", "browser": "Discord Client"},
            "presence": {"status": "online", "since": 0, "activities": [], "afk": false}, "compress": false,
            "client_state": {"guild_versions": {}}}),
        )
    }

    /// The whole day: login, events, what the client asks.
    pub fn day(self) -> Vec<Step> {
        let mut day = vec![self.identify(), Step::Dispatch("READY", self.ready())];
        day.extend(self.events());
        day.extend(self.client());
        day
    }
}

/// A small generator, so a failure repeats.
pub struct Rng(pub u64);

impl Rng {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

/// `v` with one value somewhere inside replaced by one of another kind, or gone.
pub fn damaged(v: &Value, rng: &mut Rng) -> Value {
    let mut v = v.clone();
    let mut at = &mut v;
    loop {
        let deeper = match at {
            Value::Object(m) => m.len(),
            Value::Array(a) => a.len(),
            _ => 0,
        };
        // Mostly go on down, so that leaves deep inside get their turn.
        if deeper == 0 || rng.below(6) == 0 {
            break;
        }
        let i = rng.below(deeper);
        at = match at {
            Value::Object(m) => m.iter_mut().nth(i).unwrap().1,
            Value::Array(a) => &mut a[i],
            _ => unreachable!(),
        };
    }
    *at = odd(rng.below(ODD));
    v
}

pub const ODD: usize = 12;

/// Values nobody expects.
pub fn odd(n: usize) -> Value {
    match n {
        0 => Value::Null,
        1 => json!(-1),
        2 => json!(u64::MAX),
        3 => json!(1.5e300),
        4 => json!(""),
        5 => json!("é\u{200d}👍🏽"),
        6 => json!([]),
        7 => json!({}),
        8 => json!([null, 1, "x", {}]),
        9 => json!({"id": null, "x": [1]}),
        10 => json!(true),
        _ => json!("99999999999999999999999"),
    }
}

/// `v` as ETF brings it: ids are integers there, not strings.
pub fn as_etf(v: &Value) -> Val {
    match v {
        Value::String(s) if s.len() >= 17 && s.bytes().all(|b| b.is_ascii_digit()) => {
            Val::Int(s.parse().unwrap())
        }
        Value::Array(a) => Val::List(a.iter().map(as_etf).collect()),
        Value::Object(o) => Val::Map(
            o.iter()
                .map(|(k, v)| (Val::Str(k.clone()), as_etf(v)))
                .collect(),
        ),
        other => Val::from_json(other.clone()),
    }
}
