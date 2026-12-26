//! Milestone 5: End-to-End Headless Simulation Test Suite
//!
//! Provides comprehensive end-to-end integration tests verifying:
//! 1. Cockpit Dashboard Master Screen Rendering with `ratatui::backend::TestBackend`
//!    across standard terminal geometries (80x24, 100x30, 120x40).
//! 2. 1-Click Plugin Toggles via simulated Space key (LLM Auto-Split & Rendering Dispatcher).
//! 3. Transparent Ollama Interceptor Gateway routing with live `RealRpcServerProcess`.
//! 4. Live Activity Feed event ingestion and rendering.
//! 5. Unreachable RPC endpoint fallback with descriptive HTTP 503 Service Unavailable.
//! 6. Transparent upstream Ollama reverse proxy passthrough.
//! 7. Gateway Manager lifecycle start/stop bindings.

use std::time::Duration;

use ratatui::backend::TestBackend;
use ratatui::Terminal;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::oneshot;

use pocketbridge_core::{BenchmarkStats, PayloadSizeResult, SampleResult, TestType};
use pocketbridge_host::gateway::{
    spawn_gateway_manager, GatewayCommand, GatewayConfig, GatewayEvent, GatewayServer,
};
use pocketbridge_host::tui::app::{
    ActiveScreen, App, ExecutionMode, TaskRecord, TaskStatus, WorkloadClassification,
};
use pocketbridge_host::tui::benchmark;
use pocketbridge_host::tui::dashboard;
use pocketbridge_host::tui::theme;
use pocketbridge_host::tui::{handle_run_llm_benchmark, handle_run_model_plan_benchmark};

mod common;
use common::{
    create_synthetic_gguf_file, find_test_model_path, get_free_port, RealRpcServerProcess,
};

// ============================================================================
// 1. HEADLESS SIMULATION HARNESS: SIMULATED RPC ENDPOINT (Port 50052)
// ============================================================================

// ============================================================================
// TEST HELPERS
// ============================================================================

fn buffer_to_string(buffer: &ratatui::buffer::Buffer) -> String {
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = buffer.cell((x, y)).expect("Cell out of bounds");
            out.push_str(cell.symbol());
        }
        out.push('\n');
    }
    out
}

// ============================================================================
// TEST CASES: COCKPIT DASHBOARD & PLUGIN TOGGLES
// ============================================================================

#[test]
fn test_e2e_cockpit_dashboard_truthful_fleet_rendering_and_telemetry() {
    let _guard = theme::THEME_TEST_MUTEX
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut app = App::new();

    // Truthful offline state when phone is not connected
    app.transport.is_connected = false;
    app.transport.is_connecting = false;
    app.transport.adb_device = None;
    app.worker_profile = None;
    app.transport.last_heartbeat = None;

    // Inject sample activity items
    app.record_activity_with_timestamp(
        "12:00:01",
        "OLLAMA",
        "INTERCEPT_REQ",
        "POST /api/generate: model=llama3:8b",
    );
    app.record_activity_with_timestamp(
        "12:00:02",
        "OFFLOAD",
        "LAYER_PLAN",
        "18/32 layers offloaded to worker",
    );

    // Verify deterministic rendering across standard terminal dimensions
    for (w, h) in [(80, 24), (100, 30), (120, 40)] {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
        terminal
            .draw(|f| dashboard::render(f, &app, f.area()))
            .expect("Draw failed");
        let out = buffer_to_string(terminal.backend().buffer());

        // 1. Host Resources Panel
        assert!(
            out.contains("HOST RESOURCES"),
            "Missing Host Panel at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("Memory:"),
            "Missing Host Memory at {}x{}",
            w,
            h
        );
        assert!(out.contains("CPU:"), "Missing Host CPU at {}x{}", w, h);

        // 2. Truthful Offline Phone Fleet Panel
        assert!(
            out.contains("PHONE RESOURCES") || out.contains("FLEET PANEL"),
            "Missing Fleet Panel at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("OFFLINE") || out.contains("No Phone Attached"),
            "Missing offline status at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("Free RAM:  N/A"),
            "Missing Free RAM at {}x{}",
            w,
            h
        );

        // 3. 1-Click Plugin Toggles
        assert!(
            out.contains("PLUGIN TOGGLES"),
            "Missing Plugin Toggles at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("LLM Auto-Split"),
            "Missing LLM Toggle at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("Rendering Dispatcher"),
            "Missing Rendering Toggle at {}x{}",
            w,
            h
        );

        // 4. Live Activity Feed
        assert!(
            out.contains("LIVE ACTIVITY FEED"),
            "Missing Live Activity Feed at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("[OLLAMA ]"),
            "Missing OLLAMA badge at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("[OFFLOAD]"),
            "Missing OFFLOAD badge at {}x{}",
            w,
            h
        );
    }
}

