//! File manager (`conchy-files`) configuration (`~/.config/conchy/files.kdl`).
//!
//! Reads effective settings through `conchy_config::ConfigStore` (layering
//! `/usr/share/conchy/defaults/files.kdl`, `/etc/conchy/files.kdl`, and
//! `~/.config/conchy/files.kdl`). Edits apply immediately in the UI and persist
//! via `org.conchy.Config` (`Set` on channel `"files"`), falling back to direct
//! KDL persistence when the config daemon is not running.

use std::mem::Discriminant;

use conchy_config::schema::files::{FolderSize, SortBy};
use conchy_config::{ConfigStore, FilesConfig, parse_files_config};
use gpui::{App, Context, Entity, SharedString};
use ui::{Color, IconName};

use super::change_queue::{ChangeQueue, Supersedes, kind_of};
use super::prompt_page::PromptPage;
use super::settings_form::{self as rows, Number};
use crate::launcher::action::{Action, Outcome};
use crate::launcher::content::{Detail, Form, Item};

const CHANNEL: &str = "files";

#[derive(Debug, Clone, PartialEq)]
enum FilesChange {
    ShowHidden(bool),
    FoldersFirst(bool),
    SortBy(SortBy),
    SortAscending(bool),
    FolderSize(FolderSize),
    Width(u32),
    Height(u32),
    SidebarWidth(u32),
    Terminal(Option<String>),
    IconTheme(Option<String>),
    FontSize(f32),
    PanelVisible(bool),
    PanelHeight(u32),
    CacheEnabled(bool),
    CacheMaxMb(u32),
    CacheMaxAgeDays(u32),
}

impl Supersedes for FilesChange {
    type Kind = Discriminant<FilesChange>;

    fn kind(&self) -> Self::Kind {
        kind_of(self)
    }
}

impl FilesChange {
    fn apply_local(&self, cfg: &mut FilesConfig) {
        match self {
            Self::ShowHidden(v) => cfg.show_hidden = *v,
            Self::FoldersFirst(v) => cfg.folders_first = *v,
            Self::SortBy(v) => cfg.sort_by = *v,
            Self::SortAscending(v) => cfg.sort_ascending = *v,
            Self::FolderSize(v) => cfg.folder_size = *v,
            Self::Width(v) => cfg.width = *v,
            Self::Height(v) => cfg.height = *v,
            Self::SidebarWidth(v) => cfg.sidebar_width = *v,
            Self::Terminal(v) => cfg.terminal = v.clone(),
            Self::IconTheme(v) => cfg.icon_theme = v.clone(),
            Self::FontSize(v) => cfg.font_size = *v,
            Self::PanelVisible(v) => cfg.panel_visible = *v,
            Self::PanelHeight(v) => cfg.panel_height = *v,
            Self::CacheEnabled(v) => cfg.cache_enabled = *v,
            Self::CacheMaxMb(v) => cfg.cache_max_mb = *v,
            Self::CacheMaxAgeDays(v) => cfg.cache_max_age_days = *v,
        }
    }

    fn kdl_key_value(&self) -> (&'static str, String) {
        match self {
            Self::ShowHidden(v) => ("view.show-hidden", v.to_string()),
            Self::FoldersFirst(v) => ("view.folders-first", v.to_string()),
            Self::SortBy(v) => ("view.sort-by", v.as_str().to_string()),
            Self::SortAscending(v) => (
                "view.sort-order",
                if *v { "ascending" } else { "descending" }.to_string(),
            ),
            Self::FolderSize(v) => (
                "view.folder-size",
                match v {
                    FolderSize::Items => "items",
                    FolderSize::None => "none",
                }
                .to_string(),
            ),
            Self::Width(v) => ("window.width", v.to_string()),
            Self::Height(v) => ("window.height", v.to_string()),
            Self::SidebarWidth(v) => ("window.sidebar-width", v.to_string()),
            Self::Terminal(v) => ("terminal.command", v.clone().unwrap_or_default()),
            Self::IconTheme(v) => ("theme.icon-theme", v.clone().unwrap_or_default()),
            Self::FontSize(v) => ("theme.font-size", format_f32(*v)),
            Self::PanelVisible(v) => ("panel.visible", v.to_string()),
            Self::PanelHeight(v) => ("panel.height", v.to_string()),
            Self::CacheEnabled(v) => ("cache.enabled", v.to_string()),
            Self::CacheMaxMb(v) => ("cache.max-size-mb", v.to_string()),
            Self::CacheMaxAgeDays(v) => ("cache.max-age-days", v.to_string()),
        }
    }
}

