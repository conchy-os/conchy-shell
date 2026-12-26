//! Wallpaper service with pluggable engine support.
//!
//! Prefer conchy-wallpaper. Keep an existing awww session working until the
//! next login, and support hyprpaper on optional Hyprland builds.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use futures_signals::signal::{Mutable, SignalExt};
use futures_util::StreamExt;
use inotify::{Inotify, WatchMask};
use tracing::{debug, warn};

use crate::jobs::JobQueue;
use crate::lifecycle::{Lifecycle, ManagedService, RunToken};

#[cfg(feature = "hyprland")]
mod hyprpaper;

const NATIVE: &str = "conchy-wallpaper";

/// Supported wallpaper engines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WallpaperEngine {
    Conchy,
    #[default]
    Awww,
    /// Built only with the `hyprland` cargo feature: hyprpaper is driven
    /// through `hyprctl`.
    #[cfg(feature = "hyprland")]
    Hyprpaper,
}

impl WallpaperEngine {
    /// Probe off the UI thread. Older sessions supervise awww even after
    /// the native binary is installed. Never start a competing background.
    pub fn detect() -> Self {
        Self::select(in_path, |engine| query(engine).is_some())
    }

    fn select(installed: impl Fn(&str) -> bool, running: impl Fn(&str) -> bool) -> Self {
        if installed(NATIVE) {
            if !running(NATIVE) && running("awww") {
                return Self::Awww;
            }
            return Self::Conchy;
        }
        #[cfg(feature = "hyprland")]
        if !installed("awww") && installed("hyprpaper") {
            return Self::Hyprpaper;
        }
        Self::Awww
    }

    /// The engine's program name, for the services page.
    pub fn name(self) -> &'static str {
        match self {
            Self::Conchy => NATIVE,
            Self::Awww => "awww",
            #[cfg(feature = "hyprland")]
            Self::Hyprpaper => "hyprpaper",
        }
    }
}

fn in_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            dir.join(program)
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

/// Current wallpaper state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WallpaperData {
    /// Path to the currently set wallpaper, if known.
    pub current: Option<PathBuf>,
    /// Active wallpaper engine.
    pub engine: WallpaperEngine,
}

/// Commands for the wallpaper service.
#[derive(Debug, Clone)]
pub enum WallpaperCommand {
    /// Set wallpaper to the given image path.
    SetWallpaper { path: PathBuf, motion: bool },
}

/// Reactive wallpaper subscriber.
#[derive(Debug, Clone)]
pub struct WallpaperSubscriber {
    core: crate::ServiceCore<WallpaperData, WallpaperCommand>,
}

impl std::ops::Deref for WallpaperSubscriber {
    type Target = crate::ServiceCore<WallpaperData, WallpaperCommand>;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl Default for WallpaperSubscriber {
    fn default() -> Self {
        Self {
            core: crate::ServiceCore::with_jobs(
                // Clicking through the picker only needs the last pick applied.
                JobQueue::new("Wallpaper").coalesce(|_, _| true),
            ),
        }
    }
}

impl WallpaperSubscriber {
    /// Create a new wallpaper subscriber. The daemon is spawned by
    /// [`ManagedService::start`].
    pub fn new() -> Self {
        Self::default()
    }

