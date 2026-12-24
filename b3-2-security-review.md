# B3-2（0025 设置与加密凭据）安全评审报告

## 1. 评审结论

**结论：可合。**

- **P0：0 项；P1：0 项；P2：5 项（均为不阻塞合入的纵深加固、审计/契约一致性及测试补强建议）。**
- 开发者声明的各要点经逐条独立静态核查与真实数据库 + 真实服务进程 HTTP 对抗实测，**全部属实**；搁置决策 S6（三段设置全量开放 + 二次确认 + 审计 + 关单时长不影响进行中订单）与 S7（凭据后台录入、服务端加密存储、读接口只回掩码、解密仅内部路径、主密钥环境注入且缺失 fail-closed）及 `settings.manage` 权限口径（进三个集合、迁移不回填、读写同码、引导授予仅限仅含 Staff 的组、普通持有者不得转授）均按文档落地。
- 评审全程**未修改任何仓库代码/迁移/测试文件、未提交、未推送**；临时评审 worktree 已移除，评审所用临时服务进程已全部停止。工作区 Git 分支与 HEAD 保持原状，跟踪文件零改动（仅留存本未跟踪的评审报告交付文件）。
- 本报告不包含任何密钥、口令、服务器地址（不含 IP/端口/带主机的连接 URL）或真实账号标识；实测中出现的凭据明文均为内存中临时生成的随机哨兵字符串，测试主密钥与口令均为一次性随机生成，仅验证布尔结果与计数，不落报告。

---

## 2. 基线、分支与 CI 独立核验

| 核验项 | 独立核验结果 |
| --- | --- |
| 仓库与分支 | `hoozhongyuan-stack/FuJiaBio_distributor_Mall_261117`，分支 `feat/b3-0025-settings-credentials` |
| 提交拓扑 | tip `866063be636d2eb27b12355d124c2e94b0efaca8`（提交说明 `feat(b3-0025): 店铺/交易/支付设置与小程序/地图凭据加密存储 [ci-full]`），基线 main `295c0ae23fc040f1ee5ddf65e04ca06291564458`，`rev-list --count` 核实恰好领先基线 **1** 个提交 |
| 改动范围 | `diff --stat` 共 33 个文件（+5192 / -21）：迁移与验证 SQL、Rust 后端（core/modules/adapters/workflows/app）、契约与 `check.mjs`、部署 compose/.env 样例、CI workflow、测试；**本段不含管理端前端页面代码** |
| CI run `51633151527` | 通过 GitHub API 独立查询：`head_sha` 精确等于 tip `866063be636d2eb27b12355d124c2e94b0efaca8`，`head_branch` 等于目标分支，`event=push`，`status=completed`，`conclusion=success`，`run_attempt=1` |
| CI 六个 job | 6/6 均为 `completed` + `success`：① `rust fmt / clippy / test（快检）`（按设计忽略真库测试）② `admin + miniprogram typecheck / test / build（快检）` ③ `变更判定（docs-only / 是否全量）` ④ `迁移+断言 / .sqlx 漂移（全量）` ⑤ `compose 断言 + docker build（全量）`（静态断言与镜像构建，非运行时 compose up）⑥ `ci-gate` |
| CI 关键 job 日志抽查 | 在 `迁移+断言` job 日志中核实实际执行了 `0025_admin_settings_and_secrets_assert.sql`、0024→0025 升级步骤与 `0025_upgrade_assert.sql`，以及 `.github/workflows/ci.yml` 新增的「B3 设置与加密凭据（真库）」步骤（`cargo test -p b2b-app --test b3_settings_credentials -- --include-ignored --nocapture`），非“声明绿但未接线” |

### 本地独立复核（不依赖 CI 结论）

1. 在本机安装并启动 PostgreSQL 17，用 `deploy/postgres/10_bootstrap_roles.sh` 初始化 `b2b_migrator` / `b2b_app` / `b2b_ro` / `b2b_login` 角色，编译 tip 的真实 `b2b-migrate` 与 `b2b-app`。
   - 注意：迁移器按工作目录下的相对路径 `migrations`（或环境变量 `MIGRATIONS_DIR`）读取 SQL，复核时已显式指向 tip 迁移目录，避免误读基线目录。
2. 全新库连续执行两次迁移：第一次执行 1..25，第二次 `执行 []，跳过 [1..25]`；随后 `0025_admin_settings_and_secrets_assert.sql` 通过（`ASSERT_0025_OK`）。
3. 升级库先跑 1..24，预置非默认 `shop_settings` 数值与 `['order.view']` 普通权限组，再升级到 25，`0025_upgrade_assert.sql` 通过（`UPGRADE_ASSERT_0025_OK`），确认既有配置值保留、`settings.manage` 不回填。
4. 在真库上以运行角色连接执行官方测试：
   - `b3_settings_credentials`：**3/3 通过**（退出码 0），含进行中订单 `pay_deadline_at` 快照隔离、加密/掩码/错误主密钥、RBAC 与引导授予用例；
   - `b3_salesmen_profile` 回归：**4/4 通过**；
   - 相关单测：core secrets **5/5**、workflows `update_permissions` **11/11**、app config **12/12**，退出码全部为 0。
5. 独立对抗探针：以生产配置启动 tip 的 `b2b-app`（`APP_ENV=production`、支付网关 `disabled`，分别用 `RUST_LOG=info` 与 `RUST_LOG=debug` 跑过多轮服务实例与密钥轮换重启），用真实 Argon2id 口令登录接口获取 Bearer 令牌、用 Python `urllib` 发真实 HTTP 请求、用数据库角色连接和超级用户 SQL 直查库核验。**合计 83 项断言探针全部通过（83/83）**。

---

## 3. 开发者声明逐条核验

