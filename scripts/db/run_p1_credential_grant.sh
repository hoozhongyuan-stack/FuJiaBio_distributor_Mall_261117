#!/usr/bin/env bash
# =============================================================================
# P1 带外临时授权 / 收尾 bash 包装（调用同目录 p1_credential_grant.sql）
#
# 环境变量（或位置参数，位置参数优先）：
#   MODE（grant|revoke，默认 grant）
#   GROUP_ID（必填）
#   CUSTOMER_OWNER_GROUP_ID（可选，缺省取 GROUP_ID；两组收尾建议显式传客户负责人组 id）
#   CHANGE_TICKET（默认 P1-<epoch>，仅供测试；生产应显式传变更单号）
#   EXPIRES_AT（默认 now + 2 hours 的 UTC ISO8601）
#   APPROVED_BY（默认 ops-oncall）
#   ACTOR_USER_ID（必填，users.id）
#   DATABASE_URL（必填，管理/属主连接，拒绝 b2b_ro / b2b_login 角色）
#
# 位置参数形式：
#   run_p1_credential_grant.sh [grant|revoke] GROUP_ID [CUSTOMER_OWNER_GROUP_ID] [CHANGE_TICKET] [EXPIRES_AT] [APPROVED_BY] [ACTOR_USER_ID]
# 或省略首参 mode：
#   run_p1_credential_grant.sh GROUP_ID [CUSTOMER_OWNER_GROUP_ID] ...
# =============================================================================
set -euo pipefail

mode="${MODE:-grant}"
if [[ $# -gt 0 ]]; then
  case "$1" in
    grant|revoke)
      mode="$1"
      shift
      ;;
  esac
fi

group_id="${GROUP_ID:-}"
customer_owner_group_id="${CUSTOMER_OWNER_GROUP_ID:-}"
change_ticket="${CHANGE_TICKET:-}"
expires_at="${EXPIRES_AT:-}"
approved_by="${APPROVED_BY:-ops-oncall}"
actor_user_id="${ACTOR_USER_ID:-}"

if [[ $# -gt 0 ]]; then group_id="$1"; fi
if [[ $# -gt 1 ]]; then customer_owner_group_id="$2"; fi
if [[ $# -gt 2 ]]; then change_ticket="$3"; fi
if [[ $# -gt 3 ]]; then expires_at="$4"; fi
if [[ $# -gt 4 ]]; then approved_by="$5"; fi
if [[ $# -gt 5 ]]; then actor_user_id="$6"; fi

if [[ "$mode" != "grant" && "$mode" != "revoke" ]]; then
  echo "FAIL MODE 必须为 grant 或 revoke，实际：$mode" >&2
  exit 1
fi
if [[ -z "$group_id" || ! "$group_id" =~ ^[0-9]+$ || "$group_id" == "0" ]]; then
  echo "FAIL GROUP_ID 必填且必须为正整数：'$group_id'" >&2
  exit 1
fi
customer_owner_group_id="${customer_owner_group_id:-$group_id}"
if [[ -z "$customer_owner_group_id" || ! "$customer_owner_group_id" =~ ^[0-9]+$ || "$customer_owner_group_id" == "0" ]]; then
  echo "FAIL CUSTOMER_OWNER_GROUP_ID 必须为正整数：'$customer_owner_group_id'" >&2
  exit 1
fi
if [[ -z "$actor_user_id" ]]; then
  echo "FAIL ACTOR_USER_ID 为必填环境变量（users.id），未提供则拒绝执行" >&2
  exit 1
fi
if [[ ! "$actor_user_id" =~ ^[0-9]+$ || "$actor_user_id" == "0" ]]; then
  echo "FAIL ACTOR_USER_ID 必须为正整数 users.id：'$actor_user_id'" >&2
  exit 1
fi

change_ticket="${change_ticket:-P1-$(date +%s)}"
expires_at="${expires_at:-$(date -u -d '+2 hours' '+%Y-%m-%dT%H:%M:%SZ')}"
approved_by="${approved_by:-ops-oncall}"

if [[ -z "${DATABASE_URL:-}" ]]; then
  echo "FAIL DATABASE_URL 必须显式指定（管理/属主连接，禁止 b2b_ro / b2b_login）" >&2
  exit 1
fi

# URL 字面量快速拒绝 + 实际会话 current_user 与权限复核（覆盖编码用户名、query user=、服务配置等）
if [[ "$DATABASE_URL" =~ (://|[?&]user=)(b2b_ro|b2b_login)([:@/?&]|$) ]]; then
  echo "FAIL 拒绝使用 b2b_ro / b2b_login 角色连接执行 P1 带外授权" >&2
  exit 1
fi

conn_info="$(psql -X -v ON_ERROR_STOP=1 -tAX "$DATABASE_URL" -c \
  "SELECT session_user || '|' || current_user || '|' ||
          (has_table_privilege(current_user, 'permission_groups', 'UPDATE'))::int || '|' ||
          (has_table_privilege(current_user, 'audit_logs', 'INSERT'))::int || '|' ||
          (has_table_privilege(current_user, 'principal_auth_version', 'INSERT'))::int || '|' ||
          (has_table_privilege(current_user, 'principal_auth_version', 'UPDATE'))::int")"

IFS='|' read -r session_user current_user can_upd_pg can_ins_audit can_ins_pav can_upd_pav <<< "$conn_info"
if [[ "$session_user" == "b2b_ro" || "$session_user" == "b2b_login" || \
      "$current_user" == "b2b_ro" || "$current_user" == "b2b_login" ]]; then
  echo "FAIL 当前连接角色 session_user=$session_user current_user=$current_user 为禁用普通角色" >&2
  exit 1
fi
if [[ "$can_upd_pg" != "1" || "$can_ins_audit" != "1" || "$can_ins_pav" != "1" || "$can_upd_pav" != "1" ]]; then
  echo "FAIL 连接角色 $current_user 权限不足（需 permission_groups UPDATE、audit_logs INSERT、principal_auth_version INSERT/UPDATE）" >&2
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SQL_FILE="$SCRIPT_DIR/p1_credential_grant.sql"
if [[ ! -f "$SQL_FILE" ]]; then
  echo "FAIL 找不到 SQL 脚本：$SQL_FILE" >&2
  exit 1
fi

exec psql -X -v ON_ERROR_STOP=1 "$DATABASE_URL" \
  -v mode="$mode" \
  -v group_id="$group_id" \
  -v customer_owner_group_id="$customer_owner_group_id" \
  -v change_ticket="$change_ticket" \
  -v expires_at="$expires_at" \
  -v approved_by="$approved_by" \
  -v actor_user_id="$actor_user_id" \
  -f "$SQL_FILE"