#[test]
fn test_e2e_cockpit_dashboard_space_key_plugin_toggling() {
    let _guard = theme::THEME_TEST_MUTEX
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut app = App::new();

    // Verify initial state
    assert!(!app.llm_plugin_active);
    assert!(!app.rendering_plugin_active);
    assert_eq!(app.dashboard_selected_plugin, 0);

    // 1. Toggle LLM Auto-Split ON with Space
    app.toggle_dashboard_selected_plugin();
    assert!(app.llm_plugin_active);

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
    terminal
        .draw(|f| dashboard::render(f, &app, f.area()))
        .expect("Draw failed");
    let out = buffer_to_string(terminal.backend().buffer());
    assert!(
        out.contains("LISTENING"),
        "LLM Auto-Split should render LISTENING badge"
    );

    let last_event = app.activity_feed.last().expect("Activity recorded");
    assert_eq!(last_event.component, "OLLAMA");
    assert_eq!(last_event.event_type, "GATEWAY_START");

    // 2. Toggle LLM Auto-Split OFF with Space
    app.toggle_dashboard_selected_plugin();
    assert!(!app.llm_plugin_active);
    let last_event = app.activity_feed.last().expect("Activity recorded");
    assert_eq!(last_event.event_type, "GATEWAY_STOP");

    // 3. Navigate selection to Rendering Dispatcher (plugin index 1)
    app.dashboard_select_next_plugin();
    assert_eq!(app.dashboard_selected_plugin, 1);

    // 4. Toggle Rendering Dispatcher ON with Space
    app.toggle_dashboard_selected_plugin();
    assert!(app.rendering_plugin_active);

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
    terminal
        .draw(|f| dashboard::render(f, &app, f.area()))
        .expect("Draw failed");
    let out = buffer_to_string(terminal.backend().buffer());
    assert!(
        out.contains("ACTIVE"),
        "Rendering Dispatcher should render ACTIVE badge"
    );

    let last_event = app.activity_feed.last().expect("Activity recorded");
    assert_eq!(last_event.component, "RENDER");
    assert_eq!(last_event.event_type, "DISPATCHER_ACTIVATE");

    // 5. Toggle Rendering Dispatcher OFF with Space
    app.toggle_dashboard_selected_plugin();
    assert!(!app.rendering_plugin_active);
    let last_event = app.activity_feed.last().expect("Activity recorded");
    assert_eq!(last_event.event_type, "DISPATCHER_DEACTIVATE");

    // 6. Navigate back to plugin index 0
    app.dashboard_select_prev_plugin();
    assert_eq!(app.dashboard_selected_plugin, 0);
}

// ============================================================================
// 5. TEST CASES: OLLAMA INTERCEPTOR ROUTING & SIMULATED RPC (Port 50052)
// ============================================================================

#[tokio::test]
async fn test_e2e_ollama_interceptor_live_routing_with_real_rpc() {
    let Some(model_path) = find_test_model_path() else {
        eprintln!("Skipping test_e2e_ollama_interceptor_live_routing_with_real_rpc: no local GGUF model found");
        return;
    };

    // 1. Start live RealRpcServerProcess
    let rpc = RealRpcServerProcess::spawn()
        .await
        .expect("spawn real rpc process");
    let rpc_port = rpc.port;

    // 2. Spawn Ollama Gateway on an ephemeral port
    let gateway_port = get_free_port().await;
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = oneshot::channel();

    let server = GatewayServer::new(
        GatewayConfig {
            port: gateway_port,
            upstream_port: None,
            rpc_port,
            bind_addr: "127.0.0.1".to_string(),
        },
        event_tx,
    );

    let server_task = tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    // Wait for Gateway started event
    let start_ev = event_rx.recv().await.expect("Gateway started");
    assert_eq!(start_ev, GatewayEvent::Started { port: gateway_port });

    // 3. Send client request: POST /api/generate
    let client = reqwest::Client::new();
    let model_name = model_path.to_string_lossy().to_string();
    let req_body = serde_json::json!({
        "model": &model_name,
        "prompt": "Why is the sky blue?",
        "stream": true
    });

    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/generate"))
        .json(&req_body)
        .send()
        .await
        .expect("POST /api/generate send");

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/x-ndjson")
    );

    // 4. Stream token chunks
    let text = resp.text().await.expect("read response text");
    let mut chunk_count = 0;
    let mut saw_done = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let chunk: Value = serde_json::from_str(trimmed).expect("valid NDJSON chunk");
        assert_eq!(chunk["model"], model_name);
        assert!(chunk.get("response").is_some());
        chunk_count += 1;
        if chunk.get("done").and_then(|d| d.as_bool()).unwrap_or(false) {
            saw_done = true;
        }
    }

    assert!(chunk_count >= 1, "Expected streaming chunks");
    assert!(saw_done, "Expected terminal done=true chunk");

    // Clean shutdown
    let _ = stop_tx.send(());
    let _ = server_task.await;
}

