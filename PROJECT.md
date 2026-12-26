<!-- v1.0.0-status-banner -->
> **Historical Milestone Plan (October 2026):** Earlier three-node hybrid fleet & cockpit planning snapshot preserved for traceability. All planned milestones (including TUI redesign, Ollama gateway real streaming, and active Rendering Dispatcher) are now implemented in `v1.0.0`. For current `v1.0.0` documentation, see [README.md](README.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/PROTOCOL.md](docs/PROTOCOL.md), [docs/SECURITY.md](docs/SECURITY.md), [docs/ROADMAP.md](docs/ROADMAP.md), and [TODO.md](TODO.md).

---

# Project: PocketBridge Three-Node Hybrid Fleet Execution System

## Architecture
PocketBridge coordinates distributed compute across a heterogeneous three-node hybrid fleet:
1. **Host CPU**: Arch Linux laptop (Intel Core i5-13420H, 12 threads), executing in-process via `tokio::task::spawn_blocking` and local adapter runners with zero socket/serialization overhead.
2. **Phone 1 (High Performance)**: Samsung Galaxy S25 Ultra (`SM-S938B`, Qualcomm Snapdragon 8 Elite), connected via USB/ADB port forward.
3. **Phone 2 (Standard Performance)**: Samsung Galaxy S20 FE 5G (Qualcomm Snapdragon 865), connected via USB/ADB port forward.
4. **Mock Worker Subsystem**: High-fidelity Tokio `TcpListener` mock servers speaking the length-prefixed `Envelope` wire protocol for deterministic automated testing in CI when physical devices are offline.

Work is scheduled via `FleetWorkQueue`, which enforces an immutable lease state machine (`Pending` -> `InFlight` -> `Committed`/`Cancelled`) with monotonic attempt generation tracking, bounded lease expiration (watchdog timer), priority LIFO reassignment, health fencing, and idempotent suppression of late/superseded results.

```
+-----------------------------------------------------------------------------------+
|                        POCKETBRIDGE FLEET COORDINATOR                             |
|                                                                                   |
|  [ Dynamic Work-Stealing Queue: FleetWorkQueue ]                                  |
|   - Fine-grained Micro-Chunks (K >= 12-24)                                        |
|   - Monotonic attempt_id per lease                                                |
|   - 25ms Lease Watchdog & Priority Reassignment                                   |
|   - Real-time EMA Throughput Load Balancer                                        |
+-----------------------------------------------------------------------------------+
        |                                   |                                |
  [Local Channel]                     [ADB Forward]                    [ADB Forward]
        |                                   |                                |
        v                                   v                                v
+------------------+             +----------------------+         +----------------------+
|  HOST LOCAL CPU  |             |  GALAXY S25 ULTRA    |         |  GALAXY S20 FE 5G    |
|  Arch Linux i5   |             |  Snapdragon 8 Elite  |         |  Snapdragon 865      |
|  (LocalWorker)   |             |  (RemoteAdbWorker)   |         |  (RemoteAdbWorker)   |
+------------------+             +----------------------+         +----------------------+
```

---

