# PocketBridge — Experiments & Empirical Benchmarking Methodology (`v1.0.0`)

This document outlines the reference hardware testbed, benchmarking methodology, instrumentation, and analytical models used to evaluate PocketBridge across **USB AOA 2.0**, **authenticated LAN**, and legacy **ADB** transports.

---

## 1. Reference Hardware Testbed

| Component | Hardware Specification | Role & Environment |
|---|---|---|
| **Host System** | Intel Core i5-13420H (8 Cores: 4P+4E, 12 Threads, up to 4.60 GHz), 16 GB DDR5 RAM | Linux x86_64 (`pocketbridge` v1.0.0 release build) |
| **Worker Device** | Samsung Galaxy S25 Ultra (`SM-S938B`), Qualcomm Snapdragon 8 Elite, 12 GB LPDDR5X RAM | Android 15 (API 35), `com.pocketbridge.worker` v1.0.0 release APK |
| **Primary Wired Link** | USB-C 3.2 Gen 1 | Direct **USB AOA 2.0** bulk endpoints (`StreamMux`, rootless `udev`) |
| **Wireless Link** | Local Wi-Fi / LAN (opt-in) | Authenticated TCP `:9876` discovered via mDNS (`_pocketbridge._tcp.`) |
| **Legacy Fallback** | USB-C with ADB debugging | Optional `adb forward` (`127.0.0.1:9876` / `127.0.0.1:50052`) |

---

## 2. Methodology & Instrumentation

- **Framing:** **4-byte big-endian length prefix + UTF-8 JSON envelope** (`MAX_ENVELOPE_SIZE = 4 MB`) over `StreamMux` (AOA 2.0) or authenticated TCP (LAN/ADB), with `protocol_version = 2` mutual HMAC-SHA256 authentication.
- **Execution:** `pocketbridge bench --runs 25 --transport compare`, `pocketbridge run --hybrid`, and `pocketbridge model run`, saving machine-readable reports to `benchmarks/results/`.
- **Metrics Collected:**
  - RTT: `median_ms`, `p95_ms`, `p99_ms`, `min_ms`, `max_ms`, `stddev_ms`.
  - Effective throughput (Mbps / MB/s) across payload sweeps.
  - End-to-end wall time ($T_{\text{wall}}$), host compute ($T_{\text{host}}$), worker compute ($T_{\text{worker}}$), and LLM prompt/generation `tok/s`.
  - Live battery %, charging state, temperature (°C), and thermal status (`ThermalMonitor`).
  - Correctness verified via SHA-256 digests.

---

## 3. Honesty & Anti-Fabrication Policy

- **No Mock Results:** Publish benchmark figures only from actual hardware runs.
- **Compare Transports Directly:** Report measured AOA 2.0 vs. LAN vs. ADB throughput and latency rather than quoting raw USB PHY theoretical maximums.
- **Preserve Historical Baselines:** Earlier October hardware audits ([AUDIT_REPORT_3B.md](../AUDIT_REPORT_3B.md), [AUDIT_REPORT_7B.md](../AUDIT_REPORT_7B.md), [verification_report.md](../verification_report.md)) record real ADB-era runs and remain unaltered for traceability.

---

## 4. Analytical Amortization & Breakeven Model

$$T_{\text{offload}} = T_{\text{serialize}} + T_{\text{upload}} + T_{\text{worker\_compute}} + T_{\text{download}} + T_{\text{deserialize}}$$

For hybrid concurrent execution with worker fraction $\alpha \in (0, 1)$:

$$T_{\text{hybrid}} = \max\Big( T_{\text{host}}(1 - \alpha), \; T_{\text{xfer}}(\alpha) + T_{\text{worker\_compute}}(\alpha) \Big) + T_{\text{combine}}$$

- **Small / low-density tasks ($T_{\text{compute}} \le T_{\text{xfer}}$):** Kept 100% local by the Policy Engine.
- **Partitionable compute-dense tasks ($T_{\text{compute}} \gg T_{\text{xfer}}$):** Split concurrently using live hardware capacity and thermal/battery headroom.

---

## 5. Thermal, Battery & Memory Safety Profiling

1. **Thermal Headroom:** Continuous polling via Android `PowerManager` thermal APIs and battery broadcasts; throttles or refuses offloading above configured thermal cutoffs.
2. **Power Safety:** Respects battery percentage cutoff and charging status, plus user-facing Pause/Resume controls in `MainActivity`.
3. **Bounded Memory:** Chunked streaming keeps control envelopes `<= 4 MB` and avoids unbounded buffering of bulk payloads.
