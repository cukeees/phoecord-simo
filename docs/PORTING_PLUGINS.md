# Porting a plugin to PhoeCord

Checked against code: the on-screen parts, menus and languages at `ea4fe141d`, 2026-12-20 (1.4.3); file paths and names by script on 2026-12-10 (0.9.8); the rest at `a965f75`, 23.11.2026. Whoever re-checks this guide against the code updates this line (rule in `AGENTS.md`).

A step-by-step guide to moving any plugin (a Vencord built-in, a Vencord userplugin, or your own idea) onto PhoeCord. Follow the steps in order; every step ends with something you can check.

Related: [`plugins/`](plugins/README.md) (the developer docs for third-party WASM plugins: events, rights, publishing), [`PLUGINS.md`](PLUGINS.md) (which plugin goes where), [`ARCHITECTURE.md`](ARCHITECTURE.md) "Plugin API v1", the templates [`_template/code/plugin.rs`](_template/code/plugin.rs) and [`_template/code/plugin.toml`](_template/code/plugin.toml).

> **Status.** Native and WASM plugins work today. `Host::rest` calls Discord's API as the user's own client session and `Host::fetch` calls outside hosts listed in the manifest. On screen (Discord Phoenix) a plugin can add menu entries, buttons, keys, a settings page and windows through the Plugin API (section 3.4); anything that changes the client's own drawing or behaviour is a loader hook (section 3.5, built-in plugins only). For what neither can do yet, leave a `// needs: …` note.

---

## 0. Licenses

PhoeCord is GPL-3.0-or-later, like Vencord, so Vencord code (and GPL or MIT userplugins) can be reused as is: translate it, copy its regexes, tables and constants. Keep the original copyright line in a comment at the top of the file, which GPL and MIT require.

**Start from Vencord's source by default.** Before writing a plugin, read its Vencord implementation (`src/plugins/<name>/` in the Vencord repository) and take what carries over: which routes and payload fields it changes, regexes, tables and constants (for example ClearURLs' parameter lists), and setting names and defaults, kept 1:1 so `phoecord import-vencord` maps them. React components, webpack patches and CSS do not carry over to GPUI; take their behaviour, not their code. The plugin SDK and templates are MIT, so third-party plugins may use any license.

---

## 1. Decide the layer

Look the plugin up in [`PLUGINS.md`](PLUGINS.md). If it is not there, decide with this table and add a row.

| The plugin… | Layer | Do it |
|:---|:---|:---|
| changes what you send (message text, files, presence, typing, voice state) | 🌐 Network | now, in the proxy |
| changes or hides what you receive (messages, profiles, flags, counts) | 🌐 Network | now, in the proxy |
| adds a command | 🌐 Network | now, as a `/phoecord` command |
| needs an external service (translation, DeArrow, Last.fm) | 🌐 Network | now, with `Host::fetch` (list the host in `fetch = [...]`) |
| shows data in a new place on screen (badge, button, panel, tooltip) | 🌐 + 🎨 | data part as above; on screen: a button or window through the API (3.4), or a loader hook (3.5) |
| only changes how the client looks or behaves locally (zoom, keybinds, menus) | 🎨 UI | menus, buttons and keys: the API (3.4); the rest: a loader hook (3.5) |
| only changes colours, spacing, fonts | 🖌️ Theme | a theme file: colours and CSS element rules ([`plugins/themes.md`](plugins/themes.md)) |
| works around web, Electron, DevTools or Vencord internals | ⛔ N/A | not ported |

Ask: *"Could a program between the client and Discord do this by changing the traffic?"* If yes, it is network, even if Vencord does it by patching the UI.

**Check:** the plugin has a row in `PLUGINS.md` with a layer and a task.

---

## 2. Map Vencord concepts to PhoeCord