#[tokio::test]
async fn test_e2e_ollama_interceptor_chat_and_live_activity_feed_ingestion() {
    let Some(model_path) = find_test_model_path() else {
        eprintln!("Skipping test_e2e_ollama_interceptor_chat_and_live_activity_feed_ingestion: no local GGUF model found");
        return;
    };

    // 1. Bind RealRpcServerProcess
    let rpc = RealRpcServerProcess::spawn()
        .await
        .expect("spawn real rpc process");
    let rpc_port = rpc.port;
    assert!(rpc_port > 0);

    // 2. Setup Gateway with channels
    let gateway_port = get_free_port().await;
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = oneshot::channel();

    let server = GatewayServer::new(
        GatewayConfig {
            port: gateway_port,
            upstream_port: None,
            rpc_port,
            bind_addr: "127.0.0.1".to_string(),
        },
        event_tx,
    );

    let server_task = tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    let mut app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };
    app.attach_gateway(cmd_tx, event_rx);

    // Give background server a moment to bind and emit Started event
    tokio::time::sleep(Duration::from_millis(50)).await;
    app.poll_gateway_events();

    // Verify GATEWAY_START in activity feed
    assert!(
        app.activity_feed
            .iter()
            .any(|item| item.component == "OLLAMA" && item.event_type == "GATEWAY_START"),
        "Activity feed must contain GATEWAY_START"
    );

    // 3. Send POST /api/chat
    let client = reqwest::Client::new();
    let model_name = model_path.to_string_lossy().to_string();
    let chat_body = serde_json::json!({
        "model": &model_name,
        "messages": [
            { "role": "user", "content": "Hello from PocketBridge!" }
        ],
        "stream": true
    });

    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/chat"))
        .json(&chat_body)
        .send()
        .await
        .expect("send chat");

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let text = resp.text().await.expect("read chat response text");

    let mut has_chat_content = false;
    let mut has_chat_done = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let chunk: Value = serde_json::from_str(trimmed).expect("valid NDJSON chat chunk");
        assert_eq!(chunk["model"], model_name);
        if let Some(msg) = chunk.get("message") {
            assert_eq!(msg["role"], "assistant");
            has_chat_content = true;
        }
        if chunk.get("done").and_then(|d| d.as_bool()).unwrap_or(false) {
            has_chat_done = true;
        }
    }

    assert!(
        has_chat_content,
        "Chat stream must contain assistant messages"
    );
    assert!(has_chat_done, "Chat stream must contain terminal done flag");

    // Poll gateway events into App
    tokio::time::sleep(Duration::from_millis(50)).await;
    app.poll_gateway_events();

    // Verify REQUEST and LAYER_SPLIT recorded in Activity Feed
    assert!(
        app.activity_feed
            .iter()
            .any(|item| item.component == "OLLAMA" && item.event_type == "REQUEST"),
        "Activity feed must contain OLLAMA REQUEST"
    );
    assert!(
        app.activity_feed
            .iter()
            .any(|item| item.component == "OFFLOAD" && item.event_type == "LAYER_SPLIT"),
        "Activity feed must contain OFFLOAD LAYER_SPLIT"
    );

    // 4. Verify rendered dashboard displays activity items
    let out = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
        terminal
            .draw(|f| dashboard::render(f, &app, f.area()))
            .expect("Draw failed");
        buffer_to_string(terminal.backend().buffer())
    };
    assert!(
        out.contains("LAYER_SPLIT") || out.contains("OFFLOAD") || out.contains("REQUEST"),
        "Rendered dashboard must display intercepted activity"
    );

    // Clean stop
    let _ = stop_tx.send(());
    let _ = server_task.await;
}

