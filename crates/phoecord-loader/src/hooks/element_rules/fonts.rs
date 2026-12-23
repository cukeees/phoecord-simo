//! A theme's `@font-face`s: font files handed to GPUI's text system, and Discord's own families
//! made to stand for another.
//!
//! The files a `url()` names are read when the theme is applied, from the theme's folder or
//! PhoeCord's `themes` folder and nowhere else, and kept for the process: GPUI keeps the bytes
//! without copying them. They are handed to `TextSystem::add_fonts` on Discord's UI thread, at the
//! next layout of the outermost container ([`super::layout::enter_div`]), on the `TextSystem` the
//! `resolve_font` detour last saw. That detour also rewrites a `gg sans` (or `ABC Ginto`) family
//! to the theme's main family and `gg sans mono` to its code family before the lookup, so a
//! change shows once text is laid out again.
//!
//! Discord also keeps the widths it measured of display names (the member list's, up to 4096, for
//! the process), by the name, the family, the size and the weights. The family there is the one
//! Discord asked for, so a name measured under one theme was drawn in the next one's font at the
//! old width, its last letters cut. The second detour, on what picks a name's font, names the
//! theme's family there too: names measured in different fonts are kept apart.
//!
//! Each window also keeps what `resolve_font` answered, by the font asked for, until the text
//! system is given fonts: some of a window's text stayed in the font from before a theme (all of
//! it drawn before the hooks went in at a start), and a name could be measured in one and drawn in
//! the other. So a change of families is handed over like a file, by an `add_fonts` of none.
//!
//! Until then both detours keep to the families from before, so nothing is measured in a stand-in
//! for a font the text system does not have yet, nor kept under the wrong family.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.

use crate::hook::{Hook as Detour, HookSet};
use crate::log::Logger;
use crate::theme::elements::{Face, Src};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// The largest font file read. Noto Sans CJK, a collection of every CJK language, is about 20 MB.
const LARGEST: u64 = 64 << 20;

/// The main and code families the theme's faces give, `""` keeping Discord's.
static THEME: RwLock<(&'static str, &'static str)> = RwLock::new(("", ""));
/// The families that become [`THEME`] when they are handed over.
static NEXT: Mutex<(&'static str, &'static str)> = Mutex::new(("", ""));
/// The font files read this run, by path, with the families each holds.
static LOADED: Mutex<Vec<(PathBuf, Vec<String>)>> = Mutex::new(Vec::new());
/// Font files read and not yet handed to the text system.
static PENDING: Mutex<Vec<&'static [u8]>> = Mutex::new(Vec::new());
/// Whether [`PENDING`] holds any or the families changed, read without the lock.
static WAITING: AtomicBool = AtomicBool::new(false);
/// The `TextSystem` Discord last looked a font up in.
static SYSTEM: AtomicUsize = AtomicUsize::new(0);
/// `resolve_font`'s relocated original, once hooked.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// `add_fonts`, once located.
static ADD: AtomicUsize = AtomicUsize::new(0);
/// `resolve_font`'s address, once located.
static RESOLVE: AtomicUsize = AtomicUsize::new(0);
/// The address of what picks a display name's font, once located.
static NAME: AtomicUsize = AtomicUsize::new(0);
/// Its relocated original, once hooked.
static NAME_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static HOOK: Mutex<Option<(HookSet, Arc<Detour>)>> = Mutex::new(None);

/// `TextSystem::resolve_font(&self, &Font) -> FontId`, the family the `Font`'s first field.
type ResolveFn = unsafe extern "C" fn(usize, usize) -> usize;
/// What picks a display name's font: `(out, style, size, cx) -> out`, `out`'s first field the
/// family.
type NameFn = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;
/// `TextSystem::add_fonts(&self, Vec<Cow<'static, [u8]>>)`, the `Vec` by pointer: an
/// `anyhow::Error` or null.
type AddFn = unsafe extern "C" fn(usize, *mut [usize; 3]) -> usize;

/// Discord's two families a face can stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Main,
    Mono,
}

impl Role {
    fn of(family: &str) -> Option<Self> {
        let family = family.trim().to_ascii_lowercase();
        if family.starts_with("gg sans mono") {
            Some(Self::Mono)
        } else if family.starts_with("gg sans") || family.starts_with("abc ginto") {
            Some(Self::Main)
        } else {
            None
        }
    }
}

