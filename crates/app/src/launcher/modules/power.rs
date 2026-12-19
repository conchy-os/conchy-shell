use crate::launcher::{
    action::{Action, ActionPanel, Outcome},
    content::{Content, Item, List, Section},
    page::{LauncherPage, ModuleDescriptor, ModuleMeta},
};
use crate::state::{AppState, watch};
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
            description: "Select power profile",
            default: false,
            in_help: true,
        },
        |cx| {
            watch(cx, AppState::upower(cx).subscribe(), |_, _, cx| cx.notify());
            Power
        },
    )
}
struct Power;
impl LauncherPage for Power {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let service = AppState::upower(cx);
        let current = service.get().power_profile;
        if !service.get().power_profiles_available {
            return List::new()
                .empty(
                    crate::launcher::content::EmptyView::new("Power profiles unavailable")
                        .icon(IconName::Power),
                )
                .into();
        }
        List::new()
            .section(
                Section::new("Power profile").items(
                    [
                        PowerProfile::PowerSaver,
                        PowerProfile::Balanced,
                        PowerProfile::Performance,
                    ]
                    .into_iter()
                    .map(|mode| {
                        let s = service.clone();
                        let mut item = Item::new(mode.label(), mode.label()).icon(IconName::Power);
                        if mode == current {
                            item = item.subtitle("Active");
                        }
                        item.actions(ActionPanel::new().action(Action::new(
                            "Apply",
                            move |_, _| {
                                s.dispatch(UPowerCommand::SetPowerProfile(mode));
                                Outcome::Stay
                            },
                        )))
                    }),
                ),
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
