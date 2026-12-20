//! System information service for monitoring CPU, memory, disk, and network.
//!
//! This module provides a reactive subscriber for monitoring system resources
//! using the sysinfo crate.

use std::time::{Duration, Instant};

use futures_signals::signal::{Mutable, MutableSignalCloned};
use sysinfo::{Components, Disks, Networks, System};
use tracing::debug;

use crate::lifecycle::{Lifecycle, ManagedService, RunToken};

fn busy_percent(previous: u64, current: u64, elapsed: u64) -> Option<u32> {
    let idle = current.checked_sub(previous)?;
    if elapsed == 0 || idle > elapsed + 50 {
        return None;
    }
    Some(100 - (idle.min(elapsed) * 100 / elapsed) as u32)
}

fn gpu_meter() -> impl FnMut() -> Option<u32> {
    let source = (0..16).find_map(|card| {
        let root = std::path::PathBuf::from(format!("/sys/class/drm/card{card}/device"));
        [
            "gpu_busy_percent",
            "tile0/gt0/gtidle/idle_residency_ms",
            "gt/gt0/rc6_residency_ms",
        ]
        .into_iter()
        .map(|name| root.join(name))
        .find(|path| path.is_file())
    });
    let mut previous: Option<(Instant, u64)> = None;
    move || {
        let path = source.as_ref()?;
        let value = std::fs::read_to_string(path)
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;
        if path.ends_with("gpu_busy_percent") {
            return Some(value.min(100) as u32);
        }
        let now = Instant::now();
        let (then, idle) = previous.replace((now, value))?;
        busy_percent(idle, value, now.duration_since(then).as_millis() as u64)
    }
}

#[test]
fn gpu_residency_handles_idle_load_and_counter_resets() {
    assert_eq!(busy_percent(100, 1100, 1000), Some(0));
    assert_eq!(busy_percent(100, 350, 1000), Some(75));
    assert_eq!(busy_percent(100, 20, 1000), None);
}

/// Network speed and IP data.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetworkInfo {
    /// Local IP address.
    pub ip: Option<String>,
    /// Download speed in KB/s.
    pub download_speed: u32,
    /// Upload speed in KB/s.
    pub upload_speed: u32,
}

impl NetworkInfo {
    /// Format download speed as human-readable string.
    pub fn download_str(&self) -> String {
        format_speed(self.download_speed)
    }

    /// Format upload speed as human-readable string.
    pub fn upload_str(&self) -> String {
        format_speed(self.upload_speed)
    }
}

/// Disk usage data.
#[derive(Debug, Clone, PartialEq)]
pub struct DiskInfo {
    /// Mount point path.
    pub mount_point: String,
    /// Usage percentage (0-100).
    pub usage_percent: u32,
    /// Total space in GB.
    pub total_gb: f64,
    /// Used space in GB.
    pub used_gb: f64,
}

impl DiskInfo {
    /// Format as human-readable string.
    pub fn usage_str(&self) -> String {
        format!(
            "{:.1}/{:.1} GB ({}%)",
            self.used_gb, self.total_gb, self.usage_percent
        )
    }
}

/// System information data.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SysInfoData {
    pub history: std::collections::VecDeque<(u32, u32)>,
    /// CPU usage percentage (0-100).
    pub cpu_usage: u32,
    /// Render GT activity (Xe) or the driver's busy percentage.
    pub gpu_usage: Option<u32>,
    pub gpu_history: std::collections::VecDeque<Option<u32>>,
    /// Memory usage percentage (0-100).
    pub memory_usage: u32,
    /// Total memory in GB.
    pub memory_total_gb: f64,
    /// Used memory in GB.
    pub memory_used_gb: f64,
    /// Swap usage percentage (0-100).
    pub swap_usage: u32,
    /// CPU temperature in Celsius.
    pub temperature: Option<i32>,
    /// Disk information.
    pub disks: Vec<DiskInfo>,
    /// Network information.
    pub network: NetworkInfo,
}

impl SysInfoData {
    /// Get CPU usage as a formatted string.
    pub fn cpu_str(&self) -> String {
        format!("{}%", self.cpu_usage)
    }

    /// Get memory usage as a formatted string.
    pub fn memory_str(&self) -> String {
        format!("{}%", self.memory_usage)
    }

