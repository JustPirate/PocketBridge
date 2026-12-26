<!-- v1.0.0-status-banner -->
> **Historical Request Log (October 2026):** Original development request preserved verbatim for provenance. All `v1.0.0` milestones (zero-ADB AOA 2.0 + LAN pairing, auth, gateway, render dispatcher, 7 plugins, signed APK, Linux packaging, CI) are now complete on `main`. For current `v1.0.0` documentation, see [README.md](README.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/PROTOCOL.md](docs/PROTOCOL.md), [docs/SECURITY.md](docs/SECURITY.md), [docs/ROADMAP.md](docs/ROADMAP.md), and [TODO.md](TODO.md).

---

# Original User Request

## Initial Request — 2026-10-16T04:43:42Z

Implement direct Android Open Accessory (AOA 2.0) USB protocol in PocketBridge for high-throughput, driverless bulk data transfers between the Linux host and the connected Android worker (Samsung Galaxy S25 Ultra / SM-S938B), bypassing ADB daemon overhead to maximize USB transfer speeds with production-grade reliability.

Working directory: /media/pirate/Shared/currently working/PocketBridge
Integrity mode: development

## Verification Resources
- Attached physical Android hardware: Samsung Galaxy S25 Ultra (`RZCY10KPY2L`, `model: SM_S938B`) authorized via USB.
- Host workspace test harness: `cargo test` in `host/`
- Android Gradle build toolchain: `./gradlew assembleDebug` in `worker-android/`
- Existing wire framing: `host/pocketbridge-core/src/protocol/framing.rs`
- Existing benchmark runner: `host/pocketbridge-core/src/runner/benchmark.rs`

## Requirements

### R1. Direct Android Open Accessory (AOA 2.0) Protocol Handshake & Transport
Implement direct USB communication using the Android Open Accessory 2.0 protocol between the Linux host and the Android worker service. The host must detect compatible Android devices, perform the AOA control transfer handshake to switch the device into accessory mode, and establish bidirectional raw bulk transfer endpoints.

### R2. Unified Dual-Transport Abstraction with Automatic Fallback
Integrate AOA into a unified transport layer that automatically attempts direct high-throughput AOA USB bulk transfer first, and transparently falls back to the existing ADB TCP socket tunnel if AOA mode is unavailable or accessory permissions are not granted. Existing compute adapters, job lifecycles, and streaming framing must operate identically over either transport.

### R3. Production Reliability, State Management, and Fault Recovery
Ensure production-grade error handling across device unplug events, cable disconnects, and transfer cancellations without process crashes or resource leaks. Both host and worker must properly recycle USB endpoints, release file descriptors, and cleanly transition connection state machines.

### R4. Throughput Benchmarking & Live Hardware Validation
Provide an end-to-end throughput measurement tool comparing transfer bandwidth and latency between direct AOA bulk streaming and ADB socket forwarding, empirically validating data transfer integrity and throughput on the connected physical device.

## Acceptance Criteria

### Protocol & Build Integrity
- [ ] Android worker APK builds cleanly without errors (`./gradlew assembleDebug`).
- [ ] All host workspace unit and integration tests pass cleanly (`cargo test`).

### Dual-Transport & Fallback Functionality
- [ ] Host successfully detects the attached Android device and negotiates the AOA accessory handshake.
- [ ] When AOA accessory mode is active, bidirectional bulk transfers stream framed payloads without data loss.
- [ ] When AOA mode is declined or unavailable, client automatically falls back to ADB socket tunneling without failing the task.

### Fault Tolerance & Reliability
- [ ] Mid-transfer disconnection or abrupt cancellation releases USB claims and file descriptors without panics or hung processes.
- [ ] Reconnecting the device allows immediate session re-establishment.

### Empirical Verification & Data Parity
- [ ] 100 MB payload transfer over AOA matches bit-for-bit SHA-256 digest between host and Android worker.
- [ ] Benchmark utility executes on the connected Galaxy S25 Ultra and outputs transfer speed comparison (MB/s and RTT latency).


