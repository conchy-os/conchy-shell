//! Control Center module for system settings and quick actions.
//!
//! This module provides a panel for controlling system settings like:
//! - WiFi networks and connections
//! - Bluetooth devices
//! - VPN profiles
//! - Volume and brightness
//! - Power profiles and battery status
//!
//! The module is split into submodules for better organization:
//! - `quick_toggles` - Quick toggle buttons for WiFi, Bluetooth, VPN, Mic
//! - `sliders` - Volume and brightness slider controls
//! - `wifi` - WiFi section entity: network list, connect and password flow
//! - `bluetooth` - Bluetooth device list and connections
//! - `vpn` - VPN profile list
//! - `list` - List chrome shared by the WiFi, Bluetooth and VPN sections
//! - `power` - Battery status and power profiles

mod bluetooth;
pub mod config;
mod list;
mod night_light;
mod power;
mod quick_toggles;
mod sliders;
mod tooltip;
mod vpn;
mod vpnx;
mod wifi;

pub use config::{ControlCenterConfig, PowerActionsConfig};

use crate::windows::ShellPanel;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, MouseButton, Task, Window, div, prelude::*, px,
};

use ui::patterns::PanelSurface;
use ui::{ActiveTheme, Color, Icon, IconName, IconSize, Radius, Spacing};

use crate::state::{AppState, watch, watch_task};
use crate::windows::ShellWindows;

pub(crate) use bluetooth::render_bluetooth_section;
pub use quick_toggles::ExpandedSection;
use vpnx::VpnxSection;
pub(crate) use wifi::WifiSection;

pub const CONTROL_CENTER_PANEL_WIDTH: f32 = 432.0;
/// Cap for an expanded section; the window host also clamps to the output.
pub const CONTROL_CENTER_PANEL_MAX_HEIGHT: f32 = 900.0;

/// Control Center panel component.
///
/// Provides a unified interface for system settings and quick actions.
pub struct ControlCenter {
    /// Currently expanded section
    expanded: ExpandedSection,
    /// Focus handle for keyboard navigation
    focus_handle: FocusHandle,
    /// Present while the WiFi section is expanded.
    wifi: Option<Entity<WifiSection>>,
    /// Present while the VPNX section is expanded.
    vpnx: Option<Entity<VpnxSection>>,
    /// Signals only the expanded section reads; dropped when it collapses.
    section_watch: Option<Task<()>>,
    /// Low-frequency wave animation for the battery liquid fill; dropped with the panel.
    _liquid_tick: Task<()>,
    /// Current wave phase in `0..TAU` for the battery liquid fill.
    liquid_phase: f32,
    /// Take focus back on the next render, e.g. from a closed WiFi prompt.
    refocus: bool,
}

impl ControlCenter {
    /// Create a new control center panel.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::new_expanded(ExpandedSection::None, cx)
    }

    /// Create a new control center panel with an initial expanded section.
    pub fn new_expanded(initial: ExpandedSection, cx: &mut Context<Self>) -> Self {
        // Each of these feeds a row shown while every section is collapsed.
        watch(cx, AppState::audio(cx).subscribe(), |_, _, cx| cx.notify());
        watch(cx, AppState::bluetooth(cx).subscribe(), |_, _, cx| {
            cx.notify()
        });
        watch(cx, AppState::brightness(cx).subscribe(), |_, _, cx| {
            cx.notify()
        });
        watch(cx, AppState::network(cx).subscribe(), |_, _, cx| {
            cx.notify()
        });
        watch(cx, AppState::night_light(cx).subscribe(), |_, _, cx| {
            cx.notify()
        });
        watch(cx, AppState::privacy(cx).subscribe(), |_, _, cx| {
            cx.notify()
        });
        watch(cx, AppState::upower(cx).subscribe(), |_, _, cx| cx.notify());
        watch(cx, AppState::vpnx(cx).subscribe(), |_, _, cx| cx.notify());

        // Calm ~22 FPS liquid wave while the panel is open; automatically
        // stops when ControlCenter drops (zero CPU when closed).
        let liquid_tick = cx.spawn(async move |this, cx| {
            use std::f32::consts::TAU;
            use std::time::Duration;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(45))
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let upower = AppState::upower(cx).get();
                    if let Some(battery) = upower.battery.as_ref()
                        && battery.percentage > 0
                        && battery.percentage < 100
                    {
                        let step = if battery.is_charging() { 0.11 } else { 0.055 };
                        this.liquid_phase = (this.liquid_phase + step) % TAU;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });

        let mut panel = ControlCenter {
            expanded: ExpandedSection::None,
            focus_handle: cx.focus_handle(),
            wifi: None,
            vpnx: None,
            section_watch: None,
            _liquid_tick: liquid_tick,
            liquid_phase: 0.0,
            refocus: false,
        };
        if initial != ExpandedSection::None {
            panel.toggle_section(initial, cx);
        }
        panel
    }

    /// Toggle a section's expanded state
    fn toggle_section(&mut self, section: ExpandedSection, cx: &mut Context<Self>) {
        self.expanded = if self.expanded == section {
            ExpandedSection::None
        } else {
            section
        };

        // Dropping the section drops its prompt, and any focus it held.
        self.refocus |= self.wifi.is_some() || self.vpnx.is_some();
        self.wifi = (self.expanded == ExpandedSection::WiFi).then(|| {
            let parent_focus = self.focus_handle.clone();
            cx.new(|cx| WifiSection::new(parent_focus, cx))
        });
        self.vpnx = (self.expanded == ExpandedSection::Vpnx).then(|| {
            let parent_focus = self.focus_handle.clone();
            cx.new(|cx| VpnxSection::new(parent_focus, cx))
        });

        // Per-row progress comes from the queue, not the item list.
        self.section_watch = match self.expanded {
            ExpandedSection::Bluetooth => Some(watch_task(
                cx,
                AppState::bluetooth(cx).pending_signal(),
                |_, _, cx| cx.notify(),
            )),
            ExpandedSection::Vpn => Some(watch_task(
                cx,
                AppState::network(cx).pending_signal(),
                |_, _, cx| cx.notify(),
            )),
            _ => None,
        };
        cx.notify();
    }
}

