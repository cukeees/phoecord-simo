//! The windows of the proxy's plugins. The proxy cannot draw: it queues what `Host::open_modal`
//! and `Host::close_modal` ask, and the loader in the client takes it with `modal.poll` on the
//! loader pipe, draws it, and sends back what the user does (`ui.event` `modal_event`). Several
//! clients (Stable and Canary) may share the proxy: each has a queue of its own, and a window goes
//! to the one whose click asked for it. A channel or message link a plugin opens
//! (`Host::open_link_in_client`) takes the same way, and so does a toast ([`toast`]).

use phoecord_core::Modal;
use phoecord_loader::ipc::{self, ModalOp, Msg, WireToast};
use phoecord_plugins::outside::{Toast, ToastKind};
use phoecord_transport::client_link::{Asked, ClientLinkSink, on_screen};
use phoecord_transport::modal::ModalSink;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How long one `modal.poll` waits for something to happen.
pub const WAIT: Duration = Duration::from_secs(10);
/// A loader that has not asked for this long is gone: windows are refused again.
const GONE: Duration = Duration::from_secs(30);
/// The most operations kept for a client that is between two polls.
const MAX_QUEUED: usize = 32;

/// One client process that asks for windows (`None`: one the system did not name).
struct Client {
    pid: Option<u32>,
    queue: VecDeque<ModalOp>,
    asked: Instant,
    /// The accounts seen signed in there.
    accounts: BTreeSet<u64>,
}

#[derive(Default)]
struct State {
    /// By their first poll, the newest last.
    clients: Vec<Client>,
    /// The client each open window is in, by plugin and window id.
    windows: HashMap<(String, String), Option<u32>>,
}

impl State {
    fn drop_gone(&mut self) {
        self.clients.retain(|c| c.asked.elapsed() <= GONE);
        let clients = &self.clients;
        self.windows
            .retain(|_, pid| clients.iter().any(|c| c.pid == *pid));
    }

    fn client(&mut self, pid: Option<u32>) -> Option<&mut Client> {
        self.clients.iter_mut().find(|c| c.pid == pid)
    }

    /// Where a window goes: to the client whose click is handled now; else where it is open
    /// already; else to the one `account` is signed in to, or the one connected last.
    fn place(&self, account: Option<u64>, window: &(String, String)) -> Option<Option<u32>> {
        let here = |pid: &Option<u32>| self.clients.iter().any(|c| c.pid == *pid);
        let clicked = ipc::served_client().map(Some).filter(here);
        let open = || self.windows.get(window).copied().filter(here);
        let signed_in = || {
            let account = account?;
            let mut newest_first = self.clients.iter().rev();
            let client = newest_first.find(|c| c.accounts.contains(&account))?;
            Some(client.pid)
        };
        clicked
            .or_else(open)
            .or_else(signed_in)
            .or_else(|| self.clients.last().map(|c| c.pid))
    }

    /// Where a link goes: to the client whose click is handled now, else to the one `account` is
    /// signed in to, else to the only one. Never a guess between two.
    fn place_link(&self, account: u64) -> Result<Option<u32>, String> {
        if let Some(pid) = ipc::served_client() {
            let here = self.clients.iter().any(|c| c.pid == Some(pid));
            return if here {
                Ok(Some(pid))
            } else {
                Err("the client that asked takes no links (PhoeCord's loader is not there)".into())
            };
        }
        let mut of_account = self
            .clients
            .iter()
            .filter(|c| c.accounts.contains(&account));
        match (of_account.next(), of_account.next(), &self.clients[..]) {
            (Some(one), None, _) | (None, None, [one]) => Ok(one.pid),
            (_, _, []) => Err("no client to open it in (PhoeCord's loader is not there)".into()),
            _ => Err("several clients are open and it is not known which one asked".into()),
        }
    }

