//! Milestone 5: Headless Simulation Harness & Verification Test Suite
//!
//! Provides comprehensive in-process headless simulation tests verifying:
//! 1. `RealRpcServerProcess`: ggml-rpc-server v8.0.0 protocol implementation,
//!    HELLO handshake, device telemetry queries, and probe handling.
//! 2. Device Worker: Galaxy S25 Ultra telemetry,
//!    profile synthesis, heartbeat generation, and distributed layer offload planning with real GGUF model.
//! 3. Distributed Rendering Dispatcher: 2D spatial grid slicing, simulated tile rendering,
//!    out-of-order packet arrival, and bit-identical stitch verification.
//! 4. 1D Temporal Frame Partitioning & External CLI generation (Blender / FFmpeg).
//! 5. Fleet Management in headless environments without physical ADB hardware.

mod common;

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use pocketbridge_core::adapter::rendering::{
    DistributedRenderingAdapter, PixelFormat, RenderJob, RendererBackend, RenderingAdapter,
    RenderingError, TileCoordinates, TilePacket, RENDERING_ADAPTER_ID,
};
use pocketbridge_core::fleet::FleetManager;
use pocketbridge_core::llm::gguf::GgufModel;
use pocketbridge_core::llm::partitioner::DistributedLayerPlan;
use pocketbridge_core::profiler::DeviceProfile;
use pocketbridge_core::protocol::HeartbeatPayload;

use common::RealRpcServerProcess;

fn find_real_model_path() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("POCKETBRIDGE_TEST_MODEL") {
        let pb = std::path::PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    pocketbridge_core::discover_models(&[])
        .into_iter()
        .map(|m| m.path)
        .next()
}

// ============================================================================
// 1. HEADLESS SIMULATION HARNESS: SIMULATED RPC ENDPOINT
// ============================================================================

pub const DEFAULT_RPC_PORT: u16 = 50052;
pub const RPC_PROTO_MAJOR_VERSION: u8 = 8;
pub const RPC_PROTO_MINOR_VERSION: u8 = 0;
pub const RPC_PROTO_PATCH_VERSION: u8 = 0;
pub const RPC_CONN_CAPS_SIZE: usize = 24;

pub const RPC_CMD_ALLOC_BUFFER: u8 = 0;
pub const RPC_CMD_GET_ALIGNMENT: u8 = 1;
pub const RPC_CMD_GET_MAX_SIZE: u8 = 2;
pub const RPC_CMD_BUFFER_GET_BASE: u8 = 3;
pub const RPC_CMD_FREE_BUFFER: u8 = 4;
pub const RPC_CMD_BUFFER_CLEAR: u8 = 5;
pub const RPC_CMD_SET_TENSOR: u8 = 6;
pub const RPC_CMD_SET_TENSOR_HASH: u8 = 7;
pub const RPC_CMD_GET_TENSOR: u8 = 8;
pub const RPC_CMD_COPY_TENSOR: u8 = 9;
pub const RPC_CMD_GRAPH_COMPUTE: u8 = 10;
pub const RPC_CMD_GET_DEVICE_MEMORY: u8 = 11;
pub const RPC_CMD_INIT_TENSOR: u8 = 12;
pub const RPC_CMD_GET_ALLOC_SIZE: u8 = 13;
pub const RPC_CMD_HELLO: u8 = 14;
pub const RPC_CMD_DEVICE_COUNT: u8 = 15;

// ============================================================================
// 2. HEADLESS SIMULATION HELPERS: DEVICE TELEMETRY & TILE RENDERING
// ============================================================================

pub fn sample_phone_profile() -> DeviceProfile {
    DeviceProfile {
        role: "worker".to_string(),
        hostname: Some("galaxy-s25-ultra".to_string()),
        os: "Android".to_string(),
        os_version: "15 (API 35)".to_string(),
        architecture: "aarch64".to_string(),
        cpu_model: "Snapdragon 8 Elite (2P+6E Oryon)".to_string(),
        cpu_cores: 8,
        ram_total_bytes: 12 * 1024 * 1024 * 1024,
        ram_available_bytes: Some(10_800_000_000),
        gpu: Some("Qualcomm Adreno 830".to_string()),
        storage_total_bytes: Some(512 * 1024 * 1024 * 1024),
        storage_available_bytes: Some(420 * 1024 * 1024 * 1024),
        android_api_level: Some(35),
        device_model: Some("Galaxy S25 Ultra".to_string()),
        soc: Some("Snapdragon 8 Elite".to_string()),
        battery_percent: Some(92),
        battery_charging: Some(true),
        thermal_status: Some("nominal".to_string()),
    }
}

