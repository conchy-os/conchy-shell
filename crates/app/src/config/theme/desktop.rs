//! The compositor and terminal read optional, generated color fragments.
//! Never rewrite a user's primary configuration.
use crate::config::{config_dir, write_atomic};
use gpui::{Hsla, Rgba};
use ui::Theme;

pub(super) fn hex(color: Hsla) -> String {
    let c = Rgba::from(color);
    let [r, g, b] = [c.r, c.g, c.b].map(|v| (v * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn fragments(theme: &Theme) -> [(&'static str, String); 2] {
    let p = theme.palette;
    let accent = hex(theme.colors.accent);
    let muted = hex(p.base02);
    let bg = hex(theme.colors.background);
    let fg = hex(theme.colors.text);
    let frame = format!(
        "layout {{\n    focus-ring {{\n        active-color \"{accent}\"\n        inactive-color \"{muted}\"\n    }}\n}}\n"
    );
    let selection = hex(p.base03);
    let terminal = format!(
        "background = {bg}\nforeground = {fg}\ncursor-color = {accent}\ncursor-text = {bg}\nselection-background = {selection}\nselection-foreground = {fg}\npalette = 0={muted}\npalette = 4={accent}\npalette = 7={fg}\npalette = 12={accent}\npalette = 15={fg}\n"
    );
    [("frame.kdl", frame), ("ghostty-colors", terminal)]
}

pub(crate) fn sync(theme: &Theme) {
    let Ok(dir) = config_dir() else { return };
    if let Some(home) = dir.parent()
        && let Err(err) = super::zed::sync(home, theme)
    {
        tracing::warn!("Failed to publish Zed theme: {err:#}");
    }
    for (name, text) in fragments(theme) {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_ref() != Some(&text)
            && let Err(err) = write_atomic(&path, &text)
        {
            tracing::warn!("Failed to publish {name}: {err:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_accent_drives_frame_and_terminal() {
        let mut theme = Theme::default();
        theme.colors.accent = gpui::rgb(0x9abcde).into();
        let [(_, frame), (_, terminal)] = fragments(&theme);
        assert!(frame.contains("active-color \"#9abcde\""));
        assert!(terminal.contains("cursor-color = #9abcde\n"));
        assert!(terminal.contains("palette = 4=#9abcde\n"));
    }
}
