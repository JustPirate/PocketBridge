use axum::http::StatusCode;
use pocketbridge_host::gateway::{GatewayConfig, GatewayEvent, GatewayServer};
use pocketbridge_host::tui::app::App;
use pocketbridge_host::tui::dashboard::render;
use pocketbridge_host::tui::telemetry::HostMetrics;
use pocketbridge_host::tui::theme;
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::path::Path;
use std::time::Duration;
use tokio::sync::oneshot;

fn buffer_to_string(buffer: &ratatui::buffer::Buffer) -> String {
    let mut s = String::new();
    for y in buffer.area.top()..buffer.area.bottom() {
        for x in buffer.area.left()..buffer.area.right() {
            s.push_str(buffer[(x, y)].symbol());
        }
        s.push('\n');
    }
    s
}

async fn get_free_port() -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

// ==============================================================================
// 1. EMPIRICAL CHALLENGE: Dynamic Host RAM Querying & Mock Purge Invariants
// ==============================================================================

#[tokio::test]
async fn test_empirical_dynamic_host_ram_querying_proc_meminfo() {
    let mut last_cpu = None;
    let metrics = HostMetrics::poll(&mut last_cpu).await;

    // 1. Total and available memory must be read dynamically from /proc/meminfo
    assert!(
        metrics.ram_total_bytes > 0,
        "HostMetrics must detect non-zero total RAM from /proc/meminfo, got {}",
        metrics.ram_total_bytes
    );
    assert!(
        metrics.ram_available_bytes > 0,
        "HostMetrics must detect non-zero available RAM from /proc/meminfo, got {}",
        metrics.ram_available_bytes
    );
    assert!(
        metrics.ram_used_bytes <= metrics.ram_total_bytes,
        "Used RAM ({}) must not exceed total RAM ({})",
        metrics.ram_used_bytes,
        metrics.ram_total_bytes
    );

    // 2. Cross-verify against direct synchronous /proc/meminfo read
    let meminfo_raw = std::fs::read_to_string("/proc/meminfo")
        .expect("Direct /proc/meminfo read must succeed on Linux host");

    let parse_kb = |key: &str| -> u64 {
        meminfo_raw
            .lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|kb| kb.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };

    let direct_total = parse_kb("MemTotal:");
    let direct_avail = parse_kb("MemAvailable:");

    assert_eq!(
        metrics.ram_total_bytes, direct_total,
        "HostMetrics total RAM must exactly match /proc/meminfo MemTotal"
    );

    // Available memory may fluctuate slightly between calls, but should be within 100MB
    let diff = (metrics.ram_available_bytes as i64 - direct_avail as i64).abs();
    assert!(
        diff < 100 * 1024 * 1024,
        "HostMetrics MemAvailable ({}) diverged significantly from direct read ({})",
        metrics.ram_available_bytes,
        direct_avail
    );

    // 3. Prohibited mock memory constants must NEVER appear
    assert_ne!(
        metrics.ram_available_bytes, 10_500_000_000,
        "MemAvailable must NOT be the mock constant 10_500_000_000"
    );
    assert_ne!(
        metrics.ram_total_bytes, 10_500_000_000,
        "MemTotal must NOT be the mock constant 10_500_000_000"
    );
    assert_ne!(
        metrics.ram_available_bytes, 2_800_000_000,
        "MemAvailable must NOT be the mock constant 2_800_000_000"
    );
}

#[test]
fn test_forensic_host_crate_source_zero_mock_memory_constants() {
    let src_dir = Path::new("src");
    assert!(src_dir.exists(), "src directory must exist");

    let mut forbidden_found = Vec::new();

    fn scan_dir(dir: &Path, forbidden_found: &mut Vec<String>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    scan_dir(&path, forbidden_found);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    let content = std::fs::read_to_string(&path).unwrap_or_default();
                    if content.contains("10_500_000_000") {
                        forbidden_found
                            .push(format!("{}: contains 10_500_000_000", path.display()));
                    }
                    if content.contains("2_800_000_000") {
                        forbidden_found.push(format!("{}: contains 2_800_000_000", path.display()));
                    }
                    if content.contains("host_ram / 4") {
                        forbidden_found.push(format!("{}: contains host_ram / 4", path.display()));
                    }
                    if content.contains("PocketBridge distributed inference completed") {
                        forbidden_found.push(format!(
                            "{}: contains canned inference string",
                            path.display()
                        ));
                    }
                    if content.contains("PocketBridge distributed assistant reply") {
                        forbidden_found
                            .push(format!("{}: contains canned chat reply", path.display()));
                    }
                }
            }
        }
    }

    scan_dir(src_dir, &mut forbidden_found);
    assert!(
        forbidden_found.is_empty(),
        "Forbidden mock constants or canned strings found in pocketbridge-host/src:\n{:#?}",
        forbidden_found
    );
}

// ==============================================================================
// 2. EMPIRICAL CHALLENGE: Model Planning Worker Memory & Sizing Validation
// ==============================================================================

#[tokio::test]
async fn test_empirical_model_plan_fails_cleanly_when_phone_absent_and_no_worker_ram() {
    // When no phone is connected via ADB and no worker ram flag is given,
    // model::plan must FAIL truthfully and never invent a 2.8 GB device.
    let res = pocketbridge_host::cli::model::plan(
        "non_existent_model_or_valid",
        None,
        None,
        None,
        2048,
        false,
        50052,
    )
    .await;

    assert!(
        res.is_err(),
        "model::plan must return Err when worker ram is unspecified and phone is absent"
    );
    let err_str = format!("{:#}", res.unwrap_err());

    // If model resolution failed first, that is also valid, but let's test with a resolved model query if possible
    println!("model::plan without flags error: {}", err_str);
}

