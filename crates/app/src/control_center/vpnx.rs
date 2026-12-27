//! Compact conchy-vpnx quick-control section for the Control Center.
//!
//! Full management (profiles & pool, HWID, subscriptions, rules & overlays,
//! multi-group management, and detailed DPI tuning) lives in the `;vpnx`
//! launcher module.

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, MouseButton, MouseDownEvent, SharedString, Window,
    div, prelude::*, px,
};
use services::{
    ProxyGroup, VpnxActiveTarget, VpnxCommand, VpnxData, VpnxMode, VpnxState, VpnxSubscriber,
};
use ui::{ActiveTheme, Color, Icon, IconName, IconSize, Radius, Spacing, Spinner, TextSize};

use crate::config::ActiveConfig;
use crate::state::{AppState, watch};
use crate::windows::ShellWindows;

use super::list;
use super::tooltip::control_center_tooltip;

/// Latency above this is shown as a warning.
const SLOW_MS: u32 = 300;

const ROUTING_MODES: [(&str, &str, &str); 3] = [
    ("rule", "Rule", "Route traffic according to rules"),
    ("global", "Global", "Send all traffic through the proxy"),
    ("direct", "Direct", "Bypass proxy and connect directly"),
];

pub struct VpnxSection {
    /// Whether the primary selectable proxy group picker is expanded.
    server_picker_open: bool,
}

impl VpnxSection {
    pub fn new(_parent_focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        let service = AppState::vpnx(cx).clone();
        // The selected proxy can change from the CLI without a signal.
        if service.get().state == VpnxState::Up {
            service.dispatch(VpnxCommand::RefreshGroups);
        }
        watch(cx, service.subscribe(), |_, _, cx| cx.notify());
        watch(cx, service.pending_signal(), |_, _, cx| cx.notify());
        Self {
            server_picker_open: false,
        }
    }

    fn toggle_server_picker(&mut self, cx: &mut Context<Self>) {
        self.server_picker_open = !self.server_picker_open;
        cx.notify();
    }

    fn render_primary_picker(
        &self,
        group: &ProxyGroup,
        data: &VpnxData,
        service: &VpnxSubscriber,
        cx: &mut Context<Self>,
    ) -> Div {
        let expanded = self.server_picker_open;
        let testing = data.testing_groups.contains(&group.name);
        let on_toggle = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.toggle_server_picker(cx);
        });

        let cx: &App = cx;
        let theme = cx.theme();
        let hover = theme.colors.element_hover;
        let test = {
            let service = service.clone();
            let name = group.name.clone();
            move |_: &mut App| service.dispatch(VpnxCommand::TestDelay(name.clone()))
        };

        let summary = if !group.now.is_empty() {
            group.now.clone()
        } else {
            format!("{} nodes", group.all.len())
        };

        div()
            .flex()
            .flex_col()
            .gap(Spacing::XSmall.pixels())
            .pt(Spacing::Small.pixels())
            .border_t_1()
            .border_color(theme.colors.border_variant)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Spacing::XSmall.pixels())
                    .text_size(TextSize::XSmall.rems())
                    .child(
                        div()
                            .id("vpnx-primary-group-toggle")
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap(Spacing::XSmall.pixels())
                            .px(Spacing::XSmall.pixels())
                            .py(px(2.))
                            .rounded(Radius::Small.pixels())
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_mouse_down(MouseButton::Left, on_toggle)
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                            )
                            .child(
                                div()
                                    .text_color(theme.colors.text)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(group.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_color(theme.colors.text_muted)
                                    .child(summary),
                            ),
                    )
                    .when(testing, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(theme.colors.accent)
                                .child(Spinner::new().size(IconSize::XSmall)),
                        )
                    })
                    .when(!testing, |el| {
                        el.child(list::action_button(
                            "vpnx-primary-group-test",
                            IconName::Gauge,
                            theme.colors.text_muted,
                            crate::language::text("Test latency"),
                            test,
                            cx,
                        ))
                    }),
            )
            .when(expanded, |el| {
                el.child(
                    list::list("vpnx-primary-group-list", cx)
                        .max_h(px(180.))
                        .children(group.all.iter().enumerate().map(|(index, proxy)| {
                            let selected = *proxy == group.now;
                            let delay = data.delays.get(proxy).copied();
                            render_member(index, group, proxy, selected, delay, service, cx)
                        })),
                )
            })
    }
}

