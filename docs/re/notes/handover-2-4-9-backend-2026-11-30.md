# 2.4.9: backend hand-over for the UI half (ken)

2026-11-30. The backend is in the public repo's `main`: [PR 252](https://github.com/Nanda070/phoecord/pull/252) (five plugins) and [PR 254](https://github.com/Nanda070/phoecord/pull/254) (Translate), head `1b4149bf`. Unit tests only: **nothing of it has run on Phoenix** (2.5.1). There are no addresses in this note.

The list of what is left to draw is in the 2.4.9 row of [`docs/phase-2/README.md`](https://github.com/Nanda070/phoecord/blob/main/docs/phase-2/README.md). Each model's module doc says what it holds.

## What to read

Crate `phoecord-plugins`; each `shared_*()` is the model the built-in plugin fills in this process, only while the plugin is on.

| Plugin (id) | Read with | Labels (`phoecord_loader::ui`) and notes |
|:--|:--|:--|
| `platform_indicators` | `platform_indicators::shared_presences().indicators(user)` | `labels::{platform, status}`. Vencord's `list` / `badges` / `messages` / `colorMobileIndicator` settings are not added |
| `view_icons` (new, off) | `view_icons::shared_icons().user(user, guild)`, `.server(guild)`, `.group(channel)`; `Image::picture` for a hash you have | `labels::picture` |
| `permissions_viewer` (new, off) | `permissions_viewer::shared_permissions().user(guild, user)`, `.roles(guild)`, `.channel(id)`, `.effective(guild, user, channel)` | `labels::permission(bit)`; the unknown one takes `$bit` |
| `fake_nitro` | `fake_nitro_view::shared_view().real_premium()`, `.message(id)` | `labels::{FAKE_EMOJI_NOTICE, FAKE_STICKER_NOTICE}`; ranges are byte ranges of the message's text |
| `message_logger` | `message_logger::shared_marks().get(id)`, `.in_channel(channel)` → `Mark` | `deleteStyle`, `inlineEdits`, `collapseDeleted` are not added. The two "clear" menu entries show on every message and channel |
| `translate` | `translate::shared_translations().get(id)` → `MessageTranslation`; `.dismiss(id)` | `translation::lines` (en, ru) |

## Already wired in the loader (unstyled text)

- **Profile:** `ui::profile::Models::shared().fill(&mut facts, user)` adds platforms, pictures and permissions. Picture rows are links, so text does not show them. The server is known only from the client's own profile request (`?guild_id=`): a cached profile or a DM panel has no permissions and no server pictures. The permission list can be long.
- **Message row:** `hooks::message_row` has two hooks on the same render: MessageLogger's marks, then `TranslationRowHook`. Both register when `message_logger` or `translate` is on at start.

## Translate: how a click reaches the plugin

The message menu's "Translate" is a normal Plugin API menu entry (`translate`), so it needs no new RE. A hover button translates a message by delivering the same `UiEvent::MenuAction { entry: "translate", channel_id, message_id }` to the `translate` plugin. The click itself, for that button and for "Dismiss" (which calls `dismiss(id)`), waits on the click-handler RE buslan is doing: ken's or buslan's.

While the row hook is on, the menu entry writes nothing into the chat, and nothing asks the client to redraw: the translation appears when the client next draws the row. Whether that is soon enough is unchecked.

For your own `autoTranslate` messages the text already is the translation, so the row only says "Translated from …" (Vencord shows nothing there). The model keeps what you originally wrote (`Sent { original, .. }`).

## Needs RE (not done in the backend)

- A click path and opening a URL or an image.
- Which server and channel a member list or a name belongs to.
- Client patches so replies, edit-last-message and `+:emoji:` treat deleted messages as Vencord does.
- Asking the client to redraw a row.
