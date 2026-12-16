//! Multi-source package management service layer.
//!
//! Supports XBPS (Void / Conchy OS), `xbps-src` (`conchy-dev` + local templates),
//! Flatpak, Pacman (Arch / CachyOS), Cargo (`cargo install`), and Firmware.
//!
//! All CLI parsers are pure functions so they can be thoroughly unit-tested
//! without invoking external package managers.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// Supported package sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PackageSource {
    Xbps,
    XbpsSrc,
    Flatpak,
    Pacman,
    Cargo,
    Firmware,
}

impl PackageSource {
    pub const ALL: &'static [PackageSource] = &[
        PackageSource::Xbps,
        PackageSource::XbpsSrc,
        PackageSource::Flatpak,
        PackageSource::Pacman,
        PackageSource::Cargo,
        PackageSource::Firmware,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Xbps => "XBPS",
            Self::XbpsSrc => "xbps-src",
            Self::Flatpak => "Flatpak",
            Self::Pacman => "Pacman",
            Self::Cargo => "Cargo",
            Self::Firmware => "Firmware",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Xbps => "xbps",
            Self::XbpsSrc => "xbps-src",
            Self::Flatpak => "flatpak",
            Self::Pacman => "pacman",
            Self::Cargo => "cargo",
            Self::Firmware => "firmware",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.to_ascii_lowercase().as_str() {
            "xbps" => Some(Self::Xbps),
            "xbps-src" => Some(Self::XbpsSrc),
            "flatpak" | "flatpak-user" | "flatpak-system" => Some(Self::Flatpak),
            "pacman" => Some(Self::Pacman),
            "cargo" => Some(Self::Cargo),
            "firmware" | "fwupd" => Some(Self::Firmware),
            _ => None,
        }
    }
}

/// Why a package was installed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InstallReason {
    Explicit,
    Dependency,
    #[default]
    Unknown,
}

/// Safety classification for removing a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemovalSafety {
    /// Critical OS package or directly required by one.
    ProtectedCore(String),
    /// Other installed non-core packages depend on this package.
    RequiredBy(Vec<String>),
    /// Auto-installed dependency with no reverse dependencies.
    Orphan,
    /// Explicitly installed package / app with no reverse dependencies.
    SafeToRemove,
    /// Package is not currently installed (remote search result).
    NotInstalled,
}

impl RemovalSafety {
    pub fn is_safe(&self) -> bool {
        matches!(self, Self::Orphan | Self::SafeToRemove)
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            Self::ProtectedCore(_) => "CORE",
            Self::RequiredBy(_) => "IN USE",
            Self::Orphan => "ORPHAN",
            Self::SafeToRemove => "SAFE",
            Self::NotInstalled => "REMOTE",
        }
    }

    pub fn explanation(&self) -> String {
        match self {
            Self::ProtectedCore(reason) => format!("Protected core package: {reason}"),
            Self::RequiredBy(deps) => {
                if deps.len() <= 4 {
                    format!("Required by: {}", deps.join(", "))
                } else {
                    format!(
                        "Required by {} packages: {}, …",
                        deps.len(),
                        deps[..4].join(", ")
                    )
                }
            }
            Self::Orphan => {
                "Auto-installed dependency no longer required by any installed package.".to_string()
            }
            Self::SafeToRemove => "No other installed packages depend on this package.".to_string(),
            Self::NotInstalled => "Not installed locally.".to_string(),
        }
    }
}

/// Compact summary row for a package across any source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSummary {
    pub source: PackageSource,
    pub name: String,
    pub version: String,
    pub description: String,
    pub installed: bool,
    pub installed_size_bytes: u64,
    pub reason: InstallReason,
    pub orphan: bool,
    pub held: bool,
    pub repository: Option<String>,
    pub update_to: Option<String>,
    pub ref_id: Option<String>,
}

/// Full metadata and dependency inspection for a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDetail {
    pub summary: PackageSummary,
    pub download_size_bytes: Option<u64>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub install_date: Option<String>,
    pub maintainer: Option<String>,
    pub architecture: Option<String>,
    pub dependencies: Vec<String>,
    pub required_by: Vec<String>,
    pub safety: RemovalSafety,
    pub notes: Vec<String>,
}

/// Parsed fields from an `xbps-src` `template` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XbpsTemplateInfo {
    pub pkgname: String,
    pub version: String,
    pub revision: Option<String>,
    pub short_desc: String,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub maintainer: Option<String>,
    pub depends: Vec<String>,
    pub commit: Option<String>,
}

impl XbpsTemplateInfo {
    pub fn full_version(&self) -> String {
        match &self.revision {
            Some(rev) if !rev.is_empty() => format!("{}_{}", self.version, rev),
            _ => self.version.clone(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct ConchyDevOverrides {
    #[serde(default)]
    overrides: BTreeMap<String, ConchyDevOverrideRecord>,
}

#[derive(Debug, Clone, Deserialize)]
struct ConchyDevOverrideRecord {
    component: String,
    #[serde(default)]
    source_dir: Option<PathBuf>,
    #[serde(default)]
    version: String,
    #[serde(default)]
    git_commit: String,
    #[serde(default)]
    dirty: bool,
    #[serde(default)]
    built_at: String,
}

const PROTECTED_CORE_PACKAGES: &[&str] = &[
    "base-system",
    "base-minimal",
    "conchy-base",
    "glibc",
    "linux",
    "linux-mainline",
    "runit",
    "runit-void",
    "dracut",
    "cryptsetup",
    "limine",
    "btrfs-progs",
    "eudev",
    "dbus",
    "elogind",
    "networkmanager",
    "xbps",
    "pacman",
    "systemd",
    "base",
];

/// Returns true if the package name is a protected core OS package.
pub fn is_protected_core_package(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    if PROTECTED_CORE_PACKAGES.contains(&low.as_str()) {
        return true;
    }
    low.starts_with("linux6.") || low.starts_with("linux7.")
}

/// Classify whether a package can be safely removed.
pub fn classify_removal_safety(
    source: PackageSource,
    name: &str,
    installed: bool,
    orphan: bool,
    required_by: &[String],
) -> RemovalSafety {
    if !installed {
        return RemovalSafety::NotInstalled;
    }
    if source == PackageSource::Firmware {
        return RemovalSafety::ProtectedCore(
            "System firmware cannot be removed via package manager".to_string(),
        );
    }
    if is_protected_core_package(name) {
        return RemovalSafety::ProtectedCore(format!("{name} is an essential core system package"));
    }
    if let Some(core_parent) = required_by.iter().find(|r| is_protected_core_package(r)) {
        return RemovalSafety::ProtectedCore(format!(
            "Directly required by core package {core_parent}"
        ));
    }
    if !required_by.is_empty() {
        return RemovalSafety::RequiredBy(required_by.to_vec());
    }
    if orphan {
        return RemovalSafety::Orphan;
    }
    RemovalSafety::SafeToRemove
}

/// Validate a package name before passing it to any external CLI tool.
///
/// Allows ASCII alphanumerics plus `.`, `_`, `+`, `-`, `@`, `:`, `/`.
/// Rejects empty strings, leading `-` or `/`, `..` path traversal,
/// whitespace, control characters, and shell metacharacters.
pub fn validate_package_name(name: &str) -> Result<()> {
    if name.is_empty() {
        bail!("package name must not be empty");
    }
    if name.starts_with('-') {
        bail!("package name must not start with '-': {name}");
    }
    if name.starts_with('/') {
        bail!("package name must not start with '/': {name}");
    }
    if name.contains("..") {
        bail!("package name must not contain '..': {name}");
    }
    if !name.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-' | b'@' | b':' | b'/')
    }) {
        bail!("package name contains disallowed characters: {name}");
    }
    Ok(())
}

/// Format a byte count into a compact human-readable string.
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MIB {
        format!("{:.1} KiB", bytes as f64 / KIB)
    } else if (bytes as f64) < GIB {
        format!("{:.1} MiB", bytes as f64 / MIB)
    } else {
        format!("{:.2} GiB", bytes as f64 / GIB)
    }
}

/// Parse human-readable sizes such as `12MB`, `450KB`, `1.2GB`, `512B`, `42 MiB`, `1.5 GiB`.
pub fn parse_human_size(raw: &str) -> u64 {
    let trimmed = raw.trim().replace(',', "");
    if trimmed.is_empty() {
        return 0;
    }

    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let (num_part, unit_part) = trimmed.split_at(split_idx);
    let Ok(val) = num_part.trim().parse::<f64>() else {
        return 0;
    };
    if !val.is_finite() || val < 0.0 {
        return 0;
    }

    // Handle trailing non-unit words like "12.3 MB (installed)" and
    // non-ASCII / '?' separators produced by GLib under LC_ALL=C (e.g. "23.0?MB").
    let unit = unit_part
        .trim_start_matches(|c: char| !c.is_ascii_alphabetic())
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    let mult: f64 = match unit.as_str() {
        "" | "b" | "bytes" | "byte" => 1.0,
        "k" | "kb" => 1_000.0,
        "kib" => 1024.0,
        "m" | "mb" => 1_000_000.0,
        "mib" => 1024.0 * 1024.0,
        "g" | "gb" => 1_000_000_000.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" => 1_000_000_000_000.0,
        "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };

    (val * mult).round() as u64
}

/// Split an XBPS `pkgver` string (e.g. `linux6.18-6.18.67_1`) into `(name, version)`.
pub fn split_xbps_pkgver(pkgver: &str) -> (&str, &str) {
    let trimmed = pkgver.trim();
    match trimmed.rfind('-') {
        Some(idx) if idx > 0 => (&trimmed[..idx], &trimmed[idx + 1..]),
        _ => (trimmed, ""),
    }
}

/// Strip version constraints or XBPS `pkgver` suffixes from a dependency entry
/// so callers get a clean package name suitable for drill-down inspection.
pub fn strip_dep_constraint(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Strip optional pacman ": description" suffix first.
    let before_colon = trimmed.split(':').next().unwrap_or(trimmed).trim();

    // Strip comparison operators: >=, <=, ==, !=, >, <, =
    let op_idx = before_colon.find(['>', '<', '=', '!']);
    let candidate = match op_idx {
        Some(idx) => before_colon[..idx].trim(),
        None => before_colon,
    };

    // If this looks like an XBPS pkgver (`name-1.2.3_1`), strip the `-<ver>_<rev>` suffix.
    if let Some(dash) = candidate.rfind('-') {
        let ver = &candidate[dash + 1..];
        let starts_digit = ver.as_bytes().first().is_some_and(u8::is_ascii_digit);
        let has_rev = ver
            .rfind('_')
            .is_some_and(|u| u + 1 < ver.len() && ver[u + 1..].bytes().all(|b| b.is_ascii_digit()));
        if dash > 0 && starts_digit && has_rev {
            return candidate[..dash].to_string();
        }
    }

    candidate.to_string()
}

/// Detect which package sources are available on the current system.
pub fn detect_available_sources() -> Vec<PackageSource> {
    let mut sources = Vec::new();
    if command_exists("xbps-query") {
        sources.push(PackageSource::Xbps);
    }
    if command_exists("conchy-dev") || find_local_srcpkgs_dir().is_some() {
        sources.push(PackageSource::XbpsSrc);
    }
    if command_exists("flatpak") {
        sources.push(PackageSource::Flatpak);
    }
    if command_exists("pacman") {
        sources.push(PackageSource::Pacman);
    }
    if command_exists("cargo") {
        sources.push(PackageSource::Cargo);
    }
    if command_exists("fwupdmgr") {
        sources.push(PackageSource::Firmware);
    }
    sources
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_var).any(|dir| {
        let full = dir.join(bin);
        full.is_file()
    })
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

fn find_local_srcpkgs_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for env_key in ["CONCHY_PACKAGES_DIR", "CONCHY_DEV_PACKAGES_DIR"] {
        if let Some(val) = env::var_os(env_key) {
            let p = PathBuf::from(val);
            if p.file_name().is_some_and(|n| n == "srcpkgs") {
                candidates.push(p);
            } else {
                candidates.push(p.join("srcpkgs"));
            }
        }
    }
    if let Some(home) = home_dir() {
        candidates.push(home.join("src/conchy/conchy-packages/srcpkgs"));
        candidates.push(home.join("Projects/my-linux/conchy-packages/srcpkgs"));
    }
    candidates.into_iter().find(|p| p.is_dir())
}

fn overrides_json_path() -> PathBuf {
    env::var_os("CONCHY_DEV_STATE_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/lib/conchy-dev/overrides.json"))
}

