//! Niri compositor backend.
//!
//! This module provides integration with the Niri compositor via its IPC socket.
//! Uses the niri-ipc crate for protocol types and the EventStreamState tracker
//! for maintaining compositor state from the event stream.

use std::{
    collections::HashMap,
    env,
    io::{BufRead, BufReader, Write as _},
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use conchy_ipc::{
    Action, Event, Reply, Request, Response, WorkspaceReferenceArg,
    state::{EventStreamState, EventStreamStatePart},
};
use futures_signals::signal::Mutable;
use itertools::Itertools;
use tracing::debug;

use crate::lifecycle::RunToken;

use super::types::{ActiveWindow, CompositorCommand, CompositorState, Monitor, Window, Workspace};

/// Check if Conchy WM / Niri is available (running).
pub fn is_available() -> bool {
    env::var_os("CONCHY_SOCKET")
        .or_else(|| env::var_os("NIRI_SOCKET"))
        .or_else(|| env::var_os("NIRI_SOCKET_PATH"))
        .is_some()
}

/// Execute a compositor command synchronously via Conchy WM / Niri IPC.
pub fn execute_command(cmd: CompositorCommand) -> Result<()> {
    let action = match cmd {
        CompositorCommand::FocusWorkspace(id) => {
            let id = u64::try_from(id)
                .map_err(|_| anyhow!("Workspace ID {} is out of range for Conchy backend", id))?;
            Action::FocusWorkspace {
                reference: WorkspaceReferenceArg::Id(id),
            }
        }
        CompositorCommand::FocusSpecialWorkspace(_) => {
            anyhow::bail!("Special workspaces not supported in Conchy backend");
        }
        CompositorCommand::ToggleSpecialWorkspace(_) => {
            anyhow::bail!("Special workspaces not supported in Conchy backend");
        }
        CompositorCommand::FocusMonitor(_) => {
            anyhow::bail!("FocusMonitor by ID not supported in Conchy backend");
        }
        CompositorCommand::ScrollWorkspace(dir) => {
            if dir > 0 {
                Action::FocusWorkspaceUp {}
            } else {
                Action::FocusWorkspaceDown {}
            }
        }
        CompositorCommand::NextKeyboardLayout => Action::SwitchLayout {
            layout: conchy_ipc::LayoutSwitchTarget::Next,
        },
        CompositorCommand::FocusWindow(id) => {
            let id: u64 = id
                .parse()
                .map_err(|_| anyhow!("Invalid window id '{}' for Conchy backend", id))?;
            Action::FocusWindow { id }
        }
        CompositorCommand::CloseWindow(id) => {
            let id: u64 = id
                .parse()
                .map_err(|_| anyhow!("Invalid window id '{}' for Conchy backend", id))?;
            Action::CloseWindow { id: Some(id) }
        }
        CompositorCommand::ToggleMinimizeWindow(id) => {
            let id =
                if let Some(id_str) = id {
                    Some(id_str.parse().map_err(|_| {
                        anyhow!("Invalid window id '{}' for Conchy backend", id_str)
                    })?)
                } else {
                    None
                };
            Action::ToggleWindowMinimized { id }
        }
        CompositorCommand::ToggleOverview => Action::ToggleOverview {},
        CompositorCommand::SetOutputMode {
            output,
            width,
            height,
            refresh_rate,
        } => {
            let mode = conchy_ipc::ModeToSet::Specific(conchy_ipc::ConfiguredMode {
                width,
                height,
                refresh: Some(refresh_rate),
            });
            return send_output_action(output, conchy_ipc::OutputAction::Mode { mode });
        }
        CompositorCommand::SetOutputScale { output, scale } => {
            let scale = conchy_ipc::ScaleToSet::Specific(scale);
            return send_output_action(output, conchy_ipc::OutputAction::Scale { scale });
        }
        CompositorCommand::SetOutputTransform { output, transform } => {
            let t = match transform {
                1 => conchy_ipc::Transform::_90,
                2 => conchy_ipc::Transform::_180,
                3 => conchy_ipc::Transform::_270,
                _ => conchy_ipc::Transform::Normal,
            };
            return send_output_action(
                output,
                conchy_ipc::OutputAction::Transform { transform: t },
            );
        }
        CompositorCommand::SetOutputPosition { output, x, y } => {
            let position =
                conchy_ipc::PositionToSet::Specific(conchy_ipc::ConfiguredPosition { x, y });
            return send_output_action(output, conchy_ipc::OutputAction::Position { position });
        }
        CompositorCommand::SetOutputVrr { output, enabled } => {
            let vrr = conchy_ipc::VrrToSet {
                vrr: enabled,
                on_demand: false,
            };
            return send_output_action(output, conchy_ipc::OutputAction::Vrr { vrr });
        }
        CompositorCommand::SetOutputPower { output, on } => {
            let action = if on {
                conchy_ipc::OutputAction::On
            } else {
                conchy_ipc::OutputAction::Off
            };
            return send_output_action(output, action);
        }
        CompositorCommand::ApplyOutput(config) => {
            return super::outputs::apply_conchy(&config);
        }
        CompositorCommand::Custom(action, args) => {
            if action == "spawn" {
                Action::Spawn {
                    command: vec![args],
                }
            } else {
                anyhow::bail!("Unknown custom dispatch: {}", action);
            }
        }
    };

    send_action(action)
}

/// The snapshot and live updates share both the socket and its buffered bytes.
struct Subscription {
    reader: BufReader<UnixStream>,
    state: EventStreamState,
    line: Vec<u8>,
}

impl Subscription {
    fn open() -> Result<Self> {
        Self::connect_with(connect, env::var_os("CONCHY_SOCKET").is_some())
    }

    fn connect_with(mut dial: impl FnMut() -> Result<UnixStream>, counted: bool) -> Result<Self> {
        if counted {
            let (mut stream, reply) = Self::request(dial()?, Request::EventStreamWithSnapshot)?;
            match reply {
                Ok(Response::EventStreamReady { initial_events }) => {
                    for _ in 0..initial_events {
                        stream.read_event()?;
                    }
                    stream.reader.get_ref().set_read_timeout(None)?;
                    return Ok(stream);
                }
                // An older Conchy WM rejects unknown requests. Reopen for the legacy stream.
                Err(err) => debug!("Using legacy EventStream: {err}"),
                Ok(other) => anyhow::bail!("unexpected snapshot reply: {other:?}"),
            }
        }

        let (mut stream, reply) = Self::request(dial()?, Request::EventStream)?;
        match reply {
            Ok(Response::Handled) => stream.read_legacy_snapshot(Duration::from_millis(500))?,
            Ok(other) => anyhow::bail!("unexpected EventStream reply: {other:?}"),
            Err(err) => anyhow::bail!("Niri refused EventStream: {err}"),
        }
        Ok(stream)
    }

    fn request(mut socket: UnixStream, request: Request) -> Result<(Self, Reply)> {
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        writeln!(socket, "{}", serde_json::to_string(&request)?)?;
        socket.shutdown(std::net::Shutdown::Write).ok();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let reply = serde_json::from_str(&line).context("Failed to parse handshake")?;
        Ok((
            Self {
                reader,
                state: EventStreamState::default(),
                line: Vec::new(),
            },
            reply,
        ))
    }

    // Older servers have no snapshot boundary. Use one budget for the whole
    // burst so a steady stream cannot keep the desktop from starting.
    fn read_legacy_snapshot(&mut self, budget: Duration) -> Result<()> {
        let deadline = Instant::now() + budget;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            if left.is_zero() {
                break;
            }
            self.reader.get_ref().set_read_timeout(Some(left))?;
            if let Err(err) = self.read_event() {
                if err.downcast_ref::<std::io::Error>().is_some_and(|e| {
                    matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    )
                }) {
                    break;
                }
                return Err(err);
            }
        }
        self.reader.get_ref().set_read_timeout(None)?;
        Ok(())
    }

    // read_until retains a partial line across the legacy timeout, even if it
    // falls in the middle of a UTF-8 character.
    fn read_event(&mut self) -> Result<bool> {
        if self.reader.read_until(b'\n', &mut self.line)? == 0 || !self.line.ends_with(b"\n") {
            anyhow::bail!("Niri event stream closed");
        }
        let parsed = serde_json::from_slice::<Event>(&self.line);
        self.line.clear();
        let event = match parsed {
            Ok(event) => event,
            Err(e) if e.to_string().starts_with("unknown variant") => {
                debug!("Skipping unknown Niri event (IPC version mismatch): {e}");
                return Ok(false);
            }
            Err(e) => anyhow::bail!("unreadable Niri event, resyncing: {e}"),
        };
        // The tracker panics on closing a window it never saw; resync instead.
        if let Event::WindowClosed { id } = &event
            && !self.state.windows.windows.contains_key(id)
        {
            anyhow::bail!("Niri closed unknown window {id}, resyncing");
        }
        self.state.apply(event);
        Ok(true)
    }
}