fn format_f32(value: f32) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn load_files_config(store: &ConfigStore) -> FilesConfig {
    store
        .load_effective_document(CHANNEL)
        .and_then(|doc| parse_files_config(&doc))
        .unwrap_or_default()
}

fn persist_changes(
    store: &ConfigStore,
    batch: &[FilesChange],
    use_bus: bool,
) -> anyhow::Result<()> {
    for change in batch {
        let (key, value) = change.kdl_key_value();
        if use_bus && set_via_bus(key, &value).is_ok() {
            continue;
        }
        store.set(CHANNEL, key, &value)?;
    }
    Ok(())
}

fn set_via_bus(key: &str, value: &str) -> zbus::Result<()> {
    let conn = zbus::blocking::Connection::session()?;
    let proxy = conchy_config::bus::ConfigProxyBlocking::new(&conn)?;
    proxy.set(CHANNEL, key, value)
}

pub struct FilesPage {
    config: FilesConfig,
    notice: Option<(String, bool)>,
    queue: ChangeQueue<FilesChange>,
}

impl FilesPage {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        let store = ConfigStore::open(None);
        Self {
            config: load_files_config(&store),
            notice: None,
            queue: ChangeQueue::default(),
        }
    }

    fn reload(&mut self) {
        let store = ConfigStore::open(None);
        self.config = load_files_config(&store);
    }

    fn change(&mut self, change: FilesChange, cx: &mut Context<Self>) {
        change.apply_local(&mut self.config);
        self.notice = None;
        cx.notify();

        ChangeQueue::push(
            self,
            cx,
            |page| &mut page.queue,
            change,
            |_page, batch| {
                Box::new(move || {
                    let store = ConfigStore::open(None);
                    persist_changes(&store, &batch, true)
                })
            },
            |page, result, cx| {
                match result {
                    Ok(()) => {
                        page.notice = Some(("Saved to files.kdl".into(), false));
                    }
                    Err(err) => {
                        tracing::warn!("Failed to save files.kdl: {err:#}");
                        page.notice = Some((format!("{err:#}"), true));
                        page.reload();
                    }
                }
                cx.notify();
            },
        );
    }
}

pub fn item(page: &Entity<FilesPage>) -> Item {
    let page = page.clone();
    Item::new("files", crate::language::text("Files"))
        .subtitle(crate::language::text("File manager (conchy-files) view, panel, terminal, and cache settings"))
        .icon(IconName::Folder)
        .keywords(
            "files file manager conchy-files hidden folders sort size window sidebar terminal icon theme font panel cache",
        )
        .actions(super::system::edit())
        .detail(Detail::new().form(move |form, cx| render_form(form, &page, cx)))
}

