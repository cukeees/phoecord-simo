//! CopyFileContents: copy the text of a text file attachment (Vencord: CopyFileContents).
//!
//! Ported from Vencord `src/plugins/copyFileContents/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; authors Obsidian, Nuckyz). Vencord adds a copy button to the
//! client's preview of a text file attachment (inline and in its modal): it copies the file's
//! text, and says "File too large to copy" when the preview did not load the whole file.
//!
//! Here (task P.31) Phoenix's attachment preview is not located, so the button is an entry of the
//! message menu, "Copy File Contents". It asks Discord for the message and takes its text files
//! (a `text/*` type, JSON, XML, or a known text extension): one is fetched from Discord's CDN and
//! copied at once; with several, a window shows a button per file. A file over [`MAX_BYTES`] is
//! not fetched ("File too large to copy": the plugin's own limit, Vencord's is the client's
//! preview). Not ported: the button on the preview itself (not located).

use crate::outside;
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Modal, ModalButton, ModalItem, Plugin,
    UiEvent, Val, Verdict,
};
use std::sync::Mutex;

const PLUGIN_ID: &str = "copy_file_contents";
/// The message menu entry.
const MENU_COPY: &str = "copy_file_contents";
/// The window shown for a message with several text files.
const WINDOW: &str = "copy_file_contents";
/// The prefix of a file's button in the window; the file's place follows.
const BUTTON: &str = "file-";
/// The largest file copied, in bytes.
pub const MAX_BYTES: i64 = 1024 * 1024;
/// The most files the window lists.
const MAX_FILES: usize = 10;
/// Where Discord serves attachments.
const CDN_HOSTS: [&str; 2] = ["cdn.discordapp.com", "media.discordapp.net"];
/// Types that are text without starting with `text/`.
const TEXT_TYPES: [&str; 6] = [
    "application/json",
    "application/xml",
    "application/javascript",
    "application/x-sh",
    "application/toml",
    "application/yaml",
];
/// Extensions read as text when the attachment has no useful type.
const TEXT_EXTENSIONS: [&str; 28] = [
    "txt", "md", "log", "json", "xml", "yaml", "yml", "toml", "ini", "cfg", "csv", "tsv", "js",
    "ts", "jsx", "tsx", "py", "rs", "c", "h", "cpp", "cs", "java", "go", "lua", "sh", "css",
    "html",
];

/// A text file of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFile {
    pub name: String,
    pub url: String,
    pub size: i64,
}

/// Whether an attachment of this type and name is a text file.
pub fn is_text(content_type: Option<&str>, name: &str) -> bool {
    if let Some(t) = content_type {
        let t = t
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if t.starts_with("text/") || TEXT_TYPES.contains(&t.as_str()) {
            return true;
        }
    }
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| TEXT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// The text files of `message`, in order, at most [`MAX_FILES`].
pub fn text_files(message: &Val) -> Vec<TextFile> {
    message
        .get("attachments")
        .map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|a| {
            let name = a.str_at(&["filename"])?;
            let url = a.str_at(&["url"])?;
            is_text(a.str_at(&["content_type"]), name).then(|| TextFile {
                name: name.to_string(),
                url: url.to_string(),
                size: a.get("size").and_then(Val::as_i64).unwrap_or(0),
            })
        })
        .take(MAX_FILES)
        .collect()
}

/// The text of a fetched file: the body as Discord's CDN sent it, or the JSON it parsed into.
fn text_of(answer: HostResponse) -> Option<String> {
    if !(200..=299).contains(&answer.status) {
        return None;
    }
    if let Some(text) = answer.text {
        return Some(text);
    }
    if let Some(bytes) = answer.bytes {
        return String::from_utf8(bytes).ok();
    }
    answer
        .body
        .map(|b| serde_json::to_string_pretty(&b.to_json()).unwrap_or_default())
}

/// Message `id` of `channel`, as Discord sends it; `None` when it could not be read.
pub(crate) fn fetch_message(host: &mut dyn Host, channel: u64, id: u64) -> Option<Val> {
    let route = format!("/channels/{channel}/messages?limit=1&around={id}");
    match host.rest("GET", &route, None).ok()? {
        HostResponse {
            status: 200..=299,
            body: Some(page),
            ..
        } => page
            .as_list()
            .iter()
            .find(|m| m.id_at(&["id"]) == Some(id))
            .cloned(),
        _ => None,
    }
}

