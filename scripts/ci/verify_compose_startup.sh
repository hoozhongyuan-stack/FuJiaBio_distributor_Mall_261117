#!/usr/bin/env bash
# =============================================================================
# 首发生产启动 compose 配置断言 + 隔离冒烟（不触碰默认 b2b 项目卷、不占公网端口）
#
# 用法：
#   bash scripts/ci/verify_compose_startup.sh --config-only   # 仅 docker compose config 断言（无需 docker daemon）
#   bash scripts/ci/verify_compose_startup.sh                 # config 断言 + 隔离运行冒烟（需已构建 b2b/app:ci）
#
# 隔离冒烟可选环境变量：
#   SMOKE_APP_IMAGE  被测应用镜像名，默认 b2b/app:ci（CI docker job 预构建并 load 的镜像）
# =============================================================================
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
COMPOSE_FILE="$REPO_ROOT/deploy/docker-compose.yml"
ENV_EXAMPLE="$REPO_ROOT/deploy/.env.example"
DOCKERFILE="$REPO_ROOT/deploy/Dockerfile"
SMOKE_APP_IMAGE="${SMOKE_APP_IMAGE:-b2b/app:ci}"

MODE="full"
if [ "${1:-}" = "--config-only" ]; then
  MODE="config-only"
elif [ "${1:-}" != "" ]; then
  echo "未知参数：$1（仅支持 --config-only）" >&2
  exit 2
fi

if docker compose version >/dev/null 2>&1; then
  DC=(docker compose)
elif command -v docker-compose >/dev/null 2>&1; then
  DC=(docker-compose)
else
  echo "FAIL 未找到 docker compose / docker-compose" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d)"
PROJECT=""
cleanup() {
  local code=$?
  if [ -n "$PROJECT" ] && docker info >/dev/null 2>&1; then
    if [ "$code" -ne 0 ]; then
      echo "---- 隔离冒烟失败：容器状态 ----" >&2
      "${DC[@]}" -p "$PROJECT" --env-file "$TMP_DIR/.env" -f "$COMPOSE_FILE" ps -a >&2 || true
      echo "---- 隔离冒烟失败：postgres 日志尾部 ----" >&2
      "${DC[@]}" -p "$PROJECT" --env-file "$TMP_DIR/.env" -f "$COMPOSE_FILE" logs --tail=80 postgres >&2 || true
      echo "---- 隔离冒烟失败：app 日志尾部 ----" >&2
      "${DC[@]}" -p "$PROJECT" --env-file "$TMP_DIR/.env" -f "$COMPOSE_FILE" logs --tail=60 app >&2 || true
      echo "---- 隔离冒烟失败：migrate 日志尾部 ----" >&2
      "${DC[@]}" -p "$PROJECT" --env-file "$TMP_DIR/.env" -f "$COMPOSE_FILE" logs --tail=60 migrate >&2 || true
    fi
    "${DC[@]}" -p "$PROJECT" --env-file "$TMP_DIR/.env" -f "$COMPOSE_FILE" down -v --remove-orphans >/dev/null 2>&1 || true
  fi
  rm -rf "$TMP_DIR"
  exit "$code"
}
trap cleanup EXIT

assert_contains() {
  local text="$1" pattern="$2" label="$3"
  if ! printf '%s\n' "$text" | grep -Eq "$pattern"; then
    echo "FAIL [$label] 未匹配 $pattern" >&2
    printf '%s\n' "$text" | sed -n '/environment:/,/healthcheck:/p' >&2
    exit 1
  fi
}

