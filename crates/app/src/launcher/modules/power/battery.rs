//! Battery health summary row and detailed telemetry page for `;power`.

use std::time::Duration;

use gpui::{App, Context, FontWeight, div, prelude::*};
use services::{BatteryData, BatteryState, UPowerCommand};
use ui::patterns::PanelSurface;
use ui::{
    ActiveTheme, Color, IconName, Label, LabelCommon, ProgressBar, Spacing, TextSize, v_flex,
};

use crate::language::{text, tr};
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{Accessory, Content, Detail, Item, Metadata};
use crate::launcher::page::LauncherPage;
use crate::state::{AppState, watch};

pub(super) fn entry(battery: &BatteryData, on_battery: Option<bool>) -> Item {
    let icon =
        crate::icons::battery_icon(battery.percentage, battery.state == BatteryState::Charging);
    let mut title = format!(
        "{} · {}% · {}",
        text("Battery"),
        battery.percentage,
        status_label(battery, on_battery)
    );
    if let Some(rate) = battery.energy_rate.filter(|&r| r > 0.05) {
        title.push_str(&format!(" · {rate:.1} {}", tr("W", "Вт")));
    }

    let mut item = Item::new("battery-health", title)
        .icon(icon)
        .subtitle(summary_subtitle(battery))
        .keywords(
            "battery health wear cycles capacity voltage temperature energy батарея здоровье износ циклы ёмкость емкость напряжение температура",
        );

    if let Some((health, _)) = battery.health_and_wear_pct() {
        item = item.accessory(
            Accessory::tag(format!("{} {health}%", tr("Health", "Здоровье")))
                .color(health_color(health)),
        );
    }

    item.accessory(Accessory::text("").with_icon(IconName::ChevronRight))
        .actions(
            ActionPanel::new()
                .action(Action::push(
                    tr("Details", "Подробнее"),
                    BatteryDetails::new,
                ))
                .action(Action::new(tr("Refresh", "Обновить"), |_, cx| {
                    AppState::upower(cx).dispatch(UPowerCommand::Refresh);
                    Outcome::Stay
                })),
        )
}

struct BatteryDetails;

impl BatteryDetails {
    fn new(cx: &mut Context<Self>) -> Self {
        let service = AppState::upower(cx);
        service.dispatch(UPowerCommand::Refresh);
        watch(cx, service.subscribe(), |_, _, cx| cx.notify());
        Self
    }
}

impl LauncherPage for BatteryDetails {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let data = AppState::upower(cx).get();
        let Some(battery) = data.battery.as_ref().filter(|b| b.is_laptop_battery()) else {
            return Detail::new()
                .title(text("Battery"))
                .markdown(tr(
                    "No system battery detected on this machine.",
                    "Системная батарея не обнаружена.",
                ))
                .into();
        };

        let mut detail = Detail::new()
            .title(text("Battery"))
            .markdown(format!("# {} · {}%", text("Battery"), battery.percentage))
            .metadata(
                Metadata::label(
                    tr("Status", "Состояние"),
                    status_label(battery, data.on_battery),
                )
                .icon(crate::icons::battery_icon(
                    battery.percentage,
                    battery.state == BatteryState::Charging,
                )),
            );

        if battery.state == BatteryState::Charging {
            if let Some(left) = battery.time_to_full.filter(|d| !d.is_zero()) {
                detail = detail.metadata(
                    Metadata::label(tr("Until full", "До полного заряда"), format_duration(left))
                        .icon(IconName::Clock),
                );
            }
        } else if let Some(left) = battery.time_to_empty.filter(|d| !d.is_zero()) {
            detail = detail.metadata(
                Metadata::label(
                    tr("Time remaining", "Осталось времени"),
                    format_duration(left),
                )
                .icon(IconName::Clock),
            );
        }

        if let Some(rate) = battery.energy_rate.filter(|&r| r > 0.05) {
            detail = detail.metadata(
                Metadata::label(
                    tr("Power draw", "Мощность"),
                    format!("{rate:.1} {}", tr("W", "Вт")),
                )
                .icon(IconName::Zap),
            );
        }

