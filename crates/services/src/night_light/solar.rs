//! Pure-Rust solar schedule, color temperature curve, and gamma ramp math.
//!
//! Computes local sunrise and sunset from manually supplied geographic
//! coordinates using the NOAA solar position equations — no network or
//! geoclue service is required.

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};

/// Neutral daytime color temperature in Kelvin.
pub const NEUTRAL_TEMPERATURE: u32 = 6500;
/// Minimum allowed warm color temperature in Kelvin.
pub const MIN_TEMPERATURE: u32 = 1500;
/// Default warm night color temperature in Kelvin.
pub const DEFAULT_TEMPERATURE: u32 = 4000;
/// Smooth transition window centered on sunrise/sunset (in minutes).
pub const TWILIGHT_WINDOW_MINUTES: f64 = 30.0;

/// Scheduling mode for automatic warm light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NightLightSchedule {
    /// Manual toggle only.
    #[default]
    Off,
    /// Sunrise and sunset calculated locally from manual coordinates.
    Sun,
    /// Fixed daily start and end times (`start_time` .. `end_time`).
    Custom,
}

impl NightLightSchedule {
    pub const ALL: [Self; 3] = [Self::Off, Self::Sun, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Manual",
            Self::Sun => "Sunset to sunrise",
            Self::Custom => "Custom hours",
        }
    }
}

/// Persistent configuration for Night Light (`night_light` section in `shell.kdl`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NightLightConfig {
    /// Master toggle when `schedule == Off` (or initial preference).
    pub enabled: bool,
    /// Target warm color temperature in Kelvin (`1500..=6500`).
    pub temperature: u32,
    /// Automatic schedule mode (`off`, `sun`, or `custom`).
    pub schedule: NightLightSchedule,
    /// Manual latitude in decimal degrees (`-90.0..=90.0`, positive = North).
    pub latitude: Option<f64>,
    /// Manual longitude in decimal degrees (`-180.0..=180.0`, positive = East).
    pub longitude: Option<f64>,
    /// Start time in `HH:MM` for `custom` schedule.
    pub start_time: String,
    /// End time in `HH:MM` for `custom` schedule.
    pub end_time: String,
}

impl Default for NightLightConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            temperature: DEFAULT_TEMPERATURE,
            schedule: NightLightSchedule::Off,
            latitude: None,
            longitude: None,
            start_time: "21:00".to_string(),
            end_time: "07:00".to_string(),
        }
    }
}

impl NightLightConfig {
    /// Returns the configured warm temperature clamped to `MIN_TEMPERATURE..=NEUTRAL_TEMPERATURE`.
    pub fn clamped_temperature(&self) -> u32 {
        self.temperature.clamp(MIN_TEMPERATURE, NEUTRAL_TEMPERATURE)
    }

    /// Returns validated `(latitude, longitude)` if both are set and finite within range.
    pub fn coordinates(&self) -> Option<(f64, f64)> {
        let lat = self.latitude?;
        let lon = self.longitude?;
        if lat.is_finite()
            && lon.is_finite()
            && (-90.0..=90.0).contains(&lat)
            && (-180.0..=180.0).contains(&lon)
        {
            Some((lat, lon))
        } else {
            None
        }
    }
}

/// Solar day outcome for a given date and location.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SolarDay {
    /// Normal day with both sunrise and sunset (minutes from local midnight, `0.0..1440.0`).
    Normal { sunrise_min: f64, sunset_min: f64 },
    /// Polar summer: sun remains above the horizon all day.
    PolarDay,
    /// Polar winter: sun remains below the horizon all day.
    PolarNight,
}

/// Computes local sunrise and sunset minutes for `date` at `(lat_deg, lon_deg)`.
///
/// Uses the NOAA Solar Calculator algorithm with `90.833°` solar zenith
/// (including solar disk radius and atmospheric refraction).
pub fn solar_times(date: NaiveDate, lat_deg: f64, lon_deg: f64, utc_offset_secs: i32) -> SolarDay {
    let days_in_year = if date.leap_year() { 366.0 } else { 365.0 };
    let n = f64::from(date.ordinal());
    let gamma = (2.0 * std::f64::consts::PI / days_in_year) * (n - 1.0);

    // Equation of time (minutes) and solar declination (radians).
    let eqtime = 229.18
        * (0.000_075 + 0.001_868 * gamma.cos()
            - 0.032_077 * gamma.sin()
            - 0.014_615 * (2.0 * gamma).cos()
            - 0.040_849 * (2.0 * gamma).sin());

    let decl = 0.006_918 - 0.399_912 * gamma.cos() + 0.070_257 * gamma.sin()
        - 0.006_758 * (2.0 * gamma).cos()
        + 0.000_907 * (2.0 * gamma).sin()
        - 0.002_697 * (3.0 * gamma).cos()
        + 0.001_480 * (3.0 * gamma).sin();

    // Clamp latitude away from +/-90 deg singularity in tan(lat).
    let lat_rad = lat_deg.clamp(-89.99, 89.99).to_radians();
    let zenith_rad = 90.833_f64.to_radians();
    let cos_ha = zenith_rad.cos() / (lat_rad.cos() * decl.cos()) - lat_rad.tan() * decl.tan();

    if cos_ha > 1.0 {
        return SolarDay::PolarNight;
    }
    if cos_ha < -1.0 {
        return SolarDay::PolarDay;
    }

    let ha_deg = cos_ha.acos().to_degrees();
    let offset_min = f64::from(utc_offset_secs) / 60.0;

    let sunrise_min = (720.0 - 4.0 * (lon_deg + ha_deg) - eqtime + offset_min).rem_euclid(1440.0);
    let sunset_min = (720.0 - 4.0 * (lon_deg - ha_deg) - eqtime + offset_min).rem_euclid(1440.0);

    SolarDay::Normal {
        sunrise_min,
        sunset_min,
    }
}

