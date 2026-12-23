//! `PHOECORD_SKIP`: parts of the loader left out of one launch, to find which one breaks something
//! in the client. A comma-separated list of view render names (`app_render`,
//! `member_row_render`, ..., `server_list`) and `observer`, `context_menu`, `patches` (every
//! other hook and byte patch), `voice_card`, `voice_mark` (FakeDeafen's marks on your own voice
//! row), `call_timer_stack`, `panel_buttons` (the account
//! panel's plugin buttons), `owner_crown`, `open_server`, `element_ids` (the element ID
//! recorder), `header_nodes` (the message header's name hooks on 2.0.x), `panel_room` (the lists' room
//! under SpotifyControls' card), `hover_bar` (Translate's button in the client's message toolbar).

/// The environment variable.
pub const VAR: &str = "PHOECORD_SKIP";

/// Whether `list` names `part`.
pub fn names(list: &str, part: &str) -> bool {
    list.split(',').any(|one| one.trim() == part)
}

/// Whether this launch leaves `part` out.
pub fn skipped(part: &str) -> bool {
    std::env::var(VAR).is_ok_and(|list| names(&list, part))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_skipped_only_by_its_whole_name() {
        assert!(names("app_render, observer", "observer"));
        assert!(!names("app_render", "render"));
        assert!(!names("", "observer"));
    }
}