impl Render for VpnxSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let service = AppState::vpnx(cx).clone();
        let data = service.get();
        let pending = service.pending();
        let busy = pending.iter().any(|c| {
            matches!(
                c,
                VpnxCommand::Up
                    | VpnxCommand::Down
                    | VpnxCommand::SetMode(_)
                    | VpnxCommand::SetRoutingMode(_)
            )
        });

        let primary_picker = (data.state == VpnxState::Up)
            .then(|| primary_selectable_group(&data))
            .flatten()
            .map(|group| self.render_primary_picker(group, &data, &service, cx));

        let cx: &App = cx;
        let vpnx_prefix = cx.config().launcher.modules.vpnx.prefix.clone();
        let header = move |header: Div| {
            let theme = cx.theme();
            let hover = theme.colors.element_hover;
            let tip = format!("Open full VPNx manager ({vpnx_prefix})");
            header.child(
                div()
                    .id("vpnx-open-manager")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(Spacing::Small.pixels())
                    .py(px(2.))
                    .rounded(Radius::Small.pixels())
                    .bg(theme.colors.element_background)
                    .border_1()
                    .border_color(theme.colors.border)
                    .text_size(TextSize::XSmall.rems())
                    .text_color(theme.colors.text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .tooltip(control_center_tooltip(tip))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        let prefix = cx.config().launcher.modules.vpnx.prefix.clone();
                        ShellWindows::close_panel(cx);
                        cx.defer(move |cx| {
                            crate::launcher::toggle(Some(prefix), cx);
                        });
                    })
                    .child(
                        Icon::new(IconName::Sliders)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child(crate::language::text("Manage")),
            )
        };

        list::section(IconName::Globe, "VPNX", header, cx)
            .child(render_status(&data, busy, cx))
            .when_some(
                render_notices(&data, &pending, &service, cx),
                |el, notice| el.child(notice),
            )
            .child(render_routing_modes(
                data.routing_mode_or_default(),
                busy,
                &service,
                cx,
            ))
            .child(render_modes(data.mode, busy, &service, cx))
            .child(render_dpi_row(&data, &pending, &service, cx))
            .when_some(primary_picker, |el, picker| el.child(picker))
    }
}

/// Active target label: `"Pool"`, active profile display name, or subscription name.
fn active_target_label(data: &VpnxData) -> Option<String> {
    match &data.active_target {
        Some(VpnxActiveTarget::Pool) => Some("Pool".to_string()),
        Some(VpnxActiveTarget::Profile(id)) => data
            .profiles
            .iter()
            .find(|p| p.id == *id)
            .map(|p| p.display_name().to_string())
            .or_else(|| {
                data.subscription
                    .configured
                    .then(|| data.subscription.name().to_string())
            })
            .or_else(|| Some(id.clone())),
        None => data
            .profiles
            .iter()
            .find(|p| p.active)
            .map(|p| p.display_name().to_string())
            .or_else(|| {
                data.subscription
                    .configured
                    .then(|| data.subscription.name().to_string())
            }),
    }
}

/// Primary status summary line combining state, active target, and effective transport.
fn status_summary_line(data: &VpnxData) -> String {
    match data.state {
        VpnxState::Up => {
            let mut parts = vec![crate::language::text("Connected").to_string()];
            if let Some(target) = active_target_label(data) {
                parts.push(target);
            }
            if let Some(mode) = data.effective_mode {
                parts.push(mode.label().to_string());
            }
            parts.join(" · ")
        }
        VpnxState::Starting => "Starting…".to_string(),
        VpnxState::Restarting => "mihomo crashed, restarting…".to_string(),
        VpnxState::Error => {
            if data.last_error.is_empty() {
                "Error".to_string()
            } else {
                data.last_error.clone()
            }
        }
        VpnxState::Down => match active_target_label(data) {
            Some(target) => format!("Off · {target}"),
            None => crate::language::text("Off").to_string(),
        },
    }
}

