//! The element rules engine: a theme's `[elements]` CSS rules ([`crate::theme::elements`],
//! `docs/element-rules.md`) applied to Discord's GPUI elements as each is laid out or painted.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! What the hooks need is located at start (the structural `element_rules` target, with the
//! `element_ids` recorder's container layout), and a function is hooked only while the rules in
//! effect need it: [`apply`], run whenever the theme file is (re)loaded, puts each hook in or
//! takes it out ([`crate::hook`], the other threads held). The container layout's detour is the
//! recorder's own, shared ([`crate::hooks::element_ids::want_for_rules`]): one detour on the
//! function, in while either needs it.
//!
//! The rules in effect are published with a generation number; each hook, on Discord's UI
//! thread, keeps its own copy and takes the new one when the number moved, so a glyph's paint
//! costs one atomic load to say "no rule here". Rules are written into an element's style as its
//! layout begins, before Discord reads it, never after prepaint (`docs/RUNBOOK.md` §2a).
//!
//! Views GPUI caches reuse what they drew until they render again: once the rules in effect
//! changed and their hooks are in or out, the next frame refreshes the whole window
//! ([`refresh`]), so a cached view (the channel list) takes them at once.
//!
//! If anything fails, a locator, a hook or a panic inside one, element rules are off for the
//! rest of the run: every hook passes its calls on and is taken out, the log says why, and the
//! theme's colours apply as before.

pub mod fonts;
pub mod layout;
mod paint;
pub(crate) mod path;
pub mod refresh;

use crate::hook::{Hook as Detour, HookSet};
use crate::hooks::element_ids::{Call, PassFn};
use crate::log::Logger;
use crate::theme::Hsla;
use crate::theme::elements::props::{Len, Prop};
use crate::theme::elements::selector::Target;
use crate::theme::elements::{Elements, Sheet, ThemeMode};
use phoecord_sigs::locate::elements::ElementRules;
use std::cell::RefCell;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// The part name of `PHOECORD_SKIP`.
pub const SKIP: &str = "element_rules";

/// A [`Hook`] whose detour hands its [`Call`] to `$run`.
#[cfg(not(windows))]
macro_rules! hook {
    ($what:literal, $run:expr) => {{
        #[allow(clippy::too_many_arguments)]
        unsafe extern "C-unwind" fn detour(
            x0: usize,
            x1: usize,
            x2: usize,
            x3: usize,
            x4: usize,
            x5: usize,
            x6: usize,
            x7: usize,
            d0: f64,
            d1: f64,
            d2: f64,
            d3: f64,
            d4: f64,
            d5: f64,
            d6: f64,
            d7: f64,
        ) -> usize {
            let call = $crate::hooks::element_ids::Call {
                x: [x0, x1, x2, x3, x4, x5, x6, x7],
                d: [d0, d1, d2, d3, d4, d5, d6, d7],
            };
            // SAFETY: Discord's own call of the hooked function.
            unsafe { $run(call) }
        }
        $crate::hooks::element_rules::Hook::new($what, detour)
    }};
}

/// A [`Hook`] whose detour hands its [`Call`] to `$run`, through the recorder's Win64 entry,
/// which reads every argument place.
#[cfg(windows)]
macro_rules! hook {
    ($what:literal, $run:expr) => {{
        unsafe extern "C-unwind" fn run(call: &$crate::hooks::element_ids::Call) -> usize {
            // SAFETY: Discord's own call of the hooked function.
            unsafe { $run(*call) }
        }
        #[unsafe(naked)]
        unsafe extern "C" fn detour() {
            core::arch::naked_asm!(
                "lea rax, [rip + {run}]",
                "jmp {enter}",
                run = sym run,
                enter = sym $crate::hooks::element_ids::win64::enter,
            );
        }
        $crate::hooks::element_rules::Hook::new($what, detour)
    }};
}

pub(crate) use hook;

/// What the hooks need from the binary, found at start, as addresses of this process.
pub(crate) struct Found {
    pub rules: ElementRules,
    pub names: path::Names,
}

impl Found {
    /// The ID stack of `window`, unless it is null.
    ///
    /// # Safety
    /// `window` is null or the live `Window` Discord is laying out or painting in.
    pub unsafe fn stack(&self, window: usize) -> Option<path::Stack<'_>> {
        // SAFETY: forwarded from the caller.
        (window != 0).then(|| unsafe {
            path::Stack::of(
                window as *const u8,
                &self.rules.ids.layout.id_stack,
                &self.names,
            )
        })?
    }
}

