use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use pocketbridge_core::protocol::{
    read_envelope, write_envelope, AgentRole, Envelope, HeartbeatPayload, MessageKind,
    ResultChunkPayload, ResultManifestPayload, RpcControlRequestPayload, RpcControlResponsePayload,
    RpcTunnelClosePayload, RpcTunnelDataPayload, RpcTunnelOpenRequestPayload,
};
use pocketbridge_core::transport::lan::encode_dns_name;
use pocketbridge_core::{
    generate_nonce_hex, handshake_and_authenticate_host, AuthOptions, LanTransport,
    PairedDevicesStore, PairingUri, PocketBridgeError, RemoteJobClient, RuntimeProvisioner,
    StreamMux, TransportKind, TransportPreference, TransportStream, UnifiedTransport,
    VerificationMode, WorkerAuthState, POCKETBRIDGE_SERVICE_TYPE,
};

#[test]
fn test_pairing_uri_parse_and_roundtrip() {
    let raw = "pocketbridge://pair?host=192.168.1.42&port=9876&code=482910&id=worker-s25";
    let parsed = PairingUri::parse(raw).expect("valid pairing URI");
    assert_eq!(parsed.host, "192.168.1.42");
    assert_eq!(parsed.port, 9876);
    assert_eq!(parsed.code, "482910");
    assert_eq!(parsed.worker_id.as_deref(), Some("worker-s25"));
    assert_eq!(parsed.socket_addr(), "192.168.1.42:9876");

    let roundtrip = PairingUri::parse(&parsed.to_uri_string()).unwrap();
    assert_eq!(roundtrip, parsed);

    assert!(PairingUri::parse("https://example.com").is_err());
    assert!(PairingUri::parse("pocketbridge://pair?host=10.0.0.1").is_err());
    assert!(PairingUri::parse("pocketbridge://pair?host=10.0.0.1&port=0&code=123456").is_err());
}

#[tokio::test]
async fn test_mutual_pairing_auth_and_paired_token_reconnect() {
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired_devices.json");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let worker_state = Arc::new(Mutex::new(
        WorkerAuthState::new("worker-s25-test").with_code("739204"),
    ));
    let worker_state_srv = Arc::clone(&worker_state);

    let srv_handle = tokio::spawn(async move {
        // Session 1: pairing_code
        {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut st = worker_state_srv.lock().await;
            let (_hello, client_id) = st
                .authenticate_stream(&mut sock, "Galaxy S25 Ultra", "1.0.0")
                .await
                .expect("Session 1 pairing_code auth must succeed");
            assert!(!client_id.is_empty());
        }
        // Session 2: paired_token reconnect
        {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut st = worker_state_srv.lock().await;
            let (_hello, client_id) = st
                .authenticate_stream(&mut sock, "Galaxy S25 Ultra", "1.0.0")
                .await
                .expect("Session 2 paired_token reconnect must succeed");
            assert!(!client_id.is_empty());
        }
    });

    // 1. Initial pairing via pairing_code
    let transport1 = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("739204")
        .with_paired_store_path(&store_path);

    let (stream1, auth1, kind1) = transport1
        .connect_and_authenticate("pocketbridge-test", "1.0.0", AgentRole::Host)
        .await
        .expect("Initial pairing must succeed");
    assert_eq!(kind1, TransportKind::Lan);
    assert!(auth1.authenticated);
    assert_eq!(auth1.worker_id, "worker-s25-test");
    assert_eq!(auth1.auth_mode_used.as_deref(), Some("pairing_code"));
    drop(stream1);

    // Check file permissions 0600 on paired_devices.json
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&store_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "paired_devices.json must have 0600 permissions"
        );
    }

    // 2. Subsequent reconnect without pairing_code using persisted paired_token
    let transport2 = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_paired_store_path(&store_path);

    let (_stream2, auth2, kind2) = transport2
        .connect_and_authenticate("pocketbridge-test", "1.0.0", AgentRole::Host)
        .await
        .expect("Paired-token reconnect must succeed");
    assert_eq!(kind2, TransportKind::Lan);
    assert!(auth2.authenticated);
    assert_eq!(auth2.auth_mode_used.as_deref(), Some("paired_token"));

    srv_handle.await.unwrap();
}

