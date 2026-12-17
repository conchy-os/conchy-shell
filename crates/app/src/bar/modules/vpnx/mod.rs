//! Compact bar widget showing VPNx and standalone Zapret2 DPI bypass status.

mod config;
pub use config::VpnxConfig;

use gpui::{AnyElement, App, Context, MouseButton, Pixels, Point, Window, prelude::*};
use services::{VpnxCommand, VpnxData, VpnxState};
use ui::{ButtonCommon, ButtonLike, ButtonStyle, Clickable, IconName};

use super::{BarCtx, BarWidget, BarWidgetDescriptor, BarWidgetMeta, boxed, style};
use crate::config::{ActiveConfig, Config};
use crate::control_center::{
    CONTROL_CENTER_PANEL_MAX_HEIGHT, CONTROL_CENTER_PANEL_WIDTH, ControlCenter, ExpandedSection,
};
use crate::state::{AppState, watch};
use crate::windows::{PanelConfig, PanelSize, ShellWindows, panel_placement_from_event};

const MAX_LABEL_CHARS: usize = 16;

pub const fn descriptor() -> BarWidgetDescriptor {
    BarWidgetDescriptor::new(
        BarWidgetMeta {
            name: "Vpnx",
            aliases: &["VPN", "Vpn"],
            label: "VPNx",
            description: "VPNx connection and Zapret2 DPI bypass status.",
            icon: IconName::Shield,
        },
        |cx| boxed(cx, VpnxWidget::new),
    )
}

pub struct VpnxWidget {
    data: VpnxData,
}

impl VpnxWidget {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let subscriber = AppState::vpnx(cx).clone();
        let initial = subscriber.get();
        watch(cx, subscriber.subscribe(), |this, data, cx| {
            this.data = data;
            cx.notify();
        });
        Self { data: initial }
    }

    fn visible_with(&self, cfg: &VpnxConfig) -> bool {
        if !self.data.available {
            return false;
        }
        cfg.show_when_off
            || self.data.state.is_on()
            || self.data.state == VpnxState::Error
            || matches!(
                self.data.dpi_state.as_str(),
                "running" | "tuning" | "starting" | "error"
            )
    }

    fn toggle_vpn(&self, cx: &mut App) {
        let cmd = if self.data.state.is_on() {
            VpnxCommand::Down
        } else {
            VpnxCommand::Up
        };
        AppState::vpnx(cx).dispatch(cmd);
    }

    fn open_control_center(&self, at: Point<Pixels>, window: &Window, cx: &mut App) {
        let config = Config::global(cx);
        let size = PanelSize::FitHeight {
            width: CONTROL_CENTER_PANEL_WIDTH,
            max_height: CONTROL_CENTER_PANEL_MAX_HEIGHT,
        };
        let (anchor, margin) =
            panel_placement_from_event(config.bar.position, at, window, cx, size.initial());
        let panel_config = PanelConfig {
            size,
            anchor,
            margin,
            namespace: "control-center".to_string(),
        };
        ShellWindows::toggle_panel(cx, window, "control-center", panel_config, move |cx| {
            ControlCenter::new_expanded(ExpandedSection::Vpnx, cx)
        });
    }

    fn render(&self, ctx: &BarCtx, cx: &mut Context<Self>) -> AnyElement {
        let cfg = &cx.config().bar.modules.vpnx;
        let click_toggles = cfg.click_toggles;
        let show_label = cfg.show_label;

        let (color, label) = match self.data.state {
            VpnxState::Up => {
                let text = if !show_label {
                    String::new()
                } else if ctx.vertical {
                    self.data
                        .effective_mode
                        .map(|m| m.label().to_string())
                        .unwrap_or_else(|| "ON".to_string())
                } else {
                    let raw = self
                        .data
                        .current_server()
                        .map(str::to_string)
                        .or_else(|| self.data.effective_mode.map(|m| m.label().to_string()))
                        .unwrap_or_else(|| "VPN".to_string());
                    truncate_chars(&raw, MAX_LABEL_CHARS)
                };
                (ctx.ink.status.success, text)
            }
            VpnxState::Starting | VpnxState::Restarting => (
                ctx.ink.status.warning,
                if show_label {
                    "…".to_string()
                } else {
                    String::new()
                },
            ),
            VpnxState::Error => (
                ctx.ink.status.error,
                if show_label {
                    if ctx.vertical { "!" } else { "Err" }.to_string()
                } else {
                    String::new()
                },
            ),
            VpnxState::Down => {
                let color = match self.data.dpi_state.as_str() {
                    "running" => ctx.ink.status.success,
                    "starting" | "tuning" => ctx.ink.status.warning,
                    "error" => ctx.ink.status.error,
                    _ => ctx.ink.muted,
                };
                (
                    color,
                    dpi_down_label(&self.data.dpi_state, show_label).to_string(),
                )
            }
        };

        ButtonLike::new("vpnx-widget")
            .style(ButtonStyle::Transparent)
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    if click_toggles {
                        this.toggle_vpn(cx);
                    } else {
                        this.open_control_center(event.position(), window, cx);
                    }
                }),
            )
            .child(
                style::stack(ctx)
                    .gap(ctx.metrics.gap)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_vpn(cx);
                        }),
                    )
                    .child(style::icon_in(ctx, IconName::Shield, color))
                    .when(!label.is_empty(), |el| {
                        el.child(style::value(ctx, style::label_in(ctx, label, color)))
                    }),
            )
            .into_any_element()
    }
}

fn dpi_down_label(dpi_state: &str, show_label: bool) -> &'static str {
    if !show_label {
        return "";
    }
    match dpi_state {
        "running" => "DPI",
        "starting" | "tuning" => "DPI…",
        "error" => "DPI!",
        _ => "",
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

impl BarWidget for VpnxWidget {
    fn is_interactive(&self) -> bool {
        true
    }

    fn is_visible(&self, cx: &App) -> bool {
        self.visible_with(&cx.config().bar.modules.vpnx)
    }

    fn render_vertical(
        &mut self,
        ctx: &BarCtx,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render(ctx, cx)
    }

    fn render_horizontal(
        &mut self,
        ctx: &BarCtx,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render(ctx, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_with_shows_dpi_error_when_off_hidden() {
        let cfg = VpnxConfig {
            show_when_off: false,
            ..Default::default()
        };
        let mut widget = VpnxWidget {
            data: VpnxData {
                available: true,
                state: VpnxState::Down,
                dpi_state: "off".into(),
                ..Default::default()
            },
        };
        assert!(!widget.visible_with(&cfg));

        for state in ["running", "tuning", "starting", "error"] {
            widget.data.dpi_state = state.into();
            assert!(
                widget.visible_with(&cfg),
                "expected visible for dpi_state={state}"
            );
        }

        widget.data.available = false;
        assert!(!widget.visible_with(&cfg));
    }

    #[test]
    fn dpi_down_label_respects_show_label() {
        assert_eq!(dpi_down_label("running", true), "DPI");
        assert_eq!(dpi_down_label("starting", true), "DPI…");
        assert_eq!(dpi_down_label("tuning", true), "DPI…");
        assert_eq!(dpi_down_label("error", true), "DPI!");
        assert_eq!(dpi_down_label("off", true), "");

        for state in ["running", "starting", "tuning", "error", "off"] {
            assert_eq!(dpi_down_label(state, false), "");
        }
    }
}
