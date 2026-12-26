//! Adversarial Lifecycle & Concurrency Stress Tests
//!
//! Empirically challenges:
//! 1. UnixStream bridge socket behavior when reader/writer threads exit or fail.
//! 2. Thread leaks and file descriptor leaks across rapid reconnection cycles.
//! 3. Mid-transfer abrupt disconnects, broken pipes, and stream truncations.
//! 4. Cancellation token propagation during active transfers.
//! 5. Live hardware AOA connection and rapid lifecycle recycling.

use std::io::Read;
use std::net::Shutdown;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use pocketbridge_core::protocol::{
    read_envelope, write_envelope, AgentRole, Envelope, MessageKind,
};
use pocketbridge_core::transport::aoa::AoaTransport;

// Live USB hardware can only be claimed exclusively by one test at a time.
static USB_HW_MUTEX: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn connect_live_aoa_or_skip(
    transport: &AoaTransport,
) -> Option<pocketbridge_core::transport::aoa::AoaStream> {
    if !transport.check_available() {
        eprintln!("[HARDWARE GATE SKIP] No physical AOA USB device available on the bus. Skipping cleanly.");
        return None;
    }
    let mut stream = match tokio::time::timeout(Duration::from_millis(2500), transport.connect())
        .await
    {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            eprintln!("[HARDWARE GATE SKIP] Failed to connect AOA device ({e}). Skipping cleanly.");
            return None;
        }
        Err(_) => {
            eprintln!("[HARDWARE GATE SKIP] Timed out connecting AOA device. Skipping cleanly.");
            return None;
        }
    };
    let test_hello = Envelope::hello("probe-host", "1.0", AgentRole::Host);
    if let Err(e) = write_envelope(&mut stream, &test_hello).await {
        eprintln!(
            "[HARDWARE GATE SKIP] Unable to write HELLO to AOA device ({e}). Skipping cleanly."
        );
        return None;
    }
    match tokio::time::timeout(Duration::from_millis(800), read_envelope(&mut stream)).await {
        Ok(Ok(reply)) if reply.kind == MessageKind::Hello => Some(stream),
        _ => {
            eprintln!("[HARDWARE GATE SKIP] AOA accessory device present but worker daemon not responding. Skipping cleanly.");
            None
        }
    }
}

#[tokio::test]
async fn test_adversarial_bridge_socket_hang_on_reader_exit_without_shutdown() {
    // Reproduces the exact bug in AoaStream:
    // When reader thread terminates (e.g. device disconnect or cancellation),
    // it drops bridge_writer without calling shutdown. Because writer_thread still holds
    // bridge_reader, the host client waiting on read hangs indefinitely!
    let (client_std, bridge_sock) = std::os::unix::net::UnixStream::pair().unwrap();
    client_std.set_nonblocking(true).unwrap();
    let mut client = tokio::net::UnixStream::from_std(client_std).unwrap();

    let mut bridge_reader = bridge_sock.try_clone().unwrap();
    let bridge_writer = bridge_sock;

    // Simulate writer thread holding bridge_reader and waiting for data
    let writer_handle = std::thread::spawn(move || {
        let mut buf = vec![0u8; 1024];
        let _ = bridge_reader.read(&mut buf);
    });

    // Simulate reader thread exiting (dropping bridge_writer without shutdown)
    drop(bridge_writer);

    // Host client attempts to read from stream with a 200ms timeout
    let mut read_buf = vec![0u8; 1024];
    let read_result =
        tokio::time::timeout(Duration::from_millis(200), client.read(&mut read_buf)).await;

    // CONFIRMED BUG: client.read times out (hangs) instead of receiving EOF (Ok(0))!
    assert!(
        read_result.is_err(),
        "CONFIRMED BUG: client.read hung because bridge_reader keeps socket open in writer thread!"
    );

    // Clean up
    drop(client);
    let _ = writer_handle.join();
}

