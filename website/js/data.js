// Pure ES module data constants for PocketBridge Showcase (1:1 port of pocketbridgeData.ts)

export const SECTION_IDS = {
  capabilities: 'capabilities',
  audience: 'audience',
  architecture: 'architecture',
  tuiCli: 'tui-cli',
  plugins: 'plugins',
  benchmarks: 'benchmarks',
  install: 'install',
  specs: 'specs',
};

export const NAV_LINKS = [
  { id: SECTION_IDS.capabilities, href: '#capabilities', label: 'Capabilities' },
  { id: SECTION_IDS.architecture, href: '#architecture', label: 'Architecture' },
  { id: SECTION_IDS.tuiCli, href: '#tui-cli', label: 'TUI & CLI' },
  { id: SECTION_IDS.plugins, href: '#plugins', label: 'Plugins' },
  { id: SECTION_IDS.benchmarks, href: '#benchmarks', label: 'Benchmarks' },
  { id: SECTION_IDS.install, href: '#install', label: 'Install' },
];

export const CATEGORY_TILES = [
  {
    id: 'cat-aoa',
    label: 'USB AOA 2.0',
    sublabel: 'Zero-ADB wire',
    icon: 'usb',
    targetSection: SECTION_IDS.capabilities,
    inspectId: 'cap-usb-aoa',
  },
  {
    id: 'cat-lan',
    label: 'Guided LAN',
    sublabel: '_pocketbridge._tcp',
    icon: 'wifi',
    targetSection: SECTION_IDS.capabilities,
    inspectId: 'cap-mdns-lan',
  },
  {
    id: 'cat-llm',
    label: 'Split LLM',
    sublabel: 'GGML RPC tunnel',
    icon: 'cpu',
    targetSection: SECTION_IDS.benchmarks,
    inspectId: 'cap-ggml-rpc',
  },
  {
    id: 'cat-ollama',
    label: 'Ollama Gateway',
    sublabel: 'Port 11434 API',
    icon: 'server',
    targetSection: SECTION_IDS.capabilities,
    inspectId: 'cap-ollama-gateway',
  },
  {
    id: 'cat-tui',
    label: '9-View TUI',
    sublabel: 'ratatui console',
    icon: 'terminal',
    targetSection: SECTION_IDS.tuiCli,
  },
  {
    id: 'cat-plugins',
    label: '7 Plugins',
    sublabel: 'SHA-256 synced',
    icon: 'blocks',
    targetSection: SECTION_IDS.plugins,
  },
  {
    id: 'cat-render',
    label: 'Render Sock',
    sublabel: 'render.sock',
    icon: 'layers',
    targetSection: SECTION_IDS.capabilities,
    inspectId: 'cap-render-sock',
  },
  {
    id: 'cat-fleet',
    label: 'Fleet Mesh',
    sublabel: 'Work stealing',
    icon: 'network',
    targetSection: SECTION_IDS.plugins,
    inspectId: 'phone-cluster',
  },
];

export const AUDIENCE_JOURNEYS = {
  'end-user': {
    mode: 'end-user',
    label: 'End Users',
    headline: 'Zero developer tools required.',
    summary:
      'No Rust, Cargo, Android Studio, Android SDK, or ADB. Install the Linux package and signed Android APK, pair with a 6-digit code, and toggle workloads from the TUI.',
    highlights: [
      'Auto-provisions checksummed llama-cli (-DGGML_RPC=ON) and ffmpeg into ~/.pocketbridge/bin/',
      'Non-root USB AOA 2.0 access via udev rules or 1-tap Allow Local Network (LAN)',
      'Live phone Battery %, Temperature, Thermal Status, RAM Headroom, and Pause/Resume controls',
    ],
    steps: [
      {
        step: '01',
        title: 'Install Linux host & setup runtimes',
        detail:
          'Install via ./install.sh, .deb, Arch PKGBUILD, or tarball, then initialize config, plugins, udev rules, and checksummed runtime binaries.',
        command: 'pocketbridge setup',
      },
      {
        step: '02',
        title: 'Install Android Worker APK & pair',
        detail:
          'Install pocketbridge-worker-v1.0.0-release.apk (Android 8.0+ / API 26+), connect USB-C or toggle LAN, and enter the rotating 6-digit pairing code.',
        command: 'pocketbridge connect --pair-code 123456',
      },
      {
        step: '03',
        title: 'Launch TUI & toggle workloads',
        detail:
          'Press [1] Dashboard and toggle LLM Auto-Split or Rendering Dispatcher with 1 click. Existing Ollama clients work immediately on 127.0.0.1:11434.',
        command: 'pocketbridge',
      },
    ],
  },
  developer: {
    mode: 'developer',
    label: 'Developers',
    headline: 'Framed wire protocol & native ARM64 execution.',
    summary:
      'Built on a Rust core workspace (pocketbridge-core + pocketbridge-host), Kotlin WorkerService (exported=false), native C++ NEON kernel, and in-band GGML RPC multiplexing.',
    highlights: [
      '4-byte big-endian u32 length + JSON Envelope up to 4 MB (no magic-byte header prefix)',
      'Mutual HMAC-SHA256 challenge-response (protocol_version = 2) with AndroidKeyStore AES/GCM/NoPadding',
      'Bundled ARM64 libggml_rpc_server.so executed directly from nativeLibraryDir over RPC_TUNNEL_*',
    ],
    steps: [
      {
        step: '01',
        title: 'Verify Rust workspace & test suite',
        detail:
          'Run formatting, strict clippy lints, workspace unit tests, and release binaries across pocketbridge-core and pocketbridge-host.',
        command: 'cargo test --manifest-path host/Cargo.toml --workspace',
      },
      {
        step: '02',
        title: 'Build signed Android Worker APK',
        detail:
          'Generate release keystore and compile Kotlin WorkerService plus C++20 native kernel (-O3 -flto -fvisibility=hidden) targeting arm64-v8a.',
        command: 'cd worker-android && ./gradlew testDebugUnitTest lintRelease assembleRelease',
      },
      {
        step: '03',
        title: 'Package & verify SHA256SUMS',
        detail:
          'Produce .tar.gz, .deb, llama-rpc bundle, and signed APK artifacts verified with sha256sum -c SHA256SUMS.',
        command: './scripts/package_linux.sh && (cd dist && sha256sum -c SHA256SUMS)',
      },
    ],
  },
};