/// Read a one-off snapshot for explicit refreshes.
pub fn fetch_full_state() -> Result<CompositorState> {
    Ok(map_state(&Subscription::open()?.state))
}

/// Publish one complete snapshot and hand the same subscription to the listener.
pub(super) async fn subscribe(token: RunToken) -> Result<Mutable<CompositorState>> {
    let stream = tokio::task::spawn_blocking(Subscription::open).await??;
    let data = Mutable::new(map_state(&stream.state));
    listen(data.clone(), token, Some(stream));
    Ok(data)
}

/// Follow the compositor from a new connection, resyncing on every retry.
pub fn start_listener(data: Mutable<CompositorState>, token: RunToken) {
    listen(data, token, None);
}

fn listen(data: Mutable<CompositorState>, token: RunToken, mut initial: Option<Subscription>) {
    token.supervise_blocking("Niri", move |token| {
        let mut stream = match initial.take() {
            Some(stream) => stream,
            None => {
                let stream = Subscription::open()?;
                data.set_neq(map_state(&stream.state));
                stream
            }
        };
        token.active();
        loop {
            if stream.read_event()? {
                data.set_neq(map_state(&stream.state));
            }
        }
    });
}

/// Connect to the Conchy WM / Niri IPC socket.
fn connect() -> Result<UnixStream> {
    let socket_path = env::var_os("CONCHY_SOCKET")
        .or_else(|| env::var_os("NIRI_SOCKET"))
        .or_else(|| env::var_os("NIRI_SOCKET_PATH"))
        .ok_or_else(|| {
            anyhow!("CONCHY_SOCKET, NIRI_SOCKET or NIRI_SOCKET_PATH environment variable not set")
        })?;

    UnixStream::connect(socket_path).context("Failed to connect to Conchy WM socket")
}