| 开发者声明 | 结论 | 关键代码与实测证据 |
| --- | --- | --- |
| `app_secrets` 只存 `cipher_text bytea`、`nonce bytea`、`key_version smallint`，无明文列 | **属实** | `migrations/0025_admin_settings_and_secrets.sql:74-86`：仅 6 列（`name`、`cipher_text`、`nonce`、`key_version`、`updated_by`、`updated_at`），`name` 闭集 CHECK 限 4 个凭据名，`cipher_text` 长度 >16，`nonce` 长度=12，`key_version` >0；`shop_settings` 新增 8 列均非密钥（`:37-54`），断言 `0025_admin_settings_and_secrets_assert.sql:96-102` 禁止凭据明文列落到 `shop_settings`。实测直查库列集合精确为 `cipher_text,key_version,name,nonce,updated_at,updated_by`。 |
| `b2b_app` 可读写删、`b2b_ro` 只读 | **属实** | `0025_admin_settings_and_secrets.sql:103-114` 授予 `b2b_app` SELECT/INSERT/UPDATE/DELETE（`b2b_login` 继承 `b2b_app`）、`b2b_ro` SELECT。实测真实 `b2b_login` TCP 连接可 SELECT/INSERT，TRUNCATE 被 SQLSTATE `42501` 拒绝；`b2b_ro` SELECT 成功，INSERT/UPDATE/DELETE/TRUNCATE 与更新 `shop_settings` 共 5 项全部被拒且均为 `42501`。两者对两表均无 TRUNCATE 权限。 |
| AES-256-GCM（ring），随机 12 字节 nonce，AAD 绑定凭据名称 | **属实** | `crates/core/src/secrets.rs:103-133`：`getrandom` 生成 12 字节 nonce，`aead::AES_256_GCM` + `aead::Aad::from(name.as_bytes())` 加密并附加 16 字节 tag；`decrypt` `:136-159` 校验 nonce 长度并 AEAD `open_in_place`，所有解密错误统一映射为静态 `AppError::Internal("凭据解密失败")`。实测 4 行密文 `octet_length` 均精确等于“UTF-8 明文长度 + 16”，nonce 长度全为 12 且互不相同、不含明文子串；交换两行密文/nonce（AAD 错配）触发 HTTP 500。 |
| `key_version` 支持轮换 | **属实（懒轮换）** | 加密只用 `active_version` 密钥（`secrets.rs:111-114`），解密按行 `key_version` 查密钥环（`:143-146`）。实测 active 切为 v2 并配置 `APP_SECRETS_OLD_KEYS` 为 v1 后：旧 v1 行正常解出原掩码，新写入的 `amap_key` 行版本变为 2，未改动的 `amap_security_code` 与小程序密钥行仍为版本 1（无强制全量重加密），后续缺 `APP_SECRETS_OLD_KEYS` 时读取 v1 行立即 fail-closed 500。 |
| 主密钥仅环境变量 `APP_SECRETS_MASTER_KEY`、`APP_SECRETS_MASTER_KEY_VERSION`、旧钥 `APP_SECRETS_OLD_KEYS`；缺失/非法 fail-closed | **属实** | `crates/app/src/config.rs:220` 在 `Config::from_env` 无条件解析；`:233-322` 校验 base64 STANDARD 解码恰好 32 字节、`i16` 版本 ≥1、旧钥版本 ≠ active 且不重复；`crates/core/src/secrets.rs:60-85` 拒绝版本重复或缺少 active 版本；`crates/app/src/main.rs:8-13` 配置错误 `ExitCode::FAILURE` 退出。独立运行 20 个非法环境变量用例，**20/20 均以退出码 1 快速失败**，stderr 只含变量名与静态原因，零密钥回显。 |
| 密钥不入库、不进日志/响应 | **属实** | 密钥仅在进程内存 `BTreeMap`（`secrets.rs:44-47`）；`Config` 手写 `Debug` 输出 `<redacted>`（`config.rs:502-516`），`SecretCipher` 的 `Debug` 只打印版本号（`secrets.rs:49-56`）。实测把 3 组不同随机主密钥、旧钥字符串、4 个凭据明文哨兵、登录口令、会话令牌、登录名与库口令加入扫描集，扫描全部 **28 个服务日志文件**（含 `RUST_LOG=debug` 主实例与错钥/AAD 篡改报错实例）：**0 命中**；HTTP 响应与 DB 审计/幂等表亦 **0 明文命中**。 |
| 接口只回 `****末4位` 掩码或「已配置」；明文解密仅 `reveal_secret_internal`，不挂 HTTP 路由 | **属实** | `mask_secret`（`secrets.rs:166-173`，≤4 字符全隐，按 Unicode 字符切分）；响应构造函数 `group_response`/`miniprogram_response`/`map_response`（`settings_admin.rs:1219-1249`）只输出掩码与 `configured`；`reveal_secret_internal`（`:853-869`）是 workflow 方法，不在路由表挂载（`crates/app/src/router.rs` 仅挂 3 个 GET + 3 个 PUT）。实测猜测 `/admin/settings/reveal`、`/admin/settings/secrets/reveal` 等路径均 404，已知端点附带 `reveal=1` / `include_plaintext=true` 参数或请求体字段仍只回掩码。 |
| 端点路径、`Idempotency-Key` + `confirm=true`、支付 `current_password`、`clear` 清除、审计不含敏感值 | **属实** | 路由挂载于 `/api/v1` 下（`crates/app/src/router.rs:167-175` 注册 `/admin/settings/shop`、`/admin/settings/miniprogram`、`/admin/settings/map`）；3 个 PUT 在 handler 中先鉴权再要求 `Idempotency-Key`（`crates/app/src/routes/settings.rs:205-212`），用例首先强制 `confirm=true`（`settings_admin.rs:973-981`）；支付段口令校验 `:270-298` 在 `claim_idempotency`（`:300-316`）之前；`clear` 名称闭集校验与写+清互斥（`:1003-1021` 及 `:233-250`、`:537-542`、`:719-729`）。审计 `settings.updated` 记掩码快照与 `confirmation`（`explicit`/`password`），`secret.updated` 只记 `field`/`operation`/`masked`/`configured`（`:877-895`），实测全库审计 JSON 与幂等表 JSON 扫描无任何凭据明文与口令。 |
| 新增 `settings.manage` 进三个集合、迁移不回填；引导授予仅限仅含 Staff 的组，普通持有者不得转授（与 0024 `salesman.manage` 同口径） | **属实** | `PERMISSION_CODES` 含 `"settings.manage"`（`crates/modules/src/identity.rs:287`）；`BOOTSTRAP_GRANTABLE_PERMISSIONS`（`crates/workflows/src/update_permissions.rs:33-37`）与 `SENSITIVE_PERMISSIONS`（`:40-48`，`settings.manage` 在 `:45`）均含该码；迁移不含 `permission_groups` 写操作（断言 `0025_admin_settings_and_secrets_assert.sql:207-213` 与 `0025_upgrade_assert.sql` 验证）。委派规则见下文 §4.3 实测。 |

