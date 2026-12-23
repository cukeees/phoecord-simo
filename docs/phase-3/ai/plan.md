# Phase 3: implementation plan

**Goal:** PDSTheme's full functionality inside PhoeCord's setup, credited in the program and on the site.
**Spec:** [`spec.md`](spec.md) · **Ledger:** [`ledger.md`](ledger.md) · **For people:** [`../README.md`](../README.md)

Tasks are grouped by stage. Each has files, steps and "done when". Statuses and owners are in the "Tasks" table of [`README.md`](../README.md), the only place status is tracked. Every task PR also does the living-docs steps from `docs/AGENTS.md`; they are not repeated below.

## Areas

| Area | Owner | Files |
|:---|:---|:---|
| UI: the themes tab, editors, preview | **ken** | `crates/phoecord-installer-gui/src/tabs/` |
| RE: Phoenix drawing what has no token | **ken** | `crates/phoecord-loader/src/hooks/`, `crates/phoecord-loader/src/locators/`, `signatures/` |
| Theme core | **ken** | `crates/phoecord-installer-gui/src/pds/` (theme core module) |
| Saving as a PhoeCord theme, token mapping | **ken** | `crates/phoecord-loader/src/theme/` |
| Credits and licences | **Nanda** | `NOTICE`, `LICENSES/`, `crates/phoecord-installer-gui/src/tabs/settings.rs`, `site/src/lib/credits.ts` |

## Stage 3.1. PDSTheme in the setup

### 3.1.1. Theme core in Rust (ken)

**Files:** a new theme core module in `crates/phoecord-installer-gui/src/` (a crate of its own if the CLI needs it)

- A project model matching PDSTheme's `.pds.json`; read and write it, unknown fields kept.
- Port `pds/cssgen.py` to Rust: the same CSS for the same project.
- Port the 8 presets and the palette randomizer.
- Embed the background image in the CSS as PDSTheme does.
- Ported files carry the PDSTheme / PrikolProvider / MIT header.
- Tests: each preset and a few `.pds.json` fixtures from PDSTheme produce the same CSS as PDSTheme (expected CSS kept as fixtures).

**Done when:** the fixtures pass and a `.pds.json` saved by PDSTheme opens, round-trips and generates the same CSS.

### 3.1.2. The setup's themes tab (ken)

**Files:** `crates/phoecord-installer-gui/src/tabs/` (a new themes tab), `.ftl` files

- A themes tab with the six editors: general, typography, colours, background, shapes, effects.
- A live Discord preview redrawn from the project model of 3.1.1.
- Preset picker, randomizer button, open and save `.pds.json`, custom CSS field, CSS export.
- PDSTheme's UI sounds (`assets/sounds/pdstheme/`, MIT, 3.1.5) at its volumes, with a switch to mute them, as PDSTheme has.
- Strings in English and Russian.

**Done when:** every PDSTheme editor control has a counterpart in the tab, the preview follows every change, and open / save / export work.

### 3.1.3. Saving as a PhoeCord theme (ken)

**Files:** the theme core of 3.1.1, `crates/phoecord-loader/src/theme/`

- Save the project as a PhoeCord theme: the CSS for Electron clients (the `phoecord theme` path) and a `theme.toml` of 2.3.1 tokens for Phoenix.
- A mapping from PDSTheme's values to tokens; values with no token listed as Electron only, shown in the tab.
- Whatever 3.1.4 lands is drawn on Phoenix and drops off the Electron-only list.

**Done when:** a saved theme applies on an Electron client as CSS and on Phoenix through the theme engine, and the tab lists what is Electron only.

### 3.1.4. Phoenix RE for what has no token (ken)

**Files:** `crates/phoecord-loader/src/hooks/`, `crates/phoecord-loader/src/locators/`, `signatures/`

- ken's own RE in his own Ghidra: how Phoenix could draw a background blur, a background image and colours outside the token palette.
- For each item: a hook and its signatures, or a written "cannot" with the reason (in the ledger).
- Phase 2's RE rules apply.

**Done when:** each of blur, background image and colours outside the palette is either drawn on Phoenix from a saved theme or answered "cannot" in the ledger.

### 3.1.5. Credits and licences (Nanda)

**Files:** `NOTICE`, `LICENSES/`, `crates/phoecord-installer-gui/src/tabs/settings.rs`, `site/src/lib/credits.ts`

