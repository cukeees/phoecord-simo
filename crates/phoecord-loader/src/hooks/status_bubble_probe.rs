//! A log-only probe of the custom status's thought bubble on a profile (P.85), kept for the next
//! look at the bubble and not registered (it gave the outline that led to
//! `radial_status::BubbleHook`; register it on `View::StatusBubble` to log one again). Its first
//! use: the bubble's small tail circles lie on the avatar's ring, and which of the bubble's
//! elements they are is not known from the code (the bubble is drawn by the render of the
//! component `discord_desktop_profile::nav::profile::status_bubble::Hosted`, through the closures
//! of GPUI's component path, `status_bubble_render` and `_2`, found as `Avatar`'s are).
//!
//! After the first render of the bubble whose element can be read, the probe logs the element's
//! outline once: each element as the RVA of its vtable, and the elements found in it (an
//! `AnyElement`, `[arena, data, vtable, 0]`, kept in the element's own bytes or in a buffer one
//! of its words points at), three levels down, at most [`NODES`] of them. It writes nothing; a
//! build where the closures are not found turns them off in the view wrap's own log
//! line, and nothing else happens.

use super::abi::Memory;
use super::view_wrap::{RenderCall, ViewHook};
use crate::hooks::guard::LogFn;
use std::sync::atomic::{AtomicBool, Ordering};

/// How many bytes of an element are looked through for its children.
pub const SPAN: usize = 0x300;
/// How many bytes a pointer of an element is looked through (a children buffer).
pub const BUFFER: usize = 0x100;
/// How deep the outline goes.
pub const DEPTH: usize = 3;
/// The most elements in the outline.
pub const NODES: usize = 48;

/// The image's place in memory: an address is code or a vtable of the client when it is inside.
#[derive(Clone, Copy, Debug)]
pub struct Image {
    pub base: usize,
    pub size: usize,
}

impl Image {
    pub fn contains(&self, at: usize) -> bool {
        at >= self.base && at - self.base < self.size
    }

    /// The image's size from its own PE header (`SizeOfImage`).
    pub fn read(mem: &dyn Memory, base: usize) -> Option<Image> {
        let mut lfanew = [0u8; 4];
        if !mem.read(base + 0x3c, &mut lfanew) {
            return None;
        }
        let nt = base + u32::from_le_bytes(lfanew) as usize;
        let mut size = [0u8; 4];
        mem.read(nt + 0x50, &mut size)
            .then(|| Image {
                base,
                size: u32::from_le_bytes(size) as usize,
            })
            .filter(|i| i.size > 0)
    }
}

/// An `AnyElement` at `at`: its data and its vtable, when its words look like one (a vtable of
/// the image whose first word, the drop, is code of the image; data outside the image; the last
/// word 0).
fn element_at(mem: &dyn Memory, image: Image, at: usize) -> Option<(usize, usize)> {
    let [arena, data, vtable, zero] = [0, 8, 16, 24].map(|o| mem.word(at + o));
    let (arena, data, vtable) = (arena?, data?, vtable?);
    (zero == Some(0)
        && arena != 0
        && data >= 0x1_0000
        && !image.contains(data)
        && image.contains(vtable)
        && mem.word(vtable).is_some_and(|drop| image.contains(drop)))
    .then_some((data, vtable))
}

/// The elements kept in the `len` bytes at `at`, with their offsets.
fn elements_in(
    mem: &dyn Memory,
    image: Image,
    at: usize,
    len: usize,
) -> Vec<(usize, usize, usize)> {
    (0..len.saturating_sub(24))
        .step_by(8)
        .filter_map(|off| element_at(mem, image, at + off).map(|(d, v)| (off, d, v)))
        .collect()
}

/// The outline of the element whose data is `data` and vtable `vtable`.
pub fn outline(mem: &dyn Memory, image: Image, data: usize, vtable: usize) -> String {
    let mut nodes = 0;
    let mut out = String::new();
    walk(mem, image, data, vtable, 0, &mut nodes, &mut out);
    out
}

fn walk(
    mem: &dyn Memory,
    image: Image,
    data: usize,
    vtable: usize,
    depth: usize,
    nodes: &mut usize,
    out: &mut String,
) {
    *nodes += 1;
    out.push_str(&format!("{:#x}", vtable - image.base));
    if depth >= DEPTH {
        return;
    }
    // Children kept in the element itself, then in a buffer one of its words points at.
    let mut children: Vec<(String, usize, usize)> = elements_in(mem, image, data, SPAN)
        .into_iter()
        .map(|(off, d, v)| (format!("+{off:#x}"), d, v))
        .collect();
    for word_at in (0..SPAN).step_by(8) {
        let Some(ptr) = mem.word(data + word_at) else {
            continue;
        };
        // Not the element itself, nor a child's own data (its children are its own).
        if ptr < 0x1_0000
            || ptr % 8 != 0
            || image.contains(ptr)
            || ptr == data
            || children.iter().any(|(_, cd, _)| *cd == ptr)
        {
            continue;
        }
        for (off, d, v) in elements_in(mem, image, ptr, BUFFER) {
            if !children.iter().any(|(_, cd, _)| *cd == d) {
                children.push((format!("[+{word_at:#x}]+{off:#x}"), d, v));
            }
        }
    }
    if children.is_empty() {
        return;
    }
    out.push_str(" {");
    for (i, (place, d, v)) in children.into_iter().enumerate() {
        if *nodes >= NODES {
            out.push_str(" …");
            break;
        }
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(" {place}: "));
        walk(mem, image, d, v, depth + 1, nodes, out);
    }
    out.push_str(" }");
}

