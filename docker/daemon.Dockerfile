# syntax=docker/dockerfile:1.7
# Codeport daemon image: Rust daemon + Claude Code CLI + mise on Ubuntu 24.04.
# Build context: repository root.

ARG RUST_VERSION=1
ARG UBUNTU_VERSION=24.04

# ---------- build ----------
FROM rust:${RUST_VERSION}-bookworm AS build
WORKDIR /src
COPY daemon/ ./
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p codeport-daemon \
 && install -D -m 0755 target/release/codeport-daemon /out/codeport-daemon

# ---------- base: OS + tools + entrypoint (shared by dev and runtime) ----------
FROM ubuntu:${UBUNTU_VERSION} AS base

# Pinned tool versions (override with --build-arg). CLAUDE_VERSION may also be
# "latest" or "stable"; Docker caches the result, so pin a version to upgrade.
ARG CLAUDE_VERSION=2.1.340
ARG MISE_VERSION=2026.12.5
# Extra apt packages for your projects, space-separated (e.g. "libpq-dev postgresql-client").
ARG APT_EXTRA=""
# Docker CLI + compose plugin, for compose.docker.yml (host Docker access). Off by default.
ARG DOCKER_CLI=false

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl git jq ripgrep less procps unzip xz-utils zstd \
      openssh-client build-essential pkg-config python3 python3-venv python3-pip \
      tini sudo ${APT_EXTRA} \
 && rm -rf /var/lib/apt/lists/* \
 # Ubuntu ships a uid-1000 "ubuntu" user; the entrypoint creates the right one.
 && (userdel -r ubuntu 2>/dev/null || true)

# Claude Code CLI: same source and checksum check as the official installer.
RUN set -eux; \
    case "$(uname -m)" in x86_64|amd64) arch=x64 ;; aarch64|arm64) arch=arm64 ;; *) exit 1 ;; esac; \
    root="https://downloads.claude.ai/claude-code-releases"; version="${CLAUDE_VERSION}"; \
    case "$version" in latest|stable) version="$(curl -fsSL "${root}/${version}")" ;; esac; \
    base="${root}/${version}"; \
    sum="$(curl -fsSL "${base}/manifest.json" | jq -r ".platforms[\"linux-${arch}\"].checksum")"; \
    curl -fsSL -o /usr/local/bin/claude "${base}/linux-${arch}/claude"; \
    echo "${sum}  /usr/local/bin/claude" | sha256sum -c -; \
    chmod 0755 /usr/local/bin/claude

# mise: user-space toolchain manager (node, python, go, ... per project).
RUN set -eux; \
    case "$(uname -m)" in x86_64|amd64) arch=x64 ;; aarch64|arm64) arch=arm64 ;; *) exit 1 ;; esac; \
    file="mise-v${MISE_VERSION}-linux-${arch}"; \
    base="https://github.com/jdx/mise/releases/download/v${MISE_VERSION}"; \
    curl -fsSL -o /tmp/${file} "${base}/${file}"; \
    curl -fsSL "${base}/SHASUMS256.txt" | grep " ./${file}\$" | sed "s| ./| /tmp/|" | sha256sum -c -; \
    install -m 0755 /tmp/${file} /usr/local/bin/mise; rm -f /tmp/${file}

# GitHub CLI (uses GH_TOKEN), and optionally the Docker CLI, from their apt repos.
RUN set -eux; \
    install -d -m 0755 /etc/apt/keyrings; \
    curl -fsSL -o /etc/apt/keyrings/githubcli.gpg https://cli.github.com/packages/githubcli-archive-keyring.gpg; \
    echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/githubcli.gpg] https://cli.github.com/packages stable main" \
      > /etc/apt/sources.list.d/github-cli.list; \
    pkgs="gh"; \
    if [ "${DOCKER_CLI}" = "true" ]; then \
      curl -fsSL -o /etc/apt/keyrings/docker.asc https://download.docker.com/linux/ubuntu/gpg; \
      echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu $(. /etc/os-release && echo "$VERSION_CODENAME") stable" \
        > /etc/apt/sources.list.d/docker.list; \
      pkgs="$pkgs docker-ce-cli docker-compose-plugin docker-buildx-plugin"; \
    fi; \
    apt-get update; \
    apt-get install -y --no-install-recommends $pkgs; \
    rm -rf /var/lib/apt/lists/*

COPY docker/daemon-entrypoint.sh /usr/local/bin/codeport-entrypoint

ENV CODEPORT_DATA_DIR=/var/lib/codeport/data \
    CODEPORT_TOOLS_DIR=/var/lib/codeport/tools \
    CODEPORT_BIND=0.0.0.0:8787 \
    CODEPORT_LOG_FORMAT=json \
    DISABLE_AUTOUPDATER=1 \
    MISE_DATA_DIR=/var/lib/codeport/tools/mise \
    MISE_CACHE_DIR=/var/lib/codeport/tools/cache/mise \
    MISE_GLOBAL_CONFIG_FILE=/var/lib/codeport/tools/mise/config.toml \
    NPM_CONFIG_PREFIX=/var/lib/codeport/tools/npm \
    PYTHONUSERBASE=/var/lib/codeport/tools/python \
    PATH=/var/lib/codeport/tools/mise/shims:/var/lib/codeport/tools/npm/bin:/var/lib/codeport/tools/python/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

# Persisted by mounting a host folder at /var/lib/codeport (compose: CODEPORT_HOME).
RUN mkdir -p /var/lib/codeport/data /var/lib/codeport/tools
EXPOSE 8787
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/codeport-entrypoint"]

# ---------- dev (compose.dev.yml) ----------
# Runtime image + Rust toolchain + watchexec for hot reload. Not for production.
FROM base AS dev
ARG RUST_TOOLCHAIN=stable
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo
RUN set -eux; \
    curl -fsSL https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
      --default-toolchain "${RUST_TOOLCHAIN}" --component rustfmt,clippy; \
    /usr/local/cargo/bin/cargo install --locked watchexec-cli; \
    rm -rf /usr/local/cargo/registry /usr/local/cargo/git; \
    chmod -R a+rX /usr/local/rustup /usr/local/cargo
# Per-user cargo cache and target dir live on the tools volume (writable by PUID).
ENV PATH=/usr/local/cargo/bin:${PATH} \
    CARGO_HOME=/var/lib/codeport/tools/dev/cargo \
    CARGO_TARGET_DIR=/var/lib/codeport/tools/dev/target
WORKDIR /work
CMD ["watchexec", "--restart", "--exts", "rs,toml", "--watch", "/work", "--", "cargo", "run", "--locked", "-p", "codeport-daemon"]

# ---------- runtime (default, last stage) ----------
FROM base AS runtime
COPY --from=build /out/codeport-daemon /usr/local/bin/codeport-daemon
COPY docker/codeport-cli.sh /usr/local/bin/codeport
HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 \
  CMD curl -fsS http://127.0.0.1:8787/readyz || exit 1

CMD ["codeport-daemon"]
