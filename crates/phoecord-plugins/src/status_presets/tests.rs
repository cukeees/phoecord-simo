use super::*;
use crate::commands::Args;
use crate::testutil::{Rec, j};

fn utc(_: i64) -> i64 {
    0
}

fn wrapped(text: &str) -> Vec<u8> {
    let mut v = Vec::new();
    put_string(&mut v, 1, text);
    v
}

/// Settings as Discord keeps them: a version, the theme, a status with a field PhoeCord does not
/// know (99), and a field after it.
fn settings(version: u64, status: &[u8]) -> Vec<u8> {
    let mut versions = Vec::new();
    for (n, v) in [(1, 21), (3, version)] {
        proto::put_varint(&mut versions, n << 3);
        proto::put_varint(&mut versions, v);
    }
    let mut out = Vec::new();
    proto::put_message(&mut out, 1, &versions);
    proto::put_message(&mut out, 13, b"\x08\x01");
    proto::put_message(&mut out, STATUS, status);
    proto::put_message(&mut out, 14, b"\x08\x02");
    out
}

/// "dnd" for an hour, "old" with an emoji, the game shown, and an unknown field.
fn old_status() -> Vec<u8> {
    let mut custom = Vec::new();
    put_string(&mut custom, 1, "old");
    put_fixed64(&mut custom, 2, 42);
    put_string(&mut custom, 3, "blob");
    put_fixed64(&mut custom, 4, 1_000_000 + 4 * 3_600_000);
    put_fixed64(&mut custom, 5, 1_000_000);
    let mut out = Vec::new();
    proto::put_message(&mut out, 1, &wrapped("dnd"));
    proto::put_message(&mut out, 2, &custom);
    proto::put_message(&mut out, 3, b"\x08\x01");
    put_fixed64(&mut out, 4, 5_000_000);
    proto::put_message(&mut out, 99, b"later");
    out
}

