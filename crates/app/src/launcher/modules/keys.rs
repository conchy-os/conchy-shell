//! Read-only shortcut reference. Reuses launcher search, blur and navigation.
use gpui::{AnyElement, App, Context, Window, div, prelude::*, px};
use ui::{ActiveTheme, IconName};

use crate::language::tr;
use crate::launcher::content::{EmptyView, Grid, Item, Section};
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};
use crate::shortcuts::{Bind, Prop, Store};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct KeysConfig {
    pub prefix: String,
}

impl Default for KeysConfig {
    fn default() -> Self {
        Self {
            prefix: ";keys".into(),
        }
    }
}

pub fn descriptor(config: &KeysConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "keys",
            prefix: config.prefix.clone().into(),
            name: tr("Keyboard shortcuts", "Горячие клавиши"),
            icon: IconName::Keyboard,
            description: tr("Search shortcuts", "Найти сочетание клавиш"),
            default: false,
            in_help: true,
        },
        |_| Sheet(load()),
    )
}

struct Sheet(anyhow::Result<Vec<Bind>>);

fn load() -> anyhow::Result<Vec<Bind>> {
    let mut binds = Store::standard()?.load()?.binds;
    // The switcher and XKB live outside the regular binds block.
    let (_, doc) = services::wm_config::load()?;
    if let Some(group) = doc.get("recent-windows").and_then(|n| n.children())
        && group.get("off").is_none()
        && let Some(keys) = group.get("binds").and_then(|n| n.children())
    {
        for node in keys.nodes() {
            binds.push(Bind::from_node(node)?);
        }
    }
    let mut input = &doc;
    for name in ["input", "keyboard", "xkb"] {
        let Some(child) = input.get(name).and_then(|n| n.children()) else {
            return Ok(binds);
        };
        input = child;
    }
    if let Some(opts) = input
        .get("options")
        .and_then(|n| n.get(0))
        .and_then(|e| e.value().as_string())
        && opts.split(',').any(|v| v == "grp:win_space_toggle")
    {
        binds.push(Bind::new("Mod+Space", "switch-layout"));
    }
    Ok(binds)
}

