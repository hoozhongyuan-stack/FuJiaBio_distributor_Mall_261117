# 质量评审报告 — `fix/production-startup`

> 只读质量评审（不改代码/分支、不合并、不部署）。安全专项由 Security 并行负责，本报告聚焦需求完整性、业务正确性、数据一致性、回归覆盖与可维护性。

## 1. 评审版本与范围

| 项 | 值 |
|---|---|
| 仓库 | `FuJiaBio_distributor_Mall_261117` |
| 分支 | `fix/production-startup` |
| 评审 HEAD | `ec8ccf64986e1257de0a7c11edd8b726367edd5c` |
| 基线 main | `5fc7f8cf336a82aca12cd1937ee7d545afaa8beb` |
| 提交范围 | `5fc7f8c..ec8ccf6`（merge-base 即基线，共 2 提交） |
| 首提交 | `2a55fc7` fix(deploy): 首发 compose 透传/附件目录/初始管理员引导与生产禁用订阅不假 sent |
| HEAD 提交 | `ec8ccf6` fix(deploy): 修正 PG 18 pgdata 挂载点避免 postgres 容器拒绝启动并增强冒烟诊断 |
| CI | run `52765389375`，七 job 全 success（`[ci-full]`） |
| 变更规模 | 11 文件 / +2718 −85 |

变更文件：`.github/workflows/ci.yml`、`crates/app/src/state.rs`、`crates/app/tests/production_startup.rs`(新)、`crates/workflows/src/notify.rs`、`deploy/.env.example`、`deploy/Dockerfile`、`deploy/docker-compose.yml`、`scripts/ci/verify_compose_startup.sh`(新)、`scripts/db/bootstrap_initial_admin.{sh,py,sql}`(新)。

> 代码位置标注形如 `path:line @ ec8ccf6`（行号取自评审 HEAD；工作区当前检出为基线，未切换分支，故不附文件链接）。

## 2. 结论

**通过（无阻断项）** — 针对列出的六项验收点全部满足；发现 1 项 P1 安全加固建议与若干非阻断待办，无核心错误、无数据风险、无验收不符。建议在首次生产引导前处理 P1 加固项（不构成合并阻断）。

## 3. 分项评估

### 3.1 compose 环境透传与安全默认 — 通过
- **缺省回落**：`PAYMENT_GATEWAY:-disabled`（`docker-compose.yml:106`）、`PAYMENT_OUTBOUND_BREAKER:-off`（:103）、`SETTINGS_WRITE_FENCE:-off`（:102）、`B2B_TRUST_GATEWAY_REQUEST_ID:-0`（:100）、`METRICS_BIND_ADDR:-127.0.0.1:9090`（:80）均正确回落安全默认；`APP_ENV: production` 硬编码（:81）。
- **无宿主端口映射**：`app`/`postgres`/`migrate` 均无 `ports:`；仅 `nginx` 映射 `${HTTP_PORT:-80}:80`（预期入口）。冒烟脚本运行时断言 app 零端口映射（`verify_compose_startup.sh:238-242`）。
- **`.env.example` 同步**：compose 引用的各 `${VAR}`（含 `PUBLIC_BASE_URL`/`IDEMPOTENCY_HMAC_KEY`/支付八项/小程序凭据/主密钥）均在 `.env.example` 有条目或注释占位；占位 HMAC 长度 ≥32 有守卫（`verify_compose_startup.sh:88-94`）。
- **CI compose 断言**：`verify_compose_startup.sh --config-only` 覆盖默认渲染/显式覆盖透传/缺省安全默认/PG 挂载点正反断言/Dockerfile 属主静态断言；`full` 冒烟覆盖 uid 10001 附件可写、metrics 仅回环、PID1 环境透传、迁移退出码、live+ready 200。

