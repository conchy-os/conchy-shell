//! Quill follows an imported theme's original file on Linux. Only publish
//! the palette here so selecting another theme in Quill always sticks.
use std::fmt::Write;
use std::path::Path;

use gpui::{Hsla, Rgba};
use ui::Theme;

use super::desktop::hex;
use crate::config::write_atomic;

pub(super) fn sync(dir: &Path, theme: &Theme) -> anyhow::Result<()> {
    let path = dir.join("themes/Conchy.tdesktop-theme");
    let text = render(theme);
    if std::fs::read_to_string(&path).as_ref().ok() != Some(&text) {
        write_atomic(&path, &text)?;
    }
    Ok(())
}

// The foreground on a filled accent button must work with user accents
// too, including a dark accent in an otherwise dark theme.
fn on_accent(accent: Hsla) -> &'static str {
    let Rgba { r, g, b, .. } = Rgba::from(accent);
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
    if luminance > 0.179 {
        "#000000"
    } else {
        "#ffffff"
    }
}

fn render(theme: &Theme) -> String {
    let c = &theme.colors;
    let tint = theme.blurred_surface(None);
    let dark = theme.appearance.is_dark();
    // A light surface needs a stronger fill to keep dark text legible
    // when the wallpaper underneath is nearly black.
    let base = if dark {
        tint.alpha(1.)
    } else {
        c.background.alpha(1.).blend(tint.alpha(0.15))
    };
    // The GPUI root, Quill view and content can each paint windowBg.
    // Split the shell tint across the layers instead of stacking 62% fills.
    let opacity = if dark { tint.a } else { tint.a.max(0.88) };
    let alpha = 1. - (1. - opacity).cbrt();
    let glass = |color: Hsla, a: f32| format!("{}{:02x}", hex(color), (a * 255.).round() as u8);
    let accent = hex(c.accent);
    let label = on_accent(c.accent);
    let fg = hex(c.text);
    let panel = glass(base, 0.48);
    let muted = hex(base.blend(c.text.alpha(if dark { 0.78 } else { 0.92 })));
    let border = hex(base.blend(c.text.alpha(0.22)));
    let mut text = String::new();
    for (key, value) in [
        ("windowBg", glass(base, alpha)),
        ("windowFg", fg.clone()),
        ("windowBoldFg", fg),
        ("windowSubTextFg", muted.clone()),
        ("windowBgOver", hex(base.blend(c.accent.alpha(0.16)))),
        ("windowBgRipple", hex(base.blend(c.accent.alpha(0.26)))),
        ("windowBgActive", accent.clone()),
        ("windowFgActive", label.into()),
        ("windowActiveTextFg", accent.clone()),
        ("activeButtonBg", accent.clone()),
        (
            "activeButtonBgOver",
            hex(c.accent.blend(c.background.alpha(0.1))),
        ),
        ("activeButtonFg", label.into()),
        ("attentionButtonFg", hex(c.status.error)),
        ("boxTextFgError", hex(c.status.error)),
        ("menuBg", hex(base)),
        ("menuSeparatorFg", border.clone()),
        ("inputBorderFg", border),
        ("placeholderFg", muted.clone()),
        ("filterInputInactiveBg", panel.clone()),
        ("checkboxFg", muted),
        ("scrollBarBg", glass(c.text, 0.32)),
        ("titleBgActive", panel),
        // Quill also determines light vs dark from the chat list's RGB.
        ("dialogsBg", glass(c.background, 0.32)),
        ("dialogsUnreadBgMuted", hex(base.blend(c.text.alpha(0.35)))),
        ("msgInBg", hex(base.blend(c.text.alpha(0.06)))),
        ("msgOutBg", hex(base.blend(c.accent.alpha(0.22)))),
        ("msgOutServiceFg", accent),
    ] {
        writeln!(text, "{key}: {value};").unwrap();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn only_backgrounds_and_scrollbar_use_alpha() {
        for scheme in ui::builtin_schemes() {
            let theme = Theme::from_palette(scheme.name, scheme.palette);
            let text = render(&theme);
            let colors: BTreeMap<_, _> = text
                .lines()
                .map(|line| line.strip_suffix(';').unwrap().split_once(": ").unwrap())
                .collect();
            assert_eq!(colors.len(), 27);
            for (key, color) in &colors {
                let digits = color.strip_prefix('#').unwrap();
                assert!(digits.bytes().all(|b| b.is_ascii_hexdigit()));
                let translucent = matches!(
                    *key,
                    "windowBg"
                        | "dialogsBg"
                        | "titleBgActive"
                        | "filterInputInactiveBg"
                        | "scrollBarBg"
                );
                assert_eq!(digits.len(), if translucent { 8 } else { 6 }, "{key}");
            }
            assert_eq!(&colors["dialogsBg"][..7], hex(theme.colors.background));
            let alpha = u8::from_str_radix(&colors["windowBg"][7..], 16).unwrap() as f32 / 255.;
            let combined = 1. - (1. - alpha).powi(3);
            if theme.appearance.is_dark() {
                assert_eq!(&colors["windowBg"][..7], hex(theme.palette.base02));
                assert!((combined - Theme::DEFAULT_BLUR_SURFACE_OPACITY).abs() < 0.01);
            } else {
                assert!((0.87..0.89).contains(&combined));
            }
        }
    }

    #[test]
    fn one_file_follows_accent_changes_without_unnecessary_replacements() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("themes/Conchy.tdesktop-theme");
        let mut theme = Theme::default();
        for (color, label) in [(0xffb2ba, "#000000"), (0x123456, "#ffffff")] {
            theme.colors.accent = gpui::rgb(color).into();
            sync(dir.path(), &theme).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains(&format!("activeButtonBg: #{color:06x};")));
            assert!(text.contains(&format!("activeButtonFg: {label};")));
            let inode = path.metadata().unwrap().ino();
            sync(dir.path(), &theme).unwrap();
            assert_eq!(path.metadata().unwrap().ino(), inode);
        }
    }
}
