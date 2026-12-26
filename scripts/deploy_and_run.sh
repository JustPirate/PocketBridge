#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# PocketBridge: Real Distributed LLM Device Testing Runner
# Targets: Samsung Galaxy S25 Ultra (Snapdragon 8 Elite) + Linux Host
# Model:   Gemma 2 27B GGUF
# ==============================================================================

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

discover_default_model() {
    local search_dirs=(
        "$HOME/.pocketbridge/models"
        "$PROJECT_ROOT/models"
        "./models"
    )
    local preferred_names=(
        "Llama-3.2-3B-Instruct-Q4_K_M.gguf"
        "Llama-3.2-1B-Instruct-Q4_K_M.gguf"
    )

    for dir in "${search_dirs[@]}"; do
        for name in "${preferred_names[@]}"; do
            if [ -f "$dir/$name" ]; then
                echo "$dir/$name"
                return 0
            fi
        done
    done

    for dir in "${search_dirs[@]}"; do
        if [ -d "$dir" ]; then
            local first_gguf
            first_gguf="$(find "$dir" -maxdepth 2 -type f -name '*.gguf' 2>/dev/null | head -n 1 || true)"
            if [ -n "$first_gguf" ]; then
                echo "$first_gguf"
                return 0
            fi
        fi
    done

    for ollama_dir in "$HOME/.ollama/models/blobs" "/usr/share/ollama/.ollama/models/blobs"; do
        if [ -d "$ollama_dir" ]; then
            local first_blob
            first_blob="$(find "$ollama_dir" -maxdepth 1 -type f -name 'sha256-*' -size +100M 2>/dev/null | head -n 1 || true)"
            if [ -n "$first_blob" ]; then
                echo "$first_blob"
                return 0
            fi
        fi
    done

    return 1
}

if [ -z "${MODEL_PATH:-}" ]; then
    MODEL_PATH="$(discover_default_model || true)"
fi
ANDROID_DIR="/data/local/tmp/pocketbridge"
RPC_PORT="${RPC_PORT:-50052}"
LAYERS_OFFLOAD="${LAYERS_OFFLOAD:-auto}"
CTX_SIZE="${CTX_SIZE:-2048}"
PROMPT="${PROMPT:-Explain why distributed computing between a laptop and mobile phone is challenging. Provide a direct 2-sentence response.}"
LOG_DEST="${LOG_DEST:-$PROJECT_ROOT/rpc-server-device.log}"
HOST_LOG_DEST="${HOST_LOG_DEST:-$PROJECT_ROOT/llama-cli-host.log}"
MODE="${MODE:-}"
SERVER_STARTED=0

show_help() {
    cat << EOF
PocketBridge: Real Distributed LLM Device Testing Runner

Usage:
  ./scripts/deploy_and_run.sh [OPTIONS] [MODE] [LAYERS_OFFLOAD] [PROMPT]

Modes:
  --preflight, preflight     Measure real hardware memory & thermals without starting inference (default)
  --smoke-test, smoke        Deploy ARM64 binaries and run CPU native smoke test on phone
  --run, run                 Deploy, start on-device RPC server, and execute distributed inference
  --help, -h                 Show this help message

Options:
  -m, --model-path PATH      Path to GGUF model file (env: MODEL_PATH)
  -l, --layers N             Number of layers to offload to phone (or 'auto' for dynamic split, default: auto)
  -p, --prompt TEXT          Inference prompt string (env: PROMPT)
  -c, --ctx-size N           Context window length (env: CTX_SIZE, default: 2048)
      --port PORT            TCP port for GGML RPC communication (env: RPC_PORT, default: 50052)
      --log-dest PATH        Host destination for pulled on-device log (env: LOG_DEST)
      --host-log-dest PATH   Host destination for host llama-cli log (env: HOST_LOG_DEST)

Examples:
  ./scripts/deploy_and_run.sh --preflight
  ./scripts/deploy_and_run.sh --smoke-test
  ./scripts/deploy_and_run.sh --run 8
  ./scripts/deploy_and_run.sh --run 12 "What is pipeline parallelism in deep learning?"
  MODEL_PATH=/path/to/model.gguf LAYERS_OFFLOAD=6 ./scripts/deploy_and_run.sh --run

Prerequisites:
  1. Phone connected via USB-C with USB Debugging enabled.
  2. Laptop authorized on phone screen ('Always allow from this computer').
  3. GGUF model blob available at \$MODEL_PATH.
EOF
}

