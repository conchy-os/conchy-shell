//! Session power modes. Commands run off the UI thread, with one request in flight.
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use gpui::{Context, prelude::*};
use serde::Deserialize;
use ui::IconName;

use crate::language::tr;
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{Accessory, Content, EmptyView, Item, List, Section};
use crate::launcher::page::LauncherPage;

pub(super) fn entry() -> Section {
    Section::untitled().item(
        Item::new("session-modes", "Desktop Mode · Agent Mode")
            .icon(IconName::ScreenShare)
            .subtitle(tr(
                "Lid behavior, agent selection and time limit",
                "Поведение крышки, выбор агентов и таймер",
            ))
            .accessory(Accessory::text("").with_icon(IconName::ChevronRight))
            .actions(ActionPanel::new().action(Action::push(tr("Open", "Открыть"), Modes::new))),
    )
}

#[derive(Deserialize)]
struct Status {
    profile: String,
    desktop: bool,
    external: usize,
    ac: bool,
    lid_managed: bool,
    auto: bool,
    allow_lock: bool,
    minutes: u64,
    remaining: u64,
    phase: String,
    selected: Vec<String>,
    agents: Vec<Agent>,
    connected: bool,
}

#[derive(Deserialize)]
struct Agent {
    id: String,
    name: String,
    state: String,
}

fn request(command: &str) -> anyhow::Result<Status> {
    let path = PathBuf::from(std::env::var("XDG_RUNTIME_DIR")?).join("conchy-idle.sock");
    let mut socket = UnixStream::connect(path)?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    writeln!(socket, "{command}")?;
    let mut line = String::new();
    BufReader::new(socket.take(131072)).read_line(&mut line)?;
    let value: serde_json::Value = serde_json::from_str(&line)?;
    if let Some(message) = value["error"].as_str() {
        anyhow::bail!("{message}");
    }
    Ok(serde_json::from_value(value)?)
}

struct Modes {
    state: Option<Status>,
    error: Option<String>,
    busy: bool,
}

