//! Terminal configuration (`~/.config/conchy/terminal.kdl` and `$XDG_CONFIG_HOME/starship.toml`).
//!
//! Reads effective settings through `conchy_config::ConfigStore` (layering
//! `/usr/share/conchy/defaults/terminal.kdl`, `/etc/conchy/terminal.kdl`, and
//! `~/.config/conchy/terminal.kdl`). Edits apply immediately in the UI and
//! persist via `org.conchy.Config` (`Set` on channel `"terminal"`), falling
//! back to direct atomic KDL persistence when the config daemon is not running.
//! Changing the Starship prompt preset also writes `starship.toml` atomically.

use std::ffi::OsStr;
use std::fs;
use std::mem::Discriminant;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, anyhow};
use conchy_config::{
    ConfigStore, FetchMode, PromptPreset, TerminalConfig, parse_terminal_config,
    render_starship_toml,
};
use gpui::{App, Context, Entity, SharedString};
use ui::{Color, IconName};

use super::change_queue::{ChangeQueue, Supersedes, kind_of};
use super::settings_form as rows;
use crate::launcher::content::{Detail, Form, Item};

const CHANNEL: &str = "terminal";

#[derive(Debug, Clone, PartialEq, Eq)]
enum TerminalChange {
    FetchMode(FetchMode),
    ShowLogo(bool),
    PromptPreset(PromptPreset),
    AutoHerdr(bool),
}

impl Supersedes for TerminalChange {
    type Kind = Discriminant<TerminalChange>;

    fn kind(&self) -> Self::Kind {
        kind_of(self)
    }
}

impl TerminalChange {
    fn apply_local(&self, cfg: &mut TerminalConfig) {
        match self {
            Self::FetchMode(v) => cfg.fetch_mode = *v,
            Self::ShowLogo(v) => cfg.show_logo = *v,
            Self::PromptPreset(v) => cfg.prompt_preset = *v,
            Self::AutoHerdr(v) => cfg.auto_herdr = *v,
        }
    }

    fn kdl_key_value(&self) -> (&'static str, String) {
        match self {
            Self::FetchMode(v) => ("fetch-mode", v.as_str().to_string()),
            Self::ShowLogo(v) => ("show-logo", v.to_string()),
            Self::PromptPreset(v) => ("prompt-preset", v.as_str().to_string()),
            Self::AutoHerdr(v) => ("auto-herdr", v.to_string()),
        }
    }
}

fn load_terminal_config(store: &ConfigStore) -> TerminalConfig {
    store
        .load_effective_document(CHANNEL)
        .and_then(|doc| parse_terminal_config(&doc))
        .unwrap_or_default()
}

fn starship_config_path() -> anyhow::Result<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME");
    resolve_starship_config_path(xdg.as_deref(), home.as_deref())
}

fn resolve_starship_config_path(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> anyhow::Result<PathBuf> {
    if let Some(xdg) = xdg_config_home.filter(|v| !v.is_empty()) {
        Ok(PathBuf::from(xdg).join("starship.toml"))
    } else if let Some(home) = home.filter(|v| !v.is_empty()) {
        Ok(PathBuf::from(home).join(".config").join("starship.toml"))
    } else {
        Err(anyhow!(
            "Unable to determine starship.toml path (XDG_CONFIG_HOME/HOME not set)"
        ))
    }
}

fn write_starship_toml_atomic(path: &Path, preset: PromptPreset) -> anyhow::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("Invalid path has no parent directory: {}", path.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("Failed to create directory: {}", parent.display()))?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("starship.toml");
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    fs::write(
        &tmp,
        crate::config::ansi_prompt(render_starship_toml(preset)),
    )
    .with_context(|| format!("Failed to write temp file: {}", tmp.display()))?;
    fs::rename(&tmp, path)
        .with_context(|| format!("Failed to move {} over {}", tmp.display(), path.display()))?;
    Ok(())
}

