# AGENTS.md R9 及 B3 设置/加密条款修订书（正式版 v1.5，v3.5 安全复核 H-01～H-05 勘误配对版，待三方重新确认）

| 项 | 内容 |
| --- | --- |
| 文件编号 | **AGENTS-R9-REV-20261228-01** |
| 版本 | **v1.5**（2026-12-28 v3.5 安全复核 H-01～H-05 勘误配对版：在 v1.4 基础上，按 `config-center-v35-security-check.md` 的 **H-01～H-05 硬错与 §三 非阻断附注** 对 v1.4 与规格 `config-center-spec-v3.6.md` 合并重写（不叠加旧段）；**SRE-T1～SRE-T8 条件继续有效**，仅按勘误后的口径执行；v1.4/v1.3/v1.2/v1.1/v1.0 与草案 v0.9 均不得再作为生效文本引用，旧版仅保留于文末修订记录。**签署状态**：LEO/安全曾对 v3.4/v1.3「同意」、运维/SRE 为「有条件同意（SRE-T1～T8）」；SRE 条件并入的 v3.5/v1.4 经安全复核发现 **H-01～H-05 硬错**、未提交三方签署，现被本 v1.5 取代；本 v1.5 为勘误后现行配对版，**尚待 LEO/安全/运维三方对新字节与新哈希重新确认（运维补签「同意」，LEO/安全书面确认或重签）**；H 勘误均为工程/事实/契约修正，未新增业务拍板项） |
| 关联规则 | 仓库 `AGENTS.md` 风险表 **R9「密钥不入库」**（评审基线 `3ce24e3f3aa9fa65be615c3e56fc79bf8dc57f94` 中 `AGENTS.md:170`；本版在分支 `trae/agent-54ed5b2027dad13d` 工作区 HEAD `abd9bed` 与运维意见沙箱 `FuJiaBio_distributor_Mall_261117-23lwbzpa`@`c475c02` 与安全复核沙箱 `FuJiaBio_distributor_Mall_261117-k4ngu4u0`@`3ce24e3f3aa9fa65be615c3e56fc79bf8dc57f94` 经 `/tmp/factcheck_v36.py` 脚本化只读复核（含六条自动交叉校验），未改代码）、B3/S6/S7 登记（`AGENTS.md:393-400`：权限审计句在 **`:396`**、readiness 在 `:397`、端点与审计句段在 `:398-399`） |
| 配套规格 | **`config-center-spec-v3.6.md`**（同目录，v3.5 安全复核 H-01～H-05 勘误配对版，配对关系 **v3.6 ↔ v1.5**；本修订书 §3 秘密闭集、§4 重加密、§5 readiness、§6 旧端点、§7 C1–C8 是该规格 R1/R2/R3/R5/R6 的唯一合规来源；v3.5 及更早版本的生效引用全部作废，历史版本仅留存档） |
| 评审依据 | `config-center-security-review.md`、`config-center-v2-security-rereview.md`（RB-01～07、RN-01～15）、`config-center-v3-security-review.md`（Z-01～Z-08）、`config-center-v31-security-review.md`（V31-01～07）、`config-center-v32-security-review.md`（V32-01～06 + NB-01～15）、`config-center-v33-targeted-verification.md`（V33-01～05 + 非阻断事实更正）、**`config-center-v34-final-verification.md`（v3.4/v1.3 最终定向核验：可签署）**、**`EVID-01-signoff.md`（LEO/安全「同意」记录）、`EVID-01-ops-signoff.md`（运维/SRE「有条件同意」SRE-T1～T8 条件全文）、`config-center-v35-security-check.md`（v3.5 安全复核 H-01～H-05 硬错 + §三 非阻断附注；本版逐条勘误）** |
| 状态 | **v1.5 定稿，待 LEO / 安全 / 运维三方对 v1.5 + spec v3.6 一次性书面重新确认（V31-01 未完成前不可开工；v3.4/v1.3 已被取代且其签署未使 C1 齐备，v3.5/v1.4 因 H-01～H-05 硬错未提交签署亦被本版取代）**。签字在外部签署页/PDF/电子签完成，SHA-256 以外部 `config-center-v3.6-pair.sha256` sidecar 与 release manifest 承载（无循环规则，见 §9.3；旧 `config-center-v3.4-pair.sha256` 与旧版 md 原样归档、不得覆盖）；批准与现行 sidecar 哈希归档完成后，按 §6.4 在 **M1-0（秘密编码开工前）** 合入 `AGENTS.md` 后生效；生效前配置中心迁移 **0031–0034 中涉秘密对象与秘密端点的编码不得开工**（纯 UI、只读设计稿、非密迁移与非密端点不在此限，见 §1.3） |
| 哈希绑定（V31-02 无循环规则） | 本 md 正文**不嵌入自身或配对文件的 SHA-256，也不嵌入签字值/签字图片**；SHA-256 摘要只写在外部 `AGENTS-R9-revision-v1.5.md.sha256` 与配对 `config-center-v3.6-pair.sha256` sidecar（或同时列有两份 md 的 release manifest）、EVID-01 与 `AGENTS.md` 合入提交信息中；被摘要的正文不包含哈希行，禁止「对已填哈希的最终文件再 `sha256sum` 自比对」与配对文件互相回填新哈希（命令与校验见 §9.3）。**定稿后任何字节改动（含回填哈希或签字）都会使 sidecar 失效，必须升版 v1.x/v3.x 并重新签署** |
| 签署与归档位置 | 三方签字发生在外部签署页/PDF/电子签（§9.1 表格仅作流转记录，空栏保留）；签署记录位置、签署版 PDF/电子签存档编号、两份 md 的 sidecar 哈希、`AGENTS.md` 合入 Commit SHA 统一登记 **EVID-01**；本 md 内不设「归档哈希」回填行 |

---

## 1. 修订背景、批准口径与适用范围

### 1.1 背景

现行 `AGENTS.md` R9 规定「数据库口令、支付证书、AppSecret 只从环境变量注入」，B3 批次（迁移 0025）已建立 `app_secrets` 加密表但仅落库未接线。配置中心整包（小程序参数、微信支付凭据、连通性校验、热更新、太阳码、V4-A）经三轮安全评审（B/NB、RB/RN、Z），确认支付商户私钥、APIv3 密钥、小程序 AppSecret、高德密钥等必须支持后台草稿/发布与热更新，纯环境变量注入无法满足交付与运维要求；同时评审指出旧直写端点未收口、草稿命名/AAD 与 readiness 边界不清、批准生效口径矛盾、0025 终态断言必红等问题。本修订书是对 AGENTS R9 与 B3 登记条款的**正式书面修订**。

### 1.2 批准与生效口径（Z-01 拍板，唯一口径）

1. **批准方仅三方：LEO（产品/交付负责人）、安全评审负责人、运维/SRE 负责人。三方在外部签署页/PDF/电子签全部作出「同意」（或满足本条第 2 款的「有条件同意」）并完成外部 sidecar 哈希归档后，本修订书生效（C1 满足；签字不回填本 md，见 §9.1/§9.3）。** 现行签署进展（外部 EVID-01 记录）：LEO 与安全评审负责人曾于 2026-12-28 对 v3.4/v1.3「同意」；运维/SRE 负责人对 v3.4/v1.3 出具「有条件同意」，条件为 **SRE-T1～T8**；条件先并入 v3.5/v1.4，但该版经 `config-center-v35-security-check.md` 复核存在 H-01～H-05 硬错、未提交三方签署，现已按勘误后口径并入本 v1.5 与规格 v3.6（规格 R0.9/R10.9）；须三方对 **v1.5/v3.6** 与新哈希重新作出「同意」（运维补签、LEO/安全确认）后 C1 方齐备；v3.4/v1.3 的签署不构成对 v1.5/v3.6 的生效批准。
2. **「有条件同意」不立即生效**：所附条件必须先由规格作者/责任人并入本文件与 `config-center-spec-v3.6.md` 正文、升版（SRE-T1～T8 已并入，先为 v1.4/v3.5，因 H-01～H-05 硬错再勘误升版为现行 **v1.5/v3.6**，见规格 R0.8/R0.9/R10.8/R10.9 与本文件修订记录 v1.4/v1.5），再经三方对新版重新确认（签字或书面回复同意并记录新哈希）后，方视为「同意」。条件未并入正文升版前，按未批准处理。
3. **后端负责人、设计/规格负责人为知会方**：在 §9 知会栏签收即可，**不批准、不阻断 C1**；知会签收表示已知悉实施与规格对齐责任，不表示其替代三方批准。
4. 三方任一「不同意」或到期未签：本修订书不生效，配置中心支付凭据部分按 §8 的 **0400 只读挂载方案整体替换**（需 LEO/安全先完成 §8.5 的范围书面确认），不存在「先入库上线、后补签字/补条件」路径。
5. **合入时点（V31-02 勘误，M1-0 门禁，不得放在 M4）**：三方批准（对现行 v1.5 + spec v3.6 的重新确认）与外部 `config-center-v3.6-pair.sha256` sidecar 哈希归档完成后、**§1.3 所列秘密相关编码（0031–0034 秘密对象与秘密端点）开工前**，仓库维护者必须按 §6.4 的**精确替换范围**把批准文本合入 `AGENTS.md`（R9 行替换 + B3 登记对应句段替换 + 修订指针），即里程碑 **M1-0**；合入提交信息引用本文件编号、版本与外部 sidecar SHA-256，合入 Commit SHA 登记 EVID-01。M4 仅复核已合入文本与本修订书 v1.5/规格 v3.6 的一致性（规格 R7.4-5，含 `AGENTS.md:396` 局部替换），不承担首次合入。

### 1.3 适用范围与未签字期可并行工作

- **适用代码与对象**：迁移 **0031–0034**、`crates/app`、`crates/modules`、`crates/workflows`、`crates/adapters` 中设置/凭据/支付装配/微信客户端/太阳码/V4-A 相关代码、`admin/` 配置页面、小程序 scene 解析与取图代码。
- **适用数据对象（秘密相关，签字前 blocked）**：`app_secrets` 的扩名与授权变更、`app_secret_drafts`、`wx_token_cache`、`wechat_platform_keys`、`wechat_user_bindings`、`settings_drafts/settings_group_state/settings_revisions` 中承载秘密或支付身份的部分、相关审计与日志。
- **签字前允许并行（不触秘密）**：纯静态 UI/原型与只读设计稿；`shop/trade` 非密设置既有链路的测试改造；太阳码**非密**参数与 scene 解析的纯函数开发（不接 `app_secret`/access_token）；迁移文件可编写但 **0031 的 `app_secrets` 部分、0032 密文表、0033 令牌表、0034 绑定表不得在签字前合并/执行到共享环境**。
- **永不适用**：数据库自身口令、部署基础设施凭据、CI/CD 密钥——仍严格维持 R9 原文，只从环境变量/部署密钥管理注入，永不入库；本修订不放宽。
- **不溯及既往**：0025 已上线表结构与已归档 B3 验收证据不篡改；0025 的**终态断言文件**按 §7-C5 在本包更新（断言是测试资产，不是历史证据），阶段升级断言保留历史语义（见 §7-C5）。

---

## 2. 对 AGENTS.md R9（基线 L170）的替换文本（批准后原样合入）