#[tokio::test]
async fn test_wrong_pairing_code_rejection_and_lockout_without_adb_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired_devices.json");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let worker_state = Arc::new(Mutex::new(
        WorkerAuthState::new("worker-lockout-test").with_code("111222"),
    ));
    let worker_state_srv = Arc::clone(&worker_state);

    let srv = tokio::spawn(async move {
        for _ in 0..6 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut st = worker_state_srv.lock().await;
            let _ = st
                .authenticate_stream(&mut sock, "Test Phone", "1.0.0")
                .await;
        }
    });

    // Even with adb_fallback=true in Auto mode, auth failure MUST NOT silently fall back to ADB.
    for attempt in 1..=5 {
        let transport = UnifiedTransport::new(port)
            .with_preference(TransportPreference::Auto)
            .with_lan_host("127.0.0.1", port)
            .with_adb_fallback(true)
            .with_pairing_code("999999")
            .with_paired_store_path(&store_path);

        let err = transport
            .connect_and_authenticate("pocketbridge-test", "1.0.0", AgentRole::Host)
            .await
            .unwrap_err();
        match err {
            PocketBridgeError::AuthenticationFailed(msg) => {
                if attempt == 5 {
                    assert!(
                        msg.contains("locked out"),
                        "5th failed attempt should trigger lockout: {msg}"
                    );
                }
            }
            other => panic!("Expected AuthenticationFailed on attempt {attempt}, got: {other:?}"),
        }
    }

    // 6th attempt even with the CORRECT code must still be locked out
    let transport_good = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("111222")
        .with_paired_store_path(&store_path);
    let locked_err = transport_good
        .connect_and_authenticate("pocketbridge-test", "1.0.0", AgentRole::Host)
        .await
        .unwrap_err();
    assert!(
        matches!(locked_err, PocketBridgeError::AuthenticationFailed(ref m) if m.contains("locked out")),
        "Expected lockout error, got: {locked_err:?}"
    );

    srv.await.unwrap();
}

#[tokio::test]
async fn test_auth_required_when_no_token_and_no_code_and_server_proof_tamper_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired_devices.json");

    // Part A: AuthRequired when neither paired_token nor pairing_code is present
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut st = WorkerAuthState::new("worker-auth-req").with_code("555666");
        let _ = st
            .authenticate_stream(&mut sock, "Test Phone", "1.0.0")
            .await;
    });

    let transport = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_paired_store_path(&store_path);

    let err = transport
        .connect_and_authenticate("host", "1.0", AgentRole::Host)
        .await
        .unwrap_err();
    assert!(
        matches!(err, PocketBridgeError::AuthRequired(_)),
        "Expected AuthRequired, got: {err:?}"
    );
    srv.await.unwrap();

    // Part B: Tampered server_proof must be rejected and NOT saved to paired_devices.json
    let (mut client_stream, mut server_stream) = tokio::io::duplex(8192);
    let mut store = PairedDevicesStore::load(&store_path).unwrap();
    let worker_task = tokio::spawn(async move {
        let hello = read_envelope(&mut server_stream).await.unwrap();
        assert_eq!(hello.kind, MessageKind::Hello);
        write_envelope(
            &mut server_stream,
            &Envelope::hello_with_ids(
                "FakeWorker",
                "1.0",
                AgentRole::Worker,
                None,
                Some("w1".into()),
                true,
            ),
        )
        .await
        .unwrap();
        let nonce = generate_nonce_hex();
        write_envelope(
            &mut server_stream,
            &Envelope::auth_challenge(pocketbridge_core::AuthChallengePayload {
                nonce: nonce.clone(),
                worker_id: "w1".into(),
                auth_methods: vec!["pairing_code".into()],
                pairing_required: true,
                locked_out_secs: 0,
            }),
        )
        .await
        .unwrap();
        let _proof = read_envelope(&mut server_stream).await.unwrap();
        // Send forged server_proof!
        write_envelope(
            &mut server_stream,
            &Envelope::auth_result(pocketbridge_core::AuthResultPayload {
                authenticated: true,
                worker_id: "w1".into(),
                server_proof: "00".repeat(32),
                error: None,
                locked_out_secs: 0,
            }),
        )
        .await
        .unwrap();
    });

    let res = handshake_and_authenticate_host(
        &mut client_stream,
        "host",
        "1.0",
        &mut store,
        AuthOptions {
            pairing_code: Some("123456"),
            require_auth: true,
            ..Default::default()
        },
    )
    .await;
    assert!(
        matches!(res, Err(PocketBridgeError::AuthenticationFailed(ref m)) if m.contains("server_proof")),
        "Expected server_proof failure, got: {res:?}"
    );
    assert!(store.get_worker("w1").is_none());
    worker_task.await.unwrap();
}

