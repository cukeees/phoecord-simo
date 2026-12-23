//! A plugin written with the SDK that does what authors do by habit (`tests/sdk-guest/`).

mod common;

use phoecord_core::Val;
use phoecord_plugin_runtime::wasm::WasmPlugin;
use phoecord_plugin_runtime::{Chain, NullHost};
use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::time::Duration;

fn chain() -> Chain {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    let wasm = WASM.get_or_init(|| common::build_guest("sdk-guest", "phoecord_sdk_guest"));
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(WasmPlugin::from_bytes(&common::runtime(), wasm).unwrap());
    });
    // The guest calls the host from `new`: the load must not wait for an answer nobody gives.
    let plugin = rx
        .recv_timeout(Duration::from_secs(60))
        .expect("loading the plugin hangs");
    Chain::new(vec![Box::new(plugin)])
}

fn logs(chain: &Chain, event: &str) -> Vec<String> {
    let mut host = NullHost::default();
    chain.dispatch(&mut host, event, &mut Val::map(), &mut vec![]);
    host.logs.retain(|l| !l.starts_with("slow: "));
    host.logs
}

#[test]
fn host_calls_from_new_do_not_hang_the_load_and_are_reported_once() {
    let chain = chain();
    assert_eq!(
        chain.manifests()[0].name,
        "name",
        "`t` answers with the key"
    );
    let first = logs(&chain, "ANY");
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(first[0].contains("while the plugin starts"), "{first:?}");
    assert_eq!(first[1], "early false later false");
    assert_eq!(logs(&chain, "ANY"), ["early false later false"]);
}

#[test]
fn a_panic_is_logged_with_its_place_and_not_its_words() {
    let logs = logs(&chain(), "PANIC").join("\n");
    assert!(logs.contains("panicked at src"), "{logs}");
    assert!(logs.contains("lib.rs:"), "{logs}");
    assert!(!logs.contains("wasi:"), "{logs}");
    assert!(!logs.contains("own words"), "{logs}");
}

/// What `docs/plugins/rights.md` ("Limits on the guest") warns authors of.
#[test]
fn a_print_and_the_clock_and_real_randomness_need_wasi_and_disable_the_plugin() {
    for event in ["PRINT", "TIME", "RANDOM"] {
        let logs = logs(&chain(), event).join("\n");
        assert!(logs.contains("is disabled"), "{event}: {logs}");
        assert!(logs.contains("unknown import: `wasi:"), "{event}: {logs}");
    }
}

#[test]
fn a_hash_map_works_and_has_the_same_order_in_every_run() {
    let order = |chain: &Chain| logs(chain, "HASHMAP").pop().unwrap();
    let (a, b) = (chain(), chain());
    let first = order(&a);
    assert!(first.starts_with("map of 20: "), "{first}");
    assert_eq!(first, order(&b));
    assert_eq!(logs(&a, "ANY"), ["early false later false"], "still runs");
}