fn run_capture(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .with_context(|| format!("failed to execute {program}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if stderr.is_empty() {
            bail!("{program} exited with {}", out.status);
        }
        bail!("{program} failed: {stderr}");
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_action(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .with_context(|| format!("failed to execute {program}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        let msg = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("{program} exited with {}", out.status)
        };
        bail!("{msg}");
    }
    if !stdout.is_empty() {
        Ok(stdout)
    } else if !stderr.is_empty() {
        Ok(stderr)
    } else {
        Ok(format!("{program} completed successfully."))
    }
}

// ---------------------------------------------------------------------------
// Pure Parsers: XBPS
// ---------------------------------------------------------------------------

/// Parse `xbps-query -p pkgver,short_desc,installed_size,automatic-install,hold -s ""` output.
pub fn parse_xbps_installed_props(output: &str, orphans: &HashSet<String>) -> Vec<PackageSummary> {
    let mut results = Vec::new();
    let mut pkgver: Option<String> = None;
    let mut short_desc = String::new();
    let mut installed_size_bytes: u64 = 0;
    let mut automatic = false;
    let mut held = false;

    let flush = |results: &mut Vec<PackageSummary>,
                 pkgver: &mut Option<String>,
                 short_desc: &mut String,
                 installed_size_bytes: &mut u64,
                 automatic: &mut bool,
                 held: &mut bool| {
        if let Some(pv) = pkgver.take() {
            let (name, version) = split_xbps_pkgver(&pv);
            if !name.is_empty() {
                let orphan = orphans.contains(name);
                results.push(PackageSummary {
                    source: PackageSource::Xbps,
                    name: name.to_string(),
                    version: version.to_string(),
                    description: std::mem::take(short_desc),
                    installed: true,
                    installed_size_bytes: *installed_size_bytes,
                    reason: if *automatic {
                        InstallReason::Dependency
                    } else {
                        InstallReason::Explicit
                    },
                    orphan,
                    held: *held,
                    repository: None,
                    update_to: None,
                    ref_id: None,
                });
            }
        }
        short_desc.clear();
        *installed_size_bytes = 0;
        *automatic = false;
        *held = false;
    };

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(
                &mut results,
                &mut pkgver,
                &mut short_desc,
                &mut installed_size_bytes,
                &mut automatic,
                &mut held,
            );
            continue;
        }
        let Some((key, val)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        if val.is_empty() {
            // Package header line like `base-system-0.114_2:` in multi-package output.
            if pkgver.is_some() {
                flush(
                    &mut results,
                    &mut pkgver,
                    &mut short_desc,
                    &mut installed_size_bytes,
                    &mut automatic,
                    &mut held,
                );
            }
            continue;
        }
        match key {
            "pkgver" => {
                if pkgver.is_some() {
                    flush(
                        &mut results,
                        &mut pkgver,
                        &mut short_desc,
                        &mut installed_size_bytes,
                        &mut automatic,
                        &mut held,
                    );
                }
                pkgver = Some(val.to_string());
            }
            "short_desc" => short_desc = val.to_string(),
            "installed_size" => installed_size_bytes = parse_human_size(val),
            "automatic-install" => automatic = val.eq_ignore_ascii_case("yes"),
            "hold" => held = val.eq_ignore_ascii_case("yes"),
            _ => {}
        }
    }

    flush(
        &mut results,
        &mut pkgver,
        &mut short_desc,
        &mut installed_size_bytes,
        &mut automatic,
        &mut held,
    );
    results
}

/// Parse `xbps-query -p installed_size -s ""` output (`<pkgver>: <human_size>`)
/// into a map of package name -> installed size in bytes.
pub fn parse_xbps_size_map(output: &str) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((pkgver, size_str)) = trimmed.split_once(':') else {
            continue;
        };
        let (name, _) = split_xbps_pkgver(pkgver);
        if !name.is_empty() {
            map.insert(name.to_string(), parse_human_size(size_str));
        }
    }
    map
}

/// Parse line-delimited `<pkgver>` output (e.g. `xbps-query -m`, `-H`, `-O`)
/// into a set of package names.
pub fn parse_xbps_pkgver_set(output: &str) -> HashSet<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|pv| split_xbps_pkgver(pv).0.to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// Combine `xbps-query -l` with `-p installed_size -s ""`, `-m` (explicit),
/// `-H` (held), and `-O` (orphans) into rich `PackageSummary` rows.
pub fn parse_xbps_installed_list(
    list_output: &str,
    sizes: &HashMap<String, u64>,
    explicit: &HashSet<String>,
    held_set: &HashSet<String>,
    orphans: &HashSet<String>,
) -> Vec<PackageSummary> {
    let mut results = Vec::new();
    for line in list_output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(3, char::is_whitespace);
        let Some(state) = parts.next() else {
            continue;
        };
        let rest = trimmed[state.len()..].trim_start();
        let (pkgver, desc) = match rest.find(char::is_whitespace) {
            Some(idx) => (&rest[..idx], rest[idx..].trim()),
            None => (rest, ""),
        };
        let (name, version) = split_xbps_pkgver(pkgver);
        if name.is_empty() {
            continue;
        }
        let installed_size_bytes = sizes.get(name).copied().unwrap_or(0);
        let orphan = orphans.contains(name);
        let held = held_set.contains(name);
        let reason = if explicit.contains(name) {
            InstallReason::Explicit
        } else {
            InstallReason::Dependency
        };
        results.push(PackageSummary {
            source: PackageSource::Xbps,
            name: name.to_string(),
            version: version.to_string(),
            description: desc.to_string(),
            installed: true,
            installed_size_bytes,
            reason,
            orphan,
            held,
            repository: None,
            update_to: None,
            ref_id: None,
        });
    }
    results
}

/// Fallback parser for `xbps-query -l`.
pub fn parse_xbps_list_fallback(output: &str, orphans: &HashSet<String>) -> Vec<PackageSummary> {
    let empty_sizes = HashMap::new();
    let empty_set = HashSet::new();
    let mut list = parse_xbps_installed_list(output, &empty_sizes, &empty_set, &empty_set, orphans);
    for pkg in &mut list {
        if !pkg.orphan {
            pkg.reason = InstallReason::Unknown;
        }
    }
    list
}

/// Parse `xbps-query -O` output into a set of orphan package names.
pub fn parse_xbps_orphans(output: &str) -> HashSet<String> {
    parse_xbps_pkgver_set(output)
}

/// Parse `xbps-query -Rs <query>` output.
pub fn parse_xbps_search(output: &str) -> Vec<PackageSummary> {
    let mut results = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let (installed, rest) = if let Some(r) = trimmed.strip_prefix("[*]") {
            (true, r.trim_start())
        } else if let Some(r) = trimmed.strip_prefix("[-]") {
            (false, r.trim_start())
        } else {
            continue;
        };
        let (pkgver, desc) = match rest.find(char::is_whitespace) {
            Some(idx) => (&rest[..idx], rest[idx..].trim()),
            None => (rest, ""),
        };
        let (name, version) = split_xbps_pkgver(pkgver);
        if name.is_empty() {
            continue;
        }
        results.push(PackageSummary {
            source: PackageSource::Xbps,
            name: name.to_string(),
            version: version.to_string(),
            description: desc.to_string(),
            installed,
            installed_size_bytes: 0,
            reason: InstallReason::Unknown,
            orphan: false,
            held: false,
            repository: None,
            update_to: None,
            ref_id: None,
        });
    }
    results
}

/// Parse `xbps-query -x` or `-X` dependency lists into clean package names.
pub fn parse_xbps_dep_list(output: &str) -> Vec<String> {
    let mut deps = Vec::new();
    let mut seen = HashSet::new();
    for line in output.lines() {
        let clean = strip_dep_constraint(line);
        if !clean.is_empty() && seen.insert(clean.clone()) {
            deps.push(clean);
        }
    }
    deps
}

