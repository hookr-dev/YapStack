#!/usr/bin/env bash
set -euo pipefail

# Fails when yapstack-mcp's dependency tree, on any target, contains an HTTP,
# TLS, WebSocket or socket crate. The binary reads the local library over
# stdio and must make no network connection (ADR 0009, plan gate G7).

DENY='^(reqwest|hyper|hyper-util|h2|h3|http|http-body|ureq|isahc|curl|surf|rustls|tokio-rustls|native-tls|tokio-native-tls|openssl|openssl-sys|tungstenite|tokio-tungstenite|socket2|mio)$'

crates="$(cargo tree -p yapstack-mcp --edges normal --target all --prefix none --locked |
    sed 's/ .*//' | sort -u)"
hits="$(printf '%s\n' "$crates" | grep -E "$DENY" || true)"

if [ -n "$hits" ]; then
    echo "yapstack-mcp must not depend on network crates. Found:"
    printf '  %s\n' $hits
    echo "Trace one with: cargo tree -p yapstack-mcp --target all -i <crate>"
    exit 1
fi
echo "yapstack-mcp: no network crates among $(printf '%s\n' "$crates" | wc -l | tr -d ' ') dependencies."