> **R9（2026-12-28 经 AGENTS-R9-REV-20261228-01 v1.5 修订；v1.3/v1.2/v1.1/v1.0 均未经三方齐备签署或已被取代，不作生效文本）密钥分层管理**：
> 1. 数据库口令、基础设施与 CI/CD 凭据仍**只从环境变量/部署密钥管理注入，禁止入库**。
> 2. 微信支付、小程序与高德地图业务凭据（允许清单见 AGENTS-R9-REV-20261228-01 v1.5 §3 的三张闭集表）允许以 **AES-256-GCM 密文**存入 `app_secrets`（active）与 `app_secret_drafts`（草稿），短期 `wx_token_cache` 存可丢弃令牌密文；必须持续满足该修订书 §7 的 C1–C8 全部条件。主密钥环（`APP_SECRETS_MASTER_KEY`/`APP_SECRETS_MASTER_KEY_VERSION`/`APP_SECRETS_OLD_KEYS`）与幂等 HMAC 密钥（`IDEMPOTENCY_HMAC_KEY`/`IDEMPOTENCY_HMAC_OLD_KEYS`）只来自环境变量/密钥管理，**永不入库、不入仓库、镜像、日志、审计与工单**。
> 3. 含 `token/password/secret/private_key/api_v3_key/apiv3` 词根字段的结构体禁止 `derive(Debug)`（含本修订书 §3 与规格 v3.6 R3.2 定义的 `PaymentLease`、`ConfigSnapshot`（含 `gateway_disabled`）等词根未覆盖的运行时租约/快照，必须手写全字段 `<redacted>` 的 `Debug`；基线 `PaymentConfig`/`WechatpayConfig` 既有手写脱敏 `Debug` 不得回归；旧稿误写的 `PaymentRuntimeSnapshot` 类型在代码库不存在，禁止引用）；出站 HTTP 请求/响应结构与错误链（`without_url()`）同此约束；架构测试与 CI 秘密扫描继续强制。
> 4. 日志、错误响应、审计 DTO 不得回显凭据、连接串、PEM 片段、签名头与原始上游错误；审计以版本化白名单 DTO 为第一道防线。
> 5. 本条款的任何进一步放宽（新增秘密名、新增入库通道、新增导出/外发）必须另立修订书、重新走 §1.2 三方批准并升版哈希；紧急止血可由运维设置 **`PAYMENT_OUTBOUND_BREAKER=on`**（独立 env，闭集 `on/off`，默认 `off`；出站熔断：DB/env 两模式最高优先，拒新支付与新渠道退款发起 422 `PAYMENT_CAPABILITY_NOT_READY`，保留当前有效凭据下的回调验签入账与查单/对账，见规格 v3.6 R3.2.1/R3.2.2-6/R3.4.5）与收回权限，不构成对本条款的放宽；**不得以 `PAYMENT_GATEWAY=disabled` 实施出站熔断**——该值按基线 `server.rs:18-30` 装配 `DisabledGateway`（回调 401、查单假 Pending、prepay/退款 422 `AppError::PaymentChannelDisabled`），仅作完整禁用并在变更单披露副作用。

---

## 3. 允许加密入库的秘密与密文对象清单（唯一闭集）

> 除下列三张表列明的 `(group, field)`/`name` 外，任何新的入库秘密名称、字段、表都必须先修订本节并重新签署，禁止用前缀正则或 jsonb 自由键开口子。

### 3.1 active 表 `app_secrets`（0025 既有；0031 将 name CHECK 扩展为恰好 6 个名称）

| name（CHECK 字面量） | 用途 | 形态约束（唯一校验口径） | AAD（固定=name） |
| --- | --- | --- | --- |
| `miniprogram_app_secret` | 小程序 AppSecret（code2Session/stable_token/太阳码） | 恰好 32 字符，正则 `^[\x21-\x7e]{32}$`（可打印 ASCII，不含空格/控制字符）；端点不 trim | `miniprogram_app_secret` |
| `amap_key` | 高德地图 Key（0025 既有，本包纳入新草稿/发布流程） | 维持 0025 校验（非空 ASCII，长度 1–128） | `amap_key` |
| `amap_security_code` | 高德安全密钥（0025 既有，本包纳入新草稿/发布流程） | 维持 0025 校验（非空 ASCII，长度 1–128） | `amap_security_code` |
| `wechatpay_api_v3_key` | 微信支付 APIv3 密钥（当前 active） | 恰好 32 字节，`^[\x21-\x7e]{32}$`，不 trim | `wechatpay_api_v3_key` |
| `wechatpay_api_v3_key_previous` | APIv3 轮换旧密钥（仅双解密窗口；**服务端自动写入/到期清除，无任何 HTTP 录入字段**） | 同上 | `wechatpay_api_v3_key_previous` |
| `wechatpay_mch_private_key` | 微信支付商户 API 私钥 | 未加密 PKCS#8/PKCS#1 PEM，RSA ≥2048 bit；拒绝 `ENCRYPTED PRIVATE KEY`、EC 与无法解析内容 | `wechatpay_mch_private_key` |

- 微信平台公钥**不是秘密**：存 `wechat_platform_keys.public_key_pem` 明文（仅 SPKI、RSA ≥2048），完整性由指纹、审计与列级 GRANT 保护（规格 v3.4 R2.2/R3.4）。
- `wechat_user_bindings.openid/unionid` 是个人数据而非凭据：明文入库但 `b2b_ro` 无 SELECT，日志/报告按 `o***<末4>` 脱敏。
- 数据库口令、`APP_SECRETS_*`、`IDEMPOTENCY_HMAC_KEY`、CI/CD 与部署密钥**不在**本表（§1.3 永不适用项）。

### 3.2 草稿密文表 `app_secret_drafts`（0032 新增；穷举闭集，共 5 个 `(group, field)`）

表结构（V31-05 勘误：`group` 是 PostgreSQL 保留字，DDL 中该列名**必须**写双引号 `"group"`，下同）：`"group" text NOT NULL`、`field text NOT NULL`、`cipher_text bytea NOT NULL`、`nonce bytea NOT NULL`、`key_version smallint NOT NULL`、`updated_by bigint NOT NULL REFERENCES users(id)`（**仅本草稿表 `app_secret_drafts.updated_by` 为 NOT NULL 且不带 `ON DELETE SET NULL`**——草稿必有编辑人；用户删除走身份停用/审计留存，不置空草稿行）、`updated_at timestamptz NOT NULL DEFAULT now()`；`PRIMARY KEY ("group", field)`；`FOREIGN KEY ("group") REFERENCES settings_drafts("group") ON DELETE CASCADE`；并设表级 CHECK。**V32-01 硬更正：不得把 active 表 `app_secrets.updated_by` 一并改成 NOT NULL——该列沿用基线 `migrations/0025_admin_settings_and_secrets.sql:85` 的 `updated_by bigint REFERENCES users(id) ON DELETE SET NULL`（可空、有 `ON DELETE SET NULL`；系统/迁移写入与用户删除后为空），两张表的 `updated_by` 语义不同，禁止写成统一的 `NOT NULL` 口径**：

```sql
CHECK (
  ("group" = 'payment'    AND field IN ('api_v3_key', 'mch_private_key'))
  OR
  ("group" = 'miniprogram' AND field = 'app_secret')
  OR
  ("group" = 'map'        AND field IN ('amap_key', 'amap_security_code'))
)
```

固定 AAD 映射（**代码内常量表逐行查出完整 AAD 字符串，禁止用列值动态拼接**；`draft:<group>:<field>` 仅为下表的书写形式）：

| group | field（短名，落库值） | AAD 常量（GCM additional data 原样字节） | 发布重加密目标 active name |
| --- | --- | --- | --- |
| `payment` | `api_v3_key` | `draft:payment:api_v3_key` | `wechatpay_api_v3_key` |
| `payment` | `mch_private_key` | `draft:payment:mch_private_key` | `wechatpay_mch_private_key` |
| `miniprogram` | `app_secret` | `draft:miniprogram:app_secret` | `miniprogram_app_secret` |
| `map` | `amap_key` | `draft:map:amap_key` | `amap_key` |
| `map` | `amap_security_code` | `draft:map:amap_security_code` | `amap_security_code` |

- 草稿组 `group` 闭集为 `payment / miniprogram / sun_code / map`（`sun_code` 组**无秘密行**，故不在上表）；旧 `draft:<group>:<active-name>` 写入 `app_secrets` 的方案废弃，0031 的 name CHECK 不含任何 `draft:` 名称。
- 草稿表不参与 active readiness 覆盖检查（§5）。
- **发布重加密（唯一合法路径）**：同一发布事务内，按 `(group,field)` 取出草稿行 → 经密钥环解密（旧 `key_version` 先解）→ 以对应 active AAD 与**新随机 12 字节 nonce** 重新加密 upsert 到 `app_secrets`；**禁止复制 `cipher_text/nonce`**（AAD 不同，GCM 认证必失败）。
- APIv3 轮换时，旧 active 值由服务端在发布事务内以新 nonce、AAD=`wechatpay_api_v3_key_previous` 重加密写入 previous 行，并按规格 v3.4 R3.4 的窗口规则到期清除；HTTP 草稿契约中**不存在** previous/previous_clear/previous_window_hours 字段（窗口小时数是发布操作参数，不是草稿字段）。

### 3.3 可丢弃令牌表 `wx_token_cache`（0033）

- 存 `stable_token` 取得的 access_token 密文：PK `app_id` 单列，列含 `secret_fingerprint char(64)`（普通列非主键）、`cipher_text/nonce/key_version`、`expires_at`；AAD=`wechat_access_token:<app_id>`。
- 性质为**可丢弃缓存**而非持久凭据：主密钥轮换窗口可直接 `TRUNCATE`（运行时按 cache miss 经 PostgreSQL 单飞重新获取）；PITR 恢复后必须 `TRUNCATE` 该表；密文解不开一律按 cache miss 处理，不得返回旧明文。**SRE-T8 边界**：可 `TRUNCATE` 的仅 `wx_token_cache` 与 `wx_sun_code_cache` 两张缓存表，执行角色仅限表属主或 `b2b_migrator`；**`idempotency_keys` 是 24h 持久防重记录，不是可重建缓存，任何场景（含 PITR、回滚、演练）都严禁 `TRUNCATE`**。

---

## 4. 加密、密钥环、幂等密钥与重加密

1. 业务密文统一 AES-256-GCM（`ring`），每条密文 12 字节密码学随机 nonce；AAD 为 §3 固定全名/常量；密文行带 `key_version smallint`。
2. 主密钥与历史版本仅来自部署侧 `APP_SECRETS_MASTER_KEY`/`_VERSION`/`_OLD_KEYS`；缺失/非法启动 fail-closed（现状保持）。
3. 幂等摘要使用**独立** `IDEMPOTENCY_HMAC_KEY`（≥32 字节，env/KMS 注入），轮换期可用 `IDEMPOTENCY_HMAC_OLD_KEYS` 校验旧记录；禁止从主密钥经 HKDF 派生（避免主密钥轮换使 24h TTL 内幂等摘要全部失配）。算法与消息格式以规格 v3.6 R1.6 为唯一契约。
4. **rewrap 工具契约（SRE-T8 冻结）**：交付批量重加密工具 `secrets rewrap --target-key-version N [--batch N] [--dry-run] [--include-drafts]`：
   - **交付物与落点**：随本包交付的 `b2b-secrets`（或并入既有运维 CLI 的 `secrets` 子命令，与规格 R7 交付清单一致），镜像内路径 `/usr/local/bin/b2b-secrets`（包/二进制名以实现交付，注册于本文件与规格 v3.6 R6.3 EVID-14）；运行 env 仅需 `DATABASE_URL`（具备双表 SELECT 与密文/版本列 UPDATE 的最小角色）与 `APP_SECRETS_MASTER_KEY`/`APP_SECRETS_MASTER_KEY_VERSION=N`/`APP_SECRETS_OLD_KEYS`（解密旧版本）；**不是** Web 端点、不暴露 HTTP；
   - `--include-drafts` **默认开启**（同时处理 `app_secrets` 与 `app_secret_drafts`，合并计数）；`--include-drafts=false` 前置条件是 `app_secret_drafts` 表为空（`SELECT count(*)=0`），否则工具拒绝执行；
   - **分批与幂等/续跑**：按主键游标或 `(key_version, nonce)` 行锁分批（默认 `--batch 200`，上限 1000；单批独立事务、提交后记录进度）；每条密文重新生成 **12 字节密码学随机 nonce**，AAD 仍为各自 §3 固定常量/字段名，写回 `cipher_text/nonce/key_version`（保留行 `updated_at` 语义）；断连或重复执行是**幂等**的（已为 `key_version=N` 的行跳过，不重复改写、不产生新 nonce 浪费）；`--dry-run` 仅输出计数/分布，不写库；退出码 `0=全部完成`、`1=参数/前置校验失败`、`2=部分完成（含续跑进度输出）`、`3=数据库/解密/校验失败（打印首个失败主键，不含密文/明文）`；输出与日志不含秘密值；
   - `wx_token_cache` 不要求 rewrap，工具提供 `--truncate-token-cache` 显式选项（仅截断该缓存，不触碰 `idempotency_keys`）。
