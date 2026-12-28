//! `Editable` for every config section the editor covers. Kept together so
//! the key list is easy to check against the structs and the docs.

use gpui::App;
use services::{
    NIGHT_LIGHT_MIN_TEMPERATURE, NIGHT_LIGHT_NEUTRAL_TEMPERATURE, NightLightConfig,
    NightLightSchedule,
};
use ui::IconName;

use super::bar_preview::bar_preview;
use super::config::ConfigEditorConfig;
use super::dock_preview::dock_preview;
use super::frame_preview::frame_preview;
use super::launcher_preview::launcher_preview;
use super::layout_page::LayoutPage;
use super::look_preset::{apply_look, look_preview};
use super::notification_preview::notification_preview;
use super::osd_preview::osd_preview;
use super::schema::{ConfigPath, Editable, Field, Group, TextHint, flatten, lens};
use crate::bar::config::{BarConfig, BarFloatingConfig, BarPosition, BarSegmentsConfig, BarStyle};
use crate::bar::look::Look;
use crate::bar::modules::{
    self as bar_widgets, ActiveWindowConfig, BarWidgetMeta, BatteryConfig, ClockConfig,
    KeyboardLayoutConfig, MprisConfig as BarMprisConfig, SeparatorConfig, SeparatorStyle,
    SpacerConfig, SysInfoConfig as BarSysInfoConfig, TrayConfig, UpdatesConfig as BarUpdatesConfig,
    VpnxConfig as BarVpnxConfig, WorkspacesConfig as BarWorkspacesConfig,
};
use crate::config::{Config, FrameConfig};
use crate::control_center::ControlCenterConfig;
use crate::dock::config::{
    DockAlign, DockConfig, DockHoverEffect, DockMonitors, DockStyle, DockVisibility,
};
use crate::launcher::config::{LauncherConfig, ModulesConfig as LauncherModulesConfig};
use crate::launcher::modules::{
    self,
    apps::config::AppsConfig,
    calculator::config::CalculatorConfig,
    calendar::config::CalendarConfig,
    clipboard::config::ClipboardConfig,
    connectivity::config::{BluetoothModuleConfig, WifiModuleConfig},
    equalizer::config::EqualizerConfig,
    help::config::HelpConfig,
    kernel::config::KernelModuleConfig,
    keys::KeysConfig,
    mic::config::MicConfig,
    mpris::config::MprisConfig,
    packages::config::PackagesModuleConfig,
    power::PowerConfig,
    projection::ProjectionConfig,
    services::config::ServicesConfig,
    shell::config::ShellConfig,
    snapshots::config::SnapshotsConfig,
    sysinfo::config::SysInfoConfig,
    theme::config::ThemesConfig,
    vpnx::config::VpnxModuleConfig,
    wallpaper::config::{WallpaperConfig, WallpaperScheme},
    web::config::WebConfig,
};
use crate::notification::{NotificationConfig, NotificationPopupPosition};
use crate::osd::{OsdConfig, OsdPosition};
use crate::windows::PanelsConfig;

impl Editable for Config {
    fn title() -> &'static str {
        crate::language::text("Settings")
    }

    fn fields() -> Vec<Field<Self>> {
        flatten(Self::groups())
    }

    fn groups() -> Vec<Group<Self>> {
        vec![
            Group::new(
                "Desktop Shell",
                vec![
                    Field::nested(
                        "bar",
                        crate::language::text("Bar"),
                        |c: &Self| &c.bar,
                        |c: &mut Self| &mut c.bar,
                    )
                    .icon(IconName::Layout)
                    .describe(crate::language::text("Position, style and widgets")),
                    Field::nested(
                        "launcher",
                        crate::language::text("Launcher"),
                        |c: &Self| &c.launcher,
                        |c: &mut Self| &mut c.launcher,
                    )
                    .icon(IconName::MagnifyingGlass)
                    .describe(crate::language::text("Window size and search shortcuts")),
                    Field::nested(
                        "dock",
                        crate::language::text("Dock"),
                        |c: &Self| &c.dock,
                        |c: &mut Self| &mut c.dock,
                    )
                    .icon(IconName::Layers)
                    .describe(crate::language::text("Position and visibility")),
                    Field::nested(
                        "frame",
                        crate::language::text("Frame"),
                        |c: &Self| &c.frame,
                        |c: &mut Self| &mut c.frame,
                    )
                    .icon(IconName::Square)
                    .describe(crate::language::text("Screen frame and borders")),
                    Field::nested(
                        "notification",
                        crate::language::text("Notifications"),
                        |c: &Self| &c.notification,
                        |c: &mut Self| &mut c.notification,
                    )
                    .icon(IconName::Bell)
                    .describe(crate::language::text("Placement and sizes")),
                    Field::nested(
                        "control_center",
                        crate::language::text("Control center"),
                        |c: &Self| &c.control_center,
                        |c: &mut Self| &mut c.control_center,
                    )
                    .icon(IconName::Settings)
                    .describe(crate::language::text("Power commands")),
                    Field::nested(
                        "osd",
                        crate::language::text("On-screen display"),
                        |c: &Self| &c.osd,
                        |c: &mut Self| &mut c.osd,
                    )
                    .icon(IconName::Sliders)
                    .describe(crate::language::text("Volume and brightness")),
                    Field::nested(
                        "panels",
                        crate::language::text("Panels"),
                        |c: &Self| &c.panels,
                        |c: &mut Self| &mut c.panels,
                    )
                    .icon(IconName::Layout)
                    .describe(crate::language::text("Popup panels and menus")),
                    Field::nested(
                        "night_light",
                        crate::language::text("Night light"),
                        |c: &Self| &c.night_light,
                        |c: &mut Self| &mut c.night_light,
                    )
                    .icon(IconName::Moon)
                    .describe(crate::language::text(
                        "Warm screen tint and sunrise/sunset schedule",
                    )),
                ],
            ),
            Group::new(
                crate::language::text("Files"),
                vec![
                    Field::bundle(
                        "watch",
                        crate::language::text("Hot reload"),
                        vec![
                            Field::toggle("watch_config", "shell.kdl", lens!(watch_config)),
                            Field::toggle("watch_theme", "theme", lens!(watch_theme)),
                        ],
                    )
                    .icon(IconName::Refresh)
                    .describe(crate::language::text("Reload on file change")),
                ],
            ),
        ]
    }
}

