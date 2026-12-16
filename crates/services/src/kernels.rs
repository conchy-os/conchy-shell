//! Kernel management, `sched_ext` (`scx`) scheduler control, and boot-parameter
//! inspection for `;kernel`.
//!
//! Pure parsers are exposed alongside system discovery and privileged action
//! helpers so all parsing and validation logic is unit-testable without root.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

const KERNEL_CONF_PATH: &str = "/etc/conchy/kernel.conf";
const LIMINE_CONF_PATH: &str = "/boot/limine.conf";
const SCHED_EXT_ROOT: &str = "/sys/kernel/sched_ext";
const SCHED_EXT_STATE_PATH: &str = "/sys/kernel/sched_ext/state";
const SCHED_EXT_OPS_PATH: &str = "/sys/kernel/sched_ext/root/ops";
const CMDLINE_PATH: &str = "/proc/cmdline";
const OSRELEASE_PATH: &str = "/proc/sys/kernel/osrelease";
const DEBUGFS_PREEMPT_PATH: &str = "/sys/kernel/debug/sched/preempt";

/// Allowlist of `sched_ext` scheduler IDs accepted by [`switch_scx_scheduler`].
pub const ALLOWED_SCX_SCHEDULERS: &[&str] = &[
    "scx_lavd",
    "scx_bpfland",
    "scx_flash",
    "scx_rusty",
    "scx_cosmos",
];

