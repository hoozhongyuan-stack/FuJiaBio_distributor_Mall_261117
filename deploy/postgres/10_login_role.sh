#!/bin/sh
# 为应用登录角色 b2b_login 注入口令（镜像初始化时执行，仅此一次）。
#
# 口令只来自容器环境变量 B2B_LOGIN_PASSWORD，仓库里不保存任何凭据；
# 角色本身由 migrations/0001_init.sql 创建（NOLOGIN + GRANT b2b_app），
# 这里只把它变成可登录并设置口令，权限面不变。
set -eu

if [ -z "${B2B_LOGIN_PASSWORD:-}" ]; then
  echo "10_login_role.sh: 未设置 B2B_LOGIN_PASSWORD，跳过（应用将无法登录）" >&2
  exit 0
fi

psql -v ON_ERROR_STOP=1 \
     --username "$POSTGRES_USER" \
     --dbname "$POSTGRES_DB" \
     -v pw="$B2B_LOGIN_PASSWORD" <<'SQL'
ALTER ROLE b2b_login LOGIN PASSWORD :'pw';
SQL

echo "10_login_role.sh: b2b_login 已启用登录（口令来自环境变量，未落盘入库）"
