#!/usr/bin/env bash
set -euo pipefail

# Build the yapstack-mcp agent server (ADR 0009) for one or more target
# triples and stage it in apps/desktop/src-tauri/binaries/ as
# yapstack-mcp-<triple>, the name Tauri's externalBin expects. The bundle puts
# it beside the transcription sidecar: Contents/MacOS/ on macOS, the install
# directory on Windows.
#
# Usage:
#   ./scripts/build-mcp-server.sh                  # release build for the host
#   ./scripts/build-mcp-server.sh --dev            # debug build
#   ./scripts/build-mcp-server.sh x86_64-pc-windows-msvc

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=scripts/staging.sh
source "$SCRIPT_DIR/staging.sh"

RELEASE=true
POSITIONAL=()
for arg in "$@"; do
    case "$arg" in
        --dev) RELEASE=false ;;
        *) POSITIONAL+=("$arg") ;;
    esac
done
if [ ${#POSITIONAL[@]} -eq 0 ]; then
    TARGETS=("$(detect_host_triple)")
else
    TARGETS=("${POSITIONAL[@]}")
fi

if $RELEASE; then
    CARGO_FLAGS="--release"
    PROFILE_DIR="release"
else
    CARGO_FLAGS=""
    PROFILE_DIR="debug"
fi

# Launch the staged copy the way an AI app does: send `initialize` on stdin
# and expect the server to answer as "yapstack". The app dir can't exist, so
# the server reads access as off and touches no library.
smoke_launch_mcp() {
    local bin="$1" reply
    set +e
    reply="$(printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"build-smoke","version":"0"}}}' |
        "$bin" --client build-smoke --app-dir /nonexistent 2>/dev/null)"
    set -e
    if [[ "$reply" != *'"serverInfo":{"name":"yapstack"'* ]]; then
        echo "ERROR: $bin did not answer initialize as yapstack. Got: ${reply:-<nothing>}"
        exit 1
    fi
    echo "Smoke launch ok: $bin"
}

mkdir -p "$BINARIES_DIR"
host="$(detect_host_triple)"

for target in "${TARGETS[@]}"; do
    echo "=== Building yapstack-mcp for $target ($PROFILE_DIR) ==="
    if [[ "$target" == *"apple"* ]]; then
        # The app's macOS floor (bundle.macOS.minimumSystemVersion). The
        # release workflow asserts every binary in Contents/MacOS targets it.
        export MACOSX_DEPLOYMENT_TARGET=14.0
    fi

    # shellcheck disable=SC2086
    cargo build $CARGO_FLAGS --target "$target" -p yapstack-mcp

    exe=""
    [[ "$target" == *"windows"* ]] && exe=".exe"
    src="$TARGET_DIR/$target/$PROFILE_DIR/yapstack-mcp$exe"
    dest="$BINARIES_DIR/yapstack-mcp-$target$exe"
    if [ ! -f "$src" ]; then
        echo "ERROR: binary not found at $src"
        exit 1
    fi
    install_file "$src" "$dest" 755
    echo "Copied to $dest"

    if [ "$target" = "$host" ]; then
        smoke_launch_mcp "$dest"
    fi
done
