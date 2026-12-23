//! AddAttachments: add files to a message you sent (Vencord: AddAttachments).
//!
//! Ported from Vencord `src/plugins/addAttachments/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2025 Vendicated and contributors; author Lumap). Vencord adds an "Add Attachments" button to
//! the hover bar of your own messages and to the chat bar while you edit one, and takes files
//! pasted while you edit: the files are uploaded and the message is edited to carry its old
//! attachments and the new ones. Only a plain message or a reply, not a voice message, and at
//! most 10 attachments in all.
//!
//! Here (task P.26) Phoenix's hover bar takes no buttons of a plugin's, so it is an entry of the
//! message menu, "Add Attachments". A click asks Discord for the message and checks Vencord's
//! rules (yours, a plain message or a reply, not a voice message, fewer than 10 attachments);
//! then the system's open dialog asks for files (`outside::pick`, on a thread of its own in the
//! process that runs the plugins), which the plugin collects on its timer. The message is read
//! again and edited with one `PATCH` carrying the files (`Host::rest_files`, as the client uploads)
//! and the attachments it has then. Files over [`MAX_BYTES`] together are refused (what PhoeCord's
//! upload sends), and so are more than the message has room for.
//! The box a message is edited in has a button for the same entry (the loader's
//! `hooks::edit_box`). Difference from Vencord: no paste of files while editing (Phoenix's message
//! box is native and its paste is not hooked); where no dialog can be shown a toast says so.
//! What it says is Discord's toast at the top of the window, as in Vencord
//! (`outside::toast_or_notify`).

use crate::copy_file_contents::fetch_message;
use crate::late::Alarm;
use crate::outside::{self, Pick, PickedFile, Toast, ToastKind};
use phoecord_core::plugin::{FilePart, HostResponse, TIMER_EVENT};
use phoecord_core::{Event, EventKind, Host, Manifest, MenuEntry, Plugin, UiEvent, Val, Verdict};
use std::sync::{Arc, Mutex, PoisonError};

const PLUGIN_ID: &str = "add_attachments";
/// The message menu entry.
const MENU_ADD: &str = "add_attachments";
/// The timer that collects the picked files.
const TIMER_TAG: &str = "add_attachments_pick";
/// Discord's most attachments on one message.
pub const MAX_ATTACHMENTS: usize = 10;
/// The most bytes sent for one click: what `Host::rest_files` uploads at most.
pub const MAX_BYTES: u64 = 25 * 1024 * 1024;
/// How often the timer looks for the picked files.
const POLL_MS: u64 = 500;
/// How long the dialog may stay open, in looks (10 minutes).
const MOST_POLLS: u32 = 1200;
/// Message types files may be added to: a plain message and a reply.
const TYPES: [i64; 2] = [0, 19];
/// The flag of a voice message.
const IS_VOICE_MESSAGE: i64 = 1 << 13;

/// Why files cannot be added to a message: the key of what the plugin says.
pub fn refusal(message: &Val, me: Option<u64>) -> Option<&'static str> {
    if me.is_none() || message.id_at(&["author", "id"]) != me {
        return Some("add-attachments-not-yours");
    }
    let kind = message.get("type").and_then(Val::as_i64).unwrap_or(0);
    let flags = message.get("flags").and_then(Val::as_i64).unwrap_or(0);
    if !TYPES.contains(&kind) || flags & IS_VOICE_MESSAGE != 0 {
        return Some("add-attachments-not-plain");
    }
    if attachment_ids(message).len() >= MAX_ATTACHMENTS {
        return Some("add-attachments-full");
    }
    None
}

/// The ids of the attachments `message` has.
pub fn attachment_ids(message: &Val) -> Vec<String> {
    message
        .get("attachments")
        .map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|a| a.id_at(&["id"]).map(|id| id.to_string()))
        .collect()
}

/// The edit's `payload_json`: the attachments kept by id, then the new files, each with its place
/// in the upload (`files[n]`) as its id.
pub fn edit_payload(kept: &[String], names: &[&str]) -> Val {
    let mut attachments: Vec<serde_json::Value> = kept
        .iter()
        .map(|id| serde_json::json!({ "id": id }))
        .collect();
    for (n, name) in names.iter().enumerate() {
        attachments.push(serde_json::json!({ "id": n, "filename": name }));
    }
    Val::from_json(serde_json::json!({ "attachments": attachments }))
}

