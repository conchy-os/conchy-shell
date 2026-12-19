//! A temporary BlueZ agent for pairing explicitly selected devices.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::{Mutex as AsyncMutex, MutexGuard};
use zbus::{
    fdo::DBusProxy,
    interface,
    message::Header,
    names::{BusName, OwnedUniqueName, UniqueName},
    proxy,
    proxy::CacheProperties,
    zvariant::{ObjectPath, OwnedObjectPath},
};

use super::dbus::{AdapterProxy, DeviceProxy};
use super::types::BluetoothDeviceType;

// Keep a subsequent pairing job from observing the temporary Pairable state
// while a cancelled service run is still restoring it.
static PAIRING_LOCK: AsyncMutex<()> = AsyncMutex::const_new(());

const AGENT_PATH: &str = "/org/conchy/BluetoothPairingAgent";
const PIN_REQUIRED: &str =
    "This device requires a PIN or passkey. Use a Bluetooth agent that supports entering codes.";
const CONFIRMATION_REQUIRED: &str =
    "This device requires numeric confirmation. Use a Bluetooth agent that can display the code.";
const SERVICE_AUTHORIZATION_REQUIRED: &str = "Pairing does not authorize service requests. Connect to or trust the paired device separately.";

#[proxy(
    default_service = "org.bluez",
    default_path = "/org/bluez",
    interface = "org.bluez.AgentManager1"
)]
trait AgentManager {
    fn register_agent(&self, agent: ObjectPath<'_>, capability: &str) -> zbus::Result<()>;
    fn unregister_agent(&self, agent: ObjectPath<'_>) -> zbus::Result<()>;
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
}

#[derive(Clone)]
struct PairingAgent {
    bluez_owner: OwnedUniqueName,
    device: OwnedObjectPath,
    rejection: Arc<Mutex<Option<&'static str>>>,
}

impl PairingAgent {
    fn verify(
        &self,
        sender: Option<&UniqueName<'_>>,
        device: Option<&ObjectPath<'_>>,
    ) -> std::result::Result<(), AgentError> {
        if sender.is_none_or(|sender| sender.as_str() != self.bluez_owner.as_str()) {
            return Err(AgentError::Rejected("Only BlueZ may use this agent".into()));
        }
        if device.is_some_and(|device| device.as_str() != self.device.as_str()) {
            return Err(AgentError::Rejected(
                "Only the selected device may use this agent".into(),
            ));
        }
        Ok(())
    }

    fn reject<T>(
        &self,
        sender: Option<&UniqueName<'_>>,
        device: &ObjectPath<'_>,
        reason: &'static str,
    ) -> std::result::Result<T, AgentError> {
        self.verify(sender, Some(device))?;
        *self
            .rejection
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(reason);
        Err(AgentError::Rejected(reason.into()))
    }
}

/// An adapter may reject part of the bonding exchange when Pairable is off.
/// Enable it just for this pairing and restore it even if the job is cancelled.
struct PairableGuard {
    restore: Option<AdapterProxy<'static>>,
    lock: Option<MutexGuard<'static, ()>>,
}

impl PairableGuard {
    async fn enable(adapter: AdapterProxy<'static>, lock: MutexGuard<'static, ()>) -> Result<Self> {
        let pairable = adapter.pairable().await?;
        let mut guard = Self {
            restore: None,
            lock: Some(lock),
        };
        if !pairable {
            // Arm cleanup before sending the request in case cancellation
            // occurs after BlueZ applies it but before our reply arrives.
            guard.restore = Some(adapter.clone());
            adapter
                .set_pairable(true)
                .await
                .context("temporarily enabling Bluetooth pairing")?;
        }
        Ok(guard)
    }

    async fn restore(&mut self) -> Result<()> {
        if let Some(adapter) = &self.restore {
            adapter
                .set_pairable(false)
                .await
                .context("restoring the adapter's previous Pairable setting")?;
            self.restore = None;
        }
        Ok(())
    }
}

impl Drop for PairableGuard {
    fn drop(&mut self) {
        if let Some(adapter) = self.restore.take() {
            // The async pairing job can be dropped on a service stop. Keep
            // the bus connection and lock alive until cleanup finishes.
            let lock = self.lock.take();
            tokio::spawn(async move {
                if let Err(error) = adapter.set_pairable(false).await {
                    tracing::warn!("Failed to restore Bluetooth Pairable setting: {error}");
                }
                drop(lock);
            });
        }
    }
}

#[interface(name = "org.bluez.Agent1")]
impl PairingAgent {
    fn release(&self, #[zbus(header)] header: Header<'_>) -> std::result::Result<(), AgentError> {
        self.verify(header.sender(), None)
    }

    fn cancel(&self, #[zbus(header)] header: Header<'_>) -> std::result::Result<(), AgentError> {
        self.verify(header.sender(), None)
    }

    fn request_pin_code(
        &self,
        device: ObjectPath<'_>,
        #[zbus(header)] header: Header<'_>,
    ) -> std::result::Result<String, AgentError> {
        self.reject(header.sender(), &device, PIN_REQUIRED)
    }

    fn display_pin_code(
        &self,
        device: ObjectPath<'_>,
        _pincode: String,
        #[zbus(header)] header: Header<'_>,
    ) -> std::result::Result<(), AgentError> {
        self.reject(header.sender(), &device, PIN_REQUIRED)
    }

    fn request_passkey(
        &self,
        device: ObjectPath<'_>,
        #[zbus(header)] header: Header<'_>,
    ) -> std::result::Result<u32, AgentError> {
        self.reject(header.sender(), &device, PIN_REQUIRED)
    }

    fn display_passkey(
        &self,
        device: ObjectPath<'_>,
        _passkey: u32,
        _entered: u16,
        #[zbus(header)] header: Header<'_>,
    ) -> std::result::Result<(), AgentError> {
        self.reject(header.sender(), &device, PIN_REQUIRED)
    }

    fn request_confirmation(
        &self,
        device: ObjectPath<'_>,
        _passkey: u32,
        #[zbus(header)] header: Header<'_>,
    ) -> std::result::Result<(), AgentError> {
        self.reject(header.sender(), &device, CONFIRMATION_REQUIRED)
    }

    // The local user explicitly selected this device for Just Works pairing.
    fn request_authorization(
        &self,
        device: ObjectPath<'_>,
        #[zbus(header)] header: Header<'_>,
    ) -> std::result::Result<(), AgentError> {
        self.verify(header.sender(), Some(&device))
    }

    fn authorize_service(
        &self,
        device: ObjectPath<'_>,
        _uuid: String,
        #[zbus(header)] header: Header<'_>,
    ) -> std::result::Result<(), AgentError> {
        self.reject(header.sender(), &device, SERVICE_AUTHORIZATION_REQUIRED)
    }
}

/// Register an application agent on a dedicated, short-lived bus connection.
/// BlueZ uses an application's own agent for Pair calls made on that connection.
/// The application never becomes the system's default agent. Dropping this
/// connection also unregisters the agent if the service job is cancelled.
pub async fn pair_device(device_path: &OwnedObjectPath) -> Result<()> {
    let lock = PAIRING_LOCK.lock().await;
    // Pairing can take longer than the usual D-Bus method timeout.
    let conn = zbus::connection::Builder::system()?
        .method_timeout(Duration::from_secs(90))
        .build()
        .await?;
    let bluez_owner = DBusProxy::new(&conn)
        .await?
        .get_name_owner(BusName::try_from("org.bluez")?)
        .await
        .context("finding the BlueZ service")?;
    let agent = PairingAgent {
        bluez_owner: bluez_owner.clone(),
        device: device_path.clone(),
        rejection: Arc::new(Mutex::new(None)),
    };
    let manager = AgentManagerProxy::builder(&conn)
        .destination(bluez_owner.clone())?
        .build()
        .await?;
    let device = DeviceProxy::builder(&conn)
        .destination(bluez_owner.clone())?
        .path(device_path)?
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    let adapter = AdapterProxy::builder(&conn)
        .destination(bluez_owner)?
        .path(
            device
                .adapter()
                .await
                .context("finding the selected device's adapter")?,
        )?
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    conn.object_server().at(AGENT_PATH, agent.clone()).await?;
    let path = ObjectPath::try_from(AGENT_PATH)?;
    manager
        .register_agent(path.clone(), "NoInputNoOutput")
        .await
        .context("registering the Bluetooth pairing agent")?;

    let mut pairable = PairableGuard::enable(adapter, lock).await?;
    let paired = device.pair().await;
    let restored = pairable.restore().await;
    if let Err(error) = manager.unregister_agent(path).await {
        // The connection's unique name will disappear in any case.
        tracing::debug!("Bluetooth pairing agent cleanup: {error}");
    }
    if let Err(error) = paired {
        if let Err(restore_error) = restored {
            tracing::warn!("{restore_error:#}");
        }
        let rejection = *agent
            .rejection
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(reason) = rejection {
            return Err(error).context(reason);
        }
        return Err(error).context("pairing with the Bluetooth device");
    }
    restored?;

    // Older BlueZ versions do not expose Bonded. On versions that do,
    // detect an audio device which completed pairing without a durable bond.
    if device.bonded().await.is_ok_and(|bonded| !bonded) {
        let icon = device.icon().await.ok();
        let class = device.class().await.ok();
        let kind = BluetoothDeviceType::from_icon_and_class(icon.as_deref(), class);
        if matches!(
            kind,
            BluetoothDeviceType::AudioHeadset
                | BluetoothDeviceType::AudioHeadphones
                | BluetoothDeviceType::AudioSpeaker
        ) {
            anyhow::bail!(
                "Bluetooth audio device paired without a persistent bond. Put it in pairing mode and try again."
            );
        }
        tracing::debug!("Bluetooth device paired without a persistent bond");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn agent() -> PairingAgent {
        PairingAgent {
            bluez_owner: OwnedUniqueName::try_from(":1.42").unwrap(),
            device: OwnedObjectPath::try_from("/org/bluez/hci0/dev_00_11_22_33_44_55").unwrap(),
            rejection: Arc::new(Mutex::new(None)),
        }
    }

    #[test]
    fn only_bluez_can_authorize_the_selected_device() {
        let agent = agent();
        let owner = agent.bluez_owner.inner();
        let selected = agent.device.as_ref();
        let other_sender = UniqueName::try_from(":1.43").unwrap();
        let other_device = ObjectPath::try_from("/org/bluez/hci0/dev_55_44_33_22_11_00").unwrap();
        assert!(agent.verify(Some(owner), Some(&selected)).is_ok());
        assert!(agent.verify(Some(&other_sender), Some(&selected)).is_err());
        assert!(agent.verify(None, Some(&selected)).is_err());
        assert!(agent.verify(Some(owner), Some(&other_device)).is_err());
    }

    #[test]
    fn code_requests_report_the_reason_without_allowing_a_spoofed_sender() {
        let agent = agent();
        let selected = agent.device.as_ref();
        assert!(
            agent
                .reject::<String>(None, &selected, PIN_REQUIRED)
                .is_err()
        );
        assert_eq!(*agent.rejection.lock().unwrap(), None);
        assert!(
            agent
                .reject::<String>(Some(agent.bluez_owner.inner()), &selected, PIN_REQUIRED)
                .is_err()
        );
        assert_eq!(*agent.rejection.lock().unwrap(), Some(PIN_REQUIRED));
    }

    struct MockAdapter {
        pairable: Arc<AtomicBool>,
        writes: Arc<AtomicUsize>,
    }

    #[interface(name = "org.bluez.Adapter1")]
    impl MockAdapter {
        #[zbus(property)]
        fn pairable(&self) -> bool {
            self.pairable.load(Ordering::SeqCst)
        }

        #[zbus(property)]
        fn set_pairable(&self, value: bool) {
            self.pairable.store(value, Ordering::SeqCst);
            self.writes.fetch_add(1, Ordering::SeqCst);
        }
    }

    // Keep this test completely separate from the machine's live BlueZ and
    // session bus, including when tests are run inside an actual desktop.
    struct PrivateBus(Child);

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[tokio::test]
    async fn pairable_is_restored_on_completion_and_cancellation() {
        let process = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut bus = PrivateBus(process);
        let mut address = String::new();
        BufReader::new(bus.0.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let address = address.trim();
        assert!(!address.is_empty());

        let pairable = Arc::new(AtomicBool::new(false));
        let writes = Arc::new(AtomicUsize::new(0));
        let _server = zbus::connection::Builder::address(address)
            .unwrap()
            .name("org.bluez")
            .unwrap()
            .serve_at(
                "/org/bluez/hci0",
                MockAdapter {
                    pairable: pairable.clone(),
                    writes: writes.clone(),
                },
            )
            .unwrap()
            .build()
            .await
            .unwrap();
        let conn = zbus::connection::Builder::address(address)
            .unwrap()
            .build()
            .await
            .unwrap();
        let adapter = AdapterProxy::builder(&conn)
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .unwrap();

        let mut guard = PairableGuard::enable(adapter.clone(), PAIRING_LOCK.lock().await)
            .await
            .unwrap();
        assert!(pairable.load(Ordering::SeqCst));
        guard.restore().await.unwrap();
        drop(guard);
        assert!(!pairable.load(Ordering::SeqCst));

        let guard = PairableGuard::enable(adapter.clone(), PAIRING_LOCK.lock().await)
            .await
            .unwrap();
        assert!(pairable.load(Ordering::SeqCst));
        drop(guard);
        let lock = tokio::time::timeout(Duration::from_secs(5), PAIRING_LOCK.lock())
            .await
            .unwrap();
        assert!(!pairable.load(Ordering::SeqCst));
        assert_eq!(writes.load(Ordering::SeqCst), 4);

        pairable.store(true, Ordering::SeqCst);
        let mut guard = PairableGuard::enable(adapter, lock).await.unwrap();
        guard.restore().await.unwrap();
        drop(guard);
        assert!(pairable.load(Ordering::SeqCst));
        assert_eq!(writes.load(Ordering::SeqCst), 4);
    }
}