        if let Some(energy) = battery.energy {
            let energy_text = match battery.energy_full {
                Some(full) => format!("{energy:.1} / {full:.1} {}", tr("Wh", "Вт·ч")),
                None => format!("{energy:.1} {}", tr("Wh", "Вт·ч")),
            };
            detail = detail.metadata(Metadata::label(
                tr("Current energy", "Текущий заряд"),
                energy_text,
            ));
        }

        detail = detail.metadata(Metadata::Separator);

        if let Some((health, wear)) = battery.health_and_wear_pct() {
            detail = detail
                .metadata(
                    Metadata::label(tr("Health", "Здоровье"), format!("{health}%"))
                        .icon(IconName::Heart)
                        .color(health_color(health)),
                )
                .metadata(
                    Metadata::label(tr("Wear", "Износ"), format!("{wear}%"))
                        .color(wear_color(wear)),
                );
        } else {
            detail = detail
                .metadata(
                    Metadata::label(tr("Health", "Здоровье"), tr("Unavailable", "Недоступно"))
                        .icon(IconName::Heart)
                        .color(Color::Muted),
                )
                .metadata(
                    Metadata::label(tr("Wear", "Износ"), tr("Unavailable", "Недоступно"))
                        .color(Color::Muted),
                );
        }

        detail = match battery.charge_cycles {
            Some(cycles) => detail.metadata(
                Metadata::label(tr("Cycles", "Циклы"), cycles.to_string()).icon(IconName::Refresh),
            ),
            None => detail.metadata(
                Metadata::label(
                    tr("Cycles", "Циклы"),
                    tr("Not reported by firmware", "Не сообщается прошивкой"),
                )
                .icon(IconName::Refresh)
                .color(Color::Muted),
            ),
        };

        if let (Some(full), Some(design)) = (battery.energy_full, battery.energy_full_design) {
            detail = detail.metadata(Metadata::label(
                tr("Capacity", "Ёмкость"),
                format!("{full:.1} / {design:.1} {}", tr("Wh", "Вт·ч")),
            ));
        }

        let mut hardware = Vec::new();
        if let Some(voltage) = battery.voltage {
            hardware.push(Metadata::label(
                tr("Voltage", "Напряжение"),
                format!("{voltage:.2} {}", tr("V", "В")),
            ));
        }
        if let Some(temp) = battery.temperature {
            let color = if temp >= 55.0 {
                Color::Error
            } else if temp >= 45.0 {
                Color::Warning
            } else {
                Color::Default
            };
            hardware.push(
                Metadata::label(tr("Temperature", "Температура"), format!("{temp:.1} °C"))
                    .icon(IconName::Thermometer)
                    .color(color),
            );
        }
        if let Some(tech) = battery.technology.label() {
            hardware.push(Metadata::label(tr("Technology", "Технология"), tech));
        }
        if let Some(vendor) = &battery.vendor {
            hardware.push(Metadata::label(
                tr("Manufacturer", "Производитель"),
                vendor.clone(),
            ));
        }
        if let Some(model) = &battery.model {
            hardware.push(Metadata::label(tr("Model", "Модель"), model.clone()));
        }
        if let Some(serial) = &battery.serial {
            hardware.push(Metadata::label(
                tr("Serial", "Серийный номер"),
                serial.clone(),
            ));
        }
        if battery.system_battery_count > 1 {
            hardware.push(Metadata::label(
                tr("Batteries", "Батареи"),
                battery.system_battery_count.to_string(),
            ));
        }

        if !hardware.is_empty() {
            detail = detail.metadata(Metadata::Separator);
            for entry in hardware {
                detail = detail.metadata(entry);
            }
        }

        let charge_pct = battery.percentage;
        let health_pct = battery.health_and_wear_pct().map(|(h, _)| h);
        detail =
            detail.widget(move |cx| render_gauges(charge_pct, health_pct, cx).into_any_element());

