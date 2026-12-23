# 2.3.18 media: Viewer, VideoPlayer, image actions (RE for buslan, 2026-11-27)

Static only (tools/bin.py, x86.py over the installed 0.1.0.2208 `Discord.exe`); Phoenix not run in this pass. Source for the live facts: `probes/uiprobe-17680.log`, `probes/uiprobe2-13852.log`. Every address is an RVA of this build only.

## 1. The third wrapper

**Third generic wrapper family: size `0xaf`, 221 instances in the binary (one per view type), all the same code.** Same job as the other two families (`0x1ab`, `0x120`): packs `{&cx_arg, entity, &mut slot}` into a closure, calls the entity-update dispatcher `0x8784dd0` with the type name (`lea r8` + `push len; pop r9`) and the closure vtable `{drop, size 0x18, align 8, fn0, fn1}` (`lea rcx,[rip+vt]; mov [rsp+0x28],rcx`), then returns the slot (`[rbp-0x30]` non-zero or the "must be set" panic `0x14990818` through `0x131148e0`).

Prologue (the whole family, the first 25 bytes are identical): `55 56 48 81 ec 88 00 00 00 48 8d ac 24 80 00 00 00 48 c7 45 00 fe ff ff ff`. The family sits contiguously in `.text` at a `0xfb` stride inside the discord_desktop crate (`0x4c8b046` Splash … `0x4c8db6a` page_view), plus the same shape in other crates (premium, conjure, voice, quests, profile, ... , listed by `calls_to(0x8784dd0)` with size `0xaf`).

| View | wrapper (size 0xaf) | closure vtable | closure `fn1` (size 0xf3) | callee of `fn1` = `V::render` |
|---|---|---|---|---|
| `media_viewer::view::Viewer` | `0x4c8b628` (dispatcher return site `0x4c8b691`) | `0x14992e08` | `0x4b13db0` | **`0x50f40ea`** |
| `media_viewer::video::VideoView` | `0x4c8b723` (site `0x4c8b78c`) | `0x14992e60` | `0x4b13f50` | `0x4c87bc6` (same as the other two families, confirms the pattern) |
| `media_viewer::video::fullscreen::Host` | `0x4c8c8c9` | not probed | not probed | not resolved this pass |
| `chat::pane_parts::ComposerView` | `0x4c8be00` | `0x149933d8` | `0x4b16e50` | `0x5462da9` (as in live-probes 2.3.15) |

`fn1` shape (size `0xf3`, identical for every instance; the type-specific callee is the single `call` at `+0x89`): `mov rax,[rcx]; mov rbx,[rax]; and [rax],0` (take the `Option` out), `call [rip]` (a gpui TLS/context getter, `0x17e47cf0`), a `pcmpeqb`/`pmovmskb` compare against a 16-byte type id in `.rdata` (Viewer `0x1365aa10`, VideoView `0x135a2b10`), `call 0x8774940`, then the render with `rcx=&out(0x28 bytes at rbp-0x60), rdx=window, r8=entity, r9=&cx(rbp+0x28)`. The type-id check is how the dispatcher guards the downcast.

