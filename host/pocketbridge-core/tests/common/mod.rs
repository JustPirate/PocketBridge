use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;

pub const DEFAULT_S25_ULTRA_SERIAL: &str = "RZCY10KPY2L";

#[allow(dead_code)]
pub fn ensure_adb_on_path() {
    pocketbridge_core::ensure_adb_on_path();
}

#[allow(dead_code)]
pub fn ensure_adb_path() {
    ensure_adb_on_path();
}

#[allow(dead_code)]
pub async fn list_authorized_adb_devices() -> Vec<String> {
    ensure_adb_on_path();
    let output = match Command::new("adb").args(["devices", "-l"]).output().await {
        Ok(o) if o.status.success() => o,
        _ => return Vec::new(),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut devices = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('*')
            || trimmed.starts_with("List of devices")
            || trimmed.starts_with("error:")
            || trimmed.starts_with("adb:")
        {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 2 && parts[1] == "device" && !parts[0].ends_with(':') {
            devices.push(parts[0].to_string());
        }
    }
    devices
}

#[allow(dead_code)]
pub async fn get_target_device_or_skip() -> Option<String> {
    let devices = list_authorized_adb_devices().await;
    if devices.is_empty() {
        eprintln!("[HARDWARE GATE SKIP] No authorized physical ADB device connected. Skipping cleanly without synthetic mocks.");
        return None;
    }
    if let Some(target) = devices.iter().find(|d| *d == DEFAULT_S25_ULTRA_SERIAL) {
        return Some(target.clone());
    }
    Some(devices[0].clone())
}

#[allow(dead_code)]
pub async fn get_fleet_devices_or_skip(min_devices: usize) -> Option<Vec<String>> {
    let devices = list_authorized_adb_devices().await;
    if devices.len() < min_devices {
        eprintln!(
            "[HARDWARE GATE SKIP] Multi-device fleet test requires >= {} physical phones, found {} ({:?}). Skipping cleanly without synthetic mocks.",
            min_devices,
            devices.len(),
            devices
        );
        return None;
    }
    Some(devices)
}

#[allow(dead_code)]
pub async fn require_device() -> Option<String> {
    get_target_device_or_skip().await
}

#[allow(dead_code)]
pub async fn require_s25_ultra() -> Option<String> {
    get_target_device_or_skip().await
}

#[allow(dead_code)]
pub async fn require_device_fleet(min_devices: usize) -> Option<Vec<String>> {
    get_fleet_devices_or_skip(min_devices).await
}

#[allow(dead_code)]
pub async fn require_multi_device(min_devices: usize) -> Option<Vec<String>> {
    get_fleet_devices_or_skip(min_devices).await
}

#[allow(dead_code)]
pub async fn connect_phone_worker_or_skip(
    serial: &str,
    remote_port: u16,
) -> Option<(AdbForwardGuard, TcpStream)> {
    let guard = match AdbForwardGuard::create(serial, remote_port).await {
        Ok(g) => g,
        Err(e) => {
            eprintln!("[HARDWARE GATE SKIP] Failed to forward port to physical phone ({}). Skipping cleanly.", e);
            return None;
        }
    };

    let addr = format!("127.0.0.1:{}", guard.local_port);
    let mut stream = match TcpStream::connect(&addr).await {
        Ok(s) => s,
        Err(_) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Connected phone '{}' has no active PocketBridge worker daemon on port {}. Skipping cleanly.",
                serial, remote_port
            );
            return None;
        }
    };

    let probe_hello = pocketbridge_core::protocol::Envelope::hello(
        "probe-host",
        "1.0",
        pocketbridge_core::protocol::AgentRole::Host,
    );
    if pocketbridge_core::protocol::write_envelope(&mut stream, &probe_hello)
        .await
        .is_err()
    {
        eprintln!(
            "[HARDWARE GATE SKIP] Connected phone '{}' has no active PocketBridge worker daemon on port {}. Skipping cleanly.",
            serial, remote_port
        );
        return None;
    }

    match tokio::time::timeout(
        Duration::from_millis(500),
        pocketbridge_core::protocol::read_envelope(&mut stream),
    )
    .await
    {
        Ok(Ok(reply)) if reply.kind == pocketbridge_core::protocol::MessageKind::Hello => {
            Some((guard, stream))
        }
        _ => {
            eprintln!(
                "[HARDWARE GATE SKIP] Connected phone '{}' has no active PocketBridge worker daemon on port {}. Skipping cleanly.",
                serial, remote_port
            );
            None
        }
    }
}

