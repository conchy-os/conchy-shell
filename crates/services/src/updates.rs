//! Reactive system update state (`conchy-update` & `pkexec conchy-pkg-helper`)
//! with NetworkManager metered-network awareness.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_signals::signal::{Mutable, Signal};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::notification::{LocalSlot, NotificationSubscriber};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageUpdate {
    pub backend: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub size_bytes: u64,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewsItem {
    pub id: String,
    #[serde(default)]
    pub date: String,
    pub title: String,
    #[serde(default)]
    pub requires_action: bool,
    #[serde(default)]
    pub body: String,
}

#[derive(Debug, Deserialize)]
struct CheckOutputJson {
    #[serde(default)]
    updates: Vec<PackageUpdate>,
    #[serde(default)]
    unread_news: Vec<NewsItem>,
    #[serde(default, alias = "reboot_recommended")]
    reboot_required: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdatesData {
    pub updates: Vec<PackageUpdate>,
    pub unread_news: Vec<NewsItem>,
    pub selected: BTreeMap<(String, String), bool>,
    pub checking: bool,
    pub upgrading: bool,
    pub reboot_required: bool,
    pub skipped_metered: bool,
    pub log_lines: Vec<String>,
    pub last_error: Option<String>,
    pub checked_at: Option<String>,
}

impl UpdatesData {
    pub fn total_count(&self) -> usize {
        self.updates.len()
    }

    pub fn has_blocking_news(&self) -> bool {
        self.unread_news.iter().any(|n| n.requires_action)
    }

