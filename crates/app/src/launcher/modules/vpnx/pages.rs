//! Nested drill-down and secret prompt pages for `;vpnx`:
//! - [`GroupNodesPage`]: live member list and latency probes for a proxy group
//! - [`ProfileDetailPage`]: live metadata and controls for a subscription profile
//! - [`SecretPromptPage`]: un-prefilled, masked prompt for subscription URLs and bearer tokens

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, MouseButton, SharedString, Window, div, prelude::*, px,
};
use services::{VpnxCommand, VpnxData, VpnxProfile, VpnxSubscriber};
use ui::{
    ActiveTheme, Color, Icon, IconName, IconSize, Label, LabelCommon, Radius, Spacing, TextSize,
};

use super::{
    format_delay_label, format_expiry, format_traffic, matches_query, redact_url, validate_http_url,
};
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{
    Accessory, Content, Detail, EmptyView, Item, List, Metadata, Section,
};
use crate::launcher::page::LauncherPage;
use crate::state::{AppState, watch};

// ---------------------------------------------------------------------------
// GroupNodesPage
// ---------------------------------------------------------------------------

pub struct GroupNodesPage {
    group_name: String,
    service: VpnxSubscriber,
    data: VpnxData,
    pending: Vec<VpnxCommand>,
}

impl GroupNodesPage {
    pub fn new(group_name: String, cx: &mut Context<Self>) -> Self {
        let service = AppState::vpnx(cx).clone();
        let data = service.get();
        let pending = service.pending();

        watch(cx, service.subscribe(), |this, data, cx| {
            this.data = data;
            cx.notify();
        });
        watch(cx, service.pending_signal(), |this, pending, cx| {
            this.pending = pending;
            cx.notify();
        });

        Self {
            group_name,
            service,
            data,
            pending,
        }
    }

    fn test_delay_action(&self) -> Action {
        let service = self.service.clone();
        let group = self.group_name.clone();
        Action::new("Test Group Latency", move |_, _| {
            service.dispatch(VpnxCommand::TestDelay(group.clone()));
            Outcome::Stay
        })
        .icon(IconName::Timer)
        .shortcut("ctrl-e")
    }

    fn refresh_action(&self) -> Action {
        let service = self.service.clone();
        Action::new("Refresh Groups", move |_, _| {
            service.dispatch(VpnxCommand::RefreshGroups);
            Outcome::Stay
        })
        .icon(IconName::Refresh)
        .shortcut("ctrl-r")
    }
}

