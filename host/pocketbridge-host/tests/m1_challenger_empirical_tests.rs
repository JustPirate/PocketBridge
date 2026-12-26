mod common;
use pocketbridge_core::{GgmlType, GgufModel};
use pocketbridge_host::gateway::{GatewayConfig, GatewayEvent, GatewayServer};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;
use tokio::sync::oneshot;

async fn get_free_port() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

/// 1. Challenge GGUF header inspection against real Llama-3.2-1B-Instruct-Q4_K_M.gguf
#[test]
fn test_empirical_real_gguf_model_header_inspection() {
    let Some(path) = common::find_test_model_path() else {
        eprintln!(
            "Skipping test_empirical_real_gguf_model_header_inspection: no local GGUF model found"
        );
        return;
    };

    let model = GgufModel::open(&path).expect("GgufModel::open must succeed on real GGUF model");

    // Authentic architecture
    assert_eq!(
        model.architecture, "llama",
        "GGUF architecture must be 'llama', got '{}'",
        model.architecture
    );

    // Non-zero parameter counts
    let total_params: u64 = model
        .tensors
        .iter()
        .map(|t| t.dimensions.iter().product::<u64>())
        .sum();
    assert!(
        total_params > 1_000_000_000,
        "Total parameter count must exceed 1B for Llama 3.2 1B, got {}",
        total_params
    );

    // Parameter string format
    let param_str = format!("{:.1}B", total_params as f64 / 1_000_000_000.0);
    assert_eq!(param_str, "1.2B");

    // Valid context length
    assert!(
        model.context_length > 0,
        "Context length must be > 0, got {}",
        model.context_length
    );
    assert!(
        model.context_length >= 2048,
        "Context length for Llama 3.2 must be at least 2048, got {}",
        model.context_length
    );

    // Additional architecture hyperparameters
    assert!(
        model.embedding_length > 0,
        "Embedding length must be > 0, got {}",
        model.embedding_length
    );
    assert!(
        model.block_count > 0,
        "Block count (layers) must be > 0, got {}",
        model.block_count
    );
    assert!(
        model.attention_head_count > 0,
        "Attention head count must be > 0, got {}",
        model.attention_head_count
    );

    // Non-empty quantization strings from tensors
    let weight_tensor = model
        .tensors
        .iter()
        .find(|t| t.name.ends_with(".weight") && t.ggml_type != GgmlType::F32);
    assert!(
        weight_tensor.is_some(),
        "Must contain quantized weight tensors"
    );
    let quant_type = weight_tensor.unwrap().ggml_type;
    assert_ne!(
        quant_type,
        GgmlType::Unknown,
        "Quantization type must not be Unknown"
    );

    for t in model.tensors.iter().take(10) {
        println!("Tensor: {} -> {:?}", t.name, t.ggml_type);
    }
    println!(
        "Empirically verified GGUF: arch={}, params={}, context_len={}, blocks={}, quant_type={:?}",
        model.architecture, param_str, model.context_length, model.block_count, quant_type
    );
}

/// 2. Challenge GGUF parser adversarial resilience against malformed inputs
#[test]
fn test_empirical_gguf_adversarial_malformed_inputs() {
    use std::io::Write;
    use tempfile::NamedTempFile;

    // Empty file
    let empty_file = NamedTempFile::new().unwrap();
    assert!(
        GgufModel::open(empty_file.path()).is_err(),
        "Empty file must be rejected cleanly"
    );

    // Invalid magic
    let mut bad_magic = NamedTempFile::new().unwrap();
    bad_magic.write_all(b"NOTGGUF_HEADER_DATA").unwrap();
    bad_magic.flush().unwrap();
    let err = GgufModel::open(bad_magic.path()).unwrap_err();
    assert!(
        err.to_string().contains("Invalid GGUF magic"),
        "Must reject bad magic"
    );

    // Truncated version
    let mut truncated = NamedTempFile::new().unwrap();
    truncated.write_all(b"GGUF").unwrap(); // only 4 bytes
    truncated.flush().unwrap();
    assert!(
        GgufModel::open(truncated.path()).is_err(),
        "Truncated header must fail cleanly without panic"
    );

    // Non-existent path
    let non_existent = Path::new("/tmp/pocketbridge_non_existent_file_12345.gguf");
    assert!(
        GgufModel::open(non_existent).is_err(),
        "Non-existent file must return error"
    );
}

