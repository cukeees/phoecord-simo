//! Install step: a menu shortcut that starts one Discord channel through the proxy.
//!
//! The client's own shortcut does not pass `--proxy-server`, so a proxy that runs at login is not
//! used by it. This shortcut runs `phoecord launch --channel <c>` instead (which reuses the running
//! proxy).
//!
//! * Windows: `<Start Menu>\Programs\Discord Canary (PhoeCord).lnk`, made through [`System`].
//! * Linux: `$XDG_DATA_HOME/applications/Discord Canary (PhoeCord).desktop`.
//! * macOS: `~/Applications/Discord Canary (PhoeCord).app`, a tiny bundle whose executable runs
//!   `phoecord launch --channel <c>`, so the user starts Discord through PhoeCord from Launchpad,
//!   Spotlight or the Dock without a Terminal. `LSUIElement` keeps it out of the Dock while it runs.
//!
//! The file (on macOS, the `.app` folder) is logged as a `File` step, so `uninstall` removes it like
//! any other file.

use crate::Channel;
use crate::ca::create_dir_logged;
use crate::discover::Client;
use crate::log::{InstallLog, Step};
use crate::system::{Env, Os, System};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// What `setup` did about the shortcut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No channel was chosen.
    NotRequested,
    /// The shortcut file now exists.
    Created { name: String, path: PathBuf },
    /// This OS has no simple shortcut; the CLI says what to run instead.
    Unsupported(Os),
}

/// `Discord Canary (PhoeCord)`.
pub fn name(channel: Channel) -> String {
    let client = match channel {
        Channel::Stable => "Discord",
        Channel::Ptb => "Discord PTB",
        Channel::Canary => "Discord Canary",
        // Its own name, so it is never taken for Discord's own Phoenix shortcut (2.2.8).
        Channel::Phoenix => "Discord Phoenix",
    };
    format!("{client} (PhoeCord)")
}

/// The arguments the shortcut passes: `launch --channel canary`.
pub fn arguments(channel: Channel) -> String {
    format!("launch --channel {}", channel.name())
}

/// Where the shortcut file goes, or `None` on an OS without one.
pub fn path(env: &Env, channel: Channel) -> Option<PathBuf> {
    let name = name(channel);
    match env.os {
        Os::Windows => Some(env.start_menu.join(format!("{name}.lnk"))),
        Os::Linux => Some(env.applications_dir.join(format!("{name}.desktop"))),
        Os::MacOs => Some(macos_bundle(env, &name)),
    }
}

/// macOS: `~/Applications/<name>.app`. The per-user `Applications` folder needs no admin rights and
/// still shows in Launchpad and Spotlight.
pub(crate) fn macos_bundle(env: &Env, name: &str) -> PathBuf {
    env.home.join("Applications").join(format!("{name}.app"))
}

/// What a shortcut starts: a channel, and for a second install of the same channel its folder.
///
/// `launch --channel phoenix` alone starts the first Phoenix of the list (see
/// [`crate::launch::choose`]); any other Phoenix is started by its folder (`--client`), so it
/// needs a shortcut of its own, named after that folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub channel: Channel,
    /// `Some` for a client that is not the first of its channel.
    pub root: Option<PathBuf>,
}

impl Target {
    /// The target for `client`, among the `listed` clients (in discovery order).
    #[must_use]
    pub fn of(listed: &[Client], client: &Client) -> Target {
        let first = listed.iter().find(|c| c.channel == client.channel);
        let is_first = first.is_some_and(|f| f.root == client.root || same_folder(f, client));
        Target {
            channel: client.channel,
            root: (!is_first).then(|| client.root.clone()),
        }
    }
}

fn same_folder(a: &Client, b: &Client) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(&a.root) == real(&b.root)
}

/// A short stable tag of a folder (FNV-1a of the lower-cased path with `/` separators), so two
/// Phoenix folders never share a shortcut file.
fn folder_tag(root: &Path) -> String {
    let text = root.to_string_lossy().replace('\\', "/").to_lowercase();
    let mut h: u32 = 0x811c_9dc5;
    for b in text.trim_end_matches('/').bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{:06x}", h & 0x00ff_ffff)
}

/// [`name`] of a [`Target`]: with a folder, `Discord Phoenix (PhoeCord, 1a2b3c)`.
pub fn target_name(t: &Target) -> String {
    match &t.root {
        None => name(t.channel),
        Some(root) => {
            let plain = name(t.channel);
            let base = plain.strip_suffix(" (PhoeCord)").unwrap_or(&plain);
            format!("{base} (PhoeCord, {})", folder_tag(root))
        }
    }
}

/// The words after `phoecord` that a shortcut of `t` passes.
pub fn target_args(t: &Target) -> Vec<String> {
    let mut a: Vec<String> = arguments(t.channel)
        .split(' ')
        .map(str::to_string)
        .collect();
    if let Some(root) = &t.root {
        a.push("--client".into());
        a.push(root.display().to_string());
    }
    a
}