/// Parse `xbps-query -S <pkg>` or `xbps-query -R <pkg>` detail output.
pub fn parse_xbps_detail(
    output: &str,
    installed: bool,
    dependencies: Vec<String>,
    required_by: Vec<String>,
    orphan: bool,
) -> Result<PackageDetail> {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    for line in output.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                fields.insert(key.to_string(), val.to_string());
            }
        }
    }

    let pkgver = fields
        .get("pkgver")
        .context("xbps-query output missing pkgver")?;
    let (name, version) = split_xbps_pkgver(pkgver);
    let automatic = fields
        .get("automatic-install")
        .is_some_and(|v| v.eq_ignore_ascii_case("yes"));
    let held = fields
        .get("hold")
        .is_some_and(|v| v.eq_ignore_ascii_case("yes"));
    let installed_size_bytes = fields
        .get("installed_size")
        .map(|s| parse_human_size(s))
        .unwrap_or(0);
    let download_size_bytes = fields.get("filename-size").map(|s| parse_human_size(s));

    let reason = if !installed {
        InstallReason::Unknown
    } else if automatic {
        InstallReason::Dependency
    } else {
        InstallReason::Explicit
    };

    let safety =
        classify_removal_safety(PackageSource::Xbps, name, installed, orphan, &required_by);

    Ok(PackageDetail {
        summary: PackageSummary {
            source: PackageSource::Xbps,
            name: name.to_string(),
            version: version.to_string(),
            description: fields.get("short_desc").cloned().unwrap_or_default(),
            installed,
            installed_size_bytes,
            reason,
            orphan,
            held,
            repository: fields.get("repository").cloned(),
            update_to: None,
            ref_id: None,
        },
        download_size_bytes,
        homepage: fields.get("homepage").cloned(),
        license: fields.get("license").cloned(),
        install_date: fields.get("install-date").cloned(),
        maintainer: fields.get("maintainer").cloned(),
        architecture: fields.get("architecture").cloned(),
        dependencies,
        required_by,
        safety,
        notes: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Pure Parsers: Pacman
// ---------------------------------------------------------------------------

fn parse_pacman_blocks(output: &str) -> Vec<BTreeMap<String, String>> {
    let mut blocks = Vec::new();
    let mut current: BTreeMap<String, String> = BTreeMap::new();
    let mut last_key: Option<String> = None;

    for line in output.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                blocks.push(std::mem::take(&mut current));
                last_key = None;
            }
            continue;
        }
        // Continuation lines start with whitespace and do not define a new key.
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(ref key) = last_key
                && let Some(existing) = current.get_mut(key)
            {
                existing.push(' ');
                existing.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            current.insert(key.clone(), val);
            last_key = Some(key);
        }
    }
    if !current.is_empty() {
        blocks.push(current);
    }
    blocks
}

fn parse_pacman_dep_field(raw: Option<&String>) -> Vec<String> {
    let Some(s) = raw else {
        return Vec::new();
    };
    if s.trim().eq_ignore_ascii_case("none") || s.trim().is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for tok in s.split_whitespace() {
        let clean = strip_dep_constraint(tok);
        if !clean.is_empty() && seen.insert(clean.clone()) {
            out.push(clean);
        }
    }
    out
}

/// Parse `pacman -Qi` output (all installed packages) combined with orphan set from `pacman -Qdtq`.
pub fn parse_pacman_qi_list(output: &str, orphans: &HashSet<String>) -> Vec<PackageSummary> {
    parse_pacman_blocks(output)
        .into_iter()
        .filter_map(|fields| {
            let name = fields.get("Name")?.trim().to_string();
            if name.is_empty() {
                return None;
            }
            let version = fields.get("Version").cloned().unwrap_or_default();
            let description = fields.get("Description").cloned().unwrap_or_default();
            let installed_size_bytes = fields
                .get("Installed Size")
                .map(|s| parse_human_size(s))
                .unwrap_or(0);
            let reason = match fields.get("Install Reason").map(String::as_str) {
                Some(r) if r.to_ascii_lowercase().contains("explicit") => InstallReason::Explicit,
                Some(r) if r.to_ascii_lowercase().contains("depend") => InstallReason::Dependency,
                _ => InstallReason::Unknown,
            };
            let orphan = orphans.contains(&name);
            let repository = fields
                .get("Repository")
                .or_else(|| fields.get("Installed From"))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"));
            Some(PackageSummary {
                source: PackageSource::Pacman,
                name,
                version,
                description,
                installed: true,
                installed_size_bytes,
                reason,
                orphan,
                held: false,
                repository,
                update_to: None,
                ref_id: None,
            })
        })
        .collect()
}

/// Parse `pacman -Qi <pkg>` or `pacman -Si <pkg>` into a `PackageDetail`.
pub fn parse_pacman_detail(output: &str, installed: bool, orphan: bool) -> Result<PackageDetail> {
    let fields = parse_pacman_blocks(output)
        .into_iter()
        .next()
        .context("pacman output was empty")?;
    let name = fields
        .get("Name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .context("pacman output missing Name")?;
    let version = fields.get("Version").cloned().unwrap_or_default();
    let description = fields.get("Description").cloned().unwrap_or_default();
    let installed_size_bytes = fields
        .get("Installed Size")
        .map(|s| parse_human_size(s))
        .unwrap_or(0);
    let download_size_bytes = fields.get("Download Size").map(|s| parse_human_size(s));
    let reason = if !installed {
        InstallReason::Unknown
    } else {
        match fields.get("Install Reason").map(String::as_str) {
            Some(r) if r.to_ascii_lowercase().contains("explicit") => InstallReason::Explicit,
            Some(r) if r.to_ascii_lowercase().contains("depend") => InstallReason::Dependency,
            _ => InstallReason::Unknown,
        }
    };
    let dependencies = parse_pacman_dep_field(fields.get("Depends On"));
    let required_by = parse_pacman_dep_field(fields.get("Required By"));
    let safety = classify_removal_safety(
        PackageSource::Pacman,
        &name,
        installed,
        orphan,
        &required_by,
    );

    let non_none = |key: &str| {
        fields
            .get(key)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
    };

    Ok(PackageDetail {
        summary: PackageSummary {
            source: PackageSource::Pacman,
            name,
            version,
            description,
            installed,
            installed_size_bytes,
            reason,
            orphan,
            held: false,
            repository: non_none("Repository").or_else(|| non_none("Installed From")),
            update_to: None,
            ref_id: None,
        },
        download_size_bytes,
        homepage: non_none("URL"),
        license: non_none("Licenses"),
        install_date: non_none("Install Date"),
        maintainer: non_none("Packager"),
        architecture: non_none("Architecture"),
        dependencies,
        required_by,
        safety,
        notes: Vec::new(),
    })
}

/// Parse `pacman -Ss <query>` output.
pub fn parse_pacman_search(output: &str) -> Vec<PackageSummary> {
    let mut results = Vec::new();
    let mut lines = output.lines().peekable();

    while let Some(header) = lines.next() {
        if header.trim().is_empty() || header.starts_with(' ') || header.starts_with('\t') {
            continue;
        }
        let mut tokens = header.split_whitespace();
        let Some(repo_name) = tokens.next() else {
            continue;
        };
        let Some((repo, name)) = repo_name.split_once('/') else {
            continue;
        };
        let version = tokens.next().unwrap_or("").to_string();
        let installed = header.contains("[installed");

        let description = match lines.peek() {
            Some(next) if next.starts_with(' ') || next.starts_with('\t') => {
                lines.next().unwrap_or("").trim().to_string()
            }
            _ => String::new(),
        };

        results.push(PackageSummary {
            source: PackageSource::Pacman,
            name: name.to_string(),
            version,
            description,
            installed,
            installed_size_bytes: 0,
            reason: InstallReason::Unknown,
            orphan: false,
            held: false,
            repository: Some(repo.to_string()),
            update_to: None,
            ref_id: None,
        });
    }
    results
}

// ---------------------------------------------------------------------------
// Pure Parsers: Flatpak
// ---------------------------------------------------------------------------

/// Parse `flatpak list --columns=application,version,size,origin,installation,description,branch,ref`.
pub fn parse_flatpak_list(output: &str) -> Vec<PackageSummary> {
    let mut results = Vec::new();
    for line in output.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let Some(app_id) = cols.first().map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            continue;
        };
        let version = cols.get(1).map(|s| s.trim()).unwrap_or("").to_string();
        let size = cols.get(2).map(|s| parse_human_size(s)).unwrap_or(0);
        let origin = cols
            .get(3)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(String::from);
        let installation = cols
            .get(4)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(String::from);
        let description = cols.get(5).map(|s| s.trim()).unwrap_or("").to_string();
        let ref_id = cols
            .get(7)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(String::from);

        let repository = match (origin, installation) {
            (Some(o), Some(inst)) => Some(format!("{o} ({inst})")),
            (Some(o), None) => Some(o),
            (None, Some(inst)) => Some(inst),
            (None, None) => None,
        };

        results.push(PackageSummary {
            source: PackageSource::Flatpak,
            name: app_id.to_string(),
            version,
            description,
            installed: true,
            installed_size_bytes: size,
            reason: InstallReason::Explicit,
            orphan: false,
            held: false,
            repository,
            update_to: None,
            ref_id,
        });
    }
    results
}

/// Parse `flatpak search --columns=application,version,remotes,description <query>`.
pub fn parse_flatpak_search(output: &str, installed_ids: &HashSet<String>) -> Vec<PackageSummary> {
    let mut results = Vec::new();
    for line in output.lines() {
        if line.trim().is_empty() || line.starts_with("No matches found") {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let Some(app_id) = cols.first().map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            continue;
        };
        let version = cols.get(1).map(|s| s.trim()).unwrap_or("").to_string();
        let remotes = cols
            .get(2)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(String::from);
        let description = cols.get(3).map(|s| s.trim()).unwrap_or("").to_string();
        let installed = installed_ids.contains(app_id);

        results.push(PackageSummary {
            source: PackageSource::Flatpak,
            name: app_id.to_string(),
            version,
            description,
            installed,
            installed_size_bytes: 0,
            reason: if installed {
                InstallReason::Explicit
            } else {
                InstallReason::Unknown
            },
            orphan: false,
            held: false,
            repository: remotes,
            update_to: None,
            ref_id: None,
        });
    }
    results
}

