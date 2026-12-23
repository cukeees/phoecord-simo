# P.96: Translate Button in Native Hover Bar

## Status

The Windows toolbar action uses a component with message-specific translate and restore handlers. It is installed at startup when Translate and `quickTranslate` are enabled and both client layouts are verified. If either layout is missing, the row or context menu remains available where supported. On Linux x86-64 the same action replaced the legacy hook; it is opt-in (`PHOECORD_HOVER_BAR=1`) until it is seen live. The Windows path is PR #1215 by an outside contributor (KAVALDi), who ran it on Stable 2.0.101989, with our changes on top (2026-12-22); the result needs a live check. The task's row: P.96 in [`docs/phase-2-plugins/README.md`](../phase-2-plugins/README.md).

## Linux

`hooks::toolbar` runs on Linux too, prepared in `worker::prepare_linux_views` and switched on in `linux::entry` once the hooks are in. `locate::hover_bar` reads the System V calls apart from the Win64 ones (`node_component`), and all of them are found on Stable 2.0.101989 (checked on the file, not in a running client). Two things differ from Windows:

- the component constructor takes the fallback node itself and boxes it, so there is no boxer to call;
- the hooks go in with the other Linux ones, in one set.

The bar's rows and buttons are Leyline nodes, not GPUI `Div`s. The legacy hook wrote a GPUI click listener into the client's own button node, which is the likely cause of its crash (not proven: no core dump was read). The toolbar action writes into nothing of the client's: it moves a component of its own into the row and draws a normal GPUI button inside it.

To check it live: start Phoenix with `PHOECORD_HOVER_BAR=1`, hover a message, press the button, then Undo. `loader.log` should have `translate: toolbar node bridge ready`, `hooks installed`, `component rendered` and `action inserted`. When a call is not found it says `toolbar unsupported node ABI` and the floating button stays.

## Earlier floating action and legacy hook

The legacy hook (`hooks/hover_bar.rs`) described below is removed.

The floating Translate button shipped in 1.4.0 and was checked live on Linux Stable 2.0.101989. The notes below record that earlier implementation.

### Goal
Move the translate button from the floating overlay into Discord's native message hover bar
alongside the reply/edit/more buttons.

### What is implemented

**Locator** — `crates/phoecord-sigs/src/locate/hover_bar.rs` (declared in `locate.rs`,
reported as `hover_bar` in `Targets::calls_report`):

Anchors on the exact `"hover-bar"` and `"hover-bar-more"` literals and reads the call graph:

| Target | 2.0.101652 RVA | Role |
|:---|:---|:---|
| `build` | `0x10d9caed` | `fn(state, row, animate) -> Div`, builds the hover bar |
| `wrap` | `0x10d9d419` | `fn(content, opacity) -> Div`, wraps it in the `"hover-bar"` container |
| `button` | `0x10dda495` | native button builder |
| `interactivity` | `0x138538d0` | hover-bar `Div` interactivity getter |
| `append` | `0x12a45bfd` | `append(row, child)` |
| `message_id` | `row + 0x6b0` | wrong: a colour pair of the theme. The id is at `state + 0x58` |
| `icon` | `Language` (0x178 on 2.0.101652) | read from the build's sorted `icons/*.svg` table |

**Hook** — `crates/phoecord-loader/src/hooks/hover_bar.rs`:

- detours `build` to capture `(state, row, message_id)` in a thread-local;
- detours `wrap` to append a button built with the client's own button builder before wrapping;
- attaches PhoeCord's click listener to the button's `Div` and routes it to Translate's
  `translate` menu action (the same action the floating button and the context menu use);
- hides the button only when the message already has a translation; the channel is looked up at
  click time (0 lets the proxy fall back to its own channel map);
- sets `ui::row_ui::set_native_translate(true)` only after the hook set installs, which hides the
  floating overlay button.

**Wiring**:

- Linux: `worker::prepare_linux_views` → `hooks::hover_bar::prepare`; `linux::entry::install_ui`
  marks the native button on after `set.install_all()`.
- Windows x64: no longer this hook; `entry::install_view_wraps` installs `hooks::toolbar` after the
  view wraps.

### Verification

- Live on 2.0.101989 (release `phoecord-loader` + `phoecord-cli`): the floating Translate button
  shows on hover, the translation card is drawn under the message inside the card bounds, and the
  answer is fast. The client stays up with no SIGSEGV.
