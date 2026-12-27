//! VPN (`conchy-vpnx`: mihomo + zapret2) launcher module (`;vpnx`).
//!
//! Control the VPN connection, routing & transport modes, proxy groups/nodes,
//! subscription profiles & multi-profile pool, rule overlays, and Zapret2 DPI bypass.

pub mod config;
pub mod pages;

use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{AnyElement, Context, MouseButton, Window, div, prelude::*, px};
use services::{
    OverlayInfo, ProxyGroup, VpnxActiveTarget, VpnxCommand, VpnxData, VpnxMode, VpnxProfile,
    VpnxState, VpnxSubscriber,
};
use ui::{
    ActiveTheme, Color, Icon, IconName, IconSize, Label, LabelCommon, Radius, Spacing, TextSize,
};

use self::config::VpnxModuleConfig;
use self::pages::{GroupNodesPage, ProfileDetailPage, SecretPromptPage};
use crate::language::tr;
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{
    Accessory, Content, Detail, EmptyView, Item, List, Metadata, Section,
};
use crate::launcher::modules::config::prompt_page::PromptPage;
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};
use crate::state::{AppState, watch};

const ROUTING_MODES: &[&str] = &["rule", "global", "direct"];

pub fn descriptor(config: &VpnxModuleConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "vpnx",
            prefix: config.prefix.clone().into(),
            name: "VPN",
            icon: IconName::Shield,
            description: "Control conchy-vpnx (mihomo + zapret2): proxies, profiles, rules, and DPI bypass",
            default: false,
            in_help: true,
        },
        VpnxModule::new,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VpnxView {
    Overview,
    Profiles,
    Rules,
    Dpi,
}

