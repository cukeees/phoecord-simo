//! Recording gateway fixtures (task 2.1.10): one decoded `<EVENT>.json` per wanted event, written
//! into a scratch folder outside any repository, for `scripts/scrub_fixture.py` to rewrite.
//!
//! Only decoded server → client payloads get here, so `IDENTIFY` and `RESUME` (which carry the
//! account token) are never recorded, and no raw frame is ever written. What is written still
//! holds personal data until it is scrubbed.

use crate::codec::Codec;
use anyhow::{Context, Result};
use phoecord_core::Val;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The events a recording collects (`tests/fixtures/README.md`).
pub const WANTED: [&str; 8] = [
    "HELLO",
    "READY",
    "GUILD_CREATE",
    "MESSAGE_CREATE",
    "MESSAGE_UPDATE",
    "MESSAGE_DELETE",
    "PRESENCE_UPDATE",
    "TYPING_START",
];

/// What a token field is replaced with before the event is written.
const REMOVED: &str = "removed-at-record";

pub struct Recorder {
    dir: PathBuf,
    saved: Mutex<Saved>,
}

#[derive(Default)]
struct Saved {
    /// The wire format of the first recorded event: a client may open another connection in a
    /// different one, and one folder holds one format.
    codec: Option<Codec>,
    /// How much the saved sample of each event says (see [`score`]).
    scores: BTreeMap<&'static str, u8>,
}

impl Recorder {
    /// Record into `dir`, which must not be inside a git repository: what is written there still
    /// holds personal data.
    pub fn new(dir: PathBuf) -> Result<Recorder> {
        let dir = std::path::absolute(&dir).with_context(|| format!("{}", dir.display()))?;
        if let Some(repo) = dir.ancestors().find(|a| a.join(".git").exists()) {
            return Err(InsideRepository(repo.to_path_buf()).into());
        }
        std::fs::create_dir_all(&dir).with_context(|| format!("{}", dir.display()))?;
        Ok(Recorder {
            dir,
            saved: Mutex::default(),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Keep `payload` when it is a wanted event, in the recording's wire format, that says more
    /// than the one already saved; returns its name when a file was written.
    pub fn offer(&self, codec: Codec, payload: &Val) -> Result<Option<&'static str>> {
        let Some(name) = wanted_name(payload) else {
            return Ok(None);
        };
        let score = score(name, payload);
        let mut saved = self.saved.lock().unwrap();
        if saved.codec.is_some_and(|first| first != codec)
            || saved.scores.get(name).is_some_and(|&old| old >= score)
        {
            return Ok(None);
        }
        let text = serde_json::to_string_pretty(&json_of(None, payload))?;
        self.write(&format!("{name}.json"), &text)?;
        self.write(
            "CONNECTION.txt",
            &format!("{:?} {:?}", codec.encoding, codec.compression),
        )?;
        saved.codec = Some(codec);
        saved.scores.insert(name, score);
        Ok(Some(name))
    }

    /// Wanted events not seen yet.
    pub fn missing(&self) -> Vec<&'static str> {
        let saved = self.saved.lock().unwrap();
        WANTED
            .into_iter()
            .filter(|n| !saved.scores.contains_key(n))
            .collect()
    }

    fn write(&self, file: &str, text: &str) -> Result<()> {
        let path = self.dir.join(file);
        std::fs::write(&path, format!("{text}\n")).with_context(|| format!("{}", path.display()))
    }
}

/// The folder asked for is inside a git repository; the CLI shows a localized message.
#[derive(Debug)]
pub struct InsideRepository(pub PathBuf);

impl std::fmt::Display for InsideRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "inside the git repository {}", self.0.display())
    }
}

impl std::error::Error for InsideRepository {}

fn wanted_name(payload: &Val) -> Option<&'static str> {
    let name = match payload.get("op").and_then(Val::as_i64)? {
        0 => payload.str_at(&["t"])?,
        10 => "HELLO",
        _ => return None,
    };
    WANTED.into_iter().find(|w| *w == name)
}

