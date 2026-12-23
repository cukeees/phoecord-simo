//! `ClientAccessGate`'s reader override (task 2.4.26): makes Phoenix's sign-in path always see
//! "no gate" (2), the same value a missing gate reads as.
//!
//! **Policy.** `docs/phase-2/AGENTS.md` carried a flat "no access-gate bypass" rule since Phase 2
//! started. The owner lifted that rule for this task specifically (ledger, 2026-12-05); see
//! `docs/phase-2/AGENTS.md`'s current wording for the rule as it now stands.
//!
//! **How the target is found.** [`crate::locators::access_gate`] runs the reference mod's own shape live
//! against the loaded image (string anchor, two calls deep, a small stub) instead of a masked AOB
//! table entry: there is no `access_gate_read` row in `signatures/phoenix.toml`, on purpose, and
//! none is needed by this hook (that locator's module doc explains why, and notes the separate,
//! not-yet-wired port of the same function in `phoecord-sigs`). A failed search costs only
//! this one feature, the same rule every locator here follows: `early_install` never panics out,
//! and `status()` says why if the search found zero or more than one candidate.
//!
//! **Live-verified (2026-12-05).** Run against real Phoenix 0.1.0.2498 — a build with no entry in
//! `signatures/phoenix.toml` at all, so every AOB-based hook in this loader stayed off — with and
//! without another mod's own `phoenix.dll` also injected (`[phoenix] also_inject`): same rva both
//! times (`0x737cd8d`), ruling out the reference mod as the actual source of the effect. The owner confirmed
//! on the account that the blocked sign-in page was gone, both runs.
//!
//! **Cost of the search, and the fix.** The first run also showed the cost of that search: it
//! walks the whole `.text` section once ([`crate::locators::index::CallIndex::build`], on
//! Phoenix's own ~300 MB exe), measured over a second, synchronously in `DllMain` — before the
//! client's own startup code runs at all, so every launch felt that same delay in full READY,
//! member lists, everything (owner, live, 2026-12-05). [`Cache`] fixes this the same way
//! `crate::structural::Cache` already does for the bigger structural-locator result: the rva is
//! found once per build and kept in `%LOCALAPPDATA%\PhoeCord\access-gate.json`, by file version
//! (the `.text` hash is not known this early either). As in `crate::structural::Cache` (#1160), an
//! entry is used only by the release and the locator code that wrote it, and only while the code at
//! its rva is still the code that was found: a rebuilt client of the same version, or a damaged
//! file, is searched again instead of getting a jump at a stale address before it starts.

#[cfg(all(windows, target_arch = "x86_64"))]
pub use imp::*;

#[cfg(all(windows, target_arch = "x86_64"))]
mod imp {
    use crate::hooks::early;
    use crate::structural::{PHOECORD, PROBE_LEN, PROBE_SKIP};
    use serde::{Deserialize, Serialize};
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::time::Instant;

    /// The most builds kept; the oldest go first (same figure as `structural::Cache`).
    const KEEP: usize = 8;

    /// The found rva and what it was found by, so a repeat launch of the same build skips the scan
    /// (module doc). A file of before 1.4.4 (`[version, rva]` pairs) does not read as this and is
    /// an empty cache: the reader is searched once more.
    #[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
    struct Entry {
        version: String,
        rva: u32,
        /// The locator code and the PhoeCord release that found it.
        source: String,
        phoecord: String,
        /// The reader's code when it was found ([`code_at`]).
        code: String,
    }

    /// Reads the code at an rva as [`Entry::code`] keeps it; `None` where no function starts.
    pub(crate) type ReadCode<'a> = dyn Fn(u32) -> Option<String> + 'a;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// [`Entry::code`] of the function at `rva` of the mapped image: its bytes past those a detour
    /// overwrites (`structural::PROBE_SKIP`), as hex.
    fn code_at(image: &crate::locators::Image<'_>, rva: u32) -> Option<String> {
        if !crate::locators::access_gate::is_function_start(image, rva) {
            return None;
        }
        let bytes = image.text.at(rva.checked_add(PROBE_SKIP)?)?;
        Some(hex(bytes.get(..PROBE_LEN)?))
    }