5. **rewrap 硬顺序（SRE-T8 重写：先全实例切到新 active 密钥环，再原子/分批重加密）**：
   1. 生成新主密钥版本 `N` 及其托管密文，将 `APP_SECRETS_MASTER_KEY_VERSION=N`、旧主密钥入 `APP_SECRETS_OLD_KEYS`、`APP_SECRETS_MASTER_KEY=新密钥` 经密钥管理/部署流程下发；
   2. **先滚动重启全部应用与 rewrap 所需实例**，逐实例直连确认 `/health/ready` 200、`secrets` 覆盖全部现有版本、新实例日志/指标显示 active 版本 `N`（**禁止在部分实例仍以旧版本为 active 时启动 rewrap**；rewrap 工具自身也以 `N` 为 active 运行）；
   3. 在 F1 `rolling` 或等价的秘密写静默窗口内（先按 R5.2 Step 1 暂停并排空在途支付/退款外呼）先 `--dry-run` 核对待重加密行数，再执行 `secrets rewrap --target-key-version N`（默认含草稿）；
   4. 校验：`app_secrets` 与 `app_secret_drafts` 中 `key_version <> N` 计数**均为 0**，且 `:active` 参数等于部署的 active 版本 `N`；`/health/ready` 的 `secrets` 为 up；跨实例抽样解密与 E2-D/E2-P 新写验证通过；业务流程回归（E15 回调验签样本、E14 查单）；
   5. 以上全过后才允许从 `APP_SECRETS_OLD_KEYS` 移除旧版本并滚动重启，再逐实例确认 ready 200 与解密正常；
   6. 隔离库恢复演练通过同样前置（EVID-14：演练须覆盖上述顺序、工具契约、续跑幂等与双表计数归零）。
6. 主密钥环、幂等 HMAC 密钥与数据库备份/PITR/WAL 归档**分介质、分对象桶、分访问审批与保管人**；DB 备份加密；主密钥/HMAC 密钥禁止进入 dump、仓库、镜像、工单与聊天记录。
5. 删除旧主密钥版本的硬顺序：隔离库恢复演练通过 → rewrap 完成 → `app_secrets` 与 `app_secret_drafts` 中 `key_version <> :active` 计数**均为 0** → readiness `secrets` up 且抽样解密/功能验证通过 → 才允许从 `APP_SECRETS_OLD_KEYS` 移除旧版本并滚动重启。
6. 主密钥环、幂等 HMAC 密钥与数据库备份/PITR/WAL 归档**分介质、分对象桶、分访问审批与保管人**；DB 备份加密；主密钥/HMAC 密钥禁止进入 dump、仓库、镜像、工单与聊天记录。

## 5. readiness 边界（替换 AGENTS.md:397 的歧义表述）

1. `/health/ready` 的 `secrets` 检查维持 B3-3 返工口径：**仅扫描 active 表 `app_secrets` 当前闭集 6 行的 `key_version` 是否都在密钥环覆盖范围内（不解密、不尝试 GCM）**；任一 active 行版本无覆盖 → HTTP 503。**响应体边界（SRE-T3）**：响应保持基线 `Readiness{status, checks:[{name,status,detail?}]}`，检查项名固定 `database`/`schema`/`secrets`/`fence`；生产 503 的 `detail` 只允许通用串「凭据密钥环不完整」，**不在 HTTP 响应体输出 `active_key_version`/`missing_key_versions`**；两版本字段作为结构化告警**日志**字段（`crates/app/src/state.rs:1213-1216`）并聚合非秘密计数指标 `settings_secrets_missing_key_versions`。
2. 明确排除：`app_secret_drafts`（草稿）、`wx_token_cache`（可丢弃缓存）、`wechat_platform_keys`（明文公钥）、`wechat_user_bindings`（个人数据）。
3. 废弃 name 豁免白名单：**当前为空集**（迁移 0031 后的 6 个 name 全部为现行凭据）；未来若废弃某 name，只能在本修订书升版后按显式 name 白名单豁免，绝不按版本号比较。
4. 单字段读取时解密失败（旧钥已移除等）保留 `.ok()` 降级：`configured=true, masked=null, decrypt_error=true`，不拖垮未触碰字段、不阻塞 `clear`，也**不改变**第 1 条 readiness 裁决（解密失败本身不导致 503；只有 key_version 无覆盖才 503）。
5. 热更新失败、E4 连通性检查 **`c1`–`c5`**（小写，NB-06：指 E4 外呼探测项，勿与 §7 开工条件 C1–C8 混淆）外部探测失败、公钥/APIv3 临期、多副本未收敛均不影响 `/health/ready`（仅状态卡、`/metrics`、告警体现）；ready 响应不含秘密值、连接串与 `PUBLIC_BASE_URL` 之外的环境细节。**SRE-T3 补充**：`schema` 检查判据为 `max(version) >= EXPECTED_SCHEMA_VERSION`（`crates/adapters/src/pg.rs:241-255`，`schema_migrations` 无 `dirty` 列，不得查询/宣称该列；DB 已 34 时旧镜像期望 30 仍 ready 200）；`fence` 检查项 `status` **恒为 `up`**，`detail` 仅展示 `mode=off/rolling/rollback`，F1/F2 期间 `/health/ready` 仍 200、不参与 503 聚合（规格 v3.6 R3.9）。
6. PITR/备份恢复后按规格 v3.6 R5.2 Step 6 固定顺序 runbook 执行（恢复事件告警 → 核对备份/WAL 与恢复点 → 冻结旧主库防双写 → 停应用/outbox/关单/导出 workers 与支付退款外呼 → 恢复库先持久化 `online_pay_enabled=false` 并 bump `version`（单事务 + 应急审计）→ 从离线密钥保管补齐历史 `key_version` → `permission_groups` 恢复态核对与受控临时授权/收回 → 必要时前向迁移 0031–0034 并 verify → **仅** `TRUNCATE wx_token_cache` 与 `wx_sun_code_cache`（严禁 `TRUNCATE idempotency_keys`）→ 经 E2-D/E2-P 重录恢复点后变更凭据并核对 `config_version`/`payment_source_mode`/active 解密 → **微信资金/退款/outbox 对账** → 固定签名向量/E15 回调/0.01 元小额验证 → 运维+业务/LEO 放行签字后显式开启 online pay 并撤维护）。GCM AAD 防跨名替换，不防同名密文被 DBA 回写重放；残余风险由备份分离、访问管控、审计与 runbook 兜底。

## 6. 设置接口条款修订（替换 AGENTS.md:398-399 旧直写与审计句段）

### 6.1 旧 HTTP 入口处置（方案标签全文唯一：**A=410；B=转调草稿**；本包冻结执行 A）

| 旧路由（基线位置） | v1.3 冻结处置（方案 A，已拍板；V31-03 按真实 body、V32-04/06 按复审勘误、V33-03/05 按定向核验再勘误） |
| --- | --- |
| `PUT /api/v1/admin/settings/miniprogram`（`crates/app/src/router.rs:173-174`，`.route` 语句 L172-175；处理函数 `routes/settings.rs::update_miniprogram_settings`，扁平 body） | **仅 PUT 收口：HTTP 410 Gone + 错误码 `SETTINGS_LEGACY_WRITE_REMOVED`**（顶层信封，E0-1 不解析 body，`details[]` 固定为单元素 `{field:"*", reason:"moved_to_draft_publish_flow"}`，V32-06/NB-04）。route 层收口中间件最前置、先于 `AuthedSession`/权限提取与 body 解析，**未认证（匿名）请求同样返回 410**（V32-04-D，不泄露鉴权差异；匿名/非 Staff 410 不写 `audit_logs`，仅访问日志与指标，见规格 v3.4 R3.6.1）；**`GET /admin/settings/miniprogram` 保留为只读掩码视图（GET 不返回 410；D8 文案统一为「GET 保留只读、PUT 410」）**。 |
| `PUT /api/v1/admin/settings/map`（`router.rs:177-178`，`.route` 语句 L176-179；`update_map_settings`，扁平 body） | **同样仅 PUT 410 `SETTINGS_LEGACY_WRITE_REMOVED`**；高德两密钥的唯一写入通道是新草稿流：E2-D `group="map"`（`amap_key`/`amap_security_code` 与各自 `*_clear`）→ E2-P `group="map"` 发布。**`GET /admin/settings/map` 保留为只读掩码视图**。 |
| `PUT /api/v1/admin/settings/shop`（`router.rs:169-170`，`.route` 语句 L168-171；handler `update_shop_settings` 为 `routes/settings.rs:97-115`，提取器顺序 State L98→`AuthedSession` L99→headers L100→`Json` L101）。**现码事实：handler 为 `Json(body): Json<UpdateShopSettingsBody>`，不读 query string 中的 group**；真实 body 结构 `UpdateShopSettingsBody` 在 **`routes/settings.rs:33-41`（V32-06/NB-01 更正旧引 `:15-22`）共五字段**：`group: String`、`values: serde_json::Value`、`#[serde(default)] confirm: bool`、`current_password: Option<String>`、`#[serde(default)] clear: Vec<String>` | **保留既有非密写入的条件**：`body.group` 为 `shop` 或 `trade`、`body.values` 仅命中对应非密白名单（shop：`shop_name/service_phone/service_note/logo_key/address/business_hours/notice`；trade：`min_order_cent/pay_timeout_minutes/after_sale_days/auto_confirm_days/cod_reminder_days`）、`body.clear` 不含任何秘密清理名；沿用既有 confirm/幂等/审计行为。**不存在 `?group=shop` 或 `?group=trade` 的 query 契约**（query `group` 仅 GET 选择掩码分组时使用）；shop/trade 非密设置不迁入草稿模型。坏 JSON/类型不符由 axum 基线 `JsonRejection` 映射 400（非 410/非 422 信封，NB-04）。 |
| 同一 `PUT /shop` 的支付收口：**三项 OR 检查，任一命中即整请求 410、零部分写入**——① **group 双查（防御性）**：`body.group="payment"`，或 query 中存在 `group=payment`（现码不读它，仅作攻击/旧客户端特征），或 `body.group` 与 `query.group` 同时存在且不一致；② **嵌套 `body.values` 支付键**：`values` 为对象且含 `online_pay_enabled/wechat_mch_id/wechat_pay_app_id/wechat_mch_serial_no/notify_url/refund_notify_url/wechatpay_api_v3_key/wechatpay_mch_private_key_pem/platform_keys` 等键，或任何 `wechatpay_` 前缀键（即使 `body.group="shop"` 也命中；serde 忽略顶层未知字段，检测必须下钻 `values`）；③ **`body.clear` 秘密名（NB-12 精确触发集）**：数组含 (a) 现码唯一可执行 clear 名 `wechatpay_api_v3_key`；(b) 五个草稿短名 `api_v3_key/mch_private_key/app_secret/amap_key/amap_security_code`；(c) 对应 active 长名 `wechatpay_mch_private_key/miniprogram_app_secret/amap_key/amap_security_code`（及 a 的 `wechatpay_api_v3_key`）；(d) 任何 `wechatpay_` 前缀串。**`platform_keys` 是表/资源名不是 clear 字段、`wechat_pay_app_secret` 非本闭集登记名（旧稿误列，删除）**，平台公钥退役走 E2-P 紧急窗口不进 `clear` | **整个请求拒绝：HTTP 410 `SETTINGS_LEGACY_WRITE_REMOVED`**；响应**无顶层 `reason_code`**（V32-06-D），`details[]` 逐字段定位：键级条目 `{field:"values.<键>", reason:"payment_fields_require_draft_publish_flow"}`（两键、无 `index`），`clear` 行级条目 `{field:"clear", index:<i 整数>, reason:"payment_fields_require_draft_publish_flow"}`（**非行级省略 `index` 键，禁止 `"index":null`**，V32-02）；**不发生部分写入**（shop/trade 与支付字段混提时整体 410）。审计 `settings.legacy_write.denied` 的主 `reason_code` 按规格 v3.4 R3.6.2 优先级单取一个（`group_mismatch`>`query_group_present`>`body_group_payment`>`nested_payment_key`>`secret_clear_name`），其余命中入 `rejected_fields`，不得把审计码写进响应 `details[].reason`。支付组唯一通道为 E2-D/E2-P `group="payment"`；太阳码试生成唯一入口是 E5 `POST /api/v1/admin/settings/miniprogram/test` 的 `checks:["sun_code_preview"]` 分支（同端点统一要密码+`confirm`+`Idempotency-Key`，不存在 `/miniprogram/sun-code-preview` 第二路径，V32-04-C）。三种真实 body 形状的验收见规格 **AC-LEGACY-03/04/07/08/09**；**V33-05 明确：AC-LEGACY-07/08/09 行文中的 `reason_code="body_group_payment"`/`"nested_payment_key"`/`"secret_clear_name"` 均指 Staff 已认证时写入的审计载荷（动作 `settings.legacy_write.denied`），HTTP 响应本身无顶层 `reason_code`，响应 `details[].reason` 固定单串 `payment_fields_require_draft_publish_flow`，二者不得混用**；`GET /shop` 保留只读。 |

