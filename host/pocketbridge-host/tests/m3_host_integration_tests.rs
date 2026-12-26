//! Milestone M3 Host Integration Tests
//!
//! Covers:
//! 1. Gateway port 11434 conflict resolution (`PortConflictResolved` + `Started` + TUI `App` state)
//!    and non-11434 collision (`GatewayEvent::Error`).
//! 2. Gateway truthful offload error surfacing (no silent fallback to upstream Ollama or local-only CPU).
//! 3. `RenderDispatcherManager` end-to-end over Unix socket (`0600` perms) and authenticated
//!    `UnifiedTransport` (`distributed_rendering.v1` + `RESULT_CHUNK` + `RESULT_MANIFEST` + stitching).
//! 4. `RenderDispatcherManager` in-memory TUI channel integration (`App::submit_render_job`,
//!    `App::poll_render_events`, `app.tasks`, `app.activity_feed`) + sync `toggle_rendering_plugin`.
//! 5. TUI `ActiveModal::PairWorker` rendering & state + all 7 roadmap plugins selectable/tunable.

mod common;
use common::{create_synthetic_gguf_file, get_free_port};

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::{routing::get, routing::post, Router};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UnixStream};
use tokio::sync::oneshot;

use pocketbridge_core::{
    read_envelope, write_envelope, Envelope, JobAcceptedPayload, MessageKind, PixelFormat,
    RenderJob, RendererBackend, ResultChunkPayload, ResultManifestPayload, SubmitJobPayload,
    WorkerAuthState,
};
use pocketbridge_host::gateway::{
    spawn_gateway_manager, GatewayCommand, GatewayConfig, GatewayEvent, GatewayServer,
};
use pocketbridge_host::tui::app::{ActiveModal, ActiveScreen, App, TaskStatus};
use pocketbridge_host::tui::rendering::{
    spawn_render_dispatcher, RenderDispatchOptions, RenderDispatcherCommand, RenderDispatcherEvent,
    RenderDispatcherManager,
};
use pocketbridge_host::tui::{dashboard, plugins, theme};

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

