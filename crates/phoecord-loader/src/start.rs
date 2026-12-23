//! Starting the in-process transport in a launch that chose it (task 2.2.7, with the launch mode
//! of 2.2.8).
//!
//! `phoecord launch` decides the transport before Phoenix starts and passes it in the environment
//! ([`crate::choice::Launched`]). In an `in-process` launch no proxy runs, so the loader builds its
//! own [`Engine`]: the built-in plugins and the WASM packages of `<data>/plugins/`, enabled from
//! `config.toml` (ruling 2026-11-26: the loader reads its settings from `config.toml` itself, no
//! pipe), with [`LoaderNet`] behind plugins' `rest` and `fetch`. [`engine_from`] is that part, on
//! any OS.
//!
//! The rest is Windows x64 ([`start`]): the [`InProcessTransport`] over the hooks found in this
//! build, the effects [`Clock`], and the `send` detour fed by a [`SendSink`]. All or nothing per
//! launch (2.2.8): when the transport is off (a locator missing in memory although the launcher's
//! check on disk passed), nothing is hooked, the build is marked failed in the launcher's cache so
//! the next launch uses the proxy, and this launch runs without network plugins.
//!
//! A proxy launch has no transport of its own in the client, but its UI parts still read plugin
//! state. There [`observer_engine_from`] builds a second, read-only engine (task 2.4.28) that
//! only learns from the dispatches the client decodes ([`crate::observer`]); [`observer`] is that
//! engine and [`engine`] the one that feeds the UI, whichever kind this launch has.
//!
//! [`InProcessTransport`]: crate::transport::InProcessTransport
//! [`Clock`]: crate::transport::Clock
//! [`SendSink`]: crate::transport::SendSink

use crate::net::LoaderNet;
use phoecord_plugin_runtime::{Chain, package::PackageSet, wasm::WasmRuntime};
use phoecord_transport::{
    Engine,
    config::{Config, Paths},
    host::{Shared, desktop_notify},
};
use std::sync::{Arc, OnceLock};

/// `config.toml` as `paths.config` says. A missing file means the defaults (the loader never
/// writes one); an unreadable one is an error, so a broken file does not silently turn every
/// plugin off.
fn read_config(paths: &Paths, log: &dyn Fn(&str)) -> Result<Config, String> {
    if paths.config.is_file() {
        Config::load(&paths.config).map_err(|e| format!("{}: {e:#}", paths.config.display()))
    } else {
        log(&format!(
            "{}: not found, the plugins run with their defaults",
            paths.config.display()
        ));
        Ok(Config::default())
    }
}

/// Logs which plugins an engine runs and where the list came from.
fn log_enabled(engine: &Engine, paths: &Paths, log: &dyn Fn(&str)) {
    let on = engine.chain.enabled_ids();
    log(&format!(
        "engine: {} plugin(s) on from {} ({})",
        on.len(),
        paths.config.display(),
        on.join(", ")
    ));
}

