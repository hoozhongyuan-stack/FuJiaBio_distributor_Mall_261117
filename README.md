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
                          PG18 计数含 NOT NULL 约束与部分唯一索引；执行器另建 schema_migrations，
                          迁移到位后库里是 64 表 / 847 约束，属主 b2b_migrator）
  verify/0001_assert.sql 行为断言（31 条，按退出码判定），只比对 SQLSTATE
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

**建表只有一条路径：`b2b-migrate`**（compose 里是一次性 `migrate` 服务）。
initdb 阶段只做角色引导，不执行 0001，避免「initdb 建表 + migrate 再建表」双路径。

```bash
# 口令均为本地占位示例，不是任何环境的真实凭据
createdb b2b_dev

# 1) 角色引导（与 compose 的 initdb 脚本同一份，只需一次）
sudo -u postgres env POSTGRES_USER=postgres POSTGRES_DB=b2b_dev \
  B2B_LOGIN_PASSWORD=dev_only_local B2B_MIGRATOR_PASSWORD=dev_migrator_only \
  sh deploy/postgres/10_bootstrap_roles.sh

# 2) 迁移（以 b2b_migrator 登录；执行器会 SET ROLE b2b_migrator 建对象）
cargo build --bin b2b-migrate
DATABASE_URL='postgres://b2b_migrator:dev_migrator_only@127.0.0.1:5432/b2b_dev' \
  ./target/debug/b2b-migrate
```

迁移执行器会建 `schema_migrations(version, checksum, applied_at)`（**属主是 `b2b_migrator`**）并登记版本：
重复执行只跳过已应用的版本，**校验和与库内不一致时拒绝执行**（已合并的迁移不得修改）。
每个迁移文件自带 `BEGIN/COMMIT`，失败整体回滚。直接 `psql -f 0001_init.sql` 仍可用于排障，
但不会登记版本，readiness 会按版本报未迁移。

> 历史遗留：早期环境若 `schema_migrations` 的属主不是 `b2b_migrator`（例如被超级用户建过），
> 执行器**不会**自动改属主（切换角色后无此权限），需 DBA 手工执行一次
> `ALTER TABLE schema_migrations OWNER TO b2b_migrator;`，之后的默认权限才靠得住。

角色分工：`b2b_migrator`（迁移，NOINHERIT）/ `b2b_app`（运行权限集合）/ `b2b_ro`（只读权限集合）
三个 NOLOGIN 权限组，加两个登录角色 —— `b2b_login` 只被 `GRANT b2b_app`（无 DDL、不能改只追加表），
`b2b_migrator` 只给迁移容器用。**应用连接串不得用 `POSTGRES_USER` 超级用户**。
版本表对 `b2b_app`/`b2b_ro` 只授 `SELECT`，readiness 的 `max(version)` 因此不会 42501。

可选：跑行为断言（按退出码判定，全部通过时打印 `ALL ASSERTIONS PASSED`）。

```bash
sudo -u postgres psql -v ON_ERROR_STOP=1 -d b2b_dev -f migrations/verify/0001_assert.sql
echo $?   # 0 = 通过；非 0 会打印 FAIL <label>: 期望 <SQLSTATE>, 实际 <SQLSTATE>
```

### 2. 启动后端

```bash
export DATABASE_URL='postgres://b2b_login:dev_only_local@127.0.0.1:5432/b2b_dev'
export APP_BIND=127.0.0.1:8080
export APP_ENV=development          # production 时探针不回显数据库错误、缺 DATABASE_URL 直接启动失败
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
cp .env.example .env        # 填写 POSTGRES_PASSWORD / B2B_LOGIN_PASSWORD / B2B_MIGRATOR_PASSWORD，.env 不入库
docker compose up -d --build
```

- PostgreSQL 首次初始化只执行 `10_bootstrap_roles.sh`（建角色、注入两个登录口令），**不建业务表**。
- `migrate` 是一次性服务：以 `b2b_migrator` 登录执行 `b2b-migrate`，建表并登记 `schema_migrations`；
  `app` 通过 `service_completed_successfully` 依赖它，迁移失败时服务不会起来。
- `app` 用 `b2b_login` 连库；Nginx 托管 `admin` 构建产物，并把 `/api/v1`、`/health/*` 反代到 `app:8080`。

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
- `.sqlx` 离线元数据已提交（取号与订单 id 分配两条 `sqlx::query!`），CI 与镜像构建全程 `SQLX_OFFLINE=true`；
  新增/修改带 `query!` 的 SQL 后必须重跑 `cargo sqlx prepare --workspace -- --all-targets` 并提交 `.sqlx`，
  CI 的「.sqlx 漂移检查」会拒绝未同步的元数据。
- Compose 未在本机跑起来（当前环境无 Docker）；本机只做了 YAML/结构断言，镜像构建与 `docker compose config` 由 CI 执行。
- 后台登录、小程序业务页面、限流与会话失效均未实现。
- 契约 `contracts/openapi.yaml` 为设计初稿（`1.1.0-draft`），实现与契约的一致性由后续里程碑的 CI 校验保证。

## 设计依据

`state-machines.md`（状态机）、`openapi.yaml`（契约）、`0001_init.sql`（结构）、`delivery-plan.md`（M0–M5 验收）、
ADR-001/002/003（数据库与部署基线、限流、会话校验）。AGENTS.md 是这些约束在编码层面的落地方式。