/// The arguments as one command line, a folder in double quotes.
pub fn target_arguments(t: &Target) -> String {
    match &t.root {
        None => arguments(t.channel),
        Some(root) => format!("{} --client \"{}\"", arguments(t.channel), root.display()),
    }
}

/// Where the shortcut of `t` goes, or `None` on an OS without one.
pub fn target_path(env: &Env, t: &Target) -> Option<PathBuf> {
    let name = target_name(t);
    match env.os {
        Os::Windows => Some(env.start_menu.join(format!("{name}.lnk"))),
        Os::Linux => Some(env.applications_dir.join(format!("{name}.desktop"))),
        Os::MacOs => Some(macos_bundle(env, &name)),
    }
}

/// Whether PhoeCord is set up for exactly this `client`: the shortcut that starts that very
/// install exists. For a client that is not the first of its channel that is the shortcut named
/// after its folder (or PhoeCord's own "other install" one, for its `DiscordPhoenix\app`), never
/// the plain channel one, which starts another install. `None` on an OS without shortcuts.
#[must_use]
pub fn is_set_up(env: &Env, listed: &[Client], client: &Client) -> Option<bool> {
    let t = Target::of(listed, client);
    let file = target_path(env, &t)?;
    if file.exists() {
        return Some(true);
    }
    if t.root.is_some() && crate::discover::is_phoecord_install(client) {
        let other = crate::early_access::install_shortcut_name();
        let (dir, ext) = match env.os {
            Os::Windows => (env.start_menu.clone(), "lnk"),
            Os::Linux => (env.applications_dir.clone(), "desktop"),
            Os::MacOs => (env.home.join("Applications"), "app"),
        };
        return Some(dir.join(format!("{other}.{ext}")).exists());
    }
    Some(false)
}

/// One word of an `Exec=` line, quoted the way the Desktop Entry specification wants: in double
/// quotes, with `"`, a backtick, `$` and `\` escaped, `%` doubled (it starts a field code), and
/// every backslash doubled once more for the file's own string escapes.
pub(crate) fn exec_word(word: &str) -> String {
    let mut out = String::from("\"");
    for c in word.chars() {
        match c {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The text of a `.desktop` file that starts `exe` with `args` (each one word) under `name`.
/// `icon` is a path or a theme icon name.
pub(crate) fn desktop_entry(name: &str, exe: &Path, args: &[String], icon: Option<&str>) -> String {
    let mut exec = exec_word(&exe.display().to_string());
    for a in args {
        exec.push(' ');
        if a.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            exec.push_str(a);
        } else {
            exec.push_str(&exec_word(a));
        }
    }
    let icon = icon.map(|i| format!("Icon={i}\n")).unwrap_or_default();
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\n\
         Comment=Start Discord through the PhoeCord proxy\n\
         Exec={exec}\n{icon}Terminal=false\nCategories=Network;InstantMessaging;\n"
    )
}

/// The `Info.plist` of the macOS launcher bundle `name`. `LSUIElement` keeps it out of the Dock: it
/// only spawns `phoecord launch` and exits. The bundle id is made from the shortcut's file name, so
/// two Phoenix shortcuts never share one.
pub(crate) fn plist_text(name: &str) -> String {
    let id: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let id = format!("dev.phoecord.launcher.{}", id.trim_matches('-'));
    let name = name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>CFBundleName</key>\n\t<string>{name}</string>\n\
         \t<key>CFBundleDisplayName</key>\n\t<string>{name}</string>\n\
         \t<key>CFBundleIdentifier</key>\n\t<string>{id}</string>\n\
         \t<key>CFBundleExecutable</key>\n\t<string>launch</string>\n\
         \t<key>CFBundleIconFile</key>\n\t<string>icon.icns</string>\n\
         \t<key>CFBundlePackageType</key>\n\t<string>APPL</string>\n\
         \t<key>CFBundleInfoDictionaryVersion</key>\n\t<string>6.0</string>\n\
         \t<key>CFBundleShortVersionString</key>\n\t<string>1.0</string>\n\
         \t<key>LSUIElement</key>\n\t<true/>\n\
         </dict>\n</plist>\n"
    )
}

/// The executable shell script of the macOS launcher bundle: start Discord through PhoeCord with no
/// Terminal. Every word (the path to `phoecord`, a `--client` folder) is single-quoted, so nothing
/// in it is interpreted.
pub(crate) fn launcher_script(exe: &Path, args: &[String]) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let mut line = format!("exec {}", quote(&exe.display().to_string()));
    for a in args {
        line.push(' ');
        line.push_str(&quote(a));
    }
    format!("#!/bin/sh\n{line}\n")
}