impl VpnxView {
    pub const ALL: [VpnxView; 4] = [
        VpnxView::Overview,
        VpnxView::Profiles,
        VpnxView::Rules,
        VpnxView::Dpi,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => crate::language::text("Overview"),
            Self::Profiles => crate::language::text("Profiles"),
            Self::Rules => crate::language::text("Rules"),
            Self::Dpi => "DPI",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Overview => Self::Profiles,
            Self::Profiles => Self::Rules,
            Self::Rules => Self::Dpi,
            Self::Dpi => Self::Overview,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlobalActionKind {
    OverviewView,
    ProfilesView,
    RulesView,
    DpiView,
    RefreshGroups,
    ToggleVpn,
    ToggleDpi,
}

const GLOBAL_ACTION_SPECS: &[(GlobalActionKind, &str, IconName, &str)] = &[
    (
        GlobalActionKind::OverviewView,
        "Overview View",
        IconName::Shield,
        "ctrl-1",
    ),
    (
        GlobalActionKind::ProfilesView,
        "Profiles View",
        IconName::User,
        "ctrl-2",
    ),
    (
        GlobalActionKind::RulesView,
        "Rules View",
        IconName::Layers,
        "ctrl-3",
    ),
    (
        GlobalActionKind::DpiView,
        "DPI View",
        IconName::Zap,
        "ctrl-4",
    ),
    (
        GlobalActionKind::RefreshGroups,
        "Refresh Proxy Groups",
        IconName::Refresh,
        "ctrl-r",
    ),
    (
        GlobalActionKind::ToggleVpn,
        "Toggle VPN Up / Down",
        IconName::Power,
        "ctrl-t",
    ),
    (
        GlobalActionKind::ToggleDpi,
        "Toggle Zapret2 DPI Bypass",
        IconName::Zap,
        "ctrl-g",
    ),
];

pub struct VpnxModule {
    view: VpnxView,
    service: VpnxSubscriber,
    data: VpnxData,
    pending: Vec<VpnxCommand>,
}

impl VpnxModule {
    fn new(cx: &mut Context<Self>) -> Self {
        let service = AppState::vpnx(cx).clone();
        let data = service.get();
        let pending = service.pending();

        if data.state == VpnxState::Up {
            service.dispatch(VpnxCommand::RefreshGroups);
        }

        watch(cx, service.subscribe(), |this, data, cx| {
            this.data = data;
            cx.notify();
        });
        watch(cx, service.pending_signal(), |this, pending, cx| {
            this.pending = pending;
            cx.notify();
        });

        Self {
            view: VpnxView::Overview,
            service,
            data,
            pending,
        }
    }

    fn set_view(&mut self, view: VpnxView, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            cx.notify();
        }
    }

    fn toggle_vpn(&self) {
        if self.data.state.is_on() {
            self.service.dispatch(VpnxCommand::Down);
        } else {
            self.service.dispatch(VpnxCommand::Up);
        }
    }

    fn toggle_dpi(&self) {
        self.service
            .dispatch(VpnxCommand::SetDpiEnabled(!self.data.dpi_switch_on()));
    }

    fn global_actions(&self, cx: &Context<Self>) -> Vec<Action> {
        GLOBAL_ACTION_SPECS
            .iter()
            .filter(|&&(kind, _, _, _)| {
                !matches!(
                    (kind, self.view),
                    (GlobalActionKind::OverviewView, VpnxView::Overview)
                        | (GlobalActionKind::ProfilesView, VpnxView::Profiles)
                        | (GlobalActionKind::RulesView, VpnxView::Rules)
                        | (GlobalActionKind::DpiView, VpnxView::Dpi)
                )
            })
            .map(|&(kind, title, icon, shortcut)| {
                Action::listener(title, cx, move |this, _, cx| {
                    match kind {
                        GlobalActionKind::OverviewView => this.set_view(VpnxView::Overview, cx),
                        GlobalActionKind::ProfilesView => this.set_view(VpnxView::Profiles, cx),
                        GlobalActionKind::RulesView => this.set_view(VpnxView::Rules, cx),
                        GlobalActionKind::DpiView => this.set_view(VpnxView::Dpi, cx),
                        GlobalActionKind::RefreshGroups => {
                            this.service.dispatch(VpnxCommand::RefreshGroups);
                        }
                        GlobalActionKind::ToggleVpn => this.toggle_vpn(),
                        GlobalActionKind::ToggleDpi => this.toggle_dpi(),
                    }
                    Outcome::Stay
                })
                .icon(icon)
                .shortcut(shortcut)
            })
            .collect()
    }

    fn attach_global_actions(&self, panel: ActionPanel, cx: &Context<Self>) -> ActionPanel {
        panel.section("VPN", self.global_actions(cx))
    }

    // -----------------------------------------------------------------------
    // View 1: Overview
    // -----------------------------------------------------------------------

    fn build_quick_control_items(&self, query: &str, cx: &Context<Self>) -> Vec<Item> {
        let mut items = Vec::new();

        // 1. Connect / Disconnect VPN
        let is_on = self.data.state.is_on();
        let (vpn_title, vpn_sub, vpn_badge, vpn_color) = match self.data.state {
            VpnxState::Up => (
                crate::language::text("Disconnect VPN"),
                self.data
                    .current_server()
                    .unwrap_or("Active proxy")
                    .to_string(),
                "Up",
                Color::Success,
            ),
            VpnxState::Starting => (
                "Stop VPN (Starting…)",
                "mihomo is starting up".to_string(),
                "Starting",
                Color::Warning,
            ),
            VpnxState::Restarting => (
                "Stop VPN (Restarting…)",
                "mihomo is restarting".to_string(),
                "Restarting",
                Color::Warning,
            ),
            VpnxState::Error => (
                crate::language::text("Connect VPN"),
                if self.data.last_error.is_empty() {
                    "Last start failed — press Enter to retry".to_string()
                } else {
                    self.data.last_error.clone()
                },
                "Error",
                Color::Error,
            ),
            VpnxState::Down => (
                crate::language::text("Connect VPN"),
                format!(
                    "{} · {}",
                    self.data.mode.label(),
                    routing_mode_label(self.data.routing_mode_or_default())
                ),
                "Down",
                Color::Muted,
            ),
        };

        if (is_on || !self.data.profiles.is_empty() || !self.data.groups.is_empty())
            && matches_query(
                query,
                &[
                    vpn_title,
                    &vpn_sub,
                    "connect",
                    "disconnect",
                    "toggle",
                    "vpn",
                    "up",
                    "down",
                ],
            )
        {
            let service = self.service.clone();
            let toggle_action = Action::new(
                if is_on {
                    crate::language::text("Disconnect VPN")
                } else {
                    crate::language::text("Connect VPN")
                },
                move |_, _| {
                    if is_on {
                        service.dispatch(VpnxCommand::Down);
                    } else {
                        service.dispatch(VpnxCommand::Up);
                    }
                    Outcome::Stay
                },
            )
            .icon(IconName::Power);

            let detail = Detail::new()
                .markdown(format!(
                    "## VPN connection\n\nPress Enter to {} the connection. Change your subscription in Profiles.",
                    if is_on { "stop" } else { "start" }
                ))
                .metadata(Metadata::label("State", vpn_badge).color(vpn_color))
                .metadata(Metadata::label(
                    crate::language::text("Server"),
                    self.data.current_server().unwrap_or("—").to_string(),
                ))
                .metadata(Metadata::label(
                    "Active Target",
                    active_target_label(&self.data),
                ));

            items.push(
                Item::new("vpnx-ctrl-power", vpn_title)
                    .subtitle(vpn_sub)
                    .icon(IconName::Power)
                    .accessory(Accessory::tag(vpn_badge).color(vpn_color))
                    .detail(detail)
                    .actions(
                        self.attach_global_actions(ActionPanel::new().action(toggle_action), cx),
                    ),
            );
        }

        // 2. Routing Mode
        let current_routing = self.data.routing_mode_or_default();
        let next_routing = next_routing_mode(current_routing);
        if matches_query(
            query,
            &[
                crate::language::text("Routing Mode"),
                current_routing,
                "rule",
                "global",
                "direct",
                "routing",
            ],
        ) {
            let svc_cycle = self.service.clone();
            let mut panel = ActionPanel::new().action(
                Action::new(
                    format!(
                        "Cycle Routing Mode (-> {})",
                        routing_mode_label(next_routing)
                    ),
                    move |_, _| {
                        svc_cycle.dispatch(VpnxCommand::SetRoutingMode(next_routing.to_string()));
                        Outcome::Stay
                    },
                )
                .icon(IconName::GitBranch),
            );

            for &mode in ROUTING_MODES {
                let svc = self.service.clone();
                panel = panel.action(
                    Action::new(
                        format!("Set Routing: {}", routing_mode_label(mode)),
                        move |_, _| {
                            svc.dispatch(VpnxCommand::SetRoutingMode(mode.to_string()));
                            Outcome::Stay
                        },
                    )
                    .icon(IconName::GitBranch),
                );
            }

            let detail = Detail::new()
                .markdown("## Routing Mode\n\n- Rule: match domains/IPs using active rule layers\n- Global: send all traffic through the selected proxy\n- Direct: bypass proxies for all traffic")
                .metadata(Metadata::label("Current", routing_mode_label(current_routing)).color(Color::Accent));

            items.push(
                Item::new("vpnx-ctrl-routing", crate::language::text("Routing Mode"))
                    .subtitle(format!(
                        "{} · next: {}",
                        routing_mode_label(current_routing),
                        routing_mode_label(next_routing)
                    ))
                    .icon(IconName::GitBranch)
                    .accessory(
                        Accessory::tag(routing_mode_label(current_routing)).color(Color::Accent),
                    )
                    .detail(detail)
                    .actions(self.attach_global_actions(panel, cx)),
            );
        }

        // 3. Transport Mode
        let next_transport = next_transport_mode(self.data.mode);
        let eff_label = self
            .data
            .effective_mode
            .map(|m| m.label())
            .unwrap_or("Inactive");
        if matches_query(
            query,
            &[
                crate::language::text("Transport Mode"),
                self.data.mode.label(),
                eff_label,
                "tun",
                "proxy",
                "auto",
                "grant tun",
                "pkexec",
            ],
        ) {
            let svc_cycle = self.service.clone();
            let mut panel = ActionPanel::new().action(
                Action::new(
                    format!("Cycle Transport Mode (-> {})", next_transport.label()),
                    move |_, _| {
                        svc_cycle.dispatch(VpnxCommand::SetMode(next_transport));
                        Outcome::Stay
                    },
                )
                .icon(IconName::Network),
            );

            for mode in VpnxMode::ALL {
                let svc = self.service.clone();
                panel = panel.action(
                    Action::new(format!("Set Transport: {}", mode.label()), move |_, _| {
                        svc.dispatch(VpnxCommand::SetMode(mode));
                        Outcome::Stay
                    })
                    .icon(IconName::Network),
                );
            }

            if !self.data.can_tun {
                let svc_grant = self.service.clone();
                panel = panel.action(
                    Action::new("Grant TUN Access (pkexec)", move |_, _| {
                        svc_grant.dispatch(VpnxCommand::GrantTun);
                        Outcome::Stay
                    })
                    .icon(IconName::Shield),
                );
            }

            let mut item = Item::new(
                "vpnx-ctrl-transport",
                crate::language::text("Transport Mode"),
            )
            .subtitle(if self.data.can_tun {
                format!("{} · active: {eff_label}", self.data.mode.label())
            } else {
                format!("Active: {eff_label} · TUN cap missing")
            })
            .icon(IconName::Network)
            .accessory(Accessory::tag(self.data.mode.label()).color(Color::Info));

            if !self.data.can_tun {
                item = item.accessory(Accessory::tag("No TUN Cap").color(Color::Warning));
            }

            let detail = Detail::new()
                .markdown("## Transport Mode\n\n- Auto: uses TUN when CAP_NET_ADMIN is granted, otherwise system proxy\n- TUN: full system-wide virtual interface\n- Proxy: local HTTP/SOCKS5 proxy")
                .metadata(Metadata::label("Configured", self.data.mode.label()))
                .metadata(Metadata::label("Effective", eff_label))
                .metadata(
                    Metadata::label("TUN Capability", if self.data.can_tun { "Granted" } else { "Missing" })
                        .color(if self.data.can_tun { Color::Success } else { Color::Warning }),
                );

            items.push(
                item.detail(detail)
                    .actions(self.attach_global_actions(panel, cx)),
            );
        }

        // 4. Zapret2 DPI Bypass
        let (dpi_badge, dpi_color) = dpi_status_badge(&self.data);
        if matches_query(
            query,
            &[
                "Zapret",
                "dpi",
                "zapret",
                "nfqws2",
                &self.data.dpi_state,
                &self.data.dpi_strategy,
            ],
        ) {
            let svc_toggle = self.service.clone();
            let next_enabled = !self.data.dpi_switch_on();
            let svc_tune = self.service.clone();

            let panel = ActionPanel::new()
                .action(
                    Action::new(
                        if next_enabled {
                            "Enable Zapret2 DPI Bypass"
                        } else {
                            "Disable Zapret2 DPI Bypass"
                        },
                        move |_, _| {
                            svc_toggle.dispatch(VpnxCommand::SetDpiEnabled(next_enabled));
                            Outcome::Stay
                        },
                    )
                    .icon(IconName::Zap),
                )
                .action(
                    Action::new("Auto-tune DPI Strategy", move |_, _| {
                        svc_tune.dispatch(VpnxCommand::AutotuneDpi);
                        Outcome::Stay
                    })
                    .icon(IconName::Sparkles),
                );

            let subtitle = if !self.data.dpi_strategy.is_empty() {
                self.data.dpi_strategy.clone()
            } else if self.data.dpi_state == "starting" {
                tr("Waiting for network", "Ожидание сети").to_string()
            } else if self.data.dpi_enabled {
                "Zapret2 (nfqws2) active".to_string()
            } else {
                "Off · Enter to enable".to_string()
            };

            let detail = Detail::new()
                .markdown("## Zapret2 DPI Bypass\n\nRuns nfqws2 packet desynchronization either standalone or alongside mihomo.")
                .metadata(Metadata::label("Status", dpi_badge).color(dpi_color))
                .metadata(Metadata::label(
                    "Strategy",
                    if self.data.dpi_strategy.is_empty() {
                        "—"
                    } else {
                        &self.data.dpi_strategy
                    }
                    .to_string(),
                ));

            items.push(
                Item::new("vpnx-ctrl-dpi", "Zapret")
                    .subtitle(subtitle)
                    .icon(IconName::Zap)
                    .accessory(Accessory::tag(dpi_badge).color(dpi_color))
                    .detail(detail)
                    .actions(self.attach_global_actions(panel, cx)),
            );
        }

        items
    }

    fn build_group_items(&self, query: &str, cx: &Context<Self>) -> Vec<Item> {
        self.data
            .groups
            .iter()
            .filter(|g| matches_query(query, &[&g.name, &g.kind, &g.now]))
            .map(|group| {
                let is_testing = self.data.testing_groups.contains(&group.name);
                let delay = self.data.delays.get(&group.now).copied();
                let group_for_push = group.name.clone();
                let group_for_test = group.name.clone();
                let svc_test = self.service.clone();

                let panel = ActionPanel::new()
                    .action(
                        Action::push("Open Group Nodes", move |cx| {
                            GroupNodesPage::new(group_for_push.clone(), cx)
                        })
                        .icon(IconName::ChevronRight),
                    )
                    .action(
                        Action::new("Test Latency", move |_, _| {
                            svc_test.dispatch(VpnxCommand::TestDelay(group_for_test.clone()));
                            Outcome::Stay
                        })
                        .icon(IconName::Timer),
                    );

                let subtitle = if group.now.is_empty() {
                    format!("{} · {} nodes", group.kind, group.all.len())
                } else {
                    format!("{} · {} ({} nodes)", group.kind, group.now, group.all.len())
                };

                let mut item = Item::new(format!("vpnx-group-{}", group.name), group.name.clone())
                    .subtitle(subtitle)
                    .icon(IconName::Globe)
                    .accessory(Accessory::tag(group.kind.clone()).color(if group.is_selectable() {
                        Color::Accent
                    } else {
                        Color::Muted
                    }));

                if let Some((label, color)) = format_delay_label(delay, is_testing) {
                    item = item.accessory(Accessory::tag(label).color(color));
                }

                let mut detail = Detail::new()
                    .markdown(format!(
                        "## {}\n\nPress Enter to browse and switch among {} member nodes, or Shift+Enter to measure latencies.",
                        group.name,
                        group.all.len()
                    ))
                    .metadata(Metadata::label("Kind", group.kind.clone()))
                    .metadata(Metadata::label(
                        "Current Node",
                        if group.now.is_empty() { "—" } else { &group.now }.to_string(),
                    ))
                    .metadata(Metadata::label("Members", group.all.len().to_string()));

                if let Some((label, color)) = format_delay_label(delay, is_testing) {
                    detail = detail.metadata(Metadata::label("Latency", label).color(color));
                }

                item.detail(detail)
                    .actions(self.attach_global_actions(panel, cx))
            })
            .collect()
    }

    fn build_matching_node_items(&self, query: &str, cx: &Context<Self>) -> Vec<Item> {
        let matches = find_matching_selectable_nodes(&self.data.groups, query);
        matches
            .into_iter()
            .map(|(group, node)| {
                let is_active = node == group.now;
                let is_testing = self.data.testing_groups.contains(&group.name);
                let delay = self.data.delays.get(node).copied();

                let svc_select = self.service.clone();
                let gname_select = group.name.clone();
                let proxy_select = node.to_string();

                let gname_push = group.name.clone();
                let svc_test = self.service.clone();
                let gname_test = group.name.clone();

                let panel = ActionPanel::new()
                    .action(
                        Action::new(format!("Select in {}", group.name), move |_, _| {
                            svc_select.dispatch(VpnxCommand::Select {
                                group: gname_select.clone(),
                                proxy: proxy_select.clone(),
                            });
                            Outcome::Stay
                        })
                        .icon(IconName::Check),
                    )
                    .action(
                        Action::push(format!("Open Group “{}”", group.name), move |cx| {
                            GroupNodesPage::new(gname_push.clone(), cx)
                        })
                        .icon(IconName::ChevronRight),
                    )
                    .action(
                        Action::new("Test Group Latency", move |_, _| {
                            svc_test.dispatch(VpnxCommand::TestDelay(gname_test.clone()));
                            Outcome::Stay
                        })
                        .icon(IconName::Timer),
                    );

                let mut item = Item::new(
                    format!("vpnx-search-node-{}-{}", group.name, node),
                    node.to_string(),
                )
                .subtitle(format!("Group: {} ({})", group.name, group.kind))
                .icon(if is_active {
                    IconName::CheckCircle
                } else {
                    IconName::Server
                });

                if is_active {
                    item = item.accessory(Accessory::tag("Active").color(Color::Success));
                }
                if let Some((label, color)) = format_delay_label(delay, is_testing) {
                    item = item.accessory(Accessory::tag(label).color(color));
                }

                item.actions(self.attach_global_actions(panel, cx))
            })
            .collect()
    }

    fn add_profile_action(&self) -> Action {
        let svc = self.service.clone();
        Action::new("Add Profile…", move |_, cx| {
            let svc_step2 = svc.clone();
            PromptPage::ask(
                cx,
                "Add Profile — Step 1/2: Name",
                "Enter a display name for the new profile…",
                "Next: Subscription URL",
                String::new(),
                |input| {
                    if input.trim().is_empty() {
                        Err("Profile name cannot be empty".to_string())
                    } else {
                        Ok(())
                    }
                },
                move |name, cx| {
                    let svc_submit = svc_step2.clone();
                    SecretPromptPage::ask_url(
                        cx,
                        format!("Add Profile “{name}” — Step 2/2: URL"),
                        "Paste subscription URL (http:// or https://)…",
                        "Add Profile",
                        move |url, _| {
                            svc_submit.dispatch(VpnxCommand::AddProfile {
                                name: name.clone(),
                                url,
                                hwid_mode: "auto".to_string(),
                                in_pool: true,
                                ignore_provider_rules: false,
                            });
                            Outcome::PopMany(2)
                        },
                    )
                },
            )
        })
        .icon(IconName::Plus)
    }

    fn render_overview(&self, query: &str, cx: &Context<Self>) -> Content {
        let q = query.trim();
        let quick_items = self.build_quick_control_items(q, cx);
        let group_items = self.build_group_items(q, cx);
        let node_items = if q.is_empty() {
            Vec::new()
        } else {
            self.build_matching_node_items(q, cx)
        };

        let mut list = List::new()
            .filtering(false)
            .show_detail(false)
            .loading(!self.pending.is_empty() || !self.data.testing_groups.is_empty())
            .placeholder("Find a server or control…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(
                EmptyView::new("No matching VPN controls or nodes")
                    .description("Try another query or switch tabs with Ctrl+1..4")
                    .icon(IconName::Shield),
            );

        if q.is_empty() {
            if self.data.profiles.is_empty()
                && group_items.is_empty()
                && matches!(self.data.state, VpnxState::Down)
            {
                list = list.section(Section::new("Get started").items(vec![
                        Item::new("vpnx-setup", crate::language::text("Add a VPN profile"))
                            .icon(IconName::Plus)
                            .subtitle("Import subscription")
                            .actions(self.attach_global_actions(
                                ActionPanel::new().action(self.add_profile_action()),
                                cx,
                            )),
                    ]));
            }
            if !quick_items.is_empty() {
                list = list.section(Section::new("Controls").items(quick_items));
            }
            if !group_items.is_empty() {
                list = list.section(
                    Section::new("Proxy Groups")
                        .subtitle(group_items.len().to_string())
                        .items(group_items),
                );
            }
        } else {
            if !node_items.is_empty() {
                list = list.section(
                    Section::new("Proxy Nodes")
                        .subtitle(node_items.len().to_string())
                        .items(node_items),
                );
            }
            if !group_items.is_empty() {
                list = list.section(
                    Section::new("Proxy Groups")
                        .subtitle(group_items.len().to_string())
                        .items(group_items),
                );
            }
            if !quick_items.is_empty() {
                list = list.section(Section::new("Controls").items(quick_items));
            }
        }

        list.into()
    }

    // -----------------------------------------------------------------------
    // View 2: Profiles
    // -----------------------------------------------------------------------

    fn render_profiles(&self, query: &str, cx: &Context<Self>) -> Content {
        let pool_active = matches!(self.data.active_target, Some(VpnxActiveTarget::Pool));
        let in_pool_count = self.data.profiles.iter().filter(|p| p.in_pool).count();

        // Section 1: Active Target
        let mut target_items = Vec::new();
        if matches_query(query, &["Multi-Profile Pool", "pool", "aggregate", "multi"]) {
            let svc_pool = self.service.clone();
            let svc_fastest = self.service.clone();
            let next_fastest = !self.data.auto_fastest;

            let panel = ActionPanel::new()
                .action(
                    Action::new("Activate Multi-Profile Pool", move |_, _| {
                        svc_pool.dispatch(VpnxCommand::UsePool);
                        Outcome::Stay
                    })
                    .icon(IconName::Layers),
                )
                .action(
                    Action::new(
                        if next_fastest {
                            "Enable Auto Fastest / Failover"
                        } else {
                            "Disable Auto Fastest / Failover"
                        },
                        move |_, _| {
                            svc_fastest.dispatch(VpnxCommand::SetAutoFastest(next_fastest));
                            Outcome::Stay
                        },
                    )
                    .icon(IconName::Zap),
                );

            let mut item = Item::new("vpnx-target-pool", "Multi-Profile Pool")
                .subtitle(format!(
                    "{in_pool_count} of {} profiles in pool · combines nodes from all pooled profiles",
                    self.data.profiles.len()
                ))
                .icon(IconName::Layers);

            if pool_active {
                item = item.accessory(Accessory::tag("Active").color(Color::Success));
            }
            item = item.accessory(Accessory::text(format!("{in_pool_count} in pool")));

            let detail = Detail::new()
                .markdown("## Multi-Profile Pool\n\nMerges proxies from every profile marked In Pool into one unified configuration.")
                .metadata(Metadata::label("Status", if pool_active { "Active" } else { "Inactive" }).color(if pool_active { Color::Success } else { Color::Muted }))
                .metadata(Metadata::label("Profiles in Pool", in_pool_count.to_string()))
                .metadata(Metadata::label("Auto Fastest / Failover", if self.data.auto_fastest { crate::language::text("Enabled") } else { crate::language::text("Disabled") }));

            target_items.push(
                item.detail(detail)
                    .actions(self.attach_global_actions(panel, cx)),
            );
        }

        if matches_query(
            query,
            &[
                "Auto Fastest & Failover",
                "fastest",
                "failover",
                "urltest",
                "auto",
            ],
        ) {
            let svc = self.service.clone();
            let next_val = !self.data.auto_fastest;
            let panel = ActionPanel::new().action(
                Action::new(
                    if next_val {
                        "Enable Auto Fastest & Failover"
                    } else {
                        "Disable Auto Fastest & Failover"
                    },
                    move |_, _| {
                        svc.dispatch(VpnxCommand::SetAutoFastest(next_val));
                        Outcome::Stay
                    },
                )
                .icon(IconName::Zap),
            );

            target_items.push(
                Item::new("vpnx-target-auto-fastest", "Auto Fastest & Failover")
                    .subtitle("Automatically generate Fastest (URLTest) and Failover proxy groups")
                    .icon(IconName::Zap)
                    .accessory(
                        Accessory::tag(if self.data.auto_fastest { crate::language::text("On") } else { crate::language::text("Off") }).color(
                            if self.data.auto_fastest {
                                Color::Success
                            } else {
                                Color::Muted
                            },
                        ),
                    )
                    .detail(
                        Detail::new()
                            .markdown("## Auto Fastest & Failover\n\nAdds automatic lowest-latency and fallback groups across your subscription nodes.")
                            .metadata(Metadata::label(
                                "State",
                                if self.data.auto_fastest { crate::language::text("Enabled") } else { crate::language::text("Disabled") },
                            )),
                    )
                    .actions(self.attach_global_actions(panel, cx)),
            );
        }

        // Section 2: Profiles
        let profile_items: Vec<Item> = self
            .data
            .profiles
            .iter()
            .filter(|p| profile_matches_query(p, query))
            .map(|profile| {
                let id_push = profile.id.clone();
                let id_use = profile.id.clone();
                let id_upd = profile.id.clone();
                let id_pool = profile.id.clone();
                let id_hwid = profile.id.clone();
                let next_in_pool = !profile.in_pool;
                let next_hwid = profile.next_hwid_mode().to_string();

                let svc_use = self.service.clone();
                let svc_upd = self.service.clone();
                let svc_pool = self.service.clone();
                let svc_hwid = self.service.clone();

                let panel = ActionPanel::new()
                    .action(
                        Action::push("Manage Profile", move |cx| {
                            ProfileDetailPage::new(id_push.clone(), cx)
                        })
                        .icon(IconName::ChevronRight),
                    )
                    .action(
                        Action::new("Activate Profile", move |_, _| {
                            svc_use.dispatch(VpnxCommand::UseProfile(id_use.clone()));
                            Outcome::Stay
                        })
                        .icon(IconName::CheckCircle),
                    )
                    .action(
                        Action::new("Update Subscription", move |_, _| {
                            svc_upd.dispatch(VpnxCommand::UpdateProfile(id_upd.clone()));
                            Outcome::Stay
                        })
                        .icon(IconName::Refresh),
                    )
                    .action(
                        Action::new(
                            if next_in_pool {
                                "Add to Pool"
                            } else {
                                "Remove from Pool"
                            },
                            move |_, _| {
                                svc_pool.dispatch(VpnxCommand::SetProfileInPool(
                                    id_pool.clone(),
                                    next_in_pool,
                                ));
                                Outcome::Stay
                            },
                        )
                        .icon(IconName::Layers),
                    )
                    .action(
                        Action::new(format!("Cycle HWID (-> {next_hwid})"), move |_, _| {
                            svc_hwid.dispatch(VpnxCommand::SetProfileHwidMode(
                                id_hwid.clone(),
                                next_hwid.clone(),
                            ));
                            Outcome::Stay
                        })
                        .icon(IconName::Sliders),
                    );

                let mut sub_parts = Vec::new();
                if let Some(host) = &profile.host {
                    sub_parts.push(host.clone());
                }
                if let Some(traffic) = format_traffic(profile.used(), profile.limit()) {
                    sub_parts.push(traffic);
                }
                if let Some(exp) = profile.expires().map(format_expiry) {
                    sub_parts.push(format!("Exp: {exp}"));
                }

                let mut item = Item::new(
                    format!("vpnx-profile-{}", profile.id),
                    profile.display_name().to_string(),
                )
                .subtitle(if sub_parts.is_empty() {
                    format!("HWID: {}", profile.hwid_label())
                } else {
                    sub_parts.join(" · ")
                })
                .icon(if profile.active {
                    IconName::CheckCircle
                } else {
                    IconName::User
                });

                if profile.active {
                    item = item.accessory(Accessory::tag("Active").color(Color::Success));
                }
                if profile.in_pool {
                    item = item.accessory(Accessory::tag("Pool").color(Color::Accent));
                }
                item = item.accessory(Accessory::tag(profile.hwid_label()).color(Color::Muted));

                let mut detail = Detail::new()
                    .markdown(format!("## {}", profile.display_name()))
                    .metadata(Metadata::label(
                        "Host",
                        profile.host.as_deref().unwrap_or("—").to_string(),
                    ))
                    .metadata(Metadata::label("HWID Mode", profile.hwid_label()))
                    .metadata(Metadata::label(
                        "In Pool",
                        if profile.in_pool { "Yes" } else { "No" },
                    ));

                if let Some(traffic) = format_traffic(profile.used(), profile.limit()) {
                    detail = detail.metadata(Metadata::label("Traffic", traffic));
                }
                if let Some(exp) = profile.expires().map(format_expiry) {
                    detail = detail.metadata(Metadata::label("Expires", exp));
                }

                item.detail(detail)
                    .actions(self.attach_global_actions(panel, cx))
            })
            .collect();

        // Section 3: Actions
        let mut action_items = Vec::new();
        if matches_query(query, &["Add Profile", "new", "subscribe", "url"]) {
            let add_action = self.add_profile_action();
            action_items.push(
                Item::new("vpnx-act-add-profile", "Add Profile…")
                    .subtitle("Create a new subscription profile (name + masked subscription URL)")
                    .icon(IconName::Plus)
                    .actions(self.attach_global_actions(ActionPanel::new().action(add_action), cx)),
            );
        }

        if matches_query(
            query,
            &["Update Active Subscription", "update", "refresh", "sync"],
        ) {
            let svc = self.service.clone();
            action_items.push(
                Item::new("vpnx-act-update-sub", "Update Active Subscription")
                    .subtitle("Fetch the latest nodes and traffic info for the active target")
                    .icon(IconName::Refresh)
                    .actions(
                        self.attach_global_actions(
                            ActionPanel::new().action(
                                Action::new("Update Active Subscription", move |_, _| {
                                    svc.dispatch(VpnxCommand::UpdateSubscription);
                                    Outcome::Stay
                                })
                                .icon(IconName::Refresh),
                            ),
                            cx,
                        ),
                    ),
            );
        }

        if matches_query(query, &["Set Subscription URL", "url", "replace"]) {
            let svc = self.service.clone();
            let set_url_action = Action::new("Set Subscription URL…", move |_, cx| {
                let svc_submit = svc.clone();
                SecretPromptPage::ask_url(
                    cx,
                    "Set Subscription URL",
                    "Paste subscription URL (http:// or https://)…",
                    "Set Subscription URL",
                    move |url, _| {
                        svc_submit.dispatch(VpnxCommand::SetSubscription(url));
                        Outcome::Pop
                    },
                )
            })
            .icon(IconName::Link);

            action_items.push(
                Item::new("vpnx-act-set-sub-url", "Set Subscription URL…")
                    .subtitle("Replace the legacy single-subscription URL (input is masked)")
                    .icon(IconName::Link)
                    .actions(
                        self.attach_global_actions(ActionPanel::new().action(set_url_action), cx),
                    ),
            );
        }

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(!self.pending.is_empty())
            .placeholder("Filter profiles, pool settings, or actions…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(
                EmptyView::new("No matching profiles or actions")
                    .description("Clear the filter or add a new subscription profile")
                    .icon(IconName::User),
            );

        if !target_items.is_empty() {
            list = list.section(Section::new("Active Target").items(target_items));
        }
        if !profile_items.is_empty() {
            list = list.section(
                Section::new(crate::language::text("Profiles"))
                    .subtitle(profile_items.len().to_string())
                    .items(profile_items),
            );
        }
        if !action_items.is_empty() {
            list = list.section(Section::new(crate::language::text("Actions")).items(action_items));
        }

        list.into()
    }

    // -----------------------------------------------------------------------
    // View 3: Rules
    // -----------------------------------------------------------------------

    fn render_rules(&self, query: &str, cx: &Context<Self>) -> Content {
        // Section 1: Layers
        let mut layer_items = Vec::new();

        if matches_query(
            query,
            &["Community Rules", "conchy-vpnx-rules", "rules", "builtin"],
        ) {
            let svc = self.service.clone();
            let next_enabled = !self.data.community_rules;
            layer_items.push(
                Item::new(
                    "vpnx-rules-community",
                    "Community Rules (conchy-vpnx-rules)",
                )
                .subtitle("Built-in curated routing ruleset merged ahead of local overlay")
                .icon(IconName::Globe)
                .accessory(
                    Accessory::tag(if self.data.community_rules {
                        crate::language::text("Enabled")
                    } else {
                        crate::language::text("Disabled")
                    })
                    .color(if self.data.community_rules {
                        Color::Success
                    } else {
                        Color::Muted
                    }),
                )
                .detail(
                    Detail::new()
                        .markdown("## Community Rules (conchy-vpnx-rules)\n\nToggles the built-in community routing rules layer.")
                        .metadata(Metadata::label(
                            "Status",
                            if self.data.community_rules { crate::language::text("Enabled") } else { crate::language::text("Disabled") },
                        )),
                )
                .actions(self.attach_global_actions(
                    ActionPanel::new().action(
                        Action::new(
                            if next_enabled {
                                "Enable Community Rules"
                            } else {
                                "Disable Community Rules"
                            },
                            move |_, _| {
                                svc.dispatch(VpnxCommand::SetCommunityRules(next_enabled));
                                Outcome::Stay
                            },
                        )
                        .icon(IconName::Globe),
                    ),
                    cx,
                )),
            );
        }

        if matches_query(
            query,
            &[
                "Local Overlay",
                "overlay.yaml",
                &self.data.overlay_path,
                "edit",
                "local",
            ],
        ) {
            let svc_open = self.service.clone();
            let svc_reload = self.service.clone();
            let path_display = if self.data.overlay_path.is_empty() {
                "overlay.yaml".to_string()
            } else {
                self.data.overlay_path.clone()
            };

            let panel = ActionPanel::new()
                .action(
                    Action::new("Open Local Overlay in Editor", move |_, _| {
                        svc_open.dispatch(VpnxCommand::OpenLocalOverlay);
                        Outcome::Close
                    })
                    .icon(IconName::FileCode),
                )
                .action(
                    Action::new("Reload & Re-apply Overlays", move |_, _| {
                        svc_reload.dispatch(VpnxCommand::UpdateOverlays);
                        Outcome::Stay
                    })
                    .icon(IconName::Refresh),
                );

            layer_items.push(
                Item::new("vpnx-rules-local", "Local Overlay (overlay.yaml)")
                    .subtitle(path_display.clone())
                    .icon(IconName::FileCode)
                    .accessory(Accessory::tag("Local").color(Color::Info))
                    .detail(
                        Detail::new()
                            .markdown("## Local Overlay\n\nMerged last so your custom rules take priority. Press Enter to open in your editor, or Shift+Enter to reload.")
                            .metadata(Metadata::label("Path", path_display)),
                    )
                    .actions(self.attach_global_actions(panel, cx)),
            );
        }

        if matches_query(
            query,
            &[
                "Update & Re-apply All Overlays",
                "reload",
                "update",
                "overlays",
            ],
        ) {
            let svc = self.service.clone();
            layer_items.push(
                Item::new("vpnx-rules-update-all", "Update & Re-apply All Overlays")
                    .subtitle("Re-download remote overlays and re-merge with local overlay.yaml")
                    .icon(IconName::Refresh)
                    .actions(
                        self.attach_global_actions(
                            ActionPanel::new().action(
                                Action::new("Update & Re-apply All Overlays", move |_, _| {
                                    svc.dispatch(VpnxCommand::UpdateOverlays);
                                    Outcome::Stay
                                })
                                .icon(IconName::Refresh),
                            ),
                            cx,
                        ),
                    ),
            );
        }

        // Section 2: Remote Overlays
        let mut remote_items: Vec<Item> = self
            .data
            .overlays
            .iter()
            .filter(|ov| overlay_matches_query(ov, query))
            .map(|ov| {
                let title = if !ov.label.is_empty() {
                    ov.label.clone()
                } else if !ov.name.is_empty() {
                    ov.name.clone()
                } else {
                    redact_url(&ov.url)
                };

                let subtitle = match &ov.error {
                    Some(err) if !err.is_empty() => format!("Error: {err}"),
                    _ => {
                        if ov.source.is_empty() {
                            redact_url(&ov.url)
                        } else {
                            ov.source.clone()
                        }
                    }
                };

                let svc_upd = self.service.clone();
                let mut panel = ActionPanel::new().action(
                    Action::new("Update All Overlays", move |_, _| {
                        svc_upd.dispatch(VpnxCommand::UpdateOverlays);
                        Outcome::Stay
                    })
                    .icon(IconName::Refresh),
                );
                if !ov.builtin {
                    let svc_rm = self.service.clone();
                    let key = ov.remove_key().to_string();
                    panel = panel.action(
                        Action::new("Remove Overlay", move |_, _| {
                            svc_rm.dispatch(VpnxCommand::RemoveOverlay(key.clone()));
                            Outcome::Stay
                        })
                        .icon(IconName::Trash)
                        .destructive(),
                    );
                }

                let mut item =
                    Item::new(format!("vpnx-overlay-{}", ov.remove_key()), title.clone())
                        .subtitle(subtitle)
                        .icon(IconName::Layers);

                if ov.builtin {
                    item = item.accessory(Accessory::tag("Built-in").color(Color::Info));
                }
                if ov.has_token {
                    item = item.accessory(Accessory::tag("Private Token").color(Color::Accent));
                }
                if ov.error.as_deref().is_some_and(|e| !e.is_empty()) {
                    item = item.accessory(Accessory::tag("Error").color(Color::Error));
                }

                let mut detail = Detail::new()
                    .markdown(format!("## {title}"))
                    .metadata(Metadata::label(
                        "Source",
                        if ov.source.is_empty() {
                            "—"
                        } else {
                            &ov.source
                        }
                        .to_string(),
                    ))
                    .metadata(Metadata::label(
                        "Type",
                        if ov.builtin { "Built-in" } else { "Remote" },
                    ))
                    .metadata(Metadata::label(
                        "Auth",
                        if ov.has_token {
                            "Bearer Token"
                        } else {
                            crate::language::text("None")
                        },
                    ));

                if let Some(err) = ov.error.as_deref().filter(|e| !e.is_empty()) {
                    detail = detail.metadata(
                        Metadata::label("Last Error", err.to_string()).color(Color::Error),
                    );
                }

                item.detail(detail)
                    .actions(self.attach_global_actions(panel, cx))
            })
            .collect();

        if matches_query(
            query,
            &["Add Remote Overlay", "add", "overlay", "url", "token"],
        ) {
            let svc = self.service.clone();
            let add_ov_action = Action::new("Add Remote Overlay…", move |_, cx| {
                let svc_step2 = svc.clone();
                SecretPromptPage::ask_url(
                    cx,
                    "Add Remote Overlay — Step 1/2: URL",
                    "Paste remote overlay URL (http:// or https://)…",
                    "Next: Optional Bearer Token",
                    move |url, cx| {
                        let svc_submit = svc_step2.clone();
                        SecretPromptPage::ask_token(
                            cx,
                            "Add Remote Overlay — Step 2/2: Bearer Token",
                            "Optional bearer token (leave empty and press Enter to skip)…",
                            "Add Overlay with Token",
                            true,
                            "Add Overlay (No Token)",
                            move |token, _| {
                                if token.is_empty() {
                                    svc_submit.dispatch(VpnxCommand::AddOverlay(url.clone()));
                                } else {
                                    svc_submit.dispatch(VpnxCommand::AddOverlayWithToken(
                                        url.clone(),
                                        token,
                                    ));
                                }
                                Outcome::PopMany(2)
                            },
                        )
                    },
                )
            })
            .icon(IconName::Plus);

            remote_items.push(
                Item::new("vpnx-rules-add-remote", "Add Remote Overlay…")
                    .subtitle(
                        "Subscribe to a remote YAML rules overlay (with optional bearer token)",
                    )
                    .icon(IconName::Plus)
                    .actions(
                        self.attach_global_actions(ActionPanel::new().action(add_ov_action), cx),
                    ),
            );
        }

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(!self.pending.is_empty())
            .placeholder("Filter rule layers and remote overlays…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(
                EmptyView::new("No matching rule layers or overlays")
                    .description("Clear the filter to view all rule layers and overlays")
                    .icon(IconName::Layers),
            );

        if !layer_items.is_empty() {
            list = list.section(Section::new("Layers").items(layer_items));
        }
        if !remote_items.is_empty() {
            list = list.section(
                Section::new("Remote Overlays")
                    .subtitle(self.data.overlays.len().to_string())
                    .items(remote_items),
            );
        }

        list.into()
    }

    // -----------------------------------------------------------------------
    // View 4: DPI
    // -----------------------------------------------------------------------

    fn render_dpi(&self, query: &str, cx: &Context<Self>) -> Content {
        let (dpi_badge, dpi_color) = dpi_status_badge(&self.data);
        let is_tuning = self.data.dpi_state == "tuning";
        let mut items = Vec::new();

        // 1. Toggle DPI Bypass
        if matches_query(
            query,
            &[
                "Zapret",
                "nfqws2",
                "toggle",
                "enable",
                "disable",
                &self.data.dpi_state,
                &self.data.dpi_strategy,
            ],
        ) {
            let svc = self.service.clone();
            let next_enabled = !self.data.dpi_switch_on();
            let strategy_text = if self.data.dpi_strategy.is_empty() {
                "None selected".to_string()
            } else {
                self.data.dpi_strategy.clone()
            };

            let detail = Detail::new()
                .markdown("## Zapret2 (nfqws2) DPI Bypass\n\nBypasses ISP deep-packet inspection at the kernel netfilter queue level.")
                .metadata(Metadata::label(crate::language::text("Enabled"), if self.data.dpi_enabled { "Yes" } else { "No" }))
                .metadata(Metadata::label("State", dpi_badge).color(dpi_color))
                .metadata(Metadata::label("Strategy", strategy_text.clone()));

            items.push(
                Item::new(
                    "vpnx-dpi-toggle",
                    if !next_enabled {
                        "Disable Zapret2 DPI Bypass"
                    } else {
                        "Enable Zapret2 DPI Bypass"
                    },
                )
                .subtitle(format!(
                    "State: {} · Strategy: {strategy_text}",
                    self.data.dpi_state
                ))
                .icon(IconName::Zap)
                .accessory(Accessory::tag(dpi_badge).color(dpi_color))
                .detail(detail)
                .actions(
                    self.attach_global_actions(
                        ActionPanel::new().action(
                            Action::new(
                                if next_enabled {
                                    "Enable DPI Bypass"
                                } else {
                                    "Disable DPI Bypass"
                                },
                                move |_, _| {
                                    svc.dispatch(VpnxCommand::SetDpiEnabled(next_enabled));
                                    Outcome::Stay
                                },
                            )
                            .icon(IconName::Zap),
                        ),
                        cx,
                    ),
                ),
            );
        }

        if let Some((normal, policy, desktop)) = &self.data.dpi_preferences {
            let normal = *normal;
            let current = if *desktop {
                "Desktop Mode"
            } else {
                tr("Normal", "Обычный")
            };
            let on = tr("On", "Вкл.");
            let off = tr("Off", "Выкл.");
            let title = tr("DPI by default", "DPI по умолчанию");
            if matches_query(
                query,
                &[title, "dpi", "startup", "battery", "автозапуск", "батарея"],
            ) {
                let svc = self.service.clone();
                let panel = ActionPanel::new().action(
                    Action::new(
                        if normal {
                            tr("Turn off by default", "Выключить по умолчанию")
                        } else {
                            tr("Turn on by default", "Включить по умолчанию")
                        },
                        move |_, _| {
                            svc.dispatch(VpnxCommand::SetDpiDefault(!normal));
                            Outcome::Stay
                        },
                    )
                    .icon(IconName::Power),
                );
                items.push(Item::new("vpnx-dpi-default", title)
                    .subtitle(tr("Remembered across logins", "Сохраняется после перезагрузки"))
                    .icon(IconName::Power)
                    .accessory(Accessory::tag(if normal {on} else {off}).color(if normal { Color::Success } else { Color::Muted }))
                    .detail(Detail::new().markdown(tr(
                        "The DPI switch remembers your choice. Desktop Mode can use its own setting. Turning DPI off stops the helper and removes automatic DIRECT rules.",
                        "Переключатель DPI запоминает ваш выбор. Для Desktop Mode можно задать отдельное поведение. При отключении DPI служба останавливается, автоматические правила DIRECT удаляются."
                    )).metadata(Metadata::label(tr("Current mode", "Текущий режим"), current)))
                    .actions(self.attach_global_actions(panel, cx)));
            }
            for (value, label) in [
                ("inherit", tr("Use default", "Как по умолчанию")),
                ("on", tr("Always on", "Всегда включать")),
                ("off", tr("Always off", "Всегда выключать")),
            ] {
                if !matches_query(
                    query,
                    &["desktop mode", "dpi", "power", "питание", "режим", label],
                ) {
                    continue;
                }
                let svc = self.service.clone();
                let panel = ActionPanel::new().action(
                    Action::new(label, move |_, _| {
                        svc.dispatch(VpnxCommand::SetDpiDesktop(value));
                        Outcome::Stay
                    })
                    .icon(IconName::Settings),
                );
                let mut row = Item::new(format!("vpnx-dpi-desktop-{value}"), label)
                    .subtitle("Desktop Mode")
                    .icon(IconName::Settings)
                    .detail(Detail::new().markdown(tr(
                        "Desktop Mode follows conchy-idle. Leaving it restores your default. With a separate setting, the DPI switch changes only the current mode. DPI routes selected sites directly through your ISP in Rule mode.",
                        "Desktop Mode определяет conchy-idle. При выходе возвращается обычная настройка. Если выбрано отдельное поведение, переключатель DPI меняет только текущий режим. В режиме Rule некоторые сайты пойдут напрямую через провайдера."
                    )).metadata(Metadata::label(tr("Current mode", "Текущий режим"), current))
                    .metadata(Metadata::label(title, if normal {on} else {off})))
                    .actions(self.attach_global_actions(panel, cx));
                if value == policy {
                    row = row
                        .accessory(Accessory::tag(tr("Selected", "Выбрано")).color(Color::Accent));
                }
                items.push(row);
            }
        }

        // 2. Auto-tune DPI Strategy
        if matches_query(
            query,
            &[
                "Auto-tune DPI Strategy",
                "autotune",
                "tune",
                "strategy",
                "probe",
            ],
        ) {
            let svc = self.service.clone();
            let panel = if is_tuning {
                ActionPanel::new().action(
                    Action::new("Auto-tuning in progress…", |_, _| Outcome::Stay)
                        .icon(IconName::LoaderCircle),
                )
            } else {
                ActionPanel::new().action(
                    Action::new("Auto-tune DPI Strategy", move |_, _| {
                        svc.dispatch(VpnxCommand::AutotuneDpi);
                        Outcome::Stay
                    })
                    .icon(IconName::Sparkles),
                )
            };

            let mut item = Item::new("vpnx-dpi-autotune", "Auto-tune DPI Strategy")
                .subtitle(if is_tuning {
                    "Currently probing strategies — wait for completion"
                } else {
                    "Benchmark Zapret2 strategies and select the best working profile"
                })
                .icon(if is_tuning {
                    IconName::LoaderCircle
                } else {
                    IconName::Sparkles
                });

            if is_tuning {
                item = item.accessory(Accessory::tag("Tuning…").color(Color::Warning));
            }

            items.push(
                item.detail(
                    Detail::new()
                        .markdown("## Auto-tune DPI Strategy\n\nTests candidate nfqws2 desynchronization strategies against your current network and persists the winner.")
                        .metadata(Metadata::label(
                            "Current Strategy",
                            if self.data.dpi_strategy.is_empty() {
                                "—"
                            } else {
                                &self.data.dpi_strategy
                            }
                            .to_string(),
                        )),
                )
                .actions(self.attach_global_actions(panel, cx)),
            );
        }

        // 3. Info row: Standalone vs VPN + DPI
        if matches_query(
            query,
            &["Standalone DPI vs VPN + DPI", "info", "mode", "how", "help"],
        ) {
            let active_mode_desc = match (self.data.state.is_on(), self.data.dpi_enabled) {
                (true, true) => {
                    "Currently running: VPN + DPI (direct/local traffic protected by Zapret2)"
                }
                (false, true) => "Currently running: Standalone DPI (no VPN tunnel, Zapret2 only)",
                (true, false) => "Currently running: VPN only (DPI bypass is off)",
                (false, false) => "Both VPN and DPI bypass are currently off",
            };

            items.push(
                Item::new("vpnx-dpi-info", "Standalone DPI vs VPN + DPI")
                    .subtitle(active_mode_desc)
                    .icon(IconName::Info)
                    .accessory(Accessory::tag("Guide").color(Color::Muted))
                    .detail(
                        Detail::new()
                            .markdown(
                                "## Standalone DPI vs VPN + DPI\n\n- Standalone DPI: enable Zapret2 while the VPN is Down to bypass ISP DPI on direct connections without routing through a proxy.\n- VPN + DPI: run both together so direct-routed traffic (from your rules) still benefits from Zapret2 desynchronization while proxied traffic uses mihomo.",
                            )
                            .metadata(Metadata::label("VPN State", vpn_state_label(self.data.state)))
                            .metadata(Metadata::label("DPI State", dpi_badge).color(dpi_color)),
                    )
                    .actions(
                        self.attach_global_actions(
                            ActionPanel::new().action(
                                Action::new("Guide (Read-Only)", |_, _| Outcome::Stay)
                                    .icon(IconName::Info),
                            ),
                            cx,
                        ),
                    ),
            );
        }

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(is_tuning || !self.pending.is_empty())
            .placeholder("Filter Zapret2 DPI controls…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(
                EmptyView::new("No matching DPI controls")
                    .description("Clear the filter to view Zapret2 settings")
                    .icon(IconName::Zap),
            );

        if !items.is_empty() {
            list = list.section(Section::new("Zapret2 (nfqws2)").items(items));
        }

        list.into()
    }
}

impl LauncherPage for VpnxModule {
    fn content(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        if !self.data.available {
            return List::new()
                .filtering(false)
                .placeholder("VPN service unavailable")
                .empty(
                    EmptyView::new("VPN service unavailable")
                        .description("Run  conchy-vpnx daemon  in a terminal, then reopen VPN.")
                        .icon(IconName::Shield),
                )
                .into();
        }

        match self.view {
            VpnxView::Overview => self.render_overview(query, cx),
            VpnxView::Profiles => self.render_profiles(query, cx),
            VpnxView::Rules => self.render_rules(query, cx),
            VpnxView::Dpi => self.render_dpi(query, cx),
        }
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.data.available {
            return None;
        }

        let colors = cx.theme().colors();

        let tabs = [
            (
                VpnxView::Overview,
                crate::language::text("Overview").to_string(),
            ),
            (
                VpnxView::Profiles,
                format!("Profiles ({})", self.data.profiles.len()),
            ),
            (
                VpnxView::Rules,
                format!("Rules ({})", self.data.overlays.len()),
            ),
            (VpnxView::Dpi, "DPI".to_string()),
        ];

        let mut tab_row_left = div().flex().items_center().gap(Spacing::XSmall.pixels());
        for (idx, (tab, label)) in tabs.into_iter().enumerate() {
            let active = self.view == tab;
            tab_row_left = tab_row_left.child(
                div()
                    .id(("vpnx-tab", idx))
                    .cursor_pointer()
                    .px(Spacing::Small.pixels())
                    .py(px(3.))
                    .rounded(Radius::Small.pixels())
                    .bg(if active {
                        colors.element_selected
                    } else {
                        colors.element_background
                    })
                    .hover(|s| s.bg(colors.element_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.set_view(tab, cx);
                        }),
                    )
                    .child(
                        Label::new(format!("Ctrl+{}   {label}", idx + 1))
                            .size(TextSize::Small)
                            .color(if active {
                                Color::Accent
                            } else {
                                Color::Default
                            }),
                    ),
            );
        }