    fn push(&mut self, pid: Option<u32>, op: ModalOp) {
        if let Some(client) = self.client(pid) {
            if client.queue.len() >= MAX_QUEUED {
                client.queue.pop_front();
            }
            client.queue.push_back(op);
        }
    }
}

#[derive(Default)]
pub struct ModalRelay {
    state: Mutex<State>,
    added: Condvar,
}

impl ModalRelay {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next operation for the client `pid`, waiting up to `wait` for one.
    pub fn next(&self, pid: Option<u32>, wait: Duration) -> Option<ModalOp> {
        let mut state = self.state();
        match state.client(pid) {
            Some(client) => client.asked = Instant::now(),
            None => state.clients.push(Client {
                pid,
                queue: VecDeque::new(),
                asked: Instant::now(),
                accounts: BTreeSet::new(),
            }),
        }
        let nothing = |s: &mut State| s.client(pid).is_some_and(|c| c.queue.is_empty());
        let (mut state, _) = self
            .added
            .wait_timeout_while(state, wait, nothing)
            .unwrap_or_else(PoisonError::into_inner);
        let client = state.client(pid)?;
        client.asked = Instant::now();
        client.queue.pop_front()
    }

    /// The client `pid` did not take its answer: it has closed.
    pub fn gone(&self, pid: Option<u32>) {
        let mut state = self.state();
        state.clients.retain(|c| c.pid != pid);
        state.drop_gone();
    }

    /// Hands `toast` to the client whose click is handled now, else to the one `account` is
    /// signed in to, else to the newest; `false` when no loader is there.
    pub fn toast(&self, account: Option<u64>, toast: &Toast) -> bool {
        let mut state = self.state();
        state.drop_gone();
        // No window has an empty id: this only asks for the place.
        let Some(pid) = state.place(account, &Default::default()) else {
            return false;
        };
        let op = ModalOp::Toast {
            kind: match toast.kind {
                ToastKind::Wait => WireToast::Wait,
                ToastKind::Success => WireToast::Success,
                ToastKind::Critical => WireToast::Critical,
            },
            text: toast.text.clone(),
            title: toast.title.clone(),
        };
        state.push(pid, op);
        drop(state);
        self.added.notify_all();
        true
    }

    /// `account` did something in the client `pid`: it is signed in there.
    pub fn signed_in(&self, pid: u32, account: u64) {
        if let Some(client) = self.state().client(Some(pid)) {
            client.accounts.insert(account);
        }
    }
}

impl ModalSink for ModalRelay {
    fn open(&self, plugin: &str, modal: Modal) -> Result<(), String> {
        self.open_as(None, plugin, modal)
    }

    fn open_as(&self, account: Option<u64>, plugin: &str, modal: Modal) -> Result<(), String> {
        let op = ModalOp::Open {
            plugin: plugin.to_string(),
            modal: (&modal).into(),
        };
        // The longest answer this can travel in.
        ipc::encode_line(&Msg::ModalOp {
            id: u64::MAX,
            op: Some(op.clone()),
        })
        .map_err(|e| format!("the window is too large to show: {e}"))?;
        let mut state = self.state();
        state.drop_gone();
        let window = (plugin.to_string(), modal.id.clone());
        let Some(pid) = state.place(account, &window) else {
            return Err("no client window to show it in (PhoeCord's loader is not there)".into());
        };
        let before = state.windows.insert(window, pid);
        if let Some(other) = before.filter(|p| *p != pid) {
            // The plugin has one window of this id: the one in the other client is dead now.
            let close = ModalOp::Close {
                plugin: plugin.to_string(),
                modal: modal.id.clone(),
            };
            state.push(other, close);
        }
        state.push(pid, op);
        drop(state);
        self.added.notify_all();
        Ok(())
    }