/// Build the macOS launcher `.app` at `bundle`: `Contents/Info.plist` and an executable
/// `Contents/MacOS/launch` script. Repeating setup rewrites both in place.
fn write_macos_bundle(bundle: &Path, exe: &Path, t: &Target) -> Result<()> {
    let macos = bundle.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).with_context(|| format!("creating {}", macos.display()))?;
    let plist = bundle.join("Contents/Info.plist");
    std::fs::write(&plist, plist_text(&target_name(t)))
        .with_context(|| format!("writing {}", plist.display()))?;
    let script = macos.join("launch");
    std::fs::write(&script, launcher_script(exe, &target_args(t)))
        .with_context(|| format!("writing {}", script.display()))?;
    // The launcher wears PhoeCord's own icon (the one in `PhoeCord.app/Contents/Resources`), so it
    // is not a blank tile in Launchpad and Spotlight. A `phoecord` outside a bundle has none.
    if let Some(icon) = exe
        .parent()
        .and_then(Path::parent)
        .map(|c| c.join("Resources/icon.icns"))
        .filter(|i| i.is_file())
    {
        let res = bundle.join("Contents/Resources");
        std::fs::create_dir_all(&res).with_context(|| format!("creating {}", res.display()))?;
        std::fs::copy(&icon, res.join("icon.icns"))
            .with_context(|| format!("copying {}", icon.display()))?;
    }
    make_executable(&script)
}

/// Mark `path` runnable (the launcher script). A no-op off Unix, so the Windows build and its tests
/// still compile.
#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).with_context(|| format!("chmod {}", path.display()))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

pub(crate) fn desktop_text(exe: &Path, t: &Target) -> String {
    // Phoenix has no icon of its own to name here; the theme's `discord` is the nearest.
    let icon = (t.channel == Channel::Phoenix).then_some("discord");
    desktop_entry(&target_name(t), exe, &target_args(t), icon)
}

/// Create the shortcut for `channel` and log it. Safe to repeat: the file is rewritten, logged once.
pub fn install_shortcut(
    env: &Env,
    sys: &dyn System,
    log: &InstallLog,
    channel: Channel,
) -> Result<Outcome> {
    install_target_shortcut(
        env,
        sys,
        log,
        &Target {
            channel,
            root: None,
        },
    )
}

/// [`install_shortcut`] for a [`Target`]: a second Phoenix gets a shortcut of its own that starts
/// it by its folder.
pub fn install_target_shortcut(
    env: &Env,
    sys: &dyn System,
    log: &InstallLog,
    t: &Target,
) -> Result<Outcome> {
    if env.skip_host_write("shortcuts (Start menu, desktop, .desktop entries)") {
        return Ok(Outcome::Unsupported(env.os));
    }
    let Some(file) = target_path(env, t) else {
        return Ok(Outcome::Unsupported(env.os));
    };
    let name = target_name(t);
    let existed = file.exists();
    if let Some(dir) = file.parent() {
        create_dir_logged(log, dir)?;
    }
    match env.os {
        Os::Windows => {
            sys.shortcut_create(
                &file,
                &env.proxy_exe,
                &target_arguments(t),
                &format!("Start {name} through PhoeCord"),
            )?;
            if t.channel == Channel::Phoenix {
                // The client's own icon replaces this one when `phoecord launch` starts.
                brand(sys, &file, Some(&env.proxy_exe));
            }
        }
        Os::MacOs => write_macos_bundle(&file, &env.proxy_exe, t)?,
        Os::Linux => std::fs::write(&file, desktop_text(&env.proxy_exe, t))
            .with_context(|| format!("writing {}", file.display()))?,
    }
    if !existed {
        log.record(Step::File { path: file.clone() })?;
    }
    Ok(Outcome::Created { name, path: file })
}

/// `s` as a single-quoted PowerShell string. PowerShell takes the typographic quotes for `'` too,
/// so one in a path (`C:\Users\O’Brien`) ended the string there: each is doubled.
fn powershell_quoted(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// The PowerShell that creates a `.lnk` through the WScript.Shell COM object. Every value is a
/// single-quoted PowerShell string, so nothing in a path or argument is interpreted.
pub fn lnk_script(lnk: &Path, target: &Path, args: &str, description: &str) -> String {
    let q = powershell_quoted;
    format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut({}); \
         $s.TargetPath = {}; $s.Arguments = {}; $s.Description = {}; \
         $s.WindowStyle = 7; $s.Save()",
        q(&lnk.display().to_string()),
        q(&target.display().to_string()),
        q(args),
        q(description),
    )
}

/// The AppUserModel ID the loader gives the Phoenix window (`phoecord_loader::taskbar`). The
/// shortcuts that start Phoenix carry the same ID: a window with an explicit ID takes its
/// taskbar icon (and its pin) from the Start menu shortcut with that ID, and without one the
/// taskbar showed a blank page.
pub const PHOENIX_APP_ID: &str = phoecord_loader::taskbar::APP_ID;

