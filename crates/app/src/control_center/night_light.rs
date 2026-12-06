//! Night Light section for the Control Center.
//!
//! Displays the warm color-temperature slider, preset chips, and local
//! sunrise/sunset schedule status when expanded.

use gpui::{App, MouseButton, div, prelude::*, px};
use services::{
    NIGHT_LIGHT_MIN_TEMPERATURE, NIGHT_LIGHT_NEUTRAL_TEMPERATURE, NightLightCommand,
    NightLightSchedule,
};
use ui::{ActiveTheme, Color, Icon, IconName, IconSize, Radius, Slider, Spacing, TextSize};

use crate::config::State;
use crate::state::AppState;

const PRESETS: [u32; 3] = [2700, 3500, 4500];

/// Render the expanded Night Light panel in the Control Center.
pub fn render_night_light_section(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let night = AppState::night_light(cx).get();
    let target = night
        .target_temperature
        .clamp(NIGHT_LIGHT_MIN_TEMPERATURE, NIGHT_LIGHT_NEUTRAL_TEMPERATURE);

    let service_slider = AppState::night_light(cx).clone();
    let service_dec = AppState::night_light(cx).clone();
    let service_inc = AppState::night_light(cx).clone();

    let text_primary = theme.colors.text;
    let text_muted = theme.colors.text_muted;
    let interactive_default = theme.colors.element_background;
    let interactive_hover = theme.colors.element_hover;
    let border_subtle = theme.colors.border_variant;
    let accent = theme.colors.accent;

    let schedule_line = match night.schedule {
        NightLightSchedule::Off => "Manual toggle only".to_string(),
        NightLightSchedule::Sun => {
            if night.missing_coordinates {
                "Sun schedule needs coordinates in ;cfg".to_string()
            } else if let (Some(sunset), Some(sunrise)) = (&night.sunset, &night.sunrise) {
                format!("Sunset {sunset} · Sunrise {sunrise}")
            } else {
                "Polar sun schedule active".to_string()
            }
        }
        NightLightSchedule::Custom => {
            if let (Some(start), Some(end)) = (&night.sunset, &night.sunrise) {
                format!("Scheduled {start} – {end}")
            } else {
                "Custom schedule active".to_string()
            }
        }
    };

    div()
        .id("night-light-section")
        .w_full()
        .flex()
        .flex_col()
        .gap(Spacing::Medium.pixels())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Spacing::XSmall.pixels())
                        .child(
                            Icon::new(if night.active {
                                IconName::Moon
                            } else {
                                IconName::Sun
                            })
                            .size(IconSize::XSmall)
                            .color(if night.active {
                                Color::Accent
                            } else {
                                Color::Default
                            }),
                        )
                        .child(
                            div()
                                .text_size(TextSize::XSmall.rems())
                                .text_color(text_primary)
                                .child("Warmth temperature"),
                        ),
                )
                .child(
                    div()
                        .text_size(TextSize::XSmall.rems())
                        .text_color(text_muted)
                        .child(format!("{target} K")),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(Spacing::Medium.pixels())
                .w_full()
                .child(
                    div().flex_1().child(
                        Slider::new("night-light-temp-slider", target as f32)
                            .min(NIGHT_LIGHT_MIN_TEMPERATURE as f32)
                            .max(NIGHT_LIGHT_NEUTRAL_TEMPERATURE as f32)
                            .step(100.0)
                            .on_change(move |value, _window, cx| {
                                let k = (value.round() as u32).clamp(
                                    NIGHT_LIGHT_MIN_TEMPERATURE,
                                    NIGHT_LIGHT_NEUTRAL_TEMPERATURE,
                                );
                                State::set_night_light_temperature(k, cx);
                                service_slider.dispatch(NightLightCommand::SetTemperature(k));
                            }),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(2.))
                        .child(render_step_button("night-light-dec", "−", cx, move |cx| {
                            let next = target.saturating_sub(100).max(NIGHT_LIGHT_MIN_TEMPERATURE);
                            State::set_night_light_temperature(next, cx);
                            service_dec.dispatch(NightLightCommand::SetTemperature(next));
                        }))
                        .child(render_step_button("night-light-inc", "+", cx, move |cx| {
                            let next = target
                                .saturating_add(100)
                                .min(NIGHT_LIGHT_NEUTRAL_TEMPERATURE);
                            State::set_night_light_temperature(next, cx);
                            service_inc.dispatch(NightLightCommand::SetTemperature(next));
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(Spacing::XSmall.pixels())
                .children(PRESETS.into_iter().map(|preset| {
                    let selected = target == preset;
                    let service_preset = AppState::night_light(cx).clone();
                    div()
                        .id(("night-light-preset", preset))
                        .flex_1()
                        .py(px(4.))
                        .rounded(Radius::Small.pixels())
                        .border_1()
                        .border_color(if selected { accent } else { border_subtle })
                        .bg(interactive_default)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(interactive_hover))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            State::set_night_light_temperature(preset, cx);
                            service_preset.dispatch(NightLightCommand::SetTemperature(preset));
                        })
                        .child(
                            div()
                                .text_size(TextSize::XSmall.rems())
                                .text_color(if selected { text_primary } else { text_muted })
                                .child(format!("{preset} K")),
                        )
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(TextSize::XSmall.rems())
                        .text_color(text_muted)
                        .child(schedule_line),
                )
                .when(!night.available, |el| {
                    el.child(
                        div()
                            .text_size(TextSize::XSmall.rems())
                            .text_color(theme.colors.status.warning)
                            .child("No gamma"),
                    )
                }),
        )
}

fn render_step_button(
    id: &'static str,
    label: &'static str,
    cx: &App,
    on_click: impl Fn(&mut App) + 'static,
) -> impl IntoElement {
    let theme = cx.theme();
    let interactive_default = theme.colors.element_background;
    let interactive_hover = theme.colors.element_hover;
    let text_muted = theme.colors.text_muted;

    div()
        .id(id)
        .w(px(20.))
        .h(px(20.))
        .rounded(Radius::Small.pixels())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(interactive_default)
        .hover(move |s| s.bg(interactive_hover))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            on_click(cx);
        })
        .child(
            div()
                .text_size(TextSize::XSmall.rems())
                .text_color(text_muted)
                .child(label),
        )
}
