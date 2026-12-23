# Phase 3. After v1.0: plan for people

The work plan after the v1.0 release, written 04.12.2026 at Nanda's request. Goal: PDSTheme's full functionality inside PhoeCord's setup, credited in the program and on the site; then the `1.x` plugins until Vencord parity (stage 3.2).

> This is the plan for people. The spec, the step-by-step tasks and the ledger are in [`ai/`](ai/). If this file and [`ai/spec.md`](ai/spec.md) disagree, the spec wins.

## Status

23.12.2026, release 1.5.1: **20 tasks: 13 closed, 6 moved to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md) (3.2.1–3.2.6, ruling 2026-12-07), 1 deferred (3.4.6). Nothing is open.**

- **Stage 3.1 (PDSTheme in the setup):** closed; the themes tab (3.1.2) and saving as a PhoeCord theme (3.1.3) shipped with v1.0. Since 1.2.0 the tab also lists PhoeCord's own themes with Apply, Open in the editor and Delete (#908), and "Save to PhoeCord" opens no CSS save dialog (#888). Blur cannot be drawn on Phoenix (3.1.4).
- **Stage 3.2 (the `1.x` plugins):** their tasks are P.26–P.79 of `docs/phase-2-plugins/`; only 3.2.7 (USRBG, Decor) was done here.
- **Stage 3.3 (the site):** closed.
- **Stage 3.4 (Linux):** in 1.0.0, proxy-only (2026-12-12). The in-process transport on Linux, 3.4.6, is deferred (owner, 2026-12-12). The Linux locators that new builds miss are Phase 2's [2.4.34](../phase-2/README.md) (ken).
- **macOS** has no stage here: P.89, P.92 and P.93 of `docs/phase-2-plugins/`, all closed.
- **Themes made since** (built in: Midnight, Catppuccin, ClearVision, system24, Cyberpunk, Modern Glass) have no task here; see [`docs/plugins/themes.md`](../plugins/themes.md) and [`docs/element-rules.md`](../element-rules.md).

The status text up to 2026-12-19 is in [the archive](../re/notes/plan-status-2026-12-19.md).

## What we get

- **A user** opens the setup's themes tab and builds a theme the way PDSTheme does it: six editors, a live Discord preview, presets, a palette randomizer, projects saved and opened as `.pds.json`, a background image and custom CSS. The result is saved as a PhoeCord theme and applied to Electron clients as CSS and to Phoenix through the theme engine.
- **PDSTheme's author** is credited in the setup, on the site and in the licence notices.

## Decisions

