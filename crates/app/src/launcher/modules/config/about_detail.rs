//! What the computer is: read once from /proc, /etc, and build-info when the settings open.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageBuildInfo {
    pub pkgname: String,
    pub version: String,
    pub commit: String,
}

impl PackageBuildInfo {
    pub fn display_value(&self) -> String {
        let short = &self.commit[..self.commit.len().min(7)];
        if short.is_empty() {
            self.version.clone()
        } else {
            format!("{} ({short})", self.version)
        }
    }
}

pub struct SystemInfo {
    pub os_name: String,
    pub kernel: String,
    pub hostname: String,
    pub cpu: String,
    pub memory: String,
    pub uptime: String,
    pub compositor: String,
    pub packages: Vec<PackageBuildInfo>,
}

fn build_info_dir() -> std::path::PathBuf {
    std::env::var_os("CONCHY_BUILD_INFO_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || std::path::PathBuf::from("/usr/share/conchy/build-info"),
            std::path::PathBuf::from,
        )
}

pub fn read_build_info_from(dir: &Path) -> Vec<PackageBuildInfo> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut packages = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let mut pkgname = entry.file_name().to_string_lossy().into_owned();
        let mut version = String::new();
        let mut commit = String::new();
        for line in content.lines() {
            if let Some(val) = line.strip_prefix("pkgname=") {
                pkgname = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("version=") {
                version = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("commit=") {
                commit = val.trim().to_string();
            }
        }
        if !pkgname.is_empty() && (!version.is_empty() || !commit.is_empty()) {
            packages.push(PackageBuildInfo {
                pkgname,
                version,
                commit,
            });
        }
    }
    packages.sort_by(|a, b| a.pkgname.cmp(&b.pkgname));
    packages
}

pub fn get_system_info() -> SystemInfo {
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "Linux".to_string());

    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "localhost".to_string());

    let cpu = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| {
            info.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_else(|| "Unknown CPU".to_string());

    let memory = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|info| {
            info.lines()
                .find(|l| l.starts_with("MemTotal:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|kb| kb.parse::<u64>().ok())
                .map(|kb| format!("{:.1} GB", kb as f64 / 1_048_576.0))
        })
        .unwrap_or_else(|| "Unknown".to_string());

    let uptime = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|info| {
            info.split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
                .map(|secs| {
                    let total_mins = (secs / 60.0) as u64;
                    let hours = total_mins / 60;
                    let mins = total_mins % 60;
                    if hours > 0 {
                        format!("{}h {}m", hours, mins)
                    } else {
                        format!("{}m", mins)
                    }
                })
        })
        .unwrap_or_else(|| "Unknown".to_string());

    let os_name = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|content| {
            content
                .lines()
                .find(|l| l.starts_with("PRETTY_NAME="))
                .map(|l| {
                    l.trim_start_matches("PRETTY_NAME=")
                        .trim_matches('"')
                        .to_string()
                })
        })
        .unwrap_or_else(|| "Conchy OS (Linux)".to_string());

    let packages = read_build_info_from(&build_info_dir());

    SystemInfo {
        os_name,
        kernel,
        hostname,
        cpu,
        memory,
        uptime,
        compositor: "Conchy WM / Wayland".to_string(),
        packages,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_sorts_package_build_info() {
        let dir = std::env::temp_dir().join(format!("conchy-shell-bi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("conchy-wm"),
            "pkgname=conchy-wm\nversion=0.1.0_1\ncommit=abcdef1234567890\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("conchy-shell"),
            "pkgname=conchy-shell\nversion=0.2.0_3\ncommit=1234567890abcdef\n",
        )
        .unwrap();

        let parsed = read_build_info_from(&dir);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].pkgname, "conchy-shell");
        assert_eq!(parsed[0].display_value(), "0.2.0_3 (1234567)");
        assert_eq!(parsed[1].pkgname, "conchy-wm");
        assert_eq!(parsed[1].display_value(), "0.1.0_1 (abcdef1)");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
