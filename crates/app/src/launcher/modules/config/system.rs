//! The rows of the settings list that are not in `shell.kdl`: network, sound,
//! mouse, displays, appearance and the rest. Every one is a row of the same list
//! with its form beside it, and Enter moves the keyboard into that form, like
//! for the shell's own sections: there are no pages to open.
//!
//! The state the forms read (what the hardware settings are now, what the
//! autostart folder holds) lives here, owned by the config page, and the page
//! redraws when any of it changes.

use std::rc::Rc;

use gpui::{App, AppContext, Context, Entity};
use ui::IconName;

use super::about_detail::{SystemInfo, get_system_info};
use super::appearance_model::AppearanceModel;
use super::autostart_page::AutostartPage;
use super::default_apps_page::DefaultAppsPage;
use super::displays_model::DisplayModel;
use super::files_page::FilesPage;
use super::input_model::InputModel;
use super::session_restore_page::{self, SessionRestorePage};
use super::terminal_page::TerminalPage;
use super::{
    about_page, appearance_page, autostart_page, bluetooth_page, default_apps_page, displays_page,
    files_page, keyboard_page, mouse_page, network_page, sound_page, terminal_page,
};
use crate::launcher::action::{Action, ActionPanel, Outcome};
use crate::launcher::content::Item;
use crate::state::{AppState, watch};

/// What Enter does on a row of the list: the keyboard goes into its form.
pub fn edit() -> ActionPanel {
    ActionPanel::new().action(
        Action::new(crate::language::text("Edit"), |_, _| Outcome::FocusDetail)
            .icon(IconName::ChevronRight),
    )
}

pub struct System {
    input: Entity<InputModel>,
    appearance: Entity<AppearanceModel>,
    displays: Entity<DisplayModel>,
    autostart: Entity<AutostartPage>,
    language: Entity<super::language_page::LanguagePage>,
    session_restore: Entity<SessionRestorePage>,
    default_apps: Entity<DefaultAppsPage>,
    files: Entity<FilesPage>,
    terminal: Entity<TerminalPage>,
    about: Rc<SystemInfo>,
}

impl System {
    pub fn new<V: 'static>(cx: &mut Context<V>) -> Self {
        let input = cx.new(InputModel::new);
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        let appearance = cx.new(AppearanceModel::new);
        cx.observe(&appearance, |_, _, cx| cx.notify()).detach();
        let displays = cx.new(DisplayModel::new);
        cx.observe(&displays, |_, _, cx| cx.notify()).detach();
        let autostart = cx.new(AutostartPage::new);
        cx.observe(&autostart, |_, _, cx| cx.notify()).detach();
        let language = cx.new(super::language_page::LanguagePage::new);
        cx.observe(&language, |_, _, cx| cx.notify()).detach();
        let session_restore = cx.new(SessionRestorePage::new);
        cx.observe(&session_restore, |_, _, cx| cx.notify())
            .detach();
        let default_apps = cx.new(|cx| DefaultAppsPage::new(cx));
        cx.observe(&default_apps, |_, _, cx| cx.notify()).detach();
        let files = cx.new(FilesPage::new);
        cx.observe(&files, |_, _, cx| cx.notify()).detach();
        let terminal = cx.new(TerminalPage::new);
        cx.observe(&terminal, |_, _, cx| cx.notify()).detach();

        let network = AppState::network(cx);
        watch(cx, network.subscribe(), |_, _, cx| cx.notify());
        let bluetooth = AppState::bluetooth(cx);
        watch(cx, bluetooth.subscribe(), |_, _, cx| cx.notify());
        let audio = AppState::audio(cx);
        watch(cx, audio.subscribe(), |_, _, cx| cx.notify());

        Self {
            input,
            appearance,
            displays,
            autostart,
            language,
            session_restore,
            default_apps,
            files,
            terminal,
            about: Rc::new(get_system_info()),
        }
    }

    /// The rows that belong to the "Appearance" group.
    pub fn appearance_items(&self, cx: &App) -> Vec<Item> {
        vec![appearance_page::item(&self.appearance, cx)]
    }

    /// The rows that belong to the "System" group, before the shell's own.
    pub fn system_items(&self, cx: &App) -> Vec<Item> {
        vec![
            network_page::item(),
            bluetooth_page::item(),
            sound_page::item(),
            mouse_page::item(&self.input, cx),
            super::language_page::item(&self.language),
            keyboard_page::item(&self.input, cx),
            displays_page::item(&self.displays, cx),
            default_apps_page::item(&self.default_apps),
            files_page::item(&self.files),
            terminal_page::item(&self.terminal),
            autostart_page::item(&self.autostart),
            session_restore_page::item(&self.session_restore),
        ]
    }

    /// Last of the "System" group.
    pub fn about_item(&self) -> Item {
        about_page::item(&self.about)
    }
}
