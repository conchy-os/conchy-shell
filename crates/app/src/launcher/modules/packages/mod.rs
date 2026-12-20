//! Multi-source graphical package manager launcher module (`;pkg`).
//!
//! Browse, search, inspect dependencies, install, remove, and update packages
//! across XBPS, Flatpak, xbps-src, Pacman, Cargo, and Firmware.

pub mod config;
pub mod detail_page;

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, Context, MouseButton, SharedString, Window, div, prelude::*, px};
use services::packages::{
    InstallReason, PackageSource, PackageSummary, RemovalSafety, clean_orphans,
    detect_available_sources, format_bytes, is_protected_core_package, list_installed_all,
    search_packages,
};
use services::snapshots::request_reboot;
use services::{PackageUpdate, UpdatesData};
use ui::{
    ActiveTheme, Color, Icon, IconName, IconSize, Label, LabelCommon, Radius, Spacing, TextSize,
};

use self::config::PackagesModuleConfig;
use self::detail_page::{OnMutate, PackageDetailPage, safety_color, safety_label};
use super::config::settings_form::{self as rows};
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::{
    Accessory, Content, Detail, EmptyView, Form, Item, List, Metadata, Section,
};
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};
use crate::state::{AppState, watch};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(220);

pub fn descriptor(config: &PackagesModuleConfig) -> ModuleDescriptor {
    ModuleDescriptor::new(
        ModuleMeta {
            id: "packages",
            prefix: config.prefix.clone().into(),
            name: "Packages",
            icon: IconName::Layers,
            description: "Browse, search, inspect dependencies, install, remove, and update packages across XBPS, Flatpak, xbps-src, Pacman & Cargo",
            default: false,
            in_help: true,
        },
        PackagesModule::new,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PkgView {
    Installed,
    Updates,
    Search,
    Orphans,
}

impl PkgView {
    fn label(self) -> &'static str {
        match self {
            Self::Installed => "Installed",
            Self::Updates => "Updates",
            Self::Search => "Search",
            Self::Orphans => "Orphans",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PkgSort {
    Name,
    SizeDesc,
}

impl PkgSort {
    fn toggle(self) -> Self {
        match self {
            Self::Name => Self::SizeDesc,
            Self::SizeDesc => Self::Name,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => "Sort: Name",
            Self::SizeDesc => "Sort: Size ↓",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlobalActionKind {
    Refresh,
    InstalledView,
    UpdatesView,
    SearchView,
    OrphansView,
    CycleSourceFilter,
    ToggleSort,
}

const GLOBAL_ACTION_SPECS: &[(GlobalActionKind, &str, IconName, &str)] = &[
    (
        GlobalActionKind::Refresh,
        "Refresh Packages",
        IconName::Refresh,
        "ctrl-r",
    ),
    (
        GlobalActionKind::InstalledView,
        "Installed View",
        IconName::Layers,
        "ctrl-1",
    ),
    (
        GlobalActionKind::UpdatesView,
        "Updates View",
        IconName::Download,
        "ctrl-2",
    ),
    (
        GlobalActionKind::SearchView,
        "Search View",
        IconName::MagnifyingGlass,
        "ctrl-3",
    ),
    (
        GlobalActionKind::OrphansView,
        "Orphans View",
        IconName::Trash,
        "ctrl-4",
    ),
    (
        GlobalActionKind::CycleSourceFilter,
        "Cycle Source Filter",
        IconName::Filter,
        "ctrl-]",
    ),
    (
        GlobalActionKind::ToggleSort,
        "Toggle Sort (Name / Size)",
        IconName::ArrowDownUp,
        "ctrl-s",
    ),
];

pub struct PackagesModule {
    view: PkgView,
    source_filter: Option<PackageSource>,
    sort_mode: PkgSort,
    available_sources: Vec<PackageSource>,
    installed: Vec<PackageSummary>,
    search_results: Vec<PackageSummary>,
    last_search_query: String,
    pending_search_query: String,
    pending_search_source: Option<PackageSource>,
    searching: bool,
    updates: UpdatesData,
    loading: bool,
    busy: bool,
    status_notice: Option<(String, bool)>,
}

impl PackagesModule {
    fn new(cx: &mut Context<Self>) -> Self {
        let sub = AppState::updates(cx).clone();
        let initial_view = if sub.take_updates_view_request() {
            PkgView::Updates
        } else {
            PkgView::Installed
        };
        let updates = sub.get();
        watch(cx, sub.subscribe(), |this, data, cx| {
            this.updates = data;
            cx.notify();
        });

        let mut this = Self {
            view: initial_view,
            source_filter: None,
            sort_mode: PkgSort::Name,
            available_sources: Vec::new(),
            installed: Vec::new(),
            search_results: Vec::new(),
            last_search_query: String::new(),
            pending_search_query: String::new(),
            pending_search_source: None,
            searching: false,
            updates,
            loading: true,
            busy: false,
            status_notice: None,
        };
        this.reload_installed(cx);
        this
    }

    fn consume_updates_view_request(&mut self, cx: &Context<Self>) {
        if AppState::updates(cx).take_updates_view_request() {
            self.view = PkgView::Updates;
        }
    }

    fn reload_installed(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.spawn(async move |this, cx| {
            let (sources, installed) = cx
                .background_executor()
                .spawn(async move {
                    let sources = detect_available_sources();
                    let installed = list_installed_all(&sources);
                    (sources, installed)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.available_sources = sources;
                this.installed = installed;
                this.loading = false;
                if let Some(src) = this.source_filter
                    && !this.available_sources.contains(&src)
                {
                    this.apply_source_filter(None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_mutate_callback(&self, cx: &Context<Self>) -> OnMutate {
        let weak = cx.weak_entity();
        Rc::new(move |cx| {
            let _ = weak.update(cx, |this, cx| {
                this.reload_installed(cx);
            });
        })
    }

    fn set_view(&mut self, view: PkgView, cx: &mut Context<Self>) {
        if self.view != view {
            self.view = view;
            cx.notify();
        }
    }

    fn apply_source_filter(&mut self, source: Option<PackageSource>) -> bool {
        if self.source_filter == source {
            return false;
        }
        self.source_filter = source;
        if self.view == PkgView::Search {
            self.pending_search_query.clear();
            self.last_search_query.clear();
            self.pending_search_source = source;
        }
        true
    }

    fn next_source_filter(&self) -> Option<PackageSource> {
        match self.source_filter {
            None => self.available_sources.first().copied(),
            Some(cur) => {
                let idx = self.available_sources.iter().position(|s| *s == cur);
                match idx {
                    Some(i) if i + 1 < self.available_sources.len() => {
                        Some(self.available_sources[i + 1])
                    }
                    _ => None,
                }
            }
        }
    }

    fn set_source_filter(&mut self, source: Option<PackageSource>, cx: &mut Context<Self>) {
        if self.apply_source_filter(source) {
            cx.notify();
        }
    }

    fn cycle_source_filter(&mut self, cx: &mut Context<Self>) {
        if self.available_sources.is_empty() {
            return;
        }
        let next = self.next_source_filter();
        if self.apply_source_filter(next) {
            cx.notify();
        }
    }

    fn toggle_sort(&mut self, cx: &mut Context<Self>) {
        self.sort_mode = self.sort_mode.toggle();
        cx.notify();
    }

    fn refresh_current(&mut self, cx: &mut Context<Self>) {
        self.reload_installed(cx);
        if self.view == PkgView::Updates {
            self.trigger_check_updates(cx);
        } else if self.view == PkgView::Search && self.last_search_query.len() >= 2 {
            let q = self.last_search_query.clone();
            self.last_search_query.clear();
            self.pending_search_query.clear();
            self.schedule_search(q, cx);
        }
        cx.notify();
    }

    fn schedule_search(&mut self, query: String, cx: &mut Context<Self>) {
        let source_filter = self.source_filter;
        self.pending_search_query = query.clone();
        self.pending_search_source = source_filter;
        self.searching = true;
        let sources = if let Some(src) = source_filter {
            vec![src]
        } else if !self.available_sources.is_empty() {
            self.available_sources.clone()
        } else {
            PackageSource::ALL.to_vec()
        };

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let still_current = this
                .read_with(cx, |this, _| {
                    this.pending_search_query == query
                        && this.pending_search_source == source_filter
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let query_for_bg = query.clone();
            let results = cx
                .background_executor()
                .spawn(async move { search_packages(&query_for_bg, &sources) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.pending_search_query == query && this.pending_search_source == source_filter
                {
                    this.search_results = results;
                    this.last_search_query = query;
                    this.searching = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run_clean_orphans(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let targets: Vec<PackageSource> = if let Some(src) = self.source_filter {
            vec![src]
        } else {
            let mut srcs = Vec::new();
            for p in &self.installed {
                if p.orphan && !srcs.contains(&p.source) {
                    srcs.push(p.source);
                }
            }
            if srcs.is_empty() {
                self.available_sources
                    .iter()
                    .copied()
                    .filter(|s| {
                        matches!(
                            s,
                            PackageSource::Xbps | PackageSource::Flatpak | PackageSource::Pacman
                        )
                    })
                    .collect()
            } else {
                srcs
            }
        };

        if targets.is_empty() {
            self.status_notice = Some(("No orphan-capable package sources found.".into(), true));
            cx.notify();
            return;
        }

        self.busy = true;
        self.status_notice = Some(("Cleaning orphaned packages…".into(), false));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut messages = Vec::new();
                    for src in targets {
                        match clean_orphans(src) {
                            Ok(msg) => {
                                let last = msg
                                    .lines()
                                    .rev()
                                    .find(|l| !l.trim().is_empty())
                                    .unwrap_or("cleaned");
                                messages.push(format!("{}: {}", src.label(), last.trim()));
                            }
                            Err(err) => {
                                return Err(err);
                            }
                        }
                    }
                    Ok(messages.join(" · "))
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match res {
                    Ok(msg) => {
                        this.status_notice = Some((
                            if msg.is_empty() {
                                "Orphans cleaned.".into()
                            } else {
                                msg
                            },
                            false,
                        ));
                        this.reload_installed(cx);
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

    fn trigger_check_updates(&self, cx: &mut Context<Self>) {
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

    fn trigger_ack_news(&self, id: Option<String>, cx: &mut Context<Self>) {
        let updates = AppState::updates(cx).clone();
        tokio::spawn(async move {
            updates.acknowledge_news(id).await;
        });
    }

    fn global_actions(&self, cx: &Context<Self>) -> Vec<Action> {
        let mut actions: Vec<Action> = GLOBAL_ACTION_SPECS
            .iter()
            .map(|&(kind, title, icon, shortcut)| {
                Action::listener(title, cx, move |this, _, cx| {
                    match kind {
                        GlobalActionKind::Refresh => this.refresh_current(cx),
                        GlobalActionKind::InstalledView => this.set_view(PkgView::Installed, cx),
                        GlobalActionKind::UpdatesView => this.set_view(PkgView::Updates, cx),
                        GlobalActionKind::SearchView => this.set_view(PkgView::Search, cx),
                        GlobalActionKind::OrphansView => this.set_view(PkgView::Orphans, cx),
                        GlobalActionKind::CycleSourceFilter => this.cycle_source_filter(cx),
                        GlobalActionKind::ToggleSort => this.toggle_sort(cx),
                    }
                    Outcome::Stay
                })
                .icon(icon)
                .shortcut(shortcut)
            })
            .collect();

        if self.view == PkgView::Orphans {
            actions.push(
                Action::listener("Clean Orphans", cx, |this, _, cx| {
                    this.run_clean_orphans(cx);
                    Outcome::Stay
                })
                .icon(IconName::Trash)
                .destructive(),
            );
        }

        actions
    }

    fn attach_global_actions(&self, panel: ActionPanel, cx: &Context<Self>) -> ActionPanel {
        panel.section("Packages", self.global_actions(cx))
    }

    fn count_for_source(&self, source: PackageSource) -> usize {
        match self.view {
            PkgView::Installed => self.installed.iter().filter(|p| p.source == source).count(),
            PkgView::Orphans => self
                .installed
                .iter()
                .filter(|p| p.orphan && p.source == source)
                .count(),
            PkgView::Updates => self
                .updates
                .updates
                .iter()
                .filter(|u| update_source(u) == Some(source))
                .count(),
            PkgView::Search => self
                .search_results
                .iter()
                .filter(|p| p.source == source)
                .count(),
        }
    }

    fn total_installed_bytes(&self) -> u64 {
        self.installed
            .iter()
            .filter(|p| self.source_filter.is_none_or(|s| p.source == s))
            .map(|p| p.installed_size_bytes)
            .sum()
    }

    fn build_package_item(
        &self,
        pkg: &PackageSummary,
        is_search: bool,
        cx: &Context<Self>,
    ) -> Item {
        let pkg_for_push = pkg.clone();
        let on_mutate = self.on_mutate_callback(cx);
        let actions = self.attach_global_actions(
            ActionPanel::new()
                .action(
                    Action::push("Inspect Package", move |cx| {
                        PackageDetailPage::new(pkg_for_push.clone(), Some(on_mutate.clone()), cx)
                    })
                    .icon(IconName::ChevronRight),
                )
                .action(Action::copy(pkg.name.clone()).title("Copy Package Name")),
            cx,
        );

        let subtitle = if let Some(to) = &pkg.update_to {
            if pkg.description.is_empty() {
                format!("{} -> {to}", pkg.version)
            } else {
                format!("{} -> {to} · {}", pkg.version, pkg.description)
            }
        } else if !pkg.description.is_empty() {
            pkg.description.clone()
        } else {
            pkg.version.clone()
        };

        let mut item = Item::new(package_item_id(pkg, is_search), pkg.name.clone())
            .subtitle(subtitle)
            .icon(source_icon(pkg.source))
            .accessory(Accessory::tag(pkg.source.label()));

        if pkg.installed_size_bytes > 0 {
            item = item.accessory(Accessory::text(format_bytes(pkg.installed_size_bytes)));
        }

        if is_search {
            if pkg.installed {
                item = item.accessory(Accessory::tag("Installed").color(Color::Success));
            } else {
                item = item.accessory(Accessory::tag("Available").color(Color::Muted));
            }
        } else {
            if pkg.update_to.is_some() {
                item = item.accessory(Accessory::tag("Update").color(Color::Accent));
            }
            if pkg.orphan {
                item = item.accessory(Accessory::tag("Orphan").color(Color::Warning));
            }
            if is_protected_core_package(&pkg.name) {
                item = item.accessory(Accessory::tag("Core").color(Color::Error));
            }
            if pkg.held {
                item = item.accessory(Accessory::tag("Pinned").color(Color::Info));
            }
        }

        item.detail(package_preview_detail(pkg)).actions(actions)
    }

    fn render_installed_or_orphans(&self, query: &str, cx: &Context<Self>) -> Content {
        let orphans_only = self.view == PkgView::Orphans;
        let merged = merge_updates_into_packages(&self.installed, &self.updates);
        let filtered = filter_and_sort_packages(
            &merged,
            orphans_only,
            self.source_filter,
            query,
            self.sort_mode,
        );

        let items: Vec<Item> = filtered
            .iter()
            .map(|p| self.build_package_item(p, false, cx))
            .collect();

        let section_title = if orphans_only {
            "Orphaned Packages"
        } else {
            "Installed Packages"
        };
        let count_label = if self.loading {
            "loading…".to_string()
        } else {
            items.len().to_string()
        };

        let empty = if self.loading {
            EmptyView::new("Loading installed packages…").icon(IconName::LoaderCircle)
        } else if orphans_only {
            EmptyView::new("No orphaned packages")
                .description("Your system has no unused auto-installed dependencies")
                .icon(IconName::CheckCircle)
        } else {
            EmptyView::new("No matching packages")
                .description(
                    "Try a different filter, switch to Search (Ctrl+3), or clear the query",
                )
                .icon(IconName::Layers)
        };

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(self.loading || self.busy)
            .placeholder(if orphans_only {
                "Filter orphaned packages…"
            } else {
                "Filter installed packages by name, description, or source…"
            })
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(empty);

        if !items.is_empty() {
            list = list.section(
                Section::new(section_title)
                    .subtitle(count_label)
                    .items(items),
            );
        }

        list.into()
    }

    fn render_search(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        let trimmed = query.trim();
        if trimmed.len() >= 2 {
            if trimmed != self.pending_search_query
                || self.source_filter != self.pending_search_source
            {
                self.schedule_search(trimmed.to_string(), cx);
            }
        } else if !self.pending_search_query.is_empty()
            || !self.last_search_query.is_empty()
            || !self.search_results.is_empty()
            || self.searching
        {
            self.pending_search_query.clear();
            self.last_search_query.clear();
            self.search_results.clear();
            self.searching = false;
        }

        let merged = merge_updates_into_packages(&self.search_results, &self.updates);
        let filtered =
            filter_and_sort_packages(&merged, false, self.source_filter, "", self.sort_mode);

        let items: Vec<Item> = filtered
            .iter()
            .map(|p| self.build_package_item(p, true, cx))
            .collect();

        let empty = if trimmed.len() < 2 {
            EmptyView::new("Search remote & local packages")
                .description(
                    "Type at least 2 characters to search XBPS, Flatpak, xbps-src, Pacman & Cargo",
                )
                .icon(IconName::MagnifyingGlass)
        } else if self.searching {
            EmptyView::new(format!("Searching for \"{trimmed}\"…")).icon(IconName::LoaderCircle)
        } else {
            EmptyView::new("No packages found")
                .description("Try a broader query or clear the source filter")
                .icon(IconName::MagnifyingGlass)
        };

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(self.searching || self.busy)
            .placeholder("Search packages across repositories (min 2 chars)…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .empty(empty);

        if !items.is_empty() {
            list = list.section(
                Section::new("Search Results")
                    .subtitle(items.len().to_string())
                    .items(items),
            );
        }

        list.into()
    }

    fn render_updates(&self, query: &str, cx: &Context<Self>) -> Content {
        let q = query.trim().to_ascii_lowercase();
        let entity = cx.entity();
        let total = self.updates.total_count();
        let selected = self.updates.selected_count();

        let summary_title = if self.updates.upgrading {
            "Upgrading system…".to_string()
        } else if self.updates.checking {
            "Checking for updates…".to_string()
        } else if total == 0 {
            "System is up to date".to_string()
        } else {
            format!("{total} update(s) available ({selected} selected)")
        };

        let mut summary_sub = self
            .updates
            .checked_at
            .as_deref()
            .map(|t| format!("Last checked at {t}"))
            .unwrap_or_else(|| "Not checked yet".into());
        if self.updates.skipped_metered {
            summary_sub.push_str(" · Auto-check skipped on metered connection");
        }

        let summary_ent = entity.clone();
        let summary_data = self.updates.clone();
        let ent_upgrade = entity.clone();
        let ent_check = entity.clone();
        let summary_actions = self.attach_global_actions(
            ActionPanel::new()
                .action(
                    Action::new(
                        if total > 0 {
                            "Upgrade All / Selected"
                        } else {
                            "Check for Updates"
                        },
                        move |_, cx| {
                            if total > 0 {
                                ent_upgrade.update(cx, |m, cx| m.trigger_upgrade(false, cx));
                            } else {
                                ent_check.update(cx, |m, cx| m.trigger_check_updates(cx));
                            }
                            Outcome::Stay
                        },
                    )
                    .icon(IconName::Download),
                )
                .action(
                    Action::new("Focus Controls & Log", |_, _| Outcome::FocusDetail)
                        .icon(IconName::ChevronRight)
                        .shortcut("ctrl-o"),
                ),
            cx,
        );

        let summary_item = Item::new("upd-summary", summary_title)
            .subtitle(summary_sub)
            .icon(if self.updates.reboot_required {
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
                render_updates_overview_form(form, &summary_data, &summary_ent, cx);
            }))
            .actions(summary_actions);

        let mut status_items = vec![summary_item];

        if self.updates.reboot_required {
            let reboot_data = self.updates.clone();
            let reboot_ent = entity.clone();
            status_items.push(
                Item::new("upd-reboot", "Reboot Required — Reboot Now")
                    .subtitle("Kernel, glibc, Mesa, or WM was updated — reboot to apply")
                    .icon(IconName::RotateCcw)
                    .accessory(Accessory::tag("REBOOT").color(Color::Warning))
                    .detail(Detail::new().form(move |form, cx| {
                        render_updates_overview_form(form, &reboot_data, &reboot_ent, cx);
                    }))
                    .actions(
                        self.attach_global_actions(
                            ActionPanel::new().action(
                                Action::new("Reboot Now", |_, _| {
                                    std::thread::spawn(|| {
                                        let _ = request_reboot();
                                    });
                                    Outcome::Close
                                })
                                .icon(IconName::RotateCcw)
                                .destructive(),
                            ),
                            cx,
                        ),
                    ),
            );
        }

        let mut by_backend: BTreeMap<String, Vec<&PackageUpdate>> = BTreeMap::new();
        for u in &self.updates.updates {
            if let Some(filter_src) = self.source_filter
                && update_source(u) != Some(filter_src)
            {
                continue;
            }
            if q.is_empty()
                || u.name.to_ascii_lowercase().contains(&q)
                || u.backend.to_ascii_lowercase().contains(&q)
            {
                by_backend.entry(u.backend.clone()).or_default().push(u);
            }
        }

        let installed_map: HashMap<(PackageSource, String), &PackageSummary> = self
            .installed
            .iter()
            .map(|p| ((p.source, p.name.clone()), p))
            .collect();

        let mut pkg_items = Vec::new();
        for (backend, mut list) in by_backend {
            if self.sort_mode == PkgSort::SizeDesc {
                list.sort_by(|a, b| {
                    b.size_bytes.cmp(&a.size_bytes).then_with(|| {
                        a.name
                            .to_ascii_lowercase()
                            .cmp(&b.name.to_ascii_lowercase())
                    })
                });
            } else {
                list.sort_by(|a, b| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                });
            }

            for pkg in list {
                let included = self
                    .updates
                    .selected
                    .get(&(pkg.backend.clone(), pkg.name.clone()))
                    .copied()
                    .unwrap_or(true);
                let mark = if included { "[x]" } else { "[ ]" };
                let b_key = pkg.backend.clone();
                let n_key = pkg.name.clone();
                let pkg_clone = (*pkg).clone();
                let data_clone = self.updates.clone();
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
                    if pkg_clone.size_bytes > 0 {
                        rows::info(form, "Download Size", format_bytes(pkg_clone.size_bytes));
                    }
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
                    render_updates_overview_form(form, &data_clone, &ent_detail, cx);
                });

                let src = update_source(pkg).unwrap_or(PackageSource::Xbps);
                let summary_for_push = installed_map
                    .get(&(src, pkg.name.clone()))
                    .map(|existing| {
                        let mut s = (*existing).clone();
                        s.update_to = Some(pkg.to.clone());
                        s
                    })
                    .unwrap_or_else(|| PackageSummary {
                        source: src,
                        name: pkg.name.clone(),
                        version: pkg.from.clone(),
                        description: pkg.kind.clone(),
                        installed: true,
                        installed_size_bytes: pkg.size_bytes,
                        reason: InstallReason::Unknown,
                        orphan: false,
                        held: false,
                        repository: Some(pkg.backend.clone()),
                        update_to: Some(pkg.to.clone()),
                        ref_id: None,
                    });
                let on_mutate = self.on_mutate_callback(cx);

                // 1st action (Enter): open PackageDetailPage; 2nd action (Shift+Enter): toggle selection
                let actions = self.attach_global_actions(
                    ActionPanel::new()
                        .action(
                            Action::push("Inspect Package", move |cx| {
                                PackageDetailPage::new(
                                    summary_for_push.clone(),
                                    Some(on_mutate.clone()),
                                    cx,
                                )
                            })
                            .icon(IconName::ChevronRight),
                        )
                        .action(
                            Action::new("Toggle Selected", move |_, cx| {
                                AppState::updates(cx).toggle_selected(&b_key, &n_key);
                                Outcome::Stay
                            })
                            .icon(IconName::Check),
                        )
                        .action(
                            Action::new("Details & Log", |_, _| Outcome::FocusDetail)
                                .icon(IconName::Info)
                                .shortcut("ctrl-o"),
                        ),
                    cx,
                );

                let mut item = Item::new(
                    format!("upd-{backend}-{}", pkg.name),
                    format!("{mark} {}", pkg.name),
                )
                .subtitle(format!("{} -> {}", pkg.from, pkg.to))
                .icon(IconName::Download)
                .accessory(Accessory::tag(backend.clone()));

                if pkg.size_bytes > 0 {
                    item = item.accessory(Accessory::text(format_bytes(pkg.size_bytes)));
                }

                pkg_items.push(item.detail(detail).actions(actions));
            }
        }

        let mut news_items = Vec::new();
        for item in &self.updates.unread_news {
            if !q.is_empty()
                && !item.title.to_ascii_lowercase().contains(&q)
                && !item.id.to_ascii_lowercase().contains(&q)
                && !item.body.to_ascii_lowercase().contains(&q)
            {
                continue;
            }
            let item_clone = item.clone();
            let ent_ack = entity.clone();
            let ent_act = entity.clone();
            let id_for_detail = item.id.clone();
            let id_for_action = item.id.clone();

            let detail = Detail::new().form(move |form, cx| {
                let subtitle = if item_clone.date.is_empty() {
                    item_clone.id.clone()
                } else {
                    format!("{} · {}", item_clone.date, item_clone.id)
                };
                rows::title(form, &item_clone.title, &subtitle);
                if item_clone.requires_action {
                    rows::note(
                        form,
                        "Action required before updating. Review the instructions below and acknowledge.",
                        Color::Warning,
                    );
                }
                for line in item_clone.body.lines() {
                    if !line.trim().is_empty() {
                        rows::note(form, SharedString::from(line.to_string()), Color::Muted);
                    }
                }
                let ack_id = id_for_detail.clone();
                let ent_btn = ent_ack.clone();
                rows::action(
                    form,
                    "Acknowledge & Mark Read",
                    "Confirm you have read this rolling-release notice",
                    move |_, cx| {
                        ent_btn.update(cx, |m, cx| m.trigger_ack_news(Some(ack_id.clone()), cx));
                        Outcome::Stay
                    },
                    cx,
                );
            });

            let actions = self.attach_global_actions(
                ActionPanel::new()
                    .action(
                        Action::new("Acknowledge & Mark Read", move |_, cx| {
                            ent_act.update(cx, |m, cx| {
                                m.trigger_ack_news(Some(id_for_action.clone()), cx)
                            });
                            Outcome::Stay
                        })
                        .icon(IconName::Check),
                    )
                    .action(
                        Action::new("Read Full Notice", |_, _| Outcome::FocusDetail)
                            .icon(IconName::ChevronRight)
                            .shortcut("ctrl-o"),
                    ),
                cx,
            );

            let badge = if item.requires_action {
                "ACTION REQUIRED"
            } else {
                "NEWS"
            };
            news_items.push(
                Item::new(format!("upd-news-{}", item.id), item.title.clone())
                    .subtitle(item.date.clone())
                    .icon(IconName::Bell)
                    .accessory(Accessory::tag(badge).color(if item.requires_action {
                        Color::Warning
                    } else {
                        Color::Info
                    }))
                    .detail(detail)
                    .actions(actions),
            );
        }

        let mut list = List::new()
            .filtering(false)
            .show_detail(true)
            .loading(self.updates.checking || self.updates.upgrading || self.busy)
            .placeholder("Filter pending updates, news, or backends…")
            .actions(self.attach_global_actions(ActionPanel::new(), cx))
            .section(Section::new("Status").items(status_items));

        if !news_items.is_empty() {
            list = list.section(
                Section::new("Rolling Release News")
                    .subtitle(self.updates.unread_news.len().to_string())
                    .items(news_items),
            );
        }

        if !pkg_items.is_empty() {
            list = list.section(
                Section::new("Pending Updates")
                    .subtitle(total.to_string())
                    .items(pkg_items),
            );
        }

        list.into()
    }
}

impl LauncherPage for PackagesModule {
    fn content(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        self.consume_updates_view_request(cx);
        match self.view {
            PkgView::Installed | PkgView::Orphans => self.render_installed_or_orphans(query, cx),
            PkgView::Search => self.render_search(query, cx),
            PkgView::Updates => self.render_updates(query, cx),
        }
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.consume_updates_view_request(cx);
        let colors = cx.theme().colors();
        let installed_count = self.installed.len();
        let updates_count = self.updates.total_count();
        let orphans_count = self.installed.iter().filter(|p| p.orphan).count();
        let total_size = format_bytes(self.total_installed_bytes());

        let tabs = [
            (
                PkgView::Installed,
                format!("{} ({installed_count})", PkgView::Installed.label()),
            ),
            (
                PkgView::Updates,
                format!("{} ({updates_count})", PkgView::Updates.label()),
            ),
            (PkgView::Search, PkgView::Search.label().to_string()),
            (
                PkgView::Orphans,
                format!("{} ({orphans_count})", PkgView::Orphans.label()),
            ),
        ];

        let mut tab_row_left = div().flex().items_center().gap(Spacing::XSmall.pixels());
        for (idx, (tab, label)) in tabs.into_iter().enumerate() {
            let active = self.view == tab;
            tab_row_left = tab_row_left.child(
                div()
                    .id(("pkg-tab", idx))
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
            .flex()
            .items_center()
            .gap(Spacing::XSmall.pixels())
            .child(
                div()
                    .id("pkg-sort-toggle")
                    .cursor_pointer()
                    .px(Spacing::Small.pixels())
                    .py(px(3.))
                    .rounded(Radius::Small.pixels())
                    .bg(colors.element_background)
                    .hover(|s| s.bg(colors.element_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.toggle_sort(cx);
                        }),
                    )
                    .child(
                        Label::new(self.sort_mode.label())
                            .size(TextSize::XSmall)
                            .color(Color::Muted),
                    ),
            )
            .child(
                div()
                    .id("pkg-refresh-btn")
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
                            this.refresh_current(cx);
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
                    ),
            );

        let all_active = self.source_filter.is_none();
        let mut source_row_left = div()
            .flex()
            .items_center()
            .gap(Spacing::XSmall.pixels())
            .child(
                div()
                    .id("pkg-src-all")
                    .cursor_pointer()
                    .px(Spacing::Small.pixels())
                    .py(px(2.))
                    .rounded(Radius::Small.pixels())
                    .bg(if all_active {
                        colors.element_selected
                    } else {
                        colors.ghost_element_background
                    })
                    .hover(|s| s.bg(colors.element_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.set_source_filter(None, cx);
                        }),
                    )
                    .child(
                        Label::new("All")
                            .size(TextSize::XSmall)
                            .color(if all_active {
                                Color::Accent
                            } else {
                                Color::Muted
                            }),
                    ),
            );

        for (idx, &src) in self.available_sources.iter().enumerate() {
            let active = self.source_filter == Some(src);
            let count = self.count_for_source(src);
            source_row_left = source_row_left.child(
                div()
                    .id(("pkg-src", idx))
                    .cursor_pointer()
                    .px(Spacing::Small.pixels())
                    .py(px(2.))
                    .rounded(Radius::Small.pixels())
                    .bg(if active {
                        colors.element_selected
                    } else {
                        colors.ghost_element_background
                    })
                    .hover(|s| s.bg(colors.element_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.set_source_filter(Some(src), cx);
                        }),
                    )
                    .child(
                        Label::new(format!("{} ({count})", src.label()))
                            .size(TextSize::XSmall)
                            .color(if active { Color::Accent } else { Color::Muted }),
                    ),
            );
        }

        let banner: Option<(String, Color)> = if let Some((text, is_err)) = &self.status_notice {
            Some((
                text.clone(),
                if *is_err { Color::Error } else { Color::Accent },
            ))
        } else if self.busy {
            Some(("Running package operation…".to_string(), Color::Accent))
        } else if self.updates.upgrading {
            Some(("Upgrading packages…".to_string(), Color::Accent))
        } else if self.updates.checking {
            Some(("Checking for updates…".to_string(), Color::Muted))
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
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(Spacing::Small.pixels())
                        .child(source_row_left)
                        .child(
                            Label::new(total_size)
                                .size(TextSize::XSmall)
                                .color(Color::Muted),
                        ),
                )
                .children(
                    banner
                        .map(|(text, color)| Label::new(text).size(TextSize::XSmall).color(color)),
                )
                .into_any_element(),
        )
    }
}

fn render_updates_overview_form(
    form: &mut Form,
    data: &UpdatesData,
    entity: &gpui::Entity<PackagesModule>,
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

    let blocking_news = data.has_blocking_news();
    if blocking_news {
        rows::note(
            form,
            "Action-required rolling-release news must be acknowledged before installing updates.",
            Color::Warning,
        );
        let ent_ack_all = entity.clone();
        rows::action(
            form,
            "Acknowledge All News",
            "Mark unread rolling-release announcements as read to unblock updates",
            move |_, cx| {
                ent_ack_all.update(cx, |m, cx| m.trigger_ack_news(None, cx));
                Outcome::Stay
            },
            cx,
        );
    }

    if total > 0 && !data.upgrading && !blocking_news {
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
                ent_chk.update(cx, |m, cx| m.trigger_check_updates(cx));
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

fn package_preview_detail(pkg: &PackageSummary) -> Detail {
    let safety = quick_removal_safety(pkg);
    let mut md = format!("## {}\n", pkg.name);
    if !pkg.description.is_empty() {
        md.push_str(&format!("\n{}\n", pkg.description));
    }
    md.push_str("\n> Enter: full details & dependencies · Tab: actions\n");

    let version_str = match &pkg.update_to {
        Some(to) => format!("{} -> {to}", pkg.version),
        None => pkg.version.clone(),
    };

    let mut detail = Detail::new()
        .markdown(md)
        .metadata(Metadata::label("Source", pkg.source.label()));

    if !version_str.is_empty() {
        detail = detail.metadata(Metadata::label("Version", version_str));
    }
    if pkg.installed_size_bytes > 0 {
        detail = detail.metadata(Metadata::label(
            "Installed Size",
            format_bytes(pkg.installed_size_bytes),
        ));
    }
    if pkg.installed {
        let reason = match pkg.reason {
            InstallReason::Explicit => "Explicit",
            InstallReason::Dependency => "Dependency",
            InstallReason::Unknown => "Unknown",
        };
        detail = detail.metadata(Metadata::label("Install Reason", reason));
    }
    if let Some(repo) = &pkg.repository {
        detail = detail.metadata(Metadata::label("Repository", repo.clone()));
    }
    detail = detail.metadata(
        Metadata::label("Removal Safety", safety_label(&safety)).color(safety_color(&safety)),
    );
    detail
}

fn quick_removal_safety(pkg: &PackageSummary) -> RemovalSafety {
    if !pkg.installed {
        RemovalSafety::NotInstalled
    } else if pkg.source == PackageSource::Firmware {
        RemovalSafety::ProtectedCore(
            "System firmware cannot be removed via package manager".to_string(),
        )
    } else if is_protected_core_package(&pkg.name) {
        RemovalSafety::ProtectedCore(format!("{} is an essential core system package", pkg.name))
    } else if pkg.orphan {
        RemovalSafety::Orphan
    } else {
        RemovalSafety::SafeToRemove
    }
}

fn source_icon(source: PackageSource) -> IconName {
    match source {
        PackageSource::Xbps | PackageSource::Pacman => IconName::Layers,
        PackageSource::XbpsSrc => IconName::Code,
        PackageSource::Flatpak => IconName::Globe,
        PackageSource::Cargo => IconName::Rust,
        PackageSource::Firmware => IconName::Cpu,
    }
}

pub(crate) fn package_item_id(pkg: &PackageSummary, is_search: bool) -> String {
    format!(
        "pkg-{}-{}-{}-{}-{}",
        is_search as u8,
        pkg.source.id(),
        pkg.repository.as_deref().unwrap_or(""),
        pkg.ref_id.as_deref().unwrap_or(&pkg.name),
        pkg.version,
    )
}

pub(crate) fn update_source(update: &PackageUpdate) -> Option<PackageSource> {
    PackageSource::from_id(&update.backend)
}

pub(crate) fn merge_updates_into_packages(
    packages: &[PackageSummary],
    updates: &UpdatesData,
) -> Vec<PackageSummary> {
    if updates.updates.is_empty() {
        return packages.to_vec();
    }
    let mut update_map: HashMap<(PackageSource, String), String> = HashMap::new();
    for u in &updates.updates {
        if let Some(src) = update_source(u) {
            update_map.insert((src, u.name.clone()), u.to.clone());
        }
    }
    packages
        .iter()
        .map(|p| {
            let mut copy = p.clone();
            if let Some(to) = update_map.get(&(p.source, p.name.clone())) {
                copy.update_to = Some(to.clone());
            }
            copy
        })
        .collect()
}

pub(crate) fn matches_query(pkg: &PackageSummary, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    pkg.name.to_ascii_lowercase().contains(query_lower)
        || pkg.description.to_ascii_lowercase().contains(query_lower)
        || pkg
            .repository
            .as_deref()
            .is_some_and(|r| r.to_ascii_lowercase().contains(query_lower))
        || pkg
            .source
            .label()
            .to_ascii_lowercase()
            .contains(query_lower)
        || pkg.source.id().to_ascii_lowercase().contains(query_lower)
}

pub(crate) fn filter_and_sort_packages(
    packages: &[PackageSummary],
    orphans_only: bool,
    source_filter: Option<PackageSource>,
    query: &str,
    sort_mode: PkgSort,
) -> Vec<PackageSummary> {
    let q = query.trim().to_ascii_lowercase();
    let mut out: Vec<PackageSummary> = packages
        .iter()
        .filter(|p| !orphans_only || p.orphan)
        .filter(|p| source_filter.is_none_or(|s| p.source == s))
        .filter(|p| matches_query(p, &q))
        .cloned()
        .collect();

    match sort_mode {
        PkgSort::Name => {
            out.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
                    .then_with(|| a.source.cmp(&b.source))
            });
        }
        PkgSort::SizeDesc => {
            out.sort_by(|a, b| {
                b.installed_size_bytes
                    .cmp(&a.installed_size_bytes)
                    .then_with(|| {
                        a.name
                            .to_ascii_lowercase()
                            .cmp(&b.name.to_ascii_lowercase())
                    })
            });
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::config::ModulesConfig;

    fn sample_pkg(
        source: PackageSource,
        name: &str,
        desc: &str,
        size: u64,
        orphan: bool,
        repo: Option<&str>,
    ) -> PackageSummary {
        PackageSummary {
            source,
            name: name.to_string(),
            version: "1.0.0".to_string(),
            description: desc.to_string(),
            installed: true,
            installed_size_bytes: size,
            reason: if orphan {
                InstallReason::Dependency
            } else {
                InstallReason::Explicit
            },
            orphan,
            held: false,
            repository: repo.map(String::from),
            update_to: None,
            ref_id: None,
        }
    }

    #[test]
    fn default_config_prefix_and_updates_alias() {
        let cfg = PackagesModuleConfig::default();
        assert_eq!(cfg.prefix, ";pkg");

        // Deserializing legacy `updates` key maps into `ModulesConfig::packages`
        let legacy_toml = "[updates]\nprefix = \";u\"\n";
        let modules: ModulesConfig = toml::from_str(legacy_toml).expect("deserialize alias");
        assert_eq!(modules.packages.prefix, ";u");

        let new_toml = "[packages]\nprefix = \";p\"\n";
        let modules_new: ModulesConfig = toml::from_str(new_toml).expect("deserialize new");
        assert_eq!(modules_new.packages.prefix, ";p");
    }

    #[test]
    fn filters_by_view_and_source() {
        let pkgs = vec![
            sample_pkg(
                PackageSource::Xbps,
                "ripgrep",
                "Fast grep",
                5_000,
                false,
                Some("main"),
            ),
            sample_pkg(
                PackageSource::Xbps,
                "libunused",
                "Orphan lib",
                1_000,
                true,
                Some("main"),
            ),
            sample_pkg(
                PackageSource::Flatpak,
                "org.mozilla.firefox",
                "Browser",
                200_000,
                false,
                Some("flathub"),
            ),
            sample_pkg(
                PackageSource::Cargo,
                "bat",
                "Cat clone",
                12_000,
                false,
                Some("crates.io"),
            ),
        ];

        // Orphans only
        let orphans = filter_and_sort_packages(&pkgs, true, None, "", PkgSort::Name);
        assert_eq!(orphans.len(), 1);
        assert_eq!(orphans[0].name, "libunused");

        // Source filter = Flatpak
        let flatpaks = filter_and_sort_packages(
            &pkgs,
            false,
            Some(PackageSource::Flatpak),
            "",
            PkgSort::Name,
        );
        assert_eq!(flatpaks.len(), 1);
        assert_eq!(flatpaks[0].name, "org.mozilla.firefox");
    }

    #[test]
    fn sorts_by_name_and_size_desc() {
        let pkgs = vec![
            sample_pkg(PackageSource::Xbps, "zeta", "Z", 100, false, None),
            sample_pkg(PackageSource::Xbps, "alpha", "A", 500, false, None),
            sample_pkg(PackageSource::Flatpak, "beta", "B", 10_000, false, None),
        ];

        let by_name = filter_and_sort_packages(&pkgs, false, None, "", PkgSort::Name);
        assert_eq!(
            by_name.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "beta", "zeta"]
        );

        let by_size = filter_and_sort_packages(&pkgs, false, None, "", PkgSort::SizeDesc);
        assert_eq!(
            by_size.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec!["beta", "alpha", "zeta"]
        );
    }

    #[test]
    fn matches_name_description_repository_and_source() {
        let pkgs = vec![
            sample_pkg(
                PackageSource::Xbps,
                "ripgrep",
                "Line-oriented search tool",
                5_000,
                false,
                Some("void-main"),
            ),
            sample_pkg(
                PackageSource::Flatpak,
                "org.gimp.GIMP",
                "Image editor",
                100_000,
                false,
                Some("flathub"),
            ),
        ];

        assert_eq!(
            filter_and_sort_packages(&pkgs, false, None, "search tool", PkgSort::Name).len(),
            1
        );
        assert_eq!(
            filter_and_sort_packages(&pkgs, false, None, "flathub", PkgSort::Name)[0].name,
            "org.gimp.GIMP"
        );
        assert_eq!(
            filter_and_sort_packages(&pkgs, false, None, "flatpak", PkgSort::Name)[0].name,
            "org.gimp.GIMP"
        );
        assert_eq!(
            filter_and_sort_packages(&pkgs, false, None, "RIPGREP", PkgSort::Name)[0].name,
            "ripgrep"
        );
    }

    #[test]
    fn merges_pending_updates_into_summaries() {
        let pkgs = vec![sample_pkg(
            PackageSource::Xbps,
            "ripgrep",
            "Fast grep",
            5_000,
            false,
            None,
        )];
        let updates = UpdatesData {
            updates: vec![PackageUpdate {
                backend: "xbps".to_string(),
                name: "ripgrep".to_string(),
                from: "1.0.0".to_string(),
                to: "14.1.0_1".to_string(),
                size_bytes: 2_000,
                kind: "package".to_string(),
            }],
            ..Default::default()
        };

        let merged = merge_updates_into_packages(&pkgs, &updates);
        assert_eq!(merged[0].update_to.as_deref(), Some("14.1.0_1"));
    }

    #[test]
    fn source_filter_change_on_search_invalidates_pending_query() {
        let mut module = PackagesModule {
            view: PkgView::Search,
            source_filter: None,
            sort_mode: PkgSort::Name,
            available_sources: vec![PackageSource::Xbps, PackageSource::Flatpak],
            installed: Vec::new(),
            search_results: Vec::new(),
            last_search_query: "firefox".to_string(),
            pending_search_query: "firefox".to_string(),
            pending_search_source: None,
            searching: false,
            updates: UpdatesData::default(),
            loading: false,
            busy: false,
            status_notice: None,
        };

        // Changing source filter on Search tab clears pending & last search queries
        assert!(module.apply_source_filter(Some(PackageSource::Flatpak)));
        assert!(module.pending_search_query.is_empty());
        assert!(module.last_search_query.is_empty());
        assert_eq!(module.pending_search_source, Some(PackageSource::Flatpak));

        // Cycling source filter also invalidates search queries
        module.pending_search_query = "firefox".to_string();
        module.last_search_query = "firefox".to_string();
        let next = module.next_source_filter();
        assert_eq!(next, None);
        assert!(module.apply_source_filter(next));
        assert!(module.pending_search_query.is_empty());
        assert!(module.last_search_query.is_empty());
        assert_eq!(module.pending_search_source, None);

        // Changing source filter on Installed tab does NOT clear search queries
        module.view = PkgView::Installed;
        module.pending_search_query = "ripgrep".to_string();
        module.last_search_query = "ripgrep".to_string();
        assert!(module.apply_source_filter(Some(PackageSource::Xbps)));
        assert_eq!(module.pending_search_query, "ripgrep");
        assert_eq!(module.last_search_query, "ripgrep");
    }

    #[test]
    fn global_actions_first_entry_is_refresh_packages() {
        let (kind, title, _, shortcut) = GLOBAL_ACTION_SPECS[0];
        assert_eq!(kind, GlobalActionKind::Refresh);
        assert_eq!(title, "Refresh Packages");
        assert_eq!(shortcut, "ctrl-r");
        assert_ne!(title, "Installed View");
    }

    #[test]
    fn package_item_id_is_unique_for_multi_branch_flatpaks_and_multi_repo_pacman() {
        let mut fp_49 = sample_pkg(
            PackageSource::Flatpak,
            "org.gnome.Platform",
            "GNOME Runtime",
            100,
            false,
            Some("flathub"),
        );
        fp_49.version = "49".to_string();
        fp_49.ref_id = Some("org.gnome.Platform/x86_64/49".to_string());

        let mut fp_50 = fp_49.clone();
        fp_50.version = "50".to_string();
        fp_50.ref_id = Some("org.gnome.Platform/x86_64/50".to_string());

        assert_ne!(
            package_item_id(&fp_49, false),
            package_item_id(&fp_50, false)
        );

        let mut pac_extra = sample_pkg(
            PackageSource::Pacman,
            "mesa",
            "OpenGL library",
            50,
            false,
            Some("extra"),
        );
        pac_extra.version = "25.0.1-1".to_string();

        let mut pac_cachy = pac_extra.clone();
        pac_cachy.repository = Some("cachyos-extra-v3".to_string());
        pac_cachy.version = "25.0.1-1.1".to_string();

        assert_ne!(
            package_item_id(&pac_extra, true),
            package_item_id(&pac_cachy, true)
        );
    }
}
