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

    let interactive_default = theme
        .colors
        .element_background
        .opacity(ui::patterns::surface::PANEL_CARD_OPACITY);
    let interactive_hover = theme
        .colors
        .element_hover
        .opacity(ui::patterns::surface::PANEL_HOVER_OPACITY);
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

/// Speed of the back liquid wave relative to the front one.
const BACK_WAVE_SPEED: f32 = 0.85;

/// Where the liquid phase wraps: both waves complete a whole number of turns
/// here (20 front, 17 back), so neither jumps when the phase starts over.
pub const LIQUID_CYCLE: f32 = 20.0 * std::f32::consts::TAU;

/// Horizontal translucent liquid fill with a dual-wave meniscus along the
/// charge level, plus gentle rising bubbles while charging.
fn liquid(level: u8, charging: bool, phase: f32, tint: Hsla) -> impl IntoElement {
    use gpui::{PathBuilder, canvas, point, px};
    use std::f32::consts::TAU;

    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 0. || h <= 0. || level == 0 {
                return;
            }
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let fill = w * f32::from(level.min(100)) / 100.;

            if level >= 100 {
                let mut full = PathBuilder::fill();
                full.move_to(point(px(x0), px(y0)));
                full.line_to(point(px(x0 + w), px(y0)));
                full.line_to(point(px(x0 + w), px(y0 + h)));
                full.line_to(point(px(x0), px(y0 + h)));
                full.close();
                if let Ok(path) = full.build() {
                    window.paint_path(path, tint.opacity(0.28));
                }
                return;
            }

            const STEPS: usize = 24;
            let amp_back = if charging { 4.5 } else { 3.0 };
            let amp_front = if charging { 4.0 } else { 2.5 };

            let wave_fill = |window: &mut gpui::Window,
                             offset: f32,
                             amp: f32,
                             freq: f32,
                             ph: f32,
                             color: Hsla| {
                let mut pb = PathBuilder::fill();
                pb.move_to(point(px(x0), px(y0)));
                for i in 0..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let wx = (fill + offset + amp * (t * TAU * freq + ph).sin()).clamp(0., w);
                    pb.line_to(point(px(x0 + wx), px(y0 + t * h)));
                }
                pb.line_to(point(px(x0), px(y0 + h)));
                pb.close();
                if let Ok(path) = pb.build() {
                    window.paint_path(path, color);
                }
            };

            // Back liquid wave (softer depth layer).
            wave_fill(
                window,
                2.5,
                amp_back,
                1.15,
                -phase * BACK_WAVE_SPEED + 1.4,
                tint.opacity(0.14),
            );
            // Front liquid wave (main body).
            wave_fill(window, 0.0, amp_front, 1.35, phase, tint.opacity(0.24));

            // Crisp luminous meniscus along the front wave crest.
            let mut crest = PathBuilder::stroke(px(1.5));
            for i in 0..=STEPS {
                let t = i as f32 / STEPS as f32;
                let wx = (fill + amp_front * (t * TAU * 1.35 + phase).sin()).clamp(0., w);
                let p = point(px(x0 + wx), px(y0 + t * h));
                if i == 0 {
                    crest.move_to(p);
                } else {
                    crest.line_to(p);
                }
            }
            if let Ok(path) = crest.build() {
                window.paint_path(path, tint.opacity(0.60));
            }

            // Soft drifting bubbles inside the liquid while charging.
            if charging && fill > 24. {
                let progress = phase / TAU;
                for (lane, radius, phase_off) in [
                    (0.24f32, 2.2f32, 0.0f32),
                    (0.56, 1.8, 0.37),
                    (0.80, 2.5, 0.71),
                ] {
                    let u = (progress + phase_off).fract();
                    let bx = x0 + 10. + u * (fill - 18.).max(0.);
                    let by = y0 + h * lane + 3.0 * (u * TAU * 2.0 + phase_off * TAU).sin();
                    let alpha = (u * std::f32::consts::PI).sin() * 0.38;
                    if alpha > 0.02 {
                        let mut dot = PathBuilder::fill();
                        const SEG: usize = 10;
                        for s in 0..SEG {
                            let a = s as f32 / SEG as f32 * TAU;
                            let p = point(px(bx + radius * a.cos()), px(by + radius * a.sin()));
                            if s == 0 {
                                dot.move_to(p);
                            } else {
                                dot.line_to(p);
                            }
                        }
                        dot.close();
                        if let Ok(path) = dot.build() {
                            window.paint_path(path, tint.opacity(alpha));
                        }
                    }
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

pub(super) fn battery_card(
    data: &services::UPowerData,
    liquid_phase: f32,
    cx: &App,
) -> impl IntoElement {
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
                .bg(colors
                    .element_background
                    .opacity(ui::patterns::surface::PANEL_CARD_OPACITY))
                .border_1()
                .border_color(colors.border.opacity(0.6))
                .group_hover("battery-card", move |s| s.border_color(hover_border))
                .when_some(battery, |el, b| {
                    let tint = if b.is_critical() {
                        colors.status.error
                    } else {
                        accent
                    };
                    el.child(liquid(b.percentage, b.is_charging(), liquid_phase, tint))
                })
                .child(
                    div()
                        .relative()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_between()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liquid_waves_do_not_jump_when_the_phase_wraps() {
        for speed in [1.0, BACK_WAVE_SPEED] {
            let turns = LIQUID_CYCLE * speed / std::f32::consts::TAU;
            assert!((turns - turns.round()).abs() < 1e-4, "{speed}: {turns}");
        }
    }
}
