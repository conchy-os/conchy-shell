//! Fixed empty spacer widget for separating bar items.

mod config;
pub use config::SpacerConfig;

use gpui::{AnyElement, AppContext, Context, Window, div, prelude::*, px};
use ui::IconName;

use super::{BarCtx, BarWidget, BarWidgetDescriptor, BarWidgetMeta, BarWidgetShell};
use crate::config::ActiveConfig;

pub const fn descriptor() -> BarWidgetDescriptor {
    BarWidgetDescriptor::new_named(
        BarWidgetMeta {
            name: "Spacer",
            aliases: &["Gap"],
            label: "Spacer",
            description: "Fixed empty space between widgets.",
            icon: IconName::ChevronsLeftRight,
        },
        |name, cx| {
            let size_override = parse_size(name);
            Box::new(cx.new(|_| Spacer { size_override }))
        },
    )
}

/// Parse an explicit pixel override from a `"Spacer:<px>"` entry name.
pub fn parse_size(name: &str) -> Option<f32> {
    let raw = name.strip_prefix("Spacer:")?;
    let value: f32 = raw.parse().ok()?;
    (value.is_finite() && (0.0..=256.0).contains(&value)).then_some(value)
}

/// Return true if `name` refers to a spacer (with or without an explicit size).
pub fn is_spacer_name(name: &str) -> bool {
    name == "Spacer" || name == "Gap" || parse_size(name).is_some()
}

/// Format a spacer entry name, omitting the suffix when it matches `default_size`.
pub fn format_name(size: f32, default_size: f32) -> String {
    let size = size.clamp(0.0, 256.0);
    if (size - default_size).abs() < 0.01 {
        "Spacer".to_string()
    } else if (size.round() - size).abs() < 0.01 {
        format!("Spacer:{}", size.round() as i32)
    } else {
        format!("Spacer:{size}")
    }
}

/// Empty spacing widget with no chip chrome.
pub struct Spacer {
    size_override: Option<f32>,
}

impl BarWidget for Spacer {
    fn shell(&self) -> BarWidgetShell {
        BarWidgetShell::Bare
    }

    fn render_vertical(
        &mut self,
        _ctx: &BarCtx,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let size = self
            .size_override
            .unwrap_or(cx.config().bar.modules.spacer.size)
            .clamp(0.0, 256.0);
        div().h(px(size)).w_full().flex_none().into_any_element()
    }

    fn render_horizontal(
        &mut self,
        _ctx: &BarCtx,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let size = self
            .size_override
            .unwrap_or(cx.config().bar.modules.spacer.size)
            .clamp(0.0, 256.0);
        div().w(px(size)).h_full().flex_none().into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_spacer_sizes() {
        assert_eq!(parse_size("Spacer:0"), Some(0.0));
        assert_eq!(parse_size("Spacer:16"), Some(16.0));
        assert_eq!(parse_size("Spacer:12.5"), Some(12.5));
        assert_eq!(parse_size("Spacer:256"), Some(256.0));
    }

    #[test]
    fn rejects_invalid_spacer_sizes() {
        assert_eq!(parse_size("Spacer"), None);
        assert_eq!(parse_size("Spacer:"), None);
        assert_eq!(parse_size("Spacer:abc"), None);
        assert_eq!(parse_size("Spacer:-4"), None);
        assert_eq!(parse_size("Spacer:300"), None);
        assert_eq!(parse_size("Spacer:NaN"), None);
        assert_eq!(parse_size("Other:12"), None);
    }

    #[test]
    fn detects_and_formats_spacer_names() {
        assert!(is_spacer_name("Spacer"));
        assert!(is_spacer_name("Gap"));
        assert!(is_spacer_name("Spacer:20"));
        assert!(!is_spacer_name("Spacer:bad"));
        assert!(!is_spacer_name("Clock"));

        assert_eq!(format_name(8.0, 8.0), "Spacer");
        assert_eq!(format_name(16.0, 8.0), "Spacer:16");
        assert_eq!(format_name(12.5, 8.0), "Spacer:12.5");
        assert_eq!(format_name(300.0, 8.0), "Spacer:256");
    }
}