# -----------------------------------------------------------------------------
# 1. compose config 静态断言（默认 .env.example 渲染 + 覆盖透传 + 缺省安全默认）
# -----------------------------------------------------------------------------
base_rendered="$("${DC[@]}" --env-file "$ENV_EXAMPLE" -f "$COMPOSE_FILE" config)"
assert_contains "$base_rendered" 'APP_ENV: production' "默认 APP_ENV 必须 production"
assert_contains "$base_rendered" 'METRICS_BIND_ADDR: 127\.0\.0\.1:9090' "metrics 默认回环监听（与 CI 原断言一致）"
assert_contains "$base_rendered" 'PAYMENT_GATEWAY: disabled' "在线支付默认关闭 disabled（不是 local）"
assert_contains "$base_rendered" 'PAYMENT_OUTBOUND_BREAKER: "?off"?' "PAYMENT_OUTBOUND_BREAKER 默认 off"
assert_contains "$base_rendered" 'SETTINGS_WRITE_FENCE: "?off"?' "SETTINGS_WRITE_FENCE 默认 off"
assert_contains "$base_rendered" 'B2B_TRUST_GATEWAY_REQUEST_ID: "?0"?' "默认不盲信客户端 X-Request-Id"
assert_contains "$base_rendered" 'PUBLIC_BASE_URL: https://[^[:space:]]+' "PUBLIC_BASE_URL 必须透传为非空 https origin"
assert_contains "$base_rendered" 'IDEMPOTENCY_HMAC_KEY: [^[:space:]]+' "IDEMPOTENCY_HMAC_KEY 必须透传且非空"
assert_contains "$base_rendered" 'FILE_STORAGE_DIR: /var/lib/b2b/attachments' "附件/导出/素材目录挂载持久卷"
assert_contains "$base_rendered" 'target: /var/lib/b2b/attachments' "命名卷挂载到附件目录"
assert_contains "$base_rendered" 'target: /var/lib/postgresql$' "PG 18 数据卷必须挂在 /var/lib/postgresql（防 PG18 拒绝旧挂载点）"
if printf '%s\n' "$base_rendered" | grep -Eq 'target: /var/lib/postgresql/data$'; then
  echo "FAIL pgdata 不得挂在旧路径 /var/lib/postgresql/data（postgres:18 会拒绝启动）" >&2
  exit 1
fi

# 占位 HMAC 键长度守卫（生产要求 ≥32 字节，避免样例误导出短键）
hmac_line="$(grep -E '^IDEMPOTENCY_HMAC_KEY=' "$ENV_EXAMPLE" | head -1)"
hmac_val="${hmac_line#IDEMPOTENCY_HMAC_KEY=}"
if [ "${#hmac_val}" -lt 32 ]; then
  echo "FAIL .env.example 的 IDEMPOTENCY_HMAC_KEY 占位长度 < 32 字节（${#hmac_val}）" >&2
  exit 1
fi

# Dockerfile：必须在 USER b2b 之前预建 /var/lib/b2b/attachments 并 chown 10001
mkdir_line="$(grep -n '/var/lib/b2b/attachments' "$DOCKERFILE" | head -1 | cut -d: -f1)"
chown_line="$(grep -n 'chown.*10001' "$DOCKERFILE" | head -1 | cut -d: -f1)"
user_line="$(grep -n '^USER b2b' "$DOCKERFILE" | head -1 | cut -d: -f1)"
if [ -z "$mkdir_line" ] || [ -z "$chown_line" ] || [ -z "$user_line" ] \
  || [ "$mkdir_line" -ge "$user_line" ] || [ "$chown_line" -ge "$user_line" ]; then
  echo "FAIL Dockerfile 未在 USER b2b 之前预建 /var/lib/b2b/attachments 并 chown 10001" >&2
  exit 1
fi

# 显式覆盖透传验证（验证 compose 真的把宿主/部署变量传到 app 容器，而非漏传）
cp "$ENV_EXAMPLE" "$TMP_DIR/override.env"
cat >> "$TMP_DIR/override.env" <<'EOF'
PUBLIC_BASE_URL=https://override-shop.example.test
IDEMPOTENCY_HMAC_KEY=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
IDEMPOTENCY_HMAC_OLD_KEYS=fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210
METRICS_BIND_ADDR=0.0.0.0:9090
SETTINGS_WRITE_FENCE=rolling
PAYMENT_OUTBOUND_BREAKER=on
B2B_TRUST_GATEWAY_REQUEST_ID=1
PAYMENT_MCH_ID=1900000109
PAYMENT_APP_ID=wx0123456789abcdef
PAYMENT_NOTIFY_URL=https://override-shop.example.test/api/v1/callbacks/wechatpay/order
PAYMENT_REFUND_NOTIFY_URL=https://override-shop.example.test/api/v1/callbacks/wechatpay/refund
EOF
override_rendered="$("${DC[@]}" --env-file "$TMP_DIR/override.env" -f "$COMPOSE_FILE" config)"
assert_contains "$override_rendered" 'PUBLIC_BASE_URL: https://override-shop\.example\.test' "PUBLIC_BASE_URL 覆盖透传"
assert_contains "$override_rendered" 'IDEMPOTENCY_HMAC_KEY: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef' "IDEMPOTENCY_HMAC_KEY 覆盖透传"
assert_contains "$override_rendered" 'IDEMPOTENCY_HMAC_OLD_KEYS: fedcba9876543210' "IDEMPOTENCY_HMAC_OLD_KEYS 覆盖透传"
assert_contains "$override_rendered" 'METRICS_BIND_ADDR: 0\.0\.0\.0:9090' "METRICS_BIND_ADDR 覆盖透传"
assert_contains "$override_rendered" 'SETTINGS_WRITE_FENCE: "?rolling"?' "SETTINGS_WRITE_FENCE 覆盖透传"
assert_contains "$override_rendered" 'PAYMENT_OUTBOUND_BREAKER: "?on"?' "PAYMENT_OUTBOUND_BREAKER 覆盖透传"
assert_contains "$override_rendered" 'B2B_TRUST_GATEWAY_REQUEST_ID: "?1"?' "B2B_TRUST_GATEWAY_REQUEST_ID 覆盖透传"
assert_contains "$override_rendered" 'PAYMENT_MCH_ID: "?1900000109"?' "PAYMENT_MCH_ID 透传（在线支付仍 disabled）"
assert_contains "$override_rendered" 'PAYMENT_NOTIFY_URL: https://override-shop\.example\.test' "PAYMENT_NOTIFY_URL 透传"
assert_contains "$override_rendered" 'PAYMENT_REFUND_NOTIFY_URL: https://override-shop\.example\.test' "PAYMENT_REFUND_NOTIFY_URL 透传"
assert_contains "$override_rendered" 'PAYMENT_GATEWAY: disabled' "未改 PAYMENT_GATEWAY 时即使填其他支付键仍保持 disabled"

