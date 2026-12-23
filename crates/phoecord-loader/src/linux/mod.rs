//! The loader on Linux (task 3.4.3): `libphoecord_loader.so`, preloaded into Discord Phoenix by
//! `phoecord launch` with `LD_PRELOAD`.
//!
//! How it maps onto the Windows loader:
//!
//! | Windows | Linux |
//! |:--|:--|
//! | `DllMain` (`entry`) | an `.init_array` constructor ([`entry`]), before the client's `main` |
//! | `CreateThread` worker | a `std` thread named `phoecord-loader` |
//! | `GetModuleHandleW(NULL)` + PE headers | [`maps`] (`/proc/self/maps`) + [`elf`] program headers |
//! | `ReadProcessMemory` on itself | `process_vm_readv` on itself ([`memory`]) |
//! | `VirtualProtect` | `mprotect` with the old protection from `/proc/self/maps` ([`memory`]) |
//! | `SuspendThread` / `GetThreadContext` | a parking signal handler ([`suspend`]) |
//! | `%LOCALAPPDATA%\PhoeCord\loader.log` | `$PHOECORD_DATA`, `$XDG_DATA_HOME/phoecord` or `~/.local/share/phoecord` (`crate::log`) |
//! | named pipe `\\.\pipe\phoecord-<SID>` | Unix socket `$XDG_RUNTIME_DIR/phoecord/loader.sock` (`crate::pipe`) |
//!
//! The hook engine (`crate::hook`: hook sets, install with the other threads held) is the same
//! code on both; the detour under it is `retour` on Windows and [`detour`] on Linux. What is not here yet: the
//! detours themselves read their arguments in Win64 registers (`rcx`, `rdx`, `r8`, `r9`), and the
//! client's structure layouts are the Windows build's; Phoenix on Linux is SysV. Their Linux
//! entries are task 3.4.4. Until then the Linux loader starts, finds its targets through the
//! structural locators on its ELF ([`locate`]; ELF support in `phoecord-sigs` is 3.4.2), logs
//! them, reports to the proxy and patches nothing: a target without a SysV entry stays unhooked
//! (`early`).

pub mod elf;
/// The structural locators on the client's ELF file, cached per build; `phoecord launch` runs
/// them too.
#[cfg(target_arch = "x86_64")]
pub mod locate;
pub mod maps;
pub mod start;

#[cfg(target_os = "linux")]
pub mod memory;

/// The inline detour itself on Linux: the prologue relocated near the target.
#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "dll"))]
pub mod detour;
#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "dll"))]
pub mod early;
#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "dll"))]
pub mod entry;
#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "dll"))]
pub mod running;
#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "dll"))]
pub mod suspend;
