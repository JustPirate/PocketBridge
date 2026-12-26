<!-- v1.0.0-status-banner -->
> **Historical Roadmap Snapshot (October 19, 2026 — Superseded by `v1.0.0`):** Detailed earlier roadmap preserved for traceability. See [ROADMAP.md](ROADMAP.md) for current `v1.0.0` status and remaining release checks. For current `v1.0.0` documentation, see [README.md](../README.md), [ARCHITECTURE.md](ARCHITECTURE.md), [PROTOCOL.md](PROTOCOL.md), [SECURITY.md](SECURITY.md), [ROADMAP.md](ROADMAP.md), and [TODO.md](../TODO.md).

---

# PocketBridge — Phased Implementation Roadmap

**Document Version:** 1.2.0 (Post-Audit Finalized)  
**Status:** Approved Master Roadmap  
**Architect:** Senior Distributed-Systems Architect & Technical Project Planner  
**Repository:** `/media/pirate/Shared/currently working/PocketBridge`  

---

## 🗺️ Master Dependency Graph

```mermaid
flowchart TD
    P0["Phase 0: Baseline Verification & Destination-Aware Storage Safety"] --> P1["Phase 1: Multi-Device Identity & Verified Capability Discovery"]
    P1 --> P2["Phase 2: Unified Coordinator Orchestration & Native Inference Supervision"]
    P2 --> P3["Phase 3: Multi-Phone Data-Parallel Execution & Work-Stealing"]
    P3 --> P4["Phase 4: Automatic Scheduling & Dynamic Resource Accounting"]
    P4 --> P5["Phase 5: Multi-Phone Model-Layer Parallelism (Feasibility Probe & Pipeline)"]
    P3 --> P6["Phase 6: Workload Expansion (Single-Adapter Sequential: Whisper & Media)"]
    P4 --> P6
    P5 --> P7["Phase 7: Long-Running Reliability, Security & Release Readiness"]
    P6 --> P7
```

---

## Phase 0 — Baseline Verification & Destination-Aware Storage Safety

### 1. Goal and Rationale
Preserve the existing functional code, establish destination-aware filesystem write safety guards, freeze the automated test baseline, verify external storage mounts and model checksums, and prevent host partition exhaustion before any code modifications occur.