pub struct CopyFileContents {
    manifest: Manifest,
    /// The files of the window that is open.
    shown: Mutex<Vec<TextFile>>,
}

impl CopyFileContents {
    pub fn new() -> CopyFileContents {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "CopyFileContents",
            env!("CARGO_PKG_VERSION"),
            "Adds a button to text file attachments to copy their contents",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Obsidian".into(), "Nuckyz".into()];
        m.vencord = Some("CopyFileContents".into());
        m.fetch = CDN_HOSTS.iter().map(|h| h.to_string()).collect();
        m.menu = vec![
            MenuEntry::new(MENU_COPY, "menu-copy-file-contents")
                .with_icon("Copy")
                .when(MenuWhen::HasTextFiles),
        ];
        CopyFileContents {
            manifest: m,
            shown: Mutex::new(Vec::new()),
        }
    }

    fn shown(&self) -> std::sync::MutexGuard<'_, Vec<TextFile>> {
        self.shown.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tell(&self, host: &mut dyn Host, key: &str, args: &[(&str, &str)]) {
        let title = host.t("menu-copy-file-contents", &[]);
        let body = host.t(key, args);
        host.notify(&title, &body);
    }

    /// Fetches `file` and copies its text, saying how it went.
    fn copy(&self, host: &mut dyn Host, file: &TextFile) {
        if file.size > MAX_BYTES {
            self.tell(host, "copy-file-too-large", &[("name", &file.name)]);
            return;
        }
        let Some(text) = host
            .fetch_with("GET", &file.url, &[], None)
            .ok()
            .and_then(text_of)
        else {
            self.tell(host, "copy-file-failed", &[("name", &file.name)]);
            return;
        };
        let title = host.t("menu-copy-file-contents", &[]);
        if outside::copy_or_tell(host, &title, &text) {
            self.tell(host, "copy-file-copied", &[("name", &file.name)]);
        }
    }

    fn menu(&self, host: &mut dyn Host, channel: u64, id: u64) {
        let Some(message) = fetch_message(host, channel, id) else {
            self.tell(host, "copy-file-no-message", &[]);
            return;
        };
        let files = text_files(&message);
        match files.as_slice() {
            [] => self.tell(host, "copy-file-none", &[]),
            [one] => self.copy(host, one),
            several => {
                let title = host.t("menu-copy-file-contents", &[]);
                let mut window =
                    Modal::new(WINDOW, title).with(ModalItem::Muted(host.t("copy-file-pick", &[])));
                for (i, f) in several.iter().enumerate() {
                    window = window.button(
                        ModalButton::new(format!("{BUTTON}{i}"), f.name.clone()).keep_open(),
                    );
                }
                *self.shown() = several.to_vec();
                if host.open_modal(window).is_err() {
                    // No window on this host: the first file, as the button would.
                    self.shown().clear();
                    self.copy(host, &several[0]);
                }
            }
        }
    }

    fn button(&self, host: &mut dyn Host, action: &str) {
        let file = action
            .strip_prefix(BUTTON)
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| self.shown().get(i).cloned());
        if let Some(file) = file {
            self.copy(host, &file);
        }
    }
}

