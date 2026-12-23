//! PdfPreview: open a PDF attachment in a window, without downloading it by hand (PhoeCord's own;
//! asked of Vencord in plugin-requests #3).
//!
//! "Preview PDF" is an entry of the message menu, on messages with a PDF ([`MenuWhen::HasPdfs`]).
//! It asks Discord for the message, fetches the file from Discord's attachment hosts (nothing
//! else is accepted, [`allowed`]) into memory, at most [`MAX_BYTES`], and hands it to the loader's
//! window ([`outside::show_pdf`]), which shows it with the WebView2 runtime's own PDF viewer:
//! scripts and links off, nothing loaded from anywhere, nothing written to disk
//! (`phoecord-loader`, `pdf_window`). With several PDFs in a message a window lists them.
//!
//! Windows only: elsewhere the entry says so and nothing is fetched. Without the WebView2 runtime
//! the file's link is opened in the browser. A file of Nitro's sizes, over the limit, is not
//! fetched. No settings.

use crate::copy_file_contents::fetch_message;
use crate::outside::{self, Pdf};
use phoecord_core::message_facts;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Modal, ModalButton, ModalItem, Plugin,
    UiEvent, Val, Verdict,
};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

pub const PLUGIN_ID: &str = "pdf_preview";
/// The message menu entry.
const MENU: &str = "pdf_preview";
/// The window that lists the PDFs of a message with several.
const WINDOW: &str = "pdf_preview";
/// The prefix of a file's button in it; the file's place follows.
const BUTTON: &str = "file-";
/// The largest file fetched: what the host lets a plugin fetch.
pub const MAX_BYTES: i64 = 16 * 1024 * 1024;
/// The most files listed (a message has at most ten attachments).
const MAX_FILES: usize = 10;
/// Where Discord serves attachments.
const HOSTS: [&str; 2] = ["cdn.discordapp.com", "media.discordapp.net"];

/// A PDF of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub name: String,
    pub url: String,
    pub size: i64,
}