/// The Look preset row for the bar:
/// Blocky / Rounded / Floating preset cards with miniature bar illustrations.
fn bar_look_field() -> Field<BarConfig> {
    let labels: Vec<&'static str> = Look::ALL.iter().map(|look| look.label()).collect();
    Field::presets(
        "look",
        "Look",
        &labels,
        |s: &BarConfig| {
            Look::current(s, ui::radius_scale())
                .and_then(|look| Look::ALL.iter().position(|l| *l == look))
                .unwrap_or(Look::ALL.len())
        },
        |path: &ConfigPath<BarConfig>, ix, cx| {
            if let Some(look) = Look::ALL.get(ix) {
                apply_look(*look, path, cx);
            }
        },
    )
    .icon(IconName::Sparkles)
    .describe("Choose a bar style and corner radius")
    .preview(|path: &ConfigPath<BarConfig>, cx: &App| look_preview(path, cx))
}

impl Editable for BarConfig {
    fn title() -> &'static str {
        crate::language::text("Bar")
    }

    fn fields() -> Vec<Field<Self>> {
        flatten(Self::groups())
    }

    fn groups() -> Vec<Group<Self>> {
        vec![
            Group::new("Look", vec![bar_look_field()]),
            Group::new(
                crate::language::text("Widgets"),
                vec![
                    Field::custom("start", crate::language::text("Layout"), LayoutPage::open)
                        .describe("Which widgets sit in each slot, and their order"),
                    Field::nested(
                        "modules",
                        crate::language::text("Widget settings"),
                        |c: &Self| &c.modules,
                        |c: &mut Self| &mut c.modules,
                    )
                    .describe("Options of each bar widget"),
                ],
            )
            .preview(super::layout_page::layout_editor),
            Group::new(
                "Placement",
                vec![
                    Field::choice(
                        "position",
                        crate::language::text("Position"),
                        lens!(position),
                        &BarPosition::ALL,
                        BarPosition::label,
                    )
                    .describe("Which edge of the screen the bar sits on; click an edge of the preview to move it")
                    .preview(bar_preview),
                    Field::choice(
                        "style",
                        crate::language::text("Style"),
                        lens!(style),
                        &BarStyle::ALL,
                        BarStyle::label,
                    )
                    .describe(
                        "Attached to the edge, floating, or bubbles. An attached bar \
                                 becomes a side of the frame when that is on",
                    )
                    .preview(bar_preview),
                    Field::number("size", crate::language::text("Size"), lens!(size as f64))
                        .range(16.0, 96.0)
                        .unit("px")
                        .describe("Thickness along the bar's main axis"),
                    Field::number("padding", "End padding", lens!(padding or 2.0))
                        .range(0.0, 64.0)
                        .unit("px")
                        .describe(
                            "Space before the first and after the last widget. Unset, it \
                             matches the space between widgets",
                        ),
                ],
            )
            .preview(bar_preview),
            Group::new(
                crate::language::text("Appearance"),
                vec![
                    opacity_field("Bar opacity", lens!(opacity or 1.0)),
                    Field::toggle("show_border", crate::language::text("Border"), lens!(show_border))
                        .describe("Hairline on the inner edge, or around a floating bar"),
                    Field::toggle(
                        "widget_background",
                        "Widget background",
                        lens!(widget_background),
                    ),
                    Field::toggle("widget_border", "Widget border", lens!(widget_border)),
                    Field::toggle("widget_stretch", "Widget stretch", lens!(widget_stretch))
                        .describe(
                            "Chips and workspace cells fill the bar's thickness and sit flush, \
                             for a blocky bar",
                        ),
                ],
            ),
            Group::new(
                "Styles",
                vec![
                    Field::nested(
                        "segments",
                        "Segments",
                        |c: &Self| &c.segments,
                        |c: &mut Self| &mut c.segments,
                    )
                    .describe("Gap, inset and padding of the boxes widgets sit in"),
                    Field::nested(
                        "floating",
                        "Floating",
                        |c: &Self| &c.floating,
                        |c: &mut Self| &mut c.floating,
                    )
                    .describe("Gap and radius when the style is floating"),
                ],
            ),
        ]
    }
}

impl Editable for FrameConfig {
    fn title() -> &'static str {
        crate::language::text("Frame")
    }

    fn fields() -> Vec<Field<Self>> {
        flatten(Self::groups())
    }

    fn groups() -> Vec<Group<Self>> {
        vec![
            Group::new(
                "",
                vec![
                    Field::toggle("enabled", crate::language::text("Enabled"), lens!(enabled))
                        .describe(
                            "A band around the work area. An attached bar and a taskbar dock \
                     become its sides; a floating bar or dock sits inside it",
                        ),
                    Field::number("thickness", "Thickness", lens!(thickness as f64))
                        .range(0.0, 32.0)
                        .unit("px")
                        .describe("Width of the band on the edges nothing sits on"),
                    Field::number(
                        "radius",
                        "Corner radius",
                        lens!(radius or f64::from(FrameConfig::RADIUS.base())),
                    )
                    .range(0.0, 48.0)
                    .unit("px")
                    .describe(RADIUS_FOLLOWS_THEME),
                    opacity_field(crate::language::text("Opacity"), lens!(opacity or 1.0))
                        .describe("Unset, the band matches the bar's background"),
                ],
            )
            .preview(frame_preview),
        ]
    }
}

impl Editable for BarSegmentsConfig {
    fn title() -> &'static str {
        "Bar segments"
    }

    fn fields() -> Vec<Field<Self>> {
        const PER_STYLE: &str = "Unset: 6 / 3 / 4 px with bubbles, 0 with every other style. Reset to default to \
             follow the style again";
        vec![
            Field::number("gap", "Gap", lens!(gap or 0.0))
                .range(0.0, 32.0)
                .unit("px")
                .describe(PER_STYLE),
            Field::number("inset", "Inset", lens!(inset or 0.0))
                .range(0.0, 16.0)
                .unit("px")
                .describe("Space between a segment and the bar's long edges"),
            Field::number(
                "padding",
                crate::language::text("Padding"),
                lens!(padding or 0.0),
            )
            .range(0.0, 32.0)
            .unit("px")
            .describe("Space inside a segment's two ends"),
        ]
    }
}