- **方案 B（保留标签仅用于历史对照，本包不实现）**：旧路由内部固定转调 `SaveSettingsDraft` 用例（group 由路径固定映射，不接受客户端指定），并执行与 E2-D 完全相同的字段白名单、Staff 双守卫、字段级权限、`confirm`、顶层 `current_password`、`Idempotency-Key`（HMAC）与草稿 CAS。任何后续版本若要改走 B，必须先修订本文件升版并重新批准；**任何方案下都禁止保留「直写 active 且不发布」分支**。
- 写栅栏的滚动模式 F1 与回滚维护模式 F2 以规格 v3.6 R1.5/R5.1 为唯一契约（两模式例外端点不同，不得混用；**SRE-T5 唯一机制**：主开关由网关原子 reload 生效，应用进程启动读取 env 经滚动重启生效，无进程内热加载；旧镜像阶段仅网关可执行 F1/F2；F1/F2 on/off 及回滚后均须逐实例直连核验 `/health/ready` 的 `fence` 模式与写探测；V32-04-A 部署顺序以 R5.1 为准：先置 F1 栅栏、再迁移；**栅栏 on 期间所有配置写（含 E0-1/E0-2/E0-3 旧路由）先验 503 `SETTINGS_WRITE_FENCE_ACTIVE`**，E0 410 断言统一在 R5.1 步骤 7 栅栏 off 之后）。

### 6.2 新写入状态机

配置写入统一为 **草稿保存（不激活）→ 测草稿/active → 显式发布**；active 生效只允许经发布事务推进 `shop_settings.version`（全局 `config_version`）与 `settings_revisions`。四组草稿：`payment / miniprogram / sun_code / map`；`shop/trade` 非密设置不进草稿（§6.1）。

### 6.3 强认证、权限与幂等

1. 秘密写入（含 `*_clear` 标志；支付发布还含 `attestations` 与身份锁定相关参数）统一要求 `settings.credentials.manage` + `IdentityKind::Staff` 双守卫 + `confirm=true` + 顶层 `current_password` + `Idempotency-Key`；`settings.manage` 仅覆盖非密设置与 E4 特例（规格 v3.4 R1.1/R4.1）。**V31-04 补 + NB-06 精确化**：`miniprogram` 组经新草稿流的**任意保存**（即使本次只提交非密的 `miniprogram_app_id`、未提交 AppSecret）整组按敏感处理，同样要求 `settings.credentials.manage` + 密码；`sun_code` 组的**草稿保存/发布/丢弃**（不含秘密行）仅需 `settings.manage`；E4 连通性探测中仅 **`c5` + `target=active`** 为该组特例（太阳码预览走 E5 且仍需密码+幂等，见 §6.1 末）；**E9 太阳码公开取图、E10 Salesperson 本人邀请太阳码是独立公开/本人端点，不属于 E4 特例**，不得据此放宽草稿/发布权限。
2. 新权限码 `settings.credentials.manage` 永不加入 `BOOTSTRAP_GRANTABLE_PERMISSIONS`、迁移不回填；P1 交付期临时授权与验收收尾撤销按规格 v3.6 R1.3 执行（权限模型是 `permission_groups.permissions text[]`，授权版本按 `principal_auth_version(identity_id)` UPSERT；NB-14：每请求经 `SessionView::ensure_usable`（`crates/modules/src/identity.rs:635-644`；stale 判定 `is_stale()` L630-632）以会话快照 `principal_auth_version` 与库内值实时比对，stale 首请求 401 `AUTH_REQUIRED`；`crates/core/src/error.rs:338,399`**）。**SRE-T2/T7 授权时序**：M1-4 只准备/核验 `IMPL_GROUP`、`CUSTOMER_OWNER_GROUP` 组 ID、名单与脚本参数，**不执行授权 SQL**；**唯一首次实际授权＝规格 v3.6 R5.1 步骤 4**（0031 迁移及「无组持码」前置检查通过后，带外 SQL 直连 DB，不经 HTTP 栅栏）；`CUSTOMER_OWNER_GROUP` 授予在 R5.1 步骤 10，收尾收回在步骤 11；`0031_upgrade_assert.sql` 含初始无组持码检查，终态 assert 不含该可变状态。
3. 密码校验映射（V31 非阻断勘误后口径）：缺失或不匹配均 **HTTP 422 + 顶层 `code:"VALIDATION_FAILED"`**，`details[]` 元素严格为 `FieldError` 结构（`crates/core/src/error.rs:12-20`：`field`/`reason` 两键恒输出，`index: Option<usize>` 带 `skip_serializing_if`——仅行级错误输出整数，本错误非行级，**该键整体省略而非 `null`，响应中禁止出现 `"index":null`**；openapi `index:{type:integer}` 非 required；**禁止 `current` 等白名单外第四字段**；V32-02），稳定机器码 `reason:"required"/"incorrect"`；同一主体 `settings.confirm:<identity_code>` 60s 窗口内前 10 次失败 422，第 11 次起 **429 `RATE_LIMITED`** 并带 `Retry-After`（机器码 `locked`）。**成功校验必须清除失败计数**：现码 Argon2 通过分支已调 `clear_rate_limit(&subject,"settings.confirm")`（`crates/workflows/src/settings_admin.rs:1093-1099`），本包保持并补 AC——成功后计数归零，之后失败从第 1 次重计。审计写 `settings.confirm.denied`（result=failed，不记口令/口令长度），载荷键统一为 **`reason_code`**，闭集 `required/incorrect/locked`（可附 `retry_after_seconds`）；**现状勘误**：现码 `FieldError.reason` 是中文自由串、审计键为 `reason` 且值为 `password_required/password_mismatch/rate_limited`（`settings_admin.rs:1015-1091`），本包必须改造为上述机器码与 `reason_code` 键，不得写成「现码已是该行为」。
4. 幂等 `request_hash = HMAC_SHA256(IDEMPOTENCY_HMAC_KEY, "v1:settings-write:" + canonical_json(body_without_current_password))` 的 hex；消息包含秘密原值与 clear/操作参数，秘密字段不替换为 `<present>`；固定处理顺序：认证 → 授权（Staff+字段级权限）→ Argon2 密码校验（事务外）→ 幂等 claim → CAS 执行；`IDEMPOTENCY_TTL_SECONDS=86400`，过期判定与测试均针对真实表 `idempotency_keys.expires_at`（初版见 `migrations/0001_init.sql:995-1005` 的 `UNIQUE(scope,key)`；**`actor_identity_id bigint NOT NULL REFERENCES identities(id) ON DELETE CASCADE` 与三元唯一索引 `(scope,key,actor_identity_id)` 是 `migrations/0002_session_permission_ratelimit.sql:75-91` 新增（V31-05 勘误：不是 0025 所加，0025 未改 `idempotency_keys`）**；不存在 `idempotency_records` 表）。

### 6.4 AGENTS.md 合入时的精确替换范围（消除双指令）

1. **合入时点（V31-02 勘误，M1-0 门禁；V32/V33/SRE 配对升版）**：本节替换必须在三方对 **v1.5 + spec v3.6** 一次性签署与外部 sidecar 哈希归档完成后、**秘密编码（§1.3 所列对象/端点）开工前**的里程碑 **M1-0** 完成首次合入，不得拖到 M4；M4 仅按规格 R7.4-5 复核合入文本与本修订书 v1.5/spec v3.6 的一致性（复核面含本条所列全部替换项）。替换基线 `AGENTS.md:170` 的 R9 整行为 §2 批准文本。
2. 替换 B3 登记中 `:398` 整条「端点与审计」句段为 §6.1–§6.3 与规格 v3.4 R4 的摘要+指针；**删除**「`GET/PUT /admin/settings/miniprogram`、`GET/PUT /admin/settings/map` 作为 active 直写端点」的登记，以及「支付段审计 `notify_url` 只留 host、`wechat_mch_id` 掩码」的旧要求（由版本化审计 DTO 白名单取代：`notify_url` 为非秘密 canonical URL 可完整记录，`wechat_mch_id` 为商户标识可按白名单完整记录）。
3. `:397` readiness 句段按 §5 替换（仅 key_version 覆盖、不解密、空豁免集）。
4. **（V32-06-B 新增）局部替换 `AGENTS.md:396`（B3/S6 权限 bullet）中的废弃审计动作句**：将原文「非 Staff 组 403 并落 `permission.change.denied`」精确替换为「非 Staff 组 403 并落审计动作 **`permission.change`（`result="failed"`、`change="grant_delegation_denied"`）**」；该 bullet 中关于 `settings.manage` 登记与 Staff 双守卫的原意保留，仅改审计动作名与载荷。合入后全文件 grep 生效条款不得再有 `permission.change.denied`（废弃名只允许出现在本修订书/规格的废弃说明与 CI 守卫中）。同条可顺带澄清 `AGENTS.md:395` 一带历史迁移描述：**0031 起对 `b2b_ro` REVOKE `app_secrets` 基表 SELECT，仅保留 `app_secrets_meta` 视图授权**，避免被误读为终态仍可直查基表。
5. B3 登记末尾追加「**R9-REV-20261228-01 v1.5 修订（2026-12-28 v3.5 安全复核 H-01～H-05 勘误配对定稿，待三方重新确认）**」小节，含本文件编号、版本、§7 C1–C8 与规格 v3.6 路径指针，以及外部 sidecar/release manifest 指针与 EVID-01 编号；**小节文本不内联本 md 自身或配对 md 的哈希值，也不追加与配对文件互相引用新哈希的哈希环（V31-02 无循环规则，见 §9.3）**；`AGENTS.md` 合入提交信息可记录两份 md 的 sidecar SHA-256 与合入 Commit SHA。不得只追加指针而保留与正文冲突的旧句。

