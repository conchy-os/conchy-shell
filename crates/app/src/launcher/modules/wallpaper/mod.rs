//! Wallpaper module: a grid of thumbnails. Applying one generates a matching
//! Material You theme in the background; with `auto_theme` it becomes the
//! active theme, otherwise it waits above the grid until picked.

pub mod config;

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use futures_signals::signal::SignalExt;
use futures_util::StreamExt;
use gpui::{AnyElement, App, Context, Global, Hsla, SharedString, Window, div, prelude::*, px};
use services::{WallpaperCommand, WallpaperEngine};
use ui::{
    ActiveTheme, Base16Palette, Color, Icon, IconName, IconSize, Label, LabelCommon,
    MaterialPalette, Radius, Spacing, TextSize, Theme, WallpaperPalettes,
};

use self::config::{WallpaperConfig, WallpaperScheme};
use crate::config::ActiveConfig;
use crate::launcher::action::{Action, Outcome};
use crate::launcher::content::{Content, EmptyView, Grid, Item, ItemIcon};
use crate::launcher::modules::theme::{apply_material, apply_palette, palette_is_active};
use crate::launcher::page::{LauncherPage, ModuleDescriptor, ModuleMeta};
use crate::state::{AppState, watch};

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "webp"];

/// Width over height of a thumbnail.
const THUMB_ASPECT_RATIO: f32 = 1.9;

pub fn descriptor(config: &WallpaperConfig) -> ModuleDescriptor {
    let config = config.clone();
    ModuleDescriptor::new(
        ModuleMeta {
            id: "wallpaper",
            prefix: config.prefix.clone().into(),
            name: "Wallpaper",
            icon: IconName::Image,
            description: "Browse and set wallpapers",
            default: false,
            in_help: true,
        },
        move |cx| WallpaperModule::new(&config, cx),
    )
}

/// The theme generated from the last applied wallpaper. A global, so it
/// outlives the launcher window.
#[derive(Default)]
pub(crate) struct GeneratedTheme {
    state: Generation,
    /// Bumped per wallpaper, so a slower earlier run can't land last.
    id: u64,
}

#[derive(Default)]
enum Generation {
    #[default]
    Idle,
    Running(SharedString),
    Ready(SharedString, Box<WallpaperPalettes>),
    Failed(SharedString),
}

impl Global for GeneratedTheme {}

/// What the last generation is up to, for the places that offer its themes.
pub(crate) enum GenerationStatus {
    Idle,
    Running(SharedString),
    Ready,
    Failed(SharedString),
}

pub(crate) fn generation_status(cx: &App) -> GenerationStatus {
    match cx.try_global::<GeneratedTheme>().map(|g| &g.state) {
        Some(Generation::Running(name)) => GenerationStatus::Running(name.clone()),
        Some(Generation::Ready(..)) => GenerationStatus::Ready,
        Some(Generation::Failed(err)) => GenerationStatus::Failed(err.clone()),
        _ => GenerationStatus::Idle,
    }
}

/// The wallpaper the last generated theme came from, with both its palettes.
pub(crate) fn generated_palettes(cx: &App) -> Option<(SharedString, WallpaperPalettes)> {
    match &cx.try_global::<GeneratedTheme>()?.state {
        Generation::Ready(name, palettes) => Some((name.clone(), **palettes)),
        _ => None,
    }
}

const GENERATED_PREFIX: &str = "Wallpaper: ";

/// The theme name `apply_palette` gets for a wallpaper's palette.
pub(crate) fn generated_theme_name(wallpaper: &str) -> String {
    format!("{GENERATED_PREFIX}{wallpaper}")
}

/// The wallpaper a theme name made by [`generated_theme_name`] came from.
pub(crate) fn wallpaper_of_theme_name(name: &str) -> Option<&str> {
    name.strip_prefix(GENERATED_PREFIX)
}

struct WallpaperEntry {
    path: PathBuf,
    name: String,
    extension: String,
    /// Part of the thumbnail key, so a file overwritten in place re-renders.
    mtime: Option<SystemTime>,
}

pub struct WallpaperModule {
    directory: PathBuf,
    entries: Vec<WallpaperEntry>,
    scanning: bool,
    columns: usize,
    matugen: bool,
    apply_failed: bool,
}