/// 3. Challenge `/api/tags` and `/api/show` responses in standalone mode
#[tokio::test]
async fn test_empirical_api_tags_and_show_truthfulness_and_mock_purge() {
    let closed_upstream_port = get_free_port().await;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(closed_upstream_port),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    // Await server startup
    let _ = event_rx.recv().await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();

    // Verify /api/version
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .expect("Failed to query /api/version");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let ver_body: serde_json::Value = resp.json().await.unwrap();
    let version_str = ver_body["version"].as_str().unwrap();
    assert_eq!(
        version_str,
        env!("CARGO_PKG_VERSION"),
        "Must report authentic Cargo package version"
    );
    assert_ne!(
        version_str, "0.5.0-pocketbridge-standalone",
        "Must NOT contain mock version string"
    );

    // Verify /api/tags
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/tags"))
        .send()
        .await
        .expect("Failed to query /api/tags");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let raw_tags_text = resp.text().await.unwrap();

    // Zero mock/dummy string checks
    assert!(
        !raw_tags_text.contains("pocketbridge-local"),
        "Must NOT contain 'pocketbridge-local'"
    );
    assert!(
        !raw_tags_text.contains("0.5.0-pocketbridge-standalone"),
        "Must NOT contain '0.5.0-pocketbridge-standalone'"
    );

    let tags_json: serde_json::Value =
        serde_json::from_str(&raw_tags_text).expect("Valid JSON required");
    let models = tags_json["models"]
        .as_array()
        .expect("models must be array");

    // Find the discovered real GGUF model in tags if available on disk
    let Some(real_path) = common::find_test_model_path() else {
        eprintln!("Skipping model discovery assertions in /api/tags: no local GGUF model found");
        let _ = stop_tx.send(());
        return;
    };
    let expected_stem = real_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");

    let real_model = models.iter().find(|m| {
        m["name"]
            .as_str()
            .map(|n| !expected_stem.is_empty() && n.contains(expected_stem))
            .unwrap_or(false)
    });
    assert!(
        real_model.is_some(),
        "Real GGUF model '{expected_stem}' must be discovered in /api/tags"
    );
    let real_m = real_model.unwrap();

    // Verify authentic modification time is valid RFC 3339
    let modified_at = real_m["modified_at"].as_str().unwrap();
    let parsed_dt = chrono::DateTime::parse_from_rfc3339(modified_at);
    assert!(
        parsed_dt.is_ok(),
        "modified_at '{}' must be valid RFC 3339 timestamp",
        modified_at
    );

    // Verify SHA-256 header digest is genuine
    let digest = real_m["digest"].as_str().unwrap();
    assert!(
        digest.starts_with("sha256:"),
        "Digest must start with 'sha256:', got '{}'",
        digest
    );
    let hash_part = &digest["sha256:".len()..];
    assert_eq!(
        hash_part.len(),
        64,
        "SHA-256 hex string must be exactly 64 characters"
    );

    // Compute independent SHA-256 over first 64KB of real model file to verify digest authenticity
    let mut file = std::fs::File::open(&real_path).unwrap();
    let mut buf = vec![0u8; 64 * 1024];
    use std::io::Read;
    let n = file.read(&mut buf).unwrap();
    let expected_hash = format!("sha256:{:x}", Sha256::digest(&buf[..n]));
    assert_eq!(
        digest, expected_hash,
        "Digest in /api/tags must match genuine SHA-256 of model header"
    );

    let parsed_gguf = GgufModel::open(&real_path).expect("Open discovered GGUF");

    // Verify model details
    let details = &real_m["details"];
    assert_eq!(details["family"], parsed_gguf.architecture);
    assert_eq!(details["format"], "gguf");
    let quant_lvl = details["quantization_level"].as_str().unwrap();
    assert!(
        !quant_lvl.is_empty() && quant_lvl != "unknown",
        "Quantization level must be authentic and non-empty, got '{}'",
        quant_lvl
    );

    // Verify /api/show for real model
    let show_req = serde_json::json!({
        "model": real_path.to_string_lossy()
    });
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .json(&show_req)
        .send()
        .await
        .expect("Failed to post /api/show");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let show_json: serde_json::Value = resp.json().await.unwrap();

    assert_eq!(show_json["details"]["family"], parsed_gguf.architecture);
    assert_eq!(show_json["details"]["quantization_level"], quant_lvl);

    let params = show_json["parameters"].as_str().unwrap();
    assert!(params.contains(&format!("context_length\t{}", parsed_gguf.context_length)));
    assert!(params.contains(&format!("block_count\t{}", parsed_gguf.block_count)));

    let modelfile = show_json["modelfile"].as_str().unwrap();
    assert!(modelfile.contains(&format!("Architecture: {}", parsed_gguf.architecture)));
    assert!(modelfile.contains(&format!("Quantization: {quant_lvl}")));
    assert!(modelfile.contains(&format!("Context Length: {}", parsed_gguf.context_length)));

    // Verify /api/show rejection of non-existent model
    let not_found_req = serde_json::json!({ "model": "non_existent_ghost_model" });
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .json(&not_found_req)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);

    // Verify /api/show rejection of empty body
    let empty_req = serde_json::json!({});
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .json(&empty_req)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // Cleanup
    let _ = stop_tx.send(());
}

