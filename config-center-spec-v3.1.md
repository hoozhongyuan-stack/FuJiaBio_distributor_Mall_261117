# 福家 B2B 分销商城 · 配置中心与微信支付/小程序交付规格 **v3.1（合并重写版）**

| 项 | 内容 |
| --- | --- |
| 版本 | **v3.1**，2026-12-28；在 v3 基础上**合并重写**（不是叠加补丁）：删除全部被 Z-01～Z-08 推翻的段落与互斥旧文，统一状态码、字段、文件与 SQLSTATE 引用 |
| 取代关系 | 本文件**整体取代** `config-center-spec.md`(v1)、`config-center-spec-v2.md`、`config-center-spec-v3.md`；旧文件仅作历史追溯，实施与验收**只以本文件为唯一规格来源**。v3 中「以 v2 为准」一类句子全部失效，不存在跨版本按优先级猜的条款 |
| 安全配套 | **`AGENTS-R9-revision-v1.0.md`（编号 AGENTS-R9-REV-20261228-01 v1.0，定稿待三方签署）**；入库秘密闭集、AAD、readiness、旧端点、C1–C8、签字与 hash 规则以该文件为准；本规格不再出现「R9 六条件」「六项条件清单」等平行提法 |
| 代码基线 | 仓库 `/workspace/FuJiaBio_distributor_Mall_261117-h23kpjrq`，HEAD `921600e`（代码内容等同安全评审基线 `3ce24e3`；`86c4fef/921600e` 仅收录规格 md，无代码变更）；迁移末号 **0030**，本包新增 **0031–0034** |
| 评审输入 | `config-center-security-review.md`（B/NB）、`config-center-v2-security-rereview.md`（RB-01～07、RN-01～15）、`config-center-v3-security-review.md`（**Z-01～Z-08**） |
| 编号保留 | 接口保留 **E1–E15**（新增收口端点编号 **E0、E2-V、E-IMP**，不重排）；迁移保留 **0031–0034**；证据保留 **EVID-01～13**；AC 按域分组并在 R6 给出唯一状态/错误码/SQLSTATE |
| 硬约束 | 不改仓库既有业务代码的范围以本规格 R2/R4 列出的改动点为限；本规格文档任务本身不改仓库代码、不动 `docs/walkthrough` |

**阅读顺序**：R0 处置总表 → R1 权限/入口/幂等 → R2 数据模型与迁移 → R3 领域规则 → R4 接口契约（错误码唯一目录在 R4.0）→ R5 发布回滚 → R6 验收 → R7 交付 → R8 决策 → R9 待拍板 → R10 索引。

---

# R0. 处置总表与已拍板口径

## R0.1 解释规则（消除互斥）

1. 本文件内同一事项只有一条有效规则；若历史版本、历史评审回应或 AGENTS 旧登记与本文件冲突，**以本文件 + 已签署的 AGENTS-R9 v1.0 为准**；被替换的 AGENTS 句段的合入动作见修订书 §6.4。
2. 每个 HTTP 负向 AC 在 R6 中只对应**一个 HTTP 状态 + 一个顶层 `code`**；每个数据库负向 AC 只对应**一个 SQLSTATE**（`42501` 权限不足 / `42703` 列不存在 / `23505` 唯一冲突 / `23514` CHECK 冲突 / `55P03` 锁超时 / `40P01` 死锁）。错误码目录是 R4.0 的唯一表，正文出现的每个 `code` 都必须能在该表查到独立 `AppError` 变体映射；`VALIDATION_FAILED`（现码 `AppError::Validation` 固定 code）只用于请求体/字段校验与现码密码错误，**新业务错误一律使用独立 code 与独立变体**。
3. 本文件引用的每张表、列、文件、路由、环境变量都必须在基线仓库存在，或在 R2/R4/R5 中明确标注「**0031–0034 新增**」「**本包新增环境变量**」；禁止引用不存在的文件（如 v3 误写的 `crates/workflows/src/payments/customers.rs`，真实位置是 `crates/adapters/src/repositories/customers.rs`）与不存在的列（如 `payments.wechat_mch_id/effective_appid/serial_no/config_revision` 中的身份列；`config_version` 列是 R2.2 新增且仅作排序/诊断，不承载历史密钥）。

## R0.2 用户已拍板口径（2026-12-28，直接执行，不再作为待定项）

| # | 拍板事项 | v3.1 落点 |
| --- | --- | --- |
| D-拍1（Z-01） | 修订书 **LEO/安全/运维三方批准签字生效**；后端、设计为**知会**，不阻断 C1；「有条件同意」必须先把条件并入正文升版、经三方重新确认后才生效；文件编号与 SHA-256 绑定保留 | 修订书 v1.0 §1.2、§9；本文件 R7-M1-0、R9-P14 |
| D-拍2（P1） | 现在只**冻结角色、责任人与收尾流程**；具体实施组与客户负责人专用 Staff 组名单（组 ID/成员）在**首次带外授权执行前**由 LEO 书面给出即可，不阻塞编码 | R1.3；R9-P1 |
| D-拍3（D15/RB-04/Z-05） | 首版收敛：初始化绑定只发生在无任何成功交易、无未结支付/退款、`online_pay_enabled=false` 时，因此**初始化绑定后不存在需按旧商户密钥处理的已支付单**；query/refund/回调**统一使用当前同身份快照 lease**；删除「按单历史密钥 lease」「payments 身份列/秘密历史」全部表述；改写 AC-SNAP-05⑤ 与 AC-RB04-04；退款未结集合按真实 CHECK `pending/processing/unknown` 且限定 `channel='wechat'` | R3.3；R4.1-E15；R6 AC-RB04-04/AC-SNAP-05 |
| D-拍4（Z-02 入口） | ① 旧 `/miniprogram` 按**方案 A = 410 `SETTINGS_LEGACY_WRITE_REMOVED`**；方案标签全文统一 **A=410、B=转调草稿（本包不实现，仅留历史定义）**；② 旧 `/shop` **仅保留非密 shop/trade 字段既有写入**，支付组字段一律 **410 `SETTINGS_LEGACY_WRITE_REMOVED`**（整请求拒绝、不部分写入）；③ `/map` 高德两密钥纳入新凭据流程，作为**独立秘密组 `map`**：补进草稿闭集（5 个 `(group,field)`）、AAD 常量表、修订书 §3.2、R2.5 GRANT 矩阵与 AC；旧 `/map` PUT 同样 410，禁止绕过密码与 HMAC | R1.4；R2.2/R2.5；R3.1；R4.0/E0；R6 AC-RB01 |
| D-拍5（P6） | 太阳码缓存 TTL **固定 30 天 = 2592000 秒**，删除运营可配 300–2592000 的全部表述（含系统设置项、DTO、校验、UI 控件） | R3.7.4；R4.2；R6 AC-SUN2-05 |
| D-拍6（Z-03） | 按报告推荐二选一的 **(a)**：**更新 `migrations/verify/0025_admin_settings_and_secrets_assert.sql` 为终态新不变量**（`b2b_ro` 对 `app_secrets` 无 SELECT 等），**保留 `migrations/verify/0025_upgrade_assert.sql` 的 0025 阶段历史语义**；同步修订书 C5 | R2.1-6；R2.6；修订书 §7-C5；R6 AC-RB02-05 |

报告第五节 A 中其余需 LEO 确认项的状态：**A1（P1 口径）= 已按 D-拍2 选 (a)**；**A2（批准人数）= 已按 D-拍1 定**；**A3（shop/trade/map 范围）= 已按 D-拍4 定**；**A4（D15 解释）= 已按 D-拍3 定**；**A5（0400 范围）仅在签字失败触发 0400 时才需拍板**（修订书 §8.5 已列清单）。故签字成功路径下，开工前已无新增 LEO 决策，仅剩**完成三方签署与 hash 归档这一外部动作（P14）**。

## R0.3 Z-01～Z-08 处置总表（v3.1 状态与落点）

| Z | 阻断摘要 | v3.1 处置 | 主落点 | 验收 |
| --- | --- | --- | --- | --- |
| **Z-01** | 签字未发生；三方批准 vs 五方全签矛盾；readiness AC 与规则相反；前置迁移范围 0031–0034 与 0031/0032/0034 不一致 | 修订书升 **v1.0**：三方批准生效、后端/设计知会不阻断、有条件同意并入升版才生效、hash 绑定；readiness 明确不解密（AC-RB07-02 重写）；blocked 范围统一为「0031–0034 中涉秘密对象与秘密端点」，非密工作允许并行（修订书 §1.3） | 修订书 v1.0 §1.2/§5/§9；本文件 R7-M1-0、R9-P14 | AC-RB07-01～03、EVID-13① |
| **Z-02** | A/B 标签打架；`/shop` shop/trade、`/map` 装不进草稿模型；回滚未强制关 `online_pay_enabled`；写栅栏两套口径；b3 测试与 `PUBLIC_BASE_URL` 适配缺失 | 标签唯一 A=410/B=转调（不实现）；`/shop` 保留 shop/trade、支付组 410；`map` 成为第四草稿组（两秘密字段）；E2-V 同事务强制 `online_pay_enabled=false`+`payment_source_mode='env'`；栅栏拆 **F1 滚动 / F2 回滚维护** 两模式；R2.6 列出 b3 七个测试函数改写清单与 `PUBLIC_BASE_URL`/`IDEMPOTENCY_HMAC_KEY` 测试注入 | R1.4、R1.5；R2.6；R4.1 E0/E2-V；R5.2 | AC-RB01-01～04、AC-LEGACY-01～06、AC-CI-01 |
| **Z-03** | 0025 断言文件处置互斥；GRANT 三处不一致且缺 `payment_config_meta`（该表不存在，删除引用）；`b2b_ro` 是 NOLOGIN，SET ROLE 方法写错 | 按 D-拍6 更新终态 assert、保留 upgrade assert；R2.5 给出**对象×角色×特权**唯一 GRANT 矩阵（含公钥表、绑定表、草稿/状态/修订表、缓存表，逐列）；删除全部 `payment_config_meta` 引用（`source_mode` 落 `shop_settings.payment_source_mode` 新列）；AC 统一为超级用户会话 `SET LOCAL ROLE`，且 SET ROLE 成功后只捕获目标 SQLSTATE | R2.1-6、R2.2、R2.5、R2.6；R6.1 | AC-RB02-01～05 |
| **Z-04** | R3.8.5 草稿为门禁背书；跨组 `groups` 无请求字段；三套指针列；快照缺字段/小程序凭据来源不一/能力位两名；attestations 四套契约；clear 字段错列（多 previous、漏 active APIv3）；错误信封 details 类型/密码码值/码表不全 | R3.8.5 删除，门禁只认 active（R3.4.5）；`PublishRequest.groups?: string[]`（1–2 组，跨组原子）；指针**仅** `settings_group_state` 一组，删除 `shop_settings.draft_revision/active_revision` 与 `payment_config_meta` 指针；R3.2 定义唯一 `ConfigSnapshot`（含 `online_pay_enabled` 与 `miniprogram` 租约），能力位统一 `wechat_login_v4a_ready`；attestations 唯一契约 R3.5（5 个枚举键 + 必填表 + 唯一 422 `ATTESTATION_INVALID`）；clear 闭集修正（删 previous/previous_clear，补 `api_v3_key_clear`，previous 纯服务端）；R4.0 信封按现码 `details: Vec<FieldError>`，密码错误统一 422 `VALIDATION_FAILED`，错误码目录补全新码且一码一映射 | R3.1、R3.2、R3.4.5、R3.5；R4.0/R4.2；R6 AC-RB03/AC-ATTR | AC-RB03-01～07、AC-ATTR-01～04 |
| **Z-05** | 当前快照 lease 与按单历史 lease 并存；`payments` 假身份列；退款状态/渠道错误；下单与发布锁顺序、锁内重读缺失 | 按 D-拍3 全量改写：R3.3 身份锁定状态集合、advisory 常量锁与 `pg_advisory_xact_lock_shared` 顺序、锁内捕获快照/版本变化即 409 重试；`payments` 仅新增可空 `config_version`（诊断/排序，非密钥历史）；退款集合 `channel='wechat' AND status IN ('pending','processing','unknown')`；删除历史密钥 lease；AC-RB04-04 与 AC-SNAP-05⑤ 重写为「同身份当前 lease + 错配回调 401/400 拒绝」 | R3.3；R2.2；R4.1-E14/E15；R6 | AC-RB04-01～06、AC-SNAP-05 |
| **Z-06** | 草稿 field 3 短名 vs 4 长名、`sun_code` 混入、无 field CHECK、AAD 拼接失真；修订书举例不穷举 | 闭集统一为 **5 行** `(group,field)`（含 `map` 两字段），DDL 表级 CHECK 与代码常量双向一致；AAD 一律查常量表（R2.2-2/R3.1.6）；修订书 §3.2 同步穷举表 | R2.2-2、R3.1.6；修订书 §3.2 | AC-DRAFT-03、AC-RB02-02 |
| **Z-07** | 平台公钥全量替换差集/遗漏语义未定；`rotated_at` 锚点歧义且可被 UPDATE；`now()` 与回调时间戳冲突；AC-KEYS-05 悬空 | R3.4.3 冻结差集规则（按 `key_id`：未变行不动；新 key 启用锚 `:enabled_at`；旧 current 行自动写 `retired_after=:enabled_at+窗口`；省略不等于立即摘除，泄露须显式 `emergency_retire_key_ids`）；`rotated_at` 移出列级 UPDATE 白名单；`retired_after timestamptz NOT NULL DEFAULT 'infinity'`（禁 NULL）；选 key 双条件 `ts ∈ [not_before,retired_after)` 且 `abs(now-ts)≤300s`；新增 AC-KEYS-05～08 并修正 R0/R10 索引 | R3.4.3；R2.2-4；R6 AC-KEYS-01～08 | AC-KEYS-05～08 |
| **Z-08** | disabled 身份查询顺序不可达（先查 active 再补建撞 23505）；回滚后「锁内重查」矛盾；`SessionView` 字段名错；客户级 `online_pay_enabled` 漏夹具/门禁 | R3.8.1 固定查询顺序（先不带 status 查 `(user_id,kind='customer')`：active 用、disabled→403、无行才插入）；23505 在事务外捕获→**新事务**按 `(app_id,openid)` 重查，最多 3 次；会话字段统一 `view.session.identity_id`；`own_customer_id` 拆三个新错误变体；AC 夹具补 `customers.online_pay_enabled=true` 并区分报价交集门与支付直连门 | R3.8；R3.2.4；R4.0；R6 AC-RB06/AC-V4A-07 | AC-RB06-01～06 |

## R0.4 RB-01～07 与 RN-01～15 状态速览（详细索引见 R10）

- **RB-01**：R1.4/R1.5/R2.6/R5.2 + E0/E2-V，AC-RB01-01～04、AC-LEGACY-*。
- **RB-02**：R2.5 唯一 GRANT 矩阵 + R2.1-6 终态断言 + R6.1 SET ROLE 方法，AC-RB02-01～05。
- **RB-03**：R3.1 状态机 + R3.2 单快照/单事务 + R3.5 attestations，AC-RB03-01～07。
- **RB-04**：R3.3 身份锁定与当前 lease（D-拍3），AC-RB04-01～06。
- **RB-05**：R1.6 独立 HMAC 密钥、固定 TTL、`expires_at` 测试，AC-RB05-01～03。
- **RB-06**：R3.8 登录/身份/客户资格，AC-RB06-01～06。
- **RB-07**：AGENTS-R9 v1.0 三方签署 + C1–C8 + hash（外部动作 P14），AC-RB07-01～03。
- **RN-01～15**：冻结值/公式与落点见 R10.2，全部在 R1–R6 正文落地，无悬空项。

---

# R1. 权限、临时授权、旧入口、写栅栏与幂等

## R1.1 身份与权限矩阵（唯一表）

现码事实：权限模型为 `permission_groups.permissions text[]`（`migrations/0002_session_permission_ratelimit.sql:40-41`），成员经 `staff_credentials.group_id` 挂组；所有设置端点在路由层先过 `IdentityKind::Staff` 双守卫（`crates/app/src/routes/settings.rs` 的 `require_settings_manage`）。本包新增权限码 **`settings.credentials.manage`**：

- 加入 `PERMISSION_CODES` 与 `SENSITIVE_PERMISSIONS`；**永不加入** `BOOTSTRAP_GRANTABLE_PERMISSIONS`；迁移 **不回填**任何组。
- 委派规则（RN-01，无条件生效）：向目标组授予 `settings.credentials.manage` 时，服务端必须校验目标组**全部成员身份均为 Staff**（目标组含非 Staff 身份即 403 `FORBIDDEN` 并写 `permission.change`（`result="failed"`、`change="grant_delegation_denied"`），不再以「目标组是否含引导码」为前提）；禁止修改本人所在组（403）；引导管理员自身无该码时不能自行授予，只能由当前持有人转授或走 R1.3 带外临时授权。
- 所有 `/admin/settings/*`（含 E0/E2-V/E2-D/E2-P/E2-X/E2-R/E-IMP/E4/E5/E6/E7 与旧 GET）在路由层与用例层各做一次 Staff 检查；非 Staff 即使组内有权限码也返回 **403 `FORBIDDEN`** 并写 `access.denied`（两个触发场景审计动作不同：委派命中非 Staff 组写 `permission.change`（`result="failed"`、`change="grant_delegation_denied"`）；端点 Staff 守卫失败写 `access.denied`）。

| 端点/操作 | 非密 `settings.manage` | `settings.credentials.manage` | 附加强认证 |
| --- | --- | --- | --- |
| E1/E7 状态与能力 GET | ✅ | ✅（任一） | Staff |
| `GET /admin/settings/{miniprogram,map,shop}` 旧只读 | ✅ 维持现状 | ✅ | Staff |
| 旧 `PUT /shop?group=shop\|trade`（R1.4 保留） | ✅ 维持现状（confirm/幂等按现码） | — | 按现码（shop/trade 不要求密码） |
| 旧 `PUT /miniprogram`、`PUT /map`、`/shop` 支付组 | **不适用：路由层固定 410**（在权限裁决前由收口中间件返回，R1.4） | 同左 | 同左 |
| E2-D `group=sun_code`（全非密） | ✅ | — | `confirm=true`、`Idempotency-Key` |
| E2-D `group=map/miniprogram/payment` 任何含秘密或 `*_clear` 的写 | — | ✅ | `confirm=true`+顶层 `current_password`+`Idempotency-Key`+草稿 CAS |
| E2-D `payment` 组仅非密字段（如 `pay_timeout_minutes` 不在此组；本组非密为 `notify_url` 等） | — | ✅（支付组整组按敏感组处理） | 同上 |
| E2-P 发布（payment/miniprogram/map 组） | — | ✅ | `settings.credentials.manage` + `current_password` + `confirm=true` + `Idempotency-Key` + `expected_version` |
| E2-P 发布（`sun_code` 组，该组无秘密） | ✅ `settings.manage` 即可 | — | 仍需 `confirm=true`+`Idempotency-Key`+`expected_version`；**不要求** `current_password`（R1.1 唯一例外） |
| E2-X 丢弃草稿 | — | ✅（`sun_code` 组允许 `settings.manage`，同 E2-P 例外） | confirm+密码（敏感组）+幂等+`expected_version` |
| E2-R 回滚生成草稿 | — | ✅ | 同 E2-D |
| E2-V env 回切 | — | ✅ | confirm+密码+幂等+`expected_version` |
| E-IMP env 导入 | — | ✅ | confirm+密码+幂等 |
| E4 连通性测试 | 仅当请求显式 `checks=["c5"]` 且无其他项、`target` 缺省/`active` 时允许 `settings.manage` | checks 省略、含 c1–c4 任一项或敏感探测时整请求要求 | 独立限频；`target="draft"` 与 `checks` 含 `"c5"` 同现 → **422 `REQUEST_FIELD_UNKNOWN`**，`details:[{field:"checks",reason:"c5_active_only"}]` |
| E5 小程序/太阳码测试（含 `sun_code_preview` 试生成） | — | ✅（出码涉 AppSecret 与微信外呼） | 独立限频；R3.7 |
| E6 reload | — | ✅ | `Idempotency-Key`；`expected_version` 仅可选提示，不做阻塞 CAS |
| E8 审计查询 | `audit.view`（P9 定边界） | — | Staff |
| E9/E10/E11/E13/E14/E15/E12 | 见 R4.1 各行（公开/客户/业务员/微信签名/内网） | — | — |

注：`sun_code_preview` 是 E5 的 check 枚举值之一（与 `c1` 并列），权限行即上表 E5；不得在别处再引用未定义的权限动作名。

## R1.2 强认证、密码校验与限频（唯一映射）

1. 顶层 `current_password` 为可空字符串（传输层可选，避免缺字段先被 serde 422 成别的文案）；用例层对敏感操作统一调 `confirm_current_password`（`crates/workflows/src/settings_admin.rs:979`）。
2. **缺失或不匹配均为现码行为：HTTP 422 + `code:"VALIDATION_FAILED"`**，`details` 为数组：缺失 `[{field:"current_password",reason:"required"}]`；错误 `[{field:"current_password",reason:"incorrect"}]`。不新增 403 `PASSWORD_INCORRECT` 码（v3 旧表的 403 写法作废）。
3. 限频沿用现码：同一 `settings.confirm:<identity_code>` 主体 60 秒窗口内前 10 次错密码返回 422（计入 `rate_limit_counters`），第 11 次起 **429 `RATE_LIMITED`** 并带 `retry_after_seconds`；成功校验不清除计数（与现码一致，测试 `password_attempt_rate_limit_returns_429_and_audits_denied` 改写后期望不变）。
4. 密码不 trim（测试 `password_confirm_does_not_trim_leading_or_trailing_spaces` 保留）；Argon2 校验在数据库事务外执行。
5. 审计：拒绝写 `settings.confirm.denied`（result=failed，载荷只允许 `reason_code` 闭集 `required/incorrect/locked` 与 `retry_after_seconds`，**绝不记口令与口令长度**）；端点 Staff 守卫拒绝写 `access.denied`；委派拒绝统一写 `permission.change`（`result="failed"`，载荷 `change` 取 `grant_delegation_denied`/`revoke_delegation_denied`，动作名 `permission.change.denied` 废弃）。

## R1.3 P1 交付期临时授权：角色、责任人与收尾事务（名单延后）

**已冻结的是机制、角色与流程；具体组 ID/组名/成员名单在首次带外授权执行前由 LEO 书面给出（D-拍2，R9-P1），后端按参数化 `group_id`/变更单号实现，不等待名单。**

1. **角色**：
   - 实施组 `IMPL_GROUP`：交付期临时持有 `settings.credentials.manage` 的纯 Staff 权限组（成员=实施工程师个人 Staff 身份）；
   - 客户负责人专用组 `CUSTOMER_OWNER_GROUP`：客户方负责人的纯 Staff 组，验收后长期持有该码（或按客户书面制度回收）。
   - 两组都必须满足 R1.1 的「纯 Staff 成员」约束；组不存在或含非 Staff 身份时带外授权脚本拒绝执行。
2. **首次授予（带外，不经后台 API）**：由具备 DB/部署权限的运维执行受控 CLI/SQL 脚本（变更单号、批准人、到期时间必填），在一个事务内：
   - `UPDATE permission_groups SET permissions = array_append(permissions,'settings.credentials.manage'), updated_at=now() WHERE id=:IMPL_GROUP AND NOT ('settings.credentials.manage' = ANY(permissions));`
   - 对该组全部成员的 **Staff `identity_id`** 调 `principal_auth_version` 的标准 UPSERT 原语（`crates/adapters/src/repositories/sessions.rs:288-295`：`INSERT INTO principal_auth_version(identity_id,auth_version) VALUES ($1,2) ON CONFLICT (identity_id) DO UPDATE SET auth_version=principal_auth_version.auth_version+1, updated_at=now() RETURNING auth_version`；**主键是 `identity_id` 不是 `user_id`**，无行身份靠该 INSERT 建行，禁止只做 UPDATE）；
   - 写审计 `permission.change`（载荷见 R3.6.2，`change="grant_temporary"`、`change_ticket`、`expires_at`、前后 `permissions` 数组）。
3. **验收前置**：客户负责人专用组 `CUSTOMER_OWNER_GROUP` 经同样带外流程获得该码后，由该组账号在生产/类生产环境完成 R6 全部 AC 与 EVID-13 证据复核（含一次真实或沙箱商户小额联调，P11），确认可用。
4. **收尾事务（验收通过后一个事务，直接 SQL/CLI 也必须走同一脚本与审计）**：
   1. 校验 `CUSTOMER_OWNER_GROUP` 仍持有该码（否则中止，不得撤实施组）；
   2. 从 `IMPL_GROUP` 的 `permissions` 移除该码：`UPDATE permission_groups SET permissions = array_remove(permissions,'settings.credentials.manage'), updated_at=now() WHERE id=:IMPL_GROUP;`
   3. 对实施组**全部成员的 Staff `identity_id`** 逐个执行第 2 步的 UPSERT bump（提交后下一请求会话版本比对失败，旧 Bearer 立即失效，无需批量 revoke sessions）；
   4. 写**一条**审计 `permission.change`，载荷 `change="revoke_temporary"`、`group_id=:IMPL_GROUP`、`permission_code="settings.credentials.manage"`、`before_permissions`/`after_permissions` 全量数组、`change_ticket`、`revoked_by`、`customer_owner_group_id=:CUSTOMER_OWNER_GROUP`；**不再使用** `settings.credential.revoke_temporary` 等其他动作名（v3 的多名并存作废，动作闭集以 R3.6.2 唯一表为准）；
   5. 事务后校验（同一脚本输出，供 EVID-13②）：`NOT EXISTS (SELECT 1 FROM permission_groups WHERE id=:IMPL_GROUP AND 'settings.credentials.manage' = ANY(permissions))` 为真；客户组持有为真；实施组每个 identity 的 `principal_auth_version.auth_version` 均大于授权前快照。
5. **迁移 0031 的 verify 终态断言**必须含全局初始态检查：`NOT EXISTS (SELECT 1 FROM permission_groups WHERE 'settings.credentials.manage' = ANY(permissions))`（迁移不回填；v3 旧稿「若存在权限目录表则断言无新行」会空转，作废——本 schema 没有权限目录表）。
6. 收尾后实施人员再操作须重新走第 2 步限时授权；若客户要求实施方长期托管，必须有**客户书面授权**（期限、责任人、审计可见性、撤销条款）归档 EVID-13②，否则不得保留该码；长期托管不改变收尾事务的默认执行。

## R1.4 旧 HTTP 入口收口（方案 A 冻结；方案标签全文唯一）

**标签定义（不得再交换）**：**方案 A = 旧路由固定返回 410 `SETTINGS_LEGACY_WRITE_REMOVED`；方案 B = 旧路由内部转调草稿用例（本包不实现；仅作为未来升版备选的历史定义，任何文档/工单不得再写「默认 B」「后端 M1 选 A/B」）。** 本包按用户拍板执行 A，并对 `/shop` 做字段级保留：

