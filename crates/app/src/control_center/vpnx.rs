//! conchy-vpnx section: status, transport/routing modes, profiles & pool,
//! rules & overlays, Zapret2 DPI bypass, and collapsible proxy groups.
//!
//! An entity, like the WiFi section, because it owns inline editors and
//! per-group expand/collapse state. It lives only while the section is expanded.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent,
    SharedString, Window, div, prelude::*, px,
};
use services::{
    ProxyGroup, SubscriptionInfo, VpnxActiveTarget, VpnxCommand, VpnxData, VpnxMode, VpnxProfile,
    VpnxState, VpnxSubscriber,
};
use ui::{
    ActiveTheme, Color, Icon, IconName, IconSize, InputBuffer, Radius, Spacing, Spinner, TextSize,
    render_input_line,
};

use crate::keybinds::{
    Backspace, Cancel, Confirm, CursorLeft, CursorRight, DeleteWordBack, SelectAll, SelectLeft,
    SelectRight, SelectWordLeft, SelectWordRight, WordLeft, WordRight,
};
use crate::state::{AppState, watch};

use super::list;
use super::tooltip::control_center_tooltip;

/// Latency above this is shown as a warning.
const SLOW_MS: u32 = 300;

const ROUTING_MODES: [(&str, &str, &str); 3] = [
    ("rule", "Rule", "Route traffic according to rules"),
    ("global", "Global", "Send all traffic through the proxy"),
    ("direct", "Direct", "Bypass proxy and connect directly"),
];

pub struct VpnxSection {
    focus_handle: FocusHandle,
    /// Gets focus back when an inline editor closes.
    parent_focus: FocusHandle,
    /// Present while a link/profile/overlay is being typed.
    editing: Option<Editing>,
    /// Applied on the next render, which has the window.
    pending_focus: Option<PendingFocus>,
    /// Profiles, rules, and overlays details are expanded.
    details_open: bool,
    /// Remembered expand/collapse state per proxy group name.
    group_expanded: HashMap<String, bool>,
}

enum PendingFocus {
    Link,
    Parent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditField {
    Primary,
    Secondary,
}

struct Editing {
    target: EditTarget,
    primary: InputBuffer,
    secondary: InputBuffer,
    active_field: EditField,
}

impl Editing {
    fn has_secondary(&self) -> bool {
        matches!(self.target, EditTarget::Profile | EditTarget::Overlay)
    }

    fn active_buffer_mut(&mut self) -> &mut InputBuffer {
        if self.has_secondary() && self.active_field == EditField::Secondary {
            &mut self.secondary
        } else {
            &mut self.primary
        }
    }

    fn allows_spaces(&self) -> bool {
        self.target == EditTarget::Profile && self.active_field == EditField::Primary
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditTarget {
    Subscription,
    Profile,
    Overlay,
}

impl VpnxSection {
    pub fn new(parent_focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        let service = AppState::vpnx(cx).clone();
        // The selected proxy can change from the CLI without a signal.
        if service.get().state == VpnxState::Up {
            service.dispatch(VpnxCommand::RefreshGroups);
        }
        watch(cx, service.subscribe(), |_, _, cx| cx.notify());
        watch(cx, service.pending_signal(), |_, _, cx| cx.notify());
        Self {
            focus_handle: cx.focus_handle(),
            parent_focus,
            editing: None,
            details_open: false,
            pending_focus: None,
            group_expanded: HashMap::new(),
        }
    }

    fn open_editor(&mut self, target: EditTarget, cx: &mut Context<Self>) {
        // Never prefill: URLs and bearer tokens carry secrets.
        self.editing = Some(Editing {
            target,
            primary: InputBuffer::default(),
            secondary: InputBuffer::default(),
            active_field: EditField::Primary,
        });
        self.pending_focus = Some(PendingFocus::Link);
        cx.notify();
    }

    fn close_editor(&mut self, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self.pending_focus = Some(PendingFocus::Parent);
        }
        cx.notify();
    }

    fn set_active_field(&mut self, field: EditField, cx: &mut Context<Self>) {
        if let Some(editing) = &mut self.editing
            && (field == EditField::Primary || editing.has_secondary())
        {
            editing.active_field = field;
            self.pending_focus = Some(PendingFocus::Link);
            cx.notify();
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else {
            return;
        };
        let cmd = match editing.target {
            EditTarget::Subscription => {
                let url = editing.primary.text().trim().to_string();
                if url.is_empty() {
                    return;
                }
                VpnxCommand::SetSubscription(url)
            }
            EditTarget::Profile => {
                let name = editing.primary.text().trim().to_string();
                let url = editing.secondary.text().trim().to_string();
                if name.is_empty() || url.is_empty() {
                    return;
                }
                VpnxCommand::AddProfile {
                    name,
                    url,
                    hwid_mode: "auto".to_string(),
                    in_pool: true,
                    ignore_provider_rules: false,
                }
            }
            EditTarget::Overlay => {
                let url = editing.primary.text().trim().to_string();
                let token = editing.secondary.text().trim().to_string();
                if url.is_empty() {
                    return;
                }
                if token.is_empty() {
                    VpnxCommand::AddOverlay(url)
                } else {
                    VpnxCommand::AddOverlayWithToken(url, token)
                }
            }
        };
        AppState::vpnx(cx).dispatch(cmd);
        self.close_editor(cx);
    }

    fn edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut InputBuffer)) {
        if let Some(editing) = &mut self.editing {
            edit(editing.active_buffer_mut());
            cx.notify();
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.key == "tab" {
            if let Some(editing) = &mut self.editing
                && editing.has_secondary()
            {
                editing.active_field = match editing.active_field {
                    EditField::Primary => EditField::Secondary,
                    EditField::Secondary => EditField::Primary,
                };
                cx.notify();
            }
            return;
        }
        // Links and tokens are pasted, not typed.
        if keystroke.modifiers.control && keystroke.key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                let allow_spaces = self.editing.as_ref().is_some_and(Editing::allows_spaces);
                let text: String = if allow_spaces {
                    text.replace(['\r', '\n'], " ")
                } else {
                    text.split_whitespace().collect()
                };
                self.edit(cx, |buf| buf.insert_str(&text));
            }
            return;
        }
        if keystroke.modifiers.control || keystroke.modifiers.alt {
            return;
        }
        let allow_spaces = self.editing.as_ref().is_some_and(Editing::allows_spaces);
        let ch = keystroke
            .key_char
            .as_ref()
            .and_then(|s| s.chars().next())
            .or_else(|| {
                let mut chars = keystroke.key.chars();
                chars.next().filter(|_| chars.next().is_none())
            });
        if let Some(ch) = ch.filter(|ch| !ch.is_control() && (allow_spaces || !ch.is_whitespace()))
        {
            self.edit(cx, |buf| buf.insert_str(&ch.to_string()));
        }
    }