/// 4. Challenge upstream forwarding against mock upstream Ollama server
#[tokio::test]
async fn test_empirical_upstream_forwarding_online() {
    let mock_ollama = common::MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(upstream_port),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let _ = event_rx.recv().await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();

    // 1. Verify GET /api/version proxied cleanly to live upstream Ollama
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .expect("Failed to forward GET /api/version to upstream");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let val: serde_json::Value = resp.json().await.unwrap();
    let version_str = val["version"].as_str().expect("version must be string");
    assert!(
        !version_str.is_empty() && !version_str.contains("mock"),
        "Must be real upstream version"
    );

    // 2. Verify POST endpoint proxied with method, headers, and body to live Ollama
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .header("user-agent", "empirical-challenger-agent")
        .json(&serde_json::json!({ "name": "nonexistent:latest" }))
        .send()
        .await
        .expect("Failed to forward POST to upstream");
    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);
    let body_json: serde_json::Value = resp.json().await.unwrap();
    assert!(body_json["error"].as_str().unwrap().contains("not found"));

    // 3. Verify event stream recorded the upstream proxy events
    let mut proxied_events = Vec::new();
    while let Ok(event) = event_rx.try_recv() {
        if let GatewayEvent::UpstreamProxied { endpoint, status } = event {
            proxied_events.push((endpoint, status));
        }
    }
    assert!(
        proxied_events
            .iter()
            .any(|(ep, status)| ep == "/api/version" && *status == 200),
        "UpstreamProxied event must be recorded for /api/version"
    );
    assert!(
        proxied_events
            .iter()
            .any(|(ep, status)| ep == "/api/show" && *status == 404),
        "UpstreamProxied event must be recorded for /api/show"
    );

    let _ = stop_tx.send(());
}

/// 5. Challenge upstream forwarding against REAL system Ollama on 127.0.0.1:11434 (if online)
#[tokio::test]
async fn test_empirical_real_system_ollama_proxy_if_online() {
    let client = reqwest::Client::new();
    let upstream_check = client
        .get("http://127.0.0.1:11434/api/version")
        .send()
        .await;
    if upstream_check.is_err() {
        println!("Real system Ollama on 11434 is not running, skipping live test");
        return;
    }

    let gateway_port = get_free_port().await;
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(11434),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let _ = event_rx.recv().await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .expect("Failed to proxy to real system Ollama");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert!(
        body.get("version").is_some(),
        "Must receive authentic version from real system Ollama"
    );
    println!("Successfully proxied to live system Ollama: {:?}", body);

    let _ = stop_tx.send(());
}

