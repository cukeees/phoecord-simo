# Element IDs for CSS themes: what is known before recording (static, 2026-12-16, Stable 2.0.101321)

For the Midnight port (element rules, step 3). Static only: Discord was not run. The live list comes from `phoecord theme elements` (RUNBOOK 3i); this note is what to expect and check it against.

## The container layout, as the locator finds it on 2.0.101321

`phoecord_sigs::locate::elements::element_ids` (from the reference mod `03b5318` and `4a4764a`):

| What | 2.0.101321 (Windows x64) |
|:---|:---|
| `with_image_cache` around `Div::request_layout`'s body (the hooked function) | RVA `0x9aa7fb0` |
| `SmallVec<[LayoutId; 2]>::extend` over a `Div`'s children | RVA `0x9d65340` |
| `Div` → boxed `Interactivity` | `+0x8` |
| `Option<ElementId>` in `Interactivity` (`0xFF` = none) | `+0x390` |
| `Window`'s ID stack: `SmallVec<[ElementId; 32]>` | data `+0x39d0`, capacity / length `+0x3ed0`, entry `0x28` bytes |
| `ElementId::Name(SharedString)` | tag `2`, string at `+0x8` |
| `ElementId::NamedInteger(SharedString, u64)` | tag `5`, string at `+0x10` |

The hooked function takes `(window, &Option<AnyImageCache>, closure)`, the closure's first word the `Div`. When it runs, the `Div`'s own ID (if any) is already the last entry of the window's stack. 0.1.0.2208 (the old Ghidra build) has no `ElementId` `Debug` the locator reads, so it misses there; 2.0.101652, Canary, Linux and macOS were not read for this note.

## IDs to expect

Known as element IDs from the reference mod code and docs (it matches on them): `sidebar-nav`, `dm-list`, `user-panels` (the account area's panel stack), `app-body`, `dm-nitro-row`, `dm-shop-row`, `dm-quests`, `composer-field`, `autocomplete-listbox`. The reference mod docs also use `#dm` and `#chat-row-*` in selector examples.

Present as strings in 2.0.101321's data, so likely IDs, not confirmed: `guild-sidebar`, `channel-list`, `member-list`, `channel-header`, `title-bar`, `settings-sidebar`, `chat-input`, `dm-row`, `chat-row`, `user-panel`. Not found as strings: `app-mount`, `server-list`, `message-list`, `home-button`.

What a path looks like is only known once recorded: which of these sit directly under one another (`>`), and how many containers without an ID (`div`) are between them. Numbers an ID carries (`NamedInteger`: a message's, a channel's id) are not in the path. Rows of a scrolling list are laid out on their own, after the list, so their paths start at the list's ancestors' named IDs without the `div` levels above the list.

## Open

- Which ID each Midnight island maps to (server list, channel sidebar, chat, member list, user panel): from the first recording.
- The DMs icon (Home button) has no ID string found here; it may sit under `sidebar-nav` without one of its own.
