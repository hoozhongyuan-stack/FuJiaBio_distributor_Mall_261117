#!/bin/sh
# =============================================================================
# 0009 回滚演练（M4-01）
#
# 0009 没有 down 迁移：回滚 = **恢复执行前快照**，不是手写反向 DDL。
# 本脚本在一次性演练库上把「快照回滚」这条路真的走一遍，证明它可行且可重复：
#
#   1) 只迁到 0008（模拟 M3 收口基线）
#   2) 落兼容核对种子：staff 发起的售后行 AS0009UP + M3-09 待办退款行 TK0009UP
#   3) pg_dump 快照 = 回滚点（不带 --create）
#   4) 应用 0009 并跑结构断言 + 升级断言 + 兼容核对
#   5) 二次执行必须全部跳过（幂等）
#   6) 回滚：显式 DROP/CREATE 演练库 → pg_restore --dbname="$DB_URL" 恢复快照，并校验版本=8、0009 对象消失、种子保留
#   7) 再次升级 0009 并断言（回滚后可重放，渠道回填与待办退款兼容仍成立）
#   8) 清理演练库
#
# 用法（仅本地 / 手动触发；CI 不自动跑，避免拖长门禁）：
#   ADMIN_DATABASE_URL='postgres://b2b_migrator:***@127.0.0.1:5432/postgres' \
#   DRILL_DB=b2b_drill_0009 \
#   DRILL_CONFIRM=1 \
#   sh scripts/db/0009_rollback_drill.sh
#
# 前提与守卫：
#   - `cargo build --bin b2b-migrate` 已产出 B2B_MIGRATE_BIN（默认 ./target/debug/b2b-migrate）；
#   - ADMIN_DATABASE_URL 指向**维护库**（如 postgres），账号需能建/删库；
#   - 演练库名由 DRILL_DB 决定（必须匹配 b2b_drill*，且不得含 prod/dev/ci/business）；
#   - DRILL_DATABASE_URL 可选，但其连接串库名必须与 DRILL_DB 完全一致；
#   - 必须显式设置 DRILL_CONFIRM=1；任何校验失败都发生在建/删/恢复之前。
# =============================================================================
set -eu

