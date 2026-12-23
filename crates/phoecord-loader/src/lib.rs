//! PhoeCord native loader (UI layer). Windows first; Linux as an `LD_PRELOAD` shared object
//! ([`linux`], task 3.4.3).
//!
//! Built as a `cdylib` named like a system DLL the client loads from its own folder (`version.dll`
//! or `winhttp.dll`), or on Linux as `libphoecord_loader.so`, which `phoecord launch` preloads
//! into Phoenix and whose constructor stands in for `DllMain`. Every export is forwarded to the system copy ([`proxy_dll`]); on a worker
//! thread ([`entry`]) the loader identifies the client build ([`version`]), loads the signature
//! tables ([`signatures`]), finds client functions by AOB signature ([`aob`]) and installs hooks
//! ([`hook`]). Nothing here is needed for network plugins: if a signature misses after a Discord
//! update, the loader turns the UI layer off and the proxy keeps working (docs/ARCHITECTURE.md,
//! "Degradation").
//!
//! Everything that touches Win32 is `#[cfg(windows)]`, everything that touches Linux is
//! `#[cfg(target_os = "linux")]`; the parsing and resolution logic is platform-independent and
//! tested on every OS.
//!
//! Status: stage 1.5.1–1.5.5 (prototype): export forwarding, `DllMain` + worker, version detection,
//! signatures, detours, and the IPC to the proxy ([`ipc`], [`pipe`]). Survival of client updates
//! is 1.5.6. Phase 2: the `theme.toml` format and its live reload ([`theme`], 2.3.1, the hook
//! that applies it comes after the Phoenix reconnaissance), the degradation plan ([`plan`]) and the
//! in-process transport that applies it (`transport`; no detour calls it yet). Getting into
//! Phoenix itself ([`inject`], 2.1.7) is launcher injection, not sideload: live-confirmed on a
//! real Phoenix process (via `phoecord dev inject`, `crates/phoecord-cli/src/dev/inject.rs`) —
//! this crate's own `DllMain` and worker ran inside it, detected the build and degraded cleanly
//! with no signature table for it yet, no crash.
//!
//! The `dll` feature (on by default) is the DLL itself. The proxy uses this crate without it, for
//! the IPC protocol and the pipe server: that is the only way the `unsafe` of the pipe stays in
//! this crate.

pub mod aob;
pub mod check;
pub mod choice;
pub mod div_layout;
pub mod element_ids;
/// The typed locators of the in-process hook targets (`hooks::found` is this module). Built without
/// the `dll` feature too: `phoecord launch` runs the same locators on `Discord.exe` on disk to pick
/// Phoenix's transport (2.2.8).
#[path = "hooks/found.rs"]
pub mod found;
pub mod iat;
#[cfg(windows)]
pub mod inject;
pub mod ipc;
/// The Linux loader (3.4.3): its constructor, memory, image and the stop-the-world of the hooks.
/// The parsing parts build on every OS.
pub mod linux;
pub mod locators;
pub mod log;
/// The macOS loader (P.89): its constructor, the arm64 detours and the re-signed copy it runs in.
/// The parsing parts build on every OS.
pub mod macos;
/// The servers, roles and names of the logins the observer missed, asked of the proxy.
#[cfg(feature = "dll")]
pub mod names_fetch;
/// oneko's cat window (P.79).
pub mod oneko_window;
/// A server's owner the gateway never told, asked of the proxy.
#[cfg(feature = "dll")]
pub mod owner_fetch;
pub mod pe;
pub mod plan;
/// Portable mode's credential store (M8).
pub mod portable_store;
pub mod signatures;
pub mod structural;
pub mod supported;
pub mod taskbar;
pub mod theme;
pub mod ui;
pub mod version;
/// The light step for voice (`docs/BYPASS.md`): recipes, the discovery packet, the outcome.
#[cfg(feature = "dll")]
pub mod voice_flow;

#[cfg(windows)]
pub mod pipe;
/// The loader ↔ proxy IPC over a per-user Unix domain socket (3.4.3): the same API as the named
/// pipe.
#[cfg(unix)]
#[path = "pipe_unix.rs"]
pub mod pipe;

/// What the loader reports about its client, told again to a proxy that started anew.
#[cfg(any(windows, unix))]
pub mod report;

/// The allocator of the hooks' suspended window.
#[cfg(all(windows, feature = "dll"))]
pub mod window_heap;

/// In-process hooks: locators, panic guards and the bridge to `Engine` (tasks 2.2.2, 2.2.3).
#[cfg(feature = "dll")]
pub mod hooks;

/// The in-process transport: what the detours call, delivery of effects, timers (task 2.2.7).
#[cfg(feature = "dll")]
pub mod transport;

/// The read-only gateway observer of a proxy launch: what the inflate hook feeds (task 2.4.28).
#[cfg(feature = "dll")]
pub mod observer;

/// The worker's steps shared by the Windows and Linux loaders (task 3.4.4).
#[cfg(all(native_hooks, feature = "dll"))]
pub mod worker;

/// The in-process `Network` behind plugins' `rest` and `fetch` (task 2.2.7).
#[cfg(feature = "dll")]
pub mod net;

/// Saving an attachment to the Downloads folder (P.49, DirectFileDownload).
#[cfg(any(feature = "dll", feature = "player"))]
pub mod download;

/// The files ExportMessages writes, page by page.
#[cfg(any(feature = "dll", feature = "player"))]
pub mod export_file;

/// ImageZoom's lens over the client's viewer (2.3.18).
#[cfg(feature = "dll")]
pub mod lens_window;
/// PdfPreview's window: a PDF attachment in the runtime's own viewer, locked down.
#[cfg(any(feature = "dll", feature = "player"))]
pub mod pdf_window;
/// PictureInPicture's window: a message's video in a small window over the others (2.3.18).
/// In the DLL for the in-process transport, and with `player` in the CLI for the proxy's.
#[cfg(any(feature = "dll", feature = "player"))]
pub mod video_window;
/// WebView2 for PhoeCord's own windows: the runtime found, its COM pieces.
#[cfg(any(feature = "dll", feature = "player"))]
pub mod webview;

/// Links, apps, the clipboard and the rest of what a menu entry does outside the client.
#[cfg(any(feature = "dll", feature = "player"))]
pub mod shell;

/// Starting the in-process transport in a launch that chose it: the engine from `config.toml`,
/// the transport, the clock and the `send` detour (task 2.2.7).
#[cfg(feature = "dll")]
pub mod start;

/// CustomSounds: the user's own files in place of the client's sounds.
#[cfg(all(windows, target_arch = "x86_64", feature = "dll"))]
pub mod custom_sounds;

/// A plugin's channel or message link, handed to the client this runs in.
#[cfg(feature = "dll")]
pub mod client_link;

#[cfg(all(windows, feature = "dll"))]
pub mod entry;
#[cfg(all(
    any(
        windows,
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    ),
    feature = "dll"
))]
pub mod hook;
/// SoundboardToVoice's sounds, added to the microphone's block (P.72).
#[cfg(all(windows, target_arch = "x86_64", feature = "dll"))]
pub mod mic_mixer;
/// The microphone VoiceMessages records from (P.14).
#[cfg(all(windows, feature = "dll"))]
pub mod microphone;
#[cfg(all(windows, feature = "dll"))]
pub mod proxy_dll;
/// Where the client's UI is: this process's windows, the other Discord processes, and whether
/// the menu hooks are entered (2.4.34's live checks).
#[cfg(all(windows, feature = "dll"))]
pub mod ui_check;