### 3.2 PG18 数据卷挂载 — 通过
- 改动 `pgdata:/var/lib/postgresql/data` → `pgdata:/var/lib/postgresql`（`docker-compose.yml:41`）。经权威资料核实：自 `postgres:18` 起 PGDATA 迁至 `/var/lib/postgresql/18/docker`，entrypoint 对旧挂载点 `/var/lib/postgresql/data` **拒绝启动（exit 1）**，官方建议卷挂 `/var/lib/postgresql`。故该改动方向正确。
- 基线 `5fc7f8c` 已固定 `image: postgres:18.0-bookworm` 却仍挂旧路径（`docker-compose.yml:38 @ 5fc7f8c`）→ **基线 compose 本就无法启动**；`ec8ccf6` 修复了这一真实缺陷。
- 断言已锁定：正向 `target: /var/lib/postgresql$`、反向禁止 `/var/lib/postgresql/data`（`verify_compose_startup.sh:82-86`）。

### 3.3 Dockerfile 附件属主与隔离冒烟 — 通过
- `RUN mkdir -p /var/lib/b2b/attachments && chown -R 10001:10001 /var/lib/b2b && chmod 0755 ...`（`Dockerfile` 新增，位于 `USER b2b` 之前）：命名卷首次挂载继承镜像目录属主，规避 root 属主 EACCES，方案正确。
- 隔离冒烟充分：独立 compose project（独立卷/网络）、`--no-build` 跑被测镜像、不启 nginx、校验 `id -u = 10001`、附件/exports/materials 子目录写入、metrics 回环可达、宿主零端口映射（`verify_compose_startup.sh:162-244`）。

### 3.4 一次性初始管理员脚本 — 通过（含 1 项 P1 加固，见 §4）
- **事务**：整体 `BEGIN...COMMIT` + `ON_ERROR_STOP`，DO 块异常即回滚（`bootstrap_initial_admin.sql:63,520`）；Python 端 `returncode!=0` 判失败（`.py:480-483`）。
- **锁序**：第一把锁即 `pg_advisory_xact_lock(7075825716691992577)`（= `0x6232_6200_0000_0001`，已验算一致，`.sql:104,211`），先于一切行锁，与 `sessions.rs ADMIN_GUARD_LOCK_KEY` 及 AGENTS.md R3 一致；随后 `FOR UPDATE OF i, sc`（`.sql:334`）。锁序确定、无死锁隐患。
- **权限闭集**：`c_permission_codes`（`.sql:106-117`）与 `b2b_modules::PERMISSION_CODES` 逐项比对（`production_startup.rs:157-190`）；`settings.credentials.manage` 永不授予、闭集外/重复/缺 `admin.identity` 均拒（`.sql:251-263`）。
- **幂等**：create 严格一次性（`staff_credentials` 非空 **或** 已有 `bootstrap.initial_admin` 成功审计即拒，`.sql:215-221`，且测试 E 验证清表后审计标记仍拦截）；disable 幂等（已停用返回 `already_disabled`，`.sql:346-355`）。
- **审计/守卫/回滚/退出码**：四动作各写审计（`bootstrap.initial_admin`/`identity.disable`/`identity.enable`/`auth.password_reset`），审计不落明文口令/摘要；最后管理员守卫口径与 `active_permission_holder_count` 一致（`.sql:357-373`）；失败尝试零残留（测试 A 断言）；退出码 0/1/2 语义清晰（`.sh:25-26`）。
- **口令安全**：Argon2id 参数与 `core/auth.rs` 一致；口令不进 argv/env/SQL/审计，走 `PGPASSWORD` + 0600 临时文件 `\set`；psql 变量均 `:'...'` 引用（`.sql:84-85`）防注入；哈希经真库测试验证可被 Rust `verify_password` 校验（`production_startup.rs:488-498`）。

