//! UPower service for battery and power profile monitoring.
//!
//! This module provides an event-driven subscriber for monitoring battery status
//! and power profiles via D-Bus. It uses `futures_signals` for reactive state
//! management and supports both read and write operations.

pub mod dbus;

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use futures_signals::signal::Mutable;
use futures_util::StreamExt;
use futures_util::stream::select_all;
use tracing::{debug, info, warn};
use zbus::Connection;

use crate::lifecycle::{Lifecycle, ManagedService, RunToken};
pub use dbus::{BatteryLevel, BatteryState, BatteryTechnology, DeviceType, WarningLevel};
use dbus::{DeviceProxy, PowerProfilesProxy, UPowerService};

/// Power profile (performance/balanced/power-saver).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PowerProfile {
    #[default]
    Balanced,
    Performance,
    PowerSaver,
    Unknown,
}

impl From<&str> for PowerProfile {
    fn from(s: &str) -> Self {
        match s {
            "balanced" => PowerProfile::Balanced,
            "performance" => PowerProfile::Performance,
            "power-saver" => PowerProfile::PowerSaver,
            _ => PowerProfile::Unknown,
        }
    }
}

impl PowerProfile {
    /// Get the D-Bus string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            PowerProfile::Balanced => "balanced",
            PowerProfile::Performance => "performance",
            PowerProfile::PowerSaver => "power-saver",
            PowerProfile::Unknown => "unknown",
        }
    }

    /// Cycle to the next power profile.
    pub fn next(&self) -> Self {
        match self {
            PowerProfile::Balanced => PowerProfile::Performance,
            PowerProfile::Performance => PowerProfile::PowerSaver,
            PowerProfile::PowerSaver => PowerProfile::Balanced,
            PowerProfile::Unknown => PowerProfile::Balanced,
        }
    }

    /// Get a human-readable label.
    pub fn label(&self) -> &'static str {
        match self {
            PowerProfile::Balanced => "Balanced",
            PowerProfile::Performance => "Performance",
            PowerProfile::PowerSaver => "Power Saver",
            PowerProfile::Unknown => "Unknown",
        }
    }
}

/// Battery data from UPower (with sysfs fallback for fields omitted by firmware/DisplayDevice).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatteryData {
    /// Charge percentage (0-100).
    pub percentage: u8,
    /// Current charging/discharging state.
    pub state: BatteryState,
    /// Time remaining until empty (when discharging).
    pub time_to_empty: Option<Duration>,
    /// Time remaining until full (when charging).
    pub time_to_full: Option<Duration>,
    /// Battery health as capacity percentage.
    pub capacity: Option<f64>,
    /// Battery temperature in Celsius.
    pub temperature: Option<f64>,
    /// Energy rate in Watts (positive = discharging or charging magnitude).
    pub energy_rate: Option<f64>,
    /// Current stored energy in Wh.
    pub energy: Option<f64>,
    /// Last full charge capacity in Wh.
    pub energy_full: Option<f64>,
    /// Factory design capacity in Wh.
    pub energy_full_design: Option<f64>,
    /// Charge/discharge cycle count when reported.
    pub charge_cycles: Option<u32>,
    /// Current voltage in V.
    pub voltage: Option<f64>,
    /// Cell chemistry.
    pub technology: BatteryTechnology,
    /// Battery manufacturer name.
    pub vendor: Option<String>,
    /// Battery model name.
    pub model: Option<String>,
    /// Battery serial number.
    pub serial: Option<String>,
    /// Number of present physical system (`power_supply`) batteries backing this reading.
    pub system_battery_count: u8,
    /// Warning level from UPower.
    pub warning_level: WarningLevel,
    /// Coarse battery level.
    pub battery_level: BatteryLevel,
    /// Icon name suggested by UPower.
    pub icon_name: String,
}

impl BatteryData {
    /// Returns true only when backed by physical laptop/system `power_supply` battery device(s).
    pub fn is_laptop_battery(&self) -> bool {
        self.system_battery_count > 0
    }

    /// Battery health percentage (0..=100), preferring `energy_full / energy_full_design`.
    pub fn health_percent(&self) -> Option<f64> {
        if let (Some(full), Some(design)) = (self.energy_full, self.energy_full_design)
            && full > 0.0
            && design > 0.0
        {
            return Some(((full / design) * 100.0).clamp(0.0, 100.0));
        }
        self.capacity
            .filter(|&c| c > 0.0)
            .map(|c| c.clamp(0.0, 100.0))
    }

    /// Battery wear percentage (0..=100), derived from [`Self::health_percent`].
    pub fn wear_percent(&self) -> Option<f64> {
        self.health_percent().map(|h| (100.0 - h).clamp(0.0, 100.0))
    }

