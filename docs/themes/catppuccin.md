# Catppuccin

Four built-in themes: Catppuccin Latte (light), Frappé, Macchiato and Mocha (`themes/catppuccin-*.toml`). A palette port of [Catppuccin for Discord](https://github.com/catppuccin/discord) (MIT, Copyright (c) 2022 Catppuccin; the notice is `LICENSES/MIT-catppuccin-discord.txt`).

## What it is

Phoenix has no DOM, so only the colours carry over. `[colors]` is the variables of upstream's compiled stylesheet (`catppuccin-<flavour>-blue.theme.css`) that Phoenix has a palette token for (about 150), values as the stylesheet computes them. Latte takes the stylesheet's light block, the other three its dark block.

The surfaces follow Phoenix's roles instead of upstream's CSS: the chat and the member list (`background-base-low`, `background-base-lower`) are Base, the server rail, channel list, title bar and chat header (`background-base-lowest`) are Mantle, `app-frame-background` is Crust. `panel-bg`, `tab-bar-background`, `channel-background-default` and `chat-input-background` are Mantle.

Pick Discord's Light theme (Settings > Appearance) for Latte and Dark for the others: a Nitro colour theme paints its own backgrounds over any palette.

## Accent

The default accent is Blue (upstream's own default). Upstream offers fourteen: rosewater, flamingo, pink, mauve, red, maroon, peach, yellow, green, teal, blue, sapphire, sky, lavender. To change it, edit the theme (Open in editor in the picker) and replace the blue (`#89b4fa` Mocha, `#8caaee` Frappé, `#8aadf4` Macchiato, `#1e66f5` Latte) in `background-brand`, `text-link`, `text-brand`, `control-primary-*`, `control-brand-foreground*`, `mention-*`, `message-highlight-*`, `scrollbar-*` and the other values that equal it with the flavour's other palette colour. The edit is yours: PhoeCord does not overwrite a theme file you changed.

## Different from upstream

In Mocha, Macchiato and Frappé the text and icons on blue buttons, green (connected) buttons and unread badges are Crust: Discord's own white is hard to read there (1.5 to 2.7:1). Latte keeps Discord's white, which its darker blue and red carry.

## Not covered

- Upstream's CSS beyond colours: the icon recolouring, the sidebar and detail tweaks, and the code-block highlighting.
- Values with no Phoenix token (`--brand-100` to `--brand-900` and the `-05a` to `-95a` steps, the `--primary-*` greys).
- Whether Phoenix reads each token the way Discord's web client does: not checked on a running client, so a panel may take another surface's colour.
