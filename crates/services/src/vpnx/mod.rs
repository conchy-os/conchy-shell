//! conchy-vpnx (mihomo + zapret2) client.
//!
//! Follows the `org.conchy.Vpnx` daemon on the session bus. The daemon is a
//! separate program that may be missing, or come and go at any time:
//! `available` tracks whether it is there, and the UI hides itself when not.

use std::collections::{BTreeSet, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use futures_signals::signal::Mutable;
use futures_util::StreamExt;
use futures_util::stream;
use serde::Deserialize;
use tracing::{debug, info};
use vpnx_client::{BUS_NAME, OBJECT_PATH, VpnxProxy};
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::{Connection, fdo};

use crate::ServiceCore;
use crate::jobs::JobQueue;
use crate::lifecycle::{Lifecycle, ManagedService, RunToken};
use crate::notification::{LocalSlot, NotificationSubscriber};

/// Latency probes running at once when testing a whole group.
const DELAY_CONCURRENCY: usize = 8;

/// Warn when the active subscription expires within this many seconds (3 days).
const EXPIRY_WARN_WINDOW_SECS: u64 = 3 * 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VpnxState {
    #[default]
    Down,
    Starting,
    Up,
    Restarting,
    Error,
}

impl VpnxState {
    fn parse(s: &str) -> Self {
        match s {
            "starting" => Self::Starting,
            "up" => Self::Up,
            "restarting" => Self::Restarting,
            "error" => Self::Error,
            _ => Self::Down,
        }
    }

    /// On, or on its way there.
    pub fn is_on(self) -> bool {
        matches!(self, Self::Starting | Self::Up | Self::Restarting)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VpnxMode {
    /// TUN when mihomo may create one, system proxy otherwise.
    #[default]
    Auto,
    Tun,
    Proxy,
}

impl VpnxMode {
    pub const ALL: [VpnxMode; 3] = [VpnxMode::Auto, VpnxMode::Tun, VpnxMode::Proxy];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Tun => "tun",
            Self::Proxy => "proxy",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Tun => "TUN",
            Self::Proxy => "Proxy",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == s)
    }
}

/// Active subscription target: a single profile or the aggregated multi-profile Pool.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum VpnxActiveTarget {
    Profile(String),
    Pool,
}

/// A configured subscription profile, from the daemon's `Profiles` property.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct VpnxProfile {
    pub id: String,
    pub name: String,
    pub host: Option<String>,
    /// One of `"auto"`, `"always"`, `"never"`.
    pub hwid_mode: String,
    /// When `hwid_mode == "auto"`, whether the provider required HWID headers.
    pub hwid_detected: Option<bool>,
    pub ignore_provider_rules: bool,
    pub in_pool: bool,
    pub active: bool,
    pub title: Option<String>,
    pub upload: Option<u64>,
    pub download: Option<u64>,
    pub total: Option<u64>,
    pub expire: Option<u64>,
    pub updated_at: Option<u64>,
}

impl VpnxProfile {
    pub fn display_name(&self) -> &str {
        if !self.name.is_empty() {
            &self.name
        } else {
            self.title
                .as_deref()
                .or(self.host.as_deref())
                .unwrap_or(&self.id)
        }
    }

    pub fn used(&self) -> u64 {
        self.upload.unwrap_or(0) + self.download.unwrap_or(0)
    }

    pub fn limit(&self) -> Option<u64> {
        self.total.filter(|&t| t > 0)
    }

    pub fn expires(&self) -> Option<u64> {
        self.expire.filter(|&e| e > 0)
    }

    pub fn hwid_label(&self) -> &'static str {
        match self.hwid_mode.as_str() {
            "always" => "Always",
            "never" => "Never",
            _ => match self.hwid_detected {
                Some(true) => "Auto (Required)",
                Some(false) => "Auto (No HWID)",
                None => "Auto",
            },
        }
    }

    pub fn next_hwid_mode(&self) -> &'static str {
        match self.hwid_mode.as_str() {
            "auto" => "always",
            "always" => "never",
            _ => "auto",
        }
    }
}

/// Result payload returned by `autotune_dpi` (or DPI status snapshots).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct DpiStrategyInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub state: String,
}

/// A mihomo proxy group as the daemon reports it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProxyGroup {
    pub name: String,
    /// mihomo's type: `Selector`, `URLTest`, `Fallback`, `LoadBalance`, ...
    #[serde(rename = "type")]
    pub kind: String,
    /// Currently used member.
    #[serde(default)]
    pub now: String,
    #[serde(default)]
    pub all: Vec<String>,
}