export const CAPABILITIES = [
  {
    id: 'cap-usb-aoa',
    category: 'Transport',
    badge: 'Zero ADB',
    title: 'Zero-ADB USB AOA 2.0',
    subtitle: 'Direct USB bulk endpoints without Developer Options or ADB.',
    summary:
      'Negotiates Android Open Accessory 2.0 directly over USB Control Endpoint 0 (requests 51, 52, 53) and switches the phone into accessory bulk streaming mode with non-root udev permissions.',
    endUserNote:
      'Plug in over USB-C and approve the Android USB accessory prompt once. USB Debugging and ADB do not need to be installed or enabled.',
    developerNote:
      'Uses 99-pocketbridge-aoa.rules (MODE="0660", TAG+="uaccess") covering Google AOA PIDs 0x2D00..0x2D05 and major OEM VIDs (Google, Samsung, Xiaomi, OnePlus, Nothing, Motorola, Sony, ASUS, LG, HTC, Huawei, OPPO/Realme/Vivo).',
    specs: [
      { label: 'Protocol', value: 'Android Open Accessory 2.0' },
      { label: 'Control EP0', value: 'Requests 51 (>=2), 52 (6 strings), 53' },
      { label: 'Linux Access', value: '99-pocketbridge-aoa.rules (uaccess)' },
      { label: 'Fallback', value: '--adb flag supported for legacy workflows' },
    ],
    command: 'pocketbridge setup --install-udev && pocketbridge connect --pair-code 123456',
  },
  {
    id: 'cap-mdns-lan',
    category: 'Transport',
    badge: 'mDNS + URI',
    title: 'Guided mDNS LAN Pairing',
    subtitle: 'Zero-cable discovery over _pocketbridge._tcp.local on port 9876.',
    summary:
      'Android NsdManager advertises _pocketbridge._tcp.local on port 9876 over multicast mDNS (224.0.0.251:5353), paired via a rotating 6-digit code or pocketbridge://pair URI.',
    endUserNote:
      'Toggle Allow Local Network (LAN) in the PocketBridge Worker app and enter the 6-digit code or copy the pairing URI into your terminal or TUI Pair Modal (p).',
    developerNote:
      'Supports auto mDNS resolution, explicit --lan host:port endpoints, and deep-link URI parsing (pocketbridge://pair?host=...&port=9876&code=...&id=...).',
    specs: [
      { label: 'Service Type', value: '_pocketbridge._tcp.local' },
      { label: 'Port / Multicast', value: 'TCP 9876 · mDNS 224.0.0.251:5353' },
      { label: 'Pairing UX', value: '6-digit rotating code or URI' },
      { label: 'Control', value: 'New Code & LAN toggle in app' },
    ],
    command: 'pocketbridge connect --lan 192.168.1.42:9876 --pair-code 123456',
  },
  {
    id: 'cap-hmac-auth',
    category: 'Security',
    badge: 'protocol_version = 2',
    title: 'HMAC-SHA256 + AndroidKeyStore',
    subtitle: 'Mutual challenge-response with hardware-backed key storage.',
    summary:
      'AuthChallenge, AuthProof, and AuthResult negotiate protocol_version = 2 over PB-PAIR-V2: and DERIVE: keys to mint a persistent 256-bit paired_token.',
    endUserNote:
      'Pair once with the 6-digit code. Subsequent USB or LAN sessions re-authenticate automatically without re-entering codes.',
    developerNote:
      'Tokens persist in AndroidKeyStore (AES/GCM/NoPadding) on Android and ~/.pocketbridge/paired_devices.json (0600) on Linux. WorkerService sets android:exported="false" and android:allowBackup="false".',
    specs: [
      { label: 'Handshake', value: 'Mutual HMAC-SHA256 (v2)' },
      { label: 'Key Derivation', value: 'PB-PAIR-V2: & DERIVE: -> 256-bit token' },
      { label: 'Android Store', value: 'AndroidKeyStore (AES/GCM/NoPadding)' },
      { label: 'Linux Store', value: '~/.pocketbridge/paired_devices.json (0600)' },
    ],
    command: 'pocketbridge profile',
  },
  {
    id: 'cap-ggml-rpc',
    category: 'Inference',
    badge: 'In-Band Tunnel',
    title: 'In-Band GGML RPC Tunnel',
    subtitle: 'Split transformer layers without adb push or adb forward.',
    summary:
      'Bundles ARM64 libggml_rpc_server.so inside the signed APK nativeLibraryDir and tunnels llama-cli --rpc tensors over RPC_CONTROL and RPC_TUNNEL_* frames.',
    endUserNote:
      'Inspect, preflight, and run GGUF models with automatic host/phone layer partitioning so your phone shares RAM and compute without manual tuning.',
    developerNote:
      'StreamMux multiplexes control envelopes and GGML RPC tensor payloads (SET_TENSOR, GET_TENSOR, GRAPH_COMPUTE, GRAPH_RECOMPUTE) over the authenticated AOA/LAN link.',
    specs: [
      { label: 'Worker Binary', value: 'libggml_rpc_server.so (nativeLibraryDir)' },
      { label: 'Host Binary', value: 'llama-cli (-DGGML_RPC=ON)' },
      { label: 'Multiplexing', value: 'RPC_CONTROL + RPC_TUNNEL_* frames' },
      { label: 'Partitioning', value: 'Mathematical KV + weight RAM solver' },
    ],
    command:
      'pocketbridge model run ~/.pocketbridge/models/Llama-3.2-3B-Instruct-Q4_K_M.gguf --layers auto --ctx-size 2048 --prompt "Explain distributed layer offloading."',
  },
  {
    id: 'cap-ollama-gateway',
    category: 'Gateway',
    badge: ':11434 API',
    title: 'Ollama Port 11434 Gateway',
    subtitle: 'Drop-in HTTP token streaming with automatic port conflict fallback.',
    summary:
      'Exposes an axum Ollama-compatible gateway on 127.0.0.1:11434, intercepting POST /api/generate and /api/chat and streaming real incremental tokens from llama-cli --rpc.',
    endUserNote:
      'Enable LLM Auto-Split in the TUI Dashboard [1]. Any local Ollama client or IDE extension automatically uses the paired laptop + phone split backend.',
    developerNote:
      'If port 11434 is already held by an existing Ollama daemon, PocketBridge binds 11435..=11444 automatically and proxies unintercepted endpoints upstream, surfacing errors without synthetic responses.',
    specs: [
      { label: 'Primary Bind', value: '127.0.0.1:11434' },
      { label: 'Conflict Fallback', value: '11435..=11444 + upstream proxy' },
      { label: 'Intercepted Routes', value: 'POST /api/generate, POST /api/chat' },
      { label: 'Streaming', value: 'Incremental llama-cli tokens (no mocks)' },
    ],
    command: 'pocketbridge model preflight ~/.pocketbridge/models/Llama-3.2-3B-Instruct-Q4_K_M.gguf',
  },
  {
    id: 'cap-render-sock',
    category: 'Dispatch',
    badge: 'render.sock',
    title: 'Render Dispatcher (render.sock)',
    subtitle: 'Spatial tile & frame-range rendering with SHA-256 verification.',
    summary:
      'Built-in distributed_rendering.v1 listens on ~/.pocketbridge/render.sock (0600), partitioning spatial tiles or frame ranges across blender, ffmpeg, or custom backends.',
    endUserNote:
      'Toggle Rendering Dispatcher ON with [Space] on Dashboard card 2 or submit jobs via pocketbridge render submit.',
    developerNote:
      'RenderDispatcherManager slices canvas bounds (--tile-width, --tile-height, --pixel-format rgba8) or frame intervals (partition_frame_range) and stitches SHA-256-verified TilePacket outputs.',
    specs: [
      { label: 'Unix Socket', value: '~/.pocketbridge/render.sock (0600)' },
      { label: 'Adapter ID', value: 'distributed_rendering.v1' },
      { label: 'Backends', value: 'blender, ffmpeg, custom' },
      { label: 'Integrity', value: 'SHA-256 TilePacket verification' },
    ],
    command:
      'pocketbridge render submit --backend custom --scene scene.json --output rendered.raw --width 256 --height 256 --tile-width 128 --tile-height 128 --pixel-format rgba8',
  },
];

