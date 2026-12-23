# P.15 / P.16 / 2.3.18 / P.53 media probe (jinjer, 2026-12-07)

This is a read-only live probe for four tasks:
- **P.15 BlurNSFW:** blur the picture itself, not dim the whole row.
- **P.16 VoiceDownload:** a button on the voice message player.
- **2.3.18 ImageZoom and PictureInPicture:** zoom with the wheel and a lens in the media viewer, and a pop-out for the video view.
- **P.53 ImageLink:** whether a message that is only a link to a picture still shows the link's text.

The same run also answers by eye three questions for P.48, P.50 and P.56 (step 7).

## Status after buslan's run (issue #10, 2026-12-08)

- **By eye: done.** P.48: a YouTube preview plays inline (WebView2). P.50: a Spotify preview plays inline. P.56: the avatar crop dialog has a zoom slider with a real range.
- **The media index stays empty on 0.1.0.2498** until task 2.4.28 (ken): in-process cannot start on 2498, and on the proxy transport the loader sees no gateway dispatch. So `hit`/`size` lines and `kinds=` stay empty for now; the element trees and the viewer's state do not need the index.
- **`Viewer` and `VideoView` gave `root=none nodes=0`**, and `Viewer`'s `fields` was empty. Fixed in this patch (v2, on main `d1fd1fd4`):
  - when `out` holds no `AnyElement`, the walk starts from `out`'s own bytes (`root=out-data`), else from the data `out` points at (`root=*out-data`);
  - a new `out` line (renders 1 and 3) shows what the render left in `out`, word by word (`0`, `img+RVA`, `heap`, a small number; never text);
  - the view's state is read up to `0x1000` bytes (`VideoView` reads `+0xa78` on 2498), and `fields` is logged on render 1 and render 3 (after the picture loads), with `bytes=` the length read.
- **Second run needed for 2.3.18 only**: steps 1–4 and 6 (no need to repeat 5 and 7), on the default (proxy) launch.

## After the v2 run (buslan, 2026-12-08)

- **`Viewer` has its own zoom: `+0x4c0`** (1.0 → 2.5 on the zoom button, alone in that render); `+0x4bc = 1.25` next to it, likely the step.
- **`VideoView`**: `+0xa88`/`+0xa8c` the drawn size (320×176 → 1536×960 in fullscreen); `+0x990` moved 0.149 → 0.408 while playing (maybe the played fraction, to confirm).
- **`out` is `{heap, heap, 0, big, 0}`** (0x28 bytes) for both views, not an `AnyElement`. v2's `out-data` walk read `0x100` bytes from `out`, so its elements at `@0x38`/`@0x58`/`@0x60` are the caller's stack, not the view's output: not to be relied on.
- **Pan not seen**: about 40 fields at `+0xa00…+0xf00` moved together on the first renders (a layout pass) and used up the 48 `change` lines.

**v3** (this patch, on main `d1fd1fd4`):
- only `out`'s own `0x28` bytes are read; each pointer word `i` is tried as an `AnyElement` (`root=*out[i] vt+…`) and as an element's data (`root=*out[i]-data`); the `out` line adds `*i=[…]`, the first 8 words of what word `i` points at (kinds only);
- a render where more than 4 state `f32`s moved is one `changes … n=K from=+A to=+B` line (at most 6 per view) and no `change` lines, so a zoom or a pan (1 or 2 fields) is still logged; at most 64 `change` offsets per view.

Run as for v2: steps 1–4 and 6. In step 6, after zooming, drag the picture left and right a few times, then up and down.

## After the v3 run (buslan, 2026-12-08)

- `root=none` on nearly every walk: expected, v2's trees were the caller's stack. `out` is `{heap, heap, 0, big|heap, 0}`; what words 0 and 1 point at (`*0=[0xdc 0x1 heap big …]`, `*1=[0 heap 0x1 0 0 0x3e …]`) holds no element in its first `0x100` bytes. So `Viewer::render` and `VideoView::render` return a type of their own on 2498, not an `AnyElement`; without the binary only a deeper walk can find where it leads.
- `+0x4c0` did not show alone this time (the zoom fell in a render with a layout pass). `+0x4c4`/`+0x4c8`/`+0x4cc` hold one value in 0..1 together (0.331 ×3): an animation or a colour, not a pan. The other single moves (`640 → 106.445`, `1600 → 50`) are layout sizes redone piece by piece; `change` logs each offset once, so a pan cannot be told from them.

**v4** (this patch, on main `d1fd1fd4`):
- `movers view=… render=N [+O xC lo..hi, …]` every 60 renders of a view (at most 16 per view): the 12 state fields that moved in the most renders outside layout passes, with their range. A pan moves on every frame of a drag, a layout field once or twice, so the pan and the zoom should top it;
- the walk goes one level past `out`'s pointers: each pointer in the first `0x100` bytes of what word `i` points at is tried too (`root=*out[i]+O vt+…` or `root=*out[i]+O-data`), at most 64.