    /// Rounded `(health, wear)` percentages guaranteed to satisfy `health + wear == 100`.
    pub fn health_and_wear_pct(&self) -> Option<(u8, u8)> {
        let health = self.health_percent()?.round().clamp(0.0, 100.0) as u8;
        Some((health, 100u8.saturating_sub(health)))
    }

    /// Check if the battery is currently charging.
    pub fn is_charging(&self) -> bool {
        matches!(
            self.state,
            BatteryState::Charging | BatteryState::PendingCharge
        )
    }

    /// Check if the battery is fully charged.
    pub fn is_full(&self) -> bool {
        matches!(self.state, BatteryState::FullyCharged)
    }

    /// Check if the battery is in a critical state.
    pub fn is_critical(&self) -> bool {
        matches!(
            self.warning_level,
            WarningLevel::Critical | WarningLevel::Action
        )
    }

    /// Check if the battery is low.
    pub fn is_low(&self) -> bool {
        matches!(
            self.warning_level,
            WarningLevel::Low | WarningLevel::Critical | WarningLevel::Action
        )
    }

    /// Format time remaining as a human-readable string.
    pub fn time_remaining_str(&self) -> Option<String> {
        let duration = if self.is_charging() {
            self.time_to_full?
        } else {
            self.time_to_empty?
        };

        let total_mins = duration.as_secs() / 60;
        let hours = total_mins / 60;
        let mins = total_mins % 60;

        if hours > 0 {
            Some(format!("{}h {}m", hours, mins))
        } else {
            Some(format!("{}m", mins))
        }
    }
}

/// Battery charge limit, on hardware that supports one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChargeLimit {
    pub enabled: bool,
    /// Percentage charging stops at.
    pub end_threshold: Option<u8>,
}

/// Complete UPower service data.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UPowerData {
    /// Battery data (None if no battery present).
    pub battery: Option<BatteryData>,
    /// Current power profile.
    pub power_profile: PowerProfile,
    /// Whether power profiles daemon is available.
    pub power_profiles_available: bool,
    /// Whether running on battery power; `None` when UPower can't tell.
    /// Unlike the battery state, it doesn't flip when charging pauses.
    pub on_battery: Option<bool>,
    /// Whether the lid is closed (if applicable).
    pub lid_closed: Option<bool>,
    /// `None` when no battery supports a charge limit.
    pub charge_limit: Option<ChargeLimit>,
}

impl UPowerData {
    /// Initialize data from D-Bus.
    async fn init(conn: &Connection) -> Result<Self> {
        let upower = UPowerService::new(conn).await?;

        // Get display device (composite battery)
        let device = upower.get_display_device().await?;
        let device_proxy = DeviceProxy::builder(conn)
            .path(device.inner().path())?
            .build()
            .await?;

        // Enumerate physical system batteries first because UPower's DisplayDevice
        // omits health, design capacity, cycle count, voltage, temperature, and metadata.
        let system_batteries = system_battery_devices(conn).await;

        // Check if battery is present
        let battery = if device_proxy.is_present().await.unwrap_or(false) {
            Some(Self::fetch_battery_data(&device_proxy, &system_batteries).await)
        } else {
            None
        };

        // Get power profile if available
        let (power_profile, power_profiles_available) = match PowerProfilesProxy::new(conn).await {
            Ok(pp) => match pp.active_profile().await {
                Ok(name) => (PowerProfile::from(name.as_str()), true),
                Err(_) => (PowerProfile::default(), false),
            },
            Err(_) => (PowerProfile::default(), false),
        };

        // Get system power state
        let on_battery = upower.on_battery().await.ok();
        let lid_closed = if upower.lid_is_present().await.unwrap_or(false) {
            Some(upower.lid_is_closed().await.unwrap_or(false))
        } else {
            None
        };

        let mut charge_limit = None;
        for bat in &system_batteries {
            if bat.charge_threshold_supported().await.unwrap_or(false) {
                charge_limit = Self::fetch_charge_limit(bat).await;
                break;
            }
        }

        Ok(Self {
            battery,
            power_profile,
            power_profiles_available,
            on_battery,
            lid_closed,
            charge_limit,
        })
    }

    async fn fetch_charge_limit(device: &DeviceProxy<'_>) -> Option<ChargeLimit> {
        let enabled = device.charge_threshold_enabled().await.ok()?;
        let end_threshold = device
            .charge_end_threshold()
            .await
            .ok()
            .filter(|t| (1..=100).contains(t))
            .map(|t| t as u8);
        Some(ChargeLimit {
            enabled,
            end_threshold,
        })
    }

