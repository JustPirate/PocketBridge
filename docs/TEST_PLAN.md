# Test and Verification Plan (`v1.0.0`)

## 1. Test Layers

### Unit & Integration Tests (Host Rust — `cargo test --workspace`)
- Protocol framing (4-byte BE length prefix + JSON, `4 MB` cap), envelope validation, and `protocol_version = 1..=2` negotiation.
- Mutual HMAC-SHA256 authentication (`AUTH_CHALLENGE`, `AUTH_PROOF`, `AUTH_RESULT`), pairing code validation, and rejection of unauthenticated peers.
- Zero-ADB transport: AOA 2.0 handshake/streaming, `StreamMux` multiplexing, `LocalRpcTunnel`, and mDNS LAN discovery/pairing.
- Job state machine, bounded leases, `FleetWorkQueue` work stealing, deduplication, and failover.
- `StorageGuard` destination-aware `statvfs` checks and `RuntimeProvisioner` checksum verification.
- Ollama-compatible gateway incremental token streaming, error surfacing (no silent fallback), no synthetic `"PocketBridge: "` prefix, and port `11434` conflict fallback (`11435..=11444`).
- `RenderDispatcherManager` IPC socket (`0600`), tile/frame slicing, and `TilePacket` stitching.
- All 7 plugins (`image-batch`, `data-analytics`, `llm-llama`, `ai-whisper`, `browser-cdp`, `media-ffmpeg`, `phone-cluster`) and authenticated `PLUGIN_SYNC_*` over-transport sync.
- 9-screen Ratatui TUI headless tests, `Doctor` diagnostics, scheduler cost model & thermal/battery gates.

### Android Unit Tests & Release Checks (`worker-android/`)
- `./gradlew testDebugUnitTest lintRelease assembleRelease --no-daemon`
- Frame codec, concurrency/teardown stress tests, offset parity across compute engines, `AndroidKeyStore` auth, plugin manifest/sync validation, live telemetry & Pause/Resume state handling, and non-debug APK signature verification (`apksigner verify`).

### Website Verification (`website/`)
- `cd website && npm run verify` (Playwright functional & layout checks).

### Packaging & Release Verification (`dist/`)
- `./scripts/package_linux.sh` and `cd dist && sha256sum -c SHA256SUMS`.
- Isolated Linux tarball installation smoke test without Rust or Android developer tools.

### Physical Device Verification (Zero-ADB Target)
- Install signed `pocketbridge-worker-v1.0.0-release.apk` (via direct local HTTP download or authorized ADB).
- Verify UI (`v1.0.0`, custom icon, live battery/temperature/thermal telemetry, Pause/Resume toggle, LAN toggle).
- Verify USB AOA 2.0 pairing/auth and task/plugin execution with USB Debugging disabled.
- Verify guided LAN pairing (`pocketbridge connect --pair-code <code>`), authenticated plugin sync, and unauthenticated peer rejection.

---

## 2. Fault Injection & Lifecycle Coverage
- Disconnect USB/LAN during handshake, auth, input transfer, execution, plugin sync, RPC tunnel, and cancellation.
- Reject unauthenticated peers, tampered plugin SHA-256 digests, path traversal IDs, oversized frames (`> 4 MB`), and unsupported adapters.
- Test screen on/off, locked/unlocked, low battery, thermal throttling, Pause/Resume toggles, and cable reconnect.

---

## 3. Benchmark Methodology & Speedup Formula
1. Record hardware, OS/kernel, app version, power/charging state, thermal status, and transport (`AOA 2.0`, `LAN`, or `ADB`).
2. Validate bit-identical / schema-identical outputs against local reference via SHA-256.
3. Run warm-ups and report median/spread across repetitions (never best-run only).
4. Measure full end-to-end cost:

   `speedup = median(local end-to-end duration) / median(remote end-to-end duration)`

   A speedup `< 1.0` means remote execution was slower; never hide transfer or setup cost.
