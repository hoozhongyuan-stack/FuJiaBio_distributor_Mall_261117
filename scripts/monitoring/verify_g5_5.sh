#!/usr/bin/env bash
# G5-5 监控与告警可复现验证脚本。
#
# 1) 离线：对 8 个场景（outbox 积压/失败、通知网关错误、导出失败/超时、归档失败/回收、
#    报表重算失败/停更、403 峰值、健康/schema 异常）求值告警规则，断言触发集合。
# 2) 可选：设置 B2B_TEST_DATABASE_URL 时运行真库集成测试（制造场景并断言 /metrics）。
# 3) 可选：设置 B2B_BASE_URL 时抓取真实 /metrics 并用同一套规则求值。
# 4) 可选：若本机存在 promtool，则执行 promtool check rules。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

echo "== 1. 离线告警规则场景验证 =="
node scripts/monitoring/verify_alert_rules.mjs

if command -v promtool >/dev/null 2>&1; then
  echo "== 2. promtool check rules =="
  promtool check rules monitoring/prometheus/rules/g5-5.yml
else
  echo "== 2. promtool 未安装：跳过 promtool check rules（已由离线求值器覆盖阈值触发） =="
fi

if [[ -n "${B2B_TEST_DATABASE_URL:-}" ]]; then
  echo "== 3. 真库集成测试（制造场景 -> /metrics） =="
  cargo test -p b2b-app --test g5_5_monitoring -- --include-ignored --nocapture
else
  echo "== 3. 未设置 B2B_TEST_DATABASE_URL：跳过真库集成测试 =="
  echo "   本地复现：B2B_TEST_DATABASE_URL='postgres://...' bash scripts/monitoring/verify_g5_5.sh"
fi

if [[ -n "${B2B_BASE_URL:-}" ]]; then
  echo "== 4. 抓取 ${B2B_BASE_URL}/metrics 并求值 =="
  tmpfile="$(mktemp)"
  trap 'rm -f "$tmpfile"' EXIT
  curl -fsS "${B2B_BASE_URL}/metrics" -o "$tmpfile"
  grep -q '^b2b_health_ready ' "$tmpfile" || { echo "缺少 b2b_health_ready"; exit 1; }
  grep -q '^b2b_outbox_events{' "$tmpfile" || { echo "缺少 b2b_outbox_events"; exit 1; }
  node scripts/monitoring/verify_alert_rules.mjs --prom-file "$tmpfile"
else
  echo "== 4. 未设置 B2B_BASE_URL：跳过真实 /metrics 抓取 =="
fi