Run as for v3: steps 1–4 and 6, default proxy launch. In step 6, keep the viewer open at least 10 s: zoom in, drag left-right for a few seconds, then up-down, zoom out.

## v5 (2026-12-08): the mouse, the pan and WebView2

v4's results are in `re-2-3-18-viewer-2498-2026-12-08.md`. v5 (this patch, on main `d1fd1fd4`) adds three things:
- **`pan view=Viewer render=N [+0x490=… … +0x4c4=…]`**: every render where one `f32` of `Viewer`'s `+0x490..+0x4c8` moved, all 14 of them (at most 240 lines). A drag shows as a series, to tell the pan from the picture's rectangle.
- **`wmovers view=… render=N bytes=… [+O xC lo..hi, …]`**: as `movers`, for `Window` (the render's third argument), every 60 renders. In GPUI the mouse position is in `Window`: with the mouse moving over the picture it should top the list (two fields, x and y, in window pixels). ImageZoom's lens needs it.
- **`webview at=… [Name=[exports] … exe=[…]]`**: the modules loaded in `Discord.exe` whose name has `webview` in it, and which of WebView2's entry points (`CreateCoreWebView2EnvironmentWithOptions`, `CreateCoreWebView2Environment`, `CreateWebViewEnvironmentWithOptionsInternal`, `GetAvailableCoreWebView2BrowserVersionString`) each exports, and the client's own image. Logged at the first `Viewer` and `Video` render and after 1, 2000 and 10000 row renders. P.48 and P.50 must run a script inside the YouTube / Spotify embed's WebView2: if the client loads `WebView2Loader.dll` (or `EmbeddedBrowserWebView.dll`) and calls its export, the loader can hook that documented function instead of anything in the client. Module and export names only.

**How to run v5** (steps 1–4 as before, default proxy launch), then:
1. Open a picture in the viewer. **Move the mouse slowly over it for 5 s without clicking.** Zoom in once. Drag it **right** for 2 s, then **down** for 2 s. Zoom out. Close.
2. In the channel, **play a YouTube link's preview** for 5 s (so its WebView2 starts), then a **Spotify** one.
3. Send every `MPROBE` line with `pan`, `wmovers`, `movers`, `webview` and `change view=Viewer`.

P.15 and P.16 need to know where `RowView` keeps the picture and the player. 2.3.18 needs the picture element inside `Viewer` and the fields of `Viewer` and `VideoView` that change while you look at the media. `media-viewer-2.3.18-2026-11-27.md` has the two render functions (on 0.1.0.2208), not what they draw.

## v6 (2026-12-09): the hover mouse by the OS cursor, the wheel, and the crop dialog's slider

v5 did not find the mouse in `Window` by what moved. v6 asks the OS where the cursor is, so a field that holds it can be told from any other, and adds the P.56 question. The patch is cumulative (v2 to v6) on main `d1fd1fd4`; it also adds two `windows-sys` features to the loader's `Cargo.toml` (`Win32_Graphics_Gdi`, `Win32_UI_HiDpi`: client coordinates and DPI). It is a patch of the probe branch `probe/media-v6` (from `probe/media-p15-p16`), also not for commit.

**2.3.18, the hover mouse (`hover`, `hovercand`).** A thread (started with the probe, `hover sampler on (wheel hook ok)`) reads the cursor in the client area of this process's foreground window, and its DPI scale. Each time the cursor has moved 30 px since the last scan (at most 14 scans) it reads `Window` (the pointer the viewer's render was given; the first of `0x20000`, `0x10000` … `0x800` bytes that can be read) and the `Viewer`'s state, and looks for two adjacent words equal to the cursor's x and y: `f32` in logical pixels (physical / scale), `f32` in physical pixels, or `i32` in physical pixels; also one pointer away (every pointer word of the first bytes: the first `0x200` bytes of what it points at). Keys look like `win+0x40:f32-logical` or `win+0x18->+0x1c8:f32-logical` (offsets, never addresses).
- `hover scan#N cursor=(x,y) scale=S matches=K [first 10 keys]`: one per scan.
- `hovercand scans=N common=K [keys]`: the keys that matched on **every** scan so far. After 3 scans at different places, what is left is the mouse: two `f32` that follow the pointer. If `common=0` after 4 or more scans, the position is kept in another form (relative to the viewer, a different scale) and the `hover scan` lines say what matched each time.