1. **E0-1 `PUT /api/v1/admin/settings/miniprogram`**（基线 `router.rs:172-174` → `routes/settings.rs::update_miniprogram_settings`）：
   - 在路由层最前置的收口中间件直接返回 **410**（不进入 body 解析、不查会话权限；未认证请求同样 410，避免以状态码探测路由）；响应为 R4.0 信封：`code="SETTINGS_LEGACY_WRITE_REMOVED"`、`message="该直写入口已废止，请使用草稿/发布接口"`、`details=[{field:"<body 中出现的字段或 *>", reason:"moved_to_draft_publish_flow"}]`、顶层 `request_id`。
   - 旧 `GET /api/v1/admin/settings/miniprogram` 保留（掩码只读视图，权限不变）。
2. **E0-2 `PUT /api/v1/admin/settings/map`**（基线 `router.rs` map 路由 → `update_map_settings`）：同样 **410 `SETTINGS_LEGACY_WRITE_REMOVED`**；高德 `amap_key/amap_security_code` 的唯一写入口为 E2-D `group="map"`（秘密闭集见 R2.2-2 与修订书 §3.2），旧 `GET /map` 保留。
3. **E0-3 `PUT /api/v1/admin/settings/shop`**（基线 `router.rs:172` 附近 → `update_shop_settings`，现按 `?group=shop|trade|payment` 与 body 分组）：
   - `group=shop` 或 `group=trade` 且 body **不含任何支付组字段**：保留现码既有写入路径与既有校验/审计/幂等行为（非密字段白名单以现码 `UpdateShopBody`/`settings_admin.rs` 为准：`shop_name/logo_key/address/business_hours/notice/auto_confirm_days/pay_timeout_minutes/cod_enabled` 等）；这些字段不迁入草稿模型，`settings_drafts` 也不设 `shop/trade` 组。
   - 出现以下任一情况，**整个请求在任何写库前拒绝：410 `SETTINGS_LEGACY_WRITE_REMOVED`**，`details[]` 逐字段 `{field, reason:"payment_fields_require_draft_publish_flow"}`，不发生部分写入：
     - query `group=payment`；
     - body 含支付组字段（无论 group 取值）：`wechat_mch_id`、`wechat_pay_app_id`、`wechat_mch_serial_no`、`notify_url`、`refund_notify_url`、`wechatpay_api_v3_key`、`wechatpay_api_v3_key_clear`、`wechatpay_mch_private_key_pem`、`wechatpay_mch_private_key_clear`、`platform_keys`、`online_pay_enabled`，以及任何以 `wechatpay_` 开头的未知字段（未知字段同时可按 R4.0 返回 `REQUEST_FIELD_UNKNOWN`；本入口优先 410 收口码，`details` 中同时给出 `unknown_field` 标记）。
   - `GET /shop?group=...` 全部保留。
4. 旧路由对应的 b3 集成测试必须按 R2.6 改写（不是删测试）：`miniprogram_and_map_secrets_encrypted_masked_and_decryptable` 中对两个旧 PUT 的 200/密文落库断言改为 410 断言 + 经 E2-D/E2-P 的新链路断言；`settings_shop_trade_payment_rw_audit_and_close_timeout_isolation` 中支付组直写断言改为 410、shop/trade 段保留。
5. 网关/nginx 层在滚动期可对同一路径加一层维护响应，但应用层 410 是契约本体；不得用网关 503 替代（503 仅用于 R1.5 写栅栏）。

## R1.5 写栅栏：F1 滚动模式与 F2 回滚维护模式（两套明确分离）

栅栏由部署侧配置 `SETTINGS_WRITE_FENCE=off|rolling|rollback`（env/运维开关，变更走运维流程并写运维审计；**不提供后台 API 修改栅栏**，避免锁死）。网关与应用中间件共同执行，响应统一 **503 `SETTINGS_WRITE_FENCE_ACTIVE`** + `Retry-After: 30` + R4.0 信封。

| 模式 | 触发场景 | 允许的请求 | 拒绝的写 |
| --- | --- | --- | --- |
| **F1 `rolling`** | 新版本灰度/滚动升级窗口 | 全部 GET/HEAD/OPTIONS、`/health/*`、`/metrics`（内网）、微信回调 E15、E9/E10/E11/E13/E14 等业务运行时接口；**所有配置写一律拒绝**：E0 旧 PUT、E2-D/E2-P/E2-X/E2-R/E2-V/E-IMP/E4/E5/E6 与旧 `/shop` 写 | 同左全部写 → 503 `SETTINGS_WRITE_FENCE_ACTIVE`（注意：被 R1.4 永久收口的旧路由在栅栏 off 时也是 410，栅栏 on 时优先 503；栅栏解除后恢复 410） |
| **F2 `rollback`** | 回退到旧镜像/维护恢复窗口 | F1 允许项 **+ 唯一配置写 `POST /admin/settings/shop/revert-env`（E2-V）**，且 E2-V 必须按 R5.2 在同事务把 `online_pay_enabled` 持久化置 false、`payment_source_mode='env'`；E2-V 仍过 Staff+`credentials.manage`+密码+幂等+CAS | 除 E2-V 外全部配置写（含 E2-P/E2-D）→ 503 |

- 栅栏响应不依赖数据库（DB 故障时仍生效）；栅栏状态通过 `/health/ready` 的 `fence` 检查项与 `/metrics` 的 `settings_write_fence{mode}` 暴露（无秘密标签）。
- 撤销顺序见 R5.1/R5.2；v3 旧稿「滚动期放行新草稿/发布灰度」的混合口径作废——首版滚动窗口短且配置中心与业务同库，统一 F1 全写阻断，避免新旧实例并发跑草稿状态机。

## R1.6 幂等：独立 HMAC 密钥、固定 TTL、固定处理顺序

1. **密钥**：独立环境变量 `IDEMPOTENCY_HMAC_KEY`（≥32 字节，env/KMS 注入，**本包新增环境变量**）；轮换校验用 `IDEMPOTENCY_HMAC_OLD_KEYS`（逗号分隔旧密钥，仅校验）。禁止从 `APP_SECRETS_MASTER_KEY` HKDF 派生（主密钥轮换会使 24h 内旧摘要失配）。非生产/CI 的缺省值由 test-support 与 CI 显式注入（R2.6），生产缺失或长度不足启动 fail-closed。
2. **存储**：复用现码 `idempotency_keys` 表（`migrations/0001_init.sql:995`，0025 增 `actor_identity_id` 与唯一约束 `(scope,key,actor_identity_id)`；过期列为 **`expires_at timestamptz NOT NULL`**，默认 7 天）。配置中心写操作使用 scope 前缀 `settings:`，claim 时写入 `expires_at = now() + interval '86400 seconds'`（即 **`IDEMPOTENCY_TTL_SECONDS=86400` 固定 24h**，不接受请求/运营配置覆盖）。
3. **摘要公式（唯一）**：

```
request_hash = lowercase_hex(
  HMAC_SHA256(
    key = IDEMPOTENCY_HMAC_KEY 的原始字节（env 值按 UTF-8 字节直接使用，不做 base64 解码）,
    msg = b"v1:settings-write:" || canonical_json(body_without_current_password)
  )
)
```

   - `canonical_json`：键按 UTF-8 码点排序、无多余空白、数组保序、null 保留；`current_password` 键整体移除（其存在与否不影响摘要）；**秘密字段保留原值参与摘要**（不替换为 `<present>`，v3 历史段落中的 `<present>` 占位写法作废）；`Idempotency-Key` 头本身不进摘要。
   - 固定测试向量（CI 必须断言逐字节一致）：key=`test-idempotency-hmac-key-0001`，body=`{"group":"sun_code","confirm":true,"values":{"sun_code_width":430}}`（移除密码后规范化形式以实现时 canonical 输出为准，测试中同时固化 canonical 字符串与 hex 摘要；若实现的 canonical 与本示例键序不同，以「排序后紧凑 JSON」规则生成并在测试里硬编码实际 hex，禁止运行时自证）。
4. **处理顺序（不可调换）**：认证（401 `AUTH_REQUIRED`）→ Staff+字段级授权（403）→ Argon2 密码校验（422/429，事务外）→ 幂等 claim（同键同 hash 重放首次响应；同键异 hash → **409 `IDEMPOTENCY_KEY_REUSED`**；过期行先按现码 `expires_at <= now()` 删除再 claim）→ CAS/业务执行 → 写回 `response_code/response_body`。密码失败不得创建 claim（错误密码重放不会被缓存）。
5. **TTL 边界测试（AC-RB05-02 唯一正确做法）**：直接把 claim 行 `expires_at` 改为 `now()-interval '1 second'`（不是改 `created_at`；现码 claim/清理判定只看 `expires_at`，见 `crates/adapters/src/repositories/platform.rs:182,217`），重放同键按新请求执行并产生新响应；`expires_at` 在未来 1 秒内的重放返回首次响应。TTL 外同键允许重新执行（覆盖旧行）。
6. 幂等键只允许来自 `Idempotency-Key` 请求头（`^[A-Za-z0-9_-]{8,128}$`）；body 内 `idempotency_key` 字段一律忽略/拒绝（与未知字段同处理）；E4 连通性测试每次由客户端生成新 UUID，服务端仅做同请求并发去重，不做长 TTL 响应缓存。

---

# R2. 数据模型、迁移 0031–0034、GRANT 矩阵与 CI 适配

> 迁移末号基线为 **0030**（`migrations/0030_visit_photo_unique.sql`），`crates/adapters/src/migrate.rs:39` 的 `EXPECTED_SCHEMA_VERSION = 30` 在本包末改为 **34**。每个迁移文件 `migrations/00xx_*.sql` 配两份断言：`migrations/verify/00xx_*_assert.sql`（**终态**，CI 终态固定列表执行，`ci.yml:314` 附近）与 `migrations/verify/00xx_upgrade_assert.sql`（**阶段语义**，升级 job 迁移到该版本后执行，`ci.yml:1103` 附近）。所有迁移沿用现网惯例 `BEGIN; ... COMMIT;`（`b2b-migrate` 单迁移单事务）。

## R2.1 0031 — 秘密闭集扩名、元数据视图、收权与 0025 断言处置（Z-03/Z-06）

文件：`migrations/0031_settings_credentials_closure.sql`。

### R2.1.1 `app_secrets` name CHECK 扩为恰好 6 名

0025 原内联 CHECK 仅 4 名（`migrations/0025_admin_settings_and_secrets.sql:79-82`，约束自动名 `app_secrets_name_check`）。0031 用 DO 块幂等删除旧约束并重建：

```sql
ALTER TABLE app_secrets DROP CONSTRAINT IF EXISTS app_secrets_name_check;
ALTER TABLE app_secrets
  ADD CONSTRAINT app_secrets_name_check CHECK (name IN (
    'miniprogram_app_secret','amap_key','amap_security_code',
    'wechatpay_api_v3_key','wechatpay_api_v3_key_previous',
    'wechatpay_mch_private_key'));
```

列结构（`cipher_text bytea` 长 >16、`nonce bytea` 恰 12、`key_version smallint>0`、`updated_by bigint REFERENCES users(id) ON DELETE SET NULL`、`updated_at timestamptz`）**沿用 0025，不新增列、不改列类型**。

### R2.1.2 元数据视图 `app_secrets_meta`（普通视图，definer 语义）

```sql
CREATE OR REPLACE VIEW app_secrets_meta AS
  SELECT name, key_version, updated_at FROM app_secrets;
ALTER VIEW app_secrets_meta SET (security_invoker = false);  -- 默认即 false，显式写明防漂移
REVOKE ALL ON app_secrets_meta FROM PUBLIC, b2b_app, b2b_ro;
GRANT SELECT ON app_secrets_meta TO b2b_ro, b2b_app;
```

视图只暴露三列；**不暴露** `cipher_text/nonce/updated_by`。`b2b_ro` 可查视图但不能查基表（视图属主为迁移角色，definer 下以属主权限求值）。

### R2.1.3 角色处置（先收后授，唯一口径见 R2.5 矩阵）

```sql
REVOKE ALL ON app_secrets FROM b2b_ro;                       -- 0025 曾 GRANT SELECT，本迁移收回且不重授
REVOKE ALL ON app_secrets_meta FROM PUBLIC;                  -- 上方视图语句的一部分
-- b2b_app 的 0025 授权保持：SELECT/INSERT/DELETE + 列级 UPDATE(cipher_text,nonce,key_version,updated_by,updated_at)
```

不新增权限目录表（本 schema 无此表，权限仅 `permission_groups.permissions text[]`，见 `migrations/0002_session_permission_ratelimit.sql:40-41`）；**不向任何组回填** `settings.credentials.manage`。

### R2.1.4 0031 终态断言 `verify/0031_settings_credentials_closure_assert.sql`（必须包含）

1. `SELECT count(*) = 6 FROM pg_constraint WHERE conrelid='app_secrets'::regclass AND conname='app_secrets_name_check' AND pg_get_constraintdef(oid) LIKE '%wechatpay_mch_private_key%' AND ...`（6 个字面量逐一 `position(... in pg_get_constraintdef) > 0`）。
2. `has_table_privilege('b2b_ro','app_secrets','SELECT') = false`，且 `INSERT/UPDATE/DELETE` 均 false；`has_table_privilege('b2b_ro','app_secrets_meta','SELECT') = true`，且视图仅三列可查（`information_schema.columns` 断言列集合恰为 `{name,key_version,updated_at}`）。
3. `has_table_privilege('b2b_app','app_secrets','SELECT/INSERT/DELETE') = true`；`has_column_privilege('b2b_app','app_secrets','name','UPDATE') = false`，5 个密文/审计列 UPDATE = true。
4. 初始无组持有新权限码：`NOT EXISTS (SELECT 1 FROM permission_groups WHERE 'settings.credentials.manage' = ANY(permissions))`。
5. 负向 SQL 证据按 R6.1 方法在超级用户会话 `SET LOCAL ROLE b2b_ro` 后执行：`SELECT * FROM app_secrets` → **SQLSTATE 42501**；`SELECT cipher_text FROM app_secrets_meta` → **42703**（视图无此列）；`SELECT name FROM app_secrets_meta` → 成功。

`0031_upgrade_assert.sql` 仅断言「迁移到 0031 后」上述对象与授权（内容可与终态一致；阶段文件随 0031 首次进入升级路径）。

### R2.1.5 0025 两个断言文件的唯一处置（D-拍6 / Z-03）

| 文件 | 处置（唯一，禁止再写「保留历史语义不动」覆盖终态文件） |
| --- | --- |
| `migrations/verify/0025_admin_settings_and_secrets_assert.sql` | **更新为终态新不变量**：把 L200-205 附近 `has_table_privilege('b2b_ro','app_secrets','SELECT') = true` 的期望**反转为 false**；新增 `app_secrets_meta` 视图存在、仅三列、`b2b_ro/b2b_app` 对视图 SELECT=true 的断言；新增基表 `b2b_ro` 的 SELECT/INSERT/UPDATE/DELETE 全 false、`b2b_app` 列级 UPDATE 白名单断言。该文件继续留在 CI 终态固定列表（`ci.yml:314` 附近），在最终库上执行必须通过 |
| `migrations/verify/0025_upgrade_assert.sql` | **保留 0025 阶段历史语义不变**（0025 刚迁移完、0031 尚未执行时：`b2b_ro` 对 `app_secrets` 有 SELECT、无 `app_secrets_meta`）。它只在升级 job 迁移到版本 25 后执行（`ci.yml:1103` 附近），不得用终态期望改写 |

### R2.1.6 迁移器与 CI

- `crates/adapters/src/migrate.rs:39` `EXPECTED_SCHEMA_VERSION` 改为 **34**；`crates/adapters/src/pg.rs:248` 的版本比较逻辑不动。
- CI 终态 verify 列表（`ci.yml:305-316` 区域）在 `0030_visit_photo_unique_assert.sql` 后追加 `0031/0032/0033/0034` 四个 `*_assert.sql`；升级 job 保留 1..25 段并在其后继续追加 26..34 的升级断言执行点（沿用现有逐版本模式）。

## R2.2 0032 — 草稿/版本/身份/公钥模型与支付诊断列（Z-04/Z-05/Z-06/Z-07）

文件：`migrations/0032_settings_drafts_payment_identity.sql`。所有新表先 `REVOKE ALL ... FROM PUBLIC, b2b_app, b2b_ro` 再按 R2.5 授予。

### R2.2.1 `shop_settings` 新增列（既有列不删不改）

基线已有：0001 的 `online_pay_enabled boolean NOT NULL DEFAULT false` 等（`0001_init.sql:88-99`）与 0025 的 `wechat_mch_id/notify_url/miniprogram_app_id/logo_key/...`。0032 新增：

```sql
ALTER TABLE shop_settings
  ADD COLUMN version              bigint NOT NULL DEFAULT 1
    CONSTRAINT ck_shop_settings_version_pos CHECK (version >= 1),
  ADD COLUMN payment_source_mode  text NOT NULL DEFAULT 'env'
    CONSTRAINT ck_shop_settings_source_mode CHECK (payment_source_mode IN ('env','db')),
  ADD COLUMN wechat_pay_app_id     text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_pay_appid_len CHECK (char_length(wechat_pay_app_id) <= 64),
  ADD COLUMN wechat_mch_serial_no  text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_mch_serial_len CHECK (char_length(wechat_mch_serial_no) <= 128),
  ADD COLUMN refund_notify_url     text NOT NULL DEFAULT ''
    CONSTRAINT ck_shop_settings_refund_url_len CHECK (char_length(refund_notify_url) <= 500),
  ADD COLUMN payment_identity_locked boolean NOT NULL DEFAULT false,
  ADD COLUMN locked_mch_id         text NOT NULL DEFAULT '',
  ADD COLUMN locked_effective_appid text NOT NULL DEFAULT '',
  ADD COLUMN locked_config_version bigint,
  ADD COLUMN locked_at             timestamptz,
  ADD COLUMN locked_by             bigint REFERENCES users(id) ON DELETE SET NULL,
  ADD COLUMN apiv3_previous_expires_at timestamptz,  -- 仅 APIv3 轮换双解窗口（R3.4.4）；无 previous 时为 NULL
  ADD CONSTRAINT ck_payment_identity_lock_shape CHECK (
    payment_identity_locked = false OR (
      locked_mch_id <> '' AND locked_effective_appid <> ''
      AND locked_config_version IS NOT NULL AND locked_at IS NOT NULL));
```

- **唯一全局版本指针就是 `shop_settings.version`（`config_version`）**；不存在 `shop_settings.draft_revision/active_revision` 列，也不存在 `payment_config_meta` 表（全仓库 grep 零命中，v3 引用作废）。`payment_source_mode` 落在本行，**迁移默认 `'env'`**（D2：保护升级前现网从 `PAYMENT_*` 环境变量装配的行为；首次 E2-P 成功发布支付组后同事务置 `'db'`，E2-V 回切置 `'env'`，见 R3.1.5-7/R5.2）。
- `locked_*` 是首版身份锁定后的稳定身份快照（R3.3）；未锁定时为空/false。

### R2.2.2 草稿主表与草稿密文表（闭集 5 行）

```sql
CREATE TABLE settings_drafts (
  "group"        text PRIMARY KEY
    CHECK ("group" IN ('payment','miniprogram','sun_code','map')),
  payload        jsonb NOT NULL DEFAULT '{}'::jsonb,  -- 仅非密字段；秘密永不进 payload
  draft_revision bigint NOT NULL DEFAULT 1 CHECK (draft_revision >= 1),
  draft_dirty    boolean NOT NULL DEFAULT true,
  created_by     bigint REFERENCES users(id) ON DELETE SET NULL,
  updated_by     bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE app_secret_drafts (
  "group"      text NOT NULL,
  field        text NOT NULL,
  cipher_text  bytea NOT NULL CONSTRAINT ck_asd_cipher_len CHECK (octet_length(cipher_text) > 16),
  nonce        bytea NOT NULL CONSTRAINT ck_asd_nonce_len CHECK (octet_length(nonce) = 12),
  key_version  smallint NOT NULL CONSTRAINT ck_asd_key_ver CHECK (key_version > 0),
  updated_by   bigint NOT NULL REFERENCES users(id) ON DELETE SET NULL,
  updated_at   timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY ("group", field),
  CONSTRAINT fk_asd_draft_group FOREIGN KEY ("group")
    REFERENCES settings_drafts("group") ON DELETE CASCADE,
  CONSTRAINT ck_asd_group_field CHECK (
    ("group" = 'payment'    AND field IN ('api_v3_key','mch_private_key'))
    OR ("group" = 'miniprogram' AND field = 'app_secret')
    OR ("group" = 'map'        AND field IN ('amap_key','amap_security_code')))
);
```

- 合法 `(group,field)` **恰好 5 行组合**：`(payment,api_v3_key)`、`(payment,mch_private_key)`、`(miniprogram,app_secret)`、`(map,amap_key)`、`(map,amap_security_code)`；`sun_code` 组无秘密行。任何其他组合被 CHECK 拒为 **SQLSTATE 23514**。
- AAD 不允许用列值拼接；代码内常量映射表与修订书 §3.2 为同一张 5 行表：`draft:payment:api_v3_key`、`draft:payment:mch_private_key`、`draft:miniprogram:app_secret`、`draft:map:amap_key`、`draft:map:amap_security_code`。
- 0032 为四组各插一行 `settings_drafts` 初始行（`payload='{}'`、`draft_dirty=false`、`draft_revision=1`），保证 GET 草稿与外键父行存在。

### R2.2.3 组指针表与只增修订表（删除三套指针）

```sql
CREATE TABLE settings_group_state (
  "group"                   text PRIMARY KEY CHECK ("group" IN ('payment','miniprogram','sun_code','map')),
  active_revision           bigint NOT NULL DEFAULT 0 CHECK (active_revision >= 0),  -- 0=从未发布
  draft_revision            bigint NOT NULL DEFAULT 1,
  draft_dirty               boolean NOT NULL DEFAULT false,
  last_published_config_version bigint,
  updated_at                timestamptz NOT NULL DEFAULT now()
);
INSERT INTO settings_group_state ("group") VALUES ('payment'),('miniprogram'),('sun_code'),('map');

CREATE TABLE settings_revisions (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  config_version  bigint NOT NULL CHECK (config_version >= 1),
  "group"         text NOT NULL CHECK ("group" IN ('payment','miniprogram','sun_code','map')),
  revision_no     bigint NOT NULL CHECK (revision_no >= 1),
  payload         jsonb NOT NULL,   -- 仅非密发布值 + 秘密引用(name/key_version/fingerprint/tail)；禁止密文与明文
  attestations    jsonb NOT NULL DEFAULT '[]'::jsonb,  -- 字符串数组，见 R3.5
  change_summary  text NOT NULL DEFAULT '' CHECK (char_length(change_summary) <= 500),
  created_by      bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  UNIQUE ("group", revision_no),
  UNIQUE (config_version, "group")
);
```

- **指针唯一权威是 `settings_group_state`**；`shop_settings.version` 是全局单调 `config_version`（CAS 谓词），不是任何组的 revision。
- `settings_revisions` 只增：应用角色只有 SELECT/INSERT（R2.5），无 UPDATE/DELETE；它不存秘密密文副本（秘密真源是 `app_secrets`，历史密钥仅 `wechatpay_api_v3_key_previous` 一个服务端托管行）。

### R2.2.4 微信平台公钥表（Z-07，禁 NULL 窗口、禁改锚点）

```sql
CREATE TABLE wechat_platform_keys (
  key_id          text PRIMARY KEY CHECK (char_length(key_id) BETWEEN 1 AND 128), -- 微信平台证书序列号/key id
  serial          text NOT NULL UNIQUE CHECK (char_length(serial) BETWEEN 1 AND 128),
  public_key_pem  text NOT NULL,                       -- 仅 SPKI PEM，RSA >= 2048，用例层校验
  fingerprint     char(64) NOT NULL,                   -- sha256(DER 主体公钥) 小写 hex
  status          text NOT NULL DEFAULT 'active' CHECK (status IN ('active','retired')),
  not_before      timestamptz NOT NULL,
  rotated_at      timestamptz NOT NULL DEFAULT now(),  -- 插入锚定；b2b_app 无 UPDATE 本列特权
  retired_after   timestamptz NOT NULL DEFAULT 'infinity',  -- 禁 NULL；infinity=尚无退役窗口
  emergency_retired boolean NOT NULL DEFAULT false,
  created_by      bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT ck_wpk_window CHECK (retired_after >= not_before)
);
```

- 既有行**不可更新** `key_id/serial/public_key_pem/fingerprint/not_before/rotated_at`；`b2b_app` 列级 UPDATE 仅 `(status, retired_after, emergency_retired)`（R2.5）。
- 不存在 `status='retired' AND retired_after IS NULL` 的行（列 NOT NULL；默认 infinity 只用于「仍 active 且未排退役」）。

### R2.2.5 `payments` 诊断列（Z-05：不是身份列、不存密钥）

```sql
ALTER TABLE payments ADD COLUMN config_version bigint;  -- 下单捕获的快照版本，仅排序/诊断，无 FK、无密钥历史
```

`payments` 真实列以 `0001_init.sql:563-575` 为准（无 `wechat_mch_id/effective_appid/serial_no/config_revision`），v3 中这些假列名全部删除。`refunds` 真实 CHECK 为 `pending/processing/succeeded/failed/unknown`（**无 closed**），`channel IN ('wechat','offline')`（`0001_init.sql:590-603`）。

### R2.2.6 0032 断言要点

四表/列存在与 CHECK 定义；`app_secret_drafts` 插入 5 个合法组合成功、第 6 组合（如 `(sun_code,app_secret)`、`(payment,previous)`）→ **23514**；`shop_settings` 非法 source_mode/锁定形状 → **23514**；`wechat_platform_keys.retired_after` 不可为 NULL（插入显式 NULL → **23502**）；`b2b_ro` 对五张新表（`settings_drafts/app_secret_drafts/settings_group_state/settings_revisions/wechat_platform_keys`）任意 SELECT → **42501**；`b2b_app` 对 `settings_revisions` UPDATE/DELETE → **42501**，对 `wechat_platform_keys.rotated_at` UPDATE → **42501**。

## R2.3 0033 — 太阳码 scene 回填与微信令牌/图片缓存（RN-09/RN-10）

文件：`migrations/0033_sun_code_scene_and_caches.sql`。

### R2.3.1 `salesperson_invites.scene_key`（表在 `migrations/0003_customer_catalog_pricing.sql:69-83`）

```sql
ALTER TABLE salesperson_invites ADD COLUMN scene_key text;

-- 回填：固定 base64url 22 字符公式（16 随机字节；禁止 lower()，禁止截短）
UPDATE salesperson_invites
   SET scene_key = replace(replace(rtrim(encode(gen_random_bytes(16),'base64'), '='), '+', '-'), '/', '_')
 WHERE scene_key IS NULL;

-- 回填后断言（DO 块，失败 RAISE EXCEPTION 使迁移失败）：
--   count(*) FILTER (WHERE scene_key IS NULL) = 0
--   count(*) FILTER (WHERE char_length(scene_key) <> 22) = 0
--   count(*) FILTER (WHERE scene_key !~ '^[A-Za-z0-9_-]{22}$') = 0
--   count(*) - count(DISTINCT scene_key) = 0
ALTER TABLE salesperson_invites ALTER COLUMN scene_key SET NOT NULL;
CREATE UNIQUE INDEX uq_salesperson_invites_scene_key ON salesperson_invites(scene_key);
```

文案诚实声明：`b2b-migrate` 单迁移单事务，「按 id 分批 UPDATE」**不会缩短行锁总持有时间**，本迁移数据量小（邀请表），直接单语句回填；不写「按 ctid 分批避免长锁」的失真承诺。