---

## 7. 唯一条件清单 C1–C8（开工/上线门禁）

> **C1–C8 是唯一一份条件清单。** 此前材料中的「L6 四条件」「D8 六条件」「R9 六条件」等提法全部废止，统一指本清单；规格、工单、AC 与验收证据不得另立平行清单。任一项未满足：不得合并/发布含秘密入库的配置中心版本，整体按 §8 回退。

- **C1 规则签署与合入（V31-02 勘误；v1.5 状态更新）**：本文件按 §1.2 经 LEO/安全/运维三方在外部签署页/PDF/电子签批准（有条件同意须先并入正文升版再确认；签字不回填本 md）；**现状：LEO/安全曾对 v3.4/v1.3「同意」，运维/SRE 对 v3.4/v1.3 有条件同意 SRE-T1～T8；条件并入的 v3.5/v1.4 经 `config-center-v35-security-check.md` 复核发现 H-01～H-05 硬错、未提交三方签署，本 v1.5 与规格 v3.6 为勘误后现行配对版，须三方对新版与新哈希重新确认（LEO/安全/运维确认，运维补签「同意」）后 C1 齐备**；现行两份 md（`config-center-spec-v3.6.md` + 本 v1.5）的 SHA-256 以外部 `config-center-v3.6-pair.sha256` sidecar/release manifest 承载，签署记录、sidecar 哈希与合入 Commit SHA 统一归档 **EVID-01**（旧 `config-center-v3.4-pair.sha256` 与 v3.4/v1.3、v3.5/v1.4 原样留存）；批准文本按 §6.4 在 **M1-0（秘密编码开工前）** 合入 `AGENTS.md`（含替换 B3 旧直写登记与 `:396` 局部句，见 §6.4）；合入 commit 登记 EVID-01。
- **C2 加密、AAD 与调试面（V32-06 更正类型名）**：AES-256-GCM + 每密文随机 12 字节 nonce；active/draft 名称与 AAD 为 §3 闭集固定映射（草稿按 `(group,field)` 查常量表）；明文不落库、不入日志/审计/错误链/Debug；架构测试（`credential_structures_never_derive_debug` 扩展词根 `private_key/api_v3_key/apiv3`、本包新增 **`PaymentLease`/`ConfigSnapshot`** 手写 Debug（旧稿 `PaymentRuntimeSnapshot` 在基线零命中，作废）、断言基线 `PaymentConfig`（`config.rs:44-66`/Debug L88-104，V33-N5 闭合行更正）与 `WechatpayConfig`（`wechat.rs:52-71`/Debug L73-87，V33-N5）脱敏 Debug 不回归、出站 HTTP 结构 `without_url()`、CI 秘密扫描）通过。
- **C3 重加密能力（SRE-T8 扩展）**：`b2b-secrets secrets rewrap` 交付并完成隔离库演练：**顺序＝先生成/部署新 active 密钥版本 N 并滚动重启全实例确认生效 → 再在 F1/秘密写静默窗口内 rewrap（默认 `--include-drafts=true`；`--include-drafts=false` 仅当 `app_secret_drafts` 为空；`--batch` 默认/上限、断点续跑幂等、退出码、`--dry-run` 仅计数）→ 双表 `key_version <> :active` 计数均为 0 且 `:active` 等于部署 active 版本 N → 抽样解密/跨实例/新写验证 → 才从 `APP_SECRETS_OLD_KEYS` 移除旧版本并滚动重启**；`wx_token_cache`/`wx_sun_code_cache` 可丢弃策略（仅此两张可 TRUNCATE，`idempotency_keys` 不可）；隔离库 rewrap 演练证据归 **EVID-14**（V31-02 校正：EVID-08 是公钥窗口，不复用）。
- **C4 备份分离与 PITR（SRE-T8 扩展）**：主密钥环/幂等 HMAC 密钥与 DB 备份、PITR、WAL 异介质、异桶、异审批；PITR runbook 按规格 v3.6 R5.2 Step 6 固定顺序：备份/WAL 与恢复点确认 → 冻结旧主库防双写 → 停应用/outbox/关单/导出 workers 并阻断支付退款外呼 → **恢复库先置 `online_pay_enabled=false` 并 bump `version`** → 补齐历史 `key_version` → `permission_groups` 恢复态核对与受控临时授权/收回 → 迁移前向 0031–0034 与 verify → **仅 `TRUNCATE wx_token_cache`/`wx_sun_code_cache`（禁 `idempotency_keys`）** → 恢复点后凭据重录 → **微信资金/退款/outbox 对账** → 固定签名向量/E15 回调/受控 0.01 元小额验证 → 运维+业务/LEO 放行签字与显式开启；完成一次演练并记录，证据归 **EVID-15**（V31-02 校正，不与 C3 共用 EVID-08）；备份基础设施（物理备份+WAL 归档/托管 PITR）属运维上线门禁项（规格 v3.6 R9.1-6、R3.9-10）。
- **C5 数据库角色最小授权与 CI 断言**：
  1. `b2b_ro` 对 `app_secrets`、`app_secret_drafts`、`wx_token_cache`、`wechat_user_bindings`、`wechat_platform_keys` **无任何特权**（0031 先 `REVOKE ALL ... FROM b2b_ro`，后续新表在各自迁移内 `REVOKE ALL ... FROM PUBLIC,b2b_app,b2b_ro` 后按规格 v3.6 R2.5 精确 GRANT）；
  2. `app_secrets_meta` 为普通视图（**不设 `security_invoker`**，即默认 security definer 语义），仅暴露 `name/key_version/updated_at`，REVOKE ALL 后仅 `GRANT SELECT TO b2b_ro,b2b_app`；
  3. **0025 与 0031 断言处置（Z-03 唯一方案；V32-03-C 修正；SRE-T2 重写）**：① 更新 `migrations/verify/0025_admin_settings_and_secrets_assert.sql` 为终态新不变量：原 `has_table_privilege('b2b_ro','app_secrets','SELECT')` 期望由 true 改为 **false**，新增 `app_secrets_meta` 三列可查、基表 SELECT/INSERT/UPDATE/DELETE 逐项 false；`has_table_privilege` 第三参不接受 `'SELECT/INSERT/DELETE'` 斜杠串（逐项调用 AND 连接或合法逗号串）；② **`0031_settings_credentials_closure_assert.sql`（终态）的 6 名闭集断言必须对唯一一行 `pg_constraint`（`conrelid='app_secrets'::regclass AND conname='app_secrets_name_check'`）取 `pg_get_constraintdef(oid)`，用 `regexp_matches(def, '''([^'']+)''', 'g')` 提取全部字面量并排序，与期望 6 名闭集精确相等（DO 块，失配/缺约束 `RAISE EXCEPTION`）；禁止写 `count(*)=6`（单行约束恒假），禁止只做逐名 `LIKE` 而不排除第 7 个名称**；③ **「无任何组持 `settings.credentials.manage`」是可变态，禁止放入可重跑的终态 assert**（与 P1 授权/R5.2 重跑 verify 冲突）：该检查只保留在 `0031_upgrade_assert.sql`（CI 升级 job 版本 31、未授权时执行）与首次授权前置检查（规格 R1.3-2/R5.1 步骤 4）；④ CI 终态固定 verify 列表已到 **`.github/workflows/ci.yml:319`（0030 assert）**，0025 assert 继续执行，`0031_settings_credentials_closure_assert.sql`、`0032/0033/0034` 终态 assert 在该行后按序追加；**`migrations/verify/0003_catalog_pricing_assert.sql` 原样不改，在 DB 34 上须全绿（T4a/T4b/T4c＝00000/23505/23514，SRE-T1）**；
  4. **保留** `migrations/verify/0025_upgrade_assert.sql` 的 0025 阶段历史语义不变；CI 升级路径 job **并非只有 1..25 阶段**：现码已有 0026 段（版本串 `ci.yml:1119`、`0026_upgrade_assert.sql` L1120）、0028 段（版本串 L1198、`0027_future_upgrade_assert.sql` L1200）、0030 段（`grep '执行 [30]'` L1322、版本串 L1326、`0030_upgrade_assert.sql` L1327、`0029_future_upgrade_assert.sql` L1328、**L1329-1332 二次幂等段**：L1329 注释、L1330 再跑 `b2b-migrate`、L1332 `grep -q '执行 []'`）；**0031–0034 新阶段一律在 `ci.yml:1332` 之后追加**（写 L1328 会切断 L1329-1332 二次幂等段），**每阶段固定模板（SRE-T2 修正）**：① 累积目录 `/tmp/migrations-00NN-real`（复制 `migrations/0001_*.sql`～`00NN_*.sql`，`MIGRATIONS_DIR=/tmp/migrations-00NN-real`，在同一 `UPGRADE_URL` 前序阶段库上只应用第 NN 个迁移；不得复用 `migrations-0030-real` 或只放单文件）→ ② **非补零迁移号断言** `grep '执行 \[31\]'`（0032～0034 类推）→ ③ **完整版本串**：`schema_migrations.version` 逗号串恰为展开写全所有整数的 `'1,2,3,...,31'`（与 `ci.yml:1326` 0030 段同格式，禁止 `1..NN` 简写）→ ④ 执行本版本四位阶段断言 `migrations/verify/0031_upgrade_assert.sql`～`0034_upgrade_assert.sql`（`0031_upgrade_assert.sql` 含初始无组持码检查）→ ⑤ 二次幂等再跑并 `grep '执行 []'`；仓库实际 future 文件仅 `0027_future_upgrade_assert.sql`/`0028_future_upgrade_assert.sql`/`0029_future_upgrade_assert.sql`，**不存在 `0030_future_upgrade_assert.sql`，禁止默认引用 `(NN-1)_future_upgrade_assert.sql`**；**迁移器真实边界（SRE-T2）**：`migrate.rs:192-210` 为「文件内 `BEGIN..COMMIT` 后另发台账 INSERT」、无 advisory lock（`:27-28`），**不是单迁移单事务**；本包不改执行器，生产迁移采用**单执行者部署锁**、异常中断先只读核对对象与 `schema_migrations` 再处置，禁止盲目重跑非幂等 DDL（规格 v3.6 R2 序言/R5.1 步骤 3）；
  5. 0031–0034 各自的 `verify/00xx_*_assert.sql`（终态）与四位 `00xx_upgrade_assert.sql`（阶段）齐备并入 CI（`0031_upgrade_assert.sql` 含初始无组持码检查，终态不含）；CI 增加授权变异测试（删一条 REVOKE/GRANT 或临时加回 SELECT 后断言必须失败）；0033 须有「旧式省略 `scene_key` 的 INSERT → 00000、0003 终态 assert 在 DB34 全绿」回归（SRE-T1）；
  6. **负向 SQL 证据与角色资格（SRE-T2 重写）**：负向 SQL 证据仅允许在**超级用户**或**显式被 `GRANT b2b_ro TO <核验角色>` 的受控核验角色**会话内 `SET LOCAL ROLE b2b_ro`（`SET ROLE` 本身必须成功并作为独立前置断言；失败即测试基础设施错误，不得计为撤权生效）执行目标语句，只捕获目标 SQL 的 **SQLSTATE 42501/42703**；基线 `b2b_migrator` 为 NOINHERIT、仅授 `b2b_app`、未被授 `b2b_ro`（`deploy/postgres/10_bootstrap_roles.sh:43-45`），不得假设属主/迁移角色天然可 `SET ROLE b2b_ro`；生产 verify 由 `b2b_migrator`/属主/DBA 执行，`b2b_login` 不用于 DBA ACL 测试。**证据归属**：**EVID-02** = 0031–0034 终态/阶段 assert + CI 授权变异测试的运行与失败证据；**EVID-03** = 真实 `SET ROLE b2b_ro` 攻击输出（42501/42703 逐条、0 行），**不含授权变异测试证据**；P1 临时授权工单与收尾事务证据归 **EVID-13①**。另注意 **`b2b_ro` 对 `salesperson_invites` 已有基线 SELECT（`migrations/0003_customer_catalog_pricing.sql:194-198`（GRANT SELECT 起 L194、`TO b2b_ro;` 在 L198）），攻击脚本不得对其 SELECT 预期 42501（V32-03-B）**。
  7. **CI 环境与生产判定（V31-07 + V32-05-D 勘误）**：b3/CI 中所有走 `Config::from_env()` 的步骤必须注入 `APP_ENV: "development"`（现码 `crates/app/src/config.rs:150-159` 仅接受 `production|prod`、`development|dev` 与缺省，`"test"` 会使启动/测试立即返回 `ConfigError::Invalid("APP_ENV")`；禁止 `APP_ENV: "test"`/`APP_ENV=test`）；能力位与 attestation 的环境判定**统一调用 `Environment::is_production()` 方法（`config.rs:24-29`），接收者不限**——`config.environment`（`server.rs:69`）、`state.environment`（`health.rs:40`、`customer.rs:155`）、局部 `environment`/`self.environment` 均合法；**AC-CI-01② 用接收者无关的负向 grep**：禁声明/调用自由函数 `config::is_production(`/`crates::app::config::is_production(`（不存在该函数，Cargo crate 名为 `b2b_app`），禁把 `APP_ENV` 与 `"production"`/`"prod"` 字面量直接 `==`/`!=`；旧稿写死匹配 `config.environment.is_production()` 的正向 grep 会误伤 `state.environment.is_production()`，作废；AC-CI-01 同时断言 `APP_ENV` 值为合法非生产值。
