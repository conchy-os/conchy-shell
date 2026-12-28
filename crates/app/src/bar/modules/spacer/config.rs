//! Spacer module configuration.

use serde::{Deserialize, Serialize};

/// Configuration for fixed-width bar spacers (`"Spacer"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpacerConfig {
    /// Default gap size in pixels when a spacer entry has no explicit override.
    pub size: f32,
}

impl Default for SpacerConfig {
    fn default() -> Self {
        Self { size: 8.0 }
    }
}
