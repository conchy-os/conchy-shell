//! Fingerprint enrollment and management via `net.reactivated.Fprint` D-Bus API (`7.1.2`).

use serde::{Deserialize, Serialize};
use zbus::zvariant::OwnedObjectPath;

/// Standard fprintd finger identifiers.
pub const STANDARD_FINGERS: &[&str] = &[
    "right-index-finger",
    "left-index-finger",
    "right-thumb",
    "left-thumb",
    "right-middle-finger",
    "left-middle-finger",
];

/// Summary of fingerprint reader availability and enrolled fingers for a user.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FingerprintInfo {
    pub available: bool,
    pub device_name: Option<String>,
    pub enrolled_fingers: Vec<String>,
    pub unavailable_reason: Option<String>,
}

#[zbus::proxy(
    interface = "net.reactivated.Fprint.Manager",
    default_service = "net.reactivated.Fprint",
    default_path = "/net/reactivated/Fprint/Manager"
)]
trait FprintManager {
    fn get_default_device(&self) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(
    interface = "net.reactivated.Fprint.Device",
    default_service = "net.reactivated.Fprint"
)]
trait FprintDevice {
    #[zbus(property)]
    fn name(&self) -> zbus::Result<String>;
    fn list_enrolled_fingers(&self, username: &str) -> zbus::Result<Vec<String>>;
    fn claim(&self, username: &str) -> zbus::Result<()>;
    fn release(&self) -> zbus::Result<()>;
    fn enroll_start(&self, finger_name: &str) -> zbus::Result<()>;
    fn enroll_stop(&self) -> zbus::Result<()>;
    fn delete_enrolled_fingers2(&self) -> zbus::Result<()>;
}

/// Validates a finger identifier before passing it to `net.reactivated.Fprint.Device.EnrollStart`.
pub fn validate_finger_name(name: &str) -> Result<(), String> {
    if matches!(
        name,
        "left-thumb"
            | "left-index-finger"
            | "left-middle-finger"
            | "left-ring-finger"
            | "left-little-finger"
            | "right-thumb"
            | "right-index-finger"
            | "right-middle-finger"
            | "right-ring-finger"
            | "right-little-finger"
    ) {
        Ok(())
    } else {
        Err(format!("unsupported fprintd finger name '{name}'"))
    }
}

/// Queries `fprintd` on the system bus for reader availability and enrolled fingers.
pub async fn query_fingerprint_info(username: &str) -> FingerprintInfo {
    let Ok(conn) = zbus::Connection::system().await else {
        return FingerprintInfo {
            available: false,
            unavailable_reason: Some("System D-Bus unavailable.".into()),
            ..Default::default()
        };
    };
    let Ok(mgr) = FprintManagerProxy::new(&conn).await else {
        return FingerprintInfo {
            available: false,
            unavailable_reason: Some("fprintd service is not installed or running.".into()),
            ..Default::default()
        };
    };
    let Ok(path) = mgr.get_default_device().await else {
        return FingerprintInfo {
            available: false,
            unavailable_reason: Some("No fingerprint reader detected by fprintd.".into()),
            ..Default::default()
        };
    };
    let Ok(dev) = FprintDeviceProxy::builder(&conn)
        .path(path)
        .ok()
        .map(|b| b.build())
        .unwrap()
        .await
    else {
        return FingerprintInfo {
            available: false,
            unavailable_reason: Some("Failed to connect to fprintd device.".into()),
            ..Default::default()
        };
    };

    let device_name = dev.name().await.ok();
    let enrolled_fingers = dev
        .list_enrolled_fingers(username)
        .await
        .unwrap_or_default();
    FingerprintInfo {
        available: true,
        device_name,
        enrolled_fingers,
        unavailable_reason: None,
    }
}

/// Starts fingerprint enrollment for `finger_name` on the default `fprintd` device.
pub async fn start_enrollment(username: &str, finger_name: &str) -> Result<(), String> {
    validate_finger_name(finger_name)?;
    let conn = zbus::Connection::system()
        .await
        .map_err(|e| format!("system bus error: {e}"))?;
    let mgr = FprintManagerProxy::new(&conn)
        .await
        .map_err(|e| format!("fprintd unavailable: {e}"))?;
    let path = mgr
        .get_default_device()
        .await
        .map_err(|e| format!("no fingerprint reader: {e}"))?;
    let dev = FprintDeviceProxy::builder(&conn)
        .path(path)
        .map_err(|e| format!("invalid device path: {e}"))?
        .build()
        .await
        .map_err(|e| format!("device proxy error: {e}"))?;
    dev.claim(username)
        .await
        .map_err(|e| format!("claim failed: {e}"))?;
    if let Err(e) = dev.enroll_start(finger_name).await {
        let _ = dev.release().await;
        return Err(format!("enroll_start failed: {e}"));
    }
    Ok(())
}

/// Deletes all enrolled fingerprints for the current user on the default `fprintd` device.
pub async fn delete_all_enrolled(username: &str) -> Result<(), String> {
    let conn = zbus::Connection::system()
        .await
        .map_err(|e| format!("system bus error: {e}"))?;
    let mgr = FprintManagerProxy::new(&conn)
        .await
        .map_err(|e| format!("fprintd unavailable: {e}"))?;
    let path = mgr
        .get_default_device()
        .await
        .map_err(|e| format!("no fingerprint reader: {e}"))?;
    let dev = FprintDeviceProxy::builder(&conn)
        .path(path)
        .map_err(|e| format!("invalid device path: {e}"))?
        .build()
        .await
        .map_err(|e| format!("device proxy error: {e}"))?;
    dev.claim(username)
        .await
        .map_err(|e| format!("claim failed: {e}"))?;
    let res = dev
        .delete_enrolled_fingers2()
        .await
        .map_err(|e| format!("delete failed: {e}"));
    let _ = dev.release().await;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_fprintd_finger_names() {
        assert!(validate_finger_name("right-index-finger").is_ok());
        assert!(validate_finger_name("left-thumb").is_ok());
        assert!(validate_finger_name("invalid-finger").is_err());
    }
}
