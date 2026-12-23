//! The message toolbar's actions live in a Leyline tree (Windows and Linux x86-64). Insert a renderable component
//! while the row is owned by its builder. Its closure and the resulting GPUI
//! click listener each own a copy of the exact message/channel pair.
use super::{
    ProcessMemory,
    abi::Memory,
    element::{self, Builders, Child},
    kit_draw::KitDraw,
};
use crate::{
    log::Logger,
    ui::{
        kit::{Press, Tone},
        row_ui::{RowAction, quick_button},
    },
};
use phoecord_plugins::translate::{MessageTranslation, shared_translations};
use std::{
    cell::Cell,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

/// Turns the toolbar's button on in Linux Phoenix.
const LINUX_OPT_IN: &str = "PHOECORD_HOVER_BAR";

pub(super) const KEY_BASE: usize = 1 << 16;
pub(super) const CLICK_KEY: usize = super::row_ui::ROW_KEYS + KEY_BASE;
pub(super) fn toolbar_key(key: usize) -> bool {
    key == CLICK_KEY
}

pub(super) fn listener(built: &element::Built) {
    if built.clickable {
        event(18, "listener attached");
    } else {
        event(19, "listener missing");
    }
    if !built.hovers {
        event(20, "hover missing");
    }
    if !built.styled {
        event(21, "style missing");
    }
}
static WANTED: AtomicBool = AtomicBool::new(false);
static BUILDERS: OnceLock<Builders> = OnceLock::new();
static CLIENT: OnceLock<Client> = OnceLock::new();
static EVENTS: AtomicU32 = AtomicU32::new(0);

fn event(bit: u32, msg: &str) {
    if EVENTS.fetch_or(1 << bit, Ordering::Relaxed) & (1 << bit) == 0 {
        Logger::from_env().log(&format!("translate: toolbar {msg}"));
    }
}

pub fn activate() {
    crate::ui::row_ui::set_native_translate(true);
    WANTED.store(true, Ordering::Release);
    event(15, "hooks installed");
}
pub(super) fn wanted() -> bool {
    WANTED.load(Ordering::Acquire)
}
pub(super) fn provide(builders: Builders) {
    let _ = BUILDERS.set(builders);
}

// The client owns both reference counts. Payloads contain no Rust resources,
// and both vtables advertise the exact layout after the two count words.
#[repr(C)]
struct Owned<T> {
    strong: usize,
    weak: usize,
    value: T,
}

unsafe fn owned<T: Copy>(alloc: super::click::Alloc, value: T) -> Option<usize> {
    const { assert!(align_of::<T>() <= align_of::<usize>()) };
    // SAFETY: fresh client allocation, subsequently released by the client.
    unsafe {
        let p = alloc(size_of::<Owned<T>>(), align_of::<Owned<T>>()) as *mut Owned<T>;
        if p.is_null() {
            return None;
        }
        p.write(Owned {
            strong: 1,
            weak: 1,
            value,
        });
        Some(p as usize)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    message: u64,
    channel: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PressData {
    target: Binding,
    restore: bool,
}

thread_local! {
    static DRAWING: Cell<Option<PressData>> = const { Cell::new(None) };
    static CLICKING: Cell<Option<PressData>> = const { Cell::new(None) };
}

fn scoped<R>(
    slot: &'static std::thread::LocalKey<Cell<Option<PressData>>>,
    data: PressData,
    f: impl FnOnce() -> R,
) -> R {
    struct Reset(
        &'static std::thread::LocalKey<Cell<Option<PressData>>>,
        Option<PressData>,
    );
    impl Drop for Reset {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }
    let _reset = Reset(slot, slot.replace(Some(data)));
    f()
}

pub(super) fn dispatch(data: PressData, f: impl FnOnce()) {
    scoped(&CLICKING, data, f)
}

pub(super) unsafe fn press_box(alloc: super::click::Alloc) -> Option<usize> {
    // SAFETY: the click handler transfers the allocation to a matching Fn vtable.
    unsafe { owned(alloc, DRAWING.get()?) }
}
impl Binding {
    fn translated(self) -> Option<bool> {
        let model = shared_translations();
        if model.channel_of(self.message) != Some(self.channel)
            || phoecord_plugins::message_logger::shared_marks().is_deleted(self.message)
        {
            return None;
        }
        match model.get(self.message) {
            None => Some(false),
            Some(MessageTranslation::Translated { .. }) => Some(true),
            _ => None,
        }
    }
}

pub(super) fn action(key: usize) -> Option<RowAction> {
    if key != KEY_BASE {
        return None;
    }
    let PressData { target: b, restore } = CLICKING.get()?;
    if b.translated() != Some(restore) {
        event(1, "stale click");
        return None;
    }
    Some(if restore {
        RowAction::Dismiss(b.message)
    } else {
        RowAction::Translate {
            message: b.message,
            channel: b.channel,
        }
    })
}

type Render =
    unsafe extern "C-unwind" fn(*mut [usize; 4], *const Binding, usize, usize) -> *mut [usize; 4];

#[repr(C)]
struct Renderer {
    drop_in_place: unsafe extern "C-unwind" fn(*mut u8),
    size: usize,
    align: usize,
    calls: [Render; 3],
}
static RENDERER: Renderer = Renderer {
    drop_in_place: super::click::no_drop,
    size: size_of::<Binding>(),
    align: align_of::<Binding>(),
    calls: [render; 3],
};

unsafe extern "C-unwind" fn render(
    out: *mut [usize; 4],
    data: *const Binding,
    _window: usize,
    _app: usize,
) -> *mut [usize; 4] {
    let builders = BUILDERS.get().expect("prepared");
    let drawn = std::panic::catch_unwind(|| {
        event(3, "component rendered");
        // SAFETY: the live closure carries exactly one Binding.
        let b = unsafe { data.read() };
        let restore = b.translated()?;
        let client = CLIENT.get()?;
        let press = Press {
            id: "pc-translate-action".into(),
            key: KEY_BASE,
        };
        let color = super::icon_colour::known().or_else(super::theme::live_text_default);
        if color.is_some() {
            event(4, "theme color");
        } else {
            event(5, "neutral color");
        }
        let tone = Tone::Rgb(color.unwrap_or(0x949ba4));
        let button = quick_button(
            press,
            client.labels[usize::from(restore)].clone(),
            tone,
            restore,
        );
        let kit = KitDraw {
            builders,
            key_base: super::row_ui::ROW_KEYS,
        };
        let child = scoped(&DRAWING, PressData { target: b, restore }, || {
            // SAFETY: Phoenix invokes its component on the GPUI thread.
            unsafe { kit.draw(&button) }
        });
        if let Some(Child::Ready(words)) = child {
            event(6, "action inserted");
            if restore {
                event(7, "restore inserted");
            }
            Some(words)
        } else {
            None
        }
    })
    .ok()
    .flatten();
    // SAFETY: always initialize the caller's result with one live AnyElement,
    // even if the message left the model while the host retained its node.
    unsafe {
        out.write(drawn.unwrap_or_else(|| {
            event(8, "insertion refused");
            builders.empty_element()
        }));
    }
    out
}

type Build = unsafe extern "C-unwind" fn(usize, usize, u8) -> usize;
type Wrap = unsafe extern "C-unwind" fn(usize, f32) -> usize;
#[repr(C, align(16))]
struct Component([std::mem::MaybeUninit<u8>; 0x168]);
#[repr(C, align(16))]
struct Fallback([std::mem::MaybeUninit<u8>; 0x100]);
/// Win64 only: System V's constructor takes the node and boxes it itself.
type BoxNode = unsafe extern "C-unwind" fn(*mut Fallback, usize) -> *mut Fallback;
type Make = unsafe extern "C-unwind" fn(
    *mut Component,
    *const u8,
    usize,
    usize,
    *const Renderer,
    usize,
) -> *mut Component;
type Push = unsafe extern "C-unwind" fn(usize, *mut Component) -> usize;
struct Client {
    build: Build,
    wrap: Wrap,
    new: unsafe extern "C-unwind" fn() -> usize,
    make: Make,
    boxer: Option<BoxNode>,
    push: Push,
    alloc: super::click::Alloc,
    labels: [String; 2],
}

thread_local! {static ACTIVE:Cell<Option<Binding>>=const{Cell::new(None)};}
struct Scope(Option<Binding>);
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0.take());
    }
}