/// Formats minutes since midnight (`0.0..1440.0`) as `HH:MM`.
pub fn format_minutes(mins: f64) -> String {
    let total = mins.round().rem_euclid(1440.0) as u32;
    format!("{:02}:{:02}", (total / 60) % 24, total % 60)
}

/// Parses an `HH:MM` wall-clock time string into minutes since midnight (`0..1440`).
pub fn parse_hhmm(s: &str) -> Option<f64> {
    let trimmed = s.trim();
    let t = NaiveTime::parse_from_str(trimmed, "%H:%M").ok()?;
    Some(f64::from(t.num_seconds_from_midnight_minutes()))
}

trait TimeMinutesExt {
    fn num_seconds_from_midnight_minutes(&self) -> u32;
}

impl TimeMinutesExt for NaiveTime {
    fn num_seconds_from_midnight_minutes(&self) -> u32 {
        use chrono::Timelike;
        self.hour() * 60 + self.minute()
    }
}

/// Result of evaluating the schedule at a given timestamp.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleEval {
    /// Whether the schedule considers it night-time (warm phase).
    pub auto_active: bool,
    /// Warmth transition blend (`0.0` = neutral daylight, `1.0` = full night warmth).
    pub auto_warmth: f64,
    /// Formatted sunrise time (`HH:MM`), when `schedule == Sun` and coordinates exist.
    pub sunrise: Option<String>,
    /// Formatted sunset time (`HH:MM`), when `schedule == Sun` and coordinates exist.
    pub sunset: Option<String>,
    /// `true` when `schedule == Sun` and valid coordinates are missing.
    pub missing_coordinates: bool,
}

/// Evaluates schedule warmth and next/daily sun times at local time `now`.
pub fn evaluate_schedule(now: DateTime<Local>, cfg: &NightLightConfig) -> ScheduleEval {
    use chrono::Timelike;

    let minute_of_day = f64::from(now.hour() * 60 + now.minute()) + f64::from(now.second()) / 60.0;

    match cfg.schedule {
        NightLightSchedule::Off => ScheduleEval {
            auto_active: false,
            auto_warmth: 0.0,
            sunrise: None,
            sunset: None,
            missing_coordinates: false,
        },
        NightLightSchedule::Sun => {
            let Some((lat, lon)) = cfg.coordinates() else {
                return ScheduleEval {
                    auto_active: false,
                    auto_warmth: 0.0,
                    sunrise: None,
                    sunset: None,
                    missing_coordinates: true,
                };
            };
            let offset_secs = now.offset().local_minus_utc();
            match solar_times(now.date_naive(), lat, lon, offset_secs) {
                SolarDay::PolarDay => ScheduleEval {
                    auto_active: false,
                    auto_warmth: 0.0,
                    sunrise: None,
                    sunset: None,
                    missing_coordinates: false,
                },
                SolarDay::PolarNight => ScheduleEval {
                    auto_active: true,
                    auto_warmth: 1.0,
                    sunrise: None,
                    sunset: None,
                    missing_coordinates: false,
                },
                SolarDay::Normal {
                    sunrise_min,
                    sunset_min,
                } => {
                    let warmth = night_window_warmth(
                        minute_of_day,
                        sunset_min,
                        sunrise_min,
                        TWILIGHT_WINDOW_MINUTES,
                    );
                    ScheduleEval {
                        auto_active: warmth > 0.0,
                        auto_warmth: warmth,
                        sunrise: Some(format_minutes(sunrise_min)),
                        sunset: Some(format_minutes(sunset_min)),
                        missing_coordinates: false,
                    }
                }
            }
        }
        NightLightSchedule::Custom => {
            let start = parse_hhmm(&cfg.start_time).unwrap_or(21.0 * 60.0);
            let end = parse_hhmm(&cfg.end_time).unwrap_or(7.0 * 60.0);
            let warmth = night_window_warmth(minute_of_day, start, end, TWILIGHT_WINDOW_MINUTES);
            ScheduleEval {
                auto_active: warmth > 0.0,
                auto_warmth: warmth,
                sunrise: Some(format_minutes(end)),
                sunset: Some(format_minutes(start)),
                missing_coordinates: false,
            }
        }
    }
}

