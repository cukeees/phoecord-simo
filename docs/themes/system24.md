# system24: what ships and what differs

PhoeCord's built-in system24 (`themes/system24.toml`) is refact0r's system24 (MIT, `LICENSES/MIT-system24.txt`), from the Discord Phoenix version he wrote of it: `phoenix/system24.theme.css` at commit `54299535` (2026-12-17), kept as published in `crates/phoecord-loader/src/theme/system24/`. PhoeCord's element rules read that Phoenix CSS dialect, so the port is that file with its settings written in and the places where Windows differs from the macOS build it was written on changed; each change is marked `PhoeCord:` in the theme's comments.

- `[colors]` is what `phoecord theme import system24.theme.css` makes of the file (307 tokens): the import now reads the file's `@param` settings with their defaults. A test checks the shipped table against the import (`PHOECORD_REGEN_SYSTEM24=1 cargo test` rewrites it).
- `[elements]` are the file's element rules. A test (`crates/phoecord-loader/src/theme/system24_elements.rs`) holds every selector to the element paths of a recording made on Windows, Stable 2.0.101652 (`theme/system24/element-paths.txt`); the rules for views that recording did not visit are listed in the test.

## What ships

| system24 | Here |
|:---|:---|
| Palette (dark greys, `#c598e7` purple accent, the status colours) | `[colors]`; the element rules' own colours are the `--system24-*` variables at the top of `[elements]` |
| DM Mono for all text and code | `@font-face`: DM Mono (`fonts/DMMono-Regular.ttf`, `-Medium.ttf`, SIL OFL 1.1, `LICENSES/OFL-dm-mono.txt`) stands for "gg sans" and "gg sans mono"; PhoeCord writes the files into its themes folder |
| Every region a square box with a 2px border, the gaps between them the panels' colour | server list, channel list, user panel, channel header, chat, input, member list, DM profile, Friends header, list and Active Now, forum, thread |
| Square corners everywhere ("unrounding") | `#root::box { border-radius: 0; }`: buttons, inputs, rows, badges, status dots |
| Panel labels in the top borders | nav (server list), channels, user, channel, chat, input, members, friends, list, activity, forum, thread, in DM Mono on a patch that cuts the line |
| Border turns accent under the pointer | server list, DM profile and the labelled panels (header, member list, Friends, forum, thread) |
| Chat bar as its own panel under the messages ("separated") | `#chat-pane` rows; the typing row moved into the bottom of the message panel |
| New-messages bar as a full-width accent strip; APP and OFFICIAL tags on the accent | `#new-messages-bar-controls`, `#member-app-tag`, `#dm-official` |

## Different, and why

| system24 | Here | Why |
|:---|:---|:---|
| `--notice-background-critical` is the panels' colour | `#ca6e8c`, a red | its text is nearly the same colour (contrast 1.1) and could not be read |
| Settings on the theme's card (colours, panel labels on or off) | fixed defaults | PhoeCord's themes have no settings: edit `[colors]` and the `--system24-*` variables; `opacity: 0` in the "Panel labels" rule hides the labels |
| Flavours (Catppuccin, Nord, Rosé Pine, Tokyo Night, Everforest, light, ...) | the default flavour only | the Phoenix file ships one; a flavour is a palette edit |
| The server list without a label (the macOS window buttons sit on its corner) | labelled "nav", as on the web version | Windows has no window buttons there |
| Hover border on the channel list, the message panel, the user panel | none | as in the Phoenix file: the channel list's panel is drawn in two halves a rule cannot reach together, and `:hover` goes on a container with an ID (the others have none) |
| ASCII art, the Spotify bar, transitions (web version) | none | not in the Phoenix file; rules have no transitions |
| Discord's Light appearance | the dark sheet | the file is `@mode dark`, and PhoeCord applies the dark sheet only |

Changed from the Phoenix file for Windows (Stable 2.0.101652, from the recording):

