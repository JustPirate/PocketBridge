#!/usr/bin/env bash
set -euo pipefail

# PocketBridge End-User Linux Installer (Zero Rust/Cargo/Android SDK required)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

PREFIX=""
USE_USER=0
NO_SUDO=0
SKIP_UDEV=0
SKIP_DOWNLOADS=1
RUN_SETUP=1
BIN_OVERRIDE=""

show_help() {
    cat << 'EOF'
PocketBridge Linux Installer

Usage:
  ./install.sh [OPTIONS]

Options:
  --prefix PATH      Install binary/desktop/data under PATH (default: /usr/local or ~/.local)
  --user             Install into ~/.local without requiring root
  --no-sudo          Never invoke sudo (falls back gracefully if system paths are not writable)
  --skip-udev        Skip installing /etc/udev/rules.d/99-pocketbridge-aoa.rules
  --online-setup     Run `pocketbridge setup` (allows downloading llama-cli/ffmpeg if missing)
  --skip-downloads   Run `pocketbridge setup --skip-downloads` (default)
  --no-setup         Skip running `pocketbridge setup` after installation
  --bin PATH         Override path to prebuilt `pocketbridge` binary
  -h, --help         Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --prefix)
            if [[ $# -lt 2 ]]; then echo "ERROR: --prefix requires a path" >&2; exit 1; fi
            PREFIX="$2"
            shift 2
            ;;
        --user)
            USE_USER=1
            shift
            ;;
        --no-sudo)
            NO_SUDO=1
            shift
            ;;
        --skip-udev)
            SKIP_UDEV=1
            shift
            ;;
        --online-setup)
            SKIP_DOWNLOADS=0
            shift
            ;;
        --skip-downloads)
            SKIP_DOWNLOADS=1
            shift
            ;;
        --no-setup)
            RUN_SETUP=0
            shift
            ;;
        --bin)
            if [[ $# -lt 2 ]]; then echo "ERROR: --bin requires a path" >&2; exit 1; fi
            BIN_OVERRIDE="$2"
            shift 2
            ;;
        -h|--help)
            show_help
            exit 0
            ;;
        *)
            echo "ERROR: Unknown option '$1'" >&2
            show_help >&2
            exit 1
            ;;
    esac
done

# Locate installer payload sources (supports both release tarball and repo checkout)
resolve_source_binary() {
    if [[ -n "$BIN_OVERRIDE" ]]; then
        echo "$BIN_OVERRIDE"
        return 0
    fi
    local candidates=(
        "$SCRIPT_DIR/bin/pocketbridge"
        "$SCRIPT_DIR/pocketbridge"
        "$SCRIPT_DIR/../host/target/release/pocketbridge"
    )
    for c in "${candidates[@]}"; do
        if [[ -f "$c" ]]; then
            echo "$c"
            return 0
        fi
    done
    return 1
}

resolve_source_plugins() {
    local candidates=(
        "$SCRIPT_DIR/share/pocketbridge/plugins"
        "$SCRIPT_DIR/plugins"
        "$SCRIPT_DIR/../plugins"
    )
    for c in "${candidates[@]}"; do
        if [[ -d "$c" ]]; then
            echo "$c"
            return 0
        fi
    done
    return 1
}

resolve_source_udev() {
    local candidates=(
        "$SCRIPT_DIR/udev/99-pocketbridge-aoa.rules"
        "$SCRIPT_DIR/99-pocketbridge-aoa.rules"
        "$SCRIPT_DIR/../packaging/linux/99-pocketbridge-aoa.rules"
    )
    for c in "${candidates[@]}"; do
        if [[ -f "$c" ]]; then
            echo "$c"
            return 0
        fi
    done
    return 1
}

resolve_source_desktop() {
    local candidates=(
        "$SCRIPT_DIR/share/applications/pocketbridge.desktop"
        "$SCRIPT_DIR/pocketbridge.desktop"
        "$SCRIPT_DIR/../packaging/linux/pocketbridge.desktop"
    )
    for c in "${candidates[@]}"; do
        if [[ -f "$c" ]]; then
            echo "$c"
            return 0
        fi
    done
    return 1
}

