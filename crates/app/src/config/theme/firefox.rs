//! Firefox reads profile styles at startup. Keep styles scoped to browser chrome,
//! built-in new tabs and the installed Tabliss extension's per-profile origin.
use super::desktop::hex;
use crate::config::write_atomic;
use std::path::{Path, PathBuf};
use ui::Theme;

fn default_profile(root: &Path) -> Option<PathBuf> {
    let ini = std::fs::read_to_string(root.join("profiles.ini")).ok()?;
    let name = ini
        .lines()
        .filter_map(|line| line.strip_prefix("Default="))
        .find(|name| {
            !name.starts_with('.')
                && !name.contains('/')
                && root.join(name).join("prefs.js").is_file()
        })?;
    let profile = root.join(name);
    (!profile.is_symlink()).then_some(profile)
}

fn tabliss_id(prefs: &str) -> Option<String> {
    let value = prefs.lines().find_map(|line| {
        line.strip_prefix("user_pref(\"extensions.webextensions.uuids\", ")?
            .strip_suffix(");")
    })?;
    let json: String = serde_json::from_str(value).ok()?;
    let map: serde_json::Value = serde_json::from_str(&json).ok()?;
    let id = map.get("extension@tabliss.io")?.as_str()?;
    (id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .then(|| id.to_owned())
}

fn publish(path: &Path, text: &str) -> anyhow::Result<()> {
    if !path.is_symlink() && std::fs::read_to_string(path).ok().as_deref() != Some(text) {
        write_atomic(path, text)?;
    }
    Ok(())
}

pub(super) fn sync(home: &Path, theme: &Theme) -> anyhow::Result<()> {
    let roots = [
        home.join("mozilla/firefox"),
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".mozilla/firefox"),
    ];
    let Some(profile) = roots.iter().find_map(|root| default_profile(root)) else {
        return Ok(());
    };
    let dir = profile.join("chrome");
    if dir.is_symlink() {
        return Ok(());
    }
    let pref = profile.join("user.js");
    if pref.is_symlink() {
        return Ok(());
    }
    let current = if pref.exists() {
        std::fs::read_to_string(&pref)?
    } else {
        String::new()
    };
    let key = "toolkit.legacyUserProfileCustomizations.stylesheets";
    if current
        .lines()
        .any(|l| l.contains(key) && l.contains("false"))
    {
        return Ok(());
    }
    let colors = &theme.colors;
    let render = |text: &str| {
        text.replace("@bg", &hex(colors.background))
            .replace("@panel", &hex(colors.surface_background))
            .replace("@fg", &hex(colors.text))
            .replace("@accent", &hex(colors.accent))
            .replace("@border", &hex(colors.border))
    };
    let prefs = std::fs::read_to_string(profile.join("prefs.js"))?;
    let mut content = include_str!("newtab.css").to_owned();
    if let Some(id) = tabliss_id(&prefs) {
        content.push_str(&include_str!("tabliss.css").replace("@uuid", &id));
    }
    let art = if Path::new("/usr/share/backgrounds/conchy/Vigil.png").is_file() {
        "url(\"file:///usr/share/backgrounds/conchy/Vigil.png\")"
    } else {
        "none"
    };
    for (name, text) in [
        ("userChrome.css", render(include_str!("browser.css"))),
        ("userContent.css", render(&content).replace("@art", art)),
    ] {
        let path = dir.join(name);
        let file = format!("conchy-{name}");
        let import = format!("@import url(\"{file}\");");
        let prev = if path.exists() {
            std::fs::read_to_string(&path)?
        } else {
            String::new()
        };
        if !prev.is_empty() && !prev.contains(&import) {
            continue;
        }
        publish(&dir.join(&file), &text)?;
        if prev.is_empty() {
            publish(&path, &format!("{import}\n"))?;
        }
    }
    if !current.contains(key) {
        publish(&pref, &format!("{current}\nuser_pref(\"{key}\", true);\n"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_tabliss_is_targeted() {
        let id = "e873d2bd-d9c8-4b79-8f59-ead58ce95320";
        let map = serde_json::json!({"extension@tabliss.io":id,"other":"unknown"});
        let prefs = format!(
            "user_pref(\"extensions.webextensions.uuids\", {:?});",
            map.to_string()
        );
        assert_eq!(tabliss_id(&prefs).as_deref(), Some(id));
        assert_eq!(tabliss_id(""), None);
    }
}