pub(crate) static FOUND: OnceLock<Found> = OnceLock::new();
/// Why element rules are off for this run, when they are.
static OFF: Mutex<Option<String>> = Mutex::new(None);
/// Whether [`OFF`] holds a reason, read without the lock.
static IS_OFF: AtomicBool = AtomicBool::new(false);
/// Why the hooks cannot go in on this build, when they cannot (no locator).
static MISSING: Mutex<Option<String>> = Mutex::new(None);
/// The rules in effect, as [`apply`] last published them.
static PUBLISHED: Mutex<Option<Arc<InEffect>>> = Mutex::new(None);
/// Counts what [`apply`] published, for each thread's copy.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Whether the rules last asked for the container layout hook.
static DIV_IN: AtomicBool = AtomicBool::new(false);
/// What the last [`apply`] was given, to leave an unchanged theme alone.
static LAST: Mutex<Option<Arc<Elements>>> = Mutex::new(None);

thread_local! {
    /// This thread's copy of [`PUBLISHED`], and the generation it is of.
    static LOCAL: RefCell<(u64, Option<Arc<InEffect>>)> = const { RefCell::new((0, None)) };
}

/// The rules of the mode in effect.
pub(crate) struct InEffect {
    pub elements: Arc<Elements>,
    pub mode: ThemeMode,
    /// What [`GENERATION`] was when these were published.
    pub generation: u64,
}

impl std::ops::Deref for InEffect {
    type Target = Sheet;

    fn deref(&self) -> &Sheet {
        self.elements.get(self.mode)
    }
}

/// The rules in effect, if there are any and they are `wanted`. Asked for every glyph painted,
/// so it clones nothing to say no.
pub(crate) fn sheet(wanted: impl FnOnce(&Sheet) -> bool) -> Option<Arc<InEffect>> {
    let now = GENERATION.load(Ordering::Acquire);
    if now == 0 || IS_OFF.load(Ordering::Relaxed) {
        return None;
    }
    LOCAL
        .try_with(|local| {
            let mut local = local.try_borrow_mut().ok()?;
            if local.0 != now {
                let published = PUBLISHED
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                *local = (now, published);
            }
            local.1.as_ref().filter(|sheet| wanted(sheet)).cloned()
        })
        .ok()
        .flatten()
}

/// Locates what element rules hook. `base` and `image_len` are Discord's image.
pub fn start(log: &Logger, base: usize, image_len: usize) {
    if crate::hooks::skip::skipped(SKIP) {
        *MISSING.lock().unwrap_or_else(PoisonError::into_inner) = Some("skipped".to_owned());
        log.log("element rules: off (skipped)");
        return;
    }
    fonts::start(base, log);
    refresh::start(log, base);
    let found = match crate::structural::current().map(|s| &s.targets.element_rules) {
        None => Err("no structural locators on this build".to_owned()),
        Some(Err(why)) => Err(why.clone()),
        Some(Ok(rules)) => Ok(rules.clone()),
    };
    let rules = match found {
        Ok(rules) => rules.map_code(|rva| base.wrapping_add(rva)),
        Err(why) => {
            log.log(&format!("element rules: off on this build ({why})"));
            *MISSING.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
            return;
        }
    };
    let image = base..base.saturating_add(image_len);
    let outside = rules.code().into_iter().find(|(_, at)| !image.contains(at));
    if let Some((what, at)) = outside {
        let why = format!("{what} at {at:#x} is outside Discord's image");
        log.log(&format!("element rules: off on this build ({why})"));
        *MISSING.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
        return;
    }
    let parts = |found: bool| if found { "found" } else { "missed" };
    log.log(&format!(
        "element rules: ready (styles +{:#x}/+{:#x}; svg {}, layout request {}, paints {})",
        rules.styles.style,
        rules.styles.hover,
        parts(rules.svg.is_ok()),
        parts(rules.nodes.is_ok()),
        parts(rules.paints.is_ok()),
    ));
    if let Err(why) = &rules.paints {
        log.log(&format!(
            "element rules: ::text, ::icon, ::image and ::box do nothing ({why})"
        ));
    }
    let _ = FOUND.set(Found {
        names: path::Names::new(rules.ids.layout.names, image),
        rules,
    });
    if let Some(theme) = PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        apply_elements(theme.0.as_ref(), theme.1.as_deref(), log);
    }
}

