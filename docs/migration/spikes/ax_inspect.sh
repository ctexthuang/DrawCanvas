#!/bin/bash
# Read-only Accessibility inspector for one target window.
#
# Usage:
#   ./ax_inspect.sh --check
#   ./ax_inspect.sh <pid> <window-id>
#
# No process queries: both PID and window id are supplied by the caller. The
# helper only reads AX attributes/actions; it never sends input or performs an
# action.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
SOURCE="$ROOT/docs/migration/spikes/ax_inspect.swift"
BIN="$ROOT/.local-data/ax_inspect"
CACHE="$ROOT/.local-data/swift-module-cache"
TMP="$ROOT/.local-data/tmp"

usage() {
  echo "usage: $0 --check | <pid> <window-id>" >&2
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
        -framework ApplicationServices -framework CoreGraphics -framework Foundation
  fi
}

if [ "$#" -eq 1 ] && [ "$1" = "--check" ]; then
  build
  exec "$BIN" --check
fi

if [ "$#" -ne 2 ]; then
  usage
  exit 2
fi

PID="$1"
WINDOW_ID="$2"
if ! [[ "$PID" =~ ^[1-9][0-9]*$ ]] || ! [[ "$WINDOW_ID" =~ ^[1-9][0-9]*$ ]]; then
  echo "pid and window id must be positive integers" >&2
  exit 2
fi

build
exec "$BIN" "$PID" "$WINDOW_ID"
