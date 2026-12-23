// Wiki copy, English and Russian. Facts come from the repository docs (README, ARCHITECTURE, RUNBOOK,
// SECURITY, GOVERNANCE, docs/plugins/*, docs/phase-2). Update both languages when those change.
// Inline formatting: `code`, **bold**, [text](url).
import type { Lang } from "../i18n";
import type { Block } from "./richtext";
import { CANARY, MACOS, STABLE, STABLE_OLDER, list } from "./builds.ts";

export interface Section { id: string; title: string; blocks: Block[] }
export interface Group { title: string; sections: Section[] }

const REPO = "https://github.com/Nanda070/phoecord";
const DC = "https://discord.gg/dV3pVd2aDY";
const DOCS = REPO + "/blob/main/docs";

const cmdTable = (lang: Lang) => ({
  head: lang === "ru" ? ["Команда", "Что делает"] : ["Command", "What it does"],
  rows:
    lang === "ru"
      ? [
          ["`phoecord setup`", "Первая настройка: пишет конфиг, создаёт локальный CA, доверяет ему и запускает прокси при входе в систему"],
          ["`phoecord launch`", "Запускает прокси и Discord через него (сначала закройте Discord). `--channel stable|ptb|canary|phoenix`, `--release stable|canary` (Phoenix), `--build latest`, `--gate-only`, `--full`, `--transport proxy|in-process`, `--also-inject <DLL>`"],
          ["`phoecord run`", "Запускает только прокси (по умолчанию)"],
          ["`phoecord stop`", "Останавливает работающий прокси этой установки"],
          ["`phoecord autostart discord on|off`", "Windows: открывает Discord через PhoeCord при входе в систему вместо собственной записи автозапуска Discord (после `setup` включено по умолчанию; `setup --no-discord-autostart` это пропускает)"],
          ["`phoecord uninstall`", "Отменяет всё, что сделал `setup`: автозапуск, доверие к CA, созданные файлы (ваш конфиг остаётся)"],
          ["`phoecord trust` / `untrust`", "Добавляет локальный CA в хранилища сертификатов, которые использует Discord, или убирает его"],
          ["`phoecord plugins`", "Список плагинов и их состояние"],
          ["`phoecord plugins export|import <файл>`", "Сохраняет в файл, какие плагины включены и их настройки, или читает такой файл (перед применением спрашивает)"],
          ["`phoecord enable|disable|toggle <id>`", "Включает, выключает или переключает плагин"],
          ["`phoecord install <id|url>`", "Ставит плагин из каталога по id или из https-ссылки на .zip"],
          ["`phoecord update [id]`", "Обновляет плагины каталога, у которых есть новая версия"],
          ["`phoecord remove <id>`", "Удаляет установленный пакет плагина"],
          ["`phoecord catalog`", "Каталог плагинов сообщества и что из него установлено"],
          ["`phoecord import-vencord`", "Включает плагины PhoeCord, соответствующие включённым плагинам Vencord / Vesktop / Equicord, и копирует настройки с тем же именем и типом (`--path FILE`: свой settings.json)"],
          ["`phoecord theme import <css>`", "Превращает тему Vencord (CSS) в `theme.toml`; переносятся только цветовые переменные"],
          ["`phoecord theme elements on|dump|tree|off|reset`", "Для авторов тем: записывает ID элементов, которые рисует Discord Phoenix, чтобы писать правила элементов"],
          ["`phoecord log [-n N]`", "Последние удалённые и изменённые сообщения, сохранённые MessageLogger"],
          ["`phoecord selftest`", "Проверяет, что всё работает на настоящем Discord (без входа в аккаунт)"],
          ["`phoecord phoenix install`", "Ставит Discord Phoenix на ПК, где его нет, с ярлыками через PhoeCord (`--release stable|canary`)"],
          ["`phoecord sigs <exe>`", "Запускает структурные локаторы на exe клиента и показывает, какие цели они находят (только чтение)"],
          ["`phoecord check <exe>`", "Проверяет, какие сигнатуры сборки клиента находятся в её exe (только чтение)"],
          ["`phoecord signatures install|list`", "Обновляет файлы сигнатур, которые читает загрузчик (горячее исправление, Windows)"],
          ["`phoecord paths`", "Показывает, где лежат конфиг, CA и папка плагинов (логи в той же папке данных)"],
          ["`phoecord upgrade`", "Проверяет новый релиз сейчас и скачивает его (ставится при следующем запуске PhoeCord или ярлыка)"],
          ["`phoecord dev console|watch`", "Инструменты для авторов плагинов: живая консоль и горячая пересборка"],
          ["`--lang en|ru|pl|es`", "Язык интерфейса CLI (по умолчанию `language` из config.toml, затем язык ОС)"],
        ]
      : [
          ["`phoecord setup`", "First-time setup: writes the config, makes the local CA, trusts it and starts the proxy at login"],
          ["`phoecord launch`", "Runs the proxy and starts Discord through it (quit Discord first). `--channel stable|ptb|canary|phoenix`, `--release stable|canary` (Phoenix), `--build latest`, `--gate-only`, `--full`, `--transport proxy|in-process`, `--also-inject <DLL>`"],
          ["`phoecord run`", "Runs the proxy only (the default)"],
          ["`phoecord stop`", "Stops the running proxy of this install"],
          ["`phoecord autostart discord on|off`", "Windows: opens Discord through PhoeCord at sign-in instead of Discord's own start-up entry (on by default after `setup`; `setup --no-discord-autostart` skips it)"],
          ["`phoecord uninstall`", "Undoes everything `setup` did: autostart, CA trust, the files it created (your config stays)"],
          ["`phoecord trust` / `untrust`", "Adds or removes the local CA in the certificate stores Discord uses"],
          ["`phoecord plugins`", "Lists plugins and whether they are on"],
          ["`phoecord plugins export|import <file>`", "Writes which plugins are on and their settings to a file, or reads one back (asks before applying)"],
          ["`phoecord enable|disable|toggle <id>`", "Switches a plugin on, off or flips it"],
          ["`phoecord install <id|url>`", "Installs a plugin from the catalog by id, or from an https link to a .zip"],
          ["`phoecord update [id]`", "Updates catalog plugins that have a newer version"],
          ["`phoecord remove <id>`", "Removes an installed plugin package"],
          ["`phoecord catalog`", "Lists the community plugin catalog and what is installed"],
          ["`phoecord import-vencord`", "Switches on the PhoeCord plugins that match your enabled Vencord / Vesktop / Equicord plugins and copies the settings of the same name and type (`--path FILE` for a specific settings.json)"],
          ["`phoecord theme import <css>`", "Turns a Vencord CSS theme into a `theme.toml`; only its colour variables carry over"],
          ["`phoecord theme elements on|dump|tree|off|reset`", "For theme authors: records the element IDs Discord Phoenix draws, to write element rules with"],
          ["`phoecord log [-n N]`", "The newest deleted and edited messages kept by MessageLogger"],
          ["`phoecord selftest`", "Checks everything works against the real Discord (no login needed)"],
          ["`phoecord phoenix install`", "Installs Discord Phoenix on a PC that does not have it, with shortcuts through PhoeCord (`--release stable|canary`)"],
          ["`phoecord sigs <exe>`", "Runs the structural locators on a client exe and shows which targets they find (read-only)"],
          ["`phoecord check <exe>`", "Checks which signatures of a client build are found in its exe (read-only)"],
          ["`phoecord signatures install|list`", "Updates the signature files the loader reads (hot-fix, Windows)"],
          ["`phoecord paths`", "Prints where the config, the CA and the plugins folder are (the logs are in the same data folder)"],
          ["`phoecord upgrade`", "Checks for a new release now and downloads it (installed at the next start of PhoeCord or the shortcut)"],
          ["`phoecord dev console|watch`", "Tools for plugin authors: a live console and hot rebuild"],
          ["`--lang en|ru|pl|es`", "UI language of the CLI (default: `language` in config.toml, then the OS language)"],
        ],
});

