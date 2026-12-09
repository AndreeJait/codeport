# Rust toolchain for development and CI (fmt, clippy, tests). Not a runtime image.
ARG RUST_VERSION=1
FROM rust:${RUST_VERSION}-bookworm
RUN rustup component add rustfmt clippy