impl Modes {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            state: None,
            error: None,
            busy: false,
        };
        page.send("status".into(), cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if this
                    .update(cx, |page, cx| page.send("status".into(), cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        page
    }

    fn send(&mut self, command: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let refresh = command == "status";
        if !refresh {
            self.error = None;
        }
        let job = cx.background_spawn(async move { request(&command) });
        cx.spawn(async move |this, cx| {
            let reply = job.await;
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                match reply {
                    Ok(state) => {
                        if page.state.is_none() {
                            page.error = None;
                        }
                        page.state = Some(state);
                    }
                    Err(error) => {
                        if refresh {
                            page.state = None;
                        }
                        page.error = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn toggle_selection(selected: &[String], id: &str) -> String {
    let mut next = selected.to_vec();
    if selected.iter().any(|entry| entry == id) {
        next.retain(|entry| entry != id);
    } else {
        next.push(id.to_owned());
    }
    if next.is_empty() {
        "agent select all".into()
    } else {
        format!("agent select {}", next.join(" "))
    }
}

impl LauncherPage for Modes {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let mut list = List::new();
        let Some(s) = &self.state else {
            return list
                .empty(EmptyView::new(
                    self.error
                        .clone()
                        .unwrap_or_else(|| tr("Loading…", "Загрузка…").into()),
                ))
                .into();
        };
        let row = |cmd: &str, title: &str, hint: &str, icon: IconName| {
            let command = cmd.to_owned();
            Item::new(cmd.to_owned(), title.to_owned())
                .icon(icon)
                .subtitle(hint.to_owned())
                .actions(ActionPanel::new().action(Action::listener(
                    tr("Apply", "Применить"),
                    cx,
                    move |page, _, cx| {
                        page.send(command.clone(), cx);
                        Outcome::Stay
                    },
                )))
        };
        let mark = |active| {
            if active {
                IconName::CheckCircle
            } else {
                IconName::ScreenShare
            }
        };
        let on = |active| {
            if active {
                tr("On", "Вкл")
            } else {
                tr("Off", "Выкл")
            }
        };
        if let Some(message) = &self.error {
            list = list.section(
                Section::new(tr("Error", "Ошибка")).item(Item::new("mode-error", message.clone())),
            );
        }
        let active = if s.desktop { "Desktop" } else { "Laptop" };
        let power = if s.ac {
            tr("AC", "Сеть")
        } else {
            tr("Battery", "Батарея")
        };
        let detail = if s.lid_managed {
            format!(
                "{active} · {power} · {} {}",
                tr("External displays", "Внешних экранов"),
                s.external
            )
        } else {
            tr("Lid control unavailable", "Управление крышкой недоступно").into()
        };
        list = list.section(
            Section::new(tr("Lid", "Крышка"))
                .subtitle(detail)
                .item(row(
                    "profile auto",
                    tr("Automatic", "Автоматически"),
                    tr(
                        "Desktop on AC with an external display",
                        "Desktop при питании от сети и внешнем экране",
                    ),
                    mark(s.profile == "auto"),
                ))
                .item(row(
                    "profile laptop",
                    "Laptop",
                    tr("Sleep on close", "Сон при закрытии"),
                    mark(s.profile == "laptop"),
                ))
                .item(row(
                    "profile desktop",
                    "Desktop",
                    tr(
                        "Keep working with an external display",
                        "Работать с закрытой крышкой и внешним экраном",
                    ),
                    mark(s.profile == "desktop"),
                )),
        );
        let running = s.remaining > 0;
        let timer = if running {
            format!(
                "{} · {:02}:{:02}:{:02}",
                s.phase,
                s.remaining / 3600,
                s.remaining / 60 % 60,
                s.remaining % 60
            )
        } else {
            format!("{} · {} {}", tr("Off", "Выкл"), s.minutes, tr("min", "мин"))
        };
        let mut agent = Section::new("Agent Mode").subtitle(timer);
        if running {
            agent = agent
                .item(row(
                    "agent stop",
                    tr("Stop Agent Mode", "Выключить Agent Mode"),
                    tr("Keep tasks running", "Задачи продолжат работу"),
                    IconName::Stop,
                ))
                .item(row(
                    "agent extend",
                    tr("Add one hour", "Добавить час"),
                    "",
                    IconName::Timer,
                ));
        } else {
            agent = agent.item(row(
                "agent start",
                tr("Start Agent Mode", "Включить Agent Mode"),
                tr(
                    "Until completion or timeout",
                    "До завершения или по таймеру",
                ),
                IconName::Play,
            ));
        }
        agent = agent
            .item(row(
                if s.auto {
                    "agent auto off"
                } else {
                    "agent auto on"
                },
                tr("Automatic start", "Автозапуск при работе агента"),
                on(s.auto),
                IconName::Refresh,
            ))
            .item(row(
                if s.allow_lock {
                    "agent lock off"
                } else {
                    "agent lock on"
                },
                tr("Allow automatic lock", "Разрешить автоблокировку"),
                on(s.allow_lock),
                IconName::Lock,
            ));
        list = list.section(agent);
        let mut targets = Section::new(tr("Wait for", "Ждать завершения"))
            .subtitle(if s.connected {
                "Herdr"
            } else {
                tr("Herdr unavailable", "Herdr недоступен")
            })
            .item(row(
                "agent select all",
                tr("All agents", "Все агенты"),
                "",
                mark(s.selected.is_empty()),
            ));
        for a in &s.agents {
            let chosen = s.selected.contains(&a.id);
            targets = targets.item(row(
                &toggle_selection(&s.selected, &a.id),
                &format!("{} · {}", a.name, a.id),
                &a.state,
                if chosen {
                    IconName::CheckCircle
                } else {
                    IconName::Terminal
                },
            ));
        }
        list = list.section(targets);
        let mut limits = Section::new(tr("Time limit for next start", "Лимит следующего запуска"));
        for h in [1, 2, 4, 8] {
            let minutes = h * 60;
            limits = limits.item(row(
                &format!("agent limit {minutes}"),
                &format!("{} {}", h, tr("h", "ч")),
                "",
                if s.minutes == minutes {
                    IconName::CheckCircle
                } else {
                    IconName::Clock
                },
            ));
        }
        list.section(limits).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selectable_agents_default_to_all() {
        assert_eq!(toggle_selection(&[], "w1:p2"), "agent select w1:p2");
        assert_eq!(
            toggle_selection(&["w1:p2".into()], "w1:p3"),
            "agent select w1:p2 w1:p3"
        );
        assert_eq!(
            toggle_selection(&["w1:p2".into()], "w1:p2"),
            "agent select all"
        );
    }
}
