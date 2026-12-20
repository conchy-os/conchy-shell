//! Nested drill-down pages for `;kernel`:
//! - [`InstalledKernelPage`]: manage an installed kernel (pin in Limine, rebuild initramfs, remove)
//! - [`AvailableKernelPage`]: install or update an available kernel package
//! - [`ScxModePage`]: select a `sched_ext` (`scx`) scheduler mode and apply it

use std::rc::Rc;

use gpui::{AnyElement, App, Context, SharedString, Window, div, prelude::*, px};
use services::kernels::{
    AvailableKernel, InstalledKernel, ScxMode, ScxSchedulerInfo, install_kernel,
    read_default_boot_kernel, rebuild_initramfs, remove_kernel_version, set_default_kernel,
    switch_scx_scheduler, unpin_default_kernel, update_kernel,
};
use services::packages::format_bytes;
use ui::{
    ActiveTheme, Color, Icon, IconName, IconSize, Label, LabelCommon, Radius, Spacing, TextSize,
};

use crate::launcher::action::{Action, Outcome};
use crate::launcher::content::{Accessory, Content, EmptyView, Item, List, Section};
use crate::launcher::modules::config::prompt_page::PromptPage;
use crate::launcher::page::LauncherPage;

/// Callback invoked after a mutating operation succeeds so the parent module can refresh.
pub type OnMutate = Rc<dyn Fn(&mut App)>;

fn summarize_output(msg: &str, fallback: &str) -> String {
    msg.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| fallback.to_string())
}

fn pill_badge(text: impl Into<SharedString>, color: Color, bg: gpui::Hsla) -> AnyElement {
    div()
        .px(px(6.))
        .py(px(2.))
        .rounded(Radius::Small.pixels())
        .bg(bg)
        .child(Label::new(text).size(TextSize::XSmall).color(color))
        .into_any_element()
}

fn matches_item_query(query: &str, fields: &[&str]) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    fields.iter().any(|f| f.to_ascii_lowercase().contains(&q))
}

// ---------------------------------------------------------------------------
// InstalledKernelPage
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstalledKernelOp {
    SetDefault,
    UnpinDefault,
    RebuildInitramfs,
    Remove,
}

pub struct InstalledKernelPage {
    kernel: InstalledKernel,
    running_version: String,
    is_void: bool,
    removed: bool,
    busy: bool,
    status_notice: Option<(String, bool)>,
    on_mutate: Option<OnMutate>,
}

