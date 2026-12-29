//! Keyboard-driven launcher. The launcher owns the window, the input, the
//! page stack, the selection and the drawing; pages (`modules/`) describe
//! their [`Content`](content::Content) and actions.

pub mod action;
pub mod config;
pub mod content;
mod detail;
mod matcher;
pub mod modules;
pub mod page;
mod route;
pub mod row;

use std::ops::Range;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, EntityId, FocusHandle, Focusable, MouseButton,
    Pixels, Point, ScrollHandle, SharedString, Size, Subscription, Window, WindowBounds,
    WindowKind, WindowOptions, div, layer_shell::*, prelude::*, px, relative, size,
};
use ui::patterns::{LauncherFrame, footer_hints};
use ui::{
    ActiveTheme, Color, Icon, IconSize, InputBuffer, Label, LabelCommon, Radius, ScrollStrategy,
    Scrollbar, Spacing, TextSize, ThumbnailCache, VirtualList, VirtualListScrollHandle,
    render_input_line, render_masked_input_line,
};

use self::action::{Action, ActionPanel, Outcome};
use self::content::{
    Chrome, Collection, Content, Control, Custom, Detail, Dropdown, EmptyView, Form, GridLayout,
    Item, ListLayout,
};
use self::matcher::{Ranked, Ranker};
use self::page::{ModuleDescriptor, ModuleMeta, Page};
use self::route::Route;
use crate::config::Config;
use crate::keybinds::{
    Backspace, Cancel, Confirm, CursorDown, CursorLeft, CursorRight, CursorUp, DeleteWordBack,
    PageDown, PageUp, Paste, SecondaryConfirm, SelectAll, SelectLeft, SelectRight, SelectWordLeft,
    SelectWordRight, ToggleActions, WordLeft, WordRight,
};

/// Rows to jump on Page Up/Down.
const ROWS_PER_PAGE: usize = 7;
/// Share of the width the list keeps beside an item's detail.
const DETAIL_SPLIT: f32 = 0.30;

#[derive(Clone, Copy)]
enum Layout {
    List {
        show_detail: bool,
        click_selects: bool,
    },
    Grid {
        columns: usize,
        aspect_ratio: f32,
    },
}

/// A page's content with the list/grid distinction folded into [`Layout`].
enum Body {
    Collection(Collection<Layout>),
    Detail(Detail),
    Custom(Custom),
}

impl From<Content> for Body {
    fn from(content: Content) -> Self {
        match content {
            Content::List(list) => Body::Collection(list.map_layout(
                |ListLayout {
                     show_detail,
                     click_selects,
                 }| Layout::List {
                    show_detail,
                    click_selects,
                },
            )),
            Content::Grid(grid) => Body::Collection(grid.map_layout(
                |GridLayout {
                     columns,
                     aspect_ratio,
                 }| Layout::Grid {
                    columns,
                    aspect_ratio,
                },
            )),
            Content::Detail(detail) => Body::Detail(detail),
            Content::Custom(custom) => Body::Custom(custom),
        }
    }
}

impl Body {
    fn chrome(&self) -> &Chrome {
        match self {
            Body::Collection(c) => &c.chrome,
            Body::Detail(d) => &d.chrome,
            Body::Custom(c) => &c.chrome,
        }
    }

    fn collection(&self) -> Option<&Collection<Layout>> {
        match self {
            Body::Collection(c) => Some(c),
            _ => None,
        }
    }

    fn dropdown(&self) -> Option<&Dropdown> {
        self.collection()?.dropdown.as_deref()
    }
}

/// A matched item, in display order.
struct Entry {
    section: usize,
    index: usize,
    highlights: Vec<usize>,
}

enum Row {
    Header(usize),
    /// Entries drawn side by side; one in a list.
    Items(Range<usize>),
}

/// A page pushed over the module, with what to restore when it pops.
struct Pushed {
    page: Page,
    _observe: Subscription,
    input: String,
    selected: Option<SharedString>,
    /// The control that had the keyboard in the detail form.
    detail_focus: Option<usize>,
}

/// The keyboard is in the selected item's [`Form`]: arrows move between its
/// controls instead of between the list's items.
struct DetailFocus {
    index: usize,
    /// The form's controls; empty until the first [`Launcher::refresh`]
    /// after a pop, which asks the form for them.
    controls: Vec<Control>,
}

#[derive(Default)]
struct ActionMenu {
    filter: String,
    selected: usize,
}

pub struct Launcher {
    input: InputBuffer,
    /// Only a module entered from the launcher has a launcher to return to.
    direct: bool,
    focus_handle: FocusHandle,
    /// Scroll state for detail and custom bodies.
    body_scroll: ScrollHandle,
    /// Scroll state for the detail pane beside a list.
    detail_scroll: ScrollHandle,
    list: VirtualListScrollHandle,
    registry: Vec<ModuleDescriptor>,
    metas: Vec<ModuleMeta>,
    /// Built on first route, so modules nobody opens never start their services.
    modules: Vec<Option<Page>>,
    subscriptions: Vec<Subscription>,
    stack: Vec<Pushed>,
    /// Input text the query was taken from, so it is parsed once per edit.
    routed_input: String,
    route: Route,
    body: Option<Body>,
    entries: Vec<Entry>,
    rows: Vec<Row>,
    /// The row each entry is drawn in.
    entry_rows: Vec<usize>,
    selected: usize,
    detail_focus: Option<DetailFocus>,
    /// Scroll the form to its focused control on the next frame.
    reveal_focus: bool,
    /// The page notified, or a search it filters itself changed.
    dirty: bool,
    /// The next rebuild starts at the top instead of keeping the selection.
    reset_selection: bool,
    /// Selected on the next rebuild, after a pop.
    restore: Option<SharedString>,
    menu: Option<ActionMenu>,
    ranker: Ranker,
    owner: EntityId,
}

impl Launcher {
    pub fn new(initial_input: Option<String>, cx: &mut Context<Self>) -> Self {
        let config = Config::global(cx).launcher.clone();
        let registry = modules::registry(&config.modules);
        let metas: Vec<ModuleMeta> = registry.iter().map(|d| d.meta.clone()).collect();
        let direct = initial_input.is_some();
        let input = InputBuffer::new(initial_input.unwrap_or_default());
        let routed_input = input.text().to_string();
        let route = route::route(&routed_input, &metas);

        let mut launcher = Launcher {
            input,
            direct,
            focus_handle: cx.focus_handle(),
            body_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            list: VirtualListScrollHandle::new(),
            modules: registry.iter().map(|_| None).collect(),
            registry,
            metas,
            subscriptions: Vec::new(),
            stack: Vec::new(),
            routed_input,
            route,
            body: None,
            entries: Vec::new(),
            rows: Vec::new(),
            entry_rows: Vec::new(),
            selected: 0,
            detail_focus: None,
            reveal_focus: false,
            dirty: true,
            reset_selection: true,
            restore: None,
            menu: None,
            ranker: Ranker::default(),
            owner: cx.entity_id(),
        };
        launcher.build_root(cx);
        launcher
    }

