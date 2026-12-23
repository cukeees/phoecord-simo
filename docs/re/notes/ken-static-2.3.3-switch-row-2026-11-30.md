# 2.3.3: the switch row as an element, its click and a plain label (static, 2026-11-30)

Phoenix 0.1.0.2208, `Discord.exe` read from disk only (Ghidra 12.2 headless on single functions, capstone); the client was not run. Closes the "further steps not read yet" of `ken-static-2.3.3-mana-abi-2026-11-29.md` and `re-2-3-10-render-abi-2026-11-29.md`. Done for Nanda's session that finished 2.3.3 (owner's call). RVAs, image base `0x140000000`.

## The chain

| RVA | What | ABI |
|---|---|---|
| `0x8b8d766` | switch row builder | `(out: *mut Row, id_ptr, id_len, checked: bool in r9b) -> out` |
| `0x852f9f0` | label setter | `(out: *mut [u8; 0x1d8], row: *mut Row, label: *mut SharedString) -> out` |
| `0x8595680` | `<SwitchRow as IntoElement>::into_any_element` | `(out: *mut AnyElement, row: *mut Row) -> out` |

- **Row** is `0x248` bytes (`0x8595680` copies `0x248`). The builder writes up to `+0x243`: `ElementId` at `+0x1d8` (`2` = name; its `SharedString` at `+0x1e0` in the static form `0x18`, ptr `+0x1e8`, len `+0x1f0`, from `rdx`/`r8`, so the id is any `&'static str`), `on_change` at `+0x230` (zeroed), `checked` at `+0x240`, `u16` 0 at `+0x241`, `2` at `+0x243`.
- **Label setter** takes a plain 24-byte `SharedString` (the earlier note's i18n lookup `0x89b0190` only produces one). It drops the old one at row `+0x98` if its tag is above `0x18` (heap), moves the new one there, empties an optional element at `+0x18`, and copies the row's first `0x1d8` bytes to `out`. Page 16 copies those back over the row; the rest of the row stays. So no i18n key is needed.
- **Description** (`0x8563f60`, row `+0xb0`) takes a rich i18n value (parts of `0x38` bytes, from `0x89b19f0`). Not used: PhoeCord writes descriptions as text elements.
- **Element:** page 16 goes `0x15c1f1` → `0x8ced38f(out, div, row)` = `Div::child::<SwitchRow>`, which calls `0x8595680(&any, row, location)` (it uses only `rcx`, `rdx`) and pushes the result with `0x842a740`. So `0x8595680` is the whole conversion; its component wrapper is `0xb52a5a0`, type name 0x19 bytes. 47 direct call sites.

## The click

`0x13e864(out, row, a, b)` is the `on_change` setter page 16 uses: it allocates a `0x20` byte `RcBox` (`strong = 1, weak = 1, a, b`) with the client's `__rust_alloc`, drops the old value at `+0x230` and writes `(box, vtable 0x132ea908)` to `+0x230`/`+0x238`, then copies `0x248` bytes to `out`. Siblings with other vtables sit in `0x8b8d97f..0x8b8de20`.

Vtable `0x132ea908`: `drop_in_place = 0`, `size = 0x10`, `align = 8`, `call_once = 0x1707f0`, `call_mut = call = 0x16b420`.

`0x16b420` (`call`): `r8 = [rcx]`, `r9 = [rcx+8]` (the closure's two words), the incoming `r9` goes on the stack, `edx` passes through, into the listener trampoline `0x5c29ac3`, which keeps `dl` as the new value (`mov r14d, edx`, stored as a byte in the event for setting `0x10`) and uses the incoming `r9` as the app context. So `call(data = &box.data, dl = new bool, r8 = &mut Window, r9 = &mut App)`, the order of GPUI's `Fn(bool, &mut Window, &mut App)`.

**PhoeCord's own callback:** a box of its own memory, `{ strong = 1 << 60, weak = 1, key }`, and its own vtable (`drop 0, size 8, align 8`, all three methods one function). The client's `Rc` counting never reaches 0, so it never drops or frees it; no client allocator needed.

## Signatures (in `locators/settings_page.rs`, each unique on 0.1.0.2208, `phoecord check`)

Masked AOB of each function's start: `switch_row` (stack size and slots masked; the `ElementId` tag `02` and `SharedString` tag `18` fixed), `switch_label` (through the heap-tag test of `+0x98`), `switch_into_any` (stack slots and rel32 masked; the `0x248` copy and the `0x19` name length fixed).

## Open, for the live run (2.5.1)

- Whether the click alone redraws the page (expected: GPUI calls `window.refresh()` on mouse up), and that `dl` is the new state.
- Layout and scrolling: no style setters are read, so a long plugin list on page 16 may not scroll.
- The row's description, indentation and text style.
