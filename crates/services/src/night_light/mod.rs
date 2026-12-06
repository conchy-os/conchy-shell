//! Night Light service: warm screen color temperature via `zwlr_gamma_control_manager_v1`
//! with local sunrise/sunset scheduling from manual coordinates.

pub mod gamma;
pub mod solar;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Local};
use futures_signals::signal::{Mutable, MutableSignalCloned};
use tracing::{info, warn};

use crate::jobs::JobQueue;
use crate::lifecycle::{Lifecycle, ManagedService, RunToken};
use gamma::GammaHandle;
pub use solar::{
    DEFAULT_TEMPERATURE, MIN_TEMPERATURE, NEUTRAL_TEMPERATURE, NightLightConfig,
    NightLightSchedule, ScheduleEval, effective_kelvin, evaluate_schedule, kelvin_to_rgb_gains,
};

/// Current reactive Night Light snapshot observed by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NightLightData {
    /// Whether the Wayland compositor exposes `zwlr_gamma_control_manager_v1`.
    pub available: bool,
    /// Whether warm tint is currently active.
    pub active: bool,
    /// Currently applied color temperature in Kelvin (`6500` when inactive).
    pub effective_temperature: u32,
    /// Target warm temperature in Kelvin (`1500..=6500`).
    pub target_temperature: u32,
    /// Active scheduling mode.
    pub schedule: NightLightSchedule,
    /// Temporary override applied when the user toggles Night Light during a schedule.
    pub manual_override: Option<bool>,
    /// Next/today formatted sunrise (`HH:MM`) if available.
    pub sunrise: Option<String>,
    /// Next/today formatted sunset (`HH:MM`) if available.
    pub sunset: Option<String>,
    /// `true` when `schedule == Sun` but coordinates are not configured.
    pub missing_coordinates: bool,
}

impl Default for NightLightData {
    fn default() -> Self {
        Self {
            available: false,
            active: false,
            effective_temperature: NEUTRAL_TEMPERATURE,
            target_temperature: DEFAULT_TEMPERATURE,
            schedule: NightLightSchedule::Off,
            manual_override: None,
            sunrise: None,
            sunset: None,
            missing_coordinates: false,
        }
    }
}

/// Commands accepted by [`NightLightSubscriber`].
#[derive(Debug, Clone)]
pub enum NightLightCommand {
    /// Toggle Night Light on/off (direct toggle when manual, phase override when scheduled).
    Toggle,
    /// Explicitly enable or disable Night Light.
    SetEnabled(bool),
    /// Change the target warm temperature in Kelvin (`1500..=6500`).
    SetTemperature(u32),
    /// Apply an updated configuration (`shell.kdl` + `state.kdl`).
    UpdateConfig(NightLightConfig),
}

#[derive(Debug, Clone, Default)]
struct ControllerState {
    config: NightLightConfig,
    manual_override: Option<bool>,
    last_auto_active: Option<bool>,
}

/// Evaluates the effective Night Light output state for `now`, clearing any temporary
/// schedule override when the schedule crosses a sunrise/sunset boundary.
fn step_controller(
    ctrl: &mut ControllerState,
    now: DateTime<Local>,
    available: bool,
) -> (NightLightData, [f64; 3]) {
    let eval = evaluate_schedule(now, &ctrl.config);

    // Clear temporary manual override as soon as the schedule crosses dusk/dawn.
    if ctrl.config.schedule != NightLightSchedule::Off {
        if let Some(prev) = ctrl.last_auto_active
            && prev != eval.auto_active
        {
            ctrl.manual_override = None;
        }
        ctrl.last_auto_active = Some(eval.auto_active);
    } else {
        ctrl.manual_override = None;
        ctrl.last_auto_active = None;
    }

    let target_temp = ctrl.config.clamped_temperature();
    let (active, warmth) = match ctrl.config.schedule {
        NightLightSchedule::Off => (
            ctrl.config.enabled,
            if ctrl.config.enabled { 1.0 } else { 0.0 },
        ),
        NightLightSchedule::Sun | NightLightSchedule::Custom => match ctrl.manual_override {
            Some(true) => (true, 1.0),
            Some(false) => (false, 0.0),
            None => (eval.auto_active, eval.auto_warmth),
        },
    };

    let eff_temp = if active {
        effective_kelvin(target_temp, warmth)
    } else {
        NEUTRAL_TEMPERATURE
    };
    let gains = kelvin_to_rgb_gains(eff_temp);

    let data = NightLightData {
        available,
        active: active && eff_temp < NEUTRAL_TEMPERATURE,
        effective_temperature: eff_temp,
        target_temperature: target_temp,
        schedule: ctrl.config.schedule,
        manual_override: ctrl.manual_override,
        sunrise: eval.sunrise,
        sunset: eval.sunset,
        missing_coordinates: eval.missing_coordinates,
    };

    (data, gains)
}

