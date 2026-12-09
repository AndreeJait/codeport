#!/usr/bin/env bash
# Run the spike container with host ~/.claude shared at identical paths.
# Usage: run.sh [docker-run-flags...] -- <command...>
set -euo pipefail
SB="$HOME/workspace/codeport-spike-sandbox"
flags=(); while [[ $# -gt 0 && "$1" != "--" ]]; do flags+=("$1"); shift; done; [[ "${1:-}" == "--" ]] && shift
exec docker run --rm "${flags[@]}" \
  -v "$HOME/.claude:$HOME/.claude" \
  -v "$HOME/.claude.json:$HOME/.claude.json" \
  -v "$SB:$SB" -w "$SB" \
  codeport-spike:latest "$@"