### 3.5 生产通知不假 `sent` — 通过
- **装配覆盖**：`notification_workflow()` 唯一装配点改用 `for_environment(..., is_production)`（`state.rs:1228`）；生产注入 `DisabledSubscribeGateway`（label `disabled`）。`LocalSubscribeGateway` 仅在 `Self::new`（非生产）构造，**无绕过路径**（已 grep 确认）。
- **outbox worker**（`worker.rs:126`）与**人工重发**（`routes/notifications.rs` 的 resend）均经 `notification_workflow()`；两条路径在真库测试中均断言 `status=untouched / reason=gateway_disabled / gateway!=local`（`production_startup.rs:917-1005`）。
- **`gateway` 列**：改用 `self.gateway_label`（`local`/`disabled`）替代硬编码 `"local"`（`notify.rs` 多处）。
- **站内消息可用性**：`deliver_node` 先按 `inapp_enabled` 落 `channel='inapp'` 通知，再独立做订阅尝试（`notify.rs:237-263`）——网关 Disabled 不影响站内消息；真库测试验证 `/api/v1/customers/me/notifications` 200 且 `notifications` 表落库。
- **重构等价**：状态/原因判定抽取为纯函数 `untouched_reason_before_send` / `gateway_attempt_outcome`（`notify.rs:1289-1310`），分支优先级与 M5-03 口径一致，纯函数测试锁定（`notify.rs` tests）。

### 3.6 关键失败路径测试与回归 — 通过
- 关键失败路径覆盖：Disabled→`untouched/gateway_disabled`（单测 + 真库）；Failed→`failed/send_failed`（单测 `gateway_attempt_outcome`）；bootstrap 各负向守卫拒绝且零残留；disable 最后管理员守卫；改密后旧会话/旧口令 401。
- 回归：notify 重构行为等价；非生产 `local` 网关对照仍 `sent`（`production_startup.rs:1008-1054`），确认修复不改变开发/测试行为。

## 4. 阻断项

**无。** 六项验收点（compose 透传/安全默认、PG18 卷挂载、Dockerfile 附件属主、管理员脚本事务/锁序/权限闭集/幂等、生产通知不假 `sent` 覆盖面、关键失败路径测试与回归）均满足预期，无核心错误、数据风险或验收不符。

## 5. 非阻断待办

1. **[P1·加固] 初始管理员 `--initial-status` 缺省值与文档/安全默认意图不符（建议首次生产引导前处理）**
   - 预期：脚本自述不变量为「初始账号默认停用、首登改密后启用」（`bootstrap_initial_admin.sql:19-21` 设计要点 6；`.py:16` 与 `.sh:12-14` 文档均称「默认 `create --initial-status disabled`」）。
   - 实际：`--initial-status` argparse 默认为 `active`（`.py:340-343`），SQL 回退亦为 `active`（`.sql:38-41`）。省略该参数时（`.sh:8-10` 主示例即省略）初始管理员直接为 `active`，可立即用初始口令登录。
   - 影响：schema 无 `must_change_password`，`password_reset_required:true` 仅是审计/统计标识（`platform.rs:102,130` 仅做遮罩白名单，登录链路不强制），故「首登改密」在缺省调用下不被强制；与本仓库 fail-closed 安全默认理念（如 `PAYMENT_GATEWAY:-disabled`）不一致。
   - 建议：将 `--initial-status` 缺省改为 `disabled`（fail-closed），或显式接受 `active` 为缺省并同步修正三处文档；两种取向均应补一条测试锁定缺省行为（现测试 `production_startup.rs:455` 显式传 `disabled`，未覆盖缺省）。
   - 说明：口令本身为 CSPRNG 生成（192bit，落 0600 文件）或操作者自备，非弱口令；且安全路径（`disabled`→`activate`）已提供并被测试覆盖。故列为加固而非阻断。

2. **`.env.example` ↔ compose 同步靠人工维护**：`verify_compose_startup.sh` 仅抽查关键变量，未穷举交叉核对 compose `${VAR}` 与 `.env.example` 键。建议加一条双向 diff 断言，防止新增透传变量漏记或样例键漂移。

