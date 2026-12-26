//! Synchronizes the user's selected theme and wallpaper to `conchy-lock`
//! (`~/.config/conchy/lock.kdl`) and `conchy-greet`'s shared per-user cache
//! (`/var/lib/conchy-greet/users/<USER>/`).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const DEFAULT_WALLPAPER: &str = "/usr/share/backgrounds/conchy/Vigil.png";
const GREETER_USERS_DIR: &str = "/var/lib/conchy-greet/users";

/// Spawns a background task to mirror theme & wallpaper settings for the lock
/// and login screens. Errors are logged as warnings and never fail UI actions.
pub fn sync_lock_and_greeter(sync_enabled: bool, custom_wallpaper: &str) {
    let custom_wallpaper = custom_wallpaper.to_owned();
    std::thread::spawn(move || {
        sync_lock_and_greeter_now(sync_enabled, &custom_wallpaper);
    });
}

/// Synchronizes lock screen and greeter files on the current thread.
fn sync_lock_and_greeter_now(sync_enabled: bool, custom_wallpaper: &str) {
    // Palette and wallpaper updates can arrive together. Serialize the cache
    // writes and resolve the latest selection after acquiring the lock.
    static SYNC: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SYNC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let wallpaper = resolve_effective_wallpaper(sync_enabled, custom_wallpaper);
    let user_config_dir = crate::config::config_dir().ok();
    let user_lock_path = user_config_dir.as_ref().map(|d| d.join("lock.kdl"));
    let (blur, dim) = user_lock_path
        .as_deref()
        .map(read_lock_blur_dim)
        .unwrap_or((None, None));

    // Update ~/.config/conchy/lock.kdl (preserving blur/dim).
    if let Some(lock_path) = &user_lock_path {
        let content = format_lock_kdl(wallpaper.as_deref(), blur, dim);
        if let Err(err) = crate::config::write_atomic(lock_path, &content) {
            tracing::warn!("Could not update {}: {err}", lock_path.display());
        }
    }

    // Update /var/lib/conchy-greet/users/<USER>/ when present and writable.
    let users_root = Path::new(GREETER_USERS_DIR);
    if !users_root.is_dir() {
        return;
    }
    let Some(username) = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok()
        .filter(|u| !u.is_empty() && !u.contains('/') && u != "." && u != "..")
    else {
        return;
    };
    let user_dir = users_root.join(&username);
    if let Err(err) = fs::create_dir_all(&user_dir) {
        tracing::debug!("Skipping greeter sync for {}: {err}", user_dir.display());
        return;
    }
    let _ = fs::set_permissions(&user_dir, fs::Permissions::from_mode(0o755));

    // Sync wallpaper copy for `_greeter`.
    let mut cached_wp_path: Option<PathBuf> = None;
    if let Some(src_wp) = &wallpaper {
        let ext = src_wp
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or("png");
        let target = user_dir.join(format!("wallpaper.{ext}"));
        if copy_atomic_readable(src_wp, &target).is_ok() {
            remove_stale_wallpapers(&user_dir, &target);
            cached_wp_path = Some(target);
        }
    }

    let greeter_lock = user_dir.join("lock.kdl");
    let greeter_lock_content = format_lock_kdl(cached_wp_path.as_deref(), blur, dim);
    if let Err(err) = write_atomic_readable(&greeter_lock, greeter_lock_content.as_bytes()) {
        tracing::warn!(
            "Could not update greeter lock config {}: {err}",
            greeter_lock.display()
        );
    }

    // Sync or remove theme.kdl for `_greeter`.
    let greeter_theme = user_dir.join("theme.kdl");
    if sync_enabled {
        if let Some(src_theme) = user_config_dir.as_ref().map(|d| d.join("theme.kdl"))
            && src_theme.is_file()
            && let Err(err) = copy_atomic_readable(&src_theme, &greeter_theme)
        {
            tracing::warn!("Could not copy theme to {}: {err}", greeter_theme.display());
        }
    } else if greeter_theme.exists() {
        let _ = fs::remove_file(&greeter_theme);
    }
}