        let svc_refresh = self.service.clone();
        let tab_row_right = div()
            .id("vpnx-refresh-btn")
            .cursor_pointer()
            .px(Spacing::Small.pixels())
            .py(px(3.))
            .rounded(Radius::Small.pixels())
            .bg(colors.element_background)
            .hover(|s| s.bg(colors.element_hover))
            .flex()
            .items_center()
            .gap(px(4.))
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                svc_refresh.dispatch(VpnxCommand::RefreshGroups);
            })
            .child(
                Icon::new(IconName::Refresh)
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            )
            .child(
                Label::new("Ctrl+R   Refresh")
                    .size(TextSize::XSmall)
                    .color(Color::Muted),
            );

        // Status strip
        let state_label = vpn_state_label(self.data.state);
        let state_color = vpn_state_color(self.data.state);
        let mut status_strip = div().flex().gap(px(12.)).py(px(10.));
        for (name, value, color) in [
            ("VPN   Ctrl+T", state_label, state_color),
            (
                "SERVER",
                self.data.current_server().unwrap_or("—"),
                Color::Default,
            ),
            (
                "ROUTING",
                routing_mode_label(self.data.routing_mode_or_default()),
                Color::Default,
            ),
            (
                "ZAPRET   Ctrl+G",
                dpi_status_badge(&self.data).0,
                dpi_status_badge(&self.data).1,
            ),
        ] {
            status_strip = status_strip.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .border_l_1()
                    .border_color(colors.border)
                    .pl(px(12.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(colors.text_muted)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_size(px(19.))
                            .text_color(color.hsla(colors))
                            .truncate()
                            .child(value.to_owned()),
                    ),
            );
        }

        // Compact error / warning banner
        let alert_banner: Option<(String, Color)> =
            if let Some(err) = self.data.command_error.as_deref().filter(|s| !s.is_empty()) {
                Some((format!("Command error: {err}"), Color::Error))
            } else if !self.data.last_error.is_empty() {
                Some((
                    format!("Daemon error: {}", self.data.last_error),
                    Color::Error,
                ))
            } else if !self.data.warnings.is_empty() {
                let first = &self.data.warnings[0];
                let extra = self.data.warnings.len() - 1;
                let text = if extra > 0 {
                    format!("Warning: {first} (+{extra} more)")
                } else {
                    format!("Warning: {first}")
                };
                Some((text, Color::Warning))
            } else {
                None
            };

        Some(
            div()
                .px(Spacing::Large.pixels())
                .py(Spacing::Small.pixels())
                .bg(colors.surface_background)
                .border_b_1()
                .border_color(colors.border)
                .flex()
                .flex_col()
                .gap(Spacing::XSmall.pixels())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(Spacing::Small.pixels())
                        .child(tab_row_left)
                        .child(tab_row_right),
                )
                .child(status_strip)
                .children(
                    alert_banner
                        .map(|(text, color)| Label::new(text).size(TextSize::XSmall).color(color)),
                )
                .into_any_element(),
        )
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub(crate) fn vpn_state_label(state: VpnxState) -> &'static str {
    match state {
        VpnxState::Up => "Up",
        VpnxState::Starting => "Starting",
        VpnxState::Restarting => "Restarting",
        VpnxState::Error => "Error",
        VpnxState::Down => "Down",
    }
}

