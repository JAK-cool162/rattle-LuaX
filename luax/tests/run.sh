#!/usr/bin/env bash
# LuaX test suite. Compiles every program with `--target lua54` and runs it on
# the system Lua 5.4 (via a tiny C host, no headers needed).
#   ok/*.lx     must compile and print exactly ok/*.out
#   err/*.lx    must be rejected; first line of the error must equal err/*.err
#   host/*.lx   compiled with lib/roblox.lx, run after host/fake_host.lua, must print host/*.out
#   panic/*.lx  must compile, then fail at run time with the text after `// expect:`
# Usage: luax/tests/run.sh [--bless]   (--bless rewrites .out/.err from current output)
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$here/.."
bless=0; [ "${1:-}" = "--bless" ] && bless=1
(cd "$root" && cargo build --quiet 2>&1 | grep -E '^error' -A8) 
lx="$root/target/debug/luax"
lib="$(ls /usr/lib/*/liblua5.4.so.0 /usr/lib/liblua5.4.so.0 2>/dev/null | head -1 || true)"
[ -n "$lib" ] || { echo "liblua5.4 not found (apt install liblua5.4-0)"; exit 2; }
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
gcc -O1 -o "$tmp/host" "$here/../../luau/tests/host.c" "$lib" || exit 2
pass=0; fail=0
bad() { echo "FAIL $1: $2"; fail=$((fail+1)); }
ok()  { pass=$((pass+1)); }

for f in "$here"/ok/*.lx; do
  n=$(basename "$f" .lx)
  if ! "$lx" build "$f" --target lua54 -o "$tmp/$n.lua" 2>"$tmp/$n.cerr"; then bad ok/$n "compile failed: $(head -3 "$tmp/$n.cerr")"; continue; fi
  if ! "$tmp/host" "$tmp/$n.lua" >"$tmp/$n.out" 2>"$tmp/$n.rerr"; then bad ok/$n "runtime error: $(head -3 "$tmp/$n.rerr")"; continue; fi
  if [ $bless = 1 ]; then cp "$tmp/$n.out" "$here/ok/$n.out"; fi
  if diff -u "$here/ok/$n.out" "$tmp/$n.out" >"$tmp/$n.diff"; then ok; else bad ok/$n "output differs"; cat "$tmp/$n.diff" | head -20; fi
done

for f in "$here"/err/*.lx; do
  n=$(basename "$f" .lx)
  if "$lx" check "$f" >/dev/null 2>"$tmp/$n.cerr"; then bad err/$n "was accepted but should be rejected"; continue; fi
  first=$(head -1 "$tmp/$n.cerr")
  if [ $bless = 1 ]; then echo "$first" > "$here/err/$n.err"; fi
  if [ "$first" = "$(cat "$here/err/$n.err")" ]; then ok; else bad err/$n "got '$first', want '$(cat "$here/err/$n.err")'"; fi
done

for f in "$here"/panic/*.lx; do
  n=$(basename "$f" .lx)
  want=$(head -1 "$f" | sed 's#^// expect: ##')
  if ! "$lx" build "$f" --target lua54 -o "$tmp/$n.lua" 2>"$tmp/$n.cerr"; then bad panic/$n "compile failed: $(head -3 "$tmp/$n.cerr")"; continue; fi
  if "$tmp/host" "$tmp/$n.lua" >/dev/null 2>"$tmp/$n.rerr"; then bad panic/$n "should have panicked"; continue; fi
  if grep -qF -- "$want" "$tmp/$n.rerr"; then ok; else bad panic/$n "wrong message: $(head -2 "$tmp/$n.rerr") (wanted: $want)"; fi
done
# host/*.lx are compiled together with lib/roblox.lx and run after host/fake_host.lua
for f in "$here"/host/*.lx; do
  n=$(basename "$f" .lx)
  if ! "$lx" build "$root/lib/roblox.lx" "$f" --target lua54 -o "$tmp/$n.body.lua" 2>"$tmp/$n.cerr"; then bad host/$n "compile failed: $(head -3 "$tmp/$n.cerr")"; continue; fi
  cat "$here/host/fake_host.lua" "$tmp/$n.body.lua" > "$tmp/$n.lua"
  if ! "$tmp/host" "$tmp/$n.lua" >"$tmp/$n.out" 2>"$tmp/$n.rerr"; then bad host/$n "runtime error: $(head -3 "$tmp/$n.rerr")"; continue; fi
  if [ $bless = 1 ]; then cp "$tmp/$n.out" "$here/host/$n.out"; fi
  if diff -u "$here/host/$n.out" "$tmp/$n.out" >"$tmp/$n.diff"; then ok; else bad host/$n "output differs"; head -20 "$tmp/$n.diff"; fi
done
echo "$pass passed, $fail failed"
[ $fail = 0 ]
