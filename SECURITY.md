# Security

PhoeCord sits between your Discord client and Discord's servers and decrypts that traffic on your computer. That is why the security bar here is higher than usual. One version is supported: the latest release and the `main` branch.

| Version | Supported |
|:---|:---|
| The [latest release](https://github.com/Nanda070/phoecord/releases/latest) and `main` | yes |
| Anything older | no: update to the latest release (installed copies do it themselves; 0.10.3 and older need one update by hand) |

## The local CA certificate

To read API and Gateway traffic, PhoeCord terminates TLS itself and shows the client a certificate from its own certificate authority (CA). How it works:

| | |
|:---|:---|
| **Where it is created** | On your computer, on first run (`phoecord setup`). There are no prebuilt keys in the repository or in releases |
| **Where it is sent** | Nowhere. Neither the key nor the certificate ever leaves your machine: no network, no telemetry, no developers. PhoeCord has no telemetry |
| **Uniqueness** | Every install has its own CA. A leak of one affects no one else |
| **What it can sign** | Only `discord.com`, `discordapp.com`, `discord.gg` and their subdomains, enforced by an X.509 name constraint. Even a leaked key cannot impersonate your bank, your mail or any other site |
| **Where it lives** | `ca.pem` and `ca.key` in PhoeCord's data folder. `ca.key` is written readable by its owner only |
| **Lifetime** | 10 years; delete and recreate it at any time |
| **How to remove it** | `phoecord untrust` removes the CA from the trust stores, then delete the data folder |

All other traffic (CDN, media, voice, other sites) goes through a plain tunnel: PhoeCord does not decrypt it. The proxy accepts connections from `127.0.0.1` only and refuses everything else.

## The loader (UI layer)

Status: the loader ships in releases and runs inside Discord Phoenix on Windows, Linux (since 1.0.0) and macOS on Apple Silicon (since 1.2.0). On Windows `phoecord launch --channel phoenix` starts the client and injects it (the early-access Phoenix is never changed on disk); for an older client that loads a `version.dll`, the setup puts it beside the client only on an explicit user command and `phoecord uninstall` removes it. On Linux `phoecord launch` preloads `libphoecord_loader.so` (`LD_PRELOAD`): it acts only inside `discord-phoenix`, reports to the proxy over a per-user Unix socket (folder `0700`, peer uid checked), and hooks the client's UI functions; the network stays with the proxy. On macOS `phoecord launch` makes a copy of Discord's Phoenix app in PhoeCord's data folder, re-signs that copy ad hoc and starts it with `libphoecord_loader.dylib` (`DYLD_INSERT_LIBRARIES`); Discord's own app is not changed, and the network stays with the proxy there too. Requirements the loader meets: it loads only plugins installed in PhoeCord's own folder and never downloads code from the network. When the plugins run inside the client (the in-process transport), the loader does what the proxy does otherwise: it keeps the `Authorization` header of each signed-in account's latest request in memory only, so that a plugin can call Discord's API as that account. When the account is known (the client's own request and its answer), the call uses that account's header or is refused when none has been seen. When nothing names the account (a click, a gateway event, a timer), PhoeCord picks one: by the channel or server, then the account that last opened a channel, then the one that connected last; a timer that no click or request set always runs as the one that connected last. With two accounts in one client that pick can be the wrong one of your own accounts. The header is never written to disk or logs and never given to a plugin.

