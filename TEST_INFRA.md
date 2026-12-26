<!-- v1.0.0-status-banner -->
> **Historical Test Plan Snapshot (October 22, 2026):** Hybrid fleet E2E test infrastructure doc preserved for traceability. For the full `v1.0.0` verification layers (including auth, AOA 2.0, LAN, gateway, render IPC, Android release lint/signing, and packaging), see [docs/TEST_PLAN.md](docs/TEST_PLAN.md). For current `v1.0.0` documentation, see [README.md](README.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/PROTOCOL.md](docs/PROTOCOL.md), [docs/SECURITY.md](docs/SECURITY.md), [docs/ROADMAP.md](docs/ROADMAP.md), and [TODO.md](TODO.md).

---

# E2E Test Infrastructure: Three-Node Hybrid Fleet Execution

## Overview
This document defines the 4-tier end-to-end (E2E) test infrastructure for PocketBridge's Three-Node Hybrid Fleet execution system. The fleet coordinates heterogeneous compute across:
1. **Host CPU**: In-process Arch Linux laptop CPU (`HOST_LOCAL_CPU`) running via `tokio::task::spawn_blocking` and local adapter runners with zero socket/serialization overhead.
2. **Phone 1 (High Performance)**: Samsung Galaxy S25 Ultra (`SM-S938B` / Qualcomm Snapdragon 8 Elite), connected via USB/ADB port forward or simulated via high-fidelity Tokio mock server.
3. **Phone 2 (Standard Performance)**: Samsung Galaxy S20 FE 5G (Qualcomm Snapdragon 865), connected via USB/ADB port forward or simulated via high-fidelity Tokio mock server.

Testing adheres to strict verification principles: bit-for-bit SHA-256 stream parity against independent single-worker reference implementations, zero facade tests, deterministic fault injection, honest hardware gating, and 100% automated CI pass rate.

---

## Architecture of Test Infrastructure

```
+---------------------------------------------------------------------------------------+
|                            E2E TEST HARNESS RUNNER                                    |
|  cargo test --test fleet_three_node_e2e_tests                                         |
+---------------------------------------------------------------------------------------+
        |                                       |                                   |
        v                                       v                                   v
+-----------------------+           +-----------------------+           +-----------------------+
|     Node 1: Host      |           |     Node 2: S25       |           |     Node 3: S20       |
|    HOST_LOCAL_CPU     |           |   phone_s25_ultra     |           |     phone_s20_fe      |
| In-process direct     |           | Mock TCP Server       |           | Mock TCP Server       |
| spawn_blocking        |           | Length-prefixed wire  |           | Length-prefixed wire  |
| 0ms serialization     |           | 20ms mobile latency   |           | 50ms mobile latency   |
+-----------------------+           +-----------------------+           +-----------------------+
        \                                       |                                   /
         \                                      |                                  /
          v                                     v                                 v
+---------------------------------------------------------------------------------------+
|                         DYNAMIC WORK STEALING & LEASE MACHINE                         |
|  - Monotonic (job_id, chunk_id, attempt_id) lease tracking                            |
|  - 25ms Watchdog timer with bounded expiration and priority LIFO reassignment         |
|  - Opportunistic work stealing balancing across heterogeneous node throughputs        |
|  - Idempotent suppression of late/superseded attempt commits                          |
|  - Bit-for-bit stream reassembly & verification against single-worker reference       |
+---------------------------------------------------------------------------------------+
```

---

## 4-Tier Test Methodology

### Tier 1: Feature Coverage (Core Functional Invariants)
Focuses on individual requirements R1–R4 working in isolation and baseline concurrent execution:
- **T1.1**: Three-Node Concurrent Execution (`chunk_transform.v1`): Host CPU, S25 Ultra, and S20 FE execute simultaneously, each completing $\ge 1$ chunk. Bit-for-bit SHA-256 parity verified against `execute_chunk_transform`.
- **T1.2**: Heterogeneous Dynamic Load Balancing: Verifies opportunistic allocation matching node speeds (Host fast, S25 medium, S20 slow) rather than static 1/3 equal partitioning.
- **T1.3**: Multi-Adapter: `image_batch.v1` Execution: 3-node concurrent execution across image transformation operations (`grayscale_invert`, `box_blur_3x3`, `downscale_half`) with manifest validation via `validate_image_batch_manifest`.
- **T1.4**: Multi-Adapter: `data_analytics.v1` Execution: 3-node concurrent execution across tabular dataset filtering and reduction, verified against `execute_analytics`.
- **T1.5**: Resilient Failover on Sudden Socket Drop: Mid-flight disconnection of S25 Ultra triggers immediate chunk reclamation and reassignment to Host CPU and S20 FE with zero data loss.
- **T1.6**: Watchdog Lease Timeout Recovery: Stalled worker exceeding lease deadline triggers watchdog expiration, retry counter decrement, attempt generation bump, and reassignment to surviving healthy nodes with late result suppression.