impl WallpaperModule {
    fn new(config: &WallpaperConfig, cx: &mut Context<Self>) -> Self {
        let directory = expand_tilde(&config.directory);
        let scan_dir = directory.clone();
        cx.spawn(async move |this, cx| {
            let entries = cx
                .background_spawn(async move {
                    let mut entries = scan_wallpapers(&scan_dir);
                    let bundled = Path::new("/usr/share/backgrounds/conchy");
                    if bundled.is_dir() && scan_dir != bundled {
                        entries.extend(scan_wallpapers(bundled));
                    }
                    entries
                })
                .await;
            this.update(cx, |this, cx| {
                this.entries = entries;
                this.scanning = false;
                cx.notify();
            })
            .ok();
        })
        .detach();

        watch(cx, AppState::wallpaper(cx).subscribe(), |_, _, cx| {
            cx.notify()
        });
        cx.default_global::<GeneratedTheme>();
        cx.observe_global::<GeneratedTheme>(|_, cx| cx.notify())
            .detach();

        Self {
            directory,
            entries: Vec::new(),
            scanning: true,
            columns: config.columns.max(1),
            matugen: config.matugen,
            apply_failed: false,
        }
    }
}

fn set_action(
    cx: &Context<WallpaperModule>,
    path: PathBuf,
    title: &'static str,
    motion: bool,
) -> Action {
    Action::listener(crate::language::text(title), cx, move |_, _, cx| {
        let request = AppState::wallpaper(cx).request(WallpaperCommand::SetWallpaper {
            path: path.clone(),
            motion,
        });
        cx.spawn(async move |this, cx| {
            let failed = request.await.is_err();
            let _ = this.update(cx, |this, cx| {
                this.apply_failed = failed;
                cx.notify();
            });
        })
        .detach();
        Outcome::Stay
    })
    .icon(if motion {
        IconName::Sparkles
    } else {
        IconName::Image
    })
}

/// Follow successful selections even after the launcher closes. The service
/// also reports CLI changes, so both routes use the same source image.
fn follow_selections(cx: &mut App) {
    let mut changes = AppState::wallpaper(cx).subscribe().to_stream();
    cx.spawn(async move |cx| {
        while let Some(data) = changes.next().await {
            let Some(path) = data.current else { continue };
            cx.update(|cx| {
                let config = &cx.config().launcher.modules.wallpaper;
                if config.sync_lock_greeter {
                    crate::config::sync_lock_and_greeter(true, &config.lock_wallpaper);
                }
                if config.matugen || config.auto_theme {
                    let name = wallpaper_name(&path);
                    generate_theme(path, name, config.matugen_scheme, config.auto_theme, cx);
                }
            });
        }
    })
    .detach();
}

/// The name a wallpaper's theme goes by: the file name without extension, as
/// the picker shows it.
pub(crate) fn wallpaper_name(path: &Path) -> SharedString {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "wallpaper".into())
        .into()
}

/// Make the generated theme the active one, in the light or dark variant
/// that matches what is active now.
fn apply_generated(name: &str, palettes: &WallpaperPalettes, cx: &mut App) {
    let dark = cx.theme().appearance.is_dark();
    let name: SharedString = generated_theme_name(name).into();
    let material = if dark {
        palettes.material_dark
    } else {
        palettes.material_light
    };
    match material {
        Some(material) => apply_material(name, material, cx),
        None => apply_palette(name, if dark { palettes.dark } else { palettes.light }, cx),
    }
}

/// Derive the palettes from a wallpaper off the UI thread and offer them in
/// the wallpaper header and the theme list; with `auto_apply` they also
/// become the active theme.
pub(crate) fn generate_theme(
    path: PathBuf,
    name: SharedString,
    scheme: WallpaperScheme,
    auto_apply: bool,
    cx: &mut App,
) {
    let global = cx.default_global::<GeneratedTheme>();
    global.id += 1;
    global.state = Generation::Running(name.clone());
    let id = global.id;
    // Open windows don't observe the global; have them show the new state.
    cx.refresh_windows();

    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                Base16Palette::generate_from_wallpaper(&path, scheme.matugen_type())
            })
            .await;
        cx.update(|cx| {
            if cx.global::<GeneratedTheme>().id != id {
                return;
            }
            let state = match result {
                Ok(palettes) => {
                    if auto_apply {
                        apply_generated(&name, &palettes, cx);
                    }
                    Generation::Ready(name, Box::new(palettes))
                }
                Err(err) => {
                    tracing::warn!("Failed to generate a theme from the wallpaper: {err}");
                    Generation::Failed(err.to_string().into())
                }
            };
            cx.global_mut::<GeneratedTheme>().state = state;
            cx.refresh_windows();
        });
    })
    .detach();
}

