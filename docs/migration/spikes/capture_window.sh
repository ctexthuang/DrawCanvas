#!/bin/bash
# Capture one on-screen window owned by a specific PID, for stage-2 evidence.
#
# Safety:
# - only a target PID (and optional output path) is accepted;
# - --check performs a read-only Screen Recording preflight and never captures;
# - no permission changes, no activation, no window manipulation.
#
# Usage:
#   ./capture_window.sh --check
#   ./capture_window.sh <pid> [output.png]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
SOURCE="$ROOT/docs/migration/spikes/window_capture.swift"
BIN="$ROOT/.local-data/window_capture"
CACHE="$ROOT/.local-data/swift-module-cache"
TMP="$ROOT/.local-data/tmp"

usage() {
  echo "usage: $0 --check | <pid> [output.png]" >&2
}

build() {
  mkdir -p "$CACHE" "$TMP"
  if [ ! -x "$BIN" ] || [ "$SOURCE" -nt "$BIN" ]; then
    TMPDIR="$TMP" \
    CLANG_MODULE_CACHE_PATH="$CACHE" \
    SWIFT_MODULE_CACHE_PATH="$CACHE" \
      swiftc -swift-version 5 \
        -module-cache-path "$CACHE" \
        "$SOURCE" -o "$BIN" \
        -framework CoreGraphics -framework Foundation
  fi
}

if [ "$#" -eq 1 ] && [ "$1" = "--check" ]; then
  build
  exec "$BIN" --check
fi

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
  usage
  exit 2
fi

PID="$1"
if ! [[ "$PID" =~ ^[1-9][0-9]*$ ]]; then
  echo "pid must be a positive integer" >&2
  exit 2
fi
OUTPUT="${2:-$ROOT/.local-data/evidence/window-${PID}-$(date +%Y%m%d-%H%M%S).png}"
mkdir -p "$(dirname "$OUTPUT")"
build
exec "$BIN" "$PID" "$OUTPUT"
