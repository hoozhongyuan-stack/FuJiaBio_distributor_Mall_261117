#!/usr/bin/env bash
# =============================================================================
# 一次性初始管理员 / 权限组引导 + 首登改密（口令轮换）/ 改密后启用 / 停用受控包装脚本
# （安全评审稿；实际逻辑在同目录 bootstrap_initial_admin.py + bootstrap_initial_admin.sql）
#
# 常用示例（DATABASE_URL 必须为库属主/超级用户/专用运维角色，禁止 b2b_login / b2b_ro）：
#   1) 一次性创建（口令自动生成并写入新建的 0600 文件，不在终端回显）：
#      DATABASE_URL='postgres://postgres@127.0.0.1:5432/b2b' \
#        bash scripts/db/bootstrap_initial_admin.sh create --login-name admin \
#          --generate-password-to /secure/init_admin.pw --change-ticket OPS-2026-001 --approved-by zhangsan
#
#      或初始即停用（默认口令不可直接登录），首登前经 activate 改密后启用：
#      ... bootstrap_initial_admin.sh create --login-name admin --initial-status disabled \
#            --password-file /secure/initial_0600.pw ...
#
#   2) 首登改密 / 口令轮换（强制新口令不同于旧口令，撤销旧会话、bump auth_version、写审计）：
#      ... bootstrap_initial_admin.sh rotate-password --login-name admin --password-file /secure/new.pw
#
#   3) 改密后启用 disabled 初始账号（必须设置不同于初始口令的新口令）：
#      ... bootstrap_initial_admin.sh activate --login-name admin --password-file /secure/new.pw
#
#   4) 停用（受 R3 最后管理员守卫保护，撤销会话、写 identity.disable 审计与 outbox；幂等）：
#      ... bootstrap_initial_admin.sh disable --login-name admin
#
# 退出码：0 = 成功（或 disable 时已为停用态幂等成功）；1 = 校验拒绝或事务失败回滚；
#         2 = 数据库已提交但自动生成的口令文件落盘失败（按 stderr 提示立即处置）。
# =============================================================================
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if ! command -v psql >/dev/null 2>&1; then
  echo "FAIL 缺少 psql 客户端，请在装有 PostgreSQL 客户端的运维机/堡垒机执行" >&2
  exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "FAIL 缺少 python3（3.8+）" >&2
  exit 1
fi

exec python3 "$SCRIPT_DIR/bootstrap_initial_admin.py" "$@"