export const SAFETY_CARDS = [
  {
    id: 'safe-cost-model',
    category: 'Scheduler',
    badge: '1.15x Gate',
    title: 'Explainable Cost Model',
    subtitle: 'Only offloads when predicted speedup beats transfer cost.',
    summary:
      'Evaluates compute time, USB/LAN serialization overhead, and link RTT before dispatching. Small payloads stay local unless projected speedup exceeds the 1.15x safety margin.',
    endUserNote:
      'Tiny tasks never get slower from USB round-trips—PocketBridge shows why a task runs local, remote, or hybrid in TUI Scheduler [5].',
    developerNote:
      'Inspect analytical decisions via pocketbridge plan or TUI [5] with interactive host-load simulation (h), scale tuning (+ / -), and explicit operator approval (a / --approve).',
    specs: [
      { label: 'Default Margin', value: '1.15x minimum speedup gate' },
      { label: 'Modes', value: 'Local-only, Remote-only, Hybrid split' },
      { label: 'Approval', value: 'Operator gate (a / --approve)' },
      { label: 'Simulation', value: 'Host load & scale tuning in TUI [5]' },
    ],
    command: 'pocketbridge plan',
  },
  {
    id: 'safe-thermal-battery',
    category: 'Device Protection',
    badge: 'Thermal Guard',
    title: 'Thermal & Battery Gates',
    subtitle: 'Live Android telemetry guards passive smartphone cooling.',
    summary:
      'ThermalMonitor, PowerStateReceiver, and WakeLockManager stream live battery %, temperature, thermal status, and RAM headroom so heavy compute yields before throttling.',
    endUserNote:
      'Tap Pause Compute in the Android Worker app anytime to halt offloading immediately without breaking pairing.',
    developerNote:
      'TUI SchedulerPoliciesConfig defaults battery_cutoff_pct to 15% unplugged while core SchedulerConfig defaults min_battery_percent to 20%, rejecting moderate/severe/critical thermal states.',
    specs: [
      { label: 'Android Monitors', value: 'ThermalMonitor + PowerStateReceiver' },
      { label: 'Battery Cutoff', value: '15% TUI policy / 20% core default' },
      { label: 'Thermal Gate', value: 'Rejects moderate / severe / critical' },
      { label: 'User Override', value: 'Pause Compute / Resume Compute' },
    ],
    command: 'pocketbridge doctor',
  },
  {
    id: 'safe-no-shell',
    category: 'Isolation',
    badge: 'Typed RPC',
    title: 'No Arbitrary Shell Execution',
    subtitle: 'Strict adapter ID sanitization and verified artifact manifests.',
    summary:
      'PocketBridge never exposes remote shell execution over the wire. Only typed Envelope operations, sanitized plugin IDs, and SHA-256-verified payloads run on the worker.',
    endUserNote:
      'Your phone only executes vetted PocketBridge compute adapters—never arbitrary remote terminal commands.',
    developerNote:
      'WorkerService runs with android:exported="false" and android:allowBackup="false"; outputs return SHA-256-checked RESULT_MANIFEST packets and plugins verify payload.bin digests.',
    specs: [
      { label: 'Remote Shell', value: 'Disabled (0 shell endpoints)' },
      { label: 'Service Export', value: 'android:exported="false"' },
      { label: 'Plugin Sync', value: 'Sanitized IDs + SHA-256 payload.bin' },
      { label: 'Result Check', value: 'SHA-256 RESULT_MANIFEST verification' },
    ],
    command: 'pocketbridge doctor --json',
  },
  {
    id: 'safe-fleet',
    category: 'Resilience',
    badge: '25 ms Watchdog',
    title: 'Fault-Tolerant Fleet Work Stealing',
    subtitle: 'Multi-phone FleetWorkQueue with automatic chunk failover.',
    summary:
      'Partitions multi-chunk workloads across connected Android workers and optionally the host CPU, reassigning stalled chunks using a 25 ms watchdog poll tick and 5,000 ms default lease (<= 100 ms reassignment).',
    endUserNote:
      'Connect more than one phone to pool cores across devices; disconnecting one worker lets remaining nodes finish the job.',
    developerNote:
      'FleetWorkQueue manages chunk leases, optional --include-host co-execution, and cancellation tests via pocketbridge fleet --chunks N --cancel-after-ms.',
    specs: [
      { label: 'Queue Engine', value: 'FleetWorkQueue (phone_cluster.v1)' },
      { label: 'Lease Watchdog', value: '25 ms watchdog poll tick, 5,000 ms default lease (<= 100 ms reassignment)' },
      { label: 'Host Assist', value: '--include-host co-execution' },
      { label: 'Resilience', value: 'Automatic failover on worker drop' },
    ],
    command: 'pocketbridge fleet -a chunk_transform --records 1000000 --chunks 16',
  },
];

export const TRANSPORT_MODES = [
  {
    id: 'aoa',
    label: 'USB AOA 2.0',
    badge: 'Zero-ADB Wire',
    headline: 'Direct USB bulk streaming without ADB',
    summary:
      'Host sends USB EP0 accessory handshake (51/52/53), authenticates protocol_version = 2 via mutual HMAC-SHA256, and streams length-prefixed JSON envelopes over bulk endpoints.',
    wireFormat: '[4-byte big-endian u32 length][JSON Envelope <= 4 MB] (no magic-byte prefix)',
    endpoint: '99-pocketbridge-aoa.rules -> USB Bulk IN/OUT',
    packetLabel: 'AOA BULK · u32 BE + JSON',
    accentHex: '#4DA3FF',
    stages: [
      {
        label: 'EP0 Accessory Switch',
        detail: 'Requests 51 (>=2), 52 (6 identity strings), 53 (start accessory)',
        metric: '0 ADB daemons',
      },
      {
        label: 'HMAC-SHA256 v2 Auth',
        detail: 'AuthChallenge -> AuthProof -> AuthResult using PB-PAIR-V2: & DERIVE:',
        metric: '256-bit token',
      },
      {
        label: 'StreamMux Framing',
        detail: '4-byte BE u32 length + JSON Envelope up to MAX_ENVELOPE_SIZE (4 MB)',
        metric: 'No magic header',
      },
      {
        label: 'WorkerService Dispatch',
        detail: 'WorkerService (exported=false) routes typed work to C++ NEON / JNI',
        metric: 'SHA-256 manifest',
      },
    ],
  },
  {
    id: 'lan',
    label: 'mDNS LAN',
    badge: 'Wireless 9876',
    headline: 'Guided local network pairing & TCP link',
    summary:
      'Android NsdManager advertises _pocketbridge._tcp.local on port 9876 over multicast mDNS. A 6-digit rotating pairing code bootstraps persistent AndroidKeyStore credentials.',
    wireFormat: '[4-byte big-endian u32 length][JSON Envelope <= 4 MB] over TCP :9876',
    endpoint: 'mDNS 224.0.0.251:5353 -> TCP :9876',
    packetLabel: 'LAN TCP :9876 · _pocketbridge._tcp',
    accentHex: '#34D399',
    stages: [
      {
        label: 'NsdManager Discovery',
        detail: 'Advertises _pocketbridge._tcp.local + pocketbridge://pair?... URI',
        metric: 'Port 9876',
      },
      {
        label: '6-Digit Code Bootstrap',
        detail: 'Mutual HMAC-SHA256 proof stored in AndroidKeyStore AES/GCM/NoPadding',
        metric: '0600 Linux JSON',
      },
      {
        label: 'UnifiedTransport Stream',
        detail: 'Identical Envelope schema (message_id, session_id, kind, sent_at_unix_ms)',
        metric: '4 MB max frame',
      },
      {
        label: 'Thermal & Lease Guard',
        detail: 'Live Battery %, °C, and RAM headroom protect passive mobile cooling',
        metric: 'Pause / Resume',
      },
    ],
  },
  {
    id: 'rpc',
    label: 'GGML RPC Split',
    badge: 'In-Band Tensor Mux',
    headline: 'Transformer layer offloading inside authenticated frames',
    summary:
      'llama-cli --rpc traffic tunnels inside RPC_CONTROL and RPC_TUNNEL_* frames to bundled libggml_rpc_server.so running from Android nativeLibraryDir.',
    wireFormat: 'Ollama :11434 -> llama-cli --rpc -> RPC_TUNNEL_* -> libggml_rpc_server.so',
    endpoint: '127.0.0.1:11434 -> StreamMux RPC_TUNNEL_*',
    packetLabel: 'RPC_TUNNEL_* · Layers 16..31',
    accentHex: '#FBBF24',
    stages: [
      {
        label: 'Ollama Gateway (:11434)',
        detail: 'Intercepts /api/generate & /api/chat (auto-fallback 11435..=11444)',
        metric: 'Real tokens',
      },
      {
        label: 'GGUF Layer Partitioner',
        detail: 'Solves host embeddings + early blocks vs phone tail blocks + LM head',
        metric: 'Non-LMK safe',
      },
      {
        label: 'In-Band RPC Tunnel',
        detail: 'Multiplexes SET_TENSOR, GET_TENSOR, GRAPH_COMPUTE over AOA/LAN',
        metric: 'No adb forward',
      },
      {
        label: 'ARM64 RPC Server',
        detail: 'Bundled libggml_rpc_server.so computes layers & streams logits back',
        metric: '47/47 graph reuse',
      },
    ],
  },
];