/// The engine of an in-process launch: every built-in plugin, the WASM packages in
/// `<data>/plugins/`, enabled as `paths.config` says. A WASM runtime that does not start only
/// turns packages off.
pub fn engine_from(
    paths: &Paths,
    net: Arc<LoaderNet>,
    log: &dyn Fn(&str),
) -> Result<Arc<Engine>, String> {
    let cfg = read_config(paths, log)?;
    // `Host::notify` also becomes a toast of the overlay (2.3.21).
    let notify = crate::hooks::overlay::notifier(crate::hooks::overlay::shared(), desktop_notify);
    let mut shared =
        Shared::with_network_and_notifier(paths.data.join("plugins"), net, Box::new(notify));
    phoecord_plugins::outside::set_toaster(crate::hooks::overlay::toaster);
    shared.messages = phoecord_plugins::late::saw_frame;
    shared.config_path = paths.config.clone();
    // A plugin's modal is shown by the layer host's hook, once that is installed (2.3.12).
    shared.modals = Arc::new(crate::ui::modal::SharedSink);
    // The client's own reply and edit commands, for MessageClickActions (2.4.18).
    shared.message_commands = Arc::new(crate::hooks::message_command::SharedSink);
    // A plugin's channel or message link goes to the client this runs in.
    shared.client_links = Arc::new(crate::client_link::Here);
    // The client's own streamer mode switch, for StreamerModeOnStream (P.73).
    shared.streamer_mode = Arc::new(crate::hooks::streamer_mode::SharedSink);
    let soundboard = cfg.is_enabled(phoecord_plugins::soundboard_to_voice::PLUGIN_ID);
    let engine = Arc::new(Engine::new(
        Chain::new(phoecord_plugins::builtin()),
        shared,
        cfg,
    ));
    phoecord_plugins::register_strings(&engine.shared.strings);
    // VoiceMessages records from the default input device (P.14), only while it runs.
    #[cfg(windows)]
    {
        let running = Arc::downgrade(&engine);
        let wanted = move || {
            let id = phoecord_plugins::voice_messages::PLUGIN_ID;
            running
                .upgrade()
                .is_some_and(|e| e.chain.enabled_ids().iter().any(|on| on == id))
        };
        let microphone = crate::microphone::WaveIn::new(wanted);
        phoecord_plugins::voice_messages::set_microphone(Arc::new(microphone));
    }
    // SoundboardToVoice adds sounds to the microphone inside the voice engine (P.72).
    if soundboard {
        #[cfg(all(windows, target_arch = "x86_64"))]
        crate::hooks::mic_block::watch(log, crate::hooks::mic_block::Plugins::Here);
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        log("soundboard_to_voice: off (Windows x64 only)");
    }
    match WasmRuntime::new() {
        Ok(rt) => {
            engine.watch_packages(
                PackageSet::new(rt, paths.data.join("plugins"))
                    .with_strings(engine.shared.strings.clone()),
            );
        }
        Err(e) => log(&format!("WASM plugins are off: {e:#}")),
    }
    log_enabled(&engine, paths, log);
    Ok(engine)
}

/// The engine of a proxy launch (task 2.4.28): it only watches. The proxy owns the wire and runs
/// the whole chain; this one is fed a read-only copy of each dispatch the client decodes and runs
/// just [`phoecord_plugins::OBSERVER_PLUGINS`], the ones that record state for the loader's UI,
/// enabled as `paths.config` says (the loader never writes it). Its host has no network, no
/// toasts, no speech, no modals and no message commands, writes nothing to disk and schedules
/// nothing ([`Shared::read_only`]). No WASM packages: a package is not known to be harmless.
///
/// A `config.toml` that cannot be read does not turn the observer off: every plugin starts off
/// (said once in `log`), and [`crate::observer::ObserverSink::with_config`] applies the file as
/// soon as it parses, in the same launch.
pub fn observer_engine_from(paths: &Paths, log: &dyn Fn(&str)) -> Arc<Engine> {
    let cfg = read_config(paths, log).unwrap_or_else(|e| {
        log(&format!(
            "gateway observer: config.toml cannot be read ({e}); every plugin is off until it is fixed"
        ));
        let mut off = Config::default();
        for id in phoecord_plugins::OBSERVER_PLUGINS {
            // The ids are plain; setting one cannot fail.
            let _ = off.set_enabled(id, false);
        }
        off
    });
    let mut shared = Shared::read_only(paths.data.join("plugins"));
    // Streamer mode is the client's own state, not the wire's: the observer switches it too
    // (P.73); the proxy's copy of the plugin is refused and says so once.
    shared.streamer_mode = Arc::new(crate::hooks::streamer_mode::SharedSink);
    let engine = Arc::new(Engine::new_observer(
        Chain::new(phoecord_plugins::builtin_observer()),
        shared,
        cfg,
        phoecord_plugins::OBSERVER_PLUGINS,
    ));
    phoecord_plugins::register_strings(&engine.shared.strings);
    log_enabled(&engine, paths, log);
    engine
}

static OBSERVER: OnceLock<Arc<Engine>> = OnceLock::new();

/// Keeps `engine` as this launch's observer (task 2.4.28). The first one wins; `false` when one
/// is already kept.
pub fn set_observer(engine: Arc<Engine>) -> bool {
    OBSERVER.set(engine).is_ok()
}

/// The observer engine of a proxy launch, once its hook is in. Plugin state for the UI only:
/// clicks, menus, modals and the player's buttons go through [`running`], which a proxy launch
/// does not have (there they go to the proxy by pipe).
pub fn observer() -> Option<Arc<Engine>> {
    OBSERVER.get().cloned()
}

