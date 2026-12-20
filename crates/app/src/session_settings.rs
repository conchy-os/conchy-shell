//! Settings the shell puts back by itself: input settings on a compositor that
//! forgets them, and the display profile that fits the monitors connected.

use std::time::{Duration, Instant};

use futures_signals::signal::SignalExt;
use futures_util::StreamExt;
use gpui::{App, AppContext};
use services::compositor::outputs::query_monitors;
use services::display_profiles::{ProfileStore, pending_auto};
use services::input::InputBackend;
use services::{CompositorBackend, CompositorCommand, NightLightCommand, OutputConfig};

use crate::config::{ActiveConfig, ConfigSignals};
use crate::state::AppState;

/// How long a compositor takes to settle after a monitor comes or goes.
const SETTLE: Duration = Duration::from_millis(900);
/// A profile that was just applied is not applied again right away: a setup
/// the compositor cannot reach exactly (a rounded scale) must not loop.
const COOLDOWN: Duration = Duration::from_secs(15);

pub fn init(cx: &mut App) {
    restore_input(cx);
    apply_profiles(cx);
    sync_night_light(cx);
    start_updates_poller(cx);
    check_snapshot_boot(cx);
    check_session_restore_prompt(cx);
    listen_local_actions(cx);
}

fn sync_night_light(cx: &mut App) {
    let service = AppState::night_light(cx).clone();
    let initial = crate::config::State::night_light_config(cx);
    service.dispatch(NightLightCommand::UpdateConfig(initial));

    let signal = ConfigSignals::global(cx).night_light.signal_cloned();
    cx.spawn(async move |_cx| {
        let mut stream = signal.to_stream();
        let mut previous = None;
        while let Some(cfg) = stream.next().await {
            if previous.as_ref() == Some(&cfg) {
                continue;
            }
            previous = Some(cfg.clone());
            service.dispatch(NightLightCommand::UpdateConfig(cfg));
        }
    })
    .detach();
}

fn restore_input(cx: &mut App) {
    let backend = InputBackend::from_compositor(AppState::compositor(cx).backend());
    cx.background_spawn(async move {
        match backend.restore() {
            Ok(0) => {}
            Ok(count) => tracing::info!("Restored {count} input settings"),
            Err(err) => tracing::warn!("Failed to restore the input settings: {err:#}"),
        }
    })
    .detach();
}

/// The profile that fits the monitors connected, if it is not applied yet.
fn pending(backend: CompositorBackend) -> Option<(String, Vec<OutputConfig>)> {
    let monitors = query_monitors(backend).ok()?;
    let profiles = ProfileStore::standard().ok()?.load().ok()?;
    let profile = pending_auto(&profiles, &monitors)?;
    Some((profile.name.clone(), profile.plan(&monitors)?))
}

fn apply_profiles(cx: &mut App) {
    let compositor = AppState::compositor(cx).clone();
    let backend = compositor.backend();
    if backend == CompositorBackend::Mango {
        return;
    }
    cx.spawn(async move |cx| {
        let mut stream = compositor.subscribe().to_stream();
        let mut seen: Option<Vec<String>> = None;
        let mut last: Option<(String, Instant)> = None;
        while let Some(state) = stream.next().await {
            let mut names: Vec<String> = state.monitors.iter().map(|m| m.name.clone()).collect();
            names.sort();
            // The state changes with every window; only monitors matter here.
            if seen.as_ref() == Some(&names) {
                continue;
            }
            seen = Some(names);

            cx.background_executor().timer(SETTLE).await;
            let found = cx
                .background_executor()
                .spawn(async move { pending(backend) })
                .await;
            let Some((name, plan)) = found else { continue };
            if last
                .as_ref()
                .is_some_and(|(n, at)| *n == name && at.elapsed() < COOLDOWN)
            {
                continue;
            }
            last = Some((name.clone(), Instant::now()));
            tracing::info!("Applying the display profile “{name}”");
            for config in plan {
                if let Err(err) = compositor
                    .request(CompositorCommand::ApplyOutput(config))
                    .await
                {
                    tracing::warn!("Failed to apply the display profile “{name}”: {err:#}");
                    break;
                }
            }
        }
    })
    .detach();
}

fn start_updates_poller(cx: &mut App) {
    let updates = AppState::updates(cx).clone();
    let network = AppState::network(cx).clone();
    let interval_hours = crate::config::Config::global(cx)
        .bar
        .modules
        .updates
        .check_interval_hours
        .max(1);

    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_secs(12))
            .await;
        loop {
            let metered = network.get().metered;
            let upd = updates.clone();
            let _ = tokio::spawn(async move {
                upd.refresh(metered, false).await;
            })
            .await;
            cx.background_executor()
                .timer(Duration::from_secs(interval_hours * 3600))
                .await;
        }
    })
    .detach();
}

fn check_snapshot_boot(cx: &mut App) {
    let notif = AppState::notification(cx).clone();
    cx.spawn(async move |cx| {
        let info = cx
            .background_executor()
            .spawn(async move { services::snapshots::detect_snapshot_boot() })
            .await;
        if let Some(info) = info
            && info.is_snapshot_boot
            && let Some(snap_id) = info.snapshot_id
        {
            let date = info.date.as_deref().unwrap_or("unknown date");
            let desc = info
                .description
                .as_deref()
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            notif.post_local_actions(
                services::LocalSlot::SnapshotBoot,
                format!("Booted from read-only snapshot #{snap_id}"),
                format!(
                    "Running temporary overlay from {date}{desc}. Rollback to make this state permanent?"
                ),
                vec![
                    (format!("rollback:{snap_id}"), format!("Rollback to #{snap_id}")),
                    ("open-snap".into(), "Open Snapshots".into()),
                ],
            );
        }
    })
    .detach();
}

