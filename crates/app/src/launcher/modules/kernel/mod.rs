//! Graphical Kernel & `sched_ext` (`scx`) Scheduler Manager launcher module (`;kernel`).
//!
//! Switch, install, update, and clean Linux kernels, manage Limine default/pinned
//! boot kernels, control `sched_ext` schedulers, and inspect `/proc/cmdline` parameters.

pub mod config;
pub mod pages;

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{AnyElement, Context, MouseButton, Window, div, prelude::*, px};
use services::kernels::{
    AvailableKernel, BootSpaceInfo, InstalledKernel, KernelOverview, KernelParam, SchedExtState,
    ScxMode, ScxSchedulerInfo, collect_kernel_overview, install_scx_tools, purge_old_kernels,
    switch_scx_scheduler,
};
use services::packages::format_bytes;
use ui::{
    ActiveTheme, Color, Icon, IconName, IconSize, Label, LabelCommon, Radius, Spacing, TextSize,
};

use self::config::KernelModuleConfig;
use self::pages::{AvailableKernelPage, InstalledKernelPage, OnMutate, ScxModePage};
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{
    Accessory, Content, Detail, EmptyView, Item, List, Metadata, Section,
};
use crate::launcher::modules::config::prompt_page::PromptPage;
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};

const BOOT_LOW_SPACE_BYTES: u64 = 150 * 1024 * 1024;

const PARAM_CATEGORY_ORDER: &[&str] = &[
    "Boot",
    "Graphics",
    "Input",
    "Security / LUKS",
    "Scheduler",
    "Other",
];

pub fn descriptor(config: &KernelModuleConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "kernel",
            prefix: config.prefix.clone().into(),
            name: "Kernel",
            icon: IconName::Cpu,
            description: "Switch, install, update, and clean Linux kernels & sched_ext (scx) schedulers",
            default: false,
            in_help: true,
        },
        KernelModule::new,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelView {
    Installed,
    Available,
    Schedulers,
    Parameters,
}