/// Find the first installed Flatpak ref matching `name` from `flatpak list --columns=ref` output.
///
/// Matches exact refs (`org.gnome.Platform/x86_64/50`), prefix refs (`org.gnome.Platform/...`),
/// or typed refs (`app/com.google.Chrome/x86_64/stable`, `runtime/org.gnome.Platform/x86_64/50`).
pub fn find_matching_flatpak_ref(refs_output: &str, name: &str) -> Option<String> {
    let target = name.trim();
    if target.is_empty() {
        return None;
    }
    let prefix = format!("{target}/");
    for line in refs_output.lines() {
        let r = line.trim();
        if r.is_empty() || r.eq_ignore_ascii_case("ref") {
            continue;
        }
        if r == target || r.starts_with(&prefix) {
            return Some(r.to_string());
        }
        let stripped = r
            .strip_prefix("app/")
            .or_else(|| r.strip_prefix("runtime/"))
            .unwrap_or(r);
        if stripped == target || stripped.starts_with(&prefix) {
            return Some(r.to_string());
        }
    }
    None
}

/// Extract the `Installation:` scope (`"user"` or `"system"`) from `flatpak info` output.
pub fn parse_flatpak_installation_scope(output: &str) -> Option<String> {
    for line in output.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim() == "Installation"
        {
            let val = v.trim();
            if !val.is_empty() {
                return Some(val.to_ascii_lowercase());
            }
        }
    }
    None
}

fn parse_flatpak_info_inner(output: &str, installed: bool) -> Result<PackageDetail> {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut header_desc: Option<String> = None;
    let mut header_seen = false;

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !header_seen && !trimmed.contains(':') {
            header_seen = true;
            if let Some((_, desc)) = trimmed.split_once(" - ") {
                header_desc = Some(desc.trim().to_string());
            } else {
                header_desc = Some(trimmed.to_string());
            }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            header_seen = true;
            let key = k.trim();
            let val = v.trim();
            if !key.is_empty() && !val.is_empty() {
                fields.insert(key.to_string(), val.to_string());
            }
        }
    }

    let id = fields
        .get("ID")
        .cloned()
        .context("flatpak info output missing ID")?;
    let version = fields.get("Version").cloned().unwrap_or_default();
    let installed_size_bytes = fields
        .get("Installed Size")
        .or_else(|| fields.get("Installed"))
        .map(|s| parse_human_size(s))
        .unwrap_or(0);
    let download_size_bytes = fields
        .get("Download Size")
        .or_else(|| fields.get("Download"))
        .map(|s| parse_human_size(s));
    let description = header_desc
        .or_else(|| fields.get("Name").cloned())
        .unwrap_or_default();

    let mut notes = Vec::new();
    if let Some(r) = fields.get("Ref") {
        notes.push(format!("Ref: {r}"));
    }
    if let Some(b) = fields.get("Branch") {
        notes.push(format!("Branch: {b}"));
    }
    if let Some(rt) = fields.get("Runtime") {
        notes.push(format!("Runtime: {rt}"));
    }
    if let Some(scope) = fields.get("Installation") {
        notes.push(format!("Scope: {scope}"));
    }
    if let Some(commit) = fields.get("Commit") {
        let short = &commit[..commit.len().min(12)];
        notes.push(format!("Commit: {short}"));
    }

    // Keep full runtime ref (e.g. `org.gnome.Platform/x86_64/50`) so drilling into
    // a Flatpak runtime does not hit "Multiple branches" errors.
    let dependencies = fields
        .get("Runtime")
        .map(|rt| vec![rt.clone()])
        .unwrap_or_default();

    let repository = match (fields.get("Origin"), fields.get("Installation")) {
        (Some(o), Some(inst)) => Some(format!("{o} ({inst})")),
        (Some(o), None) => Some(o.clone()),
        (None, Some(inst)) => Some(inst.clone()),
        (None, None) => None,
    };

    let safety = classify_removal_safety(PackageSource::Flatpak, &id, installed, false, &[]);

    Ok(PackageDetail {
        summary: PackageSummary {
            source: PackageSource::Flatpak,
            name: id,
            version,
            description,
            installed,
            installed_size_bytes,
            reason: if installed {
                InstallReason::Explicit
            } else {
                InstallReason::Unknown
            },
            orphan: false,
            held: false,
            repository,
            update_to: None,
            ref_id: fields.get("Ref").cloned(),
        },
        download_size_bytes,
        homepage: None,
        license: fields.get("License").cloned(),
        install_date: None,
        maintainer: None,
        architecture: fields.get("Arch").cloned(),
        dependencies,
        required_by: Vec::new(),
        safety,
        notes,
    })
}

/// Parse `flatpak info <app_id>` output into a `PackageDetail`.
pub fn parse_flatpak_info(output: &str) -> Result<PackageDetail> {
    parse_flatpak_info_inner(output, true)
}

/// Parse `flatpak remote-info <remote> <app_id>` output into an uninstalled `PackageDetail`.
pub fn parse_flatpak_remote_info(output: &str) -> Result<PackageDetail> {
    parse_flatpak_info_inner(output, false)
}

// ---------------------------------------------------------------------------
// Pure Parsers: xbps-src templates
// ---------------------------------------------------------------------------

/// Parse key metadata from an `xbps-src` shell `template` file.
pub fn parse_xbps_template(content: &str) -> Option<XbpsTemplateInfo> {
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let lines: Vec<&str> = content.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i].trim();
        i += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Stop parsing top-level metadata once function bodies begin.
        if line.ends_with("() {") || line.ends_with("(){") {
            break;
        }
        let Some((key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        let raw_val = raw_val.trim();
        let val = if let Some(rest) = raw_val.strip_prefix('"') {
            if let Some(end) = rest.find('"') {
                rest[..end].to_string()
            } else {
                let mut acc = rest.to_string();
                while i < lines.len() {
                    let next = lines[i];
                    i += 1;
                    if let Some(end) = next.find('"') {
                        acc.push(' ');
                        acc.push_str(next[..end].trim());
                        break;
                    }
                    acc.push(' ');
                    acc.push_str(next.trim());
                }
                acc
            }
        } else if let Some(rest) = raw_val.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or("").to_string()
        } else {
            raw_val.split('#').next().unwrap_or("").trim().to_string()
        };

        vars.insert(key.to_string(), val);
    }

    let pkgname = vars.get("pkgname")?.trim().to_string();
    if pkgname.is_empty() {
        return None;
    }
    let version = vars.get("version").cloned().unwrap_or_default();
    let revision = vars.get("revision").cloned().filter(|s| !s.is_empty());
    let short_desc = vars.get("short_desc").cloned().unwrap_or_default();
    let homepage = vars.get("homepage").cloned().filter(|s| !s.is_empty());
    let license = vars.get("license").cloned().filter(|s| !s.is_empty());
    let maintainer = vars.get("maintainer").cloned().filter(|s| !s.is_empty());
    let commit = vars.get("_commit").cloned().filter(|s| !s.is_empty());

    let depends = vars
        .get("depends")
        .map(|s| {
            s.split_whitespace()
                .map(strip_dep_constraint)
                .filter(|d| !d.is_empty())
                .collect()
        })
        .unwrap_or_default();

    Some(XbpsTemplateInfo {
        pkgname,
        version,
        revision,
        short_desc,
        homepage,
        license,
        maintainer,
        depends,
        commit,
    })
}

// ---------------------------------------------------------------------------
// Pure Parsers: Cargo
// ---------------------------------------------------------------------------

/// Parse `cargo install --list` output into `(crate_name, version, binaries)`.
pub fn parse_cargo_install_list(output: &str) -> Vec<(String, String, Vec<String>)> {
    let mut results: Vec<(String, String, Vec<String>)> = Vec::new();
    for line in output.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = results.last_mut() {
                last.2.push(line.trim().to_string());
            }
            continue;
        }
        let header = line.trim_end_matches(':').trim();
        let mut parts = header.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        let version = parts
            .next()
            .unwrap_or("")
            .trim_start_matches('v')
            .to_string();
        results.push((name.to_string(), version, Vec::new()));
    }
    results
}

fn cargo_bin_dir() -> Option<PathBuf> {
    if let Some(cargo_home) = env::var_os("CARGO_HOME") {
        return Some(PathBuf::from(cargo_home).join("bin"));
    }
    home_dir().map(|h| h.join(".cargo/bin"))
}

fn cargo_binaries_size(binaries: &[String]) -> u64 {
    let Some(bin_dir) = cargo_bin_dir() else {
        return 0;
    };
    binaries
        .iter()
        .filter_map(|b| fs::metadata(bin_dir.join(b)).ok())
        .map(|m| m.len())
        .sum()
}

// ---------------------------------------------------------------------------
// Backend Listing / Searching / Inspection
// ---------------------------------------------------------------------------

fn list_xbps_installed() -> Vec<PackageSummary> {
    let Ok(list_out) = run_capture("xbps-query", &["-l"]) else {
        return Vec::new();
    };
    let sizes = run_capture("xbps-query", &["-p", "installed_size", "-s", ""])
        .map(|o| parse_xbps_size_map(&o))
        .unwrap_or_default();
    let explicit = run_capture("xbps-query", &["-m"])
        .map(|o| parse_xbps_pkgver_set(&o))
        .unwrap_or_default();
    let held = run_capture("xbps-query", &["-H"])
        .map(|o| parse_xbps_pkgver_set(&o))
        .unwrap_or_default();
    let orphans = run_capture("xbps-query", &["-O"])
        .map(|o| parse_xbps_orphans(&o))
        .unwrap_or_default();

    parse_xbps_installed_list(&list_out, &sizes, &explicit, &held, &orphans)
}

