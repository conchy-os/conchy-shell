//! Visual divider widget (line, dots, or transparent gap) between bar items.

mod config;
pub use config::{SeparatorConfig, SeparatorStyle};

use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use ui::{IconName, Radius, h_flex, v_flex};

use super::{BarCtx, BarWidget, BarWidgetDescriptor, BarWidgetMeta, BarWidgetShell, boxed};
use crate::config::ActiveConfig;

pub const fn descriptor() -> BarWidgetDescriptor {
    BarWidgetDescriptor::new(
        BarWidgetMeta {
            name: "Separator",
            aliases: &["Divider"],
            label: "Separator",
            description: "Visual divider line or dots between widgets.",
            icon: IconName::EllipsisVertical,
        },
        |cx| boxed(cx, Separator::new),
    )
}

/// Visual separator widget with no chip chrome.
pub struct Separator;

impl Separator {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self
    }
}

impl BarWidget for Separator {
    fn shell(&self) -> BarWidgetShell {
        BarWidgetShell::Bare
    }

    fn render_vertical(
        &mut self,
        ctx: &BarCtx,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cfg = &cx.config().bar.modules.separator;
        let margin = cfg.margin.clamp(0.0, 32.0);
        let thickness = cfg.thickness.clamp(1.0, 4.0);
        let color = ctx.ink.muted.opacity(0.45);

        match cfg.style {
            SeparatorStyle::Transparent => div()
                .h(px(margin * 2.0))
                .w_full()
                .flex_none()
                .into_any_element(),
            SeparatorStyle::Line => v_flex()
                .w_full()
                .py(px(margin))
                .items_center()
                .justify_center()
                .flex_none()
                .child(
                    div()
                        .w(ctx.metrics.divider)
                        .h(px(thickness))
                        .rounded(Radius::Full.pixels())
                        .bg(color),
                )
                .into_any_element(),
            SeparatorStyle::Dots => {
                let dot = px(thickness + 1.0);
                v_flex()
                    .w_full()
                    .py(px(margin))
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .child(
                        h_flex().gap(px(2.0)).items_center().children(
                            (0..3).map(|_| {
                                div().w(dot).h(dot).rounded(Radius::Full.pixels()).bg(color)
                            }),
                        ),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_horizontal(
        &mut self,
        ctx: &BarCtx,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cfg = &cx.config().bar.modules.separator;
        let margin = cfg.margin.clamp(0.0, 32.0);
        let thickness = cfg.thickness.clamp(1.0, 4.0);
        let color = ctx.ink.muted.opacity(0.45);

        match cfg.style {
            SeparatorStyle::Transparent => div()
                .w(px(margin * 2.0))
                .h_full()
                .flex_none()
                .into_any_element(),
            SeparatorStyle::Line => h_flex()
                .h_full()
                .px(px(margin))
                .items_center()
                .justify_center()
                .flex_none()
                .child(
                    div()
                        .w(px(thickness))
                        .h(ctx.metrics.divider)
                        .rounded(Radius::Full.pixels())
                        .bg(color),
                )
                .into_any_element(),
            SeparatorStyle::Dots => {
                let dot = px(thickness + 1.0);
                h_flex()
                    .h_full()
                    .px(px(margin))
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .child(
                        v_flex().gap(px(2.0)).items_center().children(
                            (0..3).map(|_| {
                                div().w(dot).h(dot).rounded(Radius::Full.pixels()).bg(color)
                            }),
                        ),
                    )
                    .into_any_element()
            }
        }
    }
}