/// Finds `resolve_font`, `add_fonts` and what picks a display name's font (RVAs of the structural
/// targets) in the image at `base`.
pub(super) fn start(base: usize, log: &Logger) {
    let Some(targets) = crate::structural::current().map(|s| &s.targets) else {
        return;
    };
    match &targets.resolve_font {
        Ok(rva) => RESOLVE.store(base.wrapping_add(*rva), Ordering::Release),
        Err(why) => log.log(&format!("element rules: @font-face families off ({why})")),
    }
    match &targets.add_fonts {
        Ok(rva) => ADD.store(base.wrapping_add(*rva), Ordering::Release),
        Err(why) => log.log(&format!("element rules: @font-face files off ({why})")),
    }
    match &targets.name_font {
        Ok(rva) => NAME.store(base.wrapping_add(*rva), Ordering::Release),
        Err(why) => log.log(&format!(
            "element rules: names keep the widths of the font they were first drawn in ({why})"
        )),
    }
}

/// Whether font files, or a change of families, wait for the text system.
pub(crate) fn waiting() -> bool {
    WAITING.load(Ordering::Acquire)
}

/// Reads the files of `faces` and sets the families they make Discord's stand for: `local()`
/// names a family, a `url()` face named for one of Discord's families stands for the one family
/// in its file. `dir` is the theme file's folder.
pub(super) fn apply(faces: &[Face], dir: Option<&Path>, log: &Logger) {
    let themes = phoecord_transport::config::Paths::resolve()
        .data
        .join("themes");
    let roots = [dir.map(Path::to_path_buf), Some(themes)];
    let mut theme = ("", "");
    for face in faces {
        let family = match &face.src {
            Src::Local(family) => family.clone(),
            Src::Url(url) => match load(url, &roots) {
                Ok(families) => match families.as_slice() {
                    _ if families
                        .iter()
                        .any(|f| f.eq_ignore_ascii_case(&face.family)) =>
                    {
                        continue;
                    }
                    [only] if Role::of(&face.family).is_some() => only.clone(),
                    _ => {
                        log.log(&format!(
                            "element rules: line {}: {url} holds {}, not {}",
                            face.line,
                            families.join(", "),
                            face.family
                        ));
                        continue;
                    }
                },
                Err(why) => {
                    log.log(&format!("element rules: line {}: {why}", face.line));
                    continue;
                }
            },
        };
        let slot = match Role::of(&face.family) {
            Some(Role::Main) => &mut theme.0,
            Some(Role::Mono) => &mut theme.1,
            None => {
                log.log(&format!(
                    "element rules: line {}: @font-face for {}: only Discord's families (gg sans, \
                     gg sans mono) take another",
                    face.line, face.family
                ));
                continue;
            }
        };
        if slot.is_empty() {
            *slot = crate::hooks::element::intern(family.trim()).unwrap_or("");
        }
    }
    *NEXT.lock().unwrap_or_else(PoisonError::into_inner) = theme;
    if ADD.load(Ordering::Acquire) == 0 || super::FOUND.get().is_none() {
        // No `add_fonts`, or no container layout to call it in: the families change at once.
        *THEME.write().unwrap_or_else(PoisonError::into_inner) = theme;
    } else if *THEME.read().unwrap_or_else(PoisonError::into_inner) != theme {
        WAITING.store(true, Ordering::Release);
    }
    let wanted = theme != ("", "") || waiting();
    if let Err(why) = hook(wanted) {
        log.log(&format!("element rules: @font-face off ({why})"));
    }
}

/// Puts the `resolve_font` detour and the names' in or takes them out.
fn hook(wanted: bool) -> Result<(), String> {
    let target = RESOLVE.load(Ordering::Acquire);
    let mut made = HOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let enabled = made.as_ref().is_some_and(|(_, h)| h.is_enabled());
    if enabled == wanted {
        return Ok(());
    }
    if target == 0 {
        return Err("resolve_font was not located".to_owned());
    }
    if made.is_none() {
        let mut set = HookSet::new();
        // SAFETY: `resolve_font` as the structural locator found it, `(self, &Font) -> FontId`,
        // which the detour takes and passes on unchanged but for the family.
        let hook = unsafe { set.add(target as *const (), on_resolve_font as *const ()) }
            .map_err(|e| e.to_string())?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        let name = NAME.load(Ordering::Acquire);
        if name != 0 {
            // SAFETY: the function as the structural locator found it, `(out, style, size, cx) ->
            // out`, which the detour takes and passes on unchanged.
            match unsafe { set.add(name as *const (), on_name_font as *const ()) } {
                Ok(hook) => NAME_ORIGINAL.store(hook.original() as usize, Ordering::Release),
                Err(why) => crate::log::Logger::from_env().log(&format!(
                    "element rules: names keep the widths of the font they were first drawn in \
                     ({why})"
                )),
            }
        }
        *made = Some((set, hook));
    }
    let (set, _) = made.as_ref().ok_or("no hook")?;
    if wanted {
        set.install_all()
    } else {
        set.uninstall_all()
    }
    .map_err(|e| e.to_string())
}

