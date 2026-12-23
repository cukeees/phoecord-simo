# Cyberpunk: what it does and what it can't

PhoeCord's built-in Cyberpunk (`themes/cyberpunk.toml`) is inspired by **"Cyberpunk 2077", the BetterDiscord theme by bielak** (Patryk Bielanin, [github.com/PatrykBielanin/discord-cyberpunk2077-theme](https://github.com/PatrykBielanin/discord-cyberpunk2077-theme), version 2.0.2), which a user asked for. That theme has no licence, so none of its CSS is copied: the file is PhoeCord's own, written for Phoenix after its look (its colours and where it puts them). Not affiliated with CD Projekt Red; "Cyberpunk 2077" is their mark.

The font is **Rajdhani** (Indian Type Foundry, SIL OFL 1.1, `LICENSES/OFL-rajdhani.txt`), four weights in `themes/fonts/`; PhoeCord writes them into its themes folder.

Needs Discord's Dark appearance (Settings > Appearance).

## What it looks like

| Look | Here |
|:---|:---|
| Neon red lines (`#ff003c`) | `border-*` tokens (25%, 50%, full), Phoenix's frame line (`app-frame-border`); a 2px line under the top bar, the channel header, the Friends header and the server name / DM search; a 1px line over the user panel, under the chat bar, left of the member list, the DM profile and Active Now, right of the settings sidebar; tooltips framed red with a red arrow |
| Cyan text (`#72eaf8`) | strong text, links, names, the channel names and icons (65% at rest, full on hover), outlined buttons |
| Yellow (`#f3e600`) | the selected row's text and icons, mentions and mentioned messages, warnings, the idle status, the reactions you added |
| Green (`#47d58b`) | brand text, online, positive; the new-messages bar dark green (`#38ab6f`) |
| Red filled buttons | `control-primary-*`, `control-critical-*`, switches, boxes, sliders, badges |
| Black bars, wine panels (`#170d16`) | top bar, server list, headers, user panel and settings sidebar black; channel list, member list, DM profile, popouts, menus, modals and inputs wine; the chat `#0c0308` |
| Rajdhani | `@font-face`: stands for Discord's "gg sans" (all UI and message text); code keeps Discord's font |
| Square boxes, the bottom-right corner cut | `#root::box { border-radius: 0 }` squares buttons, inputs, menus, popouts, badges; channel, DM and member rows, messages, embeds and the chat bar get a 10px bottom-right corner (the original's "cut") |
| Thin red scrollbars | `scrollbar-*` tokens: red thumb at 50%, no track |

## Different, and why

| Original | Here | Why |
|:---|:---|:---|
| Background: a wine-to-black fade (top to bottom) | flat: the chat is the fade's dark end, panels the wine | element rules paint solid colours only; no gradients |
| A picture | none | the original has none either; no game art is shipped |
| Selected channel: red fill over the wine | the red hover/selected fills (`interactive-background-*`), text yellow | same idea through the palette |
| Server list: yellow fill on hover, cyan pill on the selected server | Discord's own fills and pill, coloured by the palette | the server icon's hover fill and the pill have no element ID of their own in the recordings |
| Channel category bars (black bar, red inset outline, cut corner) | not styled | categories have no recorded element ID |
| Member list group labels in red with wide letter spacing | not styled (they follow `channels-default`) | no element ID; `letter-spacing` and `text-transform` are not read |
| Avatars square with a 5px corner and a red 1px ring | Discord's round avatars | an avatar's shape is its image's; a rule on every image would square emoji and server icons too |
| Profile popout: red bottom line, green/yellow tab labels | palette colours only (wine surface, red lines from `border-*`) | the popout's parts have no recorded element ID |
| Glowing text on the selected emoji tab | none | no shadows or glows in element rules |
| `clip-path` on the channel list | none | no clipping paths; the cut corner is a radius |
| Settings tabs: active tab yellow with a yellow underline | yellow text via `interactive-text-active` | no underline: the tab has no recorded ID |
| Discord's Light appearance | the dark sheet | the original is dark only too |

## Stable 2.0.101989

2.0.101989 has no `SurfaceFill` containers and draws the Friends header without an ID of its own. Changed: the Friends header is `#friends-main > #el`, and the chat bar's fill and red line no longer go on the typing row's empty slot as well. The rules for `SurfaceFill`s and `#friends-header` are kept for older builds.

Not seen live. A test (`crates/phoecord-loader/src/theme/builtin_101989.rs`) holds the selectors to element paths recorded on this build (`theme/builtin_101989/element-paths.txt`). The recordings did not visit a DM's profile, a message embed or the new-messages bar.

## Not checked on a running client

Nothing here was tried live. The selectors use element IDs recorded for the earlier ports (Midnight on Stable 2.0.101321, system24 and ClearVision on 2.0.101652, Windows); a test holds every selector to those paths (`crates/phoecord-loader/src/theme/cyberpunk_elements.rs`, `theme/cyberpunk/element-paths.txt`).

Live check, Windows, Stable, Discord Dark appearance, at 100% and 125% zoom, per area:

1. **Apply**: Themes page lists "Cyberpunk" (credit "PhoeCord, after bielak's Cyberpunk 2077"); apply it; `loader.log` has no `element rules: off` line and no `@font-face` warning; all text is in Rajdhani (narrow, squared letters).
2. **Top bar**: black with a 2px red line under it; window buttons and PhoeCord's title bar buttons still work.
3. **Server list**: black; icons, folders, the DMs button and the add/discover buttons where they were; the line between it and the channel list red-ish.
4. **Channel list**: wine; server name (and with a banner: the banner still shows, the name readable) on black with a red line; DM search the same in Home; rows cyan, the hovered/selected row a red fill with its bottom-right corner rounded, its text yellow; unread channels bright.
5. **User panel**: black, red line on top, the name and buttons readable; in a voice call the voice block too.
6. **Channel header**: black with a red line under it; topic and icons cyan; search box square.
7. **Chat**: very dark wine; messages hover faintly; a mention yellow; embeds square with the cut corner; pictures square; a code block black; the new-messages bar dark green; reactions cyan, yours yellow.
8. **Chat bar**: wine, square but for the cut bottom-right corner, a red line under it; placeholder faint cyan.
9. **Member list** and **DM profile**: wine, a faint red line on the left; rows with the cut corner on hover.
10. **Friends**: header black with the red line, the list on the chat's colour, Active Now wine.
11. **Popouts and menus** (right-click a message, a profile popout, the emoji picker): wine, square, red borders where Discord draws borders.
12. **Tooltips** (hover a server): black, red frame, red arrow.
13. **Buttons and inputs** (any modal, e.g. Create Server): primary buttons red, secondary cyan outlined, inputs wine with a faint red line, cyan when focused; switches red when on.
14. **Settings**: sidebar black with a red line on its right, the selected tab yellow; scrollbars thin red.
15. Switch back to another theme: everything returns, Discord's font comes back.

macOS and Linux: `@font-face` needs element builders PhoeCord does not locate there yet, so Rajdhani does nothing; the rest applies.
