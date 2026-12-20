//! The window manager's config (`wm.kdl`), layered from factory defaults,
//! `/etc/conchy/wm.kdl`, and `~/.config/conchy/wm.kdl`. Settings edits write
//! only user changes to the user file so factory defaults stay intact.

use std::path::PathBuf;

use anyhow::{Context, anyhow};
use kdl::KdlDocument;

use crate::{fsutil, kdl_edit};

/// Factory defaults directory (`$CONCHY_DEFAULTS_DIR` or `/usr/share/conchy/defaults`).
pub fn defaults_dir() -> PathBuf {
    std::env::var_os("CONCHY_DEFAULTS_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || PathBuf::from("/usr/share/conchy/defaults"),
            PathBuf::from,
        )
}

/// System-wide configuration directory (`$CONCHY_SYSTEM_CONFIG_DIR` or `/etc/conchy`).
pub fn system_dir() -> PathBuf {
    std::env::var_os("CONCHY_SYSTEM_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/etc/conchy"), PathBuf::from)
}

fn explicit_path() -> Option<PathBuf> {
    std::env::var_os("CONCHY_CONFIG")
        .or_else(|| std::env::var_os("NIRI_CONFIG"))
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// Writable user config path (`$CONCHY_CONFIG`, `$NIRI_CONFIG`, or `~/.config/conchy/wm.kdl`).
pub fn path() -> anyhow::Result<PathBuf> {
    if let Some(explicit) = explicit_path() {
        return Ok(explicit);
    }
    Ok(fsutil::config_home()?.join("conchy/wm.kdl"))
}

fn layer_paths() -> anyhow::Result<Vec<PathBuf>> {
    if let Some(explicit) = explicit_path() {
        return Ok(vec![explicit]);
    }
    Ok(vec![
        defaults_dir().join("wm.kdl"),
        system_dir().join("wm.kdl"),
        fsutil::config_home()?.join("conchy/wm.kdl"),
    ])
}

/// Merge KDL nodes from `overlay` onto `base`, preserving user/override nodes.
fn merge_kdl_documents(base: &mut KdlDocument, overlay: &KdlDocument) {
    for o_node in overlay.nodes() {
        let name = o_node.name().value();
        let o_arg0 = o_node
            .entries()
            .iter()
            .find(|e| e.name().is_none())
            .map(|e| e.value().to_string());

        let pos = base.nodes().iter().position(|b_node| {
            if b_node.name().value() != name {
                return false;
            }
            if name == "output" {
                let b_arg0 = b_node
                    .entries()
                    .iter()
                    .find(|e| e.name().is_none())
                    .map(|e| e.value().to_string());
                return b_arg0 == o_arg0;
            }
            true
        });

        if let Some(pos) = pos {
            let b_node = &mut base.nodes_mut()[pos];
            // Conchy WM replaces device blocks and XKB as units. An absent
            // flag in a replacement (e.g. natural-scroll) means disabled.
            let merge_children = !matches!(name, "touchpad" | "mouse" | "xkb")
                && b_node.children().is_some()
                && o_node.children().is_some()
                && ((b_node.entries().is_empty() && o_node.entries().is_empty())
                    || (name == "output" && o_arg0.is_some()));
            if merge_children
                && let (Some(b_children), Some(o_children)) =
                    (b_node.children_mut(), o_node.children())
            {
                merge_kdl_documents(b_children, o_children);
                continue;
            }
            *b_node = o_node.clone();
        } else {
            base.nodes_mut().push(o_node.clone());
        }
    }
}

/// Effective layered document (`defaults` -> `/etc/conchy` -> user) alongside the writable path.
pub fn load() -> anyhow::Result<(PathBuf, KdlDocument)> {
    let writable = path()?;
    let mut merged = KdlDocument::new();
    for layer_path in layer_paths()? {
        if let Some(text) = fsutil::read_optional(&layer_path)? {
            let doc = kdl_edit::parse(&text)
                .with_context(|| format!("{} does not parse", layer_path.display()))?;
            merge_kdl_documents(&mut merged, &doc);
        }
    }
    Ok((writable, merged))
}

/// Edit the user config with `edit` and write it back, creating `~/.config/conchy/wm.kdl`
/// with only the modified nodes when it does not exist yet.
pub fn update(edit: impl FnOnce(&mut KdlDocument) -> anyhow::Result<()>) -> anyhow::Result<()> {
    let path = path()?;
    // A system-wide file is not the user's to change from here.
    if path.starts_with("/etc") {
        return Err(anyhow!(
            "{} is system-wide; copy it to ~/.config/conchy/wm.kdl to change settings",
            path.display()
        ));
    }
    let text = fsutil::read_optional(&path)?.unwrap_or_default();
    let mut doc =
        kdl_edit::parse(&text).with_context(|| format!("{} does not parse", path.display()))?;
    edit(&mut doc)?;
    fsutil::write_through(&path, &doc.to_string())
}

/// Copy a sub-block from `effective` into `doc` at `node_path` when missing in `doc`.
///
/// Needed for `wm.kdl` blocks that `conchy-wm` replaces whole on merge (such as
/// `input.touchpad`, `input.mouse`, or `input.keyboard.xkb`).
pub fn seed_node_if_missing(
    doc: &mut KdlDocument,
    effective: &KdlDocument,
    node_path: &[&str],
) -> anyhow::Result<()> {
    if kdl_edit::node(doc, node_path).is_some() {
        return Ok(());
    }
    let Some(eff_node) = kdl_edit::node(effective, node_path) else {
        return Ok(());
    };
    let Some((last, parents)) = node_path.split_last() else {
        return Ok(());
    };
    let depth = parents.len();
    let block = kdl_edit::ensure_block(doc, 0, parents)?;
    if block.nodes().iter().any(|n| n.name().value() == *last) {
        return Ok(());
    }
    let mut cloned = eff_node.clone();
    if cloned.leading().is_none() {
        let indent = "    ".repeat(depth);
        cloned.set_leading(format!("\n{indent}"));
    }
    block.nodes_mut().push(cloned);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_overrides_can_disable_factory_flags_independently() {
        let mut base = kdl_edit::parse(
            r#"input {
            touchpad { tap; natural-scroll; }
            mouse { natural-scroll; }
            keyboard { xkb { layout "us"; options "grp:win_space_toggle"; }; }
        }"#,
        )
        .unwrap();
        let user = kdl_edit::parse(
            r#"input {
            touchpad { tap; }
            keyboard { xkb { layout "de"; }; }
        }"#,
        )
        .unwrap();
        merge_kdl_documents(&mut base, &user);
        assert!(kdl_edit::has(&base, &["input", "touchpad", "tap"]));
        assert!(!kdl_edit::has(
            &base,
            &["input", "touchpad", "natural-scroll"]
        ));
        assert!(kdl_edit::has(&base, &["input", "mouse", "natural-scroll"]));
        assert!(!kdl_edit::has(
            &base,
            &["input", "keyboard", "xkb", "options"]
        ));
    }
}