/// Reads the font file `url`, inside one of `roots`, once per path: the families it holds.
fn load(url: &str, roots: &[Option<PathBuf>]) -> Result<Vec<String>, String> {
    // Before anything looks for the file: looking is what reaches the other computer.
    if crate::theme::is_network_path(url) {
        return Err(format!("{url} is on another computer"));
    }
    let path = roots
        .iter()
        .flatten()
        .find_map(|root| {
            let root = std::fs::canonicalize(root).ok()?;
            let path = std::fs::canonicalize(root.join(url)).ok()?;
            path.starts_with(&root).then_some(path)
        })
        .ok_or_else(|| {
            format!("no font file {url} next to the theme or in PhoeCord's themes folder")
        })?;
    let known = LOADED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(known, _)| *known == path)
        .map(|(_, families)| families.clone());
    if let Some(families) = known {
        return Ok(families);
    }
    let failed = |err: &dyn std::fmt::Display| format!("{}: {err}", path.display());
    let size = std::fs::metadata(&path).map_err(|e| failed(&e))?.len();
    if size > LARGEST {
        return Err(failed(&format_args!("larger than {} MiB", LARGEST >> 20)));
    }
    let bytes = std::fs::read(&path).map_err(|e| failed(&e))?;
    let families = families_in(&bytes);
    if families.is_empty() {
        return Err(failed(&"not a font file"));
    }
    LOADED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((path, families.clone()));
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(Box::leak(bytes.into_boxed_slice()));
    WAITING.store(true, Ordering::Release);
    Ok(families)
}

/// Hands the files [`load`] read to the text system: on Discord's UI thread, which owns it, once
/// `resolve_font` saw it. As borrowed `Cow`s, in a `Vec` from Discord's allocator, which the text
/// system frees; an empty one when only the families changed, for the caches it clears.
pub(crate) fn hand_over() {
    /// `Cow::Borrowed`, in the capacity word of `Cow::Owned`'s `Vec`.
    const BORROWED: usize = 1 << 63;
    let (system, add) = (SYSTEM.load(Ordering::Acquire), ADD.load(Ordering::Acquire));
    if system == 0 {
        return;
    }
    let mut fonts = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    WAITING.store(false, Ordering::Release);
    *THEME.write().unwrap_or_else(PoisonError::into_inner) =
        *NEXT.lock().unwrap_or_else(PoisonError::into_inner);
    let alloc = super::layout::builders()
        .and_then(|b| b.styling)
        .map(|s| s.alloc);
    // SAFETY: Discord's own allocator, an entry of three words for each font.
    let buffer = alloc
        .filter(|_| add != 0 && !fonts.is_empty())
        .map(|alloc| unsafe { alloc(fonts.len() * 24, 8) })
        .filter(|&buffer| buffer != 0);
    if buffer.is_none() && !fonts.is_empty() {
        Logger::from_env()
            .log("element rules: a theme's font files are left out (no add_fonts or allocator)");
        fonts.clear();
    }
    if add == 0 {
        return;
    }
    let count = fonts.len();
    // An empty `Vec` owns no buffer: its pointer is its entries' alignment.
    let buffer = buffer.unwrap_or(8);
    for (index, font) in fonts.drain(..).enumerate() {
        // SAFETY: `buffer` holds `count` entries of three words.
        unsafe {
            ((buffer + index * 24) as *mut [usize; 3]).write_unaligned([
                BORROWED,
                font.as_ptr() as usize,
                font.len(),
            ]);
        }
    }
    drop(fonts);
    let mut list = [count, buffer, count];
    // SAFETY: `add_fonts` as located, on the `TextSystem` `resolve_font` was handed on this
    // thread, given a `Vec` it owns from here on; the borrowed bytes live for the process.
    let error = unsafe { std::mem::transmute::<usize, AddFn>(add)(system, &raw mut list) };
    let log = Logger::from_env();
    if error != 0 {
        // The `anyhow::Error` is left alone: its vtable is Discord's.
        log.log("element rules: Discord's text system refused a theme's font files");
    } else if count == 0 {
        log.log("element rules: the theme's font families changed; fonts are looked up again");
    } else {
        log.log(&format!(
            "element rules: handed {count} font file(s) to the text system"
        ));
    }
    // What was drawn meanwhile is in the fonts from before.
    super::refresh::want();
}

