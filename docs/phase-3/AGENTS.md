# Instructions for AI agents (Claude Code, Cursor): Phase 3

Phase 3 brought PDSTheme's full functionality into PhoeCord's setup, the site's redesign and Discord Phoenix on Linux. Every task is closed or moved; only 3.4.6 (the in-process transport on Linux) is left, deferred by the owner. Owner: Nanda.

## Step 0: ask who the developer is

At the start of every new session, before reading code or changing anything, ask:

> Who is the developer: **Nanda**, **ken**, **ctyzc** or a contributor?

| Developer | Who | Area | Tasks |
|:---|:---|:---|:---|
| **Nanda** | owner: decisions, review and merging; everything in 3.1 except the UI, the RE, 3.1.1 and 3.1.3 (rulings, 2026-12-04) | credits and licences | 3.1.5 |
| **ken** | the UI and the RE, and 3.1.1 and 3.1.3 (rulings, 2026-12-04); his own RE in his own Ghidra | the theme core in Rust; the setup's themes tab, editors and live preview; saving as a PhoeCord theme and the Phoenix token mapping; Phoenix RE for what has no token | 3.1.1, 3.1.2, 3.1.3, 3.1.4 |
| **ctyzc** | community pictures and the site | 3.2.7 (USRBG, Decor), the site's plugin pages and redesign | 3.2.7, 3.3.1, 3.3.2 |
| **Contributor** | anyone, through a PR that Nanda merges | no task assigned; ask Nanda before taking one | — |

If unsure, stop and ask the human to check `docs/phase-3/README.md`.

## Step 1: read

1. `docs/AGENTS.md`, `CONTRIBUTING.md` and `SECURITY.md`.
2. `ARCHITECTURE.md` (the theme engine and localization).
3. The last 30 lines of `docs/phase-3/ai/ledger.md`.
4. `docs/phase-3/ai/spec.md`, the source of truth.
5. Your task in `docs/phase-3/ai/plan.md`.
6. PDSTheme's source, [github.com/PrikolProvider/PDSTheme](https://github.com/PrikolProvider/PDSTheme), for the part you port.

## Step 2: work

- Branches: `feat/<short>`, `fix/<short>`, `docs/<short>` from a fresh `origin/main`. One task per PR. **A PR delivers a whole task**: one PR per task that meets the task's "done when". Nanda merges with **Rebase and merge** after green CI; every PR keeps all its commits, never squash-merged.
- Before pushing: `bash scripts/check.sh` (Windows: `powershell -File scripts/check.ps1`).
- Code ported from PDSTheme (MIT) carries a header naming PDSTheme, its author PrikolProvider, the source file and the MIT licence. PDSTheme's notice stays in `NOTICE` and `LICENSES/` (3.1.5).
- PDSTheme's UI sounds are under its MIT licence (ruling 2026-12-04, 3.1.5); its JetBrains Mono Nerd Font is not shipped.
- User-facing strings through `.ftl` files (English source, Russian translation), never hard-coded.
- `unsafe` only in `crates/phoecord-loader`, each block with a `// SAFETY:` comment.
- Tests never touch the network and never need a Discord token.
- In the same PR: a line under "Unreleased" in `docs/CHANGELOG.md`, `docs/CODE_MAP.md`, and the status in the task table of `docs/phase-3/README.md` (the only place progress is tracked).
- Everything you write (docs, comments, commits, PRs, ledger lines) is in English.

## Reverse engineering rules

Phase 2's RE rules carry over unchanged ([`docs/phase-2/AGENTS.md`](../phase-2/AGENTS.md), "Reverse engineering rules"): no Discord binaries in the repository, no code from the reference mod, Ghidra/IDA projects stay local, signatures masked and unique on the current build, hook targets checked. **ken** does all the RE for his tasks himself, in his own Ghidra project; never hand it to Nanda or write his tasks as waiting on Nanda's RE.

## Ledger format

One line per event, new lines at the bottom, UTC:

```
YYYY-MM-DD HH:MM | <id> | claimed / paused / resumed / blocked / review / complete | <name> | <text>
Ruling: what was decided (owner Nanda, YYYY-MM-DD, "quote") — why: … — risk: …
```
