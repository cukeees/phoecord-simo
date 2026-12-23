//! What a plugin author may well write: the host called from `new`, a `HashMap`, a `println!`.

use phoecord::{Event, Manifest, Node, Outcome, Plugin, host};

struct Early {
    /// Read once at the start: nobody answers there, so it is `None`.
    mode: Option<phoecord::Tree>,
}

#[phoecord::plugin]
impl Plugin for Early {
    fn new() -> Self {
        host::log("starting");
        assert!(host::kv_get("k").is_err());
        assert!(host::schedule(100, "x").is_err());
        Early {
            mode: host::setting("mode"),
        }
    }

    fn manifest(&mut self) -> Manifest {
        phoecord::manifest("sdk_guest", &host::t("name", &[]), "")
    }

    fn on_event(&mut self, event: Event) -> Outcome {
        let Event::Dispatch(d) = event else {
            return Outcome::pass();
        };
        match d.name.as_str() {
            "HASHMAP" => {
                let mut m = std::collections::HashMap::new();
                m.extend((0..20).map(|i| (i, ())));
                let order: Vec<i32> = m.into_keys().collect();
                host::log(&format!("map of {}: {order:?}", order.len()));
            }
            "PRINT" => println!("hello"),
            "RANDOM" => {
                let bytes = wasip2::random::random::get_random_bytes(8);
                host::log(&format!("{}", bytes.len()));
            }
            "TIME" => host::log(&format!("{:?}", std::time::Instant::now())),
            "PANIC" => panic!("the author's own words"),
            _ => {
                let later = matches!(
                    host::setting("mode").as_ref().and_then(|t| t.nodes.first()),
                    Some(Node::String(_))
                );
                host::log(&format!("early {} later {later}", self.mode.is_some()));
            }
        }
        Outcome::pass()
    }
}
