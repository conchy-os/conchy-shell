//! Shared D-Bus connections.
//!
//! Keep separate system connections for BlueZ and power management. A full
//! signal queue can otherwise block replies for unrelated services. The
//! connections are built with zbus's internal executor disabled and are driven
//! by a task on the shared tokio runtime instead — zbus otherwise spawns one
//! dedicated OS thread per connection to tick its executor.

use tokio::sync::OnceCell;
use zbus::{Connection, connection::Builder};

static SYSTEM: OnceCell<Connection> = OnceCell::const_new();
static SESSION: OnceCell<Connection> = OnceCell::const_new();

/// Get the shared system-bus connection, creating it on first use.
pub async fn system() -> zbus::Result<Connection> {
    SYSTEM
        .get_or_try_init(|| build(Builder::system()))
        .await
        .cloned()
}

/// BlueZ discovery can emit bursts of device and RSSI changes.
pub async fn bluetooth() -> zbus::Result<Connection> {
    static BLUEZ: OnceCell<Connection> = OnceCell::const_new();
    BLUEZ
        .get_or_try_init(|| build(Builder::system()))
        .await
        .cloned()
}

/// Do not let network or radio traffic stall the battery indicator.
pub async fn power() -> zbus::Result<Connection> {
    static POWER: OnceCell<Connection> = OnceCell::const_new();
    POWER
        .get_or_try_init(|| build(Builder::system()))
        .await
        .cloned()
}

/// Get the shared session-bus connection, creating it on first use.
pub async fn session() -> zbus::Result<Connection> {
    SESSION
        .get_or_try_init(|| build(Builder::session()))
        .await
        .cloned()
}

async fn build(builder: zbus::Result<Builder<'static>>) -> zbus::Result<Connection> {
    let conn = builder?.internal_executor(false).build().await?;
    let executor = conn.executor().clone();
    tokio::spawn(async move {
        loop {
            executor.tick().await;
        }
    });
    Ok(conn)
}