fn list_pacman_installed() -> Vec<PackageSummary> {
    let orphans: HashSet<String> = run_capture("pacman", &["-Qdtq"])
        .map(|o| {
            o.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();

    run_capture("pacman", &["-Qi"])
        .map(|o| parse_pacman_qi_list(&o, &orphans))
        .unwrap_or_default()
}

fn list_flatpak_installed() -> Vec<PackageSummary> {
    run_capture(
        "flatpak",
        &[
            "list",
            "--columns=application,version,size,origin,installation,description,branch,ref",
        ],
    )
    .map(|o| parse_flatpak_list(&o))
    .unwrap_or_default()
}

fn read_conchy_dev_overrides() -> BTreeMap<String, ConchyDevOverrideRecord> {
    let path = overrides_json_path();
    let Ok(bytes) = fs::read(&path) else {
        return BTreeMap::new();
    };
    serde_json::from_slice::<ConchyDevOverrides>(&bytes)
        .map(|s| s.overrides)
        .unwrap_or_default()
}

fn scan_local_templates(srcpkgs_dir: &Path) -> BTreeMap<String, (PathBuf, XbpsTemplateInfo)> {
    let mut map = BTreeMap::new();
    let Ok(entries) = fs::read_dir(srcpkgs_dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let tpl_path = entry.path().join("template");
        if !tpl_path.is_file() {
            continue;
        }
        if let Ok(content) = fs::read_to_string(&tpl_path)
            && let Some(info) = parse_xbps_template(&content)
        {
            map.insert(info.pkgname.clone(), (tpl_path, info));
        }
    }
    map
}

fn list_xbps_src() -> Vec<PackageSummary> {
    let overrides = read_conchy_dev_overrides();
    let templates = find_local_srcpkgs_dir()
        .map(|d| scan_local_templates(&d))
        .unwrap_or_default();

    let mut seen = HashSet::new();
    let mut results = Vec::new();

    for (name, (_path, tpl)) in &templates {
        seen.insert(name.clone());
        let ov = overrides.get(name);
        let installed = ov.is_some();
        let version = ov
            .map(|o| o.version.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| tpl.full_version());
        let repo = if installed { "override" } else { "local" };
        results.push(PackageSummary {
            source: PackageSource::XbpsSrc,
            name: name.clone(),
            version,
            description: tpl.short_desc.clone(),
            installed,
            installed_size_bytes: 0,
            reason: if installed {
                InstallReason::Explicit
            } else {
                InstallReason::Unknown
            },
            orphan: false,
            held: false,
            repository: Some(repo.to_string()),
            update_to: None,
            ref_id: None,
        });
    }

    for (name, ov) in overrides {
        if seen.contains(&name) {
            continue;
        }
        results.push(PackageSummary {
            source: PackageSource::XbpsSrc,
            name: ov.component,
            version: ov.version,
            description: "Local conchy-dev override".to_string(),
            installed: true,
            installed_size_bytes: 0,
            reason: InstallReason::Explicit,
            orphan: false,
            held: false,
            repository: Some("override".to_string()),
            update_to: None,
            ref_id: None,
        });
    }

    results
}

fn list_cargo_installed() -> Vec<PackageSummary> {
    let Ok(out) = run_capture("cargo", &["install", "--list"]) else {
        return Vec::new();
    };
    parse_cargo_install_list(&out)
        .into_iter()
        .map(|(name, version, bins)| {
            let size = cargo_binaries_size(&bins);
            let description = if bins.is_empty() {
                "Cargo binary crate".to_string()
            } else {
                format!("Binaries: {}", bins.join(", "))
            };
            PackageSummary {
                source: PackageSource::Cargo,
                name,
                version,
                description,
                installed: true,
                installed_size_bytes: size,
                reason: InstallReason::Explicit,
                orphan: false,
                held: false,
                repository: Some("crates.io".to_string()),
                update_to: None,
                ref_id: None,
            }
        })
        .collect()
}

/// List all installed packages across the requested sources.
pub fn list_installed_all(sources: &[PackageSource]) -> Vec<PackageSummary> {
    let mut all = Vec::new();
    for &src in sources {
        match src {
            PackageSource::Xbps => all.extend(list_xbps_installed()),
            PackageSource::XbpsSrc => all.extend(list_xbps_src()),
            PackageSource::Flatpak => all.extend(list_flatpak_installed()),
            PackageSource::Pacman => all.extend(list_pacman_installed()),
            PackageSource::Cargo => all.extend(list_cargo_installed()),
            PackageSource::Firmware => {}
        }
    }
    all
}

/// Search remote/available packages across the requested sources.
pub fn search_packages(query: &str, sources: &[PackageSource]) -> Vec<PackageSummary> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let q_low = q.to_ascii_lowercase();
    let mut results = Vec::new();

    for &src in sources {
        match src {
            PackageSource::Xbps => {
                if let Ok(out) = run_capture("xbps-query", &["-Rs", q]) {
                    results.extend(parse_xbps_search(&out));
                }
            }
            PackageSource::Pacman => {
                if let Ok(out) = run_capture("pacman", &["-Ss", q]) {
                    results.extend(parse_pacman_search(&out));
                }
            }
            PackageSource::Flatpak => {
                let installed_ids: HashSet<String> = list_flatpak_installed()
                    .into_iter()
                    .map(|p| p.name)
                    .collect();
                if let Ok(out) = run_capture(
                    "flatpak",
                    &[
                        "search",
                        "--columns=application,version,remotes,description",
                        q,
                    ],
                ) {
                    results.extend(parse_flatpak_search(&out, &installed_ids));
                }
            }
            PackageSource::XbpsSrc => {
                results.extend(list_xbps_src().into_iter().filter(|p| {
                    p.name.to_ascii_lowercase().contains(&q_low)
                        || p.description.to_ascii_lowercase().contains(&q_low)
                }));
            }
            PackageSource::Cargo => {
                results.extend(list_cargo_installed().into_iter().filter(|p| {
                    p.name.to_ascii_lowercase().contains(&q_low)
                        || p.description.to_ascii_lowercase().contains(&q_low)
                }));
            }
            PackageSource::Firmware => {}
        }
    }

    results
}

/// Inspect full details, dependencies, reverse dependencies, and removal safety for a package.
pub fn inspect_package(
    source: PackageSource,
    name: &str,
    installed_hint: Option<bool>,
) -> Result<PackageDetail> {
    validate_package_name(name)?;

    match source {
        PackageSource::Xbps => inspect_xbps(name, installed_hint),
        PackageSource::Pacman => inspect_pacman(name, installed_hint),
        PackageSource::Flatpak => inspect_flatpak(name, installed_hint),
        PackageSource::XbpsSrc => inspect_xbps_src(name),
        PackageSource::Cargo => inspect_cargo(name),
        PackageSource::Firmware => {
            bail!("Detailed inspection is not supported for Firmware packages")
        }
    }
}

fn inspect_xbps(name: &str, installed_hint: Option<bool>) -> Result<PackageDetail> {
    let try_installed = installed_hint.unwrap_or(true);
    let (installed, raw) = if try_installed {
        match run_capture("xbps-query", &["-S", name]) {
            Ok(out) => (true, out),
            Err(_) => (false, run_capture("xbps-query", &["-R", name])?),
        }
    } else {
        match run_capture("xbps-query", &["-R", name]) {
            Ok(out) => (false, out),
            Err(_) => (true, run_capture("xbps-query", &["-S", name])?),
        }
    };

    let deps = if installed {
        run_capture("xbps-query", &["-x", name])
            .map(|o| parse_xbps_dep_list(&o))
            .unwrap_or_default()
    } else {
        run_capture("xbps-query", &["-Rx", name])
            .map(|o| parse_xbps_dep_list(&o))
            .unwrap_or_default()
    };

    let rdeps = if installed {
        run_capture("xbps-query", &["-X", name])
            .map(|o| parse_xbps_dep_list(&o))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let orphan = if installed {
        run_capture("xbps-query", &["-O"])
            .map(|o| parse_xbps_orphans(&o).contains(name))
            .unwrap_or(false)
    } else {
        false
    };

    parse_xbps_detail(&raw, installed, deps, rdeps, orphan)
}

fn inspect_pacman(name: &str, installed_hint: Option<bool>) -> Result<PackageDetail> {
    let try_installed = installed_hint.unwrap_or(true);
    let (installed, raw) = if try_installed {
        match run_capture("pacman", &["-Qi", name]) {
            Ok(out) => (true, out),
            Err(_) => (false, run_capture("pacman", &["-Si", name])?),
        }
    } else {
        match run_capture("pacman", &["-Si", name]) {
            Ok(out) => (false, out),
            Err(_) => (true, run_capture("pacman", &["-Qi", name])?),
        }
    };

    let orphan = if installed {
        run_capture("pacman", &["-Qdtq"])
            .map(|o| o.lines().any(|l| l.trim() == name))
            .unwrap_or(false)
    } else {
        false
    };

    parse_pacman_detail(&raw, installed, orphan)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlatpakScope {
    User,
    System,
}

fn resolve_flatpak_multi_branch_ref(name: &str) -> Option<String> {
    let refs_out = run_capture("flatpak", &["list", "--columns=ref"]).ok()?;
    find_matching_flatpak_ref(&refs_out, name)
}

fn flatpak_info_installed_raw(name: &str) -> Result<String> {
    match run_capture("flatpak", &["info", name]) {
        Ok(out) => Ok(out),
        Err(err) => {
            if err
                .to_string()
                .to_ascii_lowercase()
                .contains("multiple branches")
                && let Some(resolved_ref) = resolve_flatpak_multi_branch_ref(name)
            {
                return run_capture("flatpak", &["info", &resolved_ref]);
            }
            Err(err)
        }
    }
}

fn detect_flatpak_scope(name: &str) -> Option<FlatpakScope> {
    let out = flatpak_info_installed_raw(name).ok()?;
    match parse_flatpak_installation_scope(&out)?.as_str() {
        s if s.starts_with("user") => Some(FlatpakScope::User),
        s if s.starts_with("system") => Some(FlatpakScope::System),
        _ => None,
    }
}

fn list_flatpak_remotes() -> Vec<String> {
    let mut remotes = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(out) = run_capture("flatpak", &["remotes", "--columns=name"]) {
        for line in out.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("name") {
                continue;
            }
            if seen.insert(trimmed.to_string()) {
                remotes.push(trimmed.to_string());
            }
        }
    }
    if remotes.is_empty() {
        remotes.push("flathub".to_string());
    }
    remotes
}

fn inspect_flatpak_remote(name: &str) -> Result<PackageDetail> {
    let remotes = list_flatpak_remotes();
    let mut last_err = None;
    for remote in remotes {
        match run_capture("flatpak", &["remote-info", &remote, name]) {
            Ok(out) => {
                let mut detail = parse_flatpak_remote_info(&out)?;
                if detail.summary.repository.is_none() {
                    detail.summary.repository = Some(remote);
                }
                return Ok(detail);
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }
    Err(last_err
        .unwrap_or_else(|| anyhow::anyhow!("Flatpak '{name}' not found in any configured remote")))
}

fn inspect_flatpak(name: &str, installed_hint: Option<bool>) -> Result<PackageDetail> {
    if installed_hint == Some(false) {
        return match inspect_flatpak_remote(name) {
            Ok(detail) => Ok(detail),
            Err(remote_err) => flatpak_info_installed_raw(name)
                .and_then(|out| parse_flatpak_info(&out))
                .map_err(|_| remote_err),
        };
    }

    match flatpak_info_installed_raw(name) {
        Ok(out) => parse_flatpak_info(&out),
        Err(err) => {
            if err
                .to_string()
                .to_ascii_lowercase()
                .contains("not installed")
            {
                inspect_flatpak_remote(name)
            } else {
                Err(err)
            }
        }
    }
}

fn inspect_xbps_src(name: &str) -> Result<PackageDetail> {
    let overrides = read_conchy_dev_overrides();
    let templates = find_local_srcpkgs_dir()
        .map(|d| scan_local_templates(&d))
        .unwrap_or_default();

    let ov = overrides.get(name);
    let tpl = templates.get(name);

    if ov.is_none() && tpl.is_none() {
        bail!("xbps-src package '{name}' not found in local templates or overrides");
    }

    let installed = ov.is_some();
    let mut notes = Vec::new();
    if let Some(o) = ov {
        let short_commit = &o.git_commit[..o.git_commit.len().min(12)];
        notes.push(format!(
            "Override commit: {short_commit}{}",
            if o.dirty { " (dirty)" } else { "" }
        ));
        if !o.built_at.is_empty() {
            notes.push(format!("Built at: {}", o.built_at));
        }
        if let Some(ref sd) = o.source_dir {
            notes.push(format!("Source dir: {}", sd.display()));
        }
    }
    if let Some((path, info)) = tpl {
        notes.push(format!("Template: {}", path.display()));
        if let Some(ref c) = info.commit {
            let short = &c[..c.len().min(12)];
            notes.push(format!("Template commit: {short}"));
        }
    }

    let version = ov
        .map(|o| o.version.clone())
        .filter(|v| !v.is_empty())
        .or_else(|| tpl.map(|(_, t)| t.full_version()))
        .unwrap_or_default();

    let description = tpl
        .map(|(_, t)| t.short_desc.clone())
        .unwrap_or_else(|| "Local conchy-dev override".to_string());

    let dependencies = tpl.map(|(_, t)| t.depends.clone()).unwrap_or_default();
    let safety = classify_removal_safety(PackageSource::XbpsSrc, name, installed, false, &[]);

    Ok(PackageDetail {
        summary: PackageSummary {
            source: PackageSource::XbpsSrc,
            name: name.to_string(),
            version,
            description,
            installed,
            installed_size_bytes: 0,
            reason: if installed {
                InstallReason::Explicit
            } else {
                InstallReason::Unknown
            },
            orphan: false,
            held: false,
            repository: Some(if installed { "override" } else { "local" }.to_string()),
            update_to: None,
            ref_id: None,
        },
        download_size_bytes: None,
        homepage: tpl.and_then(|(_, t)| t.homepage.clone()),
        license: tpl.and_then(|(_, t)| t.license.clone()),
        install_date: ov.map(|o| o.built_at.clone()).filter(|s| !s.is_empty()),
        maintainer: tpl.and_then(|(_, t)| t.maintainer.clone()),
        architecture: None,
        dependencies,
        required_by: Vec::new(),
        safety,
        notes,
    })
}

fn inspect_cargo(name: &str) -> Result<PackageDetail> {
    let out = run_capture("cargo", &["install", "--list"])?;
    let found = parse_cargo_install_list(&out)
        .into_iter()
        .find(|(crate_name, _, _)| crate_name == name)
        .with_context(|| format!("Cargo crate '{name}' is not installed"))?;

    let (crate_name, version, bins) = found;
    let size = cargo_binaries_size(&bins);
    let mut notes = Vec::new();
    if !bins.is_empty() {
        notes.push(format!("Installed binaries: {}", bins.join(", ")));
    }
    if let Some(dir) = cargo_bin_dir() {
        notes.push(format!("Bin directory: {}", dir.display()));
    }

    let safety = classify_removal_safety(PackageSource::Cargo, &crate_name, true, false, &[]);

    Ok(PackageDetail {
        summary: PackageSummary {
            source: PackageSource::Cargo,
            name: crate_name,
            version,
            description: if bins.is_empty() {
                "Cargo binary crate".to_string()
            } else {
                format!("Binaries: {}", bins.join(", "))
            },
            installed: true,
            installed_size_bytes: size,
            reason: InstallReason::Explicit,
            orphan: false,
            held: false,
            repository: Some("crates.io".to_string()),
            update_to: None,
            ref_id: None,
        },
        download_size_bytes: None,
        homepage: None,
        license: None,
        install_date: None,
        maintainer: None,
        architecture: None,
        dependencies: Vec::new(),
        required_by: Vec::new(),
        safety,
        notes,
    })
}

// ---------------------------------------------------------------------------
// Package Mutation Operations
// ---------------------------------------------------------------------------

/// Install a package from the specified source.
pub fn install_package(source: PackageSource, name: &str) -> Result<String> {
    validate_package_name(name)?;
    match source {
        PackageSource::Xbps => {
            if command_exists("conchy-pkg-helper") {
                run_action(
                    "pkexec",
                    &[
                        "conchy-pkg-helper",
                        "install",
                        "--backend",
                        "xbps",
                        "--",
                        name,
                    ],
                )
            } else {
                run_action("pkexec", &["xbps-install", "-Sy", name])
            }
        }
        PackageSource::Pacman => {
            if command_exists("conchy-pkg-helper") {
                run_action(
                    "pkexec",
                    &[
                        "conchy-pkg-helper",
                        "install",
                        "--backend",
                        "pacman",
                        "--",
                        name,
                    ],
                )
            } else {
                run_action("pkexec", &["pacman", "-S", "--noconfirm", name])
            }
        }
        PackageSource::Flatpak => run_action("flatpak", &["install", "-y", name]),
        PackageSource::XbpsSrc => run_action("conchy-dev", &["build", name]),
        PackageSource::Cargo => run_action("cargo", &["install", name]),
        PackageSource::Firmware => {
            bail!("Firmware updates are managed via fwupdmgr / system updates")
        }
    }
}

/// Remove a package from the specified source.
pub fn remove_package(source: PackageSource, name: &str) -> Result<String> {
    validate_package_name(name)?;
    match source {
        PackageSource::Xbps => {
            if command_exists("conchy-pkg-helper") {
                run_action(
                    "pkexec",
                    &[
                        "conchy-pkg-helper",
                        "remove",
                        "--backend",
                        "xbps",
                        "--",
                        name,
                    ],
                )
            } else {
                run_action("pkexec", &["xbps-remove", "-Ry", name])
            }
        }
        PackageSource::Pacman => {
            if command_exists("conchy-pkg-helper") {
                run_action(
                    "pkexec",
                    &[
                        "conchy-pkg-helper",
                        "remove",
                        "--backend",
                        "pacman",
                        "--",
                        name,
                    ],
                )
            } else {
                run_action("pkexec", &["pacman", "-Rs", "--noconfirm", name])
            }
        }
        PackageSource::Flatpak => match detect_flatpak_scope(name) {
            Some(FlatpakScope::User) => run_action("flatpak", &["uninstall", "--user", "-y", name]),
            Some(FlatpakScope::System) => {
                if command_exists("conchy-pkg-helper") {
                    run_action(
                        "pkexec",
                        &[
                            "conchy-pkg-helper",
                            "remove",
                            "--backend",
                            "flatpak-system",
                            "--",
                            name,
                        ],
                    )
                } else {
                    run_action("flatpak", &["uninstall", "--system", "-y", name])
                }
            }
            None => run_action("flatpak", &["uninstall", "-y", name]),
        },
        PackageSource::XbpsSrc => run_action("conchy-dev", &["revert", name]),
        PackageSource::Cargo => run_action("cargo", &["uninstall", name]),
        PackageSource::Firmware => bail!("System firmware cannot be removed"),
    }
}

/// Update a package from the specified source.
pub fn update_package(source: PackageSource, name: &str) -> Result<String> {
    if source != PackageSource::Firmware {
        validate_package_name(name)?;
    }
    match source {
        PackageSource::Xbps => {
            if command_exists("conchy-pkg-helper") {
                run_action(
                    "pkexec",
                    &[
                        "conchy-pkg-helper",
                        "upgrade",
                        "--backend",
                        "xbps",
                        "--",
                        name,
                    ],
                )
            } else {
                run_action("pkexec", &["xbps-install", "-Syu", name])
            }
        }
        PackageSource::Pacman => {
            if command_exists("conchy-pkg-helper") {
                run_action(
                    "pkexec",
                    &[
                        "conchy-pkg-helper",
                        "upgrade",
                        "--backend",
                        "pacman",
                        "--",
                        name,
                    ],
                )
            } else {
                run_action("pkexec", &["pacman", "-Syu", "--noconfirm"])
            }
        }
        PackageSource::Flatpak => match detect_flatpak_scope(name) {
            Some(FlatpakScope::User) => run_action("flatpak", &["update", "--user", "-y", name]),
            Some(FlatpakScope::System) => {
                run_action("flatpak", &["update", "--system", "-y", name])
            }
            None => run_action("flatpak", &["update", "-y", name]),
        },
        PackageSource::XbpsSrc => run_action("conchy-dev", &["build", name]),
        PackageSource::Cargo => run_action("cargo", &["install", name]),
        PackageSource::Firmware => run_action("fwupdmgr", &["update", "-y"]),
    }
}

/// Clean orphaned / unused packages for the specified source.
pub fn clean_orphans(source: PackageSource) -> Result<String> {
    match source {
        PackageSource::Xbps => run_action("pkexec", &["xbps-remove", "-oy"]),
        PackageSource::Flatpak => run_action("flatpak", &["uninstall", "--unused", "-y"]),
        PackageSource::Pacman => {
            let out = run_capture("pacman", &["-Qdtq"]).unwrap_or_default();
            let orphans: Vec<&str> = out
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            if orphans.is_empty() {
                return Ok("No orphaned Pacman packages found.".to_string());
            }
            for pkg in &orphans {
                validate_package_name(pkg)?;
            }
            let mut args = vec!["pacman", "-Rns", "--noconfirm", "--"];
            args.extend(orphans);
            run_action("pkexec", &args)
        }
        _ => bail!("Orphan cleanup is not supported for {}", source.label()),
    }
}

/// Toggle XBPS hold status for a package (`xbps-pkgdb -m hold/unhold`).
pub fn set_xbps_hold(name: &str, hold: bool) -> Result<String> {
    validate_package_name(name)?;
    let mode = if hold { "hold" } else { "unhold" };
    run_action("pkexec", &["xbps-pkgdb", "-m", mode, name])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_human_sizes() {
        assert_eq!(parse_human_size("512B"), 512);
        assert_eq!(parse_human_size("512 B"), 512);
        assert_eq!(parse_human_size("450KB"), 450_000);
        assert_eq!(parse_human_size("12MB"), 12_000_000);
        assert_eq!(parse_human_size("1.2GB"), 1_200_000_000);
        assert_eq!(parse_human_size("1.5 GiB"), 1_610_612_736);
        assert_eq!(parse_human_size("42MiB"), 44_040_192);
        assert_eq!(parse_human_size(""), 0);
    }

    #[test]
    fn formats_bytes_cleanly() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GiB");
    }

    #[test]
    fn validates_package_names_strictly() {
        assert!(validate_package_name("ripgrep").is_ok());
        assert!(validate_package_name("linux6.18").is_ok());
        assert!(validate_package_name("org.mozilla.firefox").is_ok());
        assert!(validate_package_name("g++").is_ok());
        assert!(validate_package_name("python3_12").is_ok());
        assert!(validate_package_name("extra/foo@1:2").is_ok());

        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("-rf").is_err());
        assert!(validate_package_name("--force").is_err());
        assert!(validate_package_name("; rm -rf /").is_err());
        assert!(validate_package_name("foo;bar").is_err());
        assert!(validate_package_name("foo bar").is_err());
        assert!(validate_package_name("../evil").is_err());
        assert!(validate_package_name("/etc/passwd").is_err());
        assert!(validate_package_name("foo$(whoami)").is_err());
    }

    #[test]
    fn strips_dep_constraints_without_corrupting_names() {
        assert_eq!(strip_dep_constraint("glibc>=2.39_1"), "glibc");
        assert_eq!(strip_dep_constraint("glibc-2.39_1"), "glibc");
        assert_eq!(strip_dep_constraint("linux6.18-6.18.67_1"), "linux6.18");
        assert_eq!(strip_dep_constraint("linux6.18"), "linux6.18");
        assert_eq!(strip_dep_constraint("libssl3"), "libssl3");
        assert_eq!(strip_dep_constraint("pcre2>=10.40: regex support"), "pcre2");
    }

    #[test]
    fn parses_xbps_installed_props_and_orphans() {
        let orphans = parse_xbps_orphans("libunused-1.0_1\n");
        let raw = "\
base-system-0.114_2:
installed_size: 12KB
pkgver: base-system-0.114_2
short_desc: Void Linux base system meta package

libunused-1.0_1:
automatic-install: yes
installed_size: 450KB
pkgver: libunused-1.0_1
short_desc: Orphan library

linux6.18-6.18.67_1:
hold: yes
installed_size: 120MB
pkgver: linux6.18-6.18.67_1
short_desc: Linux kernel 6.18
";
        let list = parse_xbps_installed_props(raw, &orphans);
        assert_eq!(list.len(), 3);

        assert_eq!(list[0].name, "base-system");
        assert_eq!(list[0].version, "0.114_2");
        assert_eq!(list[0].installed_size_bytes, 12_000);
        assert_eq!(list[0].reason, InstallReason::Explicit);
        assert!(!list[0].orphan);
        assert!(!list[0].held);

        assert_eq!(list[1].name, "libunused");
        assert_eq!(list[1].reason, InstallReason::Dependency);
        assert!(list[1].orphan);

        assert_eq!(list[2].name, "linux6.18");
        assert!(list[2].held);
        assert_eq!(list[2].installed_size_bytes, 120_000_000);
    }

    #[test]
    fn parses_xbps_size_map_and_combined_installed_list() {
        let list_raw = "\
ii acl-2.4.0_1                      Access Control List filesystem support
ii base-container-0.3_3             Void Linux base system meta for minimal containers/chroots
ii linux6.18-6.18.67_1              Linux kernel 6.18
hi liborphan-1.0.0_1                Orphan library with non-hold state check
";
        let size_raw = "\
acl-2.4.0_1: 42KB
base-container-0.3_3: 0B
linux6.18-6.18.67_1: 120MB
liborphan-1.0.0_1: 512KB
";
        let explicit_raw = "base-container-0.3_3\nlinux6.18-6.18.67_1\n";
        let held_raw = "linux6.18-6.18.67_1\n";
        let orphan_raw = "liborphan-1.0.0_1\n";

        let sizes = parse_xbps_size_map(size_raw);
        assert_eq!(sizes.get("acl"), Some(&42_000));
        assert_eq!(sizes.get("base-container"), Some(&0));
        assert_eq!(sizes.get("linux6.18"), Some(&120_000_000));
        assert_eq!(sizes.get("liborphan"), Some(&512_000));

        let explicit = parse_xbps_pkgver_set(explicit_raw);
        let held = parse_xbps_pkgver_set(held_raw);
        let orphans = parse_xbps_orphans(orphan_raw);

        let pkgs = parse_xbps_installed_list(list_raw, &sizes, &explicit, &held, &orphans);
        assert_eq!(pkgs.len(), 4);

        assert_eq!(pkgs[0].name, "acl");
        assert_eq!(pkgs[0].version, "2.4.0_1");
        assert_eq!(pkgs[0].installed_size_bytes, 42_000);
        assert_eq!(pkgs[0].reason, InstallReason::Dependency);
        assert!(!pkgs[0].held);
        assert!(!pkgs[0].orphan);

        assert_eq!(pkgs[1].name, "base-container");
        assert_eq!(pkgs[1].installed_size_bytes, 0);
        assert_eq!(pkgs[1].reason, InstallReason::Explicit);
        assert!(!pkgs[1].held);

        assert_eq!(pkgs[2].name, "linux6.18");
        assert_eq!(pkgs[2].installed_size_bytes, 120_000_000);
        assert_eq!(pkgs[2].reason, InstallReason::Explicit);
        assert!(pkgs[2].held);
        assert!(!pkgs[2].orphan);

        // Even with "hi" in state column, held must come strictly from `xbps-query -H`.
        assert_eq!(pkgs[3].name, "liborphan");
        assert_eq!(pkgs[3].installed_size_bytes, 512_000);
        assert_eq!(pkgs[3].reason, InstallReason::Dependency);
        assert!(!pkgs[3].held);
        assert!(pkgs[3].orphan);
    }

    #[test]
    fn parses_xbps_search_detail_and_deps() {
        let search_out = "\
[*] ripgrep-14.1.1_1 Fast search tool
[-] fd-10.2.0_1      Simple, fast and user-friendly alternative to find
";
        let results = parse_xbps_search(search_out);
        assert_eq!(results.len(), 2);
        assert!(results[0].installed);
        assert_eq!(results[0].name, "ripgrep");
        assert!(!results[1].installed);
        assert_eq!(results[1].name, "fd");

        let deps = parse_xbps_dep_list("glibc>=2.39_1\npcre2>=10.42_1\n");
        assert_eq!(deps, vec!["glibc", "pcre2"]);
        let rdeps = parse_xbps_dep_list("conchy-desktop-1.0_1\n");
        assert_eq!(rdeps, vec!["conchy-desktop"]);

        let detail_raw = "\
architecture: x86_64
automatic-install: no
filename-size: 1.5MB
homepage: https://github.com/BurntSushi/ripgrep
install-date: 2026-12-01 10:00 UTC
installed_size: 4.5MB
license: MIT, Unlicense
maintainer: Void Team <team@voidlinux.org>
pkgver: ripgrep-14.1.1_1
repository: https://repo-default.voidlinux.org/current
short_desc: Fast search tool
";
        let detail = parse_xbps_detail(detail_raw, true, deps, rdeps, false).unwrap();
        assert_eq!(detail.summary.name, "ripgrep");
        assert_eq!(detail.download_size_bytes, Some(1_500_000));
        assert_eq!(
            detail.homepage.as_deref(),
            Some("https://github.com/BurntSushi/ripgrep")
        );
        assert_eq!(detail.architecture.as_deref(), Some("x86_64"));
        assert_eq!(
            detail.safety,
            RemovalSafety::RequiredBy(vec!["conchy-desktop".to_string()])
        );
    }

    #[test]
    fn parses_pacman_qi_and_ss() {
        let qi = "\
Name            : ripgrep
Version         : 14.1.1-1
Description     : Fast search tool
Architecture    : x86_64
URL             : https://github.com/BurntSushi/ripgrep
Licenses        : MIT  Unlicense
Depends On      : gcc-libs  pcre2>=10.40
Required By     : None
Installed Size  : 4.50 MiB
Packager        : Arch Dev <dev@archlinux.org>
Install Date    : Mon 01 Jan 2026 12:00:00 PM UTC
Install Reason  : Explicitly installed

Name            : liborphan
Version         : 0.1.0-1
Description     : Unused dep
Depends On      : glibc
Required By     : None
Installed Size  : 100.00 KiB
Install Reason  : Installed as a dependency for another package
";
        let orphans: HashSet<String> = ["liborphan".to_string()].into_iter().collect();
        let list = parse_pacman_qi_list(qi, &orphans);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "ripgrep");
        assert_eq!(list[0].reason, InstallReason::Explicit);
        assert!(!list[0].orphan);
        assert_eq!(list[1].name, "liborphan");
        assert_eq!(list[1].reason, InstallReason::Dependency);
        assert!(list[1].orphan);

        let detail = parse_pacman_detail(qi, true, false).unwrap();
        assert_eq!(detail.dependencies, vec!["gcc-libs", "pcre2"]);
        assert!(detail.required_by.is_empty());
        assert_eq!(detail.safety, RemovalSafety::SafeToRemove);

        let ss = "\
extra/ripgrep 14.1.1-1 [installed]
    Fast search tool
extra/fd 10.2.0-1
    Simple, fast and user-friendly alternative to find
";
        let search = parse_pacman_search(ss);
        assert_eq!(search.len(), 2);
        assert_eq!(search[0].repository.as_deref(), Some("extra"));
        assert!(search[0].installed);
        assert!(!search[1].installed);
        assert_eq!(search[1].name, "fd");
    }

    #[test]
    fn parses_pacman_7_installed_from_field() {
        let qi = "\
Name            : ripgrep
Version         : 14.1.1-1.1
Description     : Fast search tool
Architecture    : x86_64_v3
Installed From  : cachyos-extra-v3
Depends On      : gcc-libs  pcre2
Required By     : None
Installed Size  : 4.50 MiB
Install Reason  : Explicitly installed
";
        let orphans = HashSet::new();
        let list = parse_pacman_qi_list(qi, &orphans);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].repository.as_deref(), Some("cachyos-extra-v3"));

        let detail = parse_pacman_detail(qi, true, false).unwrap();
        assert_eq!(
            detail.summary.repository.as_deref(),
            Some("cachyos-extra-v3")
        );
    }

    #[test]
    fn parses_flatpak_list_and_info() {
        let list_raw = "org.mozilla.firefox\t134.0\t265.4 MB\tflathub\tsystem\tMozilla Firefox\tstable\tapp/org.mozilla.firefox/x86_64/stable\n";
        let list = parse_flatpak_list(list_raw);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "org.mozilla.firefox");
        assert_eq!(list[0].installed_size_bytes, 265_400_000);
        assert_eq!(list[0].repository.as_deref(), Some("flathub (system)"));
        assert_eq!(
            list[0].ref_id.as_deref(),
            Some("app/org.mozilla.firefox/x86_64/stable")
        );

        let info_raw = "\
Firefox - Fast, Private & Safe Web Browser

          ID: org.mozilla.firefox
         Ref: app/org.mozilla.firefox/x86_64/stable
        Arch: x86_64
      Branch: stable
     Version: 134.0
     License: MPL-2.0
      Origin: flathub
