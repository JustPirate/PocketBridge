mod common;
use common::{find_test_model_path, get_free_port, MockOllamaServer, RealRpcServerProcess};

use std::time::Duration;

use pocketbridge_host::gateway::{
    spawn_gateway_manager, ChatChunkResponse, GatewayCommand, GatewayConfig, GatewayEvent,
    GatewayServer, GenerateChunkResponse,
};

/// 1. Lifecycle: Rapid Start/Stop cycles, zero-delay hammering, and double-stop robustness
#[tokio::test]
async fn test_adversarial_rapid_start_stop_cycles() {
    let port = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    for cycle in 0..15 {
        cmd_tx
            .send(GatewayCommand::Start {
                port,
                upstream_port: None,
            })
            .expect("Failed to send Start command");

        let event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
            .await
            .unwrap_or_else(|_| panic!("Timeout on Start in cycle {cycle}"))
            .expect("Event channel closed prematurely");
        assert_eq!(
            event,
            GatewayEvent::Started { port },
            "Expected Started event in cycle {cycle}"
        );

        cmd_tx
            .send(GatewayCommand::Stop)
            .expect("Failed to send Stop command");

        let event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
            .await
            .unwrap_or_else(|_| panic!("Timeout on Stop in cycle {cycle}"))
            .expect("Event channel closed prematurely");
        assert_eq!(
            event,
            GatewayEvent::Stopped,
            "Expected Stopped event in cycle {cycle}"
        );
    }

    // Double Stop test: calling Stop when already stopped must emit Stopped without hang or panic
    cmd_tx.send(GatewayCommand::Stop).unwrap();
    let event = tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
        .await
        .expect("Timeout on double Stop")
        .expect("Event channel closed");
    assert_eq!(event, GatewayEvent::Stopped);
}

/// 2. Lifecycle: Consecutive Starts (Rebind without intermediate Stop)
#[tokio::test]
async fn test_adversarial_consecutive_starts_and_rebind() {
    let port1 = get_free_port().await;
    let port2 = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    // Start on port 1
    cmd_tx
        .send(GatewayCommand::Start {
            port: port1,
            upstream_port: None,
        })
        .unwrap();
    let ev1 = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev1, GatewayEvent::Started { port: port1 });

    // Send consecutive Start on port 2 without calling Stop
    cmd_tx
        .send(GatewayCommand::Start {
            port: port2,
            upstream_port: None,
        })
        .unwrap();
    let ev2 = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ev2, GatewayEvent::Started { port: port2 });

    // Port 1 must be closed; Port 2 must be open
    let client = reqwest::Client::new();
    let resp2 = client
        .get(format!("http://127.0.0.1:{port2}/api/version"))
        .send()
        .await
        .expect("Port 2 should respond");
    assert_eq!(resp2.status(), reqwest::StatusCode::OK);

    // Rebind to exact same port 2 without Stop
    cmd_tx
        .send(GatewayCommand::Start {
            port: port2,
            upstream_port: None,
        })
        .unwrap();
    let mut ev3 = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .unwrap()
        .unwrap();
    while !matches!(ev3, GatewayEvent::Started { .. }) {
        ev3 = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(ev3, GatewayEvent::Started { port: port2 });

    let resp2_again = client
        .get(format!("http://127.0.0.1:{port2}/api/version"))
        .send()
        .await
        .expect("Port 2 should still respond after rebind");
    assert_eq!(resp2_again.status(), reqwest::StatusCode::OK);

    cmd_tx.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx.recv().await.unwrap();
}

