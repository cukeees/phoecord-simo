mod common;

use common::{TempDir, write_package};
use phoecord_core::{EventKind, Plugin, Val};
use phoecord_plugin_runtime::package::{PackagePlugin, load_dir};
use phoecord_plugin_runtime::{Chain, NullHost, Outcome};
use std::time::Duration;

const MESSAGE_CREATE: EventKind = EventKind::Dispatch {
    name: "MESSAGE_CREATE",
};
const TYPING_START: EventKind = EventKind::Dispatch {
    name: "TYPING_START",
};

#[test]
fn packages_load_validate_and_filter_events() {
    let root = TempDir::new();
    write_package(
        &root.0,
        "good",
        1,
        "events = [\"dispatch:MESSAGE_*\", \"rest_request:POST /channels/*\"]",
    );
    write_package(&root.0, "wrong_api", 2, "events = [\"dispatch\"]");
    // A package whose folder name differs from its id is refused.
    let moved = write_package(&root.0, "moved", 1, "");
    std::fs::rename(&moved, root.0.join("elsewhere")).unwrap();

    let rt = common::runtime();
    let loaded = load_dir(&rt, &root.0);
    assert_eq!(loaded.plugins.len(), 1);
    assert_eq!(loaded.errors.len(), 2, "{:?}", loaded.errors);
    let reasons: String = loaded.errors.iter().map(|(_, e)| e.as_str()).collect();
    assert!(reasons.contains("API v2"), "{reasons}");
    assert!(reasons.contains("folder name"), "{reasons}");

    let plugin = loaded.plugins.into_iter().next().unwrap();
    assert_eq!(plugin.manifest().id, "good");
    // `events` globs become `wants`.
    assert!(plugin.wants(&MESSAGE_CREATE));
    assert!(!plugin.wants(&TYPING_START));
    assert!(plugin.wants(&EventKind::RestRequest {
        method: "POST",
        route: "/channels/1/messages"
    }));
    assert!(!plugin.wants(&EventKind::RestRequest {
        method: "GET",
        route: "/users/@me"
    }));
    assert!(!plugin.wants(&EventKind::Send { op: 3 }));
    assert!(plugin.wants_gateway());

    // Through the chain: a subscribed event is handled, an unsubscribed one never reaches it.
    let chain = Chain::new(vec![Box::new(plugin) as Box<dyn Plugin>]);
    let mut host = NullHost::default();
    assert_eq!(
        chain.dispatch(&mut host, "MESSAGE_CREATE", &mut Val::map(), &mut vec![]),
        Outcome::Changed
    );
    assert_eq!(
        chain.dispatch(&mut host, "TYPING_START", &mut Val::map(), &mut vec![]),
        Outcome::Untouched
    );
    assert!(!chain.wants(&TYPING_START));
}

#[test]
fn a_changed_package_is_reloaded_between_events() {
    let root = TempDir::new();
    let dir = write_package(&root.0, "hot", 1, "events = [\"dispatch:MESSAGE_*\"]");
    let rt = common::runtime();
    let plugin = PackagePlugin::load(&rt, &dir).unwrap();
    plugin.set_check_interval(Duration::ZERO);
    let chain = Chain::new(vec![Box::new(plugin) as Box<dyn Plugin>]);
    let mut host = NullHost::default();
    assert!(chain.wants(&MESSAGE_CREATE));
    assert!(!chain.wants(&TYPING_START));

    // Subscribe to something else: the next question already sees it.
    write_package(&root.0, "hot", 1, "events = [\"dispatch:TYPING_*\"]");
    assert!(!chain.wants(&MESSAGE_CREATE));
    assert!(chain.wants(&TYPING_START));
    assert_eq!(
        chain.dispatch(&mut host, "TYPING_START", &mut Val::map(), &mut vec![]),
        Outcome::Changed
    );
    assert!(
        host.logs.iter().any(|l| l.contains("hot reloaded")),
        "{:?}",
        host.logs
    );

    // A broken new version leaves the old one running, and says why.
    write_package(&root.0, "hot", 1, "events = [\"nonsense\"]");
    host.logs.clear();
    assert_eq!(
        chain.dispatch(&mut host, "TYPING_START", &mut Val::map(), &mut vec![]),
        Outcome::Changed
    );
    assert!(
        host.logs
            .iter()
            .any(|l| l.contains("not reloaded") && l.contains("nonsense")),
        "{:?}",
        host.logs
    );
}