### R2.3.2 `wx_token_cache`（可丢弃令牌密文表，AGENTS §3.3）

```sql
-- 列集合恰为下列 8 列；禁止增设 access_token 明文列（令牌只以密文存 cipher_text）
CREATE TABLE wx_token_cache (
  app_id                text PRIMARY KEY,           -- 小程序 AppID（单小程序首版即一行）
  secret_fingerprint    char(64) NOT NULL,          -- 当前 AppSecret 的 sha256 小写 hex；换密即不匹配
  cipher_text           bytea NOT NULL CHECK (octet_length(cipher_text) > 16),
  nonce                 bytea NOT NULL CHECK (octet_length(nonce) = 12),
  key_version           smallint NOT NULL CHECK (key_version > 0),
  expires_at            timestamptz NOT NULL,       -- 令牌到期时刻（按微信返回 expires_in 计算）
  created_at            timestamptz NOT NULL DEFAULT now(),
  updated_at            timestamptz NOT NULL DEFAULT now()
);
```

AAD 固定 `wechat_access_token:<app_id>`（`<app_id>` 取本行主键字面值，代码常量表 `fn wx_token_aad(app_id: &str) -> Vec<u8>`，不接受外部输入拼接其他段）。

### R2.3.3 `wx_sun_code_cache`（太阳码正缓存）

```sql
CREATE TABLE wx_sun_code_cache (
  cache_key       char(64) PRIMARY KEY,   -- encode(digest(:canonical_params,'sha256'),'hex')，64 小写 hex
  scene_key_hash  char(64) NOT NULL,      -- encode(digest(:bare_scene_key,'sha256'),'hex')
  content_type    text NOT NULL CHECK (content_type IN ('image/png','image/jpeg')),
  image_bytes     bytea NOT NULL CHECK (octet_length(image_bytes) > 0),
  expires_at      timestamptz NOT NULL,   -- created_at + 2592000 固定 30 天（D-拍5）
  hit_count       bigint NOT NULL DEFAULT 0,
  created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ix_wx_sun_code_cache_scene ON wx_sun_code_cache(scene_key_hash);
```

不设运营可配 TTL 列/设置项；`expires_at` 由服务端常量 `SUN_CODE_TTL_SECONDS=2592000` 写入。负缓存与熔断不另建表：进程内熔断状态 + 复用 `rate_limit_counters`（0002 表）做跨副本冷却（键前缀 `suncode:cooldown:`）。

### R2.3.4 0033 断言

`scene_key` NOT NULL/唯一索引/正则与长度约束（插入 21 或 23 字符 → **23514**；重复 → **23505**）；两缓存表 CHECK（非法 content_type → **23514**、空 bytea → **23514**）；`b2b_ro` 对三表无 SELECT（**42501**）；`b2b_app` 对 `wx_token_cache/wx_sun_code_cache` 有 SELECT/INSERT/UPDATE/DELETE，对 `salesperson_invites` 的既有权限不被本迁移扩大（scene_key 随表既有 SELECT/UPDATE 权限生效，不单独 GRANT）。

## R2.4 0034 — 小程序微信用户绑定（Z-08）

文件：`migrations/0034_wechat_user_bindings.sql`。

```sql
CREATE TABLE wechat_user_bindings (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  app_id        text NOT NULL CHECK (char_length(app_id) BETWEEN 1 AND 64),
  openid        text NOT NULL CHECK (char_length(openid) BETWEEN 1 AND 128),
  unionid       text CHECK (unionid IS NULL OR char_length(unionid) BETWEEN 1 AND 128),
  user_id       bigint NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
  identity_id   bigint NOT NULL REFERENCES identities(id) ON DELETE RESTRICT,
  last_login_at timestamptz NOT NULL DEFAULT now(),
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (app_id, openid)
);
CREATE INDEX ix_wechat_bindings_user ON wechat_user_bindings(user_id);

REVOKE ALL ON wechat_user_bindings FROM PUBLIC, b2b_app, b2b_ro;
GRANT SELECT, INSERT ON wechat_user_bindings TO b2b_app;
GRANT UPDATE (last_login_at, unionid) ON wechat_user_bindings TO b2b_app;
-- b2b_ro：不授予任何特权（含 SELECT）
```

- `(app_id,openid)` 唯一是 23505 并发恢复的赢家键（R3.8.1）；`unionid` 注释/UPDATE 列以本 DDL 为准（RN 非阻断项：注释与授权一致含 unionid）。
- 断言：`b2b_ro` SELECT → **42501**；`b2b_app` DELETE → **42501**、UPDATE `openid` → **42501**、UPDATE `last_login_at/unionid` 成功；重复 `(app_id,openid)` → **23505**。

## R2.5 唯一 GRANT 矩阵（Z-03：对象 × 角色 × 特权，禁止「或按 R5 收回」含糊）

原则：每张新表/视图先 `REVOKE ALL ... FROM PUBLIC, b2b_app, b2b_ro`，再按下表精确授予；`b2b_ro` 是 **NOLOGIN** 角色（`0001_init.sql`），所有 `b2b_ro` 负向测试走 R6.1 的 SET ROLE 方法。

| 对象 | `b2b_ro`（只读角色） | `b2b_app`（应用运行角色） | 迁移/属主角色 |
| --- | --- | --- | --- |
| `app_secrets`（0025/0031） | **无任何特权**（0031 REVOKE 后不重授） | SELECT, INSERT, DELETE；列级 UPDATE 仅 `(cipher_text,nonce,key_version,updated_by,updated_at)`；`name` 不可 UPDATE | ALL（迁移） |
| `app_secrets_meta`（视图，0031） | SELECT（仅 `name,key_version,updated_at`） | SELECT 同 | ALL |
| `shop_settings`（既有 +0032 新列） | SELECT（0025 既有，含新列；无秘密列） | SELECT, INSERT, UPDATE（0025 既有；0025 已 REVOKE DELETE）；新列随表级 UPDATE 生效，`locked_*` 由用例层限定只在绑定事务写 | ALL |
| `payments.config_version`（0032 加列） | 随 `payments` 既有权限（不单独授） | 随既有 SELECT/INSERT/UPDATE | ALL |
| `settings_drafts`（0032） | **无 SELECT/任何特权** | SELECT, INSERT, UPDATE, DELETE（草稿保存/丢弃） | ALL |
| `app_secret_drafts`（0032） | **无任何特权** | SELECT, INSERT, UPDATE, DELETE；列级 UPDATE 不另收窄（整行由用例层持有），但 `(group,field)` 受 CHECK 闭集约束 | ALL |
| `settings_group_state`（0032） | **无任何特权** | SELECT, INSERT, UPDATE（无 DELETE：四组状态行常驻） | ALL |
| `settings_revisions`（0032） | **无任何特权** | SELECT, INSERT（**无 UPDATE/DELETE**，只增） | ALL |
| `wechat_platform_keys`（0032） | **无任何特权** | SELECT, INSERT；列级 UPDATE 仅 `(status,retired_after,emergency_retired)`；`not_before/rotated_at/public_key_pem/key_id/serial/fingerprint` 不可 UPDATE；无 DELETE | ALL |
| `salesperson_invites.scene_key`（0033 加列） | 随表既有 SELECT | 随表既有 SELECT/INSERT/UPDATE | ALL |
| `wx_token_cache`（0033） | **无任何特权** | SELECT, INSERT, UPDATE, DELETE（UPSERT 与 TRUNCATE 由迁移/运维角色执行；应用角色给 DELETE 以支持清理） | ALL（TRUNCATE 仅属主/超级用户；PITR runbook 用迁移/运维账号） |
| `wx_sun_code_cache`（0033） | **无任何特权** | SELECT, INSERT, UPDATE, DELETE | ALL |
| `wechat_user_bindings`（0034） | **无任何特权（含 SELECT）** | SELECT, INSERT；列级 UPDATE `(last_login_at,unionid)`；无 DELETE | ALL |
| `idempotency_keys`（0001/0025） | 随 0001 既有（只读角色 SELECT 以 verify 为准；应用角色 SELECT/INSERT/UPDATE/DELETE claim） | 同现码 `platform.rs` 所需 | ALL |
| `audit_logs`（0001） | 随既有（E8 审计查询走应用角色与 Staff 授权，不直接给 ro 新权） | 随既有 INSERT/SELECT | ALL |

CI 增加**授权变异测试**（C5-5）：在临时分支/临时库分别删除一条 REVOKE 或一条 GRANT，对应 `00xx_assert.sql` 必须失败（脚本化：`grep -q` 断言文件含期望特权函数 + 真实 SET ROLE 攻击），防止断言与迁移同时漂移。

## R2.6 CI、测试环境变量与 b3 既有套件改写清单（Z-02）

### R2.6.1 CI 环境变量（`.github/workflows/ci.yml` b3 step，现 L582-590 区域）

b3 step 的 `env:` 在现有 `SQLX_OFFLINE/B2B_TEST_DATABASE_URL/B2B_TEST_MIGRATOR_DATABASE_URL` 基础上**必须新增**：

```yaml
          PUBLIC_BASE_URL: "https://mall.example.com"   # 测试 origin（含 https、无路径/query/尾斜杠，端口缺省）
          IDEMPOTENCY_HMAC_KEY: "test-idempotency-hmac-key-0001"  # 恰 36 字节测试值（>=32），与 R1.6 向量一致
          APP_ENV: "test"                                # 使 is_production()=false（config.rs:26 现码判据）
```

- `PUBLIC_BASE_URL` 是**本包新增 env**（基线全仓 Rust 零引用）：生产缺失或非法启动 fail-closed；非生产（`!is_production()`，统一用 `crates/app/src/config.rs:26` 现码函数，不另造 `APP_ENV != production` 解析）允许由 test-support 注入缺省 `http://127.0.0.1:0` 仅用于不发外呼的单测；b3 真库集成测试必须显式注入上面的 `https://mall.example.com`。
- 合法 origin 规则：`^https?://[A-Za-z0-9.-]+(:[1-9][0-9]{0,4})?$` 且端口数值 **1–65535**（正则先限位数，解析后再比范围）；主机名拒绝连续点、首尾连字符；**禁止** userinfo、path（仅允许空或 `/`，规范化去尾斜杠）、query、fragment。生产强制 `https://`。
- `IDEMPOTENCY_HMAC_KEY` 生产缺失/<32 字节启动 fail-closed；测试值仅 CI/本地，不得用于生产。

### R2.6.2 `crates/app/tests/b3_settings_credentials.rs`（3088 行，7 个测试函数）改写清单

| 测试函数（基线行号近似） | 必改点 |
| --- | --- |
| `settings_shop_trade_payment_rw_audit_and_close_timeout_isolation`（L686；审计断言 L1546、旧 PUT L1610、L1700-1810） | ① `group=shop/trade` 非密写入与 `auto_confirm_days` 关单时长断言**保留**；② 支付组直写（`group=payment` 与 body 含支付字段）原 200 断言全部改为 **410 `SETTINGS_LEGACY_WRITE_REMOVED`** 且库值未变（负向判据：同一事务后 `wechat_mch_id`/`notify_url` 等保持原值）；③ L1546 审计断言「不含完整 notify_url/mch_id」**反转**为：审计 payload 经白名单 DTO 后**允许**完整 canonical `notify_url` 与完整 `wechat_mch_id`（非秘密），但仍**不得**含 api_v3/私钥/AppSecret 明文或密文；④ `mall.example.com` 改用 `PUBLIC_BASE_URL` 派生 origin，不硬编码拼接 |
| `miniprogram_and_map_secrets_encrypted_masked_and_decryptable`（L1589；map PUT L1830、`confirm:false` 期望 L1832） | ① 两个旧 PUT（miniprogram/map）200/落库断言改为 **410**；② 新链路：E2-D 存草稿（map 两字段与 miniprogram app_secret 各走 5 行闭集）→ 断言 `app_secret_drafts` 密文/nonce/key_version 与 AAD 不可互换 → E2-P 发布 → `app_secrets` active 行可经密钥环解密、GET 掩码；③ `confirm:false` 仍期望 **422 `VALIDATION_FAILED`**（`details[].reason=required`），但请求改打 E2-D；④ 跨 AAD 解密负向：用 `draft:map:amap_key` 的密文以 `amap_key` AAD 解密必须失败（GCM auth failed，映射为解密错误而非 500） |
| `old_key_missing_degrades_reads_writes_and_clear_without_500`（L2048） | 保留「单字段解密失败 `.ok()` 降级 `configured=true,masked=null,decrypt_error=true`、不拖垮其他字段与 clear」语义；clear 改走 E2-D `*_clear` + E2-P；补：该场景 `/health/ready` 仍按 key_version 覆盖裁决（解密失败不导致 503，AC-RB07-02） |
| `password_attempt_rate_limit_returns_429_and_audits_denied`（L2447） | 期望不变：前 10 次错密码 **422 `VALIDATION_FAILED`**、第 11 次 **429 `RATE_LIMITED`** + `retry_after_seconds`；审计动作统一 `settings.confirm.denied`（删除旧动作名断言） |
| `settings_manage_forbidden_and_bootstrap_grant`（L2555） | 补：非 Staff 身份持 `settings.credentials.manage` 仍 **403 `FORBIDDEN`** + `access.denied`；向含非 Staff 成员的组委派该码 → **403** + `permission.change.denied`；引导管理员无该码时授予 → 403（RN-01）；迁移后初始无组持码的 SQL 断言 |
| `password_confirm_does_not_trim_leading_or_trailing_spaces`（L2914） | 保留；改打 E2-D/E2-P 敏感操作，口令含首尾空格按原文 Argon2 校验 → 422 `incorrect` |
| `readiness_secrets_check_is_200_when_keyring_covers_all_versions`（L3043） | 保留并强化：仅 active `app_secrets` 的 `key_version` 全覆盖时 200；制造 active 行无覆盖版本 → **503** 且体含 `active_key_version/missing_key_versions`；草稿/`wx_token_cache`/公钥表版本不影响 ready；**解密失败不影响 ready**（Z-01 AC-RB07-02 重写） |

### R2.6.3 新增测试文件与真库要求

新增 `crates/app/tests/b3_settings_credentials_v31.rs`（或在既有文件内新增 `#[ignore]` 测试函数，跟随 CI `--include-ignored` 惯例）承载 R6 中 AC-DRAFT/AC-SNAP/AC-KEYS/AC-LEGACY/AC-CI/AC-ATTR/AC-V4A 的真库用例；授权变异与 SET ROLE 用例必须在 CI integration suite 真库执行，不得只用 sqlx offline 缓存。测试夹具统一：approved 客户必须显式 `customers.status='approved'` + `approved_at=now()` + **`customers.online_pay_enabled=true`**（Z-08），店铺级 `shop_settings.online_pay_enabled=true`，二者交集才放行支付。

---

# R3. 领域规则

## R3.1 草稿状态机、字段闭集、跨组发布与丢弃/回滚

### R3.1.1 四组模型与状态迁移（唯一状态机）

草稿组闭集 **`payment / miniprogram / sun_code / map`**（`settings_drafts."group"` CHECK）；`shop/trade` 非密设置**不进草稿**（R1.4 保留旧直写）。每组状态：

```
                 E2-D 保存(内容变化)            E2-P 发布成功
  seeded(clean) ───────────────────────▶ dirty ───────────────▶ clean(draft_dirty=false)
      ▲                                   │  ▲                    │
      │ E2-X 丢弃(回到最近发布快照/空)      │  │ E2-R 生成回滚草稿     │ 再 E2-D
      └───────────────────────────────────┘  └────────────────────┘
```

1. **E2-D 保存草稿**：`expected_draft_revision` 为必带整数 CAS 谓词（首次保存用种子行 `1`）；与库内 `settings_drafts.draft_revision` 不符 → **409 `DRAFT_REVISION_CONFLICT`**（`details:[{field:"expected_draft_revision",reason:"stale",current:<n>}]`）。全局 `expected_version` 仅作可选提示，**不阻塞草稿保存、不递增 `shop_settings.version`**（Z-04 非阻断项 3 定稿）。
2. 规范化后 `values + secrets 指纹集合 + clears` 与现存草稿完全相同：返回 **200 `{unchanged:true, draft_revision, draft_dirty}`**，不递增 revision、不写审计（幂等键重放走 R1.6 缓存响应，不进用例）。
3. 有实际变化：单事务 upsert `settings_drafts.payload`（仅非密 `values`）、`draft_revision=draft_revision+1`、`draft_dirty=true`、`updated_by`；秘密按 R3.1.3 单独写 `app_secret_drafts`；写审计 `settings.draft.saved`（只含组、revision、变更字段名与秘密指纹，不含值）。
4. **E2-X 丢弃**：必带 `confirm=true`、顶层 `current_password`（敏感组；`sun_code` 组按 R1.1 例外免密码）、`Idempotency-Key`、`expected_version`（全局 CAS 谓词，仅校验不递增）与 `expected_draft_revision`。事务内：删该组 `app_secret_drafts` 行；`settings_drafts.payload` 回置为该组最近一次 `settings_revisions.payload`（从未发布则 `'{}'`）；`draft_revision+1`、`draft_dirty=false`；`settings_group_state` 同步；审计 `settings.draft.discarded`。CAS 失败分别返回 409 `CONFIG_VERSION_CONFLICT` / `DRAFT_REVISION_CONFLICT`。
5. **E2-R 回滚生成草稿**：入参 `group`、`target_revision_no`（或 `target_config_version`，二选一）、`reason`、`expected_draft_revision`、强认证同 E2-D。服务端把目标 `settings_revisions.payload` 的**非密值**拷入当前草稿并置 `draft_dirty=true`、revision+1；**秘密不从历史恢复**（`settings_revisions` 不存密文/明文，唯一历史秘密是 APIv3 previous 行且不跨版本指定）；响应 `missing_secret_fields: string[]` 列出需重新录入的秘密短名；审计 `settings.draft.rollback_generated`。E2-R 只生成草稿，不激活。

### R3.1.2 各组非密字段白名单（`values` 对象，多余键 → 422 `REQUEST_FIELD_UNKNOWN`）

| group | `values` 允许键（类型/校验） |
| --- | --- |
| `payment` | `wechat_mch_id`（`^[0-9]{8,32}$`）、`wechat_pay_app_id`（`^wx[0-9a-f]{16,32}$` 或空串）、`wechat_mch_serial_no`（`^[A-Za-z0-9]{10,128}$`）、`notify_url`/`refund_notify_url`（https origin + 固定路径规范，R3.1.4 canonical）、`online_pay_enabled`（bool）、`platform_keys`（数组，元素 `{key_id, public_key_pem, not_before?}`，差集规则 R3.4.3） |
| `miniprogram` | `miniprogram_app_id`（同上 AppID 正则或空串） |
| `map` | 无非密键（两字段均为秘密）；`values` 必须为 `{}` |
| `sun_code` | `sun_code_width`（整数 280–1280，默认 430）、`line_color`（`^#[0-9a-fA-F]{6}$`，服务端归一为小写 `#rrggbb`，默认 `#000000`）、`is_hyaline`（bool，默认 false）、`env_version`（枚举 `release/trial/develop`，默认 `release`）。**无 TTL 字段**（D-拍5，固定 2592000） |

- 秘密写入口为同请求的 `secrets` 对象（仅写-only）：`payment: {api_v3_key?, mch_private_key?}`、`miniprogram: {app_secret?}`、`map: {amap_key?, amap_security_code?}`；允许键恰为 R2.2.2 的 5 个短名，多余键 422 `REQUEST_FIELD_UNKNOWN`。
- 清除标志 `clears: string[]`，闭集恰为 **`api_v3_key_clear`、`mch_private_key_clear`、`app_secret_clear`、`amap_key_clear`、`amap_security_code_clear`**（v3 的 `wechatpay_api_v3_key_previous`/`previous_clear` 全部删除——previous 纯服务端托管，R3.4.4；补上 v3 漏掉的 active `api_v3_key_clear`）。同一字段同时出现在 `secrets` 与 `clears` → 422 `VALIDATION_FAILED`（`details:[{field:"clears",reason:"conflict_with_secret_value",index:<i>}]`）。
- 秘密形态校验（C6，发布与草稿保存均执行）：`api_v3_key`、`app_secret` 为 `^[\x21-\x7e]{32}$`（不 trim）；`mch_private_key` 为未加密 PKCS#8/PKCS#1 PEM、RSA ≥2048 bit，拒绝 `ENCRYPTED PRIVATE KEY`、EC 与不可解析内容；`amap_key/amap_security_code` 非空可打印 ASCII、长度 1–128。

### R3.1.3 草稿密文与 AAD（与修订书 §3.2 同一张 5 行表）

保存秘密时服务端以新随机 12 字节 nonce 与**草稿 AAD 常量**加密写 `app_secret_drafts`（UPSERT on `(group,field)`）；AAD 由代码常量函数 `draft_aad(group, field) -> &'static [u8]` 从闭集表查出，**禁止 `format!("draft:{}:{}", group, field)` 动态拼接列值**（Z-06）。发布重加密必须解密后以 active AAD（=active name 字面量）+ 新 nonce 重写 `app_secrets`，禁止复制 `cipher_text/nonce`（GCM AAD 不同必认证失败）。

### R3.1.4 URL canonical 与 `PUBLIC_BASE_URL`

1. `notify_url`/`refund_notify_url` 提交值规范化：必须为 `https://`（生产）或 `http://127.0.0.1`/`http://localhost` 非生产；host 小写、无 userinfo、无 query/fragment。固定路径以基线 `crates/app/src/router.rs:307-312` 实际注册为唯一真理：支付通知 **`/api/v1/callbacks/wechatpay/order`**、退款通知 **`/api/v1/callbacks/wechatpay/refund`**（本包不新增/不改写回调路径）。规范化后与 `PUBLIC_BASE_URL` origin + 上述固定路径不一致 → **422 `CALLBACK_URL_NOT_CANONICAL`**，`details` 给 `field` 与 `expected`（期望串可回显，非秘密）。微信商户平台/支付配置中的两个通知地址必须与该 canonical 完全一致。
2. `PUBLIC_BASE_URL` 规则与测试注入见 R2.6.1；它只用于 canonical 校验与太阳码/链接组装，不进秘密日志。

### R3.1.5 E2-P 发布事务（跨组原子；唯一推进 `config_version` 的业务动作之一）

`PublishRequest`（R4.2 完整 schema）关键约束：

- **跨组字段唯一契约（Z-04）**：`group?: string`（单组便捷形式）与 `groups?: string[]`（1–2 个组，元素闭集同 CHECK）二选一；两者都缺 → 422 `VALIDATION_FAILED`；同时出现且 `groups !== [group]` → **422 `REQUEST_FIELD_UNKNOWN`**（`details:[{field:"groups",reason:"conflicts_with_group"}]`）。服务端**不做**「自动并入关联支付草稿」的隐式行为；需要同事务发布 miniprogram+payment 时客户端必须显式传 `groups:["miniprogram","payment"]`。
- 必带 `expected_version`（全局 CAS）、`confirm=true`、`Idempotency-Key`；敏感组必带顶层 `current_password`（`sun_code` 例外按 R1.1）；`attestations: string[]` 按 R3.5。
- 可选发布参数：`draft_revisions?: object`（组→期望 draft_revision 的 CAS 映射）、`retire_window_hours?: integer`（默认 24，1–72）、`extended_retire?: boolean`（`retire_window_hours>24` 时必须为 true，否则 **422 `RETIRE_WINDOW_CONFIRM_REQUIRED`**；`>72` 或 `<1` → **422 `RETIRE_WINDOW_OUT_OF_RANGE`**）、`previous_window_hours?: integer`（默认 24，1–24）、`emergency_retire_key_ids?: string[]`、`change_summary?: string`（≤500）。

发布事务固定顺序：

1. `BEGIN`；`SELECT ... FROM shop_settings WHERE id=1 FOR UPDATE`（行锁串行化发布），并 `SELECT pg_advisory_xact_lock(hashtext('config:payment_identity')::bigint)`（与 R3.3.3 下单共享锁互斥）。
2. 读当前 `version`：与 `expected_version` 不符 → **409 `CONFIG_VERSION_CONFLICT`**（响应体带 `current_version`），回滚。
3. 对每个目标组：锁 `settings_drafts`/`settings_group_state` 行；若传 `draft_revisions` 且与库内 `draft_revision` 不符 → **409 `DRAFT_REVISION_CONFLICT`**。
4. 判定每组是否有变化（canonical payload、秘密指纹集合、clears、公钥差集、发布参数）。**所有目标组均无变化**：提交只读事务，返回 **200 `{unchanged:true, config_version:当前version, groups:[...]}`**，不递增 version、不新增 revision、不写 `settings.draft.published`（Idempotency-Key 重放除外）。
5. 校验：R3.1.2 格式、R3.5 attestations、R3.4.3 公钥差集参数；支付组若执行首次身份绑定，按 R3.3.1 检查全部前置并写锁定列。
6. 秘密落 active：草稿密文解密→active AAD+新 nonce 重加密 upsert `app_secrets`；APIv3 轮换按 R3.4.4；公钥差集按 R3.4.3 写 `wechat_platform_keys`。
7. 非密值 UPDATE `shop_settings` 对应列（含 `online_pay_enabled`、`version=version+1`、`payment_source_mode='db'`——经 E2-V 回切 env 后，任何成功的 E2-P 发布都表示回到 db 模式）。
8. 每组插一行 `settings_revisions`（同一个新 `config_version`、各自递增的 `revision_no`、`attestations` 排序去重后的数组、payload 仅非密值+秘密引用 `{name,key_version,fingerprint,masked_tail}`）；更新 `settings_group_state`（`active_revision=draft_revision`、`draft_dirty=false`、`last_published_config_version=新版本`）；更新 `settings_drafts`（`draft_dirty=false`，`payload` 同步为已发布非密值）。
9. 写审计 `settings.draft.published`（R3.6.2）；提交后通过快照持有者 reload（或进程内同步替换）产出新 `ConfigSnapshot`（R3.2），E6 reload 为兜底手动入口。
10. 成功响应 **200**：`{config_version, source_mode:"db", groups:[{group, active_revision, draft_revision, unchanged:false}], attestations_recorded:[...]}`。

## R3.2 唯一运行时快照 `ConfigSnapshot`（单结构、单只读事务、版本化持有者）

### R3.2.1 结构（字段闭集；消费者禁止旁路直读设置表）