#[tokio::test]
async fn test_e2e_ollama_interceptor_unreachable_rpc_endpoint_yields_503() {
    let unreachable_rpc_port = 59998; // Nothing listening here
    let gateway_port = get_free_port().await;
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = oneshot::channel();

    let server = GatewayServer::new(
        GatewayConfig {
            port: gateway_port,
            upstream_port: None,
            rpc_port: unreachable_rpc_port,
            bind_addr: "127.0.0.1".to_string(),
        },
        event_tx,
    );

    let server_task = tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    tokio::time::sleep(Duration::from_millis(50)).await;

    // Send POST /api/generate
    let client = reqwest::Client::new();
    let tmp_gguf = create_synthetic_gguf_file();
    let model_name = tmp_gguf.path().to_string_lossy().to_string();
    let req_body = serde_json::json!({
        "model": &model_name,
        "prompt": "Test prompt"
    });

    let resp = client
        .post(format!("http://127.0.0.1:{gateway_port}/api/generate"))
        .json(&req_body)
        .send()
        .await
        .expect("send generate");

    // Must return 503 Service Unavailable
    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let json: Value = resp.json().await.expect("valid JSON error response");
    let err_msg = json["error"].as_str().unwrap_or("");
    assert!(
        err_msg.contains("ggml-rpc-server is not reachable"),
        "Error message must specify RPC unreachability, got: {err_msg}"
    );

    let _ = stop_tx.send(());
    let _ = server_task.await;
}

#[tokio::test]
async fn test_e2e_ollama_interceptor_upstream_proxy_passthrough() {
    let mock_ollama = common::MockOllamaServer::spawn().await;
    let upstream_port = mock_ollama.port;
    let gateway_port = get_free_port().await;
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
    let (stop_tx, stop_rx) = oneshot::channel();

    let server = GatewayServer::new(
        GatewayConfig {
            port: gateway_port,
            upstream_port: Some(upstream_port),
            rpc_port: 50052,
            bind_addr: "127.0.0.1".to_string(),
        },
        event_tx,
    );

    let server_task = tokio::spawn(async move {
        let _ = server.run(stop_rx).await;
    });

    tokio::time::sleep(Duration::from_millis(50)).await;
    let client = reqwest::Client::new();

    // 1. GET /api/version forwarded to upstream
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/version"))
        .send()
        .await
        .expect("GET /api/version");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let v: Value = resp.json().await.unwrap();
    let ver = v["version"].as_str().unwrap();
    assert!(!ver.is_empty() && !ver.contains("mock"));

    // 2. GET /api/tags forwarded to upstream
    let resp = client
        .get(format!("http://127.0.0.1:{gateway_port}/api/tags"))
        .send()
        .await
        .expect("GET /api/tags");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let tags: Value = resp.json().await.unwrap();
    assert!(tags.get("models").unwrap().is_array());

    // 3. GET non-existent endpoint forwarded to upstream returns 404
    let resp = client
        .get(format!(
            "http://127.0.0.1:{gateway_port}/api/nonexistent_custom"
        ))
        .send()
        .await
        .expect("GET /api/nonexistent_custom");
    assert_eq!(resp.status(), reqwest::StatusCode::NOT_FOUND);

    let _ = stop_tx.send(());
    let _ = server_task.await;
}

#[tokio::test]
async fn test_e2e_ollama_interceptor_lifecycle_manager_start_stop() {
    let port = get_free_port().await;
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

    let _mgr = spawn_gateway_manager(cmd_rx, event_tx);

    // 1. Send Start command
    cmd_tx
        .send(GatewayCommand::Start {
            port,
            upstream_port: None,
        })
        .expect("send start");

    let ev = event_rx.recv().await.expect("receive event");
    assert_eq!(ev, GatewayEvent::Started { port });

    // Verify port is bound
    let probe = TcpStream::connect(format!("127.0.0.1:{port}")).await;
    assert!(
        probe.is_ok(),
        "Port should be bound and accepting connections"
    );

    // 2. Send Stop command
    cmd_tx.send(GatewayCommand::Stop).expect("send stop");
    let ev = event_rx.recv().await.expect("receive stop event");
    assert_eq!(ev, GatewayEvent::Stopped);

    tokio::time::sleep(Duration::from_millis(50)).await;

    // Verify port is released
    let probe_after = TcpStream::connect(format!("127.0.0.1:{port}")).await;
    assert!(probe_after.is_err(), "Port should be released after stop");
}

// ============================================================================
// 6. ADVERSARIAL CHALLENGER TESTS (Edge Dimensions, Rapid Space Toggles, Ring Buffer Burst)
// ============================================================================

