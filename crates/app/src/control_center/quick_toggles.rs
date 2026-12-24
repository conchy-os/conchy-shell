//! Quick toggle buttons for the Control Center.
//!
//! Provides compact modules for WiFi, Bluetooth, VPN, Microphone, and Camera
//! status.

use gpui::{AnyElement, App, Hsla, MouseButton, div, prelude::*, px};
use services::{
    AudioCommand, BluetoothCommand, BluetoothState, NetworkCommand, NightLightCommand,
    NightLightSchedule, VpnxCommand, VpnxState,
};
use ui::patterns::surface_radius;
use ui::{ActiveTheme, Color, Fade, Icon, IconName, IconSize, Opacity, Spacing, TextSize};

use crate::config::State;
use crate::state::AppState;

/// Which section is currently expanded
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExpandedSection {
    #[default]
    None,
    NightLight,
    WiFi,
    Bluetooth,
    Vpn,
    /// conchy-vpnx (mihomo)
    Vpnx,
    Power,
}

/// Render the quick toggles row
pub fn render_quick_toggles(
    expanded: ExpandedSection,
    on_toggle_section: impl Fn(ExpandedSection, &mut App) + Clone + 'static,
    cx: &App,
) -> impl IntoElement {
    let network = AppState::network(cx).get();
    let bluetooth = AppState::bluetooth(cx).get();
    let audio = AppState::audio(cx).get();
    let privacy = AppState::privacy(cx).get();

    let wifi_enabled = network.wifi_enabled;
    let wifi_connected = network
        .active_connections
        .iter()
        .any(|c| matches!(c, services::ActiveConnectionInfo::WiFi { .. }));
    let wifi_name = network.active_connections.iter().find_map(|c| {
        if let services::ActiveConnectionInfo::WiFi { name, .. } = c {
            Some(name.clone())
        } else {
            None
        }
    });

    let bt_active = bluetooth.state == BluetoothState::Active;
    let mut connected = bluetooth.devices.iter().filter(|d| d.connected);

    let mic_muted = audio.source_muted;
    let cam_active = privacy.webcam_access();

    let wifi_status = if !wifi_enabled {
        crate::language::text("Off").to_string()
    } else if let Some(name) = wifi_name.clone() {
        name
    } else if wifi_connected {
        crate::language::text("Connected").to_string()
    } else {
        crate::language::text("On").to_string()
    };

    let bt_status = if !bt_active {
        crate::language::text("Off").to_string()
    } else if let Some(first) = connected.next() {
        let others = connected.count();
        if others == 0 {
            first.name.clone()
        } else {
            format!("{} +{others}", first.name)
        }
    } else {
        crate::language::text("On").to_string()
    };

    // Shown only when there is a profile to toggle.
    let vpns = network.vpn_profiles.clone();
    let active_vpns: Vec<_> = vpns.iter().filter(|v| v.active).cloned().collect();
    let vpn_status = match active_vpns.as_slice() {
        [] => crate::language::text("Off").to_string(),
        [vpn] => vpn.name.clone(),
        many => format!("{} on", many.len()),
    };

    // Shown only while the conchy-vpnx daemon is running.
    let vpnx = AppState::vpnx(cx).get();
    let vpnx_on = vpnx.state.is_on();
    let vpnx_status = match vpnx.state {
        VpnxState::Up => vpnx
            .current_server()
            .map(str::to_string)
            .or_else(|| vpnx.effective_mode.map(|m| m.label().to_string()))
            .unwrap_or_else(|| crate::language::text("On").to_string()),
        VpnxState::Starting => "Starting...".to_string(),
        VpnxState::Restarting => "Restarting...".to_string(),
        VpnxState::Error => "Error".to_string(),
        VpnxState::Down => {
            if vpnx.is_dpi_running() {
                "DPI".to_string()
            } else {
                crate::language::text("Off").to_string()
            }
        }
    };
    let services_vpnx = AppState::vpnx(cx).clone();
    let on_expand_vpnx = on_toggle_section.clone();

    let mic_status = if mic_muted {
        crate::language::text("Muted")
    } else {
        crate::language::text("Default")
    };
    let cam_status = if cam_active {
        crate::language::text("In use")
    } else {
        crate::language::text("Idle")
    };

    let night = AppState::night_light(cx).get();
    let night_status = if !night.available {
        crate::language::text("Off").to_string()
    } else if night.active {
        format!("{}K", night.effective_temperature)
    } else if night.schedule != NightLightSchedule::Off && night.manual_override == Some(false) {
        "Paused".to_string()
    } else if night.schedule != NightLightSchedule::Off {
        "Auto".to_string()
    } else {
        crate::language::text("Off").to_string()
    };

    let services_wifi = AppState::network(cx).clone();
    let services_bt = AppState::bluetooth(cx).clone();
    let services_mic = AppState::audio(cx).clone();
    let services_night = AppState::night_light(cx).clone();

    let on_toggle_night = on_toggle_section.clone();
    let on_toggle_wifi = on_toggle_section.clone();
    let on_toggle_bt = on_toggle_section.clone();
    let on_toggle_vpn = on_toggle_section.clone();
    let on_expand_vpn = on_toggle_section.clone();

    let mut cards: Vec<AnyElement> = vec![
        if !audio.source_available {
            render_status_module(
                "mic-absent",
                IconName::MicOff,
                crate::language::text("Mic"),
                crate::language::text("No input"),
                false,
                cx,
            )
            .into_any_element()
        } else {
            render_simple_module(
                "mic-toggle",
                if mic_muted {
                    IconName::MicOff
                } else {
                    IconName::Mic
                },
                crate::language::text("Mic"),
                mic_status,
                !mic_muted,
                cx,
                move |_cx| {
                    services_mic.dispatch(AudioCommand::ToggleSourceMute);
                },
            )
            .into_any_element()
        },
        render_status_module(
            "cam-status",
            IconName::Camera,
            crate::language::text("Cam"),
            cam_status,
            cam_active,
            cx,
        )
        .into_any_element(),
        render_expandable_module(
            "night-light-toggle",
            if night.active {
                IconName::Moon
            } else {
                IconName::Sun
            },
            crate::language::text("Night"),
            night_status,
            night.active,
            expanded == ExpandedSection::NightLight,
            cx,
            move |cx| {
                if night.schedule == NightLightSchedule::Off {
                    State::set_night_light_enabled(!night.active, cx);
                } else {
                    services_night.dispatch(NightLightCommand::Toggle);
                }
            },
            move |cx| on_toggle_night(ExpandedSection::NightLight, cx),
        )
        .into_any_element(),
    ];

    if !vpns.is_empty() {
        let services_vpn = services_wifi.clone();
        cards.push(
            render_expandable_module(
                "vpn-toggle",
                IconName::Shield,
                "VPN",
                vpn_status,
                !active_vpns.is_empty(),
                expanded == ExpandedSection::Vpn,
                cx,
                // Off when any is on; otherwise pick one from the list.
                move |cx| {
                    if active_vpns.is_empty() {
                        on_toggle_vpn(ExpandedSection::Vpn, cx);
                    }
                    for vpn in &active_vpns {
                        services_vpn.dispatch(NetworkCommand::DisconnectVpn(vpn.path.clone()));
                    }
                },
                move |cx| on_expand_vpn(ExpandedSection::Vpn, cx),
            )
            .into_any_element(),
        );
    }

    cards.push(
        render_expandable_module(
            "wifi-toggle",
            if wifi_enabled {
                IconName::Wifi
            } else {
                IconName::WifiOff
            },
            "WiFi",
            wifi_status,
            wifi_enabled,
            expanded == ExpandedSection::WiFi,
            cx,
            move |_| services_wifi.dispatch(NetworkCommand::ToggleWifi),
            move |cx| {
                on_toggle_wifi(ExpandedSection::WiFi, cx);
            },
        )
        .into_any_element(),
    );
    cards.push(
        render_expandable_module(
            "bt-toggle",
            if bt_active {
                IconName::Bluetooth
            } else {
                IconName::BluetoothOff
            },
            "Bluetooth",
            bt_status,
            bt_active,
            expanded == ExpandedSection::Bluetooth,
            cx,
            move |_| services_bt.dispatch(BluetoothCommand::Toggle),
            move |cx| {
                on_toggle_bt(ExpandedSection::Bluetooth, cx);
            },
        )
        .into_any_element(),
    );

    if vpnx.available {
        cards.push(
            render_expandable_module(
                "vpnx-toggle",
                IconName::Globe,
                "VPNX",
                vpnx_status,
                vpnx_on,
                expanded == ExpandedSection::Vpnx,
                cx,
                move |_| {
                    services_vpnx.dispatch(if vpnx_on {
                        VpnxCommand::Down
                    } else {
                        VpnxCommand::Up
                    })
                },
                move |cx| on_expand_vpnx(ExpandedSection::Vpnx, cx),
            )
            .into_any_element(),
        );
    }

    let mut rows = Vec::new();
    while !cards.is_empty() {
        let take = cards.len().min(3);
        let chunk: Vec<AnyElement> = cards.drain(..take).collect();
        rows.push(
            div()
                .flex()
                .items_center()
                .gap(Spacing::Medium.pixels())
                .w_full()
                .children(
                    chunk
                        .into_iter()
                        .map(|card| div().flex().flex_1().min_w_0().child(card)),
                )
                .children((take..3).map(|_| div().flex_1())),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(Spacing::Medium.pixels())
        .w_full()
        .children(rows)
}

#[allow(clippy::too_many_arguments)]
fn render_expandable_module(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    status: String,
    active: bool,
    expanded: bool,
    cx: &App,
    on_toggle: impl Fn(&mut App) + 'static,
    on_expand: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    let theme = cx.theme();
    let ink = ToggleInk::new(theme, active);
    // Expanded shows as an accent outline on an off toggle; an on toggle is
    // already accent all over.
    let border = if expanded && !active {
        theme.colors.accent
    } else {
        ink.border
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(52.))
        .flex_1()
        .min_w_0()
        .w(px(0.))
        .rounded(surface_radius())
        .border_1()
        .border_color(border)
        .bg(ink.background)
        .overflow_hidden()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .h_full()
                .flex()
                .items_center()
                .gap(Spacing::XSmall.pixels())
                .pl(Spacing::Medium.pixels())
                .py(Spacing::XSmall.pixels())
                .cursor_pointer()
                .hover(move |s| s.bg(ink.hover))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    on_toggle(cx);
                })
                .child(
                    Icon::new(icon)
                        .size(IconSize::XSmall)
                        .color(Color::Custom(ink.icon)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .flex_1()
                        .gap(Spacing::XXSmall.pixels())
                        .child(
                            div()
                                .truncate()
                                .text_size(TextSize::XSmall.rems())
                                .text_color(ink.text)
                                .child(label),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(TextSize::XSmall.rems())
                                .text_color(ink.muted)
                                .child(status),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .w(px(34.))
                .h_full()
                .border_l_1()
                .border_color(ink.border)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(!expanded, |el| el.hover(move |s| s.bg(ink.hover)))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    on_expand(cx);
                })
                .child(
                    Icon::new(if expanded {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .size(IconSize::XSmall)
                    .color(Color::Custom(ink.muted)),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_simple_module(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    status: &'static str,
    active: bool,
    cx: &App,
    on_click: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    let theme = cx.theme();
    // One selection language: an active toggle is an accent fill with the
    // text on it, like an active workspace.
    let ink = ToggleInk::new(theme, active);

    div()
        .id(id)
        .flex()
        .items_center()
        .gap(Spacing::Medium.pixels())
        .flex_1()
        .min_w_0()
        .w(px(0.))
        .h(px(52.))
        .px(Spacing::Medium.pixels())
        .py(Spacing::XSmall.pixels())
        .rounded(surface_radius())
        .border_1()
        .border_color(ink.border)
        .bg(ink.background)
        .cursor_pointer()
        .hover(move |s| s.bg(ink.hover))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            on_click(cx);
        })
        .child(
            Icon::new(icon)
                .size(IconSize::XSmall)
                .color(Color::Custom(ink.icon)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(Spacing::XXSmall.pixels())
                .child(
                    div()
                        .text_size(TextSize::XSmall.rems())
                        .text_color(ink.text)
                        .child(label),
                )
                .child(
                    div()
                        .text_size(TextSize::XSmall.rems())
                        .text_color(ink.muted)
                        .child(status),
                ),
        )
}

/// Colours of a toggle card in one of its two states: accent-filled when
/// on, a plain card when off.
#[derive(Clone, Copy)]
struct ToggleInk {
    background: Hsla,
    hover: Hsla,
    border: Hsla,
    icon: Hsla,
    text: Hsla,
    muted: Hsla,
}

impl ToggleInk {
    fn new(theme: &ui::Theme, active: bool) -> Self {
        let colors = theme.colors();
        if active {
            Self {
                background: colors.primary.opacity(0.88),
                hover: colors.primary.fade(Opacity::Soft),
                border: colors.primary.opacity(0.88),
                icon: colors.on_primary,
                text: colors.on_primary,
                muted: colors.on_primary.fade(Opacity::Soft),
            }
        } else {
            Self {
                background: colors
                    .surface_container
                    .opacity(ui::patterns::surface::PANEL_CARD_OPACITY),
                hover: colors
                    .surface_container_high
                    .opacity(ui::patterns::surface::PANEL_HOVER_OPACITY),
                border: colors.border.opacity(0.6),
                icon: colors.text_muted,
                text: colors.text,
                muted: colors.text_muted,
            }
        }
    }
}

fn render_status_module(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    status: &'static str,
    active: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();

    let bg_secondary = theme
        .colors
        .surface_background
        .opacity(ui::patterns::surface::PANEL_CARD_OPACITY);
    let border_subtle = theme.colors.border.opacity(0.6);
    let text_primary = theme.colors.text;
    let text_muted = theme.colors.text_muted;
    let status_warning = theme.colors.status.warning;

    div()
        .id(id)
        .flex()
        .items_center()
        .gap(Spacing::Medium.pixels())
        .flex_1()
        .min_w_0()
        .w(px(0.))
        .h(px(52.))
        .px(Spacing::Medium.pixels())
        .py(Spacing::XSmall.pixels())
        .rounded(surface_radius())
        .border_1()
        .border_color(border_subtle)
        .bg(bg_secondary)
        .child(
            Icon::new(icon)
                .size(IconSize::XSmall)
                .color(Color::Custom(if active {
                    status_warning
                } else {
                    text_muted
                })),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(TextSize::XSmall.rems())
                        .text_color(text_primary)
                        .child(label),
                )
                .child(
                    div()
                        .text_size(TextSize::XSmall.rems())
                        .text_color(text_muted)
                        .child(status),
                ),
        )
}