**The IPC pipe is a local attack surface.** `phoecord run` / `launch` open the named pipe `\\.\pipe\phoecord-<user SID>`. Who can connect: only the Windows user who runs the proxy (a protected ACL with a single entry for that user's SID; no `Everyone`, no `SYSTEM`, no `Administrators`) and only from this computer (`PIPE_REJECT_REMOTE_CLIENTS`). What a connected process can do: tell the proxy about the client build (logged), read and write scalar keys of the `[loader]` table in `config.toml` (nothing else in the file), and use what the on-screen part of the plugins uses:

- **Act as you, through plugins that are on.** Click a plugin's menu entry or button, or use a plugin's window. MessageClickActions also turns a message click into a delete (of your own message, or of any message where you may manage messages), a Reply or an Edit. So such a process can make a plugin send its usual requests to Discord as you.
- **Read what plugins know.** Your account id, the list of plugins and the settings they offer, a server's owner and the data about it that plugins hold, the servers of your accounts with their roles and the names, nicknames, roles and avatar hashes of the members and users the name plugins have seen, member counts, the state of your call, profiles the client has loaded, the deleted and edited messages MessageLogger marks, translations, and the pictures plugins swap in.
- **Tell the proxy small facts.** Where Phoenix keeps its data, which of your own deleted messages the client kept, and that a translation was dismissed.

It cannot read the token. Every other process of the same user can do this too, as it could edit `config.toml` directly. When WhoReacted is on, a process of the same user can also ask for a known message id's reaction groups (emoji, counts and up to five user ids and avatar hashes per emoji). This can queue the plugin's normal rate-limited lookups for reactions the client has already loaded; the caller cannot supply a channel, emoji or API route. When AntiRickroll is on it can ask whether a known message id holds a rickroll link (yes or no, whether one of your own filters matched, and the channel id; never the link or the text). When TimezoneDB is on it can ask for the clock of a known message id's author (their offset from UTC in minutes and the 12 or 24 hour form; not who they are). That can queue the plugin's normal lookup of that author at the TimezoneDB service, two a second at most, and for `zone.get` only for the author of a message the client has already loaded. For the "Local time" entry of a user's context menu the caller names the user (`zone.user.get`), so a process of the same user can make the plugin look up any user id there, under the same limits (64 waiting, two a second). When FakeNitro is on it can subscribe to the ids of the emoji and stickers found in received messages (message id, emoji or sticker id, animated or not; never names, links or text); while it is subscribed the plugin hides those links' embeds from Discord.

Lines over 64 KiB, bad JSON and unknown messages drop the connection; at most 64 connections are served. Known limits: another user of the same PC who creates the same pipe name first can make the loader talk to them instead of the proxy; the proxy then reports that it could not create the pipe.

## Automatic updates

An installed PhoeCord updates itself from this repository's GitHub Releases (task 2.4.5):

| | |
|:---|:---|
| **What it contacts** | At most once an hour: `api.github.com` (the release list; `github.com` when that is rate-limited) and, when a newer release is out, GitHub's download servers for one installer, `SHA256SUMS` and its signature `SHA256SUMS.minisig`. Nothing about you or your Discord account is sent; GitHub sees your IP address, as with any download |
| **What it accepts** | Only a published release (no drafts, no prereleases, no `-` tags) newer than the running one, only the installer for your kind of install, and only when `SHA256SUMS` carries PhoeCord's minisign signature for that version (checked with the public keys compiled into PhoeCord: `crates/phoecord-installer/update-key-2.pub`, used since 1.0.0, and `update-key.pub`, used up to 0.10.4) and the installer's SHA-256 matches its line in it. Anything missing, unsigned or different is refused and nothing is installed |
| **When it installs** | When you start Discord with PhoeCord's shortcut while no Discord is open, when the PhoeCord window or its background proxy starts, or in the background once Discord is closed; never in the middle of a session. The file is hashed again just before it runs |
| **Who can ship an update** | Only whoever holds the owner's offline signing key. CI never sees it: a release is built as a draft and published only after signing (`scripts/sign-release.ps1`). A compromised GitHub account or release cannot ship an update without the key (finding A1 of the audit below) |
| **What it does not protect against** | A stolen signing key. The installers themselves have no publisher certificate, so a file downloaded by hand is checked by you: against `SHA256SUMS`, and `SHA256SUMS` with `minisign -Vm SHA256SUMS -p update-key-2.pub` (`update-key.pub` for 0.10.4 and older; both are in `crates/phoecord-installer/`) |
| **How to turn it off** | Settings in the PhoeCord window, or `[update] auto = false` in `config.toml`. `phoecord upgrade` still checks when you ask |

## Your Discord session

To let plugins call Discord's API the way the client does (`Host::rest`), the proxy keeps the `Authorization` header of your own client's latest API request **in memory only**: never written to disk or logs, never handed to a plugin (plugins get only the answer), dropped after 30 minutes without client traffic or when Discord answers 401. Calls go only to the Discord API host your client uses. Outside calls (`Host::fetch`) never carry it.

## Third-party plugins

WASM plugins run in a sandbox with no access to files, network or the process, only through the host API, and only with the `rights` their `plugin.toml` lists (none by default). A plugin sees only the events its manifest subscribes to, and in them never the token, a password or another sign-in secret: a stand-in is in its place, and Discord still gets the real one. Each event has a time limit (50 ms soft with strikes, 1 s hard) and a 32 MiB memory limit. Native plugins are code with full rights: install them only from sources you trust.

## Audit (task 2.4.6)

Checked against code: `main` after PR #132, 2026-11-26. Scope: the CA, the proxy, the loader, the WASM sandbox, the updater. Each claim of this file was read against the code; the table lists what did not hold or deserves a note. Severity is for a single-user Windows or macOS desktop, PhoeCord's target.

| # | Area | Finding | Severity | Status |
|:--|:--|:--|:--|:--|
| A1 | Updates | An update is trusted if it is in a release of this repository and matches that release's `SHA256SUMS`. Both come from GitHub, so whoever controls the repository or one maintainer's account can ship code to every install with automatic updates on. | High | **Fixed** (owner's ruling, 2026-11-26): `SHA256SUMS` is signed with the owner's offline minisign (Ed25519) key, trusted comment `phoecord <version>`; the public key is compiled in (`update-key.pub`) and an update without a valid signature for its own version is refused (`update::verify_sums`). `release.yml` leaves a draft; the owner checks every file against `SHA256SUMS`, signs and publishes with `scripts/sign-release.ps1`. The key was made on the owner's computer on 2026-11-26 (key ID `CC88851881F300F5`); the public key is committed |
| A2 | CA | `ca.key` and `dev-token` are written owner-only (`0600`) on Unix. On Windows they get the ACL of the data folder in the user's profile: that user, `SYSTEM` and `Administrators`, which can read anything of the user anyway. | Medium | Accepted; documented here. Tightening the ACL needs Win32 calls outside the loader (`unsafe`), against the rules |
| A3 | CA | On Unix, `0600` was only applied when the file was created; a `ca.key` or `dev-token` already there kept its old bits. | Low | Fixed: the bits are set on every write |
| A4 | Proxy | `Host::rest` refused `..` and `%2e%2e` in a route but not `.%2e`, `%2e.` or `%2e`, so a plugin could send the user's session to a non-API path on the same Discord host. | Low | Fixed: a dot segment in any spelling is refused; tests added |
| A5 | Loader | Two `unsafe { mem::zeroed() }` in `inject.rs` had no `// SAFETY:` comment (repository rule). Both were sound. | Info | Fixed |
| A6 | Proxy | Any process on this computer can use the proxy as a `CONNECT` tunnel to any host and port, including other local services. | Low | Accepted: only loopback peers are served, and such a process can open those connections itself. Nothing is decrypted outside `intercept` |
| A7 | Proxy | JSON request bodies and `/interactions` multipart bodies are read whole without a size cap (message bodies with files: 64 MiB, then streamed). | Low | Accepted: only the local client sends them |
| A8 | Plugins | `Host::fetch` does not look at what a host resolves to, so a plugin's own listed host could resolve to `127.0.0.1`. | Info | Accepted: only `https://` on port 443, no redirects, no credentials or cookies, 16 MB answers (5 MB at the time of the audit); a local service would also need TLS on 443 |

Verified and holding:

- **CA**: key made locally with `rcgen`; the CA is `pathlen:0` with an X.509 name constraint to `discord.com`, `discordapp.com`, `discord.gg`; leaves are made only for hosts the proxy intercepts (`CONNECT` to port 443 of an `intercept` host) and live 90 days in memory; `uninstall` removes the trust entry and both files (tests in `phoecord-installer::uninstall`).
- **Proxy**: loopback peers only (test); everything outside `intercept` is a byte-for-byte tunnel (test); hop-by-hop headers are stripped both ways; the dev console needs a 256-bit random token from a file only the user can read, compared in constant time; the client's `Authorization` stays in memory, goes only to the client's own API host, never to `fetch`.
- **Loader**: the real `version.dll` is loaded by its full system path (no search-order hijack); every `unsafe` block has a `// SAFETY:` comment; the hook entry points run under the panic guard; the `send` detour reads client memory through `ReadProcessMemory`, so a wrong layout is a refused read, not a crash; `unsafe` appears in no other crate.
- **WASM**: no WASI imports are linked, only PhoeCord's own host interface; every host call checks its right; events are filtered by the manifest; 50 ms soft (strikes) and 1 s hard limits by epoch interruption; 32 MiB of memory per plugin.

With A1 fixed, the secret key password-protected and backed up offline (2026-11-26), 2.4.6 is closed.

## Where to report

| What | Where |
|:---|:---|
| Any problem: a bug, a crash, a broken plugin, a question, an idea | [Issues](https://github.com/Nanda070/phoecord/issues) of this repository |
| A **leak of personal data or other secret information** (tokens, `ca.key`, messages, IDs, traffic), or a vulnerability that could cause one | **Privately only:** [DM `nandak070` on Discord](https://discord.com/users/1219803151180370021) (user ID `1219803151180370021`) |

**Never put a leak or a vulnerability into a public issue, a pull request or a public channel.** If you already did, tell Nanda in a DM at once so it can be removed and the secret rotated.

In a private report, describe what you found, how to reproduce it and what it affects. We reply within 72 hours and agree on a fix timeline separately. Until it is fixed, do not disclose it.

## What counts as a vulnerability

- The CA signs anything outside Discord's domains, or the name constraint can be bypassed.
- The CA key, a Discord token or traffic contents leave the computer or are readable by other users of the system.
- The proxy accepts connections from anywhere but `127.0.0.1`, or decrypts hosts outside the `intercept` list.
- A WASM plugin escapes the sandbox or receives events it did not subscribe to.
- The loader loads code the user did not install (DLL hijacking through PhoeCord).

## Team rules

- Never commit tokens, `ca.key`, `ca.pem`, traffic dumps or `.env` files. Where secrets live: [`docs/GOVERNANCE.md`](docs/GOVERNANCE.md#secrets).
- Changes to `crates/phoecord-proxy/src/ca.rs`, `trust.rs`, the proxy and `phoecord-loader` are reviewed by the owners.
- A secret leaked? Tell Nanda right away.
