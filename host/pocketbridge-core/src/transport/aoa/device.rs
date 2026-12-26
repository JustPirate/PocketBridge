use rusb::{Device, DeviceDescriptor, Direction, TransferType, UsbContext};
use std::time::Duration;
use tracing::info;

use super::{
    AOA_PID_ACCESSORY, AOA_PID_ACCESSORY_ADB, AOA_PID_ACCESSORY_AUDIO, AOA_PID_ACCESSORY_AUDIO_ADB,
    AOA_PID_AUDIO, AOA_PID_AUDIO_ADB, GOOGLE_VID,
};
use crate::error::PocketBridgeError;

/// Known Android device vendor IDs (OEMs)
pub const KNOWN_ANDROID_VIDS: &[u16] = &[
    0x04e8, // Samsung
    0x18d1, // Google
    0x2717, // Xiaomi
    0x2a70, // OnePlus
    0x0bb4, // HTC
    0x12d1, // Huawei
    0x1004, // LG
    0x22b8, // Motorola
    0x0fce, // Sony
    0x1949, // Amazon
    0x2b4c, // Meizu
    0x17ef, // Lenovo
    0x0b05, // Asus
    0x22d9, // Oppo
    0x2d95, // Vivo
    0x3470, // Nothing
];

/// Returns true if the product ID corresponds to an Android Open Accessory mode device.
pub fn is_aoa_pid(pid: u16) -> bool {
    matches!(
        pid,
        AOA_PID_ACCESSORY
            | AOA_PID_ACCESSORY_ADB
            | AOA_PID_AUDIO
            | AOA_PID_AUDIO_ADB
            | AOA_PID_ACCESSORY_AUDIO
            | AOA_PID_ACCESSORY_AUDIO_ADB
    )
}

/// Discovered AOA / Android device metadata.
#[derive(Debug, Clone)]
pub struct AoaDeviceInfo {
    pub bus_number: u8,
    pub address: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub is_accessory_mode: bool,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial_number: Option<String>,
}

/// Check if at least one candidate Android device or active AOA accessory is present on the USB bus.
pub fn check_device_available<T: UsbContext>(context: &T) -> bool {
    match context.devices() {
        Ok(devices) => devices.iter().any(|dev| {
            if let Ok(desc) = dev.device_descriptor() {
                let vid = desc.vendor_id();
                let pid = desc.product_id();
                if vid == GOOGLE_VID && is_aoa_pid(pid) {
                    return true;
                }
                if KNOWN_ANDROID_VIDS.contains(&vid) || is_adb_device(&dev) {
                    return true;
                }
            }
            false
        }),
        Err(_) => false,
    }
}

/// List all candidate Android and active AOA devices found on the USB bus.
pub fn list_devices<T: UsbContext>(context: &T) -> Result<Vec<AoaDeviceInfo>, PocketBridgeError> {
    let devices = context.devices().map_err(|e| {
        PocketBridgeError::ConnectionFailed(format!("Failed to enumerate USB devices: {e}"))
    })?;

    let mut list = Vec::new();
    for dev in devices.iter() {
        if let Ok(desc) = dev.device_descriptor() {
            let vid = desc.vendor_id();
            let pid = desc.product_id();
            let is_accessory = vid == GOOGLE_VID && is_aoa_pid(pid);
            let is_candidate =
                KNOWN_ANDROID_VIDS.contains(&vid) || is_accessory || is_adb_device(&dev);

            if is_candidate {
                let mut mfg = None;
                let mut prod = None;
                let mut serial = None;

                if let Ok(handle) = dev.open() {
                    let timeout = Duration::from_millis(150);
                    if let Ok(languages) = handle.read_languages(timeout) {
                        if let Some(&lang) = languages.first() {
                            if desc.manufacturer_string_index().is_some() {
                                mfg = handle.read_manufacturer_string(lang, &desc, timeout).ok();
                            }
                            if desc.product_string_index().is_some() {
                                prod = handle.read_product_string(lang, &desc, timeout).ok();
                            }
                            if desc.serial_number_string_index().is_some() {
                                serial =
                                    handle.read_serial_number_string(lang, &desc, timeout).ok();
                            }
                        }
                    }
                }

                list.push(AoaDeviceInfo {
                    bus_number: dev.bus_number(),
                    address: dev.address(),
                    vendor_id: vid,
                    product_id: pid,
                    is_accessory_mode: is_accessory,
                    manufacturer: mfg,
                    product: prod,
                    serial_number: serial,
                });
            }
        }
    }
    Ok(list)
}

