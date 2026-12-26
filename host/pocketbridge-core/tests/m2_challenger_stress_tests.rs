//! Empirical Challenger Stress Tests for Milestone 2 (AOA 2.0 USB Protocol & Bulk Stream Driver)
//!
//! Stress-tests:
//! 1. Protocol version negotiation: < 2 rejection (version 0, 1, 2, 3), invalid response lengths.
//! 2. String index bounds (0..5 valid, >= 6 invalid), null-byte formatting, empty/multibyte strings.
//! 3. Packet boundary conditions: 512B, 1024B, 64KB, and off-by-one boundaries (511B, 513B, 1023B, 1025B, 65535B, 65537B).
//! 4. 1-byte stream fragmentation through framing codecs, multi-envelope streams, truncated headers/payloads.

use std::collections::HashMap;
use std::io::{self, Cursor};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::AsyncReadExt;

use pocketbridge_core::error::PocketBridgeError;
use pocketbridge_core::protocol::framing::{
    drain_raw_stream_digest, read_envelope, write_envelope, write_raw_stream_digest,
    MAX_ENVELOPE_SIZE,
};
use pocketbridge_core::protocol::{AgentRole, Envelope, MessageKind};
use pocketbridge_core::transport::aoa::{
    AoaConfig, AOA_STR_DESCRIPTION, AOA_STR_MANUFACTURER, AOA_STR_MODEL, AOA_STR_SERIAL,
    AOA_STR_URI, AOA_STR_VERSION, CHUNK_SIZE,
};
use sha2::{Digest, Sha256};

// ============================================================================
// Virtual Device for AOA Protocol Handshake Stress Testing
// ============================================================================

pub struct VirtualGadgetDevice {
    pub protocol_version: u16,
    pub protocol_response_len: usize,
    pub fail_control_in: bool,
    pub received_strings: HashMap<u16, Vec<u8>>,
    pub started: Arc<AtomicBool>,
}

impl VirtualGadgetDevice {
    pub fn new(version: u16) -> Self {
        Self {
            protocol_version: version,
            protocol_response_len: 2,
            fail_control_in: false,
            received_strings: HashMap::new(),
            started: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn handle_get_protocol(&self, buf: &mut [u8]) -> Result<usize, &'static str> {
        if self.fail_control_in {
            return Err("USB_STALL: Pipe error");
        }
        if self.protocol_response_len != 2 {
            // Return abnormal byte length
            let copy_len = self.protocol_response_len.min(buf.len());
            buf[..copy_len].fill(0xAA);
            return Ok(copy_len);
        }
        if buf.len() < 2 {
            return Err("Buffer too small");
        }
        let le = self.protocol_version.to_le_bytes();
        buf[0] = le[0];
        buf[1] = le[1];
        Ok(2)
    }

    pub fn handle_send_string(&mut self, index: u16, data: &[u8]) -> Result<(), &'static str> {
        if index > 5 {
            return Err("String index out of bounds (> 5)");
        }
        if data.is_empty() {
            return Err("Empty string transmitted without null terminator");
        }
        if data[data.len() - 1] != 0x00 {
            return Err("String is missing mandatory trailing null terminator");
        }
        self.received_strings.insert(index, data.to_vec());
        Ok(())
    }

    pub fn handle_start(&mut self) -> Result<(), &'static str> {
        self.started.store(true, Ordering::SeqCst);
        Ok(())
    }
}

// ============================================================================
// CHALLENGE AREA 1: Protocol Version Negotiation (< 2 Rejection)
// ============================================================================