async fn spawn_authenticated_mock_render_worker(
    worker_id: &str,
    pairing_code: &str,
    corrupt_tile_len: bool,
) -> (u16, oneshot::Sender<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock render worker");
    let port = listener.local_addr().unwrap().port();
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

    let worker_id = worker_id.to_string();
    let pairing_code = pairing_code.to_string();

    tokio::spawn(async move {
        let mut auth_state = WorkerAuthState::new(&worker_id).with_code(&pairing_code);
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                accept_res = listener.accept() => {
                    let Ok((mut stream, _)) = accept_res else {
                        break;
                    };
                    if auth_state
                        .authenticate_stream(&mut stream, "mock-render-worker", "0.2.0")
                        .await
                        .is_err()
                    {
                        continue;
                    }

                    // Handle multiple SubmitJob requests over this authenticated stream
                    while let Ok(env) = read_envelope(&mut stream).await {
                        if env.kind != MessageKind::SubmitJob {
                            continue;
                        }
                        let req: SubmitJobPayload =
                            serde_json::from_value(env.payload).expect("SubmitJobPayload");

                        let accepted = Envelope::new(
                            MessageKind::JobAccepted,
                            serde_json::to_value(JobAcceptedPayload {
                                job_id: req.job_id.clone(),
                                attempt_id: "attempt-1".to_string(),
                                accepted_at_unix_ms: 1,
                            })
                            .unwrap(),
                        );
                        if write_envelope(&mut stream, &accepted).await.is_err() {
                            break;
                        }

                        // Compute deterministic pixel bytes for the requested tile
                        let tile = req.input_parameters.get("tile");
                        let (tw, th, tidx) = if let Some(t) = tile {
                            (
                                t.get("width").and_then(|v| v.as_u64()).unwrap_or(2) as usize,
                                t.get("height").and_then(|v| v.as_u64()).unwrap_or(2) as usize,
                                t.get("tile_index").and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                            )
                        } else {
                            (2, 2, 0)
                        };

                        let byte_len = if corrupt_tile_len {
                            3
                        } else {
                            tw * th * 4
                        };
                        let pixel_val = tidx.wrapping_add(1).wrapping_mul(17);
                        let bytes = vec![pixel_val; byte_len];
                        let sha_hex = format!("{:x}", Sha256::digest(&bytes));

                        let chunk = Envelope::new(
                            MessageKind::ResultChunk,
                            serde_json::to_value(ResultChunkPayload {
                                job_id: req.job_id.clone(),
                                chunk_index: 0,
                                total_chunks: 1,
                                data_base64: base64_encode(&bytes),
                                sha256: Some(sha_hex.clone()),
                            })
                            .unwrap(),
                        );
                        if write_envelope(&mut stream, &chunk).await.is_err() {
                            break;
                        }

                        let manifest = Envelope::new(
                            MessageKind::ResultManifest,
                            serde_json::to_value(ResultManifestPayload {
                                job_id: req.job_id.clone(),
                                adapter_id: req.adapter_id.clone(),
                                status: "succeeded".to_string(),
                                output_size_bytes: bytes.len(),
                                output_sha256: sha_hex,
                                compute_duration_ms: 4,
                                records_processed: 1,
                                metadata: serde_json::json!({
                                    "backend": "blender",
                                    "tile_index": tidx,
                                }),
                            })
                            .unwrap(),
                        );
                        if write_envelope(&mut stream, &manifest).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    });

    (port, stop_tx)
}

#[tokio::test]
async fn test_m3_port_11434_conflict_resolution_and_non_11434_error() {
    // Hold 11434 with a mock Ollama responder if not already bound by a local Ollama daemon.
    let mock_ollama_stop = match TcpListener::bind("127.0.0.1:11434").await {
        Ok(listener) => {
            let (tx, mut rx) = oneshot::channel::<()>();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = &mut rx => break,
                        res = listener.accept() => {
                            if let Ok((mut sock, _)) = res {
                                tokio::spawn(async move {
                                    let mut buf = [0u8; 512];
                                    let _ = sock.read(&mut buf).await;
                                    let body = r#"{"version":"0.5.0-test"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                        body.len(),
                                        body
                                    );
                                    let _ = sock.write_all(resp.as_bytes()).await;
                                });
                            }
                        }
                    }
                }
            });
            Some(tx)
        }
        Err(_) => None,
    };

    // 1. GatewayManager starting on 11434 hits AddrInUse and gracefully resolves to 11435..=11444
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    let mut app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };
    app.attach_gateway(cmd_tx.clone(), event_rx);

    cmd_tx
        .send(GatewayCommand::Start {
            port: 11434,
            upstream_port: None,
        })
        .unwrap();

    // Give manager time to probe 11434 and bind next free port
    let mut resolved_port = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        app.poll_gateway_events();
        if app.llm_gateway_port != 11434 {
            resolved_port = Some(app.llm_gateway_port);
            break;
        }
    }

    let active_port = resolved_port.expect("Gateway must resolve port 11434 conflict");
    assert!(
        (11435..=11444).contains(&active_port),
        "Resolved active port {active_port} must be in 11435..=11444"
    );
    assert_eq!(app.llm_upstream_port, Some(11434));

    cmd_tx.send(GatewayCommand::Stop).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    // 2. Direct GatewayServer::with_conflict_fallback(true) emits PortConflictResolved + Started
    let (direct_tx, mut direct_rx) = tokio::sync::mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = oneshot::channel();
    let server = GatewayServer::new(
        GatewayConfig {
            port: 11434,
            upstream_port: None,
            rpc_port: 0,
            bind_addr: "127.0.0.1".to_string(),
        },
        direct_tx,
    )
    .with_conflict_fallback(true);
    let server_task = tokio::spawn(server.run(stop_rx));

    let ev1 = tokio::time::timeout(Duration::from_secs(3), direct_rx.recv())
        .await
        .expect("conflict event timeout")
        .expect("event channel open");
    let ev2 = tokio::time::timeout(Duration::from_secs(3), direct_rx.recv())
        .await
        .expect("started event timeout")
        .expect("event channel open");

    match ev1 {
        GatewayEvent::PortConflictResolved {
            requested_port,
            active_port: p,
            upstream_port,
        } => {
            assert_eq!(requested_port, 11434);
            assert!((11435..=11444).contains(&p));
            assert_eq!(upstream_port, Some(11434));
            assert_eq!(ev2, GatewayEvent::Started { port: p });
        }
        other => panic!("Expected PortConflictResolved first, got {other:?}"),
    }

    let _ = stop_tx.send(());
    let _ = server_task.await;
    drop(mock_ollama_stop);

    // 3. Non-11434 port collision MUST fail and emit GatewayEvent::Error cleanly (no silent port bump)
    let occupied_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let occupied_port = occupied_listener.local_addr().unwrap().port();
    let (mgr_err_cmd_tx, mgr_err_cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (err_tx, mut err_rx) = tokio::sync::mpsc::unbounded_channel();
    let _err_mgr = spawn_gateway_manager(mgr_err_cmd_rx, err_tx);
    mgr_err_cmd_tx
        .send(GatewayCommand::Start {
            port: occupied_port,
            upstream_port: None,
        })
        .unwrap();

    let err_ev = tokio::time::timeout(Duration::from_secs(3), err_rx.recv())
        .await
        .expect("error event timeout")
        .expect("event channel open");
    assert!(
        matches!(err_ev, GatewayEvent::Error(ref msg) if msg.contains(&occupied_port.to_string())),
        "Expected GatewayEvent::Error for non-11434 port {occupied_port}, got {err_ev:?}"
    );
    drop(occupied_listener);
}

