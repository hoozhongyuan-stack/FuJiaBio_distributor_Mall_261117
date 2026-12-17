# 后端镜像：多阶段构建，运行镜像不含工具链。
# 生产构建建议固定 rust 版本 tag，与 rust-toolchain.toml 保持一致。

FROM rust:1-slim AS builder
WORKDIR /src

RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
RUN cargo build --release --bin b2b-app

FROM debian:13-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --system --uid 10001 --create-home b2b
USER b2b
WORKDIR /home/b2b

COPY --from=builder /src/target/release/b2b-app /usr/local/bin/b2b-app

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/b2b-app"]
