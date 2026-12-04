#!/usr/bin/env bash
set -euo pipefail

# Build every binary the app bundles beside itself (tauri.conf.json
# bundle.externalBin) for one or more target triples: the transcription
# sidecar and the yapstack-mcp agent server.

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"

"$SCRIPT_DIR/build-transcription-sidecar.sh" "$@"
"$SCRIPT_DIR/build-mcp-server.sh" "$@"
