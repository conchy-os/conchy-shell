//! VPN (`conchy-vpnx`) launcher module configuration.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct VpnxModuleConfig {
    pub prefix: String,
}

impl Default for VpnxModuleConfig {
    fn default() -> Self {
        Self {
            prefix: ";vpnx".into(),
        }
    }
}
