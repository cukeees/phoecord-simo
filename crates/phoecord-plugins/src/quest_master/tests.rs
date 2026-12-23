//! QuestMaster tests: synthetic quest payloads only, no network.

use super::*;
use crate::testutil::{Rec, j};
use phoecord_plugin_runtime::Chain;

const NOW: u64 = 1_800_000_000_000;

fn plugin() -> (QuestMaster, Fed<Engine>) {
    let p = QuestMaster::new();
    let st = p.state.clone();
    st.lock().clock = Some(NOW);
    (p, st)
}

fn quest(id: &str, tasks: &str, enrolled: bool, extra_status: &str) -> String {
    let enrolled_at = if enrolled {
        r#""enrolled_at":"2027-01-15T07:00:00.000000+00:00","#
    } else {
        ""
    };
    format!(
        r#"{{"id":"{id}","config":{{"expires_at":"2030-01-01T00:00:00+00:00",
        "application":{{"id":"555","name":"Game"}},
        "messages":{{"quest_name":"Quest {id}"}},
        "rewards_config":{{"rewards":[{{"type":4,"messages":{{"name":"700 Orbs"}}}}]}},
        "task_config_v2":{{"tasks":{tasks}}}}},
        "user_status":{{{enrolled_at}"completed_at":null{extra_status}}}}}"#
    )
}

