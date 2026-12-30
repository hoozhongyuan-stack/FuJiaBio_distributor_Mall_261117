#!/usr/bin/env bash
# 在已完成正常构建的同一 buildx 实例上复测。只修改临时副本，不推送镜像。
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp -a Cargo.toml Cargo.lock rust-toolchain.toml .dockerignore crates .sqlx migrations "$work/"
sed -i 's/配置错误：/image-cache-probe: /' "$work/crates/app/src/main.rs"
grep -q 'image-cache-probe:' "$work/crates/app/src/main.rs"

tag="b2b/app:probe-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT"
SECONDS=0
docker buildx build --progress=plain --load -f deploy/Dockerfile -t "$tag" "$work" \
    2>&1 | tee "$work/build.log"
echo "Source-only rebuild: $SECONDS seconds"
# 只允许工作区包重新编译，并验证编译结果确实包含新源码。
grep -q 'Compiling b2b-app ' "$work/build.log"
if grep 'Compiling ' "$work/build.log" | grep -v 'Compiling b2b-'; then
    echo '::error::third-party dependencies recompiled'
    exit 1
fi
status=0
docker run --rm --network none -e APP_BIND=invalid "$tag" >"$work/probe.log" 2>&1 || status=$?
test "$status" = 1
grep -q 'image-cache-probe:' "$work/probe.log"