impl Editable for BarFloatingConfig {
    fn title() -> &'static str {
        "Floating bar"
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::number("gap", "Gap", lens!(gap as f64))
                .range(0.0, 64.0)
                .unit("px")
                .describe("Distance from the screen edges"),
            Field::number(
                "radius",
                "Corner radius",
                lens!(radius or f64::from(BarFloatingConfig::RADIUS.base())),
            )
            .range(0.0, 48.0)
            .unit("px")
            .describe(RADIUS_FOLLOWS_THEME),
        ]
    }
}

/// Why an unset radius or opacity shows a number the user never typed.
const RADIUS_FOLLOWS_THEME: &str =
    "Unset, the corner follows the theme's radius scale. Reset to default to follow it again";
const OPACITY_FOLLOWS_THEME: &str =
    "Unset, the surface follows the theme's opacity. Reset to default to follow it again";

/// The per-surface override of the theme's surface opacity.
fn opacity_field<S: Editable>(label: &'static str, lens: super::schema::Lens<S, f64>) -> Field<S> {
    Field::number("opacity", label, lens)
        .range(0.0, 1.0)
        .step(0.05)
        .describe(OPACITY_FOLLOWS_THEME)
}

/// The settings of one bar widget, if it has any; keyed by the widget's
/// config name, which is also its `[bar.modules.<key>]` table.
fn widget_field(widget: &BarWidgetMeta) -> Option<Field<crate::bar::config::ModulesConfig>> {
    type M = crate::bar::config::ModulesConfig;
    let label = widget.label;
    let field = match widget.name {
        "Clock" => Field::nested("clock", label, |m: &M| &m.clock, |m: &mut M| &mut m.clock),
        "Battery" => Field::nested(
            "battery",
            label,
            |m: &M| &m.battery,
            |m: &mut M| &mut m.battery,
        ),
        "Workspaces" => Field::nested(
            "workspaces",
            label,
            |m: &M| &m.workspaces,
            |m: &mut M| &mut m.workspaces,
        ),
        "Systray" => Field::nested("tray", label, |m: &M| &m.tray, |m: &mut M| &mut m.tray),
        "SysInfo" => Field::nested(
            "sysinfo",
            label,
            |m: &M| &m.sysinfo,
            |m: &mut M| &mut m.sysinfo,
        ),
        "Mpris" => Field::nested("mpris", label, |m: &M| &m.mpris, |m: &mut M| &mut m.mpris),
        "ActiveWindow" => Field::nested(
            "active_window",
            label,
            |m: &M| &m.active_window,
            |m: &mut M| &mut m.active_window,
        ),
        "KeyboardLayout" => Field::nested(
            "keyboard_layout",
            label,
            |m: &M| &m.keyboard_layout,
            |m: &mut M| &mut m.keyboard_layout,
        ),
        "Updates" => Field::nested(
            "updates",
            label,
            |m: &M| &m.updates,
            |m: &mut M| &mut m.updates,
        ),
        "Vpnx" => Field::nested("vpnx", label, |m: &M| &m.vpnx, |m: &mut M| &mut m.vpnx),
        "Spacer" => Field::nested(
            "spacer",
            label,
            |m: &M| &m.spacer,
            |m: &mut M| &mut m.spacer,
        ),
        "Separator" => Field::nested(
            "separator",
            label,
            |m: &M| &m.separator,
            |m: &mut M| &mut m.separator,
        ),
        _ => return None,
    };
    Some(field.icon(widget.icon).describe(widget.description))
}

impl Editable for crate::bar::config::ModulesConfig {
    fn title() -> &'static str {
        crate::language::text("Bar widgets")
    }

    fn fields() -> Vec<Field<Self>> {
        bar_widgets::widgets().filter_map(widget_field).collect()
    }
}

impl Editable for ClockConfig {
    fn title() -> &'static str {
        crate::language::text("Clock")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::text(
                "format_horizontal",
                "Horizontal format",
                lens!(format_horizontal),
            )
            .hint(TextHint::Strftime)
            .describe("strftime pattern when the bar is top or bottom"),
            Field::text("format_vertical", "Vertical format", lens!(format_vertical))
                .hint(TextHint::Strftime)
                .describe("strftime pattern when the bar is left or right"),
        ]
    }
}

impl Editable for BatteryConfig {
    fn title() -> &'static str {
        crate::language::text("Battery")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::toggle("show_icon", "Icon", lens!(show_icon)),
            Field::toggle("show_percentage", "Percentage", lens!(show_percentage)),
        ]
    }
}

impl Editable for BarWorkspacesConfig {
    fn title() -> &'static str {
        crate::language::text("Workspaces")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::toggle("show_icons", "Window icons", lens!(show_icons)),
            Field::toggle("show_numbers", "Workspace numbers", lens!(show_numbers)),
        ]
    }
}

impl Editable for TrayConfig {
    fn title() -> &'static str {
        crate::language::text("System tray")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::number("icon_size", "Icon size", lens!(icon_size or 16.0))
                .range(8.0, 48.0)
                .unit("px")
                .describe("Unset, tray icons match the bar's other icons. Reset to default to follow them again"),
        ]
    }
}

impl Editable for BarSysInfoConfig {
    fn title() -> &'static str {
        crate::language::text("System info")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::toggle("show_cpu", crate::language::text("CPU"), lens!(show_cpu)),
            Field::toggle(
                "show_memory",
                crate::language::text("Memory"),
                lens!(show_memory),
            ),
            Field::toggle("show_temp", "Temperature", lens!(show_temp)),
        ]
    }
}

impl Editable for BarMprisConfig {
    fn title() -> &'static str {
        crate::language::text("Media")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::toggle("show_cover", "Album cover", lens!(show_cover)),
            Field::number("max_width", "Maximum width", lens!(max_width as f64))
                .range(80.0, 600.0)
                .unit("px"),
        ]
    }
}

impl Editable for ActiveWindowConfig {
    fn title() -> &'static str {
        crate::language::text("Active window")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::integer("max_length", "Title length", lens!(max_length as f64))
                .range(8.0, 256.0)
                .unit("chars")
                .describe("Longer titles are cut with an ellipsis"),
            Field::toggle("show_app_icon", "App icon", lens!(show_app_icon)),
        ]
    }
}