#[test]
fn a_reload_brings_back_a_faulted_plugin() {
    let root = TempDir::new();
    let dir = write_package(&root.0, "flaky", 1, "events = [\"dispatch\"]");
    let rt = common::runtime();
    let plugin = PackagePlugin::load(&rt, &dir).unwrap();
    plugin.set_check_interval(Duration::ZERO);
    let mut host = NullHost::default();
    let chain = Chain::new(vec![Box::new(plugin) as Box<dyn Plugin>]);
    chain.dispatch(&mut host, "PANIC", &mut Val::map(), &mut vec![]);
    assert!(!chain.wants(&MESSAGE_CREATE), "disabled after the fault");

    write_package(&root.0, "flaky", 1, "events = [\"dispatch\"] # fixed");
    assert!(chain.wants(&MESSAGE_CREATE), "reload enables it again");
}

mod live {
    use super::*;
    use phoecord_plugin_runtime::package::PackageSet;

    fn ids(chain: &Chain) -> Vec<String> {
        chain.ids()
    }

    #[test]
    fn a_package_added_after_start_is_loaded_and_a_removed_one_is_gone() {
        let root = TempDir::new();
        write_package(&root.0, "first", 1, "events = [\"dispatch\"]");
        let chain = Chain::default();
        let mut set = PackageSet::new(common::runtime(), root.0.clone());

        let logs = set.sync(&chain);
        assert_eq!(ids(&chain), vec!["first"], "{logs:?}");
        assert!(logs[0].contains("first loaded"), "{logs:?}");
        // Nothing changed: nothing logged, the same instance keeps running.
        let before = chain.dynamic_plugins();
        assert!(set.sync(&chain).is_empty());
        assert!(std::sync::Arc::ptr_eq(
            &before[0],
            &chain.dynamic_plugins()[0]
        ));

        // A new folder is seen on the next scan, after the running one.
        write_package(&root.0, "second", 1, "events = [\"dispatch\"]");
        let logs = set.sync(&chain);
        assert_eq!(ids(&chain), vec!["first", "second"], "{logs:?}");
        assert!(std::sync::Arc::ptr_eq(
            &before[0],
            &chain.dynamic_plugins()[0]
        ));
        let mut host = NullHost::default();
        assert_eq!(
            chain.dispatch(&mut host, "MESSAGE_CREATE", &mut Val::map(), &mut vec![]),
            Outcome::Changed
        );

        // A removed folder is unloaded.
        std::fs::remove_dir_all(root.0.join("first")).unwrap();
        let logs = set.sync(&chain);
        assert_eq!(ids(&chain), vec!["second"]);
        assert!(
            logs.iter().any(|l| l.contains("first unloaded")),
            "{logs:?}"
        );
    }

    #[test]
    fn a_broken_new_package_is_reported_once_and_does_not_break_the_chain() {
        let root = TempDir::new();
        write_package(&root.0, "good", 1, "events = [\"dispatch\"]");
        let chain = Chain::default();
        let mut set = PackageSet::new(common::runtime(), root.0.clone());
        set.sync(&chain);

        // Wrong API version, and a package whose wasm is not there yet (still being copied).
        write_package(&root.0, "bad", 2, "");
        write_package(&root.0, "partial", 1, "events = [\"dispatch\"]");
        std::fs::remove_file(root.0.join("partial/plugin.wasm")).unwrap();
        let logs = set.sync(&chain);
        assert_eq!(ids(&chain), vec!["good"]);
        assert_eq!(logs.len(), 2, "{logs:?}");
        assert!(logs.iter().any(|l| l.contains("API v2")), "{logs:?}");
        // Not retried (and not logged again) until its files change.
        assert!(set.sync(&chain).is_empty());
        let mut host = NullHost::default();
        assert_eq!(
            chain.dispatch(&mut host, "MESSAGE_CREATE", &mut Val::map(), &mut vec![]),
            Outcome::Changed
        );

        // The copy finishes: the package loads on the next scan.
        std::fs::copy(
            root.0.join("good/plugin.wasm"),
            root.0.join("partial/plugin.wasm"),
        )
        .unwrap();
        set.sync(&chain);
        assert_eq!(ids(&chain), vec!["good", "partial"]);
    }

