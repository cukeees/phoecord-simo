# Contributing

We use GitHub Flow: every change is its own branch and Pull Request. The rules (branch prefixes, commits, who merges, checks, living docs) live in [`docs/AGENTS.md`](docs/AGENTS.md), the single source of truth; this page only lists the steps for a human. Which document to read for which task: [`docs/README.md`](docs/README.md).

Branch prefixes: `feat/`, `fix/`, `refactor/`, `chore/`, `docs/` (example: `feat/proxy-gateway`). Commits follow [Conventional Commits](https://www.conventionalcommits.org/); the scope is the crate name without `phoecord-`: `feat(proxy): wire gateway into plugin chain`, `fix(loader): reject ambiguous AOB matches`.

## Task cycle

1. **Branch from a fresh `main`.** Afterwards `git branch` shows the new prefixed branch.

   ```bash
   git checkout main
   git pull origin main
   git checkout -b feat/my-feature
   ```

2. **Develop in atomic commits, and commit as you go.** One commit is one finished change that builds and passes tests; a task is many of them, made and pushed through the middle of the work, not one at the end (`docs/AGENTS.md`, ruling 2026-12-07).

   ```bash
   git add <files>
   git commit -m "feat(plugins): port silent_typing to Plugin API v1"
   ```

3. **Sync with `main` before pushing.**

   ```bash
   git fetch origin main
   git rebase origin/main
   ```

   On conflicts: fix the files, `git add <files>`, then `git rebase --continue`. After the rebase the checks must pass again.

4. **Push and open a Pull Request.**

   ```bash
   git push -u origin feat/my-feature
   ```

   On GitHub: **Compare & pull request** → fill in the template. Every PR is assigned to **Nanda070** and requests Nanda070's review automatically (`.github/CODEOWNERS`, `.github/workflows/assign.yml`); nothing is merged without it.

5. **Review and merge are done by the owners.** They read **Files changed**, leave comments and **Approve**, then **Rebase and merge**: every commit of the branch lands in `main` under your name, so keep them clean (one logical change each, Conventional Commits, each one builds where it can). **Every PR keeps all its commits** (owner's ruling, 2026-11-29): a PR with 10 commits puts 10 commits in `main`, never 1; no PR is squash-merged, `wip`, `fix typo` and review-fixup commits included, so tidy them before review if you do not want them in `main`. Squash and merge is turned off in the repository settings (2026-11-29). The branch is deleted.

## Before a Pull Request

CI runs the same checks on Linux, Windows and macOS. Locally, in one command:

```bash
bash scripts/check.sh            # Windows: powershell -File scripts/check.ps1
```

It runs `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, and checks that `docs/DECISIONS.md` is up to date and that every English string has a Russian translation.

## Code rules

- **Crate boundaries.** `phoecord-core` depends on none of our crates and does no I/O. Plugins never open sockets or files, only through `Host`. The loader (`phoecord-loader`) is not needed by network plugins and must never become their dependency.
- **Plugin API.** A change to `Event`, `Verdict`, `Host` or `Manifest` is its own PR, labelled `api`, with an entry in [`docs/CHANGELOG.md`](docs/CHANGELOG.md). A new variant of a `#[non_exhaustive]` Rust enum is a minor change, but the WIT is stricter (a new case or field breaks built `.wasm` files; only new host functions, UI event names and dispatch names are minor, see [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) "Plugin API v1"); changing an existing item bumps `API_VERSION`.
- **`unsafe`.** Allowed only in `phoecord-loader`, with a `// SAFETY:` comment above every block.
- **Tests without network.** Tests never call Discord and never need a token. Gateway tests use recorded payloads with personal data removed.
- **Plugins.** Port or write them by [`docs/PORTING_PLUGINS.md`](docs/PORTING_PLUGINS.md); adapted Vencord code is fine with its attribution header. Every plugin has a unique `snake_case` id, tests next to its code, and a row in [`docs/PLUGINS.md`](docs/PLUGINS.md).
- **User-facing text.** Every string a user sees goes through the localization layer (`phoecord-i18n`, Fluent: `crates/phoecord-i18n/i18n/<lang>` for the app, `crates/phoecord-plugins/i18n/<lang>` for plugins). English (`en`) is the source language and Russian (`ru`) must be complete: `scripts/check_i18n.py` fails when a key has no Russian translation. Polish (`pl`), Spanish (`es`) and Turkish (`tr`) may be partial: a missing key falls back to English.
- **Plugin catalog.** A community WASM plugin is listed in [`catalog/plugins.json`](catalog/plugins.json) by pull request, with the SHA-256 of its release file; how, and what the review looks at: [`catalog/README.md`](catalog/README.md).
- **License.** PhoeCord is GPL-3.0-or-later ([`LICENSE`](LICENSE), [`NOTICE`](NOTICE)); by contributing you license your work under it. The plugin SDK and templates are MIT. Never remove the notices in [`LICENSES/`](LICENSES/).

## What not to send

- Discord tokens, `ca.key`, `ca.pem`, traffic dumps with personal data, Discord client binaries or disassembled pieces of them.

Problems go into [Issues](https://github.com/Nanda070/phoecord/issues). Leaks of personal data or secrets, and vulnerabilities, go privately, never into an issue: [DM `nandak070` on Discord](https://discord.com/users/1219803151180370021) (user ID `1219803151180370021`), see [`SECURITY.md`](SECURITY.md).