#[tokio::test]
async fn test_m3_gateway_truthful_offload_error_no_silent_fallback() {
    let tmp_gguf = create_synthetic_gguf_file();
    let model_path = tmp_gguf.path().to_string_lossy().to_string();

    // Start a mock upstream Ollama daemon that would return 200 OK if silently proxied
    let upstream_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&upstream_hits);
    let upstream_app = Router::new()
        .route("/api/version", get(|| async { r#"{"version":"0.5.0"}"# }))
        .route(
            "/api/generate",
            post(move || {
                let hits = Arc::clone(&hits_clone);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    r#"{"response":"UPSTREAM_SHOULD_NOT_RUN","done":true}"#
                }
            }),
        );
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = axum::serve(upstream_listener, upstream_app).await;
    });

    let gateway_port = get_free_port().await;
    let closed_rpc_port = get_free_port().await;
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = oneshot::channel();

    let server = GatewayServer::new(
        GatewayConfig {
            port: gateway_port,
            upstream_port: Some(upstream_port),
            rpc_port: closed_rpc_port,
            bind_addr: "127.0.0.1".to_string(),
        },
        event_tx,
    );
    tokio::spawn(server.run(stop_rx));
    let _ = tokio::time::timeout(Duration::from_secs(2), event_rx.recv()).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/generate"))
        .json(&serde_json::json!({
            "model": model_path,
            "prompt": "Offload failure must be truthful",
            "stream": false
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert!(
        json.get("error").and_then(|v| v.as_str()).is_some(),
        "Expected structured JSON 'error' field, got: {json}"
    );
    assert!(
        json.get("details").and_then(|v| v.as_str()).is_some(),
        "Expected structured JSON 'details' field, got: {json}"
    );
    assert_eq!(
        upstream_hits.load(Ordering::SeqCst),
        0,
        "Gateway MUST NOT silently proxy to upstream Ollama when offloaded model inference fails"
    );

    let mut saw_error_event = false;
    while let Ok(ev) = event_rx.try_recv() {
        if matches!(ev, GatewayEvent::Error(_)) {
            saw_error_event = true;
        }
    }
    assert!(
        saw_error_event,
        "Gateway must emit GatewayEvent::Error on offload failure"
    );

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_m3_render_dispatcher_unix_socket_end_to_end_and_errors() {
    let tmp_dir = tempfile::TempDir::new().unwrap();
    let sock_path = tmp_dir.path().join("render.sock");
    let out_path = tmp_dir.path().join("stitched_frame.rgba");

    let (worker_port, worker_stop) =
        spawn_authenticated_mock_render_worker("mock-render-worker-unix", "482913", false).await;

    let opts = RenderDispatchOptions {
        worker_port,
        lan_host: Some(("127.0.0.1".to_string(), worker_port)),
        pairing_code: Some("482913".to_string()),
        require_auth: true,
        adb_fallback: false,
    };

    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
    let mgr_handle = spawn_render_dispatcher(Some(sock_path.clone()), opts, cmd_rx, event_tx);

    cmd_tx.send(RenderDispatcherCommand::Start).unwrap();

    let started = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        started,
        RenderDispatcherEvent::Started {
            socket_path: sock_path.clone()
        }
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "render.sock must have strict 0600 permissions");
    }

    // Submit a 4x4 canvas with 2x2 tiles -> 4 spatial tiles over Unix socket
    let job = RenderJob {
        job_id: "m3-unix-render-01".to_string(),
        backend: RendererBackend::Blender,
        scene_path: "/scenes/cube.blend".to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        output_format: "rgba".to_string(),
        width: 4,
        height: 4,
        start_frame: 1,
        end_frame: 1,
        tile_width: Some(2),
        tile_height: Some(2),
        pixel_format: PixelFormat::Rgba8,
        extra_args: Vec::new(),
    };

    let stream = UnixStream::connect(&sock_path).await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let job_line = format!("{}\n", serde_json::to_string(&job).unwrap());
    writer.write_all(job_line.as_bytes()).await.unwrap();
    writer.flush().await.unwrap();

    let mut lines = BufReader::new(reader).lines();
    let mut socket_events = Vec::new();
    while let Ok(Ok(Some(line))) =
        tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
    {
        if line.trim().is_empty() {
            continue;
        }
        let ev: RenderDispatcherEvent = serde_json::from_str(&line).unwrap();
        let is_terminal = matches!(
            ev,
            RenderDispatcherEvent::JobCompleted { .. } | RenderDispatcherEvent::JobFailed { .. }
        );
        socket_events.push(ev);
        if is_terminal {
            break;
        }
    }

    let completed = socket_events
        .iter()
        .find_map(|ev| match ev {
            RenderDispatcherEvent::JobCompleted {
                job_id,
                output_path,
                bytes_written,
                sha256,
                slices,
                ..
            } => Some((
                job_id.clone(),
                output_path.clone(),
                *bytes_written,
                sha256.clone(),
                *slices,
            )),
            _ => None,
        })
        .expect("Expected JobCompleted event over render.sock");

    assert_eq!(completed.0, "m3-unix-render-01");
    assert_eq!(completed.1, out_path);
    assert_eq!(completed.2, 4 * 4 * 4);
    assert_eq!(completed.4, 4);

    let stitched_bytes = std::fs::read(&out_path).unwrap();
    assert_eq!(stitched_bytes.len(), 64);
    assert_eq!(
        format!("{:x}", Sha256::digest(&stitched_bytes)),
        completed.3
    );

    // Top-left tile (tile 0 -> pixel 17), Top-right tile (tile 1 -> pixel 34)
    // First row (y=0) has x=0..2 tile0 and x=2..4 tile1
    assert_eq!(&stitched_bytes[0..8], &[17u8; 8]);
    assert_eq!(&stitched_bytes[8..16], &[34u8; 8]);

    // Error handling: invalid 0x0 canvas returns JobFailed over Unix socket
    let bad_job = RenderJob {
        job_id: "m3-bad-canvas".to_string(),
        width: 0,
        height: 0,
        ..job.clone()
    };
    let bad_stream = UnixStream::connect(&sock_path).await.unwrap();
    let (bad_reader, mut bad_writer) = bad_stream.into_split();
    bad_writer
        .write_all(format!("{}\n", serde_json::to_string(&bad_job).unwrap()).as_bytes())
        .await
        .unwrap();
    bad_writer.flush().await.unwrap();
    let mut bad_lines = BufReader::new(bad_reader).lines();
    let err_line = tokio::time::timeout(Duration::from_secs(3), bad_lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let err_ev: RenderDispatcherEvent = serde_json::from_str(&err_line).unwrap();
    assert!(
        matches!(err_ev, RenderDispatcherEvent::JobFailed { ref job_id, .. } if job_id == "m3-bad-canvas"),
        "Expected JobFailed on 0x0 canvas, got {err_ev:?}"
    );

    // Corrupt tile byte length from worker -> JobFailed
    let (corrupt_port, corrupt_stop) =
        spawn_authenticated_mock_render_worker("mock-render-corrupt", "482913", true).await;
    let corrupt_opts = RenderDispatchOptions {
        worker_port: corrupt_port,
        lan_host: Some(("127.0.0.1".to_string(), corrupt_port)),
        pairing_code: Some("482913".to_string()),
        require_auth: true,
        adb_fallback: false,
    };
    let (ev_tx2, _ev_rx2) = tokio::sync::mpsc::unbounded_channel();
    let corrupt_res = pocketbridge_host::tui::rendering::dispatch_render_job(
        RenderJob {
            job_id: "m3-corrupt-tile".to_string(),
            output_path: tmp_dir
                .path()
                .join("never.rgba")
                .to_string_lossy()
                .to_string(),
            ..job
        },
        &corrupt_opts,
        &ev_tx2,
        None,
    )
    .await;
    assert!(
        corrupt_res.is_err(),
        "Corrupt tile byte count must fail verification"
    );

    cmd_tx.send(RenderDispatcherCommand::Stop).unwrap();
    drop(cmd_tx);
    let _ = mgr_handle.await;
    let _ = worker_stop.send(());
    let _ = corrupt_stop.send(());
}

#[tokio::test]
async fn test_m3_render_dispatcher_in_memory_tui_channel_and_app_state() {
    let tmp_dir = tempfile::TempDir::new().unwrap();
    let sock_path = tmp_dir.path().join("tui_render.sock");
    let out_path = tmp_dir.path().join("tui_stitched.rgba");

    let (worker_port, worker_stop) =
        spawn_authenticated_mock_render_worker("mock-render-worker-tui", "918273", false).await;

    let mut app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };
    app.render_socket_path = Some(sock_path);

    let opts = RenderDispatchOptions {
        worker_port,
        lan_host: Some(("127.0.0.1".to_string(), worker_port)),
        pairing_code: Some("918273".to_string()),
        require_auth: true,
        adb_fallback: false,
    };
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
    let _mgr = RenderDispatcherManager::new(event_tx.clone())
        .with_socket_path(app.render_socket_path.clone().unwrap())
        .with_options(opts);
    let mgr_task = tokio::spawn(_mgr.run(cmd_rx));

    app.render_cmd_tx = Some(cmd_tx);
    app.render_event_rx = Some(event_rx);
    app.toggle_rendering_plugin();
    assert!(app.rendering_plugin_active);

    let job = RenderJob {
        job_id: "tui-mem-render-01".to_string(),
        backend: RendererBackend::Ffmpeg,
        scene_path: "/scenes/clip.mp4".to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        output_format: "rgba".to_string(),
        width: 4,
        height: 2,
        start_frame: 1,
        end_frame: 1,
        tile_width: Some(2),
        tile_height: Some(2),
        pixel_format: PixelFormat::Rgba8,
        extra_args: Vec::new(),
    };

    app.submit_render_job(job);

    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        app.poll_render_events();
        if app
            .tasks
            .iter()
            .any(|t| t.id == "tui-mem-render-01" && t.status == TaskStatus::Succeeded)
        {
            break;
        }
    }

    let task = app
        .tasks
        .iter()
        .find(|t| t.id == "tui-mem-render-01")
        .expect("Render task must be recorded in app.tasks");
    assert_eq!(task.status, TaskStatus::Succeeded);
    assert!(task.sha256.is_some());
    assert!(app
        .activity_feed
        .iter()
        .any(|a| a.component == "RENDER" && a.event_type == "JOB_DONE"));
    assert!(out_path.exists());

    app.render_cmd_tx = None;
    let _ = mgr_task.await;
    let _ = worker_stop.send(());
}

