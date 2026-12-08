//! System, Flatpak, AUR, local dev, and firmware update launcher module (`;upd`).

pub mod config;

use std::collections::BTreeMap;

use gpui::{Context, SharedString};
use services::snapshots::request_reboot;
use services::{PackageUpdate, UpdatesData};
use ui::{Color, IconName};

use self::config::UpdatesModuleConfig;
use super::config::settings_form::{self as rows};
use super::config::system;
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{Accessory, Content, Detail, Form, Item, List, Section};
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};
use crate::state::{AppState, watch};

pub fn descriptor(config: &UpdatesModuleConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "updates",
            prefix: config.prefix.clone().into(),
            name: "Updates",
            icon: IconName::Download,
            description: "Review and install pending OS, Flatpak, AUR, and firmware updates",
            default: false,
            in_help: true,
        },
        UpdatesModule::new,
    )
}

pub struct UpdatesModule {
    data: UpdatesData,
}

impl UpdatesModule {
    fn new(cx: &mut Context<Self>) -> Self {
        let sub = AppState::updates(cx).clone();
        let data = sub.get();
        watch(cx, sub.subscribe(), |this, data, cx| {
            this.data = data;
            cx.notify();
        });
        Self { data }
    }

    fn trigger_check(&self, cx: &mut Context<Self>) {
        let updates = AppState::updates(cx).clone();
        let metered = AppState::network(cx).get().metered;
        tokio::spawn(async move {
            updates.refresh(metered, true).await;
        });
    }

    fn trigger_upgrade(&self, select_all_first: bool, cx: &mut Context<Self>) {
        let updates = AppState::updates(cx).clone();
        if select_all_first {
            updates.select_all(true);
        }
        tokio::spawn(async move {
            updates.upgrade_selected().await;
        });
    }
}

impl LauncherPage for UpdatesModule {
    fn content(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        let q = query.trim().to_ascii_lowercase();
        let entity = cx.entity();
        let total = self.data.total_count();
        let selected = self.data.selected_count();

        let summary_title = if self.data.upgrading {
            "Upgrading system…".to_string()
        } else if self.data.checking {
            "Checking for updates…".to_string()
        } else if total == 0 {
            "System is up to date".to_string()
        } else {
            format!("{total} update(s) available ({selected} selected)")
        };

        let mut summary_sub = self
            .data
            .checked_at
            .as_deref()
            .map(|t| format!("Last checked at {t}"))
            .unwrap_or_else(|| "Not checked yet".into());
        if self.data.skipped_metered {
            summary_sub.push_str(" · Auto-check skipped on metered connection");
        }

        let summary_ent = entity.clone();
        let summary_data = self.data.clone();
        let summary_item = Item::new("upd-summary", summary_title)
            .subtitle(summary_sub)
            .icon(if self.data.reboot_required {
                IconName::RotateCcw
            } else {
                IconName::Download
            })
            .accessory(Accessory::tag(if total > 0 {
                format!("{selected}/{total}")
            } else {
                "0".into()
            }))
            .detail(Detail::new().form(move |form, cx| {
                render_overview_form(form, &summary_data, &summary_ent, cx);
            }))
            .actions(system::edit());

        let mut by_backend: BTreeMap<String, Vec<&PackageUpdate>> = BTreeMap::new();
        for u in &self.data.updates {
            if q.is_empty()
                || u.name.to_ascii_lowercase().contains(&q)
                || u.backend.to_ascii_lowercase().contains(&q)
            {
                by_backend.entry(u.backend.clone()).or_default().push(u);
            }
        }

        let mut pkg_items = Vec::new();
        for (backend, list) in by_backend {
            for pkg in list {
                let included = self
                    .data
                    .selected
                    .get(&(pkg.backend.clone(), pkg.name.clone()))
                    .copied()
                    .unwrap_or(true);
                let mark = if included { "[x]" } else { "[ ]" };
                let b_key = pkg.backend.clone();
                let n_key = pkg.name.clone();
                let pkg_clone = (*pkg).clone();
                let data_clone = self.data.clone();
                let ent_detail = entity.clone();

                let detail = Detail::new().form(move |form, cx| {
                    rows::title(
                        form,
                        &pkg_clone.name,
                        &format!("Backend: {}", pkg_clone.backend),
                    );
                    rows::info(
                        form,
                        "Version",
                        format!("{} -> {}", pkg_clone.from, pkg_clone.to),
                    );
                    rows::info(form, "Kind", pkg_clone.kind.clone());
                    let toggle_backend = pkg_clone.backend.clone();
                    let toggle_name = pkg_clone.name.clone();
                    rows::toggle(
                        form,
                        format!("inc-{}-{}", toggle_backend, toggle_name),
                        "Include in upgrade",
                        "Toggle whether this package is included when installing selected updates",
                        included,
                        move |_, cx| {
                            AppState::updates(cx).toggle_selected(&toggle_backend, &toggle_name);
                        },
                        cx,
                    );
                    render_overview_form(form, &data_clone, &ent_detail, cx);
                });

                let actions = ActionPanel::new()
                    .action(
                        Action::new("Toggle Selected", move |_, cx| {
                            AppState::updates(cx).toggle_selected(&b_key, &n_key);
                            Outcome::Stay
                        })
                        .icon(IconName::Check),
                    )
                    .action(
                        Action::new("Details & Log", |_, _| Outcome::FocusDetail)
                            .icon(IconName::ChevronRight)
                            .shortcut("ctrl-o"),
                    );

                pkg_items.push(
                    Item::new(
                        format!("upd-{backend}-{}", pkg.name),
                        format!("{mark} {}", pkg.name),
                    )
                    .subtitle(format!("{} -> {}", pkg.from, pkg.to))
                    .icon(IconName::Download)
                    .accessory(Accessory::tag(backend.clone()))
                    .detail(detail)
                    .actions(actions),
                );
            }
        }

        List::new()
            .show_detail(true)
            .placeholder("Filter packages or backends…")
            .section(Section::new("Status").item(summary_item))
            .section(
                Section::new("Pending Updates")
                    .subtitle(total.to_string())
                    .items(pkg_items),
            )
            .into()
    }
}