- PDSTheme ([github.com/PrikolProvider/PDSTheme](https://github.com/PrikolProvider/PDSTheme), MIT) goes into the setup after the release, credited in the program and on the site (ruling, 2026-11-28, Phase 2 ledger).
- It is Phase 3, task 3.1; ken owns the UI and the RE, Nanda everything else (ruling, 2026-12-04); 3.1.3 moved to ken (ruling, 2026-12-04); 3.1.1 moved to ken (ruling, 2026-12-04); the themes tab (3.1.2) and saving as a PhoeCord theme (3.1.3) ship with v1.0 (ruling, 2026-12-04).
- It is a port to Rust and egui, not a bundled Python + Qt app.
- Phoenix has no CSS: a theme's values map onto the 2.3.1 token palette; what has no token (blur, background image, custom CSS) is Electron only until 3.1.4 lets Phoenix draw it.

Decisions from Phases 1 and 2 carry forward (GPL-3.0-or-later; every developer does the RE for his own tasks; one task per PR, the whole task; rebase-merge, every commit kept).

**Not doing in Phase 3:** bundling Python, PySide6 or Qt.

## Open questions

1. ~~**UI sounds.**~~ Answered 2026-12-04 (ruling): they come under PDSTheme's MIT licence and ship with the themes tab (3.1.5, 3.1.2).
2. **Phoenix coverage.** Which of blur, background image and custom CSS can Phoenix draw at all? (3.1.4: colours outside the palette and the background picture can, run live on 0.1.0.2208; blur cannot, see the ledger)

## Who does what

| | Nanda | ken | ctyzc |
|:---|:---|:---|:---|
| Area | credits and licences | the theme core in Rust (3.1.1, ruling 2026-12-04); the UI and the RE: the themes tab, editors and live preview; saving as a PhoeCord theme and the Phoenix token mapping (3.1.3, ruling 2026-12-04); his own RE in his own Ghidra | USRBG and Decor on the picture URL hook (3.2.7), the site's plugin pages and filters (3.3.1), the site's redesign (3.3.2) and 2.5.1's macOS checks (rulings 2026-12-06); his own RE and `phoecord-recon` since 2026-12-07 |
| Tasks | 3.1.5 | 3.1.1, 3.1.2, 3.1.3, 3.1.4 | 3.2.7, 3.3.1, 3.3.2 |

**A PR delivers a whole task**: one PR per task that meets the task's "done when". Nanda merges with **Rebase and merge** after green CI; every PR keeps all its commits.

## Tasks

Details, files and "done when" in [`ai/plan.md`](ai/plan.md). **This table is the only place task status is tracked**; `ROADMAP.md` and `ai/plan.md` carry no checkboxes.

### Stage 3.1. PDSTheme in the setup

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **3.1.1** | Theme core in Rust: PDSTheme's CSS generator (`pds/cssgen.py`), the 8 presets, the palette randomizer, `.pds.json` projects read and written, the background image embedded in the CSS | ken | ✅ merged (PR #282, 04.12.2026): `crates/phoecord-installer-gui/src/pds/`; the CSS of the 8 presets and 6 `.pds.json` fixtures matches PDSTheme's byte for byte (expected files written by PDSTheme's own Python, `scripts/pds_fixtures.py`); files PDSTheme saved open, save back unchanged and give the same CSS; unknown fields kept |
| **3.1.2** | The setup's themes tab: the six editors (general, typography, colours, background, shapes, effects), the live Discord preview, presets and randomizer buttons, open and save `.pds.json`, custom CSS on top, CSS export | ken | ✅ **closed (2026-12-05, #283, code done; the live run is 2.5.1)**, for v1.0 (ruling 2026-12-04): a Themes tab in the setup (`src/tabs/themes.rs`, `src/tabs/theme_preview.rs`); every PDSTheme editor control has a counterpart, the preview is painted from the theme core's `derive` and follows every change (wallpaper with its blur, brightness and fit, glass, bubbles, button, avatar and scrollbar styles, hover speed and glow); open / save `.pds.json`, export and copy CSS; WebP and BMP wallpapers decode, an unreadable file is told apart from a missing one; PDSTheme's UI sounds on its events and volumes, muted from Settings (`src/sound.rs`); the project is kept between starts; strings in English and Russian |
| **3.1.3** | Saving as a PhoeCord theme: CSS for Electron clients (the `phoecord theme` path), the values mapped onto the 2.3.1 token palette for Phoenix, what has no token reported as Electron only | ken | ✅ **closed (2026-12-06, #315, code done; the live run is 2.5.1)**, for v1.0 (ruling 2026-12-04): a "Save to PhoeCord" button in the themes tab's General editor writes `theme.toml` straight into PhoeCord's own themes folder (`ui::themes::save_new`, made `pub`) and asks where to save the matching CSS; `chat`/`sidebar`/`rail`, `accent` and `textColor`/`mutedColor` map onto `background-base-low/lower/lowest`, `background-brand` + `text-link`, and `text-default`/`text-muted` (the same 7 tokens the Vencord importer, 2.3.2, uses); a background picture's blur and brightness are baked into its own pixels first (Phoenix's `[background]`, 3.1.4, cannot filter at render time); fonts, shape, scrollbars, animation, custom CSS and a solid/gradient background are listed as Electron only |
| **3.1.4** | Phoenix RE for what has no token: blur, background image, custom colours outside the palette; hooks or a "cannot" answer per item | ken | ✅ **closed (2026-12-05, #287, done before v1.0, which is allowed; blur cannot)**: colours outside the palette (`[remap]`, a detour on the 3 copies of the colour builder, each in its own colour layout, `locators/colour.rs`) and the background picture (`[background]`, loopback server + image behind `DiscordApp`'s content) run live on 0.1.0.2208 (the picture shows once `#121214` and `#1a1a1e` are remapped to transparent); blur answered "cannot" (ledger); the setup's side (the picture saved with blur and brightness, the Electron-only list) is a follow-up after 3.1.3 |
| **3.1.5** | Credits and licences: PDSTheme's MIT notice in `NOTICE` and `LICENSES/`, a line in the setup's Credits section, a `THANKS` entry on the site (en + ru); the UI sounds' licence settled before any ship | Nanda | ✅ **closed (2026-12-04)**: notice and credits shipped in 0.9.0 (`NOTICE`, `LICENSES/MIT-pdstheme.txt`, the setup's Credits line, the site's thanks, en + ru); the UI sounds come under PDSTheme's MIT licence (its README carves out only the font), copied byte for byte to `crates/phoecord-installer-gui/assets/sounds/pdstheme/` and named in the notice; the themes tab (3.1.2) plays them |

Order: 3.1.1 → 3.1.2 and 3.1.3 (in parallel) → 3.1.5. 3.1.2 and 3.1.3 land before v1.0 (2.4.7 waits on them); 3.1.4 can start any time after v1.0; 3.1.3 lists as Electron only whatever 3.1.4 has not landed.

### Stage 3.2. The plugins after v1.0 (`1.x`)

The 59 plugins marked `1.x` in [`docs/PLUGINS.md`](../PLUGINS.md), until Vencord parity (added 2026-12-04; they had no task before). Grouped by the part of the client they draw on, as Phase 2's 2.3.x tasks are. All of them moved on 2026-12-07; owners and status are in [`docs/phase-2-plugins/`](../phase-2-plugins/README.md). What that table does not list was ported in Phase 2's 2.4.27.

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **3.2.1** | Chat input and messages: AddAttachments, BetterGifPicker, BetterUploadButton, CharacterCounter, CopyEmojiMarkdown, CopyFileContents, DontRoundMyTimestamps, GifPaste, GreetStickerPicker, IrcColors, MentionAvatars, NoMaskedUrlPaste, NoMiddleClickPaste, NoServerEmojis, NoTypingAnimation, PreviewMessage, QuickMention, RevealAllSpoilers, StickerPaste, SuperReactionTweaks | — | ➡️ **moved (2026-12-07)** to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md), P.26–P.45; the ported ones are Phase 2's 2.4.27, AlwaysExpandRoles (#333) and DisableCallIdle (#334) are done |
| **3.2.2** | Media, embeds and links: AlwaysAnimate, BetterGifAltText, BetterYouTubeEmbeds, DirectFileDownload, FixSpotifyEmbeds, HideMedia, ImageFilename, ImageLink, OpenInApp (removed 2026-12-13), ReplaceGoogleSearch, UnlockedAvatarZoom | — | ➡️ **moved (2026-12-07)** to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md), P.46–P.56; the ported ones are Phase 2's 2.4.27, AlwaysExpandRoles (#333) and DisableCallIdle (#334) are done |
| **3.2.3** | Servers, channels, members and friends: RoleColorEverywhere (from 2.3.13, ruling 2026-12-04), AlwaysExpandRoles, BetterRoleDot, ColorSighted, JumpToTop, KeepCurrentChannel, MutedServersActivityBadge, NoOnboardingDelay, NoPendingCount, NoSystemBadge, OnePingPerDM, PermissionFreeWill, PlainFolderIcon, ServerListIndicators, SortFriendRequests | — | ➡️ **moved (2026-12-07)** to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md), P.57–P.68; the ported ones are Phase 2's 2.4.27, AlwaysExpandRoles (#333) and DisableCallIdle (#334) are done |
| **3.2.4** | Account, profiles and activities: AccountPanelServerProfile, BetterActivities | — | ➡️ **moved (2026-12-07)** to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md), P.69–P.70; the ported ones are Phase 2's 2.4.27, AlwaysExpandRoles (#333) and DisableCallIdle (#334) are done |
| **3.2.5** | Voice, calls and sounds: DisableCallIdle, NotificationVolume (removed 2026-12-13, to come back as P.103, 2026-12-18), SecretRingToneEnabler, SoundboardToVoice, StreamerModeOnStream, VoiceChatDoubleClick | — | ➡️ **moved (2026-12-07)** to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md), P.71–P.74; the ported ones are Phase 2's 2.4.27, AlwaysExpandRoles (#333) and DisableCallIdle (#334) are done |
| **3.2.6** | Search, settings and the rest: BetterSearch, BetterSettings, FullSearchContext, LoadingQuotes, NoF1, oneko | — | ➡️ **moved (2026-12-07)** to [`docs/phase-2-plugins/`](../phase-2-plugins/README.md), P.75–P.79; the ported ones are Phase 2's 2.4.27, AlwaysExpandRoles (#333) and DisableCallIdle (#334) are done |
| **3.2.7** | Community pictures: USRBG (banners) and Decor (avatar decorations), served through 2.3.8's picture URL hook; no RE, no `phoecord-recon` (ruling 2026-12-06) | ctyzc | ✅ **closed** (merged 2026-12-07, [#323](https://github.com/Nanda070/phoecord/pull/323), the owner's review addressed; shipped in 0.9.2; the live run is 2.5.1): `usrbg` and `decor` in `crates/phoecord-plugins/src/`, off by default, Vencord's names and `nitroFirst`; USRBG's list (every 6 h) and Decor's per-user answers (batches of 100, 4 h cooldown, back-off after failures) fetched through `Host::fetch_with`, only while the hook's detour for that kind is in (the loader marks banner and decoration hooked separately), so a proxy launch or a build missing a builder sends nothing to third parties; each plugin changes only the overrides it set itself (`[plugins.picture_hook]` entries untouched, and that table is read only while enabled) and gives users a stand-in banner hash or Decor's `avatar_decoration_data`; a user left with the stand-in keeps their override until their profile is opened again; strings in English and Russian; tests on stand-ins |