- **C6 字段校验与类型（含 V31-05/V31-06 DDL 事实；V32-01 两表 `updated_by` 分开）**：私钥拒加密 PEM/EC、RSA≥2048；平台公钥仅 SPKI RSA≥2048；APIv3 与 AppSecret 均为 `^[\x21-\x7e]{32}$`；**0033 `scene_key`（SRE-T1）**：非空 + 具名 CHECK（22 字符正则）+ 唯一索引，同时列 `DEFAULT` 与回填同一 22 字符 base64url 公式（旧代码省略 `scene_key` 的 INSERT 仍 00000 成功、0003 终态断言原样通过；新代码邀请创建恒写 `token+scene_key` 且 23505 有界重试 ≤3）；**两张表的 `updated_by` 不得写成统一口径（V32-01 硬更正）**：① **`app_secrets.updated_by` 沿用基线 `migrations/0025_admin_settings_and_secrets.sql:85`：`bigint REFERENCES users(id) ON DELETE SET NULL`——可空、带 `ON DELETE SET NULL`**（系统/迁移写入为空、用户删除后由 PG 置空；v1.1 修订书 C6 误改为 NOT NULL 无 SET NULL，作废；规格 v3.4 R2.1.1 正确沿用 0025:85 可空口径）；② **仅 `app_secret_drafts.updated_by`（0032 新增表；V33-05 更正旧稿误写「0031 新表」）为 `bigint NOT NULL REFERENCES users(id)` 且不带 `ON DELETE SET NULL`**（草稿必有编辑人；用户退出走身份停用与审计留存，不删除被引用 users 行）；禁止写审计 actor 字符串；平台公钥表 `wechat_platform_keys` DDL 以规格 v3.4 R2.2.4 为唯一合规来源：**删除冗余 `serial text NOT NULL UNIQUE` 列**（`key_id text PRIMARY KEY` 唯一承载微信平台序列号 `Wechatpay-Serial`，运行时查找列与之一致）、`retired_after timestamptz NOT NULL DEFAULT '9999-12-31 23:59:59+00'` 有限哨兵（常量 `RETIRED_AFTER_FAR_FUTURE`；禁止 `'infinity'`，`chrono::DateTime<Utc>`/sqlx 无法解码）、`ck_wpk_window` 放宽为 `CHECK (status='retired' OR emergency_retired = true OR retired_after >= not_before)`，允许紧急退役时 `retired_after < not_before`（空窗口区间不满足 `not_before <= ts < retired_after`，自然不验签，安全更严格）；所有校验在端点/用例层强制执行并有负向测试（含 31/33 字符、空格、控制字符、错误 PEM 类型、哨兵默认值、紧急倒置行可插入）。
- **C7 审计、幂等与旧端点收口（V31-03 真实 body + V32-04/06 勘误）**：版本化审计 DTO 白名单与写入/读取双脱敏上线（动作闭集与载荷 schema 以规格 v3.4 R3.6 为准，含唯一的临时授权收尾/委派拒绝动作 `permission.change`（`result="failed"`、`change="grant_delegation_denied"` 取代废弃动作名 `permission.change.denied`，V32-06-B）；载荷原因键统一 **`reason_code`** 机器码闭集（SRE-T5：E2-V/C7 422 的 `details` 每项仅 `{field,reason}` 两键，`{field:"confirm",reason:"required"}`、`{field:"reason_code",reason:"invalid"}`，不得三键/带 `index`；SRE-T6（v1.5 按 H-02 更正）：`PAYMENT_OUTBOUND_BREAKER=on`（独立 env，闭集 `on/off`，默认 `off`）出站熔断拒绝码 422 `PAYMENT_CAPABILITY_NOT_READY`；`PAYMENT_GATEWAY=disabled` 的 `DisabledGateway` 是另一开关（回调 401/查单假 Pending/prepay 与退款 422 `AppError::PaymentChannelDisabled`），不得当熔断），如密码确认 `required/incorrect/locked`、门禁 `config_incomplete/customer_disabled/openid_not_bound`、旧入口 `group_mismatch/query_group_present/body_group_payment/nested_payment_key/secret_clear_name` 等，禁止自由中文 reason；**单请求只记一个主 `reason_code`，多原因按规格 R3.6.2 优先级取主码、其余入 `rejected_fields`（NB-05）；`reason_code` 仅存在于审计载荷，HTTP 410 响应无顶层 `reason_code`，`details[].reason` 固定为 `payment_fields_require_draft_publish_flow`，二者不得混用（V32-06-D）；**AC-LEGACY-07/08/09 行文中的 `reason_code="body_group_payment"`/`"nested_payment_key"`/`"secret_clear_name"` 均指 Staff 已认证时写入的审计载荷（动作 `settings.legacy_write.denied`），不是 HTTP 响应字段（V33-05 前缀收敛，与 AC-LEGACY-03 一致）**）；幂等为独立 HMAC 密钥 + 固定 TTL 86400s + `expires_at` 判定，claim 必须写 `actor_identity_id = 当前 Staff session.session.identity_id`（NOT NULL 列，漏列直插会撞 SQLSTATE 23502）；旧端点按 §6.1 方案 A 收口：`/miniprogram`、`/map` **仅 PUT 410（route 中间件最前置、未认证也 410，V32-04-D）、GET 保留只读掩码**；`/shop` GET 保留只读，PUT 在 JSON 解析成功后按真实嵌套 body 的 `body.group`/`query.group` 双查、`body.values` 支付键（含所有 `wechatpay_` 前缀）、`body.clear` 秘密名三项 OR 检查裁决（坏 JSON 走基线 400；AC-LEGACY-03/04/07/08/09），太阳码预览仅经 E5 唯一端点 `/api/v1/admin/settings/miniprogram/test`（`checks:["sun_code_preview"]`，密码+`confirm`+`Idempotency-Key` 齐备，无第二路径，V32-04-C）；滚动 F1/回滚 F2 写栅栏与回滚顺序以**规格 v3.4 R5.1 唯一顺序**为准（先置 F1 栅栏再迁移；R7.4-2 逐字一致；**V33-03：栅栏 on 时配置写先验 503，E0 匿名 410 断言在步骤 7 栅栏 off 之后**）并按 R5.2 验证；无审计导出虚构端点。
- **C8 状态机、门禁与攻击面关闭（含 V31-04/V31-07 勘误）**：草稿不激活、测草稿、显式发布；全局单调 `config_version` CAS 与多副本自动收敛（每消费者 ≤5s 版本校验 + 后台 5s 轮询 + 本地提交触发，单调替换，SLA ≤15s，`config_snapshot_version`/`config_snapshot_lag_seconds` 指标；SRE-T5）。**SRE-T5/T6 冻结**：E2-V body 闭集恰四键（`Idempotency-Key` 仅头）；E2-P/E2-V 均按 `revision_no=max+1` 插完整非密 payload 并使 `active_revision` 指向新行（E2-P 不再写 `active_revision=draft_revision`）；`ConfigSnapshot.gateway_disabled` 由独立 `PAYMENT_OUTBOUND_BREAKER=on`（闭集 `on/off`，默认 `off`）驱动、为进程级最高优先出站熔断（DB/env 两模式，拒新 prepay/新渠道退款发起 422 `PAYMENT_CAPABILITY_NOT_READY`、保留 E15 验签入账与 E14/退款查询对账，真实 `WechatpayClient` 仍装配；`PAYMENT_GATEWAY` 保持基线三值且生产固定显式 `wechat`，基线 `DisabledGateway` 副作用按规格 R3.2.2-6 披露）；F1/F2 唯——网关原子 reload + 应用滚动重启生效、逐实例核验、无热加载，旧镜像阶段仅网关可执行。**状态机互斥唯一口径**：`draft_revision/draft_dirty` 只在 `settings_group_state` 一处真源（`settings_drafts` 不并存这两列）；E2-P 仅当本次发布 groups **包含 `payment`** 时才允许改 `payment_source_mode='db'` 与 `online_pay_enabled` 等支付投影列，发布 `miniprogram/map/sun_code` 绝不触碰支付列；payment 组的 `unchanged` 判据必须纳入 `payment_source_mode`（E2-V 回切 env 后，同一 payment 草稿必须能重新发布回 db，不得误判 `unchanged:true`）；E2-V 同事务同步 payment 草稿的 `online_pay_enabled=false` 与脏标记；E2-X 回置 `settings_drafts.payload` 只允许拷贝非密白名单键，**禁止把含秘密引用对象 `{name,key_version,fingerprint,masked_tail}` 的 revision payload 整份回置**；客户档案停用统一返回独立码 **`CUSTOMER_DISABLED`**（`customers.status='disabled'`），与登录身份层 `IDENTITY_DISABLED`、待审核/驳回 `CUSTOMER_NOT_APPROVED` 分开。生产开启在线支付的后端硬门禁只校验**提交后 active** 凭据与 V4-A 能力位（草稿不得为 active 背书）。**V4-A 登录顺序唯一可执行口径（V31-07 冻结、V32-05 消除循环依赖）**：先在数据库事务外调 `code2Session` 取得 openid/unionid（失败零事务返回 401 `AUTH_MINI_CODE_INVALID`）→ 再开事务按返回的 openid 取 `pg_advisory_xact_lock` → **锁内第 0 步纯计算占位 openid `P=concat('wx:',:app_id,':',encode(digest(concat(:app_id,':',:openid),'sha256'),'hex'))`（不使用未定义的 `:derived_user_id`）→ **第一步以 `SELECT b.user_id, b.identity_id, i.status AS identity_status FROM wechat_user_bindings b JOIN identities i ON i.id = b.identity_id WHERE b.app_id=:app_id AND b.openid=:openid` 查绑定（V33-01：绑定表无 `status` 列，状态只取自 `i.status`；禁止无 JOIN 的 `SELECT ... status FROM wechat_user_bindings`——必报 42703）** → 第二步未命中按 `users.openid=:P` 查可空 `user_id` → 第三步 `user_id` 非空才查 `identities(user_id,'customer')`（SQL 内不过滤 status）**：active 放行、disabled 回滚后 403 `IDENTITY_DISABLED`（含「绑定行存在且有效、但所链 identity 为 disabled」子例 ①b）；绑定/users/identity 三者皆无才按 users→identities→bindings 最小 INSERT；**users 已存在时复用 `user_id` 只补 identity/binding，禁止重复 INSERT users**（避免撞 `users_openid_key`）；禁止先拼含尚不存在 openid 的锁键，也禁止在分支判定前先建 users 行 → 提交后签发 `active_identity_id` 正确的会话。**23505 必须按约束名分流**（先 rollback、新事务重查、总尝试 ≤3）：`wechat_user_bindings_app_id_openid_key`（写全 PG 默认约束名，V33-01；源自 R2.4 内联 `UNIQUE(app_id,openid)`）→按 (app_id,openid) 以第一步同一 `b JOIN identities i` 语句重查绑定与 `i.status`；`users_openid_key`→按 P 重查 users 再幂等补齐；`identities_user_id_kind_key`→按 (user_id,'customer') 重查；其他约束/非 23505 不重试（规格 v3.4 R3.8.1 步骤 6–8、AC-RB06-04/05）。**phone-only（空 body 或仅 `{phone}`）在生产与非生产（含 test-support 桩开启）所有环境一律 403 `AUTH_MINI_PHONE_LOGIN_DISABLED`**，非生产仅 `test:` 前缀 code 走桩。RB-01～RB-07、Z-02～Z-08、V31-02～07、V32-01～06、V33-01～05 的负向 AC（每条绑定唯一 HTTP 状态/错误码/SQLSTATE）与 **EVID-01～15** 全部归档；首版禁止线上交易发生后跨 mchid/effective_appid 热切换，初始化绑定后的 query/refund/回调统一使用当前同身份快照 lease（规格 v3.4 R3.3，不存在按单历史密钥路由；运行时租约类型为 `PaymentLease`，无 `PaymentRuntimeSnapshot` 类型）。