/// A theme given before [`start`] located anything.
#[allow(clippy::type_complexity)]
static PENDING: Mutex<Option<(Option<Arc<Elements>>, Option<std::path::PathBuf>)>> =
    Mutex::new(None);

/// Puts `theme`'s element rules in effect, hooking what they need and unhooking the rest, and
/// hands its `@font-face` files to the text system. A theme without rules unhooks everything.
/// Called whenever the theme file is loaded; an unchanged `[elements]` changes nothing.
pub fn apply(theme: &crate::theme::Theme, log: &Logger) {
    if FOUND.get().is_none()
        && MISSING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    {
        *PENDING.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((theme.elements.clone(), theme.elements_dir.clone()));
        return;
    }
    apply_elements(theme.elements.as_ref(), theme.elements_dir.as_deref(), log);
}

fn apply_elements(elements: Option<&Arc<Elements>>, dir: Option<&Path>, log: &Logger) {
    {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        if last.as_ref() == elements {
            return;
        }
        *last = elements.cloned();
    }
    fonts::apply(elements.map(|e| &e.faces[..]).unwrap_or_default(), dir, log);
    let has_rules =
        elements.is_some_and(|e| !(e.dark.rules.is_empty() && e.light.rules.is_empty()));
    if has_rules {
        let missing = MISSING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(why) = missing.or_else(off_reason) {
            log.log(&format!(
                "element rules: the theme's rules are not applied ({why}); its colours are"
            ));
            return;
        }
    }
    let published = elements.filter(|_| has_rules).map(|elements| {
        let rules = elements.dark.rules.len();
        log.log(&format!("element rules: {rules} rules in effect"));
        Arc::new(InEffect {
            elements: Arc::clone(elements),
            // Phoenix's own light and dark switch is not read yet: the dark sheet applies.
            mode: ThemeMode::Dark,
            generation: GENERATION.load(Ordering::Acquire) + 1,
        })
    });
    if published.is_none() {
        log.log("element rules: none in effect");
    }
    sync(published, log);
    // The hooks are in or out by now: views GPUI caches draw again with what is in effect.
    refresh::want();
}

/// Publishes `now` and puts in the hooks it needs, takes the others out: before the rules when
/// they come, after them when they go, so a hook never runs without its rules.
fn sync(now: Option<Arc<InEffect>>, log: &Logger) {
    let Some(found) = FOUND.get() else {
        return;
    };
    let wanted = wanted(now.as_deref().map(|e| &**e), found);
    let publish = |now: Option<Arc<InEffect>>| {
        let generation = now.as_ref().map_or_else(
            || GENERATION.load(Ordering::Acquire) + 1,
            |now| now.generation,
        );
        *PUBLISHED.lock().unwrap_or_else(PoisonError::into_inner) = now;
        GENERATION.store(generation, Ordering::Release);
    };
    publish(now);
    let mut changed = Vec::new();
    let div = match crate::hooks::element_ids::want_for_rules(wanted.div) {
        Ok(_) => {
            if DIV_IN.swap(wanted.div, Ordering::AcqRel) != wanted.div {
                let way = if wanted.div { "in" } else { "out" };
                changed.push(format!("container layout {way}"));
            }
            true
        }
        Err(why) if wanted.div => {
            turn_off(log, format!("the container layout did not hook: {why}"));
            false
        }
        Err(_) => true,
    };
    if !div {
        return;
    }
    for (hook, target, want) in hooks(found, &wanted) {
        match hook.set(target, want) {
            Ok(false) => {}
            Ok(true) => changed.push(format!("{} {}", hook.what, if want { "in" } else { "out" })),
            Err(why) if want => {
                turn_off(log, format!("{} did not hook: {why}", hook.what));
                return;
            }
            Err(why) => log.log(&format!(
                "element rules: {} did not come out ({why})",
                hook.what
            )),
        }
    }
    if !changed.is_empty() {
        log.log(&format!("element rules: hooks {}", changed.join(", ")));
    }
}

/// Which hooks a sheet needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Wanted {
    div: bool,
    node: bool,
    svg: bool,
    /// `paint_glyph`, `paint_image`, `paint_svg`, `paint_quad`.
    paints: [bool; 4],
}

