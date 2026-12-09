#!/bin/sh
# `codeport` admin CLI inside the daemon container, e.g.
#   docker compose exec daemon codeport admin list
# `docker compose exec` runs as root; drop to the daemon's user so files in the
# data directory keep the right owner.
set -eu
if [ "$(id -u)" = "0" ]; then
  export HOME="${HOST_HOME:-/home/codeport}"
  exec setpriv --reuid="${PUID:-1000}" --regid="${PGID:-1000}" --init-groups -- /usr/local/bin/codeport-daemon "$@"
fi
exec /usr/local/bin/codeport-daemon "$@"
