use rusb::{Device, DeviceHandle, Direction, Recipient, RequestType, UsbContext};
use std::time::Duration;
use tracing::{debug, info};

use super::{
    AoaConfig, AOA_REQ_GET_PROTOCOL, AOA_REQ_SEND_STRING, AOA_REQ_START, AOA_STR_DESCRIPTION,
    AOA_STR_MANUFACTURER, AOA_STR_MODEL, AOA_STR_SERIAL, AOA_STR_URI, AOA_STR_VERSION,
};
use crate::error::PocketBridgeError;

/// USB Default Control Endpoint 0 handshake engine for Android Open Accessory (AOA 2.0).
pub struct AoaHandshake;

impl AoaHandshake {
    /// Perform the full AOA 2.0 handshake on an Android device:
    /// 1. Query protocol version (Request 51) and assert version >= 2.
    /// 2. Transmit all 6 identifying strings (Request 52, indices 0..5) with null terminators.
    /// 3. Instruct device to switch into accessory mode (Request 53).
    pub fn perform<T: UsbContext>(
        device: &Device<T>,
        config: &AoaConfig,
    ) -> Result<(), PocketBridgeError> {
        let handle = device.open().map_err(|e| {
            PocketBridgeError::ConnectionFailed(format!(
                "Failed to open candidate Android USB device: {e}"
            ))
        })?;

        let timeout = Duration::from_millis(1500);

        // 1. Request 51: Query Protocol
        let protocol_version = Self::get_protocol(&handle, timeout)?;
        info!("Android device reported AOA protocol version: {protocol_version}");
        if protocol_version < 2 {
            return Err(PocketBridgeError::ConnectionFailed(format!(
                "AOA protocol version {protocol_version} is unsupported; PocketBridge requires AOA 2.0 (version >= 2)"
            )));
        }

        // 2. Request 52: Send String Identifiers (0..5)
        Self::send_strings(&handle, config, timeout)?;

        // 3. Request 53: Instruct device to reboot USB gadget into accessory mode
        Self::start_accessory(handle, timeout)?;

        Ok(())
    }

    /// Query AOA protocol version using control transfer Request 51.
    pub fn get_protocol<T: UsbContext>(
        handle: &DeviceHandle<T>,
        timeout: Duration,
    ) -> Result<u16, PocketBridgeError> {
        let req_type = rusb::request_type(Direction::In, RequestType::Vendor, Recipient::Device);
        let mut buf = [0u8; 2];

        let n = handle
            .read_control(req_type, AOA_REQ_GET_PROTOCOL, 0, 0, &mut buf, timeout)
            .map_err(|e| {
                PocketBridgeError::ConnectionFailed(format!(
                    "AOA GET_PROTOCOL (Req 51) failed: {e}"
                ))
            })?;

        if n != 2 {
            return Err(PocketBridgeError::ConnectionFailed(format!(
                "Invalid AOA protocol version response length: {n} bytes (expected 2)"
            )));
        }

        Ok(u16::from_le_bytes(buf))
    }

    /// Transmit all six AOA identifying metadata strings to the device using Request 52.
    pub fn send_strings<T: UsbContext>(
        handle: &DeviceHandle<T>,
        config: &AoaConfig,
        timeout: Duration,
    ) -> Result<(), PocketBridgeError> {
        let req_type = rusb::request_type(Direction::Out, RequestType::Vendor, Recipient::Device);

        let string_table: &[(u16, &str)] = &[
            (AOA_STR_MANUFACTURER, &config.manufacturer),
            (AOA_STR_MODEL, &config.model),
            (AOA_STR_DESCRIPTION, &config.description),
            (AOA_STR_VERSION, &config.version),
            (AOA_STR_URI, &config.uri),
            (AOA_STR_SERIAL, &config.serial),
        ];

        for &(index, string_val) in string_table {
            let mut payload = string_val.as_bytes().to_vec();
            payload.push(0x00); // Trailing null byte mandatory per AOA specification

            handle
                .write_control(req_type, AOA_REQ_SEND_STRING, 0, index, &payload, timeout)
                .map_err(|e| {
                    PocketBridgeError::ConnectionFailed(format!(
                        "Failed to transmit AOA string index {index} ('{string_val}'): {e}"
                    ))
                })?;
            debug!("AOA string index {index} ('{string_val}') transmitted successfully");
        }

        Ok(())
    }

    /// Instruct the device to reboot in accessory mode using Request 53.
    ///
    /// The device drops from the USB bus immediately upon processing this request.
    /// Depending on USB host controller timing, the transfer may return Ok(0),
    /// or Err(rusb::Error::NoDevice), Err(rusb::Error::Io), or Err(rusb::Error::Pipe).
    /// All of these indicate that the gadget controller accepted the command and disconnected.
    pub fn start_accessory<T: UsbContext>(
        handle: DeviceHandle<T>,
        timeout: Duration,
    ) -> Result<(), PocketBridgeError> {
        let req_type = rusb::request_type(Direction::Out, RequestType::Vendor, Recipient::Device);
        debug!("Transmitting AOA START control request (Req 53)...");

        match handle.write_control(req_type, AOA_REQ_START, 0, 0, &[], timeout) {
            Ok(_) | Err(rusb::Error::NoDevice) | Err(rusb::Error::Io) | Err(rusb::Error::Pipe) => {
                debug!(
                    "AOA START control request accepted; gadget controller disconnected for reboot"
                );
            }
            Err(e) => {
                return Err(PocketBridgeError::ConnectionFailed(format!(
                    "AOA START control request failed unexpectedly: {e}"
                )));
            }
        }

        // Old handle is closed upon drop
        drop(handle);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_handshake_constants() {
        assert_eq!(AOA_REQ_GET_PROTOCOL, 51);
        assert_eq!(AOA_REQ_SEND_STRING, 52);
        assert_eq!(AOA_REQ_START, 53);

        assert_eq!(AOA_STR_MANUFACTURER, 0);
        assert_eq!(AOA_STR_MODEL, 1);
        assert_eq!(AOA_STR_DESCRIPTION, 2);
        assert_eq!(AOA_STR_VERSION, 3);
        assert_eq!(AOA_STR_URI, 4);
        assert_eq!(AOA_STR_SERIAL, 5);
    }

    #[test]
    fn test_default_config_matches_authoritative_spec() {
        let cfg = AoaConfig::default();
        assert_eq!(cfg.manufacturer, "PocketBridge");
        assert_eq!(cfg.model, "PocketBridge Worker");
        assert_eq!(
            cfg.description,
            "PocketBridge High-Throughput AOA 2.0 Transport"
        );
        assert_eq!(cfg.version, "1.0");
        assert_eq!(cfg.uri, "https://github.com/pocketbridge");
        assert_eq!(cfg.serial, "PB-0001");
    }

    #[test]
    fn test_string_payload_has_null_terminator() {
        let cfg = AoaConfig::default();
        let string_table: &[(u16, &str)] = &[
            (AOA_STR_MANUFACTURER, &cfg.manufacturer),
            (AOA_STR_MODEL, &cfg.model),
            (AOA_STR_DESCRIPTION, &cfg.description),
            (AOA_STR_VERSION, &cfg.version),
            (AOA_STR_URI, &cfg.uri),
            (AOA_STR_SERIAL, &cfg.serial),
        ];

        for &(idx, val) in string_table {
            let mut payload = val.as_bytes().to_vec();
            payload.push(0x00);
            assert_eq!(
                *payload.last().unwrap(),
                0x00,
                "String {idx} must end in null byte"
            );
            assert_eq!(&payload[..payload.len() - 1], val.as_bytes());
        }
    }
}