    async fn execute(&self, command: WallpaperCommand) -> anyhow::Result<()> {
        // A pick made during startup must wait for the probe and socket.
        let mut status = self.lifecycle.status_signal().to_stream();
        while let Some(state) = status.next().await {
            if state != crate::ServiceStatus::Initializing {
                anyhow::ensure!(state.is_operational(), "Wallpaper service: {state:?}");
                break;
            }
        }
        let WallpaperCommand::SetWallpaper { path, motion } = command;
        let engine = self.data.lock_ref().engine;
        let path = tokio::task::spawn_blocking(move || {
            anyhow::ensure!(
                !motion || engine == WallpaperEngine::Conchy,
                "Motion requires {NATIVE}"
            );
            match engine {
                WallpaperEngine::Conchy => {
                    let status = native_set(&path, motion).status()?;
                    anyhow::ensure!(status.success(), "{NATIVE} set exited with {status}");
                }
                WallpaperEngine::Awww => set_wallpaper_awww(&path)?,
                #[cfg(feature = "hyprland")]
                WallpaperEngine::Hyprpaper => hyprpaper::set_wallpaper(&path)?,
            }
            // The native daemon persists the path together with its own settings.
            if engine != WallpaperEngine::Conchy {
                save_current(&path);
            }
            Ok::<_, anyhow::Error>(path)
        })
        .await??;
        self.data.lock_mut().current = Some(path);
        Ok(())
    }
}

impl ManagedService for WallpaperSubscriber {
    fn name(&self) -> &'static str {
        "Wallpaper"
    }

    fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    fn memory_bytes(&self) -> usize {
        size_of::<WallpaperData>()
            + self
                .data
                .lock_ref()
                .current
                .as_ref()
                .map_or(0, |path| path.as_os_str().len())
    }

    /// Stopping only detaches the shell. The external daemon stays up.
    fn start(&self) {
        let token = self.lifecycle.begin();
        let subscriber = self.clone();
        self.jobs.run(token.clone(), move |command| {
            let subscriber = subscriber.clone();
            async move { subscriber.execute(command).await }
        });

        let data = self.data.clone();
        tokio::spawn(async move {
            let startup = tokio::task::spawn_blocking({
                let token = token.clone();
                move || prepare_engine(&token)
            })
            .await;
            let engine = match startup.map_err(anyhow::Error::from).and_then(|r| r) {
                Ok(engine) if token.alive() => engine,
                Ok(_) => return,
                Err(err) => {
                    token.error(err.to_string());
                    return;
                }
            };
            data.set(WallpaperData {
                engine,
                current: None,
            });
            match engine {
                WallpaperEngine::Conchy => {
                    token.active();
                    if let Some(Err(err)) = token.run_until_cancelled(watch_native(&data)).await {
                        warn!("Could not watch wallpaper changes: {err}");
                    }
                }
                WallpaperEngine::Awww => start_daemon(token),
                #[cfg(feature = "hyprland")]
                WallpaperEngine::Hyprpaper => hyprpaper::start(token),
            }
        });
    }
}

/// A successful empty query is still a running daemon.
fn query(engine: &str) -> Option<Vec<u8>> {
    let output = Command::new(engine).arg("query").output().ok()?;
    output.status.success().then_some(output.stdout)
}

fn native_set(path: &Path, motion: bool) -> Command {
    let mut command = Command::new(NATIVE);
    command.arg("set").arg(path);
    if motion {
        command.arg("--motion");
    }
    command
}

fn prepare_engine(token: &RunToken) -> anyhow::Result<WallpaperEngine> {
    let engine = WallpaperEngine::detect();
    if engine != WallpaperEngine::Conchy || query(NATIVE).is_some() {
        return Ok(engine);
    }
    // A session supervisor may still be starting either daemon.
    thread::sleep(Duration::from_millis(200));
    if !token.alive() || query(NATIVE).is_some() {
        return Ok(engine);
    }
    if query("awww").is_some() {
        return Ok(WallpaperEngine::Awww);
    }
    // Standalone Shell sessions restore the native daemon's saved state.
    let mut child = tokio::process::Command::new(NATIVE).arg("daemon").spawn()?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(100));
        if !token.alive() || query(NATIVE).is_some() {
            return Ok(engine);
        }
    }
    anyhow::bail!("{NATIVE} did not become ready")
}