fn wanted(sheet: Option<&Sheet>, found: &Found) -> Wanted {
    let Some(sheet) = sheet else {
        return Wanted {
            div: fonts::waiting(),
            ..Wanted::default()
        };
    };
    let ending = |target| sheet.index.any_ending_in(target);
    let paints = found.rules.paints.is_ok();
    Wanted {
        div: lays_out(sheet) || fonts::waiting(),
        node: found.rules.nodes.is_ok() && (ending(Target::Node) || paints_px(sheet)),
        svg: found.rules.svg.is_ok() && ending(Target::Svg),
        paints: paint::ENDINGS.map(|target| paints && ending(target)),
    }
}

/// Every hook but the container layout's, where it goes and whether it is wanted.
fn hooks(found: &Found, wanted: &Wanted) -> Vec<(&'static Hook, usize, bool)> {
    let mut hooks = Vec::new();
    if let Ok(nodes) = &found.rules.nodes {
        hooks.push((&layout::NODE, nodes.request, wanted.node));
    }
    if let Ok(svg) = &found.rules.svg {
        hooks.push((&layout::SVG, svg.layout, wanted.svg));
    }
    if let Ok(paints) = &found.rules.paints {
        // A `paint_svg` the hook cannot pass on is left out: icons keep their colour.
        let targets = [
            Some(paints.glyph),
            Some(paints.image),
            paints.svg,
            Some(paints.quad),
        ];
        for ((hook, target), want) in paint::HOOKS.iter().zip(targets).zip(wanted.paints) {
            if let Some(target) = target {
                hooks.push((hook, target, want));
            }
        }
    }
    hooks
}

/// Whether a part `sheet` paints has a `px` length, which follows the rem size only the layout
/// request reads.
fn paints_px(sheet: &Sheet) -> bool {
    sheet.rules.iter().any(|rule| {
        matches!(rule.target(), Target::Box | Target::Icon | Target::Image)
            && rule
                .props
                .iter()
                .any(|prop| matches!(prop, Prop::Edge(_, _, Len::Px(_))))
    })
}

/// Whether `sheet` has rules applied as an element is laid out, which the layout hooks need to
/// follow the path: `::before` and `::after` are elements added to a container as it is.
pub(crate) fn lays_out(sheet: &Sheet) -> bool {
    let ending = |target| sheet.index.any_ending_in(target);
    sheet.index.has_containers()
        || [Target::Node, Target::Svg, Target::Before, Target::After]
            .into_iter()
            .any(ending)
}

