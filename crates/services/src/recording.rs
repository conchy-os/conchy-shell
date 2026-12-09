//! Active screen recording detection and stop control for `conchy-rec` (`5.2.1`).

use std::fs;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

/// Metadata written by `conchy-rec` to `$XDG_RUNTIME_DIR/conchy-rec.json` while recording.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingInfo {
    pub pid: u32,
    pub output: String,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub geometry: Option<String>,
}

/// Reads `$XDG_RUNTIME_DIR/conchy-rec.json` and returns the active recording if the file exists.
pub fn read_recording_state(runtime_dir: &Path) -> Option<RecordingInfo> {
    let path = runtime_dir.join("conchy-rec.json");
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Requests `conchy-rec --stop` to finalize and stop an active recording cleanly.
pub fn stop_recording() -> Result<(), String> {
    let status = Command::new("conchy-rec")
        .arg("--stop")
        .status()
        .map_err(|e| format!("failed to launch conchy-rec --stop: {e}"))?;
    if !status.success() {
        return Err(format!("conchy-rec --stop exited with {status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_active_conchy_rec_runtime_state() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(read_recording_state(tmp.path()).is_none());
        fs::write(
            tmp.path().join("conchy-rec.json"),
            r#"{"pid":12345,"output":"/home/user/Videos/clip.mp4","started_at":"2026-12-09T19:00:00Z","geometry":"0,0 1920x1080"}"#,
        )
        .unwrap();
        let info = read_recording_state(tmp.path()).unwrap();
        assert_eq!(info.pid, 12345);
        assert_eq!(info.geometry.as_deref(), Some("0,0 1920x1080"));
    }
}