impl LauncherPage for GroupNodesPage {
    fn content(&mut self, query: &str, _cx: &mut Context<Self>) -> Content {
        let Some(group) = self.data.groups.iter().find(|g| g.name == self.group_name) else {
            return List::new()
                .filtering(false)
                .title(self.group_name.clone())
                .actions(ActionPanel::new().action(self.refresh_action()))
                .empty(
                    EmptyView::new("Proxy group no longer available")
                        .description("Press Esc to go back or Ctrl+R to refresh groups")
                        .icon(IconName::Globe),
                )
                .into();
        };

        let is_selectable = group.is_selectable();
        let is_testing = self.data.testing_groups.contains(&group.name);
        let test_action = self.test_delay_action();
        let refresh_action = self.refresh_action();

        let items: Vec<Item> = group
            .all
            .iter()
            .filter(|node| matches_query(query, &[node.as_str(), &group.name, &group.kind]))
            .map(|node| {
                let is_active = node == &group.now;
                let delay = self.data.delays.get(node).copied();

                let mut panel = ActionPanel::new();
                if is_selectable {
                    let service = self.service.clone();
                    let gname = group.name.clone();
                    let proxy = node.clone();
                    panel = panel.action(
                        Action::new("Select Node", move |_, _| {
                            service.dispatch(VpnxCommand::Select {
                                group: gname.clone(),
                                proxy: proxy.clone(),
                            });
                            Outcome::Stay
                        })
                        .icon(IconName::Check),
                    );
                } else {
                    panel = panel.action(
                        Action::new("Automatic Group (Read-Only)", |_, _| Outcome::Stay)
                            .icon(IconName::Info),
                    );
                }
                panel = panel
                    .action(test_action.clone())
                    .action(refresh_action.clone())
                    .action(Action::copy(node.clone()).title("Copy Node Name"));

                let mut item =
                    Item::new(format!("vpnx-node-{}-{}", group.name, node), node.clone()).icon(
                        if is_active {
                            IconName::CheckCircle
                        } else {
                            IconName::Server
                        },
                    );

                if !is_selectable {
                    item = item.subtitle(format!("Managed automatically by {}", group.kind));
                }

                if is_active {
                    item = item.accessory(Accessory::tag("Active").color(Color::Success));
                }

                if let Some((label, color)) = format_delay_label(delay, is_testing) {
                    item = item.accessory(Accessory::tag(label).color(color));
                }

                item.actions(panel)
            })
            .collect();

        let empty = EmptyView::new("No matching nodes")
            .description("Try a different filter or press Ctrl+E to test latencies")
            .icon(IconName::Server);

        let mut list = List::new()
            .filtering(false)
            .loading(is_testing || !self.pending.is_empty())
            .title(group.name.clone())
            .placeholder(format!("Filter {} nodes…", group.all.len()))
            .actions(
                ActionPanel::new()
                    .action(test_action)
                    .action(refresh_action),
            )
            .empty(empty);

        if !items.is_empty() {
            let section_title = if is_selectable {
                format!("{} ({})", group.name, group.kind)
            } else {
                format!("{} ({} · read-only)", group.name, group.kind)
            };
            list = list.section(
                Section::new(section_title)
                    .subtitle(items.len().to_string())
                    .items(items),
            );
        }

        list.into()
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let colors = cx.theme().colors();
        let group = self.data.groups.iter().find(|g| g.name == self.group_name);
        let is_testing = self.data.testing_groups.contains(&self.group_name);
        let service = self.service.clone();
        let group_name = self.group_name.clone();

        let (kind_label, now_label, selectable) = match group {
            Some(g) => (
                g.kind.clone(),
                if g.now.is_empty() {
                    crate::language::text("None").to_string()
                } else {
                    g.now.clone()
                },
                g.is_selectable(),
            ),
            None => ("Unknown".to_string(), "—".to_string(), false),
        };

        let now_delay = group.and_then(|g| self.data.delays.get(&g.now).copied());
        let delay_badge = format_delay_label(now_delay, is_testing);

        Some(
            div()
                .px(Spacing::Large.pixels())
                .py(Spacing::Small.pixels())
                .bg(colors.surface_background)
                .border_b_1()
                .border_color(colors.border)
                .flex()
                .items_center()
                .justify_between()
                .gap(Spacing::Small.pixels())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Spacing::Small.pixels())
                        .child(
                            Label::new(format!("{} · {}", self.group_name, kind_label))
                                .size(TextSize::XSmall)
                                .color(Color::Default),
                        )
                        .child(
                            Label::new(format!("Active: {now_label}"))
                                .size(TextSize::XSmall)
                                .color(Color::Accent),
                        )
                        .children(delay_badge.map(|(text, color)| {
                            Label::new(text).size(TextSize::XSmall).color(color)
                        }))
                        .when(!selectable, |el| {
                            el.child(
                                Label::new("(read-only)")
                                    .size(TextSize::XSmall)
                                    .color(Color::Muted),
                            )
                        }),
                )
                .when(group.is_some(), |el| {
                    el.child(
                        div()
                            .id("vpnx-group-test-delay-btn")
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
                                service.dispatch(VpnxCommand::TestDelay(group_name.clone()));
                            })
                            .child(
                                Icon::new(if is_testing {
                                    IconName::LoaderCircle
                                } else {
                                    IconName::Timer
                                })
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                            )
                            .child(
                                Label::new(if is_testing {
                                    "Testing…"
                                } else {
                                    "Test Latency"
                                })
                                .size(TextSize::XSmall)
                                .color(Color::Muted),
                            ),
                    )
                })
                .into_any_element(),
        )
    }
}

// ---------------------------------------------------------------------------
// ProfileDetailPage
// ---------------------------------------------------------------------------

pub struct ProfileDetailPage {
    profile_id: String,
    service: VpnxSubscriber,
    data: VpnxData,
    pending: Vec<VpnxCommand>,
}

impl ProfileDetailPage {
    pub fn new(profile_id: String, cx: &mut Context<Self>) -> Self {
        let service = AppState::vpnx(cx).clone();
        let data = service.get();
        let pending = service.pending();

        watch(cx, service.subscribe(), |this, data, cx| {
            this.data = data;
            cx.notify();
        });
        watch(cx, service.pending_signal(), |this, pending, cx| {
            this.pending = pending;
            cx.notify();
        });

        Self {
            profile_id,
            service,
            data,
            pending,
        }
    }