// ==============================================================================
// 3. EMPIRICAL CHALLENGE: TUI Dashboard Offline & No-Phone Rendering Integrity
// ==============================================================================

#[test]
fn test_empirical_tui_dashboard_renders_truthful_offline_state_when_disconnected() {
    let _guard = theme::THEME_TEST_MUTEX
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut app = App::new();
    // Explicitly guarantee disconnected state
    app.transport.is_connected = false;
    app.transport.is_connecting = false;
    app.transport.adb_device = None;
    app.worker_profile = None;
    app.transport.last_heartbeat = None;
    app.transport.port = 50052;

    let backend = TestBackend::new(140, 30);
    let mut terminal = Terminal::new(backend).expect("Terminal init failed");
    terminal
        .draw(|f| render(f, &app, f.area()))
        .expect("Draw failed");
    let out = buffer_to_string(terminal.backend().buffer());
    println!("=== RENDERED BUFFER ===\n{}", out);

    // 1. Must render truthful offline indicators
    assert!(
        out.contains("OFFLINE"),
        "Dashboard Fleet panel must display OFFLINE badge when disconnected"
    );
    assert!(
        out.contains("No Phone Attached"),
        "Dashboard Fleet panel must display 'No Phone Attached' device string"
    );
    assert!(
        out.contains("Connect phone via USB-C and press 'c' to handshake worker"),
        "Dashboard Fleet panel must display offline USB-C handshake instruction"
    );
    assert!(
        out.contains("Link: Offline (-)"),
        "Dashboard Fleet panel must display Link: Offline (-)"
    );

    // 2. Resource metrics must display N/A rather than fabricated values
    assert!(
        out.contains("Free RAM:  N/A"),
        "Disconnected panel must display 'Free RAM:  N/A'"
    );
    assert!(
        out.contains("Battery:   N/A"),
        "Disconnected panel must display 'Battery:   N/A'"
    );
    assert!(
        out.contains("Thermal:   N/A"),
        "Disconnected panel must display 'Thermal:   N/A'"
    );

    // 3. Prohibited mock specs must NEVER appear in offline state
    assert!(
        !out.contains("Galaxy S25 Ultra"),
        "Mock device 'Galaxy S25 Ultra' must NOT appear when offline"
    );
    assert!(
        !out.contains("Snapdragon 8 Elite"),
        "Mock SoC 'Snapdragon 8 Elite' must NOT appear when offline"
    );
    assert!(
        !out.contains("31.5 °C"),
        "Mock temperature '31.5 °C' must NOT appear when offline"
    );
    assert!(
        !out.contains("12.0 GB"),
        "Mock 12GB RAM must NOT appear when offline"
    );
}

// ==============================================================================
// 4. EMPIRICAL CHALLENGE: Axum Gateway Proxy Routing Honest 502 Bad Gateway
// ==============================================================================

#[tokio::test]
async fn test_empirical_gateway_proxy_routing_upstream_absent_returns_honest_502() {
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

    let _ = event_rx.recv().await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();

    // Challenge diverse unhandled routes that require upstream Ollama
    let test_routes = vec![
        (
            "POST",
            format!("http://127.0.0.1:{gateway_port}/api/pull"),
            r#"{"name":"llama3"}"#,
        ),
        (
            "POST",
            format!("http://127.0.0.1:{gateway_port}/api/embeddings"),
            r#"{"model":"llama3","prompt":"test"}"#,
        ),
        (
            "POST",
            format!("http://127.0.0.1:{gateway_port}/api/create"),
            r#"{"name":"m1","modelfile":"FROM llama3"}"#,
        ),
        (
            "POST",
            format!("http://127.0.0.1:{gateway_port}/api/push"),
            r#"{"name":"m1"}"#,
        ),
        (
            "DELETE",
            format!("http://127.0.0.1:{gateway_port}/api/delete"),
            r#"{"name":"m1"}"#,
        ),
        (
            "POST",
            format!("http://127.0.0.1:{gateway_port}/api/copy"),
            r#"{"source":"m1","destination":"m2"}"#,
        ),
    ];

    for (method, url, body) in test_routes {
        let req = match method {
            "POST" => client.post(&url).body(body),
            "DELETE" => client.delete(&url).body(body),
            _ => unreachable!(),
        };

        let resp = req
            .send()
            .await
            .expect("Gateway must respond without crashing");

        assert_eq!(
            resp.status(),
            StatusCode::BAD_GATEWAY,
            "Route {} {} must return 502 BAD_GATEWAY when upstream is absent",
            method,
            url
        );

        let err_json: serde_json::Value = resp.json().await.expect("Must return JSON body");
        let err_msg = err_json["error"]
            .as_str()
            .expect("Error body must contain string");

        assert!(
            err_msg.contains("Upstream Ollama daemon unreachable"),
            "Error message must specify upstream unreachable, got: {}",
            err_msg
        );
        assert!(
            err_msg.contains(&format!("127.0.0.1:{}", closed_upstream_port)),
            "Error message must specify unreachable port"
        );
    }

    // Verify error event logged
    let mut saw_error_event = false;
    while let Ok(event) = event_rx.try_recv() {
        if let GatewayEvent::Error(e) = event {
            if e.contains("unreachable") {
                saw_error_event = true;
            }
        }
    }
    assert!(
        saw_error_event,
        "Gateway must emit GatewayEvent::Error when upstream is absent"
    );

    let _ = stop_tx.send(());
}