export const TUI_SCREENS = [
  {
    key: '1',
    id: 'dashboard',
    name: 'Dashboard',
    purpose:
      'Live Linux /proc metrics, connected phone telemetry, 1-Click LLM Auto-Split & Rendering Dispatcher toggles, and activity feed.',
    shortcuts: ['Space Toggle Card', 'c Connect', 'p Pair Modal', 'Ctrl+P Palette'],
    lines: [
      { label: 'HOST CPU / RAM', value: 'i5-13420H (12 vCPU) · 9.92 GiB free / 15.32 GiB', tone: 'accent' },
      { label: 'WORKER LINK', value: 'Galaxy S25 Ultra · USB AOA 2.0 · HMAC-SHA256 v2', tone: 'emerald' },
      { label: 'PHONE TELEMETRY', value: '46% Battery · 33.1°C Nominal · 2,780 MiB safe headroom', tone: 'emerald' },
      { label: 'ACTIVITY FEED', value: 'StreamMux ready · 7 bundled plugins verified in ~/.pocketbridge/plugins', tone: 'muted' },
    ],
  },
  {
    key: '2',
    id: 'devices',
    name: 'Devices',
    purpose:
      'Multi-node compute table and hardware profiler detailing SoC, RAM headroom, battery state, thermals, and active transport.',
    shortcuts: ['r Refresh Profile', 'd Disconnect', 'c Reconnect'],
    lines: [
      { label: 'NODE #0 (HOST)', value: 'Arch Linux x86_64 · 12 threads · AVX2 SIMD ready', tone: 'accent' },
      { label: 'NODE #1 (PHONE)', value: 'SM-S938B (Snapdragon 8 Elite) · arm64-v8a · AOA 2.0', tone: 'emerald' },
      { label: 'SECURITY STORE', value: 'AndroidKeyStore AES/GCM/NoPadding + paired_devices.json (0600)', tone: 'muted' },
      { label: 'CAPABILITIES', value: 'NEON kernel + libggml_rpc_server.so + MediaCodec + WebView', tone: 'accent' },
    ],
  },
  {
    key: '3',
    id: 'bridge',
    name: 'Bridge',
    purpose:
      'Plugin Hub & interactive Workload Runner drawer for installing, removing, configuring, and executing all 7 plugins.',
    shortcuts: ['i Install', 'u Remove', 'Enter / w Run', 'x Cancel'],
    lines: [
      { label: 'image-batch (v1.0.0)', value: 'HardwareTested · Apache-2.0 · box_blur_3x3 · 256/128 MB', tone: 'emerald' },
      { label: 'data-analytics (v1.0.0)', value: 'HardwareTested · Apache-2.0 · CSV/TSV reduce · 128/64 MB', tone: 'emerald' },
      { label: 'llm-llama (v1.0.0)', value: 'Implemented · Apache-2.0 · llama-cli --rpc · 2048/2048 MB', tone: 'accent' },
      { label: 'ai-whisper / media-ffmpeg', value: 'Implemented · 80-band log-mel / H.264 MediaCodec', tone: 'muted' },
    ],
  },
  {
    key: '4',
    id: 'tasks',
    name: 'Tasks',
    purpose:
      'Execution queue showing workload classification, host/worker timing breakdown, speedup ratio, and SHA-256 verification.',
    shortcuts: ['Enter Inspect', 'x Cancel Running'],
    lines: [
      { label: 'TASK #418', value: 'chunk_transform.v1 (500k records, 60/40 hybrid) · 1.48x speedup', tone: 'emerald' },
      { label: 'TASK #419', value: 'image_batch.v1 (box_blur_3x3, 100 frames) · SHA-256 verified', tone: 'emerald' },
      { label: 'TASK #420', value: 'distributed_rendering.v1 (256x256 rgba8, 4 tiles) · complete', tone: 'accent' },
      { label: 'QUEUE INTEGRITY', value: 'RESULT_MANIFEST digests verified on 100% of packets', tone: 'muted' },
    ],
  },
  {
    key: '5',
    id: 'scheduler',
    name: 'Scheduler',
    purpose:
      'Explainable analytical cost model, 1.15x offload safety gate, host load simulation, scale tuning, and operator approval.',
    shortcuts: ['h Sim Load', '+/- Scale', 'a Approve', 'Enter Dispatch'],
    lines: [
      { label: 'SPEEDUP GATE', value: 'Min required margin: 1.15x · Tiny payloads stay local', tone: 'accent' },
      { label: 'HOST LOAD SIM', value: 'Baseline idle -> Simulated 75% load shifts ratio to 0.35/0.65', tone: 'amber' },
      { label: 'THERMAL / POWER', value: 'Cutoff: 15% unplugged (TUI) · Thermal state: Nominal (<42°C)', tone: 'emerald' },
      { label: 'OPERATOR GATE', value: 'Approved (--approve) -> Ready for StreamMux dispatch', tone: 'emerald' },
    ],
  },
  {
    key: '6',
    id: 'insights',
    name: 'Insights',
    purpose:
      'Reproducible link RTT & throughput sweeps, SIMD calibration benchmarks, GGUF layer metrics, and JSON report export.',
    shortcuts: ['b Run Sweep', 's Export JSON'],
    lines: [
      { label: 'LINK RTT / BW', value: 'Sample preview · baseline 0.82 ms (64 B) / 34.2 MB/s (10 MB)', tone: 'accent' },
      { label: 'LLAMA-3.2-3B SPLIT', value: '14+14 layers · 40.8 tok/s prompt · 10.08 tok/s gen', tone: 'emerald' },
      { label: 'MISTRAL-7B SPLIT', value: '16+16+out layers · 13.01 tok/s prompt · 5.35 tok/s gen', tone: 'emerald' },
      { label: 'GRAPH REUSE', value: '47 / 47 tokens reused · 100% deterministic token match', tone: 'muted' },
    ],
  },
  {
    key: '7',
    id: 'doctor',
    name: 'Doctor',
    purpose:
      '12-point preflight health audit covering host RAM/storage, udev rules, transport auth, runtime binaries, and worker thermals.',
    shortcuts: ['r Re-run Audit', 'u Install udev'],
    lines: [
      { label: '[PASS] UDEV AOA', value: '/etc/udev/rules.d/99-pocketbridge-aoa.rules active', tone: 'emerald' },
      { label: '[PASS] RUNTIMES', value: 'llama-cli (-DGGML_RPC=ON) & ffmpeg checksums OK', tone: 'emerald' },
      { label: '[PASS] KEYSTORE AUTH', value: 'paired_devices.json (0600) & protocol_version = 2 OK', tone: 'emerald' },
      { label: '[PASS] WORKER HEALTH', value: '2,780 MiB non-LMK headroom · 37.5°C thermal margin OK', tone: 'accent' },
    ],
  },
  {
    key: '8',
    id: 'settings',
    name: 'Settings',
    purpose:
      '6 theme presets, border styles, connectivity, inference, scheduler policy, and logging preferences persisted to config.json.',
    shortcuts: ['Space Toggle', 'Left/Right Cycle Theme', 's Save'],
    lines: [
      { label: 'CONFIG PATH', value: '~/.pocketbridge/config.json', tone: 'muted' },
      { label: 'OLLAMA PORT', value: '127.0.0.1:11434 (auto-fallback 11435..=11444 enabled)', tone: 'accent' },
      { label: 'RENDER SOCKET', value: '~/.pocketbridge/render.sock (mode 0600)', tone: 'accent' },
      { label: 'BATTERY CUTOFF', value: '15% unplugged (TUI policy) / 20% core default', tone: 'amber' },
    ],
  },
  {
    key: '9',
    id: 'logs',
    name: 'Logs',
    purpose:
      'Live diagnostic event stream with incremental text search and severity filtering across host and worker events.',
    shortcuts: ['/ Search', 'f Filter Severity', 'c Clear'],
    lines: [
      { label: 'INFO  auth', value: 'HMAC-SHA256 mutual challenge-response passed (protocol_version = 2)', tone: 'emerald' },
      { label: 'INFO  ollama', value: 'POST /api/chat -> streaming incremental tokens from llama-cli --rpc', tone: 'accent' },
      { label: 'INFO  plugin', value: 'Synced image-batch v1.0.0 payload.bin (SHA-256 ea1ac848...)', tone: 'muted' },
      { label: 'WARN  thermal', value: 'Monitor active: phone 37.5°C (below 42°C throttle envelope)', tone: 'amber' },
    ],
  },
];