    fn build_detail(profile: &VpnxProfile) -> Detail {
        let mut detail = Detail::new()
            .markdown(format!("## {}", profile.display_name()))
            .metadata(Metadata::label("Name", profile.display_name().to_string()))
            .metadata(Metadata::label(
                "Host",
                profile.host.as_deref().unwrap_or("—").to_string(),
            ))
            .metadata(
                Metadata::label("Active", if profile.active { "Yes" } else { "No" }).color(
                    if profile.active {
                        Color::Success
                    } else {
                        Color::Muted
                    },
                ),
            )
            .metadata(
                Metadata::label(
                    "In Multi-Profile Pool",
                    if profile.in_pool { "Yes" } else { "No" },
                )
                .color(if profile.in_pool {
                    Color::Accent
                } else {
                    Color::Muted
                }),
            )
            .metadata(Metadata::label("HWID Mode", profile.hwid_label()))
            .metadata(Metadata::label(
                "Ignore Provider Rules",
                if profile.ignore_provider_rules {
                    "Yes"
                } else {
                    "No"
                },
            ));

        if let Some(traffic) = format_traffic(profile.used(), profile.limit()) {
            detail = detail.metadata(Metadata::label("Traffic", traffic));
        }

        if let Some(expiry) = profile.expires().map(format_expiry) {
            detail = detail.metadata(Metadata::label("Expires", expiry));
        }

        detail
    }
}

