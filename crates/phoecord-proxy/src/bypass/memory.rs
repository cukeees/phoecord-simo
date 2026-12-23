//! What worked on which network ([`phoecord_bypass::MEMORY_FILE`]). A network is a salted hash:
//! the file names no network and no address, and nobody can guess one back from it.

use phoecord_bypass::Step;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// The networks kept; the ones used longest ago go first.
const MOST: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub step: Step,
    /// The step that worked for voice, once there was a call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Step>,
    /// Discord's names are resolved over DNS-over-HTTPS.
    #[serde(default)]
    pub doh: bool,
    /// Seconds since the epoch.
    #[serde(default)]
    pub at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub salt: String,
    /// `Settings::pick` as last seen: another number forgets the network in use.
    pub pick: u32,
    pub networks: BTreeMap<String, Entry>,
}

impl Memory {
    /// The file at `path`; a missing or broken one is an empty memory with a new salt.
    pub fn load(path: &Path) -> Memory {
        let mut memory: Memory = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if memory.salt.is_empty() {
            use ring::rand::{SecureRandom, SystemRandom};
            let mut salt = [0u8; 16];
            if SystemRandom::new().fill(&mut salt).is_ok() {
                memory.salt = hex(&salt);
            }
            memory.networks.clear();
        }
        memory
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        phoecord_core::atomic::write_private(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn put(&mut self, network: &str, entry: Entry) {
        self.networks.insert(network.to_string(), entry);
        while self.networks.len() > MOST {
            let oldest = self.networks.iter().min_by_key(|(_, e)| e.at);
            let oldest = oldest.map(|(k, _)| k.clone()).unwrap_or_default();
            self.networks.remove(&oldest);
        }
    }

    /// The name of a network that is told from others by `traits`.
    pub fn name_of(&self, traits: &[u8]) -> String {
        let mut h = ring::digest::Context::new(&ring::digest::SHA256);
        h.update(self.salt.as_bytes());
        h.update(traits);
        hex(&h.finish().as_ref()[..12])
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(at: u64) -> Entry {
        Entry {
            step: Step::Direct,
            voice: None,
            doh: false,
            at,
        }
    }

    #[test]
    fn keeps_the_newest_and_survives_a_broken_file() {
        let dir = std::env::temp_dir().join(format!("phoecord-bypass-mem-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.json");
        let mut m = Memory::load(&path);
        assert_eq!(m.salt.len(), 32);
        for i in 0..60 {
            m.put(&format!("n{i}"), entry(i));
        }
        assert_eq!(m.networks.len(), MOST);
        assert!(!m.networks.contains_key("n9") && m.networks.contains_key("n10"));
        m.save(&path).unwrap();
        assert_eq!(Memory::load(&path), m);
        std::fs::write(&path, "{broken").unwrap();
        assert!(Memory::load(&path).networks.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_networks_name_says_nothing() {
        let (a, b) = (Memory::load(Path::new("")), Memory::load(Path::new("")));
        assert_eq!(a.name_of(b"router"), a.name_of(b"router"));
        assert_ne!(a.name_of(b"router"), a.name_of(b"other"));
        assert_ne!(a.name_of(b"router"), b.name_of(b"router"));
        assert!(a.name_of(b"router").bytes().all(|c| c.is_ascii_hexdigit()));
    }
}
