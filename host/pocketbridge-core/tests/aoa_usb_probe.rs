use rusb::UsbContext;

#[test]
fn test_probe_usb_devices() {
    let context = match rusb::Context::new() {
        Ok(ctx) => ctx,
        Err(e) => {
            println!("Skipping USB device probe: no host USB subsystem available ({e})");
            return;
        }
    };
    let devices = match context.devices() {
        Ok(devs) => devs,
        Err(e) => {
            println!("Skipping USB device probe: no host USB subsystem available ({e})");
            return;
        }
    };
    println!("Found {} devices", devices.len());
    for dev in devices.iter() {
        let desc = dev.device_descriptor().expect("Device descriptor");
        println!(
            "Device: {:04x}:{:04x} (Bus {} Dev {})",
            desc.vendor_id(),
            desc.product_id(),
            dev.bus_number(),
            dev.address()
        );
        if desc.vendor_id() == 0x04e8 || desc.vendor_id() == 0x18d1 {
            println!(
                "  Found Android candidate: {:04x}:{:04x}",
                desc.vendor_id(),
                desc.product_id()
            );
            match dev.open() {
                Ok(handle) => {
                    println!("  Successfully opened device handle!");
                    let mut version_buf = [0u8; 2];
                    // Request 51: Get protocol
                    match handle.read_control(
                        0xC0, // LIBUSB_ENDPOINT_IN | LIBUSB_REQUEST_TYPE_VENDOR | LIBUSB_RECIPIENT_DEVICE
                        51,
                        0,
                        0,
                        &mut version_buf,
                        std::time::Duration::from_millis(1000),
                    ) {
                        Ok(n) => {
                            let proto = u16::from_le_bytes(version_buf);
                            println!("  AOA protocol version: {} (read {} bytes)", proto, n);
                        }
                        Err(e) => {
                            println!("  AOA protocol version query error: {}", e);
                        }
                    }
                }
                Err(e) => {
                    println!("  Failed to open device handle: {}", e);
                }
            }
        }
    }
}
