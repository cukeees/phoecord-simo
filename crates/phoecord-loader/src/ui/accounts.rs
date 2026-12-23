//! The accounts signed in to the client, for the settings of a plugin that tells them apart.

/// The ids of every account seen this run.
pub fn ids() -> Vec<u64> {
    crate::start::engine()
        .and_then(|e| {
            let account = e.shared.account.lock().ok()?;
            Some(account.known_ids.iter().copied().collect())
        })
        .unwrap_or_default()
}

/// Each account with the name to show: its own where it is known, else its id.
pub fn named() -> Vec<(u64, String)> {
    let names = phoecord_plugins::names::shared_names();
    ids()
        .into_iter()
        .map(|id| {
            let who = names.who(None, id);
            let name = who.map_or_else(|| id.to_string(), |who| who.shown().to_owned());
            (id, name)
        })
        .collect()
}