fn binding(state: usize) -> Option<Binding> {
    // Both verified builders copy this field into the native button context.
    let message = ProcessMemory.word(state.checked_add(0x58)?)? as u64;
    let channel = shared_translations().channel_of(message)?;
    Some(Binding { message, channel })
}
unsafe extern "C-unwind" fn build(state: usize, row: usize, animate: u8) -> usize {
    let client = CLIENT.get().expect("prepared");
    let current = std::panic::catch_unwind(|| {
        event(9, "builder entered");
        let value = binding(state);
        if value.is_none() {
            event(10, "message unknown");
        }
        value
    })
    .ok()
    .flatten();
    let _scope = Scope(ACTIVE.replace(current));
    // SAFETY: the client's own arguments; also covers the compact tail-call branch.
    unsafe { (client.build)(state, row, animate) }
}

// A Phoenix node has two reference counts followed by its payload. The
// verified append implementation uses SmallVec<[Node;1]> at payload+0xb0.
fn children(mem: &dyn Memory, owner: usize) -> Option<(usize, usize)> {
    if owner < 65536
        || !owner.is_multiple_of(8)
        || owner.checked_add(0xe8).is_none()
        || mem.word(owner)? != 1
        || mem.word(owner + 8)? != 1
    {
        return None;
    }
    let area = owner + 0xc0;
    let cap = mem.word(area + 32)?;
    if cap <= 1 {
        return Some((area, cap));
    }
    let ptr = mem.word(area)?;
    let len = mem.word(area + 8)?;
    (ptr >= 65536
        && ptr.is_multiple_of(8)
        && cap <= 4096
        && len <= cap
        && len <= 64
        && ptr.checked_add(len * 32).is_some())
    .then_some((ptr, len))
}