## Feature Inventory
| # | Feature | Description | Milestone | Source |
|---|---------|-------------|-----------|--------|
| F1 | Clippy & Repository Safety Baseline | Fix `clippy::too-many-arguments` in `fleet.rs`, ensure zero warnings and working tree preservation | M1 | ORIGINAL_REQUEST §Acceptance Criteria |
| F2 | First-Class Host Local Compute Node | Elevate `WorkerNode` with `WorkerKind::LocalCpu` vs `WorkerKind::RemoteAdb` in `FleetManager` and unify `active_nodes` | M1 | ORIGINAL_REQUEST §R1 |
| F3 | `ImageBatchParams` Offset Partitioning | Add `start_image_index: u32` (default 0) to `ImageBatchParams` in Rust and Android Kotlin | M2 | ORIGINAL_REQUEST §R3 |
| F4 | `DataAnalyticsParams` Offset Partitioning | Add `start_index: u64` (default 0) to `DataAnalyticsParams` in Rust and Android Kotlin | M2 | ORIGINAL_REQUEST §R3 |
| F5 | Deterministic Stream Reassembly for All Adapters | Eliminate hex string hashing in `FleetWorkQueue::aggregate_results`; implement bit-for-bit SHA-256 stream reassembly for `image_batch.v1` and `data_analytics.v1` | M2 | ORIGINAL_REQUEST §R3, Acceptance Criteria |
| F6 | Standalone Adapter Aggregation & Validation | Implement `aggregate_image_batch_results` and `aggregate_data_analytics_results` with bit-for-bit reference verification | M2 | ORIGINAL_REQUEST §R3 |
| F7 | Heterogeneous Dynamic Load Balancer | Implement throughput-aware opportunistic work stealing and micro-chunking based on real-time node completion rates | M3 | ORIGINAL_REQUEST §R2 |
| F8 | Workload Chunk Partitioning Helper | Provide unified `partition_workload_chunks` helper generating valid offset-aware chunks for all 3 adapters | M3 | ORIGINAL_REQUEST §R3 |
| F9 | Three-Node Unified Concurrent Execution | Execute workloads across Host CPU + S25 Ultra + S20 FE (or high-fidelity mock workers) with verified non-zero chunk completion per node | M4 | ORIGINAL_REQUEST §R1 |
| F10 | Resilient Failover & Lease Reassignment | Mid-flight disconnect/timeout automatically reclaims in-flight chunks to surviving nodes with zero orphaned locks | M4 | ORIGINAL_REQUEST §R4 |
| F11 | Honest Hardware Gate & Simulation Parity | Transparently evaluate `adb devices -l`; report `BLOCKED AT PHYSICAL GATE` honestly if devices absent while passing 100% automated tests | M4 | ORIGINAL_REQUEST §Acceptance Criteria |
| F12 | Full Workspace Regression & Integrity Verification | Pass `cargo test --workspace` and `cargo clippy --workspace -- -D warnings`; verify zero cheating and authentic execution via Forensic Audit | M5 | Teamwork Protocol |
| F13 | Complete Removal of TUI Tab 3 (Inference Tab) | Completely remove manual inference screen, sliders, prompt inputs, and file pickers from TUI | M6 | User Request §Zero-Friction Cockpit |
| F14 | Cockpit Redesign (Fleet + Host + 1-Click Plugins) | Rebuild Dashboard into central cockpit showing host specs, phone fleet, and 1-click plugin toggles | M6 | User Request §Zero-Friction Cockpit |
| F15 | Transparent Ollama Interceptor Gateway | Zero-touch HTTP proxy on port 11434: auto-detects `ollama run <model>`, calculates layer split, boots phone RPC, and streams tokens | M6 | User Request §Zero-Friction Cockpit |
| F16 | Pluggable Distributed Rendering Dispatcher | Architecture and stub for intercepting external 3D (Blender) and media tasks for distributed tile/frame rendering | M6 | User Request §Zero-Friction Cockpit |

---

## Milestones
| # | Name | Scope | Dependencies | Status |
|---|------|-------|-------------|--------|
| M1 | Host Local Compute Node & Clippy Baseline | Fix `fleet.rs` clippy error; add `WorkerKind` to `WorkerNode`; integrate host CPU into `FleetManager` | none | **DONE** (Gate PASS: 0 clippy warnings, 100% tests pass, Clean Audit) |
| M2 | Multi-Adapter Deterministic Workload Verification | Add offset params to `image_batch` and `data_analytics` in Rust/Kotlin; bit-for-bit stream aggregation | M1 | **IN_PROGRESS** |
| M3 | Dynamic Load Balancing & Micro-Chunk Scheduling | Real-time throughput estimation (EMA); opportunistic work stealing; straggler mitigation | M2 | PLANNED |
| M4 | Three-Node Hybrid Coordination & Resilient Failover | 3-node concurrent execution across host + 2 phones (mock/real); disconnect failover; hardware gate | M3 | PLANNED |
| M5 | E2E Testing, Adversarial Verification & Victory Audit | Run 4-tier E2E suite; Reviewer, Challenger, and Forensic Auditor verification; Sentinel victory report | M4 | PLANNED |
| M6 | Zero-Friction Transparent Workload Interception & Cockpit Redesign | Remove Tab 3 from TUI; Cockpit dashboard redesign; build transparent Ollama interceptor gateway (zero-config `ollama run` layer division); rendering dispatcher architecture | M2 | **NEXT TODO** |

---

## Code Layout & Write Boundaries
- `host/pocketbridge-core/src/fleet/manager.rs`: `WorkerKind`, local node registration in `FleetManager`.
- `host/pocketbridge-core/src/fleet/mod.rs`: `FleetCoordinator` integration with unified nodes.
- `host/pocketbridge-core/src/fleet/work_stealing.rs`: `FleetWorkQueue::aggregate_results`, stream reconstruction, throughput metrics.
- `host/pocketbridge-core/src/adapter/image_batch.rs`: `ImageBatchParams` (`start_image_index`), manifest aggregation.
- `host/pocketbridge-core/src/adapter/data_analytics.rs`: `DataAnalyticsParams` (`start_index`), record stream aggregation.
- `worker-android/app/src/main/java/com/pocketbridge/worker/protocol/Messages.kt`: Offset params in Kotlin.
- `worker-android/app/src/main/java/com/pocketbridge/worker/runtime/`: Engine offset integration.
- `pocketbridge-host/src/cli/fleet.rs`: CLI argument fix for Clippy.
- `host/pocketbridge-core/tests/`: Test files `fleet_three_node_e2e_tests.rs`, `fleet_multi_adapter_tests.rs`, etc.
- Concurrent workers MUST NOT write to the same files.