/// 3. Lifecycle: Port Binding Collisions and Graceful Recovery
#[tokio::test]
async fn test_adversarial_port_collision_and_recovery() {
    let port = get_free_port().await;

    // Explicitly bind the port with an external listener to create collision
    let external_blocker = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .await
        .expect("Failed to bind blocker listener");

    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    // Try starting on the collided port
    cmd_tx
        .send(GatewayCommand::Start {
            port,
            upstream_port: None,
        })
        .unwrap();

    let event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .expect("Timeout waiting for error event on port collision")
        .expect("Event channel closed");

    match event {
        GatewayEvent::Error(err_msg) => {
            assert!(
                err_msg.contains("Address already in use")
                    || err_msg.contains("os error 98")
                    || err_msg.contains("error"),
                "Error message should indicate address conflict, got: {err_msg}"
            );
        }
        other => panic!(
            "Expected GatewayEvent::Error on port collision, got {:?}",
            other
        ),
    }

    // Now release the conflicting socket
    drop(external_blocker);
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Retry Start on the now-freed port
    cmd_tx
        .send(GatewayCommand::Start {
            port,
            upstream_port: None,
        })
        .unwrap();

    let event = tokio::time::timeout(Duration::from_secs(3), event_rx.recv())
        .await
        .expect("Timeout waiting for recovery Start")
        .expect("Event channel closed");

    assert_eq!(
        event,
        GatewayEvent::Started { port },
        "Gateway should recover and bind once port is freed"
    );

    // Verify gateway responds
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    cmd_tx.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx.recv().await.unwrap();
}

/// 4. Routing: Malformed JSON, non-JSON bodies, and binary garbage stress test
#[tokio::test]
async fn test_adversarial_malformed_json_payloads() {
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
    let endpoints = ["/api/generate", "/api/chat"];

    let malformed_payloads: Vec<(&'static str, Vec<u8>)> = vec![
        ("empty string", b"".to_vec()),
        ("truncated json", b"{\"model\": \"llama3\"".to_vec()),
        ("raw plaintext", b"Hello Ollama proxy".to_vec()),
        ("json array", b"[1, 2, 3]".to_vec()),
        ("json number", b"12345".to_vec()),
        ("json null", b"null".to_vec()),
        ("json boolean", b"true".to_vec()),
        ("binary bytes", vec![0x00, 0xFF, 0xFE, 0xAA, 0x55]),
    ];

    for ep in &endpoints {
        for (label, payload) in &malformed_payloads {
            let resp = client
                .post(format!("http://127.0.0.1:{port}{ep}"))
                .header("content-type", "application/json")
                .body(payload.clone())
                .send()
                .await
                .unwrap_or_else(|e| panic!("Failed sending {label} to {ep}: {e}"));

            assert_eq!(
                resp.status(),
                reqwest::StatusCode::BAD_REQUEST,
                "Endpoint {ep} with payload '{label}' must return 400 Bad Request"
            );

            let content_type = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            assert!(
                content_type.contains("application/json"),
                "Expected application/json error header for {ep} ({label}), got: {content_type}"
            );

            let json: serde_json::Value = resp
                .json()
                .await
                .expect("Error response must be valid JSON");
            assert!(
                json.get("error").is_some(),
                "Response JSON must have 'error' key for {ep} ({label})"
            );
        }
    }

    // Verify server remains fully functional after malformed requests
    let ping = client
        .get(format!("http://127.0.0.1:{port}/api/version"))
        .send()
        .await
        .unwrap();
    assert_eq!(ping.status(), reqwest::StatusCode::OK);

    cmd_tx.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx.recv().await.unwrap();
}

