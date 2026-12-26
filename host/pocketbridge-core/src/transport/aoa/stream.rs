//! High-throughput asynchronous bulk streaming driver for Android Open Accessory (AOA 2.0).
//!
//! Provides `AoaStream`, implementing Tokio's `AsyncRead + AsyncWrite + Unpin`.
//! Uses dedicated OS worker threads (`aoa-bulk-reader` and `aoa-bulk-writer`)
//! coupled to an async socket bridge providing 64KB chunking and hardware backpressure
//! without stalling Tokio runtime threads.

use rusb::{Device, DeviceHandle, UsbContext};
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tracing::{debug, error, warn};

use super::device::find_interface_0_endpoints;
use super::AoaConfig;
use crate::error::PocketBridgeError;

pub const CHUNK_SIZE: usize = 64 * 1024; // 64 KB standard chunk buffer

/// Lightweight cooperative cancellation token usable across threads and async tasks.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    inner: Arc<AtomicBool>,
}

impl CancellationToken {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.inner.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.load(Ordering::SeqCst)
    }
}

/// Abstract interface to cleanly release claimed USB interfaces on Drop.
pub trait UsbHandleCleaner: Send + Sync {
    fn release_iface(&self, iface: u8) -> Result<(), rusb::Error>;
}

struct DeviceHandleCleaner<T: UsbContext> {
    handle: Arc<DeviceHandle<T>>,
}

impl<T: UsbContext> UsbHandleCleaner for DeviceHandleCleaner<T> {
    fn release_iface(&self, iface: u8) -> Result<(), rusb::Error> {
        self.handle.release_interface(iface)
    }
}

/// Bidirectional asynchronous bulk streaming pipe backed by AOA USB endpoints.
pub struct AoaStream {
    inner: tokio::net::UnixStream,
    cleaner: Option<Arc<dyn UsbHandleCleaner>>,
    iface_num: u8,
    cancel_token: CancellationToken,
    #[allow(dead_code)]
    writer_thread: Option<std::thread::JoinHandle<()>>,
    #[allow(dead_code)]
    reader_thread: Option<std::thread::JoinHandle<()>>,
}

impl AoaStream {
    /// Create a new asynchronous AOA bulk stream from an open USB device handle.
    pub fn new<T: UsbContext + 'static>(
        handle: DeviceHandle<T>,
        iface_num: u8,
        in_ep: u8,
        out_ep: u8,
        config: &AoaConfig,
    ) -> Result<Self, PocketBridgeError> {
        // Drain any stale pending packets from previous sessions on Interface 0
        let mut drain_buf = [0u8; 4096];
        while let Ok(n) =
            handle.read_bulk(in_ep, &mut drain_buf, std::time::Duration::from_millis(25))
        {
            if n == 0 {
                break;
            }
            debug!("Drained {} stale bytes from AOA USB IN endpoint", n);
        }

        let (client_std, bridge_sock) =
            std::os::unix::net::UnixStream::pair().map_err(PocketBridgeError::Io)?;

        client_std
            .set_nonblocking(true)
            .map_err(PocketBridgeError::Io)?;
        let client = tokio::net::UnixStream::from_std(client_std).map_err(PocketBridgeError::Io)?;

        let mut bridge_reader = bridge_sock.try_clone().map_err(PocketBridgeError::Io)?;
        let mut bridge_writer = bridge_sock;

        let handle_arc = Arc::new(handle);
        let cleaner: Arc<dyn UsbHandleCleaner> = Arc::new(DeviceHandleCleaner {
            handle: Arc::clone(&handle_arc),
        });
        let cancel_token = CancellationToken::new();

        // 1. Writer Thread: reads from UnixStream bridge and writes bulk OUT chunks to USB
        let handle_out = Arc::clone(&handle_arc);
        let cancel_out = cancel_token.clone();
        let write_timeout = config.write_timeout;

        let writer_thread = std::thread::Builder::new()
            .name("aoa-bulk-writer".into())
            .spawn(move || {
                use std::io::Read;
                debug!("AOA bulk writer thread started (out_ep: 0x{:02x})", out_ep);
                let mut buf = vec![0u8; CHUNK_SIZE];

                while !cancel_out.is_cancelled() {
                    let n = match bridge_reader.read(&mut buf) {
                        Ok(0) => break, // EOF: async client closed stream
                        Ok(n) => n,
                        Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };

                    let mut written = 0;
                    let mut failed = false;
                    while written < n {
                        if cancel_out.is_cancelled() {
                            failed = true;
                            break;
                        }

                        match handle_out.write_bulk(out_ep, &buf[written..n], write_timeout) {
                            Ok(w) if w > 0 => {
                                written += w;
                                if written == n && (n % 512 == 0) {
                                    let _ = handle_out.write_bulk(out_ep, &[], write_timeout);
                                }
                            }
                            Ok(_) => {
                                warn!("USB write_bulk returned 0 bytes transferred");
                                failed = true;
                                break;
                            }
                            Err(rusb::Error::NoDevice) => {
                                warn!("AOA USB device disconnected during bulk write");
                                failed = true;
                                break;
                            }
                            Err(rusb::Error::Timeout) => {
                                error!("AOA USB bulk write timed out after {:?}", write_timeout);
                                failed = true;
                                break;
                            }
                            Err(e) => {
                                error!("AOA USB bulk write error: {e}");
                                failed = true;
                                break;
                            }
                        }
                    }

                    if failed {
                        break;
                    }
                }
                let _ = bridge_reader.shutdown(std::net::Shutdown::Both);
                debug!("AOA bulk writer thread terminated");
            })
            .map_err(|e| {
                PocketBridgeError::ConnectionFailed(format!(
                    "Failed to spawn AOA writer thread: {e}"
                ))
            })?;

        // 2. Reader Thread: reads bulk IN chunks from USB and writes to UnixStream bridge
        let handle_in = Arc::clone(&handle_arc);
        let cancel_in = cancel_token.clone();
        let read_timeout = config.read_timeout;

        let reader_thread = std::thread::Builder::new()
            .name("aoa-bulk-reader".into())
            .spawn(move || {
                use std::io::Write;
                debug!("AOA bulk reader thread started (in_ep: 0x{:02x})", in_ep);
                let mut buf = vec![0u8; CHUNK_SIZE];

                while !cancel_in.is_cancelled() {
                    match handle_in.read_bulk(in_ep, &mut buf, read_timeout) {
                        Ok(n) if n > 0 => {
                            // Forward chunk into bridge socket. If socket buffer is full,
                            // this blocks in kernel, halting USB reads (hardware backpressure!).
                            if bridge_writer.write_all(&buf[..n]).is_err() {
                                break; // Client closed or error
                            }
                        }
                        Ok(_) => {
                            // 0 bytes (ZLP), continue
                        }
                        Err(rusb::Error::Timeout) => {
                            // Idle heartbeat tick (e.g. 500ms): loop to check cancellation
                            continue;
                        }
                        Err(rusb::Error::NoDevice) => {
                            warn!("AOA USB device disconnected during bulk read");
                            break;
                        }
                        Err(e) => {
                            warn!("AOA USB bulk read error: {e}");
                            break;
                        }
                    }
                }
                let _ = bridge_writer.shutdown(std::net::Shutdown::Write);
                debug!("AOA bulk reader thread terminated");
            })
            .map_err(|e| {
                PocketBridgeError::ConnectionFailed(format!(
                    "Failed to spawn AOA reader thread: {e}"
                ))
            })?;

        Ok(Self {
            inner: client,
            cleaner: Some(cleaner),
            iface_num,
            cancel_token,
            writer_thread: Some(writer_thread),
            reader_thread: Some(reader_thread),
        })
    }

    /// Access the cooperative cancellation token.
    pub fn cancel_token(&self) -> &CancellationToken {
        &self.cancel_token
    }

    /// Abort active transfers and signal background threads to terminate.
    pub fn cancel(&self) {
        self.cancel_token.cancel();
    }
}