/// `resolve_font(self, font)`: notes the text system, maps the family, looks it up.
unsafe extern "C" fn on_resolve_font(system: usize, font: usize) -> usize {
    SYSTEM.store(system, Ordering::Release);
    // SAFETY: `resolve_font` received a live `&Font` whose family `SharedString` starts it.
    unsafe { stand_in(font) };
    let original = ORIGINAL.load(Ordering::Acquire);
    // SAFETY: the relocated original, set before the detour went in, with Discord's arguments.
    unsafe { std::mem::transmute::<usize, ResolveFn>(original)(system, font) }
}

/// The display names' font: Discord's choice, its family the one it is measured and drawn in.
unsafe extern "C" fn on_name_font(out: usize, style: usize, size: usize, cx: usize) -> usize {
    let original = NAME_ORIGINAL.load(Ordering::Acquire);
    // SAFETY: the relocated original, set before the detour went in, with Discord's arguments.
    let font = unsafe { std::mem::transmute::<usize, NameFn>(original)(out, style, size, cx) };
    // SAFETY: the original wrote `out`, whose family `SharedString` starts it.
    unsafe { stand_in(out) };
    font
}

/// Names the theme's family in the `SharedString` at `family` if Discord's there stands for it.
///
/// # Safety
/// `family` is null or a live `SharedString` the caller may write.
unsafe fn stand_in(family: usize) {
    let theme = *THEME.read().unwrap_or_else(PoisonError::into_inner);
    // A panic must not unwind into Discord.
    let _ = std::panic::catch_unwind(|| {
        if theme == ("", "") || family == 0 {
            return;
        }
        // SAFETY: the caller's `SharedString`.
        let Some((_, ptr, len)) = (unsafe { super::path::shared_text(family as *const u8) }) else {
            return;
        };
        if len > 256 {
            return;
        }
        // SAFETY: the family's own bytes, live with its `SharedString`.
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        let Some(role) = std::str::from_utf8(bytes).ok().and_then(Role::of) else {
            return;
        };
        let to = match role {
            Role::Main => theme.0,
            Role::Mono => theme.1,
        };
        if to.is_empty() {
            return;
        }
        // SAFETY: the caller's `SharedString` outlives the call, and a static string needs no
        // drop. An `Arc` family overwritten keeps one count it never gives back, so its bytes
        // live on, bounded by Discord's few families.
        unsafe {
            (family as *mut [usize; 3]).write_unaligned([0x18, to.as_ptr() as usize, to.len()])
        };
    });
}

