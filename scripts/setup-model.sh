#!/usr/bin/env bash
#
# Set up a local model that respects the 2 GB disk budget.
#
# The model is NOT part of cortex: it is a file on your disk that cortex talks
# to over localhost HTTP. cortex never uploads anything and never requires a
# cloud API.
#
# What this script does:
#   1. checks for a local model runtime (llama.cpp `llama-server`, or Ollama);
#   2. downloads a small instruction-tuned coder model (Q8, ~1.6 GB) if you ask;
#   3. writes the matching cortex model configuration;
#   4. checks the file size against the 2 GB budget.
#
# Usage:
#   ./scripts/setup-model.sh check
#   ./scripts/setup-model.sh download [model-key] [destination]
#   ./scripts/setup-model.sh configure [model-key]
#   ./scripts/setup-model.sh start
#
set -euo pipefail

LIMIT_BYTES=$((2 * 1024 * 1024 * 1024))

# name | filename | approx size | url
MODEL_DEFAULT="qwen2.5-coder-1.5b-q8"
declare -A MODEL_FILE MODEL_URL
MODEL_FILE[$MODEL_DEFAULT]="Qwen2.5-Coder-1.5B-Instruct-Q8_0.gguf"
MODEL_URL[$MODEL_DEFAULT]="https://huggingface.co/Qwen/Qwen2.5-Coder-1.5B-Instruct-GGUF/resolve/main/qwen2.5-coder-1.5b-instruct-q8_0.gguf"

MODEL_FILE["tinyllama-1.1b-q8"]="TinyLlama-1.1B-Chat-v1.0.Q8_0.gguf"
MODEL_URL["tinyllama-1.1b-q8"]="https://huggingface.co/TheBloke/TinyLlama-1.1B-Chat-v1.0-GGUF/resolve/main/tinyllama-1.1b-chat-v1.0.Q8_0.gguf"

log()  { printf '\033[1;36m[model]\033[0m %s\n' "$*"; }
die()  { printf '\033[1;31m[model]\033[0m %s\n' "$*" >&2; exit 1; }
size() { stat -c %s "$1" 2>/dev/null || echo 0; }
gb()   { awk -v b="$1" 'BEGIN{printf "%.2f", b/1073741824}'; }

detect_runtime() {
  if command -v llama-server >/dev/null 2>&1; then echo "llama-cpp"; return; fi
  if command -v ollama >/dev/null 2>&1; then echo "ollama"; return; fi
  echo "none"
}

cmd_check() {
  local rt; rt="$(detect_runtime)"
  log "runtime: $rt"
  [ "$rt" = "none" ] && die "no local runtime found. Install llama.cpp (llama-server) or Ollama."
  if [ "$rt" = "ollama" ]; then
    ollama list || true
  else
    log "llama-server at $(command -v llama-server)"
  fi
}

cmd_download() {
  local key="${1:-$MODEL_DEFAULT}"
  local dest="${2:-$PWD/models/${MODEL_FILE[$key]}}"
  [ -n "${MODEL_URL[$key]:-}" ] || die "unknown model key: $key (known: ${!MODEL_FILE[*]})"
  mkdir -p "$(dirname "$dest")"
  log "downloading ${MODEL_FILE[$key]} -> $dest"
  curl -fL --retry 3 --continue-at - -o "$dest" "${MODEL_URL[$key]}"
  local b; b="$(size "$dest")"
  log "size: $(gb "$b") GB"
  if [ "$b" -gt "$LIMIT_BYTES" ]; then
    die "model exceeds the 2 GB budget ($(gb "$b") GB). Pick a smaller quantization."
  fi
  log "within the 2 GB budget"
}

cmd_configure() {
  local key="${1:-$MODEL_DEFAULT}"
  local rt; rt="$(detect_runtime)"
  [ "$rt" = "none" ] && die "no local runtime found"
  local cfg="$PWD/cortex.json"
  local path="$PWD/models/${MODEL_FILE[$key]}"
  if [ "$rt" = "ollama" ]; then
    ollama pull "${MODEL_FILE[$key]%.gguf}" 2>/dev/null || true
    python3 - "$cfg" "ollama" "http://127.0.0.1:11434" "${MODEL_FILE[$key]%.gguf}" "$path" <<'PY'
import json,sys
path,backend,url,name,mp = sys.argv[1:6]
cfg = json.load(open(path)) if __import__('os').path.exists(path) else {}
cfg.update(backend=backend, base_url=url, model=name, model_path=mp, context_window=8192)
json.dump(cfg, open(path,'w'), indent=2)
print(json.dumps(cfg, indent=2))
PY
  else
    python3 - "$cfg" "llama-cpp" "http://127.0.0.1:8080" "$key" "$path" <<'PY'
import json,sys
path,backend,url,name,mp = sys.argv[1:6]
cfg = json.load(open(path)) if __import__('os').path.exists(path) else {}
cfg.update(backend=backend, base_url=url, model=name, model_path=mp, context_window=8192)
json.dump(cfg, open(path,'w'), indent=2)
print(json.dumps(cfg, indent=2))
PY
  fi
  log "wrote $cfg"
}

cmd_start() {
  local key="${1:-$MODEL_DEFAULT}"
  local path="$PWD/models/${MODEL_FILE[$key]}"
  [ -f "$path" ] || die "model not found: $path (run: $0 download)"
  if command -v llama-server >/dev/null 2>&1; then
    log "starting llama-server on 127.0.0.1:8080"
    exec llama-server -m "$path" --host 127.0.0.1 --port 8080 -c 8192
  elif command -v ollama >/dev/null 2>&1; then
    log "start Ollama and pull the model, then run: ollama serve"
    ollama list
  else
    die "no local runtime found"
  fi
}

case "${1:-check}" in
  check)      cmd_check ;;
  download)   shift; cmd_download "$@" ;;
  configure)  shift; cmd_configure "$@" ;;
  start)      shift; cmd_start "$@" ;;
  *)          die "unknown command: $1 (check|download|configure|start)" ;;
esac
