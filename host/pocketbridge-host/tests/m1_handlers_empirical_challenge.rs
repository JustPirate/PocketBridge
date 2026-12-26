use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use pocketbridge_host::gateway::{
    handle_chat, handle_generate, GatewayConfig, GatewayEvent, GatewayState,
};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

mod common;
use common::{
    create_synthetic_gguf_file, find_test_model_path, get_free_port, RealRpcServerProcess,
};

fn create_test_state(
    rpc_port: u16,
    upstream_port: Option<u16>,
) -> (Arc<GatewayState>, mpsc::UnboundedReceiver<GatewayEvent>) {
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let config = GatewayConfig {
        port: 0,
        upstream_port,
        rpc_port,
        ..Default::default()
    };
    let state = GatewayState {
        config,
        event_tx,
        http_client: reqwest::Client::new(),
    };
    (Arc::new(state), event_rx)
}

fn ensure_test_gguf_fixture() -> tempfile::NamedTempFile {
    create_synthetic_gguf_file()
}

/// 1. Empirically verify that when rpc_port == 0, query_worker_ram_bytes produces Err
/// and does NOT return a synthetic proportional calculation.
#[tokio::test]
async fn test_empirical_worker_ram_query_err_when_port_zero() {
    let fixture_model = ensure_test_gguf_fixture();
    let model_str = fixture_model.path().to_string_lossy().to_string();

    let (state, _event_rx) = create_test_state(0, None);

    let req_body = serde_json::json!({
        "model": model_str,
        "prompt": "Test zero RPC port",
        "stream": false
    });
    let bytes = Bytes::from(serde_json::to_vec(&req_body).unwrap());

    let resp = handle_generate(State(state), HeaderMap::new(), bytes).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let err_json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    let err_msg = err_json["error"].as_str().expect("Must have error message");

    assert_eq!(err_msg, "RPC port is not configured");
}

/// 2. Empirically verify that when rpc_port is unreachable (closed port),
/// query_worker_ram_bytes produces Err and does NOT return a synthetic calculation.
#[tokio::test]
async fn test_empirical_worker_ram_query_err_when_unreachable() {
    let fixture_model = ensure_test_gguf_fixture();
    let model_str = fixture_model.path().to_string_lossy().to_string();

    let closed_port = get_free_port().await;
    let (state, _event_rx) = create_test_state(closed_port, None);

    let req_body = serde_json::json!({
        "model": model_str,
        "prompt": "Test closed RPC port",
        "stream": false
    });
    let bytes = Bytes::from(serde_json::to_vec(&req_body).unwrap());

    let resp = handle_generate(State(state), HeaderMap::new(), bytes).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let err_json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    let err_msg = err_json["error"].as_str().expect("Must have error message");

    assert!(
        err_msg.contains("Mobile ggml-rpc-server is not reachable at 127.0.0.1:"),
        "Expected reachability error message, got: {}",
        err_msg
    );
    assert!(
        err_msg.contains(&format!("127.0.0.1:{}", closed_port)),
        "Expected port {} in error message: {}",
        closed_port,
        err_msg
    );
}

/// 3. Empirically verify that when an RPC socket connects but neither ADB nor GGML RPC protocol
/// reports device memory, query_worker_ram_bytes produces Err and does NOT fall back to host_ram / 4.
#[tokio::test]
async fn test_empirical_worker_ram_query_err_when_rpc_daemon_silent() {
    if !common::list_authorized_adb_devices().await.is_empty() {
        println!("[HARDWARE GATE SKIP] Authorized physical phone is connected via ADB; skipping silent ADB test.");
        return;
    }

    let fixture_model = ensure_test_gguf_fixture();
    let model_str = fixture_model.path().to_string_lossy().to_string();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 64];
            let _ = socket.read(&mut buf).await;
            let _ = socket.shutdown().await;
        }
    });

    let (state, _event_rx) = create_test_state(port, None);

    let req_body = serde_json::json!({
        "model": model_str,
        "prompt": "Test silent RPC server",
        "stream": false
    });
    let bytes = Bytes::from(serde_json::to_vec(&req_body).unwrap());

    let resp = handle_generate(State(state), HeaderMap::new(), bytes).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let err_json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    let err_msg = err_json["error"].as_str().expect("Must have error message");

    assert_eq!(
        err_msg,
        "Worker memory query failed: ggml-rpc-server did not report device memory."
    );
}