/// Check if a USB device exposes an ADB interface (class 0xFF, subclass 0x42, protocol 0x01).
pub fn is_adb_device<T: UsbContext>(device: &Device<T>) -> bool {
    if let Ok(config) = device
        .active_config_descriptor()
        .or_else(|_| device.config_descriptor(0))
    {
        for iface in config.interfaces() {
            for desc in iface.descriptors() {
                if desc.class_code() == 0xFF
                    && desc.sub_class_code() == 0x42
                    && desc.protocol_code() == 0x01
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Check if the device's USB serial number matches `target`.
pub fn device_matches_serial<T: UsbContext>(
    dev: &Device<T>,
    desc: &DeviceDescriptor,
    target: &str,
) -> bool {
    if desc.serial_number_string_index().is_none() {
        return false;
    }
    if let Ok(handle) = dev.open() {
        let timeout = Duration::from_millis(150);
        if let Ok(languages) = handle.read_languages(timeout) {
            if let Some(&lang) = languages.first() {
                if let Ok(sn) = handle.read_serial_number_string(lang, desc, timeout) {
                    return sn == target;
                }
            }
        }
    }
    false
}

/// Find a connected device that is ALREADY in AOA accessory mode (0x18D1:0x2D00 / 0x2D01).
pub fn find_active_accessory<T: UsbContext>(
    context: &T,
    target_serial: Option<&str>,
) -> Result<Option<(Device<T>, DeviceDescriptor)>, PocketBridgeError> {
    let devices = context.devices().map_err(|e| {
        PocketBridgeError::ConnectionFailed(format!("Failed to enumerate USB devices: {e}"))
    })?;

    for dev in devices.iter() {
        if let Ok(desc) = dev.device_descriptor() {
            if desc.vendor_id() == GOOGLE_VID && is_aoa_pid(desc.product_id()) {
                if let Some(target) = target_serial {
                    if !device_matches_serial(&dev, &desc, target) {
                        continue;
                    }
                }
                return Ok(Some((dev, desc)));
            }
        }
    }
    Ok(None)
}

/// Find an attached Android candidate device suitable for the AOA 2.0 handshake.
pub fn find_candidate_device<T: UsbContext>(
    context: &T,
    target_serial: Option<&str>,
) -> Result<Option<(Device<T>, DeviceDescriptor)>, PocketBridgeError> {
    let devices = context.devices().map_err(|e| {
        PocketBridgeError::ConnectionFailed(format!("Failed to enumerate USB devices: {e}"))
    })?;

    for dev in devices.iter() {
        if let Ok(desc) = dev.device_descriptor() {
            let vid = desc.vendor_id();
            let pid = desc.product_id();

            // Skip devices that are already in AOA accessory mode
            if vid == GOOGLE_VID && is_aoa_pid(pid) {
                continue;
            }

            let is_candidate = KNOWN_ANDROID_VIDS.contains(&vid) || is_adb_device(&dev);
            if is_candidate {
                if let Some(target) = target_serial {
                    if !device_matches_serial(&dev, &desc, target) {
                        continue;
                    }
                }
                return Ok(Some((dev, desc)));
            }
        }
    }
    Ok(None)
}

/// Poll the USB bus asynchronously every `poll_interval` (default 100ms) until an accessory device
/// re-enumerates under Google VID 0x18D1, or until `timeout` expires.
pub async fn wait_for_accessory_reenumeration<T: UsbContext>(
    context: &T,
    timeout: Duration,
    poll_interval: Duration,
    target_serial: Option<&str>,
) -> Result<Device<T>, PocketBridgeError> {
    let start_time = std::time::Instant::now();

    loop {
        tokio::time::sleep(poll_interval).await;

        if let Ok(Some((device, desc))) = find_active_accessory(context, target_serial) {
            info!(
                "AOA accessory device detected on USB bus: {:04x}:{:04x} (Bus {} Dev {}) after {:.2}s",
                desc.vendor_id(),
                desc.product_id(),
                device.bus_number(),
                device.address(),
                start_time.elapsed().as_secs_f64()
            );
            return Ok(device);
        }

        if start_time.elapsed() >= timeout {
            return Err(PocketBridgeError::ConnectionFailed(format!(
                "Timed out after {:.1}s waiting for Android device to re-enumerate in AOA accessory mode (0x18D1:0x2D00/0x2D01)",
                timeout.as_secs_f64()
            )));
        }
    }
}

/// Discover Bulk IN and Bulk OUT endpoints exclusively on **Interface 0**.
///
/// Under AOA 2.0 with ADB enabled (PID 0x2D01), Interface 0 hosts the raw accessory
/// bulk endpoints, while Interface 1 hosts ADB.
///
/// STRICT REQUIREMENT: Only Interface 0 is inspected. Interface 1 is never claimed or modified.
pub fn find_interface_0_endpoints<T: UsbContext>(
    device: &Device<T>,
) -> Result<(u8, u8, u16, u16), PocketBridgeError> {
    let config_desc = device
        .active_config_descriptor()
        .or_else(|_| device.config_descriptor(0))
        .map_err(|e| {
            PocketBridgeError::ConnectionFailed(format!(
                "Failed to retrieve active USB config descriptor: {e}"
            ))
        })?;

    for interface in config_desc.interfaces() {
        for iface_desc in interface.descriptors() {
            // STRICT REQUIREMENT: Only inspect Interface 0 (AOA bulk endpoints).
            // Interface 1 is left untouched for host ADB daemon coexistence.
            if iface_desc.interface_number() != 0 {
                continue;
            }

            let mut in_ep = None;
            let mut out_ep = None;

            for ep in iface_desc.endpoint_descriptors() {
                if ep.transfer_type() == TransferType::Bulk {
                    match ep.direction() {
                        Direction::In => in_ep = Some((ep.address(), ep.max_packet_size())),
                        Direction::Out => out_ep = Some((ep.address(), ep.max_packet_size())),
                    }
                }
            }

            if let (Some((in_addr, in_max)), Some((out_addr, out_max))) = (in_ep, out_ep) {
                return Ok((in_addr, out_addr, in_max, out_max));
            }
        }
    }

    Err(PocketBridgeError::ConnectionFailed(
        "Interface 0 did not contain matching Bulk IN and Bulk OUT endpoints".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_aoa_pid_matching() {
        assert!(is_aoa_pid(0x2D00)); // Accessory
        assert!(is_aoa_pid(0x2D01)); // Accessory + ADB
        assert!(is_aoa_pid(0x2D02)); // Audio
        assert!(is_aoa_pid(0x2D03)); // Audio + ADB
        assert!(is_aoa_pid(0x2D04)); // Accessory + Audio
        assert!(is_aoa_pid(0x2D05)); // Accessory + Audio + ADB

        // Non-AOA PIDs must not match
        assert!(!is_aoa_pid(0x6864)); // Samsung ADB composite
        assert!(!is_aoa_pid(0x6860)); // Samsung MTP
        assert!(!is_aoa_pid(0x4ee1)); // Nexus ADB
        assert!(!is_aoa_pid(0x0001));
    }

    #[test]
    fn test_known_android_vids() {
        assert!(KNOWN_ANDROID_VIDS.contains(&0x04e8)); // Samsung
        assert!(KNOWN_ANDROID_VIDS.contains(&0x18d1)); // Google
        assert!(KNOWN_ANDROID_VIDS.contains(&0x2717)); // Xiaomi
        assert!(KNOWN_ANDROID_VIDS.contains(&0x2a70)); // OnePlus
    }
}