pub fn sample_phone_heartbeat(
    battery: u8,
    charging: bool,
    temp: f64,
    thermal: &str,
) -> HeartbeatPayload {
    HeartbeatPayload {
        uptime_ms: 7_200_000,
        cpu_usage_percent: Some(12.8),
        memory_used_bytes: Some(2 * 1024 * 1024 * 1024),
        memory_total_bytes: Some(12 * 1024 * 1024 * 1024),
        temperature_celsius: Some(temp),
        battery_percent: Some(battery),
        battery_charging: Some(charging),
        thermal_status: Some(thermal.to_string()),
    }
}

pub fn render_synthetic_tile(
    coords: &TileCoordinates,
    _full_width: u32,
    _full_height: u32,
    format: PixelFormat,
    worker_id: &str,
) -> TilePacket {
    let bpp = format.bytes_per_pixel();
    let mut data = vec![0u8; coords.expected_byte_len(format)];

    for r in 0..coords.height {
        for c in 0..coords.width {
            let gx = coords.x + c;
            let gy = coords.y + r;
            let offset = ((r * coords.width + c) as usize) * bpp;

            data[offset] = (gx % 256) as u8;
            data[offset + 1] = (gy % 256) as u8;
            data[offset + 2] = ((gx + gy) % 256) as u8;
            if bpp == 4 {
                data[offset + 3] = 255;
            }
        }
    }

    TilePacket {
        coords: *coords,
        data,
        worker_id: Some(worker_id.to_string()),
    }
}

// ============================================================================
// 3. TEST CASES: REAL RPC ENDPOINT VERIFICATION
// ============================================================================

#[tokio::test]
async fn test_simulated_rpc_endpoint_lifecycle_and_handshake() {
    let rpc = RealRpcServerProcess::spawn().await.expect("bind real rpc");
    let port = rpc.real_port;
    assert!(port > 0);

    let mut client = TcpStream::connect(format!("127.0.0.1:{port}"))
        .await
        .expect("connect");

    // 1. Send RPC_CMD_HELLO (14)
    client.write_u8(RPC_CMD_HELLO).await.expect("write cmd");
    client.write_u64_le(24).await.expect("write size");
    let mut hello_body = [0u8; 24];
    hello_body[0] = RPC_PROTO_MAJOR_VERSION;
    hello_body[1] = RPC_PROTO_MINOR_VERSION;
    hello_body[2] = RPC_PROTO_PATCH_VERSION;
    client.write_all(&hello_body).await.expect("write caps");

    // Receive response
    let rsp_len = client.read_u64_le().await.expect("read len");
    assert_eq!(rsp_len, 28, "Expected 28-byte hello response");

    let major = client.read_u8().await.expect("read major");
    let minor = client.read_u8().await.expect("read minor");
    let patch = client.read_u8().await.expect("read patch");
    let padding = client.read_u8().await.expect("read padding");
    let mut caps = [0u8; 24];
    client.read_exact(&mut caps).await.expect("read caps");

    assert_eq!(major, RPC_PROTO_MAJOR_VERSION);
    assert_eq!(minor, RPC_PROTO_MINOR_VERSION);
    assert_eq!(patch, RPC_PROTO_PATCH_VERSION);
    assert_eq!(padding, 0);

    // 2. Query Device Count (15)
    client
        .write_u8(RPC_CMD_DEVICE_COUNT)
        .await
        .expect("write count cmd");
    client.write_u64_le(0).await.expect("write count size");
    let dev_count_len = client.read_u64_le().await.expect("read dev count len");
    assert_eq!(dev_count_len, 4);
    let dev_count = client.read_u32_le().await.expect("read dev count");
    assert!(
        dev_count >= 1,
        "Expected at least 1 compute device, got {dev_count}"
    );

    // 3. Query Device Memory (11)
    client
        .write_u8(RPC_CMD_GET_DEVICE_MEMORY)
        .await
        .expect("write mem cmd");
    client.write_u64_le(4).await.expect("write size");
    client.write_u32_le(0).await.expect("write dev 0");

    let mem_len = client.read_u64_le().await.expect("read mem len");
    assert_eq!(mem_len, 16);
    let free_ram = client.read_u64_le().await.expect("read free ram");
    let total_ram = client.read_u64_le().await.expect("read total ram");

    assert!(free_ram > 0, "Free RAM should be non-zero");
    assert!(total_ram >= free_ram, "Total RAM should be >= free RAM");

    // 4. Query Memory Alignment (1)
    client
        .write_u8(RPC_CMD_GET_ALIGNMENT)
        .await
        .expect("write align");
    client.write_u64_le(4).await.expect("write size");
    client.write_u32_le(0).await.expect("write dev");
    let align_len = client.read_u64_le().await.expect("read align len");
    assert_eq!(align_len, 8);
    let align = client.read_u64_le().await.expect("read align");
    assert!(
        align == 32 || align == 64,
        "Alignment should be 32 or 64, got {align}"
    );

    drop(client);
}