/// Whether `url` is one of Discord's own attachment addresses, over https.
pub fn allowed(url: &str) -> bool {
    let Some((host, path)) = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    HOSTS.contains(&host)
        && ["attachments/", "ephemeral-attachments/"]
            .iter()
            .any(|p| path.starts_with(p))
        && !url.contains("..")
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The PDFs of `message`, its own and a forwarded message's, in order.
pub fn pdfs_of(message: &Val) -> Vec<File> {
    let list = |m: &Val| {
        m.get("attachments")
            .map(Val::as_list)
            .unwrap_or(&[])
            .iter()
            .filter(|a| message_facts::is_pdf(a))
            .filter_map(|a| {
                let url = a.str_at(&["url"]).filter(|u| allowed(u))?;
                Some(File {
                    name: a.str_at(&["filename"]).unwrap_or("file.pdf").to_string(),
                    url: url.to_string(),
                    size: a.get("size").and_then(Val::as_i64).unwrap_or(0),
                })
            })
            .collect::<Vec<_>>()
    };
    let mut out = list(message);
    for s in message
        .get("message_snapshots")
        .map(Val::as_list)
        .unwrap_or(&[])
    {
        out.extend(s.get("message").map(list).unwrap_or_default());
    }
    out.truncate(MAX_FILES);
    out
}

/// `bytes` in MB with one digit after the point, for a message.
fn megabytes(bytes: i64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

pub struct PdfPreview {
    manifest: Manifest,
    /// The files of the list that is open, by the account that opened it.
    listed: Mutex<HashMap<Option<u64>, Vec<File>>>,
    /// What shows a PDF; `None` where nothing can (not Windows).
    viewer: fn() -> Option<outside::PdfViewer>,
}

/// The loader's window, where there is one.
fn loaders_viewer() -> Option<outside::PdfViewer> {
    outside::has_pdf_viewer().then_some(outside::show_pdf as outside::PdfViewer)
}

impl PdfPreview {
    pub fn new() -> PdfPreview {
        PdfPreview::with_viewer(loaders_viewer)
    }

    fn with_viewer(viewer: fn() -> Option<outside::PdfViewer>) -> PdfPreview {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "PdfPreview",
            env!("CARGO_PKG_VERSION"),
            "Opens PDF attachments in a window, without downloading them",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.fetch = HOSTS.iter().map(|h| h.to_string()).collect();
        m.menu = vec![
            MenuEntry::new(MENU, "menu-pdf-preview")
                .with_icon("Eye")
                .when(MenuWhen::HasPdfs),
        ];
        PdfPreview {
            manifest: m,
            listed: Mutex::default(),
            viewer,
        }
    }

    fn listed(&self) -> MutexGuard<'_, HashMap<Option<u64>, Vec<File>>> {
        self.listed.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tell(&self, host: &mut dyn Host, key: &str, args: &[(&str, &str)]) {
        let title = host.t("menu-pdf-preview", &[]);
        let body = host.t(key, args);
        host.notify(&title, &body);
    }

    /// Fetches `file` and shows it, saying why when it cannot.
    fn show(&self, host: &mut dyn Host, show: outside::PdfViewer, file: File) {
        let name = [("name", file.name.as_str())];
        if file.size > MAX_BYTES {
            let (size, max) = (megabytes(file.size), (MAX_BYTES >> 20).to_string());
            let args = [name[0], ("size", &size), ("max", &max)];
            return self.tell(host, "pdf-too-large", &args);
        }
        let data = match host.fetch_with("GET", &file.url, &[], None) {
            Ok(r) if (200..=299).contains(&r.status) => r.bytes,
            Ok(r) => {
                host.log(&format!("pdf preview: Discord answered {}", r.status));
                return self.tell(host, "pdf-failed", &name);
            }
            Err(_) => {
                host.log("pdf preview: the file was not fetched");
                return self.tell(host, "pdf-failed", &name);
            }
        };
        // Text or JSON under a PDF's name comes with no bytes that start like a PDF.
        let head = |d: &[u8]| d[..d.len().min(1024)].windows(5).any(|w| w == b"%PDF-");
        let Some(data) = data.filter(|d| head(d)) else {
            return self.tell(host, "pdf-not-pdf", &name);
        };
        let url = file.url.clone();
        let shown = show(Pdf {
            name: file.name,
            url: file.url,
            data,
        });
        if !shown {
            let title = host.t("menu-pdf-preview", &[]);
            outside::open_or_tell(host, &title, &url);
        }
    }

    fn menu(&self, host: &mut dyn Host, channel: u64, message: u64) {
        let Some(show) = (self.viewer)() else {
            return self.tell(host, "pdf-windows-only", &[]);
        };
        let Some(message) = fetch_message(host, channel, message) else {
            return self.tell(host, "pdf-no-message", &[]);
        };
        let mut files = pdfs_of(&message);
        match files.len() {
            0 => self.tell(host, "pdf-none", &[]),
            1 => self.show(host, show, files.remove(0)),
            _ => {
                let title = host.t("menu-pdf-preview", &[]);
                let mut window =
                    Modal::new(WINDOW, title).with(ModalItem::Muted(host.t("pdf-pick", &[])));
                for (i, f) in files.iter().enumerate() {
                    let label = f.name.chars().take(100).collect::<String>();
                    window =
                        window.button(ModalButton::new(format!("{BUTTON}{i}"), label).keep_open());
                }
                let account = host.self_id();
                let first = files[0].clone();
                self.listed().insert(account, files);
                if host.open_modal(window).is_err() {
                    // No window on this host: the first file.
                    self.listed().remove(&account);
                    self.show(host, show, first);
                }
            }
        }
    }

    fn picked(&self, host: &mut dyn Host, action: &str) {
        let account = host.self_id();
        let file = action
            .strip_prefix(BUTTON)
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| self.listed().get(&account)?.get(i).cloned());
        if let (Some(file), Some(show)) = (file, (self.viewer)()) {
            self.show(host, show, file);
        }
    }
}

impl Default for PdfPreview {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for PdfPreview {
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
                entry: MENU,
                channel_id,
                message_id,
            }) => self.menu(host, channel_id, message_id),
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.picked(host, action),
            Event::Ui(UiEvent::ModalClosed { modal: WINDOW, .. }) => {
                let account = host.self_id();
                self.listed().remove(&account);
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
    use phoecord_core::plugin::HostResponse;
    use std::cell::RefCell;

    thread_local! {
        static SHOWN: RefCell<Vec<Pdf>> = const { RefCell::new(Vec::new()) };
    }

    fn viewer() -> Option<outside::PdfViewer> {
        Some(|pdf| {
            SHOWN.with(|s| s.borrow_mut().push(pdf));
            true
        })
    }

    fn shown() -> Vec<String> {
        SHOWN.with(|s| s.borrow_mut().drain(..).map(|p| p.name).collect())
    }

    fn attachment(name: &str, size: i64) -> String {
        format!(
            r#"{{"filename":"{name}","content_type":"application/pdf","size":{size},"url":"https://cdn.discordapp.com/attachments/1/2/{name}?ex=1"}}"#
        )
    }

    fn host(account: u64, attachments: &[String]) -> Rec {
        let body = format!(
            r#"[{{"id":"20","attachments":[{}]}}]"#,
            attachments.join(",")
        );
        Rec {
            self_id: Some(account),
            draws_modals: true,
            ..Rec::default()
        }
        .answer("GET", "/channels/10/messages?limit=1&around=20", 200, &body)
    }

    fn file(mut h: Rec, name: &str, data: &[u8]) -> Rec {
        let mut r = HostResponse::new(200);
        r.bytes = Some(data.to_vec());
        h.fetch_answers.insert(
            format!("GET https://cdn.discordapp.com/attachments/1/2/{name}?ex=1"),
            r,
        );
        h
    }

    fn click(p: &PdfPreview, h: &mut Rec) {
        let v = p.on_event(
            h,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU,
                channel_id: 10,
                message_id: 20,
            }),
        );
        assert_eq!(v, Verdict::Pass);
    }

    fn press(p: &PdfPreview, h: &mut Rec, action: &str) {
        p.on_event(
            h,
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }),
        );
    }

    #[test]
    fn only_discords_attachment_addresses_are_taken() {
        assert!(allowed("https://cdn.discordapp.com/attachments/1/2/a.pdf"));
        assert!(allowed(
            "https://media.discordapp.net/ephemeral-attachments/1/2/a.pdf?ex=1"
        ));
        for bad in [
            "http://cdn.discordapp.com/attachments/1/2/a.pdf",
            "https://cdn.discordapp.com.evil.example/attachments/1/2/a.pdf",
            "https://cdn.discordapp.com@evil.example/attachments/a.pdf",
            "https://evil.example/attachments/a.pdf",
            "https://cdn.discordapp.com/icons/1/a.pdf",
            "https://cdn.discordapp.com/attachments/../icons/a.pdf",
            "https://cdn.discordapp.com/attachments/1/a b.pdf",
            "file:///C:/a.pdf",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
        let m = j(
            r#"{"attachments":[{"filename":"a.pdf","content_type":"application/pdf","url":"https://evil.example/attachments/a.pdf"}]}"#,
        );
        assert!(pdfs_of(&m).is_empty());
    }

    #[test]
    fn a_pdf_is_known_by_its_type_or_name_also_in_a_forward() {
        let m = j(
            r#"{"attachments":[{"filename":"a.png","content_type":"image/png","url":"https://cdn.discordapp.com/attachments/1/2/a.png"},
            {"filename":"B.PDF","url":"https://cdn.discordapp.com/attachments/1/2/B.PDF"},
            {"filename":"c.pdf","content_type":"text/html","url":"https://cdn.discordapp.com/attachments/1/2/c.pdf"}],
            "message_snapshots":[{"message":{"attachments":[{"filename":"d","content_type":"application/pdf","url":"https://cdn.discordapp.com/attachments/1/2/d"}]}}]}"#,
        );
        let names: Vec<String> = pdfs_of(&m).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["B.PDF", "d"]);
    }

    #[test]
    fn one_pdf_opens_at_once() {
        let p = PdfPreview::with_viewer(viewer);
        let mut h = file(host(1, &[attachment("a.pdf", 9)]), "a.pdf", b"%PDF-1.7 x");
        click(&p, &mut h);
        assert_eq!(shown(), ["a.pdf"]);
        assert!(h.notes.is_empty() && h.modals.is_empty());
    }

    #[test]
    fn a_large_file_is_not_fetched_and_a_false_pdf_not_shown() {
        let p = PdfPreview::with_viewer(viewer);
        let mut h = host(1, &[attachment("a.pdf", MAX_BYTES + 1)]);
        click(&p, &mut h);
        assert!(h.fetch_calls.is_empty());
        assert!(h.notes[0].1.contains("too large"), "{:?}", h.notes);
        let mut h = file(host(1, &[attachment("a.pdf", 9)]), "a.pdf", b"MZ\x90\0");
        click(&p, &mut h);
        assert_eq!(h.notes[0].1, "a.pdf is not a PDF file.");
        // The CDN's 404 for a file that is gone.
        let mut h = host(1, &[attachment("a.pdf", 9)]);
        click(&p, &mut h);
        assert_eq!(h.notes[0].1, "a.pdf could not be loaded.");
        assert!(shown().is_empty());
        assert!(
            h.logs.iter().all(|l| !l.contains("a.pdf")),
            "no names in the log"
        );
    }

    #[test]
    fn several_pdfs_are_listed_each_account_its_own() {
        let p = PdfPreview::with_viewer(viewer);
        let two = |a: &str, b: &str| [attachment(a, 9), attachment(b, 9)];
        let mut one = file(host(1, &two("a.pdf", "b.pdf")), "b.pdf", b"%PDF-1");
        let mut other = file(host(2, &two("c.pdf", "d.pdf")), "d.pdf", b"%PDF-1");
        click(&p, &mut one);
        click(&p, &mut other);
        assert_eq!(one.modals[0].buttons.len(), 2);
        press(&p, &mut one, "file-1");
        assert_eq!(shown(), ["b.pdf"]);
        press(&p, &mut other, "file-1");
        assert_eq!(shown(), ["d.pdf"]);
        press(&p, &mut one, "file-7");
        let closed = UiEvent::ModalClosed {
            modal: WINDOW,
            reason: phoecord_core::CloseReason::Escape,
        };
        p.on_event(&mut one, Event::Ui(closed));
        press(&p, &mut one, "file-1");
        assert!(shown().is_empty());
        press(&p, &mut other, "file-1");
        assert_eq!(shown(), ["d.pdf"]);
    }

    #[test]
    fn where_there_is_no_viewer_nothing_is_asked_of_discord() {
        let p = PdfPreview::with_viewer(|| None);
        let mut h = host(1, &[attachment("a.pdf", 9)]);
        click(&p, &mut h);
        assert!(h.rest_calls.is_empty() && h.fetch_calls.is_empty());
        assert_eq!(h.notes[0].1, "The PDF preview works on Windows only.");
    }

    #[test]
    fn it_only_listens_to_its_own_clicks() {
        let p = PdfPreview::new();
        assert!(!p.wants_gateway());
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/channels/1/messages"
        }));
        let mut h = host(1, &[attachment("a.pdf", 9)]);
        p.on_event(
            &mut h,
            Event::Ui(UiEvent::MenuAction {
                entry: "other",
                channel_id: 10,
                message_id: 20,
            }),
        );
        assert!(h.rest_calls.is_empty() && h.notes.is_empty());
    }
}