/// The MIME type sent for a file named `name`: by its extension, else a plain stream of bytes.
pub fn content_type(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "txt" | "log" => "text/plain",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// A click waiting for its files.
struct Waiting {
    channel: u64,
    message: u64,
    picked: Arc<Mutex<Option<Pick>>>,
    polls: u32,
    /// The timer that looks for the files.
    timer: Alarm,
}

pub struct AddAttachments {
    manifest: Manifest,
    waiting: Mutex<Option<Waiting>>,
}

impl AddAttachments {
    pub fn new() -> AddAttachments {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "AddAttachments",
            env!("CARGO_PKG_VERSION"),
            "Allows you to add new attachments while editing messages",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Lumap".into()];
        m.vencord = Some("AddAttachments".into());
        m.menu = vec![MenuEntry::new(MENU_ADD, "menu-add-attachments").with_icon("Image")];
        AddAttachments {
            manifest: m,
            waiting: Mutex::new(None),
        }
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, Option<Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says `key` in a toast of the client's, as Vencord does.
    fn say(host: &mut dyn Host, kind: ToastKind, key: &str, args: &[(&str, &str)]) {
        let toast = Toast {
            kind,
            text: host.t(key, args),
            title: host.t("menu-add-attachments", &[]),
        };
        outside::toast_or_notify(host, &toast);
    }

    /// Says why nothing was added.
    fn tell(host: &mut dyn Host, key: &str, args: &[(&str, &str)]) {
        Self::say(host, ToastKind::Critical, key, args);
    }

    fn menu(&self, host: &mut dyn Host, channel: u64, message: u64) {
        if self.waiting().as_ref().is_some_and(|w| w.timer.is_set()) {
            Self::tell(host, "add-attachments-busy", &[]);
            return;
        }
        let Some(found) = fetch_message(host, channel, message) else {
            Self::tell(host, "add-attachments-no-message", &[]);
            return;
        };
        if let Some(why) = refusal(&found, host.self_id()) {
            Self::tell(host, why, &[]);
            return;
        }
        let picked = Arc::new(Mutex::new(None));
        let slot = picked.clone();
        let title = host.t("add-attachments-dialog", &[]);
        let shown = outside::pick(
            &title,
            MAX_BYTES,
            Box::new(move |pick| {
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(pick);
            }),
        );
        if !shown || host.schedule(POLL_MS, TIMER_TAG).is_err() {
            Self::tell(host, "add-attachments-no-dialog", &[]);
            return;
        }
        let mut timer = Alarm::default();
        timer.set(POLL_MS);
        *self.waiting() = Some(Waiting {
            channel,
            message,
            picked,
            polls: 0,
            timer,
        });
    }

    /// The timer: the picked files are uploaded, or the timer looks again later.
    fn look(&self, host: &mut dyn Host) {
        let Some(mut waiting) = self.waiting().take() else {
            return;
        };
        let pick = waiting
            .picked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        match pick {
            None => {
                waiting.polls += 1;
                if waiting.polls < MOST_POLLS && host.schedule(POLL_MS, TIMER_TAG).is_ok() {
                    waiting.timer.set(POLL_MS);
                    *self.waiting() = Some(waiting);
                }
            }
            Some(Pick::Cancelled) => {}
            Some(Pick::TooLarge { name }) => Self::tell(
                host,
                "add-attachments-too-large",
                &[("name", &name), ("mib", &(MAX_BYTES >> 20).to_string())],
            ),
            Some(Pick::TooLargeTogether) => Self::tell(
                host,
                "add-attachments-too-large-together",
                &[("mib", &(MAX_BYTES >> 20).to_string())],
            ),
            Some(Pick::Unreadable { name }) => {
                Self::tell(host, "add-attachments-unreadable", &[("name", &name)])
            }
            Some(Pick::Files(files)) => self.upload(host, waiting.channel, waiting.message, files),
        }
    }

    fn upload(&self, host: &mut dyn Host, channel: u64, message: u64, picked: Vec<PickedFile>) {
        // Read again: the message may have changed while the dialog was open.
        let Some(found) = fetch_message(host, channel, message) else {
            Self::tell(host, "add-attachments-no-message", &[]);
            return;
        };
        if let Some(why) = refusal(&found, host.self_id()) {
            Self::tell(host, why, &[]);
            return;
        }
        let kept = attachment_ids(&found);
        let room = MAX_ATTACHMENTS.saturating_sub(kept.len());
        if picked.len() > room {
            Self::tell(
                host,
                "add-attachments-too-many",
                &[("count", &room.to_string())],
            );
            return;
        }
        let names: Vec<&str> = picked.iter().map(|(name, _)| name.as_str()).collect();
        let payload = edit_payload(&kept, &names);
        let name = names.join(", ");
        Self::say(host, ToastKind::Wait, "add-attachments-uploading", &[]);
        let files: Vec<FilePart> = picked
            .into_iter()
            .map(|(filename, data)| FilePart {
                content_type: content_type(&filename).to_string(),
                filename,
                data,
            })
            .collect();
        let route = format!("/channels/{channel}/messages/{message}");
        match host.rest_files("PATCH", &route, Some(&payload), &files) {
            Ok(HostResponse {
                status: 200..=299, ..
            }) => {
                let key = if files.len() == 1 {
                    "add-attachments-added"
                } else {
                    "add-attachments-added-several"
                };
                Self::say(host, ToastKind::Success, key, &[]);
            }
            Ok(answer) => Self::tell(
                host,
                "add-attachments-failed",
                &[("name", &name), ("why", &answer.status.to_string())],
            ),
            Err(why) => Self::tell(
                host,
                "add-attachments-failed",
                &[("name", &name), ("why", &why)],
            ),
        }
    }
}

impl Default for AddAttachments {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for AddAttachments {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Ui { name } => *name == "menu_action",
            EventKind::Dispatch { name } => *name == TIMER_EVENT,
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_ADD,
                channel_id,
                message_id,
            }) => self.menu(host, channel_id, message_id),
            Event::Dispatch { name, payload, .. }
                if name == TIMER_EVENT
                    && payload
                        .str_at(&["d", "tag"])
                        .or_else(|| payload.str_at(&["tag"]))
                        == Some(TIMER_TAG) =>
            {
                self.look(host)
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const CH: u64 = 1_300_000_000_000_000_001;
    const MSG: u64 = 1_300_000_000_000_000_002;
    const ME: u64 = 168_290_535_847_493_632;
    const OTHER: u64 = 336_081_411_050_045_440;

    fn message(author: u64, extra: &str) -> Val {
        j(&format!(
            r#"{{"id":"{MSG}","type":0,"author":{{"id":"{author}"}},
                "attachments":[{{"id":"901","filename":"a.png"}}]{extra}}}"#
        ))
    }

    fn host_with(message: Val) -> Rec {
        let mut h = Rec {
            self_id: Some(ME),
            ..Rec::default()
        };
        let mut page = HostResponse::new(200);
        page.body = Some(Val::List(vec![message]));
        h.rest_answers.insert(
            format!("GET /channels/{CH}/messages?limit=1&around={MSG}"),
            page,
        );
        h
    }

    fn click(p: &AddAttachments, h: &mut Rec) {
        p.on_event(
            h,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_ADD,
                channel_id: CH,
                message_id: MSG,
            }),
        );
    }

    fn tick(p: &AddAttachments, h: &mut Rec) {
        let mut frame = Rec::timer_frame(TIMER_TAG);
        p.on_event(
            h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut frame,
                extra: &mut Vec::new(),
            },
        );
    }

    #[test]
    fn only_your_plain_messages_with_room_take_files() {
        assert_eq!(refusal(&message(ME, ""), Some(ME)), None);
        assert_eq!(refusal(&message(ME, r#","type":19"#), Some(ME)), None);
        assert_eq!(
            refusal(&message(OTHER, ""), Some(ME)),
            Some("add-attachments-not-yours")
        );
        assert_eq!(
            refusal(&message(ME, ""), None),
            Some("add-attachments-not-yours")
        );
        assert_eq!(
            refusal(&message(ME, r#","flags":8192"#), Some(ME)),
            Some("add-attachments-not-plain")
        );
        // A system message (a pin, a join) is not one.
        assert_eq!(
            refusal(&message(ME, r#","type":6"#), Some(ME)),
            Some("add-attachments-not-plain")
        );
        let ten = (0..10)
            .map(|i| format!(r#"{{"id":"{}"}}"#, 900 + i))
            .collect::<Vec<_>>()
            .join(",");
        let full = j(&format!(
            r#"{{"type":0,"author":{{"id":"{ME}"}},"attachments":[{ten}]}}"#
        ));
        assert_eq!(refusal(&full, Some(ME)), Some("add-attachments-full"));
    }

    #[test]
    fn the_edit_keeps_the_old_attachments_and_adds_the_files() {
        let payload = edit_payload(&["901".into(), "902".into()], &["b.txt", "c.png"]);
        assert_eq!(
            payload.to_json(),
            serde_json::json!({"attachments":[{"id":"901"},{"id":"902"},
                {"id":0,"filename":"b.txt"},{"id":1,"filename":"c.png"}]})
        );
        assert_eq!(attachment_ids(&message(ME, "")), ["901"]);
        assert_eq!(content_type("Photo.JPG"), "image/jpeg");
        assert_eq!(content_type("notes"), "application/octet-stream");
    }

    #[test]
    fn someone_elses_message_gets_no_dialog() {
        let p = AddAttachments::new();
        let mut h = host_with(message(OTHER, ""));
        click(&p, &mut h);
        assert!(h.scheduled.is_empty());
        assert_eq!(h.notes.len(), 1);
        assert!(p.waiting().is_none());
    }

    #[test]
    fn without_a_dialog_it_says_so() {
        // No picker is set in tests.
        let p = AddAttachments::new();
        let mut h = host_with(message(ME, ""));
        click(&p, &mut h);
        assert!(p.waiting().is_none());
        assert_eq!(h.notes.len(), 1);
        assert!(h.uploads.is_empty());
    }

    fn waiting_for(p: &AddAttachments, pick: Option<Pick>) {
        let mut timer = Alarm::default();
        timer.set(POLL_MS);
        *p.waiting() = Some(Waiting {
            channel: CH,
            message: MSG,
            picked: Arc::new(Mutex::new(pick)),
            polls: 0,
            timer,
        });
    }

    #[test]
    fn a_dialog_open_when_the_plugin_went_off_does_not_keep_it_busy() {
        let p = AddAttachments::new();
        let mut h = host_with(message(ME, ""));
        h.rest_answers.clear();
        waiting_for(&p, None);
        click(&p, &mut h);
        assert!(h.rest_calls.is_empty(), "busy with the open dialog");
        p.waiting().as_mut().unwrap().timer.lose();
        click(&p, &mut h);
        assert_eq!(h.rest_calls.len(), 1);
    }

    #[test]
    fn the_timer_looks_again_until_a_file_is_picked_then_edits_the_message() {
        let p = AddAttachments::new();
        let mut h = host_with(message(ME, ""));
        h.rest_answers.insert(
            format!("PATCH /channels/{CH}/messages/{MSG}"),
            HostResponse::new(200),
        );
        waiting_for(&p, None);
        tick(&p, &mut h);
        assert_eq!(h.scheduled, [(POLL_MS, TIMER_TAG.to_string())]);
        assert!(h.uploads.is_empty());
        *p.waiting().as_ref().unwrap().picked.lock().unwrap() = Some(Pick::Files(vec![
            ("b.png".into(), vec![1, 2, 3]),
            ("c.txt".into(), vec![4]),
        ]));
        tick(&p, &mut h);
        assert!(p.waiting().is_none());
        let (route, payload, files) = &h.uploads[0];
        assert_eq!(route, &format!("PATCH /channels/{CH}/messages/{MSG}"));
        assert_eq!(
            payload.as_ref().unwrap().to_json(),
            serde_json::json!({"attachments":[{"id":"901"},{"id":0,"filename":"b.png"},
                {"id":1,"filename":"c.txt"}]})
        );
        assert_eq!(files[0].filename, "b.png");
        assert_eq!(files[0].content_type, "image/png");
        assert_eq!(files[0].data, [1, 2, 3]);
        assert_eq!(
            (files[1].filename.as_str(), &files[1].data[..]),
            ("c.txt", &[4][..])
        );
        // "Uploading", then "added".
        assert_eq!(h.notes.len(), 2);
    }

    #[test]
    fn a_cancelled_or_too_large_pick_uploads_nothing() {
        let p = AddAttachments::new();
        let mut h = host_with(message(ME, ""));
        waiting_for(&p, Some(Pick::Cancelled));
        tick(&p, &mut h);
        assert!(h.notes.is_empty());
        waiting_for(
            &p,
            Some(Pick::TooLarge {
                name: "big.mkv".into(),
            }),
        );
        tick(&p, &mut h);
        assert_eq!(h.notes.len(), 1);
        waiting_for(&p, Some(Pick::TooLargeTogether));
        tick(&p, &mut h);
        assert_eq!(h.notes.len(), 2);
        // The message has one attachment: nine more fit, ten do not.
        let files = |n| Some(Pick::Files(vec![("c.txt".to_string(), vec![0]); n]));
        waiting_for(&p, files(10));
        tick(&p, &mut h);
        assert_eq!(h.notes.len(), 3);
        assert!(h.uploads.is_empty());
        assert!(p.waiting().is_none());
        // A refused edit says why.
        waiting_for(&p, files(9));
        tick(&p, &mut h);
        assert_eq!(h.uploads.len(), 1);
        assert!(h.notes.last().unwrap().1.contains("404"), "{:?}", h.notes);
    }
}