```rust
// crates/modules（或 settings 域模块）；所有秘密字段用 Zeroizing<String>，
// 并手写 Debug 全字段 <redacted>（RN-07，架构测试词根见 R2.6/C2）
pub struct ConfigSnapshot {
    pub config_version: i64,
    pub built_at: DateTime<Utc>,
    pub source_mode: SourceMode,                 // "db" | "env"
    pub shop: ShopSettingsView,                  // shop_name/logo_key/address/business_hours/notice/service_phone...
    pub trade: TradeSettingsView,                // auto_confirm_days/pay_timeout_minutes/cod_enabled...
    pub miniprogram: MiniProgramLease,           // app_id + 解密 app_secret（登录/稳定 token/太阳码）
    pub payment: PaymentLease,                   // 见下
    pub capabilities: CapabilityFlags,
}
pub struct MiniProgramLease {
    pub app_id: String,
    pub app_secret: Option<Zeroizing<String>>,   // active miniprogram_app_secret 解密值
}
pub struct PaymentLease {
    pub online_pay_enabled: bool,                // shop_settings.online_pay_enabled（店铺级总开关）
    pub mch_id: String,                          // shop_settings.wechat_mch_id
    pub effective_appid: String,                 // wechat_pay_app_id 非空则用之，否则回退 miniprogram_app_id
    pub mch_serial_no: String,
    pub notify_url: String,
    pub refund_notify_url: String,
    pub mch_private_key_pem: Option<Zeroizing<String>>,   // active wechatpay_mch_private_key
    pub apiv3_key: Option<Zeroizing<String>>,              // active wechatpay_api_v3_key
    pub apiv3_previous_key: Option<Zeroizing<String>>,     // 仅 previous 窗口内存在（R3.4.4）
    pub platform_keys: Vec<PlatformKeyRuntime>,
    pub identity_locked: bool,
    pub locked_mch_id: String,
    pub locked_effective_appid: String,
}
pub struct PlatformKeyRuntime { pub key_id: String, pub public_key_pem: String,
    pub not_before: DateTime<Utc>, pub retired_after: DateTime<Utc>, pub status: String }
pub struct CapabilityFlags {
    pub wechat_login_v4a_ready: bool,   // 唯一键名；旧名 v4a_login_ready 删除
    pub sun_code_ready: bool,
    pub payment_ready: bool,
}
```

### R3.2.2 构建与持有

1. **单只读事务**：一个 read-only/repeatable-read 事务内读 `shop_settings` 单行（含 `version/payment_source_mode/locked_*/apiv3_previous_expires_at` 等全部 0001–0032 列）、active `app_secrets` 行所需 `name/key_version/cipher_text/nonce`、`wechat_platform_keys` 行；事务内取密文后在事务外经密钥环解密（解密是纯计算），组装为同一 `config_version` 的 `ConfigSnapshot`。禁止跨多个事务/多次查询拼装导致版本撕裂。
2. **持有者**：`SettingsSnapshotHolder`（arc-swap 或等效 `RwLock<Arc<ConfigSnapshot>>`）在启动、E2-P 提交后、E2-V 提交后、E6 reload 成功后原子替换；每个用例/外呼在入口取一次 `Arc<ConfigSnapshot>` 作为本次 lease 全程使用，中途不换版本（下单锁顺序例外见 R3.3.3）。
3. **消费者闭集**（全部只从持有者取快照，禁止旁路 SQL 直读）：`code2Session`、`stable_token`、微信太阳码、报价支付方式计算（`crates/workflows/src/quote.rs:244-245` 对 `crates/adapters/src/repositories/customers.rs:129-145 shop_payment_methods` 的调用改为读快照店铺开关；客户级交集仍用 `crates/modules/src/customer.rs:1517-1523 effective_payment_methods(shop, customer)`）、下单 prepay（`crates/workflows/src/payment.rs`）、支付查单/同步 E14、退款创建/查询、支付与退款回调 E15、高德地图调用。
4. **`source_mode='env'`（回滚桥接，R5.2）**：支付租约字段从基线既有环境变量装配（`crates/app/src/config.rs:408-415`：`PAYMENT_MCH_ID/PAYMENT_APP_ID/PAYMENT_MCH_SERIAL_NO/PAYMENT_PRIVATE_KEY_PATH/PAYMENT_APIV3_KEY/PAYMENT_PLATFORM_PUBLIC_KEY_ID/PAYMENT_PLATFORM_PUBLIC_KEY_PATH/PAYMENT_NOTIFY_URL`，以及 `PAYMENT_GATEWAY/PAYMENT_API_BASE`），`online_pay_enabled` 以 E2-V 同事务写入的 **false** 为准（env 装配不得重新打开它）；小程序/高德仍取 DB active（若旧镜像不消费则不影响）。`source_mode='db'` 为交付目标态，全部从 DB 快照装配。
5. 能力位推导（纯配置完整性，不发网络探测）：`wechat_login_v4a_ready = !miniprogram.app_id.is_empty() && app_secret.is_some()`；`sun_code_ready` 同 + 缓存表可用；`payment_ready` = mch_id/effective_appid/serial/notify_url 非空且私钥/APIv3 可解密且至少一把时间窗内 active 平台公钥。

## R3.3 RB-04：首版身份锁定与「当前同身份快照 lease」（D-拍3 收敛；Z-05）

### R3.3.1 首次绑定的前置集合（排他锁内一次性判定）

锁常量：`const FK_PAYMENT_IDENTITY: i64 = /* hashtext('config:payment_identity') 的稳定 bigint 值，实现时在迁移/代码中各算一次并硬编码交叉断言 */;`（测试断言 `hashtext('config:payment_identity')` 与常量相等，避免锁键漂移）。

首次发布把支付身份（`wechat_mch_id` + 解析出的 `effective_appid` + `wechat_mch_serial_no` + 私钥/APIv3 齐备 + attestation `merchant_identity_initial_bind_confirmed`）写入锁定列前，必须在持有 `pg_advisory_xact_lock(FK_PAYMENT_IDENTITY)` 的事务内确认以下**全部**条件，任一不满足则拒绝且不得写锁定：

1. 不存在 `payments` 中 `channel='wechat' AND status='succeeded'` 的行——存在即说明已有真实交易，mchid/effective_appid **永久锁定**，任何变更尝试 → **409 `PAYMENT_MERCHANT_IDENTITY_LOCKED`**；
2. 不存在 `payments` 中 `channel='wechat' AND status IN ('created','pending','unknown')` 的未结支付；
3. 不存在 `refunds` 中 **`channel='wechat'`** 且 `status IN ('pending','processing','unknown')` 的未结退款（状态集合严格按 `refunds_status_check` 真实 CHECK：**没有 `closed`**；必须限定渠道，线下 `offline` 退款不阻塞）；
4. `shop_settings.online_pay_enabled = false`。

绑定写入：`payment_identity_locked=true`、`locked_mch_id=新 mchid`、`locked_effective_appid=新 effective_appid`、`locked_config_version=发布后的新版本`、`locked_at=now()`、`locked_by=当前 Staff users.id`，与 `version+1`、`settings_revisions` 同事务提交，审计 `payment.identity.bound_initial`。

### R3.3.2 锁定后的唯一身份规则（删除历史密钥 lease）

1. 绑定后任何把 mchid 或 effective_appid 改成不同值的发布（含跨组发布、E2-R 草稿再发布）→ **409 `PAYMENT_MERCHANT_IDENTITY_LOCKED`**；同值重存、同商户密钥/公钥轮换正常允许。旧码 `PAYMENT_MERCHANT_SWITCH_BLOCKED` **废弃且全仓零引用**（仅允许出现在本文件「废弃」说明与 CI grep 守卫的禁用词清单中）。
2. **初始化绑定后不存在需按旧商户密钥处理的已支付单**（由 R3.3.1-1 的成功交易为空保证）。因此支付 prepay、查单/同步、退款创建、退款查询、支付回调、退款回调（E15 全含）**统一使用当前 `ConfigSnapshot.payment` lease**（当前 mchid/effective_appid/serial/私钥/APIv3（含同身份轮换的 previous 双解窗口）/平台公钥）。
3. `payments.config_version`（R2.2.5）仅记录下单时快照版本用于诊断/排序/对账，**不指向任何历史密钥快照**；不存在按单 mchid/appid/serial 列、不存在按单密钥 lease、不存在「旧商户回调验签成功」场景。
4. 回调资源中的 mchid/appid 与当前 `locked_mch_id/locked_effective_appid` 不一致：按 R3.3.4 拒绝（这是错配/攻击场景，不是「旧商户正常回调」）。

### R3.3.3 下单锁顺序（修复「锁外旧 lease」缺陷）

`crates/workflows/src/payment.rs` 发起支付流程改为：

1. 认证与资格门禁（R3.8.4）通过后开启数据库事务；
2. `SELECT pg_advisory_xact_lock_shared(FK_PAYMENT_IDENTITY)`（设置 `lock_timeout='3s'`；超时 SQLSTATE `55P03` 由现码 `AppError::DbLockTimeout` 映射为 **503 `DB_LOCK_TIMEOUT`**（`crates/core/src/error.rs:55-60,390,402`）+ `Retry-After: 2`，不创建支付单）；
3. 持共享锁后读 `shop_settings.version` 与锁定列：
   - 若进程内持有者快照 `config_version` 等于该行版本，直接取该 `Arc<ConfigSnapshot>` 为本次 lease；
   - 若版本落后（发布刚提交、持有者尚未 reload），在该事务内按 R3.2.2 **重建一次**快照作为本次 lease（重建后版本必须等于锁内读到的行版本；仍不一致则返回 **409 `CONFIG_VERSION_CONFLICT`**，不做第二次循环外重试）；
   - 复核 lease 中 `online_pay_enabled=true` 与 `payment_ready`（R3.8.4），捕获 `config_version` 写入 `payments.config_version`；
4. 事务内落 `payments` 行（status=`created`，`out_trade_no` 等现码字段）并提交（共享锁随提交释放）；
5. **事务外**用第 3 步捕获的 lease 调微信 prepay（沿用现码 `payment.rs:118-170` 的事务边界，不把 5s 级外呼放进持锁事务）；prepay 失败按现码把支付单置 `failed/unknown`，不得换 lease 重试到另一商户身份。
6. 发布事务取排他锁（R3.1.5-1），等待全部共享锁释放；因此不会出现「下单持旧 lease 与发布并发提交后仍用旧商户身份 prepay」的撕裂。

### R3.3.4 E15 回调与退款回调验签（当前 lease + 双时间条件选 key）

1. 先按回调头 `Wechatpay-Serial`（key_id）与 `Wechatpay-Timestamp/Wechatpay-Nonce/Wechatpay-Signature` 用 R3.4.3 双条件选出当前平台公钥验签；失败 → **401 `PAYMENT_CALLBACK_SIGNATURE_INVALID`**。
2. 验签通过后用当前 `apiv3_key`（失败再试窗口内 `apiv3_previous_key`）解密 resource；解密失败 → **400 `PAYMENT_CALLBACK_PAYLOAD_INVALID`**。
3. 解密得到的 `mchid`、`appid` 必须分别等于当前 lease 的 `mch_id`、`effective_appid`；任一不符 → **400 `PAYMENT_CALLBACK_IDENTITY_MISMATCH`**（审计 `payment.callback.identity_mismatch`，只记回调 serial、时间戳与比对结果，不记报文密文）。
4. 退款回调走同一验签/身份路径；退款状态更新严格映射真实 `refunds.status` CHECK（`pending/processing/succeeded/failed/unknown`），不得写入 `closed`（**23514**）。
5. 幂等：沿用 `payment_notifications.notification_key` 唯一键；重复通知返回与首次相同的 200 应答（微信要求的 `{code:"SUCCESS"}` 属于上游协议响应体，不是本规格 R4.0 的后台错误信封，二者不得混用）。

## R3.4 平台公钥差集、APIv3 previous 窗口与调试面

### R3.4.1 凭据形态与加密

统一 AES-256-GCM + 每条 12 字节随机 nonce；主密钥环 env 同修订书 §4.1-4.2；active/draft AAD 为固定名/常量。私钥、APIv3、AppSecret、令牌、openid 脱敏规则见 R3.6/RN-06。

### R3.4.2 （保留编号）公钥不是秘密

`wechat_platform_keys.public_key_pem` 明文存储，仅允许 SPKI 格式 RSA ≥2048（用例层解析校验，非法 → **422 `PLATFORM_KEY_INVALID`**，`details[].field=public_key_pem`）；完整性由 `fingerprint`（`sha256(DER SubjectPublicKeyInfo)` 小写 hex，正则 `^[0-9a-f]{64}$`）、只增审计与列级 GRANT 保护。

### R3.4.3 公钥全量草稿的差集规则与双时间选 key（Z-07 唯一口径）

发布时 `values.platform_keys` 是期望的 **active 集合全量数组**；服务端按 `key_id` 与库内 `status='active'` 行做差集，禁止无脑整表 UPDATE：

```text
enabled_at = 发布事务内 now()
window     = retire_window_hours（默认 24；范围 1..72；>24 须 extended_retire=true）

对草稿数组中每个 k：
  - 库中已存在同 key_id：
      * public_key_pem/fingerprint 与库内不一致 → 422 PLATFORM_KEY_CONFLICT
        （同一 key_id/序列号的密钥内容不可变；换密钥必须用新 key_id）
      * 一致 → 该行 not_before/rotated_at/retired_after/status 全部保持不变
        （同 key 重存、无关支付字段发布、重复发布都不得顺延窗口）
  - 库中不存在 → INSERT：status='active'、not_before = k.not_before 或 enabled_at、
      rotated_at = enabled_at、retired_after = 'infinity'、fingerprint 校验一致

old_active_ids = 发布前 status='active' 的 key_id 集合
removed = old_active_ids - 草稿 key_id 集合
对 removed 中每个 key_id：
  - 若 key_id ∈ emergency_retire_key_ids：
      UPDATE status='retired', retired_after=enabled_at, emergency_retired=true
      （立即拒绝旧签名；强密码 + attestations.external_checklist_confirmed + 审计）
  - 否则（草稿省略 ≠ 立即摘除）：
      UPDATE retired_after = enabled_at + make_interval(hours => window)
      （status 暂留 active；窗口内回调仍可验；到期由惰性判定/定时任务置 retired）
```

- `retired_after` 是 **NOT NULL timestamptz，禁止 NULL**（未排窗口为 `'infinity'`）；窗口锚点永远是**新 key 的 `enabled_at` 快照变量**，禁止写成 `old.rotated_at + interval`（旧 key 可能数月前启用，会立即过期）。
- `rotated_at` 仅 INSERT 写入；`b2b_app` 无该列 UPDATE 特权（R2.5），从权限层杜绝顺延。
- 紧急退役后任何用该 key 签名的回调：R3.4.3 运行时选择失败 → 401 `PAYMENT_CALLBACK_SIGNATURE_INVALID`，不得动资金/状态。
- **运行时选 key 双条件（RN-08，唯一伪代码）**：

```text
ts = parse_wechatpay_timestamp(header["Wechatpay-Timestamp"])  # 秒；非法 → 签名无效
candidate = platform_keys.find(key_id == header["Wechatpay-Serial"] && status == "active")
valid = candidate.is_some()
     && candidate.not_before <= ts < candidate.retired_after
     && abs(now_unix_seconds() - ts) <= 300      # callback_time_window_secs 固定 300
# 窗口下界含 not_before、上界不含 retired_after；infinity 上界恒真
```

仅用服务器 `now()` 判窗口或仅用回调时间戳都属错误实现；微信重投的延迟回调只要时间戳仍在 key 窗口且在 300s 容差内即可通过。

### R3.4.4 APIv3 previous 双解窗口（服务端托管；RN-05）

1. HTTP 契约**不存在** `wechatpay_api_v3_key_previous`、`previous_clear`、`previous_window_hours` 草稿字段（`previous_window_hours` 仅作为 **E2-P 发布操作参数**，默认 24、范围 1–24）；`app_secrets` 中 `wechatpay_api_v3_key_previous` 行只由发布事务写入。
2. 当次发布提交的新 `api_v3_key` 与当前 active 值不同（真实轮换）时，同一发布事务内：把旧 active 值解密后以 AAD=`wechatpay_api_v3_key_previous`、新 nonce 重加密 upsert 到 previous name；新值写 active；在 `shop_settings.apiv3_previous_expires_at`（R2.2.1 追加列，见该节修订）写入 `now() + make_interval(hours => previous_window_hours)`。
3. 运行时仅当 `now() < apiv3_previous_expires_at` 且 previous 行可解密时，把它作为资源解密的后备密钥；到期后忽略并由发布/清理任务删除 previous 行（删除走 `app_secrets` DELETE 特权并审计 `secret.cleared`，reason=`previous_window_expired`）。
4. 窗口内再次轮换：当前 active（即上一次的新 key）又被重加密为新的 previous，`apiv3_previous_expires_at` **重锚为新 `now()+新窗口`**（不是立即删除旧 previous；旧 previous 被覆盖属于正常轮换替换，其窗口随之被新窗口取代）。
5. 无关发布（未改 api_v3_key）不得重写/顺延 previous 行与到期时间。

### R3.4.5 支付运行时硬门禁（只认 active；删除「草稿或 active」旧文）

下单/发起支付前按固定顺序构造门禁结果（任一失败即拒绝，不进入 prepay）：

1. 客户会话与资格（R3.8.4）；
2. 快照 `payment.online_pay_enabled=true`（店铺级）**且**客户级 `customers.online_pay_enabled=true`（交集，R3.8.4）；
3. `payment.identity_locked=true` 且身份四元组齐备（未完成首绑时，生产环境拒绝在线收款）；
4. `payment_ready=true`：mch_id/effective_appid/serial/notify_url 非空、私钥与 APIv3 可解密、至少一把满足 R3.4.3 双条件的平台公钥；缺失 → **422 `PAYMENT_CONFIG_INCOMPLETE`**，`details` 为 `FieldError[]`（每项 `{field, reason:"missing"|"undecryptable"}`）；能力位 false（如无可用平台公钥）→ **422 `PAYMENT_CAPABILITY_NOT_READY`**；
5. 回调地址 canonical（R3.1.4）。

**草稿、未发布的 `app_secret_drafts`、`settings_drafts.payload` 一律不参与门禁、不参与运行时装配**；v3 R3.8.5「草稿或 active」「422 或 409 二选一」段落作废，唯一映射如上。

### R3.4.6 调试面与日志（RN-07/C2）

- 含密结构禁止 `derive(Debug)`；架构测试 `credential_structures_never_derive_debug` 词根扩展 `private_key`、`api_v3_key`、`apiv3`（覆盖 `PaymentRuntimeSnapshot` 的 `mch_private_key_pem/apiv3_key/apiv3_previous_key` 等不含 secret/token/password 子串的字段名）；`PaymentRuntimeSnapshot`/`ConfigSnapshot`/`PaymentLease` 必须手写 `Debug`，全部秘密字段输出 `<redacted>`。
- 出站 HTTP 的 URL 经手写 Debug/Display 去除 query（保留 `scheme://host/path`），错误链用 `without_url()` 或等效脱敏；含密请求体（prepay/退款/回调应答）固定记 `<redacted>`，**不做无盐哈希**（哈希本身可被字典验证）。
- 日志/审计/错误响应禁止：凭据明文、PEM 片段、APIv3/AppSecret、签名头、微信原始 `errmsg`（登录场景固定中文文案，R3.8）、完整连接串。

## R3.5 attestations 唯一契约（Z-04：5 个闭集字符串键）

1. 请求字段 `attestations` 类型为**字符串数组**（不是布尔对象；v3 的 `R-PAY-8` 四布尔对象、`merchant_switch` 枚举、`UNKNOWN_ATTESTATION/ATTESTATION_REQUIRED` 码全部废弃）。
2. 合法键闭集恰好 5 个，全文（含 UI 勾选项、审计、AC、修订书）只能使用这些字面量：

| 键 | 必选条件（确定性规则） |
| --- | --- |
| `external_checklist_confirmed` | 任意 `payment` 组 E2-P 发布必选（含公钥紧急退役、密钥轮换） |
| `trial_warning_confirmed` | 非生产环境（`!crates::app::config::is_production()`，`config.rs:26`）的 payment 发布必选；生产不要求（生产不得出现试用/沙箱提示勾选作为放行条件） |
| `appid_namespace_warning_confirmed` | 发布改变 `miniprogram_app_id` 或 `wechat_pay_app_id`（新值≠active 值），或 `groups` 同时含 `miniprogram` 与 `payment` 时必选 |
| `merchant_identity_initial_bind_confirmed` | 执行 R3.3.1 首次支付身份绑定的那次发布必选（绑定后再发布不再要求） |
| `appsecret_corotation_confirmed` | 同一次发布请求包含 **2 个及以上**秘密写入/轮换（`miniprogram.app_secret`、`payment.api_v3_key`、`payment.mch_private_key` 中任意 ≥2 个发生值变化）时必选；单秘密轮换不要求 |

3. 数组允许重复（服务端排序去重后落库），但出现闭集外键、或必选键缺失：统一 **422 `ATTESTATION_INVALID`**，`details` 为数组：未知键 `{field:"attestations",reason:"unknown_key",index:<i>}`；缺键 `{field:"attestations",reason:"missing:<key>"}`。不再使用 `UNKNOWN_ATTESTATION`/`ATTESTATION_REQUIRED`/`VALIDATION_FAILED` 挂靠（`attestations` 不是普通字段格式错误）。
4. 非数组（如对象/字符串）由 serde 拒绝为 **422 `VALIDATION_FAILED`**，`details:[{field:"attestations",reason:"invalid_type"}]`。
5. 落库：`settings_revisions.attestations` 存排序去重后的字符串数组；审计 `settings.draft.published` 记录键集合（不记勾选人之外的额外内容；操作人由 `actor_identity`/`created_by` 承载）。

## R3.6 审计：唯一动作闭集、版本化 DTO 与 newtype（RN-06/Z-04）

### R3.6.1 表现状与总原则

沿用 `audit_logs`（`migrations/0001_init.sql:1024-1036`）：`action text`（**无长度 CHECK**，但代码侧必须使用 R3.6.2 闭集短码）、`actor_user_id bigint`、`actor_identity text`、`object_type/object_id`、`before_data/after_data jsonb`、`result text CHECK ('ok','failed')`、`request_id text`。`updated_by` 类外键仍引用 `users(id)`，审计 actor 字符串只作冗余展示，不得替代外键。

- 写入：所有配置写、强认证拒绝、权限变更、身份绑定/锁定、登录、回调错配、旧入口拦截都必须落审计；审计写入与业务事务同事务（业务回滚则失败审计用独立事务，参考现码 denied 审计模式）。
- 读取：E8/管理端读侧使用**版本化白名单投影**（`AuditEventView`：`schema_version=1` + 标签枚举 + 白名单字段）；遇到历史/无法解析的 `before_data/after_data` 行不得 500，投影为 `{kind:"legacy_unparsed", action, result, created_at}` 并保留 `request_id`。
- `notify_url`（canonical 非秘密）与 `wechat_mch_id`（商户标识）**允许完整入审计**；v3/旧 B3 登记中「notify_url 只留 host、mch_id 掩码」要求作废（修订书 §6.4-2 同步删除）。秘密、口令、PEM、签名头、原始微信错误仍禁止。

### R3.6.2 审计动作唯一闭集（废弃多名并存）

| action 字面量 | 触发点 | result | 载荷白名单键（`after_data`/`before_data`，版本化 `payload_version:1`） |
| --- | --- | --- | --- |
| `settings.draft.saved` | E2-D 内容变化保存 | ok | `group, draft_revision, changed_fields:string[], secret_fingerprints?:{field,fingerprint_sha256}[]` |
| `settings.draft.published` | E2-P 发布（含跨组） | ok | `config_version, groups:string[], revisions:object, attestations:string[], retire_window_hours?, emergency_retire_key_ids?` |
| `settings.draft.discarded` | E2-X | ok | `group, draft_revision` |
| `settings.draft.rollback_generated` | E2-R | ok | `group, target_revision_no, target_config_version?, missing_secret_fields:string[]` |
| `settings.config.reverted_env` | **E2-V 唯一动作名**（废弃 `settings.config.source_reverted`、`shop.revert_env`） | ok | `config_version, payment_source_mode:"env", online_pay_enabled:false, reason` |
| `settings.config.gate_blocked` | 运行时门禁拒绝（**唯一动作名**；废弃 `settings.payment.gate_blocked`） | failed | **`reason_code`**（闭集：`config_incomplete/capability_not_ready/identity_locked/customer_disabled/customer_not_approved/openid_not_bound/shop_switch_off/customer_switch_off`）、`config_version?`；载荷键固定 `reason_code`，不得写 `reason` |
| `settings.confirm.denied` | 密码缺失/错误/锁定（R1.2） | failed | `reason_code:"required"/"incorrect"/"locked", retry_after_seconds?`（无口令、无口令长度） |
| `permission.change` | P1 授予/收尾/委派拒绝（**唯一权限动作名**；废弃 `permission.change.denied`、`settings.credential.grant_temporary/revoke_temporary` 作为 action 的用法） | ok/failed | `change:"grant_temporary"/"revoke_temporary"/"grant_delegation_denied"/"revoke_delegation_denied", group_id, permission_code, change_ticket?, before_permissions:string[], after_permissions:string[], target_identity_ids?:number[], customer_owner_group_id?, reason_code?`；拒绝场景 `result="failed"` 且 `change` 取 `*_denied` 枚举 |
| `access.denied` | 端点 Staff/身份守卫失败（含非 Staff 持码访问） | failed | `endpoint_template, required_identity_kind:"staff", permission_code?` |
| `settings.legacy_write.denied` | E0-1/2/3 返回 410 | failed | `route_template, group?, rejected_fields:string[]`（不记秘密值） |
| `secret.updated` | 发布重加密写 active 秘密（与 published 同事务的细粒度事件，可选双写） | ok | `name, key_version, fingerprint_sha256, masked_tail` |
| `secret.cleared` | clear 发布或 previous 到期清除 | ok | `name, reason:"user_clear"/"previous_window_expired"` |
| `auth.mini_login` | E11 登录成功/失败 | ok/failed | `app_id, identity_id?, user_id_hash?, result_code?:"AUTH_MINI_CODE_INVALID"/"AUTH_MINI_PHONE_LOGIN_DISABLED"/"IDENTITY_DISABLED", rate_bucket?`（不记 code/手机号明文；手机号仅记 SHA-256 摘要或不记） |
| `payment.identity.bound_initial` | R3.3.1 首绑成功 | ok | `config_version, locked_mch_id, locked_effective_appid` |
| `payment.identity.lock_blocked` | 锁定后改身份被拒 | failed | `current_mch_id, attempted_mch_id?, current_effective_appid, attempted_effective_appid?` |
| `payment.callback.identity_mismatch` | E15 mchid/appid 错配 | failed | `callback_serial, callback_timestamp, expected_mch_id, actual_mch_id?`（不记密文报文） |

- 除上表外不得新造 action；确需新增必须先升版本规格与修订书。
- `ConfigAuditDTO` 改为**版本化标签联合**（`#[serde(tag="kind")]` 或 `payload_version` + 自由白名单 jsonb 校验），废弃 v3 中「固定 `group` 四选一 + 必填 `confirmation`」的单一结构（它装不下 `permission.change`/`auth.mini_login`/`settings.confirm.denied`）。

### R3.6.3 newtype 正则（写入与读侧投影共用）

| newtype | 正则/约束 |
| --- | --- |
| `FingerprintSha256` / `SceneKeyHash` | `^[0-9a-f]{64}$`（小写 hex） |
| `MaskedTail` | `^\*{4}[A-Za-z0-9]{4}$`（**字母数字**，修 v3 误写的 `\d{4}`；如 `****WXYZ` 合法） |
| `ChannelCode` | `^-?[0-9]{1,10}$`（容微信 `-1`）**或** `^[A-Z][A-Z0-9_]{0,31}$`（如 `SIGN_ERROR`） |
| `RequestId` | `^[A-Za-z0-9_-]{1,64}$` |
| `SceneKey` | `^[A-Za-z0-9_-]{22}$`；带 `s=` 前缀的入参先剥前缀再校验，总长 ≤24 |
| `AuditAction` | 必须命中 R3.6.2 闭集，否则写侧拒绝（编程错误 500，不允许落未知 action） |