/// Reactive Night Light subscriber managed by [`Lifecycle`].
#[derive(Clone)]
pub struct NightLightSubscriber {
    data: Mutable<NightLightData>,
    lifecycle: Lifecycle,
    jobs: JobQueue<NightLightCommand>,
    ctrl: Arc<Mutex<ControllerState>>,
}

impl Default for NightLightSubscriber {
    fn default() -> Self {
        Self {
            data: Mutable::default(),
            lifecycle: Lifecycle::default(),
            jobs: JobQueue::new("NightLight").coalesce(|older, newer| {
                matches!(older, NightLightCommand::SetTemperature(_))
                    && matches!(newer, NightLightCommand::SetTemperature(_))
            }),
            ctrl: Arc::new(Mutex::new(ControllerState::default())),
        }
    }
}

impl NightLightSubscriber {
    /// Creates an inert Night Light subscriber (connects to Wayland on [`ManagedService::start`]).
    pub fn new() -> Self {
        Self::default()
    }

    /// Subscribes to reactive [`NightLightData`] updates.
    pub fn subscribe(&self) -> MutableSignalCloned<NightLightData> {
        self.data.signal_cloned()
    }

    /// Returns the latest [`NightLightData`] snapshot.
    pub fn get(&self) -> NightLightData {
        self.data.get_cloned()
    }

    /// Dispatches a command to the Night Light worker.
    pub fn dispatch(&self, command: NightLightCommand) {
        if let Ok(mut ctrl) = self.ctrl.lock() {
            apply_command_to_state(&mut ctrl, &command, Local::now());
            let available = self.data.lock_ref().available;
            let (snapshot, _) = step_controller(&mut ctrl, Local::now(), available);
            self.data.set_neq(snapshot);
        }
        self.jobs.send(command);
    }
}

fn apply_command_to_state(
    ctrl: &mut ControllerState,
    command: &NightLightCommand,
    now: DateTime<Local>,
) {
    match command {
        NightLightCommand::Toggle => match ctrl.config.schedule {
            NightLightSchedule::Off => ctrl.config.enabled = !ctrl.config.enabled,
            NightLightSchedule::Sun | NightLightSchedule::Custom => {
                let current_active = match ctrl.manual_override {
                    Some(v) => v,
                    None => evaluate_schedule(now, &ctrl.config).auto_active,
                };
                let next = !current_active;
                let eval = evaluate_schedule(now, &ctrl.config);
                ctrl.manual_override = if next == eval.auto_active {
                    None
                } else {
                    Some(next)
                };
            }
        },
        NightLightCommand::SetEnabled(enabled) => match ctrl.config.schedule {
            NightLightSchedule::Off => ctrl.config.enabled = *enabled,
            NightLightSchedule::Sun | NightLightSchedule::Custom => {
                let eval = evaluate_schedule(now, &ctrl.config);
                ctrl.manual_override = if *enabled == eval.auto_active {
                    None
                } else {
                    Some(*enabled)
                };
            }
        },
        NightLightCommand::SetTemperature(kelvin) => {
            ctrl.config.temperature = (*kelvin).clamp(MIN_TEMPERATURE, NEUTRAL_TEMPERATURE);
        }
        NightLightCommand::UpdateConfig(cfg) => {
            let schedule_changed = ctrl.config.schedule != cfg.schedule;
            ctrl.config = cfg.clone();
            if schedule_changed {
                ctrl.manual_override = None;
                ctrl.last_auto_active = None;
            }
        }
    }
}

impl ManagedService for NightLightSubscriber {
    fn name(&self) -> &'static str {
        "Night light"
    }

    fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    fn memory_bytes(&self) -> usize {
        size_of::<NightLightData>() + size_of::<ControllerState>()
    }

    fn start(&self) {
        let token = self.lifecycle.begin();
        let ctrl = Arc::clone(&self.ctrl);
        let data = self.data.clone();
        let jobs = self.jobs.clone();
        let lifecycle = self.lifecycle.clone();

        token.supervise(self.name(), move |token| {
            run(
                ctrl.clone(),
                data.clone(),
                jobs.clone(),
                lifecycle.clone(),
                token,
            )
        });
    }
}

