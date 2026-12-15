# shellcheck shell=bash disable=SC2034
# Shared by the scripts that build a binary and stage it in
# apps/desktop/src-tauri/binaries/ for Tauri's externalBin. Source it; don't
# run it.

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINARIES_DIR="$PROJECT_ROOT/apps/desktop/src-tauri/binaries"
TARGET_DIR="${CARGO_TARGET_DIR:-$PROJECT_ROOT/target}"

detect_host_triple() {
    local os arch
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Darwin)
            case "$arch" in
                arm64) echo "aarch64-apple-darwin" ;;
                x86_64) echo "x86_64-apple-darwin" ;;
                *) echo "unknown-apple-darwin" ;;
            esac
            ;;
        Linux)
            echo "x86_64-unknown-linux-gnu"
            ;;
        MINGW*|MSYS*|CYGWIN*)
            echo "x86_64-pc-windows-msvc"
            ;;
        *)
            echo "unknown-unknown-unknown"
            ;;
    esac
}

# Copy to a temp name and rename into place, so the destination is always a
# new inode. A plain `cp` over an existing Mach-O rewrites the same inode, and
# macOS keeps the old code signature cached for it (especially while the old
# binary is still running, e.g. in an open `tauri dev`), so the new binary is
# SIGKILLed at exec. The EXIT trap removes a half-written temp file if the
# script fails or is interrupted mid-copy.
staging_tmp=""
trap 'if [ -n "$staging_tmp" ]; then rm -f "$staging_tmp"; fi' EXIT
install_file() {
    local src="$1" dest="$2" mode="$3"
    staging_tmp="$dest.tmp.$$"
    cp "$src" "$staging_tmp"
    chmod "$mode" "$staging_tmp"
    mv -f "$staging_tmp" "$dest"
    staging_tmp=""
}