#[test]
fn test_m3_sync_rendering_toggle_pair_modal_and_all_7_plugins_in_tui() {
    let _guard = theme::THEME_TEST_MUTEX
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut app = App::new();

    // 1. Sync toggle_rendering_plugin without a Tokio runtime must not panic
    assert!(!app.rendering_plugin_active);
    app.toggle_rendering_plugin();
    assert!(app.rendering_plugin_active);
    app.toggle_rendering_plugin();
    assert!(!app.rendering_plugin_active);

    // 2. PairWorker modal renders cleanly and tracks fields
    app.modal = ActiveModal::PairWorker {
        pairing_code: "482913".to_string(),
        lan_endpoint: "192.168.1.42:50052".to_string(),
        focused_field: 0,
        error: None,
    };
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|f| dashboard::render(f, &app, f.area()))
        .expect("dashboard render");
    app.modal = ActiveModal::None;

    // 3. All 7 roadmap plugins + built-in core selectable & tunable in Plugins (Bridge) screen
    app.screen = ActiveScreen::Bridge;
    app.refresh_plugins();
    let total_entries = app.catalog_plugins.len() + 1;
    let mut seen_ids = Vec::new();
    for idx in 0..total_entries {
        app.selected_plugin_index = idx;
        let (adapter_id, _, _, _) = app.current_selected_plugin_info();
        seen_ids.push(adapter_id);
        assert!(!app.runner_records_options().is_empty());
        assert!(!app.runner_operation_options().is_empty());
        terminal
            .draw(|f| plugins::render(f, &app, f.area()))
            .expect("plugins screen render");
    }

    for expected in [
        "chunk_transform.v1",
        "image_batch.v1",
        "data_analytics.v1",
        "llm_pipeline.v1",
        "ai_whisper.v1",
        "browser_cdp.v1",
        "media_ffmpeg.v1",
        "phone_cluster.v1",
    ] {
        assert!(
            seen_ids.iter().any(|id| id == expected),
            "Missing plugin '{expected}' in TUI catalog: {seen_ids:?}"
        );
    }
}

