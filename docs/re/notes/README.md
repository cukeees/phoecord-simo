# Reverse-engineering notes on Discord Phoenix

The working notes of PhoeCord's reverse engineering of Discord's Phoenix desktop client, published so that plugin and theme authors can see how the client is built: GPUI views, elements, styles, events, the HTTP and gateway paths, and how PhoeCord finds each of them.

Read them with care:

- **Each note is about one build.** Addresses (RVAs) and struct offsets are for the build the note names (mostly 0.1.0.2208 and 0.1.0.2498, Development builds PhoeCord no longer supports). PhoeCord never hard-codes them: the loader finds every target structurally on each build (`crates/phoecord-sigs`). Use a note for the idea and the shape, then find the target again on the build in front of you (`phoecord sigs <exe>`).
- **They are notes, not documentation.** Some conclusions were later revised; the code and [`ARCHITECTURE.md`](../../ARCHITECTURE.md) win where they disagree. Open questions are marked as such.
- **Kept out:** disassembly and decompiler listings (Discord's code), raw dumps and logs, and personal data (account and server ids are replaced by `<id>`).
- Plugins never need these addresses: they work through the Plugin API ([`docs/PLUGINS.md`](../../PLUGINS.md), `wit/`).

| Note | What it is about |
|:---|:---|
| [`context-menu-and-delete-2026-11-26.md`](context-menu-and-delete-2026-11-26.md) | Message context menu and optimistic delete (2.3.5, 2.3.6) — static pass, 2026-11-26 |
| [`delete-message-2026-11-27.md`](delete-message-2026-11-27.md) | `Store::delete_message` / optimistic delete (2.3.6) — second static pass, 2026-11-27 |
| [`element-ids-2.0.101321-2026-12-16.md`](element-ids-2.0.101321-2026-12-16.md) | Element IDs for CSS themes (Midnight port): the container layout and ID stack on 2.0.101321, the IDs to expect (static, 2026-12-16) |
| [`gpui-lifecycle.md`](gpui-lifecycle.md) | GPUI lifecycle of the native Discord client (Project Phoenix) |
| [`handover-2-4-9-backend-2026-11-30.md`](handover-2-4-9-backend-2026-11-30.md) | 2.4.9: backend hand-over for the UI half (ken) |
| [`ken-live-2.3.12-2.3.21-root-view-2026-12-03.md`](ken-live-2.3.12-2.3.21-root-view-2026-12-03.md) | 2.3.12 modals / 2.3.21 toasts — live run (ken, 2026-12-03, Phoenix 0.1.0.2208) |
| [`ken-live-2026-11-26.md`](ken-live-2026-11-26.md) | Live in-process recon, ken, 2026-11-26 |
| [`ken-live-2026-11-27.md`](ken-live-2026-11-27.md) | ken's live recon, 2026-11-27: REST request headers (2.2.7, in-process `Network`) |
| [`ken-static-2.3.3-2026-11-28.md`](ken-static-2.3.3-2026-11-28.md) | 2.3.3: the settings page value, static (ken, 2026-11-28) |
| [`ken-static-2.3.3-mana-abi-2026-11-29.md`](ken-static-2.3.3-mana-abi-2026-11-29.md) | 2.3.3: the Mana builder ABI at page 16's call sites (ken, 2026-11-29, static) |
| [`ken-static-2.3.3-switch-row-2026-11-30.md`](ken-static-2.3.3-switch-row-2026-11-30.md) | 2.3.3: the switch row as an element, its click and a plain label (static, 2026-11-30) |
| [`ken-static-2.4.11-edit-last-2026-12-03.md`](ken-static-2.4.11-edit-last-2026-12-03.md) | ken, static, 2.4.11 — MessageLogger client patches: first leads (2026-12-03) |
| [`ken-static-2.4.12-image-2026-12-03.md`](ken-static-2.4.12-image-2026-12-03.md) | 2.4.12 safe image element — static pass (ken, 2026-12-03, Phoenix 0.1.0.2208) |
| [`ken-static-2.4.9-frames-2026-12-02.md`](ken-static-2.4.9-frames-2026-12-02.md) | 2.4.9: asking Phoenix for one more frame (ken, static, 0.1.0.2208) |
| [`ken-static-3.1.4-blur-bg-colours-2026-12-04.md`](ken-static-3.1.4-blur-bg-colours-2026-12-04.md) | 3.1.4 prep: blur, background image, colours outside the palette (2026-12-04) |
| [`live-probes-2026-11-27.md`](live-probes-2026-11-27.md) | Live research probes, 2026-11-27 (Phoenix 0.1.0.2208) |
| [`live-test-2026-11-26.md`](live-test-2026-11-26.md) | 2.1.7 live test: the reference mod's own injection, observed (2026-11-26) |
| [`media-viewer-2.3.18-2026-11-27.md`](media-viewer-2.3.18-2026-11-27.md) | 2.3.18 media: Viewer, VideoPlayer, image actions (RE for buslan, 2026-11-27) |
| [`modal-stack-2026-11-27.md`](modal-stack-2026-11-27.md) | 2.3.12 modals: the `Layers` stack (RE, 2026-11-27, static, Phoenix not run) |
| [`modal-stack-2026-12-03.md`](modal-stack-2026-12-03.md) | 2.3.12 modals: what PhoeCord does and why (Nanda; static, 2026-12-03) |
| [`phoenix-recon.md`](phoenix-recon.md) | Desktop Phoenix reconnaissance (stage 2.1) |
| [`plan-status-2026-12-19.md`](plan-status-2026-12-19.md) | Not reverse engineering: the old status paragraphs of the Phase 2, Phase 2 plugins and Phase 3 plans, up to 2026-12-19 |
| [`architecture-history-2026-12-22.md`](architecture-history-2026-12-22.md) | The long paragraphs of `ARCHITECTURE.md` as they were before 2026-12-22: how the transport choice, menus, deleted messages, element IDs and updates were built |
| [`probes-2.3.13-names.md`](probes-2.3.13-names.md) | 2.3.13 user names probe, v4 (jinjer, 2026-12-03) |
| [`probes-2.3.3-settings.md`](probes-2.3.3-settings.md) | 2.3.3 settings page probe, for Nanda (from ken, 2026-11-27) |
| [`probes-p15-p16-media.md`](probes-p15-p16-media.md) | P.15 / P.16 / 2.3.18 / P.53 media probe (jinjer, 2026-12-07) |
| [`re-2-2-4-send-path-2026-11-27.md`](re-2-2-4-send-path-2026-11-27.md) | 2.2.4 RE: where outgoing frames end up; where IDENTIFY / resume / heartbeat are sent (2026-11-27) |
| [`re-2-3-10-render-abi-2026-11-29.md`](re-2-3-10-render-abi-2026-11-29.md) | View render ABI and adding an element (2.3.10, 2.3.4, 2.3.14, 2.3.21; static, 2026-11-29) |
| [`re-2-3-15-chat-bar-2026-12-05.md`](re-2-3-15-chat-bar-2026-12-05.md) | 2.3.15 chat input: live run 1 (2026-12-05) |
| [`re-2-3-15-handoff-2026-12-07.md`](re-2-3-15-handoff-2026-12-07.md) | 2.3.15 chat input: findings and hand-off (2026-12-07) |
| [`re-2-3-16-volume-ceilings-2026-11-28.md`](re-2-3-16-volume-ceilings-2026-11-28.md) | 2.3.16 VolumeBooster: the slider maximum and the other 200 % ceilings (RE, 2026-11-28) |
| [`re-2-3-18-viewer-2498-2026-12-08.md`](re-2-3-18-viewer-2498-2026-12-08.md) | 2.3.18 on Phoenix 0.1.0.2498: the media viewer and the video view, live (jinjer, 2026-12-08) |
| [`re-2-3-19-list-ids-2026-12-05.md`](re-2-3-19-list-ids-2026-12-05.md) | 2.3.19: where the list views keep their ids (meeeooooowwwwwww, 2026-12-05) |
| [`re-2-3-20-jump-and-hover-bar-2026-11-29.md`](re-2-3-20-jump-and-hover-bar-2026-11-29.md) | 2.3.20: NoUnblockToJump found; the message hover bar (RE, 2026-11-29) |
| [`re-2-3-4-style-and-hover-2026-11-30.md`](re-2-3-4-style-and-hover-2026-11-30.md) | Style fields and group hover on a Div (2.3.4; static, 2026-11-30) |
| [`re-2-3-8-url-builders-2026-11-29.md`](re-2-3-8-url-builders-2026-11-29.md) | 2.3.8: picture URL builders, calling convention and result (RE, 2026-11-29) |
| [`re-2-4-15-theme-plugins-2026-12-07.md`](re-2-4-15-theme-plugins-2026-12-07.md) | 2.4.15: ClientTheme, FixCodeblockGap, NoMosaic (Phoenix 0.1.0.2208) |
| [`re-2-4-16-banner-2026-12-06.md`](re-2-4-16-banner-2026-12-06.md) | 2.4.16 follow-up: banner click, group DM icon, role pill — static lead only |
| [`re-2-4-18-click-event-2026-12-06.md`](re-2-4-18-click-event-2026-12-06.md) | 2.4.18: the click event and Backspace (RE, 2026-12-06) |
| [`re-2-4-18-reply-edit-2026-12-06.md`](re-2-4-18-reply-edit-2026-12-06.md) | 2.4.18: the client's own Reply and Edit commands (RE, 2026-12-06) |
| [`re-2-4-21-leftovers-2026-12-06.md`](re-2-4-21-leftovers-2026-12-06.md) | 2.4.21 on Phoenix 0.1.0.2498: leftovers (2026-12-06) |
| [`re-2-4-21-nanda-sigs-2498-2026-12-06.md`](re-2-4-21-nanda-sigs-2498-2026-12-06.md) | 2.4.21: Nanda's signatures on Phoenix 0.1.0.2498 (RE, 2026-12-06) |
| [`re-2-4-21-rest-2498-2026-12-07.md`](re-2-4-21-rest-2498-2026-12-07.md) | 2.4.21 on Phoenix 0.1.0.2498: the rest (2026-12-07) |
| [`re-navigation-2026-12-22.md`](re-navigation-2026-12-22.md) | Going to a channel or a message: the client's own link hand-off (static, Stable 2.0.101989 and Canary 2.0.102113, 2026-12-22) |
| [`re-p25-voice-user-row-2026-12-08.md`](re-p25-voice-user-row-2026-12-08.md) | P.25: the voice user row in the channel list (static, Phoenix 0.1.0.2498, 2026-12-08) |
| [`tools-sigdiff-README.md`](tools-sigdiff-README.md) | sigdiff.py |