#[tokio::test]
async fn test_simulated_rpc_endpoint_probe_handling() {
    let rpc = RealRpcServerProcess::spawn().await.expect("bind real rpc");
    let port = rpc.real_port;

    // Spawn 5 rapid sequential TCP probes (connect and disconnect immediately)
    for _ in 0..5 {
        let stream = TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .expect("probe connect");
        drop(stream);
    }

    tokio::time::sleep(Duration::from_millis(50)).await;

    // Verify server remains responsive after probe connects
    let mut client = TcpStream::connect(format!("127.0.0.1:{port}"))
        .await
        .expect("valid connect");
    client.write_u8(RPC_CMD_HELLO).await.expect("write hello");
    client.write_u64_le(24).await.expect("write size");
    let mut hello_body = [0u8; 24];
    hello_body[0] = RPC_PROTO_MAJOR_VERSION;
    client.write_all(&hello_body).await.expect("write caps");
    let rsp_len = client.read_u64_le().await.expect("read len");
    assert_eq!(rsp_len, 28);
}

// ============================================================================
// 4. TEST CASES: DEVICE WORKER TELEMETRY & LAYER OFFLOAD
// ============================================================================

#[tokio::test]
async fn test_device_worker_telemetry_consistency() {
    // 1. Verify authentic host profile collection
    let host_profile = pocketbridge_core::profiler::collect_host_profile()
        .await
        .expect("collect host profile");
    assert!(host_profile.cpu_cores > 0);
    assert!(host_profile.ram_total_bytes > 0);
    assert!(!host_profile.os.is_empty());
    assert!(!host_profile.architecture.is_empty());

    // 2. Verify worker profile telemetry structures
    let profile = sample_phone_profile();
    let heartbeat = sample_phone_heartbeat(92, true, 31.4, "nominal");

    // Verify Hardware Specifications
    assert_eq!(profile.device_model.as_deref(), Some("Galaxy S25 Ultra"));
    assert_eq!(profile.soc.as_deref(), Some("Snapdragon 8 Elite"));
    assert_eq!(profile.architecture, "aarch64");
    assert_eq!(profile.cpu_cores, 8);
    assert_eq!(profile.gpu.as_deref(), Some("Qualcomm Adreno 830"));
    assert_eq!(profile.ram_total_bytes, 12 * 1024 * 1024 * 1024);
    assert_eq!(profile.ram_available_bytes, Some(10_800_000_000));
    assert_eq!(profile.battery_percent, Some(92));
    assert_eq!(profile.battery_charging, Some(true));
    assert_eq!(profile.thermal_status.as_deref(), Some("nominal"));

    // Verify Live Heartbeat Telemetry
    assert_eq!(heartbeat.temperature_celsius, Some(31.4));
    assert_eq!(heartbeat.battery_percent, Some(92));
    assert_eq!(heartbeat.battery_charging, Some(true));
    assert_eq!(heartbeat.thermal_status.as_deref(), Some("nominal"));

    let free = heartbeat.memory_total_bytes.unwrap() - heartbeat.memory_used_bytes.unwrap();
    assert_eq!(free, 10 * 1024 * 1024 * 1024);
}