/// First selectable proxy group, used for the compact quick-picker.
fn primary_selectable_group(data: &VpnxData) -> Option<&ProxyGroup> {
    data.groups.iter().find(|g| g.is_selectable())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DelayTone {
    Muted,
    Success,
    Warning,
    Error,
}

fn format_delay(delay: Option<Option<u32>>) -> (String, DelayTone) {
    match delay {
        None => (String::new(), DelayTone::Muted),
        Some(None) => ("×".to_string(), DelayTone::Error),
        Some(Some(ms)) if ms > SLOW_MS => (format!("{ms} ms"), DelayTone::Warning),
        Some(Some(ms)) => (format!("{ms} ms"), DelayTone::Success),
    }
}

/// Status summary line + active server when connected.
fn render_status(data: &VpnxData, busy: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let color = match data.state {
        VpnxState::Up => theme.colors.status.success,
        VpnxState::Starting | VpnxState::Down => theme.colors.text_muted,
        VpnxState::Restarting => theme.colors.status.warning,
        VpnxState::Error => theme.colors.status.error,
    };
    let spinning = busy || matches!(data.state, VpnxState::Starting | VpnxState::Restarting);
    let active_server = (data.state == VpnxState::Up)
        .then(|| data.current_server().map(str::to_string))
        .flatten();

    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(TextSize::XSmall.rems())
        .child(
            div()
                .flex()
                .items_center()
                .gap(Spacing::XSmall.pixels())
                .text_color(color)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .child(status_summary_line(data)),
                )
                .when(spinning, |el| {
                    el.child(Spinner::new().size(IconSize::XSmall))
                }),
        )
        .when_some(active_server, |el, server| {
            el.child(
                div()
                    .text_color(theme.colors.text_muted)
                    .truncate()
                    .child(format!("Server: {server}")),
            )
        })
}

/// Compact error, warning, and TUN permission notices (only rendered when needed).
fn render_notices(
    data: &VpnxData,
    pending: &[VpnxCommand],
    service: &VpnxSubscriber,
    cx: &App,
) -> Option<Div> {
    let theme = cx.theme();
    let missing_mihomo = data.mihomo_path.is_empty();
    let needs_tun = !missing_mihomo && !data.can_tun && data.mode != VpnxMode::Proxy;
    let extra_last_error = (data.state != VpnxState::Error && !data.last_error.is_empty())
        .then(|| data.last_error.clone());
    let has_any = missing_mihomo
        || needs_tun
        || extra_last_error.is_some()
        || data.command_error.is_some()
        || !data.warnings.is_empty();

    if !has_any {
        return None;
    }

    let granting = pending.contains(&VpnxCommand::GrantTun);
    let hover = theme.colors.element_hover;

    Some(
        div()
            .flex()
            .flex_col()
            .gap(Spacing::XSmall.pixels())
            .text_size(TextSize::XSmall.rems())
            .when(missing_mihomo, |el| {
                el.child(
                    div()
                        .text_color(theme.colors.status.error)
                        .child("mihomo is not installed"),
                )
            })
            .when_some(extra_last_error, |el, err| {
                el.child(div().text_color(theme.colors.status.error).child(err))
            })
            .when_some(data.command_error.clone(), |el, err| {
                el.child(div().text_color(theme.colors.status.error).child(err))
            })
            .when(!data.warnings.is_empty(), |el| {
                let summary = match data.warnings.len() {
                    1 => "1 config warning".to_string(),
                    n => format!("{n} config warnings"),
                };
                let details: SharedString = data.warnings.join("\n").into();
                el.child(
                    div()
                        .id("vpnx-warnings")
                        .text_color(theme.colors.status.warning)
                        .child(summary)
                        .tooltip(control_center_tooltip(details)),
                )
            })
            .when(needs_tun, |el| {
                let service = service.clone();
                let label = if data.mode == VpnxMode::Tun {
                    "TUN needs permission"
                } else {
                    "No TUN permission, using proxy"
                };
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Spacing::Small.pixels())
                        .child(
                            div()
                                .flex_1()
                                .text_color(theme.colors.status.warning)
                                .child(label),
                        )
                        .child(
                            div()
                                .id("vpnx-grant-tun")
                                .px(Spacing::Small.pixels())
                                .py(px(2.))
                                .rounded(Radius::Small.pixels())
                                .border_1()
                                .border_color(theme.colors.accent)
                                .text_color(theme.colors.text)
                                .tooltip(control_center_tooltip(
                                    "Run setcap on mihomo (asks for your password)",
                                ))
                                .when(granting, |el| {
                                    el.child(Spinner::new().size(IconSize::XSmall))
                                })
                                .when(!granting, |el| {
                                    el.cursor_pointer()
                                        .hover(move |s| s.bg(hover))
                                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                            service.dispatch(VpnxCommand::GrantTun);
                                        })
                                        .child("Grant TUN")
                                }),
                        ),
                )
            }),
    )
}