- PDSTheme's MIT notice in `NOTICE` and its licence text in `LICENSES/`.
- A PDSTheme line in the setup's Credits section, next to the repository link.
- A `THANKS` entry on the site's credits page, English and Russian.
- PDSTheme's UI sounds: ask its author for their licence; ship them only with a known licence, otherwise leave them out. Settled 2026-12-04: they come under PDSTheme's MIT licence (its README carves out only the font), in `crates/phoecord-installer-gui/assets/sounds/pdstheme/`.

**Done when:** the notice, the Credits line and the site entry are in, and the UI sounds are either licensed and shipped or left out with the reason in the ledger.

## Stage 3.2. The plugins after v1.0 (`1.x`)

After v1.0. Every plugin marked `1.x` in `docs/PLUGINS.md`, on Phoenix in-process. Each one is ported from Vencord's source (the plugin's settings and behaviour; names and keys as in Vencord, so `phoecord import-vencord` carries them over), on the surfaces and hooks Phase 2 built (2.3.x, 2.4.9, 2.4.12). A plugin that needs a new surface gets its RE by the task's owner, in their own Ghidra. Live runs on Phoenix are part of each task (Phase 2's after-release rule, 2.5.1, does not carry over).

### 3.2.1. Chat input and messages (moved to `docs/phase-2-plugins/`, 2026-12-07)

**Moved (ruling 2026-12-07):** these plugins are now tasks P.26–P.45 of [`docs/phase-2-plugins/`](../../phase-2-plugins/README.md); the ones with code to port are Phase 2's 2.4.27. The text below is kept for history.

**Plugins:** AddAttachments, BetterGifPicker, BetterUploadButton, CharacterCounter, CopyEmojiMarkdown, CopyFileContents, DontRoundMyTimestamps, GifPaste, GreetStickerPicker, IrcColors, MentionAvatars, NoMaskedUrlPaste, NoMiddleClickPaste, NoServerEmojis, NoTypingAnimation, PreviewMessage, QuickMention, RevealAllSpoilers, StickerPaste, SuperReactionTweaks.

**Where:** the chat input, message rows, reactions, pickers.

