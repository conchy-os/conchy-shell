mod battery;
mod modes;

use crate::config::{ConfigSignals, State};
use crate::launcher::{
    action::{Action, ActionPanel, Outcome},
    content::{Content, Item, List, Section},
    page::{LauncherPage, ModuleDescriptor, ModuleMeta},
};
use crate::state::{AppState, watch};
use crate::{
    battery_limit,
    language::{text, tr},
};
use gpui::Context;
use services::{PowerProfile, UPowerCommand};
use ui::IconName;

pub fn descriptor(config: &PowerConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "power",
            prefix: config.prefix.clone().into(),
            name: "Power",
            icon: IconName::Power,
            description: tr(
                "Power profiles, battery health and charge limit",
                "Профили питания, батарея и лимит заряда",
            ),
            default: false,
            in_help: true,
        },
        |cx| {
            let upower = AppState::upower(cx);
            upower.dispatch(UPowerCommand::Refresh);
            watch(cx, upower.subscribe(), |_, _, cx| cx.notify());
            watch(
                cx,
                ConfigSignals::global(cx).auto_power_profile.signal(),
                |_, _, cx| cx.notify(),
            );
            Power
        },
    )
}
struct Power;
impl LauncherPage for Power {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let service = AppState::upower(cx);
        let data = service.get();
        let current = data.power_profile;
        let mut top = Section::untitled();
        if let Some(bat) = data.battery.as_ref().filter(|b| b.is_laptop_battery()) {
            top = top.item(battery::entry(bat, data.on_battery));
        }
        top = top.item(modes::entry_item());
        let mut list = List::new().section(top);
        if data.power_profiles_available {
            let mut profiles =
                Section::new(tr("Power profile", "Профиль питания")).subtitle(current.label());
            if data.battery.is_some() {
                let enabled = State::auto_power_profile(cx);
                let label = if enabled {
                    tr("Auto · On", "Авто · Вкл")
                } else {
                    tr("Auto · Off", "Авто · Выкл")
                };
                let toggle = if enabled {
                    tr("Disable", "Выключить")
                } else {
                    tr("Enable", "Включить")
                };
                profiles = profiles.item(
                    Item::new("auto-profile", label)
                        .icon(if enabled {
                            IconName::CheckCircle
                        } else {
                            IconName::Refresh
                        })
                        .subtitle(tr(
                            "Battery: Power Saver · AC: Balanced",
                            "Батарея — экономия · Сеть — баланс",
                        ))
                        .actions(ActionPanel::new().action(Action::new(toggle, move |_, cx| {
                            State::set_auto_power_profile(!enabled, cx);
                            Outcome::Stay
                        }))),
                );
            }
            list = list.section(
                profiles.items(
                    [
                        PowerProfile::PowerSaver,
                        PowerProfile::Balanced,
                        PowerProfile::Performance,
                    ]
                    .into_iter()
                    .map(|mode| {
                        let s = service.clone();
                        let mut item = Item::new(mode.label(), mode.label())
                            .icon(crate::icons::power_profile_icon(mode));
                        item = item.subtitle(if mode == current {
                            tr("Active", "Активен")
                        } else {
                            match mode {
                                PowerProfile::PowerSaver => {
                                    tr("Longer battery life", "Дольше от батареи")
                                }
                                PowerProfile::Performance => {
                                    tr("Heavy workloads", "Высокая нагрузка")
                                }
                                _ => tr("Everyday use", "На каждый день"),
                            }
                        });
                        item.actions(ActionPanel::new().action(Action::new(
                            text("Apply"),
                            move |_, _| {
                                s.dispatch(UPowerCommand::SetPowerProfile(mode));
                                Outcome::Stay
                            },
                        )))
                    }),
                ),
            );
        }
        if let Some(limit) = data.charge_limit {
            let action = if limit.enabled {
                tr("Disable limit", "Отключить лимит")
            } else {
                tr("Enable limit", "Включить лимит")
            };
            let service = service.clone();
            list = list.section(
                Section::new(tr("Charge limit", "Лимит заряда")).item(
                    Item::new("upower-limit", action)
                        .icon(IconName::Heart)
                        .actions(ActionPanel::new().action(Action::new(
                            text("Apply"),
                            move |_, _| {
                                service.dispatch(UPowerCommand::SetChargeLimit(!limit.enabled));
                                Outcome::Stay
                            },
                        ))),
                ),
            );
        } else if let Some(battery) = data.battery.as_ref()
            && battery_limit::available()
        {
            let state = battery_limit::state(cx);
            let mut section =
                Section::new(format!("{} · {}%", text("Battery"), battery.percentage))
                    .subtitle(tr("Charge limit", "Лимит заряда"));
            if state.pending {
                section =
                    section.subtitle(tr("Waiting for authorization…", "Ожидание авторизации…"));
            } else if let Some(last) = state.confirmed {
                section =
                    section.subtitle(format!("{} {last}%", tr("Verified limit", "Лимит заряда")));
            }
            for (id, title, subtitle, target) in [
                (
                    "limit-status",
                    tr("Check limit", "Проверить лимит"),
                    tr("Read from firmware", "Из прошивки"),
                    None,
                ),
                (
                    "limit-60",
                    "60%",
                    tr("Mostly plugged in", "Работа от сети"),
                    Some(60),
                ),
                (
                    "limit-80",
                    "80%",
                    tr("Everyday use", "На каждый день"),
                    Some(80),
                ),
                (
                    "limit-100",
                    "100%",
                    tr("Full charge", "Полная зарядка"),
                    Some(100),
                ),
            ] {
                let mut item = Item::new(id, title)
                    .icon(IconName::Heart)
                    .subtitle(subtitle);
                if !state.pending {
                    let label = if target.is_some() {
                        text("Apply")
                    } else {
                        tr("Check", "Проверить")
                    };
                    item = item.actions(ActionPanel::new().action(Action::new(
                        label,
                        move |_, cx| {
                            battery_limit::request(target, cx);
                            Outcome::Close
                        },
                    )));
                }
                section = section.item(item);
            }
            list = list.section(section);
        }
        list.empty(
            crate::launcher::content::EmptyView::new(tr(
                "Power profiles unavailable",
                "Профили питания недоступны",
            ))
            .icon(IconName::Power),
        )
        .into()
    }
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerConfig {
    /// Command prefix that opens the power module.
    pub prefix: String,
}

impl Default for PowerConfig {
    fn default() -> Self {
        Self {
            prefix: ";power".into(),
        }
    }
}