    pub fn selected_count(&self) -> usize {
        self.updates
            .iter()
            .filter(|u| {
                self.selected
                    .get(&(u.backend.clone(), u.name.clone()))
                    .copied()
                    .unwrap_or(true)
            })
            .count()
    }
}

#[derive(Debug, Clone)]
pub struct UpdatesSubscriber {
    data: Arc<Mutable<UpdatesData>>,
    notifications: Option<NotificationSubscriber>,
    open_updates_tab: Arc<AtomicBool>,
}

impl Default for UpdatesSubscriber {
    fn default() -> Self {
        Self::new(None)
    }
}

impl UpdatesSubscriber {
    pub fn new(notifications: Option<NotificationSubscriber>) -> Self {
        Self {
            data: Arc::new(Mutable::new(UpdatesData::default())),
            notifications,
            open_updates_tab: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn request_updates_view(&self) {
        self.open_updates_tab.store(true, Ordering::SeqCst);
    }

    pub fn take_updates_view_request(&self) -> bool {
        self.open_updates_tab.swap(false, Ordering::SeqCst)
    }

    pub fn get(&self) -> UpdatesData {
        self.data.lock_ref().clone()
    }

    pub fn subscribe(&self) -> impl Signal<Item = UpdatesData> + Unpin + use<> {
        self.data.signal_cloned()
    }

    pub fn toggle_selected(&self, backend: &str, name: &str) {
        let mut guard = self.data.lock_mut();
        let key = (backend.to_string(), name.to_string());
        let cur = guard.selected.get(&key).copied().unwrap_or(true);
        guard.selected.insert(key, !cur);
    }

    pub fn select_all(&self, val: bool) {
        let mut guard = self.data.lock_mut();
        let keys: Vec<_> = guard
            .updates
            .iter()
            .map(|u| (u.backend.clone(), u.name.clone()))
            .collect();
        for k in keys {
            guard.selected.insert(k, val);
        }
    }

    pub async fn refresh(&self, metered_now: bool, user_requested: bool) {
        if metered_now && !user_requested {
            let mut guard = self.data.lock_mut();
            guard.skipped_metered = true;
            return;
        }
        {
            let mut guard = self.data.lock_mut();
            guard.checking = true;
            guard.skipped_metered = false;
            guard.last_error = None;
        }

        let res = run_check_command().await;
        let count_for_notify = match res {
            Ok((updates, unread_news, reboot_hint)) => {
                let count = updates.len();
                let mut guard = self.data.lock_mut();
                let mut selected = BTreeMap::new();
                for u in &updates {
                    let key = (u.backend.clone(), u.name.clone());
                    let prev = guard.selected.get(&key).copied().unwrap_or(true);
                    selected.insert(key, prev);
                }
                guard.updates = updates;
                guard.unread_news = unread_news;
                guard.selected = selected;
                guard.reboot_required |= reboot_hint;
                guard.checking = false;
                guard.checked_at = Some(chrono::Local::now().format("%H:%M").to_string());
                Some(count)
            }
            Err(err) => {
                let mut guard = self.data.lock_mut();
                guard.checking = false;
                guard.last_error = Some(err);
                None
            }
        };

        if let Some(count) = count_for_notify
            && let Some(notif) = &self.notifications
        {
            if count > 0 {
                notif.post_local_actions(
                    LocalSlot::UpdatesAvailable,
                    format!("{count} system update(s) available"),
                    "Open ;pkg in launcher or click Updates in the bar to review and install."
                        .into(),
                    vec![("open-upd".into(), "Open Updates".into())],
                );
            } else {
                notif.clear_local(LocalSlot::UpdatesAvailable);
            }
        }
    }

    pub async fn acknowledge_news(&self, id: Option<String>) {
        let arg = id.unwrap_or_else(|| "all".to_string());
        let out = Command::new("conchy-update")
            .args(["--ack-news", &arg])
            .output()
            .await;
        match out {
            Ok(o) if o.status.success() => {
                let mut guard = self.data.lock_mut();
                if arg.eq_ignore_ascii_case("all") {
                    guard.unread_news.clear();
                } else {
                    guard.unread_news.retain(|n| n.id != arg);
                }
                guard.last_error = None;
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                let mut guard = self.data.lock_mut();
                guard.last_error = Some(if err.is_empty() {
                    format!("conchy-update --ack-news failed with {}", o.status)
                } else {
                    err
                });
            }
            Err(e) => {
                let mut guard = self.data.lock_mut();
                guard.last_error = Some(format!("conchy-update unavailable: {e}"));
            }
        }
    }

    pub async fn upgrade_selected(&self) {
        let (all_selected, grouped) = {
            let mut guard = self.data.lock_mut();
            if guard.upgrading || guard.updates.is_empty() {
                return;
            }
            if guard.has_blocking_news() {
                guard.last_error = Some(
                    "Unread action-required rolling-release news must be acknowledged before updating."
                        .into(),
                );
                return;
            }
            let total = guard.updates.len();
            let chosen: Vec<&PackageUpdate> = guard
                .updates
                .iter()
                .filter(|u| {
                    guard
                        .selected
                        .get(&(u.backend.clone(), u.name.clone()))
                        .copied()
                        .unwrap_or(true)
                })
                .collect();
            if chosen.is_empty() {
                return;
            }
            let all = chosen.len() == total;
            let mut by_backend: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for u in chosen {
                by_backend
                    .entry(u.backend.clone())
                    .or_default()
                    .push(u.name.clone());
            }
            (all, by_backend)
        };

        {
            let mut guard = self.data.lock_mut();
            guard.upgrading = true;
            guard.last_error = None;
            guard.log_lines.clear();
            guard.log_lines.push("Starting system upgrade…".into());
        }

        let outcome = if all_selected {
            self.run_streaming_command("conchy-update", &["--yes"])
                .await
        } else {
            let mut combined: Result<(), String> = Ok(());
            for (backend, pkgs) in grouped {
                let mut args = vec![
                    "conchy-pkg-helper".to_string(),
                    "upgrade".to_string(),
                    "--backend".to_string(),
                    backend,
                    "--".to_string(),
                ];
                args.extend(pkgs);
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                if let Err(e) = self.run_streaming_command("pkexec", &refs).await {
                    combined = Err(e);
                    break;
                }
            }
            combined
        };

        {
            let mut guard = self.data.lock_mut();
            guard.upgrading = false;
            match outcome {
                Ok(()) => {
                    guard.log_lines.push("Upgrade completed.".into());
                    let needs_reboot = guard.updates.iter().any(|u| is_reboot_trigger(&u.name));
                    guard.reboot_required |= needs_reboot;
                    guard.updates.clear();
                    guard.selected.clear();
                }
                Err(e) => {
                    guard.last_error = Some(e.clone());
                    guard.log_lines.push(format!("ERROR: {e}"));
                }
            }
        }

        if let Some(notif) = &self.notifications {
            let reboot = self.data.lock_ref().reboot_required;
            if self.data.lock_ref().last_error.is_none() {
                notif.clear_local(LocalSlot::UpdatesAvailable);
                if reboot {
                    notif.post_local_actions(
                        LocalSlot::UpdatesAvailable,
                        "Updates installed — reboot recommended".into(),
                        "Core system packages updated; reboot when ready.".into(),
                        vec![("reboot".into(), "Reboot Now".into())],
                    );
                }
            }
        }
    }

    async fn run_streaming_command(&self, program: &str, args: &[&str]) -> Result<(), String> {
        let mut child = Command::new(program)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to launch {program}: {e}"))?;

        if let Some(stdout) = child.stdout.take() {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut guard = self.data.lock_mut();
                guard.log_lines.push(line);
                if guard.log_lines.len() > 200 {
                    let excess = guard.log_lines.len() - 200;
                    guard.log_lines.drain(0..excess);
                }
            }
        }

        let status = child
            .wait()
            .await
            .map_err(|e| format!("failed awaiting {program}: {e}"))?;
        if !status.success() {
            return Err(format!("{program} exited with {status}"));
        }
        Ok(())
    }
}

pub fn parse_check_json(bytes: &[u8]) -> Result<(Vec<PackageUpdate>, Vec<NewsItem>, bool), String> {
    let parsed: CheckOutputJson = serde_json::from_slice(bytes)
        .map_err(|e| format!("invalid conchy-update --check --json output: {e}"))?;
    Ok((parsed.updates, parsed.unread_news, parsed.reboot_required))
}

async fn run_check_command() -> Result<(Vec<PackageUpdate>, Vec<NewsItem>, bool), String> {
    let out = Command::new("conchy-update")
        .args(["--check", "--json"])
        .output()
        .await
        .map_err(|e| format!("conchy-update unavailable: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("conchy-update --check failed with {}", out.status)
        } else {
            err
        });
    }
    parse_check_json(&out.stdout)
}

fn is_reboot_trigger(pkg: &str) -> bool {
    let low = pkg.to_ascii_lowercase();
    low == "linux"
        || low.starts_with("linux6")
        || low.starts_with("linux-")
        || low.starts_with("glibc")
        || low.starts_with("mesa")
        || low.starts_with("conchy-wm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_conchy_update_json_and_tracks_selections() {
        let raw = br#"{"updates":[{"backend":"xbps","name":"linux6.18","from":"6.18.67_1","to":"6.18.68_1","size_bytes":1000,"kind":"kernel"},{"backend":"flatpak-user","name":"org.mozilla.firefox","from":"133","to":"134","size_bytes":500,"kind":"flatpak"}],"unread_news":[{"id":"2026-12-09-manual","date":"2026-12-09","title":"Manual step","requires_action":true,"body":"Do the migration."}],"reboot_recommended":true}"#;
        let (list, news, reboot) = parse_check_json(raw).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(news.len(), 1);
        assert!(news[0].requires_action);
        assert!(reboot);

        let sub = UpdatesSubscriber::new(None);
        {
            let mut guard = sub.data.lock_mut();
            guard.updates = list;
            guard.unread_news = news;
        }
        assert!(sub.get().has_blocking_news());
        assert_eq!(sub.get().total_count(), 2);
        assert_eq!(sub.get().selected_count(), 2);
        sub.toggle_selected("xbps", "linux6.18");
        assert_eq!(sub.get().selected_count(), 1);
    }
}