pub(crate) fn vpn_state_color(state: VpnxState) -> Color {
    match state {
        VpnxState::Up => Color::Success,
        VpnxState::Starting | VpnxState::Restarting => Color::Warning,
        VpnxState::Error => Color::Error,
        VpnxState::Down => Color::Muted,
    }
}

pub(crate) fn dpi_status_badge(data: &VpnxData) -> (&'static str, Color) {
    match data.dpi_state.as_str() {
        "running" => ("Running", Color::Success),
        "tuning" => ("Tuning", Color::Warning),
        "starting" => ("Starting", Color::Warning),
        "error" => ("Error", Color::Error),
        _ => {
            if data.dpi_enabled {
                (crate::language::text("Enabled"), Color::Accent)
            } else {
                (crate::language::text("Off"), Color::Muted)
            }
        }
    }
}

pub(crate) fn routing_mode_label(mode: &str) -> &'static str {
    match mode.to_ascii_lowercase().as_str() {
        "global" => "Global",
        "direct" => "Direct",
        _ => crate::language::text("Rule"),
    }
}

pub(crate) fn next_routing_mode(current: &str) -> &'static str {
    match current.to_ascii_lowercase().as_str() {
        "rule" => "global",
        "global" => "direct",
        _ => "rule",
    }
}

