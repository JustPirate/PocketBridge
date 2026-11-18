pub mod device;
pub mod handshake;
pub mod stream;

use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, info};

use crate::error::PocketBridgeError;

pub use device::{
    check_device_available, find_active_accessory, find_candidate_device,
    find_interface_0_endpoints, is_aoa_pid, list_devices, wait_for_accessory_reenumeration,
    AoaDeviceInfo, KNOWN_ANDROID_VIDS,
};
pub use handshake::AoaHandshake;
pub use stream::{open_accessory_stream, AoaStream, CancellationToken, CHUNK_SIZE};

pub const GOOGLE_VID: u16 = 0x18D1;
pub const AOA_PID_ACCESSORY: u16 = 0x2D00;
pub const AOA_PID_ACCESSORY_ADB: u16 = 0x2D01;
pub const AOA_PID_AUDIO: u16 = 0x2D02;
pub const AOA_PID_AUDIO_ADB: u16 = 0x2D03;
pub const AOA_PID_ACCESSORY_AUDIO: u16 = 0x2D04;
pub const AOA_PID_ACCESSORY_AUDIO_ADB: u16 = 0x2D05;

pub const AOA_REQ_GET_PROTOCOL: u8 = 51;
pub const AOA_REQ_SEND_STRING: u8 = 52;
pub const AOA_REQ_START: u8 = 53;

pub const AOA_STR_MANUFACTURER: u16 = 0;
pub const AOA_STR_MODEL: u16 = 1;
pub const AOA_STR_DESCRIPTION: u16 = 2;
pub const AOA_STR_VERSION: u16 = 3;
pub const AOA_STR_URI: u16 = 4;
pub const AOA_STR_SERIAL: u16 = 5;

/// Configuration parameters for Android Open Accessory (AOA 2.0) USB connections.
#[derive(Debug, Clone)]
pub struct AoaConfig {
    pub manufacturer: String,
    pub model: String,
    pub description: String,
    pub version: String,
    pub uri: String,
    pub serial: String,
    pub target_device_serial: Option<String>,
    pub read_timeout: Duration,
    pub write_timeout: Duration,
    pub reenumeration_timeout: Duration,
    pub poll_interval: Duration,
}

impl Default for AoaConfig {
    fn default() -> Self {
        Self {
            manufacturer: "PocketBridge".into(),
            model: "PocketBridge Worker".into(),
            description: "PocketBridge High-Throughput AOA 2.0 Transport".into(),
            version: "1.0".into(),
            uri: "https://github.com/pocketbridge".into(),
            serial: "PB-0001".into(),
            target_device_serial: None,
            read_timeout: Duration::from_millis(50),
            write_timeout: Duration::from_millis(5000),
            reenumeration_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(100),
        }
    }
}

/// Host AOA 2.0 USB Transport Controller.
///
/// Discovers attached candidate Android devices, negotiates the vendor control handshake
/// (Requests 51, 52, 53), waits for gadget re-enumeration, and opens a high-throughput
/// asynchronous bulk streaming pipe on Interface 0.
#[derive(Clone)]
pub struct AoaTransport {
    config: AoaConfig,
    context: Option<Arc<rusb::Context>>,
}

impl std::fmt::Debug for AoaTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AoaTransport")
            .field("config", &self.config)
            .finish()
    }
}

impl Default for AoaTransport {
    fn default() -> Self {
        Self::new(AoaConfig::default())
    }
}

impl AoaTransport {
    /// Create a new `AoaTransport` with the specified configuration.
    pub fn new(config: AoaConfig) -> Self {
        let context = rusb::Context::new().ok().map(Arc::new);
        Self { config, context }
    }

    /// Create a new `AoaTransport` with explicit `rusb::Context`.
    pub fn with_context(config: AoaConfig, context: Arc<rusb::Context>) -> Self {
        Self {
            config,
            context: Some(context),
        }
    }