## 8. 未批准或条件不满足时的整体回退（0400 只读挂载方案）

### 8.1 性质

若 C1 未完成或 C2–C8 任一在交付窗口结束时无法满足，配置中心支付凭据/秘密部分**整体替换为 0400 只读挂载方案**。这是**规格整体替换**，不是运行时开关或临时降级；**`PAYMENT_OUTBOUND_BREAKER=on`**（独立 env，闭集 `on/off`，默认 `off`；SRE-T6 / v1.5 按 H-02 更正）是止血熔断（出站熔断语义＝拒新在线支付/新渠道退款发起 422 `PAYMENT_CAPABILITY_NOT_READY`，保留回调验签与查单对账；`PAYMENT_GATEWAY` 固定 `wechat`）；`PAYMENT_GATEWAY=disabled` 属基线 `DisabledGateway` 完整禁用（回调 401、查单假 Pending、prepay/退款 422 `AppError::PaymentChannelDisabled`），须披露副作用；二者均不是合规豁免。

### 8.2 凭据来源与文件能力

1. 商户私钥/证书/APIv3/AppSecret/高德密钥回到部署侧 env 与受控文件挂载：文件权限 **0400**、属主为运行账号、路径由部署约定固定（**不接受任何请求参数指定路径**）。
2. 现码秘密读取仅支持 env/DB；0400 方案需要的「启动期只读文件 provider」（固定目录、0400/属主/非目录检查、启动失败 fail-closed、不提供 reload 写接口）属于该兜底方案的必做开发项，不得在规格中假设「挂载即生效」。

### 8.3 后台形态

后台仅展示掩码/指纹/状态与连通性报告（只读），**不提供**秘密写入、草稿/发布、热更新与 E2-D/E2-P/E2-X/E2-R/E2-V 的写能力；旧入口按 §6.1 收口：`/miniprogram`、`/map` 的 **PUT 一律 410（未认证也 410）**；`/shop` 的 **PUT 仅支付特征（payment 组/支付键/秘密 clear）410**，`shop/trade` 非密写入是否保留由 §8.5 书面确认（确认前沿用现码非密白名单）；三者的 **GET 均保留为只读掩码视图**，不是「全方法 410」。公钥紧急轮换不设端点豁免：F1 期间由运维临时切 `SETTINGS_WRITE_FENCE=off` 滚动生效后走 E2-P、完成恢复（规格 v3.4 R5.3，NB-07）。

### 8.4 数据与迁移

依赖入库秘密的章节（规格 v3.6 R2.1 中 `app_secrets` 扩名/授权、R2.2 密文草稿表与平台公钥表写路径、R2.3 令牌缓存、R2.4 绑定表是否同窗口）标记不实现或仅保留非密部分；迁移拆分以「非密对象可独立前向」为原则，具体保留/延期清单由安全在 §8.5 书面确认。

### 8.5 触发 0400 时必须先由 LEO/安全书面拍板的范围项（条件性前置）

1. 非密太阳码参数与 scene 解析是否同窗口交付；
2. `shop/trade` 旧写入与高德非密/文件 provider 的保留范围；
3. V4-A 登录与在线支付是否同窗口交付（若否则生产 `online_pay_enabled` 保持 false，支付走既有 COD/线下路径）；
4. 0031–0034 各迁移文件中对象的保留/延期/合并方式（安全确认）。
以上未形成书面结论前，不得开工 0400 版本；结论以**另行编号的 0400 专版**发布并重新走签署（版本号碰撞勘误：**v3.2/v3.3/v3.4/v3.6/v3.6 依次为各勘误/条件并入配对版的历史号与现行号，0400 专版不得再称这些版本号**，应使用独立号段如规格 `v4.0`（或 `0400-spec-v1`）、修订书另立对应专版号，避免与本配对版互斥）。

---

## 9. 签署、哈希与归档

### 9.1 三方批准签字栏（C1 唯一生效签署）

| 批准角色 | 姓名（正楷） | 决定（同意 / 不同意 / 有条件同意） | 条件内容与并入版本号（有条件同意时填写） | 签字 | 日期 |
| --- | --- | --- | --- | --- | --- |
| LEO（产品/交付负责人） |  |  |  |  |  |
| 安全评审负责人 |  |  |  |  |  |
| 运维/SRE 负责人 |  |  |  |  |  |

> 三方均「同意」（含条件已并入 v1.x 并经三方再确认）且外部 sidecar 哈希归档后生效。任一「有条件同意」在条件并入升版并重新确认前按未批准处理（§1.2-2）。
>
> **流转状态（2026-12-28，外部记录，不改本表空栏）**：LEO 与安全评审负责人曾对 v3.4/v1.3「同意」（`EVID-01-signoff.md`）；运维/SRE 负责人对 v3.4/v1.3「有条件同意」（`EVID-01-ops-signoff.md`），条件 SRE-T1～T8 先并入 v3.5/v1.4，但该版经 `config-center-v35-security-check.md` 复核出 H-01～H-05 硬错、未提交三方签署；条件已按勘误后口径并入 **v1.5 与规格 v3.6**（规格 R0.9/R10.9）；**待 LEO/安全/运维三方对 v1.5/v3.6 与新 sidecar `config-center-v3.6-pair.sha256` 重新确认（运维补签「同意」，LEO/安全书面回复或重签）**，外部签署页归档于 EVID-01。
>
> **V31-02 无循环签署注记**：三方签字在外部签署页/PDF/电子签完成，本表空栏仅作流转记录；**禁止把签字、决定、签字图片或任何哈希值回填本 md**——回填即改变被摘要字节，原 sidecar 哈希立即失效，必须升版 v1.x 并重新签署（见 §9.3）。

### 9.2 知会签收栏（不阻断 C1）

| 知会角色 | 姓名（正楷） | 签收（已知悉，不代表批准） | 日期 |
| --- | --- | --- | --- |
| 后端负责人 |  |  |  |
| 设计/规格负责人 |  |  |  |

### 9.3 哈希计算与校验约定

1. **被摘要对象不含哈希与签字（无循环唯一口径，取代 v1.0 的占位行算法与自比对选项）**：本 `.md` 定稿正文（含头部表）不出现自身或配对文件的 SHA-256 值，也不嵌入签字值/签字图片；因此不存在「清空 `归档哈希：` 占位行再算」的规范化分支（头部表已无该回填行），也**禁止对已填入哈希的最终文件再跑 `sha256sum` 自比对**（哈希自引用固定点在密码学上不可实现），禁止两份配对文件互相写入对方新哈希形成循环依赖。
2. **sidecar 生成与校验**（定稿后由安全负责人执行；sidecar/manifest 是外部产物，其内容不回写本 md）：

   ```bash
   sha256sum AGENTS-R9-revision-v1.5.md config-center-spec-v3.6.md > config-center-v3.6-pair.sha256
   sha256sum -c config-center-v3.6-pair.sha256
   ```

   也可分别生成 `AGENTS-R9-revision-v1.5.md.sha256` 与 `config-center-spec-v3.6.md.sha256`，或在同一 release manifest 中登记两文件哈希。
3. **归档物与证据**：签署版 PDF/截图或电子签记录、两份 `.md` 定稿、上述 `config-center-v3.6-pair.sha256` sidecar 或 release manifest、`AGENTS.md` 合入提交链接/Commit SHA，统一登记 **EVID-01**；`AGENTS.md` 合入提交信息可记录两文件 sidecar SHA-256 与 EVID-01 编号。配对关系由文件名版本对应（**修订书 v1.5 ↔ 规格 v3.6**）与同一 manifest/EVID-01 承载，不靠正文互引哈希。
4. **升版触发**：定稿后任一字节变化（含回填哈希、补签字、勘误再版）都使原 sidecar 校验失败，必须按 §1.2-2 升版为 v1.x/v3.x 并重新三方确认与签署；旧版 sidecar 随旧版文档归档留存，不得覆盖或原地改写（v3.4/v1.3 与其 `config-center-v3.4-pair.sha256`、v3.5/v1.4 及其未签署字节均按此留存；v3.4/v1.3 为「LEO/安全同意、运维有条件同意未并入→不生效」，v3.5/v1.4 因 H-01～H-05 硬错未提交签署）。

---

## 附：修订记录