impl LauncherPage for ProfileDetailPage {
    fn content(&mut self, query: &str, _cx: &mut Context<Self>) -> Content {
        let Some(profile) = self
            .data
            .profiles
            .iter()
            .find(|p| p.id == self.profile_id)
            .cloned()
        else {
            return List::new()
                .filtering(false)
                .title(crate::language::text("Profile"))
                .empty(
                    EmptyView::new("Profile not found")
                        .description("This profile may have been removed. Press Esc to return.")
                        .icon(IconName::User),
                )
                .into();
        };

        let detail = Self::build_detail(&profile);
        let mut items = Vec::new();

        // 1. Activate profile
        if matches_query(query, &["Activate Profile", "use", "switch", "active"]) {
            let service = self.service.clone();
            let id = profile.id.clone();
            let mut item = Item::new("vpnx-prof-activate", "Activate Profile")
                .subtitle(if profile.active {
                    "Currently active subscription target"
                } else {
                    "Switch active VPN subscription to this profile"
                })
                .icon(IconName::CheckCircle)
                .detail(detail.clone())
                .action(
                    Action::new("Activate Profile", move |_, _| {
                        service.dispatch(VpnxCommand::UseProfile(id.clone()));
                        Outcome::Stay
                    })
                    .icon(IconName::CheckCircle),
                );
            if profile.active {
                item = item.accessory(Accessory::tag("Active").color(Color::Success));
            }
            items.push(item);
        }

        // 2. Update subscription
        if matches_query(
            query,
            &["Update Subscription", "refresh", "download", "sync"],
        ) {
            let service = self.service.clone();
            let id = profile.id.clone();
            items.push(
                Item::new("vpnx-prof-update", "Update Subscription")
                    .subtitle("Re-download nodes and traffic metadata from provider")
                    .icon(IconName::Refresh)
                    .detail(detail.clone())
                    .action(
                        Action::new("Update Subscription", move |_, _| {
                            service.dispatch(VpnxCommand::UpdateProfile(id.clone()));
                            Outcome::Stay
                        })
                        .icon(IconName::Refresh),
                    ),
            );
        }

        // 3. Toggle Pool membership
        if matches_query(query, &["Include in Multi-Profile Pool", "pool", "toggle"]) {
            let service = self.service.clone();
            let id = profile.id.clone();
            let next_in_pool = !profile.in_pool;
            items.push(
                Item::new("vpnx-prof-pool", "Multi-Profile Pool Membership")
                    .subtitle(if profile.in_pool {
                        "Included when Multi-Profile Pool is active — Enter to exclude"
                    } else {
                        "Excluded from Multi-Profile Pool — Enter to include"
                    })
                    .icon(IconName::Layers)
                    .accessory(
                        Accessory::tag(if profile.in_pool {
                            "In Pool"
                        } else {
                            "Excluded"
                        })
                        .color(if profile.in_pool {
                            Color::Accent
                        } else {
                            Color::Muted
                        }),
                    )
                    .detail(detail.clone())
                    .action(
                        Action::new(
                            if next_in_pool {
                                "Add to Pool"
                            } else {
                                "Remove from Pool"
                            },
                            move |_, _| {
                                service.dispatch(VpnxCommand::SetProfileInPool(
                                    id.clone(),
                                    next_in_pool,
                                ));
                                Outcome::Stay
                            },
                        )
                        .icon(IconName::Layers),
                    ),
            );
        }

        // 4. HWID Mode (cycle + direct actions)
        if matches_query(query, &["HWID Mode", "auto", "always", "never", "hardware"]) {
            let service_cycle = self.service.clone();
            let id_cycle = profile.id.clone();
            let next_mode = profile.next_hwid_mode().to_string();

            let mut panel = ActionPanel::new().action(
                Action::new(format!("Cycle HWID Mode (-> {next_mode})"), move |_, _| {
                    service_cycle.dispatch(VpnxCommand::SetProfileHwidMode(
                        id_cycle.clone(),
                        next_mode.clone(),
                    ));
                    Outcome::Stay
                })
                .icon(IconName::Sliders),
            );

            for (mode_val, mode_title) in [
                ("auto", "Set HWID: Auto"),
                ("always", "Set HWID: Always"),
                ("never", "Set HWID: Never"),
            ] {
                let svc = self.service.clone();
                let pid = profile.id.clone();
                panel = panel.action(
                    Action::new(mode_title, move |_, _| {
                        svc.dispatch(VpnxCommand::SetProfileHwidMode(
                            pid.clone(),
                            mode_val.to_string(),
                        ));
                        Outcome::Stay
                    })
                    .icon(IconName::Sliders),
                );
            }

            items.push(
                Item::new("vpnx-prof-hwid", "HWID Mode")
                    .subtitle("Send device HWID headers when fetching this subscription")
                    .icon(IconName::Sliders)
                    .accessory(Accessory::tag(profile.hwid_label()).color(Color::Info))
                    .detail(detail.clone())
                    .actions(panel),
            );
        }

        // 5. Ignore Provider Rules
        if matches_query(query, &["Ignore Provider Rules", "rules", "override"]) {
            let service = self.service.clone();
            let id = profile.id.clone();
            let next_ignore = !profile.ignore_provider_rules;
            items.push(
                Item::new("vpnx-prof-ignore-rules", "Ignore Provider Rules")
                    .subtitle("Discard provider routing rules and rely on your overlays & community rules")
                    .icon(IconName::Filter)
                    .accessory(
                        Accessory::tag(if profile.ignore_provider_rules {
                            "Ignoring"
                        } else {
                            "Using Provider"
                        })
                        .color(if profile.ignore_provider_rules {
                            Color::Warning
                        } else {
                            Color::Muted
                        }),
                    )
                    .detail(detail.clone())
                    .action(
                        Action::new(
                            if next_ignore {
                                "Ignore Provider Rules"
                            } else {
                                "Use Provider Rules"
                            },
                            move |_, _| {
                                service.dispatch(VpnxCommand::SetProfileIgnoreRules(
                                    id.clone(),
                                    next_ignore,
                                ));
                                Outcome::Stay
                            },
                        )
                        .icon(IconName::Filter),
                    ),
            );
        }

        // 6. Remove Profile
        if matches_query(query, &["Remove Profile", "delete", "uninstall"]) {
            let service = self.service.clone();
            let id = profile.id.clone();
            items.push(
                Item::new("vpnx-prof-remove", "Remove Profile")
                    .subtitle("Delete this subscription profile from conchy-vpnx")
                    .icon(IconName::Trash)
                    .accessory(Accessory::tag("Destructive").color(Color::Error))
                    .detail(detail)
                    .action(
                        Action::new("Remove Profile", move |_, _| {
                            service.dispatch(VpnxCommand::RemoveProfile(id.clone()));
                            Outcome::Pop
                        })
                        .icon(IconName::Trash)
                        .destructive(),
                    ),
            );
        }

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(!self.pending.is_empty())
            .title(profile.display_name().to_string())
            .placeholder("Filter profile actions…")
            .empty(
                EmptyView::new("No matching profile actions")
                    .description("Clear the filter to see all actions for this profile")
                    .icon(IconName::User),
            );

        if !items.is_empty() {
            list = list.section(Section::new("Profile Controls").items(items));
        }

        list.into()
    }
}

// ---------------------------------------------------------------------------
// SecretPromptPage
// ---------------------------------------------------------------------------

