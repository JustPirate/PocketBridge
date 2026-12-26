<!-- v1.0.0-status-banner -->
> **Historical Audit Snapshot (October 19, 2026 — Superseded by `v1.0.0`):** Findings below reflect the repo on Oct 19, 2026 (prior to Dec 2026 `v1.0.0` work). Clippy errors, hardcoded paths, `adb run-as` plugin sync, debug APK signing, Ollama gateway streaming/errors/`11434` conflicts, Rendering Dispatcher, and the 5 planned plugins have all been resolved in `v1.0.0`. For current `v1.0.0` documentation, see [README.md](../README.md), [ARCHITECTURE.md](ARCHITECTURE.md), [PROTOCOL.md](PROTOCOL.md), [SECURITY.md](SECURITY.md), [ROADMAP.md](ROADMAP.md), and [TODO.md](../TODO.md).

---

# PocketBridge — Evidence-Based Current-State Audit

**Audit Date:** October 19, 2026  
**Auditor Role:** Senior Distributed-Systems Architect, Rust Systems Engineer & Technical Project Planner  
**Repository Path:** `/media/pirate/Shared/currently working/PocketBridge`  
**Host Environment:** Arch Linux x86_64 (Kernel 6.18), Intel Core i5-13420H (12 vCPUs, 16.45 GB RAM)  
**Target Worker Environment:** Samsung Galaxy S25 Ultra (`SM-S938B`, Snapdragon 8 Elite, Android 15)  
**Overall Status:** **REQUIRES ARCHITECTURAL CORRECTION & HARDWARE RE-ATTACHMENT**

---

## 1. Executive Summary

PocketBridge was conceived to coordinate computing resources across a Linux host laptop and connected Android smartphones over physical USB-C cables. This audit was conducted by directly inspecting the Rust and Kotlin codebases, configuration files, compiled native binaries, test suites, and historical hardware run logs.

### Key Audit Findings
1. **Strong Core Foundation:** A high-quality Rust workspace (`pocketbridge-core`, `pocketbridge-host`) and Android companion application (`worker-android`) exist. The wire framing protocol (4-byte big-endian length prefix + JSON UTF-8 envelope) is hardened and passes extensive fuzzing, packet fragmentation, and stress tests.
2. **Real Hardware-Verified Distributed LLM Inference:** Distributed LLM inference has been genuinely executed and verified on physical hardware (Intel i5-13420H laptop + Samsung Galaxy S25 Ultra) across three model classes:
   - **Llama 3.2 1B:** Prompt eval 85.5 tok/s, generation 17.4 tok/s.
   - **Llama 3.2 3B:** 14 layers offloaded to phone, prompt eval 40.8 tok/s, generation 10.1 tok/s, with bit-for-bit deterministic token parity against laptop-only decoding.
   - **Mistral 7B Instruct v0.3:** 16 layers offloaded to phone (+1 output layer), prompt eval 13.01 tok/s, generation 5.35 tok/s across 3 consecutive runs without thermal throttling or OOM.
3. **Current In-Session Connectivity:** As of this audit timestamp, `adb devices -l` reports **0 attached devices**. No physical Android worker is currently plugged into the USB bus. Hardware acceptance is therefore currently blocked for live physical execution.
4. **Scaffolded / Exaggerated Features Discovered:**
   - **Universal Process Proxy (`pocketbridge exec`):** The README claims arbitrary Unix commands can be partitioned across laptop and phone. In reality, `host/pocketbridge-host/src/cli/exec.rs` explicitly bails out (`anyhow::bail!("Remote process execution for arbitrary host binary '{}' is currently Scaffolded...")`). It can only execute 100% locally on the host laptop.
   - **Multi-Device Fleet (`pocketbridge fleet`):** Dynamic work-stealing and failover are implemented in Rust and pass mock TCP unit tests (`tests/fleet_tests.rs`), but have **never been tested on physical hardware with multiple phones**.
   - **Roadmap Plugins (`ai-whisper`, `browser-cdp`, `media-ffmpeg`, `phone-cluster`, `llm-llama`):** These exist only as catalog metadata entries and cannot be installed or executed.
   - **Speculative Decoding & Custom Pipeline (`ai/speculative.rs`, `ai/pipeline.rs`):** These are theoretical calculation helpers, not a functional custom tensor runtime. Distributed inference relies entirely on spawning `llama.cpp`'s `llama-cli` and `ggml-rpc-server`.
5. **Severe Disk Storage Constraints:**
   - Host Root filesystem (`/`): **1.1 GB available** (99% full).
   - Shared partition (`/media/pirate/Shared`): **1.2 GB available** (99% full).
   - External SSD (`/run/media/pirate/New Volume`): **235 GB available** (2% full).
   *No models or large build artifacts should be written to `/` or `/media/pirate/Shared`.*

