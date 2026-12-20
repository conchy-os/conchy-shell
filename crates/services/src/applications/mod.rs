//! Applications service for managing installed desktop applications.
//!
//! This module provides functionality for scanning and launching desktop
//! applications from standard XDG directories.

pub mod icons;

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

use futures_signals::signal::{Mutable, MutableSignal};
use inotify::{Inotify, WatchMask};
use tokio::sync::mpsc;
use tracing::{debug, error, warn};

/// Represents a desktop application entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Application {
    /// Application name.
    pub name: String,
    /// Exec command.
    pub exec: String,
    /// Whether the app requires a terminal emulator.
    pub terminal: bool,
    /// Icon name or path.
    pub icon: Option<String>,
    /// Resolved icon filesystem path (for rendering).
    pub icon_path: Option<PathBuf>,
    /// Description or comment.
    pub description: Option<String>,
    /// Path to the desktop file.
    pub desktop_file: PathBuf,
    /// The `StartupWMClass` desktop-entry key, when present. Used to
    /// reliably match a running window's app_id/class back to this entry.
    pub startup_wm_class: Option<String>,
}

impl Application {
    /// Launch the application.
    pub fn launch(&self, preferred_terminal: &str) {
        let Some(argv) = self.launch_args() else {
            warn!("Invalid desktop entry Exec for {}", self.name);
            return;
        };
        debug!("Launching application: {}", self.name);
        let result = if self.terminal {
            crate::spawn_terminal(preferred_terminal, &argv)
        } else {
            let mut command = Command::new(&argv[0]);
            command.args(&argv[1..]);
            crate::spawn_reaped(command, self.name.clone())
        };
        if let Err(err) = result {
            error!("Failed to launch {}: {err}", self.name);
        }
    }

    /// Expand desktop-entry field codes after splitting the command. No shell
    /// interprets the result, so values such as names containing spaces or
    /// shell metacharacters remain single arguments.
    fn launch_args(&self) -> Option<Vec<String>> {
        let mut argv = Vec::new();
        for token in shlex::split(&self.exec)? {
            if token == "%i" {
                if let Some(icon) = &self.icon {
                    argv.extend(["--icon".to_string(), icon.clone()]);
                }
                continue;
            }
            let mut expanded = String::new();
            let mut chars = token.chars();
            while let Some(c) = chars.next() {
                if c != '%' {
                    expanded.push(c);
                    continue;
                }
                match chars.next() {
                    Some('%') => expanded.push('%'),
                    Some('c') => expanded.push_str(&self.name),
                    Some('k') => expanded.push_str(&self.desktop_file.to_string_lossy()),
                    Some('f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'i' | 'v' | 'm') => {}
                    Some(other) => {
                        expanded.push('%');
                        expanded.push(other);
                    }
                    None => expanded.push('%'),
                }
            }
            if !expanded.is_empty() || token.is_empty() {
                argv.push(expanded);
            }
        }
        (!argv.is_empty() && !argv[0].is_empty()).then_some(argv)
    }

    /// Get the icon name for lookup (without path or extension).
    pub fn icon_name(&self) -> Option<&str> {
        self.icon.as_ref().map(|i| {
            // If it's a path, extract just the filename without extension
            if i.contains('/') {
                std::path::Path::new(i)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(i)
            } else {
                i.as_str()
            }
        })
    }
}

/// Service for managing installed applications.
#[derive(Debug, Clone)]
pub struct ApplicationsService {
    apps: Vec<Application>,
    revision: Mutable<u64>,
}

impl ApplicationsService {
    /// Create a new applications service by scanning for desktop entries.
    pub fn new() -> Self {
        let apps = scan_applications();
        debug!("Found {} applications", apps.len());
        Self {
            apps,
            revision: Mutable::new(0),
        }
    }

    /// Get all applications.
    pub fn all(&self) -> &[Application] {
        &self.apps
    }

    /// Signals that installed application entries have changed.
    pub fn subscribe(&self) -> MutableSignal<u64> {
        self.revision.signal()
    }

    /// Watch application directories and rescan in a background thread.
    pub fn watch_changes(&self) -> mpsc::Receiver<Vec<Application>> {
        watch_application_dirs(get_application_dirs())
    }

    /// Apply a background scan without notifying consumers when the catalog
    /// is unchanged.
    pub fn replace(&mut self, apps: Vec<Application>) {
        if self.apps != apps {
            self.apps = apps;
            self.revision.set(self.revision.get().wrapping_add(1));
            debug!("Refreshed applications, found {}", self.apps.len());
        }
    }

    /// Filter applications by search query.
    pub fn search(&self, query: &str) -> Vec<&Application> {
        self.search_indices(query)
            .into_iter()
            .map(|ix| &self.apps[ix])
            .collect()
    }

