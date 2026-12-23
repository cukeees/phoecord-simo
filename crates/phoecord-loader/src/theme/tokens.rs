//! Phoenix's own palette token names (task 2.3.1), in the exact order the live palette uses.
//!
//! `phoecord-recon` (2026-11-27, "`ManaTheme`'s colour fields found") read a sorted table of 749
//! kebab-case design-token names (`activity-timebar-progress-background` … `white`) out of the
//! Phoenix devtools' own Rive-inspector panel, and cross-checked 13 of them against real callers
//! of the palette global: each one lines up with a semantically matching field (`background-brand`,
//! `text-link`, `white`, …). The palette itself is `u32 colours[749]`, one packed RGBA value per
//! token, indexed by the token's position in this exact list — `byte offset = 4 * index`. These
//! are plain design-token names (the same kind of string any CSS theme ships), not addresses or
//! disassembly, so they are safe for the public repo; see `crate::hooks::theme` for the hook that
//! writes a loaded theme into the live palette by these names.
//!
//! [`TOKEN_NAMES`] is generated once from the private recon notes and committed as plain text
//! (`tokens_data.txt`, one name per line) — never regenerate it by reading the Phoenix binary from
//! this crate; that is `phoecord-recon`'s job, not ours.

/// The 749 token names, sorted (the order the palette indexes by), split once from the embedded
/// text (`tokens_data.txt`) and cached — there is no `const` way to split a string into a slice
/// of slices, so this stands in for a `pub static TOKEN_NAMES: &[&str]`.
pub fn token_names() -> &'static [&'static str] {
    static NAMES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| include_str!("tokens_data.txt").lines().collect())
        .as_slice()
}

/// How many colour slots the live palette has.
pub const TOKEN_COUNT: usize = 749;

/// The palette slot index for a token name, or `None` if Phoenix has no such token.
///
/// `TOKEN_NAMES` is sorted, so this is a binary search, not a linear scan.
pub fn token_index(name: &str) -> Option<usize> {
    token_names().binary_search(&name).ok()
}

/// The token name at a palette slot index, or `None` if out of range.
pub fn token_name(index: usize) -> Option<&'static str> {
    token_names().get(index).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_exactly_749_sorted_unique_names() {
        let names = token_names();
        assert_eq!(names.len(), TOKEN_COUNT);
        let mut sorted = names.to_vec();
        sorted.sort_unstable();
        assert_eq!(names, sorted.as_slice(), "TOKEN_NAMES must stay sorted");
        let mut unique = names.to_vec();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "no duplicate tokens");
    }

    #[test]
    fn first_and_last_tokens_match_the_recon_notes() {
        assert_eq!(token_name(0), Some("activity-timebar-progress-background"));
        assert_eq!(token_name(748), Some("white"));
        assert_eq!(token_name(749), None);
    }

    #[test]
    fn cross_checked_tokens_resolve_to_the_offsets_the_recon_notes_confirmed() {
        // `phoecord-recon`, "ManaTheme's colour fields found": 13 real callers read these
        // offsets; divided by 4 they are these indices. byte_offset = 4 * index.
        for (token, byte_offset) in [
            ("background-brand", 0x70),
            ("border-feedback-warning", 0x1a0),
            ("border-muted", 0x1a8),
            ("border-subtle", 0x1b4),
            ("card-background-default", 0x1cc),
            ("text-default", 0xaa8),
            ("text-link", 0xac0),
            ("text-strong", 0xae0),
            ("white", 0xbb0),
        ] {
            let index = token_index(token).unwrap_or_else(|| panic!("missing token {token}"));
            assert_eq!(index * 4, byte_offset, "{token}");
        }
    }

    #[test]
    fn unknown_token_names_resolve_to_nothing() {
        assert_eq!(token_index("not-a-real-token"), None);
        assert_eq!(token_index(""), None);
    }
}
