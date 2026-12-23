# Checks run for task 2.5.1 (batches 1 and 2)

Run 2026-12-06 on the owner's machine: Windows 11, Phoenix 0.1.0.2498 (`.text` sha256 `150b5198…2eec82dadf`), PhoeCord 0.9.1 (CLI built from `main` at `a32930c1`). Nothing was written to the user's Discord account. The 2.5.1 row in `README.md` stays open; each check below is one item taken out of it. "No table" means `main` has no signature table for 2498 yet (PR #311 adds it).

## Client-free checks

### 1. `phoecord check <Discord.exe>` on 0.1.0.2498 (builds) — PARTIAL
Run: `phoecord check %LOCALAPPDATA%\DiscordPhoenix\app\Discord.exe`.
Expected: all signatures found. Saw: `No signature table matches this build`; typed locators 2 of 5; structural locators 16 of 16; exit with `error: the signature check failed`. The failure is the missing table, not a locator regression.

### 2. `phoecord check --no-addresses` on 0.1.0.2498 (builds, 2.2.6) — PASS (for the log format)
Same counts as check 1 (typed 2/5, structural 16/16), no addresses or offsets printed (only found/missed), so the output is safe to paste into a log. Exit code is still the "signature check failed" error because of the missing table.

### 3. Typed locators on 2498 (2.2.5) — PARTIAL
Found: `gateway_registry` (0x0b96b900, masked AOB confirmed by a reference to its event-name seed blob), `colour_builder` (copy 1 at 0x0019b3c7). Missed: `http_send` ("ReqwestTransport::send: not found"), `allocator` ("__rust_alloc: not found"), `settings_page` ("user settings section render: not found"). The first two are covered by the structural locators (`http_send` 0x0041c510, `rust_alloc` 0x00014e00); `settings_page` has no structural fallback, so the settings page stays off on 2498 until the table lands.

### 4. `gateway_registry` is unique (2.2.6) — PASS on 2498
Typed locators follow the "unique or off" rule (`hooks/found.rs`); the registry is reported `found`, so exactly one place matched, and the seed-blob reference confirmed it. Only 2498 was run; 2208 is not installed, so the 2.2.6 claim for 2208 was not repeated.

### 5. `discover` finds a renamed `DiscordDevelopment.exe` (2.4.22 b) — FAIL
Did: a throwaway test (not committed) built a temp folder `DiscordPhoenix\app` holding `DiscordDevelopment.exe` and a `discord-packaging.json` with `"runtime_executable": "DiscordDevelopment.exe"`, then called `phoecord_installer::discover::clients_at(app)`. The real install was not touched.
Expected: 1 client. Saw: 0. Control, same folder with the file named `Discord.exe`: 1.
Cause (not fixed): `discover.rs` `phoenix_at` only looks for the constant `PHOENIX_EXE = "Discord.exe"`. `discord_build.rs` knows the second name (`CLIENTS`, `packaged`), but `discover` does not use it, so a package that renames the executable is invisible to `discover`, to `phoecord launch --channel phoenix` and to the installer's client tiles.

### 6. The loader's build log line on 2498 (2.4.22 b) — PASS for the line, FINDING for the mismatch
`loader.log` (two runs, pids 14880 and 24608): `client build: version 0.1.0.2498 .text sha256 150b5198… (detected in 414 ms)` followed by `unknown client build: no signature table; structural locators only, the UI layer stays off` and `using signature table none (structural locators only)`. So the line exists and is accurate for `main`.
Finding: `launch.log` for the run with pid 24608 says `loader connected: build 0.1.0.2498, hash 150b…, UI layer on (loader 0.9.1)` while `loader.log` of the same pid says the UI layer stays off. The proxy side's "UI layer on" is wrong for this run (the loader used was `D:\PhoeCordTest\loader\version.dll`, a test copy). The Install tab row (Supported / checked build) was not run: the installer GUI is not an installed app that computer use can open.

## Checks that needed the client

Phoenix 0.1.0.2498 was started with the installed `D:\PhoeCordTest\phoecord.exe launch --channel phoenix` (loader `D:\PhoeCordTest\loader\version.dll`, only `no_track` on), used for a few minutes, and closed. Computer-use access to the window was not granted in time, so nothing was checked by eye: the evidence is `loader.log` and the proxy's replies. Nothing was sent, reacted to or changed in the Discord account.

### 7. NoTrack through the proxy — PASS (proxy level; Phoenix's own traffic not seen)
With `no_track` on: `POST /api/v9/science`, `/track`, `/metrics` through `127.0.0.1:18463` (curl with the PhoeCord CA) → 204 each. With `no_track` switched off in `config.toml` (live, no restart): `POST /track` and `/metrics` → 400 from Discord; switched back on: `/track` → 204. So the plugin answers locally and the config change applies live. Not seen: Phoenix's own tracking calls. Neither `launch.log` nor `loader.log` records plugin actions or client traffic, and the client's own log shows no connection through the proxy in this run. ClearURLs and SilentTyping act on messages the user would send or on the typing indicator, which needs a write: needs a write, skipped.

### 8. Theme engine, first pick with no `theme.toml` at start (2.3.22) — PARTIAL
Phoenix started with no `theme.toml` (`theme: no …\theme.toml yet; the client keeps its own colours`). Copied `themes\light.toml` to `theme.toml` while it ran: `theme: "Discord Light" loaded (11 colours, 0 remapped)` 4 s later, no restart, no crash. Not verified: that a colour changed on screen. Note `0 remapped` here and `colour remap: on 1 copy of the colour builder, 0 entries` at start: none of the 11 tokens remapped anything, so the pick may be invisible on 2498 (to be confirmed by eye).

### 9. Theme switched without a restart (2.3.1) — PARTIAL
Replaced `theme.toml` with `themes\high-contrast.toml`: `theme: "High Contrast" loaded (11 colours, 0 remapped)` 4 s later, client still responding. Same limit as check 8 (nothing seen on screen, 0 remapped). `mana_theme` resolved structurally on 2498: `set_global 0x1987d0 … colours 0xbb8 … applied at the next overlay render`. Removing the file gave `theme.toml removed: the client's own colours`. State restored: no `theme.toml` now.

### 10. Launch on 2498 with the installed loader — PASS with a finding
`phoecord launch --channel phoenix` started Phoenix 0.1.0.2498 with the loader; `loader.log`: `network: through the proxy for this launch`, `ipc: reported to the proxy`. Findings: (a) `launch.log` says `UI layer on` where `loader.log` says the UI layer is off (no table): see check 6; (b) the UI-layer hooks log `off (… no signature for this build)`, as expected until PR #311; (c) a `phoecord.exe` built in a worktree finds no `version.dll` next to it and starts the client without the loader (`no loader at …\target\release\version.dll`): only the installed copy under `D:\PhoeCordTest` loads it.

## Four plugins on Phoenix 0.1.0.2498 (2026-12-09, #425)

| Plugin | State |
|:---|:---|
| ForceOwnerCrown | fixed; the crown on the owner's row only was seen live on an earlier build of the branch; final build: live check pending |
| CallTimer | fixed, live check pending: the panel row drew with a made-up time; no real call tried |
| ShowTimeoutDuration | fixed, live check pending: with a made-up timeout the history rows showed the line but overlapped; the wait that fixes it has not been run |
| ValidUser | fixed, live check pending: mentions in embeds and components |

## Plugin checks, 2026-12-09 (0.1.0.2498, proxy transport; commands, FakeDeafen, ShowHiddenThings)

| Plugin | State | Seen |
|---|---|---|
| Commands (`/phoecord`) | server channels PASS; DMs fixed, live check pending | In a server the picker lists the subcommands and `/phoecord plugins` answers. In a DM the client asks only `/users/@me/application-command-index`, which was not patched; patched now, with `contexts` and `integration_types`. |
| ShowHiddenThings | PASS | "Show hidden things" in a channel's menu posted that server's flags as a message only you see. No timed-out member was there to list. |
| FakeDeafen | fixed, live check pending | The channel menu entries show. A button pinned over the account panel reported success and drew nothing, so it moved to the chat bar. A voice call was not joined: the owner's account was in one on another client. Retest of the PR: the chat bar button clicks register but its notification showed a raw string key, and the menu had two entries; both fixed (own strings, one entry labelled by state), to be checked again. Voice, on d9d1eb3c: joined muted, `voice state updated to fake deafen` then the normal one; the client did not deafen itself (PASS). An icon pinned over the account panel (73c7a683) covered the microphone and got no clicks (FAIL); it is now an icon in the chat bar, to be checked. |

## Not run (reason)
- Install tab "Discord build" row with 2498 (2.4.22 b): the installer GUI is not an installed app, computer use cannot open it by name. Next time.
- SilentTyping, ClearURLs: need a write (typing indicator, sent message): needs a write, skipped.
- All UI-hook checks: the UI layer is off on 2498 until PR #311.
- MessageClickActions (2.4.18, live-only, not run): a double click on your message opens the editor and on another's sets the pending reply (does the reply ping: the client default); a row's state holds the pane's handle, else the first right-click on a message supplies it; the `app` pointer the click listener gets is the one the handler wants; the click event's layout on 0.1.0.2498; Manage Messages shows delete of others' messages in a server where the user is a moderator.

## Bugs found (not fixed)
1. `discover` does not find a renamed `DiscordDevelopment.exe` (check 5): `discover.rs` `phoenix_at` only knows `Discord.exe`.
2. `launch.log` reports `UI layer on` while the loader runs with the UI layer off on a build with no table (checks 6, 10).
3. A worktree-built `phoecord.exe` starts Phoenix without the loader (check 10c): expected by design, but the message is the only hint.
4. Theme `light` and `high-contrast` remap 0 colours on 2498 (checks 8, 9): to be looked at by eye.

# Batch 2 (2026-12-10)

Run 2026-12-10 on a Windows machine with a Russian UI (`ru-RU`): Phoenix 0.1.0.2498, PhoeCord 0.9.7 built from `main` with #428 (2.4.28, 2.4.29), proxy transport, `loader.log` says `using signature table 0.1.0.2498`. Nothing was written to the user's Discord account.

### 11. Gateway observer on the proxy transport (2.4.28) — PASS
`gateway observer: read-only gateway inflate hook installed; the loader's plugins see dispatches, the proxy keeps the wire`. A `config.toml` broken mid-run logs `...: TOML parse error ...; keeping the settings in force`; fixed, `config.toml changed, N plugin(s) on (...)` within about 20 s, no restart. With PlatformIndicators, CallTimer, TypingIndicator and ShowMeYourName on, after Ctrl+R: platform icons, the call timer, the typing line and the real names show; nothing doubled. Not done: the media probe's `messages-with-media-known`.

### 12. Taskbar pin of a running Phoenix (2.4.29) — PASS
`taskbar: pins of this window start through <phoecord.exe>`; a pin made from that window starts Phoenix with the loader and no access screen. A pin made earlier, or from a window running an older loader, starts plain `Discord.exe`. Phoenix started from Discord's own shortcut loads the system `version.dll` and writes nothing to `loader.log`, so `taskbar: off` and `restart: off` are not logged there.

### 13. UI hooks with the 2498 table (PR #311) — PASS, one part open
`settings page: hooked` and `PhoeCord's page drawn` (the page opens, a theme picked there applies); `member rows: platform indicators on`, `chat bar: on (plugin buttons)`, `typing rows: TypingIndicator on`, `call timer: hover card on`. Still open: `view wrap: without the avatar and the text fields (layouts of 2498 not adapted yet, 2.5.1)`. This replaces "All UI-hook checks" under "Not run"; checks 1, 2, 3, 6 and 10 ran before the table and are to be run again.

### 14. ClientTheme after a reopen and a restart (2.3.22) — PASS for the log, colours not checked by eye
A theme picked in PhoeCord's page stays after the settings close and after Ctrl+R (`theme: installed: N colours themed` again after the restart). `colour remap: on 1 copy of the colour builder, 0 entries` is still logged with High Contrast, so bug 4 stays open until the colours are checked on screen.

### 15. Checks 1, 2, 3, 6 and 10 again, with the 2498 table — PASS
PhoeCord 0.9.7 built from `main` at `79fbb912`, the fresh loader copied over `version.dll`.
- 1. `phoecord check %LOCALAPPDATA%\DiscordPhoenix\app\Discord.exe`: signature table 0.1.0.2498, 80 of 80 found; typed locators 3 of 5; structural 16 of 16; exit 0 (batch 1: no table, exit error).
- 2. With `--no-addresses`: the same counts, no addresses or offsets printed, exit 0.
- 3. Typed locators: `settings_page` is now found; `gateway_registry` and `colour_builder` as before; `http_send` and `allocator` are still not found as typed locators and stay covered by the structural `http_send` and `rust_alloc`.
- 6. `loader.log`: `client build: version 0.1.0.2498 .text sha256 150b5198… (detected in 430 ms)`, `using signature table 0.1.0.2498`; `launch.log`, same pid: `loader connected: build 0.1.0.2498, hash 150b5198…, UI layer on (loader 0.9.7, ...)`. Both say the UI layer is on: bug 2 does not reproduce with the table.
- 10. `launched with transport proxy`, `network: through the proxy for this launch`, `ipc: reported to the proxy (attempt 1)`, loader 0.9.7. UI hooks still off: `view wrap: without the avatar and the text fields (layouts of build 0.1.0.2498 not adapted yet (2.5.1))`, and, from one missing locator `element_image_into_any` (no signature for 2498): `background: off (...)` and `typing rows: no avatars (...)`.

## Member-list clicks on 0.1.0.2498 (2026-12-09) — the client's own

A left or right click on a member-list row does nothing; clicks on message authors and DM rows work. Same with ForceOwnerCrown off, with `PHOECORD_SKIP` naming every part, and with `--gate-only` (the access gate is the only hook), so it is not PhoeCord's. Known issue in RUNBOOK 2a. Phoenix without the loader cannot be tried: the access screen blocks it.

## Found in batch 2
5. `phoecord setup --channel phoenix --loader` reports `no app-x.y.z build` for Phoenix's flat layout, although Phoenix gets its loader injected by `phoecord launch` (#434).
6. `settings_page`'s modal test read English text while the page follows the system language, so `check.ps1` failed on a Russian UI (#431).
7. `element_image_into_any` has no signature for 0.1.0.2498, so the chat background and the avatars in the typing rows stay off (check 15).

Bug 2 is closed by check 15 (it came from the missing table). Still not run: check 7 and the checks that need a write (SilentTyping, ClearURLs, MessageClickActions); the Install tab; bugs 1–3 as written.

## Owner's live run of the enabled plugins, 2026-12-09 (0.1.0.2498, proxy transport): menu plugins

| Plugin | Seen | Cause | State as of 2026-12-09 |
|:---|:---|:---|:---|
| PermissionsViewer | "Channel Permissions" did nothing; no "View Permissions" | `loader.log` shows the click reached the plugin; the proxy had no window to open (`Host::open_modal` refused) | Windows relayed to the loader (#425), entries renamed; fixed, live check pending |
| VoiceChatUtilities | No entry in the voice channel menu | No menu entry existed | "Voice Tools" added; fixed, live check pending |
| CopyEmojiMarkdown | The entry copied nothing | `phoecord.exe` set no clipboard writer, link opener or downloader for the plugins it runs | Set by `shell::register_outside`; fixed, live check pending |
| rmcord | No button | The title bar button was never ported | "Delete My Messages" in the channel menu, with a confirmation; fixed, live check pending |

A first recheck on 2026-12-09 at 22:06 saw "View Permissions", "Voice Tools" and "Delete My Messages" in a text channel's menu and the click reach the plugin; no window was drawn, because the loader did not register its modal surface behind a proxy (fixed in #425 afterwards). Not rechecked since.

## Live checks pending: settings UI (2026-12-09, PR #433)

Fixed in code and unit-tested; the two new signatures resolve on 0.1.0.2498 with `phoecord check`. Nothing below was seen on screen.

| Item | Status |
|---|---|
| 1. No painted box behind a settings modal | fixed, live check pending |
| 2. A tall modal fits the window, its body scrolls under the header | fixed, live check pending |
| 3. Text settings are a plain field holding the value, with `(empty)` or the mask as placeholder | fixed, live check pending |
| 4. Choice settings read as words, translated | fixed, live check pending |
| 5. Filter dropdown, favourite stars | fixed, live check pending |
| 6. Modal and filter list animations, hover | fixed, live check pending |
| 7. Restart card instead of a modal, the page does not move; Filter by Tags | fixed, live check pending |

## Owner's live findings, 2026-12-09: lists and voice (0.1.0.2498, proxy transport)

| Plugin | Cause | State |
|:---|:---|:---|
| PinDMs | no `dm_list_ids` signature for 2498; the user menu gives no channel id and its anchor is added by another function; the pins reached the loader only at start; the 📌 read a moved offset | DM order and live re-pin **passed**; "Pin DM" in the menu and the 📌 fixed, **live check pending** |
| BetterFolders | the rail hook has no signature on 2498, and `READY` held no folders (Phoenix tells the gateway which settings it has cached) | fixed (the proxy resets that version in `IDENTIFY`), **passed** live |
| UserVoiceShow | did not show on 2498 | archived (owner), see #448 |
| DisableCallIdle | not found: both patches apply and cover the only client timers (disassembly) | **not checked live**: needs 4 minutes alone in a DM call and a server AFK timeout |

## Rail and chat bar, 2026-12-09 (0.1.0.2498, `phoecord launch`)

The owner found these broken in a live test.

| Plugin | Cause | State |
|:---|:---|:---|
| ReadAllNotificationsButton | full-width text button stretched over the rail; a failed ask over the loader pipe returned no buttons, so it blinked | round button seen; name on hover pending |
| BetterSessions | no modal host on the proxy transport; the rail was not wrapped for this plugin alone | now a settings page, live check pending |
| Experiments | the same | settings page seen working |
| SilentMessageToggle | text pill; its state lives in the proxy and did not reach the loader | bell toggling seen; new position and tooltip pending |
| HideComposerButtons `gift` | no fault found in the patch; a change applies after a restart | seen: no gift button in a DM |

## Owner's live run, 2026-12-09: profile and server plugins (0.1.0.2498, proxy transport)

| Plugin | Found | Cause | Fix | Checked live after the fix |
|---|---|---|---|---|
| ShowConnections | no icons on profiles | the loader had no profile data on the proxy transport; no image element on this build | `profile.get` from the loader; named buttons | passed (2026-12-10: an opaque panel under the popout card and at the bottom of the DM side panel; clicks on the accounts not tried) |
| GlobalBadges | no badges on profiles | as above, and the client cannot draw another host's badge picture | badge names on the profile | the list loads (6363 users); no profile with badges seen yet, live check pending |
| ViewIcons | nothing visible | the proxy's plugins had no window and no link opener | window with the link and "Open in Browser" | passed |
| ServerInfo | nothing visible | the proxy's plugins had no window | the proxy's window relay; the owner's name also from their profile ("Server Owner: Loading…" stayed) | passed except the owner's name, live check pending |

## Release 0.9.8: what passed live (2026-12-10, 0.1.0.2498, proxy transport)

This supersedes the "live check pending" state of the rows above for the items listed; rows not named here keep theirs.

- Settings: a modal closes by X, Escape or a click outside; the Vencord filters; the Restart card; Manage plugin UI elements; Experiments and Sessions as settings pages; one round Read All button.
- Plugins: ForceOwnerCrown, CallTimer (panel and hover), PinDMs, BetterFolders, PermissionsViewer (member menu included), VoiceChatUtilities, CopyEmojiMarkdown, rmcord, ShowConnections (card), ServerInfo, ViewIcons, FakeDeafen (icon), SilentMessageToggle (icon), `/phoecord` in DMs, BlurNSFW pictures (P.15), MutualGroupDMs (P.2).
- Still open: DisableCallIdle (4 minutes alone in a DM call, `disable_call_idle: the dmCall timer ran` in `loader.log`); member-list rows are dead on 0.1.0.2498 itself (RUNBOOK 2a).
