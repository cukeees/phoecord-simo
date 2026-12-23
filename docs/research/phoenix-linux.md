# Discord Phoenix on Linux: reconnaissance (task 3.4.1)

Checked against: the Linux build of **Stable 2.0.101321** (the same version PhoeCord supports fully on Windows), downloaded from Discord's own manifest on 2026-12-11 and read offline on Windows with `llvm-objdump`, a string search and `phoecord sigs` (3.4.2); and one live run on an Arch Linux VM (Xfce on X11, linux-zen 7.3.8, Linux Discord 1.0.174 from the official Arch package) on 2026-12-11, whose snapshot (data folders, the process's mapped libraries, its environment and sockets) the coordinator took and keeps outside the repository. Nothing here is disassembly or a Discord binary; addresses are left out, as in [`phoenix-recon.md`](phoenix-recon.md) (Windows, stage 2.1).

**What could not be found statically** is marked *not known* below and listed again at the end: those are the VM tests still to run.

## Download

Discord's manifest serves the Linux build without signing in, through the same endpoint PhoeCord already reads for Windows (`crates/phoecord-installer/src/discord_build.rs`: `latest_url`, `latest`, `stage`), with `platform=linux`:

```
https://discord.com/api/updates/distributions/phoenix/manifests/latest?channel=<channel>&platform=linux&arch=x64
```

| Channel | `full.host_version` on 2026-12-11 |
|:---|:---|
| `stable` | 2.0.101321 |
| `ptb` | 2.0.101304 |
| `canary` | 2.0.101441 |
| `development` | 2.0.101081 |

`arch=arm64` with `platform=linux` answers `Invalid combination of channel, platform, arch`: there is **no Linux arm64 build**. The answer has the same shape as on Windows (`full.url`, `full.package_sha256`, `deltas[]` from older versions), and `full.url` is `https://stable.dl2.discordapp.net/distro/phoenix/stable/linux/x64/2.0.101321/full.distro`. The Stable package is 319,987,307 bytes and matched its `package_sha256`.

The package is the same format as on Windows: a brotli-compressed tar with `delta_manifest.json` (a SHA-256 per file) and the build under `files/`. It holds **no symbolic links and no hard links**, only regular files and folders, so `discord_build::unpack` (which refuses anything else) unpacks it as it is. It does not keep the Unix mode on disk by itself: the tar's modes are `0755` for `Discord`, `bin/discord-phoenix` and the helpers under `lib/discord-phoenix/`, and an installer on Linux (3.4.5) has to set them, or the build does not start.

**For 3.4.5:** `latest_url` hard-codes `platform=win`. A `platform` parameter (`win`, `linux`) is the only change the download needs; this PR leaves `discord_build.rs` alone, since the installer agent owns it.

## Package layout

What `files/` unpacks to (sizes for 2.0.101321):

| Path | What |
|:---|:---|
| `Discord` | 58-byte `sh` script: `exec "$(dirname "$0")/bin/discord-phoenix" "$@"` |
| `discord-packaging.json` | `{"bundle_id": null, "channel": "stable", "helpers": [], "platform": "linux", "preserved": {}, "runtime_executable": "Discord", "version": 2}` |
| `bin/discord-phoenix` | the client, ELF x86-64 PIE, 416,375,536 bytes (397 MiB) |
| `lib/discord-phoenix/` | `libdiscord_media_core.so` (112 MB, voice and video), `discord_media`, `discord-desktop-crash-handler`, `discord-openh264-helper`, `video-codec-probe`, five Krisp models (`*.kef`) |
| `lib/discord-phoenix/modules/discord_cef-0/discord_cef/` | a whole CEF (Chromium) runtime: `libcef.so` (277 MB), `discord-phoenix-cef-helper`, `libffmpeg.so`, `libvulkan.so.1`, `libvk_swiftshader.so`, `.pak` resources and locales |
| `share/doc/discord-phoenix/ThirdPartyNotices.html` | licences |

`bin/extensions/`, seen in a tester's install, is not in the package: the client makes it when it runs.

## Install paths and the launcher

The live run and a tester's Arch install agree: **Linux uses the same new launcher layout as Windows**, under `~/.config/discord/` (`$XDG_CONFIG_HOME/discord`) for Stable:

