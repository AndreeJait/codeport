# P0 spike image: Ubuntu 24.04 + pinned Claude Code CLI, running as the host user.
FROM ubuntu:24.04

ARG CLAUDE_VERSION=2.1.340
ARG PUID=1000
ARG PGID=1000
ARG HOST_HOME=/home/codeport

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl git jq ripgrep python3 tini \
    && rm -rf /var/lib/apt/lists/*

# Pinned CLI download with checksum verification (same source as the official installer).
RUN set -eux; \
    case "$(uname -m)" in x86_64|amd64) arch=x64;; aarch64|arm64) arch=arm64;; esac; \
    platform="linux-${arch}"; \
    base="https://downloads.claude.ai/claude-code-releases/${CLAUDE_VERSION}"; \
    sum="$(curl -fsSL "${base}/manifest.json" | jq -r ".platforms[\"${platform}\"].checksum")"; \
    curl -fsSL -o /usr/local/bin/claude "${base}/${platform}/claude"; \
    echo "${sum}  /usr/local/bin/claude" | sha256sum -c -; \
    chmod 0755 /usr/local/bin/claude

# Replace ubuntu's default uid-1000 user with one whose home matches the host's.
RUN set -eux; \
    (userdel -r ubuntu 2>/dev/null || true); \
    (getent group "${PGID}" || groupadd -g "${PGID}" codeport); \
    useradd -u "${PUID}" -g "${PGID}" -d "${HOST_HOME}" -m -s /bin/bash codeport

ENV HOME=${HOST_HOME} \
    DISABLE_AUTOUPDATER=1 \
    CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1
USER ${PUID}:${PGID}
WORKDIR ${HOST_HOME}
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["claude", "--version"]