    /// Filter applications by search query, returning indices into
    /// [`Self::all`].
    ///
    /// Callers that need to hold matches across frames want this rather
    /// than [`Self::search`]: the indices are plain `usize`, so they can be
    /// stored without borrowing the service.
    pub fn search_indices(&self, query: &str) -> Vec<usize> {
        if query.is_empty() {
            return (0..self.apps.len()).collect();
        }

        let query_lower = query.to_lowercase();
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, app)| {
                app.name.to_lowercase().contains(&query_lower)
                    || app
                        .description
                        .as_ref()
                        .is_some_and(|d| d.to_lowercase().contains(&query_lower))
            })
            .map(|(ix, _)| ix)
            .collect()
    }

    /// Find an application by name (exact match, case-insensitive).
    pub fn find_by_name(&self, name: &str) -> Option<&Application> {
        let name_lower = name.to_lowercase();
        self.apps
            .iter()
            .find(|app| app.name.to_lowercase() == name_lower)
    }

    /// Rescan for applications.
    pub fn refresh(&mut self) {
        self.replace(scan_applications());
    }
}

impl Default for ApplicationsService {
    fn default() -> Self {
        Self::new()
    }
}

/// Scan for desktop applications in standard XDG directories.
fn scan_applications() -> Vec<Application> {
    scan_application_dirs(&get_application_dirs())
}

fn scan_application_dirs(dirs: &[PathBuf]) -> Vec<Application> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                // XDG directories are ordered from highest to lowest priority.
                // A user entry, including Hidden=true, masks the same desktop ID.
                if path.extension().map(|e| e == "desktop").unwrap_or(false)
                    && seen.insert(entry.file_name())
                    && let Some(app) = parse_desktop_file(&path)
                    // Older installations also have a Ghostty wrapper in XDG_DATA_HOME.
                    && !(entry.file_name() == "btop.desktop"
                        && (app.name.eq_ignore_ascii_case("btop++") || app.name.eq_ignore_ascii_case("btop")))
                {
                    apps.push(app);
                }
            }
        }
    }

    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.desktop_file.cmp(&b.desktop_file))
    });
    apps
}

fn watch_application_dirs(dirs: Vec<PathBuf>) -> mpsc::Receiver<Vec<Application>> {
    let (tx, rx) = mpsc::channel(1);
    thread::spawn(move || {
        if let Err(err) = watch_catalog(&dirs, &tx) {
            warn!("Application directory watcher stopped: {err:#}");
        }
    });
    rx
}

fn watch_catalog(dirs: &[PathBuf], tx: &mpsc::Sender<Vec<Application>>) -> anyhow::Result<()> {
    while !tx.is_closed() {
        // Reinstall watches after every event burst. In particular, a Flatpak
        // export directory may be created by the very first app installation;
        // watch its nearest existing ancestor until the directory exists.
        let mut inotify = Inotify::init()?;
        let mut watched = HashSet::new();
        let mut watch_count = 0;
        for dir in dirs {
            let Some(path) = dir.ancestors().find(|path| path.is_dir()) else {
                continue;
            };
            if watched.insert(path) {
                match inotify.watches().add(
                    path,
                    WatchMask::CREATE
                        | WatchMask::DELETE
                        | WatchMask::MOVED_FROM
                        | WatchMask::MOVED_TO
                        | WatchMask::CLOSE_WRITE
                        | WatchMask::ATTRIB
                        | WatchMask::MOVE_SELF
                        | WatchMask::DELETE_SELF,
                ) {
                    Ok(_) => watch_count += 1,
                    Err(err) => debug!("Can't watch {}: {err}", path.display()),
                }
            }
        }
        anyhow::ensure!(watch_count > 0, "No application directories to watch");

        // Watch first, then scan: an installation during the scan will
        // generate an event and be picked up on the next pass.
        if tx.blocking_send(scan_application_dirs(dirs)).is_err() {
            break;
        }
        let mut buffer = [0u8; 4096];
        inotify.read_events_blocking(&mut buffer)?;
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// Get XDG application directories in priority order.
pub(crate) fn get_application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    // User-specific directory (higher priority)
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(data_home).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }

    // System directories
    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS") {
        for dir in std::env::split_paths(&data_dirs) {
            dirs.push(dir.join("applications"));
        }
    } else {
        dirs.push(PathBuf::from("/usr/local/share/applications"));
        dirs.push(PathBuf::from("/usr/share/applications"));
    }

    dirs
}

