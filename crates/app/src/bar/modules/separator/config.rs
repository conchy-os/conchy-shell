//! Separator module configuration.

use serde::{Deserialize, Serialize};

/// Visual style of a bar separator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeparatorStyle {
    /// A subtle vertical line (or horizontal on vertical bars).
    #[default]
    Line,
    /// Three small dots centered across the bar.
    Dots,
    /// Empty space using the configured margin.
    Transparent,
}

impl SeparatorStyle {
    pub const ALL: [Self; 3] = [Self::Line, Self::Dots, Self::Transparent];

    pub fn label(self) -> &'static str {
        match self {
            Self::Line => crate::language::text("Line"),
            Self::Dots => crate::language::text("Dots"),
            Self::Transparent => crate::language::text("Transparent"),
        }
    }
}

/// Separator module configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeparatorConfig {
    pub style: SeparatorStyle,
    /// Padding on each side of the divider along the bar's main axis, in px.
    pub margin: f32,
    /// Line thickness (or base dot size) in px.
    pub thickness: f32,
}

impl Default for SeparatorConfig {
    fn default() -> Self {
        Self {
            style: SeparatorStyle::Line,
            margin: 4.0,
            thickness: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_serde_spellings_match() {
        let cfg = SeparatorConfig::default();
        assert_eq!(cfg.style, SeparatorStyle::Line);
        assert_eq!(cfg.margin, 4.0);
        assert_eq!(cfg.thickness, 1.0);

        for (raw, expected) in [
            ("style = \"line\"\n", SeparatorStyle::Line),
            ("style = \"dots\"\n", SeparatorStyle::Dots),
            ("style = \"transparent\"\n", SeparatorStyle::Transparent),
        ] {
            let parsed: SeparatorConfig = toml::from_str(raw).expect("separator config parses");
            assert_eq!(parsed.style, expected);
        }
    }
}