impl ProxyGroup {
    /// Only selector groups take a manual choice; the others pick by themselves.
    pub fn is_selectable(&self) -> bool {
        self.kind.eq_ignore_ascii_case("Selector")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VpnxData {
    /// The daemon is running on the session bus.
    pub available: bool,
    pub state: VpnxState,
    /// Configured transport mode (`Auto`, `Tun`, `Proxy`).
    pub mode: VpnxMode,
    /// What actually runs (`Tun` or `Proxy`), `None` while down.
    pub effective_mode: Option<VpnxMode>,
    /// Mihomo routing mode: `"rule"`, `"global"`, or `"direct"`.
    pub routing_mode: String,
    /// Why the daemon is in the error state.
    pub last_error: String,
    /// Problems found while merging the subscription and the user overlay.
    pub warnings: Vec<String>,
    /// Groups in config order, without mihomo's internal `GLOBAL`.
    pub groups: Vec<ProxyGroup>,
    /// Latency per proxy in ms; `None` when the last probe failed.
    pub delays: HashMap<String, Option<u32>>,
    /// Groups currently running a latency test.
    pub testing_groups: BTreeSet<String>,
    /// The last command that failed, e.g. a subscription download.
    pub command_error: Option<String>,
    /// mihomo may create a TUN device.
    pub can_tun: bool,
    /// The mihomo binary the daemon uses; empty when it is not installed.
    pub mihomo_path: String,
    pub subscription: SubscriptionInfo,
    /// Configured subscription profiles.
    pub profiles: Vec<VpnxProfile>,
    /// Active subscription target (`Profile(id)` or `Pool`).
    pub active_target: Option<VpnxActiveTarget>,
    /// Whether automatic `Fastest`/`Failover` groups are enabled.
    pub auto_fastest: bool,
    /// Whether built-in community rules (`conchy-vpnx-rules`) are enabled.
    pub community_rules: bool,
    /// Remote overlays in merge order.
    pub overlays: Vec<OverlayInfo>,
    /// The local `overlay.yaml` (merged last); empty with older daemons.
    pub overlay_path: String,
    /// Default choice, Desktop Mode override, and effective Desktop Mode.
    /// Older VPNx daemons have no separate preference property.
    pub dpi_preferences: Option<(bool, String, bool)>,
    /// Whether Zapret2 DPI bypass is enabled.
    pub dpi_enabled: bool,
    /// Zapret2 DPI state: `"off"`, `"starting"`, `"running"`, `"tuning"`, `"error"`.
    pub dpi_state: String,
    /// Active Zapret2 strategy ID/name (empty when off).
    pub dpi_strategy: String,
}

/// A remote overlay, from the daemon's `Overlays` property.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct OverlayInfo {
    /// Stable daemon-assigned ID for removal/identification.
    pub id: String,
    /// Redacted URL (no credentials, query params, or secret path segments).
    pub url: String,
    /// Host and file name, safe to show (no token).
    pub label: String,
    /// File name, e.g. `overlay.yaml`.
    pub name: String,
    /// Host it is downloaded from, or "local file".
    pub source: String,
    /// Whether this overlay uses a private bearer token (never exposed).
    pub has_token: bool,
    /// Whether this overlay is a built-in bundle (e.g. Community Rules).
    #[serde(default)]
    pub builtin: bool,
    pub updated_at: Option<u64>,
    /// Why the last download failed; the cached copy is still used.
    pub error: Option<String>,
}

impl OverlayInfo {
    /// Key to pass to `RemoveOverlay`: prefers stable `id` when present.
    pub fn remove_key(&self) -> &str {
        if !self.id.is_empty() {
            &self.id
        } else {
            &self.url
        }
    }
}

/// What the subscription server reported; the daemon's `Subscription`
/// property. Sizes in bytes, times in Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct SubscriptionInfo {
    /// A subscription URL is set.
    pub configured: bool,
    /// Provider host, without the secret part of the URL.
    pub host: Option<String>,
    pub title: Option<String>,
    pub upload: Option<u64>,
    pub download: Option<u64>,
    /// 0 or `None`: unlimited.
    pub total: Option<u64>,
    /// 0 or `None`: never expires.
    pub expire: Option<u64>,
    pub updated_at: Option<u64>,
    /// `None`: automatic updates are off.
    pub next_update: Option<u64>,
    /// Why the last download failed; the old profile stays in use.
    pub error: Option<String>,
}

impl SubscriptionInfo {
    pub fn name(&self) -> &str {
        self.title
            .as_deref()
            .or(self.host.as_deref())
            .unwrap_or("Subscription")
    }

    pub fn used(&self) -> u64 {
        self.upload.unwrap_or(0) + self.download.unwrap_or(0)
    }

    pub fn limit(&self) -> Option<u64> {
        self.total.filter(|&t| t > 0)
    }

    pub fn expires(&self) -> Option<u64> {
        self.expire.filter(|&e| e > 0)
    }
}

impl VpnxData {
    /// The server traffic goes through: the choice of the first selector
    /// group, followed through nested groups (Proxy -> Auto -> node).
    pub fn current_server(&self) -> Option<&str> {
        let mut name = self.groups.iter().find(|g| g.is_selectable())?.now.as_str();
        // Bounded: a config could make groups point at each other.
        for _ in 0..self.groups.len() {
            match self.groups.iter().find(|g| g.name == name) {
                Some(group) if !group.now.is_empty() => name = &group.now,
                _ => break,
            }
        }
        (!name.is_empty()).then_some(name)
    }

    /// Routing mode with `"rule"` fallback when talking to older daemons.
    pub fn routing_mode_or_default(&self) -> &str {
        if self.routing_mode.is_empty() {
            "rule"
        } else {
            &self.routing_mode
        }
    }

    /// Let the user cancel a pending automatic start even before a helper exists.
    pub fn dpi_switch_on(&self) -> bool {
        if matches!(self.dpi_state.as_str(), "starting" | "tuning")
            && let Some((normal, policy, desktop)) = &self.dpi_preferences
        {
            return match (*desktop, policy.as_str()) {
                (true, "on") => true,
                (true, "off") => false,
                _ => *normal,
            };
        }
        self.dpi_enabled
    }

