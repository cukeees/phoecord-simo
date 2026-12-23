# Phase 2: implementation plan

**Goal:** PhoeCord works inside Desktop Phoenix through an in-process transport, with a theme engine, in-client settings, full Vencord parity — network and visual plugins, panels and themes — and ships as v1.0.
**Spec:** [`spec.md`](spec.md) · **Ledger:** [`ledger.md`](ledger.md) · **For people:** [`../README.md`](../README.md)

Tasks are grouped by stage. Each has files, steps and "done when". Statuses and owners are in the "Tasks" table of [`README.md`](../README.md), the only place status is tracked. Tasks 2.4.18 to 2.4.26 and 2.4.30 have no section here: their scope is in their row. Every task PR also does the living-docs steps from `docs/AGENTS.md`; they are not repeated below.

## Areas

| Area | Owner | Files |
|:---|:---|:---|
| RE | every developer for his own tasks (rulings 2026-11-29 to 2026-12-07); **Nanda** for a contributor's | `crates/phoecord-loader/src/hooks/`, `crates/phoecord-loader/src/locators/` |
| Proxy, transport, wire | **ken** | `crates/phoecord-proxy/src/`, `crates/phoecord-transport/src/` |
| Discovery, installer, CLI | **buslan** | `crates/phoecord-installer/src/`, `crates/phoecord-cli/src/`, `signatures/` |
| Locators and UI hooks | **jinjer**, **buslan** | `crates/phoecord-loader/src/locators/`, `crates/phoecord-loader/src/ui/`, `docs/research/` |
| Plugin API, runtime | **Nanda** | `crates/phoecord-core/src/plugin.rs`, `crates/phoecord-plugin-runtime/` |
| Plugins | **Contributors** | `crates/phoecord-plugins/src/` |
| Themes | **jinjer** + contributors | `crates/phoecord-loader/src/theme/`, `themes/` |

## Stage 2.1. Phoenix reconnaissance

### 2.1.1. Phoenix discovery (Nanda)

**Files:** `crates/phoecord-installer/src/discover.rs`, `crates/phoecord-cli/src/main.rs`

- Find Phoenix install paths: `%LOCALAPPDATA%\DiscordPhoenix` on Windows, `~/.config/discord-phoenix` and flatpak on Linux.
- Add `Channel::Phoenix` variant to the existing `discover` module; reuse the version-reading logic.
- Wire `phoecord launch --channel phoenix` in the CLI; if no Phoenix install found, print a clear message.
- Update path: determine how Phoenix auto-updates (in-place overwrite, versioned folders, or updater binary).
- Tests: mock filesystem with the expected paths; verify discovery and version parse.

**Done when:** `phoecord launch --channel phoenix` starts Phoenix on a machine where it is installed; `phoecord paths` shows the Phoenix install directory.

### 2.1.2. Binary inspection (Nanda)

**Files:** `docs/research/phoenix-recon.md` (findings section)

- Open `Discord.exe` in CFF Explorer or `dumpbin /headers`: PE characteristics, subsystem, entry point.
- Import table: list all DLLs, check for `version.dll`, `winhttp.dll`, `winmm.dll`; note any delay-loaded DLLs.
- DLL search restrictions: check `DefaultDllDirectories` / `SetDefaultDllDirectories` calls, manifest `<dllDirectory>`, `LOAD_LIBRARY_SEARCH_*` flags.
- Dependent-load flags: does `LoadLibraryEx` with `LOAD_WITH_ALTERED_SEARCH_PATH` appear?
- Record: target machine, section layout, TLS callbacks, .NET metadata (should be none), Rust panic handler presence.

**Done when:** `phoenix-recon.md` has a "Binary inspection" section answering: can `version.dll` sideload? Which DLLs are imported? What restrictions exist?

### 2.1.3. Proxy behavior (ken)

**Files:** `docs/research/phoenix-recon.md` (findings section)

- Start Phoenix with `HTTPS_PROXY=http://127.0.0.1:8080` and PhoeCord's proxy running; observe whether traffic arrives.
- Test system proxy (Windows: Internet Options; Linux: `http_proxy` env): does Phoenix honour it?
- CA trust: does Phoenix use the system certificate store or bundle its own? Add PhoeCord's CA to the system store and check whether Phoenix accepts it.
- Certificate pinning: use mitmproxy with a custom CA; if Phoenix rejects it, pinning is confirmed.
- Record results with screenshots or logs; if proxy works, note which endpoints go through it and which don't.

**Done when:** `phoenix-recon.md` has a "Proxy behavior" section answering: does `HTTPS_PROXY` work, is the system CA store trusted, is there pinning? The answer feeds 2.1.8.

### 2.1.4. Gateway wire format (ken)

**Files:** `docs/research/phoenix-recon.md` (findings section), `tests/fixtures/phoenix/`

- Capture Phoenix's gateway traffic through the proxy (if 2.1.3 confirms it works) or via Wireshark.
- Identify encoding: JSON or ETF. Identify compression: zlib-stream, zstd, or none.
- Compare event payloads with today's Electron client: new fields, removed fields, new event types.
- Record at least HELLO, READY, MESSAGE_CREATE samples; scrub personal data.
- If encoding or compression differs from Electron, note what changes in `phoecord-proxy` codecs.

**Done when:** `phoenix-recon.md` has a "Gateway wire format" section with encoding, compression, and a diff of event shapes. Test fixtures for Phoenix gateway frames exist in `tests/fixtures/phoenix/`.

### 2.1.5. Locate HTTP transport (Nanda)

**Files:** `docs/research/phoenix-recon.md` (findings section)

- In Ghidra/IDA, find `ReqwestTransport::send`: search for the string `"ReqwestTransport"`, or trace from `reqwest::Client::execute`.
- Identify the vtable in `.rdata`; note offsets of `send` and `poll` slots.
- Find the type layout: `self` pointer, URL field, headers field, body field. Determine body ownership and allocator.
- Locate `__rust_alloc` and `__rust_dealloc` exports or symbols; test whether they match `#[global_allocator]`.
- Check the prologue of `send`: enough instructions for an inline entry hook? Note bytes available before the first branch.
- Compare with GPUI reference build symbols where possible.

**Done when:** `phoenix-recon.md` has an "HTTP transport" section with the address of `send`, the vtable layout, the allocator shim addresses, and the prologue assessment.

### 2.1.6. Locate Gateway registry (Nanda)

**Files:** `docs/research/phoenix-recon.md` (findings section)

- Search for known event names as strings: `"READY"`, `"MESSAGE_CREATE"`, `"GUILD_CREATE"`.
- Trace string references to the registration code; identify the descriptor table structure: `{name, handler_fn}` or more complex.
- Note how many domains (tables) exist and what distinguishes them.
- Check READY handling: is it dispatched through the registry like other events, or handled separately?
- Search for an outgoing gateway send function: trace from `tungstenite::write_message` or `WebSocket::send`.
- Note handler ABI: `fn(ctx: &mut Context, payload: &Value)` or similar; are payloads pre-decoded JSON/struct?

**Done when:** `phoenix-recon.md` has a "Gateway registry" section with the table address, entry layout, handler ABI, READY handling, and whether outgoing send was found.

### 2.1.7. Loading path decision and prototype (Nanda)

**Files:** `crates/phoecord-loader/src/lib.rs` (prototype), `docs/research/phoenix-recon.md`

