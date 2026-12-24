//! The theme system.

use gpui::{App, Global, Hsla, Pixels, SharedString, px};
use serde::{Deserialize, Serialize};

mod base16;
mod color_string;
mod colors;
mod material;
#[macro_use]
mod refineable;
mod refinement;
mod schemes;
mod tokens;

pub use base16::{Base16Palette, WallpaperPalettes};
pub use colors::{Color, StatusColors, ThemeColors};
pub use material::{MaterialPalette, WallpaperMaterialPalettes};
pub use refinement::{StatusColorsRefinement, ThemeColorsRefinement};
pub use schemes::{ThemeScheme, builtin_schemes};
pub use tokens::{
    Fade, IconSize, Opacity, Radius, Spacing, TextSize, inset_radius, nested_radius, radius_scale,
};

/// Whether a theme is a light or a dark variant.
///
/// Derived from the palette's background lightness - components branch on
/// it for the handful of decisions that genuinely differ (shadow strength,
/// overlay direction).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}

/// The active theme, stored as a gpui [`Global`].
///
/// Holds the resolved [`ThemeColors`] plus the palette and overrides they
/// were derived from, so the theme can be written back without losing the
/// distinction between the scheme and the pinned tokens.
#[derive(Debug, Clone)]
pub struct Theme {
    /// Display name of the underlying scheme.
    pub name: SharedString,
    /// Light or dark, derived from the palette.
    pub appearance: Appearance,
    /// Resolved semantic tokens: palette expansion with `overrides` applied.
    pub colors: ThemeColors,
    /// The palette `colors` was derived from.
    pub palette: Base16Palette,
    /// User overrides layered on top of the palette expansion.
    pub overrides: ThemeColorsRefinement,
    /// Base font size.
    pub font_size: Pixels,
    /// Multiplier on every [`Radius`]: `0` square, `1` the token values.
    pub radius_scale: f32,
    /// Shell-wide surface opacity, `0.0..=1.0`; see [`surface`](Self::surface).
    pub opacity: f32,
}

impl Global for Theme {}

impl Theme {
    /// Default base font size, matching what the shell shipped before sizes
    /// became configurable tokens.
    pub const DEFAULT_FONT_SIZE: Pixels = px(13.0);
    pub const DEFAULT_RADIUS_SCALE: f32 = 1.0;
    pub const DEFAULT_OPACITY: f32 = 1.0;
    /// Default opacity for translucent surfaces backed by compositor blur.
    pub const DEFAULT_BLUR_SURFACE_OPACITY: f32 = 0.62;

    /// Build a theme from a palette, with no overrides.
    pub fn from_palette(name: impl Into<SharedString>, palette: Base16Palette) -> Self {
        Self {
            name: name.into(),
            appearance: palette.appearance(),
            colors: palette.into_colors(),
            palette,
            overrides: ThemeColorsRefinement::default(),
            font_size: Self::DEFAULT_FONT_SIZE,
            radius_scale: Self::DEFAULT_RADIUS_SCALE,
            opacity: Self::DEFAULT_OPACITY,
        }
    }

    /// Build a theme from a native Material You palette.
    pub fn from_material(name: impl Into<SharedString>, material: MaterialPalette) -> Self {
        Self {
            name: name.into(),
            appearance: material.appearance,
            colors: material.into_colors(),
            palette: material.into_base16(),
            overrides: ThemeColorsRefinement::default(),
            font_size: Self::DEFAULT_FONT_SIZE,
            radius_scale: Self::DEFAULT_RADIUS_SCALE,
            opacity: Self::DEFAULT_OPACITY,
        }
    }

    /// The fill of a shell surface (bar, panel, launcher, OSD, popup, dock):
    /// the theme background at `opacity`, or at the theme's own opacity when
    /// a surface sets none. The one place the `0.0..=1.0` clamp lives.
    pub fn surface(&self, opacity: Option<f32>) -> Hsla {
        self.colors
            .background
            .opacity(self.surface_opacity(opacity))
    }

    /// The fill of a translucent floating surface (launcher, bar dropdown
    /// panels, tray menus, notification popups) over compositor blur: tinted
    /// with `base02` at `opacity`, defaulting to [`DEFAULT_BLUR_SURFACE_OPACITY`].
    pub fn blurred_surface(&self, opacity: Option<f32>) -> Hsla {
        self.palette.base02.opacity(
            opacity
                .unwrap_or(Self::DEFAULT_BLUR_SURFACE_OPACITY)
                .clamp(0.0, 1.0),
        )
    }

