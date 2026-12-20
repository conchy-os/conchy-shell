//! Btrfs snapshot browser and rollback module (`;snap`).

pub mod config;

use gpui::{Context, SharedString};
use services::snapshots::{
    SnapshotItem, create_snapshot, delete_snapshot, diff_snapshots, list_snapshots, request_reboot,
    restore_snapshot_file, rollback_snapshot,
};
use ui::{Color, IconName};

use self::config::SnapshotsConfig;
use super::config::prompt_page::PromptPage;
use super::config::settings_form::{self as rows};
use super::config::system;
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{Accessory, Content, Detail, Form, Item, List, Section};
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};

pub fn descriptor(config: &SnapshotsConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "snapshots",
            prefix: config.prefix.clone().into(),
            name: "Snapshots",
            icon: IconName::Camera,
            description: "Browse, compare, restore files, and rollback Btrfs snapshots",
            default: false,
            in_help: true,
        },
        SnapshotsModule::new,
    )
}

pub struct SnapshotsModule {
    snapshots: Vec<SnapshotItem>,
    loading: bool,
    busy: bool,
    diff_for: Option<u64>,
    diff_output: Option<String>,
    status_notice: Option<(String, bool)>,
    rolled_back_pending_reboot: bool,
}

impl SnapshotsModule {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            snapshots: Vec::new(),
            loading: true,
            busy: false,
            diff_for: None,
            diff_output: None,
            status_notice: None,
            rolled_back_pending_reboot: false,
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_executor()
                .spawn(async move { list_snapshots() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.snapshots = items;
                this.loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn run_bg_op<F>(&mut self, op: F, clear_on_success: bool, cx: &mut Context<Self>)
    where
        F: FnOnce() -> anyhow::Result<String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_notice = Some(("Working…".into(), false));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { op() }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(msg) => {
                        if clear_on_success {
                            this.rolled_back_pending_reboot = true;
                        }
                        let shown = if msg.is_empty() {
                            "Operation completed.".into()
                        } else {
                            msg
                        };
                        this.status_notice = Some((shown, false));
                        this.reload(cx);
                    }
                    Err(e) => {
                        this.status_notice = Some((format!("{e:#}"), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_diff(&mut self, a: u64, b: u64, cx: &mut Context<Self>) {
        self.diff_for = Some(b);
        self.diff_output = Some("Loading diff…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { diff_snapshots(a, b) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.diff_output = Some(match res {
                    Ok(text) => text,
                    Err(e) => format!("Error: {e:#}"),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl LauncherPage for SnapshotsModule {
    fn content(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        let q = query.trim().to_ascii_lowercase();
        let entity = cx.entity();

        let create_entity = entity.clone();
        let create_item = Item::new("snap-create", "Create manual snapshot…")
            .subtitle("Capture current @ root state before changes")
            .icon(IconName::Camera)
            .detail(Detail::new().form(move |form, cx| {
                rows::title(
                    form,
                    "Create Manual Snapshot",
                    "Takes a single Btrfs snapshot of / via conchy-pkg-helper",
                );
                let ent = create_entity.clone();
                rows::action(
                    form,
                    "New Snapshot…",
                    "Prompt for snapshot description",
                    move |_, cx| {
                        let ent = ent.clone();
                        PromptPage::ask(
                            cx,
                            "Snapshot description",
                            "e.g. before kernel test",
                            "Create",
                            "manual".to_string(),
                            |s| {
                                if s.trim().is_empty() {
                                    Err("Description required".into())
                                } else {
                                    Ok(())
                                }
                            },
                            move |desc, cx| {
                                ent.update(cx, |this, cx| {
                                    this.run_bg_op(move || create_snapshot(&desc), false, cx);
                                });
                                Outcome::Pop
                            },
                        )
                    },
                    cx,
                );
                let this = create_entity.read(cx);
                if let Some((text, is_err)) = &this.status_notice {
                    rows::note(
                        form,
                        text.clone(),
                        if *is_err { Color::Error } else { Color::Muted },
                    );
                }
            }))
            .actions(system::edit());

        let filtered: Vec<&SnapshotItem> = self
            .snapshots
            .iter()
            .filter(|s| {
                q.is_empty()
                    || s.number.to_string().contains(&q)
                    || s.description.to_ascii_lowercase().contains(&q)
                    || s.snap_type.to_ascii_lowercase().contains(&q)
            })
            .collect();

        let mut snap_items = Vec::with_capacity(filtered.len());
        for (ix, snap) in filtered.iter().enumerate() {
            let id = snap.number;
            let pre_target = snap
                .pre_number
                .or_else(|| filtered.get(ix + 1).map(|prev| prev.number))
                .unwrap_or(id);
            let title = if snap.description.is_empty() {
                format!("#{id} ({})", snap.snap_type)
            } else {
                format!("#{id} · {}", snap.description)
            };
            let mut subtitle = snap.date.clone();
            if let Some(paired) = &snap.paired_summary {
                if !subtitle.is_empty() {
                    subtitle.push_str(" · ");
                }
                subtitle.push_str(paired);
            }

            let snap_clone = (*snap).clone();
            let detail_ent = entity.clone();
            let diff_range_a = pre_target;

            let detail = Detail::new().form(move |form, cx| {
                render_snapshot_form(form, &snap_clone, diff_range_a, &detail_ent, cx);
            });

            let refresh_ent = entity.clone();
            let actions = ActionPanel::new()
                .action(
                    Action::new(crate::language::text("Manage"), |_, _| Outcome::FocusDetail)
                        .icon(IconName::ChevronRight),
                )
                .action(
                    Action::new(crate::language::text("Refresh"), move |_, cx| {
                        refresh_ent.update(cx, |m, cx| m.reload(cx));
                        Outcome::Stay
                    })
                    .icon(IconName::Refresh)
                    .shortcut("ctrl-r"),
                );

            snap_items.push(
                Item::new(format!("snap-{id}"), title)
                    .subtitle(subtitle)
                    .icon(IconName::History)
                    .accessory(Accessory::tag(snap.snap_type.clone()))
                    .detail(detail)
                    .actions(actions),
            );
        }

        let count_tag = if self.loading {
            "loading…".to_string()
        } else {
            self.snapshots.len().to_string()
        };

        List::new()
            .show_detail(true)
            .placeholder("Filter snapshots…")
            .section(Section::new(crate::language::text("Actions")).item(create_item))
            .section(
                Section::new("Root Snapshots")
                    .subtitle(count_tag)
                    .items(snap_items),
            )
            .into()
    }
}

fn render_snapshot_form(
    form: &mut Form,
    snap: &SnapshotItem,
    diff_a: u64,
    entity: &gpui::Entity<SnapshotsModule>,
    cx: &gpui::App,
) {
    let id = snap.number;
    let this = entity.read(cx);

    rows::title(
        form,
        &format!("Snapshot #{id}"),
        &if snap.description.is_empty() {
            snap.snap_type.clone()
        } else {
            snap.description.clone()
        },
    );
    rows::info(form, "Type", snap.snap_type.clone());
    rows::info(form, "Date", snap.date.clone());
    if let Some(paired) = &snap.paired_summary {
        rows::info(form, "Update Pair", paired.clone());
    }

    if this.rolled_back_pending_reboot {
        rows::action(
            form,
            "Reboot Into Restored System",
            "Restart computer now via elogind",
            |_, _| {
                std::thread::spawn(|| {
                    let _ = request_reboot();
                });
                Outcome::Close
            },
            cx,
        );
    }

    let ent_diff = entity.clone();
    rows::action(
        form,
        "Compare Changes",
        "Show files modified since paired/previous snapshot",
        move |_, cx| {
            ent_diff.update(cx, |m, cx| m.load_diff(diff_a, id, cx));
            Outcome::Stay
        },
        cx,
    );

    let ent_file = entity.clone();
    rows::action(
        form,
        "Restore Single File…",
        "Copy one file from this snapshot into /",
        move |_, cx| {
            let ent = ent_file.clone();
            PromptPage::ask(
                cx,
                "Path to restore",
                "/etc/example.conf",
                "Restore",
                "/etc/".to_string(),
                |p| {
                    if p.starts_with('/') && !p.contains("..") {
                        Ok(())
                    } else {
                        Err("Must be an absolute path without '..'".into())
                    }
                },
                move |path, cx| {
                    ent.update(cx, |m, cx| {
                        m.run_bg_op(move || restore_snapshot_file(id, &path), false, cx);
                    });
                    Outcome::Pop
                },
            )
        },
        cx,
    );

    let ent_rb = entity.clone();
    rows::action(
        form,
        "Rollback System to This Snapshot",
        "Replaces @ with a snapshot clone and updates Limine bootloader",
        move |_, cx| {
            ent_rb.update(cx, |m, cx| {
                m.run_bg_op(move || rollback_snapshot(id), true, cx);
            });
            Outcome::Stay
        },
        cx,
    );

    let ent_del = entity.clone();
    rows::action(
        form,
        "Delete Snapshot",
        "Permanently remove this Btrfs snapshot",
        move |_, cx| {
            ent_del.update(cx, |m, cx| {
                m.run_bg_op(move || delete_snapshot(id), false, cx);
            });
            Outcome::Stay
        },
        cx,
    );

    if let Some((text, is_err)) = &this.status_notice {
        rows::note(
            form,
            SharedString::from(text.clone()),
            if *is_err {
                Color::Error
            } else {
                Color::Success
            },
        );
    }

    if this.diff_for == Some(id)
        && let Some(diff) = &this.diff_output
    {
        rows::heading(form, "Changed Files");
        for line in diff.lines().take(25) {
            rows::note(form, SharedString::from(line.to_string()), Color::Muted);
        }
    }
}