### Tier 2: Boundary & Corner Cases
Focuses on edge conditions, extreme sizing, and non-divisible partitions:
- **T2.1**: Single-Chunk Job in 3-Node Fleet: 1-chunk job submitted; exactly 1 node claims it, other 2 idle cleanly without hanging or error.
- **T2.2**: Prime Chunk Count Distribution: 17 chunks (prime, not divisible by 3) distributed across 3 nodes; work stealing cleanly drains all 17 chunks with no leftovers or duplicates.
- **T2.3**: Large Chunk Stress: High record count per chunk (30,000 records/chunk) without buffer overflow or frame corruptions.
- **T2.4**: Data Analytics Zero Matches: Extreme filter range matching 0 records; all nodes handle empty output buffers cleanly with correct SHA-256 digest of empty payload.
- **T2.5**: Data Analytics 100% Match Rate: Full pass range `[i64::MIN, i64::MAX]`; all records pass and stream reassembly matches reference bit-for-bit.
- **T2.6**: Image Batch Micro-Chunks: High chunk count with 1 image per chunk, testing rapid steal/commit loops under 3-node concurrency.

### Tier 3: Cross-Feature Combinations
Focuses on interaction between multiple complex runtime features:
- **T3.1**: Failover During Heterogeneous Load Balancing: Node disconnects while load balancer is actively assigning chunks based on disparate completion rates; remaining nodes dynamically compensate.
- **T3.2**: Dual Mobile Failure & Host CPU Solo Recovery: Both mobile nodes (S25 Ultra and S20 FE) disconnect at different times; in-process Host CPU detects both failures, reclaims all in-flight chunks, and completes the entire job solo.
- **T3.3**: Rapid Job Cancellation Under 3-Node Concurrency: Cancellation initiated while all 3 nodes have in-flight chunks; all leases released and tasks aborted within $\le 500\text{ ms}$.
- **T3.4**: Sequential Multi-Workload Queue Isolation: Back-to-back execution of different adapters (`chunk_transform.v1` followed by `data_analytics.v1`) on the same fleet; verifies clean session teardown and zero state leakage.

### Tier 4: Real-World Workload Scenarios & Hardware Gate
Focuses on production-scale workloads, throughput measurement, and honest hardware gating:
- **T4.1**: Real-World High-Throughput Compute: 24 chunks, 48,000 total records, 10 rounds PRNG transform across Host CPU + S25 Ultra + S20 FE. Measures wall-clock throughput (records/sec) and bit-for-bit SHA-256 parity against single-worker host baseline.
- **T4.2**: Real-World Batch Image Pipeline: 24 images (64x64) partitioned into 6 chunks, processed with `downscale_half`. Validates image dimensions (halved to 32x32), per-image digests, and full manifest integrity.
- **T4.3**: Real-World Tabular Analytics: 120,000 tabular records with range filter `[0, 500_000_000]`. Validates record count, XOR accumulator, and SHA-256 against single-node host analytics run.
- **T4.4**: Hardware Acceptance Gate & Physical Device Probe: Transparently checks ADB devices via `AdbTransport::detect_devices()`. If physical devices are present, validates live connection; if absent, logs `[HARDWARE GATE] Blocked at Physical Gate as expected` while 100% automated tests pass.

---

## Authoritative Output Derivation

| Workload | Authoritative Source | Verification Technique |
|---|---|---|
| `chunk_transform.v1` | `pocketbridge_core::execute_chunk_transform(&global_params)` | Concatenated byte stream hashed with SHA-256; must match single-worker baseline bit-for-bit (`summary.combined_sha256 == ref.output_sha256`). |
| `image_batch.v1` | `pocketbridge_core::process_single_image`, `validate_image_batch_manifest` | Each image index $k$ verified for dimension, RGB format, byte size, and per-image SHA-256 digest against deterministic generator. |
| `data_analytics.v1` | `pocketbridge_core::adapter::data_analytics::execute_analytics(&params)` | Filtered records buffer streamed through SHA-256, verified record count and XOR accumulator matching reference. |

---

## Test Execution Commands

```bash
# Run all three-node hybrid fleet E2E tests
cargo test --test fleet_three_node_e2e_tests --manifest-path host/Cargo.toml -- --nocapture

# Run specific tier
cargo test --test fleet_three_node_e2e_tests test_tier1 --manifest-path host/Cargo.toml
cargo test --test fleet_three_node_e2e_tests test_tier2 --manifest-path host/Cargo.toml
cargo test --test fleet_three_node_e2e_tests test_tier3 --manifest-path host/Cargo.toml
cargo test --test fleet_three_node_e2e_tests test_tier4 --manifest-path host/Cargo.toml

# Full workspace check
cargo test --workspace --manifest-path host/Cargo.toml
```
