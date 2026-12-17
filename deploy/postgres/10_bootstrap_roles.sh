#!/bin/sh
# 数据库初始化时的角色引导（initdb 只跑一次，只做角色与口令，**不建任何业务表**）。
#
# 建表唯一路径是 b2b-migrate（见 compose 的 migrate 服务）：initdb 阶段不再执行 0001，
# 避免「initdb 建表 + migrate 再建表」双路径导致的版本不可信。
#
# 角色分工（ADR-001 D4）：
#   b2b_migrator：迁移角色，建对象、执行 0001；NOINHERIT，不借用应用权限
#   b2b_app     ：运行权限集合（无登录），由 0001 授到各表
#   b2b_ro      ：只读账号权限集合（无登录）
#   b2b_login   ：应用真正的登录角色，只被授予 b2b_app（由 0001 执行 GRANT）
#
# 迁移角色需要 b2b_app 的 ADMIN OPTION 才能把 b2b_app 授给 b2b_login；
# 同时 NOINHERIT 保证它自己不会借用 b2b_app 的表权限。
# 口令只来自环境变量，仓库里不保存任何凭据。
set -eu

: "${B2B_LOGIN_PASSWORD:?未设置 B2B_LOGIN_PASSWORD}"
: "${B2B_MIGRATOR_PASSWORD:?未设置 B2B_MIGRATOR_PASSWORD}"

psql -v ON_ERROR_STOP=1 \
     --username "$POSTGRES_USER" \
     --dbname "$POSTGRES_DB" \
     -v login_pw="$B2B_LOGIN_PASSWORD" \
     -v migrator_pw="$B2B_MIGRATOR_PASSWORD" <<'SQL'
DO $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_migrator') THEN
    CREATE ROLE b2b_migrator NOLOGIN;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_app') THEN
    CREATE ROLE b2b_app NOLOGIN;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_ro') THEN
    CREATE ROLE b2b_ro NOLOGIN;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'b2b_login') THEN
    CREATE ROLE b2b_login NOLOGIN;
  END IF;
END $$;

-- 迁移角色：可登录（口令来自环境变量）+ 可建对象 + 可把 b2b_app 授出去
ALTER ROLE b2b_migrator NOINHERIT LOGIN PASSWORD :'migrator_pw';
GRANT USAGE, CREATE ON SCHEMA public TO b2b_migrator WITH GRANT OPTION;
GRANT b2b_app TO b2b_migrator WITH ADMIN OPTION;

-- 应用登录角色：只负责登录，权限面由 0001 的 GRANT b2b_app 决定
ALTER ROLE b2b_login LOGIN PASSWORD :'login_pw';
SQL

echo "10_bootstrap_roles.sh: 角色已就绪（口令来自环境变量，未落盘入库）；建表请执行 b2b-migrate"