    /// Replace the input (IPC `--input`).
    pub fn set_input(&mut self, input: String, cx: &mut Context<Self>) {
        self.pop_to_root(cx);
        self.direct = true;
        self.menu = None;
        self.detail_focus = None;
        modules::config::select::close(cx);
        self.input.set_text(input);
        self.sync(cx);
        cx.notify();
    }

    fn build_root(&mut self, cx: &mut Context<Self>) {
        let ix = self.route.module;
        if self.modules.get(ix).is_some_and(Option::is_none) {
            let page = self.registry[ix].build(cx);
            self.subscriptions.push(page.observe(cx));
            self.modules[ix] = Some(page);
        }
    }

    fn current_page(&self) -> Option<&Page> {
        match self.stack.last() {
            Some(pushed) => Some(&pushed.page),
            None => self.modules.get(self.route.module)?.as_ref(),
        }
    }

    /// The search the current page sees: the input without the module
    /// prefix, or all of it on a pushed page.
    fn query(&self) -> &str {
        if self.stack.is_empty() {
            &self.route.query
        } else {
            self.input.text()
        }
    }

    pub(crate) fn page_notified(&mut self, page: EntityId, cx: &mut Context<Self>) {
        if self.current_page().map(Page::entity_id) == Some(page) {
            self.dirty = true;
            cx.notify();
        }
    }

    /// Re-route after an edit. Cheap when the text did not change.
    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.input.text() == self.routed_input {
            return;
        }
        self.routed_input = self.input.text().to_string();
        cx.notify();

        if self.stack.is_empty() {
            let route = route::route(&self.routed_input, &self.metas);
            if route == self.route {
                return;
            }
            let module_changed = route.module != self.route.module;
            self.route = route;
            if module_changed {
                self.build_root(cx);
                self.detail_focus = None;
                self.clear_body(cx);
                self.invalidate(true, cx);
                return;
            }
        }