### Stage 3.3. The site

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **3.3.1** | The site's plugin catalogue: a page per plugin and filters by release and type (ruling 2026-12-06) | ctyzc | ✅ **merged (2026-12-06, #320)**: `/plugins/<name>` and `/ru/plugins/<name>` for each of the 198 rows of `docs/PLUGINS.md` (`getStaticPaths`): name, description, type, release, status and the "Where" note, and the settings table where `crates/phoecord-plugins/src/settings.rs` lists the plugin (labels from its `.ftl`, en and ru); the catalogue filters by status, release and type together with the search, kept in the URL query; the "Other desktop plugins" section and ✅ rows are now read too; `npm test` and `npm run build` pass |
| **3.3.2** | The site's full redesign: a new look, colour palette and fonts, motion, a proper mobile version; three steps, each approved by ken: references (5–10 very beautiful, easy-to-use sites), then samples (spec, palette, fonts, mock-ups, motion), then code (rulings 2026-12-06, 2026-12-07); ken advises and approves | ctyzc | ✅ **closed (2026-12-09)**: step 1 approved by ken (2026-12-07, direction A: dark, technical, a live proxy diagram); step 2 (spec, palette, fonts, mock-ups, motion) merged (#398, after ken's review); step 3, the site in code, approved by the owner and ken and merged (#402, 2026-12-09) |

### Stage 3.4. Discord Phoenix on Linux

PhoeCord's on-screen layer on Linux (owner's ruling, 2026-12-11). Phoenix exists on Linux: a community tester (tymon3310, Arch, the official `discord` package) runs **Stable 2.0.101321**, the same build as on Windows: `~/.config/discord/phoenix-2.0.101321/` (also `discordptb`, `discordcanary`, `discorddevelopment`), a 58-byte `Discord` shell script running `bin/discord-phoenix` (ELF x86-64 PIE, dynamically linked, stripped, 397 MB; glibc, libstdc++, X11/xcb and xkbcommon, no OpenSSL), `discord-packaging.json` with `"platform": "linux"`. The network layer worked there from the start; the on-screen layer is in 1.0.0 (3.4.3–3.4.5), through the proxy.