- Based on 2.1.2 findings, decide: sideload (`version.dll`) or launcher (APC injection from `phoecord launch`).
- If sideload: test that placing `version.dll` next to `Discord.exe` loads it; verify export forwarding works.
- If launcher: implement `CreateProcess` with `CREATE_SUSPENDED`, `QueueUserAPC` to load the DLL, `ResumeThread`. The launcher lives in `phoecord-cli`.
- Hook timing test: instrument the loader entry to record when it runs relative to the first HTTP request and first gateway connect. Answer: is `DllMain` early enough, or must we hold the main thread?
- If `DllMain` is too late: prototype the suspended-thread approach (hold the main thread until hooks are installed).
- Record the decision as a `Ruling:` in the ledger.

**Done when:** a prototype loader runs inside Phoenix, hooks fire before the first network activity, and `phoenix-recon.md` has a "Loading path" section with the decision and timing data.

### 2.1.8. Proxy reach decision and fallback (ken)

**Files:** `crates/phoecord-proxy/src/`, `docs/research/phoenix-recon.md`

- Based on 2.1.3 findings, decide which of the three options from `ARCHITECTURE.md` applies:
  - Option 1: `HTTPS_PROXY` works → no code changes, the proxy is the fallback out of the box.
  - Option 2: hook HTTP client creation in-process to point at the proxy → add a hook in the loader that sets the proxy on `reqwest::Client`.
  - Option 3: add PhoeCord's CA to the process certificate roots → add a hook that calls `rustls` or native APIs to trust our CA.
- Implement the chosen path; if option 2 or 3, the hook is a thin shim in the loader that runs at load time.
- Test: start Phoenix with the proxy, confirm REST and Gateway traffic flows through it.
- Record the decision as a `Ruling:` in the ledger.

**Done when:** Phoenix's traffic goes through PhoeCord's proxy on a fresh install with no manual setup. The fallback path is documented in `ARCHITECTURE.md`.

### 2.1.9. Recon report (matvee)

**Files:** `docs/research/phoenix-recon.md` (assembly and editing), `ARCHITECTURE.md`

- Collect all findings from 2.1.1–2.1.8 into a coherent `phoenix-recon.md`: binary layout, loading path, proxy behavior, wire format, HTTP transport, gateway registry.
- Write a "Decisions for 2.2–2.4" section summarizing what the reconnaissance confirmed and what changed from the original plan.
- Update `ARCHITECTURE.md`: the "Phoenix and the proxy" section with the confirmed option; the "Two transports" section with any new details about the in-process side.
- List remaining open questions and risks discovered during reconnaissance.

**Done when:** `phoenix-recon.md` is a complete, reviewable document. `ARCHITECTURE.md` reflects the confirmed decisions. The ledger has a summary line.

### 2.1.10. Gateway fixtures (Nanda; from matvee, 2026-11-30)

Was task 1.1.9 (moved when Phase 1 closed, ruling 2026-11-26). Coordinate with 2.1.4 (ken), which needs fixtures of Phoenix's JSON + zstd-stream gateway too.

**Files:** `tests/fixtures/**`, `tests/fixtures/README.md`, `scripts/scrub_fixture.py`

- Record READY, GUILD_CREATE, MESSAGE_CREATE/UPDATE/DELETE, PRESENCE_UPDATE, TYPING_START from a throwaway account, both encodings.
- Scrub tokens, emails, phone numbers, real user ids and names (a script in `scripts/scrub_fixture.py`, `-I` safe).
- README: how each fixture was recorded and scrubbed.

**Done when:** fixtures load in tests and contain no personal data (reviewed by Nanda).

## Stage 2.2. Reverse engineering and AOB signatures

### 2.2.1. Ghidra / IDA project (Nanda)

**Files:** local only (the project file is never committed); `docs/research/phoenix-recon.md` (symbol import notes)

- Create a Ghidra or IDA project on the Phoenix Canary binary.
- Import GPUI symbols from the reference build (`research/gpui-reference/`): `App`, `Window`, `Entity`, `Render`, `Element`, `GlobalTheme`, `ThemeColors`, `Hsla`.
- Apply Rust demangling; tag known crate boundaries (`discord_desktop_core::`, `gpui::`, `reqwest::`, `tungstenite::`).
- Document which reference-build symbols matched and which did not (GPUI revision delta).

**Done when:** the project has named symbols for the hook targets identified in 2.1.5–2.1.6. The reference build comparison is recorded.

### 2.2.2. HTTP transport hook (ken)

**Files:** `crates/phoecord-loader/src/hooks/http.rs`, `crates/phoecord-loader/src/hooks/mod.rs`

- Inline entry hook on `ReqwestTransport::send`: save registers, extract method/URL/headers/body from `self`, call `Engine::on_request`, apply verdict (Pass/Changed/Reply).
- Vtable swap for `poll`: replace the `poll` slot in `.rdata` to intercept the response future. Extract status, headers, body; call `Engine::on_response`; apply verdict.
- Allocator-safe body replacement: use `__rust_alloc` / `__rust_dealloc` from the host process (addresses from 2.1.5). If allocator discovery fails, fall back to `Verdict::Reply` only.
- Panic guard: `catch_unwind` at every entry; a panic disables the hook and logs, never crashes Discord.
- Tests: a mock binary layout with known addresses; verify hook installation and callback flow.

**Done when:** REST traffic through Phoenix is intercepted, modified by a test plugin, and Discord still works. Allocator mismatch is handled gracefully.

### 2.2.3. Gateway registry detours (ken)

**Files:** `crates/phoecord-loader/src/hooks/gateway.rs`

- For each handler in the registry (from 2.1.6), replace the pointer with a detour that: decodes the event name, calls `Engine::on_dispatch`, applies the verdict, then calls the original handler (or not, for `Dropped`).
- Batch installation: all handlers replaced in one pass before resuming the main thread (if using the suspended approach from 2.1.7).
- If the handler ABI is `fn(&mut Ctx, &serde_json::Value)`, pass the JSON directly; if it's a typed struct, serialize to JSON for the engine.
- Panic guard per handler.

**Done when:** gateway events flow through `Engine::on_dispatch`; a test plugin can intercept and modify `MESSAGE_CREATE` on Phoenix.

### 2.2.4. Outgoing gateway hook (ken)

**Files:** `crates/phoecord-loader/src/hooks/gateway_send.rs`

- If 2.1.6 found an outgoing send function: hook it, extract the frame, call `Engine::on_send`, apply verdict.
- If no send function was found: document the gap; `Engine::on_send` works only through the proxy fallback.
- Panic guard.

**Done when:** outgoing gateway frames are interceptable, or the gap is documented and the proxy fallback covers it.

### 2.2.5. Typed locators (matvee)

**Files:** `crates/phoecord-loader/src/locators/mod.rs`, per-target modules

- Define the `Found<T>` pattern: a locator function that scans the binary for a specific structure and returns `Found<T>` (typed result with addresses and offsets) or `LocatorError`.
- Implement locators for: `ReqwestTransport` (struct size, `send` offset, vtable address), gateway registry (table address, entry size, handler offset), allocator shims (`__rust_alloc`, `__rust_dealloc`).
- Each locator uses a combination of string anchors, code patterns and cross-references; not just AOB.
- Locators share a call index (see `phoenix-desktop.md` §5) for efficiency.
- Unit tests with mock binary sections.

**Done when:** every hook target from 2.2.2–2.2.4 can be found by a typed locator. Each locator has a test with a mock section.

### 2.2.6. `phoecord check <exe>` (Nanda (from matvee, 2026-11-29))

**Files:** `crates/phoecord-cli/src/check.rs`, `crates/phoecord-loader/src/locators/`

