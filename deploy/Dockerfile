# 后端镜像：多阶段构建，运行镜像不含工具链。
# 构建使用 SQLX_OFFLINE=true + 仓库内的 .sqlx/ 元数据，CI 与发布都不需要连数据库。

# 固定 tag：与 rust-toolchain.toml 的 stable 基线对齐，避免 latest 漂移（S9）
FROM rust:1.85-slim-bookworm AS builder
WORKDIR /src

RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock rust-toolchain.toml rustfmt.toml ./
COPY crates ./crates
# query! 的编译期校验走离线元数据（cargo sqlx prepare 生成并提交）
COPY .sqlx ./.sqlx

ENV SQLX_OFFLINE=true
# --locked：锁文件与 Cargo.toml 不一致时构建直接失败（S9）
RUN cargo build --release --locked --bin b2b-app

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --system --uid 10001 --create-home b2b
USER b2b
WORKDIR /home/b2b

COPY --from=builder /src/target/release/b2b-app /usr/local/bin/b2b-app

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/b2b-app"]