impl KernelView {
    fn label(self) -> &'static str {
        match self {
            Self::Installed => "Installed",
            Self::Available => "Available",
            Self::Schedulers => "Schedulers (scx)",
            Self::Parameters => "Parameters",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlobalActionKind {
    Refresh,
    InstalledView,
    AvailableView,
    SchedulersView,
    ParametersView,
}

const GLOBAL_ACTION_SPECS: &[(GlobalActionKind, &str, IconName, &str)] = &[
    (
        GlobalActionKind::Refresh,
        "Refresh",
        IconName::Refresh,
        "ctrl-r",
    ),
    (
        GlobalActionKind::InstalledView,
        "Installed View",
        IconName::Cpu,
        "ctrl-1",
    ),
    (
        GlobalActionKind::AvailableView,
        "Available View",
        IconName::Download,
        "ctrl-2",
    ),
    (
        GlobalActionKind::SchedulersView,
        "Schedulers (scx) View",
        IconName::Sliders,
        "ctrl-3",
    ),
    (
        GlobalActionKind::ParametersView,
        "Parameters View",
        IconName::Terminal,
        "ctrl-4",
    ),
];

fn empty_overview() -> KernelOverview {
    KernelOverview {
        running_version: String::new(),
        default_boot_version: None,
        pinned_version: None,
        preempt_mode: None,
        boot_space: None,
        sched_ext: SchedExtState {
            supported: false,
            state: "loading".to_string(),
            active_ops: None,
            scx_installed: false,
            scx_loader_installed: false,
            schedulers: Vec::new(),
        },
        installed: Vec::new(),
        available: Vec::new(),
        params: Vec::new(),
        is_void: false,
    }
}

pub struct KernelModule {
    view: KernelView,
    overview: KernelOverview,
    loading: bool,
    busy: bool,
    status_notice: Option<(String, bool)>,
}

impl KernelModule {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            view: KernelView::Installed,
            overview: empty_overview(),
            loading: true,
            busy: false,
            status_notice: None,
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.spawn(async move |this, cx| {
            let overview = cx
                .background_executor()
                .spawn(async move { collect_kernel_overview() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.overview = overview;
                this.loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn on_mutate_callback(&self, cx: &Context<Self>) -> OnMutate {
        let weak = cx.weak_entity();
        Rc::new(move |cx| {
            let _ = weak.update(cx, |this, cx| {
                this.reload(cx);
            });
        })
    }

    fn set_view(&mut self, view: KernelView, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            cx.notify();
        }
    }

    fn run_bg_op<F>(&mut self, label: &str, fallback: &'static str, op: F, cx: &mut Context<Self>)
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
                            .unwrap_or_else(|| fallback.to_string());
                        this.status_notice = Some((shown, false));
                        this.reload(cx);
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

    fn prompt_purge_old_kernels(&self, cx: &Context<Self>) -> Action {
        let weak = cx.weak_entity();
        let running = self.overview.running_version.clone();
        Action::new("Purge Old Kernels (vkpurge)", move |_, cx| {
            let page = weak.clone();
            let running_label = if running.is_empty() {
                "the running kernel".to_string()
            } else {
                running.clone()
            };
            PromptPage::ask(
                cx,
                "Confirm purging old kernels",
                format!(
                    "Runs `vkpurge rm all` (keeps {running_label}) and re-syncs Limine — type 'purge' to confirm"
                ),
                "Purge Old Kernels",
                String::new(),
                |input| {
                    if input.trim().eq_ignore_ascii_case("purge") {
                        Ok(())
                    } else {
                        Err("Type 'purge' to confirm removing old kernels".to_string())
                    }
                },
                move |_, cx| {
                    let _ = page.update(cx, |this, cx| {
                        this.run_bg_op(
                            "Purging old kernels (vkpurge)",
                            "Old kernels purged and Limine synced.",
                            purge_old_kernels,
                            cx,
                        );
                    });
                    Outcome::Pop
                },
            )
        })
        .icon(IconName::Trash)
        .destructive()
    }

    fn global_actions(&self, cx: &Context<Self>) -> Vec<Action> {
        let mut actions: Vec<Action> = GLOBAL_ACTION_SPECS
            .iter()
            .map(|&(kind, title, icon, shortcut)| {
                Action::listener(title, cx, move |this, _, cx| {
                    match kind {
                        GlobalActionKind::Refresh => this.reload(cx),
                        GlobalActionKind::InstalledView => {
                            this.set_view(KernelView::Installed, cx);
                        }
                        GlobalActionKind::AvailableView => {
                            this.set_view(KernelView::Available, cx);
                        }
                        GlobalActionKind::SchedulersView => {
                            this.set_view(KernelView::Schedulers, cx);
                        }
                        GlobalActionKind::ParametersView => {
                            this.set_view(KernelView::Parameters, cx);
                        }
                    }
                    Outcome::Stay
                })
                .icon(icon)
                .shortcut(shortcut)
            })
            .collect();

        if self.view == KernelView::Installed
            && self.overview.is_void
            && self.overview.installed.len() > 1
        {
            actions.push(self.prompt_purge_old_kernels(cx));
        }

        actions
    }

    fn attach_global_actions(&self, panel: ActionPanel, cx: &Context<Self>) -> ActionPanel {
        panel.section("Kernel", self.global_actions(cx))
    }

    fn render_installed(&self, query: &str, cx: &Context<Self>) -> Content {
        let filtered = filter_installed_kernels(&self.overview.installed, query);
        let running_ver = self.overview.running_version.clone();
        let is_void = self.overview.is_void;

        let items: Vec<Item> = filtered
            .iter()
            .map(|k| {
                let k_for_push = (*k).clone();
                let running_for_push = running_ver.clone();
                let on_mutate = self.on_mutate_callback(cx);
                let actions = self.attach_global_actions(
                    ActionPanel::new()
                        .action(
                            Action::push("Manage Kernel", move |cx| {
                                InstalledKernelPage::new(
                                    k_for_push.clone(),
                                    running_for_push.clone(),
                                    is_void,
                                    Some(on_mutate.clone()),
                                    cx,
                                )
                            })
                            .icon(IconName::ChevronRight),
                        )
                        .action(Action::copy(k.version.clone()).title("Copy Version")),
                    cx,
                );

                let subtitle = match &k.package_name {
                    Some(pkg) => pkg.clone(),
                    None => "/boot/vmlinuz".to_string(),
                };

                let mut item = Item::new(installed_kernel_item_id(k), k.version.clone())
                    .subtitle(subtitle)
                    .icon(IconName::Cpu);

                if k.running {
                    item = item.accessory(Accessory::tag("Running").color(Color::Success));
                }
                if k.default_boot {
                    item = item.accessory(Accessory::tag("Default").color(Color::Accent));
                }
                if k.pinned {
                    item = item.accessory(Accessory::tag("Pinned").color(Color::Warning));
                }
                if !k.has_headers {
                    item = item.accessory(Accessory::tag("No Headers").color(Color::Warning));
                }
                if !k.initramfs_present {
                    item = item.accessory(Accessory::tag("No Initramfs").color(Color::Error));
                }
                if k.boot_size_bytes > 0 {
                    item = item.accessory(Accessory::text(format_bytes(k.boot_size_bytes)));
                }

                item.detail(installed_kernel_detail(k)).actions(actions)
            })
            .collect();

        let empty = if self.loading {
            EmptyView::new("Inspecting installed kernels…").icon(IconName::LoaderCircle)
        } else {
            EmptyView::new("No matching installed kernels")
                .description("Clear the filter or switch to Available (Ctrl+2) to install a kernel")
                .icon(IconName::Cpu)
        };

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(self.loading || self.busy)
            .placeholder("Filter installed kernels by version or package…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(empty);

        if !items.is_empty() {
            list = list.section(
                Section::new("Installed Kernels")
                    .subtitle(items.len().to_string())
                    .items(items),
            );
        }

        if self.overview.is_void && self.overview.installed.len() > 1 {
            let q = query.trim().to_ascii_lowercase();
            let purge_matches = q.is_empty()
                || "purge old kernels vkpurge clean boot".contains(&q)
                || q.contains("purge")
                || q.contains("vkpurge");
            if purge_matches {
                let purge_item = Item::new("kern-act-vkpurge", "Purge Old Kernels (vkpurge)")
                    .subtitle(format!(
                        "Remove old kernels via `vkpurge rm all` (keeps running kernel {}) and sync Limine",
                        self.overview.running_version
                    ))
                    .icon(IconName::Trash)
                    .accessory(Accessory::tag("Cleanup").color(Color::Warning))
                    .detail(
                        Detail::new()
                            .markdown(
                                "## Purge Old Kernels (vkpurge)\n\nRemoves superseded Void Linux kernel images, initramfs files, and modules from `/boot` and `/usr/lib/modules`, then re-syncs Limine.\n\n> The currently running kernel is always preserved. Confirmation is required.",
                            )
                            .metadata(Metadata::label(
                                "Installed Kernels",
                                self.overview.installed.len().to_string(),
                            )),
                    )
                    .actions(self.attach_global_actions(
                        ActionPanel::new().action(self.prompt_purge_old_kernels(cx)),
                        cx,
                    ));
                list = list.section(Section::new("Maintenance").items(vec![purge_item]));
            }
        }

        list.into()
    }

    fn render_available(&self, query: &str, cx: &Context<Self>) -> Content {
        let filtered = filter_available_kernels(&self.overview.available, query);

        let items: Vec<Item> = filtered
            .iter()
            .map(|k| {
                let k_for_push = (*k).clone();
                let on_mutate = self.on_mutate_callback(cx);
                let actions = self.attach_global_actions(
                    ActionPanel::new()
                        .action(
                            Action::push("Install / Update Options", move |cx| {
                                AvailableKernelPage::new(
                                    k_for_push.clone(),
                                    Some(on_mutate.clone()),
                                    cx,
                                )
                            })
                            .icon(IconName::ChevronRight),
                        )
                        .action(Action::copy(k.package.clone()).title("Copy Package Name")),
                    cx,
                );

                let subtitle = if k.description.is_empty() {
                    k.version.clone()
                } else {
                    format!("{} · {}", k.version, k.description)
                };

                let mut item = Item::new(available_kernel_item_id(k), k.package.clone())
                    .subtitle(subtitle)
                    .icon(IconName::Download);

                if k.installed {
                    item = item.accessory(Accessory::tag("Installed").color(Color::Success));
                } else {
                    item = item.accessory(Accessory::tag("Available").color(Color::Muted));
                }
                if k.sched_ext_hint == Some(true) {
                    item = item.accessory(Accessory::tag("sched_ext").color(Color::Success));
                }

                item.detail(available_kernel_detail(k)).actions(actions)
            })
            .collect();

        let empty = if self.loading {
            EmptyView::new("Querying available kernel packages…").icon(IconName::LoaderCircle)
        } else {
            EmptyView::new("No matching available kernels")
                .description("Try a broader query or press Ctrl+R to refresh repositories")
                .icon(IconName::Download)
        };

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(self.loading || self.busy)
            .placeholder("Filter available kernel packages (e.g. mainline, lts, 7.3)…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(empty);

        if !items.is_empty() {
            list = list.section(
                Section::new("Available Kernel Packages")
                    .subtitle(items.len().to_string())
                    .items(items),
            );
        }

        list.into()
    }

    fn render_schedulers(&self, query: &str, cx: &Context<Self>) -> Content {
        let scx = &self.overview.sched_ext;
        let mut status_items = Vec::new();

        if !self.loading && !scx.supported {
            status_items.push(
                Item::new(
                    "kern-scx-unsupported",
                    "Switch to Available -> linux-mainline (7.3+)",
                )
                .subtitle(
                    "Current kernel lacks CONFIG_SCHED_CLASS_EXT — install a sched_ext-capable kernel to use scx schedulers",
                )
                .icon(IconName::Warning)
                .accessory(Accessory::tag("Unsupported").color(Color::Warning))
                .detail(
                    Detail::new()
                        .markdown(
                            "## sched_ext Not Enabled\n\n`/sys/kernel/sched_ext` was not detected on the running kernel. Standard `EEVDF` scheduling is active.\n\nPress **Enter** to jump to the **Available** tab and install `linux-mainline` (7.3+) or another `sched_ext`-enabled kernel.",
                        )
                        .metadata(Metadata::label("Running Kernel", self.overview.running_version.clone()))
                        .metadata(Metadata::label("sched_ext State", scx.state.clone())),
                )
                .actions(self.attach_global_actions(
                    ActionPanel::new().action(
                        Action::listener(
                            "Switch to Available -> linux-mainline (7.3+)",
                            cx,
                            |this, _, cx| {
                                this.set_view(KernelView::Available, cx);
                                Outcome::Stay
                            },
                        )
                        .icon(IconName::Download),
                    ),
                    cx,
                )),
            );
        } else if !self.loading && scx.supported && !scx.scx_installed {
            let (title, subtitle, md, bg_label, bg_done) = if self.overview.is_void {
                (
                    "Install scx & scx-loader",
                    "Kernel supports sched_ext — install scx schedulers and scx-loader to switch live",
                    "## Install scx & scx-loader\n\nYour running kernel supports `CONFIG_SCHED_CLASS_EXT`, but `scx` / `scxctl` binaries were not found on `PATH`.\n\nPress **Enter** to install `scx` and `scx-loader`.",
                    "Installing scx & scx-loader",
                    "Installed scx and scx-loader.",
                )
            } else {
                (
                    "Install scx-scheds & scx-tools",
                    "Kernel supports sched_ext — install scx-scheds and scx-tools via Pacman to switch live",
                    "## Install scx-scheds & scx-tools\n\nYour running kernel supports `CONFIG_SCHED_CLASS_EXT`, but `scx` / `scxctl` binaries were not found on `PATH`.\n\nPress **Enter** to install `scx-scheds` and `scx-tools`.",
                    "Installing scx-scheds & scx-tools",
                    "Installed scx-scheds and scx-tools.",
                )
            };
            status_items.push(
                Item::new("kern-scx-install-tools", title)
                    .subtitle(subtitle)
                    .icon(IconName::Plus)
                    .accessory(Accessory::tag("Install").color(Color::Accent))
                    .detail(
                        Detail::new()
                            .markdown(md)
                            .metadata(Metadata::label("sched_ext State", scx.state.clone())),
                    )
                    .actions(
                        self.attach_global_actions(
                            ActionPanel::new().action(
                                Action::listener(title, cx, move |this, _, cx| {
                                    this.run_bg_op(bg_label, bg_done, install_scx_tools, cx);
                                    Outcome::Stay
                                })
                                .icon(IconName::Plus),
                            ),
                            cx,
                        ),
                    ),
            );
        }

        let filtered = filter_schedulers(&scx.schedulers, query);
        let sched_items: Vec<Item> = filtered
            .iter()
            .map(|sched| {
                let is_eevdf = sched.id == "eevdf";
                let primary_action = if is_eevdf {
                    Action::listener("Switch to EEVDF (Default)", cx, |this, _, cx| {
                        this.run_bg_op(
                            "Switching back to EEVDF (Default)",
                            "Switched to default EEVDF scheduler.",
                            || switch_scx_scheduler("eevdf", ScxMode::Auto),
                            cx,
                        );
                        Outcome::Stay
                    })
                    .icon(IconName::Check)
                } else {
                    let sched_for_push = (*sched).clone();
                    let on_mutate = self.on_mutate_callback(cx);
                    Action::push("Choose Mode & Apply", move |cx| {
                        ScxModePage::new(sched_for_push.clone(), Some(on_mutate.clone()), cx)
                    })
                    .icon(IconName::ChevronRight)
                };

                let actions = self.attach_global_actions(
                    ActionPanel::new()
                        .action(primary_action)
                        .action(Action::copy(sched.id.clone()).title("Copy Scheduler ID")),
                    cx,
                );

                let (badge, color) = if sched.active {
                    ("Active", Color::Success)
                } else if sched.installed {
                    ("Installed", Color::Accent)
                } else {
                    ("Not Installed", Color::Muted)
                };

                Item::new(scheduler_item_id(sched), sched.name.clone())
                    .subtitle(sched.description.clone())
                    .icon(if is_eevdf {
                        IconName::Cpu
                    } else {
                        IconName::Sliders
                    })
                    .accessory(Accessory::tag(badge).color(color))
                    .detail(scheduler_detail(sched, scx))
                    .actions(actions)
            })
            .collect();

        let empty = if self.loading {
            EmptyView::new("Inspecting sched_ext schedulers…").icon(IconName::LoaderCircle)
        } else {
            EmptyView::new("No matching schedulers")
                .description("Clear the filter to see EEVDF and sched_ext (scx) schedulers")
                .icon(IconName::Sliders)
        };

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(self.loading || self.busy)
            .placeholder("Filter schedulers (eevdf, lavd, bpfland, flash, rusty, cosmos)…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(empty);

        if !status_items.is_empty() {
            list = list.section(Section::new("Setup").items(status_items));
        }

        if !sched_items.is_empty() {
            list = list.section(
                Section::new("Schedulers")
                    .subtitle(sched_items.len().to_string())
                    .items(sched_items),
            );
        }

        list.into()
    }

    fn render_parameters(&self, query: &str, cx: &Context<Self>) -> Content {
        let q = query.trim().to_ascii_lowercase();
        let mut preempt_items = Vec::new();
        if let Some(mode) = &self.overview.preempt_mode {
            let matches_preempt = q.is_empty()
                || "preempt_dynamic preemption".contains(&q)
                || mode.to_ascii_lowercase().contains(&q);
            if matches_preempt {
                let copy_val = format!("preempt={mode}");
                preempt_items.push(
                    Item::new("kern-param-preempt-mode", format!("PREEMPT_DYNAMIC: {mode}"))
                        .subtitle("Active kernel preemption model")
                        .icon(IconName::Sliders)
                        .accessory(Accessory::tag("Scheduler").color(Color::Accent))
                        .detail(
                            Detail::new()
                                .markdown(format!(
                                    "## Preemption Model\n\nActive preemption mode: `{mode}`\n\nDetected from `/sys/kernel/debug/sched/preempt`, `/proc/cmdline`, or `uname -v`."
                                ))
                                .metadata(Metadata::label("Mode", mode.clone())),
                        )
                        .actions(self.attach_global_actions(
                            ActionPanel::new()
                                .action(Action::copy(copy_val).title("Copy Flag")),
                            cx,
                        )),
                );
            }
        }

        let filtered_params = filter_params(&self.overview.params, query);
        let mut grouped: BTreeMap<&str, Vec<(usize, &KernelParam)>> = BTreeMap::new();
        for (idx, param) in filtered_params {
            grouped
                .entry(param.category.as_str())
                .or_default()
                .push((idx, param));
        }

        let empty = if self.loading {
            EmptyView::new("Reading /proc/cmdline…").icon(IconName::LoaderCircle)
        } else {
            EmptyView::new("No matching boot parameters")
                .description("Clear the filter to view all /proc/cmdline kernel flags")
                .icon(IconName::Terminal)
        };

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(self.loading || self.busy)
            .placeholder("Filter /proc/cmdline parameters by flag, value, or category…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(empty);

        if !preempt_items.is_empty() {
            list = list.section(Section::new("Preemption").items(preempt_items));
        }

        for &cat in PARAM_CATEGORY_ORDER {
            if let Some(entries) = grouped.remove(cat) {
                let items = self.build_param_items(entries, cx);
                if !items.is_empty() {
                    list = list.section(
                        Section::new(cat)
                            .subtitle(items.len().to_string())
                            .items(items),
                    );
                }
            }
        }
        for (cat, entries) in grouped {
            let items = self.build_param_items(entries, cx);
            if !items.is_empty() {
                list = list.section(
                    Section::new(cat)
                        .subtitle(items.len().to_string())
                        .items(items),
                );
            }
        }

        list.into()
    }

    fn build_param_items(
        &self,
        entries: Vec<(usize, &KernelParam)>,
        cx: &Context<Self>,
    ) -> Vec<Item> {
        entries
            .into_iter()
            .map(|(idx, param)| {
                let subtitle = match &param.value {
                    Some(v) => format!("= {v}"),
                    None => "Boolean boot flag".to_string(),
                };
                Item::new(param_item_id(idx, param), param.key.clone())
                    .subtitle(subtitle)
                    .icon(IconName::Terminal)
                    .accessory(
                        Accessory::tag(param.category.clone())
                            .color(param_category_color(&param.category)),
                    )
                    .detail(param_detail(param))
                    .actions(
                        self.attach_global_actions(
                            ActionPanel::new()
                                .action(Action::copy(param.raw.clone()).title("Copy Flag")),
                            cx,
                        ),
                    )
            })
            .collect()
    }
}

impl LauncherPage for KernelModule {
    fn content(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        match self.view {
            KernelView::Installed => self.render_installed(query, cx),
            KernelView::Available => self.render_available(query, cx),
            KernelView::Schedulers => self.render_schedulers(query, cx),
            KernelView::Parameters => self.render_parameters(query, cx),
        }
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let colors = cx.theme().colors();
        let installed_count = self.overview.installed.len();
        let available_count = self.overview.available.len();
        let params_count = self.overview.params.len();

        let tabs = [
            (
                KernelView::Installed,
                format!("{} ({installed_count})", KernelView::Installed.label()),
            ),
            (
                KernelView::Available,
                format!("{} ({available_count})", KernelView::Available.label()),
            ),
            (
                KernelView::Schedulers,
                KernelView::Schedulers.label().to_string(),
            ),
            (
                KernelView::Parameters,
                format!("{} ({params_count})", KernelView::Parameters.label()),
            ),
        ];

        let mut tab_row_left = div().flex().items_center().gap(Spacing::XSmall.pixels());
        for (idx, (tab, label)) in tabs.into_iter().enumerate() {
            let active = self.view == tab;
            tab_row_left = tab_row_left.child(
                div()
                    .id(("kern-tab", idx))
                    .cursor_pointer()
                    .px(Spacing::Small.pixels())
                    .py(px(3.))
                    .rounded(Radius::Small.pixels())
                    .bg(if active {
                        colors.element_selected
                    } else {
                        colors.element_background
                    })
                    .hover(|s| s.bg(colors.element_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.set_view(tab, cx);
                        }),
                    )
                    .child(Label::new(label).size(TextSize::XSmall).color(if active {
                        Color::Accent
                    } else {
                        Color::Default
                    })),
            );
        }

        let tab_row_right = div()
            .id("kern-refresh-btn")
            .cursor_pointer()
            .px(Spacing::Small.pixels())
            .py(px(3.))
            .rounded(Radius::Small.pixels())
            .bg(colors.element_background)
            .hover(|s| s.bg(colors.element_hover))
            .flex()
            .items_center()
            .gap(px(4.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.reload(cx);
                }),
            )
            .child(
                Icon::new(IconName::Refresh)
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            )
            .child(
                Label::new(crate::language::text("Refresh"))
                    .size(TextSize::XSmall)
                    .color(Color::Muted),
            );

        let running_text = if self.overview.running_version.is_empty() {
            if self.loading {
                "Running: loading…".to_string()
            } else {
                "Running: unknown".to_string()
            }
        } else {
            format!("Running: {}", self.overview.running_version)
        };

        let default_text = match (
            &self.overview.default_boot_version,
            &self.overview.pinned_version,
        ) {
            (Some(ver), Some(_)) => format!("Default: {ver} (Pinned)"),
            (Some(ver), None) => format!("Default: {ver} (Auto)"),
            (None, Some(pinned)) => format!("Default: {pinned} (Pinned)"),
            (None, None) => "Default: Auto".to_string(),
        };

        let sched_text = format!(
            "Sched: {}",
            self.overview
                .sched_ext
                .active_ops
                .as_deref()
                .unwrap_or("EEVDF")
        );

        let boot_label: Option<(String, Color)> = self.overview.boot_space.as_ref().map(|b| {
            let color = if is_boot_space_low(b) {
                Color::Warning
            } else {
                Color::Muted
            };
            (
                format!(
                    "/boot: {}/{} ({} free)",
                    format_bytes(b.used_bytes),
                    format_bytes(b.total_bytes),
                    format_bytes(b.avail_bytes)
                ),
                color,
            )
        });

        let mut summary_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(Spacing::Small.pixels())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Spacing::Medium.pixels())
                    .child(
                        Label::new(running_text)
                            .size(TextSize::XSmall)
                            .color(Color::Default),
                    )
                    .child(Label::new(default_text).size(TextSize::XSmall).color(
                        if self.overview.pinned_version.is_some() {
                            Color::Accent
                        } else {
                            Color::Muted
                        },
                    ))
                    .child(Label::new(sched_text).size(TextSize::XSmall).color(
                        if self.overview.sched_ext.active_ops.is_some() {
                            Color::Success
                        } else {
                            Color::Muted
                        },
                    )),
            );

        if let Some((boot_text, boot_color)) = boot_label {
            summary_row = summary_row.child(
                Label::new(boot_text)
                    .size(TextSize::XSmall)
                    .color(boot_color),
            );
        }

        let banner: Option<(String, Color)> = if let Some((text, is_err)) = &self.status_notice {
            Some((
                text.clone(),
                if *is_err { Color::Error } else { Color::Accent },
            ))
        } else if self.busy {
            Some(("Running kernel operation…".to_string(), Color::Accent))
        } else if self.loading {
            Some(("Refreshing kernel state…".to_string(), Color::Muted))
        } else {
            None
        };

        Some(
            div()
                .px(Spacing::Large.pixels())
                .py(Spacing::Small.pixels())
                .bg(colors.surface_background)
                .border_b_1()
                .border_color(colors.border)
                .flex()
                .flex_col()
                .gap(Spacing::XSmall.pixels())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(Spacing::Small.pixels())
                        .child(tab_row_left)
                        .child(tab_row_right),
                )
                .child(summary_row)
                .children(
                    banner
                        .map(|(text, color)| Label::new(text).size(TextSize::XSmall).color(color)),
                )
                .into_any_element(),
        )
    }
}

// ---------------------------------------------------------------------------
// Detail Previews & Pure Helpers
// ---------------------------------------------------------------------------

fn is_boot_space_low(boot: &BootSpaceInfo) -> bool {
    boot.avail_bytes < BOOT_LOW_SPACE_BYTES
}

fn installed_kernel_detail(k: &InstalledKernel) -> Detail {
    let md = format!(
        "## Linux {}\n\n> Enter: pin in Limine, rebuild initramfs, or remove · Tab: actions\n",
        k.version
    );

    let mut detail = Detail::new()
        .markdown(md)
        .metadata(Metadata::label("Version", k.version.clone()));

    if let Some(pkg) = &k.package_name {
        detail = detail.metadata(Metadata::label("Package", pkg.clone()));
    }
    detail = detail.metadata(
        Metadata::label("Running", if k.running { "Yes" } else { "No" }).color(if k.running {
            Color::Success
        } else {
            Color::Muted
        }),
    );
    detail = detail.metadata(
        Metadata::label(
            "Limine Default",
            match (k.default_boot, k.pinned) {
                (true, true) => "Yes (Pinned)",
                (true, false) => "Yes (Auto)",
                (false, true) => "Pinned",
                (false, false) => "No",
            },
        )
        .color(if k.pinned {
            Color::Warning
        } else if k.default_boot {
            Color::Accent
        } else {
            Color::Muted
        }),
    );
    detail = detail.metadata(
        Metadata::label(
            "Headers",
            if k.has_headers {
                "Installed"
            } else {
                "Missing"
            },
        )
        .color(if k.has_headers {
            Color::Success
        } else {
            Color::Warning
        }),
    );
    detail = detail.metadata(
        Metadata::label(
            "Initramfs",
            if k.initramfs_present {
                "Present"
            } else {
                "Missing"
            },
        )
        .color(if k.initramfs_present {
            Color::Success
        } else {
            Color::Error
        }),
    );
    if k.boot_size_bytes > 0 {
        detail = detail.metadata(Metadata::label(
            "/boot Size",
            format_bytes(k.boot_size_bytes),
        ));
    }
    detail
}

fn available_kernel_detail(k: &AvailableKernel) -> Detail {
    let mut md = format!("## {}\n", k.package);
    if !k.description.is_empty() {
        md.push_str(&format!("\n{}\n", k.description));
    }
    md.push_str("\n> Enter: install with headers, install kernel only, or update · Tab: actions\n");

    let mut detail = Detail::new()
        .markdown(md)
        .metadata(Metadata::label("Package", k.package.clone()))
        .metadata(Metadata::label("Version", k.version.clone()))
        .metadata(
            Metadata::label(
                "Status",
                if k.installed {
                    "Installed"
                } else {
                    "Available"
                },
            )
            .color(if k.installed {
                Color::Success
            } else {
                Color::Muted
            }),
        );

    if let Some(hdr) = &k.headers_package {
        detail = detail.metadata(Metadata::label("Headers Package", hdr.clone()));
    }
    if let Some(supported) = k.sched_ext_hint {
        detail = detail.metadata(
            Metadata::label(
                "sched_ext",
                if supported {
                    "Supported"
                } else {
                    "Not enabled"
                },
            )
            .color(if supported {
                Color::Success
            } else {
                Color::Muted
            }),
        );
    }
    detail
}

fn scheduler_detail(sched: &ScxSchedulerInfo, scx: &SchedExtState) -> Detail {
    let hint = if sched.id == "eevdf" {
        "Enter: switch back to default EEVDF immediately"
    } else {
        "Enter: choose scheduler mode (Auto / Gaming / Low Latency / Power Save / Server)"
    };
    let md = format!("## {}\n\n{}\n\n> {hint}\n", sched.name, sched.description);

    Detail::new()
        .markdown(md)
        .metadata(Metadata::label("ID", sched.id.clone()))
        .metadata(
            Metadata::label(
                "Status",
                if sched.active {
                    "Active"
                } else if sched.installed {
                    "Installed"
                } else {
                    "Not Installed"
                },
            )
            .color(if sched.active {
                Color::Success
            } else if sched.installed {
                Color::Accent
            } else {
                Color::Muted
            }),
        )
        .metadata(Metadata::label("Kernel sched_ext", scx.state.clone()))
}

fn param_detail(param: &KernelParam) -> Detail {
    let md = format!(
        "## `{}`\n\nRaw token from `/proc/cmdline`:\n\n```text\n{}\n```\n\n> Enter: copy flag to clipboard\n",
        param.key, param.raw
    );
    let mut detail = Detail::new()
        .markdown(md)
        .metadata(Metadata::label("Key", param.key.clone()))
        .metadata(
            Metadata::label("Category", param.category.clone())
                .color(param_category_color(&param.category)),
        );
    if let Some(v) = &param.value {
        detail = detail.metadata(Metadata::label("Value", v.clone()));
    }
    detail
}

fn param_category_color(category: &str) -> Color {
    match category {
        "Boot" => Color::Accent,
        "Graphics" => Color::Info,
        "Input" => Color::Muted,
        "Security / LUKS" => Color::Warning,
        "Scheduler" => Color::Success,
        _ => Color::Muted,
    }
}

pub(crate) fn installed_kernel_item_id(k: &InstalledKernel) -> String {
    format!(
        "kern-inst-{}-{}",
        k.version,
        k.package_name.as_deref().unwrap_or("")
    )
}

pub(crate) fn available_kernel_item_id(k: &AvailableKernel) -> String {
    format!("kern-avail-{}-{}", k.package, k.version)
}

pub(crate) fn scheduler_item_id(s: &ScxSchedulerInfo) -> String {
    format!("kern-scx-{}", s.id)
}

pub(crate) fn param_item_id(idx: usize, p: &KernelParam) -> String {
    format!("kern-param-{idx}-{}", p.key)
}

pub(crate) fn filter_installed_kernels<'a>(
    kernels: &'a [InstalledKernel],
    query: &str,
) -> Vec<&'a InstalledKernel> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return kernels.iter().collect();
    }
    kernels
        .iter()
        .filter(|k| {
            k.version.to_ascii_lowercase().contains(&q)
                || k.package_name
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().contains(&q))
                || (k.running && "running".contains(&q))
                || (k.default_boot && "default".contains(&q))
                || (k.pinned && "pinned".contains(&q))
        })
        .collect()
}

pub(crate) fn filter_available_kernels<'a>(
    kernels: &'a [AvailableKernel],
    query: &str,
) -> Vec<&'a AvailableKernel> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return kernels.iter().collect();
    }
    kernels
        .iter()
        .filter(|k| {
            k.package.to_ascii_lowercase().contains(&q)
                || k.version.to_ascii_lowercase().contains(&q)
                || k.description.to_ascii_lowercase().contains(&q)
                || (k.sched_ext_hint == Some(true) && "sched_ext scx".contains(&q))
                || (k.installed && "installed".contains(&q))
        })
        .collect()
}

