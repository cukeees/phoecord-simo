# Element rules

The language a PhoeCord theme styles Discord Phoenix's elements with: CSS rules whose selectors name the element IDs Phoenix lays its containers out with. Third-party code (EUPL-1.2): see `LICENSES/`. The reader is `crates/phoecord-loader/src/theme/elements/`.

A theme carries its rules in `theme.toml`'s `[elements]` table, beside its `[colors]`:

```toml
name = "Islands"

[colors]
background-base-lower = "#16181d"

[elements]
file = "islands.elements.css"   # optional: read first, next to theme.toml
css = '''
:root { --panel: var(--background-base-lower); --line: #53607933; }

#sidebar-nav, #user-panels { background: var(--panel); border: 1px solid var(--line); border-radius: 16px; }
#sidebar-nav:hover { border-color: #46aec5; }
#user-panels > div:nth-child(1) { display: none; }
'''
```

`file` (a path next to `theme.toml`, or an absolute one) is read first, then `css`, as one sheet. The themes picker copies the picked theme to the active `theme.toml` next to `config.toml`, so a relative `file` is looked for there: keep the rules in `css`, or give `file` an absolute path, for a theme that is picked from the list. Variables are the theme's `[colors]` tokens (`var(--background-base-lower)`, each token as `--` and its name) under the CSS's own `:root`, `.theme-dark`, `.theme-light` and `@media (prefers-color-scheme)` ones; a later text's variables reach an earlier one's rules. Everything else is an element rule. Element rules inside those blocks apply in their mode (`.theme-light { #sidebar-nav { background: #f2f3f5; } }`), and `var()` reads that mode's variables, with CSS's fallback. PhoeCord does not read Phoenix's light or dark switch yet: the dark sheet (the rules outside any mode, and those in `.theme-dark` and `prefers-color-scheme: dark`) is the one applied. A variable whose name is no palette token (`--panel`) is the theme's own. `@shader` blocks are skipped.

Phoenix has no DOM. While Discord lays out an element, its window holds the stack of element IDs from the root down to it; that stack, with a level for each container without an ID, is the element's path, and selectors match it as CSS matches a DOM path. IDs (`#dm-list`) are strings Discord's engineers wrote and work like classes; component type names (`Avatar`) work like tag names. A rule is written into the element's style each frame, before Discord lays it out. Rules apply in file order and a later one wins; there is no specificity.

Property and at-rule names are read in any case, IDs, type names and font families as written. A theme has up to 4096 rules in each mode, one for each selector and one more for each `color` a container or `svg` rule passes to its text or icons, their blocks up to 65536 properties together, and a selector up to 1024 bytes; it reports its first 100 problems in each mode.

A mistake costs what it costs in CSS: the declaration, rule or at-rule is left out and the rest loads. What is over a limit is left out the same way. Each is logged in `loader.log` with the theme file's key `elements` and its line: `elements: line <n>: <why>` (the line in `theme.toml` for `css`), or `elements: <file>: line <n>: <why>`. A test in `crates/phoecord-loader/src/theme/elements/mod.rs` holds the tables below to the reader.

## Finding IDs

PhoeCord's element ID recorder records the IDs of the containers Discord lays out ([RUNBOOK](RUNBOOK.md) §3i): `phoecord theme elements on` starts a recording, `phoecord theme elements dump` prints the ID paths seen most often and writes them all to `element-ids.json` in PhoeCord's data folder (`--out <file>` copies it), `phoecord theme elements off` stops it, keeping what it saw, and `phoecord theme elements reset` forgets that. Each path is the IDs from the window's root down, the container's own last; `div` is a container without an ID (`div:nth-child(n)` when it is the n-th child of a `Div`). `phoecord theme elements tree --under <id>` shows the layout under an ID: each container's bounds, its `:nth-child` place (none when a component rendered it, which `:nth-child` cannot match) and the sizes, margins and padding Discord gave it. IDs are Discord's and can change with an update.

## PhoeCord's own elements

