//! "Verbose logs": the switch testers turn on before sending their logs. It is a marker file in
//! PhoeCord's data folder, so the window, the proxy and the loader can read it without the config.

use std::path::{Path, PathBuf};

/// The marker's file name inside the data folder.
pub const MARKER: &str = "verbose-logs";

/// The marker inside the data folder `data`.
pub fn marker(data: &Path) -> PathBuf {
    data.join(MARKER)
}

/// Whether verbose logs are on.
pub fn is_on(data: &Path) -> bool {
    marker(data).is_file()
}
