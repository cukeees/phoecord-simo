# Bypass: live test on a normal network before a release

A part of [`BYPASS.md`](BYPASS.md) (experimental). On a network that does not block Discord the ladder settles on `direct`, so parts C and D make it take the other steps by hand. This shows that nothing breaks and that everything is put back. It does not show that a block is passed: that is what [`BYPASS-TESTERS.md`](BYPASS-TESTERS.md) is for.

Windows 11, Discord Phoenix, about 40 minutes. Not run yet.

**Where to look.** All in `%LOCALAPPDATA%\PhoeCord`:

- `report` in `bypass-status.json`: `HH:MM:SS <line>` in UTC. With verbose logs on, `proxy.log` has the same lines after `bypass: `.
- `loader.log`: the lines with `voice flow:`.

Below, **R** is a line of the report and **L** a line of `loader.log`. Where a number or a name differs, it stands in `<…>`.

## A. Off means off

| # | Do | Expect |
|:---|:---|:---|
| A1 | A fresh config, bypass never switched on. Open Discord, join a call | No L line. No `bypass-status.json`. `sc query PhoeCordFlow`: the service does not exist |

## B. Without a driver, nothing blocked

| # | Do | Expect |
|:---|:---|:---|
| B1 | Switch the bypass on, **Without a driver**. Close Discord, open it from the window | R `PhoeCord <version> on windows x86_64, <date>, times are UTC`, `settings: mode light, driver not allowed, pause for games on, picked again <n> times`, `tried direct (<n> s): login works, chat works, media works`, `now Working, step direct, voice direct`. L `voice flow: waiting for discord_media_core.dll`. The tab: **Discord answers**. Discord starts no slower than before by more than a second or two |
| B2 | Join a voice call, talk for two minutes with someone who listens | L `voice flow: in discord_media_core.dll` once, then `voice flow: the voice server answers`. R `voice with direct: the server answers`. Sound both ways, no gaps. The tab: Voice **Works** |
| B3 | Sleep for ten minutes during the call, wake, wait a minute | Discord reconnects by itself. R either nothing new, or `a connection for chat died like a blocked one`, `now Checking`, `tried direct …`; `now Offline, …` is fine while the network comes back. The last line is `now Working, step direct, voice direct` within a minute. No `tried record` once the network is back |
| B4 | Switch a VPN on, wait 15 seconds, then off again | R `a network that is new` (the second time `… known from before`), `tried direct …`, `now Working, step direct, voice direct` for each change. Chat comes back both times |
| B5 | Unplug the network for a minute, plug it in | If a check ran meanwhile: R `tried direct (<n> s): login …; nothing else answers either: no internet`, `now Offline, …`. Never `now Failed`. Within a minute after plugging in: `now Working, …` |
| B6 | In a call, switch the bypass off | R `settings: mode off, …`, `now Off`. The call goes on without a gap. The tab: **Off**. No new R line afterwards, also in the next call |

## C. The light steps by hand

With the bypass **off**, open `bypass-networks.json` (this network is the entry with the newest `at`) and change that entry, then switch the bypass on.

| # | Change | Expect |
|:---|:---|:---|
| C1 | `"step": {"step": "light", "name": "record"}, "voice": {"step": "light", "name": "steam"}` | R `tried record (<n> s): login works, chat works, media works`, `now Working, step record, voice steam`. L `voice flow: fakes "steam"` (the loader is in only if the bypass was on when Discord started). Chat, pictures and an upload of 20 MB work |
| C2 | Join a call | L `voice flow: the voice server answers`, R `voice with steam: the server answers`. Sound both ways |
| C3 | In the call, switch the bypass off | L `voice flow: no fakes` within some 3 seconds, R `now Off`. The call goes on |
| C4 | The same with `"name": "disorder"` and `"name": "oob"` for `step` | R `tried <name> …: login works, chat works, media works`. If one fails here, it is too rough for this network: write down the line |
| C5 | **Pick again** | R `settings: …, picked again <n + 1> times`, `tried direct …`, `now Working, step direct, voice direct` |

## D. Flow by hand

| # | Do | Expect |
|:---|:---|:---|
| D1 | **Download Flow**, **Download and install** | One administrator question. The Flow card: installed, with the version, not running now. **How far to go** is on **All the way, with Flow**. R `settings: mode auto, driver allowed, …`. Nothing of Flow runs: `sc query WinDivert` finds no running driver, because `direct` works |
| D2 | Bypass off; in the network's entry `"step": {"step": "flow", "name": "TR1"}`, `voice` removed; bypass on | R `tried flow TR1 (<n> s): login works, chat works, media works`, `now Working, step flow TR1, voice flow TR1`. `winws2.exe` runs |
| D3 | Join a call, talk for two minutes; browse other sites, a big download beside it | R `voice with flow TR1: the server answers`. Sound both ways; other sites and the download are as fast as before |
| D4 | Sleep for ten minutes in the call, wake | R perhaps `flow: Alive("TR1"): …` and `now Checking`; within a minute `now Working, step flow TR1, voice flow TR1` |
| D5 | VPN on, then off | R `a network that is new`, `tried direct …`, `now Working, step direct, voice direct`, `winws2.exe` is gone; back on the first network `… known from before` and `tried flow TR1 …` |
| D6 | Turn on **Pause Flow while Valorant or FACEIT runs** (off by default), start Valorant (or FACEIT), then close it | R `now PausedForGame, step flow TR1, voice none`, `winws2.exe` is gone and `sc query WinDivert` finds no running driver before the game's anti-cheat complains; the game starts. After closing it: `tried flow TR1 …`, `now Working, …` |
| D7 | In a call, switch the bypass off | R `settings: mode off, …`, `now Off`. `winws2.exe` is gone at once, the `PhoeCordFlow` service stops within a minute. The call goes on, or reconnects once: write down which |
| D8 | Bypass on again, end `phoecord.exe` in Task Manager | `winws2.exe` and the driver are gone within seconds |
| D9 | **Remove** | One administrator question. `sc query PhoeCordFlow` and `sc query WinDivert`: do not exist. No `PhoeCord Flow` folder in Program Files. R `settings: mode auto, driver not allowed, …`, never `flow <name>` in a `now` line after it |

## E. At the end

- `bypass-status.json` and `bypass-networks.json` hold no address, no network name and no account name: read them through once.
- Uninstall PhoeCord: both files are gone, and so is everything of Flow.
- Write the results here or into the release's checks: date, build, Discord's version, what differed.
