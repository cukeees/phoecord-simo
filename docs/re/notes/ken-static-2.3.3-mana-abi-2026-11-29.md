# 2.3.3: the Mana builder ABI at page 16's call sites (ken, 2026-11-29, static)

Phoenix 0.1.0.2208, `Discord.exe` read from disk only (capstone, `tools/x86.py`); the client was not run. Follows `ken-static-2.3.3-2026-11-28.md`'s "Next" step: the ABI of the builders the developer page (`page=16`) uses to draw its Developer Mode switch, at `0x10e850` onward (disassembly of `0x10e820`-`0x10e980`).

## The call chain at page 16

*(disassembly / decompiler listing kept out of the public repo; the conclusions are in the text)*

then two more calls (`0x89b0190`, `0x852f9f0`) package a label+description record with the switch into the final row, with `rep movsb` copies of `0x1d8` (472) bytes between `[rbp+0x260]`/`[rbp+0x540]` moving the built value between stack temporaries — ordinary Rust move semantics through the compiler's stack slots, not meaningful by address.

## `0x8457500` — div/element constructor

`div(out: *mut [u8; 0x4e8], id_or_tag: *const StrRef) -> ()` (`StrRef` = the fat-string-ref pattern seen elsewhere in this build: pointer + length, `lit()`/`s_at()` read them as plain ASCII at the referenced rva). Internals: a thread-local arena lookup (`call 0x8b2f5b0` with `ecx=0`, the incoming `rdx` passed through to it too), a cached/fast path when the arena already has room, else a `0x4e8`-byte allocation (`mov ecx,0x4e8; mov edx,8; call 0x456d100` — align 8, i.e. `__rust_alloc(size=0x4e8, align=8)` under a different name in this build) and a clone call (`call 0x845f6a0`) before the final `0x13041670` copy. Writes its result through `rsi` (= the incoming `rcx`), so **output size is `0x4e8` bytes**, confirmed structurally (the caller always reserves exactly that much stack for it). Called from **8,633 distinct functions, 24,354 call sites** — this is a shared library-level constructor (GPUI/Mana's `div()` or equivalent), not developer-page-specific code.

## `0x84600f0` / `0x8460490` — two single-bit style setters

Both are structurally identical (`0x6d` bytes each), both panic with GPUI's own `"attempted to dereference an ArenaRef after its Arena was cleared"` (confirms `rdx`'s pointee is an `ArenaRef<T>`, matching `docs/research/gpui.md`'s own panic-string list), both end `mov rax, rsi; ret` (return the output pointer, unused by the caller). Signature: `(out: *mut [u8; 0x88], input: *const ArenaRef<Div>) -> *mut [u8; 0x88]`. Each dereferences `input`'s arena-ref chain (`rax=[rdx]`, fallback `[[rdx+8]+0x410]` when the fast-path check at `[rax+0x10]` fails) and sets one bit in the pointed-to `Style`-shaped object: `0x84600f0` sets bit at **byte offset `0x277`**, `0x8460490` at **byte offset `0x278`** — adjacent, so likely two boolean fields next to each other in GPUI's `Style` struct (which field each is was not read; needs either Zed's own struct definition cross-reference or a live diff of visual effect). Then both copy `0x88` (136) bytes from the `ArenaRef`'s own front (the smart-pointer/wrapper struct, not the `Style` itself) from `rdx` to the new `out`, i.e. this is the literal `ArenaRef<Div>` wrapper's own size: **136 bytes**. Called from **4,291** (`+0x277`) and **2,378** (`+0x278`) distinct functions respectively — again shared `Styled`-trait-style chain methods (something like `.foo()`/`.bar()` with no argument beyond `self`), not page-specific.

## `0x8b8d766` — the switch-row builder

