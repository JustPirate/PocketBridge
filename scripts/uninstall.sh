#!/usr/bin/env bash
set -euo pipefail

# PocketBridge End-User Linux Uninstaller

PREFIX=""
USE_USER=0
NO_SUDO=0
PURGE=0

show_help() {
    cat << 'EOF'
PocketBridge Linux Uninstaller

Usage:
  ./uninstall.sh [OPTIONS]

Options:
  --prefix PATH    Uninstall from PATH (default: auto-detect /usr/local or ~/.local)
  --user           Uninstall from ~/.local
  --no-sudo        Never invoke sudo
  --purge          Also remove ~/.pocketbridge (config, paired devices, downloaded runtimes, plugins)
  -h, --help       Show this help message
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
        --purge)
            PURGE=1
            shift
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

run_priv() {
    if [[ "$(id -u)" -eq 0 ]]; then
        "$@"
    elif [[ "$NO_SUDO" -eq 0 ]] && command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    else
        return 1
    fi
}

remove_path() {
    local target="$1"
    if [[ ! -e "$target" && ! -L "$target" ]]; then
        return 0
    fi
    if rm -rf "$target" 2>/dev/null; then
        echo "Removed $target"
    elif run_priv rm -rf "$target" 2>/dev/null; then
        echo "Removed $target (sudo)"
    else
        echo "WARNING: Could not remove $target (permission denied)." >&2
    fi
}

PREFIXES=()
if [[ -n "$PREFIX" ]]; then
    PREFIXES=("$PREFIX")
elif [[ "$USE_USER" -eq 1 ]]; then
    PREFIXES=("$HOME/.local")
else
    PREFIXES=("$HOME/.local" "/usr/local")
fi

for p in "${PREFIXES[@]}"; do
    remove_path "$p/bin/pocketbridge"
    remove_path "$p/share/applications/pocketbridge.desktop"
    remove_path "$p/share/pocketbridge"
    remove_path "$p/lib/udev/rules.d/99-pocketbridge-aoa.rules"
done

UDEV_RULE="/etc/udev/rules.d/99-pocketbridge-aoa.rules"
if [[ -f "$UDEV_RULE" ]]; then
    if [[ -w "$UDEV_RULE" ]] || [[ "$(id -u)" -eq 0 ]]; then
        rm -f "$UDEV_RULE"
        echo "Removed $UDEV_RULE"
        command -v udevadm >/dev/null 2>&1 && udevadm control --reload-rules >/dev/null 2>&1 || true
    elif [[ "$NO_SUDO" -eq 0 ]] && command -v sudo >/dev/null 2>&1; then
        if sudo rm -f "$UDEV_RULE"; then
            echo "Removed $UDEV_RULE (sudo)"
            sudo udevadm control --reload-rules >/dev/null 2>&1 || true
        fi
    else
        echo "Note: $UDEV_RULE remains (remove manually with sudo rm -f $UDEV_RULE)."
    fi
fi

if [[ -f "$HOME/.local/share/applications/pocketbridge.desktop" ]]; then
    rm -f "$HOME/.local/share/applications/pocketbridge.desktop"
    echo "Removed $HOME/.local/share/applications/pocketbridge.desktop"
fi

if [[ "$PURGE" -eq 1 ]]; then
    remove_path "$HOME/.pocketbridge"
fi

echo "PocketBridge uninstall complete."
