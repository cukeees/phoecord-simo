# 2.4.12 safe image element — static pass (ken, 2026-12-03, Phoenix 0.1.0.2208)

Goal (plan 2.4.12): a non-generic client function that builds an image element from a URL, or a field-by-field copy of a live one. Static only; nothing run.

## The avatar chain (from the 2.4.9 live probe vtables)

| element vtable | size (Drawable) | element `E` | boxed by (`AnyElement::new::<E>`) | built in |
|---|---|---|---|---|
| 0x16726810 | 0x68 | 0x30 bytes: `Rc` entity + 0x20 bytes + 1 word | 0x9e958a0 (1 caller) | 0x63128d0, reached only via jmp thunk 0x85874b0 (no direct refs: called through a closure/vtable table) — an **AnyView over an entity** (Rc refcount++ on `param_2`, then box) |
| 0x16726350 | 0x80 | 0x48 bytes: `Rc` + 2 words + fresh `Rc` (alloc 0x50, counts 1/1, field 2) + 0x20 bytes + 1 word | 0x9e921c0 (1 caller) | 0x624f720, called from 0x49b09a0 (a view render, 0xc0-byte state) |
| 0x1643aa80 | 0x108 | 0x88 bytes: `Rc`-or-`Box<[u8;0x4e8]>` + 3 × `Option<Box<dyn Fn>>` + one more field (drop 0x8b4b410); drop glue 0x8423ca0 | **0x841da20 (non-generic, 320 call sites / 214 functions)** | many |

Element vtable layout seen: `[drop, size, align, f3, f4, f5, f6, f7]`; for 0x16726810/0x16726350 `f3` returns `self+0x38`, for 0x1643aa80 `self+0x80` (element-in-Drawable accessors, not layout).

## Type names (rdata) and their users

- `mana_gpui::components::avatar::Avatar` (0x164f6160): 0x8c4c0a0, 0x8c4c220, 0x9ef1290 → **Avatar is a View (entity)**, consistent with 0x16726810 being an AnyView.
- `mana_gpui::media::live::LiveImage` (0x15ba5088): 0x6216e70 = `cx.new::<LiveImage>(..)` (TypeId compare on the input, then the entity-create call 0x8784dd0 with the type name, len 0x21). No direct calls, no pointers, no jmp thunk found → called through a closure table.
- `mana_gpui::media::live::LiveImageElement` (0x164f6f08): 0x8c538f0, 0x8c53a70, 0x9f0fad0. 0x9f0fad0 reads the element state at +0x558..+0x5e8 (Interactivity-sized struct) — **not hand-buildable**.
- `mana_gpui::media::layout_image::ImageElement` (0x163b387f / 0x164f6e88): 0x83747f0; 0x8c534b0, 0x8c53630, 0x9f0e960 (the last called from 0x9f40010 and 0x8c367a0).
- `gpui::elements::img::ImgState` is present; `Img` itself is generic-constructed and inlined (as known).

## Conclusion so far

- No plain `fn(url) -> AnyElement` found. The client draws pictures through **entities** (`Avatar`, `LiveImage`) wrapped as an AnyView (0x63128d0 pattern), not through a bare element.
- Most promising path: create an `Entity<LiveImage>` with the client's own 0x6216e70 and wrap it the way 0x63128d0 wraps the avatar entity. Blocker: the layout of 0x6216e70's input (`param_2`: a TypeId-tagged value + source fields at +0x20/+0x28/+0x30) — no static caller.
- Next: a **live probe** — pass-through detours on 0x6216e70, 0x63128d0 and 0x624f720 logging args + return addresses while a DM with avatars and a custom emoji is open; that gives the callers (through the closure tables) and a live input to compare field by field.

## Live (2026-12-03 evening, ken's sandbox, Phoenix 0.1.0.2208) — SOLVED

Probes (local branch `re/2412-image-probe`, never pushed): pass-through detours with args, nearby https strings and stack.

