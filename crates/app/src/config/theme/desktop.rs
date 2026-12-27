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
    let bg = hex(p.base02);
    let fg = hex(theme.colors.text);
    let frame = format!(
        "layout {{\n    focus-ring {{\n        active-color \"{accent}\"\n        inactive-color \"{muted}\"\n    }}\n}}\n"
    );
    let selection = hex(p.base03);
    let mut terminal = format!(
        "background = {bg}\nbackground-opacity = 0.46\nforeground = {fg}\ncursor-color = {accent}\ncursor-text = {bg}\nselection-background = {selection}\nselection-foreground = {fg}\n"
    );
    // Some generated Base16 slots are dark containers. Keep ANSI text legible
    // while retaining distinct error, success and warning hues.
    let dark = theme.colors.background.l < 0.5;
    let tone = |mut color: Hsla, lightness: f32| {
        color.l = if dark { lightness } else { 1.0 - lightness };
        hex(color)
    };
    let tint = |hue: f32, lightness: f32| {
        let mut c = theme.colors.accent;
        c.h = hue / 360.;
        c.s = (c.s * 0.55).clamp(0.20, 0.43);
        tone(c, lightness)
    };
    let colors = [
        muted,
        tone(p.base08, 0.73),
        tint(135., 0.71),
        tint(43., 0.73),
        accent.clone(),
        tone(p.base0e, 0.74),
        tone(p.base0c, 0.70),
        fg.clone(),
        tone(p.base03, 0.55),
        tone(p.base08, 0.82),
        tint(135., 0.81),
        tint(43., 0.83),
        accent,
        tone(p.base0e, 0.84),
        tone(p.base0c, 0.81),
        fg,
    ];
    for (index, color) in colors.into_iter().enumerate() {
        terminal.push_str(&format!("palette = {index}={color}\n"));
    }
    [("frame.kdl", frame), ("ghostty-colors", terminal)]
}

// Use terminal colors so the prompt follows reloads without rewriting it
// on every wallpaper change.
fn legacy_ansi_prompt(text: &str) -> String {
    text.replace("#111318", "black")
        .replace("#56d4dd", "blue")
        .replace("#6bc46d", "green")
        .replace("#b6c2ce", "white")
        .replace("#4a5260", "black")
        .replace("#e6edf3", "white")
}

pub(crate) fn ansi_prompt(text: &str) -> String {
    legacy_ansi_prompt(text)
        .replace(
            "[](fg:black)[  $time ](fg:white bg:black)[](fg:black)",
            "[ $time](fg:white)",
        )
        .replace("[$user]($style)@", "[$user](fg:white)@")
        .replace("[$hostname]($style) ", "[$hostname](fg:blue) ")
}

fn migrate_prompt(home: &std::path::Path) -> anyhow::Result<()> {
    let path = home.join("starship.toml");
    if path.is_symlink() || !path.is_file() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)?;
    if conchy_config::PromptPreset::ALL.into_iter().any(|preset| {
        let stock = conchy_config::render_starship_toml(preset);
        stock == text || legacy_ansi_prompt(stock) == text
    }) {
        let next = ansi_prompt(&text);
        if next != text {
            write_atomic(&path, &next)?;
        }
    }
    Ok(())
}

// Ghostty in multi-instance mode registers only unique bus names. Target
// running GTK instances without starting a terminal or signalling other apps.
async fn reload_terminals() {
    use tokio::process::Command;
    let Ok(list) = Command::new("busctl")
        .args(["--user", "--no-pager", "--no-legend", "list"])
        .output()
        .await
    else {
        return;
    };
    for line in String::from_utf8_lossy(&list.stdout).lines() {
        let mut cols = line.split_whitespace();
        let Some(name) = cols.next() else { continue };
        if name.starts_with(':') && cols.nth(1) == Some("ghostty") {
            let _ = Command::new("busctl")
                .args([
                    "--user",
                    "--timeout=2",
                    "call",
                    name,
                    "/com/mitchellh/ghostty",
                    "org.gtk.Actions",
                    "Activate",
                    "sava{sv}",
                    "reload-config",
                    "0",
                    "0",
                ])
                .output()
                .await;
        }
    }
}

pub(crate) fn sync(theme: &Theme) {
    let Ok(dir) = config_dir() else { return };
    if let Err(err) = super::quill::sync(&dir, theme) {
        tracing::warn!("Failed to publish Quill theme: {err:#}");
    }
    if let Some(home) = dir.parent()
        && let Err(err) = super::firefox::sync(home, theme)
    {
        tracing::warn!("Failed to publish Firefox theme: {err:#}");
    }
    if let Some(home) = dir.parent()
        && let Err(err) = super::zed::sync(home, theme)
    {
        tracing::warn!("Failed to publish Zed theme: {err:#}");
    }
    if let Some(home) = dir.parent()
        && let Err(err) = migrate_prompt(home)
    {
        tracing::warn!("Failed to update Starship colors: {err:#}");
    }
    if let Some(home) = dir.parent() {
        let config = home.join("herdr/config.toml");
        if !config.is_symlink()
            && std::fs::read_to_string(&config).is_ok_and(|s| s.trim() == "onboarding = false")
            && let Err(err) = write_atomic(
                &config,
                "onboarding = false\n\n[theme]\nname = \"terminal\"\n",
            )
        {
            tracing::warn!("Failed to update Herdr colors: {err:#}");
        }
    }
    for (name, text) in fragments(theme) {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_ref() != Some(&text) {
            if let Err(err) = write_atomic(&path, &text) {
                tracing::warn!("Failed to publish {name}: {err:#}");
            } else if name == "ghostty-colors"
                && let Ok(rt) = tokio::runtime::Handle::try_current()
            {
                rt.spawn(reload_terminals());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_clock_has_no_opaque_caps() {
        for preset in conchy_config::PromptPreset::ALL {
            let text = conchy_config::render_starship_toml(preset);
            let prompt = ansi_prompt(text);
            assert_eq!(prompt, ansi_prompt(&legacy_ansi_prompt(text)));
            assert!(!prompt.contains("$time ](fg:white bg:black)"));
        }
    }

    #[test]
    fn one_accent_drives_frame_and_terminal() {
        let mut theme = Theme::default();
        theme.colors.accent = gpui::rgb(0x9abcde).into();
        let [(_, frame), (_, terminal)] = fragments(&theme);
        assert!(frame.contains("active-color \"#9abcde\""));
        assert!(terminal.contains("cursor-color = #9abcde\n"));
        assert!(terminal.contains("background-opacity = 0.46\n"));
        assert_eq!(terminal.matches("palette = ").count(), 16);
        assert!(terminal.contains("palette = 4=#9abcde\n"));
    }
}