pub(crate) fn next_transport_mode(current: VpnxMode) -> VpnxMode {
    match current {
        VpnxMode::Auto => VpnxMode::Tun,
        VpnxMode::Tun => VpnxMode::Proxy,
        VpnxMode::Proxy => VpnxMode::Auto,
    }
}

pub(crate) fn active_target_label(data: &VpnxData) -> String {
    match &data.active_target {
        Some(VpnxActiveTarget::Pool) => "Pool".to_string(),
        Some(VpnxActiveTarget::Profile(id)) => data
            .profiles
            .iter()
            .find(|p| p.id == *id)
            .map(|p| p.display_name().to_string())
            .unwrap_or_else(|| id.clone()),
        None => data
            .profiles
            .iter()
            .find(|p| p.active)
            .map(|p| p.display_name().to_string())
            .or_else(|| {
                data.subscription
                    .configured
                    .then(|| data.subscription.name().to_string())
            })
            .unwrap_or_else(|| crate::language::text("None").to_string()),
    }
}

pub(crate) fn delay_color(ms: u32) -> Color {
    if ms < 150 {
        Color::Success
    } else if ms < 400 {
        Color::Warning
    } else {
        Color::Error
    }
}

pub(crate) fn format_delay_label(
    delay: Option<Option<u32>>,
    testing: bool,
) -> Option<(String, Color)> {
    if testing {
        return Some(("testing…".to_string(), Color::Accent));
    }
    match delay {
        Some(Some(ms)) => Some((format!("{ms} ms"), delay_color(ms))),
        Some(None) => Some(("timeout".to_string(), Color::Error)),
        None => None,
    }
}