### 2. Current Implementation to Retain
- Entire Rust workspace: [`host/pocketbridge-core`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core) and [`host/pocketbridge-host`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host).
- Android companion application: [`worker-android/`](file:///media/pirate/Shared/currently%20working/PocketBridge/worker-android) (Kotlin foreground daemon and C++ NDK SIMD).
- Native compiled runtimes in [`third_party/llama.cpp/`](file:///media/pirate/Shared/currently%20working/PocketBridge/third_party/llama.cpp) (`llama-cli`, `ggml-rpc-server`, `libomp.so`, `libggml-cpu.so`).
- Existing model files on external SSD: `/run/media/pirate/New Volume/models/Mistral-7B-Instruct-v0.3-Q4_K_M.gguf` (4,372,812,000 bytes, SHA-256 verified).
- Historical benchmark runs and logs in `host/benchmarks/results/`.
- Existing git tags (`v1.0.0` at commit `c765168`).

### 3. Exact Missing Functionality
- Destination-aware filesystem preflight checks: rather than an arbitrary blanket 2 GB write block (which breaks small config writes on root while failing to catch 4 GB model downloads on an 80% full drive), implement destination-aware quota checks:
  $$\text{FreeSpace}(\text{TargetMount}) \ge \text{EstimatedWriteSize} + \text{ConfigurableSafetyMargin}$$
- Partition-specific safety rules:
  - Root (`/`, 1.2 GB free) and Shared (`/media/pirate/Shared`, 1.2 GB free): reserved for tiny metadata and configuration writes ($< 50\text{ MB}$), maintaining a strict $500\text{ MB}$ OS safety reserve.
  - Large builds and model files: strictly required to target partitions with $\ge 5.0\text{ GB}$ available space (e.g. `/run/media/pirate/New Volume/` with 235 GB free).

### 4. Source Files and Modules Involved
- [`host/pocketbridge-core/src/llm/runner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/runner.rs) (Preflight disk checks).
- [`host/pocketbridge-core/src/plugin/manager.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/plugin/manager.rs) (Storage destination verification).
- [`host/pocketbridge-host/src/config.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/config.rs) (Configurable safety margins in `AppConfig`).

### 5. Ordered Implementation Tasks
1. Implement destination-aware storage validation helper in `pocketbridge-core`:
   `validate_write_destination(target_path: &Path, estimated_bytes: u64, min_reserve_mb: u64) -> Result<(), PocketBridgeError>`.
2. Inspect target directory mount via `statvfs`:
   - If writing large model ($> 500\text{ MB}$) to `/` or `/media/pirate/Shared`, reject immediately with actionable guidance directing the user to `/run/media/pirate/New Volume/`.
   - Allow small configuration (`~/.pocketbridge/config.json`) and task log writes on root provided free space remains $> 200\text{ MB}$.
3. Verify external SSD mount state (`mount | grep '/run/media/pirate/New Volume'`) and verify model existence and size.
4. Execute full workspace test suite and record pass status (196/196 passing across 21 binaries).

### 6. Dependencies and Blockers
None.

### 7. Required Automated Tests
- `cargo test --workspace --manifest-path host/Cargo.toml` (196 passing tests).
- Unit test in `tests/integrity_tests.rs`: assert small config writes succeed on root, while estimated writes exceeding available space or large model writes on constrained partitions are rejected safely.

### 8. Physical Hardware Acceptance Tests
- Confirm external storage mount `/run/media/pirate/New Volume/` is mounted read-write (`rw`) with 235 GB available.
- Verify SHA-256 checksum of `Mistral-7B-Instruct-v0.3-Q4_K_M.gguf`: matches `1270d22c0fbb3d092fb725d4d96c457b7b687a5f5a715abe1e818da303e562b6` exactly.

### 9. Measurable Definition of Done
Automated test suite passes 100%, destination-aware disk guards reject unsafe writes without blocking small metadata, and external SSD model integrity is empirically verified.

### 10. Risks and Rollback Options
- *Risk:* External SSD unmounts unexpectedly.  
- *Rollback:* Fall back to local 1B model (`Llama-3.2-1B-Instruct-Q4_K_M.gguf`, 807 MB) located on `/media/pirate/Shared/models/` without downloading duplicate files.

### 11. Explicit Non-Goals
- Modifying coordinator logic or altering wire protocols.

---

## Phase 1 — Multi-Device Identity & Verified Capability Discovery

### 1. Goal and Rationale
Replace brittle array indexing and implicit default device selection with immutable hardware serial identification (`ro.serialno`), manage the complete port-forward lifecycle (allocation, collision handling, cleanup), handle unauthorized devices, and report only capabilities backed by installed, callable engines.

### 2. Existing Code to Retain / Reuse
- [`host/pocketbridge-core/src/profiler/mod.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/profiler/mod.rs) (Hardware profile collection).
- [`host/pocketbridge-core/src/transport/adb.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/transport/adb.rs) (ADB command execution).
- [`worker-android/app/src/main/java/com/pocketbridge/worker/profiler/DeviceProfiler.kt`](file:///media/pirate/Shared/currently%20working/PocketBridge/worker-android/app/src/main/java/com/pocketbridge/worker/profiler/DeviceProfiler.kt).

### 3. Exact Missing Functionality
- Persistent `WorkerNode` keyed by hardware serial string (`ro.serialno` or ADB serial) rather than transient array indices.
- Unauthorized device handling: devices in `unauthorized` or `offline` states are quarantined with a clear diagnostic and excluded from task scheduling.
- Complete port-forward lifecycle: allocate port pairs per device (`Control: 127.0.0.1:9876+N`, `Inference: 127.0.0.1:50052+N`), detect port collisions by checking if the port is in use, verify forwards before dispatch, and remove forwards cleanly on disconnect.
- Verified capability reporting: Android worker inspects installed, callable compute engines and returns only genuine capabilities in the `HELLO` handshake. Unbacked roadmap items are never reported.

### 4. Source Files and Modules Involved
- [`host/pocketbridge-core/src/fleet/manager.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/fleet/manager.rs) (`WorkerNode`, `FleetManager`).
- [`host/pocketbridge-core/src/protocol/messages.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/protocol/messages.rs) (`HelloPayload`, `WorkerCapabilities`).
- [`worker-android/app/src/main/java/com/pocketbridge/worker/WorkerService.kt`](file:///media/pirate/Shared/currently%20working/PocketBridge/worker-android/app/src/main/java/com/pocketbridge/worker/WorkerService.kt) (`HELLO` handling).
- [`host/pocketbridge-host/src/cli/profile.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/cli/profile.rs) (`pocketbridge profile --device <serial>`).

### 5. Ordered Implementation Tasks
1. Extend `HelloPayload` envelope with `device_serial: String` and `supported_adapters: Vec<String>`.
2. Refactor `WorkerService.kt` to dynamically inspect registered compute engines and return only callable engines (`chunk_transform.v1`, `image_batch.v1`, `data_analytics.v1`).
3. Update `FleetManager::discover_and_setup()` to:
   - Filter out unauthorized/offline devices and log guidance ("Unlock device and accept USB debugging prompt").
   - Query each device's hardware serial via `adb -s <serial> getprop ro.serialno`.
   - Allocate distinct, collision-free port pairs, verifying socket binding before recording.
4. Update `pocketbridge profile` to support `--device <serial>`, displaying individual device snapshots and verified capabilities.

### 6. Dependencies and Blockers
Phase 0. Physical USB connection of at least one Android device.

### 7. Required Automated Tests
- Mock multi-device discovery test: simulate `adb devices -l` output with authorized, unauthorized, and offline devices; assert unauthorized devices are quarantined and distinct ports/serials are assigned.
- Port collision test: simulate port 9876 already bound; assert coordinator falls back to next free port (9877) safely.
- Capability rejection test: assert coordinator rejects dispatching an adapter if the target worker did not advertise that capability.

### 8. Physical Hardware Acceptance Tests
- Connect Galaxy S25 Ultra over USB-C.
- Run `pocketbridge profile`: command outputs serial `RZCY10KPY2L`, model `SM-S938B`, SoC `SM8750`, battery %, charging state, and capabilities.
- Reconnect the device in a different USB port: verify identity is preserved without creating duplicate records or dead port forwards.

### 9. Measurable Definition of Done
Multiple devices can be enumerated, individually identified by hardware serial, and their live resource snapshots obtained without session collisions, port conflicts, or serial confusion.

### 10. Risks and Rollback Options
- *Risk:* ADB daemon returns transient serials for emulators or generic devices.  
- *Rollback:* Fall back to ADB transport ID as secondary key, logging a clear warning.

### 11. Explicit Non-Goals
- Distributing tasks across multiple devices (addressed in Phase 3).

---

## Phase 2 — Unified Coordinator Orchestration & Native Inference Supervision

### 1. Goal and Rationale
Unify the fragmented execution runtimes: port distributed LLM inference orchestration directly into the native Rust coordinator ([`pocketbridge-core`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core)), eliminating reliance on [`scripts/deploy_and_run.sh`](file:///media/pirate/Shared/currently%20working/PocketBridge/scripts/deploy_and_run.sh) while preserving it as a fallback, implementing leak-free process management (avoiding async `Drop` and broad `pkill` commands), and verifying stdout/stderr token streaming against the repository's actual `llama.cpp` binary (`v0.6.0-dev`, commit `62df181`).

### 2. Existing Code to Retain / Reuse
- Compiled binaries in [`third_party/llama.cpp/`](file:///media/pirate/Shared/currently%20working/PocketBridge/third_party/llama.cpp) (`llama-cli`, `ggml-rpc-server`).
- [`host/pocketbridge-core/src/llm/gguf.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/gguf.rs) (GGUF binary reader).
- [`host/pocketbridge-core/src/llm/partitioner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/partitioner.rs) (Layer partition planner).
- [`host/pocketbridge-core/src/protocol/envelope.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/protocol/envelope.rs) (Standardized envelope kinds).
- Preserved fallback runner: [`scripts/deploy_and_run.sh`](file:///media/pirate/Shared/currently%20working/PocketBridge/scripts/deploy_and_run.sh).

### 3. Exact Missing Functionality
- Explicit process ownership: coordinator retains `tokio::process::Child` for host `llama-cli` and records the exact on-device PID of `ggml-rpc-server` upon launch (e.g. `nohup sh -c '... & echo $!'`).
- Asynchronous shutdown lifecycle: provide `shutdown().await` / `abort().await` methods for graceful termination, port forward removal, and targeted PID termination (`kill <PID>`), avoiding broad `pkill -f` commands that risk killing other processes.
- Synchronous `Drop` safety: `Drop` acts strictly as an emergency fallback, synchronously terminating the local child process and logging an error if asynchronous shutdown was bypassed.
- Stream parsing: asynchronously capture token generation stdout and timings from `llama-cli`, piping tokens directly into TUI Screen 3 without UI latency or stdout deadlocks.

### 4. Source Files and Modules Involved
- [`host/pocketbridge-core/src/llm/runner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/runner.rs) (`LlmInferenceSupervisor`).
- [`host/pocketbridge-core/src/llm/mod.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/mod.rs).
- [`host/pocketbridge-host/src/cli/model.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/cli/model.rs) (`pocketbridge model run`).
- [`host/pocketbridge-host/src/tui/inference.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/tui/inference.rs) (TUI Screen 3 token streaming).

### 5. Ordered Implementation Tasks
1. Implement `LlmInferenceSupervisor` in Rust:
   - Push ARM64 RPC binaries via ADB if missing from `/data/local/tmp/pocketbridge/`.
   - Forward TCP port `50052`.
   - Launch `ggml-rpc-server` in background, capturing its exact PID: `echo $! > /data/local/tmp/pocketbridge/rpc-server.pid`.
   - Spawn host `llama-cli` with `--rpc 127.0.0.1:50052` and `--gpu-layers <N>`.
2. Implement stdout pipe parser: parse streaming tokens, prompt eval speed, generation speed, and memory breakdown lines (`RPC0` and `Host`).
3. Implement explicit `shutdown().await` method:
   - Send SIGINT to `llama-cli` child process; await exit with timeout.
   - Read PID from `/data/local/tmp/pocketbridge/rpc-server.pid` and execute `adb shell kill -TERM <PID>`.
   - Remove ADB port forward `50052`.
4. Connect `pocketbridge model run` and TUI Screen 3 directly to `LlmInferenceSupervisor`.
5. Maintain `scripts/deploy_and_run.sh` as an operational reference wrapper.

### 6. Dependencies and Blockers
Phase 1 (Device Identity).

### 7. Required Automated Tests
- Unit test: Mock `llama-cli` stdout parsing (tokens, timings, memory breakdown).
- Process cancellation test: Spawn child process, trigger cancellation token, assert child termination within 500 ms.

### 8. Physical Hardware Acceptance Tests
- Connect Samsung S25 Ultra via USB.
- Run `pocketbridge model run /run/media/pirate/New Volume/models/Mistral-7B-Instruct-v0.3-Q4_K_M.gguf --prompt "Explain distributed computing in 2 sentences."`.
- Verify tokens stream in real time; generation speed $> 5.0\text{ tok/s}$.
- Send `Ctrl+C` mid-generation: verify immediate process termination on host and phone, confirming exact PID was killed and port 50052 is free.

### 9. Measurable Definition of Done
Distributed LLM inference executes directly from the Rust binary with live token streaming and verified process teardown, without calling `deploy_and_run.sh`.

### 10. Risks and Rollback Options
- *Risk:* `llama-cli` stdout pipe buffering causes token delays.  
- *Rollback:* Use `tokio::process::Command` with asynchronous line readers (`LinesStream`); retain `scripts/deploy_and_run.sh` as fallback wrapper.

### 11. Explicit Non-Goals
- Multi-phone LLM layer pipelining (single-phone + host is the target).

---

## Phase 3 — Multi-Phone Data-Parallel Execution & Work-Stealing

### 1. Goal and Rationale
Verify independent data-parallel compute workloads across multiple connected Android devices on a physical USB hub, testing dynamic work-stealing, correct result aggregation per workload type, partial result recovery, duplicate execution deduplication, and hot-unplug failover.

### 2. Existing Code to Retain / Reuse
- [`host/pocketbridge-core/src/fleet/`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/fleet) (`FleetWorkQueue`, `FleetCoordinator`, `WorkerNode`).
- [`host/pocketbridge-core/src/adapter/image_batch.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/adapter/image_batch.rs) & [`data_analytics.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/adapter/data_analytics.rs).
- [`worker-android/app/src/main/java/com/pocketbridge/worker/runtime/ImageBatchEngine.kt`](file:///media/pirate/Shared/currently%20working/PocketBridge/worker-android/app/src/main/java/com/pocketbridge/worker/runtime/ImageBatchEngine.kt) & [`DataAnalyticsEngine.kt`](file:///media/pirate/Shared/currently%20working/PocketBridge/worker-android/app/src/main/java/com/pocketbridge/worker/runtime/DataAnalyticsEngine.kt).

### 3. Exact Missing Functionality
- **Correct Result Aggregation per Workload:** Replace invalid SHA-256 assumptions (hashing chunk hashes does not equal the raw input hash) with workload-specific correctness definitions:
  - `chunk_transform`: deterministic record ordering (sorted by `chunk_id`), streaming SHA-256 over concatenated output blocks, and bit-for-bit parity against local single-threaded execution.
  - `image_batch`: per-image dimensions, pixel format validation, deterministic transform digests, and manifest verification.
  - `data_analytics`: associative/commutative reductions (sum of counts, bitwise XOR, min/max bounds).
- **Idempotency & Deduplication:** Tag chunks with immutable `(job_id, chunk_id)` tuples. Deduplicate late-arriving results from timed-out workers.
- **Physical Multi-Device Verification:** Automated multi-worker unit tests pass today with mock TCP listeners, but physical multi-device execution over a physical USB hub has never been validated.

### 4. Source Files and Modules Involved
- [`host/pocketbridge-core/src/fleet/work_stealing.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/fleet/work_stealing.rs) (`FleetWorkQueue`).
- [`host/pocketbridge-core/src/fleet/mod.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/fleet/mod.rs) (`FleetCoordinator`).
- [`host/pocketbridge-host/src/cli/fleet.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/cli/fleet.rs) (`pocketbridge fleet`).

### 5. Ordered Implementation Tasks
1. Update `aggregate_results()` in `FleetWorkQueue`:
   - Sort completed chunks strictly by `chunk_id`.
   - Compute streaming SHA-256 across ordered chunk byte payloads.
   - For reduction workloads, aggregate associative metrics (sum, XOR, min, max).
2. Implement deduplication: ignore completed chunks whose `chunk_id` is already marked completed.
3. Test work-stealing concurrency across mock workers.
4. Execute physical multi-device verification using 2 connected Android devices (or 1 physical phone + 1 authorized emulator).

### 6. Dependencies and Blockers
Phase 1 & Phase 2. Requires two physical Android devices or one device + authorized emulator.

### 7. Required Automated Tests
- [`tests/fleet_tests.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/tests/fleet_tests.rs): Work-stealing concurrency, failover hot-unplug, and mock multi-worker execution.
- Deterministic record ordering test: assert chunk re-ordering does not alter final output digest.
- Deduplication test: assert duplicate chunk submissions are safely ignored.

### 8. Physical Hardware Acceptance Tests
- Run `pocketbridge fleet -a chunk_transform --records 1000000 --chunks 20` across 2 connected devices.
- Verify both devices complete chunks concurrently and throughput (records/sec) increases over single-device baseline.
- Unplug one device during execution: verify coordinator reports warning, requeues chunks, and successfully finishes job.

### 9. Measurable Definition of Done
Data-parallel workloads execute collaboratively across multiple physical devices with proven fault-tolerance against cable disconnection.

### 10. Risks and Rollback Options
- *Risk:* USB hub bandwidth saturation creates transfer bottlenecks.  
- *Rollback:* Scheduler increases chunk granularity (fewer, larger chunks) to amortize framing overhead.

### 11. Explicit Non-Goals
- Distributing an LLM across multiple phones.

---

## Phase 4 — Automatic Scheduling & Dynamic Resource Accounting

### 1. Goal and Rationale
Use empirical performance measurements, live device telemetry, memory limits, and Amdahl's law cost modeling to automatically select the optimal execution placement (`LocalOnly`, `RemoteOnly`, `Hybrid`, `Fleet`), incorporating anti-oscillation (hysteresis) for thermal governor limits and providing human-readable placement explanations.

### 2. Existing Code to Retain / Reuse
- [`host/pocketbridge-core/src/scheduler/cost_model.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/scheduler/cost_model.rs) ($T_{\text{local}} / (T_{\text{transfer}} + T_{\text{remote}})$).
- [`host/pocketbridge-core/src/scheduler/policy.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/scheduler/policy.rs) (Thermal and battery safety gates).
- [`host/pocketbridge-core/src/benchmark/`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/benchmark) (USB transport latency and throughput sweeps).

### 3. Exact Missing Functionality
- **Thermal Hysteresis & Anti-Oscillation:** Rapid thermal fluctuations must not cause scheduler thrashing. Implement a $2.0^{\circ}\text{C}$ deadband:
  - If battery temperature exceeds $40.0^{\circ}\text{C}$, scale offload ratio by $0.5\times$; do not restore full ratio until temperature cools below $38.0^{\circ}\text{C}$.
  - If temperature exceeds $42.0^{\circ}\text{C}$, decline offloading; do not resume remote execution until temperature cools below $39.0^{\circ}\text{C}$.
- **Configurable Policy Limits:** Read thermal thresholds and battery limits from `AppConfig` (`~/.pocketbridge/config.json`) rather than hardcoding constants.
- **Empirical Placement Validation:** Require empirical local-only vs. offloaded benchmarks to prove net speedup ($S > 1.05\times$) before remote dispatch.
- **Explainable Decision Rationale:** Output exact mathematical rationale for every placement decision.

### 4. Source Files and Modules Involved
- [`host/pocketbridge-core/src/scheduler/mod.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/scheduler/mod.rs).
- [`host/pocketbridge-core/src/coprocessor/partition.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/coprocessor/partition.rs).
- [`host/pocketbridge-host/src/tui/scheduler.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/tui/scheduler.rs).

### 5. Ordered Implementation Tasks
1. Enhance `CostModel` with payload transfer estimation:
   $$\text{TransferTime} = \frac{\text{PayloadBytes}}{\text{MeasuredLinkBandwidth}} + \text{MeasuredLinkRTT}$$
2. Implement thermal hysteresis state tracker in `SchedulerPolicy`.
3. Expose configurable thresholds in `AppConfig` (`thermal_throttle_temp_c`, `thermal_cutoff_temp_c`, `min_battery_percent`).
4. Format human-readable decision explanations in CLI and TUI.

### 6. Dependencies and Blockers
Phase 1, Phase 2, and Phase 3.

### 7. Required Automated Tests
- [`tests/scheduler_tests.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/tests/scheduler_tests.rs): Thermal hysteresis test (assert ratio stays throttled during intermediate cooldown), battery rejection, low compute-density rejection.
- Placement simulation tests: verify small tasks remain local and large tasks trigger hybrid offloading.

### 8. Physical Hardware Acceptance Tests
- Run `pocketbridge run -a chunk_transform --records 1000`: scheduler automatically selects `LocalOnly` (explaining transfer overhead penalty).
- Run `pocketbridge run -a chunk_transform --records 500000`: scheduler automatically selects `Hybrid` with calibrated split ratio.

### 9. Measurable Definition of Done
Scheduling decisions are explainable, dynamically adapt to live device thermals with hysteresis, and never offload workloads that run slower remotely.

### 10. Risks and Rollback Options
- *Risk:* Benchmark sweeps introduce delay before job execution.  
- *Rollback:* Cache benchmark results to disk; re-benchmark only when device re-connects.

### 11. Explicit Non-Goals
- Machine-learning-based predictive schedulers (keep model analytical and transparent).

---

## Phase 5 — Multi-Phone Model-Layer Parallelism (Feasibility Probe & Pipeline)

### 1. Goal and Rationale
Conduct an experimental feasibility probe on upstream `llama.cpp`'s multi-RPC capabilities (`v0.6.0-dev`, commit `62df181`), compare native multi-RPC against custom activation relay architectures, and implement a multi-phone layer pipeline allowing large models to be partitioned across Laptop $\to$ Phone 1 $\to$ Phone 2 over physical USB links, while strictly preserving the verified single-phone path.

### 2. Existing Code to Retain / Reuse
- Verified single-phone GGML RPC pipeline from Phase 2.
- [`host/pocketbridge-core/src/llm/partitioner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/partitioner.rs) (Two-device cut point planner).
- Compiled binaries in [`third_party/llama.cpp/`](file:///media/pirate/Shared/currently%20working/PocketBridge/third_party/llama.cpp).

### 3. Exact Missing Functionality
- **Upstream Multi-RPC Feasibility Probe:** Test exact command syntax:
  `llama-cli --model <model> --rpc 127.0.0.1:50052,127.0.0.1:50053 --split-mode layer -ts <w1>,<w2>`.
  Empirically determine whether `llama.cpp` deadlocks, drops connections, or pipelines smoothly across multiple RPC endpoints.
- **Architecture Selection Milestone:** Based on probe results, formally choose between:
  - Architecture A: Native Upstream Multi-RPC (if `llama.cpp` natively supports multiple endpoints cleanly).
  - Architecture B: Host-Mediated Activation Relay (if upstream multi-RPC deadlocks or requires peer-to-peer mobile networking).
- **N-Way Model Partitioning:** Extend `DistributedLayerPlan` in Rust to calculate multiple cut boundaries across $N \ge 2$ worker devices.

### 4. Source Files and Modules Involved
- [`host/pocketbridge-core/src/llm/partitioner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/partitioner.rs) (N-device partitioning).
- [`host/pocketbridge-core/src/ai/pipeline.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/ai/pipeline.rs) (`ModelPipelineConfig`).
- [`third_party/llama.cpp/`](file:///media/pirate/Shared/currently%20working/PocketBridge/third_party/llama.cpp) (Upstream multi-RPC evaluation).

### 5. Ordered Implementation Tasks
1. **Feasibility Milestone:** Spawn two local mock/test `ggml-rpc-server` instances on the host (`50052` and `50053`), run `llama-cli --rpc 127.0.0.1:50052,127.0.0.1:50053 --split-mode layer`, and record output, latency, and pipeline behavior.
2. Extend `DistributedLayerPlan` in Rust to calculate cut points:
   $[0 \dots k_0] \to \text{Host}, [k_0+1 \dots k_1] \to \text{Phone 1}, [k_1+1 \dots N-1] \to \text{Phone 2}$.
3. Build coordinator supervisor support for managing two remote RPC daemons and their associated port forwards.
4. Execute empirical trial with Mistral 7B partitioned across 2 phones.

### 6. Dependencies and Blockers
Phase 2 (Native Inference Supervisor) and Phase 3 (Multi-Device Transport). Requires two physical Android devices with sufficient RAM.

### 7. Required Automated Tests
- Multi-cut partitioner unit tests: verify memory constraints across 3 devices.
- RPC endpoint connection and timeout tests.

### 8. Physical Hardware Acceptance Tests
- Connect Laptop + 2 Android phones.
- Run multi-phone distributed inference.
- Verify activation tensors flow across both phones, tokens generate coherently, and no OOM crashes occur.

### 9. Measurable Definition of Done
Real distributed LLM inference executes across at least two physical phones and the host laptop in the same active session with verifiable device compute.

### 10. Risks and Rollback Options
- *Risk:* `llama.cpp` multi-RPC performance suffers severe pipeline bubbles.  
- *Rollback:* Fall back to single-phone inference + host; document latency bottlenecks transparently.

### 11. Explicit Non-Goals
- Speculative decoding with small draft models on phone (keep pipeline sequential first).

---

## Phase 6 — Workload Expansion (Single-Adapter Sequential: Whisper & Media)

### 1. Goal and Rationale
Extend the compute pool to high-compute, low-transfer media workloads by implementing **one workload adapter at a time**, beginning with offline speech-to-text (Whisper), followed by video transcoding (FFmpeg), requiring measured host-only baselines before claiming speedup and keeping planned plugins clearly marked.

### 2. Existing Code to Retain / Reuse
- [`host/pocketbridge-core/src/adapter/traits.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/adapter/traits.rs) (`WorkloadAdapter`).
- [`host/pocketbridge-core/src/plugin/catalog.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/plugin/catalog.rs) (Catalog metadata).

### 3. Exact Missing Functionality
- **Whisper Segmentation & Reconstruction:**
  - Split audio file into 30-second chunks with a 1.0-second context overlap to prevent word clipping at boundaries.
  - Reconstruct final transcript by aligning overlapping token sequences using sequence matching.
  - Accuracy comparison: compare generated transcript against local host reference (Word Error Rate / string equality).
- **Native Android Worker Engine:** Cross-compile `whisper.cpp` for `aarch64-linux-android` with ARM NEON support; deploy binary and GGUF model to `/data/local/tmp/pocketbridge/whisper/`.
- **Plugin Catalog Truthfulness:** `ai-whisper` remains classified as `Planned` until the native engine and adapter pass end-to-end physical verification.

### 4. Source Files and Modules Involved
- `host/pocketbridge-core/src/adapter/whisper.rs` (Audio segmentation and transcription adapter).
- `host/pocketbridge-core/src/adapter/ffmpeg.rs` (Video GOP slice adapter).
- [`worker-android/app/src/main/`](file:///media/pirate/Shared/currently%20working/PocketBridge/worker-android/app/src/main) (Packaging native binaries).

### 5. Ordered Implementation Tasks
1. Cross-compile `whisper.cpp` for Android ARM64 (`aarch64-linux-android`) with ARM NEON support.
2. Package `whisper.cpp` binary and tiny/base GGUF weights into `/data/local/tmp/pocketbridge/whisper/`.
3. Implement `WhisperAdapter` in Rust: chunk audio WAV into 30-second slices with 1s overlap, dispatch slices across connected phones, merge transcriptions.
4. Measure host-only baseline on laptop CPU; measure hybrid offloaded duration; calculate empirical speedup.
5. Only after Whisper is verified, investigate video transcoding (`ffmpeg`).

### 6. Dependencies and Blockers
Phase 2 (Lifecycle) and Phase 4 (Scheduler).

### 7. Required Automated Tests
- Transcription parity test: compare phone transcription output against host transcription.
- Audio chunk overlap alignment and concatenation test.

### 8. Physical Hardware Acceptance Tests
- Offload a 2-minute audio file to Samsung S25 Ultra via `pocketbridge run -a whisper -i sample.wav`.
- Verify accurate text transcription returned in TUI and recorded in task history.
- Confirm hybrid speedup $S \ge 1.3\times$ over host CPU alone.

### 9. Measurable Definition of Done
`ai-whisper` executes on physical mobile hardware through the standard adapter interface, producing accurate text with measured speedup over host baseline.

### 10. Risks and Rollback Options
- *Risk:* Mobile thermal throttling during long audio files.  
- *Rollback:* Scheduler limits batch length or scales down concurrency.

### 11. Explicit Non-Goals
- Real-time live microphone streaming; 3D rendering (Blender).

---

## Phase 7 — Long-Running Reliability, Security & Release Readiness

### 1. Goal and Rationale
Harden security boundaries, conduct multi-hour stress testing, verify panic-safe terminal restoration, complete documentation, and deliver the production Version 1.0 release.

### 2. Existing Code to Retain / Reuse
- Entire codebase, test suites, and documentation.

### 3. Exact Missing Functionality
- 4-hour continuous soak test automation.
- Complete user installation guide and hardware acceptance troubleshooting manual.

### 4. Source Files and Modules Involved
- Entire repository.

### 5. Ordered Implementation Tasks
1. Conduct 4-hour soak test: continuously alternate batch jobs and LLM inference across devices.
2. Monitor memory RSS and open file descriptors on host and phone: verify zero memory growth.
3. Validate panic-safe terminal restoration under abrupt SIGTERM and panic triggers.
4. Finalize `README.md`, `docs/`, and publish release artifacts.

### 6. Dependencies and Blockers
All prior phases (0 through 6).

### 7. Required Automated Tests
- Full regression suite: all 196+ tests passing.
- 1,000-iteration memory leak stress test.

### 8. Physical Hardware Acceptance Tests
- 4-hour uninterrupted hardware run with Samsung S25 Ultra over USB.
- Zero crashes, zero socket lockups, zero unhandled errors.

### 9. Measurable Definition of Done
The system passes continuous stress testing, operates safely within mobile thermal boundaries, and provides complete, reproducible documentation for external developers.
