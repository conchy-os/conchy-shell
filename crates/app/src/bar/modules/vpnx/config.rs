//! VPNx bar widget configuration.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VpnxConfig {
    /// Show the active server or mode label beside the icon on horizontal bars.
    pub show_label: bool,
    /// Show a muted icon while disconnected (still hidden when `conchy-vpnxd` is unavailable).
    pub show_when_off: bool,
    /// Left-click toggles VPN on/off instead of opening the Control Center VPNx panel.
    pub click_toggles: bool,
}

impl Default for VpnxConfig {
    fn default() -> Self {
        Self {
            show_label: true,
            show_when_off: true,
            click_toggles: false,
        }
    }
}
