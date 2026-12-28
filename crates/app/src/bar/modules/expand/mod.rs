//! Flexible expanding spacer widget (XFCE-style expanding separator).

use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use ui::IconName;

use super::{BarCtx, BarWidget, BarWidgetDescriptor, BarWidgetMeta, BarWidgetShell, boxed};

pub const fn descriptor() -> BarWidgetDescriptor {
    BarWidgetDescriptor::new(
        BarWidgetMeta {
            name: "Expand",
            aliases: &["ExpandingSpacer", "FlexSpacer"],
            label: "Expanding spacer",
            description: "Flexible gap that pushes surrounding widgets apart.",
            icon: IconName::ArrowRightLeft,
        },
        |cx| boxed(cx, Expand::new),
    )
}

/// Flexible spacer widget that claims leftover space along the bar.
pub struct Expand;

impl Expand {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self
    }
}

impl BarWidget for Expand {
    fn shell(&self) -> BarWidgetShell {
        BarWidgetShell::Expand
    }

    fn render_vertical(
        &mut self,
        _ctx: &BarCtx,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        div().flex_1().min_h(px(0.)).w_full().into_any_element()
    }

    fn render_horizontal(
        &mut self,
        _ctx: &BarCtx,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        div().flex_1().min_w(px(0.)).h_full().into_any_element()
    }
}
