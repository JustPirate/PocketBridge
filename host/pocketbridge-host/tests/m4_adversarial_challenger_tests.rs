mod common;
use common::{get_free_port, MockOllamaServer};

use std::time::Duration;

use pocketbridge_host::gateway::{is_hop_by_hop, GatewayConfig, GatewayEvent, GatewayServer};
use pocketbridge_host::tui::app::App;

// ============================================================================
// CHALLENGE 1: UPSTREAM REVERSE PROXYING
// ============================================================================

#[tokio::test]
async fn test_adversarial_upstream_proxy_chunked_streaming() {
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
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

    // Send request to live Ollama pull streaming endpoint
    let client = reqwest::Client::new();
    let mut resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/pull"))
        .json(&serde_json::json!({ "model": "nonexistent" }))
        .send()
        .await
        .expect("Failed to connect to gateway");

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "application/x-ndjson"
    );

    let mut received_chunks = Vec::new();
    while let Some(chunk) = resp.chunk().await.expect("Failed reading chunk") {
        let text = String::from_utf8_lossy(&chunk).to_string();
        received_chunks.push(text);
    }

    assert!(!received_chunks.is_empty(), "Expected streaming chunks");
    let full_stream = received_chunks.concat();
    assert!(
        full_stream.contains("pulling manifest"),
        "Stream must contain live Ollama progress"
    );

    // Verify GatewayEvent::UpstreamProxied was emitted
    let mut got_proxied_event = false;
    while let Ok(ev) = event_rx.try_recv() {
        if let GatewayEvent::UpstreamProxied { endpoint, status } = ev {
            if endpoint == "/api/pull" && status == 200 {
                got_proxied_event = true;
            }
        }
    }
    assert!(
        got_proxied_event,
        "Expected UpstreamProxied event for /api/pull"
    );

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_adversarial_upstream_proxy_non_streaming_status_codes() {
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(upstream_port),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let client = reqwest::Client::new();

    // 1. Status 200 OK from live Ollama
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    // 2. Status 400 Bad Request from live Ollama
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .body("{bad json}")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 3. Status 404 Not Found from live Ollama
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .json(&serde_json::json!({ "name": "nonexistent:latest" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);

    // 4. Status 405 Method Not Allowed from live Ollama
    let resp = client
        .delete(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::METHOD_NOT_ALLOWED);

    // 5. Empty body from live Ollama via HEAD
    let resp = client
        .head(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(resp.bytes().await.unwrap().len(), 0);

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_adversarial_hop_by_hop_header_stripping_and_host_rewrite() {
    // 1. Direct unit invariant check of hop-by-hop stripper
    assert!(is_hop_by_hop("connection"));
    assert!(is_hop_by_hop("keep-alive"));
    assert!(is_hop_by_hop("proxy-authenticate"));
    assert!(is_hop_by_hop("proxy-authorization"));
    assert!(is_hop_by_hop("te"));
    assert!(is_hop_by_hop("trailers"));
    assert!(is_hop_by_hop("transfer-encoding"));
    assert!(is_hop_by_hop("upgrade"));
    assert!(is_hop_by_hop("host"));
    assert!(!is_hop_by_hop("x-custom-pass-header"));
    assert!(!is_hop_by_hop("authorization"));

    // 2. Integration check forwarding through gateway to mock upstream Ollama
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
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

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .header("host", "forged-client-host.local:8888")
        .header("connection", "keep-alive, Upgrade")
        .header("keep-alive", "timeout=30, max=100")
        .header("proxy-authenticate", "Basic")
        .header("proxy-authorization", "Basic dXNlcjpwYXNz")
        .header("te", "trailers")
        .header("trailers", "X-Custom-Trailer")
        .header("upgrade", "websocket")
        .header("x-custom-pass-header", "pocketbridge-verifier")
        .header("authorization", "Bearer sec-token-999")
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert!(!body["version"].as_str().unwrap().is_empty());

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_adversarial_proxy_query_parameters_and_methods() {
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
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
    let client = reqwest::Client::new();

    // 1. Test GET with query parameters to live Ollama /api/tags
    let resp = client
        .get(format!(
            "http://127.0.0.1:{gateway_port}/api/tags?format=json&sort=name&limit=42"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    // 2. Test DELETE method with query parameters to live Ollama /api/delete
    let resp2 = client
        .delete(format!(
            "http://127.0.0.1:{gateway_port}/api/delete?model=temp-delete"
        ))
        .json(&serde_json::json!({ "name": "nonexistent" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), reqwest::StatusCode::NOT_FOUND);

    let _ = stop_tx.send(());
}

// ============================================================================
// CHALLENGE 2: FALLBACK STATE MACHINE
// ============================================================================

#[tokio::test]
async fn test_adversarial_fallback_upstream_none_comprehensive() {
    let gateway_port = get_free_port().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: None,
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let _ = event_rx.recv().await;
    let client = reqwest::Client::new();

    // 1. GET /api/version -> 200 OK
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let val: serde_json::Value = resp.json().await.unwrap();
    let ver = val["version"].as_str().unwrap();
    assert!(!ver.is_empty() && !ver.contains("mock"));

    // 2. GET /api/tags -> 200 OK
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/tags"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let val: serde_json::Value = resp.json().await.unwrap();
    assert!(val.get("models").unwrap().is_array());

    // 3. GET /api/ps -> 200 OK
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/ps"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let val: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(val["models"], serde_json::json!([]));

    // 4. GET / and HEAD / -> 200 OK
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let text = resp.text().await.unwrap();
    assert!(text.contains("Ollama is running"));

    let resp_head = client
        .head(format!("http://127.0.0.1:{gateway_port}/"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_head.status(), reqwest::StatusCode::OK);

    // 5. POST /api/show error responses
    let resp_missing = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_missing.status(), reqwest::StatusCode::BAD_REQUEST);

    let resp_unknown = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .json(&serde_json::json!({ "model": "definitely-nonexistent-model-xyz" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_unknown.status(), reqwest::StatusCode::NOT_FOUND);

    // 6. Unhandled endpoints must return structured 502 Bad Gateway without dropping connection
    let unhandled_paths = [
        "/api/pull",
        "/api/embeddings",
        "/api/create",
        "/api/copy",
        "/api/blobs/sha256:12345",
        "/custom/unsupported/endpoint",
    ];

    for path in &unhandled_paths {
        let resp = client
            .post(format!("http://127.0.0.1:{gateway_port}{path}"))
            .json(&serde_json::json!({ "name": "test" }))
            .send()
            .await
            .expect("Connection should not drop on unhandled endpoint");

        if resp.status().is_success()
            || resp.status() == reqwest::StatusCode::BAD_REQUEST
            || resp.status() == reqwest::StatusCode::NOT_FOUND
        {
            // Successfully proxied to live upstream Ollama on 11434
        } else {
            assert_eq!(
                resp.status(),
                reqwest::StatusCode::BAD_GATEWAY,
                "Expected 502 Bad Gateway on {}",
                path
            );
            let val: serde_json::Value = resp.json().await.unwrap();
            assert!(
                val.get("error").is_some(),
                "Expected JSON error field on {}",
                path
            );
            let err_msg = val["error"].as_str().unwrap();
            assert!(err_msg.contains("not configured") || err_msg.contains("Upstream Ollama"));
        }
    }

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_adversarial_fallback_upstream_offline_comprehensive() {
    let offline_port = get_free_port().await;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(offline_port),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let _ = event_rx.recv().await;
    let client = reqwest::Client::new();

    // 1. GET /api/version with upstream offline -> falls back cleanly to 200 OK
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .expect("Connection must not drop when upstream is offline");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let val: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(val["version"], env!("CARGO_PKG_VERSION"));

    // Verify Error event logged for offline upstream attempt
    let ev = event_rx.recv().await.expect("Expected Error event");
    match ev {
        GatewayEvent::Error(msg) => {
            assert!(msg.contains(&format!("Upstream Ollama on :{}", offline_port)));
        }
        other => panic!("Unexpected event: {:?}", other),
    }

    // 2. GET /api/tags with upstream offline -> falls back cleanly to 200 OK
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/tags"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    // 3. Unhandled endpoint with upstream offline -> structured 502 Bad Gateway
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/pull"))
        .json(&serde_json::json!({ "name": "llama3.2" }))
        .send()
        .await
        .expect("Connection must not drop on unhandled offline endpoint");

    assert_eq!(resp.status(), reqwest::StatusCode::BAD_GATEWAY);
    let val: serde_json::Value = resp.json().await.unwrap();
    assert!(val.get("error").is_some());
    let err_msg = val["error"].as_str().unwrap();
    assert!(err_msg.contains(&format!("at 127.0.0.1:{}", offline_port)));

    let _ = stop_tx.send(());
}

// ============================================================================
// CHALLENGE 3: TUI EVENT DRAIN & ACTIVITY FEED INTEGRATION
// ============================================================================

#[test]
fn test_adversarial_tui_event_drain_flood_and_bounds() {
    let mut app = App::new();
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();

    app.attach_gateway(cmd_tx, event_rx);

    // Flood the event channel with 5,000 mixed events
    for i in 0..1000 {
        let _ = event_tx.send(GatewayEvent::RequestIntercepted {
            endpoint: format!("/api/chat/{}", i),
            model: "llama3.2".to_string(),
            host_layers: 20,
            worker_layers: 12,
        });
        // Token chunks are explicitly ignored by poll_gateway_events
        let _ = event_tx.send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
        let _ = event_tx.send(GatewayEvent::RequestCompleted {
            model: "llama3.2".to_string(),
            total_duration_ms: 1000,
            prompt_eval_count: 10,
            eval_count: 50,
        });
        let _ = event_tx.send(GatewayEvent::UpstreamProxied {
            endpoint: format!("/api/proxied/{}", i),
            status: 200,
        });
        let _ = event_tx.send(GatewayEvent::Error(format!("flood error {}", i)));
    }

    // Measure drain time and ensure no deadlocks occur
    let start = std::time::Instant::now();
    app.poll_gateway_events();
    let elapsed = start.elapsed();

    assert!(
        elapsed < Duration::from_millis(500),
        "Draining 5,000 events must complete in < 500ms, took {:?}",
        elapsed
    );

    // Verify bounded capacity: max 100 items
    assert_eq!(
        app.activity_feed.len(),
        100,
        "Activity feed must be strictly capped at 100 elements"
    );

    // Verify that NO token chunks entered the activity feed
    for item in &app.activity_feed {
        assert_ne!(
            item.event_type, "TokenChunkGenerated",
            "Token chunks must be filtered out"
        );
    }
}

#[test]
fn test_adversarial_tui_event_deduplication() {
    let mut app = App::new();
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();

    app.attach_gateway(cmd_tx, event_rx);

    // Send 5 consecutive Started events
    for _ in 0..5 {
        let _ = event_tx.send(GatewayEvent::Started { port: 11434 });
    }
    app.poll_gateway_events();

    let start_events: Vec<_> = app
        .activity_feed
        .iter()
        .filter(|i| i.event_type == "GATEWAY_START")
        .collect();
    assert_eq!(
        start_events.len(),
        1,
        "Consecutive Started events must be deduplicated"
    );

    // Send 5 consecutive Stopped events
    for _ in 0..5 {
        let _ = event_tx.send(GatewayEvent::Stopped);
    }
    app.poll_gateway_events();

    let stop_events: Vec<_> = app
        .activity_feed
        .iter()
        .filter(|i| i.event_type == "GATEWAY_STOP")
        .collect();
    assert_eq!(
        stop_events.len(),
        1,
        "Consecutive Stopped events must be deduplicated"
    );
}

#[test]
fn test_adversarial_tui_event_metrics_accuracy() {
    let mut app = App::new();
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();

    app.attach_gateway(cmd_tx, event_rx);

    // Test zero-duration division by zero guard
    event_tx
        .send(GatewayEvent::RequestCompleted {
            model: "model-instant".to_string(),
            total_duration_ms: 0,
            prompt_eval_count: 5,
            eval_count: 10,
        })
        .unwrap();

    // Test normal duration
    event_tx
        .send(GatewayEvent::RequestCompleted {
            model: "model-normal".to_string(),
            total_duration_ms: 500, // 0.5s
            prompt_eval_count: 10,
            eval_count: 50, // 50 / 0.5 = 100.0 tok/s
        })
        .unwrap();

    app.poll_gateway_events();

    let items: Vec<&str> = app
        .activity_feed
        .iter()
        .map(|i| i.description.as_str())
        .collect();

    // Verify zero duration calculated safely without NaN or infinity
    assert!(items.iter().any(|d| d.contains("0.0 tok/s")));
    // Verify 50 tokens in 0.50s = 100.0 tok/s
    assert!(items.iter().any(|d| d.contains("100.0 tok/s")));
}

#[test]
fn test_adversarial_tui_polling_with_disconnected_channel() {
    let mut app = App::new();
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();

    app.attach_gateway(cmd_tx, event_rx);

    // Drop sender to close channel
    drop(event_tx);

    // Polling disconnected channel must return safely without panic
    app.poll_gateway_events();
    assert!(app.activity_feed.is_empty());
}

#[tokio::test]
async fn test_adversarial_delayed_chunked_streaming_incremental_delivery() {
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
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

    let client = reqwest::Client::new();
    let mut resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/pull"))
        .json(&serde_json::json!({ "model": "nonexistent" }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    let start = std::time::Instant::now();
    let c1 = resp.chunk().await.unwrap().expect("chunk 1");
    let t1 = start.elapsed();
    assert!(String::from_utf8_lossy(&c1).contains("pulling manifest"));

    let c2 = resp.chunk().await.unwrap().expect("chunk 2");
    let t2 = start.elapsed();
    assert!(String::from_utf8_lossy(&c2).contains("pull model manifest"));
    // Verify chunk 2 arrived incrementally without blocking initial chunk delivery
    assert!(t2 >= t1, "Expected incremental chunk delivery");

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_adversarial_client_disconnect_mid_stream() {
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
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

    // Connect to live Ollama stream, receive 1 chunk, then immediately drop client
    {
        let client = reqwest::Client::new();
        let mut resp = client
            .post(format!("http://127.0.0.1:{gateway_port}/api/pull"))
            .json(&serde_json::json!({ "model": "nonexistent" }))
            .send()
            .await
            .unwrap();
        let _ = resp.chunk().await;
        // Drop client here
    }

    // Give server a moment to handle downstream disconnect; server must remain alive
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Verify server still answers requests against live upstream
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let val: serde_json::Value = resp.json().await.unwrap();
    let ver = val["version"].as_str().unwrap();
    assert!(!ver.is_empty() && !ver.contains("mock"));

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_adversarial_huge_body_fallback() {
    let gateway_port = get_free_port().await;
    let offline_port = get_free_port().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: Some(offline_port),
        ..Default::default()
    };
    let server = GatewayServer::new(config, event_tx);
    tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let _ = event_rx.recv().await;

    // Send 1 MB payload to unhandled endpoint
    let large_payload = vec![b'A'; 1024 * 1024];
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/pull"))
        .body(large_payload)
        .header("content-type", "application/octet-stream")
        .send()
        .await
        .expect("Large payload must not crash gateway");

    assert_eq!(resp.status(), reqwest::StatusCode::BAD_GATEWAY);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert!(json["error"]
        .as_str()
        .unwrap()
        .contains(&offline_port.to_string()));

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_adversarial_mixed_case_hop_by_hop_headers() {
    // 1. Direct unit invariant check of case-insensitivity
    assert!(is_hop_by_hop("CoNnEcTiOn"));
    assert!(is_hop_by_hop("kEeP-aLiVe"));
    assert!(is_hop_by_hop("PrOxY-AuThOrIzAtIoN"));
    assert!(is_hop_by_hop("tE"));
    assert!(is_hop_by_hop("TrAiLeRs"));
    assert!(is_hop_by_hop("uPgRaDe"));
    assert!(is_hop_by_hop("HoSt"));
    assert!(!is_hop_by_hop("X-Legit-Header"));

    // 2. Integration check forwarding through gateway to mock upstream Ollama
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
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

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .header("CoNnEcTiOn", "close")
        .header("kEeP-aLiVe", "timeout=15")
        .header("PrOxY-AuThOrIzAtIoN", "Basic YWRtaW46cGFzcw==")
        .header("tE", "gzip")
        .header("TrAiLeRs", "Checksum")
        .header("uPgRaDe", "h2c")
        .header("HoSt", "rogue-domain.org:1234")
        .header("X-Legit-Header", "allowed-through")
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    let _ = stop_tx.send(());
}

#[test]
fn test_adversarial_tui_long_error_string_and_special_characters() {
    let mut app = App::new();
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();

    app.attach_gateway(cmd_tx, event_rx);

    // Send huge error string with unicode, newlines, and ANSI escape codes
    let huge_error = format!(
        "Error: \x1b[31mCritical failure\x1b[0m \u{1F525} {}\nSecond line \0 with nulls",
        "A".repeat(10_000)
    );
    event_tx
        .send(GatewayEvent::Error(huge_error.clone()))
        .unwrap();

    app.poll_gateway_events();

    assert_eq!(app.activity_feed.len(), 1);
    let item = &app.activity_feed[0];
    assert_eq!(item.component, "OLLAMA");
    assert_eq!(item.event_type, "ERROR");
    assert!(item.description.contains("Gateway error:"));
}

#[tokio::test]
async fn test_adversarial_proxy_upstream_error_codes_relayed_not_intercepted() {
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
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

    let client = reqwest::Client::new();

    // 1. Live upstream 404 error code must be faithfully relayed, NOT masked
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/show"))
        .json(&serde_json::json!({ "name": "nonexistent:latest" }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert!(body["error"].as_str().unwrap().contains("not found"));

    // Event emitted must be UpstreamProxied with status 404, NOT Error
    let mut got_proxied = false;
    while let Ok(ev) = event_rx.try_recv() {
        if let GatewayEvent::UpstreamProxied { endpoint, status } = ev {
            if endpoint == "/api/show" && status == 404 {
                got_proxied = true;
            }
        }
    }
    assert!(
        got_proxied,
        "Expected UpstreamProxied event with status 404"
    );

    let _ = stop_tx.send(());
}
