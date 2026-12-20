//! A user-selectable Zed theme. Never change the editor's settings.json.
use std::path::Path;

use serde_json::json;
use ui::{Appearance, Theme};

use super::desktop::hex;
use crate::config::write_atomic;

pub(super) fn sync(config_home: &Path, theme: &Theme) -> anyhow::Result<()> {
    let path = config_home.join("zed/themes/conchy-wallpaper.json");
    let text = render(theme);
    if std::fs::read_to_string(&path).ok().as_ref() != Some(&text) {
        write_atomic(&path, &text)?;
    }
    Ok(())
}

fn render(theme: &Theme) -> String {
    let c = &theme.colors;
    let bg = format!("{}9f", hex(c.background));
    let panel = format!("{}bf", hex(c.surface_background));
    let raised = hex(c.elevated_surface_background);
    let fg = hex(c.text);
    let muted = hex(c.text_muted);
    let border = hex(c.border);
    let accent = hex(c.accent);
    let selected = format!("{accent}30");
    let hover = format!("{accent}18");
    let guide = format!("{fg}22");
    let error = hex(c.status.error);
    let warning = hex(c.status.warning);
    // Material palettes can put a dark container color in base0b.
    let mut green = c.status.success;
    if (green.l - c.background.l).abs() < 0.45 {
        green.l = c.text_muted.l;
    }
    let success = hex(green);
    let appearance = match theme.appearance {
        Appearance::Dark => "dark",
        Appearance::Light => "light",
    };

    let mut style = serde_json::Map::new();
    style.insert("background.appearance".into(), json!("blurred"));
    for (key, value) in [
        ("background", &bg),
        ("surface.background", &panel),
        ("elevated_surface.background", &raised),
        ("title_bar.background", &panel),
        ("title_bar.inactive_background", &panel),
        ("tab_bar.background", &panel),
        ("tab.active_background", &bg),
        ("tab.inactive_background", &panel),
        ("toolbar.background", &bg),
        ("status_bar.background", &panel),
        ("panel.background", &panel),
        ("border", &border),
        ("border.variant", &border),
        ("border.focused", &accent),
        ("border.selected", &accent),
        ("pane.focused_border", &accent),
        ("panel.focused_border", &accent),
        ("pane_group.border", &border),
        ("element.background", &raised),
        ("element.hover", &hover),
        ("element.active", &selected),
        ("element.selected", &selected),
        ("ghost_element.hover", &hover),
        ("ghost_element.active", &selected),
        ("ghost_element.selected", &selected),
        ("text", &fg),
        ("text.muted", &muted),
        ("text.placeholder", &muted),
        ("text.accent", &accent),
        ("icon", &fg),
        ("icon.muted", &muted),
        ("icon.accent", &accent),
        ("link_text.hover", &accent),
        ("error", &error),
        ("warning", &warning),
        ("success", &success),
        ("info", &accent),
        ("created", &success),
        ("modified", &warning),
        ("deleted", &error),
        ("editor.background", &bg),
        ("editor.foreground", &fg),
        ("editor.gutter.background", &bg),
        ("editor.line_number", &muted),
        ("editor.active_line_number", &accent),
        ("editor.active_line.background", &hover),
        ("editor.highlighted_line.background", &selected),
        ("editor.indent_guide", &guide),
        ("editor.indent_guide_active", &muted),
        ("editor.wrap_guide", &guide),
        ("editor.invisible", &guide),
        ("editor.document_highlight.read_background", &hover),
        ("editor.document_highlight.write_background", &selected),
        ("terminal.background", &bg),
        ("terminal.foreground", &fg),
        ("terminal.ansi.blue", &accent),
        ("terminal.ansi.bright_blue", &accent),
        ("terminal.ansi.red", &error),
        ("terminal.ansi.green", &success),
        ("terminal.ansi.yellow", &warning),
    ] {
        style.insert(key.into(), json!(value));
    }
    style.insert(
        "search.match_background".into(),
        json!(format!("{accent}50")),
    );
    style.insert(
        "players".into(),
        json!([{"cursor":accent, "background":accent, "selection":selected}]),
    );
    style.insert("accents".into(), json!([accent]));
    style.insert(
        "syntax".into(),
        json!({
            "comment": {"color":muted,"font_style":"italic"},
            "comment.doc": {"color":muted}, "punctuation": {"color":muted},
            "keyword": {"color":accent,"font_weight":600}, "operator":{"color":accent},
            "function": {"color":fg,"font_weight":600}, "variable":{"color":fg},
            "property":{"color":fg}, "type":{"color":accent}, "tag":{"color":accent},
            "constant":{"color":accent}, "number":{"color":warning},
            "string":{"color":success}, "boolean":{"color":accent}
        }),
    );
    json!({
        "$schema":"https://zed.dev/schema/themes/v0.2.0.json",
        "name":"Conchy", "author":"Conchy OS",
        "themes":[{"name":"Conchy Wallpaper", "appearance":appearance, "style":style}]
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wallpaper_updates_editor_without_reselecting_the_theme() {
        let mut theme = Theme::default();
        for accent in [0x9abcde, 0xffb2ba] {
            theme.colors.accent = gpui::rgb(accent).into();
            let family: serde_json::Value = serde_json::from_str(&render(&theme)).unwrap();
            let editor = &family["themes"][0];
            assert_eq!(editor["name"], "Conchy Wallpaper");
            let style = &editor["style"];
            assert_eq!(style["players"][0]["cursor"], format!("#{accent:06x}"));
            assert_eq!(style["background.appearance"], "blurred");
            assert_eq!(
                style["panel.background"],
                format!("{}bf", hex(theme.colors.surface_background))
            );
            assert_eq!(
                style["editor.background"],
                format!("{}9f", hex(theme.colors.background))
            );
            assert_eq!(style["terminal.ansi.blue"], style["text.accent"]);
        }
    }
}
