//! What a plugin's menu entry does outside the client (task 2.4.14): open a link in the browser,
//! copy a text to the clipboard; (P.49) save a file to the Downloads folder; (2.3.18) play a
//! video in a window of its own; (P.42) put a text in the client's message box; and (P.26) ask the user for files to
//! upload. A UI in the same process sets how ([`set_opener`],
//! [`set_copier`]: the loader in an in-process launch on Phoenix); with none, or when it refuses,
//! [`open_or_tell`] and [`copy_or_tell`] show the text as a notification instead, so the user can
//! still take it.

use phoecord_core::Host;
use std::sync::OnceLock;

/// Opens a link outside the client (the browser); `false` when it was not opened.
pub type Opener = fn(&str) -> bool;
/// Puts a text on the clipboard; `false` when it was not put there.
pub type Copier = fn(&str) -> bool;
/// Puts a text in the client's message box (P.42: through the clipboard, which keeps it);
/// `false` when it was not.
pub type Paster = fn(&str) -> bool;
/// Starts saving the file at a link under a name (P.49); the path it gets, or `None` when the
/// link was refused.
pub type Downloader = fn(&str, &str) -> Option<String>;
/// A picked file's name (without its folder) and bytes.
pub type PickedFile = (String, Vec<u8>);

/// What a file dialog gave (P.26).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The user closed the dialog without a file.
    Cancelled,
    /// The file is larger than the limit asked for.
    TooLarge { name: String },
    /// Each file is within the limit asked for, all of them together are not.
    TooLargeTogether,
    /// The file could not be read.
    Unreadable { name: String },
    /// At least one file, in the dialog's order.
    Files(Vec<PickedFile>),
}

/// Where a [`Picker`] hands what the user picked, on a thread of its own.
pub type Picked = Box<dyn FnOnce(Pick) + Send>;
/// Shows a dialog titled with the first argument to pick files of at most the second's bytes
/// together, without waiting for it; `false` when no dialog can be shown here.
pub type Picker = fn(&str, u64, Picked) -> bool;
/// Plays a video in a small window over the others (PictureInPicture, 2.3.18); `false` when no
/// window was opened.
pub type Player = fn(&Video) -> bool;

/// A file ExportMessages writes, page by page, the newest page first. Dropped, what was not saved
/// is gone.
pub trait ExportFile: Send {
    /// Keeps one page on disk; after an error the same page may be written again.
    fn write(&mut self, page: &str) -> std::io::Result<()>;
    /// Writes `head`, the pages in reverse (the last one written first) with `between` between
    /// them, and `tail` into a new file called `name` (never over another) in the Downloads
    /// folder; its path. After an error nothing is lost and it can be called again.
    fn save(
        &mut self,
        name: &str,
        head: &str,
        between: &str,
        tail: &str,
    ) -> std::io::Result<String>;
}

/// What a [`Toast`] looks like: Discord's variants, and the clock Vencord gives an upload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    /// Something takes a while: a clock.
    Wait,
    /// It is done: a green check.
    Success,
    /// It was not: red.
    Critical,
}

/// A line shown in the client for a moment, as Discord's own `showToast`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub kind: ToastKind,
    pub text: String,
    /// Titles the desktop notification it becomes where the client cannot draw it.
    pub title: String,
}

/// Shows a toast in the client the account (if known) is signed in to; `false` when there is no
/// client that takes one.
pub type Toaster = fn(Option<u64>, &Toast) -> bool;

/// Starts an [`ExportFile`].
pub type Exporter = fn() -> std::io::Result<Box<dyn ExportFile>>;
/// Shows a file in the system's file manager; `false` when it was not shown.
pub type Revealer = fn(&str) -> bool;

/// Shows a PDF in a window of PhoeCord's own (PdfPreview); `false` when no window was opened.
pub type PdfViewer = fn(Pdf) -> bool;

/// A PDF for [`PdfViewer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pdf {
    /// The file's name, the window's title.
    pub name: String,
    /// Its link, opened in the browser when the window cannot show it after all.
    pub url: String,
    /// The file itself.
    pub data: Vec<u8>,
}

/// A video for [`Player`].
#[derive(Clone, Debug, PartialEq)]
pub struct Video {
    /// Its link (`https`).
    pub url: String,
    /// `(width, height)` in pixels, when Discord gave them.
    pub size: Option<(u32, u32)>,
    /// Start again at the end (PictureInPicture's `loop`).
    pub looping: bool,
    /// The window's title.
    pub title: String,
}

static OPENER: OnceLock<Opener> = OnceLock::new();
static COPIER: OnceLock<Copier> = OnceLock::new();
static PASTER: OnceLock<Paster> = OnceLock::new();
static DOWNLOADER: OnceLock<Downloader> = OnceLock::new();
static PLAYER: OnceLock<Player> = OnceLock::new();
static PDF_VIEWER: OnceLock<PdfViewer> = OnceLock::new();
static EXPORTER: OnceLock<Exporter> = OnceLock::new();
static REVEALER: OnceLock<Revealer> = OnceLock::new();
static PICKER: OnceLock<Picker> = OnceLock::new();
static TOASTER: OnceLock<Toaster> = OnceLock::new();

/// How links are opened. The first one set stays.
pub fn set_opener(open: Opener) {
    let _ = OPENER.set(open);
}

/// How texts are copied. The first one set stays.
pub fn set_copier(copy: Copier) {
    let _ = COPIER.set(copy);
}

/// How texts are put in the message box. The first one set stays.
pub fn set_paster(paste: Paster) {
    let _ = PASTER.set(paste);
}

/// How files are saved. The first one set stays.
pub fn set_downloader(download: Downloader) {
    let _ = DOWNLOADER.set(download);
}

