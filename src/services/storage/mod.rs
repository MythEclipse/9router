pub mod api_keys;
pub mod combos;
pub mod kv;
pub mod observability;
pub mod provider_nodes;
pub mod providers;
pub mod proxy_pools;
pub mod settings;
pub mod usage;

use std::path::PathBuf;

/// Resolve 9router's runtime data directory. `DATA_DIR` is honoured for parity with the
/// Node deployment; otherwise data lives beside the SQLite database under storage/app.
pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("DATA_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    PathBuf::from("storage/app")
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
