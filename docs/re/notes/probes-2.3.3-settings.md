# 2.3.3 settings page probe, for Nanda (from ken, 2026-11-27)

ken's account gets "This app isn't available for your account" on Phoenix, so the UI part of this probe cannot run on his machine. It is ready to run on yours, with the reference mod past the account screen as for 2.3.5/2.3.11.

## What it does

An inline detour on the user settings section render (RVA `0x0010e06a` on 0.1.0.2208, the function in `ken-live-2026-11-26.md` §2.3.3). The entry saves `rcx`, `rdx`, `r8`, `r9`, calls a logger and tail-jumps to the original, so stack arguments are untouched. The logger writes a `SPROBE` line to `loader.log` only when the *shape* of the arguments changes: for `rcx`, `rdx`, `r8`, `r9` and stack args 5–7, its class (`img`, `heap`, small number) and, for a heap pointer, the classes of its first 12 words. It never reads text out of client memory (no email, no token in the log). At most 300 lines; a `SPROBE calls N` line every 2000 calls shows how often the render runs.

- Pattern (48 bytes, unique in `.text` of 0.1.0.2208, no RIP-relative operand in the first instructions): in `settings_probe.rs`, `PATTERN`.
- Checked on ken's machine: installs at the expected RVA, client keeps running; it never fired because the settings cannot be opened behind the account screen.

## How to run

1. On a branch from `main` of phoecord: copy `settings_probe.rs` to `crates/phoecord-loader/src/hooks/`, apply `entry-and-mod.patch` (`git apply`). Not for commit.
2. `cargo build --release -p phoecord-loader -p phoecord-cli`, copy `target/release/phoecord_loader.dll` to `target/release/version.dll`.
3. `target/release/phoecord.exe launch --channel phoenix --also-inject <the reference mod dll>`; check `loader.log` for `SPROBE: install at rva 0x10e06a: Ok(())`.
4. Open User Settings and go through pages, about 3 s each, coming back to **Advanced** (the Developer Mode page) at least twice from different pages, e.g. My Account → Appearance → Advanced → Notifications → Advanced → Language → Advanced. Toggle Developer Mode once and back. Note the order.
5. Send ken the `SPROBE` lines and the page order.

## What we want from it

Which argument (or word under it) holds the page value of `nav::settings::user::view`, and its value for Advanced. Next step after that (ken's): append one string element to the section's output `Div` on that page only, then draw the 2.3.3 `Page` with the Mana builders.

## Two questions for you (owner calls)

1. **Package install/remove from the Phoenix tab.** `phoecord-catalog::Store` (stage → rights → commit/remove) depends on `phoecord-proxy` (hyper, rustls) and `ureq`: too heavy for the loader DLL. (a) Move `Store` into a light crate without the proxy dependency, install from a local path only in the tab (no downloads); (b) the tab asks the `phoecord` process to install (pipe, or `phoecord install --yes PATH`). ken recommends (a).
2. **In-process `Network`** (`Host::rest` / `Host::fetch`, 2.2.7). Reading the client's request headers is done (PR #176, `abi::read_headers`, checked live), so the session for `rest` can be built in-process. What is left is an HTTPS client inside the DLL (`ureq` + rustls, adds size). OK to add it to the loader, or keep `rest` / `fetch` proxy-only for v1?
