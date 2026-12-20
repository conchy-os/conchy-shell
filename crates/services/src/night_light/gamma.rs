//! Wayland `zwlr_gamma_control_manager_v1` backend for applying color-temperature
//! gamma LUTs across all active outputs, including hot-plugged monitors.

use std::ffi::CString;
use std::io::{Seek, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::io::RawFd;
use std::sync::mpsc;
use std::thread;

use anyhow::{Context, Result, anyhow};
use tracing::{debug, warn};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};

use super::solar::build_gamma_ramp;

/// Commands sent from [`super::NightLightSubscriber`] to the Wayland gamma thread.
#[derive(Debug, Clone, Copy)]
pub enum GammaMsg {
    /// Apply normalized RGB gains, or reset/release controls when `[1.0, 1.0, 1.0]`.
    SetGains([f64; 3]),
    /// Reset gamma and terminate the background thread.
    Shutdown,
}

/// Handle to the background `zwlr_gamma_control_manager_v1` Wayland worker.
pub struct GammaHandle {
    tx: mpsc::Sender<GammaMsg>,
    wake_write: OwnedFd,
    thread: Option<thread::JoinHandle<()>>,
}

impl GammaHandle {
    /// Connects to the Wayland compositor and binds `zwlr_gamma_control_manager_v1`.
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().context("failed to connect to Wayland")?;
        let (globals, mut queue) =
            registry_queue_init::<GammaState>(&conn).context("failed to read Wayland registry")?;
        let qh = queue.handle();

        let manager: ZwlrGammaControlManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .context("compositor does not advertise zwlr_gamma_control_manager_v1")?;

        let mut initial_outputs = Vec::new();
        globals.contents().with_list(|list| {
            for global in list {
                if global.interface == wl_output::WlOutput::interface().name {
                    let output: wl_output::WlOutput =
                        globals
                            .registry()
                            .bind(global.name, global.version.min(4), &qh, ());
                    initial_outputs.push((global.name, output));
                }
            }
        });

        let mut fds = [0 as RawFd; 2];
        // SAFETY: `fds` points to two writable RawFd slots; pipe2 creates cloexec/nonblock FDs.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
            return Err(std::io::Error::last_os_error()).context("pipe2 failed");
        }
        // SAFETY: `fds[0]` and `fds[1]` are freshly created valid pipe file descriptors.
        let wake_read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let wake_write = unsafe { OwnedFd::from_raw_fd(fds[1]) };

        let mut state = GammaState {
            qh,
            manager,
            outputs: initial_outputs
                .into_iter()
                .map(|(global_name, output)| OutputEntry {
                    global_name,
                    output,
                    control: None,
                    gamma_size: 0,
                    failed: false,
                    applied: None,
                })
                .collect(),
            target_gains: [1.0, 1.0, 1.0],
        };
        queue.roundtrip(&mut state)?;

        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("night-light-gamma".to_string())
            .spawn(move || run_loop(conn, queue, state, rx, wake_read))
            .context("failed to spawn night-light gamma thread")?;

        Ok(Self {
            tx,
            wake_write,
            thread: Some(thread),
        })
    }

    /// Sends new normalized RGB gains to the Wayland thread.
    pub fn set_gains(&self, gains: [f64; 3]) -> Result<()> {
        self.tx
            .send(GammaMsg::SetGains(gains))
            .map_err(|_| anyhow!("gamma worker channel closed"))?;
        self.wake();
        Ok(())
    }

    fn wake(&self) {
        let byte = [1u8];
        // SAFETY: `wake_write` is a valid non-blocking pipe FD owned by `self`.
        unsafe {
            libc::write(
                self.wake_write.as_raw_fd(),
                byte.as_ptr().cast(),
                byte.len(),
            );
        }
    }
}

impl Drop for GammaHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(GammaMsg::Shutdown);
        self.wake();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct OutputEntry {
    global_name: u32,
    output: wl_output::WlOutput,
    control: Option<ZwlrGammaControlV1>,
    gamma_size: u32,
    failed: bool,
    applied: Option<[f64; 3]>,
}

struct GammaState {
    qh: QueueHandle<Self>,
    manager: ZwlrGammaControlManagerV1,
    outputs: Vec<OutputEntry>,
    target_gains: [f64; 3],
}

impl GammaState {
    fn is_neutral(gains: [f64; 3]) -> bool {
        (gains[0] - 1.0).abs() < 1e-4
            && (gains[1] - 1.0).abs() < 1e-4
            && (gains[2] - 1.0).abs() < 1e-4
    }

    fn apply_all(&mut self) {
        if Self::is_neutral(self.target_gains) {
            for entry in &mut self.outputs {
                if let Some(ctrl) = entry.control.take() {
                    ctrl.destroy();
                }
                entry.gamma_size = 0;
                entry.failed = false;
                entry.applied = None;
            }
            return;
        }

        let target = self.target_gains;
        for entry in &mut self.outputs {
            if entry.failed {
                continue;
            }
            if entry.control.is_none() {
                let ctrl = self.manager.get_gamma_control(&entry.output, &self.qh, ());
                entry.control = Some(ctrl);
                entry.gamma_size = 0;
                entry.applied = None;
                continue;
            }
            if entry.gamma_size == 0 || entry.applied == Some(target) {
                continue;
            }
            if let Some(ctrl) = &entry.control {
                match upload_gamma(ctrl, entry.gamma_size as usize, target) {
                    Ok(()) => entry.applied = Some(target),
                    Err(err) => {
                        warn!("Failed to apply gamma ramp: {err:#}");
                        entry.failed = true;
                    }
                }
            }
        }
    }
}