export const TUI_THEMES = [
  {
    id: 'default-linux',
    name: 'Default Linux Systems',
    description: 'Cyan / White / Dark Gray — Restrained sysadmin aesthetic',
    background: '#0D1016',
    panel: '#141923',
    foreground: '#F1F5F9',
    accent: '#22D3EE',
    secondary: '#CBD5E1',
    muted: '#64748B',
    success: '#4ADE80',
    warning: '#FACC15',
  },
  {
    id: 'tokyo-night',
    name: 'Tokyo Night',
    description: 'Deep Slate / Soft Pastels / Neon Cyan & Magenta — Modern dark IDE',
    background: '#1A1B26',
    panel: '#222436',
    foreground: '#C0CAF5',
    accent: '#7AA2F7',
    secondary: '#9AA5CE',
    muted: '#565F89',
    success: '#9ECE6A',
    warning: '#E0AF68',
  },
  {
    id: 'cyberpunk',
    name: 'Cyberpunk 2077',
    description: 'Neon Yellow / Hot Pink / Electric Cyan — High-tech console',
    background: '#0D0221',
    panel: '#190838',
    foreground: '#00F0FF',
    accent: '#FEED00',
    secondary: '#FF0080',
    muted: '#9D5BB2',
    success: '#00FF9F',
    warning: '#FEED00',
  },
  {
    id: 'matrix-green',
    name: 'Matrix Green',
    description: 'Phosphor Green / Black — Pure 1999 terminal console',
    background: '#0D110D',
    panel: '#111A11',
    foreground: '#00EB3C',
    accent: '#00FF41',
    secondary: '#38B857',
    muted: '#1F7A33',
    success: '#00FF41',
    warning: '#A4DB00',
  },
  {
    id: 'nordic-frost',
    name: 'Nordic Frost',
    description: 'Glacier Blue / Snow White / Slate Gray — Calm Arctic minimalism',
    background: '#2E3440',
    panel: '#3B4252',
    foreground: '#ECEFF4',
    accent: '#88C0D0',
    secondary: '#D8DEE9',
    muted: '#8894AA',
    success: '#A3BE8C',
    warning: '#EBCB8B',
  },
  {
    id: 'high-contrast',
    name: 'High Contrast Dark',
    description: 'Pure Black / Stark White / High-vis Yellow — Maximum accessibility',
    background: '#000000',
    panel: '#0F0F0F',
    foreground: '#FFFFFF',
    accent: '#FFFF00',
    secondary: '#E5E5E5',
    muted: '#A3A3A3',
    success: '#00FF00',
    warning: '#FFFF00',
  },
];

export const CLI_COMMANDS = [
  {
    id: 'cli-tui',
    name: 'tui',
    category: 'Setup & Link',
    summary: 'Launch the 9-view ratatui interactive control center (default command).',
    command: 'pocketbridge',
    flags: 'Keys 1..9, c Connect, p Pair, Ctrl+P Palette',
  },
  {
    id: 'cli-setup',
    name: 'setup',
    category: 'Setup & Link',
    summary: 'Initialize ~/.pocketbridge/config.json, extract plugins, verify udev, and provision binaries.',
    command: 'pocketbridge setup --install-udev',
    flags: '--install-udev, --skip-downloads',
  },
  {
    id: 'cli-connect',
    name: 'connect',
    category: 'Setup & Link',
    summary: 'Discover USB AOA 2.0 or mDNS LAN worker and complete HMAC-SHA256 pairing.',
    command: 'pocketbridge connect --pair-code 123456',
    flags: '--pair-code, --pair-uri, --lan, --adb',
  },
  {
    id: 'cli-profile',
    name: 'profile',
    category: 'Setup & Link',
    summary: 'Inspect host CPU/RAM and authenticated Android worker hardware telemetry.',
    command: 'pocketbridge profile',
    flags: 'Reads live /proc + WorkerService profile',
  },
  {
    id: 'cli-doctor',
    name: 'doctor',
    category: 'Plugins & Health',
    summary: 'Run 12-point preflight audit across udev, binaries, keystore auth, and thermals.',
    command: 'pocketbridge doctor --json',
    flags: '--json',
  },
  {
    id: 'cli-plan',
    name: 'plan',
    category: 'Compute & Fleet',
    summary: 'Evaluate analytical cost model & predicted speedup before dispatching work.',
    command: 'pocketbridge plan',
    flags: '1.15x speedup gate',
  },
  {
    id: 'cli-run',
    name: 'run',
    category: 'Compute & Fleet',
    summary: 'Execute built-in SIMD calibration or installed plugins across local, remote, or hybrid split.',
    command: 'pocketbridge run -a image_batch --records 100 --operation box_blur_3x3 --hybrid --approve',
    flags: '-a, --hybrid, --local-only, --remote-only, --host-ratio, --approve',
  },
  {
    id: 'cli-exec',
    name: 'exec',
    category: 'Compute & Fleet',
    summary: 'Partition stdin/file workloads by line, byte, or item across host and phone processes.',
    command: "pocketbridge exec -s line -i dataset.csv --approve -- tr '[:lower:]' '[:upper:]'",
    flags: '-s line|byte|item, -i, --approve',
  },
  {
    id: 'cli-fleet',
    name: 'fleet',
    category: 'Compute & Fleet',
    summary: 'Run multi-phone work-stealing chunks with 25 ms watchdog poll tick, 5,000 ms default lease (<= 100 ms reassignment).',
    command: 'pocketbridge fleet -a chunk_transform --records 1000000 --chunks 16',
    flags: '--chunks, --include-host, --cancel-after-ms',
  },
  {
    id: 'cli-bench',
    name: 'bench',
    category: 'Plugins & Health',
    summary: 'Measure link RTT and payload throughput across AOA, LAN, ADB, or compare mode.',
    command: 'pocketbridge bench --runs 25 --transport compare',
    flags: '--runs, --transport compare|aoa|lan|adb|auto',
  },
  {
    id: 'cli-plugin',
    name: 'plugin',
    category: 'Plugins & Health',
    summary: 'List, inspect, verify SHA-256, sync over AOA/LAN, or remove bundled plugins.',
    command: 'pocketbridge plugin install image-batch',
    flags: 'list | info | install <id|all> | remove <id>',
  },
  {
    id: 'cli-model',
    name: 'model',
    category: 'LLM & Render',
    summary: 'Inspect GGUF layers, compute dual-device RAM plans, preflight thermals, and run split inference.',
    command:
      'pocketbridge model run ~/.pocketbridge/models/Llama-3.2-3B-Instruct-Q4_K_M.gguf --layers auto --ctx-size 2048 --prompt "Explain distributed layer offloading."',
    flags: 'inspect | plan | preflight | run',
  },
  {
    id: 'cli-render',
    name: 'render',
    category: 'LLM & Render',
    summary: 'Submit spatial tile or frame-range rendering jobs over ~/.pocketbridge/render.sock.',
    command:
      'pocketbridge render submit --backend custom --scene scene.json --output rendered.raw --width 256 --height 256 --tile-width 128 --tile-height 128 --pixel-format rgba8',
    flags: 'submit (--backend, --tile-width, --tile-height, --pixel-format)',
  },
];