impl Editable for KeyboardLayoutConfig {
    fn title() -> &'static str {
        crate::language::text("Keyboard layout")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![Field::toggle("show_flag", "Flag", lens!(show_flag))]
    }
}

impl Editable for BarUpdatesConfig {
    fn title() -> &'static str {
        "Updates"
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::toggle("show_count", "Update count", lens!(show_count)),
            Field::toggle(
                "show_when_empty",
                "Show when up to date",
                lens!(show_when_empty),
            ),
            Field::integer(
                "check_interval_hours",
                "Check interval",
                lens!(check_interval_hours as f64),
            )
            .range(1.0, 24.0)
            .unit("h"),
        ]
    }
}

impl Editable for BarVpnxConfig {
    fn title() -> &'static str {
        "VPNx"
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::toggle("show_label", "Show server/mode label", lens!(show_label)),
            Field::toggle("show_when_off", "Show when disconnected", lens!(show_when_off)),
            Field::toggle(
                "click_toggles",
                "Click toggles VPN",
                lens!(click_toggles),
            )
            .describe("Left-click toggles VPN instead of opening Control Center (right-click always toggles)"),
        ]
    }
}

impl Editable for SpacerConfig {
    fn title() -> &'static str {
        crate::language::text("Spacer")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::number("size", crate::language::text("Size"), lens!(size as f64))
                .range(2.0, 64.0)
                .step(2.0)
                .unit("px")
                .describe("Default gap width for Spacer items"),
        ]
    }
}

impl Editable for SeparatorConfig {
    fn title() -> &'static str {
        crate::language::text("Separator")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::choice(
                "style",
                crate::language::text("Style"),
                lens!(style),
                &SeparatorStyle::ALL,
                SeparatorStyle::label,
            ),
            Field::number(
                "margin",
                crate::language::text("Margin"),
                lens!(margin as f64),
            )
            .range(0.0, 32.0)
            .unit("px")
            .describe("Padding on each side of the divider"),
            Field::number(
                "thickness",
                crate::language::text("Thickness"),
                lens!(thickness as f64),
            )
            .range(1.0, 4.0)
            .unit("px")
            .describe("Line thickness or base dot size"),
        ]
    }
}

impl Editable for LauncherConfig {
    fn title() -> &'static str {
        crate::language::text("Launcher")
    }

    fn fields() -> Vec<Field<Self>> {
        flatten(Self::groups())
    }

    fn groups() -> Vec<Group<Self>> {
        vec![
            Group::new(
                "",
                vec![
                    Field::nested(
                        "modules",
                        "Modules",
                        |l: &Self| &l.modules,
                        |l: &mut Self| &mut l.modules,
                    )
                    .describe("Prefix and options of each launcher module"),
                ],
            ),
            Group::new(
                "Window Geometry",
                vec![
                    Field::number("width", crate::language::text("Width"), lens!(width as f64))
                        .range(300.0, 2000.0)
                        .unit("px")
                        .describe("Launcher window width")
                        .preview(launcher_preview),
                    Field::number(
                        "height",
                        crate::language::text("Height"),
                        lens!(height as f64),
                    )
                    .range(200.0, 1600.0)
                    .unit("px")
                    .describe("Launcher window height")
                    .preview(launcher_preview),
                    Field::toggle("centered", "Centered", lens!(centered))
                        .describe(
                            "Center the window on the screen. Off, it hangs from the top \
                             edge and the margins below apply",
                        )
                        .preview(launcher_preview),
                    Field::number("margin_top", "Margin top", lens!(margin_top as f64))
                        .range(0.0, 1000.0)
                        .unit("px")
                        .describe("Distance from screen top")
                        .preview(launcher_preview),
                    Field::number("margin_right", "Margin right", lens!(margin_right as f64))
                        .range(0.0, 1000.0)
                        .unit("px")
                        .preview(launcher_preview),
                    Field::number(
                        "margin_bottom",
                        "Margin bottom",
                        lens!(margin_bottom as f64),
                    )
                    .range(0.0, 1000.0)
                    .unit("px")
                    .preview(launcher_preview),
                    Field::number("margin_left", "Margin left", lens!(margin_left as f64))
                        .range(0.0, 1000.0)
                        .unit("px")
                        .preview(launcher_preview),
                    opacity_field(crate::language::text("Opacity"), lens!(opacity or 1.0))
                        .preview(launcher_preview),
                ],
            )
            .preview(launcher_preview),
        ]
    }
}

