# 2.3.12 modals: what PhoeCord does and why (Nanda; static, 2026-12-03)

Phoenix 0.1.0.2208. Builds on `modal-stack-2026-11-27.md` (the `Layers` entity) and `live-probes-2026-11-27.md` (UI pass: `LayerHost` render `0x510c406`, frame 0x1468; `OverlayLayer` render `0x5126973`, 0x1cc). Nothing here was run on Phoenix.

## Decision

A plugin modal is **drawn by PhoeCord** over the output of `LayerHost`'s render (the view-render wrap of 2.3.10, `Builders::cover`), and is **not pushed onto `Layers`**. Reasons, all from the 2026-11-27 note:

1. A push (`0x8e39b60` / `0x8e22a70`, core `0x8e353e0`) takes a layer spec of 0x90 bytes whose fields are only partly known (`+0x88` placement, `+0xa8` key, flags at `+0x1c5..+0x1c7` one of which is "blocking"; which one is not confirmed).
2. A `ModalBody` is created at render by `cx.new` from the layer's own view; a body of PhoeCord's would need a view type with PhoeCord's own `render`, which is the hand-built-element problem 2.4.9's image work ran into (it faults in `paint`, outside the breaker).
3. Escape and the click outside are handled by the layer stack for its own entries; a PhoeCord layer in the stack would get them for free, but only with 1 and 2 solved.

What PhoeCord's own draw needs is all located and in use elsewhere: the element builders, the style fields, the click listener, the text field and the next-frame request. The `Layers` notes stay the way to a later switch.

## Callers of the push and dismiss wrappers (static, `tools/bin.py`, direct `call rel32` only)

| Function | Callers | Containing functions (RVA) |
|---|---|---|
| `0x8e39b60` push (key, spec, rect) | 13 | `0xebe0e`, `0x10a9aba`, `0x129d2cb`, `0x3b56d8b`, `0x3b56f24`, `0x3b570bd`, `0x3b5725f`, `0x584385c`, `0x5843e23`, `0x59a510d`, `0x59a56ee`, `0x816f518`, `0x8deeab0` |
| `0x8e22a70` push (bool wrapper) | 83 | 80 distinct functions, in runs of 5 to 10 at `0xd51163..`, `0x19a3e5f..`, `0x2ca715e..`, `0x35d750e..`, `0x9e1a459..` and others: generated per-surface code, the tooltips and popovers among them |
| `0x8e387a0` dismiss (key, remove) | 6 | `0x8dee800`, `0x8e37730`, `0x8e37750`, `0x8e382c0`, `0x8e38760`, `0x8e395c0` |
| `0x8e395c0` close-top helper | 4 | `0x53c9a00`, `0x5440960`, `0x8dee9b0`, `0x93e7080` |

The type names of `MaskedLinkDialog`, `ShellModals` and `LayerHost` are not referenced from code by a direct `lea` (the cache's reference table has no hit on the strings or on the pointer to them), so the callers above could not be tied to a named modal statically. That is the one thing a live probe settles.

## What is still open (only for a switch to the real `Layers`)

1. Which of the two push wrappers the client's own modals (masked-link dialog, leave-server and delete-message confirms) take, and which flag byte of the layer entry (`+0x1c5..+0x1c7`) makes a layer blocking, with Escape and click-outside.
2. How a body view of PhoeCord's own could be handed to `Layers`.

Probe for 1, if wanted (the same as in the 2026-11-27 note, shortened): through `--also-inject`, logged in, int3 on `0x8e39b60`, `0x8e22a70`, `0x8e387a0`; per hit log `rcx`, `rdx`, `r8`, `r9`, `[rsp+0x28]`, the return address (RVA), the 24 bytes at the key pointer and the first 0x90 bytes of the spec; then open the masked-link dialog (click an external link), press Escape; open "leave server", press Escape; open it again and click the scrim; open a server's context menu and click outside. The return RVAs say which caller (and so which wrapper) each modal takes, and the spec bytes that differ between the modal and the menu are the flag.

## What the code does (public repo, 2.3.12 PR)

- `hooks/modal.rs`: the hook on `View::LayerHost` (`layer_host_render`, matvee's locator). After the render: `Builders::cover` (a new absolutely placed `div` as large as its parent, with the layer host's own element and the cover as its two children) holding a scrim (black, 70 %, `blocks_hits`, a click listener = outside) and the panel (`blocks_hits`, so a click in it is not a click on the scrim).
- Escape: `GetAsyncKeyState(VK_ESCAPE)` once per render of the layer host, only while a window of this process has the focus; a new press closes the top modal. The host is asked for another frame after each draw while a modal is open (`frame_schedule`, ken's 2.4.9 RE) so the key is seen with no other input. Without the frame functions Escape waits for the next render.
- Unchecked on Phoenix (2.5.1): the render's output is an `AnyElement` of four words (checked at run time, a refusal is logged once); that the cover paints over the client's layers; that `blocks_hits` on the panel keeps its clicks from the scrim; that a field's text follows keystrokes.

**Live (ken, 2026-12-03):** `LayerHost`'s render runs only while a client layer (user settings) is open on 0.1.0.2208; modals are drawn on `DiscordApp`'s content (`out+0x40`) instead. See `ken-live-2.3.12-2.3.21-root-view-2026-12-03.md`.