fn persist_changes(
    store: &ConfigStore,
    starship_path: Option<&Path>,
    batch: &[TerminalChange],
    use_bus: bool,
) -> anyhow::Result<()> {
    let mut prompt_preset_to_write = None;

    for change in batch {
        if let TerminalChange::PromptPreset(preset) = change {
            prompt_preset_to_write = Some(*preset);
        }
        let (key, value) = change.kdl_key_value();
        if use_bus && set_via_bus(key, &value).is_ok() {
            continue;
        }
        store.set(CHANNEL, key, &value)?;
    }

    if let Some(preset) = prompt_preset_to_write {
        let path = match starship_path {
            Some(path) => path.to_path_buf(),
            None => starship_config_path()?,
        };
        write_starship_toml_atomic(&path, preset)?;
    }

    Ok(())
}

fn set_via_bus(key: &str, value: &str) -> zbus::Result<()> {
    let conn = zbus::blocking::Connection::session()?;
    let proxy = conchy_config::bus::ConfigProxyBlocking::new(&conn)?;
    proxy.set(CHANNEL, key, value)
}

pub struct TerminalPage {
    config: TerminalConfig,
    notice: Option<(String, bool)>,
    pending_starship: bool,
    queue: ChangeQueue<TerminalChange>,
}

impl TerminalPage {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        let store = ConfigStore::open(None);
        Self {
            config: load_terminal_config(&store),
            notice: None,
            pending_starship: false,
            queue: ChangeQueue::default(),
        }
    }

    fn reload(&mut self) {
        let store = ConfigStore::open(None);
        self.config = load_terminal_config(&store);
    }

    fn change(&mut self, change: TerminalChange, cx: &mut Context<Self>) {
        change.apply_local(&mut self.config);
        self.notice = None;
        if matches!(change, TerminalChange::PromptPreset(_)) {
            self.pending_starship = true;
        }
        cx.notify();

        ChangeQueue::push(
            self,
            cx,
            |page| &mut page.queue,
            change,
            |_page, batch| {
                Box::new(move || {
                    let store = ConfigStore::open(None);
                    persist_changes(&store, None, &batch, true)
                })
            },
            |page, result, cx| {
                let wrote_starship = std::mem::take(&mut page.pending_starship);
                match result {
                    Ok(()) => {
                        let msg = if wrote_starship {
                            "Saved to terminal.kdl and starship.toml"
                        } else {
                            "Saved to terminal.kdl"
                        };
                        page.notice = Some((msg.into(), false));
                    }
                    Err(err) => {
                        tracing::warn!("Failed to save terminal settings: {err:#}");
                        page.notice = Some((format!("{err:#}"), true));
                        page.reload();
                    }
                }
                cx.notify();
            },
        );
    }
}

pub fn item(page: &Entity<TerminalPage>) -> Item {
    let page = page.clone();
    Item::new("terminal", crate::language::text("Terminal"))
        .subtitle(crate::language::text("Startup fetch, 3D Void logo, Starship prompt preset, and herdr auto-start"))
        .icon(IconName::Terminal)
        .keywords(
            "terminal ghostty shell fetch fastfetch 3d void logo starship prompt minimal informative two-line plain herdr",
        )
        .actions(super::system::edit())
        .detail(Detail::new().form(move |form, cx| render_form(form, &page, cx)))
}

