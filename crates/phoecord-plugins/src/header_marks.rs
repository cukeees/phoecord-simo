//! What a plugin puts after the author's name in a message header (the loader's row hook places
//! it, `hooks::header_name`): MessageLatency's clock and UserVoiceShow's speaker.

use phoecord_core::Val;

/// One mark: its text (a glyph, maybe with a few characters) and its colour, `0xRRGGBB`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub text: String,
    pub color: u32,
}

/// What one message's header gets: the names the client may show its author under (the loader
/// looks for one of them), and the mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderMark {
    pub names: Vec<String>,
    pub mark: Mark,
}

/// The names a message's author may be shown under, from the message object itself: the server
/// nickname, the display name, then the username, each once.
pub fn author_names(message: &Val) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for path in [
        &["member", "nick"][..],
        &["author", "global_name"],
        &["author", "username"],
    ] {
        if let Some(name) = message.str_at(path)
            && !name.is_empty()
            && !names.iter().any(|n| n == name)
        {
            names.push(name.to_string());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    #[test]
    fn the_nickname_comes_first_and_nothing_twice() {
        let m = j(r#"{"member":{"nick":"Bee"},"author":{"global_name":"Bee","username":"bob"}}"#);
        assert_eq!(author_names(&m), ["Bee", "bob"]);
        assert!(author_names(&j("{}")).is_empty());
    }
}
