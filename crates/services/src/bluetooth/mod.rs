//! Bluetooth service for device management via BlueZ.
//!
//! This module provides a reactive subscriber for monitoring and controlling
//! Bluetooth adapters and devices using BlueZ D-Bus interface.

mod agent;
mod dbus;
mod types;

pub use types::*;

use anyhow::Context as _;
use dbus::BluetoothDbus;
use futures_signals::signal::Mutable;
use futures_util::StreamExt;
use futures_util::stream::{BoxStream, select_all};
use inotify::{Inotify, WatchMask};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::task::AbortHandle;
use tracing::{debug, error};

use crate::lifecycle::{Lifecycle, ManagedService, RunToken};

/// Event-driven Bluetooth subscriber.
///
/// This subscriber monitors Bluetooth adapter and device state via BlueZ D-Bus
/// and provides reactive state updates through `futures_signals`.
#[derive(Debug, Clone, Default)]
pub struct BluetoothSubscriber {
    core: crate::ServiceCore<BluetoothData, BluetoothCommand>,
    /// Stops a discovery after 15s. Replaced by every discovery command, so
    /// a timer from an earlier scan cannot cut a newer one short.
    discovery_timer: Arc<Mutex<Option<AbortHandle>>>,
}

impl std::ops::Deref for BluetoothSubscriber {
    type Target = crate::ServiceCore<BluetoothData, BluetoothCommand>;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl BluetoothSubscriber {
    /// Create a new Bluetooth subscriber. Monitoring starts with
    /// [`ManagedService::start`].
    pub fn new() -> Self {
        Self::default()
    }

    async fn execute(&self, command: BluetoothCommand, token: &RunToken) -> anyhow::Result<()> {
        let conn = crate::bus::bluetooth().await?;
        let bluetooth = BluetoothDbus::new(&conn).await?;

        if matches!(
            command,
            BluetoothCommand::StartDiscovery | BluetoothCommand::StopDiscovery
        ) && let Some(timer) = self
            .discovery_timer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            timer.abort();
        }

        match command {
            BluetoothCommand::SetPowered(powered) => {
                debug!("Setting Bluetooth powered: {powered}");
                set_bluetooth_power(powered).await?;
            }
            BluetoothCommand::Toggle => {
                let current_active = bluetooth.state().await? == BluetoothState::Active;
                let target = !current_active;
                debug!("Toggling Bluetooth: {} -> {}", current_active, target);
                set_bluetooth_power(target).await?;
            }
            BluetoothCommand::SetDiscoverable(discoverable) => {
                debug!("Setting Bluetooth discoverable: {discoverable}");
                bluetooth.set_discoverable(discoverable).await?;
            }
            BluetoothCommand::SetTrusted(device_path, trusted) => {
                debug!("Setting Bluetooth device {device_path:?} trusted: {trusted}");
                bluetooth.set_trusted(&device_path, trusted).await?;
            }
            BluetoothCommand::StartDiscovery => {
                debug!("Starting Bluetooth discovery");
                if bluetooth.state().await? != BluetoothState::Active {
                    set_bluetooth_power(true).await?;
                }
                bluetooth.start_discovery().await?;

                // Auto-stop discovery after 15 seconds, unless the run ends first.
                let token = token.clone();
                let conn = conn.clone();
                let timer = tokio::spawn(async move {
                    token
                        .run_until_cancelled(async {
                            tokio::time::sleep(Duration::from_secs(15)).await;
                            if let Ok(bt) = BluetoothDbus::new(&conn).await {
                                let _ = bt.stop_discovery().await;
                                debug!("Auto-stopped Bluetooth discovery after 15 seconds");
                            }
                        })
                        .await;
                });
                *self
                    .discovery_timer
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = Some(timer.abort_handle());
            }
            BluetoothCommand::StopDiscovery => {
                debug!("Stopping Bluetooth discovery");
                bluetooth.stop_discovery().await?;
            }
            BluetoothCommand::PairDevice(device_path) => {
                debug!("Pairing Bluetooth device: {:?}", device_path);
                bluetooth.pair_device(&device_path).await?;
            }
            BluetoothCommand::ConnectDevice(device_path) => {
                debug!("Connecting to Bluetooth device: {:?}", device_path);
                bluetooth.connect_device(&device_path).await?;
            }
            BluetoothCommand::DisconnectDevice(device_path) => {
                debug!("Disconnecting Bluetooth device: {:?}", device_path);
                bluetooth.disconnect_device(&device_path).await?;
            }
            BluetoothCommand::RemoveDevice(device_path) => {
                debug!("Removing Bluetooth device: {:?}", device_path);
                bluetooth.remove_device(&device_path).await?;
            }
        }

        // Some adapters coalesce transitions or appear after the listener starts.
        if token.alive() {
            self.data.set_neq(fetch_bluetooth_data(&conn).await?);
        }
        Ok(())
    }
}

