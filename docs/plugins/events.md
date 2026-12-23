# Events

Checked against code: `1714b943`, 2026-12-16 (the WIT, the nine rights, the host functions and the UI event names were compared with `wit/phoecord.wit`, `Right::ALL` and `UiEvent`; before: `24e0362`, 26.11.2026).

Everything a plugin reacts to is an **event**: REST calls, gateway frames and, on Phoenix, things the user does in the UI. This page lists each one, when it fires, what it carries, what your answer (the **verdict**) does, and how to subscribe in `plugin.toml`. Back to the [index](README.md).

Sources: [`wit/phoecord.wit`](../../wit/phoecord.wit) (`event`, `event-kind`, `verdict`, `outcome`), [`crates/phoecord-core/src/plugin.rs`](../../crates/phoecord-core/src/plugin.rs) (`Event`, `UiEvent`, `Verdict`, the dispatch names), [`crates/phoecord-plugin-runtime/src/package.rs`](../../crates/phoecord-plugin-runtime/src/package.rs) (filters), [`crates/phoecord-plugin-runtime/src/lib.rs`](../../crates/phoecord-plugin-runtime/src/lib.rs) (`Chain`).

## How an event reaches you

For every event the host walks the plugin chain in load order (built-in plugins first, then packages in folder-name order). A WASM plugin sees it only if all of these hold:

