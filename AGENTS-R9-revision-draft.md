# AGENTS.md R9 及 B3 设置/加密条款修订书（草案）

| 项 | 内容 |
| --- | --- |
| 文件编号 | **AGENTS-R9-REV-20261228-01（草案 v0.9）** |
| 关联规则 | 仓库 `AGENTS.md` 风险表 **R9「密钥不入库」**（`AGENTS.md:170`）、B3/S6/S7 登记中加密与端点条款（`AGENTS.md:397-398`） |
| 提出方 | Design_UI_UX（配置中心规格 v3 配套安全修订） |
| 日期 | 2026-12-28 |
| 状态 | **草案，待 LEO / 安全 / 运维三方签字；未签字前配置中心 0031–0034 相关编码不得开工**（见 §8 后果条款） |
| 配套规格 | `/home/trae/handoff/config-center-spec-v3.md`（本修订书是其 R3.6/R5 与 D8 决策的唯一条件清单来源；规格不再使用「R9 六条件」这一含混提法） |
| 评审依据 | `config-center-security-review.md`（B-01～14/NB-01～10）、`config-center-v2-security-rereview.md`（RB-01～07、复评 NB-01～15） |

---

## 1. 修订背景与适用范围

### 1.1 背景

现行 `AGENTS.md` R9 规定「数据库口令、支付证书、AppSecret 只从环境变量注入」，B3 批次（0025）已建立 `app_secrets` 加密表但仅落库未接线。配置中心整包（小程序参数、微信支付凭据、连通性校验、热更新、太阳码、V4-A）经两轮安全评审后，确认支付商户私钥、APIv3 密钥、小程序 AppSecret 等必须支持后台草稿/发布与热更新，纯环境变量注入无法满足交付与运维要求；同时复评 RB-07 指出 v2 规格存在「R9 六条件」与 AGENTS 规则未正式对齐、草稿秘密命名/AAD 与 readiness 边界不清、旧直写端点未废止等问题。

本修订书是对 AGENTS R9 与 B3 登记条款的**正式书面修订提案**，经签字后由仓库维护者将批准文本合入 `AGENTS.md`（含 R9 行与 B3 登记追加「R9-REV-20261228-01 修订」小节）；在合入前，规格 v3 以本草案 §7 唯一条件清单作为开工前置。

### 1.2 适用范围

- 适用代码与对象：配置中心交付窗口内的迁移 **0031–0034**、`crates/app`、`crates/modules`、`crates/workflows`、`crates/adapters` 中设置/凭据/支付装配/微信客户端/太阳码/V4-A 相关代码、`admin/` 配置页面、小程序 scene 解析与取图代码。
- 适用数据：`app_secrets`、`app_secret_drafts`（本修订新增）、`wx_token_cache`、`wechat_platform_keys`、`wechat_user_bindings`、`settings_drafts/settings_revisions/settings_group_state/payment_config_meta` 及相关审计与日志。
- 不适用：数据库自身口令、部署基础设施凭据、CI/CD 密钥——这些**仍严格维持 R9 原文，只从环境变量/部署密钥管理注入，永不入库**；本修订不放宽它们。
- 不溯及既往：0025 已上线的 `app_secrets` 表结构与 `b3_settings_credentials` 测试在 0031 迁移中按本修订调整授权与闭集；已归档的 B3 验收证据不篡改，新增证据按 v3 EVID 清单归档。

---

## 2. 对 AGENTS.md R9（L170）的替换提案

**原文要点（废止部分以删除线语义表示）**：「密钥不入库。数据库口令、支付证书、AppSecret 只从环境变量注入……」

**拟批准的新 R9 文本（建议替换为）**：