## 2026-10-16T08:48:36Z

System server restarted. Please resume teamwork orchestration from the current state (Milestone 2 host AOA transport and live hardware benchmarking).


## 2026-10-16T22:51:36Z

Execute a real split-inference workload in PocketBridge using both the Arch Linux laptop host and the connected Samsung Galaxy S25 Ultra worker concurrently in the same inference session, with verifiable per-device compute evidence. If the currently installed model cannot run across both devices due to memory or runtime limits, reduce the model to a smaller viable model to ensure genuine dual-device execution.

Working directory: /media/pirate/Shared/currently working/PocketBridge
Integrity mode: development

## Requirements

### R1. Distributed Split Inference Execution
Execute a single inference session partitioned across the Arch Linux host and the connected Samsung Galaxy S25 Ultra worker, such that both devices perform verified, nontrivial computation for the same inference pass using the locally installed Ollama model. If the installed model (e.g., 27B) cannot fit or run across both devices due to memory or runtime constraints, reduce to a smaller viable model to ensure both devices execute together.

### R2. Intermediate Tensor & Activation Exchange
Transfer intermediate execution data (tensors/activations) across the existing PocketBridge transport between the host and mobile device, recombining partitioned computations to produce a coherent, complete model response.

### R3. Empirical Telemetry & Operation Logging
Capture concrete execution evidence demonstrating which operations/layers executed on each device, intermediate transfer latency overhead, total end-to-end inference time, and token generation speed.

### R4. Adaptive Model Sizing & Fallback
Prioritize running the existing locally installed model; however, if hardware, memory, or runtime constraints block split execution on both devices, automatically acquire or configure the smallest viable compatible model that satisfies the dual-device execution requirement.

## Verification Resources
- Host runtime: Arch Linux laptop with local Ollama service and installed model.
- Worker: Connected Android device (Samsung Galaxy S25 Ultra via ADB).
- Repository test harness and deployment: /media/pirate/Shared/currently working/PocketBridge/scripts/deploy_and_run.sh and /media/pirate/Shared/currently working/PocketBridge/verification_report.md.

## Acceptance Criteria

### Dual-Device Compute Verification
- [ ] Both host and Android worker perform verified, nontrivial computation during the same inference session.
- [ ] Worker device executes actual model computations, not merely communication, tokenization, monitoring, or simulated work.
- [ ] Host device executes actual model computations during the same session.
- [ ] Final output is generated by the real model inference pass without mocks, synthetic fallbacks, or hardcoded text.
- [ ] If the primary model exceeds memory limits, a reduced model is successfully used to achieve verified dual-device execution.

### Telemetry & Diagnostics
- [ ] Execution logs definitively isolate and demonstrate which operations ran on each device.
- [ ] Transfer overhead, per-device execution time, total inference time, and token generation speed are empirically measured and logged.


## 2026-10-19T17:14:42Z

# Teamwork Project Prompt — Draft

> Status: Launched
> Goal: Craft prompt → get user approval → delegate to teamwork_preview
> Requested team: [none — teamwork routes from the description]

Implement and validate PocketBridge's multi-device data-parallel cluster scheduler, dynamic work-stealing engine, disconnect recovery, and deterministic result verification across a Linux host and Android phones.

Working directory: /media/pirate/Shared/currently working/PocketBridge
Integrity mode: development

---

## 1. Repository-First Audit & Baseline

Before implementing or redesigning any component, the team must inspect existing code and reconcile findings with `PHASES.md` and `docs/IMPLEMENTATION_ROADMAP.md`:

### Subsystem Verification Status
- **Protocol Framing & Envelopes (`host/pocketbridge-core/src/protocol/`):**
  - *Status:* `Implemented & Verified` (length-prefixed framing, `Envelope`, `MessageKind`, passing unit/integration tests).