/// One probe on both of the bubble's render closures, so it logs once in all.
pub struct Shared<M: Memory + Send + Sync + 'static>(pub std::sync::Arc<BubbleProbe<M>>);

impl<M: Memory + Send + Sync + 'static> ViewHook for Shared<M> {
    fn after(&self, call: &RenderCall) {
        self.0.after(call);
    }
}

/// The probe on the bubble's render.
pub struct BubbleProbe<M: Memory + Send + Sync + 'static> {
    mem: M,
    image: Image,
    log: LogFn,
    done: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static> BubbleProbe<M> {
    pub fn new(mem: M, image: Image, log: LogFn) -> BubbleProbe<M> {
        BubbleProbe {
            mem,
            image,
            log,
            done: AtomicBool::new(false),
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for BubbleProbe<M> {
    fn after(&self, call: &RenderCall) {
        if self.done.load(Ordering::Acquire) {
            return;
        }
        let Some((data, vtable)) = element_at(&self.mem, self.image, call.out) else {
            return;
        };
        if self.done.swap(true, Ordering::AcqRel) {
            return;
        }
        (self.log)(&format!(
            "radial status probe: status bubble element (vtable RVAs; children at their offsets \
             in the element, or [word]+offset in a buffer it points at): {}",
            outline(&self.mem, self.image, data, vtable)
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Bytes(HashMap<usize, u8>);

    impl Bytes {
        fn put_word(&mut self, at: usize, w: usize) {
            for (i, b) in w.to_le_bytes().iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
        fn zeros(&mut self, at: usize, len: usize) {
            for i in 0..len {
                self.0.insert(at + i, 0);
            }
        }
        fn element(&mut self, at: usize, data: usize, vtable: usize) {
            self.put_word(at, 0x7_0000);
            self.put_word(at + 8, data);
            self.put_word(at + 16, vtable);
            self.put_word(at + 24, 0);
        }
    }

    impl Memory for Bytes {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.iter_mut().enumerate().all(|(i, b)| {
                self.0.get(&(addr + i)).is_some_and(|v| {
                    *b = *v;
                    true
                })
            })
        }
    }

    const BASE: usize = 0x1_4000_0000;
    const IMAGE: Image = Image {
        base: BASE,
        size: 0x100_0000,
    };
    const ROOT: usize = 0x20_0000;
    const KID: usize = 0x30_0000;
    const BUF: usize = 0x40_0000;
    const TAIL: usize = 0x50_0000;

    /// A root with one child in itself (at +0x40) and one in a buffer its word +0x80 points at;
    /// the first child holds a third.
    fn tree() -> Bytes {
        let mut m = Bytes::default();
        for (vt, drop) in [
            (0x10, 0x1000),
            (0x20, 0x2000),
            (0x30, 0x3000),
            (0x40, 0x4000),
        ] {
            m.put_word(BASE + 0x80_0000 + vt, BASE + drop);
        }
        for at in [ROOT, KID, BUF, TAIL] {
            m.zeros(at, SPAN);
        }
        m.element(ROOT + 0x40, KID, BASE + 0x80_0020);
        m.put_word(ROOT + 0x80, BUF);
        m.element(BUF + 0x10, TAIL, BASE + 0x80_0030);
        m.element(KID + 0x8, 0x60_0000, BASE + 0x80_0040);
        m.zeros(0x60_0000, SPAN);
        m
    }

    #[test]
    fn the_outline_names_each_element_by_its_vtable_and_place() {
        let m = tree();
        let line = outline(&m, IMAGE, ROOT, BASE + 0x80_0010);
        assert_eq!(
            line,
            "0x800010 { +0x40: 0x800020 { +0x8: 0x800040 }, [+0x80]+0x10: 0x800030 }"
        );
    }

    #[test]
    fn the_probe_logs_once_and_writes_nothing() {
        let mut m = tree();
        let out = 0x90_0000;
        m.element(out, ROOT, BASE + 0x80_0010);
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let log: LogFn = {
            let lines = lines.clone();
            Arc::new(move |l: &str| lines.lock().unwrap().push(l.to_owned()))
        };
        let before = m.0.clone();
        let probe = BubbleProbe::new(m, IMAGE, log);
        let call = RenderCall {
            view: crate::found::View::StatusBubble,
            out,
            state: 0,
            window: 0,
            cx: 0,
        };
        for _ in 0..3 {
            probe.after(&call);
        }
        assert_eq!(lines.lock().unwrap().len(), 1);
        assert!(lines.lock().unwrap()[0].contains("0x800010 {"));
        assert_eq!(probe.mem.0, before);
    }

    #[test]
    fn what_is_not_an_element_is_left_out() {
        let mut m = Bytes::default();
        m.zeros(ROOT, SPAN);
        // A vtable outside the image, and one whose drop is not code of the image.
        m.element(ROOT, KID, 0x1234_5678);
        m.put_word(BASE + 0x80_0050, 0x99);
        m.element(ROOT + 0x40, KID, BASE + 0x80_0050);
        assert!(elements_in(&m, IMAGE, ROOT, SPAN).is_empty());
    }
}