**2.3.18, the wheel (`wheel`, `wheelrenders`, `vwheel`, `wdiff`, `vmove`).**
- `wheel #k axis=v|h delta=D screen=(x,y) viewer-renders-so-far=R`: a low-level mouse hook on the sampler thread (read only, passes every event on) logs each wheel notch, with the time of the log line to correlate with.
- `wheelrenders after-wheel#k viewer-renders-since=N`: 400 ms after the last notch of a burst, how many times the `Viewer` rendered since. `0` means the wheel does not make the viewer render (it does not change the viewer's state, or the change does not notify it).
- `vwheel view=Viewer render=N wheel=#k bytes=B changed=C [+off old->new (f32 reading), …]`: on the first render after a wheel notch, the words of the viewer's state that changed (now read up to `0x4000` bytes, past `+0x4c8`), leaving out the layout cache `+0xa00..+0xfc0` and any word that changes in more than a fifth of the renders. A zoom or a scroll offset the wheel moves shows here.
- `wdiff view=Viewer render=N wheel=#k [...]`: the same for `Window`, so a pending wheel delta that `Window` keeps for the focused element shows.
- `vmove view=Viewer render=N [...]`: a render where 1 to 6 words of the viewer's state changed (not layout, not noise): what the hover moves, if anything in the viewer does. At most 120 lines each.

**P.56, the crop dialog's zoom slider (`slider`, `slidercall`).** Phoenix builds its sliders with one generic range constructor (`0x8c98f40` on 2208, 38 callers, `rcx` = out, `xmm1` = min, `xmm2` = max, `xmm3` = value; `re-2-3-16-volume-ceilings-2026-11-28.md`). On 2498 the volume menu slider calls it right after its `200.0` load, which the loader already finds (`VolumeSite::MenuSliderMax`), so the constructor is the target of the first `call` after that load. Two steps:
- `PHOECORD_RE_MEDIA=1`: 20 s after the start, `slider ctor=+RVA sites=N`, `slider maxima 1.000x3 100.000x5 …` and one `slider site=+RVA fn=+RVA(+off) min=… max=… value=… pre=<48 bytes hex>` per call in the image (a constant loaded into `xmm1..xmm3` just before the call; `?` = not a constant load, the hex has the rest). The crop slider's maximum is likely one of the few that is not 1, 100 or 200. Read only: it scans the image once.
- `PHOECORD_RE_SLIDER=1` (**also hooks**): a detour on the constructor that calls the original with the same arguments and logs, once per caller and range, `slidercall min=… max=… value=… callers=[+RVA fn=+RVA, …]` (the first three return addresses inside the image, with their functions). Open the crop dialog: the line that appears then is the crop slider; `fn=` is the crop modal's body builder and `max=` is its limit. If the settings pages misbehave with it on, run again without `PHOECORD_RE_SLIDER`: the `slider` lines alone still give the candidates.
- `MPROBE slider: …` lines (no constructor found, the call leaves the image, not hooked) say why a step is missing. If the crop dialog opens and **no** new `slidercall` appears, its slider is not built by this constructor: then v7 has to look elsewhere.

**How to run v6**: as v5 for the build (steps 1–4, `git apply` the patch on `d1fd1fd4`, `[plugins.media_probe] enabled = true`), with both variables set in the shell that starts the client:
```
$env:PHOECORD_RE_MEDIA = "1"
$env:PHOECORD_RE_SLIDER = "1"
phoecord.exe launch --channel phoenix
```
`loader.log` should say `MPROBE: on for RowView, Viewer and VideoView (v6: hover sampler, slider calls)`, `MPROBE slider: constructor at +0x…` and `MPROBE slider: constructor hooked (slidercall lines)`. Then, about 25 s after the start (the slider scan), click and wheel as the issue says. Send back the lines with:
```
Select-String -Path "$env:LOCALAPPDATA\PhoeCord\loader.log" -Pattern 'MPROBE (hover|wheel|vwheel|vmove|wdiff|slider)|MPROBE: on|MPROBE pan' | ForEach-Object { $_.Line }
```

Tested on fake memory (the pair search, the intersection over three scans, the slider call scan, the word diff: 14 new and old probe tests in all, the loader's 742 tests pass); `cargo fmt` and `clippy -D warnings` are clean on the host and for `x86_64-pc-windows-gnu`. The cursor, the wheel hook and the constructor detour are Windows-only code that was **type-checked, never run**: if the loader fails to build or the sampler line says `FAILED`, post the error.

## v7 (2026-12-09): the mouse inside the render, the wheel per notch, Ctrl+wheel, one zoom write

v6's results are in `re-2-3-18-viewer-2498-2026-12-08.md` §7: the hover mouse is likely `Window+0x3d58`/`+0x3d5c` (f32, logical px; 11 of 14 scans), the wheel pans a zoomed picture (`+0x494` 0 → 180 on the first burst, nothing after), Ctrl+wheel was not tried. v7 answers what ImageZoom's final shape depends on. The patch is cumulative (v2 to v7) on main `d1fd1fd4`, from the probe branch `probe/media-v7` (not for commit); no new `Cargo.toml` features.

**1. The mouse inside the viewer's render (`vmouse`, `vmousestat`).** Before each `Viewer` render (on the UI thread, not the sampler's) the probe reads `Window+0x3d58`/`+0x3d5c` and asks the OS for the cursor (client px / DPI scale), and during a drag the drag's mouse `+0x4b4`/`+0x4b8`.
- `vmouse view=Viewer render=N win=(x,y) os=(x,y) d=(dx,dy) [drag=(x,y) dd=(dx,dy)]`: when either position moved by 1 px or more, or a drag moved (at most 300). `d` = window mouse − OS cursor, `dd` = window mouse − drag mouse. `os=-`: the client was not in front. `d` near `(0,0)` on most lines means `+0x3d58` is the current mouse during the render; a `d` of a few px in the direction of motion is the OS being one event ahead of the client.
- `vmousestat view=Viewer renders=N agree=A apart=B no-os=C max-apart=M drags=D drag-agree=E`: every 120 renders (at most 30). `agree`: both axes within 1.5 px. `drag-agree = drags` means `+0x3d58` is the same mouse as the drag's.
- `hovercand scans=N empty=E keys=K [key xM …]` (changed): each key with the number of scans it matched, most first; `empty` the scans that matched nothing (read before the client handled the move). v6's `common=` intersection is gone: three empty scans zeroed it for good.

**2. The wheel, per notch (`wheel`, `wheelpan`, `wheelrenders`).** The low-level hook stays system-wide but logs (and counts) only the notches whose screen point is inside the client area of the client's foreground window; the others are only counted.
- `wheel #k axis=v delta=D screen=(x,y) injected=0|1 viewer-renders-so-far=R before: pan=(x,y) zoom=z outside-so-far=O`: the pan (`+0x490`, `+0x494`) and zoom (`+0x4c0`) read at the notch, before the client handles it. `injected=1`: a notch the probe itself sent (step 3).
- `wheelpan view=Viewer render=N upto-wheel=#k before: pan=… zoom=… after: pan=… zoom=…`: on the first viewer render after one or more notches, the pan and zoom at the end of the render before and of this one (at most 200).
- `wheelrenders after-wheel#k viewer-renders-since=N now: pan=… zoom=…`: as v6, plus the pan and zoom 400 ms after the burst.
So for each notch: the pan before, right after, and settled. A pan that stops at one value whatever the direction is a clamp; one that moves only one way is a direction; a notch with `viewer-renders-since=0` did not reach the viewer.

**3. Ctrl+wheel without holding a key (`PHOECORD_RE_CTRLWHEEL=1`, `ctrlwheel`).** 5 s after the first viewer render the sampler sends 8 notches, 0.7 s apart, only while the cursor is over the client's foreground window (it waits up to about 60 s, `ctrlwheel waiting`, `ctrlwheel gave up`):
- steps 1–4 `via=post`: `PostMessageW(WM_MOUSEWHEEL, MK_CONTROL)` to the window under the cursor (if it is the client's): up, up, down, down. No key is pressed: if GPUI reads Ctrl from the keyboard state rather than from the message, these act as plain notches (a pan when zoomed, nothing when not);
- steps 5–8 `via=input`: `SendInput` Ctrl down + one notch + Ctrl up (one call), up, up, down, down. These go through the OS like a real Ctrl+wheel, and the hook logs them as `wheel … injected=1`.
- `ctrlwheel step=i/8 via=… delta=… screen=(x,y) sent=yes before: pan=… zoom=… renders=R` and, 0.7 s later, `ctrlwheel-after step=i/8 pan=… zoom=… renders-since=N`; `ctrlwheel done` at the end. A `zoom` that moves between the two is Ctrl+wheel zooming the picture; nothing moving with `renders-since=0` means the viewer does not handle it. If the whole client's UI zoomed instead, Ctrl+0 puts it back.

**4. Writing the zoom from outside (`PHOECORD_RE_WRITEZOOM=1`, `zoomwrite`, `zoomafter`). This is the only write in the probe**, armed only by this variable (`MPROBE: on … writezoom ARMED` at the start; `off` otherwise). Before a `Viewer` render it writes `+0x4c0` = `1.5` (one `f32`, `WriteProcessMemory` on the own process, so a refused write is `ok=0`, not a crash), **once per process**, and only when all of these hold (`media_probe::zoom_guard`):
- that viewer state has rendered at least 20 times;
- `+0x490..+0x4c4` can be read;
- `+0x4c0` is exactly `1.0` (bit for bit: not zoomed);
- `+0x4bc` is exactly `1.25` (the zoom step every run so far saw: the struct we know);
- the pan `+0x490`/`+0x494` is two finite numbers.
A guard that fails for another reason than "too early" logs `zoomwrite skip render=N reason=…` once per reason and writes nothing. Then:
- `zoomwrite render=N at=+0x4c0 1.000->1.500 ok=1 readback: pan=… zoom=1.500`;
- `zoomafter #k/30 view=Viewer render=N same=1 since-write=k before-render: pan=… zoom=… after-render: pan=… zoom=… +0x4c4=…` for the next 30 renders. `zoom=1.500` kept after the renders, with the picture bigger by eye: the viewer takes a zoom from outside (ImageZoom can drive it). Back to `1.000` within a few renders: the viewer resets it (it keeps the zoom elsewhere, `+0x4c0` is a copy). Kept but not drawn bigger: the drawn size comes from another field. `same=0`: another viewer state (the viewer was closed and opened again).

**How to run v7**: build as v6 (steps 1–4 below, `git apply` the patch on `d1fd1fd4`, `[plugins.media_probe] enabled = true`). Two launches, because the zoom write would change what the Ctrl+wheel steps see:
```
# Launch A: the mouse, the wheel, Ctrl+wheel
$env:PHOECORD_RE_MEDIA = "1"
$env:PHOECORD_RE_CTRLWHEEL = "1"
phoecord.exe launch --channel phoenix
```
```
# Launch B (close the client first; a new shell, or remove the variable): the zoom write
Remove-Item Env:PHOECORD_RE_CTRLWHEEL
$env:PHOECORD_RE_MEDIA = "1"
$env:PHOECORD_RE_WRITEZOOM = "1"
phoecord.exe launch --channel phoenix
```
`PHOECORD_RE_SLIDER` is not needed any more (P.56 is answered). Steps for buslan:
- **A1, Ctrl+wheel (hands off, 15 s).** Open a picture in the viewer. Put the mouse over the middle of the picture (not on the buttons) and do not touch the mouse or keyboard for 15 s. At about 5 s the probe sends 4 Ctrl+wheel notches (posted), at about 8 s 4 more (as input). Write down by eye what happened at each: did the picture zoom in and back out, did it move, did the whole client zoom (then press Ctrl+0)?
- **A2, hover.** Move the mouse over the picture to six or more places, about 1 s at each, no click.
- **A3, drag.** Press the zoom button once. Drag the picture right for 2 s, then down for 2 s.
- **A4, wheel, zoomed.** Still zoomed: one notch down, wait 1 s, three times; one notch up, wait 1 s, three times; then three notches up at once, wait 2 s, three down at once, wait 2 s. Close the viewer, close the client.
- **B1, zoom write.** Launch B. Open a picture (do not zoom). Move the mouse slowly over it for 5 s (it needs 20 renders). Write down by eye: did the picture get bigger by itself (to 1.5×), and did it stay so or snap back?
- **B2.** Move the mouse over it for 5 s more, drag it a little, press the zoom button once. Close the viewer, close the client.
- Send back the lines of both launches (or `loader.log` as `run-<date>.log`):
```
Select-String -Path "$env:LOCALAPPDATA\PhoeCord\loader.log" -Pattern 'MPROBE (hover|wheel|vwheel|wdiff|vmouse|ctrlwheel|zoom)|MPROBE: on|MPROBE pan' | ForEach-Object { $_.Line }
```

Tested on fake memory (the per-key counter over 14 scans with 3 empty ones, the window-point filter, the pan and zoom reader, the write guard's seven cases, the write done once after 20 renders and followed for 30, no write without the variable, the render-time mouse against the drag: 18 probe tests in all; the loader's 748 tests pass); `cargo fmt` and `clippy -D warnings` are clean on the host and for `x86_64-pc-windows-gnu`. The wheel filter, the OS cursor in the render, `PostMessageW`/`SendInput` and the zoom write are Windows-only code that was **type-checked, never run**: if the loader fails to build, the sampler line says `FAILED`, or the client crashes in launch B, post the error and run launch A alone.

## v9 (2026-12-09): what pausing, seeking and muting a video change (PictureInPicture)

PictureInPicture (#409) plays a message's video in a window of PhoeCord's own. To put its button on the video itself and hand the playback over (pause the client's player, start where it was), the plugin needs the video's paused state and position on 0.1.0.2498. The `VideoPlayer` methods in `media-viewer-2.3.18-2026-11-27.md` §2 are RVAs of 0.1.0.2208, of no use here, so v9 looks for the fields instead, by what changes. The patch is cumulative (v2 to v9) on main `d1fd1fd4`, like v7; it rebases onto newer main as v8 did. Branch `probe/media-v9`, not for commit.

**`vmark` lines.** While a video view renders, each press of **F8** compares the video view's state (the whole state as read, without the layout cache `+0xa00..+0xfc0`) and the first `0x200` bytes behind each pointer in its first `0x400` bytes with the previous press:
- `vmark #1 render=N first: state=0x… bytes, K pointers followed`: the first press only takes the snapshot.
- `vmark #k render=N state changed=C [+off old->new (f32), …]`: the state's words that changed since press `k-1` (at most 40). A `*` before a word marks one that changes in most renders anyway, such as the time while the video plays.
- `vmarkp #k +ptr-> changed=C [+off old->new, …]`: the same behind the pointer at `+ptr` (left out when nothing or more than 40 words changed).

The probe still only reads; F8 is read with `GetAsyncKeyState` on the render, so press it with the client in front and the mouse still for a moment.

## What it does

`media-probe.patch` adds three things. Applied on main `d1fd1fd4` (v2; v1 was on `5ca57ab5`), it touches nothing else.

- **A `media_probe` plugin** (`phoecord-plugins/src/media_probe.rs`). It keeps, per message the client is sent, what media the message has. It reads `MESSAGE_CREATE` and `MESSAGE_UPDATE`, and the history answers of `GET /channels/{id}/messages`. For each message it keeps the attachment ids and kinds (image, video, voice message), the picture sizes, a voice message's length and the embed picture links.
- **The same walk on `Viewer` and `VideoView`** (the 2.3.18 views, also in `entry.rs`). These views show no message, so a link counts when its attachment id belongs to any message the plugin saw, or when it is a known embed picture. Each view is walked on its first 3 renders, then every 120th, at most 40 walks. Their lines say `view=Viewer` or `view=Video` in place of `msg=`:
  - `view`: the attachments seen, the root, the node count, the depth and the number of hits;
  - `hit`, `size`, `dump`: as for rows (the dump is of the 3rd render, 2 per view);
  - `out`: on renders 1 and 3, what the render left in `out`, word by word (`0`, `img+RVA` with a vtable's size, `heap`, a small number);
  - `fields`: on renders 1 and 3, every `f32` between 0.05 and 20 in the first `0x1000` bytes of its state (or `0x400` when that much cannot be read); the zoom, if it has one, is likely here;
  - `change`: an `f32` of the state that changed between two renders, with the old and new value, at most 48 offsets. Zooming, panning or playing a video shows which fields move.
- **A hook on `RowView`** (`phoecord-loader/src/hooks/media_probe.rs`, with `media_probe_surface` in `entry.rs`). It walks what a row with media renders, up to 3 times per row, so a picture that loads late is seen. It logs `MPROBE` lines:
  - `hit`: an element that holds an attachment's link (`att:image`, `att:video` or `att:voice`, matched by the attachment id inside the link), an embed picture's link (`embed`), or a voice message's length as the player shows it (`duration`, `m:ss`). The string is looked for in the element and one pointer away (`at=+0x10->+0x10`), because an `ImageSource` keeps its link in an `Rc`. Each line gives the element's vtable, its size and its path from the row's root.
  - `size`: an `f32` equal to an attachment's width or height (or half of it).
  - `row`: per kind of row, the first 8 rows. Each line gives the message and attachment ids, the root, the node count, the depth and the number of hits.
  - `dump`: the whole tree, one line per element (depth, vtable, size, slot). It covers the first 2 rows of each kind and 2 rows without media (`plain?`), so a voice row can be compared with a picture row and a plain one.

**Privacy:** no text read from the client goes to the log. Links, file names and the length's text are matched in memory only. The log holds kinds, ids, offsets, vtables, sizes and counts. The `fields` and `change` lines are numbers read from the view's state. At most 4000 lines in all.

The probe was tested on fake memory (9 tests); clippy is clean, and the loader with the probe type-checks for `x86_64-pc-windows-gnu` (clippy, from macOS). It was not built or run on Windows: tell me if it fails to build.

## How to run (Windows, Phoenix 0.1.0.2498)

1. From a fresh main:
   ```
   git checkout -b probe/media d1fd1fd4
   git apply <recon>/probes/p15-p16-media/media-probe.patch
   ```
   This branch is not for commit.
2. Add to `config.toml`:
   ```
   [plugins.media_probe]
   enabled = true
   ```
3. Run `cargo build --release -p phoecord-loader -p phoecord-cli`, then put the loader in place the way you usually do (`version.dll`).
4. Set `PHOECORD_RE_MEDIA=1`, then run `phoecord.exe launch --channel phoenix`. `loader.log` should say `MPROBE: on for RowView, Viewer and VideoView`.
5. In Phoenix, open a channel that has:
   - **pictures**: two or three, of different sizes, one of them a GIF;
   - **a video**;
   - **a link with a picture preview** (an embed);
   - **a voice message**: send one from the phone app if the channel has none;
   - **a message that is only a link to a picture**, e.g. a direct `.png` or `.gif` link (P.53);
   - a few plain text messages.

   Scroll up and down so the history loads. Wait a few seconds on each picture so it finishes loading. Then press play on the voice message once.
6. For 2.3.18, in the same channel:
   - click a picture so it opens in the viewer. Wait 2 seconds. If the viewer can zoom (a click, a button, `+`/`-`, the wheel), zoom in and out once, then drag the picture. Move the mouse over it for a few seconds. Close it. Do the same for the GIF and for the embed picture;
   - open the video in the viewer, press play, wait 5 seconds, pause, seek once. Close it.
7. Look, and write down (no log needed):
   - **P.48:** send a YouTube link; when you press play on its preview, does the video play inside Discord or open the browser?
   - **P.50:** the same with a Spotify track link: does its preview play sound inside Discord?
   - **P.56:** Settings, Profile, change avatar: does the crop window have a zoom slider? How far does it go?
8. Send me every `MPROBE` line from `%LOCALAPPDATA%\PhoeCord\loader.log`, or put the file next to this README as `run-<date>.log`.

## Reading the output

- `hit … what=att:image el=vt+X at=+A->+B path=[…]`: `vt+X` is the picture's element (P.15). The last `@…` in its path is the slot of its parent that holds it, which is where a blurred picture would go.
- `hit … what=duration` and `what=att:voice`: these mark the player (P.16). The element they share is its root, or close to it. The `dump` of a `voice` row against a `plain?` row shows the player's subtree.
- `size … what=w|h|w/2|h/2`: where the drawn size may be kept (DPI may halve it).
- `hit … what=link` (P.53): the row holds the picture's link exactly as the message's text has it, so the text is likely drawn. No `link` hit on a link-only picture row, while its `embed` hits are there, means the client hides the text, and ImageLink has work to do.
- `row … hits=0` on a picture row means its link is not in the element tree within one pointer. The `dump` still shows the shape.
- `out view=Viewer render=N [...]` and `root=out-data` / `root=*out-data`: on 2498 the render does not leave an `AnyElement` in `out`; these show what it leaves instead, and the `dump` of render 3 shows the tree found from there. `root=none` again means neither shape: the `out` line is then the next step.
- `view view=Viewer … kinds=image hits=…` and its `hit … what=att:image`: the picture element inside the viewer (2.3.18 ImageZoom swaps it for a scaled 2.4.12 image, or wraps it). `kinds=none?` means no known link was found in the tree: the `dump` still shows the shape.
- `fields view=Viewer` and `change view=Viewer at=+X a -> b`: an offset that moved when you zoomed is the viewer's zoom; one that moved when you dragged is its pan. If nothing changed on zoom, the viewer has no zoom of its own and ImageZoom must keep its own.
- `change view=Video …`: the video's time and length fields (for PictureInPicture to carry the position over).

## v10: the voice message player for P.16 (2026-12-10)

**Why.** The first run's `RowView` walk worked (rich trees on plain rows), but `messages-with-media-known` stayed 0: on 2498 the loader saw no gateway dispatch, so no row was known to hold media and no `hit` line was logged. Since 2.4.28 the loader's read-only observer gets the gateway behind the proxy. v10 adds `media_probe` to `OBSERVER_PLUGINS`, so the probe's media index fills there, and the same `RowView` walk can now find the voice message player.

**What it is.** `media-probe-v10.patch`, on main `3f390b70` (release 0.9.8 docs). It holds only v1's `RowView` part with v1's P.53 link hits, plus one line in `OBSERVER_PLUGINS`. There is no `Viewer`/`VideoView` walk (that is v2 to v9). It only reads, as before. It was tested on stand-ins and type-checks for `x86_64-pc-windows-gnu`; it was not built on Windows.

**How to run.**
1. `git checkout -b probe/media-v10 3f390b70`, then `git apply <recon>/probes/p15-p16-media/media-probe-v10.patch`.
2. Add to `config.toml`: `[plugins.media_probe]` with `enabled = true`.
3. `cargo build --release -p phoecord-loader -p phoecord-cli`, then put the loader in place as usual.
4. `$env:PHOECORD_RE_MEDIA = "1"`, then `phoecord.exe launch --channel phoenix`. `loader.log` should say `MPROBE: on for RowView` and `gateway observer: read-only gateway inflate hook installed`.
5. **While the client runs**, send into a test channel, from the phone app or a second account:
   - a voice message;
   - a picture;
   - a message that is only a direct link to a `.png` (for P.53).

   The observer sees the gateway only, not history loads, so messages sent before the launch stay unknown. Scroll so each new message is on screen, wait 2 s, press play on the voice message, then wait until it ends.
6. Send back every `MPROBE` line:
   ```
   Select-String -Path "$env:LOCALAPPDATA\PhoeCord\loader.log" -Pattern 'MPROBE' | ForEach-Object { $_.Line }
   ```

**Reading it.**
- `row … kinds=voice` with `hit … what=att:voice` and `what=duration`: these mark the player. The element they share, or its parent, is where the download button goes (P.16).
- The `dump` of the voice row, set against the `plain?` dump, is the player's subtree.
- `calls N messages-with-media-known=0` again would mean the observer is not feeding the probe. In that case, send the `gateway observer:` line too.
- P.53: on the link-only row, `embed` hits with no `link` hit mean Phoenix hides the link text.

## v11 (2026-12-13): a static map for P.16 and P.83 on Discord 2.0.x

**Why.** The 1.0 release runs on Discord Stable and Canary 2.0.x, where views changed: message rows are found structurally, and member rows are UI node trees. Probes v9 and v10 walk 0.1.0.2498's `RowView` and `VideoView`, so on 2.0.x they would most likely find nothing. The reference mod has no voice player or PiP code to borrow, only Linux GStreamer video patches (`crates/sigs/src/locate/video.rs`). Before a live probe can hook anything, we need to know where the voice message player and the video player live in a 2.0.x exe.

**What it is.** `media-probe-v11.patch`, on main `c7efe30b`. It adds a CLI command, `phoecord probe-media <exe> [--out FILE]`. The command reads the exe from disk and does not start the client, inject anything or need a login. It writes:
- every panic location whose source path names voice, audio, video, media, player, playback, attachment, embed, waveform, pip, picture, download, clip, mosaic or viewer, with each panicking function's RVA and its caller count;
- every string holding a P.16 keyword (`voice message`, `waveform`, `duration_secs`, `download`, ...) or a P.83 keyword (`picture in picture`, `pip`, `fullscreen`, `playback`, `video/mp4`, `seek`, ...), with the RVAs of the functions that load it.

It was tested on a small x86-64 Windows exe built here with a `voice_player.rs`: the file, its function and the strings were found at the right functions. It was not run on a real Discord exe; we have none.

**How to run** (on any machine, any OS):
1. `git checkout -b probe/media-v11 c7efe30b`, then `git apply <recon>/probes/p15-p16-media/media-probe-v11.patch`.
2. `cargo run --release -p phoecord-cli -- probe-media "<path to Discord 2.0.x Stable Discord.exe>"`. Indexing takes about as long as `phoecord sigs`.
3. Send back `media-probe-v11.txt` (written to the current folder) and the exact client version. If you can, also run it on Canary.

**Reading it.**
- The source files under `== source files` name the player modules. The functions listed there are the hook candidates for P.16's button on the player and for P.83's button on the video.
- A function that shows up both under a voice file and next to `waveform` or `duration_secs` strings is most likely the voice player's render.
- The video player's render is the one near `fullscreen`, `playback` or `seek`. The function that loads `picture in picture` (if there is one) is the client's own PiP code; P.83 then calls it instead of PhoeCord's own window.
- The next step is a small live probe (v12) that hooks only the functions from this report.

## v12 (2026-12-14): the video player's pause and position, for P.83's hand-over

**After v11.** buslan's run on Development 2.0.100825 (branch `probe/v11-dev-2.0.100825`) found both players. The voice player is `discord_desktop_chat::voice_messages::player::VoiceMessageView`. The video player is `discord_desktop_features_ui::features_ui::discord_video_player::DiscordVideoPlayer` (with `ControlFace`, `ControlHover`, `PressHold`, `fullscreen.rs`, `popouts.rs`), and the media viewer's is `discord_desktop_media_viewer::video_player::dvp`. The client's own PiP code serves activities only. P.16's and P.83's buttons on these views are in PR #844. What P.83 still lacks is the hand-over: pausing the client's player and starting PhoeCord's window where it was. For that we need the field that says the player is paused, the field holding its position, and the code a click on play/pause and on skip runs.

**What it is.** `media-probe-v12.patch`, on main `c7efe30b`. It holds v11 and adds to the same report (`phoecord probe-media`, still static: no launch, no login):
- **renders**: the `Render::render` of `DiscordVideoPlayer`, `ControlFace`, `ControlHover`, `PressHold` and the media viewer's `VideoView`, found from their type names as the loader finds views. Each is disassembled with its calls (`-> rva (file:line)`), strings and panic locations named. Then the closures whose vtables a render loads are disassembled too: these are the click handlers (play/pause, rewind, skip, seek bar).
- **player functions**: every function that panics in `discord_video_player.rs`, its submodules, `discord_video_player_volume.rs` and `video_player/dvp.rs`, with its lines, loaded strings and callees.
- **controls**: the functions loading the player's `DVP_CONTROL_BTN_TOOLTIP_PLAY` / `PAUSE` / `REWIND` / `SKIP`, `DVP_PAUSED_WINDOW_*`, `DVP_LOADING_VIDEO` and the skip icons, disassembled.
- **state**: the loaders of `paused`, `current_time`, `position`, `playhead`, `seek_to`, `timeupdate` and the GStreamer calls `gst_element_seek`, `gst_element_query_position`, `gst_element_set_state`.
- **types**: every Rust path in the image that names the player, the media viewer's video or playback.

It was tested on a small x86-64 Windows exe built here, with a `discord_video_player.rs` whose function flips a `paused` field and picks the play or pause tooltip. The report showed the function under its file and disassembled it, with the tooltip strings and the panic location named and the field visible as `[rcx+8]`. It was not run on a real Discord exe; we have none.

**How to run** (any OS):
1. `git checkout -b probe/media-v12 c7efe30b`, then `git apply <recon>/probes/p15-p16-media/media-probe-v12.patch`.
2. `cargo run --release -p phoecord-cli -- probe-media "<path to Discord 2.0.x Stable Discord.exe>" --out media-probe-v12.txt`
3. Send back `media-probe-v12.txt` and the exact client version. Stable please: v11 came from a Development build. The report is bigger than v11's (several MB); zip it if needed.

**Reading it.**
- In the render of `DiscordVideoPlayer` (or `ControlFace`), the code next to the `PLAY`/`PAUSE` tooltip strings tests a byte of the view, for example `cmp byte ptr [rcx+0x1a8],0`. That byte is "paused", and its offset is what P.83 reads.
- The closure a click on that button runs (from `== closures`) calls the player's pause or play. P.83 calls the same function, or writes the same field, to pause the client's player.
- The rewind and skip closures add or subtract ten seconds from the position: their `addsd`/`subsd` operand points at the position field, or they call the seek function with it. P.83 reads that field to start its window at the same time.
- If the player keeps its state behind a pointer (an `Entity` or an `Arc`), the offsets chain: the next live probe then reads the chain on a real player and checks it while a video plays and is paused.