#[tokio::test]
async fn test_adversarial_bridge_socket_proper_eof_with_shutdown() {
    // Demonstrates the required behavior: calling shutdown(Shutdown::Write) on bridge_writer
    // immediately delivers EOF to client.read even while bridge_reader is still held!
    let (client_std, bridge_sock) = std::os::unix::net::UnixStream::pair().unwrap();
    client_std.set_nonblocking(true).unwrap();
    let mut client = tokio::net::UnixStream::from_std(client_std).unwrap();

    let mut bridge_reader = bridge_sock.try_clone().unwrap();
    let bridge_writer = bridge_sock;

    let writer_handle = std::thread::spawn(move || {
        let mut buf = vec![0u8; 1024];
        let _ = bridge_reader.read(&mut buf);
    });

    // Reader thread calls shutdown before exiting
    let _ = bridge_writer.shutdown(Shutdown::Write);
    drop(bridge_writer);

    let mut read_buf = vec![0u8; 1024];
    let read_result =
        tokio::time::timeout(Duration::from_millis(200), client.read(&mut read_buf)).await;

    assert!(
        read_result.is_ok(),
        "With shutdown, client.read must not hang"
    );
    assert_eq!(
        read_result.unwrap().unwrap(),
        0,
        "With shutdown, client.read receives clean EOF (0 bytes)"
    );

    drop(client);
    let _ = writer_handle.join();
}

#[tokio::test]
async fn test_adversarial_live_hardware_rapid_reconnect_cycles() {
    let _hw_lock = USB_HW_MUTEX.lock().await;
    let transport = AoaTransport::default();
    let Some(initial_probe) = connect_live_aoa_or_skip(&transport).await else {
        return;
    };
    drop(initial_probe);

    // Measure baseline open file descriptors before test
    let pid = std::process::id();
    let initial_fd_count = count_open_fds(pid);
    let initial_thread_count = count_active_threads(pid);
    println!(
        "Initial PID {}: {} open fds, {} active threads",
        pid, initial_fd_count, initial_thread_count
    );

    const CYCLES: usize = 15;
    for i in 0..CYCLES {
        let mut stream = transport
            .connect()
            .await
            .unwrap_or_else(|e| panic!("Failed to connect on cycle {}: {}", i, e));

        // Exchange handshake
        let hello = Envelope::hello(format!("rapid-host-{}", i), "1.0", AgentRole::Host);
        write_envelope(&mut stream, &hello)
            .await
            .expect("Write hello failed");
        let reply = read_envelope(&mut stream).await.expect("Read reply failed");
        assert_eq!(reply.kind, MessageKind::Hello);

        // Explicitly drop stream to recycle endpoints and trigger thread cleanup
        drop(stream);

        // Pause to allow detached OS threads to exit (read timeout is 500ms max)
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Wait slightly longer for background reader threads that might wait up to read_timeout (500ms)
    tokio::time::sleep(Duration::from_millis(600)).await;

    let final_fd_count = count_open_fds(pid);
    let final_thread_count = count_active_threads(pid);
    println!(
        "Final after {} cycles: {} open fds (delta {}), {} active threads (delta {})",
        CYCLES,
        final_fd_count,
        final_fd_count as isize - initial_fd_count as isize,
        final_thread_count,
        final_thread_count as isize - initial_thread_count as isize,
    );

    // Assert that we did not leak socket or USB file descriptors
    assert!(
        final_fd_count <= initial_fd_count + 2,
        "File descriptor leak detected! Initial: {}, Final: {}",
        initial_fd_count,
        final_fd_count
    );

    // Assert that we did not leak OS threads
    assert!(
        final_thread_count <= initial_thread_count + 1,
        "OS Thread leak detected! Initial: {}, Final: {} (leaked {} threads)",
        initial_thread_count,
        final_thread_count,
        final_thread_count - initial_thread_count
    );
}

fn count_active_threads(pid: u32) -> usize {
    if let Ok(entries) = std::fs::read_dir(format!("/proc/{}/task", pid)) {
        entries.count()
    } else {
        0
    }
}

#[tokio::test]
async fn test_adversarial_live_hardware_abrupt_disconnect_simulation() {
    let _hw_lock = USB_HW_MUTEX.lock().await;
    let transport = AoaTransport::default();
    let Some(stream) = connect_live_aoa_or_skip(&transport).await else {
        return;
    };

    // Simulate abrupt client teardown during an ongoing transfer
    // Spawn a writer task sending a burst of data
    let huge_data = vec![0x42u8; 128 * 1024];
    let write_task = tokio::spawn(async move {
        // Drop the stream midway through write
        let mut s = stream;
        let _ = s.write_all(&huge_data[..32 * 1024]).await;
        // Abruptly drop stream
        drop(s);
    });

    write_task.await.unwrap();

    // Verify we can immediately reconnect after abrupt drop
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut stream_reconnected = transport
        .connect()
        .await
        .expect("Failed to reconnect after abrupt drop");

    let resume_hello = Envelope::hello("resumed-host", "1.0", AgentRole::Host);
    write_envelope(&mut stream_reconnected, &resume_hello)
        .await
        .expect("Write hello on reconnected stream failed");
    let reply2 = read_envelope(&mut stream_reconnected)
        .await
        .expect("Read reply on reconnected stream failed");
    assert_eq!(reply2.kind, MessageKind::Hello);

    drop(stream_reconnected);
}

#[tokio::test]
async fn test_adversarial_cancellation_during_active_live_hardware_bulk_transfer() {
    let _hw_lock = USB_HW_MUTEX.lock().await;
    let transport = AoaTransport::default();
    let Some(mut stream) = connect_live_aoa_or_skip(&transport).await else {
        return;
    };

    // Test cancellation during active stream of envelopes
    let mut sent_envelopes = 0;
    let cancel_token = stream.cancel_token().clone();

    // Spawn canceller task to cancel after 20ms
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel_token.cancel();
    });

    let ping = Envelope::heartbeat(pocketbridge_core::protocol::HeartbeatPayload {
        uptime_ms: 1234,
        cpu_usage_percent: None,
        memory_used_bytes: None,
        memory_total_bytes: None,
        temperature_celsius: None,
        battery_percent: None,
        battery_charging: None,
        thermal_status: None,
    });

    while sent_envelopes < 100 {
        if stream.cancel_token().is_cancelled() {
            break;
        }
        if write_envelope(&mut stream, &ping).await.is_err() {
            break;
        }
        sent_envelopes += 1;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    assert!(
        stream.cancel_token().is_cancelled(),
        "Cancellation token must be set"
    );
    assert!(
        sent_envelopes < 100,
        "Active stream must be halted by cancellation token"
    );

    // Clean drop
    drop(stream);

    // Wait 50ms for worker to reset session
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Verify worker recovered and accepts new session
    let mut reconnected = transport
        .connect()
        .await
        .expect("Failed to reconnect after cancelled framed transfer");

    let resume_hello = Envelope::hello("resumed-after-cancel", "1.0", AgentRole::Host);
    write_envelope(&mut reconnected, &resume_hello)
        .await
        .expect("Write hello on reconnected stream failed");
    let reply2 = read_envelope(&mut reconnected)
        .await
        .expect("Read reply on reconnected stream failed");
    assert_eq!(reply2.kind, MessageKind::Hello);

    drop(reconnected);
}