/// C# that gives an existing `.lnk` an icon and an AppUserModel ID: `IShellLinkW` for the icon,
/// the same object's `IPropertyStore` for `System.AppUserModel.ID`, saved in place. (WScript's
/// shortcut object has no property store, and `unsafe` stays in the loader crate.) Explorer is told
/// at the end that the shortcut changed, to read its icons again (`SHCNE_ASSOCCHANGED`), and that
/// the old icon is out of date (`SHUpdateImageW`). Without the last two, in this order, the taskbar
/// keeps drawing a pin's old icon until Explorer starts again (seen on Windows 11, 2026-12-23).
const BRAND_CSHARP: &str = r#"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class PcLnk {
  [ComImport, Guid("00021401-0000-0000-C000-000000000046")] class ShellLink {}
  [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")]
  interface IShellLinkW {
    void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder f, int c, IntPtr fd, uint fl);
    void GetIDList(out IntPtr p);
    void SetIDList(IntPtr p);
    void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder f, int c);
    void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder f, int c);
    void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder f, int c);
    void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetHotkey(out short h);
    void SetHotkey(short h);
    void GetShowCmd(out int c);
    void SetShowCmd(int c);
    void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder f, int c, out int i);
    void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string f, int i);
    void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string f, uint r);
    void Resolve(IntPtr w, uint f);
    void SetPath([MarshalAs(UnmanagedType.LPWStr)] string f);
  }
  [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("0000010B-0000-0000-C000-000000000046")]
  interface IPersistFile {
    void GetClassID(out Guid g);
    [PreserveSig] int IsDirty();
    void Load([MarshalAs(UnmanagedType.LPWStr)] string f, uint m);
    void Save([MarshalAs(UnmanagedType.LPWStr)] string f, [MarshalAs(UnmanagedType.Bool)] bool r);
    void SaveCompleted([MarshalAs(UnmanagedType.LPWStr)] string f);
    void GetCurFile([MarshalAs(UnmanagedType.LPWStr)] out string f);
  }
  [StructLayout(LayoutKind.Sequential, Pack = 4)] struct PropKey { public Guid fmtid; public uint pid; }
  [StructLayout(LayoutKind.Sequential)] struct PropVar { public ushort vt; public ushort r1; public ushort r2; public ushort r3; public IntPtr p; public IntPtr q; }
  [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99")]
  interface IPropertyStore {
    void GetCount(out uint c);
    void GetAt(uint i, out PropKey k);
    void GetValue(ref PropKey k, out PropVar v);
    void SetValue(ref PropKey k, ref PropVar v);
    void Commit();
  }
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
  static extern void SHChangeNotify(int e, uint f, string p, IntPtr q);
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
  static extern int Shell_GetCachedImageIndexW(string f, int i, uint u);
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
  static extern void SHUpdateImageW(string f, int i, uint u, int n);
  public static void Brand(string lnk, string icon, string id) {
    object o = new ShellLink();
    ((IPersistFile)o).Load(lnk, 2);
    StringBuilder old = new StringBuilder(1024);
    int at = 0;
    ((IShellLinkW)o).GetIconLocation(old, old.Capacity, out at);
    if (!string.IsNullOrEmpty(icon)) ((IShellLinkW)o).SetIconLocation(icon, 0);
    PropKey k = new PropKey();
    k.fmtid = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3");
    k.pid = 5;
    PropVar v = new PropVar();
    v.vt = 31;
    v.p = Marshal.StringToCoTaskMemUni(id);
    try {
      IPropertyStore s = (IPropertyStore)o;
      s.SetValue(ref k, ref v);
      s.Commit();
    } finally { Marshal.FreeCoTaskMem(v.p); }
    ((IPersistFile)o).Save(lnk, true);
    SHChangeNotify(0x2000, 5, lnk, IntPtr.Zero);
    string was = Environment.ExpandEnvironmentVariables(old.ToString());
    if (was.Length > 0) {
      SHChangeNotify(0x08000000, 0x1000, null, IntPtr.Zero);
      int n = Shell_GetCachedImageIndexW(was, at, 0);
      if (n >= 0) SHUpdateImageW(was, at, 0, n);
    }
  }
}
"#;

/// The PowerShell that gives `lnk` the icon (index 0 of `icon`, when there is one) and the
/// AppUserModel ID `app_id`. Every value is a single-quoted PowerShell string.
pub fn brand_script(lnk: &Path, icon: Option<&Path>, app_id: &str) -> String {
    let q = powershell_quoted;
    let icon = icon
        .map(|i| q(&i.display().to_string()))
        .unwrap_or_else(|| "''".into());
    format!(
        "Add-Type -TypeDefinition @'{BRAND_CSHARP}'@; [PcLnk]::Brand({}, {icon}, {})",
        q(&lnk.display().to_string()),
        q(app_id),
    )
}

