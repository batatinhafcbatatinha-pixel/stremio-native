//! Small JSON files in the data folder for what this app keeps on its own
//! (custom lists, skip marks, caches of metadata), written atomically.

use serde::{de::DeserializeOwned, Serialize};
use std::path::PathBuf;

fn path(name: &str) -> PathBuf {
    crate::settings::data_dir().join(format!("{name}.json"))
}

pub fn load<T: DeserializeOwned + Default>(name: &str) -> T {
    std::fs::read(path(name)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save<T: Serialize>(name: &str, value: &T) {
    let Ok(body) = serde_json::to_vec(value) else { return };
    let target = path(name);
    let partial = target.with_extension("part");
    if std::fs::write(&partial, body).is_ok() {
        let _ = std::fs::rename(&partial, &target);
    }
}

/// Seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