    #[test]
    fn built_in_plugins_come_first_and_keep_their_ids() {
        use phoecord_core::{EventKind, Host, Manifest, Verdict};
        struct Builtin(Manifest);
        impl Plugin for Builtin {
            fn manifest(&self) -> &Manifest {
                &self.0
            }
            fn wants(&self, _: &EventKind) -> bool {
                true
            }
            fn on_event(&self, _: &mut dyn Host, _: phoecord_core::Event<'_>) -> Verdict {
                Verdict::Pass
            }
        }
        let root = TempDir::new();
        write_package(&root.0, "taken", 1, "events = [\"dispatch\"]");
        write_package(&root.0, "free", 1, "events = [\"dispatch\"]");
        let manifest = |id: &str| Manifest::new(id, id, "0", String::new());
        let chain = Chain::new(vec![Box::new(Builtin(manifest("taken"))) as Box<dyn Plugin>]);
        let strings = std::sync::Arc::new(phoecord_i18n::PluginStrings::new());
        strings.set("taken", "en", "title = Built in");
        let mut set =
            PackageSet::new(common::runtime(), root.0.clone()).with_strings(strings.clone());
        let logs = set.sync(&chain);
        assert_eq!(strings.t("taken", "en", "title", &[]), "Built in");
        assert_eq!(ids(&chain), vec!["taken", "free"]);
        assert!(
            logs.iter().any(|l| l.contains("taken not loaded")),
            "{logs:?}"
        );
        // Said once: the package is not compiled again on every later scan.
        assert!(set.sync(&chain).is_empty());
        // Enabling still works across both segments.
        chain.set_enabled(["free".to_string()]);
        assert_eq!(chain.enabled_ids(), vec!["free"]);
    }

    /// What a package update or an author's edit changes in `plugin.toml` counts at once, not
    /// only its events and rights.
    #[test]
    fn a_changed_manifest_is_the_running_one() {
        let root = TempDir::new();
        write_package(&root.0, "hot", 1, "events = [\"dispatch\"]");
        let chain = Chain::default();
        let mut set = PackageSet::new(common::runtime(), root.0.clone());
        set.sync(&chain);
        write_package(
            &root.0,
            "hot",
            1,
            "events = [\"dispatch\"]\nfetch = [\"api.example.com\"]\n\
             [[menu]]\nid = \"a\"\nlabel = \"a\"\n\
             [[setting]]\nkey = \"s\"\nkind = \"bool\"\ndefault = true\nlabel = \"s\"",
        );
        let logs = set.sync(&chain);
        assert_eq!(logs, vec!["plugin hot reloaded"]);
        let m = &chain.manifests()[0];
        assert_eq!(m.fetch, vec!["api.example.com"]);
        assert_eq!((m.menu.len(), m.settings.len()), (1, 1));
        assert!(set.sync(&chain).is_empty());

        // A broken edit: said once, the last good one stays.
        write_package(&root.0, "hot", 1, "events = [\"nonsense\"]");
        let logs = set.sync(&chain);
        assert!(
            logs.len() == 1 && logs[0].contains("not reloaded"),
            "{logs:?}"
        );
        assert_eq!(chain.manifests()[0].fetch, vec!["api.example.com"]);
        assert!(set.sync(&chain).is_empty());
    }

