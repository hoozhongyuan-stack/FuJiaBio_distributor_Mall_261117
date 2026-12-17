# 后端镜像：多阶段构建，运行镜像不含工具链。
# 构建使用 SQLX_OFFLINE=true + 仓库内的 .sqlx/ 元数据，CI 与发布都不需要连数据库。

# 固定 tag：与 rust-toolchain.toml 的 1.85.0 完全一致，避免工具链漂移（S9）
FROM rust:1.85.0-slim-bookworm AS builder
WORKDIR /src

RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock rust-toolchain.toml rustfmt.toml ./
COPY crates ./crates
# 迁移文件随构建上下文进入 builder，运行阶段从 /src/migrations 取（N1）
COPY migrations ./migrations
# query! 的编译期校验走离线元数据（cargo sqlx prepare 生成并提交）
COPY .sqlx ./.sqlx

ENV SQLX_OFFLINE=true
# --locked：锁文件与 Cargo.toml 不一致时构建直接失败（S9）
# 同一镜像同时产出服务与迁移执行器：迁移与服务共用一套依赖，避免版本漂移
RUN cargo build --release --locked --bin b2b-app --bin b2b-migrate

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --system --uid 10001 --create-home b2b
USER b2b
WORKDIR /home/b2b

COPY --from=builder /src/target/release/b2b-app /usr/local/bin/b2b-app
COPY --from=builder /src/target/release/b2b-migrate /usr/local/bin/b2b-migrate
# 迁移文件随镜像发布：部署时容器内直接跑 b2b-migrate，不再经 initdb 双路径建表
COPY --from=builder /src/migrations /opt/b2b/migrations
ENV MIGRATIONS_DIR=/opt/b2b/migrations

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/b2b-app"]
