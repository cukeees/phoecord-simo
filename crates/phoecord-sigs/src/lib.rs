//! Structural locators: Phoenix's functions, vtables and field offsets found from code flow
//! (strings, call graph, constants, field offsets) instead of one build's bytes.
//!
//! [`index::Index`] decodes every function of an [`image::Image`] once and builds sorted call and
//! address-load reference tables; the [`locate`] modules ask it questions. An image is either a
//! file read from disk (feature `file`, [`file::BinaryFile`]) or, in the loader, a view the caller
//! builds over its own mapped sections. Nothing in this crate reads memory it was not handed as a
//! slice, so it has no `unsafe`.
//!
//! Third-party code (EUPL-1.2): see LICENSES/. `phoecord sigs <exe>` runs every desktop locator on a file.

pub mod arm64;
#[cfg(desktop_locators)]
pub mod check;
#[cfg(feature = "file")]
pub mod file;
pub mod image;
pub mod index;
pub mod ios;
#[cfg(desktop_locators)]
pub mod layout;
pub mod locate;
#[cfg(desktop_locators)]
pub mod media_gain;
#[cfg(desktop_locators)]
pub mod mic_block;
pub mod pattern;
pub mod registry;
pub mod sorted;
#[cfg(desktop_locators)]
pub mod table;
#[cfg(desktop_locators)]
pub mod targets;
#[cfg(desktop_locators)]
pub mod x86;

/// What a locator found, or why this build does not match it.
pub type Found<T> = Result<T, String>;

/// A hash of the locators' and decoders' sources, so what a locator found on
/// a build is only reused by the code that found it.
pub const SOURCE: &str = env!("PHOECORD_SIGS_SOURCE");

/// The only match, or how many there were.
fn one<T: Copy>(what: &str, found: &[T]) -> Found<T> {
    match found {
        [only] => Ok(*only),
        _ => Err(format!("{what} matched {} times", found.len())),
    }
}

/// The one distinct value in `found`, or how many there were.
#[cfg(desktop_locators)]
fn only<T: Copy + Ord>(mut found: Vec<T>, what: &str) -> Found<T> {
    found.sort_unstable();
    found.dedup();
    one(what, &found)
}

/// `flag_override: Option<_>` in the store state, as the byte offsets of its
/// tag and value.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct StaffField {
    pub tag: usize,
    pub value: usize,
}

/// Offset of the handler pointer in a gateway registry entry `{name ptr, name
/// len, handler}`.
pub const GATEWAY_HANDLER_FIELD: usize = 2 * size_of::<usize>();