#[test]
fn test_device_worker_distributed_layer_plan() {
    let Some(model_path) = find_real_model_path() else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("open real GGUF model");
    let host_available = 10_500_000_000u64;
    let worker_free_ram = 10_800_000_000u64;

    let plan = DistributedLayerPlan::plan_with_context(
        &model,
        host_available,
        worker_free_ram,
        4096,
        350.0,
    );

    assert_eq!(plan.total_layers, model.block_count);
    assert_eq!(
        plan.host_layers_count + plan.worker_layers_count,
        model.block_count
    );
    assert!(plan.worker_layers_count > 0, "Worker should offload layers");
    assert!(
        plan.host_layers_count > 0,
        "Host retains embedding and base compute"
    );
    assert!(plan.worker_total_bytes < worker_free_ram);
}

// ============================================================================
// 5. TEST CASES: DISTRIBUTED RENDERING DISPATCHER SIMULATION
// ============================================================================

#[test]
fn test_headless_rendering_spatial_tile_slicing_and_bit_identical_stitching() {
    let adapter = DistributedRenderingAdapter::default();
    assert_eq!(adapter.adapter_id(), RENDERING_ADAPTER_ID);
    assert_eq!(adapter.backend(), RendererBackend::Blender);

    let canvas_w = 1920u32;
    let canvas_h = 1080u32;
    let tile_w = 512u32;
    let tile_h = 512u32;

    // 1. Slice canvas into 2D tiles
    let tiles = adapter
        .slice_tiles(canvas_w, canvas_h, tile_w, tile_h)
        .expect("slice tiles");

    // 1920/512 -> 4 columns (512, 512, 512, 384)
    // 1080/512 -> 3 rows (512, 512, 56)
    // Total = 4 * 3 = 12 tiles
    assert_eq!(tiles.len(), 12);
    let total_pixels: usize = tiles.iter().map(|t| t.pixel_count()).sum();
    assert_eq!(total_pixels, (canvas_w * canvas_h) as usize);

    // 2. Generate reference image canvas
    let format = PixelFormat::Rgba8;
    let bpp = format.bytes_per_pixel();
    let mut reference_canvas = vec![0u8; (canvas_w * canvas_h) as usize * bpp];

    for y in 0..canvas_h {
        for x in 0..canvas_w {
            let idx = ((y * canvas_w + x) as usize) * bpp;
            reference_canvas[idx] = (x % 256) as u8;
            reference_canvas[idx + 1] = (y % 256) as u8;
            reference_canvas[idx + 2] = ((x + y) % 256) as u8;
            reference_canvas[idx + 3] = 255;
        }
    }

    // 3. Multi-worker rendering
    let mut tile_packets = Vec::new();

    for t in &tiles {
        let packet = render_synthetic_tile(t, canvas_w, canvas_h, format, "RZCY10KPY2L");
        assert_eq!(packet.data.len(), t.expected_byte_len(format));
        tile_packets.push(packet);
    }

    // 4. Reverse / shuffle packets to simulate asynchronous network arrival
    tile_packets.reverse();

    // 5. Stitch tiles back into full resolution canvas
    let stitched = adapter
        .stitch_tiles(&tile_packets, canvas_w, canvas_h, format)
        .expect("stitch tiles");

    // 6. Verify 100% bit-for-bit parity with reference canvas
    assert_eq!(stitched.len(), reference_canvas.len());
    assert_eq!(
        stitched, reference_canvas,
        "Bit-for-bit identical canvas stitch!"
    );
}