fn answer(settings: &[u8]) -> String {
    format!(r#"{{"settings":"{}"}}"#, base64::encode(settings))
}

fn stale(settings: &[u8]) -> String {
    let settings = base64::encode(settings);
    format!(r#"{{"settings":"{settings}","out_of_date":true}}"#)
}

fn host() -> Rec {
    Rec {
        self_id: Some(1),
        other_accounts: vec![2],
        draws_modals: true,
        ..Rec::default()
    }
}

fn lunch() -> Preset {
    Preset {
        name: "Lunch".into(),
        text: "Out for lunch".into(),
        emoji: "🍜".into(),
        clear: Clear::Minutes(60),
        ..Preset::default()
    }
}

/// The body of the last upload: `(settings, required_data_version)`.
fn upload(h: &Rec) -> (Vec<u8>, i64) {
    let (call, body) = h
        .rest_calls
        .iter()
        .rfind(|(c, _)| c.starts_with("PATCH"))
        .unwrap();
    assert_eq!(call, "PATCH /users/@me/settings-proto/1");
    let body = body.as_ref().unwrap();
    (
        settings_of(Some(body)).unwrap(),
        body.get("required_data_version")
            .and_then(Val::as_i64)
            .unwrap(),
    )
}

fn run(p: &StatusPresets, h: &mut Rec, opts: &[(&str, &str)]) -> String {
    let options: Vec<String> = opts
        .iter()
        .map(|(k, v)| {
            let v = serde_json::to_string(v).unwrap();
            format!(r#"{{"type":3,"name":"{k}","value":{v}}}"#)
        })
        .collect();
    let mut body = j(&format!(
        r#"{{"type":2,"channel_id":"9","data":{{"name":"phoecord","options":[{{"type":1,"name":"status","options":[{}]}}]}}}}"#,
        options.join(",")
    ));
    p.on_event(
        h,
        Event::RestRequest {
            method: "POST",
            route: "/interactions",
            body: Some(&mut body),
        },
    );
    p.command().run(h, &Args { options: vec![] })
}

fn ui(p: &StatusPresets, h: &mut Rec, event: UiEvent<'_>) {
    assert!(p.wants(&EventKind::Ui { name: event.name() }));
    p.on_event(h, Event::Ui(event));
}

fn click(p: &StatusPresets, h: &mut Rec, action: &str) {
    ui(
        p,
        h,
        UiEvent::ModalAction {
            modal: WINDOW,
            action,
        },
    );
}

fn open(p: &StatusPresets, h: &mut Rec, user_id: u64) {
    ui(
        p,
        h,
        UiEvent::UserMenuAction {
            entry: MENU,
            user_id,
            guild_id: None,
            channel_id: None,
        },
    );
}

fn entries(m: &Modal) -> Vec<&str> {
    m.body.iter().filter_map(ModalItem::click_action).collect()
}

#[test]
fn only_the_status_is_sent_with_the_version_it_was_read_at() {
    let mut h = host()
        .answer("GET", ROUTE, 200, &answer(&settings(7, &old_status())))
        .answer("PATCH", ROUTE, 200, "{}");
    assert!(apply(&mut h, &lunch()).is_ok());
    let (sent, version) = upload(&h);
    assert_eq!(version, 7);
    let top = proto::fields(&sent).unwrap();
    assert_eq!(top.len(), 1, "nothing but the status");
    assert_eq!(top[0].number, STATUS);
    // Everything of the status the preset does not set is there byte for byte.
    let old = old_status();
    let raws = |buf: &[u8]| -> Vec<Vec<u8>> {
        let fields = proto::fields(buf).unwrap();
        let other = fields.iter().filter(|f| f.number != 2);
        other.map(|f| f.raw.to_vec()).collect()
    };
    assert_eq!(raws(top[0].data), raws(&old));
    let now = current(&sent, "x", true, &utc).unwrap();
    assert_eq!(
        (now.text.as_str(), now.emoji.as_str()),
        ("Out for lunch", "🍜")
    );
    assert_eq!(now.emoji_id, 0);
    // An hour from now is midnight itself when the test runs at 23:00: read back as "Today".
    let hour = [Clear::Minutes(60), Clear::Today];
    assert!(hour.contains(&now.clear), "{:?}", now.clear);
    assert_eq!(now.state.as_deref(), Some("dnd"));
}

#[test]
fn a_state_replaces_the_timed_one_and_leaves_the_text() {
    let preset = Preset {
        name: "away".into(),
        state: Some("idle".into()),
        ..Preset::default()
    };
    let new = with_preset(&old_status(), &preset, 9_000, &utc).unwrap();
    assert_eq!(string(&message(&new, 1).unwrap(), 1).unwrap(), "idle");
    assert_eq!(fixed64(&new, 4), Some(0), "the hour of dnd is over");
    assert_eq!(message(&new, 2), message(&old_status(), 2));
    assert_eq!(message(&new, 3).unwrap(), b"\x08\x01");
    assert_eq!(message(&new, 99).unwrap(), b"later");
    // An account that never had a status.
    let fresh = with_preset(&[], &lunch(), 9_000, &utc).unwrap();
    assert!(message(&fresh, 1).unwrap().is_empty());
    assert!(!message(&fresh, 2).unwrap().is_empty());
}

#[test]
fn a_change_made_meanwhile_is_read_again_and_never_overwritten() {
    let mut newer = old_status();
    proto::put_message(&mut newer, 100, b"meanwhile");
    let mut h = host()
        .answer_once("GET", ROUTE, 200, &answer(&settings(7, &old_status())))
        .answer_once("PATCH", ROUTE, 200, &stale(&settings(8, &newer)))
        .answer_once("GET", ROUTE, 200, &answer(&settings(8, &newer)))
        .answer_once("PATCH", ROUTE, 200, "{}");
    assert!(apply(&mut h, &lunch()).is_ok());
    let (sent, version) = upload(&h);
    assert_eq!(version, 8);
    let status = message(&sent, STATUS).unwrap();
    assert_eq!(message(&status, 100).unwrap(), b"meanwhile");
    // It never settles: given up after a few tries, with nothing said to be set.
    let mut h = host()
        .answer("GET", ROUTE, 200, &answer(&settings(7, &old_status())))
        .answer("PATCH", ROUTE, 200, &stale(&settings(8, &newer)));
    assert!(apply(&mut h, &lunch()).is_err());
    assert_eq!(h.rest_calls.len(), 2 * TRIES);
}

#[test]
fn settings_that_cannot_be_trusted_are_not_written() {
    let good = settings(7, &old_status());
    let mut bad_status = Vec::new();
    proto::put_message(&mut bad_status, 1, b"\x18\x07");
    proto::put_message(&mut bad_status, STATUS, b"\x0a\x7f");
    for bad in [
        answer(&good[..good.len() - 1]),
        answer(&settings(0, &old_status())),
        answer(b""),
        answer(&bad_status),
        r#"{"settings":"***"}"#.into(),
        "{}".into(),
    ] {
        let mut h = host()
            .answer("GET", ROUTE, 200, &bad)
            .answer("PATCH", ROUTE, 200, "{}");
        assert!(apply(&mut h, &lunch()).is_err(), "{bad}");
        assert_eq!(h.rest_calls.len(), 1, "{bad}: nothing written");
    }
    let mut h = host().answer("GET", ROUTE, 401, "{}");
    assert!(apply(&mut h, &lunch()).unwrap_err().contains("401"));
    assert_eq!(h.rest_calls.len(), 1);
}

#[test]
fn an_emoji_discord_drops_is_said() {
    let preset = Preset {
        emoji: "blob".into(),
        emoji_id: 42,
        ..lunch()
    };
    let mut kept = Vec::new();
    proto::put_message(&mut kept, 2, &wrapped("Out for lunch"));
    let mut h = host()
        .answer("GET", ROUTE, 200, &answer(&settings(7, &old_status())))
        .answer("PATCH", ROUTE, 200, &answer(&settings(8, &kept)));
    assert!(apply(&mut h, &preset).unwrap().contains("Nitro"));
}

#[test]
fn clear_after_is_read_shown_and_ends_at_the_local_midnight() {
    for (s, want) in [
        ("30m", Some(Clear::Minutes(30))),
        ("4H", Some(Clear::Minutes(240))),
        ("1d", Some(Clear::Minutes(1440))),
        ("today", Some(Clear::Today)),
        ("never", Some(Clear::Never)),
        ("0m", None),
        ("31d", None),
        ("9223372036854775807d", None),
        ("м", None),
        ("", None),
    ] {
        assert_eq!(Clear::parse(s), want, "{s}");
    }
    // 2026-10-24 12:00 UTC in Berlin (+2); summer time ends the next night at 01:00 UTC.
    let noon = 1_792_843_200;
    let berlin = |s: i64| if s < 1_792_890_000 { 7200 } else { 3600 };
    assert_eq!(midnight_after(noon, &berlin), 1_792_879_200);
    // From the 25th (now +2 until 01:00 UTC), the next midnight is at +1.
    let night = 1_792_879_200 + 60;
    assert_eq!(midnight_after(night, &berlin), 1_792_879_200 + 25 * 3600);
    for clear in [Clear::Today, Clear::Minutes(90), Clear::Never] {
        let made = noon * 1000 + 123;
        let expires = clear.expires(made, &berlin);
        assert_eq!(Clear::of(made, expires, &berlin), clear);
        assert_eq!(Clear::from_int(clear.to_int()), clear);
    }
}

#[test]
fn emoji_are_told_from_words() {
    let custom = |s: &str| parse_emoji(s).map(|(n, id)| format!("{n}/{id}"));
    assert_eq!(custom("<:blob:42>").as_deref(), Some("blob/42"));
    assert_eq!(custom("<a:blob:42>").as_deref(), Some("blob/42"));
    for good in ["🍜", "1️⃣", "ℹ️", "🇪🇸", "👩‍💻"] {
        assert_eq!(parse_emoji(good), Some((good.to_string(), 0)), "{good}");
    }
    for bad in [
        ":smile:", "smile", "суп", "<:x:0>", "<b:x:1>", "🍜 a", "", "1",
    ] {
        assert_eq!(parse_emoji(bad), None, "{bad}");
    }
}

#[test]
fn the_command_saves_lists_sets_and_deletes() {
    let p = StatusPresets::new();
    let mut h = host()
        .answer("GET", ROUTE, 200, &answer(&settings(7, &old_status())))
        .answer("PATCH", ROUTE, 200, "{}");
    assert!(run(&p, &mut h, &[("action", "list")]).starts_with("No presets"));
    let made = [
        ("action", "save"),
        ("name", "Lunch"),
        ("text", "Out for lunch"),
        ("emoji", "🍜"),
        ("clear", "1h"),
        ("state", "idle"),
    ];
    run(&p, &mut h, &made);
    assert!(h.rest_calls.is_empty(), "made without asking Discord");
    assert_eq!(
        run(&p, &mut h, &[("action", "list")]),
        "Lunch · 🍜 Out for lunch · Idle · for 1 h"
    );
    run(&p, &mut h, &[("action", "set"), ("name", "lunch")]);
    let status = message(&upload(&h).0, STATUS).unwrap();
    assert_eq!(string(&message(&status, 1).unwrap(), 1).unwrap(), "idle");
    // The current status, by a name only.
    run(&p, &mut h, &[("action", "save"), ("name", "Before")]);
    let all = load(&h);
    assert_eq!(all[1].text, "old");
    assert_eq!((all[1].emoji_id, all[1].clear), (42, Clear::Minutes(240)));
    assert_eq!(all[1].state.as_deref(), Some("dnd"));
    for bad in [
        [("action", "save"), ("name", "x"), ("emoji", "word")],
        [("action", "save"), ("name", "x"), ("clear", "soon")],
        [("action", "save"), ("name", "x"), ("state", "busy")],
        [("action", "save"), ("name", "x"), ("clear", "1h")],
    ] {
        run(&p, &mut h, &bad);
        assert_eq!(load(&h).len(), 2, "{bad:?}");
    }
    run(&p, &mut h, &[("action", "delete"), ("name", "LUNCH")]);
    assert_eq!(load(&h).len(), 1);
    let calls = h.rest_calls.len();
    let said = run(&p, &mut h, &[("action", "set"), ("name", "Lunch")]);
    assert!(said.contains("Lunch"));
    assert_eq!(h.rest_calls.len(), calls);
    // Off: the command only says so.
    h.plugins.insert(PLUGIN_ID.into(), false);
    let said = p.command().run(&mut h, &Args { options: vec![] });
    assert!(said.contains("off"), "{said}");
}

#[test]
fn the_window_keeps_sets_and_deletes() {
    let p = StatusPresets::new();
    let mut h = host()
        .with("keepState", Val::Bool(false))
        .answer("GET", ROUTE, 200, &answer(&settings(7, &old_status())))
        .answer("PATCH", ROUTE, 200, "{}");
    open(&p, &mut h, 1);
    assert_eq!(entries(&h.modals[0]), Vec::<&str>::new());
    ui(
        &p,
        &mut h,
        UiEvent::ModalField {
            modal: WINDOW,
            field: FIELD_NAME,
            value: "a:b",
        },
    );
    click(&p, &mut h, KEEP);
    assert_eq!(load(&h)[0].state, None, "keepState is off");
    // The name field was left empty this time: the text is the name.
    click(&p, &mut h, KEEP);
    let last = h.modals.last().unwrap();
    assert_eq!(entries(last), ["set:a:b", "set:old"]);
    last.check().unwrap();
    click(&p, &mut h, "set:a:b");
    assert_eq!(upload(&h).1, 7);
    click(&p, &mut h, DELETE_MODE);
    assert_eq!(
        entries(h.modals.last().unwrap()),
        ["delete:a:b", "delete:old"]
    );
    click(&p, &mut h, "delete:a:b");
    assert_eq!(entries(h.modals.last().unwrap()), ["delete:old"]);
    let calls = h.rest_calls.len();
    click(&p, &mut h, "set:a:b");
    assert_eq!(
        h.rest_calls.len(),
        calls,
        "a preset that is gone sets nothing"
    );
}

#[test]
fn another_account_and_other_people_are_not_touched() {
    let p = StatusPresets::new();
    let mut h = host();
    open(&p, &mut h, 2);
    assert_eq!(h.notes.len(), 1, "told to switch");
    open(&p, &mut h, 3);
    assert_eq!(h.notes.len(), 1);
    assert!(h.modals.is_empty() && h.rest_calls.is_empty());
}

#[test]
fn presets_are_bounded_and_survive_the_store() {
    let mut h = host();
    for i in 0..MAX_PRESETS + 5 {
        let preset = Preset {
            name: format!("n{i}"),
            ..lunch()
        };
        assert_eq!(keep(&mut h, preset).is_ok(), i < MAX_PRESETS);
    }
    let again = Preset {
        name: "N0".into(),
        state: Some("invisible".into()),
        ..lunch()
    };
    assert!(
        keep(&mut h, again.clone()).is_ok(),
        "the same name is replaced"
    );
    assert_eq!(load(&h).len(), MAX_PRESETS);
    assert_eq!(load(&h)[0], again);
    window(&h, false, None).check().unwrap();
}

#[test]
fn it_watches_nothing_but_its_command_and_its_window() {
    let p = StatusPresets::new();
    assert!(!p.wants_gateway());
    for route in ["/users/@me/settings-proto/1", "/channels/1/messages"] {
        assert!(!p.wants(&EventKind::RestRequest {
            method: "PATCH",
            route
        }));
    }
}
