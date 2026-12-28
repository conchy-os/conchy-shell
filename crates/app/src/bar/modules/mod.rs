//! Bar widgets. Each directory is one widget with a [`BarWidgetDescriptor`];
//! adding one is a directory plus a line in [`REGISTRY`].

mod active_window;
mod battery;
mod clock;
pub(crate) mod ctx;
mod expand;
mod keyboard_layout;
mod launcher_btn;
pub mod mpris;
mod separator;
pub mod settings;
mod spacer;
pub(crate) mod style;
pub mod sysinfo;
mod tray;
pub mod updates;
pub mod vpnx;
mod widget;
mod workspaces;

pub use active_window::ActiveWindowConfig;
pub use battery::BatteryConfig;
pub use clock::ClockConfig;
pub(crate) use ctx::BarCtx;
pub use keyboard_layout::KeyboardLayoutConfig;
pub use launcher_btn::LauncherBtnConfig;
pub use mpris::MprisConfig;
pub use separator::{SeparatorConfig, SeparatorStyle};
pub use settings::SettingsConfig;
pub use spacer::SpacerConfig;
pub(crate) use spacer::{
    format_name as format_spacer_name, is_spacer_name, parse_size as parse_spacer_size,
};
pub use sysinfo::SysInfoConfig;
pub use tray::TrayConfig;
pub use updates::UpdatesConfig;
pub use vpnx::VpnxConfig;
pub(crate) use widget::{BarWidget, BarWidgetShell, boxed};
pub use widget::{BarWidgetDescriptor, BarWidgetMeta, Widget};
pub use workspaces::WorkspacesConfig;

use gpui::App;

/// Every widget the config can name, in the order the editor lists them.
pub static REGISTRY: [BarWidgetDescriptor; 16] = [
    launcher_btn::descriptor(),
    workspaces::descriptor(),
    sysinfo::descriptor(),
    active_window::descriptor(),
    clock::descriptor(),
    battery::descriptor(),
    mpris::descriptor(),
    crate::notification::widget::descriptor(),
    updates::descriptor(),
    vpnx::descriptor(),
    tray::descriptor(),
    keyboard_layout::descriptor(),
    settings::descriptor(),
    spacer::descriptor(),
    separator::descriptor(),
    expand::descriptor(),
];

/// The descriptor a config name refers to, aliases and parameterized spacers included.
pub fn find(name: &str) -> Option<&'static BarWidgetDescriptor> {
    if let Some(widget) = REGISTRY.iter().find(|widget| widget.meta.matches(name)) {
        return Some(widget);
    }
    if spacer::parse_size(name).is_some() {
        return REGISTRY.iter().find(|widget| widget.meta.name == "Spacer");
    }
    None
}

/// What the editor offers: every widget's meta, in display order.
pub fn widgets() -> impl Iterator<Item = &'static BarWidgetMeta> {
    REGISTRY.iter().map(|widget| &widget.meta)
}

/// Build the widgets a section entry names; unknown names warn and are skipped.
pub(crate) fn build_many(names: &[String], ctx: &BarCtx, cx: &mut App) -> Vec<Widget> {
    names
        .iter()
        .filter_map(|name| match find(name) {
            Some(widget) => Some(widget.build(name, ctx.clone(), cx)),
            None => {
                tracing::warn!("Unknown widget: {name}");
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_alias_finds_its_widget() {
        for (alias, name) in [
            ("WindowTitle", "ActiveWindow"),
            ("Tray", "Systray"),
            ("Launcher", "LauncherBtn"),
            ("Media", "Mpris"),
            ("Player", "Mpris"),
            ("Notification", "Notifications"),
            ("Info", "Settings"),
            ("ControlCenter", "Settings"),
            ("Gap", "Spacer"),
            ("Spacer:16", "Spacer"),
            ("Divider", "Separator"),
            ("ExpandingSpacer", "Expand"),
            ("FlexSpacer", "Expand"),
        ] {
            assert_eq!(find(alias).map(|w| w.meta.name), Some(name), "{alias}");
        }
        assert!(find("Nope").is_none());
        assert!(find("Spacer:abc").is_none());
    }

    #[test]
    fn names_are_unique_and_canonical() {
        for meta in widgets() {
            assert_eq!(find(meta.name).map(|w| w.meta.name), Some(meta.name));
            assert!(!meta.label.is_empty() && !meta.description.is_empty());
            let hits = REGISTRY
                .iter()
                .filter(|w| w.meta.matches(meta.name))
                .count();
            assert_eq!(hits, 1, "{} is claimed by {hits} widgets", meta.name);
        }
    }

    #[test]
    fn default_bar_names_resolve() {
        let bar = crate::bar::config::BarConfig::default();
        for item in bar.start.iter().chain(&bar.center).chain(&bar.end) {
            for name in item.names() {
                assert!(find(name).is_some(), "{name}");
            }
        }
    }
}