3. **`--config-only` 不断言宿主端口缺失**：「无宿主端口映射」仅在 `full` 冒烟对 `app` 运行时断言（`verify_compose_startup.sh:238-242`），且未覆盖 `postgres`/`migrate`。若仅跑 `--config-only` 的轻量路径，重新引入 `ports:` 不会被拦（当前同 job 的 `full` 冒烟可兜底）。建议把「app/postgres/migrate 无 `ports:`」纳入 config-only 静态断言。

4. **监控/运维口径未同步 `disabled` 网关标签**：`notification_send_attempts.gateway` 现会写 `disabled`，但 G5-5 运维手册与 Prometheus 规约的 `gateway` 白名单为 `local/wechat/other`（`docs/G5-5-...手册.md:14,56`、`monitoring/prometheus/rules/g5-5.yml`），`disabled` 会被归一为 `other`，且进程计数器/规则仍以 `LocalSubscribeGateway` 命名，生产恒为 0。建议白名单补 `disabled` 并更新手册/规则，避免运维误判。

5. **`with_gateway` 固定标 `local`**（`notify.rs:184-186`）：将来注入真实微信网关若复用该构造器会误标 `local`。建议标签随注入网关传入（当前仅测试用，影响低）。

6. **PG18 挂载点变更的旧卷迁移需运维预案**：对「已在旧内部布局卷（如 `<vol>/data`，postgres≤17 或手工初始化）上有数据」的升级场景，改挂 `/var/lib/postgresql` 后 PGDATA 指向 `<vol>/18/docker`，旧数据被忽略、看似「空卷」。首发全新卷无此风险（且基线 compose 因 PG18 拒旧挂载本就无法启动，不存在合法旧卷）；但若跨环境复用命名卷，需在 README/runbook 注明卷内数据迁移或 `pg_upgrade`/dump-restore 步骤。

7. **Dockerfile 属主修复仅对「首次挂载」生效**：已存在的 root 属主命名卷不会被镜像内 `chown` 回溯修复。建议在部署文档注明旧卷需手工 `chown 10001` 或重建卷。

## 6. 未验证项

1. **psql `\set` / `:'var'` 哈希传递未本地独立复现**：本沙箱无 `psql`。该路径正确性由「真库测试断言 `stored_hash` 以 `$argon2id$v=19$m=19456,t=2,p=1$` 开头且可被 Rust `verify_password` 校验」+ CI `--include-ignored` 真库全绿佐证，未在本地另行复现引号剥离语义。
2. **应用侧其它 identity 写路径的锁序**：本脚本锁序（advisory→行锁）确定且与 `sessions.rs` 一致；但「所有 app identity 写路径是否都以同序先取 advisory 锁」属既有不变量，超出本 diff 范围，未逐一核验。
3. **网关 `Failed → failed/send_failed` 的端到端路径**：本 diff 仅单测覆盖映射函数；生产测试网关恒 Disabled，未触发 `Failed`。本地模拟网关失败的 e2e（`gateway_mode=failure`→`sent/failed`）依赖既有 m3_12/m5-03 用例，本次未复跑。
4. **真实微信订阅网关（V4/G5-7）**：`DisabledSubscribeGateway` 为占位，真实网关装配/凭据/回调未纳入本评审。
5. **CI run `52765389375` 七 job 内部步骤逐条证据**：以提交标注 `[ci-full]` + 提供的全绿结论为准，未逐 job 拉取日志核对。

## 7. 评审签署

- 评审版本：`ec8ccf64986e1257de0a7c11edd8b726367edd5c`（范围 `5fc7f8c..ec8ccf6`）
- 结论：**通过**（0 阻断 / 7 非阻断待办，其中 1 项 P1 加固 / 5 未验证项）
- 范围声明：本次为只读评审，未修改代码/分支、未合并、未部署；未验证项见 §6。