## R3.7 太阳码：scene、缓存键、令牌单飞与 E9/E10/E14（D-拍5；RN-09/10/11）

### R3.7.1 scene 规范与预览常量

1. `salesperson_invites.scene_key` 为 22 字符 base64url（R2.3.1）；太阳码 `scene` 入参允许裸 22 字符或 `s=<22字符>`（总长 ≤24），服务端统一剥 `s=` 得裸键。
2. **预览常量** `SUN_CODE_PREVIEW_SCENE = "s=probe" + "0"*17`（`s=` 后恰 22 个字符：`probe` 5 + 17 个 `0`；总长 24）。它本身符合 22 字符正则，因此 **E9 必须在正则/查库之前先做常量精确比较（常量时间比较）**：命中立即返回 **404 `INVITE_SCENE_INVALID`** + `Cache-Control: no-store`，不查 `salesperson_invites`、不写 hits、不读写太阳码缓存（修复 AC-SUN2-02 漏判）。
3. 非预览 scene 查不到邀请（含非法/过期/停用）统一 **404 `INVITE_SCENE_INVALID`**（E9 与 E13 归因一致，不区分「不存在/已停用」防枚举）。

### R3.7.2 E9 `POST /api/v1/invites/scene-resolve`

- 请求 `{scene_key: string}`（裸键或带 `s=`）；200 响应与基线 `POST /invites/{token}/resolve`（`router.rs:532`）的 `InviteResolutionResponse` **完全同构、不新增字段**，基线真实字段恰为 `salesperson_id:i64`、`salesperson_name:string|null`、`ownership_changed:bool`、`current_owner_id:i64|null`（`crates/app/src/routes/customer.rs:137-142,360-365`）；`salesperson_invites` 表的 `share_target/share_ref/scene_key` 是库内列，不进入该响应体（E10 路径参数 `{invite_id}` 直接取 `salesperson_invites.id`，无需响应回传）。
- 全部响应（含 200/404/429）加 `Cache-Control: no-store`、`Pragma: no-cache`；限流：同 IP 60/min + 同 scene 失败 30/min，超限 **429 `RATE_LIMITED`** + `Retry-After`。
- 旧 `POST /api/v1/invites/{token}/resolve` 保留为 **E13**；nginx/TraceLayer 日志按**路由模板**记录（`/api/v1/invites/{token}/resolve`），64-hex token/scene 原值不得落访问日志（只记模板与 `request_id`）。

### R3.7.3 缓存键、TTL 与内容类型

1. 归一化参数对象（键排序、数组保序）：`{scene_key_bare, app_id, width, line_color:"#rrggbb"小写, is_hyaline, env_version, page?}`；`line_color` 入哈希字节固定为归一化后的 **7 字节小写 `#rrggbb`**（默认 `#000000`），不使用十进制 RGB 三元组。
2. `cache_key = encode(digest(canonical_params_json, 'sha256'),'hex')`：char(64) 小写 hex，存 `wx_sun_code_cache.cache_key`；`scene_key_hash = encode(digest(scene_key_bare,'sha256'),'hex')` 同为 64 小写 hex（不带 `s=`，首段 canonical 含 `app_id`）。
3. **TTL 固定 `SUN_CODE_TTL_SECONDS = 2592000`（30 天）**；无运营配置、无 DTO 字段、无 UI 控件（D-拍5）；写入时 `expires_at = now() + interval '2592000 seconds'`，命中但 `expires_at <= now()` 按 miss 处理并删行。
4. 微信返回 `image/jpeg` 或 `image/png`，按实际 Content-Type 存 `content_type`（CHECK 两值）；E10 成功响应原样透传该 Content-Type 与 `Cache-Control: private, max-age=...`；客户端按类型选 `.jpg/.png` 并校验 magic bytes（PNG `89 50 4E 47`、JPEG `FF D8 FF`），不一致按 `SUN_CODE_UNAVAILABLE` 处理。

### R3.7.4 E10 取图顺序（归属先于冷却；RN-11）

`GET /api/v1/sales/invites/{invite_id}/sun-code`（**本包新增路由**，与基线 `router.rs:626` 的 `/sales/invites` 集合前缀同构；`{invite_id}` 为 `salesperson_invites.id` 数字；若实现改用 query 形式 `GET /api/v1/sales/invites/sun-code?invite_id=`，必须在实现 PR 同步本规格，禁止两种并存）：

1. 认证 → **严格 `IdentityKind::Salesperson`**（无主管/管理例外；Staff/Admin 不由此端点取图）；
2. 存在性 + 归属：`invite.salesperson_identity_id == view.session.identity_id`（`view.session.identity_id` 真实访问路径，R3.8.3）；不存在或非本人**统一 404 `INVITE_NOT_FOUND`**（不泄露存在性），此步**不扣减**任何冷却/配额；
3. 正缓存命中（未过期）→ 200 图片（异步 `hit_count+1`）；
4. 负缓存/熔断/共享冷却判定（跨副本用 `rate_limit_counters`，键 `suncode:cooldown:<invite_id>`；单邀请外呼冷却 10s；每用户 **30/min** 统一值，废弃 B-09-5 的 60/min 写法）→ 冷却中 **429 `RATE_LIMITED`** + `Retry-After`；
5. 未命中 → 取 stable_token（R3.7.5）→ 外呼微信太阳码接口（5s 超时）→ 成功则 UPSERT 缓存并返回；微信错误/超时 → 记共享冷却与熔断（连续失败阈值 5、熔断 30s，进程内 + PG 计数），返回 **409 `SUN_CODE_UNAVAILABLE`**（可重试，带 `Retry-After`），不透传微信 errmsg。

### R3.7.5 `stable_token` 缓存与 PostgreSQL 单飞（RN-10 三细节）

1. 取令牌先读 `wx_token_cache` 中 `app_id` 行：`secret_fingerprint = sha256(当前 active miniprogram_app_secret)` 必须匹配、`expires_at > now()+300s`、密文可解密；任一不满足按 miss。
2. 单飞：优先使用**会话级 advisory lock**（`pg_advisory_lock(hashtext('wx_token:'||app_id))`，外呼完成后 `pg_advisory_unlock`），避免在 `lock_timeout=3s` 的短事务内持有 xact 锁做 5s 外呼导致排队副本全部超时；若实现选择 `pg_advisory_xact_lock`，必须把 `lock_timeout` 调至 ≥8s 并限制同 app_id 排队数。
3. 锁内 **double-check**：重新读缓存；仅当「剩余有效期 >300s **且** 缓存令牌 ≠ 本次被判定失效的令牌值」时才直接复用（修复 40001 强刷拿到同一坏 token 再失败）。
4. 锁外/事务外调微信 `stable_token`（`grant_type=client_credential` 或现码 stable_token 协议），成功后 `INSERT ... ON CONFLICT (app_id) DO UPDATE` 写新密文/指纹/`expires_at`。
5. 锁超时回退读旧行时，仍须满足第 1 步指纹匹配与未过期；换密后指纹不匹配的旧 token 不得使用。
6. 解不开密文（主密钥轮换缺版本等）一律 cache miss 并走重新获取，不得返回旧明文；PITR 后 `TRUNCATE wx_token_cache`（R5.2）。

### R3.7.6 E5 管理端试生成

`POST /admin/settings/miniprogram/sun-code-preview`（E5 的 check 枚举 `sun_code_preview`）：要求 `settings.credentials.manage` + 密码 + 幂等；同样走 R3.7.3/R3.7.5 的缓存与单飞，但**不落** `wx_sun_code_cache` 的邀请归属键（预览图 `cache_key` 以 `preview=true` 参与哈希且不写表，或写短 TTL 隔离前缀——首版统一不写表）；失败错误码同 E10。

## R3.8 V4-A 小程序登录、身份顺序与客户门禁（Z-08/RN-13）

### R3.8.1 E11 `POST /api/v1/auth/mini/login` 唯一流程

请求（serde 两字段均可选，避免 phone-only 先触发缺 code 的 422）：

```json
{ "code": "<wx.login code，可选 string，1..128>", "phone": "<getPhoneNumber code，可选 string，1..128>" }
```

响应 200：现码会话结构（token/session 视图，字段与基线登录响应同构），会话 `active_identity_id` 指向 customer 身份。

1. **生产判定**统一用 `crates/app/src/config.rs:26` 的 `is_production()`（不另解析 `APP_ENV`）。
2. **生产环境**：
   - `code` 存在：只走 `code2Session`；微信返回任何错误（含 invalid code）**不回退** phone 模式，统一 **401 `AUTH_MINI_CODE_INVALID`** + 固定中文文案（如「微信登录凭证无效或已过期，请重新进入小程序」），**不透传**微信 `errmsg/errcode`；
   - `code` 缺失（含仅 phone）：**403 `AUTH_MINI_PHONE_LOGIN_DISABLED`**（首版不开放手机号一键登录兜底）。
3. **非生产**：允许测试桩 code（显式白名单前缀 `test:`，由 test-support 装配），不得在生产构建保留桩分支可达性（架构测试断言生产配置下桩 provider 不构造）。
4. 限频：同一真实客户端 IP **30 次/60s**（XFF 仅在 `TRUSTED_PROXY_HOPS`（默认 1）跳可信代理时按跳数取最右不可信地址，不信任任意 XFF）；全局 in-flight ≤100；同一 `code` 并发去重（同 code 并发请求合并为一次 code2Session 结果）。超限 **429 `RATE_LIMITED`**。
5. 写模型顺序（修复 disabled 不可达与 23505 锁内重查矛盾）：
   1. 开启事务，`SELECT pg_advisory_xact_lock(hashtext('wx_login:'||:app_id||':'||:openid)::bigint)`；
   2. 经 code2Session 得 `openid/unionid/session_key`（`session_key` 按秘密管理：不返回、不入审计/日志/Debug；首版不落库）；
   3. **先不带 status 查** `identities`：`SELECT i.id,i.status FROM identities i JOIN users u ON u.id=i.user_id WHERE u.id=:derived_user_id AND i.kind='customer'`（派生 user 见下一步；或经 `wechat_user_bindings` 按 `(app_id,openid)` 找到 `user_id`）：
      - 有行且 `status='active'` → 使用该 identity；
      - 有行且 `status='disabled'` → **403 `IDENTITY_DISABLED`**（复用现码 `AppError::IdentityDisabled`→`IDENTITY_DISABLED`，`core/error.rs:69-70,341,405`；事务回滚，不尝试插入，不新造 `ACCOUNT_DISABLED` 码）；
      - 完全无 customer 行 → 才创建最小写集：`users(openid=派生占位)`（见下）+ `identities(kind='customer',status='active')` + `wechat_user_bindings(app_id,openid,unionid,user_id,identity_id)`；
   4. **不创建 `customers` 行、不自动 approved**；客户档案由后续资料/审核流程创建（`customers.identity_id` 唯一）。
   5. 提交并签发会话（`sessions.active_identity_id=customer identity_id`）。
6. **派生占位 openid 规则（避免与真实 openid 的 `users.openid UNIQUE` 冲突）**：`users.openid = 'wx:' || :app_id || ':' || encode(digest(:app_id||':'||:openid,'sha256'),'hex')`（总长 ≤ 64+3+64=131；`users.openid` 为 text 无长度 CHECK，若实现侧有长度校验则截为 `'wx:'||left(sha256hex,32)` 并在规格实现 PR 固定）；真实 openid 只存 `wechat_user_bindings.openid`（明文个人数据，`b2b_ro` 无 SELECT，日志按 `o***<末4>` 脱敏）。
7. **23505 并发恢复（事务边界外）**：插入绑定撞 `wechat_user_bindings(app_id,openid)` 唯一约束（SQLSTATE **23505**）时，sqlx 事务必须已经 rollback（`pg_advisory_xact_lock` 随回滚释放，不存在「原事务锁内重查」）；用例在**新事务**中按 `(app_id,openid)` 查已提交绑定 → 取赢家 `user_id/identity_id` → 若身份 disabled 返回 403，否则补发会话；最多重试 **3 次**（每次重查+必要补建身份），仍失败 → 500（不得吞错）。
8. 登录审计 `auth.mini_login`（R3.6.2）；E11 响应头不携带任何秘密。

### R3.8.2 E11 响应与会话字段

业务代码访问当前客户身份一律 `view.session.identity_id`（真实结构 `SessionView { session: SessionSnapshot, .. }`，见 `crates/modules/src/identity.rs:618-625`、`crates/workflows/src/payment.rs:90-96`）；**禁止** `session.identity_id`（少一层）与 `session.active_identity_id`（SessionSnapshot 无此公开字段；`active_identity_id` 是 sessions 表列/内部快照字段）两种错误写法。

### R3.8.3 客户资格门禁拆分（修 `own_customer_id` 一刀切 Forbidden）

`crates/workflows/src/payment.rs:85-100` 的 `own_customer_id` 拆为三个确定性分支（保持现码查询，仅改错误映射与新增开关检查）：

| 情况 | HTTP / code | 说明 |
| --- | --- | --- |
| 会话无 customer 身份（未登录/Staff 会话调 C 端支付） | 401 `AUTH_REQUIRED` | 现码为 Forbidden 的未认证分支修正 |
| 有 identity 但无 `customers` 行（首登未建档） | **422 `CUSTOMER_PROFILE_INCOMPLETE`** | 引导补资料；不是 403 |
| `customers.status <> 'approved'`（pending/rejected/disabled） | **403 `CUSTOMER_NOT_APPROVED`** | 含 approved_at 为空 |
| approved 但 `customers.online_pay_enabled=false` | **403 `CUSTOMER_PAY_DISABLED`**（独立 `AppError` 变体，不复用 `FORBIDDEN`；`details:[{field:"customers.online_pay_enabled",reason:"disabled"}]`） | 客户级开关，默认 false，需审核/授权（`customers.rs:507-511` 写入路径） |
| 店铺级 `shop_settings.online_pay_enabled=false`（快照） | **422 `PAYMENT_CAPABILITY_NOT_READY`** + reason `shop_switch_off` | 与客户级交集；报价侧 `effective_payment_methods` 同步反映 |
| payer openid 未绑定（`wechat_user_bindings` 无当前 identity 对应 app_id/openid） | **422 `PAYMENT_OPENID_NOT_BOUND`** | prepay 需要 payer openid |

报价/支付方式：`crates/modules/src/customer.rs:1517-1523 effective_payment_methods(shop, customer)` 保持「店铺启用 ∩ 客户获准」语义；`shop` 入参的 cod/online 标志改由 `ConfigSnapshot.trade/payment` 提供（替换 `customers.rs:129-145` 直读），调用点 `quote.rs:244-245` 同步。AC 夹具必须同时置 `customers.status='approved'`、`approved_at=now()`、`customers.online_pay_enabled=true` 与店铺开关 true（R2.6.3）。

### R3.8.4 支付发起完整顺序（与 R3.3.3 衔接）

认证 → 客户资格五分支（R3.8.3）→ payer openid 绑定 → R3.4.5 快照硬门禁（active only）→ R3.3.3 共享锁/版本复核/落 created 单 → 事务外 prepay。任一前置拒绝均不得创建 `payments` 行、不得外呼微信；拒绝审计统一 `settings.config.gate_blocked` + `reason_code`（R3.6.2）。

## R3.9 `/health/ready` 与 `/health/live`、`/metrics`（Z-01 连带项）

1. `/health/live`：进程存活即可，无依赖检查。
2. `/health/ready`（匿名，无秘密标签）：检查项含 `db`、`migrations`（`schema_migrations.version = 34` 且无 dirty）、`secrets`（**仅** `SELECT name,key_version FROM app_secrets` 当前 6 名行的 `key_version` 是否都被主密钥环覆盖；**不解密、不尝试 GCM**；缺失覆盖 → **503**，体含 `active_key_version` 与 `missing_key_versions`，与现码 `crates/app/src/state.rs:1172-1198` 行为一致）、`fence`（R1.5 模式）。
3. **明确排除**于 secrets 检查：`app_secret_drafts`、`wx_token_cache`、`wechat_platform_keys`、`wechat_user_bindings`、单字段解密结果；**废弃 name 豁免白名单当前为空集**（未来仅能经修订书升版按显式 name 加入）。
4. 单字段读取解密失败保留 `.ok()` 降级（`configured=true,masked=null,decrypt_error=true`），不改变 ready 裁决（AC-RB07-02 唯一期望：解密失败 **200**；key_version 无覆盖 **503**）。
5. 热更新失败、C1–C5 外呼探测失败、公钥/APIv3 临期、副本未收敛均**不**使 ready 失败（仅状态卡/`/metrics`/告警）。
6. `/metrics` 由**独立监听器**提供（`build_metrics_router`，`crates/app/src/router.rs:954-959`；`METRICS_BIND_ADDR` 默认回环，`crates/app/src/config.rs:148`），不挂主业务路由。公网经主端口（含网关透传到主应用）`GET /metrics` 命中基线 fallback（`crates/app/src/router.rs:943,961-963`）→ 唯一 **404 `NOT_FOUND`**；本包**不新增**应用层 `/metrics` IP 白名单中间件，故不存在 403 分支。独立 metrics 端口的网段隔离由绑定地址与部署侧安全组保证（上线证据 EVID-13 记录绑定与外部探测），不属于 HTTP AC。指标不含秘密值、token、完整 URL（仅 route template 标签）。

---

# R4. 接口契约

## R4.0 错误信封与唯一错误码目录（Z-04）

### R4.0.1 信封（与现码 `crates/app/src/error.rs:29-42` 完全一致，不得改形）

```json
{
  "code": "VALIDATION_FAILED",
  "message": "参数校验失败",
  "request_id": "01J...",
  "details": [ { "field": "current_password", "index": null, "reason": "required" } ],
  "retry_after_seconds": 60
}
```

- 顶层固定键：`code: &'static str`、`message: String`、`request_id: String`；可选 `current_status`、`allowed_actions: string[]`（状态冲突平铺顶层，不塞 details）、**`details?: FieldError[]`（永远是数组；`FieldError={field:string, index?:number|null, reason:string}`，见 `crates/core/src/error.rs:12-20`）**、`retry_after_seconds?: u64`。
- 禁止把 `details` 渲染成对象；禁止新增顶层 `trace_id`（用 `request_id`）。成功响应不包 `{code:0,data}` 外壳（沿用基线）。
- 每个对外 `code` 必须同时：① 在本表有且仅有一行（唯一 HTTP 状态 + 唯一 AppError 变体/SQLSTATE 来源）；② 加入 `contracts/openapi.yaml` 的 `Error.code` 枚举（`core/error.rs:6-8` 约束，`contract_error_codes.rs` 测试守底）；③ 在 R6 至少一条 AC 中被唯一断言。

### R4.0.2 业务错误码唯一目录（一码一 HTTP；新码必须配独立 `AppError` 变体）

| code | HTTP | 来源（AppError 变体 / DB / 中间件） | 唯一语义与典型触发 |
| --- | --- | --- | --- |
| `AUTH_REQUIRED` | 401 | `AppError::AuthRequired`（现码） | 无会话/会话失效；未认证访问受护端点（旧 E0 路由例外：410 先于认证） |
| `INVALID_CREDENTIALS` | 401 | `AppError::InvalidCredentials`（现码） | Staff 登录名/口令错误（登录端点；配置强认证密码错用 422 `VALIDATION_FAILED`，不得用本码） |
| `AUTH_MINI_CODE_INVALID` | 401 | **新增** `AppError::MiniCodeInvalid` | E11 生产 code2Session 失败/无效 code；固定中文文案，不透传微信 errmsg |
| `PAYMENT_CALLBACK_SIGNATURE_INVALID` | 401 | **新增** `AppError::CallbackSignatureInvalid` | E15 验签失败、时间戳非法/超窗、无匹配 active 平台公钥、紧急退役 key |
| `FORBIDDEN` | 403 | `AppError::Forbidden`（现码） | 已认证但缺权限码/非 Staff 端点守卫/委派目标含非 Staff |
| `IDENTITY_DISABLED` | 403 | `AppError::IdentityDisabled`（现码） | 身份 `status='disabled'`（含 E11 命中 disabled customer identity） |
| `CUSTOMER_DISABLED` | 403 | `AppError::CustomerDisabled`（现码） | 客户档案被停用（履约外的新下单拦截） |
| `CUSTOMER_NOT_APPROVED` | 403 | **新增** `AppError::CustomerNotApproved` | 有 customers 行但 `status<>'approved'`（pending/rejected）或 approved_at 为空 |
| `CUSTOMER_PAY_DISABLED` | 403 | **新增** `AppError::CustomerPayDisabled` | approved 客户但 `customers.online_pay_enabled=false` |
| `AUTH_MINI_PHONE_LOGIN_DISABLED` | 403 | **新增** `AppError::MiniPhoneLoginDisabled` | 生产 E11 无 code（含仅 phone） |
| `NOT_FOUND` | 404 | `AppError::NotFound`（现码） | 通用资源不存在 |
| `INVITE_NOT_FOUND` | 404 | **新增** `AppError::InviteNotFound` | E10 邀请不存在或不属于当前 Salesperson（统一不泄露存在性） |
| `INVITE_SCENE_INVALID` | 404 | **新增** `AppError::InviteSceneInvalid` | E9 预览常量命中、scene 非法或查无邀请（统一码） |
| `SETTINGS_LEGACY_WRITE_REMOVED` | 410 | **新增** `AppError::SettingsLegacyWriteRemoved`（路由层收口，不进用例） | E0-1/E0-2 任意方法 PUT；E0-3 支付组字段/`group=payment` |
| `VALIDATION_FAILED` | 422 | `AppError::Validation(Vec<FieldError>)`（现码） | 所有字段格式/类型/缺字段；**强认证密码缺失或错误**（details reason=required/incorrect）；attestations 非数组；secrets/clears 同现 |
| `REQUEST_FIELD_UNKNOWN` | 422 | **新增** `AppError::RequestFieldUnknown` | 严格 schema 多余键（含 `groups` 与 `group` 冲突、`c5_active_only`、未知枚举、`wechatpay_` 未知前缀在新端点） |
| `CUSTOMER_PROFILE_INCOMPLETE` | 422 | **新增** `AppError::CustomerProfileIncomplete` | 有 customer identity 但无 `customers` 行（未建档） |
| `PAYMENT_OPENID_NOT_BOUND` | 422 | **新增** `AppError::PaymentOpenidNotBound` | payer 缺有效 `wechat_user_bindings` openid |
| `PAYMENT_CONFIG_INCOMPLETE` | 422 | **新增** `AppError::PaymentConfigIncomplete` | active 支付配置缺必填项或秘密不可解密（details 逐项 missing/undecryptable） |
| `PAYMENT_CAPABILITY_NOT_READY` | 422 | **新增** `AppError::PaymentCapabilityNotReady` | 能力位 false（无时间窗内平台公钥、店铺开关 off 等）；details reason 区分 |
| `CALLBACK_URL_NOT_CANONICAL` | 422 | **新增** `AppError::CallbackUrlNotCanonical` | notify/refund URL 不符合 PUBLIC_BASE_URL + 固定路径 |
| `ATTESTATION_INVALID` | 422 | **新增** `AppError::AttestationInvalid` | attestations 含未知键或缺必选键（details 给 unknown_key/missing:<key>） |
| `PLATFORM_KEY_INVALID` | 422 | **新增** `AppError::PlatformKeyInvalid` | PEM 不可解析/非 SPKI/RSA<2048/fingerprint 不符 |
| `PLATFORM_KEY_CONFLICT` | 422 | **新增** `AppError::PlatformKeyConflict` | 同 key_id 提交了不同公钥内容（密钥不可变） |
| `RETIRE_WINDOW_CONFIRM_REQUIRED` | 422 | **新增** `AppError::RetireWindowConfirmRequired` | retire_window_hours>24 但 `extended_retire<>true` |
| `RETIRE_WINDOW_OUT_OF_RANGE` | 422 | **新增** `AppError::RetireWindowOutOfRange` | retire_window_hours 不在 1–72、previous_window_hours 不在 1–24 |
| `SSRF_BLOCKED` | 422 | **新增** `AppError::SsrfBlocked` | E4 连通性目标解析到内网/元数据地址等 SSRF 防护命中（仅允许经批准的主机与端口） |
| `PAYMENT_CALLBACK_PAYLOAD_INVALID` | 400 | **新增** `AppError::CallbackPayloadInvalid` | 验签通过但 resource 解密失败/报文结构非法 |
| `PAYMENT_CALLBACK_IDENTITY_MISMATCH` | 400 | **新增** `AppError::CallbackIdentityMismatch` | 回调 mchid/appid ≠ 当前锁定身份 |
| `CONFIG_VERSION_CONFLICT` | 409 | **新增** `AppError::ConfigVersionConflict` | `expected_version` 与 `shop_settings.version` 不符；下单锁内重建版本仍不一致 |
| `DRAFT_REVISION_CONFLICT` | 409 | **新增** `AppError::DraftRevisionConflict` | `expected_draft_revision`/`draft_revisions` CAS 不符 |
| `IDEMPOTENCY_KEY_REUSED` | 409 | `AppError::IdempotencyKeyReused`（现码） | 同作用域同键不同 request_hash |
| `PAYMENT_MERCHANT_IDENTITY_LOCKED` | 409 | **新增** `AppError::PaymentMerchantIdentityLocked` | 首绑后改 mchid/effective_appid；或首绑前置不满足时尝试写身份（含已有成功交易） |
| `PAYMENT_IDENTITY_BINDING_CONFLICT` | 409 | **新增** `AppError::PaymentIdentityBindingConflict` | 首绑并发竞争/锁定形状校验在写库瞬间失败（含绑定相关 23505 映射；正常 advisory 锁下不应出现，出现即告警） |
| `SUN_CODE_UNAVAILABLE` | 409 | **新增** `AppError::SunCodeUnavailable` | 微信太阳码外呼失败/熔断/图片 magic 不符（可重试） |
| `SETTINGS_WRITE_FENCE_ACTIVE` | 503 | **新增** `AppError::SettingsWriteFenceActive`（栅栏中间件） | F1/F2 模式下写请求被拒；带 `Retry-After: 30` |
| `DB_LOCK_TIMEOUT` | 503 | `AppError::DbLockTimeout` ← SQLSTATE `55P03`（现码） | advisory/行锁 `lock_timeout` 超时（下单共享锁、令牌单飞等） |
| `RATE_LIMITED` | 429 | `AppError::RateLimited{retry_after_seconds}`（现码） | 密码第 11 次、E9/E10/E11/E14/E4/E5 限频 |
| `INTERNAL` | 500 | `AppError::Internal/NotImplemented`（现码） | 未预期错误；不得用于可预期业务分支；不泄露内部细节 |

**废弃码（禁止出现在新代码/openapi 枚举/AC 期望中，仅允许在本规格「废弃」语境与 CI 禁用词守卫中出现）**：`PASSWORD_INCORRECT`(403)、`PAYMENT_MERCHANT_SWITCH_BLOCKED`、`UNKNOWN_ATTESTATION`、`ATTESTATION_REQUIRED`、`ACCOUNT_DISABLED`（复用 `IDENTITY_DISABLED`）、`PAYMENT_LOCK_BUSY`（复用 `DB_LOCK_TIMEOUT`）、`v4a_login_ready` 作为能力位键名、`settings.payment.gate_blocked`、`settings.config.source_reverted`、`shop.revert_env`、`permission.change.denied` 作为 action。

