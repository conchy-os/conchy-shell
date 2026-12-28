//! Clock module configuration.

use serde::{Deserialize, Serialize};

/// Clock module configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockConfig {
    pub format_horizontal: String,
    pub format_vertical: String,
}

impl Default for ClockConfig {
    fn default() -> Self {
        Self {
            format_horizontal: "%a, %d %b  %H:%M".into(),
            format_vertical: "%H\n%M\n%d/%m".into(),
        }
    }
}
