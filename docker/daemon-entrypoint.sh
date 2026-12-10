#!/usr/bin/env bash
# Create the runtime user from PUID/PGID/HOST_HOME, then drop root and exec the command.
# The daemon and every `claude` process it starts run as this unprivileged user.
set -euo pipefail

PUID="${PUID:-1000}"
PGID="${PGID:-1000}"
HOST_HOME="${HOST_HOME:-/home/codeport}"
export CLAUDE_CONFIG_DIR="${CLAUDE_CONFIG_DIR:-$HOST_HOME/.claude}"

log() { echo "codeport-entrypoint: $*" >&2; }

# Git identity and GitHub access for Claude, from the environment (no files
# from the host are needed). As root this goes to the container's system git
# config, so `docker exec` shells see it too; otherwise to the environment.
# The token itself stays in the environment: git's helper reads $GH_TOKEN when
# it runs, so it is never written to a file.
export GH_TOKEN="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
[ -n "$GH_TOKEN" ] || unset GH_TOKEN
# Compose passes the identity as CODEPORT_GIT_*: an empty GIT_AUTHOR_* variable
# would override any git config, so those are only set when there is a value.
GIT_NAME="${CODEPORT_GIT_NAME:-${GIT_AUTHOR_NAME:-}}"
GIT_EMAIL="${CODEPORT_GIT_EMAIL:-${GIT_AUTHOR_EMAIL:-}}"
# shellcheck disable=SC2016
GH_HELPER='!f() { test "$1" = get || exit 0; echo username=x-access-token; echo "password=$GH_TOKEN"; }; f'

setup_git_system() {
  rm -f /etc/gitconfig
  local g=(git config --system)
  [ -n "$GIT_NAME" ] && "${g[@]}" user.name "$GIT_NAME"
  [ -n "$GIT_EMAIL" ] && "${g[@]}" user.email "$GIT_EMAIL"
  if [ -n "${GH_TOKEN:-}" ]; then
    "${g[@]}" --add credential.https://github.com.helper ''
    "${g[@]}" --add credential.https://github.com.helper "$GH_HELPER"
    "${g[@]}" --add url.https://github.com/.insteadOf 'git@github.com:'
    "${g[@]}" --add url.https://github.com/.insteadOf 'ssh://git@github.com/'
    log "GitHub token set: gh and git over HTTPS can use github.com"
  fi
  chmod 0644 /etc/gitconfig 2>/dev/null || true
}

setup_git_env() {
  if [ -n "$GIT_NAME" ]; then
    export GIT_AUTHOR_NAME="$GIT_NAME" GIT_COMMITTER_NAME="${GIT_COMMITTER_NAME:-$GIT_NAME}"
  fi
  if [ -n "$GIT_EMAIL" ]; then
    export GIT_AUTHOR_EMAIL="$GIT_EMAIL" GIT_COMMITTER_EMAIL="${GIT_COMMITTER_EMAIL:-$GIT_EMAIL}"
  fi
  if [ -n "${GH_TOKEN:-}" ]; then
    local n="${GIT_CONFIG_COUNT:-0}" kv
    for kv in "credential.https://github.com.helper=" "credential.https://github.com.helper=$GH_HELPER" \
      "url.https://github.com/.insteadOf=git@github.com:" "url.https://github.com/.insteadOf=ssh://git@github.com/"; do
      export "GIT_CONFIG_KEY_$n=${kv%%=*}" "GIT_CONFIG_VALUE_$n=${kv#*=}"
      n=$((n + 1))
    done
    export GIT_CONFIG_COUNT="$n"
  fi
}

# Already unprivileged (e.g. `user:` set in compose): nothing to set up.
if [ "$(id -u)" -ne 0 ]; then
  setup_git_env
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

setup_git_system

# Host Docker (compose.docker.yml): join the socket's group. This gives
# Claude root-equivalent control of the host; it is off unless mounted.
if [ -S /var/run/docker.sock ]; then
  gid="$(stat -c %g /var/run/docker.sock)"
  getent group "$gid" >/dev/null || groupadd -g "$gid" docker-host
  usermod -aG "$(getent group "$gid" | cut -d: -f1)" "$user"
  log "warning: the host Docker socket is mounted; Claude can control Docker on the host"
fi

export HOME="$HOST_HOME" USER="$user" LOGNAME="$user"

# Default toolchains (CODEPORT_MISE_TOOLS, e.g. "node@lts python@3.12"), installed
# into the persistent tools folder in the background; empty turns it off.
tools="${CODEPORT_MISE_TOOLS-node@lts}"
if [ -n "$tools" ]; then
  (
    # shellcheck disable=SC2086
    if setpriv --reuid="$PUID" --regid="$PGID" --init-groups -- mise use --global --yes $tools >/tmp/mise-install.log 2>&1; then
      log "toolchains ready: $tools"
    else
      log "warning: could not install toolchains ($tools); see /tmp/mise-install.log"
    fi
  ) &
fi

exec setpriv --reuid="$PUID" --regid="$PGID" --init-groups -- "$@"