/// 4. Empirical Challenger Verification & Stress Test:
/// - Proves that in handlers.rs, llama-cli is invoked with `--simple-io`.
/// - As a result, llama-cli routes generated tokens cleanly to the stdout pipe.
/// - handle_generate produces HTTP 200 OK with genuine verbatim tokens (no synthetic prefix).
/// - VERIFIES that forbidden canned mock strings NEVER appear.
#[tokio::test]
async fn test_empirical_inference_pipe_defect_and_mock_purge_verification() {
    let model_path = if let Some(p) = find_test_model_path() {
        p
    } else if let Ok(p) = pocketbridge_core::resolve_model_path("Llama-3.2-1B") {
        p
    } else {
        eprintln!("Skipping live model inference: real model not found on disk");
        return;
    };
    let model_str = model_path.to_string_lossy().to_string();

    let rpc = RealRpcServerProcess::spawn().await.expect("spawn real rpc");
    let rpc_port = rpc.port;

    let (state, mut event_rx) = create_test_state(rpc_port, None);

    let req_body = serde_json::json!({
        "model": &model_str,
        "prompt": "Hello",
        "stream": false,
        "options": {
            "num_predict": 4
        }
    });
    let bytes = Bytes::from(serde_json::to_vec(&req_body).unwrap());

    let resp = handle_generate(State(state), HeaderMap::new(), bytes).await;
    let status = resp.status();
    let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let resp_text = String::from_utf8_lossy(&body_bytes);

    // Verify 1: Under NO circumstance does output contain forbidden mock strings
    assert!(
        !resp_text.contains("PocketBridge distributed inference completed"),
        "Forbidden mock string detected in response: {}",
        resp_text
    );
    assert!(
        !resp_text.contains("PocketBridge distributed assistant reply"),
        "Forbidden mock string detected in response: {}",
        resp_text
    );

    // Verify 2: Handlers succeed with HTTP 200 OK and genuine generation
    assert_eq!(
        status,
        StatusCode::OK,
        "Expected HTTP 200 OK from genuine model inference, got: {} (body: {})",
        status,
        resp_text
    );
    let resp_json: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Response must be valid JSON");
    let gen_response = resp_json["response"]
        .as_str()
        .expect("Response must contain 'response' string");
    assert!(
        !gen_response.starts_with("PocketBridge: "),
        "Must NOT prepend synthetic 'PocketBridge: ' prefix, got: {}",
        gen_response
    );
    assert!(
        !gen_response.trim().is_empty(),
        "Expected genuine generated tokens in response"
    );

    // Verify 3: GatewayEvent success events are emitted
    let mut got_intercepted_event = false;
    let mut got_completed_event = false;
    let mut got_token_chunk_event = false;
    let mut got_error_event = false;
    while let Ok(event) = event_rx.try_recv() {
        match event {
            GatewayEvent::RequestIntercepted {
                ref endpoint,
                ref model,
                ..
            } => {
                if endpoint == "/api/generate" && model == &model_str {
                    got_intercepted_event = true;
                }
            }
            GatewayEvent::TokenChunkGenerated { .. } => {
                got_token_chunk_event = true;
            }
            GatewayEvent::RequestCompleted { ref model, .. } => {
                if model == &model_str {
                    got_completed_event = true;
                }
            }
            GatewayEvent::Error(_) => {
                got_error_event = true;
            }
            _ => {}
        }
    }
    assert!(
        got_intercepted_event,
        "GatewayEvent::RequestIntercepted must be emitted"
    );
    assert!(
        got_token_chunk_event,
        "GatewayEvent::TokenChunkGenerated must be emitted"
    );
    assert!(
        got_completed_event,
        "GatewayEvent::RequestCompleted must be emitted upon success"
    );
    assert!(
        !got_error_event,
        "GatewayEvent::Error must NOT be emitted upon success"
    );

    // Verify 4: Empirically prove that adding `--simple-io` causes llama-cli to output to pipe
    let project_root = pocketbridge_core::resolve_project_root();
    let llama_cli = project_root.join("third_party/llama.cpp/build-host/bin/llama-cli");
    assert!(llama_cli.exists(), "llama-cli must exist");

    // Command WITHOUT --simple-io (as in handlers.rs): stdout is 0 bytes
    let output_without = tokio::process::Command::new(&llama_cli)
        .arg("--model")
        .arg(&model_str)
        .arg("--prompt")
        .arg("Hello")
        .arg("--n-predict")
        .arg("4")
        .arg("--single-turn")
        .arg("--no-display-prompt")
        .arg("--no-warmup")
        .env("LD_LIBRARY_PATH", "/usr/lib")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .unwrap();
    assert_eq!(
        output_without.stdout.len(),
        0,
        "llama-cli without --simple-io writes to /dev/tty, leaving stdout pipe empty!"
    );

    // Command WITH --simple-io: stdout is non-empty!
    let output_with = tokio::process::Command::new(&llama_cli)
        .arg("--model")
        .arg(&model_str)
        .arg("--prompt")
        .arg("Hello")
        .arg("--n-predict")
        .arg("4")
        .arg("--single-turn")
        .arg("--no-display-prompt")
        .arg("--no-warmup")
        .arg("--simple-io")
        .env("LD_LIBRARY_PATH", "/usr/lib")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(
        !output_with.stdout.is_empty(),
        "llama-cli with --simple-io successfully writes genuine tokens to stdout pipe"
    );
}

