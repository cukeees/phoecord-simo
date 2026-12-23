# Reaching Discord on blocked networks (experimental)

Owner's rulings, 2026-12-22: built on [Flowseal's zapret-discord-youtube](https://github.com/Flowseal/zapret-discord-youtube) (MIT) and what it uses; Discord's traffic only, because a system-wide zapret keeps people out of Valorant; PhoeCord finds out by itself what works and climbs the ladder; a full off switch; a tab of its own in the setup window, marked as an experimental feature; no servers of our own and nothing paid. Off by default.

## The ladder

1. **Direct.** Discord answers: nothing is started.
2. **Light.** No driver, no administrator. TCP (sign-in, chat, media) goes through PhoeCord's proxy anyway: the proxy splits and reorders the start of a TLS connection (ByeDPI's methods, MIT). Voice: the loader sends Flowseal's fake packets from Discord's own UDP socket right before the voice server's discovery packet.
3. **Flow.** Flowseal's `winws2.exe`, WinDivert, fakes and strategies, cut down to Discord: its domains, `discord.media` and the voice ports. No YouTube, no game filter, no general IP lists. Only with the user's leave (`driver = true`).

Voice and the rest climb separately: chat may work directly while voice needs Flow.

## Rules

- **Off means off:** nothing runs, nothing is checked, no service and no driver are left behind once the driver switch is turned off.
- **Nothing outside Discord changes.** No hosts file, DNS, `netsh` or proxy settings of Windows.
- **A check fails fast** (a few seconds) and tells "blocked" from "no internet" and "Discord is down": a neutral host is asked too. Only "blocked" climbs.
- **Memory per network.** The step that worked is tried first next time; after failures while running, the ladder starts over, with growing pauses, never in a tight loop.
- **Another tool runs** (winws, winws2, GoodbyeDPI, a foreign WinDivert user): PhoeCord starts no Flow and stops nothing that is not its own.
- **Games:** with the switch on (off by default, like everything on the tab; owner's ruling, 2026-12-22), Flow stops when Valorant or FACEIT starts and comes back after. Whether an anti-cheat accepts the driver is not promised.
- **An `upstream` proxy in the config wins:** the ladder stays off then.

## The light step for sign-in, chat and media

In the proxy (`crates/phoecord-proxy/src/bypass`), for Discord's hosts only and never through an `upstream` proxy. An in-process launch has no proxy, so with the bypass on the `auto` transport is the proxy.

| Recipe | What it does | Delay per connection |
|:---|:---|:---|
| `record` | two TLS records, cut inside the server's name | none |
| `split` | two packets, cut inside the name | about 10 ms |
| `record-split` | both, and the first byte in a packet of its own | about 20 ms |
| `disorder` | the first two bytes are lost on the way (TTL 1) and sent again after the rest | one retransmission |
| `record-disorder` | two records, the first one arrives last | one retransmission |
| `letters` | GoodbyeDPI-Turkey's set for ByeDPI: cuts after the name's first and third letter, the piece between them late | one retransmission |
| `oob`, `record-oob` | an urgent byte that the server's system drops and a simple filter reads as part of the name | about 10 to 20 ms |

- **DNS.** Turkish networks answer Discord's names with a block page's address (195.175.254.2, [OONI](https://explorer.ooni.org/findings/267640924000)) and cut the TLS connection as well. When the system's DNS lies and a true address could be had, the proxy resolves Discord's names over DNS-over-HTTPS (1.1.1.1, 8.8.8.8, 1.0.0.1, 8.8.4.4, 94.140.14.14, reached by address), and every step after that uses it, Flow included. The status shows `dns` or `dns+record`. Certificates are checked as always.
- **Sources for Turkey.** [GoodbyeDPI-Turkey](https://github.com/cagritaskn/GoodbyeDPI-Turkey) (Apache-2.0) and [SplitWire-Turkey](https://github.com/cagritaskn/SplitWire-Turkey) (MIT), read on 2026-12-22; ideas only, no code. SplitWire-Turkey reports that records work on Türk Telekom where packets alone do not.
- **A check** reads more than 32 KB for each part: Russian filters let a connection begin and freeze it after some 16 KB. When all parts fail, Microsoft's and Google's connectivity addresses are asked, then Discord's status page. What fails at the start of a climb is looked at once more, with more patience, before it counts: the network may be slow or just back.
- **Voice and DNS.** By Discord's voice protocol the server's address comes over the voice websocket (`*.discord.media`), which was seen going through the proxy, so its name is resolved there. What Discord connects to without the proxy (its updater before the client starts, error reports) still uses Windows' DNS.

## The light step for voice (Windows)

Read from 2.0.101989, on disk: the voice engine is `discord_media_core.dll`, loaded into Discord's own process (its log says so too; it can also run in `discord_media.exe`, where this step does nothing). It imports `sendto`, `WSASendMsg` and `recvfrom`, and nothing else that sends or receives. A connection starts with IP discovery: 74 bytes, type 1, length 70, from one or two sockets at once, repeated after 0.2, 0.4 and 0.8 s and then every second, for up to 10 s; the answer has type 2.

- The loader swaps those three slots in the engine's import table. Nobody else's sockets are touched, and every call of the engine's goes on as it was.
- Before each discovery packet, the fakes of the recipe in `voice_step` leave from the same socket to the same address. The recipes (`phoecord_bypass::VOICE_RECIPES`) are what Flowseal's strategies send for voice, with an ordinary TTL as there.
- With `voice_step` empty, `direct` or `flow` only the outcome is watched.
- **Works:** the server's answer. **Blocked:** five requests over three seconds with none, four seconds after the first. A connection that was already running when the step changed can only say "works". Told to the proxy (`voice.outcome`) once for each connection, also when it is the same again: after a new network or "Pick again" the ladder has forgotten the last one.
- `mode = "off"` at start: no hook and no thread. Turned on later: from Discord's next start. Turned off later: no more fakes within a second.

## The flow service (Windows)

`PhoeCordFlow` runs as SYSTEM, started on demand, never at boot. It is a way to administrator rights, so:

- Its files live in `%ProgramFiles%\PhoeCord Flow`, writable by administrators only, and are checked by hash before each start. Nothing in a user-writable folder is ever run or loaded.
- It takes a strategy's name, never a path or an argument (`phoecord_bypass::FlowRequest`). The pipe is for the signed-in user of this computer only, not for the network.
- When PhoeCord's connection closes (it quit or crashed), Flow stops and the driver is unloaded.
- Switching it on: one administrator question. Switching it off removes the service, the driver and the folder.

How to talk to it, what the driver sees, the strategies (also for Turkey) and the threat model: [`BYPASS-FLOW.md`](BYPASS-FLOW.md).

## Files and updates

Flow is not inside the installer, so that an antivirus that dislikes WinDivert never blocks PhoeCord itself. It is a file of its own in PhoeCord's release (`phoecord-flow-<version>.zip`), listed in the signed `SHA256SUMS`, fetched only when the user turns the driver on. The elevated part verifies signature and hashes again. PhoeCord never downloads anything from Flowseal's repository. The version in use is pinned in `packaging/flow/`, with the source, hashes and licences; the release build fetches it from there and stops when a file is gone or differs.

## Settings (`[bypass]`)

| Key | Default | Meaning |
|:---|:---|:---|
| `mode` | `"off"` | `off`, `light` (no driver), `auto` (all the way up) |
| `driver` | `false` | Flow and its driver are allowed |
| `pause_for_games` | `false` | stop Flow while Valorant or FACEIT runs |
| `pick` | `0` | raised by "Pick again" |

The proxy writes `bypass-status.json` for the setup window, and `bypass-networks.json` as its memory. `report` in the status file is the story in words (each step tried, how each part failed, voice, Flow): it survives a restart and the switch, and [`BYPASS-TESTERS.md`](BYPASS-TESTERS.md) says how to read it. No addresses and no network names in logs or in these files.
