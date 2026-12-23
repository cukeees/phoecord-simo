# P.25: the voice user row in the channel list (static, Phoenix 0.1.0.2498, 2026-12-08)

For P.25 (CallTimer's hover card, PR Nanda070/phoecord#372). Static only, the client was not run. Tools: `tools/bin.py` + capstone on `%LOCALAPPDATA%\DiscordPhoenix\app\Discord.exe` (FileVersion 0.1.0.2498). RVAs below.

## Not a view of its own

There is no `VoiceUserRowView`. Voice users under a voice channel are drawn by `discord-desktop-voice`, source `discord-desktop-voice/src/ui/sidebar_voice/rows.rs` (path at `0x133363b8`; module `discord_desktop_voice::ui::sidebar_voice::rows`, types `Connection`, `VoiceUserDragImage`). The channel list does not call it directly: `ChannelRowView`'s render (`channel_row_render`, `0xb41f63` on 2498 by the masked signature) reaches none of the functions below in 5 levels of direct calls.

The voice crate's init, `0xffbc4` (`discord-desktop-voice/src/lib.rs` ~217), passes a table of callbacks at **`0x1339bae8`**: `0x66ec970`, `0x66f0140`, `0xb36830`, `0xb01be0`, `0x66f0770`, … This is most likely how the voice crate plugs its rows into the channel list (the channel list crate has `discord_desktop_channel_list::rows::ChannelRowsWorkspaceExt`). Not confirmed which trait.

## Functions (rows.rs line numbers from panic `Location`s)

| RVA | rows.rs lines | What it looks like |
|---|---|---|
| `0x66ec970` | 246–377 | Row dispatcher: switches on a kind byte `*(arg6) - 7` in 7..10 (jump table at `0x66ec9ef`+…: 7 → `0x66eca09`, 8 → `0x66ecdfa`, 9 → `0x66eca99`, 10 → `0x66ecbcc`). Kind 7 clones `arg7` (an `Arc`-or-`-1` word at `+0`, a `u16` at `+0x18`) and calls the row builder. Frame 0x9f8. |
| **`0x67c469c`** | 578–981 | **The voice user row builder.** Uses element ids `voice-user-name-box` / `voice-user-name-leaf` (`0x1336f2d0`). Callers: `0x66ec970` (site `0x66edad5`), `0x652bd80` (a closure, vtable `0x133379d0`, built in `0x65c18a0`), `0x6a3a3bd`. |
| `0x66f04d7` | 93–96 | A predicate (returns `al`), uses `ConnectedVoiceUser`; called from the builder at `0x67c4b94`. |
| `0x67c910f` | — | Called from the dispatcher (kind 7 path, `0x66ecbc4`). |
| `0x66ac791`, `0x6458129` | — | `rtc_voice_users_ui.rs`: the call panel's user list (`rtc-voice-users`, `rtc-voice-user`), **not** the sidebar. |

## `0x67c469c`'s arguments (Win64)

Frame: `sub rsp, 0xde8`, `rbp = rsp + 0x80`, so stack arg *n* (n ≥ 5) is at `rbp + 0xdd0 + 8·(n−5)`.

- `rcx` = out: a 0x20-byte element. The callers copy those 32 bytes and hand them on (`0x553490`, a child push), so **the row's element is the whole `out`**, not `out+0x40` as for views.
- `rdx`, kept at `[rbp+0xcc8]`, is passed on as `rcx` to `0x66f04d7`.
- `r8` = a flag (1 from all three callers). When set, `r9` is a key looked up in a map at `(*[rbp+0x428]) + 0xa4c8` (`0x1f68a20`) → `+0x3c8`. **`r9` is the best candidate for the user id** (from the dispatcher it is the dispatcher's own `r9`, saved at `[rbp+0x8e0]`; from `0x652bd80` it is `[[rbp+0x40]+8]`).
- arg5 (`[rbp+0xdd0]`) = a struct pointer; its `+0x48` is read first (`[rbp+0xd18]`) and passed to `0x66f04d7`.
- arg6 = a 0x28-byte struct (the dispatcher's clone of its `arg7`: an `Arc` at `+0`, …, `u16` at `+0x18`): the voice state / member, likely.
- arg7 = a byte (2 from the closure, `dil` from the dispatcher).
- arg9 (`[rbp+0xdf0]`, `r14`) = window/cx (`*r14` → `0x19add0`).

## Still open: needs a live run (a voice channel with people in it)

1. Confirm `r9` of `0x67c469c` is the user id: an entry detour logging `r8`, `r9`, arg5+0x48 and arg6's first words, checked against the gateway's `VOICE_STATE_UPDATE` user ids.
2. Confirm the hover card can go on the 0x20-byte `out` at the builder's exit (the element the channel list places), or whether a wrapper (`0x553490`'s caller) is a better place.
3. A masked signature for `0x67c469c` and a check that it is unique on 2498 (`phoecord check`).

Nothing from here goes into the public repository but the masked signature and the offsets the hook needs.

## Signature (found once on 0.1.0.2498, by a scan of `.text`; not yet through `phoecord check`)

`voice_user_row` = `0x67c469c`, masked on the frame size and every `rbp` displacement:

```
55 41 57 41 56 41 55 41 54 56 57 53 48 81 EC ?? ?? ?? ?? 48 8D AC 24 80 00 00 00 48 C7 85 ?? ?? ?? ?? FE FF FF FF 48 89 95 ?? ?? ?? ?? 49 89 CF 4C 8B B5 ?? ?? ?? ?? 4C 89 85 ?? ?? ?? ?? 4C 89 8D ?? ?? ?? ??
```