---

## 2. Capability Verification Matrix

Every reported capability was investigated against actual code and logs:

| # | Reported Capability | Code Paths | Evidence & Logs | Status | Audit Findings & Technical Reality |
|---|---------------------|------------|-----------------|:------:|------------------------------------|
| 1 | **Distributed Llama 3.2 1B & 3B Inference** | `scripts/deploy_and_run.sh`<br>`host/pocketbridge-core/src/llm/` | `AUDIT_REPORT_3B.md`<br>`llama-cli-host-3b.log`<br>`rpc-server-device-3b.log` | **Verified** | Verified on Oct 17, 2026. 14 layers offloaded to phone via GGML RPC (`tcp:50052`). Produced 100% bit-for-bit identical tokens to local CPU reference. |
| 2 | **Distributed Mistral 7B Inference (3 Runs)** | `scripts/deploy_and_run.sh`<br>`host/pocketbridge-core/src/llm/` | `AUDIT_REPORT_7B.md`<br>`llama-cli-host.log`<br>`rpc-server-device.log`<br>`host/benchmarks/results/phase3_capacity_7b/` | **Verified** | Verified on Oct 19, 2026. 16 layers offloaded to phone. 3 consecutive runs completed with ~5.35 tok/s generation and 100% graph reuse. Model stored on external SSD. |
| 3 | **GGUF-Aware Model Partition Planning** | `host/pocketbridge-core/src/llm/gguf.rs`<br>`host/pocketbridge-core/src/llm/partitioner.rs` | `tests/partitioner_tests.rs` (10 passing tests) | **Verified** | Accurately parses GGUF v2/v3 metadata, counts tensor blocks, computes KV cache per token per layer, accounts for tied embeddings, and enforces $M_{\text{avail}} - 1200\text{ MB}$ safe headroom. |
| 4 | **Rust Coordinator & Android Worker** | `host/pocketbridge-core/`<br>`worker-android/app/src/main/` | `tests/protocol_tests.rs`<br>`tests/job_lifecycle_tests.rs` | **Verified** | Framing protocol (4-byte length prefix + JSON payload) works over TCP socket (`127.0.0.1:9876`). Worker runs as Android foreground service with WakeLock and thermal monitoring. |
| 5 | **Plugin Management & Dynamic Adapters** | `host/pocketbridge-core/src/plugin/`<br>`worker-android/.../WorkerPluginManager.kt` | `tests/plugin_tests.rs`<br>`AUDIT_REPORT_PLUGINS.md` | **Partial** | Manifest parser, directory isolation, SHA-256 hashing, and preflight checks work. Two plugins (`image-batch`, `data-analytics`) work. Unimplemented roadmap plugins are strictly isolated as `Planned`. |
| 6 | **Image Processing & Data Analytics Workloads** | `host/pocketbridge-core/src/adapter/`<br>`worker-android/.../runtime/` | `tests/adapter_tests.rs`<br>`tests/coprocessor_tests.rs` | **Implemented, Not Hardware-Verified** | Host Rust engines and Android Kotlin engines produce bit-for-bit identical PRNG outputs and SHA-256 digests. Local mock tests pass, but live USB hardware run has not been completed due to device disconnect. |
| 7 | **Multi-Screen TUI with Inference Controls** | `host/pocketbridge-host/src/tui/`<br>`host/pocketbridge-host/src/main.rs` | `tests/` in `src/main.rs` (26 passing tests) | **Verified** | 9-screen Ratatui TUI (Overview, Devices, Inference, Tasks, Benchmarks, Scheduler, Plugins, Logs, Settings). Screen 3 supports model discovery, context sizing, preflight checks, and token streaming. |
| 8 | **Resource-Aware Scheduling & Benchmarks** | `host/pocketbridge-core/src/scheduler/`<br>`host/pocketbridge-core/src/benchmark/` | `tests/scheduler_tests.rs`<br>`tests/e2e_benchmark_tests.rs` | **Verified** | Analytical cost model calculates $T_{\text{local}} / (T_{\text{transfer}} + T_{\text{remote}})$. Thermal gate rejects tasks when temp > 42°C. Battery gate rejects when level < 15% and not charging. |
| 9 | **USB/ADB Transport & Native GGML RPC** | `host/pocketbridge-core/src/transport/`<br>`scripts/deploy_and_run.sh` | Compiled binaries in `third_party/llama.cpp/` | **Verified** | Dual-protocol architecture: ADB tunnel forward (`127.0.0.1:9876`) for control protocol, and separate tunnel (`127.0.0.1:50052`) for native GGML RPC. AOA 2.0 direct USB bulk streaming is experimentally implemented. |
| 10 | **Multi-Device Support for Compute Tasks** | `host/pocketbridge-core/src/fleet/`<br>`host/pocketbridge-host/src/cli/fleet.rs` | `tests/fleet_tests.rs` (3 passing tests) | **Partial / Unverified on Hardware** | FleetManager queries `adb devices -l` and assigns unique forwarded ports (9876, 9877, ...). Work-stealing queue and failover logic are implemented and pass mock tests, but multi-phone physical runs have not occurred. |