/// Unblock RFKill for bluetooth devices directly via `/dev/rfkill` or `rfkill` CLI.
fn unblock_rfkill_bluetooth() {
    #[repr(C)]
    struct RfkillEvent {
        idx: u32,
        type_: u8,
        op: u8,
        soft: u8,
        hard: u8,
    }

    const RFKILL_TYPE_BLUETOOTH: u8 = 2;
    const RFKILL_OP_CHANGE_ALL: u8 = 3;

    let event = RfkillEvent {
        idx: 0,
        type_: RFKILL_TYPE_BLUETOOTH,
        op: RFKILL_OP_CHANGE_ALL,
        soft: 0,
        hard: 0,
    };

    let mut written = false;
    if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open("/dev/rfkill") {
        let slice = unsafe {
            std::slice::from_raw_parts(
                &event as *const _ as *const u8,
                std::mem::size_of::<RfkillEvent>(),
            )
        };
        use std::io::Write as _;
        if f.write_all(slice).is_ok() {
            written = true;
        }
    }

    if !written {
        let _ = std::process::Command::new("rfkill")
            .args(["unblock", "bluetooth"])
            .output();
    }
}

/// Reliably set Bluetooth power state with rfkill unblocking and hardware wake retry loop.
async fn set_bluetooth_power(target_powered: bool) -> anyhow::Result<()> {
    if target_powered {
        // 1. Unblock rfkill first
        if check_rfkill_soft_block() {
            unblock_rfkill_bluetooth();
        }

        // 2. Hardware may need 100-300ms to exit low-power state. Retry setting powered:
        let conn = crate::bus::bluetooth().await?;
        let mut last_err = None;
        for attempt in 0..15 {
            if let Ok(bt) = BluetoothDbus::new(&conn).await {
                match bt.set_powered(true).await {
                    Ok(()) => {
                        debug!(
                            "Bluetooth powered on successfully on attempt {}",
                            attempt + 1
                        );
                        return Ok(());
                    }
                    Err(e) => {
                        last_err = Some(e);
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        return Err(last_err
            .map(anyhow::Error::from)
            .unwrap_or_else(|| anyhow::anyhow!("No Bluetooth adapter available")))
        .context("Powering on Bluetooth");
    } else {
        let conn = crate::bus::bluetooth().await?;
        BluetoothDbus::new(&conn).await?.set_powered(false).await?;
    }
    Ok(())
}

/// Whether any Bluetooth radio is soft-blocked, read from sysfs instead of
/// forking `rfkill` on every BlueZ signal.
fn check_rfkill_soft_block() -> bool {
    let Ok(entries) = std::fs::read_dir("/sys/class/rfkill") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let read = |name| std::fs::read_to_string(entry.path().join(name)).unwrap_or_default();
        read("type").trim() == "bluetooth" && read("soft").trim() == "1"
    })
}

/// Fetch the current Bluetooth data state.
async fn fetch_bluetooth_data(conn: &zbus::Connection) -> anyhow::Result<BluetoothData> {
    let bluetooth = BluetoothDbus::new(conn).await?;

    let state = bluetooth.state().await?;
    let rfkill_soft_block = check_rfkill_soft_block();

    // Account for rfkill soft block
    let state = match state {
        BluetoothState::Unavailable => BluetoothState::Unavailable,
        BluetoothState::Active if rfkill_soft_block => BluetoothState::Inactive,
        state => state,
    };

    let (adapter_name, adapter_address, discoverable) = bluetooth.adapter_details().await;
    let devices = bluetooth.devices().await?;
    let discovering = bluetooth.discovering().await.unwrap_or(false);

    Ok(BluetoothData {
        state,
        adapter_name,
        adapter_address,
        discoverable,
        devices,
        discovering,
    })
}

impl ManagedService for BluetoothSubscriber {
    fn name(&self) -> &'static str {
        "Bluetooth"
    }

    fn lifecycle(&self) -> &Lifecycle {
        &self.lifecycle
    }

    fn memory_bytes(&self) -> usize {
        let data = self.data.lock_ref();
        size_of::<BluetoothData>()
            + data.adapter_name.len()
            + data.adapter_address.len()
            + data
                .devices
                .iter()
                .map(|device| {
                    size_of::<BluetoothDevice>()
                        + device.name.len()
                        + device.address.len()
                        + device.path.as_str().len()
                        + device.icon.as_ref().map(|s| s.len()).unwrap_or(0)
                })
                .sum::<usize>()
    }

    fn start(&self) {
        let token = self.lifecycle.begin();
        let data = self.data.clone();

        let subscriber = self.clone();
        let jobs_token = token.clone();
        self.jobs.run(token.clone(), move |command| {
            let subscriber = subscriber.clone();
            let token = jobs_token.clone();
            async move { subscriber.execute(command, &token).await }
        });

        token.supervise(self.name(), move |token| run(data.clone(), token));
    }
}

/// One run: snapshot, then follow BlueZ until every stream ends.
async fn run(data: Mutable<BluetoothData>, token: RunToken) -> anyhow::Result<()> {
    let conn = crate::bus::bluetooth()
        .await
        .context("connecting to the system bus")?;
    let fetched = fetch_bluetooth_data(&conn)
        .await
        .context("fetching initial Bluetooth state")?;
    data.set_neq(fetched);
    token.active();
    run_listener(data, conn).await
}

async fn restore_power(conn: &zbus::Connection, powered: bool) -> anyhow::Result<()> {
    BluetoothDbus::new(conn).await?.set_powered(powered).await?;
    Ok(())
}

/// Run the Bluetooth service listener.
///
/// Every event triggers a full refetch, so the streams are merged into one
/// stream of "something changed" ticks.
async fn run_listener(data: Mutable<BluetoothData>, conn: zbus::Connection) -> anyhow::Result<()> {
    let bluetooth = BluetoothDbus::new(&conn).await?;

    let mut changes: Vec<BoxStream<'_, &'static str>> = vec![
        bluetooth
            .bluez
            .receive_interfaces_added()
            .await?
            .map(|_| "interfaces added")
            .boxed(),
        bluetooth
            .bluez
            .receive_interfaces_removed()
            .await?
            .map(|_| "interfaces removed")
            .boxed(),
    ];

    // Pairing, connecting, and disconnecting update existing Device1 objects;
    // they need not add or remove a BlueZ interface.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.bluez")?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .path_namespace("/org/bluez")?
        .arg0ns("org.bluez")?
        .build();
    let device_changes = zbus::MessageStream::for_match_rule(rule, &conn, Some(64)).await?;
    changes.push(
        device_changes
            .filter_map(|msg| {
                std::future::ready(msg.ok().and_then(|msg| {
                    let (interface, changed, invalidated) = msg
                        .body()
                        .deserialize::<(
                            String,
                            HashMap<String, zbus::zvariant::OwnedValue>,
                            Vec<String>,
                        )>()
                        .ok()?;
                    match interface.as_str() {
                        "org.bluez.Device1" | "org.bluez.Battery1" => Some("device changed"),
                        "org.bluez.Adapter1"
                            if ["Discoverable", "Powered", "Discovering"]
                                .iter()
                                .any(|key| {
                                    changed.contains_key(*key)
                                        || invalidated.iter().any(|k| k == *key)
                                }) =>
                        {
                            Some("adapter state changed")
                        }
                        _ => None,
                    }
                }))
            })
            .boxed(),
    );

    if let Some(rfkill) = rfkill_changes() {
        changes.push(rfkill);
    }

    let mut changes = select_all(changes);
    // Keep draining signals while waiting for the snapshot reply on the
    // same socket. Coalesce bursts into at most one trailing refresh.
    let dirty = tokio::sync::Notify::new();
    dirty.notify_one();
    let drain = async {
        while changes.next().await.is_some() {
            dirty.notify_one();
        }
    };
    let refresh = async {
        let mut previous = None;
        loop {
            dirty.notified().await;
            tokio::time::sleep(Duration::from_millis(60)).await;
            if let Ok(new_data) = fetch_bluetooth_data(&conn).await {
                if new_data.state != BluetoothState::Unavailable
                    && !new_data.adapter_address.is_empty()
                {
                    let address = &new_data.adapter_address;
                    let powered = new_data.state == BluetoothState::Active;
                    let current = (address.clone(), powered);
                    if previous.as_ref() != Some(&current) {
                        let same_adapter = previous.as_ref().is_some_and(|(id, _)| id == address);
                        previous = Some(current);
                        if !check_rfkill_soft_block() {
                            if !same_adapter
                                && let Some(saved @ 0..=1) =
                                    crate::device_state::load("bluetooth-power", address)
                            {
                                // Only an explicit user toggle may unblock rfkill.
                                if (saved == 1) != powered
                                    && let Err(err) = restore_power(&conn, saved == 1).await
                                {
                                    tracing::warn!("Bluetooth restore failed: {err:#}");
                                }
                            } else {
                                crate::device_state::save(
                                    "bluetooth-power",
                                    address,
                                    u32::from(powered),
                                );
                            }
                        }
                    }
                }
                data.set_neq(new_data);
            }
        }
    };
    tokio::select! {
        () = drain => {},
        () = refresh => unreachable!(),
    }
    anyhow::bail!("Bluetooth event streams ended")
}

/// rfkill soft-block changes, watched with inotify on the tokio reactor so
/// the watch goes away with the run instead of parking a thread.
fn rfkill_changes() -> Option<BoxStream<'static, &'static str>> {
    let inotify = Inotify::init().ok()?;
    inotify
        .watches()
        .add("/dev/rfkill", WatchMask::MODIFY)
        .ok()?;

    let events = match inotify.into_event_stream([0; 512]) {
        Ok(events) => events,
        Err(e) => {
            error!("Error watching rfkill events: {}", e);
            return None;
        }
    };

    Some(
        events
            .take_while(|event| {
                if let Err(e) = event {
                    error!("Error reading rfkill events: {}", e);
                }
                std::future::ready(event.is_ok())
            })
            .map(|_| "rfkill state changed")
            .boxed(),
    )
}
