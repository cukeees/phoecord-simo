<p align="center">
  <img src="assets/logo.svg" alt="PhoeCord" width="88" height="88" />
</p>

<h1 align="center">PhoeCord</h1>

<p align="center">
  <strong>The first mod loader for Discord Phoenix, Discord's new native client written in Rust (GPUI).</strong><br />
  Vencord-style plugins for it, in Rust.
</p>

<p align="center">
  <a href="https://github.com/Nanda070/phoecord/releases/latest"><img src="https://img.shields.io/github/v/release/Nanda070/phoecord?style=flat-square&color=ff8a1f&label=release" alt="Latest release" /></a>
  <a href="https://github.com/Nanda070/phoecord/releases"><img src="https://img.shields.io/github/downloads/Nanda070/phoecord/total?style=flat-square&color=ff4d1a&label=downloads" alt="Total downloads" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-3da639?style=flat-square" alt="GPL-3.0" /></a>
  <a href="https://discord.gg/dV3pVd2aDY"><img src="https://img.shields.io/badge/discord-join-5865F2?style=flat-square&logo=discord&logoColor=white" alt="Discord server" /></a>
</p>

<p align="center">
  <a href="https://phoecord.dev/download"><b>⬇ Download PhoeCord</b></a> ·
  <a href="https://github.com/Nanda070/phoecord/releases/latest">Releases</a>
</p>

<p align="center">
  <a href="https://phoecord.dev">Website</a> ·
  <a href="https://phoecord.dev/plugins">Plugins</a> ·
  <a href="https://github.com/Nanda070/phoecord-portable">Portable</a> ·
  <a href="https://discord.gg/dV3pVd2aDY">Discord</a> ·
  <a href="docs/README.md">Docs</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

---

## Highlights