#[test]
fn test_adversarial_cockpit_dashboard_edge_terminal_dimensions() {
    let _guard = theme::THEME_TEST_MUTEX
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut app = App::new();
    app.transport.is_connected = false;
    app.transport.is_connecting = false;
    app.transport.adb_device = None;
    app.worker_profile = None;
    app.transport.last_heartbeat = None;

    // Populate activity feed with various events
    for i in 0..10 {
        app.record_activity("OLLAMA", "REQUEST", format!("Intercepted run #{i}"));
    }

    // Edge dimensions mandated: (80, 24), (20, 10), (200, 50)
    // Plus adversarial edge dimensions: (0, 0), (1, 1), (10, 5), (69, 20), (70, 20), (300, 100)
    let test_dimensions = [
        (80, 24),
        (20, 10),
        (200, 50),
        (0, 0),
        (1, 1),
        (10, 5),
        (69, 20), // Exactly 1 column below 70-column breakpoint (vertical layout)
        (70, 20), // Exactly at 70-column breakpoint (horizontal layout)
        (300, 100),
    ];

    for (w, h) in test_dimensions {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
        let draw_res = terminal.draw(|f| dashboard::render(f, &app, f.area()));
        assert!(
            draw_res.is_ok(),
            "Failed to render dashboard at {}x{}",
            w,
            h
        );

        let out = buffer_to_string(terminal.backend().buffer());

        if w >= 80 && h >= 24 {
            // Full content checks for standard and high-res dimensions
            assert!(
                out.contains("HOST RESOURCES"),
                "Missing Host Panel at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("FLEET PANEL") || out.contains("PHONE RESOURCES"),
                "Missing Fleet Panel at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("OFFLINE") || out.contains("No Phone Attached"),
                "Missing offline indicator at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("1-CLICK PLUGIN TOGGLES") || out.contains("PLUGIN TOGGLES"),
                "Missing Toggles at {}x{}",
                w,
                h
            );
            assert!(
                out.contains("LIVE ACTIVITY FEED"),
                "Missing Feed at {}x{}",
                w,
                h
            );
            assert!(
                !out.contains("Galaxy S25 Ultra"),
                "Mock device must not appear at {}x{}",
                w,
                h
            );
            assert!(
                !out.contains("Snapdragon 8 Elite"),
                "Mock SoC must not appear at {}x{}",
                w,
                h
            );
        } else if w == 20 && h == 10 {
            // Severely constrained terminal: must not panic and must produce bounded buffer output
            assert_eq!(terminal.backend().buffer().area.width, 20);
            assert_eq!(terminal.backend().buffer().area.height, 10);
        }
    }
}

#[tokio::test]
async fn test_adversarial_space_key_rapid_toggling_and_state_invariants() {
    let mut app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };
    let port = get_free_port().await;
    app.llm_gateway_port = port;

    // Attach gateway channels to test real command emission during rapid toggling
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (_event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
    app.attach_gateway(cmd_tx, event_rx);

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("Terminal creation failed");

    // 1. Rapid toggling on Plugin 0 (LLM Auto-Split) across 100 cycles
    for cycle in 0..100 {
        app.toggle_dashboard_selected_plugin();
        let expected_active = (cycle % 2) == 0;
        assert_eq!(
            app.llm_plugin_active, expected_active,
            "Cycle {cycle}: unexpected llm_plugin_active"
        );

        // Verify UI buffer reflects state immediately
        terminal
            .draw(|f| dashboard::render(f, &app, f.area()))
            .expect("Draw failed");
        let out = buffer_to_string(terminal.backend().buffer());
        if expected_active {
            assert!(
                out.contains("LISTENING"),
                "Cycle {cycle}: UI should display LISTENING badge"
            );
            // Verify GatewayCommand::Start was dispatched
            let cmd = cmd_rx.try_recv().expect("Expected GatewayCommand::Start");
            assert!(matches!(cmd, GatewayCommand::Start { .. }));
        } else {
            assert!(
                out.contains("OFF"),
                "Cycle {cycle}: UI should display OFF badge"
            );
            // Verify GatewayCommand::Stop was dispatched
            let cmd = cmd_rx.try_recv().expect("Expected GatewayCommand::Stop");
            assert!(matches!(cmd, GatewayCommand::Stop));
        }
    }

    // 2. Select next plugin (Rendering Dispatcher)
    app.dashboard_select_next_plugin();
    assert_eq!(app.dashboard_selected_plugin, 1);

    // 3. Rapid toggling on Plugin 1 (Rendering Dispatcher) across 100 cycles
    for cycle in 0..100 {
        app.toggle_dashboard_selected_plugin();
        let expected_active = (cycle % 2) == 0;
        assert_eq!(
            app.rendering_plugin_active, expected_active,
            "Cycle {cycle}: unexpected rendering_plugin_active"
        );

        // Verify UI buffer reflects state immediately
        terminal
            .draw(|f| dashboard::render(f, &app, f.area()))
            .expect("Draw failed");
        let out = buffer_to_string(terminal.backend().buffer());
        if expected_active {
            assert!(
                out.contains("ACTIVE"),
                "Cycle {cycle}: UI should display ACTIVE badge"
            );
        } else {
            assert!(
                out.contains("INACTIVE"),
                "Cycle {cycle}: UI should display INACTIVE badge"
            );
        }
    }

    // 4. Interleaved plugin switching and toggling
    for i in 0..20 {
        // Toggle current plugin
        app.toggle_dashboard_selected_plugin();
        // Switch to the other plugin
        if i % 2 == 0 {
            app.dashboard_select_prev_plugin();
            assert_eq!(app.dashboard_selected_plugin, 0);
        } else {
            app.dashboard_select_next_plugin();
            assert_eq!(app.dashboard_selected_plugin, 1);
        }
        terminal
            .draw(|f| dashboard::render(f, &app, f.area()))
            .expect("Draw failed during interleaved toggle");
    }
}