    fn is_group_expanded(&self, index: usize, group: &ProxyGroup) -> bool {
        self.group_expanded
            .get(&group.name)
            .copied()
            .unwrap_or(index == 0)
    }

    fn toggle_group(&mut self, index: usize, group_name: String, cx: &mut Context<Self>) {
        let current = self
            .group_expanded
            .get(&group_name)
            .copied()
            .unwrap_or(index == 0);
        self.group_expanded.insert(group_name, !current);
        cx.notify();
    }

    /// Title, traffic and expiry, or the link editor (fallback when no profiles exist).
    fn render_subscription(
        &self,
        data: &VpnxData,
        setting: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(editing) = self
            .editing
            .as_ref()
            .filter(|e| e.target == EditTarget::Subscription)
        {
            return self.render_editor(editing, cx);
        }
        let theme = cx.theme();
        let sub = &data.subscription;
        let change = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.open_editor(EditTarget::Subscription, cx)
        });
        let (title, details) = if setting {
            ("Downloading subscription...".to_string(), None)
        } else if !sub.configured {
            (
                "No subscription".to_string(),
                Some("Add a profile or subscription link".to_string()),
            )
        } else {
            (sub.name().to_string(), subscription_details(sub))
        };
        let title_color = if sub.configured || setting {
            theme.colors.text
        } else {
            theme.colors.text_muted
        };
        let text_muted = theme.colors.text_muted;
        let warning = theme.colors.status.warning;

        div()
            .flex()
            .flex_col()
            .gap(Spacing::XSmall.pixels())
            .text_size(TextSize::XSmall.rems())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Spacing::Small.pixels())
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_color(title_color)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .when_some(details, |el, details| {
                                el.child(div().text_color(text_muted).child(details))
                            }),
                    )
                    .when(setting, |el| {
                        el.child(Spinner::new().size(IconSize::XSmall))
                    })
                    .when(!setting, |el| {
                        el.child(
                            text_button(
                                "vpnx-change-link",
                                if sub.configured { "Change" } else { "Add link" },
                                cx,
                            )
                            .on_mouse_down(MouseButton::Left, change),
                        )
                    }),
            )
            .when_some(sub.error.clone().filter(|_| !setting), |el, err| {
                el.child(
                    div()
                        .id("vpnx-subscription-error")
                        .text_color(warning)
                        .child("Last update failed, using the previous profile")
                        .tooltip(control_center_tooltip(err)),
                )
            })
            .into_any_element()
    }

    fn render_editor(&self, editing: &Editing, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (title, p_label, p_placeholder, s_spec) = match editing.target {
            EditTarget::Subscription => (
                "Subscription link (Ctrl+V to paste)",
                None,
                "https://...",
                None,
            ),
            EditTarget::Profile => (
                "Add profile (Tab switches fields)",
                Some("Name"),
                "e.g. Main VPN",
                Some(("Subscription URL", "https://...", false)),
            ),
            EditTarget::Overlay => (
                "Add remote overlay (Tab for optional token)",
                Some("Overlay URL"),
                "https://raw.githubusercontent.com/...",
                Some(("Bearer token (optional, private repos)", "ghp_...", true)),
            ),
        };

        let primary_line = render_input_line(&editing.primary, p_placeholder, cx);
        let secondary_line = s_spec.map(|(_, ph, masked)| {
            if masked {
                render_masked_input(&editing.secondary, ph, cx)
            } else {
                render_input_line(&editing.secondary, ph, cx)
            }
        });

        let can_save = match editing.target {
            EditTarget::Subscription | EditTarget::Overlay => {
                !editing.primary.text().trim().is_empty()
            }
            EditTarget::Profile => {
                !editing.primary.text().trim().is_empty()
                    && !editing.secondary.text().trim().is_empty()
            }
        };

        let hover = theme.colors.element_hover;
        let accent = theme.colors.accent;
        let border = theme.colors.border_variant;
        let text = theme.colors.text;
        let text_muted = theme.colors.text_muted;
        let background = theme.colors.background;
        let primary_active = editing.active_field == EditField::Primary;
        let secondary_active = editing.active_field == EditField::Secondary;

        div()
            .id("vpnx-link")
            .track_focus(&self.focus_handle)
            .key_context("VpnxLink")
            .on_action(
                cx.listener(|this, _: &Backspace, _, cx| this.edit(cx, InputBuffer::backspace)),
            )
            .on_action(cx.listener(|this, _: &DeleteWordBack, _, cx| {
                this.edit(cx, InputBuffer::delete_word_back)
            }))
            .on_action(
                cx.listener(|this, _: &CursorLeft, _, cx| this.edit(cx, |i| i.move_left(false))),
            )
            .on_action(
                cx.listener(|this, _: &CursorRight, _, cx| this.edit(cx, |i| i.move_right(false))),
            )
            .on_action(
                cx.listener(|this, _: &WordLeft, _, cx| this.edit(cx, |i| i.move_word_left(false))),
            )
            .on_action(
                cx.listener(|this, _: &WordRight, _, cx| {
                    this.edit(cx, |i| i.move_word_right(false))
                }),
            )
            .on_action(cx.listener(|this, _: &SelectWordLeft, _, cx| {
                this.edit(cx, |i| i.move_word_left(true))
            }))
            .on_action(cx.listener(|this, _: &SelectWordRight, _, cx| {
                this.edit(cx, |i| i.move_word_right(true))
            }))
            .on_action(
                cx.listener(|this, _: &SelectLeft, _, cx| this.edit(cx, |i| i.move_left(true))),
            )
            .on_action(
                cx.listener(|this, _: &SelectRight, _, cx| this.edit(cx, |i| i.move_right(true))),
            )
            .on_action(
                cx.listener(|this, _: &SelectAll, _, cx| this.edit(cx, InputBuffer::select_all)),
            )
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.close_editor(cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.submit(cx)))
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.on_key_down(event, cx)),
            )
            .flex()
            .flex_col()
            .gap(Spacing::XSmall.pixels())
            .text_size(TextSize::XSmall.rems())
            .child(div().text_color(text_muted).child(title))
            .when_some(p_label, |el, lbl| {
                el.child(div().text_color(text_muted).child(lbl))
            })
            .child(
                div()
                    .id("vpnx-editor-primary")
                    .w_full()
                    .px(Spacing::Medium.pixels())
                    .py(Spacing::Small.pixels())
                    .bg(background)
                    .rounded(Radius::Small.pixels())
                    .border_1()
                    .border_color(if primary_active { accent } else { border })
                    .overflow_hidden()
                    .text_size(TextSize::Small.rems())
                    .text_color(text)
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.set_active_field(EditField::Primary, cx)),
                    )
                    .child(primary_line),
            )
            .when_some(s_spec.zip(secondary_line), |el, ((s_label, _, _), line)| {
                el.child(div().text_color(text_muted).child(s_label)).child(
                    div()
                        .id("vpnx-editor-secondary")
                        .w_full()
                        .px(Spacing::Medium.pixels())
                        .py(Spacing::Small.pixels())
                        .bg(background)
                        .rounded(Radius::Small.pixels())
                        .border_1()
                        .border_color(if secondary_active { accent } else { border })
                        .overflow_hidden()
                        .text_size(TextSize::Small.rems())
                        .text_color(text)
                        .cursor_text()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.set_active_field(EditField::Secondary, cx)
                            }),
                        )
                        .child(line),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Spacing::Small.pixels())
                    .pt(px(2.))
                    .child(
                        div()
                            .id("vpnx-link-cancel")
                            .px(Spacing::Medium.pixels())
                            .py(px(2.))
                            .rounded(Radius::Small.pixels())
                            .border_1()
                            .border_color(border)
                            .text_color(text_muted)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.close_editor(cx)),
                            )
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("vpnx-link-save")
                            .px(Spacing::Medium.pixels())
                            .py(px(2.))
                            .rounded(Radius::Small.pixels())
                            .border_1()
                            .border_color(if can_save { accent } else { border })
                            .text_color(if can_save { text } else { text_muted })
                            .when(can_save, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| this.submit(cx)),
                                    )
                            })
                            .child("Save"),
                    ),
            )
            .into_any_element()
    }

    /// Profiles & Pool management subsection.
    fn render_profiles(
        &self,
        data: &VpnxData,
        pending: &[VpnxCommand],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self
            .editing
            .as_ref()
            .filter(|e| e.target == EditTarget::Profile)
            .map(|e| self.render_editor(e, cx));
        let add_profile = cx
            .listener(|this, _: &MouseDownEvent, _, cx| this.open_editor(EditTarget::Profile, cx));

        let cx: &App = cx;
        let theme = cx.theme();
        let service = AppState::vpnx(cx).clone();
        let is_pool = data.active_target == Some(VpnxActiveTarget::Pool);
        let adding_profile = pending
            .iter()
            .any(|c| matches!(c, VpnxCommand::AddProfile { .. }));
        let switching_pool = pending.contains(&VpnxCommand::UsePool);
        let toggling_fastest = pending
            .iter()
            .any(|c| matches!(c, VpnxCommand::SetAutoFastest(_)));

        let text = theme.colors.text;
        let muted = theme.colors.text_muted;
        let accent = theme.colors.accent;
        let border = theme.colors.border_variant;

        let header = div()
            .flex()
            .items_center()
            .gap(Spacing::XSmall.pixels())
            .child(
                div()
                    .flex_1()
                    .text_color(text)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("Profiles & Pool"),
            )
            .child({
                let service = service.clone();
                let auto_fastest = data.auto_fastest;
                toggle_pill(
                    "vpnx-auto-fastest",
                    "Auto Fastest",
                    auto_fastest,
                    toggling_fastest,
                    "Add automatic Fastest (url-test) and Failover groups",
                    cx,
                    move || service.dispatch(VpnxCommand::SetAutoFastest(!auto_fastest)),
                )
            })
            .when(editor.is_none(), |el| {
                el.child(if adding_profile {
                    Spinner::new().size(IconSize::XSmall).into_any_element()
                } else {
                    text_button("vpnx-profile-add", "+ Add", cx)
                        .on_mouse_down(MouseButton::Left, add_profile)
                        .into_any_element()
                })
            });

        let pool_row = if !data.profiles.is_empty() {
            let pool_count = data.profiles.iter().filter(|p| p.in_pool).count();
            let service = service.clone();
            let hover = theme.colors.element_hover;
            Some(
                div()
                    .id("vpnx-use-pool")
                    .flex()
                    .items_center()
                    .gap(Spacing::Small.pixels())
                    .px(Spacing::Small.pixels())
                    .py(Spacing::XSmall.pixels())
                    .rounded(Radius::Small.pixels())
                    .border_1()
                    .border_color(if is_pool { accent } else { border })
                    .bg(if is_pool {
                        theme.colors.element_selected
                    } else {
                        theme.colors.element_background
                    })
                    .when(!is_pool && !switching_pool && pool_count > 0, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                service.dispatch(VpnxCommand::UsePool);
                            })
                    })
                    .tooltip(control_center_tooltip(
                        "Merge all pooled profiles into one failover configuration",
                    ))
                    .child(
                        Icon::new(IconName::Layers)
                            .size(IconSize::XSmall)
                            .color(if is_pool { Color::Accent } else { Color::Muted }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(if is_pool { text } else { muted })
                            .font_weight(if is_pool {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .child(format!("Pool (Failover · {pool_count})")),
                    )
                    .when(switching_pool, |el| {
                        el.child(Spinner::new().size(IconSize::XSmall))
                    })
                    .when(is_pool && !switching_pool, |el| {
                        el.child(div().text_color(accent).child("Active"))
                    }),
            )
        } else {
            None
        };

        let profile_rows = data
            .profiles
            .iter()
            .enumerate()
            .map(|(i, profile)| render_profile_card(i, profile, pending, &service, cx));

        div()
            .flex()
            .flex_col()
            .gap(Spacing::XSmall.pixels())
            .text_size(TextSize::XSmall.rems())
            .child(header)
            .when_some(pool_row, |el, row| el.child(row))
            .children(profile_rows)
            .when_some(editor, |el, ed| el.child(ed))
            .into_any_element()
    }

    /// One summary line; profiles, rules, overlays when expanded.
    fn render_details(
        &self,
        data: &VpnxData,
        pending: &[VpnxCommand],
        setting: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sub = &data.subscription;
        let has_profiles = !data.profiles.is_empty();
        // Nothing to summarize yet, or something is being typed.
        let open = self.details_open
            || (!sub.configured && !has_profiles)
            || self.editing.is_some()
            || setting;
        let problem = sub.error.is_some() || data.overlays.iter().any(|o| o.error.is_some());

        let (profiles_or_sub, overlays) = if open {
            let main = if has_profiles
                || self
                    .editing
                    .as_ref()
                    .is_some_and(|e| e.target == EditTarget::Profile)
            {
                Some(self.render_profiles(data, pending, cx))
            } else {
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(Spacing::Small.pixels())
                        .child(self.render_subscription(data, setting, cx))
                        .child(self.render_profiles(data, pending, cx))
                        .into_any_element(),
                )
            };
            (main, self.render_overlays(data, pending, cx))
        } else {
            (None, None)
        };
        let toggle = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.details_open = !this.details_open;
            if !this.details_open {
                this.editing = None;
            }
            cx.notify();
        });
        let theme = cx.theme();
        let summary = if data.active_target == Some(VpnxActiveTarget::Pool) {
            let n = data.profiles.iter().filter(|p| p.in_pool).count();
            format!("Pool ({n} profiles)")
        } else if sub.configured {
            let mut parts = vec![sub.name().to_string()];
            if let Some(short) = short_details(sub) {
                parts.push(short);
            }
            parts.join(" · ")
        } else if has_profiles {
            format!("{} profiles", data.profiles.len())
        } else {
            "No subscription".to_string()
        };
        let overlays_count = match data.overlays.len() {
            0 => None,
            1 => Some("1 overlay".to_string()),
            n => Some(format!("{n} overlays")),
        };
        let hover = theme.colors.element_hover;

        div()
            .flex()
            .flex_col()
            .gap(Spacing::Small.pixels())
            .pt(Spacing::Small.pixels())
            .border_t_1()
            .border_color(theme.colors.border_variant)
            .text_size(TextSize::XSmall.rems())
            .child(
                div()
                    .id("vpnx-details-toggle")
                    .flex()
                    .items_center()
                    .gap(Spacing::Small.pixels())
                    .px(Spacing::XSmall.pixels())
                    .py(px(2.))
                    .rounded(Radius::Small.pixels())
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_mouse_down(MouseButton::Left, toggle)
                    .child(
                        Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .text_color(theme.colors.text)
                            .child(summary),
                    )
                    .when_some(overlays_count.filter(|_| !open), |el, count| {
                        el.child(div().text_color(theme.colors.text_muted).child(count))
                    })
                    .when(problem && !open, |el| {
                        el.child(
                            Icon::new(IconName::Warning)
                                .size(IconSize::XSmall)
                                .color(Color::Warning),
                        )
                    }),
            )
            .when_some(profiles_or_sub, |el, content| {
                el.child(div().pl(Spacing::Small.pixels()).child(content))
            })
            .when_some(overlays, |el, overlays| {
                el.child(
                    div()
                        .ml(Spacing::Small.pixels())
                        .pt(Spacing::Small.pixels())
                        .border_t_1()
                        .border_color(theme.colors.border_variant)
                        .child(overlays),
                )
            })
            .into_any_element()
    }

    /// Community rules toggle, remote overlays (with private token indicator), and local overlay.yaml.
    fn render_overlays(
        &self,
        data: &VpnxData,
        pending: &[VpnxCommand],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Older daemons know nothing about overlays.
        if data.overlay_path.is_empty() {
            return None;
        }
        let editor = self
            .editing
            .as_ref()
            .filter(|e| e.target == EditTarget::Overlay)
            .map(|e| self.render_editor(e, cx));
        let add = cx
            .listener(|this, _: &MouseDownEvent, _, cx| this.open_editor(EditTarget::Overlay, cx));
        let cx: &App = cx;
        let theme = cx.theme();
        let service = AppState::vpnx(cx).clone();
        let updating = pending.contains(&VpnxCommand::UpdateOverlays);
        let adding = pending.iter().any(|c| {
            matches!(
                c,
                VpnxCommand::AddOverlay(_) | VpnxCommand::AddOverlayWithToken(_, _)
            )
        });
        let toggling_community = pending
            .iter()
            .any(|c| matches!(c, VpnxCommand::SetCommunityRules(_)));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let text = theme.colors.text;
        let muted = theme.colors.text_muted;
        let accent = theme.colors.accent;
        let warning = theme.colors.status.warning;

        let row =
            |id: SharedString, title: AnyElement, subtitle: AnyElement, action: AnyElement| {
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap(Spacing::Small.pixels())
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .overflow_hidden()
                            .child(title)
                            .child(subtitle),
                    )
                    .child(action)
            };

        let remote = data.overlays.iter().enumerate().map(|(i, overlay)| {
            let title_text = if !overlay.label.is_empty() {
                overlay.label.clone()
            } else {
                overlay.name.clone()
            };
            let title = div()
                .flex()
                .items_center()
                .gap(Spacing::XSmall.pixels())
                .child(div().text_color(text).truncate().child(title_text))
                .when(overlay.has_token, |el| {
                    el.child(
                        div()
                            .px(px(4.))
                            .py(px(1.))
                            .rounded(Radius::Small.pixels())
                            .border_1()
                            .border_color(accent)
                            .text_color(accent)
                            .child("Private"),
                    )
                })
                .into_any_element();

            let subtitle = match (&overlay.error, overlay.updated_at) {
                (Some(err), _) => div()
                    .id(SharedString::from(format!("vpnx-overlay-error-{i}")))
                    .text_color(warning)
                    .child(format!(
                        "{} · update failed, using the saved copy",
                        overlay.source
                    ))
                    .tooltip(control_center_tooltip(err.clone()))
                    .into_any_element(),
                (None, Some(at)) => div()
                    .text_color(muted)
                    .child(format!(
                        "{} · updated {} ago",
                        overlay.source,
                        span(now.saturating_sub(at))
                    ))
                    .into_any_element(),
                (None, None) => div()
                    .text_color(muted)
                    .child(format!("{} · not downloaded yet", overlay.source))
                    .into_any_element(),
            };
            let remove_key = overlay.remove_key().to_string();
            let removing = pending.contains(&VpnxCommand::RemoveOverlay(remove_key.clone()));
            let action = if overlay.builtin {
                div().text_color(muted).child("Built-in").into_any_element()
            } else if removing {
                Spinner::new().size(IconSize::XSmall).into_any_element()
            } else {
                let service = service.clone();
                text_button(format!("vpnx-overlay-remove-{i}"), "Remove", cx)
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        service.dispatch(VpnxCommand::RemoveOverlay(remove_key.clone()))
                    })
                    .into_any_element()
            };
            row(format!("vpnx-overlay-{i}").into(), title, subtitle, action)
        });

        let local = {
            let service = service.clone();
            row(
                "vpnx-overlay-local".into(),
                div()
                    .text_color(text)
                    .child("Local overlay.yaml")
                    .into_any_element(),
                div()
                    .text_color(muted)
                    .child("on this computer, applied last")
                    .into_any_element(),
                text_button("vpnx-overlay-edit", "Edit", cx)
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        service.dispatch(VpnxCommand::OpenLocalOverlay)
                    })
                    .into_any_element(),
            )
        };

        let community_row = {
            let service = service.clone();
            let enabled = data.community_rules;
            div()
                .flex()
                .items_center()
                .gap(Spacing::Small.pixels())
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_color(text).child("Community Rules"))
                        .child(
                            div()
                                .text_color(muted)
                                .child("conchy-vpnx-rules routing bundle"),
                        ),
                )
                .child(toggle_pill(
                    "vpnx-community-rules",
                    if enabled { "On" } else { "Off" },
                    enabled,
                    toggling_community,
                    "Toggle built-in conchy-vpnx-rules overlay",
                    cx,
                    move || service.dispatch(VpnxCommand::SetCommunityRules(!enabled)),
                ))
        };

        let footer = div()
            .flex()
            .justify_end()
            .gap(Spacing::Small.pixels())
            .when(editor.is_none(), |el| {
                el.child(if adding {
                    Spinner::new().size(IconSize::XSmall).into_any_element()
                } else {
                    text_button("vpnx-overlay-add", "Add link", cx)
                        .on_mouse_down(MouseButton::Left, add)
                        .into_any_element()
                })
            })
            .child(if updating {
                Spinner::new().size(IconSize::XSmall).into_any_element()
            } else {
                let service = service.clone();
                text_button("vpnx-overlay-update", "Update all", cx)
                    .tooltip(control_center_tooltip(
                        "Download the overlays again and apply overlay.yaml after editing it",
                    ))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        service.dispatch(VpnxCommand::UpdateOverlays)
                    })
                    .into_any_element()
            });

        Some(
            div()
                .flex()
                .flex_col()
                .gap(Spacing::Small.pixels())
                .text_size(TextSize::XSmall.rems())
                .child(
                    div()
                        .flex()
                        .gap(Spacing::XSmall.pixels())
                        .child(
                            div()
                                .text_color(text)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child("Rules & Overlays"),
                        )
                        .child(
                            div()
                                .text_color(muted)
                                .child("— merged over the subscription"),
                        ),
                )
                .child(community_row)
                .children(remote)
                .child(local)
                .when_some(editor, |el, editor| el.child(editor))
                .child(footer)
                .into_any_element(),
        )
    }

    /// Group header (collapsible) with live "Testing…" indicator, then members when expanded.
    fn render_group(
        &self,
        index: usize,
        group: &ProxyGroup,
        data: &VpnxData,
        service: &VpnxSubscriber,
        cx: &mut Context<Self>,
    ) -> Div {
        let expanded = self.is_group_expanded(index, group);
        let testing = data.testing_groups.contains(&group.name);
        let group_name_for_toggle = group.name.clone();
        let on_toggle = cx.listener(move |this, _: &MouseDownEvent, _, cx| {
            this.toggle_group(index, group_name_for_toggle.clone(), cx);
        });

        let cx: &App = cx;
        let theme = cx.theme();
        let selectable = group.is_selectable();
        let hover = theme.colors.element_hover;
        let test = {
            let service = service.clone();
            let name = group.name.clone();
            move |_: &mut App| service.dispatch(VpnxCommand::TestDelay(name.clone()))
        };

        let summary = if !expanded && !group.now.is_empty() {
            format!("{} · {} ({})", group.now, group.kind, group.all.len())
        } else {
            format!("{} ({})", group.kind, group.all.len())
        };

        div()
            .flex()
            .flex_col()
            .gap(Spacing::XSmall.pixels())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Spacing::XSmall.pixels())
                    .text_size(TextSize::XSmall.rems())
                    .child(
                        div()
                            .id(SharedString::from(format!("vpnx-group-toggle-{index}")))
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap(Spacing::XSmall.pixels())
                            .px(Spacing::XSmall.pixels())
                            .py(px(2.))
                            .rounded(Radius::Small.pixels())
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_mouse_down(MouseButton::Left, on_toggle)
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                            )
                            .child(
                                div()
                                    .text_color(theme.colors.text)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(group.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_color(theme.colors.text_muted)
                                    .child(summary),
                            ),
                    )
                    .when(testing, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_color(theme.colors.accent)
                                .child(Spinner::new().size(IconSize::XSmall))
                                .child("Testing…"),
                        )
                    })
                    .when(!testing, |el| {
                        el.child(list::action_button(
                            format!("vpnx-test-{index}"),
                            IconName::Gauge,
                            theme.colors.text_muted,
                            "Test latency",
                            test,
                            cx,
                        ))
                    }),
            )
            .when(expanded, |el| {
                el.child(
                    list::list(SharedString::from(format!("vpnx-group-{index}")), cx).children(
                        group.all.iter().enumerate().map(|(j, proxy)| {
                            let selected = *proxy == group.now;
                            let delay = data.delays.get(proxy).copied();
                            render_member(
                                index, j, group, proxy, selected, selectable, delay, service, cx,
                            )
                        }),
                    ),
                )
            })
    }
}