/// The family each face of a font file is known by, its typographic family (name 16) where it has
/// one and else its family (name 1), in English where it is written in several. A file that does
/// not read as one holds none.
fn families_in(file: &[u8]) -> Vec<String> {
    const FACES: usize = 256;
    let word = |at: usize| {
        Some(u16::from_be_bytes(
            file.get(at..at.checked_add(2)?)?.try_into().ok()?,
        ))
    };
    let long = |at: usize| {
        Some(u32::from_be_bytes(file.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
    };
    let family = |face: usize| -> Option<String> {
        let mut records = (0..usize::from(word(face + 4)?)).map(|index| face + 12 + 16 * index);
        let name = long(records.find(|&at| file.get(at..at + 4) == Some(b"name"))? + 8)?;
        let strings = name.checked_add(usize::from(word(name + 4)?))?;
        let mut best = None::<(u8, String)>;
        for at in (0..usize::from(word(name + 2)?)).map(|index| name + 6 + 12 * index) {
            let [platform, encoding, language, id, len, offset] =
                [0, 2, 4, 6, 8, 10].map(|field| word(at + field).unwrap_or(u16::MAX));
            let start = strings + usize::from(offset);
            let Some(bytes) = file
                .get(start..start + usize::from(len))
                .filter(|_| id == 1 || id == 16)
            else {
                continue;
            };
            let text = match (platform, encoding) {
                (0 | 3, _) => {
                    let units = bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&unit| u16::from_be_bytes(unit));
                    String::from_utf16(&units.collect::<Vec<_>>()).ok()
                }
                (1, 0) if bytes.is_ascii() => Some(String::from_utf8_lossy(bytes).into_owned()),
                _ => None,
            };
            let english = match platform {
                0 => true,
                3 => language == 0x409,
                _ => language == 0,
            };
            let rank = u8::from(id == 16) * 2 + u8::from(english);
            if let Some(text) = text.filter(|text| !text.trim().is_empty())
                && best.as_ref().is_none_or(|(known, _)| rank > *known)
            {
                best = Some((rank, text));
            }
        }
        best.map(|(_, text)| text)
    };
    let faces = if file.starts_with(b"ttcf") {
        let count = long(8).map_or(0, |count| count.min(FACES));
        (0..count)
            .filter_map(|index| long(12 + 4 * index))
            .collect()
    } else {
        vec![0]
    };
    let mut families = Vec::new();
    for found in faces.into_iter().filter_map(family) {
        if !families.contains(&found) {
            families.push(found);
        }
    }
    families
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discords_families_are_known_by_their_start() {
        assert_eq!(Role::of("gg sans"), Some(Role::Main));
        assert_eq!(Role::of("GG Sans Mono"), Some(Role::Mono));
        assert_eq!(Role::of("ABC Ginto Nord"), Some(Role::Main));
        assert_eq!(Role::of("Figtree"), None);
    }

    /// The name font's detour puts the theme's family in what the original wrote.
    #[test]
    fn a_names_font_is_the_themes() {
        unsafe extern "C" fn discords(out: usize, _: usize, _: usize, _: usize) -> usize {
            let family = "gg sans";
            // SAFETY: the test's `out`.
            unsafe {
                (out as *mut [usize; 3]).write([0x18, family.as_ptr() as usize, family.len()]);
            }
            out
        }
        let named = || {
            let mut out = [0_usize; 3];
            let at = &raw mut out as usize;
            // SAFETY: `out` holds a `SharedString`, which `discords` writes.
            assert_eq!(unsafe { on_name_font(at, 0, 0, 0) }, at);
            // SAFETY: the static string either wrote.
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(out[1] as *const u8, out[2])) }
                .unwrap()
        };
        NAME_ORIGINAL.store(discords as *const () as usize, Ordering::Release);
        assert_eq!(named(), "gg sans");
        *THEME.write().unwrap() = ("DM Mono", "");
        assert_eq!(named(), "DM Mono");
        *THEME.write().unwrap() = ("", "");
        assert_eq!(named(), "gg sans");
    }

    #[test]
    fn a_font_file_outside_the_theme_folders_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let theme = dir.path().join("theme");
        std::fs::create_dir_all(&theme).unwrap();
        std::fs::write(dir.path().join("outside.ttf"), b"x").unwrap();
        let roots = [Some(theme.clone())];
        assert!(load("../outside.ttf", &roots).is_err());
        std::fs::write(theme.join("inside.ttf"), b"not a font").unwrap();
        let why = load("inside.ttf", &roots).unwrap_err();
        assert!(why.ends_with("not a font file"), "{why}");
    }

    /// A face's typographic family wins over its family, English over other languages, and a
    /// file cut short holds none.
    #[test]
    fn a_font_file_holds_the_families_its_name_table_says() {
        let utf16 = |text: &str| {
            text.encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<_>>()
        };
        let names = [
            (3_u16, 1_u16, 0x407_u16, 16_u16, utf16("Deutsch")),
            (3, 1, 0x409, 1, utf16("Plain")),
            (3, 1, 0x409, 16, utf16("Typo")),
            (1, 0, 0, 1, b"Mac".to_vec()),
        ];
        let mut file = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        file.extend(b"name");
        file.extend([0; 4]);
        file.extend(28_u32.to_be_bytes());
        file.extend([0; 4]);
        let count = u16::try_from(names.len()).expect("count");
        file.extend([0, 0]);
        file.extend(count.to_be_bytes());
        file.extend((6 + 12 * count).to_be_bytes());
        let mut strings = Vec::<u8>::new();
        for (platform, encoding, language, id, text) in &names {
            let fields = [*platform, *encoding, *language, *id];
            let at = u16::try_from(strings.len()).expect("offset");
            let len = u16::try_from(text.len()).expect("len");
            file.extend(
                fields
                    .into_iter()
                    .chain([len, at])
                    .flat_map(u16::to_be_bytes),
            );
            strings.extend(text);
        }
        file.extend(strings);
        assert_eq!(families_in(&file), ["Typo"]);
        assert_eq!(families_in(&file[..40]), Vec::<String>::new());
    }
}
