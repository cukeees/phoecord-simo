# Governance, access and secrets

Checked against code: the secrets table and the CI paragraph against `.github/workflows` on 2026-12-16 (`6e153f15`); file paths and names by script on 2026-12-12 (0.10.4); the text in full at `a965f75`, 23.11.2026.

## Team

| Who | Role | Discord | Telegram |
|:---|:---|:---|:---|
| **Nanda** | Project lead | `nandak070` | [@nanda070](https://t.me/nanda070) |

Copyright holder: **Cheterin Group** (see [`NOTICE`](../NOTICE)). License: GPL-3.0-or-later ([`LICENSE`](../LICENSE)); the plugin SDK, `wit/` and templates are MIT.

## Who decides what

- **Nanda** leads development: architecture, the Plugin API, task priorities, review and merging into `main`, releases, repository access.
- **Contributors** work through branches and Pull Requests ([`CONTRIBUTING.md`](../CONTRIBUTING.md)); plugins, tests, fixtures, docs and research are open to everyone. Every pull request is assigned to Nanda070 and goes through Nanda070's review (`.github/CODEOWNERS` and the `assign` workflow do this automatically).
- Disputed technical questions are decided by Nanda, recorded as a `Ruling:` line in the plan's ledger ([`_template/ruling.md`](_template/ruling.md)) and collected in [`DECISIONS.md`](DECISIONS.md).
- Changes to the CA, TLS, trust stores, the proxy and the loader always need the owner's review ([`SECURITY.md`](../SECURITY.md)).
- Every problem, bug and plugin idea: [Issues](https://github.com/Nanda070/phoecord/issues). Leaks of personal data or secrets, and vulnerabilities: privately, [DM `nandak070` on Discord](https://discord.com/users/1219803151180370021) (user ID `1219803151180370021`), per [`SECURITY.md`](../SECURITY.md).

## Secrets

**Values never go here.** A new key, access or storage place is added to this table in the same commit.

| Secret | Where | Who holds it | Who uses it |
|:---|:---|:---|:---|
| Local CA key (`ca.key`) of each user | The user's own PhoeCord data folder, owner-only permissions | Each user, never the project | The user's proxy |
| Dev console token (`dev-token`) | The user's own PhoeCord data folder, new at every proxy start, owner-only permissions on Unix | Each user, never the project | `phoecord dev console` against the user's own proxy (loopback only) |
| GitHub repository admin | GitHub account `Nanda070` | Nanda | Repository settings, secrets, releases |
| The user's Discord session header (`Authorization`) | In the proxy's memory only, never on disk | Each user, never the project | `Host::rest` (30 min TTL, dropped on 401) |
| `DISCORD_ISSUES_WEBHOOK` (a Discord channel webhook URL; never printed) | Repository settings → Secrets | Nanda | `.github/workflows/issue-feed.yml`: the issue feed to #new-issue |
| `DISCORD_BUILDS_WEBHOOK` (a Discord channel webhook URL; never printed) | Repository settings → Secrets | Nanda | `.github/workflows/discord-watch.yml`: the build watch's posts to #discord-builds; nothing is posted without it |
| Other GitHub Actions secrets | Repository settings → Secrets; none other than the two above | Nanda | CI |

The project never needs a Discord token: tests do not log in, and `selftest` runs without an account. A user's CA belongs to that user: the project never generates, collects or ships one. Releases are built only by CI.

A secret that reached the repository, a chat, a log or a screenshot counts as leaked: rotate it, do not just delete it.

| Leaked | What to do |
|:---|:---|
| A user's `ca.key` | `phoecord untrust`, delete the data folder, run again: a new CA is created. Only Discord domains were ever at risk |
| GitHub access | Revoke the token or remove the collaborator, review recent pushes and releases |

Tell Nanda right away in every case. Write access is granted and revoked by Nanda; when someone leaves, their access is revoked the same day.

## Releases

- **Who tags.** Only Nanda pushes release tags (`v<major>.<minor>.<patch>`, a `-` suffix such as `v0.5.0-rc.1` makes a prerelease). Contributors never push `v*` tags, to the main repository or to a fork.
- **Before the tag.** `[workspace.package] version` in `Cargo.toml` equals the tag without `v` (the release run stops otherwise, because installer names and `phoecord --version` come from it), and the release notes exist: `docs/releases/<version>.md` (a short, user-facing text; since 0.10.2) or, without it, a `## [<version>]` section in `docs/CHANGELOG.md`; the release run takes the first one it finds and links the full CHANGELOG.
- **What CI does.** `.github/workflows/release.yml` calls `package.yml`, which builds the CLI, the settings window and the loader once for Linux, Windows and macOS (Apple Silicon only since 0.10.1) and packs the installers and the archives (with `LICENSE`, `NOTICE`, `LICENSES/` and the terms) from the same files; then it writes one `SHA256SUMS` over every file and leaves the GitHub release as a draft with the unsigned-build note. The Windows archive `phoecord-<tag>-windows-x86_64.zip` (built by `scripts/package/windows-zip.sh`: `phoecord.exe`, `loader\version.dll`, the licences, no top folder, no installer, no window) is also the `app\` folder of PhoeCord Portable; its launcher matches `^phoecord-.*-windows-x86_64\.zip$`, so that name and layout do not change without a task in `Nanda070/phoecord-portable`. `release.yml` fails the release build if the zip lacks the two files and `SHA256SUMS` if it does not list a zip with that name; `scripts/sign-release.ps1` requires every asset to be listed in `SHA256SUMS`, so the owner's signature of `SHA256SUMS` covers the zip. To check a release: `minisign -Vm SHA256SUMS -p update-key.pub`, then `sha256sum -c SHA256SUMS --ignore-missing`, then `unzip -l phoecord-<tag>-windows-x86_64.zip` must show `phoecord.exe` and `loader/version.dll` at the root. It uses only `GITHUB_TOKEN`; no secrets. The dependencies a release restores from the Actions cache were compiled by a run on `main`: only such runs save them, and GitHub never lets a tag read a cache of a pull request or of another branch. A tag fails if `crates/phoecord-installer/update-key.pub` holds no key.
- **When to tag.** Tag once the release commit is on `main` and the required checks (rustfmt, generated docs, check / clippy / test on Ubuntu, Windows and macOS, MSRV) are green; do not wait for checks that are not required, such as a slow installer build: the tag run builds every installer again (owner, 2026-12-08). A push to main warms the release caches (`release.yml` without publishing), so the tag run is incremental.
- **Signing and publishing.** `scripts/sign-release.ps1 -Tag v<version>` is run on a trusted computer, not in CI: it downloads every file of the draft, checks each against `SHA256SUMS`, signs `SHA256SUMS` with the offline minisign key (trusted comment `phoecord <version>`), checks the signature with the committed public key, uploads `SHA256SUMS.minisig`, publishes and starts the site's rebuild (`pages.yml`), so its download buttons point at the new release. Installed copies accept only releases signed this way (audit A1, 2.4.6). The key is made once with `scripts/new-update-key.ps1`; the secret key is kept offline with a backup and never goes into the repository, GitHub secrets or CI. A lost key cuts installed copies off automatic updates until they are reinstalled by hand with a build that carries the new public key. A manual run (`workflow_dispatch`, dry run by default) builds everything and publishes nothing.
- **Announcing.** Every published release gets a short update in the community Discord (what changed, what is new, download links). The community bot posts it; nothing in this repository sends it (the release webhook workflow was removed 2026-11-27); the two workflows above post only the issue feed and the build watch's results. Write the `docs/CHANGELOG.md` section for readers: it is the source of that text.
- **Unsigned binaries.** No code signing of the binaries at any stage; only `SHA256SUMS` is signed, with minisign ([`DECISIONS.md`](DECISIONS.md)).