### R4.0.3 数据库负向 SQLSTATE 唯一目录（R6 真库断言用）

| SQLSTATE | 含义 | 本包典型触发 |
| --- | --- | --- |
| `42501` | insufficient_privilege | `SET LOCAL ROLE b2b_ro` 后查 `app_secrets/settings_drafts/app_secret_drafts/settings_group_state/settings_revisions/wechat_platform_keys/wx_token_cache/wx_sun_code_cache/wechat_user_bindings`；`b2b_app` 改无特权列/删只增表 |
| `42703` | undefined_column | 经 `app_secrets_meta` 查 `cipher_text`；以 `b2b_app` 尝试不存在/未授权列（列级特权失败通常是 42501，视图缺列是 42703） |
| `23505` | unique_violation | 重复 `(app_id,openid)` 绑定、重复 scene_key、重复 `(scope,key,actor_identity_id)` |
| `23514` | check_violation | 非法 `(group,field)` 秘密组合、非法退款状态 `closed`、非法 content_type、retired_after NULL 之外的 CHECK、scene 长度/正则由用例层先拦（库 CHECK 为兜底） |
| `23502` | not_null_violation | 显式向 `wechat_platform_keys.retired_after` 插 NULL、scene_key 回填后违例 |
| `55P03` | lock_not_available | `lock_timeout` 内未取得 advisory/行锁 → 应用映射 503 `DB_LOCK_TIMEOUT` |
| `40001` | serialization_failure | 可序列化事务冲突（本包默认 read committed；仅显式重试场景） |
| `25P02` | in_failed_sql_transaction | 负向测试中同一事务捕获错误后未 rollback 继续执行——测试夹具必须每断言用 savepoint 或新事务，禁止把 25P02 当目标错误 |

## R4.1 端点总表（E0–E15 + E-IMP；路径全部对齐基线或标注新增）

所有 Admin 端点前缀 `/api/v1`（`router.rs:29,942`）；健康检查在根路径；`/metrics` 为独立监听（`router.rs:940-957`）。

| 编号 | 方法与路径 | 认证/授权 | 成功 | 唯一负向期望（码 / SQLSTATE） |
| --- | --- | --- | --- | --- |
| E0-1 | `PUT /api/v1/admin/settings/miniprogram`（基线 L172-174） | **无（收口中间件最前置）** | — | 任意请求 **410 `SETTINGS_LEGACY_WRITE_REMOVED`**；栅栏 on 时优先 503 `SETTINGS_WRITE_FENCE_ACTIVE`（R1.5） |
| E0-2 | `PUT /api/v1/admin/settings/map`（基线 L176-178） | 同上 | — | 同 E0-1（410；栅栏 503） |
| E0-3 | `PUT /api/v1/admin/settings/shop`（基线 L169-171） | 收口在 body 解析后按字段裁决；shop/trade 走现码 Staff+`settings.manage` | shop/trade 非密写入 200（现码结构） | 支付字段/`group=payment` **410**（整请求不写）；栅栏 503；shop/trade 字段校验失败 422 `VALIDATION_FAILED` |
| E1 | `GET /api/v1/admin/settings/state`（**新增**；聚合状态/能力/版本，替代分散 GET 的新读模型；旧三个 GET 保留） | Staff + `settings.manage` 或 `settings.credentials.manage` | 200 `SettingsStateView`（R4.2） | 401 `AUTH_REQUIRED`；403 `FORBIDDEN`（响应 code 唯一；拒绝同时写审计动作 `access.denied`，它是 action 名而非响应 code，见 R3.6.2） |
| E2-D | `PUT /api/v1/admin/settings/drafts/{group}`（**新增**） | R1.1 矩阵（敏感组 credentials.manage+密码；sun_code 仅 manage） | 200 `DraftView`（或 `unchanged:true`） | 401；403；422 `VALIDATION_FAILED`/`REQUEST_FIELD_UNKNOWN`/`CALLBACK_URL_NOT_CANONICAL`/`PLATFORM_KEY_INVALID`/`ATTESTATION_INVALID`（attestations 若随草稿）；409 `DRAFT_REVISION_CONFLICT`/`IDEMPOTENCY_KEY_REUSED`；429；503 栅栏 |
| E2-P | `POST /api/v1/admin/settings/publish`（**新增**） | credentials.manage（sun_code 例外）+密码（例外免）+幂等 | 200 `PublishResult` | 401/403；422 各业务码（见 R3.5/R3.4.3/R4.0.2）；409 `CONFIG_VERSION_CONFLICT`/`DRAFT_REVISION_CONFLICT`/`PAYMENT_MERCHANT_IDENTITY_LOCKED`/`PAYMENT_IDENTITY_BINDING_CONFLICT`/`IDEMPOTENCY_KEY_REUSED`；429；503 |
| E2-X | `POST /api/v1/admin/settings/drafts/{group}/discard`（**新增**） | 同 E2-D 敏感级 | 200 `{draft_revision,draft_dirty:false}` | 同 E2-D，另 409 双 CAS |
| E2-R | `POST /api/v1/admin/settings/drafts/{group}/rollback`（**新增**） | credentials.manage+密码+幂等 | 200 `DraftView`+`missing_secret_fields` | 404 `NOT_FOUND`（target revision 不存在）；409 `DRAFT_REVISION_CONFLICT`/`CONFIG_VERSION_CONFLICT` |
| E2-V | `POST /api/v1/admin/settings/shop/revert-env`（**新增**；F2 唯一写） | credentials.manage+密码+幂等+`expected_version` | 200 `{config_version,payment_source_mode:"env",online_pay_enabled:false}` | 409 `CONFIG_VERSION_CONFLICT`/`IDEMPOTENCY_KEY_REUSED`；422 `VALIDATION_FAILED`（confirm/密码）；F1 下 503 `SETTINGS_WRITE_FENCE_ACTIVE`（F2 下放行） |
| E-IMP | `POST /api/v1/admin/settings/env-import`（**新增**；把 env 引导值导入草稿，不直接激活） | credentials.manage+密码+幂等 | 200 `DraftView`（来源标记 `imported_from_env`） | 422 `VALIDATION_FAILED`/`REQUEST_FIELD_UNKNOWN`；409 `DRAFT_REVISION_CONFLICT` |
| E4 | `POST /api/v1/admin/settings/connectivity-test`（**新增**） | R1.1（c5-only 可 manage；其余 credentials.manage） | 200 逐项 `{check,ok,detail_code?}`（不含秘密） | 422 `REQUEST_FIELD_UNKNOWN`（c5+draft）/`SSRF_BLOCKED`；429 `RATE_LIMITED`；503 栅栏 |
| E5 | `POST /api/v1/admin/settings/miniprogram/test`（**新增**；body `checks` 含 `sun_code_preview` 等） | credentials.manage+密码+幂等 | 200 测试结果（sun_code_preview 返回 image/png 或 JSON 探测结果） | 429；409 `SUN_CODE_UNAVAILABLE`；422 微信配置缺失 `PAYMENT_CONFIG_INCOMPLETE`（支付探测） |
| E6 | `POST /api/v1/admin/settings/reload`（**新增**） | credentials.manage+幂等 | 200 `{config_version,reloaded:true}` | 409 `IDEMPOTENCY_KEY_REUSED`；503 栅栏；reload 失败 500 `INTERNAL`（旧持有者继续服务） |
| E7 | `GET /api/v1/admin/settings/capabilities`（**新增**；能力位/版本/栅栏只读） | Staff（两权限任一） | 200 `CapabilityView` | 401；403 |
| E8 | `GET /api/v1/admin/audit-logs`、`GET /api/v1/admin/audit-logs/{id}`（基线 L658-659） | Staff + `audit.view` | 200 分页/详情（版本化投影） | 403；404 `NOT_FOUND`（详情不存在）；查询参数 422 `VALIDATION_FAILED` |
| E9 | `POST /api/v1/invites/scene-resolve`（**新增**，与基线 L532 `/invites/{token}/resolve` 同域） | 公开（限流） | 200 同 `InviteResolution` 结构 + `Cache-Control: no-store` | 404 `INVITE_SCENE_INVALID`（含预览常量）；429 `RATE_LIMITED` |
| E10 | `GET /api/v1/sales/invites/{invite_id}/sun-code`（**新增**） | 严格 Salesperson 本人 | 200 `image/png` 或 `image/jpeg`（透传 Content-Type） | 401；**404 `INVITE_NOT_FOUND`**（不存在/非本人，归属先于冷却）；429 `RATE_LIMITED`；409 `SUN_CODE_UNAVAILABLE` |
| E11 | `POST /api/v1/auth/mini/login`（基线 L39） | 公开（限流+in-flight 去重） | 200 现码会话响应 | 401 `AUTH_MINI_CODE_INVALID`；403 `AUTH_MINI_PHONE_LOGIN_DISABLED`/`IDENTITY_DISABLED`；429 |
| E12 | `GET /health/live`、`GET /health/ready`（根路径，基线 L940-941）；`GET /metrics`（独立监听器，L954-959） | live/ready 匿名；metrics 独立端口内网可达 | 200；ready 失败 503 | ready：503（DB/migration/secrets key_version 未覆盖；体含 `active_key_version/missing_key_versions`）；公网经主端口 `GET /metrics` → **404** `NOT_FOUND`（基线 fallback，无 403 分支）；独立端口网段隔离为部署验证项（R3.9-6） |
| E13 | `POST /api/v1/invites/{token}/resolve`（基线 L532）及业务员兼容入口 `POST /api/v1/sales/invites/{token}/resolve`（基线 L628，同一 `resolve_invite` workflow） | 客户入口公开（限流）；兼容入口需登录会话 | 200 `InviteResolution`（字段恰为 `salesperson_id/salesperson_name/ownership_changed/current_owner_id`，`routes/customer.rs:137-142,360-365`） | token 不存在/非 active/过期统一 **404 `NOT_FOUND`**（`adapters/src/repositories/customers.rs:1228-1242` 查无 `.ok_or(AppError::NotFound)` → `core/error.rs:342,407`）；未认证调兼容入口 **401** `AUTH_REQUIRED`；429 `RATE_LIMITED` |
| E14 | `POST /api/v1/payments/{payment_no}/sync`（基线 L304） | 客户本人（支付单归属）/Staff 权限按现码 | 200 支付状态视图 | 401；403 `FORBIDDEN`（非本人）；404 `NOT_FOUND`；422 `PAYMENT_CAPABILITY_NOT_READY`（快照不可用）；429 |
| E15 | `POST /api/v1/callbacks/wechatpay/order`、`POST /api/v1/callbacks/wechatpay/refund`（基线 L307-312） | 微信签名（无会话；验签即边界） | 200 微信协议应答 `{code:"SUCCESS",...}`（上游协议体，非 R4.0 信封） | 401 `PAYMENT_CALLBACK_SIGNATURE_INVALID`；400 `PAYMENT_CALLBACK_PAYLOAD_INVALID`/`PAYMENT_CALLBACK_IDENTITY_MISMATCH`；状态映射违例 23514（服务端不得写 closed） |
| E-IMP(幂等中间件) | 所有标记 `Idempotency-Key` 的写 | 顺序见 R1.6-4 | 重放首次 `response_code/body` | 同键异 hash 409 `IDEMPOTENCY_KEY_REUSED`；缺键（需要键的端点）422 `VALIDATION_FAILED` details field=`Idempotency-Key` reason=`required` |

注：基线已存在的 `POST /api/v1/orders/{order_no}/payments`（L301）是下单发起端点（R3.3.3/R3.8.4 改造对象，不是新编号）；其负向码按 R3.8.3 表（401/403/422/409/503）断言，AC 归入 AC-RB06 与 AC-SNAP。

## R4.2 请求/响应 Schema（严格字段闭集；serde `deny_unknown_fields`）

### R4.2.1 E2-D `PUT /admin/settings/drafts/{group}` — `DraftEnvelope`（修正版，取代 v3 信封）

```json
{
  "expected_draft_revision": 3,
  "expected_version": 12,
  "confirm": true,
  "current_password": "可选；敏感组必带",
  "values": { },
  "secrets": { "api_v3_key": "仅写；键闭集见 R3.1.2" },
  "clears": ["api_v3_key_clear"],
  "attestations": ["external_checklist_confirmed"]
}
```

- 顶层允许键**恰好**：`expected_draft_revision`(i64，必填)、`expected_version`(i64，可选提示，不阻塞)、`confirm`(必须 true)、`current_password`(string|null)、`values`(object)、`secrets`(object)、`clears`(string[])、`attestations`(string[]，可省略，保存时仅做格式/未知键校验，必选条件在 E2-P 裁决)、`change_summary`(string，可选 ≤500)。**删除 v3 的手填 `previous`/`previous_clear`/`ttl_seconds`/`merchant_switch` 字段**；出现即 422 `REQUEST_FIELD_UNKNOWN`。
- `values` 按 R3.1.2 组闭集校验；`secrets` 键闭集恰为 5 个短名（`api_v3_key/mch_private_key/app_secret/amap_key/amap_security_code`）；`clears` 闭集恰为 5 个 `*_clear`（R3.1.2）。
- 响应 200 `DraftView`：

```json
{
  "group": "payment",
  "draft_revision": 4,
  "draft_dirty": true,
  "expected_version_hint": 12,
  "values": { "wechat_mch_id": "1900000001", "notify_url": "https://mall.example.com/api/v1/callbacks/wechatpay/order" },
  "secrets_state": [
    { "field": "api_v3_key", "configured": true, "masked_tail": "****aB3x", "fingerprint_sha256": "…64hex", "key_version": 2 },
    { "field": "mch_private_key", "configured": false }
  ],
  "clears_pending": [],
  "updated_at": "2026-12-28T11:00:00Z"
}
```

`secrets_state` 只给状态/掩码/指纹/版本，**永不回明文与密文**；`masked_tail` 匹配 `^\*{4}[A-Za-z0-9]{4}$`。

### R4.2.2 E2-P `PublishRequest`（唯一跨组契约）

```json
{
  "group": "payment",
  "groups": ["miniprogram", "payment"],
  "expected_version": 12,
  "draft_revisions": { "payment": 4, "miniprogram": 2 },
  "confirm": true,
  "current_password": "…",
  "attestations": ["external_checklist_confirmed", "merchant_identity_initial_bind_confirmed"],
  "retire_window_hours": 24,
  "extended_retire": false,
  "previous_window_hours": 24,
  "emergency_retire_key_ids": [],
  "change_summary": "首绑+公钥轮换"
}
```

- `group` 与 `groups` 二选一（R3.1.5）；`groups` 长度 1–2 且元素唯一、命中四组闭集；同请求原子发布，共享同一新 `config_version`。
- 响应 200 `PublishResult`：`{config_version:13, source_mode:"db", unchanged:false, groups:[{group, active_revision, draft_revision, unchanged:false}], attestations_recorded:[...], apiv3_previous_expires_at?:string}`。

### R4.2.3 E2-X / E2-R / E2-V / E-IMP

- `DiscardRequest`：`{expected_draft_revision, expected_version, confirm:true, current_password?}`。
- `RollbackCreateRequest`：`{target_revision_no?:i64, target_config_version?:i64（二选一）, reason:string(1..500), expected_draft_revision, confirm:true, current_password}`；响应 `DraftView` + `missing_secret_fields:string[]`。
- `RevertEnvRequest`（E2-V）：`{expected_version:i64, reason:"rollback_image"|"drill"|"emergency"（闭集）, confirm:true, current_password:string, Idempotency-Key 头}`；无 `group`（固定 payment）。服务端同事务执行 `payment_source_mode='env'`、`online_pay_enabled=false`、`version=version+1`（R5.2）。
- `EnvImportRequest`（E-IMP）：`{group, expected_draft_revision, confirm:true, current_password, source:"env", keys?:string[]（限该组 env 映射闭集）}`；只写草稿，响应 `DraftView`。

### R4.2.4 E9/E11/E10

- E9 `SceneResolveRequest={scene_key:string}`；200 体与基线 `InviteResolution` 同构（不新造字段名；实现以 `crates/app/src/routes/customer.rs::resolve_invite` 响应结构为准），响应头 `Cache-Control: no-store`。
- E11 `MiniLoginRequest={code?:string, phone?:string}`（均可选，`deny_unknown_fields`）；200 复用基线登录响应（会话 token 结构），不新增 `need_profile` 布尔（未建档由后续支付 422 `CUSTOMER_PROFILE_INCOMPLETE` 引导）。
- E10 成功为图片二进制（非 JSON 信封）；失败为 R4.0 JSON 信封。

### R4.2.5 E1/E7 读模型

- `SettingsStateView`：`{config_version, payment_source_mode, fence_mode, groups:[{group, active_revision, draft_revision, draft_dirty, last_published_config_version}], shop:{...非密}, trade:{...}, miniprogram:{app_id, app_secret_state}, map:{amap_key_state, amap_security_code_state}, payment:{wechat_mch_id, wechat_pay_app_id, effective_appid, wechat_mch_serial_no, notify_url, refund_notify_url, online_pay_enabled, identity_locked, locked_mch_id, locked_effective_appid, key_states[], platform_keys:[{key_id,status,not_before,retired_after,fingerprint}], apiv3_previous_expires_at?}}`。所有秘密仅 `*_state` 掩码对象。
- `CapabilityView`：`{config_version, source_mode, capabilities:{wechat_login_v4a_ready,sun_code_ready,payment_ready}, callback_urls:{order,refund}, sun_code_ttl_seconds:2592000}`（TTL 只读常量回显，无修改入口）。

---

# R5. 发布、回滚与恢复 Runbook

## R5.1 正向发布顺序（M4 上线）

1. **M1 签字门禁**：AGENTS-R9-REV-20261228-01 v1.0 完成 LEO/安全/运维三方签字与 SHA-256 归档（Z-01；R7-M1-0）；未签字不得合并 C1 秘密对象代码与执行带外授权（可并行范围见修订书 §1.3）。
2. **迁移**：`b2b-migrate` 升级到 34（0031–0034 单事务顺序执行）；CI 终态 verify（含更新后的 0025 assert）全绿；记录 `schema_migrations.version=34`。
3. **密钥环**：生产注入 `APP_SECRETS_MASTER_KEY`/版本（含旧版本用于解密）、`IDEMPOTENCY_HMAC_KEY`（独立 ≥32B）、`PUBLIC_BASE_URL=https://<正式域名>`；确认 `/health/ready` 的 secrets 检查 200。
4. **P1 授权**：按 R1.3 由运维带外脚本给 `IMPL_GROUP` 临时授权（名单此时必须已由 LEO 书面给出，D-拍2），完成后验证会话 bump。
5. **部署 F1 栅栏**：`SETTINGS_WRITE_FENCE=rolling` → 部署新镜像（迁移已先行）→ 滚动完成、ready 全 200、E15 回调与 E11 登录冒烟通过 → 栅栏置 `off`。
6. **配置录入（草稿→发布）**：E2-D 录 payment/miniprogram/map/sun_code 草稿（含 5 个秘密字段、平台公钥 PEM、canonical 回调 URL）→ E2-P 首绑发布（R3.3.1 前置必须满足；生产无试用勾选要求）→ E1 核对状态/版本/掩码 → E4 c1–c5 连通性 → E5 太阳码试生成。
7. **小额验证（P11）**：沙箱或真实小额走完整链路：登录→建档审核+双开关→下单→prepay→支付→E14 查单→E15 回调→退款→退款回调；核对 `payments.config_version` 与审计。
8. **P1 收尾**：R1.3-4 收尾事务收回 `IMPL_GROUP` 权限并 bump；客户负责人组持码；EVID-13 归档。

## R5.2 回滚顺序（F2 + E2-V；Z-02 唯一口径）

触发：新镜像/新配置出现必须回退的缺陷。顺序**不可调换**：

1. **置 F2 栅栏** `SETTINGS_WRITE_FENCE=rollback`（除 E2-V 外所有配置写返回 503 `SETTINGS_WRITE_FENCE_ACTIVE`，含 E2-P/E2-D）。
2. **执行 E2-V** `POST /api/v1/admin/settings/shop/revert-env`：带 `expected_version`、强密码、幂等键、`reason`；服务端**同一事务**完成：
   - `UPDATE shop_settings SET payment_source_mode='env', online_pay_enabled=false, version=version+1 WHERE id=1 AND version=:expected_version`（CAS 不符 → 409 `CONFIG_VERSION_CONFLICT`，不覆盖）；
   - 插 `settings_revisions`（group=`payment`，payload 标记 source_mode=env 与强制关开关）；
   - 写审计 `settings.config.reverted_env`（`config_version/payment_source_mode:"env"/online_pay_enabled:false/reason`）；
   - 事务提交后替换快照持有者为 env 装配（R3.2.2-4）。
   - **不存在**「或确认 env 配置完整即可保持 `online_pay_enabled=true`」的分支：旧镜像不消费 DB 凭据/V4-A 能力位，保持 true 会让流量进入不可用支付链路；强制 false 是唯一行为。
3. **退镜像**：回退到上一稳定镜像（其支付租约从基线既有 env 变量 `PAYMENT_*` 装配，`config.rs:408-415`）；确认 env 中商户号/证书/回调 URL 与微信平台一致；`/health/ready` 200。
4. **回调与在途单**：E15 回调在 F1/F2 下始终放行；旧镜像按 env 商户身份验签；若 DB 已首绑而 env 身份不同，回滚前由运维核对 env 商户身份必须与 `locked_mch_id/locked_effective_appid` **相同**（首版无旧商户已支付单，R3.3.2；不同则禁止回切 env，按事故流程处理，不得改库绕过锁定）。
5. **缓存处置**：
   - 普通镜像回滚（无 PITR）：`wx_token_cache` 可保留（密文与密钥环匹配即可）；若怀疑令牌污染，`TRUNCATE wx_token_cache;`（需表属主/迁移角色；`b2b_app` 有 DELETE 但 TRUNCATE 需属主），副本下次取令牌自动重建。
   - **PITR 恢复后**：必须 `TRUNCATE wx_token_cache;` 与 `TRUNCATE wx_sun_code_cache;`（恢复点之后的令牌/图片缓存可能引用旧秘密指纹或未来失效行；太阳码缓存可按需保留，但首版统一截断避免指纹错配）；重录恢复点之后变更过的凭据（PITR 会回退 `app_secrets`/草稿），核对 `config_version`/`payment_source_mode`，重新前向执行 0031–0034（若恢复点早于迁移），重跑 verify assert，再做签名向量与小额验证。
6. **恢复正向**：缺陷修复后按 R5.1 第 5–8 步重新滚动与发布；E2-P 成功即把 `payment_source_mode` 置回 `'db'`（R3.1.5-7）。

## R5.3 应急：平台公钥泄露

1. F1 或保持栅栏 off（公钥轮换属于 E2-P，若栅栏 on 需先经运维临时允许或走 DB 受控脚本——首选临时 off 并在运维审计记录）。
2. E2-P 提交新 `platform_keys` 全量数组（含新 key）+ `emergency_retire_key_ids=[泄露 key_id]` + `retire_window_hours`（紧急场景被显式退役的 key 立即失效，窗口参数对其无意义）+ `external_checklist_confirmed` + 强密码 + 幂等。
3. 验证：旧 key 签名回调立即 401 `PAYMENT_CALLBACK_SIGNATURE_INVALID`；新 key 回调 200；审计 `settings.draft.published` 含 emergency 列表，公钥表旧行 `status='retired',retired_after=发布时刻,emergency_retired=true`。
4. 微信侧平台证书轮换由微信平台机制保证；本系统只信任 `wechat_platform_keys` 内时间窗有效行。

---

# R6. 验收标准（AC 全集）与证据

## R6.1 通用测试方法（所有 AC 必须遵守）

1. **真库**：DB 类 AC 在 CI integration 真库（PostgreSQL，非 sqlx offline 缓存）执行；迁移到 34 后跑 `migrations/verify/0031_*_assert.sql` 与更新后的 `0025_*_assert.sql`。
2. **角色切换**：`b2b_ro` 是 NOLOGIN（`0001_init.sql`）。负向特权测试在超级用户/属主会话内 `SET LOCAL ROLE b2b_ro;`（SET ROLE 本身必须成功），随后**只执行目标 SQL 并捕获其 SQLSTATE**；每个目标断言使用独立事务或 savepoint，捕获 `42501/42703/23514/23505/23502/55P03` 后立即 rollback，不得把 `25P02` 当作预期。
3. **HTTP 断言**：每条负向 AC 断言且仅断言一个 HTTP 状态与一个顶层 `code`（R4.0.2），并断言 `request_id` 存在、`details` 形态（数组/缺省）；不得写「422 或 409」二选一。DB 负向 AC 只断言一个 SQLSTATE。
4. **夹具**：客户支付夹具必须显式 `customers.status='approved'`、`approved_at=now()`、`customers.online_pay_enabled=true`、`shop_settings.online_pay_enabled=true`、`wechat_user_bindings` 行存在；缺任一夹具的「失败」结论无效。
5. **外部依赖**：微信/高德外呼在 CI 使用录制向量或 test-support mock（`APP_ENV=test`），但加密、CAS、锁、GRANT、SQLSTATE、缓存键/哈希必须走真实代码与真库。
6. **证据编号**：EVID-01～13（R6.3）对应复审放行条件；每条 AC 在测试名或报告中回链 AC 编号。

## R6.2 AC 明细

### A. 旧入口收口与栅栏（AC-LEGACY-01～06、AC-RB01-01～04）

| AC | 前置/步骤 | 唯一期望 |
| --- | --- | --- |
| AC-LEGACY-01 | 无任何认证，`PUT /api/v1/admin/settings/miniprogram` 带任意合法/非法 body | **410** `SETTINGS_LEGACY_WRITE_REMOVED`；响应在 body 解析前产生；无审计外的写库（仅 `settings.legacy_write.denied` failed 审计） |
| AC-LEGACY-02 | 任意身份 `PUT /api/v1/admin/settings/map` | **410** 同码；`amap_key/amap_security_code` 仅可经 E2-D `group=map` 写入 |
| AC-LEGACY-03 | Staff+manage，`PUT /admin/settings/shop?group=payment` 带完整支付字段 | **410**；`details[]` 逐字段 reason=`payment_fields_require_draft_publish_flow`；请求前后 `shop_settings` 全行与 `app_secrets` 哈希一致（零部分写入） |
| AC-LEGACY-04 | 同端点 `group=shop` 但 body 含 `wechatpay_api_v3_key`（及一个 `wechatpay_foo` 未知前缀键） | **410** `SETTINGS_LEGACY_WRITE_REMOVED`（优先于 422）；两字段均不落库；审计 `rejected_fields` 含两名 |
| AC-LEGACY-05 | `group=shop` 仅改 `shop_name/address/logo_key` | **200**（现码响应结构）；GET 回读一致；审计为现码 shop 更新动作（非 legacy denied） |
| AC-LEGACY-06 | `group=trade` 改 `auto_confirm_days`；存在 `pay_timeout_minutes` 内未结订单 | **200**；新值只影响改后新计时，进行中订单关单时间不被回溯（沿用 b3 既有时序断言） |
| AC-RB01-01 | `SETTINGS_WRITE_FENCE=rolling`：E2-D/E2-P/E2-V/E6 各发一请求；同时 GET E1、E15 回调、E9 | 四个写均 **503** `SETTINGS_WRITE_FENCE_ACTIVE` + `Retry-After:30`；GET/E15/E9 正常（E15 按验签结果，不因栅栏 503） |
| AC-RB01-02 | F2：先 E2-P（期望 503），再 E2-V 带正确密码/CAS | E2-P **503**；E2-V **200**；同一事务后查 `payment_source_mode='env'`、`online_pay_enabled=false`、`version=expected+1`；审计 action 恰为 `settings.config.reverted_env` 且 `result=ok` |
| AC-RB01-03 | 栅栏 `off` 后重放 AC-LEGACY-01/03 | 旧路由恢复 **410**（证明 410 是永久契约、503 只是临时栅栏；两者不互换） |
| AC-RB01-04 | 栅栏中间件在 DB 连接全部不可用时发 E2-P | 仍 **503** `SETTINGS_WRITE_FENCE_ACTIVE`（栅栏判定不查库） |

