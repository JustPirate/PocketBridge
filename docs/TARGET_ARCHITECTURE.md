<!-- v1.0.0-status-banner -->
> **Historical Target Spec (October 19, 2026 — Achieved in `v1.0.0`):** Earlier target architecture preserved for traceability. For the as-built `v1.0.0` architecture, see [ARCHITECTURE.md](ARCHITECTURE.md). For current `v1.0.0` documentation, see [README.md](../README.md), [ARCHITECTURE.md](ARCHITECTURE.md), [PROTOCOL.md](PROTOCOL.md), [SECURITY.md](SECURITY.md), [ROADMAP.md](ROADMAP.md), and [TODO.md](../TODO.md).

---

# PocketBridge — Target Architecture Specification

**Document Version:** 1.0.0  
**Status:** Approved Architectural Target  
**Auditor & Architect:** Senior Distributed-Systems Architect & Rust Systems Engineer  
**Target Repository:** `/media/pirate/Shared/currently working/PocketBridge`  

---

## 1. Architectural Vision & Core Principles

PocketBridge transforms a heterogeneous collection of physically tethered devices (one Linux laptop host and one or more Android phones) into an opportunistic, resource-aware **distributed compute pool**.

### Core Guiding Principles:
1. **Explicit, Bounded Memory (No Transparent RAM Illusions):**  
   We strictly reject the myth of a "unified virtual memory pool" across USB. Remote smartphone RAM cannot be paged into host virtual address space without catastrophic latency. Remote memory requires explicit allocation, dedicated data streaming, and bounded working sets.
2. **Unified Execution Lifecycle:**  
   Both batch data-parallel tasks (`chunk_transform`, `image_batch`, `data_analytics`) and model-layer inference (`llama.cpp` RPC) must follow a single execution lifecycle:
   $$\text{Request} \longrightarrow \text{Validate} \longrightarrow \text{Plan} \longrightarrow \text{Schedule} \longrightarrow \text{Dispatch} \longrightarrow \text{Execute} \longrightarrow \text{Verify} \longrightarrow \text{Aggregate}$$
3. **Amdahl's Law Scheduling (Zero Useless Offloading):**  
   Workloads are only offloaded when empirical measurements confirm that compute acceleration exceeds transport serialization and transfer overhead:
   $$T_{\text{local}} > T_{\text{transfer}} + T_{\text{remote}}$$
4. **Device Safety as a Hard Invariant:**  
   Smartphones are passively cooled, battery-powered devices. The runtime must monitor battery charge state and thermal throttling levels, automatically shedding load or declining tasks when safety limits are breached.

---

## 2. Target Architecture Diagram

```mermaid
flowchart TB
    subgraph CP["Control Plane & UI (Host)"]
        CLI["CLI Commands (`run`, `model`, `fleet`, `plugin`)"]
        TUI["Lightweight TUI Control Center (Ratatui)"]
        CONFIG["AppConfig & Preferences (`~/.pocketbridge/config.json`)"]
    end

    subgraph ENGINE["PocketBridge Host Engine (`pocketbridge-core`)"]
        REGISTRY["Device Registry & Device Session Manager"]
        RESMGR["Resource Manager & Safety Policy Engine"]
        SCHED["Cost-Model Scheduler (Local / Remote / Hybrid / Fleet)"]
        EXECTR["Distributed Execution Runtime & Task Lifecycle"]
        ADAPT["Unified Workload Adapter & Plugin Registry"]

        subgraph WORKLOADS["Supported Workload Adapters"]
            ADAPT_CHUNK["`chunk_transform.v1` (Micro-Kernel SIMD)"]
            ADAPT_IMG["`image_batch.v1` (Parallel Imaging)"]
            ADAPT_DATA["`data_analytics.v1` (Tabular Reductions)"]
            ADAPT_LLM["`llm_split_inference.v1` (GGUF Transformer Slicing)"]
        end
    end

    subgraph TRANSPORT["Multi-Channel Transport Plane"]
        ADB_MGR["ADB Device Multiplexer & Forwarder (`127.0.0.1:9876+N`)"]
        RPC_MGR["GGML RPC Transport Manager (`127.0.0.1:50052+N`)"]
        AOA_MGR["Direct AOA 2.0 Bulk USB Transport (Zero-ADB Path)"]
    end

    subgraph WORKERS["Connected Worker Fleet (Android Nodes)"]
        subgraph DEV1["Worker 1 (Samsung S25 Ultra, Serial A)"]
            SVC1["WorkerService Daemon (TCP 9876)"]
            SAFE1["WakeLock & Qualcomm Thermal API"]
            RUN1["Precompiled Native / NDK Execution Engines"]
            LLM1["Native `ggml-rpc-server` (TCP 50052, ARM64)"]
        end

        subgraph DEV2["Worker 2 (Secondary Phone, Serial B)"]
            SVC2["WorkerService Daemon (TCP 9877)"]
            SAFE2["WakeLock & Thermal Monitor"]
            RUN2["Precompiled Native / NDK Execution Engines"]
        end
    end

    CP --> ENGINE
    ENGINE --> TRANSPORT
    TRANSPORT --> WORKERS

    REGISTRY -.-> ADB_MGR
    SCHED -.-> RESMGR
    EXECTR -.-> ADAPT
    ADAPT --> WORKLOADS
```

