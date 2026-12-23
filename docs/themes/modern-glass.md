# Modern Glass: what matches, what differs and what can't be done

PhoeCord's built-in Modern Glass (`themes/modern-glass.toml`, and `themes/modern-glass-light.toml` for Discord's Light appearance) is inspired by **[Alexis Modern](https://github.com/AlexisJonsson/AlexisJonsson.github.io/tree/master/BetterDiscordAddons/Themes) by AlexisJonsson** and its **[Revamped version by hxntxihero](https://github.com/hxntxihero/Alexis-Modern-Theme-Revamped)** (the beta of 2026-12-06). The look and the idea are theirs. Neither has a licence, so nothing of them is copied (no CSS, icons or pictures): both files are PhoeCord's own, written for Phoenix after the look.

**Run live three times** (Windows Stable 2.0.101989, 80% zoom, 2026-12-22; the light version once, the channel and settings only): the chat and friends cards, the dock with the Spotify card, the message box, the mark of a mention, the member list without name plates, the folder's tile, settings, menus, pins, popouts and the emoji picker came out as meant.

The first rules came from a recording on Stable 2.0.101652. 2.0.101989 lays some of it out differently: the fills Discord drew as containers (`SurfaceFill`) are gone, which moves their siblings' `:nth-child` places, and the mark of a mention is no longer a container. The rules fit 2.0.101989; the ones for 2.0.101652's fills are kept. A test (`crates/phoecord-loader/src/theme/modern_glass_elements.rs`) holds every selector to a recorded path (the Spotify card's own IDs are newer), and the two versions' rules to each other.

## Matches

| Alexis Modern Revamped | Here |
|:---|:---|
| One flat base (`#1d1d1d`, as its pictures show it; its source says `#1f1f1f`; light `#f2f3f5`) under the top bar, channel list, header row and member list, no lines between them | the same colours in `[colors]`; the containers' own fills, borders and Phoenix's frame line taken away |
| The chat a card one step off the base (`#2b2b2b`; light white) that starts under the header, 12px round corners, 8px above the window's bottom | `#chat-pane` and the friends list, with 8px beside them too and a hairline, since Phoenix has no shadow to lift the card; a forum has the corners and the hairline, no gap |
| Activity card, voice panel and Spotify player joined into one island | one card behind the whole stack (`#user-panels-host`), one hairline, a line where the Spotify card meets the panel; the player's title, artist, times, buttons and accent progress bar as the original's |
| No name plates: member list, DM list, user panel | picture hidden; the colour, a gradient, cleared as it is painted (`::box`) |
| Quiet hairline on the open row; category names quieter than channels | `::box` on the rows (it reaches the painted ones: open and hovered); `#...kcat-*::text` |
| The mark of a message that mentions you in the accent, not amber | up to 2.0.101652 `background-tint` on its bar; on 2.0.101989 the palette's `icon-feedback-warning` (warning icons take the colour too) |
| Folder on a glass tile of a server's size; the open server's mark 24px long | `#folder`, `NativeHalfPill` |
| Header and message box icons near the text's colour | `#tb-*::icon`, `#gif::icon` and the others; on 2.0.101989 since the icon hook takes its nine arguments (not seen live yet) |
| Member list's activity cards in the chat card's colour | `background-tint` on the card |
| Settings: page list on the base, the page a card, its groups cards with 20px corners, your profile a card, round close button, red under the pointer | `#user-settings-*`, `#us-*` |
| Near-white accent `#ececf1` with ink `#141416` (light: `#1c1c21`, `#f5f5f7`) on switches, radios, boxes, main buttons, sliders, reactions, mentions; links stay blue | `[colors]` |
| Discord's blurple gone from Home, tags and badges | a plain grey, white on it |
| Message box: a pill (22px corners, `#414141`), 12px from the sides and the bottom, round button wells, no apps button | `#composer-area`; delete the `#apps` rule for the button |
| Inbox as a round well; page title, back / forward and help hidden | `#inbox`; delete a selector of the "Title bar" rule to have one back |
| Profile popout: rounded with a hairline, the banner's top corners with it, the cards in it with 12px corners | `#profile`, `#profile-banner`, `#account-*-menu`; corners `--mg-popout-radius` |
| Emoji, GIF and sticker picker: a rounded panel, the category list a shade off it, search and tabs as pills, GIFs and stickers with 12px corners; pinned messages as cards | `#emoji-picker-trap`, `#emoji-rail`, `#gif-results`, `#sticker-list`, `#pins-rows` |
| Search fields as pills; quiet row washes with 8px corners; thin scrollbars; pill reactions; round embeds and pictures; no amber on mentioned messages | element rules and `[colors]` |
| Clean member and DM lists: no lines | `#member-list-aside`, `#dm-header`, `#guild-header-row` |
| Menus with 14px corners, a hairline and rounded items; tooltips as small chips with no arrow; rounder dialogs | element rules and `[colors]` |
| Divider after Home, 10px between servers | Phoenix's own divider; `--mg-server-gap` |
| Segoe UI for text | where it is installed (Windows); no font is shipped |

## Differs

| Original | Here | Why |
|:---|:---|:---|
| Horizontal server bar | the server list stays on the left, in the same style | see "The horizontal server bar" |
| 50px server icons (Discord's are 40px) | Discord's size | Phoenix draws each icon on its own mask (`BlobMask`), which carries its size and its layers' sizes as numbers, not as layout: a rule can enlarge the box around it, not the drawing |
| Account button at the right of the top bar | your name and avatar stay in the dock | they are a child of the user panel at the window's bottom; a rule cannot give an element another parent, and stretching the panel over the window would put it over the lists and break the room Phoenix keeps for it |
| Dock of three round buttons, centred, under the cards | the account row, with your name and avatar in it, is the foot of the one card | the row is one container with the name; its parts have no wrapper to round apart |
| Frosted glass (`blur-mode: full`) | solid surfaces, as the original's `blur-mode: off` | see "Cannot" |
| Server banner as a card under the server's name | the same in the dark version, by padding inside Phoenix's box, so smaller; the light version keeps Discord's banner | Discord keeps the name over a banner white, which needs the picture behind it |
| White mark beside the open channel and member | the row's wash and hairline; the open server keeps Discord's mark, shorter | rules have no selected state, and an element added to the row would show on every row |
| Messages scroll on under the message box and the header | they end above it, as in Discord | without blur the text would run through them |
| Profile popout always dark grey | a profile with colours of its own (Nitro) keeps them, with the theme's corners and hairlines | they are the person's choice, and the text on them is Discord's for those colours |
| Popout and picker corners 16px | 14px | the pickers' inner parts paint their own square corners; each is rounded apart, and a larger corner shows more of the ones no rule reaches |
| Muted text `#787878` | `#9e9ea4` | about 3:1 on the chat card is hard to read |

## Cannot, by element rules

| Original | Why |
|:---|:---|
| Backdrop blur | Phoenix has no blur behind an element, and nothing in PhoeCord adds one (`[background]` bakes blur into its own picture's file) |
| Shadows, sheens and fades, profile colour wash, ambient banner | rules have solid colours only; hairlines stand for the shadows' edges |
| Animations (menu cascade, springs, member list slide) | no transitions or transforms |
| Menu presets (`essentials`, `minimal`) and menu icons, Cut / Copy / Paste as a row | entries have one shared ID (`el`), so none can be named, and their count changes with the message, so none can be counted; icons need new elements. PhoeCord's own menu settings hide entries |
| Small-caps category and group labels, bigger member names, times shown on hover | text sizes and case are the text's own; no hover through a parent |
| Offline members greyed, chevrons of the dock's buttons shown on hover | no state in rules, no hover through a parent |
| Gift button | not in the recording, so no rule; HideNitroClutter hides it |
| Sticky headings of the pickers with a fill of their own; the status bubble's colour | no container of theirs is told apart from the rest |
| Full profile, call view, voice panel, soundboard, search results, inbox | no recorded IDs yet (see "Recordings needed"); they take the palette |
| Rounded window corners | the window is Windows' |

### Recordings needed

Not seen live, so nothing is known of how these look: the call view and the voice panel, a forum, a thread beside the chat, a DM with its profile at the side, search results, a server with a banner, the full profile, the inbox, a message with reactions, a dialog. The ones with rules (forum, thread, banner, reactions, dialog, the open menus) have them from Stable 2.0.101652's recording.

On a Discord started through PhoeCord: `phoecord theme elements on`, open the view and move the pointer over its parts, `phoecord theme elements dump --out <file>.json`, then `phoecord theme elements reset` before the next (`off` after the last). A recording holds server, channel and user IDs: do not commit one.

### The horizontal server bar

The rules can move and size the list's container (`#rail-nav` as a strip under the title bar), and re-place each row's pill. They cannot turn the list. `#rail-list` is not a flex box but Discord's own virtual list (`mana_gpui::components::virtual_list`): each frame it lays its rows out one by one, each as a layout of its own, and puts row *n* at the sum of the heights before it. `flex-direction` has nothing to act on, a row's own position is not read by the list, and a selector cannot count rows (each is a first child), so no rule can place them side by side. A list squeezed into a strip would show one server.

What the engine would need (not built; the owner decides):

1. A detour on the virtual list's prepaint for the list whose ID is `rail-list`: rows placed along x, the visible range taken from the width, row widths as the pitch.
2. Its wheel and scroll-to handling fed with the wheel's y as x (`smooth_wheel.rs`), and the "new above / below" jumps.
3. The server list's drag and drop (`rail.rs`), which finds the slot from the pointer's y.
4. Tooltips opened below instead of to the right, and the open folder's tray drawn along x.
5. The room of the column: Phoenix takes the list's 64px and the user panel's height off it.

Rules would do the rest: the strip's place, the pills, the base. A detour on the `BlobMask`'s size would give 50px icons, and an account button drawn by PhoeCord's overlay (opening Discord's own popout) the one at the right.

## Settings

In a copy of the theme file (Themes folder):

| Original | Here |
|:---|:---|
| `--hxh-accent`, `--hxh-accent-ink` and their light pair | `[colors]`: replace `#ececf1` and `#141416` (light: `#1c1c21`, `#f5f5f7`) |
| `--hxh-safe-zone` | `--mg-safe-zone` (12px) |
| `--server-spacing` | `--mg-server-gap` (10px) |
| `--hxh-card-gap`, `--hxh-card-side` | `--mg-card-gap` (8px, one value for both) |
| `--hxh-banner: card / native` | the four `--mg-banner-*` (all `0`: Discord's banner) |
| `--hxh-apps-button` | delete the `#apps` rule |
| `--hxh-blur-mode` | always as `off` |
| corners (fixed in the original) | `--mg-card-radius`, `--mg-message-box-radius`, `--mg-dock-radius`, `--mg-menu-radius`, `--mg-row-radius` |
| bar tint, header gap, icon size, account button, divider, category alignment, voice hover, dock stack, typing dots, sticker corners, member list animation, menu presets | none: what they set is not here (above) |

The light version is a theme of its own, because PhoeCord does not read Discord's Light / Dark switch: pick it with Discord on Light, the other with Discord on Dark. A Nitro colour theme paints over both.

## Live check

Windows, Stable, Discord on Dark, at 80%, 100% and 125% zoom:

1. **Apply** "Modern Glass" on the Themes page. `loader.log` has no `element rules: off` and no `@font-face` line; text is in Segoe UI.
2. **Top bar**: one colour with the server list, channel list and header, no lines; the inbox opens; window buttons, PhoeCord's title buttons and toolbox work.
3. **Server list**: a folder's tile centred, open and closed; icons centred, 10px apart, none cut; Home's logo visible at rest, hovered and open; wheel scrolling, dragging a server, opening a folder, pills and tooltips work; the last server is reachable.
4. **Channel list**: a server with a banner shows it as a card under the name, also while scrolling the list; without one nothing is shifted; hovered and open rows rounded; the width handle works; the last channel clears the dock.
5. **Dock**: with a track playing, the Spotify card and the panel are one card with one unbroken hairline and one line between them; the bar is near-white, the buttons spread out and light up under the pointer (this needs a loader from 2026-12-22 on: older ones do not give the card's IDs to rules); no name plate picture or colour; mute, deafen and settings work; the same without a track, and in a call (voice panel, CallTimer) and with PhoeCord's panel buttons.
6. **Chat**: a card with a gap at its left, right and bottom, four round corners and an unbroken hairline, also with the member list closed; the new-messages pill; a mention (accent mark), an embed, a picture, a hidden spoiler (its text not visible), reactions.
7. **Message box**: a pill with 12px around it and nothing square behind it, lighter than the chat card (`#414141` on `#2b2b2b`), its text and buttons above the fill, also while typing; the same with a reply bar, an attached file, several lines and the `@` list open; PhoeCord's chat bar buttons and character counter in place; a thread's box too.
8. **Header**: search field a pill, also in a DM and a thread; its results open.
9. **Member list**: no line, no name plate pictures or colours; hover wash and the activity line under a name still shown; the activity cards neutral grey.
10. **Friends**, a **forum**, a **thread beside the chat**: each a card on the base, its foot not cut.
11. **Menus** (message, server, channel, reactions; over a dialog too): 14px corners, one hairline, items rounded, PhoeCord's entries work. **Tooltips**: chip, no arrow. **Profile popout** (someone without Nitro colours, someone with them, your own): round corners with no square ones under them, nothing cut. **Pickers** (emoji, GIFs, stickers): the same, the search field's ring follows its pill. **Pins**: cards.
12. **Buttons and switches** in a dialog and in Settings: main button near-white with dark text, switches near-white with a dark knob. Settings' groups are cards that do not touch each other; long pages scroll to their end; PhoeCord's own pages too.
13. MessageLogger's deleted messages and PhoeCord's notifications look as before.
14. Discord on Light, "Modern Glass Light": steps 2 to 12, all text readable.
15. Back to another theme: everything returns.

macOS and Linux: `::before`, `::after` and `@font-face` need element builders PhoeCord does not locate there yet, so the dock has no outer hairline; the rest applies.