    /// Fetch battery data from the display device and physical system batteries.
    async fn fetch_battery_data(
        display: &DeviceProxy<'_>,
        system_batteries: &[DeviceProxy<'_>],
    ) -> BatteryData {
        let percentage = display.percentage().await.unwrap_or(0.0) as u8;
        let state = display.state().await.unwrap_or_default();

        let time_to_empty = display
            .time_to_empty()
            .await
            .ok()
            .filter(|&t| t > 0)
            .map(|t| Duration::from_secs(t as u64));

        let time_to_full = display
            .time_to_full()
            .await
            .ok()
            .filter(|&t| t > 0)
            .map(|t| Duration::from_secs(t as u64));

        let display_capacity = display.capacity().await.ok().filter(|&c| c > 0.0);
        let display_temperature = display.temperature().await.ok().filter(|&t| t > 0.0);
        let display_energy_rate = display.energy_rate().await.ok().filter(|&r| r > 0.0);
        let display_energy = display.energy().await.ok().filter(|&e| e > 0.0);
        let display_energy_full = display.energy_full().await.ok().filter(|&e| e > 0.0);
        let warning_level = display.warning_level().await.unwrap_or_default();
        let battery_level = display.battery_level().await.unwrap_or_default();
        let icon_name = display.icon_name().await.unwrap_or_default();

        let system_battery_count = system_batteries.len().min(u8::MAX as usize) as u8;

        let mut energy_sum = 0.0f64;
        let mut has_energy = false;
        let mut energy_full_sum = 0.0f64;
        let mut has_energy_full = false;
        let mut energy_full_design_sum = 0.0f64;
        let mut has_energy_full_design = false;
        let mut rate_sum = 0.0f64;
        let mut has_rate = false;
        let mut first_capacity: Option<f64> = None;
        let mut charge_cycles: Option<u32> = None;
        let mut voltage: Option<f64> = None;
        let mut temperature: Option<f64> = None;
        let mut technology = BatteryTechnology::Unknown;
        let mut vendor: Option<String> = None;
        let mut model: Option<String> = None;
        let mut serial: Option<String> = None;

        for bat in system_batteries {
            let sysfs = bat
                .native_path()
                .await
                .ok()
                .and_then(|name| sysfs_battery_path(&name))
                .map(|path| read_sysfs_battery(&path))
                .unwrap_or_default();

            let bat_energy = bat
                .energy()
                .await
                .ok()
                .filter(|&e| e > 0.0)
                .or(sysfs.energy);
            if let Some(e) = bat_energy {
                energy_sum += e;
                has_energy = true;
            }

            let bat_full = bat
                .energy_full()
                .await
                .ok()
                .filter(|&e| e > 0.0)
                .or(sysfs.energy_full);
            if let Some(e) = bat_full {
                energy_full_sum += e;
                has_energy_full = true;
            }

            let bat_design = bat
                .energy_full_design()
                .await
                .ok()
                .filter(|&e| e > 0.0)
                .or(sysfs.energy_full_design);
            if let Some(e) = bat_design {
                energy_full_design_sum += e;
                has_energy_full_design = true;
            }

            let bat_rate = bat
                .energy_rate()
                .await
                .ok()
                .filter(|&r| r > 0.0)
                .or(sysfs.energy_rate);
            if let Some(r) = bat_rate {
                rate_sum += r;
                has_rate = true;
            }

            if first_capacity.is_none() {
                first_capacity = bat
                    .capacity()
                    .await
                    .ok()
                    .filter(|&c| c > 0.0)
                    .map(|c| c.clamp(0.0, 100.0));
            }

            let bat_cycles = bat
                .charge_cycles()
                .await
                .ok()
                .and_then(|c| (c >= 0).then_some(c as u32))
                .or(sysfs.charge_cycles);
            if let Some(c) = bat_cycles {
                charge_cycles = Some(charge_cycles.map_or(c, |prev| prev.max(c)));
            }

            if voltage.is_none() {
                voltage = bat
                    .voltage()
                    .await
                    .ok()
                    .filter(|&v| v > 0.0)
                    .or(sysfs.voltage);
            }

            let bat_temp = bat
                .temperature()
                .await
                .ok()
                .filter(|&t| t > 0.0 && t < 150.0)
                .or(sysfs.temperature);
            if let Some(t) = bat_temp {
                temperature = Some(temperature.map_or(t, |prev| prev.max(t)));
            }

            if technology == BatteryTechnology::Unknown {
                let dbus_tech = bat
                    .technology()
                    .await
                    .ok()
                    .map(BatteryTechnology::from)
                    .unwrap_or_default();
                technology = if dbus_tech != BatteryTechnology::Unknown {
                    dbus_tech
                } else {
                    sysfs.technology
                };
            }

            if vendor.is_none() {
                vendor = clean_metadata(bat.vendor().await.ok().as_deref()).or(sysfs.vendor);
            }
            if model.is_none() {
                model = clean_metadata(bat.model().await.ok().as_deref()).or(sysfs.model);
            }
            if serial.is_none() {
                serial = clean_metadata(bat.serial().await.ok().as_deref()).or(sysfs.serial);
            }
        }

        let energy = has_energy.then_some(energy_sum).or(display_energy);
        let energy_full = has_energy_full
            .then_some(energy_full_sum)
            .or(display_energy_full);
        let energy_full_design = has_energy_full_design.then_some(energy_full_design_sum);
        let energy_rate = display_energy_rate.or_else(|| has_rate.then_some(rate_sum));
        let capacity = match (energy_full, energy_full_design) {
            (Some(full), Some(design)) if full > 0.0 && design > 0.0 => {
                Some(((full / design) * 100.0).clamp(0.0, 100.0))
            }
            _ => first_capacity.or_else(|| display_capacity.map(|c| c.clamp(0.0, 100.0))),
        };
        let temperature = temperature.or(display_temperature);

        BatteryData {
            percentage,
            state,
            time_to_empty,
            time_to_full,
            capacity,
            temperature,
            energy_rate,
            energy,
            energy_full,
            energy_full_design,
            charge_cycles,
            voltage,
            technology,
            vendor,
            model,
            serial,
            system_battery_count,
            warning_level,
            battery_level,
            icon_name,
        }
    }
}

/// Commands for controlling the UPower service.
#[derive(Debug, Clone)]
pub enum UPowerCommand {
    /// Set a specific power profile.
    SetPowerProfile(PowerProfile),
    /// Cycle to the next power profile.
    CyclePowerProfile,
    /// Turn the battery charge limit on or off.
    SetChargeLimit(bool),
    /// Refresh battery data.
    Refresh,
}

/// Fallback battery fields parsed directly from `/sys/class/power_supply/<BAT*>`.
#[derive(Debug, Clone, Default, PartialEq)]
struct SysfsBatteryInfo {
    energy: Option<f64>,
    energy_full: Option<f64>,
    energy_full_design: Option<f64>,
    energy_rate: Option<f64>,
    charge_cycles: Option<u32>,
    voltage: Option<f64>,
    temperature: Option<f64>,
    technology: BatteryTechnology,
    vendor: Option<String>,
    model: Option<String>,
    serial: Option<String>,
}

fn clean_metadata(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn sysfs_battery_path(native_path: &str) -> Option<std::path::PathBuf> {
    let name = native_path.trim();
    if name.is_empty() || name.contains('/') || name.contains("..") {
        return None;
    }
    Some(Path::new("/sys/class/power_supply").join(name))
}

fn read_sysfs_f64(dir: &Path, name: &str) -> Option<f64> {
    std::fs::read_to_string(dir.join(name))
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
}

fn read_sysfs_string(dir: &Path, name: &str) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join(name)).ok()?;
    clean_metadata(Some(&raw))
}