pub(crate) fn format_bytes_human(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.2} TiB", b / TIB)
    } else if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub(crate) fn format_traffic(used: u64, limit: Option<u64>) -> Option<String> {
    match limit {
        Some(lim) if lim > 0 => Some(format!(
            "{} / {}",
            format_bytes_human(used),
            format_bytes_human(lim)
        )),
        _ if used > 0 => Some(format!("{} used", format_bytes_human(used))),
        _ => None,
    }
}

pub(crate) fn format_expiry_relative(expire_unix: u64, now_unix: u64) -> String {
    if expire_unix <= now_unix {
        return "Expired".to_string();
    }
    let remaining = expire_unix - now_unix;
    let days = remaining / 86_400;
    let hours = (remaining % 86_400) / 3_600;
    if days >= 1 {
        format!("in {days}d")
    } else if hours >= 1 {
        format!("in {hours}h")
    } else {
        "in <1h".to_string()
    }
}

pub(crate) fn format_expiry(expire_unix: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_expiry_relative(expire_unix, now)
}

fn strip_http_scheme(input: &str) -> Option<(&'static str, &str)> {
    if input
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        Some(("https://", &input[8..]))
    } else if input
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
        Some(("http://", &input[7..]))
    } else {
        None
    }
}

pub(crate) fn validate_http_url(input: &str) -> Result<(), String> {
    let trimmed = input.trim();
    if trimmed.chars().any(char::is_whitespace) {
        return Err("URL must not contain whitespace".to_string());
    }
    let (_, rest) = strip_http_scheme(trimmed)
        .ok_or_else(|| "URL must start with http:// or https://".to_string())?;
    let host_part = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    let host = host_part.rsplit('@').next().unwrap_or("");
    if host.is_empty() {
        return Err("URL must include a hostname".to_string());
    }
    Ok(())
}