- **Local Workload Execution & Reference Transforms (`host/pocketbridge-core/src/adapter/`):**
  - *Status:* `Implemented & Verified` (multithreaded `execute_chunk_transform`, `image_batch` pipeline, adapter registry).
- **Destination Storage Guards (`host/pocketbridge-core/src/storage.rs`):**
  - *Status:* `Implemented & Verified` (destination-aware capacity preflight, OS reserve preservation).
- **Fleet Work Queue (`host/pocketbridge-core/src/fleet/work_stealing.rs`):**
  - *Status:* `Incomplete` (in-memory push, steal, and worker requeue exist; missing lease generation/attempt tracking, timeout expiration, lease renewal, and duplicate chunk completion suppression).
- **Result Aggregation (`FleetWorkQueue::aggregate_results`):**
  - *Status:* `Incomplete / Flawed` (hashes chunk hex SHA-256 strings together rather than verifying reconstructed output data stream against reference).
- **Device Discovery & Port Management (`host/pocketbridge-core/src/fleet/manager.rs`):**
  - *Status:* `Scaffolded` (calls `adb devices -l` and blindly increments port forward `9876+N`; lacks collision detection, hardware serial normalization, stale forward cleanup on reconnect, capability handshake verification, and session isolation).
- **Fleet Coordinator (`host/pocketbridge-core/src/fleet/mod.rs`):**
  - *Status:* `Implemented but Unverified on Physical USB` (creates per-chunk TCP connections on loopback; lacks worker lease timeouts, heartbeat health monitoring, and connection pooling).
- **Android Worker Runtime (`worker-android/`):**
  - *Status:* `Implemented but Unverified on Physical USB` (`WorkerService.kt`, `DataAnalyticsEngine.kt`, `ImageBatchEngine.kt` exist; untested across multi-device USB hubs).

*Rule: Do not rewrite working functionality simply because it is mentioned in requirements. Preserve existing functional paths and tests.*

---

## 2. Explicit Prerequisites

1. **Repository Safety & Regression Baseline:**
   - Preserve all uncommitted user changes in the working tree.
   - Run the Stage A baseline exactly as specified: independently execute `cargo test --workspace --manifest-path host/Cargo.toml` and `cargo clippy --workspace --manifest-path host/Cargo.toml -- -D warnings`. Record actual passing test counts and Clippy results; do not assume 222 tests pass.
   - If either baseline command fails, stop immediately and report the failure before making any application-code changes.
   - Maintain storage safety rules: never write large test dumps ($\ge 50\text{ MB}$) to `/` or `/media/pirate/Shared`.
2. **Device Identity, Reconnects & Capability Handshake:**
   - Worker nodes must be uniquely identified by immutable hardware serials (`ro.serialno` or ADB serial). If a trustworthy device serial is unavailable, quarantine the device; never substitute a transient array index as its persistent identity.
   - Reconnecting devices must invalidate stale sessions, tear down old port forwards, and re-authenticate via the `HELLO` handshake before new sessions or work can be accepted.
   - Disconnected or unauthorized workers must be marked offline immediately and cannot receive new work.
   - Enforce genuine, callable capabilities during the `HELLO` handshake.
3. **Hardware Connectivity Gate:**
   - Inspect live ADB connectivity (`adb devices -l`).
   - Do not assume multiple physical phones are attached. If insufficient hardware is connected, halt at the physical test gate and report the exact blocker without faking test results.

---

## 3. Scope Boundaries & Constraints

- **In Scope:**
  - Data-parallel fleet execution, dynamic work-stealing, lease-based task tracking with attempt generations, worker disconnect/stall recovery, and deterministic result validation for `chunk_transform` and `image_batch`.
  - Multi-device port management, collision prevention, reconnect session invalidation, and capability matching.
- **Out of Scope (Explicit Non-Goals):**
  - Multi-phone LLM layer inference or distributed model pipelining.
  - Whisper audio transcription, media rendering plugins, or new plugin runtimes.
  - Arbitrary remote binary execution (must remain cleanly rejected with explanatory guidance).