: "${ADMIN_DATABASE_URL:?需要 ADMIN_DATABASE_URL（维护库连接，用于建/删演练库）}"
DRILL_DB=${DRILL_DB:-b2b_drill_0009}
BIN=${B2B_MIGRATE_BIN:-./target/debug/b2b-migrate}
DB_URL=${DRILL_DATABASE_URL:-${ADMIN_DATABASE_URL%/*}/$DRILL_DB}

db_name_from_url() {
  url=$1
  case "$url" in
    *://*) ;;
    *) return 1 ;;
  esac
  rest=${url#*://}
  case "$rest" in
    */*) path=${rest#*/} ;;
    *) path='' ;;
  esac
  path=${path%%\?*}
  path=${path%%/*}
  printf '%s' "$path"
}

validate_drill_db_name() {
  name=$1
  case "$name" in
    '')
      echo "拒绝：演练库名为空" >&2
      exit 1
      ;;
    b2b_drill*) ;;
    *)
      echo "拒绝：演练库名必须匹配 b2b_drill*，实际：$name" >&2
      exit 1
      ;;
  esac
  case "$name" in
    *prod*|*b2b_dev*|*b2b_ci*|*business*)
      echo "拒绝在疑似业务库名上演练：$name" >&2
      exit 1
      ;;
  esac
}

validate_drill_db_name "$DRILL_DB"
URL_DB=$(db_name_from_url "$DB_URL") || {
  echo "拒绝：连接串不是 postgresql:// URL，无法校验库名" >&2
  exit 1
}
[ -n "$URL_DB" ] || { echo "拒绝：连接串未包含库名：$DB_URL" >&2; exit 1; }
[ "$URL_DB" = "$DRILL_DB" ] || {
  echo "拒绝：连接串库名（$URL_DB）与 DRILL_DB（$DRILL_DB）不一致" >&2
  exit 1
}
validate_drill_db_name "$URL_DB"
[ "${DRILL_CONFIRM:-}" = "1" ] || {
  echo "拒绝：需显式设置 DRILL_CONFIRM=1 确认在一次性演练库上执行" >&2
  exit 1
}

[ -x "$BIN" ] || { echo "找不到迁移执行器：$BIN（先 cargo build --bin b2b-migrate）" >&2; exit 1; }

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
step() { printf '\n== %s\n' "$1"; }

psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "DROP DATABASE IF EXISTS \"$DRILL_DB\""
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "CREATE DATABASE \"$DRILL_DB\""
ADMIN_DRILL_URL="${ADMIN_DATABASE_URL%/*}/$DRILL_DB"
psql "$ADMIN_DRILL_URL" -v ON_ERROR_STOP=1 -q \
  -c "GRANT USAGE, CREATE ON SCHEMA public TO b2b_migrator"
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q \
  -c "GRANT b2b_app TO b2b_migrator WITH ADMIN OPTION"

step "1/8 迁移到 0008（M3 基线）"
mkdir -p "$WORK/m8"
for f in migrations/000[1-8]_*.sql; do
  cp "$f" "$WORK/m8/"
done
MIGRATIONS_DIR="$WORK/m8" DATABASE_URL="$DB_URL" "$BIN"

step "2/8 落兼容核对种子（staff 售后行 + M3-09 待办退款行）"
psql "$DB_URL" -v ON_ERROR_STOP=1 -q <<'SQL'
INSERT INTO users (openid) VALUES ('o_drill_0009');
INSERT INTO identities (user_id, kind, code)
SELECT id, 'customer', 'KH0009DR' FROM users WHERE openid = 'o_drill_0009';
INSERT INTO customer_levels (name) VALUES ('0009演练等级');
INSERT INTO customers (identity_id, level_id, company_name, contact_name, phone, status)
SELECT i.id, l.id, '0009演练公司', '演练', '13900000999', 'approved'
FROM identities i CROSS JOIN customer_levels l
WHERE i.code = 'KH0009DR' AND l.name = '0009演练等级';
INSERT INTO warehouses (code, name) VALUES ('W0009DR', '0009演练仓');
INSERT INTO quotes (customer_id, channel, warehouse_id, goods_amount_cent, payable_cent, expires_at)
SELECT c.id, 'self', w.id, 100, 100, now() + interval '30 minutes'
FROM customers c CROSS JOIN warehouses w
WHERE c.company_name = '0009演练公司' AND w.code = 'W0009DR';
INSERT INTO orders (order_no, quote_id, customer_id, placed_by_user_id, channel, warehouse_id,
                    payment_method, status, goods_amount_cent, payable_cent,
                    receiver, receiver_phone, receiver_address)
SELECT 'XS0009DR', q.id, q.customer_id, u.id, 'self', q.warehouse_id, 'cod', 'completed',
       100, 100, '演练', '13900000999', '演练地址'
FROM quotes q
JOIN customers c ON c.id = q.customer_id
JOIN users u ON u.openid = 'o_drill_0009'
WHERE c.company_name = '0009演练公司'
  AND q.warehouse_id = (SELECT id FROM warehouses WHERE code = 'W0009DR');
INSERT INTO after_sales (after_sale_no, order_id, customer_id, kind, status, initiated_by, reason)
SELECT 'AS0009UP', o.id, o.customer_id, 'refund_only', 'pending_review', 'staff', '升级回填测试'
FROM orders o WHERE o.order_no = 'XS0009DR';
INSERT INTO refunds (refund_no, order_id, after_sale_id, amount_cent, channel, status, out_refund_no)
SELECT 'TK0009UP', o.id, NULL, 100, 'wechat', 'pending', 'OR0009UP'
FROM orders o WHERE o.order_no = 'XS0009DR';
SQL

step "3/8 快照（回滚点，不带 --create）"
pg_dump --format=custom --file="$WORK/before.dump" "$DB_URL"

mkdir -p "$WORK/m9"
for f in migrations/000[1-9]_*.sql; do
  cp "$f" "$WORK/m9/"
done

step "4/8 应用 0009 并断言（结构 / 升级 / 兼容）"
MIGRATIONS_DIR="$WORK/m9" DATABASE_URL="$DB_URL" "$BIN"
psql "$DB_URL" -v ON_ERROR_STOP=1 -q -f migrations/verify/0009_after_sales_refund_assert.sql >/dev/null
psql "$DB_URL" -v ON_ERROR_STOP=1 -q -f migrations/verify/0009_upgrade_assert.sql >/dev/null
psql "$DB_URL" -v ON_ERROR_STOP=1 -q -f migrations/verify/0009_compat_check.sql >/dev/null

step "5/8 幂等：二次执行必须全部跳过"
out=$(MIGRATIONS_DIR="$WORK/m9" DATABASE_URL="$DB_URL" "$BIN")
printf '%s\n' "$out"
printf '%s\n' "$out" | grep -q '执行 \[\]' || { echo "FAIL：二次执行不是全部跳过" >&2; exit 1; }

step "6/8 回滚 = 恢复快照（无 down 迁移）"
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "DROP DATABASE \"$DRILL_DB\""
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "CREATE DATABASE \"$DRILL_DB\""
psql "$ADMIN_DRILL_URL" -v ON_ERROR_STOP=1 -q \
  -c "GRANT USAGE, CREATE ON SCHEMA public TO b2b_migrator"
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q \
  -c "GRANT b2b_app TO b2b_migrator WITH ADMIN OPTION"
# 显式 --dbname 指向已建好的演练库（不再用 dump 头 --create 隐式建库）；
# 保留属主与授权（不加 --no-owner/--no-privileges），与应用/迁移账号的实际权限一致，
# 否则 schema_migrations 会因缺 SELECT 而读不了。
pg_restore --clean --if-exists --dbname="$DB_URL" "$WORK/before.dump" >/dev/null
version=$(psql "$DB_URL" -tAc "SELECT max(version) FROM schema_migrations")
[ "$version" = "8" ] || { echo "FAIL：回滚后版本应为 8，实际 $version" >&2; exit 1; }
removed=$(psql "$DB_URL" -tAc "SELECT to_regclass('public.refund_notifications') IS NULL AND to_regclass('public.after_sale_status_logs') IS NULL")
[ "$removed" = "t" ] || { echo "FAIL：回滚后 0009 新表仍在" >&2; exit 1; }
has_channel=$(psql "$DB_URL" -tAc "SELECT count(*) FROM information_schema.columns WHERE table_schema='public' AND table_name='after_sales' AND column_name='initiated_channel'")
[ "$has_channel" = "0" ] || { echo "FAIL：回滚后 after_sales.initiated_channel 仍在" >&2; exit 1; }
seed=$(psql "$DB_URL" -tAc "SELECT count(*) FROM after_sales WHERE after_sale_no='AS0009UP'")
[ "$seed" = "1" ] || { echo "FAIL：回滚后种子售后行丢失" >&2; exit 1; }

step "7/8 再次升级并断言（可重复）"
MIGRATIONS_DIR="$WORK/m9" DATABASE_URL="$DB_URL" "$BIN"
psql "$DB_URL" -v ON_ERROR_STOP=1 -q -f migrations/verify/0009_upgrade_assert.sql >/dev/null
psql "$DB_URL" -v ON_ERROR_STOP=1 -q -f migrations/verify/0009_compat_check.sql >/dev/null
backfill=$(psql "$DB_URL" -tAc "SELECT initiated_channel || '|' || status || '|' || reason FROM after_sales WHERE after_sale_no='AS0009UP'")
[ "$backfill" = "admin|pending_review|升级回填测试" ] || { echo "FAIL：回填结果不符：$backfill" >&2; exit 1; }

step "8/8 清理演练库"
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "DROP DATABASE \"$DRILL_DB\""

printf '\nDRILL PASSED：0008 起点 → 0009 → 快照回滚 → 再升级，三条路径均干净\n'
