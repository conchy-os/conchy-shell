//! Wallpaper service with pluggable engine support.
//!
//! Manages wallpaper setting via external tools: `awww`, or `hyprpaper` when
//! only it is installed and the shell is built with the `hyprland` feature. Starts the daemon on startup and provides commands to
//! set wallpapers.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use tracing::{debug, warn};

use crate::jobs::JobQueue;
use crate::lifecycle::{Lifecycle, ManagedService, RunToken};

#[cfg(feature = "hyprland")]
mod hyprpaper;

/// Supported wallpaper engines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WallpaperEngine {
    #[default]
    Awww,
    /// Built only with the `hyprland` cargo feature: hyprpaper is driven
    /// through `hyprctl`.
    #[cfg(feature = "hyprland")]
    Hyprpaper,
}

impl WallpaperEngine {
    /// The engine this machine has: awww if installed, else hyprpaper (with
    /// the `hyprland` feature).
    pub fn detect() -> Self {
        #[cfg(feature = "hyprland")]
        if !in_path("awww") && in_path("hyprpaper") {
            return Self::Hyprpaper;
        }
        Self::Awww
    }

    /// The engine's program name, for the services page.
    pub fn name(self) -> &'static str {
        match self {
            Self::Awww => "awww",
            #[cfg(feature = "hyprland")]
            Self::Hyprpaper => "hyprpaper",
        }
    }
}

#[cfg(feature = "hyprland")]
fn in_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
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
    SetWallpaper(PathBuf),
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
        match command {
            WallpaperCommand::SetWallpaper(path) => {
                let shown = path.clone();
                let engine = self.data.lock_ref().engine;
                tokio::task::spawn_blocking(move || match engine {
                    WallpaperEngine::Awww => set_wallpaper_awww(&shown),
                    #[cfg(feature = "hyprland")]
                    WallpaperEngine::Hyprpaper => hyprpaper::set_wallpaper(&shown),
                })
                .await??;
                save_current(&path);
                self.data.lock_mut().current = Some(path);
            }
        }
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

    /// Stopping only detaches the shell: `awww-daemon` is an external process
    /// and keeps the current wallpaper up.
    fn start(&self) {
        let token = self.lifecycle.begin();
        let engine = WallpaperEngine::detect();
        self.data.lock_mut().engine = engine;

        let subscriber = self.clone();
        self.jobs.run(token.clone(), move |command| {
            let subscriber = subscriber.clone();
            async move { subscriber.execute(command).await }
        });

        match engine {
            WallpaperEngine::Awww => start_daemon(token),
            #[cfg(feature = "hyprland")]
            WallpaperEngine::Hyprpaper => hyprpaper::start(token),
        }
    }
}

/// Start the awww daemon if it's not already running.
fn start_daemon(token: RunToken) {
    thread::spawn(move || {
        // Check if awww is already running
        let running = Command::new("awww")
            .arg("query")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);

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
        if initial.is_some() {
            daemon.arg("--no-cache");
        }
        match daemon.spawn() {
            Ok(_) => {
                debug!("awww daemon started");
                // Wait for the socket and the first output before restoring a static image.
                for _ in 0..40 {
                    thread::sleep(std::time::Duration::from_millis(100));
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
                            show_login_backdrop();
                            if let Err(err) = set_wallpaper_awww(path) {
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

/// Bridge the separate greetd and user compositors with the same blurred
/// public wallpaper. No private wallpaper is exposed to the greeter.
fn show_login_backdrop() {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };
    let path = PathBuf::from(dir).join("conchy-login-blur.png");
    let Ok(img) = image::open("/usr/share/backgrounds/conchy/Vigil.png") else {
        return;
    };
    let blur = img.thumbnail(480, 300).blur(5.).brighten(-24);
    if blur.save(&path).is_ok() {
        let _ = Command::new("awww")
            .arg("img")
            .arg(&path)
            .args(["--transition-type", "none"])
            .status();
        let _ = std::fs::remove_file(path);
    }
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
    overview_background(path);
    Ok(())
}

/// The wallpaper that is up right now: what the awww daemon reports, else the
/// last one this shell set (awww forgets it when the daemon restarts).
///
/// Blocks on a subprocess; call it off the UI thread.
pub fn current_wallpaper() -> Option<PathBuf> {
    let queried = match WallpaperEngine::detect() {
        #[cfg(feature = "hyprland")]
        WallpaperEngine::Awww => query_awww().or_else(hyprpaper::query),
        #[cfg(not(feature = "hyprland"))]
        WallpaperEngine::Awww => query_awww(),
        #[cfg(feature = "hyprland")]
        WallpaperEngine::Hyprpaper => hyprpaper::query().or_else(query_awww),
    };
    queried.or_else(load_current)
}

fn query_awww() -> Option<PathBuf> {
    let output = Command::new("awww").arg("query").output().ok()?;
    if !output.status.success() {
        return None;
    }
    parse_query(&String::from_utf8_lossy(&output.stdout))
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