### B. 迁移、GRANT 与 CI（AC-RB02-01～05、AC-CI-01）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-RB02-01 | 空库迁移到 0034；查 `schema_migrations`、`EXPECTED_SCHEMA_VERSION` 常量、跑全部 verify | 版本=34 且无 dirty；`0031/0032/0033/0034_*_assert.sql` 全 0 退出；`0025_admin_settings_and_secrets_assert.sql`（终态版）全过 |
| AC-RB02-02 | 向 `app_secret_drafts` 插 5 个合法 `(group,field)`；再插 `(sun_code,app_secret)` 与 `(payment,previous)` | 合法行成功；两非法行均 **SQLSTATE 23514**（`ck_asd_group_field`） |
| AC-RB02-03 | `SET LOCAL ROLE b2b_ro`：逐表 SELECT 九张闭集表；查 `app_secrets_meta` 三列与 `cipher_text` | 九表均 **42501**；视图 `SELECT name,key_version,updated_at` 成功；`SELECT cipher_text FROM app_secrets_meta` → **42703**；`SELECT * FROM app_secrets` → **42501** |
| AC-RB02-04 | `b2b_app` 会话：UPDATE `settings_revisions.payload`/DELETE 一行；UPDATE `wechat_platform_keys.rotated_at`；DELETE `wechat_user_bindings`；UPDATE `wechat_user_bindings.openid` | 分别 **42501**；而 INSERT revision、UPDATE `wechat_platform_keys(status,retired_after,emergency_retired)`、UPDATE `wechat_user_bindings(last_login_at,unionid)` 成功 |
| AC-RB02-05 | 升级 job 迁移到 25 后执行 `0025_upgrade_assert.sql`；终态库执行更新后的 `0025_..._assert.sql` | 升级断言验证历史语义（b2b_ro 有 app_secrets SELECT、无 meta 视图）通过；终态断言验证反转语义（无 SELECT、meta 可查）通过；两文件职责不得互换 |
| AC-CI-01 | ① 检查 ci.yml b3 step env 含 `PUBLIC_BASE_URL/IDEMPOTENCY_HMAC_KEY/APP_ENV`；② 七函数按 R2.6.2 改写后 `cargo test -p b2b-app --test b3_settings_credentials -- --include-ignored` 全绿；③ 授权变异：临时给 b2b_ro 加回 app_secrets SELECT 后终态 assert 必须失败 | 三项均符合；变异未被断言捕获视为 AC 失败（C5-5） |

### C. 草稿/发布/版本/attestations/AAD（AC-RB03-01～07、AC-ATTR-01～04、AC-DRAFT-01～04）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-DRAFT-01 | 单测枚举 AAD 常量函数 5 行输出 | 恰为 `draft:payment:api_v3_key`、`draft:payment:mch_private_key`、`draft:miniprogram:app_secret`、`draft:map:amap_key`、`draft:map:amap_security_code`，与修订书 §3.2 逐字节一致 |
| AC-DRAFT-02 | 架构 grep/测试扫描 AAD 构造点 | 不存在 `format!("draft:{}:{}"…)` 动态拼接；所有 AAD 来自闭集常量函数 |
| AC-DRAFT-03 | 用 `draft:map:amap_key` 加密的密文以 `draft:map:amap_security_code` AAD（或 active AAD）解密 | GCM 认证失败并映射为解密错误（不返回明文、不 500 泄漏）；反向同样失败；同 AAD 解密成功 |
| AC-DRAFT-04 | E2-D 存 map 两秘密 → E2-P `groups=["map"]` 发布 → GET E1 | 200；`app_secrets` 出现 `amap_key/amap_security_code` 两行，key_version/掩码正确；草稿 `draft_dirty=false` |
| AC-RB03-01 | E2-D 首次存 payment 草稿（revision=1 谓词） | 200；`settings_drafts.draft_revision=2,draft_dirty=true`；秘密仅在 `app_secret_drafts`（`payload` jsonb 不含秘密键，SQL 断言 `payload ? 'api_v3_key' = false`）；同一 E2-D 请求把 `notify_url`/`refund_notify_url` 改为非 `PUBLIC_BASE_URL` origin 或路径不符合 R3.1.4 固定路径 → **422** `CALLBACK_URL_NOT_CANONICAL`，该草稿行不写入 |
| AC-RB03-02 | 用旧 `expected_draft_revision` 连续两次保存 | 第二次 **409** `DRAFT_REVISION_CONFLICT`，`details[0].current` 为新 revision；库 revision 不重复递增 |
| AC-RB03-03 | 完整 E2-P payment 发布（密码/attestations 齐全） | 200 且 `config_version=旧+1`；每组一行 revision；`app_secrets` active 行密文/nonce 与草稿不同（重加密）但解密明文一致；草稿 dirty=false；审计 `settings.draft.published` ok |
| AC-RB03-04 | E2-P 带过期 `expected_version` | **409** `CONFIG_VERSION_CONFLICT`，体含 `current_version`；version/revision/秘密/审计均无变化 |
| AC-RB03-05 | 对无变化草稿以相同 `expected_version` 发布 | **200** `unchanged:true` 且 config_version 不变；不插 revision、不写 published 审计（幂等键重放走缓存的另算） |
| AC-RB03-06 | `groups:["miniprogram","payment"]` 跨组发布，在 payment 注入失败 | 成功时两行 revision 共享同一新 config_version；注入失败时两组件全部回滚（无 version+1、无 active 秘密半写、无 revision 行） |
| AC-RB03-07 | 请求同时给不一致 `group` 与 `groups`；两者都不给；无会话调 E2-D/E2-P | 前者 **422** `REQUEST_FIELD_UNKNOWN`（field=groups,reason=conflicts_with_group）；后者 **422** `VALIDATION_FAILED`（details 指向 group/groups）；未认证 → **401** `AUTH_REQUIRED`（旧 E0 路由例外：410 先于认证，见 AC-LEGACY-01）；已登录但缺所需权限码的 Staff、或非 Staff 身份持码访问 → **403** `FORBIDDEN` 并写 `access.denied` 审计（R1.1 双守卫；响应 code 唯一，`access.denied` 是审计 action 而非 code） |
| AC-ATTR-01 | E2-P `attestations:["external_checklist_confirmed","bogus_key"]` | **422** `ATTESTATION_INVALID`；`details[]` 含 `{field:"attestations",index:1,reason:"unknown_key"}`；不发布 |
| AC-ATTR-02 | 生产 payment 发布但缺 `external_checklist_confirmed` | **422** `ATTESTATION_INVALID`，reason=`missing:external_checklist_confirmed` |
| AC-ATTR-03 | 首次身份绑定发布缺 `merchant_identity_initial_bind_confirmed`（其余齐全） | **422** `ATTESTATION_INVALID`，reason=`missing:merchant_identity_initial_bind_confirmed`；锁定列不写 |
| AC-ATTR-04 | `attestations` 传对象 `{...}`；合法数组含重复键 | 对象 → **422** `VALIDATION_FAILED` reason=`invalid_type`；重复合法键 → 200 且库内为排序去重数组 |

