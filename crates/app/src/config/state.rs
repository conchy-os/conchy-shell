//! Values the shell persists on its own, kept out of `shell.kdl`.
//!
//! `shell.kdl` is hand-written, so the shell never serializes over it: a
//! dock pin toggled from the UI or a service mode set from `;s` lands in
//! `state.kdl` instead. The settings editor is the one exception, and it edits
//! `shell.kdl` one node at a time (see `store`), so a file that does not parse
//! is never written and nothing else in it moves.
//!
//! Each field here overrides its `shell.kdl` counterpart rather than
//! replacing it, so a hand-written value stays live until the UI overrides it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{App, AppContext, Global};
use serde::{Deserialize, Serialize};
use services::{
    NIGHT_LIGHT_MIN_TEMPERATURE, NIGHT_LIGHT_NEUTRAL_TEMPERATURE, NightLightConfig, ServiceMode,
};

use super::persistence::{config_dir, parse_kdl, write_kdl};
use super::{ActiveConfig, ConfigSignals};

/// State written by the shell itself.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Overrides `dock.pinned`. Stays `None` until something is pinned from
    /// the UI, so a hand-written list keeps working until then.
    pinned: Option<Vec<String>>,
    /// Overrides `[services]`, per service.
    services: BTreeMap<String, ServiceMode>,
    /// Overrides `night_light.enabled` when toggled from the control center.
    night_light_enabled: Option<bool>,
    /// Overrides `night_light.temperature` when changed from the control center.
    night_light_temperature: Option<u32>,
    /// Apply a power profile at login and when the power source changes.
    auto_power_profile: bool,
}

impl Global for State {}

/// Last save generation handed out, and the last one written. Saves run on
/// the background executor, so an older one finishing late must not land.
static NEXT_SAVE: AtomicU64 = AtomicU64::new(0);
static WRITTEN_SAVE: Mutex<u64> = Mutex::new(0);

impl State {
    /// Load `state.kdl` into the global. A broken one is not worth a fuss:
    /// the config values it overrides still apply.
    pub(super) fn init(cx: &mut App) {
        let state = load().unwrap_or_else(|err| {
            tracing::warn!("Failed to load state, using config values: {err:#}");
            State::default()
        });
        cx.set_global(state);
    }

    /// Pinned dock entries: what the UI last saved, else what `shell.kdl`
    /// declares.
    pub fn pinned(cx: &App) -> &[String] {
        cx.global::<Self>()
            .pinned
            .as_deref()
            .unwrap_or(&cx.config().dock.pinned)
    }

    /// Replace the pinned list and persist it.
    pub fn set_pinned(pinned: Vec<String>, cx: &mut App) {
        cx.global_mut::<Self>().pinned = Some(pinned);
        Self::save(cx);
        ConfigSignals::publish(cx);
    }

    /// Startup mode for a service: what the UI last saved, else what
    /// `shell.kdl` declares, else eager.
    pub fn service_mode(name: &str, cx: &App) -> ServiceMode {
        resolve_mode(&cx.global::<Self>().services, &cx.config().services, name)
    }

    /// Set a service's startup mode and persist it.
    pub fn set_service_mode(name: &str, mode: ServiceMode, cx: &mut App) {
        cx.global_mut::<Self>()
            .services
            .insert(name.to_lowercase(), mode);
        Self::save(cx);
    }

    pub fn auto_power_profile(cx: &App) -> bool {
        cx.global::<Self>().auto_power_profile
    }

    pub fn set_auto_power_profile(enabled: bool, cx: &mut App) {
        cx.global_mut::<Self>().auto_power_profile = enabled;
        Self::save(cx);
        ConfigSignals::publish(cx);
    }

    /// Effective Night Light config (`shell.kdl` with `state.kdl` overrides on top).
    pub fn night_light_config(cx: &App) -> NightLightConfig {
        let state = cx.global::<Self>();
        let mut cfg = cx.config().night_light.clone();
        if let Some(enabled) = state.night_light_enabled {
            cfg.enabled = enabled;
        }
        if let Some(temp) = state.night_light_temperature {
            cfg.temperature =
                temp.clamp(NIGHT_LIGHT_MIN_TEMPERATURE, NIGHT_LIGHT_NEUTRAL_TEMPERATURE);
        }
        cfg
    }

    /// Persist Night Light manual enable toggle in `state.kdl`.
    pub fn set_night_light_enabled(enabled: bool, cx: &mut App) {
        cx.global_mut::<Self>().night_light_enabled = Some(enabled);
        Self::save(cx);
        ConfigSignals::publish(cx);
    }