1. the plugin is **enabled** (`[plugins.<id>] enabled = true` in `config.toml`, or installed with `phoecord install`);
2. the event matches a pattern of **`events`** in `plugin.toml` (an empty `events` delivers nothing);
3. your `wants(kind)` returns true (a cheap second filter; the SDK's default says yes);
4. the plugin is not disabled after a fault (a trap, a memory limit, repeated overruns).

Then `on-event(event)` runs and returns an **outcome**: a verdict, an optional replacement payload and extra gateway frames. The chain stops at the first `Drop` or `Reply`; `Changed` from any plugin means the event is re-encoded with the changed payload. A plugin that panics or traps counts as `Pass` and is disabled until its package is reloaded or PhoeCord restarts.

Payloads are **copies** in a WIT `tree` (an arena of nodes, root at `nodes[0]`; see `tree` in the WIT, and `Tree::at`, `str_at` and `id_at` in the Rust SDK). To change an event, put the new tree in `outcome.payload` and answer `changed`. The tree is read only when the verdict is `changed`.

The gateway is only decoded when some enabled plugin may want it. A plugin whose `events` has no `dispatch:` or `send:` pattern never makes PhoeCord decode gateway frames for it (and cannot send from a timer: see [`PHOECORD_TIMER`](#phoecord_timer)).

## The events

| `plugin.toml` kind | WIT case / Rust `Event` | When it fires | Fields | Read-only? |
|:---|:---|:---|:---|:---|
| `rest_request` | `rest-request` / `Event::RestRequest` | The client sent a REST call to Discord, before it leaves | `method`, `route`, `body: option<tree>` | no |
| `rest_response` | `rest-response` / `Event::RestResponse` | Discord answered a REST call, before the client gets it | `method`, `route`, `status: u16`, `body: tree` | no (`Changed` rewrites the body) |
| `dispatch` | `dispatch` / `Event::Dispatch` | A server → client gateway frame with `op 0` arrived; also the synthetic `PHOECORD_TIMER` and `PHOECORD_LOCAL_DELETE` | `name`, `payload: tree` | no |
| `send` | `send` / `Event::Send` | The client sent a gateway frame (identify, presence update, typing …), or a plugin queued one with `emit_send` | `op: s64`, `payload: tree` | no |
| `ui` | `ui(ui-event)` / `Event::Ui(UiEvent)` | The user did something in the Phoenix UI | `name`, `payload: tree` | **yes**: every verdict counts as `Pass` |

`event-kind` (what `wants` receives) is the same without the data: `rest-request(rest-kind { method, route })`, `rest-response(rest-kind)`, `dispatch(string)`, `send(s64)`, `ui(string)`.

The Rust enums `Event`, `EventKind`, `UiEvent`, `Verdict` and `Layer` are `#[non_exhaustive]` in `phoecord-core`. In the WIT they are closed: the five cases above are all there will be in v1, and later UI events are new *names* under `ui`, never new cases. Ignore names you do not know.

### REST requests and responses

- `method` is the HTTP method as the client sent it (`GET`, `POST`, `PATCH`, `DELETE` …); `route` is the path with **no `/api/vN` prefix and no query string**, with ids as they are, e.g. `/channels/123/messages`. Match it with a filter glob or by splitting on `/`.
- The query (`?limit=50&q=…`) is not in `route`. Read it with `request-query` (Rust `host::request_query()`, always allowed) while you handle the event. It can hold what the user typed: do not log it.
- `body` of a request is the JSON body decoded into a tree, `None` when there is none.
- `body` of a response is the JSON answer.

### Gateway: `dispatch` and `send`

- `dispatch`: `name` is the event name from the frame's `t` (`MESSAGE_CREATE`, `READY`, `GUILD_CREATE` …). `payload` is the **whole frame**, `{"op": 0, "t": …, "s": …, "d": {…}}`: read the data under `d`. Keys match in both gateway encodings: `Tree::at(&["d", "author", "id"])` works for JSON and ETF frames alike, and `id_at` reads an id that is a string in JSON and an integer in ETF.
- `send`: `op` is the gateway opcode (3 presence update, 4 voice state update, …) and `payload` the whole frame `{"op": …, "d": …}`. Frames a plugin queued with `emit_send` pass the Send chain once (so other plugins can change or drop them); frames queued while that chain runs are not chained again.
- `outcome.extra` (WIT `list<tree>`): extra frames to emit **after** this dispatch, read only for `dispatch` events. Each is a whole server → client frame.

## Verdicts

| Verdict | Meaning | `rest_request` | `rest_response` | `dispatch` | `send` | `ui` |
|:---|:---|:---|:---|:---|:---|:---|
| `pass` | Not interested, nothing changed | forwarded as is | unchanged | unchanged | unchanged | ignored |
| `changed` | `outcome.payload` replaces the payload | the request goes out with the new body | the client gets the new body | the client gets the new frame | Discord gets the new frame | ignored |
| `drop` | Swallow it; stops the chain | the call never reaches Discord; the client gets an empty `204` | **no effect**: the chain stops and the client gets Discord's answer unchanged | the client never sees the frame | Discord never gets the frame | ignored |
| `reply(status, body)` | Answer locally; stops the chain | the client gets this `status` and `body` at once; nothing reaches Discord | **no effect**, as `drop` | acts as `drop` | acts as `drop` | ignored |

Notes:

- **`reply` is for REST requests.** It is how a local slash command answers without calling Discord.
- A host that meets a verdict it does not know treats it as `pass`, so a future verdict cannot break a plugin built today.
- `Drop` and `Reply` stop the chain: plugins after you do not see the event. Use them rarely, and only when you really own the outcome.
- To change a response, use `changed`. `drop` does not hide a response from the client.

## `events` filters in `plugin.toml`

```toml
events = [
    "rest_request:POST /channels/*/messages",   # kind:glob
    "dispatch:MESSAGE_*",
    "send:3",
    "ui:menu_action",
    "rest_response",                            # kind alone: every event of the kind
]
```

- Each entry is `kind` or `kind:glob`. Kinds: `rest_request`, `rest_response`, `dispatch`, `send`, `ui`. Another kind is an error and the package does not load.
- The glob alphabet is `*` (any run of characters, also none) and `?` (exactly one character). Matching is case-sensitive and covers the whole subject.
- The subject the glob is matched against:

| Kind | Subject | Example |
|:---|:---|:---|
| `rest_request`, `rest_response` | `"METHOD route"`, with **one space** | `rest_request:POST /channels/*/messages`, `rest_response:GET /users/@me` |
| `dispatch` | the event name | `dispatch:MESSAGE_CREATE`, `dispatch:MESSAGE_*`, `dispatch:PHOECORD_TIMER` |
| `send` | the opcode as a decimal number | `send:3`, `send:*` |
| `ui` | the UI event name | `ui:menu_action` |

- Only the first `:` splits kind from glob, so a glob may contain more colons.
- **A REST filter written `POST:/channels/*/messages` (colon instead of a space) loads without an error and matches nothing**: the subject has a space, so the plugin silently gets no events. If a REST plugin sees nothing, check this first.
- `*` inside a route matches across `/` as well (`/channels/*` also matches `/channels/1/messages`). Anchor with the fixed parts of the path.
- The filter is what the user is asked about at install time ("It will see …"), so make it as narrow as the plugin allows. The host does not hand you events your filter does not list, and it does not decode the gateway at all for a plugin with no `dispatch` or `send` pattern.

## Special dispatch names

Discord never sends these; PhoeCord injects them as ordinary `dispatch` events, so you subscribe with `dispatch:<name>` and `wants(dispatch(name))`.

### `PHOECORD_TIMER`

`TIMER_EVENT = "PHOECORD_TIMER"`. You ask for one with `schedule(after_ms, tag)` (always allowed); when due, **your plugin and no other** gets

```json
{"op": 0, "t": "PHOECORD_TIMER", "d": {"tag": "<the tag you gave>"}}
```

- Delivered only while the plugin is enabled, and only if both `events` lists `dispatch:PHOECORD_TIMER` (or a glob that matches it) and `wants` says yes.
- A delay under 50 ms is raised to 50 ms; more than 24 h is an error; at most 64 timers may be pending per plugin (the 65th is an error). The same tag twice gives two timers. `cancel-schedule(tag)` drops your pending timers with that tag.
- Timers live in memory: a restart forgets them. A reload of your package does not: the new version gets the timers the old one set, but starts with fresh fields, so keep in the tag or in `kv` what a timer needs. They are for delays (a pause between deletes, a heartbeat), not for schedules.
- Anything you queue while handling a timer (`emit_send`, `emit_dispatch`) goes out at once. A plugin that sends from a timer should list a `dispatch:` pattern (the timer one counts), otherwise the gateway connection can be a plain passthrough and the send is dropped with a log line.

### `PHOECORD_LOCAL_DELETE`

`LOCAL_DELETE_EVENT = "PHOECORD_LOCAL_DELETE"`. PhoeCord sends it when the user deletes a message, **before** Discord confirms (the client's optimistic delete, task 2.3.6): at the moment the client's `DELETE /channels/{channel}/messages/{message}` leaves, on every client and both transports (proxy and Phoenix in-process). Phoenix removes the message locally and sends that request at once, so this is the same moment. It does not fire when a plugin answered or dropped that request itself, nor for deletes plugins make with `Host::rest`. You do not need a `rest_request` filter for it, only `dispatch:PHOECORD_LOCAL_DELETE`. The payload is shaped like Discord's `MESSAGE_DELETE`:

```json
{"op": 0, "t": "PHOECORD_LOCAL_DELETE", "d": {"id": "<message>", "channel_id": "<channel>", "guild_id": "<guild>"}}
```

(`guild_id` only in a server whose channels PhoeCord already knows from `READY` or a later event; otherwise it is left out.) It is an **observation**: dropping it does not stop the delete, and Discord's own `MESSAGE_DELETE` still follows when the server confirms. A message logger uses it to keep the text of a message the user removed before the server told anyone.

## UI events

UI events come from the Phoenix loader's hooks and are **read-only**: whatever you return counts as `Pass`, so no plugin can stop one reaching the next. They come from the Phoenix loader, so they do not fire where the loader's UI layer is off (on Electron clients it is always off). In Rust they are `Event::Ui(UiEvent { name, payload })`; in TypeScript `{ tag: "ui", val: { name, payload } }`. The forms `UiEvent::MenuAction { … }`, `MenuEntry::…` and `Modal::…` named below are the Rust types of PhoeCord's built-in plugins: a package does not have them, it declares entries in `plugin.toml` and reads `payload` as in the example under [`menu_action`](#menu_action). Always match by `name` and ignore names you do not know: more will be added without a new WIT case.

### `menu_action`

The user clicked one of **your** entries in a message's context menu on Phoenix (task 2.3.5). Your entries show after Discord's own "Copy Message Link", in the right-click menu and the "..." menu, with the label in the user's language; they show only while your plugin runs, and only where the build's signatures include the menu hook.

- Declare the entries in `plugin.toml` with `[[menu]]` (`id`, `label`) and list `"ui:menu_action"` in `events`, otherwise you do not get the clicks. The label is a key of your own `i18n/<lang>.ftl` (see [Localization](localization.md)).
- Payload: `{"entry": "<your menu id>", "channel_id": "<id>", "message_id": "<id>"}`, all strings (ids as strings, as in Discord's JSON). `id_at(&["channel_id"])` parses them to `u64`.
- **Delivered only to the plugin that declared the entry**, never broadcast: no other plugin sees your clicks, and you see no one else's.
- **Where the entry is drawn.** By default on every message. Add `when = "..."` to the `[[menu]]` table to draw it only on messages that fit: `own_message`, `has_attachments`, `has_images`, `has_videos`, `has_text_files`, `has_custom_emoji`, `has_media` or `has_pdfs` (`MenuEntry::when(MenuWhen::...)` in Rust). PhoeCord decides it from the messages it saw (the gateway and the history the client loads); a message it never saw fails every condition, so the entry is left out there. Only the message menu has conditions.

```rust
if let Event::Ui(u) = event
    && u.name == "menu_action"
    && u.payload.str_at(&["entry"]) == Some("copy_raw")
{
    let (channel, message) = (u.payload.id_at(&["channel_id"]), u.payload.id_at(&["message_id"]));
    // …
}
```


### `user_menu_action`, `channel_menu_action`, `server_menu_action`

The same as `menu_action`, for entries you put in another menu with `kind` in `[[menu]]` (`MenuEntry::in_menu` in Rust): `user` (a name in chat, the member list, a DM), `channel` (the channel list), `server` (a server icon). Task 2.3.11; delivered only to the plugin that declared the entry. Payloads, ids as strings, optional ones left out when the menu has none:

- `user_menu_action`: `{"entry", "user_id", "guild_id"?, "channel_id"?}` (no `guild_id` in a DM);
- `channel_menu_action`: `{"entry", "channel_id", "guild_id"?}` (look the server up with `Host::channel_guild` when it is missing);
- `server_menu_action`: `{"entry", "guild_id"}`.

List `"ui:user_menu_action"` (and so on) in `events`. Rust: `Event::Ui(UiEvent::UserMenuAction { entry, user_id, guild_id, channel_id })`, `ChannelMenuAction`, `ServerMenuAction`.

### `chat_bar_action`

A click on a button your plugin put over the chat input (task 2.3.15): a `[[menu]]` entry with `kind = "chat_bar"` (`MenuEntry::in_menu(MenuKind::ChatBar)` in Rust). Its label is the button's text; add `icon = "<client icon name>"` (as the context-menu entries use) and since 1.0.3 the button is drawn as that icon instead, with the label as its tooltip. Phoenix shows at most four plugin buttons, in run order, left of the client's own; delivered only to the plugin that declared the button. Payload: `{"entry"}`. List `"ui:chat_bar_action"` in `events`. Rust: `Event::Ui(UiEvent::ChatBarAction { entry })`.



### `server_list_action`

A click on a button your plugin put under Home in the server list (task 2.4.24): a `[[menu]]` entry with `kind = "server_list"` (`MenuEntry::in_menu(MenuKind::ServerList)` in Rust). Its label is the button's text; with `icon = "<client icon name>"` (1.0.3) it is a round icon button and the label is its tooltip. Phoenix shows at most four plugin buttons, in run order; delivered only to the plugin that declared the button. Payload: `{"entry"}`. List `"ui:server_list_action"` in `events`. Rust: `Event::Ui(UiEvent::ServerListAction { entry })`. Built-in plugins only switch the wrap on for now.

### `title_bar_action`

A click on a button your plugin put in the window's title bar (#541): a `[[menu]]` entry with `kind = "title_bar"` (`MenuEntry::in_menu(MenuKind::TitleBar)` in Rust). Its label is the button's text. Phoenix shows at most four plugin buttons, in run order, right of the PhoeCord toolbox; delivered only to the plugin that declared the button. Payload: `{"entry", "channel_id"?}` (the channel shown, when the loader knows it). List `"ui:title_bar_action"` in `events`. Rust: `Event::Ui(UiEvent::TitleBarAction { entry, channel_id })`. Only built-in plugins (rmcord) switch the title bar surface on for now.

### settings_page_action

The user opened your plugin's page in PhoeCord's settings section: a `[[menu]]` entry with `kind = "settings_page"` (`MenuEntry::in_menu(MenuKind::SettingsPage)` in Rust). What you give `open_modal` is the page's content, and its buttons answer as a modal's. Payload: `{"entry"}`. Rust: `Event::Ui(UiEvent::SettingsPageAction { entry })`. Only Experiments and BetterSessions have a page for now.

### `shortcut_action`

A key your plugin answers in Phoenix's chat (task 2.3.15): a `[[menu]]` entry with `kind = "shortcut"` (`MenuEntry::in_menu(MenuKind::Shortcut)` in Rust) whose `id` is the key: the modifiers `ctrl`, `shift`, `alt` that are held, in that order, then `up` or `down`, joined by `_` (`ctrl_up`, `ctrl_shift_down`). Only arrows with at least one modifier can be taken; the label says what the key does. While a channel is shown the key is taken from the client and delivered only to the plugin that declared it, with the channel shown. Payload: `{"entry", "channel_id"?}`. List `"ui:shortcut_action"` in `events`. Rust: `Event::Ui(UiEvent::ShortcutAction { entry, channel_id })`.

To change the message that is sent next, keep a state the click sets and change the body of `POST /channels/{id}/messages` in a `rest_request` handler (SilentMessageToggle does so). The draft in the chat input itself is not reachable yet.

### `modal_field`, `modal_action`, `modal_closed`

What the user did with a modal your plugin opened with `Host::open_modal` (task 2.3.12). A modal is `Modal::new(id, title)` with `.text(…)`, `.field(id, label)`, `.image(url, width, height)` (task 2.4.10: an `https` picture, 1 to 2048 pixels a side, drawn with the client's image element; its link as text where that is not located) and `.button(ModalButton::new(id, label))` (a button closes the modal unless it is `.keep_open()`); the user closes it with Escape, a click outside it or a button. Delivered only to the plugin that opened it, ids and texts as strings:

- `modal_field`: `{"modal", "field", "value"}`, once for each field that is not empty, just before the `modal_action` or `modal_closed` it belongs to;
- `modal_action`: `{"modal", "action"}`, a button's id;
- `modal_closed`: `{"modal", "reason"}`, `reason` one of `escape`, `outside`, `button` (after its `modal_action`) and `replaced` (you opened a modal with the same id). A modal you close yourself with `Host::close_modal` says nothing.

List `"ui:modal_field"`, `"ui:modal_action"` and `"ui:modal_closed"` in `events`. Rust: `Event::Ui(UiEvent::ModalField { modal, field, value })`, `ModalAction { modal, action }`, `ModalClosed { modal, reason }`. A new field is empty (the client's text field cannot be given a value). `open_modal` answers `Err` where no Phoenix with PhoeCord's loader can show it (on a proxy launch the loader draws it over the pipe) and for a modal `Modal::check` refuses; at most 3 modals are open for one plugin and 8 in all. WASM packages have no host function for modals yet.

### `message_click` and `player_action`

Two UI events go to one built-in plugin only and are not for packages: `message_click` (a click on a message's row, `{"message_id", "count", "ctrl", "shift", "backspace"}`, to MessageClickActions) and `player_action` (a button of the Spotify card, `{"action"}` with `previous`, `toggle` or `next`, to SpotifyControls). A package never receives them.

## Quick reference: which verdict for what

| I want to … | Event | Verdict |
|:---|:---|:---|
| rewrite the text of a message the user sends | `rest_request` `POST /channels/*/messages` | `changed` with the new body |
| answer a command myself, without calling Discord | `rest_request` | `reply(200, body)` |
| stop a call | `rest_request` | `drop` (the client gets `204`) |
| rewrite what Discord sent (profiles, messages, flags) | `rest_response` | `changed` |
| hide or rewrite a live event | `dispatch` | `drop` / `changed` |
| add an event the client sees | `dispatch` | `pass` and `outcome.extra`, or `emit_dispatch` (needs the right) |
| change or suppress presence, typing, voice state | `send` | `changed` / `drop` |
| only observe | any | `pass` |