fn check_session_restore_prompt(cx: &mut App) {
    let notif = AppState::notification(cx).clone();
    cx.spawn(async move |cx| {
        let prompt = cx
            .background_executor()
            .spawn(async move {
                let handled = std::env::var_os("XDG_RUNTIME_DIR")
                    .map(std::path::PathBuf::from)
                    .map(|p| p.join("conchy-session-restore-handled"));
                if handled.as_ref().is_some_and(|p| p.exists()) {
                    return None;
                }
                let store = conchy_config::store::ConfigStore::open(None);
                let doc = store.load_effective_document("session").ok()?;
                let cfg = conchy_config::parse_session_config(&doc).ok()?;
                if cfg.restore.mode != conchy_config::SessionRestoreMode::Ask {
                    return None;
                }
                services::snapshots::read_saved_layout_summary()
            })
            .await;

        if let Some((workspaces, windows)) = prompt {
            notif.post_local_actions(
                services::LocalSlot::SessionRestorePrompt,
                crate::language::tr("Restore previous layout?", "Вернуть окна прошлого сеанса?")
                    .into(),
                if crate::language::russian() {
                    format!("Окон {windows}  ·  Рабочих столов {workspaces}")
                } else {
                    format!("Windows: {windows}  ·  Workspaces: {workspaces}")
                },
                vec![
                    (
                        "restore-session".into(),
                        crate::language::tr("Restore", "Восстановить").into(),
                    ),
                    (
                        "dismiss-session".into(),
                        crate::language::tr("Dismiss", "Пропустить").into(),
                    ),
                ],
            );
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            // Keep actions under the pointer usable, but bound a missed leave event.
            for _ in 0..40 {
                if notif.popups_held_since_ms().is_none() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
            }
            notif.hide_restore_prompt();
        }
    })
    .detach();
}

fn listen_local_actions(cx: &mut App) {
    let notif = AppState::notification(cx).clone();
    let mut rx = notif.subscribe_local_actions();
    cx.spawn(async move |cx| {
        while let Ok((slot, key)) = rx.recv().await {
            match slot {
                services::LocalSlot::SnapshotBoot => {
                    if let Some(id_str) = key.strip_prefix("rollback:")
                        && let Ok(id) = id_str.parse::<u64>()
                    {
                        let n2 = notif.clone();
                        let res = cx
                            .background_executor()
                            .spawn(async move { services::snapshots::rollback_snapshot(id) })
                            .await;
                        match res {
                            Ok(msg) => {
                                n2.post_local_actions(
                                    services::LocalSlot::SnapshotBoot,
                                    format!("Rolled back @ to snapshot #{id}"),
                                    msg,
                                    vec![("reboot".into(), "Reboot Now".into())],
                                );
                            }
                            Err(err) => {
                                n2.post_local(
                                    services::LocalSlot::SnapshotBoot,
                                    "Snapshot rollback failed".into(),
                                    format!("{err:#}"),
                                );
                            }
                        }
                    } else if key == "reboot" {
                        let _ = std::thread::spawn(|| {
                            let _ = services::snapshots::request_reboot();
                        });
                    } else if key == "open-snap" {
                        cx.update(|cx| {
                            let prefix = cx.config().launcher.modules.snapshots.prefix.clone();
                            crate::launcher::toggle(Some(prefix), cx);
                        });
                    }
                }
                services::LocalSlot::UpdatesAvailable => {
                    if key == "open-upd" {
                        cx.update(|cx| {
                            crate::state::AppState::updates(cx).request_updates_view();
                            let prefix = cx.config().launcher.modules.packages.prefix.clone();
                            crate::launcher::toggle(Some(prefix), cx);
                        });
                    } else if key == "reboot" {
                        let _ = std::thread::spawn(|| {
                            let _ = services::snapshots::request_reboot();
                        });
                    }
                }
                services::LocalSlot::SessionRestorePrompt => {
                    if let Some(marker) = std::env::var_os("XDG_RUNTIME_DIR")
                        .map(std::path::PathBuf::from)
                        .map(|p| p.join("conchy-session-restore-handled"))
                    {
                        let _ = std::fs::write(marker, b"handled\n");
                    }
                    if key == "restore-session" {
                        let _ = cx
                            .background_executor()
                            .spawn(async move { trigger_wm_session_restore() })
                            .await;
                    }
                }
                _ => {}
            }
        }
    })
    .detach();
}

fn trigger_wm_session_restore() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    let Some(sock) = std::env::var_os("CONCHY_SOCKET").or_else(|| std::env::var_os("NIRI_SOCKET"))
    else {
        return;
    };
    if let Ok(mut stream) = UnixStream::connect(sock) {
        let _ = stream.write_all(b"{\"RestoreSessionLayout\":{\"launch\":true}}\n");
        let _ = stream.flush();
    }
}
