#!/usr/bin/env bash
# =============================================================================
# EVID-03 真角色攻击矩阵 + C5-5 授权变异测试（verify 红→恢复→绿守卫）
# 用法：DATABASE_URL=<superuser连接串> bash scripts/ci/run_settings_role_attacks.sh
# =============================================================================
set -euo pipefail

DATABASE_URL="${DATABASE_URL:-postgres://postgres:ci_only_not_a_secret@localhost:5432/b2b_ci}"
export DATABASE_URL

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ATTACKS_SQL="$SCRIPT_DIR/settings_role_attacks.sql"
ASSERT_0031="$REPO_ROOT/migrations/verify/0031_settings_credentials_closure_assert.sql"
ASSERT_0032="$REPO_ROOT/migrations/verify/0032_settings_drafts_payment_identity_assert.sql"

for f in "$ATTACKS_SQL" "$ASSERT_0031" "$ASSERT_0032"; do
  if [[ ! -f "$f" ]]; then
    echo "FAIL 找不到文件：$f" >&2
    exit 1
  fi
done

echo "== 1/3 真角色攻击矩阵（SET LOCAL ROLE b2b_ro / b2b_app，末尾 ROLLBACK）=="
psql -X -v ON_ERROR_STOP=1 "$DATABASE_URL" -f "$ATTACKS_SQL"

echo "== 2/3 变异前静态 grep 守卫与终态 verify 基线变绿 =="
grep -qF -- "has_table_privilege('b2b_ro', 'app_secrets', 'SELECT') = false" "$ASSERT_0031"
grep -qF -- "has_column_privilege('b2b_app', 'app_secrets', 'cipher_text', 'UPDATE')" "$ASSERT_0031"
grep -qF -- "has_column_privilege('b2b_app', 'wechat_platform_keys', 'status', 'UPDATE')" "$ASSERT_0032"
grep -qF -- "has_table_privilege('b2b_app', 'settings_revisions', 'INSERT')" "$ASSERT_0032"
echo "OK grep 守卫：0031/0032 终态断言包含指定 ACL 检查"

psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" -f "$ASSERT_0031"
psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" -f "$ASSERT_0032"
echo "OK 变异前 0031/0032 verify 基线均为绿（退出码 0）"

ro_select_mutated=0
rev_insert_mutated=0

cleanup_mutations() {
  set +e
  if [[ "${ro_select_mutated:-0}" == "1" ]]; then
    psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" <<'SQL'
REVOKE SELECT ON app_secrets FROM b2b_ro;
SQL
    ro_select_mutated=0
  fi
  if [[ "${rev_insert_mutated:-0}" == "1" ]]; then
    psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" <<'SQL'
GRANT INSERT ON settings_revisions TO b2b_app;
SQL
    rev_insert_mutated=0
  fi
}
trap cleanup_mutations EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

expect_verify_red() {
  local label="$1" file="$2" out rc
  set +e
  out="$(psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" -f "$file" 2>&1)"
  rc=$?
  set -e
  if [[ "$rc" -eq 0 ]]; then
    echo "FAIL 变异未被拦截（期望变红但退出码为 0）：$label" >&2
    return 1
  fi
  echo "OK 变异红：$label 退出码=$rc"
  printf '%s\n' "$out" | tail -n 3
}

echo "== 3/3 授权变异测试（红 -> REVOKE/GRANT 恢复 -> 绿）=="

# (i) GRANT SELECT ON app_secrets TO b2b_ro -> 0031 变红 -> REVOKE 恢复 -> 0031 变绿
ro_select_mutated=1
psql -X -v ON_ERROR_STOP=1 "$DATABASE_URL" <<'SQL'
GRANT SELECT ON app_secrets TO b2b_ro;
SQL
expect_verify_red "(i) GRANT SELECT ON app_secrets TO b2b_ro 后 0031 变红" "$ASSERT_0031"
psql -X -v ON_ERROR_STOP=1 "$DATABASE_URL" <<'SQL'
REVOKE SELECT ON app_secrets FROM b2b_ro;
SQL
ro_select_mutated=0
psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" -f "$ASSERT_0031"
echo "OK 恢复绿：(i) REVOKE SELECT ON app_secrets FROM b2b_ro 后 0031 变绿（退出码 0）"

# (ii) REVOKE INSERT ON settings_revisions FROM b2b_app -> 0032 变红 -> GRANT 恢复 -> 0032 变绿
rev_insert_mutated=1
psql -X -v ON_ERROR_STOP=1 "$DATABASE_URL" <<'SQL'
REVOKE INSERT ON settings_revisions FROM b2b_app;
SQL
expect_verify_red "(ii) REVOKE INSERT ON settings_revisions FROM b2b_app 后 0032 变红" "$ASSERT_0032"
psql -X -v ON_ERROR_STOP=1 "$DATABASE_URL" <<'SQL'
GRANT INSERT ON settings_revisions TO b2b_app;
SQL
rev_insert_mutated=0
psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" -f "$ASSERT_0032"
echo "OK 恢复绿：(ii) GRANT INSERT ON settings_revisions TO b2b_app 后 0032 变绿（退出码 0）"

# 最终复跑攻击矩阵 + 两份终态 verify，确认库完全回到原状且脚本可重复执行
psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" -f "$ATTACKS_SQL" >/dev/null
psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" -f "$ASSERT_0031"
psql -X -v ON_ERROR_STOP=1 -q "$DATABASE_URL" -f "$ASSERT_0032"

trap - EXIT INT TERM
echo "ALL PASSED：EVID-03 攻击矩阵全绿；两类授权变异均先变红、恢复后变绿；库 ACL 与数据无残留变更"