- CLI command: takes a path to `Discord.exe`, runs every locator and every AOB signature against it.
- Output: a table of locator name, status (found / missed), address. Exit code 0 if all found, 1 if any missed.
- CI integration: a job that runs `phoecord check` on `.text` dumps kept outside the repository (a private artifact or a developer's machine).

**Done when:** `phoecord check Discord.exe` reports all locators and signatures. CI can run it.

### 2.2.7. In-process transport wired to Engine (ken)

**Files:** `crates/phoecord-loader/src/transport.rs`, `crates/phoecord-transport/src/`

- Implement `InProcessTransport` that satisfies the `Transport` trait (or the same entry points as the proxy transport).
- Wire the hooks from 2.2.2–2.2.4 to `Engine::on_request`, `on_response`, `on_dispatch`, `on_send`.
- `Effects` delivery: timers and scheduled events from the plugin chain are dispatched on the loader's thread pool.
- Fallback: the transport is chosen per launch, not per entry point (ruling, 2026-11-26; see 2.2.8): if any entry point's locator fails, the whole launch goes through the proxy and the in-process transport stays off; no handoff of single entry points between the loader and the proxy is needed.

**Done when:** plugins receive events through the in-process transport on Phoenix. With a locator missing, the in-process transport stays off and the launch uses the proxy.

### 2.2.8. Phoenix installer and transport choice (Nanda)

**Files:** `crates/phoecord-installer/src/` (`launch.rs`, `shortcut.rs`, `install.rs`, `uninstall.rs`), `crates/phoecord-installer-gui/src/`, `crates/phoecord-cli/src/`

The target on Windows Phoenix is **no proxy**: the loader is injected and runs the plugin chain in-process. The proxy stays for Electron clients, for Phoenix on macOS and Linux, and as the fallback when a Phoenix build has no working signatures. All seven questions below were decided in advance (rulings, 2026-11-26, in `ledger.md`); follow them, don't reopen them in the PR.

1. **Who picks the transport, and when.** `--proxy-server` is a command-line flag, so the choice is made before the client starts. `phoecord launch --channel phoenix` checks `Discord.exe` on disk with the same locators and `phoecord_loader::plan` that `phoecord check` uses (2.2.6), and caches the result in the data folder under a key of two hashes: the client's `.text` hash and a hash of the signature folder (`%LOCALAPPDATA%\PhoeCord\signatures`: every `*.toml` file's name and contents, in the order the loader reads them). A full check runs only after a Phoenix update or a change to the signatures (a hot-fix from 2.2.10, a file added or removed by hand).
2. **Whole-launch mode, no mixing.** All Engine entry points found → in-process, no proxy. Any one missing → the whole launch goes through the proxy and the loader does the UI only. The same traffic never passes the plugin chain twice. If 2.2.4 finds no send function, Phoenix always uses the proxy; that is accepted.
3. **No idle proxy.** In in-process mode the proxy is not started at all. The loader reads its settings from `config.toml` itself (the `Engine` lives inside it), with no named pipe.
4. **A failure during a session.** A hook that fails to install or panics after launch cannot be switched to the proxy live. Network plugins stay off for the rest of that session, the client keeps running, and the user gets a notice. The build is marked failed in the cache, so the next launch goes straight to the proxy; a signature hot-fix (2.2.10) changes the signature-folder hash, so the mark no longer applies and the next launch checks again.
5. **The CA is installed up front**, as today, even if Phoenix will mostly run in-process: the fallback needs it at any moment, and asking for trust in the middle of a launch is not acceptable. Audited in 2.4.6.
6. **How Phoenix is started, and updates.** The existing pattern: a separate "Discord Phoenix (PhoeCord)" shortcut that runs `phoecord launch --channel phoenix`. Discord's own shortcuts are not touched; no IFEO or other launch interception. Phoenix updates in place in `app\` and the loader is injected on every launch, so reconciling after an update needs no step of its own: the new `.text` hash misses the cache from item 1; nothing is copied. Uninstall removes the shortcut and the cache. Proxy autostart at login is needed only for Electron clients.
7. **Manual override and other OSes.** `phoecord launch --transport auto|proxy|in-process` and `[phoenix] transport = "auto"` in `config.toml`; default `auto`, the manual values are for debugging. On macOS and Linux Phoenix gets the proxy and a plain launch. The mode is per client: an Electron client on the proxy and Phoenix in-process can run at the same time.

Also:
- Injection itself is `phoecord_loader::inject` (2.1.7: `CreateProcess` suspended + `QueueUserAPC` + `LoadLibraryW`); `phoecord launch` calls it in in-process mode and in proxy mode too (the loader is needed for the UI either way).
- GUI: a "Phoenix" toggle next to the existing Electron options.
- Depends on 2.2.6 (the check code), 2.2.7 (the in-process transport) and 2.2.10 (signatures from disk). Items 1, 6 and 7 can be built before those land, against fake locator results.

**Done when:** on a Windows machine with Phoenix, setup makes the shortcut; `phoecord launch --channel phoenix` starts in-process with no proxy when the build's signatures are all found, and through the proxy when one is missing or the build is marked failed; a Phoenix update or a signature hot-fix only re-runs the check (the cache key changes); `--transport` overrides the choice; uninstall is clean. Tested with fake locator results; one live run on the owner's PC recorded in the ledger.

### 2.2.9. Signatures verified on two builds (buslan)

> **Closed into 2.5.1** (ruling, 2026-11-29): `phoecord check` on each new build is one of the checks after the release.

**Files:** `signatures/*.toml`

- Collect two adjacent Phoenix Canary builds (before and after an update).
- Run `phoecord check` on both; every signature and locator must match both.
- Signatures that match only one build are rewritten or converted to typed locators.
- Document the two builds (version, date, `.text` hash) in the signature TOML comments.

**Done when:** every entry in `signatures/` and every locator passes `phoecord check` on two distinct Phoenix builds.

### 2.2.10. Signature hot-fix path (Nanda)

**Files:** `signatures/*.toml`, `crates/phoecord-loader/src/aob.rs`

- Ensure TOML AOB entries can be updated without rebuilding the loader: the loader reads `signatures/` at startup (or from an embedded resource that the installer replaces).
- A hot-fix workflow: a new Phoenix build drops → update TOML → push to a release → users get the fix on next restart.
- If the loader currently embeds signatures at compile time, change it to load from disk with a compile-time fallback.

**Done when:** changing a `.toml` file and restarting Discord picks up the new signature without a new loader binary. The hot-fix workflow is documented.

### 2.2.11. Loader check inside Discord Canary (ken)

Was task 1.5.9. On Windows with Discord Canary, from the next release or a `main` build: put `version.dll` in the newest `app-x.y.z` (`phoecord setup --loader --channel canary`), start `phoecord launch --channel canary`, use the client for 10 minutes, quit. Check: `loader.log` has one `client build` line per start (no worker in child processes, 1.5.8), the `.text` hash equals the file's, detection takes under 20 ms, and the proxy log shows `loader connected: build …`; no crash; `phoecord uninstall` removes the DLL.

**Done when:** every check passes, written in the ledger with the Canary build.

## Stage 2.3. UI hooks and theme engine

### 2.3.1. Theme engine (matvee)

**Files:** `crates/phoecord-loader/src/theme/mod.rs`, `crates/phoecord-loader/src/theme/toml.rs`, `themes/`

- Parse `theme.toml`: a flat map of `ThemeColors` field names to `Hsla` values (see `gpui.md` for the palette structure).
- Hook the active theme global (`GlobalTheme` or equivalent) to replace palette values.
- If Phoenix loads themes as JSON data files (like Zed), intercept the file read instead of hooking the global.
- Live switching: watch `theme.toml` for changes (mtime poll every 2s); on change, reload and update the palette on the next frame.
- Ship a default `theme.toml` that matches Discord's default palette (a no-op theme for testing).

**Done when:** editing `theme.toml` changes Discord Phoenix's colors within 2 seconds. The default theme causes no visual change.

