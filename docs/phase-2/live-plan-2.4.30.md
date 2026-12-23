# 2.4.30 live test plan (PR #444, PR #446)

Run on main + #444 + #446. Part B (side by side) is the main run; part A's T1 and T3 lines apply to it too.

## Part A: gate-only and the picker (#444)

```text
LIVE TEST PLAN: 2.4.30 fast path (PR #444, branch nanda/port-2-0-3-76920d)

Build: main + this PR (`cargo build --release -p phoecord-loader -p phoecord-cli -p phoecord-installer-gui`); deploy phoecord.exe, loader\version.dll and the app as usual. No config changes are needed: `[phoenix] gate_only` defaults to `auto`.

FROM THE APP WINDOW: yes, both can be tested there. The picker is the Install tab's "Discord build" card ("Other Discord builds", then "Install", then "Install now"; "Go back to 0.1.0.2498"). Gate-only is Settings › "Gate-only start" (Automatic / Always / Never) plus the app's "Open Discord", which runs `phoecord launch --channel phoenix`, so gate-only applies to it the same way. The console line then goes to <data>\launch.log.

WHAT TO RUN: plain `D:\PhoeCordTest\phoecord.exe launch --channel phoenix` (auto) is the main check, T3. `--gate-only` is the forced variant, T5.

SWAP BY HAND (instead of the app's picker, if preferred). Discord closed, PowerShell:
  $u = "https://development.dl2.discordapp.net/distro/phoenix/development/win/x64/2.0.101081/full.distro"
  Invoke-WebRequest $u -OutFile "$env:TEMP\phx-2.0.101081.distro"
  (Get-FileHash "$env:TEMP\phx-2.0.101081.distro" -Algorithm SHA256).Hash
     # must be D342F6CFEE78D3D3738AD62A7FAB8AB1E132C4B15D00ADB9F7ED52AE179B0614
  python -c "import brotli,tarfile,io,sys;t=tarfile.open(fileobj=io.BytesIO(brotli.decompress(open(sys.argv[1],'rb').read())));[t.extract(m,sys.argv[2]) for m in t.getmembers() if m.name.startswith('files/') and '..' not in m.name]" "$env:TEMP\phx-2.0.101081.distro" "$env:TEMP\phx-2.0.101081"
  Rename-Item "$env:LOCALAPPDATA\DiscordPhoenix\app" app-2498
  Move-Item "$env:TEMP\phx-2.0.101081\files" "$env:LOCALAPPDATA\DiscordPhoenix\app"
RESTORE BY HAND: close Discord (by path only: Get-Process | ? Path -like "*DiscordPhoenix\app\*" | Stop-Process), then
  Remove-Item -Recurse "$env:LOCALAPPDATA\DiscordPhoenix\app"; Rename-Item "$env:LOCALAPPDATA\DiscordPhoenix\app-2498" app
 and run T1 again. access-gate.json and locators.json in %LOCALAPPDATA%\PhoeCord are keyed by build, so they need no cleanup.

T1. 2498 is unchanged (regression check, do it first)
 - With 0.1.0.2498 installed: `D:\PhoeCordTest\phoecord.exe launch --channel phoenix`.
 - PASS: a normal full start. The console shows the usual "Discord Phoenix: in-process…" or "through the PhoeCord proxy…" line, NOT "gate-only". loader.log has no "gate-only" line, PhoeCord's settings pages and plugins are there, and "access_gate: …" is logged as before (rva 0x737cd8d).

T2. Build picker (app, Install tab)
 - Open the app's Install tab and find the "Discord build" card (Phoenix is found).
 - PASS: under "Other Discord builds" it lists PTB 2.0.101230 (~201 MB), Canary 2.0.101257 and Development 2.0.101081 (~219 MB), each with a "Gate-only" pill. Stable is not listed (Discord has no Phoenix there). Each row has an "Install" button.
 - Click "Install" on **Development 2.0.101081**. PASS: a download with progress and speed, then "Unpacking", then a staged line with an "Install now" button (Discord closed). After "Install now", %LOCALAPPDATA%\DiscordPhoenix\app has DiscordDevelopment.exe and the card reads installed 2.0.101081 (not 2.0.35545.0).
   (2498 stays restorable: the "Go back to 0.1.0.2498" button, see T6.)

T3. Gate-only start on the new build (auto)
 - With 2.0.101081 installed: `D:\PhoeCordTest\phoecord.exe launch --channel phoenix`, or "Open Discord" in the app.
 - PASS, console: "Discord Phoenix: build 2.0.101081 has no PhoeCord signature table yet, so it starts gate-only (the access gate's bypass, no plugins). Run with --full to try every hook anyway". No proxy is started (nothing listens on 127.0.0.1:18463).
 - PASS, client: Discord opens and the access screen ("desktop_access_gate_blocked" page) does NOT appear. You land in the app signed in.
 - PASS, loader.log: "access_gate: …" with an rva (expected 0x63b9fb0 on 2.0.101081), then "phoecord-loader <ver> gate-only: only the access gate and the message alerts are hooked". There's no "structural …", "settings page", "full_ready" or transport line after it.
 - Expected: no PhoeCord settings section and no plugins in this mode.

T4. Ctrl+R keeps gate-only
 - In the gate-only client from T3, press Ctrl+R.
 - PASS: Discord restarts. loader.log shows a new "phoecord-loader … started" with "restart: Phoenix's own restart goes through D:\PhoeCordTest\phoecord.exe" (logged before the gate-only line), then the "access_gate: …" and "gate-only" lines again. The access screen does not come back.

T5. Forcing modes
 - `phoecord launch --channel phoenix --full` on 2.0.101081: no gate-only line. A full start is tried (missing hooks stay off). Only check that it starts or degrades without a crash; features are not expected to work.
 - `phoecord launch --channel phoenix --gate-only` on 2498: PASS, prints "Discord Phoenix: gate-only, the access gate's bypass and nothing else", with the loader.log gate-only line and no plugins.
 - App: Settings › "Gate-only start" offers Automatic / Always / Never. Pick "Never": config.toml gets `[phoenix] gate_only = "off"`, and the next plain launch on 2.0.101081 is full. Set it back to Automatic afterwards.

T6. Going back to 2498
 - With 2.0.101081 installed, the Install tab's card shows "Go back to 0.1.0.2498". Click it: it downloads, then "Install now" (Discord closed).
 - PASS: app\Discord.exe is 0.1.0.2498 again, DiscordDevelopment.exe is removed, and T1 passes again.

Optional, if time allows: T2 + T3 with PTB 2.0.101230 (exe DiscordPTB.exe, expected access-gate rva 0x63f1a99).

Logs: %LOCALAPPDATA%\PhoeCord\loader.log; the app's launch output is in <data>\launch.log.
```