/// Rule / Global / Direct routing mode pills.
fn render_routing_modes(current: &str, busy: bool, service: &VpnxSubscriber, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .gap(Spacing::XSmall.pixels())
        .children(ROUTING_MODES.into_iter().map(|(mode, label, tip)| {
            let selected = current.eq_ignore_ascii_case(mode);
            let service = service.clone();
            let hover = theme.colors.element_hover;
            div()
                .id(SharedString::from(format!("vpnx-routing-{mode}")))
                .flex_1()
                .flex()
                .justify_center()
                .py(Spacing::XSmall.pixels())
                .rounded(Radius::Small.pixels())
                .border_1()
                .text_size(TextSize::XSmall.rems())
                .when(selected, |el| {
                    el.border_color(theme.colors.accent)
                        .bg(theme.colors.element_selected)
                        .text_color(theme.colors.text)
                })
                .when(!selected, |el| {
                    el.border_color(theme.colors.border_variant)
                        .text_color(theme.colors.text_muted)
                })
                .when(!selected && !busy, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            service.dispatch(VpnxCommand::SetRoutingMode(mode.to_string()));
                        })
                })
                .tooltip(control_center_tooltip(tip))
                .child(label)
        }))
}

/// Auto / TUN / Proxy transport mode pills.
fn render_modes(current: VpnxMode, busy: bool, service: &VpnxSubscriber, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .gap(Spacing::XSmall.pixels())
        .children(VpnxMode::ALL.into_iter().map(|mode| {
            let selected = mode == current;
            let service = service.clone();
            let hover = theme.colors.element_hover;
            div()
                .id(SharedString::from(format!("vpnx-mode-{}", mode.as_str())))
                .flex_1()
                .flex()
                .justify_center()
                .py(Spacing::XSmall.pixels())
                .rounded(Radius::Small.pixels())
                .border_1()
                .text_size(TextSize::XSmall.rems())
                .when(selected, |el| {
                    el.border_color(theme.colors.accent)
                        .bg(theme.colors.element_selected)
                        .text_color(theme.colors.text)
                })
                .when(!selected, |el| {
                    el.border_color(theme.colors.border_variant)
                        .text_color(theme.colors.text_muted)
                })
                .when(!selected && !busy, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            service.dispatch(VpnxCommand::SetMode(mode));
                        })
                })
                .tooltip(control_center_tooltip(match mode {
                    VpnxMode::Auto => "TUN when allowed, system proxy otherwise",
                    VpnxMode::Tun => "All traffic through a virtual interface",
                    VpnxMode::Proxy => "HTTP/SOCKS proxy for newly started apps",
                }))
                .child(mode.label())
        }))
}

