//! ShikiCodeblocks' colours in the client's own code block (P.9).
//!
//! Phoenix draws a message's code block in native code and colours none of it: there is no
//! syntax highlighter in the client (offline on 0.1.0.2498: no highlighter crate, grammar or
//! scope names in the image; chat markdown is Discord's own parser, whose AST has
//! `CodeBlock{lang}`, `phoecord-recon` `re-2-4-15-theme-plugins`). So the block's text is found in
//! the element `RowView`'s render left, as the pronouns find the author's name
//! ([`super::header_name::find_text`]): the first leaf, depth first, whose `SharedString` near its
//! start is the block's code exactly ([`texts`]), in a slot its parent owns. Nothing
//! build-specific is used: no vtable, no offset.
//!
//! [`replace`] then writes a column `div` into that slot: the client's leaf, kept in a `div` that
//! takes no room and is not drawn (so the client still drops it with the rest of the frame), then
//! PhoeCord's lines ([`draw`]), each run a `div` that sets only its colour. The font and size come
//! from the block's own element, the leaf's parent, so the code keeps the client's monospace look.
//!
//! Where no leaf holds the code (a build that draws it per line, a block over
//! [`MAX_LINES_IN_BLOCK`] lines), the card under the message of 2.4.13 is drawn as before. Not
//! run on Phoenix (2.5.1).

use super::abi::Memory;
use super::element::{ANY_ELEMENT_WORDS, Block, Builders, Child, ElementError, intern};
use super::header_name::Found;
use super::style::{Direction, Hsla, Length, Style};
use phoecord_plugins::shiki_codeblocks::{Kind, Line, Palette};

/// The longest code compared, in bytes.
pub const MAX_CODE: usize = 64 * 1024;
/// The most lines coloured in the client's block; a longer block keeps the card.
pub const MAX_LINES_IN_BLOCK: usize = 400;