#[tokio::test]
async fn test_adversarial_live_activity_feed_burst_ingestion_and_ring_buffer() {
    let mut app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };

    // Invariant: activity feed must never exceed 100 items
    const MAX_FEED_CAPACITY: usize = 100;

    // 1. Direct burst injection of 500 items
    for i in 0..500 {
        app.record_activity_with_timestamp(
            &format!("10:{:02}:{:02}", i / 60, i % 60),
            if i % 2 == 0 { "OLLAMA" } else { "RENDER" },
            if i % 2 == 0 { "REQUEST" } else { "DISPATCH" },
            format!("Adversarial burst payload #{:04}", i),
        );
        assert!(
            app.activity_feed.len() <= MAX_FEED_CAPACITY,
            "Feed exceeded capacity: len={}",
            app.activity_feed.len()
        );
    }

    assert_eq!(app.activity_feed.len(), MAX_FEED_CAPACITY);
    // Oldest surviving item should be #400 (500 - 100)
    assert_eq!(
        app.activity_feed.first().unwrap().description,
        "Adversarial burst payload #0400"
    );
    // Latest item should be #499
    assert_eq!(
        app.activity_feed.last().unwrap().description,
        "Adversarial burst payload #0499"
    );

    // 2. Burst via Gateway Event channel (100 RequestIntercepted events = 200 activity entries)
    let (cmd_tx, _cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
    app.attach_gateway(cmd_tx, event_rx);

    for i in 0..100 {
        event_tx
            .send(GatewayEvent::RequestIntercepted {
                endpoint: "/api/chat".to_string(),
                model: format!("llama3-stream-{i}"),
                host_layers: 14,
                worker_layers: 18,
            })
            .expect("Send gateway event");
    }

    // Poll and ingest all 100 events into app (generates 200 activity feed items)
    app.poll_gateway_events();

    assert_eq!(
        app.activity_feed.len(),
        MAX_FEED_CAPACITY,
        "Activity feed must stay strictly bounded at 100 items after gateway event burst"
    );

    // 3. Render under full ring buffer load across multiple dimensions without panic
    for (w, h) in [(80, 24), (20, 10), (200, 50)] {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
        let res = terminal.draw(|f| dashboard::render(f, &app, f.area()));
        assert!(
            res.is_ok(),
            "Rendering failed at {}x{} under burst load",
            w,
            h
        );
    }

    // 4. Clear activity feed and verify empty state rendering
    app.clear_activity_feed();
    assert_eq!(app.activity_feed.len(), 0);

    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).expect("Terminal creation failed");
    terminal
        .draw(|f| dashboard::render(f, &app, f.area()))
        .expect("Draw failed on empty feed");
    let out = buffer_to_string(terminal.backend().buffer());
    assert!(
        out.contains("No activity recorded yet"),
        "Empty activity feed message missing after clear"
    );
}

// ============================================================================
// BENCHMARK SUITE & LLM DISTRIBUTED INFERENCE HEADLESS TESTS
// ============================================================================

#[test]
fn test_headless_benchmark_target_registration_and_insights_screen() {
    let _guard = theme::THEME_TEST_MUTEX
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let benchmarks = benchmark::supported_benchmarks();

    // Verify llm_pipeline.v1 registration
    let llm_bench = benchmarks
        .iter()
        .find(|b| b.adapter_id == "llm_pipeline.v1")
        .expect("llm_pipeline.v1 must be registered in supported_benchmarks()");

    assert!(
        llm_bench.is_supported,
        "llm_pipeline.v1 must be marked supported"
    );
    assert_eq!(
        llm_bench.classification, "Real Inference",
        "llm_pipeline.v1 must be classified as Real Inference"
    );
    assert_eq!(
        llm_bench.default_records, 48,
        "llm_pipeline.v1 default records must be 48"
    );

    // Verify model_plan.v1 registration
    let model_bench = benchmarks
        .iter()
        .find(|b| b.adapter_id == "model_plan.v1")
        .expect("model_plan.v1 must be registered");
    assert!(model_bench.is_supported);

    // Verify rendering of benchmark selection menu and action keys
    let mut app = App::new();
    app.screen = ActiveScreen::Insights;
    app.selected_benchmark_index = 5; // Select llm_pipeline.v1

    for (w, h) in [(100, 30), (120, 40)] {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).expect("Terminal init failed");
        terminal
            .draw(|f| benchmark::render(f, &app, f.area()))
            .expect("Benchmark render failed");
        let out = buffer_to_string(terminal.backend().buffer());

        assert!(
            out.contains("Distributed LLM Token Generation"),
            "Missing benchmark title at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("Real Inference"),
            "Missing classification at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("[Enter]"),
            "Missing [Enter] keybinding at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("to Run") || out.contains("Run"),
            "Missing Run indicator at {}x{}",
            w,
            h
        );
        assert!(
            out.contains("Runs"),
            "Missing Runs indicator at {}x{}",
            w,
            h
        );
    }
}