/// Rebuild the generated palettes from the wallpaper that is up, e.g. after
/// the scheme changed or when none was generated yet; `apply` also makes them
/// the active theme.
pub(crate) fn regenerate_from_current(apply: bool, cx: &mut App) {
    let scheme = cx.config().launcher.modules.wallpaper.matugen_scheme;
    let global = cx.default_global::<GeneratedTheme>();
    global.id += 1;
    global.state = Generation::Running("the current wallpaper".into());
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        let path = cx
            .background_spawn(async { services::current_wallpaper() })
            .await;
        cx.update(|cx| match path {
            Some(path) => generate_theme(path.clone(), wallpaper_name(&path), scheme, apply, cx),
            None => {
                let global = cx.default_global::<GeneratedTheme>();
                global.id += 1;
                global.state = Generation::Failed(
                    "Could not tell which wallpaper is set; pick one with ;wp".into(),
                );
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// At startup, retheme to the wallpaper that is up if `auto_theme` is on.
/// A theme the user picked by hand is left alone: only the default theme and
/// themes generated from an earlier wallpaper follow the wallpaper.
pub(crate) fn sync_theme_with_wallpaper(cx: &mut App) {
    follow_selections(cx);
    let config = &cx.config().launcher.modules.wallpaper;
    crate::config::sync_lock_and_greeter(config.sync_lock_greeter, &config.lock_wallpaper);
    if !config.auto_theme {
        return;
    }
    let scheme = config.matugen_scheme;

    cx.spawn(async move |cx| {
        let Some(path) = cx
            .background_spawn(async { services::current_wallpaper() })
            .await
        else {
            return;
        };
        cx.update(|cx| {
            // A selection made while the startup query was pending wins.
            if AppState::wallpaper(cx).get().current.is_some() {
                return;
            }
            let name = wallpaper_name(&path);
            let theme = cx.theme();
            let follows_wallpaper = theme.name == "Eclipse"
                || theme.name == Theme::default().name
                || wallpaper_of_theme_name(&theme.name).is_some();
            let up_to_date = wallpaper_of_theme_name(&theme.name) == Some(name.as_ref());
            if follows_wallpaper && !up_to_date {
                generate_theme(path, name, scheme, true, cx);
            }
        });
    })
    .detach();
}

/// A clickable chip previewing one generated palette.
pub(crate) fn palette_chip(
    id: &'static str,
    label: &'static str,
    palette: Base16Palette,
    material: Option<MaterialPalette>,
    name: SharedString,
    cx: &App,
) -> impl IntoElement {
    let colors = cx.theme().colors();
    let active = palette_is_active(&palette, cx.theme());
    let swatch = |color: Hsla| div().size(px(10.)).rounded(Radius::Full.pixels()).bg(color);

    let swatches = if let Some(m) = material {
        vec![
            m.primary,
            m.secondary,
            m.tertiary,
            m.surface_container,
            m.error,
        ]
    } else {
        vec![
            palette.base05,
            palette.base08,
            palette.base0b,
            palette.base0d,
            palette.base0e,
        ]
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .gap(Spacing::Small.pixels())
        .px(Spacing::Medium.pixels())
        .py(px(4.))
        .rounded(Radius::Small.pixels())
        .bg(palette.base00)
        .border_1()
        .border_color(if active {
            colors.primary
        } else {
            colors.border
        })
        .cursor_pointer()
        .hover(|s| s.border_color(colors.primary))
        .child(
            div()
                .flex()
                .gap(px(2.))
                .children(swatches.into_iter().map(swatch)),
        )
        .child(
            div()
                .text_size(TextSize::XSmall.rems())
                .text_color(palette.base05)
                .child(label),
        )
        .on_click(move |_, _, cx| {
            if let Some(m) = material {
                apply_material(generated_theme_name(&name).into(), m, cx);
            } else {
                apply_palette(generated_theme_name(&name).into(), palette, cx);
            }
        })
}

impl LauncherPage for WallpaperModule {
    fn content(&mut self, _query: &str, cx: &mut Context<Self>) -> Content {
        let native = AppState::wallpaper(cx).get().engine == WallpaperEngine::Conchy;
        let dir = self.directory.display().to_string();
        let empty = if self.scanning {
            EmptyView::new(format!("Scanning {dir}…"))
        } else {
            EmptyView::new(format!("No images in {dir}")).icon(IconName::Image)
        };
        Grid::new(self.columns.min(self.entries.len().max(1)))
            .aspect_ratio(THUMB_ASPECT_RATIO)
            .loading(self.scanning)
            .empty(empty)
            .items(self.entries.iter().map(|entry| {
                let location = entry.path.to_string_lossy().to_string();
                let motion_available = native && entry.extension != "GIF";
                let primary = if motion_available {
                    "Set Still"
                } else {
                    "Set Wallpaper"
                };
                let mut item = Item::new(location.clone(), entry.name.clone())
                    .keywords(entry.extension.clone())
                    .icon(ItemIcon::Thumbnail {
                        path: entry.path.clone(),
                        mtime: entry.mtime,
                    })
                    .action(set_action(cx, entry.path.clone(), primary, false));
                if motion_available {
                    item = item.action(set_action(cx, entry.path.clone(), "Set with Motion", true));
                }
                item.action(
                    Action::open(location.clone()).title(crate::language::text("Open in Viewer")),
                )
                .action(
                    Action::copy(location)
                        .title("Copy Path")
                        .shortcut("ctrl-shift-c"),
                )
            }))
            .into()
    }

    fn render_header(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.apply_failed {
            return Some(
                div()
                    .px(Spacing::XLarge.pixels())
                    .py(Spacing::Medium.pixels())
                    .child(
                        Label::new(crate::language::tr(
                            "Could not set wallpaper",
                            "Не удалось установить обои",
                        ))
                        .color(Color::Error),
                    )
                    .into_any_element(),
            );
        }
        if !self.matugen {
            return None;
        }
        let colors = cx.theme().colors();
        let (status, status_color): (SharedString, Color) = match &cx
            .global::<GeneratedTheme>()
            .state
        {
            Generation::Idle => (
                crate::language::text("Apply a wallpaper to generate one").into(),
                Color::Muted,
            ),
            Generation::Running(name) => (format!("Generating from {name}…").into(), Color::Muted),
            Generation::Ready(name, _) => (format!("From {name}").into(), Color::Muted),
            Generation::Failed(err) => (err.clone(), Color::Error),
        };
        let chips = match &cx.global::<GeneratedTheme>().state {
            Generation::Ready(name, palettes) => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(Spacing::Medium.pixels())
                    .child(palette_chip(
                        "wallpaper-theme-dark",
                        "Dark",
                        palettes.dark,
                        palettes.material_dark,
                        name.clone(),
                        cx,
                    ))
                    .child(palette_chip(
                        "wallpaper-theme-light",
                        "Light",
                        palettes.light,
                        palettes.material_light,
                        name.clone(),
                        cx,
                    )),
            ),
            _ => None,
        };

        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(Spacing::Large.pixels())
                .px(Spacing::XLarge.pixels())
                .py(Spacing::Medium.pixels())
                .bg(colors.surface_background)
                .border_b_1()
                .border_color(colors.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Spacing::Large.pixels())
                        .min_w(px(0.))
                        .child(
                            Icon::new(IconName::Palette)
                                .size(IconSize::Small)
                                .color(Color::Accent),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w(px(0.))
                                .child(
                                    Label::new(crate::language::text("Theme from wallpaper"))
                                        .size(TextSize::Small),
                                )
                                .child(
                                    Label::new(status)
                                        .size(TextSize::XSmall)
                                        .color(status_color)
                                        .truncate(),
                                ),
                        ),
                )
                .children(chips)
                .into_any_element(),
        )
    }
}

pub(crate) fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

fn scan_wallpapers(dir: &Path) -> Vec<WallpaperEntry> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        tracing::warn!("Could not read wallpaper directory: {}", dir.display());
        return Vec::new();
    };

    let mut entries: Vec<WallpaperEntry> = read_dir
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            let extension = path.extension()?.to_str()?.to_lowercase();
            if !path.is_file() || !IMAGE_EXTENSIONS.contains(&extension.as_str()) {
                return None;
            }
            let name = path.file_stem()?.to_str()?.to_string();
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            Some(WallpaperEntry {
                path,
                name,
                extension: extension.to_uppercase(),
                mtime,
            })
        })
        .collect();

    entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
    entries
}