        let filtered = self
            .body
            .as_ref()
            .and_then(Body::collection)
            .is_some_and(|c| c.filtering);
        if filtered {
            self.rank();
            self.select_first();
        } else {
            self.invalidate(true, cx);
        }
    }

    fn invalidate(&mut self, reset_selection: bool, cx: &mut Context<Self>) {
        self.dirty = true;
        self.reset_selection |= reset_selection;
        cx.notify();
    }

    fn clear_body(&mut self, cx: &mut Context<Self>) {
        modules::config::select::close(cx);
        self.body = None;
        self.entries.clear();
        self.rows.clear();
        self.entry_rows.clear();
        self.menu = None;
    }

    /// Ask the page for its content again if it changed since the last time.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(page) = self.current_page().cloned() else {
            return;
        };
        let reset = std::mem::take(&mut self.reset_selection);
        let keep = match self.restore.take() {
            Some(id) => Some(id),
            None if !reset => self.selected_item().map(|item| item.id.clone()),
            None => None,
        };

        let query = self.query().to_string();
        self.body = Some(page.content(&query, cx).into());
        let rows_before = self.rows.len();
        self.rank();

        if let Some(id) = keep
            && let Some(pos) = self
                .entries
                .iter()
                .position(|entry| self.item(entry).is_some_and(|item| item.id == id))
        {
            self.selected = pos;
        }
        if reset {
            self.select_first();
        } else {
            self.selected = self.selected.min(self.entries.len().saturating_sub(1));
            if self.rows.len() != rows_before {
                self.scroll_to_selected();
            }
        }
        self.sync_detail_focus(cx);
    }

    /// The selected item's form, if it has one.
    fn selected_form(&self) -> Option<content::FormBuilder> {
        self.selected_item()?.detail.as_ref()?.form.clone()
    }

    /// The form's controls, in drawing order.
    fn form_controls(&self, cx: &App) -> Vec<Control> {
        let Some(build) = self.selected_form() else {
            return Vec::new();
        };
        let mut form = Form::new(None);
        build(&mut form, cx);
        form.controls
    }

    /// Move the keyboard into the selected item's form; false if it has none.
    fn focus_detail(&mut self, cx: &mut Context<Self>) -> bool {
        let controls = self.form_controls(cx);
        if controls.is_empty() {
            return false;
        }
        self.detail_focus = Some(DetailFocus { index: 0, controls });
        self.reveal_focus = true;
        cx.notify();
        true
    }

    /// Ask the form for its controls again, after the page changed, and drop
    /// the focus if the form is gone.
    fn sync_detail_focus(&mut self, cx: &App) {
        let Some(index) = self.detail_focus.as_ref().map(|focus| focus.index) else {
            return;
        };
        let controls = self.form_controls(cx);
        self.detail_focus = (!controls.is_empty()).then(|| DetailFocus {
            index: index.min(controls.len() - 1),
            controls,
        });
    }

    /// Rank every section's items against the query and lay them out in
    /// rows.
    fn rank(&mut self) {
        self.entries.clear();
        self.rows.clear();
        self.entry_rows.clear();
        let query = self.query().to_string();
        let Some(Body::Collection(collection)) = &self.body else {
            return;
        };
        let columns = match collection.layout {
            Layout::Grid { columns, .. } => columns,
            Layout::List { .. } => 1,
        };

        let mut sections = collection.sections.iter().enumerate().collect::<Vec<_>>();
        // A direct settings title must beat a fuzzy keyword in an earlier group.
        if self.stack.is_empty()
            && self.metas[self.route.module].id == "config"
            && !query.trim().is_empty()
        {
            let needle = query.trim().to_lowercase();
            sections.sort_by_key(|(_, section)| {
                section
                    .items
                    .iter()
                    .map(|item| {
                        let title = item.title.to_lowercase();
                        if title == needle {
                            0
                        } else if title.starts_with(&needle) {
                            1
                        } else if title.contains(&needle) {
                            2
                        } else {
                            3
                        }
                    })
                    .min()
                    .unwrap_or(4)
            });
        }
        for (section_ix, section) in sections {
            let ranked = if collection.filtering {
                self.ranker.rank(&query, &section.items)
            } else {
                (0..section.items.len())
                    .map(|index| Ranked {
                        index,
                        highlights: Vec::new(),
                    })
                    .collect()
            };
            if ranked.is_empty() {
                continue;
            }
            if section.title.is_some() {
                self.rows.push(Row::Header(section_ix));
            }
            let start = self.entries.len();
            self.entries.extend(ranked.into_iter().map(|r| Entry {
                section: section_ix,
                index: r.index,
                highlights: r.highlights,
            }));
            let end = self.entries.len();
            for row_start in (start..end).step_by(columns) {
                let row_end = (row_start + columns).min(end);
                self.entry_rows
                    .extend(std::iter::repeat_n(self.rows.len(), row_end - row_start));
                self.rows.push(Row::Items(row_start..row_end));
            }
        }
    }

    fn select_first(&mut self) {
        self.selected = 0;
        self.list.scroll_to_item(0, ScrollStrategy::Top);
        self.body_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.detail_scroll.set_offset(gpui::point(px(0.), px(0.)));
    }

    fn item(&self, entry: &Entry) -> Option<&Item> {
        let collection = self.body.as_ref()?.collection()?;
        collection
            .sections
            .get(entry.section)?
            .items
            .get(entry.index)
    }

    fn selected_item(&self) -> Option<&Item> {
        self.item(self.entries.get(self.selected)?)
    }

    /// The focused control's actions, else the selected item's, or the
    /// view's when it has none.
    fn current_actions(&self) -> Option<&ActionPanel> {
        if let Some(focus) = &self.detail_focus {
            return focus
                .controls
                .get(focus.index)
                .map(|control| &control.actions);
        }
        self.selected_item()
            .map(|item| &item.actions)
            .filter(|actions| !actions.is_empty())
            .or_else(|| Some(&self.body.as_ref()?.chrome().actions))
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(cx);
        let action = self
            .current_actions()
            .and_then(|actions| actions.get(ix))
            .cloned();
        if let Some(action) = action {
            self.run(&action, window, cx);
        }
    }

    fn run(&mut self, action: &Action, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let outcome = action.run(window, cx);
        self.apply_outcome(outcome, window, cx);
    }

    fn apply_outcome(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            Outcome::Close => close(window, cx),
            Outcome::Stay => cx.notify(),
            Outcome::FocusDetail => {
                self.focus_detail(cx);
            }
            Outcome::Push(page) => self.push(page, None, cx),
            Outcome::PushWithInput(page, input) => self.push(page, Some(input), cx),
            Outcome::Pop => self.pop(cx),
            Outcome::PopMany(count) => {
                for _ in 0..count {
                    self.pop(cx);
                }
            }
            Outcome::SetQuery(text) => {
                self.pop_to_root(cx);
                self.input.set_text(text);
                self.sync(cx);
            }
        }
    }

    fn push(&mut self, page: Page, input: Option<String>, cx: &mut Context<Self>) {
        let observe = page.observe(cx);
        self.stack.push(Pushed {
            page,
            _observe: observe,
            input: self.input.text().to_string(),
            selected: self.selected_item().map(|item| item.id.clone()),
            detail_focus: self.detail_focus.take().map(|focus| focus.index),
        });
        let text = input.unwrap_or_default();
        self.input.set_text(text.clone());
        self.input.select_all();
        self.routed_input = text;
        self.clear_body(cx);
        self.invalidate(true, cx);
    }

    fn pop(&mut self, cx: &mut Context<Self>) {
        if let Some(top) = self.stack.pop() {
            self.restore_below(top, cx);
        }
    }

    fn pop_to_root(&mut self, cx: &mut Context<Self>) {
        if !self.stack.is_empty() {
            let bottom = self.stack.swap_remove(0);
            self.stack.clear();
            self.restore_below(bottom, cx);
        }
    }

    fn restore_below(&mut self, popped: Pushed, cx: &mut Context<Self>) {
        self.input.set_text(popped.input.clone());
        self.routed_input = popped.input;
        self.restore = popped.selected;
        self.reveal_focus = popped.detail_focus.is_some();
        self.detail_focus = popped.detail_focus.map(|index| DetailFocus {
            index,
            controls: Vec::new(),
        });
        self.clear_body(cx);
        self.invalidate(false, cx);
    }

    fn navigate(&mut self, key: NavKey, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(cx);
        if self.menu.is_some() {
            return self.navigate_menu(key, window, cx);
        }
        if self.detail_focus.is_some() {
            return self.navigate_detail(key, window, cx);
        }

        let grid = self
            .body
            .as_ref()
            .and_then(Body::collection)
            .is_some_and(|c| matches!(c.layout, Layout::Grid { .. }));
        let count = self.entries.len();
        match key {
            NavKey::Enter => return self.activate(0, window, cx),
            NavKey::Left | NavKey::Right
                if self.input.is_empty()
                    && let Some(dropdown) = self.body.as_ref().and_then(Body::dropdown) =>
            {
                let step = if key == NavKey::Left { -1 } else { 1 };
                if let Some(value) = dropdown.step(step) {
                    let on_change = dropdown.on_change.clone();
                    on_change(value, window, cx);
                }
            }
            NavKey::Left | NavKey::Right | NavKey::Up | NavKey::Down if self.power_overview() => {
                let top = self.entries.partition_point(|entry| entry.section == 0);
                let split = self.entries.partition_point(|entry| entry.section < 2);
                self.selected = power_neighbor(self.selected, top, split, count, key);
            }
            NavKey::Left if grid => self.selected = self.selected.saturating_sub(1),
            NavKey::Right if grid => {
                self.selected = (self.selected + 1).min(count.saturating_sub(1));
            }
            // An empty search has no cursor to move: → goes into the form.
            NavKey::Right if self.input.is_empty() && self.selected_form().is_some() => {
                self.focus_detail(cx);
                return;
            }
            NavKey::Left => self.input.move_left(false),
            NavKey::Right => self.input.move_right(false),
            _ if count == 0 => {}
            // A list wraps; a grid stops at its edges.
            NavKey::Up if !grid => self.selected = (self.selected + count - 1) % count,
            NavKey::Down if !grid => self.selected = (self.selected + 1) % count,
            NavKey::Up => self.move_row(false),
            NavKey::Down => self.move_row(true),
        }
        if matches!(key, NavKey::Up | NavKey::Down) {
            self.detail_scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
        self.scroll_to_selected();
        cx.notify();
    }

    /// Keys while the keyboard is in a form: ↑ ↓ between controls, ← →
    /// step the control, Enter and the rest run its actions.
    fn navigate_detail(&mut self, key: NavKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = &mut self.detail_focus else {
            return;
        };
        let count = focus.controls.len();
        match key {
            NavKey::Enter => return self.activate(0, window, cx),
            _ if count == 0 => {}
            NavKey::Up => focus.index = (focus.index + count - 1) % count,
            NavKey::Down => focus.index = (focus.index + 1) % count,
            NavKey::Left | NavKey::Right => {
                let step = focus.controls[focus.index].step.as_ref();
                match (step, key) {
                    (Some((back, _)), NavKey::Left) => {
                        let action = back.clone();
                        return self.run(&action, window, cx);
                    }
                    (Some((_, forward)), _) => {
                        let action = forward.clone();
                        return self.run(&action, window, cx);
                    }
                    (None, NavKey::Left) => self.detail_focus = None,
                    (None, _) => {}
                }
            }
        }
        self.reveal_focus = true;
        cx.notify();
    }

    /// Move to the same column in the next or previous row of items.
    fn move_row(&mut self, down: bool) {
        let Some(&row) = self.entry_rows.get(self.selected) else {
            return;
        };
        let Row::Items(current) = &self.rows[row] else {
            return;
        };
        let column = self.selected - current.start;
        let mut rows: Box<dyn Iterator<Item = &Row>> = if down {
            Box::new(self.rows[row + 1..].iter())
        } else {
            Box::new(self.rows[..row].iter().rev())
        };
        if let Some(Row::Items(target)) = rows.find(|row| matches!(row, Row::Items(_))) {
            self.selected = (target.start + column).min(target.end - 1);
        }
    }

    fn page(&mut self, down: bool, cx: &mut Context<Self>) {
        self.refresh(cx);
        let count = self.entries.len();
        if count == 0 || self.menu.is_some() {
            return;
        }
        let columns = match self.body.as_ref().and_then(Body::collection) {
            Some(Collection {
                layout: Layout::Grid { columns, .. },
                ..
            }) => *columns,
            _ => 1,
        };
        let step = ROWS_PER_PAGE * columns;
        self.selected = if down {
            (self.selected + step).min(count - 1)
        } else {
            self.selected.saturating_sub(step)
        };
        self.detail_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.scroll_to_selected();
        cx.notify();
    }

    fn scroll_to_selected(&self) {
        let Some(&row) = self.entry_rows.get(self.selected) else {
            return;
        };
        // The first entry brings its section header along.
        let row = if self.selected == 0 { 0 } else { row };
        self.list.scroll_to_item(row, ScrollStrategy::Nearest);
    }

    fn edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut InputBuffer)) {
        if self.menu.is_some() {
            return;
        }
        // Typing is for the search; the form has no text of its own.
        self.detail_focus = None;
        edit(&mut self.input);
        self.sync(cx);
        cx.notify();
    }

    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        match &mut self.menu {
            Some(menu) => {
                menu.filter.push_str(text);
                menu.selected = 0;
                cx.notify();
            }
            None => self.edit(cx, |input| input.insert_str(text)),
        }
    }

    fn backspace(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            menu.filter.pop();
            menu.selected = 0;
            cx.notify();
        } else if self.input.is_empty() && !self.stack.is_empty() {
            self.pop(cx);
        } else {
            self.edit(cx, InputBuffer::backspace);
        }
    }

    fn can_return_to_launcher(&self) -> bool {
        self.route.can_return_to_launcher(self.direct, &self.metas)
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An open select on a config form goes first; it cannot hold the
        // keyboard focus itself, since the input keeps it.
        if modules::config::select::close(cx) {
            return;
        }
        if self.menu.take().is_some() || self.detail_focus.take().is_some() {
            cx.notify();
        } else if !self.stack.is_empty() {
            self.pop(cx);
        } else if self.can_return_to_launcher() {
            self.edit(cx, InputBuffer::clear);
        } else {
            close(window, cx);
        }
    }

    /// Whether Tab and the right click open the actions menu here.
    fn menu_enabled(&self) -> bool {
        self.body.as_ref().is_none_or(|body| !body.chrome().no_menu)
    }

    fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
        if !self.menu_enabled() {
            return;
        }
        modules::config::select::close(cx);
        self.menu = match self.menu {
            Some(_) => None,
            None => self
                .current_actions()
                .is_some_and(|actions| !actions.is_empty())
                .then(ActionMenu::default),
        };
        cx.notify();
    }

    /// The actions the menu filter keeps, with their section titles.
    fn menu_actions(&self) -> Vec<(Option<SharedString>, Action)> {
        let filter = self
            .menu
            .as_ref()
            .map(|menu| menu.filter.to_lowercase())
            .unwrap_or_default();
        let Some(actions) = self.current_actions() else {
            return Vec::new();
        };
        actions
            .sections
            .iter()
            .flat_map(|section| {
                section
                    .actions
                    .iter()
                    .map(|action| (section.title.clone(), action.clone()))
            })
            .filter(|(_, action)| action.title.to_lowercase().contains(&filter))
            .collect()
    }

    fn navigate_menu(&mut self, key: NavKey, window: &mut Window, cx: &mut Context<Self>) {
        let actions = self.menu_actions();
        let Some(menu) = &mut self.menu else { return };
        let count = actions.len();
        match key {
            NavKey::Enter => {
                if let Some((_, action)) = actions.get(menu.selected) {
                    self.run(action, window, cx);
                }
                return;
            }
            _ if count == 0 => {}
            NavKey::Up => menu.selected = (menu.selected + count - 1) % count,
            NavKey::Down => menu.selected = (menu.selected + 1) % count,
            NavKey::Left | NavKey::Right => {}
        }
        cx.notify();
    }

    /// Run the current action bound to `keystroke`, if any.
    fn run_shortcut(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.refresh(cx);
        let action = self
            .current_actions()
            .and_then(|actions| actions.iter().find(|a| a.matches(keystroke)))
            .cloned();
        match action {
            Some(action) => {
                self.run(&action, window, cx);
                true
            }
            None => false,
        }
    }

    fn placeholder(&self) -> String {
        if let Some(placeholder) = self
            .body
            .as_ref()
            .and_then(|b| b.chrome().placeholder.clone())
        {
            return placeholder.to_string();
        }
        if !self.stack.is_empty() {
            return "Search...".to_string();
        }
        let default = self.metas.iter().find(|meta| meta.default);
        let help = self.metas.iter().find(|meta| meta.id == "help");
        match (default, help) {
            (Some(default), Some(help)) => format!(
                "Search {} or type {} for commands...",
                default.name.to_lowercase(),
                help.prefix
            ),
            _ => "Search...".to_string(),
        }
    }

    // Subpages and filtered results use the regular, scrollable list.
    fn power_overview(&self) -> bool {
        self.stack.is_empty()
            && self.metas[self.route.module].id == "power"
            && self.query().is_empty()
    }

    /// Keep navigation hints short enough to leave room for actions.
    fn footer_left(&self) -> String {
        if self.detail_focus.is_some() {
            return crate::language::tr("↑ ↓ to move between settings", "↑ ↓ Выбор настройки")
                .to_string();
        }
        if !self.stack.is_empty() {
            return crate::language::tr("Esc to go back", "Esc Назад").to_string();
        }
        let meta = &self.metas[self.route.module];
        if self.power_overview() && self.entries.iter().any(|e| e.section == 2) {
            return crate::language::tr("↑ ↓  Select   ← →  Column", "↑ ↓  Выбор   ← →  Колонка")
                .into();
        }
        if meta.default {
            return self
                .metas
                .iter()
                .find(|m| m.id == "help")
                .map(|m| {
                    format!(
                        "{}  {}",
                        m.prefix,
                        crate::language::tr("Commands", "Команды")
                    )
                })
                .unwrap_or_default();
        }
        crate::language::tr("↑ ↓  Navigate", "↑ ↓  Перемещение").into()
    }

    fn footer_right(&self) -> Vec<(SharedString, SharedString)> {
        let back: SharedString = if self.stack.is_empty()
            && self.detail_focus.is_none()
            && !self.can_return_to_launcher()
        {
            crate::language::text("Close").into()
        } else {
            crate::language::text("Back").into()
        };
        if self.menu.is_some() {
            return vec![
                (
                    crate::language::tr("Run", "Выполнить").into(),
                    "Enter".into(),
                ),
                (crate::language::text("Close").into(), "Esc".into()),
            ];
        }
        let mut hints: Vec<(SharedString, SharedString)> = Vec::new();
        if let Some(actions) = self.current_actions() {
            if self.menu_enabled() {
                hints.extend(
                    actions
                        .iter()
                        .zip(["Enter", "Shift Enter"])
                        .map(|(action, key)| (action.title.clone(), key.into())),
                );
                if actions.iter().nth(1).is_some() {
                    hints.push((crate::language::text("Actions").into(), "Tab".into()));
                }
            } else {
                hints.extend(actions.iter().enumerate().filter_map(|(ix, action)| {
                    let key = if ix == 0 {
                        Some("Enter".into())
                    } else {
                        action.shortcut_label()
                    };
                    Some((action.title.clone(), key?))
                }));
            }
        }
        if self.input.is_empty() && self.body.as_ref().and_then(Body::dropdown).is_some() {
            hints.push(("Filter".into(), "← →".into()));
        }
        if let Some(focus) = &self.detail_focus
            && focus
                .controls
                .get(focus.index)
                .is_some_and(|control| control.step.is_some())
        {
            hints.push(("Adjust".into(), "← →".into()));
        }
        hints.push((back, "Esc".into()));
        hints
    }

    fn render_row(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (Some(row), Some(Body::Collection(collection))) = (self.rows.get(ix), &self.body)
        else {
            return div().into_any_element();
        };
        let range = match row {
            Row::Header(section) => {
                return row::section_header(&collection.sections[*section], ix == 0);
            }
            Row::Items(range) => range.clone(),
        };

        let click_selects = matches!(
            collection.layout,
            Layout::List {
                click_selects: true,
                ..
            }
        );
        let page = self.current_page();
        let (columns, content_size, compact) = match collection.layout {
            Layout::List { show_detail, .. } => (1, size(px(0.), px(0.)), show_detail),
            Layout::Grid {
                columns,
                aspect_ratio,
            } => {
                let gap = Spacing::Medium.pixels();
                let width = (window.viewport_size().width - gap * 2. - gap * (columns - 1) as f32)
                    / columns as f32
                    // Cell padding and border.
                    - Spacing::XSmall.pixels() * 2.
                    - px(2.);
                (columns, size(width, width / aspect_ratio), false)
            }
        };

        let cells = range.clone().map(|entry_ix| {
            let entry = &self.entries[entry_ix];
            let item = &collection.sections[entry.section].items[entry.index];
            let selected = entry_ix == self.selected;
            let content = page
                .and_then(|page| page.render_item(item, selected, window, cx))
                .unwrap_or_else(|| {
                    if matches!(collection.layout, Layout::Grid { .. }) {
                        row::grid_cell(item, selected, content_size, self.owner, window, cx)
                    } else {
                        row::list_row(
                            item,
                            &entry.highlights,
                            selected,
                            compact,
                            self.owner,
                            window,
                            cx,
                        )
                    }
                });
            div()
                .id(("launcher-item", entry_ix))
                .overflow_hidden()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .flex()
                .flex_col()
                .justify_center()
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if this.selected != entry_ix {
                        this.detail_scroll.set_offset(gpui::point(px(0.), px(0.)));
                    }
                    this.selected = entry_ix;
                    this.detail_focus = None;
                    // A list with a detail pane is a master list: a click
                    // shows the item's pane, as selecting with the arrows
                    // does, and only a double click runs its action. A
                    // single click that changed a setting was a surprise.
                    if click_selects && event.click_count() < 2 {
                        cx.notify();
                    } else {
                        this.activate(0, window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        this.selected = entry_ix;
                        this.detail_focus = None;
                        this.menu = None;
                        this.toggle_menu(cx);
                    }),
                )
                .child(content)
        });
        let fillers = (range.len()..columns).map(|_| div().flex_1());

        div()
            .size_full()
            .flex()
            .when(matches!(collection.layout, Layout::Grid { .. }), |el| {
                el.gap(Spacing::Medium.pixels())
                    .px(Spacing::Medium.pixels())
                    .pb(Spacing::Small.pixels())
            })
            .children(cells)
            .children(fillers)
            .into_any_element()
    }

    fn render_body(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scroll = |child: AnyElement, handle: &ScrollHandle| {
            div()
                .id("launcher-scroll")
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(handle)
                .child(child)
                .into_any_element()
        };
        let Some(body) = &self.body else {
            return div().flex_1().into_any_element();
        };
        match body {
            Body::Detail(detail) => scroll(detail::render_detail(detail, cx), &self.body_scroll),
            Body::Custom(custom) => {
                scroll(custom.view.clone().into_any_element(), &self.body_scroll)
            }
            Body::Collection(collection) if self.entries.is_empty() => {
                let fallback = EmptyView::new("No results");
                let empty = match (&collection.empty, collection.chrome.loading) {
                    (Some(empty), _) => Some(empty),
                    (None, false) => Some(&fallback),
                    (None, true) => None,
                };
                row::empty_view(empty)
            }
            Body::Collection(collection) if self.power_overview() => {
                // Section 0 items (optional battery health row + modes row) span both columns.
                // The optional profile and charge sections share the space below.
                let top: Vec<_> = self
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| {
                        matches!(row, Row::Items(range) if self.entries[range.start].section == 0)
                    })
                    .map(|(ix, _)| {
                        div()
                            .w_full()
                            .h(px(56.))
                            .flex_none()
                            .px(px(5.))
                            .child(self.render_row(ix, window, cx))
                    })
                    .collect();
                let mut columns = div().flex().w_full().gap(px(12.));
                for (index, section) in collection.sections.iter().enumerate().skip(1) {
                    let mut rows = Vec::new();
                    for (ix, row) in self.rows.iter().enumerate() {
                        if let Row::Items(range) = row
                            && self.entries[range.start].section == index
                        {
                            rows.push(
                                div()
                                    .w_full()
                                    .h(px(54.))
                                    .flex_none()
                                    .overflow_hidden()
                                    .child(self.render_row(ix, window, cx)),
                            );
                        }
                    }
                    if rows.is_empty() {
                        continue;
                    }
                    columns = columns.child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .p(px(5.))
                            .child(
                                div()
                                    .px(px(8.))
                                    .h(px(40.))
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .children(
                                        section
                                            .title
                                            .clone()
                                            .map(|title| Label::new(title).size(TextSize::Small)),
                                    )
                                    .children(section.subtitle.clone().map(|sub| {
                                        Label::new(sub)
                                            .size(TextSize::XSmall)
                                            .color(Color::Muted)
                                            .truncate()
                                    })),
                            )
                            .children(rows),
                    );
                }
                let overview = div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .gap(px(6.))
                    .children(top)
                    .child(columns);
                scroll(overview.into_any_element(), &self.body_scroll)
            }
            Body::Collection(collection) => {
                let this = cx.entity().downgrade();
                // Uniform rows must accommodate two lines even when the
                // first result only has a title.
                let measured = match collection.layout {
                    Layout::List {
                        show_detail: false, ..
                    } => self
                        .entries
                        .iter()
                        .position(|entry| {
                            let item = &collection.sections[entry.section].items[entry.index];
                            item.subtitle.is_some() && !item.id.starts_with("vpnx-ctrl-")
                        })
                        .map(|i| self.entry_rows[i]),
                    _ => None,
                }
                .or_else(|| {
                    self.rows
                        .iter()
                        .position(|row| matches!(row, Row::Items(_)))
                });
                // The list sizes itself from its own style, so it needs a
                // parent with a definite height.
                let list = div().size_full().child(
                    VirtualList::new(
                        "launcher-list",
                        self.rows.len(),
                        move |range: Range<usize>, window, cx| {
                            this.update(cx, |this, cx| {
                                range
                                    .map(|ix| this.render_row(ix, window, cx))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                        },
                    )
                    .width_from_item(measured)
                    .track_scroll(self.list.clone())
                    .size_full(),
                );
                let Layout::List {
                    show_detail: true, ..
                } = collection.layout
                else {
                    return div()
                        .flex_1()
                        .overflow_hidden()
                        .child(list)
                        .into_any_element();
                };
                let selected_detail = self.selected_item().and_then(|item| item.detail.as_ref());
                let form = selected_detail
                    .and_then(|detail| detail.form.as_ref())
                    .map(|build| {
                        let mut form =
                            Form::new(self.detail_focus.as_ref().map(|focus| focus.index));
                        build(&mut form, cx);
                        // Scrolls in this frame's prepaint, once the rows have bounds.
                        if self.reveal_focus
                            && let Some(row) = form.focused_row
                        {
                            self.detail_scroll.scroll_to_item(row);
                        }
                        form.rows
                    });
                let detail = match form {
                    Some(_) => None,
                    None => selected_detail.map(|detail| detail::render_detail(detail, cx)),
                };
                div()
                    .flex_1()
                    .overflow_hidden()
                    .flex()
                    .child(
                        div()
                            .w(relative(if self.metas[self.route.module].id == "config" {
                                0.245
                            } else {
                                DETAIL_SPLIT
                            }))
                            .flex_none()
                            .h_full()
                            .child(list),
                    )
                    .child(
                        div()
                            .w(px(1.))
                            .h_full()
                            .bg(cx.theme().colors().border_variant),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .relative()
                            .child(
                                div()
                                    .id("launcher-detail")
                                    .size_full()
                                    .overflow_hidden()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.detail_scroll)
                                    // A form's rows are the scroll container's own
                                    // children, which is what scrolling to one needs.
                                    .when(form.is_some(), |el| {
                                        el.flex().flex_col().p(Spacing::XLarge.pixels())
                                    })
                                    .children(detail)
                                    .children(form.into_iter().flatten()),
                            )
                            // Overlaid on the pane's padding like the list's
                            // bar, so content never shifts when it appears;
                            // sized from the last frame, so it shows once the
                            // content has overflowed.
                            .when(self.detail_scroll.max_offset().y > px(0.), |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right_0()
                                        .child(Scrollbar::vertical(self.detail_scroll.clone())),
                                )
                            }),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let colors = cx.theme().colors();
        let actions = self.menu_actions();
        let mut children = Vec::new();
        let mut last_section: Option<Option<SharedString>> = None;

        for (ix, (section, action)) in actions.into_iter().enumerate() {
            if last_section.as_ref() != Some(&section) {
                if let Some(title) = &section {
                    children.push(
                        div()
                            .px(Spacing::Medium.pixels())
                            .pt(Spacing::Small.pixels())
                            .child(
                                Label::new(SharedString::from(title.to_uppercase()))
                                    .size(TextSize::XSmall)
                                    .color(Color::Disabled),
                            )
                            .into_any_element(),
                    );
                }
                last_section = Some(section);
            }
            let selected = ix == menu.selected;
            let color = if action.destructive {
                Color::Error
            } else {
                Color::Default
            };
            let shortcut = action.shortcut_label();
            children.push(
                div()
                    .id(("launcher-action", ix))
                    .flex()
                    .items_center()
                    .gap(Spacing::Medium.pixels())
                    .px(Spacing::Medium.pixels())
                    .py(px(5.))
                    .rounded(Radius::Small.pixels())
                    .cursor_pointer()
                    .when(selected, |el| el.bg(colors.element_selected))
                    .when(!selected, |el| el.hover(|s| s.bg(colors.element_hover)))
                    .children(
                        action
                            .icon
                            .map(|icon| Icon::new(icon).size(IconSize::Small).color(color)),
                    )
                    .child(
                        div().flex_1().min_w(px(0.)).child(
                            Label::new(action.title.clone())
                                .size(TextSize::Small)
                                .color(color)
                                .truncate(),
                        ),
                    )
                    .children(shortcut.map(|shortcut| {
                        div()
                            .px(px(4.))
                            .py(px(1.))
                            .rounded(Radius::Small.pixels())
                            .bg(colors.element_background)
                            .child(
                                Label::new(shortcut)
                                    .size(TextSize::XSmall)
                                    .color(Color::Muted),
                            )
                    }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.run(&action, window, cx);
                    }))
                    .into_any_element(),
            );
        }

        let filter: SharedString = if menu.filter.is_empty() {
            "Search actions...".into()
        } else {
            menu.filter.clone().into()
        };
        Some(
            div()
                .absolute()
                .occlude()
                .right(Spacing::Large.pixels())
                .bottom(px(48.))
                .w(px(300.))
                .p(Spacing::XSmall.pixels())
                .rounded(Radius::Large.pixels())
                .border_1()
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(1.))
                .children(children)
                .child(
                    div()
                        .w_full()
                        .h(px(1.))
                        .my(Spacing::XSmall.pixels())
                        .bg(colors.border_variant),
                )
                .child(
                    div().px(Spacing::Medium.pixels()).py(px(3.)).child(
                        Label::new(filter)
                            .size(TextSize::Small)
                            .color(if menu.filter.is_empty() {
                                Color::Placeholder
                            } else {
                                Color::Default
                            }),
                    ),
                )
                .into_any_element(),
        )
    }

    pub fn target_size(&self, cx: &App) -> Size<Pixels> {
        let config = &Config::global(cx).launcher;
        if self.metas[self.route.module].id == "wallpaper"
            && let Some(Body::Collection(c)) = &self.body
            && let Layout::Grid {
                columns,
                aspect_ratio,
            } = c.layout
        {
            let count: usize = c.sections.iter().map(|s| s.items.len()).sum();
            let cfg = &config.modules.wallpaper;
            let w = cfg
                .width
                .unwrap_or((328. * columns as f32).clamp(470., 1100.));
            let rows = count.div_ceil(columns).clamp(1, 3);
            let h = (154. + rows as f32 * (w / columns as f32 / aspect_ratio + 28.)).min(780.);
            return Size::new(px(w), px(cfg.height.unwrap_or(h)));
        }
        if self.metas[self.route.module].id == "power"
            && crate::state::AppState::upower(cx)
                .get()
                .battery
                .as_ref()
                .is_some_and(services::BatteryData::is_laptop_battery)
        {
            return Size::new(px(632.), px(550.));
        }
        launcher_target_size(&self.route, &self.metas, config)
    }
}

