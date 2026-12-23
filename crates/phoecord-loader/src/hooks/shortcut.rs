//! Plugin keys in the chat (task 2.3.15): the entries plugins declare with `MenuKind::Shortcut`
//! (QuickReply's Ctrl+Up and Ctrl+Down), pressed while Phoenix shows a channel.
//!
//! Phoenix binds no key of its own to Ctrl+Up or Ctrl+Down in the chat input (checked live on
//! 0.1.0.2208: nothing happens), so the key is read before GPUI sees it: a `WH_GETMESSAGE` hook on
//! the client's UI thread, installed from the first draw of the chat input, looks at each
//! `WM_KEYDOWN` the thread takes from its queue. A key a running plugin declared is swallowed
//! (the message becomes `WM_NULL`) and delivered as `UiEvent::ShortcutAction` to that plugin, on a
//! thread of its own, with the channel last shown ([`crate::hooks::typing::shown_channel`]). Any
//! other key, and every key before a channel was drawn, goes to the client untouched.
//!
//! **Ctrl+R** is PhoeCord's own key too (`on_restart`): Phoenix 2.0.101321 has an action for it
//! (`nav::Restart`, "Ctrl/Cmd+R, where the Electron app reloads", found in the exe's strings) but
//! it did nothing live on Stable, so in a client a `phoecord launch` started the key is taken here
//! and restarts Phoenix through PhoeCord, as "Restart now" in PhoeCord's settings does. Held down,
//! it restarts once.
//!
//! The keys are asked of the [`MenuSink`] every few seconds, as the chat bar's buttons are.
//! Not run on Phoenix yet (live run 2).

use crate::found::View;
use crate::hooks::menu_sink::MenuSink;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use phoecord_core::MenuKind;
use phoecord_transport::menu::MenuClick;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};
use std::time::Duration;

/// How often the keys are asked for.
const REFRESH: Duration = Duration::from_secs(3);

/// The arrow keys a shortcut can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrow {
    Up,
    Down,
}

/// The modifiers held with a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// The entry id of a key, as `MenuKind::Shortcut` names it: `ctrl_shift_up`. `None` without a
/// modifier: a bare arrow is the client's own.
pub fn key_name(arrow: Arrow, mods: Mods) -> Option<String> {
    if !(mods.ctrl || mods.shift || mods.alt) {
        return None;
    }
    let mut name = String::new();
    for (held, part) in [
        (mods.ctrl, "ctrl_"),
        (mods.shift, "shift_"),
        (mods.alt, "alt_"),
    ] {
        if held {
            name.push_str(part);
        }
    }
    name.push_str(match arrow {
        Arrow::Up => "up",
        Arrow::Down => "down",
    });
    Some(name)
}

/// One plugin key.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    plugin: String,
    entry: String,
}

/// The keys and where they go.
pub struct Shortcuts {
    sink: Arc<dyn MenuSink>,
    channel: Box<dyn Fn() -> Option<u64> + Send + Sync>,
    keys: RwLock<Vec<Key>>,
}

impl Shortcuts {
    /// Keys from `sink`, sent with the channel `channel` reads (`None`: no channel shown yet,
    /// and then no key is taken).
    pub fn new(
        sink: Arc<dyn MenuSink>,
        channel: impl Fn() -> Option<u64> + Send + Sync + 'static,
    ) -> Arc<Shortcuts> {
        Arc::new(Shortcuts {
            sink,
            channel: Box::new(channel),
            keys: RwLock::new(Vec::new()),
        })
    }

    /// Asks the sink for the keys. May block (IPC): never on the UI thread.
    pub fn refresh(&self) {
        let keys = self
            .sink
            .items()
            .into_iter()
            .filter(|i| MenuKind::from_name(&i.menu) == Some(MenuKind::Shortcut))
            .map(|i| Key {
                plugin: i.plugin,
                entry: i.entry,
            })
            .collect();
        *self.keys.write().unwrap_or_else(PoisonError::into_inner) = keys;
    }

    /// Refreshes the keys now and every few seconds, on a thread of its own.
    pub fn start(self: &Arc<Shortcuts>) -> bool {
        let me = self.clone();
        std::thread::Builder::new()
            .name("phoecord-shortcuts".into())
            .spawn(move || {
                loop {
                    me.refresh();
                    std::thread::sleep(REFRESH);
                }
            })
            .is_ok()
    }

    /// A key went down: `true` when a plugin takes it (then the client must not see it). Called
    /// on the UI thread, so it never blocks: with the list being replaced, no key is taken.
    pub fn press(&self, arrow: Arrow, mods: Mods) -> bool {
        let Some(name) = key_name(arrow, mods) else {
            return false;
        };
        let Some(channel) = (self.channel)() else {
            return false;
        };
        let Some(key) = self
            .keys
            .try_read()
            .ok()
            .and_then(|keys| keys.iter().find(|k| k.entry == name).cloned())
        else {
            return false;
        };
        let sink = self.sink.clone();
        let click = MenuClick::Shortcut {
            channel_id: Some(channel),
        };
        // The plugin may ask the API: never on the UI thread.
        std::thread::Builder::new()
            .name("phoecord-shortcut".into())
            .spawn(move || sink.click(&key.plugin, &key.entry, click))
            .is_ok()
    }
}

