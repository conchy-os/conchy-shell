//! Application configuration stored as a GPUI global.

mod codec;
pub(crate) mod lock_sync;
mod persistence;
mod signals;
mod state;
pub mod store;
mod theme;
pub(crate) use lock_sync::sync_lock_and_greeter;
pub(crate) use theme::desktop::ansi_prompt;

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use services::{FileWatcher, LocalSlot, NightLightConfig, ServiceMode};
use ui::{StoredTheme, Theme};

pub(crate) use persistence::{config_dir, write_atomic};
pub use signals::ConfigSignals;
pub use state::State;

use crate::state::AppState;

pub use crate::bar::config::{BarConfig, BarPosition, BarStyle, ModulesConfig};
pub use crate::control_center::ControlCenterConfig;
pub use crate::dock::DockConfig;
pub use crate::frame::FrameConfig;
pub use crate::launcher::config::LauncherConfig;
pub use crate::notification::{NotificationConfig, NotificationPopupPosition};
pub use crate::osd::{OsdConfig, OsdPosition};
pub use crate::windows::PanelsConfig;

/// Root application configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub bar: BarConfig,
    pub launcher: LauncherConfig,
    pub osd: OsdConfig,
    pub notification: NotificationConfig,
    pub control_center: ControlCenterConfig,
    pub dock: DockConfig,
    pub frame: FrameConfig,
    pub panels: PanelsConfig,
    pub night_light: NightLightConfig,
    /// Startup mode per service, keyed by the lowercased service name
    /// (`audio`, `tray`, ...). Services absent from the map start eagerly.
    /// Setting a mode from `;s` writes `state.kdl`, which then overrides
    /// this per service.
    pub services: BTreeMap<String, ServiceMode>,
    /// Watch shell.kdl for changes and hot-reload (requires restart to change).
    pub watch_config: bool,
    /// Watch theme.kdl for changes and hot-reload (requires restart to change).
    pub watch_theme: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bar: BarConfig::default(),
            launcher: LauncherConfig::default(),
            osd: OsdConfig::default(),
            notification: NotificationConfig::default(),
            control_center: ControlCenterConfig::default(),
            dock: DockConfig::default(),
            frame: FrameConfig::default(),
            panels: PanelsConfig::default(),
            night_light: NightLightConfig::default(),
            services: BTreeMap::new(),
            watch_config: true,
            watch_theme: true,
        }
    }
}

impl Global for Config {}

impl Config {
    /// Initialize the global config.
    ///
    /// A file we can't parse costs the session its settings, but never the
    /// file itself: the shell persists its own values to `state.kdl` (see
    /// [`State`]), the config editor edits `shell.kdl` one node at a time
    /// (see [`store`]) and refuses a file that does not parse, and both watchers keep the last good value until the next save
    /// fixes the file. `gpuishell --validate` reports where the parse gave up.
    pub fn init(cx: &mut App) {
        let config = match persistence::load_or_create() {
            Ok(config) => config,
            Err(err) => {
                tracing::warn!("Failed to load config, using defaults: {err:#}");
                Config::default()
            }
        };

        let theme = match theme::persistence::load_theme() {
            Ok(theme) => theme,
            Err(err) => {
                tracing::warn!("Failed to load theme, using defaults: {err:#}");
                Theme::default()
            }
        };

        theme::desktop::sync(&theme);
        Theme::set(theme, cx);
        cx.set_global(config);
        State::init(cx);
        ConfigSignals::init(cx);

        Self::start_hot_reload(cx);
        Self::start_conchy_config_listener(cx);
    }

    /// Get the global config.
    #[inline(always)]
    pub fn global(cx: &App) -> &Config {
        cx.global::<Config>()
    }

    /// Reload config from disk and replace the global config. A file that
    /// stopped parsing mid-edit leaves the running config alone.
    pub fn reload(cx: &mut App) {
        match persistence::load() {
            Ok(config) => {
                *cx.global_mut::<Config>() = config;
                ConfigSignals::publish(cx);
                AppState::notification(cx).clear_local(LocalSlot::ConfigError);
            }
            Err(err) => {
                tracing::warn!("Failed to reload config from disk: {err:#}");
                notify_parse_failure(LocalSlot::ConfigError, "shell.kdl", &err, cx);
            }
        }
    }

    /// Reload theme from disk and replace the global theme.
    fn reload_theme(cx: &mut App) {
        match theme::persistence::load_theme() {
            Ok(theme) => {
                theme::desktop::sync(&theme);
                Theme::set(theme, cx);
                // The portal-only host also watches themes but has no notification service.
                if cx.has_global::<AppState>() {
                    AppState::notification(cx).clear_local(LocalSlot::ThemeError);
                }
            }
            Err(err) => {
                tracing::warn!("Failed to reload theme from disk: {err:#}");
                if cx.has_global::<AppState>() {
                    notify_parse_failure(LocalSlot::ThemeError, "theme.kdl", &err, cx);
                }
            }
        }
    }