- The rail's fade is a component's container without a place (`#rail-nav > div:not([id]) > SurfaceFill > div`). The fourth child, which the file hides as the fade, is a full-size layer here: it is kept, but inside the panel's borders, since over them it hid the top border by the "nav" label (live check on Stable 2.0.101989). The scrollbar strip is the third child, kept inside the panel as the file does.
- The channel list's top border is the header wrapper's own top border (`#sidebar-nav > div:not([id])`), not the top half's: the header's layers, painted after the top half, hid that line by the "channels" label (live check on Stable 2.0.101989). The top half keeps the corners under its side borders.
- The composer's field container is the third child of the input box (the second on macOS): the rule now takes the box's one direct child without an ID. Discord's colour layer is inside the box (`#composer-area ColorLayer::box`).
- The Friends row and the channel list header's layers are matched without a place (`div:not([id])`), their numbers being different here.
- Phoenix's own surface fills of the rail, the channel list, the user panel and the frame round the content are hidden, as in Midnight's port: on Windows they drew frame lines in the gaps.
- Phoenix's own sizes are logical pixels at any Discord zoom, a theme's `px` follow the zoom (Midnight's lesson, #1092): the rail and its rows (68 and 64) and the user panel's 8px offset are `dpx`.

## Stable 2.0.101989

2.0.101989 has no `SurfaceFill` containers, so their siblings' `:nth-child` places moved, and the Friends header has no ID of its own. Changed: the rail's scrollbar strip is the second child, the full-size layer the third, the fade the fourth (cleared by its own rule); every Friends header rule also names `#friends-main > #el`; the input's colour layer and the field's scroller are painted in the panel colour. The rules for `SurfaceFill`s and `#friends-header` are kept for older builds. This replaces the child numbers in the list above.

Not seen live. A test (`crates/phoecord-loader/src/theme/builtin_101989.rs`) holds the selectors to element paths recorded on this build (`theme/builtin_101989/element-paths.txt`). The recordings did not visit a forum, a thread, a DM's profile, the typing row, APP / OFFICIAL tags, the pending-member notice, the new-messages bar or a server banner. To look at: the column wrapper rule (`#app-body > div > div:not([id]) > div:not([id]):nth-child(1)`, a 12px gap) may now fall on the member panel's slot instead of the header and chat column.

Seen live on 2.0.101989 and changed since, the changes not seen live yet:

- Names in a server's member list lost their last letters. Discord keeps the widths of names it measured, by the family it asked for ("gg sans"), so names measured before the theme was picked kept the widths of the font they were first drawn in. Each window also keeps the fonts it looked up, so after a start a name could be measured in Discord's font and drawn in the theme's, with any theme that has a font (seen with Modern Glass). The loader now names the theme's font where the widths are kept, and has the windows look their fonts up again when the theme's change (`crates/phoecord-loader/src/hooks/element_rules/fonts.rs`); the theme's rules are not involved.
- The server's name over a banner was dark on the picture: Discord writes it in `white`, which is dark here, and the rule for it looked for `#mana-text`, an ID the text has only where it can be selected. The rule goes by place now, and one like it lights the invite button's icon.

## Not checked on a running client

Nothing here was tried live. To check, on Windows, Stable 2.0.101652, Discord's Dark appearance, at 100% and another zoom:

- The geometry was tuned by refact0r on macOS (Stable 2.0.101321): the 7px top offset under the title bar, the rail's 34.25px and the channel list's 16.25px bottom (both follow the user panel's height), the channel list's `top: -4px` and `left: 7px`, the label offsets. Windows' 25.6px title bar and its window controls may need other values; the user panel may not line up with the channel list's panel.
- `px` values other than the ones above follow the zoom while Phoenix's slots do not: at a zoom other than 100% the gaps under the rail and the channel list may be off by a few pixels.
- The views the recording did not visit: a forum, a thread beside the chat, an open server folder, the typing row, APP / OFFICIAL tags, the pending-member notice, the new-messages bar's button, the user panel's quest card and voice block, the Friends header.
- Dropping the top border of every layer at the channel list's header (`#sidebar-nav > div > div:not([id])`) may also take a line from the banner's layers.
- Phoenix's own fill of the input box is not hidden (the file does not hide it either): the input may be a shade lighter than the panels.
- PhoeCord's title bar buttons and toolbox stay where they are; they were not checked against the transparent title bar.
- macOS and Linux: `::before`, `::after` and `@font-face` need element builders PhoeCord does not locate there yet, so the labels, the channel list's and user panel's panels and DM Mono do nothing; the rest applies.