---

## 4. 重点核查与对抗实测证据

### 4.1 密钥生命周期

- **读取来源**：只从环境变量读取（`config.rs:233-292`），无任何默认值主密钥、不读库、不读文件。
  - 部署样例检查：`deploy/docker-compose.yml:87-89` 透传 `APP_SECRETS_MASTER_KEY`（未设置时为空串 → 启动失败），版本默认 `1`、旧钥默认空；只有 `app` 服务注入主密钥，迁移容器不需要。`deploy/.env.example:49` 的占位值为 `replace_with_base64_32_byte_master_key`，含下划线非合法标准 base64，原样照抄也不会意外启动。
- **fail-closed 启动矩阵实测（20 例全部退出码 1，stderr 无密钥回显）**：
  - 主密钥：未设置、空串、纯空白（均报“必须设置 APP_SECRETS_MASTER_KEY…fail-closed”）、非法 base64 字符、URL-safe 字母表（含 `_`）非标准 base64、解码 16 字节、解码 33 字节（报“解码后必须恰好 32 字节”）。
  - 版本：0、-1、`abc`、`1.0`、`32768`（超 `i16` 上限）→ 全部拒绝（报“必须是正整数”）。
  - 旧钥环：`no_colon`（无冒号）、版本 0、负版本、与 active 版本相同、两个旧钥版本重复（不同密钥与相同密钥两种都测，均被 `SecretCipher::new` 去重拒绝）、坏 base64、解码长度非 32 字节 → 全部拒绝。另实测验证尾逗号行为：`APP_SECRETS_OLD_KEYS` 末尾多带一个逗号但每项均为合法且不重复的 `version:base64` 时，服务正常启动并持续运行（`config.rs:263-267` 对空白 `item` 显式 `continue` 跳过空段），不会因尾逗号误判失败。
- **轮换与回退无降级（实测）**：
  - v1 密钥环启动写入 v1 数据 → 换 `MK_V2` + `version=2` + `OLD_KEYS=1:MK_V1`：旧数据全部按原掩码解出；重写 `amap_key` 后该行 `key_version=2`，未触碰的两行仍为 `1`（懒轮换）。
  - 去掉 `APP_SECRETS_OLD_KEYS` 仅留 `MK_V2`（版本 2）启动：含 v1 行的读取返回 **500**（对外统一“服务器内部错误”），**不会拿 v2 新钥去试解或回退到弱逻辑**；恢复带旧钥的密钥环后数据原样恢复（解密失败不会破坏密文）。
  - 故意把 `MK_V2` 错标为 `version=1` 去解 `MK_V1` 加密的 v1 行：AEAD tag 校验失败，返回 **500**（标签版本号本身不保证解密成功）。
  - 用另一把随机 32 字节错钥（同版本号 1）重启：服务能启动（密钥格式合法），但读取密文接口全部返回 **500**，切回原主密钥后立即恢复 200 与原掩码。
  - 篡改密文首字节（bit-flip）→ 500；把两行密文与 nonce 互换（AAD 名称不匹配）→ 500；把行 `key_version` 改成不存在的 `99` → 500；三次均返回通用错误文案且响应不含明文，服务端日志只记静态“凭据解密失败”，恢复数据后读取恢复正常。
  - 运维注意（非缺陷）：`APP_SECRETS_MASTER_KEY_VERSION` 未设时默认 `1`（`config.rs:236-250`）。轮换时若只换 `APP_SECRETS_MASTER_KEY` 值而忘记递增版本号，会因同版本旧钥还在 `APP_SECRETS_OLD_KEYS` 被拒绝启动（版本与 active 相同）或旧数据解密失败，不会静默覆盖加密；`docker-compose.yml:88` 默认值为 `1`，上线轮换 Runbook 需写明三者同步修改。
- **Debug / 错误上下文 / 配置打印泄漏**：
  - `AppError::Internal` 对外固定回“服务器内部错误”（`crates/app/src/error.rs:59-66`），内部 `error!` 日志使用 `internal_detail`（解密路径为静态“凭据解密失败”）。
  - 数据库错误摘要 `summarize_sqlx_error`（`crates/adapters/src/pg.rs:36-56`）只保留 kind、SQLSTATE、表名、约束名，**显式丢弃** `db.message()/detail/hint`（注释说明 Postgres `detail` 会回显业务字段值），从源头避免 DB 约束报错回显敏感值。
  - HTTP `TraceLayer::new_for_http()`（`router.rs:886`）默认只记录 method/URI/延迟，不记请求体；密钥写入均为 JSON body。
  - 运行时若未注入 `SecretCipher`（`AppState` 默认 `None`），`self.cipher()` 返回 `AppError::Internal("未配置凭据主密钥")`（`settings_admin.rs:871-875`），同样 fail-closed。

### 4.2 密文与明文边界

- 全链路边界：明文仅在入参 `validate_optional_secret` 校验后短暂存活（`settings_admin.rs:1137-1155`，1..1024 字符、去首尾空白、拒绝控制字符）→ 立即 `cipher.encrypt`（如 `:374`、`:788`）→ 库内仅存 `cipher_text`/`nonce`/`key_version`。
- 读取侧解密仅在 `secret_view`（`settings_admin.rs:921-942`）内部临时计算末 4 位掩码后丢弃，或 `reveal_secret_internal`（`:853-869`）返回给服务端内部调用方；后者名称白名单校验（不在 4 个合法名称内返回 `NotFound`）且未挂任何 HTTP 路由（路由层、controller 层 grep 均无引用，只有测试调用）。
- 幂等表不存明文：`request_hash` 为 `quote_version_hash`（SHA-256 摘要十六进制，`settings_admin.rs:550-555`、`:737-742`），`response_body` 是只含掩码的响应 JSON。实测把全量 `audit_logs` 与 `idempotency_keys` 的整行 JSON 导出扫描：4 个凭据哨兵明文（及其前缀片段）与口令均为 **0 命中**，`response_body` 中只见掩码。
- 契约与文档样例：`contracts/openapi.yaml` 中凭据掩码示例全部只是占位 `'****abcd'`（`:14411`、`:14434`、`:14444`、`:14447`）或文案里的掩码格式说明，无任何真实/可工作密钥样例；`deploy/.env.example` 与 compose 见 §4.1。测试文件与断言 SQL 中的值均为显式假哨兵字符串（如测试常量口令/假 key）或 `'x'` 填充。
- 异常/参数回显：验证类 422 文案均静态或仅回显字段名；实测同传一个标记字符串同时写入与 `clear`（触发 422）以及触发非法值 422，响应体均未回显该标记字符串。`validate_clear_names` 的“不支持的凭据名称”会回显 `clear` 数组里的非密钥名称字符串（`:1003-1014`），只是字段名且只返回给同一请求方，不落库，不构成敏感信息泄漏。

