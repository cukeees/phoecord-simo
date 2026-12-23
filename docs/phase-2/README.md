# Phase 2. Phoenix Canary release: plan for people

The work plan from Phoenix Canary to v1.0, written 25.11.2026 at Nanda's request. Goal: PhoeCord works inside Desktop Phoenix through an in-process transport, with a theme engine, in-client settings, and full Vencord parity — network and visual plugins, panels and themes.

> This is the plan for people. The spec, the step-by-step tasks and the ledger are in [`ai/`](ai/). If this file and [`ai/spec.md`](ai/spec.md) disagree, the spec wins.

## Status

23.12.2026, release 1.5.6: **79 tasks: 74 closed, 3 moved to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md) (2.3.18's rest, 2.4.16, 2.4.24), 1 closed without its check (2.4.8), 1 open (2.4.34).**

- **v1.0** was released as `1.0.0` on 12.12.2026 (2.4.7). What each release brought: [`docs/releases/`](../releases/) and [`docs/CHANGELOG.md`](../CHANGELOG.md).
- **Open: 2.4.34** (ken), the locators Linux still misses (#1112, #1226): what is left there is mostly for parts built only for Windows. Windows has none left: Stable 2.0.101989 and Canary 2.0.102113 are at 328 of 328 in `phoecord sigs`. The history of each task is in [the archive](../re/notes/plan-phase-2-2026-12-22.md).
- **2.5.1**, the live checks after the release, is closed (owner, 2026-12-13 and 2026-12-15); what was not checked stays unchecked. What was seen is in the table under stage 2.5. Checks left on newer plugins stand in their row in `docs/phase-2-plugins/`.
- **Elsewhere:** plugins written from scratch and macOS (P.89, P.92, P.93) in [`docs/phase-2-plugins/`](../phase-2-plugins/README.md); Linux (stage 3.4) in [`docs/phase-3/`](../phase-3/README.md).
- **Known:** Phoenix's `READY` is partial (the proxy forces a full one); Discord's access screen blocks some accounts, PhoeCord passes it itself since 2.4.26.

The rulings behind the closings (2026-11-29: checks after the release; signatures unique on the current build and masked, [#232](https://github.com/Nanda070/phoecord/issues/232)) are in [`docs/DECISIONS.md`](../DECISIONS.md). The status text up to 2026-12-19, with the release list and the RE notes by person, is in [the archive](../re/notes/plan-status-2026-12-19.md).

## What we get

- **A user** installs PhoeCord on Windows, starts Discord Phoenix and gets every Vencord plugin — network and visual — with custom themes, an in-client settings tab, and no extra process or CA trust required. On today's Electron client, the network layer works as before. Uninstalling is one button.
- **A plugin author** writes a WASM plugin that uses both network events and Phoenix UI hooks (message accessories, context menu entries, settings pages), following the developer docs.
- **The team** ships v1.0 with a frozen Plugin API, a security audit, signed releases and a process for updating signatures within 48 hours of a new Phoenix build.

## Decisions

Decisions from Phase 1 that carry forward (see `docs/phase-1/README.md` for quotes and dates):

- The in-client UI (settings tab, visual plugins, themes) is built only for Phoenix; on today's Electron client PhoeCord stays network-only.
- Hybrid transport: proxy today, in-process on Phoenix; the proxy as the fallback.
- Plugin runtime: WASM (wasmtime + WIT).
- No code signing (like Vencord).
- GPL-3.0-or-later; plugin SDK MIT.
- Full Vencord parity including visual plugins and panels.
- Vencord source reused with attribution.
- Dev tools (1.3.9–1.3.11) written from scratch; the reference mod has no licence, so no code is copied. (Superseded: the reference mod is EUPL-1.2 since 2026-11-27; its code is taken and adapted directly, and `LICENSE` keeps only our GPL-3.0.)

New decisions for Phase 2 (made when the research answers them):

- Loading path: **launcher (APC injection)** on Phoenix, decided in 2.1.7 (ruling, 2026-11-26), live-observed via a third-party tool (`docs/ARCHITECTURE.md`, "Phoenix is different"). Sideload (`version.dll`) stays how today's Electron client is reached.
- Hook timing: synchronous under the loader lock or suspended-thread — decided in 2.1.7.
- Proxy reach on Phoenix: **option 1, no hook** (2.1.8, ruling 2026-11-26): `--proxy-server` or the system proxy plus the PhoeCord CA in the system store. `HTTPS_PROXY` is ignored.
- Supported Discord builds: **the latest Phoenix Stable and Canary** (ruling 2026-12-10, task 2.4.31). Development builds (0.1.0.2498, 2.0.101081) are no longer supported since 2.4.31 landed (release 0.10.0); users were told to move to Stable (news channel, 2026-12-10).
- Signature merging: **unique on the current build, masked on build-specific bytes** — not held for a second build (2.2.9, ruling 2026-11-29, [#232](https://github.com/Nanda070/phoecord/issues/232)); a new build is pulled for the check once it exists, but none is pulled ahead of Discord shipping one.

**Not doing in Phase 2:** UI plugins through WASM (declarative elements → GPUI); the UI layer on macOS and Linux (Windows first, Linux in-process transport later); a third-party plugin catalogue with signature checks; languages other than English and Russian; Android or iOS. (Done since outside this phase: the UI layer on Linux, 3.4, and macOS, P.89; Polish in 1.0.8 and Spanish in 1.4.1.)

## Open questions

1. **DLL search.** ~~Does Phoenix `Discord.exe` restrict DLL search to the system directory?~~ Answered (2.1.2): nothing in the PE header or manifest; the process calls `SetDefaultDllDirectories` at run time; the launcher (2.1.7) does not depend on it.
2. **Hook timing.** ~~What is the real deadline: first frame, first gateway connect, first request?~~ Answered by live observation (2.1.7, 2026-11-26): hooks installed in 858 ms, before the client reports ready; no crash, live account traffic flowed normally afterward.
3. **Outgoing gateway.** ~~Is there a function that sends client → server gateway frames in-process?~~ Answered (2.1.6, 2.2.4): yes; every outgoing text frame, `IDENTIFY`, resume and the heartbeat included, ends in the connection loop's `send_text`, hooked live (PR #224); the frame encoder detour stays as the fallback.
4. **READY on Desktop.** ~~Is READY applied outside the event registry?~~ Answered (2.1.6): `READY` is handled specially; 2.2.3 hooks the frame inflater, which sees it as JSON like every event.
5. **Allocator stability.** ~~How stable is the allocator discovery across builds?~~ Answered (2.4.21, 2.4.31): found structurally since 2.4.21; it drifted once (Stable 2.0.101652, #868) and was found again.
6. **Prologues.** What share of hook targets have a prologue an entry hook can take? (2.2; never counted: a target whose prologue does not fit is refused and only its feature is off)
7. **Build cadence.** ~~How often does Phoenix ship new builds?~~ Seen since the build watch (2.4.31): Canary up to several builds a day, Stable three builds between 10 and 18 December 2026 (2.0.101321, 2.0.101652, 2.0.101989); locators are structural, so most builds need no new release.
8. **GPUI revision.** ~~Does Phoenix pin the same GPUI revision as our reference build?~~ Answered (2.2.1): no; Version Tracking accepts 18 of about 2,134 `gpui::` correlations, so symbols do not carry over and locators are written per function.
9. **Store schema.** Is Phoenix's `cache.sqlite` stable enough to read? (2.1)
10. **Terms and risk.** Injecting into Phoenix is a Terms question for the owner. (not engineering)

## Who does what

| | Nanda | ken | buslan | matvee | jinjer | meeeooooowwwwwww |
|:---|:---|:---|:---|:---|:---|:---|
| Area | RE for Nanda's own tasks and a contributor's (ken, buslan, matvee and jinjer do their own, rulings 2026-11-29, 2026-11-30 and 2026-12-03); decisions, Plugin API, security, release, review and merging | proxy, transport, wire format, degradation; his own RE in his own Ghidra | discovery, tooling, installer, signatures, UI hooks | locators, UI hooks, theme engine | user names, themes picker, media (2.3.18); his own RE in his own Ghidra | chat input, channel and server lists, theme plugins; his own RE in his own Ghidra (ruling 2026-12-05) |
| Tasks | 2.1.1, 2.1.2, 2.1.5, 2.1.6, 2.1.7; 2.2.1, 2.2.8, 2.2.10; 2.3.2, 2.3.5, 2.3.6, 2.3.11; 2.4.2, 2.4.3, 2.4.4, 2.4.5, 2.4.6, 2.4.7; 2.3.8, 2.3.9 (from buslan, 2026-11-30); 2.4.9 (backend); from matvee (2026-11-29): 2.2.6, 2.3.4, 2.3.10, 2.3.14, 2.3.21; 2.1.10 (from matvee, 2026-11-30); 2.3.24 (2026-12-01); 2.3.12 (from jinjer, 2026-12-03); RE for own tasks and contributors'; 2.4.13, 2.4.17 (2026-12-04); 2.4.18 (2026-12-04); 2.4.30, 2.4.31 (closed 2026-12-10); 2.4.32, 2.4.33 (to ken, 2026-12-10) | 2.1.3, 2.1.4, 2.1.8; 2.2.2, 2.2.3, 2.2.4, 2.2.7, 2.2.11; 2.3.3, 2.3.7; 2.4.1, 2.4.8; 2.4.9 (UI), 2.4.10, 2.4.11, 2.4.12; 2.4.15 (to meeeooooowwwwwww, 2026-12-05), 2.4.16 (2026-12-04); 2.4.19 (2026-12-04); 2.4.20, 2.4.22 (2026-12-05); 2.4.28 (2026-12-08); 2.4.32, 2.4.33 (from Nanda, 2026-12-10), closed; **2.4.34, the Linux locators (2026-12-22), open** | 2.2.9, 2.3.15–2.3.20, 2.3.23 (2.3.15 and 2.3.19 to meeeooooowwwwwww, 2026-12-05; the rest of 2.3.18 to jinjer, 2026-12-07), all closed; 2.4.34's Canary part on Windows (2026-12-17), done | 2.1.9; 2.2.5; 2.3.1, all closed (2.2.6, 2.3.4, 2.3.10, 2.3.14, 2.3.21 moved to Nanda, 2026-11-29; 2.1.10, 2026-11-30; 2.3.13, 2.3.22 to jinjer and 2.3.12 on to Nanda, 2026-12-03) | 2.3.13, 2.3.22 (from matvee, 2026-12-03); 2.4.14 (2026-12-04), closed; the rest of 2.3.18 (from buslan, 2026-12-07) | 2.3.15, 2.3.19 (from buslan), 2.4.15 (from ken) (2026-12-05) |

**A PR delivers a whole task** (ruling, 2026-12-01): one PR per task that meets the task's "done when"; partial PRs ("part 1", "data side") are sent back unreviewed, unless the part unblocks another task (then the PR says which); only the live run stays in 2.5.1. Every task has an owner (2.3.10–2.3.23 assigned 2026-11-27; ken takes none of them). **2.5.1, the checks after the release, is everyone's** (ruling, 2026-11-29). 2.3.10's generic render wrap, which most other surfaces build on, is in (closed 2026-11-30).

**RE: every developer does the RE for his own tasks (rulings 2026-11-30, 2026-11-29, 2026-11-27).** **ken**, **buslan**, **matvee**, **jinjer**, **meeeooooowwwwwww** and **ctyzc** (since 2026-12-07) do all the RE for their own tasks themselves, in their own Ghidra (decompiler included), and never hand it to Nanda: their tasks never "wait on Nanda" for RE (buslan's include the GPUI style setters and event handlers his UI hooks need, and 2.3.20's functions; matvee's the hooks of 2.3.1; jinjer's the hooks of 2.3.13 and 2.3.22, from matvee 2026-12-03; 2.3.12 went on to Nanda the same day). Nanda does the RE for Nanda's own tasks. For a **contributor**, Nanda finds every function a task needs in Ghidra (address, prologue, type layout) and writes it in the private `phoecord-recon` notes; the task's owner writes the locator, the hook and the code from those notes, and a task that "waits on RE" waits on Nanda.

Plugin API changes (`phoecord-core::plugin`) are made by Nanda only.

## Open tasks

Only **2.4.34** (ken): its row is in stage 2.4 below. Open plugin tasks are in [`docs/phase-2-plugins/`](../phase-2-plugins/README.md).

## Tasks

Details, files and "done when" in [`ai/plan.md`](ai/plan.md). **This table is the only place task status is tracked**; `ROADMAP.md` and `ai/plan.md` carry no checkboxes.

### Stage 2.1. Phoenix reconnaissance · `0.7`

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **2.1.1** 🔴 | Phoenix discovery: install paths on Windows and Linux, update `discover` module, `phoecord launch --channel phoenix` | Nanda | ✅ done |
| **2.1.2** 🔴 | Binary inspection: PE headers, import table, DLL search restrictions, dependent-load flags, update scheme | Nanda | ✅ |
| **2.1.3** 🔴 | Proxy behavior: does Phoenix honour `HTTPS_PROXY`, the system proxy, the system CA store; does it pin | ken | ✅ done, 2026-11-27 |
| **2.1.4** 🔴 | Gateway wire format for the proxy fallback: encoding (JSON / ETF), compression (zlib / zstd), new events and fields | ken | ✅ done |
| **2.1.5** 🔴 | Locate the HTTP transport in the binary: `ReqwestTransport::send`, the vtable, type layouts, allocator shims | Nanda | ✅ done |
| **2.1.6** 🔴 | Locate the Gateway registry: per-domain tables, seed events, handler ABI, READY handling; search for outgoing send | Nanda | ✅ done |
| **2.1.7** 🔴 | Loading path decision and prototype: sideload vs launcher; hook timing test | Nanda | ✅ done, 2026-11-26 |
| **2.1.8** 🔴 | Proxy reach decision and fallback: option 1 / 2 / 3 from `ARCHITECTURE.md`; implement the chosen path | ken | ✅ done, 2026-11-26 |
| **2.1.9** 🟡 | Recon report: `docs/research/phoenix-recon.md` with all findings, decisions for 2.2–2.4; update `ARCHITECTURE.md` | matvee | ✅ done, #117 |
| **2.1.10** 🟡 | Gateway fixtures without personal data (was 1.1.9): READY, GUILD_CREATE, MESSAGE_*, PRESENCE_UPDATE, TYPING_START from a throwaway account, both encodings, scrubbed | Nanda (from matvee, 2026-11-30) | ✅ done, 2026-12-01, #270 |

### Stage 2.2. Reverse engineering and AOB signatures · `0.8`

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **2.2.1** 🔴 | Ghidra / IDA project on Phoenix Canary: GPUI symbols imported from the reference build (1.6) | Nanda | ✅ done |
| **2.2.2** 🔴 | HTTP transport hook: inline entry on `send`, vtable swap for `poll`, allocator-safe body replacement | ken | ✅ done, 2026-11-29, #232 |
| **2.2.3** 🔴 | Gateway registry detours: per-event handler swap, `Engine::on_dispatch` wiring | ken | ✅ done, 2026-11-29, #232 |
| **2.2.4** 🟡 | Outgoing gateway hook (if found in 2.1.6): `Engine::on_send` wiring | ken | ✅ done, 27.11, #224 |
| **2.2.5** 🔴 | Typed locators (`Found<T>`) for decoded structures: struct sizes, field offsets, handler ABI | matvee | ✅ done, 2026-11-29 |
| **2.2.6** 🔴 | `phoecord check <exe>`: run all locators against a binary, CI on `.text` dumps | Nanda (from matvee, 2026-11-29) | ✅ done, 2026-11-29 |
| **2.2.7** 🔴 | In-process transport wired to `Engine`: REST and Gateway through the hook layer, `Effects` delivery | ken | ✅ done, 2026-11-29, #232 |
| **2.2.8** 🔴 | Phoenix installer and transport choice: `phoecord launch` picks in-process (no proxy) or proxy per launch from a cached signature check, shortcut, reconcile after Phoenix updates, uninstall | Nanda | ✅ done, 2026-11-27, #120 |
| **2.2.9** 🔴 | `phoecord check` run and fixed on each new Phoenix build (was "every signature verified unique on two adjacent builds") | buslan | ✅ done, 2026-11-29, #232 |
| **2.2.10** 🟡 | Signature updates without rebuilding the loader; hot-fix path for TOML AOB entries | Nanda | ✅ done, 2026-11-27 |
| **2.2.11** 🔴 | Loader check inside Discord Canary (was 1.5.9): one worker per start, in-memory hash equals the file's, under 20 ms, `loader connected` in the proxy log, clean uninstall | ken | ✅ done |

### Stage 2.3. UI hooks and theme engine · `0.9`

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **2.3.1** 🔴 | Theme engine: `theme.toml` → GPUI palette, live switching | matvee | ✅ done, 2026-12-01 |
| **2.3.2** 🟡 | 3 built-in themes + import of Vencord themes where they translate to a palette | Nanda | ✅ done, 2026-11-27 |
| **2.3.3** 🔴 | PhoeCord settings tab in Phoenix: plugins, settings, install / remove packages with rights shown, en + ru | ken | ✅ done, 2026-11-30 |
| **2.3.4** 🔴 | MessageLogger UI: deleted messages struck through, edit history on hover | Nanda (from matvee, 2026-11-29) | ✅ done, 2026-11-30 |
| **2.3.5** 🟡 | Message context menu: plugin action entries in right-click and `...` menus | Nanda | ✅ done, 2026-11-27 |
| **2.3.6** 🟡 | Optimistic delete hook: `Store::delete_message` visible to plugins (MessageLogger sees local deletes) | Nanda | ✅ done, 2026-11-27 |
| **2.3.7** 🔴 | Degradation verified: unknown build → network only, no crashes; missing signature → that feature off only | ken | ✅ done, 2026-11-26 |
| **2.3.8** 🟡 | CDN picture hook for USRBG and Decor (was 1.2.14's blocker): native avatar/banner loading by hash, not a REST route | Nanda | ✅ done, 2026-11-30 |
| **2.3.9** 🟡 | FixImagesQuality's default mode on Phoenix (was 1.2.15's open part): images in chat at original resolution through the picture-loading path of 2.3.8 | Nanda | ✅ done, 2026-11-30 |
| **2.3.10** 🔴 | Generic view-render wrap and message-row accessories | Nanda (from matvee, 2026-11-29) | ✅ done, 2026-11-30 |
| **2.3.11** 🔴 | Every context menu | Nanda | ✅ done, 2026-11-27 |
| **2.3.12** 🔴 | Modals | Nanda (from jinjer, 2026-12-03; before that matvee) | ✅ done, 2026-12-03 |
| **2.3.13** 🔴 | User names | jinjer (from matvee, 2026-12-03) | ✅ done, 2026-12-04, #286 |
| **2.3.14** 🔴 | Profiles | Nanda (from matvee, 2026-11-29) | ✅ done, 2026-11-30 |
| **2.3.15** 🔴 | Chat input | Nanda (Claude session; from meeeooooowwwwwww, 2026-12-07) | ✅ done, 2026-12-07, #337 |
| **2.3.16** 🔴 | Voice and audio | buslan | ✅ done, 2026-12-04 |
| **2.3.17** 🔴 | Account panel | buslan; SpotifyControls by Nanda (Claude session, 2026-12-07) | ✅ done, 2026-12-07, #331 |
| **2.3.18** 🔴 | Media | jinjer (the rest, from buslan, 2026-12-07); parts 1–4 buslan | ➡️ moved to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md) |
| **2.3.19** 🔴 | Channel and server lists | meeeooooowwwwwww (from buslan, 2026-12-05) | ✅ done, 2026-12-05, #299 |
| **2.3.21** 🔴 | Overlay | Nanda (from matvee, 2026-11-29) | ✅ done, 2026-11-30 |
| **2.3.20** 🔴 | Client behaviour patches | buslan | ✅ done, 2026-12-01 |
| **2.3.22** 🔴 | Themes picker | jinjer (from matvee, 2026-12-03) | ✅ done, 2026-12-03 |
| **2.3.23** 🔴 | Toolbox | buslan | ✅ done, 2026-12-05 |
| **2.3.24** 🔴 | PhoeCord settings section: its own entry in Phoenix's settings sidebar with PhoeCord, Plugins, Themes and Backup & Restore pages, as Vencord's; plugins and themes are turned on and off only there | Nanda | ✅ done, 2026-12-01, #271 |

### Stage 2.4. Release v1.0 · `1.0`

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **2.4.1** 🔴 | Top plugins on Phoenix, network parts only (was network + UI; split by ruling, [#232](https://github.com/Nanda070/phoecord/issues/232), 2026-11-29): MessageLogger, FakeNitro, NoTrack, ClearURLs, SilentTyping, Translate, PlatformIndicators | ken | ✅ done, 2026-11-27 |
| **2.4.9** 🔴 | UI parts of the top plugins on Phoenix (split from 2.4.1, ruling [#232](https://github.com/Nanda070/phoecord/issues/232), 2026-11-29); before the 1.0 release (ruling, 2026-11-30); the image and modal parts split to **2.4.10** (ruling [recon #6](https://github.com/Nanda070/phoecord-recon/issues/6), 2026-12-03) | ken (UI), Nanda (backend) | ✅ done, 2026-12-03, #252 |
| **2.4.10** 🔴 | Image and modal UI of the top plugins on Phoenix (split from 2.4.9, ruling [recon #6](https://github.com/Nanda070/phoecord-recon/issues/6), 2026-12-03) | ken | ✅ done, 2026-12-04, #278 |
| **2.4.11** 🔴 | The top plugins' UI that waits on nothing (split from 2.4.10, ruling 2026-12-03) | ken | ✅ done, 03.12, #275 |
| **2.4.12** 🔴 | A safe GPUI image element (ruling 2026-12-03) | ken | ✅ done, 03.12, #277 |
| **2.4.13** 🔴 | Message-row plugins: MessageClickActions, ReplyTimestamp, ShikiCodeblocks, ShowTimeoutDuration, UserMessagesPronouns (ruling 2026-12-04) | Nanda | ✅ done, 2026-12-04 |
| **2.4.14** 🔴 | Context-menu plugins: BetterRoleContext (removed 2026-12-13), CopyUserURLs, ReverseImageSearch (ruling 2026-12-04) | jinjer | ✅ done, 2026-12-04, #285 |
| **2.4.15** 🔴 | Theme plugins: ClientTheme, FixCodeblockGap, NoMosaic (ruling 2026-12-04) | meeeooooowwwwwww (from ken, 2026-12-05) | ✅ done, 2026-12-09, #422 |
| **2.4.16** 🔴 | The rest of PermissionsViewer and ViewIcons: the button beside the roles and role icons; opening an avatar or banner by clicking it, as Vencord does (ruling 2026-12-04) | ken | ➡️ moved to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md) |
| **2.4.17** 🔴 | The rest of ShowConnections: the linked accounts with their icons and links, not text (ruling 2026-12-04) | Nanda | ✅ done, 2026-12-06 |
| **2.4.18** 🔴 | MessageClickActions' wiring: a click on a message row with its count and modifiers, and Backspace, reach `message_click_actions::decide` (ruling 2026-12-04) | Nanda | ✅ done, 2026-12-06, #318 |
| **2.4.19** 🔴 | The PhoeCord app's new look (`phoecord-installer-gui`): a prettier, smoother, easier app with more animation, tabs and backgrounds; references: [LiveWall](https://github.com/Nanda070/LiveWall) for the app's opening and onboarding, [Horizon-Offline-launcher](https://github.com/gerdaroot/Horizon-Offline-launcher) for the in-app UI, colours and tabs; ken makes every design decision (ruling 2026-12-04) | ken | ✅ done, 2026-12-05, #295 |
| **2.4.20** 🔴 | The theme engine's colours at start: `[colors]` from a `theme.toml` set before launch show only after the client's own theme changes, because `App::global::<ManaTheme>()` runs only then on 0.1.0.2208 (found by ken in 3.1.4, PR #287; repro in the phase-3 ledger and `phoecord-recon` "3.1.4 prep"); a theme must show from the client's start. **First priority** for ken (ruling 2026-12-05) | ken | ✅ done, 2026-12-05, #295 |
| **2.4.21** 🔴 | Signatures on Phoenix 0.1.0.2498: 0.1.0.2208 expires (the client's 14-day build stamp), the reference mod and the client's updater moved to 0.1.0.2498; with the 2208 table relabelled, `phoecord check` finds 42 of 90 on 2498: 47 of the 90 signatures miss (among them every context-menu push and anchor, the HTTP `http_send`/`http_poll`, `rust_alloc`, the settings sidebar and header, the renders of the account panel, channel list and rows, rail, profile, video view, layer host, app and window chrome, the input bar elements, `frame_schedule`, `app_notify`, `reaction_add`, the picture URL functions and the volume clamps) and 3 of the 5 typed locators (`http_send`, `allocator`, `settings_page`); a `[build."0.1.0.2498"]` table where every hook resolves; the build is in `phoecord-recon`'s release `phoenix-0.1.0.2498`. Each owner re-finds the signatures of his own hooks (ken: transport, allocator, frames; buslan: account panel, volume, video, window chrome; meeeooooowwwwwww: channel lists, rail, input bar; Nanda: context menus, settings page, profile, pictures, reactions); Nanda tracks it (ruling 2026-12-05) | Nanda (each hook's owner) | ✅ done, 2026-12-07, #330 |
| **2.4.22** 🔴 | Surviving Phoenix updates the way the reference mod does (the reference mod ``, EUPL-1.2; its licence in `LICENSES/` only): (a) structural locators that find a function by its code flow (calls, constants, field offsets) instead of byte patterns, cached per build key, replacing or backing the AOB tables; (b) a manifest of the supported Phoenix build per OS (version, Discord's own `full.distro` URL, SHA-256, size, like the reference mod `discord.json`), a warning when the installed build differs and a "download the supported Discord" button in the PhoeCord app that fetches Discord's own package, checks size and hash and installs it on the next start; (c) patching the client's build expiry is **not** in this task (owner's decision pending: it bypasses Discord's forced update) (ruling 2026-12-05) | ken | ✅ done, 2026-12-05, #295 |
| **2.4.24** 🔴 | Adding entries to the DM list and the rail (the "adds" of 2.3.19's done-when, #292), and the order BetterFolders' drag may save (BetterFolders removed 2026-12-13): a DM through a channel the client holds (first try: a synthetic `CHANNEL_CREATE` through the gateway path, then the client's own "open DM" action), the rail through a row kind of its own (the kind field of the 0x48-byte items), never a duplicate server item; the folder-order save, if it goes through the HTTP hook (settings-proto PATCH), restored to the client's own order. If neither works on 0.1.0.2498 either, it closes as not possible on Phoenix with the evidence in `phoecord-recon` | meeeooooowwwwwww | ➡️ moved to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md) |
| **2.4.25** 🔴 | Review findings of the merged #295, #299 and #300 (were issues #296, #297, #298). **ken (#295):** BlockKeywords' refill with NoBlockedMessages (blocked authors in the extra pages; a short page stops history) and a newly matching `MESSAGE_UPDATE` (turn it into a delete); SpoilerMode's "always" reads `enabled`, the plugin's own switch, so it is always on (SilentMessageToggle too); `Scan::http_layout` falls back to the 2208 offsets for any table (a 2498 hot-fix writes the request at wrong offsets); KeywordNotify drops `/r/rust`-like entries and splits regexes on commas; `discord_build::apply` deletes the staged build when the installed version can't be read; nits: progress after an unpack failure, `warn_unsupported`'s doc, `phoecord check` writes `locators.json`, `tweaks::apply`'s alignment claim. **meeeooooowwwwwww (#299):** `DmCache` grows on every list change with no pin out of place; a failed early install leaves a prepared, uninstalled rail hook; early reordering stays on for an unknown build; pins load only on READY or a menu click; nits: `dm_ids_exit` has no unwind info, `rail_items_clone` unmasked stack size and frame offset, three ledger lines, the reference mod named in the README and ledger, "Unpin DM"'s toast title. **buslan (#300):** the timer row through `overlay` instead of `append` (the panel jumps), a frame request only when the second changes, a call on another device starts the timer (check `session_id`), turning the plugin off mid-call leaves it counting, READY not handled; nits: `format` needs a restart, the `call_timer` arm under VolumeBooster's comment | ken, meeeooooowwwwwww, buslan | ✅ done, 2026-12-09, #295 |
| **2.4.26** 🔴 | `ClientAccessGate`'s reader always answers "no gate": the owner's own bypass of Discord's access screen (2.1.3's "known": blocks some accounts; worked around until now only by `--also-inject`ing the reference mod `phoenix.dll` next to PhoeCord). Owner's ruling, 2026-12-05 ([ledger](ai/ledger.md)), narrowing `AGENTS.md`'s "no access-gate bypass" rule for this task | Nanda | ✅ done, 2026-12-05 |
| **2.4.27** 🔴 | Ported plugins and parts (ruling 2026-12-07): plugins and on-screen parts ported from existing code under EUPL-1.2 (licence text in `LICENSES/`), nothing written from scratch; one Claude session does it, one PR per plugin or small group, commits as it goes. Scope: the rail's plugin buttons under Home (from 2.4.24); the on-screen parts of ReadAllNotificationsButton (the button), MessageLatency (the marker), TypingIndicator (the channel list icon), UserVoiceShow (the voice icon by names and in the DM list), MemberCount (the counts in the server tooltip); NoPendingCount, ServerListIndicators (from 3.2.3), NotificationVolume (from 3.2.5), NoF1 (from 3.2.6); NoAnimations (the message fade), FontChanger, GifNames (new to the list). Already landed the same way: SpotifyControls (#331), AlwaysExpandRoles (#333), DisableCallIdle (#334) | Nanda (Claude session) | ✅ done, 2026-12-07, #340 |
| **2.4.28** 🔴 | Gateway dispatches to the loader on the proxy transport: on 0.1.0.2498 the in-process transport cannot start (REST answers are streamed, `http_poll` stays off, all or nothing per launch), so nothing in `Discord.exe` sees a dispatch and the on-screen parts fed by them have no data; install the gateway inflate hook read-only on the proxy transport too (found by `phoecord-recon` #10, ruling 2026-12-08; details in `ai/plan.md`) | ken | ✅ done, 2026-12-09, #428 |
| **2.4.29** 🔴 | Taskbar pins of a running Phoenix start through PhoeCord (issue #416, option 2; `ai/plan.md` §2.4.29) | ken (ruling 2026-12-09) | ✅ done, 2026-12-09, #428 |
| **2.4.33** 🔴 | Server menu on 2.x: PhoeCord's entries were drawn twice with the hover offset; fix it and group the entries in one submenu like Notification Settings; plus own icons for menu entries (issue #497). Plan §2.4.33 | **ken** (from Nanda, ruling 2026-12-10) | ✅ done, 2026-12-12, #631 |
| **2.4.32** 🔴 | Surviving new Phoenix builds: Canary 2.0.101349 finds 66 of 111; make the structural locators robust to drift (second routes, no single offsets), target 111/111 on the newest Stable and Canary. Plan §2.4.32 | **ken** (from Nanda, ruling 2026-12-10) | ✅ done, 2026-12-12 |
| **2.4.31** 🔴 | Full support of the latest Phoenix **Stable** and **Canary** (ruling 2026-12-10): every locator, layout and hook found on Stable 2.0.101321 and Canary 2.0.101329, structurally where possible (the reference mod `crates/sigs` may be taken), so `--full` runs every plugin there; the launcher follows Stable (default) and Canary, installs Phoenix from scratch, and the build watch follows both. Plan §2.4.31 | **Nanda**: the foundation first (http transport and responses, `http_send`, `http_poll`, request and response layouts, host allocator, `rust_alloc`, `rust_dealloc`, `gateway_send`, `frame_schedule`, `app_notify`, `access enforced`, `build expiry`); tables and Canary (`colour_builder`, `gateway_registry`, `settings_page`, the Canary run); media (`favorite media`, `favorite poster`, `stream quality`); the launcher and the the reference mod plugin ports. **ken**: home and friends (`pending counts`, `home count`, `home badge`, `relationship counts`, `server folder grid`, `channel row`); messages (`message context menu`, `message to_value`, `message body`, `selectable text`, `mosaic`, `composer gift`, `pane commands`, `commands`). **ctyzc**: settings (`settings label`, `settings visibility`, `settings section`, `settings sidebar rows`, `settings sidebar group`, `settings title`, `settings page changed`, `user panel`; five miss on one cause, `account-loading load matched 0 times`). **buslan**: profile (`profile roles`, `member row`, `avatar viewer`). | ✅ done, 2026-12-10, #477 |
| **2.4.34** 🔴 | The locators new Phoenix builds still miss (the rest of 2.4.32 and issue #868), so every hook finds its target on the newest Stable and Canary, Windows and Linux. Plan §2.4.34 | **ken**: the Linux locators (since 2026-12-22). Before: ken (ruling 2026-12-12), Claude (Nanda's session) for the rest of Stable 2.0.101652 on Windows (2026-12-16), buslan for Canary from 2026-12-17 (ruling) | 🛠 **open** (ken): Windows done; Linux misses the ones listed in [#1112](https://github.com/Nanda070/phoecord/issues/1112), most of them for parts built only for Windows |
| **2.4.30** 🔴 | Discord 2.0.x support, build picker, gate-only and build watch: PhoeCord starts safely on the newest Discord builds (a gate-only start, the access bypass alone, chosen by itself on a build with no signature table; a build picker in the app fed by Discord's own channel manifests), the locators ported to 2.0.x with a second route for each chain that broke, and a daily CI watch of Discord's newest builds. Ruling 2026-12-09 | Nanda/Claude | ✅ done, 2026-12-10 |
| **2.4.2** 🔴 | Remaining v1.0 scope: every 🌐 and 🌐 + 🎨 plugin complete, the 30 most-used 🎨 plugins, all panels | Nanda | ✅ done, 2026-11-27 |
| **2.4.3** 🔴 | Plugin API stabilization: `API_VERSION = 1` frozen, changes minor-only; additive UI events | Nanda | ✅ done, 2026-11-26, #114 |
| **2.4.4** 🔴 | Developer docs `docs/plugins/`: quick start (Rust + TS), events, rights, publishing, localization | Nanda | ✅ done, #119 |
| **2.4.5** 🔴 | Installer 1.0 for Windows; macOS and Linux with the network layer | Nanda | ✅ done, 2026-11-27, #162 |
| **2.4.6** 🔴 | Security audit of the CA, the proxy and the loader | Nanda | ✅ done, 2026-11-26, #135 |
| **2.4.7** 🔴 | v1.0 release: binaries, `SHA256SUMS`, `docs/CHANGELOG.md`; waits on Phase 2's own open tasks only, not on `docs/phase-2-plugins/` (ruling 2026-12-07) | Nanda | ✅ **released 1.0.0, 2026-12-12** (owner's ruling: 2.4.32 closed, its rest is 2.4.34) |
| **2.4.8** 🔴 | macOS check of the 0.5.1 fixes on a real Mac (was 1.4.10): no "damaged", Discord starts and updates through PhoeCord, clean uninstall | ken | ⛔ closed without the check (owner's ruling, 2026-11-26) |

### Stage 2.5. Checks after the release · after `1.0`

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **2.5.1** 🔴 | Every check, after the release, by everyone together (ruling, 2026-11-29): **TypingIndicator on the channel list (P.80)**, with a second account typing: the avatars and dots show on that channel's row within a second, the dots move, they go on send or after 10 s; nothing for the open channel (also right after switching channels) or for yourself; `includeCurrentChannel`, a muted channel, a blocked user and the three `indicatorMode` values; that they sit clear of the unread count and the hover buttons on text and voice channels; on 0.1.0.2498 the row's ids and element, read from the code only; no extra CPU while nobody types; **the supported Discord build (2.4.22 b)**: on Windows, the Install tab's row with Phoenix 0.1.0.2208 installed (Older, download, cancel and resume, Install now with Discord closed and open, the install at `phoecord launch`), with 0.1.0.2498 (Supported), the loader's log line, and that a renamed `DiscordDevelopment.exe` (later packages) is still found by `discover`; **Phoenix's own restart (hooks::restart, 2026-12-08)**: Ctrl+R on a launched Phoenix comes back with PhoeCord (the access screen stays away, PhoeCord's pages are there, `loader.log` has the `restart:` lines and the new process's `launched with transport`), on both transports, with no console window, and the proxy of the first launch hands over to the new one; **PhoeCord's settings section (2.3.24)**: switching a plugin and a theme from its pages, Restart Discord, backup export and import, package install and removal, lost clicks on root-view blocks; **plugin modals (2.3.12)**: the layer host's render returns an element of four words and the cover paints over the client's own layers (settings, menus), the scrim dims the window, the panel's hits do not reach the scrim (a click in the panel is not outside), a click outside and Escape close the top modal and the plugin hears `modal_closed`, a button reports `modal_action` and closes it (`keep_open` leaves it), a text field takes typing and its text comes back as `modal_field`, a frame is drawn without other input (Escape is seen while the pointer rests), nothing crashes when two modals stack; which push the client's own modals use and its modal flag, if a switch to the client's `Layers` is wanted (`phoecord-recon`, `modal-stack-2026-12-03.md`, the probe); **plugins**: every plugin on Phoenix (in-process and through the proxy) and on today's clients, MessageLogger's bulk delete (2.4.1), the theme engine (2.3.1: the accessor's assumed ABI, which tag is live and whether a direct write is safe, the dump's default colours for `themes/default.toml`, a light/dark switch, a theme switched without a restart, the first pick on an install that had no `theme.toml` at start included (2.3.22)), VolumeBooster in a call (2.3.16), VoiceDownload's menu entry and that its link downloads the file (2.3.16), AlwaysTrust (2.3.20), FixImagesQuality's default mode (2.3.9: chat images come at their original size, large ones capped, no crash, animated images and the viewer still work), the picture URL hook (2.3.8: a banner and a decoration from `[plugins.picture_hook]` show, no crash, and whether the client asks for the banner of a user who has none), USRBG and Decor on that hook (3.2.7: a USRBG banner on a user without Nitro through the stand-in hash `phoecord_usrbg`, `nitroFirst` both ways, a Decor decoration on a message author and in a profile; what the client does with a user who was given the stand-in and then left the USRBG list, before their profile is opened again (the plugin keeps the old override for them); with only one of the two builders found, the other plugin fetches nothing and leaves users alone), the view-render wrap with a surface registered (2.3.10: one call per redraw, the four arguments, no crash), ImageZoom on the client's viewer (2.3.18, 0.1.0.2498, once probe v7 switched `zoom_writable` on: a picture opened after the zoom button was used opens at that zoom with `saveZoomValues`, at fit without; nothing changes with the plugin off; `loader.log` says `image zoom: on the media viewer`), BlurNSFW (2.3.18: server-channel rows keep their message id where the DM rows read did, the row is hidden and comes back on hover, history loaded before the channel list is known), the account panel's quick toggles (2.3.17: where the switches land, that the panel keeps its place, that a click switches the plugin and redraws), the toolbox (2.3.23: where it sits and what it covers, that the window keeps its size, that a click opens it and redraws); the button and its menu card: that the button shows and a click opens the card, and whether the card shows below the one-row title bar, the call timer (2.3.16: where the row lands under the account panel, that it moves every second while you are in a call and goes when the call ends), the live runs of the UI hooks (2.3.15, 2.3.17–2.3.19, 2.3.23 and the rest of 2.3 as they land; the view-render wrap 2.3.10, profiles 2.3.14 with the popout and the full-profile modal, the overlay's toasts 2.3.21, MessageLogger's row 2.3.4: whether the message's text takes the inherited strike-through, whether a deleted message's row redraws at once now that its text no longer changes, the history on hover and the room it keeps, server-channel rows, no crash; PhoeCord's settings page 2.3.3: switches draw, flip and redraw the page, a long list scrolls, the install dialogs; the 0.9.3 settings section on 0.1.0.2498: one click on a card's cog or info icon opens its modal and redraws at once, the modal is centred in sight on a scrolled list (the page is as high as the pane and scrolls by itself, else the pane scrolls it), X, a click outside and Escape close it, Escape does not reopen it with the settings, the plugin cards are of one height two to a row, a plugin of `ui::restart` asks to restart and FakeDeafen does not); **builds**: `phoecord check` on each new Phoenix build and fixing misses within 48 hours (was 2.2.9: ken his signatures, buslan reviews), the typed locators on other builds (2.2.5), the re-run that confirms `gateway_registry` is unique (2.2.6), `phoecord check --no-addresses` by hand until the workflow in `phoecord-recon` runs (2.2.6); **platforms**: real Windows, macOS and Linux machines: Desktop Phoenix on Linux and macOS (2.1.3, 2.1.4), the installers (.deb, .rpm, .dmg; 2.4.5), the 0.5.1 macOS fixes (2.4.8); the macOS checks (the proxy and the CLI on macOS, the `.dmg`, the 0.5.1 macOS fixes, Desktop Phoenix on macOS once a build exists) are ctyzc's (ruling 2026-12-06); UserVoiceShow (P.82), on 0.1.0.2208 and 0.1.0.2498, in-process: the 🔊 on the DM of a friend who joins voice and none on a group DM (on 2498 the DM row's channel id offset `+0x60` was never read live: no icon at all would mean it moved), it shows beside PinDMs' 📌, and the "Voice" section on the popout for a server channel and for a DM call**CallTimer's hover card (P.25, 0.1.0.2498, in-process)**: with `PHOECORD_RE_VOICE_ROW=1`, the `voice row probe` lines' `arg5+0x48` is the row's user id (`r9` is the guild id); in a voice channel, the card shows only while the row is hovered, fits inside the row, its time moves, and someone already there at start has none; **ken's checks (ruling 2026-12-10)**: StreamerModeOnStream's locator (P.73, `locate::streamer_mode`, #502, merged after the v0.10.0 tag; found on 0.1.0.2498 and 0.1.0.2208 only) finds its target on Stable 2.0.101321 (`phoecord sigs`), and live there starting your own stream turns streamer mode on and ending it turns it off; **2.4.30's live check** on Stable and Canary: a build with no signature table starts gate-only, the build picker, side-by-side builds with their own data, the daily build watch | Nanda, ken, buslan, matvee, jinjer | ✅ done, 2026-12-13 |


**2.5.1: checked live so far** (Windows, Stable 2.0.101321, the owner's PC unless named; what is not here was not checked, and 2.5.1 is closed without it; plugins checked later have it in their row in [`docs/phase-2-plugins/`](../phase-2-plugins/README.md)):

| Checked | What was seen | Not checked yet |
|:--|:--|:--|
| CharacterCounter (P.29, #663), 2026-12-12 | 30 s idle, counts follow typing (`héllo 😀`), right-click menus, switching DMs, a voice call, Ctrl+K, a bot DM; no crash | — |
| CallTimer (#665, #670), 2026-12-12 | the time on the "Voice Connected" line in a call, the panel does not move | Luna's two-account case (#665) |
| AlwaysAnimate (P.46, #666, #673), 2026-12-12 | emojis, GIFs, stickers, server icons and avatars move without hovering with the account's animation settings off; Game Mode off | unfocused window, status emojis |
| HideComposerButtons (#671), 2026-12-12 | the gift hidden, FakeDeafen's and SilentMessageToggle's icons stay; the chat bar row on one line, also with a reply bar and multi-line text | — |
| Experiments (#675), 2026-12-12 | the Variant Override list shows every option and scrolls | — |
| QuickMention (P.42, #667, #677), AddAttachments (P.26, #668), NoTypingAnimation (P.40, #669), 2026-12-12 | each works as described | — |
| FakeNitro's HD toggle (#658), ViewIcons on an avatar click, a bot DM, 2026-12-12 | work | — |
| Updater (#657), fast start (#664), 2026-12-12 | the update to 1.0.1 was offered on launch and installed; the window opens in about 1 s instead of 3 | — |
| Server menu submenu on Stable (2.4.33, #631), 2026-12-12 | ken's run: one "PhoeCord" submenu | Canary 2.0.101441 |
| The owner's own plugin set, 2026-12-12 (the owner's word: "works") | AntiRickroll, BetterActivities, BetterSessions, BiggerStreamPreview, BetterYouTubeEmbeds, ClientTheme, Commands, DisableCallIdle, Experiments, ExpressionManager, FakeDeafen, FakeNitro, FakeProfileThemes, FavoriteEmojiFirst, FixCodeblockGap, FixEmbeds, FixImagesQuality, FixSpotifyEmbeds, FollowUser, ForceOwnerCrown, GifProviderSwitcher, GlobalBadges, iLoveSpam, MessageLogger, MoreQuickReactions, MutualGroupDMs, NewGuildSettings, NoBlockedMessages, NoF1, NoOnboardingDelay, NoPendingCount, NoTrack, OnePingPerDM, OverrideForumDefaults, PermissionsViewer, petpet, PinDMs, QuestMaster, RelationshipNotifier, rmcord, ShowConnections, ShowHiddenThings, SilentDelete, SilentMessageToggle, SortFriendRequests, SpotifyShareCommands, UnlockedAvatarZoom, USRBG, ValidReply, ValidUser, VoiceChatUtilities, VoiceDownload, VoiceMessages, VolumeBooster | each plugin's corners (settings, every menu entry) are not listed one by one |
| More of the owner's checks, 2026-12-12 (the owner's word: "works") | DirectFileDownload, TypingTweaks, PlatformIndicators, ReadAllNotificationsButton, SpotifyTweaks, SpotifyControls, QuickReply | — |
| Owner's checks, 2026-12-12/13 (the owner's word) | works: GifNames, UserMessagesPronouns, MessageLatency, ShowTimeoutDuration, ImageZoom, ReverseImageSearch, oneko, WhoReacted, ReplyTimestamp, SendTimestamps, TypingIndicator, UserVoiceShow, ShikiCodeblocks, Unindent, UnsuppressEmbeds, MessageLinkEmbeds, Translate, PreviewMessage, SpoilerMode, MessageClickActions, RevealAllSpoilers, ImplicitRelationships, BetterSearch, FriendInvites, PauseInvitesForever, AlwaysExpandRoles, NoProfileThemes, GifPaste, ClearURLs, SilentTyping, ShowMeYourName, ViewRaw, NoAccidentalCalls, NoMosaic, BetterGifAltText, Decor. Works but its menu entry shows on every message: HideMedia, CopyEmojiMarkdown, PictureInPicture. Not working (being fixed): NoReplyMention, SendAndForget, CopyUserURLs (the entry is there, it does not copy), ImageFilename, MemberCount (the P.81 port), ServerListIndicators ("0 online"). CopyFileContents, ImageLink, JumpToTop, Dearrow, DontRoundMyTimestamps, MusicRichPresence and StreamerModeOnStream also work. ReviewDB does not work. ClientTheme was switched off by the owner (it repaints Discord's Nitro colour theme grey). The chat overlapping the DM list, seen with many plugins on, was not pinned down (NoAnimations or ServerListIndicators; the others are removed); the owner: "хуй его знает" (translated: "who knows"), left open, and ServerListIndicators is being redone in feat/plugin-buttons-as-icons | the not-working ones, after their fixes. Since then: ReviewDB and CopyUserURLs work (owner, 2026-12-15); ImageFilename, NoReplyMention, SendAndForget, MemberCount (Windows) and ServerListIndicators have no second check on record; the menu entries that showed on every message were fixed in 1.0.3 |

Order: 2.1 → 2.2 → 2.3 → 2.4 → 2.5. Stage 2.1 must finish before 2.2 starts (the loading path, proxy reach and binary findings feed every hook). Stages 2.2 and 2.3 can overlap once the first hooks land (2.2.2–2.2.3). Stage 2.4 starts after 2.3.7 (degradation verified).

## Risks

- **Phoenix restricts DLL search.** The sideload plan changes to a launcher; `version.dll` becomes a fallback for clients that allow it. 2.1.2 answers this first.
- **Hook timing: too late from a worker thread.** Hooks must be in before the first registry read. The fallback is synchronous hooking under the loader lock (acceptable cost: bounded scan, ~1 s on a ~500 MB executable). 2.1.7 tests this.
- **Allocator mismatch.** Replacing a body with the wrong allocator corrupts the heap. The safe fallback is a local reply (`Verdict::Reply`) instead of body replacement, at the cost of losing `Verdict::Changed` for responses. 2.2.2 handles this.
- **Build cadence faster than 48 hours.** If Phoenix ships faster than signatures can be updated, the in-process transport is off more often than on. Mitigated by the proxy fallback and by moving locators from AOB to code (more resilient to layout changes).
- **A panic in a hook kills Discord.** Panic guard at every entry; a failed locator disables only its feature; the "degrade to network only" rule (2.3.7) is tested before release.
- **Antivirus flags the injected DLL.** Same as Phase 1: unsigned, `SHA256SUMS`, Defender false-positive submissions.
- **Account bans.** Client modification breaks Discord's Terms. The risk is the same as Phase 1 and is stated in `TERMS.md`.

## Living docs and publications

- [`docs/CHANGELOG.md`](../CHANGELOG.md): an "Unreleased" line in every PR; versions `0.7`–`1.0` at the end of stages.
- [`ARCHITECTURE.md`](../ARCHITECTURE.md): on transport changes, loader changes, UI hook design.
- [`docs/CODE_MAP.md`](../CODE_MAP.md): every new file, config key and env variable.
- [`docs/PLUGINS.md`](../PLUGINS.md): the plugin's "Where" cell for UI parts.
- README: pre-alpha note updated per stage.
- GitHub Releases: one per stage starting at `0.7`.

## How to start

Read [`AGENTS.md`](AGENTS.md), then [`ai/spec.md`](ai/spec.md) and your task in [`ai/plan.md`](ai/plan.md). Branch from a fresh `main`.

## Where things are

| What | Where |
|:--|:--|
| Plugin API | `crates/phoecord-core/src/plugin.rs` |
| Transport boundary (`Engine`) | `crates/phoecord-transport/src/lib.rs` |
| Plugin chain + WASM runtime | `crates/phoecord-plugin-runtime/src/` |
| Built-in plugins | `crates/phoecord-plugins/src/` |
| Proxy transport | `crates/phoecord-proxy/src/` |
| Loader | `crates/phoecord-loader/src/` |
| AOB scanner | `crates/phoecord-loader/src/aob.rs` |
| IPC | `crates/phoecord-loader/src/ipc.rs`, `pipe.rs` |
| Installer | `crates/phoecord-installer/src/` |
| Installer GUI | `crates/phoecord-installer-gui/src/` |
| CLI | `crates/phoecord-cli/src/main.rs` |
| Plugin SDK | `crates/phoecord-plugin-sdk/src/` |
| Signatures | `signatures/` |
| GPUI research | `docs/research/gpui.md` |
| Phoenix research | `docs/research/phoenix-desktop.md` |
| GPUI reference build | `research/gpui-reference/` |
