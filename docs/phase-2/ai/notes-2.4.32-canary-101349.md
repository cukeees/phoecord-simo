# Notes for 2.4.32: Discord Phoenix Canary 2.0.101349 (and what 2.4.31 left)

Hand-over notes from the session that brought Stable 2.0.101321 and Canary 2.0.101329 to 111/111
structural locators (PRs #480, #481, #482, #496, #498, #501). Release 0.10.0 ships that work; the
newer Canary 2.0.101349 (66/111) was parked for this task.

## Where things stand

- `phoecord sigs`: Stable 2.0.101321, Canary 2.0.101329 and 0.1.0.2498: 111/111; Canary 2.0.101349:
  66/111 (signature-table names found structurally: 26 of 65).
- No 2.0.101349 fix was written: the helpers were parked before any analysis. Upstream's locator
  code had nothing new for desktop builds on 2026-12-10.
- Unmerged branches:
  - `nanda/server-menu-copy-pass` (afc81b0c, pushed, not run live): the fix for the 2.0.x server
    menu drawing PhoeCord's entries twice. Discord copies the built menu into a fresh Vec record by
    record through the same push helper (0x147402650 on Stable), and matching `mark-guild-read` by
    id fired again on that copy; the fix matches a menu's anchor by its push's return address where
    known and logs the record ids per build. #501 turned the 2.0.x server menu off for 0.10.0
    (`context menu: server menu off on 2.0 …`): rebase this branch onto main, drop that gate, and
    run it live.
  - `nanda/stable-canary-locators`: the original branch of this work; everything useful on it has
    been re-applied to main through the PRs above.
- Still off on 2.0.x: MessageLogger's `+:emoji:` (the composer command steps are built differently),
  BetterFolders' rail order (`rail_items_clone`: about 30 candidates, needs a live probe), the profile
  wrap on Canary (the viewed user's offset, +0x718, was probed live on Stable only), `picture_size_*`,
  ShowMeYourName's member-row name, NoPendingCount (the Home count calls the relationship tallies).
- Not run live: the Shift byte (ShowAllMessageButtons), the avatar wrap (also newly on on 0.1.0.2498),
  the member list marks' crown (logs added in #501).
- `hooks::chat_bar::tests::fake_deafen_is_an_icon_with_its_label_as_tooltip_red_only_while_on` is
  flaky in a full `cargo test` run (passes alone and on rerun).

## Tools (scratchpad of that session, recreate as needed)

- A `phoecord-sigs` example that runs `check::desktop` on several exes and prints every miss and the
  table names that missed (`run4.sh`: 2.0.101349, 2.0.101321, 2.0.101329, 0.1.0.2498).
- A `phoecord-loader` example that compares each name of the 0.1.0.2498 table with its structural
  value (`cover`): every new table locator was checked to give the table's RVA on 2498.
- `dis.py` (capstone), `fn.py` (containing function and callers by `.pdata`), `dstr.py` (disassembly
  with the strings its rip loads point at).

## Misses on 2.0.101349, by area (error text as `phoecord sigs` prints it)


## Helper C (menu, settings sidebar, member row, header, composer gift, pane commands)

Stopped before any code edit: nothing changed in fwt8 by this helper, no files edited, no RE done yet.
Baseline from `run4.sh` (fwt8 at 6d2a8e7c), misses on 2.0.101349 in this helper's area, error text as printed:
- message context menu: "MessageContextMenu message field not found" (root of message/user/channel/server menu table names).
- menu submenu: "MenuItem::submenu constructors disagree" — two constructors decode, one with tag 0 and one with tag 1 (otherwise builder 8, kind 0x18, kind_value 2, props 0x30, props_size 0x1e0).
- settings sidebar rows/group: "Log Out's click at 0x58 is outside its row" (kills settings_sidebar_* table names).
- member row: "member row id slot not found" (also member_row_build).
- message header: "header child_node matched 0 times" (cascades to header text, name style, name colour).
- composer gift: "gift button jumps to 0x141c3f5e9, after no None store".
- pane commands: "message command 0 callbacks: []".
Counts at that point: 2.0.101349 66/111 (table 26/65); 2.0.101321 111/111 (table 61/65); 2.0.101329 111/111 (table 60/65); 0.1.0.2498 111/111 (table 63/65).
What changed in Discord, addresses and working routes: not investigated yet; start from the errors above.

## Helper A (access gate, http, fields, mana_theme, selectable) — parked before any edit

No code edited in fwt8. Only one baseline run of `run4.sh tA` was made before the stop; nothing was
disassembled yet for 2.0.101349, so there are no new addresses or routes from me.

Baseline misses on 2.0.101349 in my area (the other 3 builds stay at 111/111):
- access gate: loader `locators/access_gate.rs` "access gate read matched 0 times"; sigs "access enforced": "client_access::enforced matched 0 times". Not looked at.
- `locate/http.rs`: "the request call takes None, not a method and URL". This also takes down host allocator, rust_alloc/dealloc, frame_schedule, app_notify and http_send/poll/layouts. Not looked at.
- `locate/fields.rs`: "FieldState text_get is ambiguous ([(8, 14a47d1e0), (6, 1474fb010), (5, 143740e46)])": three getter candidates where there was one. This also takes down element_input_* in the table.
- `locate/mana_theme.rs`: "SemanticColors::get_mut could not be distinguished among []": no candidate at all.
- `locate/selectable.rs`: "SelectableText::new layouts: []".

Seen in the same run but outside my area: the gpui builders miss ("Button::on_click not found before ActionRow"), which cascades to element_*, overlay_render, the folder grid and clickable. Also missing: the message context menu ("message field not found"), the settings sidebar rows ("Log Out's click at 0x58 is outside its row"), the member row id slot, mouse move, mosaic, pane commands, the favorite media list builder, the avatar viewer, server list entry (5 callers), channel sidebar width publish, menu submenu (two constructors disagree on the tag), stream slider keys, last_editable_pick and voice_user_row.

Useful tools for whoever picks this up (scratchpad): `dis.py EXE ADDR N` (capstone), `tA/release/examples/probeA.exe EXE cmd:arg...` (lit:, text:, calls:, callers:, sites:, refs:, f32:, tmpl:, info:), `ctx.py` (context around a list of load sites), `aob.py EXE BUILD NAMES TOML` (2498 AOBs on another exe).

## Helper B (gpui builders, clickable, mouse move, channel sidebar, server list entry, GIF picker)

Status: parked before any analysis. No files edited in fwt8; the one baseline `run4.sh tB` run was stopped before it printed.

Misses assigned (from the coordinator's 101349 run, 66/111), all still open:
- `locate/gpui.rs` gpui builders: "Button::on_click not found before ActionRow". Root miss: cascades into gpui layouts, style offsets, hover style, img builders, native modal, overlay_render, every `element_*` name, interactivity, switch row, clickable, server folder grid. Start here: the route walks the `phoenix-upload-logs` button's calls after the anchor up to `ActionRow` and wants an `on_click` whose first three calls include `alloc_or_oom`; 101349 probably inlines or reorders that setter. A second route could take `on_click` from `ButtonLayout` (`handler_store`) on any small callee that stores an `Rc` at the button's `on_click` slot.
- `locate/clickable.rs`: "toolbar button tooltip placements: []" (likely downstream of gpui builders).
- mouse move: "on_drag_move wrappers disagree: []" (file not located yet).
- `locate/channel.rs` channel sidebar: "sidebar width publish matched 0 times".
- server list entry (rail.rs or nearby): "the server list entries have 5 callers, not 2..=3". Needs a tie-break, not a wider range.
- `locate/gif_picker.rs`: "GIF picker render matched 4 times".

Useful from earlier work (fwt3, committed): `table/elements.rs` decodes element names, interactivity, text field, avatar, modifier state, image builders and reaction_add without fixed offsets. Check those on 101349 once gpui builders is back. Watch the avatar size byte: Canary 101329 already moved it to +0x17b.