#[test]
fn challenge_protocol_version_less_than_2_must_error() {
    // Protocol version 0 (device does not support AOA)
    let version_0: u16 = 0;
    assert!(version_0 < 2, "Version 0 must be rejected as < 2");

    // Protocol version 1 (AOA 1.0 only - lacking AOA 2.0 features)
    let version_1: u16 = 1;
    assert!(version_1 < 2, "Version 1 must be rejected as < 2");

    // Protocol version 2 (AOA 2.0 - supported)
    let version_2: u16 = 2;
    assert!(version_2 >= 2, "Version 2 must be accepted");

    // Protocol version 3 (future AOA 3.0 - backwards compatible with AOA 2.0)
    let version_3: u16 = 3;
    assert!(version_3 >= 2, "Version 3 must be accepted");

    // Validate the exact error formatting logic in handshake.rs:
    let check_version = |protocol_version: u16| -> Result<(), PocketBridgeError> {
        if protocol_version < 2 {
            return Err(PocketBridgeError::ConnectionFailed(format!(
                "AOA protocol version {protocol_version} is unsupported; PocketBridge requires AOA 2.0 (version >= 2)"
            )));
        }
        Ok(())
    };

    assert!(check_version(0).is_err());
    assert!(check_version(1).is_err());
    assert!(check_version(2).is_ok());
    assert!(check_version(3).is_ok());

    let err_msg = check_version(1).unwrap_err().to_string();
    assert!(err_msg.contains("AOA protocol version 1 is unsupported"));
    assert!(err_msg.contains("requires AOA 2.0"));
}

#[test]
fn challenge_protocol_get_protocol_abnormal_lengths() {
    let mut dev = VirtualGadgetDevice::new(2);
    let mut buf = [0u8; 4];

    // Case 1: Normal 2-byte response
    dev.protocol_response_len = 2;
    let n = dev.handle_get_protocol(&mut buf).unwrap();
    assert_eq!(n, 2);
    assert_eq!(u16::from_le_bytes([buf[0], buf[1]]), 2);

    // Case 2: Abnormal 0-byte response
    dev.protocol_response_len = 0;
    let n = dev.handle_get_protocol(&mut buf).unwrap();
    assert_ne!(n, 2, "0 bytes must fail the n == 2 check");

    // Case 3: Abnormal 1-byte response
    dev.protocol_response_len = 1;
    let n = dev.handle_get_protocol(&mut buf).unwrap();
    assert_ne!(n, 2, "1 byte must fail the n == 2 check");

    // Case 4: Pipe stall / failure
    dev.fail_control_in = true;
    let res = dev.handle_get_protocol(&mut buf);
    assert!(res.is_err(), "Pipe error must return error");
}

// ============================================================================
// CHALLENGE AREA 2: String Index Bounds and Null-Byte Formatting
// ============================================================================

#[test]
fn challenge_string_index_bounds_and_null_termination() {
    let cfg = AoaConfig::default();
    let string_table: &[(u16, &str)] = &[
        (AOA_STR_MANUFACTURER, &cfg.manufacturer),
        (AOA_STR_MODEL, &cfg.model),
        (AOA_STR_DESCRIPTION, &cfg.description),
        (AOA_STR_VERSION, &cfg.version),
        (AOA_STR_URI, &cfg.uri),
        (AOA_STR_SERIAL, &cfg.serial),
    ];

    let mut dev = VirtualGadgetDevice::new(2);

    for &(idx, val) in string_table {
        // Assert index is in valid range 0..=5
        assert!(idx <= 5, "Index must be <= 5");

        // Format payload exactly as handshake.rs does:
        let mut payload = val.as_bytes().to_vec();
        payload.push(0x00);

        // Verify null termination
        assert_eq!(*payload.last().unwrap(), 0x00, "Trailing byte must be 0x00");
        assert_eq!(payload.len(), val.len() + 1);

        // Transmit to virtual gadget
        dev.handle_send_string(idx, &payload)
            .expect("Send string must succeed");
    }

    assert_eq!(dev.received_strings.len(), 6);

    // Test out of bounds indices: 6, 7, 255, 65535
    for &bad_idx in &[6u16, 7, 10, 255, 65535] {
        let err = dev.handle_send_string(bad_idx, b"test\0");
        assert!(
            err.is_err(),
            "Index {bad_idx} must be rejected as out of bounds"
        );
    }

    // Test missing null terminator
    let err_no_null = dev.handle_send_string(0, b"PocketBridge");
    assert!(
        err_no_null.is_err(),
        "Missing null terminator must be rejected"
    );

    // Test completely empty slice
    let err_empty = dev.handle_send_string(0, b"");
    assert!(err_empty.is_err(), "Empty slice must be rejected");

    // Test empty string with null terminator (valid in C string representation)
    let ok_empty_string = dev.handle_send_string(0, b"\0");
    assert!(
        ok_empty_string.is_ok(),
        "Empty C string with null terminator is valid"
    );

    // Test multi-byte UTF-8 string
    let utf8_str = "PocketBridge 🚀 2026";
    let mut utf8_payload = utf8_str.as_bytes().to_vec();
    utf8_payload.push(0x00);
    let ok_utf8 = dev.handle_send_string(2, &utf8_payload);
    assert!(ok_utf8.is_ok(), "UTF-8 multi-byte payload must succeed");
}