> **R9（2026-12-28 经 AGENTS-R9-REV-20261228-01 修订）密钥分层管理**：
> 1. 数据库口令、基础设施与 CI/CD 凭据仍**只从环境变量/部署密钥管理注入，禁止入库**。
> 2. 微信支付与小程序业务凭据（清单见 AGENTS-R9-REV-20261228-01 §3）允许以 **AES-256-GCM 密文**存入 `app_secrets`（active）与 `app_secret_drafts`（草稿），必须满足该修订书 §7 的全部条件；主密钥环（`APP_SECRETS_MASTER_KEY/_VERSION/_OLD_KEYS`）只来自环境变量/密钥管理，**永不入库、不入仓库、镜像、日志、审计与工单**。
> 3. 含 `token/password/secret` 字段的结构体仍禁止 `derive(Debug)`，手写 `Debug` 输出 `<redacted>`（含出站 HTTP 请求/响应结构与错误链 `without_url()`），架构测试继续强制。
> 4. 日志、错误响应、审计 DTO 不得回显凭据、连接串、PEM 片段、签名头与原始上游错误；审计以固定白名单 DTO 为第一道防线。
> 5. 本条款的任何进一步放宽（新增秘密名、新增入库通道、新增导出/外发）必须另立修订书并重新签字；紧急止血可由运维设置 `PAYMENT_GATEWAY=disabled` 与收回权限，不构成对本条款的放宽。

---

## 3. 允许加密入库的秘密清单（唯一闭集）

### 3.1 active 表 `app_secrets`（0025 既有，0031 扩展 CHECK 为下列固定名称）

| name | 用途 | 形态约束 | AAD |
| --- | --- | --- | --- |
| `miniprogram_app_secret` | 小程序 AppSecret（code2Session/stable_token/太阳码） | 恰好 32 字符、ASCII 非空白；端点不 trim | 与 name 同名 |
| `amap_key` | 高德地图 Key（0025 既有） | 维持 0025 校验 | 同名 |
| `amap_security_code` | 高德安全密钥（0025 既有） | 维持 0025 校验 | 同名 |
| `wechatpay_api_v3_key` | 微信支付 APIv3 密钥（active） | 恰好 32 字节、`^[\x21-\x7e]{32}$`，不 trim | 同名 |
| `wechatpay_api_v3_key_previous` | APIv3 轮换旧密钥（仅双解密窗口，服务端自动写入/到期清除，不接受手工录入） | 同上 | 同名 |
| `wechatpay_mch_private_key` | 微信支付商户 API 私钥 | 未加密 PKCS#8/PKCS#1 PEM，RSA ≥2048 bit；拒绝 `ENCRYPTED PRIVATE KEY` 与 EC | 同名 |

- 除上表外，任何新的 active 秘密名称必须先修订本清单并更新 `app_secrets_name_check` 迁移，不得用前缀正则开口子。
- **微信平台公钥不是秘密**：存 `wechat_platform_keys.public_key_pem` 明文（仅 SPKI、RSA ≥2048），完整性由指纹、审计与仅受控列 UPDATE 的角色权限保护。
- `wechat_user_bindings.openid/unionid` 是个人数据而非凭据：明文入库但 `b2b_ro` 无权 SELECT，日志/报告哈希脱敏。

### 3.2 草稿表 `app_secret_drafts`（0032 新增；取代 v2 规格的 `draft:<group>:<name>` 同名行方案）

| 列 | 说明 |
| --- | --- |
| `group text NOT NULL` | `payment` / `miniprogram`（太阳码组无秘密） |
| `field text NOT NULL` | 该组秘密字段闭集（如 `app_secret`、`api_v3_key`、`mch_private_key`），服务端枚举映射到 active 名称 |
| `cipher_text bytea / nonce bytea / key_version smallint` | 与 active 同算法；nonce 每次随机 |
| `updated_by bigint REFERENCES users(id) / updated_at` | 操作人绑 `users.id` |
| PRIMARY KEY `(group, field)`；外键 `group REFERENCES settings_drafts(group) ON DELETE CASCADE` | 丢弃草稿事务同删密文行；无独立 DELETE API |
| AAD | 固定映射 `draft:<group>:<field>`（如 `draft:payment:mch_private_key`）；禁止由客户端传入 AAD/name |

- 草稿表**不进入** `app_secrets` 的 name CHECK，也不参与 active readiness 覆盖检查（§5）。
- 发布时：在同一事务内解密草稿（旧 key 版本则先经密钥环解密）→ 以 active AAD 与新随机 nonce 重新加密 upsert 到 `app_secrets`；**禁止直接复制密文行**（AAD 不同，GCM 认证会失败）。
- APIv3 轮换时旧 active 值由服务端在发布事务内以新 nonce/AAD=`wechatpay_api_v3_key_previous` 重加密写入 previous，过期由发布/清理任务删除并审计；不提供手工 previous 录入。

### 3.3 短期令牌表 `wx_token_cache`（0033）

