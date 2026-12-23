use super::*;
use crate::testutil::{Rec, j};
use std::cell::{Cell, RefCell};

thread_local! {
    /// The files saved: name and text.
    static SAVED: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    /// Whether the disk refuses pages, and files.
    static FULL: Cell<bool> = const { Cell::new(false) };
    /// Files started and not dropped yet.
    static OPEN: Cell<i32> = const { Cell::new(0) };
}

struct Memory(Vec<String>);

impl ExportFile for Memory {
    fn write(&mut self, page: &str) -> std::io::Result<()> {
        if FULL.get() {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.0.push(page.to_string());
        Ok(())
    }
    fn save(
        &mut self,
        name: &str,
        head: &str,
        between: &str,
        tail: &str,
    ) -> std::io::Result<String> {
        if FULL.get() {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        let pages: Vec<&str> = self.0.iter().rev().map(String::as_str).collect();
        let text = format!("{head}{}{tail}", pages.join(between));
        SAVED.with(|s| s.borrow_mut().push((name.to_string(), text)));
        Ok(format!("D:/dl/{name}"))
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        OPEN.set(OPEN.get() - 1);
    }
}

fn plugin() -> ExportMessages {
    ExportMessages::with_files(|| {
        OPEN.set(OPEN.get() + 1);
        Ok(Box::new(Memory(Vec::new())))
    })
}

fn saved() -> Vec<(String, String)> {
    SAVED.with(|s| s.borrow_mut().drain(..).collect())
}

fn host(account: u64) -> Rec {
    Rec {
        self_id: Some(account),
        draws_modals: true,
        ..Rec::default()
    }
    .answer(
        "GET",
        "/channels/9",
        200,
        r#"{"id":"9","name":"general","guild_id":"7"}"#,
    )
}

/// Messages `ids`, newest first, as Discord answers.
fn page(ids: impl DoubleEndedIterator<Item = u64>) -> String {
    let m: Vec<String> = ids
        .rev()
        .map(|i| format!(r#"{{"id":"{i}","type":0,"content":"n{i}","author":{{"username":"u"}}}}"#))
        .collect();
    format!("[{}]", m.join(","))
}

const FIRST: &str = "/channels/9/messages?limit=100";

fn before(id: u64) -> String {
    format!("{FIRST}&before={id}")
}

fn ui(p: &ExportMessages, h: &mut Rec, event: UiEvent<'_>) {
    assert_eq!(p.on_event(h, Event::Ui(event)), Verdict::Pass);
}

/// Opens the channel's window, types `range` and presses `format`.
fn start(p: &ExportMessages, h: &mut Rec, range: &str, format: &str) {
    ui(
        p,
        h,
        UiEvent::ChannelMenuAction {
            entry: MENU_CHANNEL,
            channel_id: 9,
            guild_id: Some(7),
        },
    );
    if !range.is_empty() {
        ui(
            p,
            h,
            UiEvent::ModalField {
                modal: ASK,
                field: RANGE,
                value: range,
            },
        );
    }
    press(p, h, ASK, format);
}

fn press(p: &ExportMessages, h: &mut Rec, modal: &str, action: &str) {
    ui(p, h, UiEvent::ModalAction { modal, action });
}

/// Fires the newest timer.
fn tick(p: &ExportMessages, h: &mut Rec) {
    let tag = h.scheduled.last().expect("a timer").1.clone();
    p.on_event(
        h,
        Event::Dispatch {
            name: TIMER_EVENT,
            payload: &mut Rec::timer_frame(&tag),
            extra: &mut Vec::new(),
        },
    );
}

fn command(p: &ExportMessages, h: &mut Rec, options: &[(&str, &str)]) -> String {
    let options: Vec<String> = options
        .iter()
        .map(|(k, v)| format!(r#"{{"type":3,"name":"{k}","value":"{v}"}}"#))
        .collect();
    let mut body = j(&format!(
        r#"{{"type":2,"channel_id":"9","data":{{"name":"phoecord","options":[{{"type":1,"name":"export","options":[{}]}}]}}}}"#,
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
    p.command().run(
        h,
        &Args {
            options: Vec::new(),
        },
    )
}

fn messages_of(json: &str) -> Vec<u64> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap();
    let list = v["messages"].as_array().unwrap();
    assert_eq!(v["count"], list.len());
    list.iter()
        .map(|m| m["id"].as_str().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn a_range_is_a_number_a_date_or_everything() {
    assert_eq!(Range::parse(""), Some(Range::All));
    assert_eq!(Range::parse(" All "), Some(Range::All));
    assert_eq!(Range::parse("500"), Some(Range::Last(500)));
    assert_eq!(Range::parse("2015-01-01T00:00Z"), Some(Range::Since(0)));
    assert_eq!(
        Range::parse("2015-01-01T00:00:01Z"),
        Some(Range::Since(1000 << 22))
    );
    assert_eq!(Range::parse("2001-01-01"), Some(Range::Since(0)));
    // A day starts at midnight where the user is.
    assert_eq!(Range::parse("2026-12-01"), Range::parse("2026-12-01T00:00"));
    for bad in ["0", "-5", "yesterday", "2026-13-01", "9999-01-01", "5 days"] {
        assert_eq!(Range::parse(bad), None, "{bad}");
    }
}

#[test]
fn everything_is_read_page_by_page_and_saved_oldest_first() {
    let p = plugin();
    let mut h = host(1)
        .answer("GET", FIRST, 200, &page(151..=250))
        .answer("GET", &before(151), 200, &page(51..=150))
        // A short page is not the end: Discord may leave messages out.
        .answer("GET", &before(51), 200, &page(1..=50))
        .answer("GET", &before(1), 200, "[]");
    start(&p, &mut h, "", "json");
    assert_eq!(h.scheduled.len(), 1);
    for _ in 0..4 {
        tick(&p, &mut h);
    }
    let files = saved();
    assert_eq!(files.len(), 1);
    assert!(files[0].0.starts_with("general ") && files[0].0.ends_with(".json"));
    assert_eq!(messages_of(&files[0].1), (1..=250).collect::<Vec<_>>());
    // A pause between the pages, and nothing after the end.
    assert!(h.scheduled[1..].iter().all(|(ms, _)| *ms == PAUSE_MS));
    assert_eq!(h.scheduled.len(), 4);
    assert_eq!(OPEN.get(), 0);
    // The open window says where the file is.
    let last = format!("{:?}", h.modals.last().unwrap());
    assert!(last.contains("Saved 250 messages"), "{last}");
    assert!(h.notes.is_empty());
    assert!(
        h.logs
            .iter()
            .all(|l| !l.contains("general") && !l.contains("n1")),
        "{:?}",
        h.logs
    );
}

#[test]
fn the_last_n_and_a_date_stop_where_they_should() {
    let p = plugin();
    let mut h = host(1).answer("GET", FIRST, 200, &page(151..=250)).answer(
        "GET",
        "/channels/9/messages?limit=20&before=151",
        200,
        &page(131..=150),
    );
    start(&p, &mut h, "120", "json");
    tick(&p, &mut h);
    tick(&p, &mut h);
    assert_eq!(messages_of(&saved()[0].1), (131..=250).collect::<Vec<_>>());

    // Discord's first second is 1000 << 22.
    let at = |n: u64| (1000 + n) << 22;
    let ids = [at(0) - 5, at(0), at(3)];
    let mut h = host(1).answer("GET", FIRST, 200, &page(ids.into_iter()));
    start(&p, &mut h, "2015-01-01T00:00:01Z", "json");
    tick(&p, &mut h);
    assert_eq!(messages_of(&saved()[0].1), [at(0), at(3)]);
    assert_eq!(OPEN.get(), 0);
}

#[test]
fn a_rate_limit_waits_as_long_as_it_says() {
    let p = plugin();
    let mut h = host(1).answer_once("GET", FIRST, 429, r#"{"retry_after":2.5}"#);
    start(&p, &mut h, "3", "text");
    // The last 3 are asked for alone.
    let route = "/channels/9/messages?limit=3";
    h = h
        .answer_once("GET", route, 429, r#"{"retry_after":2.5}"#)
        .answer("GET", route, 200, &page(1..=3));
    tick(&p, &mut h);
    assert_eq!(h.scheduled.last().unwrap().0, 2750);
    tick(&p, &mut h);
    let text = &saved()[0].1;
    assert!(text.contains(": n1\n") && text.contains(": n3\n"), "{text}");
    // The host's own limiter says the same in words.
    assert_eq!(
        wait_ms(retry_in("rate limited: x, retry in 1.5s").unwrap()),
        1750
    );
    assert_eq!(wait_ms(1e9), MAX_WAIT_MS + 250);
}

#[test]
fn after_errors_it_stands_still_and_resumes_from_the_same_place() {
    let p = plugin();
    let mut h =
        host(1)
            .answer("GET", FIRST, 200, &page(151..=250))
            .answer("GET", &before(151), 500, "{}");
    start(&p, &mut h, "", "json");
    tick(&p, &mut h);
    for _ in 0..MAX_TRIES {
        tick(&p, &mut h);
    }
    let waits: Vec<u64> = h.scheduled[2..].iter().map(|(ms, _)| *ms).collect();
    assert_eq!(waits, [2000, 4000, 8000, 16000]);
    assert!(saved().is_empty());
    let stopped = h.modals.last().unwrap();
    assert!(
        stopped.buttons.iter().any(|b| b.id == RESUME),
        "{stopped:?}"
    );
    h = h
        .answer("GET", &before(151), 200, &page(100..=150))
        .answer("GET", &before(100), 200, "[]");
    press(&p, &mut h, RUN, RESUME);
    tick(&p, &mut h);
    tick(&p, &mut h);
    assert_eq!(messages_of(&saved()[0].1), (100..=250).collect::<Vec<_>>());
}

#[test]
fn a_full_disk_keeps_everything_for_the_next_try() {
    let p = plugin();
    let mut h =
        host(1)
            .answer("GET", FIRST, 200, &page(1..=5))
            .answer("GET", &before(1), 200, "[]");
    start(&p, &mut h, "", "json");
    FULL.set(true);
    tick(&p, &mut h);
    assert!(format!("{:?}", h.modals.last()).contains("could not be written"));
    FULL.set(false);
    press(&p, &mut h, RUN, RESUME);
    tick(&p, &mut h);
    // The file itself is refused at the end.
    FULL.set(true);
    tick(&p, &mut h);
    assert!(saved().is_empty());
    FULL.set(false);
    press(&p, &mut h, RUN, RESUME);
    assert_eq!(messages_of(&saved()[0].1), [1, 2, 3, 4, 5]);
    assert_eq!(OPEN.get(), 0);
}

#[test]
fn it_can_be_cancelled_or_stopped_with_what_is_there() {
    let p = plugin();
    let mut h = host(1).answer("GET", FIRST, 200, &page(151..=250));
    start(&p, &mut h, "", "json");
    tick(&p, &mut h);
    press(&p, &mut h, RUN, CANCEL);
    assert_eq!(OPEN.get(), 0, "the file is gone");
    let asked = h.rest_calls.len();
    tick(&p, &mut h);
    assert_eq!(h.rest_calls.len(), asked, "a late timer asks nothing");
    assert!(saved().is_empty());

    start(&p, &mut h, "", "json");
    tick(&p, &mut h);
    press(&p, &mut h, RUN, KEEP);
    assert_eq!(messages_of(&saved()[0].1).len(), 100);
}

#[test]
fn each_account_has_its_own_export() {
    let p = plugin();
    let mut one = host(1).answer("GET", FIRST, 200, &page(1..=2));
    let mut two = host(2).answer("GET", FIRST, 200, &page(3..=4));
    start(&p, &mut one, "", "json");
    start(&p, &mut two, "", "json");
    // A second one of the same account shows the first.
    let files = OPEN.get();
    start(&p, &mut one, "", "html");
    assert_eq!(OPEN.get(), files);
    assert_eq!(one.modals.last().unwrap().id, RUN);
    // One account's timer does nothing as the other.
    let tag = one.scheduled.last().unwrap().clone();
    let asked = two.rest_calls.len();
    let own = two.scheduled.last().unwrap().clone();
    two.scheduled.push(tag);
    tick(&p, &mut two);
    assert_eq!(two.rest_calls.len(), asked);
    two.scheduled.push(own);
    tick(&p, &mut two);
    tick(&p, &mut one);
    press(&p, &mut two, RUN, CANCEL);
    press(&p, &mut one, RUN, KEEP);
    let files = saved();
    assert_eq!(files.len(), 1);
    assert_eq!(messages_of(&files[0].1), [1, 2]);
}

#[test]
fn the_command_starts_shows_and_refuses() {
    let p = plugin();
    let mut h = host(1).answer("GET", "/channels/9/messages?limit=2", 200, &page(1..=2));
    assert_eq!(
        command(&p, &mut h, &[("action", "status")]),
        "No export is running."
    );
    assert!(command(&p, &mut h, &[("range", "soon")]).contains("neither"));
    assert!(command(&p, &mut h, &[("format", "pdf")]).contains("html"));
    assert!(command(&p, &mut h, &[("action", "x")]).contains("action"));
    assert!(command(&p, &mut h, &[("channel", "<#12>")]).contains("cannot read"));
    assert_eq!(OPEN.get(), 0);
    assert!(command(&p, &mut h, &[("range", "2")]).contains("Exporting #general"));
    assert!(command(&p, &mut h, &[]).contains("already running"));
    assert!(command(&p, &mut h, &[("action", "status")]).contains("0 / 2"));
    tick(&p, &mut h);
    let files = saved();
    assert!(files[0].0.ends_with(".html"));
    assert!(files[0].1.contains("id=\"m2\""));
    // No window was open: a notification says it.
    assert!(h.notes.last().unwrap().1.contains("Saved 2 messages"));
}

#[test]
fn a_dm_is_found_in_the_accounts_own_list_and_named_after_the_person() {
    let p = plugin();
    let mut h = host(1)
        .answer(
            "GET",
            "/users/@me/channels",
            200,
            r#"[{"id":"30","type":3,"recipients":[{"id":"5"},{"id":"6"}]},{"id":"31","type":1,"recipients":[{"id":"5","username":"ann"}]}]"#,
        )
        .answer(
            "GET",
            "/channels/31",
            200,
            r#"{"id":"31","type":1,"recipients":[{"id":"5","username":"ann"}]}"#,
        );
    let click = |user_id, guild_id| UiEvent::UserMenuAction {
        entry: MENU_DM,
        user_id,
        guild_id,
        channel_id: None,
    };
    ui(&p, &mut h, click(5, None));
    assert!(format!("{:?}", h.modals[0]).contains("Save ann to a file"));
    ui(&p, &mut h, click(77, None));
    assert_eq!(h.notes[0].1, "You have no DM with this person.");
    assert!(h.rest_calls.iter().all(|c| c.0.starts_with("GET ")));
    let asked = h.rest_calls.len();
    ui(&p, &mut h, click(5, Some(7)));
    assert_eq!(h.rest_calls.len(), asked);
}

#[test]
fn one_message_is_saved_as_text_as_equicord_does() {
    let p = plugin();
    let mut h = host(1).answer(
        "GET",
        "/channels/9/messages?limit=1&around=4",
        200,
        &page(4..=4),
    );
    ui(
        &p,
        &mut h,
        UiEvent::MenuAction {
            entry: MENU_MESSAGE,
            channel_id: 9,
            message_id: 4,
        },
    );
    let files = saved();
    assert!(files[0].0.starts_with("message-4-") && files[0].0.ends_with(".txt"));
    assert!(files[0].1.ends_with("] u: n4\n"));
    assert_eq!(OPEN.get(), 0);
}

#[test]
fn untouched_it_does_nothing_and_leaves_requests_alone() {
    let p = ExportMessages::new();
    assert!(!p.wants_gateway());
    for route in ["/channels/1/messages", "/channels/1"] {
        assert!(!p.wants(&EventKind::RestRequest {
            method: "GET",
            route
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route
        }));
    }
    let mut h = host(1);
    let mut other = j(
        r#"{"channel_id":"9","data":{"name":"phoecord","options":[{"type":1,"name":"rmcord","options":[]}]}}"#,
    );
    p.on_event(
        &mut h,
        Event::RestRequest {
            method: "POST",
            route: "/interactions",
            body: Some(&mut other),
        },
    );
    press(&p, &mut h, "someone else's", "html");
    assert!(h.rest_calls.is_empty() && h.scheduled.is_empty() && h.modals.is_empty());
}

#[test]
fn a_file_name_is_short_and_has_no_folders() {
    let named = |name: &str| {
        let c = Channel {
            id: 9,
            name: name.into(),
            ..Channel::default()
        };
        file_name(&c, Format::Text)
    };
    assert!(named("../../x").starts_with(".._.._x 2"));
    assert!(named("").starts_with("9 2"));
    let long = named(&"я".repeat(300));
    assert!(
        long.chars().count() < 90 && long.ends_with(".txt"),
        "{long}"
    );
}