    /// Persist Night Light color temperature (Kelvin) in `state.kdl`.
    pub fn set_night_light_temperature(temperature: u32, cx: &mut App) {
        cx.global_mut::<Self>().night_light_temperature =
            Some(temperature.clamp(NIGHT_LIGHT_MIN_TEMPERATURE, NIGHT_LIGHT_NEUTRAL_TEMPERATURE));
        Self::save(cx);
        ConfigSignals::publish(cx);
    }

    /// Drop a UI override when `;cfg` writes the corresponding `night_light` key.
    pub(super) fn clear_night_light_override(key: &str, cx: &mut App) {
        let state = cx.global_mut::<Self>();
        let changed = match key {
            "enabled" => state.night_light_enabled.take().is_some(),
            "temperature" => state.night_light_temperature.take().is_some(),
            "" => {
                state.night_light_enabled.take().is_some()
                    | state.night_light_temperature.take().is_some()
            }
            _ => false,
        };
        if changed {
            Self::save(cx);
        }
    }

    fn save(cx: &App) {
        let state = cx.global::<Self>().clone();
        let generation = NEXT_SAVE.fetch_add(1, Ordering::Relaxed) + 1;
        cx.background_spawn(async move {
            let Ok(mut written) = WRITTEN_SAVE.lock() else {
                return;
            };
            if *written > generation {
                return;
            }
            match state_path().and_then(|path| write_kdl(&path, &state)) {
                Ok(()) => *written = generation,
                Err(err) => tracing::warn!("Failed to persist state: {err:#}"),
            }
        })
        .detach();
    }
}

/// Service names are keyed lowercased in both maps.
fn resolve_mode(
    state: &BTreeMap<String, ServiceMode>,
    config: &BTreeMap<String, ServiceMode>,
    name: &str,
) -> ServiceMode {
    let name = name.to_lowercase();
    state
        .get(&name)
        .or_else(|| config.get(&name))
        .copied()
        .unwrap_or_default()
}

pub(super) fn state_path() -> anyhow::Result<PathBuf> {
    Ok(config_dir()?.join("state.kdl"))
}

fn load() -> anyhow::Result<State> {
    Ok(parse_kdl(&state_path()?)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes(pairs: &[(&str, ServiceMode)]) -> BTreeMap<String, ServiceMode> {
        pairs
            .iter()
            .map(|(name, mode)| ((*name).to_string(), *mode))
            .collect()
    }

    #[test]
    fn state_overrides_config_which_overrides_the_default() {
        let state = modes(&[("tray", ServiceMode::Eager)]);
        let config = modes(&[("tray", ServiceMode::Off), ("audio", ServiceMode::Lazy)]);

        // The UI had the last word on tray.
        assert_eq!(resolve_mode(&state, &config, "Tray"), ServiceMode::Eager);
        // Nothing in state, so the hand-written value stands.
        assert_eq!(resolve_mode(&state, &config, "Audio"), ServiceMode::Lazy);
        // Neither file mentions it.
        assert_eq!(
            resolve_mode(&state, &config, "Bluetooth"),
            ServiceMode::Eager
        );
    }

    #[test]
    fn state_round_trips_through_kdl() {
        use services::NIGHT_LIGHT_DEFAULT_TEMPERATURE;
        let state = State {
            pinned: Some(vec!["firefox.desktop".to_string()]),
            services: modes(&[("tray", ServiceMode::Off)]),
            auto_power_profile: true,
            night_light_enabled: Some(true),
            night_light_temperature: Some(NIGHT_LIGHT_DEFAULT_TEMPERATURE - 300),
        };

        let encoded = super::super::persistence::to_text(&state).expect("state serializes");
        let decoded: State =
            super::super::persistence::from_text(&encoded).expect("state parses back");

        assert_eq!(
            decoded.pinned.as_deref(),
            Some(&["firefox.desktop".to_string()][..])
        );
        assert_eq!(decoded.services.get("tray"), Some(&ServiceMode::Off));
        assert!(decoded.auto_power_profile);
        assert_eq!(decoded.night_light_enabled, Some(true));
        assert_eq!(
            decoded.night_light_temperature,
            Some(NIGHT_LIGHT_DEFAULT_TEMPERATURE - 300)
        );
    }

    /// An empty pinned list is a real answer - "the user unpinned everything" -
    /// and must not fall back to the config's list.
    #[test]
    fn an_empty_pinned_list_still_overrides_the_config() {
        let state = State {
            pinned: Some(Vec::new()),
            ..State::default()
        };

        assert_eq!(state.pinned.as_deref(), Some(&[][..]));
    }
}