- 存 `stable_token` 取得的 access_token 密文（PK `app_id`，AAD=`wechat_access_token:<app_id>`）；属于**可丢弃缓存**而非持久凭据：主密钥轮换窗口可直接 TRUNCATE（运行时按 cache miss 经 PG 单飞重新获取）；PITR 恢复后必须 TRUNCATE 该表（旧 token 可能已失效或命名空间不匹配）。

---

## 4. 加密、密钥环与重加密

1. 算法维持 AES-256-GCM（`ring`），每条密文 12 字节随机 nonce；AAD 为 §3 固定全名；密文行带 `key_version`。
2. 主密钥与历史版本仅来自部署侧 `APP_SECRETS_MASTER_KEY/_VERSION/_OLD_KEYS`；缺失/非法启动 fail-closed 维持现状。
3. 交付批量重加密工具 `secrets rewrap --target-key-version N [--batch N] [--dry-run] [--include-drafts]`，覆盖 `app_secrets` **与** `app_secret_drafts`；`wx_token_cache` 按 §3.3 可丢弃策略不要求 rewrap（工具提供 `--truncate-token-cache` 选项）。
4. 删除旧主密钥版本的硬顺序：隔离库恢复演练通过 → rewrap 完成 → `app_secrets` 与 `app_secret_drafts` 中 `key_version <> active` 计数均为 0 → readiness `secrets` up 且抽样解密/功能验证通过 → 才允许从 `APP_SECRETS_OLD_KEYS` 移除旧版本并滚动重启。
5. 主密钥环（含全部历史版本）与数据库备份/PITR/WAL 归档**分介质、分对象桶、分访问审批与保管人**；DB 备份加密；主密钥禁止进入 dump、仓库、镜像、工单与聊天记录。

## 5. readiness 边界（修订 AGENTS.md:397 的表述歧义）

1. `/health/ready` 的 `secrets` 检查维持 B3-3 返工口径：**仅扫描 active 表 `app_secrets` 当前闭集行的 `key_version` 是否都在密钥环覆盖范围内（不解密）**；任一 active 行版本无覆盖 → 503 并输出 `active_key_version/missing_key_versions` 告警。
2. 下列对象**明确排除**在 readiness 覆盖扫描之外：`app_secret_drafts`（草稿，未发布）、`wx_token_cache`（可丢弃缓存）、`wechat_platform_keys`（明文公钥）、已按显式废弃 secret `name` 清单标记停用的 active 行（豁免必须按 name 白名单，绝不按版本号比较——延续 B3-3 原文）。
3. 单字段读取时解密失败（旧钥已移除等）保留 `.ok()` 降级：`configured=true, masked=null, decrypt_error=true`，不拖垮未触碰字段、不阻塞 `clear`；但这不改变第 1 条 readiness 版本覆盖裁决。
4. 热更新失败、C1–C5 外部探测失败、公钥/APIv3 临期、多副本未收敛均**不影响** `/health/ready`（仅状态卡、`/metrics`、告警体现）。
5. PITR/备份恢复后按规格 v3 R3.6.4 runbook 执行：恢复事件告警、核对 `config_version` 与 `source_mode`、重录/轮换恢复点之后变更过的全部凭据、TRUNCATE `wx_token_cache`、必要时重跑 0031–0034 前向迁移、C1/C2/C3 + 固定签名向量/小额联调验证后再放流量。GCM AAD 防跨名替换，不防同名密文被 DBA 回写重放；该残余风险由备份分离、访问管控、审计与 runbook 兜底。

## 6. 设置接口条款修订（废止 AGENTS.md:398 旧直写口径）

1. **废止**「`GET/PUT /admin/settings/miniprogram`」作为 active 直写端点的条款（含 AGENTS.md:398 对该 PUT 的登记）。本修订生效后：
   - 旧 `PUT /admin/settings/miniprogram`、旧 `PUT /admin/settings/shop`、地图旧 PUT 与任何按路径哈希分发的旧设置写路由，在滚动升级写栅栏（write fence）生效后统一**返回 `410 Gone` + `SETTINGS_LEGACY_WRITE_REMOVED`**；或由后端在同一版本内把旧路由**内部固定转发**到新用例 `SaveSettingsDraft`（group 由路径固定映射，不得接受客户端指定 group），并执行与 E2-D 完全相同的字段白名单、`settings.credentials.manage` 逐字段裁决、`confirm`、顶层 `current_password`、`Idempotency-Key`（HMAC 摘要，见规格 v3 RB-05）与 `expected_version` CAS、审计 DTO；**禁止保留任何「直写 active 且不发布」分支**。采用 410 还是内部转发由后端在 M1 开工前选定一种并冻结到契约（默认：内部转发一个版本 + 响应头 `Deprecation`/`Sunset`，下一版本删除）。