# 缺省安全默认验证：即便 .env 完全未写 PAYMENT_GATEWAY / BREAKER / FENCE / METRICS_BIND_ADDR，也回落安全默认
grep -Ev '^(PAYMENT_GATEWAY|PAYMENT_OUTBOUND_BREAKER|SETTINGS_WRITE_FENCE|METRICS_BIND_ADDR)=' \
  "$ENV_EXAMPLE" > "$TMP_DIR/minimal.env"
minimal_rendered="$("${DC[@]}" --env-file "$TMP_DIR/minimal.env" -f "$COMPOSE_FILE" config)"
assert_contains "$minimal_rendered" 'PAYMENT_GATEWAY: disabled' "缺省时 PAYMENT_GATEWAY 必须回落 disabled"
assert_contains "$minimal_rendered" 'PAYMENT_OUTBOUND_BREAKER: "?off"?' "缺省时 PAYMENT_OUTBOUND_BREAKER 回落 off"
assert_contains "$minimal_rendered" 'SETTINGS_WRITE_FENCE: "?off"?' "缺省时 SETTINGS_WRITE_FENCE 回落 off"
assert_contains "$minimal_rendered" 'METRICS_BIND_ADDR: 127\.0\.0\.1:9090' "缺省时 METRICS_BIND_ADDR 回落回环"

echo "OK compose config 断言全部通过（默认/覆盖/缺省安全默认 + Dockerfile 目录属主静态断言）"

if [ "$MODE" = "config-only" ]; then
  exit 0
fi

# -----------------------------------------------------------------------------
# 2. 隔离运行冒烟：独立 project（独立卷/网络）、不启动 nginx、不映射任何宿主机端口
# -----------------------------------------------------------------------------
docker info >/dev/null 2>&1 || { echo "FAIL 完整冒烟需要可用的 Docker daemon" >&2; exit 1; }
if ! docker image inspect "$SMOKE_APP_IMAGE" >/dev/null 2>&1; then
  echo "FAIL 未找到被测镜像 $SMOKE_APP_IMAGE（请先 docker build -f deploy/Dockerfile -t $SMOKE_APP_IMAGE .）" >&2
  exit 1
fi
# compose 内 app/migrate 的 image 字段为 b2b/app:0.1.0；打本地别名并配合 --no-build，确保跑的是被测镜像。
if [ "$SMOKE_APP_IMAGE" != "b2b/app:0.1.0" ]; then
  docker tag "$SMOKE_APP_IMAGE" "b2b/app:0.1.0"
fi

PROJECT="b2b-smoke-$(date +%s)-$$"
cat > "$TMP_DIR/.env" <<EOF
POSTGRES_DB=b2b_smoke
POSTGRES_USER=b2b
POSTGRES_PASSWORD=$(openssl rand -hex 24)
B2B_LOGIN_PASSWORD=$(openssl rand -hex 24)
B2B_MIGRATOR_PASSWORD=$(openssl rand -hex 24)
HTTP_PORT=18080
APP_SECRETS_MASTER_KEY=$(openssl rand -base64 32 | tr -d '\n')
PUBLIC_BASE_URL=https://smoke-startup.invalid
IDEMPOTENCY_HMAC_KEY=$(openssl rand -hex 32)
PAYMENT_GATEWAY=disabled
EOF