Installation: system
   Installed: 265.4 MB
     Runtime: org.freedesktop.Platform/x86_64/24.08
      Commit: abcdef1234567890
";
        let detail = parse_flatpak_info(info_raw).unwrap();
        assert_eq!(detail.summary.name, "org.mozilla.firefox");
        assert_eq!(
            detail.summary.ref_id.as_deref(),
            Some("app/org.mozilla.firefox/x86_64/stable")
        );
        assert_eq!(detail.license.as_deref(), Some("MPL-2.0"));
        assert_eq!(
            detail.dependencies,
            vec!["org.freedesktop.Platform/x86_64/24.08"]
        );
        assert!(detail.notes.iter().any(|n| n.contains("Branch: stable")));
        assert!(detail.notes.iter().any(|n| n.contains("Scope: system")));
    }

    #[test]
    fn parses_real_flatpak_info_with_leading_blank_line_and_remote_info() {
        let real_info = "\n\
Google Chrome - The browser built to be yours

            ID: com.google.Chrome
           Ref: app/com.google.Chrome/x86_64/stable
          Arch: x86_64
        Branch: stable
       Version: 152.0.7977.64-1
       License: LicenseRef-proprietary
        Origin: flathub
    Collection: org.flathub.Stable
  Installation: system
Installed Size: 23.0 MB
       Runtime: org.freedesktop.Platform/x86_64/25.08
           Sdk: org.freedesktop.Sdk/x86_64/25.08

        Commit: 41a5c78aa1686e9072302d0479b5653105bf7f2d58212c2254be94a24db3796a
";
        let detail = parse_flatpak_info(real_info).unwrap();
        assert_eq!(detail.summary.name, "com.google.Chrome");
        assert_eq!(detail.summary.description, "The browser built to be yours");
        assert_eq!(detail.summary.installed_size_bytes, 23_000_000);
        assert_eq!(
            detail.summary.ref_id.as_deref(),
            Some("app/com.google.Chrome/x86_64/stable")
        );
        assert_eq!(
            detail.dependencies,
            vec!["org.freedesktop.Platform/x86_64/25.08"]
        );
        assert_eq!(
            parse_flatpak_installation_scope(real_info).as_deref(),
            Some("system")
        );

        // Also verify LC_ALL=C non-breaking space fallback ("23.0?MB").
        assert_eq!(parse_human_size("23.0?MB"), 23_000_000);

        let remote_info = "\n\
Firefox - Fast, Private & Safe Web Browser

        ID: org.mozilla.firefox
       Ref: app/org.mozilla.firefox/x86_64/stable
      Arch: x86_64
    Branch: stable
   Version: 134.0
   License: MPL-2.0
    Origin: flathub
  Download: 95.4 MB
 Installed: 265.4 MB
   Runtime: org.freedesktop.Platform/x86_64/24.08
";
        let remote = parse_flatpak_remote_info(remote_info).unwrap();
        assert_eq!(remote.summary.name, "org.mozilla.firefox");
        assert!(!remote.summary.installed);
        assert_eq!(remote.summary.reason, InstallReason::Unknown);
        assert_eq!(remote.summary.installed_size_bytes, 265_400_000);
        assert_eq!(remote.download_size_bytes, Some(95_400_000));
        assert_eq!(remote.safety, RemovalSafety::NotInstalled);
        assert_eq!(
            remote.dependencies,
            vec!["org.freedesktop.Platform/x86_64/24.08"]
        );

        let refs_out = "\
org.gnome.Platform/x86_64/47
org.gnome.Platform/x86_64/50
app/com.google.Chrome/x86_64/stable
";
        assert_eq!(
            find_matching_flatpak_ref(refs_out, "org.gnome.Platform").as_deref(),
            Some("org.gnome.Platform/x86_64/47")
        );
        assert_eq!(
            find_matching_flatpak_ref(refs_out, "com.google.Chrome").as_deref(),
            Some("app/com.google.Chrome/x86_64/stable")
        );
        assert_eq!(
            find_matching_flatpak_ref(refs_out, "org.nonexistent.App"),
            None
        );
    }

    #[test]
    fn parses_xbps_src_template() {
        let tpl = r#"
# Template file for 'conchy-pkg'
pkgname=conchy-pkg
_commit=9e1efe9b36219b91536d3e15d1094fff36795f3e
version=20261216.1+g9e1efe9
revision=1
depends="polkit xbps>=0.59_1 snapper"
short_desc="Unified update orchestrator"
maintainer="Conchy OS Team <team@conchy-os.org>"
license="GPL-3.0-or-later"
homepage="https://github.com/conchy-os/conchy-pkg"

do_install() {
    echo "ignored"
}
"#;
        let info = parse_xbps_template(tpl).unwrap();
        assert_eq!(info.pkgname, "conchy-pkg");
        assert_eq!(info.full_version(), "20261216.1+g9e1efe9_1");
        assert_eq!(info.depends, vec!["polkit", "xbps", "snapper"]);
        assert_eq!(info.license.as_deref(), Some("GPL-3.0-or-later"));
        assert_eq!(
            info.commit.as_deref(),
            Some("9e1efe9b36219b91536d3e15d1094fff36795f3e")
        );
    }

    #[test]
    fn parses_cargo_install_list() {
        let raw = "\
ripgrep v14.1.1:
    rg
fd-find v10.2.0 (/home/user/src/fd):
    fd
";
        let parsed = parse_cargo_install_list(raw);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0],
            ("ripgrep".into(), "14.1.1".into(), vec!["rg".into()])
        );
        assert_eq!(
            parsed[1],
            ("fd-find".into(), "10.2.0".into(), vec!["fd".into()])
        );
    }

    #[test]
    fn classifies_removal_safety_cases() {
        // Core package
        let s1 = classify_removal_safety(PackageSource::Xbps, "linux6.18", true, false, &[]);
        assert!(matches!(s1, RemovalSafety::ProtectedCore(_)));
        assert!(!s1.is_safe());
        assert_eq!(s1.short_badge(), "CORE");

        // Required by core package
        let s2 = classify_removal_safety(
            PackageSource::Xbps,
            "libfoo",
            true,
            false,
            &["base-system".to_string()],
        );
        assert!(matches!(s2, RemovalSafety::ProtectedCore(_)));
        assert!(!s2.is_safe());

        // Required by non-core package
        let s3 = classify_removal_safety(
            PackageSource::Xbps,
            "libbar",
            true,
            false,
            &["ripgrep".to_string()],
        );
        assert_eq!(s3, RemovalSafety::RequiredBy(vec!["ripgrep".to_string()]));
        assert!(!s3.is_safe());
        assert_eq!(s3.short_badge(), "IN USE");

        // Orphan
        let s4 = classify_removal_safety(PackageSource::Xbps, "libold", true, true, &[]);
        assert_eq!(s4, RemovalSafety::Orphan);
        assert!(s4.is_safe());
        assert_eq!(s4.short_badge(), "ORPHAN");

        // Safe to remove
        let s5 =
            classify_removal_safety(PackageSource::Flatpak, "org.example.App", true, false, &[]);
        assert_eq!(s5, RemovalSafety::SafeToRemove);
        assert!(s5.is_safe());
        assert_eq!(s5.short_badge(), "SAFE");

        // Not installed
        let s6 = classify_removal_safety(PackageSource::Xbps, "fd", false, false, &[]);
        assert_eq!(s6, RemovalSafety::NotInstalled);
        assert!(!s6.is_safe());
        assert_eq!(s6.short_badge(), "REMOTE");
    }
}