2. 配置写入统一为 **草稿保存（不激活）→ 测草稿 → 显式发布** 状态机；active 生效只允许经发布事务与 `settings_revisions` 推进。
3. 秘密写入（含 clear 标志、`previous_window_hours` 等敏感参数）统一要求 `settings.credentials.manage` + `confirm=true` + 顶层 `current_password` + `Idempotency-Key`；`settings.manage` 仅覆盖非密设置。新增权限码禁止加入 `BOOTSTRAP_GRANTABLE_PERMISSIONS`，迁移不回填；交付期临时授权与验收收尾撤销按规格 v3 R3.1.4 执行。
4. 幂等 `request_hash` 一律为 **HMAC-SHA256**（服务端密钥来自 env/KMS 或由主密钥域分离派生，标签 `v1:settings-write:`），消息为排除 `current_password` 后的完整规范化请求体（含秘密原值，秘密字段不替换为 `<present>`）；禁止无盐裸 SHA-256 落库。密码校验、权限检查、幂等 claim 的固定顺序为：认证 → 授权（含字段级权限与 Staff 身份）→ Argon2 密码校验（事务外）→ 幂等 claim → 执行。
5. 审计动作、DTO 白名单、回调协议状态码、太阳码 scene/取图、V4-A 登录与 payer 链路以规格 v3 为准；AGENTS.md 既有「支付段审计 notify_url 只留 host、mch_id 掩码」的旧口径在本包被 **DTO 白名单 + canonical 精确地址**取代（`notify_url` 为非秘密 canonical URL，可按白名单完整记录；mch_id 为商户标识，按实施视图展示，不再强制掩码）。

## 7. 唯一条件清单（开工/上线门禁；规格 v3 与验收证据逐项对应）

> 以下 **C1–C8 是唯一一份条件清单**。此前评审材料中的「L6 四条件」「D8 六条件」「R9 条件」等提法统一指本清单；不得在规格、工单或验收中另立平行清单或私下增减。任一项未满足：**不得合并/发布含秘密入库的配置中心版本**，整体回退到 §8 的 0400 只读挂载方案。

- **C1 规则签字与合入**：本修订书经 LEO、安全、运维签字（§9），批准文本合入 `AGENTS.md`（R9 行与 B3 登记追加修订指针）；未签字不得开工 0031–0034 的秘密相关迁移与端点编码（纯 UI 原型/只读设计稿除外）。
- **C2 加密与 AAD**：AES-256-GCM + 每密文随机 12 字节 nonce；active/draft 名称与 AAD 为 §3 闭集固定映射；明文不落库、不入日志/审计/错误链/Debug；架构测试（`credential_structures_never_derive_debug` 及新增 `without_url`/秘密扫描）在 CI 通过。
- **C3 重加密能力**：`secrets rewrap` 工具交付并在隔离库完成演练（含 `app_secrets`+`app_secret_drafts`，`wx_token_cache` 可丢弃策略验证）；删旧主密钥前双表 `key_version<>active` 计数为 0 且抽样解密一致；EVID-08 归档。
- **C4 备份分离与 PITR**：主密钥环与 DB 备份/PITR 异介质、异桶、异审批；PITR runbook（含恢复后凭据重录、token 表 TRUNCATE、迁移前向、C1/C2/C3 与签名向量验证）经一次演练并记录；EVID-08 归档。
- **C5 数据库角色最小授权**：`b2b_ro` 对 `app_secrets`、`app_secret_drafts`、`wx_token_cache`、`wechat_user_bindings` 无 SELECT；`app_secrets_meta` 仅暴露 `name/key_version/updated_at`；每张新表在迁移内先 `REVOKE ALL ... FROM PUBLIC,b2b_app,b2b_ro` 再按规格 R5 精确 GRANT（公钥表仅 SELECT/INSERT + 受控列 UPDATE；绑定表仅 SELECT/INSERT/受控列 UPDATE；历史/审计表仅 SELECT/INSERT）；CI 终态断言（含更新后的 `0025_admin_settings_and_secrets_assert.sql` 新不变量与 0031–0034 verify/upgrade_assert）通过；EVID-01/08 含 `SET ROLE b2b_login` 负向 SQLSTATE 证据。
- **C6 字段校验与类型**：私钥拒加密 PEM/EC、RSA ≥2048；平台公钥仅 SPKI RSA ≥2048；APIv3 恰好 32 可打印 ASCII 非空白字节；AppSecret 恰好 32 非空白 ASCII（门禁级，不再仅警告）；`app_secrets.updated_by` 为 `bigint REFERENCES users(id)`，禁止写审计 actor UUID；所有校验在端点/用例层强制执行并有负向测试。
- **C7 审计、幂等与旧端点收口**：审计 DTO 白名单与写入/读取双脱敏上线；幂等 `request_hash` 为 HMAC-SHA256 且密码不入 hash；旧设置直写端点按 §6.1 收口（410 或固定转发），滚动升级写栅栏与回滚顺序（规格 v3 R5.5/RB-01）验证；无审计导出虚构端点。
- **C8 状态机、门禁与攻击面关闭**：草稿不激活、测草稿、显式发布；全局单调 `config_version` CAS 与多副本收敛；生产开启在线支付的后端硬门禁包含 V4-A 能力就绪与 **active（非草稿）** 小程序凭据校验；RB-01～RB-07 的负向测试与 EVID-01～12 全部归档；跨 mchid/effective_appid 事后热切换按规格 v3 RB-04 首版禁止。

