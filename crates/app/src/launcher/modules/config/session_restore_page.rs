//! Session layout save/restore configuration (`session.kdl`: `session-restore` block).

use conchy_config::{
    SessionRestoreConfig, SessionRestoreMode, ast, parse_session_config, store::ConfigStore,
};
use gpui::{App, Context, Entity, SharedString};
use ui::{Color, IconName};

use super::prompt_page::PromptPage;
use super::settings_form::{self as rows};
use crate::launcher::action::{Action, Outcome};
use crate::launcher::content::{Detail, Form, Item};

pub struct SessionRestorePage {
    config: SessionRestoreConfig,
    notice: Option<(String, bool)>,
}

impl SessionRestorePage {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            config: SessionRestoreConfig::default(),
            notice: None,
        };
        this.load();
        this
    }

    fn load(&mut self) {
        let store = ConfigStore::open(None);
        if let Ok(doc) = store.load_effective_document("session")
            && let Ok(parsed) = parse_session_config(&doc)
        {
            self.config = parsed.restore;
        }
    }

    fn persist_mode(&mut self, mode: SessionRestoreMode, cx: &mut Context<Self>) {
        self.config.mode = mode;
        let val = match mode {
            SessionRestoreMode::Off => "off",
            SessionRestoreMode::Ask => "ask",
            SessionRestoreMode::Always => "always",
        };
        let store = ConfigStore::open(None);
        self.notice = match store.set("session", "session-restore.mode", val) {
            Ok(()) => Some(("Saved to session.kdl".into(), false)),
            Err(e) => Some((format!("{e:#}"), true)),
        };
        cx.notify();
    }

    fn persist_timeout(&mut self, secs: u64, cx: &mut Context<Self>) {
        self.config.slot_timeout_secs = secs;
        let store = ConfigStore::open(None);
        self.notice = match store.set("session", "session-restore.slot-timeout", &secs.to_string())
        {
            Ok(()) => Some(("Saved slot timeout".into(), false)),
            Err(e) => Some((format!("{e:#}"), true)),
        };
        cx.notify();
    }

    fn persist_exclude(&mut self, exclude: Vec<String>, cx: &mut Context<Self>) {
        self.config.exclude = exclude;
        let quoted = self
            .config
            .exclude
            .iter()
            .map(|s| format!("\"{}\"", s.replace('"', "\\\"")))
            .collect::<Vec<_>>()
            .join(" ");
        let store = ConfigStore::open(None);
        let res = store.load_document("session").and_then(|mut doc| {
            let block_str = format!("session-restore {{\n    exclude {quoted}\n}}\n");
            let overlay: kdl::KdlDocument = block_str.parse()?;
            ast::merge_documents_mut(&mut doc, &overlay);
            store.save_document("session", &doc)
        });
        self.notice = match res {
            Ok(()) => Some(("Updated exclusion list".into(), false)),
            Err(e) => Some((format!("{e:#}"), true)),
        };
        cx.notify();
    }
}

pub fn item(page: &Entity<SessionRestorePage>) -> Item {
    let page = page.clone();
    Item::new("session-restore", crate::language::text("Session restore"))
        .subtitle(crate::language::text(
            "Save and restore workspace columns and open applications",
        ))
        .icon(IconName::Layout)
        .keywords("session restore layout workspaces columns save resume exclude")
        .actions(super::system::edit())
        .detail(Detail::new().form(move |form, cx| render_form(form, &page, cx)))
}

fn render_form(form: &mut Form, page: &Entity<SessionRestorePage>, cx: &App) {
    let this = page.read(cx);
    rows::title(
        form,
        crate::language::text("Session Layout Restore"),
        crate::language::text(
            "Controls whether conchy-wm saves and restores workspaces, column widths, and apps",
        ),
    );

    let selected_idx = match this.config.mode {
        SessionRestoreMode::Off => 0,
        SessionRestoreMode::Ask => 1,
        SessionRestoreMode::Always => 2,
    };
    let page_mode = page.clone();
    rows::choice(
        form,
        "session-restore-mode",
        crate::language::text("Restore on login"),
        crate::language::text(
            "Off disables layout restore; Ask prompts on startup; Always launches automatically",
        ),
        vec![
            crate::language::text("Off").into(),
            crate::language::text("Ask").into(),
            crate::language::text("Always").into(),
        ],
        Some(selected_idx),
        move |ix, cx| {
            let mode = match ix {
                0 => SessionRestoreMode::Off,
                2 => SessionRestoreMode::Always,
                _ => SessionRestoreMode::Ask,
            };
            page_mode.update(cx, |p, cx| p.persist_mode(mode, cx));
        },
        cx,
    );

    let page_to = page.clone();
    rows::number(
        form,
        rows::Number {
            id: "session-restore-timeout".into(),
            label: crate::language::text("Slot reservation timeout"),
            description: crate::language::text(
                "Seconds conchy-wm holds workspace/column slots waiting for restored apps",
            ),
            value: this.config.slot_timeout_secs as f64,
            min: 5.0,
            max: 120.0,
            step: 5.0,
            unit: Some("s"),
            default: 20.0,
        },
        move |val, cx| {
            page_to.update(cx, |p, cx| p.persist_timeout(val.round() as u64, cx));
        },
        cx,
    );

    if let Some((msg, err)) = &this.notice {
        rows::note(
            form,
            SharedString::from(msg.clone()),
            if *err { Color::Error } else { Color::Muted },
        );
    }

    let page_add = page.clone();
    let current_excl = this.config.exclude.clone();
    rows::action(
        form,
        "Add excluded app_id…",
        "Skip saving or relaunching a matching Wayland app_id",
        move |_, cx| {
            let page = page_add.clone();
            let list = current_excl.clone();
            PromptPage::ask(
                cx,
                "Exclude app_id",
                "e.g. conchy-shot",
                "Exclude",
                String::new(),
                |s| {
                    if s.trim().is_empty() {
                        Err("app_id required".into())
                    } else {
                        Ok(())
                    }
                },
                move |app_id, cx| {
                    let mut next = list.clone();
                    let clean = app_id.trim().to_string();
                    if !next.contains(&clean) {
                        next.push(clean);
                    }
                    page.update(cx, |p, cx| p.persist_exclude(next, cx));
                    Outcome::Pop
                },
            )
        },
        cx,
    );

    rows::heading(form, "Excluded App IDs");
    for id in &this.config.exclude {
        let page_rm = page.clone();
        let list_rm = this.config.exclude.clone();
        let target = id.clone();
        rows::entry(
            form,
            rows::Entry {
                icon: IconName::Square,
                title: SharedString::from(id.clone()),
                subtitle: "Excluded from layout capture & restore".into(),
                tag: None,
            },
            vec![
                Action::new(crate::language::text("Remove"), move |_, cx| {
                    let next: Vec<String> =
                        list_rm.iter().filter(|x| *x != &target).cloned().collect();
                    page_rm.update(cx, |p, cx| p.persist_exclude(next.clone(), cx));
                    Outcome::Stay
                })
                .icon(IconName::Trash)
                .destructive(),
            ],
            cx,
        );
    }
}