pub(crate) fn filter_schedulers<'a>(
    schedulers: &'a [ScxSchedulerInfo],
    query: &str,
) -> Vec<&'a ScxSchedulerInfo> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return schedulers.iter().collect();
    }
    schedulers
        .iter()
        .filter(|s| {
            s.id.to_ascii_lowercase().contains(&q)
                || s.name.to_ascii_lowercase().contains(&q)
                || s.description.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

pub(crate) fn filter_params<'a>(
    params: &'a [KernelParam],
    query: &str,
) -> Vec<(usize, &'a KernelParam)> {
    let q = query.trim().to_ascii_lowercase();
    params
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            q.is_empty()
                || p.key.to_ascii_lowercase().contains(&q)
                || p.raw.to_ascii_lowercase().contains(&q)
                || p.category.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::launcher::config::ModulesConfig;

    fn sample_installed(
        version: &str,
        pkg: Option<&str>,
        running: bool,
        pinned: bool,
    ) -> InstalledKernel {
        InstalledKernel {
            version: version.to_string(),
            package_name: pkg.map(String::from),
            running,
            default_boot: pinned,
            pinned,
            has_headers: true,
            initramfs_present: true,
            boot_size_bytes: 85_000_000,
        }
    }

    fn sample_available(
        pkg: &str,
        ver: &str,
        desc: &str,
        installed: bool,
        scx: Option<bool>,
    ) -> AvailableKernel {
        AvailableKernel {
            package: pkg.to_string(),
            headers_package: Some(format!("{pkg}-headers")),
            version: ver.to_string(),
            description: desc.to_string(),
            installed,
            sched_ext_hint: scx,
        }
    }

    #[test]
    fn default_config_prefix_is_semicolon_kernel() {
        let cfg = KernelModuleConfig::default();
        assert_eq!(cfg.prefix, ";kernel");

        let modules = ModulesConfig::default();
        assert_eq!(modules.kernel.prefix, ";kernel");

        let custom: ModulesConfig =
            toml::from_str("[kernel]\nprefix = \";k\"\n").expect("deserialize kernel config");
        assert_eq!(custom.kernel.prefix, ";k");
    }

    #[test]
    fn global_action_specs_first_entry_is_refresh() {
        let (kind, title, _, shortcut) = GLOBAL_ACTION_SPECS[0];
        assert_eq!(kind, GlobalActionKind::Refresh);
        assert_eq!(title, "Refresh");
        assert_eq!(shortcut, "ctrl-r");
        assert_ne!(title, "Installed View");
    }

    #[test]
    fn filters_installed_and_available_kernels() {
        let installed = vec![
            sample_installed("7.3.0_1", Some("linux7.3"), true, false),
            sample_installed("6.18.68_1", Some("linux6.18"), false, true),
            sample_installed("6.12.22_1", Some("linux6.12"), false, false),
        ];

        assert_eq!(filter_installed_kernels(&installed, "").len(), 3);
        let by_ver = filter_installed_kernels(&installed, "7.3");
        assert_eq!(by_ver.len(), 1);
        assert_eq!(by_ver[0].version, "7.3.0_1");

        let by_pkg = filter_installed_kernels(&installed, "linux6.18");
        assert_eq!(by_pkg.len(), 1);
        assert_eq!(by_pkg[0].version, "6.18.68_1");

        let by_running = filter_installed_kernels(&installed, "running");
        assert_eq!(by_running.len(), 1);
        assert_eq!(by_running[0].version, "7.3.0_1");

        let by_pinned = filter_installed_kernels(&installed, "pinned");
        assert_eq!(by_pinned.len(), 1);
        assert_eq!(by_pinned[0].version, "6.18.68_1");

        let available = vec![
            sample_available(
                "linux-mainline",
                "7.3_1",
                "Linux kernel meta package (mainline)",
                false,
                Some(true),
            ),
            sample_available(
                "linux6.18",
                "6.18.68_1",
                "Linux kernel and modules (6.18 series)",
                true,
                Some(false),
            ),
            sample_available(
                "linux-lts",
                "6.12_1",
                "Linux kernel meta package (LTS)",
                false,
                Some(false),
            ),
        ];

        assert_eq!(filter_available_kernels(&available, "").len(), 3);
        let by_name = filter_available_kernels(&available, "mainline");
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].package, "linux-mainline");

        let by_scx = filter_available_kernels(&available, "sched_ext");
        assert_eq!(by_scx.len(), 1);
        assert_eq!(by_scx[0].package, "linux-mainline");

        let by_installed = filter_available_kernels(&available, "installed");
        assert_eq!(by_installed.len(), 1);
        assert_eq!(by_installed[0].package, "linux6.18");
    }

    #[test]
    fn item_ids_are_unique_across_views() {
        let installed = vec![
            sample_installed("7.3.0_1", Some("linux7.3"), true, false),
            sample_installed("6.18.68_1", Some("linux6.18"), false, true),
        ];
        let available = vec![
            sample_available("linux-mainline", "7.3_1", "Mainline", false, Some(true)),
            sample_available("linux7.3", "7.3.0_1", "7.3 series", true, Some(true)),
        ];
        let schedulers = vec![
            ScxSchedulerInfo {
                id: "eevdf".into(),
                name: "EEVDF".into(),
                description: "Default".into(),
                installed: true,
                active: true,
            },
            ScxSchedulerInfo {
                id: "scx_lavd".into(),
                name: "LAVD".into(),
                description: "Gaming".into(),
                installed: true,
                active: false,
            },
        ];
        // Repeated cmdline key (e.g. multiple `console=` flags) must still get distinct IDs.
        let params = [
            KernelParam {
                key: "console".into(),
                value: Some("tty0".into()),
                raw: "console=tty0".into(),
                category: "Boot".into(),
            },
            KernelParam {
                key: "console".into(),
                value: Some("ttyS0".into()),
                raw: "console=ttyS0".into(),
                category: "Boot".into(),
            },
        ];

        let mut ids = HashSet::new();
        for k in &installed {
            assert!(ids.insert(installed_kernel_item_id(k)));
        }
        for k in &available {
            assert!(ids.insert(available_kernel_item_id(k)));
        }
        for s in &schedulers {
            assert!(ids.insert(scheduler_item_id(s)));
        }
        for (idx, p) in params.iter().enumerate() {
            assert!(ids.insert(param_item_id(idx, p)));
        }
        assert_eq!(ids.len(), 8);
    }
}
