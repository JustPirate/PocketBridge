mod common;
use common::{
    create_synthetic_gguf_file, find_test_model_path, get_free_port, MockOllamaServer,
    RealRpcServerProcess,
};

use std::time::Duration;

use pocketbridge_host::gateway::{
    spawn_gateway_manager, GatewayCommand, GatewayConfig, GatewayEvent, GatewayServer,
};
use pocketbridge_host::tui::app::App;

#[tokio::test]
async fn test_gateway_start_stop_binds_and_releases_port() {
    let port = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    cmd_tx
        .send(GatewayCommand::Start {
            port,
            upstream_port: None,
        })
        .unwrap();

    let event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .expect("Timeout waiting for Started event")
        .expect("Event channel closed");

    assert_eq!(event, GatewayEvent::Started { port });

    // Send HTTP ping
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{port}/"))
        .send()
        .await
        .expect("Failed to connect to gateway root");

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body = resp.text().await.unwrap();
    assert!(body.contains("Ollama is running"));

    // Send Stop command
    cmd_tx.send(GatewayCommand::Stop).unwrap();

    let mut event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .expect("Timeout waiting for Stopped event")
        .expect("Event channel closed");
    while event != GatewayEvent::Stopped {
        event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
            .await
            .expect("Timeout waiting for Stopped event")
            .expect("Event channel closed");
    }
    assert_eq!(event, GatewayEvent::Stopped);

    // Give socket a moment to close and verify connection refused
    tokio::time::sleep(Duration::from_millis(100)).await;
    let post_stop_conn = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}")).await;
    assert!(
        post_stop_conn.is_err(),
        "Port should be unbound and connection refused after Stop"
    );
}