/// One launcher module's settings, decorated from the registry so the icon
/// and description are the module's own.
fn module_field(id: &str) -> Option<Field<LauncherModulesConfig>> {
    type M = LauncherModulesConfig;
    let field = match id {
        "apps" => Field::nested("apps", "Apps", |m: &M| &m.apps, |m: &mut M| &mut m.apps),
        "shell" => Field::nested("shell", "Shell", |m: &M| &m.shell, |m: &mut M| &mut m.shell),
        "web" => Field::nested(
            "web",
            crate::language::text("Web"),
            |m: &M| &m.web,
            |m: &mut M| &mut m.web,
        ),
        "wallpaper" => Field::nested(
            "wallpaper",
            crate::language::text("Wallpaper"),
            |m: &M| &m.wallpaper,
            |m: &mut M| &mut m.wallpaper,
        ),
        "themes" => Field::nested(
            "themes",
            crate::language::text("Themes"),
            |m: &M| &m.themes,
            |m: &mut M| &mut m.themes,
        ),
        "services" => Field::nested(
            "services",
            crate::language::text("Services"),
            |m: &M| &m.services,
            |m: &mut M| &mut m.services,
        ),
        "power" => Field::nested("power", "Power", |m: &M| &m.power, |m: &mut M| &mut m.power),
        "keys" => Field::nested(
            "keys",
            crate::language::text("Shortcuts"),
            |m: &M| &m.keys,
            |m: &mut M| &mut m.keys,
        ),
        "projection" => Field::nested(
            "projection",
            crate::language::text("Displays & Monitors"),
            |m: &M| &m.projection,
            |m: &mut M| &mut m.projection,
        ),
        "sysinfo" => Field::nested(
            "sysinfo",
            crate::language::text("System info"),
            |m: &M| &m.sysinfo,
            |m: &mut M| &mut m.sysinfo,
        ),
        "mpris" => Field::nested("mpris", "Media", |m: &M| &m.mpris, |m: &mut M| &mut m.mpris),
        "equalizer" => Field::nested(
            "equalizer",
            crate::language::text("Equalizer"),
            |m: &M| &m.equalizer,
            |m: &mut M| &mut m.equalizer,
        ),
        "mic" => Field::nested(
            "mic",
            crate::language::text("Microphone"),
            |m: &M| &m.mic,
            |m: &mut M| &mut m.mic,
        ),
        "calculator" => Field::nested(
            "calculator",
            crate::language::text("Calculator"),
            |m: &M| &m.calculator,
            |m: &mut M| &mut m.calculator,
        ),
        "clipboard" => Field::nested(
            "clipboard",
            crate::language::text("Clipboard"),
            |m: &M| &m.clipboard,
            |m: &mut M| &mut m.clipboard,
        ),
        "config" => Field::nested(
            "config",
            "Config",
            |m: &M| &m.config,
            |m: &mut M| &mut m.config,
        ),
        "help" => Field::nested(
            "help",
            crate::language::text("Help"),
            |m: &M| &m.help,
            |m: &mut M| &mut m.help,
        ),
        "calendar" => Field::nested(
            "calendar",
            crate::language::text("Calendar"),
            |m: &M| &m.calendar,
            |m: &mut M| &mut m.calendar,
        ),
        "snapshots" => Field::nested(
            "snapshots",
            "Snapshots",
            |m: &M| &m.snapshots,
            |m: &mut M| &mut m.snapshots,
        ),
        "packages" => Field::nested(
            "packages",
            "Packages",
            |m: &M| &m.packages,
            |m: &mut M| &mut m.packages,
        ),
        "kernel" => Field::nested(
            "kernel",
            "Kernel",
            |m: &M| &m.kernel,
            |m: &mut M| &mut m.kernel,
        ),
        "vpnx" => Field::nested("vpnx", "VPN", |m: &M| &m.vpnx, |m: &mut M| &mut m.vpnx),
        "wifi" => Field::nested("wifi", "Wi-Fi", |m: &M| &m.wifi, |m: &mut M| &mut m.wifi),
        "bluetooth" => Field::nested(
            "bluetooth",
            "Bluetooth",
            |m: &M| &m.bluetooth,
            |m: &mut M| &mut m.bluetooth,
        ),
        _ => return None,
    };
    Some(field)
}

impl Editable for LauncherModulesConfig {
    fn title() -> &'static str {
        "Launcher modules"
    }

    fn fields() -> Vec<Field<Self>> {
        // The registry is the one place that knows each module's icon and
        // description; building it only creates closures.
        modules::registry(&Self::default())
            .into_iter()
            .filter_map(|descriptor| {
                let meta = descriptor.meta;
                module_field(meta.id).map(|field| field.icon(meta.icon).describe(meta.description))
            })
            .collect()
    }
}

/// The prefix field every launcher module has.
fn prefix_field<S: Editable>(lens: super::schema::Lens<S, String>) -> Field<S> {
    Field::text("prefix", "Prefix", lens)
        .hint(TextHint::Prefix)
        .describe("What to type first to reach this module. Applies when the launcher reopens")
}

/// Modules whose only setting is the prefix.
macro_rules! prefix_only {
    ($($ty:ty => $title:expr),+ $(,)?) => {
        $(impl Editable for $ty {
            fn title() -> &'static str {
                $title
            }

            fn fields() -> Vec<Field<Self>> {
                vec![prefix_field(lens!(prefix))]
            }
        })+
    };
}

prefix_only! {
    ServicesConfig => crate::language::text("Services"),
    PowerConfig => crate::language::text("Power"),
    KeysConfig => crate::language::text("Shortcuts"),
    ProjectionConfig => crate::language::text("Displays & Monitors"),
    SysInfoConfig => crate::language::text("System info"),
    MprisConfig => crate::language::text("Media"),
    EqualizerConfig => crate::language::text("Equalizer"),
    MicConfig => crate::language::text("Microphone"),
    CalculatorConfig => crate::language::text("Calculator"),
    HelpConfig => crate::language::text("Help"),
    WebConfig => crate::language::text("Web"),
    CalendarConfig => crate::language::text("Calendar"),
    SnapshotsConfig => "Snapshots",
    PackagesModuleConfig => "Packages",
    KernelModuleConfig => "Kernel",
    VpnxModuleConfig => "VPN",
    WifiModuleConfig => "Wi-Fi",
    BluetoothModuleConfig => "Bluetooth",
}

impl Editable for ConfigEditorConfig {
    fn title() -> &'static str {
        "Config"
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            prefix_field(lens!(prefix)),
            Field::number("width", "Window width", lens!(width or 800.0))
                .range(400.0, 2000.0)
                .unit("px")
                .describe("Width of the config menu window. Unset to follow launcher width"),
            Field::number("height", "Window height", lens!(height or 540.0))
                .range(300.0, 1600.0)
                .unit("px")
                .describe("Height of the config menu window. Unset to follow launcher height"),
        ]
    }
}

impl Editable for AppsConfig {
    fn title() -> &'static str {
        "Apps"
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            prefix_field(lens!(prefix)),
            Field::number("width", "Window width", lens!(width or 600.0))
                .range(400.0, 2000.0)
                .unit("px")
                .describe("Custom width for apps menu. Unset to follow launcher width"),
            Field::number("height", "Window height", lens!(height or 450.0))
                .range(300.0, 1600.0)
                .unit("px")
                .describe("Custom height for apps menu. Unset to follow launcher height"),
        ]
    }
}

impl Editable for ClipboardConfig {
    fn title() -> &'static str {
        crate::language::text("Clipboard")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            prefix_field(lens!(prefix)),
            Field::number("width", "Window width", lens!(width or 600.0))
                .range(400.0, 2000.0)
                .unit("px")
                .describe("Custom width for clipboard menu. Unset to follow launcher width"),
            Field::number("height", "Window height", lens!(height or 450.0))
                .range(300.0, 1600.0)
                .unit("px")
                .describe("Custom height for clipboard menu. Unset to follow launcher height"),
        ]
    }
}