pub fn launcher_target_size(
    route: &Route,
    metas: &[ModuleMeta],
    config: &config::LauncherConfig,
) -> Size<Pixels> {
    let module_id = metas.get(route.module).map(|m| m.id).unwrap_or("");
    if module_id == "keys" {
        return Size::new(px(748.), px(570.));
    }
    if module_id == "projection" {
        return Size::new(px(540.), px(418.));
    }
    if module_id == "calendar" {
        return Size::new(px(424.), px(428.));
    }
    if module_id == "power" {
        return Size::new(px(632.), px(488.));
    }
    let (mod_width, mod_height) = match module_id {
        "config" => (config.modules.config.width, config.modules.config.height),
        "apps" => (config.modules.apps.width, config.modules.apps.height),
        "clipboard" => (
            config.modules.clipboard.width,
            config.modules.clipboard.height,
        ),
        "wallpaper" => (
            config.modules.wallpaper.width,
            config.modules.wallpaper.height,
        ),
        "themes" => (config.modules.themes.width, config.modules.themes.height),
        "shell" => (config.modules.shell.width, config.modules.shell.height),
        _ => (None, None),
    };
    let (w, h) = match module_id {
        "vpnx" | "equalizer" | "mic" | "packages" | "kernel" | "snapshots" | "sysinfo"
        | "services" | "wallpaper" | "themes" => (984., 620.),
        "wifi" | "bluetooth" | "clipboard" | "help" | "mpris" | "calendar" => (820., 540.),
        _ => (0., 0.),
    };
    let width = mod_width.unwrap_or(config.width.max(w));
    let height = mod_height.unwrap_or(config.height.max(h));
    Size::new(px(width), px(height))
}