| 版本 | 日期 | 变更 | 状态 |
| --- | --- | --- | --- |
| v0.9 | 2026-12-28 | 草案（`AGENTS-R9-revision-draft.md`） | 已被 v1.0 取代，不得引用 |
| v1.0 | 2026-12-28 | 按 Z-01～Z-08 与拍板口径合并重写：三方批准生效规则；草稿闭集穷举为 5 个 `(group,field)` 并纳入 `map` 组；C5 固定为更新 0025 终态断言、保留 upgrade 断言；§6.1 方案 A 冻结（`/miniprogram`、`/map` 410；`/shop` 保留 shop/trade、支付组 410）；readiness 空豁免集；rewrap 默认含草稿；哈希绑定与 0400 兜底范围 | **未签署；依次被 v1.1、v1.2 取代，不得再作为生效文本引用** |
| v1.1 | 2026-12-28 | 按 V31-02～07 与非阻断项对 v1.0 合并重写（不叠加旧段）：哈希改外部 `.sha256` sidecar/release manifest 的无循环绑定、`AGENTS.md` 合入固定到 M1-0（秘密编码开工前）、EVID 重排为 01～15（C1→EVID-01、C3→EVID-14、C4→EVID-15、C5 攻击/assert→EVID-03/02、C8→EVID-01～15）；§6.1 旧入口按真实嵌套 body（`body.group`/`body.values`/`body.clear` 与 `query.group` 双查）三项 OR 判据重写并对接 AC-LEGACY-03/04/07/08/09，统一「GET 保留只读、PUT 410」；§3.2 保留字 `"group"` 加双引号、~~`updated_by` 统一 NOT NULL 无 `ON DELETE SET NULL`~~（V32-01 更正：仅草稿表如此，`app_secrets` 保持可空 SET NULL）、`actor_identity_id` 来源更正为 0002:75-91；公钥 DDL 有限哨兵 `9999-12-31`、删 `serial` 冗余列、放宽 `ck_wpk_window`；状态机唯一真源与 `CUSTOMER_DISABLED`；登录事务外 `code2Session` 顺序；CI `APP_ENV=development` 与 `config.environment.is_production()`；密码成功 `clear_rate_limit` 清计数、审计 `reason_code` 机器码、FieldError 三字段 | **未签署；已被 v1.2（V32 残留勘误配对版）取代，仅作历史追溯，不得再作为生效文本引用** |
| v1.2 | 2026-12-28 | 按 `config-center-v32-security-review.md` V32-01～06 + NB-01～15 对 v1.1 合并重写（不叠加旧段），与 `config-center-spec-v3.3.md` 配对：**V32-01** 两表 `updated_by` 拆分（`app_secrets` 沿用 0025:85 可空 + `ON DELETE SET NULL`，仅 `app_secret_drafts` NOT NULL）；**V32-02** FieldError 实际序列化（非行级省略 `index`、禁 `index:null`）与信封新增可选顶层 `current_draft_revision`/`current_version`（同 PR 改 error.rs/openapi）；**V32-03** scene CHECK 合法 22 字符、`b2b_ro` 对 `salesperson_invites` 已有 SELECT、`has_table_privilege` 逐项、CI 升级段 1..30+future assert 事实；**V32-04** R5.1 先栅栏后迁移唯一顺序、E5 唯一 `/miniprogram/test` 路径+密码/幂等、AC-CI-01③ 归 M3、E0-1/2 未认证也 410；**V32-05** 登录三步反查消除 `:derived_user_id` 循环、23505 按三约束名分流、phone-only 全环境 403 `AUTH_MINI_PHONE_LOGIN_DISABLED`、生产判定接收者无关负向 grep；**V32-06** `PaymentLease`/`Clock::now()` 类型更正、§4 第 3–5 项引用、EVID-02/03 归属统一、新增 `AGENTS.md:396` 的 `permission.change.denied`→`permission.change` 替换、E0-3 坏 JSON 400 与响应 `reason_code` 收敛、`routes/settings.rs:33-41` 行号；并落实 NB-01～15（clear 闭集、c1–c5、公钥轮换、九表闭集、advisory 锁符号扩展、权限缓存、P11 证据等）；§9.3 命令改 `config-center-v3.3-pair.sha256` | **未签署；已被 v1.3（V33 定向核验勘误配对版）取代，仅作历史追溯，不得再作为生效文本引用（V31-01 签字前置仍未完成）** |
| v1.3 | 2026-12-28 | 按 `config-center-v33-targeted-verification.md` V33-01～05 与非阻断事实更正对 v1.2 合并重写（不叠加旧段），与 `config-center-spec-v3.4.md` 配对：**V33-01** 登录首查改为 `wechat_user_bindings b JOIN identities i ON i.id=b.identity_id` 取 `i.status`（绑定表无 `status` 列，旧写 `SELECT ... status FROM wechat_user_bindings` 必报 42703）、约束名写全 `wechat_user_bindings_app_id_openid_key`、AC-RB06-04 补「绑定有效但身份 disabled」①b 子例；**V33-02** bump 后 stale 会话首请求更正为 **401 `AUTH_REQUIRED`**（`identity.rs:635-644` stale→`AuthRequired`、基线单测 `:1482-1485`、`core/error.rs:338,399`；403 仅限身份停用）；**V33-03** 栅栏 on 期间配置写先验 503、E0 匿名 410 移到步骤 7 栅栏 off 之后（R5.1 步骤 6/7、R7.4-2、§6.1 注记）；**V33-04** CI 插入点改 `ci.yml:1332` 之后（不得切断 L1329-1332 二次幂等段）、删默认 `(NN-1)_future_upgrade_assert.sql` 引用与不存在的 `0030_future_upgrade_assert.sql`（实际仅 0027/0028/0029）；**V33-05** AC-LEGACY-07/08/09 `reason_code` 加「审计（Staff 已认证时）」前缀与响应形状分离、`details[].reason` 固定单串、R1.4 补纯 group/query 定位条目、C6 `app_secret_drafts` 更正为 **0032 新增表**；非阻断：L1273 Staff 主体、旧「R5.1-6」改 R5.1 第 8 步、`L525→L535`、ErrorBody `error.rs:29-42`、Clock trait `clock.rs:10-12`、0003 GRANT `194-198`、PaymentConfig `config.rs:44-66`/WechatpayConfig `wechat.rs:52-71`、删不存在的「§8 契约同步句」引用与 C5-3 无据「/恒假」；并首次以 `/tmp/factcheck_v34.py` 对仓库事实做脚本化校验（迁移列/约束名/verify 文件/ci 锚点/stale 映射/Clock 行号）；§9.3 命令改 `config-center-v3.4-pair.sha256` | **仅 LEO 与安全评审负责人 2026-12-28「同意」、运维/SRE「有条件同意（SRE-T1～T8）」未并入前按未批准处理、C1 未齐备；已被 v1.4（SRE-T1～T8 有条件同意并入配对版）取代，仅作历史追溯，不得再作为生效文本引用** |
| v1.4 | 2026-12-28 | 按运维/SRE 有条件同意 `EVID-01-ops-signoff.md` 的 **SRE-T1～SRE-T8** 对 v1.3 合并重写（不叠加旧段），与 `config-center-spec-v3.5.md` 配对：**T1** 0033 `scene_key` 列 `DEFAULT` 同公式 + 保留 NOT NULL/具名 CHECK/唯一索引、不回改 0003（旧式 INSERT 仍 00000、0003 终态断言原样绿）、新代码恒写 `token+scene_key` 并 23505 有界重试、`lock_timeout='3s'`；**T2** 0031 终态改 `pg_get_constraintdef` 6 名闭集 DO 块（删恒假 `count(*)=6`）、「无组持码」移入 `0031_upgrade_assert.sql`/授权前置检查，P1 首次授权唯一定位 R5.1 步骤 4（M1-4 只准备）、CI 累积目录/非补零 `\[31\]`/展开版本串/四位断言/二次幂等、verify 角色与 `SET ROLE` 资格、迁移器真实边界（非单迁移单事务；单执行者部署锁）；**T3** readiness 保持 `Readiness` 信封、检查项 `database`/`schema`/`secrets`/`fence`、`max(version)>=EXPECTED`（无 `dirty`）、两版本字段仅告警日志/计数指标、`fence` 恒 up；**T4** `PUBLIC_BASE_URL`/回调 URL 正则初筛 + 解析器 canonical origin（去根 `/`、默认端口归一、拒 userinfo/query/fragment、标签校验）、`/metrics` 三层（直连 app 8080=404/公网与 Nginx=非 2xx 允许 403/内网 9090=200）、CSP/HSTS/nosniff/HTTPS 跳转网关责任、`TRUSTED_PROXY_HOPS` 拓扑/CIDR/逐跳算法/`ConnectInfo`（`server.rs:119`）/防绕过；**T5** R5.2 Step 0 只读预检前移、F2 排空在途、E2-V body 闭集四键与 `revision_no`/`active_revision`/完整非密 payload/草稿同步、409/超时/5xx 停止条件与 break-glass、F2=off 收尾与旧镜像 PUT 提示、跨副本 ≤15s 自动收敛、栅栏唯一机制（网关原子 reload + 应用滚动重启、旧镜像仅网关、逐实例核验）；**T6** `PAYMENT_GATEWAY=disabled` DB 模式最高优先、`ConfigSnapshot.gateway_disabled`、422 `PAYMENT_CAPABILITY_NOT_READY` 出站熔断（保留回调/对账）与基线 `DisabledGateway` 副作用披露；**T7** D10 改引 R9.1-4、P10 前移至 R5.1 之前、P11 恢复真实商户 0.01 元、R5.1 增步骤 9 受控开启/失败回关与步骤 10 `CUSTOMER_OWNER_GROUP` 授予（M1-4 与步骤 4 时序对齐）；**T8** rewrap 硬顺序（先全实例切新 active 环再重加密）、工具契约、PITR 固定顺序（先关 `online_pay_enabled` 并 bump、隔离旧库、仅截断两缓存不碰 `idempotency_keys`、微信资金/退款/outbox 对账）、Prometheus/Alertmanager 与备份基础设施列为上线门禁（不扩编码）；§9.3 命令改 `config-center-v3.5-pair.sha256` | **未签署；因 v3.5/v1.4 经安全复核发现 H-01～H-05 硬错被 v1.5（勘误配对版）取代，仅作历史追溯** |
| v1.5 | 2026-12-28 | 按 `config-center-v35-security-check.md` 的 **H-01～H-05 硬错与 §三 非阻断附注**对 v1.4 合并重写（不叠加旧段），与 `config-center-spec-v3.6.md` 配对：**H-01** 迁移文件名改 `migrations/0003_customer_catalog_pricing.sql`（verify 断言名 `0003_catalog_pricing_assert.sql` 不变）、旧写带 `_ERROR` 后缀的 INTERNAL 码→`INTERNAL`、不存在的 outbox 表名→`outbox_events`（0001:1007）、0003 断言 T4a/T4b/T4c 归属更正（00000 / `token` 唯一 23505 / `share_target` CHECK 23514）；**H-02** 以独立 env `PAYMENT_OUTBOUND_BREAKER=on/off`（默认 `off`）作出站熔断（DB/env 两模式最高优先，422 `PAYMENT_CAPABILITY_NOT_READY`，保留 E15 验签入账与 E14/退款查询对账），`PAYMENT_GATEWAY` 保持基线三值且生产固定显式 `wechat`，`PAYMENT_GATEWAY=disabled` 的基线 `DisabledGateway`（回调 401/查单假 Pending/422 `AppError::PaymentChannelDisabled`）不得当熔断（§2-5、C7、C8、§8.1 同步）；**H-03** 删除 P10 非法值 `off`，P10、R5.1 步骤 2、R5.2 Step 0/Step 3 写明显式 `PAYMENT_GATEWAY=wechat`（未设/留空默认 `Disabled` 陷阱）；**H-04** E2-X 为丢弃草稿读 `active_revision`、E2-R 按 `target_revision_no`/`target_config_version` 取目标修订（404 契约不变）；**H-05** AC-V4A-05 与 R3.9-11 统一（越界/链长不足/格式非法失败关闭 403 `FORBIDDEN`，不采用伪造 XFF；`hops=0` 默认空 CIDR）；同步 §三 非阻断（去重、证书序列号措辞、`payments`/`refunds` 状态集分表、`revision_no` 补 `WHERE "group"='payment'`、PITR 重录 `locked_*` 边界、L478 括注）；`/tmp/factcheck_v36.py` 新增六条自动交叉校验；§9.3 sidecar 改 `config-center-v3.6-pair.sha256` | **未签署；待 LEO/安全/运维三方对 v1.5 + spec v3.6 与新哈希重新确认（现行配对版）** |
