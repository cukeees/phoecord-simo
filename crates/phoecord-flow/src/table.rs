//! The strategies and the hashes, compiled in from `packaging/flow/flow.json`
//! (`scripts/gen_flow.py`). The service takes nothing but a name from outside; everything winws2 is
//! started with is in here.

use serde::Deserialize;
use std::sync::OnceLock;

const JSON: &str = include_str!("../../../packaging/flow/flow.json");

#[derive(Clone, Debug, Deserialize)]
pub struct Strategy {
    pub name: String,
    pub args: Vec<String>,
}

/// A file of the package that winws2 or the kernel reads.
#[derive(Clone, Debug, Deserialize)]
pub struct PinnedFile {
    pub name: String,
    /// Lower-case hex.
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Table {
    /// Raised with every change to Flow; an installed one with a lower number is out of date.
    pub revision: u32,
    pub common: Vec<String>,
    /// In the order to try them.
    pub strategies: Vec<Strategy>,
    pub files: Vec<PinnedFile>,
}

impl Table {
    pub fn names(&self) -> Vec<String> {
        self.strategies.iter().map(|s| s.name.clone()).collect()
    }

    /// winws2's whole command line (without the program) for the strategy `name`.
    pub fn args(&self, name: &str) -> Option<Vec<&str>> {
        let s = self.strategies.iter().find(|s| s.name == name)?;
        Some(
            self.common
                .iter()
                .chain(&s.args)
                .map(String::as_str)
                .collect(),
        )
    }
}

pub fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| serde_json::from_str(JSON).expect("packaging/flow/flow.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strategy_is_found_by_its_exact_name_only() {
        let t = table();
        assert!(t.args("ALT11").is_some());
        for bad in [
            "",
            "alt11",
            "ALT11 ",
            "ALT11\0",
            "..\\ALT11",
            "--wf-raw=true",
        ] {
            assert!(t.args(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn both_countries_are_near_the_top() {
        let names = table().names();
        for want in ["TR1", "ALT11", "ALT", "TR3"] {
            assert!(names[..4].iter().any(|n| n == want), "{want}");
        }
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len());
    }

    /// No path leaves the folder, nothing is written, and every file named is a pinned one.
    #[test]
    fn the_command_lines_read_pinned_files_only() {
        let t = table();
        let pinned = |f: &str| t.files.iter().any(|p| p.name == f);
        for name in t.names() {
            let args = t.args(&name).unwrap();
            for a in &args {
                assert!(a.starts_with("--"), "{name}: {a}");
                assert!(!a.contains(['\\', '/', '"', ' ', '\n']), "{name}: {a}");
                let (key, value) = a.split_once('=').unwrap_or((a, ""));
                assert!(
                    [
                        "--wf-raw",
                        "--lua-init",
                        "--applist",
                        "--blob",
                        "--name",
                        "--new",
                        "--filter-udp",
                        "--filter-tcp",
                        "--filter-l7",
                        "--filter-applist",
                        "--hostlist",
                        "--hostlist-domains",
                        "--payload",
                        "--lua-desync",
                    ]
                    .contains(&key),
                    "{name}: {a}"
                );
                match key {
                    "--hostlist" => assert!(pinned(value), "{a}"),
                    "--lua-init" => assert!(pinned(value.strip_prefix('@').unwrap()), "{a}"),
                    _ => {
                        if let Some((_, f)) = value.split_once('@') {
                            assert!(pinned(f), "{a}");
                        }
                    }
                }
            }
        }
    }

    /// Discord only: every profile has the voice ports or Discord's hosts, and all but Discord's own
    /// discovery packet are bound to the programs.
    #[test]
    fn every_profile_is_discords() {
        let t = table();
        for name in t.names() {
            let args = t.args(&name).unwrap();
            let profiles: Vec<_> = args.split(|a| *a == "--new").collect();
            assert_eq!(profiles.len(), 4, "{name}");
            for p in profiles {
                let ours = p.contains(&"--filter-applist=discord");
                let hosts = p.contains(&"--hostlist=hosts.txt")
                    || p.contains(&"--hostlist-domains=discord.media");
                let tcp = p.iter().any(|a| a.starts_with("--filter-tcp="));
                assert!(ours || p.contains(&"--filter-l7=discord"), "{name}");
                assert_eq!(tcp, hosts, "{name}");
            }
        }
        let hosts = include_str!("../../../packaging/flow/hosts.txt");
        assert!(hosts.lines().any(|h| h == "discord.com"));
        for h in hosts.lines() {
            assert!(h == "dis.gd" || h.contains("discord"), "{h}");
        }
    }

    /// The download holds nothing that no strategy reads.
    #[test]
    fn every_pinned_file_is_used() {
        let t = table();
        for f in &t.files {
            let used = |a: &String| {
                let v = a.split_once('=').map_or("", |(_, v)| v);
                v == f.name || v.split_once('@').is_some_and(|(_, n)| n == f.name)
            };
            // winws2 and what it loads itself.
            let program = [
                "winws2.exe",
                "cygwin1.dll",
                "WinDivert.dll",
                "WinDivert64.sys",
            ];
            assert!(
                program.contains(&f.name.as_str())
                    || t.common.iter().any(used)
                    || t.strategies.iter().any(|s| s.args.iter().any(used)),
                "{} is not used",
                f.name
            );
        }
    }

    #[test]
    fn the_committed_files_are_the_pinned_ones() {
        for (name, bytes) in [
            (
                "filter.txt",
                &include_bytes!("../../../packaging/flow/filter.txt")[..],
            ),
            (
                "hosts.txt",
                &include_bytes!("../../../packaging/flow/hosts.txt")[..],
            ),
        ] {
            let f = table().files.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.sha256, crate::files::sha256_hex(bytes), "{name}");
        }
    }
}