/// Mask a secret token buffer with bullets while keeping cursor visibility.
fn render_masked_input(buf: &InputBuffer, placeholder: &str, cx: &App) -> AnyElement {
    let raw = buf.text();
    if raw.is_empty() {
        return render_input_line(buf, placeholder, cx);
    }
    let masked: String = "•".repeat(raw.chars().count());
    let mut masked_buf = InputBuffer::default();
    masked_buf.insert_str(&masked);
    render_input_line(&masked_buf, placeholder, cx)
}

/// Small bordered text button; the caller adds the click handler.
fn text_button(id: impl Into<SharedString>, label: &'static str, cx: &App) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.colors.element_hover;
    div()
        .id(id.into())
        .px(Spacing::Small.pixels())
        .py(px(2.))
        .rounded(Radius::Small.pixels())
        .bg(theme.colors.element_background)
        .border_1()
        .border_color(theme.colors.border)
        .text_color(theme.colors.text)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(label)
}

/// Compact toggle pill button with active highlight and busy spinner.
#[allow(clippy::too_many_arguments)]
fn toggle_pill(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    busy: bool,
    tooltip: &'static str,
    cx: &App,
    on_click: impl Fn() + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let hover = theme.colors.element_hover;
    div()
        .id(id.into())
        .px(Spacing::Small.pixels())
        .py(px(2.))
        .rounded(Radius::Small.pixels())
        .border_1()
        .border_color(if active {
            theme.colors.accent
        } else {
            theme.colors.border_variant
        })
        .bg(if active {
            theme.colors.element_selected
        } else {
            theme.colors.element_background
        })
        .text_color(if active {
            theme.colors.text
        } else {
            theme.colors.text_muted
        })
        .tooltip(control_center_tooltip(tooltip))
        .when(busy, |el| el.child(Spinner::new().size(IconSize::XSmall)))
        .when(!busy, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_mouse_down(MouseButton::Left, move |_, _, _| on_click())
                .child(label.into())
        })
        .into_any_element()
}