/// What Ctrl+R does, set once when the client was started by `phoecord launch`.
static RESTART: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Has the key hook take Ctrl+R and call `restart` (on a thread of its own, once per press).
/// `false` when it was set already.
pub fn on_restart(restart: impl Fn() + Send + Sync + 'static) -> bool {
    RESTART.set(Box::new(restart)).is_ok()
}

/// Whether a key down is Ctrl+R with no other modifier: `Some(true)` for a fresh press,
/// `Some(false)` for its auto-repeat (`lparam` bit 30: the key was down already), `None` for any
/// other key.
pub fn restart_key(vk: u16, mods: Mods, lparam: isize) -> Option<bool> {
    let is_r = vk == u16::from(b'R');
    (is_r && mods.ctrl && !mods.shift && !mods.alt).then_some(lparam & (1 << 30) == 0)
}

/// The keys the message hook reads.
static SHORTCUTS: OnceLock<Arc<Shortcuts>> = OnceLock::new();

/// Whether the message hook swallows F1, which opens Discord's help page (NoF1, 2.4.27).
static TAKE_F1: AtomicBool = AtomicBool::new(false);

/// Has the key hook drop F1 before the client sees it while `on`. The hook is installed from the
/// first draw of the chat input, so F1 is the client's until a channel was shown.
pub fn take_f1(on: bool) {
    TAKE_F1.store(on, Ordering::Relaxed);
}

/// Whether the hook takes F1.
pub fn f1_taken() -> bool {
    TAKE_F1.load(Ordering::Relaxed)
}

#[cfg(windows)]
mod win {
    use super::{Arrow, Mods, RESTART, SHORTCUTS, f1_taken, restart_key};
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_DOWN, VK_F1, VK_MENU, VK_SHIFT, VK_UP,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, MSG, PM_REMOVE, SetWindowsHookExW, WH_GETMESSAGE, WM_KEYDOWN,
        WM_NULL, WM_SYSKEYDOWN,
    };

    fn held(vk: u16) -> bool {
        // SAFETY: a plain query of this thread's key state.
        unsafe { GetKeyState(i32::from(vk)) < 0 }
    }

    /// The `WH_GETMESSAGE` procedure.
    unsafe extern "system" fn on_message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && wparam == PM_REMOVE as usize && lparam != 0 {
            // SAFETY: for `WH_GETMESSAGE`, `lparam` is the `MSG` the thread is taking from its
            // queue, which the hook may change before it is dispatched.
            let msg = unsafe { &mut *(lparam as *mut MSG) };
            // F1 with its repeats, or holding it reaches the client after the first press.
            if (msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN)
                && msg.wParam as u16 == VK_F1
                && f1_taken()
            {
                msg.message = WM_NULL;
            } else if msg.message == WM_KEYDOWN
                && RESTART.get().is_some()
                && let Some(fresh) = restart_key(
                    msg.wParam as u16,
                    Mods {
                        ctrl: held(VK_CONTROL),
                        shift: held(VK_SHIFT),
                        alt: held(VK_MENU),
                    },
                    msg.lParam,
                )
            {
                msg.message = WM_NULL;
                if fresh && let Some(restart) = RESTART.get() {
                    // The restart ends the process: never on the UI thread's hook.
                    let _ = std::thread::Builder::new()
                        .name("phoecord-restart-key".into())
                        .spawn(restart);
                }
            } else if msg.message == WM_KEYDOWN {
                let arrow = match msg.wParam as u16 {
                    VK_UP => Some(Arrow::Up),
                    VK_DOWN => Some(Arrow::Down),
                    _ => None,
                };
                if let (Some(arrow), Some(keys)) = (arrow, SHORTCUTS.get()) {
                    let mods = Mods {
                        ctrl: held(VK_CONTROL),
                        shift: held(VK_SHIFT),
                        alt: held(VK_MENU),
                    };
                    let taken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        keys.press(arrow, mods)
                    }))
                    .unwrap_or(false);
                    if taken {
                        msg.message = WM_NULL;
                    }
                }
            }
        }
        // SAFETY: hands the message on to the next hook, as every hook procedure must.
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    /// Installs the hook on the calling thread; `false` when Windows refuses.
    pub fn install() -> bool {
        // SAFETY: a thread hook (no module handle) on this thread with a procedure of this
        // module, which stays loaded for the life of the process.
        let hook = unsafe {
            SetWindowsHookExW(
                WH_GETMESSAGE,
                Some(on_message),
                std::ptr::null_mut(),
                GetCurrentThreadId(),
            )
        };
        !hook.is_null()
    }
}

