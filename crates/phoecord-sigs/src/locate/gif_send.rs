//! The send of a GIF chosen in the picker, which GifPaste takes (third-party code,
//! EUPL-1.2: see LICENSES/).

use crate::{Found, index::Index};

/// The span of `<ChatPaneView as PanePickers>::chat_send_gif_link`'s async block, entered by one
/// function, called only by the entity update that runs it, called only by the send itself.
const SPAN: &[u8] = b"<discord_desktop_chat::chat::pane::ChatPaneView as \
    discord_desktop_chat::chat::pane_pickers::PanePickers>::chat_send_gif_link::{{closure}}";

/// `chat_send_gif_link(&mut self, _, link: String, ..)`.
pub fn send(ix: &Index<'_>) -> Found<usize> {
    let span = ix.literal(SPAN).one("GIF send span")?;
    let update = span.callers().one("GIF send update")?;
    let send = update.callers().one("GIF send")?;
    crate::locate::entry_hookable(ix, send.start)?;
    Ok(send.start)
}