fn render_profile_card(
    index: usize,
    profile: &VpnxProfile,
    pending: &[VpnxCommand],
    service: &VpnxSubscriber,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let hover = theme.colors.element_hover;
    let id = profile.id.clone();

    let updating = pending.contains(&VpnxCommand::UpdateProfile(id.clone()));
    let removing = pending.contains(&VpnxCommand::RemoveProfile(id.clone()));
    let switching = pending.contains(&VpnxCommand::UseProfile(id.clone()));
    let toggling_hwid = pending
        .iter()
        .any(|c| matches!(c, VpnxCommand::SetProfileHwidMode(p, _) if *p == id));
    let toggling_pool = pending
        .iter()
        .any(|c| matches!(c, VpnxCommand::SetProfileInPool(p, _) if *p == id));
    let toggling_rules = pending
        .iter()
        .any(|c| matches!(c, VpnxCommand::SetProfileIgnoreRules(p, _) if *p == id));

    let subtitle = profile_details(profile);

    div()
        .id(SharedString::from(format!("vpnx-profile-{index}")))
        .flex()
        .flex_col()
        .gap(Spacing::XSmall.pixels())
        .px(Spacing::Small.pixels())
        .py(Spacing::XSmall.pixels())
        .rounded(Radius::Small.pixels())
        .border_1()
        .border_color(if profile.active {
            theme.colors.accent
        } else {
            theme.colors.border_variant
        })
        .bg(if profile.active {
            theme.colors.element_selected
        } else {
            theme.colors.element_background
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(Spacing::XSmall.pixels())
                .child({
                    let service = service.clone();
                    let id = id.clone();
                    div()
                        .id(SharedString::from(format!("vpnx-profile-use-{index}")))
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .when(!profile.active && !switching, |el| {
                            el.cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                    service.dispatch(VpnxCommand::UseProfile(id.clone()));
                                })
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .text_color(theme.colors.text)
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .truncate()
                                        .child(profile.display_name().to_string()),
                                )
                                .when(profile.active, |el| {
                                    el.child(div().text_color(theme.colors.accent).child("●"))
                                }),
                        )
                        .when_some(subtitle, |el, sub| {
                            el.child(
                                div()
                                    .text_color(theme.colors.text_muted)
                                    .truncate()
                                    .child(sub),
                            )
                        })
                })
                .when(switching, |el| {
                    el.child(Spinner::new().size(IconSize::XSmall))
                })
                .child(if updating {
                    Spinner::new().size(IconSize::XSmall).into_any_element()
                } else {
                    let service = service.clone();
                    let id = id.clone();
                    text_button(format!("vpnx-profile-upd-{index}"), "Update", cx)
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            service.dispatch(VpnxCommand::UpdateProfile(id.clone()));
                        })
                        .into_any_element()
                })
                .child(if removing {
                    Spinner::new().size(IconSize::XSmall).into_any_element()
                } else {
                    let service = service.clone();
                    let id = id.clone();
                    text_button(format!("vpnx-profile-rm-{index}"), "Remove", cx)
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            service.dispatch(VpnxCommand::RemoveProfile(id.clone()));
                        })
                        .into_any_element()
                }),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(Spacing::XSmall.pixels())
                .child({
                    let service = service.clone();
                    let id = id.clone();
                    let next = profile.next_hwid_mode().to_string();
                    toggle_pill(
                        format!("vpnx-profile-hwid-{index}"),
                        format!("HWID: {}", profile.hwid_label()),
                        profile.hwid_mode != "never",
                        toggling_hwid,
                        "Cycle HWID mode: Auto -> Always -> Never",
                        cx,
                        move || {
                            service
                                .dispatch(VpnxCommand::SetProfileHwidMode(id.clone(), next.clone()))
                        },
                    )
                })
                .child({
                    let service = service.clone();
                    let id = id.clone();
                    let in_pool = profile.in_pool;
                    toggle_pill(
                        format!("vpnx-profile-pool-{index}"),
                        "Pool",
                        in_pool,
                        toggling_pool,
                        "Include this profile in the aggregated Pool",
                        cx,
                        move || {
                            service.dispatch(VpnxCommand::SetProfileInPool(id.clone(), !in_pool))
                        },
                    )
                })
                .child({
                    let service = service.clone();
                    let id = id.clone();
                    let ignore = profile.ignore_provider_rules;
                    toggle_pill(
                        format!("vpnx-profile-skip-rules-{index}"),
                        "Skip provider rules",
                        ignore,
                        toggling_rules,
                        "Ignore provider routing rules and use overlays/community rules only",
                        cx,
                        move || {
                            service
                                .dispatch(VpnxCommand::SetProfileIgnoreRules(id.clone(), !ignore))
                        },
                    )
                }),
        )
        .into_any_element()
}