/// Only rotate the just-grown unique list when its last entry is precisely
/// the node that was transferred. Otherwise leave the appended child last.
unsafe fn first(owner: usize, slot: usize, before: usize) -> bool {
    let Some((ptr, len)) = children(&ProcessMemory, owner) else {
        return false;
    };
    if len != before + 1 || len < 2 {
        return false;
    }
    let last = ptr + before * 32;
    let Some(component) = ProcessMemory.word(last + 8) else {
        return false;
    };
    if ProcessMemory.word(last).map(|w| w as u32) != Some(10)
        || component < 65536
        || !component.is_multiple_of(8)
        || component.checked_add(8).and_then(|p| ProcessMemory.word(p)) != Some(slot)
    {
        return false;
    }
    // SAFETY: the native append just initialized these 32-byte slots on a
    // unique node. Move opaque bytes, including potentially uninitialized padding.
    unsafe {
        std::slice::from_raw_parts_mut(ptr as *mut std::mem::MaybeUninit<[u64; 4]>, len)
            .rotate_right(1)
    };
    true
}

/// Moves the action's component into the row, last. The row's owner after it and the closure's
/// box, `None` with the row untouched when the client gave no memory.
///
/// # Safety
/// `client` holds the running client's functions, `content` the row its builder owns.
unsafe fn insert(client: &Client, content: usize, b: Binding) -> Option<(usize, usize)> {
    const KEY: &[u8] = b"pc-translate";
    // SAFETY: the locator checks this ABI's component constructor, closure and move into the
    // same node list as the native action buttons. The fallback outlives the constructor.
    unsafe {
        let slot = owned(client.alloc, b)?;
        let mut element = std::mem::MaybeUninit::<Component>::uninit();
        let mut fallback = std::mem::MaybeUninit::<Fallback>::uninit();
        let node = (client.new)();
        let node = match client.boxer {
            Some(boxer) => boxer(fallback.as_mut_ptr(), node) as usize,
            None => node,
        };
        (client.make)(
            element.as_mut_ptr(),
            KEY.as_ptr(),
            KEY.len(),
            slot,
            &RENDERER,
            node,
        );
        Some(((client.push)(content, element.as_mut_ptr()), slot))
    }
}