    fn close(&self, plugin: &str, id: &str) {
        let mut state = self.state();
        state.drop_gone();
        let window = (plugin.to_string(), id.to_string());
        // Nobody to tell: the window is gone with its client.
        let Some(pid) = state.place(None, &window) else {
            return;
        };
        let pid = state.windows.remove(&window).unwrap_or(pid);
        let op = ModalOp::Close {
            plugin: plugin.to_string(),
            modal: id.to_string(),
        };
        state.push(pid, op);
        drop(state);
        self.added.notify_all();
    }
}

impl ClientLinkSink for ModalRelay {
    fn go(&self, plugin: &str, asked: Asked) -> Result<(), String> {
        let mut state = self.state();
        state.drop_gone();
        let pid = state.place_link(asked.account)?;
        // The loader checks this for its own client; with one client, and
        // one folder said so far, it can be said here already.
        if let ([_], Some(files)) = (
            &state.clients[..],
            phoecord_transport::phoenix_store::only_data_dir(),
        ) {
            on_screen(Some(&files), &asked)?;
        }
        let op = ModalOp::Link {
            plugin: plugin.to_string(),
            url: asked.link.app_url(),
            account: asked.account,
            several: asked.several,
        };
        state.push(pid, op);
        drop(state);
        self.added.notify_all();
        Ok(())
    }
}