fn key(name: &str) -> String {
    match name {
        "Super+Shift+F23"
        | "Super+Shift+XF86TouchpadOff"
        | "Super+Shift+XF86Assistant"
        | "XF86Assistant" => return "Copilot".into(),
        _ => {}
    }
    name.split('+')
        .map(|s| match s {
            "Mod" | "Super" => "Win",
            "Return" => "Enter",
            "Left" => "←",
            "Right" => "→",
            "Down" => "↓",
            "Up" => "↑",
            "Slash" => "/",
            "Minus" => "−",
            "Equal" => "=",
            "BracketLeft" => "[",
            "BracketRight" => "]",
            "Comma" => ",",
            "Period" => ".",
            "grave" => "Ё",
            "WheelScrollUp" => "Wheel ↑",
            "WheelScrollDown" => "Wheel ↓",
            "WheelScrollRight" => "Wheel →",
            "WheelScrollLeft" => "Wheel ←",
            _ => s,
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn label(b: &Bind) -> Option<(usize, String)> {
    let title = match b.prop("hotkey-overlay-title") {
        Some(Prop::Null) => return None,
        Some(Prop::Text(s)) => Some(s.as_str()),
        _ => None,
    };
    let a = b.action.as_str();
    let op = a.split_whitespace().next()?;
    let (group, en, ru) = match op {
        "spawn" | "spawn-sh" => {
            let (en, ru) = match title {
                Some("Open a terminal") => ("Terminal", "Терминал"),
                Some("Open the Launcher: tap Mod") => ("Launcher", "Лаунчер"),
                Some("Open File Manager: conchy-files") => ("Files", "Файлы"),
                Some("Lock the Screen: conchy-lock") => ("Lock screen", "Заблокировать экран"),
                Some("Take a Screenshot: conchy-shot") => ("Screenshot", "Снимок экрана"),
                Some("Firefox · new window") => ("Firefox · new window", "Firefox · новое окно"),
                Some("Open or focus Herdr") => ("Herdr", "Herdr"),
                Some(other) => return Some((0, other.into())),
                None if a.contains("\";project\"") => ("Displays", "Проецирование"),
                None if a.contains("\";cfg\"") => ("Settings", "Настройки"),
                None if b.key == "Super+F4" => ("Microphone", "Микрофон"),
                None if b.key == "Super+F10" => ("Keyboard light", "Подсветка клавиатуры"),
                None if b.key.starts_with("XF86") => return None,
                None => {
                    return Some((
                        0,
                        a.split('"')
                            .nth(1)
                            .unwrap_or(op)
                            .split_whitespace()
                            .next()
                            .unwrap_or(op)
                            .into(),
                    ));
                }
            };
            (0, en, ru)
        }
        "switch-layout" => (0, "Switch language", "Сменить язык"),
        "show-hotkey-overlay" => (0, "Keyboard shortcuts", "Горячие клавиши"),
        "close-window" => (0, "Close window", "Закрыть окно"),
        "toggle-overview" => (1, "Overview", "Обзор столов"),
        "next-window" if a.contains("app-id") => (1, "Next in app", "Следующее в приложении"),
        "previous-window" if a.contains("app-id") => {
            (1, "Previous in app", "Предыдущее в приложении")
        }
        "next-window" => (1, "Next window", "Следующее окно"),
        "previous-window" => (1, "Previous window", "Предыдущее окно"),
        "focus-column-left" => (1, "Column left", "Колонка слева"),
        "focus-column-right" => (1, "Column right", "Колонка справа"),
        "focus-column-first" => (1, "First column", "Первая колонка"),
        "focus-column-last" => (1, "Last column", "Последняя колонка"),
        "focus-window-or-workspace-up" => (1, "Window or desk above", "Окно или стол выше"),
        "focus-window-or-workspace-down" => (1, "Window or desk below", "Окно или стол ниже"),
        "focus-workspace-up" => (1, "Desk above", "Стол выше"),
        "focus-workspace-down" => (1, "Desk below", "Стол ниже"),
        "focus-workspace" | "move-window-to-workspace" => {
            let (g, name) = if op == "focus-workspace" {
                (1, tr("Desk", "Стол"))
            } else {
                (2, tr("Move to desk", "На стол"))
            };
            return Some((g, format!("{name} {}", a.split_whitespace().nth(1)?)));
        }
        "move-window-left" => (2, "Move left", "Сдвинуть влево"),
        "move-window-right" => (2, "Move right", "Сдвинуть вправо"),
        "move-window-up-or-to-workspace-up" => {
            (2, "Move up or to desk above", "Выше или на стол выше")
        }
        "move-window-down-or-to-workspace-down" => {
            (2, "Move down or to desk below", "Ниже или на стол ниже")
        }
        "move-window-to-workspace-up" => (2, "Move to desk above", "На стол выше"),
        "move-window-to-workspace-down" => (2, "Move to desk below", "На стол ниже"),
        "consume-or-expel-window-left" => (2, "Join / split left", "Объединить / отделить слева"),
        "consume-or-expel-window-right" => {
            (2, "Join / split right", "Объединить / отделить справа")
        }
        "consume-window-into-column" => (2, "Take window from right", "Забрать окно справа"),
        "expel-window-from-column" => (2, "Detach bottom window", "Отделить нижнее окно"),
        "maximize-column" => (3, "Full width", "На всю ширину"),
        "fullscreen-window" => (3, "Fullscreen", "Полный экран"),
        "maximize-window-to-edges" => (3, "Maximize", "Развернуть до краёв"),
        "center-column" => (3, "Center column", "Колонка по центру"),
        "center-visible-columns" => (3, "Center visible columns", "Колонки по центру"),
        "switch-preset-column-width" => (3, "Next width", "Следующая ширина"),
        "switch-preset-column-width-back" => (3, "Previous width", "Предыдущая ширина"),
        "expand-column-to-available-width" => (3, "Fill free space", "Занять свободное место"),
        "switch-preset-window-height" => (3, "Next height", "Следующая высота"),
        "reset-window-height" => (3, "Reset height", "Сбросить высоту"),
        "set-column-width" if a.contains("\"-") => (3, "Narrower", "Уже"),
        "set-column-width" => (3, "Wider", "Шире"),
        "set-window-height" if a.contains("\"-") => (3, "Shorter", "Ниже"),
        "set-window-height" => (3, "Taller", "Выше"),
        "toggle-window-floating" => (3, "Floating mode", "Плавающее окно"),
        "switch-focus-between-floating-and-tiling" => (3, "Switch layer", "Сменить слой"),
        "toggle-column-tabbed-display" => (3, "Tabs", "Вкладки"),
        "minimize-window" => (3, "Minimize", "Свернуть"),
        "unminimize-window" => (3, "Restore", "Восстановить"),
        "power-off-monitors" => (4, "Turn displays off", "Погасить экраны"),
        "screenshot-screen" => (4, "Capture screen", "Снимок экрана"),
        "screenshot-window" => (4, "Capture window", "Снимок окна"),
        "toggle-keyboard-shortcuts-inhibit" => (4, "Toggle shortcut capture", "Перехват сочетаний"),
        "quit" => (4, "Log out", "Выйти из сеанса"),
        _ if op.starts_with("focus-monitor-") => (4, "Focus monitor", "Перейти на монитор"),
        _ if op.starts_with("move-window-to-monitor-") => {
            (4, "Move to monitor", "Перенести на монитор")
        }
        _ => return Some((4, title.unwrap_or(op).replace('-', " "))),
    };
    Some((group, tr(en, ru).into()))
}

impl LauncherPage for Sheet {
    fn content(&mut self, _: &str, _: &mut Context<Self>) -> crate::launcher::content::Content {
        let mut grid = Grid::new(2)
            .aspect_ratio(5.2)
            .title(tr("Keyboard shortcuts", "Горячие клавиши"))
            .placeholder(tr(
                "Search by action or key…",
                "Найти действие или клавишу…",
            ));
        let binds = match &self.0 {
            Ok(b) => b,
            Err(e) => {
                return grid
                    .empty(
                        EmptyView::new(tr("Cannot read shortcuts", "Ошибка чтения сочетаний"))
                            .description(e.to_string()),
                    )
                    .into();
            }
        };
        let mut groups: [Vec<Item>; 5] = Default::default();
        for b in binds {
            let Some((group, name)) = label(b) else {
                continue;
            };
            let keys = key(&b.key);
            if groups[group].iter().any(|i| i.id.as_ref() == keys) {
                continue;
            }
            groups[group].push(Item::new(keys.clone(), name).keywords(format!(
                "{} {} {}",
                keys,
                b.key,
                b.action.split_whitespace().next().unwrap_or("")
            )));
        }
        for (items, title) in groups.into_iter().zip([
            tr("Quick access", "Быстрый доступ"),
            tr("Navigation", "Навигация"),
            tr("Move windows", "Перемещение окон"),
            tr("Layout", "Размеры и режимы"),
            tr("Monitors and system", "Мониторы и система"),
        ]) {
            if !items.is_empty() {
                grid = grid.section(Section::new(title).items(items));
            }
        }
        grid.into()
    }

    fn render_item(&self, item: &Item, selected: bool, _: &Window, cx: &App) -> Option<AnyElement> {
        let p = &cx.theme().palette;
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(4.))
                .px(px(10.))
                .rounded_md()
                .bg(p.base05.opacity(if selected { 0.14 } else { 0.045 }))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(p.base05)
                        .truncate()
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .children(item.id.split('+').map(|k| {
                            div()
                                .rounded_sm()
                                .px(px(5.))
                                .bg(p.base0d.opacity(0.14))
                                .text_color(p.base0d)
                                .text_size(px(12.))
                                .child(k.to_owned())
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_commands_and_copilot_aliases() {
        let mut b = Bind::new("Mod+A", "spawn-sh \"private\"");
        b.set_prop("hotkey-overlay-title", Some(Prop::Null));
        assert_eq!(label(&b), None);
        assert_eq!(key("Super+Shift+XF86TouchpadOff"), key("XF86Assistant"));
        assert_eq!(key("Mod+Shift+Up"), "Win+Shift+↑");
    }
}