/// Navigation keys, after the launcher's own bindings resolved them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NavKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
}

/// Entries `0..top` are full-width overview rows (optional battery health + modes).
/// The first column occupies `top..split` and the second `split..count`.
/// Either column may be absent.
fn power_neighbor(current: usize, top: usize, split: usize, count: usize, key: NavKey) -> usize {
    if count == 0 {
        return 0;
    }
    if top >= count {
        return match key {
            NavKey::Down => (current + 1) % count,
            NavKey::Up => (current + count - 1) % count,
            _ => current.min(count - 1),
        };
    }
    if current < top {
        return match key {
            NavKey::Down => current + 1,
            NavKey::Up if current > 0 => current - 1,
            NavKey::Up => {
                if split > top {
                    split - 1
                } else {
                    count - 1
                }
            }
            NavKey::Right if split < count => split,
            _ => current,
        };
    }
    let (start, end) = if current < split {
        (top, split)
    } else {
        (split, count)
    };
    let last_top = top.saturating_sub(1);
    match key {
        NavKey::Down if current + 1 == end => 0,
        NavKey::Down => current + 1,
        NavKey::Up if current == start => last_top,
        NavKey::Up => current - 1,
        NavKey::Left if current >= split && top < split => (current - split + top).min(split - 1),
        NavKey::Right if current < split && split < count => (current - top + split).min(count - 1),
        _ => current,
    }
}