PhoeCord's overlay containers (what it draws over Discord's window) carry element IDs, so a theme moves or hides them with the same rules. Each ID is on the container PhoeCord pins or places; its own position (`position: absolute`, `top`, `left` or `right`, `bottom`) is written when the container is built and the rules after it, when the layout begins, so a rule wins. A row pinned with `left` (the title bar's) is moved with `left`; `right` set as well would stretch it.

| ID | The container | Pinned at (default) |
|---|---|---|
| `#phoecord-title-buttons` | the plugin buttons in the title bar | `top: 4px; left: 200px` |
| `#phoecord-toolbox` | the toolbox button (and its menu) over the title bar | `top`, `left: 80px` |
| `#phoecord-chat-bar-buttons` | the plugin buttons row beside Discord's chat input buttons (in flow, no position) | none |
| `#phoecord-account-card` | the quick-switch card over the account panel | its corner |
| `#phoecord-call-timer` | the call timer row on the voice panel | its row |
| `#phoecord-spotify-card` | the SpotifyControls card at the top of the user panel's stack (inside `#user-panels-host`); its cover is `#phoecord-spotify-card::image`; without rules it takes the palette's icon colour, and from a light theme its `panel-bg` and text colours too | none (its place is a holder's) |
| `#phoecord-spotify-cover`, `#phoecord-spotify-cover-large` | the card's cover, small or enlarged by a click, and in it the enlarged picture (behind the small one until the click) | none |
| `#phoecord-spotify-title`, `#phoecord-spotify-artist`, `#phoecord-spotify-album` | the card's lines of text; without an album it has two | none |
| `#phoecord-spotify-buttons` | the card's row of buttons, each with its own ID: `#spotify-shuffle`, `#spotify-previous`, `#spotify-toggle`, `#spotify-next`, `#spotify-repeat` (their icons are pictures in the palette's icon colour, so `::icon` does not reach them) | none |
| `#phoecord-spotify-times` | the row with the two times, under the bar | none |
| `#phoecord-spotify-track`, `#phoecord-spotify-progress` | the bar, and the part of it already played | none |
| `#phoecord-char-counter` | the character counter row beside the composer buttons | none |
| `#phoecord-gif-provider` | the GIF provider picker | its corner |
| `#phoecord-notifications` | the notification cards in the bottom-right corner | `bottom`, `right` |

Example, for a short title bar: `#phoecord-title-buttons { top: 90px; }` or `#phoecord-toolbox { display: none; }`. The Spotify card's height is fixed and Discord's panel starts right under it, so a rule that makes the card taller covers the panel. The IDs also show in `phoecord theme elements dump`.

## Selectors

| Selector | Read | |
|---|---|---|
| `#dm-list #dm` | yes | an ID anywhere under another |
| `#app-body > #sidebar-nav` | yes | directly under: a container or component between them is a level |
| `#a, #b` | yes | |
| `#chat-row-*`, `#list > * > #row` | yes | `*` in a name is any run of characters, and alone any name; `div` is any container |
| `Avatar > div`, `mana_gpui::components::avatar::Avatar > div` | yes | a type name by its last part or whole, never the last part |
| `div`, `div[id]`, `div:not([id])` | yes | any container, one with an ID, one without |
| `#x:nth-child(2)`, `#x:first-child`, `#x:nth-last-child(2)`, `#x:nth-child(odd)` | yes | every child counts but an added `::before` or `::after`; each row of a scrolling list is a first child; only a container that is itself one of the children has a place, not an `svg`, a `node` or a container a component renders |
| `#x:not(:first-child)` | yes | one part inside |
| `#x:hover` | yes | at the very end, on a container with an ID |
| `#x svg`, `#x > node` | yes | an icon, a layout box that is no container |
| `#x::text`, `#x::icon`, `#x::image`, `#x::box`, `#x::after`, `#x::before` | yes | what `#x` paints, and elements added first and last among its children |
| `*`, `body`, `#app-mount` | no | blocks of variables, like `:root`: they hold variables and rules, and a property in them does nothing |
| `Avatar` | no | a type name is never what a rule styles |
| `dm-list` | no | an ID is written `#dm-list` |
| `.dm` | no | there are no classes |
| `div#x` | no | an ID stands alone |
| `#a + #b`, `#a ~ #b` | no | a path holds ancestors, not siblings |
| `#a img` | no | the images an element paints are `#a::image` |
| `#a:focus`, `#a:active` | no | `:hover` is the one state |
| `#x > div:hover`, `#x svg:hover` | no | `:hover` goes on a container with an ID |
| `#a:nth-child(2n+1)` | no | a position is a number, `odd` or `even` |
| `#a:not(#b, #c)` | no | `:not(#b):not(#c)` |
| `div:nth-child(2)::text` | no | what is painted is found by names alone |

## Properties

| Declaration | Read | |
|---|---|---|
| `background: #16181d`, `background: rgb(22 24 29 / 50%)` | yes | any colour `[colors]` reads |
| `background-tint: #ffffff20` | yes | the colour of a solid background Discord set itself, its alpha times the tint's, whatever rules set before: the hover and selection fills Discord's components draw keep their states and fades. On a container or `::box` |
| `color: #fff` | yes | on a container, also the text painted inside it, unless its `:hover` sets a colour; on `svg`, the icon |
| `border: 2px solid #333`, `border: 1px solid rgb(83, 96, 121)` | yes | solid only |
| `border-color: #333`, `border-top-width: 0`, `border-width: 1px 0` | yes | |
| `border-radius: 16px`, `border-top-left-radius: 0` | yes | |
| `padding: 4px 8px`, `margin-right: 12px`, `inset: 0`, `top: 100%` | yes | one to four values; a percentage is of the parent |
| `padding-inline: 4px 8px`, `margin-block: 2px`, `inset-inline: 0`, `border-block-width: 1px` | yes | two opposite sides, start then end |
| `padding-inline-start: 4px`, `inset-block-end: 0`, `border-inline-end-width: 1px` | yes | one side, as for left-to-right text |
| `width: 49px`, `height: 50%`, `min-width: 0`, `max-height: 10px`, `gap: 12px` | yes | |
| `position: absolute` | yes | `absolute` or `relative` |
| `display: none` | yes | |
| `display: flex` | no | an element is flex or block as Discord made it |
| `flex-direction: column`, `align-items: center`, `align-self: flex-end`, `justify-content: space-between` | yes | on a container, with CSS's keywords |
| `align-items: middle` | no | |
| `flex-wrap: wrap` | yes | on a container: `nowrap`, `wrap` or `wrap-reverse` |
| `flex-grow: 1`, `flex-shrink: 0` | yes | on a container, a number from 0 to 1000; `flex-grow` on a build whose style has it |
| `row-gap: 4px`, `column-gap: 8px`, `gap: 4px 8px` | yes | `gap`'s two values are the row gap, then the column gap |
| `opacity: 0.5` | yes | |
| `opacity: 50%` | no | a number from 0 to 1 |
| `overflow: visible` | yes | `visible`, `clip` or `hidden` |
| `overflow-x: hidden`, `overflow-y: clip`, `overflow: hidden visible` | yes | `overflow`'s two values are x, then y |
| `overflow: scroll` | no | |
| `content: "chat"`, `content: ""` | yes | on `::before` and `::after`, which are added only with one: up to 200 bytes, in `#x`'s font and colour unless they set their own |
| `font-family: "DM Mono"`, `font-size: 16px`, `font-weight: 500`, `line-height: 16px` | yes | on `::before` and `::after`, their text; on a container they reach none of Discord's text, which brings its own font, so change a family everywhere with `@font-face` |
| `line-height: 1.5` | no | write px |
| `color: #fff !important` | no | a later rule wins |
| `width: calc(100%)` | no | |
| `width: 12` | no | a length has a unit; `0` alone does not need one |
| `border-width: 1dpx` | yes | a pixel at any zoom, for hairlines |
| `colour: #fff` | no | unknown property |

Lengths are pixels at 100% zoom: `px` are written as rems, a 16th of one, which Discord's zoom scales as it scales its own sizes; `dpx` are not.

## At-rules

| CSS | Read | |
|---|---|---|
| `@font-face { font-family: "Figtree"; src: url("fonts/Figtree.ttf"); }` | yes | a font file next to the theme file (or in PhoeCord's themes folder), for Discord's process only; the name is a family the file holds, or the face is left out with a warning naming what it holds; a file over 64 MiB is left out too |
| `@font-face { font-family: "gg sans"; src: url("fonts/Figtree.ttf"); }` | yes | one of Discord's families named for a file of one family stands for it |
| `@font-face { font-family: "X"; src: local("Y"); font-weight: 700; }` | no | that descriptor is left out and the face kept: the font's own weights and styles are used |
| `@font-face { font-family: "gg sans"; src: local("Figtree"); }` | yes | Discord's main or code family (`gg sans`, `ABC Ginto…`, `gg sans mono`) stands for another; when that family is not on the PC, the system's own fallback font is drawn |
| `@import "palette.css";` | no | `@import` is not read: use `[elements]`'s `file` |
| `.theme-light { #x { gap: 4px; } }`, `@media (prefers-color-scheme: dark) { #x { gap: 4px; } }` | yes | in that mode only |
| `@media (min-width: 800px) { #x { gap: 4px; } }`, `@media (prefers-color-scheme: dark) and (min-width: 800px) { }` | no | `@media` is read for `prefers-color-scheme` only |
| `@layer base { }` | no | |

## Where rules are applied

| Rule ends in | Applied | Hook |
|---|---|---|
| a container (`#id`, `div`) | as the container is laid out, into its style or its hover style; `background-tint` only where Discord set a solid background | `Div`'s layout |
| `svg` | as an `Svg` is laid out, into its style; with no position in the selector, also its colour as any icon is painted | `Svg`'s layout |
| `node` | into the style the box hands the layout engine | the layout request, which also reads the rem size painted `px` lengths follow |
| `::text`, `::icon`, `::image`, `::box` | as GPUI paints it, on a copy of the colour, corners or quad; so `::text` takes a colour, not a font | `Window::paint_glyph`, `paint_svg`, `paint_image`, `paint_quad` |
| `::before`, `::after` | as the container is laid out: a container of their own put first and last among its children and styled as containers are, which GPUI lays out, paints and drops with it; `position: absolute` places one against the container, and `#x::text` and `#x::box` reach what it paints as they reach `#x`'s own | `Div`'s layout |
| `@font-face` | its file is read when the theme is applied and handed to GPUI's text system on Discord's UI thread, at the next layout of the window's outermost container; Discord's family is mapped as fonts are looked up, and where Discord picks a display name's font, since it keeps the widths of names by family; until the files are handed over the fonts from before stay. A change of families alone is handed over too, with no file, since each window keeps the fonts it looked up until the text system is given some | `TextSystem::add_fonts`, detours on `TextSystem::resolve_font` and `name_font` |

What the hooks need is located as Discord starts (the structural `element_rules`, `resolve_font`, `add_fonts` and `name_font` targets, `phoecord sigs`), but a hook goes in only while a rule in effect needs it, put in and taken out each time the theme file is loaded, with Discord's other threads held: a theme without element rules hooks nothing, and one with only `::text` rules hooks only `paint_glyph`. The container layout's detour is the element ID recorder's, shared: it is in while either needs it. The rules reach Discord's UI thread through a generation number each hook checks, so a theme edit applies at the next frame; once the hooks are in or out, that frame also refreshes the whole window as GPUI's `Window::refresh` does (the `window_refresh` target), because views GPUI caches, such as the channel list (`#sidebar-nav`), would otherwise keep what they drew until they redraw on their own. If a locator misses, a hook does not go in or one panics, element rules are off for the rest of the run: every hook comes out, `loader.log` says why (`element rules: off for this run: ...`), and the theme's colours apply as before. `PHOECORD_SKIP=element_rules` leaves the engine out; `PHOECORD_SKIP=element_ids` leaves out the container layout too, so container rules and `::before`/`::after` do nothing.

A hover style made where Discord gave a container none, `::before` and `::after`, and `@font-face` files are built with the client's element builders the overlay locates; where those are missing (so far on Linux and macOS) such rules do nothing and the rest apply. Windows x64 Stable is the build the locators are checked on (2.0.101321); Linux x64 and macOS arm64 run the same engine where the locators find their targets, unverified on a live client. An `svg` rule with a position in its selector reaches only GPUI's `Svg`, not Mana's own icon element or a Lottie icon.

Since Windows Stable 2.0.101989 `paint_svg` takes nine arguments (an optional mask came in before the colour). On Windows the icon hook changes the colour's pointer where the caller put it and jumps to the function, so it works with any number of arguments (not checked live there yet). On Linux and macOS builds of nine arguments that hook stays off and icons keep Discord's colour; the other rules work.