**Correction to the brief.** `Viewer` is not only behind the third wrapper: it also has a `0x120` wrapper, `0x454d4e0` (closure vtable `0x147a25a8`, `fn1` `0x4554bd0`, calls the same `0x50f40ea`; type string `discord_desktop::media_viewer::view::Viewer`, len `0x2b`). The probe saw only the `0xaf` one (first sighting per type/site/vtable is logged, and this closure never ran in the session), but static xrefs prove it: callers of `0x50f40ea` are exactly `0x4554bd0` and `0x4b13db0`. There is no `0x1ab` wrapper for `Viewer`. So the generic render wrap (matvee's 2.3.1/2.2.5 family hooks) reaches `Viewer` through the `0x120` family like every other view, and the `0xaf` family is a second route; hook `0x50f40ea` itself to cover both.

## 2. Render / build entry functions

| Function | RVA | Size | Notes |
|---|---|---|---|
| `Viewer::render` | **`0x50f40ea`** | `0x1f08` | prologue `55 41 57 41 56 41 55 41 54 56 57 53 48 81 ec 88 09 00 00 48 8d ac 24 80` (8 pushes, `sub rsp,0x988`). Args as above: `rcx` sret (0x28 bytes, the returned element), `rdx` window, `r8` the entity (`&Viewer`), `r9` `&mut App`. Callers: only the two closures `0x4554bd0`, `0x4b13db0`. Not decompiled (size), not disassembled past the prologue. |
| `VideoView::render` | `0x4c87bc6` | `0x1a9` | already known (live-probes UI pass); its 6 other closures (`0x4554d70`, `0x4b13f50`, `0x51d9ee0`, ...) all reach it. |
| other `Viewer` closures seen live | `0x53e4c00`, `0x4f4bf50`, `0x2773f20`, `0x2774050`, `0x4f4c380`, `0x4f4c110`, `0x4f4bd30` | `0x103`-`0x175` | not renders: they call small `Viewer` methods (`0x8de88fd`, `0x9fb0a30`, `0x4f9fb82`, `0x5090e58`, `0x28338e0`, ...) through `cx.update` from event handlers (keys, clicks, zoom). Not needed for the hooks; listed so nobody mistakes them for the render. |

**`discord_desktop_video::player::VideoPlayer` is not a view.** No render wrapper of any family exists for it: its dispatcher sites are 8 update closures inside bigger functions (`0xace0709`, `0xac3cc30`, `0xddeae80`, `0x9c142ea` (x3), `0xac3bc50`, plus the 0xb9-byte `0x4a73157`, which reads `[rcx+0x58]` and calls `0x9c15c90` first, not the render shape). It is a plain entity (the player/controller) that other views update. What renders the video is `discord_desktop_video::video::Stage` (+ `video::Watch`), seen live with ~200-230 updates per 2 s next to `VideoView` (`uiprobe-17680.log` WINDOW lines): `Stage` is the per-frame view; `VideoView` embeds it. The `VideoPlayer` methods reachable from its update closures (the real API surface for a plugin that controls playback):

| closure `fn1` | vtable | what it calls (callee RVA, size) |
|---|---|---|
| `0x4b01370` (site `0x4a731e1`, wrapper `0x4a73157`) | `0x14990998` | `0xac42152` (0x15, calls `0xac3a85c`) |
| `0x9c12be0` | `0x166d0988` | `0xac42167` (0x61, 4 callers) |
| `0x9c129a0` | `0x166d0938` | `0xac40916` (0x4d) |
| `0x9c12ad0` | `0x166d0960` | `0xac44e5f` (0x91), `0xac44a8c` (0x2cd), `0xac4154f` (0x173) |
| `0xacde920` | `0x1687d058` | `0xac3e63b` (0x89), `0xac3e6c4` (0x5d8) |
| `0xac3d630` | `0x168649e8` | `0xac422ab` (0x142b, the largest: probably the state machine step) , `0xac3b470` |
| `0xddec740` | `0x16eec6b0` | `0xac401c9`, `0xac3fec8`, `0xac40460` (small helpers 0x30-0x55) |
| `0xac3d3d0` | `0x16864998` | `0xac407e1`, `0xac3f99c` (0x9a), `0xac3a85c` (0x1e), `0xac3ab3a` |

Names for these are not recovered (no strings; they are leaf methods). If buslan needs a specific one (pause, seek, volume, "is playing"), the next step is a live probe, see section 5. For ImageZoom / BlurNSFW / PictureInPicture the render hooks on `Viewer` (`0x50f40ea`) and `VideoView` (`0x4c87bc6`) are enough; `VideoPlayer` is not needed for them.

## 3. Image actions

All three async ops and the two top-level actions are the `media_viewer::view` generic functions; their names only survive as parts of nested closure type names in one concatenated blob (`0x14724d08`...), so every `fetch_bytes<...>` is a separate monomorphized copy.

**`fetch_bytes` (4 copies in the `discord_desktop` crate, each an entry of `0x18e` bytes with a 0xb5-byte constructor guard):**

| Instantiation (callback type) | guard / ctor | entry |
|---|---|---|
| `fetch_bytes<Box<dyn FnOnce(Option<(Option<String>,Vec<u8>)>, &mut Window, &mut App)>>` | `0x4d19f21` | `0x4ce2cfc` (known from 2.3.8) |
| `fetch_bytes<copy_image_url<copy_image::{{closure}}>::{{closure}}>` | `0x4d1a02a` | **`0x4ce2f4c`** |
| `fetch_bytes<save_image_then<save_image::{{closure}}>::{{closure}}>` | `0x4d1a133` | **`0x4ce319c`** |
| `fetch_bytes_app<chat::text_preview::download::{{closure}}>` | `0x4d1a23c` | `0x4ce33ec` (known; the text-preview download, not images) |

Four more copies exist in the `discord_desktop_chat` crate (guards `0xd79e4a5`, `0xd79e5ae`, `0xd79e6b7`, `0xd79e7c0`, entries `0xd7970aa`, `0xd7972fa`, `0xd79754a`, `0xd79779a`): `copy_image_url` for `chat::dialogs::forward::ForwardDialog` and for `chat::viewer::view::more_entries`, `save_image_then` for `chat::viewer::view::top_bar`, and one for `chat::video_player::unsupported::open_in_d...` (open in default app). Their callers: `0xd7970aa` <- `0xd808c19` <- `0xd8096f7` <- `0xd820a00` <- `0xd8320e0`; `0xd7972fa` <- `0xd808ed2` <- `0xd8097e8` <- `0xd8098de` <- `0xd7d7830`; `0xd79754a` <- `0xd809188` <- `0xd809b34` <- `0xd81d7c0` <- `0xd831e00`; `0xd79779a` <- `0xd809438` <- `0x287ee1d` <- `0x2836ee4` <- `0xd81eff0`.

**The two actions of the media viewer itself (discord_desktop crate):**

| Function | RVA | Size | Reads |
|---|---|---|---|
| `copy_image_url<F>` (the copy helper, calls `fetch_bytes`) | `0x4e72622` | `0x1bf` | args: `rcx` = out future/state, `rdx` = `&mut App`, `r8` = `&mut Window`, `r9` = 0x38-byte callback struct (`copy_image::{{closure}}`); clones the `Arc<Client>` (`lock inc [rsi]`) via `0x5fde8a0`/`0x8de698f`, builds a `0x130`-byte request on the stack, calls `0x4ce2f4c`. Called only by `0x4e72b8a` (0x88). |
| `copy_image` (the viewer's action) | `0x4e72c4a` | `0xbd` | `rcx` = `&Viewer`, `rdx`, `r8` = window/cx; reads the image URL parts from `Viewer+0x148` and `+0x160` (two 0x18-byte strings: the full-size and the proxied URL, picked by `cmp [..],-1` = `Option::None`), clones the shared handle at `Viewer+0xb8` (`0x8075d20`), calls `0x4e72b8a` -> `0x4e72622`. |
| `save_image_then<F>` | `0x4e728df` | `0x1af` | same shape as `copy_image_url`, `r9` = 0x18-byte callback, calls `0x4ce319c`. Called only by `0x4e7301c` (0xa9). |
| `save_image` (the viewer's action) | `0x4e7301c` | `0xa9` | `rcx` = `&Viewer`, `rdx`, `r8`; takes the URL from `0xb3ebfad(&Viewer)`, same `Viewer+0xb8` handle; when no URL (`-1`) it calls the cold path `0x5091e93` instead. |

Neither `0x4e72c4a` nor `0x4e7301c` has a direct `call`/`lea`/`.rdata` pointer reference in the static index (the one "caller" in the table is a false hit inside padding). They are reached through something the static index does not follow (an inlined closure vtable in a part of the image the tools skip, or a `jmp` through a computed target). So the static chain stops one level above the action functions. The *real* callers (the click handler of the "Copy Image" / "Save Image" entries) need the live probe in section 5.

**The image context menu** (the inline menu on an image inside a message, "image-context"): `0x280203f` (`0xe5d` bytes; referenced by `"image-context"`, `"Image Actions"` / `IMAGE_ACTIONS_MENU_LABEL`, `Copy Image` / `COPY_IMAGE_MENU_ITEM`, `Save Image`, `Share`; entry ids `copy-image`, `save-image`). It builds its entries by the shared `push_entry` `0x2814c4e` (same as the message menu `0x2816d4c`, 2.3.5/2.3.6) and the label/id strings through `0x89b0190`. Callers: `0x27f25b0`, `0x27f25f0`. A second builder with the same two entries is `0x2833b82` (`0xd94`, caller `0x299f800`; probably the viewer's own `more_entries`/top bar menu). Other users of the same strings, not media-viewer-specific: `0x2816d4c` (the "..." message menu), `0x296df49` (activity share, `0x60ad`), `0x1314830`, `0x4b05210`, `0x45807b8`, `0x4630100` (Copy Image **Link** menus: events, roles).

## 4. What a plugin can anchor on (summary for buslan)

- ImageZoom, BlurNSFW on the viewer: hook `Viewer::render` `0x50f40ea` (covers both the `0x120` and `0xaf` wrapper routes); for video, `VideoView::render` `0x4c87bc6`.
- PictureInPicture: `VideoView::render` for the in-viewer button; the player entity is `VideoPlayer` (section 2), but its methods are not named yet.
- Copy / save: `0x4e72c4a` and `0x4e7301c` are the leaf actions (confirmed by the nested type names and the call to `fetch_bytes` instantiated for `copy_image`/`save_image`); signature of both: `(&Viewer, &mut Window?, &mut App?)` with the last two args unverified.
- BiggerStreamPreview: no code found this pass (not asked); `video::Stage` is the likely per-frame view.

## 5. Open RE for Nanda, and hook checks for the task owner

Planned plugins of 2.3.18 (plan §2.3.18): ImageZoom, PictureInPicture, BlurNSFW, BiggerStreamPreview.

**Open RE for Nanda (only what a planned plugin needs):**

1. **PictureInPicture: which `VideoPlayer` method is pause / seek / volume / fullscreen** (section 2 table), only if the plugin has to keep or hand over playback state when the video moves out of the viewer. If the pop-out is built from `VideoView`'s render alone, this is not needed. Probe: int3 on `0xac42167`, `0xac44e5f`, `0xac4154f`, `0xac422ab`, `0xac3e6c4`, `0xac40916`, `0xac44a8c`, with rcx..r9 and the stack, while pausing, seeking, changing volume and toggling fullscreen on one video in the viewer. buslan decides first whether PiP needs it.
2. **BiggerStreamPreview: the stream preview's own view**: not found in this pass (`video::Stage` is only a likely candidate, not confirmed). Needs a static pass on the stream preview tile (voice/stream area), then the same locator work.

**Dropped, no planned plugin needs them:** the true callers of `copy_image` / `save_image` / the `fetch_bytes` entries. ImageZoom, BlurNSFW, PictureInPicture and BiggerStreamPreview only wrap the render of an image or video element; none intercepts Copy Image or Save Image. The functions stay located in section 3 for later.

**Hook checks for buslan (task owner):**

- Confirm the `Viewer` render pick: int3 or the hook itself on `0x50f40ea` with an image open; one hit per redraw, rcx the sret, r8 the `Viewer`. The `Viewer` closures were already seen live (`probes/uiprobe-17680.log`, `uiprobe2-13852.log`), so this is the test of the hook, not new RE.