#[tokio::test]
async fn test_m3_render_dispatcher_rejects_unauthenticated_worker() {
    let tmp_dir = tempfile::TempDir::new().unwrap();

    // 1. Worker requires pairing code "111222"; dispatcher uses wrong pairing code "999000"
    let (worker_port, worker_stop) =
        spawn_authenticated_mock_render_worker("mock-render-unauth", "111222", false).await;

    let sock_path = tmp_dir.path().join("render_unauth.sock");
    let out_path = tmp_dir.path().join("unauth_never.rgba");
    let opts = RenderDispatchOptions {
        worker_port,
        lan_host: Some(("127.0.0.1".to_string(), worker_port)),
        pairing_code: Some("999000".to_string()),
        require_auth: true,
        adb_fallback: false,
    };

    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
    let mgr = spawn_render_dispatcher(Some(sock_path.clone()), opts, cmd_rx, event_tx);
    cmd_tx.send(RenderDispatcherCommand::Start).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .unwrap()
        .unwrap();

    let job = RenderJob {
        job_id: "m3-unauth-reject-01".to_string(),
        backend: RendererBackend::Blender,
        scene_path: "/scenes/cube.blend".to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        output_format: "rgba".to_string(),
        width: 4,
        height: 4,
        start_frame: 1,
        end_frame: 1,
        tile_width: Some(2),
        tile_height: Some(2),
        pixel_format: PixelFormat::Rgba8,
        extra_args: Vec::new(),
    };

    let stream = UnixStream::connect(&sock_path).await.unwrap();
    let (reader, mut writer) = stream.into_split();
    writer
        .write_all(format!("{}\n", serde_json::to_string(&job).unwrap()).as_bytes())
        .await
        .unwrap();
    writer.flush().await.unwrap();

    let mut lines = BufReader::new(reader).lines();
    let mut terminal = None;
    while let Ok(Ok(Some(line))) =
        tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
    {
        let ev: RenderDispatcherEvent = serde_json::from_str(&line).unwrap();
        if matches!(
            ev,
            RenderDispatcherEvent::JobCompleted { .. } | RenderDispatcherEvent::JobFailed { .. }
        ) {
            terminal = Some(ev);
            break;
        }
    }
    assert!(
        matches!(terminal, Some(RenderDispatcherEvent::JobFailed { .. })),
        "RenderDispatcherManager must emit JobFailed for unauthenticated worker, got: {terminal:?}"
    );
    assert!(
        !out_path.exists(),
        "Output file must not be created when worker auth fails"
    );

    cmd_tx.send(RenderDispatcherCommand::Stop).unwrap();
    drop(cmd_tx);
    let _ = mgr.await;
    let _ = worker_stop.send(());

    // 2. Even if require_auth=false, worker returning JOB_ERROR(UNAUTHENTICATED) on SubmitJob must fail
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reject_port = listener.local_addr().unwrap().port();
    let (r_stop_tx, mut r_stop_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut r_stop_rx => break,
                res = listener.accept() => {
                    let Ok((mut s, _)) = res else { break };
                    tokio::spawn(async move {
                        if let Ok(hello_env) = read_envelope(&mut s).await {
                            if hello_env.kind == MessageKind::Hello {
                                let reply = Envelope::hello(
                                    "mock-unauth-enforcer",
                                    "1.0.0",
                                    pocketbridge_core::AgentRole::Worker,
                                );
                                let _ = write_envelope(&mut s, &reply).await;
                            }
                        }
                        if let Ok(job_env) = read_envelope(&mut s).await {
                            if job_env.kind == MessageKind::SubmitJob {
                                let req: SubmitJobPayload = serde_json::from_value(job_env.payload).unwrap();
                                let err = Envelope::job_error(
                                    req.job_id,
                                    "UNAUTHENTICATED",
                                    "Session must authenticate before submitting render jobs",
                                );
                                let _ = write_envelope(&mut s, &err).await;
                            }
                        }
                    });
                }
            }
        }
    });

    let out_path_2 = tmp_dir.path().join("unauth_never_2.rgba");
    let opts_2 = RenderDispatchOptions {
        worker_port: reject_port,
        lan_host: Some(("127.0.0.1".to_string(), reject_port)),
        pairing_code: None,
        require_auth: false,
        adb_fallback: false,
    };
    let (ev_tx2, _ev_rx2) = tokio::sync::mpsc::unbounded_channel();
    let res_2 = pocketbridge_host::tui::rendering::dispatch_render_job(
        RenderJob {
            job_id: "m3-unauth-reject-02".to_string(),
            output_path: out_path_2.to_string_lossy().to_string(),
            ..job
        },
        &opts_2,
        &ev_tx2,
        None,
    )
    .await;
    assert!(
        res_2.is_err(),
        "JOB_ERROR(UNAUTHENTICATED) must be rejected"
    );
    assert!(!out_path_2.exists());
    let _ = r_stop_tx.send(());
}