fn upload_gamma(ctrl: &ZwlrGammaControlV1, size: usize, gains: [f64; 3]) -> Result<()> {
    let file = gamma_file(size, gains)?;
    ctrl.set_gamma(file.as_fd());
    Ok(())
}

fn gamma_file(size: usize, gains: [f64; 3]) -> Result<std::fs::File> {
    let ramp = build_gamma_ramp(size, gains);
    let bytes: Vec<u8> = ramp.iter().flat_map(|v| v.to_ne_bytes()).collect();
    let name = CString::new("conchy-night-light").unwrap();
    // SAFETY: `name` is a valid NUL-terminated CString.
    let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if raw_fd < 0 {
        return Err(std::io::Error::last_os_error()).context("memfd_create failed");
    }
    // SAFETY: `raw_fd` is a newly created valid FD.
    let mut file = unsafe { std::fs::File::from_raw_fd(raw_fd) };
    file.write_all(&bytes).context("write gamma LUT failed")?;
    // Wayland passes a duplicate descriptor sharing the sender's file offset.
    file.rewind().context("rewind gamma LUT")?;
    Ok(file)
}

#[test]
fn compositor_reads_all_three_channels_from_received_fd() {
    let gains = [1., 0.7, 0.3];
    let file = gamma_file(256, gains).unwrap();
    let mut receiver = file.try_clone().unwrap();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut receiver, &mut bytes).unwrap();
    assert_eq!(bytes.len(), 256 * 3 * 2);
    assert_eq!(
        bytes,
        build_gamma_ramp(256, gains)
            .into_iter()
            .flat_map(u16::to_ne_bytes)
            .collect::<Vec<_>>()
    );
}

fn drain_wake_pipe(fd: RawFd) {
    let mut buf = [0u8; 64];
    loop {
        // SAFETY: `fd` is a valid non-blocking pipe FD.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
    }
}

fn run_loop(
    conn: Connection,
    mut queue: wayland_client::EventQueue<GammaState>,
    mut state: GammaState,
    rx: mpsc::Receiver<GammaMsg>,
    wake_read: OwnedFd,
) {
    loop {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                GammaMsg::SetGains(gains) => {
                    state.target_gains = gains;
                    state.apply_all();
                }
                GammaMsg::Shutdown => {
                    state.target_gains = [1.0, 1.0, 1.0];
                    state.apply_all();
                    let _ = conn.flush();
                    return;
                }
            }
        }

        if let Err(err) = queue.dispatch_pending(&mut state) {
            debug!("Wayland gamma dispatch error: {err}");
            return;
        }
        if let Err(err) = conn.flush() {
            debug!("Wayland gamma flush error: {err}");
            return;
        }

        let read_guard = match conn.prepare_read() {
            Some(guard) => guard,
            None => continue,
        };
        let wl_fd = conn.as_fd().as_raw_fd();
        let mut fds = [
            libc::pollfd {
                fd: wl_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wake_read.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];

        // SAFETY: `fds` is a valid 2-element pollfd slice with live descriptors.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                drop(read_guard);
                continue;
            }
            drop(read_guard);
            debug!("Wayland gamma poll error: {err}");
            return;
        }

        if (fds[1].revents & libc::POLLIN) != 0 {
            drain_wake_pipe(wake_read.as_raw_fd());
        }
        if (fds[0].revents & libc::POLLIN) != 0 {
            if let Err(err) = read_guard.read() {
                debug!("Wayland gamma read error: {err}");
                return;
            }
        } else {
            drop(read_guard);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for GammaState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == wl_output::WlOutput::interface().name => {
                let output: wl_output::WlOutput = registry.bind(name, version.min(4), qh, ());
                state.outputs.push(OutputEntry {
                    global_name: name,
                    output,
                    control: None,
                    gamma_size: 0,
                    failed: false,
                    applied: None,
                });
                state.apply_all();
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(pos) = state.outputs.iter().position(|o| o.global_name == name) {
                    let mut removed = state.outputs.remove(pos);
                    if let Some(ctrl) = removed.control.take() {
                        ctrl.destroy();
                    }
                    removed.output.release();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for GammaState {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for GammaState {
    fn event(
        _: &mut Self,
        _: &ZwlrGammaControlManagerV1,
        _: <ZwlrGammaControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(GammaState, ZwlrGammaControlManagerV1, [
        0 => (ZwlrGammaControlV1, ()),
    ]);
}

impl Dispatch<ZwlrGammaControlV1, ()> for GammaState {
    fn event(
        state: &mut Self,
        proxy: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(entry) = state
            .outputs
            .iter_mut()
            .find(|e| e.control.as_ref() == Some(proxy))
        else {
            return;
        };
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => {
                entry.gamma_size = size;
                state.apply_all();
            }
            zwlr_gamma_control_v1::Event::Failed => {
                warn!("Compositor rejected gamma control for an output");
                entry.failed = true;
                if let Some(ctrl) = entry.control.take() {
                    ctrl.destroy();
                }
            }
            _ => {}
        }
    }
}
