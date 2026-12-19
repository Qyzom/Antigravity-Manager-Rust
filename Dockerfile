# Multi-stage Docker build for AMR Headless Server (`amr-server`, zero GUI dependencies)
FROM rust:1.89-slim-bookworm AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    cmake \
    ninja-build \
    nasm \
    perl \
    pkg-config \
    libssl-dev \
    ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY i18n ./i18n
COPY assets ./assets
COPY ui/fonts ./ui/fonts

RUN cargo build --release --locked --no-default-features --features web-admin --bin amr-server

FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    && rm -rf /var/lib/apt/lists/*

ENV AMR_HOST=0.0.0.0 \
    AMR_PORT=8045 \
    AMR_CONFIG=/data/config.json \
    AMR_WEB_ADMIN=true \
    RUST_LOG=info

RUN mkdir -p /data
VOLUME ["/data"]

COPY --from=builder /app/target/release/amr-server /usr/local/bin/amr-server

EXPOSE 8045

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:${AMR_PORT}/health || exit 1

ENTRYPOINT ["/usr/local/bin/amr-server"]
