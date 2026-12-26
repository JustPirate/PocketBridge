use std::io::Write;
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
        let fallback_bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../third_party/llama.cpp/build-host/bin/ggml-rpc-server");
        let binary_path = pocketbridge_core::RuntimeProvisioner::new()
            .resolve_ggml_rpc_server()
            .unwrap_or(fallback_bin);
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
                                // RPC_CMD_GET_DEVICE_MEMORY from handlers.rs
                                let mut req_rest = [0u8; 12]; // 8 bytes len (4) + 4 bytes dev (0)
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

                                // Send response back to handlers.rs: 8-byte length followed by 8-byte free memory
                                if mem_buf.len() >= 8 {
                                    let mut reply = Vec::with_capacity(16);
                                    reply.extend_from_slice(&8u64.to_le_bytes());
                                    reply.extend_from_slice(&mem_buf[..8]);
                                    let _ = client_socket.write_all(&reply).await;
                                }
                            } else {
                                // Transparent bidirectional bridge for llama-cli connecting with HELLO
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

/// Discover a real local GGUF model via `POCKETBRIDGE_TEST_MODEL` or `discover_models`.
#[allow(dead_code)]
pub fn find_test_model_path() -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("POCKETBRIDGE_TEST_MODEL") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            let pb = PathBuf::from(trimmed);
            if pb.exists() {
                return Some(pb);
            }
        }
    }
    pocketbridge_core::discover_models(&[])
        .into_iter()
        .map(|m| m.path)
        .find(|p| p.exists())
}

/// Create a valid synthetic GGUF v3 metadata file for parser/offload-planning tests without
/// requiring a real multi-GB model on disk.
#[allow(dead_code)]
pub fn create_synthetic_gguf_file() -> tempfile::NamedTempFile {
    let mut tmp = tempfile::NamedTempFile::new().expect("create temp gguf file");
    let mut buf = Vec::with_capacity(4096);

    let write_str = |b: &mut Vec<u8>, s: &str| {
        b.extend_from_slice(&(s.len() as u64).to_le_bytes());
        b.extend_from_slice(s.as_bytes());
    };

    // Magic + version + tensor_count (18) + kv_count (7)
    buf.extend_from_slice(&0x46554747u32.to_le_bytes());
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&18u64.to_le_bytes());
    buf.extend_from_slice(&7u64.to_le_bytes());

    // KV 1: general.architecture = "llama" (string = 8)
    write_str(&mut buf, "general.architecture");
    buf.extend_from_slice(&8u32.to_le_bytes());
    write_str(&mut buf, "llama");

    // KVs 2..7: uint32 (= 4)
    for (k, v) in [
        ("llama.block_count", 16u32),
        ("llama.context_length", 2048u32),
        ("llama.embedding_length", 2048u32),
        ("llama.feed_forward_length", 5632u32),
        ("llama.attention.head_count", 32u32),
        ("llama.attention.head_count_kv", 8u32),
    ] {
        write_str(&mut buf, k);
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&v.to_le_bytes());
    }

    // 18 Q4_K (= 12) tensors: token_embd.weight, blk.0..15.attn_q.weight, output.weight
    let mut tensor_names = Vec::with_capacity(18);
    tensor_names.push("token_embd.weight".to_string());
    for i in 0..16 {
        tensor_names.push(format!("blk.{i}.attn_q.weight"));
    }
    tensor_names.push("output.weight".to_string());

    for (idx, name) in tensor_names.iter().enumerate() {
        write_str(&mut buf, name);
        buf.extend_from_slice(&2u32.to_le_bytes()); // n_dims
        buf.extend_from_slice(&512u64.to_le_bytes());
        buf.extend_from_slice(&2048u64.to_le_bytes());
        buf.extend_from_slice(&12u32.to_le_bytes()); // Q4_K
        buf.extend_from_slice(&((idx as u64) * 1024).to_le_bytes());
    }

    // Trailing padding bytes
    buf.resize(buf.len() + 64, 0u8);
    tmp.write_all(&buf).expect("write synthetic gguf");
    tmp.flush().expect("flush synthetic gguf");
    tmp
}

/// Lightweight in-process mock Ollama HTTP server bound to `127.0.0.1:0` so gateway proxy
/// tests run deterministically in CI without requiring a live Ollama daemon on port 11434.
#[allow(dead_code)]
pub struct MockOllamaServer {
    pub port: u16,
    stop_tx: Option<oneshot::Sender<()>>,
}

#[allow(dead_code)]
impl MockOllamaServer {
    pub async fn spawn() -> Self {
        use axum::{
            body::{Body, Bytes},
            http::{header, StatusCode},
            response::Response,
            routing::{delete, get, post},
            Json, Router,
        };

        async fn version_handler() -> Json<serde_json::Value> {
            Json(serde_json::json!({ "version": "0.5.7" }))
        }

        async fn tags_handler() -> Json<serde_json::Value> {
            Json(serde_json::json!({ "models": [] }))
        }

        async fn show_handler(body: Bytes) -> (StatusCode, Json<serde_json::Value>) {
            match serde_json::from_slice::<serde_json::Value>(&body) {
                Ok(serde_json::Value::Object(map)) => {
                    let name = map
                        .get("name")
                        .or_else(|| map.get("model"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown");
                    (
                        StatusCode::NOT_FOUND,
                        Json(serde_json::json!({ "error": format!("model '{name}' not found") })),
                    )
                }
                _ => (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": "invalid JSON request body" })),
                ),
            }
        }

        async fn model_not_found_handler(body: Bytes) -> (StatusCode, Json<serde_json::Value>) {
            let name = serde_json::from_slice::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| {
                    v.get("model")
                        .or_else(|| v.get("name"))
                        .and_then(|m| m.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "unknown".to_string());
            (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": format!("model '{name}' not found") })),
            )
        }

        async fn pull_stream_handler() -> Response {
            let stream = futures_util::stream::unfold(0u8, |step| async move {
                match step {
                    0 => Some((
                        Ok::<Bytes, std::convert::Infallible>(Bytes::from_static(
                            b"{\"status\":\"pulling manifest\"}\n",
                        )),
                        1,
                    )),
                    1 => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        Some((
                            Ok::<Bytes, std::convert::Infallible>(Bytes::from_static(
                                b"{\"status\":\"pull model manifest\"}\n",
                            )),
                            2,
                        ))
                    }
                    _ => None,
                }
            });

            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/x-ndjson")
                .body(Body::from_stream(stream))
                .unwrap()
        }

        async fn fallback_not_found() -> (StatusCode, Json<serde_json::Value>) {
            (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "endpoint not found" })),
            )
        }

        let app = Router::new()
            .route("/api/version", get(version_handler))
            .route("/api/tags", get(tags_handler))
            .route("/api/show", post(show_handler))
            .route("/api/pull", post(pull_stream_handler))
            .route("/api/generate", post(model_not_found_handler))
            .route("/api/chat", post(model_not_found_handler))
            .route("/api/delete", delete(model_not_found_handler))
            .fallback(fallback_not_found);

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind MockOllamaServer");
        let port = listener.local_addr().unwrap().port();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = stop_rx.await;
                })
                .await;
        });

        Self {
            port,
            stop_tx: Some(stop_tx),
        }
    }
}

impl Drop for MockOllamaServer {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}