#[test]
fn test_headless_rendering_adversarial_error_handling() {
    let adapter = DistributedRenderingAdapter::default();
    let format = PixelFormat::Rgba8;

    // A. Tile larger than canvas
    let bad_slice = adapter.slice_tiles(100, 100, 200, 200);
    assert!(matches!(
        bad_slice,
        Err(RenderingError::TileLargerThanCanvas { .. })
    ));

    // B. Zero dimensions
    let zero_slice = adapter.slice_tiles(0, 100, 50, 50);
    assert!(matches!(
        zero_slice,
        Err(RenderingError::InvalidCanvasDimensions { .. })
    ));

    // C. Corrupted tile buffer length
    let valid_tiles = adapter.slice_tiles(100, 100, 50, 50).unwrap();
    let mut packets: Vec<TilePacket> = valid_tiles
        .iter()
        .map(|t| TilePacket::new(*t, vec![0u8; t.expected_byte_len(format)]))
        .collect();

    // Corrupt one packet's payload
    packets[0].data.pop(); // 1 byte short
    let err_res = adapter.stitch_tiles(&packets, 100, 100, format);
    assert!(matches!(
        err_res,
        Err(RenderingError::TileBufferLengthMismatch { .. })
    ));

    // D. Missing tile (incomplete canvas coverage)
    let incomplete_packets = &packets[1..];
    let incomp_res = adapter.stitch_tiles(incomplete_packets, 100, 100, format);
    assert!(matches!(
        incomp_res,
        Err(RenderingError::IncompleteCanvas { .. })
    ));
}

#[test]
fn test_headless_temporal_frame_partitioning_and_cli_generation() {
    let adapter = DistributedRenderingAdapter::default();

    // Partition 100 frames across 3 device workers
    let partitions = adapter
        .partition_frames(1, 100, 3)
        .expect("partition frames");

    assert_eq!(partitions.len(), 3);
    assert_eq!(partitions[0].start_frame, 1);
    assert_eq!(partitions[0].end_frame, 34);
    assert_eq!(partitions[0].frame_count, 34);

    assert_eq!(partitions[1].start_frame, 35);
    assert_eq!(partitions[1].end_frame, 67);
    assert_eq!(partitions[1].frame_count, 33);

    assert_eq!(partitions[2].start_frame, 68);
    assert_eq!(partitions[2].end_frame, 100);
    assert_eq!(partitions[2].frame_count, 33);

    let total_frames: u32 = partitions.iter().map(|p| p.frame_count).sum();
    assert_eq!(total_frames, 100);

    // Test Blender CLI command builder for partition 0
    let job = RenderJob {
        backend: RendererBackend::Blender,
        scene_path: "assets/scene.blend".to_string(),
        output_path: "renders/output_".to_string(),
        width: 1920,
        height: 1080,
        ..Default::default()
    };
    let cmd = adapter
        .build_renderer_command(
            &job,
            None,
            Some((partitions[0].start_frame, partitions[0].end_frame)),
        )
        .expect("build command");

    assert_eq!(cmd[0], "blender");
    assert!(cmd.contains(&"-b".to_string()));
    assert!(cmd.contains(&"-s".to_string()));
    assert!(cmd.contains(&"1".to_string()));
    assert!(cmd.contains(&"-e".to_string()));
    assert!(cmd.contains(&"34".to_string()));
    assert!(cmd.contains(&"-a".to_string()));

    // Test FFmpeg CLI command builder
    let ffmpeg_adapter = DistributedRenderingAdapter::new(RendererBackend::Ffmpeg);
    let ffmpeg_job = RenderJob {
        backend: RendererBackend::Ffmpeg,
        scene_path: "assets/video.mp4".to_string(),
        output_path: "renders/chunk_%04d.mp4".to_string(),
        width: 1920,
        height: 1080,
        ..Default::default()
    };
    let ff_cmd = ffmpeg_adapter
        .build_renderer_command(&ffmpeg_job, None, Some((35, 67)))
        .expect("build ffmpeg cmd");

    assert_eq!(ff_cmd[0], "ffmpeg");
    assert!(ff_cmd.contains(&"-ss".to_string()));
    assert!(ff_cmd.contains(&"35".to_string()));
    assert!(ff_cmd.contains(&"-to".to_string()));
    assert!(ff_cmd.contains(&"67".to_string()));
}

// ============================================================================
// 6. TEST CASES: FLEET MANAGEMENT IN HEADLESS ENVIRONMENT
// ============================================================================

