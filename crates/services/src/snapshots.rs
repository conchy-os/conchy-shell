//! Snapper Btrfs snapshot inspection, Limine snapshot-boot detection,
//! and privileged operations via `pkexec conchy-pkg-helper`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotBootInfo {
    pub is_snapshot_boot: bool,
    pub snapshot_id: Option<u64>,
    pub subvolume: Option<String>,
    pub overlay: bool,
    pub description: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotItem {
    pub number: u64,
    #[serde(rename = "type", default)]
    pub snap_type: String,
    #[serde(default, rename = "pre-number")]
    pub pre_number: Option<u64>,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub description: String,
    #[serde(skip)]
    pub paired_summary: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SnapperListJson {
    #[serde(default)]
    root: Vec<SnapshotItem>,
}

pub fn detect_snapshot_boot() -> Option<SnapshotBootInfo> {
    let out = Command::new("conchy-snap-boot")
        .args(["detect-snapshot-boot", "--json"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_snapshot_boot_json(&out.stdout)
}

pub fn parse_snapshot_boot_json(bytes: &[u8]) -> Option<SnapshotBootInfo> {
    serde_json::from_slice::<SnapshotBootInfo>(bytes).ok()
}

/// Reads `$XDG_STATE_HOME/conchy/session-layout.json` summary `(workspaces, windows)` for Ask-mode prompt.
pub fn read_saved_layout_summary() -> Option<(usize, usize)> {
    let state_dir = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state"))
        })?;
    let path = state_dir.join("conchy/session-layout.json");
    let raw = fs::read_to_string(path).ok()?;
    parse_layout_summary(&raw)
}

pub fn parse_layout_summary(raw: &str) -> Option<(usize, usize)> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let monitors = val.get("monitors")?.as_array()?;
    let mut workspaces = 0usize;
    let mut windows = 0usize;
    for mon in monitors {
        if let Some(ws_arr) = mon.get("workspaces").and_then(|v| v.as_array()) {
            workspaces += ws_arr.len();
            for ws in ws_arr {
                if let Some(cols) = ws.get("columns").and_then(|v| v.as_array()) {
                    for col in cols {
                        if let Some(wins) = col.get("windows").and_then(|v| v.as_array()) {
                            windows += wins.len();
                        }
                    }
                }
                if let Some(fl) = ws.get("floating").and_then(|v| v.as_array()) {
                    windows += fl.len();
                }
            }
        }
    }
    (windows > 0).then_some((workspaces, windows))
}

pub fn list_snapshots() -> Vec<SnapshotItem> {
    if let Ok(out) = Command::new("snapper")
        .args(["--no-dbus", "-c", "root", "--jsonout", "list"])
        .output()
        && out.status.success()
        && let Some(items) = parse_snapper_list_json(&out.stdout)
    {
        return items;
    }
    if let Ok(out) = Command::new("pkexec")
        .args(["conchy-pkg-helper", "snapshot-list"])
        .output()
        && out.status.success()
        && let Some(items) = parse_snapper_list_json(&out.stdout)
    {
        return items;
    }
    read_snapshots_from_fs(Path::new("/.snapshots"))
}

pub fn parse_snapper_list_json(bytes: &[u8]) -> Option<Vec<SnapshotItem>> {
    let parsed: SnapperListJson = serde_json::from_slice(bytes).ok()?;
    Some(enrich_and_sort(parsed.root))
}

fn read_snapshots_from_fs(dir: &Path) -> Vec<SnapshotItem> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let Ok(number) = entry.file_name().to_string_lossy().parse::<u64>() else {
            continue;
        };
        if number == 0 {
            continue;
        }
        let Ok(xml) = fs::read_to_string(entry.path().join("info.xml")) else {
            continue;
        };
        items.push(SnapshotItem {
            number,
            snap_type: xml_tag(&xml, "type").unwrap_or_else(|| "single".into()),
            pre_number: xml_tag(&xml, "pre_num").and_then(|s| s.parse().ok()),
            date: xml_tag(&xml, "date").unwrap_or_default(),
            description: xml_tag(&xml, "description").unwrap_or_default(),
            paired_summary: None,
        });
    }
    enrich_and_sort(items)
}

fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

fn enrich_and_sort(mut items: Vec<SnapshotItem>) -> Vec<SnapshotItem> {
    items.retain(|i| i.number > 0);
    let descs: HashMap<u64, String> = items
        .iter()
        .map(|i| (i.number, i.description.clone()))
        .collect();
    for item in &mut items {
        if item.snap_type == "post"
            && let Some(pre) = item.pre_number
            && let Some(pre_desc) = descs.get(&pre)
            && !pre_desc.is_empty()
        {
            item.paired_summary = Some(format!("Pairs with pre #{pre}: {pre_desc}"));
        } else if item.snap_type == "pre" && !item.description.is_empty() {
            item.paired_summary = Some(item.description.clone());
        }
    }
    items.sort_by_key(|s| std::cmp::Reverse(s.number));
    items
}

pub fn diff_snapshots(a: u64, b: u64) -> Result<String> {
    let range = format!("{a}..{b}");
    let out = Command::new("snapper")
        .args(["--no-dbus", "-c", "root", "status", &range])
        .output()
        .context("failed to launch snapper status")?;
    if !out.status.success() {
        bail!(
            "snapper status failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let txt = String::from_utf8_lossy(&out.stdout).into_owned();
    if txt.trim().is_empty() {
        Ok("No filesystem changes between selected snapshots.".into())
    } else {
        Ok(txt)
    }
}

pub fn create_snapshot(description: &str) -> Result<String> {
    let desc = if description.trim().is_empty() {
        "manual"
    } else {
        description.trim()
    };
    run_helper(&["snapshot-create", "--type", "single", "--description", desc])
}

pub fn restore_snapshot_file(id: u64, path: &str) -> Result<String> {
    run_helper(&["snapshot-restore-file", &id.to_string(), path.trim()])
}

pub fn rollback_snapshot(id: u64) -> Result<String> {
    run_helper(&["snapshot-rollback", &id.to_string()])
}

pub fn delete_snapshot(id: u64) -> Result<String> {
    run_helper(&["snapshot-delete", &id.to_string()])
}

pub fn request_reboot() -> Result<()> {
    let st = Command::new("loginctl")
        .arg("reboot")
        .status()
        .context("failed to run loginctl reboot")?;
    if !st.success() {
        bail!("loginctl reboot failed");
    }
    Ok(())
}

fn run_helper(args: &[&str]) -> Result<String> {
    let out = Command::new("pkexec")
        .arg("conchy-pkg-helper")
        .args(args)
        .output()
        .context("failed to invoke pkexec conchy-pkg-helper")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!(
            "conchy-pkg-helper failed: {}",
            if stderr.trim().is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            } else {
                stderr.trim().to_string()
            }
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_snapshot_boot_and_snapper_pre_post_pairs() {
        let boot = parse_snapshot_boot_json(
            br#"{"is_snapshot_boot":true,"snapshot_id":14,"subvolume":"@snapshots/14/snapshot","overlay":true,"description":"pre: linux6.18","date":"2026-12-08 10:00"}"#,
        )
        .unwrap();
        assert!(boot.is_snapshot_boot);
        assert_eq!(boot.snapshot_id, Some(14));

        let list = parse_snapper_list_json(
            br#"{"root":[
                {"number":0,"type":"single","date":"","description":"current"},
                {"number":1,"type":"single","date":"2026-12-07","description":"initial-install"},
                {"number":2,"type":"pre","date":"2026-12-08","description":"conchy-shell, mesa"},
                {"number":3,"type":"post","pre-number":2,"date":"2026-12-08","description":"post-update"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].number, 3);
        assert_eq!(
            list[0].paired_summary.as_deref(),
            Some("Pairs with pre #2: conchy-shell, mesa")
        );

        let summary = parse_layout_summary(
            r#"{"monitors":[{"workspaces":[{"idx":1,"columns":[{"windows":[{},{}]},{"windows":[{}]}],"floating":[{}]},{"idx":2,"columns":[{"windows":[{}]}],"floating":[]}]}]}"#,
        );
        assert_eq!(summary, Some((2, 5)));
    }
}