/// Redacts a URL to `scheme://host/…`, stripping userinfo, path segments, query
/// parameters, and fragments so subscription tokens are never exposed in UI labels.
pub(crate) fn redact_url(input: &str) -> String {
    let trimmed = input.trim();
    let Some((scheme, rest)) = strip_http_scheme(trimmed) else {
        return "redacted".to_string();
    };
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    // Strip any user:pass@ credentials before the host
    let host = authority.rsplit('@').next().unwrap_or("");
    if host.is_empty() {
        return "redacted".to_string();
    }
    let has_tail = rest.len() > authority.len();
    if has_tail {
        format!("{scheme}{host}/…")
    } else {
        format!("{scheme}{host}")
    }
}

pub(crate) fn matches_query(query: &str, fields: &[&str]) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    fields.iter().any(|f| f.to_ascii_lowercase().contains(&q))
}

pub(crate) fn profile_matches_query(profile: &VpnxProfile, query: &str) -> bool {
    let host = profile.host.as_deref().unwrap_or("");
    let title = profile.title.as_deref().unwrap_or("");
    matches_query(
        query,
        &[
            profile.display_name(),
            &profile.id,
            host,
            title,
            profile.hwid_label(),
        ],
    )
}

pub(crate) fn overlay_matches_query(overlay: &OverlayInfo, query: &str) -> bool {
    let err = overlay.error.as_deref().unwrap_or("");
    let redacted_url = redact_url(&overlay.url);
    matches_query(
        query,
        &[
            &overlay.label,
            &overlay.name,
            &overlay.source,
            &redacted_url,
            err,
        ],
    )
}