impl Editable for ThemesConfig {
    fn title() -> &'static str {
        crate::language::text("Themes")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            prefix_field(lens!(prefix)),
            Field::number("width", "Window width", lens!(width or 600.0))
                .range(400.0, 2000.0)
                .unit("px")
                .describe("Custom width for themes menu. Unset to follow launcher width"),
            Field::number("height", "Window height", lens!(height or 450.0))
                .range(300.0, 1600.0)
                .unit("px")
                .describe("Custom height for themes menu. Unset to follow launcher height"),
        ]
    }
}

impl Editable for ShellConfig {
    fn title() -> &'static str {
        "Shell"
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            prefix_field(lens!(prefix)),
            Field::text(
                "terminal",
                crate::language::text("Terminal"),
                lens!(terminal),
            )
            .hint(TextHint::Command)
            .describe("Terminal to run commands in; empty picks one that is installed"),
            Field::number("width", "Window width", lens!(width or 600.0))
                .range(400.0, 2000.0)
                .unit("px")
                .describe("Custom width for shell menu. Unset to follow launcher width"),
            Field::number("height", "Window height", lens!(height or 450.0))
                .range(300.0, 1600.0)
                .unit("px")
                .describe("Custom height for shell menu. Unset to follow launcher height"),
        ]
    }
}

impl Editable for WallpaperConfig {
    fn title() -> &'static str {
        crate::language::text("Wallpaper")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            prefix_field(lens!(prefix)),
            Field::text("directory", "Directory", lens!(directory))
                .hint(TextHint::Path)
                .describe("Where wallpapers are listed from; ~ is expanded"),
            Field::integer("columns", "Columns", lens!(columns as f64))
                .range(1.0, 8.0)
                .describe("Cards per grid row"),
            Field::toggle("matugen", "Wallpaper themes", lens!(matugen))
                .describe("Offer dark and light Material You themes generated from the wallpaper you set"),
            Field::toggle("auto_theme", "Theme follows wallpaper", lens!(auto_theme))
                .describe("Recolour the shell whenever you set a wallpaper, and at startup unless you picked a theme by hand"),
            Field::toggle(
                "sync_lock_greeter",
                "Lock & login follow theme & wallpaper",
                lens!(sync_lock_greeter),
            )
            .describe("Use your current theme and wallpaper on the lock screen and login screen"),
            Field::text("lock_wallpaper", "Lock & login wallpaper", lens!(lock_wallpaper))
                .hint(TextHint::Path)
                .describe("Custom wallpaper for lock & login screens when sync is turned off (empty uses default)"),
            Field::choice(
                "matugen_scheme",
                "Colour scheme",
                lens!(matugen_scheme),
                &WallpaperScheme::ALL,
                WallpaperScheme::label,
            )
            .describe("How strongly the wallpaper's colours show up: Tonal spot is calm, Vibrant and Expressive are bolder, Content and Fidelity stay closest to the image"),
            Field::number("width", "Window width", lens!(width or 600.0))
                .range(400.0, 2000.0)
                .unit("px")
                .describe("Custom width for wallpaper menu. Unset to follow launcher width"),
            Field::number("height", "Window height", lens!(height or 450.0))
                .range(300.0, 1600.0)
                .unit("px")
                .describe("Custom height for wallpaper menu. Unset to follow launcher height"),
        ]
    }
}

impl Editable for OsdConfig {
    fn title() -> &'static str {
        crate::language::text("On-screen display")
    }

    fn fields() -> Vec<Field<Self>> {
        flatten(Self::groups())
    }

    fn groups() -> Vec<Group<Self>> {
        vec![Group::new(
            "",
            vec![
                Field::choice(
                    "position",
                    crate::language::text("Position"),
                    lens!(position),
                    &OsdPosition::ALL,
                    OsdPosition::label,
                )
                .describe("Where volume and brightness indicators appear; click an edge of the preview"),
                opacity_field(crate::language::text("Opacity"), lens!(opacity or 1.0)),
            ],
        )
        .preview(osd_preview)]
    }
}

impl Editable for NotificationConfig {
    fn title() -> &'static str {
        crate::language::text("Notifications")
    }

    fn fields() -> Vec<Field<Self>> {
        flatten(Self::groups())
    }

    fn groups() -> Vec<Group<Self>> {
        vec![
            Group::new(
                "Popups",
                vec![
                    Field::choice(
                        "popup_position",
                        "Corner",
                        lens!(popup_position),
                        &NotificationPopupPosition::ALL,
                        NotificationPopupPosition::label,
                    )
                    .describe("Corner of the screen where popups appear; click preview to change")
                    .preview(notification_preview),
                    Field::number(
                        "popup_width",
                        crate::language::text("Width"),
                        lens!(popup_width as f64),
                    )
                    .range(200.0, 800.0)
                    .unit("px")
                    .describe("Width of notification cards")
                    .preview(notification_preview),
                    Field::number("popup_height", "Stack height", lens!(popup_height as f64))
                        .range(100.0, 1200.0)
                        .unit("px")
                        .describe("Most the stack of popups may take at rest")
                        .preview(notification_preview),
                    Field::integer(
                        "popup_stack_limit",
                        "Stack limit",
                        lens!(popup_stack_limit as f64),
                    )
                    .range(1.0, 64.0)
                    .describe("Popups kept on screen before the oldest is dropped")
                    .preview(notification_preview),
                    Field::number(
                        "popup_margin_top",
                        "Margin top",
                        lens!(popup_margin_top as f64),
                    )
                    .range(0.0, 400.0)
                    .unit("px")
                    .preview(notification_preview),
                    Field::number(
                        "popup_margin_right",
                        "Margin right",
                        lens!(popup_margin_right as f64),
                    )
                    .range(0.0, 400.0)
                    .unit("px")
                    .preview(notification_preview),
                    Field::number(
                        "popup_margin_bottom",
                        "Margin bottom",
                        lens!(popup_margin_bottom as f64),
                    )
                    .range(0.0, 400.0)
                    .unit("px")
                    .preview(notification_preview),
                    Field::number(
                        "popup_margin_left",
                        "Margin left",
                        lens!(popup_margin_left as f64),
                    )
                    .range(0.0, 400.0)
                    .unit("px")
                    .preview(notification_preview),
                ],
            )
            .preview(notification_preview),
            Group::new(
                "Cards",
                vec![
                    Field::number(
                        "popup_card_collapsed_height",
                        "Collapsed height",
                        lens!(popup_card_collapsed_height as f64),
                    )
                    .range(40.0, 400.0)
                    .unit("px"),
                    Field::number(
                        "popup_card_expanded_height",
                        "Expanded height",
                        lens!(popup_card_expanded_height as f64),
                    )
                    .range(40.0, 600.0)
                    .unit("px"),
                    opacity_field("Popup opacity", lens!(opacity or 1.0)),
                ],
            ),
            Group::new(
                "Notification center",
                vec![
                    Field::number(
                        "center_width",
                        crate::language::text("Width"),
                        lens!(center_width as f64),
                    )
                    .range(240.0, 1000.0)
                    .unit("px"),
                    Field::number(
                        "center_height",
                        crate::language::text("Height"),
                        lens!(center_height as f64),
                    )
                    .range(200.0, 1600.0)
                    .unit("px"),
                ],
            ),
        ]
    }
}