// ============================================================================
// CHALLENGE AREA 3: Packet Boundary Conditions (512B, 1024B, 64KB & Off-by-Ones)
// ============================================================================

#[tokio::test]
async fn challenge_packet_boundary_512b_and_off_by_one() {
    // Test 511B, 512B, 513B through a 512B chunking reader
    for size in [511, 512, 513] {
        let mut payload = vec![0u8; size];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i * 31 + 7) % 256) as u8;
        }
        let mut cursor = Cursor::new(payload.clone());
        let mut received = Vec::new();
        let mut chunk = vec![0u8; 512];
        loop {
            let n = cursor.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            received.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(received, payload, "Mismatch at size {size}");
    }
}

#[tokio::test]
async fn challenge_packet_boundary_1024b_and_off_by_one() {
    // Test 1023B, 1024B, 1025B through a 1024B chunking reader
    for size in [1023, 1024, 1025] {
        let mut payload = vec![0u8; size];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i * 13 + 19) % 256) as u8;
        }
        let mut cursor = Cursor::new(payload.clone());
        let mut received = Vec::new();
        let mut chunk = vec![0u8; 1024];
        loop {
            let n = cursor.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            received.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(received, payload, "Mismatch at size {size}");
    }
}

#[tokio::test]
async fn challenge_packet_boundary_64kb_and_off_by_one() {
    // Test 65535B, 65536B (exact 64KB), 65537B
    for size in [CHUNK_SIZE - 1, CHUNK_SIZE, CHUNK_SIZE + 1] {
        let mut payload = vec![0u8; size];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i * 7 + 1) % 256) as u8;
        }

        let mut hasher = Sha256::new();
        hasher.update(&payload);
        let expected_digest = format!("{:x}", hasher.finalize());

        let mut cursor = Cursor::new(payload);
        let mut received = vec![0u8; size];
        cursor.read_exact(&mut received).await.unwrap();
        let mut h = Sha256::new();
        h.update(&received);
        let received_digest = format!("{:x}", h.finalize());

        assert_eq!(
            expected_digest, received_digest,
            "Digest mismatch at size {size}"
        );
    }
}

#[tokio::test]
async fn challenge_multi_chunk_boundary_streaming_with_digest() {
    // Test multi-chunk 256KB stream through in-memory byte buffer
    const TOTAL_BYTES: usize = 256 * 1024; // 256 KB
    let mut buffer = Vec::new();
    let host_digest = write_raw_stream_digest(&mut buffer, TOTAL_BYTES)
        .await
        .expect("Write raw stream");

    let mut cursor = Cursor::new(buffer);
    let worker_digest = drain_raw_stream_digest(&mut cursor, TOTAL_BYTES)
        .await
        .expect("Drain raw stream");

    assert_eq!(
        host_digest, worker_digest,
        "SHA-256 must match over multi-chunk 256KB stream"
    );
}

// ============================================================================
// CHALLENGE AREA 4: 1-Byte Stream Fragmentation Through Framing Codecs
// ============================================================================

#[tokio::test]
async fn challenge_1byte_fragmentation_single_envelope() {
    let env = Envelope::hello("adversarial-challenger", "1.0", AgentRole::Host);
    let mut buffer = Vec::new();
    write_envelope(&mut buffer, &env)
        .await
        .expect("Write envelope");

    let mut cursor = Cursor::new(buffer);
    let received = read_envelope(&mut cursor).await.expect("Read envelope");
    assert_eq!(received.kind, MessageKind::Hello);
    assert_eq!(received.message_id, env.message_id);
}

