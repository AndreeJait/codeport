#!/usr/bin/env bash
# Create the runtime user from PUID/PGID/HOST_HOME, then drop root and exec the command.
# The daemon and every `claude` process it starts run as this unprivileged user.
set -euo pipefail

PUID="${PUID:-1000}"
PGID="${PGID:-1000}"
HOST_HOME="${HOST_HOME:-/home/codeport}"
export CLAUDE_CONFIG_DIR="${CLAUDE_CONFIG_DIR:-$HOST_HOME/.claude}"

log() { echo "codeport-entrypoint: $*" >&2; }

# Already unprivileged (e.g. `user:` set in compose): nothing to set up.
if [ "$(id -u)" -ne 0 ]; then
  export HOME="${HOST_HOME}"
  exec "$@"
fi

if [ "$PUID" = "0" ] && [ "${CODEPORT_ALLOW_ROOT:-false}" != "true" ]; then
  log "refusing to run as root (PUID=0). Set PUID/PGID to the host user that owns your repos."
  exit 1
fi

case "$HOST_HOME" in /*) ;; *) log "HOST_HOME must be an absolute path"; exit 1 ;; esac

# Group and user (reuse existing ids if present).
getent group "$PGID" >/dev/null || groupadd -g "$PGID" codeport
if ! getent passwd "$PUID" >/dev/null; then
  useradd -u "$PUID" -g "$PGID" -d "$HOST_HOME" -M -s /bin/bash codeport
fi
user="$(getent passwd "$PUID" | cut -d: -f1)"
usermod -d "$HOST_HOME" "$user" >/dev/null 2>&1 || true

# Home: container-local (only subfolders such as ~/.claude are bind-mounted).
# chown only the directory itself, never recursively into host mounts.
mkdir -p "$HOST_HOME"
chown "$PUID:$PGID" "$HOST_HOME"

# Codeport home (bind-mounted host folder): Docker creates it as root if missing.
mkdir -p /var/lib/codeport
if [ "$(stat -c %u /var/lib/codeport)" != "$PUID" ]; then
  chown "$PUID:$PGID" /var/lib/codeport
fi

# Data and tools: fix ownership on first use.
for dir in "${CODEPORT_DATA_DIR:-/var/lib/codeport/data}" "${CODEPORT_TOOLS_DIR:-/var/lib/codeport/tools}"; do
  mkdir -p "$dir"
  if [ "$(stat -c %u "$dir")" != "$PUID" ]; then
    log "fixing ownership of $dir"
    chown -R "$PUID:$PGID" "$dir"
  fi
done

if [ ! -d "$CLAUDE_CONFIG_DIR" ]; then
  log "warning: $CLAUDE_CONFIG_DIR is missing; mount the host's ~/.claude there (see .env.example)"
fi

# Optional passwordless sudo (off by default; installs are lost on redeploy).
if [ "${ALLOW_SUDO:-false}" = "true" ]; then
  log "ALLOW_SUDO=true: granting passwordless sudo to $user"
  echo "$user ALL=(ALL) NOPASSWD:ALL" > /etc/sudoers.d/codeport
  chmod 0440 /etc/sudoers.d/codeport
else
  rm -f /etc/sudoers.d/codeport
fi

export HOME="$HOST_HOME" USER="$user" LOGNAME="$user"
exec setpriv --reuid="$PUID" --regid="$PGID" --init-groups -- "$@"