    /// Persist current global theme colors to `theme.kdl`.
    pub fn save_theme(cx: &App) -> anyhow::Result<()> {
        let res = theme::persistence::save_theme(Theme::global(cx));
        if res.is_ok() {
            let wp = &cx.config().launcher.modules.wallpaper;
            sync_lock_and_greeter(wp.sync_lock_greeter, &wp.lock_wallpaper);
        }
        res
    }

    /// Persist a provided theme colors to `theme.kdl`.
    pub fn save_theme_value(theme: &Theme) -> anyhow::Result<()> {
        theme::persistence::save_theme(theme)
    }

    fn start_hot_reload(cx: &mut App) {
        let config = cx.global::<Config>();
        let watch_config = config.watch_config;
        let watch_theme = config.watch_theme;

        // Start config file watcher
        if watch_config {
            let config_path = match persistence::config_path() {
                Ok(path) => path,
                Err(err) => {
                    tracing::warn!("Failed to determine config path for hot reload: {err:#}");
                    return;
                }
            };

            let mut rx = FileWatcher::watch(config_path);

            cx.spawn(async move |cx| {
                while rx.recv().await.is_some() {
                    // A reload would throw away edits the user has not saved
                    // or discarded yet.
                    if store::has_pending() {
                        continue;
                    }
                    cx.update(|cx| {
                        tracing::info!("Config file changed, reloading");
                        Config::reload(cx);
                        cx.refresh_windows();
                    });
                }
            })
            .detach();
        }

        // Start theme file watcher
        if watch_theme {
            let theme_path = match theme::persistence::theme_path() {
                Ok(path) => path,
                Err(err) => {
                    tracing::warn!("Failed to determine theme path for hot reload: {err:#}");
                    return;
                }
            };

            let mut rx = FileWatcher::watch(theme_path);

            cx.spawn(async move |cx| {
                while rx.recv().await.is_some() {
                    cx.update(|cx| {
                        tracing::info!("Theme file changed, reloading");
                        Self::reload_theme(cx);
                        cx.refresh_windows();
                    });
                }
            })
            .detach();
        }
    }

    /// `conchy-config set shell ...` and the daemon's file watcher both end in
    /// a `PropertyChanged` signal; the file is the truth, so read it again.
    fn start_conchy_config_listener(cx: &mut App) {
        cx.spawn(async move |cx| {
            let connection = match zbus::Connection::session().await {
                Ok(conn) => conn,
                Err(err) => {
                    tracing::debug!("No D-Bus session for conchy-config: {err:#}");
                    return;
                }
            };

            let client = match conchy_config::ConfigClient::new(&connection).await {
                Ok(c) => c,
                Err(err) => {
                    tracing::debug!("org.conchy.Config service not running: {err:#}");
                    return;
                }
            };

            tracing::info!("Connected to org.conchy.Config D-Bus daemon");

            if let Ok(mut stream) = client.receive_property_changed().await {
                use futures_util::StreamExt;
                while let Some(signal) = stream.next().await {
                    let Ok(args) = signal.args() else { continue };
                    if args.channel != "shell" || store::has_pending() {
                        continue;
                    }
                    tracing::info!("D-Bus Config update: {} = {}", args.key, args.value);
                    cx.update(|cx| {
                        Config::reload(cx);
                        cx.refresh_windows();
                    });
                }
            }
        })
        .detach();
    }
}

/// Trait for accessing active app configuration from `App`.
pub trait ActiveConfig {
    fn config(&self) -> &Config;
}

impl ActiveConfig for App {
    #[inline(always)]
    fn config(&self) -> &Config {
        Config::global(self)
    }
}

/// Parse every config file without applying it, printing each verdict and any
/// parse diagnostic. `false` when one of them failed, so `--validate` can exit
/// non-zero - the point is to check a file before the shell reloads it.
pub fn validate() -> bool {
    fn check<T>(
        path: anyhow::Result<PathBuf>,
        parse: fn(&std::path::Path) -> anyhow::Result<Option<T>>,
    ) -> bool {
        let verdict = path.and_then(|path| {
            let verdict = match parse(&path)? {
                Some(_) => "ok",
                None => "absent, defaults apply",
            };
            println!("{}: {verdict}", path.display());
            Ok(())
        });

        match verdict {
            Ok(()) => true,
            Err(err) => {
                eprintln!("{err:#}");
                false
            }
        }
    }

    // `&`, not `&&`: report every file rather than stopping at the first bad one.
    check(persistence::config_path(), persistence::parse_config)
        & check(
            theme::persistence::theme_path(),
            persistence::parse_kdl::<StoredTheme>,
        )
        & check(state::state_path(), persistence::parse_kdl::<State>)
}