unsafe extern "C-unwind" fn wrap(content: usize, opacity: f32) -> usize {
    let client = CLIENT.get().expect("prepared");
    let owner = Cell::new(content);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        event(11, "wrap entered");
        let Some(b) = ACTIVE.take() else { return };
        if !wanted() || b.translated().is_none() {
            return;
        }
        event(16, "message bound");
        let count = children(&ProcessMemory, content).map(|(_, n)| n);
        // SAFETY: the client's own row, on its thread; `prepare` took verified calls only.
        unsafe {
            let Some((row, slot)) = insert(client, content, b) else {
                event(12, "binding refused");
                return;
            };
            owner.set(row);
            if count.is_some_and(|n| first(owner.get(), slot, n)) {
                event(13, "slot first");
            } else {
                event(14, "slot appended");
            }
        }
    }));
    // SAFETY: always forward the current owner, including after copy-on-write.
    unsafe { (client.wrap)(owner.get(), opacity) }
}

/// # Safety
/// scan and base must describe the unpatched running Phoenix image.
pub unsafe fn prepare(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> bool {
    if super::skip::skipped("hover_bar") {
        return false;
    }
    // Linux: opt-in until it is seen live. The hook before this one crashed 2.0.101989 there.
    if !cfg!(windows) && std::env::var_os(LINUX_OPT_IN).is_none() {
        log.log(&format!(
            "translate: toolbar off on Linux ({LINUX_OPT_IN}=1 turns it on); the row's own button is used"
        ));
        return false;
    }
    let Some(builders) = BUILDERS.get().filter(|b| b.clicks.is_some()) else {
        log.log("translate: toolbar disabled or row controls unavailable");
        return false;
    };
    let Some((h, [new, _, _], [make, push], boxer)) = scan
        .structural
        .and_then(|s| s.targets.hover_bar.as_ref().ok())
        .and_then(|h| {
            let (calls, boxer) = if cfg!(windows) {
                let [make, push, boxer] = h.component?;
                ([make, push], Some(boxer))
            } else {
                (h.node_component?, None)
            };
            Some((h, h.mount?, calls, boxer))
        })
    else {
        log.log("translate: toolbar unsupported node ABI");
        return false;
    };
    let config = phoecord_transport::config::Config::load(
        &phoecord_transport::config::Paths::resolve().config,
    )
    .unwrap_or_default();
    if !crate::worker::row_settings(&config).translate_button {
        return false;
    }
    let tr = phoecord_i18n::Localizer::new(&crate::ui::settings::language(&config));
    let before = set.len();
    let mut add = || -> Result<(), String> {
        // SAFETY: the locator checks both branches of the builder and the node ABI.
        unsafe {
            let original = set
                .add((base + h.build) as *const (), build as Build as *const ())
                .map_err(|e| e.to_string())?
                .original() as usize;
            let wrapper = set
                .add((base + h.wrap) as *const (), wrap as Wrap as *const ())
                .map_err(|e| e.to_string())?
                .original() as usize;
            CLIENT
                .set(Client {
                    build: std::mem::transmute::<usize, Build>(original),
                    wrap: std::mem::transmute::<usize, Wrap>(wrapper),
                    new: std::mem::transmute::<usize, unsafe extern "C-unwind" fn() -> usize>(
                        base + new,
                    ),
                    make: std::mem::transmute::<usize, Make>(base + make),
                    boxer: boxer.map(|boxer| std::mem::transmute::<usize, BoxNode>(base + boxer)),
                    push: std::mem::transmute::<usize, Push>(base + push),
                    alloc: builders.clicks.unwrap().alloc,
                    labels: [
                        tr.t("phoenix-translate-button"),
                        tr.t("phoenix-translate-original"),
                    ],
                })
                .map_err(|_| "already prepared".to_owned())?;
        }
        Ok(())
    };
    if let Err(e) = add() {
        let _ = set.roll_back(before);
        log.log(&format!("translate: toolbar setup refused ({e})"));
        return false;
    }

    if builders.icons.is_none() {
        log.log("translate: toolbar svg unavailable");
    }
    log.log("translate: toolbar node bridge ready");
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_press_survives_many_draws_and_nested_dispatch() {
        let data = |message| PressData {
            target: Binding {
                message,
                channel: 8,
            },
            restore: false,
        };
        unsafe extern "C-unwind" fn alloc(size: usize, align: usize) -> usize {
            assert_eq!(size, size_of::<Owned<PressData>>());
            assert_eq!(align, align_of::<Owned<PressData>>());
            Box::into_raw(Box::<Owned<PressData>>::new_uninit()) as usize
        }
        let make = |i| {
            scoped(&DRAWING, data(i), || {
                // SAFETY: stand-in allocator returns the exact client box layout.
                unsafe { Box::from_raw(press_box(alloc).unwrap() as *mut Owned<PressData>) }
            })
        };
        let retained = make(1);
        assert_eq!((retained.strong, retained.weak), (1, 1));
        assert_eq!(std::mem::offset_of!(Owned<PressData>, value), 16);
        for i in 2..10002 {
            assert_eq!(make(i).value, data(i));
        }
        dispatch(retained.value, || {
            dispatch(data(2), || assert_eq!(CLICKING.get(), Some(data(2))));
            assert_eq!(CLICKING.get(), Some(data(1)));
        });
        assert_eq!(CLICKING.get(), None);
        assert_eq!(DRAWING.get(), None);
    }

    #[test]
    fn current_action_matches_the_proxy_snapshot() {
        let model = shared_translations();
        let b = Binding {
            message: 987654321045670001,
            channel: 987654321045670002,
        };
        model.put_channel(b.message, b.channel);
        let click = |restore| {
            scoped(&CLICKING, PressData { target: b, restore }, || {
                action(KEY_BASE)
            })
        };
        assert_eq!(action(KEY_BASE), None);
        assert_eq!(
            click(false),
            Some(RowAction::Translate {
                message: b.message,
                channel: b.channel
            })
        );
        model.put(b.message, MessageTranslation::Translating);
        assert_eq!(click(false), None);
        for native in [true, false] {
            model.put(
                b.message,
                MessageTranslation::Translated {
                    native,
                    text: String::new(),
                    source_language: String::new(),
                },
            );
            assert_eq!(click(false), None);
            assert_eq!(click(true), Some(RowAction::Dismiss(b.message)));
        }
        model.dismiss(b.message);
        assert_eq!(click(true), None);
        model.put_channel(b.message, b.channel + 1);
        assert_eq!(click(false), None);
    }

    #[test]
    fn native_smallvec_reorders_only_a_verified_new_child() {
        for n in [1, 3, 7, 17, 31] {
            let mut list: Vec<[usize; 4]> = (0..=n).map(|i| [0, 65536 + i * 8, i, 0]).collect();
            let slot = 65536 + n * 8;
            let component = [0usize, slot];
            list[n] = [10, component.as_ptr() as usize, 0, 0];
            let old = list.clone();
            let mut owner = [0usize; 32];
            owner[0] = 1;
            owner[1] = 1;
            owner[24] = list.as_mut_ptr() as usize;
            owner[25] = list.len();
            owner[28] = list.capacity();
            let ptr = owner.as_ptr() as usize;
            // SAFETY: synthetic owner and its initialized heap storage are live.
            unsafe {
                assert!(!first(ptr, slot + 8, n));
                assert!(!first(ptr, slot, n + 1));
                owner[0] = 2;
                std::hint::black_box(&owner);
                assert!(!first(ptr, slot, n));
                assert_eq!(list, old);
                owner[0] = 1;
                std::hint::black_box(&owner);
                assert!(first(ptr, slot, n));
            }
            assert_eq!(list[0], old[n]);
            assert_eq!(&list[1..], &old[..n]);
        }
    }

    /// Win64's constructor gets the boxed fallback, System V's the node itself; the row's new
    /// owner is what the push returned.
    #[test]
    fn the_fallback_goes_to_the_constructor_as_each_abi_takes_it() {
        const NODE: usize = 0x5000;
        thread_local! { static MADE: Cell<[usize; 3]> = const { Cell::new([0; 3]) }; }
        unsafe extern "C-unwind" fn new() -> usize {
            NODE
        }
        unsafe extern "C-unwind" fn boxer(out: *mut Fallback, node: usize) -> *mut Fallback {
            // SAFETY: the caller's slot is larger than two words.
            unsafe { out.cast::<[usize; 2]>().write([5, node]) };
            out
        }
        unsafe extern "C-unwind" fn make(
            out: *mut Component,
            key: *const u8,
            len: usize,
            slot: usize,
            renderer: *const Renderer,
            node: usize,
        ) -> *mut Component {
            // SAFETY: the key outlives the call.
            assert_eq!(
                unsafe { std::slice::from_raw_parts(key, len) },
                b"pc-translate"
            );
            assert!(std::ptr::eq(renderer, &raw const RENDERER));
            let boxed = if node == NODE {
                0
            } else {
                // SAFETY: anything else is the slot `boxer` filled.
                unsafe { (node as *const [usize; 2]).read()[1] }
            };
            MADE.set([slot, node, boxed]);
            out
        }
        unsafe extern "C-unwind" fn push(row: usize, _: *mut Component) -> usize {
            row + 8
        }
        unsafe extern "C-unwind" fn alloc(_: usize, _: usize) -> usize {
            Box::into_raw(Box::<Owned<Binding>>::new_uninit()) as usize
        }
        unsafe extern "C-unwind" fn build(_: usize, _: usize, _: u8) -> usize {
            0
        }
        unsafe extern "C-unwind" fn wrap(_: usize, _: f32) -> usize {
            0
        }
        let b = Binding {
            message: 11,
            channel: 12,
        };
        for boxer in [None, Some(boxer as BoxNode)] {
            let client = Client {
                build,
                wrap,
                new,
                make,
                boxer,
                push,
                alloc,
                labels: [String::new(), String::new()],
            };
            // SAFETY: the stand-ins above touch only what they are given.
            let (row, slot) = unsafe { insert(&client, 0x7000, b) }.unwrap();
            assert_eq!(row, 0x7008);
            // SAFETY: `alloc` made this box and nothing else frees it.
            let owned = unsafe { Box::from_raw(slot as *mut Owned<Binding>) };
            assert_eq!((owned.strong, owned.weak, owned.value), (1, 1, b));
            let [made, node, boxed] = MADE.get();
            assert_eq!(made, slot);
            assert_eq!(boxed, if boxer.is_some() { NODE } else { 0 });
            assert_eq!(node == NODE, boxer.is_none());
        }
    }

    #[test]
    fn nested_and_consumed_contexts_are_restored() {
        let a = Binding {
            message: 1,
            channel: 2,
        };
        let b = Binding {
            message: 3,
            channel: 4,
        };
        let _outer = Scope(ACTIVE.replace(Some(a)));
        {
            let _nested = Scope(ACTIVE.replace(Some(b)));
            assert_eq!(ACTIVE.take(), Some(b));
            assert_eq!(ACTIVE.take(), None);
        }
        assert_eq!(ACTIVE.take(), Some(a));
    }
}
