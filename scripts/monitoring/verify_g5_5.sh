#!/usr/bin/env bash
# G5-5 监控与告警可复现验证脚本。
#
# 默认（完整验证）必须同时提供：
#   B2B_TEST_DATABASE_URL  —— 真库集成测试（制造场景并断言 /metrics）
#   B2B_BASE_URL           —— 抓取真实 /metrics 并用同一套规则求值
# 任一项缺失会显式失败（exit 2），不再静默跳过返回 0。
# 仅做离线规则场景验证时，显式传 `--offline`（输出会明确标注未验证真库/抓取）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

OFFLINE_ONLY=0
if [[ "${1:-}" == "--offline" ]]; then
  OFFLINE_ONLY=1
elif [[ -n "${1:-}" ]]; then
  echo "用法：bash scripts/monitoring/verify_g5_5.sh [--offline]" >&2
  exit 2
fi

if [[ "$OFFLINE_ONLY" == "0" ]]; then
  missing_env=()
  [[ -n "${B2B_TEST_DATABASE_URL:-}" ]] || missing_env+=("B2B_TEST_DATABASE_URL")
  [[ -n "${B2B_BASE_URL:-}" ]] || missing_env+=("B2B_BASE_URL")
  if [[ "${#missing_env[@]}" -gt 0 ]]; then
    echo "错误：完整验证缺少环境变量：${missing_env[*]}" >&2
    echo "      仅做离线规则场景验证请显式运行：bash scripts/monitoring/verify_g5_5.sh --offline" >&2
    exit 2
  fi
fi

echo "== 1. 离线告警规则场景验证 =="
node scripts/monitoring/verify_alert_rules.mjs

if command -v promtool >/dev/null 2>&1; then
  echo "== 2. promtool check rules =="
  promtool check rules monitoring/prometheus/rules/g5-5.yml
else
  echo "== 2. promtool 未安装：跳过 promtool check rules（CI rust job 已显式执行 promtool） =="
fi

if [[ "$OFFLINE_ONLY" == "1" ]]; then
  echo "== 3/4. 离线模式：已跳过真库集成测试与真实 /metrics 抓取（未验证这两项） =="
  exit 0
fi

echo "== 3. 真库集成测试（制造场景 -> /metrics） =="
cargo test -p b2b-app --test g5_5_monitoring -- --include-ignored --nocapture

echo "== 4. 抓取 ${B2B_BASE_URL}/metrics 并求值 =="
tmpfile="$(mktemp)"
trap 'rm -f "$tmpfile"' EXIT
curl -fsS "${B2B_BASE_URL%/}/metrics" -o "$tmpfile"
grep -q '^b2b_health_ready ' "$tmpfile" || { echo "缺少 b2b_health_ready" >&2; exit 1; }
grep -q '^b2b_outbox_events{' "$tmpfile" || { echo "缺少 b2b_outbox_events" >&2; exit 1; }
node scripts/monitoring/verify_alert_rules.mjs --prom-file "$tmpfile"

echo "== 完整验证通过：离线规则 + promtool（若已安装）+ 真库测试 + 真实抓取 =="