export const WIKI: Record<Lang, Group[]> = {
  en: [
    {
      title: "Start here",
      sections: [
        {
          id: "overview",
          title: "What is PhoeCord",
          blocks: [
            { p: "PhoeCord adds plugins and themes to Discord's native desktop client (Project Phoenix, built with Rust and GPUI) and to the Discord you use today. It is free and open source under GPL-3.0-or-later, has no telemetry and needs no account." },
            { p: "Phoenix is a compiled program, so there is no JavaScript to patch and no stable binary interface between builds. Vencord's approach cannot work there. PhoeCord does the job in two layers, and a Discord update can break at most the smaller one:" },
            {
              table: {
                head: ["Layer", "What it is", "If an update breaks it"],
                rows: [
                  ["**Network**", "A local proxy rewrites Discord's REST and Gateway traffic. Most plugins live here", "Rarely breaks. Fixed in the proxy's codec, not in plugins"],
                  ["**UI**", "A small in-process loader: themes, settings pages, on-screen plugins, menu entries", "Only the UI turns off: Discord opens gate-only, without plugins, until a PhoeCord update supports the build"],
                  ["**Plugins**", "One Plugin API; built-in Rust plugins and sandboxed WASM packages from third parties", "Frozen at v1, so old plugins keep loading"],
                ],
              },
            },
            { p: "**What works today** (latest version and changes: [releases](" + REPO + "/releases); exact Discord builds: [Requirements](#requirements)):" },
            { ul: [
              "**Discord you use today (Electron):** 70+ plugins, fully or in their data part, on Windows, macOS and Linux.",
              "**Discord Phoenix on Windows:** everything: the network plugins, PhoeCord's pages in Discord's settings, themes, menu entries, chat bar buttons, toasts, plugin windows and the on-screen plugins. More than 150 plugins in all.",
              "**Discord Phoenix Stable on Linux (x86_64):** the same, through the proxy. Not there yet: the owner crown, streamer mode's automatic switch, CharacterCounter and a few parts listed in [issue #1112](" + REPO + "/issues/1112).",
              "**Discord Phoenix Stable on macOS (Apple Silicon):** the network plugins, the settings pages, themes, menu entries and the on-screen plugins ported so far.",
              "Third-party WASM plugins load without a restart, and installed copies update themselves.",
            ] },
          ],
        },
        {
          id: "quick-start",
          title: "Quick start",
          blocks: [
            { ol: [
              "Download the installer for your system from the [Download](/download) page.",
              "Run it. On Windows click **More info**, **Run anyway** if SmartScreen warns; on macOS allow it once, as in [Installing and updating](#install).",
              "Open PhoeCord, pick the Discord you use and press **Install PhoeCord**. Your system may ask you to confirm the local certificate.",
              "Start Discord through PhoeCord: with the **Discord Phoenix (PhoeCord)** shortcut or **Open Discord** in its window. Using Discord's early-access Phoenix (**Settings → Phoenix → Switch to Phoenix**)? Open it with that shortcut too.",
              "Turn plugins on: the PhoeCord window's **Plugins** tab, or PhoeCord's **Plugins** page in Discord Phoenix's settings. Only NoTrack is on by default.",
            ] },
            { p: "In a terminal the same thing is `phoecord setup` followed by `phoecord launch`. Close Discord completely before launching." },
            { note: "Client mods break Discord's Terms of Service. Your account could be limited or banned: use PhoeCord at your own risk." },
          ],
        },
        {
          id: "requirements",
          title: "Requirements",
          blocks: [
            {
              table: {
                head: ["System", "Supported", "Package"],
                rows: [
                  ["Windows", "Windows 10 and 11, x64", "`PhoeCord_<version>_x64-setup.exe`"],
                  ["macOS", "macOS 13 Ventura or later; Apple Silicon only (Intel Macs build from source since 0.10.1)", "`..._aarch64.dmg`"],
                  ["Linux", "x86_64", "`..._amd64.deb` (Debian, Ubuntu, Mint), `..._x86_64.rpm` (Fedora, openSUSE), or the CLI archive"],
                ],
              },
            },
            { ul: [
              "Discord Phoenix on Windows: Stable " + STABLE + " (the default, also the early-access one; " + list(STABLE_OLDER, "en") + " work too) and Canary " + list(CANARY, "en") + ". On Linux x86_64: Stable " + list([STABLE, ...STABLE_OLDER], "en") + ". On macOS (Apple Silicon): Stable " + list(MACOS, "en") + ". A newer build usually works at once; one where PhoeCord cannot find its hooks starts gate-only until an update. Development builds are not supported.",
              "The ordinary (Electron) Discord Stable, PTB and Canary: network plugins only.",
              "The UI layer (loader) runs in Phoenix on Windows and, since 1.0.0, on Linux (through the proxy); macOS (Apple Silicon) has had the network layer since 1.1.1 and the loader (settings page, themes and the plugins found on arm64) since 1.2.0.",
              "On Linux, NSS `certutil` must be installed for the certificate to be trusted in Chromium-style stores.",
            ] },
          ],
        },
      ],
    },
    {
      title: "Using PhoeCord",
      sections: [
        {
          id: "install",
          title: "Installing and updating",
          blocks: [
            { p: "**Which file:** Windows `PhoeCord_<version>_x64-setup.exe`; Apple Silicon `PhoeCord_<version>_aarch64.dmg`; Intel Mac: no installer since 0.10.1, see [Building from source](#build); Debian-family `PhoeCord_<version>_amd64.deb` (`sudo apt install ./<file>`); Fedora-family `PhoeCord_<version>_x86_64.rpm` (`sudo dnf install ./<file>`). The `phoecord-*` archives are the command-line tool (on Linux with `libphoecord_loader.so` beside it), no window." },
            { p: "**Linux, step by step.** Install the `.deb` or `.rpm`, open **PhoeCord** from the app menu and press **Install PhoeCord**, then start Discord with the **Discord Phoenix (PhoeCord)** entry it makes. With no Phoenix on the PC the **Install** tab's **Install Discord Phoenix** (or `phoecord phoenix install`) downloads it; Discord's own early access puts it in `~/.config/discord/phoenix-<version>/`. Phoenix needs `libxkbcommon-x11` (Debian and Ubuntu: `libxkbcommon-x11-0`), and the certificate needs NSS `certutil`. If nothing of PhoeCord shows, read `loader.log` in `~/.local/share/phoecord/`." },
            { p: "**macOS, step by step** (Apple Silicon, macOS 13 or later). PhoeCord is signed ad hoc, with no Apple developer certificate, so macOS asks you to allow it once." },
            { ol: [
              "Open `PhoeCord_<version>_aarch64.dmg` and drag **PhoeCord** into **Applications**.",
              "Open **PhoeCord** from Applications. macOS says it cannot verify the app. Press **Done** (not Move to Bin).",
              "Open **System Settings**, **Privacy & Security**, scroll down to the line about PhoeCord and press **Open Anyway**. Enter your password or use Touch ID, then press **Open Anyway** once more. You do this only the first time. On macOS 13 and 14 you can also right-click the app, choose **Open**, then **Open** again.",
              "Press **Install PhoeCord**. macOS asks for your password to trust PhoeCord's local certificate. This is expected: the certificate stays on your Mac.",
              "If the Install tab shows no Discord Phoenix, macOS is hiding Discord's folder from PhoeCord. Press the button that opens **Privacy & Security, Full Disk Access**, switch **PhoeCord** on, then press **Check** again. If macOS asks to quit and reopen PhoeCord, allow it.",
              "Start Discord with the launcher PhoeCord adds to your user **Applications** folder (`~/Applications/Discord <channel> (PhoeCord).app`). You can find it in Launchpad or Spotlight. Close Discord completely first. Discord opened from the Dock or Finder does not go through PhoeCord.",
            ] },
            { p: "Still \"damaged\" or blocked? Run `xattr -dr com.apple.quarantine /Applications/PhoeCord.app` in Terminal and open the app again." },
            { p: "**Check before you run.** Releases have no publisher certificate. Compare the file with `SHA256SUMS` from the same release:" },
            { code: "# Windows\nGet-FileHash .\\<file> -Algorithm SHA256\n# macOS\nshasum -a 256 <file>\n# Linux\nsha256sum -c SHA256SUMS --ignore-missing" },
            { p: "`SHA256SUMS` itself is signed with PhoeCord's minisign release key: `minisign -Vm SHA256SUMS -p update-key-2.pub` must print \"Signature and comment signature verified\". The key is in [`crates/phoecord-installer/`](" + REPO + "/tree/main/crates/phoecord-installer) (`update-key.pub` for 0.10.4 and older)." },
            { p: "**Automatic updates.** At most once an hour an installed PhoeCord checks GitHub for a newer published release (no drafts, no prereleases), in the background of the window and of the proxy and a few seconds after Discord has started through the shortcut. It downloads the installer, `SHA256SUMS` and `SHA256SUMS.minisig` and verifies them. It installs the update when you start Discord with the **Discord Phoenix (PhoeCord)** shortcut while no Discord is open (on Windows a small \"Updating PhoeCord\" window shows while the setup runs, then Discord opens on the new version), or when the PhoeCord window or the background proxy starts, or in the background once Discord is closed. Never mid-session. In Discord a toast says \"PhoeCord <version> is ready\" within seconds of the download and how to get it (restart Discord, Ctrl+R on Windows: it installs before the client starts), and after an update another one links to \"What's new\". On Linux the window asks for your password." },
            { ul: [
              "Turn it off: Settings in the window, or `[update] auto = false` in `config.toml`.",
              "Check now: `phoecord upgrade`. State is in `updates/state.json` in the data folder.",
              "Since 1.4.0 a big download (the installer, PhoeCord Portable's files, saved attachments) fails only when no data arrives for 30 seconds, after one retry that continues from the bytes already received. Installers left in `updates/` by earlier updates are deleted at the next start.",
              "Update by hand: install the new file over the old one. Settings, the CA and plugins stay in the data folder.",
              "CLI archives and source builds are never updated automatically.",
            ] },
          ],
        },
        {
          id: "launch",
          title: "Starting Discord",
          blocks: [
            { p: "Always start Discord through PhoeCord, so it goes through the proxy or gets the loader." },
            { code: "phoecord launch                      # one client installed\nphoecord launch --channel canary     # stable | ptb | canary | phoenix\nphoecord launch --channel phoenix --release canary --build latest   # Phoenix: stable (default) | canary\nphoecord phoenix install             # no Phoenix yet\nphoecord launch --channel phoenix --transport proxy" },
            { ul: [
              "With several clients installed and no `--channel`, `launch` lists them and stops: it never picks silently.",
              "`phoecord setup --channel canary` adds a Start-menu shortcut \"Discord Canary (PhoeCord)\"; `uninstall` removes it.",
              "If the proxy already runs (autostart), `launch` just starts the client with the proxy flag.",
              "macOS needs 13 (Ventura) or later: the client is started with `open -n -a`.",
            ] },
            { p: "**Phoenix transports.** On Desktop Phoenix `launch` prints one line saying which transport it picked and why: `in-process, no proxy` or `through the PhoeCord proxy`. On the 2.0.x builds it is the proxy. Force a mode with `--transport proxy` or `--transport in-process` (or `[phoenix] transport` in `config.toml`). A build marked failed stays on the proxy until a PhoeCord update; deleting `phoenix-check.json` from the data folder makes the next launch check again." },
            { p: "**Other mods.** On Phoenix another mod's DLL can load next to PhoeCord's loader: `--also-inject <DLL>` (repeatable) or `[phoenix] also_inject` in `config.toml`. A missing file stops the launch." },
            { p: "**Getting Phoenix.** First try Discord's early access: **Settings → Phoenix → Switch to Phoenix**; Discord restarts into Phoenix. Then open it with the **Discord Phoenix (PhoeCord)** shortcut: PhoeCord loads only when it starts Phoenix itself, Discord's own shortcut starts Phoenix without it. After Discord updates Phoenix the shortcut just starts the new one; a build PhoeCord does not support yet starts gate-only, without plugins. No Phoenix page in your settings? The **Install** tab shows **Install Discord Phoenix**; or run `phoecord phoenix install [--release stable|canary]`. A Phoenix PhoeCord installs opens past its \"This app isn't available for your account\" screen when started through PhoeCord, and restarting Discord (Ctrl+R on Windows) goes through PhoeCord too." },
            { p: "**Phoenix: Stable or Canary.** PhoeCord supports both (the exact builds are in [Requirements](#requirements)); a newer build usually works at once (gate-only when PhoeCord cannot find its hooks in it), and Development is not supported. The **Install** tab's **Discord build** card chooses the release (Stable by default), shows the build **Open Discord** starts and updates to the newest one in a click. Nothing replaces your installed Discord: new builds are kept beside it." },
            { p: "**Updates.** Discord updates its early-access Phoenix itself. For a Phoenix PhoeCord installed (Windows), each start looks for a newer build of the release and downloads it in the background, checked by Discord's SHA-256. It is used once it passes PhoeCord's check; until then you stay on the previous one, and with none that passes, the newest opens gate-only. From a terminal: `phoecord launch --channel phoenix --release <stable|canary> --build <latest|version|installed>`." },
            { p: "**Gate-only.** Phoenix with no plugins, no proxy and no PhoeCord hook (a Phoenix PhoeCord installed keeps only its access-screen bypass). It is chosen by itself on a build where PhoeCord cannot find its hooks (for example a newer Canary). Force it with `--gate-only`, try every hook with `--full`, or set **Gate-only start** in the app's Settings (`[phoenix] gate_only`)." },
          ],
        },
        {
          id: "bypass",
          title: "Blocked networks (experimental)",
          blocks: [
            { p: "On some networks Discord is blocked. PhoeCord 1.5.0 and later can look for a way through by itself. This is an **experimental** feature: it may not work on your network, and it can stop working when the network changes. It is off until you switch it on." },
            { p: "**What it does.** PhoeCord checks sign-in, chat, and pictures and files, each on its own. If they answer, it changes nothing. If not, it tries one method after another, remembers what worked on this network and starts with it next time. Voice is checked when you join a call; the methods without a driver help voice only in Discord Phoenix on Windows. Only Discord's traffic is meant to be changed: other sites, games and Windows' own network settings stay as they are, and your traffic does not go through anybody else's servers. If the network gives false addresses for Discord, PhoeCord asks a public DNS service (Cloudflare, Google or AdGuard) for the right ones." },
            { p: "**How to switch it on:**" },
            { ol: [
              "Open the PhoeCord window and go to the **Bypass** tab.",
              "Turn on **Get through to Discord when it is blocked**. Leave **How far to go** on **Without a driver** for now.",
              "Close Discord completely, also in the tray, and open it from the PhoeCord window.",
              "Keep the **Bypass** tab open: it shows what PhoeCord is trying and what works. The first search can take a few minutes.",
              "Join a voice channel once. If nobody hears you or it keeps connecting, stay for a minute, leave and join again: PhoeCord tries another method for voice after a failed attempt.",
            ] },
            { p: "**Flow (Windows only).** When the methods without a driver are not enough, press **Download Flow** on the same tab and then **Download and install**. Windows asks for administrator rights once, and **How far to go** changes to **All the way, with Flow**. This adds a service that PhoeCord starts only when it is needed, and WinDivert, a driver that can change network packets. An antivirus may object to WinDivert; if it blocks a file, PhoeCord goes on without Flow. And a game's anti-cheat may not accept it; PhoeCord can pause Flow while Valorant or FACEIT runs." },
            {
              table: {
                head: ["Status", "What it means"],
                rows: [
                  ["Off", "Nothing runs and nothing is checked"],
                  ["PhoeCord is not running", "Open Discord from the PhoeCord window. Right after you switch the bypass on, Discord has to be restarted once"],
                  ["Starting", "PhoeCord is reading the new settings"],
                  ["Looking for what works", "It is trying the methods one after another"],
                  ["Discord answers", "Sign-in and chat work. The lines below it show each part and the method in use; \"direct connection\" means nothing had to be changed"],
                  ["Nothing worked on this network", "Every allowed method failed. PhoeCord tries again by itself, less and less often"],
                  ["No internet, or Discord is down", "This does not look like a block. PhoeCord waits and checks again"],
                  ["Another bypass tool is running", "zapret, GoodbyeDPI or something similar is on. PhoeCord leaves it alone and does not start Flow"],
                  ["Paused for a game", "Flow is stopped until you close the game"],
                  ["Not used: you have a proxy of your own", "Discord goes through the proxy (`upstream`) from Settings, so PhoeCord does not look for a way itself"],
                ],
              },
            },
            { p: "**When nothing works:**" },
            { ul: [
              "Press **Pick again**: PhoeCord forgets this network's method and looks from the start.",
              "On Windows, download Flow, if you have not yet.",
              "Close other bypass tools and VPNs and press **Pick again**, or keep the one that works for you and switch PhoeCord's bypass off.",
              "Try another network, for example your phone's hotspot. If you have a proxy, set it in **Settings**.",
              "Discord hangs before its window opens? That is its updater, which the methods without a driver do not cover.",
              "Tell us in [Discord](" + DC + ") and attach `bypass-status.json` from PhoeCord's data folder (Windows: `%LOCALAPPDATA%\\PhoeCord`). It lists what was tried and how it ended, without addresses or network names.",
            ] },
            { p: "**How to remove it.** Turn the switch off: PhoeCord stops checking and changing anything. If you installed Flow, press **Remove** on the Flow card: the service, the driver and the `PhoeCord Flow` folder in Program Files are deleted. Uninstalling PhoeCord removes them too." },
            { p: "Flow is built on [Flowseal's zapret-discord-youtube](https://github.com/Flowseal/zapret-discord-youtube)." },
          ],
        },
        {
          id: "plugins-use",
          title: "Using plugins",
          blocks: [
            { p: "Plugin names match Vencord's; ids are the `snake_case` form (`MessageLogger` is `message_logger`). Only `no_track` is on by default, as in Vencord." },
            { code: "phoecord plugins                # list with on/off\nphoecord enable message_logger\nphoecord disable fake_nitro\nphoecord toggle fake_nitro" },
            { ul: [
              "A **Gateway plugin** takes effect when Discord reconnects: restart Discord (Ctrl+R on Windows).",
              "Plugin settings live in `config.toml` (section `[plugins.<id>]`) and, on Phoenix, on PhoeCord's **Plugins** page in Discord's settings; the file is reloaded on change, and a mistake is reported as `config not reloaded` in the log.",
              "Many plugins answer in chat to a `/phoecord ...` command with a local message only you see.",
              "A plugin's entry in a message's right-click menu is drawn only where it fits (Silent Delete on your own messages, image entries on messages with an image, and so on). Plugin buttons in the chat bar and under Home in the server list are icons; hover one for its name.",
              "Browse everything, with status and layer, on the [Plugins](/plugins) page.",
            ] },
            {
              table: {
                head: ["Status", "Meaning"],
                rows: [
                  ["Ready", "Works today"],
                  ["Partial", "Works in part; the page says what is missing"],
                  ["Planned", "Not built yet"],
                  ["Built in", "PhoeCord replaces it with its own feature (for example crash recovery)"],
                  ["Not applicable", "Does not exist on a native client (DevTools, CSS fixes, web-only features)"],
                ],
              },
            },
          ],
        },
        {
          id: "settings-pages",
          title: "Settings pages in Discord",
          blocks: [
            { p: "On Phoenix, PhoeCord has its own section at the end of Discord's settings sidebar: **PhoeCord**, **Plugins**, **Themes** and **Backup & Restore**, plus a page for Experiments, BetterSessions, ImplicitRelationships and QuestMaster while the plugin is on." },
            { p: "**Plugins** has Vencord's filters (**Show All**, **Show Favorites**, **Show Enabled**, **Show New** and more), **Filter by Tags** and **Manage plugin UI elements**, a switch for each button plugins put over the chat box. A plugin that has a part switched off on your Discord build says so on its card." },
            { p: "A plugin's window closes with its X, Escape or a click outside. A plugin read at start shows a **Restart required!** card when you switch it." },
          ],
        },
        {
          id: "plugin-notes",
          title: "Notes on some plugins",
          blocks: [
            { p: "What some on-screen plugins do and where their settings are. The full list is on the [Plugins](/plugins) page. A plugin read at start needs a restart of Discord after you switch it: press **Restart Discord** on PhoeCord's page in Discord's settings, or Ctrl+R on Windows." },
            {
              table: {
                head: ["Plugin", "What it does"],
                rows: [
                  ["MessageLogger", "Looks like Vencord's. A deleted message stays in place under a dim red tint (setting `deleteStyle`: `overlay`, the default, `text` for red text, or `off` to keep none). Your own deleted messages stay too. Edit history (`editHistory`) is behind a 'History' link by default (`link`), or shown small under the message (`below`), or not kept (`off`); Vencord's look above the text (`above`) can only be set in `config.toml`, and on current Discord builds many messages still show it below; `collapseDeleted` folds deleted messages. Kept messages never ping you."],
                  ["PinDMs", "All its menu lines are in one **Pin DMs ›** submenu of a DM's menu (up to 15 categories, plus New category and Edit categories). A collapsed category leaves no gap, and opening it shows its DMs at once."],
                  ["QuestMaster", "Has its own window: a button in the title bar, a page in PhoeCord's settings, or `/phoecord quests open`. Pick quests, set how many run at once (games up to 4, videos up to 8), press START. Quests it cannot do are skipped."],
                  ["SpotifyControls", "A player above the voice panel: cover, title and artists, five buttons (shuffle, previous, play or pause, next, repeat) and the progress bar. It covers nothing and follows the sidebar's width."],
                  ["ReadAllNotificationsButton", "One click marks every unread server channel, thread, DM and group DM as read, and the badges clear at once."],
                  ["CallTimer", "Shows how long you have been in a call, on the \"Voice Connected\" line. Works with several accounts signed in."],
                  ["RadialStatus", "A status ring around avatars instead of the dot (only avatars that show a status get one)."],
                  ["ColorSighted", "Every status mark is drawn round with its own colour, as in Vencord. Needs a restart."],
                  ["RoleColorEverywhere", "Role colours in more places; with `colorChatMessages` on, a message's text takes its author's role colour."],
                  ["BetterRoleDot", "A row of role colour dots under a profile's roles; a click copies the colour."],
                  ["ComposerSelect", "In the message box Ctrl+Shift+Up/Down selects by paragraph, Ctrl+Up/Down moves the caret by paragraph. Windows, needs a restart."],
                  ["BetterSettings", "Settings open and close without the fade (`disableFade`, on). `organizeMenu` (Windows, off by default) groups the settings gear's right-click menu into submenus. Needs a restart."],
                  ["ShowMeYourName", "Shows the username next to the nickname; it stays when you open a profile or scroll history."],
                  ["NotificationVolume", "Own volumes for message sounds (`notificationVolume`), call tones (`callVolume`) and the other Discord sounds (`otherVolume`), 0 to 100 percent, each 100 by default. Voices and soundboard sounds keep their level. Off by default; Windows and Linux; restart Discord after switching it on."],
                  ["SecretRingToneEnabler", "Incoming calls ring with one of Discord's two rare ringtones; `onlySnow` (off by default) keeps only Snow Halation. The Halloween and winter tones stay. Off by default; Windows and Linux; restart Discord."],
                  ["LoadingQuotes", "Your own quotes in place of Discord's tips on the connecting screen: write them in `additionalQuotes`, separated by `|`. `enableDiscordPresetQuotes` keeps Discord's tips among them. Off by default; Windows; restart Discord."],
                  ["AppIcon", "Phoenix's icon on the taskbar and in the Start menu in one of ten colours, a colour of your own, or your own picture. Off by default; Windows; needs a restart of Discord. Switched off, the usual icon comes back."],
                  ["InstantScreenshare", "Ctrl+Alt+Shift+G shares your screen in voice, without the picker; the same keys stop it. `source` picks what is shared: the main screen, a screen by number, the window in front, a window by its title or a camera (`sourceName`). `hotkey` changes the keys, `startOnJoin` (off by default) starts on joining a voice channel. Off by default; Windows; no restart. Does not work while Discord is minimized."],
                  ["SoundboardToVoice", "A click on a soundboard sound plays it through your microphone. `volume` (100, from 0 to 200 percent), `hearSounds` (on). Nothing is sent while you are muted. Off by default; Windows; restart Discord. Sounds Discord shows as locked do not work."],
                  ["Translate", "Translates a message from its menu or from the button on hover; on Windows the button sits in Discord's own message toolbar. The translation is a card under the message; `replaceText` (off by default) puts it in place of the text, for you only. `quickTranslate` (on; restart Discord) is the button. Off by default; the text you translate is sent to Google."],
                  ["StickerPaste", "A picked sticker is not sent at once: it goes out with your next message in that channel, up to three at a time. Off by default."],
                  ["ShowAllMessageButtons", "The bar over a message shows every button without holding Shift. It has no card: put `enabled = true` under `[plugins.show_all_message_buttons]` in `config.toml` and restart Discord. Windows."],
                  ["TimezoneDB", "A person's local time after their name in messages and as \"Local time\" in their right-click menu (Windows and Linux). `showInMessages`, `use24Hour` and `lookUp` are all on by default. With `lookUp` on, the Discord user ids of message authors, and of people whose local time you ask for, are sent to `timezonedb.catvibers.me`; turn it off to use only your own list (`/phoecord timezone`). Off by default."],
                  ["FakeDeafen", "Others see you muted and deafened while you still hear. On Windows your own row in the voice channel shows it, and its right-click menu has a switch. `fakeMute`, `fakeDeafen` and `showButton` (the chat bar button) are on by default."],
                  ["GameActivityToggle", "Hides the game you play from your status. `showButton` (on by default) shows its button in the account panel."],
                ],
              },
            },
          ],
        },
        {
          id: "vencord-migration",
          title: "Coming from Vencord",
          blocks: [
            { ul: [
              "The \"Import from Vencord\" button on the PhoeCord app's Plugins tab does the same in one click. `phoecord import-vencord` reads your Vencord, Vesktop or Equicord `settings.json` (found automatically, or `--path FILE`) and switches on the matching PhoeCord plugins and copies their settings of the same name and type. It tells you how many it enabled and how many have no counterpart.",
              "`phoecord theme import <theme.css>` converts the colour variables of a Vencord CSS theme into a `theme.toml`, and lists what does not carry over.",
              "Vencord plugins that need DOM or CSS (DevTools helpers, CSS fixes) do not exist on a native client and are marked Not applicable.",
              "Visual plugins and Vencord's panels are in scope for Phoenix: most are built, the rest come in 1.x releases.",
            ] },
          ],
        },
        {
          id: "commands",
          title: "Command reference",
          blocks: [
            { p: "Run `phoecord --help` for the full list in your language. The main commands:" },
            { table: cmdTable("en") },
          ],
        },
        {
          id: "config",
          title: "Configuration",
          blocks: [
            { p: "`phoecord paths` prints where the config, the CA and the plugins are; the logs are in the same data folder. The main file is `config.toml` in PhoeCord's data folder." },
            { code: "# config.toml (excerpt)\nlanguage = \"en\"                  # en | ru | pl | es | tr\nlisten   = \"127.0.0.1:18463\"     # the local proxy\nupstream = \"socks5://127.0.0.1:1080\"   # optional: send PhoeCord's own connections through a VPN or proxy\n\n[update]\nauto = true                      # false = never install updates by itself\n\n[phoenix]\ntransport   = \"auto\"             # auto | proxy | in-process\nfull_ready  = true               # ask the gateway for a full READY on Phoenix\nalso_inject = []                 # other mods' DLLs to load next to the loader\nrelease     = \"stable\"           # stable | canary: which Phoenix PhoeCord starts and updates\n# build     = \"2.0.101652\"       # stay on one build: latest | installed | a version\ngate_only   = \"auto\"             # auto | on | off: start without plugins on a build PhoeCord does not know\naccess_gate = true               # false = leave Discord's own access screen as it is\nno_expiry   = false              # true = keep using a build after Discord's \"Build expired\"\nshare_data  = false              # true = builds kept beside the installed one use its data\n\n[plugins.music_rich_presence]\nfetch_hosts = [\"my-listenbrainz.example\"]" },
            { ul: [
              "The proxy listens on `127.0.0.1` only and refuses everything else.",
              "`upstream` accepts `socks5://host:port` or `http://host:port`. Credentials in the address are not supported, and the update check does not use it.",
              "`fetch_hosts` lets you add exact host names to a plugin's allowed outside hosts; a plugin cannot write it.",
              "A table left in `config.toml` for a removed plugin is ignored.",
            ] },
          ],
        },
        {
          id: "themes",
          title: "Themes",
          blocks: [
            { p: "A theme is a small TOML file with a name and a palette. The loader reads it and paints the client; while you edit the file, the client follows within two seconds." },
            { code: "name = \"Midnight\"\n\n[colors]\nbackground-base-lowest = \"#101014\"\nbackground-base-lower = \"rgb(20, 20, 26)\"\ntext-default = \"hsl(0, 0%, 93%)\"\ntext-muted = \"#9a9aa6cc\"     # with alpha\nbackground-brand = \"#8c9eff\"" },
            { ul: [
              "Keys are Phoenix's own palette token names (749 of them, for example `background-base-lower`, `text-default`); a key that is not one is skipped and reported.",
              "Colours: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`/`rgba()`, `hsl()`/`hsla()`, and `oklch()`, `color-mix()` and `transparent`.",
              "A bad entry is skipped and reported; the rest of the theme loads.",
              "Built-in themes: `default`, `light`, `high-contrast` (every text colour at least 7:1), `clearvision` (ClearVision by the ClearVision Team, Apache-2.0: its blue accent and its background picture, loaded from an `https` link), `system24` (system24 by refact0r, MIT: its palette and square, thin-bordered panels), the four Catppuccin flavours `catppuccin-latte`, `-frappe`, `-macchiato` and `-mocha` (since 1.3.9), `midnight` (Midnight by refact0r, MIT: its palette and, since 1.2.0, its layout as element rules: rounded islands, the small user panel, window control dots; use it with Discord's Appearance on Dark) and `cyberpunk` (since 1.4.1, PhoeCord's own: neon red lines, cyan text, yellow highlights, the Rajdhani font), and `modern-glass` with `modern-glass-light` (since 1.4.4, PhoeCord's own, inspired by Alexis Modern by AlexisJonsson and its Revamped version by hxntxihero, no code copied: a flat base, the chat in a rounded card, a pill message box, a floating panel at the bottom left; the server list stays vertical and there is no blur; use the light one with Discord's Appearance on Light). Since 1.0.5 High Contrast (black) and Light (white) cover the whole window.",
              "Shipped themes update themselves: when a new PhoeCord ships a newer version of one and you have not edited the file, it is replaced on the next start. A theme you edited is left as it is (to get the new one, delete your copy or copy your changes into a new theme).",
              "Tokens every built-in sets include `background-base-low`, `background-base-lower`, `background-base-lowest`, `background-surface-high`, `text-default`, `text-muted`, `text-link`, `background-brand`, `status-online`, `status-warning` and `status-danger`, and the chat input, hover and selected row and panel tokens.",
              "A theme can also style Discord's own panels with CSS rules in an `[elements]` table (selectors by element ID, borders, radii, gaps, hidden parts, fonts): [element-rules.md](" + DOCS + "/element-rules.md).",
            ] },
            { note: "On Phoenix editing `theme.toml` or picking a theme on PhoeCord's Themes page applies it without a restart." },
            { note: "ClientTheme (a plugin, off by default) recolours the client's grey from one colour. With its default colour it also repaints Discord's own Nitro colour theme grey: turn ClientTheme off if you use a Nitro colour theme." },
          ],
        },
      ],
    },
    {
      title: "Under the hood",
      sections: [
        {
          id: "how-it-works",
          title: "How it works",
          blocks: [
            { p: "**Network layer.** `phoecord launch` starts a local proxy on `127.0.0.1` and starts Discord pointed at it (`--proxy-server`). Discord's API and Gateway connections are terminated by the proxy with a certificate from PhoeCord's local CA, handed to the plugin chain as typed events, and re-encoded. Everything else (CDN, media, voice, other sites) goes through a plain tunnel." },
            { p: "**Plugin chain.** Each plugin subscribes to events (REST requests and responses, Gateway dispatches, outgoing frames, timers, message-menu clicks) and answers with a verdict: `Pass`, `Changed`, `Drop` or `Reply` (a local answer). Plugins can also call back into Discord as your client does (`Host::rest`) with a session header kept in memory only." },
            { p: "**UI layer.** On Windows `phoecord launch` starts Phoenix and injects the loader (`version.dll` from PhoeCord's `loader` folder), which hooks Phoenix's own functions. On the 2.0.x builds every target is found structurally from the client's own code, with no signature table. The network stays with the proxy: the loader can also run the whole chain **in-process**, but the 2.0.x builds stream Discord's answers, which it does not read, so they start through the proxy. On a build where PhoeCord cannot find its hooks, Phoenix starts gate-only, without plugins, until a PhoeCord update supports it. On Linux the loader is a shared object (`libphoecord_loader.so`) started with `LD_PRELOAD`; it hooks the UI there, and the network stays with the proxy. On macOS (Apple Silicon) `phoecord launch` starts a re-signed copy of Phoenix with `libphoecord_loader.dylib`; the network stays with the proxy there too." },
            { p: "**Plugins as code.** Built-in plugins are Rust crates (`phoecord-plugins`); third-party plugins are WASM components against `wit/phoecord.wit`, run with wasmtime in a sandbox, and are loaded, reloaded and unloaded without a restart. A broken new version leaves the old one running." },
            { p: "**Crates.** `phoecord-core` (config, API types), `phoecord-proxy` (TLS, codecs), `phoecord-transport`, `phoecord-plugins` (built-ins), `phoecord-plugin-runtime` (WASM), `phoecord-plugin-sdk` (+ macros), `phoecord-loader` (the in-process part), `phoecord-sigs` (the locators), `phoecord-installer` and `-installer-gui`, `phoecord-catalog`, `phoecord-i18n`, `phoecord-cli`. Where every file lives: [CODE_MAP.md](" + DOCS + "/CODE_MAP.md); the design: [ARCHITECTURE.md](" + DOCS + "/ARCHITECTURE.md)." },
          ],
        },
        {
          id: "security",
          title: "Security model",
          blocks: [
            {
              table: {
                head: ["", ""],
                rows: [
                  ["**Local CA**", "Created on your computer on first run; unique to each install; never sent anywhere; 10-year life; limited by an X.509 name constraint to `discord.com`, `discordapp.com`, `discord.gg` and subdomains. `ca.key` is readable by its owner only"],
                  ["**Proxy**", "Accepts `127.0.0.1` only. Decrypts only Discord's API and Gateway"],
                  ["**Your session**", "The `Authorization` header is held in memory only, never written, never given to plugins; dropped after 30 minutes idle or on a 401. Calls go only to the Discord API host your client uses"],
                  ["**IPC pipe**", "The Windows named pipe `\\\\.\\pipe\\phoecord-<SID>` accepts only your user, only from this computer; through it the loader reads and sets `[loader]` keys, clicks plugins' menu entries and windows, and reads what plugins show on screen (profiles, member counts, MessageLogger's marks). It cannot read your token. Details: [SECURITY.md](" + REPO + "/blob/main/SECURITY.md)"],
                  ["**WASM plugins**", "No files, no network, no process; only the `rights` in `plugin.toml` (none by default); 50 ms soft / 1 s hard time limit per event and 32 MiB of memory"],
                  ["**Updates**", "Only published releases, only when `SHA256SUMS` is signed with PhoeCord's offline minisign key for that exact version and the installer's SHA-256 matches. CI never sees the key"],
                  ["**Telemetry**", "None"],
                ],
              },
            },
            { p: "Remove the CA with `phoecord untrust`, then delete the data folder. A leaked `ca.key` only ever endangered Discord's domains. More: [SECURITY.md](" + REPO + "/blob/main/SECURITY.md) (it includes the security audit)." },
            { note: "Found a vulnerability or a leak? Report it privately by DM to `nandak070` on Discord, never in a public issue." },
          ],
        },
        {
          id: "data",
          title: "Files PhoeCord creates",
          blocks: [
            { p: "Run `phoecord paths` for the exact folders on your system. In the data folder:" },
            {
              table: {
                head: ["File", "What it is"],
                rows: [
                  ["`config.toml`", "Your settings. Kept by uninstall"],
                  ["`ca.pem`, `ca.key`", "The local certificate authority and its key (owner-only)"],
                  ["`plugins/<id>/`", "Installed third-party plugin packages. Kept by uninstall"],
                  ["`install.log`", "Every step `setup` made, so `uninstall` can undo it; keeps failed steps until they succeed"],
                  ["`phoecord.log`, `launch.log`, `loader.log`", "What the proxy, the launcher and the loader did (on Windows `loader.log` is in `%LOCALAPPDATA%\\PhoeCord`)"],
                  ["`themes/`", "Theme files; PhoeCord adds and updates its built-in ones here"],
                  ["`updates/state.json`", "Update check state (`last_check`, `pending`, `applied`, `error`)"],
                  ["`phoenix-check.json`", "Cached result of PhoeCord's check of a Phoenix build"],
                  ["`signatures/`", "Optional newer signature tables that replace the compiled-in ones"],
                  ["`dev-token`", "Token for `phoecord dev console`, new at every proxy start"],
                ],
              },
            },
            { p: "`phoecord uninstall` also removes what a running PhoeCord left in the data folder (the dev token, its logs, update state with any downloaded installer, Discord builds waiting to be installed, on macOS its copy of Discord, the onboarding marker). `config.toml`, themes and plugin packages stay." },
          ],
        },
      ],
    },
    {
      title: "Troubleshooting",
      sections: [
        {
          id: "troubleshooting",
          title: "Troubleshooting",
          blocks: [
            { p: "**The first two minutes:**" },
            { code: "phoecord selftest     # REST + Gateway against the real Discord, no login\nphoecord paths        # where config, CA and plugins are\nphoecord plugins      # which plugins are on\nPHOECORD_LOG=phoecord=debug phoecord run   # more logging" },
            { p: "In the log look for `refused a connection`, `gateway:`, `config not reloaded`, `no certificate for`, TLS errors (`UnknownIssuer`, `BadCertificate`) and panics." },
            {
              table: {
                head: ["Symptom", "What to do"],
                rows: [
                  ["Discord shows \"connecting\" forever", "Is the proxy running? Is the port free (`listen`)? Start Discord with `phoecord launch`"],
                  ["Certificate / TLS errors", "`phoecord trust`, then restart Discord. Linux: install NSS `certutil`; Flatpak and Snap have their own NSS database"],
                  ["Works in the browser, not in the app", "The app started without the proxy: quit it fully and use `phoecord launch`"],
                  ["Breaks after enabling a plugin", "`phoecord disable <id>`, reproduce, attach the debug log to an issue"],
                  ["A Gateway plugin does nothing", "Restart Discord so it reconnects (Ctrl+R on Windows)"],
                  ["Config change ignored", "`config not reloaded` in the log means a TOML error"],
                  ["Loader missing after a Discord update (Electron Discord, Windows)", "Discord moved to a new `app-x.y.z` folder. Start Discord with `phoecord launch`: it copies `version.dll` first. Quit Discord fully if the old DLL is locked"],
                  ["\"belongs to another program\"", "Another tool put its own `version.dll` there. Remove or rename it, then `phoecord launch`. PhoeCord never overwrites a file it did not write"],
                  ["Loader cannot reach the proxy", "`loader.log` shows `ipc: no proxy reachable`: the client started without `phoecord run`/`launch`. Harmless; start with `phoecord launch`"],
                  ["Client crashes on start with the loader", "Start it once with `phoecord launch --channel phoenix --gate-only` and file a bug with the client version and `loader.log`"],
                  ["Port used by another program", "Change `listen` in `config.toml`"],
                  ["Discord opens on a \"No Access\" screen", "On Stable 2.0.101989 this was fixed in 1.4.0: update PhoeCord, then start Discord with the **Discord Phoenix (PhoeCord)** shortcut. Still there: send `loader.log` (see \"Collect logs\")"],
                  ["The shortcut opens nothing (Windows)", "Since 1.4.4 a message says why (a mistake in `config.toml`, the port taken, no Discord) and where the log is. Without a message, look in `phoecord.log`"],
                  ["No notification and no sound for new messages (Windows)", "Fixed in 1.4.4 for accounts Discord has not let into Phoenix: update PhoeCord and restart Discord. Still missing: send the `message_alerts:` line of `loader.log`"],
                  ["The desktop shortcut comes back", "Turn off **Keep a shortcut on the desktop** in the PhoeCord window's Settings (Windows). Since 1.4.0 updates and Phoenix installs honour it; the Start menu shortcut stays"],
                  ["I need logs for a bug report", "Press **Collect logs** in the PhoeCord window (Windows and macOS): one zip in Downloads with PhoeCord's logs and, on Windows, Discord Phoenix's own, tokens, cookies, e-mails and phone numbers hidden. Check it before you post it"],
                  ["Phoenix shows \"This app isn't available for your account\"", "Phoenix started without PhoeCord: start it from the PhoeCord window or the **Discord Phoenix (PhoeCord)** shortcut"],
                  ["The app offers **Update to …**", "A newer build of the release is out: press it, or just open Discord, which downloads it in the background"],
                  ["A new Discord build opens without plugins", "Expected when the build does not pass PhoeCord's check (a build newer than the supported Stable and Canary ones): it starts gate-only until PhoeCord is updated"],
                  ["Phoenix: a click on a member-list row does nothing", "The client's own fault, it happens gate-only too: click the author of a message or open the DM"],
                ],
              },
            },
            { p: "**Phoenix in-process.** Local replies, dropping or changing an outgoing gateway frame, `Host::rest` / `Host::fetch` and a full `READY` all work in-process. Gateway frames a plugin queues on its own (outside a client frame) are still dropped there; if that matters, launch with `--transport proxy`. Each hook logs its first call, so one that installed but never saw traffic is easy to spot." },
            { p: "**Blocked network.** PhoeCord can look for a way through by itself: [Blocked networks](#bypass). **A VPN or zapret of your own.** Set `upstream = \"socks5://127.0.0.1:1080\"` in `config.toml` and check with `phoecord selftest`." },
            { p: "**macOS.** \"Damaged and can't be opened\": System Settings, Privacy and Security, **Open Anyway**, or `xattr -dr com.apple.quarantine /Applications/PhoeCord.app`." },
            { p: "**Antivirus / SmartScreen.** Check the hash against `SHA256SUMS`. If it matches and Defender quarantines `version.dll`, it is a false positive: tell us the release and the detection name in [Discord](" + DC + ")." },
            { p: "**Update refused.** Messages such as \"does not match its line in SHA256SUMS\" or \"does not verify with PhoeCord's key\" mean nothing was installed. Run `phoecord upgrade` again; if the signature message persists, report it privately at once." },
            { p: "**Removing everything by hand** (program already gone): remove the certificate named \"PhoeCord local CA (this computer only)\" with your OS tool, and delete `~/Library/LaunchAgents/dev.phoecord.proxy.plist` (macOS) or `~/.config/systemd/user/phoecord.service` (Linux). Suspect a leak? `phoecord untrust`, delete the data folder, report privately." },
            { p: "The full runbook: [RUNBOOK.md](" + DOCS + "/RUNBOOK.md)." },
          ],
        },
      ],
    },
    {
      title: "For developers",
      sections: [
        {
          id: "plugin-dev",
          title: "Writing a plugin",
          blocks: [
            { p: "A third-party plugin is one **WASM component** built against `wit/phoecord.wit` (world `plugin`, package `phoecord:plugin@1.0.0`) plus a `plugin.toml` next to it, in `plugins/<id>/` of the data folder. The Plugin API is **frozen at v1**: a plugin built today keeps loading in every later 1.x." },
            { code: "my_plugin/\n├── plugin.toml        # id, api = 1, events, rights, fetch hosts, [[menu]], [[setting]]\n├── plugin.wasm        # the component\n└── i18n/              # optional: en, ru, pl, es\n    ├── en.ftl\n    └── ru.ftl" },
            { ul: [
              "The component exports `manifest()`, `wants(kind)` and `on-event(event)`; you answer each event with `Pass`, `Changed`, `Drop` or `Reply`.",
              "It has no sockets, files, clock or WASI. Everything goes through the `host` interface, and every call needs a **right** listed in `plugin.toml`.",
              "The user sees events and rights and approves before install. Ask for the least.",
              "Never log message text or what the user typed; do not log `request_query()`.",
            ] },
            {
              table: {
                head: ["", "Rust", "TypeScript"],
                rows: [
                  ["Tooling", "`phoecord-plugin-sdk`, `#[phoecord::plugin]`, target `wasm32-wasip2`", "componentize-js with `jco`, `tsc`, esbuild"],
                  ["Size", "tens of kilobytes", "about 12 MB (a JavaScript engine is inside)"],
                  ["Load time", "well under a second", "about 17 s per load in a release build"],
                  ["Template", "`examples/hello-plugin`", "`examples/hello-plugin-ts`"],
                ],
              },
            },
            { p: "Develop with `phoecord dev console` (live plugin logs, events, verdicts and timings; toggle, reload, replay) and `phoecord dev watch` (rebuild on change and hot-reload). Install your build with `phoecord install`. Guides: [quick start](" + DOCS + "/plugins/quick-start.md), [events](" + DOCS + "/plugins/events.md), [rights](" + DOCS + "/plugins/rights.md), [publishing](" + DOCS + "/plugins/publishing.md), [localization](" + DOCS + "/plugins/localization.md), [themes](" + DOCS + "/plugins/themes.md)." },
          ],
        },
        {
          id: "events",
          title: "Events and verdicts",
          blocks: [
            { ul: [
              "**REST** request and response events: filter with `\"METHOD route\"` (with a space), for example `\"POST /channels/*/messages\"`.",
              "**Gateway** dispatches (incoming) and outgoing frames, plus `PHOECORD_LOCAL_DELETE` (your own message deletes, before Discord confirms) and `PHOECORD_TIMER`.",
              "**UI events**: `ui:menu_action`, `ui:user_menu_action`, `ui:channel_menu_action`, `ui:server_menu_action` when a plugin's `[[menu]]` entry is clicked in Phoenix's context menus; `ui:chat_bar_action`, `ui:server_list_action`, `ui:title_bar_action`, `ui:settings_page_action` and `ui:shortcut_action` for its buttons, settings page and keys; `ui:modal_field`, `ui:modal_action`, `ui:modal_closed` for a window a built-in plugin opened with `Host::open_modal` (WASM packages cannot open one yet). All of them need Discord Phoenix.",
              "Messages sent or edited with files (`multipart/form-data`) reach plugins with `payload_json` as the body.",
            ] },
            {
              table: {
                head: ["Verdict", "Effect"],
                rows: [
                  ["`Pass`", "Leave it as it is"],
                  ["`Changed`", "Replace the body or payload with yours"],
                  ["`Drop`", "Do not forward it"],
                  ["`Reply`", "Answer locally without reaching Discord (for example a `/phoecord` command)"],
                ],
              },
            },
            { p: "What each event carries and which verdicts it honours: [events.md](" + DOCS + "/plugins/events.md)." },
          ],
        },
        {
          id: "rights",
          title: "Rights and limits",
          blocks: [
            { p: "A call without its right returns an error to the plugin. Typical rights cover reading or changing events, calling Discord's API as the user (`rest`), sending frames (`emit_send`), fetching from allowed outside hosts (`fetch` with a host list), timers and settings. The exact table with the `Host` methods behind each right is in [rights.md](" + DOCS + "/plugins/rights.md)." },
            { ul: [
              "Time: 50 ms soft limit with strikes, 1 s hard limit per event. A plugin that hits its limit or panics is disabled and the log names it.",
              "Memory: 32 MiB.",
              "Outside fetches go only to hosts in the plugin's `fetch` list; the user's session is never attached.",
              "`rest` and `emit_send` act as the user: say so in your description if it could get an account flagged.",
            ] },
          ],
        },
        {
          id: "publishing",
          title: "Publishing",
          blocks: [
            { ul: [
              "Lay the package out as above, fill in `plugin.toml`, and version it with SemVer. v1 freeze means additive changes only.",
              "Describe settings with `[[setting]]` (kinds: bool, number, text, choice, list) so PhoeCord's Plugins page can draw them; label menu entries and settings in `i18n/<lang>.ftl`.",
              "Users install with `phoecord install <id>` (catalog) or `phoecord install <https://...zip>`; `phoecord catalog` lists what is available, `phoecord update` updates.",
              "Community catalog: `catalog/plugins.json` in the repository. The review checks the rights you ask for.",
              "Licence: your plugin may be any licence; the SDK, `wit/` and templates are MIT.",
            ] },
          ],
        },
        {
          id: "porting",
          title: "Porting a Vencord plugin",
          blocks: [
            { p: "To build a plugin into PhoeCord itself as a native Rust plugin (`crates/phoecord-plugins/`), follow [PORTING_PLUGINS.md](" + DOCS + "/PORTING_PLUGINS.md). Both projects are GPL-3.0-or-later, so Vencord code may be adapted with attribution. Every plugin is mapped in [PLUGINS.md](" + DOCS + "/PLUGINS.md): name, layer (network, UI, theme), the version it targets and its status." },
          ],
        },
        {
          id: "build",
          title: "Building from source",
          blocks: [
            { code: "git clone https://github.com/nanda070/phoecord && cd phoecord\ncargo run                       # Rust 1.88+\nbash scripts/check.sh           # all checks\n# Windows: powershell -File scripts/check.ps1" },
            { p: "**Intel Mac:** releases since 0.10.1 have no Intel build. Build it yourself with the commands above; the `x86_64-apple-darwin` target still compiles." },
            { p: "The website is an Astro project in `site/`: `npm ci`, `npm test`, `npm run build` there." },
          ],
        },
        {
          id: "contributing",
          title: "Contributing and governance",
          blocks: [
            { ul: [
              "Work through branches and pull requests: [CONTRIBUTING.md](" + REPO + "/blob/main/CONTRIBUTING.md). Plugins, tests, fixtures, docs and research are open to everyone.",
              "Every pull request is assigned to Nanda070 and goes through their review. Changes to the CA, TLS, trust stores, the proxy and the loader always need the owner's review.",
              "Disputed technical questions are decided by the project lead and recorded as a ruling in [DECISIONS.md](" + DOCS + "/DECISIONS.md).",
              "Bugs and ideas: [Issues](" + REPO + "/issues). Vulnerabilities and leaks: privately only.",
              "Rules for people and AI agents: [AGENTS.md](" + DOCS + "/AGENTS.md).",
            ] },
          ],
        },
        {
          id: "releases",
          title: "How releases work",
          blocks: [
            { ol: [
              "The version goes up in `[workspace.package]` in `Cargo.toml`, `docs/CHANGELOG.md` gets a `## [<version>]` section and `docs/releases/<version>.md` a short summary for the release notes.",
              "A tag `v<version>` is pushed. A tag with a `-` (for example `v0.5.0-rc.1`) is a prerelease. Contributors never push `v*` tags.",
              "CI builds the CLI for Linux, Windows and macOS (Apple Silicon only since 0.10.1), the loader and the installers (`.exe`, `.dmg`, `.deb`, `.rpm`), writes one `SHA256SUMS` and leaves a **draft** release.",
              "`scripts/sign-release.ps1 -Tag v<version>` verifies every file, signs `SHA256SUMS` with the offline minisign key, uploads `SHA256SUMS.minisig` and publishes.",
              "Publishing a release posts a short update to the community Discord with what changed and the download link.",
              "Installed copies look for a release at most once an hour, download it and install it at the next start through PhoeCord or its shortcut (the background proxy also installs it once Discord is closed).",
            ] },
          ],
        },
        {
          id: "glossary",
          title: "Glossary",
          blocks: [
            {
              table: {
                head: ["Term", "Meaning"],
                rows: [
                  ["Phoenix", "Discord's new native desktop client (Rust, GPUI)"],
                  ["Electron client", "Today's Discord Stable, PTB and Canary"],
                  ["CA", "Certificate authority: here, PhoeCord's own, local and limited to Discord's domains"],
                  ["Proxy", "The local program that sits between your client and Discord"],
                  ["Loader", "The in-process part of the UI layer: `version.dll` on Windows, `libphoecord_loader.so` on Linux, `libphoecord_loader.dylib` on macOS"],
                  ["Transport", "How PhoeCord reaches traffic: through the proxy or in-process"],
                  ["Signature", "A byte pattern that finds a function in a given Phoenix build (the `signatures/` tables; the 2.0.x builds need none)"],
                  ["Locator", "Code that finds a function in a Phoenix build from the client's own code (structurally), so no per-build table is needed"],
                  ["Gate-only", "Phoenix started without plugins or hooks, on a build PhoeCord does not support yet"],
                  ["Gateway", "Discord's real-time WebSocket connection"],
                  ["REST", "Discord's HTTP API"],
                  ["Verdict", "A plugin's answer to an event: Pass, Changed, Drop, Reply"],
                  ["Right", "A permission a WASM plugin declares in `plugin.toml`"],
                  ["WIT / WASM", "The interface language and binary format of third-party plugins"],
                  ["Phase 2", "The work that led to 1.0 on Phoenix: in-process transport, themes, settings pages, on-screen plugins"],
                ],
              },
            },
          ],
        },
      ],
    },
  ],
  ru: [
    {
      title: "С чего начать",
      sections: [
        {
          id: "overview",
          title: "Что такое PhoeCord",
          blocks: [
            { p: "PhoeCord добавляет плагины и темы в нативный клиент Discord для компьютера (Project Phoenix, написан на Rust и GPUI) и в Discord, которым вы пользуетесь сейчас. Бесплатно, открытый код под GPL-3.0-or-later, без телеметрии и без аккаунта." },
            { p: "Phoenix: скомпилированная программа: JavaScript для патча нет, и нет стабильного бинарного интерфейса между сборками. Подход Vencord там не работает. PhoeCord решает задачу в два слоя, и обновление Discord может сломать самое большее меньший из них:" },
            {
              table: {
                head: ["Слой", "Что это", "Если обновление его сломало"],
                rows: [
                  ["**Сеть**", "Локальный прокси переписывает REST- и Gateway-трафик Discord. Здесь живёт большинство плагинов", "Ломается редко. Чинится в кодеке прокси, а не в плагинах"],
                  ["**UI**", "Небольшой загрузчик внутри процесса: темы, страницы настроек, плагины на экране, пункты меню", "Отключается только UI: Discord открывается только с обходом, без плагинов, пока обновление PhoeCord не поддержит сборку"],
                  ["**Плагины**", "Один Plugin API; встроенные плагины на Rust и сторонние WASM-пакеты в песочнице", "Заморожен на v1, старые плагины продолжают загружаться"],
                ],
              },
            },
            { p: "**Что работает сейчас** (последняя версия и изменения: [релизы](" + REPO + "/releases); точные сборки Discord: [Требования](#requirements)):" },
            { ul: [
              "**Discord, которым вы пользуетесь сейчас (Electron):** 70+ плагинов, целиком или в части данных, на Windows, macOS и Linux.",
              "**Discord Phoenix на Windows:** всё: сетевые плагины, страницы PhoeCord в настройках Discord, темы, пункты меню, кнопки в поле ввода, уведомления, окна плагинов и экранные плагины. Всего больше 150 плагинов.",
              "**Discord Phoenix Stable на Linux (x86_64):** то же самое, через прокси. Пока нет: короны владельца, автоматического переключения режима стримера, CharacterCounter и нескольких частей из [задачи #1112](" + REPO + "/issues/1112).",
              "**Discord Phoenix Stable на macOS (Apple Silicon):** сетевые плагины, страницы настроек, темы, пункты меню и уже перенесённые экранные плагины.",
              "Сторонние WASM-плагины загружаются без перезапуска, а установленный PhoeCord обновляется сам.",
            ] },
          ],
        },
        {
          id: "quick-start",
          title: "Быстрый старт",
          blocks: [
            { ol: [
              "Скачайте установщик для своей системы на странице [Скачать](/ru/download).",
              "Запустите его. В Windows при предупреждении SmartScreen нажмите **Подробнее**, **Выполнить в любом случае**; в macOS разрешите приложение один раз, как описано в разделе [Установка и обновление](#install).",
              "Откройте PhoeCord, выберите свой Discord и нажмите **Установить PhoeCord**. Система может попросить подтвердить локальный сертификат.",
              "Запустите Discord через PhoeCord: ярлыком **Discord Phoenix (PhoeCord)** или кнопкой **Открыть Discord** в его окне. Пользуетесь Phoenix раннего доступа от Discord (**Настройки → Phoenix → Switch to Phoenix**)? Открывайте его тем же ярлыком.",
              "Включите плагины: на вкладке **Плагины** в окне PhoeCord или на странице **Плагины** PhoeCord в настройках Discord Phoenix. По умолчанию включён только NoTrack.",
            ] },
            { p: "В терминале то же самое: `phoecord setup`, затем `phoecord launch`. Перед запуском полностью закройте Discord." },
            { note: "Моды клиента нарушают Условия использования Discord. Аккаунт могут ограничить или забанить: используйте PhoeCord на свой риск." },
          ],
        },
        {
          id: "requirements",
          title: "Требования",
          blocks: [
            {
              table: {
                head: ["Система", "Поддерживается", "Пакет"],
                rows: [
                  ["Windows", "Windows 10 и 11, x64", "`PhoeCord_<версия>_x64-setup.exe`"],
                  ["macOS", "macOS 13 Ventura и новее; только Apple Silicon (на Intel Mac с 0.10.1 сборка из исходников)", "`..._aarch64.dmg`"],
                  ["Linux", "x86_64", "`..._amd64.deb` (Debian, Ubuntu, Mint), `..._x86_64.rpm` (Fedora, openSUSE) или архив CLI"],
                ],
              },
            },
            { ul: [
              "Discord Phoenix на Windows: Stable " + STABLE + " (по умолчанию, в том числе ранний доступ; " + list(STABLE_OLDER, "ru") + " тоже работают) и Canary " + list(CANARY, "ru") + ". На Linux x86_64: Stable " + list([STABLE, ...STABLE_OLDER], "ru") + ". На macOS (Apple Silicon): Stable " + list(MACOS, "ru") + ". Более новая сборка обычно работает сразу; та, где PhoeCord не находит свои хуки, запускается только с обходом до обновления PhoeCord. Сборки Development не поддерживаются.",
              "Обычный (Electron) Discord Stable, PTB и Canary: только сетевые плагины.",
              "UI-слой (загрузчик) работает в Phoenix на Windows и с 1.0.0 на Linux (через прокси); на macOS (Apple Silicon) сетевой слой есть с 1.1.1, а загрузчик (страница настроек, темы и плагины, найденные на arm64) с 1.2.0.",
              "В Linux должна быть установлена NSS `certutil`, чтобы сертификат считался доверенным в хранилищах уровня Chromium.",
            ] },
          ],
        },
      ],
    },
    {
      title: "Работа с PhoeCord",
      sections: [
        {
          id: "install",
          title: "Установка и обновление",
          blocks: [
            { p: "**Какой файл:** Windows: `PhoeCord_<версия>_x64-setup.exe`; Apple Silicon: `PhoeCord_<версия>_aarch64.dmg`; Intel Mac: установщика с 0.10.1 нет, см. [Сборка из исходников](#build); семейство Debian: `PhoeCord_<версия>_amd64.deb` (`sudo apt install ./<файл>`); семейство Fedora: `PhoeCord_<версия>_x86_64.rpm` (`sudo dnf install ./<файл>`). Архивы `phoecord-*` содержат консольную утилиту (в Linux рядом с ней `libphoecord_loader.so`), без окна." },
            { p: "**Linux по шагам.** Поставьте `.deb` или `.rpm`, откройте **PhoeCord** из меню приложений и нажмите **Установить PhoeCord**, затем запускайте Discord через пункт **Discord Phoenix (PhoeCord)**, который он создаёт. Если Phoenix на компьютере нет, его скачает **Установить Discord Phoenix** на вкладке **Установка** (или `phoecord phoenix install`); ранний доступ самого Discord кладёт его в `~/.config/discord/phoenix-<версия>/`. Phoenix нужна `libxkbcommon-x11` (в Debian и Ubuntu `libxkbcommon-x11-0`), а сертификату нужна NSS `certutil`. Если от PhoeCord ничего не видно, смотрите `loader.log` в `~/.local/share/phoecord/`." },
            { p: "**macOS по шагам** (Apple Silicon, macOS 13 и новее). Приложение подписано ad-hoc, без сертификата разработчика Apple, поэтому macOS просит разрешить его один раз." },
            { ol: [
              "Откройте `PhoeCord_<версия>_aarch64.dmg` и перетащите **PhoeCord** в **Программы** (Applications).",
              "Откройте **PhoeCord** из «Программ». macOS пишет, что не может проверить приложение. Нажмите **Готово** (не «Переместить в Корзину»).",
              "Откройте **Системные настройки**, **Конфиденциальность и безопасность**, прокрутите вниз до строки про PhoeCord и нажмите **Всё равно открыть**. Введите пароль или приложите палец (Touch ID), затем ещё раз нажмите **Всё равно открыть**. Это нужно только в первый раз. В macOS 13 и 14 можно также нажать на приложении правой кнопкой, выбрать **Открыть**, затем ещё раз **Открыть**.",
              "Нажмите **Установить PhoeCord**. macOS попросит пароль, чтобы доверять локальному сертификату PhoeCord. Так и должно быть: сертификат остаётся на вашем Mac.",
              "Если на вкладке установки нет Discord Phoenix, macOS прячет папку Discord от PhoeCord. Нажмите кнопку, которая открывает **Конфиденциальность и безопасность, Полный доступ к диску**, включите **PhoeCord** и нажмите **Проверить** ещё раз. Если macOS предложит закрыть и снова открыть PhoeCord, согласитесь.",
              "Запускайте Discord через ярлык, который PhoeCord кладёт в вашу папку **Программы** (`~/Applications/Discord <канал> (PhoeCord).app`). Его видно в Launchpad и Spotlight. Сначала полностью закройте Discord. Discord, открытый из Dock или Finder, идёт мимо PhoeCord.",
            ] },
            { p: "Всё равно «повреждено» или заблокировано? Выполните в Терминале `xattr -dr com.apple.quarantine /Applications/PhoeCord.app` и откройте приложение снова." },
            { p: "**Проверьте перед запуском.** У релизов нет сертификата издателя. Сверьте файл с `SHA256SUMS` из того же релиза:" },
            { code: "# Windows\nGet-FileHash .\\<файл> -Algorithm SHA256\n# macOS\nshasum -a 256 <файл>\n# Linux\nsha256sum -c SHA256SUMS --ignore-missing" },
            { p: "Сам `SHA256SUMS` подписан ключом релизов PhoeCord (minisign): `minisign -Vm SHA256SUMS -p update-key-2.pub` должен вывести «Signature and comment signature verified». Ключ лежит в [`crates/phoecord-installer/`](" + REPO + "/tree/main/crates/phoecord-installer) (`update-key.pub` для 0.10.4 и старше)." },
            { p: "**Автообновление.** Не чаще раза в час установленный PhoeCord проверяет на GitHub более новый опубликованный релиз (не черновик и не пре-релиз): в фоне окна и прокси и через несколько секунд после запуска Discord ярлыком. Он скачивает установщик, `SHA256SUMS` и `SHA256SUMS.minisig` и проверяет их. Ставит обновление, когда вы запускаете Discord ярлыком **Discord Phoenix (PhoeCord)** и другой Discord не открыт (в Windows на время установки виден маленький экран «Обновляем PhoeCord», потом Discord откроется уже на новой версии), или при запуске окна PhoeCord или фонового прокси, или в фоне, когда Discord закрыт. Посреди сессии никогда. В Discord уведомление «PhoeCord <версия> готов» появляется через несколько секунд после загрузки и говорит, как получить обновление (перезапустите Discord, в Windows Ctrl+R: оно ставится до старта клиента), а после обновления второе уведомление даёт ссылку «Что нового». В Linux окно спросит пароль." },
            { ul: [
              "Отключить: настройки окна или `[update] auto = false` в `config.toml`.",
              "Проверить сейчас: `phoecord upgrade`. Состояние лежит в `updates/state.json` в папке данных.",
              "С 1.4.0 большая загрузка (установщик, файлы PhoeCord Portable, сохранённые вложения) обрывается, только если 30 секунд нет данных, после одной повторной попытки с места, где остановилась. Старые установщики в `updates/` удаляются при следующем запуске.",
              "Обновить вручную: поставьте новый файл поверх старого. Настройки, CA и плагины остаются в папке данных.",
              "Консольные архивы и сборки из исходников автоматически не обновляются.",
            ] },
          ],
        },
        {
          id: "launch",
          title: "Запуск Discord",
          blocks: [
            { p: "Всегда запускайте Discord через PhoeCord: так он идёт через прокси или получает загрузчик." },
            { code: "phoecord launch                      # установлен один клиент\nphoecord launch --channel canary     # stable | ptb | canary | phoenix\nphoecord launch --channel phoenix --release canary --build latest   # Phoenix: stable (default) | canary\nphoecord phoenix install             # no Phoenix yet\nphoecord launch --channel phoenix --transport proxy" },
            { ul: [
              "Если клиентов несколько и `--channel` не указан, `launch` покажет список и остановится: он никогда не выбирает молча.",
              "`phoecord setup --channel canary` добавляет ярлык в меню «Пуск» «Discord Canary (PhoeCord)»; `uninstall` его убирает.",
              "Если прокси уже работает (автозапуск), `launch` просто запускает клиент с флагом прокси.",
              "В macOS нужна версия 13 (Ventura) и новее: клиент запускается через `open -n -a`.",
            ] },
            { p: "**Транспорты Phoenix.** На Desktop Phoenix `launch` печатает одну строку: какой транспорт выбран и почему, `in-process, no proxy` или `through the PhoeCord proxy`. На сборках 2.0.x это прокси. Режим можно задать флагом `--transport proxy` или `--transport in-process` (или `[phoenix] transport` в `config.toml`). Сборка, помеченная как неудачная, остаётся на прокси до обновления PhoeCord; если удалить `phoenix-check.json` из папки данных, следующий запуск проверит снова." },
            { p: "**Другие моды.** В Phoenix DLL другого мода может загрузиться рядом с загрузчиком PhoeCord: `--also-inject <DLL>` (можно повторять) или `[phoenix] also_inject` в `config.toml`. Если файла нет, запуск останавливается." },
            { p: "**Как получить Phoenix.** Сначала попробуйте ранний доступ в Discord: **Настройки → Phoenix → Switch to Phoenix**; Discord перезапустится в Phoenix. Потом открывайте его ярлыком **Discord Phoenix (PhoeCord)**: PhoeCord загружается, только когда сам запускает Phoenix, а собственный ярлык Discord запускает Phoenix без него. После обновления Phoenix ярлык просто запустит новую версию; сборка, которую PhoeCord пока не поддерживает, запустится только с обходом, без плагинов. Нет страницы Phoenix в настройках? На вкладке **Установка** есть карточка **Установить Discord Phoenix**; или выполните `phoecord phoenix install [--release stable|canary]`. Phoenix, который поставил PhoeCord, при запуске через PhoeCord проходит экран «This app isn't available for your account», и перезапуск Discord (Ctrl+R в Windows) тоже идёт через PhoeCord." },
            { p: "**Phoenix: Stable или Canary.** PhoeCord поддерживает оба (точные сборки в разделе [Требования](#requirements)); более новая сборка обычно работает сразу (только с обходом, если PhoeCord не находит в ней свои хуки), а Development не поддерживается. В карточке **Сборка Discord** на вкладке **Установка** выбирается релиз (по умолчанию Stable), видно, какую сборку запускает **Открыть Discord**, и есть обновление до новейшей в один клик. Установленный Discord не заменяется: новые сборки хранятся рядом." },
            { p: "**Обновления.** Phoenix раннего доступа обновляет сам Discord. Для Phoenix, который поставил PhoeCord (Windows), при каждом запуске PhoeCord ищет сборку новее и скачивает её в фоне, сверяя с SHA-256 от Discord. Она используется, когда пройдёт проверку PhoeCord; до этого остаётся предыдущая, а если не проходит ни одна, новейшая открывается только с обходом. Из терминала: `phoecord launch --channel phoenix --release <stable|canary> --build <latest|версия|installed>`." },
            { p: "**Только обход (gate-only).** Phoenix без плагинов, прокси и хуков PhoeCord (в Phoenix, который поставил PhoeCord, остаётся только обход экрана доступа). Включается сам на сборке, где PhoeCord не находит свои хуки (например, на более новом Canary). Включить принудительно: `--gate-only`, попробовать все хуки: `--full`, или настройка **Запуск только с обходом** в приложении (`[phoenix] gate_only`)." },
          ],
        },
        {
          id: "bypass",
          title: "Сети с блокировкой (эксперимент)",
          blocks: [
            { p: "В некоторых сетях Discord заблокирован. PhoeCord начиная с версии 1.5.0 умеет сам искать путь. Это **экспериментальная** функция: в вашей сети она может не сработать, а если в сети что-то поменяют, может перестать работать. Пока вы её не включите, она выключена." },
            { p: "**Что она делает.** PhoeCord отдельно проверяет вход, чат, а также картинки и файлы. Если они отвечают, он ничего не меняет. Если нет, пробует способы один за другим, запоминает, что сработало в этой сети, и в следующий раз начинает с этого. Голос проверяется, когда вы заходите в звонок; способы без драйвера помогают голосу только в Discord Phoenix на Windows. Меняться должен только трафик Discord: другие сайты, игры и сетевые настройки Windows остаются как были, и через чужие серверы ваш трафик не идёт. Если сеть выдаёт для Discord ложные адреса, PhoeCord спрашивает настоящие у публичного DNS (Cloudflare, Google или AdGuard)." },
            { p: "**Как включить:**" },
            { ol: [
              "Откройте окно PhoeCord и перейдите на вкладку **Обход блокировок**.",
              "Включите **Пробиваться к Discord, если он заблокирован**. В пункте **Как далеко заходить** пока оставьте **Без драйвера**.",
              "Полностью закройте Discord, в том числе в трее, и откройте его из окна PhoeCord.",
              "Не закрывайте вкладку **Обход блокировок**: на ней видно, что PhoeCord пробует и что работает. Первый поиск может занять несколько минут.",
              "Один раз зайдите в голосовой канал. Если вас не слышно или подключение не заканчивается, подождите минуту, выйдите и зайдите снова: после неудачной попытки PhoeCord пробует для голоса другой способ.",
            ] },
            { p: "**Flow (только Windows).** Если способов без драйвера мало, нажмите на той же вкладке **Скачать Flow**, а затем **Скачать и установить**. Windows один раз спросит права администратора, а **Как далеко заходить** переключится на **До конца, с Flow**. Появятся служба, которую PhoeCord запускает только при необходимости, и WinDivert, драйвер, который умеет менять сетевые пакеты. Антивирус может ругаться на WinDivert; если он заблокирует файл, PhoeCord продолжит работать без Flow. А античит игры может его не принять; PhoeCord умеет останавливать Flow, пока запущен Valorant или FACEIT." },
            {
              table: {
                head: ["Состояние", "Что это значит"],
                rows: [
                  ["Выключено", "Ничего не запущено и ничего не проверяется"],
                  ["PhoeCord не запущен", "Откройте Discord из окна PhoeCord. Сразу после включения обхода Discord нужно один раз перезапустить"],
                  ["Запускается", "PhoeCord читает новые настройки"],
                  ["Ищем рабочий способ", "Он пробует способы один за другим"],
                  ["Discord отвечает", "Вход и чат работают. Ниже видно каждую часть и способ, который сейчас используется; «прямое соединение» значит, что менять ничего не пришлось"],
                  ["В этой сети ничего не сработало", "Все разрешённые способы не помогли. PhoeCord пробует снова сам, всё реже и реже"],
                  ["Нет интернета или Discord не работает", "На блокировку не похоже. PhoeCord подождёт и проверит снова"],
                  ["Уже работает другая программа для обхода", "Включён zapret, GoodbyeDPI или что-то похожее. PhoeCord эту программу не трогает и Flow не запускает"],
                  ["Пауза на время игры", "Flow остановлен, пока вы не закроете игру"],
                  ["Не используется: у вас указан свой прокси", "Discord идёт через прокси (`upstream`) из «Настроек», поэтому PhoeCord сам путь не ищет"],
                ],
              },
            },
            { p: "**Если ничего не помогает:**" },
            { ul: [
              "Нажмите **Подобрать заново**: PhoeCord забудет способ для этой сети и начнёт поиск сначала.",
              "В Windows скачайте Flow, если ещё не скачали.",
              "Закройте другие программы для обхода и VPN и нажмите **Подобрать заново**. Или оставьте ту, которая у вас работает, и выключите обход в PhoeCord.",
              "Попробуйте другую сеть, например раздачу с телефона. Если у вас есть прокси, укажите его в **Настройках**.",
              "Discord зависает ещё до появления окна? Это его программа обновления, способы без драйвера на неё не действуют.",
              "Напишите нам в [Discord](" + DC + ") и приложите `bypass-status.json` из папки данных PhoeCord (Windows: `%LOCALAPPDATA%\\PhoeCord`). В нём записано, что пробовали и чем закончилось, без адресов и названий сетей.",
            ] },
            { p: "**Как всё убрать.** Выключите переключатель: PhoeCord перестанет что-либо проверять и менять. Если вы ставили Flow, нажмите **Удалить** на карточке Flow: служба, драйвер и папка `PhoeCord Flow` в Program Files удалятся. При удалении PhoeCord они тоже удаляются." },
            { p: "Flow сделан на основе [zapret-discord-youtube от Flowseal](https://github.com/Flowseal/zapret-discord-youtube)." },
          ],
        },
        {
          id: "plugins-use",
          title: "Работа с плагинами",
          blocks: [
            { p: "Названия плагинов совпадают с Vencord; id в форме `snake_case` (`MessageLogger` становится `message_logger`). По умолчанию включён только `no_track`, как и в Vencord." },
            { code: "phoecord plugins                # список с состоянием\nphoecord enable message_logger\nphoecord disable fake_nitro\nphoecord toggle fake_nitro" },
            { ul: [
              "**Плагин Gateway** вступает в силу при переподключении Discord: перезапустите Discord (Ctrl+R в Windows).",
              "Настройки плагинов лежат в `config.toml` (раздел `[plugins.<id>]`), а в Phoenix ещё и на странице **Плагины** PhoeCord в настройках Discord; файл перечитывается при изменении, а ошибка отмечается в логе как `config not reloaded`.",
              "Многие плагины отвечают в чате на команду `/phoecord ...` локальным сообщением, видимым только вам.",
              "Пункт плагина в меню сообщения рисуется только там, где он подходит (Silent Delete у ваших сообщений, пункты про картинки у сообщений с картинкой и так далее). Кнопки плагинов в поле ввода и под Home в списке серверов это иконки; наведите на неё, чтобы увидеть название.",
              "Все плагины со статусом и слоем есть на странице [Плагины](/ru/plugins).",
            ] },
            {
              table: {
                head: ["Статус", "Значение"],
                rows: [
                  ["Готов", "Работает уже сегодня"],
                  ["Частично", "Работает не целиком; на странице сказано, чего не хватает"],
                  ["В планах", "Ещё не сделан"],
                  ["Встроено", "PhoeCord заменяет его своей функцией (например, восстановление после сбоя)"],
                  ["Неприменимо", "В нативном клиенте не существует (DevTools, правки CSS, веб-функции)"],
                ],
              },
            },
          ],
        },
        {
          id: "settings-pages",
          title: "Страницы настроек в Discord",
          blocks: [
            { p: "В Phoenix у PhoeCord свой раздел в конце боковой панели настроек Discord: **PhoeCord**, **Плагины**, **Темы** и **Резервное копирование**, а ещё страница у Experiments, BetterSessions, ImplicitRelationships и QuestMaster, пока плагин включён." },
            { p: "На странице **Плагины** есть фильтры Vencord (все, избранные, включённые, новые и другие), **Фильтр по тегам** и **Элементы интерфейса плагинов** с переключателем для каждой кнопки, которую плагины добавляют над полем ввода. Если часть плагина не работает на вашей сборке Discord, это написано на его карточке." },
            { p: "Окно плагина закрывается крестиком, клавишей Escape или кликом мимо. Если переключить плагин, который читается при запуске, появится карточка **Требуется перезапуск!**." },
          ],
        },
        {
          id: "plugin-notes",
          title: "Заметки о некоторых плагинах",
          blocks: [
            { p: "Что делают некоторые экранные плагины и где их настройки. Полный список на странице [Плагины](/ru/plugins). Плагин, который читается при старте, после переключения требует перезапуска Discord: нажмите **Перезапустить Discord** на странице PhoeCord в настройках Discord или Ctrl+R в Windows." },
            {
              table: {
                head: ["Плагин", "Что делает"],
                rows: [
                  ["MessageLogger", "Выглядит как у Vencord. Удалённое сообщение остаётся на месте под тусклой красной заливкой (настройка `deleteStyle`: `overlay` по умолчанию, `text` для красного текста или `off`, чтобы ничего не сохранять). Ваши удалённые сообщения тоже остаются. История правок (`editHistory`) по умолчанию за ссылкой «History» (`link`), либо мелко под сообщением (`below`), либо не сохраняется (`off`); вид как в Vencord, над текстом (`above`), задаётся только в `config.toml`, и на нынешних сборках Discord у многих сообщений история всё равно будет снизу; `collapseDeleted` сворачивает удалённые. Сохранённые сообщения никогда не пингуют."],
                  ["PinDMs", "Все его пункты собраны в одно подменю **Pin DMs ›** в меню ЛС (до 15 категорий, плюс New category и Edit categories). Свёрнутая категория не оставляет пустоты, а при раскрытии её ЛС видны сразу."],
                  ["QuestMaster", "Своё окно: кнопка в заголовке окна, страница в настройках PhoeCord или `/phoecord quests open`. Выберите квесты, задайте, сколько идёт одновременно (игры до 4, видео до 8) и нажмите START. Квесты, которые он не умеет, пропускаются."],
                  ["SpotifyControls", "Плеер над голосовой панелью: обложка, название и исполнители, пять кнопок (перемешать, назад, пауза или пуск, вперёд, повтор) и полоса прогресса. Ничего не закрывает и следует за шириной боковой панели."],
                  ["ReadAllNotificationsButton", "Один клик отмечает прочитанными все непрочитанные каналы серверов, ветки, ЛС и групповые ЛС, значки пропадают сразу."],
                  ["CallTimer", "Показывает, сколько вы в звонке, на строке «Voice Connected». Работает, когда выполнен вход в несколько аккаунтов."],
                  ["RadialStatus", "Кольцо статуса вокруг аватара вместо точки (кольцо только у аватаров, у которых виден статус)."],
                  ["ColorSighted", "Каждая отметка статуса круглая и своего цвета, как у Vencord. Нужен перезапуск."],
                  ["RoleColorEverywhere", "Цвета ролей в большем числе мест; при включённом `colorChatMessages` текст сообщения берёт цвет роли автора."],
                  ["BetterRoleDot", "Ряд точек цветов ролей под ролями профиля; клик копирует цвет."],
                  ["ComposerSelect", "В поле ввода Ctrl+Shift+Вверх/Вниз выделяет по абзацам, Ctrl+Вверх/Вниз двигает курсор по абзацам. Windows, нужен перезапуск."],
                  ["BetterSettings", "Настройки открываются и закрываются без затухания (`disableFade`, включено). `organizeMenu` (Windows, по умолчанию выключено) собирает меню шестерёнки настроек (правый клик) в подменю. Нужен перезапуск."],
                  ["ShowMeYourName", "Показывает имя пользователя рядом с ником; оно остаётся, когда вы открываете профиль или листаете историю."],
                  ["NotificationVolume", "Отдельная громкость для звуков сообщений (`notificationVolume`), звонков (`callVolume`) и остальных звуков Discord (`otherVolume`), от 0 до 100 процентов, по умолчанию везде 100. Голоса и звуки саундборда не меняются. По умолчанию выключен; Windows и Linux; после включения перезапустите Discord."],
                  ["SecretRingToneEnabler", "Входящий звонок играет один из двух редких рингтонов Discord; `onlySnow` (по умолчанию выключено) оставляет только Snow Halation. Хэллоуинские и зимние мелодии остаются. По умолчанию выключен; Windows и Linux; нужен перезапуск."],
                  ["LoadingQuotes", "Ваши цитаты вместо советов Discord на экране подключения: впишите их в `additionalQuotes` через `|`. `enableDiscordPresetQuotes` оставляет среди них и советы Discord. По умолчанию выключен; Windows; нужен перезапуск."],
                  ["AppIcon", "Иконка Phoenix на панели задач и в меню «Пуск» в одном из десяти цветов, в своём цвете или своей картинкой. По умолчанию выключен; Windows; нужен перезапуск Discord. Если выключить, вернётся обычная иконка."],
                  ["InstantScreenshare", "Ctrl+Alt+Shift+G включает демонстрацию экрана в голосовом канале без окна выбора, те же клавиши выключают. `source` выбирает, что показывать: главный экран, экран по номеру, окно впереди, окно по заголовку или камеру (`sourceName`). `hotkey` меняет клавиши, `startOnJoin` (по умолчанию выключено) включает демонстрацию при входе в канал. По умолчанию выключен; Windows; перезапуск не нужен. Не работает, пока Discord свёрнут."],
                  ["SoundboardToVoice", "Клик по звуку саундборда проигрывает его через ваш микрофон. `volume` (100, от 0 до 200 процентов), `hearSounds` (включено). При выключенном микрофоне ничего не отправляется. По умолчанию выключен; Windows; нужен перезапуск. Звуки, которые Discord показывает заблокированными, не работают."],
                  ["Translate", "Переводит сообщение из его меню или кнопкой при наведении; в Windows кнопка стоит на панели сообщения самого Discord. Перевод показывается карточкой под сообщением; `replaceText` (по умолчанию выключено) ставит его вместо текста, только у вас. `quickTranslate` (включено; нужен перезапуск) это сама кнопка. По умолчанию выключен; переводимый текст отправляется в Google."],
                  ["StickerPaste", "Выбранный стикер не уходит сразу: он отправится со следующим вашим сообщением в этом канале, до трёх за раз. По умолчанию выключен."],
                  ["ShowAllMessageButtons", "Панель над сообщением показывает все кнопки без Shift. Карточки у него нет: добавьте `enabled = true` в раздел `[plugins.show_all_message_buttons]` файла `config.toml` и перезапустите Discord. Windows."],
                  ["TimezoneDB", "Местное время человека после его имени в сообщениях и пунктом «Местное время» в меню по правому клику (Windows и Linux). `showInMessages`, `use24Hour` и `lookUp` по умолчанию включены. С `lookUp` Discord ID авторов сообщений и людей, чьё местное время вы спрашиваете, отправляются на `timezonedb.catvibers.me`; выключите, чтобы пользоваться только своим списком (`/phoecord timezone`). По умолчанию выключен."],
                  ["FakeDeafen", "Другие видят, что у вас выключены микрофон и звук, а вы всё слышите. В Windows это видно и на вашей строке в голосовом канале, а в её меню есть переключатель. `fakeMute`, `fakeDeafen` и `showButton` (кнопка в поле ввода) по умолчанию включены."],
                  ["GameActivityToggle", "Скрывает из статуса игру, в которую вы играете. `showButton` (по умолчанию включено) показывает его кнопку на панели аккаунта."],
                ],
              },
            },
          ],
        },
        {
          id: "vencord-migration",
          title: "Переход с Vencord",
          blocks: [
            { ul: [
              "Кнопка «Импорт из Vencord» на вкладке **Плагины** приложения PhoeCord делает то же в один клик. `phoecord import-vencord` читает `settings.json` вашего Vencord, Vesktop или Equicord (находит сам или `--path FILE`) и включает соответствующие плагины PhoeCord, копируя их настройки с тем же именем и типом. Он сообщает, сколько включил и для скольких нет аналога.",
              "`phoecord theme import <theme.css>` превращает цветовые переменные CSS-темы Vencord в `theme.toml` и перечисляет, что не перенеслось.",
              "Плагины Vencord, которым нужны DOM или CSS (помощники DevTools, правки CSS), в нативном клиенте не существуют и помечены как «Неприменимо».",
              "Визуальные плагины и панели Vencord входят в план для Phoenix: большинство готово, остальные придут в релизах 1.x.",
            ] },
          ],
        },
        {
          id: "commands",
          title: "Справочник команд",
          blocks: [
            { p: "`phoecord --help` покажет полный список на вашем языке. Основные команды:" },
            { table: cmdTable("ru") },
          ],
        },
        {
          id: "config",
          title: "Настройка",
          blocks: [
            { p: "`phoecord paths` показывает, где лежат конфиг, CA и плагины; логи лежат в той же папке данных. Основной файл: `config.toml` в папке данных PhoeCord." },
            { code: "# config.toml (фрагмент)\nlanguage = \"ru\"                  # en | ru | pl | es | tr\nlisten   = \"127.0.0.1:18463\"     # локальный прокси\nupstream = \"socks5://127.0.0.1:1080\"   # необязательно: соединения самого PhoeCord через VPN или прокси\n\n[update]\nauto = true                      # false = никогда не ставить обновления самому\n\n[phoenix]\ntransport   = \"auto\"             # auto | proxy | in-process\nfull_ready  = true               # просить у gateway полный READY в Phoenix\nalso_inject = []                 # DLL других модов рядом с загрузчиком\nrelease     = \"stable\"           # stable | canary: какой Phoenix запускать и обновлять\n# build     = \"2.0.101652\"       # остаться на одной сборке: latest | installed | версия\ngate_only   = \"auto\"             # auto | on | off: запуск без плагинов на незнакомой сборке\naccess_gate = true               # false = не трогать экран доступа самого Discord\nno_expiry   = false              # true = работать и после «Build expired»\nshare_data  = false              # true = сборки рядом с установленной берут её данные\n\n[plugins.music_rich_presence]\nfetch_hosts = [\"my-listenbrainz.example\"]" },
            { ul: [
              "Прокси слушает только `127.0.0.1` и отклоняет всё остальное.",
              "`upstream` принимает `socks5://host:port` или `http://host:port`. Логин и пароль в адресе не поддерживаются, проверка обновлений его не использует.",
              "`fetch_hosts` позволяет добавить точные имена хостов в список внешних хостов плагина; сам плагин записать туда ничего не может.",
              "Раздел в `config.toml` для удалённого плагина игнорируется.",
            ] },
          ],
        },
        {
          id: "themes",
          title: "Темы",
          blocks: [
            { p: "Тема это небольшой TOML-файл с названием и палитрой. Загрузчик читает его и красит клиент; пока вы правите файл, клиент меняется в течение двух секунд." },
            { code: "name = \"Midnight\"\n\n[colors]\nbackground-base-lowest = \"#101014\"\nbackground-base-lower = \"rgb(20, 20, 26)\"\ntext-default = \"hsl(0, 0%, 93%)\"\ntext-muted = \"#9a9aa6cc\"     # с альфой\nbackground-brand = \"#8c9eff\"" },
            { ul: [
              "Ключи это настоящие имена токенов палитры Phoenix (их 749, например `background-base-lower`, `text-default`); ключ не из их числа пропускается с сообщением.",
              "Цвета: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`/`rgba()`, `hsl()`/`hsla()`, а также `oklch()`, `color-mix()` и `transparent`.",
              "Неверная запись пропускается с сообщением; остальная тема загружается.",
              "Встроенные темы: `default`, `light`, `high-contrast` (каждый цвет текста контрастнее 7:1), `clearvision` (ClearVision от ClearVision Team, Apache-2.0: синий акцент и фоновая картинка по ссылке `https`), `system24` (system24 от refact0r, MIT: палитра и квадратные панели с тонкими рамками), четыре вкуса Catppuccin `catppuccin-latte`, `-frappe`, `-macchiato` и `-mocha` (с 1.3.9), `midnight` (Midnight от refact0r, MIT: палитра и с 1.2.0 раскладка через правила элементов: скруглённые острова, маленькая панель пользователя, точки кнопок окна; включайте при «Внешнем виде» Discord на «Тёмной») и `cyberpunk` (с 1.4.1, собственная тема PhoeCord: неоновые красные линии, голубой текст, жёлтые акценты, шрифт Rajdhani), а также `modern-glass` и `modern-glass-light` (с 1.4.4, собственная тема PhoeCord по мотивам Alexis Modern от AlexisJonsson и его Revamped-версии от hxntxihero, код не копировался: ровный фон, чат на скруглённой карточке, поле ввода-«таблетка», плавающая панель слева внизу; список серверов остаётся вертикальным, размытия нет; светлую включайте при «Внешнем виде» Discord на «Светлой»). С 1.0.5 High Contrast (чёрная) и Light (белая) закрашивают всё окно.",
              "Встроенные темы обновляются сами: если вышла новая версия темы и вы не правили файл, он заменяется при следующем запуске. Отредактированная вами тема остаётся как есть (чтобы получить новую, удалите свою копию или перенесите правки в новую тему).",
              "Каждая встроенная тема задаёт токены `background-base-low`, `background-base-lower`, `background-base-lowest`, `background-surface-high`, `text-default`, `text-muted`, `text-link`, `background-brand`, `status-online`, `status-warning`, `status-danger`, а также токены поля ввода, строк при наведении и выборе и панелей.",
              "Тема может и оформлять панели самого Discord CSS-правилами в таблице `[elements]` (селекторы по ID элемента, рамки, скругления, отступы, скрытые части, шрифты): [element-rules.md](" + DOCS + "/element-rules.md).",
            ] },
            { note: "В Phoenix правка `theme.toml` или выбор темы на странице **Темы** в настройках PhoeCord применяется без перезапуска." },
            { note: "ClientTheme (плагин, по умолчанию выключен) перекрашивает серые цвета клиента из одного цвета. С цветом по умолчанию он перекрашивает в серый и Nitro-тему цветов Discord: выключите ClientTheme, если пользуетесь ей." },
          ],
        },
      ],
    },
    {
      title: "Как это устроено",
      sections: [
        {
          id: "how-it-works",
          title: "Как это работает",
          blocks: [
            { p: "**Сетевой слой.** `phoecord launch` запускает локальный прокси на `127.0.0.1` и стартует Discord, направленный на него (`--proxy-server`). API- и Gateway-соединения Discord прокси завершает сам с сертификатом локального CA PhoeCord, передаёт цепочке плагинов как типизированные события и кодирует обратно. Всё остальное (CDN, медиа, голос, другие сайты) идёт через обычный туннель." },
            { p: "**Цепочка плагинов.** Каждый плагин подписывается на события (REST-запросы и ответы, Gateway-события, исходящие кадры, таймеры, клики в меню сообщения) и отвечает вердиктом: `Pass`, `Changed`, `Drop` или `Reply` (локальный ответ). Плагины могут и сами обращаться к Discord, как ваш клиент (`Host::rest`), с заголовком сессии, который хранится только в памяти." },
            { p: "**UI-слой.** В Windows `phoecord launch` запускает Phoenix и внедряет загрузчик (`version.dll` из папки `loader` PhoeCord), который перехватывает функции самого Phoenix. На сборках 2.0.x каждая цель находится структурно, по коду клиента, без таблицы сигнатур. Сеть остаётся за прокси: загрузчик умеет выполнять всю цепочку и **внутри процесса**, но сборки 2.0.x получают ответы Discord потоком, а его он не читает, поэтому они запускаются через прокси. На сборке, где PhoeCord не находит свои хуки, Phoenix запускается только с обходом, без плагинов, пока обновление PhoeCord её не поддержит. В Linux загрузчик это разделяемая библиотека (`libphoecord_loader.so`), которая подгружается через `LD_PRELOAD`; она перехватывает там UI, а сеть остаётся за прокси. В macOS (Apple Silicon) `phoecord launch` запускает переподписанную копию Phoenix с `libphoecord_loader.dylib`; сеть и там остаётся за прокси." },
            { p: "**Плагины как код.** Встроенные плагины это крейты Rust (`phoecord-plugins`); сторонние это WASM-компоненты по `wit/phoecord.wit`, работают под wasmtime в песочнице и загружаются, перезагружаются и выгружаются без перезапуска. Сломанная новая версия оставляет работать старую." },
            { p: "**Крейты.** `phoecord-core` (конфиг, типы API), `phoecord-proxy` (TLS, кодеки), `phoecord-transport`, `phoecord-plugins` (встроенные), `phoecord-plugin-runtime` (WASM), `phoecord-plugin-sdk` (+ макросы), `phoecord-loader` (часть внутри процесса), `phoecord-sigs` (локаторы), `phoecord-installer` и `-installer-gui`, `phoecord-catalog`, `phoecord-i18n`, `phoecord-cli`. Где что лежит: [CODE_MAP.md](" + DOCS + "/CODE_MAP.md); устройство: [ARCHITECTURE.md](" + DOCS + "/ARCHITECTURE.md)." },
          ],
        },
        {
          id: "security",
          title: "Модель безопасности",
          blocks: [
            {
              table: {
                head: ["", ""],
                rows: [
                  ["**Локальный CA**", "Создаётся на вашем компьютере при первом запуске; уникален для каждой установки; никуда не отправляется; срок жизни 10 лет; ограничением имён X.509 привязан к `discord.com`, `discordapp.com`, `discord.gg` и поддоменам. `ca.key` читается только владельцем"],
                  ["**Прокси**", "Принимает только `127.0.0.1`. Расшифровывает только API и Gateway Discord"],
                  ["**Ваша сессия**", "Заголовок `Authorization` хранится только в памяти, не записывается и не передаётся плагинам; сбрасывается через 30 минут простоя или при 401. Вызовы идут только на хост API Discord, который использует ваш клиент"],
                  ["**IPC-канал**", "Именованный канал Windows `\\\\.\\pipe\\phoecord-<SID>` принимает только вашего пользователя и только с этого компьютера; через него загрузчик читает и меняет ключи `[loader]`, нажимает пункты меню и кнопки в окнах плагинов и читает то, что плагины показывают на экране (профили, число участников, отметки MessageLogger). Прочитать токен через него нельзя. Подробнее: [SECURITY.md](" + REPO + "/blob/main/SECURITY.md)"],
                  ["**WASM-плагины**", "Без файлов, сети и процесса; только права из `plugin.toml` (по умолчанию никаких); лимит времени на событие 50 мс мягкий / 1 с жёсткий и 32 МиБ памяти"],
                  ["**Обновления**", "Только опубликованные релизы, только если `SHA256SUMS` подписан офлайн-ключом minisign PhoeCord для именно этой версии и SHA-256 установщика совпадает. CI ключа не видит"],
                  ["**Телеметрия**", "Нет"],
                ],
              },
            },
            { p: "Убрать CA: `phoecord untrust`, затем удалить папку данных. Утёкший `ca.key` угрожал бы только доменам Discord. Подробнее: [SECURITY.md](" + REPO + "/blob/main/SECURITY.md) (там же аудит безопасности)." },
            { note: "Нашли уязвимость или утечку? Сообщите приватно личным сообщением `nandak070` в Discord, не в публичном issue." },
          ],
        },
        {
          id: "data",
          title: "Какие файлы создаёт PhoeCord",
          blocks: [
            { p: "`phoecord paths` покажет точные папки в вашей системе. В папке данных:" },
            {
              table: {
                head: ["Файл", "Что это"],
                rows: [
                  ["`config.toml`", "Ваши настройки. При удалении сохраняется"],
                  ["`ca.pem`, `ca.key`", "Локальный центр сертификации и его ключ (только для владельца)"],
                  ["`plugins/<id>/`", "Установленные пакеты сторонних плагинов. При удалении сохраняются"],
                  ["`install.log`", "Каждый шаг `setup`, чтобы `uninstall` мог его отменить; неудавшиеся шаги хранятся, пока не выполнятся"],
                  ["`phoecord.log`, `launch.log`, `loader.log`", "Что делали прокси, запуск и загрузчик (в Windows `loader.log` лежит в `%LOCALAPPDATA%\\PhoeCord`)"],
                  ["`themes/`", "Файлы тем; сюда PhoeCord кладёт и обновляет встроенные"],
                  ["`updates/state.json`", "Состояние проверки обновлений (`last_check`, `pending`, `applied`, `error`)"],
                  ["`phoenix-check.json`", "Кэш результата проверки сборки Phoenix"],
                  ["`signatures/`", "Необязательные более новые таблицы сигнатур, заменяющие встроенные"],
                  ["`dev-token`", "Токен для `phoecord dev console`, новый при каждом запуске прокси"],
                ],
              },
            },
            { p: "`phoecord uninstall` также удаляет то, что работающий PhoeCord оставил в папке данных (токен разработчика, свои логи, состояние обновлений со скачанным установщиком, сборки Discord, ждущие установки, в macOS свою копию Discord, отметку онбординга). `config.toml`, темы и пакеты плагинов остаются." },
          ],
        },
      ],
    },
    {
      title: "Если что-то не так",
      sections: [
        {
          id: "troubleshooting",
          title: "Решение проблем",
          blocks: [
            { p: "**Первые две минуты:**" },
            { code: "phoecord selftest     # REST + Gateway на настоящем Discord, без входа\nphoecord paths        # где конфиг, CA и плагины\nphoecord plugins      # какие плагины включены\nPHOECORD_LOG=phoecord=debug phoecord run   # подробнее в лог" },
            { p: "В логе ищите `refused a connection`, `gateway:`, `config not reloaded`, `no certificate for`, ошибки TLS (`UnknownIssuer`, `BadCertificate`) и паники." },
            {
              table: {
                head: ["Симптом", "Что делать"],
                rows: [
                  ["Discord вечно «подключается»", "Работает ли прокси? Свободен ли порт (`listen`)? Запускайте через `phoecord launch`"],
                  ["Ошибки сертификата / TLS", "`phoecord trust`, затем перезапустите Discord. Linux: поставьте NSS `certutil`; у Flatpak и Snap свои базы NSS"],
                  ["В браузере работает, в приложении нет", "Приложение запущено без прокси: закройте его полностью и используйте `phoecord launch`"],
                  ["Ломается после включения плагина", "`phoecord disable <id>`, воспроизведите, приложите отладочный лог к issue"],
                  ["Плагин Gateway ничего не делает", "Перезапустите Discord, чтобы он переподключился (Ctrl+R в Windows)"],
                  ["Изменение конфига не применилось", "`config not reloaded` в логе значит ошибку в TOML"],
                  ["Загрузчик пропал после обновления Discord (Electron-Discord, Windows)", "Discord переехал в новую папку `app-x.y.z`. Запустите через `phoecord launch`: он сначала скопирует `version.dll`. Если старая DLL занята, полностью закройте Discord"],
                  ["«belongs to another program»", "Другая программа положила свой `version.dll`. Удалите или переименуйте его, затем `phoecord launch`. PhoeCord никогда не перезаписывает файл, который не писал сам"],
                  ["Загрузчик не достучался до прокси", "`loader.log`: `ipc: no proxy reachable`: клиент запущен без `phoecord run`/`launch`. Это безвредно; запускайте через `phoecord launch`"],
                  ["Клиент падает при запуске с загрузчиком", "Запустите его один раз командой `phoecord launch --channel phoenix --gate-only` и сообщите об ошибке с версией клиента и `loader.log`"],
                  ["Порт занят другой программой", "Измените `listen` в `config.toml`"],
                  ["Discord открывается с экраном «No Access»", "На Stable 2.0.101989 это исправлено в 1.4.0: обновите PhoeCord и запускайте Discord ярлыком **Discord Phoenix (PhoeCord)**. Если осталось, пришлите `loader.log` (см. «Собрать логи» ниже)"],
                  ["Ярлык ничего не открывает (Windows)", "С 1.4.4 появляется сообщение, почему (ошибка в `config.toml`, занят порт, нет Discord) и где лог. Если сообщения нет, посмотрите `phoecord.log`"],
                  ["На новые сообщения нет уведомления и звука (Windows)", "Исправлено в 1.4.4 для аккаунтов, которым Discord не открыл Phoenix: обновите PhoeCord и перезапустите Discord. Если не помогло, пришлите строку `message_alerts:` из `loader.log`"],
                  ["Ярлык на рабочем столе возвращается", "Выключите **Держать ярлык на рабочем столе** в настройках окна PhoeCord (Windows). С 1.4.0 обновления и установка Phoenix это учитывают; ярлык в меню «Пуск» остаётся"],
                  ["Нужны логи для отчёта об ошибке", "Нажмите **Собрать логи** в окне PhoeCord (Windows и macOS): один zip в «Загрузках» с логами PhoeCord и, в Windows, самого Discord Phoenix, токены, куки, почты и телефоны скрыты. Проверьте его перед отправкой"],
                  ["Phoenix показывает «This app isn't available for your account»", "Phoenix запущен без PhoeCord: запустите его из окна PhoeCord или ярлыком **Discord Phoenix (PhoeCord)**"],
                  ["Приложение предлагает **Обновить до …**", "Вышла сборка новее: нажмите или просто откройте Discord, он скачает её в фоне"],
                  ["Новая сборка Discord открывается без плагинов", "Так и задумано, когда сборка не проходит проверку PhoeCord (сборка новее поддерживаемых Stable и Canary): она запускается только с обходом, пока PhoeCord не обновится"],
                  ["Phoenix: клик по участнику в списке ничего не делает", "Это ошибка самого клиента, так и при запуске только с обходом: кликните по автору сообщения или откройте ЛС"],
                ],
              },
            },
            { p: "**Phoenix in-process.** Локальные ответы, отбрасывание и изменение исходящего кадра gateway, `Host::rest` / `Host::fetch` и полный `READY` работают внутри процесса. Кадры gateway, которые плагин ставит в очередь сам (вне кадра клиента), там пока теряются; если это важно, запускайте с `--transport proxy`. Каждый хук пишет в лог первый вызов, поэтому хук, который встал, но не увидел трафика, легко заметить." },
            { p: "**Сеть с блокировкой.** PhoeCord умеет сам искать путь: [Сети с блокировкой](#bypass). **Свой VPN или zapret.** Укажите `upstream = \"socks5://127.0.0.1:1080\"` в `config.toml` и проверьте `phoecord selftest`." },
            { p: "**macOS.** «Повреждено и не может быть открыто»: «Системные настройки», «Конфиденциальность и безопасность», **Всё равно открыть**, либо `xattr -dr com.apple.quarantine /Applications/PhoeCord.app`." },
            { p: "**Антивирус / SmartScreen.** Сверьте хэш с `SHA256SUMS`. Если он совпал, а Defender помещает `version.dll` в карантин, это ложное срабатывание: сообщите нам релиз и название детекта в [Discord](" + DC + ")." },
            { p: "**Обновление отклонено.** Сообщения вроде «does not match its line in SHA256SUMS» или «does not verify with PhoeCord's key» означают, что ничего не установлено. Выполните `phoecord upgrade` ещё раз; если сообщение про подпись повторяется, сразу сообщите приватно." },
            { p: "**Удалить всё вручную** (программы уже нет): уберите сертификат «PhoeCord local CA (this computer only)» средствами ОС и удалите `~/Library/LaunchAgents/dev.phoecord.proxy.plist` (macOS) или `~/.config/systemd/user/phoecord.service` (Linux). Подозреваете утечку? `phoecord untrust`, удалите папку данных, сообщите приватно." },
            { p: "Полный runbook: [RUNBOOK.md](" + DOCS + "/RUNBOOK.md)." },
          ],
        },
      ],
    },
    {
      title: "Разработчикам",
      sections: [
        {
          id: "plugin-dev",
          title: "Пишем плагин",
          blocks: [
            { p: "Сторонний плагин это один **WASM-компонент**, собранный по `wit/phoecord.wit` (world `plugin`, пакет `phoecord:plugin@1.0.0`), и `plugin.toml` рядом, в `plugins/<id>/` папки данных. Plugin API **заморожен на v1**: плагин, собранный сегодня, продолжит загружаться во всех следующих 1.x." },
            { code: "my_plugin/\n├── plugin.toml        # id, api = 1, events, rights, fetch hosts, [[menu]], [[setting]]\n├── plugin.wasm        # компонент\n└── i18n/              # необязательно: en, ru, pl, es\n    ├── en.ftl\n    └── ru.ftl" },
            { ul: [
              "Компонент экспортирует `manifest()`, `wants(kind)` и `on-event(event)`; на каждое событие вы отвечаете `Pass`, `Changed`, `Drop` или `Reply`.",
              "В нём нет сокетов, файлов, часов и WASI. Всё идёт через интерфейс `host`, и каждый вызов требует **права** (right), перечисленного в `plugin.toml`.",
              "Пользователь видит события и права и подтверждает перед установкой. Просите минимум.",
              "Никогда не пишите в лог текст сообщений и то, что набрал пользователь; не логируйте `request_query()`.",
            ] },
            {
              table: {
                head: ["", "Rust", "TypeScript"],
                rows: [
                  ["Инструменты", "`phoecord-plugin-sdk`, `#[phoecord::plugin]`, цель `wasm32-wasip2`", "componentize-js с `jco`, `tsc`, esbuild"],
                  ["Размер", "десятки килобайт", "около 12 МБ (внутри движок JavaScript)"],
                  ["Время загрузки", "заметно меньше секунды", "около 17 с на загрузку в релизной сборке"],
                  ["Шаблон", "`examples/hello-plugin`", "`examples/hello-plugin-ts`"],
                ],
              },
            },
            { p: "Разрабатывайте с `phoecord dev console` (живые логи плагинов, события, вердикты и тайминги; включение, перезагрузка, повтор) и `phoecord dev watch` (пересборка при изменении и горячая перезагрузка). Ставьте сборку командой `phoecord install`. Руководства: [быстрый старт](" + DOCS + "/plugins/quick-start.md), [события](" + DOCS + "/plugins/events.md), [права](" + DOCS + "/plugins/rights.md), [публикация](" + DOCS + "/plugins/publishing.md), [локализация](" + DOCS + "/plugins/localization.md), [темы](" + DOCS + "/plugins/themes.md)." },
          ],
        },
        {
          id: "events",
          title: "События и вердикты",
          blocks: [
            { ul: [
              "События **REST** (запрос и ответ): фильтр `\"METHOD route\"` (с пробелом), например `\"POST /channels/*/messages\"`.",
              "События **Gateway** (входящие) и исходящие кадры, а также `PHOECORD_LOCAL_DELETE` (ваши собственные удаления сообщений, до подтверждения Discord) и `PHOECORD_TIMER`.",
              "**События UI**: `ui:menu_action`, `ui:user_menu_action`, `ui:channel_menu_action`, `ui:server_menu_action` приходят, когда в контекстном меню Phoenix нажат пункт `[[menu]]` плагина; `ui:chat_bar_action`, `ui:server_list_action`, `ui:title_bar_action`, `ui:settings_page_action` и `ui:shortcut_action` приходят от его кнопок, страницы настроек и клавиш; `ui:modal_field`, `ui:modal_action`, `ui:modal_closed` приходят от окна, которое встроенный плагин открыл через `Host::open_modal` (WASM-пакеты пока не могут открывать окна). Все они требуют Discord Phoenix.",
              "Сообщения, отправленные или изменённые с файлами (`multipart/form-data`), доходят до плагинов с `payload_json` в качестве тела.",
            ] },
            {
              table: {
                head: ["Вердикт", "Действие"],
                rows: [
                  ["`Pass`", "Оставить как есть"],
                  ["`Changed`", "Заменить тело или данные своими"],
                  ["`Drop`", "Не пересылать"],
                  ["`Reply`", "Ответить локально, не доходя до Discord (например, команда `/phoecord`)"],
                ],
              },
            },
            { p: "Что несёт каждое событие и какие вердикты оно принимает: [events.md](" + DOCS + "/plugins/events.md)." },
          ],
        },
        {
          id: "rights",
          title: "Права и лимиты",
          blocks: [
            { p: "Вызов без своего права возвращает плагину ошибку. Типичные права: читать или менять события, вызывать API Discord от имени пользователя (`rest`), отправлять кадры (`emit_send`), запрашивать внешние разрешённые хосты (`fetch` со списком хостов), таймеры и настройки. Точная таблица с методами `Host` за каждым правом лежит в [rights.md](" + DOCS + "/plugins/rights.md)." },
            { ul: [
              "Время: мягкий лимит 50 мс со штрафными баллами, жёсткий 1 с на событие. Плагин, который выбил лимит или упал, отключается, а лог называет его.",
              "Память: 32 МиБ.",
              "Внешние запросы идут только на хосты из списка `fetch` плагина; сессия пользователя никогда не прикладывается.",
              "`rest` и `emit_send` действуют от имени пользователя: укажите это в описании, если из-за них аккаунт могут пометить.",
            ] },
          ],
        },
        {
          id: "publishing",
          title: "Публикация",
          blocks: [
            { ul: [
              "Разложите пакет как показано выше, заполните `plugin.toml` и версионируйте по SemVer. Заморозка v1 означает только добавляющие изменения.",
              "Описывайте настройки через `[[setting]]` (виды: bool, number, text, choice, list), чтобы страница «Плагины» PhoeCord могла их нарисовать; подписи пунктов меню и настроек кладите в `i18n/<lang>.ftl`.",
              "Пользователи ставят командой `phoecord install <id>` (каталог) или `phoecord install <https://...zip>`; `phoecord catalog` показывает доступное, `phoecord update` обновляет.",
              "Каталог сообщества: `catalog/plugins.json` в репозитории. При проверке смотрят на запрошенные права.",
              "Лицензия: ваш плагин может быть под любой лицензией; SDK, `wit/` и шаблоны под MIT.",
            ] },
          ],
        },
        {
          id: "porting",
          title: "Порт плагина Vencord",
          blocks: [
            { p: "Чтобы встроить плагин в сам PhoeCord как нативный на Rust (`crates/phoecord-plugins/`), следуйте [PORTING_PLUGINS.md](" + DOCS + "/PORTING_PLUGINS.md). Оба проекта под GPL-3.0-or-later, поэтому код Vencord можно адаптировать с указанием авторства. Каждый плагин сопоставлен в [PLUGINS.md](" + DOCS + "/PLUGINS.md): название, слой (сеть, UI, тема), целевая версия и статус." },
          ],
        },
        {
          id: "build",
          title: "Сборка из исходников",
          blocks: [
            { code: "git clone https://github.com/nanda070/phoecord && cd phoecord\ncargo run                       # Rust 1.88+\nbash scripts/check.sh           # все проверки\n# Windows: powershell -File scripts/check.ps1" },
            { p: "**Intel Mac:** в релизах с 0.10.1 нет сборки для Intel. Соберите сами командами выше; цель `x86_64-apple-darwin` по-прежнему компилируется." },
            { p: "Сайт это проект Astro в `site/`: там `npm ci`, `npm test`, `npm run build`." },
          ],
        },
        {
          id: "contributing",
          title: "Вклад и управление проектом",
          blocks: [
            { ul: [
              "Работайте через ветки и pull request'ы: [CONTRIBUTING.md](" + REPO + "/blob/main/CONTRIBUTING.md). Плагины, тесты, фикстуры, документация и исследования открыты для всех.",
              "Каждый pull request назначается на Nanda070 и проходит его проверку. Изменения в CA, TLS, хранилищах доверия, прокси и загрузчике всегда требуют проверки владельца.",
              "Спорные технические вопросы решает руководитель проекта и записывает как решение в [DECISIONS.md](" + DOCS + "/DECISIONS.md).",
              "Ошибки и идеи: [Issues](" + REPO + "/issues). Уязвимости и утечки: только приватно.",
              "Правила для людей и ИИ-агентов: [AGENTS.md](" + DOCS + "/AGENTS.md).",
            ] },
          ],
        },
        {
          id: "releases",
          title: "Как выходят релизы",
          blocks: [
            { ol: [
              "Версия повышается в `[workspace.package]` в `Cargo.toml`, в `docs/CHANGELOG.md` появляется раздел `## [<версия>]`, а в `docs/releases/<версия>.md` короткое описание для релиза.",
              "Ставится тег `v<версия>`. Тег с `-` (например, `v0.5.0-rc.1`) считается пре-релизом. Участники теги `v*` не пушат.",
              "CI собирает CLI для Linux, Windows и macOS (с 0.10.1 только Apple Silicon), загрузчик и установщики (`.exe`, `.dmg`, `.deb`, `.rpm`), пишет один `SHA256SUMS` и оставляет **черновик** релиза.",
              "`scripts/sign-release.ps1 -Tag v<версия>` проверяет каждый файл, подписывает `SHA256SUMS` офлайн-ключом minisign, загружает `SHA256SUMS.minisig` и публикует.",
              "При публикации релиза в Discord сообщества уходит короткое обновление: что изменилось и ссылка на скачивание.",
              "Установленные копии проверяют новый релиз не чаще раза в час, скачивают его и ставят при следующем запуске через PhoeCord или его ярлык (фоновый прокси тоже ставит его, когда Discord закрыт).",
            ] },
          ],
        },
        {
          id: "glossary",
          title: "Глоссарий",
          blocks: [
            {
              table: {
                head: ["Термин", "Значение"],
                rows: [
                  ["Phoenix", "Новый нативный клиент Discord для компьютера (Rust, GPUI)"],
                  ["Electron-клиент", "Нынешние Discord Stable, PTB и Canary"],
                  ["CA", "Центр сертификации: здесь собственный, локальный PhoeCord, ограниченный доменами Discord"],
                  ["Прокси", "Локальная программа между вашим клиентом и Discord"],
                  ["Загрузчик", "Часть UI-слоя внутри процесса: `version.dll` в Windows, `libphoecord_loader.so` в Linux, `libphoecord_loader.dylib` в macOS"],
                  ["Транспорт", "Способ, которым PhoeCord достаёт трафик: через прокси или внутри процесса"],
                  ["Сигнатура", "Байтовый шаблон, находящий функцию в конкретной сборке Phoenix (таблицы `signatures/`; сборкам 2.0.x они не нужны)"],
                  ["Локатор", "Код, который находит функцию в сборке Phoenix по коду самого клиента (структурно), без таблицы для каждой сборки"],
                  ["Только обход (gate-only)", "Phoenix, запущенный без плагинов и хуков, на сборке, которую PhoeCord пока не поддерживает"],
                  ["Gateway", "Постоянное WebSocket-соединение Discord"],
                  ["REST", "HTTP API Discord"],
                  ["Вердикт", "Ответ плагина на событие: Pass, Changed, Drop, Reply"],
                  ["Право (right)", "Разрешение, которое WASM-плагин объявляет в `plugin.toml`"],
                  ["WIT / WASM", "Язык интерфейсов и бинарный формат сторонних плагинов"],
                  ["Фаза 2", "Работа, которая привела к 1.0 в Phoenix: транспорт внутри процесса, темы, страницы настроек, экранные плагины"],
                ],
              },
            },
          ],
        },
      ],
    },
  ],
};