#[tokio::test]
async fn test_headless_model_plan_benchmark_execution_and_insights_table_reflection() {
    let tmp_dir = tempfile::TempDir::new().unwrap();
    let tmp_gguf = create_synthetic_gguf_file();
    let model_dest = tmp_dir.path().join("synthetic_test_model.gguf");
    std::fs::copy(tmp_gguf.path(), &model_dest).unwrap();

    let mut app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };
    app.config.inference.default_models_dir = tmp_dir.path().to_string_lossy().to_string();
    app.screen = ActiveScreen::Insights;
    app.selected_benchmark_index = 4; // model_plan.v1

    // Supply offline worker profile with S25 Ultra available RAM
    app.worker_profile = Some(pocketbridge_core::DeviceProfile {
        role: "worker".to_string(),
        hostname: Some("galaxy-s25-ultra".to_string()),
        os: "Android".to_string(),
        os_version: "15 (API 35)".to_string(),
        architecture: "aarch64".to_string(),
        cpu_model: "Snapdragon 8 Elite".to_string(),
        cpu_cores: 8,
        ram_total_bytes: 12 * 1024 * 1024 * 1024,
        ram_available_bytes: Some(2_959_000_000),
        gpu: Some("Qualcomm Adreno 830".to_string()),
        storage_total_bytes: None,
        storage_available_bytes: Some(64 * 1024 * 1024 * 1024),
        android_api_level: Some(35),
        device_model: Some("Galaxy S25 Ultra".to_string()),
        soc: Some("SM8750".to_string()),
        battery_percent: Some(92),
        battery_charging: Some(true),
        thermal_status: Some("nominal".to_string()),
    });

    // Execute model partition analysis
    handle_run_model_plan_benchmark(&mut app).await;

    // Verify in-memory state mutations
    assert!(
        !app.benchmark_results.is_empty(),
        "app.benchmark_results must be populated with PayloadSizeResult"
    );
    assert!(
        app.benchmark_parity_verified,
        "app.benchmark_parity_verified must be true after model plan"
    );
    assert!(
        !app.benchmark_running,
        "app.benchmark_running must be cleared to false"
    );

    // Verify task record in app.tasks
    let task = app
        .tasks
        .iter()
        .find(|t| t.adapter_id == "model_plan.v1")
        .expect("TaskRecord for model_plan.v1 must be pushed to app.tasks");
    assert_eq!(task.status, TaskStatus::Succeeded);
    assert_eq!(task.classification, WorkloadClassification::Benchmark);
    assert!(task.duration_ms.unwrap_or(0.0) > 0.0);

    // Verify activity feed event
    let has_offload_activity = app
        .activity_feed
        .iter()
        .any(|item| item.component.to_uppercase() == "OFFLOAD" && item.event_type == "MODEL_PLAN");
    assert!(
        has_offload_activity,
        "Activity feed must contain [OFFLOAD] MODEL_PLAN event"
    );

    // Verify Insights results table rendering with TestBackend
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).expect("Terminal init failed");
    terminal
        .draw(|f| benchmark::render(f, &app, f.area()))
        .expect("Benchmark render failed");
    let out = buffer_to_string(terminal.backend().buffer());

    // Table must render results and NOT display the empty state message
    assert!(
        !out.contains("No benchmark results in memory"),
        "Results table should render measurements, not empty state placeholder"
    );
    assert!(
        out.contains("Latency Ping"),
        "Results table must display Latency Ping row"
    );
    assert!(
        out.contains("Verified"),
        "Banner must display Verified parity status"
    );
}