---

## 3. Detailed Subsystem Audit

### 3.1 Rust Workspace Structure (`host/`)
The host workspace consists of two crates:
1. `pocketbridge-core`:
   - `protocol/`: Framing (`FramedSocket`), Envelope (`Envelope`, `MessageKind`), serialization codecs.
   - `transport/`: ADB tunnel orchestration (`AdbTransport`), experimental Android Open Accessory (`aoa/`), and unified transport abstractions.
   - `profiler/`: Linux host hardware collection (`/proc/cpuinfo`, `/proc/meminfo`) and remote worker profile parsing.
   - `scheduler/`: Analytical cost model (`CostModel`), thermal/battery constraint evaluator, and `SchedulingDecision`.
   - `adapter/`: `WorkloadAdapter` trait, `AdapterRegistry`, built-in `chunk_transform.v1`, and production adapters (`image_batch.v1`, `data_analytics.v1`).
   - `coprocessor/`: Hybrid co-processing executor (`CoProcessor`) that splits a task between host threads and remote worker.
   - `fleet/`: `FleetManager`, `FleetWorkQueue` (dynamic work stealing), `FleetCoordinator` (concurrent multi-worker dispatch).
   - `llm/`: `GgufModel` binary parser, `DistributedLayerPlan` planner, `runner.rs` preflight and log telemetry parser.
   - `plugin/`: `PluginManifest`, `PluginManager`, `catalog.rs`, `dynamic_adapter.rs`.
   - `ai/` & `browser/`: Pure data structure scaffolds (`ModelPipelineConfig`, `SpeculativeCoordinator`, `BrowserRendererRouter`).
2. `pocketbridge-host`:
   - `main.rs`: CLI entrypoint with subcommands (`run`, `exec`, `fleet`, `plugin`, `model`, `bench`, `profile`, `tui`).
   - `tui/`: Complete Ratatui interactive systems terminal interface with 9 views and panic-safe terminal restoration.

### 3.2 Android Worker Application (`worker-android/`)
- **Package:** `com.pocketbridge.worker`
- **Architecture:** Android Foreground Service (`WorkerService`) listening on `127.0.0.1:9876`.
- **Power & Safety:**
  - `WakeLockManager`: Acquires partial wake lock during job execution; releases immediately on completion or session tear-down.
  - `PowerStateReceiver`: Listens to battery level, charging status, and temperature broadcasts.
  - `ThermalMonitor`: Hooks into Android `PowerManager.OnThermalStatusChangedListener`.
- **Runtimes:**
  - Built-in `chunk_transform`: Native ARM64 C++ SIMD kernel (`chunk_transform_native.cpp` with ARM NEON) via JNI, with fallback Kotlin implementation.
  - Built-in plugins: `ImageBatchEngine.kt` and `DataAnalyticsEngine.kt`.
  - Rejection handler: Any unknown or uninstalled adapter ID is formally rejected with `JOB_REJECTED` (`UNSUPPORTED_ADAPTER`).

### 3.3 Native GGML RPC Integration (`third_party/llama.cpp/`)
- **Host Binary:** `third_party/llama.cpp/build-host/bin/llama-cli` (dynamically linked against `libggml-cpu.so`, `libggml-rpc.so`, `libllama.so`).
- **Android Binary:** `third_party/llama.cpp/build-android/bin/ggml-rpc-server` cross-compiled for `aarch64-linux-android` with OpenMP (`libomp.so`).
- **Deployment:** `scripts/deploy_and_run.sh` pushes binaries to `/data/local/tmp/pocketbridge/`, starts server in background with `GGML_RPC_DEBUG=2`, forwards port `50052`, runs `llama-cli`, and collects device logs on exit.

---

## 4. Current Test Suite Status

The automated test suite was executed synchronously:
- **Command:** `cargo test --workspace --manifest-path host/Cargo.toml`
- **Exit Code:** `0` (Success)
- **Results:** **196 passed, 0 failed, 0 ignored** across 21 test binaries.

