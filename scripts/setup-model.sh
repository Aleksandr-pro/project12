#!/usr/bin/env bash
#
# The neural net is ours: an in-process Rust GPT. Weights are a `*.cortexnet`
# file (budget 2 GB). This is not llama.cpp and not a Hugging Face download.
#
# Usage:
#   ./scripts/setup-model.sh check
#   ./scripts/setup-model.sh configure
#   ./scripts/setup-model.sh train [steps]
#
set -euo pipefail

LIMIT_BYTES=$((2 * 1024 * 1024 * 1024))
ROOT="${CORTEX_ROOT:-.}"
WEIGHTS="${CORTEX_WEIGHTS:-$ROOT/cortex.cortexnet}"
CFG="${CORTEX_CONFIG:-$ROOT/cortex.json}"

log()  { printf '\033[1;36m[model]\033[0m %s\n' "$*"; }
die()  { printf '\033[1;31m[model]\033[0m %s\n' "$*" >&2; exit 1; }
size() { stat -c %s "$1" 2>/dev/null || echo 0; }
gb()   { awk -v b="$1" 'BEGIN{printf "%.2f", b/1073741824}'; }

need_cortex() {
  if command -v cortex >/dev/null 2>&1; then
    return
  fi
  if [ -x "$ROOT/target/release/cortex" ]; then
    PATH="$(cd "$ROOT" && pwd)/target/release:$PATH"
    export PATH
    return
  fi
  die "cortex binary not found. Run: cargo build --release --offline"
}

cmd_check() {
  need_cortex
  log "backend: native Rust net (in-process)"
  log "weights: $WEIGHTS"
  if [ -f "$WEIGHTS" ]; then
    local n
    n=$(size "$WEIGHTS")
    log "size: $(gb "$n") GB ($n bytes)"
    if [ "$n" -gt "$LIMIT_BYTES" ]; then
      die "exceeds the 2 GB budget"
    fi
  else
    log "weights not created yet — first ask/train will write them"
  fi
  cortex doctor || true
}

cmd_configure() {
  need_cortex
  cortex model set backend native
  cortex model set name cortex-native
  cortex model set path "$WEIGHTS"
  cortex model set ctx 128
  log "wrote $CFG — backend=native"
}

cmd_train() {
  need_cortex
  local steps="${1:-80}"
  cmd_configure
  cortex model train "$steps"
  cmd_check
}

usage() {
  cat <<EOF
usage: $0 <check|configure|train [steps]>

The product neural net is written in Rust and runs inside cortex.
llama.cpp / Ollama / Hugging Face GGUF are not required.
EOF
}

case "${1:-check}" in
  check) cmd_check ;;
  configure) cmd_configure ;;
  train) shift; cmd_train "${1:-80}" ;;
  -h|--help|help) usage ;;
  *) usage; exit 2 ;;
esac
