# 2.3.20: NoUnblockToJump found; the message hover bar (RE, 2026-11-29)

Static only (`Discord.exe` 0.1.0.2208 from the signed installer; objdump). Phoenix not run. RVAs. By buslan07, on Nanda's word of 2026-11-29 ("you look for them"), relayed by buslan07.

## NoUnblockToJump: found

`0x7cddd30 jump_rejection(out: *mut JumpRejection, client, message) -> out` (Win64, `rcx/rdx/r8`).

- blocked (`0x7ce85d0`) → first word `0x8000000000000001` + name; ignored (`0x7ce8aa0`) → `0x8000000000000002` + name; likely spammer → a `String` name and a moderator byte; otherwise first word `0x8000000000000000` = not refused (nothing else written).
- Callers: search results `0x60b289`, pins `0x27c0150`, `0x7cdd8a0` (history pane), `0x7cdd9a0` (inbox), `0x7cdda70` (official messages page; the last three find the message first).
- The dialog builder `0x7afe330` (the `UNBLOCK_TO_JUMP_*`, `UNIGNORE_TO_JUMP_*`, `JUMP_REJECTED_SPAM_*` strings) maps the "not refused" case to no dialog.

Hook: replace the whole function, write `0x8000000000000000`. Done in the public repo.

Live check (2.5.1): with a blocked user, jump to their message from search and from pins; no dialog, the chat scrolls there.

## ShowAllMessageButtons: not found yet

- Hover bar render `0x421ba1e(bar: *const HoverBar, window/theme, u8)`, called once, from `0x4c4fd1d` (call at `0x4c50f72`), which copies the bar's fields from a record at `[self+0x1f0]`. `0x421c216` builds the container (`hover-bar`, `MESSAGE_UTILITIES_A11Y_LABEL`).
- `HoverBar`: `+0x4c != 0` draws only the delete button; `+0x31` with a non-empty list at `+0x8` (items of 0xf0 bytes) adds a separated group; `+0x32..+0x35`, `+0x44..+0x46`, `+0x49`, `+0x61`, `+0x69` are passed one by one to builder methods (per-button switches). `+0x31` comes from byte `+0x41` of the record.
- **Not established:** which of these is Discord's "expanded while Shift is held", or whether this build has the expanded set at all. No read of the window's modifiers was tied to the record. Next steps: find who builds the record at `[self+0x1f0]` (message row `0x101b12f0` / tree row `0x101829e9`), or a live probe comparing the record with and without Shift.
