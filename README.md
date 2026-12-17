# 订货商城（B2B）· M0 工程骨架

单商户 B2B 采购商城。本仓库当前处于 **M0 基座**阶段：只有可运行的工程骨架、已验证的数据库迁移与接口契约，
**不含业务逻辑**（下单、库存、支付、配送等实现随 M1–M5 落地）。

技术栈：Rust（stable）+ Tokio + Axum + SQLx + PostgreSQL 18；后台 Vue 3 + TypeScript + Vite + Element Plus；
小程序微信原生 + TypeScript（业务分包）；单机 Docker Compose 部署。

## 目录结构

```text
crates/
  core/       领域基础类型：错误码、金额/数量、单号、健康检查、状态机基元（无 IO）
  modules/    业务模块门面：identity / platform / inventory / trade（M0 仅骨架，方法返回 NOT_IMPLEMENTED）
  workflows/  用例编排：只串门面，不写 SQL
  adapters/   外部依赖实现：PostgreSQL 连接池、事务基元（含资金事务档位）
  app/        HTTP 入口：配置注入、路由、liveness/readiness、request_id、结构化日志、优雅停机
migrations/
  0001_init.sql          已验证的初始化迁移（63 表 / 843 约束 / 115 外键 / 161 索引，
                          PG18 计数含 NOT NULL 约束与部分唯一索引）
  verify/0001_assert.sql 行为断言（29 条，按退出码判定），只比对 SQLSTATE
contracts/
  openapi.yaml           两端接口契约（类型来源）
admin/                   Vue 3 + TS 后台（登录页 + 空布局）
miniprogram/             微信原生 TS 小程序（主包 + 业务员/配送/售后分包）
deploy/                  Compose（Nginx + app + PG18）、Dockerfile、配置样例
.github/workflows/ci.yml rustfmt / clippy / cargo test / 前端 typecheck+test+build
AGENTS.md                工程纪律（分层、锁序、流水、资金事务、提交前检查）
```

## 本地起服务

### 1. 准备数据库（PostgreSQL 18）

```bash
# 方式 A：本机已装 PG18。迁移需要建表/建角色权限，本地用管理员角色执行
# 口令均为本地占位示例，不是任何环境的真实凭据
createdb b2b_dev
cargo build --bin b2b-migrate
DATABASE_URL='postgres://postgres@127.0.0.1:5432/b2b_dev' ./target/debug/b2b-migrate

# 方式 B：Docker（首次初始化由 entrypoint 自动执行 0001_init.sql）
docker run -d --name b2b-pg -p 5432:5432 \
  -e POSTGRES_PASSWORD=dev_only_local -e POSTGRES_DB=b2b_dev postgres:18
```

迁移执行器会建 `schema_migrations(version, checksum, applied_at)` 并登记版本：
重复执行只跳过已应用的版本，**校验和与库内不一致时拒绝执行**（已合并的迁移不得修改）。
每个迁移文件自带 `BEGIN/COMMIT`，失败整体回滚。直接 `psql -f 0001_init.sql` 仍可用于排障，
但不会登记版本，readiness 会按版本报未迁移。

迁移自带 `b2b_migrator`（迁移）/ `b2b_app`（运行）/ `b2b_ro`（只读）三个 NOLOGIN 角色，
以及应用实际使用的登录角色 `b2b_login`（仅被 `GRANT b2b_app`，无 DDL、不能改只追加表）。
本地联调只需给它一个口令，**不要**用 `POSTGRES_USER` 超级用户连库：

```sql
-- 0001_init.sql 已创建 b2b_login 并 GRANT b2b_app TO b2b_login
ALTER ROLE b2b_login LOGIN PASSWORD 'dev_only_local';
```

可选：跑行为断言（应看到 `T1=23505`、`T9=42501`、`T14_login_no_ddl=42501` 等固定 SQLSTATE）。

```bash
psql -d b2b_dev -f migrations/verify/0001_assert.sql
```

### 2. 启动后端

```bash
export DATABASE_URL='postgres://b2b_login:dev_only_local@127.0.0.1:5432/b2b_dev'
export APP_BIND=127.0.0.1:8080
export SHOP_TZ_OFFSET_MINUTES=480   # 店铺时区（分钟），决定单号里的业务日期，默认 480=UTC+8
cargo run --bin b2b-app
```

验证：

```bash
curl -s localhost:8080/health/live    # {"status":"up",...}                      —— 不查库
curl -s localhost:8080/health/ready   # {"status":"up","checks":[database,schema]} —— 查库 + schema
curl -s localhost:8080/api/v1/auth/me # 401 {"code":"AUTH_REQUIRED","request_id":"..."} —— 业务接口在 /api/v1
```

`/health/ready` 在数据库不可达或未执行迁移时返回 **503**，并给出具体到 down 的检查项。

### 3. 启动后台

```bash
cd admin
npm ci
npm run dev      # http://127.0.0.1:5173 ，/api/v1 已代理到 127.0.0.1:8080
```

登录页只做表单校验，提交提示「登录接口尚未接入」——M0 不伪造登录成功。

### 4. 小程序

用微信开发者工具导入 `miniprogram/`，`useCompilerPlugins` 已开启 TypeScript 编译。
主包只有首页占位，三个业务分包各有占位页；`utils/request.ts` 为空实现（调用会明确抛错）。

### 5. Compose 部署（单机）

```bash
cd deploy
cp .env.example .env        # 填写 POSTGRES_PASSWORD 等，.env 不入库
docker compose up -d --build
```

- PostgreSQL 首次初始化会自动执行挂载的 `migrations/0001_init.sql`（`verify/` 是子目录，不会被 entrypoint 执行）。
- Nginx 托管 `admin` 构建产物，并把 `/api/`、`/health/*` 反代到 `app:8080`。

## 验证命令

| 目标 | 命令 |
|---|---|
| 编译 | `cargo check --workspace --all-targets` |
| 格式 | `cargo fmt --all -- --check` |
| 静态检查 | `cargo clippy --workspace --all-targets -- -D warnings` |
| 单测/集成测 | `cargo test --workspace --all-targets` |
| 后台类型 | `cd admin && npm run typecheck` |
| 后台测试 | `cd admin && npm run test` |
| 后台构建 | `cd admin && npm run build` |
| 小程序类型 | `cd miniprogram && npm run typecheck` |

## 当前未完成项（M0 骨架边界）

- `identity` / `platform` / `inventory` / `trade` 门面均为骨架，方法返回 `NOT_IMPLEMENTED`；会话、取号、幂等键、
  outbox、审计写入、权限组四维范围等 M0 编码内容尚未实现。
- 尚无 SQL 查询，因此未生成 `.sqlx` 离线元数据；接入第一条 `sqlx::query!` 前需按 ADR-001 §4 执行
  `cargo sqlx prepare` 并提交 `.sqlx`，CI 再用 `SQLX_OFFLINE=true` 构建。
- Compose 与 Dockerfile 未在本机构建验证（当前环境无 Docker）；仅做语法与挂载路径检查。
- 后台登录、小程序业务页面、限流与会话失效均未实现。
- 契约 `contracts/openapi.yaml` 为设计初稿（`1.1.0-draft`），实现与契约的一致性由后续里程碑的 CI 校验保证。

## 设计依据

`state-machines.md`（状态机）、`openapi.yaml`（契约）、`0001_init.sql`（结构）、`delivery-plan.md`（M0–M5 验收）、
ADR-001/002/003（数据库与部署基线、限流、会话校验）。AGENTS.md 是这些约束在编码层面的落地方式。
