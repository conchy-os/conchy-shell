//! Optional local firmware helper. Never prompt for authorization on startup.
use crate::language::tr;
use gpui::{App, Global};
use std::{fs, path::Path, process::Command, sync::LazyLock};

const HELPER: &str = "/usr/local/bin/conchy-battery";

pub fn available() -> bool {
    static COMPATIBLE: LazyLock<bool> = LazyLock::new(|| {
        [
            ("sys_vendor", "XIAOMI"),
            ("board_name", "TM2424"),
            ("bios_version", "XMAPT4B0P0A0A"),
        ]
        .into_iter()
        .all(|(field, expected)| {
            fs::read_to_string(format!("/sys/class/dmi/id/{field}"))
                .is_ok_and(|s| s.trim() == expected)
        }) && Path::new(HELPER).is_file()
            && Path::new("/usr/bin/pkexec").is_file()
    });
    *COMPATIBLE
}

#[derive(Default, Clone, Copy)]
pub struct State {
    pub confirmed: Option<u8>,
    pub pending: bool,
}
impl Global for State {}

pub fn state(cx: &App) -> State {
    let mut state = cx.try_global::<State>().copied().unwrap_or_default();
    // Only the root helper publishes readbacks. Never substitute the desired
    // threshold (or the battery percentage) for a firmware measurement.
    let path = Path::new("/run/conchy-battery/confirmed");
    if path.exists() {
        state.confirmed = last_readback(path);
    }
    state
}

fn last_readback(path: &Path) -> Option<u8> {
    // /run is cleared at boot. Power events refresh this file without a timer.
    let value = fs::read_to_string(path).ok()?.trim().parse().ok()?;
    matches!(value, 40 | 50 | 60 | 70 | 80 | 90 | 100).then_some(value)
}

fn parse_report(report: &str, target: Option<u8>) -> Option<u8> {
    let mut lines = report.lines();
    let before = lines
        .next()?
        .strip_prefix("Charge limit: ")?
        .strip_suffix('%')?
        .parse::<u8>()
        .ok()?;
    let value = match lines.next() {
        Some(line) => line
            .strip_prefix("Readback: ")?
            .strip_suffix('%')?
            .parse()
            .ok()?,
        None => before,
    };
    (lines.next().is_none()
        && matches!(value, 40 | 50 | 60 | 70 | 80 | 90 | 100)
        && target.is_none_or(|t| t == value))
    .then_some(value)
}

enum Response {
    Confirmed(u8),
    Cancelled,
    Failed,
}

fn run(target: Option<u8>) -> Response {
    let arg = match target {
        None => "status",
        Some(60) => "60",
        Some(80) => "80",
        Some(100) => "100",
        _ => return Response::Failed,
    };
    let result = Command::new("/usr/bin/pkexec").args([HELPER, arg]).output();
    match result {
        Ok(out) if out.status.success() => {
            parse_report(&String::from_utf8_lossy(&out.stdout), target)
                .map_or(Response::Failed, Response::Confirmed)
        }
        Ok(out) if out.status.code() == Some(126) => Response::Cancelled,
        _ => Response::Failed,
    }
}

pub fn request(target: Option<u8>, cx: &mut App) {
    let previous = state(cx);
    if previous.pending || !available() {
        return;
    }
    cx.set_global(State {
        pending: true,
        ..previous
    });
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move { run(target) })
            .await;
        let (confirmed, message) = match result {
            Response::Confirmed(percent) => (Some(percent), Some(format!("{percent}%"))),
            Response::Cancelled => (previous.confirmed, None),
            Response::Failed => (
                None,
                Some(
                    tr(
                        "Could not verify the charge limit",
                        "Не удалось проверить лимит заряда",
                    )
                    .to_owned(),
                ),
            ),
        };
        cx.update(|cx| {
            cx.set_global(State {
                confirmed,
                pending: false,
            });
            if let Some(message) = message {
                crate::state::AppState::notification(cx).post_local(
                    services::LocalSlot::ChargeLimit,
                    tr("Charge limit", "Лимит заряда").to_string(),
                    message,
                );
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readback_overrides_previous_limit() {
        let report = "Charge limit: 100%\nReadback: 80%\n";
        assert_eq!(parse_report(report, Some(80)), Some(80));
        assert_eq!(parse_report(report, Some(60)), None);
        assert_eq!(parse_report("Charge limit: 60%\n", Some(60)), Some(60));
        assert_eq!(parse_report("Charge limit: 100%\n", None), Some(100));
    }
    #[test]
    fn invalid_or_missing_confirmation_is_not_success() {
        for report in [
            "",
            "Charge limit: 101%",
            "Readback: 80%",
            "Charge limit: 100%\nReadback: error",
        ] {
            assert_eq!(parse_report(report, None), None);
        }
        assert_eq!(parse_report("Charge limit: 100%", Some(80)), None);
    }
}
