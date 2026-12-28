//! Services for system integration via D-Bus and other interfaces.
//!
//! This crate provides reactive services for monitoring and controlling
//! system components like battery, power profiles, compositor, audio, network, etc.

pub mod appearance;
pub mod applications;
pub mod audio;
pub mod autostart;
pub mod bluetooth;
pub mod brightness;
pub mod bus;
pub mod clipboard;
pub mod compositor;
pub mod core;
mod device_state;
pub mod display_profiles;
pub mod equalizer;
pub mod fingerprint;
pub mod fsutil;
pub mod game_mode;
pub mod ini;
pub mod input;
pub mod jobs;
pub mod kdl_edit;
pub mod kernels;
pub mod lifecycle;
pub mod mic;
pub mod mimeapps;
pub mod mpris;
pub mod network;
pub mod night_light;
#[allow(clippy::too_many_arguments)]
// zbus's `#[interface(proxy(..))]` expands `notify` into a generated proxy method clippy flags
pub mod notification;
pub mod packages;
pub mod polkit;
pub mod power_controls;
pub mod privacy;
pub mod process;
pub mod pwutil;
pub mod recording;
pub mod snapshots;
pub mod status;
pub mod sysinfo;
pub mod themes;
pub mod tray;
pub mod updates;
pub mod upower;
pub mod vpnx;
pub mod wallpaper;
pub mod watcher;
pub mod wm_config;
pub mod xkb;

pub use applications::{Application, ApplicationsService};
pub use audio::{AudioCommand, AudioData, AudioSubscriber};
pub use bluetooth::{
    BluetoothCommand, BluetoothData, BluetoothDevice, BluetoothDeviceType, BluetoothState,
    BluetoothSubscriber,
};
pub use brightness::{BrightnessCommand, BrightnessData, BrightnessSubscriber};
pub use clipboard::{ClipContent, ClipEntry, ClipboardCommand, ClipboardData, ClipboardSubscriber};
pub use compositor::{
    ActiveWindow, CompositorBackend, CompositorCommand, CompositorState, CompositorSubscriber,
    Monitor, OutputConfig, OutputMode, Window, WindowGeometry, Workspace,
};
pub use core::ServiceCore;
pub use equalizer::{
    EngineState as EqualizerEngineState, EqualizerCommand, EqualizerData, EqualizerSubscriber,
    OutputDevice,
};
pub use jobs::JobQueue;
pub use kernels::{
    AvailableKernel, BootSpaceInfo, InstalledKernel, KernelOverview, KernelParam, SchedExtState,
    ScxMode, ScxSchedulerInfo,
};
pub use lifecycle::{Lifecycle, ManagedService, RunToken, ServiceMode};
pub use mic::{EngineState as MicEngineState, InputDevice, MicCommand, MicData, MicSubscriber};
pub use mpris::{
    MprisCommand, MprisData, MprisPlayerData, MprisPlayerMetadata, MprisSubscriber,
    PlaybackPosition, PlaybackStatus, PlayerCommand,
};
pub use network::{
    AccessPoint, ActiveConnectionInfo, ConnectivityState, DeviceState, DeviceType, NetworkCommand,
    NetworkData, NetworkStatistics, NetworkSubscriber, VpnProfile, WifiAttempt, WifiAttemptStatus,
};
pub use night_light::{
    DEFAULT_TEMPERATURE as NIGHT_LIGHT_DEFAULT_TEMPERATURE,
    MIN_TEMPERATURE as NIGHT_LIGHT_MIN_TEMPERATURE,
    NEUTRAL_TEMPERATURE as NIGHT_LIGHT_NEUTRAL_TEMPERATURE, NightLightCommand, NightLightConfig,
    NightLightData, NightLightSchedule, NightLightSubscriber,
};
pub use notification::{
    LocalSlot, Notification, NotificationCommand, NotificationData, NotificationSubscriber,
};
pub use packages::{InstallReason, PackageDetail, PackageSource, PackageSummary, RemovalSafety};
pub use privacy::{ApplicationNode, Media, PrivacyData, PrivacySubscriber};
pub use process::{spawn_reaped, spawn_terminal};
pub use snapshots::{SnapshotBootInfo, SnapshotItem};
pub use status::ServiceStatus;
pub use sysinfo::{DiskInfo, NetworkInfo, SysInfoData, SysInfoSubscriber};
pub use themes::{
    Base16Palette, Base16Scheme, PROVIDERS as THEME_PROVIDERS, ThemeProvider, ThemeRepository,
    load_stylix_scheme,
};
pub use tray::{
    MenuLayout, MenuLayoutProps, TrayCommand, TrayData, TrayIcon, TrayItem, TraySubscriber,
};
pub use updates::{PackageUpdate, UpdatesData, UpdatesSubscriber};
pub use upower::{
    BatteryData, BatteryLevel, BatteryState, BatteryTechnology, ChargeLimit, PowerProfile,
    UPowerCommand, UPowerData, UPowerSubscriber, WarningLevel,
};
pub use vpnx::{
    DpiStrategyInfo, OverlayInfo, ProxyGroup, SubscriptionInfo, VpnxActiveTarget, VpnxCommand,
    VpnxData, VpnxMode, VpnxProfile, VpnxState, VpnxSubscriber,
};
pub use wallpaper::{
    WallpaperCommand, WallpaperData, WallpaperEngine, WallpaperSubscriber, current_wallpaper,
};
pub use watcher::FileWatcher;
