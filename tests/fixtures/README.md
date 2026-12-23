# Gateway fixtures (task 2.1.10)

Decoded Discord Gateway events, scrubbed so none of them carry real data, for tests that need a
realistic event shape without touching the network or a real account.

**Status (2026-12-01, task 2.1.10):**

| Folder | Events | Recorded |
|:---|:---|:---|
| `phoenix/` | `HELLO`, `READY`, `MESSAGE_CREATE` | 2026-11-26, Phoenix `0.1.0.2208`, task 2.1.4 |
| `phoenix/` | `GUILD_CREATE`, `MESSAGE_UPDATE`, `MESSAGE_DELETE`, `PRESENCE_UPDATE` | 2026-12-01, Phoenix `0.1.0.2208`, `Json Zstd` |
| `electron/etf/` | the seven events above | 2026-12-01, Discord Stable `1.0.9270`, `Etf Zstd` |

Not recorded, by the owner's rulings of 2026-12-01 (`docs/DECISIONS.md`): `TYPING_START`, and
Electron `encoding=json`. The 2026-12-01 recording is from an account that is not a throwaway,
also by ruling. Today's Electron client asks for `zstd-stream`, not `zlib-stream`; the tests send
every fixture through the codec with both (`crates/phoecord-proxy/tests/gateway_fixtures.rs`,
re-encoded from the JSON, so no recorded frame is stored). The `etf` fixtures are decoded JSON:
ids are integers there and strings in `json`. Both `MESSAGE_UPDATE` samples have no edit time.
`crates/phoecord-transport/tests/phoenix_fixtures.rs` runs the Phoenix ones through the engine.

## Layout

```
tests/fixtures/
  electron/
    etf/      today's Electron client: `encoding=etf` (it asks for `zstd-stream`)
    json/     `encoding=json` from the same app; not recorded yet
  phoenix/    Desktop Phoenix: `encoding=json` with `zstd-stream` (confirmed in
              docs/research/phoenix-recon.md, "Gateway wire format")
```

Each file is one decoded event as JSON (`{"op": 0, "t": "MESSAGE_CREATE", "s": ..., "d": {...}}`),
named `<EVENT_NAME>.json` (`HELLO.json`, `READY.json`, `MESSAGE_CREATE.json`, ...). At least
`HELLO`, `READY`, `MESSAGE_CREATE` (task's "done when"); `GUILD_CREATE`, `MESSAGE_UPDATE`,
`MESSAGE_DELETE`, `PRESENCE_UPDATE` and `TYPING_START` are the plan's fuller list.

## Recording

**Use a throwaway account** — one you can afford to have suspended or lose, never a real one.
`docs/research/phoenix-recon.md`, "Before you start" has the general risk notes (a captured
session has the account token; `TERMS.md` on client modification and traffic interception).
**Check which account a client is signed in to before it goes through the recorder:** `READY`
arrives as soon as it connects.

`phoecord dev record-fixtures --out <dir>` is the recorder: PhoeCord's own proxy with no plugins,
which decodes the gateway with its usual codec (`phoecord-proxy/src/codec.rs`: `json` or `etf`,
`zlib-stream` or `zstd-stream`, as the client asks) and writes one `<EVENT>.json` per wanted
event. It never writes a raw frame or anything the client sends, replaces `token` and `*_token`
fields as it writes, and refuses a folder inside a git repository. `CONNECTION.txt` beside the
events names the encoding and compression seen: those of the first recorded event, and a
connection in another format is not recorded into the same folder. A later sample replaces a saved one only when it
says more (text in a message, an edit time, a guild with channels, a presence with an activity).

It needs PhoeCord's CA trusted (`phoecord trust`), no other PhoeCord running (`phoecord stop`) and
the client quit completely (tray icon too). One run per client:

```powershell
# Desktop Phoenix (json)
phoecord dev record-fixtures --out "$env:USERPROFILE\phoecord-fixtures\phoenix" --channel phoenix

# Today's Electron client (etf); any installed Electron channel signed in to the throwaway
phoecord dev record-fixtures --out "$env:USERPROFILE\phoecord-fixtures\etf" --channel canary

# The same web app in a browser (json): a new, empty profile, deleted afterwards (it keeps the sign-in)
phoecord dev record-fixtures --out "$env:USERPROFILE\phoecord-fixtures\json" -- "C:\Program Files\Google\Chrome\Application\chrome.exe" "--user-data-dir=$env:USERPROFILE\phoecord-fixtures\chrome-profile" https://discord.com/login
```

What produces each event (the second account is a friend of the throwaway, in a direct message with
it):

| Event | What to do while recording |
|:---|:---|
| `HELLO`, `READY` | arrive when the client connects |
| `GUILD_CREATE` | create a server (or join one) on the throwaway account |
| `MESSAGE_CREATE`, `MESSAGE_UPDATE`, `MESSAGE_DELETE` | send a message, edit its text, delete it |
| `TYPING_START` | type in the direct message from the second account |
| `PRESENCE_UPDATE` | change the second account's status (online → idle or do not disturb) |

A client already running under the main profile can stay open: Discord Stable started with
`DISCORD_USER_DATA_DIR=<new folder>` and `--multi-instance --proxy-server=http://127.0.0.1:<port>`
uses its own profile (a client mod installed in it may write its data beside that folder). Several
recorders can run at once, each with its own `PHOECORD_CONFIG` copy that sets another `listen`
port; one set of actions on one account then reaches all of them.

The recorder prints every event it saves and the ones still missing; press Ctrl+C when done. A
client that stops at an access screen still receives events: do the actions from another device.

Then scrub the whole folder at once. `--dir` keeps the real-to-fake id map in memory (no map file),
writes nothing if a real id or name got through, and lists the strings it kept as captured.
`--trim 2` first cuts lists and id-keyed maps to two entries of each `type`, so little of the
account is kept at all (every field stays). The 2026-12-01 fixtures were cut this way:

```powershell
python -I scripts/scrub_fixture.py "$env:USERPROFILE\phoecord-fixtures\phoenix" -o tests/fixtures/phoenix --dir --trim 2
python -I scripts/scrub_fixture.py "$env:USERPROFILE\phoecord-fixtures\etf" -o tests/fixtures/electron/etf --dir --trim 2
python -I scripts/scrub_fixture.py "$env:USERPROFILE\phoecord-fixtures\json" -o tests/fixtures/electron/json --dir --trim 2
```

Open the scrubbed JSON and read it yourself before committing: the scrubber is a heuristic tool,
not a guarantee — look especially at `d.user` / `d.relationships` / `d.user_settings` inside
`READY` (email, phone, session ids, resume URL, analytics token, settings, relationships, server
names). Then delete the whole `phoecord-fixtures` folder: the recorded events are not scrubbed, and
the browser profile holds a sign-in. None of it belongs in the repository (`docs/AGENTS.md`,
"Never commit … traffic dumps").

A raw capture made with another tool (the `mitmproxy` addon in `phoenix-recon.md`, "Capture") is
not read by these tools; `scrub_fixture.py INPUT.json -o OUTPUT.json --map <file>` still scrubs
one decoded event at a time (the map file is never committed).

## Done when

Fixtures load in tests, and a human (Nanda) has reviewed them for personal data before merging —
the scrubber does not replace that review.