`(out: *mut [u8; 0x4e8], id: *const StrRef, label_ref: *const StrRef(?), len: 0xb, state: bool) -> ()`, called with `r8=0xb` (the length of `"set-devmode"`, 11 bytes) and `r9d=eax` (the current Developer Mode state). 213 call sites across 135 functions — the shared "labelled toggle switch" component every settings row with an on/off switch uses (this build's equivalent of a `SettingSwitch`/`ToggleRow` builder). Reusing this directly is the natural way to draw PhoeCord's own on/off rows without reimplementing GPUI layout.

## What this answers (recon #3, "Next (ken's)")

The constructor (`div`, `0x8457500`) and the switch-row builder (`0x8b8d766`) are both deep library functions reused thousands of times, not anything special to the developer page — PhoeCord's hook can call them directly (same process, same addresses, no signature needed beyond these two: they are GPUI/Mana internals, stable across a build the way the panic strings in `docs/research/gpui.md` already are, not developer-page-specific logic that could change independently) to build its own rows, rather than hand-rolling the `Div`/`Style` byte layout. The two style setters (`0x84600f0`, `0x8460490`) are optional cosmetic chain calls — a first cut of PhoeCord's row does not need them (skip straight from `div()` to the row content).

## The append call, confirmed (Ghidra, 2026-11-29)

Own Ghidra project (`re-work/gh/PhoenixProject`, local, not committed), decompiled directly with `DecompAt.java` targeting `0x10e850` (the whole giant render function at `0x10e06a` fails to decompile — `Bad instruction count exceeded: ... overlaps instruction` further down in a later page's case — so this creates a fresh, separate function at the case-16 entry instead, which decompiles cleanly on its own).

*(disassembly / decompiler listing kept out of the public repo; the conclusions are in the text)*

**Real addresses (Ghidra's own disassembly listing, `ListingAt.java`, not Ghidra's `FUN_`-prefixed decompiler pseudo-addresses, and not a hand-read of raw bytes — a linear capstone scan of this function desyncs well before reaching this code, the same instruction-overlap shape that breaks the whole-function decompile, and gives wrong addresses; only Ghidra's own control-flow-aware disassembly is trustworthy here):**

```
110990: LEA RCX,[RBP + 0x540]
110997: LEA RDX,[RBP + 0x260]
11099e: LEA R8,[RBP + 0x810]
1109a5: CALL 0x146427030        ; with_description(out, switch_row, help) -> out, at rva 0x6427030
1109ab: LEA RDX,[RBP + 0x540]
1109b2: MOV RCX,qword ptr [RBP + 0x858]
1109b9: CALL 0x148460650        ; append(root, row), at rva 0x8460650
1109d8: JMP 0x140110f42         ; the shared epilogue (confirms that join point, see below)
```

Offsets from the render's own entry (`0x10e06a`, found by its existing 48-byte pattern): the switch-row builder's call is at `+0x870`, the description setter's at `+0x293b`, the append's at `+0x294f` — all on `0.1.0.2208`; a locator can read the render entry (already unique) and resolve these as fixed-offset `call rel32` instructions from it, rather than needing a standalone AOB for the append/description functions (both too generic to match alone: the append's own prologue is an ICF-folded `jmp rel32` + padding shape that matches 34,858 places in `.text`; its real body's prologue matches 407). The switch-row builder's own 64-byte prologue **is** independently unique (checked: exactly 1 exact match in `.text`, no masking needed) and is called from exactly one site inside the render function (`+0x870`, matching the disassembly above) — of 213 call sites total across the binary, confirming it is a shared library function, as the call-count already suggested.

`*(undefined8 *)(unaff_RBP+0x858)` is the value *stored at* the render's own sret slot (not its address) — i.e. a pointer to the page's existing root content. `FUN_148460650` (`0x8460650`, next to the two style setters at `0x84600f0`/`0x8460490` — same source module) decompiles as:

*(disassembly / decompiler listing kept out of the public repo; the conclusions are in the text)*

So the call writes a 32-byte, 4-word record through `param_1` — this is the splice: it takes the just-built row (`FUN_146427030`'s output, an `ArenaRef<Div>`-shaped 0x88-byte value) and writes an `ArenaRef`-wrapped reference to it into whatever the page's root content slot points to. `FUN_146427030` itself: copies an 8-word (32-byte) struct from `param_3` onto the stack, calls `FUN_149cdd2f0(switch_row + 0x40, &that_copy)` (a setter: attaches the help-text record at offset `+0x40` of the switch-row object — a "with description" method), then copies the (now-updated) switch row, 0x88 bytes, into the output. Matches the earlier guess almost exactly: `div()` builds the container, the switch-row builder builds the toggle, a description setter attaches help text, and this final call splices the finished row into the page.

**Not resolved by this reading: replace vs. append.** Whether `FUN_148460650` *replaces* a single child slot or *pushes onto* a list living behind that pointer isn't settled by the decompile alone — Ghidra has no type information for the target struct here (no PDB), so the 4-word write could be either "the one child" or "append to Vec<Div>, which happens to need exactly 4 words of bookkeeping to grow". This is exactly what the live smoke test (now **2.5.1**, after the release, per the 2026-11-29 ruling) settles: build the hook, make it call this chain with a test row, and see whether the Developer Mode switch is still there afterwards or gets replaced.

## An earlier, ruled-out lead (`0x10ecbf`)

Traced further (`0x10e97b`-`0x10edff`): the rest of case 16 builds the row's help text and an API-docs link, then at `0x10ec76` calls `0x8caf` (reads a byte at `self+0x41` first — a cheap feature-flag check, by its shape) before:

*(disassembly / decompiler listing kept out of the public repo; the conclusions are in the text)*

Reading through the sret output directly (`rcx = [rbp+0x858]`) and the growing, stride-advanced `r15` as a second argument looked like "append this row into the page's own section/list" at first. **Checked further and this lead is weak, likely a dead end:** `r10` is read from a fixed global slot (`0x17e47cf0`) that resolves, statically, to `0x130412c0` — a two-byte `jmp rax` stub, called from **12,616 distinct sites across the whole binary**. So the slot is not a page- or row-specific function at all; it's a shared dispatch thunk where the real callee comes from whatever is in `rax` at the call (here, `rax = rsi`, which this same window shows holding the sret pointer, i.e. a *data* address, not obviously a code pointer — `rsi`'s value this far into the function was last set far earlier than this disassembly window reaches, so its true provenance is not established here). Chasing this needs either full data-flow tracing back through the whole function (capstone line-reading does not scale to that) or Ghidra's decompiler. Not pursuing further with this tool.

## Still open

- **Replace vs. append** at `0x8460650` (see above) — not blocking writing the hook, blocks knowing whether it's safe to add more than one row this way; settled by the live test.
- **Field semantics** of `+0x277`/`+0x278` (cosmetic only, not blocking — a first cut of PhoeCord's own row can skip both style setters).
- **Live run — deferred to 2.5.1 (after the release, ruling 2026-11-29).** None of this was exercised against the running client. A hook that calls `div()` (`0x8457500`), the switch-row builder (`0x8b8d766`), the description setter (`0x6427030`) and the append (`0x8460650`) needs a live smoke test the same way 2.2.2's local-reply mechanism got one (construct one row, confirm no crash, confirm it paints, confirm the Developer Mode switch is still there) before anything more ambitious — a bad call here runs inside Phoenix's render loop, so a crash is a crashed client, not a disabled feature. Writing the actual Rust hook code (not just finding the addresses) can happen before 2.5.1; running it against the live client is what's deferred.