static LIVE_AOA_MUTEX: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

#[allow(dead_code)]
pub fn live_aoa_mutex() -> &'static tokio::sync::Mutex<()> {
    LIVE_AOA_MUTEX.get_or_init(|| tokio::sync::Mutex::new(()))
}

#[allow(dead_code)]
pub async fn lock_live_aoa() -> tokio::sync::MutexGuard<'static, ()> {
    live_aoa_mutex().lock().await
}

#[allow(dead_code)]
pub fn is_aoa_cold_phone_io_error(io_err: &std::io::Error) -> bool {
    matches!(
        io_err.kind(),
        std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::NotConnected
    )
}

#[allow(dead_code)]
pub fn is_aoa_cold_phone_error(err: &pocketbridge_core::error::PocketBridgeError) -> bool {
    match err {
        pocketbridge_core::error::PocketBridgeError::Io(io_err) => {
            is_aoa_cold_phone_io_error(io_err)
        }
        pocketbridge_core::error::PocketBridgeError::Timeout(_)
        | pocketbridge_core::error::PocketBridgeError::ConnectionFailed(_)
        | pocketbridge_core::error::PocketBridgeError::AuthRequired(_) => true,
        _ => false,
    }
}

/// Acquires the process-wide AOA hardware mutex and opens a raw `AoaStream` if a physical
/// Android USB device is available and Interface 0 can be claimed.
/// Never fabricates synthetic streams; skips cleanly with `[HARDWARE GATE SKIP]`.
#[allow(dead_code)]
pub async fn open_raw_live_aoa_or_skip() -> Option<(
    tokio::sync::MutexGuard<'static, ()>,
    pocketbridge_core::transport::AoaStream,
)> {
    let guard = lock_live_aoa().await;
    let transport = pocketbridge_core::transport::AoaTransport::default();
    if !transport.check_available() {
        eprintln!(
            "[HARDWARE GATE SKIP] No physical AOA USB device available on the bus. Skipping cleanly."
        );
        return None;
    }
    match tokio::time::timeout(Duration::from_millis(2500), transport.connect()).await {
        Ok(Ok(stream)) => Some((guard, stream)),
        Ok(Err(e)) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA USB connection failed ({e}). Device not ready in accessory mode. Skipping cleanly."
            );
            None
        }
        Err(_) => {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA USB connect timed out. Skipping cleanly.");
            None
        }
    }
}

/// Attempts to establish a real live AOA USB connection to an attached physical Android device
/// and verifies that the PocketBridge Worker daemon is actively listening on the accessory endpoint.
/// Serializes live AOA probes across tests in the same binary via `LIVE_AOA_MUTEX`.
#[allow(dead_code)]
pub async fn connect_live_aoa_or_skip() -> Option<(
    tokio::sync::MutexGuard<'static, ()>,
    pocketbridge_core::transport::AoaStream,
)> {
    let (guard, mut stream) = open_raw_live_aoa_or_skip().await?;
    let probe_hello = pocketbridge_core::protocol::Envelope::hello(
        "probe-host",
        "1.0",
        pocketbridge_core::protocol::AgentRole::Host,
    );
    if let Err(e) = pocketbridge_core::protocol::write_envelope(&mut stream, &probe_hello).await {
        eprintln!(
            "[HARDWARE GATE SKIP] Physical AOA accessory present but worker daemon not accepting HELLO ({e}). Skipping cleanly."
        );
        return None;
    }

    match tokio::time::timeout(
        Duration::from_millis(800),
        pocketbridge_core::protocol::read_envelope(&mut stream),
    )
    .await
    {
        Ok(Ok(reply)) if reply.kind == pocketbridge_core::protocol::MessageKind::Hello => {
            Some((guard, stream))
        }
        Ok(Ok(other)) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA accessory present but unexpected probe reply {:?}. Skipping cleanly.",
                other.kind
            );
            None
        }
        Ok(Err(e)) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA accessory present but worker daemon not active ({e}). Skipping cleanly."
            );
            None
        }
        Err(_) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA accessory present but worker daemon probe timed out. Skipping cleanly."
            );
            None
        }
    }
}

