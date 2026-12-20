//! Power section for the Control Center.
//!
//! Displays power actions when expanded.

use crate::config::ActiveConfig;
use gpui::{App, Hsla, MouseButton, div, prelude::*};
use ui::{ActiveTheme, Color, Icon, IconName, IconSize, Radius, Spacing, TextSize};

use super::config::PowerActionsConfig;

/// Render the power section (expanded view with actions)
pub fn render_power_section(cx: &App) -> impl IntoElement {
    div().w_full().flex().flex_col().child(render_power_actions(
        &cx.config().control_center.power_actions,
        cx,
    ))
}

/// Render power action buttons
fn render_power_actions(config: &PowerActionsConfig, cx: &App) -> impl IntoElement {
    div()
        .flex()
        .gap(Spacing::XSmall.pixels())
        .items_center()
        .child(render_action_button(
            "power-action-sleep",
            IconName::Moon,
            crate::language::text("Sleep"),
            &config.sleep,
            cx,
        ))
        .child(render_action_button(
            "power-action-hibernate",
            IconName::HardDrive,
            crate::language::text("Hibernate"),
            &config.hibernate,
            cx,
        ))
        .child(render_action_button(
            "power-action-reboot",
            IconName::Refresh,
            crate::language::text("Reboot"),
            &config.reboot,
            cx,
        ))
        .child(render_action_button(
            "power-action-poweroff",
            IconName::Power,
            crate::language::text("Power off"),
            &config.poweroff,
            cx,
        ))
}

/// Render a power action button
fn render_action_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    command: &str,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();

    let interactive_default = theme.colors.element_background;
    let interactive_hover = theme.colors.element_hover;
    let text_primary = theme.colors.text;
    let text_muted = theme.colors.text_muted;

    let command = command.trim().to_string();
    let enabled = !command.is_empty();
    let fg_color: Hsla = if enabled { text_primary } else { text_muted };

    div()
        .id(id)
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .gap(Spacing::XSmall.pixels())
        .py(Spacing::Medium.pixels())
        .rounded(Radius::Small.pixels())
        .bg(interactive_default)
        .when(enabled, move |el| {
            let command = command.clone();
            el.cursor_pointer()
                .hover(move |s| s.bg(interactive_hover))
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    run_power_command(command.clone());
                })
        })
        .child(
            Icon::new(icon)
                .size(IconSize::XSmall)
                .color(Color::Custom(fg_color)),
        )
        .child(
            div()
                .text_size(TextSize::XSmall.rems())
                .text_color(fg_color)
                .child(label),
        )
}

fn run_power_command(command: String) {
    if command.trim().is_empty() {
        return;
    }

    std::thread::spawn(move || {
        if let Err(err) = std::process::Command::new("sh")
            .args(["-c", &command])
            .spawn()
        {
            tracing::warn!("Failed to run power action '{}': {}", command, err);
        }
    });
}

/// Format time remaining for battery
pub(crate) fn format_time_remaining(battery: &services::BatteryData) -> Option<String> {
    let duration = if battery.is_charging() {
        battery.time_to_full.as_ref()
    } else {
        battery.time_to_empty.as_ref()
    };

    let seconds = duration?.as_secs();
    if seconds == 0 {
        return None;
    }

    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;

    Some(if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m", minutes)
    })
}

