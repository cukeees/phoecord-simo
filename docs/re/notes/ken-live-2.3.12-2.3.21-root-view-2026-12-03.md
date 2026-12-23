# 2.3.12 modals / 2.3.21 toasts — live run (ken, 2026-12-03, Phoenix 0.1.0.2208)

Found during 2.4.10's live run (ken's sandbox, in-process launch). Public fixes: phoecord #279 (toasts), #278 (modals, stacked on #279).

## `LayerHost`'s render: only while a client layer is open

- Signature `layer_host_render` matches once, at rva `0x510c406` (the `LayerHost` render of `live-probes-2026-11-27.md`); the view-render wrap installs on it.
- Per-view call counters (first run): `LayerHost` = **0** calls over several minutes with no layer open, and still 0 with the "Create Your Server" dialog, context menus and hovers. **Correction (view sweep, same evening):** it does render — 141 calls — but only once the user settings layer was opened (`out` is an element there). So it is not a place to draw a plugin modal: with no client layer open it is never rendered, and nothing shows. "Create Your Server" evidently is not one of its layers.
- 2.3.12 as merged (#273) therefore never drew a plugin modal. `layer_host_render` stays in `phoenix.toml` (locator only, nothing hooks it after #278).

## `DiscordApp`'s render output

Dump of `out` after `App`'s render (out == ret):

```
+0x00  arena?  data?  0  (word 3 non-zero)   <- not an AnyElement (2.3.21 refused it: NotAnElement)
+0x40  [arena, data, vtable 0x1643aa80, 0]   <- the window's content element (live child)
+0x60  [arena, data, vtable 0x1643a980, 0]   <- stale: writing a cover here draws nothing
+0x80  1                                      <- looks like the inline SmallVec's len
```

- `+0x40` is the one to wrap: a cover / overlay there is painted over the whole window (same offset as `MemberRowView`'s element in 2.4.9 — a pattern: check `out+0x40` when a view's `out` is "not an element").
- `+0x60` takes a cover without error and shows nothing: do not trust "Ok" from a write into the second slot.

## The wrapper needs a flex-column root

Putting the content in a new plain `div` (`Builders::cover` / `overlay` with `fill` = 100 % × 100 %) leaves the content ~40 px shorter (black band at the bottom) while the wrapper is there. The content is made to fill a flex column; setting the new root's `display = flex` (style +0x277 = 1) and `flex-direction = column` (+0x278 = 1) keeps its layout exactly. Public: `Builders::overlay_column`, `Styling::fill_column`, and `cover`'s root.

## Redraw from a plugin's thread

- A plugin opens a modal on its own thread; `App::notify` is UI-thread only, so nothing redraws. Fix (public, #278): the open raises a flag; a click on the UI thread starts a poll on the window's next-frame list (`frame_schedule`, `window+0x3070`, 2.4.9) that re-pushes itself for up to 120 frames and notifies the root view's entity when the flag is up.
- Toasts: while one shows, `Frames::request` after each `App` draw, so it leaves after 6 s with no input.

## Seen live after the fixes

Translate's settings window, ViewIcons' avatar window with its 2.4.12 picture, PermissionsViewer's user window (a long list is cut off at the top: no scrolling yet); close button and Escape close them; toasts as cards at the bottom-right, two stacked, both gone after 6 s. Logs (local): `~/phoecord-run/emoji/loader-2410-app-cover.log`, `loader-overlay-live.log`, `loader-toast-styles.log`, `loader-modal-column.log`.

## View sweep (ken, 2026-12-03 late, 0.1.0.2208)

Local probe (`re/view-sweep-probe`, never pushed): a no-op hook on all 19 located views; per view the render count and the output's shape at `out` and `out+0x40` (`EL` = four words `[arena, data, vtable, 0]`). Walked: server, channels, DMs, member popout, composer typing, user settings, PhoeCord's settings pages; then with `quick_toggles` and `toolbox` on.

| view | element at | renders (walk) | hooked by / state live |
|---|---|---|---|
| App (`DiscordApp`) | **out+0x40** | every redraw | modals #278, toasts #279: OK |
| AccountPanel (`PanelView`) | out | 126 | 2.3.17 quick toggles: **broken** — with toggles on, the panel jumps from the bottom-left to the top-left over the title bar, switches drawn over it |
| GuildHeader | out | 14 | — |
| WindowChrome (`ChromeView`) | out | 14 (rare) | 2.3.23 toolbox: drawn ("PhoeCord" + switch at top-right, **over the Inbox icon**); a click opens nothing visible (likely no redraw: chrome renders rarely) |
| Rail | **out+0x40** | 22 | — |
| RailTile | **out+0x40** | 257 | — |
| RailAction | **out+0x40** | 136 | — |
| RailFolder, RailDm | ? | 0 (no folders / DM pills on this account) | — |
| ChannelList | out | 10 | — |
| ChannelRow | **out+0x40** | 27 | — |
| DmRow | **out+0x40** | 32 | — |
| Composer | out | 21 | chat bar button: OK (2.4.11) |
| MessageRow | out | 78 | row UI: OK |
| MemberRow | **out+0x40** | 385 | platform indicators: OK (2.4.9) |
| Profile (`ProfileView`) | out | 72 | 2.3.14 profile surface: **off** — "the view holds no user id where it is expected" |
| MediaViewer, Video | ? | 0 (not opened in the walk) | — |
| LayerHost | out | 141, only with user settings open | — |

- Rule of thumb: rows and rail pieces (`ChannelRow`, `DmRow`, `MemberRow`, `Rail*`) and the root `App` keep their element at `out+0x40`; panels/headers/lists at `out`. A surface for one of the first group must wrap `out+0x40`.
- PhoeCord's settings section (2.3.3/2.3.24): sidebar entries shown, the Plugins page drawn, a switch flips and is saved — OK live.
- Logs (local): `~/phoecord-run/emoji/loader-view-sweep*.log`.

## Modal scrolling: StyleRefinement offsets (2026-12-04 ~01:00, live, 0.1.0.2208)

Probe: env-driven bytes written into the modal panel's base `StyleRefinement` (local branch `re/view-sweep-probe`, never pushed), PermissionsViewer's user window as the tall panel.

- `max_size.height` = **+0x210** (Length, `[tag u32, f32]`; Px 400 capped the panel). +0x208 is `max_size.width` (no visible change on a column), +0x1f8/+0x200 no change at a free height (+0x200 = `min_size.height` by layout order).
- `overflow` = **+0x270 (x), +0x271 (y)**, one byte each; `Overflow::Scroll` = 3. With +0x271 = 2 or 3 the overflow is clipped (+0x272/+0x273/+0x27e had no effect).
- The wheel moves a scroll container only when the `Div` has an element id (interactivity +0x390, `ElementId::Name`): without one the content is clipped but does not move; with `phoecord-modal-scroll` it scrolled.
- Shipped in #278 as `Style::{min_height, max_height, scroll_y}` + `Block::id` (`Clicks::name`): panel max 90%, the body (min_height 0, shrink 1, overflow-y scroll, id `phoecord-modal-body`) scrolls; title and buttons stay.

## Sweep fixes: 2.3.14 / 2.3.17 / 2.3.23 (2026-12-04 ~02:00, live, 0.1.0.2208)

Local probe branch `re/sweep-fix-probe` (never pushed).

- **ProfileView id (2.3.14):** member popout, Bahalek: snowflake-shaped words in `self` at 0x8/0x18/0xf98 (<id>, a guild-like id), 0x28/0xfa8 (…894), 0x1018 = **<id> = "Copy User ID"**; `+0x260` held no snowflake. Nanda's DM-panel read (2026-11-29) had the id at 0x260 and 0x1018 too → `USER_ID_OFFSET = 0x1018` for both. DM panel checked after the fix (platforms section matches the user).
- **PanelView output (2.3.17):** `out` = `[arena, data, vtable rva 0x1643aa80 (Drawable<Div>), 0]`; the `Div` at `data+0x80` (the vtable's f3); its base style (`element_styling` accessor): position byte 0 (relative), width/height `RELATIVE 1.0` (100%), insets/margins unset → a window-sized root; the card itself is placed inside it at the bottom left. Panel on screen: 8 px from left and bottom, 58 high, 359 wide, bg ≈ #161618.
- **Switch listener args (all):** `on_change(data, value, window, app)`: arg 3 = the render's `window`, arg 4 = `*(cx+0)` (`&mut App`).
- **Title bar hit test (2.3.23):** `WM_NCHITTEST` scan at y=16: 0..8 HTLEFT-ish (10), 24..72 client (back/forward), 72..1088 **HTCAPTION (2)**, Inbox/help islands client, min/max/close 8/9/20. A block over the drag area answers client only if it occludes.
- **`HitboxBehavior` byte = interactivity `+0x4df`** (BlockMouse = 1). `+0x4d9` (the old `BLOCKS_HITS`), `+0x4d8`, `+0x4da`, `+0x4db`, `+0x4dc` with 1 (and 0x4d9 with 2): no effect. Fresh interactivity tail: `+0x4c8` ptr, `+0x4d8..+0x4dc` 0, `+0x4dd/+0x4de` 2, `+0x4df` 0, `+0x4e0/+0x4e1` ff. With `+0x4df = 1` the toolbox answered client and a click reached its switch.
