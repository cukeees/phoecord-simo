# Instructions for AI agents (Claude Code, Cursor): Phase 2 plugins

The plugins of Phase 2 written from scratch, and the `1.x` plugins moved here from Phase 3's stage 3.2 (ruling 2026-12-07). Owner: Nanda. Plugins ported from existing code are Phase 2's task 2.4.27, not this plan.

## Step 0: ask who the developer is

At the start of every session, before reading code or changing anything, ask:

> Who is the developer: **Nanda**, **ken**, **meeeooooowwwwwww**, **matvee**, **jinjer**, **ctyzc**, **buslan**, **ibryew** or a contributor?

Then find his tasks in the "Who does what" table of [`README.md`](README.md). A task marked "—" is not assigned: ask Nanda before taking it.

## Step 1: read

1. [`docs/AGENTS.md`](../AGENTS.md), [`CONTRIBUTING.md`](../../CONTRIBUTING.md) and [`SECURITY.md`](../../SECURITY.md).
2. [`docs/phase-2/AGENTS.md`](../phase-2/AGENTS.md): its reverse engineering rules apply here unchanged.
3. [`docs/PORTING_PLUGINS.md`](../PORTING_PLUGINS.md): a plugin starts from Vencord's source, with the attribution header.
4. The last 30 lines of [`ai/ledger.md`](ai/ledger.md), then your task in [`ai/plan.md`](ai/plan.md).

## Step 2: work

- One task per PR, from a fresh `origin/main`; **commit as you go** (many commits per task, pushed through the middle of the work).
- Every developer does the RE for his own tasks in his own Ghidra and writes his notes in `phoecord-recon`; nothing from the binary goes into this repository.
- **Nobody waits on anybody** (README, ruling 2026-12-07). An additive Plugin API change your task needs (`crates/phoecord-core/src/plugin.rs`) you write yourself in your PR and list at its top; Nanda reviews it at merge. Only a breaking change goes to Nanda first. If another PR touches the same hook, build on `main` and rebase when it lands; do not wait for it.
- Checks before the PR: `bash scripts/check.sh` (Windows: `powershell -File scripts/check.ps1`).
- In the same PR: the plugin's row in `docs/PLUGINS.md`, a line under "Unreleased" in `docs/CHANGELOG.md`, `docs/CODE_MAP.md` for new files, and the task's status in this plan's `README.md`.
- **A status is one of:** `🛠 to do`, `🛠 partly done, <release>`, `✅ done, <release>`, `⏸ put off`, `⛔ removed`, nothing longer. What the plugin does not do goes into "Not in it" in a few words; dates, PRs and how it was built go into the PR, the changelog and [`ai/ledger.md`](ai/ledger.md). A merged PR changes the row in the same PR.
- Everything written (docs, comments, commits, PRs, ledger lines) is in English; user-facing strings in English and Russian.