impl Editable for ControlCenterConfig {
    fn title() -> &'static str {
        crate::language::text("Control center")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::text(
                "power_actions.sleep",
                "Sleep command",
                lens!(power_actions.sleep),
            )
            .hint(TextHint::Command),
            Field::text(
                "power_actions.hibernate",
                "Hibernate command",
                lens!(power_actions.hibernate),
            )
            .hint(TextHint::Command),
            Field::text(
                "power_actions.reboot",
                "Reboot command",
                lens!(power_actions.reboot),
            )
            .hint(TextHint::Command),
            Field::text(
                "power_actions.poweroff",
                "Power off command",
                lens!(power_actions.poweroff),
            )
            .hint(TextHint::Command),
        ]
    }
}

impl Editable for DockConfig {
    fn title() -> &'static str {
        crate::language::text("Dock")
    }

    fn fields() -> Vec<Field<Self>> {
        flatten(Self::groups())
    }

    fn groups() -> Vec<Group<Self>> {
        vec![
            Group::new(
                "Position & Style",
                vec![
                    Field::toggle("enabled", crate::language::text("Enabled"), lens!(enabled))
                        .describe("Show the dock at all; off closes it and frees its reserved space")
                        .preview(dock_preview),
                    Field::choice(
                        "position",
                        crate::language::text("Position"),
                        lens!(position),
                        &BarPosition::ALL,
                        BarPosition::label,
                    )
                    .describe("Which edge of the screen the dock is attached to; click preview to change")
                    .preview(dock_preview),
                    Field::choice(
                        "style",
                        crate::language::text("Style"),
                        lens!(style),
                        &DockStyle::ALL,
                        DockStyle::label,
                    )
                    .describe("Floating off the edge like a card, or attached flush to it")
                    .preview(dock_preview),
                    Field::choice(
                        "align",
                        "Align",
                        lens!(align),
                        &DockAlign::ALL,
                        DockAlign::label,
                    )
                    .describe("Where the icons sit along the edge")
                    .preview(dock_preview),
                    Field::toggle("stretch", "Stretch", lens!(stretch))
                        .describe("Span the whole screen edge")
                        .preview(dock_preview),
                ],
            )
            .preview(dock_preview),
            Group::new(
                "Sizing & Look",
                vec![
                    Field::number("icon_size", "Icon size", lens!(icon_size as f64))
                        .range(16.0, 96.0)
                        .unit("px")
                        .describe("Size of app icons in the dock")
                        .preview(dock_preview),
                    opacity_field(crate::language::text("Opacity"), lens!(opacity or 1.0))
                        .preview(dock_preview),
                ],
            ),
            Group::new(
                "Behavior",
                vec![
                    Field::toggle("launcher", "Launcher button", lens!(launcher))
                        .describe("A button at the start of the dock that opens the launcher")
                        .preview(dock_preview),
                    Field::toggle("reserve_space", "Reserve space", lens!(reserve_space))
                        .describe("Reserve dock space so windows stay off it; a reserved dock never hides")
                        .preview(dock_preview),
                    Field::choice(
                        "visibility",
                        "Visibility",
                        lens!(visibility),
                        &DockVisibility::ALL,
                        DockVisibility::label,
                    )
                    .describe("Ignored while the dock reserves its space")
                    .preview(dock_preview),
                    Field::choice(
                        "hover_effect",
                        "Hover effect",
                        lens!(hover_effect),
                        &DockHoverEffect::ALL,
                        DockHoverEffect::label,
                    )
                    .describe("Magnify icon or lift on pointer hover")
                    .preview(dock_preview),
                    Field::choice(
                        "monitors",
                        "Monitors",
                        lens!(monitors),
                        &DockMonitors::ALL,
                        DockMonitors::label,
                    )
                    .describe("Displays where the dock appears")
                    .preview(dock_preview),
                ],
            ),
        ]
    }
}

impl Editable for PanelsConfig {
    fn title() -> &'static str {
        crate::language::text("Panels")
    }

    fn fields() -> Vec<Field<Self>> {
        vec![
            Field::toggle(
                "close_on_click_outside",
                "Close on click outside",
                lens!(close_on_click_outside),
            )
            .describe("That click is not passed on to what is underneath"),
            opacity_field(crate::language::text("Opacity"), lens!(opacity or 1.0)),
        ]
    }
}