/// `-EncodedCommand` text of `script`: Base64 of its UTF-16LE bytes, so a multi-line script goes
/// through the command line without any quoting.
pub fn encoded_command(script: &str) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// Whether the bytes of a `.lnk` already carry `app_id` (property store) and, when given, `icon`
/// (the icon location string), both as UTF-16, as the shell writes them. A `false` only costs one
/// more [`brand`].
pub fn is_branded(lnk: &[u8], icon: Option<&Path>, app_id: &str) -> bool {
    contains(lnk, &utf16le(app_id))
        && icon.is_none_or(|i| contains(lnk, &utf16le(&i.display().to_string())))
}

/// Gives the shortcut an explicit icon (the client's exe) and [`PHOENIX_APP_ID`]. A failure only
/// costs the icon, so it is logged and not returned. `true` when the shortcut was changed.
pub fn brand(sys: &dyn System, lnk: &Path, icon: Option<&Path>) -> bool {
    match sys.shortcut_brand(lnk, icon, PHOENIX_APP_ID) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("{}: taskbar icon not set: {e:#}", lnk.display());
            false
        }
    }
}

/// [`brand`] for a shortcut that exists and is not branded yet, so a PhoeCord that is already
/// installed fixes its old shortcuts on the next start. `true` when it changed the file.
pub fn repair(sys: &dyn System, lnk: &Path, icon: &Path) -> bool {
    let Ok(bytes) = std::fs::read(lnk) else {
        return false;
    };
    if is_branded(&bytes, Some(icon), PHOENIX_APP_ID) {
        return false;
    }
    brand(sys, lnk, Some(icon))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::install_with;
    use crate::system::fake::{FakeSystem, env};
    use crate::uninstall::uninstall_all;

    #[test]
    fn names_follow_the_channel() {
        assert_eq!(name(Channel::Canary), "Discord Canary (PhoeCord)");
        assert_eq!(name(Channel::Stable), "Discord (PhoeCord)");
        assert_eq!(name(Channel::Ptb), "Discord PTB (PhoeCord)");
        assert_eq!(arguments(Channel::Ptb), "launch --channel ptb");
        assert_eq!(name(Channel::Phoenix), "Discord Phoenix (PhoeCord)");
        assert_eq!(arguments(Channel::Phoenix), "launch --channel phoenix");
    }

    #[test]
    fn phoenix_gets_its_own_shortcut_and_uninstall_removes_it() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Windows, t.path());
        let sys = FakeSystem::default();
        let r = install_with(&e, &sys, Some(Channel::Phoenix)).unwrap();
        let lnk = e.start_menu.join("Discord Phoenix (PhoeCord).lnk");
        assert_eq!(
            r.shortcut,
            Outcome::Created {
                name: "Discord Phoenix (PhoeCord)".into(),
                path: lnk.clone()
            }
        );
        assert!(
            sys.calls().contains(&format!(
                "shortcut_create {} {} launch --channel phoenix",
                lnk.display(),
                e.proxy_exe.display()
            )),
            "{:?}",
            sys.calls()
        );
        // Discord's own shortcuts are never touched: the only one made is ours.
        let made: Vec<_> = sys
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("shortcut_create"))
            .collect();
        assert_eq!(made.len(), 1);
        let u = uninstall_all(&e, &sys).unwrap();
        assert!(u.is_clean(), "{:?}", u.failed);
        assert!(!lnk.exists());
    }

    #[test]
    fn windows_asks_the_system_for_a_lnk_in_the_start_menu_and_logs_it() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Windows, t.path());
        let sys = FakeSystem::default();
        let r = install_with(&e, &sys, Some(Channel::Canary)).unwrap();
        let lnk = e.start_menu.join("Discord Canary (PhoeCord).lnk");
        assert_eq!(
            r.shortcut,
            Outcome::Created {
                name: "Discord Canary (PhoeCord)".into(),
                path: lnk.clone()
            }
        );
        assert!(
            sys.calls().contains(&format!(
                "shortcut_create {} {} launch --channel canary",
                lnk.display(),
                e.proxy_exe.display()
            )),
            "{:?}",
            sys.calls()
        );
        assert!(
            r.log
                .iter()
                .any(|x| x.step == Step::File { path: lnk.clone() })
        );
    }

    #[test]
    fn linux_writes_a_desktop_file_that_runs_launch() {
        let t = tempfile::tempdir().unwrap();
        let mut e = env(Os::Linux, t.path());
        e.proxy_exe = "/opt/phoecord/phoecord".into();
        let sys = FakeSystem::default();
        install_with(&e, &sys, Some(Channel::Stable)).unwrap();
        let f = e.applications_dir.join("Discord (PhoeCord).desktop");
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("Name=Discord (PhoeCord)"), "{text}");
        assert!(
            text.contains("Exec=\"/opt/phoecord/phoecord\" launch --channel stable"),
            "{text}"
        );
        assert!(!sys.calls().iter().any(|c| c.starts_with("shortcut_create")));
    }

    #[test]
    fn exec_words_are_quoted_for_a_desktop_file() {
        assert_eq!(exec_word("/usr/bin/phoecord"), "\"/usr/bin/phoecord\"");
        assert_eq!(exec_word("/home/a b/50%"), "\"/home/a b/50%%\"");
        assert_eq!(exec_word("a\"b$c`d"), "\"a\\\\\"b\\\\$c\\\\`d\"");
        assert_eq!(exec_word("a\\b"), "\"a\\\\\\\\b\"");
    }

    #[test]
    fn a_desktop_entry_quotes_an_argument_with_a_space_and_names_its_icon() {
        let text = desktop_entry(
            "Discord Phoenix (PhoeCord)",
            Path::new("/usr/bin/phoecord"),
            &["launch".into(), "--client".into(), "/home/a b/app".into()],
            Some("/home/a b/discord.png"),
        );
        assert!(
            text.contains("Exec=\"/usr/bin/phoecord\" launch --client \"/home/a b/app\"\n"),
            "{text}"
        );
        assert!(text.contains("Icon=/home/a b/discord.png\n"), "{text}");
        assert!(text.starts_with("[Desktop Entry]\nType=Application\n"));
    }

    fn phoenix(root: &str) -> Client {
        Client {
            channel: Channel::Phoenix,
            source: crate::discover::Source::Native,
            root: root.into(),
            exe: format!("{root}/Discord.exe").into(),
            version: None,
        }
    }

    #[test]
    fn the_first_phoenix_keeps_the_plain_shortcut_and_another_one_gets_its_own() {
        let a = phoenix("C:/L/Discord/phoenix-2.0.101321");
        let b = phoenix("D:/Games/Discord/phoenix-2.0.101304");
        let listed = [a.clone(), b.clone()];
        let ta = Target::of(&listed, &a);
        let tb = Target::of(&listed, &b);
        assert_eq!(ta.root, None);
        assert_eq!(target_name(&ta), "Discord Phoenix (PhoeCord)");
        assert_eq!(tb.root, Some(b.root.clone()));
        assert_ne!(target_name(&tb), target_name(&ta));
        assert!(target_name(&tb).starts_with("Discord Phoenix (PhoeCord, "));
        assert_eq!(
            target_arguments(&tb),
            "launch --channel phoenix --client \"D:/Games/Discord/phoenix-2.0.101304\""
        );
    }

    #[test]
    fn installing_the_second_phoenix_makes_its_own_shortcut_and_leaves_the_first_off() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Windows, t.path());
        let sys = FakeSystem::default();
        let a = phoenix("C:/L/Discord/phoenix-2.0.101321");
        let b = phoenix("D:/Games/Discord/phoenix-2.0.101304");
        let listed = [a.clone(), b.clone()];
        assert_eq!(is_set_up(&e, &listed, &a), Some(false));
        assert_eq!(is_set_up(&e, &listed, &b), Some(false));
        std::fs::create_dir_all(&e.data_dir).unwrap();
        let log = InstallLog::in_dir(&e.data_dir);
        let tb = Target::of(&listed, &b);
        install_target_shortcut(&e, &sys, &log, &tb).unwrap();
        // The custom one is on; the default one is not, and no plain shortcut was made.
        assert_eq!(is_set_up(&e, &listed, &b), Some(true));
        assert_eq!(is_set_up(&e, &listed, &a), Some(false));
        assert!(!e.start_menu.join("Discord Phoenix (PhoeCord).lnk").exists());
        assert!(
            sys.calls().iter().any(
                |c| c.contains("--client") && c.contains("D:/Games/Discord/phoenix-2.0.101304")
            ),
            "{:?}",
            sys.calls()
        );
        // And the other way round.
        install_shortcut(&e, &sys, &log, Channel::Phoenix).unwrap();
        assert_eq!(is_set_up(&e, &listed, &a), Some(true));
    }

    #[test]
    fn a_linux_desktop_file_for_a_folder_passes_client() {
        let b = phoenix("/opt/discord phoenix");
        let t = Target {
            channel: Channel::Phoenix,
            root: Some(b.root),
        };
        let text = desktop_text(Path::new("/usr/bin/phoecord"), &t);
        assert!(
            text.contains("launch --channel phoenix --client \"/opt/discord phoenix\"\n"),
            "{text}"
        );
    }

    #[test]
    fn macos_makes_a_launcher_bundle_that_runs_launch() {
        let t = tempfile::tempdir().unwrap();
        let mut e = env(Os::MacOs, t.path());
        e.proxy_exe = "/Applications/PhoeCord.app/Contents/MacOS/phoecord".into();
        let sys = FakeSystem::default();
        let r = install_with(&e, &sys, Some(Channel::Phoenix)).unwrap();
        let app = e.home.join("Applications/Discord Phoenix (PhoeCord).app");
        assert_eq!(
            r.shortcut,
            Outcome::Created {
                name: "Discord Phoenix (PhoeCord)".into(),
                path: app.clone()
            }
        );
        let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        assert!(
            plist.contains("<string>Discord Phoenix (PhoeCord)</string>"),
            "{plist}"
        );
        assert!(plist.contains("<key>LSUIElement</key>"), "{plist}");
        let script = std::fs::read_to_string(app.join("Contents/MacOS/launch")).unwrap();
        assert!(
            script.contains(
                "exec '/Applications/PhoeCord.app/Contents/MacOS/phoecord' 'launch' '--channel' 'phoenix'"
            ),
            "{script}"
        );
        // No Terminal, no Discord shortcut touched.
        assert!(!sys.calls().iter().any(|c| c.starts_with("shortcut_create")));
    }

    #[test]
    fn macos_launcher_wears_the_icon_of_the_phoecord_app() {
        let t = tempfile::tempdir().unwrap();
        let bundle = t.path().join("PhoeCord.app/Contents");
        std::fs::create_dir_all(bundle.join("MacOS")).unwrap();
        std::fs::create_dir_all(bundle.join("Resources")).unwrap();
        std::fs::write(bundle.join("Resources/icon.icns"), b"icns").unwrap();
        let mut e = env(Os::MacOs, t.path());
        e.proxy_exe = bundle.join("MacOS/phoecord");
        install_with(&e, &FakeSystem::default(), Some(Channel::Phoenix)).unwrap();
        let app = e
            .home
            .join("Applications/Discord Phoenix (PhoeCord).app/Contents");
        assert_eq!(
            std::fs::read(app.join("Resources/icon.icns")).unwrap(),
            b"icns"
        );
        let plist = std::fs::read_to_string(app.join("Info.plist")).unwrap();
        assert!(plist.contains("<string>icon.icns</string>"), "{plist}");
    }

    #[test]
    fn macos_launcher_script_quotes_every_word() {
        let s = launcher_script(
            Path::new("/Apps/it's/phoecord"),
            &["launch".into(), "--client".into(), "/D/a b's".into()],
        );
        assert_eq!(
            s,
            "#!/bin/sh\nexec '/Apps/it'\\''s/phoecord' 'launch' '--client' '/D/a b'\\''s'\n"
        );
    }

    #[test]
    fn no_channel_means_no_shortcut() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Windows, t.path());
        let sys = FakeSystem::default();
        let r = install_with(&e, &sys, None).unwrap();
        assert_eq!(r.shortcut, Outcome::NotRequested);
        assert!(!sys.calls().iter().any(|c| c.starts_with("shortcut_create")));
    }

    #[test]
    fn repeating_setup_logs_the_shortcut_once() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Windows, t.path());
        let sys = FakeSystem::default();
        install_with(&e, &sys, Some(Channel::Canary)).unwrap();
        let again = install_with(&e, &sys, Some(Channel::Canary)).unwrap();
        assert_eq!(again.added, 0);
        let lnks = again
            .log
            .iter()
            .filter(|x| matches!(&x.step, Step::File { path } if path.extension().is_some_and(|e| e == "lnk")))
            .count();
        assert_eq!(lnks, 1);
    }

    #[test]
    fn uninstall_removes_the_shortcut_on_every_os() {
        for os in [Os::Windows, Os::Linux, Os::MacOs] {
            let t = tempfile::tempdir().unwrap();
            let e = env(os, t.path());
            let sys = FakeSystem::default();
            let r = install_with(&e, &sys, Some(Channel::Canary)).unwrap();
            let Outcome::Created { path, .. } = r.shortcut else {
                panic!("{os:?}")
            };
            // Windows/Linux write a file; macOS writes a `.app` folder.
            assert!(path.exists());
            let u = uninstall_all(&e, &sys).unwrap();
            assert!(u.is_clean(), "{os:?}: {:?}", u.failed);
            assert!(!path.exists(), "{os:?}: shortcut left");
            assert!(
                u.removed
                    .iter()
                    .any(|s| matches!(s, Step::File { path: p } if *p == path))
            );
        }
    }

    #[test]
    fn the_app_id_is_the_one_the_loader_gives_the_window() {
        assert_eq!(PHOENIX_APP_ID, "PhoeCord.DiscordPhoenix");
    }

    #[test]
    fn encoded_command_is_base64_of_utf16le() {
        // PowerShell's own documented example: "dir" -> "ZABpAHIA".
        assert_eq!(encoded_command("dir"), "ZABpAHIA");
        assert_eq!(encoded_command("a"), "YQA=");
        assert_eq!(encoded_command(""), "");
        assert_eq!(encoded_command("ab"), "YQBiAA==");
    }

    #[test]
    fn typographic_quotes_in_a_path_do_not_end_the_powershell_string() {
        let exe = Path::new(r"C:\Users\O’Brien\phoecord.exe");
        let s = lnk_script(Path::new(r"C:\Users\O’Brien\a.lnk"), exe, "launch", "it's");
        assert!(
            s.contains(r"CreateShortcut('C:\Users\O’’Brien\a.lnk')"),
            "{s}"
        );
        assert!(
            s.contains(r"TargetPath = 'C:\Users\O’’Brien\phoecord.exe'"),
            "{s}"
        );
        assert!(s.contains("Description = 'it''s'"), "{s}");
        let b = brand_script(Path::new("‘a‚b‛"), Some(exe), "id");
        assert!(b.contains("Brand('‘‘a‚‚b‛‛', 'C:"), "{b}");
    }

    #[test]
    fn the_brand_script_quotes_every_value_and_sets_icon_and_id() {
        let s = brand_script(
            Path::new(r"C:\Users\O'Neil\Start Menu\Discord Phoenix (PhoeCord).lnk"),
            Some(Path::new(r"C:\Discord\phoenix-2\Discord.exe")),
            "PhoeCord.DiscordPhoenix",
        );
        assert!(s.starts_with("Add-Type -TypeDefinition @'\n"), "{s}");
        assert!(s.contains("\n'@; [PcLnk]::Brand("), "{s}");
        assert!(s.contains(r"'C:\Users\O''Neil\Start Menu\Discord Phoenix (PhoeCord).lnk'"));
        assert!(s.contains(r"'C:\Discord\phoenix-2\Discord.exe', 'PhoeCord.DiscordPhoenix')"));
        let none = brand_script(Path::new("a.lnk"), None, "X");
        assert!(none.ends_with("Brand('a.lnk', '', 'X')"), "{none}");
    }

    #[test]
    fn a_lnk_counts_as_branded_only_with_the_id_and_the_icon_in_it() {
        let icon = Path::new(r"C:\D\Discord.exe");
        let u = |s: &str| {
            s.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>()
        };
        let mut bytes = b"L\0\0\0 header".to_vec();
        assert!(!is_branded(&bytes, Some(icon), PHOENIX_APP_ID));
        bytes.extend(u(PHOENIX_APP_ID));
        assert!(!is_branded(&bytes, Some(icon), PHOENIX_APP_ID));
        assert!(is_branded(&bytes, None, PHOENIX_APP_ID));
        bytes.extend(u(r"C:\D\Discord.exe"));
        assert!(is_branded(&bytes, Some(icon), PHOENIX_APP_ID));
        assert!(!is_branded(
            &bytes,
            Some(Path::new(r"C:\Other\Discord.exe")),
            PHOENIX_APP_ID
        ));
    }

    #[test]
    fn a_phoenix_shortcut_is_made_with_the_id_and_the_other_channels_are_left_alone() {
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Windows, t.path());
        let sys = FakeSystem::default();
        install_with(&e, &sys, Some(Channel::Phoenix)).unwrap();
        install_with(&e, &sys, Some(Channel::Canary)).unwrap();
        let brands: Vec<_> = sys
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("shortcut_brand"))
            .collect();
        assert_eq!(brands.len(), 1, "{brands:?}");
        assert!(
            brands[0].contains("Discord Phoenix (PhoeCord).lnk"),
            "{brands:?}"
        );
        assert!(brands[0].ends_with(PHOENIX_APP_ID), "{brands:?}");
    }

    #[test]
    fn repair_brands_an_old_shortcut_once() {
        let t = tempfile::tempdir().unwrap();
        let lnk = t.path().join("Discord Phoenix (PhoeCord).lnk");
        std::fs::write(&lnk, b"lnk").unwrap();
        let sys = FakeSystem::default();
        let exe = Path::new(r"C:\D\Discord.exe");
        assert!(repair(&sys, &lnk, exe));
        assert!(!repair(&sys, &lnk, exe), "second start leaves it alone");
        assert!(!repair(&sys, &t.path().join("missing.lnk"), exe));
        assert_eq!(
            sys.calls()
                .iter()
                .filter(|c| c.starts_with("shortcut_brand"))
                .count(),
            1
        );
        // Another client's exe is another icon.
        assert!(repair(&sys, &lnk, Path::new(r"C:\E\Discord.exe")));
    }

    #[test]
    fn the_powershell_quotes_every_value() {
        let s = lnk_script(
            Path::new(r"C:\Users\O'Neil\Start Menu\Discord (PhoeCord).lnk"),
            Path::new(r"C:\Program Files\phoecord.exe"),
            "launch --channel canary",
            "Start $(evil) through PhoeCord",
        );
        assert!(s.contains(r"'C:\Users\O''Neil\Start Menu\Discord (PhoeCord).lnk'"));
        assert!(s.contains("$s.Arguments = 'launch --channel canary'"));
        assert!(s.contains("'Start $(evil) through PhoeCord'"));
    }
}