/// Open an AOA accessory stream by claiming strictly Interface 0.
pub fn open_accessory_stream<T: UsbContext + 'static>(
    device: &Device<T>,
    config: &AoaConfig,
) -> Result<AoaStream, PocketBridgeError> {
    let (in_ep, out_ep, in_max, out_max) = find_interface_0_endpoints(device)?;
    debug!(
        "Interface 0 endpoints discovered: IN=0x{:02x} (max {}B), OUT=0x{:02x} (max {}B)",
        in_ep, in_max, out_ep, out_max
    );

    let handle = device.open().map_err(|e| {
        PocketBridgeError::ConnectionFailed(format!("Failed to open AOA accessory USB device: {e}"))
    })?;

    #[cfg(target_os = "linux")]
    {
        let _ = handle.set_auto_detach_kernel_driver(true);
    }

    // STRICT REQUIREMENT: Claim ONLY Interface 0
    handle.claim_interface(0).map_err(|e| {
        PocketBridgeError::ConnectionFailed(format!("Failed to claim AOA Interface 0: {e}"))
    })?;

    AoaStream::new(handle, 0, in_ep, out_ep, config)
}

impl Drop for AoaStream {
    fn drop(&mut self) {
        // 1. Signal background worker threads
        self.cancel_token.cancel();

        // 2. Explicitly release Interface 0: immediately aborts in-flight URBs in the kernel
        if let Some(cleaner) = self.cleaner.take() {
            debug!("Releasing AOA USB interface {}", self.iface_num);
            let _ = cleaner.release_iface(self.iface_num);
        }
    }
}

impl AsyncRead for AoaStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for AoaStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.cancel_token.cancel();
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cancellation_token() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }

    #[tokio::test]
    async fn test_aoa_hardware_absence_error() {
        let config = AoaConfig::default();
        let transport = crate::transport::AoaTransport::new(config);
        // On headless / CI host without physical Android USB hardware attached,
        // attempting to connect truthfully fails without mock emulation.
        if !transport.check_available() {
            let res = transport.connect().await;
            assert!(
                res.is_err(),
                "Expected error when no physical USB device is connected"
            );
            let err_msg = match res {
                Err(e) => e.to_string(),
                Ok(_) => unreachable!(),
            };
            assert!(
                err_msg.contains("No compatible Android device")
                    || err_msg.contains("USB")
                    || err_msg.contains("Failed to initialize USB context"),
                "Unexpected error message: {err_msg}"
            );
        }
    }
}
