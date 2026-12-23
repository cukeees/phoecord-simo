# 2.3.12 modals: the `Layers` stack (RE, 2026-11-27, static, Phoenix not run)

Build 0.1.0.2208, RVAs (image base not added). Tools: `tools/bin.py`, `tools/x86.py`, headless Ghidra through `tools/gh.sh` (private project copy). Decompiles in `decompiled/` (names are RVAs): `8e353e0` push, `8e0f570` dismiss closure, `8e0f0f0` and `8e10f20` push closures, `8e39b60` and `8e22a70` push wrappers, `8e387a0` dismiss wrapper, `8e37470` body lookup, `8e11940` read helper. Confidence: **B** = read in the decompile and the disassembly agree; **C** = inferred from shape, not confirmed live.

## What the rest of the notes call "the dispatcher"

`0x8784dd0` is GPUI's entity-update trampoline: `(cx, handle, &str type_name, closure data, closure vtable)`. Every method on the `Layers` entity is a Rust closure passed through it, so each method is one `{drop=0,size=0x18,align=8,fn0=thunk,fn1=body}` vtable record. The `Layers` records are one contiguous family at `0x16520e08`..`0x16521158`, 20 records, 0x28 bytes apart; `fn1` is the closure body. Each closure first compares the entity's `TypeId` (128 bits, the constant at `0x154c62f0`, bytes `bd 57 ee 87 2d 6a ae d3 21 7a 0b 75 8e c6 60 ec`) and panics on a mismatch. That `TypeId` is the stable way to recognise a `Layers` entity.

The "NEW Layers" lines in `uiprobe*` logs are therefore **not** entity creations: the probe keyed on (type, site, closure vtable), so each line is a distinct `Layers` method seen for the first time (the ten sites around `0x93ef6bb` are `gpui_base::root::Root`'s helpers, the `0x8e…` ones the app's own).

## The `Layers` entity layout (B unless marked)

| Offset | Content |
|---|---|
| `+0x10 / +0x18 / +0x20` | `Vec<Entry>`: capacity, pointer, **length**. Entry stride **0x1d0**. The last element is the top of the stack (readers walk from the end). |
| `+0x28 / +0x30 / +0x38` | a second `Vec` of 0x48-byte records, one pushed per dismissal (`0x8e0f570`): the "closing" queue (C). |
| `+0xf8` | `Option<Arc<…>>`, its count at `+0x10` bumped on a dismissal (C). |
| `+0x118` | handle of the `AnnouncementLog` entity (a sibling type in the same module) (B, from `0x8e33480`). |
| `+0x140` | `u64` push counter, incremented on every push (B). |
| `+0x148` | `Option<Arc<…>>` read by `push` after the insert (C). |
| `+0x178 / +0x180` | `Option<Arc<dyn …>>` (`0x8e4c850`) (C). |

Entry (0x1d0 bytes), only the fields seen used:

| Offset | Content |
|---|---|
| `+0x88..+0xa0` | `Option<anchor/placement>` (tag byte at `+0xa0`, `2` = none) (C). |
| `+0xa8` | the layer's **key**, 24 bytes (three words; first byte a tag, `<= 0x18` inline, otherwise an `Arc`). Compared with `0x9135f70` / `0x9135d60`. A key is how push, dismiss and lookups name a layer (B). |
| `+0xe8` | `EntityId` (`u32 index`, `u32 generation`) of the layer's **body** entity, `0` = none. Modals have one: `0x8e37470` takes the entry whose key matches and which is not closed, resolves this id through the entity map (`0x876ffb0(app+0x28, idx, gen)`), checks the `TypeId` of `ModalBody` (`0e f7 03 56 44 e1 d7 59 ee 49 b8 a3 c5 76 26 33`) and returns the body's fields (`+0x20..+0x30`). Called from six places in feature crates (B). |
| `+0x118` | sequence stamp from a global atomic counter (`.data` pointer at `0x157e7df88`), refreshed for the entries above a freshly inserted modal (B). |
| `+0x1bc` | `u8`: `1` = the layer is closed (every reader skips such entries) (B). |
| `+0x1c5`, `+0x1c6`, `+0x1c7` | `u8` flags (a modal-like "blocking/focus-trapping" flag is one of them; which one is not confirmed) (C). |

`ModalBody` and `ModalFrame`/`ScrimFrame` are views, `AnnouncementLog` an entity; `ModalBody` itself is created lazily **at render** (stack in `uiprobe2-analysis.txt`: `0x8c05040`, the `cx.new` wrapper, called from the render function `0xb017e80`, a 0x345b-byte layout function), not by the push. So a push alone does not make the body; the layer's view does, when it first renders.

## Push (open a layer)

