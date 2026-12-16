//! Bar widget showing pending system/Flatpak/AUR/firmware updates badge.

mod config;
pub use config::UpdatesConfig;

use gpui::{AnyElement, App, Context, Window, prelude::*};
use services::UpdatesData;
use ui::{ButtonCommon, ButtonLike, ButtonStyle, Clickable, IconName};

use super::{BarCtx, BarWidget, BarWidgetDescriptor, BarWidgetMeta, boxed, style};
use crate::config::ActiveConfig;
use crate::launcher;
use crate::state::{AppState, watch};

pub const fn descriptor() -> BarWidgetDescriptor {
    BarWidgetDescriptor::new(
        BarWidgetMeta {
            name: "Updates",
            aliases: &["Update"],
            label: "Updates",
            description: "Pending package and firmware updates count badge.",
            icon: IconName::Download,
        },
        |cx| boxed(cx, Updates::new),
    )
}

pub struct Updates {
    data: UpdatesData,
}

impl Updates {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let subscriber = AppState::updates(cx).clone();
        let initial = subscriber.get();
        watch(cx, subscriber.subscribe(), |this, data, cx| {
            this.data = data;
            cx.notify();
        });
        Self { data: initial }
    }

    fn visible_with(&self, cfg: &UpdatesConfig) -> bool {
        cfg.show_when_empty
            || self.data.total_count() > 0
            || self.data.upgrading
            || self.data.reboot_required
    }

    fn render(&self, ctx: &BarCtx, cx: &mut Context<Self>) -> AnyElement {
        let cfg = &cx.config().bar.modules.updates;
        let count = self.data.total_count();
        let (icon, color, text) = if self.data.reboot_required && count == 0 {
            (
                IconName::RotateCcw,
                ctx.ink.status.warning,
                if ctx.vertical { "!" } else { "Reboot" }.to_string(),
            )
        } else if self.data.upgrading {
            (
                IconName::Refresh,
                ctx.ink.text,
                if ctx.vertical { "…" } else { "Upd…" }.to_string(),
            )
        } else {
            let txt = if cfg.show_count && count > 0 {
                count.to_string()
            } else {
                String::new()
            };
            (IconName::Download, ctx.ink.text, txt)
        };

        ButtonLike::new("updates-widget")
            .style(ButtonStyle::Transparent)
            .on_click(cx.listener(|_, _, _, cx| {
                AppState::updates(cx).request_updates_view();
                let prefix = cx.config().launcher.modules.packages.prefix.clone();
                launcher::toggle(Some(prefix), cx);
            }))
            .child(
                style::stack(ctx)
                    .gap(ctx.metrics.gap)
                    .child(style::icon_in(ctx, icon, color))
                    .when(!text.is_empty(), |el| {
                        el.child(style::value(ctx, style::label_in(ctx, text, color)))
                    }),
            )
            .into_any_element()
    }
}

impl BarWidget for Updates {
    fn is_interactive(&self) -> bool {
        true
    }

    fn is_visible(&self, cx: &App) -> bool {
        self.visible_with(&cx.config().bar.modules.updates)
    }

    fn render_vertical(
        &mut self,
        ctx: &BarCtx,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render(ctx, cx)
    }

    fn render_horizontal(
        &mut self,
        ctx: &BarCtx,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render(ctx, cx)
    }
}