    /// The opacity [`surface`](Self::surface) would use.
    pub fn surface_opacity(&self, opacity: Option<f32>) -> f32 {
        opacity.unwrap_or(self.opacity).clamp(0.0, 1.0)
    }

    pub fn set_radius_scale(&mut self, scale: f32) {
        self.radius_scale = scale.clamp(0.0, Radius::MAX_SCALE);
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = opacity.clamp(0.0, 1.0);
    }

    /// The resolved semantic tokens.
    #[inline(always)]
    pub fn colors(&self) -> &ThemeColors {
        &self.colors
    }

    /// Whether this theme is light or dark.
    #[inline(always)]
    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    /// Swap the palette, keeping the current overrides and font size.
    pub fn set_palette(&mut self, name: impl Into<SharedString>, palette: Base16Palette) {
        self.name = name.into();
        self.appearance = palette.appearance();
        self.palette = palette;
        self.resolve();
    }

    /// Swap the theme to a native Material You palette.
    pub fn set_material(&mut self, name: impl Into<SharedString>, material: MaterialPalette) {
        self.name = name.into();
        self.appearance = material.appearance;
        self.palette = material.into_base16();
        self.colors = material.into_colors();
        self.overrides.refine(&mut self.colors);
    }

    /// Replace the user overrides, keeping the current palette.
    pub fn set_overrides(&mut self, overrides: ThemeColorsRefinement) {
        self.overrides = overrides;
        self.resolve();
    }

    /// Recompute [`colors`](Self::colors) from the palette and overrides.
    fn resolve(&mut self) {
        self.colors = self.palette.into_colors();
        self.overrides.refine(&mut self.colors);
    }

    /// Initialize the global theme. Call once at startup.
    pub fn init(cx: &mut App) {
        Theme::set(Theme::default(), cx);
    }

    /// Borrow the global theme.
    #[inline(always)]
    pub fn global(cx: &App) -> &Theme {
        cx.global::<Theme>()
    }

    /// Mutably borrow the global theme.
    #[inline(always)]
    pub fn global_mut(cx: &mut App) -> &mut Theme {
        cx.global_mut::<Theme>()
    }

    /// Replace the global theme. The only way to install one: it also hands
    /// the radius scale to the tokens, which read it without a context, and
    /// repaints every window - the bar and dock would otherwise keep the old
    /// look until something else dirtied them.
    pub fn set(theme: Theme, cx: &mut App) {
        tokens::set_radius_scale(theme.radius_scale);
        cx.set_global(theme);
        cx.refresh_windows();
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_palette("Default Dark", Base16Palette::default())
    }
}

/// Convenient access to the active theme.
pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    #[inline(always)]
    fn theme(&self) -> &Theme {
        Theme::global(self)
    }
}

/// On-disk representation of a theme (`theme.toml`).
///
/// Stores the palette and the overrides, never the resolved tokens: those
/// would go stale the moment the derivation changes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StoredTheme {
    pub name: String,
    pub font_size: f32,
    /// Corner radius multiplier: `0.0` square everywhere, `1.0` the default.
    pub radius_scale: f32,
    /// Surface opacity for the bar, panels, launcher, OSD, popups and dock,
    /// `0.0..=1.0`. Each surface can override it in `config.toml`.
    pub opacity: f32,
    pub base16: Base16Palette,
    #[serde(skip_serializing_if = "ThemeColorsRefinement::is_empty")]
    pub colors: ThemeColorsRefinement,
}

impl Default for StoredTheme {
    fn default() -> Self {
        Self::from_theme(&Theme::default())
    }
}