    /// Access the current configuration.
    pub fn config(&self) -> &AoaConfig {
        &self.config
    }

    /// Mutable access to configuration.
    pub fn config_mut(&mut self) -> &mut AoaConfig {
        &mut self.config
    }

    fn get_context(&self) -> Result<Arc<rusb::Context>, PocketBridgeError> {
        if let Some(ref ctx) = self.context {
            return Ok(Arc::clone(ctx));
        }
        let ctx = rusb::Context::new().map_err(|e| {
            PocketBridgeError::ConnectionFailed(format!("Failed to initialize USB context: {e}"))
        })?;
        Ok(Arc::new(ctx))
    }

    /// Check if at least one candidate Android device or active AOA accessory is present on the USB bus.
    pub fn check_available(&self) -> bool {
        let ctx = match self.get_context() {
            Ok(c) => c,
            Err(_) => return false,
        };
        device::check_device_available(&*ctx)
    }

    /// List all candidate Android and active AOA devices found on the USB bus.
    pub fn list_devices(&self) -> Result<Vec<AoaDeviceInfo>, PocketBridgeError> {
        let ctx = self.get_context()?;
        device::list_devices(&*ctx)
    }

    /// Establish direct AOA 2.0 bulk streaming connection.
    ///
    /// 1. If an accessory device (Google VID 0x18D1, PID 0x2D00/0x2D01) is already active,
    ///    connects immediately by claiming Interface 0.
    /// 2. Otherwise, locates a candidate Android device and executes the control handshake:
    ///    - Request 51: Query protocol version (assert version >= 2)
    ///    - Request 52: Transmit identifying metadata strings 0..5 with null terminators
    ///    - Request 53: Instruct device to reboot USB gadget controller in accessory mode
    /// 3. Polls USB bus (100ms interval) until accessory device re-enumerates.
    /// 4. Claims Interface 0 and returns an `AoaStream` (AsyncRead + AsyncWrite + Unpin).
    pub async fn connect(&self) -> Result<AoaStream, PocketBridgeError> {
        let ctx = self.get_context()?;
        debug!("Attempting direct AOA USB transport connection...");

        // 1. Check if device is ALREADY in accessory mode
        if let Some((device, desc)) =
            device::find_active_accessory(&*ctx, self.config.target_device_serial.as_deref())?
        {
            info!(
                "Active AOA accessory device found: {:04x}:{:04x} (Bus {} Dev {}). Connecting...",
                desc.vendor_id(),
                desc.product_id(),
                device.bus_number(),
                device.address()
            );
            return stream::open_accessory_stream(&device, &self.config);
        }

        // 2. Discover candidate Android device
        let (candidate, desc) =
            device::find_candidate_device(&*ctx, self.config.target_device_serial.as_deref())?
                .ok_or_else(|| {
                    PocketBridgeError::ConnectionFailed(
                        "No compatible Android device found on USB bus for AOA handshake".into(),
                    )
                })?;

        info!(
            "Candidate Android device found: {:04x}:{:04x} (Bus {} Dev {}). Initiating AOA 2.0 handshake...",
            desc.vendor_id(),
            desc.product_id(),
            candidate.bus_number(),
            candidate.address()
        );

        // 3. Perform AOA 2.0 Control Handshake (Requests 51, 52, 53)
        AoaHandshake::perform(&candidate, &self.config)?;

        // 4. Poll for device re-enumeration (100ms interval, reenumeration_timeout)
        info!("AOA_REQ_START issued. Waiting for Google AOA device (0x18D1) to re-enumerate...");
        let accessory_dev = device::wait_for_accessory_reenumeration(
            &*ctx,
            self.config.reenumeration_timeout,
            self.config.poll_interval,
            self.config.target_device_serial.as_deref(),
        )
        .await?;

        // 5. Claim Interface 0 and establish bulk stream
        stream::open_accessory_stream(&accessory_dev, &self.config)
    }
}