    /// Whether Zapret2 DPI bypass is actively running.
    pub fn is_dpi_running(&self) -> bool {
        self.dpi_state == "running"
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum VpnxCommand {
    Up,
    Down,
    SetMode(VpnxMode),
    SetRoutingMode(String),
    Select {
        group: String,
        proxy: String,
    },
    /// Measure every member of a group.
    TestDelay(String),
    UpdateSubscription,
    SetSubscription(String),
    AddProfile {
        name: String,
        url: String,
        hwid_mode: String,
        in_pool: bool,
        ignore_provider_rules: bool,
    },
    RemoveProfile(String),
    UseProfile(String),
    UsePool,
    UpdateProfile(String),
    SetProfileHwidMode(String, String),
    SetProfileInPool(String, bool),
    SetProfileIgnoreRules(String, bool),
    SetAutoFastest(bool),
    SetCommunityRules(bool),
    AddOverlay(String),
    AddOverlayWithToken(String, String),
    RemoveOverlay(String),
    /// Download remote overlays again and re-apply everything, including
    /// edits to the local overlay.yaml.
    UpdateOverlays,
    /// Open the local overlay.yaml in the default editor, creating it first.
    OpenLocalOverlay,
    SetDpiEnabled(bool),
    SetDpiDefault(bool),
    SetDpiDesktop(&'static str),
    AutotuneDpi,
    RefreshGroups,
    /// Give mihomo CAP_NET_ADMIN via polkit, then re-apply the mode.
    GrantTun,
}

impl std::fmt::Debug for VpnxCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Up => f.write_str("Up"),
            Self::Down => f.write_str("Down"),
            Self::SetMode(mode) => f.debug_tuple("SetMode").field(mode).finish(),
            Self::SetRoutingMode(mode) => f.debug_tuple("SetRoutingMode").field(mode).finish(),
            Self::Select { group, proxy } => f
                .debug_struct("Select")
                .field("group", group)
                .field("proxy", proxy)
                .finish(),
            Self::TestDelay(group) => f.debug_tuple("TestDelay").field(group).finish(),
            Self::UpdateSubscription => f.write_str("UpdateSubscription"),
            Self::SetSubscription(_) => f
                .debug_tuple("SetSubscription")
                .field(&"<redacted>")
                .finish(),
            Self::AddProfile {
                name,
                url: _,
                hwid_mode,
                in_pool,
                ignore_provider_rules,
            } => f
                .debug_struct("AddProfile")
                .field("name", name)
                .field("url", &"<redacted>")
                .field("hwid_mode", hwid_mode)
                .field("in_pool", in_pool)
                .field("ignore_provider_rules", ignore_provider_rules)
                .finish(),
            Self::RemoveProfile(id) => f.debug_tuple("RemoveProfile").field(id).finish(),
            Self::UseProfile(id) => f.debug_tuple("UseProfile").field(id).finish(),
            Self::UsePool => f.write_str("UsePool"),
            Self::UpdateProfile(id) => f.debug_tuple("UpdateProfile").field(id).finish(),
            Self::SetProfileHwidMode(id, mode) => f
                .debug_tuple("SetProfileHwidMode")
                .field(id)
                .field(mode)
                .finish(),
            Self::SetProfileInPool(id, in_pool) => f
                .debug_tuple("SetProfileInPool")
                .field(id)
                .field(in_pool)
                .finish(),
            Self::SetProfileIgnoreRules(id, ignore) => f
                .debug_tuple("SetProfileIgnoreRules")
                .field(id)
                .field(ignore)
                .finish(),
            Self::SetAutoFastest(enabled) => {
                f.debug_tuple("SetAutoFastest").field(enabled).finish()
            }
            Self::SetCommunityRules(enabled) => {
                f.debug_tuple("SetCommunityRules").field(enabled).finish()
            }
            Self::AddOverlay(_) => f.debug_tuple("AddOverlay").field(&"<redacted>").finish(),
            Self::AddOverlayWithToken(_, _) => f
                .debug_tuple("AddOverlayWithToken")
                .field(&"<redacted>")
                .field(&"<redacted>")
                .finish(),
            Self::RemoveOverlay(key) => f.debug_tuple("RemoveOverlay").field(key).finish(),
            Self::UpdateOverlays => f.write_str("UpdateOverlays"),
            Self::OpenLocalOverlay => f.write_str("OpenLocalOverlay"),
            Self::SetDpiEnabled(enabled) => f.debug_tuple("SetDpiEnabled").field(enabled).finish(),
            Self::SetDpiDefault(enabled) => f.debug_tuple("SetDpiDefault").field(enabled).finish(),
            Self::SetDpiDesktop(policy) => f.debug_tuple("SetDpiDesktop").field(policy).finish(),
            Self::AutotuneDpi => f.write_str("AutotuneDpi"),
            Self::RefreshGroups => f.write_str("RefreshGroups"),
            Self::GrantTun => f.write_str("GrantTun"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct VpnxSubscriber {
    core: ServiceCore<VpnxData, VpnxCommand>,
    notifications: Option<NotificationSubscriber>,
}

impl Default for VpnxSubscriber {
    fn default() -> Self {
        Self::with_notifications(None)
    }
}

impl std::ops::Deref for VpnxSubscriber {
    type Target = ServiceCore<VpnxData, VpnxCommand>;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl VpnxSubscriber {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_notifications(notifications: Option<NotificationSubscriber>) -> Self {
        Self {
            core: ServiceCore::with_jobs(JobQueue::new("Vpnx")),
            notifications,
        }
    }

    async fn execute(&self, command: VpnxCommand, token: &RunToken) -> Result<()> {
        let result = self.execute_inner(command, token).await;
        let error = result.as_ref().err().map(daemon_message);
        self.data.lock_mut().command_error = error;
        result
    }

    async fn execute_inner(&self, command: VpnxCommand, token: &RunToken) -> Result<()> {
        let conn = crate::bus::session().await?;
        let vpnx = proxy(&conn).await?;
        match command {
            VpnxCommand::Up => vpnx.up().await?,
            VpnxCommand::Down => vpnx.down().await?,
            VpnxCommand::SetMode(mode) => vpnx.set_mode(mode.as_str()).await?,
            VpnxCommand::SetRoutingMode(mode) => vpnx.set_routing_mode(&mode).await?,
            VpnxCommand::UpdateSubscription => vpnx.update_subscription().await?,
            VpnxCommand::SetSubscription(url) => vpnx.set_subscription(&url).await?,
            VpnxCommand::AddProfile {
                name,
                url,
                hwid_mode,
                in_pool,
                ignore_provider_rules,
            } => {
                let _id = vpnx
                    .add_profile(&name, &url, &hwid_mode, in_pool, ignore_provider_rules)
                    .await?;
            }
            VpnxCommand::RemoveProfile(id) => vpnx.remove_profile(&id).await?,
            VpnxCommand::UseProfile(id) => vpnx.use_profile(&id).await?,
            VpnxCommand::UsePool => vpnx.use_pool().await?,
            VpnxCommand::UpdateProfile(id) => vpnx.update_profile(&id).await?,
            VpnxCommand::SetProfileHwidMode(id, mode) => {
                vpnx.set_profile_hwid_mode(&id, &mode).await?
            }
            VpnxCommand::SetProfileInPool(id, in_pool) => {
                vpnx.set_profile_in_pool(&id, in_pool).await?
            }
            VpnxCommand::SetProfileIgnoreRules(id, ignore) => {
                vpnx.set_profile_ignore_rules(&id, ignore).await?
            }
            VpnxCommand::SetAutoFastest(enabled) => vpnx.set_auto_fastest(enabled).await?,
            VpnxCommand::SetCommunityRules(enabled) => vpnx.set_community_rules(enabled).await?,
            VpnxCommand::AddOverlay(url) => vpnx.add_overlay(&url).await?,
            VpnxCommand::AddOverlayWithToken(url, token) => {
                vpnx.add_overlay_with_token(&url, &token).await?
            }
            VpnxCommand::RemoveOverlay(url_or_id) => vpnx.remove_overlay(&url_or_id).await?,
            VpnxCommand::UpdateOverlays => vpnx.update_overlays().await?,
            VpnxCommand::OpenLocalOverlay => open_local_overlay(&vpnx.overlay_path().await?)?,
            VpnxCommand::SetDpiEnabled(enabled) => vpnx.set_dpi_enabled(enabled).await?,
            VpnxCommand::SetDpiDefault(enabled) => vpnx.set_dpi_default(enabled).await?,
            VpnxCommand::SetDpiDesktop(policy) => vpnx.set_dpi_desktop(policy).await?,
            VpnxCommand::AutotuneDpi => {
                let _selected = vpnx.autotune_dpi().await?;
            }
            VpnxCommand::Select { group, proxy } => {
                vpnx.select_proxy(&group, &proxy).await?;
                refresh_groups(&vpnx, &self.data).await?;
            }
            VpnxCommand::RefreshGroups => refresh_groups(&vpnx, &self.data).await?,
            VpnxCommand::GrantTun => {
                let mihomo = vpnx.mihomo_path().await?;
                if mihomo.is_empty() {
                    bail!("mihomo is not installed");
                }
                // Through conchy-vpnx-tun, so package hooks keep the
                // capability across mihomo upgrades.
                let cmd = vpnx_client::tun_access_command(true, &mihomo);
                let status = tokio::process::Command::from(cmd)
                    .status()
                    .await
                    .context("running pkexec")?;
                if !status.success() {
                    bail!("granting TUN access failed or was cancelled");
                }
                // Lets `auto` switch from proxy to TUN. While down it only
                // re-checks the capability, so a missing subscription is fine.
                if let Err(e) = vpnx.reload().await
                    && vpnx.state().await? != "down"
                {
                    return Err(e.into());
                }
            }
            VpnxCommand::TestDelay(group) => {
                // Probes take seconds; don't hold up the queue for them.
                let members = {
                    let mut d = self.data.lock_mut();
                    let members = d
                        .groups
                        .iter()
                        .find(|g| g.name == group)
                        .map(|g| g.all.clone())
                        .unwrap_or_default();
                    if !members.is_empty() {
                        d.testing_groups.insert(group.clone());
                    }
                    members
                };
                if !members.is_empty() {
                    let data = self.data.clone();
                    let token = token.clone();
                    tokio::spawn(async move {
                        token
                            .run_until_cancelled(test_delays(vpnx, members, data.clone()))
                            .await;
                        data.lock_mut().testing_groups.remove(&group);
                    });
                }
            }
        }
        Ok(())
    }
}

impl ManagedService for VpnxSubscriber {
    fn name(&self) -> &'static str {
        "Vpnx"
    }

    fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    fn memory_bytes(&self) -> usize {
        let data = self.data.lock_ref();
        size_of::<VpnxData>()
            + data.routing_mode.len()
            + data.last_error.len()
            + data.dpi_state.len()
            + data.dpi_strategy.len()
            + data.warnings.iter().map(String::len).sum::<usize>()
            + data
                .profiles
                .iter()
                .map(|p| size_of::<VpnxProfile>() + p.id.len() + p.name.len() + p.hwid_mode.len())
                .sum::<usize>()
            + data
                .groups
                .iter()
                .map(|g| {
                    size_of::<ProxyGroup>()
                        + g.name.len()
                        + g.kind.len()
                        + g.now.len()
                        + g.all.iter().map(String::len).sum::<usize>()
                })
                .sum::<usize>()
            + data
                .delays
                .keys()
                .map(|k| k.len() + size_of::<Option<u32>>())
                .sum::<usize>()
            + data.testing_groups.iter().map(String::len).sum::<usize>()
    }

    fn start(&self) {
        let token = self.lifecycle.begin();

        let subscriber = self.clone();
        let jobs_token = token.clone();
        self.jobs.run(token.clone(), move |command| {
            let subscriber = subscriber.clone();
            let token = jobs_token.clone();
            async move { subscriber.execute(command, &token).await }
        });

        let data = self.data.clone();
        let notifications = self.notifications.clone();
        token.supervise(self.name(), move |token| {
            run(data.clone(), notifications.clone(), token)
        });
    }
}

async fn proxy(conn: &Connection) -> Result<VpnxProxy<'static>> {
    Ok(VpnxProxy::builder(conn)
        .cache_properties(CacheProperties::No)
        .build()
        .await?)
}

/// The daemon's own message, without zbus's `org.freedesktop.DBus.Error.Failed:` prefix.
fn daemon_message(err: &anyhow::Error) -> String {
    match err.downcast_ref::<zbus::Error>() {
        Some(zbus::Error::MethodError(_, Some(msg), _)) => msg.clone(),
        _ => format!("{err:#}"),
    }
}

/// Parse the daemon's `Profiles` JSON array.
pub fn parse_profiles_json(json: &str) -> Vec<VpnxProfile> {
    if json.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(json).unwrap_or_default()
}

/// Parse the daemon's `ActiveTarget` JSON (`{"kind":"profile","id":"..."}` or `{"kind":"pool"}`).
pub fn parse_active_target_json(json: &str) -> Option<VpnxActiveTarget> {
    if json.trim().is_empty() {
        return None;
    }
    serde_json::from_str(json).ok()
}

/// Parse the daemon's `Overlays` JSON array.
pub fn parse_overlays_json(json: &str) -> Vec<OverlayInfo> {
    if json.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(json).unwrap_or_default()
}

/// Parse the JSON payload returned by `autotune_dpi`.
pub fn parse_dpi_autotune_json(json: &str) -> Option<DpiStrategyInfo> {
    if json.trim().is_empty() {
        return None;
    }
    serde_json::from_str(json).ok()
}

/// One run: wait for the daemon, follow it while it is there, repeat.
async fn run(
    data: Mutable<VpnxData>,
    notifications: Option<NotificationSubscriber>,
    token: RunToken,
) -> Result<()> {
    let conn = crate::bus::session()
        .await
        .context("connecting to the session bus")?;
    let dbus = fdo::DBusProxy::new(&conn).await?;
    // Subscribe before checking, so an owner change in between is not lost.
    let mut owners = dbus
        .receive_name_owner_changed_with_args(&[(0, BUS_NAME)])
        .await?;
    token.active();

    // Installed but not running: start it through D-Bus activation, once per
    // run, so the toggle is there without any setup.
    if !dbus.name_has_owner(BusName::try_from(BUS_NAME)?).await?
        && dbus
            .list_activatable_names()
            .await?
            .iter()
            .any(|n| n.as_str() == BUS_NAME)
    {
        info!("Starting conchy-vpnxd through D-Bus activation");
        if let Err(e) = dbus
            .start_service_by_name(zbus::names::WellKnownName::try_from(BUS_NAME)?, 0)
            .await
        {
            debug!("Activating conchy-vpnxd failed: {e}");
        }
    }

    let mut notified_expire: Option<u64> = None;

    loop {
        if !dbus.name_has_owner(BusName::try_from(BUS_NAME)?).await? {
            data.set_neq(VpnxData::default());
            debug!("conchy-vpnxd is not running; waiting for it");
            loop {
                let Some(signal) = owners.next().await else {
                    bail!("NameOwnerChanged stream ended");
                };
                if signal.args()?.new_owner().is_some() {
                    break;
                }
            }
        }
        info!("Following conchy-vpnxd");
        follow(
            &conn,
            &data,
            notifications.as_ref(),
            &mut notified_expire,
            &mut owners,
        )
        .await?;
        info!("conchy-vpnxd went away");
    }
}

/// Mirror the daemon's properties until it leaves the bus.
async fn follow(
    conn: &Connection,
    data: &Mutable<VpnxData>,
    notifications: Option<&NotificationSubscriber>,
    notified_expire: &mut Option<u64>,
    owners: &mut fdo::NameOwnerChangedStream,
) -> Result<()> {
    let vpnx = proxy(conn).await?;
    let props = fdo::PropertiesProxy::builder(conn)
        .destination(BUS_NAME)?
        .path(OBJECT_PATH)?
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    let mut changes = props.receive_properties_changed().await?;
    refresh(&vpnx, data, notifications, notified_expire).await?;

    loop {
        tokio::select! {
            Some(_) = changes.next() => {
                refresh(&vpnx, data, notifications, notified_expire).await?;
            }
            owner = owners.next() => {
                let Some(signal) = owner else {
                    bail!("NameOwnerChanged stream ended");
                };
                if signal.args()?.new_owner().is_none() {
                    data.set_neq(VpnxData::default());
                    return Ok(());
                }
                // Replaced by a new instance.
                refresh(&vpnx, data, notifications, notified_expire).await?;
            }
        }
    }
}

/// Re-read all properties. They change rarely, so this beats tracking each one.
async fn refresh(
    vpnx: &VpnxProxy<'_>,
    data: &Mutable<VpnxData>,
    notifications: Option<&NotificationSubscriber>,
    notified_expire: &mut Option<u64>,
) -> Result<()> {
    let state = VpnxState::parse(&vpnx.state().await?);
    let mode = VpnxMode::parse(&vpnx.mode().await?).unwrap_or_default();
    let effective_mode = VpnxMode::parse(&vpnx.effective_mode().await?);
    let routing_mode = vpnx
        .routing_mode()
        .await
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "rule".to_string());
    let last_error = vpnx.last_error().await?;
    let warnings = vpnx.warnings().await?;
    let can_tun = vpnx.can_tun().await?;
    let mihomo_path = vpnx.mihomo_path().await?;
    // Missing on daemons older than the property: show no subscription info.
    let subscription: SubscriptionInfo = vpnx
        .subscription()
        .await
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    let overlays = vpnx
        .overlays()
        .await
        .ok()
        .map(|json| parse_overlays_json(&json))
        .unwrap_or_default();
    let overlay_path = vpnx.overlay_path().await.unwrap_or_default();
    let profiles = vpnx
        .profiles()
        .await
        .ok()
        .map(|json| parse_profiles_json(&json))
        .unwrap_or_default();
    let active_target = vpnx
        .active_target()
        .await
        .ok()
        .and_then(|json| parse_active_target_json(&json));
    let auto_fastest = vpnx.auto_fastest().await.unwrap_or(false);
    let community_rules = vpnx.community_rules().await.unwrap_or(false);
    let dpi_preferences = vpnx.dpi_preferences().await.ok();
    let dpi_enabled = vpnx.dpi_enabled().await.unwrap_or(false);
    let dpi_state = vpnx
        .dpi_state()
        .await
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "off".to_string());
    let dpi_strategy = vpnx.dpi_strategy().await.unwrap_or_default();
    let groups = if state == VpnxState::Up {
        fetch_groups(vpnx).await.unwrap_or_default()
    } else {
        Vec::new()
    };

    debug!(
        "conchy-vpnxd: {state:?}, mode {mode:?} ({effective_mode:?}), routing {routing_mode}, \
         {} profiles, {} groups, dpi {dpi_state} ({dpi_strategy}), can_tun {can_tun}",
        profiles.len(),
        groups.len(),
    );

    let prev_state = {
        let mut d = data.lock_mut();
        let prev = d.state;
        d.available = true;
        d.state = state;
        d.mode = mode;
        d.effective_mode = effective_mode;
        d.routing_mode = routing_mode;
        d.last_error = last_error.clone();
        d.warnings = warnings;
        d.can_tun = can_tun;
        d.mihomo_path = mihomo_path;
        d.subscription = subscription.clone();
        d.profiles = profiles;
        d.active_target = active_target;
        d.auto_fastest = auto_fastest;
        d.community_rules = community_rules;
        d.overlays = overlays;
        d.overlay_path = overlay_path;
        d.dpi_preferences = dpi_preferences;
        d.dpi_enabled = dpi_enabled;
        d.dpi_state = dpi_state;
        d.dpi_strategy = dpi_strategy;
        if d.groups != groups {
            d.groups = groups;
        }
        if !state.is_on() {
            d.delays.clear();
            d.testing_groups.clear();
        }
        prev
    };

    if let Some(notif) = notifications {
        maybe_notify_state_transition(notif, prev_state, state, &last_error);
        maybe_notify_subscription_expiry(notif, &subscription, notified_expire);
    }

    Ok(())
}

fn maybe_notify_state_transition(
    notif: &NotificationSubscriber,
    prev: VpnxState,
    now: VpnxState,
    last_error: &str,
) {
    if prev == VpnxState::Up && matches!(now, VpnxState::Error | VpnxState::Restarting) {
        let (summary, body) = match now {
            VpnxState::Error => (
                "VPNx disconnected with error".to_string(),
                if last_error.is_empty() {
                    "The VPN connection stopped unexpectedly.".to_string()
                } else {
                    last_error.to_string()
                },
            ),
            VpnxState::Restarting => (
                "VPNx restarting".to_string(),
                "mihomo exited unexpectedly and is restarting.".to_string(),
            ),
            _ => return,
        };
        notif.post_local(LocalSlot::VpnxAlert, summary, body);
    } else if matches!(now, VpnxState::Up | VpnxState::Down) {
        notif.clear_local(LocalSlot::VpnxAlert);
    }
}

fn maybe_notify_subscription_expiry(
    notif: &NotificationSubscriber,
    sub: &SubscriptionInfo,
    notified_expire: &mut Option<u64>,
) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();