type Validate = Rc<dyn Fn(&str) -> Result<(), String>>;
type Submit = Rc<dyn Fn(String, &mut App) -> Outcome>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretMask {
    /// Masks URLs to scheme + host only (never shows path/query/credentials).
    Url,
    /// Masks arbitrary tokens/secrets completely (only shows character count).
    Secret,
}

/// Prompt page for sensitive inputs (subscription URLs, bearer tokens).
///
/// Never prefills the search field and never displays the full secret in the
/// confirmation row.
pub struct SecretPromptPage {
    title: SharedString,
    hint: SharedString,
    verb: SharedString,
    mask: SecretMask,
    allow_empty: bool,
    empty_label: SharedString,
    validate: Validate,
    submit: Submit,
}

impl SecretPromptPage {
    pub fn ask_url(
        cx: &mut App,
        title: impl Into<SharedString>,
        hint: impl Into<SharedString>,
        verb: impl Into<SharedString>,
        submit: impl Fn(String, &mut App) -> Outcome + 'static,
    ) -> Outcome {
        Self::ask(
            cx,
            title,
            hint,
            verb,
            SecretMask::Url,
            false,
            "",
            validate_http_url,
            submit,
        )
    }

    pub fn ask_token(
        cx: &mut App,
        title: impl Into<SharedString>,
        hint: impl Into<SharedString>,
        verb: impl Into<SharedString>,
        allow_empty: bool,
        empty_label: impl Into<SharedString>,
        submit: impl Fn(String, &mut App) -> Outcome + 'static,
    ) -> Outcome {
        Self::ask(
            cx,
            title,
            hint,
            verb,
            SecretMask::Secret,
            allow_empty,
            empty_label,
            |_| Ok(()),
            submit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ask(
        cx: &mut App,
        title: impl Into<SharedString>,
        hint: impl Into<SharedString>,
        verb: impl Into<SharedString>,
        mask: SecretMask,
        allow_empty: bool,
        empty_label: impl Into<SharedString>,
        validate: impl Fn(&str) -> Result<(), String> + 'static,
        submit: impl Fn(String, &mut App) -> Outcome + 'static,
    ) -> Outcome {
        let page = cx.new(|_| Self {
            title: title.into(),
            hint: hint.into(),
            verb: verb.into(),
            mask,
            allow_empty,
            empty_label: empty_label.into(),
            validate: Rc::new(validate),
            submit: Rc::new(submit),
        });
        // Never prefill secrets: always start with an empty search box.
        Outcome::push_with_input(page, String::new())
    }

    fn masked_row_title(&self, text: &str) -> String {
        let len = text.chars().count();
        match self.mask {
            SecretMask::Url => {
                let redacted = redact_url(text);
                format!("{} ({redacted} · {len} chars)", self.verb)
            }
            SecretMask::Secret => {
                format!("{} (secret · {len} chars)", self.verb)
            }
        }
    }
}

impl LauncherPage for SecretPromptPage {
    fn content(&mut self, query: &str, _cx: &mut Context<Self>) -> Content {
        let text = query.trim().to_string();
        let list = List::new()
            .filtering(false)
            .masked_input(true)
            .title(self.title.clone())
            .placeholder(self.hint.clone());

        if text.is_empty() {
            if self.allow_empty {
                let submit = self.submit.clone();
                let label = if self.empty_label.is_empty() {
                    format!("{} (empty)", self.verb)
                } else {
                    self.empty_label.to_string()
                };
                return list
                    .item(
                        Item::new("secret-submit-empty", label.clone())
                            .subtitle("Press Enter to continue without entering a secret")
                            .icon(IconName::Check)
                            .actions(
                                ActionPanel::new().action(Action::new(label, move |_, cx| {
                                    submit(String::new(), cx)
                                })),
                            ),
                    )
                    .into();
            }
            return list
                .empty(EmptyView::new(self.hint.clone()).icon(IconName::Lock))
                .into();
        }

        match (self.validate)(&text) {
            Err(reason) => list
                .empty(EmptyView::new(reason).icon(IconName::Lock))
                .into(),
            Ok(()) => {
                let submit = self.submit.clone();
                let value = text.clone();
                let row_title = self.masked_row_title(&text);
                list.item(
                    Item::new("secret-submit", row_title)
                        .subtitle("Secret value is masked and will not be echoed")
                        .icon(IconName::Lock)
                        .actions(
                            ActionPanel::new()
                                .action(Action::new(self.verb.clone(), move |_, cx| {
                                    submit(value.clone(), cx)
                                })),
                        ),
                )
                .into()
            }
        }
    }
}