#[tokio::test]
async fn test_code_rotation_grace_window_and_test_only_require_auth_opt_out() {
    // Verify 15s grace window genuinely accepts previous code in WorkerAuthState::authenticate_stream
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired.json");
    let mut store = PairedDevicesStore::load(&store_path).unwrap();

    let mut state = WorkerAuthState::new("w-grace").with_code("111111");
    let mut new_code = state.rotate_code().to_string();
    while new_code == "111111" {
        new_code = state.rotate_code().to_string();
    }
    assert_eq!(
        state.previous_code.as_ref().map(|(c, _)| c.as_str()),
        Some("111111")
    );

    let (mut client_stream, mut server_stream) = tokio::io::duplex(8192);
    let srv_task = tokio::spawn(async move {
        let res = state
            .authenticate_stream(&mut server_stream, "GraceWorker", "1.0")
            .await;
        (res, state)
    });

    let info = handshake_and_authenticate_host(
        &mut client_stream,
        "host",
        "1.0",
        &mut store,
        AuthOptions {
            pairing_code: Some("111111"),
            require_auth: true,
            ..Default::default()
        },
    )
    .await
    .expect("previous_code must be accepted within the 15s grace window");

    assert!(info.authenticated);
    assert_eq!(info.worker_id, "w-grace");
    assert_eq!(info.auth_mode_used.as_deref(), Some("pairing_code"));
    assert!(store.get_worker("w-grace").is_some());

    let (srv_res, state_after) = srv_task.await.unwrap();
    assert!(srv_res.is_ok());
    assert!(
        state_after.previous_code.is_none(),
        "previous_code should be cleared once used"
    );

    // Verify expired grace window rejects previous_code
    let mut expired_state = WorkerAuthState::new("w-grace-expired").with_code("222222");
    expired_state.grace_window = Duration::from_secs(0);
    let mut rotated = expired_state.rotate_code().to_string();
    while rotated == "222222" {
        rotated = expired_state.rotate_code().to_string();
    }
    let (mut c_exp, mut s_exp) = tokio::io::duplex(8192);
    let exp_srv = tokio::spawn(async move {
        expired_state
            .authenticate_stream(&mut s_exp, "GraceWorker", "1.0")
            .await
    });
    let mut exp_store = PairedDevicesStore::load(temp.path().join("paired_exp.json")).unwrap();
    let exp_err = handshake_and_authenticate_host(
        &mut c_exp,
        "host",
        "1.0",
        &mut exp_store,
        AuthOptions {
            pairing_code: Some("222222"),
            require_auth: true,
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        exp_err,
        PocketBridgeError::AuthenticationFailed(_)
    ));
    assert!(exp_srv.await.unwrap().is_err());

    // Verify require_auth = false allows unauthenticated mock worker, while require_auth = true rejects it
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _h = read_envelope(&mut sock).await.unwrap();
            let legacy_hello = Envelope::hello_with_ids(
                "MockWorker",
                "1.0",
                AgentRole::Worker,
                None,
                Some("mock-1".into()),
                false,
            );
            write_envelope(&mut sock, &legacy_hello).await.unwrap();
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired.json");

    // Default (require_auth = true) rejects legacy/unauthenticated worker
    let strict_transport = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_paired_store_path(&store_path);
    assert!(strict_transport.require_auth());
    let strict_err = strict_transport
        .connect_and_authenticate("host", "1.0", AgentRole::Host)
        .await
        .unwrap_err();
    assert!(matches!(
        strict_err,
        PocketBridgeError::AuthenticationFailed(_)
    ));

    // Explicit test-only require_auth = false succeeds
    let mock_transport = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_require_auth(false)
        .with_paired_store_path(&store_path);
    let (_s, info, _) = mock_transport
        .connect_and_authenticate("host", "1.0", AgentRole::Host)
        .await
        .expect("opt-in require_auth=false succeeds on mock worker");
    assert!(!info.authenticated);

    srv.await.unwrap();
}