/// Parse a desktop file and extract application information.
fn parse_desktop_file(path: &PathBuf) -> Option<Application> {
    let content = fs::read_to_string(path).ok()?;

    let mut name = None;
    let mut exec = None;
    let mut icon = None;
    let mut description = None;
    let mut startup_wm_class = None;
    let mut terminal = false;
    let mut no_display = false;
    let mut hidden = false;
    let mut in_desktop_entry = false;

    for line in content.lines() {
        let line = line.trim();

        if line.starts_with('[') {
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }

        if !in_desktop_entry {
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value.trim();

            match key {
                "Name" if name.is_none() => name = Some(value.to_string()),
                "Exec" => exec = Some(value.to_string()),
                "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
                "Icon" => icon = Some(value.to_string()),
                "Comment" if description.is_none() => description = Some(value.to_string()),
                "GenericName" if description.is_none() => description = Some(value.to_string()),
                "StartupWMClass" => startup_wm_class = Some(value.to_string()),
                "NoDisplay" => no_display = value == "true",
                "Hidden" => hidden = value == "true",
                _ => {}
            }
        }
    }

    // Skip hidden or no-display entries
    if no_display || hidden {
        return None;
    }

    let name = name?;
    let exec = exec?;

    let icon_path = icon.as_deref().and_then(icons::lookup_icon);

    Some(Application {
        name,
        exec,
        terminal,
        icon,
        icon_path,
        description,
        desktop_file: path.clone(),
        startup_wm_class,
    })
}

