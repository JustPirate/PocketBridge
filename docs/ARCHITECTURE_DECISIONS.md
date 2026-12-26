<!-- v1.0.0-status-banner -->
> **Historical ADR Archive (October 19, 2026):** Detailed historical ADRs preserved verbatim. For updated `v1.0.0` decisions (superseding ADB-only and documenting zero-ADB AOA 2.0/LAN, mutual HMAC-SHA256 auth, in-band RPC tunneling, real-streaming Ollama gateway, and Linux/APK packaging), see [DECISIONS.md](DECISIONS.md). For current `v1.0.0` documentation, see [README.md](../README.md), [ARCHITECTURE.md](ARCHITECTURE.md), [PROTOCOL.md](PROTOCOL.md), [SECURITY.md](SECURITY.md), [ROADMAP.md](ROADMAP.md), and [TODO.md](../TODO.md).

---

# Architecture Decision Records (ADRs)

These records document architectural and design decisions, trade-offs, historical rationale, and open questions across the evolution of **PocketBridge** into a distributed computing resource pool.

---

## Index of Architecture Decisions

- [ADR-001: Host Coordinator & Android Worker Separation](#adr-001--host-coordinator--android-worker-separation)
- [ADR-002: Rust for Host Daemon, Kotlin/NDK for Android Worker](#adr-002--rust-for-host-daemon-kotlinndk-for-android-worker)
- [ADR-003: Strictly Wired Physical USB-to-USB Link via ADB Forwarding](#adr-003--strictly-wired-physical-usb-to-usb-link-via-adb-forwarding)
- [ADR-004: Explicit Workload Adapters over Arbitrary Process Migration](#adr-004--explicit-workload-adapters-over-arbitrary-process-migration)
- [ADR-005: Rejection of Transparent Remote RAM / VRAM Virtual Memory Pooling](#adr-005--rejection-of-transparent-remote-ram--vram-virtual-memory-pooling)
- [ADR-006: Stable Device Identity, Session Isolation & Port Lifecycle](#adr-006--stable-device-identity-session-isolation--port-lifecycle)
- [ADR-007: Coordinator vs. Worker Responsibilities & Policy Authority](#adr-007--coordinator-vs-worker-responsibilities--policy-authority)
- [ADR-008: Formal 8-Stage Task Lifecycle & Transactional Resource Reservations](#adr-008--formal-8-stage-task-lifecycle--transactional-resource-reservations)
- [ADR-009: Strict Transport Protocol Separation (Control TCP vs. GGML RPC)](#adr-009--strict-transport-protocol-separation-control-tcp-vs-ggml-rpc)
- [ADR-010: Explicit Process Ownership & Safe Cleanup for Inference Supervision](#adr-010--explicit-process-ownership--safe-cleanup-for-inference-supervision)
- [ADR-011: Decoupling Independent Task Parallelism from Model-Layer Parallelism](#adr-011--decoupling-independent-task-parallelism-from-model-layer-parallelism)
- [ADR-012: Precompiled Android Engine Modules for Plugin Capabilities](#adr-012--precompiled-android-engine-modules-for-plugin-capabilities)
- [ADR-013: Idempotent Work-Stealing, Deterministic Ordering & Correctness Verification](#adr-013--idempotent-work-stealing-deterministic-ordering--correctness-verification)
- [ADR-014: Security Boundaries, Input Sanitization & Localhost Isolation](#adr-014--security-boundaries-input-sanitization--localhost-isolation)
- [ADR-015: Destination-Aware Storage Safety & Configurable Quotas](#adr-015--destination-aware-storage-safety--configurable-quotas)
- [ADR-016: Scheduler Anti-Oscillation (Hysteresis) & Configurable Policy Limits](#adr-016--scheduler-anti-oscillation-hysteresis--configurable-policy-limits)
- [Open Architectural Questions](#open-architectural-questions)

---

## ADR-001 — Host Coordinator & Android Worker Separation

**Status:** Accepted  
**Context:** PocketBridge must coordinate computing resources across a Linux laptop and mobile devices.  
**Decision:** The Linux laptop acts as the coordinator (host) and sole scheduling authority; connected phones operate as worker compute nodes.  
**Alternatives Considered:** Symmetric peer-to-peer clustering (rejected due to mobile lifecycle constraints and aggressive Android OS background termination).  
**Trade-offs:** Centralizes control plane state on the host; if the host terminates, active worker tasks are aborted. Simplifies scheduling, security, and task accounting.  
**Evidence:** Verified in Phase 0 & Phase 1. Android foreground service cleanly executes bounded tasks and responds to host commands.

---

## ADR-002 — Rust for Host Daemon, Kotlin/NDK for Android Worker

**Status:** Accepted  
**Context:** Need high-performance, memory-safe execution on Linux and platform-compliant service lifecycle on Android.  
**Decision:** Build host coordinator in Rust (`pocketbridge-core`, `pocketbridge-host`). Build Android worker in Kotlin for OS services (WakeLock, thermal notifications, power broadcasts) with C++ NDK SIMD kernels for compute-intensive inner loops.  
**Alternatives Considered:** Pure C/C++ on both sides (rejected: high memory safety risk and complex Android service integration); Golang (rejected: high GC pauses and runtime overhead on mobile NDK).  
**Trade-offs:** Requires maintaining JNI bindings for native C++ SIMD kernels.  
**Evidence:** 196 passing Rust workspace tests; native ARM NEON SIMD bit-diffusion kernel in `chunk_transform_native.cpp` achieves identical output to host AVX2.

---

## ADR-003 — Strictly Wired Physical USB-to-USB Link via ADB Forwarding

**Status:** Accepted  
**Context:** Network clustering over Wi-Fi introduces jitter, high latency, routing configuration complexity, and exposure on local networks.  
**Decision:** Restrict the primary data link to physical USB-C cables via forwarded TCP ports (`127.0.0.1:9876` and `127.0.0.1:50052`).  
**Alternatives Considered:** Local Wi-Fi socket, Wi-Fi Direct, Bluetooth RFCOMM (rejected: excessive latency, packet drops, zero privacy guarantees).  
**Trade-offs:** Requires physical USB cable connection and USB debugging authorization; user cannot walk away with the phone during a job.  
**Evidence:** Measured USB transport latency is $< 1\text{ ms}$; zero Wi-Fi packets transmitted.

---

## ADR-004 — Explicit Workload Adapters over Arbitrary Process Migration

**Status:** Accepted  
**Context:** Users may expect arbitrary desktop GUI or Linux binaries (`.desktop`, x86_64 ELF) to magically run on a phone.  
**Decision:** Reject arbitrary binary migration. Every workload must declare a typed `WorkloadAdapter` defining its input/output schema, resource requirements, partitioning logic, and deterministic parity verification.  
**Alternatives Considered:** QEMU/Binfmt user-mode emulation on Android (rejected: 10x-50x emulation slowdown completely destroys offloading benefits).  
**Trade-offs:** New workloads require writing an adapter implementation for host and worker.  
**Evidence:** `pocketbridge exec` was scaffolded and proved that executing arbitrary Linux ELF binaries on Android without an adapter fails immediately.

---

## ADR-005 — Rejection of Transparent Remote RAM / VRAM Virtual Memory Pooling

**Status:** Accepted  
**Context:** Marketing claims often promise "using your phone's 16 GB RAM as extra PC RAM".  
**Decision:** Explicitly reject transparent virtual memory paging (e.g. NBD / remote swap) over USB. All memory offloading is bounded, workload-managed, and explicit.  
**Alternatives Considered:** Network Block Device (NBD) swap over USB (rejected: random 4 KB page faults over USB have milliseconds of latency, causing severe OS lockups and desktop freezing).  
**Trade-offs:** Cannot transparently expand general laptop RAM for arbitrary third-party software.  
**Evidence:** Validated in `docs/verification_report.md` and Phase 0 research.

---

## ADR-006 — Stable Device Identity, Session Isolation & Port Lifecycle

**Status:** Accepted  
**Context:** `adb devices` returns transient device indices. If devices are unplugged, reconnected, or unauthorized, array indices shift, risking cross-talk or incorrect work dispatch.  
**Decision:**
1. All device identification, session routing, and historical telemetry are strictly keyed by the immutable hardware serial string (`ro.serialno` or ADB device serial).
2. Devices in `unauthorized` or `offline` states are placed into a quarantined state; work is never dispatched to an unauthorized device.
3. Dedicated port pairs are allocated per device: `Control: 127.0.0.1:(9876 + index)`, `Inference: 127.0.0.1:(50052 + index)`.
4. The port forward lifecycle is explicitly managed: forwards are established during device registration, verified prior to job dispatch, and cleaned up on device disconnection or clean shutdown. In-use ports detect collisions and increment to the next free port.  
**Alternatives Considered:** Transient integer indices (rejected: race conditions during multi-device disconnects).  
**Trade-offs:** Requires querying `adb getprop ro.serialno` upon initial connection handshake.  
**Evidence:** Multi-worker stress tests demonstrated index aliasing when using raw integer arrays.

---

## ADR-007 — Coordinator vs. Worker Responsibilities & Policy Authority

**Status:** Accepted  
**Context:** Clear boundary needed between what the coordinator decides and what the worker enforces.  
**Decision:**
- **Coordinator Authority:** Owns global scheduling, task decomposition, timeout watchdogs, result verification, and aggregate state.
- **Worker Authority:** Owns local safety boundaries (WakeLock acquisition, thermal throttling detection, battery safety gates, and local job cancellation). The worker has the absolute right to reject jobs (`JOB_REJECTED`) if safe memory headroom ($M_{\text{avail}} - 1200\text{ MB}$) is violated or battery temperature exceeds policy limits.  
**Alternatives Considered:** Coordinator micromanages worker thread affinity (rejected: Android OS scheduler and power manager must govern mobile core allocation).  
**Trade-offs:** Coordinator must handle rejection envelopes and reschedule tasks locally.  
**Evidence:** Verified in `tests/integrity_tests.rs` where worker safety gates prevent low-memory killer crashes.

---

## ADR-008 — Formal 8-Stage Task Lifecycle & Transactional Resource Reservations

**Status:** Accepted  
**Context:** Workloads must not leak resources, hang indefinitely, or silently fail.  
**Decision:** Enforce the standardized 8-stage lifecycle:
$$\text{Request} \longrightarrow \text{Validate} \longrightarrow \text{Plan} \longrightarrow \text{Schedule} \longrightarrow \text{Dispatch} \longrightarrow \text{Execute} \longrightarrow \text{Verify} \longrightarrow \text{Aggregate}$$
Resource reservations on the worker are committed during `Schedule` and rolled back during `Verify` or error teardown.  
**Alternatives Considered:** Fire-and-forget socket dispatch (rejected: leaves orphaned processes on worker disconnect).  
**Trade-offs:** Adds minor bookkeeping overhead per task.  
**Evidence:** `tests/e2e_lifecycle_tests.rs` validates leak-free cancellation across socket drops.

---

## ADR-009 — Strict Transport Protocol Separation (Control TCP vs. GGML RPC)

**Status:** Accepted  
**Context:** PocketBridge uses length-prefixed JSON envelopes for general workloads, while `llama.cpp` uses raw binary tensor buffers for inference.  
**Decision:** Maintain two distinct transport channels per connected device:
1. **Control Channel (`127.0.0.1:9876+N`):** 4-byte length-prefixed JSON envelopes for telemetry, heartbeats, and data-parallel batch jobs.
2. **Inference Channel (`127.0.0.1:50052+N`):** Raw GGML RPC binary protocol directly streaming FP32/FP16 activation tensors between `llama-cli` and `ggml-rpc-server`.  
**Alternatives Considered:** Encapsulating binary GGML RPC inside JSON Base64 envelopes (rejected: 33% bandwidth penalty and massive CPU serialization overhead).  
**Trade-offs:** Requires managing two port forwards per connected phone.  
**Evidence:** Verified in `AUDIT_REPORT_7B.md`; raw GGML RPC achieved 5.35 tok/s on Mistral 7B.

---

## ADR-010 — Explicit Process Ownership & Safe Cleanup for Inference Supervision

**Status:** Accepted  
**Context:** Migrating inference orchestration from `deploy_and_run.sh` to native Rust requires robust lifecycle management. Rust's `Drop` trait cannot reliably perform asynchronous operations (`tokio::spawn` inside `drop` is not awaited), and broad commands like `pkill -f` can terminate unintended system processes.  
**Decision:**
1. The host inference supervisor retains explicit ownership of child process handles (`tokio::process::Child`). Local child processes are terminated directly via PID handle (`child.kill().await`).
2. Remote on-device RPC servers record their specific PID upon launch (via `nohup sh -c '... & echo $!'`). Termination targets only that recorded PID (`adb shell kill -TERM <PID>`), with fallback strictly limited to the absolute binary path `/data/local/tmp/pocketbridge/ggml-rpc-server`.
3. Process cleanup, port-forward teardown, and remote server shutdown must occur through an explicit asynchronous `shutdown().await` or `abort().await` method. The synchronous `Drop` implementation acts solely as an emergency fallback (sending synchronous SIGKILL to the local child and logging an error if graceful shutdown was skipped).
4. The existing `scripts/deploy_and_run.sh` is preserved intact as a reference and fallback runner until native Rust supervision achieves hardware-verified parity.  
**Alternatives Considered:** Relying on `Drop` for async network calls and `pkill -f` (rejected: unreliable cleanup and process collision risk).  
**Trade-offs:** Callers must explicitly await shutdown before dropping the supervisor.  
**Evidence:** Historical test logs show orphaned `ggml-rpc-server` instances tie up port 50052 if not cleanly killed by PID.

---

## ADR-011 — Decoupling Independent Task Parallelism from Model-Layer Parallelism

**Status:** Accepted  
**Context:** Multi-device clustering means very different things for batch data vs. LLMs.  
**Decision:**
- **Independent Task Parallelism (Phase 3 & 5):** Multiple phones pull independent micro-chunks from `FleetWorkQueue` via work-stealing (e.g. image batches, CSV rows).
- **Model-Layer Parallelism (Phase 5):** Splitting a single transformer model across multiple phones requires sequential tensor pipelining (Host $\to$ Phone $1 \to$ Phone 2) or multi-endpoint RPC. These two capabilities are strictly decoupled in architecture, testing, and roadmap milestones.  
**Alternatives Considered:** Assuming task-stealing queue can handle model inference (rejected: autoregressive token generation is sequentially dependent across layers).  
**Trade-offs:** Clear boundaries prevent impossible architectural assumptions.  
**Evidence:** Documented in `docs/TARGET_ARCHITECTURE.md`.

---

## ADR-012 — Precompiled Android Engine Modules for Plugin Capabilities

**Status:** Accepted  
**Context:** Android 14/15 enforces strict `W^X` memory security, preventing execution of unsigned dynamic libraries (`.so`) dropped into writable application storage.  
**Decision:** All worker compute engines (`chunk_transform`, `image_batch`, `data_analytics`, `whisper.cpp`) must be precompiled and packaged within the Android worker APK or deployed as standalone executables in `/data/local/tmp`. Dynamic `.so` injection at runtime is rejected. Capabilities are only reported if the corresponding engine is installed and callable.  
**Alternatives Considered:** JIT compilation or `dlopen` on downloaded `.so` files (rejected: blocked by Android SELinux and OS security policies).  
**Trade-offs:** Adding a new mobile compute engine requires updating or building the Android APK.  
**Evidence:** Verified in `AUDIT_REPORT_PLUGINS.md`.

---

## ADR-013 — Idempotent Work-Stealing, Deterministic Ordering & Correctness Verification

**Status:** Accepted  
**Context:** Workloads divided across multiple workers must define clear correctness criteria. In cryptographic hashing, the hashes of separate chunks do not combine into the SHA-256 digest of the original unpartitioned input ($\text{SHA256}(A) + \text{SHA256}(B) \ne \text{SHA256}(A \mathbin{\Vert} B)$).  
**Decision:**
1. **Workload-Specific Correctness Definitions:**
   - **Stream / Chunk Transform:** Result correctness is defined by deterministic record ordering (sorted by `chunk_id`), a streaming SHA-256 over concatenated output byte blocks, and bit-for-bit parity against local single-threaded execution.
   - **Image Batch:** Result correctness is defined by per-image output dimensions, pixel format, deterministic transform hashes, and a manifest digest.
   - **Data Analytics:** Result correctness is defined by associative/commutative reduction properties (sum of counts, bitwise XOR of field values, min/max bounds).
2. **Idempotent Chunks & Duplicate Handling:** Chunks are identified by immutable `(job_id, chunk_id)` tuples. If a duplicate chunk result is received (e.g. from a delayed worker after timeout), it is deduplicated and ignored. In-flight chunks from disconnected workers are atomically requeued to `FleetWorkQueue`.  
**Alternatives Considered:** Requiring raw input SHA-256 match from chunk hash sums (rejected: mathematically invalid).  
**Trade-offs:** Each workload adapter must implement explicit `aggregate()` and `verify()` logic.  
**Evidence:** Verified in `tests/fleet_tests.rs`.

---

## ADR-014 — Security Boundaries, Input Sanitization & Localhost Isolation

**Status:** Accepted  
**Context:** Remote execution channels can introduce command injection and path traversal risks.  
**Decision:**
- Restrict all listening sockets strictly to `127.0.0.1`.
- Sanitize and whitelist all plugin and adapter IDs (`^[a-zA-Z0-9_\-\.]+$`).
- Reject directory traversal (`../`) and shell metacharacters (`;`, `&`, `|`, `$`) before any ADB invocation.
- Cryptographically verify SHA-256 digests of payloads and models before execution.  
**Alternatives Considered:** Relying on raw string interpolation into `adb shell` (rejected: critical security vulnerability remediated in `AUDIT_REPORT_PLUGINS.md`).  
**Trade-offs:** Requires strict parameter validation checks across all CLI and protocol inputs.  
**Evidence:** Adversarial test suite in `tests/plugin_tests.rs` and `tests/m2_challenger_stress_tests.rs`.

---

## ADR-015 — Destination-Aware Storage Safety & Configurable Quotas

**Status:** Accepted  
**Context:** Host root (`/`) has only 1.2 GB free (99% full) and `/media/pirate/Shared` has only 1.2 GB free (99% full), while the external SSD (`/run/media/pirate/New Volume`) has 235 GB free. A blanket 2 GB write restriction breaks small configuration and metadata writes (< 100 KB) on root, while failing to prevent a 4 GB model download on an 80% full partition.  
**Decision:**
1. Replace blanket filesystem restrictions with **destination-aware preflight checks**:
   $$\text{FreeSpace}(\text{TargetMount}) \ge \text{EstimatedWriteSize} + \text{ConfigurableSafetyMargin}$$
2. The safety margin defaults to a configurable threshold:
   - Root / Shared partitions: `500 MB` minimum headroom reserved for OS health.
   - Large artifact operations (GGUF model downloads, heavy build directories): strictly required to target partitions with $\ge 5.0\text{ GB}$ available space (enforcing usage of external storage `/run/media/pirate/New Volume/`).
3. Tiny metadata, configuration files (`~/.pocketbridge/config.json`), and log lines are permitted on root provided free space remains $> 200\text{ MB}$.  
**Alternatives Considered:** Fixed 2 GB threshold everywhere (rejected: blocks small config writes); no quota checks (rejected: causes system freeze).  
**Trade-offs:** Requires checking `statvfs` on the target directory path prior to disk writes.  
**Evidence:** Verified disk layout: `/` (1.2 GB free), `/media/pirate/Shared` (1.2 GB free), `/run/media/pirate/New Volume` (235 GB free).

---

## ADR-016 — Scheduler Anti-Oscillation (Hysteresis) & Configurable Policy Limits

**Status:** Accepted  
**Context:** Mobile battery temperature and system load fluctuate rapidly. If the scheduler changes offload decisions on minor temperature shifts (e.g. oscillating between local and remote at 40°C), execution becomes unpredictable.  
**Decision:**
1. Temperature thresholds are treated as **configurable policy parameters** in `AppConfig` (e.g. `thermal_throttle_temp_c = 40.0`, `thermal_cutoff_temp_c = 42.0`).
2. Implement **hysteresis (anti-oscillation)**:
   - When temperature rises above $40.0^{\circ}\text{C}$, scale offload ratio down by $0.5\times$.
   - The ratio cannot scale back up until temperature drops below $38.0^{\circ}\text{C}$ (a $2.0^{\circ}\text{C}$ hysteresis deadband).
   - If temperature exceeds $42.0^{\circ}\text{C}$, offloading is immediately cut off, and will not resume until temperature cools to $\le 39.0^{\circ}\text{C}$.
3. Decisions must be backed by empirical local-only vs. remote benchmarks: offloading is scheduled only when $T_{\text{local}} > T_{\text{transfer}} + T_{\text{remote}} \times 1.05$.  
**Alternatives Considered:** Instantaneous temperature thresholding (rejected: causes decision thrashing).  
**Trade-offs:** Adds minor state tracking in the scheduler policy engine.  
**Evidence:** Physical battery logs in `AUDIT_REPORT_3B.md` show battery temp rising from 31.8°C to 33.7°C over 10 minutes of inference.

---

## Open Architectural Questions

The following questions represent active research areas and are marked as **OPEN** rather than decided:

1. **Open Question 1: Upstream llama.cpp Multi-RPC Support vs. Custom Layer Activation Relay**  
   - *Question:* Does the repository's exact `llama.cpp` version (`v0.6.0-dev`, commit `62df181`) cleanly pipeline layers across multiple RPC endpoints (`--rpc 127.0.0.1:50052,127.0.0.1:50053 --split-mode layer`) without deadlocks or severe pipeline stalls?  
   - *Current Status:* OPEN. A controlled feasibility probe (Phase 5 Task 1) must empirically test multi-RPC syntax against two simulated local RPC server instances before committing to an architecture.

2. **Open Question 2: Direct AOA 2.0 Bulk USB Adoption as Default Transport**  
   - *Question:* Should Android Open Accessory (AOA 2.0) completely replace ADB TCP port forwarding for the control plane?  
   - *Current Status:* OPEN. AOA removes ADB daemon context-switching overhead, but requires granting USB accessory permissions via Android OS prompt on each connection.

3. **Open Question 3: NPU Integration (Qualcomm QNN / Hexagon) on Non-Rooted Devices**  
   - *Question:* Can Qualcomm NPU hardware acceleration be accessed portably in standalone CLI binaries in `/data/local/tmp`, or does it require linking proprietary QNN libraries through an APK package?  
   - *Current Status:* OPEN. Requires testing the Qualcomm Neural Processing SDK on Android 15.
