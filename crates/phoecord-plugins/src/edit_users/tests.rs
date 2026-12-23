use super::*;
use crate::testutil::{Rec, j};

const G: u64 = 100_000_000_000_000_001;
const CHANNEL: u64 = 110_000_000_000_000_001;
const ME: u64 = 200_000_000_000_000_001;
const ALT: u64 = 200_000_000_000_000_002;
const BOB: u64 = 200_000_000_000_000_003;
const ANN: u64 = 200_000_000_000_000_004;

fn plugin() -> EditUsers {
    EditUsers::with(Arc::default(), Arc::default())
}

fn users(lines: &[&str]) -> Val {
    Val::List(lines.iter().map(|l| Val::Str((*l).into())).collect())
}

/// Bob is "Boss" to you, Ann is "Ann Lee".
fn host() -> Rec {
    let mut h = Rec {
        self_id: Some(ME),
        other_accounts: vec![ALT],
        draws_modals: true,
        ..Rec::default()
    }
    .with(
        SETTING,
        users(&[
            &format!(r#"{{"id":"{BOB}","name":"Boss"}}"#),
            &format!(r#"{{"id":"{ANN}","name":"Boss Lady"}}"#),
        ]),
    );
    h.channel_guilds.insert(CHANNEL, G);
    h
}

fn send(p: &EditUsers, h: &mut Rec, name: &str, d: &mut Val) -> Verdict {
    p.on_event(
        h,
        Event::Dispatch {
            name,
            payload: d,
            extra: &mut Vec::new(),
        },
    )
}

fn request(p: &EditUsers, h: &mut Rec, method: &str, route: &str, body: &mut Val) -> Verdict {
    let kind = EventKind::RestRequest { method, route };
    if !p.wants(&kind) {
        return Verdict::Pass;
    }
    p.on_event(
        h,
        Event::RestRequest {
            method,
            route,
            body: Some(body),
        },
    )
}

fn answered(p: &EditUsers, h: &mut Rec, method: &str, route: &str, body: &mut Val) -> Verdict {
    assert!(
        p.wants(&EventKind::RestResponse { method, route }),
        "{route}"
    );
    p.on_event(
        h,
        Event::RestResponse {
            method,
            route,
            status: 200,
            body,
        },
    )
}

fn member(user: u64, username: &str, nick: &str) -> Val {
    j(&format!(
        r#"{{"guild_id":"{G}","user":{{"id":"{user}","username":"{username}","global_name":null}},"nick":{nick}}}"#
    ))
}

/// Bob ("Bobby" on the server) and Ann (no nickname) have been seen.
fn seen(p: &EditUsers, h: &mut Rec) {
    for mut m in [member(BOB, "bob", r#""Bobby""#), member(ANN, "ann", "null")] {
        assert_eq!(send(p, h, "GUILD_MEMBER_UPDATE", &mut m), Verdict::Changed);
    }
}

fn ui(p: &EditUsers, h: &mut Rec, event: UiEvent<'_>) {
    assert_eq!(p.on_event(h, Event::Ui(event)), Verdict::Pass);
}

fn open(p: &EditUsers, h: &mut Rec, user: u64) {
    let event = UiEvent::UserMenuAction {
        entry: MENU,
        user_id: user,
        guild_id: Some(G),
        channel_id: Some(CHANNEL),
    };
    ui(p, h, event);
}

fn field(p: &EditUsers, h: &mut Rec, field: &str, value: &str) {
    let event = UiEvent::ModalField {
        modal: WINDOW,
        field,
        value,
    };
    ui(p, h, event);
}

fn click(p: &EditUsers, h: &mut Rec, action: &str) {
    let event = UiEvent::ModalAction {
        modal: WINDOW,
        action,
    };
    ui(p, h, event);
}

/// The host applies what was written.
fn applied(h: &mut Rec) {
    for (key, value) in std::mem::take(&mut h.written) {
        h.settings.insert(key, value);
    }
}

#[test]
fn a_name_is_shown_wherever_the_client_is_given_the_member() {
    let (p, mut h) = (plugin(), host());
    let mut m = j(&format!(
        r#"{{"id":"1","guild_id":"{G}","content":"hi <@{ANN}>",
            "author":{{"id":"{BOB}","username":"bob"}},"member":{{"nick":"Bobby"}},
            "mentions":[{{"id":"{ANN}","username":"ann","member":{{"nick":null}}}}]}}"#
    ));
    assert_eq!(send(&p, &mut h, "MESSAGE_CREATE", &mut m), Verdict::Changed);
    assert_eq!(m.str_at(&["member", "nick"]), Some("Boss"));
    let ann = &m.get("mentions").unwrap().as_list()[0];
    assert_eq!(ann.str_at(&["member", "nick"]), Some("Boss Lady"));
    assert_eq!(
        m.str_at(&["author", "username"]),
        Some("bob"),
        "only the nick"
    );
    assert_eq!(
        m.str_at(&["content"]),
        Some(format!("hi <@{ANN}>").as_str())
    );

    let mut profile = j(&format!(
        r#"{{"user":{{"id":"{BOB}","username":"bob"}},"guild_member":{{"nick":null}}}}"#
    ));
    h.query = Some(format!("guild_id={G}"));
    let route = format!("/users/{BOB}/profile");
    assert_eq!(
        answered(&p, &mut h, "GET", &route, &mut profile),
        Verdict::Changed
    );
    assert_eq!(profile.str_at(&["guild_member", "nick"]), Some("Boss"));

    // Someone who is not edited.
    let mut other = member(9, "zed", r#""Z""#);
    assert_eq!(
        send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut other),
        Verdict::Pass
    );
    assert_eq!(other.str_at(&["nick"]), Some("Z"));
}

#[test]
fn a_server_nickname_wins_when_preferred() {
    let p = plugin();
    let line = format!(r#"{{"id":"{BOB}","name":"Boss","preferServerNicks":true}}"#);
    let mut h = host().with(SETTING, users(&[&line]));
    let mut with = member(BOB, "bob", r#""Bobby""#);
    assert_eq!(
        send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut with),
        Verdict::Pass
    );
    assert_eq!(with.str_at(&["nick"]), Some("Bobby"));
    let mut without = member(BOB, "bob", "null");
    assert_eq!(
        send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut without),
        Verdict::Changed
    );
    assert_eq!(without.str_at(&["nick"]), Some("Boss"));
}

#[test]
fn a_nickname_change_never_carries_the_given_name() {
    let (p, mut h) = (plugin(), host());
    seen(&p, &mut h);
    let route = |user: u64| format!("/guilds/{G}/members/{user}");
    // The window saved as the client filled it, with a role changed.
    let mut body = j(r#"{"nick":"Boss","roles":["5"]}"#);
    assert_eq!(
        request(&p, &mut h, "PATCH", &route(BOB), &mut body),
        Verdict::Changed
    );
    assert_eq!(body.str_at(&["nick"]), Some("Bobby"));
    assert_eq!(body.get("roles").unwrap().as_list().len(), 1);
    let mut body = j(r#"{"nick":"Boss Lady"}"#);
    request(&p, &mut h, "PATCH", &route(ANN), &mut body);
    assert_eq!(body.get("nick"), Some(&Val::Null), "she has none");
    // One a moderator typed goes out.
    let mut body = j(r#"{"nick":"Robert"}"#);
    assert_eq!(
        request(&p, &mut h, "PATCH", &route(BOB), &mut body),
        Verdict::Pass
    );
    assert_eq!(body.str_at(&["nick"]), Some("Robert"));
    // A member never seen on that server: no nickname is sent at all.
    let mut body = j(r#"{"nick":"Boss","mute":true}"#);
    let elsewhere = format!("/guilds/{}/members/{BOB}", G + 1);
    assert_eq!(
        request(&p, &mut h, "PATCH", &elsewhere, &mut body),
        Verdict::Changed
    );
    assert_eq!(body, j(r#"{"mute":true}"#));
}

#[test]
fn the_answer_to_a_nickname_change_is_shown_edited_too() {
    let (p, mut h) = (plugin(), host());
    seen(&p, &mut h);
    let route = format!("/guilds/{G}/members/{BOB}");
    let mut body = member(BOB, "bob", r#""Robert""#);
    assert_eq!(
        answered(&p, &mut h, "PATCH", &route, &mut body),
        Verdict::Changed
    );
    assert_eq!(body.str_at(&["nick"]), Some("Boss"));
    let mut body = j(r#"{"nick":"Boss"}"#);
    request(&p, &mut h, "PATCH", &route, &mut body);
    assert_eq!(body.str_at(&["nick"]), Some("Robert"), "the new real one");
}

#[test]
fn a_sent_or_edited_message_and_a_thread_say_the_real_name() {
    let (p, mut h) = (plugin(), host());
    seen(&p, &mut h);
    let cases = [
        ("POST", format!("/channels/{CHANNEL}/messages")),
        ("PATCH", format!("/channels/{CHANNEL}/messages/7")),
        ("POST", format!("/channels/{CHANNEL}/threads")),
        ("POST", format!("/channels/{CHANNEL}/messages/7/threads")),
        ("PATCH", format!("/channels/{CHANNEL}")),
    ];
    for (method, route) in &cases {
        // A copied mention, in every text of the request; a reply keeps its reference.
        let mut body = j(&format!(
            r#"{{"content":"@Boss look, @Boss Lady: <@{BOB}>","name":"with @Boss",
                "message":{{"content":"@Boss"}},"message_reference":{{"message_id":"5"}},
                "attachments":[{{"id":"0","filename":"@Boss.png"}}]}}"#
        ));
        assert_eq!(
            request(&p, &mut h, method, route, &mut body),
            Verdict::Changed,
            "{route}"
        );
        let content = format!("@Bobby look, @ann: <@{BOB}>");
        assert_eq!(body.str_at(&["content"]), Some(content.as_str()));
        assert_eq!(body.str_at(&["name"]), Some("with @Bobby"));
        assert_eq!(body.str_at(&["message", "content"]), Some("@Bobby"));
        assert_eq!(body.str_at(&["message_reference", "message_id"]), Some("5"));
        let file = &body.get("attachments").unwrap().as_list()[0];
        assert_eq!(
            file.str_at(&["filename"]),
            Some("@Boss.png"),
            "a file's own name"
        );
    }
    let mut command = j(&format!(
        r#"{{"channel_id":"{CHANNEL}","data":{{"name":"say","options":[{{"name":"text","value":"hi @Boss!"}}]}}}}"#
    ));
    request(&p, &mut h, "POST", "/interactions", &mut command);
    let option = &command.at(&["data", "options"]).unwrap().as_list()[0];
    assert_eq!(option.str_at(&["value"]), Some("hi @Bobby!"));
}

#[test]
fn your_own_words_are_left_alone() {
    let (p, mut h) = (plugin(), host());
    seen(&p, &mut h);
    let route = format!("/channels/{CHANNEL}/messages");
    for text in [
        "my Boss is late",
        "@Bossy",
        "@Boss_1",
        "@boss",
        "a@b.c",
        "@",
        "@everyone",
    ] {
        let mut body = j(r#"{"content":""}"#);
        body.set("content", Val::Str(text.into()));
        assert_eq!(
            request(&p, &mut h, "POST", &route, &mut body),
            Verdict::Pass,
            "{text}"
        );
        assert_eq!(body.str_at(&["content"]), Some(text));
    }
    // A name of an edited user nothing was heard of is still not sent.
    let fresh = plugin();
    let mut body = j(r#"{"content":"@Boss hi"}"#);
    request(&fresh, &mut h, "POST", &route, &mut body);
    assert_eq!(body.str_at(&["content"]), Some("@user hi"));
}

#[test]
fn a_profile_save_never_carries_a_given_name() {
    let p = plugin();
    // The account was named before it was signed in here.
    let line = format!(r#"{{"id":"{ALT}","name":"My alt"}}"#);
    let mut h = host().with(SETTING, users(&[&line]));
    let mut own = member(ALT, "alt", r#""Al""#);
    assert_eq!(
        send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut own),
        Verdict::Pass
    );
    assert_eq!(
        own.str_at(&["nick"]),
        Some("Al"),
        "your accounts are never named"
    );
    let mut body = j(r#"{"global_name":"My alt","bio":"x"}"#);
    assert_eq!(
        request(&p, &mut h, "PATCH", "/users/@me", &mut body),
        Verdict::Changed
    );
    assert_eq!(body, j(r#"{"bio":"x"}"#));
    let mut body = j(r#"{"global_name":"Somebody"}"#);
    assert_eq!(
        request(&p, &mut h, "PATCH", "/users/@me", &mut body),
        Verdict::Pass
    );
    h.self_id = Some(ALT);
    let mut body = j(r#"{"nick":"My alt"}"#);
    let route = format!("/guilds/{G}/members/@me");
    assert_eq!(
        request(&p, &mut h, "PATCH", &route, &mut body),
        Verdict::Changed
    );
    assert_eq!(body.get("nick"), None);
}

#[test]
fn a_member_search_asks_for_the_real_user() {
    let (p, mut h) = (plugin(), host());
    seen(&p, &mut h);
    let search = |p: &EditUsers, h: &mut Rec, query: &str| {
        let mut payload = j(&format!(
            r#"{{"op":8,"d":{{"guild_id":["{G}"],"query":"{query}","limit":10}}}}"#
        ));
        assert!(p.wants(&EventKind::Send { op: 8 }));
        let send = Event::Send {
            op: 8,
            payload: &mut payload,
        };
        (
            p.on_event(h, send),
            payload.str_at(&["d", "query"]).unwrap().to_string(),
        )
    };
    assert_eq!(search(&p, &mut h, "boss"), (Verdict::Changed, "bob".into()));
    assert_eq!(search(&p, &mut h, "zed"), (Verdict::Pass, "zed".into()));
    assert_eq!(search(&p, &mut h, ""), (Verdict::Pass, String::new()));
}

#[test]
fn the_window_saves_and_the_name_shows_before_the_config_is_applied() {
    let p = plugin();
    let mut h = host();
    h.settings.clear();
    open(&p, &mut h, BOB);
    let window = h.modals.last().unwrap();
    assert_eq!(window.title, "Edit User");
    assert_eq!(window.buttons.len(), 3);
    field(&p, &mut h, "name", "  The \n Boss ");
    click(&p, &mut h, "save");
    assert_eq!(h.closed_modals, [WINDOW]);
    let (key, value) = h.written.last().unwrap().clone();
    assert_eq!(key, SETTING);
    assert_eq!(
        value,
        users(&[&format!(r#"{{"id":"{BOB}","name":"The Boss"}}"#)])
    );
    let mut m = member(BOB, "bob", "null");
    send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut m);
    assert_eq!(m.str_at(&["nick"]), Some("The Boss"));
    applied(&mut h);
    let mut m = member(BOB, "bob", "null");
    send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut m);
    assert_eq!(m.str_at(&["nick"]), Some("The Boss"));
    // The member is asked for again, by id alone.
    let tag = h.scheduled.last().unwrap().1.clone();
    let mut frame = Rec::timer_frame(&tag);
    send(&p, &mut h, TIMER_EVENT, &mut frame);
    let (op, d) = h.sent.last().unwrap();
    assert_eq!(*op, 8);
    assert_eq!(d.id_at(&["guild_id"]), Some(G));
    assert_eq!(
        d.get("user_ids").unwrap().as_list()[0].snowflake(),
        Some(BOB)
    );
    assert!(d.get("query").is_none());
    assert!(h.logs.iter().all(|l| !l.contains("Boss")), "{:?}", h.logs);
}

#[test]
fn reset_takes_everything_away_and_the_old_name_still_never_leaves() {
    let (p, mut h) = (plugin(), host());
    seen(&p, &mut h);
    open(&p, &mut h, BOB);
    click(&p, &mut h, "reset");
    applied(&mut h);
    let mut m = member(BOB, "bob", r#""Bobby""#);
    assert_eq!(
        send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut m),
        Verdict::Pass
    );
    assert!(parse(h.settings.get(SETTING)).keys().eq([&ANN]));
    // The client may still show it; also after a restart (a new plugin, the same store).
    for p in [p, plugin()] {
        let mut body = j(r#"{"nick":"Boss"}"#);
        let route = format!("/guilds/{G}/members/{BOB}");
        assert_eq!(
            request(&p, &mut h, "PATCH", &route, &mut body),
            Verdict::Changed
        );
        assert_ne!(body.str_at(&["nick"]), Some("Boss"));
        let mut body = j(r#"{"content":"@Boss"}"#);
        let route = format!("/channels/{CHANNEL}/messages");
        assert_eq!(
            request(&p, &mut h, "POST", &route, &mut body),
            Verdict::Changed
        );
    }
}

#[test]
fn a_click_on_a_line_keeps_what_was_typed() {
    let (p, mut h) = (plugin(), host());
    open(&p, &mut h, BOB);
    click(&p, &mut h, "prefer-nicks");
    assert_eq!(h.modals.len(), 2, "drawn again");
    // The window that was replaced says its fields, then that it closed.
    field(&p, &mut h, "name", "Chief");
    let replaced = UiEvent::ModalClosed {
        modal: WINDOW,
        reason: CloseReason::Replaced,
    };
    ui(&p, &mut h, replaced);
    assert_eq!(h.modals.len(), 3, "with what was typed");
    let replaced = UiEvent::ModalClosed {
        modal: WINDOW,
        reason: CloseReason::Replaced,
    };
    ui(&p, &mut h, replaced);
    assert_eq!(h.modals.len(), 3, "and that is the end of it");
    click(&p, &mut h, "save");
    let edit = &parse(Some(&h.written.last().unwrap().1))[&BOB];
    assert_eq!(edit.name.as_deref(), Some("Chief"));
    assert!(edit.prefer_server_nicks);
}

#[test]
fn a_closed_window_changes_nothing() {
    let (p, mut h) = (plugin(), host());
    open(&p, &mut h, BOB);
    field(&p, &mut h, "name", "Chief");
    click(&p, &mut h, "cancel");
    click(&p, &mut h, "save");
    assert_eq!((h.modals.len(), h.notes.len()), (1, 0));
    // A host that draws no windows says so.
    h.draws_modals = false;
    open(&p, &mut h, BOB);
    assert_eq!(h.notes.len(), 1);
    assert!(h.written.is_empty());
}

#[test]
fn show_me_your_names_line_is_not_taken_for_the_nickname() {
    use crate::show_me_your_name::ShowMeYourName;
    let names: Arc<Names> = Arc::default();
    let first = ShowMeYourName::with_model(names.clone());
    let p = EditUsers::with(names.clone(), Arc::default());
    let mut h = host();
    let mut m = member(BOB, "bob", r#""Bobby""#);
    first.on_event(
        &mut h,
        Event::Dispatch {
            name: "GUILD_MEMBER_UPDATE",
            payload: &mut m,
            extra: &mut Vec::new(),
        },
    );
    assert_eq!(m.str_at(&["nick"]), Some("bob (Bobby)"));
    send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut m);
    assert_eq!(m.str_at(&["nick"]), Some("Boss"));
    // The same payload read by a model after that keeps the real nickname.
    names.observe("GUILD_MEMBER_UPDATE", &m);
    assert_eq!(names.real_nick(G, BOB), Some(Some("Bobby".into())));
    let mut body = j(r#"{"nick":"Boss"}"#);
    request(
        &p,
        &mut h,
        "PATCH",
        &format!("/guilds/{G}/members/{BOB}"),
        &mut body,
    );
    assert_eq!(body.str_at(&["nick"]), Some("Bobby"));
}

#[test]
fn it_is_off_by_default_runs_last_and_the_observer_changes_nothing() {
    let all = crate::builtin();
    let at = |id: &str| all.iter().position(|p| p.manifest().id == id).unwrap();
    // Only PhoeCord's own commands come after it.
    assert_eq!(at(PLUGIN_ID) + 2, all.len());
    assert!(at("show_me_your_name") < at(PLUGIN_ID));
    let chain = phoecord_plugin_runtime::Chain::new(vec![Box::new(plugin())]);
    chain.set_enabled(Vec::<String>::new());
    let mut h = host();
    let mut body = j(r#"{"content":"@Boss"}"#);
    let route = format!("/channels/{CHANNEL}/messages");
    chain.rest_request(&mut h, "POST", &route, Some(&mut body));
    assert_eq!(body.str_at(&["content"]), Some("@Boss"), "off: no effect");

    let model: Arc<Model> = Arc::default();
    let observer = EditUsers {
        observing: true,
        ..EditUsers::with(Arc::default(), model.clone())
    };
    let mut m = member(BOB, "bob", r#""Bobby""#);
    let before = m.clone();
    assert_eq!(
        send(&observer, &mut h, "GUILD_MEMBER_UPDATE", &mut m),
        Verdict::Pass
    );
    assert_eq!(m, before);
    assert_eq!(model.edits().len(), 2, "but the hooks can read them");
}

#[test]
fn the_setting_is_bounded_and_a_broken_line_is_left_out() {
    let lines: Vec<String> = (1..=MAX_USERS as u64 + 5)
        .map(|id| format!(r#"{{"id":"{id}","name":"n{id}"}}"#))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    assert_eq!(parse(Some(&users(&lines))).len(), MAX_USERS);
    let long = format!(r#"{{"id":"1","name":"{}"}}"#, "x".repeat(200));
    let broken = users(&["{", "7", r#"{"id":"x","name":"a"}"#, r#"{"id":"2"}"#, &long]);
    let read = parse(Some(&broken));
    assert_eq!(read.len(), 1);
    assert_eq!(read[&1].name.as_ref().unwrap().len(), MAX_NAME);
    assert!(parse(None).is_empty());
    assert_eq!(parse(Some(&to_val(&read))), read, "and back");
}

#[test]
fn a_colour_is_kept_for_the_header_hook() {
    let model: Arc<Model> = Arc::default();
    let p = EditUsers::with(Arc::default(), model.clone());
    let mut h = host();
    // Before the plugin has run the loader reads the config itself.
    model.start_with(Some(&users(&[r#"{"id":"5","color":"00ff00"}"#])));
    assert_eq!(model.color(5), Some((0x00_ff00, false)));
    open(&p, &mut h, BOB);
    field(&p, &mut h, "color", "purple");
    click(&p, &mut h, "save");
    assert!(h.written.is_empty(), "not a colour");
    let alert = |i: &ModalItem| matches!(i, ModalItem::Alert(_));
    assert!(h.modals.last().unwrap().body.iter().any(alert));
    field(&p, &mut h, "color", " #F80 ");
    click(&p, &mut h, "over-role");
    click(&p, &mut h, "save");
    assert_eq!(model.color(BOB), Some((0xff_8800, true)));
    assert_eq!(model.color(ANN), None);
    let edit = &parse(Some(&h.written.last().unwrap().1))[&BOB];
    assert_eq!(edit.name.as_deref(), Some("Boss"), "the name stays");
    model.start_with(None);
    assert!(model.color(BOB).is_some(), "the plugin's reading stands");
    open(&p, &mut h, BOB);
    click(&p, &mut h, "remove-color");
    click(&p, &mut h, "save");
    assert_eq!(model.color(BOB), None);
}

#[test]
fn your_own_accounts_get_a_colour_and_nothing_else() {
    let model: Arc<Model> = Arc::default();
    let p = EditUsers::with(Arc::default(), model.clone());
    let mut h = host();
    for own in [ME, ALT] {
        open(&p, &mut h, own);
        let fields = |i: &ModalItem| match i {
            ModalItem::Field { id, .. } => Some(id.clone()),
            _ => None,
        };
        let shown: Vec<String> = h
            .modals
            .last()
            .unwrap()
            .body
            .iter()
            .filter_map(fields)
            .collect();
        assert_eq!(shown, ["color"]);
        field(&p, &mut h, "color", "112233");
        click(&p, &mut h, "save");
        applied(&mut h);
        assert_eq!(model.color(own), Some((0x11_2233, false)));
        let mut m = member(own, "me", r#""Mine""#);
        assert_eq!(
            send(&p, &mut h, "GUILD_MEMBER_UPDATE", &mut m),
            Verdict::Pass
        );
        assert_eq!(m.str_at(&["nick"]), Some("Mine"));
    }
}

#[test]
fn pictures_go_to_the_hook_and_a_servers_own_give_way() {
    let model: Arc<Model> = Arc::default();
    let mut p = EditUsers::with(Arc::default(), model.clone());
    p.pictures = true;
    let mut h = host();
    open(&p, &mut h, ANN);
    field(&p, &mut h, "avatar", "http://e.org/a.png");
    click(&p, &mut h, "save");
    assert!(h.written.is_empty(), "https only");
    field(&p, &mut h, "avatar", "https://e.org/a.png");
    field(&p, &mut h, "banner", "https://e.org/b.gif");
    click(&p, &mut h, "keep-banner");
    assert!(h.modals.last().unwrap().check().is_ok());
    click(&p, &mut h, "save");
    applied(&mut h);
    let pictures = &model.pictures;
    assert_eq!(pictures.avatar(ANN).as_deref(), Some("https://e.org/a.png"));
    assert_eq!(pictures.banner(ANN).as_deref(), Some("https://e.org/b.gif"));

    let shown = |p: &EditUsers, h: &mut Rec| {
        let mut m = member(ANN, "ann", r#""Annie""#);
        m.set("avatar", Val::Str("aa".into()));
        m.set("banner", Val::Str("bb".into()));
        send(p, h, "GUILD_MEMBER_UPDATE", &mut m);
        m
    };
    let m = shown(&p, &mut h);
    assert_eq!(m.get("avatar"), Some(&Val::Null));
    assert_eq!(m.str_at(&["banner"]), Some("bb"), "kept as asked");
    // Where the loader has no such hook, the server's picture stays.
    p.pictures = false;
    assert_eq!(shown(&p, &mut h).str_at(&["avatar"]), Some("aa"));

    // Reset gives the user's own back.
    p.pictures = true;
    open(&p, &mut h, ANN);
    click(&p, &mut h, "reset");
    assert_eq!((pictures.avatar(ANN), pictures.banner(ANN)), (None, None));
    assert_eq!(shown(&p, &mut h).str_at(&["avatar"]), Some("aa"));
}

#[test]
fn a_profile_gets_a_banner_to_swap_only_while_the_hook_is_in() {
    let model: Arc<Model> = Arc::default();
    let mut p = EditUsers::with(Arc::default(), model.clone());
    p.pictures = true;
    let line = |user: u64| format!(r#"{{"id":"{user}","banner":"https://e.org/b.png"}}"#);
    let mut h = host().with(SETTING, users(&[&line(BOB), &line(ME)]));
    let profile = |user: u64, banner: &str| {
        j(&format!(
            r#"{{"user":{{"id":"{user}","username":"u","banner":{banner}}},
                "user_profile":{{"banner":{banner}}},"guild_member_profile":{{"banner":"srv"}}}}"#
        ))
    };
    let mut get = |user: u64, banner: &str| {
        let mut body = profile(user, banner);
        let route = format!("/users/{user}/profile");
        answered(&p, &mut h, "GET", &route, &mut body);
        body
    };
    assert_eq!(
        get(BOB, "null"),
        profile(BOB, "null"),
        "nobody would swap it"
    );
    model.pictures.mark_hooked(Picture::Banner);
    let body = get(BOB, "null");
    for part in ["user", "user_profile"] {
        assert_eq!(body.str_at(&[part, "banner"]), Some(crate::usrbg::STAND_IN));
    }
    assert_eq!(
        body.at(&["guild_member_profile", "banner"]),
        Some(&Val::Null)
    );
    let body = get(BOB, r#""own""#);
    assert_eq!(body.str_at(&["user", "banner"]), Some("own"));
    assert_eq!(
        get(ME, "null"),
        profile(ME, "null"),
        "never your own account"
    );
    assert_eq!(model.pictures.banner(ME), None);
}