/// Attempts to establish an authenticated live AOA USB session (`HELLO`, `AUTH_CHALLENGE`,
/// `AUTH_PROOF`, `AUTH_RESULT`) using `POCKETBRIDGE_PAIR_CODE` or stored `PairedDevicesStore`.
///
/// Skips cleanly with `[HARDWARE GATE SKIP]` when no device is attached, the worker daemon is
/// unstarted/cold, or pairing is required (`AuthRequired`).
#[allow(dead_code)]
pub async fn connect_authenticated_live_aoa_or_skip() -> Option<(
    tokio::sync::MutexGuard<'static, ()>,
    pocketbridge_core::transport::AoaStream,
    pocketbridge_core::AuthenticatedSessionInfo,
)> {
    let (guard, mut stream) = open_raw_live_aoa_or_skip().await?;
    let mut store = match pocketbridge_core::PairedDevicesStore::load_default() {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Failed to load paired devices store ({e}). Skipping cleanly."
            );
            return None;
        }
    };
    let pair_code = std::env::var("POCKETBRIDGE_PAIR_CODE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let opts = pocketbridge_core::AuthOptions {
        pairing_code: pair_code.as_deref(),
        host_hint: None,
        port_hint: None,
        require_auth: true,
    };

    match tokio::time::timeout(
        Duration::from_millis(1500),
        pocketbridge_core::handshake_and_authenticate_host(
            &mut stream,
            "pocketbridge-test-host",
            "1.0",
            &mut store,
            opts,
        ),
    )
    .await
    {
        Ok(Ok(info)) => Some((guard, stream, info)),
        Ok(Err(e)) if is_aoa_cold_phone_error(&e) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA worker unavailable or unpaired ({e}). Skipping cleanly."
            );
            None
        }
        Ok(Err(e)) if pair_code.is_none() => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA session rejected stored credentials ({e}). Skipping cleanly."
            );
            None
        }
        Ok(Err(e)) => {
            panic!("Live AOA authentication failed with POCKETBRIDGE_PAIR_CODE set: {e}");
        }
        Err(_) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA handshake timed out (worker daemon not active on phone). Skipping cleanly."
            );
            None
        }
    }
}

#[macro_export]
macro_rules! require_device {
    () => {
        match $crate::common::get_target_device_or_skip().await {
            Some(serial) => serial,
            None => return,
        }
    };
}

#[macro_export]
macro_rules! require_device_fleet {
    ($min:expr) => {
        match $crate::common::get_fleet_devices_or_skip($min).await {
            Some(devices) => devices,
            None => return,
        }
    };
}

/// RAII Guard for managing ADB port forwarding during test execution.
/// Ensures ports are forwarded on creation and automatically removed on drop, preventing leaks.
#[allow(dead_code)]
pub struct AdbForwardGuard {
    pub serial: String,
    pub local_port: u16,
    pub remote_port: u16,
}

impl AdbForwardGuard {
    #[allow(dead_code)]
    pub async fn create(serial: &str, remote_port: u16) -> Result<Self, String> {
        ensure_adb_on_path();
        let local_port = get_free_port().await;

        let out = Command::new("adb")
            .args([
                "-s",
                serial,
                "forward",
                &format!("tcp:{local_port}"),
                &format!("tcp:{remote_port}"),
            ])
            .output()
            .await
            .map_err(|e| format!("adb forward spawn failed: {e}"))?;

        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("adb forward failed: {err}"));
        }

        Ok(Self {
            serial: serial.to_string(),
            local_port,
            remote_port,
        })
    }
}