/// DPI Bypass (`Zapret2`) section: toggle, live status, strategy name, and Auto-tune button.
fn render_dpi_section(
    data: &VpnxData,
    pending: &[VpnxCommand],
    service: &VpnxSubscriber,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let toggling = pending
        .iter()
        .any(|c| matches!(c, VpnxCommand::SetDpiEnabled(_)));
    let tuning = data.dpi_state == "tuning"
        || pending
            .iter()
            .any(|c| matches!(c, VpnxCommand::AutotuneDpi));

    let (status_label, status_color) = match data.dpi_state.as_str() {
        "running" => ("Running", theme.colors.status.success),
        "starting" => ("Starting…", theme.colors.status.warning),
        "tuning" => ("Tuning…", theme.colors.status.warning),
        "error" => ("Error", theme.colors.status.error),
        _ => ("Off", theme.colors.text_muted),
    };

    let enabled = data.dpi_enabled;
    let svc_toggle = service.clone();
    let svc_tune = service.clone();

    div()
        .flex()
        .flex_col()
        .gap(Spacing::XSmall.pixels())
        .pt(Spacing::Small.pixels())
        .border_t_1()
        .border_color(theme.colors.border_variant)
        .text_size(TextSize::XSmall.rems())
        .child(
            div()
                .flex()
                .items_center()
                .gap(Spacing::Small.pixels())
                .child(Icon::new(IconName::Shield).size(IconSize::XSmall).color(
                    if data.is_dpi_running() {
                        Color::Success
                    } else {
                        Color::Muted
                    },
                ))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(Spacing::XSmall.pixels())
                        .child(
                            div()
                                .text_color(theme.colors.text)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child("DPI Bypass (Zapret2)"),
                        )
                        .child(div().text_color(status_color).child(status_label)),
                )
                .child(if tuning {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_color(theme.colors.status.warning)
                        .child(Spinner::new().size(IconSize::XSmall))
                        .into_any_element()
                } else {
                    text_button("vpnx-dpi-autotune", "Auto-tune", cx)
                        .tooltip(control_center_tooltip(
                            "Probe and select the best Zapret2 strategy for this network",
                        ))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            svc_tune.dispatch(VpnxCommand::AutotuneDpi);
                        })
                        .into_any_element()
                })
                .child(toggle_pill(
                    "vpnx-dpi-toggle",
                    if enabled { "On" } else { "Off" },
                    enabled,
                    toggling,
                    "Enable or disable standalone Zapret2 DPI bypass",
                    cx,
                    move || svc_toggle.dispatch(VpnxCommand::SetDpiEnabled(!enabled)),
                )),
        )
        .when(!data.dpi_strategy.is_empty(), |el| {
            el.child(
                div()
                    .pl(Spacing::Large.pixels())
                    .text_color(theme.colors.text_muted)
                    .child(format!("Strategy: {}", data.dpi_strategy)),
            )
        })
}

