//! SysInfo widget showing CPU, GPU and memory usage in the bar.
//!
//! Clicking the widget opens the launcher's system info module.

use gpui::{AnyElement, Context, Hsla, Window, prelude::*};
use services::SysInfoData;
use ui::{ActiveTheme, ButtonCommon, ButtonLike, ButtonStyle, Clickable, IconName};

mod config;
pub use config::SysInfoConfig;

use super::{BarCtx, BarWidget, BarWidgetDescriptor, BarWidgetMeta, boxed, style};
use crate::config::ActiveConfig;
use crate::launcher;
use crate::state::AppState;
use crate::state::watch;

pub const fn descriptor() -> BarWidgetDescriptor {
    BarWidgetDescriptor::new(
        BarWidgetMeta {
            name: "SysInfo",
            aliases: &[],
            label: "System info",
            description: "CPU, memory and temperature readouts.",
            icon: IconName::Cpu,
        },
        |cx| boxed(cx, SysInfo::new),
    )
}

/// SysInfo widget showing CPU, GPU and memory usage in the bar.
pub struct SysInfo {
    data: SysInfoData,
}

struct SysInfoStat {
    icon: IconName,
    text: String,
    color: Hsla,
}

impl SysInfo {
    /// Create a new SysInfo widget.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let subscriber = AppState::sysinfo(cx).clone();
        let initial_data = subscriber.get();

        watch(cx, subscriber.subscribe(), |this, data, cx| {
            this.data = data;
            cx.notify();
        });

        SysInfo { data: initial_data }
    }

    fn cpu_icon(&self) -> IconName {
        if self.data.cpu_usage >= 90 {
            IconName::Flame
        } else {
            IconName::Cpu
        }
    }

    fn memory_icon(&self) -> IconName {
        if self.data.memory_usage >= 90 {
            IconName::ArrowDownUp
        } else {
            IconName::MemoryStick
        }
    }

    fn stats(&self, ctx: &BarCtx, config: &SysInfoConfig) -> Vec<SysInfoStat> {
        let mut stats = Vec::new();

        // Neutral until a reading deserves attention, like the battery.
        let usage_ink = |usage: u32| {
            ctx.ink
                .status
                .usage_attention(usage)
                .unwrap_or(ctx.ink.text)
        };

        if config.show_cpu {
            let cpu_usage = self.data.cpu_usage;
            stats.push(SysInfoStat {
                icon: self.cpu_icon(),
                text: style::compact_percent(ctx, cpu_usage),
                color: usage_ink(cpu_usage),
            });
        }

        if let Some(gpu) = self.data.gpu_usage {
            stats.push(SysInfoStat {
                icon: IconName::Layers,
                text: if ctx.vertical {
                    gpu.to_string()
                } else {
                    format!("GPU {gpu}%")
                },
                color: usage_ink(gpu),
            });
        }
        if config.show_memory {
            let memory_usage = self.data.memory_usage;
            stats.push(SysInfoStat {
                icon: self.memory_icon(),
                text: style::compact_percent(ctx, memory_usage),
                color: usage_ink(memory_usage),
            });
        }

        if config.show_temp
            && let Some(temp) = self.data.temperature
        {
            stats.push(SysInfoStat {
                icon: if temp >= 70 {
                    IconName::Flame
                } else {
                    IconName::Thermometer
                },
                text: if ctx.vertical {
                    temp.to_string()
                } else {
                    format!("{temp}°C")
                },
                color: ctx
                    .ink
                    .status
                    .temperature_attention(temp)
                    .unwrap_or(ctx.ink.text),
            });
        }

        stats
    }

    fn render(&self, ctx: &BarCtx, cx: &mut Context<Self>) -> AnyElement {
        let stats = self.stats(ctx, &cx.config().bar.modules.sysinfo);
        let accent = cx.theme().colors().accent;
        let sparkline = |samples: Vec<Option<u32>>| {
            gpui::div()
                .flex()
                .w(gpui::px(47.))
                .h(gpui::px(16.))
                .justify_end()
                .gap(gpui::px(1.))
                .items_end()
                .children(samples.into_iter().rev().map(|sample| {
                    gpui::div()
                        .w(gpui::px(2.))
                        .h(gpui::px(
                            sample.map_or(0., |v| 1. + v.min(100) as f32 * 0.15),
                        ))
                        .bg(accent)
                }))
                .into_any_element()
        };
        let mut items = Vec::with_capacity(stats.len() + 2);
        let mut stats = stats.into_iter();
        if cx.config().bar.modules.sysinfo.show_cpu
            && let Some(cpu) = stats.next()
        {
            if !ctx.vertical {
                items.push(sparkline(
                    self.data
                        .history
                        .iter()
                        .rev()
                        .take(16)
                        .map(|(cpu, _)| Some(*cpu))
                        .collect(),
                ));
            }
            items.push(style::stat(ctx, cpu.icon, cpu.text, cpu.color));
        }
        if !ctx.vertical && self.data.gpu_usage.is_some() {
            items.push(sparkline(
                self.data
                    .gpu_history
                    .iter()
                    .rev()
                    .take(16)
                    .copied()
                    .collect(),
            ));
        }
        items.extend(stats.map(|stat| style::stat(ctx, stat.icon, stat.text, stat.color)));

        ButtonLike::new("sysinfo-widget")
            .style(ButtonStyle::Transparent)
            .on_click(cx.listener(|_, _, _, cx| {
                let prefix = cx.config().launcher.modules.sysinfo.prefix.clone();
                launcher::toggle(Some(prefix), cx);
            }))
            .child(
                style::stack(ctx)
                    .justify_center()
                    .gap(ctx.metrics.gap)
                    .children(items),
            )
            .into_any_element()
    }
}

impl BarWidget for SysInfo {
    fn is_interactive(&self) -> bool {
        true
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
