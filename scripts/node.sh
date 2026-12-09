#!/usr/bin/env bash
# Run node/pnpm/npx inside Docker (no Node.js needed on the host).
# Usage: scripts/node.sh <command...>     e.g. scripts/node.sh pnpm install
# Runs in ./web by default; set NODE_WORKDIR=. to run at the repo root.
# Env: NODE_IMAGE (default node:22-bookworm-slim), CODEPORT_CACHE (default ~/.cache/codeport)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${NODE_IMAGE:-node:22-bookworm-slim}"
CACHE="${CODEPORT_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/codeport}"
WORKDIR="${NODE_WORKDIR:-web}"
mkdir -p "$CACHE/node-home"
tty=(); [ -t 0 ] && [ -t 1 ] && tty=(-it)
exec docker run --rm "${tty[@]}" \
  --user "$(id -u):$(id -g)" \
  -e HOME=/cache/node-home \
  -e COREPACK_ENABLE_DOWNLOAD_PROMPT=0 \
  -e COREPACK_HOME=/cache/node-home/.corepack \
  -e NEXT_TELEMETRY_DISABLED=1 \
  -e npm_config_store_dir=/cache/pnpm-store \
  -e pnpm_config_store_dir=/cache/pnpm-store \
  -e PATH=/cache/node-home/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
  -v "$CACHE:/cache" \
  -v "$ROOT:/repo" -w "/repo/$WORKDIR" \
  ${NODE_DOCKER_ARGS:-} \
  "$IMAGE" sh -c 'mkdir -p "$HOME/.local/bin" && corepack enable --install-directory "$HOME/.local/bin" >/dev/null 2>&1; exec "$@"' sh "$@"
