use serde::{Deserialize, Serialize};

use super::modules::{
    apps::config::AppsConfig,
    calculator::config::CalculatorConfig,
    calendar::config::CalendarConfig,
    clipboard::config::ClipboardConfig,
    config::config::ConfigEditorConfig,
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
    wallpaper::config::WallpaperConfig,
    web::config::WebConfig,
};

/// Launcher window configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub width: f32,
    pub height: f32,
    /// Centered on the screen, whatever the module's size. Off, the window
    /// hangs from the top edge by `margin_top`, and the margins apply.
    pub centered: bool,
    pub margin_top: f32,
    pub margin_right: f32,
    pub margin_bottom: f32,
    pub margin_left: f32,
    /// Opacity of the launcher surface, from 0.0 to 1.0. Defaults to 0.62 over the blurred backdrop.
    pub opacity: Option<f32>,
    /// Per-module settings, `[launcher.modules.<id>]`.
    #[serde(alias = "views")]
    pub modules: ModulesConfig,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            width: 600.0,
            height: 450.0,
            centered: true,
            margin_top: 100.0,
            margin_right: 0.0,
            margin_bottom: 0.0,
            margin_left: 0.0,
            opacity: None,
            modules: ModulesConfig::default(),
        }
    }
}

/// Configuration for launcher modules.
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModulesConfig {
    pub apps: AppsConfig,
    pub shell: ShellConfig,
    pub web: WebConfig,
    pub wallpaper: WallpaperConfig,
    pub themes: ThemesConfig,
    pub services: ServicesConfig,
    pub power: PowerConfig,
    pub projection: ProjectionConfig,
    pub keys: KeysConfig,
    pub sysinfo: SysInfoConfig,
    pub mpris: MprisConfig,
    pub equalizer: EqualizerConfig,
    pub mic: MicConfig,
    pub calculator: CalculatorConfig,
    pub calendar: CalendarConfig,
    pub clipboard: ClipboardConfig,
    pub config: ConfigEditorConfig,
    pub help: HelpConfig,
    pub snapshots: SnapshotsConfig,
    #[serde(alias = "updates")]
    pub packages: PackagesModuleConfig,
    pub kernel: KernelModuleConfig,
    pub vpnx: VpnxModuleConfig,
    pub wifi: WifiModuleConfig,
    pub bluetooth: BluetoothModuleConfig,
}
