# Phase 2 plugins: spec

**Goal:** every plugin PhoeCord lists for v1.0 (`docs/PLUGINS.md`, release `v1.0`) works on Discord Phoenix in an in-process launch, including its on-screen part; after v1.0, the `1.x` plugins from stage 3.2.

**In scope:** the on-screen parts of plugins whose data part is done; plugins not started; the rest of 2.4.16 (PermissionsViewer, ViewIcons) and of 2.4.24 (BetterFolders' folder order, DM list entries); stage 3.2's plugins (moved from Phase 3, ruling 2026-12-07).

**Out of scope:** plugins ported from existing code (Phase 2, task 2.4.27); live runs on Phoenix (Phase 2, task 2.5.1); the theme plugins of 2.4.15 and the media plugins of 2.3.18 (Phase 2, assigned).

**Constraints:** Phase 2's: in-process hooks with signatures or structural locators that resolve on the current Phoenix build; `unsafe` only in `phoecord-loader`; tests on stand-ins; no Discord binaries in the repository; a Plugin API change only with Nanda's review.