        let summary = copy_summary(battery, data.on_battery);
        let refresh = Action::new(tr("Refresh", "Обновить"), |_, cx| {
            AppState::upower(cx).dispatch(UPowerCommand::Refresh);
            Outcome::Stay
        });
        detail
            .actions(
                ActionPanel::new()
                    .action(refresh)
                    .action(Action::copy(summary).title(tr("Copy summary", "Копировать сводку"))),
            )
            .into()
    }
}

fn render_gauges(charge_pct: u8, health_pct: Option<u8>, cx: &App) -> impl IntoElement {
    let colors = cx.theme().colors();
    let charge_color = if charge_pct <= 15 {
        colors.status.error
    } else if charge_pct <= 30 {
        colors.status.warning
    } else {
        colors.accent
    };
    let bar_row = |label: &'static str, pct: u8, fg| {
        v_flex()
            .gap(Spacing::XSmall.pixels())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(Label::new(label).size(TextSize::XSmall).color(Color::Muted))
                    .child(
                        Label::new(format!("{pct}%"))
                            .size(TextSize::XSmall)
                            .weight(FontWeight::MEDIUM),
                    ),
            )
            .child(
                ProgressBar::new(pct.min(100) as f32, 100.0)
                    .fg_color(fg)
                    .bg_color(colors.elevated_surface_background),
            )
    };

    v_flex()
        .w_full()
        .p(Spacing::Large.pixels())
        .gap(Spacing::Medium.pixels())
        .panel_card(cx)
        .child(bar_row(tr("Charge", "Заряд"), charge_pct, charge_color))
        .when_some(health_pct, |el, health| {
            let color = health_color(health).hsla(colors);
            el.child(bar_row(tr("Health", "Здоровье"), health, color))
        })
}

fn health_color(health: u8) -> Color {
    if health >= 80 {
        Color::Success
    } else if health >= 60 {
        Color::Warning
    } else {
        Color::Error
    }
}

fn wear_color(wear: u8) -> Color {
    if wear <= 20 {
        Color::Default
    } else if wear <= 40 {
        Color::Warning
    } else {
        Color::Error
    }
}

fn format_duration(duration: Duration) -> String {
    let total_mins = duration.as_secs() / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 {
        format!("{hours}{} {mins}{}", tr("h", "ч"), tr("m", "м"))
    } else {
        format!("{mins}{}", tr("m", "м"))
    }
}

fn status_label(battery: &BatteryData, on_battery: Option<bool>) -> String {
    match battery.state {
        BatteryState::Charging => match battery.time_to_full.filter(|d| !d.is_zero()) {
            Some(left) => format!("{} ({})", text("Charging"), format_duration(left)),
            None => text("Charging").to_string(),
        },
        BatteryState::Discharging => match battery.time_to_empty.filter(|d| !d.is_zero()) {
            Some(left) => format_duration(left),
            None => tr("Discharging", "Разрядка").to_string(),
        },
        BatteryState::FullyCharged => text("Fully charged").to_string(),
        BatteryState::PendingCharge => tr("Not charging", "Не заряжается").to_string(),
        BatteryState::PendingDischarge => tr("Pending discharge", "Ожидание разряда").to_string(),
        BatteryState::Empty => tr("Empty", "Разряжена").to_string(),
        BatteryState::Unknown => {
            if on_battery == Some(false) {
                text("Plugged in").to_string()
            } else {
                tr("On battery", "От батареи").to_string()
            }
        }
    }
}

fn summary_subtitle(battery: &BatteryData) -> String {
    let mut parts = Vec::new();
    if let Some((_, wear)) = battery.health_and_wear_pct() {
        parts.push(format!("{} {wear}%", tr("Wear", "Износ")));
    }
    match battery.charge_cycles {
        Some(cycles) => parts.push(format!("{}: {cycles}", tr("Cycles", "Циклы"))),
        None => parts.push(format!("{}: —", tr("Cycles", "Циклы"))),
    }
    if let (Some(full), Some(design)) = (battery.energy_full, battery.energy_full_design) {
        parts.push(format!("{full:.1} / {design:.1} {}", tr("Wh", "Вт·ч")));
    }
    if let Some(voltage) = battery.voltage {
        parts.push(format!("{voltage:.1} {}", tr("V", "В")));
    }
    parts.join(" · ")
}