/// Compact Zapret2 DPI bypass row: status (+ strategy when running), Tune, and On/Off toggle.
fn render_dpi_row(
    data: &VpnxData,
    pending: &[VpnxCommand],
    service: &VpnxSubscriber,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let toggling = pending
        .iter()
        .any(|c| matches!(c, VpnxCommand::SetDpiEnabled(_)));
    let tuning = data.dpi_state == "tuning"
        || pending
            .iter()
            .any(|c| matches!(c, VpnxCommand::AutotuneDpi));

    let (status_label, status_color) = match data.dpi_state.as_str() {
        "running" => ("Running", theme.colors.status.success),
        "starting" => ("Starting…", theme.colors.status.warning),
        "tuning" => ("Tuning…", theme.colors.status.warning),
        "error" => ("Error", theme.colors.status.error),
        _ => (crate::language::text("Off"), theme.colors.text_muted),
    };

    let enabled = data.dpi_switch_on();
    let svc_toggle = service.clone();
    let svc_tune = service.clone();
    let hover = theme.colors.element_hover;

    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .pt(Spacing::Small.pixels())
        .border_t_1()
        .border_color(theme.colors.border_variant)
        .text_size(TextSize::XSmall.rems())
        .child(
            div()
                .flex()
                .items_center()
                .gap(Spacing::XSmall.pixels())
                .child(Icon::new(IconName::Shield).size(IconSize::XSmall).color(
                    if data.is_dpi_running() {
                        Color::Success
                    } else {
                        Color::Muted
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .items_center()
                        .gap(Spacing::XSmall.pixels())
                        .child(
                            div()
                                .text_color(theme.colors.text)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child("DPI"),
                        )
                        .child(div().text_color(status_color).child(status_label)),
                )
                .child(if tuning {
                    div()
                        .flex()
                        .items_center()
                        .text_color(theme.colors.status.warning)
                        .child(Spinner::new().size(IconSize::XSmall))
                        .into_any_element()
                } else {
                    div()
                        .id("vpnx-dpi-autotune")
                        .px(Spacing::Small.pixels())
                        .py(px(2.))
                        .rounded(Radius::Small.pixels())
                        .bg(theme.colors.element_background)
                        .border_1()
                        .border_color(theme.colors.border)
                        .text_color(theme.colors.text)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .tooltip(control_center_tooltip(
                            "Auto-tune Zapret2 DPI bypass strategy",
                        ))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            svc_tune.dispatch(VpnxCommand::AutotuneDpi);
                        })
                        .child("Tune")
                        .into_any_element()
                })
                .child(toggle_pill(
                    "vpnx-dpi-toggle",
                    if enabled {
                        crate::language::text("On")
                    } else {
                        crate::language::text("Off")
                    },
                    enabled,
                    toggling,
                    "Enable or disable Zapret2 DPI bypass",
                    cx,
                    move || svc_toggle.dispatch(VpnxCommand::SetDpiEnabled(!enabled)),
                )),
        )
        .when(
            data.is_dpi_running() && !data.dpi_strategy.is_empty(),
            |el| {
                el.child(
                    div()
                        .pl(Spacing::Large.pixels())
                        .text_color(theme.colors.text_muted)
                        .truncate()
                        .child(data.dpi_strategy.clone()),
                )
            },
        )
}

#[allow(clippy::too_many_arguments)]
fn toggle_pill(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    busy: bool,
    tooltip: &'static str,
    cx: &App,
    on_click: impl Fn() + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let hover = theme.colors.element_hover;
    div()
        .id(id.into())
        .px(Spacing::Small.pixels())
        .py(px(2.))
        .rounded(Radius::Small.pixels())
        .border_1()
        .border_color(if active {
            theme.colors.accent
        } else {
            theme.colors.border_variant
        })
        .bg(if active {
            theme.colors.element_selected
        } else {
            theme.colors.element_background
        })
        .text_color(if active {
            theme.colors.text
        } else {
            theme.colors.text_muted
        })
        .tooltip(control_center_tooltip(tooltip))
        .when(busy, |el| el.child(Spinner::new().size(IconSize::XSmall)))
        .when(!busy, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_mouse_down(MouseButton::Left, move |_, _, _| on_click())
                .child(label.into())
        })
        .into_any_element()
}

