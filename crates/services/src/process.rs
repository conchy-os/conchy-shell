//! Children the shell starts and never waits on.

use std::io::{self, IsTerminal};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;

/// Spawn `command` and reap it on a thread so it never lingers as a zombie.
pub fn spawn_reaped(mut command: Command, label: impl Into<String>) -> io::Result<()> {
    // A child reading the compositor's controlling terminal can stop the
    // entire session process group with SIGTTIN. The child needs its own
    // session; an interactive program receives a PTY from its terminal app.
    command.stdin(Stdio::null());
    if io::stdout().is_terminal() {
        command.stdout(Stdio::null());
    }
    if io::stderr().is_terminal() {
        command.stderr(Stdio::null());
    }
    // SAFETY: setsid is async-signal-safe and the new child is not a group
    // leader. No allocations or locks are taken in the child before exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = command.spawn()?;
    let label = label.into();
    thread::spawn(move || match child.wait() {
        Ok(status) if !status.success() => tracing::debug!("{label} exited with {status}"),
        Err(err) => tracing::warn!("Failed to reap {label}: {err}"),
        Ok(_) => {}
    });
    Ok(())
}

const TERMINALS: &[&str] = &[
    "ghostty",
    "kitty",
    "alacritty",
    "wezterm",
    "foot",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "xterm",
    "x-terminal-emulator",
];

fn terminal_command(terminal: &str, argv: &[String]) -> Command {
    let name = Path::new(terminal)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(terminal);
    let options: &[&str] = match name {
        "wezterm" => &["start", "--"],
        "kitty" | "gnome-terminal" => &["--"],
        "foot" => &[],
        "xfce4-terminal" => &["--execute"],
        _ => &["-e"],
    };
    let mut command = Command::new(terminal);
    command.args(options).args(argv);
    command
}

/// Run an argument vector in the configured terminal, falling back to an
/// installed terminal emulator. Never fall back to executing it without a PTY.
pub fn spawn_terminal(preferred: &str, argv: &[String]) -> io::Result<()> {
    let preferred = preferred.trim();
    let mut last_error = io::Error::new(io::ErrorKind::NotFound, "No terminal emulator found");
    for terminal in std::iter::once(preferred)
        .filter(|value| !value.is_empty())
        .chain(TERMINALS.iter().copied().filter(|name| *name != preferred))
    {
        match spawn_reaped(terminal_command(terminal, argv), terminal) {
            Ok(()) => return Ok(()),
            Err(err) => last_error = err,
        }
    }
    Err(last_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_command_preserves_argument_boundaries() {
        let argv = vec![
            "btop".into(),
            "argument with spaces".into(),
            "$literal".into(),
        ];
        let command = terminal_command("/usr/bin/ghostty", &argv);
        assert_eq!(command.get_program(), "/usr/bin/ghostty");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["-e", "btop", "argument with spaces", "$literal"]
        );
    }
}