fn off_reason() -> Option<String> {
    OFF.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Turns element rules off for the rest of the run: the hooks pass every call on at once and come
/// out on a thread of their own (a hook may be running on the UI thread that called this).
fn turn_off(log: &Logger, why: String) {
    {
        let mut off = OFF.lock().unwrap_or_else(PoisonError::into_inner);
        if off.is_some() {
            return;
        }
        log.log(&format!(
            "element rules: off for this run: {why}; the theme's colours still apply"
        ));
        *off = Some(why);
    }
    IS_OFF.store(true, Ordering::Release);
    *PUBLISHED.lock().unwrap_or_else(PoisonError::into_inner) = None;
    GENERATION.fetch_add(1, Ordering::AcqRel);
    // The hooks pass every call on from now: cached views drop what the rules drew.
    refresh::want();
    let _ = std::thread::Builder::new()
        .name("phoecord-element-rules-off".into())
        .spawn(|| {
            let log = Logger::from_env();
            let _ = crate::hooks::element_ids::want_for_rules(false);
            if let Some(found) = FOUND.get() {
                for (hook, target, _) in hooks(found, &Wanted::default()) {
                    if let Err(why) = hook.set(target, false) {
                        log.log(&format!(
                            "element rules: {} did not come out ({why})",
                            hook.what
                        ));
                    }
                }
            }
        });
}

/// Runs a hook's own work, and turns element rules off if it panics.
pub(crate) fn guard(what: &str, work: impl FnOnce()) {
    if panic::catch_unwind(AssertUnwindSafe(work)).is_err() {
        turn_off(&Logger::from_env(), format!("a panic while {what}"));
    }
}

/// What `background-tint: by` makes of Discord's solid colour `under`.
pub(crate) fn tint(under: [f32; 4], by: Hsla) -> [f32; 4] {
    [by.h, by.s, by.l, under[3] * by.a]
}

/// A colour as GPUI's fields hold it.
pub(crate) fn hsla(color: Hsla) -> [f32; 4] {
    [color.h, color.s, color.l, color.a]
}

/// A function element rules run in front of while they need it.
pub(crate) struct Hook {
    pub what: &'static str,
    detour: PassFn,
    /// The relocated original, once the detour is made; it stays for a call still inside the
    /// detour after the hook comes out.
    original: AtomicUsize,
    made: Mutex<Option<(HookSet, Arc<Detour>)>>,
}

impl Hook {
    pub(crate) const fn new(what: &'static str, detour: PassFn) -> Hook {
        Hook {
            what,
            detour,
            original: AtomicUsize::new(0),
            made: Mutex::new(None),
        }
    }

    /// Runs the original function.
    ///
    /// # Safety
    /// `call` is Discord's own call of it, and the detour was made.
    pub(crate) unsafe fn pass(&self, call: &Call) -> usize {
        let original = self.original.load(Ordering::Acquire);
        // SAFETY: the relocated original of the hooked function, set before its detour could
        // run, which takes what `call` holds.
        unsafe { call.invoke(std::mem::transmute::<usize, PassFn>(original)) }
    }

    /// The relocated original, for a detour that jumps to it itself.
    #[cfg(windows)]
    pub(crate) fn original(&self) -> usize {
        self.original.load(Ordering::Acquire)
    }

    /// Puts the hook on `target` in or takes it out: whether that changed it.
    pub(crate) fn set(&self, target: usize, wanted: bool) -> Result<bool, String> {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        let was = made.as_ref().is_some_and(|(_, h)| h.is_enabled());
        if was == wanted {
            return Ok(false);
        }
        if made.is_none() {
            let mut set = HookSet::new();
            // SAFETY: `target` is the function the structural locator found in Discord's image,
            // checked to take no more than the eight argument places the detour passes on, or
            // hooked by a detour that leaves them where they are (`paint_svg` on Win64); the
            // detour passes every place on and returns what the original does.
            let hook = unsafe { set.add(target as *const (), self.detour as *const ()) }
                .map_err(|e| e.to_string())?;
            self.original
                .store(hook.original() as usize, Ordering::Release);
            *made = Some((set, hook));
        }
        let (set, _) = made.as_ref().ok_or("no hook")?;
        if wanted {
            set.install_all()
        } else {
            set.uninstall_all()
        }
        .map_err(|e| e.to_string())?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::elements::Elements;
    use std::collections::BTreeMap;

    pub(crate) fn elements(css: &str) -> Arc<Elements> {
        let parsed = Elements::parse(&[css.to_owned()], &BTreeMap::new());
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        Arc::new(parsed)
    }

    /// Puts `css` in effect on this thread without any hook, as `apply` publishes it.
    pub(crate) fn publish(css: &str) -> Arc<Elements> {
        let elements = elements(css);
        let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
        let now = Arc::new(InEffect {
            elements: elements.clone(),
            mode: ThemeMode::Dark,
            generation,
        });
        *PUBLISHED.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
        GENERATION.store(generation, Ordering::Release);
        elements
    }

    #[test]
    fn a_sheet_needs_the_hooks_of_what_its_rules_end_in() {
        let sheet = elements("#a::text { color: #fff; }");
        assert!(!lays_out(&sheet.dark));
        assert!(sheet.dark.index.any_ending_in(Target::Text));
        let sheet = elements("#a { gap: 1px; }\n#b::after { content: \"x\"; }");
        assert!(lays_out(&sheet.dark));
        let sheet = elements("#a::box { border-radius: 4px; }");
        assert!(paints_px(&sheet.dark));
        let sheet = elements("#a::box { border-radius: 4dpx; }");
        assert!(!paints_px(&sheet.dark));
    }

    #[test]
    fn a_tint_takes_the_alpha_of_what_it_tints() {
        let by = Hsla {
            h: 0.5,
            s: 0.25,
            l: 0.75,
            a: 0.5,
        };
        assert_eq!(tint([0.1, 0.2, 0.3, 0.8], by), [0.5, 0.25, 0.75, 0.4]);
    }

    /// A panicking hook turns the rules off for the run, and no sheet is in effect after.
    #[test]
    fn a_panic_in_a_hook_turns_element_rules_off() {
        let _guard = layout::tests::LOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        publish("#a { gap: 1px; }");
        assert!(sheet(|_| true).is_some());
        guard("testing", || panic!("in a hook"));
        assert!(off_reason().is_some_and(|why| why.contains("testing")));
        assert!(sheet(|_| true).is_none());
        // For the other tests of this binary.
        *OFF.lock().unwrap_or_else(PoisonError::into_inner) = None;
        IS_OFF.store(false, Ordering::Release);
    }
}