/// A sample with more in it makes a better fixture: text in a message, an edit time on an update
/// (a link preview also sends `MESSAGE_UPDATE`), channels in a guild, an activity in a presence.
fn score(name: &str, payload: &Val) -> u8 {
    let Some(d) = payload.get("d") else { return 0 };
    let filled = |key: &str| {
        d.get(key).is_some_and(|v| match v {
            Val::Null => false,
            Val::Str(s) => !s.is_empty(),
            Val::List(l) => !l.is_empty(),
            _ => true,
        })
    };
    match name {
        "MESSAGE_CREATE" => u8::from(filled("content")),
        "MESSAGE_UPDATE" => 2 * u8::from(filled("edited_timestamp")) + u8::from(filled("content")),
        "GUILD_CREATE" => u8::from(filled("channels")),
        "PRESENCE_UPDATE" => u8::from(filled("activities")),
        _ => 0,
    }
}

/// [`Val::to_json`] for a fixture: ETF's `STRING_EXT` is a list of small integers, not text, and
/// no token value is kept.
fn json_of(key: Option<&str>, v: &Val) -> Value {
    if key.is_some_and(|k| k == "token" || k.ends_with("_token"))
        && matches!(v, Val::Str(_) | Val::Bin(_))
    {
        return Value::String(REMOVED.into());
    }
    match v {
        Val::Charlist(bytes) => bytes.iter().map(|&b| Value::from(b)).collect(),
        Val::List(items) | Val::Tuple(items) => items.iter().map(|i| json_of(None, i)).collect(),
        Val::Map(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| {
                    let k = match k {
                        Val::Str(s) | Val::Atom(s) => s.clone(),
                        other => other.to_json().to_string(),
                    };
                    let v = json_of(Some(&k), v);
                    (k, v)
                })
                .collect(),
        ),
        other => other.to_json(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{Compression, Deflater, Encoding, Inflater};
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "phoecord-test-record-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn codec(encoding: Encoding, compression: Compression) -> Codec {
        Codec {
            encoding,
            compression,
        }
    }

    fn json_codec() -> Codec {
        codec(Encoding::Json, Compression::Zstd)
    }

    fn val(j: Value) -> Val {
        Val::from_json(j)
    }

    fn saved(dir: &std::path::Path, name: &str) -> Value {
        let text = std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn synthetic_frames_of_every_codec_end_up_as_one_file_per_wanted_event() {
        let events = [
            json!({"op": 10, "d": {"heartbeat_interval": 41250}}),
            json!({"op": 0, "t": "TYPING_START", "s": 2, "d": {"channel_id": "1"}}),
            json!({"op": 0, "t": "CHANNEL_CREATE", "s": 3, "d": {}}),
            json!({"op": 11}),
        ];
        for (i, c) in [
            codec(Encoding::Json, Compression::Zstd),
            codec(Encoding::Json, Compression::Zlib),
            codec(Encoding::Etf, Compression::Zlib),
            codec(Encoding::Etf, Compression::Zstd),
        ]
        .into_iter()
        .enumerate()
        {
            let dir = scratch(&format!("codec{i}"));
            let r = Recorder::new(dir.clone()).unwrap();
            // One compression context per connection, as on the wire.
            let mut deflater = Deflater::new(c.compression).unwrap();
            let mut inflater = Inflater::new(c.compression).unwrap();
            for e in &events {
                let frame = deflater.push(&c.encode(&val(e.clone()))).unwrap();
                let plain = inflater.push(&frame).unwrap().unwrap();
                r.offer(c, &c.decode(&plain).unwrap()).unwrap();
            }
            assert_eq!(saved(&dir, "HELLO"), events[0]);
            assert_eq!(saved(&dir, "TYPING_START"), events[1]);
            assert!(!dir.join("CHANNEL_CREATE.json").exists());
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
            let connection = std::fs::read_to_string(dir.join("CONNECTION.txt")).unwrap();
            assert_eq!(
                connection.trim(),
                format!("{:?} {:?}", c.encoding, c.compression)
            );
            assert_eq!(r.missing().len(), WANTED.len() - 2);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn etf_values_become_the_json_a_test_expects() {
        let dir = scratch("etf");
        let r = Recorder::new(dir.clone()).unwrap();
        let atom = |s: &str| Val::Atom(s.into());
        let payload = Val::Map(vec![
            (atom("op"), Val::Int(0)),
            (atom("t"), atom("MESSAGE_DELETE")),
            (
                atom("d"),
                Val::Map(vec![
                    (atom("id"), Val::Int(1_170_000_000_000_000_000)),
                    // erlpack sends a list of small integers as STRING_EXT: still a list.
                    (atom("small_ints"), Val::Charlist(vec![1, 2, 3])),
                    (atom("nested"), Val::List(vec![Val::Charlist(vec![7])])),
                    (
                        atom("by_id"),
                        Val::Map(vec![(Val::Int(1_170_000_000_000_000_001), Val::Null)]),
                    ),
                ]),
            ),
        ]);
        let c = codec(Encoding::Etf, Compression::Zstd);
        let decoded = c.decode(&c.encode(&payload)).unwrap();
        assert_eq!(r.offer(c, &decoded).unwrap(), Some("MESSAGE_DELETE"));
        assert_eq!(
            saved(&dir, "MESSAGE_DELETE")["d"],
            json!({
                "id": 1_170_000_000_000_000_000_u64,
                "small_ints": [1, 2, 3],
                "nested": [[7]],
                "by_id": {"1170000000000000001": null},
            })
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tokens_never_reach_the_disk() {
        let dir = scratch("token");
        let r = Recorder::new(dir.clone()).unwrap();
        let ready = json!({"op": 0, "t": "READY", "d": {
            "auth_token": "secret-a",
            "analytics_token": "secret-b",
            "connected_accounts": [{"access_token": "secret-c", "token": "secret-d"}],
            "token": null,
        }});
        r.offer(json_codec(), &val(ready)).unwrap();
        let text = std::fs::read_to_string(dir.join("READY.json")).unwrap();
        assert!(!text.contains("secret-"), "{text}");
        let d = &saved(&dir, "READY")["d"];
        assert_eq!(d["auth_token"], "removed-at-record");
        assert_eq!(d["connected_accounts"][0]["token"], "removed-at-record");
        assert_eq!(d["token"], Value::Null, "the type of a field is kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sample_that_says_more_replaces_the_saved_one() {
        let dir = scratch("better");
        let r = Recorder::new(dir.clone()).unwrap();
        let update = |content: &str, edited: Value, s: u32| {
            val(json!({"op": 0, "t": "MESSAGE_UPDATE", "s": s,
                "d": {"content": content, "edited_timestamp": edited}}))
        };
        let c = json_codec();
        // A link preview arriving: no edit time.
        let first = r.offer(c, &update("", Value::Null, 1)).unwrap();
        assert_eq!(first, Some("MESSAGE_UPDATE"));
        // A real edit.
        let edit = update("new text", json!("2026-12-01T00:00:00Z"), 2);
        assert_eq!(r.offer(c, &edit).unwrap(), Some("MESSAGE_UPDATE"));
        // Another one that says no more keeps the file as it is.
        assert_eq!(r.offer(c, &update("", Value::Null, 3)).unwrap(), None);
        assert_eq!(saved(&dir, "MESSAGE_UPDATE")["s"], 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recording_keeps_to_the_wire_format_it_started_with() {
        let dir = scratch("mixed");
        let r = Recorder::new(dir.clone()).unwrap();
        let etf = codec(Encoding::Etf, Compression::Zstd);
        let message =
            |content: &str| val(json!({"op": 0, "t": "MESSAGE_CREATE", "d": {"content": content}}));
        r.offer(etf, &message("")).unwrap();
        // A second connection in another format, even with a better sample, writes nothing: its
        // files would sit beside the first one's as if they were the same format.
        assert_eq!(r.offer(json_codec(), &message("better")).unwrap(), None);
        let hello = val(json!({"op": 10, "d": {}}));
        assert_eq!(r.offer(json_codec(), &hello).unwrap(), None);
        assert!(!dir.join("HELLO.json").exists());
        assert_eq!(saved(&dir, "MESSAGE_CREATE")["d"]["content"], "");
        let connection = std::fs::read_to_string(dir.join("CONNECTION.txt")).unwrap();
        assert_eq!(connection.trim(), "Etf Zstd");
        // The first format still records.
        assert_eq!(r.offer(etf, &hello).unwrap(), Some("HELLO"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_bridge_records_what_the_server_sends_and_forwards_it_unchanged() {
        use crate::Proxy;
        use crate::config::{Config, Paths};
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::WebSocketStream;
        use tokio_tungstenite::tungstenite::Message;
        use tokio_tungstenite::tungstenite::protocol::Role;

        let dir = scratch("bridge");
        let out = dir.join("out");
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        // No plugins at all: only the recorder makes the proxy decode this gateway.
        let chain = phoecord_plugin_runtime::Chain::new(Vec::new());
        let app = Proxy::new(paths, Config::default(), chain, false).unwrap();
        assert!(!app.gateway_active());
        assert!(app.record_into(Recorder::new(out.clone()).unwrap()));
        assert!(app.gateway_active());

        let (client_side, client_peer) = tokio::io::duplex(1 << 16);
        let (server_side, server_peer) = tokio::io::duplex(1 << 16);
        let ws = |s, role| WebSocketStream::from_raw_socket(s, role, None);
        let mut client = ws(client_peer, Role::Client).await;
        let mut server = ws(server_peer, Role::Server).await;
        let c = codec(Encoding::Etf, Compression::Zlib);
        tokio::spawn(crate::gateway::bridge(
            app,
            ws(client_side, Role::Server).await,
            ws(server_side, Role::Client).await,
            c,
        ));

        let plain = Codec {
            compression: Compression::None,
            ..c
        };
        let identify = plain.encode(&val(json!({"op": 2, "d": {"token": "secret"}})));
        client
            .send(Message::Binary(identify.clone().into()))
            .await
            .unwrap();
        assert_eq!(server.next().await.unwrap().unwrap().into_data(), identify);

        let hello = plain.encode(&val(json!({"op": 10, "d": {"heartbeat_interval": 41250}})));
        let frame = Deflater::new(c.compression).unwrap().push(&hello).unwrap();
        server.send(Message::Binary(frame.into())).await.unwrap();
        let got = client.next().await.unwrap().unwrap().into_data();
        let mut inflater = Inflater::new(c.compression).unwrap();
        assert_eq!(inflater.push(&got).unwrap().unwrap(), hello);

        assert_eq!(saved(&out, "HELLO")["d"]["heartbeat_interval"], 41250);
        // HELLO.json and CONNECTION.txt: nothing the client sent.
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_inside_a_repository_is_refused() {
        let repo = scratch("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        assert!(Recorder::new(repo.join("a").join("b")).is_err());
        assert!(!repo.join("a").exists(), "nothing is created on refusal");
        // A worktree has a `.git` file, not a folder.
        std::fs::remove_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git"), "gitdir: elsewhere").unwrap();
        assert!(Recorder::new(repo.clone()).is_err());
        // A relative path is judged from where it really is (the tests run inside the repository).
        assert!(Recorder::new("recorded".into()).is_err());
        let _ = std::fs::remove_dir_all(&repo);
    }
}
