use gpui::{App, KeyBinding, actions};

// Shared keyboard actions used across views.
actions!(
    keybinds,
    [
        Cancel,
        Confirm,
        // Runs a launcher item's second action
        SecondaryConfirm,
        // Opens the launcher actions panel
        ToggleActions,
        // Launcher list navigation
        CursorUp,
        CursorDown,
        PageUp,
        PageDown,
        // Editing
        Backspace,
        DeleteWordBack,
        Paste,
        // Cursor movement / selection
        CursorLeft,
        CursorRight,
        WordLeft,
        WordRight,
        SelectAll,
        SelectWordLeft,
        SelectWordRight,
        SelectLeft,
        SelectRight,
    ]
);

// GPUI binding identifier, independent of the localized launcher title.
pub(crate) const LAUNCHER_KEY_CONTEXT: &str = "Launcher";
const LAUNCHER_CONTEXT: &str = "Launcher && !WifiPassword";

pub fn register(cx: &mut App) {
    // A nested WiFi password field owns its keys while focused.
    let launcher = Some(LAUNCHER_CONTEXT);
    // Launcher bindings (arrows + safe vim-ish defaults).
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, launcher),
        KeyBinding::new("enter", Confirm, launcher),
        KeyBinding::new("shift-enter", SecondaryConfirm, launcher),
        KeyBinding::new("tab", ToggleActions, launcher),
        KeyBinding::new("up", CursorUp, launcher),
        KeyBinding::new("down", CursorDown, launcher),
        KeyBinding::new("pageup", PageUp, launcher),
        KeyBinding::new("pagedown", PageDown, launcher),
        KeyBinding::new("ctrl-k", CursorUp, launcher),
        KeyBinding::new("ctrl-p", CursorUp, launcher),
        KeyBinding::new("ctrl-j", CursorDown, launcher),
        KeyBinding::new("ctrl-n", CursorDown, launcher),
        KeyBinding::new("ctrl-u", PageUp, launcher),
        KeyBinding::new("ctrl-d", PageDown, launcher),
        KeyBinding::new("backspace", Backspace, launcher),
        KeyBinding::new("ctrl-backspace", DeleteWordBack, launcher),
        KeyBinding::new("ctrl-v", Paste, launcher),
        KeyBinding::new("left", CursorLeft, launcher),
        KeyBinding::new("right", CursorRight, launcher),
        KeyBinding::new("ctrl-left", WordLeft, launcher),
        KeyBinding::new("ctrl-right", WordRight, launcher),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, launcher),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, launcher),
        KeyBinding::new("ctrl-b", WordLeft, launcher),
        KeyBinding::new("ctrl-w", WordRight, launcher),
        KeyBinding::new("ctrl-a", SelectAll, launcher),
        KeyBinding::new("shift-left", SelectLeft, launcher),
        KeyBinding::new("shift-right", SelectRight, launcher),
        KeyBinding::new("ctrl-f", CursorRight, launcher),
        KeyBinding::new("ctrl-h", CursorLeft, launcher),
        KeyBinding::new("ctrl-l", CursorRight, launcher),
    ]);

    cx.bind_keys([KeyBinding::new("escape", Cancel, Some("DockContextMenu"))]);

    // Control Center WiFi password prompt.
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, Some("WifiPassword")),
        KeyBinding::new("enter", Confirm, Some("WifiPassword")),
        KeyBinding::new("backspace", Backspace, Some("WifiPassword")),
        KeyBinding::new("ctrl-backspace", DeleteWordBack, Some("WifiPassword")),
        KeyBinding::new("ctrl-v", Paste, Some("WifiPassword")),
        KeyBinding::new("left", CursorLeft, Some("WifiPassword")),
        KeyBinding::new("right", CursorRight, Some("WifiPassword")),
        KeyBinding::new("ctrl-left", WordLeft, Some("WifiPassword")),
        KeyBinding::new("ctrl-right", WordRight, Some("WifiPassword")),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, Some("WifiPassword")),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, Some("WifiPassword")),
        KeyBinding::new("ctrl-b", WordLeft, Some("WifiPassword")),
        KeyBinding::new("ctrl-w", WordRight, Some("WifiPassword")),
        KeyBinding::new("ctrl-a", SelectAll, Some("WifiPassword")),
        KeyBinding::new("shift-left", SelectLeft, Some("WifiPassword")),
        KeyBinding::new("shift-right", SelectRight, Some("WifiPassword")),
        KeyBinding::new("ctrl-f", CursorRight, Some("WifiPassword")),
        KeyBinding::new("ctrl-h", CursorLeft, Some("WifiPassword")),
        KeyBinding::new("ctrl-l", CursorRight, Some("WifiPassword")),
    ]);

    // Polkit authentication dialog.
    let ctx = Some(crate::polkit_agent::KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, ctx),
        KeyBinding::new("enter", Confirm, ctx),
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("ctrl-backspace", DeleteWordBack, ctx),
        KeyBinding::new("left", CursorLeft, ctx),
        KeyBinding::new("right", CursorRight, ctx),
        KeyBinding::new("ctrl-left", WordLeft, ctx),
        KeyBinding::new("ctrl-right", WordRight, ctx),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, ctx),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, ctx),
        KeyBinding::new("ctrl-a", SelectAll, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyBindingContextPredicate, KeyContext};

    #[test]
    fn launcher_keys_are_disabled_when_wifi_password_is_focused() {
        let launcher = KeyContext::parse(LAUNCHER_KEY_CONTEXT).unwrap();
        let password = KeyContext::parse("WifiPassword").unwrap();
        let predicate = KeyBindingContextPredicate::parse(LAUNCHER_CONTEXT).unwrap();
        assert!(
            predicate
                .depth_of(std::slice::from_ref(&launcher))
                .is_some()
        );
        assert!(predicate.depth_of(&[launcher, password]).is_none());
    }
}