### 4.3 权限面

- **三集合与迁移不回填**：
  - `PERMISSION_CODES`：`crates/modules/src/identity.rs:287`；
  - `SENSITIVE_PERMISSIONS`：`crates/workflows/src/update_permissions.rs:40-48`（第 45 行）；
  - `BOOTSTRAP_GRANTABLE_PERMISSIONS`：`crates/workflows/src/update_permissions.rs:33-37`（第 36 行）；
  - 迁移 0025 无 `INSERT/UPDATE permission_groups`，`0025_upgrade_assert.sql` 与本地升级实测均确认升级前已存在的普通组权限仍严格为 `['order.view']`（本地直查 `b32_up` 结果 `order.view`）。
- **读写同码与双层控制**：
  - S6 明确“读与写同码（设置页无「只看」诉求）”（`docs/walkthrough/搁置决策.md` S6 落地要点）。路由全部 6 个 handler（GET 3 个 + PUT 3 个）均经 `AuthedSession` + `require_settings_manage`（`crates/app/src/routes/settings.rs:190-203`，传入 `AccessTarget::scoped_rows()` 与 `AccessEntry::List`/`Detail`），拒绝时写 `access.denied`（`crates/app/src/routes/admin.rs` 中 `require_permission_with_entry`）；workflow 内再做 `ensure_settings_manage`（`settings_admin.rs:964-971`）。
  - 实测（全部真实 HTTP）：
    - 无令牌访问全部 10 个端点/分组组合 → **10/10 返回 401**；
    - 仅有 `order.view` 的“无权限员工甲”访问全部 10 个端点/分组组合（含 GET shop/trade/payment、GET mini、GET map 及对应全部 PUT，含 `group=payment`）→ **10/10 返回 403 `FORBIDDEN`**，落 `access.denied` 审计**恰好 10 条**（`permission="settings.manage"`，`entry='list'` 5 条、`entry='detail'` 5 条），设置与凭据表零变化；
    - 合法 body 但缺 `Idempotency-Key` 时，无权限者仍先拿 **403**（handler 内鉴权在幂等键检查之前）；附注：若 JSON body 本身字段缺失/畸形，Axum 的 `Json` 提取器会在进入 handler 前返回 422（此时不读数据、不写库、不泄密，属框架通用行为；未带令牌时 `AuthedSession` 提取器先于 `Json`，仍先返回 401）；
    - 数据范围受限的组（`months_limit=3`、`customer_scope='own'`、`salesperson_scope='self'`、`all_warehouses=false`）持 `settings.manage` 读写设置均 200（`scoped_rows()` 的 `months_back=NotApplicable` 不触发月份上限拦截）。
- **`settings.manage` 委派与引导授予（全部真实 HTTP `PUT /api/v1/admin/permission-groups/{id}/permissions` 实测）**：
  - 普通持有者（持 `admin.permission` + `settings.manage`、无 `admin.identity`）授予目标纯 Staff 组：单授 `settings.manage` → **403**；混入 `order.view` 一起授 → **仍 403**；目标组 DB `permissions` 保持不变；独立落 `permission.change.denied` 审计（含 `sensitive_permissions` 字段）。依据：`ensure_delegatable`（`update_permissions.rs:78-94`）对 `BOOTSTRAP_GRANTABLE_PERMISSIONS` 中代码要求 `is_bootstrap`（同时持 `admin.identity` 和 `admin.permission`），普通持有者返回 `Missing`。
  - 仅持 `admin.identity`（无 `admin.permission`）→ 路由守卫要求 `admin.permission` 直接 **403** + 1 条 `access.denied`；仅持 `settings.manage` 调权限组 PUT → **403**。
  - 引导账号改自己所在组（`OwnGroup`）→ **403**（`update_permissions.rs:74-76` 最先判定），本组权限与成员 `auth_version` 不变，引导账号原令牌继续有效。
  - 额外确认的强子集规则：引导账号授予自己并未持有的**非引导码**（如 `order.view`）也会被 `ensure_delegatable` 的 `:89-91` 子集分支拒绝（**403**，拒绝原因记为超出当前有效授权 `order.view`），即“引导豁免”只针对 `BOOTSTRAP_GRANTABLE_PERMISSIONS` 集合内的码，不能被用来借道塞入其他高权限码。
  - 仅含 Staff 限制（`execute` 中 `group_has_non_staff_identity` 拦截，`update_permissions.rs:163-186`；SQL 在 `crates/adapters/src/repositories/sessions.rs:666-672` 按 `sc.group_id` 匹配会话解析组的同一来源且 `i.kind <> 'staff'`）：
    - 目标组含 1 个业务员身份（有 `staff_credentials` 行）→ **403**，目标组权限未变，审计原因精确为“引导授予码仅允许授予 Staff 管理组”；
    - 目标组混合 1 个员工 + 1 个业务员 → **403**（不是“含一个 Staff 就放”，而是“含非 Staff 即拒”），DB 权限未变；
    - 目标组为纯 Staff 组 → **200**（与引导账号自身已持有的 `audit.view` 一起授），落 `permission.change` 审计，组内成员 `auth_version` 同事务递增：成员授权前令牌原 GET 为 403、授权后旧令牌立即 **401**、重新登录新令牌 GET **200**。
