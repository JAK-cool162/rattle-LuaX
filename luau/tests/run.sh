#!/usr/bin/env bash
# Runs the runtime tests on Lua 5.4 (system liblua5.4, no headers needed).
# Usage: luau/tests/run.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
lib="$(ls /usr/lib/*/liblua5.4.so.0 /usr/lib/liblua5.4.so.0 2>/dev/null | head -1 || true)"
[ -n "$lib" ] || { echo "liblua5.4 not found (apt install liblua5.4-0)"; exit 2; }
out="$(mktemp -d)"; trap 'rm -rf "$out"' EXIT
gcc -O1 -o "$out/host" "$here/host.c" "$lib"
LUAU_DIR="$here/.." "$out/host" "$here/test_runtime.lua"