    let Some(expire) = sub.expires().filter(|_| sub.configured) else {
        if notified_expire.take().is_some() {
            notif.clear_local(LocalSlot::VpnxSubscriptionExpiring);
        }
        return;
    };

    if expire <= now.saturating_add(EXPIRY_WARN_WINDOW_SECS) {
        if *notified_expire == Some(expire) {
            return;
        }
        *notified_expire = Some(expire);
        let (summary, body) = if expire <= now {
            (
                "VPNx subscription expired".to_string(),
                format!("{} has expired.", sub.name()),
            )
        } else {
            let remaining_secs = expire - now;
            let remaining = if remaining_secs < 3600 {
                format!("{} min", (remaining_secs / 60).max(1))
            } else if remaining_secs < 48 * 3600 {
                format!("{} h", remaining_secs / 3600)
            } else {
                format!("{} days", remaining_secs / 86400)
            };
            (
                "VPNx subscription expiring soon".to_string(),
                format!("{} expires in {remaining}.", sub.name()),
            )
        };
        notif.post_local(LocalSlot::VpnxSubscriptionExpiring, summary, body);
    } else if notified_expire.take().is_some() {
        notif.clear_local(LocalSlot::VpnxSubscriptionExpiring);
    }
}

async fn fetch_groups(vpnx: &VpnxProxy<'_>) -> Result<Vec<ProxyGroup>> {
    let mut groups: Vec<ProxyGroup> = serde_json::from_str(&vpnx.groups().await?)?;
    groups.retain(|g| g.name != "GLOBAL");
    Ok(groups)
}