fn render_member(
    index: usize,
    group: &ProxyGroup,
    proxy: &str,
    selected: bool,
    delay: Option<Option<u32>>,
    service: &VpnxSubscriber,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let (delay_text, tone) = format_delay(delay);
    let delay_color = match tone {
        DelayTone::Muted => theme.colors.text_muted,
        DelayTone::Success => theme.colors.status.success,
        DelayTone::Warning => theme.colors.status.warning,
        DelayTone::Error => theme.colors.status.error,
    };

    list::row(format!("vpnx-primary-{index}"), selected, cx)
        .when(!selected, |el| {
            let service = service.clone();
            let group = group.name.clone();
            let proxy = proxy.to_string();
            el.on_mouse_down(MouseButton::Left, move |_, _, _| {
                service.dispatch(VpnxCommand::Select {
                    group: group.clone(),
                    proxy: proxy.clone(),
                });
            })
        })
        .child(list::row_label(proxy.to_string(), cx))
        .child(
            div()
                .w(px(52.))
                .text_right()
                .text_size(TextSize::XSmall.rems())
                .text_color(delay_color)
                .child(delay_text),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use services::{SubscriptionInfo, VpnxProfile};

    fn selector_group(name: &str, now: &str) -> ProxyGroup {
        ProxyGroup {
            name: name.to_string(),
            kind: "Selector".to_string(),
            now: now.to_string(),
            all: vec!["DE-1".to_string(), "NL-1".to_string()],
        }
    }

    #[test]
    fn active_target_label_prefers_pool_then_profile_then_subscription() {
        let mut data = VpnxData {
            active_target: Some(VpnxActiveTarget::Pool),
            ..Default::default()
        };
        assert_eq!(active_target_label(&data).as_deref(), Some("Pool"));

        data.active_target = Some(VpnxActiveTarget::Profile("p1".to_string()));
        data.profiles.push(VpnxProfile {
            id: "p1".to_string(),
            name: "Main VPN".to_string(),
            active: true,
            ..Default::default()
        });
        assert_eq!(active_target_label(&data).as_deref(), Some("Main VPN"));

        data.active_target = None;
        data.profiles.clear();
        data.subscription = SubscriptionInfo {
            configured: true,
            title: Some("Legacy Sub".to_string()),
            ..Default::default()
        };
        assert_eq!(active_target_label(&data).as_deref(), Some("Legacy Sub"));
    }

    #[test]
    fn status_summary_line_includes_target_and_transport() {
        let data = VpnxData {
            state: VpnxState::Up,
            effective_mode: Some(VpnxMode::Tun),
            active_target: Some(VpnxActiveTarget::Pool),
            ..Default::default()
        };
        assert_eq!(status_summary_line(&data), "Connected · Pool · TUN");

        let down = VpnxData {
            state: VpnxState::Down,
            active_target: Some(VpnxActiveTarget::Pool),
            ..Default::default()
        };
        assert_eq!(status_summary_line(&down), "Off · Pool");
    }

    #[test]
    fn primary_selectable_group_skips_non_selectors() {
        let data = VpnxData {
            groups: vec![
                ProxyGroup {
                    name: "Fastest".to_string(),
                    kind: "URLTest".to_string(),
                    now: "DE-1".to_string(),
                    all: vec!["DE-1".to_string()],
                },
                selector_group("Proxy", "NL-1"),
            ],
            ..Default::default()
        };
        let group = primary_selectable_group(&data).expect("expected selector");
        assert_eq!(group.name, "Proxy");
    }

    #[test]
    fn format_delay_classifies_tones() {
        assert_eq!(format_delay(None), (String::new(), DelayTone::Muted));
        assert_eq!(
            format_delay(Some(None)),
            ("×".to_string(), DelayTone::Error)
        );
        assert_eq!(
            format_delay(Some(Some(42))),
            ("42 ms".to_string(), DelayTone::Success)
        );
        assert_eq!(
            format_delay(Some(Some(SLOW_MS + 1))),
            (format!("{} ms", SLOW_MS + 1), DelayTone::Warning)
        );
    }
}