- **支付二次校验是否可绕过（实测全部通过）**：
  - 省略 `current_password` → 422（`details` 字段名为 `current_password`）；空串/纯空白 → 422；错误密码 → 422；用**另一个** `settings.manage` 员工的真实正确口令来解当前会话的支付设置 → **422**（证明 `find_staff_password_hash` 按 `session.session.identity_id` 查当前登录人哈希，见 `settings_admin.rs:282-291`）；正确口令 → **200**。
  - 大小写/空白归一化测试：`group=" payment "`（首尾空格）去空白后解析为 `Payment`，省略口令 → 422、错口令 → 422、正确口令 → 200（`SettingsGroup::parse` 后统一按枚举判断 `group == SettingsGroup::Payment`，`:215`、`:270`，无字符串绕过）。
  - `clear` 支付密钥同样受口令保护：无口令清 → 422，错口令清 → 422 且库中密文行保留，正确口令清 → 200 且 `app_secrets` 对应行真实删除（`DELETE`），写 `secret.updated`（`operation="cleared"`）；重复清不存在行写 `cleared_noop`（地图段实测 `cleared` 后再次清除记 `cleared_noop`，状态仍 200）。
  - **幂等重放不能绕过口令**：同一 `Idempotency-Key` 支付写入首次带正确口令 200 → 同键同 body 但换成错误口令重放返回 **422** → 换回正确口令重放返回 200（因口令校验在 `claim_idempotency` 之前，`:270-316`）。
  - 非支付段不要求口令，也无越权跳过支付口令的路径（`shop`/`trade` 显式拒绝 `clear`，`:993-1001`）。
- **幂等键与重放（实测全部通过）**：
  - 头部解析严格限制字符集（字母数字与 `- _ . :`）与长度范围（`crates/app/src/routes/platform.rs` 中 `parse_idempotency_key`），含空格或非法字符 → 422。
  - 幂等作用域与身份绑定：`claim` 以 `(scope, key, actor_identity_id)` 做唯一约束（`crates/adapters/src/repositories/platform.rs:167-243`，`ON CONFLICT (scope, key, actor_identity_id) DO NOTHING`）。
  - 同键同参精确重放 → 两次 200 且响应 JSON 完全一致，第二次**不重加密**（`cipher_text`/`nonce` 不变）、**不重复写审计**（`secret.updated` 计数增量 0）——因为 `Replay` 分支在 `:311-313` 直接返回，在 `lock_shop_settings` 与写库之前短路。
  - 同键不同参 → **409** `IDEMPOTENCY_KEY_REUSED`，原密钥不变。
  - 先清 `amap_key`（键 Kc）→ 再写入新密钥（键 Ks）→ 用 Kc 重放旧清除请求：返回 200 的**缓存响应**（`configured=false`），但库中重新写入的新密文行原封不动、GET 仍返回新密钥掩码（**重放无法删除后写入的新密钥**）。
  - 跨 actor 同键互不干扰（各自按 `actor_identity_id` 独立执行）；跨端点 scope（`settings.miniprogram.update` vs `settings.map.update`）同键各自成功。
  - 行为事实（与契约一致，非漏洞）：`shop`/`trade`/`payment` 三段共用 scope `settings.shop.update`（OpenAPI 已声明该作用域），但 `request_hash` 纳入了 `group`（`settings_admin.rs:259-264`），所以同一操作者把同一个 `Idempotency-Key` 先后用于 `group=shop` 再用于 `group=trade` 会判为参数不同而返回 **409**（实测 `shop=200, trade_same_key=409`）。前端需每次保存生成独立键。
  - 并发实测：8 线程同键同 body 并发写 → 8 个全部 200、响应体全一致、`secret.updated` 审计仅 **1** 条；8 线程同键不同 body 并发写 → **1 个 200、7 个 409**、`secret.updated` 仅 **1** 条、最终库里密文与胜出的 200 响应掩码一致。
  - 幂等记录过期窗口：`save_response` 将 `expires_at` 延至 `now() + 7 days`（`platform.rs:331`），窗口内重放安全；超过 7 天且旧键被复用时按新请求执行，属仓库统一的幂等保留期设计（配合高熵随机键使用无实际风险）。

### 4.4 输出面与 `clear` 的 CSRF / 重放

- **掩码与回显**：
  - 所有 GET/PUT 正常响应只含 `*_masked`（`****` 末 4 位）与 `*_configured`；实测写入 4 个长度 40 字符左右的随机哨兵凭据，PUT 与 GET 响应中掩码均正确等于 `****` + 末 4 位，完整明文或其前缀片段 0 出现。
  - `AppError` 文案、SQL 错误摘要、DB 约束（如长度 CHECK）触发时均不回显原值；OpenAPI 示例只有 `'****abcd'`。
  - 导出与页面：本 diff **不包含 `admin/` 前端页面代码**（前端设置页属后续批次）；全仓检索无任何导出/CSV 代码引用 `app_secrets` 或支付密钥字段，`shop_settings` 本身不含密钥列。无现有导出泄漏面。
- **`clear` 是否可被 CSRF 实际利用（结合现有鉴权模型判断）**：
  - 结论：**在当前鉴权模型下不构成可实际利用的 CSRF**。
  - 依据与实测：
    1. `AuthedSession` 只读取 `Authorization: Bearer <token>`（`crates/app/src/routes/extract.rs:29-36`），**完全不读取 Cookie**（虽然 `sessions` 表有存量 `csrf_token_hash` 列，但鉴权链路不使用 Cookie 会话）；`crates/app/src/routes/auth.rs:5` 模块注释亦明确说明“Cookie + CSRF 双提交随 PC 前端接入补齐”。
    2. 实测不带 `Authorization` 头、仅带 `Cookie: pcSession=<有效令牌>; sid=<有效令牌>` 访问全部 10 个端点/PUT → **10/10 返回 401**（Cookie 里的令牌不被当作会话凭证）。
    3. 服务端未配置放开跨域的 CORS 层（`router.rs` 仅 `TraceLayer`），实测携带外部 `Origin` 的写请求响应**不含 `Access-Control-Allow-Origin`**。浏览器跨站表单/fetch 既无法让服务端读取 Cookie 凭证，也无法绕过预检附带自定义 `Authorization` 与 `Idempotency-Key` 头。
    4. 即便攻击者拿到受害者令牌，重放旧的 `clear` 幂等请求也只会命中缓存响应，不会二次删除（见 §4.3 实测）。
  - 前向风险（见 P2-4）：OpenAPI 在这些端点上声明 `pcSession` Cookie 安全方案与 `CsrfToken` 参数头，与未来 Cookie 会话上线存在衔接要求，需在 B4/PC Cookie 接入时强制 CSRF 校验门禁。

### 4.5 迁移 ACL 最小权限核验

