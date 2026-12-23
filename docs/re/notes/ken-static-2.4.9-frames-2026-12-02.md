# 2.4.9: asking Phoenix for one more frame (ken, static, 0.1.0.2208)

2026-12-02. Static only (capstone over `Discord.exe` 0.1.0.2208, `tools/bin.py`); Phoenix not run. For the motion of PhoeCord's own elements (2.4.9): GPUI draws a window only when it is dirty, and `notify` during a draw does not dirty it again, so a render that wants another frame must queue a next-frame callback (GPUI's own `request_animation_frame` does exactly that).

## Findings

| What | RVA | Notes |
|:--|:--|:--|
| `frame_schedule` (a sibling of `request_animation_frame`) | `0xae20780` | `(window, word)`: borrows `Window+0x3070` (`Rc<RefCell<Vec<Box<dyn FnOnce(&mut Window, &mut App)>>>>`: borrow `+0x10`, cap/ptr/len `+0x18/+0x20/+0x28`), boxes 16 bytes `{word, tracing span u32}` (`__rust_alloc(0x10, 8)`), pushes `(box, vtable 0x168fef08)` (grow `0x6f9770`), then calls the platform window (`Window+0x3038/+0x3040`, slot `+0x1c0`) and `0x8af4a50(Window+0x3030)` to wake it. One caller: `0x60ecfb0` (Mana's `mana-html-eased-paint{}/eased-shown`). |
| its closure | vtable `0x168fef08` = `[0, 0x10, 8, call_once 0xae91640, …]` | `call_once(data, window, app)`: enters the span, `0x8bb1dc0(word, app)` (a lookup in Mana's own animation registry), leaves it. |
| `App::notify(app, index, version)` | `0x8786c40` | 1030 callers; `app+0x570` / `+0x590` maps. Called as `mov rbx,[cx]; mov edx,[cx+8]; mov r8d,[cx+0xc]` |
| `Context<T>` (a render's 4th argument) | — | `[cx+0]` = `&mut App`, `[cx+8]` = `EntityId` (index u32, version u32 at `+0xc`). Confirmed at many inlined `cx.notify()` sites, e.g. `0x62fdd40`. |

## What PhoeCord does with it (public repo, masked AOBs `frame_schedule`, `app_notify`)

In a hooked render's `after`: read the entity at `cx+8`, check the list is not borrowed, call `frame_schedule(window, entity)`, then overwrite the vtable word of the box it just pushed with PhoeCord's own (same size 0x10 / align 8, no drop glue, `call_once` = `App::notify(app, entity)`). GPUI frees the box with the vtable's layout, so the client's allocation is freed as before.

A click handler gets `(event, window, app)`; outside a draw `App::notify(app, entity)` dirties the view directly.

## Open (2.5.1)

- Whether `RowView` / `ProfileView` are cached views (a notify of their own entity is what re-renders them either way).
- That the platform wake-up (`+0x1c0`, `0x8af4a50`) indeed brings the next frame when nothing else is dirty.

## Also looked at (02.12, static, no answer yet)

- **Images:** `gpui::elements::img` is referenced from one function only (`0x878a190`, img.rs lines 629/645, the asset load); the `Img` element's constructor is generic and inlined into callers. Phoenix also has its own `mana_gpui::media::layout_image::ImageElement` and `mana_gpui::components::avatar::Avatar`. Building an `ImageSource` (a `SharedUri` / resource) by hand is not safe without a live read of one built by the client.
- **`MemberRowView::render`** (`0x29e5b9d`, self in `rdx`): no plain `u64` snowflake read; fields used: `+0x138`, `+0x158` and `+0x1c8` (both `Rc`s), entity pairs at `+0x168/+0x16c` and `+0x210/+0x214`, a cached pair at `+0x230/+0x238` (written back), `+0x280` (u32). The user id is likely behind one of the `Rc`s or the entities: needs a live read (as `RowView`'s `+0x88` was).

## Live probe 2026-12-02 (in-process + the reference mod, PHOECORD_RE_UI249; owner's own account, 5-min window)

MemberRowView rendered (3 offline members) and RowView (messages with avatars). Log: `~/phoecord-run/ui249/loader-2026-12-02-probe.log`.

**Avatar / img element (from RowView walk):** the message avatar is an `Element` with vtable rva **0x16726810** (a `dyn Element`: drop, size **0x68**, align 8, layout 0x9f40670, prepaint 0x8c37ba0, paint 0x8c37bc0). Its data holds the CDN URL pointer at **+0xa0**; nested elements 0x16726350 (size 0x80) and 0x1643aa80 (size 0x108) hold the same URL deeper. URL form `https://cdn.discordapp.com/avatars/{uid}/{hash}.webp?size=80`. Collectible/decoration images use the same shape (`/media/v1/collectibles-shop/{id}/static`). **Constructing one by hand is high-risk** (a bad element faults in paint, not catchable by the Breaker) — building the avatar/img needs the client's own constructor, which is generic + inlined. Recommend: the image-heavy 2.4.9 parts (FakeNitro inline emoji/sticker, ViewIcons image window) go through the client's `mana_gpui::components::avatar::Avatar` / img constructor, or wait on the modal infra (2.3.12). ViewIcons-as-browser-button already ships safely.

**MemberRowView user id (candidate):** render self (`rdx`) top fields s+0x8 / s+0x18 / s+0x28 are the SAME across all three rows (guild/list context, not the user). The field that DIFFERS per row and is a plausible 2026 snowflake is **s+0x80**: row A <id>, row B <id>, row C <id>. **Not yet confirmed against "Copy User ID"** (the RowView +0x88 was confirmed that way before use) — confirm s+0x80 on one member next pass before wiring member-list platform icons.

## Confirmation 2026-12-02 (member-row user id)

Second probe pass, member list of a guild channel open. A member row's avatar URL `.../avatars/<id>/....webp?size=80` carries the user id, and `<id>` is exactly one of the three rows' `self+0x80` values. **Confirmed: `MemberRowView::render` self (rdx) +0x80 = the member's user id** (u64 snowflake). The member-list avatar itself is drawn deep (depth 7-12, container vt 0x1643a9c0) — the leaf img was not isolated; member-list platform icons are text glyphs (like the profile), not the client's avatar element. Log `~/phoecord-run/ui249/loader-2026-12-02-confirm.log`.