/// Computes warmth factor `0.0..=1.0` inside a recurring `[start_min, end_min]` night window
/// with a smooth `window_mins` twilight transition centered at each boundary.
pub fn night_window_warmth(minute: f64, start_min: f64, end_min: f64, window_mins: f64) -> f64 {
    let half = (window_mins / 2.0).max(0.0);

    // Distance from `a` to `b` on a 1440-minute circle in `[-720, +720)`.
    let signed_delta = |t: f64, boundary: f64| -> f64 {
        let mut d = (t - boundary).rem_euclid(1440.0);
        if d >= 720.0 {
            d -= 1440.0;
        }
        d
    };

    if half > 0.0 {
        let d_start = signed_delta(minute, start_min);
        if (-half..=half).contains(&d_start) {
            return smoothstep((d_start + half) / (2.0 * half));
        }
        let d_end = signed_delta(minute, end_min);
        if (-half..=half).contains(&d_end) {
            return 1.0 - smoothstep((d_end + half) / (2.0 * half));
        }
    }

    // Outside transition bands: check whether `minute` falls inside `[start_min, end_min)`.
    if start_min <= end_min {
        if minute >= start_min && minute < end_min {
            1.0
        } else {
            0.0
        }
    } else if minute >= start_min || minute < end_min {
        1.0
    } else {
        0.0
    }
}

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Interpolates between `6500 K` and `target_kelvin` by `warmth` (`0.0..=1.0`).
pub fn effective_kelvin(target_kelvin: u32, warmth: f64) -> u32 {
    let target = f64::from(target_kelvin.clamp(MIN_TEMPERATURE, NEUTRAL_TEMPERATURE));
    let neutral = f64::from(NEUTRAL_TEMPERATURE);
    (neutral + (target - neutral) * warmth.clamp(0.0, 1.0)).round() as u32
}

/// Converts a correlated color temperature in Kelvin (`1500..=6500`) to normalized
/// linear-ish RGB channel gains (`[1.0, 1.0, 1.0]` at `6500 K`).
pub fn kelvin_to_rgb_gains(kelvin: u32) -> [f64; 3] {
    let k = kelvin.clamp(MIN_TEMPERATURE, NEUTRAL_TEMPERATURE);
    if k >= NEUTRAL_TEMPERATURE {
        return [1.0, 1.0, 1.0];
    }

    let raw = raw_kelvin_rgb(f64::from(k));
    let ref65 = raw_kelvin_rgb(f64::from(NEUTRAL_TEMPERATURE));
    [
        (raw[0] / ref65[0]).clamp(0.0, 1.0),
        (raw[1] / ref65[1]).clamp(0.0, 1.0),
        (raw[2] / ref65[2]).clamp(0.0, 1.0),
    ]
}

fn raw_kelvin_rgb(kelvin: f64) -> [f64; 3] {
    // Tanner Helland's blackbody RGB fit (valid 1000 K..40000 K).
    let temp = kelvin / 100.0;
    let r = if temp <= 66.0 {
        255.0
    } else {
        (329.698_727_446 * (temp - 60.0).powf(-0.133_204_759_2)).clamp(0.0, 255.0)
    };
    let g = if temp <= 66.0 {
        (99.470_802_586_1 * temp.ln() - 161.119_568_166_1).clamp(0.0, 255.0)
    } else {
        (288.122_169_528_3 * (temp - 60.0).powf(-0.075_514_849_2)).clamp(0.0, 255.0)
    };
    let b = if temp >= 66.0 {
        255.0
    } else if temp <= 19.0 {
        0.0
    } else {
        (138.517_731_223_1 * (temp - 10.0).ln() - 305.044_792_730_7).clamp(0.0, 255.0)
    };
    [r / 255.0, g / 255.0, b / 255.0]
}