- **SQL 与断言**：`0025_admin_settings_and_secrets.sql:103-114` 只对新表 `app_secrets` 与新扩列的 `shop_settings` 做 `GRANT`（有 `pg_roles` 存在性保护），没有任何 `REVOKE` 或其他表的授权变更；`0001` 的 `ALTER DEFAULT PRIVILEGES FOR ROLE b2b_migrator` 也覆盖这些对象（`b2b_app` 默认获 SELECT/INSERT/UPDATE/DELETE，`b2b_ro` 默认获 SELECT），`0025` 的显式 GRANT 与默认权限一致，未扩大范围。
- **实测权限矩阵**（`has_table_privilege` + 真实角色连接执行 DML）：
  - `b2b_app`（及继承它的 `b2b_login`）对 `app_secrets`：`SELECT/INSERT/UPDATE/DELETE` 均为 true，`TRUNCATE` 为 false（真实 `b2b_login` TCP 连接执行 `TRUNCATE` 实测报 SQLSTATE `42501`）。
  - `b2b_ro` 对 `app_secrets`：SELECT 成功；INSERT/UPDATE/DELETE/TRUNCATE 共 4 项实测全部失败且均为 SQLSTATE `42501`；对 `shop_settings` UPDATE 也为 `42501`。
  - 权限影响面：0025 未修改任何既有表权限；`shop_settings` 上 `b2b_app` 原本就有 DELETE（0001 既有授权），0025 的 GRANT 列表里没有再给 `shop_settings` 授 DELETE（只授 SELECT/INSERT/UPDATE），而 `shop_settings` 仅存非密钥配置，无新增敏感面。`b2b_ro` 能读到 `app_secrets.cipher_text`/`nonce` 是声明明确允许的“`b2b_ro` 只读”，密文没有环境主密钥不可解，风险可接受（只读角色本身承担机密性边界内的密文托管）。

### 4.6 对抗实测汇总

- 独立探针脚本共 **83 项断言，83/83 通过**（在全新迁移至 25 的库上一次性完整跑通，`probe_b32.py` 退出码 0）；官方真库测试 `b3_settings_credentials` 3/3、回归 `b3_salesmen_profile` 4/4、相关单测 28/28 亦全部通过。
- 重点实测数字回顾：
  - 启动 fail-closed 非法环境变量：**20/20** 非零退出，0 密钥回显；
  - 越权与未认证：无令牌 **10/10 = 401**，无权限令牌 **10/10 = 403** 且 `access.denied` 恰好 **10 条**（list 5 / detail 5），业务表与凭据表 **0** 变更；
  - 非法参数与确认绕过：**16 个**非法值/空口令/clear 越界/写清同传用例全部 422，`audit_logs` 增量 **0**、`idempotency_keys` 增量 **0**、`shop_settings` 行哈希不变；
  - 支付口令二次校验：缺省、空、错口令、他人正确口令全 **422**，`group=" payment "` 同样拦截；口令重放测试“正确 200 → 换错口令 422 → 正确 200”；
  - 进行中订单隔离：预置 `pending_payment` 订单后把 `pay_timeout_minutes` 改为 45，订单 `pay_deadline_at` 完全不变、状态仍 `pending_payment`（官方测试 `b3_settings_credentials.rs:646-656` 同样断言通过）；
  - 并发幂等：同键同参 8 并发全 200 同体且审计增量 1；同键异参 8 并发 1×200 + 7×409 且审计增量 1；
  - 全量泄漏扫描：4 个随机凭据哨兵明文、2 代轮换主密钥与错钥、旧钥串、口令、令牌、登录名、库口令，在 **28 个服务日志文件**（含 debug 级）与**全量审计 JSON、全量幂等表 JSON、全部 HTTP 响应体**中 **0 命中**。

---

## 5. P0 / P1 / P2 清单

### P0

无。

### P1

无。

### P2（不阻塞本次合入；建议按优先级在后续小补丁或相邻批次跟进）

#### P2-1 支付 `current_password` 在线校验无失败限流，且失败尝试零审计（建议优先补强）

- **位置**：
  - 校验与错误返回：`crates/workflows/src/settings_admin.rs:270-298`（`current_password` 缺失或 `verify_password` 失败返回 422）；
  - 失败直接回滚事务、不留痕：`crates/workflows/src/settings_admin.rs:1280-1296`（`finish_value` 在 `Err` 时 `tx.rollback()`，且回滚错误日志的 `warn!` 只在回滚本身失败时触发，正常错口令回滚完全静默）；
  - 对照登录既有防爆破与审计：`crates/workflows/src/login.rs:72-79`（60 秒窗口、单登录名 10 次失败锁定、最多退避 10 分钟）、`:119-133`（`peek_rate_limit` 判锁直接 429）、`:170-182`（限流 `RateLimited` + `audit_failure`）与 `:206-215`（`auth.login` / `auth.login.rate_limited` 失败审计）。
- **实测证据**：
  - 使用同一有效 `settings.manage` 会话、30 个不同 `Idempotency-Key` 连续发送 30 次错误 `current_password` 写支付设置请求：耗时 **13.47s**，返回状态统计 **`{422: 30, 429: 0}`**，`details` 均为 `current_password`；该操作者 `audit_logs` 新增 **0 行**（静默失败，无失败审计），`idempotency_keys` 新增 **0 行**（失败未污染幂等键，这点是正确的）；原支付密钥保持不变。
- **风险分析**：攻击前提是已持有一个有效的 `settings.manage` Bearer 令牌（例如会话令牌泄露后想进一步突破支付二次确认、猜出该员工真实登录口令），所以定为 P2 而非 P1。但由于没有任何跨请求共享的失败计数或锁定，攻击者可用**多线程并发**绕过单连接 Argon2id 约 0.45s/次的天然耗时限制，线性放大口令猜测速率（并额外消耗服务端 Argon2id CPU/内存），且受害者事后在审计里看不到任何异常口令试探记录。
- **建议修复**：
  1. 复用 `platform` 的 `peek_rate_limit` / `hit_rate_limit`（`login.rs` 同一套 `rate_limits` 存储）为 `settings-current-password:{identity_id}` 维度加失败计数与锁定期（命中时返回 `AppError::RateLimited` → 429 并带 `retry_after_seconds`）；
  2. 在独立提交的事务（或 `audit_failure` 风格的 best-effort 独立写库）中写失败审计（如 `action='settings.confirm.failed'`、`result='failed'`、`after_data` 只含 `group='payment'` 与原因枚举，**绝不记口令**），即使业务事务回滚也能留痕；
  3. 附带小瑕疵：`:271-275` 对 `current_password` 做了 `.trim()`，首尾含空格的合法口令会永远校验失败；登录口令原样传入，建议此处也不要 `trim`（仅用 `password.is_empty()` 判空或单独判断非全空白后传原值校验）。