/// Send a request to Conchy WM / Niri and read the reply.
fn send_request(request: Request) -> Result<Reply> {
    let mut stream = connect()?;

    let mut json = serde_json::to_string(&request)?;
    json.push('\n');
    stream.write_all(json.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut response_line = String::new();
    reader.read_line(&mut response_line)?;

    let reply: Reply = serde_json::from_str(&response_line)?;
    Ok(reply)
}

/// Every output with its modes, as the compositor reports them.
pub fn fetch_outputs() -> Result<HashMap<String, conchy_ipc::Output>> {
    match send_request(Request::Outputs)?.map_err(|e| anyhow!("Conchy WM error: {}", e))? {
        conchy_ipc::Response::Outputs(outputs) => Ok(outputs),
        other => Err(anyhow!("unexpected reply to Outputs: {other:?}")),
    }
}

/// Send a single action to Conchy WM / Niri and read the reply.
fn send_action(action: Action) -> Result<()> {
    send_request(Request::Action(action))?
        .map_err(|e| anyhow!("Conchy WM error: {}", e))
        .map(|_| ())
}

/// Send an output configuration action to Conchy WM.
pub fn send_output_action(output: String, action: conchy_ipc::OutputAction) -> Result<()> {
    send_request(Request::Output { output, action })?
        .map_err(|e| anyhow!("Conchy WM error: {}", e))
        .map(|_| ())
}

/// Map niri's internal EventStreamState to our generic CompositorState.
fn map_state(niri: &EventStreamState) -> CompositorState {
    // Build a map of output name -> active workspace id
    let output_to_active_ws: HashMap<_, _> = niri
        .workspaces
        .workspaces
        .values()
        .filter_map(|ws| {
            if let Some(out) = &ws.output
                && ws.is_active
            {
                Some((out.clone(), ws.id as i32))
            } else {
                None
            }
        })
        .collect();

    // Sort outputs for stable monitor IDs (matches niri's internal ordering)
    let outputs: Vec<_> = output_to_active_ws.keys().sorted_unstable().collect();

    let mut workspaces: Vec<Workspace> = niri
        .workspaces
        .workspaces
        .values()
        .sorted_by_key(|w| w.idx)
        .map(|w| Workspace {
            id: w.id as i32,
            index: w.idx as i32,
            name: w.name.clone().unwrap_or_else(|| w.idx.to_string()),
            monitor: w.output.clone().unwrap_or_default(),
            monitor_id: w.output.as_ref().map(|wo| {
                outputs
                    .iter()
                    .position(|o| *o == wo)
                    .map_or(-1, |i| i as i32) as i128
            }),
            windows: 0,
            is_special: false,
            has_urgent: w.is_urgent,
        })
        .collect();

    // Window counts per workspace; older niri reports urgency on windows only.
    for win in niri.windows.windows.values() {
        if let Some(ws_id) = win.workspace_id
            && let Some(ws) = niri.workspaces.workspaces.get(&ws_id)
            && let Some(generic_ws) = workspaces.iter_mut().find(|w| w.id == ws.id as i32)
        {
            generic_ws.windows += 1;
            generic_ws.has_urgent |= win.is_urgent;
        }
    }

    // Build monitors
    let monitors: Vec<Monitor> = output_to_active_ws
        .iter()
        .map(|(name, active_ws_id)| Monitor {
            id: outputs
                .iter()
                .position(|o| *o == name)
                .map_or(-1, |i| i as i128),
            name: name.clone(),
            active_workspace_id: *active_ws_id,
            special_workspace_id: -1,
            ..Default::default()
        })
        .collect();

    let active_workspace_id = niri
        .workspaces
        .workspaces
        .values()
        .find(|w| w.is_focused)
        .map(|w| w.id as i32);

    let active_window = niri
        .windows
        .windows
        .values()
        .find(|w| w.is_focused)
        .map(|w| ActiveWindow {
            title: w.title.clone().unwrap_or_default(),
            class: w.app_id.clone().unwrap_or_default(),
            address: w.id.to_string(),
        });

    let keyboard_layout = niri.keyboard_layouts.keyboard_layouts.as_ref().map_or_else(
        || "Unknown".to_string(),
        |k| {
            k.names
                .get(k.current_idx as usize)
                .cloned()
                .unwrap_or_else(|| "Unknown".to_string())
        },
    );

    let windows: Vec<Window> = niri
        .windows
        .windows
        .values()
        .map(|w| Window {
            id: w.id.to_string(),
            app_id: w.app_id.clone().unwrap_or_default(),
            title: w.title.clone().unwrap_or_default(),
            monitor: w
                .workspace_id
                .and_then(|ws_id| niri.workspaces.workspaces.get(&ws_id))
                .and_then(|ws| ws.output.clone())
                .unwrap_or_default(),
            workspace_id: w.workspace_id.unwrap_or(0) as i32,
            is_focused: w.is_focused,
            is_minimized: w.is_minimized,
            is_urgent: w.is_urgent,
            pid: w.pid.and_then(|pid| u32::try_from(pid).ok()),
            geometry: None,
        })
        .collect();

    CompositorState {
        workspaces,
        monitors,
        active_workspace_id,
        active_window,
        windows,
        keyboard_layout,
        submap: None,
    }
}

#[cfg(test)]
mod event_parse_tests {
    use super::*;

    #[test]
    fn unknown_event_type_is_recognised() {
        let err = serde_json::from_str::<Event>(r#"{"SomethingNew":{"x":1}}"#).unwrap_err();
        assert!(err.to_string().starts_with("unknown variant"), "{err}");
        // A known event with a broken payload is not an "unknown variant".
        let err = serde_json::from_str::<Event>(r#"{"WindowClosed":{"id":"x"}}"#).unwrap_err();
        assert!(!err.to_string().starts_with("unknown variant"), "{err}");
    }
}

#[cfg(test)]
mod subscription_tests {
    use super::*;
    use std::io::Read;

    fn socket_with(bytes: &[u8]) -> (UnixStream, UnixStream) {
        let (client, mut server) = UnixStream::pair().unwrap();
        server.write_all(bytes).unwrap();
        (client, server)
    }

    fn assert_request(mut server: UnixStream, expected: &str) {
        let mut request = String::new();
        server.read_to_string(&mut request).unwrap();
        assert_eq!(request, format!("\"{expected}\"\n"));
    }

    #[test]
    fn snapshot_ends_before_buffered_live_events() {
        let (client, server) = socket_with(
            br#"{"Ok":{"EventStreamReady":{"initial_events":3}}}
{"WorkspacesChanged":{"workspaces":[]}}
{"FutureEvent":{}}
{"WindowsChanged":{"windows":[]}}
{"KeyboardLayoutsChanged":{"keyboard_layouts":{"names":["English","German"],"current_idx":0}}}
{"KeyboardLayoutSwitched":{"idx":1}}
"#,
        );
        let mut socket = Some(client);
        let mut stream = Subscription::connect_with(|| Ok(socket.take().unwrap()), true).unwrap();
        assert_request(server, "EventStreamWithSnapshot");
        assert_eq!(stream.reader.get_ref().read_timeout().unwrap(), None);
        assert_eq!(map_state(&stream.state).keyboard_layout, "Unknown");
        assert!(stream.read_event().unwrap());
        assert_eq!(map_state(&stream.state).keyboard_layout, "English");
        assert!(stream.read_event().unwrap());
        assert_eq!(map_state(&stream.state).keyboard_layout, "German");
        assert!(stream.read_event().is_err());
    }

    #[test]
    fn incomplete_snapshot_is_not_published() {
        let (client, server) = socket_with(
            br#"{"Ok":{"EventStreamReady":{"initial_events":2}}}
{"WorkspacesChanged":{"workspaces":[]}}
"#,
        );
        server.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(Subscription::connect_with(|| Ok(client.try_clone()?), true).is_err());
    }

    #[test]
    fn rejected_extension_retries_with_legacy_request() {
        let (first, extension) = socket_with(b"{\"Err\":\"unknown request\"}\n");
        let (second, legacy) = socket_with(
            br#"{"Ok":"Handled"}
{"KeyboardLayoutsChanged":{"keyboard_layouts":{"names":["English"],"current_idx":0}}}
"#,
        );
        let mut sockets = [first, second].into_iter();
        let stream = Subscription::connect_with(|| Ok(sockets.next().unwrap()), true).unwrap();
        assert_eq!(map_state(&stream.state).keyboard_layout, "English");
        assert_request(extension, "EventStreamWithSnapshot");
        assert_request(legacy, "EventStream");
    }

    #[test]
    fn legacy_timeout_keeps_partial_event_for_listener() {
        let (client, mut server) = socket_with(b"{\"Ok\":\"Handled\"}\n{\"ConfigLo");
        let (mut stream, _) = Subscription::request(client, Request::EventStream).unwrap();
        stream
            .read_legacy_snapshot(Duration::from_millis(10))
            .unwrap();
        assert_eq!(stream.reader.get_ref().read_timeout().unwrap(), None);
        server.write_all(b"aded\":{\"failed\":true}}\n").unwrap();
        assert!(stream.read_event().unwrap());
        assert!(stream.state.config.failed);
    }
}