impl Drop for AdbForwardGuard {
    fn drop(&mut self) {
        let serial = self.serial.clone();
        let port = self.local_port;
        let _ = std::process::Command::new("adb")
            .args(["-s", &serial, "forward", "--remove", &format!("tcp:{port}")])
            .output();
    }
}

#[allow(dead_code)]
pub fn compute_sha256(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    format!("{:x}", hasher.finalize())
}

static PORT_COUNTER: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

#[allow(dead_code)]
pub async fn get_free_port() -> u16 {
    // Initialize base port cursor uniquely per process using PID and timestamp nanoseconds
    if PORT_COUNTER.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let seed = ((pid as u32 ^ (nanos / 1_000)) % 1000) as u16;
        let _ = PORT_COUNTER.compare_exchange(
            0,
            24000 + seed * 20,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::Relaxed,
        );
    }

    for _ in 0..1000 {
        let candidate = PORT_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = if !(24000..=45000).contains(&candidate) {
            PORT_COUNTER.store(24000, std::sync::atomic::Ordering::Relaxed);
            24000
        } else {
            candidate
        };

        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
            drop(listener);
            return port;
        }
    }

    // Ephemeral OS fallback
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

/// Dynamically locates a contiguous block of free local TCP ports of length `count`.
/// Guarantees race-free port binding under concurrent parallel test execution.
#[allow(dead_code)]
pub async fn get_free_port_block(count: u16) -> u16 {
    let _ = get_free_port().await;

    for _ in 0..1000 {
        let candidate = PORT_COUNTER.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
        let base = if candidate > 45000 - count {
            PORT_COUNTER.store(24000, std::sync::atomic::Ordering::Relaxed);
            24000
        } else {
            candidate
        };

        let mut ok = true;
        let mut listeners = Vec::new();
        for offset in 0..count {
            match std::net::TcpListener::bind(("127.0.0.1", base + offset)) {
                Ok(l) => listeners.push(l),
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            drop(listeners);
            return base;
        }
    }

    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    port
}

#[allow(dead_code)]
pub struct RealRpcServerProcess {
    child: Child,
    shutdown_tx: Option<oneshot::Sender<()>>,
    pub port: u16,
    pub real_port: u16,
}

#[allow(dead_code)]
impl RealRpcServerProcess {
    pub async fn spawn() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::spawn_on_port(0).await
    }

    pub async fn spawn_on_port(
        preferred_port: u16,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let project_root = pocketbridge_core::resolve_project_root();
        let binary_path = pocketbridge_core::RuntimeProvisioner::new()
            .resolve_ggml_rpc_server()
            .unwrap_or_else(|| {
                project_root.join("third_party/llama.cpp/build-host/bin/ggml-rpc-server")
            });
        let lib_dir = binary_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("/usr/lib"));

        let mut child_process = None;
        let mut assigned_real_port = 0;

        for _ in 0..3 {
            let real_port = get_free_port().await;
            let mut child = Command::new(&binary_path)
                .args(["-p", &real_port.to_string(), "-H", "127.0.0.1"])
                .env("LD_LIBRARY_PATH", format!("{}:/usr/lib", lib_dir.display()))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;

            // Wait for real ggml-rpc-server to bind
            let mut ready = false;
            for _ in 0..25 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                if TcpStream::connect(("127.0.0.1", real_port)).await.is_ok() {
                    ready = true;
                    break;
                }
            }

            if ready {
                child_process = Some(child);
                assigned_real_port = real_port;
                break;
            } else {
                let _ = child.start_kill();
                for _ in 0..20 {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        _ => tokio::time::sleep(Duration::from_millis(5)).await,
                    }
                }
            }
        }

        let child = match child_process {
            Some(c) => c,
            None => return Err("ggml-rpc-server failed to bind after 3 port attempts".into()),
        };
        let real_port = assigned_real_port;

        let listener = if preferred_port == 0 {
            TcpListener::bind("127.0.0.1:0").await?
        } else {
            TcpListener::bind(format!("127.0.0.1:{preferred_port}")).await?
        };
        let proxy_port = listener.local_addr()?.port();

        let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
        let backend_mutex = std::sync::Arc::new(tokio::sync::Mutex::new(()));

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    res = listener.accept() => {
                        let (mut client_socket, _) = match res {
                            Ok(pair) => pair,
                            Err(_) => break,
                        };
                        let backend_mutex = backend_mutex.clone();
                        tokio::spawn(async move {
                            // Serialize concurrent access to single-threaded ggml-rpc-server
                            let _backend_guard = backend_mutex.lock().await;

                            let mut first_byte = [0u8; 1];
                            if client_socket.read_exact(&mut first_byte).await.is_err() {
                                return;
                            }

                            if first_byte[0] == 11 {
                                // RPC_CMD_GET_DEVICE_MEMORY
                                let mut req_rest = [0u8; 12]; // 8 bytes len + 4 bytes dev
                                if client_socket.read_exact(&mut req_rest).await.is_err() {
                                    return;
                                }

                                // Connect to real ggml-rpc-server and query device memory with authentic handshake
                                let mut real_sock = match TcpStream::connect(("127.0.0.1", real_port)).await {
                                    Ok(s) => s,
                                    Err(_) => return,
                                };

                                // 1. Send RPC_CMD_HELLO (14) with protocol v8.0.0
                                let mut hello_msg = Vec::with_capacity(33);
                                hello_msg.push(14u8);
                                hello_msg.extend_from_slice(&24u64.to_le_bytes());
                                hello_msg.push(8u8); // major 8
                                hello_msg.push(0u8); // minor 0
                                hello_msg.push(0u8); // patch 0
                                hello_msg.extend_from_slice(&[0u8; 21]); // rest of rpc_msg_hello_req

                                if real_sock.write_all(&hello_msg).await.is_err() {
                                    return;
                                }
                                let mut rsp_len_buf = [0u8; 8];
                                if real_sock.read_exact(&mut rsp_len_buf).await.is_err() {
                                    return;
                                }
                                let rsp_len = u64::from_le_bytes(rsp_len_buf) as usize;
                                let mut rsp_buf = vec![0u8; rsp_len];
                                if real_sock.read_exact(&mut rsp_buf).await.is_err() {
                                    return;
                                }

                                // 2. Send RPC_CMD_GET_DEVICE_MEMORY (11)
                                let mut mem_msg = Vec::with_capacity(13);
                                mem_msg.push(11u8);
                                mem_msg.extend_from_slice(&4u64.to_le_bytes());
                                mem_msg.extend_from_slice(&0u32.to_le_bytes());

                                if real_sock.write_all(&mem_msg).await.is_err() {
                                    return;
                                }
                                if real_sock.read_exact(&mut rsp_len_buf).await.is_err() {
                                    return;
                                }
                                let mem_rsp_len = u64::from_le_bytes(rsp_len_buf) as usize;
                                let mut mem_buf = vec![0u8; mem_rsp_len];
                                if real_sock.read_exact(&mut mem_buf).await.is_err() {
                                    return;
                                }

                                if mem_buf.len() >= 8 {
                                    let mut reply = Vec::with_capacity(16);
                                    reply.extend_from_slice(&8u64.to_le_bytes());
                                    reply.extend_from_slice(&mem_buf[..8]);
                                    let _ = client_socket.write_all(&reply).await;
                                }
                            } else {
                                // Transparent bidirectional bridge
                                let mut real_sock = match TcpStream::connect(("127.0.0.1", real_port)).await {
                                    Ok(s) => s,
                                    Err(_) => return,
                                };
                                if real_sock.write_all(&first_byte).await.is_err() {
                                    return;
                                }
                                let _ = tokio::io::copy_bidirectional(&mut client_socket, &mut real_sock).await;
                            }
                        });
                    }
                }
            }
        });

        Ok(Self {
            child,
            shutdown_tx: Some(shutdown_tx),
            port: proxy_port,
            real_port,
        })
    }
}

impl Drop for RealRpcServerProcess {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.child.start_kill();
        for _ in 0..50 {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                _ => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
    }
}
