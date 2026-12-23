# Simo's PhoeCord fork

A modified copy of [PhoeCord](https://github.com/Nanda070/phoecord) v1.5.6 (commit `6a8f6e6`), changed on
2026-12-24. Licensed GPL-3.0-or-later like the original (`LICENSE`, `NOTICE`, `LICENSES/`): if you give
builds to other people, give them this source too.

## What is different

- **No self-updating.** `SELF_UPDATE = false` in `crates/phoecord-installer/src/update.rs`. It never asks for,
  downloads or installs a new PhoeCord, and `[update] auto` in `config.toml` cannot turn that back on.
- **Own build.** `.github/workflows/build-windows.yml` replaces the project's workflows.
- `my-plugins.toml`: SilentTyping, FollowUser and MessageLogger, ready to import.

The first commit is the untouched original, so `git diff <first commit> HEAD` shows every change.

## Build

GitHub: **Actions**, **Build Windows installer**, **Run workflow**. Download `phoecord-windows-setup` from the
finished run.

On your own PC (Rust and Visual Studio Build Tools with "Desktop development with C++"):

    cargo build --release --locked -p phoecord-installer-gui -p phoecord-cli -p phoecord-loader
    cargo install cargo-packager --locked --version 0.11.8
    cd crates/phoecord-installer-gui
    cargo packager --release -f nsis

The setup is then in `target/packages`.

## Where to tweak

| What | File |
|---|---|
| Follow into voice | `crates/phoecord-plugins/src/follow_user.rs` |
| Deleted and edited messages; `RED` is the text colour | `crates/phoecord-plugins/src/message_logger.rs` |
| Hidden typing | `crates/phoecord-plugins/src/silent_typing.rs` |
| Settings and defaults of every plugin | `crates/phoecord-plugins/src/settings.rs` |
| Adding a plugin | `docs/PORTING_PLUGINS.md` |

Test plugins with `cargo test -p phoecord-plugins --lib follow_user` (or another name).

## Update by hand

    git remote add upstream https://github.com/Nanda070/phoecord
    git fetch upstream --tags
    git diff v1.5.6 <new tag>        # read what changed

Then bring the new version in and build again. Discord updates can stop the on-screen parts until you do.