fn quests_body(qs: &[String]) -> String {
    format!(r#"{{"quests":[{}]}}"#, qs.join(","))
}

fn set_answer(h: &mut Rec, method: &str, route: &str, body: &str) {
    let r = std::mem::take(h).answer(method, route, 200, body);
    *h = r;
}

fn fire(p: &QuestMaster, h: &mut Rec, tag: &str) {
    let mut f = Rec::timer_frame(tag);
    p.on_event(
        h,
        Event::Dispatch {
            name: TIMER_EVENT,
            payload: &mut f,
            extra: &mut Vec::new(),
        },
    );
}

/// Run `/phoecord quests <action> [quest]` the way the chain does: this plugin sees the
/// interaction first, the command answers, then the `cmd` timer runs the work.
fn command(p: &QuestMaster, h: &mut Rec, action: &str, quest: Option<&str>) -> String {
    let mut body =
        j(r#"{"type":2,"data":{"name":"phoecord","options":[{"name":"quests","type":1}]}}"#);
    p.on_event(
        h,
        Event::RestRequest {
            method: "POST",
            route: "/interactions",
            body: Some(&mut body),
        },
    );
    let mut options = vec![("action".to_string(), action.to_string())];
    if let Some(q) = quest {
        options.push(("quest".into(), q.into()));
    }
    let text = p.command().run(h, &Args { options });
    fire(p, h, CMD_TAG);
    text
}

fn fire_last(p: &QuestMaster, h: &mut Rec, kind: &str) {
    let tag = last_tag(h, kind);
    fire(p, h, &tag);
}

/// The newest pending tag of a kind (`task`, `traffic`, ...).
fn last_tag(h: &Rec, kind: &str) -> String {
    h.scheduled
        .iter()
        .rev()
        .find(|(_, t)| t.split('|').nth(1) == Some(kind))
        .map(|(_, t)| t.clone())
        .unwrap()
}

fn calls(h: &Rec, prefix: &str) -> Vec<Option<Val>> {
    h.rest_calls
        .iter()
        .filter(|(k, _)| k.starts_with(prefix))
        .map(|(_, b)| b.clone())
        .collect()
}

#[test]
fn detects_every_quest_type_like_the_script() {
    let d =
        |tasks: &str, app: Option<&str>| detect_type(&j(&format!(r#"{{"tasks":{tasks}}}"#)), app);
    assert_eq!(
        d(r#"{"WATCH_VIDEO":{"target":900}}"#, None),
        Some((Kind::Video, "WATCH_VIDEO".into(), 900.0))
    );
    assert_eq!(
        d(r#"{"WATCH_VIDEO_ON_MOBILE":{"target":60}}"#, None)
            .unwrap()
            .0,
        Kind::Video
    );
    assert_eq!(
        d(r#"{"PLAY_ON_DESKTOP":{"target":900}}"#, None).unwrap().0,
        Kind::Game
    );
    assert_eq!(
        d(r#"{"STREAM_ON_DESKTOP":{"target":900}}"#, None)
            .unwrap()
            .0,
        Kind::Stream
    );
    // Exact keys first: PLAY never steals PLAY_ACTIVITY.
    assert_eq!(d(r#"{"PLAY_ACTIVITY":{"target":600}}"#, None), None);
    assert_eq!(
        d(r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":1}}"#, None)
            .unwrap()
            .0,
        Kind::Achievement
    );
    // Fuzzy pass on the long keys.
    assert_eq!(
        d(r#"{"PLAY_ON_DESKTOP_XL":{"target":5}}"#, None),
        Some((Kind::Game, "PLAY_ON_DESKTOP_XL".into(), 5.0))
    );
    // Unknown key: nothing, also when the quest has an application.
    assert_eq!(d(r#"{"SOMETHING":{"target":7}}"#, Some("1")), None);
    assert_eq!(d(r#"{"SOMETHING":{"target":7}}"#, None), None);
    assert_eq!(d(r#"[]"#, Some("1")), None);
}

#[test]
fn video_quest_runs_enrolled_progress_steps_until_completed() {
    let (p, st) = plugin();
    let q = quest("1", r#"{"WATCH_VIDEO":{"target":10}}"#, true, "");
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer(
            "POST",
            "/quests/1/video-progress",
            200,
            r#"{"progress":{"WATCH_VIDEO":{"value":7}},"completed_at":null}"#,
        );
    assert_eq!(
        command(&p, &mut h, "start", None),
        h.t("quest_master-starting", &[])
    );
    // Opened, picker chosen, first cycle: GET twice, then the first progress step at once.
    assert_eq!(calls(&h, "GET /quests/@me").len(), 2);
    let steps = calls(&h, "POST /quests/1/video-progress");
    assert_eq!(steps.len(), 1);
    assert_eq!(
        steps[0].as_ref().unwrap().get("timestamp"),
        Some(&Val::Int(7))
    );
    assert_eq!(st.lock().cards["1"].cur, 7.0);
    // The queue waits 1.2–1.8 s; the task ticks after 1 s.
    let traffic = h
        .scheduled
        .iter()
        .find(|(_, t)| t.contains("|traffic|"))
        .unwrap()
        .0;
    assert!((1200..=1800).contains(&traffic));
    let task = last_tag(&h, "task");
    assert_eq!(
        h.scheduled.iter().find(|(_, t)| *t == task).unwrap().0,
        TICK_MS
    );
    // Next step is queued behind the pause, then sent when the queue turns.
    st.lock().clock = Some(NOW + 2000);
    fire(&p, &mut h, &task);
    assert_eq!(calls(&h, "POST /quests/1/video-progress").len(), 1);
    set_answer(
        &mut h,
        "POST",
        "/quests/1/video-progress",
        r#"{"progress":{"WATCH_VIDEO":{"value":10}},"completed_at":"2027-01-15T08:00:00+00:00"}"#,
    );
    fire_last(&p, &mut h, "traffic");
    let steps = calls(&h, "POST /quests/1/video-progress");
    assert_eq!(steps.len(), 2);
    assert_eq!(
        steps[1].as_ref().unwrap().get("timestamp"),
        Some(&Val::Int(10))
    );
    let s = st.lock();
    assert_eq!(s.cards["1"].status, Status::Completed);
    assert!(s.cards["1"].claimable);
    assert_eq!(h.notes.len(), 1);
    assert_eq!(h.notes[0].1, "Quest 1");
}

#[test]
fn video_never_runs_ahead_of_the_time_since_enrolment() {
    let (p, st) = plugin();
    // Enrolled 3 s ago: at most 3 + 10 seconds of video may be reported.
    let mut q = j(&quest(
        "1",
        r#"{"WATCH_VIDEO":{"target":100}}"#,
        true,
        r#","progress":{"WATCH_VIDEO":{"value":13}}"#,
    ));
    q.get_mut("user_status")
        .unwrap()
        .set("enrolled_at", Val::Str(fmt_iso(NOW - 3000)));
    let body = format!(r#"{{"quests":[{}]}}"#, q.to_json());
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &body);
    command(&p, &mut h, "start", None);
    assert!(calls(&h, "POST /quests/1/video-progress").is_empty());
    let task = last_tag(&h, "task");
    assert_eq!(
        h.scheduled.iter().find(|(_, t)| *t == task).unwrap().0,
        TICK_MS
    );
    assert_eq!(st.lock().cards["1"].cur, 13.0);
}

#[test]
fn unenrolled_quest_is_enrolled_first_and_skipped_when_gone() {
    let (p, st) = plugin();
    let q = quest("2", r#"{"WATCH_VIDEO":{"target":30}}"#, false, "");
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&[q]));
    command(&p, &mut h, "start", None);
    let enroll = calls(&h, "POST /quests/2/enroll");
    assert_eq!(enroll.len(), 1);
    assert_eq!(enroll[0], Some(j(r#"{"location":11,"is_targeted":false}"#)));
    // 404 (Rec's default): the quest is skipped and its card fails.
    let s = st.lock();
    assert!(s.skipped.contains("2"));
    assert_eq!(s.cards["2"].status, Status::Failed);
    assert!(h.logs.iter().any(|l| l.contains("unavailable (404)")));
}

#[test]
fn auto_enroll_off_leaves_the_quest_pending() {
    let (p, st) = plugin();
    let q = quest("3", r#"{"WATCH_VIDEO":{"target":30}}"#, false, "");
    let mut h = Rec::default().with("autoEnroll", Val::Bool(false)).answer(
        "GET",
        "/quests/@me",
        200,
        &quests_body(&[q]),
    );
    command(&p, &mut h, "start", None);
    assert!(calls(&h, "POST").is_empty());
    let s = st.lock();
    assert_eq!(s.cards["3"].status, Status::Pending);
    assert!(s.cards["3"].enroll_required);
    // Nothing queued: 4–6 s pause before the post-cycle wait.
    let (ms, _) = h
        .scheduled
        .iter()
        .find(|(_, t)| t.ends_with("|cyc|post"))
        .unwrap();
    assert!((4000..=6000).contains(ms));
}

#[test]
fn game_quest_sends_presence_and_desktop_heartbeats_then_restores() {
    let (p, st) = plugin();
    let q = quest("4", r#"{"PLAY_ON_DESKTOP":{"target":900}}"#, true, "");
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer(
            "GET",
            "/applications/public?application_ids=555",
            200,
            r#"[{"name":"Real Game"}]"#,
        )
        .answer(
            "POST",
            "/quests/4/heartbeat",
            200,
            r#"{"progress":{"PLAY_ON_DESKTOP":{"value":120}}}"#,
        );
    // The client's own presence before the run: a custom status and a real game.
    let mut presence = j(r#"{"op":3,"d":{"since":0,"status":"dnd","afk":false,
        "activities":[{"type":4,"name":"Custom Status","state":"hi"},{"type":0,"name":"Real"}]}}"#);
    let v = p.on_event(
        &mut h,
        Event::Send {
            op: 3,
            payload: &mut presence,
        },
    );
    assert_eq!(v, Verdict::Pass);
    command(&p, &mut h, "start", None);
    assert_eq!(
        calls(&h, "GET /applications/public?application_ids=555").len(),
        1
    );
    // applyExclusive + rpc(): only the fake game plays, the custom status stays.
    let (op, d) = h.sent.last().unwrap().clone();
    assert_eq!(op, 3);
    assert_eq!(d.str_at(&["status"]), Some("dnd"));
    let acts = d.get("activities").unwrap().as_list();
    assert_eq!(acts.len(), 2);
    assert_eq!(acts[0].str_at(&["name"]), Some("Custom Status"));
    assert_eq!(acts[1].str_at(&["name"]), Some("Real Game"));
    assert_eq!(acts[1].str_at(&["application_id"]), Some("555"));
    assert_eq!(acts[1].get("type"), Some(&Val::Int(0)));
    assert_eq!(
        acts[1].at(&["timestamps", "start"]),
        Some(&Val::Int(NOW as i64))
    );
    // A presence the client sends meanwhile keeps the fake game.
    let mut again = j(r#"{"op":3,"d":{"status":"idle","activities":[{"type":0,"name":"Real"}]}}"#);
    assert_eq!(
        p.on_event(
            &mut h,
            Event::Send {
                op: 3,
                payload: &mut again
            }
        ),
        Verdict::Changed
    );
    assert_eq!(
        again.at(&["d", "activities"]).unwrap().as_list()[0].str_at(&["name"]),
        Some("Real Game")
    );
    // The desktop heartbeat the client sends for a running game.
    let beats = calls(&h, "POST /quests/4/heartbeat");
    assert_eq!(
        beats[0],
        Some(j(r#"{"application_id":"555","terminal":false}"#))
    );
    assert_eq!(st.lock().cards["4"].cur, 120.0);
    let task = last_tag(&h, "task");
    let ms = h.scheduled.iter().find(|(_, t)| *t == task).unwrap().0;
    assert!((15_000..=20_000).contains(&ms));
    // The client's own heartbeat (QUESTS_SEND_HEARTBEAT_SUCCESS) moves progress too.
    let mut b = j(r#"{"quest_id":"4","progress":{"PLAY_ON_DESKTOP":{"value":900}}}"#);
    p.on_event(
        &mut h,
        Event::RestResponse {
            method: "POST",
            route: "/quests/4/heartbeat",
            status: 200,
            body: &mut b,
        },
    );
    assert_eq!(st.lock().cards["4"].cur, 900.0);
    // Next wake: target reached, the closing terminal beat, then completion and restore().
    fire(&p, &mut h, &task);
    fire_last(&p, &mut h, "traffic");
    let beats = calls(&h, "POST /quests/4/heartbeat");
    assert_eq!(
        beats.last().unwrap(),
        &Some(j(r#"{"application_id":"555","terminal":true}"#))
    );
    assert_eq!(st.lock().cards["4"].status, Status::Completed);
    let (op, d) = h.sent.last().unwrap().clone();
    assert_eq!(op, 3);
    assert_eq!(
        d.str_at(&["status"]),
        Some("idle"),
        "the latest real presence comes back"
    );
    assert!(p.spoof.lock().fake_games.is_empty());
}

#[test]
fn a_refused_desktop_heartbeat_falls_back_to_soft_heartbeats_and_hide_activity_hides() {
    let (p, _st) = plugin();
    let q = quest("14", r#"{"PLAY_ON_DESKTOP_V2":{"target":900}}"#, true, "");
    let mut h = Rec::default().with("hideActivity", Val::Bool(true)).answer(
        "GET",
        "/quests/@me",
        200,
        &quests_body(&[q]),
    );
    command(&p, &mut h, "start", None);
    assert!(h.sent.is_empty(), "hideActivity: no fake presence");
    fire_last(&p, &mut h, "task");
    fire_last(&p, &mut h, "traffic");
    let beats = calls(&h, "POST /quests/14/heartbeat");
    assert_eq!(
        beats[0],
        Some(j(r#"{"application_id":"555","terminal":false}"#))
    );
    assert_eq!(
        beats[1],
        Some(j(r#"{"stream_key":"call:14:1","terminal":false}"#))
    );
    assert!(
        h.logs
            .iter()
            .any(|l| l.contains("soft heartbeats from now on"))
    );
}

#[test]
fn stream_quest_uses_your_voice_channel_stream_key() {
    let (p, _st) = plugin();
    let q = quest("15", r#"{"STREAM_ON_DESKTOP":{"target":900}}"#, true, "");
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&[q]));
    h.self_id = Some(77);
    let mut join =
        j(r#"{"op":4,"d":{"guild_id":"9","channel_id":"8","self_mute":false,"self_deaf":false}}"#);
    p.on_event(
        &mut h,
        Event::Send {
            op: 4,
            payload: &mut join,
        },
    );
    command(&p, &mut h, "start", None);
    let beats = calls(&h, "POST /quests/15/heartbeat");
    assert_eq!(
        beats[0],
        Some(j(r#"{"stream_key":"guild:9:8:77","terminal":false}"#))
    );
    // A DM call: `call:{channel}:{you}`; leaving voice falls back to the script's soft keys.
    let mut call = j(
        r#"{"op":0,"t":"VOICE_STATE_UPDATE","d":{"user_id":"77","guild_id":null,"channel_id":"5"}}"#,
    );
    p.on_event(
        &mut h,
        Event::Dispatch {
            name: "VOICE_STATE_UPDATE",
            payload: &mut call,
            extra: &mut Vec::new(),
        },
    );
    assert_eq!(_st.lock().stream_key(&h).as_deref(), Some("call:5:77"));
    let mut leave = j(r#"{"op":4,"d":{"guild_id":null,"channel_id":null}}"#);
    p.on_event(
        &mut h,
        Event::Send {
            op: 4,
            payload: &mut leave,
        },
    );
    assert_eq!(_st.lock().stream_key(&h), None);
    // Someone else's voice state changes nothing.
    let mut other = j(r#"{"op":0,"t":"VOICE_STATE_UPDATE","d":{"user_id":"1","channel_id":"5"}}"#);
    p.on_event(
        &mut h,
        Event::Dispatch {
            name: "VOICE_STATE_UPDATE",
            payload: &mut other,
            extra: &mut Vec::new(),
        },
    );
    assert_eq!(_st.lock().stream_key(&h), None);
}

#[test]
fn soft_heartbeat_rotates_the_key_on_404() {
    let (p, _st) = plugin();
    let q = quest("5", r#"{"STREAM_ON_DESKTOP":{"target":900}}"#, true, "");
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&[q]));
    command(&p, &mut h, "start", None);
    // 404 on the first key: the next beat uses `game:<app id>`.
    fire_last(&p, &mut h, "task");
    fire_last(&p, &mut h, "traffic");
    let beats = calls(&h, "POST /quests/5/heartbeat");
    assert_eq!(beats.len(), 2);
    assert_eq!(
        beats[1],
        Some(j(r#"{"stream_key":"game:555","terminal":false}"#))
    );
}

#[test]
fn achievement_with_a_non_numeric_app_fails_cannot_auto_complete() {
    let (p, st) = plugin();
    let q = quest("7", r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":1}}"#, true, "")
        .replace(r#""id":"555""#, r#""id":"5x5""#);
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&[q]));
    command(&p, &mut h, "start", None);
    assert!(calls(&h, "POST").is_empty());
    assert!(calls(&h, "GET /oauth2").is_empty());
    let s = st.lock();
    assert_eq!(s.cards["7"].status, Status::Failed);
    assert!(s.skipped.contains("7"));
    assert!(
        h.logs
            .iter()
            .any(|l| l.contains("non-numeric appId \"5x5\""))
    );
    assert!(h.logs.iter().any(|l| l.contains("Cannot auto-complete")));
}

#[test]
fn achievement_bypass_runs_the_discord_says_flow_and_revokes_its_grant() {
    let (p, st) = plugin();
    let q = quest("7", r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":1}}"#, true, "");
    let authorize = "/oauth2/authorize?client_id=555&response_type=code&scope=identify%20applications.entitlements&state=";
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer(
            "GET",
            "/oauth2/tokens",
            200,
            r#"[{"id":"old","application":{"id":"555"}},{"id":"x","application":{"id":"9"}}]"#,
        )
        .answer(
            "GET",
            "/applications/public?application_ids=555",
            200,
            r#"[{"name":"Quest App"}]"#,
        )
        .answer(
            "POST",
            authorize,
            200,
            r#"{"location":"https://555.discordsays.com/cb?code=CODE1&state=s"}"#,
        )
        .answer(
            "POST",
            "/applications/555/proxy-tickets",
            200,
            r#"{"ticket":"t/1+"}"#,
        )
        .answer("DELETE", "/oauth2/tokens/new", 204, "{}")
        .answer_fetch(
            "POST",
            "https://555.discordsays.com/.proxy/acf/authorize",
            200,
            r#"{"token":"TOK"}"#,
        )
        .answer_fetch(
            "POST",
            "https://555.discordsays.com/.proxy/acf/quest/progress",
            200,
            r#"{"status":"ok"}"#,
        );
    command(&p, &mut h, "start", None);
    // No channel: straight to the bypass, which waits 60 s for consent.
    assert_eq!(calls(&h, "GET /oauth2/tokens").len(), 1);
    assert!(
        h.notes.iter().any(|(_, b)| b.contains("Quest App (555)")),
        "{:?}",
        h.notes
    );
    let wait = last_tag(&h, "task");
    assert_eq!(
        h.scheduled.iter().find(|(_, t)| *t == wait).unwrap().0,
        60_000
    );
    assert!(calls(&h, "POST").is_empty());
    // The grant list now also has the run's grant.
    set_answer(
        &mut h,
        "GET",
        "/oauth2/tokens",
        r#"[{"id":"old","application":{"id":"555"}},{"id":"new","application":{"id":"555"}}]"#,
    );
    assert_eq!(
        command(&p, &mut h, "consent", Some("1")),
        h.t("quest_master-consent-other", &[("id", "555")])
    );
    command(&p, &mut h, "consent", Some("555"));
    let auth = calls(&h, &format!("POST {authorize}"));
    assert_eq!(auth[0], Some(j(r#"{"authorize":true}"#)));
    assert_eq!(
        calls(&h, "POST /applications/555/proxy-tickets")[0],
        Some(j("{}"))
    );
    let referrer = "https://555.discordsays.com/?instance_id=example-cl-instance&platform=desktop&discord_proxy_ticket=t%2F1%2B";
    let (url, headers, body) = &h.fetch_calls[0];
    assert_eq!(url, "POST https://555.discordsays.com/.proxy/acf/authorize");
    let hv = |hs: &Vec<(String, String)>, n: &str| {
        hs.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone())
    };
    assert_eq!(
        hv(headers, "Content-Type").as_deref(),
        Some("application/json")
    );
    assert_eq!(hv(headers, "X-Auth-Token").as_deref(), Some(""));
    assert_eq!(hv(headers, "X-Discord-Quest-ID").as_deref(), Some("7"));
    assert_eq!(hv(headers, "Referer").as_deref(), Some(referrer));
    assert_eq!(body, &Some(j(r#"{"code":"CODE1"}"#)));
    let (url, headers, body) = &h.fetch_calls[1];
    assert_eq!(
        url,
        "POST https://555.discordsays.com/.proxy/acf/quest/progress"
    );
    assert_eq!(hv(headers, "X-Auth-Token").as_deref(), Some("TOK"));
    assert_eq!(body, &Some(j(r#"{"progress":1,"quest_id":"7"}"#)));
    // finally: only the grant the run created is revoked.
    assert_eq!(calls(&h, "DELETE /oauth2/tokens/").len(), 1);
    assert_eq!(calls(&h, "DELETE /oauth2/tokens/new").len(), 1);
    assert!(
        h.logs
            .iter()
            .any(|l| l.contains("completed via Discord Says"))
    );
    assert_eq!(st.lock().cards["7"].status, Status::Completed);
}

/// The task names its app in the newer config; the quest's own application is another one.
#[test]
fn an_achievement_goes_to_the_app_its_task_names_and_counts_only_when_taken() {
    let q = quest(
        "7",
        r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":3,"applications":[{"id":"777"}]}}"#,
        true,
        "",
    );
    assert_eq!(data::q_activity_app(&j(&q)).as_deref(), Some("777"));
    let (p, st) = plugin();
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer("GET", "/oauth2/tokens", 200, "[]")
        .answer(
            "POST",
            "/oauth2/authorize?client_id=777&response_type=code&scope=identify%20applications.entitlements&state=",
            200,
            r#"{"location":"https://777.discordsays.com/cb?code=C"}"#,
        )
        .answer_fetch(
            "POST",
            "https://777.discordsays.com/.proxy/acf/authorize",
            200,
            r#"{"token":"TOK"}"#,
        )
        .answer_fetch(
            "POST",
            "https://777.discordsays.com/.proxy/acf/quest/progress",
            200,
            r#"{"status":"error"}"#,
        );
    command(&p, &mut h, "start", None);
    command(&p, &mut h, "consent", Some("777"));
    // No proxy ticket: asked all the same, without a `Referer`.
    assert_eq!(h.fetch_calls.len(), 2);
    assert!(h.fetch_calls[0].1.iter().all(|(name, _)| name != "Referer"));
    assert_eq!(st.lock().cards["7"].status, Status::Failed);
}

#[test]
fn achievement_consent_timeout_or_deny_still_cleans_up_and_fails() {
    let (p, st) = plugin();
    let qs = [
        quest("7", r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":1}}"#, true, ""),
        quest("8", r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":1}}"#, true, ""),
    ];
    let mut h = Rec::default()
        .with("concurrentGames", Val::Int(1))
        .answer("GET", "/quests/@me", 200, &quests_body(&qs))
        .answer("GET", "/oauth2/tokens", 200, "[]");
    command(&p, &mut h, "start", Some("7"));
    // No answer in 60 s: declined, the grants are checked again, the quest fails.
    fire_last(&p, &mut h, "task");
    assert_eq!(calls(&h, "GET /oauth2/tokens").len(), 2);
    assert!(h.logs.iter().any(|l| l.contains("Consent declined")));
    assert!(calls(&h, "POST").is_empty());
    assert_eq!(st.lock().cards["7"].status, Status::Failed);
    assert_eq!(
        command(&p, &mut h, "deny", None),
        h.t("quest_master-consent-none", &[])
    );
    // `deny` answers a waiting prompt the same way.
    command(&p, &mut h, "retry", None);
    fire_last(&p, &mut h, "open");
    command(&p, &mut h, "start", Some("8"));
    assert!(st.lock().consent_wait.is_some());
    command(&p, &mut h, "deny", None);
    assert!(st.lock().consent_wait.is_none());
    assert_eq!(st.lock().cards["8"].status, Status::Failed);
    assert!(h.fetch_calls.is_empty());
}

#[test]
fn a_429_is_retried_after_retry_after_and_the_local_limit_too() {
    let (p, st) = plugin();
    let q = quest("8", r#"{"WATCH_VIDEO":{"target":30}}"#, true, "");
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer(
            "POST",
            "/quests/8/video-progress",
            429,
            r#"{"retry_after":2.5,"global":false}"#,
        );
    command(&p, &mut h, "start", None);
    assert!(
        h.logs
            .iter()
            .any(|l| l.contains("Retry 1/3 in 2.5s (HTTP 429)")),
        "{:?}",
        h.logs
    );
    let rt = last_tag(&h, "rt");
    let ms = h.scheduled.iter().find(|(_, t)| *t == rt).unwrap().0;
    assert!((2700..=3300).contains(&ms), "{ms}");
    assert_eq!(st.lock().traffic.parked.len(), 1);
    // Due: back in the queue; the queue is still in its pause, so it waits its turn.
    fire(&p, &mut h, &rt);
    assert_eq!(st.lock().traffic.queue.len(), 1);
    // The local limiter's refusal is a 429 with `retry_after` X.
    assert_eq!(
        retry_in_ms("rate limited: at most 5 Discord API calls per 5 s per plugin, retry in 1.5s"),
        Some(1500)
    );
    assert_eq!(retry_in_ms("nope"), None);
}

#[test]
fn three_retries_then_the_task_counts_a_failure() {
    let (p, st) = plugin();
    let q = quest("9", r#"{"WATCH_VIDEO":{"target":30}}"#, true, "");
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer(
            "POST",
            "/quests/9/video-progress",
            503,
            r#"{"message":"down"}"#,
        );
    command(&p, &mut h, "start", None);
    for _ in 0..3 {
        fire_last(&p, &mut h, "rt");
        fire_last(&p, &mut h, "traffic");
    }
    assert_eq!(calls(&h, "POST /quests/9/video-progress").len(), 4);
    assert!(
        h.logs
            .iter()
            .any(|l| l.contains("Request to /quests/9/video-progress failed: down"))
    );
    assert_eq!(st.lock().runs["9"].fails, 1);
}

#[test]
fn auto_claim_claims_after_completion() {
    let (p, st) = plugin();
    let q = quest("12", r#"{"WATCH_VIDEO":{"target":5}}"#, true, "");
    let mut h = Rec::default()
        .with("autoClaim", Val::Bool(true))
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer(
            "POST",
            "/quests/12/video-progress",
            200,
            r#"{"completed_at":"x"}"#,
        )
        .answer(
            "POST",
            "/quests/12/claim-reward",
            200,
            r#"{"claimed_at":"y"}"#,
        );
    command(&p, &mut h, "start", None);
    let claim = last_tag(&h, "claim");
    let ms = h.scheduled.iter().find(|(_, t)| *t == claim).unwrap().0;
    assert!((2500..=6000).contains(&ms));
    fire(&p, &mut h, &claim);
    let body = calls(&h, "POST /quests/12/claim-reward");
    assert_eq!(
        body[0].as_ref().unwrap().get("location"),
        Some(&Val::Int(11))
    );
    assert_eq!(st.lock().cards["12"].status, Status::Claimed);
}

#[test]
fn stop_cancels_timers_and_the_off_path_does_nothing() {
    let (p, st) = plugin();
    let q = quest("13", r#"{"WATCH_VIDEO":{"target":30}}"#, true, "");
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&[q]));
    command(&p, &mut h, "start", None);
    assert_eq!(
        command(&p, &mut h, "stop", None),
        h.t("quest_master-stopping", &[])
    );
    assert!(!h.cancelled.is_empty());
    assert_eq!(st.lock().phase, Phase::Idle);
    // A stale timer from the old session is ignored.
    let before = h.rest_calls.len();
    fire_last(&p, &mut h, "task");
    assert_eq!(h.rest_calls.len(), before);
    assert_eq!(
        command(&p, &mut h, "stop", None),
        h.t("quest_master-not-running", &[])
    );

    // Plugin off: the chain never delivers its timers, the command answers by itself.
    let (p2, st2) = plugin();
    let chain = Chain::new(vec![Box::new(p2)]);
    chain.set_enabled(Vec::<String>::new());
    let mut h2 = Rec::default();
    h2.plugins.insert(PLUGIN_ID.into(), false);
    let mut f = Rec::timer_frame("1|cyc|next");
    chain.dispatch(&mut h2, TIMER_EVENT, &mut f, &mut Vec::new());
    assert!(h2.rest_calls.is_empty());
    let cmd = QuestMaster::new().command();
    let text = cmd.run(
        &mut h2,
        &Args {
            options: vec![("action".into(), "start".into())],
        },
    );
    assert_eq!(text, h2.t("plugin-off", &[("id", PLUGIN_ID)]));
    assert!(st2.lock().pending.is_empty());
}

#[test]
fn list_status_and_claim_commands_answer_from_the_dashboard_state() {
    let (p, st) = plugin();
    let mut h = Rec::default();
    assert_eq!(
        command(&p, &mut h, "list", None),
        h.t("quest_master-list-empty", &[])
    );
    let qs = [
        quest("20", r#"{"WATCH_VIDEO":{"target":30}}"#, true, ""),
        quest(
            BLACKLISTED_QUEST_ID,
            r#"{"WATCH_VIDEO":{"target":30}}"#,
            true,
            "",
        ),
    ];
    set_answer(&mut h, "GET", "/quests/@me", &quests_body(&qs));
    command(&p, &mut h, "list", None);
    let list = command(&p, &mut h, "list", None);
    assert!(
        list.contains("`20`") && list.contains("700 Orbs") && list.contains("ORBS"),
        "{list}"
    );
    assert!(!list.contains(BLACKLISTED_QUEST_ID));
    st.lock().cards.insert(
        "20".into(),
        Card {
            name: "Quest 20".into(),
            kind: Kind::Video,
            cur: 30.0,
            max: 30.0,
            status: Status::Completed,
            claimable: true,
            claim: ClaimState::None,
            enroll_required: false,
            order: 0,
        },
    );
    assert!(command(&p, &mut h, "status", None).contains("Quest 20"));
    assert_eq!(
        command(&p, &mut h, "claim", None),
        h.t("quest_master-claim-missing", &[])
    );
    command(&p, &mut h, "claim", Some("20"));
    // Rec answers 404: the claim needs action (captcha) in Discord.
    assert_eq!(st.lock().cards["20"].claim, ClaimState::Failed);
    assert_eq!(calls(&h, "POST /quests/20/claim-reward").len(), 1);
    assert!(command(&p, &mut h, "bogus", None).contains("bogus"));
}

#[test]
fn autostart_opens_the_picker_and_logs_to_the_file() {
    let (p, st) = plugin();
    let q = quest("30", r#"{"WATCH_VIDEO":{"target":30}}"#, true, "");
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&[q]));
    let mut ready = j(
        r#"{"op":0,"t":"READY","d":{"guilds":[{"id":"1","channels":[{"id":"50","type":2,"position":3}]}]}}"#,
    );
    ready_and_tick(&p, &mut h, &mut ready);
    let s = st.lock();
    assert_eq!(s.phase, Phase::Picker);
    assert_eq!(s.heartbeat_channel(), Some(50));
    assert!(calls(&h, "POST").is_empty());
    assert!(h.logs.iter().any(|l| l.contains("questmaster.log")));
    drop(s);
    // `start <id>` picks only that quest.
    command(&p, &mut h, "start", Some("30"));
    assert_eq!(st.lock().phase, Phase::Running);
}

/// Two accounts signed in: the quests listed at the start are those of the one on screen.
#[test]
fn autostart_is_the_account_on_screens() {
    let (p, st) = plugin();
    let q = quest("30", r#"{"WATCH_VIDEO":{"target":30}}"#, true, "");
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&[q]));
    h.shown = vec![2];
    let ready = || j(r#"{"op":0,"t":"READY","d":{"guilds":[]}}"#);
    h.self_id = Some(1);
    ready_and_tick(&p, &mut h, &mut ready());
    assert_eq!(st.lock().phase, Phase::Idle);
    assert!(calls(&h, "GET /quests/@me").is_empty());
    h.self_id = Some(2);
    ready_and_tick(&p, &mut h, &mut ready());
    assert_eq!(st.lock().phase, Phase::Picker);
}

/// The account was switched since the list was taken: the window lists the new one's quests.
#[test]
fn the_window_lists_the_quests_of_the_account_that_opens_it() {
    let (p, st) = plugin();
    let q = |id: &str| quest(id, r#"{"WATCH_VIDEO":{"target":30}}"#, true, "");
    let mut h = Rec::default();
    let click = || {
        Event::Ui(UiEvent::TitleBarAction {
            entry: ui::TITLE_BUTTON,
            channel_id: None,
        })
    };
    let picked = |st: &Engine| -> Vec<String> { st.picker.to_vec() };
    set_answer(&mut h, "GET", "/quests/@me", &quests_body(&[q("30")]));
    h.self_id = Some(1);
    p.on_event(&mut h, click());
    assert_eq!(picked(&st.lock()), ["30"]);
    set_answer(&mut h, "GET", "/quests/@me", &quests_body(&[q("31")]));
    p.on_event(&mut h, click());
    assert_eq!(picked(&st.lock()), ["30"], "the same account: as listed");
    h.self_id = Some(2);
    p.on_event(&mut h, click());
    assert_eq!(picked(&st.lock()), ["31"]);
    assert_eq!(st.lock().phase, Phase::Picker);
}

#[test]
fn nothing_to_do_and_malformed_payloads_do_not_panic() {
    let (p, st) = plugin();
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, r#"{"quests":"nope"}"#);
    command(&p, &mut h, "start", None);
    assert_eq!(st.lock().phase, Phase::Finished);
    assert_eq!(h.notes.len(), 1);
    // Expired, completed and config-less quests never run.
    let mut done = j(&quest("40", r#"{"WATCH_VIDEO":{"target":30}}"#, true, ""));
    done.get_mut("user_status")
        .unwrap()
        .set("completed_at", Val::Str("2027-01-01T00:00:00Z".into()));
    let no_expiry =
        r#"{"id":"41","config":{"task_config":{"tasks":{"WATCH_VIDEO":{"target":30}}}}}"#;
    let body = format!(
        r#"{{"quests":[{},{no_expiry},{{"id":"42"}},5,null]}}"#,
        done.to_json()
    );
    set_answer(&mut h, "GET", "/quests/@me", &body);
    command(&p, &mut h, "retry", None);
    fire_last(&p, &mut h, "open");
    assert_eq!(st.lock().phase, Phase::Finished);
    // Odd frames and answers.
    for mut f in [
        j(r#"{"op":0,"t":"PHOECORD_TIMER","d":{}}"#),
        j("null"),
        Rec::timer_frame("x|y"),
    ] {
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
    }
    for mut b in [j("[]"), j("7"), j(r#"{"progress":"x"}"#)] {
        p.on_event(
            &mut h,
            Event::RestResponse {
                method: "POST",
                route: "/quests/1/heartbeat",
                status: 200,
                body: &mut b,
            },
        );
        p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/quests/@me",
                status: 200,
                body: &mut b,
            },
        );
    }
    let mut ready = j(
        r#"{"op":0,"t":"READY","d":{"private_channels":5,"guilds":[{"channels":"x"},{"id":"2"}]}}"#,
    );
    ready_and_tick(&p, &mut h, &mut ready);
    let mut weird = j(r#"{"data":7}"#);
    p.on_event(
        &mut h,
        Event::RestRequest {
            method: "POST",
            route: "/interactions",
            body: Some(&mut weird),
        },
    );
}

#[test]
fn helpers_match_the_script() {
    assert_eq!(parse_iso("1970-01-01T00:00:01.5+00:00"), Some(1500));
    assert_eq!(parse_iso("2024-02-29T12:00:00Z"), Some(1_709_208_000_000));
    assert_eq!(
        parse_iso("2024-02-29T14:00:00+02:00"),
        Some(1_709_208_000_000)
    );
    assert_eq!(parse_iso("garbage"), None);
    assert_eq!(fmt_iso(1_709_208_000_123), "2024-02-29T12:00:00.123Z");
    assert_eq!(sanitize("<!DOCTYPE html><p>x", 10), "[HTML error page]");
    assert_eq!(sanitize("a  b\n c", 180), "a b c");
    assert_eq!(sanitize("abcdef", 3), "abc…");
    let q = j(r#"{"config":{}}"#);
    assert!(!not_expired(&q, NOW), "no expiresAt is time 0");
    let q = j(r#"{"config":{"expiresAt":"soon"}}"#);
    assert!(not_expired(&q, NOW), "an unreadable date is NaN");
    let mut r = Rng::seeded();
    for _ in 0..1000 {
        assert!((19_000..=22_000).contains(&r.rnd(19_000, 22_000)));
    }
    assert_eq!(n(900.0), "900");
    assert_eq!(n(1.5), "1.5");
}

/* ── the windows (ui.rs) ───────────────────────────────────────── */

use phoecord_core::modal::{MAX_PARTS, MAX_ROWS};
use phoecord_core::{CloseReason, Modal, ModalButton, ModalItem, UiEvent};

fn ui(p: &QuestMaster, h: &mut Rec, event: UiEvent<'_>) {
    assert_eq!(p.on_event(h, Event::Ui(event)), Verdict::Pass);
}

fn press(p: &QuestMaster, h: &mut Rec, action: &str) {
    ui(
        p,
        h,
        UiEvent::ModalAction {
            modal: ui::WINDOW,
            action,
        },
    );
}

fn last_window(h: &Rec) -> &Modal {
    h.modals.iter().rev().find(|m| m.id == ui::WINDOW).unwrap()
}

/// The `(label, selected)` of a window's `Entry` lines in the body.
fn entries(m: &Modal) -> Vec<(String, bool)> {
    m.body
        .iter()
        .filter_map(|i| match i {
            ModalItem::Entry {
                label, selected, ..
            } => Some((label.clone(), *selected)),
            _ => None,
        })
        .collect()
}

fn button_labels(m: &Modal) -> Vec<String> {
    m.buttons.iter().map(|b| b.label.clone()).collect()
}

/// A host that draws windows, with a video and a game quest to pick.
fn picker_host() -> Rec {
    let qs = [
        quest("1", r#"{"WATCH_VIDEO":{"target":900}}"#, true, ""),
        quest("2", r#"{"PLAY_ON_DESKTOP":{"target":900}}"#, true, ""),
    ];
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&qs));
    h.draws_modals = true;
    h
}

fn card(name: &str, kind: Kind, cur: f64, max: f64, status: Status) -> Card {
    Card {
        name: name.into(),
        kind,
        cur,
        max,
        status,
        claimable: false,
        claim: ClaimState::None,
        enroll_required: false,
        order: 0,
    }
}

#[test]
fn the_window_has_a_title_bar_button_and_a_settings_page() {
    let (p, _) = plugin();
    let menu = &p.manifest().menu;
    assert!(
        menu.iter()
            .any(|e| e.id == ui::TITLE_BUTTON && e.menu == MenuKind::TitleBar)
    );
    assert!(
        menu.iter()
            .any(|e| e.id == ui::PAGE && e.menu == MenuKind::SettingsPage)
    );
    for name in [
        "title_bar_action",
        "settings_page_action",
        "modal_action",
        "modal_closed",
    ] {
        assert!(p.wants(&EventKind::Ui { name }), "{name}");
    }
    assert!(!p.wants(&EventKind::Ui {
        name: "modal_field"
    }));
}

#[test]
fn the_title_bar_button_opens_the_picker_with_every_quest_checked() {
    let (p, st) = plugin();
    let mut h = picker_host();
    ui(
        &p,
        &mut h,
        UiEvent::TitleBarAction {
            entry: ui::TITLE_BUTTON,
            channel_id: None,
        },
    );
    assert_eq!(st.lock().phase, Phase::Picker);
    // Each hop is said once for the live checks: the click came, the window left the plugin.
    let said = |h: &Rec, key: &str| h.logs.iter().filter(|l| l.contains(key)).count();
    assert_eq!(said(&h, "window was asked for (title_bar)"), 1);
    assert_eq!(said(&h, "window went to the client"), 1);
    // Loading first (before the quest list is asked for), then the picker, neither held back by
    // the redraw throttle.
    assert_eq!(h.modals.len(), 2, "{:?}", h.modals.len());
    let m = last_window(&h);
    assert_eq!(m.title, "QuestMaster v2.0.0");
    assert_eq!(m.check(), Ok(()));
    assert_eq!(
        entries(m),
        vec![
            ("✓ Quest 1 · Video · 700 Orbs".to_string(), true),
            ("✓ Quest 2 · Game · 700 Orbs".to_string(), true),
        ]
    );
    assert_eq!(
        button_labels(m),
        ["START (2)", "Deselect all", "Close"].map(String::from)
    );
    // Two types: the filter is in the side pane, then the run's options from the settings.
    let side: Vec<String> = m
        .side
        .iter()
        .filter_map(|i| match i {
            ModalItem::Entry { label, .. } => Some(label.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        side,
        [
            "All (2)",
            "Video (1)",
            "Game (1)",
            "✓ Enroll in new quests",
            "Claim rewards",
            "Random delays",
            "Game quests at once: 1",
            "Video quests at once: 3",
            "Hide the faked game",
        ]
        .map(String::from)
    );
    // The settings page opens the same window, drawn again since it may have been closed.
    let drawn = h.modals.len();
    ui(&p, &mut h, UiEvent::SettingsPageAction { entry: ui::PAGE });
    assert_eq!(h.modals.len(), drawn + 1, "reopened after a fresh open");
    assert_eq!(calls(&h, "GET /quests/@me").len(), 1, "not loaded twice");
}

#[test]
fn the_picker_toggles_filters_and_starts_only_the_checked_quests_it_shows() {
    let (p, st) = plugin();
    let mut h = picker_host();
    ui(
        &p,
        &mut h,
        UiEvent::TitleBarAction {
            entry: ui::TITLE_BUTTON,
            channel_id: None,
        },
    );
    press(&p, &mut h, "pick:1");
    let m = last_window(&h);
    assert_eq!(
        entries(m)[0],
        ("Quest 1 · Video · 700 Orbs".to_string(), false)
    );
    assert_eq!(m.buttons[0].label, "START (1)");
    assert_eq!(m.buttons[1].label, "Select all");
    // A quest id the picker does not have is not added.
    press(&p, &mut h, "pick:99");
    assert!(!st.lock().ui.picks.contains("99"));
    // The video filter shows only quest 1, unchecked: START (0) does nothing.
    press(&p, &mut h, "filter:video");
    let m = last_window(&h);
    assert_eq!(entries(m).len(), 1);
    assert!(m.body.iter().any(|i| matches!(i,
        ModalItem::Muted(t) if t == "Select at least one quest to start.")));
    press(&p, &mut h, "start");
    assert_eq!(st.lock().phase, Phase::Picker);
    // Select all checks what the filter shows; back to All; the game quest alone is started.
    press(&p, &mut h, "all");
    assert!(st.lock().ui.picks.contains("1"));
    press(&p, &mut h, "pick:1");
    press(&p, &mut h, "filter:all");
    press(&p, &mut h, "opt:claim");
    press(&p, &mut h, "opt:games");
    press(&p, &mut h, "opt:videos");
    press(&p, &mut h, "opt:hide");
    assert!(entries_side(last_window(&h)).contains(&"Game quests at once: 2".to_string()));
    press(&p, &mut h, "start");
    let hides = p.spoof.lock().hide_activity;
    let s = st.lock();
    assert_eq!((s.games_at_once, s.videos_at_once, hides), (2, 4, true));
    assert_eq!(s.phase, Phase::Running);
    assert_eq!(s.selected, BTreeSet::from(["2".to_string()]));
    assert!(s.auto_claim, "the picker's option applies to the run");
    drop(s);
    // The window is the dashboard now: one task line for the game.
    let m = last_window(&h);
    let flags: Vec<&ModalItem> = m.body.iter().filter(|i| i.is_row()).collect();
    assert_eq!(flags.len(), 1);
    assert!(matches!(flags[0], ModalItem::Flag { label, .. } if label.ends_with("· Quest 2")));
    assert!(button_labels(m).contains(&"STOP".to_string()));
}

#[test]
fn dashboard_lines_put_status_first_then_progress() {
    let (_, st) = plugin();
    let h = Rec::default();
    let mut s = st.lock();
    s.phase = Phase::Running;
    s.loop_n = 3;
    s.cards.insert(
        "a".into(),
        card("Vid", Kind::Video, 405.0, 900.0, Status::Running),
    );
    s.cards.insert(
        "b".into(),
        card("Act", Kind::Activity, 30.0, 60.0, Status::Running),
    );
    let mut claim = card("Done", Kind::Game, 900.0, 900.0, Status::Completed);
    claim.claimable = true;
    s.cards.insert("c".into(), claim);
    let mut captcha = card("Cap", Kind::Stream, 900.0, 900.0, Status::Completed);
    captcha.claimable = true;
    captcha.claim = ClaimState::Failed;
    s.cards.insert("d".into(), captcha);
    let mut enroll = card("New", Kind::Video, 0.0, 900.0, Status::Pending);
    enroll.enroll_required = true;
    s.cards.insert("e".into(), enroll);
    s.cards.insert(
        "f".into(),
        card("Ach", Kind::Achievement, 0.0, 1.0, Status::Queue),
    );
    let m = ui::window(&s, &h);
    assert_eq!(m.check(), Ok(()));
    assert_eq!(m.body[0], ModalItem::Muted("Running · loop #3".into()));
    let lines: Vec<(String, Option<bool>, String)> = m
        .body
        .iter()
        .filter_map(|i| match i {
            ModalItem::Flag {
                label, state, note, ..
            } => Some((label.clone(), *state, note.clone().unwrap())),
            _ => None,
        })
        .collect();
    let line = |name: &str| lines.iter().find(|l| l.0.ends_with(name)).unwrap().clone();
    assert_eq!(
        line("Vid"),
        (
            "Running · Vid".into(),
            None,
            "Video · 45% · 6/15 min".into()
        )
    );
    assert_eq!(line("Act").2, "Activity · 50% · 30/60 s");
    assert_eq!(
        line("Done"),
        (
            "Done, reward to claim · Done".into(),
            Some(true),
            "Game · 100% · 15/15 min".into()
        )
    );
    assert_eq!(
        line("Cap").2,
        "Stream · 100% · 15/15 min · check Discord for a captcha"
    );
    assert_eq!(line("New").0, "Action required · New");
    assert_eq!(line("Ach").2, "Achievement · 0% · 0/1");
    // Running first by progress, done last.
    assert!(lines[0].0.ends_with("Act") && lines[1].0.ends_with("Vid"));
    // The claim line follows its task; the two "action required" kinds are alerts.
    assert!(entries(&m).contains(&("Claim reward: Done".to_string(), false)));
    let alerts: Vec<&ModalItem> = m
        .body
        .iter()
        .filter(|i| matches!(i, ModalItem::Alert(_)))
        .collect();
    assert_eq!(alerts.len(), 2);
    assert!(matches!(alerts[0], ModalItem::Alert(t) if t.ends_with("\"New\"")));
    assert_eq!(m.buttons[0].label, "CLAIM ALL (1)");
    assert_eq!(ui::claimable(&s), vec!["c".to_string()]);
    // Nothing to claim: no CLAIM ALL.
    s.cards.remove("c");
    let m = ui::window(&s, &h);
    assert!(!button_labels(&m).iter().any(|b| b.starts_with("CLAIM")));
    assert_eq!(
        button_labels(&m),
        ["RETRY", "STOP", "Close"].map(String::from)
    );
}

#[test]
fn empty_states_say_why_and_offer_retry() {
    let (_, st) = plugin();
    let h = Rec::default();
    let mut s = st.lock();
    let body_text = |m: &Modal| {
        m.body
            .iter()
            .find_map(|i| match i {
                ModalItem::Text(t) => Some(t.clone()),
                _ => None,
            })
            .unwrap()
    };
    let m = ui::window(&s, &h);
    assert!(body_text(&m).starts_with("QuestMaster is not running"));
    assert_eq!(button_labels(&m), ["RETRY", "Close"].map(String::from));
    s.phase = Phase::Finished;
    assert!(body_text(&ui::window(&s, &h)).starts_with("Discord has no quests"));
    s.set_quests(&j(&quests_body(&[quest(
        "1",
        r#"{"SOMETHING_NEW":{"target":9}}"#,
        false,
        "",
    )])));
    assert!(body_text(&ui::window(&s, &h)).starts_with("There are open quests"));
    s.set_quests(&j(&quests_body(&[quest(
        "1",
        r#"{"WATCH_VIDEO":{"target":60}}"#,
        true,
        r#","completed_at":"2020-01-01T00:00:00Z""#,
    )])));
    assert!(body_text(&ui::window(&s, &h)).starts_with("All available quests"));
    s.selected.insert("1".into());
    assert!(body_text(&ui::window(&s, &h)).starts_with("Cycle finished"));
    s.skipped.insert("1".into());
    let m = ui::window(&s, &h);
    assert!(body_text(&m).starts_with("Quests failed"));
    assert_eq!(
        button_labels(&m),
        ["RETRY", "STOP", "Close"].map(String::from)
    );
    // A reward still to claim keeps the task list.
    let mut c = card("Done", Kind::Video, 30.0, 30.0, Status::Completed);
    c.claimable = true;
    s.cards.insert("1".into(), c);
    let m = ui::window(&s, &h);
    assert_eq!(
        m.body[0],
        ModalItem::Muted("Cycle finished · loop #0".into())
    );
    assert!(button_labels(&m).contains(&"CLAIM ALL (1)".to_string()));
}

#[test]
fn a_huge_state_stays_inside_the_modal_limits() {
    let (_, st) = plugin();
    let h = Rec::default();
    let mut s = st.lock();
    s.phase = Phase::Running;
    let long = "Quest with a very long name ".repeat(40);
    for i in 0..400 {
        let mut c = card(&long, Kind::Video, 10.0, 900.0, Status::Running);
        c.claimable = i % 2 == 0;
        c.enroll_required = i % 3 == 0;
        c.claim = if i % 5 == 0 {
            ClaimState::Failed
        } else {
            ClaimState::None
        };
        s.cards.insert(format!("{i:04}"), c);
    }
    for i in 0..500 {
        s.ui.note(&format!("{i} {}", "x".repeat(2000)));
    }
    assert_eq!(s.ui.log.len(), ui::LOG_LINES);
    let m = ui::window(&s, &h);
    assert_eq!(m.check(), Ok(()));
    let rows = m.body.iter().filter(|i| i.is_row()).count();
    assert!(rows <= MAX_ROWS && m.body.len() - rows <= MAX_PARTS);
    assert!(m.side.len() <= MAX_PARTS);
    assert!(matches!(m.body.last(), Some(ModalItem::Muted(t)) if t.contains("more tasks")));
    // The newest log line is first.
    assert!(matches!(&m.side[0], ModalItem::Muted(t) if t.starts_with("499 ")));
    // Names end in an ellipsis after a whole word.
    let ModalItem::Flag { label, .. } = m.body.iter().find(|i| i.is_row()).unwrap() else {
        panic!("no task line")
    };
    let shown = label
        .split_once(" · ")
        .and_then(|(_, name)| name.strip_suffix('…'))
        .unwrap();
    assert!(long.starts_with(&format!("{shown} ")), "{label}");
}

#[test]
fn clip_keeps_one_line_and_cuts_at_a_word() {
    assert_eq!(ui::clip("a\n b\t c", 20), "a b c");
    assert_eq!(ui::clip("hello wonderful world", 18), "hello wonderful…");
    // No space in the second half: cut mid-word rather than lose most of the text.
    assert_eq!(ui::clip("hello wonderful world", 12), "hello wonde…");
    assert_eq!(ui::clip("abcdefghij", 5), "abcd…");
    assert_eq!(ui::clip("Привет мир", 10), "Привет мир");
}

#[test]
fn redraws_are_throttled_and_a_timer_catches_the_last_change() {
    use ui::{REFRESH_MS, Redraw, redraw};
    assert_eq!(redraw(false, true, 0, None, false), Redraw::Skip);
    assert_eq!(redraw(true, false, 5, None, false), Redraw::Now);
    assert_eq!(
        redraw(true, false, 1000, Some(500), false),
        Redraw::Later(REFRESH_MS - 500)
    );
    assert_eq!(redraw(true, false, 1000, Some(500), true), Redraw::Skip);
    assert_eq!(redraw(true, true, 1000, Some(999), true), Redraw::Now);
    assert_eq!(
        redraw(true, false, 500 + REFRESH_MS, Some(500), true),
        Redraw::Now
    );
}

#[test]
fn the_open_window_follows_the_engine_and_stays_closed_once_closed() {
    let (p, st) = plugin();
    let q = quest("1", r#"{"WATCH_VIDEO":{"target":30}}"#, true, "");
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer(
            "POST",
            "/quests/1/video-progress",
            200,
            r#"{"progress":{"WATCH_VIDEO":{"value":7}},"completed_at":null}"#,
        );
    h.draws_modals = true;
    // `/phoecord quests open` opens it too.
    assert_eq!(
        command(&p, &mut h, "open", None),
        h.t("quest_master-opening", &[])
    );
    assert_eq!(st.lock().phase, Phase::Picker);
    press(&p, &mut h, "start");
    let drawn = h.modals.len();
    // A change within the throttle: a timer, no draw; a second change, no second timer.
    st.lock().cards.get_mut("1").unwrap().cur = 14.0;
    fire(&p, &mut h, "nothing");
    assert_eq!(h.modals.len(), drawn);
    let timers = |h: &Rec| {
        h.scheduled
            .iter()
            .filter(|(_, t)| t == ui::TIMER_TAG)
            .count()
    };
    assert_eq!(timers(&h), 1);
    st.lock().cards.get_mut("1").unwrap().cur = 15.0;
    fire(&p, &mut h, "nothing");
    assert_eq!(timers(&h), 1);
    // The timer, past the throttle: drawn with the latest progress.
    st.lock().clock = Some(NOW + ui::REFRESH_MS);
    fire(&p, &mut h, ui::TIMER_TAG);
    assert_eq!(h.modals.len(), drawn + 1);
    let flag = last_window(&h)
        .body
        .iter()
        .find(|i| i.is_row())
        .unwrap()
        .clone();
    assert!(matches!(flag, ModalItem::Flag { note: Some(n), .. } if n == "Video · 50% · 15/30 s"));
    // Our own redraw replacing it is not a close.
    ui(
        &p,
        &mut h,
        UiEvent::ModalClosed {
            modal: ui::WINDOW,
            reason: CloseReason::Replaced,
        },
    );
    assert!(st.lock().ui.open);
    // The user closes it: no more draws, whatever changes.
    ui(
        &p,
        &mut h,
        UiEvent::ModalClosed {
            modal: ui::WINDOW,
            reason: CloseReason::Escape,
        },
    );
    let drawn = h.modals.len();
    st.lock().cards.get_mut("1").unwrap().cur = 20.0;
    st.lock().clock = Some(NOW + 10 * ui::REFRESH_MS);
    fire(&p, &mut h, "nothing");
    assert_eq!(h.modals.len(), drawn);
    // STOP from the window stops the engine and closes it.
    ui(
        &p,
        &mut h,
        UiEvent::TitleBarAction {
            entry: ui::TITLE_BUTTON,
            channel_id: None,
        },
    );
    assert_eq!(h.modals.len(), drawn + 1);
    press(&p, &mut h, "stop");
    assert_eq!(st.lock().phase, Phase::Idle);
    assert!(!st.lock().ui.open);
}

#[test]
fn a_host_without_windows_keeps_the_commands_and_the_log() {
    let (p, st) = plugin();
    let q = quest("30", r#"{"WATCH_VIDEO":{"target":30}}"#, true, "");
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &quests_body(&[q]));
    ui(
        &p,
        &mut h,
        UiEvent::TitleBarAction {
            entry: ui::TITLE_BUTTON,
            channel_id: None,
        },
    );
    let s = st.lock();
    assert_eq!(s.phase, Phase::Picker);
    assert!(!s.ui.open);
    assert!(h.modals.is_empty() && h.scheduled.is_empty());
    assert!(h.logs.iter().any(|l| l.contains("quests ready")));
}

#[test]
fn claim_lines_and_claim_all_take_the_claim_command_path() {
    let (p, st) = plugin();
    let mut h = Rec::default().answer("POST", "/quests/1/claim-reward", 200, "{}");
    h.draws_modals = true;
    {
        let mut s = st.lock();
        s.phase = Phase::Finished;
        s.running = true;
        for id in ["1", "2", "3"] {
            let mut c = card(id, Kind::Video, 30.0, 30.0, Status::Completed);
            c.claimable = true;
            s.cards.insert(id.into(), c);
        }
        s.ui.open = true;
    }
    press(&p, &mut h, "claim:1");
    assert_eq!(calls(&h, "POST /quests/1/claim-reward").len(), 1);
    assert_eq!(st.lock().cards["1"].status, Status::Claimed);
    // A second click on a claimed task does nothing.
    press(&p, &mut h, "claim:1");
    assert_eq!(calls(&h, "POST /quests/1/claim-reward").len(), 1);
    // CLAIM ALL: the first now, the next 1.5 s later.
    press(&p, &mut h, "claim_all");
    assert_eq!(calls(&h, "POST /quests/2/claim-reward").len(), 1);
    assert_eq!(st.lock().cards["3"].claim, ClaimState::Waiting);
    let tag = last_tag(&h, "claim");
    assert_eq!(h.scheduled.iter().find(|(_, t)| *t == tag).unwrap().0, 1500);
    fire(&p, &mut h, &tag);
    assert_eq!(calls(&h, "POST /quests/3/claim-reward").len(), 1);
}

#[test]
fn consent_buttons_and_closing_map_to_yes_always_and_no() {
    assert_eq!(ui::consent_choice("yes"), Some((true, false)));
    assert_eq!(ui::consent_choice("always"), Some((true, true)));
    assert_eq!(ui::consent_choice("no"), Some((false, false)));
    assert_eq!(ui::consent_choice("close"), None);
    assert_eq!(
        ui::consent_closed(CloseReason::Escape),
        Some((false, false))
    );
    assert_eq!(
        ui::consent_closed(CloseReason::Outside),
        Some((false, false))
    );
    assert_eq!(ui::consent_closed(CloseReason::Button), None);
    assert_eq!(ui::consent_closed(CloseReason::Replaced), None);
}

#[test]
fn the_consent_prompt_opens_for_the_bypass_and_answers_like_the_commands() {
    let (p, st) = plugin();
    let qs = [
        quest("7", r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":1}}"#, true, ""),
        quest("8", r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":1}}"#, true, ""),
    ];
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&qs))
        .answer("GET", "/oauth2/tokens", 200, "[]")
        .answer(
            "GET",
            "/applications/public?application_ids=555",
            200,
            r#"[{"name":"Quest App"}]"#,
        );
    h.draws_modals = true;
    command(&p, &mut h, "start", Some("7"));
    let m = h.modals.iter().rev().find(|m| m.id == ui::CONSENT).unwrap();
    assert_eq!(m.check(), Ok(()));
    assert_eq!(m.title, "QuestMaster: authorize application?");
    assert!(m.body.contains(&ModalItem::Text("Quest App (555)".into())));
    assert!(m.body.iter().any(|i| matches!(i, ModalItem::Muted(t)
        if t == "Scopes requested: identify, applications.entitlements")));
    assert_eq!(
        button_labels(m),
        [
            "Authorize",
            "Authorize, don't ask again this session",
            "Cancel"
        ]
        .map(String::from)
    );
    // Escape is Cancel: declined, the task fails, the prompt is gone.
    ui(
        &p,
        &mut h,
        UiEvent::ModalClosed {
            modal: ui::CONSENT,
            reason: CloseReason::Escape,
        },
    );
    assert!(st.lock().consent_wait.is_none());
    assert_eq!(st.lock().cards["7"].status, Status::Failed);
    // "Don't ask again": authorized and remembered for the session.
    command(&p, &mut h, "retry", None);
    fire_last(&p, &mut h, "open");
    command(&p, &mut h, "start", Some("8"));
    assert!(st.lock().consent_wait.is_some());
    ui(
        &p,
        &mut h,
        UiEvent::ModalAction {
            modal: ui::CONSENT,
            action: "always",
        },
    );
    let s = st.lock();
    assert!(s.consent_wait.is_none());
    assert!(s.granted.contains("555"));
    assert!(h.logs.iter().any(|l| l.contains("Trying Discord Says")));
}

#[test]
fn a_consent_answered_by_command_or_timeout_closes_the_prompt() {
    let (p, st) = plugin();
    let q = quest("7", r#"{"ACHIEVEMENT_IN_ACTIVITY":{"target":1}}"#, true, "");
    let mut h = Rec::default()
        .answer("GET", "/quests/@me", 200, &quests_body(&[q]))
        .answer("GET", "/oauth2/tokens", 200, "[]");
    h.draws_modals = true;
    command(&p, &mut h, "start", None);
    assert!(h.modals.iter().any(|m| m.id == ui::CONSENT));
    // The app name is unknown here: `App <id>`.
    let m = h.modals.iter().find(|m| m.id == ui::CONSENT).unwrap();
    assert!(m.body.contains(&ModalItem::Text("App 555".into())));
    fire_last(&p, &mut h, "task");
    assert!(st.lock().consent_wait.is_none());
    assert_eq!(h.closed_modals, vec![ui::CONSENT.to_string()]);
}

#[test]
fn autostart_opens_the_picker_window_where_the_host_draws_windows() {
    let (p, st) = plugin();
    let mut h = picker_host();
    let mut ready = j(r#"{"op":0,"t":"READY","d":{}}"#);
    ready_and_tick(&p, &mut h, &mut ready);
    assert_eq!(st.lock().phase, Phase::Picker);
    assert_eq!(entries(last_window(&h)).len(), 2);
    // autoStart off: nothing opens.
    let (p, st) = plugin();
    let mut h = picker_host().with("autoStart", Val::Bool(false));
    ready_and_tick(&p, &mut h, &mut ready);
    assert_eq!(st.lock().phase, Phase::Idle);
    assert!(h.modals.is_empty());
}

#[test]
fn retry_shows_loading_until_the_picker_is_back() {
    let (p, st) = plugin();
    let mut h = picker_host();
    ui(
        &p,
        &mut h,
        UiEvent::TitleBarAction {
            entry: ui::TITLE_BUTTON,
            channel_id: None,
        },
    );
    press(&p, &mut h, "retry");
    assert_eq!(st.lock().phase, Phase::Idle);
    assert_eq!(
        last_window(&h).body[0],
        ModalItem::Muted("Loading quests…".into())
    );
    st.lock().clock = Some(NOW + 2000);
    fire_last(&p, &mut h, "open");
    assert_eq!(st.lock().phase, Phase::Picker);
    assert_eq!(entries(last_window(&h)).len(), 2);
}

#[test]
fn a_window_larger_than_the_loader_pipe_is_cut_to_fit_keeping_title_and_buttons() {
    let long = "x".repeat(3_900);
    let mut m = Modal::new(ui::WINDOW, "QuestMaster").button(ModalButton::new("close", "Close"));
    for i in 0..30 {
        m = m.with_side(ModalItem::Muted(format!("{i} {long}")));
    }
    for i in 0..200 {
        m = m.with(ModalItem::Entry {
            action: format!("pick:{i}"),
            label: long[..300].to_string(),
            color: None,
            icon: None,
            selected: true,
        });
    }
    assert!(ui::window_bytes(&m) > ui::WINDOW_BUDGET);
    let fitted = ui::fit(m.clone());
    assert!(ui::window_bytes(&fitted) <= ui::WINDOW_BUDGET);
    assert_eq!(fitted.title, m.title);
    assert_eq!(fitted.buttons, m.buttons);
    // The oldest log lines (the last ones, drawn newest first) go before any body line.
    assert!(fitted.side.len() < m.side.len());
    assert!(
        fitted
            .side
            .iter()
            .all(|i| m.side[..fitted.side.len()].contains(i))
    );
    // A window that already fits is left as it is.
    let small = Modal::new(ui::WINDOW, "QuestMaster").with(ModalItem::Text("hi".into()));
    assert_eq!(ui::fit(small.clone()), small);
}

#[test]
fn a_window_the_host_refuses_is_logged_and_notified_not_dropped_silently() {
    let (p, _) = plugin();
    // A host that draws no windows (`draws_modals` is off by default).
    let mut h = Rec::default();
    ui(
        &p,
        &mut h,
        UiEvent::TitleBarAction {
            entry: ui::TITLE_BUTTON,
            channel_id: None,
        },
    );
    assert!(h.modals.is_empty());
    assert!(
        h.logs.iter().any(|l| l.contains("no modals on this host")),
        "{:?}",
        h.logs
    );
    assert!(
        h.notes
            .iter()
            .any(|(_, body)| body.contains("no modals on this host"))
    );
}

#[test]
fn lane_limits_are_cut_to_the_owners_caps() {
    let limit = |key: &str, default: f64, v: Option<Val>, max: usize| {
        let mut h = Rec::default();
        if let Some(v) = v {
            h = h.with(key, v);
        }
        lane_limit(&h, key, default, max)
    };
    assert_eq!(limit("concurrentGames", 1.0, None, MAX_GAMES), 1);
    assert_eq!(limit("concurrentVideos", 3.0, None, MAX_VIDEOS), 3);
    assert_eq!(
        limit("concurrentGames", 1.0, Some(Val::Int(99)), MAX_GAMES),
        4
    );
    assert_eq!(
        limit("concurrentVideos", 3.0, Some(Val::Int(99)), MAX_VIDEOS),
        8
    );
    assert_eq!(
        limit("concurrentGames", 1.0, Some(Val::Int(-5)), MAX_GAMES),
        1
    );
    assert_eq!(
        limit("concurrentGames", 1.0, Some(Val::Int(3)), MAX_GAMES),
        3
    );
    assert_eq!(
        limit(
            "concurrentVideos",
            3.0,
            Some(Val::Str("1e9".into())),
            MAX_VIDEOS
        ),
        8
    );
}

#[test]
fn the_settings_declare_the_same_caps() {
    let specs = crate::settings::specs("quest_master");
    for (key, max) in [
        ("concurrentGames", MAX_GAMES),
        ("concurrentVideos", MAX_VIDEOS),
    ] {
        let s = specs.iter().find(|s| s.key == key).unwrap();
        assert_eq!((s.min, s.max), (Some(1.0), Some(max as f64)), "{key}");
        assert_eq!(s.clamped(&Val::Int(99)), Val::Int(max as i64));
    }
}

/// An achievement ("Launch Quest") quest as Discord sends it: an application, a numeric target.
fn achievement_quest(id: &str) -> String {
    quest(
        id,
        r#"{"ACHIEVEMENT_IN_ACTIVITY":{"event_name":"ACHIEVEMENT_IN_ACTIVITY","target":1}}"#,
        false,
        "",
    )
}

#[test]
fn only_game_stream_and_video_quests_are_listed_counted_and_started() {
    let (p, st) = plugin();
    let body = quests_body(&[
        achievement_quest("1"),
        achievement_quest("2"),
        quest("3", r#"{"WATCH_VIDEO_ON_MOBILE":{"target":60}}"#, true, ""),
        quest("4", r#"{"PLAY_ON_DESKTOP":{"target":900}}"#, true, ""),
        quest("5", r#"{"PLAY_ACTIVITY":{"target":600}}"#, true, ""),
        quest("6", r#"{"SOMETHING_NEW":{"target":9}}"#, true, ""),
    ]);
    let mut h = Rec::default().answer("GET", "/quests/@me", 200, &body);
    let list = command(&p, &mut h, "list", None);
    let ids: Vec<String> = st
        .lock()
        .picker_items()
        .iter()
        .map(|i| i.0.clone())
        .collect();
    assert_eq!(ids, ["1", "2", "3", "4"], "{list}");
    assert!(!list.contains("Quest 5"), "{list}");
}

fn entries_side(m: &Modal) -> Vec<String> {
    m.side
        .iter()
        .filter_map(|i| match i {
            ModalItem::Entry { label, .. } => Some(label.clone()),
            _ => None,
        })
        .collect()
}

/// `READY`, then the timer it sets.
fn ready_and_tick(p: &QuestMaster, h: &mut Rec, ready: &mut Val) {
    let asked = h.rest_calls.len();
    let mut tick = Rec::timer_frame(CMD_TAG);
    for (name, payload) in [("READY", ready), (TIMER_EVENT, &mut tick)] {
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload,
                extra: &mut Vec::new(),
            },
        );
        assert!(
            name != "READY" || h.rest_calls.len() == asked,
            "the gateway does not wait"
        );
    }
}

/// While a run asks Discord it holds the engine for as long as the answer takes (0.5 s at every
/// start in a real log). The client's presence, which the whole gateway waits behind, and its own
/// quest list went only after it.
#[test]
fn the_clients_presence_and_quest_list_do_not_wait_for_a_run() {
    let (p, st) = plugin();
    p.spoof.lock().fake_games.push(FakeGame {
        quest: "4".into(),
        app_id: "555".into(),
        name: "Real Game".into(),
        start: NOW,
    });
    let busy = st.lock();
    let (done, waited) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut presence = j(r#"{"op":3,"d":{"status":"idle","activities":[]}}"#);
            let mut list = j(&quests_body(&[quest(
                "4",
                r#"{"PLAY_ON_DESKTOP_V2":{"target":900}}"#,
                true,
                "",
            )]));
            let mut h = Rec::default();
            let verdict = p.on_event(
                &mut h,
                Event::Send {
                    op: 3,
                    payload: &mut presence,
                },
            );
            p.on_event(
                &mut h,
                Event::RestResponse {
                    method: "GET",
                    route: "/quests/@me",
                    status: 200,
                    body: &mut list,
                },
            );
            done.send((verdict, presence)).unwrap();
        });
        let got = waited.recv_timeout(std::time::Duration::from_secs(5));
        drop(busy);
        let (verdict, presence) = got.expect("it waited for the run");
        assert_eq!(verdict, Verdict::Changed);
        let games = presence.at(&["d", "activities"]).unwrap().as_list();
        assert_eq!(games[0].str_at(&["name"]), Some("Real Game"));
    });
    assert!(st.lock().cached("4").is_some(), "noted once the run let go");
}