SRC_BIN="$(resolve_source_binary || true)"
if [[ -z "$SRC_BIN" || ! -f "$SRC_BIN" ]]; then
    echo "ERROR: Could not locate prebuilt 'pocketbridge' binary." >&2
    echo "Expected ./bin/pocketbridge (release bundle) or ../host/target/release/pocketbridge." >&2
    exit 1
fi

SRC_PLUGINS="$(resolve_source_plugins || true)"
SRC_UDEV="$(resolve_source_udev || true)"
SRC_DESKTOP="$(resolve_source_desktop || true)"

# Determine installation prefix
if [[ -z "$PREFIX" ]]; then
    if [[ "$USE_USER" -eq 1 ]]; then
        PREFIX="$HOME/.local"
    elif [[ "$(id -u)" -eq 0 ]]; then
        PREFIX="/usr/local"
    elif [[ "$NO_SUDO" -eq 0 ]] && command -v sudo >/dev/null 2>&1 && [[ -t 0 ]]; then
        PREFIX="/usr/local"
    else
        PREFIX="$HOME/.local"
    fi
fi

BIN_DIR="$PREFIX/bin"
SHARE_PLUGINS_PREFIX="$PREFIX/share/pocketbridge/plugins"
DESKTOP_DIR="$PREFIX/share/applications"
USER_PB_DIR="${HOME}/.pocketbridge"
USER_SHARE_PLUGINS="${USER_PB_DIR}/share/plugins"
USER_PLUGINS="${USER_PB_DIR}/plugins"

run_priv() {
    if [[ "$(id -u)" -eq 0 ]]; then
        "$@"
    elif [[ "$NO_SUDO" -eq 0 ]] && command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    else
        return 1
    fi
}

echo "PocketBridge End-User Installer"
echo "=========================================================="
echo "Prefix:          $PREFIX"
echo "Binary Source:   $SRC_BIN"

# 1. Install pocketbridge binary
echo "[1/5] Installing pocketbridge binary to $BIN_DIR/pocketbridge..."
if mkdir -p "$BIN_DIR" 2>/dev/null && [[ -w "$BIN_DIR" ]]; then
    install -m 755 "$SRC_BIN" "$BIN_DIR/pocketbridge"
else
    run_priv mkdir -p "$BIN_DIR"
    run_priv install -m 755 "$SRC_BIN" "$BIN_DIR/pocketbridge"
fi

# 2. Install bundled plugins to ~/.pocketbridge/share/plugins and ~/.pocketbridge/plugins (plus prefix share)
echo "[2/5] Installing bundled plugins..."
if [[ -n "$SRC_PLUGINS" && -d "$SRC_PLUGINS" ]]; then
    mkdir -p "$USER_SHARE_PLUGINS" "$USER_PLUGINS"
    cp -a "$SRC_PLUGINS/." "$USER_SHARE_PLUGINS/"
    cp -a "$SRC_PLUGINS/." "$USER_PLUGINS/"
    if mkdir -p "$SHARE_PLUGINS_PREFIX" 2>/dev/null && [[ -w "$SHARE_PLUGINS_PREFIX" ]]; then
        cp -a "$SRC_PLUGINS/." "$SHARE_PLUGINS_PREFIX/"
    elif [[ "$PREFIX" == "/usr/local" || "$PREFIX" == "/usr" ]]; then
        if run_priv mkdir -p "$SHARE_PLUGINS_PREFIX" 2>/dev/null; then
            run_priv cp -a "$SRC_PLUGINS/." "$SHARE_PLUGINS_PREFIX/" || true
        fi
    fi
    echo "      Installed plugins to $USER_SHARE_PLUGINS and $USER_PLUGINS"
else
    echo "      WARNING: Bundled plugins directory not found; skipping plugin copy."
fi

# 3. Install .desktop entry
echo "[3/5] Installing desktop entry..."
if [[ -n "$SRC_DESKTOP" && -f "$SRC_DESKTOP" ]]; then
    if mkdir -p "$DESKTOP_DIR" 2>/dev/null && [[ -w "$DESKTOP_DIR" ]]; then
        install -m 644 "$SRC_DESKTOP" "$DESKTOP_DIR/pocketbridge.desktop"
    else
        if run_priv mkdir -p "$DESKTOP_DIR" 2>/dev/null; then
            run_priv install -m 644 "$SRC_DESKTOP" "$DESKTOP_DIR/pocketbridge.desktop"
        else
            mkdir -p "$HOME/.local/share/applications"
            install -m 644 "$SRC_DESKTOP" "$HOME/.local/share/applications/pocketbridge.desktop"
        fi
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$DESKTOP_DIR" >/dev/null 2>&1 || true
    fi
