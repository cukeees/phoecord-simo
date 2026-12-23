//! Every gateway fixture (`tests/fixtures/`, task 2.1.10) goes over the wire formats the codec
//! reads and comes back unchanged. The Electron fixtures were recorded as `etf` and are kept as
//! decoded JSON; the frames here are re-encoded from them, so no recorded frame is in the
//! repository.

use phoecord_core::Val;
use phoecord_proxy::codec::{Codec, Compression, Deflater, Encoding, Inflater};
use serde_json::Value;
use std::path::PathBuf;

const PHOENIX: [&str; 7] = [
    "HELLO",
    "READY",
    "GUILD_CREATE",
    "MESSAGE_CREATE",
    "MESSAGE_UPDATE",
    "MESSAGE_DELETE",
    "PRESENCE_UPDATE",
];

fn fixture(dir: &str, name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(dir)
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{dir}/{name}.json is not JSON: {e}"))
}

/// Send the events down one connection of `encoding` and `compression`, in order: the compression
/// context is shared by all of them, as it is on the wire.
fn over_the_wire(dir: &str, encoding: Encoding, compression: Compression) {
    let codec = Codec {
        encoding,
        compression,
    };
    let mut deflater = Deflater::new(compression).unwrap();
    let mut inflater = Inflater::new(compression).unwrap();
    for name in PHOENIX {
        let event = fixture(dir, name);
        let frame = deflater
            .push(&codec.encode(&Val::from_json(event.clone())))
            .unwrap();
        let plain = inflater.push(&frame).unwrap().expect("a whole payload");
        let back = codec.decode(&plain).unwrap();
        assert_eq!(back.to_json(), event, "{dir}/{name} {encoding:?}");
    }
}

#[test]
fn electron_fixtures_survive_etf_with_either_compression() {
    for compression in [Compression::Zlib, Compression::Zstd] {
        over_the_wire("electron/etf", Encoding::Etf, compression);
    }
}

#[test]
fn every_fixture_survives_json_with_either_compression() {
    for dir in ["phoenix", "electron/etf"] {
        for compression in [Compression::Zlib, Compression::Zstd] {
            over_the_wire(dir, Encoding::Json, compression);
        }
    }
}

#[test]
fn etf_ids_are_integers_and_json_ids_are_strings() {
    let id = |dir: &str| fixture(dir, "MESSAGE_DELETE")["d"]["id"].clone();
    assert!(id("electron/etf").is_u64());
    assert!(id("phoenix").is_string());
    // `Val` reads both as the same kind of id.
    for dir in ["phoenix", "electron/etf"] {
        let event = Val::from_json(fixture(dir, "MESSAGE_DELETE"));
        assert!(event.id_at(&["d", "channel_id"]).is_some(), "{dir}");
    }
}

/// The recording was cut to a sample and scrubbed; what the shapes promise is still there.
#[test]
fn the_new_events_have_the_fields_plugins_read() {
    for dir in ["phoenix", "electron/etf"] {
        for name in PHOENIX.iter().skip(1) {
            assert_eq!(fixture(dir, name)["t"], *name, "{dir}");
        }
        let guild = fixture(dir, "GUILD_CREATE");
        assert_eq!(guild["d"]["data_mode"], "full", "{dir}");
        assert!(!guild["d"]["channels"].as_array().unwrap().is_empty());
        assert!(!guild["d"]["roles"].as_array().unwrap().is_empty());
        let update = fixture(dir, "MESSAGE_UPDATE");
        assert!(update["d"]["content"].is_string(), "{dir}");
        let deleted = fixture(dir, "MESSAGE_DELETE");
        for key in ["id", "channel_id", "guild_id"] {
            assert!(!deleted["d"][key].is_null(), "{dir} {key}");
        }
        let presence = fixture(dir, "PRESENCE_UPDATE");
        assert!(presence["d"]["client_status"].is_object(), "{dir}");
        assert_eq!(presence["d"]["client_status"]["desktop"], "dnd", "{dir}");
    }
    let ready = fixture("electron/etf", "READY");
    assert!(ready["d"]["session_id"].is_string() && ready["d"]["user"]["id"].is_u64());
    // The Electron client gets a full READY, unlike Phoenix.
    for guild in ready["d"]["guilds"].as_array().unwrap() {
        assert_eq!(guild["data_mode"], "full");
        assert!(guild["channels"].is_array() && guild["roles"].is_array());
    }
}
