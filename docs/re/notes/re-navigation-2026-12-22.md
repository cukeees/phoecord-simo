# Going to a channel or a message from outside: the client's own link hand-off (static, 2026-12-22)

Static only: Stable `Discord.exe` 2.0.101989, compared with Canary 2.0.102113. The client was not run. RVAs are Stable's unless a line says Canary. Asked for by the 1.5.0 features that want to open a channel or jump to a message (pins, friend alerts, voice log).

**Answer: no hook is needed.** A second start of the client's exe with `--url -- discord://-/channels/<server or @me>/<channel>[/<message>]` gives the link to the running client and ends. The running client opens it as it opens a `discord://` link from a browser.

## The second start

- The command it registers for `discord://` is `"<exe>" --url -- "%1"`; its usage text says a second launch hands its URL to the running app and exits.
- `0x9ecaaea` takes the single instance. When another process holds it, `0x9eccf45` reads `app.port` in the data folder (`<root>\phoenix` for an updater install, `LIBDISCORD_DATA_DIR` when set), connects to `127.0.0.1` on that port, lets the listener take the foreground, and sends a token and its argument list. Then it ends. When nobody takes it, it says "another instance runs and didn't take this launch" and ends too.
- `0x9eccbc3` decides whether a start takes part at all. It does not with `--multi-instance`, `--logout`, `--bench`, `--account`, `--parity`, `--parity-specs`, a self-test flag, or the variable `DISCORD_DESKTOP_MULTI_INSTANCE`: such a start comes up as a Discord of its own. Canary's `0xa785891` has the same list.
- So a second start is safe only when the running client takes part. `client_link::blocked` checks that from inside the client: its own arguments, the variable, and `app.port` being there. The file is not read: speaking the token protocol ourselves would tie us to a private format for nothing.

## The running client

- `0x667fdab` is the listener's loop: a wrong token is refused ("bad token"), else the arguments go to `0x66c05ed`, which keeps the URLs (and the share arguments) and passes them to the UI thread.
- `0x8d2b295` (`deep_links.rs`) opens one there. It takes the last entry of the app's window list (`0x8d2d650`) (most likely the window used last; read from the code, not seen), and that window's account.
- `0x8d2fe91` finds what the link is: a route of the app, an invite, a gift and so on, with one log line, "deep link: nothing in the app", for none of them. `channels/…` is among the routes, and the app builds `discord://-/channels/…` links itself for its notifications.
- Canary has the same modules, messages and strings (`deep_links.rs`, `nav\deep_link_queue.rs`, `LaunchUrls`, `app.port`). Its functions were not read one by one, except the list of switches above.

## Accounts

The hand-off carries no account: `--account` does not travel with a link, it makes the start a client of its own. The link opens as the account of the window the client picks (above). `desktop.main_account` in `device_prefs.json` is the account switched to last (`phoenix_store::main_account`), so with several accounts PhoeCord hands a link over only when the asking account is that one. Not covered: a second account in a window of its own (`--open-account`) that was used last.

## Other ways, not taken

- The in-process way would be `deep_link_queue::open_in` / `0x8d2fe91` with a window and the app on the UI thread: two more structural targets and a call into the client with its own argument layout, for what the hand-off does already. It is the lead to follow if starting a process turns out too slow, or for an account that is not on screen.
- `ShellExecute` of the `discord://` link: goes to whichever client registered the scheme last, so not to the one that asked, and nowhere on a portable one.

## In PhoeCord

`Host::open_link_in_client(url)` → `transport::client_link` → on a proxy launch `modal_relay` and the loader's `modal.poll` → `loader::client_link::Here`. A start costs one short-lived process of the client.

## To check live

1. A message link of another server: the client goes there and to the message; `loader.log` says `client link: <plugin>: handed over in N ms`.
2. A DM link; a channel link without a message.
3. The client minimised or in the tray: it comes up.
4. Two accounts, the other one on screen: nothing moves, and the log or the plugin's error says why.
5. Task Manager: no second Discord stays.
