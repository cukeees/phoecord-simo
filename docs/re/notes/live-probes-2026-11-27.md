# Live research probes, 2026-11-27 (Phoenix 0.1.0.2208)

Method: one DLL loaded with `--also-inject` next to the reference mod, through the proxy. int3 on each target, restore the byte, single-step, re-arm; RtlVirtualUnwind for call stacks; hit rates every 2 s. Armed 9-11 ms after injection in passes 2b and 3 (before the gateway connects). Sources: `probes/rprobe/pass1.rs`, `pass3.rs`; logs next to them. Owner at the client in pass 1 (typing, profile popout, modal, image viewer, scrolling images).

## 1. "Which vtable slot renders" — the records are not render entries
- Pass 1 armed fn0/fn1 of TitleBarModel (both records), ComposerView, ShellUserPopout (+fn2), ShellModals (both), VideoView (2), PermissionWatch (2), RailModel.
- ComposerView, ShellUserPopout, ShellModals, VideoView, RailModel: **0 hits** while the owner typed in the composer, opened a profile popout, a modal and the image viewer.
- TitleBarModel.fn1 (0x4f3eba0) and PermissionWatch.fn1 (0x4555290): 0.5–3 hits/s, always together, on state changes, never per frame; fn0 never.
- Caller of both fn1: the dispatcher 0x8784dd0 (return 0x8784ea3; 2.3.10's AnyView dispatcher, 17280 callers).
- Conclusion: these `{drop,size,align,fn0,fn1}` records are update/observer callbacks run through 0x8784dd0, not render. Rendering a given surface has to be found from the dispatcher (2.3.10) or the view's own render fn, not from these records.

## 2. The per-frame handler (ken: 2.2.3, 2.2.7)
- `0xb458fe0` is called by the inflate wrapper `0xb45d380` right after `gateway_inflate` returns (return site `0xb45d540`); hit counts of inflate, `0xb45d380` and `0xb458fe0` are identical in every 2 s window (3.5, 12, 23, 0.5 … /s).
- So `0xb458fe0` handles one inflated frame. `0xb45d380` is called from the gateway task `0x71e5430` (return `0x71e868d`); `0x71e5430` references "gateway connect", "gateway frame error", "gateway: client behind, reading paused".
- `0xb458fe0` has 3 callers: `0xb458c30` (from `0x71e5430`), `0xb45d380`, `0xb45ead0`. ABI not read yet.

## 3. IDENTIFY (ken: 2.2.4, 2.2.7 `full_ready`)
- The frame encoder `0xe1070d0`, armed from 9 ms, never sees op 2 (or op 1): only op 3, op 4, op 41 (pass 2b, 110 s). Its callers: `0x71e5430` directly, and `0x7851b30` ("gateway: background request dropped").
- `0xb45bf30` runs once at connect (331 ms after injection) and calls `0xe812c20` (from `0xb45c764`). `0xe812c20` is the only user of the `.rdata` names "ClientState guild_versions highest_last_message_id read_state_version user_guild_settings_version …" (`0x17090d80`): the `ClientState` serializer. Chain: `0xb45bf30 <- 0xb45f8b8 (in 0xb45f710) <- 0xb45e9a1 (in 0xb45e990) <- 0x71e6cf8 (gateway task 0x71e5430)`.
- So `0xb45bf30` builds IDENTIFY and `0xe812c20` serializes its `client_state`; `full_ready` in-process can empty `guild_versions` there (layout of `ClientState` not read yet).
- Timing: IDENTIFY goes out about 0.33 s after process start; PhoeCord's in-process hooks go in about 1.1 s after start, so this hook must be installed earlier than the rest (or a reconnect forced).

## 4. A tokio-tungstenite send every 30.000 s
- `0x786317c -> 0x7861b7d` ("Connection reset while sending") `-> send`, called from `0xe76d210` (references `tokio_tungstenite`), fires at 31.3, 61.3, 91.3 s exactly: a 30 s websocket keepalive on some connection. Not the gateway encoder. The gateway's op 1 heartbeat path is still unconfirmed (no `"op":1`/`"op":2` literals in the binary: built by serde).

## 5. CDN / images (buslan: 2.3.8, 2.3.9)
- The static leads `0xdc49b40` ("CDN client send") and `0x48c3938`/`0x4d19f21` (`fetch_bytes`) got **0 hits** while the owner opened an image and scrolled a channel with images.
- At that moment the process sent through **WinINet** (`WININET.dll`) and **WinHTTP** (`webio.dll`, `winhttp.dll`) on thread-pool threads (no Discord.exe frames on those stacks). Images are likely fetched through the Windows HTTP stack, not the Rust client: a hook on WinHTTP/WinINet exports (stable across builds, no signature) could see the URLs. Not yet confirmed which requests these were (pass 2's API hooks ran while no image was opened).
- Side note for 2.1.3: WinHTTP ignores `--proxy-server`; WinINet follows the system proxy. Such requests may bypass PhoeCord's proxy.

## Passes 4–5 (same day)

### The per-frame handler's arguments (`0xb458fe0`)
> **Correction (ken, phoecord-recon#2, checked live in phoecord #202):** `rcx` is not the frame record but the handler's 24-byte **sret output** (first word `-2` = nothing to do); `rdx` = session; `r8` = the frame `{0, &Vec}` (borrowed); `r9` and stack args 5/6 pass through. The text `Vec` below is reached through `r8`. Read the bullets below with this in mind.
- `rcx` = the inflated frame record; its JSON text is a `Vec<u8>` at `rcx+0x20` (cap) / `+0x28` (ptr) / `+0x30` (len). Seen: HELLO (op 10, len 0x80, cap 0x10000), op 11 (0x24), READY (0xa62c4 bytes, cap 0x100000). The same text is also reachable at `rcx+0x48->+0x8` and `r8+0x8->+0x8`.
- `rdx` = the gateway session object, the same pointer the IDENTIFY builder and the `ClientState` serializer get (it starts with `ClientState`).
- `r8` = a stack record (`r8+0x8` points to the frame record's inner part); `r9` = a small growing count (0x130, 0x1e4, 0x392: ms since connect?).
- So a frame PhoeCord makes can be handed to the client by calling `0xb458fe0` on the gateway task with a copy of a real frame record whose Vec points at PhoeCord's text (ownership: the client frees it → allocate with the client's allocator).

### `ClientState` (`0xe812c20(sret rcx, &ClientState rdx)`), from the decompile and a live dump
| Offset | Field | Live value |
|---|---|---|
| +0x00/+0x08 | `read_state_version: Option<u64>` (tag, value) | Some(0x18f7d) |
| +0x10/+0x18 | `user_guild_settings_version: Option<u64>` | Some(0x9fc) |
| +0x20/+0x28 | `user_settings_version: Option<u64>` | Some(0xf45) |
| +0x30/+0x38 | `api_code_version: Option<u64>` | Some(1) |
| +0x40 | `highest_last_message_id: Option<String>` (cap, ptr, len; None = cap `-1`... niche) | 19-char string |
| +0x58 | `private_channels_version: Option<String>` | 19-char string |
| +0x70 | `initial_guild_id: Option<…>` (`-1` = None) | None |
| +0x88 | `guild_versions`: serialized by `0xb0e7ba0`; live words `{0x2737c79c390, 0, 7}` = a `BTreeMap` `{root, height 0, len 7}` | 7 guilds |
- `full_ready` in-process: on entry of `0xe812c20` set `rdx+0x98` (the BTreeMap length) to 0, call the original, restore it. With len 0 the map iterates nothing and serializes as `{}`.
- IDENTIFY goes out ~0.33–0.47 s after start: the hook must be in before then.

### Images
- `http_send` (the REST transport) saw only `discord.com`, `api.spotify.com` and `latency.discord.media` while the owner scrolled image channels and opened profiles: CDN images do **not** pass it. `0xdc49b40`/`0x48c3938` again 0 hits.
- GIF / MP4 from Tenor (`images-ext-1.discordapp.net/external/.../media.tenor.com/...mp4`) load through **Windows Media Foundation** (`mfnetcore.dll`) → WinHTTP and WinINet/urlmon on work-queue threads. WinHTTP ignores `--proxy-server`.
- Static images: no network seen on any hooked path; they may have come from the on-disk image cache (the same channels were opened many times today). Leads for the next pass: `libdiscord_media::loader` (strings `0x16302118`, `.tmp` next to `media.discordapp.net` at `0x16302a98`, user `0x79fa335` for `0x16301d9e`), `ImageCaches` stats (`0xe3e418f`). Needs images that were never loaded (another server, or the cache cleared).

### Theme
- `App::global::<ManaTheme>()` is `0x939b2c0` (168 callers). Its return value at startup held no HSLA-looking quads within three pointer hops. A deep scan in the VEH crashed the client once (pass 4b); dropped. Find `set_global::<ManaTheme>` statically instead.

## UI pass (uiprobe, 2026-11-27): every view's render function

Method: int3 on GPUI's entity-update dispatcher `0x8784dd0` (args: rcx cx, rdx entity, r8/r9 = the entity type's name as `&str`, [rsp+0x28] closure data, [rsp+0x30] closure vtable), throttled to 3000 hits/s; per (type, call site, vtable) the first sighting. The owner went through every surface (hover, composer with emoji/GIF pickers, profile popout and full profile, a modal, the image viewer and a video, server rail, channel list, DMs, the account panel, mute/deafen, the title bar, an external link, user settings, voice). Source `probes/uiprobe.rs`, log `probes/uiprobe-17680.log`.

**Result.** Two generic wrapper functions are monomorphized once per view type (one family of size `0x1ab`, one of size `0x120`; 38 and 23 types). Each passes the view's type name to the dispatcher with a closure whose vtable's `fn1` calls exactly one type-specific function (besides a 0x20-byte shared helper `0x131148e0`). For all 44 view types both wrappers call the **same** function: that is `<V as Render>::render`. Cross-check: for `DiscordApp` it is `0x4a44984`, the `FUN_144a44984` that gpui-lifecycle.md / PR #169 named `DiscordApp::render` independently.

So the `{drop,size,align,fn0,fn1}` records found statically earlier are these closure vtables (the earlier "PermissionWatch" record `0x147a2750` is next to `PanelView`'s `0x147a2730`, and its fn1 `0x4555290` is PanelView's closure; "TitleBarModel"'s fn1 sits in ChromeView's render chain). Hook options per surface: an inline detour on `V::render`, or swapping `fn1` in the closure vtable (`.rdata`, like `http_poll`) for a PhoeCord function that calls the original and wraps the returned element.

| View type | render fn (callee of the closure) | size | wrapper 0x1ab (fn / vtable) | wrapper 0x120 (fn / vtable) |
|---|---|---|---|---|
| `discord_desktop::app::DiscordApp` | `0x4a44984` | 0x1657 | `0x5185ce0` / `0x14a122b0` | - |
| `discord_desktop::chat::pane::ChatPaneView` | `0x4c72161` | 0x3f | `0x518b260` / `0x14a15a88` | `0x454ea00` / `0x147a2cb8` |
| `discord_desktop::chat::pane_parts::MessagesView` | `0x5462574` | 0x3c | `0x518b020` / `0x14a15920` | `0x454e380` / `0x147a2ac0` |
| `discord_desktop::chat::row_view::RowView` | `0x4a3b5d9` | 0x126 | `0x518b6e0` / `0x14a160d0` | - |
| `discord_desktop::chat::typing::TypingIndicator` | `0x5914e8b` | 0x1a5a | `0x518b4a0` / `0x14a15fe0` | `0x454ed40` / `0x147a2d30` |
| `discord_desktop::media_viewer::video::VideoView` | `0x4c87bc6` | 0x1a9 | `0x5187a20` / `0x14a143b0` | `0x454d680` / `0x147a2600` |
| `discord_desktop::nav::overlays::LayerHost` | `0x510c406` | 0x1468 | - | `0x454e040` / `0x147a2a10` |
| `discord_desktop::nav::overlays::OverlayLayer` | `0x5126973` | 0x1cc | `0x518aba0` / `0x14a15848` | - |
| `discord_desktop::nav::settings::user::UserSettings` | `0x4c7c569` | 0x33 | `0x518fa60` / `0x14a183d0` | - |
| `discord_desktop::nav::settings::user::page_view::HeaderView` | `0x54651c2` | 0x13b | - | `0x4550dc0` / `0x147a3b08` |
| `discord_desktop::nav::settings::user::page_view::PageContent` | `0x5463fcf` | 0x1ea | `0x5190c60` / `0x14a18d98` | `0x4550f60` / `0x147a3b70` |
| `discord_desktop::nav::settings::user::page_view::PageScroller` | `0x54636a7` | 0x2a3 | `0x51910e0` / `0x14a18e68` | `0x45512a0` / `0x147a3c40` |
| `discord_desktop::nav::settings::user::page_view::SidebarView` | `0x5462e05` | 0x13b | `0x5190ea0` / `0x14a18e00` | `0x4551100` / `0x147a3bd8` |
| `discord_desktop::ui::rail::tile_view::RailActionView` | `0x4c7ac04` | 0x1a9 | `0x518cfa0` / `0x14a174f0` | `0x454f8a0` / `0x147a3000` |
| `discord_desktop::ui::rail::tile_view::RailDmView` | `0x4c811e9` | 0x1a6 | `0x518cb20` / `0x14a17398` | `0x454f560` / `0x147a2f48` |
| `discord_desktop::ui::rail::tile_view::RailFolderView` | `0x4c83872` | 0x1eb | `0x518d1e0` / `0x14a17578` | `0x454fa40` / `0x147a3060` |
| `discord_desktop::ui::rail::tile_view::RailTileView` | `0x4c8a8c7` | 0x2a3 | `0x518cd60` / `0x14a17418` | `0x454f700` / `0x147a2fa0` |
| `discord_desktop::ui::rail::view::RailView` | `0x4c7a410` | 0x490 | `0x518c8e0` / `0x14a171b8` | - |
| `discord_desktop::ui::sidebar::banner::GuildHeaderView` | `0x459923a` | 0x192 | `0x518df60` / `0x14a17a68` | `0x4550260` / `0x147a32b8` |
| `discord_desktop::ui::sidebar::channel_row_view::ChannelRowView` | `0x4c81435` | 0xeed | `0x518dd20` / `0x14a17870` | `0x45500c0` / `0x147a3250` |
| `discord_desktop::ui::sidebar::channels::ChannelListView` | `0x5114da7` | 0x46d | `0x518e1a0` / `0x14a17ac8` | `0x4550400` / `0x147a3318` |
| `discord_desktop::ui::sidebar::dm_row_view::DmRowView` | `0x50ef00c` | 0x1e5 | `0x518dae0` / `0x14a177d0` | `0x454ff20` / `0x147a31f0` |
| `discord_desktop::ui::user_panel_view::PanelView` | `0x50e923f` | 0x2203 | `0x5188320` / `0x14a14670` | `0x454d9c0` / `0x147a2730` |
| `discord_desktop::workspace::ChromeView` | `0x51264c2` | 0x280 | - | `0x454ccc0` / `0x147a2268` |
| `discord_desktop::workspace::Region` | `0x5122c64` | 0x23e2 | `0x5186ca0` / `0x14a12cf0` | `0x454d000` / `0x147a2308` |
| `discord_desktop::workspace::Workspace` | `0x5127a7c` | 0xb7 | `0x5186ee0` / `0x14a13790` | - |
| `discord_desktop::workspace::main_split::MainSplit` | `0x50ee78d` | 0x4c8 | - | `0x454f080` / `0x147a2de8` |
| `discord_desktop::workspace::main_split::SidePaneLayer` | `0x510ee6a` | 0x1c7 | - | `0x454eee0` / `0x147a2d88` |
| `discord_desktop_boosting::chat::boost_easter_egg::EggView` | `0x2bd210c` | 0x1d9 | `0x2b45d10` / `0x136b0b68` | - |
| `discord_desktop_channel_members::member_row_view::MemberRowView` | `0x29e5b9d` | 0x895 | - | `0x10e6f060` / `0x176ae7f8` |
| `discord_desktop_expressions::chat::accessories::sticker_flight::StickerFlights` | `0x207f936` | 0xc6f | `0x2097590` / `0x135b4fb8` | - |
| `discord_desktop_expressions::chat::emoji_picker::PickerView` | `0x2023592` | 0x439 | `0x2096c90` / `0x135b4de8` | - |
| `discord_desktop_expressions::chat::gif_picker::GifPicker` | `0x1fe92ea` | 0x31 | `0x2096a50` / `0x135b4d88` | - |
| `discord_desktop_expressions::chat::sticker_picker::StickerTab` | `0x1f6e16b` | 0x1df8 | `0x2096ed0` / `0x135b4e50` | - |
| `discord_desktop_features_ui::features_ui::hover_roll::RollView` | `0x9dd2764` | 0x198 | `0x9c3bc50` / `0x166d6588` | - |
| `discord_desktop_friends::nav::friends::FriendsPage` | `0x1ccfe46` | 0x2050 | `0x1c355c0` / `0x1355eb68` | - |
| `discord_desktop_guild_discovery::nav::create_guild::AddServer` | `0x1a3c4d3` | 0x89f | `0xc8d9840` / `0x16bc5800` | - |
| `discord_desktop_platform::frame::Frame` | `0x5b4c99b` | 0x966 | `0x5185860` / `0x14a11ab0` | - |
| `discord_desktop_premium::nav::premium_wow_moment::PremiumWowMoment` | `0x107ef16` | 0xb24 | `0x115aa40` / `0x1346aad8` | - |
| `discord_desktop_profile::nav::profile::ProfileView` | `0xb87866e` | 0x83c | `0xa9a250` / `0x133b2fb8` | - |
| `discord_desktop_quests::nav::quest_bar::QuestBar` | `0x77ef49` | 0x171c | `0xb2c1a90` / `0x169be850` | - |
| `discord_desktop_search::nav::search::SearchBar` | `0x5f7695` | 0x2222 | `0x61be70` / `0x13348998` | - |
| `discord_desktop_voice::voice::ping_chip::PingChip` | `0x399a20f` | 0x48c | `0x3594040` / `0x137a4c68` | - |
| `discord_desktop_voice::voice::voice_invite_suggestions::VoiceInviteSuggestionsButton` | `0x377c485` | 0x39f0 | `0x3592c00` / `0x137a48a0` | - |

Surfaces → views: 2.3.4 `RowView`; 2.3.12 `nav::overlays::LayerHost`, `OverlayLayer`, `create_guild::AddServer` (the modal stack itself is `mana_gpui::components::layers::Layers`, not in these families); 2.3.14 `profile::ProfileView` (`status::AccountPopout` seen, not in the families); 2.3.15 the emoji `PickerView`, `GifPicker`, `StickerTab`, `TypingIndicator` (`ComposerView` itself never passed the dispatcher; the input is `gpui_base::input::state::InputBaseState<TextareaMode>`); 2.3.16 `PingChip`, `VoiceInviteSuggestionsButton` (`voice::VoiceUi`, `CallWindows`, `DmCallView` seen, not in the families); 2.3.17 `user_panel_view::PanelView`; 2.3.18 `media_viewer::video::VideoView` (`media_viewer::view::Viewer` and `discord_desktop_video::player::VideoPlayer` seen, other wrapper); 2.3.19 `RailView`, `RailTileView`, `RailFolderView`, `RailDmView`, `RailActionView`, `ChannelListView`, `ChannelRowView`, `DmRowView`, `GuildHeaderView`, `MemberRowView`; 2.3.21 `DiscordApp`, `OverlayLayer`; 2.3.22 settings `UserSettings`, `PageContent`, `SidebarView`, `HeaderView`, `PageScroller`; 2.3.23 `workspace::ChromeView` (the window chrome; its render calls the title bar). Not found here: user names (2.3.13: names render inside `RowView`/`MemberRowView`/`RichTextState`), context menus' own view (`mana_html::context_menu::ContextMenuView` seen).

2.3.20: the external link opened with no "leaving Discord" prompt (the domain may be trusted, or another mod patches it); `permission_watch::PermissionWatch` updates were seen (3 sites).

## UI pass 2 (uiprobe2): composer, call panel, names, link dialog, role menu

Same dispatcher probe, plus full call stacks for chosen types (`probes/uiprobe2.rs`; annotated stacks in `probes/uiprobe2-analysis.txt`). The owner typed in the composer, hovered names, right-clicked a role, joined a voice channel and a DM call, clicked an external link.

- **2.3.15 composer:** `discord_desktop::chat::pane_parts::ComposerView` passes the dispatcher through a third wrapper family (`0x4c8be00`, size 0xaf, references the type name; vtable `0x149933d8`), whose closure `0x4b16e50` calls `0x5462da9` (0x3c bytes, the same trampoline shape as `MessagesView`'s render `0x5462574`): the composer's render. A live stack runs `0x4c8be00 -> 0x4b16e50 -> 0x5462da9 -> … -> RichTextState` (the composer's text). Also seen: `chat::composer_slots::LimitAnnouncer` (wrapper `0x28579aa`). The text input state is `InputBaseState<TextareaMode>`; its updates come from input events (`0x6428330`/`0x6428660`/`0x64284b0`), not from a render.
- **2.3.16 call panel:** `voice::VoiceUi`'s main function `0xe190c7c` (0x3d48 bytes, references `VoiceUi` many times) runs from the event loop and updates `CallWindows` (`0x509b522`); `DmCallView`'s render `0x57d915d`; also seen `call_models::CallView` (wrapper `0x34d3ecd`), `CallPage`, `dm_call_layout::DmCallLayout`, many `VoiceUi` closures (`0x36dfdb0`, `0x37696c5`, …).
- **2.3.13 names:** no view of their own. Seen: the DM header name hover `ui::dm_header_name::AkaHover` (its wrapper `0x5022219`, 0x6c20 bytes, is the DM header's render: "dm-header-activity", the header actions); names in chat render inside `RowView`, in the member list inside `MemberRowView`'s render `0x29e5b9d`. Hook those renders.
- **2.3.20 link prompt:** `discord_desktop_chat::chat::dialogs::masked_link::MaskedLinkDialog` (site `0x2990067`, vtable `0x13686d78`, render `0x27de9a8`) appeared when the owner clicked the link in UI pass 1, although the link opened at once: AlwaysTrust can skip this dialog at its construction.
- **2.3.11 role menu:** right-click on a role opens the shared `mana_html::context_menu::ContextMenuView` (render wrapper `0x949a090`; built by `0xab2df00 <- 0xab3afe0 <- 0x615c5f0`, the generic open-context-menu step, from per-menu openers `0xba35420`, `0x6037550`, `0x8612400`). The role menu's builders are the three functions that use "Copy Role ID": `0x15ca756`, `0x16dc05f`, `0x3ef57b6`; its entries go through the shared builder (2.3.11's note), so the anchor is the "Copy Role ID" entry by label.
- **2.3.12 modals:** `mana_gpui::components::layers::ModalBody` and `floating::layers::Layer` stacks recorded; `LayerHost`/`OverlayLayer` renders are in the table above.
- Message menu view type: `discord_desktop::chat::context_menu::MessageMenu` / `MessageMenuLayer` (2.3.5's menu as a view).

## Net probe passes (2.3.8, 2.3.9) — images

- **Probe:** `probes/netprobe`, then `netprobe2` (source in the session scratchpad; log copies in `probes/netprobe-23656.log`, `probes/netprobe2-16388.log`). `netprobe2` = int3 on the frame handler, `http_send`, 40 callees of the gateway functions, and ws2_32/WinHTTP/WinINet entry points.
- **Crash:** with `hyper_send_request` (`0xb4d4f79`) or `hyper_pool` (`0xff3e650`) armed, Phoenix dies about 0.5 s after start (access violation); the likely cause is the host scanner reading bad pointers, not the int3. Without them the probe runs stably (48 targets).
- **Result:** `cdn.discordapp.com` and `media.discordapp.net` are resolved once, at about 92 ms (`getaddrinfo`, a blocking-pool worker thread, stack in the log), a pre-connect. While the owner scrolled images in a new channel, opened profiles and a full-screen image, no new resolve and no new `connect` appeared: pictures use pooled connections, so DNS/connect hooks cannot see them. `http_send` stayed at the 0.5/s background rate with short bursts (peak 7.5/s) that are not tied to pictures.
- **Next:** fix the hyper probe (guard the pointer reads, arm `hyper_send_request` alone) and repeat the pass with never-loaded images; read the request URL from the hyper request, not from DNS.

## 2.3.8 RE session, static pre-check before the live pass (2026-11-27)

- Both crashing probe targets are real function starts per `.pdata` (`tools/bin.py` `func_of`): `hyper_send_request` `0xb4d4f79` (prologue `55 41 57 41 56 41 55 41 54 56 57 53 48 81 ec 78 02 00 00`, 2 direct callers) and `hyper_pool` `0xff3e650` (`55 41 57 … b8 98 18 00 00 e8` = `__chkstk` frame of 0x1898, 0 direct callers, vtable/indirect only). Whole-instruction prologues, no RIP-relative operand: an int3 on the first byte is valid. So the int3 is not the crash cause; the pointer reads in `netprobe2`'s argument scanner are (as already suspected).
- The `netprobe2` source is not in this repo (it lived in a session scratchpad), so the fix cannot be applied to it. Plan: take `probes/rprobe/pass5.rs` (it already has `data_ok`/`VirtualQuery` guards, VEH step-and-rearm and `RtlVirtualUnwind` stacks), set `TARGETS` to `hyper_send_request` alone, and instead of a typed read log only: hit rate, the first 10 stacks, and the raw `rcx/rdx/r8/r9` values plus a guarded scan (`data_ok` on every hop, max 3 hops, 0x100 bytes each) for the ASCII bytes `cdn.discordapp` / `media.discordapp` / `/avatars/` / `/banners/`. Then arm `0xff3e650` alone, then both.
- Needs the owner (not done): Phoenix running through `--also-inject` with the rebuilt DLL, logged in, and images that were never loaded (clear the image cache first, or open a server/channel never opened on this machine), then scroll, open profiles with banners/decorations, open an image full screen. Stop-point: no live run was attempted by this session.

### Result of the live pass (same session, 2026-11-27, Phoenix 0.1.0.2208; the probe is `rprobe6`, a copy of `pass5.rs` with `hyper_send_request` alone and a guarded argument scan; its scratchpad copy is not kept)
- **Crash fixed.** Cause: the old scanner `find_json` read 28 bytes at a pointee that can cross into an unreadable page. With every read through `ReadProcessMemory` and no `find_json`, `hyper_send_request` (`0xb4d4f79`) stays armed from 3 ms after injection and Phoenix lives (checked over 30 s, 40+ hits).
- **What `hyper_send_request` is.** It runs at ~20/s at start, then ~2/s, and its arguments (rcx, r8, r9) reach `https://cdn.discordapp.com/avatars/<id>/<hash>.webp?size=80`, `/icons/…?size=20`, `/clan-badges/…?size=16`, `/media/v1/collectibles-shop/<id>/static` and animated variants, `media.discordapp.net/attachments/…`, AND REST URLs (`discord.com/api/v9/...`, `status.discord.com`). So CDN images do go through the in-process hyper client, the same layer as REST. The URL Strings sit 2–4 pointer hops deep in a future's state (paths vary per hit, e.g. `r9+0x58>+0x20>+0xe0`, `r8+0x30>+0x60>+0xe8`), so this function is a poor place to rewrite a URL; it is good to observe.
- **Better target: libdiscord_media's URL builders.** The literal pool at `0x162ff500..0x16300500` (strings `/avatars/`, `/banners/`, `/clan-badges/`, `.png?size=`, `&passthrough=`, `&keep_aspect_ratio=true`, `/avatar-decoration-presets/`, `/embed/avatars/`, `getEmojiURL`, `/emojis/`, `/guild-events/`, `https://cdn.discordapp.com` + `https://media.discordapp.net`) is referenced from per-asset functions, found by `lea` xrefs (`tools/bin.py`): `0x79e6171` avatar (55 callers), `0x79e6313` user banner (18), `0x79e664c` guild banner (7), `0x79e64af` channel icon (10), `0x79e5a61` guild icon (57), `0x79e8335` app icon (42), `0x79e860e` avatar-decoration preset (`/avatar-decoration-presets/`, `&keep_aspect_ratio=true` at `0x79e8591`), `0x79e86a3` default avatar, `0x79e8727` emoji (size appended), `0x79e8816` guild event image, `0x79ecda5`/`0x79ecb84` clan badge, `0x79e694b` the base-host chooser (1 caller `0x79e5e10`), `0x79f54cf`/`0x79f6aeb` the `size=` appenders, `0x79e8d4a` `.png`/`keep_aspect` (6 callers). Only static: nothing armed on them live, calling convention and output layout NOT read.
- **Not done:** Ghidra decompiles of these (headless run stopped before output; `tools/gh.sh` points at an old scratchpad: use project `../ghidra-workspace/PhoenixProject`), a live pass with entry+return dumps on `0x79e6171`, `0x79e6313`, `0x79e860e`, then the hook design (rewrite the returned URL / `size=`). The first launch of `phoecord launch` created a new CA at `%APPDATA%\phoecord\ca.pem`.
