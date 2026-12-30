#!/usr/bin/env bash
# =============================================================================
# 一次性初始管理员 / 权限组引导 + 首登改密（口令轮换）/ 改密后启用 / 停用受控包装脚本
# （安全评审稿；实际逻辑在同目录 bootstrap_initial_admin.py + bootstrap_initial_admin.sql）
#
# 常用示例（DATABASE_URL 必须为库属主/超级用户/专用运维角色，禁止 b2b_login / b2b_ro）：
#   1) 一次性创建（initial_status 默认 disabled：账号初始停用不可登录；口令自动生成并写入新建的 0600 文件）：
#      DATABASE_URL='postgres://postgres@127.0.0.1:5432/b2b' \
#        bash scripts/db/bootstrap_initial_admin.sh create --login-name admin \
#          --generate-password-to /secure/init_admin.pw --change-ticket OPS-2026-001 --approved-by zhangsan
#
#      也可显式 --password-file 传入初始口令（默认仍创建为 disabled），随后用 activate 设置新口令并启用：
#      ... bootstrap_initial_admin.sh create --login-name admin \
#            --password-file /secure/initial_0600.pw ...
#      （确需创建后立即可登录时须显式加 --initial-status active，并尽快用 rotate-password 完成首登改密。）
#
#   2) 首登改密 / 口令轮换（强制新口令不同于旧口令，撤销旧会话、bump auth_version、审计记 password_rotated=true）：
#      ... bootstrap_initial_admin.sh rotate-password --login-name admin --password-file /secure/new.pw
#
#   3) 改密后启用 disabled 初始账号（必须设置不同于初始口令的新口令）：
#      ... bootstrap_initial_admin.sh activate --login-name admin --password-file /secure/new.pw
#
#   4) 停用（受 R3 最后管理员守卫保护，撤销会话、写 identity.disable 审计与 outbox；幂等）：
#      ... bootstrap_initial_admin.sh disable --login-name admin
#
# 连接口令建议通过 userinfo（postgres://user:password@host/db，自动转 PGPASSWORD）或 PGPASSWORD/PGPASSFILE
# 提供；URL query 带 password 一律 fail-closed 拒绝（退出码 1，不回显口令）。
# 退出码：0 = 成功（含 --help/-h，或 disable 时已为停用态幂等成功）；
#         1 = 参数解析错误、校验拒绝、连接串检查失败或数据库事务失败回滚（绝不回显具体入参）；
#         2 = 仅限「数据库事务已提交但自动生成的口令文件落盘失败」（按 stderr 提示立即处置）。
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