/// Follow changes made by the CLI without polling the daemon or its frames.
/// The daemon replaces the compatibility file atomically on a new selection.
async fn watch_native(data: &Mutable<WallpaperData>) -> anyhow::Result<()> {
    let Some(file) = state_file() else {
        return Ok(());
    };
    let Some(dir) = file.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)?;
    let watcher = Inotify::init()?;
    watcher
        .watches()
        .add(dir, WatchMask::CLOSE_WRITE | WatchMask::MOVED_TO)?;
    let mut events = watcher.into_event_stream([0; 1024])?;
    while let Some(event) = events.next().await {
        if event?.name.as_deref() != file.file_name() {
            continue;
        }
        // Coalesce the daemon's state write with our own command completion.
        tokio::time::sleep(Duration::from_millis(150)).await;
        let current = tokio::task::spawn_blocking(|| {
            let path = parse_native_query(&query(NATIVE)?)?;
            (load_current().as_ref() == Some(&path)).then_some(path)
        })
        .await?;
        if let Some(path) = current {
            data.set_neq(WallpaperData {
                engine: WallpaperEngine::Conchy,
                current: Some(path),
            });
        }
    }
    Ok(())
}

/// Start the awww daemon if it's not already running.
fn start_daemon(token: RunToken) {
    thread::spawn(move || {
        // Check if awww is already running
        let running = query("awww").is_some();

        if running {
            debug!("awww daemon already running");
            restore_background(None, 1);
            if let Some(path) = current_wallpaper() {
                overview_background(&path);
            }
            token.active();
            return;
        }

        debug!("Starting awww daemon");
        let mut daemon = Command::new("awww-daemon");
        let initial = load_current();
        match daemon.spawn() {
            Ok(_) => {
                debug!("awww daemon started");
                // Wait for the socket and the first output before restoring a static image.
                for _ in 0..80 {
                    thread::sleep(std::time::Duration::from_millis(25));
                    if !token.alive() {
                        return;
                    }
                    if let Ok(out) = Command::new("awww").arg("query").output()
                        && out.status.success()
                        && !out.stdout.is_empty()
                    {
                        if parse_query(&String::from_utf8_lossy(&out.stdout)).is_none()
                            && let Some(path) = initial.as_ref()
                        {
                            if let Err(err) = set_wallpaper_awww_instant(path) {
                                warn!("Could not restore wallpaper: {err}");
                            } else {
                                save_current(path);
                            }
                        }
                        break;
                    }
                }
                token.active();
            }
            Err(e) => {
                warn!("Failed to start awww daemon: {}", e);
                token.error(e.to_string());
            }
        }
    });
}

// A second background layer sits underneath the overview, not the
// individual workspaces. Recompute the small static image only on changes.
fn overview_background(source: &std::path::Path) {
    if std::env::var_os("CONCHY_SOCKET").is_none() {
        return;
    }
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };
    let Ok(img) = image::open(source) else { return };
    let path = PathBuf::from(dir).join("conchy-overview.png");
    if img
        .thumbnail(640, 420)
        .blur(8.)
        .brighten(-24)
        .save(&path)
        .is_err()
    {
        return;
    }
    let ready = || {
        Command::new("awww")
            .args(["query", "-n", "overview"])
            .output()
            .is_ok_and(|o| o.status.success() && !o.stdout.is_empty())
    };
    if !ready() {
        if Command::new("awww-daemon")
            .args(["--no-cache", "-n", "overview"])
            .spawn()
            .is_err()
        {
            return;
        }
        for _ in 0..30 {
            thread::sleep(std::time::Duration::from_millis(100));
            if ready() {
                break;
            }
        }
    }
    if !Command::new("awww")
        .args(["img", "-n", "overview", "--transition-type", "none"])
        .arg(path)
        .status()
        .is_ok_and(|s| s.success())
    {
        warn!("Could not set the overview backdrop");
    }
}

/// Set wallpaper instantly without transition (used on startup restore).
fn set_wallpaper_awww_instant(path: &std::path::Path) -> anyhow::Result<()> {
    let status = Command::new("awww")
        .args(["img", &path.to_string_lossy(), "--transition-type", "none"])
        .status()?;
    anyhow::ensure!(status.success(), "awww img exited with {status}");
    debug!("Wallpaper restored instantly: {}", path.display());
    let bg_path = path.to_path_buf();
    thread::spawn(move || overview_background(&bg_path));
    Ok(())
}