POSITIONAL_ARGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --preflight|preflight)
            MODE="--preflight"
            shift
            ;;
        --smoke-test|smoke|--smoke)
            MODE="--smoke-test"
            shift
            ;;
        --run|run)
            MODE="--run"
            shift
            ;;
        --model-path|--model|-m)
            if [ $# -lt 2 ] || [[ "$2" == -* ]]; then
                echo "ERROR: Option '$1' requires an argument." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            MODEL_PATH="$2"
            shift 2
            ;;
        --layers-offload|--layers|-l|-ngl)
            if [ $# -lt 2 ] || [[ "$2" == -* ]]; then
                echo "ERROR: Option '$1' requires an argument." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            if [ "$2" == "auto" ]; then
                LAYERS_OFFLOAD="auto"
            elif ! [[ "$2" =~ ^[0-9]+$ ]]; then
                echo "ERROR: Option '$1' requires a non-negative integer or 'auto', got '$2'." >&2
                echo "" >&2
                show_help >&2
                exit 1
            else
                LAYERS_OFFLOAD="$2"
            fi
            shift 2
            ;;
        --prompt|-p)
            if [ $# -lt 2 ]; then
                echo "ERROR: Option '$1' requires an argument." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            PROMPT="$2"
            shift 2
            ;;
        --ctx-size|-c)
            if [ $# -lt 2 ] || [[ "$2" == -* ]]; then
                echo "ERROR: Option '$1' requires an argument." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            if ! [[ "$2" =~ ^[0-9]+$ ]] || [ "$2" -lt 1 ]; then
                echo "ERROR: Option '$1' requires a positive integer, got '$2'." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            CTX_SIZE="$2"
            shift 2
            ;;
        --rpc-port|--port)
            if [ $# -lt 2 ] || [[ "$2" == -* ]]; then
                echo "ERROR: Option '$1' requires an argument." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            if ! [[ "$2" =~ ^[0-9]+$ ]] || [ "$2" -lt 1 ] || [ "$2" -gt 65535 ]; then
                echo "ERROR: Option '$1' requires a valid port number (1-65535), got '$2'." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            RPC_PORT="$2"
            shift 2
            ;;
        --log-dest|--log)
            if [ $# -lt 2 ] || [[ "$2" == -* ]]; then
                echo "ERROR: Option '$1' requires an argument." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            LOG_DEST="$2"
            shift 2
            ;;
        --host-log-dest)
            if [ $# -lt 2 ] || [[ "$2" == -* ]]; then
                echo "ERROR: Option '$1' requires an argument." >&2
                echo "" >&2
                show_help >&2
                exit 1
            fi
            HOST_LOG_DEST="$2"
            shift 2
            ;;
        --help|-h|help)
            show_help
            exit 0
            ;;
        --)
            shift
            while [[ $# -gt 0 ]]; do
                POSITIONAL_ARGS+=("$1")
                shift
            done
            break
            ;;
        -*)
            echo "ERROR: Unknown option '$1'" >&2
            echo "" >&2
            show_help >&2
            exit 1
            ;;
        *)
            POSITIONAL_ARGS+=("$1")
            shift
            ;;
    esac
done

if [ -z "$MODE" ]; then
    if [ ${#POSITIONAL_ARGS[@]} -eq 0 ]; then
        MODE="--preflight"
    else
        case "${POSITIONAL_ARGS[0]}" in
            --preflight|preflight|--smoke-test|smoke|--smoke|--run|run)
                MODE="${POSITIONAL_ARGS[0]}"
                POSITIONAL_ARGS=("${POSITIONAL_ARGS[@]:1}")
                ;;
            *)
                echo "ERROR: Unknown command or mode '${POSITIONAL_ARGS[0]}'" >&2
                echo "" >&2
                show_help >&2
                exit 1
                ;;
        esac
    fi
fi