impl Render for VpnxSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self.pending_focus.take() {
            Some(PendingFocus::Link) => self.focus_handle.focus(window, cx),
            Some(PendingFocus::Parent) => self.parent_focus.focus(window, cx),
            None => {}
        }

        let service = AppState::vpnx(cx).clone();
        let data = service.get();
        let pending = service.pending();
        let busy = pending.iter().any(|c| {
            matches!(
                c,
                VpnxCommand::Up
                    | VpnxCommand::Down
                    | VpnxCommand::SetMode(_)
                    | VpnxCommand::SetRoutingMode(_)
            )
        });
        let updating = pending.contains(&VpnxCommand::UpdateSubscription);
        let setting = pending
            .iter()
            .any(|c| matches!(c, VpnxCommand::SetSubscription(_)));
        let details = self.render_details(&data, &pending, setting, cx);

        let groups_el = if data.state == VpnxState::Up && !data.groups.is_empty() {
            let rendered: Vec<Div> = data
                .groups
                .iter()
                .enumerate()
                .map(|(i, group)| self.render_group(i, group, &data, &service, cx))
                .collect();
            Some(rendered)
        } else {
            None
        };

        let cx: &App = cx;
        let header = {
            let service = service.clone();
            let configured = data.subscription.configured || !data.profiles.is_empty();
            move |header: Div| {
                header.when(configured, |header| {
                    header.child(list::action_button(
                        "vpnx-update-subscription",
                        if updating {
                            IconName::LoaderCircle
                        } else {
                            IconName::Download
                        },
                        cx.theme().colors.text_muted,
                        "Update subscription",
                        move |_| service.dispatch(VpnxCommand::UpdateSubscription),
                        cx,
                    ))
                })
            }
        };

        list::section(IconName::Globe, "VPNX", header, cx)
            .child(render_status(&data, busy, cx))
            .child(render_modes(data.mode, busy, &service, cx))
            .child(render_routing_modes(
                data.routing_mode_or_default(),
                busy,
                &service,
                cx,
            ))
            .when_some(
                render_tun_hint(&data, &pending, &service, cx),
                |el, hint| el.child(hint),
            )
            .child(render_dpi_section(&data, &pending, &service, cx))
            .child(details)
            .when_some(groups_el, |el, groups| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(Spacing::Medium.pixels())
                        .pt(Spacing::Small.pixels())
                        .border_t_1()
                        .border_color(cx.theme().colors.border_variant)
                        .children(groups),
                )
            })
            .when(
                data.state == VpnxState::Up && data.groups.is_empty(),
                |el| el.child(list::empty_state("No proxy groups", cx)),
            )
    }
}

