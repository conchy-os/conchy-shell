//! XFCE-panel-style bar layout editor: live miniature strip preview, presets,
//! three slots with reorder / move / group / ungroup / spacer sizing controls,
//! and inline widget settings in the dedicated [`LayoutPage`].

use gpui::{
    AnyElement, App, AppContext, Context, Div, FontWeight, SharedString, Window, div, prelude::*,
    px,
};
use ui::{
    ActiveTheme, ButtonCommon, ButtonStyle, Clickable, Color, Disableable, Icon, IconButton,
    IconName, IconSize, Label, LabelCommon, Radius, Spacing, TextSize, Tooltip, h_flex, v_flex,
};

use super::config_page::watch_revision;
use super::form::{add_groups, form_heading, pills};
use super::schema::{ConfigPath, Editable, to_value};
use crate::bar::config::{BarConfig, BarItem, ModulesConfig};
use crate::bar::modules::{
    self as widgets, ActiveWindowConfig, BarWidgetMeta, BatteryConfig, ClockConfig,
    KeyboardLayoutConfig, MprisConfig, SeparatorConfig, SpacerConfig, SysInfoConfig, TrayConfig,
    UpdatesConfig, VpnxConfig, WorkspacesConfig,
};
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{Accessory, Content, Detail, EmptyView, Form, Item, List, Section};
use crate::launcher::page::{LauncherPage, Page};

const SPACER_MIN: f32 = 4.0;
const SPACER_MAX: f32 = 64.0;
const SPACER_STEP: f32 = 4.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Start,
    Center,
    End,
}

impl Slot {
    const ALL: [Slot; 3] = [Slot::Start, Slot::Center, Slot::End];

