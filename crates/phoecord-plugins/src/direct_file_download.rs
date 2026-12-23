//! DirectFileDownload: save attachments straight to disk (Vencord: DirectFileDownload).
//!
//! Ported from Vencord `src/plugins/directFileDownload.desktop/index.tsx` and `native.ts`
//! (GPL-3.0-or-later, Copyright (c) 2026 Vendicated and contributors; author
//! imnotplayinginreallife). Vencord makes the download button of an attachment (and of a text
//! file's preview) save the file with the desktop app's own download manager instead of opening
//! the link in the browser; only `https` links of `cdn.discordapp.com` and `media.discordapp.net`
//! are taken, and when saving fails the link is opened in the browser.
//!
//! Here (task P.49) Phoenix's attachments have no download button a plugin can reach, so the
//! message menu gets "Download Attachments": it asks Discord for the message and saves each of its
//! attachments to the Downloads folder, under its own name (made safe, with ` (1)` when taken),
//! through the loader ([`crate::outside::download`]: on a thread of its own, straight to disk).
//! The notification says where each file goes. Without the loader (a proxy launch), or for a link
//! it refuses, the link is opened in the browser, as Vencord's fallback does. Not ported: the
//! client's own download buttons (no hook on them yet).

use crate::outside;
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Plugin, UiEvent, Val, Verdict,
};

const PLUGIN_ID: &str = "direct_file_download";
/// The message menu entry.
const MENU_DOWNLOAD: &str = "download_attachments";

/// One attachment: its link and its file name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub url: String,
    pub name: String,
}

/// The attachments of `message`, with a link each, in order (the forwarded message's when it has
/// none of its own).
pub fn files_of(message: &Val) -> Vec<File> {
    let read = |m: &Val| -> Vec<File> {
        m.get("attachments")
            .map(Val::as_list)
            .unwrap_or(&[])
            .iter()
            .filter_map(|a| {
                let url = a.str_at(&["url"]).or_else(|| a.str_at(&["proxy_url"]))?;
                let name = a.str_at(&["filename"]).unwrap_or("attachment");
                Some(File {
                    url: url.to_string(),
                    name: name.to_string(),
                })
            })
            .collect()
    };
    let own = read(message);
    if !own.is_empty() {
        return own;
    }
    message
        .get("message_snapshots")
        .map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|s| s.get("message"))
        .flat_map(read)
        .collect()
}

fn fetch(host: &mut dyn Host, channel: u64, id: u64) -> Option<Val> {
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

pub struct DirectFileDownload {
    manifest: Manifest,
}

impl DirectFileDownload {
    pub fn new() -> DirectFileDownload {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "DirectFileDownload",
            env!("CARGO_PKG_VERSION"),
            "Directly download files from Discord instead of opening them in the browser",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["imnotplayinginreallife".into()];
        m.vencord = Some("DirectFileDownload".into());
        m.menu = vec![
            MenuEntry::new(MENU_DOWNLOAD, "menu-download-attachments")
                .with_icon("Download")
                .when(MenuWhen::HasAttachments),
        ];
        DirectFileDownload { manifest: m }
    }

    fn download(&self, host: &mut dyn Host, channel: u64, id: u64) {
        let title = host.t("menu-download-attachments", &[]);
        let files = fetch(host, channel, id)
            .map(|m| files_of(&m))
            .unwrap_or_default();
        if files.is_empty() {
            let body = host.t("direct-download-none", &[]);
            host.notify(&title, &body);
            return;
        }
        for f in files {
            match outside::download(&f.url, &f.name) {
                Some(path) => {
                    let body = host.t("direct-download-saving", &[("path", &path)]);
                    host.notify(&title, &body);
                }
                // Vencord's fallback: the browser.
                None => {
                    outside::open_or_tell(host, &title, &f.url);
                }
            }
        }
    }
}

impl Default for DirectFileDownload {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for DirectFileDownload {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Ui { name } if *name == "menu_action")
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(UiEvent::MenuAction {
            entry: MENU_DOWNLOAD,
            channel_id,
            message_id,
        }) = event
        {
            self.download(host, channel_id, message_id);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const PNG: &str = "https://cdn.discordapp.com/attachments/10/30/cat.png?ex=1";

    #[test]
    fn the_files_of_a_message_or_of_what_it_forwards() {
        let m = j(&format!(
            r#"{{"attachments":[{{"filename":"cat.png","url":"{PNG}"}},{{"proxy_url":"https://media.discordapp.net/attachments/10/31/v.mp4"}}]}}"#
        ));
        assert_eq!(
            files_of(&m),
            [
                File {
                    url: PNG.into(),
                    name: "cat.png".into()
                },
                File {
                    url: "https://media.discordapp.net/attachments/10/31/v.mp4".into(),
                    name: "attachment".into()
                }
            ]
        );
        let fwd = j(&format!(
            r#"{{"attachments":[],"message_snapshots":[{{"message":{{"attachments":[{{"filename":"f.txt","url":"{PNG}"}}]}}}}]}}"#
        ));
        assert_eq!(files_of(&fwd)[0].name, "f.txt");
        assert!(files_of(&j(r#"{"content":"hi"}"#)).is_empty());
    }

    fn host_with(message: &str) -> Rec {
        let mut host = Rec::default();
        let mut ok = HostResponse::new(200);
        ok.body = Some(j(&format!("[{message}]")));
        host.rest_answers
            .insert("GET /channels/10/messages?limit=1&around=20".into(), ok);
        host
    }

    fn click(host: &mut Rec) {
        DirectFileDownload::new().on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_DOWNLOAD,
                channel_id: 10,
                message_id: 20,
            }),
        );
    }

    #[test]
    fn without_the_loader_the_link_is_given_and_no_file_is_said() {
        // No downloader or opener in tests: each link is shown instead.
        let mut host = host_with(&format!(
            r#"{{"id":"20","attachments":[{{"filename":"cat.png","url":"{PNG}"}}]}}"#
        ));
        click(&mut host);
        assert_eq!(host.notes, [("Download Attachments".into(), PNG.into())]);
        let mut plain = host_with(r#"{"id":"20","content":"hi"}"#);
        click(&mut plain);
        assert_eq!(
            plain.notes[0].1,
            "This message has no attachments to download."
        );
    }
}
