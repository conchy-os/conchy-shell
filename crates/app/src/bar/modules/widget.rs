//! The bar widget contract and the host that renders one.
//!
//! A widget is an entity with two render methods, one per orientation, that
//! take the [`BarCtx`] the bar hands it. It declares its chrome (shell and
//! interactivity) and the host draws it: the widget never builds a chip.
//! Each widget directory exposes a [`BarWidgetDescriptor`]; `mod.rs` lists
//! them once.

use gpui::{
    AnyElement, App, AppContext, Context, Empty, Entity, IntoElement, Subscription, Window,
};
use ui::IconName;
use ui::patterns::BarChip;

use super::ctx::BarCtx;

/// The chip a widget asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarWidgetShell {
    /// One icon and a value.
    Standard,
    /// Several items side by side (workspaces, tray).
    Group,
    /// No chip chrome and no standalone bubble fill/border/padding (spacers,
    /// separators).
    Bare,
    /// Flexible empty gap that expands along the bar's main axis.
    Expand,
}

/// Visual chrome flags reported by a widget to its host and bar section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WidgetChrome {
    pub shell: BarWidgetShell,
    pub interactive: bool,
    pub visible: bool,
    pub shrinkable: bool,
}

/// What a bar widget renders. `Self` is an entity, so handlers come from
/// `cx.listener`; it never implements `Render`, the host does.
pub(crate) trait BarWidget: Sized + 'static {
    fn render_vertical(
        &mut self,
        ctx: &BarCtx,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement;

    fn render_horizontal(
        &mut self,
        ctx: &BarCtx,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement;

    /// Clickable: the chip paints a hover and a pointer cursor.
    fn is_interactive(&self) -> bool {
        false
    }

    fn shell(&self) -> BarWidgetShell {
        BarWidgetShell::Standard
    }

    fn is_visible(&self, _cx: &App) -> bool {
        true
    }

    /// Whether the widget may shrink below its natural width on a horizontal
    /// bar (for example, truncatable window titles).
    fn is_shrinkable(&self) -> bool {
        false
    }
}

/// What the config calls a widget, and how the editor shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarWidgetMeta {
    /// The spelling the default config uses.
    pub name: &'static str,
    /// Older or shorter spellings that still parse.
    pub aliases: &'static [&'static str],
    pub label: &'static str,
    pub description: &'static str,
    pub icon: IconName,
}

impl BarWidgetMeta {
    pub fn matches(&self, name: &str) -> bool {
        self.name == name || self.aliases.contains(&name)
    }
}

enum WidgetBuilder {
    Plain(fn(&mut App) -> Box<dyn DynWidget>),
    Named(fn(&str, &mut App) -> Box<dyn DynWidget>),
}

/// A widget the bar can build by name.
pub struct BarWidgetDescriptor {
    pub meta: BarWidgetMeta,
    build: WidgetBuilder,
}

impl BarWidgetDescriptor {
    /// `build` is the widget's `new`, wrapped: `|cx| boxed(cx, Clock::new)`.
    pub(crate) const fn new(
        meta: BarWidgetMeta,
        build: fn(&mut App) -> Box<dyn DynWidget>,
    ) -> Self {
        Self {
            meta,
            build: WidgetBuilder::Plain(build),
        }
    }

    /// Variant of [`new`](Self::new) that passes the raw config entry name
    /// (for parameterized widgets such as `Spacer:16`).
    pub(crate) const fn new_named(
        meta: BarWidgetMeta,
        build: fn(&str, &mut App) -> Box<dyn DynWidget>,
    ) -> Self {
        Self {
            meta,
            build: WidgetBuilder::Named(build),
        }
    }

    pub(crate) fn build(&'static self, name: &str, ctx: BarCtx, cx: &mut App) -> Widget {
        let widget = match self.build {
            WidgetBuilder::Plain(build) => build(cx),
            WidgetBuilder::Named(build) => build(name, cx),
        };
        let host = cx.new(|cx| {
            widget.observe(cx);
            WidgetHost { widget, ctx }
        });
        Widget { host }
    }
}