/// Builds contiguous 16-bit R, G, B LUT ramps (`3 * size` entries) for `zwlr_gamma_control_v1::set_gamma`.
pub fn build_gamma_ramp(size: usize, gains: [f64; 3]) -> Vec<u16> {
    let mut ramp = Vec::with_capacity(size.saturating_mul(3));
    if size == 0 {
        return ramp;
    }
    let denom = (size.saturating_sub(1)).max(1) as f64;
    for &gain in &gains {
        let gain = gain.clamp(0.0, 1.0);
        for i in 0..size {
            let norm = if size == 1 { 1.0 } else { i as f64 / denom };
            let val = (norm * gain * 65535.0).round().clamp(0.0, 65535.0) as u16;
            ramp.push(val);
        }
    }
    ramp
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn solar_times_equinox_matches_expected_sunrise_and_sunset() {
        // March 20 at equator (0, 0), UTC+0 -> ~06:07 sunrise, ~18:14 sunset.
        let d = NaiveDate::from_ymd_opt(2026, 3, 20).unwrap();
        let SolarDay::Normal {
            sunrise_min,
            sunset_min,
        } = solar_times(d, 0.0, 0.0, 0)
        else {
            panic!("equator equinox must have sunrise and sunset");
        };
        assert!((sunrise_min - 367.0).abs() < 15.0, "sunrise={sunrise_min}");
        assert!((sunset_min - 1094.0).abs() < 15.0, "sunset={sunset_min}");
    }

    #[test]
    fn solar_times_handles_polar_day_and_night() {
        let summer = NaiveDate::from_ymd_opt(2026, 6, 21).unwrap();
        assert_eq!(solar_times(summer, 80.0, 0.0, 0), SolarDay::PolarDay);

        let winter = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        assert_eq!(solar_times(winter, 80.0, 0.0, 0), SolarDay::PolarNight);
    }

    #[test]
    fn evening_warms_and_morning_returns_on_sun_schedule() {
        // Moscow (55.7558 N, 37.6173 E), UTC+3 on equinox.
        let cfg = NightLightConfig {
            enabled: false,
            temperature: 3800,
            schedule: NightLightSchedule::Sun,
            latitude: Some(55.7558),
            longitude: Some(37.6173),
            ..NightLightConfig::default()
        };
        let tz = chrono::FixedOffset::east_opt(3 * 3600).unwrap();

        let noon = tz
            .with_ymd_and_hms(2026, 3, 20, 13, 0, 0)
            .unwrap()
            .with_timezone(&Local);
        let evening = tz
            .with_ymd_and_hms(2026, 3, 20, 23, 0, 0)
            .unwrap()
            .with_timezone(&Local);
        let morning = tz
            .with_ymd_and_hms(2026, 3, 21, 9, 30, 0)
            .unwrap()
            .with_timezone(&Local);

        // Evaluate using Local offset consistent with `now` via solar_times directly
        // as well as evaluate_schedule for Local time.
        let noon_eval = evaluate_schedule(noon, &cfg);
        let evening_eval = evaluate_schedule(evening, &cfg);
        let morning_eval = evaluate_schedule(morning, &cfg);

        // Note: `with_timezone(&Local)` converts the instant to the host timezone,
        // while solar_times receives the host's offset. Check invariant directly:
        // solar_times with explicit UTC+3 at 13:00 vs 23:00 vs 09:30.
        let SolarDay::Normal {
            sunrise_min,
            sunset_min,
        } = solar_times(
            NaiveDate::from_ymd_opt(2026, 3, 20).unwrap(),
            55.7558,
            37.6173,
            3 * 3600,
        )
        else {
            panic!("expected normal day");
        };
        assert_eq!(
            night_window_warmth(
                13.0 * 60.0,
                sunset_min,
                sunrise_min,
                TWILIGHT_WINDOW_MINUTES
            ),
            0.0
        );
        assert_eq!(
            night_window_warmth(
                23.0 * 60.0,
                sunset_min,
                sunrise_min,
                TWILIGHT_WINDOW_MINUTES
            ),
            1.0
        );
        assert_eq!(
            night_window_warmth(9.5 * 60.0, sunset_min, sunrise_min, TWILIGHT_WINDOW_MINUTES),
            0.0
        );
        assert!(noon_eval.sunrise.is_some());
        assert!(evening_eval.sunset.is_some());
        assert!(!morning_eval.missing_coordinates);
    }

    #[test]
    fn kelvin_gains_and_gamma_ramp_are_monotonic() {
        assert_eq!(kelvin_to_rgb_gains(6500), [1.0, 1.0, 1.0]);
        let warm = kelvin_to_rgb_gains(3500);
        assert_eq!(warm[0], 1.0);
        assert!(warm[1] < 1.0 && warm[1] > warm[2]);
        assert!(warm[2] < 0.7);

        let ramp = build_gamma_ramp(256, warm);
        assert_eq!(ramp.len(), 256 * 3);
        assert_eq!(ramp[0], 0);
        assert_eq!(ramp[255], 65535);
        assert!(ramp[256 + 255] < 65535);
        assert!(ramp[512 + 255] < ramp[256 + 255]);
    }
}
