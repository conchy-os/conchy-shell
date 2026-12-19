//! Prefixes for the wireless connectivity panels.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WifiModuleConfig {
    pub prefix: String,
}

impl Default for WifiModuleConfig {
    fn default() -> Self {
        Self {
            prefix: ";wifi".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BluetoothModuleConfig {
    pub prefix: String,
}

impl Default for BluetoothModuleConfig {
    fn default() -> Self {
        Self {
            prefix: ";blth".into(),
        }
    }
}
