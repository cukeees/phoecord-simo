//! What a user carries over from the last release, and a config that changes under way:
//! every setting of 1.4.4 is still there with the same meaning (`tests/settings-1.4.4.json`), and
//! plugins switched on and off while events come in on several connections neither hang nor crash.

use phoecord_core::Val;
use phoecord_plugin_runtime::Chain;
use phoecord_transport::config::Config;
use phoecord_transport::{Engine, host::Shared};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Settings that are gone or changed on purpose since the list was made: `plugin.key` and why.
const CHANGED: &[(&str, &str)] = &[];

fn here(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(file)
}

/// `plugin -> key -> {kind, options}` of every built-in plugin.
fn settings() -> Value {
    let mut all = serde_json::Map::new();
    for plugin in phoecord_plugins::builtin() {
        let m = plugin.manifest();
        let of: serde_json::Map<String, Value> = m
            .settings
            .iter()
            .map(|s| {
                let options: Vec<Value> = s.options.iter().map(Val::to_json).collect();
                let about = json!({"kind": s.kind.name(), "options": options});
                (s.key.clone(), about)
            })
            .collect();
        all.insert(m.id.clone(), of.into());
    }
    all.into()
}

/// A setting renamed, retyped or without one of its choices is a setting the user silently loses.
/// After a release: `PHOECORD_WRITE_SETTINGS=1 cargo test -p phoecord-transport --test
/// upgrade_and_reload` writes the list anew.
#[test]
fn every_setting_of_the_last_release_still_means_the_same() {
    let file = here("tests/settings-1.4.4.json");
    let now = settings();
    if std::env::var_os("PHOECORD_WRITE_SETTINGS").is_some() {
        std::fs::write(&file, serde_json::to_string_pretty(&now).unwrap() + "\n").unwrap();
    }
    let then: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let mut lost = Vec::new();
    for (id, settings) in then.as_object().unwrap() {
        let Some(plugin) = now.get(id) else {
            lost.push(format!("{id}: the plugin is gone"));
            continue;
        };
        for (key, before) in settings.as_object().unwrap() {
            let name = format!("{id}.{key}");
            if CHANGED.iter().any(|(changed, _)| *changed == name) {
                continue;
            }
            let after = &plugin[key];
            if after["kind"] != before["kind"] {
                lost.push(format!(
                    "{name}: was {}, is {}",
                    before["kind"], after["kind"]
                ));
            }
            for option in before["options"].as_array().unwrap() {
                if !after["options"]
                    .as_array()
                    .is_some_and(|o| o.contains(option))
                {
                    lost.push(format!("{name}: the choice {option} is gone"));
                }
            }
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

fn frames() -> Vec<Value> {
    let dir = here("../../tests/fixtures/phoenix");
    [
        "READY",
        "GUILD_CREATE",
        "MESSAGE_CREATE",
        "MESSAGE_UPDATE",
        "PRESENCE_UPDATE",
        "MESSAGE_DELETE",
    ]
    .iter()
    .map(|name| {
        let text = std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap();
        serde_json::from_str(&text).unwrap()
    })
    .collect()
}

#[test]
fn plugins_switched_while_events_come_in_neither_hang_nor_crash() {
    let dir = std::env::temp_dir().join(format!("phoecord-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let chain = Chain::new(phoecord_plugins::builtin());
    let ids = chain.ids();
    let config = |on: &dyn Fn(usize) -> bool| {
        let mut cfg = Config::default();
        for (n, id) in ids.iter().enumerate() {
            cfg.set_enabled(id, on(n)).unwrap();
        }
        cfg
    };
    let sets = [
        config(&|_| true),
        config(&|_| false),
        config(&|n| n % 2 == 0),
        config(&|n| n % 2 == 1),
    ];
    let shared = Shared::with_notifier(dir.clone(), Box::new(|_, _| {}));
    let engine = Arc::new(Engine::new(chain, shared, sets[0].clone()));
    let stop = Arc::new(AtomicBool::new(false));
    let (done, finished) = mpsc::channel();
    for account in 1..=3 {
        let (engine, stop, done) = (engine.clone(), stop.clone(), done.clone());
        std::thread::spawn(move || {
            let frames = frames();
            let mut rounds = 0;
            while !stop.load(Ordering::Relaxed) || rounds == 0 {
                for frame in &frames {
                    engine.on_dispatch_as(Some(account), Val::from_json(frame.clone()));
                    let mut body = json!([frame["d"]]);
                    let mut page = Val::from_json(body.take());
                    let route = "/channels/1/messages";
                    engine.on_response_as(Some(account), "GET", route, None, 200, &mut page);
                }
                rounds += 1;
            }
            let _ = done.send(());
        });
    }
    let switcher = (engine.clone(), stop.clone());
    std::thread::spawn(move || {
        for round in 0..200 {
            switcher.0.apply(sets[round % sets.len()].clone());
            std::thread::sleep(Duration::from_millis(5));
        }
        switcher.0.apply(sets[0].clone());
        switcher.1.store(true, Ordering::Relaxed);
        let _ = done.send(());
    });
    for _ in 0..4 {
        // Far beyond what a loaded machine needs: only a deadlock takes this long.
        let waited = finished.recv_timeout(Duration::from_secs(60));
        waited.expect("a thread hangs or died");
    }
    assert_eq!(engine.chain.crashed_ids(), Vec::<String>::new());
    assert!(
        engine.chain.enabled_ids().len() > 100,
        "the last config counts"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
