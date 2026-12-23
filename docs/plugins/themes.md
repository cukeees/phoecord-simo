# Themes

A PhoeCord theme is a small TOML file with a name and a palette. The Phoenix loader reads it and
paints the client with it (task 2.3.1); while you edit the file, the client follows within two
seconds.

> **Status.** The format, the colour parser, the file watcher, the built-in themes, the
> hook that writes a theme into Phoenix's palette and the element rules (below) are written; the
> palette hook runs on Windows, Linux and, since #887, macOS (Apple Silicon). The element rules
> run on the supported Windows builds; on Linux and macOS a few of them (made hover styles, `::before`
> and `::after`, `@font-face` files) do nothing yet, see [`element-rules.md`](../element-rules.md).
> Discord's own colour theme (a Nitro gradient theme such as Midnight Blurple) paints over a
> PhoeCord theme: use Discord's Dark or Light (Settings, Appearance); PhoeCord's Themes page says
> so when it sees one on.

## The file

Put it as `theme.toml` next to `config.toml`. It is read when the client starts and
again whenever it changes. A file that cannot be read as TOML changes nothing and is reported in
the loader log; once it is mended it applies.

```toml
name = "Midnight"

[colors]
background-base-low = "#101014"
background-base-lower = "rgb(20, 20, 26)"
text-default = "hsl(0, 0%, 93%)"
text-muted = "#9a9aa6cc"     # with alpha
background-brand = "#8c9eff"
```

- `name`: shown in the themes picker. Without it, the file name is used.
- `[remap]` (Windows only) and `[background]` (Windows and macOS): see below (task 3.1.4).
- `[elements]`: CSS rules that style the client's elements, see below.
- `[colors]`: Phoenix palette token → colour. The keys are Phoenix's own 749 design-token names
  (`background-brand`, `text-default`, `border-subtle`, …; the full list is
  [`tokens_data.txt`](../../crates/phoecord-loader/src/theme/tokens_data.txt)). A key that is not
  one of them is skipped and reported in the loader log; the rest of the file still applies.
- Colours: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()` / `rgba()`, `hsl()` / `hsla()`, and, as Midnight writes them, `oklch()`, `color-mix()` (in `srgb`, `hsl` or `oklch`) and `transparent` (`theme/css_color.rs`).
- A bad entry (unknown shape, a colour that does not parse) is skipped and reported; the rest of
  the theme still loads.
- The first time the client reads its palette, the loader log gets one `theme: first call:` line
  with the palette's tag and the first 24 default colours by token name.

The tokens the built-in themes set (the three `background-base-*` rows are checked on 2.0.101321;
the built-in themes also set the chat input, hover/selected row and panel tokens, guessed from
Discord's own variable names):

| Token | What it paints |
|:---|:---|
| `background-base-low` | Not seen painting anything on 2.0.101321 (set anyway) |
| `background-base-lower` | The chat and the member list (confirmed on 2.0.101321) |
| `background-base-lowest` | The server rail, channel list, title bar and chat header (confirmed on 2.0.101321) |
| `background-surface-high` | Menus, popouts, tooltips |
| `text-default` | Normal text |
| `text-muted` | Secondary text, timestamps |
| `text-link` | Links |
| `background-brand` | Buttons and accents |
| `status-online`, `status-warning`, `status-danger` | Status colours |

## Colours outside the palette

`[remap]` draws one colour as another wherever the client builds it: colours written in the
client's own code that no token holds, and palette colours alike (task 3.1.4).

```toml
[remap]
"#1a1a1e" = "#101014"        # this colour at any alpha; its alpha is kept
"#5865f266" = "#ff007766"    # exactly this colour, alpha included
"#2b2c31" = "#20202880"      # this colour at any alpha, drawn at alpha 0x80
```

- Keys and values are hex only: `#rgb`, `#rrggbb` (any alpha matches, and a value of this form
  keeps it), `#rgba`, `#rrggbbaa` (exact). An exact key wins over a key without alpha.
- A remap of a value the palette also holds changes that token too.
- At most 256 entries; a bad entry is skipped and reported as `remap.<key>`.
- Applies from the client's start and on every edit of the file (checked live on 0.1.0.2208).

