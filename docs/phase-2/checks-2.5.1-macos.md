# Checks run for task 2.5.1 (macOS)

Run 2026-12-06 (17:38–17:56 UTC) by ctyzc on a MacBook Air: **macOS 27.0.1 (build 26A434), Apple M2 (Apple Silicon, arm64), PhoeCord 0.9.1** (the release `.dmg`, `PhoeCord_0.9.1_aarch64.dmg`; `phoecord --version` → `phoecord 0.9.1`). Discord: the Electron Stable client, `app-0.0.425` (Electron 44.11.5). Every check below ran on this one machine with these versions. The Intel `.dmg` (`_x64.dmg`) was not run: no Intel Mac.

Nothing was written to the Discord account: no message, reaction or settings change; Discord was only opened and left to load. `config.toml` is byte-identical to the one setup wrote (checked with `diff` after check 4); no theme was touched. The 2.5.1 row in `README.md` stays open; each check below is one item taken out of it.

## 1. Install from the release `.dmg` (2.4.5, 2.4.8) — PASS

Download: `PhoeCord_0.9.1_aarch64.dmg` from the v0.9.1 release; `shasum -a 256 -c SHA256SUMS --ignore-missing` → `OK`; `minisign -Vm SHA256SUMS -p crates/phoecord-installer/update-key.pub` → `Signature and comment signature verified`, `Trusted comment: phoecord 0.9.1`. The file was fetched with `gh`, so the `.dmg` was given the `com.apple.quarantine` flag by hand to match a browser download; the volume then mounted with the `quarantine` option and Finder's copy of the app carried the flag.

The bundle: `codesign -dv` → `Signature=adhoc`, `flags=0x2(adhoc)`, `TeamIdentifier=not set`, identifier `dev.phoecord.installer`; `codesign --verify --deep --strict` passes; `spctl -a -vv` → `rejected` (expected without a Developer ID).

Saw, after dragging `PhoeCord.app` to Applications in Finder and double-clicking it: a dialog **"PhoeCord" Not Opened — Apple could not verify "PhoeCord" is free of malware that may harm your Mac or compromise your privacy.** with **Done** / **Move to Bin**. After **Done**, System Settings → Privacy & Security → **Open Anyway** (password) opened the PhoeCord window ("Welcome to PhoeCord", step 1 of 4), running from `/Applications/PhoeCord.app/Contents/MacOS/phoecord-installer`.

