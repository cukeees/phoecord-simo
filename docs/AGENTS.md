# Rules for AI agents (Claude Code, Cursor) and people: the PhoeCord repository

The single source of truth for how work is done here. [`CONTRIBUTING.md`](../CONTRIBUTING.md) repeats only the git steps for humans; which document to read for which task is in [`docs/README.md`](README.md).

## First

1. Read this file, [`CONTRIBUTING.md`](../CONTRIBUTING.md) and [`SECURITY.md`](../SECURITY.md).
2. Working on a plan: read that plan's `AGENTS.md` (plugins, where most open tasks are: [`docs/phase-2-plugins/AGENTS.md`](phase-2-plugins/AGENTS.md); Phase 2: [`docs/phase-2/AGENTS.md`](phase-2/AGENTS.md); Phase 3: [`docs/phase-3/AGENTS.md`](phase-3/AGENTS.md); Phase 1 is closed) and the last 30 lines of its `ai/ledger.md`.
3. Looking for a file: [`docs/CODE_MAP.md`](CODE_MAP.md). Looking for how something works: [`ARCHITECTURE.md`](ARCHITECTURE.md).

## Living docs: always update

A change that leaves these documents wrong is not done. Update them in the same commit:

| You changed | Update |
|:---|:---|
| Added, renamed, moved or removed a crate, module, file, config key or env variable | [`docs/CODE_MAP.md`](CODE_MAP.md) |
| Anything users or plugin authors notice | [`docs/CHANGELOG.md`](CHANGELOG.md), "Unreleased" |
| Finished a plan task | its status in the plan's `README.md` task table (the only place progress is tracked) |
| The Plugin API, the runtime choice, how we reach Phoenix | [`ARCHITECTURE.md`](ARCHITECTURE.md) |
| A new secret, key or place where one is stored | the secrets table in [`docs/GOVERNANCE.md`](GOVERNANCE.md) (never the value) |
| A new kind of breakage or a new diagnostic | [`docs/RUNBOOK.md`](RUNBOOK.md) |
| A plugin added or its behaviour changed | its row in [`docs/PLUGINS.md`](PLUGINS.md) |
| A decision by the owner | a `Ruling:` line in the plan's `ai/ledger.md`, then `python scripts/gen_decisions.py` |

`docs/DECISIONS.md` is generated: never edit it by hand. `scripts/check.sh` fails if it is stale.

A large document starts with a line `Checked against code: <sha>, <date>.` Whoever re-checks it against the code updates that line.

## How to work

- Branch from a fresh `origin/main` with a prefix: `feat/`, `fix/`, `refactor/`, `chore/`, `docs/`. Commits follow Conventional Commits, scope = crate name without `phoecord-`.
- **Commit as you go, not once at the end** (owner's ruling, 2026-12-07). A task is many small commits on its branch, made through the middle of the work and pushed as you go: each finished step (a locator, a hook, a plugin, its tests, its strings, the docs) is its own commit, so the branch shows the work as it moves and nothing is lost if a session stops. Wrong: one task, one commit at the end. Right: one task, ~15 commits (middle, middle, …, end). Each commit is still one logical change in Conventional Commits, and builds where it can (they all land in `main`: rebase-merge keeps every commit).
- One task per PR, and the whole task: a part of a task gets its own PR only when it unblocks another task (Phase 2 ruling, 2026-12-01). The PR template's checklist is part of the work, not decoration.
- A new plan copies the shape of [`docs/phase-1/`](phase-1/): `README.md` (with the task table), `AGENTS.md`, `ai/spec.md`, `ai/plan.md`, `ai/ledger.md`.
- An owner decision is never changed silently: a new `Ruling:` line plus the edit in the same commit. Format: [`docs/_template/ruling.md`](_template/ruling.md).
- Language: all docs, comments, commit messages and PRs are **English**. User-facing strings of the app are localized (English source, full Russian translation, partial Polish, Spanish and Turkish; ARCHITECTURE.md, "Localization").

## Never

- Commit Discord tokens, `ca.key`, `ca.pem`, traffic dumps, `.env` files, Discord client binaries or disassembly of them.
- Remove or edit [`LICENSE`](../LICENSE), [`NOTICE`](../NOTICE) or the notices in [`LICENSES/`](../LICENSES/).
- Use `unsafe` outside `crates/phoecord-loader`, or without a `// SAFETY:` comment.
- Write tests that touch the network or need a Discord token.
- Change `crates/phoecord-core/src/plugin.rs` without a task that says so and the owner's review.
- Adapt code from Vencord or a userplugin without the attribution header, or from code whose license is not GPL-3.0-compatible; see [`docs/PORTING_PLUGINS.md`](PORTING_PLUGINS.md) §0.
- Make a plugin open sockets or files directly instead of going through `Host`.
- Merge into `main` yourself. Only the owners merge.

## Checks before merging

```bash
bash scripts/check.sh            # Windows: powershell -File scripts/check.ps1
```

It runs, in order and stopping at the first failure: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `python scripts/gen_decisions.py --check`, `python scripts/check_i18n.py`. CI runs the same on Linux, Windows and macOS. Put the result in the PR's "Checks" section or link the green CI run.