export const CORE_ENGINES = [
  {
    id: 'chunk-transform',
    adapterId: 'chunk_transform.v1',
    version: '1.0.0',
    status: 'Built-in',
    category: 'Core Built-in',
    badge: 'Built-in · v1.0.0',
    title: 'chunk_transform.v1',
    subtitle: 'Rust SIMD bit-diffusion & Android C++ NEON calibration kernel.',
    summary:
      'Ships built into PocketBridge host and worker binaries to calibrate per-device compute throughput and validate SHA-256 deterministic execution across hybrid splits.',
    endUserNote:
      'Used automatically by Insights [6] and Doctor [7] to measure your phone and laptop speed ratio before scheduling real workloads.',
    developerNote:
      'Host executes Rust SIMD bit-diffusion while Android executes C++20 NEON kernels inside libpocketbridge_native.so (-O3 -flto -fvisibility=hidden).',
    hostBackend: 'Rust SIMD transform',
    workerBackend: 'Native C++ NEON (libpocketbridge_native.so)',
    specs: [
      { label: 'Adapter ID', value: 'chunk_transform.v1' },
      { label: 'Version / Status', value: '1.0.0 · Built-in' },
      { label: 'Host Backend', value: 'Rust SIMD bit-diffusion' },
      { label: 'Worker Backend', value: 'libpocketbridge_native.so (ARM64 NEON)' },
    ],
    command: 'pocketbridge run -a chunk_transform --records 500000 --hybrid --host-ratio 0.60 --approve',
  },
  {
    id: 'distributed-rendering',
    adapterId: 'distributed_rendering.v1',
    version: '1.0.0',
    status: 'Built-in',
    category: 'Core Built-in',
    badge: 'Built-in · v1.0.0',
    title: 'distributed_rendering.v1',
    subtitle: 'RenderDispatcherManager tile/frame stitcher over ~/.pocketbridge/render.sock.',
    summary:
      'Built-in distributed rendering coordinator that slices spatial tiles or animation frame ranges across connected devices and stitches SHA-256-verified TilePacket buffers.',
    endUserNote:
      'Flip Rendering Dispatcher ON in TUI Dashboard [1] with [Space] or submit rendering tasks directly via pocketbridge render submit.',
    developerNote:
      'Binds Unix domain socket ~/.pocketbridge/render.sock (0600), supporting blender, ffmpeg, and custom tile/frame backends with partition_frame_range.',
    hostBackend: 'RenderDispatcherManager (~/.pocketbridge/render.sock)',
    workerBackend: 'WorkerService tile/frame renderer',
    specs: [
      { label: 'Adapter ID', value: 'distributed_rendering.v1' },
      { label: 'Version / Status', value: '1.0.0 · Built-in' },
      { label: 'Socket', value: '~/.pocketbridge/render.sock (0600)' },
      { label: 'Backends', value: 'blender · ffmpeg · custom' },
    ],
    command:
      'pocketbridge render submit --backend custom --scene scene.json --output rendered.raw --width 256 --height 256 --tile-width 128 --tile-height 128 --pixel-format rgba8',
  },
];

export const PLUGINS = [
  {
    id: 'image-batch',
    adapterId: 'image_batch.v1',
    version: '1.0.0',
    license: 'Apache-2.0',
    author: 'PocketBridge Core Team',
    kind: 'Native',
    status: 'HardwareTested',
    minHostRamMb: 256,
    minWorkerRamMb: 128,
    minWorkerStorageMb: 15,
    hostEntrypoint: 'image_batch',
    workerEntrypoint: 'libimage_batch.so',
    sizeBytes: 469,
    sha256: 'ea1ac84874c89648175eafd4cabceeb08de962206605f15b6932d6b18dd0d7e0',
    category: 'Hardware Tested',
    badge: 'Hardware Tested · Apache-2.0',
    title: 'image-batch',
    subtitle: 'High-throughput parallel image resizing, inversion, and box_blur_3x3.',
    summary:
      'Splits image batch transforms across Linux host and Android worker JNI native kernels with per-batch SHA-256 verification.',
    endUserNote:
      'Install and run directly from TUI Bridge [3] or pocketbridge run -a image_batch to process large photo folders faster.',
    developerNote:
      'Adapter image_batch.v1 (ImageBatchAdapter -> ImageBatchEngine / libimage_batch.so). Synced over authenticated transport via payload.bin.',
    specs: [
      { label: 'Adapter ID', value: 'image_batch.v1' },
      { label: 'Version / License', value: '1.0.0 · Apache-2.0' },
      { label: 'Min RAM (Host / Worker)', value: '256 MB / 128 MB (15 MB storage)' },
      { label: 'Entrypoints', value: 'image_batch -> libimage_batch.so' },
    ],
    command: 'pocketbridge run -a image_batch --records 100 --operation box_blur_3x3 --hybrid --approve',
  },
  {
    id: 'data-analytics',
    adapterId: 'data_analytics.v1',
    version: '1.0.0',
    license: 'Apache-2.0',
    author: 'PocketBridge Core Team',
    kind: 'Native',
    status: 'HardwareTested',
    minHostRamMb: 128,
    minWorkerRamMb: 64,
    minWorkerStorageMb: 10,
    hostEntrypoint: 'data_analytics',
    workerEntrypoint: 'libdata_analytics.so',
    sizeBytes: 190,
    sha256: 'f06524e3243e545102f32e4eb540ec566d2b09017d29188eb187e6805b085e6d',
    category: 'Hardware Tested',
    badge: 'Hardware Tested · Apache-2.0',
    title: 'data-analytics',
    subtitle: 'Structured CSV/TSV table reduction, sum, min/max, and numerical filtering.',
    summary:
      'Partitions tabular numeric workloads across host and phone workers with ultra-low 128/64 MB RAM footprint.',
    endUserNote:
      'Great for quick CSV/TSV aggregations and numeric filtering across laptop and phone cores.',
    developerNote:
      'Adapter data_analytics.v1 (DataAnalyticsAdapter -> DataAnalyticsEngine / libdata_analytics.so). Verified hardware-tested in repo audit.',
    specs: [
      { label: 'Adapter ID', value: 'data_analytics.v1' },
      { label: 'Version / License', value: '1.0.0 · Apache-2.0' },
      { label: 'Min RAM (Host / Worker)', value: '128 MB / 64 MB (10 MB storage)' },
      { label: 'Entrypoints', value: 'data_analytics -> libdata_analytics.so' },
    ],
    command: 'pocketbridge run -a data_analytics --records 100000 --hybrid --approve',
  },
  {
    id: 'llm-llama',
    adapterId: 'llm_pipeline.v1',
    version: '1.0.0',
    license: 'Apache-2.0',
    author: 'PocketBridge AI Hub',
    kind: 'AiModel',
    status: 'Implemented',
    minHostRamMb: 2048,
    minWorkerRamMb: 2048,
    minWorkerStorageMb: 256,
    hostEntrypoint: 'llama-cli',
    workerEntrypoint: 'libggml_rpc_server.so',
    sizeBytes: 408,
    sha256: '2c2d121225037095958a5a574a0322722238a6c664926c7bee15d76575110713',
    category: 'Implemented',
    badge: 'Implemented · Apache-2.0',
    title: 'llm-llama',
    subtitle: 'Distributed transformer tensor inference via llama.cpp GGML RPC layer offloading.',
    summary:
      'Runs llama-cli --rpc on Linux paired with bundled ARM64 libggml_rpc_server.so inside the Android APK over authenticated in-band RPC tunnels.',
    endUserNote:
      'Powers LLM Auto-Split in Dashboard [1] and pocketbridge model run for running 3B and 7B GGUF models across both devices.',
    developerNote:
      'Adapter llm_pipeline.v1 (LlmLlamaAdapter -> LlmLlamaEngine + libggml_rpc_server.so in nativeLibraryDir). Requires 2048 MB host & worker RAM.',
    specs: [
      { label: 'Adapter ID', value: 'llm_pipeline.v1' },
      { label: 'Version / License', value: '1.0.0 · Apache-2.0' },
      { label: 'Min RAM (Host / Worker)', value: '2048 MB / 2048 MB (256 MB storage)' },
      { label: 'Entrypoints', value: 'llama-cli -> libggml_rpc_server.so' },
    ],
    command: 'pocketbridge plugin install llm-llama',
  },
  {
    id: 'ai-whisper',
    adapterId: 'ai_whisper.v1',
    version: '1.0.0',
    license: 'MIT',
    author: 'PocketBridge AI Hub',
    kind: 'AiModel',
    status: 'Implemented',
    minHostRamMb: 512,
    minWorkerRamMb: 512,
    minWorkerStorageMb: 64,
    hostEntrypoint: 'whisper_runner',
    workerEntrypoint: 'AiWhisperEngine',
    sizeBytes: 42328,
    sha256: '473e3891fb475d69edd53cebcc9fccce7f9ecad4e8fdca9a27f8b0b36e311c19',
    category: 'Implemented',
    badge: 'Implemented · MIT',
    title: 'ai-whisper',
    subtitle: '16 kHz Hann-windowed 80-band log-mel feature extraction & Whisper transcription.',
    summary:
      'Offloads 16 kHz PCM framing and DFT 80-band log-mel spectrogram extraction to the Android worker paired with Whisper inference.',
    endUserNote:
      'Offload voice and audio transcription preprocessing to your phone so your laptop stays responsive during meetings or edits.',
    developerNote:
      'Adapter ai_whisper.v1 (AiWhisperAdapter -> AiWhisperEngine, 16kHz Hann-windowed DFT log-mel). Payload size 42,328 bytes.',
    specs: [
      { label: 'Adapter ID', value: 'ai_whisper.v1' },
      { label: 'Version / License', value: '1.0.0 · MIT' },
      { label: 'Min RAM (Host / Worker)', value: '512 MB / 512 MB (64 MB storage)' },
      { label: 'Entrypoints', value: 'whisper_runner -> AiWhisperEngine' },
    ],
    command: 'pocketbridge run -a ai_whisper --records 16000 --remote-only --approve',
  },
  {
    id: 'browser-cdp',
    adapterId: 'browser_cdp.v1',
    version: '1.0.0',
    license: 'Apache-2.0',
    author: 'PocketBridge Core Team',
    kind: 'WebHeadless',
    status: 'Implemented',
    minHostRamMb: 256,
    minWorkerRamMb: 256,
    minWorkerStorageMb: 32,
    hostEntrypoint: 'cdp_bridge',
    workerEntrypoint: 'BrowserCdpEngine',
    sizeBytes: 439,
    sha256: 'ea1549136938cc3e8ed5d876de53275c12aad6bb77fd60be303a0906c1b6982f',
    category: 'Implemented',
    badge: 'Implemented · Apache-2.0',
    title: 'browser-cdp',
    subtitle: 'Background tab DOM render offload via RFC 6455 CDP WebSocket & Android WebView.',
    summary:
      'Bridges Chrome DevTools Protocol WebSocket sessions onto Android WebView to offload background DOM rendering and scraping tasks.',
    endUserNote:
      'Keep heavy background page rendering off your laptop CPU by routing headless web jobs to the Android worker.',
    developerNote:
      'Adapter browser_cdp.v1 (BrowserCdpAdapter RFC 6455 WebSocket CDP -> BrowserCdpEngine Android WebView).',
    specs: [
      { label: 'Adapter ID', value: 'browser_cdp.v1' },
      { label: 'Version / License', value: '1.0.0 · Apache-2.0' },
      { label: 'Min RAM (Host / Worker)', value: '256 MB / 256 MB (32 MB storage)' },
      { label: 'Entrypoints', value: 'cdp_bridge -> BrowserCdpEngine' },
    ],
    command: 'pocketbridge plugin info browser-cdp',
  },
  {
    id: 'media-ffmpeg',
    adapterId: 'media_ffmpeg.v1',
    version: '1.0.0',
    license: 'GPL-3.0',
    author: 'PocketBridge Community',
    kind: 'Native',
    status: 'Implemented',
    minHostRamMb: 512,
    minWorkerRamMb: 512,
    minWorkerStorageMb: 64,
    hostEntrypoint: 'ffmpeg',
    workerEntrypoint: 'MediaFfmpegEngine',
    sizeBytes: 410,
    sha256: '562299c27526b83efa2f7de5c6fc4af6f1e807aebd3e15b5f868e7909312cb99',
    category: 'Implemented',
    badge: 'Implemented · GPL-3.0',
    title: 'media-ffmpeg',
    subtitle: 'Parallel H.264/HEVC video transcoding via host ffmpeg & Android MediaCodec.',
    summary:
      'Pairs checksum-provisioned host ffmpeg with hardware-accelerated Android MediaCodec H.264/HEVC encoding.',
    endUserNote:
      'Tap into your smartphone hardware video encoder blocks for H.264 and HEVC transcoding.',
    developerNote:
      'Adapter media_ffmpeg.v1 (MediaFfmpegAdapter -> MediaFfmpegEngine using Android MediaCodec). GPL-3.0 licensed plugin.',
    specs: [
      { label: 'Adapter ID', value: 'media_ffmpeg.v1' },
      { label: 'Version / License', value: '1.0.0 · GPL-3.0' },
      { label: 'Min RAM (Host / Worker)', value: '512 MB / 512 MB (64 MB storage)' },
      { label: 'Entrypoints', value: 'ffmpeg -> MediaFfmpegEngine' },
    ],
    command: 'pocketbridge run -a media_ffmpeg --records 30 --operation h264 --remote-only --approve',
  },
  {
    id: 'phone-cluster',
    adapterId: 'phone_cluster.v1',
    version: '1.0.0',
    license: 'Apache-2.0',
    author: 'PocketBridge Core Team',
    kind: 'Native',
    status: 'Implemented',
    minHostRamMb: 256,
    minWorkerRamMb: 64,
    minWorkerStorageMb: 5,
    hostEntrypoint: 'cluster_orchestrator',
    workerEntrypoint: 'PhoneClusterEngine',
    sizeBytes: 383,
    sha256: 'ebf60fa0a52b55042175806caa43d09d9b4975c9e06bf0675a87bf33128cf5e3',
    category: 'Implemented',
    badge: 'Implemented · Apache-2.0',
    title: 'phone-cluster',
    subtitle: 'Multi-phone work-stealing FleetWorkQueue, 25 ms watchdog poll tick & failover.',
    summary:
      'Coordinates leased work chunks across multiple Android workers and optional host assistance, automatically recovering stalled tasks.',
    endUserNote:
      'Plug in or pair multiple Android phones to scale chunked compute jobs with automatic disconnect recovery.',
    developerNote:
      'Adapter phone_cluster.v1 (PhoneClusterAdapter FleetWorkQueue -> PhoneClusterEngine leased chunk aggregator).',
    specs: [
      { label: 'Adapter ID', value: 'phone_cluster.v1' },
      { label: 'Version / License', value: '1.0.0 · Apache-2.0' },
      { label: 'Min RAM (Host / Worker)', value: '256 MB / 64 MB (5 MB storage)' },
      { label: 'Entrypoints', value: 'cluster_orchestrator -> PhoneClusterEngine' },
    ],
    command: 'pocketbridge fleet -a chunk_transform --records 1000000 --chunks 16',
  },
];