impl Editable for NightLightConfig {
    fn title() -> &'static str {
        crate::language::text("Night light")
    }

    fn fields() -> Vec<Field<Self>> {
        flatten(Self::groups())
    }

    fn groups() -> Vec<Group<Self>> {
        vec![
            Group::new(
                crate::language::text("Color"),
                vec![
                    Field::toggle("enabled", crate::language::text("Enabled"), lens!(enabled))
                        .describe("Manual warm tint switch when schedule is Manual"),
                    Field::integer("temperature", "Temperature", lens!(temperature as f64))
                        .range(
                            f64::from(NIGHT_LIGHT_MIN_TEMPERATURE),
                            f64::from(NIGHT_LIGHT_NEUTRAL_TEMPERATURE),
                        )
                        .step(100.0)
                        .unit("K")
                        .describe("Warm color temperature in Kelvin (6500 K is neutral)"),
                ],
            ),
            Group::new(
                "Schedule",
                vec![
                    Field::choice(
                        "schedule",
                        "Schedule",
                        lens!(schedule),
                        &NightLightSchedule::ALL,
                        NightLightSchedule::label,
                    )
                    .describe(
                        "Manual toggle, local sunrise/sunset from coordinates, or custom hours",
                    ),
                    Field::number("latitude", "Latitude", lens!(latitude or 0.0))
                        .range(-90.0, 90.0)
                        .step(0.1)
                        .unit("°")
                        .describe(
                            "Manual latitude for local sunset and sunrise (positive = North)",
                        ),
                    Field::number("longitude", "Longitude", lens!(longitude or 0.0))
                        .range(-180.0, 180.0)
                        .step(0.1)
                        .unit("°")
                        .describe(
                            "Manual longitude for local sunset and sunrise (positive = East)",
                        ),
                    Field::text("start_time", "Start time", lens!(start_time))
                        .describe("Evening start time (HH:MM) when schedule is Custom hours"),
                    Field::text("end_time", "End time", lens!(end_time))
                        .describe("Morning end time (HH:MM) when schedule is Custom hours"),
                ],
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key an `Editable` names must exist in the struct's TOML, or the
    /// store would write a key serde ignores.
    fn keys_resolve<S: Editable>() {
        use super::super::schema::Editor;

        fn has_key(section: &impl serde::Serialize, key: &str) -> bool {
            let table: toml::Table = toml::from_str(&toml::to_string(section).unwrap()).unwrap();
            let mut node = Some(&toml::Value::Table(table));
            for segment in key.split('.') {
                node = node.and_then(|v| v.get(segment));
            }
            node.is_some()
        }

        let fields: Vec<_> = S::fields()
            .iter()
            .flat_map(|field| match &field.editor {
                Editor::Bundle(fields) => fields.to_vec(),
                _ => vec![field.clone()],
            })
            .collect();
        for field in fields {
            // A custom page or a preset writes its own keys; `key` only names the row.
            if matches!(
                field.editor,
                Editor::Custom { .. }
                    | Editor::Choice {
                        commit: Some(_),
                        ..
                    }
            ) {
                continue;
            }
            let mut sample = S::default();
            // An unset `Option` has no key in the default's TOML; give it a
            // value and the key has to appear.
            if !has_key(&sample, field.key)
                && let Editor::Number { lens, .. } = &field.editor
            {
                let shown = (lens.get)(&sample);
                (lens.set)(&mut sample, shown);
            }
            assert!(
                has_key(&sample, field.key),
                "{}: key {:?} missing",
                S::title(),
                field.key
            );
        }
    }

    #[test]
    fn every_field_key_exists_in_its_struct() {
        keys_resolve::<Config>();
        keys_resolve::<BarConfig>();
        keys_resolve::<BarFloatingConfig>();
        keys_resolve::<FrameConfig>();
        keys_resolve::<BarSegmentsConfig>();
        keys_resolve::<crate::bar::config::ModulesConfig>();
        keys_resolve::<ClockConfig>();
        keys_resolve::<BatteryConfig>();
        keys_resolve::<BarWorkspacesConfig>();
        keys_resolve::<TrayConfig>();
        keys_resolve::<BarSysInfoConfig>();
        keys_resolve::<BarMprisConfig>();
        keys_resolve::<ActiveWindowConfig>();
        keys_resolve::<KeyboardLayoutConfig>();
        keys_resolve::<BarUpdatesConfig>();
        keys_resolve::<BarVpnxConfig>();
        keys_resolve::<SpacerConfig>();
        keys_resolve::<SeparatorConfig>();
        keys_resolve::<LauncherConfig>();
        keys_resolve::<LauncherModulesConfig>();
        keys_resolve::<ShellConfig>();
        keys_resolve::<WallpaperConfig>();
        keys_resolve::<AppsConfig>();
        keys_resolve::<WebConfig>();
        keys_resolve::<ConfigEditorConfig>();
        keys_resolve::<OsdConfig>();
        keys_resolve::<NotificationConfig>();
        keys_resolve::<ControlCenterConfig>();
        keys_resolve::<DockConfig>();
        keys_resolve::<PanelsConfig>();
        keys_resolve::<NightLightConfig>();
    }

    /// Every registered launcher module has a settings row.
    #[test]
    fn every_launcher_module_is_listed() {
        let listed: Vec<&str> = LauncherModulesConfig::fields()
            .iter()
            .map(|field| field.key)
            .collect();
        for descriptor in modules::registry(&LauncherModulesConfig::default()) {
            assert!(
                listed.contains(&descriptor.meta.id),
                "{}",
                descriptor.meta.id
            );
        }
    }

    /// Choice values are written with the enum's serde spelling, whatever
    /// its `rename_all`.
    #[test]
    fn choices_use_serde_spellings() {
        let dock = DockConfig::default();
        // `visibility` sits in the placement bundle, `monitors` on its own.
        let field = |key: &str| {
            DockConfig::fields()
                .into_iter()
                .flat_map(|field| match &field.editor {
                    super::super::schema::Editor::Bundle(fields) => fields.to_vec(),
                    _ => vec![field],
                })
                .find(|f| f.key == key)
                .unwrap()
        };
        assert_eq!(
            field("visibility")
                .current_value(&dock)
                .unwrap()
                .to_string()
                .trim(),
            "\"intelligent-hide\""
        );
        assert_eq!(
            field("monitors")
                .current_value(&dock)
                .unwrap()
                .to_string()
                .trim(),
            "\"primaryonly\""
        );
    }

    /// Numbers keep the field's own TOML type.
    #[test]
    fn integers_are_written_as_integers() {
        let field = ActiveWindowConfig::fields()
            .into_iter()
            .find(|f| f.key == "max_length")
            .unwrap();
        let value = field.current_value(&ActiveWindowConfig::default()).unwrap();
        assert!(value.is_integer(), "{value}");
        assert!(field.is_modified(&ActiveWindowConfig {
            max_length: 7,
            ..Default::default()
        }));
    }
}
