//! Updates launcher module configuration.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesModuleConfig {
    pub prefix: String,
}

impl Default for UpdatesModuleConfig {
    fn default() -> Self {
        Self {
            prefix: ";upd".into(),
        }
    }
}