else
    echo "      WARNING: pocketbridge.desktop not found; skipping desktop entry."
fi

# 4. Install USB AOA 2.0 udev rules for non-root USB access
echo "[4/5] Configuring USB AOA 2.0 udev rules..."
UDEV_TARGET="/etc/udev/rules.d/99-pocketbridge-aoa.rules"
if [[ "$SKIP_UDEV" -eq 1 ]]; then
    echo "      Skipped (--skip-udev)."
elif [[ -n "$SRC_UDEV" && -f "$SRC_UDEV" ]]; then
    if [[ -w "/etc/udev/rules.d" ]] || [[ "$(id -u)" -eq 0 ]]; then
        install -m 644 "$SRC_UDEV" "$UDEV_TARGET"
        if command -v udevadm >/dev/null 2>&1; then
            udevadm control --reload-rules >/dev/null 2>&1 || true
            udevadm trigger >/dev/null 2>&1 || true
        fi
        echo "      Installed $UDEV_TARGET"
    elif [[ "$NO_SUDO" -eq 0 ]] && command -v sudo >/dev/null 2>&1; then
        if sudo install -m 644 "$SRC_UDEV" "$UDEV_TARGET"; then
            sudo udevadm control --reload-rules >/dev/null 2>&1 || true
            sudo udevadm trigger >/dev/null 2>&1 || true
            echo "      Installed $UDEV_TARGET via sudo"
        else
            echo "      WARNING: Could not install $UDEV_TARGET (sudo failed). Run manually:"
            echo "        sudo install -m 644 \"$SRC_UDEV\" \"$UDEV_TARGET\" && sudo udevadm control --reload-rules && sudo udevadm trigger"
        fi
    else
        mkdir -p "${PREFIX}/lib/udev/rules.d"
        install -m 644 "$SRC_UDEV" "${PREFIX}/lib/udev/rules.d/99-pocketbridge-aoa.rules"
        echo "      Non-root install without sudo: staged rule at ${PREFIX}/lib/udev/rules.d/99-pocketbridge-aoa.rules"
        echo "      To enable rootless USB AOA 2.0 access system-wide, run:"
        echo "        sudo install -m 644 \"${PREFIX}/lib/udev/rules.d/99-pocketbridge-aoa.rules\" \"$UDEV_TARGET\" && sudo udevadm control --reload-rules && sudo udevadm trigger"
    fi
else
    echo "      WARNING: 99-pocketbridge-aoa.rules not found; skipping udev installation."
fi

# 5. Run first-run setup
echo "[5/5] Initializing PocketBridge configuration & plugins..."
INSTALLED_BIN="$BIN_DIR/pocketbridge"
if [[ "$RUN_SETUP" -eq 1 ]]; then
    if [[ "$SKIP_DOWNLOADS" -eq 1 ]]; then
        POCKETBRIDGE_PLUGINS_DIR="$USER_SHARE_PLUGINS" "$INSTALLED_BIN" setup --skip-downloads
    else
        POCKETBRIDGE_PLUGINS_DIR="$USER_SHARE_PLUGINS" "$INSTALLED_BIN" setup
    fi
else
    echo "      Skipped (--no-setup)."
fi

echo ""
echo "=========================================================="
echo "PocketBridge installation complete!"
echo "Binary: $INSTALLED_BIN"
if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
    echo "Note:   Add $BIN_DIR to your PATH:"
    echo "        export PATH=\"$BIN_DIR:\$PATH\""
fi
echo ""
echo "Next steps (Zero ADB / Zero Developer Setup):"
echo "  1. Install and open PocketBridge Worker on your Android phone."
echo "  2. Connect via USB-C (AOA 2.0) or toggle 'Allow Local Network' in the app."
echo "  3. Run: $INSTALLED_BIN connect --pair-code <6-DIGIT-CODE>"
echo "  4. Launch the interactive TUI: $INSTALLED_BIN"
echo "  5. Optional: download LLM/FFmpeg runtimes anytime with: $INSTALLED_BIN setup"
echo "=========================================================="
