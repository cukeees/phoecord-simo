# ClearVision: what is 1:1 and what differs

PhoeCord's built-in ClearVision (`themes/clearvision.toml`) ports ClearVision v7 by the ClearVision Team (Apache-2.0, 7.0.1, commit `d64ed981`, https://github.com/ClearVision/ClearVision-v7) to Discord Phoenix, which has no DOM: `[background]` is its picture, `[colors]` its settings as palette tokens, `[elements]` its per-panel shading as [element rules](../element-rules.md), all written by hand from `ClearVision-v7-Vencord.css` (the settings) and `src/theme` (the rules that `main.css` is built from). The licence is `LICENSES/Apache-2.0-clearvision.txt`; the credit is in `NOTICE` and the setup's Credits.

The default picture is ClearVision's own, "Sapphire" (art by Kuldar Leement, "Stellar collision"), as a link to ClearVision's site (`https://clearvision.github.io/images/sapphire.jpg`), the way ClearVision itself loads it: PhoeCord does not ship the picture. The client's own image element fetches it from that site at start, as it fetches avatars (so GitHub Pages sees the request). Change it in the theme file (any `https` link, or a picture file next to it or by absolute path), or delete `[background]` for none.

Needs Discord's Dark appearance: ClearVision's "Ash" shading is ported, and a Nitro colour theme paints its own surfaces, its gradient over the picture too, so the picture does not show anywhere (the loader log says `background: Discord's Nitro colour theme is on`).

## The same as ClearVision

| ClearVision | Here |
|:---|:---|
| `--background-image` (Sapphire), behind the whole app (`.bg`) | `[background] image`, drawn behind the client's content, title bar included |
| `--background-shading` rgba(0, 0, 0, 0.4) over the whole app (`.appContainer`), its colour at 0.1 more inside (`.appInner`) | `#workspace`, `#app-body` |
| Panels shaded by its colour at an alpha of their own (`hsl(from … / calc(percent * factor))` replaces the alpha): channel list and DM list 0.2, member list and DM profile 0.3, chat and friends 0.4, channel header and account panel 0.5 | `#sidebar-nav`; `#member-list-aside`, `#dm-profile-aside`, `#friends-active-now`; `#chat-pane`, `#friends-tab-panel`; `#channel-header`, `#friends-header`, `#user-panels` |
| Server list unshaded (`.guilds wrapper`: transparent), no separator | `#rail-nav` and its parts see-through, its line hidden |
| Channel list's top-left corner rounded 10px, no border | `#sidebar-nav`; Phoenix's frame line hidden |
| DMs button on `--card-shading`, `--hover-color` under the pointer | `#home-face`, `#home-face:hover` |
| Chat bar on `--input-shading` with a 2px ring at 0.1 | `channeltextarea-background`, `chat-input-background`; `#composer-area > div` 2px border, rounded 8px |
| Popouts and menus `--popout-shading` 0.6, cards `--card-shading` 0.2, modals `--modal-shading` 0.4 | `background-surface-*`, `bg-surface-raised`; `card-*`; `modal-*` |
| `--main-color` #2780e6 / `--hover-color` #1e63b3 on filled buttons, links, the selected channel, number badges, switches, check boxes and radios, focus, the speaking ring | `control-primary-*`, `background-brand`, `text-link`, `text-brand`, `interactive-background-selected`, `badge-*`, `switch-*`, `checkbox-*`, `radio-*`, `border-focus`, `status-speaking` |
| Mentioned and replied-to messages: the accent at 0.1 | `message-mentioned-background-*` |
| Text `--normal-text` #d8d8db, `--muted-text` #aeaeb4; status and danger colours | `text-default`, `text-muted`; `text-status-*`, `icon-status-*`, `status-*`, `control-critical-primary-*` |

## Different, and why

| ClearVision | Here | Why |
|:---|:---|:---|
| Picture fills the window (`--background-size: cover`) | the same where the picture is built with GPUI's `img` (Windows, macOS and Linux where it is located): its `object_fit` is set to cover (`fit = "contain"` in `[background]` shows it whole); else fitted whole and centred | `object_fit`'s place is taken from what `img` writes at the end of its `Img` and checked before it is written; the client's own image element has no known place for it (the log's `background: underlay built ... fit ...` line says which) |
| `--background-filter` (saturation), blur | none | Phoenix cannot filter or blur at render time; a blurred or dimmed picture is a file that is already so |
| `--background-position`, `--background-attachment` | centred, fixed | no setting for them |
| User popout and user modal with the picture behind them (`--user-popout-image`, `--user-modal-image`) | on the popout and modal colours | only one picture, behind the whole client |
| Account panel the full width of the server and channel lists, at the window's bottom | Phoenix's own place, the channel list's width | moving Phoenix's panel host needs a live check (see Midnight's user panel) |
| Selected channel slides in (`cv-channel-select`), hover glides | instant | element rules have no animations |
| Unread channels and connected voice channels in the accent with a glow; category and member group headers in the accent between lines | Discord's | no token or ID for unread rows and headers; no text shadows or gradients |
| Home icon from ClearVision's site (`--home-icon`) | Discord's logo | it is Discord's logo too |
| Light, Dark and Onyx shading | Ash only | PhoeCord applies the dark sheet only (it does not read Phoenix's light or dark switch yet) |
| User settings on the picture (sidebar 0.3, content 0.4) | a solid dark colour (`#layer-trap-user-settings`), the sidebar at 0.3 on it | not known whether Phoenix still draws the app under its settings: with see-through settings the chat might show through |
| Saturation factor (`--saturation-factor`, Discord's accessibility setting) | not followed | colours are fixed |
| Strong and subtle texts, interactive texts and icons left to Discord's Dark | written in ClearVision's light text colours (`text-strong`, `text-subtle`, `interactive-*`, `icon-*`, `channels-default`) | a token left unset keeps the client's own colour, which in user settings drew titles and labels dark grey on the settings layer (live check, Stable 2.0.101989) |

## Stable 2.0.101989

2.0.101989 has no `SurfaceFill` containers and draws the Friends header without an ID of its own. Changed: the Friends header is shaded as `#friends-main > #el`, and the chat bar's ring no longer goes round the typing row's empty slot as well. The rules for `SurfaceFill`s and `#friends-header` are kept for older builds.

Not seen live. A test (`crates/phoecord-loader/src/theme/builtin_101989.rs`) holds the selectors to element paths recorded on this build (`theme/builtin_101989/element-paths.txt`). The recordings did not visit a DM's profile.

## Not checked live

Nothing of this theme is checked on a running client yet:

- that the picture shows on Stable 2.0.101652 through the see-through `background-base-*`, `app-frame-background` and `chat-background*` tokens (on 0.1.0.2208 it needed `[remap]` of two literal colours; on 2.0.x the window may still have a literal fill no token sets);
- that the client's image element loads the `https` link for `[background]` (it loads avatars and banners from `https` links; the loopback server is no longer in between);
- which surfaces `background-surface-*` and `modal-background` paint on 2.0.x (popouts, menus, modals at 0.6 and 0.4 show what is under them, as in ClearVision);
- that `#composer-area > div` is the chat bar's box (Midnight rounds it as such);
- the user settings' layer colour.

The element paths the selectors are held to are in `crates/phoecord-loader/src/theme/clearvision/element-paths.txt` (Stable 2.0.101652; the friends header and user settings from 2.0.101321).
