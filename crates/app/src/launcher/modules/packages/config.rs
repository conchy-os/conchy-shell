//! Packages launcher module configuration.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PackagesModuleConfig {
    pub prefix: String,
}

impl Default for PackagesModuleConfig {
    fn default() -> Self {
        Self {
            prefix: ";pkg".into(),
        }
    }
}
