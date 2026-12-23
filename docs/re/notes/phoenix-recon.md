Checked against code: not applicable (no PhoeCord code touches Phoenix yet); against a local install of Discord Phoenix, file version `0.1.0.2208`, read on 2026-11-25; §2.1.5–§2.1.7 added 2026-11-26 from a local Ghidra dump, with a second static pass the same day (`local_dumps/transport_dump.txt`, gitignored, not committed).

# Desktop Phoenix reconnaissance (stage 2.1)

Findings about an official Phoenix build, and the steps that produce them. Part 1 holds tasks **2.1.2** (binary inspection), **2.1.5** and **2.1.6** (allocator, HTTP transport, gateway dispatcher); part 2 holds **2.1.3** (proxy behavior), **2.1.4** (gateway wire format) and **2.3.7** (degradation). Task 2.1.9 completes the report: loading path and the decisions for 2.2–2.4.

**Status: partly run (2026-11-25, Windows, signed out at the login screen).** Proxy settings from the environment and the command line, and certificate verification, have results. In the tables below the system proxy, a trusted CA, the gateway and degradation still read "not run"; newer results for all but degradation are under "Later results". What an unrun step expects is a hypothesis, not a finding. What the study of another loader says about Phoenix is in [`phoenix-desktop.md`](../../research/phoenix-desktop.md).

# Part 1. The binary (2.1.2, 2.1.5, 2.1.6)

Facts in part 1 come from a local install, read with read-only tools (`phoecord dev inspect-pe`, PowerShell, `Get-AuthenticodeSignature`, resource APIs used only to read the manifest). No the reference mod code or binaries are reproduced (see [`phoenix-desktop.md`](../../research/phoenix-desktop.md) §0).

## Binary inspection (2.1.2)

