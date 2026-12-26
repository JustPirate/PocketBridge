<!-- v1.0.0-status-banner -->
> **Historical Backlog Snapshot (October 30, 2026 — Superseded by `v1.0.0`):** Backlog items below are preserved for traceability; core readiness, security, zero-ADB transport, UI polish, plugins, CI, and packaging are complete in `v1.0.0`. Remaining release-publishing checks and optional post-1.0 items live in [TODO.md](../TODO.md). For current `v1.0.0` documentation, see [README.md](../README.md), [ARCHITECTURE.md](ARCHITECTURE.md), [PROTOCOL.md](PROTOCOL.md), [SECURITY.md](SECURITY.md), [ROADMAP.md](ROADMAP.md), and [TODO.md](../TODO.md).

---

# PocketBridge — Prioritized Implementation Backlog

**Document Version:** 1.2.0 (Post-Audit Finalized)  
**Status:** Active Prioritized Backlog  
**Architect:** Senior Distributed-Systems Architect & Technical Project Planner  
**Repository:** `/media/pirate/Shared/currently working/PocketBridge`  

---

## 📋 Task Classification Scheme

- **P0 (Correctness, Safety & Foundational Blockers):** Blocks correctness, data safety, memory/thermal invariants, or core execution. Must be addressed before progressing.
- **P1 (Next Meaningful End-to-End Milestone):** Essential tasks required to achieve the next verified milestone (Milestone 1.0 / Phase 1 & 2).
- **P2 (Broader Functionality & Operational Quality):** Robustness, multi-device work-stealing, explainable scheduling with hysteresis, and error recovery.
- **P3 (Future Enhancements & Post-v1.0 Roadmap):** Workload expansions (Whisper, FFmpeg), multi-phone LLM feasibility probes, and optional optimizations.

---

## 🎯 Smallest Next Milestone: Milestone 1.0 — Unified Host-Worker Native Compute & Inference Session

**Objective:** Re-attach the Samsung Galaxy S25 Ultra over USB, establish persistent hardware identity, correct the scaffolded `pocketbridge exec` path, implement destination-aware disk quota safety checks, port LLM inference orchestration natively into the Rust coordinator (`pocketbridge-core`) with explicit process ownership and targeted PID cleanup, and run both an image batch and a 7B LLM inference session natively through the Rust engine with zero shell scripts, zero crashes, and zero leaks.

---

## 🛠️ Prioritized Backlog Items

### P0 — Correctness, Safety & Foundational Blockers

#### [P0-1] Destination-Aware Storage Safety Preflight Guard
- **Classification:** P0 (Safety Blocker)
- **Relevant Files:**
  - [`host/pocketbridge-core/src/llm/runner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/runner.rs)
  - [`host/pocketbridge-core/src/plugin/manager.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/plugin/manager.rs)
  - [`host/pocketbridge-host/src/config.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/config.rs)
- **Dependencies:** None.
- **Expected Outcome:** Replace blanket 2 GB write restrictions with destination-aware checks:
  $$\text{FreeSpace}(\text{TargetMount}) \ge \text{EstimatedWriteSize} + \text{ConfigurableSafetyMargin}$$
  Protect root (`/`, 1.2 GB free) and Shared (`/media/pirate/Shared`, 1.2 GB free) by permitting small configuration/log writes ($< 50\text{ MB}$) while reserving a $500\text{ MB}$ OS safety buffer. Enforce that large artifact operations (GGUF model downloads, heavy builds) must target partitions with $\ge 5.0\text{ GB}$ available space (e.g. `/run/media/pirate/New Volume/`).
- **Verification Method:** Unit test asserting small config writes succeed on root, while large model writes on constrained partitions are rejected with explicit guidance.
- **Completion Criterion:** Preflight check halts execution with exit code 1 if a write exceeds destination space or violates safety margins.

#### [P0-2] Physical Device Re-Connection & Identity Probe
- **Classification:** P0 (Foundational Blocker)
- **Relevant Files:**
  - [`host/pocketbridge-core/src/transport/adb.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/transport/adb.rs)
  - [`host/pocketbridge-host/src/cli/profile.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/cli/profile.rs)
- **Dependencies:** Physical USB-C cable connection with Samsung Galaxy S25 Ultra.
- **Expected Outcome:** `adb devices -l` detects the authorized Samsung S25 Ultra. `pocketbridge profile` successfully retrieves real hardware specs, available RAM, and battery/thermal status.
- **Verification Method:** Run `cargo run --manifest-path host/Cargo.toml --bin pocketbridge -- profile` and verify exit code 0 with genuine telemetry.
- **Completion Criterion:** Command outputs model `SM-S938B`, serial `RZCY10KPY2L`, SoC `SM8750`, battery %, charging state, and thermal status directly from connected hardware.

#### [P0-3] Correct Scaffolded `pocketbridge exec` Behavior
- **Classification:** P0 (Correctness / Integrity Blocker)
- **Relevant Files:**
  - [`host/pocketbridge-host/src/cli/exec.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/cli/exec.rs)
  - [`host/pocketbridge-core/src/universal/`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/universal)