// ---------------------------------------------------------------------------
// Core Types
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledKernel {
    pub version: String,
    pub package_name: Option<String>,
    pub running: bool,
    pub default_boot: bool,
    pub pinned: bool,
    pub has_headers: bool,
    pub initramfs_present: bool,
    pub boot_size_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableKernel {
    pub package: String,
    pub headers_package: Option<String>,
    pub version: String,
    pub description: String,
    pub installed: bool,
    pub sched_ext_hint: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ScxMode {
    #[default]
    Auto,
    Gaming,
    LowLatency,
    PowerSave,
    Server,
}

impl ScxMode {
    pub const ALL: &'static [ScxMode] = &[
        Self::Auto,
        Self::Gaming,
        Self::LowLatency,
        Self::PowerSave,
        Self::Server,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Gaming => "Gaming",
            Self::LowLatency => "Low Latency",
            Self::PowerSave => "Power Save",
            Self::Server => "Server",
        }
    }

    pub fn cli_arg(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gaming => "gaming",
            Self::LowLatency => "lowlatency",
            Self::PowerSave => "powersave",
            Self::Server => "server",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => "Balanced scheduler defaults for mixed desktop workloads",
            Self::Gaming => "Prioritize frame pacing and latency-sensitive game threads",
            Self::LowLatency => "Minimize scheduling latency for interactive and audio tasks",
            Self::PowerSave => "Favor power efficiency and core consolidation on battery",
            Self::Server => "Optimize throughput for heavy multi-core background workloads",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScxSchedulerInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub installed: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchedExtState {
    pub supported: bool,
    pub state: String,
    pub active_ops: Option<String>,
    pub scx_installed: bool,
    pub scx_loader_installed: bool,
    pub schedulers: Vec<ScxSchedulerInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootSpaceInfo {
    pub mount_point: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelParam {
    pub key: String,
    pub value: Option<String>,
    pub raw: String,
    pub category: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelOverview {
    pub running_version: String,
    pub default_boot_version: Option<String>,
    pub pinned_version: Option<String>,
    pub preempt_mode: Option<String>,
    pub boot_space: Option<BootSpaceInfo>,
    pub sched_ext: SchedExtState,
    pub installed: Vec<InstalledKernel>,
    pub available: Vec<AvailableKernel>,
    pub params: Vec<KernelParam>,
    pub is_void: bool,
}

// ---------------------------------------------------------------------------
// Command Helpers
// ---------------------------------------------------------------------------

fn command_exists(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .env("LC_ALL", "C")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_capture(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_action(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .with_context(|| format!("failed to launch {program}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        bail!(
            "{program} {} failed: {}",
            args.join(" "),
            if detail.is_empty() {
                format!("exit status {}", out.status)
            } else {
                detail
            }
        );
    }
    Ok(if !stdout.is_empty() { stdout } else { stderr })
}

// ---------------------------------------------------------------------------
// Pure Parsers & Version Comparison
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum VersionToken<'a> {
    Num(u64),
    Text(&'a str),
}

fn tokenize_version(s: &str) -> Vec<VersionToken<'_>> {
    let mut tokens = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'.' || b == b'-' || b == b'_' || b == b'+' {
            i += 1;
            continue;
        }
        let start = i;
        if b.is_ascii_digit() {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(n) = s[start..i].parse::<u64>() {
                tokens.push(VersionToken::Num(n));
            } else {
                tokens.push(VersionToken::Text(&s[start..i]));
            }
        } else {
            while i < bytes.len()
                && !bytes[i].is_ascii_digit()
                && !matches!(bytes[i], b'.' | b'-' | b'_' | b'+')
            {
                i += 1;
            }
            tokens.push(VersionToken::Text(&s[start..i]));
        }
    }
    tokens
}

fn compare_token_slices(ta: &[VersionToken<'_>], tb: &[VersionToken<'_>]) -> Ordering {
    for (pa, pb) in ta.iter().zip(tb.iter()) {
        let ord = match (pa, pb) {
            (VersionToken::Num(x), VersionToken::Num(y)) => x.cmp(y),
            (VersionToken::Num(_), VersionToken::Text(_)) => Ordering::Greater,
            (VersionToken::Text(_), VersionToken::Num(_)) => Ordering::Less,
            (VersionToken::Text(x), VersionToken::Text(y)) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    ta.len().cmp(&tb.len())
}

/// Version-aware comparison for Linux kernel version strings (ascending order).
///
/// Separates XBPS `_rev` suffixes from the upstream version so e.g. `6.18.1_1`
/// compares greater than `6.18_2`. For descending sort (newest first), sort
/// with `compare_kernel_versions(b, a)`.
pub fn compare_kernel_versions(a: &str, b: &str) -> Ordering {
    let (a_up, a_rev) = a.split_once('_').unwrap_or((a, ""));
    let (b_up, b_rev) = b.split_once('_').unwrap_or((b, ""));

    compare_token_slices(&tokenize_version(a_up), &tokenize_version(b_up))
        .then_with(|| compare_token_slices(&tokenize_version(a_rev), &tokenize_version(b_rev)))
        .then_with(|| a.cmp(b))
}

/// Parse `pinned_kernel=<ver>` from `/etc/conchy/kernel.conf`.
pub fn parse_pinned_kernel(contents: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=')
            && key.trim() == "pinned_kernel"
        {
            let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
            if !cleaned.is_empty() && !cleaned.eq_ignore_ascii_case("auto") {
                return Some(cleaned.to_string());
            }
        }
    }
    None
}

/// Read the primary `/Conchy OS` kernel version currently configured in `/boot/limine.conf`.
pub fn read_default_boot_kernel() -> Option<String> {
    fs::read_to_string(LIMINE_CONF_PATH)
        .ok()
        .and_then(|raw| parse_limine_primary_kernel(&raw))
}

/// Parse the owning XBPS package name from `xbps-query -o <path>` output.
///
/// Example: `linux6.18-6.18.68_1: /boot/vmlinuz-6.18.68_1` -> `Some("linux6.18")`.
pub fn parse_xbps_owner_pkg(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (pkgver, _) = trimmed.split_once(':')?;
        let (pkg, _) = pkgver.trim().rsplit_once('-')?;
        let pkg = pkg.trim();
        if !pkg.is_empty() {
            return Some(pkg.to_string());
        }
    }
    None
}

/// Choose the `scxctl` subcommand (`switch` vs `start`) based on
/// `/sys/kernel/sched_ext/state`.
pub fn scxctl_subcommand_for_state(state: &str) -> &'static str {
    if state.trim().eq_ignore_ascii_case("enabled") {
        "switch"
    } else {
        "start"
    }
}

/// Parse the primary `/Conchy OS` kernel version from `/boot/limine.conf`.
///
/// Extracts `<ver>` from `path: boot():/vmlinuz-<ver>#<blake2b>` (or `kernel_path:`),
/// stripping any `#hash` suffix.
pub fn parse_limine_primary_kernel(contents: &str) -> Option<String> {
    let mut in_conchy_entry = false;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('/') && !trimmed.starts_with("//") {
            let entry_name = trimmed.trim_start_matches('/').trim();
            if entry_name == "Conchy OS" {
                in_conchy_entry = true;
                continue;
            }
            if in_conchy_entry {
                break;
            }
        }
        if !in_conchy_entry {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once(':') {
            let key_lower = key.trim().to_ascii_lowercase();
            if key_lower == "path" || key_lower == "kernel_path" {
                let raw_path = val.trim();
                let without_hash = raw_path.split('#').next().unwrap_or(raw_path).trim();
                if let Some(idx) = without_hash.rfind("vmlinuz-") {
                    let ver = without_hash[idx + "vmlinuz-".len()..].trim();
                    if !ver.is_empty() {
                        return Some(ver.to_string());
                    }
                }
            }
        }
    }
    None
}

fn is_void_kernel_package(pkg: &str) -> bool {
    if matches!(
        pkg,
        "linux" | "linux-lts" | "linux-mainline" | "linux-cachyos"
    ) {
        return true;
    }
    if let Some(rest) = pkg.strip_prefix("linux")
        && let Some((major, minor)) = rest.split_once('.')
        && !major.is_empty()
        && !minor.is_empty()
        && major.bytes().all(|b| b.is_ascii_digit())
        && minor.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    false
}

fn void_sched_ext_hint(pkg: &str, version: &str) -> Option<bool> {
    if pkg.contains("mainline") || pkg.contains("cachyos") {
        return Some(true);
    }
    let major = pkg
        .strip_prefix("linux")
        .and_then(|rest| rest.split('.').next())
        .and_then(|m| m.parse::<u64>().ok())
        .or_else(|| {
            version
                .split('.')
                .next()
                .and_then(|m| m.parse::<u64>().ok())
        });
    match major {
        Some(m) if m >= 7 => Some(true),
        Some(6) => {
            let minor = pkg
                .strip_prefix("linux6.")
                .and_then(|m| m.parse::<u64>().ok())
                .or_else(|| {
                    version
                        .split('.')
                        .nth(1)
                        .and_then(|m| m.split(['-', '_']).next())
                        .and_then(|m| m.parse::<u64>().ok())
                });
            if matches!(minor, Some(18 | 12 | 6)) || matches!(pkg, "linux" | "linux-lts") {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Parse `xbps-query -Rs` output into available Void kernel packages.
pub fn parse_xbps_available_kernels(output: &str) -> Vec<AvailableKernel> {
    let mut headers_seen: HashSet<String> = HashSet::new();
    let mut raw_entries: Vec<(bool, String, String, String)> = Vec::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((status, rest)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        if !status.starts_with('[') || !status.ends_with(']') {
            continue;
        }
        let installed = status == "[*]";
        let rest = rest.trim_start();
        let (pkgver, desc) = match rest.split_once(char::is_whitespace) {
            Some((pv, d)) => (pv, d.trim().to_string()),
            None => (rest, String::new()),
        };
        let Some((pkg, version)) = pkgver.rsplit_once('-') else {
            continue;
        };
        if pkg.ends_with("-headers") {
            headers_seen.insert(pkg.to_string());
            continue;
        }
        if is_void_kernel_package(pkg) {
            raw_entries.push((installed, pkg.to_string(), version.to_string(), desc));
        }
    }

    let mut kernels: Vec<AvailableKernel> = raw_entries
        .into_iter()
        .map(|(installed, package, version, description)| {
            let candidate_headers = format!("{package}-headers");
            let headers_package =
                if headers_seen.is_empty() || headers_seen.contains(&candidate_headers) {
                    Some(candidate_headers)
                } else {
                    None
                };
            let sched_ext_hint = void_sched_ext_hint(&package, &version);
            AvailableKernel {
                package,
                headers_package,
                version,
                description,
                installed,
                sched_ext_hint,
            }
        })
        .collect();

    kernels.sort_by(|a, b| {
        compare_kernel_versions(&b.version, &a.version).then_with(|| a.package.cmp(&b.package))
    });
    kernels
}

const PACMAN_REJECTED_SUFFIXES: &[&str] = &[
    "-nvidia",
    "-nvidia-open",
    "-nvidia-580xx",
    "-nvidia-470xx",
    "-zfs",
    "-r8125",
    "-broadcom-wl",
    "-virtualbox",
    "-headers",
    "-docs",
    "-dbg",
    "-debug",
    "-firmware",
    "-api-headers",
    "-tools",
];

fn is_pacman_core_kernel(pkg: &str) -> bool {
    matches!(pkg, "linux" | "linux-lts" | "linux-zen" | "linux-hardened")
}

fn is_pacman_kernel_package(pkg: &str) -> bool {
    if PACMAN_REJECTED_SUFFIXES.iter().any(|s| pkg.ends_with(s))
        || pkg.starts_with("linux-firmware")
        || pkg.starts_with("linux-api-")
        || pkg.starts_with("linux-tools")
        || pkg == "linux-atm"
    {
        return false;
    }
    is_pacman_core_kernel(pkg) || pkg == "linux-mainline" || pkg.starts_with("linux-cachyos")
}

fn pacman_sched_ext_hint(pkg: &str, version: &str) -> Option<bool> {
    if pkg.contains("cachyos")
        || pkg.contains("mainline")
        || pkg.contains("zen")
        || version
            .split('.')
            .next()
            .and_then(|m| m.parse::<u64>().ok())
            .is_some_and(|m| m >= 7)
    {
        Some(true)
    } else {
        None
    }
}

/// Parse `pacman -Ss '^linux'` output into available Arch/CachyOS kernel packages.
pub fn parse_pacman_available_kernels(output: &str) -> Vec<AvailableKernel> {
    let mut kernels = Vec::new();
    let mut headers_seen: HashSet<String> = HashSet::new();
    let mut seen_packages: HashSet<String> = HashSet::new();
    let mut pending: Option<(String, String, bool)> = None;

    for line in output.lines() {
        if line.starts_with(char::is_whitespace) {
            if let Some((pkg, version, installed)) = pending.take() {
                let description = line.trim().to_string();
                let sched_ext_hint = pacman_sched_ext_hint(&pkg, &version);
                kernels.push(AvailableKernel {
                    headers_package: Some(format!("{pkg}-headers")),
                    package: pkg,
                    version,
                    description,
                    installed,
                    sched_ext_hint,
                });
            }
            continue;
        }

        // Flush any previous entry that had no description line
        if let Some((pkg, version, installed)) = pending.take() {
            let sched_ext_hint = pacman_sched_ext_hint(&pkg, &version);
            kernels.push(AvailableKernel {
                headers_package: Some(format!("{pkg}-headers")),
                package: pkg,
                version,
                description: String::new(),
                installed,
                sched_ext_hint,
            });
        }

        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let pkg = parts[0].rsplit_once('/').map_or(parts[0], |(_, p)| p);
        let version = parts[1];
        let installed = line.contains("[installed");
        if pkg.ends_with("-headers") {
            headers_seen.insert(pkg.to_string());
            continue;
        }
        if is_pacman_kernel_package(pkg) && seen_packages.insert(pkg.to_string()) {
            pending = Some((pkg.to_string(), version.to_string(), installed));
        }
    }

    if let Some((pkg, version, installed)) = pending.take() {
        let sched_ext_hint = pacman_sched_ext_hint(&pkg, &version);
        kernels.push(AvailableKernel {
            headers_package: Some(format!("{pkg}-headers")),
            package: pkg,
            version,
            description: String::new(),
            installed,
            sched_ext_hint,
        });
    }

    kernels.retain(|k| {
        let candidate = format!("{}-headers", k.package);
        headers_seen.contains(&candidate) || is_pacman_core_kernel(&k.package)
    });

    for k in &mut kernels {
        let candidate = format!("{}-headers", k.package);
        if headers_seen.contains(&candidate) {
            k.headers_package = Some(candidate);
        } else {
            k.headers_package = None;
        }
    }

    kernels.sort_by(|a, b| {
        compare_kernel_versions(&b.version, &a.version).then_with(|| a.package.cmp(&b.package))
    });
    kernels
}

/// Parse `df -B1 --output=size,used,avail,target /boot` output.
pub fn parse_df_boot_space(output: &str) -> Option<BootSpaceInfo> {
    let data_line = output
        .lines()
        .skip(1)
        .find(|line| !line.trim().is_empty())?;
    let mut iter = data_line.split_whitespace();
    let total_bytes = iter.next()?.parse::<u64>().ok()?;
    let used_bytes = iter.next()?.parse::<u64>().ok()?;
    let avail_bytes = iter.next()?.parse::<u64>().ok()?;
    let mount_parts: Vec<&str> = iter.collect();
    if mount_parts.is_empty() {
        return None;
    }
    Some(BootSpaceInfo {
        mount_point: mount_parts.join(" "),
        total_bytes,
        used_bytes,
        avail_bytes,
    })
}

fn categorize_kernel_param(key: &str) -> &'static str {
    let k = key.to_ascii_lowercase();
    if matches!(
        k.as_str(),
        "root"
            | "rootflags"
            | "rootfstype"
            | "ro"
            | "rw"
            | "init"
            | "initrd"
            | "boot_image"
            | "quiet"
            | "splash"
            | "loglevel"
            | "resume"
            | "resume_offset"
            | "nowatchdog"
            | "nmi_watchdog"
            | "console"
            | "earlyprintk"
    ) || k.starts_with("systemd.")
        || k.starts_with("rd.live")
        || k.starts_with("rd.auto")
        || k.starts_with("rd.neednet")
    {
        return "Boot";
    }
    if k.starts_with("nvidia")
        || k.starts_with("amdgpu")
        || k.starts_with("i915")
        || k.starts_with("xe.")
        || k.starts_with("nouveau")
        || k.starts_with("radeon")
        || k.starts_with("drm")
        || k.starts_with("fbcon")
        || k.starts_with("plymouth")
        || matches!(k.as_str(), "video" | "nomodeset" | "vga" | "acpi_backlight")
    {
        return "Graphics";
    }
    if k.starts_with("i8042")
        || k.starts_with("psmouse")
        || k.starts_with("atkbd")
        || k.starts_with("usbhid")
        || k.starts_with("hid_")
        || k.starts_with("hid.")
        || k.starts_with("evdev")
        || k.starts_with("vconsole")
    {
        return "Input";
    }
    if k.starts_with("rd.luks")
        || k.starts_with("luks")
        || k.starts_with("spectre")
        || k.starts_with("module.sig")
        || k.starts_with("ima_")
        || matches!(
            k.as_str(),
            "cryptdevice"
                | "cryptkey"
                | "lsm"
                | "apparmor"
                | "selinux"
                | "lockdown"
                | "mitigations"
                | "pti"
                | "nosmt"
                | "iommu"
                | "intel_iommu"
                | "amd_iommu"
                | "audit"
        )
    {
        return "Security / LUKS";
    }
    if k.starts_with("nohz")
        || k.starts_with("rcu_nocb")
        || k.starts_with("sched_")
        || k.starts_with("cpufreq")
        || k.starts_with("cpuidle")
        || k.starts_with("intel_pstate")
        || k.starts_with("amd_pstate")
        || matches!(
            k.as_str(),
            "preempt"
                | "threadirqs"
                | "isolcpus"
                | "skew_tick"
                | "tsc"
                | "clocksource"
                | "processor.max_cstate"
                | "split_lock_detect"
        )
    {
        return "Scheduler";
    }
    "Other"
}

/// Split `/proc/cmdline` into categorized [`KernelParam`] entries, preserving
/// quoted values.
pub fn parse_kernel_cmdline(cmdline: &str) -> Vec<KernelParam> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in cmdline.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                current.push(ch);
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    tokens
        .into_iter()
        .map(|raw| {
            let (key, value) = match raw.split_once('=') {
                Some((k, v)) => (k.to_string(), Some(v.to_string())),
                None => (raw.clone(), None),
            };
            let category = categorize_kernel_param(&key).to_string();
            KernelParam {
                key,
                value,
                raw,
                category,
            }
        })
        .collect()
}

fn detect_preempt_mode(params: &[KernelParam]) -> Option<String> {
    if let Ok(raw) = fs::read_to_string(DEBUGFS_PREEMPT_PATH) {
        // Format is e.g. "none voluntary (full)" where active mode is parenthesized.
        if let Some(start) = raw.find('(')
            && let Some(end) = raw[start + 1..].find(')')
        {
            let mode = raw[start + 1..start + 1 + end].trim();
            if !mode.is_empty() {
                return Some(mode.to_string());
            }
        }
    }
    if let Some(param) = params.iter().find(|p| p.key == "preempt")
        && let Some(val) = &param.value
        && !val.is_empty()
    {
        return Some(val.clone());
    }
    if let Some(uname_v) = run_capture("uname", &["-v"]) {
        if uname_v.contains("PREEMPT_RT") {
            return Some("rt".to_string());
        }
        if uname_v.contains("PREEMPT_DYNAMIC") {
            return Some("dynamic".to_string());
        }
        if uname_v.contains("PREEMPT") {
            return Some("full".to_string());
        }
        if uname_v.contains("VOLUNTARY") {
            return Some("voluntary".to_string());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// System Discovery
// ---------------------------------------------------------------------------

fn detect_running_kernel() -> String {
    if let Ok(rel) = fs::read_to_string(OSRELEASE_PATH) {
        let trimmed = rel.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    run_capture("uname", &["-r"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn matches_active_ops(scheduler_id: &str, active_ops: Option<&str>) -> bool {
    let Some(ops) = active_ops else {
        return false;
    };
    let ops_lower = ops.to_ascii_lowercase();
    let short = scheduler_id
        .strip_prefix("scx_")
        .unwrap_or(scheduler_id)
        .to_ascii_lowercase();
    let full = scheduler_id.to_ascii_lowercase();
    ops_lower == full
        || ops_lower == short
        || ops_lower.starts_with(&format!("{short}_"))
        || ops_lower.starts_with(&format!("{full}_"))
}

fn collect_sched_ext_state() -> SchedExtState {
    let supported = Path::new(SCHED_EXT_ROOT).exists();
    let state = if supported {
        fs::read_to_string(SCHED_EXT_STATE_PATH)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "disabled".to_string())
    } else {
        "unsupported".to_string()
    };
    let active_ops = if supported {
        fs::read_to_string(SCHED_EXT_OPS_PATH)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let scx_enabled = supported && state == "enabled";
    let catalog: &[(&str, &str, &str)] = &[
        (
            "scx_lavd",
            "LAVD",
            "Latency-criticality Aware Virtual Deadline — tuned for gaming and interactive responsiveness",
        ),
        (
            "scx_bpfland",
            "BPFLand",
            "vruntime-based scheduler prioritizing interactive tasks and low latency",
        ),
        (
            "scx_flash",
            "Flash",
            "EDF-based scheduler tuned for predictable low-latency desktop workloads",
        ),
        (
            "scx_rusty",
            "Rusty",
            "Multi-domain load-balancing scheduler for multi-core throughput",
        ),
        (
            "scx_cosmos",
            "Cosmos",
            "Lightweight general-purpose locality-aware scheduler",
        ),
    ];

    let mut schedulers = Vec::with_capacity(catalog.len() + 1);
    schedulers.push(ScxSchedulerInfo {
        id: "eevdf".to_string(),
        name: "EEVDF (Default)".to_string(),
        description: "Standard Linux kernel scheduler (Earliest Eligible Virtual Deadline First)"
            .to_string(),
        installed: true,
        active: !scx_enabled,
    });

    let mut any_scx_bin = false;
    for &(id, name, desc) in catalog {
        let installed = command_exists(id);
        if installed {
            any_scx_bin = true;
        }
        let active = scx_enabled && matches_active_ops(id, active_ops.as_deref());
        schedulers.push(ScxSchedulerInfo {
            id: id.to_string(),
            name: name.to_string(),
            description: desc.to_string(),
            installed,
            active,
        });
    }

    let scx_loader_installed = command_exists("scx_loader") || command_exists("scxctl");
    let scx_installed = any_scx_bin || command_exists("scxctl");

    SchedExtState {
        supported,
        state,
        active_ops,
        scx_installed,
        scx_loader_installed,
        schedulers,
    }
}

fn infer_package_name(
    version: &str,
    is_void: bool,
    installed_avail_by_series: &HashMap<String, String>,
) -> Option<String> {
    if is_void {
        let mut parts = version.split('.');
        if let (Some(major), Some(minor)) = (parts.next(), parts.next()) {
            let minor_digits: String = minor.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !major.is_empty() && !minor_digits.is_empty() {
                let series_pkg = format!("linux{major}.{minor_digits}");
                if let Some(found) = installed_avail_by_series.get(&series_pkg) {
                    return Some(found.clone());
                }
                return Some(series_pkg);
            }
        }
        None
    } else if version.contains("cachyos") && version.contains("lts") {
        Some("linux-cachyos-lts".to_string())
    } else if version.contains("cachyos") {
        Some("linux-cachyos".to_string())
    } else if version.contains("zen") {
        Some("linux-zen".to_string())
    } else if version.contains("hardened") {
        Some("linux-hardened".to_string())
    } else if version.contains("lts") {
        Some("linux-lts".to_string())
    } else if version.contains("mainline") {
        Some("linux-mainline".to_string())
    } else if version.contains("arch") {
        Some("linux".to_string())
    } else {
        None
    }
}

fn collect_installed_kernels(
    running_version: &str,
    default_boot_version: Option<&str>,
    pinned_version: Option<&str>,
    is_void: bool,
    available: &[AvailableKernel],
) -> Vec<InstalledKernel> {
    let mut versions = BTreeSet::new();

    if let Ok(entries) = fs::read_dir("/boot") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if let Some(name_str) = name.to_str()
                && let Some(ver) = name_str.strip_prefix("vmlinuz-")
                && !ver.is_empty()
            {
                versions.insert(ver.to_string());
            }
        }
    }

    if let Ok(entries) = fs::read_dir("/usr/lib/modules") {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
                && let Some(ver) = entry.file_name().to_str()
                && !ver.is_empty()
                && ver.as_bytes()[0].is_ascii_digit()
            {
                versions.insert(ver.to_string());
            }
        }
    }

    let installed_avail_by_series: HashMap<String, String> = available
        .iter()
        .filter(|k| k.installed)
        .map(|k| (k.package.clone(), k.package.clone()))
        .collect();

    let mut installed: Vec<InstalledKernel> = versions
        .into_iter()
        .map(|version| {
            let package_name = infer_package_name(&version, is_void, &installed_avail_by_series);
            let vmlinuz_path = format!("/boot/vmlinuz-{version}");
            let initramfs_path = format!("/boot/initramfs-{version}.img");
            let vmlinuz_meta = fs::metadata(&vmlinuz_path).ok().or_else(|| {
                if !is_void {
                    package_name
                        .as_deref()
                        .and_then(|pkg| fs::metadata(format!("/boot/vmlinuz-{pkg}")).ok())
                } else {
                    None
                }
            });
            let vmlinuz_size = vmlinuz_meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let initramfs_meta = fs::metadata(&initramfs_path).ok().or_else(|| {
                if !is_void {
                    package_name
                        .as_deref()
                        .and_then(|pkg| fs::metadata(format!("/boot/initramfs-{pkg}.img")).ok())
                } else {
                    None
                }
            });
            let initramfs_size = initramfs_meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let initramfs_present = if initramfs_meta.is_some() {
                true
            } else {
                !is_void && vmlinuz_meta.is_none()
            };
            let has_headers = Path::new(&format!("/usr/lib/modules/{version}/build")).exists();

            InstalledKernel {
                running: version == running_version,
                default_boot: default_boot_version == Some(version.as_str()),
                pinned: pinned_version == Some(version.as_str()),
                has_headers,
                initramfs_present,
                boot_size_bytes: vmlinuz_size.saturating_add(initramfs_size),
                package_name,
                version,
            }
        })
        .collect();

    installed.sort_by(|a, b| compare_kernel_versions(&b.version, &a.version));
    installed
}

/// Collect a complete snapshot of installed/available kernels, boot space,
/// `sched_ext` state, and kernel boot parameters.
pub fn collect_kernel_overview() -> KernelOverview {
    let running_version = detect_running_kernel();
    let pinned_version = fs::read_to_string(KERNEL_CONF_PATH)
        .ok()
        .and_then(|raw| parse_pinned_kernel(&raw));
    let default_boot_version = read_default_boot_kernel();

    let is_void = command_exists("xbps-query");
    let available = if is_void {
        run_capture(
            "xbps-query",
            &[
                "--regex",
                "-Rs",
                "^linux([0-9]+\\.[0-9]+|-lts|-mainline|-cachyos)?(-headers)?-[0-9]",
            ],
        )
        .or_else(|| run_capture("xbps-query", &["-Rs", "linux"]))
        .map(|out| parse_xbps_available_kernels(&out))
        .unwrap_or_default()
    } else if command_exists("pacman") {
        run_capture("pacman", &["-Ss", "^linux"])
            .map(|out| parse_pacman_available_kernels(&out))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let installed = collect_installed_kernels(
        &running_version,
        default_boot_version.as_deref(),
        pinned_version.as_deref(),
        is_void,
        &available,
    );

    let boot_space = run_capture("df", &["-B1", "--output=size,used,avail,target", "/boot"])
        .and_then(|out| parse_df_boot_space(&out));

    let sched_ext = collect_sched_ext_state();

    let params = fs::read_to_string(CMDLINE_PATH)
        .ok()
        .map(|raw| parse_kernel_cmdline(&raw))
        .unwrap_or_default();

    let preempt_mode = detect_preempt_mode(&params);

    KernelOverview {
        running_version,
        default_boot_version,
        pinned_version,
        preempt_mode,
        boot_space,
        sched_ext,
        installed,
        available,
        params,
        is_void,
    }
}

// ---------------------------------------------------------------------------
// Validation & Safe Operations
// ---------------------------------------------------------------------------

/// Strictly validate a kernel version string (e.g. `7.3.0_1`, `6.18.68_1`,
/// `6.13.2-1-cachyos`) before passing it to privileged commands.
pub fn validate_kernel_version(kver: &str) -> Result<()> {
    let trimmed = kver.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        bail!("Invalid kernel version: must be 1..=128 characters");
    }
    if trimmed != kver {
        bail!("Invalid kernel version: leading or trailing whitespace is not allowed");
    }
    if !trimmed.as_bytes()[0].is_ascii_digit() {
        bail!("Invalid kernel version '{kver}': must start with a digit");
    }
    if trimmed.contains("..") {
        bail!("Invalid kernel version '{kver}': path traversal sequence is not allowed");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    {
        bail!("Invalid kernel version '{kver}': contains disallowed characters");
    }
    Ok(())
}

fn validate_package_name(pkg: &str) -> Result<()> {
    if pkg.is_empty() || pkg.len() > 128 {
        bail!("Invalid package name: must be 1..=128 characters");
    }
    if pkg.starts_with('-') || pkg.contains("..") || pkg.contains('/') {
        bail!("Invalid package name '{pkg}'");
    }
    if !pkg
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    {
        bail!("Invalid package name '{pkg}': contains disallowed characters");
    }
    Ok(())
}

/// Pin the default boot kernel via `pkexec conchy-snap-boot pin <kver>`.
pub fn set_default_kernel(kver: &str) -> Result<String> {
    validate_kernel_version(kver)?;
    run_action("pkexec", &["conchy-snap-boot", "pin", kver])
}

/// Clear the pinned default boot kernel via `pkexec conchy-snap-boot unpin`.
pub fn unpin_default_kernel() -> Result<String> {
    run_action("pkexec", &["conchy-snap-boot", "unpin"])
}

/// Install a kernel package (and its headers package when provided).
pub fn install_kernel(pkg: &str, headers_pkg: Option<&str>) -> Result<String> {
    validate_package_name(pkg)?;
    if let Some(h) = headers_pkg {
        validate_package_name(h)?;
    }

    let is_void = command_exists("xbps-query") || command_exists("xbps-install");
    let use_helper = command_exists("conchy-pkg-helper");

    let mut args: Vec<&str> = if use_helper {
        vec![
            "conchy-pkg-helper",
            "install",
            "--backend",
            if is_void { "xbps" } else { "pacman" },
            "--",
            pkg,
        ]
    } else if is_void {
        vec!["xbps-install", "-Sy", pkg]
    } else {
        vec!["pacman", "-S", "--noconfirm", "--", pkg]
    };

    if let Some(h) = headers_pkg {
        args.push(h);
    }

    run_action("pkexec", &args)
}

/// Upgrade an installed kernel package.
pub fn update_kernel(pkg: &str) -> Result<String> {
    validate_package_name(pkg)?;

    let is_void = command_exists("xbps-query") || command_exists("xbps-install");
    let use_helper = command_exists("conchy-pkg-helper");

    if use_helper {
        run_action(
            "pkexec",
            &[
                "conchy-pkg-helper",
                "upgrade",
                "--backend",
                if is_void { "xbps" } else { "pacman" },
                "--",
                pkg,
            ],
        )
    } else if is_void {
        run_action("pkexec", &["xbps-install", "-Syu", pkg])
    } else {
        run_action("pkexec", &["pacman", "-Syu", "--noconfirm", "--", pkg])
    }
}

/// Remove a specific non-running kernel version.
///
/// On Void, checks whether `/boot/vmlinuz-<kver>` is owned by an installed XBPS
/// package and removes it (plus its `-headers` package if installed) via XBPS
/// (whose post-remove hook syncs Limine automatically). Otherwise removes the
/// orphaned kernel via `vkpurge rm` and syncs Limine in a single `pkexec` call.
///
/// Explicitly refuses to remove the currently running kernel.
pub fn remove_kernel_version(kver: &str, running_kver: &str) -> Result<String> {
    validate_kernel_version(kver)?;
    if kver == running_kver.trim() {
        bail!("Refusing to remove the currently running kernel ({kver})");
    }

    let vmlinuz_path = format!("/boot/vmlinuz-{kver}");
    if let Some(owner_pkg) =
        run_capture("xbps-query", &["-o", &vmlinuz_path]).and_then(|out| parse_xbps_owner_pkg(&out))
    {
        validate_package_name(&owner_pkg)?;
        let headers_pkg = format!("{owner_pkg}-headers");
        let has_headers = run_capture("xbps-query", &[&headers_pkg]).is_some();

        let mut args: Vec<&str> = if command_exists("conchy-pkg-helper") {
            vec![
                "conchy-pkg-helper",
                "remove",
                "--backend",
                "xbps",
                "--",
                &owner_pkg,
            ]
        } else {
            vec!["xbps-remove", "-Ry", &owner_pkg]
        };
        if has_headers {
            args.push(&headers_pkg);
        }
        return run_action("pkexec", &args);
    }

    let out = run_action(
        "pkexec",
        &[
            "sh",
            "-c",
            "vkpurge rm \"$1\" && conchy-snap-boot sync",
            "_",
            kver,
        ],
    )?;
    if Path::new(&vmlinuz_path).exists() {
        bail!(
            "vkpurge rm {kver} completed, but {vmlinuz_path} still exists; remove its owning package instead"
        );
    }
    Ok(out)
}

/// Purge all old Void kernels via `vkpurge rm all` and sync Limine in a single `pkexec` call.
pub fn purge_old_kernels() -> Result<String> {
    run_action(
        "pkexec",
        &["sh", "-c", "vkpurge rm all && conchy-snap-boot sync"],
    )
}

/// Rebuild the initramfs for a specific kernel version and sync Limine in a single `pkexec` call.
pub fn rebuild_initramfs(kver: &str) -> Result<String> {
    validate_kernel_version(kver)?;
    run_action(
        "pkexec",
        &[
            "sh",
            "-c",
            "dracut --force --kver \"$1\" && conchy-snap-boot sync",
            "_",
            kver,
        ],
    )
}

/// Switch the active `sched_ext` scheduler, or stop `sched_ext` to return to `eevdf`.
pub fn switch_scx_scheduler(scheduler_id: &str, mode: ScxMode) -> Result<String> {
    if scheduler_id == "eevdf" {
        if command_exists("scxctl") {
            match run_action("scxctl", &["stop"]) {
                Ok(out) => return Ok(out),
                Err(scxctl_err) => {
                    if command_exists("sv") {
                        return run_action("pkexec", &["sv", "stop", "scx-loader"]).with_context(
                            || format!("scxctl stop failed ({scxctl_err}) and sv fallback failed"),
                        );
                    }
                    return Err(scxctl_err);
                }
            }
        }
        if command_exists("sv") {
            return run_action("pkexec", &["sv", "stop", "scx-loader"]);
        }
        bail!("Neither scxctl nor sv is available to stop sched_ext");
    }

    if !ALLOWED_SCX_SCHEDULERS.contains(&scheduler_id) {
        bail!("Unsupported sched_ext scheduler '{scheduler_id}'");
    }

    if !command_exists("scxctl") {
        bail!("scxctl is not installed; install scx and scx-loader first");
    }

    let short_name = scheduler_id.strip_prefix("scx_").unwrap_or(scheduler_id);
    let state = fs::read_to_string(SCHED_EXT_STATE_PATH).unwrap_or_default();
    let subcmd = scxctl_subcommand_for_state(&state);
    let mode_arg = mode.cli_arg();

    match run_action("scxctl", &[subcmd, "-s", short_name, "-m", mode_arg]) {
        Ok(out) => Ok(out),
        Err(err)
            if subcmd == "switch"
                && err
                    .to_string()
                    .to_ascii_lowercase()
                    .contains("use 'start' instead") =>
        {
            run_action("scxctl", &["start", "-s", short_name, "-m", mode_arg]).with_context(|| {
                format!(
                    "Failed to start sched_ext scheduler {scheduler_id} ({mode_arg}). Ensure the scx-loader service is running."
                )
            })
        }
        Err(err) => Err(err).with_context(|| {
            format!(
                "Failed to {subcmd} sched_ext scheduler to {scheduler_id} ({mode_arg}). Ensure the scx-loader service is running."
            )
        }),
    }
}

/// Install `sched_ext` tools (`scx` + `scx-loader` on Void, `scx-scheds` + `scx-tools` on Pacman).
pub fn install_scx_tools() -> Result<String> {
    let is_void = command_exists("xbps-query") || command_exists("xbps-install");
    let use_helper = command_exists("conchy-pkg-helper");

    if is_void {
        if use_helper {
            run_action(
                "pkexec",
                &[
                    "conchy-pkg-helper",
                    "install",
                    "--backend",
                    "xbps",
                    "--",
                    "scx",
                    "scx-loader",
                ],
            )
        } else {
            run_action("pkexec", &["xbps-install", "-Sy", "scx", "scx-loader"])
        }
    } else if command_exists("pacman") {
        if use_helper {
            run_action(
                "pkexec",
                &[
                    "conchy-pkg-helper",
                    "install",
                    "--backend",
                    "pacman",
                    "--",
                    "scx-scheds",
                    "scx-tools",
                ],
            )
        } else {
            run_action(
                "pkexec",
                &[
                    "pacman",
                    "-S",
                    "--noconfirm",
                    "--",
                    "scx-scheds",
                    "scx-tools",
                ],
            )
        }
    } else {
        bail!("Unsupported package manager: neither xbps nor pacman was found")
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_kernel_versions_numerically() {
        assert_eq!(
            compare_kernel_versions("7.3.0_1", "6.18.68_1"),
            Ordering::Greater
        );
        assert_eq!(
            compare_kernel_versions("6.18.68_1", "6.18.9_1"),
            Ordering::Greater
        );
        assert_eq!(
            compare_kernel_versions("6.12.22_1", "6.18.1_1"),
            Ordering::Less
        );
        assert_eq!(
            compare_kernel_versions("6.18.68_2", "6.18.68_1"),
            Ordering::Greater
        );
        assert_eq!(
            compare_kernel_versions("6.18.68_1", "6.18.68_1"),
            Ordering::Equal
        );

        let mut versions = vec!["6.12.5_1", "7.3.0_1", "6.18.9_1", "6.18.68_1"];
        versions.sort_by(|a, b| compare_kernel_versions(b, a));
        assert_eq!(
            versions,
            vec!["7.3.0_1", "6.18.68_1", "6.18.9_1", "6.12.5_1"]
        );
    }

    #[test]
    fn parses_limine_primary_kernel_with_blake2b_hash() {
        let conf = r#"
timeout: 3
default_entry: 1

/Conchy OS
    protocol: linux
    path: boot():/vmlinuz-7.3.0_1#a1b2c3d4e5f60718293a4b5c6d7e8f90
    module_path: boot():/initramfs-7.3.0_1.img#deadbeef
    cmdline: root=UUID=1234 quiet

/+Snapshots
    //Snapshot #42
        protocol: linux
        path: boot():/vmlinuz-6.18.68_1#99999999
"#;
        assert_eq!(
            parse_limine_primary_kernel(conf).as_deref(),
            Some("7.3.0_1")
        );

        let without_hash = "/Conchy OS\n    kernel_path: boot():/vmlinuz-6.18.68_1\n";
        assert_eq!(
            parse_limine_primary_kernel(without_hash).as_deref(),
            Some("6.18.68_1")
        );

        assert_eq!(
            parse_limine_primary_kernel("/Other OS\n    path: boot():/vmlinuz-1.0\n"),
            None
        );
    }

    #[test]
    fn parses_pinned_kernel_conf() {
        let conf = r#"
# Conchy OS kernel pinning configuration
pinned_kernel = "6.18.68_1"
"#;
        assert_eq!(parse_pinned_kernel(conf).as_deref(), Some("6.18.68_1"));
        assert_eq!(
            parse_pinned_kernel("pinned_kernel=7.3.0_1\n").as_deref(),
            Some("7.3.0_1")
        );
        assert_eq!(parse_pinned_kernel("# pinned_kernel=6.12.1_1\n"), None);
        assert_eq!(parse_pinned_kernel("pinned_kernel=\n"), None);
        assert_eq!(parse_pinned_kernel("pinned_kernel=auto\n"), None);
        assert_eq!(parse_pinned_kernel("pinned_kernel = \"AUTO\"\n"), None);
    }

    #[test]
    fn selects_scxctl_subcommand_for_sched_ext_state() {
        assert_eq!(scxctl_subcommand_for_state("enabled"), "switch");
        assert_eq!(scxctl_subcommand_for_state("enabled\n"), "switch");
        assert_eq!(scxctl_subcommand_for_state("disabled"), "start");
        assert_eq!(scxctl_subcommand_for_state("unsupported"), "start");
        assert_eq!(scxctl_subcommand_for_state(""), "start");
    }

    #[test]
    fn parses_xbps_owner_pkg_from_query_output() {
        assert_eq!(
            parse_xbps_owner_pkg("linux6.18-6.18.68_1: /boot/vmlinuz-6.18.68_1\n").as_deref(),
            Some("linux6.18")
        );
        assert_eq!(
            parse_xbps_owner_pkg("linux-mainline-7.3.0_1: /boot/vmlinuz-7.3.0_1 (regular file)\n")
                .as_deref(),
            Some("linux-mainline")
        );
        assert_eq!(parse_xbps_owner_pkg(""), None);
        assert_eq!(parse_xbps_owner_pkg("not-a-valid-line"), None);
    }

    #[test]
    fn parses_pacman_available_kernels_and_deduplicates_repos() {
        let sample = r#"
cachyos-v3/linux-cachyos 6.13.2-2 [installed]
    The Linux BORE + Cachy Sauce Kernel by CachyOS with other patches and improvements
cachyos/linux-cachyos 6.13.2-2 [installed]
    The Linux BORE + Cachy Sauce Kernel by CachyOS (generic repo)
cachyos-v3/linux-cachyos-headers 6.13.2-2 [installed]
    Headers and scripts for building modules for the Linux BORE + Cachy Sauce Kernel
cachyos-v3/linux-cachyos-nvidia-open 6.13.2-2
    nvidia open kernel modules for linux-cachyos
cachyos-v3/linux-cachyos-zfs 6.13.2-2
    zfs module for linux-cachyos
cachyos-v3/linux-cachyos-lts 6.12.15-2
    The LTS CachyOS kernel
cachyos-v3/linux-cachyos-lts-headers 6.12.15-2
    Headers for LTS CachyOS kernel
core/linux-lts 6.12.15-1
    The LTS Linux kernel and modules
"#;
        let parsed = parse_pacman_available_kernels(sample);
        assert_eq!(parsed.len(), 3);

        assert_eq!(parsed[0].package, "linux-cachyos");
        assert_eq!(parsed[0].version, "6.13.2-2");
        assert!(parsed[0].installed);
        assert!(parsed[0].description.contains("with other patches"));
        assert_eq!(
            parsed[0].headers_package.as_deref(),
            Some("linux-cachyos-headers")
        );
        assert_eq!(parsed[0].sched_ext_hint, Some(true));

        assert_eq!(parsed[1].package, "linux-cachyos-lts");
        assert_eq!(
            parsed[1].headers_package.as_deref(),
            Some("linux-cachyos-lts-headers")
        );

        assert_eq!(parsed[2].package, "linux-lts");
        assert_eq!(parsed[2].headers_package, None);
    }

    #[test]
    fn infers_cachyos_lts_before_cachyos() {
        let empty = HashMap::new();
        assert_eq!(
            infer_package_name("6.12.15-2-cachyos-lts", false, &empty).as_deref(),
            Some("linux-cachyos-lts")
        );
        assert_eq!(
            infer_package_name("6.13.2-1-cachyos", false, &empty).as_deref(),
            Some("linux-cachyos")
        );
    }

    #[test]
    fn parses_xbps_available_kernels() {
        let sample = r#"
[*] linux6.18-6.18.68_1           Linux kernel and modules (6.18 series)
[*] linux6.18-headers-6.18.68_1   Linux kernel and modules (6.18 series) - headers
[-] linux7.3-7.3.0_1              Linux kernel and modules (7.3 series)
[-] linux7.3-headers-7.3.0_1      Linux kernel and modules (7.3 series) - headers
[-] linux6.12-6.12.22_1           Linux kernel and modules (6.12 series)
[-] linux-mainline-7.3_1          Linux kernel meta package (mainline)
[-] linux-mainline-headers-7.3_1  Linux kernel headers meta package (mainline)
[-] linux-firmware-20260101_1     Binary firmware blobs for the Linux kernel
[-] linux-pam-1.6.1_1             Pluggable Authentication Modules
"#;
        let parsed = parse_xbps_available_kernels(sample);
        assert_eq!(parsed.len(), 4);

        assert_eq!(parsed[0].package, "linux7.3");
        assert_eq!(parsed[0].version, "7.3.0_1");
        assert_eq!(
            parsed[0].headers_package.as_deref(),
            Some("linux7.3-headers")
        );
        assert_eq!(parsed[0].sched_ext_hint, Some(true));
        assert!(!parsed[0].installed);

        let mainline = parsed
            .iter()
            .find(|k| k.package == "linux-mainline")
            .unwrap();
        assert_eq!(mainline.sched_ext_hint, Some(true));
        assert_eq!(
            mainline.headers_package.as_deref(),
            Some("linux-mainline-headers")
        );

        let k618 = parsed.iter().find(|k| k.package == "linux6.18").unwrap();
        assert!(k618.installed);
        assert_eq!(k618.sched_ext_hint, Some(false));
        assert_eq!(k618.headers_package.as_deref(), Some("linux6.18-headers"));

        let k612 = parsed.iter().find(|k| k.package == "linux6.12").unwrap();
        assert_eq!(k612.sched_ext_hint, Some(false));
        assert_eq!(k612.headers_package, None);
    }

    #[test]
    fn parses_df_boot_space() {
        let sample =
            "   1B-blocks      Used     Avail Mounted on\n  1071644672 245678080 825966592 /boot\n";
        let info = parse_df_boot_space(sample).unwrap();
        assert_eq!(info.mount_point, "/boot");
        assert_eq!(info.total_bytes, 1_071_644_672);
        assert_eq!(info.used_bytes, 245_678_080);
        assert_eq!(info.avail_bytes, 825_966_592);

        assert_eq!(
            parse_df_boot_space("1B-blocks Used Avail Mounted on\n"),
            None
        );
    }

    #[test]
    fn parses_and_categorizes_kernel_cmdline() {
        let cmdline = r#"root=UUID=abc quiet nvidia-drm.modeset=1 i8042.nopnp rd.luks.name=xyz=cryptroot preempt=full custom.opt="hello world""#;
        let params = parse_kernel_cmdline(cmdline);
        assert_eq!(params.len(), 7);

        assert_eq!(params[0].key, "root");
        assert_eq!(params[0].value.as_deref(), Some("UUID=abc"));
        assert_eq!(params[0].category, "Boot");

        assert_eq!(params[1].key, "quiet");
        assert_eq!(params[1].value, None);
        assert_eq!(params[1].category, "Boot");

        assert_eq!(params[2].category, "Graphics");
        assert_eq!(params[3].category, "Input");
        assert_eq!(params[4].category, "Security / LUKS");
        assert_eq!(params[5].category, "Scheduler");

        assert_eq!(params[6].key, "custom.opt");
        assert_eq!(params[6].value.as_deref(), Some("\"hello world\""));
        assert_eq!(params[6].category, "Other");
    }

    #[test]
    fn validates_kernel_versions_strictly() {
        assert!(validate_kernel_version("7.3.0_1").is_ok());
        assert!(validate_kernel_version("6.18.68_1").is_ok());
        assert!(validate_kernel_version("6.13.2-1-cachyos").is_ok());
        assert!(validate_kernel_version("6.12.1+git1").is_ok());

        assert!(validate_kernel_version("").is_err());
        assert!(validate_kernel_version(" 6.18.68_1").is_err());
        assert!(validate_kernel_version("-rf").is_err());
        assert!(validate_kernel_version("../etc/passwd").is_err());
        assert!(validate_kernel_version("6.18..1").is_err());
        assert!(validate_kernel_version("6.18/1").is_err());
        assert!(validate_kernel_version("6.18.1;rm -rf /").is_err());
        assert!(validate_kernel_version("linux6.18").is_err());
    }

    #[test]
    fn remove_kernel_version_rejects_running_kernel() {
        let err = remove_kernel_version("7.3.0_1", "7.3.0_1").unwrap_err();
        assert!(err.to_string().contains("currently running kernel"));
    }

    #[test]
    fn scx_mode_formatting_and_all_variants() {
        assert_eq!(ScxMode::ALL.len(), 5);
        assert_eq!(ScxMode::Auto.label(), "Auto");
        assert_eq!(ScxMode::Auto.cli_arg(), "auto");
        assert_eq!(ScxMode::Gaming.label(), "Gaming");
        assert_eq!(ScxMode::Gaming.cli_arg(), "gaming");
        assert_eq!(ScxMode::LowLatency.label(), "Low Latency");
        assert_eq!(ScxMode::LowLatency.cli_arg(), "lowlatency");
        assert_eq!(ScxMode::PowerSave.label(), "Power Save");
        assert_eq!(ScxMode::PowerSave.cli_arg(), "powersave");
        assert_eq!(ScxMode::Server.label(), "Server");
        assert_eq!(ScxMode::Server.cli_arg(), "server");
        for mode in ScxMode::ALL {
            assert!(!mode.description().is_empty());
        }
    }
}