#### P2-2 3 个携带凭据明文的结构体派生了 `Debug`（潜在日志泄漏隐患）

- **位置**：
  - `crates/app/src/routes/settings.rs:55`：`UpdateMapBody` 上 `#[derive(Debug, Deserialize)]`，含 `amap_key`、`amap_security_code` 明文字段；
  - `crates/workflows/src/settings_admin.rs:106-114`：`UpdateMapSettingsRequest` 派生 `Debug`，含 `amap_key`、`amap_security_code`；
  - `crates/workflows/src/settings_admin.rs:136-144`：`PaymentValues` 派生 `Debug`，含 `wechatpay_api_v3_key`。
- **对比证据**：同一批新增的 `UpdateMiniprogramBody`（`routes/settings.rs:43`）与 `UpdateMiniprogramSettingsRequest`（`settings_admin.rs:95`）刻意没有派生 `Debug`；`StaffLoginBody` 手写脱敏 `Debug`（`crates/app/src/routes/auth.rs:29-35`，`password` 输出 `<redacted>`）；`EncryptedSecret`（`secrets.rs:32-40`）、`SecretCipher`（`secrets.rs:49-56`）、`SecretRecord`（`modules/src/settings.rs:78-88`）、`Config`（`config.rs:502-516`）也都做了手写脱敏 `Debug`。这三处明显是遗漏而非统一设计。
- **当前实际暴露评估**：检索全仓未发现对这三个类型使用 `{:?}`/`?` 打印的代码路径；HTTP `TraceLayer` 不记录请求体；本次实测在 `RUST_LOG=debug` 下执行完整写入/报错流程，日志中明文凭据 **0 命中**。因此属潜在 footgun（未来开发者在错误分支加一行 `tracing::debug!(?request, ...)` 就会把支付密钥/地图密钥写进日志），定 P2。
- **建议修复**：移除这三处 `Debug` 派生，或仿照 `SecretRecord` 手写只输出 `has_amap_key`/`amap_key_chars`（长度或布尔存在性）的脱敏 `Debug`，绝不含值本身。

#### P2-3 `ensure_settings_manage` 只排除 `Customer` 而非限定 `Staff`，且用例层 403 不落 `access.denied`

- **位置**：
  - `crates/workflows/src/settings_admin.rs:964-970`：`if session.session.identity_kind == IdentityKind::Customer || !session.group.has_permission(...)` 只拒绝 `Customer`；
  - 路由 `require_settings_manage`（`crates/app/src/routes/settings.rs:190-203`）与 `PermissionGroupView::authorize`（`crates/modules/src/identity.rs:346-355`）只检查权限码，不检查身份类型；
  - 对比同项目“仅 Staff”口径：`update_permissions.rs:163-186` 与 `sessions.rs:666-672` 的引导授予限制是“含任何 `kind <> 'staff'` 成员即拒”；`crates/app/src/routes/admin.rs` 中 `require_staff_audit_view``crates/app/src/routes/admin.rs:207` 起 `require_staff_audit_view` 对 `audit.view` 也显式要求 `IdentityKind::Staff` 并记录 `access.denied`。
- **实测证据**（通过超级用户 SQL 直接构造持有关系后走真实 HTTP）：
  - `salesperson` 身份在持有 `settings.manage` 权限组（含 `staff_credentials.group_id`）时，GET `/admin/settings/shop?group=shop` → **200**；
  - `courier` 身份在同条件下 GET 设置 → **200**，PUT 小程序设置 → **200**；
  - `customer` 身份在同条件下 GET 设置 → 被用例层拒为 **403**，但因拒绝发生在 workflow 内而非路由 `require_permission_with_entry` 内，**`access.denied` 新增 0 条**（实测查询该 customer 身份对应用户的 `access.denied` 审计计数为 0）。
- **当前可达性评估**：**现阶段无法经 HTTP API 触达**。全仓非测试 Rust 代码中对 `staff_credentials` 的写 SQL 只有 `UPDATE staff_credentials SET last_login_at = now()`（`crates/adapters/src/repositories/sessions.rs:462`），没有任何 HTTP 接口能插入 `staff_credentials` 或修改 `group_id`；且通过 HTTP 引导授予 `settings.manage` 会被非 Staff 组检查拦截。因此只有 DBA 直接改库把非员工身份塞进员工权限组时才会出现，属**纵深防御一致性缺口**（与 0024 `salesman.manage` 的既有写法相同）。
- **建议修复**：把 `ensure_settings_manage` 的身份条件收紧为 `session.session.identity_kind != IdentityKind::Staff`；最好把身份类型检查上移到路由 `require_settings_manage`（拒绝时走统一的 `access_denied_workflow().record(...)`，保证非 Staff 持码尝试同样落 `access.denied`），或在 workflow 403 分支补记 `access.denied`。这样未来若开放员工/权限组成员关系管理 API，也不会留下权限口径缝隙。官方 HTTP 测试也可补一条非 Staff 身份持码拒绝用例（见 P2-5b）。

#### P2-4 OpenAPI 声明 Cookie `pcSession` + `CsrfToken` 与服务端实际 Bearer-only 实现不一致（`clear` 的前向 CSRF 风险）

- **位置**：
  - `contracts/openapi.yaml:10325-10326`（GET 的 `security: - pcSession: []`）、`:10366-10369`（shop PUT 的 `pcSession` 与 `CsrfToken` 参数引用）、`:10455-10459`（mini PUT）、`:10526-10530`（map PUT）；
  - 实际鉴权 `crates/app/src/routes/extract.rs:29-36` 只认 `Authorization: Bearer`；`crates/app/src/router.rs:886` 未挂 CSRF 中间件；`crates/app/src/routes/settings.rs` 未校验 `CsrfToken` 头。
