//! Game Mode toggle and automatic fullscreen game detection (`6.3.1`).
//!
//! Coordinates compositor game mode (tearing, VRR, disabling blur/animations),
//! Do Not Disturb, `performance` power profile, and `gamemode`, restoring prior
//! settings when the game exits or the user toggles Game Mode off.

use serde::{Deserialize, Serialize};

use crate::upower::PowerProfile;

/// Snapshot of settings saved before Game Mode was activated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPreGameState {
    pub power_profile: Option<String>,
    pub dnd_enabled: bool,
}

/// Reactive state of Game Mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameModeState {
    pub active: bool,
    pub auto_enabled: bool,
    pub manual_override: bool,
    pub active_game_app_id: Option<String>,
    pub saved: Option<SavedPreGameState>,
}

impl Default for GameModeState {
    fn default() -> Self {
        Self {
            active: false,
            auto_enabled: true,
            manual_override: false,
            active_game_app_id: None,
            saved: None,
        }
    }
}

/// Side-effect plan emitted whenever Game Mode transitions on or off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameModeTransition {
    pub enabled: bool,
    pub target_power_profile: Option<PowerProfile>,
    pub target_dnd: bool,
    pub compositor_game_mode: bool,
}

/// Returns `true` if `app_id` belongs to a known game launcher/wrapper (`steam_app_*` or `gamescope`).
pub fn is_game_app_id(app_id: &str) -> bool {
    let lower = app_id.trim().to_ascii_lowercase();
    lower.starts_with("steam_app_") || lower == "gamescope" || lower.starts_with("gamescope.")
}

impl GameModeState {
    /// Toggles Game Mode manually, saving or restoring prior system state.
    pub fn set_manual(
        &mut self,
        enable: bool,
        current_profile: PowerProfile,
        current_dnd: bool,
    ) -> Option<GameModeTransition> {
        self.manual_override = enable;
        if enable {
            if self.active {
                return None;
            }
            self.activate(None, current_profile, current_dnd)
        } else {
            self.active_game_app_id = None;
            if !self.active {
                return None;
            }
            self.deactivate()
        }
    }

    /// Evaluates open fullscreen windows for automatic Game Mode activation/deactivation.
    ///
    /// `fullscreen_app_ids` should list the `app_id` of every currently fullscreen window.
    pub fn sync_fullscreen_windows(
        &mut self,
        fullscreen_app_ids: &[&str],
        current_profile: PowerProfile,
        current_dnd: bool,
    ) -> Option<GameModeTransition> {
        if !self.auto_enabled || self.manual_override {
            return None;
        }
        let detected = fullscreen_app_ids
            .iter()
            .copied()
            .find(|id| is_game_app_id(id));
        match detected {
            Some(app_id) => {
                self.active_game_app_id = Some(app_id.to_string());
                if !self.active {
                    self.activate(Some(app_id.to_string()), current_profile, current_dnd)
                } else {
                    None
                }
            }
            None => {
                self.active_game_app_id = None;
                if self.active { self.deactivate() } else { None }
            }
        }
    }

    fn activate(
        &mut self,
        app_id: Option<String>,
        current_profile: PowerProfile,
        current_dnd: bool,
    ) -> Option<GameModeTransition> {
        self.active = true;
        self.active_game_app_id = app_id;
        self.saved = Some(SavedPreGameState {
            power_profile: Some(profile_to_str(current_profile).into()),
            dnd_enabled: current_dnd,
        });
        Some(GameModeTransition {
            enabled: true,
            target_power_profile: Some(PowerProfile::Performance),
            target_dnd: true,
            compositor_game_mode: true,
        })
    }

    fn deactivate(&mut self) -> Option<GameModeTransition> {
        self.active = false;
        let saved = self.saved.take().unwrap_or_default();
        let restored_profile = saved.power_profile.as_deref().and_then(str_to_profile);
        Some(GameModeTransition {
            enabled: false,
            target_power_profile: restored_profile,
            target_dnd: saved.dnd_enabled,
            compositor_game_mode: false,
        })
    }
}

fn profile_to_str(p: PowerProfile) -> &'static str {
    match p {
        PowerProfile::Performance => "performance",
        PowerProfile::Balanced | PowerProfile::Unknown => "balanced",
        PowerProfile::PowerSaver => "power-saver",
    }
}

fn str_to_profile(s: &str) -> Option<PowerProfile> {
    match s {
        "performance" => Some(PowerProfile::Performance),
        "balanced" => Some(PowerProfile::Balanced),
        "power-saver" => Some(PowerProfile::PowerSaver),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_steam_and_gamescope_app_ids() {
        assert!(is_game_app_id("steam_app_1091500"));
        assert!(is_game_app_id("gamescope"));
        assert!(!is_game_app_id("org.mozilla.firefox"));
    }

    #[test]
    fn auto_activates_on_fullscreen_game_and_restores_previous_state_on_exit() {
        let mut gm = GameModeState::default();

        // Non-game fullscreen window does not trigger Game Mode.
        assert!(
            gm.sync_fullscreen_windows(&["firefox"], PowerProfile::Balanced, false)
                .is_none()
        );
        assert!(!gm.active);

        // Fullscreen Steam game activates Game Mode and saves Balanced + DND=false.
        let on = gm
            .sync_fullscreen_windows(&["steam_app_1245620"], PowerProfile::Balanced, false)
            .expect("should activate game mode");
        assert!(on.enabled);
        assert!(on.compositor_game_mode);
        assert!(on.target_dnd);
        assert_eq!(on.target_power_profile, Some(PowerProfile::Performance));
        assert!(gm.active);

        // Exiting the game restores Balanced + DND=false.
        let off = gm
            .sync_fullscreen_windows(&[], PowerProfile::Performance, true)
            .expect("should deactivate game mode");
        assert!(!off.enabled);
        assert!(!off.compositor_game_mode);
        assert!(!off.target_dnd);
        assert_eq!(off.target_power_profile, Some(PowerProfile::Balanced));
        assert!(!gm.active);
    }
}
