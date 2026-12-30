# 后端镜像：多阶段构建，运行镜像不含工具链。
# 构建使用 SQLX_OFFLINE=true + 仓库内的 .sqlx/ 元数据，CI 与发布都不需要连数据库。

# 固定 tag：与 rust-toolchain.toml 的 1.85.0 完全一致，避免工具链漂移（S9）
FROM rust:1.85.0-slim-bookworm AS builder
WORKDIR /src

RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

# 清单不变时复用第三方依赖。普通镜像层可由 CI 的 mode=max 跨运行器缓存。
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/core/Cargo.toml crates/core/
COPY crates/modules/Cargo.toml crates/modules/
COPY crates/workflows/Cargo.toml crates/workflows/
COPY crates/adapters/Cargo.toml crates/adapters/
COPY crates/app/Cargo.toml crates/app/
ENV SQLX_OFFLINE=true
# 两次构建目标一致，确保 thin LTO 依赖可复用。清除全部占位产物后才能缓存。
RUN set -eu; \
    for dir in crates/*; do mkdir -p "$dir/src"; : > "$dir/src/lib.rs"; done; \
    mkdir -p crates/app/src/bin; \
    echo 'fn main() {}' > crates/app/src/main.rs; \
    cp crates/app/src/main.rs crates/app/src/bin/migrate.rs; \
    cargo build --release --locked --bin b2b-app --bin b2b-migrate; \
    cargo clean --release -p b2b-core -p b2b-modules -p b2b-workflows -p b2b-adapters -p b2b-app; \
    test ! -e target/release/b2b-app; \
    test ! -e target/release/b2b-migrate; \
    rm -r crates

COPY crates ./crates
COPY .sqlx ./.sqlx
# 使用真实源码和离线元数据编译两个发布程序。
RUN cargo build --release --locked --bin b2b-app --bin b2b-migrate
# 迁移文件在运行时读取，单独更新 SQL 无需重编译。
COPY migrations ./migrations

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --system --uid 10001 --create-home b2b
# 预建持久化存储根目录并交给 uid 10001：附件、导出与素材共用 FILE_STORAGE_DIR 下的子目录，
# 命名卷首次挂载会继承镜像内目录属主，避免 root 属主导致运行用户写入失败（EACCES）。
RUN mkdir -p /var/lib/b2b/attachments \
    && chown -R 10001:10001 /var/lib/b2b \
    && chmod 0755 /var/lib/b2b /var/lib/b2b/attachments
USER b2b
WORKDIR /home/b2b

COPY --from=builder /src/target/release/b2b-app /usr/local/bin/b2b-app
COPY --from=builder /src/target/release/b2b-migrate /usr/local/bin/b2b-migrate
# 迁移文件随镜像发布：部署时容器内直接跑 b2b-migrate，不再经 initdb 双路径建表
COPY --from=builder /src/migrations /opt/b2b/migrations
ENV MIGRATIONS_DIR=/opt/b2b/migrations

EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/b2b-app"]