    /// Get memory usage with details.
    pub fn memory_details_str(&self) -> String {
        format!(
            "{:.1}/{:.1} GB ({}%)",
            self.memory_used_gb, self.memory_total_gb, self.memory_usage
        )
    }

    /// Get temperature as a formatted string.
    pub fn temperature_str(&self) -> Option<String> {
        self.temperature.map(|t| format!("{}°C", t))
    }
}

/// Event-driven system information subscriber.
///
/// This subscriber monitors system resources via sysinfo
/// and provides reactive state updates through `futures_signals`.
#[derive(Debug, Clone, Default)]
pub struct SysInfoSubscriber {
    data: Mutable<SysInfoData>,
    lifecycle: Lifecycle,
}

impl SysInfoSubscriber {
    /// Create a new sysinfo subscriber. Polling starts with
    /// [`ManagedService::start`], every 2 seconds.
    pub fn new() -> Self {
        Self::default()
    }

    /// Get a signal that emits when system info changes.
    pub fn subscribe(&self) -> MutableSignalCloned<SysInfoData> {
        self.data.signal_cloned()
    }

    /// Get the current system info snapshot.
    pub fn get(&self) -> SysInfoData {
        self.data.get_cloned()
    }
}

impl ManagedService for SysInfoSubscriber {
    fn name(&self) -> &'static str {
        "Sysinfo"
    }

    fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    fn memory_bytes(&self) -> usize {
        let data = self.data.lock_ref();
        size_of::<SysInfoData>()
            + data
                .disks
                .iter()
                .map(|disk| size_of::<DiskInfo>() + disk.mount_point.len())
                .sum::<usize>()
            + data.network.ip.as_ref().map_or(0, String::len)
    }

    fn start(&self) {
        let data = self.data.clone();
        self.lifecycle
            .begin()
            .supervise_blocking("Sysinfo", move |token| poll(&data, token));
    }
}

/// Bar readings don't need to be fresher than this, and each poll walks /proc.
const POLL_INTERVAL: Duration = Duration::from_secs(5);

/// Format speed in KB/s or MB/s.
fn format_speed(kb_per_sec: u32) -> String {
    if kb_per_sec >= 1000 {
        format!("{} MB/s", kb_per_sec / 1000)
    } else {
        format!("{} KB/s", kb_per_sec)
    }
}

/// Poll until the run ends. Reads cannot fail, so this never retries.
fn poll(data: &Mutable<SysInfoData>, token: &RunToken) -> anyhow::Result<()> {
    let mut gpu = gpu_meter();
    let mut system = System::new();
    let mut components = Components::new_with_refreshed_list();
    let mut disks = Disks::new_with_refreshed_list();
    let mut networks = Networks::new_with_refreshed_list();
    let mut last_check: Option<Instant> = None;
    let mut last_received: u64 = 0;
    let mut last_transmitted: u64 = 0;
    token.active();

    loop {
        let mut new_data = fetch_system_info(
            &mut system,
            &mut components,
            &mut disks,
            &mut networks,
            &mut last_check,
            &mut last_received,
            &mut last_transmitted,
        );

        new_data.gpu_usage = gpu();
        new_data.gpu_history = data.lock_ref().gpu_history.clone();
        if new_data.gpu_history.len() >= 60 {
            new_data.gpu_history.pop_front();
        }
        new_data.gpu_history.push_back(new_data.gpu_usage);
        new_data.history = data.lock_ref().history.clone();
        if new_data.history.len() >= 60 {
            new_data.history.pop_front();
        }
        new_data
            .history
            .push_back((new_data.cpu_usage, new_data.memory_usage));
        // Only update if changed. Through the token: a stop can land during
        // the sleep, and this thread must not publish after it.
        if *data.lock_ref() != new_data {
            debug!(
                "SysInfo updated: CPU {}%, MEM {}%, TEMP {:?}°C",
                new_data.cpu_usage, new_data.memory_usage, new_data.temperature
            );
            token.write(data, |data| *data = new_data);
        }

        if !token.sleep_blocking(POLL_INTERVAL) {
            return Ok(());
        }
    }
}