- In a DM, `0x624f720` and `0x63128d0` are both called from `0x49b09a0` (a view render, 9 calls); `0x63128d0` wraps the **AnyElement** `0x624f720` returned (vt 0x16726350), not an entity. `0x6216e70` (LiveImage) never fired. Dead end for 2.4.12.
- Found statically from the `layout_image::ImageElement` Drawable vtables (0x16725c50 size 0x650, twin 0x164f0fa0): `AnyElement::new` 0x9e8cef0 ← **`into_any_element` 0x83747f0** (192 call sites), and tiny client helpers (0xeb67b0, 0x25bab0, 0xebe380, …) that build a picture in 3–4 calls:
  1. **`0x8e9a4fd(ptr, len) -> Rc<ImageSource>`** (rax): `SharedString::from(&str)` (0x8e58660 → 0x8511201: an `Arc<str>` copy, tag byte 0x19) then tag 6, then `Rc::new` 0x831e4b0 (RcBox 0x80: counts, `[6, ss_tag, arc_ptr, len]`, -2, …, `0x3f000000_3f000000`, set bytes at +0x72, +0x76..0x78, +0x7c..0x7e). Twin copy at 0x4a6d12d (same bytes). Siblings: 0x8e9a4a2 (from `String`, 436 callers), 0x8e9a4d0 (from a `SharedString`), 0x8e9a474.
  2. **`0x9c0e680(out[0x320], src, id_ptr, id_len)`** = `layout_image(src, id)`: `StyleRefinement::default()` (0x9831ff0 — the same function as signature `element_layout`) copied to +0, id `ElementId::Name(&'static str)` (tag 2 at +0x2b8, SharedString tag 0x18 at +0x2c0, ptr +0x2c8, len +0x2d0), source at **+0x2e0**, zeroed +0x280/+0x290/+0x2a0/+0x2b0/+0x2e8..+0x300, -1 at +0x308, 0 at +0x31c.
  3. `0x9c17bba` = `size_full()` (writes `RELATIVE 1.0` at style +0x1e8/+0x1f0); `0x8f1fc61(out, in, f32)` = `aspect_ratio` (+0xe8 = 1, +0xec = ratio).
  4. **`0x83747f0(out, image)`** = `into_any_element` (memcpy 0x320, then AnyElement::new with vt 0x16725c50).
  - `0x831e8d0(src, u8)` sets a flag at value+0x6d (rc+0x7d) on an existing source (a builder setter; the Shop's featured art sets 1).
- Live source dump (Shop "featured-art"): rc = `[1, 1, 6, 0x19, arc, 0x76, -2, …, 0x3f0000003f000000, …]`, URL `https://cdn.discordapp.com/media/v1/collectibles-shop/<64 hex>` at arc+0x10.

### Field-by-field comparison (the 2.4.12 "done when")

Probe: on each client call of `0x9c0e680` (Shop page, 4 calls, 2 URLs), build PhoeCord's own with `hooks::image` (same URL, id `phoecord-image`) and compare right after the constructor. Defined bytes = what `StyleRefinement::default` writes (run into a 0x00 and a 0xff buffer) + what the constructor writes itself (list above): 318 bytes.

- **Element:** 307/318 equal; the 11 others are all in +0x61..+0x77, the payload of an `Option` whose tag at +0x60 is `0xff` (None) — stack garbage the default copies from its own frame (it differs between the client's and ours, and between our own runs through the constructor vs direct). Id: tags equal (2 / 0x18), text differs by design (`featured-art` vs `phoecord-image`).
- **Source:** every field `Rc::new` writes is equal, the URL string equal; one difference: rc+0x7d = 1 on the client's (the `0x831e8d0(src, 1)` setter its caller applies), 0 on ours (the default).
- **into_any_element:** both give element vtable rva **0x16725c50**; `Images::image(url, 48×48 px)` end to end: `sized = true`, same vtable. 12 scratch elements went to the frame arena and were dropped with it; the client kept running (Shop drawn as without the probe).
- Logs (local): `~/phoecord-run/emoji/loader-img-run5-compare.log` (+ run1–4).

Public side (feat/2-4-12-image-element): signatures `element_image` (the whole constructor, +0x2e0 and 0x280 unmasked), `element_image_source` (rip from the call right before a constructor call; the function has a twin), `element_image_into_any` (0x320 unmasked); the locator also checks the constructor's call of the default (+0x4b) leads to `element_layout`. `phoecord check`: 90/90 on 0.1.0.2208.
