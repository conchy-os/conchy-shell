//! Sysfs battery charge limit control (`7.1.1`) and AC/battery auto power profile policy (`7.1.3`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::upower::PowerProfile;

/// Battery charge control capability detected from `/sys/class/power_supply/BAT*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SysfsChargeLimit {
    pub supported: bool,
    pub battery_name: Option<String>,
    pub end_threshold: Option<u8>,
    pub start_threshold: Option<u8>,
    pub unsupported_reason: Option<String>,
}

/// Inspects `<root>/sys/class/power_supply/BAT*` for firmware charge threshold support.
pub fn detect_sysfs_charge_limit(root: &Path) -> SysfsChargeLimit {
    let dir = root.join("sys/class/power_supply");
    let Ok(entries) = fs::read_dir(&dir) else {
        return SysfsChargeLimit {
            supported: false,
            battery_name: None,
            end_threshold: None,
            start_threshold: None,
            unsupported_reason: Some(
                "No battery power_supply interface found in sysfs on this machine.".into(),
            ),
        };
    };

    let mut batteries: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("BAT"))
        })
        .collect();
    batteries.sort();

    let Some(bat) = batteries.first() else {
        return SysfsChargeLimit {
            supported: false,
            battery_name: None,
            end_threshold: None,
            start_threshold: None,
            unsupported_reason: Some("No battery detected on this machine.".into()),
        };
    };

    let bat_name = bat.file_name().and_then(|n| n.to_str()).map(str::to_string);
    let end_path = bat.join("charge_control_end_threshold");
    if !end_path.is_file() {
        return SysfsChargeLimit {
            supported: false,
            battery_name: bat_name,
            end_threshold: None,
            start_threshold: None,
            unsupported_reason: Some(
                "This laptop's firmware/kernel driver does not expose charge_control_end_threshold."
                    .into(),
            ),
        };
    }

    let end_threshold = fs::read_to_string(&end_path)
        .ok()
        .and_then(|s| s.trim().parse::<u8>().ok());
    let start_threshold = fs::read_to_string(bat.join("charge_control_start_threshold"))
        .ok()
        .and_then(|s| s.trim().parse::<u8>().ok());

    SysfsChargeLimit {
        supported: true,
        battery_name: bat_name,
        end_threshold,
        start_threshold,
        unsupported_reason: None,
    }
}

/// Formats the declarative `conchy-system` KDL snippet that persists battery charge limits across reboots.
pub fn format_charge_limit_kdl(end: u8, start: Option<u8>) -> Result<String, String> {
    if !(20..=100).contains(&end) {
        return Err(format!(
            "charge limit end threshold must be between 20 and 100 (got {end})"
        ));
    }
    if let Some(s) = start
        && s >= end
    {
        return Err(format!(
            "charge limit start threshold ({s}) must be less than end threshold ({end})"
        ));
    }
    Ok(match start {
        Some(s) => format!("charge-limit end={end} start={s}\n"),
        None => format!("charge-limit end={end}\n"),
    })
}

/// Automatic power profile switching policy when transitioning between AC and battery power.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoPowerProfilePolicy {
    pub enabled: bool,
    pub on_ac: String,
    pub on_battery: String,
}

impl Default for AutoPowerProfilePolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            on_ac: "performance".into(),
            on_battery: "power-saver".into(),
        }
    }
}

impl AutoPowerProfilePolicy {
    /// Returns the target `PowerProfile` for the given AC/battery state when auto-switching is enabled.
    pub fn desired_profile(&self, on_battery: bool) -> Option<PowerProfile> {
        if !self.enabled {
            return None;
        }
        let raw = if on_battery {
            self.on_battery.as_str()
        } else {
            self.on_ac.as_str()
        };
        match raw.trim().to_ascii_lowercase().as_str() {
            "performance" => Some(PowerProfile::Performance),
            "balanced" => Some(PowerProfile::Balanced),
            "power-saver" | "powersaver" => Some(PowerProfile::PowerSaver),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_and_unsupported_battery_charge_limits() {
        let tmp = tempfile::tempdir().unwrap();
        let bat = tmp.path().join("sys/class/power_supply/BAT0");
        fs::create_dir_all(&bat).unwrap();

        let unsupported = detect_sysfs_charge_limit(tmp.path());
        assert!(!unsupported.supported);
        assert!(unsupported.unsupported_reason.is_some());

        fs::write(bat.join("charge_control_end_threshold"), "80\n").unwrap();
        fs::write(bat.join("charge_control_start_threshold"), "75\n").unwrap();

        let supported = detect_sysfs_charge_limit(tmp.path());
        assert!(supported.supported);
        assert_eq!(supported.battery_name.as_deref(), Some("BAT0"));
        assert_eq!(supported.end_threshold, Some(80));
        assert_eq!(supported.start_threshold, Some(75));
        assert!(supported.unsupported_reason.is_none());
    }

    #[test]
    fn formats_charge_limit_kdl_and_validates_bounds() {
        assert_eq!(
            format_charge_limit_kdl(80, Some(75)).unwrap(),
            "charge-limit end=80 start=75\n"
        );
        assert_eq!(
            format_charge_limit_kdl(80, None).unwrap(),
            "charge-limit end=80\n"
        );
        assert!(format_charge_limit_kdl(10, None).is_err());
        assert!(format_charge_limit_kdl(80, Some(80)).is_err());
    }

    #[test]
    fn auto_power_profile_switches_on_ac_and_battery() {
        let mut policy = AutoPowerProfilePolicy::default();
        assert_eq!(policy.desired_profile(true), None);

        policy.enabled = true;
        assert_eq!(
            policy.desired_profile(false),
            Some(PowerProfile::Performance)
        );
        assert_eq!(policy.desired_profile(true), Some(PowerProfile::PowerSaver));
    }
}