impl StoredTheme {
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            name: theme.name.to_string(),
            font_size: theme.font_size.into(),
            radius_scale: theme.radius_scale,
            opacity: theme.opacity,
            base16: theme.palette,
            colors: theme.overrides,
        }
    }

    pub fn into_theme(self) -> Theme {
        let mut theme = Theme::from_palette(self.name, self.base16);
        theme.font_size = px(self.font_size);
        theme.set_radius_scale(self.radius_scale);
        theme.set_opacity(self.opacity);
        theme.set_overrides(self.colors);
        theme
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_win_over_the_palette_derivation() {
        let mut theme = Theme::default();
        let derived_accent = theme.colors().accent;

        let overrides = ThemeColorsRefinement {
            accent: Some(gpui::hsla(0.0, 1.0, 0.5, 1.0)),
            ..Default::default()
        };
        theme.set_overrides(overrides);

        assert_ne!(theme.colors().accent, derived_accent);
        // Untouched tokens still come from the palette.
        assert_eq!(theme.colors().background, theme.palette.base00);
    }

    /// The point of keeping palette and overrides separate: changing scheme
    /// must not silently discard what the user pinned.
    #[test]
    fn overrides_survive_a_palette_swap() {
        let mut theme = Theme::default();
        let pinned = gpui::hsla(0.0, 1.0, 0.5, 1.0);
        theme.set_overrides(ThemeColorsRefinement {
            accent: Some(pinned),
            ..Default::default()
        });

        let mut light = Base16Palette::default();
        std::mem::swap(&mut light.base00, &mut light.base07);
        theme.set_palette("Swapped", light);

        assert_eq!(theme.colors().accent, pinned);
        assert_eq!(theme.appearance, Appearance::Light);
        assert_eq!(theme.colors().background, light.base00);
    }

    #[test]
    fn stored_theme_round_trips_through_toml() {
        let mut theme = Theme {
            font_size: px(15.0),
            ..Default::default()
        };
        theme.set_overrides(ThemeColorsRefinement {
            text_accent: Some(gpui::hsla(0.5, 1.0, 0.5, 1.0)),
            ..Default::default()
        });

        let encoded = toml::to_string_pretty(&StoredTheme::from_theme(&theme)).unwrap();
        let decoded: StoredTheme = toml::from_str(&encoded).unwrap();
        let restored = decoded.into_theme();

        assert_eq!(restored.name, theme.name);
        assert_eq!(restored.font_size, theme.font_size);
        assert_eq!(restored.palette, theme.palette);
        assert_eq!(restored.colors, theme.colors);
    }

    /// A theme with no overrides should not litter the file with 50 nulls.
    #[test]
    fn a_plain_theme_serializes_without_a_colors_table() {
        let encoded = toml::to_string_pretty(&StoredTheme::from_theme(&Theme::default())).unwrap();
        assert!(!encoded.contains("[colors]"), "{encoded}");
        assert!(encoded.contains("base00"), "{encoded}");
    }

    #[test]
    fn font_size_is_independent_of_the_palette() {
        let mut theme = Theme {
            font_size: px(18.0),
            ..Default::default()
        };
        theme.set_palette("Other", Base16Palette::default());
        assert_eq!(theme.font_size, px(18.0));
    }

    /// Like the font size, the corner style and opacity are the user's, not
    /// the scheme's: a palette swap keeps them, and so does a save.
    #[test]
    fn radius_scale_and_opacity_survive_a_palette_swap_and_a_round_trip() {
        let mut theme = Theme::default();
        theme.set_radius_scale(0.0);
        theme.set_opacity(0.8);
        theme.set_palette("Other", Base16Palette::default());
        assert_eq!(theme.radius_scale, 0.0);
        assert_eq!(theme.opacity, 0.8);

        let encoded = toml::to_string_pretty(&StoredTheme::from_theme(&theme)).unwrap();
        let restored: StoredTheme = toml::from_str(&encoded).unwrap();
        let restored = restored.into_theme();
        assert_eq!(restored.radius_scale, 0.0);
        assert_eq!(restored.opacity, 0.8);
    }

    /// A `theme.toml` written before these keys existed keeps today's look.
    #[test]
    fn a_theme_file_without_the_new_keys_gets_the_defaults() {
        let theme: StoredTheme = toml::from_str("name = \"Old\"\nfont_size = 13.0\n").unwrap();
        let theme = theme.into_theme();
        assert_eq!(theme.radius_scale, Theme::DEFAULT_RADIUS_SCALE);
        assert_eq!(theme.opacity, Theme::DEFAULT_OPACITY);
    }

    #[test]
    fn surface_clamps_once_and_prefers_the_override() {
        let mut theme = Theme::default();
        theme.set_opacity(0.5);
        assert_eq!(theme.surface(None).a, theme.colors.background.a * 0.5);
        assert_eq!(theme.surface_opacity(Some(0.25)), 0.25);
        assert_eq!(theme.surface_opacity(Some(7.0)), 1.0);
        assert_eq!(theme.surface_opacity(Some(-1.0)), 0.0);
        theme.set_opacity(3.0);
        assert_eq!(theme.opacity, 1.0);
    }

    #[test]
    fn blurred_surface_tints_base02_and_clamps_opacity() {
        let theme = Theme::default();
        assert_eq!(
            theme.blurred_surface(None),
            theme
                .palette
                .base02
                .opacity(Theme::DEFAULT_BLUR_SURFACE_OPACITY)
        );
        assert_eq!(
            theme.blurred_surface(Some(0.45)),
            theme.palette.base02.opacity(0.45)
        );
        assert_eq!(theme.blurred_surface(Some(2.0)).a, theme.palette.base02.a);
        assert_eq!(theme.blurred_surface(Some(-0.5)).a, 0.0);
    }
}
