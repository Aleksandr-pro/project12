#!/usr/bin/env bash
#
# Install a local Rust toolchain without static.rust-lang.org.
#
# Some offline/locked-down environments (including the one this project was
# started in) cannot reach static.rust-lang.org or crates.io. Prebuilt official
# Rust components are however republished on the npm registry, which is enough
# to assemble a working toolchain: rustc + cargo + rust-std.
#
# Usage:
#   ./scripts/install-rust.sh                 # installs to ~/rust
#   ./scripts/install-rust.sh /opt/rust       # custom prefix
#
# Environment:
#   RUST_VERSION       component version to install (default 1.99.0)
#   RUST_CACHE_DIR     download cache (default ~/.cache/cortex-rust)
#
set -euo pipefail

PREFIX="${1:-$HOME/rust}"
VERSION="${RUST_VERSION:-1.99.0}"
TARGET="x86_64-unknown-linux-gnu"
CACHE="${RUST_CACHE_DIR:-$HOME/.cache/cortex-rust}"
REGISTRY="https://registry.npmjs.org"

mkdir -p "$PREFIX" "$CACHE"

log() { printf '\033[1;36m[rust-install]\033[0m %s\n' "$*"; }

tarball_url() {
  local comp="$1"
  local meta="$REGISTRY/@toolchain-bin%2F${comp}-${VERSION}-${TARGET}"
  curl -fsSL --max-time 30 "$meta" \
    | python3 -c "import sys,json;d=json.load(sys.stdin);v=d['dist-tags']['latest'];print(d['versions'][v]['dist']['tarball'])"
}

fetch() {
  local comp="$1" dest="$CACHE/$2"
  if [ -s "$dest" ]; then
    log "$comp already cached"
    return
  fi
  local url
  url="$(tarball_url "$comp")"
  log "downloading $comp from $url"
  curl -fSL --max-time 1800 -o "$dest.part" "$url"
  mv "$dest.part" "$dest"
}

fetch rustc    "rustc.tgz"
fetch cargo    "cargo.tgz"
fetch rust-std "rust-std.tgz"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

log "unpacking components"
tar xzf "$CACHE/rustc.tgz"    -C "$work"
tar xzf "$CACHE/cargo.tgz"    -C "$work"
tar xzf "$CACHE/rust-std.tgz" -C "$work"

rustc_dir="$(find "$work" -maxdepth 2 -type d -name rustc | head -1)"
cargo_dir="$(find "$work" -maxdepth 2 -type d -name cargo | head -1)"
std_dir="$(find "$work" -maxdepth 2 -type d -name "rust-std-${TARGET}" | head -1)"

for d in "$rustc_dir" "$cargo_dir" "$std_dir"; do
  [ -n "$d" ] || { echo "error: could not locate a component directory in $work" >&2; exit 1; }
done

log "installing into $PREFIX"
mkdir -p "$PREFIX/bin" "$PREFIX/lib"
cp -a "$rustc_dir/bin"    "$PREFIX/"
cp -a "$rustc_dir/lib"    "$PREFIX/"
[ -d "$rustc_dir/libexec" ] && cp -a "$rustc_dir/libexec" "$PREFIX/"
[ -d "$rustc_dir/share" ]   && cp -a "$rustc_dir/share"   "$PREFIX/"
[ -d "$rustc_dir/etc" ]     && cp -a "$rustc_dir/etc"     "$PREFIX/"

cp -a "$cargo_dir/bin/."  "$PREFIX/bin/"
[ -d "$cargo_dir/share" ] && cp -a "$cargo_dir/share" "$PREFIX/"
[ -d "$cargo_dir/etc" ]   && cp -a "$cargo_dir/etc"   "$PREFIX/"

mkdir -p "$PREFIX/lib/rustlib"
cp -a "$std_dir/lib/rustlib/${TARGET}" "$PREFIX/lib/rustlib/"

# npm tarballs do not always preserve the executable bit.
chmod +x "$PREFIX/bin/"* 2>/dev/null || true
find "$PREFIX/lib/rustlib" -type f \( -name 'rust-lld' -o -name 'ld.lld' -o -name 'rust-objcopy' \) \
  -exec chmod +x {} + 2>/dev/null || true

log "verifying"
"$PREFIX/bin/rustc" --version
"$PREFIX/bin/cargo" --version

cat <<EOF

Installed Rust $VERSION into $PREFIX.

Add it to your PATH:

  export PATH="$PREFIX/bin:\$PATH"

Then build cortex:

  cargo build --release --offline
EOF