**Done when:** each plugin works on Phoenix as in Vencord (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian, tests on stand-ins, and a live run on the current Phoenix build.

### 3.2.2. Media, embeds and links (moved to `docs/phase-2-plugins/`, 2026-12-07)

**Moved (ruling 2026-12-07):** these plugins are now tasks P.46–P.56 of [`docs/phase-2-plugins/`](../../phase-2-plugins/README.md); the ones with code to port are Phase 2's 2.4.27. The text below is kept for history.

**Plugins:** AlwaysAnimate, BetterGifAltText, BetterYouTubeEmbeds, DirectFileDownload, FixSpotifyEmbeds, HideMedia, ImageFilename, ImageLink, OpenInApp, ReplaceGoogleSearch, UnlockedAvatarZoom.

**Where:** pictures, GIFs, embeds, file downloads, links that open elsewhere.

**Done when:** each plugin works on Phoenix as in Vencord (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian, tests on stand-ins, and a live run on the current Phoenix build.

### 3.2.3. Servers, channels, members and friends (moved to `docs/phase-2-plugins/`, 2026-12-07)

**Moved (ruling 2026-12-07):** these plugins are now tasks P.57–P.68 of [`docs/phase-2-plugins/`](../../phase-2-plugins/README.md); the ones with code to port are Phase 2's 2.4.27. The text below is kept for history.

**Plugins:** AlwaysExpandRoles, BetterRoleDot, ColorSighted, JumpToTop, KeepCurrentChannel, MutedServersActivityBadge, NoOnboardingDelay, NoPendingCount, NoSystemBadge, OnePingPerDM, PermissionFreeWill, PlainFolderIcon, ServerListIndicators, SortFriendRequests.

**Where:** the server rail, channel and member lists, roles, permissions, friend requests, notifications.

**Done when:** each plugin works on Phoenix as in Vencord (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian, tests on stand-ins, and a live run on the current Phoenix build.

### 3.2.4. Account, profiles and activities (moved to `docs/phase-2-plugins/`, 2026-12-07)

**Moved (ruling 2026-12-07):** these plugins are now tasks P.69–P.70 of [`docs/phase-2-plugins/`](../../phase-2-plugins/README.md); the ones with code to port are Phase 2's 2.4.27. The text below is kept for history.

**Plugins:** AccountPanelServerProfile, BetterActivities.

**Where:** the account panel and profiles.

**Done when:** each plugin works on Phoenix as in Vencord (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian, tests on stand-ins, and a live run on the current Phoenix build.

### 3.2.5. Voice, calls and sounds (moved to `docs/phase-2-plugins/`, 2026-12-07)

**Moved (ruling 2026-12-07):** these plugins are now tasks P.71–P.74 of [`docs/phase-2-plugins/`](../../phase-2-plugins/README.md); the ones with code to port are Phase 2's 2.4.27. The text below is kept for history.

**Plugins:** DisableCallIdle, NotificationVolume, SecretRingToneEnabler, SoundboardToVoice, StreamerModeOnStream, VoiceChatDoubleClick.

**Where:** voice channels, calls, streams, ringtones and notification sounds.

**Done when:** each plugin works on Phoenix as in Vencord (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian, tests on stand-ins, and a live run on the current Phoenix build.

### 3.2.6. Search, settings and the rest (moved to `docs/phase-2-plugins/`, 2026-12-07)

**Moved (ruling 2026-12-07):** these plugins are now tasks P.75–P.79 of [`docs/phase-2-plugins/`](../../phase-2-plugins/README.md); the ones with code to port are Phase 2's 2.4.27. The text below is kept for history.

**Plugins:** BetterSearch, BetterSettings, FullSearchContext, LoadingQuotes, NoF1, oneko.

**Where:** search, Discord's settings, loading screen, keys, oneko.

**Done when:** each plugin works on Phoenix as in Vencord (or its row in `docs/PLUGINS.md` says what is left out and why), with its settings, strings in English and Russian, tests on stand-ins, and a live run on the current Phoenix build.

### 3.2.7. Community pictures: USRBG and Decor (owner: ctyzc)

New task (ruling, 2026-12-06), after v1.0. Both plugins were left out of v1.0 (ruling 2026-11-30); the hook they need is in.

**Plugins:** USRBG (community profile banners without Nitro) and Decor (community avatar decorations). Port each from Vencord's source: its settings and behaviour, names and keys as in Vencord, with the attribution header (`docs/PORTING_PLUGINS.md` §0).

**Where:** `crates/phoecord-plugins/src/` (a module per plugin). The pictures reach the client through 2.3.8's picture URL hook: the plugin fills `picture_overrides` (user banner, avatar decoration) and the hook swaps the CDN URL the client builds; anything else keeps the client's URL. Their databases are fetched through `Host` (`Host::fetch`), never a socket of the plugin's own, and cached. No reverse engineering and no `phoecord-recon` access are needed: no new signature, locator or hook.

**Done when:** both plugins are in, off by default, with their settings, strings in English and Russian, tests on stand-ins (no network in tests), their rows in `docs/PLUGINS.md` updated, and the CHANGELOG line; the live run on Phoenix is 2.5.1.

## Stage 3.3. The site

### 3.3.1. The plugin catalogue: a page per plugin and filters (owner: ctyzc)

New task (ruling, 2026-12-06), after v1.0. The site already has the catalogue (`site/src/components/Plugins.astro`, `site/src/lib/plugins.ts`): it reads `docs/PLUGINS.md` at build time, with a search and filters by status.

**Files:** `site/src/` (Astro + TypeScript): `lib/plugins.ts`, `components/Plugins.astro`, new pages under `pages/plugins/` and `pages/ru/plugins/`, `i18n.ts`.

- A page per plugin (`/plugins/<name>`, `/ru/plugins/<name>`), generated from `docs/PLUGINS.md` at build time: name, description, type (🌐 network, 🌐 + 🎨, 🎨 on-screen, 🖌️ theme), release (`v1.0`, `1.x`, `—`), status and its note, and the plugin's settings where the plugin's module lists them; the catalogue's rows link to it.
- Filters by release and by type next to the status filter; they combine with each other and with the search, and the choice survives a reload (in the URL).
- English and Russian, like the rest of the site; nothing written by hand that `docs/PLUGINS.md` already holds.

**Done when:** every plugin in `docs/PLUGINS.md` has its page in both languages, the catalogue filters by status, release and type together, `npm test` covers the parsing of the new fields and `npm run build` passes; no reverse engineering and no `phoecord-recon` access are needed.

### 3.3.2. The site's full redesign (owner: ctyzc)

New task (ruling, 2026-12-06), after v1.0. The whole site (`site/`, Astro + TypeScript): every page, in English and Russian.

**Goal:** the most beautiful and easy-to-use site we can make: a new visual identity (colour palette, fonts, spacing, components), real motion (page and section transitions, hover and scroll effects, the hero), and a mobile version that is designed, not only squeezed. Usability matters as much as looks: clear navigation, fast to find the download, the plugins and the docs.

**Three steps, each approved by ken before the next (rulings 2026-12-07).** No code before step 3:
1. **References.** Find 5–10 very beautiful and convenient sites (any field, not only mods or Discord tools) and post them in a draft PR or a design issue and in the team's Discord: the link, a screenshot, and in one or two lines what we take from each (palette, type, motion, layout, navigation, mobile). ken picks the direction from them.
2. **Samples.** From the chosen references: a short spec (the pages and their layout; the palette with hex values and a WCAG AA contrast check for text; the fonts, free for the web and self-hosted, no third-party font CDN; the motion: what moves, how long, the easing; the mobile breakpoints) and samples: mock-ups of the main page and one inner page, desktop and mobile, plus the motion shown as a short screen recording or a clickable prototype. ken approves in the PR; a change he asks for goes back to step 1 or 2.
3. **Code**, only after step 2 is approved.

**Advice and approval:** ctyzc asks **ken** (Kennurken), who has a lot of experience with this, for questions and design advice; ken also approves the references and the samples (ruling 2026-12-07).

**Rules for the code:** motion follows `prefers-reduced-motion` (none, or a fade only); no heavy runtime (CSS and small scripts first; a library only if the spec names it and ken approves it); the pages stay fast and work without JavaScript where they do now; the plugin catalogue keeps reading `docs/PLUGINS.md` (3.3.1); the existing pages, links and their English and Russian texts stay.

**Credits:** in the same PR, after his first commit, ctyzc adds himself to the site's credits team (`site/src/lib/credits.ts`, `TEAM`: name, role and area in English and Russian, his GitHub link), as the other members are listed.

**Done when:** ken approved the references, then the spec, palette, fonts and samples in the PR; every page has the new design on desktop and mobile in both languages; motion respects reduced motion; `npm test` and `npm run build` pass in `site/`; the 3.3.2 row and `docs/CHANGELOG.md` ("Unreleased") are updated; ctyzc is in the site's credits.

## Stage 3.4. Discord Phoenix on Linux

New stage (ruling, 2026-12-11), after v1.0. What is known is in the README's stage text (a community tester's Arch install of Stable 2.0.101321). Order: 3.4.1 and 3.4.2 first (no code on screen until `phoecord sigs` finds the core targets in the ELF), then 3.4.3, 3.4.4, 3.4.5.

### 3.4.1. Recon (Nanda070/Claude)

**Done when:** `docs/research/phoenix-linux.md` says where each channel installs, how Discord's launcher starts it, how to download a build from Discord's manifest for Linux, whether the client takes `HTTPS_PROXY` and the system CA store (so the proxy works), and X11/Wayland behaviour; a build is downloadable by `phoecord phoenix install` on Linux.

### 3.4.2. ELF in `phoecord-sigs` (Nanda070/Claude)

**Done when:** `phoecord sigs` on `bin/discord-phoenix` of Stable 2.0.101321 reports the same core targets it finds on Windows (http transport, gateway, settings layouts, builders), with tests on stand-ins; the Windows results unchanged.

### 3.4.3. The Linux loader (Claude, Nanda's session)

**Done when:** `phoecord launch --channel phoenix` on Linux starts the client with the loader preloaded, `loader.log` shows it started and found its targets, the proxy sees the gateway; no crash on a build it cannot hook (it stays out).

### 3.4.4. Core hooks and plugins on Linux (Claude, Nanda's session)

**Done when:** PhoeCord's settings section, menus and the plugins that work on Windows Phoenix work on Linux Phoenix, checked live by a Linux tester.

### 3.4.5. Installer and app on Linux (Claude, Nanda's session)

**Done when:** the packages ship the loader, the app shows the Linux Phoenix and starts it, a `.desktop` entry "Discord Phoenix (PhoeCord)" exists, uninstall removes it.

### 3.4.6. The in-process transport on Linux (owner: Claude, Nanda's session; 1.x)

Follow-up of 3.4.4 (a proxy-only Linux release is fine, 2026-12-12). **Done when:** on Linux the network detours have System V entries, `phoecord launch --channel phoenix` with `auto` can choose the in-process transport and the early hooks place, the proxy stays as the fallback, a Linux tester confirms it live; Windows unchanged.