/// Read battery telemetry from a sysfs power supply directory (for example `BAT0`).
fn read_sysfs_battery(dir: &Path) -> SysfsBatteryInfo {
    let voltage_now_uv = read_sysfs_f64(dir, "voltage_now").filter(|&v| v > 0.0);
    let voltage_design_uv = read_sysfs_f64(dir, "voltage_min_design")
        .filter(|&v| v > 0.0)
        .or(voltage_now_uv);

    let energy_or_charge = |energy_file: &str, charge_file: &str| -> Option<f64> {
        read_sysfs_f64(dir, energy_file)
            .filter(|&e| e > 0.0)
            .map(|e| e / 1_000_000.0)
            .or_else(|| {
                let charge_uah = read_sysfs_f64(dir, charge_file).filter(|&c| c > 0.0)?;
                let volts_uv = voltage_design_uv?;
                Some((charge_uah * volts_uv) / 1_000_000_000_000.0)
            })
    };

    let energy = energy_or_charge("energy_now", "charge_now");
    let energy_full = energy_or_charge("energy_full", "charge_full");
    let energy_full_design = energy_or_charge("energy_full_design", "charge_full_design");

    let energy_rate = read_sysfs_f64(dir, "power_now")
        .filter(|&p| p > 0.0)
        .map(|p| p / 1_000_000.0)
        .or_else(|| {
            let current_ua = read_sysfs_f64(dir, "current_now")?.abs();
            if current_ua <= 0.0 {
                return None;
            }
            let volts_uv = voltage_now_uv?;
            Some((current_ua * volts_uv) / 1_000_000_000_000.0)
        });

    // Only accept strictly positive sysfs cycle counts so UPower's intentional -1
    // (used when ACPI reports a bogus 0) is not overridden.
    let charge_cycles = std::fs::read_to_string(dir.join("cycle_count"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .and_then(|c| (c > 0).then_some(c as u32));

    let voltage = voltage_now_uv.map(|v| v / 1_000_000.0);

    let temperature = read_sysfs_f64(dir, "temp")
        .map(|t| t / 10.0)
        .filter(|&t| t > 0.0 && t < 150.0);

    let technology = std::fs::read_to_string(dir.join("technology"))
        .ok()
        .map(|s| BatteryTechnology::from_sysfs(&s))
        .unwrap_or_default();

    let vendor = read_sysfs_string(dir, "manufacturer");
    let model = read_sysfs_string(dir, "model_name");
    let serial = read_sysfs_string(dir, "serial_number");

    SysfsBatteryInfo {
        energy,
        energy_full,
        energy_full_design,
        energy_rate,
        charge_cycles,
        voltage,
        temperature,
        technology,
        vendor,
        model,
        serial,
    }
}

/// Present physical system (`power_supply`) batteries, excluding peripherals and UPS units.
async fn system_battery_devices(conn: &Connection) -> Vec<DeviceProxy<'static>> {
    let Ok(upower) = UPowerService::new(conn).await else {
        return Vec::new();
    };
    let Ok(paths) = upower.enumerate_devices().await else {
        return Vec::new();
    };
    let mut devices = Vec::new();
    for path in paths {
        let Ok(builder) = DeviceProxy::builder(conn).path(path) else {
            continue;
        };
        let Ok(device) = builder.build().await else {
            continue;
        };
        let is_system_battery = device.device_type().await.ok() == Some(DeviceType::Battery)
            && device.power_supply().await.unwrap_or(false)
            && device.is_present().await.unwrap_or(false);
        if is_system_battery {
            devices.push(device);
        }
    }
    devices
}

/// The laptop battery that supports a charge limit, if any. The display
/// device is a composite and never does.
async fn charge_limit_device(conn: &Connection) -> Option<DeviceProxy<'static>> {
    for device in system_battery_devices(conn).await {
        // Errors on UPower without charge threshold support.
        if device.charge_threshold_supported().await.unwrap_or(false) {
            return Some(device);
        }
    }
    None
}