### D. 快照、身份锁定与当前 lease（AC-SNAP-01～05、AC-RB04-01～06）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-SNAP-01 | E2-P 发布后并发调用 E14 查单、quote 报价、E11 登录、太阳码生成 | 各消费者在同一请求内取同一 `Arc<ConfigSnapshot>`，其 `config_version` 一致；E2-P 提交前的在途请求继续用旧 Arc 完成，不出现版本撕裂 |
| AC-SNAP-02 | 店铺开关与客户开关四象限（shop/customer online 各 true/false）调报价与下单；另构造 active 支付配置缺必填项或秘密不可解密 | 双 true 放行在线支付；customer 开关 false → **403** `CUSTOMER_PAY_DISABLED`；shop 开关 false → **422** `PAYMENT_CAPABILITY_NOT_READY`（details reason=shop_switch_off）；active 配置缺失/不可解密 → **422** `PAYMENT_CONFIG_INCOMPLETE`（details 逐项 `missing`/`undecryptable`）；`effective_payment_methods` 交集结果与象限一致；各负向分支独立用例、唯一码 |
| AC-SNAP-03 | 架构扫描：quote/payment/callbacks 之外不存在对 `shop_settings`/`app_secrets`/`wechat_platform_keys` 的旁路 SELECT（迁移/verify/E1 管理读除外） | `customers.rs:129-145 shop_payment_methods` 直读删除并改快照；grep 守卫测试通过 |
| AC-SNAP-04 | F2+E2-V 后触发快照重建；检查支付 lease 来源 | `source_mode="env"`；mchid/serial/私钥/apiv3 来自 `PAYMENT_*` env；`online_pay_enabled` 恒 false；DB 草稿/active 不参与 |
| AC-SNAP-05① | 已存在 1 笔 `channel='wechat',status='succeeded'` 支付时尝试首绑发布 | **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`；锁定列保持未写；审计 `payment.identity.lock_blocked` |
| AC-SNAP-05② | 分别构造：微信 `created/pending/unknown` 支付各 1 笔；微信 `pending/processing/unknown` 退款各 1 笔；线下 `offline` pending 退款 1 笔 | 前三类任一存在均 **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`；首绑四项前置任一不满足时唯一期望同为 **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`（`details` 指明未满足的前置项）；仅 offline pending 退款时允许绑定 |
| AC-SNAP-05③ | 常量测试：迁移与代码分别计算 `hashtext('config:payment_identity')` 与 `hashtext(concat('wx_token:',app_id))`、`hashtext(concat('wx_login:',app_id,':',openid))` 用法（表内禁用 `\|\|` 拼接写法，实现可用等效 `\|\|`） | 支付锁常量与 R3.3.1 硬编码值相等；锁命名空间不与其他 advisory key 冲突（`pg_locks` 会话级断言 classid/objid） |
| AC-SNAP-05④ | 下单事务持共享锁期间并发 E2-P 发布；发布等待 → 下单提交后发布完成 | 发布在下单事务提交前不进入临界区（`pg_locks` 可见共享/排他等待）；下单使用锁内复核版本的 lease；无锁外旧 lease prepay |
| **AC-SNAP-05⑤（重写）** | 身份锁定后：(a) 用当前 lease 发起查单/退款/订单回调/退款回调；(b) 构造 mchid 不同、appid 不同的两笔回调；(c) 扫描代码与 DDL | (a) 四类操作均使用**当前同身份快照 lease** 并成功（回调 200 协议应答）；(b) mchid 不符 → **400** `PAYMENT_CALLBACK_IDENTITY_MISMATCH`，appid 不符同码；(c) 不存在「按单历史密钥 lease」代码路径、`payments` 无 mchid/appid/serial/config_revision 身份列（仅允许 0032 的诊断列 `config_version bigint`）；不存在「旧商户回调成功」用例；旧码 `PAYMENT_MERCHANT_SWITCH_BLOCKED` 全仓零引用（CI 禁用词守卫）；(d) 验签通过但 resource 解密失败或报文 JSON 非法 → **400** `PAYMENT_CALLBACK_PAYLOAD_INVALID`（与 (b) 身份错配为不同唯一 code，各自独立用例，不得合并断言） |
| AC-RB04-01 | 满足 R3.3.1 四前置 + 合法首绑发布 | 200；锁定列写入且 `locked_config_version=新版本`；审计 `payment.identity.bound_initial`；`payments.config_version` 后续下单写入同版本；并发首绑的输家在写库瞬间撞绑定形状/唯一约束（测试注入 23505）→ **409** `PAYMENT_IDENTITY_BINDING_CONFLICT`（映射点 R3.3.1；正常 advisory 锁下不出现，出现即告警），事务回滚不留半绑定 |
| AC-RB04-02 | 锁定后：同 mchid/appid 重存（仅轮换 APIv3/公钥）；改 mchid；改 effective_appid | 同身份轮换 **200**；改 mchid 与改 appid 均 **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`（各自独立用例，唯一码） |
| AC-RB04-03 | 首绑前置中 `online_pay_enabled=true`（店铺级）时尝试绑定 | **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`（前置 4 不满足；先关开关再绑）；错误 details 指明失败前置项但不写库 |
| **AC-RB04-04（重写）** | 退款状态机：(a) 对 `refunds` 插入 `status='closed',channel='wechat'`；(b) 插入 `status='processing',channel='wechat'` 作为阻塞项；(c) 同状态 `channel='offline'` 不阻塞；(d) E15 退款回调把退款置为 `succeeded` | (a) **SQLSTATE 23514**（真实 CHECK 无 closed）；(b) 存在期间首绑 **409**；(c) 首绑 **200**；(d) 更新成功且任何路径不写 closed；回调身份错配按 AC-SNAP-05⑤(b) |
| AC-RB04-05 | 持锁会话不提交，第二会话下单 `lock_timeout=1s` | **503** `DB_LOCK_TIMEOUT`（SQLSTATE 55P03 映射）+ `Retry-After`；不创建 `payments` 行 |
| AC-RB04-06 | 回调时间戳边界：`ts=not_before`、`ts=retired_after-1s`、`ts=retired_after`、`now-ts=300s`、`now-ts=301s`、未来 ts | 前四个（含 300s 边界、窗口下含上不含）验签通过进入后续；`retired_after` 与 301s/超未来均 **401** `PAYMENT_CALLBACK_SIGNATURE_INVALID` |

### E. 平台公钥差集与窗口（AC-KEYS-01～08；修复悬空 05）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-KEYS-01 | 草稿新增 1 把 key 发布；同批另提交不可解析 PEM/非 SPKI/RSA<2048 的公钥；另用同 `key_id` 提交与库内不同的公钥内容 | 合法 key：新行 `status='active',retired_after='infinity',rotated_at=发布时刻,not_before=提交值或发布时刻`，`fingerprint` 为 64 小写 hex；非法 PEM 各分支 → **422** `PLATFORM_KEY_INVALID`；同 key_id 内容冲突 → **422** `PLATFORM_KEY_CONFLICT`；两负向分支均不产生/不变更 key 行（独立用例） |
| AC-KEYS-02 | 同一 key_id 用完全相同 PEM 再发布（无关字段变化） | 该行 `not_before/rotated_at/retired_after/status` 前后逐字段相等（不顺延） |
| AC-KEYS-03 | 草稿数组省略 1 把现存 active key，默认窗口发布 | 旧 key 不被立即摘除：`retired_after=enabled_at+24h`、`status` 仍 active；窗口内回调仍可验；到期后双条件选 key 失败 → 401 |
| AC-KEYS-04 | `retire_window_hours=25` 未带 `extended_retire`；`=73`；`=0`；`=25` 带 `extended_retire=true` | 分别 **422** `RETIRE_WINDOW_CONFIRM_REQUIRED`、**422** `RETIRE_WINDOW_OUT_OF_RANGE`、**422** `RETIRE_WINDOW_OUT_OF_RANGE`；最后一种 **200** 且窗口=25h |
| AC-KEYS-05 | 省略 key 后用时间旅行/可控时钟在 `enabled_at+24h` 边界发回调；并直接查 `retired_after` | `t < enabled_at+24h` 验签通过；`t >= enabled_at+24h` **401**；库值精确等于 `enabled_at + interval '24 hours'`（容差 <1s）；`retired_after` 全表无 NULL |
| AC-KEYS-06 | `emergency_retire_key_ids=[k]` 发布（含强密码+attestation） | k 行立即 `status='retired',retired_after=enabled_at,emergency_retired=true`；旧签名回调当场 **401**；审计含 emergency 列表；无密码/缺 attestation 时分别 422 `VALIDATION_FAILED`/`ATTESTATION_INVALID` |
| AC-KEYS-07 | 已排 24h 窗口的 key，再发布一次不包含该 key 变化的支付草稿（同全量数组） | 其 `retired_after/rotated_at` 不变（差集按 key_id 内容比较，不重写未变行） |
| AC-KEYS-08 | 运行时双条件表驱动：窗口内但 `abs(now-ts)=301s`；300s 整；`retired_after='infinity'` 的旧 key；`status='retired'` 但窗口未到 | 301s → **401** `PAYMENT_CALLBACK_SIGNATURE_INVALID`；300s → 通过；infinity active 且 300s 内 → 通过；retired 行 → **401** `PAYMENT_CALLBACK_SIGNATURE_INVALID`（status 与时间窗同时满足才选） |

### F. 幂等与密码限流（AC-RB05-01～03）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-RB05-01 | 生产缺 `IDEMPOTENCY_HMAC_KEY`/长度<32 启动；CI 注入固定测试值并计算向量 | 启动 fail-closed（退出码非 0，日志仅提示变量名）；测试向量：固定 body+key 得固定 64hex HMAC，与独立 `SETTINGS_MASTER_KEY`/`APP_SECRETS_MASTER_KEY` 派生结果不同（密钥隔离） |
| AC-RB05-02 | 插入 `expires_at=now()-1s` 与 `now()+1h` 的同 scope/key 记录后重放 | 过期记录被 claim 清理并重新执行用例；未过期重放首次 `response_code/body`；测试通过调整 `expires_at` 构造过期，**不修改 `created_at`** |
| AC-RB05-03 | 同 `Idempotency-Key` 不同 body hash；密码错误连续 11 次 | 前者 **409** `IDEMPOTENCY_KEY_REUSED` 且不执行业务；密码前 10 次 **422** `VALIDATION_FAILED`（details reason=incorrect，第 1 次缺密码 reason=required），第 11 次 **429** `RATE_LIMITED`+`Retry-After`；密码失败不写幂等 claim；对照基线 Staff 登录端点 `POST /api/v1/auth/staff/login`（`crates/app/src/router.rs:38`）错误口令仍为 **401** `INVALID_CREDENTIALS`（既有断言 `crates/app/tests/m0_features.rs:299-302`；与本 AC 的配置强认证密码 422 `VALIDATION_FAILED` 属不同端点不同码，不得混用） |

### G. V4-A 登录与客户支付门禁（AC-RB06-01～06、AC-V4A-01～07）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-RB06-01 | 生产桩关闭，E11 带有效 code（mock code2Session 返回固定 openid） | 200 会话；库写最小集：`users.openid='wx:<app_id>:<64hex>'`、customer identity active、`wechat_user_bindings` 行；**无 `customers` 行**；会话身份经 `view.session.identity_id` 访问 |
| AC-RB06-02 | code2Session 返回 errcode=40029 | **401** `AUTH_MINI_CODE_INVALID`；message 为固定中文；响应体与审计不含微信原始 errmsg/errcode |
| AC-RB06-03 | 生产 E11 仅 `{phone:"…"}` 与空 body | 均 **403** `AUTH_MINI_PHONE_LOGIN_DISABLED`（不先报缺 code 的 422） |
| AC-RB06-04 | 预置 `(user,kind=customer,status=disabled)` 后 E11 登录 | **403** `IDENTITY_DISABLED`；查询顺序为先不带 status 查身份；不插入新 identity、不发会话 |
| AC-RB06-05 | 两并发事务同 `(app_id,openid)` 首次登录，其中一个撞 23505 | 赢家 200；输家事务 rollback 后在**新事务**按唯一键重查并补发会话，总尝试 ≤3；持续注入故障致重查超限 → **500** `INTERNAL`（`core/error.rs:392,455`；失败事务已 rollback，不残留 25P02）；不存在「锁内重查」代码 |
| AC-RB06-06 | 支付门禁矩阵：无 customer 行；pending；customer 档案 status='disabled'；approved 但客户开关 false；店铺开关 false；无 binding | 依次 **422** `CUSTOMER_PROFILE_INCOMPLETE`、**403** `CUSTOMER_NOT_APPROVED`、**403** `CUSTOMER_DISABLED`（客户档案停用；区别于身份层 `IDENTITY_DISABLED`，见 AC-RB06-04）、**403** `CUSTOMER_PAY_DISABLED`、**422** `PAYMENT_CAPABILITY_NOT_READY`(reason=shop_switch_off)、**422** `PAYMENT_OPENID_NOT_BOUND`；均不创建支付单、不外呼；每分支独立用例唯一码 |
| AC-V4A-01 | E7 与 E1 响应能力键命名 | 唯一键 `wechat_login_v4a_ready`；全仓/openapi/TS 类型 grep `v4a_login_ready` 零命中（废弃说明除外） |
| AC-V4A-02 | app_id 空 / secret 缺失 / 二者齐备 | 能力位依次 false/false/true；纯配置推导，无网络探测 |
| AC-V4A-03 | 非生产 `test:` code 登录 | test-support provider 仅在 `!is_production()` 构造；生产配置启动架构断言失败若桩可达 |
| AC-V4A-04 | 同 IP 31 次/60s；同 code 10 并发 | 第 31 次 **429** `RATE_LIMITED`；同 code 只产生一次 code2Session 外呼（去重） |
| AC-V4A-05 | XFF 伪造：单跳不可信代理与 `TRUSTED_PROXY_HOPS=1` | 限流键取指定跳地址，不信任任意最左 XFF；配置非法 hops 启动失败 |
| AC-V4A-06 | 登录成功审计 | `auth.mini_login` ok；无 code/手机号明文、无 session_key；手机号仅摘要或缺失 |
| AC-V4A-07 | 端到端夹具：approved+双开关+binding 齐全客户走 quote→下单→prepay mock | 全链路 200；`effective_payment_methods` 含 online；支付单 `config_version` 非空；移除任一夹具后对应 AC-RB06-06 拒绝（证明夹具真实生效而非默认放行） |

### H. readiness、签字前置与运维面（AC-RB07-01～03）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-RB07-01 | 未完成 LEO/安全/运维三方签字（或 hash 不符）时尝试合并/执行 C1；签字页齐全且归档 hash 校验通过 | 未签字：C1 合并检查与带外授权执行被流程阻断（Z-01）；签字+SHA-256 一致后放行；后端/设计知会缺失不阻断；「有条件同意」未升版并入时视为未完成 |
| AC-RB07-02 | ① 制造 active `app_secrets` 行 key_version 无密钥环覆盖；② 制造某 active 秘密密文损坏（GCM 解密失败）；③ 仅草稿/令牌/公钥表异常 | ① `/health/ready` **503** 且体含 `active_key_version`/`missing_key_versions`；② **200**（解密失败仅读模型 degraded，不影响 ready）；③ 均 **200**（这些表不进 secrets 检查） |
| AC-RB07-03 | 匿名 GET ready/live；公网经主端口 GET /metrics；内网直连 metrics 独立端口 GET /metrics | live **200**；ready 覆盖齐全 **200**（缺 key_version 覆盖的 **503** 唯一断言见 AC-RB07-02①，本 AC 不重复）；公网主端口 `/metrics` → **404** `NOT_FOUND`（基线 fallback，无 403 分支）；内网独立端口 → **200** 且指标仅 route template 标签；端口网段隔离属部署证据 EVID-13 |

### I. 太阳码与 scene（AC-SUN2-01～07）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-SUN2-01 | 0033 迁移后校验 `scene_key`：NULL 数、长度、正则、重复、NOT NULL/唯一索引 | 全部满足 R2.3.1；故意 21 字符/重复插入分别 **23514/23505**；回填串无 `+/_` 之外的变体且**不含小写转换** |
| AC-SUN2-02 | E9 请求 `scene_key="s=probe00000000000000000"`（5+17） | **404** `INVITE_SCENE_INVALID` + `Cache-Control: no-store`；`salesperson_invite_hits` 无新增、`wx_sun_code_cache` 无读写 |
| AC-SUN2-03 | 非本人 Salesperson 调 E10；不存在 id；本人但冷却中 | 前两者均 **404** `INVITE_NOT_FOUND` 且**不扣冷却计数**；本人冷却中 **429** `RATE_LIMITED`+`Retry-After`（归属判定先于冷却） |
| AC-SUN2-04 | 同参数两次生成；校验 cache_key 计算与 line_color 字节、Content-Type | 两次 cache_key 相同（canonical JSON 键排序）；`line_color` 以归一化 7 字节小写参与摘要；PNG/JPEG 分别透传；magic 不符按 **409** `SUN_CODE_UNAVAILABLE` |
| AC-SUN2-05 | 检查 TTL：DTO 出现 `ttl_seconds`；缓存行 `expires_at-created_at`；E10 每用户限额 | DTO 多余字段 → **422** `REQUEST_FIELD_UNKNOWN`；差值恒为 **2592000 秒**（30 天，无 300–2592000 区间配置）；E10 每用户 30/min、单单 10s 冷却，第 31 次 **429** |
| AC-SUN2-06 | 令牌缓存：指纹不匹配、剩余<300s、锁内 double-check 同 token、40001 强刷、锁超时回退 | 均按 miss/重取；40001 强刷要求新 token 与失败 token 值不同才覆盖；锁超时读到的旧行须指纹匹配且未过期，否则 miss；解不开按 miss（不 500） |
| AC-SUN2-07 | E9 非法/过期 scene 与 E13 旧 token 路径（含 `/sales/invites/{token}/resolve` 兼容入口）；访问日志 | E9 **404** `INVITE_SCENE_INVALID`；E13 两个入口对查无/非 active/过期 token 均唯一 **404** `NOT_FOUND`（`AppError::NotFound`，core/error.rs:342,407；不得断言为 `INVITE_SCENE_INVALID`，该码仅属新增 E9）；nginx/TraceLayer 日志只出现路由模板，64-hex 原值不可 grep 到 |

### J. 审计、调试面、连通性与字段闭集（AC-AUDIT-01～03、AC-DEBUG-01、AC-E2V-01、AC-E4-01）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-AUDIT-01 | 写侧尝试 R3.6.2 闭集外 action；读侧喂历史脏 `after_data` | 写侧：`AuditAction` 为封闭枚举，闭集外 action 在**编译期不可构造**（`cargo build -p b2b-app` 非零退出），CI grep 守卫扫描绕过枚举的裸字符串 action 写入，命中即 CI 失败；基线 `audit_logs.action` 无 CHECK 约束（`migrations/0001_init.sql:1024-1036`），**不得**断言 SQLSTATE 23514；读侧脏数据 → **200** 投影为 `legacy_unparsed`，不返回 5xx；废弃 action 名 grep 守卫仅允许出现在废弃说明语境 |
| AC-AUDIT-02 | 发布含完整 `notify_url`、`wechat_mch_id` 后查审计；再查秘密字段 | 审计保留完整 canonical URL 与 mchid（不再只留 host/掩码）；全审计行 grep 不到 api_v3/私钥/AppSecret 明文与密文片段 |
| AC-AUDIT-03 | P1 授予+收尾：查 `permission_groups.permissions`、`principal_auth_version`、审计 | array_remove 后权限精确回收；实施组每个 Staff identity 的 version 按 identity_id UPSERT +1（无行则插入 2）；一条 `permission.change`（change=revoke_temporary,result=ok）；旧会话下一请求失效 |
| AC-DEBUG-01 | 架构测试扫描含密结构 Debug 实现；触发一次含密错误链并捕获日志 | `PaymentRuntimeSnapshot/ConfigSnapshot/PaymentLease` 等全部输出 `<redacted>`；URL 无 query；无无盐哈希令牌；词根覆盖 `private_key/api_v3_key/apiv3` |
| AC-E2V-01 | E2-V 缺密码/错密码/过期 CAS/重复幂等键 | 缺/错 → **422** `VALIDATION_FAILED`（required/incorrect）；CAS → **409** `CONFIG_VERSION_CONFLICT`；同键重放返回首次 200 结果不重复 bump version |
| AC-E4-01 | E4 `POST /api/v1/admin/settings/connectivity-test` 目标解析到内网/链路本地/云元数据地址，或端口/主机不在批准范围；`target="draft"` 与 `checks` 含 `c5` 同现 | 命中 SSRF 防护 → **422** `SSRF_BLOCKED`（拒绝时不发起真实 TCP/TLS 连接，测试以 DNS/连接桩证明零外呼）；c5+draft 同现 → **422** `REQUEST_FIELD_UNKNOWN`（`details[0].field=checks,reason=c5_active_only`，见 R1.1）；合法探测项 → 200 逐项 `{check,ok,detail_code?}` 且响应不含秘密值 |

## R6.3 证据清单 EVID-01～13（提交/放行报告必须附）

| EVID | 内容 | 对应放行条件 |
| --- | --- | --- |
| EVID-01 | 三方签字页扫描/电子签与归档 SHA-256 校验输出（含编号/版本/日期） | Z-01 |
| EVID-02 | 0031–0034 迁移与全部 verify assert（含更新后的 0025 终态 assert、0025_upgrade_assert）CI 日志 | Z-03 |
| EVID-03 | GRANT 矩阵真实 SET ROLE 攻击输出（42501/42703 逐条）+ 授权变异测试失败证据 | Z-03 |
| EVID-04 | 草稿/发布/CAS/跨组原子/unchanged 幂等测试报告（AC-RB03 全） | Z-04 |
| EVID-05 | attestations 5 键矩阵与错误信封 details 数组快照（AC-ATTR） | Z-04 |
| EVID-06 | 身份锁定四前置、当前 lease 回调、错配拒绝、退款 CHECK 测试（AC-SNAP-05、AC-RB04） | Z-05 |
| EVID-07 | AAD 5 行常量与跨 AAD GCM 失败向量（AC-DRAFT） | Z-06 |
| EVID-08 | 公钥差集/24h/72h/紧急退役/双时间边界测试（AC-KEYS-01～08） | Z-07 |
| EVID-09 | E11 登录顺序、23505 新事务恢复、客户门禁矩阵（AC-RB06/V4A） | Z-08 |
| EVID-10 | 旧入口 410 全矩阵与 shop/trade 保留写入回归（AC-LEGACY） | Z-02 |
| EVID-11 | E2-V 同事务强制关开关 + F1/F2 栅栏 + 回滚演练记录（含 PITR TRUNCATE） | Z-02 |
| EVID-12 | b3 七函数改写前后 diff 与全绿日志、CI 新增 env 截图 | Z-02/非阻断 |
| EVID-13 | P1 临时授权工单（含首次带外授权前给出的组/人员名单）、收尾 SQL 与审计、太阳码 TTL/缓存证据、readiness 证据 | D-拍2/D-拍5/RN |

---

# R7. 交付顺序（M1–M4）与依赖

> 与修订书 §1.3 可并行范围、§7 C1–C8 门禁一一对应；本规格不创建仓库外的新工单系统，仅给顺序与验收物。

## R7.1 M1 — 阻断清零、签字与基线准备

| 步骤 | 内容 | 门禁/产物 |
| --- | --- | --- |
| M1-0 | **P14（唯一外部硬前置）**：AGENTS-R9-REV-20261228-01 v1.0 完成 LEO/安全/运维三方签字、SHA-256 归档、配对 hash（修订书 §9）；后端/设计知会签收。「有条件同意」必须先并入 v1.x 升版并经三方再确认 | EVID-01；未完成则秘密相关编码保持 blocked，或由 LEO/安全触发修订书 §8.5 的 0400 范围书面决策后出 v3.2 专版 |
| M1-1 | 本规格 v3.1 评审定稿（本文件），消除 Z-01～Z-08；与修订书 §3/§5/§6/§7 对齐 | 本文件 + 修订书 v1.0 配对 |
| M1-2 | `git fetch origin main` 核对迁移末号（基线 0030，`EXPECTED_SCHEMA_VERSION=30`）；若主干已占 0031+，按 D14 整体顺延并同步所有行号/文件名引用 | 迁移号无冲突 |
| M1-3（签字前可并行，修订书 §1.3） | 纯静态 UI/原型、`shop/trade` 非密链路测试改造、太阳码非密参数与 scene 纯函数、CI env 预置（不合并秘密迁移） | 不触秘密表/端点 |
| M1-4（签字后） | P1 首次带外授权：LEO 已在首次执行前给出 `IMPL_GROUP` 具体组 ID 与成员、`CUSTOMER_OWNER_GROUP`（D-拍2）；运维按 R1.3 授予并记录工单 | EVID-13（名单/工单） |

## R7.2 M2 — 数据层（C5/C6）

1. 0031（秘密闭集 6 名 + `app_secrets_meta` + 收权 + 0025 终态断言更新）、0032（草稿/版本/身份/公钥/诊断列）、0033（scene 回填 + 两缓存表）、0034（绑定表）；每迁移配终态 + upgrade 双断言，`EXPECTED_SCHEMA_VERSION=34`。
2. R2.5 GRANT 矩阵逐条落地；CI b3 step 注入 `PUBLIC_BASE_URL/IDEMPOTENCY_HMAC_KEY/APP_ENV`；授权变异测试（AC-CI-01）。
3. 验收：AC-RB02-01～05、AC-CI-01、AC-SUN2-01、EVID-02/03/12。

## R7.3 M3 — 领域、端点与前端联调（C2/C7/C8）

1. 快照持有者 + 单只读事务装配（R3.2）；改造 `customers.rs:129-145` 旁路与 `quote.rs:244-245`；下单锁顺序与门禁（R3.3/R3.8）。
2. E0 收口中间件（410 优先于认证；E0-3 字段裁决）；F1/F2 栅栏；E2-D/E2-P/E2-X/E2-R/E2-V/E-IMP/E1/E4/E5/E6/E7/E8 与 E9/E10/E11/E14/E15。
3. 草稿 5 行 AAD、attestations 5 键、公钥差集与双时间选 key、APIv3 previous、审计闭集与版本化 DTO、newtype、Debug 架构测试。
4. 太阳码 scene/缓存/单飞/限流；V4-A 登录与 23505 新事务恢复；readiness 边界。
5. 前端（`admin/`）：草稿/发布页、状态卡、强密码弹窗、attestations 勾选（键名与 R3.5 一致）、旧 `/miniprogram`、`/map` 页面改为新草稿入口或按方案 A 只读提示；`/shop` 支付组表单下线（保留 shop/trade）。
6. 验收：R6 除上线演练外全部 AC + EVID-04～09。

## R7.4 M4 — 联调、迁移上线与收尾（C3/C4）

1. 隔离库 rewrap 演练（含 `--include-drafts` 默认、双表计数归零）；PITR runbook 演练（含 `TRUNCATE wx_token_cache/wx_sun_code_cache`）；EVID-08/11。
2. 生产密钥环/独立 HMAC/`PUBLIC_BASE_URL` 注入；F1 滚动 → 迁移 0031–0034 → 冒烟（E11/E15/ready）→ 栅栏 off。
3. E2-D/E2-P 录入与首绑（R5.1-6 前置）；E4/E5；P10 域名/TLS/出口 IP 核对；P11 真实小额 + 退款全链路（EVID-13）。
4. P1 收尾事务（R1.3-4）：撤 `IMPL_GROUP` 权限、按 Staff identity_id UPSERT bump、一条 `permission.change` 审计、SQL 复核；客户负责人组持码验证。
5. 合入 `AGENTS.md` 批准文本（修订书 §6.4 精确替换），提交信息引用编号+SHA-256。

---

# R8. 决策表 D1–D15（v3.1 全部已定或带默认；无「自行猜」项）

| 决策 | v3.1 状态 | 唯一口径落点 |
| --- | --- | --- |
| D1 权限与首授 | **已定（D-拍2 细化）** | 新码 `settings.credentials.manage` 入权限常量与敏感集合、不入 bootstrap 可授清单、迁移不回填；P1 仅冻结角色/责任人/收尾流程，具体组 ID 与名单首次带外授权前给出（R1.3、R7.1-M1-4）；长期托管须客户书面授权 |
| D2 env/DB 优先级、熔断、导入 | **已定（Z-02 收紧回滚）** | `payment_source_mode` 迁移默认 `'env'`（保护现网）；E2-P 成功置 `'db'`；db 失败不自动回退；手动回切唯一入口 E2-V，**同事务强制 `online_pay_enabled=false`**（删除「env 完整可保持 true」分支，R5.2）；`PAYMENT_GATEWAY=disabled` 最高优先；E-IMP 只进草稿 |
| D3 生效方式 | **已定** | 不可变 `ConfigSnapshot` + 持有者原子替换 + 每请求 lease；发布/E2-V/reload 后替换；全局版本仅 `shop_settings.version`（R3.1.5/R3.2）；无「保存重启」常规路径 |
| D4 支付 AppID 是否独立 | **已定并被 D15 收敛** | `effective_appid = wechat_pay_app_id 非空 ? 它 : miniprogram_app_id`；仅初始化状态可首绑覆盖，锁定后不可改（R3.3） |
| D5 验签模式与公钥轮换 | **已定（Z-07 重写）** | `wechat_platform_keys` 差集规则（R3.4.3）；双条件选 key（窗口按回调时间戳 + 300s 容差）；默认退役窗口 24h、可缩短、上调硬顶 72h（>24 需 `extended_retire`）；APIv3 previous 服务端托管、窗口 1–24h 默认 24（R3.4.4） |
| D6 token/码图存储 | **已定（RN-10/11）** | `wx_token_cache` PK=app_id + 指纹列 + 密文；会话级 advisory 单飞 + 锁内 double-check；`wx_sun_code_cache` bytea 正缓存、双 MIME、键=canonical sha256；两表 b2b_ro 无权（R2.3/R2.5） |
| D7 连通性测试形态 | **已定（RN-12）** | 存草稿→测草稿（E4）；仅显式 `checks=["c5"]` 允许 `settings.manage` 且仅 active；`target=draft`+c5 → 422 `REQUEST_FIELD_UNKNOWN`；外呼全绿不是发布门禁（R1.1/R4.1） |
| D8 秘密入库合规条件 | **已定（Z-01 闭环）** | 唯一条件清单为 AGENTS-R9-REV-20261228-01 v1.0 §7 C1–C8；旧「四/六条件」提法全部废止；未签字走该文件 §8（0400 需先完成 §8.5 书面范围决策） |
| D9 信息架构 | **已定（默认）** | 增强现有支付/小程序两页 + 页首状态卡，不新建一级总览；统一入口需求另走设计变更，不阻塞本包 |
| D10 多环境策略 | **默认已定，运维确认项不阻塞编码** | 生产独立 DB/商户号/AppID/`PUBLIC_BASE_URL`；环境套数、正式域名清单、TLS 责任、出口 IP 为 P10 上线前确认（R9.2）；共用商户号回调分流不做 |
| D11 太阳码默认与 scene | **已定（D-拍5 覆盖残余待定）** | 22 字符 base64url + `s=` 前缀 + 预览常量；**TTL 固定 30 天=2592000 秒，无运营配置/DTO/UI**；width 430、黑码不透明、`release`（非生产 trial）；保存相册默认不做 |
| D12 V4-A 排期与账号模型 | **已定（Z-08 修正）** | 同窗口交付 code2Session+`wechat_user_bindings`+payer；最小写集 users+customer identity+binding，不建 customers、不自动 approved；支付硬门禁只认 active；0.01 元真实联调为 P11 外部窗口 |
| D13 双人复核/审计外发 | **默认已定** | 单人强密码 + 全量版本化审计 + 指标告警；不做双人审批与 SIEM 外发端点；若 LEO/合规另提，立专项（独立权限与 DTO 评审） |
| D14 迁移编号协调 | **已定** | 0031–0034 顺序；开工 rebase，被占则整体顺延并同步 `EXPECTED_SCHEMA_VERSION`（现 30）、verify 双文件与本规格引用；不与他人迁移合并 |
| D15 商户身份是否允许热切换（RB-04） | **已定（D-拍3 首版收敛）** | 有 succeeded 微信支付即永久锁定（409 `PAYMENT_MERCHANT_IDENTITY_LOCKED`）；初始化四前置 + advisory 锁内一次绑定；**绑定后 query/refund/回调统一当前同身份快照 lease，删除按单历史密钥 lease 与 payments 身份列**；退款集合按真实 CHECK（无 closed）且限 `channel='wechat'`（R3.3、AC-SNAP-05⑤、AC-RB04-04） |
| 拍板1 批准口径 | **已定** | 三方（LEO/安全/运维）签字生效；后端/设计知会不阻断；有条件同意须并入正文升版再确认（修订书 §1.2） |
| 拍板4 旧入口 | **已定（方案 A 标签统一）** | A=410（本包实现）：`/miniprogram`、`/map` 全方法 410；`/shop` 保留 shop/trade 非密直写、支付组字段一律 410；高德两密钥作为独立 `map` 秘密组进草稿闭集（5 行）；B=转调草稿仅历史标签，本包不实现（R1.4、R2.2.2、修订书 §6） |
| 拍板6 0025 断言 | **已定（Z-03 选 a）** | 更新终态 `0025_admin_settings_and_secrets_assert.sql` 为新不变量；`0025_upgrade_assert.sql` 保留阶段历史语义；修订书 C5 同步 |

---

# R9. 仍必须 LEO 拍板/行动项（截至 v3.1）

## R9.1 阻断或上线前必须由 LEO（含三方）完成的动作

1. **P14 签字动作（唯一开工硬前置，Z-01）**：组织 LEO/安全/运维在 AGENTS-R9-REV-20261228-01 v1.0 §9.1 签署；有条件同意先升版并入；完成 SHA-256 归档、配对哈希与 `AGENTS.md` 合入（修订书 §9.3、R7.4-5）。后端/设计知会签收并行即可。
2. **P1 名单（D-拍2 的剩余动作，不阻塞编码但阻塞首次带外授权执行）**：在首次带外授权执行前提供 `IMPL_GROUP` 具体组 ID/成员名单与 `CUSTOMER_OWNER_GROUP` 组 ID/Staff 名单、收尾责任人；逾期未给则不得执行授权，编码与 CI 用参数化 `group_id` 继续。
3. **首绑环境事实书面确认（D15 适用前提，运维+LEO）**：首绑前以只读 SQL 确认目标环境不存在 `channel='wechat' AND status='succeeded'` 的历史支付（R3.3.1-1）。若**已存在**成功微信交易，则 v3.1 的「初始化首绑 + 无历史密钥 lease」路径不适用，不得自行放宽锁定或新增按单密钥表；须由 LEO 按迁移/事故专项拍板（可能触发数据模型与托管范围升版重签）。
4. **P10 生产环境信息（上线门禁，不阻塞 M1–M3 编码）**：正式 `PUBLIC_BASE_URL` 域名（https、端口 443）、环境套数与商户号/AppID 隔离、TLS 证书责任、服务器出口 IP（微信平台/高德白名单）。
5. **P11 真实联调窗口（上线门禁）**：真实/沙箱微信商户号、平台证书、0.01 元支付与退款联调窗口、微信回调可达性（公网 HTTPS）。

## R9.2 仅当 P14 未签字而选择 0400 兜底时才需要的 LEO/安全决策（修订书 §8.5）

签字成功路径下**不需要**以下决策；若触发 0400，须先书面拍板并出 v3.2（0400 专版）再开工：

1. 非密太阳码参数与 scene 解析是否同窗口交付；
2. `shop/trade` 旧写入与高德非密/文件 provider（0400 受控文件挂载，需新增启动只读 provider）的保留范围；
3. V4-A 登录与在线支付是否同窗口交付（否则生产 `online_pay_enabled` 保持 false，走 COD/线下）；
4. 0031–0034 对象保留/延期/合并方式（安全确认）。

## R9.3 已有安全默认、不构成开工前拍板的事项（复审报告 §五-B 核对同意）

P2/P3/P4（密钥轮换周期与告警阈值）、P5（公钥窗口默认 24h/硬顶 72h）、P7（备份保留周期）、P8（审计留存与告警通道）、P9（限流阈值细化，本规格已冻结密码 10+1、E11 30/60s、E9 60/min、E10/E14 30/min 等首版值）、P12（前端视觉走设计评审，不改变契约）、P13（灰度比例与观察时长）；以及 D9/D10/D13 的默认值。实施中若要改变这些默认中的**安全语义**（如延长 72h 硬顶、新增审计外发），必须升版规格/修订书，不得在代码中静默调整。

## R9.4 本规格的未验证项（如实声明）

v3.1 基于基线 `921600e`（代码事实等同评审基线 `3ce24e3`）的静态核验：未运行 `b2b-migrate`、未做真实 `SET ROLE b2b_ro` ACL 攻击、未跑 `b3_settings_credentials`/全量 `cargo test`、未请求微信/高德接口。`app_secrets_meta` 的 definer 权限、0025 终态断言必红与改写后转绿、b3 七函数改写点、`principal_auth_version` UPSERT 行为、advisory lock 与 SQLSTATE 映射均需在隔离真库以 EVID-02/03/12 实测闭环（复审报告 §七同列未验证项）。

---

# R10. 索引：Z 落点、RN 冻结值与版本对照

## R10.1 Z-01～Z-08 落点章节（回报用）

| 阻断 | 主题 | v3.1 落点 | 关键 AC/证据 |
| --- | --- | --- | --- |
| Z-01 | 签字前置与几方生效互斥 | R0.2 拍板1；R7.1 M1-0；R8 拍板1；R9.1-1；修订书 §1.2/§9 全文 | AC-RB07-01；EVID-01 |
| Z-02 | 旧路由/回滚开关/测试门禁未闭合 | R1.4（方案 A=410 统一标签）；R1.5（F1/F2）；R2.6（CI env+b3 七函数）；R5.2（E2-V 同事务强制关开关）；R4.1 E0/E2-V | AC-LEGACY-01～06、AC-RB01-01～04、AC-CI-01、AC-E2V-01；EVID-10/11/12 |
| Z-03 | 0025 断言互斥与 GRANT 不齐 | R2.1.3/R2.1.5（终态改 + upgrade 保留）；R2.5 唯一矩阵；R8 拍板6；修订书 C5 | AC-RB02-03～05；EVID-02/03 |
| Z-04 | 契约/schema/指针/审计互斥 | R2.2.1/R2.2.3（唯一 `shop_settings.version`+group_state+只增 revisions，删三套指针与 `payment_config_meta`）；R3.1.5（`group/groups` 唯一跨组契约）；R3.5（attestations 5 字符串键）；R3.6（审计闭集+版本化 DTO）；R4.0（一码一 HTTP+details 数组）；R4.2（信封修正） | AC-RB03-01～07、AC-ATTR-01～04、AC-AUDIT；EVID-04/05 |
| Z-05 | 历史密钥 lease 与 DDL 互斥 | R2.2.5（删假列，仅留诊断 `config_version`）；R3.3（四前置首绑+当前同身份 lease+下单锁顺序）；R3.3.4（回调同 lease）；**重写 AC-SNAP-05⑤、AC-RB04-04** | AC-SNAP-05①～⑤、AC-RB04-01～06；EVID-06 |
| Z-06 | 草稿 field/AAD/修订书三方不一致 | R2.2.2（DDL CHECK 闭集 5 行）；R3.1.3（AAD 常量表+禁动态拼接）；R10.2；修订书 §3.2 同表 | AC-DRAFT-01～04；EVID-07 |
| Z-07 | 公钥差集/窗口锚点/双时间/AC 悬空 | R2.2.4（NOT NULL infinity、列级 GRANT 禁改锚点）；R3.4.3（差集伪代码+双条件选 key）；R3.4.4（previous 锚点） | AC-KEYS-01～08（补齐原悬空 05 与 06/07/08）；EVID-08 |
| Z-08 | 登录身份顺序与 23505 恢复 | R2.4（0034 绑定表 GRANT）；R3.8.1（先不带 status 查→disabled 403；23505 新事务重查 ≤3）；R3.8.3（客户门禁五分支+双开关）；会话字段统一 `view.session.identity_id` | AC-RB06-01～06、AC-V4A-01～07；EVID-09 |

## R10.2 RN-01～RN-15 冻结位置与首版值

| RN | 冻结结论位置 | 首版唯一值/动作 |
| --- | --- | --- |
| RN-01 双守卫/审计动作 | R1.1、R3.6.2 | Staff + `settings.credentials.manage`；委派非 Staff 写 `permission.change`(failed, grant_delegation_denied)；端点守卫写 `access.denied` |
| RN-02 clear 闭集/confirm | R3.1.2、R4.2.1 | 5 个 `*_clear`（含 `api_v3_key_clear`，删 previous_clear）；敏感写 confirm+密码+幂等 |
| RN-03 草稿名/AAD/重加密 | R2.2.2、R3.1.3 | 5 个 `(group,field)`；固定 AAD；发布解密换新 nonce 以 active AAD 重加密 |
| RN-04 rewrap | 修订书 §4.3-4.5 | `--include-drafts` 默认 true；仅 active 模式要求草稿表空；删旧 key 前双表计数为 0 |
| RN-05 APIv3 previous | R3.4.4 | 服务端托管；无 HTTP previous 字段；窗口 24h（1–24）；轮换重锚 |
| RN-06 审计 newtype/DTO | R3.6 | MaskedTail `^\*{4}[A-Za-z0-9]{4}$`；channel_code 容 `-1`；`settings.config.gate_blocked{reason_code}`；动作闭集 16 行；读侧 legacy_unparsed |
| RN-07 Debug/URL | R3.4.6、AC-DEBUG-01 | 词根扩 `private_key/api_v3_key/apiv3`；快照手写 `<redacted>`；URL 去 query；不做无盐哈希 |
| RN-08 公钥双时间 | R3.4.3、AC-RB04-06/AC-KEYS-08 | `not_before <= ts < retired_after` 且 `abs(now-ts)<=300s`；status='active' |
| RN-09 scene/预览/键 | R2.3.1、R3.7.1-3 | 回填固定 base64url 公式（禁 lower）；预览常量特判 404 优先；cache_key 64hex；line_color 归一化 7 字节小写 |
| RN-10 token 单飞 | R3.7.5、AC-SUN2-06 | PK app_id；会话级 advisory；锁内 double-check 含 token 值不同；指纹不匹配不用；解不开 miss |
| RN-11 E10 归属/MIME | R3.7.4、AC-SUN2-03/04 | 严格 Salesperson 本人；不存在/非本人统一 404 且先于冷却；png/jpeg CHECK 与 magic 校验 |
| RN-12 E4/E5/reload | R1.1、R4.1 | c5 降权且仅 active；`target=draft`+c5 → 422 `REQUEST_FIELD_UNKNOWN`；E6 无阻塞 CAS |
| RN-13 E11 结构/限流 | R3.8.1 | `code?/phone?` 均可选；生产无 code 403、坏 code 401 不回退；30/60s+in-flight 100+同 code 去重；`!is_production()` |
| RN-14 E2-V/E2-R/URL | R3.1.4、R4.2.3、R5.2 | E2-V 无 group（固定 payment）+强制关开关；E2-R 生成草稿不激活；端口 1–65535 |
| RN-15 信封/限流统一 | R4.0、R3.7.4 | details 数组；密码 422/429；E14/E10 统一 30/min；E9 no-store；E12 metrics 内网 |

## R10.3 v3 → v3.1 主要删除/替换对照（合并重写，非补丁）

1. 删除 v3 中「按优先级自己猜」的互斥段落：密码错误 403 vs 422（统一 422 `VALIDATION_FAILED`）、`details` 对象 vs 数组（统一数组）、草稿保存是否递增全局版本（统一不递增，仅 `expected_draft_revision` CAS）、发布后草稿行去留（保留 `draft_dirty=false`，重复发布 unchanged 幂等）、E14 60 vs 30/min（统一 30）、TTL 300–2592000 可配 vs 固定 30 天（统一固定）、公钥用 `now()` vs 回调时间戳（统一双条件）、APIv3 previous 手填 vs 服务端托管（统一后者）、attestations 布尔对象 vs 字符串数组（统一 5 键）、`group` 自动并入 vs 显式 `groups`（统一显式）。
2. 删除不存在的引用：`payment_config_meta` 表、`payments` 的 mchid/appid/serial/config_revision 列、`idempotency_records` 表（真实为 `idempotency_keys`）、`crates/workflows/src/payments/customers.rs`（真实旁路为 `crates/adapters/src/repositories/customers.rs:129-145`）、`session.active_identity_id`/`session.identity_id` 直取（统一 `view.session.identity_id`）、`v4a_login_ready` 异名（统一 `wechat_login_v4a_ready`）。
3. 删除被推翻的业务旧文：「按单历史密钥 lease」「旧商户回调验签成功」「`PAYMENT_MERCHANT_SWITCH_BLOCKED`」「`PASSWORD_INCORRECT` 403」「`UNKNOWN_ATTESTATION/ATTESTATION_REQUIRED`」「`settings.payment.gate_blocked{reason}`」「`settings.config.source_reverted`/`shop.revert_env`」「`permission.change.denied` 独立动作」「notify_url 只留 host、mch_id 掩码」「运营可配太阳码 TTL」「0025 assert 保留 true 期望」。
4. 保留并对齐基线事实：迁移末号 0030 与 `EXPECTED_SCHEMA_VERSION=30`（本包到 34）、路由真实路径（`/api/v1/callbacks/wechatpay/order|refund`、`/invites/{token}/resolve`、`/admin/audit-logs`、根 `/health/*`、独立 `/metrics`）、0025 DDL 与 GRANT 现状、`principal_auth_version` 以 identity_id 为 PK 与现码 UPSERT 原语、`refunds` 真实状态 CHECK（无 closed）、`b2b_ro` NOLOGIN。
5. 两个「R9」消歧：仓库规则「AGENTS.md R9（密钥不入库）」的修订文件是 **AGENTS-R9-REV-20261228-01 v1.0**；本规格章节「R9」是「待 LEO 拍板项」。二者同名异指，引用时必须带文件名或「规格 R9 / 修订书 §x」前缀；v3 草案与 AGENTS v0.9 均已作废，不得作为生效文本引用。

> **生效声明**：本 v3.1 与 AGENTS-R9-REV-20261228-01 v1.0 构成配对文件；在修订书 C1 三方签字与哈希归档完成前，秘密相关迁移与端点编码按修订书 §1.3 保持 blocked。任何与本文件冲突的 v1/v2/v3 旧段落、草案或口头口径，以本文件与签署版修订书为准。

