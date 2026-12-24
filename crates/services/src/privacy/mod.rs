//! Privacy service for monitoring camera, microphone, and screenshare access.
//!
//! This module provides a reactive subscriber for tracking media stream access
//! via PipeWire and webcam device usage via inotify.

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use futures_signals::signal::{Mutable, MutableSignalCloned};
use futures_util::StreamExt;
use inotify::{EventMask, Inotify, WatchMask};
use tracing::{debug, warn};

use crate::lifecycle::{Lifecycle, ManagedService, RunToken};

const WEBCAM_DEVICE_PATH: &str = "/dev/video0";

/// Media type being accessed.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Media {
    /// Video stream (screenshare).
    Video,
    /// Audio stream (microphone).
    Audio,
}

/// An application node accessing media via PipeWire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationNode {
    /// PipeWire node ID.
    pub id: u32,
    /// Type of media being accessed.
    pub media: Media,
}

/// Privacy-related data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrivacyData {
    /// Active PipeWire media stream nodes.
    pub nodes: Vec<ApplicationNode>,
    /// Number of processes with webcam device open.
    pub webcam_access: i32,
}

impl PrivacyData {
    /// Returns true if nothing is accessing camera/mic.
    pub fn no_access(&self) -> bool {
        self.nodes.is_empty() && self.webcam_access == 0
    }

    /// Returns true if microphone is being accessed.
    pub fn microphone_access(&self) -> bool {
        self.nodes.iter().any(|n| n.media == Media::Audio)
    }

    /// Returns true if webcam is being accessed.
    pub fn webcam_access(&self) -> bool {
        self.webcam_access > 0
    }

    /// Returns true if screen is being shared.
    pub fn screenshare_access(&self) -> bool {
        self.nodes.iter().any(|n| n.media == Media::Video)
    }
}

/// Event-driven privacy subscriber.
///
/// This subscriber monitors media access via PipeWire and webcam device
/// usage via inotify, providing reactive state updates through `futures_signals`.
#[derive(Debug, Clone, Default)]
pub struct PrivacySubscriber {
    data: Mutable<PrivacyData>,
    lifecycle: Lifecycle,
}

impl PrivacySubscriber {
    /// Create a new privacy subscriber. Monitoring starts with
    /// [`ManagedService::start`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Get a signal that emits when privacy state changes.
    pub fn subscribe(&self) -> MutableSignalCloned<PrivacyData> {
        self.data.signal_cloned()
    }

    /// Get the current privacy data snapshot.
    pub fn get(&self) -> PrivacyData {
        self.data.get_cloned()
    }
}

impl ManagedService for PrivacySubscriber {
    fn name(&self) -> &'static str {
        "Privacy"
    }

    fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    fn memory_bytes(&self) -> usize {
        size_of::<PrivacyData>() + self.data.lock_ref().nodes.len() * size_of::<ApplicationNode>()
    }

    /// Both watchers share one run token: an error in either surfaces as the
    /// service's status, and stopping silences both.
    fn start(&self) {
        let token = self.lifecycle.begin();
        let data = self.data.clone();
        token
            .clone()
            .supervise_blocking("PipeWire", move |token| run_pipewire_listener(&data, token));
        let data = self.data.clone();
        token.supervise("Webcam watcher", move |token| {
            run_webcam_watcher(data.clone(), token)
        });
    }
}

/// One PipeWire session (blocking). The loop is not async: a message on a
/// loop-attached channel quits it when the run ends, and a core error (the
/// daemon went away) quits it to fail the attempt.
fn run_pipewire_listener(data: &Mutable<PrivacyData>, token: &RunToken) -> anyhow::Result<()> {
    use pipewire::{context::ContextBox, core::PW_ID_CORE, main_loop::MainLoopRc};

    let mainloop = MainLoopRc::new(None)?;
    let (quit_tx, quit_rx) = pipewire::channel::channel::<()>();
    let _quit = quit_rx.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        move |()| mainloop.quit()
    });
    // Dropped when this attempt returns, which retires the canceller with it.
    let (_attempt, attempt_done) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn({
        let token = token.clone();
        async move {
            tokio::select! {
                _ = token.cancelled() => {
                    let _ = quit_tx.send(());
                }
                _ = attempt_done => {}
            }
        }
    });

    let context = ContextBox::new(mainloop.loop_(), None)?;
    let core = context.connect(None)?;
    let failure = Rc::new(RefCell::new(None::<String>));
    let _core_listener = core
        .add_listener_local()
        .error({
            let failure = failure.clone();
            let mainloop = mainloop.clone();
            move |id, _seq, res, message| {
                if id == PW_ID_CORE {
                    *failure.borrow_mut() = Some(format!("{message} ({res})"));
                    mainloop.quit();
                }
            }
        })
        .register();
    let registry = core.get_registry()?;

    // The registry replays every live node on connect.
    token.write(data, |data| data.nodes.clear());

    let data_add = data.clone();
    let data_remove = data.clone();
    let token_add = token.clone();
    let token_remove = token.clone();

    let _listener = registry
        .add_listener_local()
        .global(move |global| {
            if !token_add.alive() {
                return;
            }
            if let Some(props) = global.props
                && let Some(media_class) = props.get("media.class")
            {
                let is_video = media_class == "Stream/Input/Video";
                let is_audio = media_class == "Stream/Input/Audio";

                if is_video || is_audio {
                    debug!("New media node: id={}, class={}", global.id, media_class);
                    let node = ApplicationNode {
                        id: global.id,
                        media: if is_video { Media::Video } else { Media::Audio },
                    };
                    data_add.lock_mut().nodes.push(node);
                }
            }
        })
        .global_remove(move |id| {
            if !token_remove.alive() {
                return;
            }
            let mut guard = data_remove.lock_mut();
            let before_len = guard.nodes.len();
            guard.nodes.retain(|n| n.id != id);
            // Only log if we actually removed a tracked media node
            if guard.nodes.len() < before_len {
                debug!("Removed tracked media node: {}", id);
            }
        })
        .register();

    token.active();
    mainloop.run();

    let failure = failure.borrow_mut().take();
    anyhow::bail!(
        "PipeWire connection lost: {}",
        failure.as_deref().unwrap_or("loop ended")
    )
}