- **Dependencies:** None.
- **Expected Outcome:** Remove misleading claims that arbitrary Linux binaries (`tr`, `awk`, `grep`) can execute remotely on Android. Restrict `exec` to pre-registered data transformation adapters or structured stream filtering. If remote execution is attempted for an unregistered binary, fail early with clear diagnostic explanation rather than failing mid-stream.
- **Verification Method:** Run `pocketbridge exec -s line -- tr '[:lower:]' '[:upper:]'` and verify correct local stream execution and clear error messaging for unsupported remote execution.
- **Completion Criterion:** Code does not bail out with unexpected runtime errors; documentation and CLI help explicitly describe supported streaming filters.

#### [P0-4] Native Rust LLM Inference Supervisor (De-Shelling `deploy_and_run.sh`)
- **Classification:** P0 (Foundational Architecture Blocker)
- **Relevant Files:**
  - [`host/pocketbridge-core/src/llm/runner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/runner.rs)
  - [`host/pocketbridge-core/src/llm/mod.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/mod.rs)
  - [`host/pocketbridge-host/src/cli/model.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/cli/model.rs)
  - [`host/pocketbridge-host/src/tui/inference.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/tui/inference.rs)
  - Preserved fallback: [`scripts/deploy_and_run.sh`](file:///media/pirate/Shared/currently%20working/PocketBridge/scripts/deploy_and_run.sh)
- **Dependencies:** P0-1, P0-2.
- **Expected Outcome:** The Rust coordinator directly manages ADB binary push, launches `ggml-rpc-server` while recording its specific PID, forwards port `50052`, spawns `llama-cli` as a managed `tokio::process::Child`, streams tokens asynchronously, and implements explicit `shutdown().await` to kill the recorded PID and remove port forwards without relying on broad `pkill -f` or asynchronous `Drop`.
- **Verification Method:** Execute `pocketbridge model run /run/media/pirate/New Volume/models/Mistral-7B-Instruct-v0.3-Q4_K_M.gguf --prompt "Hello"` directly from CLI and verify generated tokens and zero orphaned processes.
- **Completion Criterion:** Distributed inference starts, streams tokens, and terminates cleanly via native Rust process management with exit code 0; on-device RPC server is terminated cleanly by exact PID.

---

### P1 — Required for Next Meaningful Milestone (Phase 1 & 2)

#### [P1-1] Persistent Multi-Device Identity & Port Lifecycle Manager
- **Classification:** P1
- **Relevant Files:**
  - [`host/pocketbridge-core/src/fleet/manager.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/fleet/manager.rs)
  - [`host/pocketbridge-core/src/fleet/mod.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/fleet/mod.rs)
- **Dependencies:** P0-2.
- **Expected Outcome:** `DeviceRegistry` tracks workers by hardware serial (`ro.serialno`) rather than transient array indexes. Quarantines unauthorized/offline devices. Allocates port pairs (`9876+N`, `50052+N`), detects port collisions, and guarantees clean teardown on disconnect.
- **Verification Method:** Connect/disconnect device; assert device registry reflects current state without hanging or panicking.
- **Completion Criterion:** Reconnecting a device re-associates its existing historical telemetry without creating duplicate entries or confusing port forwards.

#### [P1-2] Worker Capability Handshake Protocol
- **Classification:** P1
- **Relevant Files:**
  - [`host/pocketbridge-core/src/protocol/messages.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/protocol/messages.rs)
  - [`worker-android/app/src/main/java/com/pocketbridge/worker/WorkerService.kt`](file:///media/pirate/Shared/currently%20working/PocketBridge/worker-android/app/src/main/java/com/pocketbridge/worker/WorkerService.kt)
- **Dependencies:** P0-2.
- **Expected Outcome:** During `HELLO` handshake, the Android worker transmits its list of precompiled, callable engines (`chunk_transform`, `image_batch`, `data_analytics`). Host verifies engine presence before dispatching tasks.
- **Verification Method:** Handshake test asserting received capability list matches installed APK engines.
- **Completion Criterion:** Coordinator rejects dispatching an unsupported adapter with `JOB_REJECTED (CAPABILITY_UNSUPPORTED)` before transferring input data.

#### [P1-3] Physical Verification of `image_batch` and `data_analytics`
- **Classification:** P1
- **Relevant Files:**
  - [`host/pocketbridge-core/src/adapter/image_batch.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/adapter/image_batch.rs)
  - [`host/pocketbridge-core/src/adapter/data_analytics.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/adapter/data_analytics.rs)
  - [`worker-android/app/src/main/java/com/pocketbridge/worker/WorkerService.kt`](file:///media/pirate/Shared/currently%20working/PocketBridge/worker-android/app/src/main/java/com/pocketbridge/worker/WorkerService.kt)
- **Dependencies:** P0-2, P1-2.
- **Expected Outcome:** Execute hybrid concurrent runs of `image_batch.v1` and `data_analytics.v1` over physical USB. Verify result correctness (pixel formats for images, associative reduction for analytics) and record speedup against laptop-only execution.
- **Verification Method:** Run `pocketbridge run -a image_batch --records 1000 --hybrid` and `pocketbridge run -a data_analytics --records 100000 --hybrid`.
- **Completion Criterion:** Both tasks complete with exit code 0 on connected hardware; result correctness is mathematically verified; telemetry records concurrent compute duration.

#### [P1-4] Asynchronous Token Streaming in TUI Inference Screen
- **Classification:** P1
- **Relevant Files:**
  - [`host/pocketbridge-host/src/tui/inference.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/tui/inference.rs)
  - [`host/pocketbridge-core/src/llm/runner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/runner.rs)
- **Dependencies:** P0-4.
- **Expected Outcome:** As tokens are generated by `llama-cli`, stream them into TUI Screen 3 without blocking terminal rendering.
- **Verification Method:** Run distributed inference from TUI Screen 3 and observe smooth, non-blocking token updates.
- **Completion Criterion:** TUI updates smoothly at $> 5\text{ tok/s}$ without UI freezing; `Esc` key cancels execution and restores terminal cleanly.

---

### P2 — Broader Functionality & Operational Quality (Phase 3 & 4)

#### [P2-1] Two-Device Physical Fleet Verification & Deduplication
- **Classification:** P2
- **Relevant Files:**
  - [`host/pocketbridge-core/src/fleet/work_stealing.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/fleet/work_stealing.rs)
  - [`host/pocketbridge-host/src/cli/fleet.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/cli/fleet.rs)
- **Dependencies:** P1-1, and a second Android device or virtualized worker.
- **Expected Outcome:** Run `pocketbridge fleet` with 2 workers. Confirm work-stealing queue distributes chunks across both ports (`9876` and `9877`), handles duplicate late arrivals safely, sorts records deterministically, and aggregates final results.
- **Verification Method:** Run `pocketbridge fleet -a chunk_transform --records 200000 --chunks 10`.
- **Completion Criterion:** Both workers complete at least 2 chunks; cable unplug mid-job triggers successful failover and complete result recovery.

#### [P2-2] Thermal Governor with Anti-Oscillation (Hysteresis)
- **Classification:** P2
- **Relevant Files:**
  - [`host/pocketbridge-core/src/scheduler/policy.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/scheduler/policy.rs)
  - [`host/pocketbridge-core/src/coprocessor/partition.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/coprocessor/partition.rs)
  - [`host/pocketbridge-host/src/config.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/config.rs)
- **Dependencies:** P0-2.
- **Expected Outcome:** Configurable thermal thresholds in `AppConfig`. Anti-oscillation ($2.0^{\circ}\text{C}$ deadband): scaling ratio down at $40.0^{\circ}\text{C}$ and requiring cooling to $\le 38.0^{\circ}\text{C}$ before restoring full offloading; cutoff at $42.0^{\circ}\text{C}$ requiring cooling to $\le 39.0^{\circ}\text{C}$.
- **Verification Method:** Unit test verifying ratio reduction and hysteresis state transitions under fluctuating temperatures.
- **Completion Criterion:** No decision thrashing during intermediate temperature fluctuations.

#### [P2-3] Explainable Scheduler Rationale Output
- **Classification:** P2
- **Relevant Files:**
  - [`host/pocketbridge-core/src/scheduler/cost_model.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/scheduler/cost_model.rs)
  - [`host/pocketbridge-host/src/cli/run.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-host/src/cli/run.rs)
- **Dependencies:** P2-2.
- **Expected Outcome:** Scheduler prints clear analytical rationale for placement decisions ($T_{\text{local}}$ vs. $T_{\text{transfer}} + T_{\text{remote}}$).
- **Verification Method:** Run small task ($< 1,000$ items) and verify output explains why it stayed local; run large task and verify output explains speedup gain.
- **Completion Criterion:** User sees explicit mathematical speedup estimation before dispatch.

---

### P3 — Future Enhancements & Post-v1.0 Roadmap (Phase 5 & 6)

#### [P3-1] Upstream llama.cpp Multi-RPC Feasibility Probe
- **Classification:** P3
- **Relevant Files:**
  - [`host/pocketbridge-core/src/llm/partitioner.rs`](file:///media/pirate/Shared/currently%20working/PocketBridge/host/pocketbridge-core/src/llm/partitioner.rs)
  - [`third_party/llama.cpp/`](file:///media/pirate/Shared/currently%20working/PocketBridge/third_party/llama.cpp)
- **Dependencies:** P2-1, P0-4.
- **Expected Outcome:** Empirically probe upstream `llama.cpp` (`v0.6.0-dev`, commit `62df181`) with `--rpc 127.0.0.1:50052,127.0.0.1:50053 --split-mode layer` across two local test endpoints. Determine if upstream supports multi-endpoint pipelining or deadlocks.
- **Verification Method:** Test multi-endpoint RPC with two simulated local servers and record execution behavior.
- **Completion Criterion:** Formal technical decision report determining whether native multi-RPC or custom activation relay will be built.

#### [P3-2] Sequential Workload Expansion: Audio Whisper Adapter
- **Classification:** P3
- **Relevant Files:**
  - `host/pocketbridge-core/src/adapter/whisper.rs`
  - `worker-android/.../runtime/WhisperEngine.kt`
- **Dependencies:** P1-2.
- **Expected Outcome:** Package lightweight `whisper.cpp` ARM64 binary to phone. Implement audio chunking with 1.0s context overlap, transcription sequence reconstruction, and accuracy comparison against host baseline.
- **Verification Method:** Transcribe a test audio file and compare output against local reference.
- **Completion Criterion:** `ai-whisper` executes on physical mobile hardware and demonstrates measured speedup over host baseline.

#### [P3-3] Parallel FFmpeg Video Transcode Slice Chunking
- **Classification:** P3
- **Relevant Files:**
  - `host/pocketbridge-core/src/adapter/ffmpeg.rs`
- **Dependencies:** P3-2.
- **Expected Outcome:** Slice MP4 video by keyframes, send chunks to Android phone for hardware-accelerated H.264/H.265 encoding, concatenate on host.
- **Verification Method:** Encode a 1-minute video clip across laptop and phone; verify output playability and video integrity.
- **Completion Criterion:** Transcoded video plays without frame drops or audio desync.

---

### P1 — Next Immediate Milestone: Zero-Friction Transparent Workload Interception & Cockpit Redesign

#### [P1-COCKPIT-1] Complete Removal of TUI Tab 3 (Inference Tab)
- **Classification:** P1 (Immediate UX Simplification)
- **Relevant Files:**
  - `host/pocketbridge-host/src/tui/inference.rs` (Delete completely)
  - `host/pocketbridge-host/src/tui/app.rs`
  - `host/pocketbridge-host/src/tui/mod.rs`
- **Expected Outcome:** Remove manual inference screen, file pickers, sliders, and prompt input boxes. Re-index screens and shortcuts cleanly.

#### [P1-COCKPIT-2] Central Cockpit Dashboard Redesign
- **Classification:** P1 (Core UX Redesign)
- **Relevant Files:**
  - `host/pocketbridge-host/src/tui/dashboard.rs`
  - `host/pocketbridge-host/src/tui/app.rs`
- **Expected Outcome:** Dashboard Screen 1 serves as the master cockpit: Host specs (CPU/RAM), Connected Phone Fleet (Battery, Thermals, Free RAM), and 1-click Plugin Toggles (`[✓] LLM Auto-Split: LISTENING`, `[ ] Rendering Dispatcher`).

#### [P1-COCKPIT-3] Transparent Ollama Gateway Interceptor
- **Classification:** P1 (Core Capability)
- **Relevant Files:**
  - `host/pocketbridge-core/src/llm/`
  - `host/pocketbridge-host/src/`
- **Expected Outcome:** Zero-touch HTTP proxy listening on port 11434. Automatically catches `ollama run <model>`, reads model weights, partitions transformer layers with `partitioner.rs`, boots the phone's `ggml-rpc-server` over USB-C, and streams tokens directly back to the user's Ollama terminal session.

#### [P1-COCKPIT-4] Pluggable Rendering Dispatcher Architecture
- **Classification:** P1 (Workload Expansion)
- **Expected Outcome:** Architectural interfaces for intercepting 3D/video render tasks (Blender/FFmpeg) and dividing tiles/frames across devices.