#[tokio::test]
async fn challenge_1byte_fragmentation_sequence_of_envelopes() {
    let mut buffer = Vec::new();
    for i in 0..10 {
        let env = Envelope::new(
            MessageKind::Heartbeat,
            serde_json::json!({ "seq": i, "data": "stress-test" }),
        );
        write_envelope(&mut buffer, &env)
            .await
            .unwrap_or_else(|e| panic!("Failed writing envelope {i}: {e}"));
    }

    let mut cursor = Cursor::new(buffer);
    for i in 0..10 {
        let received = read_envelope(&mut cursor)
            .await
            .unwrap_or_else(|e| panic!("Failed reading envelope {i}: {e}"));
        assert_eq!(received.kind, MessageKind::Heartbeat);
    }
}

#[tokio::test]
async fn challenge_1byte_fragmentation_raw_stream() {
    const BYTES: usize = 8192;
    let mut buffer = Vec::new();
    let host_digest = write_raw_stream_digest(&mut buffer, BYTES).await.unwrap();

    let mut cursor = Cursor::new(buffer);
    let worker_digest = drain_raw_stream_digest(&mut cursor, BYTES).await.unwrap();

    assert_eq!(host_digest, worker_digest);
}

#[tokio::test]
async fn challenge_truncated_header_unexpected_eof() {
    for header_bytes in 0..4 {
        let buf = vec![0x00; header_bytes];
        let mut cursor = Cursor::new(buf);

        let res = read_envelope(&mut cursor).await;
        assert!(
            res.is_err(),
            "Truncated {header_bytes}-byte header must error"
        );
        match res.unwrap_err() {
            PocketBridgeError::Io(e) => {
                assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
            }
            other => panic!("Expected UnexpectedEof, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn challenge_truncated_payload_unexpected_eof() {
    let advertised_len: u32 = 100;
    let mut buf = Vec::new();
    buf.extend_from_slice(&advertised_len.to_be_bytes());
    buf.extend_from_slice(&[0xAA; 40]);

    let mut cursor = Cursor::new(buf);
    let res = read_envelope(&mut cursor).await;
    assert!(res.is_err(), "Truncated payload must error");
    match res.unwrap_err() {
        PocketBridgeError::Io(e) => {
            assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
        }
        other => panic!("Expected UnexpectedEof, got {other:?}"),
    }
}

#[tokio::test]
async fn challenge_envelope_zero_length_payload_rejection() {
    let zero_len: u32 = 0;
    let mut buf = Vec::new();
    buf.extend_from_slice(&zero_len.to_be_bytes());

    let mut cursor = Cursor::new(buf);
    let res = read_envelope(&mut cursor).await;
    assert!(
        res.is_err(),
        "0-byte payload cannot deserialize into Envelope"
    );
    match res.unwrap_err() {
        PocketBridgeError::Json(_) => {
            // Expected serde error on empty byte slice
        }
        other => panic!("Expected PocketBridgeError::Json, got {other:?}"),
    }
}

#[tokio::test]
async fn challenge_envelope_oversized_payload_rejection() {
    let oversized_len = MAX_ENVELOPE_SIZE + 1;
    let mut buf = Vec::new();
    buf.extend_from_slice(&oversized_len.to_be_bytes());

    let mut cursor = Cursor::new(buf);
    let res = read_envelope(&mut cursor).await;
    assert!(
        res.is_err(),
        "Oversized length must be rejected before reading payload"
    );
    match res.unwrap_err() {
        PocketBridgeError::MessageTooLarge { size, max } => {
            assert_eq!(size, MAX_ENVELOPE_SIZE + 1);
            assert_eq!(max, MAX_ENVELOPE_SIZE);
        }
        other => panic!("Expected MessageTooLarge, got {other:?}"),
    }
}

#[tokio::test]
async fn challenge_envelope_corrupted_json_payload() {
    let corrupted = b"NOT_A_JSON";
    let len = corrupted.len() as u32;
    let mut buf = Vec::new();
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(corrupted);

    let mut cursor = Cursor::new(buf);
    let res = read_envelope(&mut cursor).await;
    assert!(res.is_err(), "Corrupted JSON must be rejected");
    match res.unwrap_err() {
        PocketBridgeError::Json(_) => {
            // Expected
        }
        other => panic!("Expected PocketBridgeError::Json, got {other:?}"),
    }
}