**Target:** `C:\Users\<user>\AppData\Local\DiscordPhoenix\app\Discord.exe`, 518,388,664 bytes, `FileVersion`/`ProductVersion` `0.1.0.2208`, `ProductName` "Discord Phoenix", signed by Discord Inc. (valid Authenticode signature; so are every other `.exe`/`.dll` directly under `app\`).

**PE headers.** PE32+ (x86-64), Windows GUI subsystem, entry point RVA `0x12ff7f60`, image base `0x140000000`. No .NET (CLR) metadata — confirms a native (Rust) client, not Electron/.NET. `DllCharacteristics = 0xc160`: `HIGH_ENTROPY_VA | DYNAMIC_BASE | NX_COMPAT | GUARD_CF | TERMINAL_SERVER_AWARE`. `GUARD_CF` means Control Flow Guard is on — an inline detour must still produce valid CFG-reachable targets or the hooked thread's indirect calls through hooked pointers can crash under CFG bitmap enforcement; this needs to be verified in 2.1.5/2.1.6 when the actual detour is written.

**Import table — 50 DLLs, 0 delay-loaded.** Of the sideload candidates from 2.1.2's checklist, five are imported directly (not delay-loaded):

| DLL | Functions imported |
|:---|:---|
| `version.dll` | 3 |
| `winhttp.dll` | 5 |
| `winmm.dll` | 2 |
| `dbghelp.dll` | 1 |
| `dwmapi.dll` | 5 |

`wininet.dll` is **not** imported (Phoenix's HTTP stack does not go through WinINet — consistent with an in-process Rust HTTP client rather than the system one). The rest of the import table is the expected native-Windows set: `kernel32.dll` (326 functions — the bulk of the surface), `ws2_32.dll`, `user32.dll`, `advapi32.dll`, `crypt32.dll`/`wintrust.dll` (certificate and signature checks), `d3d11.dll`/`d3d12.dll`/`dxgi.dll`/`dwrite.dll` (GPUI's rendering backend), `webauthn.dll`, several `api-ms-win-core-*.dll` forwarders, and `icuuc.dll` (ICU, text layout/i18n). No `wininet.dll`, no .NET, no the reference mod-specific name was found; this matches a self-contained Rust binary.

**DLL search restrictions.** `kernel32.dll` imports include `LoadLibraryA/W`, `LoadLibraryExA/W` **and `SetDefaultDllDirectories`** — so the process does call `SetDefaultDllDirectories` at some point (the import alone doesn't say with which flags or how early; that needs a disassembly-level check at the call site, which this read-only pass does not do). The Load Configuration directory's `DependentLoadFlags` is **0** — the image itself requests no `LOAD_LIBRARY_SEARCH_*` restriction at the PE level. The embedded manifest (resource `RT_MANIFEST`, id 1; id 2 absent) carries `requestedExecutionLevel asInvoker`, DPI/heap settings, and one `<dependency>` on `Microsoft.Windows.Common-Controls` 6.0.0.0 — **no `<dllDirectory>` element**. So: nothing at the PE-header or manifest level restricts `Discord.exe`'s DLL search path; any restriction, if present, is applied at run time through the `SetDefaultDllDirectories` call kernel32 exposes being imported. Whether that call actually narrows the search before `version.dll` would be probed is an open question for 2.1.5 (needs either a debugger breakpoint on `SetDefaultDllDirectories` or an empirical test: drop a stub `version.dll` next to `Discord.exe` and see if it loads).

**TLS and sections.** One TLS directory with 4 callbacks (RVAs `0x12658790`, `0x12a74660`, `0x12abf1d0`, `0x12a74510` — typical of Rust's TLS-based thread-local destructors/initializers, not evidence of anti-tamper). 15 sections; besides the usual `.text`/`.rdata`/`.data`/`.pdata`/`.reloc`, there are Rust/LLVM-specific sections `.eh_fram`(e), `.fptable`, `.itt_not`(ify, Intel VTune instrumentation — a debug/profiling leftover, not stripped from this build), `.xdata`, and two Intel-IPP-library sections `IPPCODE`/`IPPDATA` (`r-x`/`rw-` — a statically linked codec or crypto library using Intel's Integrated Performance Primitives). Full layout (virtual address, virtual size, raw offset, raw size):

| Section | Virtual address | Virtual size | Raw offset | Raw size | Flags |
|:---|:---|:---|:---|:---|:---|
| `.text` | `0x1000` | `0x132c7376` | `0x600` | `0x132c7400` | r-x |
| `.rdata` | `0x132c9000` | `0x4b988c8` | `0x132c7a00` | `0x4b98a00` | r-- |
| `.data` | `0x17e62000` | `0x6a9ac8` | `0x17e60400` | `0x5d9a00` | rw- |
| `.pdata` | `0x1850c000` | `0x1733274` | `0x18439e00` | `0x1733400` | r-- |
| `.eh_frame` | `0x19c40000` | `0x58` | `0x19b6d200` | `0x200` | r-- |
| `.fptable` | `0x19c41000` | `0x100` | `0x19b6d400` | `0x200` | rw- |
| `.itt_notify` | `0x19c42000` | `0x149c` | `0x19b6d600` | `0x1600` | r-- |
| `.pdata` (2nd) | `0x19c44000` | `0x837c` | `0x19b6ec00` | `0x8400` | r-- |
| `.tls` | `0x19c4d000` | `0x43b9` | `0x19b77000` | `0x4400` | rw- |
| `.xdata` | `0x19c52000` | `0x50f3e6c` | `0x19b7b400` | `0x50f4000` | r-- |
| `IPPCODE` | `0x1ed46000` | `0x6b495` | `0x1ec6f400` | `0x6b600` | r-x |
| `IPPDATA` | `0x1edb2000` | `0x700` | `0x1ecdaa00` | `0x800` | rw- |
| `_RDATA` | `0x1edb3000` | `0xe04` | `0x1ecdb200` | `0x1000` | r-- |
| `.rsrc` | `0x1edb4000` | `0xf800` | `0x1ecdc200` | `0xf800` | r-- |
| `.reloc` | `0x1edc4000` | `0x171648` | `0x1eceba00` | `0x171800` | r-- |

This table is the base for AOB scans in 2.1.5/2.1.6/2.1.7: `.text` for code patterns, `.rdata`/`.xdata` for vtables and unwind data (the HTTP-transport vtable slots 3.1 describes would be here), `IPPCODE`/`IPPDATA` for the statically linked IPP routines (unrelated to hooking targets, noted so they aren't mistaken for something else).

**Install layout** (`%LOCALAPPDATA%\DiscordPhoenix`):

```
DiscordPhoenix/
  app/                          current build, unversioned folder (no per-version subfolder like Electron Discord's app-<ver>)
    Discord.exe                 main binary (518 MB)
    "Discord Phoenix Crash Handler.exe"
    DiscordHook.dll, DiscordHook64.dll          (named like Electron Discord's low-level keyboard/mouse hook DLLs)
    DiscordHookHelper.exe, DiscordHookHelper64.exe
    DiscordPhoenixSetup.exe     installer/updater binary, also the uninstall entry point
    DiscordSystemHelper.exe     registered as the Windows service "DiscordSystemHelperPhoenix" (stopped by default)
    discord_media.exe, video-codec-probe.exe, discord_wer.dll
    krisp-*.kef                 Krisp voice-processing models (noise cancel / background voice cancel), shipped flat, not as a module
    modules/
      discord_clips-0/discord_clips/   one versioned module today: discord_clips.exe + its own onnxruntime.dll, msvcp140*.dll, vcruntime140*.dll
  modules/state.json            { "modules": {} } — empty; module state tracked here is separate from the on-disk modules/ folder above
  <mod>/
    debug-shell-token           32-byte token file (local dev/debug hook — name matches the reference mod's own debug shell, confirming Phoenix is derived from that mod)
    plugins/                    empty on this install
  app.lock, app.port, device_prefs.json(.lock), session.json, accounts.json, perf-run.json
  cache/, clips/, crashes/, logs/, store/, voice-data/, webview/
```

**Update scheme.** Unlike Electron Discord/Canary (`%LOCALAPPDATA%\Discord\app-<version>\`, updated by `Update.exe --processStart`, with the install registered to run `Update.exe`), Phoenix installs flat as `app\` with no version suffix in the path, and the registry uninstall entry (`HKCU\...\Uninstall\DiscordPhoenix`) points at `DiscordPhoenixSetup.exe --uninstall` directly rather than at a separate `Update.exe`. The per-module `modules/discord_clips-0/` naming (`<module>-<ver>`) suggests modules update independently of the main `app\Discord.exe`, tracked through `modules\state.json`; that file is empty on this install, so the mechanism that populates it during an actual update was not observed here. `DiscordSystemHelperPhoenix` is a separate installed Windows service (`C:\Program Files\Common Files\Discord\DiscordPhoenix\DiscordSystemHelper.exe service --channel phoenix`), parallel to the existing `DiscordSystemHelper` for Electron Discord — this is outside `%LOCALAPPDATA%` and will need its own entry in the installer's discovery/uninstall logic (2.2.6, 2.2.8).

**Answers to the task's "Done when" questions:**
- *Can `version.dll` sideload?* Not ruled out by anything in the PE header or manifest (`DependentLoadFlags = 0`, no `<dllDirectory>`). The binary does call `SetDefaultDllDirectories`, so an empirical sideload test (drop a stub `version.dll` next to `Discord.exe`, see if its `DllMain` runs) is still needed before 2.1.7 decides sideload vs. launcher — tracked as an open question below.
- *Which DLLs are imported?* 50, listed above; `version.dll`, `winhttp.dll`, `winmm.dll`, `dbghelp.dll`, `dwmapi.dll` present, `wininet.dll` absent, none delay-loaded.
- *What restrictions exist?* None recorded in the PE header (`DependentLoadFlags = 0`) or the manifest; whatever restriction exists (if any) is applied at run time via `SetDefaultDllDirectories`, not declared statically.

## Method and ground rules for §2.1.5–§2.1.7

These three sections close the binary-inspection parts of tasks 2.1.5 (allocator + HTTP transport) and 2.1.6 (gateway dispatcher ABI). They are derived from a local Ghidra dump of `Discord.exe` `0.1.0.2208` (`local_dumps/transport_dump.txt`), produced on the owner's machine and **gitignored**: it is a traffic/disassembly artefact that [`docs/AGENTS.md`](../../AGENTS.md) ("Never commit … disassembly") and [`signatures/README.md`](../../../signatures/README.md) forbid in-tree.

Consequences for what this note may contain, and does:

- **No raw bytes, no decompilation are reproduced here.** Every locator is given as a *masked* AOB signature — the allowed form, "a short byte mask plus a name" — derived from the dumped prologue by wildcarding each RIP-relative displacement, `call`/`jcc` rel32 and build-specific immediate. These are ready to become `signatures/*.toml` entries and to resolve through [`Found<T>`](../../../crates/phoecord-loader/src/hooks/found.rs); `rip` is the byte offset of the operand to follow (signatures/README §Format).
- **Addresses** are VAs from the dump with the RVA alongside (image base `0x140000000`, so `RVA = VA − 0x140000000`). RVAs are what a `signatures` entry resolves to.
- **Absent ⇒ `unverified`.** This dump was sliced around the gateway event strings (`GUILD_CREATE`, `MESSAGE_CREATE`, `x-super-properties`): 24 functions, 39 string hits. It contains **no** `Transport`, `Request`, `Method`, `HeaderMap`, `reqwest`, `handle_alloc_error` or `__rust_dealloc` symbol. Anything the task asked for that is not physically in this dump is marked `unverified` and left for a wider dump, never guessed.

**Build fingerprint recovered from the dump** (symbolized data that survived stripping, useful as stable anchors for 2.2.1): a source-path prefix string `external\desktop\crates\ld_desk…` (`PTR_s_external__desktop_crates_ld_desk_*`, e.g. `…_156071c70`, `…_15634d900`), a rustc-commit marker `_rustc_73dc9167f1cd099e525c9ade2…` (`PTR_s__rustc_73dc9167f1cd099e525c9ade2_15601a178`), an `Arc counter overflow` panic string (`…_156019e30`), and symbolized `core::panicking::panic_fmt` / `core::option::expect_failed`. These confirm a stock Rust toolchain and give a per-build revision anchor (open question 8 in the plan, GPUI revision, is partly answerable this way: the `ld_desk` crate path and the rustc hash fingerprint the build even where no GPUI `Location` paths were captured in this slice).

## Allocator: `__rust_alloc` / `handle_alloc_error` (2.1.5)

The canonical Rust fallible-allocation idiom is present verbatim and twice over — `p = __rust_alloc(size, align); if p.is_null() { handle_alloc_error(layout) }` — at `0x149974960` (`FUN_149974960`) and `0x1469f4000` (`FUN_1469f4000`, the larger message handler). Both resolve the same two callees, which fixes the allocator shims:

| Shim | VA | RVA | Observed ABI (Win64) | Anchor status |
|:---|:---|:---|:---|:---|
| `__rust_alloc` | `0x14456d100` | `0x0456d100` | `rcx = size`, `rdx = align` → `rax = ptr` (null on failure). Call seen as `(0x20, 8)` = (size 32, align 8) | Address **verified** (two independent call sites); its own prologue is **not** in this dump, so no prologue AOB yet |
| `handle_alloc_error` | `0x1531145d0` | `0x131145d0` | noreturn; called `(8, 0x20)` = **(align, size)**, i.e. the reverse operand order of `__rust_alloc`. Reached only on the null branch, then `ud2` | Address **verified**; mapping of the two args to `Layout { size, align }` fields **inferred** from the sibling `__rust_alloc` call, not proven |
| `__rust_dealloc` | — | — | — | **unverified — not in this dump.** The `Box` free in `FUN_149974960` goes through drop glue `0x1483b4e20` (`FUN_1483b4e20`), not a bare `dealloc`; `Found<Allocator>.dealloc_rva` cannot be filled until a dump that reaches the `__rust_dealloc` shim is taken |

A neighbouring noreturn in the same `0x15311xxxx` page, `0x1531148e0` (`FUN_1531148e0`, RVA `0x131148e0`), is a *different* abort helper (it takes a `&str`-like `&UNK_…` argument, not a `Layout`); recorded so it is not mistaken for the alloc-error handler when scanning that page.

**`Found<Allocator>` anchor spec.** The allocator shims have no string xref and short, generic prologues (not dumped here), so the stable way in is the call-site idiom, not the shim entry. The owner's larger dump should cut the exact bytes; from the decompilation the call shape at `0x149974960` is:

*(disassembly / decompiler listing kept out of the public repo; the conclusions are in the text)*

The two `size`/`align` immediates are per-allocation, so this exact window is **not** a reusable signature — mark these bytes `unverified` (reconstructed from the decompiler, not cut from the dump). The reusable locator for `signatures/*.toml` is: take the `E8 rel32` of either `call` and follow it to the shim entry (`rip`-style, but on a `call` rel32: `target = site + 5 + rel32`). The caller `FUN_149974960` *does* have a dumped, clean prologue to anchor the search on:

| Entry | AOB (masked, from the 32-byte prologue) | `rip` |
|:---|:---|:---|
| `alloc_callsite_host` (`FUN_149974960`, RVA `0x9974960`) | `55 56 57 48 83 EC 50 48 8D 6C 24 50 48 C7 45 F8 FE FF FF FF 4C 89 C7 48 89 CE 48 C7 45 D8 01 00` | — (then walk to the first `E8` whose target is `__rust_alloc`) |

**Answer to plan open-question 5 (allocator stability).** The `size`/`align` immediates and the exact null-check encoding are codegen-dependent and will move build to build; the two shim *addresses* are what matters, and the robust discovery is "scan for a `call rel32` landing on a function that is itself `call`ed from very many sites and never calls back" (the allocator's fan-in), or anchor on the `handle_alloc_error` fan-in, rather than any fixed byte window. This confirms the 2.2.2 fallback (local reply instead of body replacement) is the right default until the shims are pinned per build.

## HTTP transport: `dyn Transport` & `Request` layouts (2.1.5 / task's §2) — **first pass, superseded**

> Superseded by "HTTP transport (2.1.5, second pass)" below.

**This dump does not contain the HTTP transport.** Despite the file name, grepping the 24 dumped functions finds no `Transport`, `Request`, `Method`, `HeaderMap`, `reqwest`, URL or body symbol, and no vtable or send-future decompilation. The requested field offsets therefore **cannot be extracted from this dump and are all `unverified`** — they must not be guessed. What *is* present is two transport-adjacent anchors, recorded so the next (wider) dump can start from them:

| What | VA | RVA | Evidence | For |
|:---|:---|:---|:---|:---|
| `x-super-properties` header site | `0x14fc94406` | `0xfc94406` | Prologue only (no decompiled body). `lea r8,[rip+disp]` → the string, `mov r9d, 0x12` (length 18), `mov rcx,rdi; mov rdx,rsi; call …; test al,al; jnz` — the shape of a header-map insert/lookup keyed by `"x-super-properties"` | Finding the request **header map** build site in 2.2.1 |
| `create-invite` REST builder | `0x141a251e0` | `0x1a251e0` | `FUN_141a251e0` copies five scalar/pointer args into a stack record and calls `FUN_14199fb51(ctx, "create-invite"(len 0xd), &record, handle)` via `FUN_148511201(buf,"create-invite",0xd)` | A concrete REST route builder; a hook point candidate upstream of the transport |

**`Found<HttpSend>` / `Found<HttpPoll>` anchor spec — not derivable here.** `signatures` entries for `http_send` (entry of `ReqwestTransport::send`) and `http_poll` (the `poll` slot of the response-future vtable) need the transport code, which is absent. The one usable masked anchor from this slice is the header site, offered as a *waypoint*, not as either locator:

| Entry | AOB (masked, from the 32-byte prologue) | `rip` | Resolves to |
|:---|:---|:---|:---|
| `x_super_properties_site` (RVA `0xfc94406`) | `4C 8D 05 ?? ?? ?? ?? 41 B9 12 00 00 00 48 89 F9 48 89 F2 E8 ?? ?? ?? ?? 84 C0 0F 85 ?? ?? ?? ??` | `3` | the `"x-super-properties"` string (len `0x12`) |

To close 2.1.5's transport half, the owner needs a dump sliced on transport strings instead of gateway strings — candidate seeds: `reqwest`, `content-type`, `authorization`, a URL scheme literal, or the `ReqwestTransport`/`http::` type-name strings if they survive. Until then: `dyn Transport` vtable slot order, the `Request` field offsets (`Method`, URL, `HeaderMap`, body) and the send-future `poll` layout are **unverified**.

## Gateway dispatcher ABI (2.1.6)

The dump's core: a family of per-event dispatch functions that take a client-event name and route it. Their ABI is consistent across every dumped handler (`FUN_14baeadb0`, `FUN_1474f5590`, `FUN_147171230` @ `0x147171230`, `FUN_14723e460` @ `0x14723e460`, `FUN_147250360`), which pins the handler signature, the out-pointer, and the `Result`/poll niche.

**Handler signature (Win64).** The dispatch/handler entry is `fn(ctx, name_ptr, name_len, …)`:

| Reg | Arg | Meaning | Evidence |
|:---|:---|:---|:---|
| `rcx` | `param_1` | `&mut` context / store / sret out-pointer (see below) | written through, then passed on, in every handler |
| `rdx` | `param_2` | pointer to the event-name UTF-8 bytes | compared byte-wise and by hash |
| `r8` | `param_3` | event-name length | `== 0xe`, `== 0xc`, `== 8` length guards throughout `FUN_1474f5590`, `FUN_14baeadb0` |
| `r9`, stack | `param_4`, `param_5` | the event payload handle / cursor (opaque here) | forwarded unchanged into the matched sub-handler |

Name matching is done two ways, both present: (a) a **hashed set probe** `FUN_14af99f89(key, key_len, &hash, 1)` where the seed `hash = 0x2a` is spilled to the stack before each probe (`FUN_1474f5590`), and (b) **exact comparison** against entries of a single concatenated literal via `FUN_140043e35(name_ptr, name_len, "READYGUILD_CREATECHANNEL_CREATEMESSAGE_CREATE…", prefix_index)` plus inline 8-byte immediate compares — e.g. `*name == 0x5f4547415353454d` (`"MESSAGE_"`, little-endian) followed by `*(name+6) == 0x4554414552435f45` (`"E_CREATE"`). These inline event-name immediates are the **stable anchors** for a dispatcher signature (far more stable than the prologue), analogous to gpui.md §3's string-anchor method.

**Registry seed.** `FUN_147250360` (RVA `0x7250360`) builds/queries the registry: `FUN_1470fa2e0(ctx+0x18, "GUILD_CREATEGUILD_UPDATECHANNEL_CREATERELATIONSHIP_ADD…ENTITLEMENT_DELETE", 0xc, name, ctx, …)` — i.e. the registry lives at **`ctx + 0x18`** and is seeded from one concatenated event-name blob with per-entry lengths (`0xc` = len of `"GUILD_CREATE"`). The lock byte at `ctx + 0x10` (`LOCK … *(ctx+0x10) == 0` / set to `1`) is a `Once`/borrow flag guarding first-time registry init.

**Hidden out-pointer (sret) size.** Several handlers return their result by caller-allocated out-pointer in `rcx`, confirming an sret struct, and one pins the size: `FUN_141a566c0` copies **`0x88` = 136 bytes** from the source into `param_1` (`for (i=0x88; i; i--) *dst++ = *src++`) and returns `param_1`. `FUN_141a011b0` (GUILD_CREATE) returns `void`, writes through `param_1`, then drops `param_1 + 8`. So: **sret out-pointer = `rcx`, caller-allocated; one observed payload is 136 bytes**; other handlers return smaller records — the size is per-event, not a single constant (so a hook must treat `rcx` as an out-param of handler-specific size, not assume 136).

**`Result` / poll niche on Win64.** `FUN_147250360` returns a bare `ulonglong` whose low bits are a niche-packed discriminant, not an sret `Result`: the code branches on `uVar < 4`, `uVar & 2`, `uVar & 3`, `uVar & 0xfffffffffffffffc`, writing state tags `0/1/2/3` into the returned word and into a byte at `ctx+0x10`. This is the classic Rust **niche optimization packing a small enum (≈`Poll<…>` / a `Result` with a niche) into the low 2 bits of a pointer-sized word**: states `0,1,2,3` with the pointer payload masked by `& ~3`. The recurring `0xfffffffffffffffe` stack sentinel at every function entry is the **async/drop-state discriminant** (uninit marker `-2`), confirming these dispatchers are poll functions of a generated async state machine, not plain synchronous calls. Practical consequence for 2.2: a hook that reads a dispatcher's return value must mask `& 3` for the state and `& ~3` for the payload pointer; it must not expect a two-register `(ok, payload)` `Result`.

**`Found<GatewayRegistry>` anchor spec.** Anchor on the registry-build call in `FUN_147250360`, whose prologue is dumped, and verify by the `ctx+0x18` registry offset and the seed-blob reference:

| Entry | AOB (masked, from the 32-byte prologue) | `rip` | Note |
|:---|:---|:---|:---|
| `gateway_registry` (`FUN_147250360`, RVA `0x7250360`) | `55 56 57 48 83 EC 30 48 8D 6C 24 30 48 C7 45 F8 FE FF FF FF 48 89 D6 48 89 CF B1 01 31 C0 F0 0F` | — | prologue ends in `F0 0F…` = the `lock cmpxchg` on the `ctx+0x10` init flag; confirm by the `ctx+0x18` registry store and the `"GUILD_CREATE…ENTITLEMENT_DELETE"` seed-blob xref |

A more build-stable dispatcher anchor than any prologue is the inline event-name immediate pair `48 B8 4D 45 53 53 41 47 45 5F` (`mov rax, "MESSAGE_"`) near a `… "E_CREATE"` compare; recommend deriving the committed signature from that, per the string-anchor rule.

**Outgoing gateway send (plan open-question 3 / 2.2.4).** Not found in this dump — every dumped function is on the **inbound** (server→client dispatch) path. Whether an in-process client→server send function exists is **unverified**; needs a dump sliced on outbound opcodes or the gateway socket write. Likewise **READY handling** (open-question 4): `READY` appears only as the first entry of the inbound seed blob (`"READYGUILD_CREATE…"`), so on this evidence READY is dispatched through the same registry as other events, but whether an *additional* out-of-band READY path exists is **unverified**.

## HTTP transport (2.1.5, second pass, 2026-11-26)

This replaces the "largely unverified" section above, which is kept as a record of the first pass. Same build `0.1.0.2208`. All addresses here are **RVAs**. Method: static only, on the installed `Discord.exe` (a cross-reference index over `.text`, `.rdata`, `.data` and `.pdata`, then headless Ghidra on a copy of the local project). Phoenix was not run, so **nothing here is confirmed at run time**. "Verified" means read from the code; "inferred" means the best reading of it.

**Anchors that work.** The binary keeps Rust source paths and module names (`…/crates/http/src\transport.rs`, `…/crates/gateway/src\send_budget.rs`, `discord_http::transport::reqwest_transport`). They are reached through `&str`, `Location` and tracing metadata structures, not by a direct `lea` to the text.

**Why the first dump missed the transport.** It searched mostly for gateway strings, and the three call targets in the local dump script (`handle_alloc_error`, `HeaderMap::try_grow`, `drop_glue<HeaderMap>`) are the addresses of those symbols in `gpui-reference.exe`, not in `Discord.exe`. The local Ghidra project is also only partly analysed: many functions are not defined.

### Transport vtable

The same table is emitted twice, at `0x162eb590` and `0x162efa50`. The link to `reqwest_transport` is verified: the function in slot `+0x38` is used by that module's tracing metadata.

| Offset | Value | What |
|:---|:---|:---|
| `+0x00` | `0x078b5b20` | drop |
| `+0x08` | `0x50` | size of `self` |
| `+0x10` | `8` | alignment |
| `+0x18` | `0x07923400` | **`send`** |
| `+0x20` | `0x07923220` | clones the `Arc` at `self+0x38` |
| `+0x28`, `+0x30` | `0x045aec50` | the same function in both (not studied) |
| `+0x38` | `0x07923230` | builds a fresh connection pool |

`send` takes `self` in `rcx` and a pointer to the request in `rdx`, and returns a boxed future. It uses the client at `self+0x38`; for a request with `accept-encoding: identity` it takes a second pool reached through `self+0x40`. The other fields of `self` are unverified, and so are the return registers.

**The future and its `poll`.** `send` boxes a `0x618`-byte future (allocation in `0x0fe0364a`). Its vtable is at `0x17397a80`: drop `0x0fe17d60`, size `0x618`, alignment 8, `poll` `0x0ff32050`. The `.rdata` slot to swap for 2.2.2 is **`0x17397a98`**, the only pointer to that function. The function reaches `reqwest`'s `response.rs`. The layout of the `poll` output (status, headers, body of the response) is **unverified** and is still needed for `on_response`.

### Request layout (as read by `send`)

| Offset | Size | Field | Confidence | Evidence |
|:---|:---|:---|:---|:---|
| `+0x00` | `0x60` | `http::HeaderMap` | verified | a header is looked up in it and compared with `identity`; the block is handed to the request builder as headers |
| `+0x60` | 8 | body tag: `0` none, `1` `bytes::Bytes`, `2` and `3` other | tags 0 and 1 verified; 2 and 3 not decoded | branch on this word; tag 1 stores four words as the builder's body |
| `+0x68` | `0x20` | `bytes::Bytes` when the tag is 1 | verified; order of its four words unverified | same |
| `+0x98` | `0x18` | URL `String` (capacity, pointer `+0xa0`, length `+0xa8`) | verified | pointer and length go into URL parsing, then the string is dropped |
| `+0xb0`, `+0xb8` | 8 + 4 | timeout: seconds and nanoseconds; `0xffffffff` in the second means none | verified | passed to the builder's timeout only when set |
| `+0xc0` | `0x18` | method | **inferred** | the other 24-byte argument of the request constructor |
| `+0xd8` … `+0xef` | `0x18` | an optional string-like value, tested through `+0xe0` | unverified | checked before the request is built |

The request goes by pointer and its fields are moved into the builder, so the callee most likely owns it (inferred). Replacing a body means building a new `Bytes` with the client's allocator; the `Bytes` vtable it needs is not studied yet.

**A second HTTP path.** `0x096082a0` is the `poll` of another future (`0x798` bytes, 104-byte request), behind the trait vtable `0x16e9f3f0` (`self` is 8 bytes; `+0x18` `0x0dc49b40`). Its strings and source paths belong to CDN downloads. A hook on `reqwest_transport` will probably not see that traffic (inferred).

### Allocator

| Shim | RVA | Arguments | Evidence |
|:---|:---|:---|:---|
| `__rust_alloc` | `0x0456d100` | `rcx` size, `rdx` align → pointer or null | confirms the first pass; 11,804 call sites |
| `__rust_dealloc` | `0x0456d150` | `rcx` pointer, `rdx` size (`r8` align passes through, inferred) | subtracts the size from the allocation counter next to the one `__rust_alloc` checks; 28,014 call sites |
| `realloc` (candidate) | `0x0456d190` | `rcx` pointer, `rdx` old size, `r8` align, `r9` new size | shape only; 303 call sites |

All three keep an allocation counter, so a hook has to allocate and free through them, not through the allocator under them.

### Signatures and prologues

Each pattern matches **exactly once** in `.text` of this build. None is checked on a second build, so none is added to `signatures/` yet (2.2.9). In every one, the first 5 bytes or more are whole instructions with no RIP-relative operand, enough for a 5-byte relative jump. `send` has 19 such bytes (the pushes and `sub rsp, imm32`). Control Flow Guard is still to be tested.

| Entry | RVA | AOB |
|:---|:---|:---|
| `http_send` | `0x07923400` | `55 41 57 41 56 41 55 41 54 56 57 53 48 81 EC 58 0C 00 00 48 8D AC 24 80 00 00 00 48 C7 85 D0 0B 00 00 FE FF FF FF 48 89 CE 4C 8B BA B0 00 00 00` |
| `http_send_poll_fn` (the function; `http_poll` is the slot) | `0x0ff32050` | `55 41 57 41 56 41 55 41 54 56 57 53 48 81 EC 18 0A 00 00 48 8D AC 24 80 00 00 00 48 C7 85 90 09 00 00 FE FF FF FF 4D 89 C6` |
| `rust_alloc` | `0x0456d100` | `56 57 48 83 EC 28 48 89 D7 48 89 CE E8 ?? ?? ?? ?? 84 C0 74 26 48 8D 0D ?? ?? ?? ?? 48 89 FA 49 89 F0 E8 ?? ?? ?? ?? 48 85 C0 75 11 48 8D 0D ?? ?? ?? ?? 48 89 F2 E8 ?? ?? ?? ?? 31 C0 48 83 C4 28 5F 5E C3 CC` |
| `rust_dealloc` | `0x0456d150` | `56 48 83 EC 20 48 89 D6 48 89 CA 48 8D 0D ?? ?? ?? ??` |
| `gateway_send_encode` | `0x0e1070d0` | `55 56 57 48 81 EC D0 01 00 00 48 8D AC 24 80 00 00 00 48 C7 85 48 01 00 00 FE FF FF FF 48 89 D7 48 89 CE 48 8D 0D ?? ?? ?? ??` |
| `gateway_send_budget` | `0x0e812f50` | `56 57 53 48 83 EC 20 4C 8B 49 18 4D 85 C9 74 59` |

The `http_poll` entry that `hooks/found.rs` asks for is an `.rdata` slot. The table format resolves matches in `.text` only, so the slot has to be reached through code that refers to the vtable (a `rip` entry), not by an AOB on the slot.

## Gateway: outgoing send and READY (2.1.6, second pass, 2026-11-26)

Same method and the same limit: static only.

**Outgoing send exists** (plan open question 3). `0x0e1070d0` builds an outgoing frame: `rcx` is the output, `rdx` points to a command enum. It writes the key `op` and picks the opcode by variant; `0x0e1039a0` builds the payload. The variant is `tag − 2` for a first word above 1, and variant 1 for 0 or 1.

| Variant | 0 | 1 | 2 | 3, 4 | 5 | 6 | 7–11 | 12 | 13 | 14 | 15 |
|:---|:--|:--|:--|:--|:--|:--|:--|:--|:--|:--|:--|
| `op` | 3 | 4 | 5 | 8 | 13 | 37 | 18–22 | 39 | 34 | 41 | taken from the command (byte `+0x50`) |

The numbers agree with known Gateway opcodes (3 presence, 4 voice state, 8 request guild members, 18–22 streams, 37 guild subscriptions), which supports the reading. It has four call sites: two in the connection loop `0x071e5430` and two in `0x07851b30` ("gateway: background request dropped"). Opcodes 1, 2 and 6 (heartbeat, identify, resume) are **not** produced here; where they are sent is unverified. The type of the output and where the frame reaches the socket are unverified too, and 2.2.4 needs both: a hook here receives a typed command, not JSON.

**Send budget.** `0x0e812f50` keeps a sliding 60,000 ms window of send times. All 13 call sites are in the connection loop. The meaning of its return value is unverified. Anything a hook adds to the socket should be counted against this budget.

**READY** (open question 4). The connection loop compares the event name with `READY` (length 5) at four places: `0x071e739a`, `0x071eb542`, `0x071ecb9c`, `0x071ee2df`. So the loop treats `READY` specially. Whether its payload also goes through the event registry, or is applied only here, is **unverified**.

**Still open for 2.1.6.** The address of the registry table and the layout of its entries, which the task's "done when" asks for, were not established, and the first-pass claims in "Gateway dispatcher ABI" were not re-checked. The WebSocket transport's connect futures are reached through the vtable `0x162d3668`.

# Part 2. Proxy, gateway, degradation (2.1.3, 2.1.4, 2.3.7)

## Before you start

- **Risk.** These steps run a modified network path against a live account. Client modification and traffic interception break Discord's Terms ([`TERMS.md`](../../../TERMS.md)). Use an account you can afford to lose.
- **Secrets.** Captured traffic contains the account token and personal data. Keep captures in a folder outside the repository and delete them when the findings are written down.
- **Trusted certificates.** The mitmproxy CA, unlike PhoeCord's, has no name constraint: while it is trusted, whoever holds its key can impersonate any site to you. Remove it as soon as the CA steps are done.
- **One client.** Quit Discord completely (tray icon too) before every launch. A second start hands over to the running process, which keeps its old environment.

Tools: a built `phoecord`, [mitmproxy](https://mitmproxy.org) (`winget install mitmproxy.mitmproxy`), and for the Linux steps `ss`.

Record the build first. With the loader installed, `%LOCALAPPDATA%\PhoeCord\loader.log` has the line `client build: version … .text sha256 …`. Without it:

```powershell
$exe = (Get-Process Discord* | Select-Object -First 1).Path   # while the client runs
(Get-Item $exe).VersionInfo.FileVersion
Get-FileHash $exe -Algorithm SHA256
```

| Fact | Value |
|:---|:---|
| Date, OS | 2026-11-25, Windows 11 25H2 (26200) |
| Phoenix version | file 0.1.0.2208; release `0.1.0-dev.20261123093910.gb71ec80`, channel `release/phoenix_desktop`, client build 678271 |
| Executable SHA-256 | `f4186cf28cb5289c0e6764de11eef8f91cb205b72284050582aa29b3c0e5ca33` |
| Signature | valid, Discord Inc. |
| Executable | `%LOCALAPPDATA%\DiscordPhoenix\app\Discord.exe` (the folder has no version in its name) |

The client logs to `%LOCALAPPDATA%\DiscordPhoenix\logs\libdiscord.log`, one JSON object per line; TLS failures show up there. Redact before quoting it.

## Proxy behavior

The questions: does Phoenix honour `HTTPS_PROXY`, does it honour the system proxy, does it trust the system certificate store, and does it pin. Task 2.1.8 picks the proxy reach option from the answers.

### How to tell where a connection went

Run this while the client is connected. A remote address of `127.0.0.1` on the proxy's port means that connection used the proxy; a public address on port 443 means it went around.

```powershell
$ids = (Get-Process Discord*).Id
Get-NetTCPConnection -State Established -OwningProcess $ids |
  Where-Object RemotePort -in 443, 8080, 18463 |
  Select-Object OwningProcess, RemoteAddress, RemotePort
```

Linux: `ss -tnp | grep -i discord`.

QUIC (UDP) would not appear here and would not pass an HTTP proxy. Check `Get-NetUDPEndpoint -OwningProcess $ids` as well; voice uses UDP too, so look before joining a call.

### Step 1. `HTTPS_PROXY` and `--proxy-server`

Start with the environment variable alone. `phoecord launch` also passes `--proxy-server`, which would hide which of the two worked.

```powershell
mitmweb --listen-port 8080          # terminal 1
```

```powershell
$env:HTTPS_PROXY = 'http://127.0.0.1:8080'   # terminal 2
Start-Process 'C:\path\to\Phoenix\Discord.exe'
```

Linux: `HTTPS_PROXY=http://127.0.0.1:8080 ./Discord`.

mitmproxy's list shows each host the client asks for, even when the TLS handshake then fails. A request arriving here answers the question; the certificate is step 3.

If nothing arrives, repeat with `https_proxy`, then `ALL_PROXY`, then the command-line flag `--proxy-server=http://127.0.0.1:8080`.

**Result.** With `HTTPS_PROXY`, `HTTP_PROXY` and `ALL_PROXY` all set (checked to reach a child process started the same way), nothing arrived and the client connected directly. With `--proxy-server` every TCP connection went to the proxy: `discord.com` and `status.discord.com` (ALPN `h2`, `http/1.1`) and `remote-auth-gateway.discord.gg` (no ALPN). A tunnel that decrypts nothing was enough for this step.

### Step 2. System proxy

Close the terminal that set `HTTPS_PROXY`, or run `Remove-Item Env:HTTPS_PROXY`.

```powershell
$k = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
Get-ItemProperty $k | Select-Object ProxyEnable, ProxyServer, AutoConfigURL   # write these down
Set-ItemProperty $k ProxyServer '127.0.0.1:8080'
Set-ItemProperty $k ProxyEnable 1
```

Start Phoenix from the Start menu and watch mitmproxy. Then restore the values you wrote down (`Set-ItemProperty $k ProxyEnable 0` if the proxy was off).

If this fails, the client may read the WinHTTP setting instead (elevated shell): `netsh winhttp show proxy`, `netsh winhttp set proxy 127.0.0.1:8080`, and afterwards `netsh winhttp reset proxy`.

Linux: `http_proxy` and `https_proxy` in the environment; on GNOME also the system proxy setting.

### Step 3. System certificate store

Use whichever method of step 1 or 2 delivered traffic (on this build: `--proxy-server`). First without any added CA: every intercepted handshake must fail. If requests succeed, the client does not verify certificates; record that and tell the owner.

Then PhoeCord's own CA, which is what the fallback uses:

```powershell
phoecord trust                       # CurrentUser\Root
$env:PHOECORD_LOG = 'phoecord=debug'
phoecord run                         # 127.0.0.1:18463
```

```powershell
Start-Process 'C:\path\to\Phoenix\Discord.exe' -ArgumentList '--proxy-server=http://127.0.0.1:18463'
```

| `phoecord run` shows | Meaning |
|:---|:---|
| `gateway connected (…)` | The proxy is used and the CA is trusted |
| `discord.com:443: …` with a TLS alert such as `UnknownCA` | The proxy is used, the certificate is refused |
| Nothing | No intercepted host came here: compare the hosts in step 1 with the `intercept` list in `config.toml` |

The proxy speaks HTTP/1.1 only. If the client requires HTTP/2, record the error.

**Result without the CA trusted.** `phoecord run` showed `discord.com:443: received fatal alert: UnknownCA`; the client logged `rustls_platform_verifier::verification::windows` / `invalid peer certificate: UnknownIssuer`. So the client verifies certificates, through the Windows verifier. The run with the CA trusted is not done.

### Step 4. Bundled roots or pinning

Do this only if step 3 refused PhoeCord's CA. Repeat step 3 with mitmproxy's CA, to rule out the name constraint:

```powershell
certutil -user -addstore Root "$env:USERPROFILE\.mitmproxy\mitmproxy-ca-cert.cer"
# ... launch through port 8080, look, then remove it:
certutil -user -delstore Root mitmproxy
```

If mitmproxy's CA works and PhoeCord's does not, the client's verifier rejects something about our certificate (name constraints are the first suspect).

If both are refused, **that alone does not prove pinning.** A client with its own root set (for example the `webpki-roots` crate) refuses a system-trusted CA too. The two differ in what 2.1.8 can do: a root set can be extended in-process (option 3), a pin cannot be satisfied by any CA of ours. Look for the TLS stack's crate paths, which Rust binaries often keep in panic messages:

```bash
grep -a -o -E '(rustls|rustls-platform-verifier|rustls-native-certs|webpki-roots|native-tls|schannel|reqwest|hyper-util)-[0-9]+\.[0-9]+\.[0-9]+' Discord.exe | sort -u
```

A name found is evidence that the crate is linked; a name not found proves nothing. Record the output (crate names and versions only, no other bytes of the binary). Telling a pin from a root set for certain needs the verifier located in the binary (with 2.1.5).

Afterwards: `phoecord untrust` if this machine does not otherwise run PhoeCord.

### Step 5. Endpoints

With a working setup, use the client for a few minutes (open channels, send a message, upload a file, open settings) and list which hosts went through the proxy and which connected directly.

### Results

| Question | Windows | Linux |
|:---|:---|:---|
| `HTTPS_PROXY` honoured | **no** (nor `HTTP_PROXY`, `ALL_PROXY`) | not run |
| `--proxy-server` honoured | **yes** | not run |
| System proxy honoured | not run; the log has a `net::proxy` line about auto-detect and "manual settings" | not run |
| Verifies certificates | **yes**, `rustls-platform-verifier` (Windows) | not run |
| PhoeCord CA in the system store accepted | not run | not run |
| mitmproxy CA in the system store accepted | not run | not run |
| TLS crates seen | `rustls` 0.23.46, `rustls-platform-verifier` 0.7.1, `rustls-native-certs` 0.8.5, `aws-lc-rs` 1.18.2; no `webpki-roots` path | not run |
| HTTP/2 or QUIC required | not run; ALPN offers `http/1.1`, no UDP at the login screen; `h2` 0.4.20 and `quinn` 0.11.9 are linked | not run |
| Hosts through the proxy | signed out: `discord.com`, `status.discord.com`, `remote-auth-gateway.discord.gg` | not run |
| Hosts that bypass it | signed out, with the flag: none over TCP | not run |

### What the answers mean for 2.1.8

| Proxy setting | System CA | Option (`ARCHITECTURE.md`, "Phoenix and the proxy") |
|:---|:---|:---|
| Honoured | Accepted | 1: nothing to build |
| Ignored | Accepted | 2: the loader sets the proxy |
| Honoured | Refused, own root set | 3: the loader adds our CA to the process roots |
| Ignored | Refused, own root set | 2 **and** 3: the options are not exclusive |
| Any | Refused because of a pin | None of the three: the proxy cannot be the fallback, which needs an owner ruling |

Options 2 and 3 are hooks, so they need signatures for each build, the same thing whose absence makes the proxy the fallback. A fallback that depends on them does not cover an unknown build; the ruling for 2.1.8 has to say so.

### Later results (reported in PR #104, not yet written into the steps above)

Reported by Kennurken in a [comment on PR #104](https://github.com/Nanda070/phoecord/pull/104) after the last commit (same build 0.1.0.2208, Windows 11). Where this and the tables above disagree ("not run"), this is newer.

- **Proxy:** the Windows system proxy is honoured.
- **CA:** with PhoeCord's CA trusted in `CurrentUser\Root` it is accepted on `discord.com` and `gateway.discord.gg`, over HTTP/1.1; no pin seen on those hosts.
- **Bypass:** error reporting (`o64374.ingest.sentry.io`) goes around the proxy.
- **For 2.1.8:** row 1 of the table above applies and needs no hook (`phoecord launch` already passes the flag). The ruling is the owner's and is not recorded yet.
- **Gateway:** JSON with `zstd-stream`; decodes with the current codec.
- **Limit:** that account is refused after sign-in ("This app isn't available for your account"); the gateway reaches `READY` first. Nothing was changed in the traffic and no bypass was tried. Fixtures, the event comparison and the endpoints beyond that screen need an account the client accepts. Linux is not run.

## Gateway wire format

This section matters for the proxy fallback only: in-process, the registry hands out decoded JSON ([`phoenix-desktop.md`](../../research/phoenix-desktop.md) §3.2).

### Encoding and compression

With `phoecord run` working (step 3), the answer is the line it prints for each connection:

```
gateway connected (Etf, Zstd)
```

`phoecord-proxy/src/codec.rs` reads `encoding` (`json`, `etf`) and `compress` (`zlib-stream`, `zstd-stream`, or none) from the gateway URL. Anything else prints `unknown gateway …; passing the gateway through untouched`, and that line is the finding: it names what the codec lacks. Also note a connection that is logged as connected but then fails to decode: the parameters may be familiar while the framing is not.

### Capture

With a CA the client accepts, save the server's frames with this addon. It skips client frames on purpose: `IDENTIFY` and `RESUME` carry the token. Save it outside the repository as `gateway_capture.py`:

```python
"""mitmproxy addon: raw server -> client gateway frames, one JSON line each."""
import base64, json, os, pathlib

OUT = pathlib.Path(os.environ["PHOENIX_CAPTURE"])


class Capture:
    def websocket_message(self, flow):
        host = flow.request.pretty_host
        if not (host == "gateway.discord.gg" or host.startswith("gateway-")):
            return
        msg = flow.websocket.messages[-1]
        if msg.from_client:
            return
        line = {"path": flow.request.path, "text": msg.is_text,
                "data": base64.b64encode(msg.content).decode()}
        with (OUT / f"{flow.id}.jsonl").open("a", encoding="utf-8") as f:
            f.write(json.dumps(line) + "\n")


addons = [Capture()]
```

```powershell
$env:PHOENIX_CAPTURE = "$env:USERPROFILE\phoenix-capture"
New-Item -ItemType Directory -Force $env:PHOENIX_CAPTURE
mitmdump --listen-port 8080 -s gateway_capture.py
```

Start the client after mitmdump: stream compression keeps one context per connection, so a capture that misses the first frame cannot be decompressed. In the client, wait for it to load and send one message, then quit.

Start Phoenix with `--proxy-server=http://127.0.0.1:8080`.

Run the same capture against today's Electron client (`Discord.exe --proxy-server=http://127.0.0.1:8080`) with the same account and actions, for the comparison.

### Fixtures

`tests/fixtures/phoenix/` gets at least `HELLO`, `READY` and `MESSAGE_CREATE`, decoded. They are **rewritten, not redacted**: keep keys, nesting and value types; replace every string, every snowflake (including snowflakes used as map keys) and every number that identifies something with invented values. Delete nothing from the shape. `READY` carries the email, phone, session ids, resume URL, analytics token, settings, relationships and server names; none of it may reach the repository.

Decoding the capture and rewriting it is the second half of 2.1.4. It is not written yet, because it depends on the encoding found above.

### Event shapes

For each event name, compare the set of key paths and value types between the two captures. Key paths contain no personal data once snowflake keys are replaced.

### Results

| Question | Phoenix | Electron today |
|:---|:---|:---|
| Encoding | not run | not run |
| Compression | not run | not run |
| Gateway version (`v=`) | not run | not run |
| Other URL parameters | not run | not run |
| Decodes with the current codec | not run | not run |
| Events only on this client | not run | not run |
| Fields added or removed | not run | not run |

A hint, not a result: the executable contains the strings `encoding=json`, `zstd-stream` and `zlib-stream`; `encoding=etf` was not found.

## Degradation

Task 2.3.7. Scenarios 1 and 2 need the locators (2.2.5) and the in-process transport (2.2.7); until then only what the loader does today can be observed. The decision behind them (which entry points and features stay on) is already tested with fake locator results in `phoecord_loader::plan`. Install it with `phoecord setup --loader` and read `%LOCALAPPDATA%\PhoeCord\loader.log`.

| # | Scenario | How to produce it | Pass when | Result |
|:---|:---|:---|:---|:---|
| 1 | Unknown build | No table for this build in `%LOCALAPPDATA%\PhoeCord\signatures\` (an empty folder, or only other builds) | Log: `unknown client build: UI layer stays off, network plugins unaffected`; the client runs; network plugins work through the proxy | not run |
| 2 | One signature missing | A table for this build with one pattern that matches nothing | Log: `signature <name>: no match; its feature stays off`; only that feature is off | not run |
| 3 | Electron client | The loader beside today's `Discord.exe` | No hooks; the client behaves as without the loader; no crash over a normal session | not run |

For scenario 2, `signatures\broken.toml` with the version from the `client build:` log line:

```toml
[build."0.0.0"]   # replace with the logged version
missing_on_purpose = { aob = "DE AD BE EF DE AD BE EF DE AD BE EF" }
```

In scenario 3 the loader today does not tell Electron from Phoenix: it finds no signatures and leaves everything off. Whether that is enough, or the loader must recognise Phoenix first, is decided once 2.1.2 shows what identifies it.

## Open questions (carried to 2.1.5–2.1.7)

- Does the observed `SetDefaultDllDirectories` call actually exclude the application directory before `version.dll` would be probed? Needs an empirical sideload test or a debugger breakpoint; this read-only PE pass cannot answer it.
- Is Control Flow Guard (`GUARD_CF`, confirmed above) enforced strictly enough to break an inline detour that doesn't target a CFG-valid entry? Needs a prototype hook test (2.1.5/2.1.6).
- How does `modules/state.json` get populated during a real update, and does the main `app\Discord.exe` itself update in place or move to a new path? Not observed on this fresh install; revisit after an actual Phoenix auto-update.
- `DiscordSystemHelperPhoenix` runs from `C:\Program Files\Common Files\Discord\DiscordPhoenix\`, outside `%LOCALAPPDATA%` — the installer's Phoenix discovery (2.1.1/2.2.6) should account for this second location, not just the per-user app folder.
- **HTTP transport.** `send`, the vtable, the request layout and the future's `poll` slot are found (second pass). Open: the response layout in the `poll` output, body tags 2 and 3, the order of the words inside `Bytes`, and everything at run time.
- **Allocator.** `__rust_dealloc` is found (second pass). Open: a run-time check before body replacement is enabled.
- **Gateway.** The outgoing encoder is found and the connection loop does treat `READY` specially (second pass). Open: where heartbeat, identify and resume are sent, whether the `READY` payload skips the registry, and the registry table's address and entry layout (2.1.6).
- **2.1.7 is not closed by this note.** The loading-path decision (sideload vs launcher) and the hook-timing prototype are a build-and-test task, not documentation; the CFG-enforcement and `SetDefaultDllDirectories` questions above still gate it.
## Gateway registry: no fixed address (2.1.6, third pass, 2026-11-26)

Answers the task's "done when" differently than expected: there is no static table to give an address for.

**`gateway_registry_build`** (RVA `0x7250360`, labeled in the Ghidra project) is the function from the first/second pass: `rcx`=ctx, `rdx`=seed name pointer. `ctx+0x10` is a `Once`/lock byte (`lock cmpxchg`); `ctx+0x18` holds the registry once built. On first use it calls:

**`gateway_registry_insert`** (RVA `0x70fa2e0`, labeled): takes `ctx` (`param_1`), the registry pointer at `ctx+0x18` region, the seed blob, and a length (`param_4`, default 5 if negative). Decompilation shows classic Rust B-tree node traversal/insertion:
- node stride: `0x31e8` bytes per node
- per-node count/length field at node offset `+0x31e2` (a `u16`)
- a child/sibling pointer at node offset `+0x3180`
- the walk chases `*(node + 0x31e8)` through up to 8 levels before falling into the search loop, matching `BTreeMap`'s internal node-array-of-children layout, not a flat array.

So: **the registry is a `BTreeMap`-shaped structure, built once per `ctx` instance at runtime from the seed blob, not a static table at a fixed RVA.** The address that matters for hooking is not this structure at all — it's the per-event dispatch function pointers it ultimately resolves to (already covered by "Gateway dispatcher ABI" above). 2.2.3's detours should target those dispatch entries directly (as the first-pass ABI notes describe), not try to patch this tree.

## Hook targets now labeled in the Ghidra project (2.2.1, 2026-11-26)

Ran against the real project (not a copy) via headless Ghidra, `-commit` with the comment `LabelTargets: name the confirmed 2.1.5/2.1.6 hook targets`. Named symbols, each with a comment (see `tools/LabelTargets.java` if kept, or re-derive from this file):

| Symbol | RVA |
|:---|:---|
| `http_send` | `0x7923400` |
| `http_send_poll` | `0xff32050` |
| `rust_alloc` | `0x456d100` |
| `rust_dealloc` | `0x456d150` |
| `rust_realloc_candidate` | `0x456d190` |
| `gateway_registry_build` | `0x7250360` |
| `gateway_registry_insert` | `0x70fa2e0` |
| `gateway_send_encode` | `0xe1070d0` |
| `gateway_send_budget` | `0xe812f50` |
| `gateway_connection_loop` | `0x71e5430` |

**Still open for 2.2.1:** the "done when" also asks for a recorded reference-build comparison. A Version Tracking session (`VT_gpui-reference.exe_Discord.exe`) already exists in the project from earlier work, but its match/accept counts could not be read through headless scripting this round — `DomainFile.getDomainObject` on the VT session kept returning `IOException: domain object(s) are busy/locked` or (read-only) `Versioned destination file must be checked-out for update`, even with no Ghidra GUI process running and no stale `.lock` files found. Likely a headless-mode limitation opening a second DomainObject (the VT session) alongside the one `-process` already opened (`Discord.exe`). Whoever continues this task should just open the project in the Ghidra GUI and read the Version Tracking window directly — much simpler than fighting the headless API for this one query.

## Competitive note: the reference mod (third-party mod, the mod's site) — 2026-11-26

Not part of any numbered task; recorded because it corrects an earlier wrong inference and gives real validation of our own approach. Static string analysis only, of the owner's own locally-built/downloaded copies of `<mod>.exe` and `phoenix.dll` (both unsigned, no version metadata — normal for this kind of tool); nothing was executed.

**Correction to this file's earlier claim.** The "Install layout" section above says the `<mod>/debug-shell-token` file in the Phoenix data folder "confirms Phoenix is derived from that mod". **That's wrong.** `debug-shell-token` is literally the reference mod's own local HTTP control-panel auth token (same model as our `dev-token`); the routes string in `phoenix.dll` lists it directly next to `GET /status`, `GET /plugins`, etc. The folder is something the reference mod (a third-party mod, already pointed at this machine's Phoenix install) created, not evidence about Phoenix's own internal naming. The public repo's redacted copy repeats this same wrong claim; not fixed there either, per the owner's call (2026-11-26) to leave it as is for now.

**the reference mod architecture, for comparison:**
- Plugins are `.js` files run in an embedded QuickJS engine (`rquickjs`), wrapped as `(function (phoenix) { ... })`; the `phoenix` global is their `Host` equivalent, with at least `.gateway` (hook registration) and `.dispatch(...)`.
- Much wider plugin capability than ours by design: `fetch()` with cookie read/write, native GPUI dialogs, `/eval` in the local control panel runs arbitrary JS directly in the runtime. No manifest/rights model visible in strings.
- Crate layout: `crates/inject` (the injector — `CreateProcessW`, `VirtualAllocEx`, `WriteProcessMemory`, `QueueUserAPC`, `ResumeThread`, `CreateToolhelp32Snapshot`/`Module32First/NextW`/`OpenProcess`), `crates/loader`, `crates/hook` (`image.rs`, `pattern.rs` — an AOB engine with the same `?`/`??` mask format as our `signatures/*.toml`), `crates/runtime` (+ `js/hooks.rs`, `js/intercept.rs`, `gateway.rs`, `discord.rs`, `remote.rs`), `crates/runtime-desktop` (`accessories.rs`, `badges.rs`, `context_menu.rs`, `emoji.rs`, `gpui.rs`, `modal.rs`, `settings.rs`, `staff.rs`, `js/native.rs`, `js/ui.rs`), `crates/ui-desktop` (the local control-panel server/UI).
- **Injection, not sideload.** `crates/inject` uses `CreateProcessW` (presumably `CREATE_SUSPENDED`) + `VirtualAllocEx`/`WriteProcessMemory` + `QueueUserAPC` + `ResumeThread` — exactly our plan's "launcher" option for 2.1.7, word for word. The string `Discord.exestand_in.dll` names their payload DLL `stand_in.dll`; `Discord.exe` does **not** statically or delay-import a DLL by that name (checked against our own import-table finding), so this is loaded by `LoadLibraryW` from their own injected code, not picked up via DLL search order. **This points 2.1.7 toward the launcher/injection option over passive `version.dll` sideload.**
- **Confirms our hook targets are real and hookable.** Panic messages `discord desktop: send_detour panicked` and `discord desktop: poll_detour panicked` (in `crates/runtime-desktop/src/discord.rs`) show the reference mod already detours both `send` and the response `poll` — the exact same two functions this file's second pass independently found (`http_send`, `http_send_poll`). Strong confidence those addresses and the detour approach are sound.
- **Timing/guard pattern:** every detour checks a global `INSTALLED` flag first (`"send_detour only runs after INSTALLED is set"`, same for `poll_detour`, `media_fetch_detour`) and no-ops until it's set, rather than racing to install before the first request. Worth considering for our own 2.1.7/2.2.2 instead of a hard "before first request" requirement.
- **No Control Flow Guard countermeasures found in strings** — consistent with CFG not actually blocking a simple inline detour in practice, but not proof either way.
- **Hooked UI/data points, by log-line name** (map directly onto our Phase 2.3/1.2 tasks): `desktop accessories: hooked message body tint @ ` (MessageLogger tint, 2.3.4), `desktop accessories: hooked same-client optimistic delete @ ` (2.3.6), `desktop context menu: hooked MessageContextMenu @ ` (2.3.5), `desktop modal: hooked Settings layer @ ` / `desktop settings: hooked section render @ ` / `desktop settings: page 24 visibility unlocked` (2.3.3 — they relabel/unlock an existing native settings page rather than add a new top-level tab), `desktop badges: hooked libdiscord_media::fetch @ ` (badges), `emoji check: hooked @ `. None of this gives us addresses (own binary, own build) — it's architecture/target confirmation only.
- **Access gate.** Strings `<MOD>_GATE_ONLY: only the access gate is open`, `(phoenix could not open the access gate: `, `<mod>-init` strongly suggest the reference mod can programmatically open/pass the access gate. **We are not doing this** — `docs/phase-2/AGENTS.md`'s "No access-gate bypass" rule stands; noted here only so nobody rediscovers the same idea independently without knowing it crosses that line.

## GPUI theme global and message-row view (2.3.1, 2.3.4) — 2026-11-27

Static, read-only string-and-byte analysis of the installed `Discord.exe` (`%LOCALAPPDATA%\DiscordPhoenix\app\Discord.exe`, file version `0.1.0.2208`, SHA-256 `f4186cf28cb5289c0e6764de11eef8f91cb205b72284050582aa29b3c0e5ca33` — the same build and hash as Part 1 above). Method: `strings -a -n 6` over the whole file for type-name/panic candidates (same idea as the "build fingerprint" search in `docs/research/gpui.md`'s own method section, just run against Phoenix instead of the reference build), then a small from-scratch PE/byte scanner (parses the optional header and section table, scans `.text` for `lea`/`mov` RIP-relative references the same way `locators::index::CallIndex` does — not Ghidra, no decompilation, nothing executed). Scripts are local only, not committed (same rule as the Ghidra project).

### `mana_gpui::theme::ManaTheme`: the theme global (2.3.1)

`gpui.md` predicted the shape (`cx.global::<T>()`, panicking `"no state of type {} exists"` on a miss) but had no Phoenix-specific name. Found it: the string `mana_gpui::theme::ManaTheme` (27 bytes) occurs exactly once in `.rdata`, at RVA `0x165c6c28`. Right next to it in the strings dump: the literal panic halves `"no state of type "` / `" exists"` and the source path `external/+desktop_crates+ld_desktop_src/misc/incubator/libdiscord/desktop/vendor/gpui-pre/src\app.rs` — confirming it is read through Phoenix's own vendored GPUI fork ("gpui-pre"), at the same place Zed's `App::global` lives.

**The accessor.** Exactly one `.text` site loads that string's address: a `lea rax, [rip+disp]` at RVA `0x939b414`, building a `(ptr, len=0x1b)` pair that feeds straight into a panic-format call — the classic "format the missing-type message" tail. Walking back from there (`.pdata` gives the enclosing function's bounds): the function is `[0x939b2c0, 0x939b467)`, and near its start it does

```
cmp qword [rcx+0x4d0], 0
je  <the panic tail at 0x939b414>
```

So `rcx` (the function's own first argument — unmodified since entry) is checked at `+0x4d0` for "not yet set", matching the shape of a generic, monomorphized `fn global<T>(&self)`.

**Not a fixed address.** This exact prologue-through-check byte sequence is **not unique**: it matches 12 times in `.text`, 8 of them laid out back-to-back exactly `0x1b0` bytes apart (`0x939b2c0`, `0x939b470`, `0x939b620`, …) — one compiled copy per monomorphized `T`, byte-identical except for which type's name the cold tail cites. So `+0x4d0` is **not** a static offset into a fixed Phoenix struct holding `ManaTheme` specifically; it is almost certainly the generic presence/tag check of whichever per-`T` hash-table slot a `TypeId`-keyed lookup resolved earlier in the function (same slot layout for every `T`, found at a different place each time). **There is no fixed memory address to patch for the theme palette** — same conclusion as 2.1.6 found for the gateway registry, for the same underlying reason (a generic, hashed, per-instance structure, not a static table).

**What this does give, usably:** the one candidate among the 12 that also loads `mana_gpui::theme::ManaTheme`'s string is `App::global::<ManaTheme>()`'s own accessor function — a real, locatable function (exactly the "intersect the bare prologue with a string cross-reference" method `locators::gateway::find` already uses for the same reason, now needed here too). An inline hook on *this function's* entry/return is the path for 2.3.1, not a struct-offset patch. `locators::theme::find` (this PR) implements it.

| Entry | AOB (masked) | Note |
|:---|:---|:---|
| `mana_theme_global` prologue | `41 57 41 56 41 55 41 54 56 57 53 48 81 EC 80 00 00 00 66 44 0F 7F 44 24 70 66 0F 7F 7C 24 60 66 0F 7F 74 24 50 F3 0F 6F 05 ?? ?? ?? ?? 66 0F 7F 44 24 40 48 83 B9 D0 04 00 00 00` | 12 matches alone; cross-reference the seed string below to pick the right one |
| seed string | `mana_gpui::theme::ManaTheme` | 1 match in `.rdata`; the candidate whose body refers to it (`CallIndex::loaders`) is `App::global::<ManaTheme>()` |

**Open:** `ManaTheme`'s own field layout (which field is which colour) — nothing here reads past the accessor; the struct itself still needs its own pass once something calls `cx.set_global(ManaTheme { .. })` and that call site is found (same open item `gpui.md` always expected). Not re-verified on a second build.

### `discord_desktop::chat::row_view::RowView`: the message row (2.3.4)

Found the real name of the message-row view type (`discord_desktop::chat::row_view::RowView`), next to its siblings `discord_desktop::chat::pane::ChatPaneView` (the chat pane), `discord_desktop::chat::pane_parts::MessagesView` (the message list) and `discord_desktop::chat::preview_row_view::PreviewRowView`. (Two other, unrelated types share the word "MessageRow" and are **not** this one: `discord_desktop_inbox::nav::inbox::row_view::MessageRowView` is the inbox/notifications panel's row, and `libdiscord_api::page_selectors::MessageRow` looks like an analytics/testing page selector — neither is the chat message list.)

**Less conclusive than the theme finding — recorded as a lead, not a locator.** `RowView`'s own type-name string is referenced from **20** distinct `.text` sites (after de-duplicating the REX/no-REX one-byte-shifted overlap `locators::index` already documents), each one next to a `push 0x28; pop r9; call ...` shape — consistent with `gpui-lifecycle.md`'s "central `AnyView` registration dispatcher" (`FUN_148784dd0` in that note's build, not re-verified as the same address here), called inline at every place a `RowView` is constructed rather than from one shared registration site. Looking for a second argument (a render-vtable pointer) near each of the 20 sites found nothing consistent — these are 20 *construction* call sites, not the one *render* vtable. **Finding the actual `Render::render` entry for `RowView` needs a decompiler pass on one of these 20 sites** (which function it's inlined into, and how the dispatcher's arguments map to a vtable pointer), not more string-level scanning. Left open for whoever picks up 2.3.4's actual hook.

## HTTP response: `poll`'s output layout and the generator ABI (2.2.2, 2026-11-27)

Same build (`0.1.0.2208`). Method: Ghidra's headless decompiler could not handle this function (`Bad instruction count exceeded: Instruction at 0x14ff35db4 overlaps instruction at 0x14ff35db2` — the async generator's own jump table at the entry gets mis-disassembled as further code by `-noanalysis` linear sweep). Fell back to the project's own `.pdata`-bounded disassembly (`tools/bin.py` + `tools/x86.py`, capstone): `func_of(0xff32050)` gives the exact bounds `[0xff32050, 0xff34530)` (`0x24e0` bytes) from the unwind table, so the whole function is disassembled once, linearly, with no overlap. This answers the open item at the end of the "HTTP transport (2.1.5, second pass)" section above: "the layout of the `poll` output … is unverified and is still needed for `on_response`."

**Calling convention — verified.** `http_send_poll` is `fn(out: *mut Poll<Result<Response, Error>>, self: Pin<&mut dyn Future>, cx: &mut Context) -> *mut Poll<...>`: `rcx` = the output slot (sret; also returned in `rax` at every `ret`), `rdx` = the future's own state (saved to `r10`, and to `[rbp+0x988]` for the rest of the function), `r8` = `&mut Context` (saved to `r14`, unused after entry in the path traced). This is the opposite assignment from the first guess in `hooks/found.rs`-style notes (which assumed `self` in the usual first slot) — here the hidden output pointer takes the first slot because `Poll<Result<Response, Error>>` is too large to return in registers.

**Entry dispatch — verified.** `movzx eax, byte [rdx+0x160]` reads a one-byte generator state out of `self`; `lea rcx,[table]; movsxd eax,[rcx+rax*4]; add rax,rcx; jmp rax` dispatches through a 4-byte relative-offset jump table at `.rdata` RVA `0x173a9208`. `self+0x160` is written `1` right before the final `ret` (below) — the terminal/"done" state. `self+0x161` (word) and `self+0x163` (byte) are other small state/flag bytes toggled through the body; not decoded past "flags".

**The inner response — verified, two fields.**
- `self+0x438`, `0x60` bytes: the inner `HeaderMap` of the real HTTP response. Filled by a call at `0xff33186` (`rcx = self+0x438`, `rdx = r12`, target `0x02347231`) from an intermediate parsed-response struct built a few instructions earlier (`call 0x00261da80` → `call 0x00e782f58`, result in `r12`/`rcx`).
- `self+0x168`, `u16`: HTTP status code. `movzx eax, word [rcx+0x1d8]` off that same intermediate struct, stored to `self+0x168` right after the headers call above (`0xff3316e`/`0xff33175`). The "verified" tag here means the data flow is read directly off the decompiled instructions, not that the numeric value was checked against a real response (no traffic was captured; static only).

**The returned `Response` — inferred layout, 0x80 bytes, built on the stack then copied out.** At the shared success tail (`0xff33748`), the function `rep movsb`'s exactly `0x80` bytes from a stack scratch buffer (`rbp+0x1c0`) into the sret pointer (`rbx`, the saved copy of `rcx`), then sets `self+0x160 = 1` (done) and returns `rax = rbx`. That scratch buffer is assembled a few lines earlier:

| Output offset | Size | Source | Confidence |
|:---|:---|:---|:---|
| `+0x00` | `0x60` | `self+0x438` (the `HeaderMap` above), `rep movsb` | verified (which bytes move) / inferred (that this is "the" HeaderMap field of `Response`, by analogy with the Request layout's own `+0x00` `HeaderMap`) |
| `+0x60` | `0x10` | one `movups xmm0` from a second local (`rbp+0x40`) | unverified field identity — candidates: body (`bytes::Bytes` is `0x20` bytes in the Request layout, so this alone is not a full `Bytes`), or `version`/`extensions` |
| `+0x70` | 8 | one `qword` from the same second local (`rbp+0x50`) | unverified |
| `+0x78` | 2 | `self+0x168`, the status code found above | verified |
| `+0x7a`..`+0x80` | 6 | padding, not written in the traced path | — |

**Ready vs Pending/Err — not disambiguated, flagged rather than guessed.** Only **one** `ret` exists in the whole function (`0xff3377e`); every traced path, including the success tail above, reaches it by `jmp`, which means `Poll`'s own `Ready`/`Pending` tag is not a separate code path with its own return — it has to be encoded inside the same `0x80`-byte memory region (a niche in `Response`, the same pattern already seen for `ManaTheme`'s per-`T` generic slot and the 2.1.6 gateway registry: no fixed tag byte, a packed representation instead). Two sites (`0xff330b8`, `0xff332f2`) write `qword [rbx], 0xfffffffffffffffe` before falling into the same shared tail — read here as **one candidate** for the `Err(...)` variant's niche value, **not** confirmed, and not yet distinguished from how `Pending` itself would look. Whoever hooks `poll` for `on_response` (2.2.2) needs either a second pass tracing those two sites back to what they guard, or — simpler and lower-risk — to hook `http_send` (the request side, already fully laid out) and read the *inner* `reqwest::Response` before this function repacks it, skipping this struct entirely. Left as the open decision for the task's owner.

**Signature.** The jump-table dispatch at entry matches once in `.text` and includes the vtable-independent part of the prologue (first 15 bytes, no RIP-relative operand):

| Entry | RVA | AOB (first bytes, enough for a 5-byte jump; the full prologue is already in the "Signatures and prologues" table above as `http_send_poll_fn`) |
|:---|:---|:---|
| `http_send_poll` dispatch read | `0xff32050` | (see existing `http_send_poll_fn` entry; this pass adds no new anchor, only the decoded body) |

Not re-verified on a second build; static only, Phoenix was not run.

## `RowView`'s render/element vtable — a real lead, one step further (2.3.4, 2026-11-27)

Continues the "less conclusive" `RowView` finding above. Method: `tools/bin.py`'s `xrefs()` against each of the 5 distinct `.rdata` copies of the `discord_desktop::chat::row_view::RowView` string gives all 20 call sites to the dispatcher (confirms the count from the previous pass); picked one (RVA `0x48d1bbc`, enclosing function `0x48d1a42`) and read it with `tools/x86.py`'s `dis()` (capstone, no Ghidra) instead of trying to decompile the whole enclosing function.

**The call, in full — verified.** `call 0x8784dd0` (the same dispatcher `gpui-lifecycle.md` calls `FUN_148784dd0`, now with its own RVA, not just the reference build's address) takes 6 arguments on this call: `rcx` = a context pointer (`rdi`, unrelated to `RowView` itself), `rdx` = `r15` (an entity handle, unidentified), `r8` = the `RowView` name string, `r9` = `0x28` (40 — either the string's length-minus-one or an unrelated tag; the string itself is 41 bytes, so not a clean length match, flagged not explained), stack arg 5 (`[rsp+0x20]`) = `&(rbp+0x58)`, a local — and stack arg 6 (`[rsp+0x28]`) = `lea rax,[rip+0x1009e438]` → **RVA `0x1496ffe0`**, a pointer straight into `.rdata`.

**`0x1496ffe0` is a real vtable — verified shape, unverified identity.** Read as raw qwords it is the same 5-word shape already confirmed for the HTTP transport vtable (`{drop, size, align, fn, fn}`, see the "Transport vtable" table above), **twice, back to back**:

| Offset from `0x1496ffe0` | Value | Role (by the transport-vtable shape) |
|:---|:---|:---|
| `+0x00` | `0` | drop (no-op / none) |
| `+0x08` | `0x18` | size of the "self" this vtable describes (`0x18` = 24 bytes) |
| `+0x10` | `8` | align |
| `+0x18` | `0x049a3070` | method A — a 5-byte `jmp 0x497b8f0` thunk (see below), not its own function |
| `+0x20` | `0x0497b8f0` | method B — the same target the thunk at `+0x18` jumps to |
| `+0x28` | `0` | drop of a **second**, identically-shaped vtable right after the first |
| `+0x30` | `0x18` | size |
| `+0x38` | `8` | align |
| `+0x40` | `0x049a3080` | method A — `jmp 0x497bc60` thunk |
| `+0x48` | `0x0497bc60` | method B — same target |

Both "method A" slots are not real function bodies, just 5-byte relative `jmp`s into the adjacent "method B" slot's own function — recorded as-is because it is a real, checked fact (not an assumption of symmetry), not yet explained (candidates: a calling-convention adjustor thunk, or the vtable genuinely has two call paths that happen to coincide for this particular `T`).

**The two real functions — read, not decompiled (Ghidra's headless decompiler still fails on large functions in this build the same way it did for `http_send_poll` above; capstone disassembly only).**
- `0x497b8f0` (`.pdata`-bounded `[0x497b8f0, 0x497bb10)`, `0x220` bytes): opens by reading a one-byte tag at `[rcx]→[+0x55]` and a two-byte field at `+0x56` off the first argument, comparing the tag against `2` and, if already `2`, jumping straight to a tail (`0x497baf3`) that skips the rest — the shape of a compute-once-and-cache guard (GPUI's layout cache: "has this element already computed its requested size this frame?"). When not cached, it calls through another `.rdata` vtable slot (`[rip+0x134cc398]` → `0x17e47cf0`, not yet traced) with the entity handle, compares the 16-byte result against a constant at `0x14963240` (`pcmpeqb`/`pmovmskb`, a 128-bit equality check — likely "is this the empty/default size"), and on a miss calls `0x08774940`. **Read as a strong candidate for `Element::request_layout`** by this cache-guard shape, not confirmed by a label or a cross-check against a second build.
- `0x497bc60` (`.pdata`-bounded `[0x497bc60, 0x497bd16)`, `0xb6` bytes, not yet read past its bounds): the vtable's other method; by elimination (a two-method `Element`-shaped vtable almost always pairs `request_layout` with `paint`) the lead candidate for **`Element::paint`**, not traced at all this pass.

**Open, same as before but narrower now:** which of `request_layout`/`paint` actually touches message-row-specific data (accessories, strikethrough, hover tooltip — what 2.3.4 needs to hook) is still unread; `0x497bc60`'s body is the next concrete step, not more string scanning. The thunk-vs-direct oddity at `+0x18`/`+0x40` is unexplained and should be re-checked before anyone writes a locator against this exact byte layout. Not re-verified on a second build; static only.

## CDN picture loading: two HTTP clients, not one (2.3.8, 2.3.9, 2026-11-27)

For buslan's CDN picture hook. Confirms and narrows the inference already on record in "HTTP transport (2.1.5, second pass)" above ("A second HTTP path… its strings and source paths belong to CDN downloads. A hook on `reqwest_transport` will probably not see that traffic (inferred)") — this pass reads the actual code at that second path instead of leaving it inferred.

**Two separate `reqwest::Client`s, confirmed by reading the code.** `local_dumps/re/dc49b40.c` and `dc48660.c` (Ghidra decompiles from an earlier pass, re-read this pass) are `0x0dc49b40` and its callee `0x01496233c6`, the `send`-equivalent pair for the second HTTP path's vtable (`0x16e9f3f0`, noted in the 2.1.5 section above). Both copy a `0x68`-byte (104-byte) request block from the caller — the same 104-byte request size already noted for this path — and `0x01496233c6` does an atomic `Arc` refcount increment with an overflow check (`LOCK(); *p += 1; UNLOCK(); if overflow panic`) on its own first argument before continuing, i.e. **this path clones and holds its own client handle, separate from `self.client` at `http_send`'s `self+0x38`/`self+0x40`** (2.1.5's "Transport vtable" section). So the inference is confirmed: a hook on `http_send`/`http_send_poll` (2.2.2) genuinely does not see CDN/media downloads, because they go through a different client object end to end, not just a different code path sharing one client.

**Where the URL is built — not found this pass; a dead end noted so it isn't retried.** Looked for the native "user id + hash → CDN URL" conversion the task description asks for via three verbatim CDN URLs that happen to be in the binary (`cdn.discordapp.com/avatars/<id>/<hash>.w…`, RVAs `0x1348e4e6`/`0x1348e707`/`0x1348e87c`): **zero `.text` cross-references** to any of the three (checked with the same `xrefs()` used for every other finding in this file). They are real, complete, fully-formed sample URLs (real-looking Discord user ids and hex hashes), not a format string a function fills in — almost certainly static sample/placeholder data (an onboarding screen, a test fixture baked into the binary, or similar), not the live code path. Don't spend more time on literal CDN URL strings; the actual path/query construction is built from parts (base host constant + numeric id + hash, assembled at runtime), which won't show up as one complete string.

**Tried `calls_to`/the vtable's own construction site — a dead end too, recorded so it isn't retried the same way.** `0x0dc49b40` has no direct `call rel32` site at all (`calls_to()` returns empty): it's reached only through the vtable, as expected for a `dyn Transport` method. Its vtable (`0x16e9f3f0`) itself has exactly 2 `.text` cross-references. The second (`0xdc4640b`, inside a large function starting at `0xdc45100`) is a genuine Rust fat-pointer construction — `qword[rcx]=data_ptr; qword[rcx+8]=lea 0x16e9f3f0` (`Box<dyn Transport>` from a concrete type) — but the enclosing function is large (over `0x1300` bytes to this point) and generic-looking (locks/refcounts on three different `Arc`s right around the construction, a second nearby vtable `0x16ea0d20`); **read as the shared client-*builder*, likely instantiated once for the API client and once here for the CDN client, not as CDN/avatar-specific code itself.** Nothing in the few hundred bytes read around the site names an avatar, banner or decoration.

**What's still needed, unchanged from the task description:** the native function that takes a user id and a hash and produces either the CDN URL or the already-loaded image for the client's own UI, i.e. a caller of this shared builder (or of whatever it returns) that is actually avatar/banner/decoration-specific — still not found. Candidate next step: walk *outward* from `0xdc45100` (who calls the builder, not what the builder calls) to find the handful of call sites that are specific per asset kind, rather than reading further into the generic builder itself. Not done this pass; static only, Phoenix not run.

## 2.3.11 (every context menu): `push_entry` only covers one menu family — three more dead ends recorded (2026-11-27)

For Nanda's own 2.3.11 (user, channel, server, role, image, link, account-panel menus). Checked whether the message menu's fully-understood builder (`2.3.5-notes.md`: `push_entry` at `0x2814c4e`, the shared `Vec<Item>` appender) is reused for the other menu kinds, the way the task's own wording ("every context menu") suggests it might be.

**It is not — confirmed, not assumed.** Every `.text` call site to `push_entry` (61 sites) falls inside exactly **5** enclosing functions, found with `tools/bin.py`'s `calls_to()`: `0x2816d4c` (the message menu, already in `2.3.5-notes.md`), and four more identified this pass by the strings each one references — **none of them user/channel/server/role**:

| Function | Calls to `push_entry` | What it actually builds (by its strings) |
|:---|:---|:---|
| `0x02833b82` | 7 | the media viewer's menu: Copy Image, Save Image, Copy Media Link, Share, Mark As Not Sensitive, Save File, View Details, Copy Attachment ID, "media-viewer-more" |
| `0x0280203f` | 5 | the inline image/link menu inside a message: "image-context", Copy Image/Save/Share, Copy Email Address, copy/open-native-link, Copy Message ID, "Image Actions" label (references `discord_desktop::media_viewer::view::Viewer`) |
| `0x028155f4` | 3 | a message sub-menu for bot/app interaction attribution: "Installed {application}", "Triggered this message", `INTERACTION_RESPONSE_CONTEXT_INSTALLED_BY`/`_TRIGGERED_BY` |
| `0x02824ea0` | 3 | the AI text-selection menu: Fix Grammar, Translate, "Transforms" (`AI_TEXT_TRANSFORMS`) |

So `push_entry`/`Item` is the chat-content-area menu family only (message, image/link inside a message, the media viewer, AI text actions, bot-attribution) — a different, not-yet-found mechanism builds user/channel/server/role popout menus. **Don't assume `push_entry` reaches them; it doesn't, checked.**

**Two string leads chased for the role/user menus specifically, both dead ends.**
- `"Copy Role ID"` / `COPY_ID_ROLE` (3 occurrences) — none of their 3 xref sites (`0x15ca756`, `0x16dc05f`, `0x3ef57b6`) calls `push_entry`, and the smallest of the three (`0x3ef57b6`, `0x93` bytes) was read and is not a menu builder at all (too short, no `Vec`-append shape).
- `"user-context"` (2 occurrences) — the one with a code xref (`0x127a0d9`, fully read) is **not** the user context menu. It's the hover "quick actions" popover over a video/stream tile (strings `QUICK_ACTIONSStop StreamingSTOP_STREAMING…`); `"user-context"` there is passed as a literal 12-byte string argument into an analytics/telemetry call (`0xbf8e6b8`) — a breadcrumb naming *where* the event fired, not a menu id. Same trap as the literal CDN URLs in the 2.3.8 section above: a human-readable string that looks on-topic but is telemetry, not the feature.

**Not attempted this pass:** the actual role/user/channel/server menu builder is still unfound. Next step for whoever continues 2.3.11: this binary's analytics breadcrumbs (like `"user-context"` above) are themselves a decent map of *where* menus exist even when they don't point at the builder directly — grepping for more breadcrumb-shaped strings (`<noun>-context`, `<noun>-menu`) near confirmed real UI strings (role names, "Kick", "Ban", permission names) may find the right enclosing function faster than guessing menu-item labels one at a time. Static only, Phoenix not run.

## Discord's own module/type map for the nine remaining render-surface tasks (2.3.12–2.3.20, 2.3.22, 2.3.23, 2026-11-27)

**New technique, found this pass.** `.rdata` contains thousands of fully-qualified Rust path strings of the form `discord_desktop::<module>::<...>::<TypeOrFn>` (sometimes with a trailing `::{{closure}}`), e.g. `discord_desktop::chat::pane_parts::ComposerView`. These are real source-tree paths from Discord's own Phoenix client crate (`discord_desktop`), not ours and not the reference mod's — they are facts about the binary (see `docs/phase-2/AGENTS.md`'s "names from Discord's binary… are facts about the binary, not the reference mod's code"). They read back cleanly as Rust `type_name`/location strings. Extraction: regex `discord_desktop::[A-Za-z0-9_:{}]+` matched greedily from each of the ~2800 occurrences of the literal `discord_desktop::`, deduped.

This gives a **module/type map** — real, confirmed-present-in-the-binary names — for every one of the nine pending surfaces, without yet giving function addresses (see the blocker below). Recorded here so nobody re-does the extraction:

| Task | Surface | Confirmed Discord-side module/type candidates |
|---|---|---|
| 2.3.12 | Modals | `ui::view_tree::modals::ShellModals` (the modal-stack root — name matches "the modal stack" exactly); per-kind bodies: `view_shell::settings::user_pages::image_crop_modal::BodyMsg`, `::select_image_modal::GifBodyMsg`, `nav::channel_tabs::thread_tracker::ThreadTrackerUserModal` |
| 2.3.13 | User names | `ui::view_tree::profile_name_style::NameStyle` (exact match), `ui::dm_header_name::AkaHover` |
| 2.3.14 | Profiles | `ui::view_tree::user_popout::ShellUserPopout` (profile popout root), `nav::profile_edit::color_popover::BannerColorPopover`, `chat::markup::profile_region::BioLines`, `nav::profile::open::DmPanelShown` |
| 2.3.15 | Chat input | `chat::pane_parts::ComposerView`, `chat::editor::MentionInputErrors`, `chat::composer_slots::LimitAnnouncer`, `ui::view_tree::composer_pickers::{ShellGifPicker,ShellStickerPicker}`, `ui::view_tree::emoji_picker::ShellEmojiPicker` |
| 2.3.16 | Voice and audio | `voice::VoiceUi` (root), plus ~30 `voice::*` submodules: `call_models::CallThemes`, `stage_ops`, `select_voice_channel`, `ptt`, `watch_stream*`, `set_camera_enabled`, `camera_preview_entry`; `feature_hooks::voice::PanelOverlays` |
| 2.3.17 | Account panel | `platform::app_icon::HomeAccountSelector` (best match for the bottom-left panel), `ui::account_notices`, `ui::view_tree::manage_accounts::State` |
| 2.3.18 | Media | `media_viewer::view::Viewer` (root), `media_viewer::video::VideoView`, `::fullscreen::Host`, `::qoe_session::QoeSession`, `media_viewer::actions::{load_favorite,write_favorite}`, `::view::{copy_image,save_image,fetch_bytes}` |
| 2.3.19 | Channel and server lists | `ui::sidebar::SidebarModel`, `::ChannelListModel`, `::channels::ChannelListView`/`ChannelRowView`, `::dm_row_view::{DmRowView,DmMarks}`, `::dms::DmListWorkspace`, `ui::favorites::FavoritesUi` (PinDMs' native analog), `ui::rail::view::RailModel` (the server rail) |
| 2.3.20 | Client behaviour patches | `permission_watch::PermissionWatch` (best candidate for AlwaysTrust's gate — "permission watch" is exactly link/file-trust gating), `feature_hooks::{profile,chat,voice,clips}` (a generic per-feature hook module, likely where several behaviour switches live togther) |
| 2.3.22 | Themes picker | *(see note below — likely doesn't need this map)* `platform::color_themes::ColorThemesUnlock` is Discord's own theme-unlock gating, not PhoeCord's picker |
| 2.3.23 | Toolbox | **none found** — see note below |

**Blocker: these strings don't resolve to function addresses by the methods that worked for 2.3.4/2.3.11.** Every name above was checked with `refs_to`/`ptrs_to`/`funcs_using` (the toolkit functions that found RowView's vtable and `push_entry`'s call sites); all came back empty. Reading the raw bytes around several hits (e.g. around `NameStyle` at `0x1687d645`) shows why: these strings sit inside a structured table of interleaved length-prefixed strings and 8-byte little-endian values that are themselves `BASE+rva` pointers **into the same table** (verified: the bytes after `"suspicious-download-modal"` at `0x1367fb59` decode to `0x1_4367c8d8`, i.e. `BASE + 0x1367c8d8`, a few hundred bytes earlier in the *same* string pool) — not into `.text`. This is Rust's `#[track_caller]`/type-name/location metadata, compiled as one self-contained const table; it is walked by a generic panic/location formatter at runtime, not referenced per-site from the feature code itself. The simple xref techniques that worked on literal UI-copy strings (2.3.4, 2.3.5, 2.3.11) don't apply to this table's contents.

**Blocker resolved.** The dead end above was a tooling mistake, not a real wall: `funcs_using`/`refs_to` were being called on the *tail* of each path string (e.g. just `"NameStyle"`, found by grepping for the short name after the fact), which lands mid-string, past where any fat pointer actually starts. Rerunning the exact same toolkit functions on the *full* string's own start address (what `occurrences(b'discord_desktop::...')` already returns) gives real hits: these `type_name::<T>()` strings **are** referenced directly by `lea` from real code, same as any other `&str` constant. `NameStyle` specifically is a false lead anyway — re-reading its context (`...appIconIddisplayNameStylehasResetExpiredClientTheme...`) shows it's the linker tail-merging a user-settings proto field name (`displayNameStyle`) with the unrelated type path's own trailing `NameStyle`, which is why that particular one looked like a self-referential table; it isn't representative of the other names.

**What the resolved function turns out to be, and what it gives us.** For every type name checked, the function doing the `lea` is a small (~0x20–0x120-byte) per-type monomorphization of GPUI's "a view renders once" debug guard (confirmed: one literal string `"a view renders once..."` at `0x147a3ea8`, and the generic callee it all funnels into, `0x8784dd0`, has **17280** callers — clearly shared library code, not feature code). So the string doesn't point at the view's `render()` body itself, but at the *guard* GPUI inserts around it. That guard's own address, however, is reliably a direct operand inside a 5-word static record: **`{drop: fn, size: usize, align: usize, fn0: fn, fn1: fn}`**, 40 bytes, and these records sit back-to-back in `.rdata` as a plain array (confirmed: the word right after one record's `fn1` is the next record's `drop`, and some `drop`/`fn` values repeat across adjacent records — shared no-op thunks for trivial/zero-sized types, not a parsing error). This is the same `{drop,size,align,fn,fn}` shape already confirmed for the HTTP transport vtable and RowView's vtable (2.3.4) — strong evidence it's GPUI's `Element` vtable in general, and that `fn0`/`fn1` are `request_layout`/`paint` (or, where a third slot is present, `request_layout`/`prepaint`/`paint`). Found this pass, with addresses:

| Type (task) | Vtable record (`.rdata`) | drop | size | align | fn0 | fn1 | fn2 |
|---|---|---|---|---|---|---|---|
| `chat::pane_parts::ComposerView` (2.3.15) | `0x147a05f0` | `0x455cc30` | 8 | 8 | `0x4563d90` | `0x454e1e0` | *(2-slot)* |
| `ui::view_tree::user_popout::ShellUserPopout` (2.3.14) | `0x147a7190` | `0x49df0` | 0x20 | 8 | `0x4567bb0` | `0x455e490` | `0x4509710` |
| `ui::view_tree::modals::ShellModals` (2.3.12) | `0x1376e8c0` | *(not read past fn0)* | 0x18 | 8 | `0x3363120` | *(not isolated — 9 occurrences of the string, at least 2 distinct vtable instances: this one and another near `0x16efaf08`)* | |
| `ui::rail::view::RailModel` (2.3.19, server rail) | `0x14996238` | `0x4b3fcb0`/`0x4b2ef40` *(ambiguous — see caveat)* | 0x40 | 8 | `0x4b40060` | `0x4b30180` | *(a repeated word at +0x10 may be a 3rd slot or the next record's `drop` — not disambiguated)* |
| `ui::sidebar::ChannelListModel` (2.3.19, channel list) | `0x16b34168` | `0x14c289a50`? | 0x18 | 8 | `0x4c28e330` | `0x4c28bac0` | |
| `permission_watch::PermissionWatch` (2.3.20, best AlwaysTrust-gate candidate) | leads found, not isolated to one clean record yet: trampolines at `0x4555290`→`0x147a2750`, `0x5384c80`→`0x14a29e00` | | | | | | |

**Caveat, same shape as 2.3.4's own "thunk vs. direct" oddity, now seen a third and fourth time:** `fn0` is consistently a thin ~0x20-byte trampoline (dereferences `self` once, forwards to `fn1` or to the shared guard directly), while `fn1` calls the guard immediately with no intermediate frame. Across four independently-found vtables (RowView, ComposerView, ShellUserPopout, RailModel) this split is the same shape every time, so it's a real, recurring codegen pattern, not noise — but which slot is `request_layout` and which is `paint` is still not determined by this method alone, same open item as 2.3.4 left.

**Not reached this pass:** `VoiceUi` (2.3.16) has 30 string occurrences and dozens of distinct guard functions — it's instantiated far too many times (once per voice sub-view) to isolate "the" render entry from the type name alone; narrowing needs a different anchor (e.g. a specific `voice::*` leaf module from the table above, not the `VoiceUi` root). `HomeAccountSelector` (2.3.17) resolves to real guard functions and trampolines but no clean 5-word vtable record was found adjacent to them in the bytes checked — worth another look with a wider window. `media_viewer::video::VideoView` (2.3.18) has 53 occurrences, not triaged this pass. `PermissionWatch` (2.3.20) has real trampoline addresses (above) but the vtable record wasn't isolated. None of this was run live on Phoenix — static only, read from `.rdata`/`.text` via `pefile`/`capstone`, no addresses guessed.

**2.3.23 (Toolbox) is very likely the wrong framing, not just an unfound function.** Searched exhaustively for `toolbox`/`Toolbox` (61 raw hits) and for `discord_desktop::*toolbox*` (0 hits in the ~2800-entry module map). Every `toolbox` hit is either the `VideoToolbox`/macOS media-codec API, WebRTC's internal codec-selection strings, or the 🧰 emoji's shortcode data — there is no Discord-side "toolbox" concept at all. PhoeCord's toolbox button (Vencord's `VencordToolbox`) has no native analog to wrap; it is new UI PhoeCord adds wholesale (a title-bar button plus menu that PhoeCord constructs itself), not a hook into an existing Discord element. The task still needs *an anchor point* to inject that new button next to Discord's own title-bar controls — `ui::title_bar::TitleBarModel` (seen above, under 2.3.19's sidebar entries) is the best lead for that anchor, not for a "toolbox" feature itself. Flagging this now so 2.3.23 isn't re-searched for a Discord-side toolbox that doesn't exist.

**2.3.22 (themes picker) is scoped to PhoeCord's own settings tab, not Discord's.** The plan text is explicit: "the themes page in **the PhoeCord settings tab**" (list/preview/switch/import for 2.3.1/2.3.2's `ManaTheme`), which already has its render anchor from 2.3.3's settings-tab work (`feat(loader,proxy): PhoeCord settings tab as data`, merged). This task is primarily buslan/matvee coding against that existing anchor, not a new Ghidra hunt into Discord's own `platform::color_themes` system — which is a different, Discord-native feature (their own theme marketplace unlock gating) that 2.3.22 doesn't need. Noted so it isn't conflated with `ColorThemesUnlock` above.

Static only, Phoenix not run. All names above are read directly from `.rdata`, not guessed or reconstructed from other projects.

## Second pass: `PermissionWatch` isolated, `HomeAccountSelector` turns out not to be a vtable at all (2026-11-27)

**`PermissionWatch` (2.3.20) — fully isolated, two instances, both the standard `{drop,size,align,fn0,fn1}` shape:**

| Vtable record | drop | size | align | fn0 | fn1 |
|---|---|---|---|---|---|
| `0x147a2750` | `0x0` (no-op/none) | 0x18 | 8 | `0x4565db0` | `0x4555290` |
| `0x14992ff8` | `0x0` (no-op/none) | 0x18 | 8 | `0x4b3e990` | `0x4b14bd0` |

Both read cleanly — no ambiguity like `ComposerView`'s neighbouring-record overlap. `drop=0` on both (a zero-sized or `Copy` state struct, consistent with "permission watch" being a small flag/handle, not owned data). This is the best candidate yet for AlwaysTrust's gate: a type literally named `PermissionWatch`, with two separate instantiation sites (two different embedding contexts — plausibly the untrusted-link prompt and the suspicious-file prompt are two separate uses of the same watcher type, matching AlwaysTrust's scope exactly: "no untrusted-link **and** suspicious-file prompts").

**`HomeAccountSelector` (2.3.17) is not behind a vtable at all — different finding than assumed.** Checked `ptrs_to` on both its trampoline (`0x535e6c3`) and its guard (`0x574925c`, `0x4014ae3`): all come back empty, meaning these addresses never appear as a bare 8-byte pointer anywhere in `.rdata`/`.data`. But `calls_to` on the same addresses *does* find direct `call rel32` callers (`0x535e81c` calls the guard; `0x5051a7f` calls the trampoline). So unlike every other type checked this pass (which are all dynamically dispatched through a GPUI `Element` vtable), `HomeAccountSelector`'s render path is a **plain, statically-linked call chain** — it's likely not a `gpui::Element` impl at all, or its `Render`/`Element` is monomorphized away entirely (no `dyn` indirection for this particular leaf). Practical effect: the typed-locator anchor for 2.3.17 should be found by walking `calls_to` upward from `0x535e81c`/`0x5051a7f` to a stable, non-generic caller (not by hunting for a vtable, which doesn't exist here) — not attempted further this pass.

**Not reached, still open:** `VoiceUi` (2.3.16, too many instantiations), `media_viewer::video::VideoView` (2.3.18, 53 occurrences), `ShellModals`'s second instance and `RailModel`/`ChannelListModel`'s drop-field ambiguity (2.3.12/2.3.19, from the first pass above). Static only, Phoenix not run.

## Third pass: `VideoView` resolved (2.3.18); `VoiceUi` confirmed too broad for this method (2.3.16, 2026-11-27)

**`media_viewer::video::VideoView` (2.3.18) — resolved, three clean instances, all the standard shape:**

| Vtable record | drop | size | align | fn0 | fn1 |
|---|---|---|---|---|---|
| `0x1365c218` | `0x49df0` (same shared drop as `ShellUserPopout`) | 0x20 | 8 | `0x2781240` | `0x2772150` |
| `0x1365b478` | `0x49df0` | 0x20 | 8 | `0x27810b0` | `0x2771dd0` |
| `0x1366b0b0` | `0x49df0` | 0x28 | 8 | `0x2804a40` | `0x27ff9b0` |

Same `drop=0x49df0` thunk as `ShellUserPopout`'s (2.3.14) — now seen on two unrelated view types, confirming it's a shared "trivial/no owned-drop-needed" thunk GPUI reuses across many `Element` impls, not evidence the two types are related. Three separate instantiation sites is expected (the video player embeds differently in the media viewer vs. inline-in-chat vs. fullscreen, matching the task's "images, video and streams" scope); any of the three is a usable anchor, picking the one that's live in the fullscreen/theater view (closest to `media_viewer::video::fullscreen::Host` from the module map) is probably right for PictureInPicture specifically.

**`VoiceUi` (2.3.16) — not an unfound function, a wrong target.** Running the same method gives **213 distinct guard functions** across its 30 string occurrences (vs. single digits to low tens for every other type this pass). This isn't a tooling failure — it's `VoiceUi` genuinely being the root of the entire voice-call view tree, so dozens of unrelated sub-components (camera tiles, the stage, per-participant rows, controls) each carry their own guard referencing the parent type's name. There is no single "VoiceUi's render function"; the task needs its own per-sub-feature anchors (`voice::call_models::CallThemes`, `voice::ptt`, `voice::set_camera_enabled`, `voice::camera_preview_entry`, etc. from the first pass's module map), checked one at a time, not the root. One leaf tried this pass, `voice::call_models::CallThemes`, has a plausible-looking record at `0x14a76a58` but its neighbouring words don't fit the `{drop,size,align,fn0,fn1}` shape (six consecutive function-pointer-shaped values, no small integers) — likely a different kind of table (a multi-method trait, e.g. `Serialize`, not `Element`) — **not confirmed, don't treat as a vtable.**

Static only, Phoenix not run.

## Fourth pass: the "renders once" guard isn't request_layout/paint; a real new lead for 2.3.11's guild/server menu (2026-11-27)

**Correction to the vtable write-ups above: don't call `fn0`/`fn1` "request_layout"/"paint", that was a guess and it's probably wrong.** GPUI's actual `Element` lifecycle has its own distinct debug-assert panic strings — `"must call request_layout only once"`, `"must call request_layout before prepaint"`, `"must call prepaint before paint"` (39 occurrences each, ~1400–1450 distinct per-type functions referencing each one — a monomorphized instance per concrete `Element` impl in the whole binary). Checked directly: **none** of `ComposerView`'s, and by extension probably none of the other vtables found this pass, show up in any of those three sets. So the "a view renders once" guard this pass's vtables all route through is a *different* check — most likely `Render`-trait-level ("a `View<T>`'s `render()` method runs once per frame"), not the `Element`-trait's three-phase layout/paint lifecycle. The vtable records found (`ComposerView`, `ShellUserPopout`, `PermissionWatch`, `VideoView`, `ShellModals`, `RailModel`, `ChannelListModel`) are still real and still usable as hook anchors — just don't label either slot "paint" or "request_layout" without further work. This doesn't retroactively invalidate anything committed so far, it just un-claims a guess that was never stated as confirmed.

**New lead for 2.3.11 (and possibly 2.3.19): a real, large, unexplored function for the guild/server rail.** Following this pass's own suggested next step (grep for more breadcrumb-shaped strings near real UI strings) found `"channel-menu"` (1 occurrence, no code xref — dead end) and **`"guild-menu"`** (2 occurrences, one with a direct `lea` xref: `0x4b7a303`, inside a function starting at **`0x4b7844b`**, size `0x2447` (9287 bytes — large, same scale as the message menu, too big for Ghidra's headless decompiler, same as 2.2.2/2.3.4). It does **not** call `push_entry` (`0x2814c4e`) — confirms it's a separate mechanism from the message-menu family, consistent with 2.3.11's own earlier finding that the role menu uses "a generic builder shared by small menus." Reading its string references (not its disassembly) shows it's squarely about the guild rail item: `"rail-guild"`, `"guild-menu"`, `"guild-invites-pausedInvites paused for this server"`, `"rail-discover"`, `"rail-add"`, `"rail-combine"`, `"ConjuringConjureUntranslated.CONJURE_STATUS_BUILDING"`. Read as a whole, this looks more like the guild rail icon's *full interactive build* (tooltip, invite-pause banner, conjure/boost status, and its context menu together) than a menu-only builder — plausibly useful for 2.3.19's server rail too, not just 2.3.11's server menu. Not disassembled this pass (9287 bytes, needs the same `x86.dis` treatment as 2.2.2/2.3.4, not attempted). `"member-menu"` also had a direct xref but to a 74-byte function (`0x4c18be3`) — too small to be a builder, almost certainly just supplies the `"member-menu-{}-{}"` format string to an analytics call, same trap as the earlier `"user-context"` dead end.

**Not attempted:** disassembling `0x4b7844b` to confirm it actually builds a `Vec`-of-entries menu (vs. just the rail icon's non-menu chrome) and to find the role/user/channel menu equivalents the same way (their own breadcrumb strings weren't found with simple substring guesses this pass — `role-context`/`channel-context`/`server-context`/`guild-context`/`member-context` all had zero hits). Static only, Phoenix not run.

**Follow-up, same day: `0x4b7844b` disassembled — it's the rail icon's render, not the menu builder. Reassigning this lead to 2.3.19.** Read the first ~0x2c0 bytes with `x86.dis`. It's heavy with `xmm`-register float work (colours, sizes, positions) and calls into generic layout/paint helpers (`0x907bf6f`, `0x907a658`, `0xa47a6bd`, `0x521dbe2`, each called from several different points) — the shape of a function building a *visual element tree* (the guild rail icon itself, with its pending-invite badge, boost/conjure glow, hover state), not a menu-item-list builder (no repeated identical "append" call like `push_entry`'s loop shape). So this is a real, concrete, useful find for **2.3.19** (the server rail — exactly the kind of render entry BetterFolders would hook to decorate/reorder rail icons), not for 2.3.11's still-unfound menu. 2.3.11's guild/user/role/channel menu builders remain unfound; the breadcrumb-string technique found this function instead because `"guild-menu"` is one of several UI-element-id strings `0x4b7844b` happens to pass down to a child element, not because it opens a menu itself. Static only, Phoenix not run.

## 2.3.8/2.3.9: the CDN fetch entry point, with its cache check (2026-11-27)

**Found via the same full-string method, applied to the module map's own `media_viewer::view::fetch_bytes` / `fetch_bytes_app` / `media_viewer::cursors::fetch` leads from the earlier pass.** Each resolves cleanly (unlike `VoiceUi`): one real caller apiece, three near-identical 398-byte (`0x18e`) functions:

| Async op (type_name string) | Constructor (small guard, confirmed) | Entry point (398 bytes, disassembled) |
|---|---|---|
| `media_viewer::view::fetch_bytes` | `0x4d19f21` | `0x4ce2cfc` |
| `media_viewer::view::fetch_bytes_app` | `0x4d1a23c` | `0x4ce33ec` |
| `media_viewer::cursors::fetch` | `0x4d1825f` | `0x4ce0573` |

**`0x4ce2cfc` (fully disassembled) is a real cache-checked fetch entry — this is the function 2.3.8/2.3.9 needs.** Shape: calls a check function (`0x8de7c77`) first and branches on its result (`test rax, rax; je`). On the **cache-hit** path, it builds a `Ready`-style result directly from the cached value with no network call. On the **cache-miss** path, it copies ~300 bytes of request state through several stages, calls an allocator (`0xc4447`, called with `rcx=8` (align), `rdx=0x338` (824 bytes) — the exact `rust_alloc(size, align)` calling convention already confirmed in 2.2.10's signature work) to allocate a future/task of that size, then calls `0x48c3938` — plausibly where the async task is spawned/polled for the first time. This is architecturally exactly what 2.3.8/2.3.9 asked for ("родную загрузку картинок" — native picture loading): a cache-checked fetch with an async download path, for the media viewer's own images (not the REST-only `http_send` from 2.2.2, consistent with the "two separate HTTP clients" finding from the first 2.3.8 pass).

**Not reached:** didn't trace `0x48c3938` or the allocated future's own poll function further to confirm it ultimately calls the CDN client's `send` (`0xdc49b40`, already known from the earlier pass) rather than some other path — that would be the final confirmation. `0x8de7c77` (the cache check) and `0x87830a0`/`0xc4447` (state-copy helpers) weren't individually disassembled; they're likely generic (shared across many cached-fetch call sites, same pattern as `push_entry` and the `drop`/`fn` thunks seen throughout this file), not asset-specific. `fetch_bytes_app` and `cursors::fetch`'s own entry points (`0x4ce33ec`, `0x4ce0573`) weren't individually disassembled but match `fetch_bytes`'s size exactly (0x18e), so almost certainly the same shape — `fetch_bytes_app` is plausibly the app/game icon fetch path rather than a message attachment, worth confirming before hooking it for FixImagesQuality specifically. Static only, Phoenix not run.

**Followed the chain one round further.** `0x48c3938` (8 callers — all 4 `fetch_bytes`-family entry points' cache-miss paths, so this is the real shared "go fetch it" step, not generic library code): allocates a small 24-byte struct, then calls **`0x473f674`, which has exactly 1 caller** (so specific to this exact chain, not shared with anything else in the binary). That function's shape is the Arc-refcount-increment-then-overflow-panic pattern already confirmed for the CDN client's own `Arc<Client>` clone in the first 2.3.8/2.3.9 pass (`lock inc qword ptr [rdi]; jle <ud2>`), then calls `0x48cffb7` (1 caller) → `0x3ed4f7a` (1 caller) → allocates again (`rust_alloc(0xd0, 8)`), fills a struct with a discriminant word `0x111` at `+0x10` and a pointer loaded from `.rdata` (`0x138d85d0`) at `+0x18` into a block of 8 consecutive pointer-shaped values (another vtable-or-dispatch-table shape, not individually resolved). The whole chain from `fetch_bytes`'s spawn call down to this point is a **tight, exclusive 1-caller-per-step path** — strong evidence it's genuinely dedicated to this fetch, not shared/generic code, and that the Arc-clone step really is cloning the already-known CDN `Client`. Stopped here: what the `0x111`-tagged struct actually is (a `Request` being built, or an `Error` variant being pre-built for a failure path) isn't disambiguated by reading bytes alone, same kind of wall 2.2.2 hit on `Ready`/`Pending`/`Err` — needs either a live Phoenix trace or deliberately following the one 8-pointer table at `0x138d85d0` function-by-function. Not attempted further this pass. Static only, Phoenix not run.

## 2.3.17: walked HomeAccountSelector's call chain up to a candidate render entry (2026-11-27)

Per the earlier note (`HomeAccountSelector` has no vtable, only direct calls), walked `calls_to` upward from its two known call sites:

`0x535e81c`/`0x5051a7f` (inside `HomeAccountSelector`'s own guard/trampoline) → `0x535e6c3` (0x775 bytes, 1 caller) → **`0x5051783` (0x1ac5 = 6853 bytes, exactly 1 caller: `0x5333d90`)** → `0x5333c38` (0x28d bytes, 1 caller) → `0x49e193c` (0x106 bytes, 1 caller) → `0x49b4de3` (0x717 bytes, **5+ callers** — the walk stops being useful here, since a function called from many places is a shared accessor, not a single render entry).

**`0x5051783` is the best candidate for 2.3.17's account-panel render entry.** It's the largest function on this single-caller chain (6853 bytes, same scale as this session's other confirmed render-ish finds — the guild rail icon was 9287 bytes, the moderation-action dialog builder was 9822 bytes), and it's the last function before the chain fans out to multiple unrelated callers (`0x49b4de3`, likely a shared "get current user/account" accessor used by several different panels, not account-panel-specific). Not disassembled this pass — only the chain was walked, not read. Static only, Phoenix not run.

## 2.3.11: the role context menu builder, found and confirmed (2026-11-27)

**The task's last real gap closed: the role menu (BetterRoleContext).** The earlier "Copy Role ID" dead end (checked three xref sites, one too short) was mis-scoped — one of those three sites, `0x16dc16a`, sits inside a function that reads unmistakably as the role menu, once read as a whole rather than stopped at the first string: `0x16dc05f`, size `0x633` (1587 bytes). Its own string references, in click order, are exactly Discord's role right-click menu: **"Duplicate Role"**, **"View Server As Role"**, **"Copy Role ID"**, **"Default Permissions"**, **"Delete"** (`guild-role-delete`) — each gated by a `bt r15d, <bit>` feature-flag check against the same bitfield register before being added. This matches the live-probe ledger note from an earlier session almost exactly ("the role menu is built by a generic builder shared by small menus... 'Copy Role ID''s closure holds the role id at +0x0") — this is that function, now with a static address.

**Two append helpers, confirmed by disassembly as plain `Vec::push`, called only from this one function:**

| Helper | Callers | Element size | Shape |
|---|---|---|---|
| `0x16cf956` | 3, all from `0x16dc05f` | `0x428` (1064 bytes) | `cmp len,cap; grow-if-equal; write element at base+len*0x428; len += 1` — the main menu-item `Vec` |
| `0x16cf7d5` | 3, all from `0x16dc05f` | `0x18` (24 bytes) | same shape, smaller element — a secondary `Vec` (plausibly flags or icon ids per entry, not confirmed) |

Both are the textbook capacity-check-then-push pattern (same shape family as `push_entry`'s own `Item`-append, 2.3.5), just a different, bigger `Item`-equivalent struct (1064 bytes here vs. `push_entry`'s 504) and a *different* function — confirming, now with addresses, that the role menu really does go through its own append mechanism, not `push_entry`. All six calls to these two helpers originate from the single function `0x16dc05f`, meaning **every place the role menu opens from (role list, a user's role-assignment dropdown, wherever else) funnels through this one builder** — exactly the "one call site for all" the live probe found. `0x16cf956` (the main item `Vec`'s push) is the natural anchor to hook, the same role `push_entry` plays for the message-menu family.

**Not reached:** the role id's exact offset into the pushed 1064-byte element (the live-probe note says "Copy Role ID's closure holds the role id at +0x0" — that was found live, on a running Phoenix, and should still apply, but wasn't re-derived statically this pass); the full list of entries past "Delete" (disassembly was read to `0x16dc35d` where it stopped mid-instruction, not continued to the function's end at `0x16dc690`). The user/channel/server/image/link/account-panel parts of 2.3.11 were already done in the earlier live-probe session (`hooks::context_menu` in `phoecord-loader`); this closes the one piece (role) that was still missing a static address. Static only this pass, Phoenix not run — worth a short live check to confirm the role id's offset before writing the hook.

**Follow-up, same day: finished reading `0x16dc05f` to its end.** Confirmed exactly **four** permission-gated entries — Duplicate Role (bit 0), View Server As Role (bit 8), Copy Role ID (bit 0x10), Delete (bit 0x18) — "Default Permissions"/`ROLE_EVERYONE_LABEL` is not a fifth entry, it's the `@everyone` role's display-name override shown in place of "Delete" (you can't delete `@everyone`), not a menu item. The function's tail (`0x16dc53c`–`0x16dc68f`) merges the two parallel `Vec`s (the main 1064-byte items and the small 24-byte side list) into a combined output buffer via a loop, and returns the merged list through `rbx`. Nothing left unread in this function.

## Quick re-checks: ShellModals fully resolved, RailModel stays genuinely ambiguous, 2.3.17's candidate structurally confirmed (2026-11-27)

**`ShellModals`'s second instance (`0x16efaf08`) is clean, no ambiguity at all — the earlier read just stopped one word too early.** Full record: `{drop=0xdeb6bd0, size=0x18, align=8, fn0=0xdec7a80, fn1=0xdeb6d30}`, and the record right after it starts immediately (`drop=0, size=0x18, align=8, fn0=0xdec7a90, fn1=0xdeb6e60`) — textbook back-to-back array, same as every other `{drop,size,align,fn0,fn1}` vtable found this session. 2.3.12 now has two fully clean vtable instances: `0x1376e8c0` (`fn0=0x3364da0`, `fn1=0x3363120`) and `0x16efaf08` (`fn0=0xdec7a80`, `fn1=0xdeb6d30`).

**`RailModel` (`0x14996238`) re-checked with a wider window and it genuinely doesn't fit the clean 5-word shape — not a counting mistake this time.** Reading a full 0x30-byte window on each side: both the two words before the record (`0x4b2ef40` appears twice, at `-0x28` and `-0x20`) and the two words after `fn1` (`0x4b30180` appears twice, at `+0x08` and `+0x10`) repeat, where every other vtable this session has no such repeat immediately adjacent to the `fn0`/`fn1` pair. Either `RailModel`'s concrete type implements a trait with an extra method genuinely duplicated at build time, or (more likely) two distinct, differently-shaped static objects sit back-to-back here and what looked like "RailModel's own vtable" is really the boundary between two of them. Left unresolved — flagging so it isn't mistaken for a confirmed vtable the way `ComposerView`/`ShellUserPopout`/`ShellModals`/`VideoView`/`PermissionWatch` are.

## 2.3.16 (voice and audio): `voice::stage_ops::TopicForm` resolved to a per-control record array; the other six named leaves are confirmed dead ends (2026-11-27)

For buslan's 2.3.16 (CallTimer, VolumeBooster, VoiceDownload). `voice::VoiceUi` itself was already ruled out as too broad (213 distinct guard functions, see the third-pass section above); this pass applies the same per-string method to seven specific leaf names from the module map instead: `voice::ptt`, `voice::set_camera_enabled`, `voice::camera_preview_entry`, `voice::stage_ops`, `voice::select_voice_channel`, `voice::watch_stream`, `voice::watch_stream_and_transition`. Method unchanged from the rest of this file: `occurrences()` on the full string, `funcs_using`/`refs_to`/`ptrs_to` on each hit, `func_of`/`calls_to` on any guard found, raw-qword windows read with `struct.unpack('<Q', ...)` to check the `{drop,size,align,fn0,fn1}` shape, `x86.dis` to read the two candidate methods. `tools/bin.py`'s prebuilt `cache.npz` was used as-is (not rebuilt).

**Six of the seven names are confirmed dead ends — zero direct code reference of any kind, not just "no vtable found."** `ptt` (11 occurrences), `set_camera_enabled` (5), `camera_preview_entry` (6, despite 6 `ptrs_to` hits — see below), `select_voice_channel` (27), `watch_stream` (11) and `watch_stream_and_transition` (6, a subset of `watch_stream`'s own hits) each give **zero** results from every lookup this toolkit has: `refs_to` (no bare `lea`), `ptrs_to` (no 8-byte static pointer anywhere in `.rdata`/`.data`), and — for the one exception, `camera_preview_entry` — `fat_covering` does find 6 fat-pointer slots covering its string, but `struct_refs` on every one of those 6 slot addresses comes back empty too: nothing in `.text` points at the *slots themselves* either. This is the same shape as the file's own "blocker" section above (the self-referential `#[track_caller]`/type-name location table, walked generically by a panic formatter, never addressed per-site from feature code) and the same shape already recorded for `feature_hooks::voice::PanelOverlays`. Checked, not assumed: these six are real strings that exist in the binary (each one's bytes were read back with `s_at` and are legible, mostly as `{{closure}}` names — e.g. `ptt::set_key_active::{{closure}}`, `set_camera_enabled::{{closure}}`, `select_voice_channel<discord_desktop_friends::ui::friends_sidebar::...`, `watch_stream_and_transition_with<...>::{{closure}}` — confirming these are generic async-closure type names, not `Render`/`Element` types at all, which is almost certainly *why* the method that works for View types doesn't apply: there is no "a view renders once" guard to carry the string, because these aren't views). **Don't re-attempt any of the six by this method; a live Phoenix probe (breadcrumb strings, or a decompiler pass on whatever calls into the `voice::` module generically) is the only concrete next step left, not more static string scanning.**

**`voice::stage_ops` resolves, and gives a real, useful, if differently-shaped, finding.** Unlike the six above, `stage_ops`'s own occurrences include a genuine `Render`-shaped type, `stage_ops::TopicForm` (4 distinct `.rdata` copies, at `0x1494c779`/`0x149664c0`/`0x14a169b8`/`0x14a6d1c0`), alongside a cluster of closures for the stage moderation actions themselves: `save_topic`, `set_speaker`, `set_suppressed`, `move_self_to_audience`, `move_member_to_audience`, `set_everyone_request_to_speak`, `invite`, `set_hand`, `end_stage` (all `::{{closure}}`, all in the same `.rdata` region as the `TopicForm` copies). `funcs_using` on the four `TopicForm` copies gives 6 distinct guard functions: `0x47c20d0`, `0x484000f` (from copy 1), `0x4985b60`, `0x49d9a5a` (copy 2), `0x517a6a7` (copy 3), `0x5674fdf` (copy 4).

**`0x47c20d0` sits in a clean, confirmed `.rdata` array — but the record shape is `{fn0, fn1, size, align}` (4 words, 32 bytes), not the `{drop,size,align,fn0,fn1}` (5 words, 40 bytes) shape documented everywhere else in this file.** Read as raw qwords from `0x1494d2a0` onward, six back-to-back 32-byte records, each `align=8` and a distinct `size`:

| Record base (`.rdata`) | fn0 | fn1 | size | align |
|:---|:---|:---|:---|:---|
| `0x1494d2a0` | `0x47c0520` | `0x4775e10` | `0x248` | `8` |
| `0x1494d2c0` | `0x47c0930` | `0x4775ec0` | `0x148` | `8` |
| `0x1494d2e0` | `0x47c1290` | `0x4775f60` | `0x268` | `8` |
| `0x1494d300` | `0x47c1a20` | `0x4776010` | `0x268` | `8` |
| **`0x1494d320`** | **`0x47c20d0`** (our guard) | `0x47760c0` | `0x768` | `8` |
| `0x1494d340` | `0x47c2950` | `0x4776170` | `0x278` | `8` |

No zero-valued "drop" slot appears anywhere in or around this run (checked a 0x30-byte window either side) — this is a real, different, equally-clean repeating structure, not a misreading of the usual one. Read together with the closure names sitting in the same `.rdata` region (`save_topic`, `set_speaker`, `set_suppressed`, `move_self_to_audience`, `move_member_to_audience`, `set_everyone_request_to_speak`, `invite`, `set_hand`, `end_stage`), the likeliest interpretation is that this is the Stage-channel moderation panel's own per-control record array — one `{fn0, fn1, size, align}` entry per button/action, `size` being that action's own closure-capture state size. **Not confirmed as that specific interpretation; confirmed as a real, clean, repeating `.rdata` structure that our guard function is a direct member of.**

`0x47c20d0` itself (`.pdata` bounds `[0x47c20d0, 0x47c2674)`, 1444 bytes) is large and state-machine-shaped: `movzx eax, byte ptr [rcx+0x260]` reads a one-byte discriminant off its first argument, then `lea rcx,[rip+...]→0x14961a6c; movsxd rax,[rcx+rax*4]; add rax,rcx` dispatches through a 4-byte relative jump table — the same async-generator-`poll` dispatch shape already confirmed for `http_send_poll` in the HTTP-transport section above, not the small "renders once" debug guard this file's other `fn0`/`fn1` finds have been. Its paired `fn1` (`0x47760c0`, 90 bytes) is small and reads differently: `movzx eax, byte ptr [rcx+0x760]; cmp eax,0/3` branches to one of two calls (`0x4758f14` or `0x477820d`) before a shared tail — read as a discriminant-branch dispatcher (plausibly drop/cleanup glue for the action's captured state), not traced further. **Neither slot was positively identified as the click handler vs. the render body; this needs a further read, not assumed.**

**The other three `TopicForm` guards (`0x484000f`, `0x49d9a5a`, `0x517a6a7`, `0x5674fdf`) are found but not placed.** Each has real direct-`lea` callers (`calls_to` returns 1–2 callers apiece, all distinct from `push_entry`/the message-menu family), but none of the four has any `ptrs_to` hit at all — no 8-byte static pointer to any of them exists anywhere in `.rdata`/`.data` by this scanner's own search. Either they're reached through a different (narrower-aligned, or `.data`-section-only-partially-scanned) table this toolkit's `ptrs_to` doesn't cover, or they're called directly (`call rel32`) from a shared dispatcher the way `HomeAccountSelector` was (2.3.17 section above) rather than through a vtable. Not resolved this pass.

**Net result for 2.3.16's own done-criteria:** this pass gives a real, confirmed anchor for "camera/stage controls generally" (the `stage_ops::TopicForm` record array above — `end_stage`/`set_speaker`/`set_suppressed`/`move_*_to_audience`/`invite`/`set_hand`/`save_topic` are exactly the stage moderation actions a plugin would want to hook or add to), but **does not** resolve anchors for CallTimer or VolumeBooster specifically — `ptt`, the leaf the task flagged as "a good anchor for VolumeBooster/mute-related features," is one of the six confirmed dead ends above. Those two pieces of the task remain open; the next concrete step for either is a live Phoenix probe, not more static string scanning against these particular names. Static only, Phoenix not run.

**2.3.17's candidate (`0x5051783`) read for its first ~0x130 bytes: structurally consistent with a real account-panel builder, not confirmed further.** It's a long, straight-line sequence of `mov rcx, [r15]` (dereferencing the same object repeatedly) followed by a call, repeated a dozen-plus times with no branching — the shape of a function reading many fields off one state struct (user info, premium/boost status, notices) in sequence before composing UI from them, consistent with "build the account panel." Not traced into any of the dozen+ callees to confirm which produces the actual visual element (would need to go much further into the function's remaining ~6700 bytes). Static only, Phoenix not run.

## 2.3.23: a real title-bar anchor for the toolbox button (2026-11-27)

Per the earlier finding, PhoeCord's toolbox button has no native Discord feature to wrap — it's new UI added wholesale, needing only an *anchor point* next to Discord's own title-bar controls. `discord_desktop::ui::title_bar::TitleBarModel` resolves cleanly via the same method as this session's other vtables:

| Vtable record | drop | size | align | fn0 | fn1 |
|---|---|---|---|---|---|
| `0x149e0038` | `0x0` | 0x18 | 8 | `0x4f90950` | `0x4f3eba0` |
| `0x149e0060` (next record, same array) | `0x0` | 0x18 | 8 | `0x4f90960` | `0x4f3f130` |

Both clean, no ambiguity (same shape as `ComposerView`/`ShellUserPopout`/`ShellModals`/`VideoView`/`PermissionWatch`). This is the title bar's own render entry — the right anchor for 2.3.23 (attach the toolbox button beside Discord's native title-bar controls), not a toolbox-specific function (there still isn't one, confirmed earlier). Two other `TitleBarModel` guard functions were found but not inspected (`0x4bfc31d`, `0x5056724`, `0x505f51d` — more occurrences of the same type, likely different embedding contexts, not needed once one clean instance is confirmed). Static only, Phoenix not run.

## 2.3.19: ChannelListModel resolved, RailModel re-settled (2026-11-27)

**Found the actual bug in the earlier "RailModel doesn't fit the shape" conclusion: inconsistent reference point, not a real anomaly.** Every vtable this session was found via `ptrs_to` on *either* the trampoline (`fn0`) *or* the direct guard (`fn1`) — whichever `calls_to` happened to surface first — and the record's fields sit at different relative offsets depending on which one matched (`p`). Re-deriving both conventions and cross-checking:

- **`ChannelListModel`** (matched via its `fn1`, the guard): `{drop=0x4c289a50, size=0x18, align=8, fn0=0x4c28e330, fn1=0x4c28bac0}` — clean, confirmed, no ambiguity once read with the right offsets.
- **`RailModel`** (matched via its `fn0`, the trampoline, at `0x14996238`): `{size=0x40, align=8, fn0=0x4b40060, fn1=0x4b30180}` confirmed — these four fields read correctly either way. The one real oddity: `ptrs_to(0x4b30180)` (the guard) returns **two** locations, `0x14996240` (this record's own `fn1` slot) *and* `0x14996248` (one word further) — i.e. an **adjacent, different vtable record also uses `0x4b30180` as its own `fn1`**, the same kind of shared-thunk reuse already confirmed for `drop` fields elsewhere (`ComposerView`/`ShellUserPopout`/`VideoView` all share `drop=0x49df0`). Not a parsing error, not "doesn't fit the shape" — the `fn0`/`fn1`/`size`/`align` fields are all real and correctly read; only the `drop` field's exact slot for `RailModel` specifically wasn't nailed down (the word where it should be, `0x14996220`, holds `0xee320` rather than `0`, unlike every other record this session whose `drop` neighbour was `0`) — worth one more look, not treated as broken.

Both `RailModel` (server rail) and `ChannelListModel` (channel list) now have usable vtable addresses for 2.3.19, on top of the already-confirmed guild rail icon render (`0x4b7844b`, reassigned from 2.3.11 earlier). Static only, Phoenix not run.

## 2.3.17: the account-panel candidate confirmed, directly (2026-11-27)

Continued disassembling `0x5051783` (the 6853-byte candidate from the call-chain walk) past its first ~0x130 bytes. At `0x5051a7f`: **`call 0x535e6c3`** — that address is `HomeAccountSelector`'s own trampoline, the exact function this whole search started from (the type-name-confirmed `platform::app_icon::HomeAccountSelector`). This directly confirms `0x5051783` is the account-panel composition function: it builds the `HomeAccountSelector` element as one of several sub-elements it assembles (the surrounding code builds and copies several other small structs — plausibly notices, status indicators, and the player/toggle row the task asks for) before returning. **2.3.17 is now confirmed, not just a candidate** — `0x5051783` is the account-panel build entry, with `0x535e6c3` (`HomeAccountSelector`, called via direct `call`, not a vtable — same as found earlier) as its account-selector sub-element and the natural inner anchor for `SpotifyControls`-style additions. Static only, Phoenix not run.

## 2.3.4: `RowView` vtable slots — `request_layout`/`paint` ruled out by code, not just by absence; real evidence points at `app.rs`'s generic update machinery instead (2026-11-27)

Picks up the still-open question from the "Fourth pass" correction above: what do `fn0`/`fn1` of the `{drop,size,align,fn0,fn1}` vtable family (RowView's own vtable at `0x1496ffe0`, and by extension `ComposerView`/`ShellUserPopout`/etc.) actually do. Method: static only, same build (`0.1.0.2208`), `tools/bin.py` + `tools/x86.py` (capstone), no Ghidra, no live Phoenix. Followed the task's candidate approach 1 (disassemble a monomorphized `request_layout`-guard function for an unrelated type) and candidate approach 2 (find the generic dispatch that consumes a vtable pointer like RowView's), in that order; both gave real, checkable answers.

### Approach 1: the ~1400 monomorphized guards never go through a vtable at all

`B.occurrences()` on the three full panic strings confirms the recon's existing count: **39 distinct `.rdata` copies each**, `funcs_using()` on one copy of `"must call request_layout only once"` gives **29 distinct guard functions** from that copy alone (≈1400+ across all copies, matching the earlier estimate), evenly spaced ~0xf73 bytes apart — one compiled instance per concrete `Element` impl, as expected.

Disassembled four of these guards in full (`0xc29f07`, `0xc2ae7a`, `0xc2bded`, `0xc2cd60`, all `0x1b9` bytes). Every one has the identical shape: check a per-instance "already called" byte (`[r12+0x358]`), panic via `call 0x13114b70` with the exact string if already set, otherwise set it and call a short, fixed sequence of helpers — four of which are **the same address in every one of the four guards checked** (`0x8456860`, `0x8af6a30`, `0xbdb71a`, `0x5d7ebd` ×2 — shared, generic infrastructure, e.g. `0x8456860` turns out to be a `#[track_caller]`-style location lookup, unrelated to layout/paint itself), and exactly **one call that differs per guard** (`0xb91e152`, `0xb91e525`, `0xb91e8f4`, `0xb91ecc3` — evenly spaced ~0x3cf bytes apart, one per concrete type): this is the real, monomorphized, type-specific `request_layout` body.

**Checked, not assumed: none of these four per-type bodies is ever reached through a vtable.** `B.ptrs_to()` on all four returns **empty** — no 8-byte pointer anywhere in `.rdata`/`.data` holds any of these addresses. Every call to them, in every guard, is a direct `call rel32`. This is the Rust compiler devirtualizing `fn request_layout<E: Element>(&self, ...)` at the monomorphization site, because the concrete `E` is known at compile time there — the exact same reason `RowView` itself is constructed through a direct `call` to the generic registration dispatcher rather than through a vtable (2.3.4's earlier section). **Consequence: the whole approach-1 plan ("find a function that DOES reference these strings, see what vtable it calls through") doesn't apply here — these functions never call through a vtable of this shape, so there is no sibling vtable to read `request_layout`/`paint`'s slot order off of.** This is itself new evidence (not merely absence, this time with code read and checked), on top of the Fourth pass's string-matching result, that the `{drop,size,align,fn0,fn1}` family isn't `dyn Element`'s own vtable.

### A shared discovery along the way: Control Flow Guard funnels every indirect call through one fixed stub

While reading the per-guard calls, the one truly indirect call inside the guard (there isn't one — all direct) led nowhere, but the same pattern turned up inside `fn0`/`fn1` themselves (below): `call qword ptr [rip+disp]` where the resolved `.rdata` slot is **`0x17e47cf0`** in every single case checked, regardless of which vtable or which caller — including the entity-dispatcher (`0x8784dd0`) and both of RowView's own vtable methods. Part 1's binary inspection already found `GUARD_CF` set in `DllCharacteristics`; this is that control-flow-guard mechanism in practice: a true indirect call (`call rax`) gets compiler-rewritten into "load the real target into `rax`, then `call` through one fixed, process-wide dispatch-check slot," so the *slot* a disassembly shows is never type- or trait-specific — only the register loaded into `rax` right before it is. **Methodological note for future static vtable work on this binary:** scanning `.text` for the literal byte pattern of `call [reg+0x18]`/`call [reg+0x20]` (tried first, before this was understood) returns hundreds of hits that are mostly unrelated memory-operand call forms, not real vtable dispatch through those slots — CFG means the actual indirect jump never carries the vtable offset in its own encoding at all. Reading from a known vtable pointer outward (as 2.3.4's earlier pass did) remains the reliable method; blind pattern-scanning for indirect-call opcodes is not.

### Approach 2: RowView's own fn0 (`0x497b8f0`) and fn1 (`0x497bc60`), read in full

Both were only partially read in the earlier pass (fn0 to its mid-body cache check; fn1 not read at all). Read both to their end this pass:

**Shape, both functions:** take a vtable-shaped pointer in `r8` (not `rcx`'s own object), do `call qword ptr [r8+0x18]` (through the CFG stub above, `rax` pre-loaded from `[r8+0x18]`) into a 16-byte stack buffer, then `pcmpeqb`/`pmovmskb` that buffer against a constant 16-byte value at `0x14963240` (the same sentinel-equality check noted but not explained in the earlier pass). **On a match (the "empty"/sentinel case), both functions panic** — via `call 0x131148e0`, disassembled this pass and confirmed to be the generic `core::option::Option::unwrap()`-on-`None` panic shim (it loads the literal string `"called \`Option::unwrap()\` on a \`None\` value"` and calls the formatter). The `Location` each passes it:

| Vtable slot | Panic `Location` (file, line, col) |
|:---|:---|
| `fn0` (`0x497b8f0`), both panic arms | `gpui-pre/src/app.rs`, line **3539**, col 39 / line **3540**, col 44 (the two arms of this one function cite adjacent lines) |
| `fn1` (`0x497bc60`), both panic arms | the same `app.rs` string, same two adjacent lines |

Both resolve to **`external/+desktop_crates+ld_desktop_src/misc/incubator/libdiscord/desktop/vendor/gpui-pre/src\app.rs`** — the exact same source file (and vendored-GPUI module) that 2.3.1's `ManaTheme` finding already identified as GPUI's generic `App`/context machinery (`cx.global::<T>()` lives there too). **`element.rs` — where GPUI's real `Element::request_layout`/`prepaint`/`paint` live, and where the three already-ruled-out panic strings' own `Location`s would point — is a different file.** This is now a second, independent, code-level reason (not just "the three strings don't show up") that `fn0`/`fn1` are not `Element::request_layout`/`paint`: their own internal panic sites cite the wrong source file for that trait.

**On the non-panic path, both functions then call `0x8774940`**, disassembled this pass: `cmp rax,-1; lock inc qword[rax+8]; jle <overflow panic>` — the textbook shape of cloning a reference-counted handle (`Arc`/`Rc::clone`, strong-count increment with the standard overflow guard), copying an `f64` field alongside it. So both vtable methods, after an internal "unwrap this lookup or panic" step through another nested vtable-shaped pointer, go on to **clone an `Arc`-like handle** before doing anything else — a shape that fits a generic "borrow/update this entity's state" accessor far better than `paint`/`request_layout`, which in GPUI's real API operate on `&mut Window`/`&mut App` directly and don't need to clone a refcounted handle to do their job.

**`fn0` (0x497b8f0, 544 bytes) vs `fn1` (0x497bc60, 182 bytes):** past the shared unwrap-and-clone opening, `fn0` goes on to call `0x4a53e0c` (bool-returning, gates a further branch), `0x49a9cb0`, `0x48d7c39`, `0x49aa0e8` and `0x48d895b`, reading and writing several fields at fixed offsets off its own `r15` argument (`+0x105`, `+0xe8`, `+0xf8`, `+0xa0`, `+0xc0`) — a longer, branchier body. `fn1` is shorter and more direct: after its own unwrap-and-clone, it adds `0xb8` to one argument and calls `0x49b04ee` once, then a short tail. None of these further callees were individually read this pass (out of scope for the question asked; flagged for whoever needs the rest of either body).

**Not re-derived, left as-is from the earlier pass (still holds):** `0x1496ffe0`'s own shape (`{drop,size,align,fn0,fn1}` ×2, back to back), the thunk-vs-direct oddity at `+0x18`/`+0x40`.

### A second look at the registration dispatcher (`0x8784dd0`) — it doesn't consume RowView's `fn0`/`fn1` either

Read `0x8784dd0` (616 bytes) in full — the function `calls_to`/`xrefs` on the `RowView` string already identified as the one passed the vtable pointer `0x1496ffe0` as its 6th (stack) argument, the same function `gpui-lifecycle.md` calls `FUN_148784dd0` in the reference build. Its body: splits its 2nd argument (`rdx`) into two `u32` halves (`esi`, `edi`) and uses them as an **index/generation pair** into a table reached off its 1st argument (`[rcx+0x50]`/`[rcx+0x58]`, with a per-slot generation byte at `+6` and a type-tag word at `+0`) — the standard shape of a GPUI-style `SlotMap`/`EntityMap` lookup, not anything RowView-vtable-specific. On a hit it reads a function pointer from the found row at **`+0x20`** and calls through it (again via the same `0x17e47cf0` CFG stub) with the row's own value pointer — **a different indirect call, through a different pointer, than `fn0`/`fn1` of the vtable this section is about.** The `0x28`-byte vtable pointer it received as argument 6 is stored into a local struct (`[rbp-0x40]`/`[rbp-0x48]`) and passed along to `0x87702a0`, but never itself dereferenced at `+0x18`/`+0x20` inside this function. **So: the vtable pointer RowView's construction site hands to this dispatcher is not consumed by `fn0`/`fn1` here — it's handed off intact to something else (`0x87702a0`, not traced this pass) for later use**, consistent with "register this entity's render vtable for later dispatch" rather than "call its render method now." The panic path here (`rdx` exceeds valid state) cites a *different* `app.rs`-relative `Location` pair (two more adjacent lines, not read this pass) through the string "update" (`0x16466a48`) and a format call — i.e. this is almost certainly `Context::update`'s own "called `.update()` on an entity that no longer exists" panic, the generic entity-update path GPUI uses everywhere, exactly the kind of code `fn0`/`fn1`'s own `app.rs` citations point at too.

### Net result

**`fn0`/`fn1` are confirmed, by two independent pieces of code evidence (not absence), to not be `Element::request_layout`/`paint`:** (1) the ~1400 real, monomorphized `request_layout` bodies for other types are never reached through any vtable at all, so there is no sibling vtable of this shape to compare against; (2) `fn0`/`fn1`'s own internal panic sites cite `gpui-pre/src/app.rs`, the same file that already houses `App`'s generic `global::<T>()`/entity-update machinery (2.3.1), not `element.rs`. Both methods share a near-identical opening (unwrap a lookup through a nested vtable-shaped pointer at `+0x18`, panic through the generic `Option::unwrap()` shim on failure, then clone an `Arc`-like handle) before diverging into different, longer bodies. The most likely reading, not confirmed: **`fn0`/`fn1` are a pair of `Render`-trait-level view-update/render-dispatch methods** (matching the Fourth pass's own hypothesis, "a `View<T>`'s `render()` runs once per frame," now with code-level support instead of a guess), not `Element`'s three-phase layout/paint lifecycle — but which of the two is which, or whether they're better described as something else entirely (e.g. an "update" / "render" pair, or "render" / "something that runs only when the view is dirty"), is **still open**. Concrete next step for whoever continues: trace `0x4a53e0c` (the bool gate inside `fn0`) and `0x49b04ee` (the one extra call in `fn1`) — one of these two is the most likely place to find a frame-counter or dirty-flag check that would finally distinguish the two semantically. Not attempted this pass; static only, Phoenix not run.

## 2.2.2 resolved: `http_send_poll`'s `Ready`/`Pending` niche, from the existing dump (2026-11-27)

Closes the open item at the end of "HTTP response: `poll`'s output layout and the generator ABI (2.2.2, 2026-11-27)" above ("not disambiguated, flagged rather than guessed"). Same build, same artefact: `local_dumps/re/http_send_poll_full.txt`, the 1709-instruction linear capstone dump already taken for that section (bounds `[0xff32050, 0xff34530)`, from `func_of`/`.pdata`). No new disassembly pass was needed — the dump already contained everything below; this pass re-read it with the two candidate sites as the explicit question, plus one `bin.py` read of the `.rdata` jump table's raw dwords (`base+0x140000000`, offset `0x173a9208`, 20 four-byte RIP-relative-style displacements) to check where each resume state actually dispatches to. Method is fully static: no Phoenix process was started, nothing executed.

**Verdict: both candidate sites are `Poll::Pending`, not `Poll::Ready(Err(_))`. Confirmed, not inferred — see the dispatch-table argument below, which is conclusive on its own.**

**The two sites, re-read together.**

| Site | RVA | Guard | On the guard's branch | Generator state written |
|:---|:---|:---|:---|:---|
| A | `0xff330a1`–`0xff330c1` | `cmp r13, -1` (earlier, `0xff32db1`) selects this block; inside it, the mainline re-checks `cmp r13, -2` at `0xff330a1` — `r13` comes from a stack scratch cell (`[rbp+0x340]`) last written by an inner call's result a few instructions up, or set to `-1` explicitly on a different sub-path (`push -1; pop r13` at `0xff32faf`) | `mov qword ptr [rbx], 0xfffffffffffffffe` (one qword only) → `al = 3` → `jmp 0xff33762` | `self+0x160 = 3` |
| B | `0xff332d1`–`0xff332fb` | `cmp r12, -3`, `r12` loaded from the same kind of scratch cell (`[rbp+0x340]`, reused/overwritten since site A), fed by a different inner call (`call 0xfd186d6`) a few instructions up | `al = 3` written to two other scratch cells, then `mov qword ptr [rbx], 0xfffffffffffffffe` → `al = 4` → `jmp 0xff3375b` | `self+0x160 = 4` |

Both are reached by comparing an inner sub-result against a small negative sentinel (`-1`, `-2`, `-3` — one per distinct `.await` point in this generator's body, not one shared constant; `-1` already does double duty elsewhere in this file as the gateway dispatcher's own niche-packed `Poll` state, see "Gateway dispatcher ABI" above) and, on the match, writing **only the first qword** of the `0x80`-byte output — never the other `0x78` bytes — before returning. Neither site calls anything that looks like an error constructor, formats a message, or touches `self+0x438`/`self+0x168` (the `HeaderMap`/status fields already confirmed as `Response`'s own data). The `0xfffffffffffffffe` value itself is not invented for this purpose: the same immediate is written to a different scratch slot (`[rbp+0x990]`) in the function's own prologue (`0xff3206b`) as a generic "nothing produced here yet" sentinel, before anything has run — these two sites are reusing that build's standard "uninitialized/absent" tag, not minting a bespoke error code.

**The decisive check: is the written state a real resume point, or a corpse marker?** Read `self+0x160` back through the function's own entry dispatch (`movzx eax, byte [rdx+0x160]; jmp [table + eax*4]`, table at `.rdata` RVA `0x173a9208`, read directly with `bin.py`):

| State | Table target | What's there |
|:---|:---|:---|
| `1` (written by the shared success tail at `0xff33748`/`0xff3375b`, after the full `rep movsb` of all `0x80` bytes) | `0xff33f36` | `lea rcx, [panic-location]; call <fmt-fn>; ud2` — an unconditional trap, no further code. This is the standard Rust "future polled again after it already returned `Ready`" guard. |
| `3` (site A) | `0xff3212d` | Live code: reads a second, inner state byte (`self+0x610`) and dispatches through a *second* jump table (`0x173a923c`) to resume exactly where site A's awaited sub-future left off. |
| `4` (site B) | `0xff32260` | Live code: same pattern, a different inner state byte (`self+0x430`) and a third jump table (`0x173a921c`), resuming where site B's sub-future left off. |

State `1` is a dead end that panics (`ud2`) if the generator is ever polled again — the one true terminal/`Ready` state. States `3` and `4` are real, un-trapped resumption points the function is fully prepared to be re-entered at. A future that panics if polled after completion but is otherwise happily re-pollable from a saved state is exactly `Poll::Pending`'s contract, not `Poll::Ready(Err(_))`'s (an `Err` is also terminal — nothing in this build treats states 3 or 4 as terminal). This is checked, not guessed: both table entries were read as raw bytes and both land on ordinary instructions, not another trap.

**Where `Err(_)` would have to be, and why it wasn't found here.** The single `ret` at `0xff3377e` is reached from exactly three places (checked by grepping every `jmp`/`je` that targets it or its shared tail, `0xff33748`/`0xff3375b`/`0xff33762` — three, no more): the full-struct success path, and sites A and B above. There is no fourth site that partially or fully populates the output and returns through anything other than these three. The function's only other sink, `0xff3452e` (`ud2`, the landing pad every internal-invariant/`unreachable!()` panic in this function funnels into — checked, it is itself just one bare `ud2`, not a path back to `ret`), is unrelated: those are compiler safety nets for array-bounds/match-exhaustiveness, not HTTP-level error handling. So on the evidence actually walked, **`http_send_poll` itself does not appear to ever construct `Poll::Ready(Err(reqwest::Error))`** — either the transport error is turned into something else before reaching this function's `ret` (e.g. folded into a still-unidentified tag inside the "intermediate parsed-response struct" at `r12`/self+0x1f8, built by the un-traced calls at `0x261da80`/`0xe782f58` around `0xff33147`–`0xff33160`, which is where `Response`'s `HeaderMap` and status code are read from in the first place), or it genuinely needs a forced-failure live trace (DNS failure, refused connection, TLS error) to surface a fourth path this static pass didn't reach. Flagged, not guessed: tried harder per the task, and this is the honest result — the `Ready`/`Pending` half of the question is now closed, the `Err` half is narrower than before (one concrete place to keep looking — the intermediate-struct builder — instead of "the whole function") but still open.

**Practical consequence for 2.2.2.** A hook on `http_send_poll` that wants `on_response` only needs to handle: `self+0x160 == 1` on return ⇒ a real `Response` was just written to the sret pointer (`0x80` bytes, layout as in the table above); any other returned state ⇒ `Pending`, not a response and not (as far as traced) an error — treat it as "try again later", not as a failure. The existing recommendation to hook `http_send` instead and read the inner `reqwest::Response`/`Error` directly (sidestepping this struct and its still-partly-unverified `+0x60`/`+0x70` fields) remains the lower-risk option for anything that needs the error path specifically.

Not re-verified on a second build; static only, Phoenix not run.

## 2.3.16 (voice and audio), second pass: literal-string anchors for `user_volume::slider_for` and a corroborated `channel-*-voice-elapsed` CallTimer site (2026-11-27)

For buslan's 2.3.16, continuing after the first pass above (`voice::stage_ops::TopicForm` resolved; `ptt`, `set_camera_enabled`, `camera_preview_entry`, `select_voice_channel`, `watch_stream`, `watch_stream_and_transition` confirmed dead ends — none of that was repeated here). This pass drops the `voice::<leaf>` module-path search (exhausted) for the task's own suggested angle: literal UI-copy/settings-key strings a volume slider or a call-duration display would need, then `refs_to`/`funcs_using` on whichever hit is a type-name path or has a direct code reference, same tools (`bin.py`/`x86.py`) and method as the rest of this file.

**String survey.** `VolumeBooster`, `Volume Booster`, `CallTimer`, `call_timer`, `call-timer`, `volume-boost`, `voice-duration` — all **zero occurrences** (Vencord's own plugin/internal names, as expected; not in Discord's binary). Of the strings that did hit, two leads went somewhere and the rest (`call-duration`, `call_duration_start`, `call_time`, `::timer`, generic `mm:ss`/`%02d:%02d` clock-format literals) are confirmed or presumed dead ends below.

### VolumeBooster: `user_volume::slider_for` resolves to a real, feature-specific entry function

`user_volume` (5 occurrences) includes a genuine Rust type-name path, not just a closure tail — read back with the full-path rule this file has used since the `ComposerView`/role-menu sections (a truncated tail gives false negatives): `discord_desktop_voice::voice::user_volume::slider_for::{{closure}}::{{closure}}` at RVA `0x137ef09b`. `refs_to`/`funcs_using` on the **full** string (not the `user_volume::slider_for` tail alone) gives exactly **one** direct `lea` xref, from function `FUN_80b50b5` (RVA `0x80b50b5`, 175 bytes).

`FUN_80b50b5` disassembles cleanly: it builds a `core::panic::Location`-shaped record from the string (length `0x4f` = 79, matching the full path's byte length) via a call to `0x5c7c42e` — confirmed generic (2383 distinct callers across the binary, almost certainly the build's shared `Location::new`/`#[track_caller]` plumbing, not feature code) — then copies its incoming register args (`rdx`, `rsi`, `r8`, `r9`) into a stack record and tail-calls its **sole** callee, `0xe161786` (131 bytes). `calls_to(0xe161786)` returns exactly one caller — `FUN_80b50b5` itself — so this inner function is genuinely feature-specific, not shared scaffolding. `0xe161786` in turn calls two more generic helpers (`0x71bcae0`, 1237 callers; `0x3a3628`, 2571 callers — GPUI element-id/registration plumbing by their fan-in) and one call that lands in the same self-referential "many near-identical `jmp` trampolines, all loading one shared string" shape already documented in this file as the generic panic/`expect()` dispatch table (not traced further; adding nothing feature-specific).

**Net read:** `FUN_80b50b5` is the compiled entry stub for the `user_volume::slider_for` closure — i.e. the render/build call for the per-user volume slider element in the voice panel. This is a genuine, singly-resolved anchor, **not yet** the function that reads or clamps the volume percentage itself (that logic, if distinct, is further down this call chain or in a sibling function this pass didn't reach).

**Same method, a sibling (not this task's) feature confirmed too — recorded so it isn't re-discovered later.** The adjacent string `discord_desktop_voice::voice::stream_volume::button::{{closure}}::{{closure}}` (RVA `0x137fa3e9`) and `discord_desktop_voice::voice::stream_volume::send_pending::{{closure}}` (RVA `0x137fa62c`) each resolve the same way, to one caller apiece: `FUN_80b51b8` (175 bytes) and `FUN_80b7d27` (175 bytes), both the same wrapper shape as `FUN_80b50b5` above. `stream_volume` is the **screen-share/stream** audio volume control (a sibling of `user_volume`, not VolumeBooster's per-user target), kept here only as a cross-check that the method generalizes and so a future pass doesn't waste time re-finding it.

**Settings-key / telemetry string, not the setter.** The literal `"user-volume"` (a settings/analytics key, 3 occurrences) resolves to three single-caller sites (`FUN_38f1ed0`, `FUN_3949a10`, `FUN_509af3c`). Disassembling the first: it builds a telemetry breadcrumb record pairing the event name `"USER_VOLUME"` with the property key `"user-volume"` (a hashed-constant-tagged record, the same shape this file's other analytics-breadcrumb sections use) — this is instrumentation that fires when a user's volume is changed, not the clamp/setter itself. Recorded as a confirmed "something changed the user's volume here" telemetry point, in case it's useful for finding the real setter by walking its caller, but **not** an anchor for the 200 %-cap removal the task actually needs. No `2.0f`/`200`-as-clamp-constant was found near any of these three sites in the time spent; `"200%, steps of 10offDisabled"` (RVA `0x16582dd6`) is a UI a11y-label fragment for a slider with a 200% max and step-of-10 — a real confirmation that **some** slider in this build is capped at 200% with 10% steps, matching the task's description of the normal cap, but it gave no direct code xref (`refs_to`/`ptrs_to`/`funcs_using` all empty) and so is a dead end as an anchor, same shape as the file's other UI-label dead ends.

### CallTimer: `channel-*-voice-timer`/`channel-*-voice-elapsed` element-id pair, corroborated twice

`"elapsed"` alone has 45 occurrences, far too generic; filtering by nearby context for `call`/`voice` narrowed it to two UI element-id string pairs, each a direct, single-function `lea` xref:

| Pair | RVA | Caller function | Size |
|:---|:---|:---|:---|
| `"channel-tab-voice-timer"` / `"channel-tab-voice-elapsed"` | `0x14946e90` / `0x14946ea7` | `FUN_4709c21` | 928 bytes |
| `"channel-voice-timer"` / `"channel-voice-elapsed"` | `0x149ff6c0` / `0x149ff6d3` | `FUN_50a60ec` | 21,284 bytes |

Both strings of each pair `lea` from the *same* function — one apparently the channel-list sidebar row (the `-tab-` variant), the other a much larger function (likely the voice-channel header/view; too large to read in full this pass). Disassembling `FUN_4709c21` around its two `lea` sites: it builds the `"...-voice-timer"` element id (length `0x17`=23) as one child element, runs it through what is by now a recognizable generic element-builder chain (`0x8457500`, `0x8ed1c21`, `0x643c240`, `0x8f1dac0`, `0x8f1db51`, `0x8f1d949`, `0x8ce30d0` — not individually identified, but every one recurs verbatim at the matching offsets in `FUN_50a60ec` too, so they're shared GPUI plumbing, not coincidence), then branches on a small state tag (`ecx` 0/1) read from a nearby struct to pick between two field offsets (`+0x40` / `+0x10` off the same base), and immediately before building the `"...-voice-elapsed"` text element (via `0x4529d54`), reads **`mov r8d, dword ptr [rax + 0xab4]`** — a 4-byte field off that same state pointer — and passes it into the element build (`0x8ce3730`).

**`FUN_50a60ec` reproduces the identical shape at its own `-voice-timer`/`-voice-elapsed` site**, byte-for-byte the same sequence of generic callees in the same order, the same `ecx` 0/1/2-tag branch pattern (extended here to a third branch), the same `[rax+0xab4]` dword read feeding the elapsed-element build, and — new in this instance — immediately after the elapsed text element is composed, `imul r8, rdi, 0x3e8` (**`×1000`**) on the next line. `0x3e8` = 1000 is the textbook seconds→milliseconds conversion constant, sitting directly in the data flow right after a dword that was just read off the same per-call state struct and fed into the "elapsed" label's build. This is corroborating, not conclusive: two independent call sites, in two different functions, building the same labelled pair of elements through the same generic chain, both keying off the same `+0xab4` field — but the field still was not read any further (no direct evidence it's a Unix timestamp vs. a duration-so-far vs. something else, and the `×1000` could belong to an adjacent, unrelated computation rather than this exact value).

**Net result for 2.3.16's own done-criteria.** This pass adds: (1) a confirmed, singly-resolved entry function for VolumeBooster's per-user volume slider render (`FUN_80b50b5` / RVA `0x80b50b5`), reached by the full-path-string method rather than the exhausted `voice::<leaf>` search — not yet reaching the percent-value/clamp logic itself; (2) a candidate field offset, `+0xab4` off a per-voice-call state pointer, for whatever value feeds the CallTimer "elapsed" label, corroborated at two independent call sites (`FUN_4709c21`, `FUN_50a60ec`) with consistent surrounding code and one `×1000` immediate adjacent to it — a real lead, not a confirmed field semantics. Neither VolumeBooster's 200%-cap removal site nor CallTimer's exact timestamp/format function is confirmed yet; the dead ends from this pass (`"user-volume"`'s telemetry sites, the `200%` slider a11y label, `call-duration`/`call_duration_start`/`call_time`/generic clock-format literals) are recorded above so they are not re-attempted by the same method. Static only, Phoenix not run.

## 2.3.8/2.3.9: the 8-pointer table at `0x138d85d0` resolved — generic Arc-handle plumbing, not a `Request` builder or an `Error` variant; the chain to `0xdc49b40` still not directly shown (2026-11-27)

Picking up exactly where the previous pass stopped: the struct `0x3ed4f7a` builds (`rust_alloc(0xd0, 8)`, discriminant `0x111` at `+0x10`, pointer to `0x138d85d0` at `+0x18`) is now fully disassembled, and the 8-pointer table it points at is read and traced.

**The outer struct, read in full (`0x3ed4f7a`, confirmed by disassembly, not inferred):**

| Offset | Content | Source |
|:---|:---|:---|
| `+0x00` | `0` (zeroed) | `and qword [rax], 0` |
| `+0x10` | `0x111` | immediate |
| `+0x18` | pointer to `0x138d85d0` (the table below) | `lea`+store |
| `+0x20`–`+0x30` | 16 bytes copied verbatim from the caller's 4th argument (`rbx[0x00..0x10]`) | `movups` |
| `+0x30` | 8 bytes from `rbx+0x10` | `mov` |
| `+0x38` | 1 byte, a flag read from `rbx+0x18` | `mov dl, [rbx+0x18]` |
| `+0x40` | the function's own 2nd argument (`rdi` on entry) | `mov` |
| `+0x48` | the function's own 3rd argument (`rsi` on entry) | `mov` |
| `+0x50`–`+0x70` | 32 bytes written by the return value of a nested call to `0x7983b0` (522 callers — generic) | `movaps`/`movups` after the call |

**This rules out the "building an `Error` variant" reading from the previous pass, and the "`Request`-builder's own method table" reading too.** `+0x00` is zeroed, not a vtable pointer — a `dyn Error` trait object (or any Rust trait object) would need its vtable *at* offset 0 of the fat representation, not at `+0x18` with `+0x00` left `0`. And the discriminant `0x111` (273 decimal) is far too large for a 2–4-variant `Result`/`Poll` niche tag, which is what an `Error`-vs-`Ok` reading would need. So: **not confirmed as either a `Request` or an `Error`.**

**The table at `0x138d85d0` is 7 function pointers into `.text` plus one pointer into a *different* `.rdata` table of small integers — not the `{drop,size,align,fn0,fn1}` shape confirmed elsewhere in this file.** Read as raw qwords (RVAs, `BASE` subtracted):

| Offset from `0x138d85d0` | Value | What it is, by reading the code |
|:---|:---|:---|
| `+0x00` | `0x3f5b280` | sets the async-drop sentinel, saves a flag byte and `self`, then **calls `+0x30`** — clone-shaped |
| `+0x08` | `0x3f24340` | thin trampoline: `add rcx,0x50; call 0x4845fe0` — **717 direct call sites across the binary**: generic, shared, not specific to this chain |
| `+0x10` | `0x79da80` | thinnest possible accessor: `lea rax,[rcx+0x50]; ret` — 0 other callers |
| `+0x18` | `0x79e530` | atomic `lock xadd [rcx+0x10], -0x100`, and when the count lands on `0x100` **calls `+0x20`** — the mirror decrement of `+0x30`'s increment |
| `+0x20` | `0x79e4c0` | reads a vtable pointer through `[rcx]`, then calls a *fixed* function pointer loaded from a `.data` slot (`0x17e47cf0` → `0x130412c0`) — real drop glue; **349 direct call sites**: generic |
| `+0x28` | `0x3f5aa40` | the one substantial function in the table: `0x430` bytes, 0 other callers (specific to this chain). Fully disassembled — see below |
| `+0x30` | `0x3f5aa10` | atomic `lock xadd [rcx+0x10], +0x100`, overflow-checked (`js` → `call 0x131df240; ud2`, the same panic shape confirmed for `handle_alloc_error` elsewhere), returns a fat pointer `(data=rcx, vtable=0x138de2f0)` — **1 caller** (`+0x00` above): the Arc-clone primitive |
| `+0x38` | `0x138d5de0` | **not a function.** A *different* table: eight small integers (`8, 0xd0, 0x40, 0x50, 0x50, 8, 0x1a8, 0x40`) — `0xd0` is exactly this chain's own allocation size, so this looks like per-type size/layout metadata, not a sibling vtable |

**`+0x30`'s clone target, `0x138de2f0`, is the same 8-pointer shape again, with mostly different addresses** (`0x3f5aa10` repeated, `0x3f5b260`, `0x79da90`, `0x3f5a9d0`, `0x3f5b350`, `0x3f5bba0`, `0x79da90` repeated, `0x3f5b310`) — i.e. this is a **reusable, monomorphized pattern with many instances**, the same kind of sharing already confirmed for `drop` thunks and the "renders once" guard elsewhere in this file, not something unique to CDN fetches.

**Reading `+0x28` (`0x3f5aa40`, the one non-generic function) in full settles nothing new, but rules out an easy win.** Its 0x430 bytes call back into this same table (`0x3f24340`, `0x3f5b280`, `0x79e530`) plus three further targets: `0x1be392d` (0 callers, calls a panic helper `0x131148a0` — an inlined overflow check), `0x3ee4dfe` (3 callers, calls `0x10c0` — too low an address to be real code, likely an IAT thunk), and `0x48820d0` (410 callers — generic, itself calling a panic-helper-shaped address `0x13114b70`). **None of these, nor any instruction in `0x3f5aa40`, references `0xdc49b40`, `0x16e9f3f0`, or `0x16e9f408` directly** (checked by substring match over the full disassembly).

**Direct link check against the already-known CDN send, run fresh this pass:** `refs_to(0x16e9f3f0)` still returns exactly the two sites already on record (`0xdc07b3c`, `0xdc4640b`); `ptrs_to(0xdc49b40)` still returns exactly the one known vtable slot (`0x16e9f408`). None of this pass's new addresses (`0x138d85d0`, `0x138de2f0`, `0x3f24340`, `0x4845fe0`, `0x130412c0`, `0x3f5aa40`, `0x7983b0`, …) appear in either list, and `0x48c3938` (the shared fan-in step from the previous pass) has exactly three call targets — `0x18f4000` (425 callers), `0x473f674` (the already-confirmed 1-caller Arc-clone step), `0x49da0fd` (1039 callers) — no alternate branch was missed there either.

**Conclusion: genuinely inconclusive, for a specific and now well-understood reason.** The chain from `fetch_bytes` down through `0x48c3938` → `0x473f674` → `0x48cffb7` → `0x3ed4f7a` stays a tight, exclusive, 1-caller-per-step path the whole way — confirming (again) it's dedicated to this fetch, not shared code. But the structure it builds at the end is most consistent with **constructing or cloning a reference-counted handle** (an `Arc`-backed value wrapped in a hand-rolled 4-or-so-function dispatch table shaped like `clone`/`wake`/`wake_by_ref`/`drop`, not a trait-object vtable) rather than either a `Request` or an `Error`. Every function actually reachable from that table is either generic (717, 349, 410, 522, 425, or 1039 call sites — shared across the whole binary) or a dead end with 0 callers that itself only does inlined overflow/panic checks. There is no remaining *specific* code for static analysis to follow from here toward `0xdc49b40` — not because the connection doesn't exist (the zeroed `+0x00`/discriminant-`0x111`/cloned-handle shape is circumstantially consistent with wrapping the already-known CDN client or its send future, matching the "clones the Arc at self+0x38" finding from the first 2.3.8/2.3.9 pass), but because everything past this point is infrastructure code identical across hundreds of unrelated call sites, which by construction can't be told apart by address alone. Matching this file's own standard: flagged as unresolved, not guessed. A live Phoenix trace (same recommendation the previous two passes on this chain made) is the way to settle whether this handle's eventual `send` is `0xdc49b40`. Static only, Phoenix not run.

## 2.2.2 resolved: the local-reply recipe — a self-built `Box<dyn Future>` from `send`, no network, no real future's internals needed (2026-11-27)

For ken's `Verdict::Reply` (e.g. NoTrack answering `POST /science` locally). Picks up the open item left at the end of "2.2.2 resolved: `http_send_poll`'s `Ready`/`Pending` niche" above ("the existing recommendation to hook `http_send` instead … remains the lower-risk option") and the owner's ruling recorded in `docs/phase-2/README.md` 2.2.2/2.2.7: *a ready response future of the client's type, returned from `send` without the network.* Method: static only (`tools/bin.py`/`tools/x86.py`, capstone), reading `http_send` itself (RVA `0x7923400`, bounds `[0x7923400, 0x7923c20)`) end to end for the first time — every earlier pass read `http_send_poll` (the *response* future's `poll`) but not `send`'s own return convention. Also cross-checked against `crates/phoecord-loader/src/hooks/abi.rs` (already in the public repo, already tested): its `read_response`/`RESP_BODY`/`RESP_STATUS` constants, documented there as "read live … 2026-11-27", turn out to be exactly the write-side layout this section needed — the live read already settled the one thing the earlier static pass left open (the `+0x60`/`+0x70` fields), so this section does not re-derive it, only confirms where it sits in the bigger picture and adds the missing half (how `send` itself hands back a future, and how to fabricate one).

**`send`'s return convention — verified, not inferred.** `http_send`'s single `ret` (`0x7923be1`) is reached with `rax = rsi`, `rdx = rdi` (`0x7923bc8`/`0x7923bcb`). Both registers are last set at `0x7923bb0`/`0x7923bb3` (`mov rsi, rax; mov rdi, rdx`) immediately after a call to `0xfe0364a` — the same address the earlier pass already named as "the allocation" for the `0x618`-byte future. Read in full (`[0xfe0364a, 0xfe0368a)`, 64 bytes):

```
sub rsp, 0x30
[rbp-8]  = 0xfffffffffffffffe      ; async-drop sentinel (the file's standard "nothing here yet" tag)
[rbp-0x10] = rcx                    ; rcx in: pointer to a fully-built 0x618-byte local record
ecx = 0x618
call 0x413c0                        ; rust_alloc-family: ecx=size → rax=heap pointer
ecx = 0x618
rdi = rax; rsi = [rbp-0x10]
rep movsb                           ; memcpy the local record into the new heap allocation
rdx = [rip+0x75943fe]  -> 0x17397a80 ; FIXED immediate: the http_poll vtable, by lea
ret                                  ; returns (rax = heap ptr, rdx = 0x17397a80)
```

So **`send` returns its future as `(rax, rdx) = (data pointer, vtable pointer)`**, and the vtable pointer is not computed from anything in the request — it is the fixed constant `0x17397a80` (the same `{drop, size=0x618, align=8, poll=0xff32050}` vtable the earlier static pass already found), loaded by a plain `lea`. `0x413c0` (the allocator call inside `0xfe0364a`) was not chased further this pass; by shape (`ecx` in, pointer out, no other args) it is the crate's thin `rust_alloc(size, <fixed align>)` wrapper, consistent with the file's other allocator findings.

**This answers the task's question 1 and 3 together, without needing the real future's `0x618`-byte internal layout at all.** `Box<dyn Future<Output = Result<Response, Error>>>` is an ordinary Rust fat pointer: *any* `(data, vtable)` pair is a valid instance, as long as the vtable has the right shape and the `poll` it names has the right ABI for this `Output` type — which is fixed by the `Output` type alone (`Result<Response, Error>`), not by which concrete future produced it. The real generator's `0x618` bytes of saved async state, its `self+0x160` resume byte, its three jump tables — none of that is part of the contract a caller relies on; it is `http_send_poll`'s own private implementation. A local-reply detour on `send` does not need to resemble it:

1. **Allocate a tiny buffer for `self`** (`data`). It can be a ZST in Rust terms, but the allocation still has to come through the client's own allocator, because the vtable's `drop` slot will eventually be called on it through the client's own drop glue when the `Box` is dropped — 8 bytes, align 8, via `__rust_alloc` (RVA `0x456d100`, confirmed address, part 1 above) is enough; it is never read by our own `poll`.
2. **Point `rdx` (the vtable) at a vtable PhoeCord's own DLL owns**, not at `0x17397a80`: `{drop: fn(self), size: 8, align: 8, poll: our_poll_fn}`. A `Box<dyn Trait>`'s vtable pointer is just a pointer the caller calls through; nothing requires it to live in the client's own `.rdata` — reqwest/Rust never compares it against anything, it only calls `poll`/`drop` through it. `drop` can `__rust_dealloc` the 8-byte buffer and return; `poll` is PhoeCord's own function.
3. **`our_poll_fn(out: *mut u8, self: *mut u8, cx: *mut ())`** ignores `self` and `cx` entirely and writes the ready answer straight to `out`, then returns `out` in `rax` (matching the convention `http_send_poll` itself uses at every one of its three `ret`-reaching tails: `rax = rbx`, the same pointer it was handed in `rcx`). The exact bytes to write are **already specified and tested** in the public repo, `crates/phoecord-loader/src/hooks/abi.rs` (`POLL_READY_OK`, `RESP_BODY = 0x60`, `RESP_STATUS = 0x78`): word 0 of the `0x80`-byte `out` buffer is `0` for `Ready(Ok(_))`; `+0x60`/`+0x68`/`+0x70` are the body `Vec<u8>`'s capacity, pointer and length (not a `bytes::Bytes` — confirmed by a live read, per that file's own doc comment, superseding this file's own static-only "unverified" tag on those two fields from the "HTTP response: `poll`'s output layout" section above); `+0x78` is the `u16` status. The body bytes themselves must be allocated with the client's allocator (`rust_alloc`, part 1) so the client can `rust_dealloc` them later when it drops the `Response` — the same rule the request-body-replacement code (2.2.2, already live) already follows.
4. **The detour on `send` itself, not on `poll`,** is what makes this work for `Verdict::Reply`: the real network call never happens, because `our_poll_fn` is the only `poll` the caller ever sees for this one request. Every other request still calls the original `send` and gets the real future untouched (the existing 2.2.2 detour already distinguishes requests this way, per `docs/phase-2/README.md`'s 2.2.2 row).

**What is still open — unchanged from the earlier pass, now narrower.** `Poll::Ready(Err(reqwest::Error))`'s own in-memory shape inside the real `http_send_poll` is still not found (not needed for `Verdict::Reply`, which only ever answers `Ok`). Whether `abi.rs`'s `word 0 == 0` tag is the *general* `Result` niche (so a hand-built `Err` would need some other sentinel word 0) or specific to how `http_send_poll` happens to zero that word on its success path was not re-derived this pass; a local-reply detour never needs to produce `Err`, so this is recorded for completeness, not chased further.

## 2.3.1: `ManaTheme`'s own fields — typography and a size-scale table found; no colours in it, a sibling global (`gpui_base::theme::Theme`) with concrete HSLA-shaped defaults is the stronger lead (2026-11-27)

For matvee's 2.3.1. Picks up the open item from "GPUI theme global and message-row view" above ("nothing here reads past the accessor; the struct itself still needs its own pass"). Two independent angles, both static (`tools/bin.py`/`tools/x86.py`), Phoenix not run.

### Angle 1: reading `ManaTheme` through its 168 real callers

`calls_to(0x939b2c0)` (the accessor) gives 168 call sites in 138 distinct enclosing functions. Most (99 of 168) share one exact boilerplate tail — a generic element-style-resolution helper, not feature code — but a wider sample (every unique enclosing function) finds real, repeatable field reads straight off the accessor's return value (`rax`), confirmed by tracing which register holds it through each site rather than guessing from one example:

| Offset | Width | How many of the 168 sites read it | What the surrounding code does with it |
|:---|:---|:---|:---|
| `+0x00` | `u32`/discriminant | shared with every `+0x08`/`+0x10` read below | compared against `1`/`2`; gates whether `+0x08` (or `+0x18`, `+0x28`) is a real pointer |
| `+0x08` | pointer | — | `lock inc qword [ptr]` when `+0x00 == 1` — an `Arc` refcount cell, cloned in place |
| `+0x10` | `u32`/discriminant (99 sites) | 99 | compared against `1`/`2`; selects whether the pointer at `+0x18` is used as-is, `+0x10`, or `+0x40` before the caller reads further fields off it (see "Angle 1, indirect fields" below) |
| `+0x18` | pointer (91 sites) | 91 | base pointer into a second, larger structure — not read directly for its own sake, always adjusted first |
| `+0x20`/`+0x28` | optional pointer pair (48 sites) | 48 | `cmp r8,-1` (`None` sentinel) before a second `lock inc` — a second, optional `Arc` |
| `+0x30`/`+0x38` | pointer pair (44 sites) | 44 | same shape again — a third `Arc`-like slot |
| `+0x40`..`+0xa0` | `0x60` bytes | (read by `0x310583`, the shared font-style helper above) | copied verbatim into a scratch buffer; never branched on by field, so read as one opaque sub-record |
| `+0xa0` | `u8` tag | 2 | `== 2` selects whether `+0xa1`/`+0xa4` (two `u32`) are read |
| `+0xa8` | `f32` | 5 | compared against the constants at `0x132cdc90`/`0x132cddb0` elsewhere — a size/weight threshold, not a colour (one `f32`, not a 4-wide quad) |
| `+0xac` | `u32` | 2 | — |
| `+0xb1` | `u8` | 3 | flag |
| `+0xb2` | `u8` | 1 | flag |
| `+0xb3` | `u8` | **41 — the single most-read field in the whole sample** | a mode/flag byte: gates everything from the font-style helper's branch to (at `0x91c752e`) whether a 4×16-byte `movups` read runs at all — but that read is off a *different* register (`rbx`, set earlier in that function, not traced back to `+0x18`'s chain this pass), so it is **not** confirmed as a `ManaTheme` field itself; flagged, not claimed |
| `+0xb4` | `u8` (2 sites) / `u32` (the font helper) | — | inconsistency between the two readings not resolved this pass |
| `+0xb6` | `u8` | 1 | — |
| `+0xb8` | `u8` | 14 | compared against `1`/`2` at different sites — a scale/zoom-like tag |
| `+0xc0` | `u32` | 1 | — |

**Angle 1, indirect fields — through `+0x10`/`+0x18`, not on `ManaTheme` directly.** At several sites (`0x63190c9`, `0x624ec10`, `0x9214cec`, `0x9218458`, `0x8cbc447`, `0x92e924f`), the same preamble repeats: `rcx = [rax+0x10]` (tag), `rax = [rax+0x18]` (base pointer — **overwrites the `ManaTheme` pointer**), then `rax += 0x10` or `rax += 0x40` depending on the tag, and only *then* is a field read off the adjusted `rax`: `+0x70`, `+0x90`, `+0x94`, `+0x1a0`, `+0x1a8`, `+0x1b4`, `+0x1cc`, `+0x29e`, `+0xaa8`, `+0xac0`, `+0xab8`, `+0xac8`, `+0xae0`, `+0xbb0`. One site (`0x92e924f`) dispatches through a jump table (`.rdata` RVA `0x165b51d8`) keyed by an *unrelated* argument (not read off `ManaTheme`) before landing on one of several near-identical blocks, each reading one of the offsets above and then adding a different constant (`0xaa8`, `0xac8`, `0xab8`) to the base before a shared tail — the shape of a **size-variant lookup table** (several named sizes, e.g. a spacing/radius/font-size scale), not a flat struct. None of these indirect fields decoded as a 4×`f32` colour quad in the sites read.

**Net result for `ManaTheme` itself: it is, as far as 168 real call sites show, a typography-and-scale configuration carrier — Arc-held font handles, a font-style sub-record, a few mode-flag bytes, and (one level of indirection away) a per-size-variant numeric table — not a direct named colour palette.** No field traced resolves to anything colour-shaped (an `Hsla`/`Rgba`-sized 16-byte quad of small floats) that is confirmed to sit directly on `ManaTheme`. This could mean its colour fields sit at an offset none of the 168 sampled sites happen to touch, or that Phoenix's actual runtime palette is not inside `ManaTheme` — see Angle 2.

### Angle 2: `gpui_base::theme::Theme`, a sibling global with concrete, read default values

The string survey that found `ManaTheme`'s own name (`mana_gpui::theme::ManaTheme`, RVA `0x165c6c28`, one occurrence) also turns up `gpui_base::theme::Theme` (RVA `0x169a78a8`, one occurrence, `0x17` = 23 bytes). It has exactly one direct `.text` cross-reference, from `0x63ac1f0` (bounds `[0x63ac1f0, 0x63ac703)`, 1299 bytes, fully read) — the generic `App::global::<Theme>()` accessor, built from the same `App::global::<T>()` template as `ManaTheme`'s own accessor (same `cmp qword [rcx+0x4d0], 0` precondition check at entry), but a **different monomorphization with its own default-construction path**, not shared with `ManaTheme`'s.

On the "not yet present" branch, the function builds a concrete default `Theme` value on the stack (at `rbp+0x80`, through a `0x218`-byte memcpy at `0x63ac477`) and separately registers a default font (`"SystemUIFont"`/`"Consolas"`-named records, via `0x8511201` and a hashed font-cache insert at `0xb1ea860`) before the function's real job — a type-checked global lookup (`0x877a670` then `0x6449250`, comparing the found entry's own TypeId against a 16-byte constant at RVA `0x169a7898`, immediately before the type-name string) that panics at `0x63ac6bb` (citing `gpui_base::theme::Theme` by name) if the types don't match. The default-value source buffer, read in full (`[rbp+0x5e0, rbp+0x7f8)`, exactly the `0x218` bytes that get copied into the struct):

| Source offset (`rbp+`) | Width | Value / shape | Read as |
|:---|:---|:---|:---|
| `0x5e0`/`0x5e8`, `0x5f0`/`0x600`, `0x608`/`0x618`, `0x620` | three `{0×16 bytes, u64=4}`-shaped 24-byte groups | all-zero payload, length field `4` | three empty, length-4 scale arrays (e.g. radius/spacing/font-size steps) — plausible defaults for a design-token scale not yet populated per-breakpoint |
| `0x658`, `0x668`, `0x678`, `0x688` | `f32×4` each (`movaps`, 16 bytes) | loaded from fixed `.rdata` constants `0x15f45230`, `0x15f45240`, `0x15f45250`, `0x15f45260` | four 16-byte quads, same shape an `Hsla`/`Rgba` colour would have — **pulled and decoded this pass, and they are not colours**: `(12.0, 16.0, 400.0, 14.0)`, `(20.0, 400.0, 16.0, 24.0)`, `(400.0, 18.0, 28.0, 400.0)`, `(20.0, 28.0, 400.0, 13.0)`. `400.0` recurs four times across the sixteen floats — the standard CSS/GPUI numeric font-weight value ("normal") — next to `8/12/13/14/16/18/20/24/28`, a textbook UI type scale (pixel sizes). **This is a font-size/font-weight table, not a colour palette.** |
| `0x698` | `f64`/`f32×2` (`movsd`) | constant `0x15f45270` | decoded: `(20.0, 400.0, 0.0, 0.0)` as `f32×4` — the same size/weight pair again, zero-padded; confirms the previous row's reading rather than adding a colour |
| `0x7c0`, `0x7d0`, `0x7e0` | 16 bytes each | constants `0x15f45280`, `0x15f45290`, `0x15f452a0` | decoded: `(0.0, 3.0, 6.0, 8.0)`, `(12.0, 9999.0, 2.0, 4.0)`, `(8.0, 12.0, 16.0, 24.0)`. `0/3/6/8/12` reads as a spacing or radius scale (small integer pixel steps); `9999.0` is a textbook "unbounded max" sentinel (CSS `line-clamp`/`max-width: none`-style), not a colour component — **none of these seven quads are colours either**; they're three different small numeric scales (type sizes, weights, spacing/radius), the kind of data a design system keys *into* a palette, not the palette itself |
| `0x7f0` | `u32` | `0x42000000` = `32.0f32` | one more size default (line height or a radius in px) |

**Correction to this section's own first guess: `Theme`'s default-construction path is a typography/spacing *scale* table, the same kind of thing Angle 1 already found through `ManaTheme`'s own `+0x10`/`+0x18` indirection (the per-size-variant lookup), not a colour source.** The two globals converge on the same conclusion from two different directions: both `ManaTheme` and this sibling `Theme` expose font/size/spacing scales to their 168+ callers; neither has produced a single confirmed colour field so far. Whether `ManaTheme` wraps/derefs to this `Theme` value (so the two "convergent" findings are actually the *same* data reached two ways) was not settled this pass — the Arc slots at `ManaTheme+0x08`/`+0x20`/`+0x30` (Angle 1) were not individually chased to see if one of them resolves to a `Theme`-shaped allocation.

**Data file or compiled-in?** Every value found in both angles — the font names, the scale-array lengths, the seven colour-shaped quads, the `32.0f32` size — is a fixed `.rdata` constant loaded by `lea`/`movaps`/`mov`-immediate, not a `Vec<u8>`/file-read/deserialize call. Nothing in either accessor's default-construction path touches a file handle, a JSON/TOML parser symbol, or a `Vec` growing from a runtime-sized source. **On this evidence, Phoenix's theme defaults are compiled in, not loaded from data on disk or embedded as a separate asset** — so 2.3.1's hook belongs on the accessor/constructor (as `docs/phase-2/README.md` already assumes), not on a data file.

**Net result for 2.3.1, both angles together: no colour field has been confirmed yet, on either `ManaTheme` or `Theme`.** What this pass adds is negative-but-useful: two independent, previously-unread code paths (`ManaTheme`'s 168 real callers; `Theme`'s full default-construction body) both resolve to typography and spacing/radius *scales*, not to palette colours — narrowing where colours are *not*, rather than finding where they are. The task's own "ищи строки вида background, surface, text, border, accent" angle was not run this pass (a string survey for those literal key names, the way `theme_mix::Scopes` and `gradient_theme::SurfaceFill`/`GradientBackground` were found earlier, is the next concrete step, not a re-read of either accessor).

**Not attempted this pass:** a literal-string survey for colour-token key names (`background`, `surface`, `text`, `border`, `accent`, …) the way earlier sections found `theme_mix::Scopes`/`gradient_theme::SurfaceFill`/`gradient_theme::GradientBackground` (themselves not yet chased either — recorded above, still open); following `ManaTheme`'s own Arc slots (`+0x08`/`+0x20`/`+0x30`) to see whether any of them resolves to a `Theme`-shaped allocation; finding `ManaTheme`'s own default-construction/`set_global` site (unlike `Theme`, no direct code xref to `ManaTheme`'s name string other than the panic-tail accessor was found, so its own constructor — if distinct from `Theme`'s — is still unlocated). Static only, Phoenix not run.

## 2.3.1: `ManaTheme`'s colour fields found: a 749-token `u32` RGBA palette (2026-11-27, static, Phoenix not run)

Build 0.1.0.2208. Everything below is RVAs of the installed `Discord.exe`. The earlier passes looked for 16-byte `Hsla` quads and found none because **the palette stores colours as packed 32-bit values, one per design token**, not as float quads.

### How it was found

1. A literal-string survey (the step the previous pass named) found a **sorted table of 749 colour-token names** (`activity-timebar-progress-background` … `white`), kebab-case, as 749 `(ptr, len)` fat pointers at RVA `0x138976a8` (names blob `0x13892558`–`0x138976aa`). Its only code user is the Rive-inspector devtools panel (function `0x3d162a0`; the strings `Rive inspector` / `DESKTOP_DEVTOOLS_RIVE_INSPECTOR_FILE` sit next to the table's end), which lists the tokens. The list is saved in `probes/token_names.txt` (index, byte offset, name).
2. The `+0x18` chain of `ManaTheme` (previous pass, "Angle 1, indirect fields") reads offsets `+0x70`, `+0x90`, `+0x94`, `+0x1a0`, `+0x1a8`, `+0x1b4`, `+0x1cc`, `+0xaa8`, `+0xab8`, `+0xac0`, `+0xac8`, `+0xae0`, `+0xbb0`. Divided by 4 and looked up in the token list they are `background-brand` (28), `background-feedback-mod-positive` (36), `…-mod-warning` (37), `border-feedback-warning` (104), `border-muted` (106), `border-subtle` (109), `card-background-default` (115), `text-default` (682), `text-feedback-warning` (686), `text-link` (688), `text-overlay-dark` (690), `text-strong` (696), `white` (748). Every one is semantically right, so **the struct that offset reads address is the palette: `u32 colours[749]` indexed by the token's position in the sorted name list, byte offset = 4 × index.** 749 × 4 = `0xbb4`.
3. The size agrees: the struct is `0xbb8` bytes: the 749 colours (`0x000`–`0xbb3`) plus one `f32` at `+0xbb4` (read as a scalar next to the palette in `0x8bb8730`, and a `divss` constant `0x132cdcd0` is applied to an integer before it). An `Arc` of it is built at `0x8bb8a1e` (`alloc(0xbc8, 8)`, strong = weak = 1, 0xbb8 bytes copied to `+0x10`).

### Colour format

`0x904be70` (u32 → four `f32`) does `bswap edx`, zero-extends the bytes to ints, converts and divides by a constant vector at `0x15f427e0` (255). So a stored value is **`0xRRGGBBAA` as a native little-endian `u32`** (red in the top byte, alpha in the low byte; in memory the bytes read `AA BB GG RR`). Callers then pass it to `0x8bb6069` (RGBA → HSLA, same constants `0x132cdc90..a0`), which is how a `gpui::Hsla` is made; the palette itself is not stored as `Hsla`.

### Offsets of the first and most-read tokens (full list in `probes/token_names.txt`)

| Offset | Token |
|:---|:---|
| `+0x00` | `activity-timebar-progress-background` |
| `+0x0c` | `ansi-black` (ansi-* occupy 3..20) |
| `+0x70` | `background-brand` |
| `+0x1a0` | `border-feedback-warning` |
| `+0x1a8` | `border-muted` |
| `+0x1b4` | `border-subtle` |
| `+0x1cc` | `card-background-default` |
| `+0xaa8` | `text-default` |
| `+0xac0` | `text-link` |
| `+0xae0` | `text-strong` |
| `+0xbb0` | `white` |

Note on the token order: the list is the **sorted-name order of the inspector's table**; the offsets above that real callers read match the names in that order for all 13 cross-checks, so the palette uses the same order. The `background-*` tokens (the ones that matter for a dark/light switch): `background-base-low`, `-lower`, `-lowest`, `background-surface-high/higher/highest`, `background-mod-*`, `background-brand`, `background-accent`.

### How to reach it at run time

`ManaTheme` is the global returned by `App::global::<ManaTheme>()` (`0x939b2c0`, the accessor 2.3.1's locator already finds). On the returned pointer `P`:

```
tag   = *(u64*)(P + 0x10)
inner = *(u64*)(P + 0x18)
palette = tag == 0 ? inner
        : tag == 2 ? inner + 0x10        // an ArcInner<…>: strong, weak, then the data
        :            inner + 0x40        // tag 1
colour(token) = *(u32*)(palette + 4 * index_of(token))
```

Both read sites seen (`0x9214cf2`–`0x9214d0e` and `0x921845d`–`0x9218479`) agree: tag 0 → `+0`, 2 → `+0x10`, 1 → `+0x40`. (A tag of 1 and a tag of 2 are two ways the same palette is held; which one is live in a normal run is not known statically — the writer should branch on the tag the same way the reader does, not assume one.) `0x8bb8730` and its two twins (`0x8bb8d70`, `0x8bb91d0`; the `mana-gpui/src/palette.rs` panic sites at lines 275/282) hold a queue of 0x50-byte entries and copy an Arc of this struct per entry: they look like the transition between two palettes (an animated switch), not the palette itself.

### When it is safe to write

Not established. Reasons to think a direct write is safe enough for a theme switch: the palette is plain `u32`s read straight at paint time (the reader at `0x9214d0e` is `mov edx, [rax+0xae0]` with no lock), there is no checksum, and every view reads the global per frame. Reasons for care: (a) Arc sharing — a palette copy lives in the queue of `0x8bb8730` while a switch animates, so write the global's own copy, not the queue's; (b) tag 1 vs 2 is held by two kinds of owner, so a write through the wrong one may be to a copy the next frame replaces; (c) the 749 defaults are built at runtime (no 749-`u32` table exists in `.rdata`; a scan for the one with `white` last found nothing), so there is no constant to patch, it has to be written after the global is set. The cleanest hook is the accessor's return (the locator already hooks it): write once per theme change, then request a redraw.

### Hook checks for matvee (task owner)

Not Nanda's: the first thing the 2.3.1 hook on the accessor does is read the palette and dump it, so the confirmation happens there.

- Dump 3000 bytes from the palette start. Expect `0xffffffff` at `+0xbb0` (`white`) in a dark theme, other tokens as `0xRRGGBBAA`. If that fails, the format claim is wrong, not the offsets.
- The same dump answers which tag (1 or 2) is live at rest, and the default values of the palette (dark/light/other), so these are no longer separate RE.

### Open RE (what the dump cannot give)

- The `f32` at `+0xbb4` is not named.
- The light/dark switch code (the `0x8bb8730` family) is not read.

## 2.3.16 (voice and audio), third pass: the per-user volume setter and its clamp, the call-duration formatter (2026-11-27, Nanda's RE; static, Phoenix not run)

Build 0.1.0.2208. All RVAs. Tools: `tools/bin.py`/`x86.py`, plus a scan for RIP-relative `movss`/`minss` operands (the cached index only holds `lea`/`mov`). Continues the second pass above; the `slider_for` stub `0x80b50b5` stays a generic wrapper (its inner call lands in a track_caller trampoline table: no feature logic).

### VolumeBooster

**Setter: `0x6d59b20` (2618 bytes), the one function that clamps and stores a user's volume.** Found from the analytics event, not from the slider: `UserVolumeSettingUpdated` is serialised by `0x7457e30` (via `0x75b10b0`, called from the poll `0x6c32b40`), and that poll reads a pending record holding the volume as an `f32` and the target.

- Arguments (Win64): `rcx` = pointer to a handle whose first qword is the voice state (`[[rcx]+0x698]+0x10` is read first); `edx` (low byte) = context flag, `0` for a user's volume (copied to `r14b`, passed as the 6th argument of `0x6d5b360`); `r8` = target user id (u64); **`xmm3` = volume as `f32`, in percent (100.0 = normal)**.
- Early out: if `[state+0x8e98] != 2` and `[state+0x8ed8] == r8` (the target is the local user) it returns without storing (`r15b` branch at `0x6d59c67`).
- **Clamp (the 200 % cap):** `0x6d59c73 xorps xmm0,xmm0; maxss xmm0,xmm6` (floor 0), then `0x6d59c7a movss xmm6,[rip+disp]` + `minss xmm6,xmm0`. The ceiling is the `f32` literal `200.0` in `.rdata` (`0x132cde14`; the instruction is `f3 0f 10 35 <disp32>`, the displacement field is at `0x6d59c7e`). **That literal is shared by 200 other code sites** (the scan found 201 users), so the constant itself must not be patched: redirect this one operand's displacement to a PhoeCord-owned `f32`, or hook the function and rewrite the argument. Same shape in the stream-volume sibling `0x6d5b730` (`f3 0f 10 35 <disp32>`, displacement field at `0x6d5b88e`).
- Then a perceptual round trip: for `0 < v < 100` it goes `v/100` then a `pow` path (`0x1301f390`, exponent 5/14 at `0x15fbc498`); otherwise the `0x1301dec0` branch with `*20 / 6 + 1` (`0x135b9d50`, `0x15fbc490`), `*100`; the result snaps to exactly `100.0` (`0x132cdcd0`) when within 1.0 of it. The value is clamped before this and the curve has no further cap, so raising the ceiling is enough (read, not run).
- Store: `movss [rdx+0x1244], xmm6` at `0x6d5a28d` (the user's entry, next to the swap of the `+0x1220` record), then `0x6d5b360` is called with the kind string `"default"` (len 7), the user id, the clamped `f32` in the 5th argument slot (`[rsp+0x20]`) and the flag byte in the 6th (`[rsp+0x28]`).
- Callers: `0x72b0f50` (a "pan left/right" reader; calls it at `0x72b127d` with `xmm3 = (float)xmm6`, `edx = 0`); tail-jump thunks `0x6d57830` (`xor edx,edx; movaps xmm3,xmm2; jmp 0x6d59b20`: the "user volume" entry) and `0x393f76f` (`test r8b,r8b` picks stream `0x6d5b730` vs user `0x6d59b20`); and the slider's on-change future poll `0xe1dcdd0` (call at `0xe1dce53`: `r8=[state+0x28]` target id, `xmm3=[state+0x38]` the `f32`, `dl=[state+0x3d]`). `0xe1dcdd0` is an async-block `poll` with a record `{0x48, 8, 0xe1dcdd0}` at `0x16f4a790`; its captured state is copied to `+0x28..+0x3c` on the first poll.
- Debounced send: `0x6d5b360` (680 bytes) queues a pending volume: `rcx` state, `rdx` target, `r8,r9` = kind `&str` (`"default"` for users; `0x6d5b730` passes `"stream"` at `0x15fe1e78`), 5th = `f32`, 6th = bool. It stores the `f32` at `[pending+0x38]` and allocates the future (record `0x15fe1e40`, poll `0x6c32b40`, size `0x38`). Pending record read by the poll: `+0x10` lock byte, `+0x18` generation, `+0x20..+0x30` the target key (ptr, cap, len), `+0x38` `f32` volume, `+0x3c` byte (`2` = taken). `0x6c32b40` then reports `UserVolumeSettingUpdated` (fields in serialiser order: `target_user_id`, `context`, `volume` as `f64` widened from the `f32`, `media_session_id`, `rtc_connection_id`, `location`; the serialiser's struct has them at `+0x00`, `+0x20`, `+0x10`, `+0x38`, `+0x50`, `+0x68`).

**Where the engine gets the value:** `"set_local_volume"` / `"local_volume"` (`0x15faf89b`/`0x15faf8ab`, again at `0x172fffbb`) are static name tables (records at `0x15fafb10`, `0x17300230`) with no code reference: not an anchor. `"local_volumes"` is read at `0x73d9f3c` (settings sync). The call that hands the value to the audio engine was not found statically: the value leaves `0x6d59b20` through the stored entry (`+0x1244`) and the pending future.

**Not found: the slider's own maximum.** The UI cap is either another `200.0` operand or a `max` set where the `user_volume::slider_for` closure builds its element (its body is not the `0x80b50b5` stub); neither could be told apart from the 200 other `200.0` users statically. The a11y string `"200%, steps of 10"` (`0x16582dd6`) has no xref. A live check is needed (below).

### CallTimer

- **The elapsed text is built by `0x9427ca0` (284 bytes), a general duration formatter** (11 callers: `0x1ab7380`, `0x1c061cb`, `0x1e63084`, `0x3619384`, `0x36ce06f`, `0x3731e05`, `0x4709c21`, `0x50a60ec`, `0x5c07fa2`, `0x5c08c12`). Arguments: `rcx` = out `String`, `rdx` = start in **milliseconds**, `r8` = end in milliseconds; `delta = max(r8-rdx, 0)`; it splits into hours/minutes/seconds with magic multipliers; if `delta <= 0x36ee7f` (about 1 h) it formats two numbers (minutes, seconds), otherwise three; the format-piece tables are `0x165d9780` and `0x165d978b`; the string comes out through `0x8075890`.
- **Voice-channel row timer: `0x4709c21` (928 bytes)**, element ids `channel-tab-voice-start` (`0x14946e48`, len 0x17), `channel-tab-voice-timer` (`0x14946e90`) and `channel-tab-voice-elapsed` (`0x14946ea7`, len 0x19). It reads the call's start (u64 seconds) from `0x5734fa0(...)` (`cmovne r14,rdx` on the returned flag), `start_ms = r14*1000`, `end_ms = start_ms + r13` where `r13 = [self+0x70]`, calls `0x9427ca0(&text, r13, end_ms)`, caches the result's second word in `[self+0x38]` (`[self+0x30]` = 1) and rebuilds the label only when it changed (compare at `0x4709d09`). Arguments: `rcx` out, `rdx` the row's timer state (`+0x30`, `+0x38` cache, `+0x70` base), `r8` start seconds, `r9` pointer to the context. Only caller `0x51da710`. The large `0x50a60ec` (21 284 bytes) has the same `-voice-timer`/`-voice-elapsed` pair and calls the same formatter (call at `0x50aae2b`): the call view/header timer.
- **Correction to the second pass:** the dword at `[ctx+0xab4]` is **not** the elapsed value. It goes to `0x8ce3730(out, ctx, r8d)`, which builds a `0x88`-byte struct and runs `0x8bb6069(&tmp, edi)` on it before `0x6425e80`: a style/colour-like value for the label. The `x1000` next to `0x9427ca0` is the seconds-to-ms conversion of the start time. The timer text is the `String` returned by `0x9427ca0`.
- For a DM call (`DmCallView`) the timer was not located: `0x50a60ec` is the voice-channel header's; the DM call's may be another of the 11 callers (`0x5c07fa2`, `0x5c08c12`, `0x3731e05` untested).

### Other anchors in plan §2.3.16

- **VoiceDownload (save voice messages):** not searched in this pass: open.
- **Stage/camera controls:** only the first pass's `stage_ops::TopicForm` record array; unchanged.

### Hook checks for buslan (task owner)

Not RE: these are tests of buslan's own hooks, done in a call when the hook logs. (1) Volume setter: while a user's slider is dragged, the hook sees `xmm3` in 0..200, `edx` = 0, `r8` = the user's id; with the clamp operand redirected, a value above 200 must be stored and sent. (2) Timer formatter: while the timer ticks, the hook sees `rdx` constant (start in ms) and `r8` growing about once a second; the returned `String` equals the label.

### Closed: the slider's own maximum (Nanda, 2026-11-27)

The native slider's maximum is 200 %, the same value as the setter's clamp. VolumeBooster has no limit, up to x10 (1000 %). What buslan's hook has to do: lift the setter's 200 % clamp (the operand described above) and the slider's 200 maximum to 1000 %. No open RE for 2.3.16 on Nanda.

### Not located (kept as such; no RE queued)

- **DM call's timer.** `CallTimer` is a v1.0 plugin ("Timer in voice calls", `docs/PLUGINS.md`). The voice-channel row timer and the shared duration formatter are found, which covers voice channels; a timer inside a DM call (`DmCallView`) would need one of the formatter's untested callers (`0x5c07fa2`, `0x5c08c12`, `0x3731e05`). Needed only if the plugin must show in DM calls.
- **VoiceDownload** ("Download voice messages", v1.0 in `docs/PLUGINS.md`). A planned plugin that needs its own anchor (the voice-message element and its file URL); not searched, since the 2.3.16 RE scope was the volume and timer. It stays "not located" until the owner asks for it.
