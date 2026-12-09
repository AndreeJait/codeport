#!/usr/bin/env bash
# Run cargo inside Docker (no Rust toolchain needed on the host).
# Usage: scripts/cargo.sh <cargo args...>     e.g. scripts/cargo.sh test
# Env:   RUST_IMAGE (default: codeport-rust-dev, built from docker/rust-dev.Dockerfile on first use)
#        CODEPORT_CACHE (default ~/.cache/codeport)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${RUST_IMAGE:-codeport-rust-dev:latest}"
if [ -z "${RUST_IMAGE:-}" ] && ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
  echo "Building $IMAGE (one-time)..." >&2
  docker build -q -t "$IMAGE" -f "$ROOT/docker/rust-dev.Dockerfile" "$ROOT/docker" >&2
fi
CACHE="${CODEPORT_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/codeport}"
mkdir -p "$CACHE/cargo"
tty=(); [ -t 0 ] && [ -t 1 ] && tty=(-it)
exec docker run --rm "${tty[@]}" \
  --user "$(id -u):$(id -g)" \
  -e CARGO_HOME=/cargo -e CARGO_TERM_COLOR=always \
  -v "$CACHE/cargo:/cargo" \
  -v "$ROOT/daemon:/work" -w /work \
  ${CARGO_DOCKER_ARGS:-} \
  "$IMAGE" cargo "$@"