- `cargo test --offline -p phoecord-loader --lib -- hooks::hover_bar hooks::click hooks::row_ui`:
  23 passed.
- `cargo build --offline --release -p phoecord-loader -p phoecord-cli`: built.
- `phoecord-sigs` locator verified against 2.0.101652 addresses; the 2.0.101989 addresses are
  read from the structural layout at run time.

### Default

The native hook is OFF by default: `hover_bar::prepare` logs `hover bar: off (native hover-bar
button disabled; using the floating button)` and returns without installing, so
`set_native_translate(true)` is never called and the row's floating Translate button is shown.
Set `PHOECORD_HOVER_BAR=1` to install the native `文A` button. The icon index is read from the
build's sorted icon-name table (`Language` = `0x178`); `LANGUAGE_ICON` is only the fallback.

### Why the native button is off on 2.0.101989

Installing the native button crashes the client with `fatal signal 11 (SIGSEGV) on thread main at
0x0`, about 0.2 s after `hover bar: Translate button built`, with or without the other patches.
Wrong locator targets were found and fixed along the way: on 2.0.101989 the old `interactivity`
RVA (`0x14dab5d0`) is the style getter, not the interactivity; the real element group getter is
`0x16741690` (`[div+8]`). The `Div` keeps the `Interactivity` pointer at `+0x8`. Offsets read from
the build's own structural targets (with the old values as fallback):

| Field | 2.0.101989 | Old fallback |
|:---|:---|:---|
| `Interactivity::element_id` | `+0x3c8` | `+0x390` |
| `Interactivity` group name | `+0x3f0` | `+0x3b8` |
| `Interactivity` group hover style | `+0x408` | `+0x3d0` (style box 24 bytes after the name) |
| `Interactivity` blocks hits | `+0x4ef` | `+0x4df` |

The crash is still present with the corrected getter, offsets and `arg8=1` in the button builder
call. It is unresolved; the hook stays behind `PHOECORD_HOVER_BAR=1` until the remaining
difference to the native More button is found (action tag `r9b`, `Div::id`, label, or listener).

### Fixes after live tests on 2.0.101989

- **Floating button hidden**: the row's hover group and reveal used the old group offsets
  (`+0x3b8`/`+0x3d0`); with the decoded `+0x3f0`/`+0x408` the group is written in the right
  field and the button reveals on hover.
- **Clicks on wrapped rows**: `click.rs` reads the element id at `+0x3c8` and the interactivity
  pointer at `div+8` from the build's structural targets.
- **Slow / missing translation text**: the loader subscribes to the proxy's `translate.sub`
  push (`hooks/translations.rs`), so channels and translations arrive without polling, and the
  proxy keeps recent message content to translate without an extra REST round trip.

### Earlier fixes after the first live test

- **Button missing**: `make_button` no longer requires the channel to be known in the loader,
  and logs once when the builder first runs, when the button is built, and why it was skipped.
- **Slow result**: the hover-bar click now wakes the row (`row_ui::wake_row`), asking a frame
  now and again at 250 ms (`Frames::request_entity_in`), so `Translating…` is drawn and its
  pulse keeps frames coming until the result arrives. The proxy plugin also keeps the last
  messages' text (`Translations::content_of`) and translates from it without the REST round trip.
- **Text on one line / past the card**: the kit's quote surface now holds its children in one
  inner column (grow 1, `min-width: 0`) beside the bar instead of laying each child out as a
  row item; text blocks have `min-width: 0` and shrink; the column around the body has width
  100% + `min-width: 0`; translation quotes fill the row width.

### Polish after the live result

- **Raw mention ids in the translation**: the proxy keeps each user's nick from the `mentions`
  (and `author`) of every message it sees, and replaces `<@id>` / `<@!id>` with `@nick` before
  sending the text to Google; unknown mentions stay as they are.
- **Copy the translation**: the card's footer has a "Copy" link (`phoenix-translate-copy` in en,
  pl and ru) that puts the translated text on the clipboard through `ui::clipboard::copy_text`.

### Remaining

- A live check of the toolbar button on Linux; the floating button is the default until then.
- The proxy races every resolved address when connecting, fixing the 15 s timeout when a broken
  IPv6 route was tried before IPv4 (Google Translate resolves IPv6 first).