#[tokio::test]
async fn test_m3_render_dispatcher_multi_frame_partition_dispatch_and_live_options() {
    let tmp_dir = tempfile::TempDir::new().unwrap();
    let sock_path = tmp_dir.path().join("render_multiframe.sock");
    let out_path = tmp_dir.path().join("multiframe_out.bin");

    // Mock authenticated worker that returns deterministic per-partition frame payloads
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let worker_port = listener.local_addr().unwrap().port();
    let (worker_stop, mut stop_rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        let mut auth_state = WorkerAuthState::new("mock-frame-worker").with_code("314159");
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                res = listener.accept() => {
                    let Ok((mut stream, _)) = res else { break };
                    if auth_state
                        .authenticate_stream(&mut stream, "FrameWorker", "1.0.0")
                        .await
                        .is_err()
                    {
                        continue;
                    }
                    while let Ok(env) = read_envelope(&mut stream).await {
                        if env.kind != MessageKind::SubmitJob {
                            continue;
                        }
                        let req: SubmitJobPayload = serde_json::from_value(env.payload).unwrap();
                        let _ = write_envelope(&mut stream, &Envelope::job_accepted(&req.job_id, "a1", 1)).await;

                        let sf = req.input_parameters.get("start_frame").and_then(|v| v.as_u64()).unwrap_or(1) as u8;
                        let fc = req.input_parameters.get("frame_count").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                        // 32 bytes per frame
                        let bytes = vec![sf; fc * 32];
                        let sha = format!("{:x}", Sha256::digest(&bytes));

                        let _ = write_envelope(
                            &mut stream,
                            &Envelope::result_chunk(ResultChunkPayload {
                                job_id: req.job_id.clone(),
                                chunk_index: 0,
                                total_chunks: 1,
                                data_base64: base64_encode(&bytes),
                                sha256: Some(sha.clone()),
                            }),
                        ).await;

                        let _ = write_envelope(
                            &mut stream,
                            &Envelope::result_manifest(ResultManifestPayload {
                                job_id: req.job_id,
                                adapter_id: req.adapter_id,
                                status: "succeeded".into(),
                                output_size_bytes: bytes.len(),
                                output_sha256: sha,
                                compute_duration_ms: 4,
                                records_processed: fc as u64,
                                metadata: serde_json::json!({"mode": "frames", "start_frame": sf}),
                            }),
                        ).await;
                    }
                }
            }
        }
    });

    // Start dispatcher with stale initial options, then update via SharedRenderOptions RwLock
    let shared_opts = Arc::new(tokio::sync::RwLock::new(RenderDispatchOptions {
        worker_port: 1,
        lan_host: None,
        pairing_code: None,
        require_auth: true,
        adb_fallback: false,
    }));

    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let mgr = pocketbridge_host::tui::rendering::spawn_render_dispatcher_shared(
        Some(sock_path.clone()),
        Arc::clone(&shared_opts),
        None,
        None,
        cmd_rx,
        ev_tx,
    );
    cmd_tx.send(RenderDispatcherCommand::Start).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(3), ev_rx.recv())
        .await
        .unwrap()
        .unwrap();

    // Update shared_opts dynamically (simulating handle_pair_submit / Settings port change)
    {
        let mut w = shared_opts.write().await;
        w.worker_port = worker_port;
        w.lan_host = Some(("127.0.0.1".to_string(), worker_port));
        w.pairing_code = Some("314159".to_string());
    }

    let job = RenderJob {
        job_id: "m3-multiframe-01".to_string(),
        backend: RendererBackend::Ffmpeg,
        scene_path: "/scenes/anim.mp4".to_string(),
        output_path: out_path.to_string_lossy().to_string(),
        output_format: "raw".to_string(),
        width: 16,
        height: 16,
        start_frame: 1,
        end_frame: 8,
        tile_width: None,
        tile_height: None,
        pixel_format: PixelFormat::Rgba8,
        extra_args: Vec::new(),
    };

    let us = UnixStream::connect(&sock_path).await.unwrap();
    let (ur, mut uw) = us.into_split();
    uw.write_all(format!("{}\n", serde_json::to_string(&job).unwrap()).as_bytes())
        .await
        .unwrap();
    uw.flush().await.unwrap();

    let mut lines = BufReader::new(ur).lines();
    let mut progress_count = 0usize;
    let mut completed = None;
    while let Ok(Ok(Some(line))) =
        tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
    {
        let ev: RenderDispatcherEvent = serde_json::from_str(&line).unwrap();
        match ev {
            RenderDispatcherEvent::SliceProgress { .. } => progress_count += 1,
            RenderDispatcherEvent::JobCompleted {
                slices,
                bytes_written,
                sha256,
                ..
            } => {
                completed = Some((slices, bytes_written, sha256));
                break;
            }
            RenderDispatcherEvent::JobFailed { error, .. } => {
                panic!("Multi-frame partition dispatch failed: {error}");
            }
            _ => {}
        }
    }

    assert_eq!(progress_count, 4, "8 frames should partition into 4 slices");
    let (slices, bytes_written, sha256) = completed.expect("Expected JobCompleted");
    assert_eq!(slices, 4);
    assert_eq!(bytes_written, 8 * 32);
    let written = std::fs::read(&out_path).unwrap();
    assert_eq!(written.len(), 8 * 32);
    assert_eq!(format!("{:x}", Sha256::digest(&written)), sha256);
    // Verify frame partitions concatenated in order: frames 1..=2 (1), 3..=4 (3), 5..=6 (5), 7..=8 (7)
    assert_eq!(&written[0..64], &[1u8; 64]);
    assert_eq!(&written[64..128], &[3u8; 64]);
    assert_eq!(&written[128..192], &[5u8; 64]);
    assert_eq!(&written[192..256], &[7u8; 64]);

    cmd_tx.send(RenderDispatcherCommand::Stop).unwrap();
    drop(cmd_tx);
    let _ = mgr.await;
    let _ = worker_stop.send(());
}