---

## 4. Incremental Implementation Stages

Implementation must proceed strictly through these ordered stages. Do not advance to a subsequent stage if the current stage fails:

### Stage A — Baseline & Repository Safety
- Inspect git status, confirm disk space on target mounts, and run the complete workspace test suite and linter:
  ```bash
  cargo test --workspace --manifest-path host/Cargo.toml
  cargo clippy --workspace --manifest-path host/Cargo.toml -- -D warnings
  ```
- Record actual test counts and Clippy results; do not assume 222 tests pass. If either baseline command fails, stop immediately before making any application-code changes.
- Ensure all test artifacts target `/tmp` or external storage with destination checks.
- Preserve all existing working-tree modifications throughout.

### Stage B — Stable Worker Identity, Reconnect Invalidation & Isolated Sessions
- Refactor `FleetManager` to key worker nodes strictly by immutable hardware serials. If serial resolution fails, quarantine the node.
- Reconnection Handling: when a previously known serial reconnects, invalidate any residual session handle, remove stale port forwards (`adb forward --remove tcp:<port>`), allocate an available collision-free port, and establish a clean connection.
- Ensure unauthorized, offline, or quarantined workers are strictly excluded from dispatch.
- Provide clean session teardown that removes active forwards and closes sockets on disconnect.

### Stage C — Lease Ownership, Generation Tracking, Timeout Watchdog & Deduplication
- Tag work chunks with immutable `(job_id, chunk_id)` tuples.
- Introduce an attempt generation identifier: every lease assignment receives a monotonically increasing `attempt_id` (or `generation: u64`).
- Define the authoritative state transition:
  $$\text{Pending} \xrightarrow{\text{steal(serial, attempt\_id)}} \text{InFlight(attempt\_id)} \xrightarrow{\text{commit(attempt\_id, result)}} \text{Committed}$$
- Bounded Recovery & Timeout Policies:
  - Configurable defaults and test targets (not unconditional physical hardware guarantees): lease duration (default: 5,000 ms), heartbeat interval (default: 2,500 ms), cancellation deadline (test target: $\le 500\text{ ms}$), reassignment latency (test target: $\le 100\text{ ms}$), and retry budget (default: maximum 3 retries per chunk).
  - Health & Disconnect Distinction: Distinguish a suspected worker timeout (missed heartbeats, unacknowledged lease) from a confirmed disconnect (socket EOF, ADB device offline). Prevent new chunk assignments to any worker flagged as unhealthy.
  - Timeout Watchdog: if a worker misses heartbeats or exceeds its lease deadline, expire the lease, increment chunk retry counter, transition back to `Pending`, and re-dispatch to a healthy worker. Expired attempts are strictly forbidden from committing results.
  - Retry Budget Exhaustion: if a chunk fails after its maximum retry budget (or if all workers disconnect), fail the job explicitly with a detailed failure report; do not loop indefinitely.
- Result Commitment & Late Result Suppression:
  - A result can only be committed if its `attempt_id` matches the current active `InFlight` lease.
  - Late results from expired or superseded attempts are dropped idempotently without overwriting a committed chunk or altering job state.
- Job Cancellation:
  - Cancelling a job immediately marks pending and in-flight chunks as cancelled, aborts worker requests, and releases all leases within the configured cancellation deadline ($\le 500\text{ ms}$ test target).

### Stage D — Deterministic Workload-Specific Result Validation
- **`chunk_transform` Validation:**
  - Reconstruct transformed chunk records in strict `chunk_id` sequence.
  - Stream concatenated output bytes through SHA-256 and compare directly against a single-worker reference execution over identical input parameters.
  - Reject flawed logic that hashes independent chunk SHA-256 strings together.
- **`image_batch` Validation:**
  - Reassemble output manifests, verifying total processed images, dimensions, format integrity, and per-image transform digests against expected specifications.