    /// A plugin that waits for a slow site while its package changes: the swap waits for nobody
    /// and other events are not held up.
    #[test]
    fn a_reload_does_not_wait_for_an_event_in_flight() {
        use phoecord_core::{Host, HostResponse};
        use std::sync::mpsc::{Receiver, Sender, channel};
        use std::time::Duration;
        struct Slow(NullHost, Sender<()>, Receiver<()>);
        impl Host for Slow {
            fn setting(&self, _: &str) -> Option<Val> {
                None
            }
            fn kv_get(&self, _: &str) -> Option<Val> {
                None
            }
            fn kv_set(&mut self, _: &str, _: Val) {}
            fn self_id(&self) -> Option<u64> {
                None
            }
            fn notify(&mut self, _: &str, _: &str) {}
            fn log(&mut self, m: &str) {
                self.0.log(m);
            }
            fn emit_send(&mut self, _: i64, _: Val) {}
            fn guild_emojis(&self, _: u64) -> Vec<u64> {
                Vec::new()
            }
            fn channel_guild(&self, _: u64) -> Option<u64> {
                None
            }
            fn fetch_with(
                &mut self,
                _: &str,
                _: &str,
                _: &[(&str, &str)],
                _: Option<&Val>,
            ) -> Result<HostResponse, String> {
                self.1.send(()).unwrap();
                let _ = self.2.recv_timeout(Duration::from_secs(20));
                Ok(HostResponse::new(204))
            }
        }
        impl phoecord_core::ChainHost for Slow {}

        let extra = "events = [\"dispatch\"]\nrights = [\"fetch\"]";
        let root = TempDir::new();
        write_package(&root.0, "hot", 1, extra);
        let chain = std::sync::Arc::new(Chain::default());
        let mut set = PackageSet::new(common::runtime(), root.0.clone());
        set.sync(&chain);

        let (asked_tx, asked) = channel();
        let (answer, answer_rx) = channel();
        let c = chain.clone();
        let busy = std::thread::spawn(move || {
            let mut host = Slow(NullHost::default(), asked_tx, answer_rx);
            c.dispatch(&mut host, "FETCH_WITH", &mut Val::map(), &mut vec![])
        });
        asked.recv_timeout(Duration::from_secs(20)).unwrap();
        write_package(&root.0, "hot", 1, &format!("{extra} # new"));
        let (done_tx, done) = channel();
        let c = chain.clone();
        std::thread::spawn(move || {
            let logs = set.sync(&c);
            let mut host = NullHost::default();
            c.dispatch(&mut host, "MESSAGE_CREATE", &mut Val::map(), &mut vec![]);
            let _ = done_tx.send(logs);
        });
        let logs = done.recv_timeout(Duration::from_secs(15));
        let _ = answer.send(());
        assert_eq!(logs.expect("the reload waits"), vec!["plugin hot reloaded"]);
        assert!(matches!(busy.join().unwrap(), Outcome::Replied { .. }));
    }

    #[test]
    fn a_stopped_package_says_why_until_it_is_reloaded() {
        use phoecord_plugin_runtime::StopKind;
        use phoecord_plugin_runtime::wasm::{WasmLimits, WasmRuntime};
        let slow = || {
            WasmRuntime::with_limits(WasmLimits {
                event_timeout: Duration::ZERO,
                max_overruns: 1,
                ..WasmLimits::default()
            })
            .unwrap()
        };
        for (event, kind, detail, rt) in [
            ("PANIC", StopKind::Trap, "", common::quick_runtime()),
            (
                "LOOP",
                StopKind::Endless,
                "interrupt",
                common::quick_runtime(),
            ),
            ("HOG", StopKind::Memory, "memory", common::runtime()),
            ("NOOP", StopKind::Slow, "overruns", slow()),
            ("BAD_TREE", StopKind::BadAnswer, "empty", common::runtime()),
        ] {
            let root = TempDir::new();
            write_package(&root.0, "hot", 1, "events = [\"dispatch\"]");
            let chain = Chain::default();
            let mut set = PackageSet::new(rt, root.0.clone());
            set.sync(&chain);
            assert!(chain.stopped("hot").is_none() && chain.crashed_ids().is_empty());
            let mut host = NullHost::default();
            chain.dispatch(&mut host, event, &mut Val::map(), &mut vec![]);
            let stopped = chain.stopped("hot").expect(event);
            assert_eq!(stopped.kind, kind, "{event}: {stopped:?}");
            assert!(stopped.detail.contains(detail), "{event}: {stopped:?}");
            assert!(!stopped.detail.contains('\n'), "{event}: {stopped:?}");
            assert!(chain.is_crashed("hot"));
            assert_eq!(chain.crashed_ids(), ["hot"]);
            assert!(chain.enabled_ids().is_empty(), "{event}: its menu goes too");

            set.reload(&chain, "hot").unwrap();
            assert!(chain.stopped("hot").is_none(), "{event}: a fresh start");
            write_package(&root.0, "hot", 1, "events = [\"dispatch\"] # new");
            chain.dispatch(&mut host, event, &mut Val::map(), &mut vec![]);
            assert!(chain.is_crashed("hot"), "{event}");
            set.sync(&chain);
            assert!(!chain.is_crashed("hot"), "{event}");
        }
    }
}