/// Set wallpaper using awww, waiting for it so the child is reaped and a
/// failure is reported instead of assumed away.
fn set_wallpaper_awww(path: &std::path::Path) -> anyhow::Result<()> {
    let status = Command::new("awww")
        .args([
            "img",
            &path.to_string_lossy(),
            "--transition-type",
            "fade",
            "--transition-duration",
            "1",
        ])
        .status()?;
    anyhow::ensure!(status.success(), "awww img exited with {status}");
    debug!("Wallpaper set to: {}", path.display());
    let bg_path = path.to_path_buf();
    thread::spawn(move || overview_background(&bg_path));
    Ok(())
}

/// Read the daemon's source image, falling back to the last saved selection.
/// Blocks on a subprocess. Call it off the UI thread.
pub fn current_wallpaper() -> Option<PathBuf> {
    if let Some(output) = query(NATIVE) {
        return parse_native_query(&output).or_else(load_current);
    }
    let path = query("awww").and_then(|out| parse_query(&String::from_utf8_lossy(&out)));
    #[cfg(feature = "hyprland")]
    let path = path.or_else(hyprpaper::query);
    path.or_else(load_current)
}

fn parse_native_query(output: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = output.strip_suffix(b"\n").unwrap_or(output);
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// First image in `awww query` output, which has a line per output like
/// `: eDP-1: 1920x1080, scale: 1, currently displaying: image: /path/a.png`.
fn parse_query(text: &str) -> Option<PathBuf> {
    text.lines().find_map(|line| {
        let (_, path) = line.split_once("image: ")?;
        let path = PathBuf::from(path.trim());
        (path.is_file() && path.file_name()? != "conchy-login-blur.png").then_some(path)
    })
}

fn state_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("conchy/wallpaper"))
}

fn save_current(path: &Path) {
    let Some(file) = state_file() else { return };
    if let Some(dir) = file.parent()
        && let Err(err) = std::fs::create_dir_all(dir)
    {
        warn!("Could not create {}: {err}", dir.display());
        return;
    }
    if let Err(err) = std::fs::write(&file, path.to_string_lossy().as_bytes()) {
        warn!(
            "Could not remember the wallpaper in {}: {err}",
            file.display()
        );
    }
}

fn load_current() -> Option<PathBuf> {
    let text = std::fs::read_to_string(state_file()?)
        .unwrap_or_else(|_| "/usr/share/backgrounds/conchy/Vigil.png".into());
    let path = PathBuf::from(text.trim());
    path.is_file().then_some(path)
}

// awww creates a blank surface for each new output when running with --no-cache.
fn blank_outputs(query: &str) -> Vec<&str> {
    query
        .lines()
        .filter_map(|line| {
            let (_, tail) = line.split_once(": ")?;
            let (name, state) = tail.split_once(": ")?;
            (state.ends_with("currently displaying: color: 000000")
                && !name.is_empty()
                && !name.contains(',')
                && !name.starts_with('-'))
            .then_some(name)
        })
        .collect()
}

/// Called off the UI thread after a Wayland display change. Preserve existing
/// per-monitor images and avoid replaying the wallpaper transition.
pub fn restore_missing_backgrounds(expected: usize) {
    if WallpaperEngine::detect() != WallpaperEngine::Awww {
        return;
    }
    restore_background(None, expected);
    if std::env::var_os("CONCHY_SOCKET").is_some() {
        restore_background(Some("overview"), expected);
    }
}

