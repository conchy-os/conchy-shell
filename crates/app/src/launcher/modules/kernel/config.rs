//! Kernel & scheduler launcher module configuration.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KernelModuleConfig {
    pub prefix: String,
}

impl Default for KernelModuleConfig {
    fn default() -> Self {
        Self {
            prefix: ";kernel".into(),
        }
    }
}