export const BENCHMARK_MODELS = [
  {
    id: 'llama-1b',
    name: 'Llama-3.2-1B-Instruct-Q4_K_M',
    shortName: 'Llama 3.2 1B',
    filename: 'Llama-3.2-1B-Instruct-Q4_K_M.gguf',
    sizeGb: 0.81,
    totalLayers: 16,
    hostLayersLabel: 'Embeddings + Layers 0–7',
    phoneLayersLabel: 'Layers 8–15 + Output',
    hostLayerCount: 8,
    phoneLayerCount: 8,
    hostRamMib: 429,
    phoneRamMib: 496,
    phoneHeadroomMib: 2780,
    promptEvalTokSec: 85.5,
    generationTokSec: 17.4,
    graphReuse: '100% baseline regression pass',
    thermalNote: 'Nominal (< 34°C)',
    correctnessNote: 'Host ~450 MB (429 MiB), Phone ~520 MB (496 MiB) · Exit code 0 baseline regression verified',
    auditSource: 'docs/ACCEPTANCE_CRITERIA.md & AUDIT_REPORT_7B.md §5',
  },
  {
    id: 'llama-3b',
    name: 'Llama-3.2-3B-Instruct-Q4_K_M',
    shortName: 'Llama 3.2 3B',
    filename: 'Llama-3.2-3B-Instruct-Q4_K_M.gguf',
    sizeGb: 2.02,
    totalLayers: 28,
    hostLayersLabel: 'Embeddings + Layers 0–13',
    phoneLayersLabel: 'Layers 14–27 + Output Projection',
    hostLayerCount: 14,
    phoneLayerCount: 14,
    hostRamMib: 643,
    hostRepackMib: 717,
    phoneRamMib: 1231,
    phoneHeadroomMib: 2780,
    promptEvalTokSec: 40.8,
    generationTokSec: 10.08,
    graphReuse: '47 / 47 tokens reused (100%)',
    thermalNote: '31.8°C–33.7°C (zero throttling)',
    correctnessNote: '100% deterministic token match vs host-only baseline (temp=0, seed=42)',
    auditSource: 'AUDIT_REPORT_3B.md',
  },
  {
    id: 'mistral-7b',
    name: 'Mistral-7B-Instruct-v0.3-Q4_K_M',
    shortName: 'Mistral 7B v0.3',
    filename: 'Mistral-7B-Instruct-v0.3-Q4_K_M.gguf',
    sizeGb: 4.37,
    totalLayers: 32,
    hostLayersLabel: 'Embeddings + Layers 0–15',
    phoneLayersLabel: 'Layers 16–31 + Output Layer (17 RPC)',
    hostLayerCount: 16,
    phoneLayerCount: 16,
    hostRamMib: 720,
    hostRepackMib: 1602,
    phoneRamMib: 2331,
    phoneHeadroomMib: 2780,
    promptEvalTokSec: 13.01,
    generationTokSec: 5.35,
    graphReuse: '47 / 47 tokens reused (100%)',
    thermalNote: '37.5°C–38.8°C (below 42°C limit)',
    correctnessNote: '2,331 MiB within 2,780 MiB non-LMK safe phone headroom',
    auditSource: 'AUDIT_REPORT_7B.md',
  },
];