fn build_synthetic_mdns_response(
    instance: &str,
    hostname: &str,
    ip: Ipv4Addr,
    port: u16,
    worker_id: &str,
) -> Vec<u8> {
    let mut pkt = Vec::new();
    // Header: ID=0, Flags=0x8400 (Response + Authoritative), QD=0, AN=4, NS=0, AR=0
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0x8400u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&4u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());

    let full_instance = format!("{instance}.{POCKETBRIDGE_SERVICE_TYPE}");

    // 1. PTR record: _pocketbridge._tcp.local -> <instance>._pocketbridge._tcp.local
    encode_dns_name(POCKETBRIDGE_SERVICE_TYPE, &mut pkt);
    pkt.extend_from_slice(&12u16.to_be_bytes()); // PTR
    pkt.extend_from_slice(&1u16.to_be_bytes()); // IN
    pkt.extend_from_slice(&120u32.to_be_bytes());
    let mut ptr_rdata = Vec::new();
    encode_dns_name(&full_instance, &mut ptr_rdata);
    pkt.extend_from_slice(&(ptr_rdata.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&ptr_rdata);

    // 2. SRV record
    encode_dns_name(&full_instance, &mut pkt);
    pkt.extend_from_slice(&33u16.to_be_bytes()); // SRV
    pkt.extend_from_slice(&1u16.to_be_bytes());
    pkt.extend_from_slice(&120u32.to_be_bytes());
    let mut srv_rdata = Vec::new();
    srv_rdata.extend_from_slice(&0u16.to_be_bytes()); // priority
    srv_rdata.extend_from_slice(&0u16.to_be_bytes()); // weight
    srv_rdata.extend_from_slice(&port.to_be_bytes());
    encode_dns_name(hostname, &mut srv_rdata);
    pkt.extend_from_slice(&(srv_rdata.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&srv_rdata);

    // 3. TXT record
    encode_dns_name(&full_instance, &mut pkt);
    pkt.extend_from_slice(&16u16.to_be_bytes()); // TXT
    pkt.extend_from_slice(&1u16.to_be_bytes());
    pkt.extend_from_slice(&120u32.to_be_bytes());
    let entries = [
        "name=GalaxyS25".to_string(),
        "version=1.0.0".to_string(),
        format!("worker_id={worker_id}"),
        "auth=1".to_string(),
    ];
    let mut txt_rdata = Vec::new();
    for e in entries {
        txt_rdata.push(e.len() as u8);
        txt_rdata.extend_from_slice(e.as_bytes());
    }
    pkt.extend_from_slice(&(txt_rdata.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&txt_rdata);

    // 4. A record
    encode_dns_name(hostname, &mut pkt);
    pkt.extend_from_slice(&1u16.to_be_bytes()); // A
    pkt.extend_from_slice(&1u16.to_be_bytes());
    pkt.extend_from_slice(&120u32.to_be_bytes());
    pkt.extend_from_slice(&4u16.to_be_bytes());
    pkt.extend_from_slice(&ip.octets());

    pkt
}

#[tokio::test]
async fn test_lan_mdns_discovery_and_tcp_handshake() {
    let mdns_responder = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mdns_addr = mdns_responder.local_addr().unwrap();

    let tcp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tcp_port = tcp_listener.local_addr().unwrap().port();

    let resp_pkt = build_synthetic_mdns_response(
        "GalaxyS25",
        "galaxys25.local",
        Ipv4Addr::LOCALHOST,
        tcp_port,
        "worker-mdns-1",
    );

    let udp_task = std::thread::spawn(move || {
        let mut buf = [0u8; 1024];
        mdns_responder
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        if let Ok((_n, peer)) = mdns_responder.recv_from(&mut buf) {
            let _ = mdns_responder.send_to(&resp_pkt, peer);
        }
    });

    let discovered = LanTransport::discover_on_target(mdns_addr, Duration::from_millis(600))
        .await
        .expect("mDNS discovery must succeed");
    udp_task.join().unwrap();

    assert_eq!(discovered.len(), 1);
    let dev = &discovered[0];
    assert_eq!(dev.host, "127.0.0.1");
    assert_eq!(dev.port, tcp_port);
    assert_eq!(dev.worker_id.as_deref(), Some("worker-mdns-1"));
    assert_eq!(dev.device_name.as_deref(), Some("GalaxyS25"));
    assert!(dev.auth_required);

    // Connect via LanTransport + complete authenticated handshake
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired_devices.json");
    let srv_task = tokio::spawn(async move {
        let (mut sock, _) = tcp_listener.accept().await.unwrap();
        let mut st = WorkerAuthState::new("worker-mdns-1").with_code("246810");
        st.authenticate_stream(&mut sock, "GalaxyS25", "1.0.0")
            .await
            .unwrap();
    });

    let transport = UnifiedTransport::new(dev.port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host(&dev.host, dev.port)
        .with_pairing_code("246810")
        .with_paired_store_path(&store_path);
    let (_s, info, kind) = transport
        .connect_and_authenticate("host", "1.0.0", AgentRole::Host)
        .await
        .unwrap();
    assert_eq!(kind, TransportKind::Lan);
    assert_eq!(info.worker_id, "worker-mdns-1");
    srv_task.await.unwrap();
}

#[tokio::test]
async fn test_local_rpc_tunnel_roundtrip_and_stream_mux_concurrency() {
    // 1. Spawn a real on-device mock echo TCP backend representing ggml-rpc-server on 127.0.0.1:0
    let rpc_backend_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rpc_backend_port = rpc_backend_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = rpc_backend_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 8192];
                while let Ok(n) = s.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    if s.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    let _ = s.flush().await;
                }
            });
        }
    });

    // 2. Spawn an authenticated worker endpoint handling RPC_CONTROL, HEARTBEAT, and RPC_TUNNEL_*
    let worker_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let worker_port = worker_listener.local_addr().unwrap().port();

    let worker_task = tokio::spawn(async move {
        let (mut sock, _) = worker_listener.accept().await.unwrap();
        let mut st = WorkerAuthState::new("worker-tunnel-1").with_code("333444");
        st.authenticate_stream(&mut sock, "GalaxyS25", "1.0.0")
            .await
            .unwrap();

        let (mut r, mut w) = tokio::io::split(sock);
        let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Envelope>(256);
        let writer = tokio::spawn(async move {
            while let Some(env) = out_rx.recv().await {
                if write_envelope(&mut w, &env).await.is_err() {
                    break;
                }
            }
        });

        let tunnels: Arc<Mutex<HashMap<String, tokio::sync::mpsc::Sender<Vec<u8>>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        while let Ok(env) = read_envelope(&mut r).await {
            match env.kind {
                MessageKind::Heartbeat => {
                    let reply = Envelope::heartbeat(HeartbeatPayload {
                        uptime_ms: 42_000,
                        cpu_usage_percent: Some(15.0),
                        memory_used_bytes: Some(2 * 1024 * 1024 * 1024),
                        memory_total_bytes: Some(12 * 1024 * 1024 * 1024),
                        temperature_celsius: Some(33.5),
                        battery_percent: Some(88),
                        battery_charging: Some(true),
                        thermal_status: Some("nominal".into()),
                    });
                    let _ = out_tx.send(reply).await;
                }
                MessageKind::RpcControl => {
                    let req: RpcControlRequestPayload =
                        serde_json::from_value(env.payload).unwrap();
                    let status = if req.action == "stop" {
                        "stopped"
                    } else {
                        "running"
                    };
                    let reply = Envelope::rpc_control_response(RpcControlResponsePayload {
                        status: status.into(),
                        port: rpc_backend_port,
                        available_mem_bytes: 9 * 1024 * 1024 * 1024,
                        error: None,
                    });
                    let _ = out_tx.send(reply).await;
                }
                MessageKind::RpcTunnelOpen => {
                    let req: RpcTunnelOpenRequestPayload =
                        serde_json::from_value(env.payload).unwrap();
                    let tid = req.tunnel_id.clone();
                    match tokio::net::TcpStream::connect(("127.0.0.1", req.target_port)).await {
                        Ok(target_stream) => {
                            let (mut tr, mut tw) = tokio::io::split(target_stream);
                            let (tx_to_target, mut rx_from_mux) =
                                tokio::sync::mpsc::channel::<Vec<u8>>(128);
                            tunnels.lock().await.insert(tid.clone(), tx_to_target);

                            let out_tx_r = out_tx.clone();
                            let tid_r = tid.clone();
                            tokio::spawn(async move {
                                let mut buf = vec![0u8; 32 * 1024];
                                loop {
                                    match tr.read(&mut buf).await {
                                        Ok(0) | Err(_) => {
                                            let _ = out_tx_r
                                                .send(Envelope::rpc_tunnel_close(&tid_r, None))
                                                .await;
                                            break;
                                        }
                                        Ok(n) => {
                                            let b64 = base64::engine::general_purpose::STANDARD
                                                .encode(&buf[..n]);
                                            if out_tx_r
                                                .send(Envelope::rpc_tunnel_data(&tid_r, b64))
                                                .await
                                                .is_err()
                                            {
                                                break;
                                            }
                                        }
                                    }
                                }
                            });
                            tokio::spawn(async move {
                                while let Some(bytes) = rx_from_mux.recv().await {
                                    if tw.write_all(&bytes).await.is_err() {
                                        break;
                                    }
                                    let _ = tw.flush().await;
                                }
                            });

                            let _ = out_tx
                                .send(Envelope::rpc_tunnel_open_response(tid, true, None))
                                .await;
                        }
                        Err(e) => {
                            let _ = out_tx
                                .send(Envelope::rpc_tunnel_open_response(
                                    tid,
                                    false,
                                    Some(e.to_string()),
                                ))
                                .await;
                        }
                    }
                }
                MessageKind::RpcTunnelData => {
                    let data: RpcTunnelDataPayload = serde_json::from_value(env.payload).unwrap();
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(data.data_base64.as_bytes())
                        .unwrap();
                    if let Some(tx) = tunnels.lock().await.get(&data.tunnel_id).cloned() {
                        let _ = tx.send(bytes).await;
                    }
                }
                MessageKind::RpcTunnelClose => {
                    let close: RpcTunnelClosePayload = serde_json::from_value(env.payload).unwrap();
                    tunnels.lock().await.remove(&close.tunnel_id);
                }
                _ => {}
            }
        }
        drop(out_tx);
        let _ = writer.await;
    });

    // 3. Connect host via UnifiedTransport::connect_multiplexed
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired_devices.json");
    let transport = UnifiedTransport::new(worker_port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", worker_port)
        .with_pairing_code("333444")
        .with_paired_store_path(&store_path);

    let (mux, auth_info, kind) = transport
        .connect_multiplexed("host", "1.0.0", AgentRole::Host)
        .await
        .unwrap();
    assert_eq!(kind, TransportKind::Lan);
    assert!(auth_info.authenticated);

    // 4. Start RPC server via RPC_CONTROL and open LocalRpcTunnel
    let ctrl = mux
        .rpc_control("start", 4, rpc_backend_port, Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(ctrl.status, "running");
    assert_eq!(ctrl.port, rpc_backend_port);

    let tunnel = mux.open_rpc_tunnel(ctrl.port).await.unwrap();
    assert!(tunnel.local_port() > 0);

    // 5. Run a 128 KiB LocalRpcTunnel TCP round-trip concurrently with HEARTBEAT polling!
    let mut rpc_client = tokio::net::TcpStream::connect(tunnel.local_addr())
        .await
        .unwrap();
    let payload: Vec<u8> = (0..128 * 1024).map(|i| (i % 251) as u8).collect();
    let expected = payload.clone();

    let (mut cr, mut cw) = rpc_client.split();
    let write_fut = async move {
        cw.write_all(&payload).await.unwrap();
        cw.flush().await.unwrap();
    };
    let read_fut = async move {
        let mut got = vec![0u8; expected.len()];
        cr.read_exact(&mut got).await.unwrap();
        assert_eq!(
            got, expected,
            "LocalRpcTunnel must preserve bytes bit-for-bit"
        );
    };
    let hb_fut = async {
        for i in 0..3 {
            let hb = mux
                .request_heartbeat(i * 1000, Duration::from_secs(3))
                .await
                .unwrap();
            assert_eq!(hb.battery_percent, Some(88));
        }
    };

    tokio::join!(write_fut, read_fut, hb_fut);

    let stop_ctrl = mux
        .rpc_control("stop", 0, rpc_backend_port, Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(stop_ctrl.status, "stopped");

    drop(tunnel);
    mux.shutdown();
    let _ = tokio::time::timeout(Duration::from_secs(2), worker_task).await;
}

#[tokio::test]
async fn test_verification_mode_semantic_structural_and_result_chunks() {
    let raw_bytes = b"encoded-h264-bitstream-payload-v1".to_vec();
    let mut hasher = Sha256::new();
    hasher.update(&raw_bytes);
    let expected_sha = format!("{:x}", hasher.finalize());

    // Case 1: Valid SemanticStructural + RESULT_CHUNK matching output_sha256
    {
        let (mut client, mut server) = tokio::io::duplex(16384);
        let bytes_srv = raw_bytes.clone();
        let sha_srv = expected_sha.clone();
        tokio::spawn(async move {
            let submit = read_envelope(&mut server).await.unwrap();
            let job_id = submit.payload["job_id"].as_str().unwrap().to_string();
            write_envelope(&mut server, &Envelope::job_accepted(&job_id, "att-1", 1))
                .await
                .unwrap();
            write_envelope(&mut server, &Envelope::job_started(&job_id, 2))
                .await
                .unwrap();
            write_envelope(
                &mut server,
                &Envelope::result_chunk(ResultChunkPayload {
                    job_id: job_id.clone(),
                    chunk_index: 0,
                    total_chunks: 1,
                    data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes_srv),
                    sha256: Some(sha_srv.clone()),
                }),
            )
            .await
            .unwrap();
            write_envelope(
                &mut server,
                &Envelope::result_manifest(ResultManifestPayload {
                    job_id,
                    adapter_id: "media_ffmpeg.v1".into(),
                    status: "succeeded".into(),
                    output_size_bytes: bytes_srv.len(),
                    output_sha256: sha_srv,
                    compute_duration_ms: 120,
                    records_processed: 30,
                    metadata: serde_json::json!({
                        "codec": "h264",
                        "frames_encoded": 30,
                        "encoded_bytes": bytes_srv.len(),
                    }),
                }),
            )
            .await
            .unwrap();
        });

        let out = RemoteJobClient::execute_generic_adapter_job_full(
            &mut client,
            "media_ffmpeg.v1",
            &serde_json::json!({"frame_count": 30}),
            Some("different-host-x264-sha256"),
            Some(150.0),
            VerificationMode::SemanticStructural,
            |_, _| {},
            None,
        )
        .await
        .unwrap();

        assert_eq!(out.execution.state, pocketbridge_core::JobState::Succeeded);
        assert!(out.execution.outputs_match);
        assert_eq!(out.output_bytes, raw_bytes);
        assert_eq!(out.manifest.records_processed, 30);
    }

    // Case 2: SemanticStructural rejects empty metadata {}
    let bad_manifest = ResultManifestPayload {
        job_id: "j2".into(),
        adapter_id: "media_ffmpeg.v1".into(),
        status: "succeeded".into(),
        output_size_bytes: raw_bytes.len(),
        output_sha256: expected_sha.clone(),
        compute_duration_ms: 10,
        records_processed: 10,
        metadata: serde_json::json!({}),
    };
    let err = RemoteJobClient::verify_manifest(
        VerificationMode::SemanticStructural,
        None,
        &bad_manifest,
        &raw_bytes,
    )
    .unwrap_err();
    assert!(err.contains("metadata"));

    // Case 3: SemanticStructural rejects tampered RESULT_CHUNK bytes
    let tampered = b"corrupted-bytes";
    let valid_manifest = ResultManifestPayload {
        job_id: "j3".into(),
        adapter_id: "media_ffmpeg.v1".into(),
        status: "succeeded".into(),
        output_size_bytes: raw_bytes.len(),
        output_sha256: expected_sha,
        compute_duration_ms: 10,
        records_processed: 10,
        metadata: serde_json::json!({"codec": "h264"}),
    };
    let chunk_err = RemoteJobClient::verify_manifest(
        VerificationMode::SemanticStructural,
        None,
        &valid_manifest,
        tampered,
    )
    .unwrap_err();
    assert!(chunk_err.contains("RESULT_CHUNK SHA-256 mismatch"));
}

#[test]
fn test_runtime_provisioner_tar_extract_and_plugin_assets() {
    let temp = tempfile::tempdir().unwrap();
    let prov = RuntimeProvisioner::with_base_dir(temp.path());

    // 1. Create a real .tar.gz archive containing a dummy executable `llama-cli`
    let archive_path = temp.path().join("llama-test.tar.gz");
    {
        let tar_gz = std::fs::File::create(&archive_path).unwrap();
        let enc = flate2::write::GzEncoder::new(tar_gz, flate2::Compression::default());
        let mut builder = tar::Builder::new(enc);
        let content = b"#!/bin/sh\necho 'usage: llama-cli --rpc host:port'\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "bin/llama-cli", &content[..])
            .unwrap();
        let enc = builder.into_inner().unwrap();
        enc.finish().unwrap();
    }

    let archive_sha = RuntimeProvisioner::sha256_file(&archive_path).unwrap();
    RuntimeProvisioner::verify_sha256(&archive_path, &archive_sha).unwrap();
    assert!(RuntimeProvisioner::verify_sha256(&archive_path, &"0".repeat(64)).is_err());

    let extracted = RuntimeProvisioner::extract_tar_gz(&archive_path, &prov.bin_dir()).unwrap();
    assert_eq!(extracted.len(), 1);
    assert_eq!(
        prov.resolve_llama_cli(),
        Some(prov.bin_dir().join("llama-cli"))
    );

    // 2. Test bundled plugin asset extraction
    let src_plugins = temp.path().join("bundled_plugins");
    std::fs::create_dir_all(src_plugins.join("image-batch")).unwrap();
    let mut mf = std::fs::File::create(src_plugins.join("image-batch/manifest.json")).unwrap();
    mf.write_all(br#"{"id":"image-batch"}"#).unwrap();
    let mut pb = std::fs::File::create(src_plugins.join("image-batch/payload.bin")).unwrap();
    pb.write_all(b"LUT_DATA").unwrap();

    let plugins = prov.extract_bundled_plugins(Some(&src_plugins)).unwrap();
    assert_eq!(plugins, vec!["image-batch"]);
    assert!(prov.plugins_dir().join("image-batch/payload.bin").is_file());

    // 3. Test default config creation
    let cfg = prov.ensure_default_config().unwrap();
    assert!(cfg.is_file());

    // Unused imports sanity check
    let _ = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let _ = TransportStream::is_lan;
    let _ = StreamMux::is_alive;
}