- **当前实际风险判定（重要）**：如 §4.4 所述，现有模型下**不可实际利用**：Cookie 凭证不被服务端接受（实测 Cookie-only 全 401），浏览器跨站无法自动附带 `Authorization` 和 `Idempotency-Key` 头，响应无 `Access-Control-Allow-Origin`，且旧 `clear` 幂等键重放只回缓存不会二次删除。OpenAPI 的 `pcSession` + `CsrfToken` 是全仓 86 个写接口共有的存量契约约定（为 PC 前端 Cookie 会话预留），并非 0025 新引入的独立漏洞。
- **前向风险与建议**：契约文档与实现不一致，且契约声明了服务端并不校验的 `CsrfToken` 头，容易给后续前端联调或安全审计造成“已有 CSRF 防护”的错觉。一旦后续 B4/PC 前端按契约切换为 Cookie（`pcSession`）携带会话，若没有同步上线服务端 CSRF 中间件，`PUT /admin/settings/*`（含 `clear` 清除支付/小程序/地图凭据）将全部暴露于跨站请求伪造。建议在契约描述中注明“当前实现仅 Bearer，Cookie+CSRF 随 PC 会话接入生效”（或提前实现 CSRF 校验），并把“启用 Cookie 会话前必须通过 CSRF 负向测试”设为 B4/PC 接入的合入门禁。

#### P2-5 审计字段一致性与 HTTP 回归测试覆盖小项

- **(a) `secret.updated` 的 `object_type` 单复数与 `object_id` 空值影响按对象检索**：
  - 位置：`crates/workflows/src/settings_admin.rs:884`（`AuditEntry::ok("secret.updated", "app_secret", None)`）。
  - 实测直查 `audit_logs`：所有 `secret.updated` 行的 `object_type:object_id` 均为 `app_secret:NULL`，而真实表名是复数 `app_secrets`（`settings.updated` 用的是正确的 `"shop_settings", Some(1)`，`:446`）。审计后台若按 `object_type='app_secrets'` 或按对象定位查询会漏掉凭据变更，只能改查 `after_data->>'field'`。
  - 附带小不一致：支付段刚写入新密钥的 PUT 响应与当次 `settings.updated` 审计快照中，`wechatpay_api_v3_key_updated_at` 被硬编码为 `null`（`settings_admin.rs:411-417` 构造 `payment_secret_meta` 时 `updated_at: None`），而紧接着 GET 同一端点返回真实 `updated_at` 时间戳（契约类型允许 `null`，故不违反 schema）。
  - 建议：`object_type` 改为 `"app_secrets"`（`object_id` 为 bigint 可保持 `None` 并继续用 `after_data.field` 区分具体凭据）；写入分支返回的 `SecretView` 带上新写入记录的实际 `updated_at`（或直接查询一次 upsert 返回行）。
- **(b) `settings.manage` 专项 HTTP 集成测试覆盖可补齐**：
  - 位置：`crates/app/tests/b3_settings_credentials.rs:1252` 的 `settings_manage_forbidden_and_bootstrap_grant` 对无权限 403 只抽测了部分端点（未逐一覆盖 GET map、PUT miniprogram、`group=payment` 的 GET/PUT 等全部组合），且对 `settings.manage` 未单独写 HTTP 级的“普通持有者不得转授 403”和“非 Staff 目标组引导授予 403”两条用例（通用机制已由 `update_permissions.rs` 单测及 `audit.view`、`salesman.manage` 的集成用例覆盖）。
  - 本次我们已在真实运行的服务上用独立 HTTP 探针把这些组合全部实测通过（含上述两条引导拒绝与全部 10 个端点/分组组合的 403 + `access.denied`），逻辑本身无缺陷；建议把这些断言固化进 `b3_settings_credentials.rs`，防止未来改路由守卫或权限集合时出现回归。

---

## 6. 其他已核实无误但值得知晓的设计事实（非问题）

1. **`SENSITIVE_PERMISSIONS` 常量用途**：主要用于拒绝审计 `permission.change.denied` 中列出本次涉及的敏感码（`audit_denied`），成功变更本身已有固定 `permission.change` 审计（`update_permissions.rs` 中 `run` 同事务写审计并 bump `auth_version`、发出 `permission.changed` outbox），不存在“敏感权限变更不记审计”的问题。
2. **`miniprogram` / `map` 的审计动作分工**（与 OpenAPI 描述完全一致）：
   - 小程序 PUT 写 `app_id` 时记 `settings.updated`（group `miniprogram`，`confirmation="explicit"`），写/清 `app_secret` 时记 `secret.updated`；
   - 地图 PUT 只涉及凭据，写/清每个凭据各记一条 `secret.updated`（含 `field`/`operation`/`masked`/`configured`）；
   - 只提交空变更集（无字段、无 `clear`）会返回 422（`settings_admin.rs:543-548`、`:730-735`），与契约“至少提交一项变更，否则 422”一致。
3. **读接口在 `AppState` 未配置 cipher 时的表现**：`get_shop_settings` 对 `shop`/`trade` 段不需要 cipher（`settings_admin.rs:187-189`），对 `payment` 段与 mini/map 读取会调用 `self.cipher()?` 在 `None` 时返回静态 500（`:191`、`:504`、`:871-875`），同样是 fail-closed。
4. **会话令牌解析与即时失效**：`load_session` 每次请求实时查库（`crates/adapters/src/repositories/sessions.rs:118-145`，无进程内缓存），比对 `COALESCE(principal_auth_version.auth_version, s.auth_version)` 与会话快照版本；权限变更 bump `auth_version` 后旧令牌立即 401（本次实测验证）。

---

## 7. 合入后非阻塞跟进优先级建议

1. **优先（下一小补丁）**：补支付 `current_password` 失败限流与失败审计（P2-1），同步去掉 `current_password` 的 `.trim()` 截断（`:271-275`）；给 3 个含明文结构体去掉/脱敏 `Debug`（P2-2）；`ensure_settings_manage` 收紧为 `Staff` 并补 `access.denied`（P2-3）。
2. **随后顺手修**：`secret.updated` 的 `object_type` 改为 `"app_secrets"`、补写后响应的真实 `updated_at`，并把本次实测的权限负向组合固化进 `b3_settings_credentials.rs`（P2-5）。
3. **跨批次门禁（B4 / PC 前端 Cookie 会话接入前）**：处理 OpenAPI `pcSession`/`CsrfToken` 与实现的口径一致化，接入 Cookie 会话前必须同时上线服务端 CSRF 校验并通过跨站负向测试（P2-4）。