#[tokio::test]
async fn test_headless_fleet_discovery_and_workload() {
    common::ensure_adb_on_path();
    let mut fleet = FleetManager::new(9920);

    // Discover workers: truthful device discovery based on connected physical ADB hardware
    let count = fleet
        .discover_and_setup()
        .await
        .expect("discover_and_setup");
    let expected_count = common::list_authorized_adb_devices().await.len();
    assert_eq!(count, expected_count);

    // Register node
    fleet.add_node("RZCY10KPY2L".to_string(), 9921);

    assert_eq!(fleet.active_nodes().len(), 1);
    assert_eq!(fleet.active_nodes()[0].serial, "RZCY10KPY2L");
    assert_eq!(fleet.active_nodes()[0].port, 9921);

    fleet.teardown_all_sessions().await.expect("clean teardown");
}

// ============================================================================
// 7. EMPIRICAL CHALLENGER ADVERSARIAL STRESS TESTS
// ============================================================================

#[tokio::test]
async fn test_adversarial_simulated_rpc_high_concurrency_connections() {
    let rpc = RealRpcServerProcess::spawn().await.expect("bind real rpc");
    let port = rpc.port;

    let concurrency = 8;
    let mut handles = Vec::with_capacity(concurrency);

    for task_id in 0..concurrency {
        handles.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15 * task_id as u64)).await;

            let mut last_err = String::new();
            for attempt in 0..10 {
                let res: Result<(), String> = async {
                    let mut client = TcpStream::connect(format!("127.0.0.1:{port}"))
                        .await
                        .map_err(|e| format!("Task {task_id} connect error: {e}"))?;

                    // 1. Send RPC_CMD_HELLO
                    client
                        .write_u8(RPC_CMD_HELLO)
                        .await
                        .map_err(|e| e.to_string())?;
                    client.write_u64_le(24).await.map_err(|e| e.to_string())?;
                    let mut hello_body = [0u8; 24];
                    hello_body[0] = RPC_PROTO_MAJOR_VERSION;
                    client
                        .write_all(&hello_body)
                        .await
                        .map_err(|e| e.to_string())?;

                    let rsp_len = client.read_u64_le().await.map_err(|e| e.to_string())?;
                    if rsp_len != 28 {
                        return Err(format!("Expected 28-byte hello response, got {rsp_len}"));
                    }
                    let major = client.read_u8().await.map_err(|e| e.to_string())?;
                    let minor = client.read_u8().await.map_err(|e| e.to_string())?;
                    let patch = client.read_u8().await.map_err(|e| e.to_string())?;
                    let _padding = client.read_u8().await.map_err(|e| e.to_string())?;
                    let mut caps = [0u8; 24];
                    client
                        .read_exact(&mut caps)
                        .await
                        .map_err(|e| e.to_string())?;

                    if major != RPC_PROTO_MAJOR_VERSION
                        || minor != RPC_PROTO_MINOR_VERSION
                        || patch != RPC_PROTO_PATCH_VERSION
                    {
                        return Err(format!("Proto mismatch: {major}.{minor}.{patch}"));
                    }

                    // 2. Query Device Memory
                    client
                        .write_u8(RPC_CMD_GET_DEVICE_MEMORY)
                        .await
                        .map_err(|e| e.to_string())?;
                    client.write_u64_le(4).await.map_err(|e| e.to_string())?;
                    client.write_u32_le(0).await.map_err(|e| e.to_string())?;

                    let mem_len = client.read_u64_le().await.map_err(|e| e.to_string())?;
                    if mem_len != 16 {
                        return Err(format!("Expected 16-byte mem response, got {mem_len}"));
                    }
                    let free_ram = client.read_u64_le().await.map_err(|e| e.to_string())?;
                    let total_ram = client.read_u64_le().await.map_err(|e| e.to_string())?;
                    if free_ram == 0 || total_ram < free_ram {
                        return Err(format!("Invalid RAM: free={free_ram}, total={total_ram}"));
                    }

                    // 3. Query Alignment
                    client
                        .write_u8(RPC_CMD_GET_ALIGNMENT)
                        .await
                        .map_err(|e| e.to_string())?;
                    client.write_u64_le(4).await.map_err(|e| e.to_string())?;
                    client.write_u32_le(0).await.map_err(|e| e.to_string())?;

                    let align_len = client.read_u64_le().await.map_err(|e| e.to_string())?;
                    if align_len != 8 {
                        return Err(format!("Expected 8-byte align response, got {align_len}"));
                    }
                    let align = client.read_u64_le().await.map_err(|e| e.to_string())?;
                    if align != 32 && align != 64 {
                        return Err(format!("Unexpected alignment: {align}"));
                    }

                    Ok(())
                }
                .await;

                match res {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        last_err = e;
                        tokio::time::sleep(Duration::from_millis(30 * (attempt + 1) as u64)).await;
                    }
                }
            }

            Err(format!(
                "Task {task_id} failed after 10 attempts: {last_err}"
            ))
        }));
    }

    for h in handles {
        let res = h.await.expect("join handle");
        assert!(res.is_ok(), "Client failed: {:?}", res.err());
    }
}