### Stage E — Concurrency & Fault-Tolerance Acceptance Tests
- Run automated simulation tests utilizing deterministic fault injection (simulated worker packet drops, injected delays, and programmatic socket disconnects) rather than relying on timing-sensitive tests alone.
  - In deterministic fault-injection tests, verify the configured cancellation ($\le 500\text{ ms}$) and reassignment ($\le 100\text{ ms}$) deadlines using controlled clocks or synchronization where practical.
- Physical Multi-Device Validation (when $\ge 2$ physical devices attached):
  - In physical tests, measure and report actual real-world network, ADB, and OS latency separately (do not assume theoretical fault-injection deadlines apply unconditionally to physical hardware).
  - Demonstrate concurrent execution on two actual worker devices.
  - Demonstrate mid-job physical disconnect: physically disconnect one device, verify the surviving device (or host fallback) re-leases in-flight chunks, and assert that final reassembled SHA-256 matches the reference.
  - Benchmark throughput against a single-worker baseline under identical workload parameters.
- If physical hardware is unavailable, cleanly pass automated fault-injection tests and document physical tests as blocked at the hardware acceptance gate.

---

## 5. Correctness Requirements

1. **Immutable Completed Chunks:** Chunks in the `Committed` state are permanent; disconnecting a worker after chunk completion must never cause completed work to be lost or re-executed.
2. **Authoritative Commitment & Health Fencing:** Only results matching the active `attempt_id` of an active `InFlight` lease can transition to `Committed`. Expired or superseded attempts cannot commit results. Unhealthy workers (suspected timeout or confirmed disconnect) cannot receive new assignments.
3. **Idempotent Late Result Handling:** Late or duplicate results from superseded attempts are discarded idempotently without overwriting valid results or corrupting record counts.
4. **Deterministic Reference Parity:** For `chunk_transform`, the final assembled output's SHA-256 must match the single-threaded reference implementation byte-for-byte.
5. **Bounded Failure Handling:** When all workers fail or a chunk exceeds its retry budget, the scheduler must terminate with an explicit `JobFailed` error rather than hanging.

---

## 6. Team Boundaries & Multi-Agent Coordination

- **Architect / Lead:** Reviews existing codebase, audits invariants, verifies stage entry/exit criteria, and signs off on design decisions.
- **Implementer (Host / Fleet):** Modifies `fleet/` and `adapter/` components incrementally, strictly adhering to Stages A–E.
- **Test Engineer / Auditor:** Develops independent adversarial tests (deterministic fault injection for late results, lease timeouts, socket drops) and verifies SHA-256 parity against single-worker reference.
- **Integration Reviewer:** Inspects the final git diff, verifies zero clippy/test regressions, ensures no unrelated changes were touched, and checks that hardware gating is reported honestly.
- *Rule:* Multiple agents must not concurrently edit the same source file. All edits must be coordinated sequentially per stage.

---

## 7. Acceptance Criteria

### Device Discovery, Reconnects & Port Management
- [ ] Worker nodes are keyed by immutable hardware serials; devices without valid serials are quarantined and never assigned transient array indices.
- [ ] Reconnecting devices invalidate old sessions, remove stale port forwards, and re-authenticate before accepting new tasks.
- [ ] Offline or unauthorized devices are quarantined and excluded from task scheduling.
- [ ] Worker disconnection cleanly tears down allocated port forwards and sockets without resource leaks.

### Work-Stealing, Leases & Fault Recovery
- [ ] Every chunk attempt is tracked by a unique `(job_id, chunk_id, attempt_id)`.
- [ ] In-flight chunks have explicit lease timeouts; in deterministic tests with controlled clocks, failure detection occurs within $2 \times \text{heartbeat\_interval}$ and reassignment within $\le 100\text{ ms}$ (actual latencies measured and reported separately on physical hardware).
- [ ] Completed chunks remain valid after a worker disconnects; only uncommitted `InFlight` chunks are reassigned.
- [ ] Suspected worker timeouts are distinguished from confirmed disconnects; unhealthy workers are fenced from receiving new chunk dispatches.
- [ ] Disconnecting a worker mid-job causes 100% of its in-flight chunks to be successfully reassigned and completed by surviving workers.
- [ ] Late-arriving duplicate results from superseded or expired attempts are rejected without state corruption.
- [ ] Exhaustion of the retry budget explicitly reports a job failure without hanging.
- [ ] Job cancellation completes within configured deadline ($\le 500\text{ ms}$ target in deterministic tests), freeing all worker leases.

