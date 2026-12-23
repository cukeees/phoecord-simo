# Style fields and group hover on a Div (2.3.4; static, 2026-11-30)

Phoenix 0.1.0.2208, `Discord.exe` read from disk (Ghidra 12.2 headless `-noanalysis`, capstone). The client was not run. RVAs below (image base `0x140000000`). Builds on `re-2-3-10-render-abi-2026-11-29.md`.

## The `Div` handle and its arena data

`div()` (`0x8457500`) writes a `0x88`-byte handle: `+0` an arena-validity pointer, `+8` the arena data (`0x4e8` bytes: `Interactivity` first). Data is initialised by `0x845f6a0`.

| RVA | What | ABI |
|---|---|---|
| `0x845bb80` | `&mut Interactivity` of a `Div` (checks the arena, panics "…ArenaRef after its Arena was cleared") | `(div: *mut Div) -> *mut u8` = `[div+8]` |
| `0x845b430` | `Styled::style(&mut Div)`: the base `StyleRefinement` (780 callers) | `(div) -> *mut StyleRefinement` = `[[div+8]+0x410]` |
| `0x9831ff0` | `StyleRefinement::default()` | `(out: *mut [u8; 0x280])` |
| `0x456d100` | `__rust_alloc` (the existing `rust_alloc` signature) | `(size, align)` |

`StyleRefinement` is `0x280` bytes, align 8: `0x845f6a0` allocates exactly that (`mov ecx,0x280; mov edx,8`), fills it with `0x9831ff0` and boxes it at data `+0x410`.

## Interactivity fields (offsets in the arena data)

| Offset | Field | Evidence |
|---|---|---|
| `0x3b8` | `group: Option<SharedString>` (24 bytes, byte 0 `0xff` = `None`) | setter `0x85fdc90` (`.group(&SharedString)`, `lea rcx,[rax+0x3b8]`); `Interactivity::paint` `0x8ae1de0` reads it, calls `GroupHitboxes::push` `0x8455f90` before the children and pops (`0x6449030`) after |
| `0x3d0` | `group_hover_style: Option<GroupStyle>` = `{ group: SharedString, style: Box<StyleRefinement> }` (32 bytes, box at `0x3e8`) | setter `0x8c78ac0` (builds the refinement, boxes `0x280` bytes with `0x456d100`, stores 32 bytes; drops an old one when byte 0 is not `0xff`); paint `0x844b2a0` passes `data+0x3d0` to `GroupHitboxes::get` `0x8455e20` and then registers the hover mouse listener |
| `0x3f0` | `group_active_style` (same shape) | `0x844b2a0` also passes `data+0x3f0` to `0x8455e20`; setter `0x85fd2c0` writes the box at `0x408` |
| `0x410` | `base_style: Box<StyleRefinement>` | `0x845b430` |
| `0x460` | `hover_style: Option<Box<StyleRefinement>>` | setters `0x85fddb0`, `0x8c79010`; `0x844b2a0` registers the hover listener when it or `base.mouse_cursor` (`style+0x27d`) is set |
| `0x4b0` | tooltip builder (`Rc<dyn Fn…>`, two words); not used: it must return an `AnyView` | `0x844b2a0` |

`GroupHitboxes::get` keys by the string, a stack per name: nested/repeated groups of one name work.

## StyleRefinement fields

Option tags are at the field's offset. From the style-to-CSS function `0xa8ee8e0` (reads the fields, names each CSS property), from `Div` setters, and from `0x9831ff0`'s defaults.

| Offset | Field | Set | `None` in default |
|---|---|---|---|
| `0x40` | `text.strikethrough: Option<StrikethroughStyle>`: tag u32 0 = `Some`, colour `None`; 1 = `Some`, colour at `+4`; 2 = `None`; `thickness: f32` at `+0x14` (`0x54`) | `line_through` (`0x8f1e620`, twin `0x39a253`): `and dword [rax+0x40],0; mov dword [rax+0x54],1.0f32` | 2 |
| `0xb0` | `text.underline` (same layout, `wavy` at `0xc8`) | `0x8f1ef32` | 2 |
| `0x88` | `text.color: Option<Hsla>`: tag 1, four f32 from `0x8c` | many | 0 |
| `0x100` | `opacity: Option<f32>`: tag 1, value `0x104` | `.opacity()` call sites (`mov dword [rax+0x100],1; movss [rax+0x104]`) | 0 |
| `0x272` | visibility: 0 visible, 1 hidden | CSS function | `0xff`/2 |
| `0x277` | display: 0 block, 1 flex, 2 grid, 3 none (`0x84600f0` is `.flex()`) | | |
| `0x278` | `0x8460490` / its twin set 1 / 0 (flex direction) | | |
| `0x27d` | mouse cursor | | `0xff` |

Correction to `ken-static-2.3.3-mana-abi-2026-11-29.md`: `0x84600f0`/`0x8460490` are not cosmetic bits on an `ArenaRef`; they are `Styled` setters on `Div` (`(out, div)`, writing the base style, then moving the `0x88`-byte handle to `out`).

## Hover

Paint-time only: `hover` / `group_hover` refinements are applied when the hitbox is hovered, not at layout, so they can change colour or opacity, not whether space is taken (`display` would not work). A `group_hover` child with `opacity: 0` in its base style and `opacity: 1` in the group style is therefore invisible but keeps its room. A group on a parent gives the parent a hitbox; the group-hover listener works without an element id (element state is optional in `0x844b2a0`).

## What PhoeCord uses (2.3.4)

On a fresh `Div` from `div()`: write the 24-byte static `SharedString` at data `+0x3b8` (group); on a second one, `{string, box}` at `+0x3d0` with the box = `__rust_alloc(0x280, 8)` filled by `0x9831ff0` plus opacity `Some(1.0)`, and base opacity `Some(0.0)` through `0x845b430`; strike-through and dimming through `0x845b430`. The client drops the box with its own allocator when the element goes. PhoeCord checks the fresh `Div`'s tags (`None` as above) before it writes anything.

Signatures (public repo, masked): `element_style` = `0x845b430` on its own body; `element_group` = setter `0x85fdc90`, `rip` to `0x845bb80`; `element_style_default` = the call in `0x845f6a0`, `rip` to `0x9831ff0`. The `0x3d0` layout and the strike-through offsets have no unique signature (each has a twin); the runtime check of the fresh `Div` stands in.

## Not settled / live (2.5.1)

- Whether the message's rich text takes the inherited `strikethrough` (text runs built from `window.text_style()` keep it; a run builder that sets `strikethrough: None` outright would drop it). The dimming (opacity) applies to the whole subtree either way.
- Layout of the added lines, group hover on a real row, no crash.
- Mana's tooltip was not read (the "(edited)" label's tooltip was not found in `0x101b6ea0`, a system-row/sticker path).