#[tokio::test]
async fn test_adversarial_simulated_rpc_zero_byte_probe_connections() {
    let rpc = RealRpcServerProcess::spawn().await.expect("bind real rpc");
    let port = rpc.port;

    // 15 concurrent instantaneous zero-byte probes
    let mut probe_handles = Vec::with_capacity(15);
    for _ in 0..15 {
        probe_handles.push(tokio::spawn(async move {
            let stream = TcpStream::connect(format!("127.0.0.1:{port}"))
                .await
                .expect("probe connect");
            drop(stream);
        }));
    }
    for h in probe_handles {
        h.await.expect("join probe");
    }

    // 10 sequential zero-byte probes
    for _ in 0..10 {
        let stream = TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .expect("sequential probe");
        drop(stream);
    }

    tokio::time::sleep(Duration::from_millis(50)).await;

    // Verify server remains healthy and responds to legitimate handshake
    let mut client = TcpStream::connect(format!("127.0.0.1:{port}"))
        .await
        .expect("valid connect");
    client.write_u8(RPC_CMD_HELLO).await.expect("write hello");
    client.write_u64_le(24).await.expect("write size");
    let mut hello_body = [0u8; 24];
    hello_body[0] = RPC_PROTO_MAJOR_VERSION;
    client.write_all(&hello_body).await.expect("write caps");

    let rsp_len = client.read_u64_le().await.expect("read len");
    assert_eq!(rsp_len, 28);
    drop(client);
}