## Background picture

```toml
[background]
image = "midnight.png"   # next to theme.toml or in the themes folder, or an absolute path
# image = "https://example.com/picture.jpg"   # or an https link
fit = "cover"            # optional: "cover" (default) fills the window, "contain" shows it whole
```

An `https` link is loaded by the client's own image element, the way it loads avatars and
banners (no loopback server; the picture's host sees the request).

The loader serves the picture on `127.0.0.1` and draws it behind the whole client (task 3.1.4),
title bar included. `fit = "cover"` (the default) fills the window and cuts the picture where its
shape is not the window's (CSS `background-size: cover`); `fit = "contain"` shows it whole and
centred, with bars where its shape is not the window's. The cover is set on GPUI's `img`, which
PhoeCord uses for the picture wherever the loader finds it (the loader log's
`background: underlay built ... fit ...` line says which was used); if it is not found the
client's own image element draws the picture whole whatever `fit` says.
The client's surfaces are opaque, so the picture shows only where the theme makes them
translucent. On 0.1.0.2208 two colours cover the whole window, and both have to go:

```toml
[remap]
"#121214" = "#00000000"   # the base under the window: server list, channel list, main panel
"#1a1a1e" = "#00000000"   # the main panel: friends list, header
```

(Or with alpha, e.g. `"#1a1a1e" = "#1a1a1e99"`, to tint the picture.) With `#121214` fully
transparent the title bar area shows the system's own title bar (light on a light Windows
theme); a little alpha keeps it dark. Translucent `[colors]`
tokens do it too.

- png, jpg, webp or gif, at most 32 MB (a file; a link is checked only for `https`).
- Drawn as it is: Phoenix cannot blur (the window is drawn opaque, see
  `docs/phase-3/ai/ledger.md`), so a blurred or dimmed background is a picture that is already
  blurred or dimmed. The setup's "Save to PhoeCord" will write one so (3.1.4, after 3.1.3).
- Checked live on 0.1.0.2208: the picture loads from the loopback address and shows behind the
  client with the two remaps above.
- A new picture (an edit of `theme.toml`) shows at the next redraw of the whole window, for
  example a resize; until then the old one stays.

## Element rules

`[elements]` styles the client's own panels with CSS rules over Phoenix's element IDs: rounded
islands, borders, gaps, hidden parts, fonts. The language is [`docs/element-rules.md`](../element-rules.md).

```toml
[elements]
file = "islands.elements.css"   # optional: read first, next to theme.toml
css = '''
#sidebar-nav, #user-panels { border-radius: 16px; border: 1px solid #ffffff22; }
#sidebar-nav:hover { border-color: var(--background-brand); }
'''
```

- `var(--token)` reads a `[colors]` token; the CSS's own `:root` variables go over them.
- A bad declaration, rule or at-rule is skipped and reported in the loader log as
  `elements: line <n>: <why>` (the line in `theme.toml`), or `elements: <file>: line <n>: <why>`.
- `phoecord theme elements on|dump|off` records the IDs to write selectors with
  ([RUNBOOK](../RUNBOOK.md) §3i).

## Built-in themes

In [`themes/`](../../themes/) of the repository:

| File | Theme |
|:---|:---|
| `default.toml` | Discord (default): sets nothing, so the client keeps its own colours (its default values are not known yet) |
| `light.toml` | Discord Light |
| `high-contrast.toml` | High Contrast: black surfaces, every text colour at least 7:1 (WCAG AAA) |
| `midnight.toml` | Midnight 2.1.1 by refact0r (MIT): its palette and, as element rules, its layout (rounded panels with gaps, small user panel, 12px top bar, dot window controls, the moon, Figtree from `themes/fonts/`); what is 1:1 and what differs: [`docs/themes/midnight.md`](../themes/midnight.md) |
| `clearvision.toml` | ClearVision v7 by the ClearVision Team (Apache-2.0): its "Sapphire" picture behind the whole client (by link), see-through panels with its shading, its blue accent; what is 1:1 and what differs: [`docs/themes/clearvision.md`](../themes/clearvision.md) |
| `system24.toml` | system24 by refact0r (MIT), from its Discord Phoenix version: its palette and, as element rules, its TUI layout (square panels with thin borders, labels in the borders, DM Mono from `themes/fonts/`); what ships and what differs: [`docs/themes/system24.md`](../themes/system24.md) |
| `catppuccin-latte.toml`, `catppuccin-frappe.toml`, `catppuccin-macchiato.toml`, `catppuccin-mocha.toml` | Catppuccin's four flavours (MIT), colours only: [`docs/themes/catppuccin.md`](../themes/catppuccin.md) |
| `cyberpunk.toml` | Cyberpunk, PhoeCord's own, inspired by bielak's "Cyberpunk 2077" BetterDiscord theme (nothing copied: it has no licence): neon red lines, cyan text, yellow mentions and selection, black and wine panels, square boxes with a cut corner, Rajdhani from `themes/fonts/`; what it does and can't: [`docs/themes/cyberpunk.md`](../themes/cyberpunk.md) |
| `modern-glass.toml`, `modern-glass-light.toml` | Modern Glass, PhoeCord's own, inspired by Alexis Modern by AlexisJonsson and its Revamped version by hxntxihero (nothing copied: they have no licence): one flat base, the chat a rounded card, a pill message box, a floating dock, a near-white or near-black accent; the light one is for Discord's Light appearance; what matches and what can't be done: [`docs/themes/modern-glass.md`](../themes/modern-glass.md) |

A built-in theme an update adds is written to the themes folder at start and when the Themes page
opens, only when PhoeCord never wrote it before: one you deleted stays deleted and an edited copy
is never touched. The setup's Themes tab lists them with **Apply** and **Open in the editor**.

## From a Vencord theme

```
phoecord theme import Midnight.theme.css --out midnight.toml
```

A Vencord theme is CSS for the web client. What carries over to a native palette are its colour
variables (`--background-primary: #313338;` on `:root`, `.theme-dark` and so on); `var(--x)`
references inside the file are followed. Everything else (selectors, layout, fonts, images,
`@import`ed files) has no counterpart and is not read, with one exception: a theme that
`@import`s Midnight's module gets that module's colour rules (read from an excerpt PhoeCord
carries) under the theme file's own variables, and `--colors: off` turns them off. A variable
named like a palette token (`--control-primary-background-hover`) feeds that token. A theme's `@param` settings (`@param <name> <type> <default>` in its header, read as `var(--param-<name>)`) take their defaults. The element
rules a Vencord theme would need are written by hand in `[elements]`.

The command prints, on the error stream:

- **No palette token for:** colour variables that map to no Phoenix token;
- **Skipped:** mapped variables whose value is not a colour PhoeCord reads (`var()` to a variable
  the file does not define, a gradient, a keyword).

Without `--out` the theme is printed. `--name` sets its name (default: the file name).

The variables it knows, by token:

| Token | Discord CSS variables |
|:---|:---|
| `background-base-low` | `--background-primary`, `--background-base-low`, `--bg-base-primary` |
| `background-base-lower` | `--background-secondary`, `--background-base-lower`, `--bg-base-secondary` |
| `background-base-lowest` | `--background-tertiary`, `--background-base-lowest`, `--bg-base-tertiary` |
| `background-secondary-alt` | `--background-secondary-alt` |
| `background-surface-high` | `--background-floating`, `--bg-surface-overlay` |
| `text-default` | `--text-normal`, `--text-default`, `--text-primary` |
| `text-muted` | `--text-muted`, `--text-secondary` |
| `text-link` | `--text-link` |
| `background-brand` | `--brand-experiment`, `--brand-500`, `--brand-new-500` |
| `status-online` | `--green-360` |
| `status-positive` | `--status-positive` |
| `status-warning` | `--status-warning`, `--yellow-300` |
| `status-danger` | `--status-danger`, `--red-400` |

When several of them are in one file, the last one wins, as in CSS. Colours set for the light
appearance only (`.theme-light`, `@media (prefers-color-scheme: light)`) count only where nothing
else in the file sets them.