async fn run(
    ctrl: Arc<Mutex<ControllerState>>,
    data: Mutable<NightLightData>,
    jobs: JobQueue<NightLightCommand>,
    lifecycle: Lifecycle,
    token: RunToken,
) -> Result<()> {
    let gamma = match tokio::task::spawn_blocking(GammaHandle::connect).await? {
        Ok(handle) => {
            info!("Night light connected to zwlr_gamma_control_manager_v1");
            Some(Arc::new(handle))
        }
        Err(err) => {
            warn!("Night light unavailable: {err:#}");
            None
        }
    };

    let available = gamma.is_some();
    if available {
        token.active();
    } else {
        lifecycle.set_unavailable();
    }

    let sync_now = |ctrl: &Arc<Mutex<ControllerState>>,
                    data: &Mutable<NightLightData>,
                    gamma: &Option<Arc<GammaHandle>>| {
        let (snapshot, gains) = {
            let mut guard = ctrl.lock().expect("night light state poisoned");
            step_controller(&mut guard, Local::now(), available)
        };
        data.set_neq(snapshot);
        if let Some(handle) = gamma
            && let Err(err) = handle.set_gains(gains)
        {
            warn!("Night light gamma apply failed: {err:#}");
        }
    };

    sync_now(&ctrl, &data, &gamma);

    // Process commands immediately while ticking every 30s for sunrise/sunset transitions.
    let ctrl_jobs = Arc::clone(&ctrl);
    let data_jobs = data.clone();
    let gamma_jobs = gamma.clone();
    jobs.run(token.clone(), move |_cmd| {
        let ctrl_jobs = Arc::clone(&ctrl_jobs);
        let data_jobs = data_jobs.clone();
        let gamma_jobs = gamma_jobs.clone();
        async move {
            let (snapshot, gains) = {
                let mut guard = ctrl_jobs.lock().expect("night light state poisoned");
                step_controller(&mut guard, Local::now(), available)
            };
            data_jobs.set_neq(snapshot);
            if let Some(handle) = &gamma_jobs {
                handle.set_gains(gains)?;
            }
            Ok(())
        }
    });

    let mut ticker = tokio::time::interval(Duration::from_secs(30));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = token.cancelled() => {
                drop(gamma);
                return Ok(());
            }
            _ = ticker.tick() => {
                sync_now(&ctrl, &data, &gamma);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn schedule_override_resets_when_schedule_crosses_boundary() {
        let mut ctrl = ControllerState {
            config: NightLightConfig {
                enabled: false,
                temperature: 3600,
                schedule: NightLightSchedule::Custom,
                start_time: "21:00".into(),
                end_time: "07:00".into(),
                ..NightLightConfig::default()
            },
            ..ControllerState::default()
        };

        let day = Local.with_ymd_and_hms(2026, 3, 20, 14, 0, 0).unwrap();
        let night = Local.with_ymd_and_hms(2026, 3, 20, 23, 0, 0).unwrap();
        let next_day = Local.with_ymd_and_hms(2026, 3, 21, 9, 0, 0).unwrap();

        // Daytime: off. User forces it on until sunset.
        let (st, _) = step_controller(&mut ctrl, day, true);
        assert!(!st.active);
        apply_command_to_state(&mut ctrl, &NightLightCommand::Toggle, day);
        let (st, _) = step_controller(&mut ctrl, day, true);
        assert!(st.active);
        assert_eq!(st.manual_override, Some(true));

        // Night arrives: override resets, automatic warm light takes over.
        let (st, _) = step_controller(&mut ctrl, night, true);
        assert!(st.active);
        assert_eq!(st.manual_override, None);

        // User pauses it during the night.
        apply_command_to_state(&mut ctrl, &NightLightCommand::Toggle, night);
        let (st, _) = step_controller(&mut ctrl, night, true);
        assert!(!st.active);
        assert_eq!(st.manual_override, Some(false));

        // Morning arrives: override clears, returns to daylight neutral automatically.
        let (st, _) = step_controller(&mut ctrl, next_day, true);
        assert!(!st.active);
        assert_eq!(st.manual_override, None);
        assert_eq!(st.effective_temperature, NEUTRAL_TEMPERATURE);
    }
}