pub(crate) fn find_matching_selectable_nodes<'a>(
    groups: &'a [ProxyGroup],
    query: &str,
) -> Vec<(&'a ProxyGroup, &'a str)> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for group in groups.iter().filter(|g| g.is_selectable()) {
        for node in &group.all {
            if node.to_ascii_lowercase().contains(&q) {
                results.push((group, node.as_str()));
            }
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_prefix_is_vpnx() {
        let cfg = VpnxModuleConfig::default();
        assert_eq!(cfg.prefix, ";vpnx");
    }

    #[test]
    fn byte_and_traffic_formatting() {
        assert_eq!(format_bytes_human(512), "512 B");
        assert_eq!(format_bytes_human(2048), "2 KiB");
        assert_eq!(format_bytes_human(5 * 1024 * 1024), "5.0 MiB");
        assert_eq!(format_bytes_human(3 * 1024 * 1024 * 1024), "3.00 GiB");
        assert_eq!(
            format_traffic(1024 * 1024 * 1024, Some(10 * 1024 * 1024 * 1024)),
            Some("1.00 GiB / 10.00 GiB".to_string())
        );
        assert_eq!(format_traffic(0, None), None);
        assert_eq!(
            format_traffic(512 * 1024 * 1024, None),
            Some("512.0 MiB used".to_string())
        );
    }

    #[test]
    fn expiry_formatting() {
        let now = 1_700_000_000;
        assert_eq!(format_expiry_relative(now - 10, now), "Expired");
        assert_eq!(format_expiry_relative(now, now), "Expired");
        assert_eq!(format_expiry_relative(now + 1800, now), "in <1h");
        assert_eq!(format_expiry_relative(now + 5 * 3600, now), "in 5h");
        assert_eq!(format_expiry_relative(now + 4 * 86_400, now), "in 4d");
    }

    #[test]
    fn url_redaction_and_validation() {
        assert!(validate_http_url("https://sub.example.com/secret-token-123?flag=1").is_ok());
        assert!(validate_http_url("HTTPS://sub.example.com/secret").is_ok());
        assert!(validate_http_url("Http://127.0.0.1:8080/sub").is_ok());
        assert!(validate_http_url("http://127.0.0.1:8080/sub").is_ok());
        assert!(validate_http_url("ftp://example.com/sub").is_err());
        assert!(validate_http_url("https://").is_err());
        assert!(validate_http_url("https://sub.example.com/a b").is_err());
        assert!(validate_http_url("https://sub.example.com/\tsecret").is_err());
        assert!(validate_http_url("https://sub.example.com/\u{00A0}secret").is_err());

        assert_eq!(
            redact_url("https://sub.example.com/secret/token?key=abc#frag"),
            "https://sub.example.com/…"
        );
        assert_eq!(
            redact_url("HTTPS://sub.example.com/secret/token"),
            "https://sub.example.com/…"
        );
        assert_eq!(
            redact_url("https://sub.example.com\\secret\\token"),
            "https://sub.example.com/…"
        );
        assert_eq!(
            redact_url("https://user:pass@sub.example.com/my-secret"),
            "https://sub.example.com/…"
        );
        assert_eq!(redact_url("http://example.org"), "http://example.org");
        assert_eq!(redact_url("not-a-url"), "redacted");
    }

    #[test]
    fn view_labels_and_cycling() {
        assert_eq!(VpnxView::Overview.label(), "Overview");
        assert_eq!(VpnxView::Profiles.label(), "Profiles");
        assert_eq!(VpnxView::Rules.label(), "Rules");
        assert_eq!(VpnxView::Dpi.label(), "DPI");

        assert_eq!(VpnxView::Overview.next(), VpnxView::Profiles);
        assert_eq!(VpnxView::Profiles.next(), VpnxView::Rules);
        assert_eq!(VpnxView::Rules.next(), VpnxView::Dpi);
        assert_eq!(VpnxView::Dpi.next(), VpnxView::Overview);

        assert_eq!(next_routing_mode("rule"), "global");
        assert_eq!(next_routing_mode("global"), "direct");
        assert_eq!(next_routing_mode("direct"), "rule");

        assert_eq!(next_transport_mode(VpnxMode::Auto), VpnxMode::Tun);
        assert_eq!(next_transport_mode(VpnxMode::Tun), VpnxMode::Proxy);
        assert_eq!(next_transport_mode(VpnxMode::Proxy), VpnxMode::Auto);
    }

    #[test]
    fn node_and_profile_matching() {
        let groups = vec![
            ProxyGroup {
                name: "Proxy".to_string(),
                kind: "Selector".to_string(),
                now: "Finland-01".to_string(),
                all: vec![
                    "Finland-01".to_string(),
                    "Germany-02".to_string(),
                    "Finland-02".to_string(),
                ],
            },
            ProxyGroup {
                name: "Auto".to_string(),
                kind: "URLTest".to_string(),
                now: "Finland-01".to_string(),
                all: vec!["Finland-01".to_string()],
            },
        ];

        // Only selectable groups are returned by quick node search
        let found = find_matching_selectable_nodes(&groups, "finland");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0.name, "Proxy");
        assert_eq!(found[0].1, "Finland-01");
        assert_eq!(found[1].1, "Finland-02");

        assert!(find_matching_selectable_nodes(&groups, "").is_empty());

        let profile = VpnxProfile {
            id: "prof-1".to_string(),
            name: "Main Sub".to_string(),
            host: Some("vpn.example.net".to_string()),
            hwid_mode: "auto".to_string(),
            hwid_detected: Some(true),
            in_pool: true,
            active: true,
            ..Default::default()
        };
        assert!(profile_matches_query(&profile, "main"));
        assert!(profile_matches_query(&profile, "EXAMPLE.NET"));
        assert!(profile_matches_query(&profile, "required"));
        assert!(!profile_matches_query(&profile, "unrelated"));
    }
}