/// The wave's length encodes charge. Leave the card's surface neutral,
/// including at 100%, so the accent never resembles a selection.
fn liquid(level: u8, accent: Hsla) -> impl IntoElement {
    use gpui::{PathBuilder, canvas, point, px};
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let fill = f32::from(bounds.size.width) * f32::from(level.min(100)) / 100.;
            if fill <= 0. {
                return;
            }
            let bottom = bounds.origin.y + bounds.size.height;
            let mut wave = PathBuilder::stroke(px(2.5));
            for i in 0..=96 {
                let t = i as f32 / 96.;
                let offset = 5.5 + 2. * (t * std::f32::consts::TAU * 1.65).sin();
                let p = point(bounds.origin.x + px(t * fill), bottom - px(offset));
                if i == 0 {
                    wave.move_to(p)
                } else {
                    wave.line_to(p)
                }
            }
            if let Ok(path) = wave.build() {
                window.paint_path(path, accent);
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

pub(super) fn battery_card(data: &services::UPowerData, cx: &App) -> impl IntoElement {
    use crate::{
        icons,
        language::{text, tr},
        windows::ShellWindows,
    };
    use gpui::px;
    let colors = &cx.theme().colors;
    let accent = colors.accent;
    let hover_border = colors.text_muted;
    let battery = data.battery.as_ref();
    let prefix = cx.config().launcher.modules.power.prefix.clone();
    let status = match battery {
        None => text("No battery").to_owned(),
        Some(b) if b.is_charging() => format_time_remaining(b)
            .map(|time| format!("{} · {time}", text("Charging")))
            .unwrap_or_else(|| text("Charging").to_owned()),
        Some(b) if b.is_full() => text("Fully charged").to_owned(),
        Some(_) if data.on_battery == Some(false) => text("Plugged in").to_owned(),
        Some(b) => format_time_remaining(b).unwrap_or_else(|| text("On Battery").to_owned()),
    };
    let limit = if let Some(limit) = data.charge_limit {
        Some(if limit.enabled {
            limit.end_threshold
        } else {
            Some(100)
        })
    } else if battery.is_some() && crate::battery_limit::available() {
        Some(crate::battery_limit::state(cx).confirmed)
    } else {
        None
    };
    let label = |icon, caption: String| {
        div()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(Icon::new(icon).size(IconSize::XSmall))
            .child(
                div()
                    .text_size(TextSize::XSmall.rems())
                    .truncate()
                    .child(caption),
            )
    };
    div()
        .id("battery-card")
        .flex_1()
        .min_w(px(0.))
        .flex()
        .items_center()
        .cursor_pointer()
        .group("battery-card")
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            ShellWindows::close_panel(cx);
            crate::launcher::toggle(Some(prefix.clone()), cx);
        })
        .child(
            div()
                .relative()
                .flex_1()
                .min_w(px(0.))
                .h(px(72.))
                .rounded(Radius::Large.pixels())
                .overflow_hidden()
                .bg(colors.element_background)
                .border_1()
                .border_color(colors.border_variant)
                .group_hover("battery-card", move |s| s.border_color(hover_border))
                .when_some(battery, |el, b| el.child(liquid(b.percentage, accent)))
                .child(
                    div()
                        .relative()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pb(px(7.))
                        .px(px(14.))
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(21.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .when(battery.is_some_and(|b| b.is_critical()), |el| {
                                            el.text_color(colors.status.error)
                                        })
                                        .child(
                                            battery
                                                .map(|b| format!("{}%", b.percentage))
                                                .unwrap_or_else(|| text("AC").to_owned()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(TextSize::XSmall.rems())
                                        .truncate()
                                        .child(status),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .when_some(limit, |el, end| {
                                    el.child(label(
                                        IconName::Heart,
                                        end.map(|n| format!("{} {n}%", tr("Limit", "Лимит")))
                                            .unwrap_or_else(|| {
                                                tr("Check limit", "Узнать лимит").to_owned()
                                            }),
                                    ))
                                })
                                .when(data.power_profiles_available, |el| {
                                    el.child(label(
                                        icons::power_profile_icon(data.power_profile),
                                        data.power_profile.label().to_owned(),
                                    ))
                                }),
                        ),
                ),
        )
        .when(battery.is_some(), |el| {
            el.child(
                div()
                    .w(px(5.))
                    .h(px(22.))
                    .ml(px(2.))
                    .rounded(px(3.))
                    .bg(colors.border),
            )
        })
}