/// Event-driven UPower subscriber.
///
/// This subscriber monitors battery status and power profiles via D-Bus signals,
/// providing reactive state updates through `futures_signals`.
#[derive(Debug, Clone, Default)]
pub struct UPowerSubscriber {
    core: crate::ServiceCore<UPowerData, UPowerCommand>,
}

impl std::ops::Deref for UPowerSubscriber {
    type Target = crate::ServiceCore<UPowerData, UPowerCommand>;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl UPowerSubscriber {
    /// Create a new UPower subscriber. Monitoring starts with
    /// [`ManagedService::start`].
    pub fn new() -> Self {
        Self::default()
    }

    async fn execute(&self, command: UPowerCommand) -> Result<()> {
        match command {
            UPowerCommand::SetPowerProfile(profile) => {
                self.set_power_profile(profile).await?;
            }
            UPowerCommand::CyclePowerProfile => {
                // Ask the daemon rather than the cache: a second click queued
                // behind the first must not see the profile it is replacing.
                let conn = crate::bus::power().await?;
                let current = PowerProfilesProxy::new(&conn)
                    .await?
                    .active_profile()
                    .await?;
                self.set_power_profile(PowerProfile::from(current.as_str()).next())
                    .await?;
            }
            UPowerCommand::SetChargeLimit(enabled) => {
                let conn = crate::bus::power().await?;
                let device = charge_limit_device(&conn)
                    .await
                    .ok_or_else(|| anyhow::anyhow!("No battery supports a charge limit"))?;
                device.enable_charge_threshold(enabled).await?;
                debug!("Set charge limit: {}", enabled);
                // Some kernels apply it without a PropertiesChanged.
                if let Some(limit) = self.data.lock_mut().charge_limit.as_mut() {
                    limit.enabled = enabled;
                }
            }
            UPowerCommand::Refresh => {
                self.refresh().await?;
            }
        }
        Ok(())
    }

    /// Set the power profile.
    async fn set_power_profile(&self, profile: PowerProfile) -> Result<()> {
        let conn = crate::bus::power().await?;
        let pp = PowerProfilesProxy::new(&conn).await?;
        pp.set_active_profile(profile.as_str()).await?;
        debug!("Set power profile to: {:?}", profile);
        Ok(())
    }

    /// Refresh all data from D-Bus.
    async fn refresh(&self) -> Result<()> {
        let conn = crate::bus::power().await?;
        let new_data = UPowerData::init(&conn).await?;
        self.data.set_neq(new_data);
        debug!("Refreshed UPower data");
        Ok(())
    }

    /// Run the event monitoring loop.
    async fn run(&self) -> Result<()> {
        info!("UPower subscriber started");

        let conn = crate::bus::power().await?;
        let upower = UPowerService::new(&conn).await?;
        let device = upower.get_display_device().await?;
        let device_proxy = DeviceProxy::builder(&conn)
            .path(device.inner().path())?
            .build()
            .await?;

        // Create streams for battery property changes
        let data = self.data.clone();

        let percentage_stream = device_proxy
            .receive_percentage_changed()
            .await
            .then({
                let data = data.clone();
                move |change| {
                    let data = data.clone();
                    async move {
                        if let Ok(value) = change.get().await {
                            debug!("Battery percentage changed: {}%", value);
                            Self::update_battery_field(&data, |b| {
                                b.percentage = value as u8;
                            });
                        }
                    }
                }
            })
            .boxed();

        let state_stream = device_proxy
            .receive_state_changed()
            .await
            .then({
                let data = data.clone();
                move |change| {
                    let data = data.clone();
                    async move {
                        if let Ok(value) = change.get().await {
                            debug!("Battery state changed: {:?}", value);
                            Self::update_battery_field(&data, |b| {
                                b.state = value;
                            });
                        }
                    }
                }
            })
            .boxed();

        let time_to_empty_stream = device_proxy
            .receive_time_to_empty_changed()
            .await
            .then({
                let data = data.clone();
                move |change| {
                    let data = data.clone();
                    async move {
                        if let Ok(value) = change.get().await {
                            debug!("Time to empty changed: {}s", value);
                            Self::update_battery_field(&data, |b| {
                                b.time_to_empty = if value > 0 {
                                    Some(Duration::from_secs(value as u64))
                                } else {
                                    None
                                };
                            });
                        }
                    }
                }
            })
            .boxed();

        let time_to_full_stream = device_proxy
            .receive_time_to_full_changed()
            .await
            .then({
                let data = data.clone();
                move |change| {
                    let data = data.clone();
                    async move {
                        if let Ok(value) = change.get().await {
                            debug!("Time to full changed: {}s", value);
                            Self::update_battery_field(&data, |b| {
                                b.time_to_full = if value > 0 {
                                    Some(Duration::from_secs(value as u64))
                                } else {
                                    None
                                };
                            });
                        }
                    }
                }
            })
            .boxed();

        let warning_stream = device_proxy
            .receive_warning_level_changed()
            .await
            .then({
                let data = data.clone();
                move |change| {
                    let data = data.clone();
                    async move {
                        if let Ok(value) = change.get().await {
                            debug!("Warning level changed: {:?}", value);
                            Self::update_battery_field(&data, |b| {
                                b.warning_level = value;
                            });
                        }
                    }
                }
            })
            .boxed();

        let energy_rate_stream = device_proxy
            .receive_energy_rate_changed()
            .await
            .then({
                let data = data.clone();
                move |change| {
                    let data = data.clone();
                    async move {
                        if let Ok(value) = change.get().await {
                            Self::update_battery_field(&data, |b| {
                                b.energy_rate = (value > 0.0).then_some(value);
                            });
                        }
                    }
                }
            })
            .boxed();

        let energy_stream = device_proxy
            .receive_energy_changed()
            .await
            .then({
                let data = data.clone();
                move |change| {
                    let data = data.clone();
                    async move {
                        if let Ok(value) = change.get().await {
                            Self::update_battery_field(&data, |b| {
                                b.energy = (value > 0.0).then_some(value);
                            });
                        }
                    }
                }
            })
            .boxed();

        // Create stream for UPower on_battery changes
        let on_battery_stream = upower
            .receive_on_battery_changed()
            .await
            .then({
                let data = data.clone();
                move |change| {
                    let data = data.clone();
                    async move {
                        if let Ok(value) = change.get().await {
                            debug!("On battery changed: {}", value);
                            data.lock_mut().on_battery = Some(value);
                        }
                    }
                }
            })
            .boxed();

        // Create stream for power profile changes (if available)
        let profile_stream = match PowerProfilesProxy::new(&conn).await {
            Ok(pp) => pp
                .receive_active_profile_changed()
                .await
                .then({
                    let data = data.clone();
                    move |change| {
                        let data = data.clone();
                        async move {
                            if let Ok(value) = change.get().await {
                                let profile = PowerProfile::from(value.as_str());
                                debug!("Power profile changed: {:?}", profile);
                                data.lock_mut().power_profile = profile;
                            }
                        }
                    }
                })
                .boxed(),
            Err(e) => {
                warn!("PowerProfiles not available: {}", e);
                // Return a stream that never yields
                futures_util::stream::pending().boxed()
            }
        };

        let charge_limit_stream = match charge_limit_device(&conn).await {
            Some(device) => device
                .receive_charge_threshold_enabled_changed()
                .await
                .then({
                    let data = data.clone();
                    move |change| {
                        let data = data.clone();
                        async move {
                            if let Ok(value) = change.get().await {
                                debug!("Charge limit changed: {}", value);
                                if let Some(limit) = data.lock_mut().charge_limit.as_mut() {
                                    limit.enabled = value;
                                }
                            }
                        }
                    }
                })
                .boxed(),
            None => futures_util::stream::pending().boxed(),
        };

        // Combine all streams
        let mut events = select_all(vec![
            percentage_stream,
            state_stream,
            time_to_empty_stream,
            time_to_full_stream,
            warning_stream,
            energy_rate_stream,
            energy_stream,
            on_battery_stream,
            profile_stream,
            charge_limit_stream,
        ]);

        // Process events; the handlers write as they go.
        while events.next().await.is_some() {}

        anyhow::bail!("UPower event streams ended")
    }

    /// Bring the subscriber up: fetch a snapshot, then monitor.
    async fn run_from_scratch(&self, token: RunToken) -> Result<()> {
        let conn = crate::bus::power().await?;
        self.data.set_neq(UPowerData::init(&conn).await?);
        token.active();
        // Reconcile missed signals (including suspend/resume) without
        // tearing down the live subscription or polling on every frame.
        let reconcile = async {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                if let Err(e) = self.refresh().await {
                    warn!("UPower reconciliation failed: {e}");
                }
            }
        };
        tokio::select! {
            result = self.run() => result,
            () = reconcile => unreachable!(),
        }
    }