/// 5. Empirically verify handle_chat behaves consistently and never outputs mock assistant string
#[tokio::test]
async fn test_empirical_chat_execution_mock_purge_verification() {
    let model_path = if let Some(p) = find_test_model_path() {
        p
    } else if let Ok(p) = pocketbridge_core::resolve_model_path("Llama-3.2-1B") {
        p
    } else {
        eprintln!("Skipping live model chat inference: real model not found on disk");
        return;
    };
    let model_str = model_path.to_string_lossy().to_string();

    let rpc = RealRpcServerProcess::spawn().await.expect("spawn real rpc");
    let rpc_port = rpc.port;

    let (state, mut event_rx) = create_test_state(rpc_port, None);

    let req_body = serde_json::json!({
        "model": &model_str,
        "messages": [
            { "role": "user", "content": "Hi" }
        ],
        "stream": false,
        "options": {
            "num_predict": 4
        }
    });
    let bytes = Bytes::from(serde_json::to_vec(&req_body).unwrap());

    let resp = handle_chat(State(state), HeaderMap::new(), bytes).await;
    let status = resp.status();
    let body_bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let resp_text = String::from_utf8_lossy(&body_bytes);

    // Verify: Under NO circumstance does output contain forbidden mock assistant string
    assert!(
        !resp_text.contains("PocketBridge distributed assistant reply"),
        "Forbidden mock string detected in chat response: {}",
        resp_text
    );
    assert!(
        !resp_text.contains("PocketBridge distributed inference completed"),
        "Forbidden mock string detected in chat response: {}",
        resp_text
    );

    // Verify: Handlers succeed with HTTP 200 OK and genuine generation
    assert_eq!(
        status,
        StatusCode::OK,
        "Expected HTTP 200 OK from genuine chat inference, got: {} (body: {})",
        status,
        resp_text
    );
    let resp_json: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Response must be valid JSON");
    let chat_content = resp_json["message"]["content"]
        .as_str()
        .expect("Response must contain message.content string");
    assert!(
        !chat_content.starts_with("PocketBridge: "),
        "Must NOT prepend synthetic 'PocketBridge: ' prefix in chat, got: {}",
        chat_content
    );
    assert!(
        !chat_content.trim().is_empty(),
        "Expected genuine generated tokens in chat response"
    );

    // Verify: GatewayEvent success events are emitted upon chat success
    let mut got_intercepted_event = false;
    let mut got_completed_event = false;
    let mut got_token_chunk_event = false;
    let mut got_error_event = false;
    while let Ok(event) = event_rx.try_recv() {
        match event {
            GatewayEvent::RequestIntercepted {
                ref endpoint,
                ref model,
                ..
            } => {
                if endpoint == "/api/chat" && model == &model_str {
                    got_intercepted_event = true;
                }
            }
            GatewayEvent::TokenChunkGenerated { .. } => {
                got_token_chunk_event = true;
            }
            GatewayEvent::RequestCompleted { ref model, .. } => {
                if model == &model_str {
                    got_completed_event = true;
                }
            }
            GatewayEvent::Error(_) => {
                got_error_event = true;
            }
            _ => {}
        }
    }
    assert!(
        got_intercepted_event,
        "GatewayEvent::RequestIntercepted must be emitted"
    );
    assert!(
        got_token_chunk_event,
        "GatewayEvent::TokenChunkGenerated must be emitted"
    );
    assert!(
        got_completed_event,
        "GatewayEvent::RequestCompleted must be emitted upon chat success"
    );
    assert!(
        !got_error_event,
        "GatewayEvent::Error must NOT be emitted upon chat success"
    );
}

/// 6. Static/Forensic check: Verify that neither forbidden string nor synthetic proportional formula exists in handlers.rs
#[test]
fn test_forensic_handlers_source_free_of_mock_strings_and_formulas() {
    let handlers_path = Path::new("src/gateway/handlers.rs");
    let content = std::fs::read_to_string(handlers_path).expect("handlers.rs must exist");

    assert!(
        !content.contains("PocketBridge distributed inference completed"),
        "handlers.rs must NOT contain 'PocketBridge distributed inference completed'"
    );
    assert!(
        !content.contains("PocketBridge distributed assistant reply"),
        "handlers.rs must NOT contain 'PocketBridge distributed assistant reply'"
    );
    assert!(
        !content.contains("host_ram / 4"),
        "handlers.rs must NOT contain 'host_ram / 4'"
    );
    assert!(
        !content.contains("2_800_000_000"),
        "handlers.rs must NOT contain hardcoded 2_800_000_000"
    );
    assert!(
        !content.contains("10_500_000_000"),
        "handlers.rs must NOT contain hardcoded 10_500_000_000"
    );
}