---

## 3. Subsystem Specifications

### 3.1 Device Registry (`DeviceRegistry`)
- **Responsibilities:**
  - Maintains live inventory of all attached devices queried via `adb devices -l` and USB bus inspection.
  - Generates immutable device identifiers based on hardware serial (`ro.serialno`) rather than transient transport indexes.
  - Dynamically assigns and tracks dedicated local TCP port pairs per device:
    - Control Channel: `127.0.0.1:(9876 + index)`
    - Inference Channel: `127.0.0.1:(50052 + index)`
  - Continuously polls device connection health, latency RTT, and session status (`Discovered`, `Authorizing`, `Ready`, `Busy`, `Unplugged`).
- **Multi-Device Session Isolation:**
  - Guarantees that commands addressed to `Worker-A` are strictly dispatched to `Worker-A`'s port forward, even when devices are plugged or unplugged dynamically.

### 3.2 Resource Manager (`ResourceManager`)
- **Responsibilities:**
  - Collects real-time host and worker telemetry:
    - **Host:** Physical RAM total/available (`/proc/meminfo`), CPU cores, active system load, swap headroom.
    - **Worker:** Physical RAM total/available (`ActivityManager` + `/proc/meminfo`), battery level, battery charging state, Qualcomm thermal throttling level (`normal`, `light`, `moderate`, `severe`, `critical`).
  - Enforces the **Safe Headroom Invariant:**
    $$\text{SafeWorkerHeadroom} = \text{AvailableRAM} - 1200\text{ MB (Android System Reserve)}$$
  - Manages resource reservations: before dispatching a 2.3 GB model partition, the Resource Manager marks 2.3 GB as reserved on the worker, preventing concurrent tasks from overcommitting memory and causing low-memory killer (`lmkd`) crashes.

### 3.3 Distributed Execution Runtime (`ExecutionRuntime`)
- **Responsibilities:**
  - Implements the formal 8-stage task lifecycle:
    1. **Request:** Receive task specification (adapter ID, input parameters, deadlines).
    2. **Validate:** Check parameter boundaries, hash integrity, and adapter support.
    3. **Plan:** Calculate data partitioning or layer cut points using adapter-specific logic.
    4. **Schedule:** Query Resource Manager and Cost Model to select execution placement (`LocalOnly`, `RemoteOnly`, `Hybrid`, `FleetStealing`).
    5. **Dispatch:** Transmit payload chunks over the appropriate transport channel.
    6. **Execute:** Monitor progress events (`JobProgress`), stream tokens or intermediate status.
    7. **Verify:** Check SHA-256 digests or output shapes against expected contracts.
    8. **Aggregate / Return:** Merge partial results, format summary metrics, release resource reservations.
  - Provides cancellation tokens (`CancellationToken`) that propagate immediately across sockets to terminate child processes and abort remote work.

### 3.4 Explainable Scheduler (`Scheduler`)
- **Cost-Model Formulation:**
  $$\text{Speedup} = \frac{T_{\text{host}}}{T_{\text{serialize}} + T_{\text{transfer}} + T_{\text{worker}} + T_{\text{deserialize}}}$$
- **Placement Logic:**
  - If $\text{Speedup} < 1.05$: Force local execution on laptop (avoid transfer penalty).
  - If worker battery $< 15\%$ and not charging: Reject remote execution.
  - If worker thermal state $\ge \text{Moderate}$ (or battery temp $> 40^{\circ}\text{C}$): Throttle offload ratio or force local execution.
  - If link RTT $> 50\text{ ms}$: Fall back to local execution.
  - Every decision produces a human-readable explanation string preserved in execution logs.