/// The strings the client's leaf may hold for `code`: as written, without the line breaks at its
/// end, or with one more.
pub fn texts(code: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for text in [
        code.to_string(),
        code.trim_end_matches(['\n', '\r']).to_string(),
        format!("{code}\n"),
    ] {
        if !text.is_empty() && text.len() <= MAX_CODE && !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

/// A run's text with its spaces kept: a row of text `div`s would fold them.
pub fn keep_spaces(text: &str) -> String {
    text.replace('\t', "    ").replace(' ', "\u{a0}")
}

/// Whether the lexer found anything to colour. A block without it (no language, or one the lexer
/// does not know) is left to the client: redrawing it would only change its layout.
pub fn coloured(lines: &[Line]) -> bool {
    lines.iter().flatten().any(|(_, kind)| *kind != Kind::Plain)
}

/// The `div` that holds the client's leaf: no room, not drawn.
pub fn hidden_style() -> Style {
    Style {
        width: Some(Length::Px(0.0)),
        height: Some(Length::Px(0.0)),
        min_width: Some(Length::Px(0.0)),
        shrink: Some(0.0),
        opacity: Some(0.0),
        ..Style::default()
    }
}

fn row(direction: Direction) -> Style {
    Style {
        flex: Some(direction),
        ..Style::default()
    }
}

/// `lines` as a column of rows of runs, each run a `div` that sets only its colour; an empty line
/// still takes a line's height.
///
/// # Safety
/// As [`Builders::block`].
pub unsafe fn draw(
    builders: &Builders,
    lines: &[Line],
    palette: &Palette,
) -> Result<Child, ElementError> {
    let mut rows = Vec::with_capacity(lines.len());
    for line in lines {
        let mut runs = Vec::with_capacity(line.len().max(1));
        for (text, kind) in line {
            let text = intern(&keep_spaces(text)).ok_or(ElementError::NoText)?;
            let children = [Child::Text(text)];
            let run = Block {
                style: Style {
                    text_color: Some(Hsla::rgb(palette.color(*kind), 1.0)),
                    ..Style::default()
                },
                children: &children,
                ..Block::default()
            };
            // SAFETY: forwarded from the caller's contract.
            runs.push(unsafe { builders.block(&run)? }.element);
        }
        if runs.is_empty() {
            runs.push(Child::Text("\u{a0}"));
        }
        let line = Block {
            style: row(Direction::Row),
            children: &runs,
            ..Block::default()
        };
        // SAFETY: as above; each run is used here once.
        rows.push(unsafe { builders.block(&line)? }.element);
    }
    let column = Block {
        style: row(Direction::Column),
        children: &rows,
        ..Block::default()
    };
    // SAFETY: as above.
    Ok(unsafe { builders.block(&column)? }.element)
}

/// Writes into `found`'s slot a column `div`: the element that was there, in a `div` that takes
/// no room and is not drawn ([`hidden_style`]), then `with`. `Ok(true)` once written; `Ok(false)`,
/// with the slot as it was, without the style functions (the client's text would be drawn twice).
/// On an error no client function has been called.
///
/// # Safety
/// As [`super::header_name::place`]; `with` is used here and nowhere else.
pub unsafe fn replace(
    builders: &Builders,
    mem: &dyn Memory,
    found: Found,
    with: Child,
) -> Result<bool, ElementError> {
    if builders.styling.is_none() {
        return Ok(false);
    }
    let mut original = [0usize; ANY_ELEMENT_WORDS];
    for (i, word) in original.iter_mut().enumerate() {
        *word = mem
            .word(found.slot + 8 * i)
            .ok_or(ElementError::Unreadable)?;
    }
    let [arena, data, vtable, zero] = original;
    if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
        return Err(ElementError::NotAnElement);
    }
    let kept = [Child::Ready(original)];
    let hidden = Block {
        style: hidden_style(),
        children: &kept,
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract; the client's element is moved into the
    // hidden block once.
    let hidden = unsafe { builders.block(&hidden)? }.element;
    let children = [hidden, with];
    let column = Block {
        style: row(Direction::Column),
        children: &children,
        ..Block::default()
    };
    // SAFETY: as above.
    let built = unsafe { builders.block(&column)? };
    let Child::Ready(words) = built.element else {
        return Err(ElementError::NotAnElement);
    };
    // SAFETY: the slot holds an `AnyElement` (checked above) in the element the render just
    // made; the element that was there now lives in the hidden block, so it is written over
    // without being dropped.
    unsafe { (found.slot as *mut [usize; ANY_ELEMENT_WORDS]).write(words) };
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_is_looked_for_with_and_without_its_last_line_break() {
        assert_eq!(texts("a\nb\n"), ["a\nb\n", "a\nb", "a\nb\n\n"]);
        assert_eq!(texts("a"), ["a", "a\n"]);
        assert!(texts("").iter().all(|t| t == "\n"));
        assert!(texts(&"x".repeat(MAX_CODE + 1)).is_empty());
    }

    #[test]
    fn a_block_with_nothing_to_colour_is_left_to_the_client() {
        use phoecord_plugins::shiki_codeblocks::highlight;
        assert!(!coloured(&highlight("", "let a = 1; // x")));
        assert!(!coloured(&highlight("nosuchlang", "let a = 1;")));
        assert!(coloured(&highlight("rust", "let a = 1;")));
    }

    #[test]
    fn the_clients_leaf_takes_no_room_and_is_not_drawn() {
        let s = hidden_style();
        assert_eq!(s.opacity, Some(0.0));
        assert_eq!(s.width, Some(Length::Px(0.0)));
        assert_eq!(s.height, Some(Length::Px(0.0)));
        assert_eq!(
            keep_spaces("\tif a  b"),
            "\u{a0}\u{a0}\u{a0}\u{a0}if\u{a0}a\u{a0}\u{a0}b"
        );
    }
}