impl Focusable for ControlCenter {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ControlCenter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refocus) {
            self.focus_handle.focus(window, cx);
        }

        let entity = cx.entity();
        let on_toggle_section = {
            let entity = entity.clone();
            move |section: ExpandedSection, cx: &mut App| {
                entity.update(cx, |this, cx| this.toggle_section(section, cx));
            }
        };
        let on_toggle_section_power = {
            let on_toggle_section = on_toggle_section.clone();
            move |cx: &mut App| on_toggle_section(ExpandedSection::Power, cx)
        };

        let theme = cx.theme();
        let expanded = self.expanded;
        let upower = AppState::upower(cx).get();
        let brightness_state = AppState::brightness(cx).get();
        let show_brightness = brightness_state.max != 0;
        let border_subtle = theme.colors.border.opacity(0.6);
        let interactive_default = theme
            .colors
            .element_background
            .opacity(ui::patterns::surface::PANEL_CARD_OPACITY);
        let interactive_hover = theme
            .colors
            .element_hover
            .opacity(ui::patterns::surface::PANEL_HOVER_OPACITY);

        let accent_primary = theme.colors.accent;

        div()
            .id("control-center")
            .track_focus(&self.focus_handle)
            .key_context("ControlCenter")
            .w_full()
            .p(Spacing::Large.pixels())
            .shell_panel(cx)
            .text_color(theme.colors.text)
            .flex()
            .flex_col()
            .gap(Spacing::Large.pixels())
            .child(
                div()
                    .id("control-center-header")
                    .flex()
                    .items_center()
                    .gap(Spacing::Medium.pixels())
                    .child(power::battery_card(&upower, self.liquid_phase, cx))
                    .child(
                        div()
                            .id("power-button")
                            .flex_none()
                            .w(px(36.))
                            .h(px(36.))
                            .rounded(Radius::Full.pixels())
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(if expanded == ExpandedSection::Power {
                                accent_primary
                            } else {
                                border_subtle
                            })
                            .bg(interactive_default)
                            .cursor_pointer()
                            .when(expanded != ExpandedSection::Power, |el| {
                                el.hover(move |s| s.bg(interactive_hover))
                            })
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                on_toggle_section_power(cx);
                            })
                            .child(
                                Icon::new(IconName::Power)
                                    .size(IconSize::Small)
                                    .color(Color::Default),
                            ),
                    ),
            )
            .child(
                div()
                    .id("control-center-volume")
                    .p(Spacing::Medium.pixels())
                    .panel_card(cx)
                    .child(sliders::render_volume_slider(cx)),
            )
            .when(show_brightness, |el| {
                el.child(
                    div()
                        .id("control-center-brightness")
                        .p(Spacing::Medium.pixels())
                        .panel_card(cx)
                        .child(sliders::render_brightness_slider(cx)),
                )
            })
            .child(quick_toggles::render_quick_toggles(
                expanded,
                on_toggle_section,
                cx,
            ))
            .when(expanded != ExpandedSection::None, |el| {
                el.child(
                    div()
                        .id("control-center-dropdown")
                        .w_full()
                        .p(Spacing::Medium.pixels())
                        .panel_card(cx)
                        .flex()
                        .flex_col()
                        .gap(Spacing::Medium.pixels())
                        .when(expanded == ExpandedSection::NightLight, |el| {
                            el.child(night_light::render_night_light_section(cx))
                        })
                        .when(expanded == ExpandedSection::WiFi, |el| {
                            el.when_some(self.wifi.clone(), |el, wifi| el.child(wifi))
                        })
                        .when(expanded == ExpandedSection::Vpn, |el| {
                            el.child(vpn::render_vpn_section(cx))
                        })
                        .when(expanded == ExpandedSection::Vpnx, |el| {
                            el.when_some(self.vpnx.clone(), |el, vpnx| el.child(vpnx))
                        })
                        .when(expanded == ExpandedSection::Bluetooth, |el| {
                            el.child(render_bluetooth_section(cx))
                        })
                        .when(expanded == ExpandedSection::Power, |el| {
                            el.child(power::render_power_section(cx))
                        }),
                )
            })
    }
}

/// Toggle the control center panel on the active output.
pub fn toggle(cx: &mut App) {
    use crate::config::Config;
    use crate::windows::{PanelConfig, PanelSize};
    use gpui::layer_shell::Anchor;
    let config = Config::global(cx);
    let size = PanelSize::FitHeight {
        width: CONTROL_CENTER_PANEL_WIDTH,
        max_height: CONTROL_CENTER_PANEL_MAX_HEIGHT,
    };
    let anchor = match config.bar.position {
        crate::config::BarPosition::Bottom => Anchor::BOTTOM | Anchor::RIGHT,
        _ => Anchor::TOP | Anchor::RIGHT,
    };
    let panel_config = PanelConfig {
        size,
        anchor,
        margin: (8.0, 8.0, 8.0, 8.0),
        namespace: "control-center".to_string(),
    };
    ShellWindows::toggle_panel_on_display(cx, "control-center", panel_config, None, move |cx| {
        ControlCenter::new(cx)
    });
}