fn restore_background(ns: Option<&str>, expected: usize) {
    let command = |verb: &str| {
        let mut cmd = Command::new("awww");
        cmd.arg(verb);
        if let Some(name) = ns {
            cmd.args(["-n", name]);
        }
        cmd
    };
    // Wayland clients can receive the same output announcement at
    // different times. Allow a short grace period for all surfaces.
    let Some(query) = [0, 150, 350, 700].into_iter().find_map(|ms| {
        if ms > 0 {
            thread::sleep(std::time::Duration::from_millis(ms));
        }
        let result = command("query").output().ok()?;
        (result.status.success()
            && String::from_utf8_lossy(&result.stdout).lines().count() >= expected)
            .then_some(result)
    }) else {
        return;
    };
    let query = String::from_utf8_lossy(&query.stdout);
    let outputs = blank_outputs(&query);
    if outputs.is_empty() {
        return;
    }
    let path = parse_query(&query).or_else(|| {
        if ns.is_some() {
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(|dir| PathBuf::from(dir).join("conchy-overview.png"))
        } else {
            load_current()
        }
    });
    if let Some(path) = path.filter(|p| p.is_file())
        && !command("img")
            .args(["-o", &outputs.join(","), "-t", "none"])
            .arg(path)
            .status()
            .is_ok_and(|s| s.success())
    {
        warn!("Failed to restore wallpaper on {outputs:?}");
    }
}

#[test]
fn single_recreated_output_needs_saved_wallpaper() {
    let query = ": eDP-1: 1560x1040, scale: 2, currently displaying: color: 000000\n";
    assert_eq!(blank_outputs(query), ["eDP-1"]);
    assert!(parse_query(query).is_none());
}

#[test]
fn hotplug_preserves_existing_images() {
    let query = ": eDP-1: 1560x1040, currently displaying: image: /a.png\n: HDMI-A-1: 1920x1080, currently displaying: color: 000000\noverview: DP-1: 1920x1080, currently displaying: color: ff00ff";
    assert_eq!(blank_outputs(query), ["HDMI-A-1"]);
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_query_requires_an_existing_absolute_source() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("Sunset 01.png");
        std::fs::write(&image, []).unwrap();
        let output = format!("{}\n", image.display());
        assert_eq!(parse_native_query(output.as_bytes()), Some(image));
        assert_eq!(parse_native_query(b"Cargo.toml\n"), None);
        assert_eq!(parse_native_query(b""), None);
        assert_eq!(parse_native_query(b"/missing/wallpaper.webp\n"), None);
    }

    #[test]
    fn motion_is_explicit_and_paths_stay_one_argument() {
        let path = Path::new("/pictures/Still life.webp");
        let animated = native_set(path, true);
        let still = native_set(path, false);
        assert_eq!(animated.get_program(), "conchy-wallpaper");
        assert_eq!(
            animated.get_args().collect::<Vec<_>>(),
            ["set", "/pictures/Still life.webp", "--motion"]
        );
        assert_eq!(
            still.get_args().collect::<Vec<_>>(),
            ["set", "/pictures/Still life.webp"]
        );
    }

    #[test]
    fn engine_selection_respects_running_sessions() {
        use WallpaperEngine::{Awww, Conchy};
        let both = |_: &str| true;
        let neither = |_: &str| false;
        assert_eq!(WallpaperEngine::select(|p| p == "awww", both), Awww);
        assert_eq!(WallpaperEngine::select(both, |p| p == "awww"), Awww);
        assert_eq!(WallpaperEngine::select(both, neither), Conchy);
        assert_eq!(WallpaperEngine::select(both, both), Conchy);
    }

    #[test]
    fn query_picks_the_image_path() {
        let exe = std::env::current_exe().unwrap();
        let line = format!(
            ": eDP-1: 1920x1080, scale: 1, currently displaying: image: {}",
            exe.display()
        );
        assert_eq!(parse_query(&line), Some(exe));
    }

    #[test]
    fn query_ignores_color_fills_and_missing_files() {
        assert_eq!(
            parse_query(": DP-1: 2560x1440, scale: 1, currently displaying: color: 000000"),
            None
        );
        assert_eq!(
            parse_query(": DP-1: 1x1, scale: 1, currently displaying: image: /nope/x.png"),
            None
        );
        assert_eq!(parse_query(""), None);
    }
}
