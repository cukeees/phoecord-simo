# 3.1.4 prep: blur, background image, colours outside the palette (2026-12-04)

ken's own RE (Windows box). Build 0.1.0.2208 (`Discord.exe` FileVersion). Static (recon `tools/bin.py`, Ghidra
headless `PhoenixProject`) plus one live sandbox run (`~/phoecord-run/emoji`, in-process launch, log kept locally as
`loader-314-probe.log`). Phase 3 has not started (it starts after v1.0), so this is prep only: nothing goes to the
public repo yet. Addresses are RVAs. Decompiled output stays in `%TEMP%`.

## Summary per item

| Item | Answer | Path |
|:---|:---|:---|
| Colours outside the palette | **feasible** | detour on the client's `rgba(u32) -> Hsla` builder (3 byte-identical copies, 2732 call sites), remap by value |
| Background image | **feasible** (with the existing infra) | 2.4.12 image element behind the App root (`out+0x40`), translucent background tokens (in-app alpha blending checked live) |
| Background blur | **two answers** | (a) blur of the background image = pre-blur the image on the loader side (CPU), draw as in the image row: feasible; (b) real OS blur of what is behind the window: **not with the client as it runs today**, see below |

## Live findings (sandbox run)

1. **2.3.1's theme hook is not called at start.** It installs ("on the palette accessor"), but the accessor
   (`App::global::<ManaTheme>()`) has no "first call" during ~4 min of normal rendering. It runs only when the
   client's theme changes. Switching Default Themes Dark → Onyx in Appearance logged
   `theme: first call: tag 0 …` and `wrote 7 colours`. So on 0.1.0.2208 a `theme.toml` applies only after the
   user changes the client's own theme once, and on every later change. This affects 3.1.3 ("applies on Phoenix
   through the theme engine") and 2.3.1/2.3.22's "within 2 seconds". It needs either a hook on the per-frame
   palette read or a trigger of the client's own theme-changed path. **Raise with the 2.3.1 owner.** (The theme was
   switched back to Dark after the run.)
2. **Alpha in tokens works inside the app.** With background tokens at `rgba(40,0,60,0.35)`, surfaces blend over
   what the client draws under them (the friends page shows through the settings modal). This is what a background
   image under translucent surfaces needs.
3. **The window surface itself is opaque.** An accent set from outside the process
   (`SetWindowCompositionAttribute`, attr 19 = WCA_ACCENT_POLICY, state 4 acrylic with a bright tint, then state 3
   blur-behind) returns success, but nothing of it shows, even under translucent tokens: GPUI's root is drawn
   opaque (swapchain alpha ignored, or an opaque clear). The accent was reset to 0 afterwards.

## Blur (OS, behind the window)

- No acrylic / blur-behind / `DWMWA_SYSTEMBACKDROP_TYPE` anywhere: 0 strings for acrylic, `DwmExtendFrame`,
  `DwmEnableBlurBehind`.
- `SetWindowCompositionAttribute` is resolved by name (`GetProcAddress`, user32) in `0xb0dc26c` and in its inlined
  twin `0x9f75d04`. Both write attr `0x13` with a **zeroed** 16-byte accent, i.e. they only clear it (panic text
  "composition: the window's DWM accent wasn't cleared"). `0x9f75d04` is reached through a thunk that checks one
  value (`== 1`) and tail-jumps to the clear. There is no Blurred branch in this build.
- `DwmSetWindowAttribute` users: `0x8352570` (popup windows: attrs 2, 0x22 border colour none, 0x21 corner pref),
  `0xb0dc3d2` (attr 0x14 immersive dark mode), plus `0xbf734c3`, `0xf279a10`, `0x104675e0` (not read).
- `DCompositionCreateDevice2` in `0xb0bbf3a`: the renderer uses DirectComposition, so a premultiplied swapchain is
  *possible*, but live (finding 3) the surface is opaque.
- **Answer:** real OS blur needs the window drawn with alpha. That means changing the renderer's swapchain alpha
  mode / clear colour (GPUI's "transparent" mode, which this build does not reach) plus our own accent. Too deep
  and risky for a theme option. Suggested ledger line: *"cannot: Phoenix 0.1.0.2208 draws its window opaque
  (DirectComposition swapchain without alpha, accent only ever cleared); blur of the theme's background image is
  drawn instead."*
- `discord_desktop_platform::backdrop::Backdrops` (App global; accessor `0x5a885bd`, TypeId
  `0xb87a70e49caaef7f 0x22d4002c2fe7751b`) is **not** blur: a per-window solid backdrop colour plus a theme-mode
  byte, the same thing `window.__discordSetBackdrop(bg, scheme)` sets for webviews.

## Background image

- 2.4.12's image element (safe client builder) and the App root view wrap (`out+0x40`, recon
  `ken-live-2.3.12-2.3.21-root-view`) are enough. Compose the App root as a stack: full-size image (cover) behind
  the client's own element, with background tokens made translucent by the theme. Not run yet: it needs a loader
  change, so it is the first live probe of the actual task.
