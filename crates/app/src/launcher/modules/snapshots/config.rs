//! Snapshot launcher module configuration.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapshotsConfig {
    pub prefix: String,
}

impl Default for SnapshotsConfig {
    fn default() -> Self {
        Self {
            prefix: ";snap".into(),
        }
    }
}