### 3.5 Transport Layer (`TransportLayer`)
- **Dual-Channel Protocol Architecture:**
  1. **Control & Batch Channel (`FramedSocket` on port 9876):**
     - 4-byte big-endian length prefix followed by UTF-8 JSON `Envelope`.
     - Used for handshakes, heartbeats, task manifests, telemetry, image batches, and table reductions.
  2. **High-Throughput Native Tensor Channel (port 50052):**
     - Raw GGML RPC binary protocol used by `llama.cpp` to stream model activations with zero JSON serialization overhead.
  3. **Direct AOA 2.0 Bulk USB Transport (Experimental):**
     - Bypasses `adb` daemon context-switching entirely, communicating directly with Android Open Accessory endpoints over raw USB bulk pipes.

### 3.6 Workload Adapter Contract (`WorkloadAdapter`)
Every supported workload must implement the standardized Rust trait:

```rust
#[async_trait]
pub trait WorkloadAdapter: Send + Sync {
    /// Unique identifier (e.g. "image_batch.v1")
    fn adapter_id(&self) -> &str;
    
    /// Human-readable description
    fn description(&self) -> &str;
    
    /// Estimated memory, compute, and transfer characteristics
    fn resource_requirements(&self, params: &Value) -> ResourceRequirements;
    
    /// Partition input into host and worker slices
    fn partition(&self, params: &Value, host_ratio: f64) -> Result<(Value, Value), PocketBridgeError>;
    
    /// Local execution on host CPU
    fn execute_local(&self, params: &Value) -> Result<LocalExecutionResult, PocketBridgeError>;
    
    /// Combine partial results from host and worker
    fn aggregate(&self, host_res: &LocalExecutionResult, worker_res: &JobExecutionResult) -> Result<CombinedResult, PocketBridgeError>;
    
    /// Verify deterministic correctness
    fn verify_parity(&self, local: &LocalExecutionResult, remote: &JobExecutionResult) -> bool;
}
```

---

## 4. Key Architectural Decisions (ADRs)

### ADR-1: Unify LLM Split Inference into the Rust Core
- **Context:** Currently, general batch jobs are managed by the Rust core, while distributed LLM inference is driven by a standalone Bash script (`scripts/deploy_and_run.sh`).
- **Decision:** Migrate the preflight checks, RPC process supervision, ADB forward orchestration, and log parsing into a native Rust adapter: `LlmSplitInferenceAdapter`. The Bash script will remain as an optional CLI convenience wrapper, but the Rust coordinator will natively manage inference sessions.
- **Consequence:** Clean TUI integration, unified resource accounting, and eliminated shell dependencies.

### ADR-2: Precompiled Android Workload Modules (Rejecting Unsafe On-Device Native Compilation)
- **Context:** Modern Android (API 34+) enforces strict `W^X` memory security, preventing execution of unsigned dynamic libraries (`.so`) dropped into writable application storage (`/data/local/tmp` or `files/`).
- **Decision:** All Android-side compute engines (`chunk_transform`, `image_batch`, `data_analytics`, `whisper.tflite`) must be packaged and signed as part of the Android worker APK or deployed as standalone CLI executables in `/data/local/tmp` with `chmod +x`.
- **Consequence:** The host plugin installer will verify that the worker APK possesses the target capability before scheduling work. Arbitrary dynamic `.so` injection without APK compilation is declared out of scope.

### ADR-3: Independent Task Fleet vs. Model-Layer Parallelism
- **Context:** The prompt requires clarifying multi-device capabilities.
- **Decision:**
  - Multi-phone setups will support **independent data-parallel tasks** (work-stealing across `chunk_transform`, `image_batch`, and `data_analytics`) via `FleetCoordinator`.
  - Multi-phone **model-layer parallelism** (splitting one LLM across 2+ phones) is decoupled and deferred to Phase 5.2, as it requires multi-hop RPC chaining not supported in stock `llama.cpp`.

---

## 5. Summary of Reused vs. Modified Components

| Existing Component | Action | Architectural Rationale |
|---|:---:|---|
| `pocketbridge-core/protocol/` | **Retain As-Is** | Fuzz-tested, zero-copy wire framing protocol is solid and reliable. |
| `pocketbridge-core/llm/partitioner.rs` | **Retain & Extend** | GGUF parsing and mathematical layer allocation are verified accurate. |
| `pocketbridge-core/fleet/` | **Retain & Harden** | Work-stealing queue and node tracking are implemented; require live hardware testing. |
| `scripts/deploy_and_run.sh` | **Retain as Wrapper** | Proven in 1B, 3B, and 7B trials; wrap its orchestration inside Rust native engine. |
| `pocketbridge-host/src/cli/exec.rs` | **Architectural Correction** | Remove misleading claim of arbitrary Linux binary execution; restrict to structured stream filters. |
| `pocketbridge-core/src/plugin/catalog.rs` | **Retain Isolation** | Unimplemented plugins must remain isolated as `Planned` until native engines exist. |