/// Run the webcam watcher. The inotify fd sits on the tokio reactor, so a
/// stop drops the watch at once instead of at the next device event.
async fn run_webcam_watcher(data: Mutable<PrivacyData>, token: RunToken) -> anyhow::Result<()> {
    run_webcam_watcher_for(WEBCAM_DEVICE_PATH, data, token).await
}

async fn run_webcam_watcher_for(
    device_path: &'static str,
    data: Mutable<PrivacyData>,
    token: RunToken,
) -> anyhow::Result<()> {
    // Check if webcam device exists
    if !Path::new(device_path).exists() {
        warn!("Webcam device not found: {}", device_path);
        return Ok(());
    }

    let inotify = Inotify::init()?;

    inotify.watches().add(
        device_path,
        WatchMask::CLOSE_WRITE
            | WatchMask::CLOSE_NOWRITE
            | WatchMask::DELETE_SELF
            | WatchMask::OPEN
            | WatchMask::ATTRIB,
    )?;

    let mut events = inotify.into_event_stream([0; 1024])?;
    // Watching first ensures no open/close transition is missed; recounting
    // from /proc on each event avoids double-counting startup races and
    // inotify event coalescing drift.
    let in_use = tokio::task::spawn_blocking(move || is_device_in_use(device_path)).await?;
    set_webcam_access(&data, in_use);
    token.active();

    while let Some(event) = events.next().await {
        let event = event?;
        debug!("Webcam event: {:?}", event.mask);

        if event.mask.contains(EventMask::DELETE_SELF) {
            warn!("Webcam device was deleted");
            set_webcam_access(&data, 0);
            return Ok(());
        }

        if event.mask.intersects(
            EventMask::OPEN
                | EventMask::CLOSE_WRITE
                | EventMask::CLOSE_NOWRITE
                | EventMask::Q_OVERFLOW,
        ) {
            let in_use = tokio::task::spawn_blocking(move || is_device_in_use(device_path)).await?;
            set_webcam_access(&data, in_use);
            debug!("Webcam access count updated: {}", in_use);
        }
    }

    anyhow::bail!("webcam event stream ended")
}

fn set_webcam_access(data: &Mutable<PrivacyData>, count: i32) {
    if data.lock_ref().webcam_access != count {
        data.lock_mut().webcam_access = count;
    }
}

/// Check how many file descriptors currently reference a device path.
fn is_device_in_use(target: &str) -> i32 {
    let mut used_by = 0;
    let target_path = Path::new(target);

    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            // Skip non-numeric directories (not process folders)
            let is_pid = entry
                .file_name()
                .to_str()
                .is_some_and(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()));
            if !is_pid {
                continue;
            }

            let fd_path = entry.path().join("fd");
            // Check file descriptors in each process folder
            if let Ok(fd_entries) = fs::read_dir(&fd_path) {
                for fd_entry in fd_entries.flatten() {
                    if let Ok(link_path) = fs::read_link(fd_entry.path())
                        && link_path == target_path
                    {
                        used_by += 1;
                    }
                }
            }
        }
    }

    used_by
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::time::Duration;

    #[test]
    fn is_device_in_use_tracks_open_file_descriptors() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("conchy-privacy-test-{}.tmp", std::process::id()));
        File::create(&path).unwrap();
        let path_str = path.to_str().unwrap();

        assert_eq!(is_device_in_use(path_str), 0);

        let f1 = File::open(&path).unwrap();
        assert_eq!(is_device_in_use(path_str), 1);

        let f2 = File::open(&path).unwrap();
        assert_eq!(is_device_in_use(path_str), 2);

        drop(f1);
        assert_eq!(is_device_in_use(path_str), 1);

        drop(f2);
        assert_eq!(is_device_in_use(path_str), 0);

        let _ = fs::remove_file(&path);
    }

    #[tokio::test]
    async fn watcher_recounts_from_proc_without_sticking() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "conchy-privacy-watch-test-{}.tmp",
            std::process::id()
        ));
        File::create(&path).unwrap();
        let path_static: &'static str =
            Box::leak(path.to_string_lossy().into_owned().into_boxed_str());

        let data = Mutable::new(PrivacyData::default());
        let lifecycle = Lifecycle::default();
        let token = lifecycle.begin();

        let watcher_data = data.clone();
        let watcher_token = token.clone();
        let handle = tokio::spawn(async move {
            let _ = run_webcam_watcher_for(path_static, watcher_data, watcher_token).await;
        });

        // Wait for watcher to become active.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(data.lock_ref().webcam_access, 0);

        // Rapidly open and close multiple handles (triggers coalescing / races).
        {
            let _f1 = File::open(&path).unwrap();
            let _f2 = File::open(&path).unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(data.lock_ref().webcam_access, 2);
        }

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(data.lock_ref().webcam_access, 0);

        lifecycle.stop();
        handle.abort();
        let _ = fs::remove_file(&path);
    }
}