    /// Helper to update a single battery field.
    fn update_battery_field<F>(data: &Mutable<UPowerData>, updater: F)
    where
        F: FnOnce(&mut BatteryData),
    {
        let mut guard = data.lock_mut();
        if let Some(ref mut battery) = guard.battery {
            updater(battery);
        }
        // If battery is None, we ignore the update - a full refresh would be needed
    }
}

impl ManagedService for UPowerSubscriber {
    fn name(&self) -> &'static str {
        "UPower"
    }

    fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    fn memory_bytes(&self) -> usize {
        size_of::<UPowerData>()
    }

    fn start(&self) {
        let token = self.lifecycle.begin();

        let subscriber = self.clone();
        self.jobs.run(token.clone(), move |command| {
            let subscriber = subscriber.clone();
            async move { subscriber.execute(command).await }
        });

        let subscriber = self.clone();
        token.supervise(self.name(), move |token| {
            let subscriber = subscriber.clone();
            async move { subscriber.run_from_scratch(token).await }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn health_and_wear_clamps_above_design_capacity() {
        let bat = BatteryData {
            energy_full: Some(69.042),
            energy_full_design: Some(68.224),
            ..Default::default()
        };
        assert_eq!(bat.health_percent(), Some(100.0));
        assert_eq!(bat.wear_percent(), Some(0.0));
        assert_eq!(bat.health_and_wear_pct(), Some((100, 0)));
    }

    #[test]
    fn health_and_wear_calculates_degraded_battery() {
        let bat = BatteryData {
            energy_full: Some(41.0),
            energy_full_design: Some(50.0),
            ..Default::default()
        };
        let health = bat.health_percent().unwrap();
        let wear = bat.wear_percent().unwrap();
        assert!((health - 82.0).abs() < 1e-6);
        assert!((wear - 18.0).abs() < 1e-6);
        assert_eq!(bat.health_and_wear_pct(), Some((82, 18)));
    }

    #[test]
    fn health_falls_back_to_capacity_when_wh_missing() {
        let bat = BatteryData {
            capacity: Some(87.4),
            ..Default::default()
        };
        assert_eq!(bat.health_percent(), Some(87.4));
        assert_eq!(bat.health_and_wear_pct(), Some((87, 13)));
    }

    #[test]
    fn is_laptop_battery_distinguishes_laptop_from_ups_or_desktop() {
        let desktop_or_ups = BatteryData {
            percentage: 100,
            system_battery_count: 0,
            ..Default::default()
        };
        assert!(!desktop_or_ups.is_laptop_battery());

        let laptop = BatteryData {
            percentage: 78,
            system_battery_count: 1,
            ..Default::default()
        };
        assert!(laptop.is_laptop_battery());
    }

    #[test]
    fn read_sysfs_battery_reads_energy_and_charge_based_layouts() {
        let energy_dir = tempfile::tempdir().unwrap();
        fs::write(energy_dir.path().join("energy_now"), "53558000\n").unwrap();
        fs::write(energy_dir.path().join("energy_full"), "69042000\n").unwrap();
        fs::write(energy_dir.path().join("energy_full_design"), "68224000\n").unwrap();
        fs::write(energy_dir.path().join("power_now"), "12500000\n").unwrap();
        fs::write(energy_dir.path().join("voltage_now"), "16846000\n").unwrap();
        fs::write(energy_dir.path().join("cycle_count"), "-1\n").unwrap();
        fs::write(energy_dir.path().join("temp"), "315\n").unwrap();
        fs::write(energy_dir.path().join("technology"), "Li-ion\n").unwrap();
        fs::write(energy_dir.path().join("manufacturer"), "COSMX\n").unwrap();
        fs::write(energy_dir.path().join("model_name"), "BX70\n").unwrap();
        fs::write(energy_dir.path().join("serial_number"), "SN123\n").unwrap();

        let info = read_sysfs_battery(energy_dir.path());
        assert_eq!(info.energy, Some(53.558));
        assert_eq!(info.energy_full, Some(69.042));
        assert_eq!(info.energy_full_design, Some(68.224));
        assert_eq!(info.energy_rate, Some(12.5));
        assert_eq!(info.voltage, Some(16.846));
        assert_eq!(info.charge_cycles, None);
        assert_eq!(info.temperature, Some(31.5));
        assert_eq!(info.technology, BatteryTechnology::LithiumIon);
        assert_eq!(info.vendor.as_deref(), Some("COSMX"));
        assert_eq!(info.model.as_deref(), Some("BX70"));
        assert_eq!(info.serial.as_deref(), Some("SN123"));

        let charge_dir = tempfile::tempdir().unwrap();
        fs::write(charge_dir.path().join("voltage_min_design"), "10000000\n").unwrap();
        fs::write(charge_dir.path().join("voltage_now"), "11000000\n").unwrap();
        fs::write(charge_dir.path().join("charge_now"), "2000000\n").unwrap();
        fs::write(charge_dir.path().join("charge_full"), "4000000\n").unwrap();
        fs::write(charge_dir.path().join("charge_full_design"), "5000000\n").unwrap();
        fs::write(charge_dir.path().join("current_now"), "-1000000\n").unwrap();
        fs::write(charge_dir.path().join("cycle_count"), "142\n").unwrap();
        fs::write(charge_dir.path().join("manufacturer"), "Unknown\n").unwrap();

        let charge_info = read_sysfs_battery(charge_dir.path());
        assert_eq!(charge_info.energy, Some(20.0));
        assert_eq!(charge_info.energy_full, Some(40.0));
        assert_eq!(charge_info.energy_full_design, Some(50.0));
        assert_eq!(charge_info.energy_rate, Some(11.0));
        assert_eq!(charge_info.voltage, Some(11.0));
        assert_eq!(charge_info.charge_cycles, Some(142));
        assert_eq!(charge_info.vendor, None);
    }

    #[test]
    fn battery_technology_parses_dbus_and_sysfs_values() {
        assert_eq!(BatteryTechnology::from(1), BatteryTechnology::LithiumIon);
        assert_eq!(
            BatteryTechnology::from(2),
            BatteryTechnology::LithiumPolymer
        );
        assert_eq!(
            BatteryTechnology::from(3),
            BatteryTechnology::LithiumIronPhosphate
        );
        assert_eq!(BatteryTechnology::from(99), BatteryTechnology::Unknown);

        assert_eq!(
            BatteryTechnology::from_sysfs("li-polymer"),
            BatteryTechnology::LithiumPolymer
        );
        assert_eq!(
            BatteryTechnology::from_sysfs("LiFePO4"),
            BatteryTechnology::LithiumIronPhosphate
        );
        assert_eq!(
            BatteryTechnology::from_sysfs("NiMH"),
            BatteryTechnology::NickelMetalHydride
        );
        assert_eq!(BatteryTechnology::LithiumIon.label(), Some("Li-ion"));
        assert_eq!(BatteryTechnology::Unknown.label(), None);
    }
}
