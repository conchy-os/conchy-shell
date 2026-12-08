//! Updates bar widget configuration.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    pub show_count: bool,
    pub show_when_empty: bool,
    pub check_interval_hours: u64,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            show_count: true,
            show_when_empty: false,
            check_interval_hours: 4,
        }
    }
}
