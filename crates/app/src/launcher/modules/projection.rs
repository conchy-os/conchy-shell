//! Compact, transient display picker. Each operation targets one physical pair.
use conchy_ipc::{OutputAction, ProjectionMode};
use gpui::{Context, prelude::*};
use services::compositor::niri::{fetch_outputs, send_output_action};
use ui::IconName;

use crate::language::{text, tr};
use crate::launcher::action::{Action, Outcome};
use crate::launcher::content::{Accessory, Content, Item, List, Section};
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};
use crate::state::{AppState, watch};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProjectionConfig {
    pub prefix: String,
}
impl Default for ProjectionConfig {
    fn default() -> Self {
        Self {
            prefix: ";project".into(),
        }
    }
}

pub fn descriptor(config: &ProjectionConfig, settings: String) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "projection",
            prefix: config.prefix.clone().into(),
            name: "Displays",
            icon: IconName::ScreenShare,
            description: "Choose how to use an external display",
            default: false,
            in_help: true,
        },
        move |cx| {
            watch(
                cx,
                AppState::compositor(cx).subscribe(),
                move |this: &mut Picker, state, cx| {
                    let mut names: Vec<_> = state.monitors.iter().map(|m| m.name.clone()).collect();
                    names.sort();
                    if this.seen.as_ref() != Some(&names) {
                        this.seen = Some(names);
                        this.reload(cx);
                    }
                },
            );
            Picker {
                settings: settings.clone(),
                pairs: Vec::new(),
                message: tr("Reading displays…", "Поиск экранов…").into(),
                revision: 0,
                seen: None,
            }
        },
    )
}

struct Pair {
    source: String,
    target: String,
    title: String,
    mode: ProjectionMode,
}

pub(in crate::launcher) fn panel(name: &str) -> bool {
    matches!(name.get(..4), Some("eDP-" | "LVDS" | "DSI-"))
}

fn pairs() -> anyhow::Result<Vec<Pair>> {
    let outputs = fetch_outputs()?;
    let Some(source) = outputs.values().find(|o| panel(&o.name)) else {
        return Ok(Vec::new());
    };
    let mut pairs: Vec<_> = outputs
        .values()
        .filter(|o| !panel(&o.name) && !o.modes.is_empty())
        .map(|o| {
            let mode = if o.current_mode.is_none() {
                ProjectionMode::Internal
            } else if source.current_mode.is_none() {
                ProjectionMode::External
            } else if o.logical.is_none() {
                ProjectionMode::Mirror
            } else {
                ProjectionMode::Extend
            };
            Pair {
                source: source.name.clone(),
                target: o.name.clone(),
                title: format!("{} · {}", o.model, o.name),
                mode,
            }
        })
        .collect();
    pairs.sort_by(|a, b| a.target.cmp(&b.target));
    Ok(pairs)
}

struct Picker {
    settings: String,
    pairs: Vec<Pair>,
    message: String,
    revision: u64,
    seen: Option<Vec<String>>,
}

impl Picker {
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        let revision = self.revision;
        let job = cx.background_spawn(async { pairs() });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                if this.revision != revision {
                    return;
                }
                this.pairs.clear();
                this.message = match result {
                    Ok(pairs) => {
                        this.pairs = pairs;
                        tr("Connect an external display", "Подключите внешний экран").into()
                    }
                    Err(err) => err.to_string(),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl LauncherPage for Picker {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        use ProjectionMode::*;
        let mut list = List::new();
        for pair in &self.pairs {
            let mut section = Section::new(pair.title.clone());
            for (mode, label, icon) in [
                (
                    Internal,
                    tr("Laptop only", "Только ноутбук"),
                    IconName::Layout,
                ),
                (Mirror, tr("Duplicate", "Дублировать"), IconName::Copy),
                (Extend, tr("Extend", "Расширить"), IconName::ScreenShare),
                (
                    External,
                    tr("External display only", "Только внешний экран"),
                    IconName::ArrowRight,
                ),
            ] {
                let source = pair.source.clone();
                let target = pair.target.clone();
                let mut row = Item::new(format!("{target}-{mode:?}"), label)
                    .icon(icon)
                    .action(Action::listener(text("Apply"), cx, move |_, _, cx| {
                        let target = target.clone();
                        let source = source.clone();
                        let job = cx.background_spawn(async move {
                            send_output_action(target, OutputAction::Project { source, mode })
                        });
                        cx.spawn(async move |this, cx| {
                            let result = job.await;
                            this.update(cx, |this, cx| match result {
                                Ok(()) => this.reload(cx),
                                Err(e) => {
                                    this.pairs.clear();
                                    this.message = e.to_string();
                                    cx.notify();
                                }
                            })
                            .ok();
                        })
                        .detach();
                        Outcome::Stay
                    }));
                if pair.mode == mode {
                    row = row.accessory(Accessory::tag(tr("Active", "Активно")));
                }
                section = section.item(row);
            }
            list = list.section(section);
        }
        let section = if self.pairs.is_empty() {
            Section::new(self.message.clone())
        } else {
            Section::untitled()
        };
        let query = format!("{} displays", self.settings);
        list.section(
            section.item(
                Item::new("settings", text("Displays & Monitors"))
                    .icon(IconName::Sliders)
                    .action(Action::new(text("Open"), move |_, _| {
                        Outcome::SetQuery(query.clone())
                    })),
            ),
        )
        .into()
    }
}