## Part B: builds side by side (#446)

```text
LIVE TEST PLAN: side-by-side Discord builds (PR #446, stacked on #444; build main + #444 + this PR)

Start: 0.1.0.2498 installed in %LOCALAPPDATA%\DiscordPhoenix\app (as now). No config changes; [phoenix] gate_only = auto and build unset are the defaults. Close Discord before each "Start" (only one Phoenix runs at a time: app.lock).

S1. Keep the newest build beside 2498 (app)
 - Install tab → "Discord build" card → "Other Discord builds" → Development 2.0.101081 → "Install".
 - PASS: progress, then no "Install now" step. A new list "Builds on this PC" shows "Installed: 0.1.0.2498" (Supported pill, "default") and "Kept beside it: 2.0.101081" (Gate-only pill) with Start / Use by default / Remove. The Development row now says "kept on this PC".
 - PASS on disk: %LOCALAPPDATA%\DiscordPhoenix\app\Discord.exe is still 0.1.0.2498, and %LOCALAPPDATA%\DiscordPhoenix\phoecord-builds\2.0.101081\DiscordDevelopment.exe exists.

S2. Start 2498 from the list
 - "Start" on "Installed: 0.1.0.2498".
 - PASS: Discord 2498 opens with full PhoeCord (settings section, plugins). <data>\launch.log has the usual transport line and no "gate-only". loader.log has "phoecord-loader … started in …\DiscordPhoenix\app\Discord.exe" and no gate-only line.

S3. Start the newest from the list (close Discord first)
 - "Start" on "Kept beside it: 2.0.101081".
 - PASS: launch.log shows "Discord Phoenix: starting build 2.0.101081, kept beside the installed one", then "… build 2.0.101081 has no PhoeCord signature table yet, so it starts gate-only …". Discord opens with no access screen. loader.log: "started in …\DiscordPhoenix\phoecord-builds\2.0.101081\DiscordDevelopment.exe", "access_gate: …" (rva 0x63b9fb0), and "gate-only: only the access gate and the message alerts are hooked".
 - DATA CHECK: it opens signed in, with the same account as 2498 (shared %LOCALAPPDATA%\DiscordPhoenix).

S4. Ctrl+R stays on the same build
 - In the 2.0.101081 client press Ctrl+R. PASS: it comes back as 2.0.101081 (loader.log "started in …phoecord-builds\2.0.101081\…") and is still gate-only.

S5. Switch back and forth
 - Close Discord. "Start" 2498: PASS as in S2, **still signed in, settings intact**. This is the shared-data check: 2498 read the data after 2.0.x ran.
 - Close, "Start" 2.0.101081 again: PASS as in S3.
 - If 2498 misbehaves after 2.0.x (signed out, settings lost, crash on start): FAIL. Add `[phoenix]` `separate_data = true` to config.toml and repeat S3 and S5. Then 2.0.x uses …\phoecord-builds\2.0.101081\data and asks for sign-in once, and 2498 must stay fine.

S6. Default build
 - "Use by default" on 2.0.101081. PASS: config.toml has `[phoenix]` `build = "2.0.101081"`, and the row shows "default". The app's "Open Discord" and a plain `phoecord launch --channel phoenix` both start 2.0.101081 (gate-only).
 - "Use by default" on "Installed". PASS: `build` is gone from config.toml, and Open Discord starts 2498 again.

S7. CLI one-off
 - `D:\PhoeCordTest\phoecord.exe launch --channel phoenix --build 2.0.101081` → 2.0.101081 (S3's lines). `--build installed` → 2498.
 - `--build 9.9.9` → "build 9.9.9 is not kept beside the installed one (any more); starting the installed build", and 2498 starts.

S8. Remove
 - Discord closed: "Remove" on 2.0.101081. PASS: the row disappears, …\phoecord-builds\2.0.101081 is gone, and app\ (2498) is untouched. If it was the default, `build` is cleared from config.toml.
 - While that build runs, Remove shows "Could not change the builds: Discord 2.0.101081 is running".

Optional: S1 + S3 with PTB 2.0.101230 too (two kept builds side by side; DiscordPTB.exe, access-gate rva 0x63f1a99).

What it doesn't do: replace the installed build (that is still "Go back to <supported>" / the Older-verdict download, unchanged from #444).
```