fn resolve_effective_wallpaper(sync_enabled: bool, custom_wallpaper: &str) -> Option<PathBuf> {
    if sync_enabled {
        if let Some(path) = load_state_wallpaper() {
            return Some(path);
        }
    } else if !custom_wallpaper.trim().is_empty() {
        let expanded = expand_tilde(custom_wallpaper.trim());
        if expanded.is_file() {
            return Some(expanded);
        }
        tracing::warn!(
            "Custom lock/login wallpaper not found: {}; falling back to default",
            expanded.display()
        );
    }
    let fallback = PathBuf::from(DEFAULT_WALLPAPER);
    fallback.is_file().then_some(fallback)
}

fn load_state_wallpaper() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    let dir = base.join("conchy");
    let text = fs::read_to_string(dir.join("wallpaper")).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = expand_tilde(trimmed);
    if !path.is_file() {
        return None;
    }
    match lock_image(path, &dir) {
        Ok(image) => Some(image),
        Err(err) => {
            tracing::warn!("Could not prepare the lock wallpaper: {err}");
            None
        }
    }
}

/// The lock and greeter decoders support PNG, JPEG and WebP. Extract only
/// the first GIF frame and keep the original file for the desktop and theme.
fn lock_image(path: PathBuf, dir: &Path) -> anyhow::Result<PathBuf> {
    let ext = path.extension().unwrap_or_default();
    if !ext.eq_ignore_ascii_case("gif") && !ext.eq_ignore_ascii_case("bmp") {
        return Ok(path);
    }
    let mut reader = image::ImageReader::open(&path)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let frame = reader.decode()?;
    let preview = if frame.width().max(frame.height()) > 2560 {
        frame.thumbnail(2560, 2560)
    } else {
        frame
    };
    let tmp = dir.join("lock-background.tmp");
    let target = dir.join("lock-background.png");
    preview.save_with_format(&tmp, image::ImageFormat::Png)?;
    fs::rename(tmp, &target)?;
    Ok(target)
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

fn read_lock_blur_dim(path: &Path) -> (Option<f64>, Option<f64>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return (None, None);
    };
    let mut blur = None;
    let mut dim = None;
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(val) = parts.next() else {
            continue;
        };
        match key {
            "blur" => blur = val.parse::<f64>().ok(),
            "dim" => dim = val.parse::<f64>().ok(),
            _ => {}
        }
    }
    (blur, dim)
}

fn format_lock_kdl(wallpaper: Option<&Path>, blur: Option<f64>, dim: Option<f64>) -> String {
    let mut out = String::new();
    if let Some(wp) = wallpaper {
        let escaped = wp
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        out.push_str(&format!("wallpaper \"{escaped}\"\n"));
    }
    if let Some(b) = blur {
        out.push_str(&format!("blur {b}\n"));
    }
    if let Some(d) = dim {
        out.push_str(&format!("dim {d}\n"));
    }
    out
}

fn write_atomic_readable(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dest.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644))?;
    fs::rename(&tmp, dest)?;
    Ok(())
}

fn copy_atomic_readable(src: &Path, dest: &Path) -> std::io::Result<()> {
    let tmp = dest.with_extension("tmp");
    fs::copy(src, &tmp)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644))?;
    fs::rename(&tmp, dest)?;
    Ok(())
}

fn remove_stale_wallpapers(dir: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.starts_with("wallpaper.")
        {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};

    #[test]
    fn gif_lock_preview_uses_only_the_first_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("two.GIF");
        let first = RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255]));
        let second = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 255, 255]));
        {
            let mut gif = GifEncoder::new(fs::File::create(&path).unwrap());
            gif.encode_frame(Frame::new(first.clone())).unwrap();
            gif.encode_frame(Frame::new(second)).unwrap();
        }
        let preview = lock_image(path.clone(), dir.path()).unwrap();
        assert_eq!(image::open(&preview).unwrap().to_rgba8(), first);
        assert_eq!(lock_image(preview.clone(), dir.path()).unwrap(), preview);
        assert_eq!(
            image::ImageFormat::from_path(&path).unwrap(),
            image::ImageFormat::Gif
        );
    }

    #[test]
    fn bmp_lock_preview_is_static_png() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.bmp");
        RgbaImage::new(16, 8).save(&path).unwrap();
        let preview = lock_image(path, dir.path()).unwrap();
        assert_eq!(image::image_dimensions(&preview).unwrap(), (16, 8));
        assert_eq!(
            image::guess_format(&fs::read(preview).unwrap()).unwrap(),
            image::ImageFormat::Png
        );
    }
}