/// Fetch current system information.
fn fetch_system_info(
    system: &mut System,
    components: &mut Components,
    disks: &mut Disks,
    networks: &mut Networks,
    last_check: &mut Option<Instant>,
    last_received: &mut u64,
    last_transmitted: &mut u64,
) -> SysInfoData {
    system.refresh_memory();
    system.refresh_cpu_specifics(sysinfo::CpuRefreshKind::everything());
    components.refresh(true);
    disks.refresh(true);
    networks.refresh(true);

    let cpu_usage = system.global_cpu_usage().floor() as u32;

    let total_memory = system.total_memory() as f64;
    let available_memory = system.available_memory() as f64;
    let used_memory = total_memory - available_memory;
    let memory_usage = ((used_memory / total_memory) * 100.0) as u32;
    let memory_total_gb = total_memory / 1_073_741_824.0; // bytes to GB
    let memory_used_gb = used_memory / 1_073_741_824.0;

    let total_swap = system.total_swap() as f64;
    let free_swap = system.free_swap() as f64;
    let swap_usage = if total_swap > 0.0 {
        (((total_swap - free_swap) / total_swap) * 100.0) as u32
    } else {
        0
    };

    // Try common temperature sensors
    let temperature = components
        .iter()
        .find(|c| {
            let label = c.label().to_lowercase();
            label.contains("coretemp")
                || label.contains("k10temp")
                || label.contains("cpu")
                || label.contains("package")
        })
        .and_then(|c| c.temperature().map(|t| t as i32));

    let disk_data: Vec<DiskInfo> = disks
        .iter()
        .filter(|d| !d.is_removable() && d.total_space() > 0)
        .map(|d| {
            let total = d.total_space() as f64;
            let available = d.available_space() as f64;
            let used = total - available;
            DiskInfo {
                mount_point: d.mount_point().to_string_lossy().to_string(),
                usage_percent: ((used / total) * 100.0) as u32,
                total_gb: total / 1_073_741_824.0,
                used_gb: used / 1_073_741_824.0,
            }
        })
        .collect();

    // Calculate network speeds
    let elapsed_secs = last_check.map(|t| t.elapsed().as_secs()).unwrap_or(0);

    let mut total_received: u64 = 0;
    let mut total_transmitted: u64 = 0;
    let mut ip: Option<String> = None;

    for (name, net_data) in networks.iter() {
        if name.contains("en")
            || name.contains("eth")
            || name.contains("wl")
            || name.contains("wlan")
        {
            total_received += net_data.received();
            total_transmitted += net_data.transmitted();
            if ip.is_none() {
                ip = net_data
                    .ip_networks()
                    .iter()
                    .find(|ipn| ipn.addr.is_ipv4())
                    .map(|ipn| ipn.addr.to_string());
            }
        }
    }

    let (download_speed, upload_speed) = if elapsed_secs > 0 && *last_received > 0 {
        let recv_diff = total_received.saturating_sub(*last_received);
        let trans_diff = total_transmitted.saturating_sub(*last_transmitted);
        (
            (recv_diff / 1000 / elapsed_secs) as u32,
            (trans_diff / 1000 / elapsed_secs) as u32,
        )
    } else {
        (0, 0)
    };

    *last_check = Some(Instant::now());
    *last_received = total_received;
    *last_transmitted = total_transmitted;

    SysInfoData {
        cpu_usage,
        gpu_usage: None,
        gpu_history: Default::default(),
        history: Default::default(),
        memory_usage,
        memory_total_gb,
        memory_used_gb,
        swap_usage,
        temperature,
        disks: disk_data,
        network: NetworkInfo {
            ip,
            download_speed,
            upload_speed,
        },
    }
}

/// Sample resident memory only while the launcher requests process details.
#[derive(Default)]
pub struct ProcessSampler(System);
impl ProcessSampler {
    pub fn sample(&mut self) -> Vec<(u32, String, u64, u32)> {
        let system = &mut self.0;
        system.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            sysinfo::ProcessRefreshKind::nothing()
                .without_tasks()
                .with_memory()
                .with_cpu(),
        );
        let mut rows: Vec<_> = system
            .processes()
            .iter()
            .filter(|(_, p)| p.memory() > 0)
            .map(|(pid, p)| {
                (
                    pid.as_u32(),
                    p.name().to_string_lossy().into_owned(),
                    p.memory() / 1048576,
                    p.cpu_usage().round() as u32,
                )
            })
            .collect();
        rows.sort_unstable_by_key(|r| std::cmp::Reverse(r.2));
        rows
    }
}