### 2.3.2. Built-in themes and Vencord import (Nanda)

**Files:** `themes/*.toml`

- 3 built-in themes: a dark variant, a light variant, and a high-contrast variant.
- Vencord theme import: a script or CLI command that reads a Vencord CSS theme and extracts color values into a `theme.toml` where they map to palette fields. Colors that don't map are listed as unsupported.
- Document theme authoring in `docs/plugins/themes.md`.

**Done when:** 3 themes ship in `themes/`; `phoecord theme import <vencord-theme.css>` produces a `.toml`.

### 2.3.3. Settings tab (ken)

**Files:** `crates/phoecord-loader/src/ui/settings.rs`, `crates/phoecord-loader/src/ui/mod.rs`

- Add a PhoeCord page to Phoenix's settings sidebar (hook the navigation list or register a custom page via Mana).
- Plugin list: on/off switches per plugin, with the plugin's `manifest().name` and description.
- Per-plugin settings: render the plugin's config fields as UI controls (toggles, text fields, dropdowns) based on the config schema.
- Package management: install/remove WASM packages from a local path, with rights shown before install.
- Localization: en + ru through `.ftl` files.

**Done when:** a PhoeCord tab appears in Phoenix's settings; plugins can be toggled; a WASM package can be installed with rights displayed.

### 2.3.4. MessageLogger UI (Nanda (from matvee, 2026-11-29))

**Files:** `crates/phoecord-loader/src/ui/message_logger.rs`

- Wrap `MessageRow::render` (or the equivalent found in 2.2.1) to add accessories to message elements.
- Deleted messages: a strikethrough tint and a "deleted" indicator, using data from the MessageLogger plugin's store.
- Edit history: on hover, show previous versions in a tooltip or expandable section.
- Do not rewrite message content; use element wrapping only.

**Done when:** a deleted message shows struck-through in Phoenix; hovering an edited message shows its history.

### 2.3.5. Message context menu (Nanda)

**Files:** `crates/phoecord-loader/src/ui/context_menu.rs`

- Hook `MessageContextMenu` (or the right-click handler on messages) to append plugin action entries.
- Each plugin declares menu entries in its manifest; the hook reads them and builds Mana `ListItem` elements.
- Clicking an entry calls the plugin's `on_event` with a `MenuAction` event.

**Done when:** a test plugin adds a "Copy Raw" entry to the message right-click menu on Phoenix.

### 2.3.6. Optimistic delete hook (Nanda)

**Files:** `crates/phoecord-loader/src/hooks/store.rs`