| Vencord | PhoeCord | Notes |
|:---|:---|:---|
| `definePlugin({ name, description, authors })` | `Manifest::new(id, name, version, description)`, then set `authors`, `vencord`, `fetch`, `menu` | `id` is `snake_case` of the name; set `m.vencord = Some("OriginalName".into())` |
| `definePluginSettings({ … })` | `[plugins.<id>]` in `config.toml`, read with `host.setting("key")`; described for the settings tab in `Manifest.settings` (`SettingSpec::new(key, kind, default, ftl_key)`, `SettingSpec::choice`; `[[setting]]` in a WASM package's `plugin.toml`; built-ins in `crates/phoecord-plugins/src/settings.rs`) | the plugin still falls back to its own default for a missing key; keep the spec's `default` equal to it |
| `patches: [{ find, replacement }]` | if the patch only changes data: the request or event that carries it; else a loader hook (3.5) | patch text itself never carries over: the client is native code |
| context menu entries (`addContextMenuPatch`): message, user, channel, server | `Manifest.menu` (`MenuEntry::new(id, ftl_key)`, `.in_menu(MenuKind::User)` for another menu; `[[menu]]` in a WASM package's `plugin.toml`), clicks arrive as `Event::Ui(UiEvent::MenuAction { entry, channel_id, message_id })` | Phoenix only (drawn by the loader); section 3.4 |
| a `.desktop` plugin's script in an embedded page (YouTube, Spotify embeds: `webFrame`, `session` preloads) | `Manifest.frames`: `FrameScript::new("https://www.youtube.com", "/embed/", include_str!("..."))`, `.with_settings(["key"])`; the script reads `settings.key` | built-in plugins only; bool and number settings only, read when the embed opens; the script cannot talk back to the plugin |
| `FluxDispatcher` events (`MESSAGE_CREATE`, …) | `Event::Dispatch { name, payload, extra }` | same event names as the Gateway; `payload` is the whole frame `{op, t, s, d}`, read the data with `state::dispatch_data(payload)` (or `_mut` to rewrite) |
| `MessageEvents.addPreSendListener` | `Event::RestRequest` on `POST /channels/{id}/messages` | edit `body["content"]`, return `Verdict::Changed` |
| `MessageEvents.addPreEditListener` | `Event::RestRequest` on `PATCH /channels/{id}/messages/{mid}` | |
| `RestAPI` calls you make | `host.rest(method, route, body)` (route is a plain path like `/channels/{id}/messages`) | rate-limited (5 per 5 s per plugin, 5/s overall, Discord's own limits honoured; a refusal says `retry in X s`, treat it like a 429); warn the user in the plugin's description if it does bulk work |
| uploading a file (`sendMessage` with attachments, `CloudUpload`) | `host.rest_files("POST", "/channels/{id}/messages", payload, &[FilePart {..}])` | multipart like the client; same limits as `rest` |
| `fetch` to an outside site | `host.fetch(request)` (HTTPS, 16 MB answer cap, no redirects followed) | the host must be listed under `fetch = [...]` in the manifest |
| Gateway sends (presence, voice state) | `Event::Send { op, payload }`, `host.emit_send(op, payload)` | op 3 presence, op 4 voice state |
| `DataStore` / `Settings.plugins.X.store` | `host.kv_get` / `host.kv_set` | small JSON values, per plugin |
| `showNotification` / `Toasts` | `host.notify(title, body)` | rate-limited by the host |
| `fetch` / `PluginNative` HTTP to an outside host with custom headers | `host.fetch_with(method, url, &[(name, value)], body)`; list the host in `Manifest.fetch` (`*.example.com` for one subdomain label) | no `Authorization`, `Cookie`, `Host`, `Proxy-*` or hop-by-hop headers |
| a request's URL parameters (`?q=…`, `?limit=…`) | `host.request_query()` while handling `Event::RestRequest` / `RestResponse`, decoded with `phoecord_core::route::query_pairs` (WASM: `host::request_query()`) | `route` never carries the query; do not log it, it can hold what the user typed |
| `setTimeout` / `await sleep(ms)` / `setInterval` | `host.schedule(ms, tag)`, then handle `Event::Dispatch { name: TIMER_EVENT }` (`d.tag`); `host.cancel_schedule(tag)` to stop | never sleep inside `on_event`; keep the loop's state in the plugin and do one step per timer |
| `sendBotMessage` | `Host::emit_dispatch` with a local `MESSAGE_CREATE` (a message only the user sees) | `crates/phoecord-plugins/src/commands.rs` |
| a command that needs its channel, `rest`, `fetch` or kv as itself (`execute(args, { channel })`) | the plugin watches `POST /interactions`, reads the call with `commands::invocation`, does the work and keeps the answer; `commands::kept_answer` shows it (an empty answer shows nothing, e.g. after sending a real message) | e.g. `custom_commands.rs`, `petpet.rs` |
| `UserStore.getCurrentUser()` | `host.self_id()` | more account facts: `host.guild_emojis`, `host.channel_guild` |
| chat bar buttons, keys, buttons in the server list or title bar, a settings page | `Manifest.menu` with `MenuKind::ChatBar`, `Shortcut`, `ServerList`, `TitleBar`, `SettingsPage` | Phoenix only; also offer a `/phoecord` command, for Electron |
| `NavigationRouter.transitionTo`, `MessageActions.jumpToMessage` | `host.open_link_in_client("https://discord.com/channels/<server or @me>/<channel>/<message>")` | built-in plugins, Windows; only for something the user did; `Err` when the client cannot be told or another account is on screen: offer the link instead |
| a modal (`openModal`) | `host.open_modal(Modal { .. })`, answers as `UiEvent::ModalField`, `ModalAction`, `ModalClosed` | text, fields, images and buttons, not React; `Err` where the client's UI is not hooked |
| other React components | a loader hook (3.5) | |
| `start()` / `stop()` | nothing: the host calls `wants` / `on_event` only while the plugin is enabled | keep state inside the plugin struct |
| User-facing strings | `host.t("key", &[("name", value)])` with the plugin's own `.ftl` (section 3.3) | never hard-code user-facing text in any language |

**Check:** for every feature of the original you can name the PhoeCord event or `Host` call that does it, or mark it as a loader hook.

---

## 3. Write the plugin

### 3.1 Native (built-in) plugin

1. Copy [`_template/code/plugin.rs`](_template/code/plugin.rs) to `crates/phoecord-plugins/src/<id>.rs`.
2. Fill in the `Manifest`.
3. Put the matching rule in **one function** (`fn matches(...)`) and use it in both `wants` and `on_event`, so the cheap filter and the real handler can never disagree.
4. In `on_event`, handle only your events; everything else returns `Verdict::Pass`.
5. Add `pub mod <id>;` and `Box::new(<id>::Plugin::new())` to `builtin()` in `crates/phoecord-plugins/src/lib.rs`.

Which `Verdict` to return:

| You did | Return |
|:---|:---|
| nothing | `Pass` |
| changed the payload in place | `Changed` |
| want the event gone (the other side never sees it) | `Drop` |
| want to answer a REST request yourself | `Reply { status, body }` |

`Drop` and `Reply` stop the chain: later plugins do not see the event. Use them only when that is the point (NoTrack, SilentTyping).

### 3.2 WASM (third-party) plugin

A complete, tested example: [`examples/plugins/clear_urls/`](../examples/plugins/clear_urls/) (build and install steps in its README).

Same logic, different packaging: a crate built for `wasm32-wasip2` against `wit/phoecord.wit` (with `phoecord-plugin-sdk`, as in [`examples/hello-plugin`](../examples/hello-plugin/), or with `wit-bindgen` directly; in TypeScript, [`examples/hello-plugin-ts`](../examples/hello-plugin-ts/) builds the component with `componentize-js`), plus a `plugin.toml` from [`_template/code/plugin.toml`](_template/code/plugin.toml) listing `events`, `rights` and `fetch` hosts. The host only delivers the events and allows the `Host` calls the manifest lists. Drop the `plugin.toml` + `plugin.wasm` into the `plugins/<id>/` data folder: a running proxy loads it within 2 seconds. Switch it on in the PhoeCord window or on PhoeCord's Plugins page in Discord, or with `[plugins.<id>] enabled = true` in `config.toml` (`phoecord enable` knows built-ins only).

**Check:** the build passes and the proxy log shows the package loaded.

### 3.3 Strings: `Host::t`

Notification titles and bodies, `/phoecord` answers and anything else the user reads go through `host.t(key, args)` (WIT: `host.t`, no right needed). `args` are `(name, value)` string pairs for `{ $name }` placeholders; pass numbers as text and avoid plural forms in the message (write "Sessions: 3", not "3 sessions").

- **Built-in plugin:** `crates/phoecord-plugins/i18n/en/<plugin_id>.ftl` and `.../ru/<plugin_id>.ftl` (one file per plugin: keys cannot clash and a plugin's strings are found in one place; `pl`, `es` and `tr` are optional), plus a line for each file in `I18N` in `crates/phoecord-plugins/src/lib.rs`. `scripts/check_i18n.py` fails when a `ru` key or variable is missing or a file is not listed. The text of a `/phoecord` subcommand answer is built while the `commands` plugin runs, so its keys go to `commands.ftl`, prefixed with your plugin id.
- **WASM package:** `plugins/<id>/i18n/<lang>.ftl` (`en`, `ru`, `pl`, `es`, `tr`) next to `plugin.toml`; it is loaded with the package and reloaded when edited. A file over 256 KB is skipped and reported in the log. The installer window copies `i18n/<lang>.ftl` too (`<lang>` like `ru` or `pt-BR`, nothing deeper, at most 16 files of 256 KB).
- Lookup: the user's language, then your `en` file, then the key itself. English is the source: write `en` first and keep the key names `lower-case-with-hyphens`.
- Text the *user* writes (templates, rules) stays theirs: translate only your defaults and titles.

### 3.4 On screen through the Plugin API

Declare what you add in `Manifest.menu` (or `[[menu]]` in a WASM package); the loader draws it in Phoenix and a click comes back as a `ui:` event to your plugin only. Windows (`Host::open_modal`) are for built-in plugins: WASM packages have no host function for them yet. Every kind and event: [`plugins/events.md`](plugins/events.md#ui-events).

A menu entry that opens a window (the parts that matter):

```rust
// in new(): an entry in a user's menu
m.menu = vec![MenuEntry::new("note", "menu-note").in_menu(MenuKind::User)];

// the filter
fn wants(&self, event: &EventKind) -> bool {
    matches!(event, EventKind::Ui { name } if *name == "user_menu_action")
}

fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
    if let Event::Ui(UiEvent::UserMenuAction { entry: "note", user_id, .. }) = event {
        let title = host.t("menu-note", &[]);
        let modal = Modal::new("note", title.clone()).text(format!("{user_id}"));
        if host.open_modal(modal).is_err() {
            host.notify(&title, &format!("{user_id}"));
        }
    }
    Verdict::Pass
}
```

Small finished plugins to copy from: `copy_user_urls.rs` (one user menu entry), `add_attachments.rs` (message menu), `better_sessions.rs` (a window).

### 3.5 On screen in the client itself: a loader hook

What Vencord does by patching the client (a different badge, no animation, another default) is a hook in `crates/phoecord-loader`:

1. The plugin itself (manifest, settings, strings) stays in `crates/phoecord-plugins`, so it is listed and switched like any other.
2. Find the client's function with a structural locator in `crates/phoecord-sigs` (by strings and shape, not by bytes); `phoecord sigs <exe>` must list it, so a new Discord build shows a miss.
3. The hook goes in `crates/phoecord-loader/src/hooks/`: `tweaks.rs` for a small patch of the client's code, a module of its own for anything that draws. A miss turns off only this feature.
4. Read at client start? Add the id to `AT_START` in `crates/phoecord-loader/src/ui/restart.rs`, so the Plugins page asks for a restart.

How the hooks and locators work: [`ARCHITECTURE.md`](ARCHITECTURE.md).

---

## 4. Test it

Tests never touch the network and never need a Discord token.

1. **Matching rule:** unit tests on `matches(...)` with routes or event names that should and should not match.
2. **Behaviour:** run it through a `Chain` with `NullHost` (see the template) and assert the `Outcome` and the changed payload.
3. **Gateway plugins:** use recorded payloads from `tests/fixtures/` *(1.1.9)*, never real user data. Feed whole frames (`{"op":0,"t":..,"d":{..}}`), as the proxy does; a test that feeds a bare `d` passes while the plugin sees nothing in production.
4. **Live check (manual, optional):** `phoecord launch`, switch the plugin on with `phoecord enable <id>`, restart Discord for Gateway plugins (Ctrl+R on Windows), and try it on a test account and a test server.

**Check:** `bash scripts/check.sh` passes.

---

## 5. Finish the PR

- `docs/PLUGINS.md`: start the plugin's "Where" cell with `done` or `partial` (the website reads the status from that word, and its tests fail for a registered plugin that has neither).
- `docs/CHANGELOG.md`: one line under "Unreleased".
- The task status in the plan's README if it closes one.
- PR title: `feat(plugins): port <PluginName>`.

---

## Worked example: SilentTyping

**What the original does (behaviour only):** while enabled, your typing indicator is never sent; Vencord also offers a chat bar toggle and a `/silenttype` command.

**Layer:** the typing indicator is a REST call (`POST /channels/{id}/typing`), so 🌐 Network. The chat bar button is 🎨 (`MenuKind::ChatBar`, section 3.4) and is left out here; the toggle works through `phoecord toggle silent_typing` or a `/phoecord` command.

**Mapping:** "block the typing call" → `Event::RestRequest` on that route → `Verdict::Reply { status: 204, body: None }` so the client thinks it succeeded and Discord never hears about it.

```rust
//! SilentTyping: your typing indicator is never sent (Vencord: SilentTyping).

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

pub struct SilentTyping {
    manifest: Manifest,
}

impl SilentTyping {
    pub fn new() -> Self {
        SilentTyping {
            manifest: {
                let mut m = Manifest::new(
                    "silent_typing",
                    "SilentTyping",
                    env!("CARGO_PKG_VERSION"),
                    "Your typing indicator is never sent",
                );
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("SilentTyping".into());
                m
            },
        }
    }
}

impl Default for SilentTyping {
    fn default() -> Self {
        Self::new()
    }
}

/// `POST /channels/{id}/typing` and nothing else.
fn matches(method: &str, route: &str) -> bool {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    method == "POST" && matches!(seg.as_slice(), ["channels", _, "typing"])
}

impl Plugin for SilentTyping {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestRequest { method, route } if matches(method, route))
    }
    fn on_event(&self, _host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest { method, route, .. } if matches(method, route) => {
                Verdict::Reply { status: 204, body: None }
            }
            _ => Verdict::Pass,
        }
    }
}
```

Tests: `matches("POST", "/channels/1/typing")` is true; `GET` on the same route and `POST /channels/1/messages` are false; a chain run returns `Outcome::Replied { status: 204, .. }`.

---

## Common pitfalls

- **Route prefixes.** Plugins see routes without `/api/v9` (`/channels/1/messages`). Use `phoecord_core::route` helpers.
- **Snowflakes.** IDs arrive as strings in JSON and as integers in ETF. Use `Val::snowflake()` / `Val::id_at()`, never `as_str()` or `as_i64()` alone.
- **Both encodings.** Never assume JSON: `Val` covers ETF too, and `Val::str_like` keeps a rewritten string in the same shape (atom vs binary).
- **Your own actions.** Plugins that react to removals (RelationshipNotifier) must ignore what the user did themselves.
- **Bulk actions.** Anything that sends many requests goes through `host.rest` and its rate limiter, and its description says it can get an account flagged.
