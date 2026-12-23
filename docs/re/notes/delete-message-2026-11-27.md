# `Store::delete_message` / optimistic delete (2.3.6) — second static pass, 2026-11-27

Follow-up to `context-menu-and-delete-2026-11-26.md`. New anchor found, dispatcher/store function still not located — this file says exactly how far the chase got and where it stopped, rather than guessing past that point.

## The `DELETE_MESSAGE` discriminant: `0xee89f2bf0f2a03c7`

The menu-build function located yesterday (`0x2816d4c`) constructs its "Delete Message" entry with:

```c
FUN_1489b0190(&dst, "DELETE_MESSAGE...", 0xe /* len */, 0xee89f2bf0f2a03c7, &label_ptr);
```

`FUN_1489b0190(dest, const_name_ptr, const_name_len, discriminant: u64, label_ptr)` is a generic "build one `MenuEntry`" helper: `(internal constant name, a stable 64-bit discriminant, the display label)`. Searching the whole binary for the raw 8 bytes of `0xee89f2bf0f2a03c7` (not a string, a `movabs`-style immediate) finds it in exactly four `.text` places and two `.rdata` places:

- `0x28198a1` — inside `0x2816d4c` itself (the call already described above; this is just where it's built).
- `0xb20b677` — inside `0xb20b120`, a **second, separate** menu-entry-building function (previously the runner-up in yesterday's label-overlap search, 6 of 13 labels: `Unpin Message`, `Copy Message Link`, `Mark Unread`, `Pin Message`, `Delete Message`, `Copy Message ID`). Decompiled (`b20b120.c`): it builds a `Delete Message` entry with the *same* `FUN_1489b0190(..., "DELETE_MESSAGE...", 0xe, 0xee89f2bf0f2a03c7, ...)` call, in a block guarded by a different permission-flag byte than `0x2816d4c`'s. Its own string table in this spot reads `Delete MessageDELETE_MESSAGECopy Email Address...` — a *different* neighbor set than `0x2816d4c`'s (`...Delete MessageDELETE_MESSAGEdelete...`), confirming this is a distinct menu (candidate: the sender's name/avatar context menu or a DM-specific variant, given `Copy Email Address`/`Copy Phone Number`/`Send Text Message` alongside it — not the plain message-content menu).
- `0x28ea63e` — inside `0x1428ea4b8`, a **third** builder, this one gated by `if ((bVar3 & cVar2 == '\x02') == 0)` (a message-type/permission check) rather than by label co-occurrence; it builds just the one `DELETE_MESSAGE` entry (plus, in an `else` arm reached by `goto`, a second entry with a different discriminant `0xd5d29d894be9cb00` next to label len `0x2d` — not identified; possibly `Delete Attachment` or a report-adjacent action, not chased further).
- `0x418d4bd` — inside `0x1441 8d3ef`, **not decompiled**: Ghidra's decompiler refuses it (`Bad instruction count exceeded: Instruction at (ram,0x1441a003a) overlaps instruction at (ram,0x1441a0035)` — code that disassembles two different ways depending on entry point, typically a jump table or hand-rolled dispatch stub Ghidra mis-split). This is the most interesting of the four precisely because it's the one case that *isn't* a normal decompilable function body; worth a second look with manual disassembly (`tools/x86.py`'s `dis()`) rather than the decompiler, which this pass did not get to.
- Two `.rdata` hits (`0x14788568`, `0x166a2680`) are **not** pointer-table entries — checked the bytes immediately before/after each and neither resolves to a plausible RVA, so these are two more coincidental appearances of the same 8-byte pattern inside some other data blob (not re-examined further; flagged so nobody re-finds them and assumes they're a dispatch table).

**What this confirms:** `DELETE_MESSAGE` is a single, stable action identifier shared verbatim across at least three distinct UI surfaces that can offer it (three different builder functions, three different string-table neighborhoods, three different permission gates) — exactly the kind of fixed enum discriminant a `match` over a client-side `MessageAction` (or similar) enum would compare against when the user actually clicks. **What this does not confirm:** no function anywhere in `.text` or `.rdata` was found that *compares against* this discriminant rather than *building* a `MenuEntry` carrying it — i.e., no `match`/jump-table/dispatch site, so the actual "when `DELETE_MESSAGE` is clicked, do X" code was not located by this method. Two explanations, not distinguished yet: (a) it's in `0x418d3ef`'s undecompilable code, which this pass didn't manually disassemble, or (b) the match is compiled as a jump table indexed by a *different*, smaller key (e.g., the entry's position or a separately-assigned small integer) computed once when the menu opens, with this 64-bit value used only as a GPUI element id / `Hash`/`Eq` key for diffing the entry list, never compared again by the click handler — in which case chasing this constant further is a dead end and the walk has to start from the GPUI click/`on_click` callback machinery instead (not located either).

## Two other things ruled out this pass

- **Not reachable from `http_send`'s call graph.** `calls_to(http_send @ 0x7923400)` returns exactly one direct caller (`0x7787b90`), which itself has exactly one direct caller (`0x71c0670`) — i.e. every REST request funnels through one generic, non-monomorphized sender, reached by an indirect/vtable call from wherever a route is actually built (consistent with 2.1.5's finding that `send`'s single call site is a dynamic dispatch, not a `call rel32` `bin.py`'s scanner can follow). This means "who calls `http_send`" cannot distinguish a message-delete call from any other REST call with this tooling; a different anchor (the route string, or a hook that logs the method+route live, which 2.2.2 already has running) is needed instead of a static call-graph walk from `http_send`.
- **The two new builder functions (`0xb20b120`, `0x28ea4b8`) call neither `http_send` nor any other already-named transport/gateway entry point** (`gateway_send_encode`, `gateway_registry_insert`) directly — confirms they are pure entry-list builders (UI only), not the code that executes an action, same as `0x2816d4c`.

## Still open for 2.3.6

Unchanged from yesterday at the architectural level (the `DeleteMessageDialog`/`delete` closure named by string is still unreached by any ordinary xref), but narrower now:

1. Manually disassemble `0x1441 8d3ef` (the one builder the decompiler refuses) with `tools/x86.py`'s `dis()` instead of `DecompAt.java` — it's the one candidate not yet actually read.
2. Find the GPUI `on_click`/callback registration for a `MenuEntry` (not attempted: this pass only followed the entry *data*, never found where a `Vec<MenuEntry>` is turned into clickable elements with handlers, which is also 2.3.5's own open item from yesterday — the two tasks converge on the same unlocated piece of code).
3. If (1) and (2) don't pan out: a live probe (2.2.2's existing read-only `send` detour already logs method+route) would show the literal DELETE route the instant someone clicks the real button in a running client — far cheaper than more static chasing, but it's a live run, not a static pass, and wasn't done here.

No address beyond what's listed above was fabricated or guessed; where the chase stopped is stated plainly rather than filled in.