/// Installs the message hook on the thread that first draws the chat input.
pub struct InstallOnDraw {
    done: AtomicBool,
    log: Box<dyn Fn(&str) + Send + Sync>,
}

impl ViewHook for InstallOnDraw {
    fn before(&self, _call: &RenderCall) {
        if self.done.swap(true, Ordering::AcqRel) {
            return;
        }
        #[cfg(windows)]
        let ok = win::install();
        #[cfg(not(windows))]
        let ok = false;
        (self.log)(if ok {
            "shortcuts: on"
        } else {
            "shortcuts: off, the key hook was refused"
        });
    }
}

/// Keeps `shortcuts` for the hook and has it installed from the first draw of the chat input.
/// `false` when keys were set up already.
pub fn add(
    hooks: &mut ViewHooks,
    shortcuts: Arc<Shortcuts>,
    log: impl Fn(&str) + Send + Sync + 'static,
) -> bool {
    if SHORTCUTS.set(shortcuts).is_err() {
        return false;
    }
    hooks.add(
        View::Composer,
        InstallOnDraw {
            done: AtomicBool::new(false),
            log: Box::new(log),
        },
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::menu_sink::Item;
    use std::sync::Mutex;
    use std::sync::mpsc;

    struct Sink {
        items: Vec<Item>,
        clicks: Mutex<mpsc::Sender<(String, String, MenuClick)>>,
    }

    impl MenuSink for Sink {
        fn items(&self) -> Vec<Item> {
            self.items.clone()
        }
        fn click(&self, plugin: &str, entry: &str, click: MenuClick) {
            let _ = self
                .clicks
                .lock()
                .unwrap()
                .send((plugin.into(), entry.into(), click));
        }
    }

    fn item(plugin: &str, entry: &str, menu: &str) -> Item {
        Item {
            plugin: plugin.into(),
            entry: entry.into(),
            label: entry.into(),
            menu: menu.into(),
            icon: None,
            when: None,
        }
    }

    const CTRL: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: false,
    };

    fn keys(channel: Option<u64>) -> (Arc<Shortcuts>, mpsc::Receiver<(String, String, MenuClick)>) {
        let (tx, rx) = mpsc::channel();
        let sink = Arc::new(Sink {
            items: vec![
                item("quick_reply", "ctrl_up", "shortcut"),
                item("quick_reply", "cancel", "chat_bar"),
                item("other", "ctrl_down", "message"),
            ],
            clicks: Mutex::new(tx),
        });
        let s = Shortcuts::new(sink, move || channel);
        s.refresh();
        (s, rx)
    }

    #[test]
    fn ctrl_r_alone_is_the_restart_key_and_a_held_one_is_not_fresh() {
        let r = u16::from(b'R');
        assert_eq!(restart_key(r, CTRL, 1), Some(true));
        assert_eq!(restart_key(r, CTRL, (1 << 30) | 1), Some(false));
        assert_eq!(restart_key(r, Mods::default(), 1), None);
        let shifted = Mods {
            shift: true,
            ..CTRL
        };
        assert_eq!(restart_key(r, shifted, 1), None);
        let alt = Mods { alt: true, ..CTRL };
        assert_eq!(restart_key(r, alt, 1), None);
        assert_eq!(restart_key(u16::from(b'T'), CTRL, 1), None);
    }

    #[test]
    fn keys_are_named_with_their_modifiers_in_order() {
        assert_eq!(key_name(Arrow::Up, CTRL).as_deref(), Some("ctrl_up"));
        let all = Mods {
            ctrl: true,
            shift: true,
            alt: true,
        };
        assert_eq!(
            key_name(Arrow::Down, all).as_deref(),
            Some("ctrl_shift_alt_down")
        );
        assert_eq!(key_name(Arrow::Up, Mods::default()), None, "a bare arrow");
    }

    #[test]
    fn a_declared_key_goes_to_its_plugin_with_the_channel() {
        let (s, rx) = keys(Some(30));
        assert!(s.press(Arrow::Up, CTRL));
        let (plugin, entry, click) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            (plugin.as_str(), entry.as_str()),
            ("quick_reply", "ctrl_up")
        );
        assert_eq!(
            click,
            MenuClick::Shortcut {
                channel_id: Some(30)
            }
        );
    }

    #[test]
    fn other_keys_and_keys_with_no_channel_go_to_the_client() {
        let (s, rx) = keys(Some(30));
        assert!(!s.press(Arrow::Down, CTRL), "declared in another menu kind");
        assert!(!s.press(Arrow::Up, Mods::default()));
        let (none, _) = keys(None);
        assert!(!none.press(Arrow::Up, CTRL), "no channel shown");
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }
}