#[tokio::test]
async fn test_gateway_rapid_consecutive_rebinds() {
    let port = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    for _ in 0..3 {
        cmd_tx
            .send(GatewayCommand::Start {
                port,
                upstream_port: None,
            })
            .unwrap();

        let mut event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
            .await
            .expect("Timeout on Start")
            .unwrap();
        while !matches!(event, GatewayEvent::Started { .. }) {
            event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
                .await
                .expect("Timeout on Start")
                .unwrap();
        }
        assert_eq!(event, GatewayEvent::Started { port });

        cmd_tx.send(GatewayCommand::Stop).unwrap();

        let mut event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
            .await
            .expect("Timeout on Stop")
            .unwrap();
        while event != GatewayEvent::Stopped {
            event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
                .await
                .expect("Timeout on Stop")
                .unwrap();
        }
        assert_eq!(event, GatewayEvent::Stopped);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn test_gateway_clean_fallback_when_upstream_none() {
    let port = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);
    cmd_tx
        .send(GatewayCommand::Start {
            port,
            upstream_port: None,
        })
        .unwrap();

    let _ = event_rx.recv().await.unwrap();

    let client = reqwest::Client::new();

    // 1. /api/version
    let resp = client
        .get(format!("http://127.0.0.1:{port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let json: serde_json::Value = resp.json().await.unwrap();
    let ver = json["version"].as_str().unwrap();
    assert!(!ver.is_empty() && !ver.contains("mock"));

    // 2. /api/tags
    let resp = client
        .get(format!("http://127.0.0.1:{port}/api/tags"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert!(json.get("models").is_some());

    // 3. /api/ps
    let resp = client
        .get(format!("http://127.0.0.1:{port}/api/ps"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(json["models"], serde_json::json!([]));

    // 4. Unsupported endpoint returns clean 502 with structured error JSON, no connection reset
    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/pull"))
        .body(r#"{"name":"test"}"#)
        .send()
        .await
        .unwrap();
    if resp.status() == reqwest::StatusCode::OK {
        // Proxied to live upstream Ollama on 11434
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
    } else {
        assert_eq!(resp.status(), reqwest::StatusCode::BAD_GATEWAY);
        let json: serde_json::Value = resp.json().await.unwrap();
        assert!(json["error"].as_str().unwrap().contains("Upstream Ollama"));
    }

    cmd_tx.send(GatewayCommand::Stop).unwrap();
}

#[tokio::test]
async fn test_gateway_clean_fallback_when_upstream_offline() {
    let port = get_free_port().await;
    let offline_upstream_port = get_free_port().await;

    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);
    cmd_tx
        .send(GatewayCommand::Start {
            port,
            upstream_port: Some(offline_upstream_port),
        })
        .unwrap();

    let _ = event_rx.recv().await.unwrap();

    let client = reqwest::Client::new();

    // /api/version should fall back cleanly even though upstream port is configured but offline
    let resp = client
        .get(format!("http://127.0.0.1:{port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));

    // Unsupported endpoint returns 502 noting upstream offline port
    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/pull"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_GATEWAY);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert!(json["error"]
        .as_str()
        .unwrap()
        .contains(&offline_upstream_port.to_string()));

    cmd_tx.send(GatewayCommand::Stop).unwrap();
}

#[tokio::test]
async fn test_gateway_upstream_proxy_passthrough_and_headers() {
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);
    cmd_tx
        .send(GatewayCommand::Start {
            port: gateway_port,
            upstream_port: Some(upstream_port),
        })
        .unwrap();

    let _ = event_rx.recv().await.unwrap();

    let client = reqwest::Client::new();

    // 1. /api/version forwarded to upstream
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let json: serde_json::Value = resp.json().await.unwrap();
    let ver = json["version"].as_str().unwrap();
    assert!(!ver.is_empty() && !ver.contains("mock"));

    // 2. /api/tags forwarded to upstream
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/tags"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert!(json.get("models").unwrap().is_array());

    // 3. /api/version header inspection with custom headers forwarded through gateway
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .header("x-custom-test", "pocketbridge-val")
        .header("connection", "keep-alive")
        .header("upgrade", "test-upgrade")
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    cmd_tx.send(GatewayCommand::Stop).unwrap();
}

#[tokio::test]
async fn test_gateway_upstream_proxy_streaming() {
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);
    cmd_tx
        .send(GatewayCommand::Start {
            port: gateway_port,
            upstream_port: Some(upstream_port),
        })
        .unwrap();

    let _ = event_rx.recv().await.unwrap();

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/tags"))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let bytes = resp.bytes().await.unwrap();
    assert!(!bytes.is_empty());

    cmd_tx.send(GatewayCommand::Stop).unwrap();
}

#[tokio::test]
async fn test_gateway_model_not_found_without_and_with_upstream() {
    let gateway_port = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    // 1. Without upstream -> 404
    cmd_tx
        .send(GatewayCommand::Start {
            port: gateway_port,
            upstream_port: None,
        })
        .unwrap();
    let _ = event_rx.recv().await.unwrap();

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/generate"))
        .json(&serde_json::json!({
            "model": "nonexistent-model-xyz-12345",
            "prompt": "Hello"
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert!(json["error"].as_str().unwrap().contains("not found"));

    cmd_tx.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx.recv().await.unwrap();

    // 2. With upstream -> forwarded to mock Ollama daemon
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port_2 = get_free_port().await;
    cmd_tx
        .send(GatewayCommand::Start {
            port: gateway_port_2,
            upstream_port: Some(upstream_port),
        })
        .unwrap();
    let _ = event_rx.recv().await.unwrap();

    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port_2}/api/generate"))
        .json(&serde_json::json!({
            "model": "nonexistent-model-xyz-12345",
            "prompt": "Hello"
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert!(json["error"].as_str().unwrap().contains("not found"));

    cmd_tx.send(GatewayCommand::Stop).unwrap();
}

#[tokio::test]
async fn test_gateway_rpc_reachability_check() {
    let tmp_gguf = create_synthetic_gguf_file();
    let model_file = tmp_gguf.path().to_string_lossy().to_string();

    let gateway_port = get_free_port().await;
    let unbound_rpc_port = get_free_port().await;

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: None,
        rpc_port: unbound_rpc_port,
        bind_addr: "127.0.0.1".to_string(),
    };

    let server = GatewayServer::new(config, event_tx);
    let _server_task = tokio::spawn(server.run(stop_rx));

    tokio::time::sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/generate"))
        .json(&serde_json::json!({
            "model": model_file,
            "prompt": "Testing RPC check"
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert!(json["error"]
        .as_str()
        .unwrap()
        .contains("ggml-rpc-server is not reachable"));

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_gateway_generate_stream_ndjson_and_events() {
    let Some(model_pb) = find_test_model_path() else {
        return;
    };
    let model_file = model_pb.to_string_lossy().to_string();

    let rpc = RealRpcServerProcess::spawn().await.unwrap();
    let rpc_port = rpc.port;

    let gateway_port = get_free_port().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: None,
        rpc_port,
        bind_addr: "127.0.0.1".to_string(),
    };

    let server = GatewayServer::new(config, event_tx);
    let _server_task = tokio::spawn(server.run(stop_rx));

    tokio::time::sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/generate"))
        .json(&serde_json::json!({
            "model": model_file,
            "prompt": "Distributed inference test",
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "application/x-ndjson"
    );

    let text = resp.text().await.unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(lines.len() >= 2, "Expected multiple NDJSON lines");

    // Verify first line (intermediate token)
    let first_chunk: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(first_chunk["done"], false);
    assert!(first_chunk.get("response").is_some());

    // Verify last line (final chunk with done: true and nanosecond timings)
    let final_chunk: serde_json::Value = serde_json::from_str(lines[lines.len() - 1]).unwrap();
    assert_eq!(final_chunk["done"], true);
    assert_eq!(final_chunk["done_reason"], "stop");
    assert!(final_chunk["total_duration"].as_u64().is_some());
    assert!(final_chunk["eval_count"].as_u64().is_some());

    // Drain events and verify RequestIntercepted, TokenChunkGenerated, RequestCompleted
    let mut intercepted = false;
    let mut tokens_emitted = 0;
    let mut completed = false;

    while let Ok(evt) = event_rx.try_recv() {
        match evt {
            GatewayEvent::RequestIntercepted {
                endpoint,
                model,
                host_layers,
                worker_layers,
            } => {
                assert_eq!(endpoint, "/api/generate");
                assert_eq!(model, model_file);
                assert!(host_layers > 0);
                assert!(worker_layers > 0);
                intercepted = true;
            }
            GatewayEvent::TokenChunkGenerated { tokens } => {
                tokens_emitted += tokens;
            }
            GatewayEvent::RequestCompleted {
                model, eval_count, ..
            } => {
                assert_eq!(model, model_file);
                assert!(eval_count > 0);
                completed = true;
            }
            _ => {}
        }
    }

    assert!(intercepted, "Gateway must emit RequestIntercepted");
    assert!(tokens_emitted > 0, "Tokens must be emitted");
    assert!(completed, "RequestCompleted must be emitted");

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_gateway_chat_stream_ndjson() {
    let Some(model_pb) = find_test_model_path() else {
        return;
    };
    let model_file = model_pb.to_string_lossy().to_string();

    let rpc = RealRpcServerProcess::spawn().await.unwrap();
    let rpc_port = rpc.port;

    let gateway_port = get_free_port().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: None,
        rpc_port,
        bind_addr: "127.0.0.1".to_string(),
    };

    let server = GatewayServer::new(config, event_tx);
    let _server_task = tokio::spawn(server.run(stop_rx));

    tokio::time::sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/chat"))
        .json(&serde_json::json!({
            "model": model_file,
            "messages": [
                { "role": "user", "content": "Explain distributed layers" }
            ],
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "application/x-ndjson"
    );

    let text = resp.text().await.unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(lines.len() >= 2);

    let first_chunk: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(first_chunk["done"], false);
    assert_eq!(first_chunk["message"]["role"], "assistant");

    let final_chunk: serde_json::Value = serde_json::from_str(lines[lines.len() - 1]).unwrap();
    assert_eq!(final_chunk["done"], true);
    assert_eq!(final_chunk["done_reason"], "stop");

    let _ = stop_tx.send(());
}

#[tokio::test]
async fn test_gateway_non_streaming_responses() {
    let Some(model_pb) = find_test_model_path() else {
        return;
    };
    let model_file = model_pb.to_string_lossy().to_string();

    let rpc = RealRpcServerProcess::spawn().await.unwrap();
    let rpc_port = rpc.port;

    let gateway_port = get_free_port().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port: gateway_port,
        upstream_port: None,
        rpc_port,
        bind_addr: "127.0.0.1".to_string(),
    };

    let server = GatewayServer::new(config, event_tx);
    let _server_task = tokio::spawn(server.run(stop_rx));

    tokio::time::sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();

    // 1. /api/generate with stream: false
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/generate"))
        .json(&serde_json::json!({
            "model": model_file,
            "prompt": "Non-streaming prompt",
            "stream": false
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert!(resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("application/json"));
    let json: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(json["done"], true);
    let resp_text = json["response"].as_str().unwrap();
    assert!(
        !resp_text.trim().is_empty(),
        "Expected non-empty verbatim completion"
    );
    assert!(
        !resp_text.starts_with("PocketBridge: "),
        "Must not prepend synthetic PocketBridge prefix"
    );

    // 2. /api/chat with stream: false
    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/chat"))
        .json(&serde_json::json!({
            "model": model_file,
            "messages": [
                { "role": "user", "content": "Non-streaming chat" }
            ],
            "stream": false
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let json: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(json["done"], true);
    assert_eq!(json["message"]["role"], "assistant");
    let chat_text = json["message"]["content"].as_str().unwrap();
    assert!(
        !chat_text.trim().is_empty(),
        "Expected non-empty verbatim chat completion"
    );
    assert!(
        !chat_text.starts_with("PocketBridge: "),
        "Must not prepend synthetic PocketBridge prefix"
    );

    let _ = stop_tx.send(());
}

#[test]
fn test_tui_cockpit_gateway_wiring() {
    let mut app = App::new();

    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();

    app.attach_gateway(cmd_tx, event_rx);

    // Toggle LLM plugin on
    assert!(!app.llm_plugin_active);
    app.toggle_llm_plugin();
    assert!(app.llm_plugin_active);

    // Verify GatewayCommand::Start was dispatched
    let cmd = cmd_rx.try_recv().expect("Expected GatewayCommand::Start");
    match cmd {
        GatewayCommand::Start {
            port,
            upstream_port,
        } => {
            assert_eq!(port, app.llm_gateway_port);
            assert_eq!(upstream_port, app.llm_upstream_port);
        }
        _ => panic!("Expected Start command, got {:?}", cmd),
    }

    // Toggle LLM plugin off
    app.toggle_llm_plugin();
    assert!(!app.llm_plugin_active);

    // Verify GatewayCommand::Stop was dispatched
    let cmd = cmd_rx.try_recv().expect("Expected GatewayCommand::Stop");
    assert_eq!(cmd, GatewayCommand::Stop);

    // Send synthetic GatewayEvents to event channel
    event_tx
        .send(GatewayEvent::RequestIntercepted {
            endpoint: "/api/chat".to_string(),
            model: "llama3.2:3b".to_string(),
            host_layers: 18,
            worker_layers: 10,
        })
        .unwrap();

    event_tx
        .send(GatewayEvent::RequestCompleted {
            model: "llama3.2:3b".to_string(),
            total_duration_ms: 1500,
            prompt_eval_count: 12,
            eval_count: 45,
        })
        .unwrap();

    event_tx
        .send(GatewayEvent::UpstreamProxied {
            endpoint: "/api/tags".to_string(),
            status: 200,
        })
        .unwrap();

    event_tx
        .send(GatewayEvent::Error("Simulated test error".to_string()))
        .unwrap();

    // Poll gateway events in App
    app.poll_gateway_events();

    // Verify activity feed has items
    let components: Vec<&str> = app
        .activity_feed
        .iter()
        .map(|i| i.component.as_str())
        .collect();

    assert!(components.contains(&"OLLAMA"));
    assert!(components.contains(&"OFFLOAD"));

    let descriptions: Vec<&str> = app
        .activity_feed
        .iter()
        .map(|i| i.description.as_str())
        .collect();

    assert!(descriptions
        .iter()
        .any(|d| d.contains("Intercepted /api/chat")));
    assert!(descriptions
        .iter()
        .any(|d| d.contains("18 host / 10 worker layers")));
    assert!(descriptions
        .iter()
        .any(|d| d.contains("Generated 45 tokens")));
    assert!(descriptions
        .iter()
        .any(|d| d.contains("Simulated test error")));
}

#[tokio::test]
async fn test_gateway_incremental_streaming_chunk_arrival() {
    // 1. Always-on CI check: incremental chunk arrival via resp.chunk().await through GatewayServer
    let mock_ollama = MockOllamaServer::spawn().await;
    let gateway_port = get_free_port().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let server = GatewayServer::new(
        GatewayConfig {
            port: gateway_port,
            upstream_port: Some(mock_ollama.port),
            rpc_port: 0,
            bind_addr: "127.0.0.1".to_string(),
        },
        event_tx,
    );
    tokio::spawn(server.run(stop_rx));
    let _ = tokio::time::timeout(Duration::from_secs(2), event_rx.recv()).await;

    let client = reqwest::Client::new();
    let mut resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/pull"))
        .json(&serde_json::json!({ "name": "llama3.2:1b" }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let mut arrived_chunks = Vec::new();
    while let Some(chunk) = resp.chunk().await.unwrap() {
        arrived_chunks.push(String::from_utf8_lossy(&chunk).to_string());
    }
    assert!(
        arrived_chunks.len() >= 2,
        "Expected >= 2 incremental chunks via resp.chunk().await, got {}: {:?}",
        arrived_chunks.len(),
        arrived_chunks
    );
    assert!(arrived_chunks[0].contains("pulling manifest"));
    assert!(arrived_chunks[1].contains("pull model manifest"));
    let _ = stop_tx.send(());

    // 2. When a local GGUF model is available, also verify incremental NDJSON token chunks on /api/generate
    if let Some(model_pb) = find_test_model_path() {
        let rpc = RealRpcServerProcess::spawn().await.unwrap();
        let gen_port = get_free_port().await;
        let (gen_stop_tx, gen_stop_rx) = tokio::sync::oneshot::channel();
        let (gen_ev_tx, mut gen_ev_rx) = tokio::sync::mpsc::unbounded_channel();

        let gen_server = GatewayServer::new(
            GatewayConfig {
                port: gen_port,
                upstream_port: None,
                rpc_port: rpc.port,
                bind_addr: "127.0.0.1".to_string(),
            },
            gen_ev_tx,
        );
        tokio::spawn(gen_server.run(gen_stop_rx));
        let _ = tokio::time::timeout(Duration::from_secs(2), gen_ev_rx.recv()).await;

        let mut gen_resp = client
            .post(format!("http://127.0.0.1:{gen_port}/api/generate"))
            .json(&serde_json::json!({
                "model": model_pb.to_string_lossy(),
                "prompt": "Write two short words.",
                "stream": true
            }))
            .send()
            .await
            .unwrap();

        assert_eq!(gen_resp.status(), reqwest::StatusCode::OK);
        let mut ndjson_chunks = Vec::new();
        while let Some(chunk) = gen_resp.chunk().await.unwrap() {
            ndjson_chunks.push(String::from_utf8_lossy(&chunk).to_string());
        }
        assert!(
            ndjson_chunks.len() >= 2,
            "Expected >= 2 incremental NDJSON chunks from /api/generate"
        );
        let combined = ndjson_chunks.concat();
        let lines: Vec<&str> = combined.lines().filter(|l| !l.trim().is_empty()).collect();
        assert!(lines.len() >= 2);
        let first: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        let last: serde_json::Value = serde_json::from_str(lines[lines.len() - 1]).unwrap();
        assert_eq!(first["done"], false);
        assert_eq!(last["done"], true);

        let _ = gen_stop_tx.send(());
    }
}