echo "OK 启动隔离 compose 项目 $PROJECT（仅 postgres / migrate / app，独立卷）"
"${DC[@]}" -p "$PROJECT" --env-file "$TMP_DIR/.env" -f "$COMPOSE_FILE" \
  up -d --no-build postgres migrate app

migrate_cid="$("${DC[@]}" -p "$PROJECT" --env-file "$TMP_DIR/.env" -f "$COMPOSE_FILE" ps -aq migrate)"
app_cid="$("${DC[@]}" -p "$PROJECT" --env-file "$TMP_DIR/.env" -f "$COMPOSE_FILE" ps -aq app)"
if [ -z "$migrate_cid" ] || [ -z "$app_cid" ]; then
  echo "FAIL 未找到 migrate 或 app 容器 ID" >&2
  exit 1
fi

migrate_exit="$(docker inspect -f '{{.State.ExitCode}}' "$migrate_cid")"
if [ "$migrate_exit" != "0" ]; then
  echo "FAIL migrate 容器退出码非 0：$migrate_exit" >&2
  exit 1
fi

app_ip="$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$app_cid")"
if [ -z "$app_ip" ]; then
  echo "FAIL 未获取到 app 容器内网 IP" >&2
  exit 1
fi

# 健康检查：/health/live 与 /health/ready 均须 200（ready 会校验数据库连通与凭据密钥装配）
ready_ok=0
for _ in $(seq 1 60); do
  if curl -fsS "http://$app_ip:8080/health/live" >/dev/null 2>&1 \
    && curl -fsS "http://$app_ip:8080/health/ready" >/dev/null 2>&1; then
    ready_ok=1
    break
  fi
  sleep 1
done
if [ "$ready_ok" != "1" ]; then
  echo "FAIL /health/live 或 /health/ready 未在 60s 内就绪" >&2
  exit 1
fi

# 运行身份与附件/导出/素材目录可写（命名卷属主来自 Dockerfile 预建属主）
docker exec "$app_cid" sh -eu -c '
  [ "$(id -u)" = "10001" ] || { echo "运行 uid 不是 10001: $(id -u)"; exit 1; }
  [ -d /var/lib/b2b/attachments ] || { echo "附件目录不存在"; exit 1; }
  [ -w /var/lib/b2b/attachments ] || { echo "附件目录对 uid 10001 不可写"; exit 1; }
  test_dir=/var/lib/b2b/attachments/.startup_smoke
  mkdir -p "$test_dir/exports" "$test_dir/materials"
  echo receipt > "$test_dir/receipt.txt"
  echo csv > "$test_dir/exports/report.csv"
  echo mat > "$test_dir/materials/banner.txt"
  cat "$test_dir/exports/report.csv" >/dev/null
  rm -rf "$test_dir"
  # 校验 PID1 环境透传（只断言值匹配，不打印任何密钥值）
  env_dump="$(tr "\000" "\n" < /proc/1/environ)"
  printf "%s\n" "$env_dump" | grep -qxF "PUBLIC_BASE_URL=https://smoke-startup.invalid"
  printf "%s\n" "$env_dump" | grep -q "^IDEMPOTENCY_HMAC_KEY=.\{32,\}$"
  printf "%s\n" "$env_dump" | grep -qxF "PAYMENT_GATEWAY=disabled"
  printf "%s\n" "$env_dump" | grep -qxF "METRICS_BIND_ADDR=127.0.0.1:9090"
  printf "%s\n" "$env_dump" | grep -qxF "SETTINGS_WRITE_FENCE=off"
  printf "%s\n" "$env_dump" | grep -qxF "PAYMENT_OUTBOUND_BREAKER=off"
  # metrics 回环监听可达（但宿主机零端口映射）
  curl -fsS http://127.0.0.1:9090/metrics >/dev/null
' || { echo "FAIL app 容器内 uid/目录可写/环境透传/metrics 断言失败" >&2; exit 1; }

published_ports="$(docker inspect -f '{{json .HostConfig.PortBindings}}' "$app_cid")"
if [ "$published_ports" != "null" ] && [ "$published_ports" != "{}" ]; then
  echo "FAIL app 不应暴露任何宿主机端口映射（实际 $published_ports）" >&2
  exit 1
fi

echo "OK 隔离冒烟通过：生产 fail-closed 配置齐备启动、ready 200、uid 10001 附件/导出/素材子目录可写、metrics 仅容器内回环可达、宿主零端口映射；项目 $PROJECT 即将自动清理"