#[tokio::test]
async fn test_headless_llm_pipeline_benchmark_reflection_on_insights_and_dashboard() {
    let mut app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };

    // 0. Verify handle_run_llm_benchmark executes safely without panicking
    let mut offline_app = {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        App::new()
    };
    handle_run_llm_benchmark(&mut offline_app).await;
    assert!(
        !offline_app.benchmark_running,
        "Benchmark running flag must be cleared on completion/failure"
    );
    assert!(
        !offline_app.tasks.is_empty(),
        "A TaskRecord must be recorded"
    );

    // 1. Verify INFERRING live execution state on Dashboard
    app.benchmark_running = true;
    app.benchmark_stage = "Streaming tokens: 24/48".to_string();

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("Terminal init failed");
    terminal
        .draw(|f| dashboard::render(f, &app, f.area()))
        .expect("Dashboard draw failed");
    let out_inferring = buffer_to_string(terminal.backend().buffer());

    assert!(
        out_inferring.contains("INFERRING"),
        "Dashboard must show [INFERRING] badge during active run"
    );
    assert!(
        out_inferring.contains("Streaming tokens"),
        "Dashboard must display active stage in status detail"
    );

    // 2. Verify completed LLM benchmark state reflection
    app.benchmark_running = false;
    app.benchmark_parity_verified = true;
    app.benchmark_stage = "Completed: 48 tokens @ 12.8 tok/s".to_string();

    // Push simulated authentic LLM task outcome
    app.tasks.push(TaskRecord {
        id: "llm-test-01".to_string(),
        adapter_id: "llm_pipeline.v1".to_string(),
        name: "Distributed LLM Token Generation".to_string(),
        classification: WorkloadClassification::RealInference,
        mode: ExecutionMode::Hybrid,
        target_device: "Samsung Galaxy S25 Ultra (RZCY10KPY2L)".to_string(),
        status: TaskStatus::Succeeded,
        duration_ms: Some(3750.0),
        records: 48,
        speedup: None,
        sha256: None,
        error: None,
        started_at: chrono::Local::now(),
        timings: None,
        parameters_summary: "48 tokens @ 12.8 tok/s | Split: 8 Host / 8 Phone layers".to_string(),
    });

    app.benchmark_results.push(PayloadSizeResult {
        payload_size_bytes: 192,
        test_type: TestType::ThroughputEcho,
        runs: 1,
        stats: BenchmarkStats {
            median_ms: 3750.0,
            p95_ms: 3750.0,
            p99_ms: 3750.0,
            min_ms: 3750.0,
            max_ms: 3750.0,
            stddev_ms: 0.0,
            throughput_mbps: Some(409.6),
            throughput_mbytes_per_sec: Some(12.8),
        },
        samples: vec![SampleResult {
            sequence: 1,
            round_trip_ms: 3750.0,
            worker_processing_ms: 3600.0,
            payload_size_bytes: 192,
            sha256_digest: Some("verified_real_inference".to_string()),
        }],
        sha256_digest: Some("verified_real_inference".to_string()),
    });

    app.record_activity(
        "OFFLOAD",
        "INFERENCE_DONE",
        "Generated 48 tokens (12.8 tok/s) on Galaxy S25 Ultra",
    );
    app.record_activity(
        "OFFLOAD",
        "LAYER_SPLIT",
        "Split: 8 Host / 8 Phone layers (gpu: 9)",
    );

    // Verify Dashboard reflection
    let backend2 = TestBackend::new(100, 30);
    let mut terminal2 = Terminal::new(backend2).expect("Terminal init failed");
    terminal2
        .draw(|f| dashboard::render(f, &app, f.area()))
        .expect("Dashboard draw failed");
    let out_dash = buffer_to_string(terminal2.backend().buffer());

    assert!(
        out_dash.contains("48 tokens @ 12.8 tok/s") || out_dash.contains("8 Host / 8 Phone layers"),
        "Dashboard LLM card must reflect layer split or token throughput:\n{}",
        out_dash
    );
    assert!(
        out_dash.contains("[OFFLOAD]"),
        "Dashboard Activity Feed must display [OFFLOAD] badge"
    );
    assert!(
        out_dash.contains("Generated 48 tokens"),
        "Dashboard Activity Feed must display completion event"
    );

    // Verify Benchmark Insights screen reflection
    let backend3 = TestBackend::new(120, 30);
    let mut terminal3 = Terminal::new(backend3).expect("Terminal init failed");
    terminal3
        .draw(|f| benchmark::render(f, &app, f.area()))
        .expect("Benchmark draw failed");
    let out_bench = buffer_to_string(terminal3.backend().buffer());

    assert!(
        out_bench.contains("Throughput Echo"),
        "Benchmark results table must show Throughput Echo test"
    );
    assert!(
        out_bench.contains("Verified"),
        "Banner must show Verified parity status"
    );
}