fn copy_summary(battery: &BatteryData, on_battery: Option<bool>) -> String {
    let mut lines = vec![format!(
        "Battery: {}% ({})",
        battery.percentage,
        status_label(battery, on_battery)
    )];
    if let Some((health, wear)) = battery.health_and_wear_pct() {
        lines.push(format!("Health: {health}% (Wear: {wear}%)"));
    }
    match battery.charge_cycles {
        Some(cycles) => lines.push(format!("Cycles: {cycles}")),
        None => lines.push("Cycles: Not reported by firmware".to_string()),
    }
    if let (Some(full), Some(design)) = (battery.energy_full, battery.energy_full_design) {
        lines.push(format!("Capacity: {full:.1} / {design:.1} Wh"));
    }
    if let Some(rate) = battery.energy_rate.filter(|&r| r > 0.05) {
        lines.push(format!("Power: {rate:.1} W"));
    }
    if let Some(voltage) = battery.voltage {
        lines.push(format!("Voltage: {voltage:.2} V"));
    }
    if let Some(temp) = battery.temperature {
        lines.push(format!("Temperature: {temp:.1} °C"));
    }
    if let Some(tech) = battery.technology.label() {
        lines.push(format!("Technology: {tech}"));
    }
    if let Some(vendor) = &battery.vendor {
        lines.push(format!("Manufacturer: {vendor}"));
    }
    if let Some(model) = &battery.model {
        lines.push(format!("Model: {model}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_and_wear_colors_match_thresholds() {
        assert_eq!(health_color(95), Color::Success);
        assert_eq!(health_color(80), Color::Success);
        assert_eq!(health_color(79), Color::Warning);
        assert_eq!(health_color(60), Color::Warning);
        assert_eq!(health_color(59), Color::Error);

        assert_eq!(wear_color(0), Color::Default);
        assert_eq!(wear_color(20), Color::Default);
        assert_eq!(wear_color(21), Color::Warning);
        assert_eq!(wear_color(40), Color::Warning);
        assert_eq!(wear_color(41), Color::Error);
    }

    #[test]
    fn formats_durations_compactly() {
        let long = format_duration(Duration::from_secs(3 * 3600 + 40 * 60));
        assert!(long.contains('3') && long.contains("40"));

        let short = format_duration(Duration::from_secs(45 * 60));
        assert!(short.contains("45"));
    }

    #[test]
    fn summary_subtitle_includes_cycles_placeholder_when_unreported() {
        let bat = BatteryData {
            percentage: 78,
            state: BatteryState::PendingCharge,
            energy_full: Some(69.0),
            energy_full_design: Some(68.2),
            voltage: Some(16.84),
            charge_cycles: None,
            system_battery_count: 1,
            ..Default::default()
        };
        let sub = summary_subtitle(&bat);
        assert!(sub.contains("0%"));
        assert!(sub.contains('—'));
        assert!(sub.contains("69.0 / 68.2"));
        assert!(sub.contains("16.8"));

        let copied = copy_summary(&bat, Some(false));
        assert!(copied.contains("Health: 100% (Wear: 0%)"));
        assert!(copied.contains("Cycles: Not reported by firmware"));
    }

    #[test]
    fn summary_subtitle_shows_reported_cycle_count() {
        let bat = BatteryData {
            percentage: 62,
            state: BatteryState::Discharging,
            energy_full: Some(45.0),
            energy_full_design: Some(50.0),
            charge_cycles: Some(215),
            system_battery_count: 1,
            ..Default::default()
        };
        let sub = summary_subtitle(&bat);
        assert!(sub.contains("10%"));
        assert!(sub.contains("215"));
        assert!(!sub.contains('—'));
    }
}