/// The one relay of the process.
pub fn shared() -> Arc<ModalRelay> {
    static SHARED: OnceLock<Arc<ModalRelay>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// The proxy's [`phoecord_plugins::outside::Toaster`].
pub fn toast(account: Option<u64>, toast: &Toast) -> bool {
    shared().toast(account, toast)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STABLE: Option<u32> = Some(10);
    const CANARY: Option<u32> = Some(20);

    fn window() -> Modal {
        Modal::new("m", "t")
    }

    /// What the client `pid` is told now: `open`, `close` or nothing.
    fn told(relay: &ModalRelay, pid: Option<u32>) -> Option<&'static str> {
        relay.next(pid, Duration::ZERO).map(|op| match op {
            ModalOp::Open { .. } => "open",
            ModalOp::Close { .. } => "close",
            ModalOp::Link { .. } => "link",
            ModalOp::Toast { .. } => "toast",
        })
    }

    /// Two clients that asked, Canary last.
    fn two() -> ModalRelay {
        let relay = ModalRelay::default();
        assert_eq!((told(&relay, STABLE), told(&relay, CANARY)), (None, None));
        relay
    }

    #[test]
    fn windows_are_refused_until_a_loader_asks_then_handed_over_in_order() {
        // One client the system did not name.
        let relay = ModalRelay::default();
        assert!(relay.open("p", window()).is_err());
        assert_eq!(told(&relay, None), None);
        relay.open("p", window()).unwrap();
        relay.close("p", "m");
        assert_eq!(told(&relay, None), Some("open"));
        assert_eq!(told(&relay, None), Some("close"));
        assert_eq!(told(&relay, None), None);
    }

    #[test]
    fn a_window_and_its_close_go_to_the_client_whose_click_asked() {
        let relay = two();
        ipc::serving(STABLE, || relay.open("p", window())).unwrap();
        assert_eq!(told(&relay, CANARY), None);
        assert_eq!(told(&relay, STABLE), Some("open"));
        // Later, by a timer: where the window is.
        relay.open("p", window()).unwrap();
        relay.close("p", "m");
        assert_eq!(told(&relay, CANARY), None);
        assert_eq!(told(&relay, STABLE), Some("open"));
        assert_eq!(told(&relay, STABLE), Some("close"));
    }

    #[test]
    fn a_click_in_the_other_client_moves_the_window_there() {
        let relay = two();
        ipc::serving(STABLE, || relay.open("p", window())).unwrap();
        assert_eq!(told(&relay, STABLE), Some("open"));
        ipc::serving(CANARY, || relay.open("p", window())).unwrap();
        assert_eq!(told(&relay, STABLE), Some("close"));
        assert_eq!(told(&relay, CANARY), Some("open"));
    }

    #[test]
    fn a_window_nobody_clicked_for_goes_to_its_account_else_to_the_newest_client() {
        let relay = two();
        relay.signed_in(10, 1);
        relay.open_as(Some(1), "p", window()).unwrap();
        assert_eq!(told(&relay, STABLE), Some("open"));
        relay.open_as(Some(2), "q", window()).unwrap();
        assert_eq!(told(&relay, CANARY), Some("open"));
        assert_eq!(told(&relay, STABLE), None);
        // Canary closes: Stable is the one left.
        relay.gone(CANARY);
        relay.open_as(Some(2), "q", window()).unwrap();
        assert_eq!(told(&relay, STABLE), Some("open"));
    }

    #[test]
    fn a_toast_goes_to_its_accounts_client_whole_and_to_nobody_without_a_loader() {
        let toast = Toast {
            kind: ToastKind::Wait,
            text: "Uploading".into(),
            title: "Add Attachments".into(),
        };
        assert!(!ModalRelay::default().toast(Some(1), &toast), "no loader");
        let relay = two();
        relay.signed_in(10, 1);
        assert!(relay.toast(Some(1), &toast));
        assert_eq!(told(&relay, CANARY), None);
        let op = relay.next(STABLE, Duration::ZERO);
        let line = ipc::encode_line(&Msg::ModalOp { id: 1, op }).unwrap();
        assert_eq!(
            ipc::decode_line(&line).unwrap(),
            Msg::ModalOp {
                id: 1,
                op: Some(ModalOp::Toast {
                    kind: WireToast::Wait,
                    text: "Uploading".into(),
                    title: "Add Attachments".into(),
                }),
            }
        );
    }

    fn link(relay: &ModalRelay, account: u64) -> Result<(), String> {
        let url = "https://discord.com/channels/1/2/3";
        let link = phoecord_core::client_link::ClientLink::parse(url).unwrap();
        let asked = Asked {
            link,
            account,
            several: true,
        };
        relay.go("pins", asked)
    }

    #[test]
    fn a_link_goes_to_the_client_that_asked_and_is_never_guessed() {
        assert!(link(&ModalRelay::default(), 1).is_err(), "no loader");
        let relay = two();
        ipc::serving(STABLE, || link(&relay, 1)).unwrap();
        assert_eq!(told(&relay, CANARY), None);
        let op = relay.next(STABLE, Duration::ZERO).unwrap();
        let line = ipc::encode_line(&Msg::ModalOp {
            id: 1,
            op: Some(op),
        })
        .unwrap();
        let Ok(Msg::ModalOp { op: Some(op), .. }) = ipc::decode_line(&line) else {
            panic!("not a modal.op");
        };
        let sent = ModalOp::Link {
            plugin: "pins".into(),
            url: "discord://-/channels/1/2/3".into(),
            account: 1,
            several: true,
        };
        assert_eq!(op, sent);
        // A click in a client whose loader is gone does not reach the other one.
        assert!(ipc::serving(Some(30), || link(&relay, 1)).is_err());
        // No click: the account's client, else nobody.
        assert!(link(&relay, 1).is_err());
        relay.signed_in(10, 1);
        link(&relay, 1).unwrap();
        assert_eq!(told(&relay, STABLE), Some("link"));
        assert_eq!(told(&relay, CANARY), None);
        relay.signed_in(20, 1);
        assert!(link(&relay, 1).is_err(), "in both");
    }

    #[test]
    fn both_clients_may_wait_at_once_and_only_the_right_one_wakes_with_it() {
        let relay = Arc::new(two());
        let wait = |pid| {
            let relay = relay.clone();
            std::thread::spawn(move || relay.next(pid, Duration::from_millis(500)).is_some())
        };
        let (stable, canary) = (wait(STABLE), wait(CANARY));
        std::thread::sleep(Duration::from_millis(50));
        ipc::serving(STABLE, || relay.open("p", window())).unwrap();
        assert!(stable.join().unwrap());
        assert!(!canary.join().unwrap());
    }
}