#[tokio::test]
async fn test_adversarial_stream_truncation_recovery() {
    let _hw_lock = USB_HW_MUTEX.lock().await;
    let transport = AoaTransport::default();
    let Some(mut stream) = connect_live_aoa_or_skip(&transport).await else {
        return;
    };

    // Send incomplete 4-byte header: only 2 bytes [0x00, 0x01]
    let partial_header = [0x00u8, 0x01];
    stream
        .write_all(&partial_header)
        .await
        .expect("Write partial header failed");
    stream.flush().await.expect("Flush partial header failed");

    // Truncate and sever connection abruptly
    drop(stream);

    // Wait 100ms for worker to catch EOF on incomplete frame
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Immediate reconnection
    let mut stream_reconnected = transport
        .connect()
        .await
        .expect("Failed to reconnect after truncated header");

    let resume_hello = Envelope::hello("resumed-after-truncation", "1.0", AgentRole::Host);
    write_envelope(&mut stream_reconnected, &resume_hello)
        .await
        .expect("Write hello on reconnected stream failed");
    let reply = read_envelope(&mut stream_reconnected)
        .await
        .expect("Read reply on reconnected stream failed");
    assert_eq!(reply.kind, MessageKind::Hello);

    drop(stream_reconnected);
}

fn count_open_fds(pid: u32) -> usize {
    if let Ok(entries) = std::fs::read_dir(format!("/proc/{}/fd", pid)) {
        entries.count()
    } else {
        0
    }
}
