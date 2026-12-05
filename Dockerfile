# syntax=docker/dockerfile:1

FROM rust:1-bookworm AS builder
WORKDIR /src

# 先拷贝清单以复用依赖编译缓存
COPY Cargo.toml Cargo.lock ./
COPY crates/dmsender-core/Cargo.toml crates/dmsender-core/Cargo.toml
COPY crates/dmsender-cli/Cargo.toml crates/dmsender-cli/Cargo.toml
COPY crates/dmsender-server/Cargo.toml crates/dmsender-server/Cargo.toml

# 拷贝源码并编译服务端二进制
COPY crates ./crates
RUN cargo build --release --locked --bin dmsender-server

FROM debian:bookworm-slim AS runtime
RUN useradd --system --create-home --home-dir /app --shell /usr/sbin/nologin dmsender \
    && mkdir -p /data \
    && chown -R dmsender:dmsender /data /app

COPY --from=builder /src/target/release/dmsender-server /usr/local/bin/dmsender-server

USER dmsender
WORKDIR /app

ENV DMSENDER_BIND=0.0.0.0:8080 \
    DMSENDER_DB_URL=sqlite:///data/dmsender.db?mode=rwc \
    RUST_LOG=dmsender_server=info,tower_http=info

VOLUME ["/data"]
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/dmsender-server"]