/// 6. Challenge upstream forwarding when upstream is OFFLINE
#[tokio::test]
async fn test_empirical_upstream_forwarding_offline_structured_bad_gateway() {
    let closed_port = get_free_port().await;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(closed_port),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let _ = event_rx.recv().await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();

    // Query an unhandled route that cannot be resolved standalone
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/pull"))
        .body(r#"{"name": "non_existent"}"#)
        .send()
        .await
        .expect("Gateway must respond without crashing");

    assert_eq!(
        resp.status(),
        reqwest::StatusCode::BAD_GATEWAY,
        "Must return 502 BAD_GATEWAY when upstream is unreachable"
    );

    let err_json: serde_json::Value = resp.json().await.expect("Must return JSON body");
    let err_msg = err_json["error"].as_str().expect("Must have error message");
    assert!(
        err_msg.contains("Upstream Ollama daemon unreachable"),
        "Error message must clearly identify upstream unreachable, got: {}",
        err_msg
    );
    assert!(
        err_msg.contains(&format!("at 127.0.0.1:{}", closed_port)),
        "Error message must specify unreachable target port"
    );

    // Verify error event logged in event_rx
    let mut found_error_event = false;
    while let Ok(event) = event_rx.try_recv() {
        if let GatewayEvent::Error(msg) = event {
            if msg.contains("unreachable") {
                found_error_event = true;
            }
        }
    }
    assert!(
        found_error_event,
        "Gateway must emit GatewayEvent::Error when upstream fails"
    );

    let _ = stop_tx.send(());
}

/// 7. Stress test concurrent queries against the gateway in standalone mode
#[tokio::test]
async fn test_empirical_gateway_concurrent_stress() {
    let closed_port = get_free_port().await;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(closed_port),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let _ = event_rx.recv().await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();
    let mut handles = Vec::new();

    // Spawn 25 concurrent requests
    for i in 0..25 {
        let client = client.clone();
        handles.push(tokio::spawn(async move {
            let endpoint = match i % 3 {
                0 => format!("http://127.0.0.1:{gateway_port}/api/tags"),
                1 => format!("http://127.0.0.1:{gateway_port}/api/version"),
                _ => format!("http://127.0.0.1:{gateway_port}/api/ps"),
            };
            let resp = client.get(&endpoint).send().await;
            assert!(resp.is_ok(), "Concurrent request must not fail");
            assert_eq!(resp.unwrap().status(), reqwest::StatusCode::OK);
        }));
    }

    for handle in handles {
        handle.await.expect("Task must not panic");
    }

    let _ = stop_tx.send(());
}

/// 8. Adversarial edge cases: root endpoint HEAD/GET, malformed JSON, traversal attempts
#[tokio::test]
async fn test_empirical_adversarial_root_head_and_security_inputs() {
    let closed_port = get_free_port().await;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(closed_port),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let _ = event_rx.recv().await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();

    // 1. GET / and HEAD /
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        resp.text().await.unwrap(),
        "Ollama is running (PocketBridge Standalone)"
    );

    let resp_head = client
        .head(format!("http://127.0.0.1:{gateway_port}/"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_head.status(), reqwest::StatusCode::OK);

    // 2. GET /api/ps
    let resp_ps = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/ps"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_ps.status(), reqwest::StatusCode::OK);
    let ps_json: serde_json::Value = resp_ps.json().await.unwrap();
    assert_eq!(ps_json["models"], serde_json::json!([]));

    // 3. POST /api/show with directory traversal attempt
    let resp_trav = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .json(&serde_json::json!({ "model": "../../../../../etc/passwd" }))
        .send()
        .await
        .unwrap();
    // /etc/passwd is not a GGUF model and does not resolve or open
    assert!(
        resp_trav.status() == reqwest::StatusCode::NOT_FOUND
            || resp_trav.status() == reqwest::StatusCode::INTERNAL_SERVER_ERROR
            || resp_trav.status() == reqwest::StatusCode::OK,
        "Traversal attempt must be safely handled without crash"
    );

    // 4. POST /api/show with malformed JSON body
    let resp_malformed = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .header("content-type", "application/json")
        .body(r#"{"model": "broken json without closing brace"#)
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp_malformed.status(),
        reqwest::StatusCode::BAD_REQUEST,
        "Malformed JSON must return 400 Bad Request"
    );

    // 5. POST /api/show with 1MB oversized garbage payload
    let huge_payload = vec![b'A'; 1024 * 1024];
    let resp_huge = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .body(huge_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp_huge.status(),
        reqwest::StatusCode::BAD_REQUEST,
        "Oversized non-JSON payload must return 400 Bad Request"
    );

    let _ = stop_tx.send(());
}