/// The file is the user's to write; create it empty so the editor opens.
fn open_local_overlay(path: &str) -> Result<()> {
    if path.is_empty() {
        bail!("conchy-vpnxd is too old to report the overlay path");
    }
    let path = std::path::Path::new(path);
    if !path.exists() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(
            path,
            "# conchy-vpnx overlay, merged over the subscription.\n\
             # Keys: https://github.com/conchy-os/conchy-vpnx#merging-rules-overlays\n",
        )?;
    }
    let mut open = std::process::Command::new("xdg-open");
    open.arg(path);
    crate::spawn_reaped(open, "xdg-open").context("running xdg-open")?;
    Ok(())
}

async fn refresh_groups(vpnx: &VpnxProxy<'_>, data: &Mutable<VpnxData>) -> Result<()> {
    let groups = fetch_groups(vpnx).await?;
    data.lock_mut().groups = groups;
    Ok(())
}

async fn test_delays(vpnx: VpnxProxy<'static>, members: Vec<String>, data: Mutable<VpnxData>) {
    stream::iter(members)
        .map(|name| {
            let vpnx = vpnx.clone();
            async move {
                let delay = vpnx.delay(&name).await.ok();
                (name, delay)
            }
        })
        .buffer_unordered(DELAY_CONCURRENCY)
        // Fill rows in as results arrive.
        .for_each(|(name, delay)| {
            data.lock_mut().delays.insert(name, delay);
            async {}
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_daemon_groups() {
        let json = r#"[{"name":"Proxy","type":"Selector","now":"a","all":["a","b"]},
                       {"name":"Auto","type":"URLTest","now":"b","all":["a","b"]}]"#;
        let groups: Vec<ProxyGroup> = serde_json::from_str(json).unwrap();
        assert!(groups[0].is_selectable());
        assert!(!groups[1].is_selectable());
        assert_eq!(groups[1].now, "b");
    }

    #[test]
    fn current_server_follows_nested_groups() {
        let group = |name: &str, kind: &str, now: &str| ProxyGroup {
            name: name.into(),
            kind: kind.into(),
            now: now.into(),
            all: vec![],
        };
        let mut data = VpnxData {
            groups: vec![
                group("Blocked", "Selector", "Any"),
                group("Any", "Fallback", "FI"),
            ],
            ..Default::default()
        };
        assert_eq!(data.current_server(), Some("FI"));

        data.groups = vec![group("A", "Selector", "B"), group("B", "Selector", "A")];
        assert!(data.current_server().is_some());
        data.groups.clear();
        assert_eq!(data.current_server(), None);
    }

    #[test]
    fn parses_subscription_info() {
        let info: SubscriptionInfo = serde_json::from_str(
            r#"{"configured":true,"host":"sub.example.com","title":null,"upload":1,
                "download":2,"total":0,"expire":0,"updated_at":5,"next_update":null,
                "error":null,"added_later":1}"#,
        )
        .unwrap();
        assert_eq!(info.name(), "sub.example.com");
        assert_eq!(info.used(), 3);
        assert_eq!(
            (info.limit(), info.expires(), info.next_update),
            (None, None, None)
        );
        assert!(
            !serde_json::from_str::<SubscriptionInfo>("{}")
                .unwrap()
                .configured
        );
    }

    #[test]
    fn parses_states_and_modes() {
        assert_eq!(VpnxState::parse("up"), VpnxState::Up);
        assert_eq!(VpnxState::parse("???"), VpnxState::Down);
        assert!(VpnxState::Restarting.is_on());
        assert_eq!(VpnxMode::parse("tun"), Some(VpnxMode::Tun));
        assert_eq!(VpnxMode::parse(""), None);
    }

    #[test]
    fn parses_profiles_json_payload() {
        let json = r#"[
            {
                "id": "main",
                "name": "Main VPN",
                "host": "sub.example.com",
                "hwid_mode": "auto",
                "hwid_detected": true,
                "ignore_provider_rules": false,
                "in_pool": true,
                "active": true,
                "title": "Main",
                "upload": 100,
                "download": 200,
                "total": 1000,
                "expire": 1900000000,
                "updated_at": 1700000000
            },
            {
                "id": "backup",
                "name": "Backup",
                "host": "backup.example.org",
                "hwid_mode": "auto",
                "hwid_detected": false,
                "ignore_provider_rules": true,
                "in_pool": false,
                "active": false
            }
        ]"#;
        let profiles = parse_profiles_json(json);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].id, "main");
        assert_eq!(profiles[0].display_name(), "Main VPN");
        assert_eq!(profiles[0].hwid_label(), "Auto (Required)");
        assert_eq!(profiles[0].next_hwid_mode(), "always");
        assert_eq!(profiles[0].used(), 300);
        assert_eq!(profiles[0].limit(), Some(1000));
        assert!(profiles[0].active);
        assert!(profiles[0].in_pool);
        assert!(!profiles[0].ignore_provider_rules);

        assert_eq!(profiles[1].id, "backup");
        assert_eq!(profiles[1].hwid_label(), "Auto (No HWID)");
        assert!(profiles[1].ignore_provider_rules);
        assert!(!profiles[1].in_pool);
        assert!(parse_profiles_json("").is_empty());
    }

    #[test]
    fn parses_active_target_json_payload() {
        assert_eq!(
            parse_active_target_json(r#"{"kind":"profile","id":"main"}"#),
            Some(VpnxActiveTarget::Profile("main".into()))
        );
        assert_eq!(
            parse_active_target_json(r#"{"kind":"pool"}"#),
            Some(VpnxActiveTarget::Pool)
        );
        assert_eq!(parse_active_target_json(""), None);
    }

    #[test]
    fn parses_redacted_overlays_with_token_flag() {
        let json = r#"[
            {
                "id": "ovl-1",
                "url": "https://raw.githubusercontent.com/user/repo/main/rules.yaml",
                "label": "raw.githubusercontent.com/rules.yaml",
                "name": "rules.yaml",
                "source": "raw.githubusercontent.com",
                "has_token": true,
                "updated_at": 1700000123,
                "error": null
            },
            {
                "id": "ovl-2",
                "url": "https://example.com/public.yaml",
                "label": "example.com/public.yaml",
                "name": "public.yaml",
                "source": "example.com",
                "has_token": false,
                "builtin": true
            }
        ]"#;
        let overlays = parse_overlays_json(json);
        assert_eq!(overlays.len(), 2);
        assert_eq!(overlays[0].id, "ovl-1");
        assert_eq!(overlays[0].remove_key(), "ovl-1");
        assert!(overlays[0].has_token);
        assert!(!overlays[0].builtin);
        assert_eq!(overlays[0].label, "raw.githubusercontent.com/rules.yaml");
        assert!(!overlays[1].has_token);
        assert!(overlays[1].builtin);
        assert!(parse_overlays_json("").is_empty());
    }

    #[test]
    fn dpi_switch_can_cancel_startup_without_claiming_running() {
        let mut data = VpnxData {
            dpi_state: "starting".into(),
            dpi_preferences: Some((false, "on".into(), true)),
            ..Default::default()
        };
        assert!(data.dpi_switch_on());
        assert!(!data.is_dpi_running());
        data.dpi_preferences = Some((false, "on".into(), false));
        assert!(!data.dpi_switch_on());
        data.dpi_preferences = Some((true, "inherit".into(), true));
        assert!(data.dpi_switch_on());
        data.dpi_state = "error".into();
        assert!(!data.dpi_switch_on());
    }

    #[test]
    fn parses_dpi_autotune_json_payload() {
        let info = parse_dpi_autotune_json(
            r#"{"id":"tls-split-seqovl","name":"TLS split + seqovl","description":"Split ClientHello with sequence overlap"}"#,
        )
        .unwrap();
        assert_eq!(info.id, "tls-split-seqovl");
        assert_eq!(info.name, "TLS split + seqovl");
        assert_eq!(info.description, "Split ClientHello with sequence overlap");
        assert_eq!(info.state, "");

        let with_state = parse_dpi_autotune_json(
            r#"{"id":"tls-split-seqovl","name":"TLS split + seqovl","state":"running"}"#,
        )
        .unwrap();
        assert_eq!(with_state.description, "");
        assert_eq!(with_state.state, "running");
        assert!(parse_dpi_autotune_json("").is_none());
    }

    #[test]
    fn notifies_on_unexpected_disconnect_and_expiry() {
        let notif = NotificationSubscriber::new();
        maybe_notify_state_transition(&notif, VpnxState::Up, VpnxState::Error, "mihomo failed");
        assert_eq!(notif.get().notifications.len(), 1);
        assert_eq!(
            notif.get().notifications[0].summary,
            "VPNx disconnected with error"
        );
        maybe_notify_state_transition(&notif, VpnxState::Error, VpnxState::Up, "");
        assert!(notif.get().notifications.is_empty());

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expiring = SubscriptionInfo {
            configured: true,
            title: Some("Main".into()),
            expire: Some(now + 24 * 3600),
            ..Default::default()
        };
        let mut notified_expire = None;
        maybe_notify_subscription_expiry(&notif, &expiring, &mut notified_expire);
        assert_eq!(notif.get().notifications.len(), 1);
        assert_eq!(notified_expire, expiring.expire);
        // Second call with same expiry does not duplicate.
        maybe_notify_subscription_expiry(&notif, &expiring, &mut notified_expire);
        assert_eq!(notif.get().notifications.len(), 1);
    }

    #[test]
    fn debug_redacts_secret_urls_and_tokens() {
        let secret_url = "https://sub.example.com/very-secret-subscription-key?token=xyz";
        let secret_token = "ghp_super_secret_bearer_token_987654";

        let set_sub = format!("{:?}", VpnxCommand::SetSubscription(secret_url.into()));
        assert!(!set_sub.contains(secret_url));
        assert!(!set_sub.contains("very-secret-subscription-key"));
        assert!(set_sub.contains("<redacted>"));

        let add_profile = format!(
            "{:?}",
            VpnxCommand::AddProfile {
                name: "Primary".into(),
                url: secret_url.into(),
                hwid_mode: "auto".into(),
                in_pool: true,
                ignore_provider_rules: false,
            }
        );
        assert!(!add_profile.contains(secret_url));
        assert!(!add_profile.contains("very-secret-subscription-key"));
        assert!(add_profile.contains("<redacted>"));
        assert!(add_profile.contains("Primary"));
        assert!(add_profile.contains("auto"));

        let add_overlay = format!("{:?}", VpnxCommand::AddOverlay(secret_url.into()));
        assert!(!add_overlay.contains(secret_url));
        assert!(add_overlay.contains("<redacted>"));

        let add_overlay_token = format!(
            "{:?}",
            VpnxCommand::AddOverlayWithToken(secret_url.into(), secret_token.into())
        );
        assert!(!add_overlay_token.contains(secret_url));
        assert!(!add_overlay_token.contains(secret_token));
        assert!(add_overlay_token.contains("<redacted>"));
    }
}