### Workload Parity & Determinism
- [ ] `chunk_transform` reassembled output SHA-256 matches the single-threaded reference implementation bit-for-bit.
- [ ] Independent chunk hash concatenation is eliminated; verification uses true stream/record reconstruction.
- [ ] `image_batch` manifest validates total image count, output formats, dimensions, and transform integrity.
- [ ] Throughput is measured and compared against an identical single-worker baseline.

### Code Quality & Verification Rigor
- [ ] Full workspace test suite passes: `cargo test --workspace --manifest-path host/Cargo.toml`.
- [ ] Static analysis passes with zero warnings: `cargo clippy --workspace --manifest-path host/Cargo.toml -- -D warnings`.
- [ ] Destination storage safeguards are verified on all output paths.
- [ ] Automated fault-injection tests are clearly distinguished from physical hardware tests; physical tests require two physical devices and honest reporting if disconnected.


## Follow-up — 2026-10-22T05:43:39Z

Build an end-to-end Three-Node Hybrid Fleet execution system for PocketBridge that seamlessly coordinates compute across the Arch Linux laptop CPU and two physical Android phones (Samsung Galaxy S25 Ultra and Samsung Galaxy S20 FE 5G) with dynamic load balancing and automatic workload distribution.

Working directory: `/media/pirate/Shared/currently working/PocketBridge`
Integrity mode: development

## Requirements

### R1. Three-Node Unified Fleet Execution
Coordinate work-stealing across the laptop CPU and both Android devices (Samsung Galaxy S25 Ultra and Samsung Galaxy S20 FE 5G) within a single execution session, allowing all three compute nodes to simultaneously claim and process chunks.

### R2. Heterogeneous Dynamic Load Balancing
Dynamically balance chunk allocation according to real-time node processing throughput and latency differentials between the host CPU and mobile devices, preventing slower devices from stalling total job progress.

### R3. Multi-Adapter Workload Support
Enable seamless multi-node distributed execution across all standard task adapters (`chunk_transform.v1`, `image_batch.v1`, and `data_analytics.v1`), ensuring deterministic chunk processing and aggregation across all nodes.

### R4. Resilient Failover and Lease Reassignment
Ensure that disconnection, lease timeout, or failure of any node during execution triggers automatic chunk reclamation and reassignment to surviving nodes without hanging or corrupting the final aggregate output.

## Verification Resources

- Existing test suites: `cargo test --workspace --manifest-path host/Cargo.toml`
- Mock worker and fleet integration tests in `host/pocketbridge-core/tests/fleet_tests.rs` and `fleet_fault_injection_tests.rs`
- Reference execution baselines for `chunk_transform.v1`, `image_batch.v1`, and `data_analytics.v1`

## Acceptance Criteria

- [ ] Three-node concurrent execution executes with verified non-zero chunk completion by the laptop CPU and both phone nodes (or simulated mock workers when physical devices are offline).
- [ ] Output digests (SHA-256) match independently computed single-worker reference outputs bit-for-bit across all supported adapter workloads.
- [ ] Dynamic load balancer assigns chunks opportunistically based on worker completion rates rather than static equal partitioning.
- [ ] Mid-flight failure or disconnection of any single node results in clean chunk reassignment, zero orphaned locks, and successful job completion.
- [ ] All workspace tests pass (`cargo test --workspace`) with zero regressions and zero compiler/clippy warnings.
- [ ] All existing modified and untracked files in the working tree remain strictly preserved.
