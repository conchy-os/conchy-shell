use std::path::PathBuf;

use ui::{StoredTheme, Theme};

use crate::config::persistence::{config_dir, load_layered_kdl, write_kdl};

pub fn theme_path() -> anyhow::Result<PathBuf> {
    Ok(config_dir()?.join("theme.kdl"))
}

/// Read `theme.kdl` layered on top of factory and system defaults.
/// A malformed file returns an error rather than overwriting it on disk.
pub fn load_theme() -> anyhow::Result<Theme> {
    Ok(
        load_layered_kdl::<StoredTheme>("theme.kdl", &theme_path()?)?
            .map_or_else(Theme::default, StoredTheme::into_theme),
    )
}

pub fn save_theme(theme: &Theme) -> anyhow::Result<()> {
    write_kdl(&theme_path()?, &StoredTheme::from_theme(theme))?;
    super::desktop::sync(theme);
    Ok(())
}