#[test]
fn power_overview_reaches_both_columns_from_modes() {
    assert_eq!(power_neighbor(0, 1, 5, 9, NavKey::Down), 1);
    assert_eq!(power_neighbor(0, 1, 5, 9, NavKey::Right), 5);
    assert_eq!(power_neighbor(1, 1, 5, 9, NavKey::Up), 0);
    assert_eq!(power_neighbor(5, 1, 5, 9, NavKey::Up), 0);
    assert_eq!(power_neighbor(2, 1, 5, 9, NavKey::Right), 6);
    assert_eq!(power_neighbor(8, 1, 4, 9, NavKey::Left), 3);
    assert_eq!(power_neighbor(8, 1, 5, 9, NavKey::Down), 0);
}

#[test]
fn power_overview_handles_missing_hardware() {
    assert_eq!(power_neighbor(2, 1, 3, 3, NavKey::Right), 2);
    assert_eq!(power_neighbor(0, 1, 3, 3, NavKey::Up), 2);
    assert_eq!(power_neighbor(0, 1, 1, 1, NavKey::Down), 0);
    assert_eq!(power_neighbor(0, 0, 0, 0, NavKey::Left), 0);
}

#[test]
fn power_overview_navigates_with_battery_header() {
    // top = 2 (0: battery, 1: modes), left col = 2..6, right col = 6..10
    assert_eq!(power_neighbor(0, 2, 6, 10, NavKey::Down), 1);
    assert_eq!(power_neighbor(1, 2, 6, 10, NavKey::Down), 2);
    assert_eq!(power_neighbor(1, 2, 6, 10, NavKey::Up), 0);
    assert_eq!(power_neighbor(0, 2, 6, 10, NavKey::Up), 5);
    assert_eq!(power_neighbor(0, 2, 6, 10, NavKey::Right), 6);
    assert_eq!(power_neighbor(2, 2, 6, 10, NavKey::Up), 1);
    assert_eq!(power_neighbor(6, 2, 6, 10, NavKey::Up), 1);
    assert_eq!(power_neighbor(3, 2, 6, 10, NavKey::Right), 7);
    assert_eq!(power_neighbor(9, 2, 6, 10, NavKey::Left), 5);
    assert_eq!(power_neighbor(9, 2, 6, 10, NavKey::Down), 0);

    // One column only (no charge limit section)
    assert_eq!(power_neighbor(0, 2, 6, 6, NavKey::Right), 0);
    assert_eq!(power_neighbor(3, 2, 6, 6, NavKey::Right), 3);

    // Top rows only (no profiles or charge limit)
    assert_eq!(power_neighbor(0, 2, 2, 2, NavKey::Down), 1);
    assert_eq!(power_neighbor(1, 2, 2, 2, NavKey::Down), 0);
    assert_eq!(power_neighbor(0, 2, 2, 2, NavKey::Up), 1);
}