/// How files are picked. The first one set stays.
pub fn set_picker(pick: Picker) {
    let _ = PICKER.set(pick);
}

/// How toasts are shown. The first one set stays.
pub fn set_toaster(show: Toaster) {
    let _ = TOASTER.set(show);
}

/// How videos are played in a window. The first one set stays.
pub fn set_player(play: Player) {
    let _ = PLAYER.set(play);
}

/// How exported files are written. The first one set stays.
pub fn set_exporter(start: Exporter) {
    let _ = EXPORTER.set(start);
}

/// How files are shown in the file manager. The first one set stays.
pub fn set_revealer(reveal: Revealer) {
    let _ = REVEALER.set(reveal);
}

/// Starts a file of ExportMessages; an error when there is no exporter or the disk refuses.
pub fn export() -> std::io::Result<Box<dyn ExportFile>> {
    match EXPORTER.get() {
        Some(start) => start(),
        None => Err(std::io::ErrorKind::Unsupported.into()),
    }
}

/// Shows the file at `path` in the file manager; `false` when it was not shown.
pub fn reveal(path: &str) -> bool {
    REVEALER.get().is_some_and(|reveal| reveal(path))
}

/// How PDFs are shown. The first one set stays; none is set where there is no viewer.
pub fn set_pdf_viewer(show: PdfViewer) {
    let _ = PDF_VIEWER.set(show);
}

/// Whether PDFs can be shown here at all (Windows).
pub fn has_pdf_viewer() -> bool {
    PDF_VIEWER.get().is_some()
}

/// Shows `pdf` in a window; `false` when there is no viewer or it refused.
pub fn show_pdf(pdf: Pdf) -> bool {
    PDF_VIEWER.get().is_some_and(|show| show(pdf))
}

/// Asks the user for files of at most `max` bytes together in a dialog titled `title`; `done` gets what
/// they picked later, on another thread. `false` when there is no picker (a transport
/// without one) or no dialog could be shown: then `done` is never called.
pub fn pick(title: &str, max: u64, done: Picked) -> bool {
    PICKER.get().is_some_and(|pick| pick(title, max, done))
}

/// Shows `toast` in the client, else as a notification. Whether the client took it.
pub fn toast_or_notify(host: &mut dyn Host, toast: &Toast) -> bool {
    let shown = TOASTER
        .get()
        .is_some_and(|show| show(host.self_id(), toast));
    if !shown {
        host.notify(&toast.title, &toast.text);
    }
    shown
}

/// Plays `video` in a window; `false` when there is no player or it refused.
pub fn play(video: &Video) -> bool {
    PLAYER.get().is_some_and(|play| play(video))
}

/// Starts saving `url` as `name`; the path, or `None` when there is no downloader or it refused.
pub fn download(url: &str, name: &str) -> Option<String> {
    DOWNLOADER.get().and_then(|d| d(url, name))
}

/// Opens `url`; `false` when there is no opener or it refused.
pub fn open(url: &str) -> bool {
    OPENER.get().is_some_and(|open| open(url))
}

/// Copies `text`; `false` when there is no copier or it refused.
pub fn copy(text: &str) -> bool {
    COPIER.get().is_some_and(|copy| copy(text))
}

/// Puts `text` in the message box; `false` when there is no paster or it refused (the client is
/// not in front, or another process runs the plugins).
pub fn paste(text: &str) -> bool {
    PASTER.get().is_some_and(|paste| paste(text))
}

/// Opens `url`, else shows it as a notification titled `title`. Whether it was opened.
pub fn open_or_tell(host: &mut dyn Host, title: &str, url: &str) -> bool {
    let opened = open(url);
    if !opened {
        host.notify(title, url);
    }
    opened
}

/// Copies `text`, else shows it as a notification titled `title`. Whether it was copied.
pub fn copy_or_tell(host: &mut dyn Host, title: &str, text: &str) -> bool {
    let copied = copy(text);
    if !copied {
        // Said in the log too: a notification may not be seen (the proxy's is a desktop toast).
        host.log("the clipboard was not written; shown as a notification");
        host.notify(title, text);
    }
    copied
}

/// `text` as JavaScript's `encodeURIComponent` writes it: letters, digits and `-_.!~*'()` as they
/// are, every other byte of its UTF-8 as `%XX`.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_matches_encode_uri_component() {
        assert_eq!(
            encode_uri_component("https://cdn.discordapp.com/a b/ü.png?ex=1&is=2"),
            "https%3A%2F%2Fcdn.discordapp.com%2Fa%20b%2F%C3%BC.png%3Fex%3D1%26is%3D2"
        );
        assert_eq!(encode_uri_component("-_.!~*'()"), "-_.!~*'()");
    }

    #[test]
    fn without_a_client_to_show_it_a_toast_is_a_notification() {
        // No toaster is set in this test binary.
        let mut host = crate::testutil::Rec::default();
        let toast = Toast {
            kind: ToastKind::Success,
            text: "done".into(),
            title: "T".into(),
        };
        assert!(!toast_or_notify(&mut host, &toast));
        assert_eq!(host.notes, [("T".to_string(), "done".to_string())]);
    }

    #[test]
    fn without_an_opener_or_copier_the_text_is_shown() {
        // Nothing is set in this test binary: the notification carries the text.
        let mut host = crate::testutil::Rec::default();
        assert!(!open_or_tell(&mut host, "T", "https://example.com/"));
        assert!(!copy_or_tell(
            &mut host,
            "T",
            "<https://discord.com/users/1>"
        ));
        assert_eq!(
            host.notes,
            [
                ("T".to_string(), "https://example.com/".to_string()),
                ("T".to_string(), "<https://discord.com/users/1>".to_string()),
            ]
        );
    }
}
