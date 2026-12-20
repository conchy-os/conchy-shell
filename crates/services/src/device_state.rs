//! Per-user preferences for devices whose drivers reset them at boot.
use crate::fsutil;
use std::path::PathBuf;

fn path(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(fsutil::home().ok()?.join(".local/state")))?;
    Some(dir.join("conchy").join(name))
}

pub fn load(name: &str, device: &str) -> Option<u32> {
    parse(&std::fs::read_to_string(path(name)?).ok()?, device)
}

fn parse(text: &str, device: &str) -> Option<u32> {
    let (key, value) = text.trim().rsplit_once(' ')?;
    if key != device {
        return None;
    }
    value.parse().ok()
}

pub fn save(name: &str, device: &str, value: u32) {
    if let Some(path) = path(name)
        && let Err(err) = fsutil::write_through(&path, &format!("{device} {value}\n"))
    {
        tracing::warn!("Cannot save {name}: {err:#}");
    }
}

#[test]
fn matches_device_and_range() {
    assert_eq!(parse("panel 704 138\n", "panel 704"), Some(138));
    assert_eq!(parse("panel 704 138", "panel 255"), None);
    assert_eq!(parse("panel 704 138", "other 704"), None);
    assert_eq!(parse("adapter 0", "adapter"), Some(0));
    assert_eq!(parse("adapter -1", "adapter"), None);
}