- Source: the image element takes a URL. Serve the theme's image from the loader/proxy on `127.0.0.1` (PDSTheme
  embeds it as base64 in CSS; 3.1.3 can write it next to `theme.toml`).
- Native alternative for gradients: `mana_gpui::gradient_theme::{SurfaceFill, GradientBackground}` (Nitro colour
  themes; "Limited Time Color Theme" is free for everyone until 2026-12-13). The App-global accessors for the two
  type names are at `0x9225f70` / `0x9226210` (type-name users), with `gradient_theme.rs` users at `0x91fa900`,
  `0x91c2fb0`, `0x921c0b0`. Not chased further. A lead if PDSTheme's background is a gradient, not an image.

## Colours outside the palette

- `0x8bb6069` = `fn(out: &mut Hsla, rgba: u32)` (`0xRRGGBBAA` → `0x904be70` bswap/255 → HSL). This is how the client
  builds every colour from a hex, palette or literal. 2724 call sites in 1379 functions. Two byte-identical copies:
  `0xe4d6b6` (6 callers) and `0xd7ded83` (2 callers).
- Call-site sample (instruction before the call that sets `edx`): 64 immediates (40 distinct literal colours, e.g.
  `0x1a1a1eff`, `0x2b2c31ff`, `0x99aab5ff`, `0x5865f266`, `0xffffff1a`), 985 from memory, 910 from registers,
  765 set further back.
- Prologue: `push rsi; push rdi; sub rsp, 0x78; movaps [rsp+..], xmm9; …`. Whole instructions, no RIP-relative
  operand in the first 14 bytes, so an inline entry hook fits.
- Masked AOB (stack size and disp8 masked):
  `56 57 48 83 EC ?? 44 0F 29 4C 24 ?? 44 0F 29 44 24 ?? 0F 29 7C 24 ?? 0F 29 74 24 ?? 48 89 CE 48 8D 7C 24 ?? 48 89 F9 E8 ?? ?? ?? ?? F3 0F 10 0F F3 0F 10 47 04 F3 0F 10 57 08 0F 28 D8 F3 0F 5F`
  matches exactly the 3 copies (identical functions). Locator: hook every match, or pick by caller count.
- Hook: detour, `edx` looked up in a small `HashMap<u32,u32>` from the theme (`[colors.extra]` or similar, hex →
  hex), then call the original. It covers literal colours and palette colours alike (a remap of a value the
  palette also holds changes both; that is the user's choice). Not covered: colours built straight as float
  `Hsla` constants (not counted this pass).
- Cost: 2732 call sites, one hash lookup per colour build, while painting. Use an empty-map fast path.

## Repro: theme.toml not applied at start (2.3.1 / 2.3.22, not ken's tasks)

1. `theme.toml` with a few visible tokens (e.g. `background-base-low = "rgba(40, 0, 60, 0.35)"`) next to
   `config.toml` **before** launch; signatures with the built-in table (no `zz-*-2208.toml` override).
2. Launch Phoenix 0.1.0.2208 in-process. The log shows `theme: "<name>" on the palette accessor` about 6 s after
   `view wrap: on`.
3. Use the client for minutes (Friends, settings): no colours change, and there is **no** `theme: first call` line.
4. Settings → Appearance → Default Themes → pick another theme (Dark → Onyx). At once the log shows
   `theme: first call: tag 0 …, palette at …` and `theme: wrote N colours`, and the colours apply.
   Switching back to Dark applies them again.
Reading: `App::global::<ManaTheme>()` (the hooked accessor) runs on a client theme change, not on the per-frame
palette read, so a theme set before start or edited later is not shown until the client's theme changes.

## Ledger lines (ready to paste when 3.1.4 is worked, UTC time to fill in)

- `3.1.4 colours outside the palette: feasible on 0.1.0.2208. The client builds every colour from a hex through one function (rgba u32 -> Hsla, 3 byte-identical copies, ~2730 call sites); a masked AOB matches exactly those 3 and the prologue takes an entry hook. A detour remaps hex -> hex from the theme, covering literal and palette colours. — ken`
- `3.1.4 background image: feasible on 0.1.0.2208 with 2.4.12's image element composed behind the App root (out+0x40) and the theme's background tokens made translucent (token alpha blends inside the app, checked live); the composition itself is not probed yet. — ken`
- `3.1.4 background blur: cannot on 0.1.0.2208 as a real blur of what is behind the window: the window is drawn opaque (DirectComposition swapchain without alpha), the client only ever clears the DWM accent, and an accent set from outside shows nothing. Substitute: the background image is blurred by the loader before it is drawn. — ken`

## Next

1. Raise finding 1 (theme only applies on a client theme change) with the 2.3.1 owner. It matters for 3.1.3.
2. When Phase 3 starts: probe the image-behind-App-root composition live; write the rgba-remap hook with its
   locator plus `phoecord check`.
