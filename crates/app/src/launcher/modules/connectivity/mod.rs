//! Direct launcher access to the Control Center's connectivity sections.

pub mod config;

use gpui::{Context, Entity, FocusHandle, IntoElement, Render, Window, div, prelude::*};
use services::{BluetoothCommand, BluetoothState, NetworkCommand};
use ui::{Color, Disableable, IconName, Label, LabelCommon, Spacing, Switch};

use self::config::{BluetoothModuleConfig, WifiModuleConfig};
use crate::control_center::{WifiSection, render_bluetooth_section};
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{Content, Custom};
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};
use crate::state::{AppState, watch};

pub fn wifi_descriptor(config: &WifiModuleConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "wifi",
            prefix: config.prefix.clone().into(),
            name: "Wi-Fi",
            icon: IconName::Wifi,
            description: "Connect to wireless networks",
            default: false,
            in_help: true,
        },
        WifiModule::new,
    )
}

pub fn bluetooth_descriptor(config: &BluetoothModuleConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "bluetooth",
            prefix: config.prefix.clone().into(),
            name: "Bluetooth",
            icon: IconName::Bluetooth,
            description: "Pair and connect Bluetooth devices",
            default: false,
            in_help: true,
        },
        BluetoothModule::new,
    )
}

struct WifiModule {
    focus: FocusHandle,
    section: Entity<WifiSection>,
}

impl WifiModule {
    fn new(cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let section = cx.new(|cx| WifiSection::new(focus.clone(), cx));
        watch(cx, AppState::network(cx).subscribe(), |_, _, cx| {
            cx.notify()
        });
        Self { focus, section }
    }
}

impl LauncherPage for WifiModule {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let enabled = AppState::network(cx).get().wifi_enabled;
        let mut actions = ActionPanel::new();
        if enabled {
            actions = actions.action(
                Action::new("Scan networks", |_, cx| {
                    AppState::network(cx).dispatch(NetworkCommand::RequestScan);
                    Outcome::Stay
                })
                .icon(IconName::Refresh),
            );
        }
        let actions = actions.action(
            Action::new(
                if enabled {
                    "Turn Wi-Fi off"
                } else {
                    "Turn Wi-Fi on"
                },
                |_, cx| {
                    AppState::network(cx).dispatch(NetworkCommand::ToggleWifi);
                    Outcome::Stay
                },
            )
            .icon(IconName::Power),
        );
        Custom::new(cx.entity()).actions(actions).into()
    }
}

impl Render for WifiModule {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let service = AppState::network(cx).clone();
        let enabled = service.get().wifi_enabled;
        let power = Switch::new("wifi-power", enabled).on_click(move |_, _, _| {
            service.dispatch(NetworkCommand::ToggleWifi);
        });
        panel()
            .track_focus(&self.focus)
            .child(power_row("Wireless adapter", power))
            .child(self.section.clone())
    }
}

struct BluetoothModule;

impl BluetoothModule {
    fn new(cx: &mut Context<Self>) -> Self {
        let service = AppState::bluetooth(cx).clone();
        watch(cx, service.subscribe(), |_, _, cx| cx.notify());
        watch(cx, service.pending_signal(), |_, _, cx| cx.notify());
        Self
    }
}

impl LauncherPage for BluetoothModule {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let data = AppState::bluetooth(cx).get();
        let enabled = data.state == BluetoothState::Active;
        let discovering = data.discovering;
        let mut actions = ActionPanel::new();
        if enabled {
            actions = actions.action(
                Action::new(
                    if discovering {
                        "Stop scanning"
                    } else {
                        "Scan devices"
                    },
                    move |_, cx| {
                        AppState::bluetooth(cx).dispatch(if discovering {
                            BluetoothCommand::StopDiscovery
                        } else {
                            BluetoothCommand::StartDiscovery
                        });
                        Outcome::Stay
                    },
                )
                .icon(IconName::Refresh),
            );
        }
        if data.state != BluetoothState::Unavailable {
            actions = actions.action(
                Action::new(
                    if enabled {
                        "Turn Bluetooth off"
                    } else {
                        "Turn Bluetooth on"
                    },
                    |_, cx| {
                        AppState::bluetooth(cx).dispatch(BluetoothCommand::Toggle);
                        Outcome::Stay
                    },
                )
                .icon(IconName::Power),
            );
        }
        Custom::new(cx.entity()).actions(actions).into()
    }
}

impl Render for BluetoothModule {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let service = AppState::bluetooth(cx).clone();
        let state = service.get().state;
        let enabled = state == BluetoothState::Active;
        let power = Switch::new("bluetooth-power", enabled)
            .disabled(state == BluetoothState::Unavailable)
            .on_click(move |_, _, _| {
                service.dispatch(BluetoothCommand::Toggle);
            });
        panel()
            .child(power_row("Bluetooth adapter", power))
            .when(enabled, |el| el.child(render_bluetooth_section(cx)))
            .when(!enabled, |el| {
                el.child(
                    Label::new(if state == BluetoothState::Unavailable {
                        "No Bluetooth adapter found"
                    } else {
                        "Bluetooth is off"
                    })
                    .color(Color::Muted),
                )
            })
    }
}

fn panel() -> gpui::Div {
    div()
        .p(Spacing::Large.pixels())
        .w_full()
        .flex()
        .flex_col()
        .gap(Spacing::Large.pixels())
}

fn power_row(title: &'static str, power: Switch) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(Label::new(title))
        .child(power)
}