/// Match a window's `app_id`/class against the application catalog.
///
/// Tries an exact (case-insensitive) `StartupWMClass` match first, then
/// falls back to comparing against the `Exec` command's first whitespace-
/// separated token (its binary name), also case-insensitive. Finally, it
/// compares against the desktop-file filename and stem.
pub fn match_app_id<'a>(apps: &'a [Application], app_id: &str) -> Option<&'a Application> {
    let app_id_lower = app_id.to_lowercase();

    apps.iter()
        .find(|a| {
            a.startup_wm_class
                .as_deref()
                .is_some_and(|c| c.to_lowercase() == app_id_lower)
        })
        .or_else(|| {
            apps.iter().find(|a| {
                a.exec
                    .split_whitespace()
                    .next()
                    .map(|bin| bin.to_lowercase() == app_id_lower)
                    .unwrap_or(false)
            })
        })
        .or_else(|| {
            apps.iter().find(|a| {
                a.desktop_file
                    .file_name()
                    .and_then(|filename| filename.to_str())
                    .is_some_and(|filename| filename.to_lowercase() == app_id_lower)
                    || a.desktop_file
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .is_some_and(|stem| stem.to_lowercase() == app_id_lower)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, exec: &str, startup_wm_class: Option<&str>) -> Application {
        Application {
            name: name.to_string(),
            exec: exec.to_string(),
            terminal: false,
            icon: None,
            icon_path: None,
            description: None,
            desktop_file: PathBuf::from(format!("/usr/share/applications/{name}.desktop")),
            startup_wm_class: startup_wm_class.map(str::to_string),
        }
    }

    #[test]
    fn terminal_desktop_entry_preserves_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("btop.desktop");
        fs::write(
            &path,
            "[Desktop Entry]\nName=Process Viewer\nExec=btop --label \"with spaces\" %f %c %k %%f\nTerminal=true\n",
        )
        .unwrap();
        let app = parse_desktop_file(&path).unwrap();
        assert!(app.terminal);
        assert_eq!(
            app.launch_args().unwrap(),
            [
                "btop",
                "--label",
                "with spaces",
                "Process Viewer",
                path.to_str().unwrap(),
                "%f"
            ]
        );
    }

    #[test]
    fn desktop_entry_arguments_are_not_shell_commands() {
        let app = app(
            "Test",
            "test-app \"$(touch should-not-exist)\" ';' %u",
            None,
        );
        assert!(!app.terminal);
        assert_eq!(
            app.launch_args().unwrap(),
            ["test-app", "$(touch should-not-exist)", ";"]
        );
    }

    #[test]
    fn hide_stock_btop_and_legacy_ghostty_wrapper() {
        let dir = tempfile::tempdir().unwrap();
        for exec in ["btop", "ghostty -e btop"] {
            fs::write(
                dir.path().join("btop.desktop"),
                format!("[Desktop Entry]\nName=btop++\nExec={exec}\n"),
            )
            .unwrap();
            assert!(scan_application_dirs(&[dir.path().to_owned()]).is_empty());
        }
    }

    #[test]
    fn user_desktop_entries_mask_their_system_desktop_ids() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        let system = dir.path().join("system");
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&system).unwrap();
        fs::write(
            user.join("btop.desktop"),
            "[Desktop Entry]\nName=My btop\nExec=btop\nTerminal=true\n",
        )
        .unwrap();
        fs::write(
            system.join("btop.desktop"),
            "[Desktop Entry]\nName=btop\nExec=btop\nTerminal=false\n",
        )
        .unwrap();
        fs::write(
            user.join("hidden.desktop"),
            "[Desktop Entry]\nHidden=true\n",
        )
        .unwrap();
        fs::write(
            system.join("hidden.desktop"),
            "[Desktop Entry]\nName=Hidden application\nExec=hidden\n",
        )
        .unwrap();
        let apps = scan_application_dirs(&[user, system]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "My btop");
        assert!(apps[0].terminal);
    }

    #[tokio::test]
    async fn watches_first_export_directory_and_application_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let exports = tmp.path().join("flatpak/exports/share/applications");
        let mut catalog = watch_application_dirs(vec![exports.clone()]);
        // The thread watches before publishing the scan.
        assert!(
            tokio::time::timeout(Duration::from_secs(5), catalog.recv())
                .await
                .unwrap()
                .unwrap()
                .is_empty()
        );

        fs::create_dir_all(&exports).unwrap();
        let file = exports.join("steam.desktop");
        fs::write(&file, "[Desktop Entry]\nName=Steam\nExec=steam\n").unwrap();
        let apps = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let apps = catalog.recv().await.unwrap();
                if !apps.is_empty() {
                    break apps;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(apps[0].name, "Steam");

        fs::write(&file, "[Desktop Entry]\nName=Steam updated\nExec=steam\n").unwrap();
        let updated = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let apps = catalog.recv().await.unwrap();
                if apps.first().is_some_and(|app| app.name == "Steam updated") {
                    break apps;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(updated.len(), 1);

        fs::remove_file(file).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if catalog.recv().await.unwrap().is_empty() {
                    break;
                }
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn search_indices_agrees_with_search() {
        let mut firefox = app("Firefox", "firefox %u", None);
        firefox.description = Some("Web Browser".to_string());
        let service = ApplicationsService {
            apps: vec![
                firefox,
                app("Kitty", "kitty", None),
                app("GIMP", "gimp", None),
            ],
            revision: Mutable::new(0),
        };

        for query in ["", "fire", "FIRE", "web browser", "nope"] {
            let by_ref: Vec<&str> = service.search(query).iter().map(|a| &*a.name).collect();
            let by_index: Vec<&str> = service
                .search_indices(query)
                .into_iter()
                .map(|ix| &*service.all()[ix].name)
                .collect();
            assert_eq!(by_ref, by_index, "query {query:?}");
        }

        assert_eq!(service.search_indices(""), vec![0, 1, 2]);
        assert_eq!(service.search_indices("fire"), vec![0]);
        // Description is searched too, not just the name.
        assert_eq!(service.search_indices("browser"), vec![0]);
        assert!(service.search_indices("nope").is_empty());
    }

    #[test]
    fn matches_exact_startup_wm_class() {
        let apps = vec![app("Firefox", "firefox %u", Some("firefox"))];
        let matched = match_app_id(&apps, "firefox").unwrap();
        assert_eq!(matched.name, "Firefox");
    }

    #[test]
    fn startup_wm_class_match_is_case_insensitive() {
        let apps = vec![app("Firefox", "firefox %u", Some("Firefox"))];
        let matched = match_app_id(&apps, "firefox").unwrap();
        assert_eq!(matched.name, "Firefox");
    }

    #[test]
    fn falls_back_to_exec_basename_when_no_startup_wm_class() {
        let apps = vec![app("Kitty", "kitty", None)];
        let matched = match_app_id(&apps, "kitty").unwrap();
        assert_eq!(matched.name, "Kitty");
    }

    #[test]
    fn falls_back_to_desktop_filename_when_other_identifiers_do_not_match() {
        let mut helium = app("Helium Browser", "helium-browser --new-window", None);
        helium.desktop_file = PathBuf::from("/usr/share/applications/helium.desktop");
        let apps = vec![helium];
        let matched = match_app_id(&apps, "HELIUM").unwrap();
        assert_eq!(matched.name, "Helium Browser");
    }

    #[test]
    fn no_match_returns_none() {
        let apps = vec![app("Firefox", "firefox %u", Some("firefox"))];
        assert!(match_app_id(&apps, "totally-unrelated-app").is_none());
    }

    #[test]
    fn parses_startup_wm_class_from_desktop_file() {
        let dir = std::env::temp_dir().join(format!("gpuishell-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test-app.desktop");
        std::fs::write(
            &path,
            "[Desktop Entry]\nName=Test App\nExec=test-app\nStartupWMClass=test-app-wm\n",
        )
        .unwrap();

        let parsed = parse_desktop_file(&path).unwrap();
        assert_eq!(parsed.startup_wm_class.as_deref(), Some("test-app-wm"));

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