export const BENCHMARK_TESTBED = {
  host: 'Arch Linux (Kernel 6.18, x86_64) · Intel Core i5-13420H (12 vCPUs) · 16 GB RAM',
  worker: 'Samsung Galaxy S25 Ultra (SM-S938B) · Snapdragon 8 Elite · Android 15 · 12 GB RAM',
  note: 'Measured on physical hardware in repository AUDIT_REPORT_3B.md & AUDIT_REPORT_7B.md — zero synthetic benchmarks.',
};

export const INSTALL_METHODS = [
  {
    id: 'tarball',
    label: 'Linux Tarball',
    platform: 'All Linux x86_64',
    artifact: 'pocketbridge-v1.0.0-linux-x86_64.tar.gz',
    size: '6.56 MB',
    sha256: '063aca706678728df2b60995108a2176905ba02496ce38b8c4ec50896785a1c3',
    summary:
      'Portable installer for any Linux distro. Supports --user (~/.local), --online-setup, and --no-sudo.',
    commands: [
      'tar -xzf pocketbridge-v1.0.0-linux-x86_64.tar.gz',
      './install.sh',
      'pocketbridge setup',
    ],
    notes:
      'Companion runtime archive llama-rpc-linux-x86_64.tar.gz (10.94 MB, SHA-256 fdb68775502b67bdcff37d1db7e7a00b90837ef564536a5ccff8f4a237cd8098) is auto-provisioned by pocketbridge setup.',
  },
  {
    id: 'deb',
    label: 'Debian / Ubuntu',
    platform: 'Debian / Ubuntu amd64',
    artifact: 'pocketbridge_1.0.0_amd64.deb',
    size: '6.56 MB',
    sha256: '012ae22a2c316a5a5c1c730e4287e613554635adb4fea182598ff685cf711508',
    summary: 'System-wide .deb package installing binary, udev rules, desktop file, and bundled plugins.',
    commands: ['sudo dpkg -i pocketbridge_1.0.0_amd64.deb', 'pocketbridge setup'],
    notes: 'Verify release checksums before installation with sha256sum -c SHA256SUMS.',
  },
  {
    id: 'arch',
    label: 'Arch Linux',
    platform: 'Arch x86_64 / aarch64',
    artifact: 'packaging/linux/PKGBUILD',
    summary: 'Native PKGBUILD building the Rust release binary and installing udev rules + 7 plugins.',
    commands: ['cd packaging/linux', 'makepkg -si', 'pocketbridge setup'],
    notes: 'Optional dependencies: ffmpeg for host media-ffmpeg transcoding and android-udev.',
  },
  {
    id: 'apk',
    label: 'Android APK',
    platform: 'Android 8.0+ (API 26+)',
    artifact: 'pocketbridge-worker-v1.0.0-release.apk',
    size: '7.96 MB',
    sha256: '3db1a9dfbadc23ffe74af41d73b4c410958d194f66757cd070985dd357a71347',
    summary:
      'Signed release APK with bundled arm64-v8a libpocketbridge_native.so and libggml_rpc_server.so.',
    commands: [
      'sha256sum -c SHA256SUMS',
      'Install pocketbridge-worker-v1.0.0-release.apk on Android 8.0+',
      'Open PocketBridge Worker -> copy 6-digit code -> pocketbridge connect --pair-code 123456',
    ],
    notes:
      'Runs foreground WorkerService (connectedDevice, exported=false) with Pause/Resume and Allow LAN controls.',
  },
  {
    id: 'source',
    label: 'Build from Source',
    platform: 'Rust + NDK Developers',
    artifact: 'host/ + worker-android/ + scripts/package_linux.sh',
    summary: 'Compile the Rust workspace, signed Android APK, and verified dist/ release packages.',
    commands: [
      'cargo test --manifest-path host/Cargo.toml --workspace',
      './scripts/generate_release_keystore.sh',
      'cd worker-android && ./gradlew testDebugUnitTest lintRelease assembleRelease --no-daemon',
      './scripts/package_linux.sh && (cd dist && sha256sum -c SHA256SUMS)',
    ],
    notes: 'Android build requires JDK 17, Android SDK 35, Build-Tools 35.0.0, NDK 28.2.13676358, and CMake 3.22.1.',
  },
];

export const BOUNDARIES = [
  {
    id: 'bound-no-ram-pool',
    title: 'No Transparent Kernel RAM Pooling',
    summary: 'Explicit layer & chunk partitioning—not swap or page faults over USB.',
    detail:
      'PocketBridge does not page arbitrary laptop virtual memory over USB. Compute workloads and GGUF transformer layers are partitioned explicitly via framed 4 MB envelopes and ggml-rpc.',
  },
  {
    id: 'bound-amdahl',
    title: "Amdahl's Law & Offload Thresholds",
    summary: 'Tiny workloads stay local unless speedup clears the 1.15x safety margin.',
    detail:
      'The Explainable Scheduler weighs link transfer and serialization latency against remote compute speed, refusing offload when local execution is faster.',
  },
  {
    id: 'bound-thermals',
    title: 'Passive Mobile Thermal Envelopes',
    summary: 'Phones run without fans—telemetry gates protect device longevity.',
    detail:
      'ThermalMonitor and PowerStateReceiver throttle or reject moderate/severe/critical thermal states and low unplugged battery (< 15% TUI policy / < 20% core default), paired with Pause/Resume controls.',
  },
];

export const MARQUEE_SPECS = [
  'USB AOA 2.0 Zero-ADB',
  'mDNS _pocketbridge._tcp :9876',
  'Mutual HMAC-SHA256 (v2)',
  '4 MB Framed Envelopes',
  'AndroidKeyStore AES/GCM',
  'In-Band GGML RPC Tunnel',
  'Ollama Gateway :11434',
  '~/.pocketbridge/render.sock',
  '7 SHA-256 Verified Plugins',
];

export const FOOTER_COLUMNS = [
  {
    heading: 'Explore',
    links: [
      { label: 'Capabilities', href: '#capabilities' },
      { label: 'User & Dev Journeys', href: '#audience' },
      { label: 'Protocol Architecture', href: '#architecture' },
      { label: '9-View TUI & CLI', href: '#tui-cli' },
    ],
  },
  {
    heading: 'Ecosystem',
    links: [
      { label: 'Core Engines & 7 Plugins', href: '#plugins' },
      { label: '1B / 3B / 7B Benchmarks', href: '#benchmarks' },
      { label: 'Install & SHA256SUMS', href: '#install' },
      { label: 'Technical Boundaries', href: '#specs' },
    ],
  },
  {
    heading: 'System Requirements',
    links: [
      { label: 'Linux Host (x86_64 / arm64)', href: '#install' },
      { label: 'Android 8.0+ (API 26+ Worker)', href: '#install' },
      { label: 'MIT License · Vijaygovind Biju', href: '#specs' },
      { label: 'v1.0.0 Release Artifacts', href: '#install' },
    ],
  },
];

const INSPECTABLE_COLLECTIONS = [CAPABILITIES, SAFETY_CARDS, CORE_ENGINES, PLUGINS];

export function findInspectableById(id) {
  if (!id) return null;
  for (const list of INSPECTABLE_COLLECTIONS) {
    const found = list.find((item) => item.id === id);
    if (found) return found;
  }
  return null;
}