fn profile_details(profile: &VpnxProfile) -> Option<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let mut parts = Vec::new();
    if let Some(host) = &profile.host
        && host != profile.display_name()
    {
        parts.push(host.clone());
    }
    match profile.limit() {
        Some(total) => parts.push(format!("{} / {}", size(profile.used()), size(total))),
        None if profile.used() > 0 => parts.push(size(profile.used())),
        None => {}
    }
    if let Some(expire) = profile.expires() {
        parts.push(if expire <= now {
            "expired".to_string()
        } else {
            format!("{} left", span(expire - now))
        });
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// "281 GB · 22 days left", for the collapsed summary.
fn short_details(sub: &SubscriptionInfo) -> Option<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let mut parts = Vec::new();
    match sub.limit() {
        Some(total) => parts.push(format!("{} of {}", size(sub.used()), size(total))),
        None if sub.used() > 0 => parts.push(size(sub.used())),
        None => {}
    }
    if let Some(expire) = sub.expires() {
        parts.push(if expire <= now {
            "expired".to_string()
        } else {
            format!("{} left", span(expire - now))
        });
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// "281 GB used · 22 days left · updated 2 h ago".
fn subscription_details(sub: &SubscriptionInfo) -> Option<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let mut parts = Vec::new();
    match sub.limit() {
        Some(total) => parts.push(format!("{} of {}", size(sub.used()), size(total))),
        None if sub.used() > 0 => parts.push(format!("{} used", size(sub.used()))),
        None => {}
    }
    if let Some(expire) = sub.expires() {
        parts.push(if expire <= now {
            "expired".to_string()
        } else {
            format!("{} left", span(expire - now))
        });
    }
    if let Some(at) = sub.updated_at {
        parts.push(format!("updated {} ago", span(now.saturating_sub(at))));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn size(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let gb = bytes as f64 / GB;
    if gb >= 10.0 {
        format!("{gb:.0} GB")
    } else if gb >= 0.1 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / 1024.0 / 1024.0)
    }
}

fn span(secs: u64) -> String {
    match secs {
        s if s < 60 => "<1 min".to_string(),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 2 * 86400 => format!("{} h", s / 3600),
        s => format!("{} days", s / 86400),
    }
}

/// "Connected · TUN", errors and merge warnings.
fn render_status(data: &VpnxData, busy: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (text, color) = match data.state {
        VpnxState::Up => (
            match data.effective_mode {
                Some(mode) => format!("Connected · {}", mode.label()),
                None => "Connected".to_string(),
            },
            theme.colors.status.success,
        ),
        VpnxState::Starting => ("Starting...".to_string(), theme.colors.text_muted),
        VpnxState::Restarting => (
            "mihomo crashed, restarting...".to_string(),
            theme.colors.status.warning,
        ),
        VpnxState::Error => (data.last_error.clone(), theme.colors.status.error),
        VpnxState::Down => ("Off".to_string(), theme.colors.text_muted),
    };
    let spinning = busy || matches!(data.state, VpnxState::Starting | VpnxState::Restarting);

    div()
        .flex()
        .flex_col()
        .gap(Spacing::XSmall.pixels())
        .text_size(TextSize::XSmall.rems())
        .child(
            div()
                .flex()
                .items_center()
                .gap(Spacing::XSmall.pixels())
                .text_color(color)
                .child(div().flex_1().child(text))
                .when(spinning, |el| {
                    el.child(Spinner::new().size(IconSize::XSmall))
                }),
        )
        .when_some(data.command_error.clone(), |el, err| {
            el.child(div().text_color(theme.colors.status.error).child(err))
        })
        .when(!data.warnings.is_empty(), |el| {
            let summary = match data.warnings.len() {
                1 => "1 config warning".to_string(),
                n => format!("{n} config warnings"),
            };
            let details: SharedString = data.warnings.join("\n").into();
            el.child(
                div()
                    .id("vpnx-warnings")
                    .text_color(theme.colors.status.warning)
                    .child(summary)
                    .tooltip(control_center_tooltip(details)),
            )
        })
}

/// Why TUN is not in use, with a way to fix it.
fn render_tun_hint(
    data: &VpnxData,
    pending: &[VpnxCommand],
    service: &VpnxSubscriber,
    cx: &App,
) -> Option<Div> {
    let theme = cx.theme();
    if data.mihomo_path.is_empty() {
        return Some(
            div()
                .text_size(TextSize::XSmall.rems())
                .text_color(theme.colors.status.error)
                .child("mihomo is not installed"),
        );
    }
    if data.can_tun || data.mode == VpnxMode::Proxy {
        return None;
    }

    let granting = pending.contains(&VpnxCommand::GrantTun);
    let text = if data.mode == VpnxMode::Tun {
        "TUN needs permission"
    } else {
        "No TUN permission, using system proxy"
    };
    let service = service.clone();
    let hover = theme.colors.element_hover;
    Some(
        div()
            .flex()
            .items_center()
            .gap(Spacing::Small.pixels())
            .text_size(TextSize::XSmall.rems())
            .child(
                div()
                    .flex_1()
                    .text_color(theme.colors.status.warning)
                    .child(text),
            )
            .child(
                div()
                    .id("vpnx-grant-tun")
                    .px(Spacing::Medium.pixels())
                    .py(px(2.))
                    .rounded(Radius::Small.pixels())
                    .border_1()
                    .border_color(theme.colors.accent)
                    .text_color(theme.colors.text)
                    .tooltip(control_center_tooltip(
                        "Run setcap on mihomo (asks for your password)",
                    ))
                    .when(granting, |el| {
                        el.child(Spinner::new().size(IconSize::XSmall))
                    })
                    .when(!granting, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                service.dispatch(VpnxCommand::GrantTun);
                            })
                            .child("Allow")
                    }),
            ),
    )
}