- **Core**: `0x8e353e0` = `Layers::insert(&mut self, key *[3 words], is_modal-ish flag byte, rect, spec 0xb8?, …, cx)` (10 args). It: looks for an existing entry with the same key (and reuses that entry's placement `+0x88` when found), pushes through `0x8e353e0`'s `Vec` helper at `Layers+0x10` (`0x892fbc0`), `+0x140 += 1`, builds the 0x1d0 entry (copies the spec, anchor rect of 32 bytes, flags), inserts it **at the position after the top non-closed, blocking entry** (the `memmove` of `(len - pos) * 0x1d0` at `0x8e35d98`), sets the sequence stamps. Two callers, both are closures (below).
- **Closures that call it**: `fn1 = 0x8e0f0f0` (record `0x16520f00`, thunk `0x8e16f20`) and `fn1 = 0x8e10f20` (record `0x16521090`, thunk `0x8e17250`). Both take the layer spec by value in the closure's boxed payload (`0xec`/`0xd4` bytes after a `2` "taken" sentinel).
- **Public wrappers (what feature code calls)**:
  - `0x8e39b60`: `(&Entity<Layers> handle, &Key key [24 B], &Spec [0x90 B], &Rect [32 B], cx)`. 13 callers. Upgrades the handle; if the handle is the entity currently being updated (the thread-local at TLS `+0x1868/+0x186c` holds `{idx,gen}`) it runs the push inline, else it builds the 0xc8-byte payload and dispatches record `0x16521090`.
  - `0x8e22a70`: `(&bool, bool, &Handle, …, cx)`, 83 callers, dispatches record `0x16520f00`. By its shape the common "show this layer" call; the 83 callers are tooltips, popovers, dropdowns **and** modals. **Which of the two wrappers the client's modals use is not decided statically** (needs the live probe below).

## Pop (close a layer)

- **Core closure**: `fn1 = 0x8e0f570` (record `0x16520f28`, thunk `0x8e16f30`): `(&mut Layers, key *[3 words], remove: bool)`: finds the first entry with that key whose `+0x1bc != 1`, calls `0x8e24020` (starts the close; pushes a 0x48-byte record into the `+0x28` queue and bumps the `Arc` at `+0xf8`), and if `remove == 1` also removes the entry now (`memmove` of `(len - idx - 1) * 0x1d0`, then drops its 0x1c8-byte tail with `0x8945080`). Returns whether a layer was found (`bool` into the update's result slot).
- **Public wrapper**: `0x8e387a0` `(&Entity<Layers>, &Key, cx, bool remove, …) -> bool`, 6 callers (`0x8dee800`, `0x8e37730`, `0x8e37750`, `0x8e382c0`, `0x8e38760`, `0x8e395c0`); `0x8e395c0` (4 callers) is a "close the topmost/all" helper over it.
- Other methods in the family (names by shape, C): `0x8e3a740` (`0x8e11330`, 0x1d0 and key compare): a by-key query (is-open/get); `0x8e385b0`/`0x8e37b90`/`0x8e38f90`/`0x8e39450` (28-36 callers each): read-only "any layer / any modal open" style queries over the Vec; `0x8e4c850`: "is there a blocking layer": scans for `(+0x1bc == 0 && +0x1c7 == 1)`.

## How to reach `Layers` from the app

- There is **no global**: no `.data`/TLS holder of a `Layers` handle was found; every access goes through an `Entity<Layers>` handle that callers hold (the wrappers take it as arg 1). The handle is a 32-byte value (`{EntityId idx,gen, Arc ptr, …}`) that `0x8788c10` upgrades.
- `Layers` entities look per window: `gpui_base::root::Root` (`0x93da760` is its update helper, closure `0x93ec670`) is created together with `Layers` helpers (C: that `Root` holds the handle, and that `ShellModals`/`OverlayLayer`/`LayerHost` use it, are **not** confirmed; whether the app has one `Layers` or several is open: the probe logs the handle). `Root`'s helpers `0x93ef660`, `0x93ef6e0`, `0x93ef760` (`Layers::new`-shaped, returns the new handle) and `0x93fc9a0`, `0x93fca90` are `Layers` update closures keyed on that field.
- **How to get the handle in a hook**: detour the wrapper `0x8e39b60` (open) or `0x8e387a0` (close) and keep arg 1 the first time it fires (the same pattern as capturing `cx`), or filter the dispatcher `0x8784dd0` on the `Layers` type-name pointer and keep arg 2. Entities are only valid on the UI thread. Resolving it without a hook needs the entity map (`cx + 0x28`, lookup `0x876ffb0`) plus the `TypeId` scan; that works, but the entity's own id is unknown until seen once.

## The client's own modals (`ShellModals`)

`ui::view_tree::modals::ShellModals` (two vtable instances, `0x1376e8c0` and `0x16efaf08`) is a **message-driven** view, not the stack: closure `0x3363120` builds `Msg { tag: 0x8000000000000004, byte }` and calls its handler `0x3371d21` (3 callers: `0x33631b0`, `0xdeb6dd3`, `0xdeb6f03`), which jump-tables on 20 message variants (table `0x1377138c`). That it opens layers through the push wrappers is the expectation (C), not read. So a client modal is probably "a message to `ShellModals` → a `Layers` push" and closing a dismiss by key (C). `ShellModals`' own message names were not recovered.

## What is **not** known (needs the owner, live)

1. Which wrapper (`0x8e39b60` or `0x8e22a70`) the client's modals use, and the spec's field that makes a layer a **modal** (blocking scrim, Escape, click-outside).
2. The key's type and how the client derives one for a given modal.
3. How a plugin supplies a body: a `ModalBody` is a view created when the layer renders; making one from outside means constructing a view with our own render function (the generic view-render wrap of 2.3.4 is the same problem).
4. The handle's exact 32-byte layout.

### Probe request (Nanda)

Phoenix running through `--also-inject` as in the earlier UI passes, logged in. One session, with these detours (a probe, not for the loader): int3 on `0x8e39b60`, `0x8e22a70`, `0x8e387a0`, `0x8e353e0`, `0x8e0f570`, logging per hit: arg registers (`rcx`, `rdx`, `r8`, `r9`, `[rsp+0x28]`), the 24 bytes `*key` when it is a pointer argument, the first 0x90 bytes of the spec, the return address (RVA) and the `Layers+0x20` length before and after. Then, in this order, with a pause between: open the user settings, press Escape; open a server's context menu and dismiss it with a click outside; open the "leave server" / delete-message confirm dialog and press Escape, then open it again and click the scrim; open the masked-link dialog (click an external link). The log tells which wrapper each of these goes through, the key shapes, the `modal` flag in the spec and the entry length changes (push +1, pop -1).