/// The engine whose plugins feed the UI in this launch: the in-process transport's when it runs,
/// else the observer's. What a UI part reads to know whether a plugin is on (`None`: neither
/// started, so nothing feeds it and a caller keeps its default).
pub fn engine() -> Option<Arc<Engine>> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if let Some(t) = running() {
        return Some(t.engine().clone());
    }
    observer()
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use windows::{nothing_hooked, running, start};

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows {
    use super::engine_from;
    use crate::{
        choice::Launched,
        found::HookPlan,
        hook,
        hooks::guard::LogFn,
        net::LoaderNet,
        transport::{Clock, DecodeSink, EncodeSink, FrameFeed, InProcessTransport, SendSink},
    };
    use phoecord_transport::config::Paths;
    use std::{ops::Range, sync::Arc, sync::OnceLock};

    /// What stays alive for the life of the process once started.
    struct Running {
        _transport: Arc<InProcessTransport>,
        _clock: Option<Clock>,
    }

    static RUNNING: OnceLock<Running> = OnceLock::new();

    /// The transport of this launch once it runs (the message menu hook sends its clicks there).
    pub fn running() -> Option<Arc<InProcessTransport>> {
        RUNNING.get().map(|r| r._transport.clone())
    }

    /// Set when the launch chose in-process, the transport found it lacks an entry point, and
    /// nothing was hooked: the caller may then take the proxy launch's read-only observer.
    static NOTHING_HOOKED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    /// Whether [`start`] gave up before hooking anything.
    pub fn nothing_hooked() -> bool {
        NOTHING_HOOKED.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Starts the in-process transport for this launch. `image` is the client module's range,
    /// `text_hash` the running build's (for the "failed" mark).
    pub fn start(
        launched: &Launched,
        found: HookPlan,
        image: Range<usize>,
        text_hash: &str,
        log: LogFn,
    ) {
        // Plugins' `rest` and `fetch`: the session comes from the `send` detour below.
        let net = Arc::new(LoaderNet::new());
        let engine = match engine_from(&Paths::resolve(), net.clone(), &*log) {
            Ok(e) => e,
            Err(e) => {
                log(&format!(
                    "in-process: cannot build the engine ({e}); no network plugins this launch"
                ));
                return mark_failed(launched, text_hash, &log);
            }
        };
        let base = image.start;
        let abs = |rva: u32| base + rva as usize;
        let send = found.send.as_ref().ok().map(|f| abs(f.rva));
        // Answers are read in-process only when the build hands them back whole (2.4.22).
        let poll_vtable = found
            .poll
            .as_ref()
            .ok()
            .filter(|_| found.responses())
            .map(|f| abs(f.rva));
        let layout = found.layout.clone().ok();
        let bytes_static = found.bytes_static.as_ref().ok().map(|f| abs(f.rva));
        let gateway_send = found.gateway_send.as_ref().ok().map(|f| abs(f.rva));
        let send_text = found.send_text.as_ref().ok().map(|f| (abs(f.rva), f.rva));
        let inflate = found.inflate.as_ref().ok().map(|f| abs(f.rva));
        let frame = found.frame.as_ref().ok().map(|f| abs(f.rva));
        let allocator = found
            .allocator
            .as_ref()
            .ok()
            .map(|f| (abs(f.rva), abs(f.target.dealloc_rva)));
        let transport =
            Arc::new(InProcessTransport::new(engine, found, log.clone()).with_network(net));
        if !transport.is_active() {
            log(
                "in-process: the launcher chose in-process but this build lacks an entry point in memory; nothing hooked",
            );
            NOTHING_HOOKED.store(true, std::sync::atomic::Ordering::Release);
            return mark_failed(launched, text_hash, &log);
        }
        let clock = match Clock::start(transport.delivery().clone()) {
            Ok(c) => Some(c),
            Err(e) => {
                log(&format!(
                    "in-process: timer clock did not start ({e}); plugin timers are off"
                ));
                None
            }
        };
        let (Some(send), Some(layout)) = (send, layout) else {
            // `is_active` needs every locator, so this cannot happen; refuse rather than guess.
            log("in-process: no send locator although the transport is on; nothing hooked");
            return mark_failed(launched, text_hash, &log);
        };
        let installed = {
            let mut set = match hook::global().lock() {
                Ok(s) => s,
                Err(_) => {
                    log("in-process: hook set poisoned; nothing hooked");
                    return mark_failed(launched, text_hash, &log);
                }
            };
            let targets = crate::hooks::detour::Targets {
                send,
                poll_vtable,
                bytes_static,
                allocator,
                layout,
            };
            let before = set.len();
            // SAFETY: every address is the unique match of its locator inside this image.
            let placed = unsafe {
                crate::hooks::detour::prepare(
                    &mut set,
                    targets,
                    image,
                    Box::new(SendSink(transport.clone())),
                    log.clone(),
                )
            }
            .and_then(|()| {
                // The outgoing frames: `send_text` (placed from `DllMain`, or now), else the
                // encoder. Never both, or `on_send` runs twice per frame.
                use crate::hooks::gateway_send_text as text;
                let sink = Box::new(EncodeSink(transport.clone()));
                if text::installed() {
                    text::attach(allocator, sink, log.clone());
                    return Ok(());
                }
                match (send_text, gateway_send) {
                    // SAFETY: the unique match of the `gateway_send_text` locator inside this
                    // image, at RVA `rva`, and the allocator shims of the same build.
                    (Some((target, rva)), _) => unsafe {
                        text::prepare(&mut set, target, rva, allocator, sink, log.clone())
                    },
                    // SAFETY: the unique match of the `gateway_send` locator inside this image.
                    (None, Some(target)) => unsafe {
                        crate::hooks::gateway_send::prepare(
                            &mut set,
                            target,
                            allocator,
                            sink,
                            log.clone(),
                        )
                    },
                    (None, None) => Ok(()),
                }
            })
            .and_then(|()| match inflate {
                // SAFETY: the unique match of the `gateway_inflate` locator inside this image.
                Some(target) => unsafe {
                    crate::hooks::gateway_recv::prepare(
                        &mut set,
                        target,
                        Box::new(DecodeSink(transport.clone())),
                        log.clone(),
                    )
                },
                None => Ok(()),
            })
            .and_then(|()| match (inflate, frame, allocator) {
                // SAFETY: the unique match of the `gateway_frame` locator inside this image and
                // the allocator shims of the same build.
                (Some(_), Some(target), Some(alloc)) => unsafe {
                    crate::hooks::gateway_frame::prepare(
                        &mut set,
                        target,
                        alloc,
                        Box::new(FrameFeed(transport.clone())),
                        log.clone(),
                    )
                },
                _ => Ok(()),
            })
            .and_then(|()| set.install_since(before))
            .and_then(|()| crate::hooks::detour::install_poll());
            if placed.is_err() {
                // Half of the hooks is worse than none: also what was added before the failure,
                // and all of them when the poll slot could not be written.
                let _ = set.roll_back(before);
            }
            placed
        };
        match installed {
            Ok(()) => log(if crate::hooks::gateway_send_text::installed() {
                "in-process: send, poll, gateway inflate and gateway send_text hooks installed; plugins see REST and the gateway in-process"
            } else {
                "in-process: send, poll, gateway inflate and gateway encoder hooks installed; plugins see REST and the gateway in-process"
            }),
            Err(e) => {
                log(&format!("in-process: send detour not installed ({e})"));
                return mark_failed(launched, text_hash, &log);
            }
        }
        let _ = RUNNING.set(Running {
            _transport: transport,
            _clock: clock,
        });
    }

    /// The seam of 2.2.8 item 4: the next launch of this build uses the proxy until the signature
    /// folder changes. `phoecord launch` passes the cache in every in-process launch, forced or
    /// not; a launch without one (`phoecord dev inject`) marks nothing.
    fn mark_failed(launched: &Launched, text_hash: &str, log: &LogFn) {
        // No plugin chain will come: an `IDENTIFY` held by the early `send_text` hook goes on.
        crate::hooks::gateway_send_text::give_up();
        let (Some(cache), Some(sigs)) = (&launched.cache, &launched.signatures_hash) else {
            return;
        };
        match crate::choice::mark_failed(cache, text_hash, sigs) {
            Ok(()) => {
                log("in-process: this build is marked failed; the next launch uses the proxy")
            }
            Err(e) => log(&format!(
                "in-process: cannot mark the build failed in {}: {e}",
                cache.display()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn paths(tag: &str) -> Paths {
        let dir = std::env::temp_dir().join(format!("phoecord-start-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        }
    }

    fn lines() -> (Arc<Mutex<Vec<String>>>, impl Fn(&str)) {
        let v = Arc::new(Mutex::new(Vec::new()));
        let sink = v.clone();
        (v, move |l: &str| sink.lock().unwrap().push(l.to_string()))
    }

    #[test]
    fn no_config_means_defaults_and_is_logged() {
        let p = paths("none");
        let (got, log) = lines();
        let engine = engine_from(&p, Arc::new(LoaderNet::new()), &log).unwrap();
        assert!(!p.config.exists(), "the loader never writes config.toml");
        assert!(
            !engine.chain.enabled_ids().is_empty(),
            "default plugins are on"
        );
        let got = got.lock().unwrap();
        assert!(got.iter().any(|l| l.contains("not found")));
        assert!(got.iter().any(|l| l.starts_with("engine: ")));
    }

    #[test]
    fn the_config_decides_which_plugins_run() {
        let p = paths("cfg");
        std::fs::write(&p.config, "[plugins.no_track]\nenabled = false\n").unwrap();
        let (_, log) = lines();
        let engine = engine_from(&p, Arc::new(LoaderNet::new()), &log).unwrap();
        assert!(!engine.chain.enabled_ids().iter().any(|id| id == "no_track"));
        let p = paths("cfg-on");
        std::fs::write(&p.config, "[plugins.no_track]\nenabled = true\n").unwrap();
        let engine = engine_from(&p, Arc::new(LoaderNet::new()), &log).unwrap();
        assert!(engine.chain.enabled_ids().iter().any(|id| id == "no_track"));
    }

    #[test]
    fn the_observer_runs_only_the_allowlist_from_the_config() {
        let p = paths("observer");
        std::fs::write(
            &p.config,
            "[plugins.call_timer]\nenabled = true\n[plugins.message_logger]\nenabled = true\n\
             [plugins.no_track]\nenabled = true\n",
        )
        .unwrap();
        let before = std::fs::read_to_string(&p.config).unwrap();
        let (_, log) = lines();
        let engine = observer_engine_from(&p, &log);
        let on = engine.chain.enabled_ids();
        assert!(on.iter().any(|id| id == "call_timer"), "{on:?}");
        assert!(!on.iter().any(|id| id == "message_logger"), "{on:?}");
        assert!(!on.iter().any(|id| id == "no_track"), "{on:?}");
        assert!(
            on.iter()
                .all(|id| phoecord_plugins::OBSERVER_PLUGINS.contains(&id.as_str())),
            "{on:?}"
        );
        assert!(engine.shared.is_read_only());
        assert!(!engine.shared.net.signed_in(), "no network");
        assert_eq!(std::fs::read_to_string(&p.config).unwrap(), before);
        assert!(!p.data.exists(), "nothing written under the data dir");
    }

    #[test]
    fn a_broken_config_starts_the_observer_with_every_plugin_off_until_it_is_fixed() {
        use crate::observer::ObserverSink;
        let p = paths("observer-broken");
        std::fs::write(&p.config, "this is = = not toml").unwrap();
        let (got, log) = lines();
        let engine = observer_engine_from(&p, &log);
        assert!(engine.chain.enabled_ids().is_empty(), "nothing is on");
        let said = got.lock().unwrap().clone();
        let broken: Vec<_> = said
            .iter()
            .filter(|l| l.starts_with("gateway observer: config.toml cannot be read ("))
            .collect();
        assert_eq!(broken.len(), 1, "{said:?}");
        assert!(broken[0].ends_with("); every plugin is off until it is fixed"));

        // Still broken, and then fixed: the plugins come on in the same launch.
        let out: crate::hooks::guard::LogFn = Arc::new(|_| {});
        let sink = ObserverSink::with_config(engine.clone(), p.config.clone(), out);
        let t0 = std::time::Instant::now();
        sink.refresh(t0);
        assert!(engine.chain.enabled_ids().is_empty());
        std::fs::write(
            &p.config,
            "[plugins.call_timer]\nenabled = true\n[plugins.typing_indicator]\nenabled = true\n",
        )
        .unwrap();
        sink.refresh(t0 + 2 * crate::observer::CONFIG_CHECK_EVERY);
        let on = engine.chain.enabled_ids();
        assert!(on.iter().any(|id| id == "call_timer"), "{on:?}");
        // Broken again: the last good config stays in force.
        std::fs::write(&p.config, "[plugins.call_timer\nenabled = ").unwrap();
        sink.refresh(t0 + 4 * crate::observer::CONFIG_CHECK_EVERY);
        assert_eq!(engine.chain.enabled_ids(), on);
    }

    /// On a proxy launch the loader's copy of these plugins is all the message row can read: the
    /// clock and the rickroll line of a live message come from it, and the answer stays "pass".
    #[test]
    fn the_observer_gives_the_rows_a_slow_messages_clock_and_a_rickroll() {
        use crate::observer::ObserverSink;
        let p = paths("observer-marks");
        std::fs::write(
            &p.config,
            "[plugins.message_latency]\nenabled = true\nmarkSlow = true\n[plugins.anti_rickroll]\nenabled = true\n",
        )
        .unwrap();
        let (_, log) = lines();
        let sink = ObserverSink::new(observer_engine_from(&p, &log));
        let id: u64 = 400_000_003_000 << 22;
        let d = format!(
            r#"{{"id":"{id}","nonce":"{}","channel_id":"77","content":"https://youtu.be/dQw4w9WgXcQ","author":{{"id":"5","username":"ann"}}}}"#,
            400_000_000_000u64 << 22
        );
        let (action, before, after) = sink.dispatch("MESSAGE_CREATE", d.as_bytes());
        assert_eq!(action, crate::hooks::gateway::GatewayAction::Pass);
        assert!(before.is_empty() && after.is_empty());
        let clock = phoecord_plugins::message_latency::shared_clocks()
            .of_message(id)
            .expect("the clock");
        assert_eq!(clock.mark.text, "\u{25F7} 3.0s");
        let hit = phoecord_plugins::anti_rickroll::rickroll_of(id).expect("the line");
        assert_eq!((hit.channel, hit.custom), (77, false));

        // The proxy answers for the live message too, and alone for one from the history: each
        // mark is drawn once.
        #[cfg(feature = "dll")]
        {
            use crate::hooks::row_ui::{Plugins, RemoteMarks, RowSource, set_remote_marks};
            let old = id + 1;
            set_remote_marks(RemoteMarks {
                rickroll: Box::new(move |m| (m == id || m == old).then_some((5, true))),
                zone: Box::new(move |m| {
                    (m == id || m == old).then_some(phoecord_plugins::timezone_db::Clock {
                        offset_min: Some(0),
                        h24: true,
                        pending: false,
                    })
                }),
                reactions: Box::new(|_| None),
            });
            let rows = Plugins {
                voice: false,
                latency: true,
                role_colors: false,
                irc_colors: false,
                edit_users: false,
            };
            assert_eq!(rows.rickroll(id), Some(hit), "this process's own");
            let far = rows.rickroll(old).expect("the proxy's");
            assert_eq!((far.channel, far.custom), (5, true));
            assert_eq!(rows.marks(id).len(), 2, "the delay and the local time");
            assert_eq!(rows.marks(old).len(), 1, "the local time");
            assert!(rows.marks(old + 1).is_empty() && rows.rickroll(old + 1).is_none());
        }
    }

    #[test]
    fn the_observer_follows_a_switch_off_in_the_config() {
        let p = paths("observer-off");
        std::fs::write(&p.config, "[plugins.call_timer]\nenabled = false\n").unwrap();
        let (_, log) = lines();
        let engine = observer_engine_from(&p, &log);
        assert!(
            !engine
                .chain
                .enabled_ids()
                .iter()
                .any(|id| id == "call_timer")
        );
    }

    #[test]
    fn the_observer_is_kept_once_and_is_what_engine_answers_without_a_transport() {
        assert!(observer().is_none() && engine().is_none());
        let p = paths("kept");
        let (_, log) = lines();
        let first = observer_engine_from(&p, &log);
        assert!(set_observer(first.clone()));
        let second = observer_engine_from(&p, &log);
        assert!(!set_observer(second), "the first one stays");
        assert!(Arc::ptr_eq(&observer().unwrap(), &first));
        assert!(Arc::ptr_eq(&engine().unwrap(), &first));
    }

    #[test]
    fn a_broken_config_is_an_error_not_silence() {
        let p = paths("broken");
        std::fs::write(&p.config, "this is = = not toml").unwrap();
        let (_, log) = lines();
        assert!(engine_from(&p, Arc::new(LoaderNet::new()), &log).is_err());
    }
}