fn render_overview_form(
    form: &mut Form,
    data: &UpdatesData,
    entity: &gpui::Entity<UpdatesModule>,
    cx: &gpui::App,
) {
    let selected = data.selected_count();
    let total = data.total_count();

    if data.reboot_required {
        rows::action(
            form,
            "Reboot System",
            "Kernel, glibc, Mesa, or WM was updated — reboot to apply",
            |_, _| {
                std::thread::spawn(|| {
                    let _ = request_reboot();
                });
                Outcome::Close
            },
            cx,
        );
    }

    if total > 0 && !data.upgrading {
        let ent = entity.clone();
        rows::action(
            form,
            "Install Selected Updates",
            "Create pre/post Btrfs snapshots and upgrade selected backends",
            move |_, cx| {
                ent.update(cx, |m, cx| m.trigger_upgrade(false, cx));
                Outcome::Stay
            },
            cx,
        );

        let ent_all = entity.clone();
        rows::action(
            form,
            "Update All",
            "Run full `conchy-update` procedure (snapshots + upgrade + migrations)",
            move |_, cx| {
                ent_all.update(cx, |m, cx| m.trigger_upgrade(true, cx));
                Outcome::Stay
            },
            cx,
        );
    }

    if !data.checking && !data.upgrading {
        let ent_chk = entity.clone();
        rows::action(
            form,
            "Check for Updates",
            "Refresh repositories and check all available backends (ignores metered warning)",
            move |_, cx| {
                ent_chk.update(cx, |m, cx| m.trigger_check(cx));
                Outcome::Stay
            },
            cx,
        );
    }

    if selected == 0 && total > 0 {
        rows::note(form, "No packages selected.", Color::Muted);
    }
    if let Some(err) = &data.last_error {
        rows::note(form, SharedString::from(err.clone()), Color::Error);
    }
    if !data.log_lines.is_empty() {
        rows::heading(form, "Upgrade Log");
        let start = data.log_lines.len().saturating_sub(20);
        for line in &data.log_lines[start..] {
            rows::note(form, SharedString::from(line.clone()), Color::Muted);
        }
    }
}