/// `Box::new(cx.new(W::new))` as a descriptor's `build`.
pub(crate) fn boxed<W: BarWidget>(
    cx: &mut App,
    new: fn(&mut Context<W>) -> W,
) -> Box<dyn DynWidget> {
    Box::new(cx.new(new))
}

/// A widget entity with its type erased, so one host type serves them all.
pub(crate) trait DynWidget {
    fn render(&self, ctx: &BarCtx, window: &mut Window, cx: &mut App) -> AnyElement;
    fn chrome(&self, cx: &App) -> WidgetChrome;
    /// Re-render the host when the widget notifies; the widget is not a view.
    fn observe(&self, cx: &mut Context<WidgetHost>);
}

impl<W: BarWidget> DynWidget for Entity<W> {
    fn render(&self, ctx: &BarCtx, window: &mut Window, cx: &mut App) -> AnyElement {
        self.update(cx, |widget, cx| {
            if ctx.vertical {
                widget.render_vertical(ctx, window, cx)
            } else {
                widget.render_horizontal(ctx, window, cx)
            }
        })
    }

    fn chrome(&self, cx: &App) -> WidgetChrome {
        let widget = self.read(cx);
        WidgetChrome {
            shell: widget.shell(),
            interactive: widget.is_interactive(),
            visible: widget.is_visible(cx),
            shrinkable: widget.is_shrinkable(),
        }
    }

    fn observe(&self, cx: &mut Context<WidgetHost>) {
        cx.observe(self, |_, _, cx| cx.notify()).detach();
    }
}

/// The view the bar places: owns the widget's [`BarCtx`] and draws its chip.
pub(crate) struct WidgetHost {
    widget: Box<dyn DynWidget>,
    ctx: BarCtx,
}

impl WidgetHost {
    fn set_ctx(&mut self, ctx: &BarCtx, cx: &mut Context<Self>) {
        if self.ctx != *ctx {
            self.ctx = ctx.clone();
            cx.notify();
        }
    }
}

impl gpui::Render for WidgetHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ctx = self.ctx.clone();
        let chrome = self.widget.chrome(cx);
        if !chrome.visible {
            return Empty.into_any_element();
        }
        let content = self.widget.render(&ctx, window, cx);
        if matches!(chrome.shell, BarWidgetShell::Bare | BarWidgetShell::Expand) {
            return content;
        }
        BarChip::new(content)
            .vertical(ctx.vertical)
            .geometry(if chrome.shell == BarWidgetShell::Group {
                ctx.chip.group
            } else {
                ctx.chip.single
            })
            .background(ctx.chip.background)
            .border(ctx.chip.border)
            .hover(chrome.interactive.then_some(ctx.chip.hover))
            .shrinkable(chrome.shrinkable)
            .into_any_element()
    }
}

/// A placed widget: the host that renders it.
pub struct Widget {
    host: Entity<WidgetHost>,
}

impl Widget {
    pub fn render(&self) -> AnyElement {
        self.host.clone().into_any_element()
    }

    pub fn is_visible(&self, cx: &App) -> bool {
        self.host.read(cx).widget.chrome(cx).visible
    }

    pub(crate) fn shell(&self, cx: &App) -> BarWidgetShell {
        self.host.read(cx).widget.chrome(cx).shell
    }

    pub fn is_shrinkable(&self, cx: &App) -> bool {
        self.host.read(cx).widget.chrome(cx).shrinkable
    }

    /// An empty widget can disappear entirely, including the segment that
    /// contains it. Only visibility changes require relayout of the whole bar.
    pub fn observe_visibility<T: 'static>(&self, cx: &mut Context<T>) -> Subscription {
        let mut visible = self.is_visible(cx);
        cx.observe(&self.host, move |_, host, cx| {
            let current = host.read(cx).widget.chrome(cx).visible;
            if visible != current {
                visible = current;
                cx.notify();
            }
        })
    }

    /// Hand the widget a new placement; a no-op when nothing changed.
    pub fn set_ctx(&self, ctx: &BarCtx, cx: &mut App) {
        self.host.update(cx, |host, cx| host.set_ctx(ctx, cx));
    }
}