0.5.1 fixes: no "PhoeCord is damaged and can't be opened" at any point. No "Operation not permitted", `installer.db` or "Installation paused" during check 3: Discord opened through PhoeCord in 3–5 s and loaded normally, and `launch.log` has no error line (Discord's own log folder could not be read from the shell, because macOS denies access to `~/Library/Application Support/discord` to other apps, so that part rests on what was seen on screen).

Notes:
- The dialog's wording on macOS 27 is "Apple could not verify…", not "unidentified developer", and it has no **Open** button: the only way through is **Open Anyway** in Privacy & Security. RUNBOOK §3b ("unidentified developer", **Open Anyway**) matches the path; RUNBOOK §3d ("right-click, **Open**") describes the bypass Apple removed in macOS 15 (not tried here). See bug 1.
- A first attempt copied the app into Applications with `ditto` instead of Finder; macOS then started it from an App Translocation path (`/private/var/folders/…/AppTranslocation/…/PhoeCord.app`). The window was closed before setup, the copy removed and the app installed again by dragging in Finder, which runs it from `/Applications`. Setup from a translocated copy was not tried (see "Not run").

## 2. Setup: the certificate is trusted, the proxy starts at login — PASS

Done in the window: Get started → Discord (Stable) → terms accepted → install; macOS asked for the password to trust the certificate. The window then showed "PhoeCord is ready", "PhoeCord is running", "Version 0.9.1". `install.log`:

```
{"step":"file","path":".../phoecord/terms-accepted"}
{"step":"file","path":".../phoecord/ca.pem"}
{"step":"file","path":".../phoecord/ca.key"}
{"step":"ca_trusted","ca_pem":".../phoecord/ca.pem","fingerprint":"a602796d…5ee5ea8cb"}
{"step":"file","path":"/Users/…/Library/LaunchAgents/dev.phoecord.proxy.plist"}
{"step":"launch_agent","label":"dev.phoecord.proxy","plist":".../dev.phoecord.proxy.plist"}
```

Certificate: `security find-certificate -c PhoeCord` finds "PhoeCord local CA (this computer only)" in the login keychain with the same SHA-256 as `install.log`; `security verify-cert -c ca.pem` → `certificate verification successful`; `security dump-trust-settings` lists it with an empty trust-settings list (trusted as a root for all uses). Apple's `/usr/bin/curl`, which uses the system trust store, reached `https://discord.com` through the proxy **without** `--cacert` (check 3), so the CA is trusted system-wide.

Proxy at login: `~/Library/LaunchAgents/dev.phoecord.proxy.plist` runs `/Applications/PhoeCord.app/Contents/MacOS/phoecord run` with `RunAtLoad` and `KeepAlive`. `launchctl print gui/<uid>/dev.phoecord.proxy` → `state = running`, parent pid 1, listening on `127.0.0.1:18463`. To stand in for a login, the agent was unloaded and loaded again (`launchctl bootout` then `launchctl bootstrap gui/<uid> …plist`, which is what launchd does with the folder at login): the proxy came back by itself (new pid) and listened on 18463 again. A real log-out and log-in was not done (see "Not run").

## 3. Today's Discord (Electron) through PhoeCord — PASS

Discord was quit by hand, then started with **Open Discord** in the PhoeCord window. `launch.log` (`~/Library/Application Support/phoecord/launch.log`), whole file:

```
A PhoeCord proxy (version 0.9.1) already runs on 127.0.0.1:18463; starting Discord through it.
```

Process: `…/discord/app-0.0.425/Discord.app/Contents/MacOS/Discord --proxy-server=http://127.0.0.1:18463`. `lsof -iTCP:18463`: 13 connections from `Discord` (main process and its network helper) to the proxy, held by the `phoecord run` the LaunchAgent started.

NoTrack acting on Discord's own traffic: `phoecord dev console` attached for 45 s while Discord sat idle (`Attached to PhoeCord 0.9.1 at 127.0.0.1:18463, 94 plugins`) and printed 15 lines like:

```
17:55:24.480  rest_request  POST /science -> no_track: reply 204 (1µs)
17:55:33.226  rest_request  POST /science -> no_track: reply 204 (0µs)
```

NoTrack by hand, `POST https://discord.com/api/v9/<route>` through `127.0.0.1:18463`, JSON body `{"events":[]}`, no token:

| `no_track` | `/science` | `/track` | `/metrics` |
|:---|:---|:---|:---|
| on | 204 | 204 | 204 |
| off (`phoecord disable no_track`) | **401** | 400 | — |
| on again (`phoecord enable no_track`) | 204 | 204 | — |

With NoTrack off, Discord itself answers: `/science` with 401 (no token sent), `/track` with 400. The task text expects 400 for `/science`; 401 is Discord's answer to an unauthenticated call and still shows the request went through unanswered by the plugin. Same proxy pid (3823) before and after both switches.

`phoecord selftest` (no login): `✓ REST: discord.com intercepted, local CA accepted, API reachable`, HELLO round-tripped on all six gateway encodings (json/etf × none/zlib-stream/zstd-stream), `all checks passed`.

## 4. The CLI on macOS — PASS for `plugins`, `enable`, `disable`; PARTIAL for `check`

The CLI used is the one inside the app: `/Applications/PhoeCord.app/Contents/MacOS/phoecord` (setup does not put `phoecord` on `PATH`; see bug 3).

- `phoecord plugins`: the list prints, `on   no_track …` first, everything else `off`.
- `phoecord disable no_track` → `no_track: off`; 2 s later `/science` through the proxy gives 401 (check 3) with the same proxy pid. `phoecord enable no_track` → `no_track: on`; 2 s later 204 again. Applies without a restart. `config.toml` afterwards is identical to the one before.
- `phoecord paths`: config, CA and plugins under `~/Library/Application Support/phoecord/`, language `en (OS language)`.
- `phoecord check <exe>`: runs, but there is nothing on macOS it can check. `phoecord check "/Applications/Discord.app/Contents/MacOS/Discord"` (and the `app-0.0.425` binary, and `--no-addresses`) → `error: cannot check … against signatures: invalid PE: no MZ header`, exit 1. Signatures exist only for Windows Phoenix (PE), and there is no macOS Phoenix support to check (check 5). `phoecord check` with no argument prints clap's usage error.

## 5. Desktop Phoenix on macOS — NOT RUN (Discord has a macOS build; PhoeCord 0.9.1 has no macOS path)

Discord's development CDN serves macOS packages next to the Windows one PhoeCord uses (HEAD requests only, nothing downloaded):

| `…/distro/phoenix/development/<platform>/2.0.1/full.distro` | HTTP | size | last-modified |
|:---|:---|:---|:---|
| `win/x64` (in `signatures/discord.json`) | 200 | 230 508 740 | 2026-12-03 01:23:10 |
| `osx/arm64` | 200 | 305 177 561 | 2026-12-03 01:22:27 |
| `osx/x64` | 200 | 334 514 986 | 2026-12-03 01:22:43 |
| `linux/x64` | 200 | 349 559 900 | 2026-12-03 01:22:36 |

So a macOS build exists (development channel, same date as the Windows 0.1.0.2498 package), but it was not run: `signatures/discord.json` has no macOS distro, `discover.rs` looks for Phoenix only under `%LOCALAPPDATA%\DiscordPhoenix` (`phoenix_at`, Windows), the loader is a Windows `version.dll`, and `phoecord check` reads PE files only. Running it would mean unpacking the `.distro` by hand and signing in to a client PhoeCord does not know, past Phoenix's access gate. Left for whoever adds macOS Phoenix (2.1.3, 2.1.4).

## Not run (reason)
- The Intel `.dmg`: no Intel Mac.
- A real log-out/log-in or reboot for the LaunchAgent: emulated with `launchctl bootout`/`bootstrap` (check 2).
- Setup from an App-Translocated copy (app started from where it was copied without Finder): would the LaunchAgent point at the temporary path? Not tried.
- Network plugins that act on writes (ClearURLs, SilentTyping, and others that change what the user sends): need a write, skipped.
- Discord's own updater log: macOS denies the shell access to `~/Library/Application Support/discord`.

## Bugs found (not fixed)
1. RUNBOOK §3d says macOS Gatekeeper "blocks the first start (right-click, **Open**)". On recent macOS the dialog is "Apple could not verify…" with only **Done** / **Move to Bin**, and Apple removed the right-click → Open bypass in macOS 15 (not tried here); the way through is **Open Anyway** in Privacy & Security (as §3b says). Doc only.
2. The proxy started by the LaunchAgent logs nowhere: the plist has no `StandardOutPath` / `StandardErrorPath`, and `launch.log` holds one line per launch. On macOS the only way to see what the running proxy does is `phoecord dev console`.
3. `phoecord` is not on `PATH` after installing the `.dmg` and running setup; the CLI is `/Applications/PhoeCord.app/Contents/MacOS/phoecord`, which RUNBOOK §0 does not mention.
4. `phoecord check` on macOS can only refuse (`invalid PE: no MZ header`): fine while Phoenix is Windows-only, but nothing tells a macOS user that, and Discord now ships macOS Phoenix packages (check 5).
