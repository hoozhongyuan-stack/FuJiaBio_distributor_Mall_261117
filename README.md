# 订货商城（B2B）· M0 工程骨架

单商户 B2B 采购商城。本仓库当前处于 **M0 基座**阶段：只有可运行的工程骨架、已验证的数据库迁移与接口契约，
**不含业务逻辑**（下单、库存、支付、配送等实现随 M1–M5 落地）。

技术栈：Rust（stable）+ Tokio + Axum + SQLx + PostgreSQL 18；后台 Vue 3 + TypeScript + Vite + Element Plus；
小程序微信原生 + TypeScript（业务分包）；单机 Docker Compose 部署。

## 目录结构

```text
crates/
  core/       领域基础类型：错误码、金额/数量、单号、健康检查、状态机基元（无 IO）
  modules/    业务模块门面：identity（会话/权限组四维已落）/ platform（取号/幂等/审计/outbox/限频已落）/ inventory / trade（M2 骨架）
  workflows/  用例编排：登录、会话校验、停用身份、授权变更、取号、outbox 消费、提交订单骨架
  adapters/   外部依赖实现：PostgreSQL 连接池、事务基元（含资金事务档位）
  app/        HTTP 入口：配置注入、路由、liveness/readiness、request_id、结构化日志、优雅停机
migrations/
  0001_init.sql          已验证的初始化迁移（63 表 / 843 约束 / 115 外键 / 161 索引，
                          PG18 计数含 NOT NULL 约束与部分唯一索引；执行器另建 schema_migrations，
                          迁移到位后库里是 64 表 / 847 约束，属主 b2b_migrator）
  0002_session_permission_ratelimit.sql  M0 增量：sessions.auth_version 快照、
                          permission_groups.permissions、rate_limit_counters、
                          idempotency_keys.actor_identity_id（L4：可空列 → 清空重放缓存 →
                          NOT NULL → FK/唯一约束，已有 0001 数据的库也能升级）
  0003_customer_catalog_pricing.sql     M1 增量：客户目录与定价（不改 0001/0002）
  verify/0001_init_assert.sql          行为断言（28 条调用，按退出码判定），只比对 SQLSTATE
  verify/0002_session_assert.sql       0002 行为断言（16 条：会话版本快照、授权项、限频表、幂等键 actor 隔离与运行账号权限）
  verify/0003_catalog_pricing_assert.sql 0003 行为断言（目录/客户/定价/期初导入）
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

> **0022 升级口径（历史不补付 + 部分签收不重算）**：`0022` 只为 `delivery_tasks` 增加可空 `courier_fee_cent`，**不回填历史任务**；升级前已存在任务的 `courier_fee_cent` 保持 NULL（签收也不补写），不参与配送员收益展示/合计与 M4 配送费结算计提。升级前请按 `docs/契约阻塞四项-验收证据.md` §4.1 的 SQL 统计 `courier_fee_cent IS NULL` 且未结清的配送任务数，人工核对或按旧口径先结清，避免后续被当成漏算。部分签收按任务快照整单计提，不按实收数量重算。

> 历史遗留：早期环境若 `schema_migrations` 的属主不是 `b2b_migrator`（例如被超级用户建过），
> 执行器**不会**自动改属主（切换角色后无此权限），需 DBA 手工执行一次
> `ALTER TABLE schema_migrations OWNER TO b2b_migrator;`，之后的默认权限才靠得住。

> **已应用旧版 0002 的本地库需要重建**（L4 升级兼容改动）：`0002` 的幂等键列改成了
> 「可空列 → 清空重放缓存 → `SET NOT NULL` → FK/唯一约束」，文件内容变化会触发执行器的
> 校验和比对失败（`迁移 2 的校验和不一致`）。本地/测试库直接 `dropdb` 后按上面两步重建；
> 生产类环境按发布单执行「升级窗口停服 → 清空 `idempotency_keys` → 重跑 0002」。

角色分工：`b2b_migrator`（迁移，NOINHERIT）/ `b2b_app`（运行权限集合）/ `b2b_ro`（只读权限集合）
三个 NOLOGIN 权限组，加两个登录角色 —— `b2b_login` 只被 `GRANT b2b_app`（无 DDL、不能改只追加表），
`b2b_migrator` 只给迁移容器用。**应用连接串不得用 `POSTGRES_USER` 超级用户**。
版本表对 `b2b_app`/`b2b_ro` 只授 `SELECT`，readiness 的 `max(version)` 因此不会 42501。

可选：跑行为断言（按退出码判定，全部通过时打印 `ALL ASSERTIONS PASSED`）。

```bash
sudo -u postgres psql -v ON_ERROR_STOP=1 -d b2b_dev -f migrations/verify/0001_init_assert.sql
sudo -u postgres psql -v ON_ERROR_STOP=1 -d b2b_dev -f migrations/verify/0002_session_assert.sql
sudo -u postgres psql -v ON_ERROR_STOP=1 -d b2b_dev -f migrations/verify/0003_catalog_pricing_assert.sql
echo $?   # 0 = 通过；非 0 会打印 FAIL <label>: 期望 <SQLSTATE>, 实际 <SQLSTATE>
```

### 2. 启动后端

```bash
export DATABASE_URL='postgres://b2b_login:dev_only_local@127.0.0.1:5432/b2b_dev'
export APP_BIND=127.0.0.1:8080
export APP_ENV=development          # production 时探针不回显数据库错误、缺 DATABASE_URL 直接启动失败
export SHOP_TZ_OFFSET_MINUTES=480   # 店铺时区（分钟），决定单号里的业务日期，默认 480=UTC+8
# 凭据主密钥（B3/S7）：32 字节标准 base64，缺失/格式非法时启动 fail-closed；不入库、不入仓、不进日志/响应
export APP_SECRETS_MASTER_KEY="$(openssl rand -base64 32)"
# 可选：主密钥版本（默认 1）；轮换时递增版本，并把旧密钥放入 APP_SECRETS_OLD_KEYS（逗号分隔 version:base64，仅用于解密既有密文）
# export APP_SECRETS_MASTER_KEY_VERSION=1
# export APP_SECRETS_OLD_KEYS="1:<old_base64_key>"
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
cp .env.example .env        # 填写 POSTGRES_PASSWORD / B2B_LOGIN_PASSWORD / B2B_MIGRATOR_PASSWORD / APP_SECRETS_MASTER_KEY，.env 不入库
docker compose up -d --build
```

- **凭据主密钥（B3/S7）**：`APP_SECRETS_MASTER_KEY` 必填（32 字节标准 base64，可用 `openssl rand -base64 32` 生成），缺失或非法时 `app` 启动 fail-closed；`APP_SECRETS_MASTER_KEY_VERSION`（默认 1）标识当前写入版本，轮换时递增并把旧密钥放入 `APP_SECRETS_OLD_KEYS`（逗号分隔 `version:base64`，只用于解密既有密文，重存后可移除）；主密钥只从 `.env`/密钥挂载注入，不入库、不入仓、不进日志/响应。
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
| M0 端到端（②③⑤⑦④⑥+outbox） | `B2B_TEST_DATABASE_URL='postgres://b2b_login:<口令>@127.0.0.1:5432/b2b_dev' cargo test -p b2b-app --test m0_features -- --nocapture` |

`m0_features` 未设置 `B2B_TEST_DATABASE_URL` 时整条跳过（纯 Rust CI 任务不需要数据库）；
设置后必须真跑通：200 并发取号零重号、第 10000 笔扩 5 位、停用身份旧会话即失效、
同键同参重放/同键不同参 409、调价与授权变更各一条审计且只可追加、登录失败 429。

## 当前未完成项（M0 骨架边界）

- M0 ②–⑦ 与 outbox 骨架已落地：登录/会话校验、权限组四维与四类入口判定、请求级幂等、
  审计只追加、编号接线、登录失败限频、outbox 消费循环（事件表 + 租约认领 + 三个可测事件）。
- **已知偏差（评审 N1，M0 选定方案 b）**：登录限频**只按账号维度**（`login:<登录名>`，60s/10 次）。
  来源 IP 维度未接线：`X-Forwarded-For` 目前没有可信注入点（`routes/auth.rs` 不再伪造
  `source_ip=None`，`LOGIN_IP_LIMIT` 与 IP 分支已删除），网关加可信 XFF 后再按 ADR-002 补
  `ip:<addr>` 维度，届时需要新的开关与测试。
- **R5 白名单例外（安全复核 L10 二次结论）**：提交订单时券已全额抵扣（`payable == 0`）的核销
  走提交订单的普通事务（`CouponFacade::consume`），不单独开资金事务；理由是券核销必须与订单落库
  同一事务提交，否则会出现「单已建、券未核销」的可见中间态。支付入账（`succeeded`）仍只走
  `crates/workflows/src/funds.rs` 的 `begin_funds()`，架构测试按方法名守住。
- **幂等键按操作者隔离（评审 N2）**：`idempotency_keys` 唯一键为
  `(scope, key, actor_identity_id)`，A 的 key 被 B 复用不会拿到 A 的响应；过期行按 actor 就地清理。
- **成本可见性双源（评审 N3）**：`can_view_cost` 列与 `cost.view` 授权项**同时满足**才返回成本字段。
- 仍未实现：`inventory` / `trade` 的业务门面（M2）、PC 前端的登录页接线与 Cookie + CSRF 双提交、
  小程序业务页面、`pricing`/`catalog`/`customer`（M1）。
- 会话缓存（ADR-003 的进程内 TTL 30s）未实现：M0 每请求回表（ADR-003 §1 的 S1 形态），
  语义等价、开销更高；引入缓存时不得绕开「每请求比对 auth_version」。
- `.sqlx` 离线元数据已提交（取号与订单 id 分配两条 `sqlx::query!`），CI 与镜像构建全程 `SQLX_OFFLINE=true`；
  新增/修改带 `query!` 的 SQL 后必须重跑 `cargo sqlx prepare --workspace -- --all-targets` 并提交 `.sqlx`，
  CI 的「.sqlx 漂移检查」会拒绝未同步的元数据。M0 新增的仓库使用运行时绑定，不需要新增元数据。
- Compose 未在本机跑起来（当前环境无 Docker）；本机只做了 YAML/结构断言，镜像构建与 `docker compose config` 由 CI 执行。

## 验证记录（M0）

本机实测（2026-12-17），命令一律直接看退出码，不接管道过滤输出：

| 项目 | PostgreSQL 17.12（5432，`b2b_dev`） | PostgreSQL 18.7（5433，`b2b_pg18`） |
|---|---|---|
| `migrations/verify/0001_init_assert.sql` | exit 0，`ALL ASSERTIONS PASSED` | exit 0，`ALL ASSERTIONS PASSED` |
| `migrations/verify/0002_session_assert.sql` | exit 0，`ALL 0002 ASSERTIONS PASSED`（16 条） | exit 0，`ALL 0002 ASSERTIONS PASSED`（16 条） |
| `migrations/verify/0003_catalog_pricing_assert.sql` | exit 0，`ALL 0003 ASSERTIONS PASSED` | exit 0，`ALL 0003 ASSERTIONS PASSED` |
| 迁移执行 | 空库 `执行 [1,2]`，复跑全跳过 | 空库 `执行 [1,2]`，复跑全跳过 |
| `m0_features` | 通过（含 200 并发零重号、第 10000 笔扩位、429） | 通过 |
| `outbox_pg` / `ports_pg` | 通过 | 通过 |

门禁：`cargo fmt --all -- --check` exit 0；`cargo clippy --workspace --all-targets -- -D warnings`
exit 0；`cargo test --workspace --all-targets`（真实库）exit 0；`cargo sqlx prepare --check` exit 0；
`node contracts/check.mjs` exit 0。未验证：Docker/compose 未在本机运行，CI 结果未在本机观察到。

## 设计依据

`state-machines.md`（状态机）、`openapi.yaml`（契约）、`0001_init.sql`（结构）、`delivery-plan.md`（M0–M5 验收）、
ADR-001/002/003（数据库与部署基线、限流、会话校验）。AGENTS.md 是这些约束在编码层面的落地方式。