impl InstalledKernelPage {
    pub fn new(
        kernel: InstalledKernel,
        running_version: String,
        is_void: bool,
        on_mutate: Option<OnMutate>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            kernel,
            running_version,
            is_void,
            removed: false,
            busy: false,
            status_notice: None,
            on_mutate,
        }
    }

    fn run_bg_op<F>(&mut self, label: &str, kind: InstalledKernelOp, op: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> anyhow::Result<String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_notice = Some((format!("{label}…"), false));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (result, refreshed_default) = cx
                .background_executor()
                .spawn(async move {
                    let res = op();
                    let refreshed_default =
                        if matches!(kind, InstalledKernelOp::UnpinDefault) && res.is_ok() {
                            Some(read_default_boot_kernel())
                        } else {
                            None
                        };
                    (res, refreshed_default)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(msg) => {
                        let fallback = match kind {
                            InstalledKernelOp::SetDefault => {
                                "Pinned as default kernel in Limine and re-signed."
                            }
                            InstalledKernelOp::UnpinDefault => {
                                "Unpinned default kernel — Limine will use the latest installed kernel."
                            }
                            InstalledKernelOp::RebuildInitramfs => {
                                "Initramfs rebuilt and Limine synced."
                            }
                            InstalledKernelOp::Remove => "Kernel removed and Limine synced.",
                        };
                        match kind {
                            InstalledKernelOp::SetDefault => {
                                this.kernel.default_boot = true;
                                this.kernel.pinned = true;
                            }
                            InstalledKernelOp::UnpinDefault => {
                                this.kernel.pinned = false;
                                if let Some(default_ver) = refreshed_default {
                                    this.kernel.default_boot = default_ver.as_deref()
                                        == Some(this.kernel.version.as_str());
                                }
                            }
                            InstalledKernelOp::RebuildInitramfs => {
                                this.kernel.initramfs_present = true;
                            }
                            InstalledKernelOp::Remove => {
                                this.removed = true;
                                this.kernel.default_boot = false;
                                this.kernel.pinned = false;
                            }
                        }
                        this.status_notice = Some((summarize_output(&msg, fallback), false));
                        if let Some(cb) = this.on_mutate.clone() {
                            cb(cx);
                        }
                    }
                    Err(err) => {
                        this.status_notice = Some((format!("{err:#}"), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn build_action_items(&self, query: &str, cx: &Context<Self>) -> Vec<Item> {
        let mut items = Vec::new();
        let ver = self.kernel.version.clone();

        if !self.removed {
            if matches_item_query(
                query,
                &["Set as Default in Limine", "pin", "boot", "limine", &ver],
            ) {
                let kver = ver.clone();
                let mut item = Item::new("kern-act-set-default", "Set as Default in Limine")
                    .subtitle(
                        "Pins this kernel in /etc/conchy/kernel.conf and re-signs Limine Secure Boot",
                    )
                    .icon(IconName::Pin)
                    .action(
                        Action::listener("Set as Default in Limine", cx, move |this, _, cx| {
                            let v = kver.clone();
                            this.run_bg_op(
                                "Pinning default kernel in Limine",
                                InstalledKernelOp::SetDefault,
                                move || set_default_kernel(&v),
                                cx,
                            );
                            Outcome::Stay
                        })
                        .icon(IconName::Pin),
                    );
                if self.kernel.pinned {
                    item = item.accessory(Accessory::tag("Pinned").color(Color::Warning));
                } else if self.kernel.default_boot {
                    item = item.accessory(Accessory::tag("Default").color(Color::Accent));
                }
                items.push(item);
            }

            if self.kernel.pinned
                && matches_item_query(
                    query,
                    &["Unpin Default (Auto Latest)", "unpin", "auto", "latest"],
                )
            {
                items.push(
                    Item::new("kern-act-unpin", "Unpin Default (Auto Latest)")
                        .subtitle(
                            "Clear /etc/conchy/kernel.conf so Limine automatically boots the newest kernel",
                        )
                        .icon(IconName::PinOff)
                        .accessory(Accessory::tag("Auto").color(Color::Info))
                        .action(
                            Action::listener(
                                "Unpin Default (Auto Latest)",
                                cx,
                                |this, _, cx| {
                                    this.run_bg_op(
                                        "Unpinning default kernel",
                                        InstalledKernelOp::UnpinDefault,
                                        unpin_default_kernel,
                                        cx,
                                    );
                                    Outcome::Stay
                                },
                            )
                            .icon(IconName::PinOff),
                        ),
                );
            }

            if self.is_void {
                if matches_item_query(
                    query,
                    &["Rebuild initramfs (dracut)", "dracut", "initramfs", &ver],
                ) {
                    let kver = ver.clone();
                    let mut item = Item::new("kern-act-dracut", "Rebuild initramfs (dracut)")
                        .subtitle(format!(
                            "Run dracut --force --kver {} and re-sync Limine",
                            self.kernel.version
                        ))
                        .icon(IconName::Refresh)
                        .action(
                            Action::listener(
                                "Rebuild initramfs (dracut)",
                                cx,
                                move |this, _, cx| {
                                    let v = kver.clone();
                                    this.run_bg_op(
                                        "Rebuilding initramfs with dracut",
                                        InstalledKernelOp::RebuildInitramfs,
                                        move || rebuild_initramfs(&v),
                                        cx,
                                    );
                                    Outcome::Stay
                                },
                            )
                            .icon(IconName::Refresh),
                        );
                    if !self.kernel.initramfs_present {
                        item = item.accessory(Accessory::tag("Missing").color(Color::Error));
                    }
                    items.push(item);
                }

                if self.kernel.running {
                    if matches_item_query(
                        query,
                        &[
                            "Cannot remove running kernel",
                            "remove",
                            "delete",
                            "reboot",
                            &ver,
                        ],
                    ) {
                        items.push(
                            Item::new(
                                "kern-act-remove-blocked",
                                "Cannot remove running kernel — reboot into another kernel first",
                            )
                            .subtitle(format!(
                                "{} is currently booted; pin and boot another kernel before removing it",
                                self.kernel.version
                            ))
                            .icon(IconName::Shield)
                            .accessory(Accessory::tag("Running").color(Color::Success))
                            .action(
                                Action::new("Protected", |_, _| Outcome::Stay)
                                    .icon(IconName::Shield),
                            ),
                        );
                    }
                } else if matches_item_query(
                    query,
                    &["Remove Kernel", "xbps", "vkpurge", "delete", &ver],
                ) {
                    let kver = ver.clone();
                    let running = self.running_version.clone();
                    let page_entity = cx.weak_entity();
                    items.push(
                        Item::new("kern-act-remove", "Remove Kernel")
                            .subtitle(format!(
                                "Remove {} via XBPS / vkpurge and re-sync Limine (confirmation required)",
                                self.kernel.version
                            ))
                            .icon(IconName::Trash)
                            .accessory(Accessory::tag("Destructive").color(Color::Error))
                            .action(
                                Action::new("Remove Kernel", move |_, cx| {
                                    let expected = kver.clone();
                                    let expected_validate = kver.clone();
                                    let kver_for_remove = kver.clone();
                                    let running_for_remove = running.clone();
                                    let page = page_entity.clone();
                                    PromptPage::ask(
                                        cx,
                                        format!("Confirm removing kernel '{expected}'"),
                                        format!(
                                            "Removes kernel {expected} (XBPS package or vkpurge) and syncs Limine — type '{expected}' to confirm"
                                        ),
                                        "Remove Kernel",
                                        String::new(),
                                        move |input| {
                                            if input.trim() == expected_validate {
                                                Ok(())
                                            } else {
                                                Err(format!(
                                                    "Type '{expected_validate}' to confirm kernel removal"
                                                ))
                                            }
                                        },
                                        move |_, cx| {
                                            let v = kver_for_remove.clone();
                                            let r = running_for_remove.clone();
                                            let _ = page.update(cx, |this, cx| {
                                                this.run_bg_op(
                                                    "Removing kernel",
                                                    InstalledKernelOp::Remove,
                                                    move || remove_kernel_version(&v, &r),
                                                    cx,
                                                );
                                            });
                                            Outcome::Pop
                                        },
                                    )
                                })
                                .icon(IconName::Trash)
                                .destructive(),
                            ),
                    );
                }
            } else if matches_item_query(
                query,
                &[
                    "Managed by Pacman",
                    "pacman",
                    "mkinitcpio",
                    "remove",
                    "initramfs",
                    &ver,
                ],
            ) {
                let pkg_hint = self.kernel.package_name.as_deref().unwrap_or("linux");
                items.push(
                    Item::new("kern-act-non-void-info", "Managed by Pacman")
                        .subtitle(format!(
                            "Initramfs rebuilds and kernel removal on Arch/CachyOS use pacman (`pacman -R {pkg_hint}`) and mkinitcpio"
                        ))
                        .icon(IconName::Info)
                        .accessory(Accessory::tag("Arch / Pacman").color(Color::Muted))
                        .action(
                            Action::copy(format!("sudo pacman -R {pkg_hint}"))
                                .title("Copy Pacman Command"),
                        ),
                );
            }
        }

        if matches_item_query(query, &["Copy Version", "copy", &ver]) {
            items.push(
                Item::new("kern-act-copy", "Copy Version")
                    .subtitle(ver.clone())
                    .icon(IconName::Copy)
                    .action(Action::copy(ver).title("Copy Version")),
            );
        }

        items
    }

    fn build_info_items(&self, query: &str) -> Vec<Item> {
        let mut items = Vec::new();
        let mut push_info = |key: &str, label: &str, value: String| {
            if value.is_empty() || !matches_item_query(query, &[label, &value]) {
                return;
            }
            items.push(
                Item::new(format!("kern-info-{key}"), label.to_string())
                    .subtitle(value.clone())
                    .icon(IconName::Info)
                    .action(Action::copy(value).title("Copy Value")),
            );
        };

        push_info("version", "Kernel Version", self.kernel.version.clone());
        if let Some(pkg) = &self.kernel.package_name {
            push_info("package", "Package", pkg.clone());
        }
        if self.kernel.boot_size_bytes > 0 {
            push_info(
                "boot-size",
                "/boot Usage",
                format_bytes(self.kernel.boot_size_bytes),
            );
        }
        push_info(
            "headers",
            "Kernel Headers",
            if self.kernel.has_headers {
                "Installed".to_string()
            } else {
                "Not installed (DKMS modules will not build)".to_string()
            },
        );
        push_info(
            "initramfs",
            "Initramfs",
            if self.kernel.initramfs_present {
                if self.is_void {
                    format!("/boot/initramfs-{}.img", self.kernel.version)
                } else {
                    "Present".to_string()
                }
            } else if self.is_void {
                "Missing — run Rebuild initramfs (dracut)".to_string()
            } else {
                "Not detected in /boot".to_string()
            },
        );
        items
    }
}

impl LauncherPage for InstalledKernelPage {
    fn content(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        let mut list = List::new()
            .filtering(false)
            .title(self.kernel.version.clone())
            .loading(self.busy)
            .placeholder("Filter kernel actions or info…")
            .empty(
                EmptyView::new("No matching actions")
                    .description("Clear the filter to view all kernel actions")
                    .icon(IconName::Cpu),
            );

        let action_items = self.build_action_items(query, cx);
        if !action_items.is_empty() {
            list = list.section(Section::new(crate::language::text("Actions")).items(action_items));
        }

        let info_items = self.build_info_items(query);
        if !info_items.is_empty() {
            list = list.section(Section::new("Kernel Details").items(info_items));
        }

        list.into()
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme();
        let mut badges = div().flex().items_center().gap(Spacing::XSmall.pixels());
        if self.kernel.running {
            badges = badges.child(pill_badge(
                "Running",
                Color::Success,
                theme.colors.element_background,
            ));
        }
        if self.kernel.default_boot {
            badges = badges.child(pill_badge(
                "Default",
                Color::Accent,
                theme.colors.element_background,
            ));
        }
        if self.kernel.pinned {
            badges = badges.child(pill_badge(
                "Pinned",
                Color::Warning,
                theme.colors.element_background,
            ));
        }
        if !self.kernel.has_headers {
            badges = badges.child(pill_badge(
                "No Headers",
                Color::Warning,
                theme.colors.element_background,
            ));
        }
        if !self.kernel.initramfs_present {
            badges = badges.child(pill_badge(
                "No Initramfs",
                Color::Error,
                theme.colors.element_background,
            ));
        }

        let mut meta_parts = Vec::new();
        if let Some(pkg) = &self.kernel.package_name {
            meta_parts.push(pkg.clone());
        }
        if self.kernel.boot_size_bytes > 0 {
            meta_parts.push(format!(
                "/boot {}",
                format_bytes(self.kernel.boot_size_bytes)
            ));
        }
        let meta_line = meta_parts.join(" · ");

        Some(
            div()
                .p(Spacing::Medium.pixels())
                .child(
                    div()
                        .px(Spacing::Large.pixels())
                        .py(Spacing::Medium.pixels())
                        .bg(theme.colors.surface_background)
                        .border_1()
                        .border_color(theme.colors.border_variant)
                        .rounded(Radius::Large.pixels())
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(Spacing::Medium.pixels())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(Spacing::Small.pixels())
                                        .child(
                                            Icon::new(IconName::Cpu)
                                                .size(IconSize::Small)
                                                .color(Color::Accent),
                                        )
                                        .child(
                                            Label::new(self.kernel.version.clone())
                                                .size(TextSize::Default)
                                                .color(Color::Default),
                                        ),
                                )
                                .child(badges),
                        )
                        .when(!meta_line.is_empty(), |el| {
                            el.child(
                                Label::new(meta_line)
                                    .size(TextSize::XSmall)
                                    .color(Color::Muted),
                            )
                        })
                        .children(self.status_notice.as_ref().map(|(text, is_err)| {
                            Label::new(SharedString::from(text.clone()))
                                .size(TextSize::XSmall)
                                .color(if *is_err { Color::Error } else { Color::Accent })
                        })),
                )
                .into_any_element(),
        )
    }
}

// ---------------------------------------------------------------------------
// AvailableKernelPage
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AvailableKernelOp {
    Install,
    Update,
}

pub struct AvailableKernelPage {
    kernel: AvailableKernel,
    busy: bool,
    status_notice: Option<(String, bool)>,
    on_mutate: Option<OnMutate>,
}

impl AvailableKernelPage {
    pub fn new(
        kernel: AvailableKernel,
        on_mutate: Option<OnMutate>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            kernel,
            busy: false,
            status_notice: None,
            on_mutate,
        }
    }

    fn run_bg_op<F>(&mut self, label: &str, kind: AvailableKernelOp, op: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> anyhow::Result<String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_notice = Some((format!("{label}…"), false));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { op() }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(msg) => {
                        let fallback = match kind {
                            AvailableKernelOp::Install => "Kernel installed successfully.",
                            AvailableKernelOp::Update => "Kernel updated successfully.",
                        };
                        this.kernel.installed = true;
                        this.status_notice = Some((summarize_output(&msg, fallback), false));
                        if let Some(cb) = this.on_mutate.clone() {
                            cb(cx);
                        }
                    }
                    Err(err) => {
                        this.status_notice = Some((format!("{err:#}"), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn build_action_items(&self, query: &str, cx: &Context<Self>) -> Vec<Item> {
        let mut items = Vec::new();
        let pkg = self.kernel.package.clone();
        let headers = self.kernel.headers_package.clone();

        if self.kernel.installed && matches_item_query(query, &["Update Kernel", "upgrade", &pkg]) {
            let p = pkg.clone();
            items.push(
                Item::new("kern-avail-act-update", "Update Kernel")
                    .subtitle(format!("Upgrade installed package {pkg}"))
                    .icon(IconName::Download)
                    .accessory(Accessory::tag("Update").color(Color::Accent))
                    .action(
                        Action::listener("Update Kernel", cx, move |this, _, cx| {
                            let target = p.clone();
                            this.run_bg_op(
                                "Updating kernel package",
                                AvailableKernelOp::Update,
                                move || update_kernel(&target),
                                cx,
                            );
                            Outcome::Stay
                        })
                        .icon(IconName::Download),
                    ),
            );
        }

        if let Some(hdr) = &headers
            && matches_item_query(
                query,
                &[
                    "Install Kernel + Headers",
                    "dkms",
                    "nvidia",
                    "wifi",
                    &pkg,
                    hdr,
                ],
            )
        {
            let p = pkg.clone();
            let h = hdr.clone();
            items.push(
                Item::new("kern-avail-act-install-headers", "Install Kernel + Headers")
                    .subtitle(format!(
                        "Install {pkg} and {hdr} (recommended for DKMS, NVIDIA, and Wi-Fi drivers)"
                    ))
                    .icon(IconName::Plus)
                    .accessory(Accessory::tag("Recommended").color(Color::Success))
                    .action(
                        Action::listener("Install Kernel + Headers", cx, move |this, _, cx| {
                            let target = p.clone();
                            let headers_target = h.clone();
                            this.run_bg_op(
                                "Installing kernel and headers",
                                AvailableKernelOp::Install,
                                move || install_kernel(&target, Some(&headers_target)),
                                cx,
                            );
                            Outcome::Stay
                        })
                        .icon(IconName::Plus),
                    ),
            );
        }

        if matches_item_query(query, &["Install Kernel Only", "install", &pkg]) {
            let p = pkg.clone();
            items.push(
                Item::new("kern-avail-act-install-only", "Install Kernel Only")
                    .subtitle(format!("Install {pkg} without kernel headers"))
                    .icon(IconName::Download)
                    .action(
                        Action::listener("Install Kernel Only", cx, move |this, _, cx| {
                            let target = p.clone();
                            this.run_bg_op(
                                "Installing kernel package",
                                AvailableKernelOp::Install,
                                move || install_kernel(&target, None),
                                cx,
                            );
                            Outcome::Stay
                        })
                        .icon(IconName::Download),
                    ),
            );
        }

        if matches_item_query(query, &["Copy Package Name", "copy", &pkg]) {
            items.push(
                Item::new("kern-avail-act-copy", "Copy Package Name")
                    .subtitle(pkg.clone())
                    .icon(IconName::Copy)
                    .action(Action::copy(pkg).title("Copy Package Name")),
            );
        }

        items
    }

    fn build_info_items(&self, query: &str) -> Vec<Item> {
        let mut items = Vec::new();
        let mut push_info = |key: &str, label: &str, value: String| {
            if value.is_empty() || !matches_item_query(query, &[label, &value]) {
                return;
            }
            items.push(
                Item::new(format!("kern-avail-info-{key}"), label.to_string())
                    .subtitle(value.clone())
                    .icon(IconName::Info)
                    .action(Action::copy(value).title("Copy Value")),
            );
        };

        push_info("pkg", "Package", self.kernel.package.clone());
        push_info("version", "Version", self.kernel.version.clone());
        if let Some(hdr) = &self.kernel.headers_package {
            push_info("headers", "Headers Package", hdr.clone());
        }
        if !self.kernel.description.is_empty() {
            push_info("desc", "Description", self.kernel.description.clone());
        }
        let scx_text = match self.kernel.sched_ext_hint {
            Some(true) => "Likely supported (CONFIG_SCHED_CLASS_EXT)".to_string(),
            Some(false) => "Not enabled in standard build".to_string(),
            None => "Unknown".to_string(),
        };
        push_info("scx", "sched_ext Support", scx_text);
        items
    }
}

impl LauncherPage for AvailableKernelPage {
    fn content(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        let mut list = List::new()
            .filtering(false)
            .title(self.kernel.package.clone())
            .loading(self.busy)
            .placeholder("Filter install options or package info…")
            .empty(
                EmptyView::new("No matching options")
                    .description("Clear the filter to view all kernel package options")
                    .icon(IconName::Download),
            );

        let action_items = self.build_action_items(query, cx);
        if !action_items.is_empty() {
            list = list.section(Section::new(crate::language::text("Actions")).items(action_items));
        }

        let info_items = self.build_info_items(query);
        if !info_items.is_empty() {
            list = list.section(Section::new("Package Details").items(info_items));
        }

        list.into()
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme();
        let mut badges = div().flex().items_center().gap(Spacing::XSmall.pixels());
        if self.kernel.installed {
            badges = badges.child(pill_badge(
                "Installed",
                Color::Success,
                theme.colors.element_background,
            ));
        } else {
            badges = badges.child(pill_badge(
                "Available",
                Color::Muted,
                theme.colors.element_background,
            ));
        }
        if self.kernel.sched_ext_hint == Some(true) {
            badges = badges.child(pill_badge(
                "sched_ext",
                Color::Success,
                theme.colors.element_background,
            ));
        }

        Some(
            div()
                .p(Spacing::Medium.pixels())
                .child(
                    div()
                        .px(Spacing::Large.pixels())
                        .py(Spacing::Medium.pixels())
                        .bg(theme.colors.surface_background)
                        .border_1()
                        .border_color(theme.colors.border_variant)
                        .rounded(Radius::Large.pixels())
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(Spacing::Medium.pixels())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(Spacing::Small.pixels())
                                        .child(
                                            Icon::new(IconName::Download)
                                                .size(IconSize::Small)
                                                .color(Color::Accent),
                                        )
                                        .child(
                                            Label::new(self.kernel.package.clone())
                                                .size(TextSize::Default)
                                                .color(Color::Default),
                                        )
                                        .child(pill_badge(
                                            self.kernel.version.clone(),
                                            Color::Muted,
                                            theme.colors.element_background,
                                        )),
                                )
                                .child(badges),
                        )
                        .when(!self.kernel.description.is_empty(), |el| {
                            el.child(
                                Label::new(self.kernel.description.clone())
                                    .size(TextSize::XSmall)
                                    .color(Color::Muted),
                            )
                        })
                        .children(self.status_notice.as_ref().map(|(text, is_err)| {
                            Label::new(SharedString::from(text.clone()))
                                .size(TextSize::XSmall)
                                .color(if *is_err { Color::Error } else { Color::Accent })
                        })),
                )
                .into_any_element(),
        )
    }
}

// ---------------------------------------------------------------------------
// ScxModePage
// ---------------------------------------------------------------------------

pub struct ScxModePage {
    scheduler: ScxSchedulerInfo,
    busy: bool,
    status_notice: Option<(String, bool)>,
    on_mutate: Option<OnMutate>,
}

impl ScxModePage {
    pub fn new(
        scheduler: ScxSchedulerInfo,
        on_mutate: Option<OnMutate>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            scheduler,
            busy: false,
            status_notice: None,
            on_mutate,
        }
    }

    fn apply_mode(&mut self, mode: ScxMode, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let sched_id = self.scheduler.id.clone();
        self.busy = true;
        self.status_notice = Some((
            format!("Switching to {} ({})…", self.scheduler.name, mode.label()),
            false,
        ));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { switch_scx_scheduler(&sched_id, mode) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(msg) => {
                        this.scheduler.active = true;
                        this.status_notice = Some((
                            summarize_output(
                                &msg,
                                &format!("Switched to {} ({}).", this.scheduler.name, mode.label()),
                            ),
                            false,
                        ));
                        if let Some(cb) = this.on_mutate.clone() {
                            cb(cx);
                        }
                    }
                    Err(err) => {
                        this.status_notice = Some((format!("{err:#}"), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl LauncherPage for ScxModePage {
    fn content(&mut self, query: &str, cx: &mut Context<Self>) -> Content {
        let items: Vec<Item> = ScxMode::ALL
            .iter()
            .copied()
            .filter(|mode| {
                matches_item_query(query, &[mode.label(), mode.cli_arg(), mode.description()])
            })
            .map(|mode| {
                let icon = match mode {
                    ScxMode::Auto => IconName::Sparkles,
                    ScxMode::Gaming => IconName::Gamepad,
                    ScxMode::LowLatency => IconName::Flame,
                    ScxMode::PowerSave => IconName::Battery,
                    ScxMode::Server => IconName::Server,
                };
                Item::new(format!("kern-scx-mode-{}", mode.cli_arg()), mode.label())
                    .subtitle(mode.description())
                    .icon(icon)
                    .accessory(Accessory::tag(mode.cli_arg()))
                    .action(
                        Action::listener(
                            format!("Apply {} ({})", self.scheduler.name, mode.label()),
                            cx,
                            move |this, _, cx| {
                                this.apply_mode(mode, cx);
                                Outcome::Stay
                            },
                        )
                        .icon(IconName::Check),
                    )
            })
            .collect();

        let mut list = List::new()
            .filtering(false)
            .title(format!("{} — Select Mode", self.scheduler.name))
            .loading(self.busy)
            .placeholder("Filter scheduler modes…")
            .empty(
                EmptyView::new("No matching modes")
                    .description("Clear the filter to see all scheduler modes")
                    .icon(IconName::Sliders),
            );

        if !items.is_empty() {
            list = list.section(Section::new("Scheduler Modes").items(items));
        }

        list.into()
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme();
        let (badge_text, badge_color) = if self.scheduler.active {
            ("Active", Color::Success)
        } else if self.scheduler.installed {
            ("Installed", Color::Accent)
        } else {
            ("Not Installed", Color::Warning)
        };

        Some(
            div()
                .p(Spacing::Medium.pixels())
                .child(
                    div()
                        .px(Spacing::Large.pixels())
                        .py(Spacing::Medium.pixels())
                        .bg(theme.colors.surface_background)
                        .border_1()
                        .border_color(theme.colors.border_variant)
                        .rounded(Radius::Large.pixels())
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(Spacing::Medium.pixels())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(Spacing::Small.pixels())
                                        .child(
                                            Icon::new(IconName::Sliders)
                                                .size(IconSize::Small)
                                                .color(Color::Accent),
                                        )
                                        .child(
                                            Label::new(self.scheduler.name.clone())
                                                .size(TextSize::Default)
                                                .color(Color::Default),
                                        )
                                        .child(pill_badge(
                                            self.scheduler.id.clone(),
                                            Color::Muted,
                                            theme.colors.element_background,
                                        )),
                                )
                                .child(pill_badge(
                                    badge_text,
                                    badge_color,
                                    theme.colors.element_background,
                                )),
                        )
                        .child(
                            Label::new(self.scheduler.description.clone())
                                .size(TextSize::XSmall)
                                .color(Color::Muted),
                        )
                        .when(!self.scheduler.installed, |el| {
                            el.child(
                                Label::new(
                                    "Binary not detected on PATH — install scx & scx-loader first.",
                                )
                                .size(TextSize::XSmall)
                                .color(Color::Warning),
                            )
                        })
                        .children(self.status_notice.as_ref().map(|(text, is_err)| {
                            Label::new(SharedString::from(text.clone()))
                                .size(TextSize::XSmall)
                                .color(if *is_err { Color::Error } else { Color::Accent })
                        })),
                )
                .into_any_element(),
        )
    }
}
