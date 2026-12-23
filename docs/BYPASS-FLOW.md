# Flow: the service, its strategies and the threat model

A part of [`BYPASS.md`](BYPASS.md) (experimental, off by default, Windows x64 only). Code: `crates/phoecord-flow`, `crates/phoecord-installer/src/flow.rs`; data: `packaging/flow/`; the proof on a real Windows: the "Flow" workflow (`.github/workflows/flow.yml`, `scripts/package/flow-check.ps1`).

## Talking to it

1. Start the service `PhoeCordFlow` (`OpenService` with `SERVICE_START | SERVICE_QUERY_STATUS`, nothing more is allowed) and open `\\.\pipe\PhoeCordFlow` for reading and writing. The pipe is there a moment after the start: try for a few seconds.
2. There is **one** client at a time; a second gets `ERROR_PIPE_BUSY`. Keep the connection for as long as Flow is needed.
3. One JSON `FlowRequest` a line (at most 512 bytes), one `FlowReply` a line back. `strategies` is in every reply, in the order to try them.
4. `Start` answers once winws2 captures, usually within a second, at most in about 15. A `Start` while another strategy runs replaces it. `Status` says whether winws2 is still there.
5. `Stop` ends winws2 and unloads the driver; the connection may stay open (a game is running). Closing the connection does the same. Without a client the service ends after 30 seconds.

`error` starts with `other-tool` when somebody else's zapret, GoodbyeDPI or WinDivert program runs, `files` when a file is missing, blocked by an antivirus or changed (it names the file), `unknown-strategy`, `bad-request`, or says what winws2 said last.

**TCP timestamps.** `ALT`, `ALT3`, `ALT10` to `ALT13`, `SIMPLE FAKE`, `SIMPLE FAKE ALT2` and `FAKE TLS AUTO ALT3` mark their fake packets by an old TCP timestamp, and Windows sends none by default: then Discord's server takes the fake for real and the connection fails. Flowseal's `service.bat` switches them on for the whole PC with `netsh`. PhoeCord does not touch that setting: whoever opens a connection to Discord while Flow runs sets `TCP_TIMESTAMPS` (option 10 at `IPPROTO_TCP`, value 1) on its own socket *before* it connects. It needs no rights. Seen on a runner: with these nine a connection without the option fails, with it all 26 strategies work. **Not solved:** connections that `Discord.exe` or `Update.exe` open past the proxy have no such option, so these nine break them unless timestamps are on for the whole PC; a check made through the proxy does not see that.

## What reaches the driver, and what is changed

winws2 decides with four nested conditions. Only a packet that passes all of them is changed or gets fakes beside it:

| | Condition | Where |
|:---|:---|:---|
| 1 | The driver's filter: TCP 443, 2053, 2083, 2087, 2096, 8443 to the networks Discord uses (Cloudflare, Discord's own, the Google Cloud blocks of its voice servers, Google's front ends for uploads); STUN to the same networks on UDP 19294-19344 and 50000-50100; Discord's 74-byte voice discovery packet on those UDP ports to any address | `packaging/flow/filter.txt`, in the kernel |
| 2 | The program that owns the connection is `phoecord.exe`, `Discord*.exe` or `Update.exe` (Discord's updater). Not asked for the discovery packet, which nothing else sends | `--filter-applist`, in winws2 |
| 3 | The host name in the TLS hello is one of Discord's | `packaging/flow/hosts.txt` |
| 4 | It is the TLS hello, STUN or the discovery packet | `--payload` |

**Not fully possible:** the driver's filter knows no programs and no host names. So what *other* programs send to those networks on those TCP ports (many sites are behind Cloudflare or Google) goes through winws2 and back, unchanged: outgoing packets with data, and connection starts and ends both ways. Incoming data never does. It costs some processor time during a big upload to such a site. Everything else on the PC (other networks, UDP 443, games' ports, DNS, port 80, the local network) never leaves the kernel's normal path.

A voice server outside the listed networks still gets the fakes for its discovery packet, but its TCP connection on 443 is not helped. An attachment upload goes to `storage.googleapis.com`, hence Google's front ends.

No DNS is changed; a provider's false DNS answers are the proxy's business.

## Strategies

`scripts/gen_flow.py` takes them from a pinned commit of Flowseal's repository, cuts them down (no YouTube, no QUIC, no port 80, no game filter, no address lists) and writes `packaging/flow/flow.json`, which is compiled into the service. `GENERAL` is Flowseal's `general.bat`. `TR1` to `TR4` are what Turkish users have for their providers:

| Name | From | Said to work with |
|:---|:---|:---|
| `TR1` | [SplitWire-Turkey](https://github.com/cagritaskn/SplitWire-Turkey), `presets2.txt` | Türk Telekom, Superonline, Türksat Kablonet, Turkcell mobile, Vodafone mobile |
| `TR2` | [zapret-turkey-configs](https://github.com/erdometo/zapret-turkey-configs) | Superonline |
| `TR3` | SplitWire-Turkey | Vodafone |
| `TR4` | SplitWire-Turkey | Türk Telekom mobile |

The order is for no country in particular: `TR1`, `ALT11`, `ALT` and `TR3` are first because reports name them most; after them it is a guess, one of each kind of method before a second of the same kind. The ladder remembers what worked per network, so the order matters once.

Left out: `ALT5` (changes the first packet of a connection, before the host is known) and `EXP` (needs the whole voice stream).

**A newer Flowseal:** set `COMMIT` in the script, raise `REVISION`, run it, read the diff, push to a `feat/flow*` branch or run the "Flow" workflow.

## Package and installing

`phoecord-flow-<version>.zip` is built by `package.yml`, which `release.yml` calls (`scripts/package/flow-zip.py`). No third-party binary is in this repository: winws2, its Lua, Cygwin's DLL and the fakes come from the pinned commit, WinDivert from its author's own 2.2.2 release (the driver is the same file Flowseal has; its DLL is another build of that version, whose exact source nobody names). Each is checked by SHA-256; one that is gone or differs stops the release. Licences and source links are in the zip (`THIRD-PARTY.txt`).

**A download of its own.** Nothing of Flow is in PhoeCord's setup, archives or portable package: `scripts/package/flow-outside.py` unpacks every one of them in the release build and looks for its files, pieces of them, their hashes and winws2's options; a find stops the release. PhoeCord's own programs know a revision number, not the table. The one thing in common is data: four recorded packets (under 4 KB) that the light voice step sends from the loader, `crates/phoecord-loader/assets/voice-flow/`. `flow::package_size()` says how big the download is before it starts.

1. The setup window fetches `SHA256SUMS`, its signature and the zip from the release of the *running* version, and checks the signature, the version in it and the hash.
2. It writes them to a new temporary folder, locks `phoecord-flow.exe` against changes, reads it once more, and starts it as administrator (the one question).
3. That program makes `%ProgramFiles%\PhoeCord Flow` with rights of its own (administrators write, users read), copies the three files **into it**, and checks everything again there: signature, version, hash, every third-party file against the hashes compiled in, no file that does not belong.
4. It stops an older service, puts the new `bin` in place, makes the service and writes `version.txt` last. If a step fails before the old one is touched, the old one stays; after that, everything is removed.

**Updates.** A PhoeCord update leaves an installed Flow alone, and it goes on working: the pipe's messages only get new optional fields, and strategies are the ones the service names. `flow::outdated()` says that this version carries a newer Flow (`revision` in `flow.json`, raised only when Flow changes, so not every release asks); `flow::install()` then replaces it, with one more administrator question.

**Antiviruses.** WinDivert is a tool that antiviruses watch, and nothing here hides it: the driver is its author's signed file, winws2 and the rest are upstream's files unchanged under their own names, the zip is plain deflate, our program is not packed and has full version information, and PhoeCord never adds an exclusion or asks for one. The "Flow" workflow and every release build have Windows Defender scan the files with that day's signatures (`scripts/package/av-scan.ps1`), and the workflow runs Flow with Defender watching. Other antiviruses are not checked.

When one takes a file, it is said by the file's name: `install` fails with it and leaves nothing (an older Flow that was not touched yet stays), `Start` answers `files: <name> was blocked ...`, and `flow::missing()` names a file that is gone when the service itself does not start. "By an antivirus" is certain only when Windows says so (errors 225 and 226); for a file that vanished or cannot be opened it says "most likely". PhoeCord goes on with its light steps.

**Removing.** `flow::uninstall()` stops and deletes the service, unloads the driver and deletes the folder; it also works when any of them is missing, or the service's own program (Windows' `net`, `sc` and `rd` do it then). The program that does it cannot delete itself: it is moved to `C:\Windows\Temp`, writable by administrators only, and Windows deletes it at the next restart. Uninstalling PhoeCord does the same (`uninstall_all`, called by the NSIS uninstaller).

## Threat model

Flow is a program of SYSTEM that a normal user's programs can reach, plus a kernel driver that can read and change network traffic. What must not happen: a program without administrator rights gets code run as SYSTEM, or gets at other traffic through it.

| Threat | Defence |
|:---|:---|
| Running something else through the pipe | It takes a strategy's name, looked up in a table compiled in. No path, option or number is ever taken; the service's own start arguments are ignored. Requests are at most 512 bytes and parsed by `serde_json` |
| Reaching the pipe from elsewhere | `PIPE_REJECT_REMOTE_CLIENTS`, network and anonymous logons denied; only the signed-in user, administrators and SYSTEM; low-integrity programs (browser sandboxes) are kept out |
| Another program makes the pipe first | `FILE_FLAG_FIRST_PIPE_INSTANCE` and one instance: the service refuses to start. The false server learns a strategy's name, nothing else, and PhoeCord believes that Flow runs |
| Swapping files the service runs or loads | The folder is writable by administrators only; every file is hashed before each start and kept locked until winws2 runs; System32 is the only other place DLLs come from; winws2 gets an empty environment and that folder as its current one |
| Swapping the package while it is installed | Copied into the protected folder first, checked there. The elevated program itself is locked before its last check |
| A false or old package | Signed with PhoeCord's offline key, and the signature names the version; a release from a stolen GitHub account does not pass |
| A DLL planted beside the elevated program | Its imports and later loads come from System32 only (`/DEPENDENTLOADFLAG`, `SetDefaultDllDirectories`), the C runtime is linked in |
| Changing the service | A user may start and query it, nothing else |
| winws2 left running | It is in a job with the service: it ends when the service does, even when that is killed. The driver is then unloaded by the next start, or by removing Flow |
| A hole in winws2 (it parses packets from the network) | It drops its privileges, goes to low integrity and into a job of its own before it reads the first packet (zapret2's own sandbox); the service keeps three of SYSTEM's privileges |

**Not defended:**

- A program of the *same user* can start Flow, choose its strategy, hold the pipe (then PhoeCord cannot use Flow) or stop it by that. It can also wait for the administrator question and show one of its own: Windows does not count that as a boundary either.
- winws2, Cygwin's DLL and WinDivert are other people's programs, pinned and hashed but not reviewed by us. winws2 has no publisher's signature.
- Any program *with* administrator rights can use a loaded WinDivert driver, as it could load its own.
- An antivirus may block or delete WinDivert or winws2. Then `Start` says `files` and which one.
- Whether an anti-cheat accepts the driver is not promised. Nothing here hides it.
