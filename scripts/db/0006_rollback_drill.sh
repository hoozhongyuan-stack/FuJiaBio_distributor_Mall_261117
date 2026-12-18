#!/bin/sh
# =============================================================================
# 0006 回滚演练（M3-01）
#
# 0006 没有 down 迁移：回滚 = **恢复执行前快照**，不是手写反向 DDL。
# 本脚本在一次性演练库上把「快照回滚」这条路真的走一遍，证明它可行且可重复：
#
#   1) 只迁到 0005（模拟 M2 已合并基线）
#   2) pg_dump 快照 = 回滚点
#   3) 应用 0006 并跑结构断言 + 升级路径断言
#   4) 二次执行必须全部跳过（幂等）
#   5) 删库 → pg_restore 快照（回到 0005）
#   6) 回滚后校验：版本=5 且 0006 的对象必须一起消失
#   7) 再次升级 0006 并断言（回滚后可重放，不留半迁移状态）
#
# 用法（仅本地 / 手动触发；CI 不自动跑，避免拖长门禁）：
#   ADMIN_DATABASE_URL='postgres://b2b_migrator:***@127.0.0.1:5432/postgres' \
#   DRILL_DB=b2b_drill_0006 \
#   sh scripts/db/0006_rollback_drill.sh
#
# 前提：
#   - `cargo build --bin b2b-migrate` 已产出 B2B_MIGRATE_BIN（默认 ./target/debug/b2b-migrate）；
#   - ADMIN_DATABASE_URL 指向**维护库**（如 postgres），账号需能建/删库；
#   - 演练库名由 DRILL_DB 决定，脚本会先 DROP 同名库，**不得指向业务库**。
# =============================================================================
set -eu

: "${ADMIN_DATABASE_URL:?需要 ADMIN_DATABASE_URL（维护库连接，用于建/删演练库）}"
DRILL_DB=${DRILL_DB:-b2b_drill_0006}
BIN=${B2B_MIGRATE_BIN:-./target/debug/b2b-migrate}

case "$DRILL_DB" in
  *prod*|*b2b_dev*|*b2b_ci*)
    echo "拒绝在疑似业务库名上演练：$DRILL_DB" >&2
    exit 1
    ;;
esac

[ -x "$BIN" ] || { echo "找不到迁移执行器：$BIN（先 cargo build --bin b2b-migrate）" >&2; exit 1; }

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# 演练库连接：默认沿用 ADMIN 连接串的账号；生产同款演练可传 DRILL_DATABASE_URL
# 指向 b2b_migrator（执行器会 SET ROLE，账号权限与线上一致）。
DB_URL=${DRILL_DATABASE_URL:-${ADMIN_DATABASE_URL%/*}/$DRILL_DB}
step() { printf '\n== %s\n' "$1"; }

psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "DROP DATABASE IF EXISTS \"$DRILL_DB\""
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "CREATE DATABASE \"$DRILL_DB\""
# 迁移角色需要建对象权限（与 deploy/postgres/10_bootstrap_roles.sh 等价的最小集合；
# 角色本身必须已在集群内存在，否则这里会直接报错而不是留下半迁移状态）。
# 授权必须以库属主身份执行，否则 public schema 上没有 GRANT OPTION。
ADMIN_DRILL_URL="${ADMIN_DATABASE_URL%/*}/$DRILL_DB"
psql "$ADMIN_DRILL_URL" -v ON_ERROR_STOP=1 -q \
  -c "GRANT USAGE, CREATE ON SCHEMA public TO b2b_migrator"
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q \
  -c "GRANT b2b_app TO b2b_migrator WITH ADMIN OPTION"

step "1/7 迁移到 0005（M2 基线）"
mkdir -p "$WORK/m5"
cp migrations/000[1-5]_*.sql "$WORK/m5/"
MIGRATIONS_DIR="$WORK/m5" DATABASE_URL="$DB_URL" "$BIN"

step "2/7 快照（回滚点）"
pg_dump --format=custom --create --file="$WORK/before.dump" "$DB_URL"

step "3/7 应用 0006"
DATABASE_URL="$DB_URL" "$BIN"

step "4/7 断言：结构（六项）+ 升级路径"
psql "$DB_URL" -v ON_ERROR_STOP=1 -q -f migrations/verify/0006_fulfillment_assert.sql >/dev/null
psql "$DB_URL" -v ON_ERROR_STOP=1 -q -f migrations/verify/0006_upgrade_assert.sql >/dev/null

step "5/7 幂等：二次执行必须全部跳过"
out=$(DATABASE_URL="$DB_URL" "$BIN")
printf '%s\n' "$out"
printf '%s\n' "$out" | grep -q '执行 \[\]' || { echo "FAIL：二次执行不是全部跳过" >&2; exit 1; }

step "6/7 回滚 = 恢复快照（无 down 迁移）"
psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "DROP DATABASE \"$DRILL_DB\""
# 保留属主与授权（不加 --no-owner/--no-privileges）：恢复后 b2b_migrator 仍是对象属主，
# 与应用/迁移账号的实际权限一致，否则 schema_migrations 会因缺 SELECT 而读不了。
pg_restore --create --clean --if-exists --dbname="$ADMIN_DATABASE_URL" "$WORK/before.dump" >/dev/null
version=$(psql "$DB_URL" -tAc "SELECT max(version) FROM schema_migrations")
[ "$version" = "5" ] || { echo "FAIL：回滚后版本应为 5，实际 $version" >&2; exit 1; }
removed=$(psql "$DB_URL" -tAc "SELECT to_regclass('public.ux_return_inbounds_rejected') IS NULL")
[ "$removed" = "t" ] || { echo "FAIL：回滚后 0006 索引仍在" >&2; exit 1; }

step "7/7 再次升级并断言（可重复）"
DATABASE_URL="$DB_URL" "$BIN"
psql "$DB_URL" -v ON_ERROR_STOP=1 -q -f migrations/verify/0006_upgrade_assert.sql >/dev/null

psql "$ADMIN_DATABASE_URL" -v ON_ERROR_STOP=1 -q -c "DROP DATABASE \"$DRILL_DB\""

printf '\nDRILL PASSED：0005 起点 → 0006 → 快照回滚 → 再升级，三条路径均干净\n'