| Path | What |
|:---|:---|
| `~/.config/discord/app-1.0.174/`, `1.0.174/` | the Electron client the official package installs |
| `~/.config/discord/Discord` | a symbolic link to `app-1.0.174/Discord` |
| `~/.config/discord/install-state/`, `installer.db`, `updater_launcher.log`, `bootstrap.log` | the launcher's own state |
| `~/.config/discord/phoenix-2.0.101321/` | the Phoenix build (the package's `files/`), one folder per version |
| `~/.config/discord/phoenix/` | **Phoenix's data**: `accounts/`, `accounts.json`, `session.json`, `app.lock`, `app.port`, `boot-state`, `device_prefs.json`, `crashes/`, `logs/`, `store/`, `media/`, `modules/`, `openh264/`, `voice-data/`, `voice-logs/`, `games/`, `hw-caps-v1.json`, `perf-run.json`, `blocked_domains.bin`, `electron-sync/` |

That is Windows' `%APPDATA%\discord\phoenix` and `phoenix-<version>` beside the Electron app, one to one. The other channels use the folder names the binary lists for them: `discordptb`, `discordcanary`, `discorddevelopment` (with the display names `Discord PTB`, `Discord Canary`, `Discord Development`); they were not seen installed.

Strings in the client show how it finds its folders and its launcher: `XDG_CONFIG_HOME` (falling back to `HOME`: "no XDG_CONFIG_HOME or HOME"), `XDG_DATA_HOME`/`XDG_DATA_DIRS` with `icons/hicolor/<size>` (for its icon), `XDG_RUNTIME_DIR` (sockets), `DISCORD_LAUNCHER_PATH`, `launcher.conf`, `launcher_settings.toml` and `boot-state` (the updater's `launcher_settings.rs` and the platform's `boot_state.rs` are in its source paths), and "an installed launcher is too old to start the selected client". A `.desktop` string is there; which `.desktop` file the official package or the launcher writes for Phoenix was not seen (*not known*).

**Early access.** The VM's account has no Phoenix page in Linux Discord 1.0.174's settings: early access through the launcher is not open to every account on Linux. **PhoeCord will often have to install Phoenix itself on Linux** (download as above, unpack to `~/.config/discord/phoenix-<version>/`, set the modes), which is what 3.4.5's `phoecord phoenix install` does on Windows already.

## System dependencies

`DT_NEEDED` of `bin/discord-phoenix` (its whole dynamic section), with `RUNPATH $ORIGIN/../lib/discord-phoenix`:

```
libxkbcommon.so.0
libxkbcommon-x11.so.0
libm.so.6
libstdc++.so.6
libgcc_s.so.1
libc.so.6
ld-linux-x86-64.so.2
```

Symbol versions ask for up to `GLIBC_2.35` (`libm`) and `GLIBCXX_3.4.x`. No OpenSSL, no X11 or Wayland library is linked: those are opened at run time.

**`libxkbcommon-x11.so.0` is not bundled and is missing on a plain Arch + Xfce install**: there Phoenix does not start (`error while loading shared libraries: libxkbcommon-x11.so.0: cannot open shared object file`) until `pacman -S libxkbcommon-x11`. Debian and Ubuntu ship it as `libxkbcommon-x11-0`, Fedora as `libxkbcommon-x11`. The installer should check for it (and for `libxkbcommon.so.0`) before it starts a build.

Opened at run time (from the client's strings and the live process's mapped libraries): `libwayland-client.so.0` (loaded even on X11), `libwayland-egl.so`, `libEGL.so.1` (Mesa on the VM), `libvulkan.so.1`, `libxcb.so.1` and its extensions, `libX11`, `libfontconfig.so.1`, `libfreetype`, `libpulse` (voice), `libpipewire-0.3.so.0` (optional: without it, "Go Live's PipeWire capture … and libcamera cameras are unavailable, cameras use V4L2 and voice audio uses PulseAudio"), `libgbm.so.1`, `libva.so.2`, `libva-drm.so.2`, `libnss3`, `libnspr4`, `libatk-bridge-2.0`, `libcups.so.2` (the last four for CEF; "Some features are off because their libraries aren't installed: {list}"). It says it draws with Vulkan ("Discord draws with Vulkan. Install your graphics card's Vulkan driver…", `wgpu_hal`'s Vulkan and GLES back ends are both in it); on the VM `libvulkan` was not among the mapped libraries while `libEGL_mesa` and Mesa's Gallium driver were, so it ran on GL there (*not known* whether that is its fallback or the VM's driver).

## The binary

- **ELF64 x86-64, PIE** linked at 0, `/lib64/ld-linux-x86-64.so.2`, GNU build ID present, `.gnu_debuglink` to `discord-desktop.debug` (the debug file is not shipped). Built by **rustc 1.102.0-nightly (2026-11-24)**, clang 20.1.2 for its C and C++ parts, linked by **LLD 23.1.6**.
- **Stripped**: no `.symtab`. The dynamic symbol table holds only imports (glibc, libstdc++, libgcc's unwinder, FreeType) and a handful of exports (`OPENSSL_memory_alloc`/`free`/`get_size`/`realloc`, the hooks BoringSSL's allocator calls, so a BoringSSL is linked in for something; the TLS of HTTP is rustls, below).
- **Sections** (in load order): `.rodata` 86 MB, `.gcc_except_table` 14 MB, `.eh_frame_hdr` 6.4 MB, `.eh_frame` 47 MB, `.text` 223 MB, `.plt`, `.tdata`/`.tbss`, `.data.rel.ro` 10 MB, `.got` 3.5 MB, `.got.plt`, `.data` 0.8 MB, `.bss`. Four `PT_LOAD` segments: read-only (headers to `.eh_frame`), executable (`.text` to `.plt`), RELRO (`.tdata` to `.got.plt`) and read-write (`.data`, `.bss`). `.rela.dyn` holds about a million `R_X86_64_RELATIVE` relocations.
- **Function table**: `.eh_frame_hdr`'s binary-search table bounds every function, as `.pdata` does on Windows; the cleanup code after a panic (landing pads, from the LSDA in `.gcc_except_table`) lies *inside* a function's range, where Windows keeps it in separate funclets.
- **Calls through the GOT**: code calls most functions of the binary itself through `call [rip + GOT slot]`, and loads a function's address into a register from the GOT to call it in a loop (`mov rbp, [rip + slot]; … call rbp`). The 3.5 MB `.got` is that.
- **Source paths** survive in panic locations, as on Windows: Bazel's `external/+desktop_crates+ld_desktop_crates__<crate>-<version>/src/…` for crates.io crates and `external/+desktop_crates+ld_desktop_src/misc/incubator/libdiscord/…` for Discord's own (`crates/gateway/src/transport.rs`, `desktop/discord-desktop-updater/src/launcher_settings.rs`, …). Type names (`discord_desktop_chat::chat::pane::ChatPaneView`, `gpui_linux::linux::wayland::client::…`) are in it too.

## TLS and the certificate store

HTTP is **reqwest 0.12.28 and 0.13.5 over hyper 1 / hyper-util 0.1.21, h2 0.4.20 and quinn 0.11.9 (QUIC)**, TLS is **rustls 0.23.46** with **rustls-webpki 0.103.16** and **rustls-platform-verifier 0.7.1**, the same stack as on Windows. On Linux the platform verifier (its `verification/others.rs` is in the binary) checks against the **system's CA store, loaded the way `rustls-native-certs` loads it**: `SSL_CERT_FILE` and `SSL_CERT_DIR` first, then the usual places (`/etc/ssl/certs/ca-certificates.crt`, `/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem`, `/etc/ssl/ca-bundle.pem`, `/etc/pki/tls/cacert.pem`, `/etc/ssl/cert.pem`, `/etc/ssl/certs`, `/etc/pki/tls/certs`, …). No bundled root list (`webpki-roots`) was found.

What that means for the proxy: PhoeCord's CA is trusted when it is in the system store (`update-ca-certificates`, `update-ca-trust`, `trust anchor`), **or without root** when `phoecord launch` sets `SSL_CERT_FILE` to a bundle of the system's roots plus PhoeCord's CA. With `rustls-native-certs`' rules `SSL_CERT_FILE` replaces the system store rather than adding to it, so the bundle must hold both (rustls-platform-verifier's `others.rs` calls `rustls_native_certs::load_native_certs`, which keeps that rule; not seen with the real client yet). `launch` does this: `trust::client_bundle`, `ca-bundle.pem`.

## Proxy

The client has the same strings as the Windows build in the same order: Chromium-style switches `--proxy-server`, `--no-proxy-server`, `--proxy-bypass-list`, `--proxy-pac-url`, then `auto_proxy`, `all_proxy`, `http_proxy`, `https_proxy`, `SOCKS_VERSION`, `SOCKS_SERVER`, and reqwest's `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`. On Windows (stage 2.1.3) `HTTPS_PROXY`, `HTTP_PROXY` and `ALL_PROXY` were ignored and `--proxy-server` was honoured for every TCP connection; the code is the same, so the same is expected on Linux, and the lowercase names (which Linux tools use) are read where the system proxy is (*not known* whether Linux reads them for the HTTP client or for CEF only). On the VM no proxy variable was set and every connection went straight to Discord on port 443 (Cloudflare and Google Cloud addresses).

**For 3.4.3/3.4.5:** pass `--proxy-server=http://<listen>` as on Windows, and set `HTTPS_PROXY`/`https_proxy` too until the VM test says which one counts. Phoenix keeps one instance there as well (`app.lock`, "single instance: another instance runs and didn't take this launch; exiting"), so a running Phoenix has to be quit before a proxied launch. QUIC (quinn) would not go through an HTTP proxy.

## X11 and Wayland

GPUI's Linux platform (`gpui_linux::linux::{x11, wayland}`) is in the binary, with both back ends: X11 over `x11rb`'s XCB connection (XInput, XKB, XDND, `_NET_*`/`_GTK_*` hints, `GPUI_X11_SCALE_FACTOR`), and Wayland over `calloop-wayland-source` (`zwlr_layer_shell_v1`, `wp_fifo_manager_v1`, `ext-background-effect`, `kde-blur`, HDR image descriptions, xdg-activation tokens, the file transfer portal). It needs `WAYLAND_DISPLAY` or `DISPLAY` ("neither WAYLAND_DISPLAY nor DISPLAY is set"). Desktop integration goes through D-Bus and portals: `org.freedesktop.portal.*` (file picker, GlobalShortcuts), `org.freedesktop.Notifications`, `org.freedesktop.Secret` (the login is kept in the system keychain; without one "your login isn't saved"), `org.freedesktop.UPower`, KWin scripting for the game overlay, gamescope and the Steam Deck. On the VM the session was X11 (`XDG_SESSION_TYPE=x11`, `DISPLAY=:0.0`) and it ran on X11. Which back end it picks when both are there (`WAYLAND_DISPLAY` and `DISPLAY` under XWayland) is *not known*.

## Compared with Windows

| | Windows 2.0.101321 | Linux 2.0.101321 |
|:---|:---|:---|
| Download | manifest, `platform=win`, `arch=x64`/`arm64` | manifest, `platform=linux`, `arch=x64` only |
| Build folder | `%LOCALAPPDATA%\Discord\phoenix-<version>\Discord.exe` | `~/.config/discord/phoenix-<version>/bin/discord-phoenix` (started by `Discord`) |
| Data | `…\Discord\phoenix` | `~/.config/discord/phoenix` |
| Binary | PE32+, `.pdata`, Control Flow Guard, calls through the IAT and CFG's dispatch | ELF PIE at 0, `.eh_frame_hdr`, calls through the GOT, landing pads inside functions |
| Calling convention | Win64: `rcx, rdx, r8, r9`, then the stack past 32 bytes of shadow space, `rbp` a frame pointer | System V: `rdi, rsi, rdx, rcx, r8, r9`, then the stack (`push`), no shadow space, no frame pointer |
| TLS roots | Windows' certificate store | `SSL_CERT_FILE`/`SSL_CERT_DIR`, then the distribution's bundle |
| Proxy | `--proxy-server` honoured, `HTTPS_PROXY` ignored (2.1.3) | same strings; expected the same |
| Window system | Win32, Direct3D 11/12 | X11 or Wayland, Vulkan or GLES |

## The structural locators on the Linux binary (task 3.4.2)

`phoecord sigs bin/discord-phoenix` reads the ELF with the System V convention since 3.4.2 and finds **107 of the 111** structural locators the Windows build passes (the Windows-only "Windows restart" row is replaced by "va scaler lookup", which only an ELF build has), and **53 of the 70** signature-table names found structurally (65 on Windows). Every target a full start rests on (`Targets::core_found`: the HTTP transport and its layouts, the host allocator, the gateway's inflater, frame handler, encoder and `send_text`, `frame_schedule` and `App::notify`, `ClientState`, the switch row and settings page layouts) is found, as are the GPUI builders, the settings sidebar's rows and click closure, `overlay_render` and the Mana theme.

On Stable 2.0.101989 (2026-12-22, #1216) it finds **297 of 309** needed targets. What still misses there, and why:

| Locator | Why |
|:---|:---|
| `settings_sidebar_list` | the render makes the list's `dyn` call itself, so there is no such function; the call is found (`sidebar list call`) and the loader redirects it, so `phoecord sigs` lists the name as optional |
| modifier state, `modifier_update` | Windows only: it asks `GetKeyState`; Linux reads XKB |
| `link_protocol_trusted` | 2.0.101989 has no such function: the link classifier hands the check's address to a function shared with the website check, and the check itself takes other arguments |
| viewer layout, status shape, relative timestamps, muted badge, member header, GIF picker start, attach button, DM name | read or patched on Windows x86-64 only so far |

## Not known (the VM tests to run)

1. Whether `HTTPS_PROXY` / `https_proxy` / `ALL_PROXY` reach the HTTP client, and whether `--proxy-server` does (Windows' step 1 of 2.1.3, on Linux: `HTTPS_PROXY=http://127.0.0.1:8080 ./Discord`, then `./Discord --proxy-server=http://127.0.0.1:8080`, watching `ss -tnp`).
2. Whether `SSL_CERT_FILE` pointing at the system bundle plus PhoeCord's CA is trusted, and whether it then still trusts the system store alone without it.
3. Whether it pins anything (Windows' step 4).
4. Which window back end it takes under a Wayland session with XWayland, and whether `libvulkan` is used when a Vulkan driver is there.
5. Which `.desktop` file, if any, the launcher writes for Phoenix, and how the launcher starts it (`launcher_settings.toml`, `boot-state`) when early access is on.
6. Where PTB, Canary and Development install (`~/.config/discordptb/…` is expected from the strings).