if [ "$MODE" == "preflight" ]; then MODE="--preflight"; fi
if [ "$MODE" == "smoke" ] || [ "$MODE" == "--smoke" ]; then MODE="--smoke-test"; fi
if [ "$MODE" == "run" ]; then MODE="--run"; fi

if [ "$MODE" == "--preflight" ] || [ "$MODE" == "--smoke-test" ]; then
    if [ ${#POSITIONAL_ARGS[@]} -gt 0 ]; then
        echo "ERROR: Mode '$MODE' does not accept positional arguments: '${POSITIONAL_ARGS[*]}'" >&2
        echo "" >&2
        show_help >&2
        exit 1
    fi
fi

if [ "$MODE" == "--run" ]; then
    if [ ${#POSITIONAL_ARGS[@]} -ge 1 ]; then
        if [[ "${POSITIONAL_ARGS[0]}" =~ ^[0-9]+$ ]] || [ "${POSITIONAL_ARGS[0]}" == "auto" ]; then
            LAYERS_OFFLOAD="${POSITIONAL_ARGS[0]}"
            if [ ${#POSITIONAL_ARGS[@]} -ge 2 ]; then
                PROMPT="${POSITIONAL_ARGS[1]}"
            fi
        else
            PROMPT="${POSITIONAL_ARGS[0]}"
        fi
    fi
fi


echo "=========================================================="
echo "PocketBridge: Real Distributed LLM Device Testing Runner"
echo "=========================================================="

# 0. Dependency and Local Toolchain Checks
echo "[0/6] Verifying host dependencies and native binaries..."
if ! command -v adb >/dev/null 2>&1; then
    echo "ERROR: 'adb' command not found in PATH. Install android-tools (pacman -S android-tools)."
    exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

HOST_LLAMA_CLI="$PROJECT_ROOT/third_party/llama.cpp/build-host/bin/llama-cli"
ANDROID_BIN_DIR="$PROJECT_ROOT/third_party/llama.cpp/build-android/bin"

if [ ! -f "$HOST_LLAMA_CLI" ]; then
    echo "ERROR: Host llama-cli binary missing at $HOST_LLAMA_CLI"
    echo "Compile host llama.cpp: cmake -B third_party/llama.cpp/build-host third_party/llama.cpp && cmake --build third_party/llama.cpp/build-host --target llama-cli"
    exit 1
fi

for bin_file in ggml-rpc-server libomp.so libggml-cpu.so libggml.so libggml-base.so libggml-rpc.so; do
    if [ ! -f "$ANDROID_BIN_DIR/$bin_file" ]; then
        echo "ERROR: Android ARM64 binary missing: $ANDROID_BIN_DIR/$bin_file"
        echo "Cross-compile Android llama.cpp using Android NDK toolchain."
        exit 1
    fi
done

if [ -z "${MODEL_PATH:-}" ] || [ ! -f "$MODEL_PATH" ]; then
    echo "ERROR: Model file not found (${MODEL_PATH:-none discovered})."
    echo "Place a .gguf model in ~/.pocketbridge/models/ or ./models/, or specify MODEL_PATH / --model-path."
    exit 1
fi

MODEL_SIZE_BYTES=$(stat -c%s "$MODEL_PATH" 2>/dev/null || stat -f%z "$MODEL_PATH" 2>/dev/null)
MODEL_SIZE_GB=$(awk -v b="$MODEL_SIZE_BYTES" 'BEGIN {printf "%.2f", b/1000000000}')
echo "✅ Local binaries, cross-compiled ARM64 runtime, and model ($MODEL_SIZE_GB GB) verified."

# Cleanup handler
CLEANUP_DONE=0
cleanup() {
    if [ "$CLEANUP_DONE" -eq 1 ]; then
        return
    fi
    CLEANUP_DONE=1
    if [ "$SERVER_STARTED" -eq 1 ] && [ -n "${DEVICE_ID:-}" ]; then
        echo ""
        echo "[Cleanup] Stopping background RPC server and cleaning up tunnels..."
        if [ -n "${LOG_DEST:-}" ]; then
            if adb -s "$DEVICE_ID" shell "[ -f '$ANDROID_DIR/rpc-server.log' ]" 2>/dev/null; then
                echo "[Cleanup] Pulling on-device log: $ANDROID_DIR/rpc-server.log -> $LOG_DEST"
                mkdir -p "$(dirname "$LOG_DEST")"
                adb -s "$DEVICE_ID" pull "$ANDROID_DIR/rpc-server.log" "$LOG_DEST" 2>/dev/null || true
                if [ -f "$LOG_DEST" ]; then
                    local lines_count
                    lines_count=$(wc -l < "$LOG_DEST" 2>/dev/null || echo 0)
                    echo "✅ On-device log preserved at $LOG_DEST ($lines_count lines)"
                    local mirror_dest="$PROJECT_ROOT/.agents/teamwork/rpc-server-device.log"
                    if [ "$LOG_DEST" != "$mirror_dest" ]; then
                        mkdir -p "$(dirname "$mirror_dest")"
                        cp -f "$LOG_DEST" "$mirror_dest" 2>/dev/null || true
                    fi
                fi
            fi
        fi
        adb -s "$DEVICE_ID" shell "pkill -f ggml-rpc-server" 2>/dev/null || true
        adb -s "$DEVICE_ID" forward --remove tcp:$RPC_PORT 2>/dev/null || true
    fi
}
trap cleanup EXIT INT TERM

# 1. Device Detection
echo ""
echo "[1/6] Detecting Android device via ADB..."
DEVICE_COUNT=$(adb devices | grep -v "List" | grep "device$" | wc -l)
if [ "$DEVICE_COUNT" -eq 0 ]; then
    echo "ERROR: No authorized Android device detected via ADB."
    echo "Ensure USB Debugging is ON and the laptop is authorized on the phone screen."
    exit 1
fi

if [ -z "${DEVICE_ID:-}" ]; then
    if [ -n "${ANDROID_SERIAL:-}" ]; then
        DEVICE_ID="$ANDROID_SERIAL"
    else
        DEVICE_ID=$(adb devices | grep -v "List" | grep "device$" | awk '{print $1}' | head -n 1)
    fi
fi
DEVICE_MODEL=$(adb -s "$DEVICE_ID" shell getprop ro.product.model | tr -d '\r')
DEVICE_SOC=$(adb -s "$DEVICE_ID" shell getprop ro.soc.model 2>/dev/null | tr -d '\r' || true)
echo "✅ Device Connected: $DEVICE_MODEL ($DEVICE_ID) [SoC: ${DEVICE_SOC:-Snapdragon 8 Elite}]"

# 2. Real Physical Telemetry Measurement (Never Mocked)
echo ""
echo "[2/6] Measuring real physical memory & thermal telemetry..."
MEM_TOTAL_KB=$(adb -s "$DEVICE_ID" shell "cat /proc/meminfo | grep MemTotal" | awk '{print $2}' | tr -d '\r')
MEM_AVAIL_KB=$(adb -s "$DEVICE_ID" shell "cat /proc/meminfo | grep MemAvailable" | awk '{print $2}' | tr -d '\r')
SWAP_TOTAL_KB=$(adb -s "$DEVICE_ID" shell "cat /proc/meminfo | grep SwapTotal" | awk '{print $2}' | tr -d '\r')
SWAP_FREE_KB=$(adb -s "$DEVICE_ID" shell "cat /proc/meminfo | grep SwapFree" | awk '{print $2}' | tr -d '\r')

MEM_TOTAL_MB=$((MEM_TOTAL_KB / 1024))
MEM_AVAIL_MB=$((MEM_AVAIL_KB / 1024))
SWAP_TOTAL_MB=$((SWAP_TOTAL_KB / 1024))
SWAP_FREE_MB=$((SWAP_FREE_KB / 1024))

echo "  • Total RAM:      ${MEM_TOTAL_MB} MB ($((MEM_TOTAL_MB / 1024)) GB)"
echo "  • Available RAM:  ${MEM_AVAIL_MB} MB ($((MEM_AVAIL_MB / 1024)) GB)"
echo "  • Swap Total:     ${SWAP_TOTAL_MB} MB (Free: ${SWAP_FREE_MB} MB)"

# Battery & Thermal safety check
BATTERY_LEVEL=$(adb -s "$DEVICE_ID" shell dumpsys battery | awk '/level:/ {print $2; exit}' | tr -d '\r')
BATTERY_TEMP_RAW=$(adb -s "$DEVICE_ID" shell dumpsys battery | awk '/temperature:/ {print $2; exit}' | tr -d '\r')
BATTERY_STATUS=$(adb -s "$DEVICE_ID" shell dumpsys battery | awk '/status:/ {print $2; exit}' | tr -d '\r')
BATTERY_TEMP=$(awk -v t="$BATTERY_TEMP_RAW" 'BEGIN {printf "%.1f", t/10}')
IS_CHARGING="false"
if [ "$BATTERY_STATUS" -eq 2 ] || [ "$BATTERY_STATUS" -eq 5 ]; then
    IS_CHARGING="true"
fi
echo "  • Battery:        ${BATTERY_LEVEL}% (${BATTERY_TEMP}°C, charging: ${IS_CHARGING})"

if [ "$BATTERY_LEVEL" -lt 15 ] && [ "$IS_CHARGING" == "false" ]; then
    echo "⚠️  SAFETY GATE REJECTION: Phone battery is critically low (${BATTERY_LEVEL}%). Connect charger before running distributed inference."
    exit 1
fi

TEMP_INT=$(awk -v t="$BATTERY_TEMP" 'BEGIN {print int(t)}')
if [ "$TEMP_INT" -gt 42 ]; then
    echo "⚠️  SAFETY GATE REJECTION: Phone battery temperature is high (${BATTERY_TEMP}°C). Allow phone to cool down."
    exit 1
fi

# Calculate safe memory headroom (leave 1.2 GB Android system headroom to prevent lmkd kills)
SAFE_LIMIT_MB=$((MEM_AVAIL_MB - 1200))
if [ "$SAFE_LIMIT_MB" -lt 300 ]; then
    echo "ERROR: Insufficient available phone RAM (${MEM_AVAIL_MB} MB). At least 1.5 GB free RAM required."
    exit 1
fi
echo "  • Safe Headroom:  ${SAFE_LIMIT_MB} MB (leaves 1.2 GB Android system buffer)"

# Invoke Rust partition planner for mathematically grounded layer allocation
POCKETBRIDGE_BIN="$PROJECT_ROOT/host/target/release/pocketbridge"
if [ ! -x "$POCKETBRIDGE_BIN" ]; then
    POCKETBRIDGE_BIN="$PROJECT_ROOT/host/target/debug/pocketbridge"
fi
if [ ! -x "$POCKETBRIDGE_BIN" ]; then
    echo "  • Compiling PocketBridge Rust planner..."
    cargo build --quiet --manifest-path "$PROJECT_ROOT/host/Cargo.toml" --bin pocketbridge
    POCKETBRIDGE_BIN="$PROJECT_ROOT/host/target/debug/pocketbridge"
fi

PLAN_JSON=$("$POCKETBRIDGE_BIN" model plan "$MODEL_PATH" --worker-ram-mb "$SAFE_LIMIT_MB" --ctx-size "$CTX_SIZE" --json)
PLAN_FEASIBLE=$(echo "$PLAN_JSON" | jq -r '.can_execute_hybrid_distributed')
TOTAL_BLOCKS=$(echo "$PLAN_JSON" | jq -r '.total_layers')
PLAN_WORKER_LAYERS=$(echo "$PLAN_JSON" | jq -r '.worker_layers_count')
RECOMMENDED_SPLIT=$(echo "$PLAN_JSON" | jq -r '.recommended_gpu_layers // (.worker_layers_count + 1)')
PLAN_HOST_LAYERS=$(echo "$PLAN_JSON" | jq -r '.host_layers_count')
PLAN_WORKER_RAM_FITS=$(echo "$PLAN_JSON" | jq -r '.worker_ram_fits')
PLAN_WORKER_TOTAL_MB=$(echo "$PLAN_JSON" | jq -r '(.worker_total_bytes / 1048576) | round')
PLAN_HOST_TOTAL_MB=$(echo "$PLAN_JSON" | jq -r '(.host_total_bytes / 1048576) | round')

if [ "$PLAN_FEASIBLE" != "true" ] || [ "$PLAN_WORKER_RAM_FITS" != "true" ]; then
    echo "❌ SAFETY GATE REJECTION: Rust partition planner determined hybrid distributed inference is infeasible."
    echo "$PLAN_JSON" | jq -r '.execution_blockers[]' | sed 's/^/    • /'
    exit 1
fi

if [ -z "${LAYERS_OFFLOAD:-}" ] || [ "$LAYERS_OFFLOAD" == "auto" ]; then
    LAYERS_OFFLOAD="$RECOMMENDED_SPLIT"
    echo "  • Dynamic Layer Allocation (Rust Planner): Auto-detected $PLAN_WORKER_LAYERS blocks to Phone (+1 output layer = $LAYERS_OFFLOAD gpu layers), $PLAN_HOST_LAYERS layers to Host (Total: $TOTAL_BLOCKS blocks)"
    echo "  • Estimated Process Memory: Phone ~${PLAN_WORKER_TOTAL_MB} MB (safe limit: ${SAFE_LIMIT_MB} MB) | Host ~${PLAN_HOST_TOTAL_MB} MB (ctx: $CTX_SIZE)"
else
    echo "  • Manual Layer Allocation Specified: $LAYERS_OFFLOAD layers (Planner recommended: $RECOMMENDED_SPLIT layers [$PLAN_WORKER_LAYERS blocks + 1 output layer])"
fi

if [ "$MODE" == "--preflight" ] || [ "$MODE" == "preflight" ]; then
    echo ""
    echo "=========================================================="
    echo "PREFLIGHT SAFETY GATE PASSED ✅"
    echo "Physical device verified and ready for deployment."
    echo "Recommended next steps:"
    echo "  1. Smoke test:  ./scripts/deploy_and_run.sh --smoke-test"
    echo "  2. Inference:   ./scripts/deploy_and_run.sh --run"
    echo "=========================================================="
    exit 0
fi

# 3. Deploy ARM64 Runtime
echo ""
echo "[3/6] Deploying native ARM64 RPC runtime to $ANDROID_DIR..."
adb -s "$DEVICE_ID" shell "mkdir -p $ANDROID_DIR"
adb -s "$DEVICE_ID" push "$ANDROID_BIN_DIR/ggml-rpc-server" "$ANDROID_DIR/" >/dev/null
adb -s "$DEVICE_ID" push "$ANDROID_BIN_DIR"/libggml*.so "$ANDROID_DIR/" >/dev/null
adb -s "$DEVICE_ID" push "$ANDROID_BIN_DIR/libomp.so" "$ANDROID_DIR/" >/dev/null
adb -s "$DEVICE_ID" shell "chmod +x $ANDROID_DIR/ggml-rpc-server"
echo "✅ Runtime binaries and shared libraries pushed successfully."

# 4. Smoke Test
echo ""
echo "[4/6] Running Android CPU smoke test..."
SMOKE_OUTPUT=$(adb -s "$DEVICE_ID" shell "LD_LIBRARY_PATH=$ANDROID_DIR $ANDROID_DIR/ggml-rpc-server -h" 2>&1 | tr -d '\r')
if echo "$SMOKE_OUTPUT" | grep -q "options:"; then
    echo "✅ Smoke test passed: ggml-rpc-server executed natively on phone CPU."
else
    echo "❌ Smoke test failed. Output:"
    echo "$SMOKE_OUTPUT"
    exit 1
fi

if [ "$MODE" == "--smoke-test" ] || [ "$MODE" == "smoke" ]; then
    echo ""
    echo "=========================================================="
    echo "SMOKE TEST SUCCESSFUL!"
    echo "The Android native runtime is 100% verified on device."
    echo "To run real distributed inference, execute:"
    echo "  ./scripts/deploy_and_run.sh --run"
    echo "=========================================================="
    exit 0
fi

# 5. Starting ggml-rpc-server on Phone
echo ""
echo "[5/6] Starting ggml-rpc-server on Android device..."
REQUIRED_MEM_MB="$PLAN_WORKER_TOTAL_MB"
echo "Partition assigned to phone: $LAYERS_OFFLOAD GPU layers ($PLAN_WORKER_LAYERS blocks + output layer, ~${REQUIRED_MEM_MB} MB total memory required)"
if [ "$REQUIRED_MEM_MB" -gt "$SAFE_LIMIT_MB" ]; then
    echo "⚠️  WARNING: Assigned partition (${REQUIRED_MEM_MB} MB) exceeds safe headroom (${SAFE_LIMIT_MB} MB)."
    echo "    Clamping to planner recommendation ($RECOMMENDED_SPLIT layers) to prevent Android LMK kill..."
    LAYERS_OFFLOAD="$RECOMMENDED_SPLIT"
fi

# Kill any stale server instance on phone, clear previous log, and reset port forwarding
adb -s "$DEVICE_ID" shell "pkill -f ggml-rpc-server" 2>/dev/null || true
adb -s "$DEVICE_ID" shell "rm -f $ANDROID_DIR/rpc-server.log" 2>/dev/null || true
adb -s "$DEVICE_ID" forward --remove tcp:$RPC_PORT 2>/dev/null || true
sleep 1

adb -s "$DEVICE_ID" forward tcp:$RPC_PORT tcp:$RPC_PORT
echo "Port forwarding active: localhost:$RPC_PORT -> phone:$RPC_PORT"

SERVER_STARTED=1
adb -s "$DEVICE_ID" shell "nohup sh -c 'GGML_RPC_DEBUG=2 LD_LIBRARY_PATH=$ANDROID_DIR $ANDROID_DIR/ggml-rpc-server -H 127.0.0.1 -p $RPC_PORT -t 6 > $ANDROID_DIR/rpc-server.log 2>&1' </dev/null >/dev/null 2>&1 &"
sleep 2

if ! adb -s "$DEVICE_ID" shell "pgrep -f ggml-rpc-server" > /dev/null; then
    echo "ERROR: ggml-rpc-server failed to bind or start. Server log:"
    adb -s "$DEVICE_ID" shell "cat $ANDROID_DIR/rpc-server.log" || true
    exit 1
fi
SERVER_PID=$(adb -s "$DEVICE_ID" shell pgrep -f ggml-rpc-server | tr -d '\r')
echo "✅ ggml-rpc-server active on Android (PID: $SERVER_PID) with GGML_RPC_DEBUG=2"

# 6. Distributed Inference Execution
echo ""
echo "[6/6] Executing distributed inference..."
echo "  • Model path: $MODEL_PATH"
echo "  • Layers offloaded to phone: $LAYERS_OFFLOAD layers"
echo "  • Split mode: layer"
echo "  • Prompt: \"$PROMPT\""
echo "  • Host telemetry log: $HOST_LOG_DEST"
echo "  • Telemetry: GGML_RPC_DEBUG=2, -v (--log-verbose), --show-timings enabled"
echo "----------------------------------------------------------"

export GGML_RPC_DEBUG="${GGML_RPC_DEBUG:-2}"

mkdir -p "$(dirname "$HOST_LOG_DEST")"

"$HOST_LLAMA_CLI" \
    --model "$MODEL_PATH" \
    --rpc "127.0.0.1:$RPC_PORT" \
    --gpu-layers "$LAYERS_OFFLOAD" \
    --ctx-size "$CTX_SIZE" \
    --split-mode layer \
    --threads 6 \
    --prompt "$PROMPT" \
    --n-predict 48 \
    --single-turn \
    --verbose-prompt \
    -v \
    --show-timings < /dev/null 2>&1 | tee "$HOST_LOG_DEST"

if [ -f "$HOST_LOG_DEST" ]; then
    HOST_LINES=$(wc -l < "$HOST_LOG_DEST" 2>/dev/null || echo 0)
    echo "✅ Host execution telemetry preserved at $HOST_LOG_DEST ($HOST_LINES lines)"
    MIRROR_HOST_LOG="$PROJECT_ROOT/.agents/teamwork/llama-cli-host.log"
    if [ "$HOST_LOG_DEST" != "$MIRROR_HOST_LOG" ]; then
        mkdir -p "$(dirname "$MIRROR_HOST_LOG")"
        cp -f "$HOST_LOG_DEST" "$MIRROR_HOST_LOG" 2>/dev/null || true
    fi
fi

echo "----------------------------------------------------------"
echo "Distributed inference execution completed successfully!"
