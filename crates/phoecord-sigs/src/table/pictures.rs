//! Signature-table names of the media library's picture URL builders (CDN pictures, 2.3.8, and
//! FixImagesQuality, 2.3.9), found structurally (see [`super`]).
//!
//! Each builder formats its URL with `format!`, whose templates Rust now stores as one byte
//! string: a piece is its length byte and its text, an argument `0xC0` and the length of the
//! piece after it. A builder loads its own templates, so it is the one function that loads both
//! of its own (the path without and with a server or user: `avatars/{}` and `users/{}/avatars`).
//! On 0.1.0.2498 each value equals the AOB table's; the templates are the same on 2.0.x.
//!
//! Not found here: `picture_size_first` and `picture_size_second`, whose templates (`{}={}`,
//! `{}?{}`) are shared with other code.

use crate::{Found, index::Index};

/// Each builder's name and the templates (or their start) only it loads.
const BUILDERS: [(&str, &[&[u8]]); 7] = [
    (
        "picture_url_avatar",
        &[b"\x08avatars/\xc0", b"\x06users/\xc0\x08/avatars"],
    ),
    (
        "picture_url_user_banner",
        &[b"\x08banners/\xc0", b"\x06users/\xc0\x08/banners"],
    ),
    (
        "picture_url_guild_banner",
        &[b"\x08banners/\xc0", b"\x07guilds/\xc0\x08/banners"],
    ),
    (
        "picture_url_channel_icon",
        &[b"\x0echannel-icons/\xc0", b"\x09channels/\xc0\x06/icons"],
    ),
    (
        "picture_url_guild_icon",
        &[b"\x06icons/\xc0", b"\x07guilds/\xc0\x06/icons"],
    ),
    (
        "picture_url_decoration",
        &[b"\xc0\x1b/avatar-decoration-presets/"],
    ),
    ("picture_attachment_url", &[b"\x06width=\xc0\x08&height="]),
];

/// The largest builder: the attachment formatter is about 0x5d0 bytes on 0.1.0.2498.
const MAX_BUILDER: usize = 0x1000;

/// Every name of this area with its RVA (`rva` turns an address into one), or why it missed.
pub fn names(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Vec<(String, Found<usize>)> {
    BUILDERS
        .iter()
        .map(|&(name, templates)| (name.to_owned(), builder(ix, name, templates).map(rva)))
        .collect()
}

/// The one function that loads every one of `templates` where it starts.
fn builder(ix: &Index<'_>, name: &str, templates: &[&[u8]]) -> Found<usize> {
    let mut common: Option<Vec<usize>> = None;
    for template in templates {
        let mut loaders = ix
            .text(template)
            .into_iter()
            .flat_map(|at| ix.loads_of(at..at + 1))
            .filter_map(|(site, _)| ix.function(site))
            .filter(|func| func.size() <= MAX_BUILDER)
            .map(|func| func.start)
            .collect::<Vec<_>>();
        loaders.sort_unstable();
        loaders.dedup();
        common = Some(match common {
            None => loaders,
            Some(before) => before.into_iter().filter(|f| loaders.contains(f)).collect(),
        });
    }
    let mut found = common.unwrap_or_default();
    if found.len() > 1 {
        // 2.0.x also loads the avatar's two templates in one more function, with one caller; the
        // builder is called wherever a picture is drawn.
        found.retain(|&start| {
            ix.func(start)
                .is_ok_and(|func| func.callers().iter().count() >= MANY_CALLERS)
        });
    }
    crate::one(name, &found)
}

/// The fewest callers a builder has where another function loads its templates too (the avatar's
/// has 37 on 0.1.0.2498 and 42 on 2.0.101321).
const MANY_CALLERS: usize = 4;
