//! Reaching Discord on networks that block it (experimental, off by default; `docs/BYPASS.md`).
//! This is the proxy's part: the light steps for the connections it opens, the checks, the ladder
//! and the flow service's client. With the mode off [`way`] is one atomic read and nothing else
//! here runs.

mod check;
mod conn;
mod dns;
mod driver;
mod flow;
mod hosts;
mod ladder;
mod memory;
mod network;
mod report;
mod shape;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod win;

pub use conn::Out;
pub(crate) use driver::spawn;

use anyhow::Result;
use check::How;
use dns::Doh;
use phoecord_bypass::Part;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::mpsc::UnboundedSender;

/// How Discord's connections go out while the bypass is on.
struct Active {
    how: How,
    doh: Arc<Doh>,
    /// Where connections that died like blocked ones are reported.
    strikes: UnboundedSender<Part>,
}

static ON: AtomicBool = AtomicBool::new(false);
static ACTIVE: RwLock<Option<Arc<Active>>> = RwLock::new(None);

fn set_active(active: Option<Active>) {
    let mut now = ACTIVE.write().unwrap_or_else(|e| e.into_inner());
    ON.store(active.is_some(), Ordering::Release);
    *now = active.map(Arc::new);
}

/// The way to one of Discord's hosts.
pub struct Way {
    active: Arc<Active>,
    part: Part,
}

/// The way to `host` while the bypass is on; `None` when it is off or `host` is not Discord's.
pub fn way(host: &str) -> Option<Way> {
    if !ON.load(Ordering::Acquire) {
        return None;
    }
    let part = hosts::part_of(host)?;
    let active = ACTIVE.read().unwrap_or_else(|e| e.into_inner()).clone()?;
    Some(Way { active, part })
}

impl Way {
    pub async fn connect(self, host: &str, port: u16) -> Result<Out> {
        let Active { how, doh, strikes } = &*self.active;
        let opened = check::connect(doh, host, port, *how).await;
        // The loader judges voice.
        if self.part == Part::Voice {
            return opened;
        }
        match opened {
            Ok(out) => Ok(out.watched(self.part, strikes.clone())),
            Err(e) => {
                let _ = strikes.send(self.part);
                Err(e)
            }
        }
    }
}