| Task | What | Who | Status |
|:--|:--|:--|:--|
| **3.4.1** | Recon: the Linux Phoenix's manifest and download (`discord_build` for `platform = linux`), install paths and channels, the launcher script and `.desktop` file, early access on Linux, whether it honours `HTTPS_PROXY` and which CA store it trusts (rustls: native certs or bundled roots), X11 vs Wayland | Nanda070/Claude (tymon3310 tests) | ✅ **merged (#559, 2026-12-11)**: [`docs/research/phoenix-linux.md`](../research/phoenix-linux.md): the manifest serves Stable/PTB/Canary/Development for `platform=linux`, `arch=x64` only; the same `.distro` format (no links); `~/.config/discord/phoenix-<version>/` and data in `~/.config/discord/phoenix/`; needs `libxkbcommon-x11`; rustls with the system CA store (`SSL_CERT_FILE`); the proxy was checked in the VM run of 3.4.3; `phoecord phoenix install` on Linux is 3.4.5's (`platform` in `discord_build`) |
| **3.4.2** | `phoecord-sigs` reads ELF: sections, `.text`, `.rodata`, relocations; the structural locators run on the Linux binary (`phoecord sigs <ELF>`), the SysV x86-64 calling convention where a locator reads argument registers | Nanda070/Claude | ✅ **merged (#559, 2026-12-11)**: `phoecord sigs` on Linux Stable 2.0.101321 finds 107 of 111 locators and 53 of 70 table names, every core target (`Targets::core_found`); Windows unchanged (111/111, 65/70); misses listed in the research note |
| **3.4.3** | The loader as a shared object started with `LD_PRELOAD` by `phoecord launch`: its constructor, the hook engine on Linux (inline hooks with `mprotect`), the log, the IPC with the proxy, the in-process or proxy transport | Claude (Nanda's session) | ✅ **merged (#561, 2026-12-11; VM-tested on Arch: LD_PRELOAD, proxy, sign-in)**: `.init_array` constructor (only in `discord-phoenix`, not its crash handler), worker, `loader.log` in the data folder, the hook engine on Linux (own detour: iced block encoder, page within 2 GB; threads parked by a signal), `/proc/self/maps` + ELF headers, Unix-socket IPC (the proxy listens on Unix too), structural locators on the ELF cached per build (warmed by `launch`), `launch` preloads the `.so` (proxy by default, `ALL_PROXY` too); nothing patched yet: the detours need System V entries (3.4.4); live on Arch, Stable 2.0.101321 (2026-12-11): preloaded, build read, "loader connected" in the proxy, sign-in through the proxy |
| **3.4.4** | The core hooks on Linux: gateway, settings section and pages, menus, profiles, theme; then the on-screen plugins, as on Windows | Claude (Nanda's session) | ✅ **merged (#566, 2026-12-12; VM-tested on Arch, Stable 2.0.101321, proxy transport)**: gateway observer, overlay and toasts, theme with live reload, settings section and pages, context menus (message, user incl. the friends list, channel, server submenu), profile sections in the card, plugin windows, the 2.4.23 client patches (incl. AlwaysExpandRoles' wider patch), avatar and banner hooks, the plugins' surfaces in the chat, lists and window, account panel and toolbox; shipped in 1.0.0; not on Linux: CharacterCounter's reader (Windows only), streamer mode's automatic switch and the owner crown (not planned, ruling 2026-12-12), and the in-process transport with the early hooks (the follow-up 3.4.6; a proxy-only Linux release is fine, 2026-12-12) |
| **3.4.5** | Installer and app: discover the Linux Phoenix, a "Discord Phoenix (PhoeCord)" `.desktop` entry, the app's tile, the `.deb`/`.rpm`/tarball ship the loader | Claude (Nanda's session) | ✅ **merged (#560, 2026-12-11; VM-tested on Arch: setup, .desktop, systemd proxy)**: discovery of `~/.config/discord*/phoenix-*/bin/discord-phoenix` (+ Flatpak config), `discord_build` platform parameter (`win`/`linux`/`osx`), `phoecord phoenix install` and the install card on Linux (own install in `~/.local/share/phoecord-phoenix/app`), `.desktop` entries logged for `uninstall`, `loader::default_source` for `libphoecord_loader.so`, packages ship it; run on users' Linux PCs since (#906, #1134) |
| **3.4.6** | The in-process transport on Linux: the network detours with System V entries, so `auto` can pick the in-process transport and the early hooks work there; the proxy stays as the fallback. Linux only: Windows is untouched | Claude (Nanda's session) | ⏸️ deferred (owner, 2026-12-12): the proxy already carries the UI layer and the plugins on Linux, and Windows Stable runs on the proxy too (its REST answers are streamed); not started |

## Risks

- **A port, not a copy.** About 1,500 lines of CSS generator plus QML editors are rewritten; the output must match PDSTheme's for the same project, or `.pds.json` files from PDSTheme will look different.
- **Vencord CSS drift.** PDSTheme targets Vencord / Vesktop class names; Discord changes them, and the CSS breaks on Electron clients.
- **Phoenix has no CSS.** Some of a theme may never reach Phoenix; the user must see which parts are Electron only.
- **Licences.** PDSTheme is MIT, compatible with GPL-3.0-or-later with its notice kept; its UI sounds come under the same MIT licence (its README carves out only the font; ruling 2026-12-04), kept in `crates/phoecord-installer-gui/assets/sounds/pdstheme/`; its JetBrains Mono Nerd Font is OFL-1.1 (the setup already has its own font).

## Living docs and publications

- [`docs/CHANGELOG.md`](../CHANGELOG.md): an "Unreleased" line in every PR.
- [`docs/CODE_MAP.md`](../CODE_MAP.md): every new file, config key and env variable.
- [`ARCHITECTURE.md`](../ARCHITECTURE.md): if the theme format or the theme engine changes.
- `NOTICE`, `LICENSES/`, `site/src/lib/credits.ts`: 3.1.5.

## How to start

Read [`AGENTS.md`](AGENTS.md), then [`ai/spec.md`](ai/spec.md) and your task in [`ai/plan.md`](ai/plan.md). Branch from a fresh `main`.

## Where things are

| What | Where |
|:--|:--|
| Installer GUI (the setup) | `crates/phoecord-installer-gui/src/` |
| Setup tabs | `crates/phoecord-installer-gui/src/tabs/` |
| Setup Credits section | `crates/phoecord-installer-gui/src/tabs/settings.rs` |
| Theme engine (Phoenix) | `crates/phoecord-loader/src/theme/` |
| Theme tokens | `crates/phoecord-loader/src/theme/tokens.rs` |
| Built-in themes | `themes/` |
| Site credits | `site/src/lib/credits.ts` |
| Upstream | [github.com/PrikolProvider/PDSTheme](https://github.com/PrikolProvider/PDSTheme) |