impl Default for CopyFileContents {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CopyFileContents {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(
            event,
            EventKind::Ui { name } if matches!(*name, "menu_action" | "modal_action" | "modal_closed")
        )
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_COPY,
                channel_id,
                message_id,
            }) => self.menu(host, channel_id, message_id),
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.button(host, action),
            Event::Ui(UiEvent::ModalClosed { modal: WINDOW, .. }) => self.shown().clear(),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rec;

    const ROUTE: &str = "/channels/10/messages?limit=1&around=20";
    const TXT: &str = "https://cdn.discordapp.com/attachments/10/1/notes.txt?ex=1";
    const RS: &str = "https://cdn.discordapp.com/attachments/10/2/main.rs?ex=1";

    fn text_answer(text: &str) -> HostResponse {
        let mut r = HostResponse::new(200);
        r.text = Some(text.into());
        r
    }

    fn host(message: &str, draws: bool) -> Rec {
        let mut host = Rec {
            draws_modals: draws,
            ..Rec::default()
        }
        .answer("GET", ROUTE, 200, &format!("[{message}]"));
        host.fetch_answers
            .insert(format!("GET {TXT}"), text_answer("hello\nworld"));
        host.fetch_answers
            .insert(format!("GET {RS}"), text_answer("fn main() {}"));
        host
    }

    fn click(p: &CopyFileContents, host: &mut Rec) {
        p.on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_COPY,
                channel_id: 10,
                message_id: 20,
            }),
        );
    }

    const ONE: &str = r#"{"id":"20","attachments":[
        {"filename":"cat.png","url":"https://cdn.discordapp.com/a.png","content_type":"image/png"},
        {"filename":"notes.txt","url":"https://cdn.discordapp.com/attachments/10/1/notes.txt?ex=1","content_type":"text/plain; charset=utf-8","size":11}]}"#;
    const TWO: &str = r#"{"id":"20","attachments":[
        {"filename":"notes.txt","url":"https://cdn.discordapp.com/attachments/10/1/notes.txt?ex=1","size":11},
        {"filename":"main.rs","url":"https://cdn.discordapp.com/attachments/10/2/main.rs?ex=1","size":12}]}"#;

    #[test]
    fn text_files_are_told_by_type_or_extension() {
        assert!(is_text(Some("text/markdown"), "x"));
        assert!(is_text(Some("application/json"), "x"));
        assert!(is_text(None, "Main.RS"));
        assert!(!is_text(Some("image/png"), "a.png"));
        assert!(!is_text(None, "archive.zip"));
        assert!(!is_text(None, "noextension"));
    }

    #[test]
    fn one_text_file_is_fetched_and_its_text_given() {
        let mut rec = host(ONE, false);
        click(&CopyFileContents::new(), &mut rec);
        assert_eq!(rec.fetch_calls.len(), 1);
        assert_eq!(rec.fetch_calls[0].0, format!("GET {TXT}"));
        // No copier in tests: the text is shown instead.
        assert_eq!(
            rec.notes,
            [("Copy File Contents".into(), "hello\nworld".into())]
        );
    }

    #[test]
    fn several_files_open_a_window_whose_buttons_copy_each() {
        let p = CopyFileContents::new();
        let mut rec = host(TWO, true);
        click(&p, &mut rec);
        assert!(rec.fetch_calls.is_empty());
        let labels: Vec<_> = rec.modals[0]
            .buttons
            .iter()
            .map(|b| b.label.as_str())
            .collect();
        assert_eq!(labels, ["notes.txt", "main.rs"]);
        p.on_event(
            &mut rec,
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action: "file-1",
            }),
        );
        assert_eq!(rec.notes[0].1, "fn main() {}");
        p.on_event(
            &mut rec,
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason: phoecord_core::CloseReason::Escape,
            }),
        );
        p.on_event(
            &mut rec,
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action: "file-0",
            }),
        );
        assert_eq!(rec.notes.len(), 1);
    }

    #[test]
    fn without_a_window_the_first_file_is_copied() {
        let mut rec = host(TWO, false);
        click(&CopyFileContents::new(), &mut rec);
        assert_eq!(rec.notes[0].1, "hello\nworld");
    }

    #[test]
    fn large_missing_and_failed_files_are_said() {
        let big = r#"{"id":"20","attachments":[{"filename":"big.log","url":"https://cdn.discordapp.com/b.log","size":5000000}]}"#;
        let mut large = host(big, false);
        click(&CopyFileContents::new(), &mut large);
        assert!(large.fetch_calls.is_empty());
        assert!(large.notes[0].1.contains("File too large to copy"));

        let gone = r#"{"id":"20","attachments":[{"filename":"x.txt","url":"https://cdn.discordapp.com/x.txt","size":3}]}"#;
        let mut failed = host(gone, false);
        click(&CopyFileContents::new(), &mut failed);
        assert!(failed.notes[0].1.contains("could not be loaded"));

        let mut none = host(r#"{"id":"20","content":"hi"}"#, false);
        click(&CopyFileContents::new(), &mut none);
        assert_eq!(none.notes[0].1, "This message has no text files.");
    }

    #[test]
    fn a_json_file_comes_back_as_json_text() {
        let mut r = HostResponse::new(200);
        r.body = Some(crate::testutil::j(r#"{"a":1}"#));
        assert_eq!(text_of(r).as_deref(), Some("{\n  \"a\": 1\n}"));
        assert_eq!(text_of(HostResponse::new(404)), None);
    }
}