fn render_form(form: &mut Form, page: &Entity<TerminalPage>, cx: &App) {
    let this = page.read(cx);

    rows::title(
        form,
        crate::language::text("Terminal"),
        crate::language::text(
            "Startup fetch, 3D Void logo, Starship prompt preset, and herdr auto-start",
        ),
    );

    if let Some((msg, err)) = &this.notice {
        rows::note(
            form,
            SharedString::from(msg.clone()),
            if *err { Color::Error } else { Color::Muted },
        );
    }

    // -- Startup Fetch --------------------------------------------------------
    rows::heading(form, "Startup Fetch");

    {
        let page = page.clone();
        let selected = match this.config.fetch_mode {
            FetchMode::ThreeDStatic => 0,
            FetchMode::ThreeDAnimated => 1,
            FetchMode::Fastfetch => 2,
            FetchMode::Off => 3,
        };
        rows::choice(
            form,
            "terminal-fetch-mode",
            "Startup Fetch",
            "System summary displayed when opening a new interactive terminal",
            vec![
                "3D Void + Conchy".into(),
                "3D Void (Animated)".into(),
                "Fastfetch".into(),
                crate::language::text("Off").into(),
            ],
            Some(selected),
            move |ix, cx| {
                let mode = match ix {
                    1 => FetchMode::ThreeDAnimated,
                    2 => FetchMode::Fastfetch,
                    3 => FetchMode::Off,
                    _ => FetchMode::ThreeDStatic,
                };
                page.update(cx, |p, cx| p.change(TerminalChange::FetchMode(mode), cx));
            },
            cx,
        );
    }

    {
        let page = page.clone();
        rows::toggle(
            form,
            "terminal-show-logo",
            "Show Fetch Logo",
            "Display the 3D Void or distribution logo alongside fetch output",
            this.config.show_logo,
            move |val, cx| page.update(cx, |p, cx| p.change(TerminalChange::ShowLogo(val), cx)),
            cx,
        );
    }

    // -- Prompt ---------------------------------------------------------------
    rows::heading(form, "Prompt");

    {
        let page = page.clone();
        let selected = match this.config.prompt_preset {
            PromptPreset::Informative => 0,
            PromptPreset::Minimal => 1,
            PromptPreset::TwoLine => 2,
            PromptPreset::Plain => 3,
        };
        rows::choice(
            form,
            "terminal-prompt-preset",
            "Prompt Style (Starship)",
            "Updates terminal.kdl and writes the selected preset to starship.toml",
            vec![
                "Informative".into(),
                "Minimal".into(),
                "Two-Line".into(),
                "Plain".into(),
            ],
            Some(selected),
            move |ix, cx| {
                let preset = match ix {
                    1 => PromptPreset::Minimal,
                    2 => PromptPreset::TwoLine,
                    3 => PromptPreset::Plain,
                    _ => PromptPreset::Informative,
                };
                page.update(cx, |p, cx| {
                    p.change(TerminalChange::PromptPreset(preset), cx)
                });
            },
            cx,
        );
    }

    // -- Session --------------------------------------------------------------
    rows::heading(form, "Session");

    {
        let page = page.clone();
        rows::toggle(
            form,
            "terminal-auto-herdr",
            "Auto-start Herdr",
            "Automatically start herdr when launching an interactive terminal",
            this.config.auto_herdr,
            move |val, cx| page.update(cx, |p, cx| p.change(TerminalChange::AutoHerdr(val), cx)),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_round_trip_and_preserve_comments() {
        let tmp = tempfile::tempdir().unwrap();
        let defaults_dir = tmp.path().join("defaults");
        let user_dir = tmp.path().join("conchy");
        let starship_path = tmp.path().join("starship.toml");
        fs::create_dir_all(&defaults_dir).unwrap();
        fs::create_dir_all(&user_dir).unwrap();

        let initial_user_kdl = r#"// User header comment
fetch-mode "3d-static" // keep my inline note
show-logo true
"#;
        fs::write(user_dir.join("terminal.kdl"), initial_user_kdl).unwrap();

        let store = ConfigStore::with_dirs(Some(defaults_dir), Some(user_dir.clone()));

        let mut expected = load_terminal_config(&store);
        assert_eq!(
            expected,
            TerminalConfig {
                fetch_mode: FetchMode::ThreeDStatic,
                ..TerminalConfig::default()
            }
        );

        // Changing non-prompt settings updates terminal.kdl without touching starship.toml.
        let non_prompt_changes = vec![
            TerminalChange::FetchMode(FetchMode::Fastfetch),
            TerminalChange::ShowLogo(false),
            TerminalChange::AutoHerdr(false),
        ];
        for change in &non_prompt_changes {
            change.apply_local(&mut expected);
        }
        persist_changes(&store, Some(&starship_path), &non_prompt_changes, false).unwrap();
        assert!(!starship_path.exists());

        let doc = store.load_effective_document(CHANNEL).unwrap();
        assert_eq!(parse_terminal_config(&doc).unwrap(), expected);

        // Changing prompt preset updates both terminal.kdl and starship.toml atomically.
        let prompt_change = vec![TerminalChange::PromptPreset(PromptPreset::TwoLine)];
        prompt_change[0].apply_local(&mut expected);
        persist_changes(&store, Some(&starship_path), &prompt_change, false).unwrap();

        let doc_after = store.load_effective_document(CHANNEL).unwrap();
        assert_eq!(parse_terminal_config(&doc_after).unwrap(), expected);

        let raw_kdl = fs::read_to_string(user_dir.join("terminal.kdl")).unwrap();
        assert!(raw_kdl.contains("// User header comment"), "{raw_kdl}");
        assert!(raw_kdl.contains("// keep my inline note"), "{raw_kdl}");
        assert!(raw_kdl.contains("fetch-mode \"fastfetch\""), "{raw_kdl}");
        assert!(raw_kdl.contains("show-logo false"), "{raw_kdl}");
        assert!(raw_kdl.contains("prompt-preset \"two-line\""), "{raw_kdl}");
        assert!(raw_kdl.contains("auto-herdr false"), "{raw_kdl}");

        let raw_starship = fs::read_to_string(&starship_path).unwrap();
        assert!(
            raw_starship.starts_with("# Managed by Conchy OS (;config -> Terminal)\n"),
            "{raw_starship}"
        );
        assert!(
            raw_starship.contains("# Preset: two-line"),
            "{raw_starship}"
        );
        let parsed_toml: toml::Table = toml::from_str(&raw_starship).expect("valid Starship TOML");
        assert!(parsed_toml.contains_key("format"));
        assert!(parsed_toml.contains_key("character"));
    }

    #[test]
    fn all_starship_presets_persist_as_valid_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let defaults_dir = tmp.path().join("defaults");
        let user_dir = tmp.path().join("conchy");
        let starship_path = tmp.path().join("starship.toml");
        fs::create_dir_all(&defaults_dir).unwrap();

        let store = ConfigStore::with_dirs(Some(defaults_dir), Some(user_dir.clone()));

        for preset in PromptPreset::ALL {
            persist_changes(
                &store,
                Some(&starship_path),
                &[TerminalChange::PromptPreset(preset)],
                false,
            )
            .unwrap();

            let loaded = load_terminal_config(&store);
            assert_eq!(loaded.prompt_preset, preset);

            let raw = fs::read_to_string(&starship_path).unwrap();
            assert!(
                raw.starts_with("# Managed by Conchy OS (;config -> Terminal)\n"),
                "preset {preset:?} missing managed header"
            );
            let parsed: toml::Table =
                toml::from_str(&raw).unwrap_or_else(|e| panic!("invalid TOML for {preset:?}: {e}"));
            assert!(parsed.get("format").and_then(|v| v.as_str()).is_some());
            assert!(parsed.get("character").and_then(|v| v.as_table()).is_some());
        }

        // Verify no stray temp files remain in the config directory.
        let leftover_tmps: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty(), "{leftover_tmps:?}");
    }

    #[test]
    fn loads_defaults_when_user_file_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        let defaults_dir = tmp.path().join("defaults");
        let user_dir = tmp.path().join("conchy");
        fs::create_dir_all(&defaults_dir).unwrap();
        fs::write(
            defaults_dir.join("terminal.kdl"),
            r#"
fetch-mode "3d-animated"
show-logo false
prompt-preset "minimal"
auto-herdr false
"#,
        )
        .unwrap();

        let store = ConfigStore::with_dirs(Some(defaults_dir), Some(user_dir.clone()));
        let loaded = load_terminal_config(&store);
        assert_eq!(loaded.fetch_mode, FetchMode::ThreeDAnimated);
        assert!(!loaded.show_logo);
        assert_eq!(loaded.prompt_preset, PromptPreset::Minimal);
        assert!(!loaded.auto_herdr);
        assert!(!user_dir.join("terminal.kdl").exists());
    }

    #[test]
    fn resolves_starship_path_from_xdg_or_home() {
        let xdg = resolve_starship_config_path(
            Some(OsStr::new("/tmp/xdg-cfg")),
            Some(OsStr::new("/tmp/home")),
        )
        .unwrap();
        assert_eq!(xdg, PathBuf::from("/tmp/xdg-cfg/starship.toml"));

        let fallback =
            resolve_starship_config_path(Some(OsStr::new("")), Some(OsStr::new("/tmp/home")))
                .unwrap();
        assert_eq!(fallback, PathBuf::from("/tmp/home/.config/starship.toml"));

        assert!(resolve_starship_config_path(None, None).is_err());
    }
}