## 8. 未签字/条件不满足时的整体回退方案（0400 只读挂载）

若 C1 未签字或 C2–C8 任一在交付窗口结束时仍无法满足，配置中心支付凭据部分**整体切换为 0400 只读挂载方案**，且这是**规格整体替换**，不是运行时开关或临时降级：

1. 商户私钥/证书/APIv3/AppSecret 回到部署侧 env 与受控文件挂载（文件权限 0400、属主为运行账号、路径由部署约定固定，不接受请求参数路径）；后台仅展示掩码/指纹/状态与连通性报告，**不提供**秘密写入、草稿/发布与热更新（或仅保留非密太阳码参数等不触密部分，范围由 LEO 确认）。
2. 本规格中依赖入库的章节（R3.2 草稿秘密、R3.6 入库/rewrap、R5 的 0031 秘密表与 0032 草稿密文表、后台密钥 UI、E2 秘密写入）标记为不实现；迁移可仅保留非密部分或整体延期，由安全确认。
3. V4-A 与太阳码是否仍同窗口交付，由 LEO 依据当时能力与支付开通计划另行拍板；生产在线支付在 V4-A 与门禁未就绪前保持关闭。
4. 不存在「先按 v3 入库上线、后补签字/补条件」的路径；`PAYMENT_GATEWAY=disabled` 是止血熔断，不是合规豁免。

## 9. 签字栏

> 签字即表示已阅读并同意 §2 替换文本、§3 秘密闭集、§5 readiness 边界、§6 接口废止条款与 §7 唯一条件清单；如有保留意见请在「意见/限定」中写明，未全部签署视为未批准。

| 角色 | 姓名（正楷） | 决定（同意 / 不同意 / 有条件同意） | 意见/限定 | 签字 | 日期 |
| --- | --- | --- | --- | --- | --- |
| LEO（产品/交付负责人） |  |  |  |  |  |
| 安全评审负责人 |  |  |  |  |  |
| 运维/SRE 负责人 |  |  |  |  |  |
| 后端负责人（知会） |  |  |  |  |  |
| 设计/规格负责人（知会） |  |  |  |  |  |

---

## 附：与规格 v3 的引用关系

- 规格 v3 中所有「AGENTS R9 修订」「入库条件」「readiness 边界」「旧 miniprogram 端点处置」均引用本文件编号 **AGENTS-R9-REV-20261228-01** 与章节号（如「见修订书 §7-C5」）。
- 本草案签字合入后，仓库 `AGENTS.md` 以批准文本为准；若签字版本与本草案有差异，以签字版为准，规格出 v3.1 勘误对齐。