### Test Breakdown by Binary
| Test Binary | Passed Tests | Key Tested Capabilities |
|---|:---:|---|
| `pocketbridge_core` (unittests `src/lib.rs`) | 13 | Protocol framing, envelope serialization, error conversions |
| `tests/adapter_tests.rs` | 6 | Local execution of chunk transform, image batch, data analytics |
| `tests/adversarial_lifecycle_tests.rs` | 6 | Malformed frames, unexpected EOF, corrupted payloads |
| `tests/aoa_usb_probe.rs` | 1 | AOA device enumeration probe |
| `tests/browser_ai_tests.rs` | 3 | Speculative decoding speedup calculation, tab routing |
| `tests/coprocessor_tests.rs` | 6 | Hybrid ratio partitioning, concurrent host/worker execution |
| `tests/e2e_aoa_transport_tests.rs` | 18 | Direct USB bulk transfer frames, cancellation tokens |
| `tests/e2e_benchmark_tests.rs` | 15 | Payload sweeps, latency calculations, stats reporting |
| `tests/e2e_fallback_tests.rs` | 16 | Failover on worker disconnect, retry mechanisms |
| `tests/e2e_lifecycle_tests.rs` | 14 | Job submission, progress reporting, result manifests |
| `tests/fleet_tests.rs` | 3 | Dynamic work stealing, failover on node disconnect, mock fleet |
| `tests/inference_tests.rs` | 13 | Context bounds, GGUF validation, telemetry parsing |
| `tests/integrity_tests.rs` | 8 | Safety margin enforcement, unbacked plugin execution blocking |
| `tests/job_lifecycle_tests.rs` | 2 | Mock worker TCP lifecycle, chunk transform determinism |
| `tests/m2_challenger_stress_tests.rs` | 15 | Fuzzing, 1-byte packet fragmentation, header truncation |
| `tests/partitioner_tests.rs` | 10 | 1B/3B real GGUF partitioning, KV cache scaling, safe memory bounds |
| `tests/plugin_tests.rs` | 6 | Catalog discovery, manifest validation, path traversal defense |
| `tests/protocol_tests.rs` | 4 | Wire envelope encoding/decoding, heartbeat payloads |
| `tests/scheduler_tests.rs` | 6 | Cost model, thermal rejection, battery rejection, link latency |
| `tests/universal_tests.rs` | 4 | Line, byte, item universal partition plan clamping |
| `pocketbridge` (unittests `src/main.rs`) | 26 | TUI navigation, themes, settings persistence, task tracking |

---

## 5. Architectural Gaps & Technical Limitations

1. **Dual Orchestration Split:**
   - LLM inference is driven by a standalone Bash script (`scripts/deploy_and_run.sh`) that directly calls `adb push`, `adb forward`, and `llama-cli`.
   - General workloads (`chunk_transform`, `image_batch`, `data_analytics`) are driven by Rust's `RemoteJobClient` talking to Android's `WorkerService`.
   - *Impact:* The Rust TUI and CLI must shell out or duplicate logic to control LLM inference instead of having a unified execution lifecycle.
2. **Single-Device Hardcoding in Inference Script:**
   - `scripts/deploy_and_run.sh` assumes a single Android device (`adb devices ... | head -n 1`).
   - If two phones are plugged in, it does not cleanly isolate or multiplex them for inference.
3. **No Multi-Phone Model-Layer Parallelism:**
   - Multi-device support (`fleet`) only works for independent, data-parallel tasks (chunking independent records).
   - Splitting a single transformer model across *two* phones (e.g. Laptop -> Phone 1 -> Phone 2) requires chained RPC or ring-pipelining, which `llama.cpp`'s native RPC does not natively orchestrate without multiple `--rpc` endpoints and complex topology mapping.
4. **Scaffolded Universal Process Proxy (`pocketbridge exec`):**
   - Slicing arbitrary Unix commands (`tr`, `awk`, `grep`) over ADB cannot work without an on-device worker binary capable of running POSIX commands in an Android sandbox or Toybox environment.
5. **No True Dynamic Native Code Execution on Android:**
   - The plugin system transfers manifests and assets, but Android's `W^X` security model (Android 14/15) forbids executing untrusted shared libraries or native binaries written to app data directories without specific signing and packaging.
   - Current working plugins (`image_batch`, `data_analytics`) work only because their engines are pre-compiled into the Android APK.
6. **Disk Space Vulnerability:**
   - Host root (`/`) has only 1.1 GB free. Any build generating temporary objects in `/tmp` (which resides in memory/root) or downloading models without checking mounts will cause immediate system failure.

---

## 6. Audit Verdict

**Status:** **REQUIRES ARCHITECTURAL CORRECTION & HARDWARE RE-ATTACHMENT**

- **Correctness & Test Suite:** **PASS** (196/196 tests passing).
- **Security & Integrity:** **PASS** (path traversal and shell injection patched, unbacked plugins blocked).
- **Physical Device Readiness:** **BLOCKED** (no device attached in `adb devices`).
- **Architectural Cohesion:** **REQUIRES CORRECTION** (unify LLM inference runtime and general job runtime into a single resource-pool coordinator).
