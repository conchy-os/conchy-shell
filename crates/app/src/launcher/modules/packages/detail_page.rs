//! Nested package detail & dependency graph drill-down page (`PackageDetailPage`).
//!
//! Pushed when pressing Enter on any package in `;pkg`, or on any dependency /
//! reverse dependency inside another `PackageDetailPage`. `Esc` walks back up.

use std::rc::Rc;

use gpui::{AnyElement, App, Context, SharedString, Window, div, prelude::*, px};
use services::packages::{
    InstallReason, PackageDetail, PackageSource, PackageSummary, RemovalSafety, format_bytes,
    inspect_package, install_package, remove_package, set_xbps_hold, update_package,
};
use ui::{
    ActiveTheme, Color, Icon, IconName, IconSize, Label, LabelCommon, Radius, Spacing, TextSize,
};

use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{Accessory, Content, EmptyView, Item, List, Section};
use crate::launcher::modules::config::prompt_page::PromptPage;
use crate::launcher::page::LauncherPage;
use crate::state::AppState;

/// Callback invoked after a mutating operation succeeds so the parent list can refresh.
pub type OnMutate = Rc<dyn Fn(&mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MutationKind {
    Install,
    Update,
    Remove,
    Hold,
}

pub struct PackageDetailPage {
    summary: PackageSummary,
    detail: Option<PackageDetail>,
    loading: bool,
    busy: bool,
    status_notice: Option<(String, bool)>,
    on_mutate: Option<OnMutate>,
}

impl PackageDetailPage {
    pub fn new(
        summary: PackageSummary,
        on_mutate: Option<OnMutate>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            summary,
            detail: None,
            loading: true,
            busy: false,
            status_notice: None,
            on_mutate,
        };
        this.load_detail(false, cx);
        this
    }

    pub fn from_name(
        source: PackageSource,
        name: String,
        on_mutate: Option<OnMutate>,
        cx: &mut Context<Self>,
    ) -> Self {
        let summary = PackageSummary {
            source,
            name,
            version: String::new(),
            description: String::new(),
            installed: false,
            installed_size_bytes: 0,
            reason: InstallReason::Unknown,
            orphan: false,
            held: false,
            repository: None,
            update_to: None,
            ref_id: None,
        };
        Self::new(summary, on_mutate, cx)
    }

    fn target_id(&self) -> String {
        if self.summary.source == PackageSource::Flatpak {
            self.summary
                .ref_id
                .as_deref()
                .unwrap_or(&self.summary.name)
                .to_string()
        } else {
            self.summary.name.clone()
        }
    }

    fn load_detail(&mut self, preserve_notice: bool, cx: &mut Context<Self>) {
        self.loading = true;
        let source = self.summary.source;
        let target = self.target_id();
        let installed_hint = if self.summary.version.is_empty() {
            None
        } else {
            Some(self.summary.installed)
        };
        let preserved_update = self.summary.update_to.clone();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { inspect_package(source, &target, installed_hint) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(mut detail) => {
                        if detail.summary.update_to.is_none() {
                            detail.summary.update_to = preserved_update;
                        }
                        this.summary = detail.summary.clone();
                        this.detail = Some(detail);
                    }
                    Err(err) => {
                        if !preserve_notice || this.status_notice.is_none() {
                            this.status_notice =
                                Some((format!("Could not inspect package: {err:#}"), true));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_bg_op<F>(&mut self, label: &str, kind: MutationKind, op: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> anyhow::Result<String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_notice = Some((format!("{label}…"), false));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { op() }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(msg) => {
                        let shown = msg
                            .lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .map(|l| l.trim().to_string())
                            .unwrap_or_else(|| "Operation completed.".to_string());
                        this.status_notice = Some((shown, false));

                        let preserve_notice = match kind {
                            MutationKind::Update => {
                                this.summary.update_to = None;
                                let updates = AppState::updates(cx).clone();
                                let metered = AppState::network(cx).get().metered;
                                tokio::spawn(async move {
                                    updates.refresh(metered, true).await;
                                });
                                false
                            }
                            MutationKind::Remove => {
                                this.summary.installed = false;
                                this.summary.update_to = None;
                                this.summary.orphan = false;
                                this.summary.held = false;
                                this.detail = None;
                                true
                            }
                            MutationKind::Install | MutationKind::Hold => false,
                        };

                        if let Some(cb) = this.on_mutate.clone() {
                            cb(cx);
                        }
                        this.load_detail(preserve_notice, cx);
                    }
                    Err(err) => {
                        this.status_notice = Some((format!("{err:#}"), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn current_safety(&self) -> RemovalSafety {
        if let Some(detail) = &self.detail {
            return detail.safety.clone();
        }
        if !self.summary.installed {
            RemovalSafety::NotInstalled
        } else if self.summary.orphan {
            RemovalSafety::Orphan
        } else if services::packages::is_protected_core_package(&self.summary.name) {
            RemovalSafety::ProtectedCore(format!(
                "{} is an essential core system package",
                self.summary.name
            ))
        } else {
            RemovalSafety::SafeToRemove
        }
    }

    fn build_action_items(&self, cx: &Context<Self>) -> Vec<Item> {
        let mut items = Vec::new();
        let source = self.summary.source;
        let name = self.summary.name.clone();
        let target = self.target_id();
        let safety = self.current_safety();

        if let Some(update_to) = &self.summary.update_to {
            let u_target = target.clone();
            let u_ver = update_to.clone();
            let action = if source == PackageSource::Firmware {
                Action::new("Upgrade Firmware", |_, cx| {
                    let updates = AppState::updates(cx).clone();
                    tokio::spawn(async move {
                        updates.upgrade_selected().await;
                    });
                    Outcome::Stay
                })
                .icon(IconName::Download)
            } else {
                Action::listener(format!("Update to {u_ver}"), cx, move |this, _, cx| {
                    let t = u_target.clone();
                    this.run_bg_op(
                        "Updating package",
                        MutationKind::Update,
                        move || update_package(source, &t),
                        cx,
                    );
                    Outcome::Stay
                })
                .icon(IconName::Download)
            };

            items.push(
                Item::new("pkg-act-update", format!("Update to {update_to}"))
                    .subtitle(format!(
                        "Upgrade {} from {}",
                        self.summary.name, self.summary.version
                    ))
                    .icon(IconName::Download)
                    .accessory(Accessory::tag("Update").color(Color::Accent))
                    .action(action),
            );
        }

        if !self.summary.installed && source != PackageSource::Firmware {
            let install_title = if source == PackageSource::XbpsSrc {
                "Build & Install (conchy-dev)"
            } else {
                "Install"
            };
            let i_name = name.clone();
            items.push(
                Item::new("pkg-act-install", install_title)
                    .subtitle(format!(
                        "Install {} from {}",
                        self.summary.name,
                        source.label()
                    ))
                    .icon(IconName::Plus)
                    .accessory(Accessory::tag(source.label()).color(Color::Accent))
                    .action(
                        Action::listener(install_title, cx, move |this, _, cx| {
                            let n = i_name.clone();
                            this.run_bg_op(
                                "Installing package",
                                MutationKind::Install,
                                move || install_package(source, &n),
                                cx,
                            );
                            Outcome::Stay
                        })
                        .icon(IconName::Plus),
                    ),
            );
        }

        if self.summary.installed && source != PackageSource::Firmware {
            let (remove_title, remove_subtitle) = if source == PackageSource::XbpsSrc {
                (
                    "Revert Override",
                    "Revert local conchy-dev override back to repository package".to_string(),
                )
            } else {
                ("Remove", safety.explanation())
            };

            let r_name = name.clone();
            let r_target = target.clone();
            let safety_for_action = safety.clone();
            let needs_confirm = matches!(
                safety,
                RemovalSafety::ProtectedCore(_) | RemovalSafety::RequiredBy(_)
            );
            let page_entity = cx.weak_entity();

            let remove_action = Action::new(remove_title, move |_, cx| {
                if needs_confirm {
                    let expected = r_name.clone();
                    let expected_validate = r_name.clone();
                    let target_for_remove = r_target.clone();
                    let explanation = safety_for_action.explanation();
                    let page = page_entity.clone();
                    let title = if matches!(safety_for_action, RemovalSafety::ProtectedCore(_)) {
                        format!("Confirm removing core package '{}'", r_name)
                    } else {
                        format!("Confirm removing '{}'", r_name)
                    };
                    let hint = format!("{explanation} — type '{expected}' to confirm");
                    PromptPage::ask(
                        cx,
                        title,
                        hint,
                        remove_title,
                        String::new(),
                        move |input| {
                            if input.trim() == expected_validate {
                                Ok(())
                            } else {
                                Err(format!("Type '{expected_validate}' to confirm removal"))
                            }
                        },
                        move |_confirmed_name, cx| {
                            let t = target_for_remove.clone();
                            let _ = page.update(cx, |this, cx| {
                                this.run_bg_op(
                                    "Removing package",
                                    MutationKind::Remove,
                                    move || remove_package(source, &t),
                                    cx,
                                );
                            });
                            Outcome::Pop
                        },
                    )
                } else {
                    let t = r_target.clone();
                    let _ = page_entity.update(cx, |this, cx| {
                        this.run_bg_op(
                            "Removing package",
                            MutationKind::Remove,
                            move || remove_package(source, &t),
                            cx,
                        );
                    });
                    Outcome::Stay
                }
            })
            .icon(IconName::Trash)
            .destructive();

            let safety_color = safety_color(&safety);
            items.push(
                Item::new("pkg-act-remove", remove_title)
                    .subtitle(remove_subtitle)
                    .icon(IconName::Trash)
                    .accessory(Accessory::tag(safety.short_badge()).color(safety_color))
                    .action(remove_action),
            );
        }

        if self.summary.installed && source == PackageSource::Xbps {
            let next_hold = !self.summary.held;
            let (hold_title, hold_sub, hold_icon) = if self.summary.held {
                (
                    "Unhold",
                    "Allow XBPS to upgrade this package again",
                    IconName::PinOff,
                )
            } else {
                (
                    "Hold / Pin",
                    "Pin package at current version in XBPS",
                    IconName::Pin,
                )
            };
            let h_name = name.clone();
            items.push(
                Item::new("pkg-act-hold", hold_title)
                    .subtitle(hold_sub)
                    .icon(hold_icon)
                    .action(
                        Action::listener(hold_title, cx, move |this, _, cx| {
                            let n = h_name.clone();
                            let label = if next_hold {
                                "Holding package"
                            } else {
                                "Unholding package"
                            };
                            this.run_bg_op(
                                label,
                                MutationKind::Hold,
                                move || set_xbps_hold(&n, next_hold),
                                cx,
                            );
                            Outcome::Stay
                        })
                        .icon(hold_icon),
                    ),
            );
        }

        if let Some(homepage) = self.detail.as_ref().and_then(|d| d.homepage.clone()) {
            items.push(
                Item::new("pkg-act-homepage", "Open Homepage")
                    .subtitle(homepage.clone())
                    .icon(IconName::ExternalLink)
                    .action(Action::open(homepage).title("Open Homepage")),
            );
        }

        items.push(
            Item::new("pkg-act-copy", "Copy Package Name")
                .subtitle(name.clone())
                .icon(IconName::Copy)
                .action(Action::copy(name).title("Copy Package Name")),
        );

        items
    }

    fn build_info_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        let push_info = |items: &mut Vec<Item>, key: &str, label: &str, value: String| {
            if value.is_empty() {
                return;
            }
            items.push(
                Item::new(format!("pkg-info-{key}"), label.to_string())
                    .subtitle(value.clone())
                    .icon(IconName::Info)
                    .action(Action::copy(value).title("Copy Value")),
            );
        };

        if !self.summary.description.is_empty() {
            push_info(
                &mut items,
                "desc",
                "Description",
                self.summary.description.clone(),
            );
        }
        if !self.summary.version.is_empty() {
            let ver = match &self.summary.update_to {
                Some(to) => format!("{} -> {to}", self.summary.version),
                None => self.summary.version.clone(),
            };
            push_info(&mut items, "version", "Version", ver);
        }
        if self.summary.installed_size_bytes > 0 {
            push_info(
                &mut items,
                "installed-size",
                "Installed Size",
                format_bytes(self.summary.installed_size_bytes),
            );
        }
        if let Some(dl) = self.detail.as_ref().and_then(|d| d.download_size_bytes)
            && dl > 0
        {
            push_info(
                &mut items,
                "download-size",
                "Download Size",
                format_bytes(dl),
            );
        }
        if let Some(repo) = &self.summary.repository {
            push_info(&mut items, "repo", "Repository", repo.clone());
        }
        if let Some(detail) = &self.detail {
            if let Some(lic) = &detail.license {
                push_info(&mut items, "license", "License", lic.clone());
            }
            if let Some(maint) = &detail.maintainer {
                push_info(&mut items, "maintainer", "Maintainer", maint.clone());
            }
            if let Some(arch) = &detail.architecture {
                push_info(&mut items, "arch", "Architecture", arch.clone());
            }
        }
        if self.summary.installed {
            let reason = match self.summary.reason {
                InstallReason::Explicit => "Explicit",
                InstallReason::Dependency => "Dependency",
                InstallReason::Unknown => "Unknown",
            };
            push_info(&mut items, "reason", "Install Reason", reason.to_string());
        }
        if let Some(date) = self.detail.as_ref().and_then(|d| d.install_date.clone()) {
            push_info(&mut items, "install-date", "Install Date", date);
        }
        if self.summary.source == PackageSource::Xbps && self.summary.installed {
            push_info(
                &mut items,
                "held",
                "Held / Pinned",
                if self.summary.held { "Yes" } else { "No" }.to_string(),
            );
        }
        if let Some(detail) = &self.detail {
            for (ix, note) in detail.notes.iter().enumerate() {
                push_info(&mut items, &format!("note-{ix}"), "Note", note.clone());
            }
        }
        items
    }

    fn build_dep_items(
        &self,
        prefix: &str,
        deps: &[String],
        dep_source: PackageSource,
    ) -> Vec<Item> {
        deps.iter()
            .map(|dep| {
                let dep_name = dep.clone();
                let on_mutate = self.on_mutate.clone();
                let copy_name = dep.clone();
                let actions = ActionPanel::new()
                    .action(
                        Action::push(format!("Inspect {dep_name}"), move |cx| {
                            PackageDetailPage::from_name(
                                dep_source,
                                dep_name.clone(),
                                on_mutate.clone(),
                                cx,
                            )
                        })
                        .icon(IconName::ChevronRight),
                    )
                    .action(Action::copy(copy_name).title("Copy Name"));

                Item::new(format!("pkg-{prefix}-{dep}"), dep.clone())
                    .icon(IconName::Layers)
                    .accessory(Accessory::tag(dep_source.label()))
                    .actions(actions)
            })
            .collect()
    }
}

impl LauncherPage for PackageDetailPage {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let mut list = List::new()
            .title(self.summary.name.clone())
            .loading(self.loading || self.busy)
            .placeholder("Filter actions, info, or dependencies…")
            .empty(
                EmptyView::new("No matching details")
                    .description("Clear the filter to view all package details")
                    .icon(IconName::Layers),
            );

        let action_items = self.build_action_items(cx);
        if !action_items.is_empty() {
            list = list.section(Section::new(crate::language::text("Actions")).items(action_items));
        }

        let info_items = self.build_info_items();
        if !info_items.is_empty() {
            list = list.section(Section::new("Package Info").items(info_items));
        }

        if let Some(detail) = &self.detail {
            let dep_source = match self.summary.source {
                PackageSource::XbpsSrc => PackageSource::Xbps,
                other => other,
            };

            if !detail.required_by.is_empty() {
                let count = detail.required_by.len();
                list = list.section(
                    Section::new(format!("Required By ({count})"))
                        .subtitle("Enter to inspect")
                        .items(self.build_dep_items("rdep", &detail.required_by, dep_source)),
                );
            }

            if !detail.dependencies.is_empty() {
                let count = detail.dependencies.len();
                list = list.section(
                    Section::new(format!("Dependencies ({count})"))
                        .subtitle("Enter to inspect")
                        .items(self.build_dep_items("dep", &detail.dependencies, dep_source)),
                );
            }
        }

        list.into()
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme();
        let safety = self.current_safety();
        let s_color = safety_color(&safety);
        let s_label = safety_label(&safety);

        let version_text = if self.summary.version.is_empty() {
            if self.loading {
                "loading…".to_string()
            } else {
                String::new()
            }
        } else if let Some(to) = &self.summary.update_to {
            format!("{} -> {to}", self.summary.version)
        } else {
            self.summary.version.clone()
        };

        let size_text = if self.summary.installed_size_bytes > 0 {
            Some(format_bytes(self.summary.installed_size_bytes))
        } else {
            None
        };

        let mut meta_parts = Vec::new();
        if !version_text.is_empty() {
            meta_parts.push(version_text);
        }
        if let Some(sz) = size_text {
            meta_parts.push(sz);
        }
        if self.summary.held {
            meta_parts.push("Held".to_string());
        }
        let meta_line = meta_parts.join(" · ");

        Some(
            div()
                .p(Spacing::Medium.pixels())
                .child(
                    div()
                        .px(Spacing::Large.pixels())
                        .py(Spacing::Medium.pixels())
                        .bg(theme.colors.surface_background)
                        .border_1()
                        .border_color(theme.colors.border_variant)
                        .rounded(Radius::Large.pixels())
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(Spacing::Medium.pixels())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(Spacing::Small.pixels())
                                        .child(
                                            Icon::new(IconName::Layers)
                                                .size(IconSize::Small)
                                                .color(Color::Accent),
                                        )
                                        .child(
                                            Label::new(self.summary.name.clone())
                                                .size(TextSize::Default)
                                                .color(Color::Default),
                                        )
                                        .child(pill_badge(
                                            self.summary.source.label(),
                                            Color::Muted,
                                            theme.colors.element_background,
                                        )),
                                )
                                .child(pill_badge(
                                    s_label,
                                    s_color,
                                    theme.colors.element_background,
                                )),
                        )
                        .when(!meta_line.is_empty(), |el| {
                            el.child(
                                Label::new(meta_line)
                                    .size(TextSize::XSmall)
                                    .color(Color::Muted),
                            )
                        })
                        .child(
                            Label::new(safety.explanation())
                                .size(TextSize::XSmall)
                                .color(s_color),
                        )
                        .children(self.status_notice.as_ref().map(|(text, is_err)| {
                            Label::new(SharedString::from(text.clone()))
                                .size(TextSize::XSmall)
                                .color(if *is_err { Color::Error } else { Color::Accent })
                        })),
                )
                .into_any_element(),
        )
    }
}

pub(crate) fn safety_color(safety: &RemovalSafety) -> Color {
    match safety {
        RemovalSafety::ProtectedCore(_) => Color::Error,
        RemovalSafety::RequiredBy(_) => Color::Warning,
        RemovalSafety::Orphan | RemovalSafety::SafeToRemove => Color::Success,
        RemovalSafety::NotInstalled => Color::Muted,
    }
}

pub(crate) fn safety_label(safety: &RemovalSafety) -> String {
    match safety {
        RemovalSafety::ProtectedCore(_) => "Protected Core".to_string(),
        RemovalSafety::RequiredBy(deps) => format!("Required by {}", deps.len()),
        RemovalSafety::Orphan => "Orphan".to_string(),
        RemovalSafety::SafeToRemove => "Safe to remove".to_string(),
        RemovalSafety::NotInstalled => "Not installed".to_string(),
    }
}

fn pill_badge(text: impl Into<SharedString>, color: Color, bg: gpui::Hsla) -> AnyElement {
    div()
        .px(px(6.))
        .py(px(2.))
        .rounded(Radius::Small.pixels())
        .bg(bg)
        .child(Label::new(text).size(TextSize::XSmall).color(color))
        .into_any_element()
}