fn render_form(form: &mut Form, page: &Entity<FilesPage>, cx: &App) {
    let this = page.read(cx);
    let defaults = FilesConfig::default();

    rows::title(
        form,
        crate::language::text("Files"),
        crate::language::text(
            "File manager (conchy-files) view, panel, terminal, and cache settings",
        ),
    );

    if let Some((msg, err)) = &this.notice {
        rows::note(
            form,
            SharedString::from(msg.clone()),
            if *err { Color::Error } else { Color::Muted },
        );
    }

    // -- View -----------------------------------------------------------------
    rows::heading(form, "View");

    {
        let page = page.clone();
        rows::toggle(
            form,
            "files-show-hidden",
            "Show hidden files",
            "Display dotfiles and hidden directories (Ctrl+H in conchy-files)",
            this.config.show_hidden,
            move |val, cx| page.update(cx, |p, cx| p.change(FilesChange::ShowHidden(val), cx)),
            cx,
        );
    }

    {
        let page = page.clone();
        rows::toggle(
            form,
            "files-folders-first",
            "Folders first",
            "Always list directories before files",
            this.config.folders_first,
            move |val, cx| page.update(cx, |p, cx| p.change(FilesChange::FoldersFirst(val), cx)),
            cx,
        );
    }

    {
        let page = page.clone();
        let selected = match this.config.sort_by {
            SortBy::Name => 0,
            SortBy::Size => 1,
            SortBy::Type => 2,
            SortBy::Modified => 3,
        };
        rows::choice(
            form,
            "files-sort-by",
            "Sort by",
            "Default column used to sort directory entries",
            vec![
                "Name".into(),
                crate::language::text("Size").into(),
                "Type".into(),
                "Modified".into(),
            ],
            Some(selected),
            move |ix, cx| {
                let sort_by = match ix {
                    1 => SortBy::Size,
                    2 => SortBy::Type,
                    3 => SortBy::Modified,
                    _ => SortBy::Name,
                };
                page.update(cx, |p, cx| p.change(FilesChange::SortBy(sort_by), cx));
            },
            cx,
        );
    }

    {
        let page = page.clone();
        let selected = if this.config.sort_ascending { 0 } else { 1 };
        rows::choice(
            form,
            "files-sort-order",
            "Sort order",
            "Direction of the active sort column",
            vec!["Ascending".into(), "Descending".into()],
            Some(selected),
            move |ix, cx| {
                page.update(cx, |p, cx| {
                    p.change(FilesChange::SortAscending(ix == 0), cx)
                });
            },
            cx,
        );
    }

    {
        let page = page.clone();
        let selected = match this.config.folder_size {
            FolderSize::Items => 0,
            FolderSize::None => 1,
        };
        rows::choice(
            form,
            "files-folder-size",
            "Folder size",
            "Show item count for folders, or hide it for faster loading of large directories",
            vec!["Items".into(), crate::language::text("None").into()],
            Some(selected),
            move |ix, cx| {
                let mode = if ix == 1 {
                    FolderSize::None
                } else {
                    FolderSize::Items
                };
                page.update(cx, |p, cx| p.change(FilesChange::FolderSize(mode), cx));
            },
            cx,
        );
    }

    // -- Window ---------------------------------------------------------------
    rows::heading(form, "Window");

    {
        let page = page.clone();
        let val = f64::from(this.config.width);
        rows::number(
            form,
            Number {
                id: "files-window-width".into(),
                label: crate::language::text("Width"),
                description: "Initial window width",
                value: val,
                min: 300.0,
                max: val.max(2560.0),
                step: 20.0,
                unit: Some("px"),
                default: f64::from(defaults.width),
            },
            move |v, cx| {
                page.update(cx, |p, cx| {
                    p.change(FilesChange::Width(v.round() as u32), cx)
                });
            },
            cx,
        );
    }

    {
        let page = page.clone();
        let val = f64::from(this.config.height);
        rows::number(
            form,
            Number {
                id: "files-window-height".into(),
                label: crate::language::text("Height"),
                description: "Initial window height",
                value: val,
                min: 200.0,
                max: val.max(1600.0),
                step: 20.0,
                unit: Some("px"),
                default: f64::from(defaults.height),
            },
            move |v, cx| {
                page.update(cx, |p, cx| {
                    p.change(FilesChange::Height(v.round() as u32), cx)
                });
            },
            cx,
        );
    }

    {
        let page = page.clone();
        rows::number(
            form,
            Number {
                id: "files-sidebar-width".into(),
                label: "Sidebar width",
                description: "Places and mounts sidebar width",
                value: f64::from(this.config.sidebar_width),
                min: 100.0,
                max: 600.0,
                step: 10.0,
                unit: Some("px"),
                default: f64::from(defaults.sidebar_width),
            },
            move |v, cx| {
                page.update(cx, |p, cx| {
                    p.change(FilesChange::SidebarWidth(v.round() as u32), cx)
                });
            },
            cx,
        );
    }

    // -- Bottom panel ---------------------------------------------------------
    rows::heading(form, "Panel");

    {
        let page = page.clone();
        rows::toggle(
            form,
            "files-panel-visible",
            "Show bottom panel",
            "Disk usage map for folders and properties preview for files (Ctrl+I)",
            this.config.panel_visible,
            move |val, cx| page.update(cx, |p, cx| p.change(FilesChange::PanelVisible(val), cx)),
            cx,
        );
    }

    {
        let page = page.clone();
        let val = f64::from(this.config.panel_height);
        rows::number(
            form,
            Number {
                id: "files-panel-height".into(),
                label: "Panel height",
                description: "Height of the bottom disk usage and properties panel",
                value: val,
                min: 120.0,
                max: val.clamp(1000.0, 2000.0),
                step: 10.0,
                unit: Some("px"),
                default: f64::from(defaults.panel_height),
            },
            move |v, cx| {
                page.update(cx, |p, cx| {
                    p.change(FilesChange::PanelHeight(v.round() as u32), cx)
                });
            },
            cx,
        );
    }

    // -- Theme & Terminal -----------------------------------------------------
    rows::heading(form, "Appearance & Terminal");

    {
        let page = page.clone();
        rows::number(
            form,
            Number {
                id: "files-font-size".into(),
                label: crate::language::text("Font size"),
                description: "UI font size inside conchy-files",
                value: f64::from(this.config.font_size),
                min: 8.0,
                max: 32.0,
                step: 0.5,
                unit: Some("px"),
                default: f64::from(defaults.font_size),
            },
            move |v, cx| {
                page.update(cx, |p, cx| p.change(FilesChange::FontSize(v as f32), cx));
            },
            cx,
        );
    }

    {
        let current = this.config.icon_theme.clone();
        let subtitle: SharedString = current
            .clone()
            .unwrap_or_else(|| "System GTK icon theme".to_string())
            .into();
        let tag = current
            .as_ref()
            .map(|_| (SharedString::from("custom"), Color::Accent));
        let page_edit = page.clone();
        let initial = current.clone().unwrap_or_default();
        let mut actions = vec![
            Action::new("Set icon theme", move |_, cx| {
                let page = page_edit.clone();
                PromptPage::ask(
                    cx,
                    "Icon theme",
                    "e.g. Papirus-Dark",
                    crate::language::text("Save"),
                    initial.clone(),
                    |s| {
                        if s.trim().is_empty() {
                            Err("Icon theme name required".into())
                        } else {
                            Ok(())
                        }
                    },
                    move |value, cx| {
                        let clean = value.trim().to_string();
                        page.update(cx, |p, cx| {
                            p.change(FilesChange::IconTheme(Some(clean)), cx)
                        });
                        Outcome::Pop
                    },
                )
            })
            .icon(IconName::Pencil),
        ];
        if current.is_some() {
            let page_reset = page.clone();
            actions.push(
                Action::new("Follow GTK theme", move |_, cx| {
                    page_reset.update(cx, |p, cx| p.change(FilesChange::IconTheme(None), cx));
                    Outcome::Stay
                })
                .icon(IconName::RotateCcw),
            );
        }
        rows::entry(
            form,
            rows::Entry {
                icon: IconName::Palette,
                title: "Icon theme".into(),
                subtitle,
                tag,
            },
            actions,
            cx,
        );
    }

    {
        let current = this.config.terminal.clone();
        let subtitle: SharedString = current
            .clone()
            .unwrap_or_else(|| "Auto ($TERMINAL or first available)".to_string())
            .into();
        let tag = current
            .as_ref()
            .map(|_| (SharedString::from("custom"), Color::Accent));
        let page_edit = page.clone();
        let initial = current.clone().unwrap_or_default();
        let mut actions = vec![
            Action::new("Set terminal", move |_, cx| {
                let page = page_edit.clone();
                PromptPage::ask(
                    cx,
                    "Terminal command",
                    "e.g. foot, ghostty, kitty, alacritty",
                    crate::language::text("Save"),
                    initial.clone(),
                    |s| {
                        if s.trim().is_empty() {
                            Err("Terminal command required".into())
                        } else {
                            Ok(())
                        }
                    },
                    move |value, cx| {
                        let clean = value.trim().to_string();
                        page.update(cx, |p, cx| p.change(FilesChange::Terminal(Some(clean)), cx));
                        Outcome::Pop
                    },
                )
            })
            .icon(IconName::Pencil),
        ];
        if current.is_some() {
            let page_reset = page.clone();
            actions.push(
                Action::new("Reset to auto", move |_, cx| {
                    page_reset.update(cx, |p, cx| p.change(FilesChange::Terminal(None), cx));
                    Outcome::Stay
                })
                .icon(IconName::RotateCcw),
            );
        }
        rows::entry(
            form,
            rows::Entry {
                icon: IconName::Terminal,
                title: "Open Terminal Here".into(),
                subtitle,
                tag,
            },
            actions,
            cx,
        );
    }

    // -- Cache ----------------------------------------------------------------
    rows::heading(form, "Disk Usage Cache");

    {
        let page = page.clone();
        rows::toggle(
            form,
            "files-cache-enabled",
            "Enable cache",
            "Keep disk usage scan results between runs (~/.cache/conchy-files)",
            this.config.cache_enabled,
            move |val, cx| page.update(cx, |p, cx| p.change(FilesChange::CacheEnabled(val), cx)),
            cx,
        );
    }

    {
        let page = page.clone();
        let val = f64::from(this.config.cache_max_mb);
        rows::number(
            form,
            Number {
                id: "files-cache-max-mb".into(),
                label: "Maximum cache size",
                description: "Oldest entries are pruned when the cache exceeds this size",
                value: val,
                min: 1.0,
                max: val.clamp(1000.0, 100_000.0),
                step: 10.0,
                unit: Some("MB"),
                default: f64::from(defaults.cache_max_mb),
            },
            move |v, cx| {
                page.update(cx, |p, cx| {
                    p.change(FilesChange::CacheMaxMb(v.round().max(1.0) as u32), cx)
                });
            },
            cx,
        );
    }

    {
        let page = page.clone();
        let val = f64::from(this.config.cache_max_age_days);
        rows::number(
            form,
            Number {
                id: "files-cache-max-age-days".into(),
                label: "Maximum entry age",
                description: "Entries not opened for this many days are removed",
                value: val,
                min: 1.0,
                max: val.clamp(365.0, 3650.0),
                step: 1.0,
                unit: Some("days"),
                default: f64::from(defaults.cache_max_age_days),
            },
            move |v, cx| {
                page.update(cx, |p, cx| {
                    p.change(FilesChange::CacheMaxAgeDays(v.round().max(1.0) as u32), cx)
                });
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn edits_round_trip_and_preserve_comments_and_custom_actions() {
        let tmp = tempfile::tempdir().unwrap();
        let defaults_dir = tmp.path().join("defaults");
        let user_dir = tmp.path().join("user");
        fs::create_dir_all(&defaults_dir).unwrap();
        fs::create_dir_all(&user_dir).unwrap();

        let initial_user_kdl = r#"// User header comment
view {
    show-hidden false // keep my inline note
}

actions {
    action "Open in VS Code" {
        command "code %F"
        directories true
        background true
    }
    action "Shrink image" {
        command "magick %f -resize 50% %d/small-%n"
        types "image/*"
    }
}
"#;
        fs::write(user_dir.join("files.kdl"), initial_user_kdl).unwrap();

        let store = ConfigStore::with_dirs(Some(defaults_dir), Some(user_dir.clone()));

        // Initial load merges defaults with user file.
        let mut expected = load_files_config(&store);
        assert_eq!(expected, FilesConfig::default());

        let changes = vec![
            FilesChange::ShowHidden(true),
            FilesChange::FoldersFirst(false),
            FilesChange::SortBy(SortBy::Modified),
            FilesChange::SortAscending(false),
            FilesChange::FolderSize(FolderSize::None),
            FilesChange::Width(1400),
            FilesChange::Height(900),
            FilesChange::SidebarWidth(260),
            FilesChange::Terminal(Some("foot".into())),
            FilesChange::IconTheme(Some("Papirus-Dark".into())),
            FilesChange::FontSize(14.5),
            FilesChange::PanelVisible(true),
            FilesChange::PanelHeight(360),
            FilesChange::CacheEnabled(false),
            FilesChange::CacheMaxMb(250),
            FilesChange::CacheMaxAgeDays(14),
        ];

        for change in &changes {
            change.apply_local(&mut expected);
        }
        persist_changes(&store, &changes, false).unwrap();

        // Reload and parse via conchy_config::parse_files_config.
        let doc = store.load_effective_document(CHANNEL).unwrap();
        let parsed = parse_files_config(&doc).unwrap();
        assert_eq!(parsed, expected);

        // Verify user comments and custom `actions` block survived untouched.
        let raw = fs::read_to_string(user_dir.join("files.kdl")).unwrap();
        assert!(raw.contains("// User header comment"), "{raw}");
        assert!(raw.contains("// keep my inline note"), "{raw}");
        assert!(raw.contains("actions {"), "{raw}");
        assert!(raw.contains("action \"Open in VS Code\""), "{raw}");
        assert!(raw.contains("command \"code %F\""), "{raw}");
        assert!(raw.contains("action \"Shrink image\""), "{raw}");
        assert!(raw.contains("types \"image/*\""), "{raw}");

        // Clearing optional strings round-trips back to None.
        let clear = vec![FilesChange::Terminal(None), FilesChange::IconTheme(None)];
        persist_changes(&store, &clear, false).unwrap();
        let doc_after_clear = store.load_effective_document(CHANNEL).unwrap();
        let parsed_after_clear = parse_files_config(&doc_after_clear).unwrap();
        assert_eq!(parsed_after_clear.terminal, None);
        assert_eq!(parsed_after_clear.icon_theme, None);
        assert!(parsed_after_clear.show_hidden);
        assert_eq!(parsed_after_clear.sort_by, SortBy::Modified);
    }

    #[test]
    fn loads_defaults_when_user_file_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let defaults_dir = tmp.path().join("defaults");
        let user_dir = tmp.path().join("user");
        fs::create_dir_all(&defaults_dir).unwrap();
        fs::write(
            defaults_dir.join("files.kdl"),
            r#"
view {
    show-hidden true
    sort-by "size"
}
"#,
        )
        .unwrap();

        let store = ConfigStore::with_dirs(Some(defaults_dir), Some(user_dir.clone()));
        let loaded = load_files_config(&store);
        assert!(loaded.show_hidden);
        assert_eq!(loaded.sort_by, SortBy::Size);
        assert!(loaded.folders_first);
        assert!(!user_dir.join("files.kdl").exists());
    }
}