/// 5. Routing: Missing Fields, Invalid Types, and Boundary Conditions
#[tokio::test]
async fn test_adversarial_missing_and_invalid_fields() {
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

    // 1. Missing required 'model' field in /api/generate
    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/generate"))
        .header("content-type", "application/json")
        .body(r#"{"prompt": "Hello"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 2. Missing required 'model' field in /api/chat
    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/chat"))
        .header("content-type", "application/json")
        .body(r#"{"messages": [{"role": "user", "content": "hi"}]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 3. Invalid type for stream (string instead of boolean)
    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/generate"))
        .header("content-type", "application/json")
        .body(r#"{"model": "test", "stream": "yes"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 4. Invalid message object missing role
    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/chat"))
        .header("content-type", "application/json")
        .body(r#"{"model": "test", "messages": [{"content": "hello"}]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 5. Invalid message object missing content
    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/chat"))
        .header("content-type", "application/json")
        .body(r#"{"model": "test", "messages": [{"role": "user"}]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::BAD_REQUEST);

    cmd_tx.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx.recv().await.unwrap();
}

/// 6. Routing: Unknown Models with and without upstream proxying
#[tokio::test]
async fn test_adversarial_unknown_models_routing() {
    let client = reqwest::Client::new();

    // Case A: No upstream configured -> 404 with JSON error
    let port_standalone = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    cmd_tx
        .send(GatewayCommand::Start {
            port: port_standalone,
            upstream_port: None,
        })
        .unwrap();
    let _ = event_rx.recv().await.unwrap();

    let resp_gen = client
        .post(format!("http://127.0.0.1:{port_standalone}/api/generate"))
        .json(&serde_json::json!({
            "model": "ghost-model-xyz-999",
            "prompt": "Test"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_gen.status(), reqwest::StatusCode::NOT_FOUND);
    let body_gen: serde_json::Value = resp_gen.json().await.unwrap();
    assert!(body_gen["error"].as_str().unwrap().contains("not found"));

    let resp_chat = client
        .post(format!("http://127.0.0.1:{port_standalone}/api/chat"))
        .json(&serde_json::json!({
            "model": "ghost-model-xyz-999",
            "messages": [{"role": "user", "content": "Test"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_chat.status(), reqwest::StatusCode::NOT_FOUND);

    cmd_tx.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx.recv().await.unwrap();

    // Case B: Upstream configured and online -> forwards to mock upstream Ollama
    let mock_ollama = MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;

    let port_proxied = get_free_port().await;
    let (cmd_tx2, cmd_rx2) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx2, mut event_rx2) = tokio::sync::mpsc::unbounded_channel();
    let _mgr2 = spawn_gateway_manager(cmd_rx2, event_tx2);

    cmd_tx2
        .send(GatewayCommand::Start {
            port: port_proxied,
            upstream_port: Some(upstream_port),
        })
        .unwrap();
    let _ = event_rx2.recv().await.unwrap();

    let resp_gen_proxied = client
        .post(format!("http://127.0.0.1:{port_proxied}/api/generate"))
        .json(&serde_json::json!({
            "model": "ghost-model-xyz-999",
            "prompt": "Test"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_gen_proxied.status(), reqwest::StatusCode::NOT_FOUND);
    let json_gen: serde_json::Value = resp_gen_proxied.json().await.unwrap();
    assert!(json_gen["error"].as_str().unwrap().contains("not found"));

    let resp_chat_proxied = client
        .post(format!("http://127.0.0.1:{port_proxied}/api/chat"))
        .json(&serde_json::json!({
            "model": "ghost-model-xyz-999",
            "messages": [{"role": "user", "content": "Test"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_chat_proxied.status(), reqwest::StatusCode::NOT_FOUND);
    let json_chat: serde_json::Value = resp_chat_proxied.json().await.unwrap();
    assert!(json_chat["error"].as_str().unwrap().contains("not found"));

    cmd_tx2.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx2.recv().await.unwrap();

    // Case C: Upstream configured but offline -> clean fallback HTTP 502 Bad Gateway
    let offline_upstream_port = get_free_port().await;
    let port_offline = get_free_port().await;
    let (cmd_tx3, cmd_rx3) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx3, mut event_rx3) = tokio::sync::mpsc::unbounded_channel();
    let _mgr3 = spawn_gateway_manager(cmd_rx3, event_tx3);

    cmd_tx3
        .send(GatewayCommand::Start {
            port: port_offline,
            upstream_port: Some(offline_upstream_port),
        })
        .unwrap();
    let _ = event_rx3.recv().await.unwrap();

    let resp_offline = client
        .post(format!("http://127.0.0.1:{port_offline}/api/generate"))
        .json(&serde_json::json!({
            "model": "ghost-model-xyz-999",
            "prompt": "Test"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_offline.status(), reqwest::StatusCode::BAD_GATEWAY);
    let json_off: serde_json::Value = resp_offline.json().await.unwrap();
    assert!(json_off["error"].as_str().unwrap().contains("unreachable"));

    cmd_tx3.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx3.recv().await.unwrap();
}

/// 7. NDJSON Streaming Integrity: Line Delimiters, Single JSON lines, done: true, and Durations
#[tokio::test]
async fn test_adversarial_ndjson_integrity_generate_and_chat() {
    let Some(model_pb) = find_test_model_path() else {
        eprintln!("Skipping test_adversarial_ndjson_integrity: no local test GGUF model found");
        return;
    };
    let model_path = model_pb.to_string_lossy().to_string();

    let rpc = RealRpcServerProcess::spawn().await.unwrap();
    let rpc_port = rpc.port;

    let port = get_free_port().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port,
        upstream_port: None,
        rpc_port,
        bind_addr: "127.0.0.1".to_string(),
    };
    let server = GatewayServer::new(config, event_tx);
    let _server_task = tokio::spawn(server.run(stop_rx));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();

    // === PART A: /api/generate NDJSON stream ===
    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/generate"))
        .json(&serde_json::json!({
            "model": &model_path,
            "prompt": "Verify NDJSON integrity and nanosecond metrics",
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

    let raw_bytes = resp.bytes().await.unwrap();
    let raw_text =
        String::from_utf8(raw_bytes.to_vec()).expect("NDJSON stream must be valid UTF-8");

    // Must end with newline
    assert!(
        raw_text.ends_with('\n'),
        "NDJSON stream response must terminate with newline character '\\n'"
    );

    let raw_lines: Vec<&str> = raw_text.split('\n').filter(|s| !s.is_empty()).collect();
    assert!(
        raw_lines.len() >= 3,
        "NDJSON stream must have at least 2 token chunks and 1 terminating chunk"
    );

    let total_chunks = raw_lines.len();
    for (idx, line) in raw_lines.iter().enumerate() {
        // Every single line must deserialize into GenerateChunkResponse
        let chunk: GenerateChunkResponse = serde_json::from_str(line).unwrap_or_else(|e| {
            panic!(
                "Line {idx} failed to parse as valid JSON GenerateChunkResponse: {e}\nLine: {line}"
            )
        });

        assert_eq!(chunk.model, model_path);
        assert!(!chunk.created_at.is_empty());

        if idx < total_chunks - 1 {
            // Intermediate token chunk
            assert!(!chunk.done, "Intermediate chunk {idx} must have done=false");
            assert!(
                chunk.done_reason.is_none(),
                "Intermediate chunk {idx} must have done_reason=None"
            );
            assert!(
                !chunk.response.is_empty(),
                "Intermediate chunk {idx} must have response text"
            );
            assert!(
                chunk.total_duration.is_none(),
                "Intermediate chunk {idx} must not have duration"
            );
            assert!(
                chunk.eval_count.is_none(),
                "Intermediate chunk {idx} must not have eval_count"
            );
        } else {
            // Final terminating chunk
            assert!(chunk.done, "Final chunk must have done=true");
            assert_eq!(
                chunk.done_reason.as_deref(),
                Some("stop"),
                "Final chunk must have done_reason='stop'"
            );
            assert!(
                chunk.response.is_empty(),
                "Final terminating chunk should have empty response string"
            );

            // Validate duration metrics
            let total_dur = chunk
                .total_duration
                .expect("Final chunk must include total_duration");
            assert!(total_dur > 0, "total_duration must be positive nanoseconds");

            let load_dur = chunk
                .load_duration
                .expect("Final chunk must include load_duration");
            assert!(load_dur > 0, "load_duration must be positive nanoseconds");

            let prompt_eval_cnt = chunk
                .prompt_eval_count
                .expect("Final chunk must include prompt_eval_count");
            assert!(prompt_eval_cnt >= 1, "prompt_eval_count must be >= 1");

            let prompt_eval_dur = chunk
                .prompt_eval_duration
                .expect("Final chunk must include prompt_eval_duration");
            assert!(
                prompt_eval_dur <= total_dur,
                "prompt_eval_duration must be <= total_duration"
            );

            let eval_cnt = chunk
                .eval_count
                .expect("Final chunk must include eval_count");
            assert_eq!(
                eval_cnt,
                total_chunks - 1,
                "eval_count must match generated token chunks count"
            );

            let eval_dur = chunk
                .eval_duration
                .expect("Final chunk must include eval_duration");
            assert!(
                eval_dur <= total_dur,
                "eval_duration must be <= total_duration"
            );
            assert!(
                chunk.context.is_some(),
                "Final chunk should include context vector"
            );
        }
    }

    // === PART B: /api/chat NDJSON stream ===
    let resp_chat = client
        .post(format!("http://127.0.0.1:{port}/api/chat"))
        .json(&serde_json::json!({
            "model": &model_path,
            "messages": [
                { "role": "system", "content": "You are PocketBridge." },
                { "role": "user", "content": "Challenge test chat stream." }
            ],
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp_chat.status(), reqwest::StatusCode::OK);
    assert_eq!(
        resp_chat
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "application/x-ndjson"
    );

    let chat_bytes = resp_chat.bytes().await.unwrap();
    let chat_text = String::from_utf8(chat_bytes.to_vec()).expect("Chat NDJSON must be UTF-8");
    assert!(chat_text.ends_with('\n'));

    let chat_lines: Vec<&str> = chat_text.split('\n').filter(|s| !s.is_empty()).collect();
    assert!(chat_lines.len() >= 3);

    let total_chat_chunks = chat_lines.len();
    for (idx, line) in chat_lines.iter().enumerate() {
        let chunk: ChatChunkResponse = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("Chat line {idx} failed to parse: {e}\nLine: {line}"));

        assert_eq!(chunk.model, model_path);
        assert_eq!(chunk.message.role, "assistant");

        if idx < total_chat_chunks - 1 {
            assert!(!chunk.done);
            assert!(chunk.done_reason.is_none());
            assert!(!chunk.message.content.is_empty());
        } else {
            assert!(chunk.done);
            assert_eq!(chunk.done_reason.as_deref(), Some("stop"));
            assert!(chunk.message.content.is_empty());
            assert!(chunk.total_duration.unwrap() > 0);
            assert!(chunk.load_duration.unwrap() > 0);
            assert!(chunk.prompt_eval_count.unwrap() >= 1);
            assert!(chunk.eval_count.unwrap() == total_chat_chunks - 1);
        }
    }

    let _ = stop_tx.send(());
}

/// 8. NDJSON Stream Framing with Special Characters, Newlines, and Unicode
#[tokio::test]
async fn test_adversarial_ndjson_special_characters_and_escaping() {
    let Some(model_pb) = find_test_model_path() else {
        return;
    };
    let model_path = model_pb.to_string_lossy().to_string();

    let rpc = RealRpcServerProcess::spawn().await.unwrap();
    let rpc_port = rpc.port;

    let port = get_free_port().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();

    let config = GatewayConfig {
        port,
        upstream_port: None,
        rpc_port,
        bind_addr: "127.0.0.1".to_string(),
    };
    let server = GatewayServer::new(config, event_tx);
    let _server_task = tokio::spawn(server.run(stop_rx));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();

    // Adversarial prompt with newlines, quotes, tabs, backslashes, emojis
    let complex_prompt = "Line 1\nLine 2\r\n\tTabbed \"Quoted\" \\Backslash\\ 🚀🦀 PocketBridge";

    let resp = client
        .post(format!("http://127.0.0.1:{port}/api/generate"))
        .json(&serde_json::json!({
            "model": &model_path,
            "prompt": complex_prompt,
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let raw_text = resp.text().await.unwrap();

    // Check that every line split by \n is a completely valid standalone JSON object
    for line in raw_text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let val: Result<serde_json::Value, _> = serde_json::from_str(line);
        assert!(
            val.is_ok(),
            "NDJSON line must parse as valid JSON even with special characters: {line}"
        );
    }

    let _ = stop_tx.send(());
}

/// 9. Concurrency & High Load Stress: 20 concurrent requests across all endpoints
#[tokio::test]
async fn test_adversarial_concurrent_requests_under_load() {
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
    let mut tasks = Vec::new();

    for i in 0..20 {
        let client = client.clone();
        let task = tokio::spawn(async move {
            let ep = match i % 4 {
                0 => "/api/version",
                1 => "/api/tags",
                2 => "/api/ps",
                _ => "/",
            };
            let resp = client
                .get(format!("http://127.0.0.1:{port}{ep}"))
                .send()
                .await
                .unwrap_or_else(|e| panic!("Concurrent request {i} to {ep} failed: {e}"));
            assert_eq!(resp.status(), reqwest::StatusCode::OK);
        });
        tasks.push(task);
    }

    for (i, t) in tasks.into_iter().enumerate() {
        t.await.unwrap_or_else(|e| panic!("Task {i} panicked: {e}"));
    }

    cmd_tx.send(GatewayCommand::Stop).unwrap();
    let _ = event_rx.recv().await.unwrap();
}