    fn key(self) -> &'static str {
        match self {
            Slot::Start => "start",
            Slot::Center => "center",
            Slot::End => "end",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Slot::Start => crate::language::text("Start"),
            Slot::Center => crate::language::text("Center"),
            Slot::End => crate::language::text("End"),
        }
    }

    fn heading(self, vertical: bool) -> String {
        let edge = match (self, vertical) {
            (Slot::Start, false) => crate::language::text("Left"),
            (Slot::Start, true) => crate::language::text("Top"),
            (Slot::Center, _) => return crate::language::text("Center").to_string(),
            (Slot::End, false) => crate::language::text("Right"),
            (Slot::End, true) => crate::language::text("Bottom"),
        };
        format!("{} ({edge})", self.label())
    }

    fn items(self, bar: &BarConfig) -> &Vec<BarItem> {
        match self {
            Slot::Start => &bar.start,
            Slot::Center => &bar.center,
            Slot::End => &bar.end,
        }
    }

    fn items_mut(self, bar: &mut BarConfig) -> &mut Vec<BarItem> {
        match self {
            Slot::Start => &mut bar.start,
            Slot::Center => &mut bar.center,
            Slot::End => &mut bar.end,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayoutPreset {
    Default,
    Classic,
    Minimal,
    SingleRow,
}

impl LayoutPreset {
    const ALL: [Self; 4] = [Self::Default, Self::Classic, Self::Minimal, Self::SingleRow];

    fn label(self) -> &'static str {
        match self {
            Self::Default => crate::language::text("Default"),
            Self::Classic => crate::language::text("Classic"),
            Self::Minimal => crate::language::text("Minimal"),
            Self::SingleRow => crate::language::text("Single row"),
        }
    }

    fn slots(self) -> (Vec<BarItem>, Vec<BarItem>, Vec<BarItem>) {
        match self {
            Self::Default => {
                let d = BarConfig::default();
                (d.start, d.center, d.end)
            }
            Self::Classic => (
                vec!["LauncherBtn".into(), "Workspaces".into(), "SysInfo".into()],
                vec!["ActiveWindow".into()],
                vec![
                    "Clock".into(),
                    "Notifications".into(),
                    "Systray".into(),
                    "KeyboardLayout".into(),
                    "Settings".into(),
                ],
            ),
            Self::Minimal => (
                vec!["Workspaces".into(), "Spacer".into(), "ActiveWindow".into()],
                vec!["Clock".into()],
                vec!["Systray".into(), "Settings".into()],
            ),
            Self::SingleRow => (
                vec![
                    "LauncherBtn".into(),
                    "Workspaces".into(),
                    "Spacer".into(),
                    "ActiveWindow".into(),
                    "Expand".into(),
                    "Clock".into(),
                    "Expand".into(),
                    "SysInfo".into(),
                    "Systray".into(),
                    "Settings".into(),
                ],
                Vec::new(),
                Vec::new(),
            ),
        }
    }

    fn apply(self, bar: &mut BarConfig) {
        let (start, center, end) = self.slots();
        bar.start = start;
        bar.center = center;
        bar.end = end;
    }

    fn matches(self, bar: &BarConfig) -> bool {
        let (start, center, end) = self.slots();
        bar.start == start && bar.center == center && bar.end == end
    }
}

fn is_layout_item(name: &str) -> bool {
    widgets::is_spacer_name(name)
        || matches!(
            name,
            "Separator" | "Divider" | "Expand" | "ExpandingSpacer" | "FlexSpacer"
        )
}

fn is_expand_name(name: &str) -> bool {
    matches!(name, "Expand" | "ExpandingSpacer" | "FlexSpacer")
}

fn item_has_expand(item: &BarItem) -> bool {
    item.names().iter().any(|n| is_expand_name(n))
}

fn spacer_size(item: &BarItem, default_size: f32) -> Option<f32> {
    let BarItem::Widget(name) = item else {
        return None;
    };
    if widgets::is_spacer_name(name) {
        Some(widgets::parse_spacer_size(name).unwrap_or(default_size))
    } else {
        None
    }
}

/// Merge `items[ix]` into `items[ix - 1]` as a `BarItem::Group`.
/// Returns `true` when merged. Skips index 0 or items containing `Expand`.
fn group_with_previous(items: &mut Vec<BarItem>, ix: usize) -> bool {
    if ix == 0 || ix >= items.len() {
        return false;
    }
    if item_has_expand(&items[ix - 1]) || item_has_expand(&items[ix]) {
        return false;
    }
    let current = items.remove(ix);
    let mut merged = items[ix - 1].names().to_vec();
    merged.extend(current.names().iter().cloned());
    items[ix - 1] = BarItem::Group(merged);
    true
}

/// Split a `BarItem::Group` at `ix` into individual `BarItem::Widget` entries.
fn ungroup(items: &mut Vec<BarItem>, ix: usize) -> bool {
    if !matches!(items.get(ix), Some(BarItem::Group(_))) {
        return false;
    }
    if let BarItem::Group(names) = items.remove(ix) {
        for (offset, name) in names.into_iter().enumerate() {
            items.insert(ix + offset, BarItem::Widget(name));
        }
    }
    true
}

/// Adjust a spacer item's pixel size by `delta`, clamped to `4..=64`.
fn adjust_spacer_size(item: &mut BarItem, delta: f32, default_size: f32) -> bool {
    let Some(current) = spacer_size(item, default_size) else {
        return false;
    };
    let next = (current + delta).clamp(SPACER_MIN, SPACER_MAX);
    if (next - current).abs() < 0.01 {
        return false;
    }
    *item = BarItem::Widget(widgets::format_spacer_name(next, default_size));
    true
}

fn widget_label(name: &str, default_spacer: f32) -> String {
    if widgets::is_spacer_name(name) {
        let size = widgets::parse_spacer_size(name).unwrap_or(default_spacer);
        let size_text = if (size.round() - size).abs() < 0.01 {
            format!("{}px", size.round() as i32)
        } else {
            format!("{size}px")
        };
        return format!("{} ({size_text})", crate::language::text("Spacer"));
    }
    widgets::find(name)
        .map(|widget| crate::language::text(widget.meta.label).to_string())
        .unwrap_or_else(|| name.to_string())
}

fn item_label(item: &BarItem, default_spacer: f32) -> String {
    item.names()
        .iter()
        .map(|name| widget_label(name, default_spacer))
        .collect::<Vec<_>>()
        .join(" + ")
}

fn item_icon(item: &BarItem) -> IconName {
    match item {
        BarItem::Widget(name) => widgets::find(name)
            .map(|widget| widget.meta.icon)
            .unwrap_or(IconName::Hash),
        BarItem::Group(_) => IconName::Layers,
    }
}

pub struct LayoutPage {
    path: ConfigPath<BarConfig>,
}

impl LayoutPage {
    pub fn open(path: ConfigPath<BarConfig>, cx: &mut App) -> Page {
        Page::new(cx.new(|cx| {
            watch_revision(cx);
            Self { path }
        }))
    }
}

/// Change one or more slots and record each as its own key.
fn edit_slots(
    path: &ConfigPath<BarConfig>,
    slots: &[Slot],
    change: impl FnOnce(&mut BarConfig),
    cx: &mut App,
) {
    let mut bar = path.read(cx).clone();
    change(&mut bar);
    for slot in slots {
        let value = to_value(slot.items(&bar));
        path.set_raw(path.keys_for(slot.key()), value, bar.clone(), cx);
    }
}

fn apply_preset(path: &ConfigPath<BarConfig>, preset: LayoutPreset, cx: &mut App) {
    edit_slots(path, &Slot::ALL, |bar| preset.apply(bar), cx);
}

/// Compact miniature preview of the live bar layout (`start` / `center` / `end`).
pub(super) fn bar_layout_strip(bar: &BarConfig, cx: &App) -> AnyElement {
    let colors = cx.theme().colors();
    let default_spacer = bar.modules.spacer.size;

    let render_entry = |item: &BarItem| -> AnyElement {
        match item {
            BarItem::Widget(name) if is_expand_name(name) => div()
                .flex_1()
                .min_w(px(14.))
                .h(px(18.))
                .px(px(4.))
                .rounded(Radius::Small.pixels())
                .border_1()
                .border_color(colors.border_variant)
                .flex()
                .items_center()
                .justify_center()
                .child(Label::new("↔").size(TextSize::XSmall).color(Color::Muted))
                .into_any_element(),
            BarItem::Widget(name) if widgets::is_spacer_name(name) => {
                let px_size = widgets::parse_spacer_size(name).unwrap_or(default_spacer);
                div()
                    .h(px(18.))
                    .px(px(4.))
                    .rounded(Radius::Small.pixels())
                    .bg(colors.element_background)
                    .flex()
                    .items_center()
                    .child(
                        Label::new(format!("{}", px_size.round() as i32))
                            .size(TextSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element()
            }
            BarItem::Widget(name) if matches!(name.as_str(), "Separator" | "Divider") => div()
                .w(px(2.))
                .h(px(14.))
                .mx(px(2.))
                .rounded(Radius::Full.pixels())
                .bg(colors.text_muted.opacity(0.5))
                .into_any_element(),
            BarItem::Group(names) => h_flex()
                .flex_none()
                .h(px(20.))
                .px(px(4.))
                .gap(px(3.))
                .items_center()
                .rounded(Radius::Full.pixels())
                .bg(colors.elevated_surface_background)
                .border_1()
                .border_color(colors.accent.opacity(0.45))
                .children(names.iter().map(|name| {
                    let icon = widgets::find(name)
                        .map(|w| w.meta.icon)
                        .unwrap_or(IconName::Hash);
                    Icon::new(icon).size(IconSize::XSmall).color(Color::Default)
                }))
                .into_any_element(),
            BarItem::Widget(name) => {
                let icon = widgets::find(name)
                    .map(|w| w.meta.icon)
                    .unwrap_or(IconName::Hash);
                let short = match widgets::find(name).map(|w| w.meta.name) {
                    Some("ActiveWindow") => Some("Title"),
                    Some("Clock") => Some("12:34"),
                    Some("Workspaces") => Some("1 2 3"),
                    _ => None,
                };
                h_flex()
                    .flex_none()
                    .h(px(20.))
                    .px(px(5.))
                    .gap(px(3.))
                    .items_center()
                    .rounded(Radius::Small.pixels())
                    .bg(colors.elevated_surface_background)
                    .border_1()
                    .border_color(colors.border)
                    .child(Icon::new(icon).size(IconSize::XSmall).color(Color::Default))
                    .when_some(short, |el, text| {
                        el.child(Label::new(text).size(TextSize::XSmall))
                    })
                    .into_any_element()
            }
        }
    };

    let has_center = !bar.center.is_empty();
    let has_start = !bar.start.is_empty();
    let has_end = !bar.end.is_empty();

    let slot_box = |items: &[BarItem], align_center: bool, align_end: bool, grow: bool| {
        h_flex()
            .h_full()
            .items_center()
            .gap(px(3.))
            .min_w(px(0.))
            .overflow_hidden()
            .when(grow, |el| el.flex_1())
            .when(!grow, |el| el.flex_shrink(1.0))
            .when(align_center, |el| el.justify_center())
            .when(align_end, |el| el.justify_end())
            .children(items.iter().map(render_entry))
    };

    let mut strip = h_flex()
        .w_full()
        .h(px(30.))
        .px(Spacing::Small.pixels())
        .gap(Spacing::Small.pixels())
        .items_center()
        .rounded(Radius::Medium.pixels())
        .bg(colors.surface_background)
        .border_1()
        .border_color(colors.border_variant);

    if has_center {
        strip = strip
            .child(slot_box(&bar.start, false, false, true))
            .child(slot_box(&bar.center, true, false, false))
            .child(slot_box(&bar.end, false, true, true));
    } else if has_start && has_end {
        strip = strip
            .justify_between()
            .child(slot_box(&bar.start, false, false, true))
            .child(slot_box(&bar.end, false, true, false));
    } else if has_start {
        strip = strip.child(slot_box(&bar.start, false, false, true));
    } else if has_end {
        strip = strip.child(slot_box(&bar.end, false, true, true));
    }

    strip.into_any_element()
}

/// Interactive XFCE-style bar layout editor shown inline in `;cfg -> Bar`
/// and as the fallback detail view in [`LayoutPage`].
pub fn layout_editor(path: &ConfigPath<BarConfig>, cx: &App) -> AnyElement {
    let bar = path.read(cx).clone();
    let colors = cx.theme().colors();
    let vertical = bar.is_vertical();
    let default_spacer = bar.modules.spacer.size;

    let selected_preset = LayoutPreset::ALL
        .iter()
        .position(|preset| preset.matches(&bar))
        .unwrap_or(LayoutPreset::ALL.len());
    let preset_labels: Vec<SharedString> = LayoutPreset::ALL
        .iter()
        .map(|preset| SharedString::from(preset.label()))
        .collect();
    let preset_path = path.clone();
    let presets_row = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(Spacing::Small.pixels())
        .child(
            Label::new(crate::language::text("Layout"))
                .size(TextSize::XSmall)
                .color(Color::Muted),
        )
        .child(pills(
            "bar-layout-presets".into(),
            preset_labels,
            selected_preset,
            move |ix, cx| {
                if let Some(preset) = LayoutPreset::ALL.get(ix) {
                    apply_preset(&preset_path, *preset, cx);
                }
            },
            cx,
        ));

    let mut column = v_flex()
        .w_full()
        .gap(Spacing::Medium.pixels())
        .child(bar_layout_strip(&bar, cx))
        .child(presets_row);

    let placed_names: Vec<String> = Slot::ALL
        .iter()
        .flat_map(|s| s.items(&bar).iter())
        .flat_map(|item| item.names().iter().cloned())
        .collect();

    for slot in Slot::ALL {
        let items = slot.items(&bar);
        let mut card = v_flex()
            .w_full()
            .p(Spacing::Medium.pixels())
            .gap(Spacing::XSmall.pixels())
            .rounded(Radius::Large.pixels())
            .bg(colors.surface_background)
            .border_1()
            .border_color(colors.border_variant)
            .child(form_heading(&slot.heading(vertical)));

        for (ix, item) in items.iter().enumerate() {
            card = card.child(layout_row(
                path,
                slot,
                ix,
                item,
                items.len(),
                default_spacer,
            ));
        }

        let quick_layout = [
            (
                "Spacer",
                crate::language::text("Spacer"),
                IconName::ChevronsLeftRight,
            ),
            (
                "Separator",
                crate::language::text("Separator"),
                IconName::EllipsisVertical,
            ),
            (
                "Expand",
                crate::language::text("Expand"),
                IconName::ArrowRightLeft,
            ),
        ]
        .into_iter()
        .map(|(name, label, icon)| {
            let path = path.clone();
            div()
                .id(SharedString::from(format!(
                    "add-layout-{}-{name}",
                    slot.key()
                )))
                .flex()
                .items_center()
                .gap(px(4.))
                .px(Spacing::Small.pixels())
                .py(px(3.))
                .rounded(Radius::Small.pixels())
                .bg(colors.element_background)
                .border_1()
                .border_color(colors.border_variant)
                .cursor_pointer()
                .hover(|s| s.bg(colors.element_hover))
                .on_click(move |_, _, cx| {
                    edit_slots(
                        &path,
                        &[slot],
                        |bar| slot.items_mut(bar).push(BarItem::Widget(name.into())),
                        cx,
                    );
                })
                .child(Icon::new(icon).size(IconSize::XSmall).color(Color::Muted))
                .child(Label::new(label).size(TextSize::XSmall))
        });

        let adds = widgets::widgets()
            .filter(|kind| !is_layout_item(kind.name))
            .map(|kind| {
                let path = path.clone();
                let is_placed = placed_names.iter().any(|n| n == kind.name);
                div().opacity(if is_placed { 0.45 } else { 1.0 }).child(
                    IconButton::new(
                        SharedString::from(format!("add-{}-{}", slot.key(), kind.name)),
                        kind.icon,
                    )
                    .icon_size(IconSize::Small)
                    .style(ButtonStyle::Ghost)
                    .tooltip(Tooltip::text(format!(
                        "{} {}",
                        crate::language::text("Add"),
                        crate::language::text(kind.label).to_lowercase()
                    )))
                    .on_click(move |_, _, cx| {
                        edit_slots(
                            &path,
                            &[slot],
                            |bar| slot.items_mut(bar).push(BarItem::Widget(kind.name.into())),
                            cx,
                        );
                    }),
                )
            });

        card = card
            .child(div().w_full().h(px(1.)).bg(colors.border_variant))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(Spacing::XSmall.pixels())
                    .pt(px(2.))
                    .child(
                        Icon::new(IconName::Plus)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .children(quick_layout),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(Spacing::XXSmall.pixels())
                    .children(adds),
            );

        column = column.child(card);
    }

    column.into_any_element()
}

fn layout_row(
    path: &ConfigPath<BarConfig>,
    slot: Slot,
    ix: usize,
    item: &BarItem,
    len: usize,
    default_spacer: f32,
) -> AnyElement {
    let id = format!("{}-{ix}", slot.key());
    let button = |suffix: &str, icon: IconName, tip: String| {
        IconButton::new(SharedString::from(format!("{id}-{suffix}")), icon)
            .icon_size(IconSize::Small)
            .style(ButtonStyle::Ghost)
            .tooltip(Tooltip::text(tip))
    };
    let swap = |path: ConfigPath<BarConfig>, other: usize| {
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| {
            edit_slots(
                &path,
                &[slot],
                |bar| slot.items_mut(bar).swap(ix, other),
                cx,
            );
        }
    };
    let relocate = |path: ConfigPath<BarConfig>, target: Slot| {
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| {
            edit_slots(
                &path,
                &[slot, target],
                |bar| {
                    let item = slot.items_mut(bar).remove(ix);
                    target.items_mut(bar).push(item);
                },
                cx,
            );
        }
    };
    let previous = Slot::ALL
        .iter()
        .position(|s| *s == slot)
        .and_then(|i| i.checked_sub(1).map(|i| Slot::ALL[i]));
    let next = Slot::ALL
        .iter()
        .position(|s| *s == slot)
        .and_then(|i| Slot::ALL.get(i + 1).copied());
    let is_spacer = spacer_size(item, default_spacer).is_some();
    let is_group = matches!(item, BarItem::Group(_));
    let can_group = ix > 0 && !item_has_expand(item);

    let subtitle_tag = match item {
        BarItem::Group(_) => Some("bubble group"),
        BarItem::Widget(name) if is_expand_name(name) => Some("expands"),
        _ => None,
    };

    let mut controls = h_flex().flex_none().gap(Spacing::XXSmall.pixels());

    if let Some(size) = spacer_size(item, default_spacer) {
        let dec_path = path.clone();
        let inc_path = path.clone();
        controls = controls
            .child(
                button(
                    "narrow",
                    IconName::Dash,
                    crate::language::text("Narrower").into(),
                )
                .disabled(size <= SPACER_MIN)
                .on_click(move |_, _, cx| {
                    edit_slots(
                        &dec_path,
                        &[slot],
                        |bar| {
                            let def = bar.modules.spacer.size;
                            if let Some(entry) = slot.items_mut(bar).get_mut(ix) {
                                adjust_spacer_size(entry, -SPACER_STEP, def);
                            }
                        },
                        cx,
                    );
                }),
            )
            .child(
                button(
                    "wide",
                    IconName::Plus,
                    crate::language::text("Wider").into(),
                )
                .disabled(size >= SPACER_MAX)
                .on_click(move |_, _, cx| {
                    edit_slots(
                        &inc_path,
                        &[slot],
                        |bar| {
                            let def = bar.modules.spacer.size;
                            if let Some(entry) = slot.items_mut(bar).get_mut(ix) {
                                adjust_spacer_size(entry, SPACER_STEP, def);
                            }
                        },
                        cx,
                    );
                }),
            );
    }

    controls = controls
        .child(
            button(
                "up",
                IconName::ArrowUp,
                crate::language::text("Move up").into(),
            )
            .disabled(ix == 0)
            .on_click(swap(path.clone(), ix.saturating_sub(1))),
        )
        .child(
            button(
                "down",
                IconName::ArrowDown,
                crate::language::text("Move down").into(),
            )
            .disabled(ix + 1 >= len)
            .on_click(swap(path.clone(), (ix + 1).min(len - 1))),
        )
        .child(
            button(
                "prev",
                IconName::ChevronLeft,
                previous.map_or("First slot".into(), |s| {
                    format!("Move to {}", s.label().to_lowercase())
                }),
            )
            .disabled(previous.is_none())
            .on_click(relocate(path.clone(), previous.unwrap_or(slot))),
        )
        .child(
            button(
                "next",
                IconName::ChevronRight,
                next.map_or("Last slot".into(), |s| {
                    format!("Move to {}", s.label().to_lowercase())
                }),
            )
            .disabled(next.is_none())
            .on_click(relocate(path.clone(), next.unwrap_or(slot))),
        );

    if is_group {
        let path = path.clone();
        controls = controls.child(
            button(
                "ungroup",
                IconName::Scissors,
                crate::language::text("Ungroup").into(),
            )
            .on_click(move |_, _, cx| {
                edit_slots(
                    &path,
                    &[slot],
                    |bar| {
                        ungroup(slot.items_mut(bar), ix);
                    },
                    cx,
                );
            }),
        );
    } else if can_group && !is_spacer {
        let path = path.clone();
        controls = controls.child(
            button(
                "group",
                IconName::Layers,
                crate::language::text("Group with previous").into(),
            )
            .on_click(move |_, _, cx| {
                edit_slots(
                    &path,
                    &[slot],
                    |bar| {
                        group_with_previous(slot.items_mut(bar), ix);
                    },
                    cx,
                );
            }),
        );
    }

    let remove = {
        let path = path.clone();
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| {
            edit_slots(
                &path,
                &[slot],
                |bar| {
                    slot.items_mut(bar).remove(ix);
                },
                cx,
            );
        }
    };
    controls = controls.child(
        button(
            "remove",
            IconName::Trash,
            crate::language::text("Remove").into(),
        )
        .on_click(remove),
    );

    h_flex()
        .w_full()
        .items_center()
        .gap(Spacing::Medium.pixels())
        .child(
            h_flex()
                .flex_1()
                .min_w(px(0.))
                .gap(Spacing::Small.pixels())
                .child(
                    Icon::new(item_icon(item))
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
                .child(
                    Label::new(item_label(item, default_spacer))
                        .size(TextSize::Small)
                        .truncate(),
                )
                .when_some(subtitle_tag, |el, tag| {
                    el.child(Label::new(tag).size(TextSize::XSmall).color(Color::Muted))
                }),
        )
        .child(controls)
        .into_any_element()
}

fn add_inline_widget_settings(
    form: &mut Form,
    bar_path: &ConfigPath<BarConfig>,
    canonical_name: &str,
    cx: &App,
) -> bool {
    let modules_path = bar_path.then(
        "modules",
        |b: &BarConfig| &b.modules,
        |b: &mut BarConfig| &mut b.modules,
    );
    match canonical_name {
        "Clock" => {
            let p = modules_path.then(
                "clock",
                |m: &ModulesConfig| &m.clock,
                |m: &mut ModulesConfig| &mut m.clock,
            );
            add_groups(form, &p, &ClockConfig::groups(), 0, cx);
            true
        }
        "ActiveWindow" => {
            let p = modules_path.then(
                "active_window",
                |m: &ModulesConfig| &m.active_window,
                |m: &mut ModulesConfig| &mut m.active_window,
            );
            add_groups(form, &p, &ActiveWindowConfig::groups(), 0, cx);
            true
        }
        "Spacer" => {
            let p = modules_path.then(
                "spacer",
                |m: &ModulesConfig| &m.spacer,
                |m: &mut ModulesConfig| &mut m.spacer,
            );
            add_groups(form, &p, &SpacerConfig::groups(), 0, cx);
            true
        }
        "Separator" => {
            let p = modules_path.then(
                "separator",
                |m: &ModulesConfig| &m.separator,
                |m: &mut ModulesConfig| &mut m.separator,
            );
            add_groups(form, &p, &SeparatorConfig::groups(), 0, cx);
            true
        }
        "Workspaces" => {
            let p = modules_path.then(
                "workspaces",
                |m: &ModulesConfig| &m.workspaces,
                |m: &mut ModulesConfig| &mut m.workspaces,
            );
            add_groups(form, &p, &WorkspacesConfig::groups(), 0, cx);
            true
        }
        "SysInfo" => {
            let p = modules_path.then(
                "sysinfo",
                |m: &ModulesConfig| &m.sysinfo,
                |m: &mut ModulesConfig| &mut m.sysinfo,
            );
            add_groups(form, &p, &SysInfoConfig::groups(), 0, cx);
            true
        }
        "Battery" => {
            let p = modules_path.then(
                "battery",
                |m: &ModulesConfig| &m.battery,
                |m: &mut ModulesConfig| &mut m.battery,
            );
            add_groups(form, &p, &BatteryConfig::groups(), 0, cx);
            true
        }
        "Mpris" => {
            let p = modules_path.then(
                "mpris",
                |m: &ModulesConfig| &m.mpris,
                |m: &mut ModulesConfig| &mut m.mpris,
            );
            add_groups(form, &p, &MprisConfig::groups(), 0, cx);
            true
        }
        "Systray" => {
            let p = modules_path.then(
                "tray",
                |m: &ModulesConfig| &m.tray,
                |m: &mut ModulesConfig| &mut m.tray,
            );
            add_groups(form, &p, &TrayConfig::groups(), 0, cx);
            true
        }
        "KeyboardLayout" => {
            let p = modules_path.then(
                "keyboard_layout",
                |m: &ModulesConfig| &m.keyboard_layout,
                |m: &mut ModulesConfig| &mut m.keyboard_layout,
            );
            add_groups(form, &p, &KeyboardLayoutConfig::groups(), 0, cx);
            true
        }
        "Updates" => {
            let p = modules_path.then(
                "updates",
                |m: &ModulesConfig| &m.updates,
                |m: &mut ModulesConfig| &mut m.updates,
            );
            add_groups(form, &p, &UpdatesConfig::groups(), 0, cx);
            true
        }
        "Vpnx" => {
            let p = modules_path.then(
                "vpnx",
                |m: &ModulesConfig| &m.vpnx,
                |m: &mut ModulesConfig| &mut m.vpnx,
            );
            add_groups(form, &p, &VpnxConfig::groups(), 0, cx);
            true
        }
        _ => false,
    }
}

fn has_widget_settings(canonical_name: &str) -> bool {
    matches!(
        canonical_name,
        "Clock"
            | "ActiveWindow"
            | "Spacer"
            | "Separator"
            | "Workspaces"
            | "SysInfo"
            | "Battery"
            | "Mpris"
            | "Systray"
            | "KeyboardLayout"
            | "Updates"
            | "Vpnx"
    )
}

fn widget_detail(
    path: &ConfigPath<BarConfig>,
    slot: Slot,
    ix: usize,
    item: &BarItem,
    len: usize,
    default_spacer: f32,
) -> Detail {
    if let BarItem::Widget(name) = item
        && let Some(meta) = widgets::find(name).map(|w| &w.meta)
        && has_widget_settings(meta.name)
    {
        let path = path.clone();
        let item = item.clone();
        let canonical = meta.name;
        let title = item_label(&item, default_spacer);
        return Detail::new().form(move |form, cx| {
            let colors = cx.theme().colors();
            form.row(
                v_flex()
                    .w_full()
                    .pb(Spacing::Medium.pixels())
                    .gap(Spacing::Small.pixels())
                    .child(
                        Label::new(title.clone())
                            .size(TextSize::XLarge)
                            .weight(FontWeight::SEMIBOLD),
                    )
                    .child(layout_row(
                        &path,
                        slot,
                        ix,
                        &item,
                        len,
                        path.read(cx).modules.spacer.size,
                    ))
                    .child(div().w_full().h(px(1.)).bg(colors.border_variant)),
            );
            add_inline_widget_settings(form, &path, canonical, cx);
        });
    }

    let path = path.clone();
    Detail::new().widget(move |cx| layout_editor(&path, cx))
}

impl LayoutPage {
    fn widget_row(
        &self,
        slot: Slot,
        ix: usize,
        item: &BarItem,
        len: usize,
        default_spacer: f32,
    ) -> Item {
        let path = self.path.clone();
        let unknown = item
            .names()
            .iter()
            .any(|name| widgets::find(name).is_none());
        let mut row = Item::new(
            format!("{}:{ix}:{}", slot.key(), item.names().join("+")),
            item_label(item, default_spacer),
        )
        .icon(item_icon(item));
        row = match item {
            BarItem::Group(_) => row.subtitle("bubble group"),
            BarItem::Widget(name) if is_expand_name(name) => row.subtitle("expands"),
            BarItem::Widget(name) => row.subtitle(name.clone()),
        };
        if unknown {
            row = row.accessory(Accessory::tag("unknown").color(Color::Warning));
        }

        let mut panel = ActionPanel::new();
        if spacer_size(item, default_spacer).is_some() {
            let wider_path = path.clone();
            let narrower_path = path.clone();
            panel = panel
                .action(
                    Action::new(crate::language::text("Wider"), move |_, cx| {
                        edit_slots(
                            &wider_path,
                            &[slot],
                            |bar| {
                                let def = bar.modules.spacer.size;
                                if let Some(entry) = slot.items_mut(bar).get_mut(ix) {
                                    adjust_spacer_size(entry, SPACER_STEP, def);
                                }
                            },
                            cx,
                        );
                        Outcome::Stay
                    })
                    .icon(IconName::Plus),
                )
                .action(
                    Action::new(crate::language::text("Narrower"), move |_, cx| {
                        edit_slots(
                            &narrower_path,
                            &[slot],
                            |bar| {
                                let def = bar.modules.spacer.size;
                                if let Some(entry) = slot.items_mut(bar).get_mut(ix) {
                                    adjust_spacer_size(entry, -SPACER_STEP, def);
                                }
                            },
                            cx,
                        );
                        Outcome::Stay
                    })
                    .icon(IconName::Dash),
                );
        }
        if ix > 0 {
            let path = path.clone();
            panel = panel.action(
                Action::new(crate::language::text("Move up"), move |_, cx| {
                    edit_slots(
                        &path,
                        &[slot],
                        |bar| slot.items_mut(bar).swap(ix, ix - 1),
                        cx,
                    );
                    Outcome::Stay
                })
                .icon(IconName::ArrowUp)
                .shortcut("alt-up"),
            );
        }
        if ix + 1 < len {
            let path = path.clone();
            panel = panel.action(
                Action::new(crate::language::text("Move down"), move |_, cx| {
                    edit_slots(
                        &path,
                        &[slot],
                        |bar| slot.items_mut(bar).swap(ix, ix + 1),
                        cx,
                    );
                    Outcome::Stay
                })
                .icon(IconName::ArrowDown)
                .shortcut("alt-down"),
            );
        }
        let moves = Slot::ALL.into_iter().filter(|s| *s != slot).map(|target| {
            let path = path.clone();
            Action::new(
                format!("Move to {}", target.label().to_lowercase()),
                move |_, cx| {
                    edit_slots(
                        &path,
                        &[slot, target],
                        |bar| {
                            let item = slot.items_mut(bar).remove(ix);
                            target.items_mut(bar).push(item);
                        },
                        cx,
                    );
                    Outcome::Stay
                },
            )
        });
        panel = panel.section("Move to", moves);
        if let BarItem::Group(_) = item {
            let path = path.clone();
            panel = panel.action(
                Action::new(crate::language::text("Ungroup"), move |_, cx| {
                    edit_slots(
                        &path,
                        &[slot],
                        |bar| {
                            ungroup(slot.items_mut(bar), ix);
                        },
                        cx,
                    );
                    Outcome::Stay
                })
                .icon(IconName::Scissors),
            );
        } else if ix > 0 && !item_has_expand(item) {
            let path = path.clone();
            panel = panel.action(
                Action::new(
                    crate::language::text("Group with previous"),
                    move |_, cx| {
                        edit_slots(
                            &path,
                            &[slot],
                            |bar| {
                                group_with_previous(slot.items_mut(bar), ix);
                            },
                            cx,
                        );
                        Outcome::Stay
                    },
                )
                .icon(IconName::Layers),
            );
        }
        let reset_path = path.clone();
        panel = panel
            .action(
                Action::new(crate::language::text("Reset layout"), move |_, cx| {
                    apply_preset(&reset_path, LayoutPreset::Default, cx);
                    Outcome::Stay
                })
                .icon(IconName::RotateCcw),
            )
            .action(
                Action::new(crate::language::text("Remove"), move |_, cx| {
                    edit_slots(
                        &path,
                        &[slot],
                        |bar| {
                            slot.items_mut(bar).remove(ix);
                        },
                        cx,
                    );
                    Outcome::Stay
                })
                .icon(IconName::Trash)
                .shortcut("ctrl-x")
                .destructive(),
            );
        row.actions(panel).detail(widget_detail(
            &self.path,
            slot,
            ix,
            item,
            len,
            default_spacer,
        ))
    }

    fn add_row(&self, slot: Slot) -> Item {
        let path = self.path.clone();
        let editor_path = self.path.clone();
        Item::new(
            format!("{}:add", slot.key()),
            crate::language::text("Add widget…"),
        )
        .icon(IconName::Plus)
        .subtitle(format!(
            "Append to the {} slot",
            slot.label().to_lowercase()
        ))
        .actions(
            ActionPanel::new().action(
                Action::new("Choose a widget", move |_, cx| {
                    Outcome::push(cx.new(|cx| AddWidgetPage::new(path.clone(), slot, cx)))
                })
                .icon(IconName::ChevronRight),
            ),
        )
        .detail(Detail::new().widget(move |cx| layout_editor(&editor_path, cx)))
    }
}

/// A page header card with the launcher's card chrome; `body` sets its own
/// colours over the default surface.
fn header_card(body: Div) -> Div {
    div()
        .px(Spacing::Medium.pixels())
        .pt(Spacing::XSmall.pixels())
        .child(
            body.px(Spacing::Large.pixels())
                .py(Spacing::Medium.pixels())
                .rounded(Radius::Large.pixels())
                .border_1(),
        )
}

impl LauncherPage for LayoutPage {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let bar = self.path.read(cx).clone();
        let vertical = bar.is_vertical();
        let default_spacer = bar.modules.spacer.size;
        let sections = Slot::ALL.into_iter().map(|slot| {
            let items = slot.items(&bar);
            let rows = items
                .iter()
                .enumerate()
                .map(|(ix, item)| self.widget_row(slot, ix, item, items.len(), default_spacer))
                .chain([self.add_row(slot)]);
            Section::new(slot.heading(vertical)).items(rows)
        });
        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .click_selects(true)
            .title(crate::language::text("Bar layout"))
            .placeholder("Alt+Up/Down moves, Ctrl+X removes");
        for section in sections {
            list = list.section(section);
        }
        list.into()
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bar = self.path.read(cx).clone();
        let colors = cx.theme().colors();
        let card = header_card(
            v_flex()
                .w_full()
                .gap(Spacing::Small.pixels())
                .bg(colors.surface_background)
                .border_color(colors.border_variant)
                .child(bar_layout_strip(&bar, cx)),
        );
        Some(card.into_any_element())
    }
}

/// Pick a layout item or widget to append to one slot.
pub struct AddWidgetPage {
    path: ConfigPath<BarConfig>,
    slot: Slot,
}

impl AddWidgetPage {
    fn new(path: ConfigPath<BarConfig>, slot: Slot, cx: &mut Context<Self>) -> Self {
        watch_revision(cx);
        Self { path, slot }
    }
}

impl LauncherPage for AddWidgetPage {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let bar = self.path.read(cx);
        let placed: Vec<&BarWidgetMeta> = Slot::ALL
            .iter()
            .flat_map(|slot| slot.items(bar).iter())
            .flat_map(|item| item.names().iter())
            .filter_map(|name| widgets::find(name).map(|widget| &widget.meta))
            .collect();
        let slot = self.slot;

        let make_item = |kind: &'static BarWidgetMeta, show_placed: bool| {
            let path = self.path.clone();
            let mut item = Item::new(kind.name, crate::language::text(kind.label))
                .subtitle(kind.description)
                .icon(kind.icon)
                .keywords(kind.name)
                .actions(ActionPanel::new().action(Action::new(
                    crate::language::text("Add"),
                    move |_, cx| {
                        edit_slots(
                            &path,
                            &[slot],
                            |bar| slot.items_mut(bar).push(BarItem::Widget(kind.name.into())),
                            cx,
                        );
                        Outcome::Pop
                    },
                )));
            if show_placed && placed.contains(&kind) {
                item = item.accessory(Accessory::tag("placed"));
            }
            item
        };

        let layout_items = widgets::widgets()
            .filter(|kind| is_layout_item(kind.name))
            .map(|kind| make_item(kind, false));
        let widget_items = widgets::widgets()
            .filter(|kind| !is_layout_item(kind.name))
            .map(|kind| make_item(kind, true));

        List::new()
            .title(format!("Add to {}", slot.label().to_lowercase()))
            .placeholder("Search widgets…")
            .empty(EmptyView::new("No such widget").icon(IconName::Layout))
            .section(Section::new(crate::language::text("Layout")).items(layout_items))
            .section(Section::new(crate::language::text("Widgets")).items(widget_items))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_and_ungroup_round_trip() {
        let mut items: Vec<BarItem> =
            vec!["Clock".into(), "Notifications".into(), "Systray".into()];
        assert!(!group_with_previous(&mut items, 0));
        assert!(group_with_previous(&mut items, 1));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].names(), ["Clock", "Notifications"]);

        assert!(ungroup(&mut items, 0));
        assert_eq!(
            items,
            vec![
                BarItem::from("Clock"),
                BarItem::from("Notifications"),
                BarItem::from("Systray"),
            ]
        );
    }

    #[test]
    fn group_refuses_expand() {
        let mut items: Vec<BarItem> = vec!["Workspaces".into(), "Expand".into(), "Clock".into()];
        assert!(!group_with_previous(&mut items, 1));
        assert!(!group_with_previous(&mut items, 2));
        assert_eq!(items.len(), 3);
    }

    #[test]
    fn spacer_size_steps_and_clamps() {
        let mut item = BarItem::from("Spacer");
        assert!(adjust_spacer_size(&mut item, 4.0, 8.0));
        assert_eq!(item, BarItem::from("Spacer:12"));
        assert!(adjust_spacer_size(&mut item, -4.0, 8.0));
        assert_eq!(item, BarItem::from("Spacer"));
        assert!(adjust_spacer_size(&mut item, -100.0, 8.0));
        assert_eq!(item, BarItem::from("Spacer:4"));
        assert!(!adjust_spacer_size(&mut item, -4.0, 8.0));
    }

    #[test]
    fn presets_match_and_resolve_all_names() {
        for preset in LayoutPreset::ALL {
            let mut bar = BarConfig::default();
            preset.apply(&mut bar);
            assert!(preset.matches(&bar));
            for item in bar.start.iter().chain(&bar.center).chain(&bar.end) {
                for name in item.names() {
                    assert!(widgets::find(name).is_some(), "{preset:?}: {name}");
                }
            }
        }
        assert!(LayoutPreset::Default.matches(&BarConfig::default()));
    }
}