    /// A handful of entries, read and written whole. Kept apart from `crate::structural::Cache`
    /// (its own file, `access-gate.json`): that one holds `phoecord_sigs::targets::Targets`, a type
    /// this hook does not use (module doc).
    #[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
    pub(crate) struct Cache {
        entries: Vec<Entry>,
    }

    impl Cache {
        /// Where the cache lives: `%LOCALAPPDATA%\PhoeCord\access-gate.json`.
        fn default_path(local_app_data: Option<std::ffi::OsString>) -> Option<PathBuf> {
            Some(
                PathBuf::from(local_app_data?)
                    .join("PhoeCord")
                    .join("access-gate.json"),
            )
        }

        /// The cache at `path`; a missing or unreadable file is an empty cache.
        pub(crate) fn load(path: &Path) -> Cache {
            std::fs::read(path)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default()
        }

        /// Writes through a temporary file, so a crash never leaves half a file.
        pub(crate) fn save(&self, path: &Path) -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec(self)?)?;
            std::fs::rename(&tmp, path)
        }

        /// The rva kept for `version`, if this release's locators found it and its code is still
        /// what `read` reads there.
        pub(crate) fn get(&self, version: &str, read: &ReadCode<'_>) -> Option<u32> {
            self.entries
                .iter()
                .find(|e| !version.is_empty() && e.version == version)
                .filter(|e| e.source == phoecord_sigs::SOURCE && e.phoecord == PHOECORD)
                .filter(|e| read(e.rva).is_some_and(|code| code == e.code))
                .map(|e| e.rva)
        }

        /// Remembers `rva`, whose code is `code`, for `version`, replacing that version's older
        /// entry. A build without a version is not told from another: nothing is kept for it.
        pub(crate) fn put(&mut self, version: &str, rva: u32, code: String) {
            if version.is_empty() {
                return;
            }
            self.entries.retain(|e| e.version != version);
            self.entries.push(Entry {
                version: version.to_string(),
                rva,
                source: phoecord_sigs::SOURCE.to_string(),
                phoecord: PHOECORD.to_string(),
                code,
            });
            let extra = self.entries.len().saturating_sub(KEEP);
            self.entries.drain(..extra);
        }
    }

    /// The cache at its default path; a missing `%LOCALAPPDATA%` is an empty cache, same as a
    /// missing or unreadable file (a write that fails just means the next launch searches again,
    /// not an install error, so nothing here needs to tell that case apart from a cache miss).
    fn load_cache() -> Cache {
        Cache::default_path(phoecord_core::portable::local_app_data())
            .map(|p| Cache::load(&p))
            .unwrap_or_default()
    }

    /// Adds what was found on `version` to the cache at its default path and saves it; any failure (no
    /// `%LOCALAPPDATA%`, a read-only profile) is silently not fatal, for the reason [`load_cache`]
    /// gives.
    fn save_rva(version: &str, rva: u32, code: Option<String>) {
        let Some(code) = code.filter(|_| !version.is_empty()) else {
            return;
        };
        let Some(path) = Cache::default_path(phoecord_core::portable::local_app_data()) else {
            return;
        };
        let mut cache = Cache::load(&path);
        cache.put(version, rva, code);
        let _ = cache.save(&path);
    }

    /// Whether the detour answers "no gate" (2) instead of calling through to the real reader.
    /// `false` makes the hook a plain pass-through (the detour jumps straight to the relocated
    /// original without reading or writing any register), not a removal of the hook: removing a
    /// live detour needs every other thread suspended ([`crate::hook::while_suspended`]), which
    /// this module's `configure` (called from the worker thread, well after `early_install`) does
    /// not do, matching `client_state`'s own `configure`.
    static ENABLED: AtomicBool = AtomicBool::new(true);
    /// Entry of the relocated original reader, read by the detour's `jmp` when disabled.
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    /// RVA the early hook went in at; `0` when it did not.
    static INSTALLED_RVA: AtomicU32 = AtomicU32::new(0);
    /// What `early_install` did, for the worker to log (`DllMain` does not log).
    static STATUS: OnceLock<String> = OnceLock::new();

    /// Installs the detour from `DllMain`, before the client runs; never panics out. The result is
    /// kept for [`status`]. The search is live (module doc): nothing here depends on
    /// `signatures/*.toml` having an entry for this build.
    pub fn early_install() {
        // Used to skip this for Discord's early-access Phoenix (`Discord\phoenix-x.y.z`) on the
        // assumption that copy's account already had access, so there was no gate to bypass. A
        // live report (boggymc, 2026-12-12) showed that account blocked on exactly that build, so
        // the assumption was wrong: the gate is per-account on Discord's side, not tied to which
        // folder the exe runs from. The hook now always installs.
        let started = Instant::now();
        let line = match std::panic::catch_unwind(try_install) {
            Ok(Ok(rva)) => {
                INSTALLED_RVA.store(rva, Ordering::Release);
                format!(
                    "access_gate hook in at rva {rva:#x} before the client started ({} ms)",
                    started.elapsed().as_millis()
                )
            }
            Ok(Err(e)) => format!("access_gate hook off: {e}"),
            Err(_) => "access_gate hook off: the early install panicked".into(),
        };
        let _ = STATUS.set(line);
    }

    fn try_install() -> Result<u32, String> {
        early::with_image(|base, version, image| {
            let rva = match load_cache().get(version, &|rva| code_at(image, rva)) {
                Some(rva) => rva,
                None => {
                    let found =
                        crate::locators::access_gate::find(image).map_err(|e| e.to_string())?;
                    save_rva(version, found.value.rva, code_at(image, found.value.rva));
                    found.value.rva
                }
            };
            hook_at(base, rva)?;
            Ok(rva)
        })
    }

    /// Puts [`entry`] over the reader at `base + rva` and turns it on (the other threads held
    /// meanwhile, none inside the patch site: `HookSet::install_all`).
    fn hook_at(base: usize, rva: u32) -> Result<(), String> {
        let target = base + rva as usize;
        let mut set = crate::hook::global()
            .lock()
            .map_err(|_| "the hook set is poisoned")?;
        let before = set.len();
        // SAFETY: `target` is the entry of the `ClientAccessGate` reader a locator found (the
        // live one here, the structural one for `late_install`, or the cached rva either found
        // on an earlier launch of this version). `entry` reads no argument and, enabled, writes
        // only `al` before returning; disabled, it reads and writes nothing and jumps straight
        // to the relocated original, so it is a safe stand-in for any calling convention the
        // real reader actually uses.
        let hook = unsafe { set.add(target as *const (), entry as *const ()) }
            .map_err(|e| e.to_string())?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        set.install_since(before).map_err(|e| e.to_string())
    }

    /// [`code_at`] of the running client at `base`, for a reader the structural locator found.
    pub(crate) fn code_in_memory(base: usize, rva: u32) -> Option<String> {
        use crate::hooks::abi::Memory;
        let mut bytes = [0u8; PROBE_LEN];
        let at = base.checked_add(rva.checked_add(PROBE_SKIP)? as usize)?;
        crate::hooks::ProcessMemory
            .read(at, &mut bytes)
            .then(|| hex(&bytes))
    }

    /// The worker's second chance (#1135), for when [`early_install`] stayed off: hooks the reader
    /// at the rva the structural locator found (`phoecord_sigs::locate::access_gate`), a few
    /// seconds into the run rather than before it. That is still in time: the sign-in path asks
    /// the reader again on every render, so the access screen goes as soon as the hook is in.
    /// The rva is also cached for `version`, so the next launch of this build hooks it early.
    /// Does nothing when the early hook is already in or `[phoenix] access_gate` is off.
    pub fn late_install(
        base: usize,
        version: &str,
        structural: Result<u32, String>,
    ) -> Option<String> {
        if installed() {
            return None;
        }
        if !ENABLED.load(Ordering::Acquire) {
            return Some("access_gate: left as it is ([phoenix] access_gate = false)".into());
        }
        let rva = match structural {
            Ok(rva) => rva,
            Err(e) => {
                return Some(format!(
                    "access_gate: off (the early hook is off and the structural locator missed: {e})"
                ));
            }
        };
        let started = Instant::now();
        Some(match hook_at(base, rva) {
            Ok(()) => {
                INSTALLED_RVA.store(rva, Ordering::Release);
                save_rva(version, rva, code_in_memory(base, rva));
                format!(
                    "access_gate: hook in at rva {rva:#x} from the structural locator, late \
                     ({} ms; the early hook was off), cached for the next launch",
                    started.elapsed().as_millis()
                )
            }
            Err(e) => format!("access_gate: off (late hook at rva {rva:#x} failed: {e})"),
        })
    }

    /// `[phoenix] access_gate` from the config.
    pub fn configure(on: bool) {
        ENABLED.store(on, Ordering::Release);
    }

    /// Whether `[phoenix] access_gate` is on (after [`configure`]).
    pub fn enabled() -> bool {
        ENABLED.load(Ordering::Acquire)
    }

    /// Whether the early hook is in.
    pub fn installed() -> bool {
        INSTALLED_RVA.load(Ordering::Acquire) != 0
    }

    /// What [`early_install`] did.
    pub fn status() -> Option<&'static str> {
        STATUS.get().map(String::as_str)
    }

    /// The detour: reads no argument. Enabled, it answers "no gate" (2) in `al` and returns, never
    /// touching anything the real reader's caller did not already expect changed (a return value).
    /// Disabled, it reads and writes nothing of its own and jumps straight to the relocated
    /// original, so the real reader runs exactly as it would unhooked — a true pass-through, not a
    /// best-effort forward of arguments this module does not know the count or types of.
    #[unsafe(naked)]
    unsafe extern "C" fn entry() {
        std::arch::naked_asm!(
            "cmp byte ptr [rip + {enabled}], 0",
            "je 2f",
            "mov al, 2",
            "ret",
            "2:",
            "jmp qword ptr [rip + {original}]",
            enabled = sym ENABLED,
            original = sym ORIGINAL,
        );
    }

    // The detour above touches live process memory and the real reader's calling convention is
    // not verified by a unit test (see the module doc for the live run that did verify it):
    // nothing here is unit-testable without assuming facts this module does not have. `locators::
    // access_gate` has its own mock-`Image` tests for the search itself; what follows tests only
    // this module's own `Cache`.
    #[cfg(test)]
    mod cache_tests {
        use super::*;

        /// A client whose every function's code reads as `code`.
        fn reads(code: &str) -> impl Fn(u32) -> Option<String> {
            let code = code.to_string();
            move |_| Some(code.clone())
        }

        fn put(cache: &mut Cache, version: &str, rva: u32) {
            cache.put(version, rva, "aa".into());
        }

        #[test]
        fn a_version_once_put_comes_back_and_a_second_version_does_not_evict_it() {
            let mut cache = Cache::default();
            assert_eq!(cache.get("0.1.0.2498", &reads("aa")), None);
            put(&mut cache, "0.1.0.2498", 0x737cd8d);
            assert_eq!(cache.get("0.1.0.2498", &reads("aa")), Some(0x737cd8d));
            put(&mut cache, "0.1.0.2500", 0x1234);
            assert_eq!(cache.get("0.1.0.2498", &reads("aa")), Some(0x737cd8d));
            assert_eq!(cache.get("0.1.0.2500", &reads("aa")), Some(0x1234));
        }

        #[test]
        fn putting_a_version_again_replaces_its_old_rva() {
            let mut cache = Cache::default();
            put(&mut cache, "0.1.0.2498", 0x1);
            put(&mut cache, "0.1.0.2498", 0x2);
            assert_eq!(cache.get("0.1.0.2498", &reads("aa")), Some(0x2));
            assert_eq!(
                cache.entries.len(),
                1,
                "no duplicate entry for the same version"
            );
        }

        #[test]
        fn other_code_another_release_or_no_function_there_is_no_hit() {
            let mut cache = Cache::default();
            put(&mut cache, "2.0.101989", 0x1000);
            assert_eq!(cache.get("2.0.101989", &reads("bb")), None, "rebuilt");
            assert_eq!(cache.get("2.0.101989", &|_| None), None, "no function");
            cache.entries[0].phoecord = "0.0.1".into();
            assert_eq!(cache.get("2.0.101989", &reads("aa")), None, "a release");
            put(&mut cache, "2.0.101989", 0x1000);
            cache.entries[0].source = "other".into();
            assert_eq!(cache.get("2.0.101989", &reads("aa")), None, "locators");
        }

        #[test]
        fn a_build_without_a_version_is_never_kept_nor_found() {
            let mut cache = Cache::default();
            put(&mut cache, "", 0x1000);
            assert_eq!(cache, Cache::default());
            put(&mut cache, "2.0.101989", 0x1000);
            cache.entries[0].version.clear();
            assert_eq!(cache.get("", &reads("aa")), None);
        }

        #[test]
        fn the_code_kept_is_the_functions_own_past_the_patch() {
            let mut text = vec![0x90u8; 0x100];
            text[0x40 + PROBE_SKIP as usize..][..PROBE_LEN].fill(0xab);
            let image = |start| crate::locators::Image {
                text: crate::locators::Region {
                    rva: 0x1000,
                    bytes: &text,
                },
                rdata: crate::locators::Region {
                    rva: 0x8000,
                    bytes: b"",
                },
                functions: vec![(start, start + 0x40)],
                image_base: 0,
            };
            assert_eq!(
                code_at(&image(0x1040), 0x1040),
                Some("ab".repeat(PROBE_LEN))
            );
            assert_eq!(code_at(&image(0x1000), 0x1040), None, "no function start");
            assert_eq!(code_at(&image(0x10f0), 0x10f0), None, "past the code");
            assert_eq!(code_at(&image(0x1040), 0x9000), None, "outside the code");
        }

        #[test]
        fn only_the_most_recent_builds_are_kept() {
            let mut cache = Cache::default();
            for i in 0..KEEP + 3 {
                put(&mut cache, &format!("0.1.0.{i}"), i as u32);
            }
            assert_eq!(cache.entries.len(), KEEP);
            assert_eq!(
                cache.get("0.1.0.0", &reads("aa")),
                None,
                "oldest was evicted"
            );
            assert_eq!(
                cache.get(&format!("0.1.0.{}", KEEP + 2), &reads("aa")),
                Some((KEEP + 2) as u32)
            );
        }

        #[test]
        fn a_round_trip_through_disk_survives_and_a_broken_or_old_file_is_an_empty_cache() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("PhoeCord").join("access-gate.json");
            let mut cache = Cache::default();
            put(&mut cache, "0.1.0.2498", 0x737cd8d);
            cache.save(&path).unwrap();
            assert_eq!(
                Cache::load(&path).get("0.1.0.2498", &reads("aa")),
                Some(0x737cd8d)
            );
            std::fs::write(&path, b"{not json").unwrap();
            assert_eq!(Cache::load(&path), Cache::default());
            // Written before 1.4.4.
            std::fs::write(&path, br#"{"entries":[["2.0.101989",108340624]]}"#).unwrap();
            assert_eq!(Cache::load(&path), Cache::default());
        }

        #[test]
        fn default_path_is_under_phoecord_in_local_app_data() {
            assert_eq!(Cache::default_path(None), None);
            let path = Cache::default_path(Some("C:\\Users\\x\\AppData\\Local".into())).unwrap();
            assert_eq!(
                path,
                std::path::PathBuf::from(
                    "C:\\Users\\x\\AppData\\Local\\PhoeCord\\access-gate.json"
                )
            );
        }
    }
}