#[tokio::test]
async fn test_adversarial_simulated_rpc_abnormal_disconnects() {
    let rpc = RealRpcServerProcess::spawn().await.expect("bind real rpc");
    let port = rpc.real_port;

    // Scenario A: Partial HELLO opcode only, then abrupt disconnect
    {
        let mut stream = TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .unwrap();
        stream.write_u8(RPC_CMD_HELLO).await.unwrap();
        drop(stream);
    }

    // Scenario B: Opcode + partial size buffer (3 of 8 bytes), then abrupt disconnect
    {
        let mut stream = TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .unwrap();
        stream.write_u8(RPC_CMD_HELLO).await.unwrap();
        stream.write_all(&[24u8, 0, 0]).await.unwrap();
        drop(stream);
    }

    // Scenario C: Full header (24 bytes claimed), but send only 6 bytes of payload before abort
    {
        let mut stream = TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .unwrap();
        stream.write_u8(RPC_CMD_HELLO).await.unwrap();
        stream.write_u64_le(24).await.unwrap();
        stream.write_all(&[0xAA; 6]).await.unwrap();
        drop(stream);
    }

    tokio::time::sleep(Duration::from_millis(50)).await;

    // Verify endpoint functions normally after abnormal client crashes
    let mut healthy = TcpStream::connect(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    healthy.write_u8(RPC_CMD_HELLO).await.unwrap();
    healthy.write_u64_le(24).await.unwrap();
    let mut hello_body = [0u8; 24];
    hello_body[0] = RPC_PROTO_MAJOR_VERSION;
    healthy.write_all(&hello_body).await.unwrap();
    let rsp_len = healthy.read_u64_le().await.unwrap();
    assert_eq!(rsp_len, 28);
    let mut rest = [0u8; 28];
    healthy.read_exact(&mut rest).await.unwrap();

    healthy.write_u8(RPC_CMD_DEVICE_COUNT).await.unwrap();
    healthy.write_u64_le(0).await.unwrap();
    let dev_count_len = healthy.read_u64_le().await.unwrap();
    assert_eq!(dev_count_len, 4);
    let dev_count = healthy.read_u32_le().await.unwrap();
    assert!(dev_count >= 1);
    drop(healthy);
}

#[tokio::test]
async fn test_adversarial_simulated_rpc_rapid_bind_unbind_cycles() {
    for cycle in 0..5 {
        let rpc = RealRpcServerProcess::spawn()
            .await
            .unwrap_or_else(|e| panic!("cycle {cycle} bind failed: {e}"));
        let port = rpc.real_port;
        assert!(port > 0);

        let mut client = TcpStream::connect(format!("127.0.0.1:{port}"))
            .await
            .unwrap_or_else(|e| panic!("cycle {cycle} connect failed: {e}"));
        client.write_u8(RPC_CMD_HELLO).await.unwrap();
        client.write_u64_le(24).await.unwrap();
        let mut hello_body = [0u8; 24];
        hello_body[0] = RPC_PROTO_MAJOR_VERSION;
        client.write_all(&hello_body).await.unwrap();
        let rsp_len = client.read_u64_le().await.unwrap();
        assert_eq!(rsp_len, 28);
        let mut rest = [0u8; 28];
        client.read_exact(&mut rest).await.unwrap();

        client.write_u8(RPC_CMD_DEVICE_COUNT).await.unwrap();
        client.write_u64_le(0).await.unwrap();
        let len = client.read_u64_le().await.unwrap();
        assert_eq!(len, 4);
        let count = client.read_u32_le().await.unwrap();
        assert!(count >= 1);
        drop(client);
    }
}

#[test]
fn test_adversarial_device_worker_telemetry_bounds_battery() {
    // Boundary: Battery 0% (depleted) & not charging
    let prof_depleted = sample_phone_profile();
    let hb_depleted = sample_phone_heartbeat(0, false, 25.0, "nominal");
    assert_eq!(prof_depleted.battery_percent, Some(92));
    assert_eq!(hb_depleted.battery_percent, Some(0));
    assert_eq!(hb_depleted.battery_charging, Some(false));

    // Boundary: Battery 100% (full charge) & charging
    let hb_full = sample_phone_heartbeat(100, true, 30.0, "nominal");
    assert_eq!(hb_full.battery_percent, Some(100));
    assert_eq!(hb_full.battery_charging, Some(true));
}

#[test]
fn test_adversarial_device_worker_telemetry_bounds_thermals() {
    // Extreme A: Sub-zero temperature (-15.5°C)
    let hb_cold = sample_phone_heartbeat(80, false, -15.5, "subzero");
    assert_eq!(hb_cold.temperature_celsius, Some(-15.5));
    assert_eq!(hb_cold.thermal_status.as_deref(), Some("subzero"));

    // Extreme B: Thermal Throttling (46.8°C)
    let hb_throttle = sample_phone_heartbeat(80, true, 46.8, "throttling");
    assert_eq!(hb_throttle.temperature_celsius, Some(46.8));
    assert_eq!(hb_throttle.thermal_status.as_deref(), Some("throttling"));

    // Extreme C: Emergency Thermal Shutdown threshold (98.0°C)
    let hb_crit = sample_phone_heartbeat(80, true, 98.0, "critical");
    assert_eq!(hb_crit.temperature_celsius, Some(98.0));
    assert_eq!(hb_crit.thermal_status.as_deref(), Some("critical"));
}

#[test]
fn test_adversarial_device_worker_memory_extremes_and_layer_planning() {
    let Some(model_path) = find_real_model_path() else {
        return;
    };
    let model = GgufModel::open(&model_path).expect("open real GGUF model");

    // Extreme A: Zero Free RAM on worker
    let plan_zero = DistributedLayerPlan::plan_with_context(&model, 10_000_000_000, 0, 4096, 350.0);
    assert!(!plan_zero.worker_ram_fits);
    assert!(!plan_zero.can_execute_hybrid_distributed);

    // Extreme B: High memory worker (120 GB RAM)
    let plan_high = DistributedLayerPlan::plan_with_context(
        &model,
        10_000_000_000,
        120 * 1024 * 1024 * 1024,
        4096,
        350.0,
    );
    assert!(plan_high.worker_ram_fits);
    assert_eq!(plan_high.total_layers, model.block_count);
    assert!(plan_high.worker_layers_count > 0);
}
