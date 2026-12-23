# Instructions for AI agents (Claude Code, Cursor): Phase 2

Phase 2 brought PhoeCord to Desktop Phoenix: in-process transport, UI hooks, the theme engine and v1.0 (released 2026-12-12). One task is open: 2.4.34, the Linux locators (ken). Plugin tasks are in [`docs/phase-2-plugins/`](../phase-2-plugins/README.md). Owner: Nanda.

## Step 0: ask who the developer is

At the start of every new session, before reading code or changing anything, ask:

> Who is the developer: **Nanda**, **ken**, **buslan**, **matvee**, **jinjer**, **meeeooooowwwwwww**, **ctyzc**, **ibryew** or a contributor?

| Developer | Who | Area | Tasks |
|:---|:---|:---|:---|
| **Nanda** | owner: RE for Nanda's own tasks and a contributor's (ken, buslan and jinjer do their own), decisions, Plugin API, security, release, review and merging | binary inspection, finding functions for Nanda's own tasks and contributors', Plugin API, the Phoenix installer and installer 1.0, signature tables, themes, context menus, optimistic delete, developer docs, v1.0 scope, security audit, release | 2.1.1, 2.1.2, 2.1.5, 2.1.6, 2.1.7; 2.2.1, 2.2.8, 2.2.10; 2.3.2, 2.3.5, 2.3.6, 2.3.11; 2.4.2, 2.4.3, 2.4.4, 2.4.5, 2.4.6, 2.4.7; 2.4.9 (backend); from matvee (2026-11-29): 2.2.6, 2.3.4, 2.3.10, 2.3.14, 2.3.21; 2.3.24 (2026-12-01); 2.3.12 (from jinjer, 2026-12-03); 2.4.13 (closed), 2.4.17, 2.4.18 (2026-12-04); RE for Nanda's own tasks |
| **ken** | proxy, transport, wire format, degradation; his own RE in his own Ghidra | proxy behavior, gateway wire, proxy reach, HTTP transport hook, Gateway registry detours, outgoing gateway hook, in-process transport wiring, Canary loader check, degradation, settings tab, top plugins on Phoenix | 2.1.3, 2.1.4, 2.1.8; 2.2.2, 2.2.3, 2.2.4, 2.2.7, 2.2.11; 2.3.3, 2.3.7; 2.4.1, 2.4.8; 2.4.9 (UI), 2.4.10, 2.4.11, 2.4.12; 2.4.15, 2.4.16, 2.4.19; 2.4.20 (first priority), 2.4.22 (2026-12-05); 2.4.32, 2.4.33 (from Nanda, 2026-12-10), all closed; **open: 2.4.34**, the Linux locators (2026-12-22) |
| **buslan** | discovery, tooling, installer, signatures, UI hooks; his own RE in his own Ghidra | signature verification on two builds, the CDN picture hook, FixImagesQuality on Phoenix, chat input, voice and audio, account panel, media, channel and server lists, client behaviour patches, toolbox | 2.2.9, 2.3.16, 2.3.17, 2.3.20, 2.3.23, his part of 2.4.25 (#325); all closed, their live runs in 2.5.1; 2.3.8, 2.3.9 to Nanda (2026-11-30); 2.3.15, 2.3.19 to meeeooooowwwwwww (2026-12-05); the rest of 2.3.18 to jinjer (2026-12-07); his open tasks are in `docs/phase-2-plugins/` |
| **matvee** | locators, UI hooks, theme engine; his own RE in his own Ghidra | recon report, gateway fixtures, typed locators, `phoecord check`, theme engine, modals and overlays, user names, themes picker | 2.1.9; 2.2.5; 2.3.1, all closed (2.2.6, 2.3.4, 2.3.10, 2.3.14, 2.3.21 moved to Nanda, 2026-11-29; 2.1.10 to Nanda, 2026-11-30; 2.3.13, 2.3.22 to jinjer and 2.3.12 on to Nanda, 2026-12-03) |
| **jinjer** | user names, themes picker; his own RE in his own Ghidra | user names, themes picker, context-menu plugins | 2.3.13, 2.3.22 (from matvee, 2026-12-03); 2.4.14 (2026-12-04); all closed |
| **meeeooooowwwwwww** | chat input, channel and server lists, theme plugins; his own RE in his own Ghidra | chat input, channel and server lists, theme plugins | 2.3.15, 2.3.19 (from buslan), 2.4.15 (from ken) (2026-12-05) |
| **Contributor** | anyone, through a PR that Nanda merges | no task assigned; ask Nanda before taking one | — |

**Checks come after the merge** (ruling, 2026-11-29). 2.5.1, the task that collected them, is closed (2026-12-13). Do not hold a PR for a live check; finish the code and write what is left to check in the task's own row.

If unsure, stop and ask the human to check `docs/phase-2/README.md`.

## Step 1: read

1. `docs/AGENTS.md`, `CONTRIBUTING.md` and `SECURITY.md`.
2. `ARCHITECTURE.md` (layers, Plugin API, two transports, loader, localization).
3. The last 30 lines of `docs/phase-2/ai/ledger.md`.
4. `docs/phase-2/ai/spec.md`, the source of truth.
5. Your task in `docs/phase-2/ai/plan.md`.
6. `docs/research/phoenix-desktop.md` (the reference mod study) and `docs/research/gpui.md` (GPUI study).

## Step 2: work

- Branches: `feat/<short>`, `fix/<short>`, `docs/<short>` from a fresh `origin/main`. One task per PR. **A PR delivers a whole task** (ruling, 2026-12-01): one PR per task that meets the task's "done when"; partial PRs ("part 1", "data side") are sent back unreviewed, unless the part unblocks another task (then the PR says which); only the live run may come later. Nanda merges with **Rebase and merge** after green CI. **Every PR keeps all its commits** (ruling, 2026-11-29): a PR with 10 commits puts 10 commits in `main`, never 1. No PR is squash-merged, `wip` and fixup commits included, so keep commits clean before review. Squash and merge is turned off in the repository settings (2026-11-29).
- Before pushing: `bash scripts/check.sh` (Windows: `powershell -File scripts/check.ps1`).
- Do not change `crates/phoecord-core/src/plugin.rs` unless the task says so and the developer is Nanda.
- `unsafe` only in `crates/phoecord-loader`, each block with a `// SAFETY:` comment.
- Tests never touch the network and never need a Discord token. Gateway tests use fixtures from `tests/fixtures/`.
- User-facing strings through `.ftl` files, never hard-coded.
- Never commit tokens, `ca.key`, `ca.pem`, traffic dumps, Discord client binaries or disassembly of them.
- In the same PR: a line under "Unreleased" in `docs/CHANGELOG.md`, `docs/CODE_MAP.md`, the plugin's row in `docs/PLUGINS.md`, and the status in the task table of `docs/phase-2/README.md` (the only place progress is tracked).
- Everything you write (docs, comments, commits, PRs, ledger lines) is in English.

## Reverse engineering rules (Phase 2 specific)

- **No Discord binaries in the repository.** No executables, DLLs, `.text` dumps, disassembly listings or memory dumps. Signatures and locators describe patterns; the binary itself stays on the developer's machine.
- **Code from a third-party mod may be reused** (rulings 2026-12-05): it is under EUPL-1.2, which lists GPL-3.0 as compatible, and the owner confirmed permission. The project is named only in the licence text in `LICENSES/` (added with the first copied code): no credit in `NOTICE`, the README, the site or commit messages; an adapted file carries only the neutral line `Third-party code (EUPL-1.2): see LICENSES/.`. A copied file that itself carries a copyright or licence notice keeps it as it is. `docs/research/phoenix-desktop.md` describes its approaches.
- **Who does the RE.** **If the developer is ken, buslan, matvee, jinjer, meeeooooowwwwwww or ctyzc:** he does all the RE for his own tasks himself, in his own Ghidra project, decompiler included (ken: ruling 2026-11-29; buslan and matvee: rulings 2026-11-30; jinjer: ruling 2026-12-03; meeeooooowwwwwww: ruling 2026-12-05; ctyzc: ruling 2026-12-07; buslan's include the GPUI style setters and event handlers his UI hooks need and 2.3.20's functions, matvee's and jinjer's the hooks of their own tasks; 2.3.12 is Nanda's since 2026-12-03, so Nanda does its RE). Never hand their RE to Nanda, never write their tasks as waiting on Nanda's RE, never ask Nanda for a Ghidra pass on their behalf; same rules apply (nothing from the binary in the repository, the project stays local). **A contributor:** Nanda finds the functions (ruling 2026-11-27): every address, prologue and type layout found in Ghidra comes from Nanda and goes into the private `phoecord-recon` notes; the task's owner writes the locator, the hook and the code from them, and asks Nanda for a function that is not in the notes instead of searching himself.
- **Ghidra/IDA projects stay local.** The project file, its database and any annotations are not committed. Only the resulting signatures (`.toml`) and typed locators (Rust code in `phoecord-loader`) go into the repository.
- **Signatures are verified unique on the current build and masked on build-specific bytes.** Merge on one build, not held for a second (ruling, 2026-11-29, [issue #232](https://github.com/Nanda070/phoecord/issues/232)): a masked AOB (rel32 targets, RIP-relative displacements, struct offsets in immediates, stack sizes) that is unique on `phoecord check` is enough. A new Phoenix build is an event, not a merge condition: whoever owns the signature re-runs `phoecord check` on it within the 48-hour rule and fixes misses. No build is pulled from the updater ahead of Discord shipping one, but if a newer build is already available there, it is pulled for the check instead of waiting.
- **The access-gate bypass is for every account, not just the owner's.** Task 2.4.26 (ruling, 2026-12-05, [ledger](ai/ledger.md)) made `ClientAccessGate`'s reader on Phoenix always answer "no gate" ([`hooks::access_gate`](../../crates/phoecord-loader/src/hooks/access_gate.rs)); the owner widened this to every user on 2026-12-16 ([ledger](ai/ledger.md)): it ships on by default on Windows and is wanted on every platform PhoeCord supports, so porting it where it is still missing (Linux: [issue #906](https://github.com/Nanda070/phoecord/issues/906)) is in scope, not an exception to ask about first.
- **Hook targets are checked, not assumed.** An inline entry hook needs a prologue of whole instructions with no RIP-relative operand and enough bytes for a jump; a function that does not fit is refused, and only the feature that depends on it is disabled.

## Ledger format

One line per event, new lines at the bottom, UTC:

```
YYYY-MM-DD HH:MM | <id> | claimed / paused / resumed / blocked / review / complete | <name> | <text>
Ruling: what was decided (owner Nanda, YYYY-MM-DD, "quote") — why: … — risk: …
```