/// Auto / TUN / Proxy transport switch.
fn render_modes(current: VpnxMode, busy: bool, service: &VpnxSubscriber, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .gap(Spacing::XSmall.pixels())
        .children(VpnxMode::ALL.into_iter().map(|mode| {
            let selected = mode == current;
            let service = service.clone();
            let hover = theme.colors.element_hover;
            div()
                .id(SharedString::from(format!("vpnx-mode-{}", mode.as_str())))
                .flex_1()
                .flex()
                .justify_center()
                .py(Spacing::XSmall.pixels())
                .rounded(Radius::Small.pixels())
                .border_1()
                .text_size(TextSize::XSmall.rems())
                .when(selected, |el| {
                    el.border_color(theme.colors.accent)
                        .bg(theme.colors.element_selected)
                        .text_color(theme.colors.text)
                })
                .when(!selected, |el| {
                    el.border_color(theme.colors.border_variant)
                        .text_color(theme.colors.text_muted)
                })
                .when(!selected && !busy, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            service.dispatch(VpnxCommand::SetMode(mode));
                        })
                })
                .tooltip(control_center_tooltip(match mode {
                    VpnxMode::Auto => "TUN when allowed, system proxy otherwise",
                    VpnxMode::Tun => "All traffic through a virtual interface",
                    VpnxMode::Proxy => "HTTP/SOCKS proxy for newly started apps",
                }))
                .child(mode.label())
        }))
}

/// Rule / Global / Direct routing mode switch.
fn render_routing_modes(current: &str, busy: bool, service: &VpnxSubscriber, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .gap(Spacing::XSmall.pixels())
        .children(ROUTING_MODES.into_iter().map(|(mode, label, tip)| {
            let selected = current.eq_ignore_ascii_case(mode);
            let service = service.clone();
            let hover = theme.colors.element_hover;
            div()
                .id(SharedString::from(format!("vpnx-routing-{mode}")))
                .flex_1()
                .flex()
                .justify_center()
                .py(Spacing::XSmall.pixels())
                .rounded(Radius::Small.pixels())
                .border_1()
                .text_size(TextSize::XSmall.rems())
                .when(selected, |el| {
                    el.border_color(theme.colors.accent)
                        .bg(theme.colors.element_selected)
                        .text_color(theme.colors.text)
                })
                .when(!selected, |el| {
                    el.border_color(theme.colors.border_variant)
                        .text_color(theme.colors.text_muted)
                })
                .when(!selected && !busy, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            service.dispatch(VpnxCommand::SetRoutingMode(mode.to_string()));
                        })
                })
                .tooltip(control_center_tooltip(tip))
                .child(label)
        }))
}

#[allow(clippy::too_many_arguments)]
fn render_member(
    group_index: usize,
    index: usize,
    group: &ProxyGroup,
    proxy: &str,
    selected: bool,
    selectable: bool,
    delay: Option<Option<u32>>,
    service: &VpnxSubscriber,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let (delay_text, delay_color) = match delay {
        None => (String::new(), theme.colors.text_muted),
        Some(None) => ("timeout".to_string(), theme.colors.status.error),
        Some(Some(ms)) if ms > SLOW_MS => (format!("{ms} ms"), theme.colors.status.warning),
        Some(Some(ms)) => (format!("{ms} ms"), theme.colors.status.success),
    };

    list::row(format!("vpnx-{group_index}-{index}"), selected, cx)
        .when(selectable && !selected, |el| {
            let service = service.clone();
            let group = group.name.clone();
            let proxy = proxy.to_string();
            el.on_mouse_down(MouseButton::Left, move |_, _, _| {
                service.dispatch(VpnxCommand::Select {
                    group: group.clone(),
                    proxy: proxy.clone(),
                });
            })
        })
        .when(!selectable, |el| el.cursor_default())
        .child(list::row_label(proxy.to_string(), cx))
        .child(
            div()
                .w(px(56.))
                .text_right()
                .text_size(TextSize::XSmall.rems())
                .text_color(delay_color)
                .child(delay_text),
        )
}