/// Notify about anything [`Config::init`] could not parse. Called once the
/// notification service exists - `init` runs before it, so it has nobody to
/// tell. Re-reading two small files beats threading the errors through.
pub fn report_load_errors(cx: &App) {
    if let Err(err) = persistence::load() {
        notify_parse_failure(LocalSlot::ConfigError, "shell.kdl", &err, cx);
    }

    if let Err(err) = theme::persistence::load_theme() {
        notify_parse_failure(LocalSlot::ThemeError, "theme.kdl", &err, cx);
    }
}

/// Tell the user, where they will actually see it, that a file did not load.
/// The warning in the log scrolls past unread; this is the visible half of the
/// same message, and it stays until the file parses again.
fn notify_parse_failure(slot: LocalSlot, file: &str, err: &anyhow::Error, cx: &App) {
    AppState::notification(cx).post_local(slot, format!("{file} was not loaded"), one_line(err));
}

/// Flatten a parse diagnostic into one line. The caret block toml draws is
/// noise in a notification card, and the reason - `unknown variant ...` - is
/// the line underneath it.
pub(super) fn one_line(err: &anyhow::Error) -> String {
    format!("{err:#}")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !is_snippet(line))
        .collect::<Vec<_>>()
        .join(" - ")
}

/// A line of the `2 | position = "sideways"` block toml prints under an error.
fn is_snippet(line: &str) -> bool {
    line.starts_with('|')
        || line.contains("^^^")
        || line
            .split_once(" | ")
            .is_some_and(|(number, _)| number.chars().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    use super::*;

    /// Hand-written service modes stay readable from `shell.kdl`; the
    /// overlay that `state.kdl` puts on top of them is tested in `state`.
    #[test]
    fn service_modes_round_trip_through_kdl() {
        let mut config = Config::default();
        config
            .services
            .insert("tray".to_string(), ServiceMode::Lazy);
        config
            .services
            .insert("bluetooth".to_string(), ServiceMode::Off);

        let encoded = persistence::to_text(&config).expect("config serializes");
        let decoded = persistence::config_from_text(&encoded).expect("config parses back");

        assert_eq!(decoded.services.get("tray"), Some(&ServiceMode::Lazy));
        assert_eq!(decoded.services.get("bluetooth"), Some(&ServiceMode::Off));
        assert_eq!(decoded.services.get("audio"), None);
    }

    /// What lands in the notification card: one line, and the reason the parse
    /// failed has to survive - it is the only part the user can act on.
    #[test]
    fn a_parse_diagnostic_flattens_to_one_readable_line() {
        let err = persistence::config_from_text("bar {\n    position \"sideways\"\n}\n")
            .context("Failed to parse /tmp/shell.kdl")
            .expect_err("that position does not exist");

        let line = one_line(&err);

        assert_eq!(line.lines().count(), 1, "{line}");
        assert!(line.contains("Failed to parse /tmp/shell.kdl"), "{line}");
        assert!(line.contains("unknown variant `sideways`"), "{line}");
    }

    /// Parses the config actually on this machine, if there is one. Skips
    /// silently when there is not, so CI stays hermetic.
    #[test]
    fn the_live_config_on_this_machine_parses() {
        let Ok(path) = super::persistence::config_path() else {
            return;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };

        // A template that has not been migrated yet holds no settings.
        if let Err(err) = persistence::config_from_text(&raw) {
            panic!("live config at {} does not parse: {err:#}", path.display());
        }
    }

    /// Configs written before the SVG icon switch still hold Nerd Font
    /// glyphs. One of those must not fail the parse - doing so drops every
    /// other setting in the file, which is how a `position = "top"` bar
    /// silently came back vertical.
    #[test]
    fn a_stale_icon_glyph_does_not_discard_the_rest_of_the_config() {
        let raw = concat!(
            "bar {\n",
            "    position \"top\"\n",
            "    modules {\n",
            "        launcher_btn icon=\"\u{f003b}\"\n",
            "    }\n",
            "}\n",
            "notification {\n",
            "    icons bell=\"\u{f009a}\"\n",
            "}\n",
        );

        let config = persistence::config_from_text(raw).expect("config parses despite stale icons");

        assert_eq!(config.bar.position, crate::bar::config::BarPosition::Top);
        assert_eq!(config.bar.modules.launcher_btn.icon, None);
        assert_eq!(config.notification.icons.bell, None);
    }

    #[test]
    fn night_light_config_round_trips_through_kdl() {
        let mut config = Config::default();
        config.night_light.enabled = true;
        config.night_light.temperature = 3500;
        config.night_light.schedule = services::NightLightSchedule::Sun;
        config.night_light.latitude = Some(55.7558);
        config.night_light.longitude = Some(37.6173);

        let encoded = persistence::to_text(&config).expect("config serializes");
        let decoded = persistence::config_from_text(&encoded).expect("config parses back");

        assert_eq!(decoded.night_light, config.night_light);
    }
}