- Hook `Store::delete_message` (the client's own optimistic delete, before the server confirms).
- Emit a `LocalDelete` event through `Engine::on_dispatch` so MessageLogger sees it.
- The hook must not block the original delete; it's an observation point only.

**Done when:** MessageLogger records a local delete immediately when the user deletes a message in Phoenix.

### 2.3.7. Degradation verified (ken)

**Files:** `tests/`, `docs/research/phoenix-recon.md` (degradation section)

- Test scenario 1: unknown Phoenix build (no matching signatures) → PhoeCord falls back to proxy-only mode, no crashes, all network plugins work.
- Test scenario 2: one signature missing (e.g. gateway registry) → that feature is off, everything else works.
- Test scenario 3: loader present but no Phoenix (Electron client) → loader detects non-Phoenix binary, does nothing, Electron runs normally.
- Automate where possible: a test harness that patches locator results to simulate missing signatures.

**Done when:** all three scenarios pass without crashes. Results documented.

### 2.3.8. CDN picture hook for USRBG and Decor (Nanda; moved from buslan, 2026-11-30)

Was blocked since Phase 1 (1.2.14, ruling 2026-11-26: a UI hook, not CDN interception — the proxy only intercepts the API and Gateway hosts, `docs/CODE_MAP.md`'s `intercept` key; adding every CDN host there would mean decrypting all image/attachment traffic for every install, not just these two plugins).

**Files:** `crates/phoecord-loader/src/hooks/cdn.rs` (new), `crates/phoecord-plugins/src/usrbg.rs`, `crates/phoecord-plugins/src/decor.rs` (new, off by default)

- Find, by the same method as 2.2.1/2.2.5 (typed locator, not a guess), the native function that turns a user id and an avatar/banner/decoration hash into the CDN URL or the loaded image for the client's own UI (not the REST client `send` that 2.2.2 already hooks — this is the asset-loading path GPUI calls directly).
- Hook it: USRBG (banner) and Decor (avatar decoration) data parts already fetch their own picture through `Host::fetch` (Phase 1, network only so far); this hook has to let that fetched image (or its URL) reach the native loader in place of the real CDN one, for exactly these two plugins' hashes — not a blanket substitution.
- Panic guard, same as every other hook (`docs/phase-2/AGENTS.md`, "Hook targets are checked, not assumed"): a locator miss turns this feature off, nothing else.

**Done when:** (ruling, 2026-11-30) the user banner and avatar decoration URL builders are hooked, a URL from `picture_overrides` replaces the original's, anything else keeps it, and stand-in tests pass. USRBG and Decor are not part of the task and stay out of v1.0; the live check is in 2.5.1. The file list and bullets above are the plan as first written.

### 2.3.9. FixImagesQuality's default mode on Phoenix (Nanda; moved from buslan, 2026-11-30)

Was the open part of task 1.2.15 (moved when Phase 1 closed, ruling 2026-11-26). `fix_images_quality` already does `originalImagesInChat` for image attachments on the network layer; the default mode, which asks the client's media proxy for the original size of every image in chat, changes how the client builds image URLs, so it needs the picture-loading path found and hooked in 2.3.8.

**Files:** `crates/phoecord-plugins/src/fix_images_quality.rs`, `crates/phoecord-loader/src/hooks/cdn.rs`

- Reuse 2.3.8's locator and hook; add the size/quality rewrite for this plugin only, when its default mode is on.
- Panic guard and a locator miss turning only this feature off, as for every hook.

**Done when:** (ruling, 2026-11-30) in the default mode the client's attachment URL formatter is hooked, an attached image is asked for at its original size up to Vencord's cap and at the cap's area above it, anything else keeps the client's URL, and stand-in tests pass; the live check is in 2.5.1. The default mode stays out of v1.0. The file list and bullets above are the plan as first written.

### 2.3.10. Generic view-render wrap and message-row accessories (Nanda (from matvee, 2026-11-29))

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/` (wrap, message row), `crates/phoecord-loader/src/locators/` (the render anchors)

- Scope: the one wrap around a GPUI view's `render` that every on-screen part below builds on, then the message row: accessories under, beside and inside a message (MessageLogger's struck-through and history from 2.3.4's `Accessory`, Translate's result, ReplyTimestamp, ShowTimeoutDuration, UserMessagesPronouns, ShikiCodeblocks, MessageClickActions, AntiRickroll's warning).
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin adds an element to a message row through the frozen API, and a locator miss turns off only the wrap it guards on Phoenix.

### 2.3.11. Every context menu (Nanda)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/menu.rs`

- Scope: plugin entries in all context menus, not only the message menu of 2.3.5: user, channel, server, role (BetterRoleContext), image, link, account panel (CopyUserURLs, ReverseImageSearch, ViewIcons).
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** each menu kind takes plugin entries, and a click reaches the plugin as a UI event on Phoenix.

### 2.3.12. Modals (Nanda; from jinjer, 2026-12-03)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/modal.rs`

- Scope: plugin modals and the modal stack: a plugin opens a modal with text, buttons and fields (PermissionsViewer, ViewRaw, ReviewDB's list).
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin opens and closes a modal; Escape and a click outside close it on Phoenix.

### 2.3.13. User names (jinjer; from matvee, 2026-12-03)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/name.rs`

- Scope: how a user's name renders everywhere it appears: ShowMeYourName, ForceOwnerCrown, PlatformIndicators' icons (RoleColorEverywhere moved to 3.2.3, ruling 2026-12-04).
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin changes the text, colour and trailing icons of a name in chat, the member list and mentions on Phoenix.

### 2.3.14. Profiles (Nanda (from matvee, 2026-11-29))

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/profile.rs`

- Scope: sections and buttons in profile popouts and full profiles: ShowConnections, ReviewDB, PermissionsViewer, ViewIcons.
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin adds a section to the profile popout and the full profile on Phoenix.

### 2.3.15. Chat input (Nanda (Claude session; from meeeooooowwwwwww, 2026-12-07))

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/input.rs`

- Scope: buttons, counters and text changes in the chat input: QuickReply, TypingTweaks, Translate's button, FavoriteEmojiFirst and MoreQuickReactions in the emoji picker, ExpressionManager.
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin adds a button to the chat bar and reads or changes the draft before send on Phoenix.

### 2.3.16. Voice and audio (buslan)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/voice.rs`

- Scope: the voice panel and per-user audio: CallTimer, VolumeBooster (gain above 200 %), VoiceDownload (save voice messages).
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin shows an element in the voice panel and sets a user's volume above the client's limit on Phoenix.

### 2.3.17. Account panel (buslan)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/account.rs`

- Scope: entries and elements on the account panel at the bottom left: SpotifyControls' player, plugin quick toggles.
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin adds an element above the account panel on Phoenix.

### 2.3.18. Media (jinjer (the rest, from buslan, 2026-12-07); parts 1–4 buslan)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/media.rs`

- Scope: images, video and streams: ImageZoom, PictureInPicture, BlurNSFW, BiggerStreamPreview.
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin wraps an image or video element (blur, zoom lens, pop-out) and the stream preview size on Phoenix.

### 2.3.19. Channel and server lists (meeeooooowwwwwww (from buslan, 2026-12-05))

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/lists.rs`

- Scope: the server list and the channel list: BetterFolders, PinDMs.
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin adds, reorders and decorates entries in both lists on Phoenix.

### 2.3.20. Client behaviour patches (buslan)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/hooks/behaviour.rs`

- Scope: switches on the client's own logic rather than its views: AlwaysTrust (no untrusted-link and suspicious-file prompts), NoUnblockToJump, ShowAllMessageButtons.
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** each patch is one located function with its own on/off, and a miss turns off only that patch on Phoenix.

### 2.3.21. Overlay (Nanda (from matvee, 2026-11-29))

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/overlay.rs`

- Scope: PhoeCord's own overlay drawn above the client (the global overlay injection point of `docs/re/gpui-lifecycle.md`): toasts and notices from plugins.
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a plugin notification shows as a toast inside Phoenix on Phoenix.

### 2.3.22. Themes picker (jinjer; from matvee, 2026-12-03)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/themes.rs`

- Scope: the themes page in the PhoeCord settings tab: list, preview, switch, import (2.3.1, 2.3.2).
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** a theme is picked and applied without a restart on Phoenix.

### 2.3.23. Toolbox (buslan)

Added by the owner's ruling of 2026-11-26 (UI surfaces v1.0 needs that no task covered). Blocked on the detours (2.2.2/2.2.3) and on an account that gets past Phoenix's access gate.

**Files:** `crates/phoecord-loader/src/ui/toolbox.rs`

- Scope: the PhoeCord toolbox button in the title bar with plugin actions (Vencord's VencordToolbox).
- Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** plugins add actions to the toolbox, and it opens the settings tab on Phoenix.

### 2.3.24. PhoeCord settings section (Nanda)

Added by the owner's ruling of 2026-12-01: PhoeCord gets its own section in Phoenix's settings sidebar, laid out as Vencord's "Vencord Settings", and turning plugins and themes on and off moves there from the developer page (2.3.3, 2.3.22). **Before the 1.0 release.**

**Files:** `crates/phoecord-loader/src/hooks/settings_page.rs`, `crates/phoecord-loader/src/hooks/settings_host.rs`, `crates/phoecord-loader/src/ui/settings_view.rs`, `crates/phoecord-loader/src/ui/themes.rs`, a new locator for the settings sidebar

- **Sidebar:** a "PhoeCord" heading in Phoenix's settings sidebar with four entries, each opening its own page: **PhoeCord**, **Plugins**, **Themes**, **Backup & Restore**. The developer page no longer carries PhoeCord's block.
- **PhoeCord:** quick actions (open the settings folder, restart Discord, the source code); PhoeCord's own settings from `config.toml` (language, upstream proxy and the like) as switches, choices and text fields.
- **Plugins:** a short header; search by name and a filter (all, on, off); a card per plugin: name, description, switch, and a cog when the plugin has settings, which opens every setting of that plugin with its own control (switch, text, number, choice, list); the "install a package" action from 2.3.3, with rights shown before the install, and removing a package.
- **Themes:** the local themes as a list with the active one marked; a click applies it (2.3.22); open the themes folder, load the shipped themes that are missing, import a Vencord CSS theme (2.3.2). Online themes are out of scope.
- **Backup & Restore:** a warning that importing overwrites the current settings; export to one file and import from it: plugin settings and their on/off state, the active theme, PhoeCord's own settings.
- en + ru through `.ftl`. Every anchor is a typed locator (2.2.5), with the panic guard; a miss turns off only this surface.

**Done when:** on Phoenix the settings sidebar has a PhoeCord section with these four pages; plugins and themes are turned on and off only from there; a backup exported on one install restores on another. The live run is 2.5.1.

## Stage 2.4. Release v1.0

### 2.4.1. Top plugins on Phoenix, network parts (ken)

> **Split** (ruling, 2026-11-29, issue #232): this task closes with the network parts; the UI parts are **2.4.9**.

**Files:** `crates/phoecord-plugins/src/`

- The network parts of the top plugins (MessageLogger, FakeNitro, NoTrack, ClearURLs, SilentTyping, Translate, PlatformIndicators; ShowHiddenChannels was removed by the owner's ruling of 2026-11-26) work on Phoenix in-process as they do through the proxy.

**Done when:** each of them runs in an in-process launch on Phoenix (done 2026-11-29).

### 2.4.9. UI parts of the top plugins on Phoenix (ken: UI, Nanda: backend; before 1.0)

Split from 2.4.1 (ruling, 2026-11-29, issue #232). Part of v1.0 (ruling, 2026-11-30: every plugin is ready before the release; the ruling of 2026-11-29 had moved it after 1.0): ken writes the UI, Nanda the backend. Split by dependency (ruling, 2026-12-03, [recon #6](https://github.com/Nanda070/phoecord-recon/issues/6)): the image- and modal-bound parts are **2.4.10**.

**Files:** `crates/phoecord-plugins/src/`, `crates/phoecord-loader/src/ui/`, `crates/phoecord-loader/src/hooks/`

- Motion for PhoeCord's own elements (time-based, with a next-frame request), a small UI kit, bounded click keys.
- MessageLogger on the message row (`deleteStyle`, `inlineEdits` with times, `collapseDeleted`, removed attachments) and Translate (the translation with "Dismiss", a hover "Translate" button), on 2.3.4's `RowView` hook.
- PlatformIndicators on the profile and the member list; PermissionsViewer's chips and ViewIcons' picture buttons (open the link in the browser) on the profile.
- Each plugin follows `docs/PORTING_PLUGINS.md` with Vencord attribution.

**Done when:** the parts above are drawn by the loader on Phoenix 0.1.0.2208 (unit-tested, hooks wired). The live run is 2.5.1.

### 2.4.10. Image and modal UI of the top plugins on Phoenix (ken)

Split from 2.4.9 (ruling, 2026-12-03, [recon #6](https://github.com/Nanda070/phoecord-recon/issues/6)). **Depends on 2.3.12 (modals) and on 2.4.12 (a safe image element constructor)**: no GPUI image element is built by hand (a fault in `paint` is outside the breaker). The parts that wait on neither are 2.4.11 (ruling, 2026-12-03).

**Files:** `crates/phoecord-loader/src/ui/`, `crates/phoecord-loader/src/hooks/`

- FakeNitro's inline emoji and sticker images, ViewIcons' image window, PermissionsViewer's popout and modal with its menu entries.
- MessageLogger's history window and Translate's window, on 2.3.12's modals.

**Done when:** FakeNitro's emoji and stickers show as images, ViewIcons opens a picture in an image window, PermissionsViewer opens its popout and modal, and MessageLogger's history and Translate's window open as modals, on Phoenix with 2.4.12's image element and 2.3.12's modals. The live run is 2.5.1.

### 2.4.11. The top plugins' UI that waits on nothing (ken)

Split from 2.4.10 (ruling, 2026-12-03): the items of 2.4.9's first list that need neither 2.3.12's modals nor an image element, so they do not wait behind them.

**Files:** `crates/phoecord-loader/src/ui/`, `crates/phoecord-loader/src/hooks/`, `crates/phoecord-plugins/src/`

- MessageLogger's client patches: replies, edit-last and `+:emoji:` skip deleted messages; a deleted message's actions are hidden (Vencord `src/plugins/messageLogger/`).
- Translate's chat bar button (the window stays in 2.4.10).
- ViewIcons' menu entries (on 2.3.11's context menus), opening the link as the profile buttons do.
- FakeNitro's notice (its hidden embeds moved to 2.4.10, ruling [recon #7](https://github.com/Nanda070/phoecord-recon/issues/7), 2026-12-03).
- Each part follows `docs/PORTING_PLUGINS.md` with Vencord attribution; typed locators with the panic guard, a miss turns off only that part.

**Done when:** each part above is drawn or applied by the loader on Phoenix 0.1.0.2208 (unit-tested, hooks wired). The live run is 2.5.1.

### 2.4.12. A safe GPUI image element (ken)

New task (ruling, 2026-12-03). 2.4.10's images need an image element built the way the client builds one: ken found the avatar element live (`dyn Element`, vtable rva 0x16726810, size 0x68, URL at data+0xa0; `phoecord-recon`, `ken-static-2.4.9-frames-2026-12-02.md`), but the `Img` constructor is generic and inlined into its callers.

**Files:** `crates/phoecord-loader/src/hooks/element.rs` (or a new `hooks/image.rs`), `signatures/phoenix.toml`

- First choice: a non-generic client function that builds an image from a URL (`mana_gpui::components::avatar::Avatar`, `mana_gpui::media::layout_image::ImageElement`, or a monomorphized `img` wrapper), called like the `div` and text builders.
- Only if none exists: the element laid out by hand from a live snapshot of one the client built, checked field by field before it is ever drawn.
- A builder `image(url, size) -> AnyElement` behind a typed locator with the panic guard; a miss means no images, never a hand-built guess.

**Done when:** the loader builds an image element from an `https` URL that matches, field by field, one the client built on 0.1.0.2208 (unit-tested on a stand-in, the comparison against the client's own element recorded in `phoecord-recon`). Drawing it live is 2.5.1.

### 2.4.13. Message-row plugins (Nanda)

New task (ruling, 2026-12-04): 2.3.10 closed on the wrap alone; none of these five has code. In v1.0 (every plugin before the release, ruling 2026-11-30).

**Plugins:** MessageClickActions, ReplyTimestamp, ShikiCodeblocks, ShowTimeoutDuration, UserMessagesPronouns. Port each from Vencord's source: its settings and behaviour, names and keys as in Vencord.

**Where:** on and in a message row, on 2.3.10's render wrap and 2.4.9's row UI.

**Done when:** the code is in for each plugin (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian and tests on stand-ins; the live run is 2.5.1.

### 2.4.14. Context-menu plugins (jinjer)

New task (ruling, 2026-12-04): 2.3.11 closed on the menus alone; none of these three has code. In v1.0 (every plugin before the release, ruling 2026-11-30).

**Plugins:** BetterRoleContext, CopyUserURLs, ReverseImageSearch. Port each from Vencord's source: its settings and behaviour, names and keys as in Vencord.

**Where:** entries in the role, user and image menus, on 2.3.11's context menus.

**Done when:** the code is in for each plugin (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian and tests on stand-ins; the live run is 2.5.1.

### 2.4.15. Theme plugins (meeeooooowwwwwww (from ken, 2026-12-05))

New task (ruling, 2026-12-04): no task had them (`docs/PLUGINS.md` said only "2.3"). In v1.0 (every plugin before the release, ruling 2026-11-30).

**Plugins:** ClientTheme, FixCodeblockGap, NoMosaic. Port each from Vencord's source: its settings and behaviour, names and keys as in Vencord.

**Where:** the 2.3.1 theme engine (tokens) or a style hook where a token does not reach.

**Done when:** the code is in for each plugin (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian and tests on stand-ins; the live run is 2.5.1.

### 2.4.16. The rest of PermissionsViewer and ViewIcons (ken)

New task (ruling, 2026-12-04): 2.4.9 and 2.4.10 closed with these parts not ported. In v1.0 (every plugin before the release, ruling 2026-11-30).

**Plugins:** PermissionsViewer, ViewIcons. Port each from Vencord's source: its settings and behaviour, names and keys as in Vencord.

**Where:** the profile (2.3.14) and 2.4.10's image window.

**Done when:** the code is in for each plugin (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian and tests on stand-ins; the live run is 2.5.1.

### 2.4.17. The rest of ShowConnections (Nanda)

New task (ruling, 2026-12-04): 2.3.14 closed with the accounts as text. In v1.0 (every plugin before the release, ruling 2026-11-30).

**Plugins:** ShowConnections. Port each from Vencord's source: its settings and behaviour, names and keys as in Vencord.

**Where:** the profile sections of 2.3.14, with 2.4.12's image element for the icons.

**Done when:** the code is in for each plugin (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian and tests on stand-ins; the live run is 2.5.1.

### 2.4.2. Remaining v1.0 scope (Nanda)

**Files:** `crates/phoecord-plugins/src/`

- Complete every remaining 🌐 and 🌐 + 🎨 plugin.
- Port the 29 🎨 plugins of v1.0 (RoleColorEverywhere moved to 3.2.3, ruling 2026-12-04) (the list in `docs/PLUGINS.md`, ruling 2026-11-26) to Phoenix.
- Implement all panels: settings, plugin list, plugin settings, modals.

**Done when:** the plugin table in `docs/PLUGINS.md` shows all v1.0 plugins complete on Phoenix.

### 2.4.3. Plugin API stabilization (Nanda)

**Files:** `crates/phoecord-core/src/plugin.rs`, `crates/phoecord-plugin-sdk/`

- Freeze `API_VERSION = 1`; from this point, changes are minor-only (additive events, new `Host` methods).
- Review every public type and method in the Plugin API for stability: naming, lifetime, error types.
- Additive UI events for Phoenix hooks are still minor: `UiEvent::MenuAction`, `UiEvent::SettingsRender`, etc.
- Update the SDK to match; ensure `examples/hello-plugin` compiles against the frozen API.

**Done when:** `API_VERSION = 1` is set; no breaking changes are planned; the SDK examples compile.

### 2.4.4. Developer docs (Nanda)

**Files:** `docs/plugins/`

- Quick start: Rust + TypeScript (via the SDK's proc-macro and the WASM target).
- Event reference: every event type, when it fires, what fields it carries.
- Rights: what each right grants, how to request it, what the user sees.
- Publishing: how to distribute a `.wasm` package, versioning, the manifest format.
- Localization: how to add `.ftl` files, how `Host::t` works.

**Done when:** a new developer can follow the quick start to build, test and publish a plugin.

### 2.4.5. Installer 1.0 (Nanda)

Moved from buslan (ruling, 2026-11-26). The Phoenix part (loader injection, the transport choice, the Phoenix shortcut) is 2.2.8 (also Nanda's since the same day); 2.4.5 packages it.

**Files:** `crates/phoecord-installer/`, `crates/phoecord-installer-gui/`

- Windows installer with both Electron and Phoenix support.
- macOS and Linux with the network layer (proxy) only; Phoenix in-process transport is Windows-first.
- NSIS or WiX for Windows; `.deb` and `.rpm` for Linux; `.dmg` for macOS.
- Auto-update mechanism or clear instructions for manual update.

**Done when:** a user on each platform can install PhoeCord from a release binary.

### 2.4.6. Security audit (Nanda)

**Files:** `docs/SECURITY.md` (audit results), `ARCHITECTURE.md`

- Audit the CA: key generation, storage, trust scope, revocation on uninstall.
- Audit the proxy: no data leaks, hop-by-hop headers stripped, no open relay.
- Audit the loader: `unsafe` blocks reviewed, panic guards verified, no arbitrary code execution paths.
- Review the WASM sandbox: rights enforcement, time limits, memory limits.
- Document findings and mitigations.

**Done when:** `SECURITY.md` has an audit section with findings and mitigations. No critical issues remain open.

### 2.4.7. v1.0 release (Nanda)

**Files:** `docs/CHANGELOG.md`, `README.md`, release artifacts

- Tag `v1.0.0` on `main` after all tasks complete, except 2.5.1 (after 1.0, ruling 2026-11-29); every plugin of the v1.0 scope (`docs/PLUGINS.md`), 2.4.9 included, is ready before (rulings 2026-11-30); plugins marked `—` there (Decor, USRBG, …) are not in it.
- Build release binaries for Windows (x86-64), Linux (x86-64), macOS (x86-64, aarch64).
- Generate `SHA256SUMS` for all binaries.
- Write the `CHANGELOG.md` entry for v1.0.
- Update `README.md`: remove pre-alpha warnings, add install instructions.
- GitHub Release with binaries and changelog.

**Done when:** `v1.0.0` is tagged, release binaries are published, and `CHANGELOG.md` and `README.md` are updated.

### 2.4.8. macOS check of the 0.5.1 fixes (ken)

> **Closed without the check** (owner's ruling, 2026-11-26). The 0.5.1 macOS fixes stay unverified on a real Mac.

Was task 1.4.10. On a real Mac (Apple Silicon, macOS 13+), with the `.dmg` of the next release or of the `Package` workflow: the app opens with "unidentified developer" and Open Anyway (not "damaged"); install from the window; "Open Discord" starts Discord, its updater finishes, and `~/Library/Application Support/phoecord/launch.log` has no `Operation not permitted` or `installer.db` line; the client works through the proxy; Uninstall in the window, then removing the app, leaves no CA in the keychain and no launchd entry.

**Done when:** every step above passes, written in the ledger with the macOS version and the build.

### 2.4.27. Ported plugins and parts (Nanda, a Claude session; ruling 2026-12-07)

Plugins and on-screen parts ported from existing code under EUPL-1.2 (its licence text in `LICENSES/`, no other credit, per `docs/phase-2/AGENTS.md`); nothing is written from scratch: what has no code to port is in `docs/phase-2-plugins/`. One PR per plugin or small group; commits as it goes.

**Scope:** the rail's plugin buttons under Home (from 2.4.24); the on-screen parts of ReadAllNotificationsButton (the button), MessageLatency (the marker on slow messages), TypingIndicator (the icon in the channel list), UserVoiceShow (the voice icon by names and in the DM list), MemberCount (the counts in the server tooltip); NoPendingCount and ServerListIndicators (from 3.2.3), NotificationVolume (from 3.2.5), NoF1 (from 3.2.6); NoAnimations (the message fade), FontChanger and GifNames (not on the list before). Landed the same way before the task had its number: SpotifyControls (#331), AlwaysExpandRoles (#333), DisableCallIdle (#334).

**Done when:** each item works in an in-process launch on Phoenix (tests on stand-ins, its locators found on 0.1.0.2498 with `phoecord check` / `phoecord sigs`), its row in `docs/PLUGINS.md` is updated, strings in English and Russian; the live runs are 2.5.1.

### 2.4.28. Gateway dispatches to the loader on the proxy transport (ken; ruling 2026-12-08)

On Phoenix 0.1.0.2498 the in-process transport cannot start: it is all or nothing per launch (`Plan::all_in_process`, `crates/phoecord-loader/src/plan.rs`), and REST answers are streamed on that build, so `http_poll` stays off and `InProcessTransport::new` logs `this build lacks an entry point in memory; nothing hooked`. The launch then runs on the proxy transport, where the gateway dispatches reach the proxy's plugin chain only. Nothing in `Discord.exe` sees a dispatch, so every on-screen part fed by them has no data on 2498: BlurNSFW, MessageLogger's rows, the media probe of `phoecord-recon` #10, and the rest of what `docs/PLUGINS.md` marks "in an in-process launch on Phoenix". Found by buslan's two runs of jinjer's media probe (`phoecord-recon` #10, 2026-12-08).

**Scope:** on the proxy transport, install the gateway inflate hook (`hooks::gateway_recv`, located by `gateway_inflate`) read-only, so the loader's own engine (the UI side of the plugins that are on) is handed each dispatch the client decodes, without changing, dropping or sending anything: the network stays on the proxy, which keeps running the chain on the wire. Plugins that act on the wire must not act twice (the loader's copy only feeds the UI state). The same for 0.1.0.2208. Log lines in `docs/RUNBOOK.md`.

**Done when:** on a proxy launch the loader's plugins see `MESSAGE_CREATE` and the other dispatches they want (tests on stand-ins; a `loader.log` line that says the read-only gateway hook is in), nothing is sent or changed twice, the media probe's `messages-with-media-known` rises on 0.1.0.2498 (live run, 2.5.1 if it cannot be run before), and `docs/PLUGINS.md`'s "in-process only" notes are updated where the parts now work on the proxy transport too.

### 2.4.29. Taskbar pins of Phoenix start through PhoeCord (ken; ruling 2026-12-09)

Desktop Phoenix gets the loader only when `phoecord launch --channel phoenix` starts it. If a user pins the running Phoenix window to the taskbar, Windows pins plain `Discord.exe`, and every start from that pin comes without the loader: the access gate's bypass (2.4.26) is lost and the new process shows Phoenix's access screen again (issue #416). Item 6 of 2.4 stays: Discord's own shortcuts are not touched and there is no IFEO.

**Scope:** once the client's main window exists, the loader sets that window's AppUserModel properties (`RelaunchCommand`, `RelaunchDisplayNameResource`, `RelaunchIconResource`, then `ID`) through `SHGetPropertyStoreForWindow`, so a pin made from the running window runs `phoecord launch --channel phoenix` and shows the client's own icon (`crates/phoecord-loader/src/taskbar.rs`). Only in a client a `phoecord launch` started (`PHOECORD_LAUNCHER`). It runs on a thread of its own, polls up to 60 s for the window, and never unwinds into the client. Only pins made after the change are affected. Known gap: the properties are not cleared before the window is destroyed, because the loader does not subclass the client's window. Log lines in `docs/RUNBOOK.md`.

**Done when:** the command and icon builders are tested on stand-ins, `loader.log` says `taskbar: pins of this window start through <phoecord.exe>`, and a live check on Windows confirms that a pin made from the running window starts Phoenix with the loader (2.5.1 if it cannot be run before).

### 2.4.31. Full support of the latest Phoenix Stable and Canary (Nanda, ken, ctyzc, buslan; ruling 2026-12-10; done 2026-12-10, release 0.10.0, PRs #477, #480, #481, #482, #496, #498, #501)

Discord now ships Phoenix on Stable (2.0.101321 on 2026-12-10), PTB and Canary (2.0.101329), all newer than Development (2.0.101081); 0.1.0.2498 expires. The goal is full support of the latest **Stable** and **Canary**; Development is dropped. On Stable, `phoecord sigs` finds 70 structural locators and misses 43, and `phoecord check` finds 1 of the 5 table targets (the allocator).

**Scope:**
1. Every locator, struct layout and hook found on Stable and Canary, structurally where a byte mask breaks between builds. The reference mod `crates/sigs` (EUPL-1.2, works on 2.0.100825) may be taken and adapted directly. The loader picks layouts per build, so `--full` installs every hook there.
2. The 43 misses, split by area (each in its own files under `crates/phoecord-loader/src/locators/`):
   - **Nanda**, first: the foundation everything else waits on: http transport and responses, `http_send`, `http_poll`, the request and response layouts, the host allocator, `rust_alloc`, `rust_dealloc`, `gateway_send`, `frame_schedule`, `app_notify`, `access enforced`, `build expiry`. Then the table targets `colour_builder`, `gateway_registry`, `settings_page`, the Canary run with its differences from Stable, and media: `favorite media`, `favorite poster`, `stream quality`.
   - **ken**: home and friends (`pending counts`, `home count`, `home badge`, `relationship counts`, `server folder grid`, `channel row`) and messages (`message context menu`, `message to_value`, `message body`, `selectable text`, `mosaic`, `composer gift`, `pane commands`, `commands`).
   - **ctyzc**: settings (`settings label`, `settings visibility`, `settings section`, `settings sidebar rows`, `settings sidebar group`, `settings title`, `settings page changed`, `user panel`); five of them miss on one cause, `account-loading load matched 0 times`.
   - **buslan**: profile (`profile roles`, `member row`, `avatar viewer`).
3. The launcher (Nanda): Stable by default and Canary as an option, Phoenix installed from scratch for a user who never had it (GUI card and CLI), updates to the newest build of the chosen release, the daily build watch on Stable and Canary, Development marked unsupported.
4. The reference mod working plugins ported to Stable (Nanda): ViewIcons, the voice indicator (UserVoiceShow back from the archive), NoF1, NotificationVolume, ServerListIndicators, GifPaste, MessageLatency, BiggerStreamPreview, Questify.

**How:** each developer checks his places without starting Discord: `phoecord sigs %LOCALAPPDATA%\DiscordPhoenix\phoecord-builds\2.0.101321\Discord.exe` (the build is downloaded by the PhoeCord app: Install → Discord build → Stable → Update to Stable, or by `phoecord phoenix-update --release stable`). A PR names the places that became `found`; PRs are merged as they open (rebase, commits kept). The 2.5.1 checks go on in parallel.

**Done when:** `phoecord sigs` and `phoecord check` find every target on Stable and Canary (each remaining miss documented with why), a `--full` launch on Stable installs every hook (`loader.log`), the plugins run live on Stable (main session on the owner's PC), and the next release ships with Stable as the default. Target: the night of 2026-12-10.

### 2.4.32. Surviving new Phoenix builds (ken, from Nanda; ruling 2026-12-10)

Hand-over notes: [`notes-2.4.32-canary-101349.md`](notes-2.4.32-canary-101349.md).

Canary 2.0.101349 finds 66 of 111 targets: the structural locators of 2.4.31 hold on Stable 2.0.101321 and Canary 2.0.101329 but drift on a newer build, and the build then opens gate-only. **Scope:** make the structural locators robust to drift: a second route for each locator, no single offsets. **Done when:** `phoecord sigs` and `phoecord check` find 111 of 111 on the newest Stable and Canary (each remaining miss documented with why).

### 2.4.33. Server menu on 2.x (ken, from Nanda; ruling 2026-12-10)

On 2.x PhoeCord's entries in the server right-click menu were drawn twice, with the hover offset, so 0.10.0 ships without them there. **Scope:** fix the double drawing and the offset; group PhoeCord's entries in one submenu like Notification Settings; give menu entries their own icons (issue #497). **Done when:** the server menu on Stable and Canary shows PhoeCord's entries once, in one submenu, with icons, and the live check is written in the ledger. **Start from:** branch `nanda/server-menu-copy-pass`, commit afc81b0c (a menu's anchor matched by its push's return address where known), a fix for the double-drawn entries that is not verified live.

### 2.4.34. The locators new Phoenix builds still miss (ken: Linux, since 2026-12-22)

The rest of 2.4.32 and issue #868. **Scope now:** the Linux misses of the build watch: Canary 2.0.102113 (issue #1220) and Stable 2.0.101989 (issue #1112), 297 of 309 on both since #1219; each miss with its reason is in [`docs/research/phoenix-linux.md`](../../research/phoenix-linux.md). Windows is done (320 of 320 on Stable 2.0.101989 and Canary 2.0.102113). **Steps:** run `phoecord sigs` on the Linux ELF of the build; for each miss, tell a drifted anchor (fix the locator, a second route rather than a new offset) from a target the Linux build does not have or the Linux loader does not use (then it belongs in the optional list, so the watch does not count it); check that no other cached build loses a target. **Done when:** the build watch finds everything it needs on the newest Linux Stable and Canary, the issues close, and `docs/RUNBOOK.md` and the plugins' rows name no Linux miss that is fixed.

## Stage 2.5. Checks after the release

### 2.5.1. Every check, after the release (Nanda, ken, buslan, matvee, jinjer)

**Closed 2026-12-13** (owner's ruling), what was not checked stays unchecked; what was seen is in the README's 2.5.1 table. The text below is the plan.

Ruling, 2026-11-29: every check is done after v1.0, by everyone together. Tasks whose code was done and only checks were left are closed; their checks are here.

- **Plugins:** every plugin on Phoenix (in-process and through the proxy) and on today's clients; MessageLogger's bulk delete (2.4.1); VolumeBooster in a call (2.3.16); AlwaysTrust (2.3.20); the picture URL hook (2.3.8); FixImagesQuality's default mode (2.3.9); the live runs of the 2.3 UI hooks (2.3.15, 2.3.17–2.3.19, 2.3.23 and the others as they land).
- **Builds:** `phoecord check` on each new Phoenix build, misses fixed within 48 hours (was 2.2.9; ken fixes his signatures, buslan reviews); the typed locators on other builds (2.2.5); the re-run that confirms `gateway_registry` is unique (2.2.6); `phoecord check --no-addresses` by hand until the workflow in `phoecord-recon` runs (2.2.6).
- **Platforms:** real Windows, macOS and Linux machines: Desktop Phoenix on Linux and macOS (2.1.3, 2.1.4); the installers (.deb, .rpm, .dmg; 2.4.5); the 0.5.1 macOS fixes (2.4.8).

**Done when:** every item above is written in the ledger with the build, the platform and who checked it.