- **150+ plugins** with Vencord's names: MessageLogger (deleted messages stay under a red tint with the edit history), FakeNitro, PermissionsViewer, ImageZoom, PinDMs, SpotifyControls, QuestMaster and more.
- **Import from Vencord**: your plugin settings carry over 1:1 (`phoecord import-vencord`), Vencord themes convert with `phoecord theme import`.
- **Plugin list export/import**: the Plugins page and `phoecord plugins export <file>` / `phoecord plugins import <file>` save which plugins are on and their settings to a `phoecord-plugins.toml` and read one back (never tokens, proxy or paths; asks before applying).
- **Themes** that cover the whole Phoenix window (a theme can also style Discord's own panels with CSS rules, [`docs/element-rules.md`](docs/element-rules.md)), plus PhoeCord's own settings pages inside the client.
- **Network plugins through a local proxy** on Windows, Linux and macOS: they keep working after client updates. The on-screen layer (settings pages, themes, plugins that draw in the client) runs in Discord Phoenix on Windows, Linux (since 1.0.0) and macOS with Apple Silicon (since 1.2.0, fewer on-screen plugins).
- **Structural locators**: hooks are found from the client's own code, not from fixed addresses, so an update breaks at most the on-screen layer, never the client.
- **WASM plugins** (Rust or TypeScript) load without a restart; install third-party plugins without rebuilding anything.
- **Private**: a certificate made on your machine, limited to Discord's domains. No telemetry.
- **Signed updates**: installed copies update themselves and check every file before installing.

## How it works

Phoenix is a compiled Rust binary: there is no JavaScript to patch and no stable ABI between builds. So PhoeCord works in two layers, and an update can break at most the smaller one.

| | |
|:---|:---|
| 🌐 **Network** | A local proxy rewrites Discord's REST and Gateway traffic. Most plugins live here |
| 🎨 **UI** | A small in-process loader for themes, settings pages and on-screen plugins. If it misses after an update, only the UI turns off |

## Install

Download the installer for Windows, Linux or macOS from **[phoecord.dev/download](https://phoecord.dev/download)** or the [latest release](https://github.com/Nanda070/phoecord/releases/latest), run it, then open Discord with the **Discord Phoenix (PhoeCord)** shortcut. Installed copies update themselves. Which Discord builds work: [Requirements](https://phoecord.dev/wiki#requirements).

## Plugins

Plugin names match Vencord's. The full list with search: **[phoecord.dev/plugins](https://phoecord.dev/plugins)**; every Vencord plugin is mapped one by one in [`docs/PLUGINS.md`](docs/PLUGINS.md). Languages: English, Russian, Polish, Spanish and Turkish.

<details>
<summary>Some of the plugins that ship today (grouped)</summary>

- **Messages:** MessageLogger, ClearURLs, NormalizeMessageLinks, AnsiColors, TextReplace, PreviewMessage, SilentTyping, SilentMessageToggle, NoReplyMention, ReplyTimestamp, MessageClickActions, QuickReply, QuickMention, AddAttachments, CtrlEnterSend, ComposerSelect, NoMaskedUrlPaste, NoServerEmojis, TypingTweaks, NoTypingAnimation, ViewRaw, Translate, TimezoneDB, ShikiCodeblocks, StatusPresets, ExportMessages, PdfPreview (Windows)
- **Media and nitro:** FakeNitro, ImageZoom, ViewIcons, AlwaysAnimate, NoMosaic, BetterGifAltText, GifPaste, BetterUploadButton, VoiceMessages, VoiceDownload, PictureInPicture, GreetStickerPicker, StickerPaste, SuperReactionTweaks
- **Servers, DMs and users:** PinDMs, PermissionsViewer, ShowConnections, MemberCount, PlatformIndicators, RelationshipNotifier, ForceOwnerCrown, RoleColorEverywhere, BetterRoleDot, RadialStatus, ColorSighted, MentionAvatars, IrcColors, UserVoiceShow, WhoReacted, ServerListIndicators, MutedServersActivityBadge, AccountPanelServerProfile, ReadAllNotificationsButton, EditUsers, ActiveAccountNotifications
- **Voice and music:** CallTimer, VolumeBooster, VoiceChatDoubleClick, IgnoreCalls, StreamCodecSelector, SpotifyControls, SpotifyTweaks, SpotifyShareCommands, MusicRichPresence, DisableCallIdle, FakeDeafen, NotificationVolume (Windows, Linux), SecretRingToneEnabler (Windows, Linux), InstantScreenshare (Windows), SoundboardToVoice (Windows), VoiceChannelLog, VoiceRejoin, CustomSounds (Windows)
- **Privacy and cleanup:** NoTrack (on by default), GameActivityToggle, AnonymiseFileNames, NoBlockedMessages, NoPendingCount, NoF1, NoSystemBadge, AlwaysTrust, StreamerModeOnStream, NoMiddleClickPaste (Linux)
- **Client:** BetterSettings, BetterSessions, Experiments, ClientTheme, USRBG, Decor, QuestMaster, CharacterCounter (Windows), LoadingQuotes (Windows), AppIcon (Windows)
- **Themes:** Default, High Contrast, Light, Midnight, ClearVision, system24, Catppuccin (four flavours), Cyberpunk, Modern Glass and Modern Glass Light, which update themselves with PhoeCord (a theme you edited is kept); two of them can switch by the time of day or with Windows' light and dark

Everything except NoTrack is off until you turn it on.

</details>

## Community

Questions, themes, plugin ideas and release news: **[discord.gg/dV3pVd2aDY](https://discord.gg/dV3pVd2aDY)**. Bugs and feature requests go to [Issues](https://github.com/Nanda070/phoecord/issues); vulnerabilities and leaks privately, see [`SECURITY.md`](SECURITY.md).

## Build

```bash
git clone https://github.com/nanda070/phoecord && cd phoecord
cargo run                       # Rust 1.88+
bash scripts/check.sh           # all checks (Windows: powershell -File scripts/check.ps1)
```

Branches, commits and PRs: [`CONTRIBUTING.md`](CONTRIBUTING.md). Rules for people and AI agents: [`AGENTS.md`](docs/AGENTS.md). Where every file lives: [`docs/CODE_MAP.md`](docs/CODE_MAP.md). Porting a plugin into PhoeCord: [`docs/PORTING_PLUGINS.md`](docs/PORTING_PLUGINS.md). Writing your own WASM plugin (Rust or TypeScript): [`docs/plugins/`](docs/plugins/README.md).

## Contributors

<!-- contributors:start -->
<p>
  <a href="https://github.com/Nanda070" title="Nanda070"><img src="https://github.com/Nanda070.png?size=96" width="64" height="64" alt="Nanda070" /></a>
  <a href="https://github.com/Kennurken" title="Kennurken"><img src="https://github.com/Kennurken.png?size=96" width="64" height="64" alt="Kennurken" /></a>
  <a href="https://github.com/ctyzc" title="ctyzc"><img src="https://github.com/ctyzc.png?size=96" width="64" height="64" alt="ctyzc" /></a>
  <a href="https://github.com/meeeooooowwwwwww" title="meeeooooowwwwwww"><img src="https://github.com/meeeooooowwwwwww.png?size=96" width="64" height="64" alt="meeeooooowwwwwww" /></a>
  <a href="https://github.com/matveee" title="matveee"><img src="https://github.com/matveee.png?size=96" width="64" height="64" alt="matveee" /></a>
  <a href="https://github.com/buslan07" title="buslan07"><img src="https://github.com/buslan07.png?size=96" width="64" height="64" alt="buslan07" /></a>
  <a href="https://github.com/Jinjer07" title="Jinjer07"><img src="https://github.com/Jinjer07.png?size=96" width="64" height="64" alt="Jinjer07" /></a>
  <a href="https://github.com/mKonic" title="mKonic"><img src="https://github.com/mKonic.png?size=96" width="64" height="64" alt="mKonic" /></a>
  <a href="https://github.com/ibryew" title="ibryew"><img src="https://github.com/ibryew.png?size=96" width="64" height="64" alt="ibryew" /></a>
  <a href="https://github.com/Tymon3310" title="Tymon3310"><img src="https://github.com/Tymon3310.png?size=96" width="64" height="64" alt="Tymon3310" /></a>
  <a href="https://github.com/ElPistoleroDev" title="ElPistoleroDev"><img src="https://github.com/ElPistoleroDev.png?size=96" width="64" height="64" alt="ElPistoleroDev" /></a>
  <a href="https://github.com/claude" title="claude"><img src="https://github.com/claude.png?size=96" width="64" height="64" alt="claude" /></a>
  <a href="https://github.com/u0f" title="u0f"><img src="https://github.com/u0f.png?size=96" width="64" height="64" alt="u0f" /></a>
  <a href="https://github.com/KAVALDi" title="KAVALDi"><img src="https://github.com/KAVALDi.png?size=96" width="64" height="64" alt="KAVALDi" /></a>
  <a href="https://github.com/trincaxt" title="trincaxt"><img src="https://github.com/trincaxt.png?size=96" width="64" height="64" alt="trincaxt" /></a>
  <a href="https://github.com/ItsSKYT" title="ItsSKYT"><img src="https://github.com/ItsSKYT.png?size=96" width="64" height="64" alt="ItsSKYT" /></a>
  <a href="https://github.com/VitzS7" title="VitzS7"><img src="https://github.com/VitzS7.png?size=96" width="64" height="64" alt="VitzS7" /></a>
</p>
<!-- contributors:end -->

Everyone with a merged commit, from GitHub's contributors list ([graph](https://github.com/Nanda070/phoecord/graphs/contributors)); refreshed by itself: the [Contributors workflow](.github/workflows/contributors.yml) reruns `scripts/update_contributors.py` after each merge and once a day, and merges the change once CI is green. Want to join? See [`CONTRIBUTING.md`](CONTRIBUTING.md).

Also thanks to [mKonic](https://github.com/mKonic) for the Linux port (menus, settings, clipboard, frame scripts, MentionAvatars and more, #929-#947) and [VitzS7](https://github.com/VitzS7) for Linux 2.0.101652 menus and settings (#948, closed as a duplicate of work that landed the same day).

Thanks to [Vencord](https://github.com/Vendicated/Vencord) for the plugin ideas and to [Zed](https://github.com/zed-industries/zed) for open-sourcing GPUI. Not affiliated with Discord Inc., Vencord or Zed Industries.

---

<p align="center">
  <sub>© 2026 Cheterin Group · <a href="LICENSE">GPL-3.0</a> · <a href="SECURITY.md">report a leak privately</a></sub>
</p>