fn close(window: &mut Window, cx: &mut App) {
    modules::config::select::close(cx);
    crate::windows::ShellWindows::set_launcher(cx, None);
    window.remove_window();
}

impl Focusable for Launcher {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let desired = self.target_size(cx);
        if window.viewport_size() != desired {
            window.resize(desired);
        }
        window.set_rem_size(cx.theme().font_size);
        if !self.focus_handle.contains_focused(window, cx) {
            self.focus_handle.focus(window, cx);
        }
        self.refresh(cx);

        let chrome = self.body.as_ref().map(Body::chrome);
        let badge = chrome
            .and_then(|chrome| chrome.title.clone())
            .unwrap_or_else(|| crate::language::text(self.metas[self.route.module].name).into());
        let loading = chrome.is_some_and(|chrome| chrome.loading);
        let masked_input = chrome.is_some_and(|chrome| chrome.masked_input);
        let header = self
            .current_page()
            .cloned()
            .and_then(|page| page.render_header(window, cx));
        let dropdown = match self.body.as_ref().and_then(Body::dropdown) {
            Some(dropdown) => {
                let trailing = dropdown.trailing.clone().map(|action| {
                    row::dropdown_button(&action, cx)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(&action, window, cx);
                        }))
                        .into_any_element()
                });
                Some(row::dropdown_chips(dropdown, trailing, cx))
            }
            None => None,
        };
        let body = self.render_body(window, cx);
        self.reveal_focus = false;
        let menu = self.render_menu(cx);

        div()
            .id((
                "launcher",
                self.current_page()
                    .map(Page::entity_id)
                    .unwrap_or(self.owner),
            ))
            .font_family("Noto Sans")
            .track_focus(&self.focus_handle)
            .key_context(crate::keybinds::LAUNCHER_KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.cancel(window, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                this.navigate(NavKey::Enter, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SecondaryConfirm, window, cx| {
                if this.menu.is_none() && this.menu_enabled() {
                    this.activate(1, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleActions, _, cx| this.toggle_menu(cx)))
            .on_action(cx.listener(|this, _: &CursorUp, window, cx| {
                this.navigate(NavKey::Up, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorDown, window, cx| {
                this.navigate(NavKey::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorLeft, window, cx| {
                this.navigate(NavKey::Left, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorRight, window, cx| {
                this.navigate(NavKey::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.page(false, cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.page(true, cx)))
            .on_action(cx.listener(|this, _: &Backspace, _, cx| this.backspace(cx)))
            .on_action(cx.listener(|this, _: &DeleteWordBack, _, cx| {
                this.edit(cx, InputBuffer::delete_word_back);
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let sanitized: String = text.chars().filter(|ch| !ch.is_control()).collect();
                    if !sanitized.is_empty() {
                        this.type_text(&sanitized, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &WordLeft, _, cx| {
                this.edit(cx, |input| input.move_word_left(false));
            }))
            .on_action(cx.listener(|this, _: &WordRight, _, cx| {
                this.edit(cx, |input| input.move_word_right(false));
            }))
            .on_action(cx.listener(|this, _: &SelectWordLeft, _, cx| {
                this.edit(cx, |input| input.move_word_left(true));
            }))
            .on_action(cx.listener(|this, _: &SelectWordRight, _, cx| {
                this.edit(cx, |input| input.move_word_right(true));
            }))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| {
                this.edit(cx, |input| input.move_left(true));
            }))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| {
                this.edit(cx, |input| input.move_right(true));
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.edit(cx, InputBuffer::select_all);
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let keystroke = &event.keystroke;
                let m = keystroke.modifiers;
                if m.control || m.alt || m.platform {
                    if this.run_shortcut(keystroke, window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                let typed = keystroke.key_char.clone().or_else(|| {
                    (keystroke.key.chars().count() == 1).then(|| keystroke.key.clone())
                });
                if let Some(text) = typed
                    && !text.chars().any(char::is_control)
                {
                    this.type_text(&text, cx);
                }
            }))
            .size_full()
            .relative()
            .child(
                LauncherFrame::new(if masked_input {
                    render_masked_input_line(&self.input, &self.placeholder(), '•', cx)
                } else {
                    render_input_line(&self.input, &self.placeholder(), cx)
                })
                .background(
                    cx.theme()
                        .blurred_surface(Config::global(cx).launcher.opacity),
                )
                .badge(badge)
                .loading(loading)
                .hints(self.footer_left())
                .actions(footer_hints(self.footer_right(), cx))
                .children(header)
                .children(dropdown)
                .child(body),
            )
            .when_some(menu, |root, menu| {
                root.child(div().absolute().inset_0().occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ))
                .child(menu)
            })
    }
}

pub fn init(cx: &mut App) {
    ThumbnailCache::init(cx);
}

/// Dismiss from a different shell surface (backdrop or panel).
pub fn dismiss(cx: &mut App) {
    if let Some(handle) = crate::windows::ShellWindows::take_launcher(cx) {
        modules::config::select::close(cx);
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        });
    }
}

/// Toggle the launcher window with optional prefilled input.
///
/// - Closed: opens it, with `input` if given.
/// - Open with `input`: replaces the input.
/// - Open without `input`: closes it.
pub fn toggle(input: Option<String>, cx: &mut App) {
    crate::windows::ShellWindows::close_panel(cx);
    let input = input.map(|v| {
        if v == ";keys" {
            Config::global(cx).launcher.modules.keys.prefix.clone()
        } else if v == ";project" {
            Config::global(cx)
                .launcher
                .modules
                .projection
                .prefix
                .clone()
        } else {
            v
        }
    });
    if let Some(handle) = crate::windows::ShellWindows::take_launcher(cx) {
        if let Some(input_text) = input {
            if input_text == Config::global(cx).launcher.modules.keys.prefix
                && handle
                    .update(cx, |launcher, window, cx| {
                        let close = launcher.metas[launcher.route.module].id == "keys";
                        if close {
                            modules::config::select::close(cx);
                            window.remove_window();
                        }
                        close
                    })
                    .unwrap_or(false)
            {
                return;
            }
            let update_result = handle.update(cx, |launcher, _, cx| {
                if input_text == Config::global(cx).launcher.modules.projection.prefix
                    && launcher.metas[launcher.route.module].id == "projection"
                    && launcher.entries.len() > 1
                {
                    // The last row opens settings. Cycle only through projection modes.
                    launcher.selected = (launcher.selected + 1) % (launcher.entries.len() - 1);
                    launcher.scroll_to_selected();
                    cx.notify();
                } else {
                    launcher.set_input(input_text, cx);
                }
            });
            if update_result.is_ok() {
                crate::windows::ShellWindows::set_launcher(cx, Some(handle));
                return;
            }
        }
        let _ = handle.update(cx, |_, window, cx| {
            close(window, cx);
        });
        return;
    }

    let cfg = Config::global(cx).launcher.clone();
    let registry = modules::registry(&cfg.modules);
    let metas: Vec<ModuleMeta> = registry.iter().map(|d| d.meta.clone()).collect();
    let initial_input = input.as_deref().unwrap_or_default();
    let initial_route = route::route(initial_input, &metas);
    let target_size = launcher_target_size(&initial_route, &metas, &cfg);

    let mut display_id = None;
    if metas[initial_route.module].id == "projection" {
        let state = crate::state::AppState::compositor(cx).get();
        display_id = cx.displays().iter().find_map(|display| {
            let id = display.id();
            let monitor = crate::state::monitor_for_display(Some(id), &state, cx)?;
            modules::projection::panel(&monitor.name).then_some(id)
        });
    }
    if let Ok(handle) = cx.open_window(
        WindowOptions {
            titlebar: None,
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Point::new(px(0.), px(0.)),
                size: target_size,
            })),
            display_id,
            app_id: Some("conchy-shell-launcher".to_string()),
            window_background: crate::gpu_env::window_background_appearance(),
            kind: WindowKind::LayerShell(LayerShellOptions {
                namespace: "launcher".to_string(),
                layer: Layer::Overlay,
                // No anchor: the compositor centers the window on both axes,
                // and keeps it there as a module resizes it.
                anchor: if cfg.centered {
                    Anchor::empty()
                } else {
                    Anchor::TOP
                },
                exclusive_zone: None,
                margin: Some((
                    px(cfg.margin_top),
                    px(cfg.margin_right),
                    px(cfg.margin_bottom),
                    px(cfg.margin_left),
                )),
                keyboard_interactivity: KeyboardInteractivity::Exclusive,
                ..Default::default()
            }),
            focus: true,
            ..Default::default()
        },
        move |_, cx| cx.new(|cx| Launcher::new(input.clone(), cx)),
    ) {
        crate::windows::ShellWindows::set_launcher(cx, Some(handle));
    }
}
