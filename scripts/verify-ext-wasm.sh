#!/usr/bin/env bash
# Verify the pinned external Wasm binaries against the live mainnet hashes.
#
#   ext/comet.wasm    live Comet pool Wasm used by the SMOL factory to deploy pools
#   ext/smol_v1.wasm  live SMOL factory Wasm at CBRNUVLGFM5OYWAGZVGU7CTMP2UJLKZCLFY2ANUCK5UGKND6BBAA5PLA
#
# Both were fetched read-only from mainnet with `stellar contract fetch`.
set -euo pipefail

cd "$(dirname "$0")/.."

if command -v sha256sum >/dev/null 2>&1; then
  sha256() { sha256sum "$1" | cut -d' ' -f1; }
else
  sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
fi

status=0
check() {
  local file="$1" expected="$2" actual
  if [[ ! -f "$file" ]]; then
    echo "MISSING  $file" >&2
    status=1
    return
  fi
  actual="$(sha256 "$file")"
  if [[ "$actual" == "$expected" ]]; then
    echo "OK       $file  $actual"
  else
    echo "MISMATCH $file  expected $expected, got $actual" >&2
    status=1
  fi
}

check ext/comet.wasm   61e1fc5401a7b22418c2bd3bc5bd2c07241e4dae098c587c89f3f666aca12e37
check ext/smol_v1.wasm 1199117e0bd80b2a4863984c826c89326dff650381407f27ef5485d5f0468925

exit "$status"
