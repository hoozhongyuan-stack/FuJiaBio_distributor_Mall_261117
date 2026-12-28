# 福家 B2B 分销商城 · 配置中心与微信支付/小程序交付规格（当前配对版本见下行「版本常量」）

| 项 | 内容 |
| --- | --- |
| 版本常量（唯一硬编码区；正文其余位置一律写「本版配对（见头部）」或「当前 sidecar（见 §9.3）」，不再硬编码版本号） | **SPEC_VERSION=v4.0**；**REV_VERSION=v1.9**；`PAIR_SIDECAR=config-center-${SPEC_VERSION}-pair.sha256`（当前即 `config-center-v4.0-pair.sha256`）；规格文件=`config-center-spec-${SPEC_VERSION}.md`；修订书文件=`AGENTS-R9-revision-${REV_VERSION}.md` |
| 版本说明 | 2026-12-28：按运维与安全最后一轮共同判定（PITR 主流程一组真错 + 一处残留）对上一版**合并重写**（不叠加旧段，其余条款保持上一版内容）：① 迁移条件改为按实际 schema 版本判断——`max(schema_migrations.version) < 34` 必须前向迁移到 34 并 verify、`= 34` 仅重跑 verify，删除一切以 0031 门槛推断「无待迁移」的推论；② Step 6 改为只读核对（记录当前 schema 版本与权限现状）、不授予任何权限，全部授权统一在 Step 7b（迁移与 verify 之后、缓存截断之前）执行，Step 7b 保留补 bump 与草稿强制 false 且每子步幂等、支持从 Step 7b 单步重入；③ Step 5 迁移前只查实际存在的表（`app_secret_drafts` 读取加 `to_regclass` 守卫，为空记「待迁移后核对」），「逐实例确认 `secrets` 就绪」移至 Step 11 验证窗口；④ PITR 全链唯一编号清单只保留在 R5.2 Step 6 第 1–12 步，其他位置（R0.8/R0.12、EVID-15、R7.4-1、修订书 §5-6、C4）一律改为引用「按 R5.2 Step 1–12 执行」，不再复述箭头链，R0.8 旧链标为仅历史追溯、已作废；⑤ 修正安全附带的历史签署措辞残留。版本历史见修订与历史处置/索引记录区（R0.5～R0.13、R10.3～R10.13） |
| 取代关系 | 本文件**整体取代**全部更早规格版本（含 `config-center-spec.md` 初版及所有带版本后缀的历史文件）；旧文件仅作历史追溯，冲突句全部失效；版本清单见修订与历史记录区 |
| 安全配套 | **当前修订书（编号 AGENTS-R9-REV-20261228-01；文件与版本见头部版本常量，定稿待三方重新确认）**，与本文件**配对发布**（本版配对见头部）；入库秘密闭集、AAD、readiness、旧端点、C1–C8、签字与 **无循环 hash 绑定**规则以该修订书为准；本规格不再出现「R9 六条件」「六项条件清单」等平行提法 |
| 代码基线 | 仓库 `/workspace/FuJiaBio_distributor_Mall_261117-h23kpjrq`（分支 `trae/agent-54ed5b2027dad13d`、本会话脚本化核验时工作区 HEAD `abd9bed`，v32 复审基线 `3ce24e3f3aa9fa65be615c3e56fc79bf8dc57f94` 为其可达 commit 对象；运维意见沙箱为另一工作区 `FuJiaBio_distributor_Mall_261117-23lwbzpa`@`c475c02`、安全复核沙箱为另一工作区 `FuJiaBio_distributor_Mall_261117-k4ngu4u0`@`3ce24e3f3aa9fa65be615c3e56fc79bf8dc57f94`，三库代码事实一致；本任务对仓库只读，未改代码）；迁移末号 **0030**，本包新增 **0031–0034**；SRE-T1～T8 涉及的新增事实锚点（`0003_catalog_pricing_assert.sql:113-126`、`customers.rs:1181-1215`、`customer_security.rs:2106-2107`、`migrate.rs:27-28,192-210`、`pg.rs:241-255`、`core/health.rs:17-22,52-66`、`state.rs:1172-1224`、`deploy/nginx/nginx.conf:17-26,36`、`10_bootstrap_roles.sh:43-45`、`server.rs:119`、`local.rs:327-380`；H-01～H-05 复核锚点 `0003_customer_catalog_pricing.sql:69-83`、`crates/core/src/error.rs:455`（`"INTERNAL"`）、`migrations/0001_init.sql:1007`（`outbox_events`）、`crates/app/src/config.rs:339-360`、`crates/app/src/server.rs:18-30`（`DisabledGateway` 装配 L29）等）经 `/tmp/factcheck_v36.py` 脚本化只读断言 |
| 评审输入 | `config-center-security-review.md`（B/NB）、`config-center-v2-security-rereview.md`（RB-01～07、RN-01～15）、`config-center-v3-security-review.md`（Z-01～Z-08）、`config-center-v31-security-review.md`（V31-01～V31-07 与非阻断清单）、`config-center-v32-security-review.md`（**V32-01～V32-06 与 NB-01～NB-15**）、`config-center-v33-targeted-verification.md`（**V33-01～V33-05 定向核验 + 非阻断事实更正**）、`EVID-01-ops-signoff.md`（**运维/SRE 有条件同意：SRE-T1～SRE-T8 条件全文**）、`config-center-v35-security-check.md`（**历史版本安全复核 H-01～H-05 与 §三 非阻断**）、`EVID-01-ops-signoff-v2.md`（**运维/SRE 对 历史版本复评的 6 组残余条件 H-T2/H-T4/H-T5/H-T6/H-T7/H-T8，§三 非阻断附注**） |
| 编号保留 | 接口保留 **E1–E15**（新增收口端点编号 **E0、E2-V、E-IMP**，不重排）；迁移保留 **0031–0034**；证据编号 **EVID-01～15**（历史版拆分新增 EVID-14 rewrap 演练、EVID-15 PITR 演练，见 R6.3）；AC 按域分组并在 R6 给出唯一状态/错误码/SQLSTATE |
| hash 绑定（无循环） | 本 md **正文不嵌入自身或配对文件的 SHA-256/签字值**；摘要只写入外部 `.sha256` sidecar、EVID-01 归档与 `AGENTS.md` 合入提交信息。向被摘要文件回填 hash/签字即改变字节，必须升版重签（见 R7-M1-0、修订书 §9.3） |
| 硬约束 | 不改仓库既有业务代码的范围以本规格 R2/R4 列出的改动点为限；本规格文档任务本身不改仓库代码、不动 `docs/walkthrough` |
| 签署状态 | 外部记录：LEO 与安全评审负责人曾对早期配对「同意」；运维/SRE 先对早期配对有条件同意 SRE-T1～T8，后又对后续版本出具复评残余条件（`EVID-01-ops-signoff-v2.md` 的 H-T2/H-T4/H-T5/H-T6/H-T7/H-T8）与 `EVID-01-ops-signoff-v3.md` 的 C-1/C-2/N-C1，以及运维/安全最后一轮对 PITR 主流程一组真错与一处残留的更正；上述意见已全部并入本版配对；**尚未经三方对本版新字节重新确认**，C1 未齐备；**本文件未签字**，签字在外部签署页/PDF/电子签完成；历史版本号与签署经过见修订与历史记录区 |

**阅读顺序**：R0 处置总表 → R1 权限/入口/幂等 → R2 数据模型与迁移 → R3 领域规则 → R4 接口契约（错误码唯一目录在 R4.0）→ R5 发布回滚 → R6 验收 → R7 交付 → R8 决策 → R9 待拍板 → R10 索引。

---

# R0. 处置总表与已拍板口径

## R0.1 解释规则（消除互斥）

1. 本文件内同一事项只有一条有效规则；若历史版本、历史评审回应或 AGENTS 旧登记与本文件冲突，**以本文件 + 与本版配对的修订书（见头部版本常量，即当前配对）为准**；历史已签配对（早期版本）仅作历史记录、不对本版生效（见修订书修订记录）；被替换的 AGENTS 句段按修订书 §6.4 在 **M1-0（秘密编码开工前）** 精确合入（含 V32-06 追加的 `AGENTS.md:396` `permission.change.denied` 残留替换），合入 commit SHA 入 EVID-01。
2. 每个 HTTP 负向 AC 在 R6 中只对应**一个 HTTP 状态 + 一个顶层 `code`**；每个数据库负向 AC 只对应**一个 SQLSTATE**（`42501` 权限不足 / `42703` 列不存在 / `23505` 唯一冲突 / `23514` CHECK 冲突 / `55P03` 锁超时 / `40P01` 死锁）。错误码目录是 R4.0 的唯一表，正文出现的每个 `code` 都必须能在该表查到独立 `AppError` 变体映射；`VALIDATION_FAILED`（现码 `AppError::Validation` 固定 code）只用于请求体/字段校验与现码密码错误，**新业务错误一律使用独立 code 与独立变体**。
3. 本文件引用的每张表、列、文件、路由、环境变量都必须在基线仓库存在，或在 R2/R4/R5 中明确标注「**0031–0034 新增**」「**本包新增环境变量**」；禁止引用不存在的文件（如 v3 误写的 `crates/workflows/src/payments/customers.rs`，真实位置是 `crates/adapters/src/repositories/customers.rs`）与不存在的列（如 `payments.wechat_mch_id/effective_appid/serial_no/config_revision` 中的身份列；`config_version` 列是 R2.2 新增且仅作排序/诊断，不承载历史密钥）。

## R0.2 用户已拍板口径（2026-12-28，直接执行，不再作为待定项）

| # | 拍板事项 | 本版落点（v31 勘误已并入） |
| --- | --- | --- |
| D-拍1（Z-01/V31-01/V31-02） | 修订书 **LEO/安全/运维三方批准签字生效**；后端、设计为**知会**，不阻断 C1；「有条件同意」必须先把条件并入正文升版、经三方重新确认后才生效。**SHA-256 绑定为无循环规则**：摘要只写外部 `.sha256` sidecar / EVID-01 / `AGENTS.md` 合入提交信息，**不嵌入被摘要 md 正文**，禁止「回填后再自比对」与配对文件互引哈希；签字是外部前置动作（V31-01），本规格与修订书均不代签。本版配对（见头部） 为 SRE-T1～T8 有条件同意并入升版配对版；本版配对（见头部） 仅 LEO/安全同意、运维有条件同意未并入，按未批准处理；**三方对本版配对（见头部） 重新确认前仍不可开工** | 当前修订书 §1.2、§9.3；本文件 R7-M1-0、R9-P14、R0.5/R0.6/R0.7/R0.8 |
| D-拍2（P1） | 现在只**冻结角色、责任人与收尾流程**；具体实施组与客户负责人专用 Staff 组名单（组 ID/成员）在**首次带外授权执行前**由 LEO 书面给出即可，不阻塞编码 | R1.3；R9-P1 |
| D-拍3（D15/RB-04/Z-05） | 首版收敛：初始化绑定只发生在无任何成功交易、无未结支付/退款、`online_pay_enabled=false` 时，因此**初始化绑定后不存在需按旧商户密钥处理的已支付单**；query/refund/回调**统一使用当前同身份快照 lease**；删除「按单历史密钥 lease」「payments 身份列/秘密历史」全部表述；改写 AC-SNAP-05⑤ 与 AC-RB04-04；退款未结集合按真实 CHECK `pending/processing/unknown` 且限定 `channel='wechat'` | R3.3；R4.1-E15；R6 AC-RB04-04/AC-SNAP-05 |
| D-拍4（Z-02 入口） | ① 旧 `/miniprogram` 按**方案 A = 410 `SETTINGS_LEGACY_WRITE_REMOVED`**；方案标签全文统一 **A=410、B=转调草稿（本包不实现，仅留历史定义）**；② 旧 `/shop` **仅保留非密 shop/trade 字段既有写入**，支付组字段一律 **410 `SETTINGS_LEGACY_WRITE_REMOVED`**（整请求拒绝、不部分写入）；③ `/map` 高德两密钥纳入新凭据流程，作为**独立秘密组 `map`**：补进草稿闭集（5 个 `(group,field)`）、AAD 常量表、修订书 §3.2、R2.5 GRANT 矩阵与 AC；旧 `/map` PUT 同样 410，禁止绕过密码与 HMAC | R1.4；R2.2/R2.5；R3.1；R4.0/E0；R6 AC-RB01 |
| D-拍5（P6） | 太阳码缓存 TTL **固定 30 天 = 2592000 秒**，删除运营可配 300–2592000 的全部表述（含系统设置项、DTO、校验、UI 控件） | R3.7.4；R4.2；R6 AC-SUN2-05 |
| D-拍6（Z-03） | 按报告推荐二选一的 **(a)**：**更新 `migrations/verify/0025_admin_settings_and_secrets_assert.sql` 为终态新不变量**（`b2b_ro` 对 `app_secrets` 无 SELECT 等），**保留 `migrations/verify/0025_upgrade_assert.sql` 的 0025 阶段历史语义**；同步修订书 C5 | R2.1-6；R2.6；修订书 §7-C5；R6 AC-RB02-05 |

报告第五节 A 中其余需 LEO 确认项的状态：**A1（P1 口径）= 已按 D-拍2 选 (a)**；**A2（批准人数）= 已按 D-拍1 定**；**A3（shop/trade/map 范围）= 已按 D-拍4 定**；**A4（D15 解释）= 已按 D-拍3 定**；**A5（0400 范围）仅在签字失败触发 0400 时才需拍板**（修订书 §8.5 已列清单，该条件性专版须另行编号，不得占用本 历史版本版本号）。故签字成功路径下，开工前已无新增 LEO 决策；**V31-01 签字前置仍未完成**——LEO/安全已对本版配对（见头部） 同意，运维/SRE 的有条件意见（SRE-T1～T8）已在本本版配对（见头部） 并入升版，剩余动作为三方对新版与新哈希重新作出「同意」、生成外部 `当前 sidecar（见 §9.3）` 并归档 EVID-01、M1-0 合入 `AGENTS.md`（P14），本文件不代签。

## R0.3 Z-01～Z-08 处置总表（上一轮版本继续有效；V31 勘误见 R0.5，V32 见 R0.6，V33 定向勘误见 R0.7，SRE-T1～T8 见 R0.8）

| Z | 阻断摘要 | 本版处置（Z-01～08 继续有效；V31 见 R0.5，V32 见 R0.6，V33 见 R0.7，SRE-T1～T8 见 R0.8） | 主落点 | 验收 |
| --- | --- | --- | --- | --- |
| **Z-01** | 签字未发生；三方批准 vs 五方全签矛盾；readiness AC 与规则相反；前置迁移范围 0031–0034 与 0031/0032/0034 不一致 | 修订书当前为 **本版（见头部版本常量）（SRE-T1～T8 有条件同意并入配对版；历史版本仅 LEO/安全同意、运维有条件同意未并入，本版配对（见头部）/历史版本均未签署、已被取代）**：三方批准生效、后端/设计知会不阻断、有条件同意并入升版才生效、**hash 无循环绑定（V31-02，见 R0.5/R7-M1-0/修订书 §9.3）**；readiness 明确不解密（AC-RB07-02 重写）；blocked 范围统一为「0031–0034 中涉秘密对象与秘密端点」，非密工作允许并行（修订书 §1.3） | 当前修订书 §1.2/§5/§9；本文件 R7-M1-0、R9-P14、R0.5/R0.6/R0.7 | AC-RB07-01～03、EVID-01 |
| **Z-02** | A/B 标签打架；`/shop` shop/trade、`/map` 装不进草稿模型；回滚未强制关 `online_pay_enabled`；写栅栏两套口径；b3 测试与 `PUBLIC_BASE_URL` 适配缺失 | 标签唯一 A=写收口/B=转调（不实现）；`/miniprogram`、`/map` GET 保留只读掩码视图、PUT 410；`/shop` 保留真实嵌套 body 的 shop/trade、支付特征 410（V31-03 三项检查）；`map` 成为第四草稿组（两秘密字段）；E2-V 同事务强制 `online_pay_enabled=false`+`payment_source_mode='env'` 并同步 payment 草稿；栅栏拆 **F1 滚动 / F2 回滚维护** 两模式；R2.6 列出 b3 七个测试函数改写清单与 `PUBLIC_BASE_URL`/`IDEMPOTENCY_HMAC_KEY`/`APP_ENV=development` 测试注入 | R1.4、R1.5；R2.6；R4.1 E0/E2-V；R5.2 | AC-RB01-01～04、AC-LEGACY-01～09、AC-CI-01 |
| **Z-03** | 0025 断言文件处置互斥；GRANT 三处不一致且缺 `payment_config_meta`（该表不存在，删除引用）；`b2b_ro` 是 NOLOGIN，SET ROLE 方法写错 | 按 D-拍6 更新终态 assert、保留 upgrade assert；R2.5 给出**对象×角色×特权**唯一 GRANT 矩阵（含公钥表、绑定表、草稿/状态/修订表、缓存表，逐列）；删除全部 `payment_config_meta` 引用（`source_mode` 落 `shop_settings.payment_source_mode` 新列）；AC 统一为超级用户会话 `SET LOCAL ROLE`，且 SET ROLE 成功后只捕获目标 SQLSTATE | R2.1-6、R2.2、R2.5、R2.6；R6.1 | AC-RB02-01～05 |
| **Z-04** | R3.8.5 草稿为门禁背书；跨组 `groups` 无请求字段；三套指针列；快照缺字段/小程序凭据来源不一/能力位两名；attestations 四套契约；clear 字段错列（多 previous、漏 active APIv3）；错误信封 details 类型/密码码值/码表不全 | R3.8.5 删除，门禁只认 active（R3.4.5）；`PublishRequest.groups?: string[]`（1–2 组，跨组原子）；指针**仅** `settings_group_state` 一组，删除 `shop_settings.draft_revision/active_revision` 与 `payment_config_meta` 指针；R3.2 定义唯一 `ConfigSnapshot`（含 `online_pay_enabled` 与 `miniprogram` 租约），能力位统一 `wechat_login_v4a_ready`；attestations 唯一契约 R3.5（5 个枚举键 + 必填表 + 唯一 422 `ATTESTATION_INVALID`）；clear 闭集修正（删 previous/previous_clear，补 `api_v3_key_clear`，previous 纯服务端）；R4.0 信封按现码 `details: Vec<FieldError>`，密码错误统一 422 `VALIDATION_FAILED`，错误码目录补全新码且一码一映射 | R3.1、R3.2、R3.4.5、R3.5；R4.0/R4.2；R6 AC-RB03/AC-ATTR | AC-RB03-01～07、AC-ATTR-01～04 |
| **Z-05** | 当前快照 lease 与按单历史 lease 并存；`payments` 假身份列；退款状态/渠道错误；下单与发布锁顺序、锁内重读缺失 | 按 D-拍3 全量改写：R3.3 身份锁定状态集合、advisory 常量锁与 `pg_advisory_xact_lock_shared` 顺序、锁内捕获快照/版本变化即 409 重试；`payments` 仅新增可空 `config_version`（诊断/排序，非密钥历史）；退款集合 `channel='wechat' AND status IN ('pending','processing','unknown')`；删除历史密钥 lease；AC-RB04-04 与 AC-SNAP-05⑤ 重写为「同身份当前 lease + 错配回调 401/400 拒绝」 | R3.3；R2.2；R4.1-E14/E15；R6 | AC-RB04-01～06、AC-SNAP-05 |
| **Z-06** | 草稿 field 3 短名 vs 4 长名、`sun_code` 混入、无 field CHECK、AAD 拼接失真；修订书举例不穷举 | 闭集统一为 **5 行** `(group,field)`（含 `map` 两字段），DDL 表级 CHECK 与代码常量双向一致；AAD 一律查常量表（R2.2-2/R3.1.6）；修订书 §3.2 同步穷举表 | R2.2-2、R3.1.6；修订书 §3.2 | AC-DRAFT-03、AC-RB02-02 |
| **Z-07** | 平台公钥全量替换差集/遗漏语义未定；`rotated_at` 锚点歧义且可被 UPDATE；`now()` 与回调时间戳冲突；AC-KEYS-05 悬空 | R3.4.3 冻结差集规则（按 `key_id`：未变行不动；新 key 启用锚 `:enabled_at`；旧 current 行自动写 `retired_after=:enabled_at+窗口`；省略不等于立即摘除，泄露须显式 `emergency_retire_key_ids`）；`rotated_at` 移出列级 UPDATE 白名单；**V31-06 修正**：`retired_after timestamptz NOT NULL DEFAULT '9999-12-31 23:59:59+00'`（有限远哨兵，禁用无法被 `DateTime<Utc>` 解码的 `'infinity'`，常量 `RETIRED_AFTER_FAR_FUTURE`）；删除冗余 `serial` 列；`ck_wpk_window` 放宽为 `status='retired' OR emergency_retired=true OR retired_after >= not_before`（允许紧急/空区间退役）；选 key 双条件 `ts ∈ [not_before,retired_after)` 且 `abs(now-ts)≤300s`，当前时间经可注入 `Clock` 端口获取；AC-KEYS-05～08 同步 | R3.4.3；R2.2-4；R6 AC-KEYS-01～08 | AC-KEYS-05～08 |
| **Z-08** | disabled 身份查询顺序不可达（先查 active 再补建撞 23505）；回滚后「锁内重查」矛盾；`SessionView` 字段名错；客户级 `online_pay_enabled` 漏夹具/门禁 | R3.8.1 固定查询顺序（先不带 status 查 `(user_id,kind='customer')`：active 用、disabled→403、无行才插入）；23505 在事务外捕获→**新事务**按 `(app_id,openid)` 重查，最多 3 次；会话字段统一 `view.session.identity_id`；`own_customer_id` 拆三个新错误变体；AC 夹具补 `customers.online_pay_enabled=true` 并区分报价交集门与支付直连门 | R3.8；R3.2.4；R4.0；R6 AC-RB06/AC-V4A-07 | AC-RB06-01～06 |

## R0.4 RB-01～07 与 RN-01～15 状态速览（详细索引见 R10）

- **RB-01**：R1.4/R1.5/R2.6/R5.2 + E0/E2-V，AC-RB01-01～04、AC-LEGACY-*。
- **RB-02**：R2.5 唯一 GRANT 矩阵 + R2.1-6 终态断言 + R6.1 SET ROLE 方法，AC-RB02-01～05。
- **RB-03**：R3.1 状态机 + R3.2 单快照/单事务 + R3.5 attestations，AC-RB03-01～07。
- **RB-04**：R3.3 身份锁定与当前 lease（D-拍3），AC-RB04-01～06。
- **RB-05**：R1.6 独立 HMAC 密钥、固定 TTL、`expires_at` 测试，AC-RB05-01～03。
- **RB-06**：R3.8 登录/身份/客户资格，AC-RB06-01～06。
- **RB-07**：AGENTS-R9 当前版本 三方签署（本版配对（见头部）的 LEO/安全同意 + 运维有条件同意 SRE-T1～T8 已并入本版配对（见头部），待三方对新字节重新确认）+ C1–C8 + **无循环 hash 外部归档**（外部动作 P14，V31-01 未完成），AC-RB07-01～03。
- **RN-01～15**：冻结值/公式与落点见 R10.2，全部在 R1–R6 正文落地，无悬空项。

## R0.5 V31-01～V31-07 处置总表（v3.2 勘误索引；行号锚点见 R10.4）

| 编号 | 复审结论 | v3.2 处置（合并重写，旧句已删/改） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| V31-01 | 签字前置缺失，**不属文本可解决** | 不代签；本文件与修订书签字栏保持空白模板；明确三方签署 + 外部 hash sidecar 是开工门禁（P14），AGENTS.md 合入提前到 M1-0 | R7-M1-0；修订书 §1.2/§9 | EVID-01；AC-RB07-01 |
| V31-02 | hash 自循环；AGENTS 合入错放 M4；EVID 编号错位 | 无循环 hash 规则（摘要仅写外部 `.sha256`/EVID-01/AGENTS.md 提交信息，删自比对与互引）；AGENTS.md 合入改为 **M1-0 秘密编码开工前**门禁，R7.4-5 仅留核对；EVID 表扩为 **01～15**（新增 EVID-14 rewrap、EVID-15 PITR；EVID-13 去掉①哈希语义），全文引用逐处校正 | 本文件头部 hash 行、R1.3、R5.1、R6.3、R7.1/R7.4；修订书头部、§6.4、§7-C1/C3/C4/C5/C6/C8、§9.3 | AC-RB07-01；EVID-01/14/15 |
| V31-03 | 旧入口判定按错 body（query group + 扁平字段） | 按现码 `UpdateShopSettingsBody{group,values,clear}`（`Json(body)`，不读 query group）重写 E0-3：防御性双查 `body.group`/`query.group`、查 `body.values` 内支付键（含 `wechatpay_` 前缀与 APIv3/私钥键）、查 `body.clear` 秘密名；新增真实 body 形状 AC-LEGACY-07/08/09；D8 与 `/miniprogram` 文案统一为「GET 保留只读掩码视图、PUT 410」 | R1.4；R4.1-E0；R6 AC-LEGACY-01～09；R8-D8；修订书 §6.1 | AC-LEGACY-03/04/07/08/09、EVID-10 |
| V31-04 | 状态机互斥与真源重复 | E2-P 步骤 7 仅 payment 组发布才改 `payment_source_mode/online_pay_enabled`；unchanged 判据纳入 `source_mode`（E2-V 后同草稿可回 db）；`draft_revision/draft_dirty` 唯一真源 `settings_group_state`（从 `settings_drafts` 删列）；disabled 客户独立 `CUSTOMER_DISABLED`；E2-X 回置草稿仅白名单非密键、剥离秘密引用；权限矩阵明确 miniprogram 整组按敏感组（含仅改 `miniprogram_app_id` 也需 credentials.manage+密码）；AC-SNAP-03 方向修正为删除 `customers.rs:129-145` 旁路直读 | R1.1；R2.2.2；R3.1；R3.8.3；R6 AC-RB03-01/02、AC-SNAP-03、AC-RB06-06 | AC-RB03-01～07、AC-SNAP-03 |
| V31-05 | DDL/SQL 与迁移事实错误 | 删 `permission_groups` 两处不存在的 `updated_at=now()`；`app_secret_drafts.updated_by` 统一 `NOT NULL REFERENCES users(id)`（去掉互斥的 ON DELETE SET NULL）；`idempotency_keys.actor_identity_id` 更正为 **0002:75-91 新增的 NOT NULL 列**（0025 仅改三元唯一键，本包不涉及）；修订书 §3.2 CHECK 中保留字 `"group"` 加双引号 | R1.3；R1.6；R2.2.2；修订书 §3.2 | AC-RB02、AC-RB05-01 |
| V31-06 | 公钥 DDL 不可解码/冗余/CHECK 过严 | `retired_after` 改有限哨兵 `9999-12-31 23:59:59+00`（`RETIRED_AFTER_FAR_FUTURE`）；删 `wechat_platform_keys.serial` 冗余列（含 GRANT/不可更新清单同步；保留 `shop_settings.wechat_mch_serial_no`）；放宽 `ck_wpk_window` 允许紧急/空区间退役；时钟注入 | R2.2.4/6；R2.5；R3.4.3；R6 AC-KEYS-01/05/06/08 | AC-KEYS-01～08、EVID-08 |
| V31-07 | 登录加锁顺序错；CI 环境值错；生产判定路径错 | R3.8.1 改为事务外先 `code2Session` 取 openid → 再开事务取锁（锁键用返回的 openid）→ 查绑定/身份/派生 user → 分支判定 → 最小写集；CI b3 step `APP_ENV` 用 **`development`**（`"test"` 会被 `Config::from_env` 拒绝）；生产判定改真实 API **`config.environment.is_production()`**（`Environment::is_production`，config.rs:24-29/150-159） | R2.6.1；R3.5；R3.8.1；R6 AC-CI-01、AC-RB06-01/04/05 | EVID-09/12 |
| 非阻断 | 报告第八节 8 组勘误 | 密码成功 `clear_rate_limit` 清计数（settings_admin.rs:1093-1099）；审计载荷键统一 `reason_code` 机器码闭集；`details[0].current` 收敛（**V32-02 再修正**：`FieldError` 现码序列化形态为 `field`+`reason` 恒在、`index` 仅行级错误出现且省略 `null` 键；`current_draft_revision/current_version` 若保留在信封顶层必须同步扩展 `ErrorBody` 与 openapi `Error`，否则下沉 `details`/响应头，详见 R4.0.1）；非生产默认 origin 不用端口 0；env 模式补 `refund_notify_url` 派生来源；`v4a_login_ready` 守卫改 PCRE 负向后顾；缓存 UPSERT 显式同步 `created_at`（太阳码重生成同语句刷新 `created_at/expires_at`，token 行保留创建锚）；时间旅行统一注入 `Clock`（端口方法实为 `now()`，无 `now_utc()`）；另冻结咨询锁单一路径、匿名 410 不写审计、E10 路径唯一、`payment.rs:252-261` 行号更新 | R1.2；R3.1；R3.4.3；R3.5；R3.6；R3.7；R3.8；R4.0/R4.2；R5.2；R6 相关 AC | 见 R10.4/R10.5 |

## R0.6 V32-01～V32-06 处置总表（v3.3 勘误索引，v3.4 继续有效；V33 定向勘误见 R0.7；逐行号映射见 R10.5/R10.6/R10.7）

| 编号 | v32 复审结论 | v3.3 处置（合并重写，旧句已删/改） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| V32-01 | 修订书 C6 把 `app_secrets.updated_by` 误改为 NOT NULL 无 SET NULL | 恢复基线 0025:85 事实：`app_secrets.updated_by bigint REFERENCES users(id) ON DELETE SET NULL`（可空，迁移/系统写入为空）；**仅** `app_secret_drafts.updated_by` 为本包新增 `NOT NULL REFERENCES users(id)` 且无 SET NULL（草稿必有编辑人）；spec R2.1.1 沿用 0025 与本包 DDL 两处口径分开写，修订书 C6 同步拆分 | R2.1.1；R2.2.2；修订书 §3.2/§7-C6 | AC-RB02；EVID-02 |
| V32-02 | `index:null`「恰三字段」与 `skip_serializing_if` 省略、openapi `type:integer` 冲突；「信封不得改形」与新增顶层键冲突 | ① `details[]` 统一为**实际可序列化形态**：元素恒含 `field/reason` 两键，仅数组行级错误额外含整数 `index`（非行级该键被 `skip_serializing_if` 省略，**不输出 `"index":null`**；openapi `index:{type:integer}` 非 required，省略合法），禁止 `current` 等白名单外第四字段；全文 `index:null` 示例与「恰三字段」措辞按此改写。② 信封按复审推荐方案**显式登记扩展**：`ErrorBody`（`crates/app/src/error.rs:29-42`，V33-N5 更正旧引 29-39）在基线七字段外**新增两个可选顶层整数键** `current_draft_revision?: i64`、`current_version?: i64`（均 `#[serde(skip_serializing_if="Option::is_none")]`），同一 PR 扩展 `IntoResponse`/对应 `AppError` 变体载荷并在 `contracts/openapi.yaml` `Error.properties` 登记为 integer 可选属性；R4.0.1 删除绝对化「不得改形」，改为「除本规格显式登记的两个可选键外不得改形」。不采用响应头/塞 details 的替代方案（整数版本语义不进 `FieldError`） | R1.2；R3.1.1；R3.8.3；R4.0.1；R6 AC-RB03-02/04、AC-LEGACY-03 | openapi `Error.properties` 同 PR 登记（契约评审项，无独立 AC 号）；EVID-05 |
| V32-03 | `scene_key` DDL 缺 CHECK 却要求直插 23514；`b2b_ro` 查 `salesperson_invites` 42501 写错（0003 已授 SELECT）；`has_table_privilege` 斜杠特权串非法；CI 升级段误称仅 1..25 | ① 0033 DDL 补 `ck_salesperson_invites_scene_key`（`scene_key IS NOT NULL AND char_length(scene_key)=22 AND scene_key ~ '^[A-Za-z0-9_-]{22}$'`，合法键为 **22** 字符 base64url；21/23 字符直插由该 CHECK 报 23514），AC-SUN2-01 的 23514 由该 CHECK 支撑；② 删 42501 错误预期，改为 0003:194-198 已授 `b2b_ro` SELECT（V33-N5 行号复核）、本包 GRANT 不回收，负向用例只保留两张新缓存表与写特权；③ `has_table_privilege` 改为每特权一行（`'SELECT'`/`'INSERT'`/`'DELETE'` 分别断言，可 `AND` 连接），删除 `'SELECT/INSERT/DELETE'` 斜杠串；④ R2.1.6 改为 CI 终态 assert 已到 **0030**（ci.yml:319 为 0030 assert），升级作业已覆盖 26/28/30 段与 `0027_future_upgrade_assert.sql`/`0029_future_upgrade_assert.sql`（ci.yml:1119-1120、1198-1200、1322-1328；V33-04 复核：0030 段二次幂等在 L1329-1332，新插入点为 ci.yml:1332 之后），0031–0034 按 R2.1.6 修正模板在 **ci.yml:1332 之后**追加（V33-04 再修正；不存在 `0030_future_upgrade_assert.sql`，不得引用） | R2.1.4/R2.1.6；R2.3.1；R2.3.4；R6 AC-SUN2-01/AC-RB02-03 | EVID-02/03/12 |
| V32-04 | F1 迁移顺序互斥；M2 验收依赖 M3 端点；E5 双路径且漏密码/幂等；E0-1/2 认证先后互斥 | ① R5.1 与 R7.4-2 统一为**唯一顺序**（旧「迁移在 F1 前」句作废）：**① 入口/网关先置 F1 `rolling`（配置写 503）→ ② 注入密钥环/HMAC/PUBLIC_BASE_URL 确认 → ③ `b2b-migrate` 到 34 + 全部终态 verify → ④ P1 带外 SQL（直连 DB，不经 HTTP 栅栏）→ ⑤ 新镜像滚动 → ⑥ 冒烟（ready/E11/E15/E0 未认证 410）→ ⑦ 栅栏 off → ⑧ 录草稿/发布**（另含步骤 0 签署门禁、⑨P11、⑩P1 收尾）；迁移为加性兼容、不要求 F1 解除；② AC-CI-01③（七函数 `--include-ignored` 全绿）从 **M2 移到 M3**（M2 只验①②④：CI env/负向 grep/授权变异），M3 端点与迁移同批交付后跑③并归档 EVID-12；③ E5 路径唯一冻结为 **`POST /api/v1/admin/settings/miniprogram/test`**（删除 `/miniprogram/sun-code-preview` 第二路径，太阳码预览是其 `checks=["sun_code_preview"]` 分支），整端点补齐 `Idempotency-Key` 必填与 `current_password`+`confirm=true`（限频同 R1.2）；④ E0-1/E0-2 为 route 层中间件最前置、**匿名（未认证）同样 410**（先于 `AuthedSession` 与 body 解析，删去「Staff 认证后」限定）；E0-3 须解析 JSON body，坏 JSON 走基线 400 `JsonRejection`，410 仅作用于解析成功的 body（NB-04）。**V33-03 再修正**：F1 栅栏 on 期间 E0 等配置写先验 **503**（与 R1.5「栅栏 on 优先 503」一致），E0-1/E0-2 匿名 410 冒烟断言移到 R5.1 步骤 7 栅栏 off **之后**（见 R0.7/R5.1/R7.4-2） | R1.1；R1.4；R4.1-E5；R5.1；R7.2/R7.3/R7.4；R6 AC-CI-01/AC-LEGACY-01/02 | EVID-10/12 |
| V32-05 | 登录反查 SQL 用未定义 `:derived_user_id` 且循环依赖；AC-RB06-04 误插 users 撞 `users.openid`；23505 未按约束名分流；非生产 phone-only 未定；AC-CI-01② grep 写死接收者误伤 | ① R3.8.1 顺序定稿：事务外 `code2Session` 得 openid → 事务内按 openid 取 `pg_advisory_xact_lock` → **第 0 步纯计算占位 `P=concat('wx:',:app_id,':',encode(digest(concat(:app_id,':',:openid),'sha256'),'hex'))`（无 `:derived_user_id` 参数）→ 第一步查 `wechat_user_bindings(app_id,openid)` → 第二步未命中则 `SELECT id FROM users WHERE openid=:P` 得可空 `user_id` → 第三步 `user_id` 非空才查 `identities(user_id,'customer')`**；三者皆无才按 users→identities→bindings 最小 INSERT；users 已存在则复用 `user_id` 只补 identity/binding，禁止重复 INSERT users；② AC-RB06-04 按「绑定存在 / 仅 users+identity 缺绑定 / disabled / 三者皆无」四预置重写，不构造必撞 `users_openid_key`（`users.openid` UNIQUE 自动约束名）的插入；③ 23505 按 `DatabaseError::constraint()` 约束名分流：`wechat_user_bindings` 唯一约束→按 (app_id,openid) 重查绑定，`users_openid_key`→按 P 重查 users 再幂等补齐，`identities_user_id_kind_key`→按 (user_id,'customer') 重查，其他/非 23505 不重试；先 rollback、新事务重查、总尝试 ≤3、超限 500；④ phone-only 登录（`MiniLoginBody{phone}`，customer.rs:20-23）在**所有环境**（含非生产、test-support 桩 provider 开启时）按安全默认一律 **403 `AUTH_MINI_PHONE_LOGIN_DISABLED`**（非生产也不开放；非生产仅 `test:` 前缀 `code` 走桩，联调走微信沙箱/固定测试 openid 夹具，不另开手机号直登口子）；⑤ AC-CI-01② 改为**接收者无关的负向 grep**：禁自由函数 `config::is_production(`/`crates::app::config::is_production(` 声明与调用、禁 `APP_ENV` 与 `"production"`/`"prod"` 字面量直接 `==`/`!=`；允许 `config.environment`/`state.environment`/`environment`/`self.environment` 任意接收者调 `.is_production()`（health.rs:40、customer.rs:155 等不再被误伤） | R2.6.1；R3.8.1/3.8.3；R6 AC-CI-01/AC-RB06-04/05 | EVID-09/12 |
| V32-06 | 不存在类型 `PaymentRuntimeSnapshot`/`Clock.now_utc()`；修订书 `§4.3-4.5` 引用错；EVID-02/03 归属交叉；修订书漏 `AGENTS.md:396` 替换；E0-1/2 认证先后；AC-LEGACY-03 reason_code/details 二选一；settings.rs 行号 | ① 全文类型更正：支付配置真实类型为 `PaymentConfig`（`crates/app/src/config.rs:44-66`）与 `WechatpayConfig`（`crates/adapters/src/payment/wechat.rs:52-71`；V33-N5 闭合行更正），运行期租约是 `PaymentLease` 的字段（无 `PaymentRuntimeSnapshot` 类型）；时钟端口方法为 `Clock::now()`（trait 在 `crates/core/src/clock.rs:10-12`、`now()` 声明 L11；`SystemClock` 实现 L14-22；V33-N5 行号更正），无 `now_utc()`；② 修订书「§4.3-4.5」改为「**§4 第 3–5 项**」（§4 是编号列表而非子节）；③ EVID 归属以修订书 C5-6 为准统一：**EVID-02 = 迁移 assert 与 CI 证据**（含 0031–0034 verify/upgrade assert、`EXPECTED_SCHEMA_VERSION`，**末尾含 CI 授权变异测试（删 REVOKE/GRANT 必被 assert 捕获）的运行与失败证据**）；**EVID-03 仅为 GRANT 矩阵真实 SET ROLE 攻击输出**（42501/42703 逐条、0 行证据，**不再含授权变异测试失败证据**），两者不再交叉引用；EVID-13② 补 **P11 真实/沙箱商户小额支付/退款全链路联调记录**；④ 修订书 §6.4 增补 `AGENTS.md:396`（B3/S6 权限段）中 `permission.change.denied` 动作名替换为 `permission.change`+`change=grant_delegation_denied` 的精确合入条目；⑤ E0-1/2 统一未认证也 410（同 V32-04）；⑥ AC-LEGACY-03 收敛为一种响应形状：410 顶层 `code` 固定 `SETTINGS_LEGACY_WRITE_REMOVED`，逐字段定位只放 `details[]`（`field/reason`，行级带 `index`），**不另设顶层 `reason_code`**（响应 `details[].reason` 固定单串 `payment_fields_require_draft_publish_flow`；机器主码 `reason_code` 仅在审计载荷，V33-05 消除旧「闭集」措辞与单串的冲突）；⑦ `UpdateShopSettingsBody` 行号更正为 `routes/settings.rs:33-41`（handler `update_shop_settings` 为 L97-115，`Json(body)` 在 L101） | R1.2/R1.4；R2.3；R3.3/R3.4.3；R6 AC-LEGACY-03；修订书 §4/§6.4/§7；R6.3 | EVID-02/03/13② |

## R0.7 V33-01～V33-05 处置总表（v3.4 定向核验勘误索引；逐行号映射见 R10.7）

| 编号 | v33 定向核验结论 | v3.4 处置（合并重写，旧句已删/改） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| V33-01 | 登录 SQL 引用 `wechat_user_bindings.status`（该表无此列，必报 42703）；约束名未写全；AC-RB06-04 缺「绑定有效但身份 disabled」子例 | ① 第一步改为 `wechat_user_bindings b JOIN identities i ON i.id=b.identity_id`，状态取 `i.status`（绑定表列闭集 `id/app_id/openid/unionid/user_id/identity_id/last_login_at/created_at`，以 R2.4 DDL 为真源）；② 约束名全文写 **`wechat_user_bindings_app_id_openid_key`**（R2.4 `UNIQUE(app_id,openid)` 的 PG 默认名），23505 重查同样走 JOIN；③ AC-RB06-04 增 ①b 子例（绑定在、identity disabled → 403 `IDENTITY_DISABLED`）；④ 修订书 C8 同步 | R3.8.1 步骤 3/4/8；R2.4；R6 AC-RB06-04/05；修订书 §7-C8 | AC-RB06-04/05；EVID-09；`factcheck_v34.py` 列/约束断言 |
| V33-02 | bump 后 stale 会话首请求被误写为 403；基线 `ensure_usable` 对 stale 返回 `AuthRequired`（identity.rs:639-641，单测 :1482-1485 已断言），映射 401 `AUTH_REQUIRED`（core/error.rs:338/399） | R1.3-NB14 与 AC-AUDIT-03 统一改为**首请求 401 `AUTH_REQUIRED`**，并写明每请求经 `SessionView::ensure_usable`（identity.rs:635-644）+ 会话 SQL JOIN（sessions.rs:120-135）实时比对；403 `IDENTITY_DISABLED` 仅限身份停用 | R1.3-3；R6 AC-AUDIT-03 | AC-AUDIT-03；EVID-13①；脚本 stale 映射断言 |
| V33-03 | R5.1 步骤 6 与 R7.4-2 ⑥ 在栅栏步骤 7 off 前要求 E0 未认证 410，与 R1.5「栅栏 on 优先 503」（L1102 一带）互斥 | 唯一顺序定稿：F1 **on 期间所有配置写（含 E0）验 503**；步骤 7 栅栏 **off 之后**验 E0-1/E0-2 匿名 410、E0-3 支付特征 410；R5.1 步骤 6/7 与 R7.4-2 逐字同步，R0.6 V32-04 行加再修正注记 | R1.5；R5.1 步骤 6/7；R7.4-2 | AC-LEGACY-01/02、AC-RB01-01；EVID-10/11 |
| V33-04 | CI 模板臆造 `migrations/verify/0030_future_upgrade_assert.sql`（实际仅 0027/0028/0029，0029 硬编码 v_count=30）；插入点写 ci.yml:1328 会切断 L1329-1332 的 0030 二次幂等段 | ① 删除默认 `(NN-1)_future_upgrade_assert.sql` 引用，future 文件仅在该版本确有时执行；② 0031–0034 插入点统一为 **ci.yml:1332 之后**（L1322 grep、L1326 版本串、L1327 upgrade assert、L1328 0029 future、L1329-1332 二次幂等）；③ 新阶段模板＝版本串 + 本版本 `NN_upgrade_assert.sql` + 二次执行 `[]`；R2.1.6 与修订书 C5-4 同步 | R2.1.6；R5.1 步骤 3；修订书 §7-C5-4 | AC-CI-01；EVID-02；脚本 ci.yml 锚点断言 |
| V33-05 | 同批笔误：AC-LEGACY-07/08/09 的 `reason_code` 未标审计语境（与 AC-LEGACY-03「响应无顶层 reason_code」表面冲突）；R0.6-V32-06 ⑥ 括号「details[].reason 闭集」与固定单串冲突；R1.4 缺纯 group/query 触发的 details 条目；修订书 C6 误写 `app_secret_drafts` 为「0031 新表」（实为 0032） | ① AC-LEGACY-07/08/09 的 reason_code 统一加「**审计（Staff 已认证时）**」前缀，响应形状同 AC-LEGACY-03；② 删改「闭集」措辞为固定单串+审计主码分离；③ R1.4 补 `{"field":"group"}`/`{"field":"query.group"}` 定位条目；④ 修订书 C6 改「**0032 新增表**」 | R1.4；R6 AC-LEGACY-03/07/08/09；R0.6 第 6 行；修订书 §7-C6 | AC-LEGACY-03/07/08/09；EVID-10 |
| 非阻断 N1–N5 | L1273 主体；R7.4-3 旧「R5.1-6」；R2.3.4 `L525→L535`；ErrorBody `error.rs:29-42`、Clock trait `clock.rs:10-12`、0003 GRANT `194-198`、PaymentConfig `44-66`/WechatpayConfig `52-71`；R10.5 L1591 不存在的「§8 契约同步句」引用 | 全部按报告第四节就地更正（修订书 C5-3 同删无据「/恒假」、C2 行号、§6.1 提取器顺序注保留）；R10.5 为 v3.3 历史映射，仅修正错误引用文本，其 v1.2 行号列作为历史索引保留 | 见 R10.7 非阻断行 | 脚本扩展锚点断言 |

## R0.8 SRE-T1～SRE-T8 处置总表（v3.5 引入 SRE 条件；v3.6 按 H-02/H-03 更正 T6/T7 取值口径；行号以 v3.6 定稿实测，见 R10.8）

> 来源：`EVID-01-ops-signoff.md`（运维/SRE 2026-12-28「有条件同意」，条件全文 SRE-T1～SRE-T8）。按修订书 §1.2-2，条件已在本 v3.5 与修订书 v1.4 正文并入升版，待 LEO/安全/运维三方对新版与新哈希重新「同意」后生效。落地验收只挂接既有 AC 与 EVID-01～15（在既有 AC 下增加子用例，不新增 EVID 编号、不建平行条件清单）。

| 编号 | 运维/SRE 条件摘要 | v3.5 处置（合并重写，旧句已删/改） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| SRE-T1 | 0033 `scene_key` 直接 `SET NOT NULL` 无默认值会破坏 `0003_catalog_pricing_assert.sql:113-126` 既有预期（00000/23505/23514 变 23502）、阻断旧镜像插入与夹具；新邀请写入契约缺失 | ① 0033 为 `scene_key` 增加与回填公式逐字节相同的列 `DEFAULT`（`replace(replace(rtrim(encode(gen_random_bytes(16),'base64'),'='),'+','-'),'/','_')`），保留 NOT NULL、具名 CHECK 与唯一索引，**不回改 0003**：旧代码原样 INSERT（`customers.rs:1181-1215`）与 `0003_catalog_pricing_assert` T4a/T4b/T4c 原样在 DB34 通过；② 新代码创建邀请**恒写 `token + scene_key`**，`uq_salesperson_invites_scene_key` 23505 有界重试（≤3，回滚后重生成，不跨客户复用）；③ 0033 显式 `lock_timeout='3s'`/`statement_timeout` 与上线前行数预检、超限中止窗口；④ 基线夹具 `customer_security.rs:2106-2107` 依赖列默认或显式写 `scene_key`（新代码夹具适配），0003 仅保留终态 assert（仓库无 0003 阶段断言文件，不引用不存在的文件） | R2.3.1；R2.3.4；R3.7.1；R5.1 步骤 3/5；AC-SUN2-01；AC-RB02-01 | AC-SUN2-01、AC-RB02-01；EVID-02/11 |
| SRE-T2 | 0031 `count(*)=6` 恒假；「无组持新权限」可变态写进可重跑终态断言与 P1 授权冲突；CI 阶段目录/版本串格式/`SET ROLE` 资格/迁移器伪单事务须改对 | ① 终态断言改为对 `app_secrets_name_check` 唯一行 `pg_get_constraintdef` 提取全部字面量并与 6 名闭集精确比对（可执行 DO 块）；②「无任何组持 `settings.credentials.manage`」移出终态 assert，仅保留在 `0031_upgrade_assert.sql`（CI 升级 job 版本 31 未授权时）与 P1 首次带外授权前置检查；③ P1 首次实际 SQL 授权唯一时点＝R5.1 步骤 4（M1-4 只核验/冻结组 ID、名单与脚本参数，不执行授权 SQL）；④ CI 阶段写明累积目录 `/tmp/migrations-00NN-real`（含 `0001..00NN`）+ `MIGRATIONS_DIR`、非补零 `执行 \[31\]`、展开写全的版本串 `seq -s, 1 31` 生成的完整整数串、四位文件名 `0031_upgrade_assert.sql`～`0034_upgrade_assert.sql`，修正 L283 段首旧括号行号；⑤ 生产 verify 角色：对象/迁移检查由 `b2b_migrator`/属主/DBA 执行，`SET LOCAL ROLE b2b_ro` 负向证据仅超级用户或显式授予目标角色成员资格的受控核验角色执行（基线 `b2b_migrator` 未被授 `b2b_ro`，`10_bootstrap_roles.sh:43-45`），R5.1 写 `count(*)/max(version)` 与 1..34 完整串，禁 `dirty`；⑥ 迁移器真实边界：`migrate.rs:192-210` 为「文件内 COMMIT 后另发 INSERT `schema_migrations`」、无 advisory lock（`:27-28`），本包不改执行器，正文删除「单迁移单事务」原子宣称，改为生产迁移**单执行者部署锁**、断连/超时后先核对对象与台账、禁止未核查重跑非幂等 DDL | R1.3-2/5；R2 序言；R2.1.4；R2.1.6；R5.1 步骤 3/4；R5.2；R6.1；R7.1 M1-4；AC-RB02-01/05、AC-CI-01；rev §7-C5 | AC-RB02-01/05、AC-CI-01；EVID-02/03/12 |
| SRE-T3 | readiness 把日志标签写成响应体；检查项名 `db/migrations` 错；`schema_migrations` 无 `dirty` 且应 `max(version) >= EXPECTED`；`fence` 项必须恒 up | ① 保留 secrets 判定本体（仅 active `app_secrets` 全行 `key_version` 是否被完整密钥环覆盖、不解密、空豁免集、排除草稿/缓存/公钥/绑定表、单字段解密失败仍 200）；② 删除「响应体含 `active_key_version`/`missing_key_versions`」：HTTP 响应保持基线 `Readiness{status,checks:[{name,status,detail?}]}`（`core/health.rs:17-22,52-66`），生产 detail 仅通用串「凭据密钥环不完整」，两版本字段只在告警日志（`state.rs:1213-1216`）并配非秘密计数指标（无敏感标签）；③ 检查项名 `database`、`schema`；`schema` 谓词 `max(version) >= EXPECTED_SCHEMA_VERSION`（`pg.rs:241-255` 逻辑不动，旧镜像期望 30 在 DB34 仍 ready 200），删除「无 dirty」与 `schema_migrations.version=34`；④ `fence` 项 `status` 恒 `up`、`detail` 回显 `mode=off/rolling/rollback`（或独立非聚合字段），F1/F2 下 ready 仍 200，聚合 503 仅由 database/schema/secrets 失败触发 | R1.5；R2.6.2；R3.9；R4.1 E12；AC-RB02-01；AC-RB07-02/03；EVID-13②；rev §5 | AC-RB07-02/03、AC-RB02-01；EVID-13② |
| SRE-T4 | `PUBLIC_BASE_URL` 正则与 prose 不一致、缺默认端口归一；metrics 404 断言撞 Nginx 403 且缺分层；CSP/HSTS/nosniff/HTTPS 跳转网关责任丢失；`TRUSTED_PROXY_HOPS` 缺拓扑/算法/`ConnectInfo`/防绕过 | ① `PUBLIC_BASE_URL` 与 `notify_url`/`refund_notify_url` 统一「正则初筛 + URL 解析器 canonical origin」：去根 `/`、默认端口归一（https 去 `:443`、http 去 `:80`）、拒 userinfo/query/fragment、主机标签合法（无空/连续点/首尾点/首尾连字符）、端口 1–65535、scheme/host 小写；生产仅 https，非生产 http 白名单 `127.0.0.1`/`localhost`；② `/metrics` 三层断言：直连 app `APP_BIND`（8080）→ 404 `NOT_FOUND` JSON；公网域名/网关/仓库 Nginx → 非 2xx（冻结策略允许 403，仓库 Nginx 现状即 403，禁为凑 404 删 deny）+ 非 Prometheus 文本且未被代理到 9090；内网授权源直连 9090 → 200 仅冻结标签白名单（route 仅路由模板，R3.9-7）、非授权源不可达；③ 恢复外部网关责任边界：默认外部生产网关终止 TLS（443，证书签发/续期/更换责任）、下发 HTTP→HTTPS 跳转与 CSP、HSTS、`X-Content-Type-Options: nosniff`、`frame-ancestors`；内网跳转仅受信私网，禁公网绕过直达 Nginx 80/app 8080；如改为仓库 Nginx 终止 TLS 须改 `deploy/nginx/nginx.conf` 与 compose 模板；P10 给冻结 CSP 基线并用 `curl -I` 留证入 P10/EVID-13②；④ `TRUSTED_PROXY_HOPS`：写清代理拓扑、右侧可信 CIDR、从 socket peer 起的逐跳取址算法（右端跳过可信代理、遇不可信即取该地址）、基线 `server.rs:119` 为 `axum::serve(listener, app)`（仓库零 ConnectInfo 用法），本包改为 `.into_make_service_with_connect_info::<SocketAddr>()` 并接入统一受信客户端地址提取器，所有同 IP 限流/审计共用该提取器、按实际层数配置（不得默认盲用 1）或改为外层网关直连 app 单跳、安全组允许仅受信上游；AC-V4A-05 补两级真实代理与绕过不可达用例 | R2.6.1；R3.1.4；R3.2.2；R3.7.2；R3.8.1-5；R3.9-6；R4.1 E12；R5.3；R7.3；AC-RB03-01；AC-RB07-03；AC-V4A-05；D10；P10；EVID-13② | AC-V4A-05、AC-RB07-03、AC-RB03-01；EVID-09/13② |
| SRE-T5 | 回滚前置核对错位；回滚收尾缺 F2=off；栅栏「热加载」含糊且旧镜像只网关可执行；E2-V 契约（revision_no/active_revision/payload、body 闭集、details 两键）；E2-V 失败/409/5xx 停止条件与 break-glass；F2 期间在途支付/退款未排空；跨副本收敛缺失 | ① 栅栏唯一机制冻结：网关原子 reload 主开关 + 应用启动读取 env 滚动重启生效（无进程内热加载）；旧镜像阶段仅网关执行 F1/F2；逐实例直连核验（F1 on/off、F2 on/off 均逐实例查 ready fence 模式与写探测）；② R5.2 重排：Step 0 只读预检（env 商户身份/凭据完整性/PEM 文件可读与权限 0400/证书序列号与私钥匹配/APIv3 双窗口/回调 URL 规范含旧二进制只读 `PAYMENT_NOTIFY_URL`）全部前移到 F2/E2-V 之前，失败只走关闭在线支付止血；Step 1 F2 + 暂停并排空在途 prepay/渠道退款外呼（写清放行条件）；Step 2 E2-V（409 重读版本重试上限、超时/5xx 停止条件、执行人）；核验全实例快照 offline=false 后回退固定 digest；Step 4 break-glass（网关阻断新支付发起 + 单事务 `online_pay_enabled=false, version=version+1` + 应急审计，不改 `locked_*`）；③ 回滚完成后恢复 F2=off 并验证 shop/trade 非密写入，写明稳定态=在线支付关闭、重开须另批、旧镜像 PUT 会恢复旧直写；④ E2-V 契约：`revision_no = max(revision_no)+1`、`active_revision` 指向新插入行（E2-P 同步改为不再写 `active_revision=draft_revision`）、payload 恒为完整非密 payment 快照（含 `online_pay_enabled=false` 与允许的秘密引用对象，E2-X/E2-R 可安全回置）；body 闭集恰四键 `{expected_version,reason_code,confirm,current_password}`，`Idempotency-Key` 仅请求头；AC-E2V-01 details 改两键 `{field,reason}` 并冻结 `confirm` reason=`required`、`reason_code` reason=`invalid`；AC/EVID-11 补连续两次 E2-V、E2-V→E2-X、E2-V→E2-R→E2-P、E2-V→E2-P 无 23505 与 break-glass 演练；⑤ 跨副本自动收敛：每消费者取 lease 前轻量版本校验（≤每 5s 一次）+ 后台 5s 轮询 + 本地提交触发，单调替换，SLA ≤15s，指标 `config_snapshot_version`/`config_snapshot_lag_seconds` 告警；E6 在栅栏下 503 时靠自动收敛/逐实例重启；EVID-11 双实例实测 | R1.5；R3.1.1-4；R3.1.5-8 及 payload 不变量；R3.2.2；R4.1 E2-V；R4.2.3；R5.1 步骤 6/7；R5.2 全段；R5.3；R6.1；AC-RB01-02；AC-E2V-01；EVID-11；rev §6.1/C7 | AC-RB01-02、AC-E2V-01、AC-RB03-05/06；EVID-11 |
| SRE-T6 | `PAYMENT_GATEWAY=disabled` 在 DB 模式无落点、未接快照/门禁；基线 `DisabledGateway` 回调 401、查单假 Pending | ① **（v3.6 按 H-02 更正触发源）** `ConfigSnapshot` 新增进程级 `gateway_disabled: bool`，由**独立新 env `PAYMENT_OUTBOUND_BREAKER`（闭集 `on/off`，默认 `off`）**唯一驱动（DB/env 两模式均承载、最高优先，不入库不热改）；`PAYMENT_GATEWAY` 仍按基线三值（`local/disabled/wechat`）装配网关，出站熔断不改变其取值，生产固定显式 `PAYMENT_GATEWAY=wechat`；熔断命中返回 **422 `PAYMENT_CAPABILITY_NOT_READY`**（新 prepay 与新渠道退款发起在事务/外呼前被拒），**保留**当前有效凭据下 E15 验签解密入账、E14 查单与退款查询/对账（因仍装配真实 `WechatpayClient`）；② `PAYMENT_GATEWAY=disabled` 保持基线 `DisabledGateway` 完整禁用语义（回调恒 401 `local.rs:374-380`、查单伪造 Pending `local.rs:360-371`、prepay/退款 422 `AppError::PaymentChannelDisabled`），**不得用作出站熔断**，如运维决定使用须书面披露副作用与对账/恢复条件；③ AC-SNAP-02/EVID-11 增 DB/env 两模式实测（`PAYMENT_OUTBOUND_BREAKER=on` 下新 prepay/退款 422，E15 回调 200 入账、E14 真实查单；`PAYMENT_GATEWAY=disabled` 下 401/假 Pending/422 对照） | R0.9 H-02；R3.2.1；R3.2.2；R3.4.5；R4.0.2；R5.2 止血；AC-SNAP-02；EVID-11；D2；rev §2-5/§8.1 | AC-SNAP-02；EVID-11 |
| SRE-T7 | D10 错引 `R9.2`；P10 晚于 R5.1 消费 `PUBLIC_BASE_URL`/解栅栏/发布支付；P11 被「沙箱或小额」稀释；首绑后缺显式开启/流量隔离/失败回关；R5.1 缺 `CUSTOMER_OWNER_GROUP` 授予、M1-4 与 R5.1-4 授权时序冲突 | ① D10 更正为 `R9.1-4`；P10 前移至 R5.1 步骤 1/2 之前的 M4 部署前置（M1–M3 可并行准备，不阻塞编码），清单补齐环境套数/隔离、`APP_ENV=production`、正式 `PUBLIC_BASE_URL`（https 443 canonical）、`PAYMENT_GATEWAY=wechat` 显式值（闭集 `local/disabled/wechat`，严禁 `off`，生产缺省/留空即 `Disabled`）与 `PAYMENT_OUTBOUND_BREAKER=off`、官方 `PAYMENT_API_BASE` 域名、TLS/CSP/HSTS/nosniff/HTTPS 跳转（SRE-T4）、公网回调可达且 `/api/v1/callbacks/` 不被拦、出口 IP 白名单、可信代理链与 `TRUSTED_PROXY_HOPS`/直连限制、`/metrics` 公网拦截与内网抓取证据；R7.4-3 只保留结果复核/留证；② P11 全口径统一为**真实微信商户号 0.01 元（1 分）支付→查单 E14→支付回调 E15→退款→退款查询/退款回调**全链路（删「沙箱或真实/真实或沙箱/小额」稀释），沙箱/桩只作前置自测不替代 P11；证据记脱敏单号、金额分=1、状态流转、`payments.config_version`、验签通过、幂等与审计；③ R5.1 步骤 8 首绑保持 `online_pay_enabled=false`；新增步骤 9：P10 通过后进入受控 P11 窗口（仅批准测试客户 `customers.online_pay_enabled=true` 并隔离非测试客户或在线支付维护窗口）→ 经 E2-P 显式发布把店铺 `online_pay_enabled=true`（密码/幂等/attestations/CAS 同常规）→ 真实 0.01 元 P11；失败立即回置 false（E2-P 优先，故障走 T5 break-glass）并验证支付发起被拒、中止 P1 收尾/上线放行；通过后按批准开放目标客户；④ 新增步骤 10：在 R1.3-4 收尾事务前，按 R1.3 同一受控带外脚本为 `CUSTOMER_OWNER_GROUP` 授予该码并写审计、对成员 Staff identity_id 做 UPSERT bump、查证客户组持码且实施组尚未撤码；步骤 11 才执行 R1.3-4 收尾；M1-4 改为只准备/核验组 ID、名单与脚本参数，唯一首次授权在 R5.1 步骤 4 | R1.3-2/3；R5.1 步骤 8–11；R7.1 M1-4；R7.4-2/3；D10/D12；R9.1-4/5；AC-RB07-03；EVID-13② | AC-LEGACY/T 相关；EVID-13② |
| SRE-T8 | rewrap 未先全实例切新 active 密钥环；rewrap 工具/落点/角色未定；PITR 未强制先关 `online_pay_enabled`、未隔离旧库、误把幂等列入可重建缓存、缺微信资金/退款/outbox 对账 | ① rewrap 硬顺序前补「生成新主密钥 N → 部署 active=N 且旧版本入 `OLD_KEYS` → 滚动重启全实例并逐实例确认新环生效 → 在 F1 rolling 或等价秘密写静默窗口内 rewrap（默认 `--include-drafts=true`，false 仍要求草稿表空）→ 双表 `key_version <> N` 计数为 0（`:active`=N 并断言等于部署 active 版本）→ readiness secrets up、跨实例抽样解密与新写验证 → 才从 `OLD_KEYS` 移除旧版本并滚动重启」；② rewrap 工具登记为本包交付 bin/package 与镜像内路径、运行 env、DB 权限（双表 SELECT/密文与版本列 UPDATE；TRUNCATE 用属主/`b2b_migrator`）、按 `(key_version,nonce)` CAS 或行锁分批、默认/上限批次、断点续跑幂等与退出码、每行新 12 字节 nonce、各自固定 AAD、`--dry-run` 仅计数；③ 缓存白名单：只许 `TRUNCATE wx_token_cache`/`wx_sun_code_cache`（属主/迁移角色），**`idempotency_keys` 是持久去重记录不是缓存、严禁 TRUNCATE**，并写明 PITR 回退 24h 幂等窗口后的重放阻断/人工对账；④ PITR 恢复顺序按现行 R5.2 Step 1–12 执行（唯一编号清单见 R5.2 Step 6 第 1–12 步，含 Step 7b）；**本条旧 PITR 链（含旧迁移前 bump 与旧授权时序）仅历史追溯、已作废**，不得作为执行依据，旧落点已删除；⑤ EVID-14/EVID-15 扩展归档 | EVID-14/15；rev §4 第 4–5 项、§5-6、C3/C4（旧 PITR 链落点已删除） | EVID-14、EVID-15 |
| 边界 | Prometheus/Alertmanager 未部署、备份基础设施属运维实施项 | 写成上线门禁与证据要求（指标名、抓取目标、告警接入、值班接收渠道替换 `oncall-placeholder`、物理备份+WAL 归档能力），不扩为编码范围；见 R9.1-6、P10、EVID-13②、EVID-15 | R9.1-6；R5.1 步骤 9/10；R7.4-1；P10；EVID-13②/15 | EVID-13②/15 |
## R0.9 v3.5 安全复核 H-01～H-05 处置总表（v3.6 勘误；逐行号映射见 R10.9）

> 来源：`config-center-v35-security-check.md`（只读安全复核，结论「v3.5/v1.4 有硬错 H-01～H-05，字节不宜提交签署；全部属工程勘误，不需 LEO 新拍板」）。本 v3.6 与修订书 v1.5 按 H-01～H-05 与 §三 非阻断附注合并重写；旧句直接删改，不留互斥旧段。SRE-T1～T8 条件继续有效，仅以本表勘误后的口径为准；新增自动交叉校验（六条）写入 `/tmp/factcheck_v36.py`，结果见交付回报。

| 编号 | 安全复核问题摘要 | v3.6 处置（合并重写） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| H-01 | 迁移文件写成不存在的名字（把 verify 断言文件名前缀误当迁移文件名）；重试耗尽码旧写为带 `_ERROR` 后缀的 INTERNAL（不在码表）；PITR 表名写成不存在的 outbox 表名；0003 断言 T4b/T4c 归属写反 | 全局改引用 `migrations/0003_customer_catalog_pricing.sql:69-83`（verify 断言名 `0003_catalog_pricing_assert.sql` 不变）；23505 重试耗尽码改 **`INTERNAL`**；PITR 对账表改 **`outbox_events`**（`0001_init.sql:1007`）；按真实文件逐条更正：T4a 省略 `scene_key` 合法插入 00000、T4b 同 `token` 再插撞 `token` 唯一 23505、T4c 新 `token` + `share_target='poster'` 撞 `share_target` CHECK 23514；不存在的 0003 阶段断言仍不引用 | R0.8 T1；R2.3.1 标题/兼容段/新代码契约；R5.2 Step 6 PITR 对账；AC-SUN2-01 | factcheck_v36 校验 1/2/3/5；EVID-02/11 |
| H-02 | 用 `PAYMENT_GATEWAY=disabled` 做出站熔断却要求 E15 200 真实入账/E14 真查单，与基线 `DisabledGateway` 装配（`server.rs:18-30` L29）冲突 | 新增独立 env **`PAYMENT_OUTBOUND_BREAKER`（闭集 `on/off`，默认 `off`；其他值启动 `ConfigError`）**作为 `ConfigSnapshot.gateway_disabled` 唯一来源：DB/env 两模式最高优先，`on` 时仅拒新 prepay/新渠道退款发起（422 `PAYMENT_CAPABILITY_NOT_READY`），保留 E15 验签入账与 E14/退款查询对账（仍装配真实 `WechatpayClient`）；`PAYMENT_GATEWAY` 保持基线三值 `local/disabled/wechat`，生产固定显式 `wechat`；`disabled` 仍装配 `DisabledGateway`（回调 401、查单假 Pending、prepay/退款 422 `AppError::PaymentChannelDisabled`），不得用于熔断；PITR/止血用 `PAYMENT_OUTBOUND_BREAKER=on` 或网关阻断 | R0.8 T6；R3.2.1 `ConfigSnapshot.gateway_disabled`；R3.2.2-6；R3.4.5；R4.0.2；AC-SNAP-02；EVID-11；D2；R7.3-2；R5.2 Step 6；rev §2-5/§8.1/C7/C8 | AC-SNAP-02；EVID-11；校验 4 |
| H-03 | P10 写 `PAYMENT_GATEWAY` 值含 `off`（非法值启动 fail-closed），未写生产必须显式 `wechat`（未设/留空默认 `Disabled` 陷阱） | 删除 `off`；明确取值闭集仅 `local/disabled/wechat`；生产必须显式 `PAYMENT_GATEWAY=wechat`（未设/留空即默认 `Disabled`）；在 R5.1 前 P10、R5.1 步骤 2、R5.2 Step 0-2 与 Step 3、R9.1-4、D10 均写明显式取值核对，并与 `PAYMENT_OUTBOUND_BREAKER` 区分 | R5.1 前 P10；R5.1 步骤 2；R5.2 Step 0-2/Step 3；R9.1-4；D10；rev §1.2-1/修订记录 | EVID-13②/11；校验 4 |
| H-04 | R3.1.5 payload 不变量把 E2-R 数据源写死为 `active_revision`，与 E2-R 按 `target_revision_no`/`target_config_version` 取目标修订（R3.1.1-5）及 404 契约（R4.1）互斥；误称 E2-X「还原草稿」 | `E2-X` 明确为**丢弃草稿**：以 `active_revision` 指向完整 `payload` 的非密白名单值重置草稿；`E2-R`（回滚生成草稿）按请求的 `target_revision_no`（或 `target_config_version`）定位目标 `settings_revisions` 行（不存在 404 `NOT_FOUND`），把该目标行完整 `payload` 的非密白名单值拷入草稿；两者均不得改读旧 `settings_drafts.payload` 残片或拼零散键 | R3.1.5 不变量③；R3.1.1-5；R4.1 E2-X/E2-R；AC-E2V-01 | AC-E2V-01、AC-RB01-02；校验 6 相关（互斥扫描） |
| H-05 | AC-V4A-05 旧期望 `hops` 过大时采信伪造 XFF 左端，与 R3.9-11 ③「永不信任最左 XFF、失败关闭」互斥；「拒绝或最保守桶」二义 | 统一冻结算法：peer 不在右侧可信 CIDR 或 `hops=0` → 真实客户端＝socket peer；否则自右向左逐跳校验，遇不在下一受信 CIDR 的地址立即停止并取该地址（最右侧不可信地址）；列表为空/格式非法/跳数不足/越过 `hops` → **统一失败关闭：记 `client_ip_untrusted` 并拒绝请求 403 `FORBIDDEN`**，不回落任意 XFF、不采用伪造值；`hops=0` 时 `TRUSTED_PROXY_CIDRS` 默认空列表（两者皆缺省不报错），`hops>0` 且 CIDRS 为空或长度不等 → 启动 `ConfigError` fail-closed；AC-V4A-05 相应改写为「不采用伪造 XFF 值」 | R3.9-11 ②③；AC-V4A-05；R7.3-1 | AC-V4A-05；EVID-09/13②；校验 6 |
| 非阻断 | L892/L895 整段重复；Step 0-5 序列号措辞不可由私钥推导；Step 1 在途状态跨表混写；`revision_no` 查询漏 `WHERE "group"`；PITR 重录锁定边界；L478 的 PG 11+ 括注；hops=0 配套默认 | 删 1 行重复；序列号改为「`openssl pkey -pubout` 导出公钥与商户证书公钥 `openssl x509 -pubkey` 比对 + 商户证书序列号 `openssl x509 -serial` 等于 `PAYMENT_MCH_SERIAL_NO`」；`payments` 取 `('created','pending','unknown')`、`refunds` 取 `('pending','processing','unknown')` 分表；两处 `revision_no` 补 `WHERE "group"='payment'`；PITR 重录项加 `locked_*` 锁定约束边界；L478 改准「易失 `DEFAULT` 触发 `ADD COLUMN` 重写表体 + `SET NOT NULL` 全表扫描」；R3.9-11 ② 补 hops=0 默认空 CIDR | R2.3.1 L478；R3.4.5 去重；R5.2 Step 0-5/Step 1/Step 2/PITR；R3.9-11 | R10.9；selfcheck_v36 |

## R0.10 运维复评残余条件处置总表（H-T2、H-T4、H-T5、H-T6、H-T7、H-T8；v3.7 并入；逐行号映射见 R10.10）

> 来源：`EVID-01-ops-signoff-v2.md`（运维/SRE 对 v3.5 的定向复评，2026-12-28）。按修订书 §1.2-2，6 组残余条件在本 v3.7 与修订书 v1.6 正文**合并重写**并入升版，待三方对新版与新哈希重新「同意」后生效。**错误码定案（LEO 2026-12-28 确认）**：保持 R4.0.2 的 **39 码闭集**，不新增 出站熔断专用错误码；熔断复用既有 422 `PAYMENT_CAPABILITY_NOT_READY` + `details:[{field:"gateway",reason:"breaker_on"}]`。

| 编号 | 运维复评残余条件摘要 | v3.7 处置（合并重写） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| H-T2 | 0031 终态文件含 `SET ROLE` 第 5 项却由无成员资格的 `b2b_migrator` 执行；CI 版本串字面含省略号自相矛盾 | ① 写死采用「具备资格会话执行独立脚本」方案：终态 `0031_settings_credentials_closure_assert.sql` **只含 R2.1.4 第 1～3 项**（对象/6 名闭集/ACL），由 `b2b_migrator`/属主/DBA 执行；第 5 项 `SET LOCAL ROLE b2b_ro` 负向攻击 SQL **不属终态文件内容**，为独立脚本/独立会话，仅由超级用户或显式 `GRANT b2b_ro TO <核验角色>` 的受控核验角色执行（`SET ROLE` 本身成功为独立前置断言，只捕获目标语句 42501/42703），证据归 **EVID-03**；R1.3-5、R2.1.4、R5.1 步骤 3、R6.1-1 四处枚举一致；不修改 `b2b_migrator` 授权；② CI 模板版本串删除 `1,2,3,...` 省略号字面：用 `psql -Atc "SELECT string_agg(version::text, ',' ORDER BY version) FROM schema_migrations"` 与 `seq -s, 1 NN`（NN=31/32/33/34）逐值比较，模板/AC/修订书同口径 | R1.3-5；R2.1.4；R2.1.6 ③；R5.1 步骤 3②④；R6.1-1；AC-CI-01④；rev C5-3/4/6 | AC-RB02-01/05、AC-CI-01④；EVID-02/03 |
| H-T4 | `TRUSTED_PROXY_HOPS` 缺省一处 1 一处 0；`/metrics`「仅 route 标签」与基线标签冲突；回调尾 `/` AC 与规则互斥 | ① R1.3 限流段统一 **`TRUSTED_PROXY_HOPS` 代码缺省 `0`**（不信任 XFF、真实客户端＝socket peer、CI 非注入安全）；生产显式配置且 `hops>0` 必须同时配 `TRUSTED_PROXY_CIDRS`（为空或长度不等启动 fail-closed 返回 `ConfigError`）；R3.9-11 为唯一权威段；R10.8 注记 修订书规则补入位置；② `/metrics` 内网 200 断言改 **标签名冻结白名单**：基线 `version/gateway/event_class/status/window/route/method` + 新增 `mode`（`settings_write_fence{mode}`）、`reason`（`settings_legacy_denied_total{route,reason}`）；`route` 值仅路由模板（禁原始 ID/token/query/用户输入），其它标签值仅冻结非密枚举；删除「仅冻结标签白名单（route 仅路由模板，R3.9-7）」；同步 R3.9-7/E12/AC-RB07-03/R0.8 T4 行；③ 回调固定路径**写死拒绝尾 `/`**：`/` 归一仅对裸 origin 生效；`notify_url`/`refund_notify_url` 固定路径逐字节等于 `/api/v1/callbacks/wechatpay/order`、`/refund`，带尾 `/` 的 `.../order/`、`.../refund/` 必须拒绝且唯一码 **422 `CALLBACK_URL_NOT_CANONICAL`**（删除 `VALIDATION_FAILED` 替代），同步 R2.6.1 第 6/7 条、R3.1.4、AC-RB03-01；④ 修订书 §7-C5-7/C7 补入上述部署断言（修正 R10.8 原假落点） | R2.6.1；R3.1.4；R3.9-7；R1.3-5 限流段；E12；AC-RB03-01；AC-RB07-03；R10.8 注；rev C5-7/C7 | AC-V4A-05、AC-RB03-01、AC-RB07-03；EVID-09/13② |
| H-T5 | 回滚 Step 0 证书序列号缺输入；Step 1 拦截路径错且排空死锁；Step 3 查旧镜像不存在的字段 | ① Step 0-5 写死输入来源：P10 提供只读 `WECHATPAY_MERCHANT_CERT_PATH`（权限 0400，仅预检输入、应用/旧镜像不消费）；`openssl x509 -noout -serial -in "$WECHATPAY_MERCHANT_CERT_PATH"` 等于 `PAYMENT_MCH_SERIAL_NO`，`openssl x509 -noout -pubkey` 与 `openssl pkey -in "$PAYMENT_PRIVATE_KEY_PATH" -pubout` 一致；P10 清单补该项；② Step 1 冻结精确 method+path 拦截集（按 `router.rs`）：`POST /api/v1/orders/{order_no}/payments`（L302）与渠道退款发起 `POST /api/v1/after-sales/{after_sale_no}/refund`（L79→`refunds::create`→`workflows/src/refund.rs:217,558`）与 `POST /api/v1/refunds/{refund_no}/retry`（L83→`refund.rs:899,1152`）；显式豁免 E14 `POST /api/v1/payments/{payment_no}/sync`（L304）、`/refunds/{refund_no}/query`（L82）、E15 回调与查询/健康接口；排空改为**有界窗口**（默认 60s）等待进行中外呼完成或超时落清单，存量 `created/pending/unknown` 只读快照登记（不要求全表非终态计数归零，避免 `created` 长期存在导致死锁），维持阻断推进 Step 2–3 与对账；③ Step 3 旧镜像只核 **DB 只读值**（`payment_source_mode`、`online_pay_enabled=false`、`shop_settings.version`）+ 基线旧 `GET /api/v1/admin/settings/shop` 支付开关 false + 进程 env/网关证据 + E14/E15 冒烟；删除旧镜像显示 `source_mode`/自动收敛/`fence` 的期望 | R5.2 Step 0-5/Step 1/Step 3；R9.1-4 P10；rev C7 | EVID-11；AC-RB01-01/02 |
| H-T6 | 退款熔断拦在外呼前会先落库并记 `Unknown`；P10 非法值 `off` 残留确认 | ① 退款熔断前移到**开启退款写事务/插入 `refunds` 行/写入幂等 claim 之前**：所有触发 `submit_online_refund` 的入口（基线仅 `refund.rs:558` `create` 与 `:1152` `retry`；`refund_and_close` 等其它经 `create`/`retry` 的入口一并覆盖）先做共享 `snapshot.gateway_disabled` 前置检查，命中 → 422 `PAYMENT_CAPABILITY_NOT_READY`（`details:[{field:"gateway",reason:"breaker_on"}]`），库内**零新 `refunds`/`payments` 行、无 `Unknown` 新记录、零外呼**；删除把退款门禁仅引到 `workflows/src/payment.rs:248-263`（prepay 构造）的旧句，并写明 `refund.rs:1289-1300` 仅把 `PaymentChannelRejected` 归 `Failed`、其它错误落 `Unknown`；AC-SNAP-02 同步补零新行/无 `Unknown` 断言；② P10 与全文件复核无 `PAYMENT_GATEWAY` 非法值 `off` 残留（显式 `PAYMENT_GATEWAY=wechat`，`PAYMENT_OUTBOUND_BREAKER` 闭集 `on/off`）；错误码维持 39 码闭集不新增 | R3.4.5 渠道退款段；R4.0.2；AC-SNAP-02；R0.9 定案；rev C7/C8 | AC-SNAP-02；EVID-11；校验2/校验4 |
| H-T7 | 步骤 4「全库无组持码」与步骤 10「客户组未持码」在重部署/恢复重走时必中止 | 区分「环境首次 bootstrap 一次性全库无组持码检查」（仅首次上线/升级 assert 使用）与「常规部署/恢复**按目标组幂等**」：`IMPL_GROUP`/`CUSTOMER_OWNER_GROUP` 已持码→核验持码且不重复追加、记 `already_granted/skipped`（不重复 bump 成员）；未持→`array_append`+审计+UPSERT bump；仅非预期组持码或组含非纯 Staff 成员时中止；收尾事务已撤则幂等核验跳过；同步 R1.3-2/3/4/5、R5.1 步骤 4/10、R5.2 恢复正向（重走 4→10→11 不再要求全库无组持码）、rev L157/C8 | R1.3-2/3/4/5；R5.1 步骤 4/10；R5.2 恢复正向；rev §6.3-2/C8 | EVID-13①；AC 授权/权限相关 |
| H-T8 | 修订书 §4 残留旧第 5/6 项双编号；PITR 权限/草稿/0.01 验证死锁；rewrap 命令三种写法且规格零登记 | ① 删除修订书 §4 残留旧第 5 项（原 L124）与重复旧第 6 项（原 L125），保持唯一编号 4/5/6；② PITR Step 6 重排：第 4 步关 `online_pay_enabled` 同时**强制 payment 草稿 `online_pay_enabled=false`**；第 6 步只做恢复态核对/受控临时授权或幂等核验，**临时授权保留至第 12 步才一次性收回**（禁止第 6 步提前收回导致第 9 步 E2-P 403）；第 9 步由已核验持码账号执行、每次 E2-P 前确认草稿 false 并显式发布 false；第 11 步改为**对账后、解除全量阻断前的受控验证窗口**（若阻断由 `PAYMENT_GATEWAY=disabled` env 实现须显式滚动重启摘除；网关维护仅对测试调用方放行并隔离非测试客户；受控真实 0.01 元支付+退款；失败立即回关并恢复阻断；通过后 LEO/运维签字放行）；第 12 步解除阻断/撤维护、显式 E2-P 开目标流量并一次性权限收尾；③ rewrap 命令统一并登记到规格：交付 `b2b-secrets`（`crates/app/Cargo.toml` `[[bin]] name = "b2b-secrets"`，镜像 `/usr/local/bin/b2b-secrets`），唯一命令 `b2b-secrets rewrap --target-key-version N --batch 200 --max-batch 1000 --include-drafts=true／false [--dry-run]`；同步 R7.3-7、EVID-14、修订书 §4/C3 | R5.2 Step 6 第 4/6/9/11/12 步；R7.3-7；EVID-14；rev §4 第 4/5/6 项、C3、C4、§5-6 | EVID-14/15；AC-E2V/回滚 |








## R0.11 运维复核 C-1/C-2/N-C1 处置总表（v3.7→v3.8 修订记录；逐行号映射见 R10.11）

> 来源：`EVID-01-ops-signoff-v3.md`（运维/SRE 对上一版 5 pass / 1 fail，剩 C-1、C-2、N-C1）。按修订书 §1.2-2 已在本版正文合并重写并升版，待 LEO/安全/运维三方对本版新字节与新哈希重新「同意」后生效；本区属修订记录，允许出现版本号。

| 编号 | 复核问题摘要 | 本版处置（合并重写） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| C-1 | PITR 第 11 步受控验证在 `PAYMENT_OUTBOUND_BREAKER=on` 首选阻断或店铺 `online_pay_enabled=false` 下必被拦（只写摘除 `PAYMENT_GATEWAY=disabled`，未写 breaker 回 `off`、未写店铺级 E2-P 开启） | ① 第 3 步记录阻断取值（首选 `PAYMENT_OUTBOUND_BREAKER=on` 或 `PAYMENT_GATEWAY=disabled`），第 11 步① 扣款前显式 `PAYMENT_OUTBOUND_BREAKER=off`（且 `PAYMENT_GATEWAY=wechat`）并滚动重启全实例、逐实例直连确认 `gateway_disabled=false`（若曾用 `PAYMENT_GATEWAY=disabled` 一并摘除）；② 第 11 步② 非测试客户保持/置 `customers.online_pay_enabled=false` 隔离下，经授权持码账号受控 **E2-P** 显式发布店铺 `online_pay_enabled=true`（发布前草稿 false、再显式发布 true），并置批准测试客户 `customers.online_pay_enabled=true`，确认**店铺级与客户级双 true** 后扣款；③ 第 11 步③ 固定签名向量/E15 回调/受控真实 0.01 元支付+退款验证（P11 口径）；④ 失败立即 E2-P 回置店铺 false 并把 `PAYMENT_OUTBOUND_BREAKER` 恢复 `on`（或原全量阻断）滚动重启、逐实例确认 `gateway_disabled=true`、恢复全量阻断，不得进入第 12 步；⑤ 通过并签字放行后才进第 12 步；修订书 §5-6 与 C4 同步为单链 | R5.2 Step 6 第 3 步、第 11 步、第 12 步；修订书 §5-6、C4；EVID-15 | factcheck_v38 H-T/C-1 断言；EVID-15 演练记录 |
| C-2 | 修订书 §5-6 句尾在「一次性完成临时权限收尾）」后又拼一段旧流程（提前收权、无草稿 false、无受控 0.01 窗口），前后互斥且多一个右括号 | 删除第一个 `临时权限收尾）` 之后全部追加旧链与多余括号，仅保留一条新顺序链（§5-6 单链；`从离线密钥保管补齐` 恰出现 1 次、`临时权限收尾）` 恰出现 1 次、括号平衡）；C4 保持同一单链 | 修订书 §5-6、C4 | factcheck_v38 C-2 断言（单链/括号/无旧尾段） |
| N-C1 | 生效签署/合入/验收条款仍引用旧配对与旧 sidecar：R5.1 步骤 0、M1-0、EVID-01、AC-RB07-01、M4-5、P14；修订书 §2 R9 正文、§6.4、§1.2-5 尾句写旧版本 | 全部生效条款统一为「本版配对（见头部版本常量）」/「当前 sidecar（见 §9.3）」；头部新增「版本常量」唯一硬编码区（`SPEC_VERSION`/`REV_VERSION`/`PAIR_SIDECAR=config-center-${SPEC_VERSION}-pair.sha256`）；修订书 §9.3 命令由版本常量拼接；正文除头部版本常量与本修订记录区外不得出现 `v3.x`/`v1.x`/`*-pair.sha256` 字面量；AC-RB07-01 配对改头部版本常量与当前 sidecar；M4-5 改当前修订书版本见头部；P14、步骤 0、M1-0、EVID-01 同步 | R5.1 步骤 0；R6.2 AC-RB07-01；R6.3 EVID-01；R7.1 M1-0；R7.4-5；R9.1 P14；修订书 §1.2-5、§2 R9、§6.4、§9.3 | factcheck_v38 版本字面量区外零命中（含自测）；AC-RB07-01 |
| 结构 | 版本号硬编码在正文多处导致复发（N-C1 根因） | 规范正文只允许在头部「版本常量」与修订记录区出现版本号；其余一律写「本版配对（见头部）」或「当前 sidecar（见 §9.3）」；sidecar 名由版本常量拼接；`factcheck_v38.py` 新增区外字面量断言并带正反自测 | 头部版本常量行；修订书 §9.3；R10.11 | factcheck_v38「版本字面量区外零命中 + 坏样例可拦」 |


## R0.12 安全复核 PITR Step 4/6/7b 顺序勘误处置总表（v3.8→v3.9 修订记录；逐行号映射见 R10.12）

> 来源：安全复核（2026-12-28）指出上一版一处真错：PITR 第 4 步在迁移到 34 之前无条件 `UPDATE shop_settings SET online_pay_enabled=false, version=version+1`，而 `shop_settings.version` 列与 `settings_drafts` 表均为 0032 新增（`migrations/0032_settings_drafts_payment_identity.sql`），恢复点早于 0032 必报 42703；且第 6 步又写「恢复点早于 0031 迁移则先迁移后再授权」而迁移在第 7 步，先后互斥。按修订书 §1.2-2 已在本版正文合并重写并升版，只改本组、其余保持上一版内容；本区属修订记录，允许出现版本号。

| 编号 | 复核问题摘要 | 本版处置（合并重写） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| P-01 | PITR Step 4 在恢复点 <0032 时无条件 `version=version+1` 并引用 `settings_drafts`，必报 42703/42P01 | Step 4 按恢复点 schema 分支：恢复点 ≥0032 维持 `UPDATE shop_settings SET online_pay_enabled=false, version=version+1 WHERE id=1` 并强制 payment 草稿 `online_pay_enabled=false`；恢复点 <0032 仅执行 `UPDATE shop_settings SET online_pay_enabled=false WHERE id=1`（该列 0001 已有），不 bump、不触碰 `settings_drafts`，审计记录「待迁移后补 bump」；新增 Step 7b 在 Step 7 迁移与 verify 之后、Step 8 缓存截断之前补一次 `version=version+1` 并强制 payment 草稿 false，Step 4 已 bump 则幂等跳过 | R5.2 Step 6 第 4 步、第 7b 步（新增）；EVID-15；R7.4-1 | factcheck_v39 P-01 断言；EVID-15 演练记录 |
| P-02 | Step 6 权限恢复（授权）在 Step 7 迁移之前，又写「先迁移后授权」，顺序互斥 | Step 6 条件化：恢复点 <0031 本步跳过（禁止先授权），统一在 Step 7 迁移与 verify 通过后由 Step 7b 执行；其余情形才在 Step 6 执行（该按 0031 门槛的写法已由 R0.13 废止）；全链唯一顺序以 R5.2 Step 6 第 1–12 步编号清单为准（不复述箭头链） | R5.2 Step 6 第 6 步、第 7 步、第 7b 步、第 9 步；修订书 §5-6、C4 | factcheck_v39 P-02 断言（单一表述 + 自测） |
| 同步 | 修订书 §5-6 与 C4 仍写「先 bump 再迁移」「权限恢复在迁移前」 | §5-6 与 C4 同步 schema 分支、Step 7b 与权限恢复条件；各自仅引用 R5.2 Step 1–12、不复述箭头链（单链以 R5.2 唯一编号清单为准） | 修订书 §5-6、C4；修订记录 v1.8 | factcheck_v39 同步断言 |


## R0.13 运维/安全最后一轮判定 PITR 主权时序与单一链处置总表（v3.9→v4.0 修订记录；逐行号映射见 R10.13）

> 来源：运维与安全两路最后一轮判定（2026-12-28）：C-1/C-2/N-C1 与 H-01～H-05 无回退，但 PITR 主流程仍有一组真错（以 0031 门槛推断无待迁移；Step 6 先授权、Step 7 再 verify/迁移）与一处现行互斥残留（R0.8 SRE-T8 行旧链）；另有 Step 5 迁移前读 `app_secret_drafts` 与提前要求 `secrets` 就绪、及三处历史签署措辞残留。按修订书 §1.2-2 已在本版正文合并重写并升版，只改本组、其余保持上一版；本区属修订记录，允许出现版本号。

| 编号 | 复核问题摘要 | 本版处置（合并重写） | 主落点 | 验收/证据 |
| --- | --- | --- | --- | --- |
| Q-01 | Step 6/7 用 0031 门槛当「无待迁移、Step 7 只重跑 verify」（恢复点 schema 为 0031/0032/0033 仍有 0032–0034 待迁移），且 Step 6 先授权、Step 7 再 verify/迁移 | Step 7 按 `SELECT max(version) FROM schema_migrations` 判定：`max(version) < 34` 必须前向迁移到 34 并重跑全部终态 verify；`max(version) = 34` 仅重跑 verify；删除一切以 0031 门槛推断无待迁移的写法。Step 6 仅只读核对并记录 schema 版本与权限现状，不授予任何权限；全部授权统一在 Step 7b（迁移与 verify 后、缓存截断前）执行；Step 7b 保留补 bump 与草稿强制 false，每子步幂等并支持从 Step 7b 单步重入 | R5.2 Step 6 第 6 步、第 7 步、第 7b 步、第 9 步；修订书 §5-6、C4 | factcheck_v40 Q-01 断言与自测 |
| Q-02 | Step 5 在迁移前直接读取 `app_secret_drafts`（旧恢复点无该表报错）且提前要求逐实例确认 `secrets` 覆盖 | Step 5 读取 `app_secret_drafts` 前加 `to_regclass('app_secret_drafts') IS NOT NULL` 守卫，为空记「待迁移后核对」并在 Step 7b 迁移后复核；「逐实例确认 `secrets` 覆盖/就绪」从 Step 5 移到 Step 11 验证窗口（实例已启动后） | R5.2 Step 6 第 5 步、第 7b 步、第 11 步① | factcheck_v40 Q-02 断言与自测 |
| Q-03 | R0.8 SRE-T8 行旧链（迁移前 bump、授权在迁移前）仍指向现行步骤；其他位置复述 PITR 箭头链 | PITR 全链唯一编号清单只保留在 R5.2 Step 6 第 1–12 步（含 Step 7b），其他位置不复述箭头链；R0.8 旧链标「仅历史追溯、已作废」并删除旧落点；R0.12、EVID-15、R7.4-1、修订书 §5-6、C4 一律改引用「按 R5.2 Step 1–12 执行」 | R0.8 SRE-T8 行；R0.12；EVID-15；R7.4-1；修订书 §5-6、C4 | factcheck_v40 Q-03 断言与自测 |
| Q-04 | 安全附带措辞残留：历史签署句混写「历史版本」与本版配对 | R0.1-1 改为「以本文件 + 与本版配对的修订书（见头部版本常量）为准，历史已签配对仅作历史记录」；修订书 C1 与 §6.4 流转状态统一改为明确的「历史配对」说法，不再出现混合措辞 | R0.1-1；修订书 C1、§6.4 流转状态 | factcheck_v40 Q-04 断言 |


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
| 旧 `PUT /shop` 且 `body.group=shop\|trade`、`body.values` 仅白名单非密键（R1.4 保留；现码不读 query group） | ✅ 维持现状（confirm/幂等按现码） | — | 按现码（shop/trade 不要求密码） |
| 旧 `PUT /miniprogram`、`PUT /map`、`/shop` 命中支付特征（`body.group=payment` 或 `body.values` 含支付键或 `body.clear` 含秘密名；含 query 攻击特征） | **不适用：收口层固定 410**（在进入 `update_shop_settings` 写路径前由 E0-3 裁决返回，R1.4） | 同左 | 同左 |
| E2-D `group=sun_code`（全非密） | ✅ | — | `confirm=true`、`Idempotency-Key` |
| E2-D `group=map/miniprogram/payment` 的**任意**保存：含秘密或 `*_clear` 当然在内；**仅含非密字段同样整组按敏感组处理**（显式覆盖 `miniprogram` 只改 `values.miniprogram_app_id`、`payment` 只改 `notify_url/online_pay_enabled` 等场景，V31-04） | — | ✅ | `confirm=true`+顶层 `current_password`+`Idempotency-Key`+草稿 CAS |
| E2-P 发布（payment/miniprogram/map 组） | — | ✅ | `settings.credentials.manage` + `current_password` + `confirm=true` + `Idempotency-Key` + `expected_version` |
| E2-P 发布（`sun_code` 组，该组无秘密） | ✅ `settings.manage` 即可 | — | 仍需 `confirm=true`+`Idempotency-Key`+`expected_version`；**不要求** `current_password`（R1.1 唯一例外） |
| E2-X 丢弃草稿 | — | ✅（`sun_code` 组允许 `settings.manage`，同 E2-P 例外） | confirm+密码（敏感组）+幂等+`expected_version` |
| E2-R 回滚生成草稿 | — | ✅ | 同 E2-D |
| E2-V env 回切 | — | ✅ | confirm+密码+幂等+`expected_version` |
| E-IMP env 导入 | — | ✅ | confirm+密码+幂等 |
| E4 连通性测试 | 仅当请求显式 `checks=["c5"]` 且无其他项、`target` 缺省/`active` 时允许 `settings.manage` | checks 省略、含 c1–c4 任一项或敏感探测时整请求要求 | 独立限频；`target="draft"` 与 `checks` 含 `"c5"` 同现 → **422 `REQUEST_FIELD_UNKNOWN`**，`details:[{field:"checks",reason:"c5_active_only"}]` |
| E5 小程序连通/太阳码试生成测试（**唯一路径 `POST /api/v1/admin/settings/miniprogram/test`**；`sun_code_preview` 是请求体 `checks` 枚举分支之一，不存在独立 `/miniprogram/sun-code-preview` 路径，V32-04） | — | ✅（出码涉 AppSecret 与微信外呼） | 独立限频；**`Idempotency-Key` 必填 + 敏感组 `current_password`**（错误映射同 R1.2，含成功清计数）；R3.7 |
| E6 reload | — | ✅ | `Idempotency-Key`；`expected_version` 仅可选提示，不做阻塞 CAS |
| E8 审计查询 | `audit.view`（P9 定边界） | — | Staff |
| E9/E10/E11/E13/E14/E15/E12 | 见 R4.1 各行（公开/客户/业务员/微信签名/内网） | — | — |

注：`sun_code_preview` 是 E5 的 check 枚举值之一（与 `c1` 并列），权限行即上表 E5；不得在别处再引用未定义的权限动作名。

## R1.2 强认证、密码校验与限频（唯一映射）

1. 顶层 `current_password` 为可空字符串（传输层可选，避免缺字段先被 serde 422 成别的文案）；用例层对敏感操作统一调 `confirm_current_password`（`crates/workflows/src/settings_admin.rs:979`）。
2. **缺失或不匹配均为 HTTP 422 + `code:"VALIDATION_FAILED"`**，`details` 为数组；`FieldError`（`crates/core/src/error.rs:12-20`）的**实际序列化形态**（V32-02 勘误）是：`field`（string）与 `reason`（string）恒输出，`index`（`Option<usize>`）带 `#[serde(skip_serializing_if = "Option::is_none")]`——**仅数组/行级错误输出整数 `index`，非行级错误该键整体省略，响应中不出现 `"index":null`**；`ErrorBody`（`crates/app/src/error.rs:29-42`，V33-N5 更正旧引 28-39）也无 `current` 等第四字段。故密码错误的真实响应为：缺失 `{"field":"current_password","reason":"required"}`；错误 `{"field":"current_password","reason":"incorrect"}`（无 `index` 键）；只有形如 `clear[2]`/`values` 数组行的错误才带 `"index":2`。文档/契约测试禁止再写 `index:null` 字面量（openapi `Error.details.items.index` 为 `type: integer` 且非 required，与省略形态一致，见 `contracts/openapi.yaml:12496-12500`）。v3 旧表误造的密码错误码（旧名 `PASSWORD_INCORRECT`、旧映射 HTTP 403）整体作废，仅允许出现在 R4.0.2 废弃码清单与 CI 禁用词守卫中；密码错误的唯一对外映射是本项前述 HTTP 422 `VALIDATION_FAILED`（details.reason=`incorrect`）。**现状勘误（V31 非阻断）**：现码 `confirm_current_password`（`crates/workflows/src/settings_admin.rs:1015-1091`）的 `FieldError.reason` 是中文自由串、审计载荷键是 `reason`（值 `password_required/password_mismatch/rate_limited`）；本包必须把对外 `reason` 与审计键统一改造为上述稳定机器码（审计键名 `reason_code`，映射 `password_required→required`、`password_mismatch→incorrect`、`rate_limited→locked`），不得在规格中写成「现码已是该行为」。
3. 限频沿用现码计数器：同一 `settings.confirm:<identity_code>` 主体 60 秒窗口内前 10 次错密码返回 422（计入 `rate_limit_counters`），第 11 次起 **429 `RATE_LIMITED`** 并带 `retry_after_seconds`。**成功校验必须清除该主体失败计数**：现码 Argon2 通过分支已调 `clear_rate_limit(&subject,"settings.confirm")`（`settings_admin.rs:1093-1099`），本包保持并补 AC：一次成功后计数归零，之后再次失败从第 1 次重新计（旧稿「成功不清除计数、与现码一致」为错误表述，作废）。
4. 密码不 trim（测试 `password_confirm_does_not_trim_leading_or_trailing_spaces` 保留）；Argon2 校验在数据库事务外执行。
5. 审计：拒绝写 `settings.confirm.denied`（result=failed，载荷键固定 **`reason_code`**，闭集 `required/incorrect/locked`，另允许 `retry_after_seconds`，**绝不记口令与口令长度**；现码审计键 `reason` 与旧值按第 2 条映射在本包统一改名）；端点 Staff 守卫拒绝写 `access.denied`；委派拒绝统一写 `permission.change`（`result="failed"`，载荷 `change` 取 `grant_delegation_denied`/`revoke_delegation_denied`，动作名 `permission.change.denied` 废弃）。

## R1.3 P1 交付期临时授权：角色、责任人与收尾事务（名单延后）

**已冻结的是机制、角色与流程；具体组 ID/组名/成员名单在首次带外授权执行前由 LEO 书面给出（D-拍2，R9-P1），后端按参数化 `group_id`/变更单号实现，不等待名单。**

1. **角色**：
   - 实施组 `IMPL_GROUP`：交付期临时持有 `settings.credentials.manage` 的纯 Staff 权限组（成员=实施工程师个人 Staff 身份）；
   - 客户负责人专用组 `CUSTOMER_OWNER_GROUP`：客户方负责人的纯 Staff 组，验收后长期持有该码（或按客户书面制度回收）。
   - 两组都必须满足 R1.1 的「纯 Staff 成员」约束；组不存在或含非 Staff 身份时带外授权脚本拒绝执行。
2. **首次授予（带外，不经后台 API）**：由具备 DB/部署权限的运维执行受控 CLI/SQL 脚本（变更单号、批准人、到期时间必填），在一个事务内：
   - `UPDATE permission_groups SET permissions = array_append(permissions,'settings.credentials.manage') WHERE id=:IMPL_GROUP AND NOT ('settings.credentials.manage' = ANY(permissions));`（V31-05：`permission_groups` 只有 `created_at`、**无 `updated_at` 列**，禁止写该列；迁移定义见 `migrations/0001_init.sql:127-145`）
   - 对该组全部成员的 **Staff `identity_id`** 调 `principal_auth_version` 的标准 UPSERT 原语（`crates/adapters/src/repositories/sessions.rs:288-295`：`INSERT INTO principal_auth_version(identity_id,auth_version) VALUES ($1,2) ON CONFLICT (identity_id) DO UPDATE SET auth_version=principal_auth_version.auth_version+1, updated_at=now() RETURNING auth_version`；**主键是 `identity_id` 不是 `user_id`**，无行身份靠该 INSERT 建行，禁止只做 UPDATE）；
   - 写审计 `permission.change`（载荷见 R3.6.2，`change="grant_temporary"`、`change_ticket`、`expires_at`、前后 `permissions` 数组）。**唯一首次实际授权时点＝R5.1 步骤 4**（0031 迁移与升级/预授权检查通过后）；M1-4 只核验/冻结 `IMPL_GROUP`、`CUSTOMER_OWNER_GROUP` 组 ID、成员名单与脚本参数，**不执行授权 SQL**（SRE-T2；禁止 M1 与 R5.1 两处各自「首次授权」）；**授权幂等（H-T7）**：① **环境首次 bootstrap**（全库无任何组持码时）才执行一次性前置检查 `NOT EXISTS (SELECT 1 FROM permission_groups WHERE 'settings.credentials.manage' = ANY(permissions))`（仅首次上线/升级 assert 阶段）；② **常规重部署/事故恢复（R5.2 重走 4→10→11）按目标组幂等**：`IMPL_GROUP` 已持码→核验不重复追加、跳过 `array_append`/成员 bump（记 `already_granted/skipped`），未持码→执行上条 `array_append` 并 bump 成员；`CUSTOMER_OWNER_GROUP` 在 R5.1 步骤 10 同理（已持码→核验并跳过授予，未持码→授予）；仅当出现**非预期组持码**（既非 `IMPL_GROUP` 也非 `CUSTOMER_OWNER_GROUP`）或目标组含非纯 Staff 成员时中止排查，不得以全库 `NOT EXISTS` 失败中止恢复。
3. **验收前置**：客户负责人专用组 `CUSTOMER_OWNER_GROUP` 经同样带外流程获得该码（**按目标组幂等 H-T7**：已持码→核验持码并跳过授予、记录跳过；未持码→授予并 bump 成员；非预期组持码或非纯 Staff 成员中止）后，由该组账号在生产/类生产环境完成 R6 全部 AC 与 EVID-13 证据复核（含一次真实微信商户号 0.01 元支付+退款全链路 P11 联调；沙箱/桩仅作前置自测，不替代 P11 正式放行，见 R5.1 步骤 9），确认可用。
4. **收尾事务（验收通过后一个事务，直接 SQL/CLI 也必须走同一脚本与审计）**：
   1. 校验 `CUSTOMER_OWNER_GROUP` 仍持有该码（否则中止，不得撤实施组）；若 `IMPL_GROUP` 已不持该码（已完成收尾或恢复变更），则按幂等核验跳过撤回/审计并记录 `already_revoked`，不中止、不重复写审计；
   2. 从 `IMPL_GROUP` 的 `permissions` 移除该码：`UPDATE permission_groups SET permissions = array_remove(permissions,'settings.credentials.manage') WHERE id=:IMPL_GROUP;`（同样不得写不存在的 `updated_at`）
   3. 对实施组**全部成员的 Staff `identity_id`** 逐个执行第 2 步的 UPSERT bump（提交后旧 Bearer **下一请求即失效**，无需批量 revoke sessions；NB-14：每请求经 `SessionView::ensure_usable`（`crates/modules/src/identity.rs:635-644`；stale 判定 `is_stale()` L630-632）以会话快照 `principal_auth_version` 与库内值实时比对（会话加载 SQL 每请求 JOIN `identities` 与 `principal_auth_version`，`crates/adapters/src/repositories/sessions.rs:120-135`），或在 bump 事务提交时同步删除/失效该 principal 的权限缓存——本地缓存 TTL 上限 30s 仅作兜底，禁止 bump 后仍容忍最长 30s 的旧权限窗口；AC-AUDIT-03 以夹具实测 bump 后**首个请求即 401 `AUTH_REQUIRED`**（`ensure_usable` 对 stale 会话返回 `AppError::AuthRequired`，HTTP/码映射 `crates/core/src/error.rs:338,399`；基线单测 `identity.rs:1482-1485` 已断言，V33-02 更正旧写 403；身份停用才是 403 `IDENTITY_DISABLED`））；
   4. 写**一条**审计 `permission.change`，载荷 `change="revoke_temporary"`、`group_id=:IMPL_GROUP`、`permission_code="settings.credentials.manage"`、`before_permissions`/`after_permissions` 全量数组、`change_ticket`、`revoked_by`、`customer_owner_group_id=:CUSTOMER_OWNER_GROUP`；**不再使用** `settings.credential.revoke_temporary` 等其他动作名（v3 的多名并存作废，动作闭集以 R3.6.2 唯一表为准）；
   5. 事务后校验（同一脚本输出，供 EVID-13②）：`NOT EXISTS (SELECT 1 FROM permission_groups WHERE id=:IMPL_GROUP AND 'settings.credentials.manage' = ANY(permissions))` 为真；客户组持有为真；实施组每个 identity 的 `principal_auth_version.auth_version` 均大于授权前快照。
5. **迁移 0031 的「初始无组持码」检查归属（SRE-T2，合并重写）**：`NOT EXISTS (SELECT 1 FROM permission_groups WHERE 'settings.credentials.manage' = ANY(permissions))` 是**迁移时点一次性**事实，**不得**写进可重复执行的 0031 终态 assert（R5.1 步骤 4 授权后、R5.2 重跑终态 verify 时必失败）；该断言只保留在 ① `migrations/verify/0031_upgrade_assert.sql`（CI 升级 job 迁移到 31 刚完成、尚未授权的阶段）与 ② 仅**环境首次 bootstrap** 的 R1.3-2/R5.1 步骤 4 前置检查（常规重部署/R5.2 恢复改用按目标组幂等，不得以全库 `NOT EXISTS` 中止，H-T7）。终态 `0031_settings_credentials_closure_assert.sql` **只含 R2.1.4 第 1～3 项**对象/约束/ACL 等持久结构不变量（可由 `b2b_migrator`/属主执行）；第 5 项 `SET LOCAL ROLE b2b_ro` 攻击 SQL **不属于终态 assert 文件内容**，为独立脚本/独立会话步骤，仅由超级用户或已显式 `GRANT b2b_ro TO <核验角色>` 的受控核验角色执行，合并归 EVID-03（H-T2 写死：采用「具备资格会话执行独立脚本」方案，不改终态文件、不修改 `b2b_migrator` 成员资格）。
6. 收尾后实施人员再操作须重新走第 2 步限时授权；若客户要求实施方长期托管，必须有**客户书面授权**（期限、责任人、审计可见性、撤销条款）归档 EVID-13②，否则不得保留该码；长期托管不改变收尾事务的默认执行。

## R1.4 旧 HTTP 入口收口（方案 A 冻结；方案标签全文唯一）

**标签定义（不得再交换）**：**方案 A = 旧路由固定返回 410 `SETTINGS_LEGACY_WRITE_REMOVED`；方案 B = 旧路由内部转调草稿用例（本包不实现；仅作为未来升版备选的历史定义，任何文档/工单不得再写「默认 B」「后端 M1 选 A/B」）。** 本包按用户拍板执行 A，并对 `/shop` 做字段级保留：

1. **E0-1 `PUT /api/v1/admin/settings/miniprogram`**（基线 `router.rs:173-174`（`.route` 语句 L172-175）→ `routes/settings.rs::update_miniprogram_settings`）：
   - 在路由层最前置的收口中间件直接返回 **410**（不进入 body 解析、不查会话权限；未认证请求同样 410，避免以状态码探测路由）；响应为 R4.0 信封：`code="SETTINGS_LEGACY_WRITE_REMOVED"`、`message="该直写入口已废止，请使用草稿/发布接口"`、`details=[{field:"*",reason:"moved_to_draft_publish_flow"}]`（E0-1 不解析 body，`field` 固定 `"*"`，V32-06/NB-04）、顶层 `request_id`。
   - 旧 `GET /api/v1/admin/settings/miniprogram` 保留（掩码只读视图，权限不变）。
2. **E0-2 `PUT /api/v1/admin/settings/map`**（基线 `router.rs:177-178`（`.route` 语句 L176-179）→ `update_map_settings`）：同样在收口中间件最前置返回 **410 `SETTINGS_LEGACY_WRITE_REMOVED`**——**未认证请求也直接 410**（先于 `AuthedSession`/Staff 守卫/body 解析，V32-04-D 统一 E0-1/E0-2 认证先后；E0-3 因须解析 JSON body，顺序见下条；不得写成「Staff 认证后才 410」）；高德 `amap_key/amap_security_code` 的唯一写入口为 E2-D `group="map"`（秘密闭集见 R2.2-2 与修订书 §3.2），旧 `GET /map` 保留（只读掩码，认证与权限维持现状）。
3. **E0-3 `PUT /api/v1/admin/settings/shop`**（基线 `router.rs:169-170`（`.route` 语句 L168-171）→ `crates/app/src/routes/settings.rs::update_shop_settings`，handler 函数体 L97-115、`Json(body)` 入参在 L101）：**现码事实（V31-03/V32-06 勘误）**：handler 签名为 `Json(body): Json<UpdateShopSettingsBody>`，**不读取 query string 中的 group**；真实请求体是嵌套结构，`UpdateShopSettingsBody` 定义在 **`crates/app/src/routes/settings.rs:33-41`**（V32-06 更正旧引用 15-22），共 5 个字段：`group: String`、`values: serde_json::Value`、`confirm: bool`（`#[serde(default)]`）、`current_password: Option<String>`、`clear: Vec<String>`（`#[serde(default)]`）；三组值结构为 `ShopInfoValues`（`shop_name/service_phone/service_note/logo_key/address/business_hours/notice`）、`TradeValues`（`min_order_cent/pay_timeout_minutes/after_sale_days/auto_confirm_days/cod_reminder_days`）、`PaymentValues`（现码仅 `cod_enabled/online_pay_enabled/wechat_mch_id/notify_url/wechatpay_api_v3_key`，见 `workflows/settings_admin.rs:115-190`；本包目标支付闭集以 R2.2/R3.2 为准）。
   - **保留路径**：`body.group` 为 `shop` 或 `trade`，且 `body.values` 仅命中对应非密白名单键、`body.clear` 不含任何秘密清理名时，保留现码既有写入路径与既有校验/审计/幂等行为；这些字段不迁入草稿模型，`settings_drafts` 也不设 `shop/trade` 组。
   - **收口裁决（E0-3 在 `Json<UpdateShopSettingsBody>` 解析成功之后、调用任何 `update_shop_settings` 用例/写库之前，于 handler 内最前置执行；三项检查为 OR，命中即整请求 410，不发生部分写入。NB-04：body 非合法 JSON 或 `group/values/clear` 类型不符时，axum `Json` 提取器在进入 handler 前以基线 `JsonRejection` 映射返回 **400 Bad Request**（非 R4.0 信封 422；若要统一 422 信封须自定义 extractor，本包不做），410 判据仅作用于解析成功的 body；此时不存在 `details.field`。认证先后：E0-3 沿用 handler 既有提取器顺序（`AuthedSession` 在 L99、`Json` 在 L101），匿名坏/好 JSON 的框架级拒绝与 401 顺序以基线 extractor 为准；「未认证也 410」的硬要求只适用于不解析 body 的 E0-1/E0-2，不得对 E0-3 写成「中间件先于 Json 解析读 body」）**：
     1. **group 双查（防御性）**：`body.group == "payment"`；或 query string 中存在 `group=payment`（现码不读它，但作为攻击特征/旧客户端特征检测）；`body.group` 与 `query.group` 同时存在且不一致时也按疑似绕过返回 410，不做「猜一个」；
     2. **嵌套 values 支付键检查**：`body.values` 为对象且其键集合与支付键闭集交集非空。闭集 = 现码/目标支付字段：`cod_enabled` 之外的 `online_pay_enabled`、`wechat_mch_id`、`wechat_pay_app_id`、`wechat_mch_serial_no`、`wechat_pay_app_secret`、`notify_url`、`refund_notify_url`、`wechatpay_api_v3_key`、`wechatpay_mch_private_key_pem`、`platform_keys`，以及任何以 **`wechatpay_`** 为前缀的键（含 `wechatpay_api_v3_key_clear`、`wechatpay_mch_private_key_clear` 等）；即使 `body.group="shop"`，`values` 内嵌这些键同样命中（serde 对顶层未知字段忽略，因此检测必须下钻到 `values`，不能只看 body 顶层）；
     3. **clear 检查（NB-12 精确触发集）**：`body.clear` 数组含以下任一名字即命中——① 现码 `/shop` 唯一实际可执行的 clear 名 `wechatpay_api_v3_key`（`settings_admin.rs:281`）；② R2.2-2 五个草稿秘密**短名** `api_v3_key`/`mch_private_key`/`app_secret`/`amap_key`/`amap_security_code`；③ 对应 active **长名** `wechatpay_mch_private_key`/`miniprogram_app_secret`/`amap_key`/`amap_security_code`（外加 ① 的 `wechatpay_api_v3_key`）；④ 任何以 `wechatpay_` 为前缀的串。注意 **`platform_keys` 是表/资源名而非 clear 字段名**、`wechat_pay_app_secret` 不是本闭集登记名（旧稿误列，删除），平台公钥退役走 E2-P 的 `emergency_retire_key_ids`/`retired_after` 窗口，不进 `clear` 数组；未登记名字在现码本会被 422 拒，无绕过风险，但攻击特征检测仍按 ④ 前缀命中 410。
   - 命中时响应 **410 `SETTINGS_LEGACY_WRITE_REMOVED`**，顶层 `code` 固定为该码，**不另设顶层 `reason_code`**（V32-06 收敛 AC-LEGACY-03）；逐字段定位只放 `details[]`：body 顶层/`values` 键级条目为 `{"field":"values.<键>","reason":"payment_fields_require_draft_publish_flow"}`（无 `index` 键），`clear` 数组行级条目为 `{"field":"clear","index":<i>,"reason":"payment_fields_require_draft_publish_flow"}`（`index` 为该元素下标整数，按 R1.2 序列化规则仅行级出现）；**纯 group/query 触发（body 无支付 values 键、clear 无秘密名）时也必须输出定位条目（V33-05-C）**：`body.group="payment"` 命中输出 `{"field":"group","reason":"payment_fields_require_draft_publish_flow"}`，仅 query 命中输出 `{"field":"query.group","reason":"payment_fields_require_draft_publish_flow"}`（对应第 1 项 group 双查；`reason` 仍为固定单串，不放审计主码）；未知 `wechatpay_` 前缀键不另出 `REQUEST_FIELD_UNKNOWN`，本入口优先 410 收口码。
   - `GET /api/v1/admin/settings/shop` 保留为**只读掩码视图**（query `group` 仅 GET 用于选择掩码分组，维持现码）。
4. 旧路由对应的 b3 集成测试必须按 R2.6 改写（不是删测试）：`miniprogram_and_map_secrets_encrypted_masked_and_decryptable` 中对两个旧 PUT 的 200/密文落库断言改为 410 断言 + 经 E2-D/E2-P 的新链路断言；`settings_shop_trade_payment_rw_audit_and_close_timeout_isolation` 中支付组直写断言改为 410、shop/trade 段保留。
5. 网关/nginx 层在滚动期可对同一路径加一层维护响应，但应用层 410 是契约本体；不得用网关 503 替代（503 仅用于 R1.5 写栅栏）。

## R1.5 写栅栏：F1 滚动模式与 F2 回滚维护模式（两套明确分离）

栅栏由部署侧配置 `SETTINGS_WRITE_FENCE=off/rolling/rollback`（env/运维开关，变更走运维流程并写运维审计；**不提供后台 API 修改栅栏**，避免锁死；**唯一生效机制（SRE-T5）**：主开关由入口/网关原子 reload 生效，应用中间件在进程启动读取该 env、经滚动重启生效，**不存在进程内热加载/SIGHUP 语义**；网关与应用响应统一 **503 `SETTINGS_WRITE_FENCE_ACTIVE`** + `Retry-After: 30` + R4.0 信封。旧镜像二进制没有应用栅栏中间件：**旧镜像阶段（R5.1 步骤 1、R5.2 回滚到旧镜像期间）的 F1/F2 只能由网关执行**，新镜像滚动完成后逐实例直连核验应用中间件栅栏。网关匹配规则（精确 method+path）：F1 下全部配置写（E0 旧 PUT、E2-D/E2-P/E2-X/E2-R/E2-V/E-IMP/E4/E5/E6、旧 `/shop` 写）→ 503；F2 下仅 `POST /api/v1/admin/settings/shop/revert-env`（E2-V）放行，其余配置写 503；E15 回调与业务运行时接口（GET/HEAD/OPTIONS、`/health/*`、`/metrics`、E9/E10/E11/E13/E14 及下单/支付/退款运行时）不 503。

| 模式 | 触发场景 | 允许的请求 | 拒绝的写 |
| --- | --- | --- | --- |
| **F1 `rolling`** | 新版本灰度/滚动升级窗口 | 全部 GET/HEAD/OPTIONS、`/health/*`、`/metrics`（内网）、微信回调 E15、E9/E10/E11/E13/E14 等业务运行时接口；**所有配置写一律拒绝**：E0 旧 PUT、E2-D/E2-P/E2-X/E2-R/E2-V/E-IMP/E4/E5/E6 与旧 `/shop` 写 | 同左全部写 → 503 `SETTINGS_WRITE_FENCE_ACTIVE`（注意：被 R1.4 永久收口的旧路由在栅栏 off 时也是 410，栅栏 on 时优先 503；栅栏解除后恢复 410） |
| **F2 `rollback`** | 回退到旧镜像/维护恢复窗口 | F1 允许项 **+ 唯一配置写 `POST /admin/settings/shop/revert-env`（E2-V）**，且 E2-V 必须按 R5.2 在同事务把 `online_pay_enabled` 持久化置 false、`payment_source_mode='env'`；E2-V 仍过 Staff+`credentials.manage`+密码+幂等+CAS | 除 E2-V 外全部配置写（含 E2-P/E2-D）→ 503 |

- 栅栏响应不依赖数据库（DB 故障时仍生效）；栅栏暴露（SRE-T3）：`/health/ready` 的 `fence` 检查项 `status` **恒为 `up`**（仅展示 `detail` 回显 `mode=off/rolling/rollback`，或写独立非聚合字段），**绝不因 `rolling`/`rollback` 判 down**，保证 F1/F2 期间 `/health/ready` 仍 200；`/metrics` 导出 `settings_write_fence{mode}`（无秘密标签）。**逐实例核验（SRE-T5）**：F1 on/off、F2 on 与回滚后 F2 off 均须对**每个实例直连地址**检查 `/health/ready` 的 fence 模式与配置写探测结果，并核对网关层状态，不得以单次负载均衡请求代替（防止滚动窗口一半 on 一半 off）。
- 撤销顺序见 R5.1/R5.2；F1 on 时 E6 reload 亦 503，栅栏期间副本收敛依赖 R3.2.2 的自动收敛或逐实例滚动重启（不得依赖 E6）；v3 旧稿「滚动期放行新草稿/发布灰度」的混合口径作废——首版滚动窗口短且配置中心与业务同库，统一 F1 全写阻断，避免新旧实例并发跑草稿状态机。

## R1.6 幂等：独立 HMAC 密钥、固定 TTL、固定处理顺序

1. **密钥**：独立环境变量 `IDEMPOTENCY_HMAC_KEY`（≥32 字节，env/KMS 注入，**本包新增环境变量**）；轮换校验用 `IDEMPOTENCY_HMAC_OLD_KEYS`（逗号分隔旧密钥，仅校验）。禁止从 `APP_SECRETS_MASTER_KEY` HKDF 派生（主密钥轮换会使 24h 内旧摘要失配）。非生产/CI 的缺省值由 test-support 与 CI 显式注入（R2.6），生产缺失或长度不足启动 fail-closed。
2. **存储**：复用现码 `idempotency_keys` 表（0001 建表：`migrations/0001_init.sql:995-1005`，初版唯一键 `(scope,key)`；**`actor_identity_id` 是 `migrations/0002_session_permission_ratelimit.sql:75-91` 新增的 `bigint NOT NULL REFERENCES identities(id) ON DELETE CASCADE` 列**，同迁移建三元唯一索引 `ux_idempotency_actor (scope,key,actor_identity_id)`；**不是 0025 加的列**，0025 未改动该表；过期列为 **`expires_at timestamptz NOT NULL`**，默认 7 天）。claim 写入时 `actor_identity_id` 必须取当前会话的 `view.session.identity_id`（`modules/src/identity.rs:618-625`），禁止用 user_id 或可空占位。配置中心写操作使用 scope 前缀 `settings:`，claim 时写入 `expires_at = now() + interval '86400 seconds'`（即 **`IDEMPOTENCY_TTL_SECONDS=86400` 固定 24h**，不接受请求/运营配置覆盖）。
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

> 迁移末号基线为 **0030**（`migrations/0030_visit_photo_unique.sql`），`crates/adapters/src/migrate.rs:39` 的 `EXPECTED_SCHEMA_VERSION = 30` 在本包末改为 **34**。每个迁移文件 `migrations/00xx_*.sql` 配两份断言：`migrations/verify/00xx_*_assert.sql`（**终态**，CI 终态固定列表执行，`ci.yml:314` 附近）与 `migrations/verify/00xx_upgrade_assert.sql`（**阶段语义**，升级 job 迁移到该版本后执行，`ci.yml:1103` 附近；新版本文件名用四位版本号，如 `0031_upgrade_assert.sql`～`0034_upgrade_assert.sql`）。**迁移器真实原子边界（SRE-T2，删除旧「单迁移单事务」失真宣称）**：基线 `migrate.rs:192-210` 先以 `sqlx::raw_sql` 执行文件自带 `BEGIN;...COMMIT;`，随后**另发一条独立 query** `INSERT INTO schema_migrations`，DDL 提交与版本台账登记**不在同一事务**；执行器明确无 advisory lock、靠主键冲突兜底（`migrate.rs:27-28`）。本包不修改迁移执行器，生产迁移采用**单执行者部署锁**（变更单指定唯一执行者/实例，窗口内禁止并行运行 `b2b-migrate`），超时/断连后用只读 SQL 先核对已落库对象与 `schema_migrations` 行，再决定续跑或处置，**禁止未核查直接重跑非幂等 DDL**（R5.1 步骤 3、R5.2 同口径）。迁移文件内仍保留 `BEGIN;...COMMIT;` 惯例与显式 `SET LOCAL lock_timeout`（R2.3.1）。

## R2.1 0031 — 秘密闭集扩名、元数据视图、收权与 0025 断言处置（Z-03/Z-06）

文件：`migrations/0031_settings_credentials_closure.sql`。

### R2.1.1 `app_secrets` name CHECK 扩为恰好 6 名

0025 原内联 CHECK 仅 4 名（`migrations/0025_admin_settings_and_secrets.sql:76-78` 的多行 `CHECK (name IN (...))`，约束自动名 `app_secrets_name_check`；V32 非阻断 NB-09 更正旧引 79-82——L79 起已是 `cipher_text`）。0031 用 DO 块幂等删除旧约束并重建：

```sql
ALTER TABLE app_secrets DROP CONSTRAINT IF EXISTS app_secrets_name_check;
ALTER TABLE app_secrets
  ADD CONSTRAINT app_secrets_name_check CHECK (name IN (
    'miniprogram_app_secret','amap_key','amap_security_code',
    'wechatpay_api_v3_key','wechatpay_api_v3_key_previous',
    'wechatpay_mch_private_key'));
```

列结构（`cipher_text bytea` 长 >16、`nonce bytea` 恰 12、`key_version smallint>0`、`updated_at timestamptz`）**沿用 0025，不新增列、不改列类型**。其中 **`app_secrets.updated_by bigint REFERENCES users(id) ON DELETE SET NULL` 保持 0025:85 原样：可空、删除用户时置 NULL，本包不得 `SET NOT NULL`、不得删 `ON DELETE SET NULL`**（V32-01）——迁移/系统服务端写入（如 `wechatpay_api_v3_key_previous` 轮换、env 导入）允许无后台用户，现码 `crates/adapters/src/repositories/settings.rs:229` 的 `upsert_secret(..., updated_by: Option<i64>, ...)` 直接 bind 可空值；**NOT NULL 无 SET NULL 的约束只适用于草稿表 `app_secret_drafts.updated_by`**（草稿必有编辑人，见 R2.2.2 与修订书 §3.2/§7-C6），两张表不得混写为同一字面量。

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

1. **`app_secrets_name_check` 恰为 6 名闭集（SRE-T2 重写，删除恒假 `count(*)=6`）**：`app_secrets` 关系上同名约束在 `pg_constraint` 至多一行，`count(*)=6` 永远为假（结果只能 0/1），禁止再写。可执行 DO 块断言模式（写入终态 assert，失败 `RAISE EXCEPTION` 非零退出）：对唯一行（`conrelid='app_secrets'::regclass AND conname='app_secrets_name_check' AND contype='c'`）取 `pg_get_constraintdef(oid)`，用 `regexp_matches(def, '''([^'']+)''', 'g')` 提取全部字符串字面量并排序，断言与期望 6 名闭集**精确相等**（既证明 6 名全部出现，也排除第 7 个名称）：`ARRAY['amap_key','amap_security_code','miniprogram_app_secret','wechatpay_api_v3_key','wechatpay_api_v3_key_previous','wechatpay_mch_private_key']`；约束缺失同样 `RAISE EXCEPTION`。
2. `has_table_privilege('b2b_ro','app_secrets','SELECT') = false`，且 `INSERT/UPDATE/DELETE` 均 false；`has_table_privilege('b2b_ro','app_secrets_meta','SELECT') = true`，且视图仅三列可查（`information_schema.columns` 断言列集合恰为 `{name,key_version,updated_at}`）。
3. `has_table_privilege` 的特权参数按**逗号**分隔、每项须是合法特权名，**禁止斜杠串**（V32-03-C：`'SELECT/INSERT/DELETE'` 会被 PG 当作单一特权名报 `invalid privilege type`）。逐项断言并以 `AND` 连接：`has_table_privilege('b2b_app','app_secrets','SELECT') = true AND has_table_privilege('b2b_app','app_secrets','INSERT') = true AND has_table_privilege('b2b_app','app_secrets','DELETE') = true`（或合法逗号串 `'SELECT,INSERT,DELETE'`，推荐逐项，与本条第 2 项及 0025 assert 现有写法一致）；`has_column_privilege('b2b_app','app_secrets','name','UPDATE') = false`，5 个密文/审计列 UPDATE = true。
4. **（SRE-T2）终态 assert 不含可变权限状态**：`NOT EXISTS (SELECT 1 FROM permission_groups WHERE 'settings.credentials.manage' = ANY(permissions))` **移出终态 assert**（授权后重跑必失败，与 R5.1 步骤 4 / R5.2 重跑 verify 冲突）；该检查仅保留在 `0031_upgrade_assert.sql`（升级 job 刚迁到 31、尚未授权时执行）与**环境首次 bootstrap** 的 P1 带外授权前置检查（R1.3-2、R5.1 步骤 4；常规重部署/R5.2 恢复按目标组幂等，见 R1.3-2 与 H-T7）。终态 assert 只断言对象/约束/ACL 等持久结构不变量；**终态文件只含第 1～3 项**，由 `b2b_migrator`（或属主/DBA）执行，不得包含第 5 项 `SET ROLE`。
5. **负向 SQL 证据（H-T2：不属终态 assert 文件内容，独立脚本/独立会话执行并入 EVID-03）**：由**超级用户**或**显式被 `GRANT b2b_ro TO <核验角色>` 的受控核验角色**在独立会话内 `SET LOCAL ROLE b2b_ro`（`SET ROLE` 本身必须成功并作为独立前置断言；失败即测试基础设施错误，不记作通过），随后只执行目标语句并仅捕获其 SQLSTATE：`SELECT * FROM app_secrets` → **42501**；`SELECT cipher_text FROM app_secrets_meta` → **42703**（视图无此列）；`SELECT name FROM app_secrets_meta` → 成功。基线 `b2b_migrator` 为 NOINHERIT 且仅被授 `b2b_app`、未被授 `b2b_ro`（`deploy/postgres/10_bootstrap_roles.sh:43-45`），终态 verify 文件不得包含 `SET ROLE`，也不得由 `b2b_migrator` 执行负向攻击步骤；实现**不**修改 `b2b_migrator` 授权（二选一写死为独立脚本会话方案）。

`0031_upgrade_assert.sql` 断言「迁移到 0031 后」上述对象与授权（第 1～3 项，内容与终态一致）**并额外包含第 4 项初始无组持码检查**（该阶段未授权，恒真）；阶段文件随 0031 首次进入升级路径（CI 升级 job 版本 31 阶段执行）。终态文件 `0031_settings_credentials_closure_assert.sql` 可重复执行，不含第 4 项。

### R2.1.5 0025 两个断言文件的唯一处置（D-拍6 / Z-03）

| 文件 | 处置（唯一，禁止再写「保留历史语义不动」覆盖终态文件） |
| --- | --- |
| `migrations/verify/0025_admin_settings_and_secrets_assert.sql` | **更新为终态新不变量**：把 L200-205 附近 `has_table_privilege('b2b_ro','app_secrets','SELECT') = true` 的期望**反转为 false**；新增 `app_secrets_meta` 视图存在、仅三列、`b2b_ro/b2b_app` 对视图 SELECT=true 的断言；新增基表 `b2b_ro` 的 SELECT/INSERT/UPDATE/DELETE 全 false、`b2b_app` 列级 UPDATE 白名单断言。该文件继续留在 CI 终态固定列表（`ci.yml:314` 附近），在最终库上执行必须通过 |
| `migrations/verify/0025_upgrade_assert.sql` | **保留 0025 阶段历史语义不变**（0025 刚迁移完、0031 尚未执行时：`b2b_ro` 对 `app_secrets` 有 SELECT、无 `app_secrets_meta`）。它只在升级 job 迁移到版本 25 后执行（`ci.yml:1103` 附近），不得用终态期望改写 |

### R2.1.6 迁移器与 CI

- `crates/adapters/src/migrate.rs:39` `EXPECTED_SCHEMA_VERSION` 改为 **34**；`crates/adapters/src/pg.rs:248` 的版本比较逻辑（`max(version) >= EXPECTED_SCHEMA_VERSION`）不动。**（SRE-T2）迁移器不改**：真实边界见 R2 序言（文件内 COMMIT 与台账 INSERT 分离、无 advisory lock）；生产 `b2b-migrate` 采用单执行者部署锁，异常中断先核对对象与 `schema_migrations` 再处置，禁止盲目重跑；CI 迁移 job 各阶段独占同一临时库，不存在并发执行。
- **CI 终态 verify 列表**：基线终态固定列表已执行到 **`0030_visit_photo_unique_assert.sql`（`ci.yml:319`；V32-03-D 更正旧引「305-316 区域」，该区间只到 0027）**，在该行之后按序追加四个终态 assert（四位版本文件名）：`0031_settings_credentials_closure_assert.sql`、`0032_settings_drafts_payment_identity_assert.sql`、`0033_sun_code_scene_and_caches_assert.sql`、`0034_wechat_user_bindings_assert.sql`；其中 `0003_catalog_pricing_assert.sql` 原文件与预期（T4a/T4b/T4c = 00000/23505/23514）**不改**，在 DB 34 上经 0033 列 `DEFAULT`（R2.3.1）继续通过。
- **CI 升级 job（V32-03-D 重写；SRE-T2 修正模板）**：基线升级作业**并非只有 1..25 段**——已包含 0026（版本串 `ci.yml:1119`、`0026_upgrade_assert.sql` 于 L1120）、0028（版本串 `ci.yml:1198`、`0027_future_upgrade_assert.sql` 于 L1200）、0030（`grep '执行 [30]'` 于 L1322、版本串 L1326、`0030_upgrade_assert.sql` L1327、`0029_future_upgrade_assert.sql` L1328、**L1329-1332 为二次幂等段**：L1329 注释、L1330 再跑 `b2b-migrate`、L1332 `grep '执行 []'`）。**保留现有 1..30 全部阶段、硬编码版本串断言与既有 `*_future_upgrade_assert.sql` 文件不动**（仓库实际存在的 future 文件仅 `0027_future_upgrade_assert.sql`/`0028_future_upgrade_assert.sql`/`0029_future_upgrade_assert.sql` 三个；**不存在 `0030_future_upgrade_assert.sql`，禁止臆造 `(NN-1)_future_upgrade_assert.sql`**，future 文件仅在该版本确有时执行）。0031–0034 四个新阶段**一律在 `ci.yml:1332` 之后追加**，每阶段固定模板（必须逐字落实，不得照字面写 `1..NN`）：① **累积目录**：在同一 `UPGRADE_URL` 前序阶段库上，建立包含 `0001..00NN` 全部迁移 SQL 的目录 `/tmp/migrations-00NN-real`（如 0031 阶段为 `/tmp/migrations-0031-real`，复制 `migrations/0001_*.sql`～`migrations/00NN_*.sql`），以 `MIGRATIONS_DIR=/tmp/migrations-00NN-real DATABASE_URL=$UPGRADE_URL ./target/debug/b2b-migrate` 执行，使本次**只应用第 NN 个迁移**（直接复用 `migrations-0030-real` 会输出 `执行 []`；目录只放单文件则 `schema_migrations` 缺 1..NN-1 行，均错误）；② **非补零迁移号断言**：0031 阶段 `grep '执行 \[31\]'`（0032～0034 为 `\[32\]`～`\[34\]`）；③ **完整版本串（H-T2：禁省略号字面）**：以 `psql -Atc "SELECT string_agg(version::text, ',' ORDER BY version) FROM schema_migrations"` 取实际串，与 `seq -s, 1 31` 生成的完整整数串逐值比较相等（0032～0034 段分别改为 `seq -s, 1 32`、`seq -s, 1 33`、`seq -s, 1 34`；与 `ci.yml:1326` 0030 段展开值同格式）；**禁止在模板或 AC 中写含省略号的整数字面串**（必须全量展开或程序化生成比较）；④ **执行本版本阶段断言**：四位文件名 `psql ... -f migrations/verify/0031_upgrade_assert.sql`～`0034_upgrade_assert.sql`（`0031_upgrade_assert.sql` 含初始无组持码检查，R2.1.4）；无随迁 future 文件则不引用；⑤ **二次幂等**：再跑 `b2b-migrate` 并 `grep '执行 []'`。M2 阶段这些 CI 扩展可先随迁移文件在分支就绪，但 **AC-CI-01③ 的全绿门禁归属 M3**（见 R7.2/R7.3，V32-04-B）。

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
  payload        jsonb NOT NULL DEFAULT '{}'::jsonb,  -- 仅非密字段；秘密与秘密引用对象均不进 payload（V31-04）
  created_by     bigint REFERENCES users(id) ON DELETE SET NULL,
  updated_by     bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now()
  -- V31-04：draft_revision/draft_dirty 不在本表，唯一真源是 settings_group_state
);

CREATE TABLE app_secret_drafts (
  "group"      text NOT NULL,
  field        text NOT NULL,
  cipher_text  bytea NOT NULL CONSTRAINT ck_asd_cipher_len CHECK (octet_length(cipher_text) > 16),
  nonce        bytea NOT NULL CONSTRAINT ck_asd_nonce_len CHECK (octet_length(nonce) = 12),
  key_version  smallint NOT NULL CONSTRAINT ck_asd_key_ver CHECK (key_version > 0),
  -- V31-05/V32-01：本表 updated_by 为 NOT NULL 且无 ON DELETE SET NULL（草稿必有编辑人，
  -- 用户删除走人员停用/改派，不删审计主体）；注意与 app_secrets.updated_by 区分——
  -- 后者沿用 0025 可空 + ON DELETE SET NULL（系统/迁移写入可空），两表禁止套用同一约束字面量。
  updated_by   bigint NOT NULL REFERENCES users(id),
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
- 0032 为四组各插一行 `settings_drafts` 初始行（仅 `payload='{}'`），保证 GET 草稿与外键父行存在；`draft_revision=1/draft_dirty=false` 的初始值插在 `settings_group_state`（见下）。

### R2.2.3 组指针表与只增修订表（删除三套指针）

```sql
CREATE TABLE settings_group_state (
  "group"                   text PRIMARY KEY CHECK ("group" IN ('payment','miniprogram','sun_code','map')),
  active_revision           bigint NOT NULL DEFAULT 0 CHECK (active_revision >= 0),  -- 0=从未发布
  draft_revision            bigint NOT NULL DEFAULT 1,  -- 草稿 CAS 与草稿版本号的唯一真源（V31-04）
  draft_dirty               boolean NOT NULL DEFAULT false,  -- 草稿脏标记唯一真源；settings_drafts 不并存同名列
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
-- 有限远哨兵（V31-06）：'infinity' 无法被 sqlx 解码为 DateTime<Utc>，
-- 全仓统一常量 RETIRED_AFTER_FAR_FUTURE = '9999-12-31 23:59:59+00'（Rust 与 SQL 同值）。
CREATE TABLE wechat_platform_keys (
  key_id          text PRIMARY KEY CHECK (char_length(key_id) BETWEEN 1 AND 128), -- 即微信平台证书序列号/key id（唯一序列号列，禁止再建冗余 serial）
  public_key_pem  text NOT NULL,                       -- 仅 SPKI PEM，RSA >= 2048，用例层校验
  fingerprint     char(64) NOT NULL,                   -- sha256(DER 主体公钥) 小写 hex
  status          text NOT NULL DEFAULT 'active' CHECK (status IN ('active','retired')),
  not_before      timestamptz NOT NULL,
  rotated_at      timestamptz NOT NULL DEFAULT now(),  -- 插入锚定；b2b_app 无 UPDATE 本列特权
  retired_after   timestamptz NOT NULL DEFAULT '9999-12-31 23:59:59+00',  -- 禁 NULL；哨兵=尚无退役窗口
  emergency_retired boolean NOT NULL DEFAULT false,
  created_by      bigint REFERENCES users(id) ON DELETE SET NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  -- V31-06 放宽：紧急退役（同事务 status='retired'）或已退役行允许 retired_after < not_before
  -- （空有效区间；运行时 not_before <= ts < retired_after 恒假，验签一律拒绝，安全更严格）；
  -- 仅对仍 active 且非紧急的行保留上界不早于下界的形态约束。
  CONSTRAINT ck_wpk_window CHECK (
    status = 'retired' OR emergency_retired = true OR retired_after >= not_before
  )
);
```

- 既有行**不可更新** `key_id/public_key_pem/fingerprint/not_before/rotated_at`；`b2b_app` 列级 UPDATE 仅 `(status, retired_after, emergency_retired)`（R2.5）。**不存在 `serial` 列**（V31-06 删除：与主键 `key_id` 注释语义重复且 `NOT NULL UNIQUE` 无默认值会与草稿元素不匹配；注意 `shop_settings.wechat_mch_serial_no` 是商户证书序列号，属于另一张表的不同列，保留不动）。
- 不存在 `retired_after IS NULL` 的行（列 NOT NULL；默认有限哨兵只用于「仍 active 且未排退役」）；代码中所有「infinity 上界恒真」判断改为与 `RETIRED_AFTER_FAR_FUTURE` 比较，禁止向 Rust `DateTime<Utc>` 读取 `'infinity'`。

### R2.2.5 `payments` 诊断列（Z-05：不是身份列、不存密钥）

```sql
ALTER TABLE payments ADD COLUMN config_version bigint;  -- 下单捕获的快照版本，仅排序/诊断，无 FK、无密钥历史
```

`payments` 真实列以 `0001_init.sql:563-575` 为准（无 `wechat_mch_id/effective_appid/serial_no/config_revision`），v3 中这些假列名全部删除。`refunds` 真实 CHECK 为 `pending/processing/succeeded/failed/unknown`（**无 closed**），`channel IN ('wechat','offline')`（`0001_init.sql:590-603`）。

### R2.2.6 0032 断言要点

四表/列存在与 CHECK 定义；`app_secret_drafts` 插入 5 个合法组合成功、第 6 组合（如 `(sun_code,app_secret)`、`(payment,previous)`）→ **23514**；`shop_settings` 非法 source_mode/锁定形状 → **23514**；`wechat_platform_keys.retired_after` 不可为 NULL（插入显式 NULL → **23502**），默认值断言为有限哨兵 `'9999-12-31 23:59:59+00'`（V31-06：断言默认值可被 `DateTime<Utc>` 解码，禁止 `'infinity'`）；`information_schema.columns` 断言 `wechat_platform_keys` **不存在 `serial` 列**、`settings_drafts` **不存在 `draft_revision/draft_dirty` 列**、`app_secret_drafts.updated_by` 为 NOT NULL 且无 `ON DELETE SET NULL`；紧急退役行（`status='retired', emergency_retired=true, retired_after < not_before`）可插入（旧 CHECK 下会 23514，新 CHECK 必须放行）；`b2b_ro` 对五张新表（`settings_drafts/app_secret_drafts/settings_group_state/settings_revisions/wechat_platform_keys`）任意 SELECT → **42501**；`b2b_app` 对 `settings_revisions` UPDATE/DELETE → **42501**，对 `wechat_platform_keys.rotated_at` UPDATE → **42501**。

## R2.3 0033 — 太阳码 scene 回填与微信令牌/图片缓存（RN-09/RN-10）

文件：`migrations/0033_sun_code_scene_and_caches.sql`。

### R2.3.1 `salesperson_invites.scene_key`（表在 `migrations/0003_customer_catalog_pricing.sql:69-83`，迁移文件仅此一个 0003；verify 断言文件名为 `0003_catalog_pricing_assert.sql`；SRE-T1 合并重写，本版按 H-01 更正文件名）

**结论：不回改 0003 任何字节，也不改 `0003_catalog_pricing_assert.sql` 原预期；0033 在加列时同时给列 `DEFAULT`，让「旧代码省略 scene_key 的 INSERT」在 DB 34 上继续 00000 成功并得到合法 22 字符键。**

```sql
BEGIN;
SET LOCAL lock_timeout = '3s';          -- SRE-T1：显式锁超时，超限即中止窗口，不得继续
SET LOCAL statement_timeout = '60s';

-- 1) 加列：DEFAULT 表达式与回填公式逐字节相同（16 随机字节 → base64url 去填充 = 22 字符；禁 lower()、禁截短）
ALTER TABLE salesperson_invites
  ADD COLUMN scene_key text
  DEFAULT replace(replace(rtrim(encode(gen_random_bytes(16),'base64'), '='), '+', '-'), '/', '_');

-- 2) 回填既有行（与 DEFAULT 同一表达式）
UPDATE salesperson_invites
   SET scene_key = replace(replace(rtrim(encode(gen_random_bytes(16),'base64'), '='), '+', '-'), '/', '_')
 WHERE scene_key IS NULL;

-- 3) 回填后断言（DO 块，失败 RAISE EXCEPTION 使迁移失败）：
--   count(*) FILTER (WHERE scene_key IS NULL) = 0
--   count(*) FILTER (WHERE char_length(scene_key) <> 22) = 0
--   count(*) FILTER (WHERE scene_key !~ '^[A-Za-z0-9_-]{22}$') = 0
--   count(*) - count(DISTINCT scene_key) = 0
-- 4) 非空：列已有 DEFAULT；因 DEFAULT 含易失表达式 gen_random_bytes，ADD COLUMN 会重写表体并把既有行直接填为合法 22 字符键（下方 UPDATE ... WHERE scene_key IS NULL 仅 0 行兜底）；随后 SET NOT NULL 另做一次全表非空扫描以打 NOT NULL 标记（旧「PG 11+ 加列即计数校验、无 rewrite」表述作废，历史版本按 §三-7 改准）
ALTER TABLE salesperson_invites ALTER COLUMN scene_key SET NOT NULL;
-- 5) 具名 CHECK（V32-03-A：21/23 字符直插必 23514）
ALTER TABLE salesperson_invites
  ADD CONSTRAINT ck_salesperson_invites_scene_key
  CHECK (char_length(scene_key) = 22 AND scene_key ~ '^[A-Za-z0-9_-]{22}$');
-- 6) 唯一索引（重复合法键 23505）
CREATE UNIQUE INDEX uq_salesperson_invites_scene_key ON salesperson_invites(scene_key);
COMMIT;
```

**旧代码/旧镜像兼容与不回改 0003 的证明责任（SRE-T1）**：

- 既有终态断言 `migrations/verify/0003_catalog_pricing_assert.sql:113-126` 的 T4a/T4b/T4c 按**真实文件逐条核对（本版按 H-01 更正归属）**：**T4a**（L113-116）省略 `scene_key` 的合法插入（`token='opaque-token-1', share_target='home'`）→ **00000**；**T4b**（L118-121）同一 `token='opaque-token-1'` 再插 → 撞 **`token` 唯一约束 → 23505**（不是 23514）；**T4c**（L123-126）新 `token='opaque-token-2'`、非法 `share_target='poster'` → 撞 **`share_target` CHECK `ck_salesperson_invites_share_target_check` → 23514**（不是 23505）；三条均**原样保留不改**。在 DB 34 上：旧代码 `crates/adapters/src/repositories/customers.rs:1181-1215` 原样 `INSERT INTO salesperson_invites(...)`（**省略 scene_key**）由列 `DEFAULT` 自动生成合法键 → **00000**，因此 T4a 仍过；T4b/T4c 分别因 `token` 唯一与 `share_target` CHECK 原样得到 23505/23514；另作负向用例：显式 `scene_key` 21/23 字符或非法字符 → **23514**、显式重复合法 `scene_key` → **23505**、显式 `scene_key = NULL` → **23502**（与「缺省省略由 DEFAULT 填充」区分）。迁移文件 `migrations/0003_customer_catalog_pricing.sql` 不改（仓库无 0003 的阶段 upgrade 断言文件，仅终态 `0003_catalog_pricing_assert.sql`，不引用不存在的文件）。
- 旧镜像（上一版二进制，只写 `token`，不写 `scene_key`）在 DB 34 上创建邀请**继续成功**（依赖列 `DEFAULT`）；基线测试夹具 `crates/app/tests/customer_security.rs:2106-2107` 等直接 `INSERT ... (token, ...)` 的语句同样依赖 `DEFAULT` 或在新代码夹具中显式写 `scene_key`（测试夹具随本包同 PR 适配，不算改 0003 历史断言）。
- **新代码写入契约（SRE-T1 冻结）**：新邀请创建路径（持久层 `customers.rs:1181-1215` 与用例）**每次必须同时显式写 `token` 与 `scene_key`**：`token` 仍是 `text NOT NULL UNIQUE`（`0003:71`，供 E13 旧链接）；`scene_key` 用与 `DEFAULT`/回填相同的 22 字符 base64url 公式生成并写入（禁 `lower()`、禁截短）。若 `uq_salesperson_invites_scene_key` 冲突 **23505**：事务回滚后重新生成并重试，**有界 ≤3 次**，禁止跨客户复用或改写既有键；仍失败返回 500 服务端内部错误（**`INTERNAL`**，R4.0.2 闭集；旧写带 `_ERROR` 后缀的错误码不在码表，H-01 更正）并告警。**不得**以「列有 DEFAULT」为由让新代码省略 `scene_key`（避免新逻辑依赖隐式默认、也避免显式 NULL 回归）。
- **迁移时长/锁风险与上线计划（SRE-T1）**：0033 顶部显式 `SET LOCAL lock_timeout = '3s'`、`SET LOCAL statement_timeout = '60s'`；F1 栅栏只拦配置面写，**不拦业务邀请创建**，上线窗口内可能有并发 INSERT，故迁移前先由运维只读预检行数（如 `SELECT count(*), pg_size_pretty(pg_total_relation_size('salesperson_invites'))`）评估 `ADD COLUMN`（带易失 `DEFAULT` 需重写表体）与 `CREATE UNIQUE INDEX`（非 CONCURRENTLY，持 `SHARE` 锁）耗时；拿不到锁或超 `lock_timeout` 即迁移失败中止窗口、不得盲目重跑（R2 序言单执行者部署锁），改约低峰窗口或另行书面批准后改用 `CREATE UNIQUE INDEX CONCURRENTLY`（需移出事务块、单独变更评审）；迁移证据入 EVID-02/EVID-11。
- 不设 BEFORE INSERT 触发器：列 `DEFAULT` 已覆盖所有省略 `scene_key` 的旧式 INSERT；显式 NULL 直插保持 23502/23514 的负向语义，更易被断言覆盖，不引入额外触发器对象。

> **与 AC-SUN2-01 的对应（V32-03 + SRE-T1）**：合法 `scene_key` 长度固定 **22** 字符（base64url，`16` 随机字节编码去填充）；AC 中「插入 21 或 23 字符 → 23514 `check_violation`」由具名约束 `ck_salesperson_invites_scene_key` 保证；「省略 scene_key 的旧式 INSERT → 00000 且落库为 22 字符合法键」与「0003 终态 assert 原样通过」为 SRE-T1 新增子例。


### R2.3.2 `wx_token_cache`（可丢弃令牌密文表，修订书 §3.3）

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

- `scene_key`：NOT NULL + 列 `DEFAULT`（与回填同一 22 字符 base64url 公式）+ 具名 CHECK `ck_salesperson_invites_scene_key`（22 字符正则，V32-03-A）+ 唯一索引 `uq_salesperson_invites_scene_key`。**SRE-T1 子例**：① 旧式 INSERT 省略 `scene_key` → **00000** 且该行 `scene_key` 匹配 `^[A-Za-z0-9_-]{22}$`；② 显式插入 **21 或 23** 字符 → **23514 `check_violation`**（约束名可在 `constraint_name` 断言）；③ 显式 `NULL` → **23502**；④ 重复合法键 → **23505**；⑤ DB 34 上原样执行 `migrations/verify/0003_catalog_pricing_assert.sql` 全绿（T4a/T4b/T4c 原预期 00000/23505/23514 不变）；⑥ 新代码用例断言每次创建邀请写入非空 `token` 与非空 `scene_key`，强制注入同键冲突时 23505 重试 ≤3 次后成功且不跨客户复用。
- 索引/约束/默认值对象断言：`pg_attrdef` 存在 `scene_key` 默认表达式（`adbin` 非空）；`pg_constraint` 存在具名 CHECK；`pg_indexes` 存在唯一索引。
- 两缓存表 CHECK：非法 content_type → **23514**、空 bytea → **23514**。
- **授权事实（V32-03-B 更正，V33-N5 复核）**：`salesperson_invites` 的 SELECT 已由基线 **0003_customer_catalog_pricing.sql:194-198**（GRANT SELECT 语句起 L194、`TO b2b_ro;` 在 L198） 授予 `b2b_ro`（同批含 `salesperson_invites` 定义/注释/授权；0027 未改其授权）；`wx_token_cache`、`wx_sun_code_cache` 与 `app_secret_drafts` 对 `b2b_ro` 无任何特权（R2.5 矩阵逐项 `has_table_privilege` 断言为 false，见 R2.5 唯一矩阵的 `salesperson_invites.scene_key` 行同口径——历史版本行号以 R10.8 实测为准，不再写死旧行号）。
- `b2b_app` 对 `wx_token_cache/wx_sun_code_cache` 有 SELECT/INSERT/UPDATE/DELETE；对 `salesperson_invites` 的既有权限不被本迁移扩大（`scene_key` 随表既有 SELECT/INSERT/UPDATE 权限生效，不单独 GRANT；R2.5 矩阵）。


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
| `wechat_platform_keys`（0032） | **无任何特权** | SELECT, INSERT；列级 UPDATE 仅 `(status,retired_after,emergency_retired)`；`not_before/rotated_at/public_key_pem/key_id/fingerprint` 不可 UPDATE（V31-06 后该表无 `serial` 列）；无 DELETE | ALL |
| `salesperson_invites.scene_key`（0033 加列） | 随表既有 SELECT | 随表既有 SELECT/INSERT/UPDATE | ALL |
| `wx_token_cache`（0033） | **无任何特权** | SELECT, INSERT, UPDATE, DELETE（UPSERT 与 TRUNCATE 由迁移/运维角色执行；应用角色给 DELETE 以支持清理） | ALL（TRUNCATE 仅属主/超级用户；PITR runbook 用迁移/运维账号） |
| `wx_sun_code_cache`（0033） | **无任何特权** | SELECT, INSERT, UPDATE, DELETE | ALL |
| `wechat_user_bindings`（0034） | **无任何特权（含 SELECT）** | SELECT, INSERT；列级 UPDATE `(last_login_at,unionid)`；无 DELETE | ALL |
| `idempotency_keys`（0001 建表/0002 加 `actor_identity_id` 与三元唯一索引；0025 未改） | 随 0001/0002 既有（只读角色 SELECT 以 verify 为准；应用角色 SELECT/INSERT/UPDATE/DELETE claim） | 同现码 `platform.rs` 所需 | ALL |
| `audit_logs`（0001） | 随既有（E8 审计查询走应用角色与 Staff 授权，不直接给 ro 新权） | 随既有 INSERT/SELECT | ALL |

CI 增加**授权变异测试**（C5-5）：在临时分支/临时库分别删除一条 REVOKE 或一条 GRANT，对应 `00xx_assert.sql` 必须失败（脚本化：`grep -q` 断言文件含期望特权函数 + 真实 SET ROLE 攻击），防止断言与迁移同时漂移。

## R2.6 CI、测试环境变量与 b3 既有套件改写清单（Z-02）

### R2.6.1 CI 环境变量（`.github/workflows/ci.yml` b3 step，现 L584-590）

b3 step 的 `env:` 在现有 `SQLX_OFFLINE/B2B_TEST_DATABASE_URL/B2B_TEST_MIGRATOR_DATABASE_URL` 基础上**必须新增**：

```yaml
          PUBLIC_BASE_URL: "https://mall.example.com"   # 测试 origin（含 https、无路径/query/尾斜杠，端口缺省）
          IDEMPOTENCY_HMAC_KEY: "test-idempotency-hmac-key-0001"  # 恰 36 字节测试值（>=32），与 R1.6 向量一致
          APP_ENV: "development"                         # V31-07：必须是合法 Environment 值；"test" 会被 Config::from_env 拒绝（config.rs:150-159）
```

- `APP_ENV` 合法值以 `crates/app/src/config.rs:150-159` 现码为准：`production`/`prod` → `Production`，`development`/`dev`/缺省 → `Development`；**不存在 `test` 变体**，CI 与 test-support 一律用 `development`。
- 生产判定**统一调用 `Environment::is_production()` 方法**（`Environment::is_production(self)` 定义于 `config.rs:24-29`；V32-05-D 更正旧稿「唯一写法是 `config.environment.is_production()`」的过窄限定）：接收者可为 `config.environment`（`server.rs:69`）、`state.environment`（`health.rs:40`、`customer.rs:155`）、局部 `environment`/`self.environment`（`config.rs:355/363/423/436/483`）等任意合法表达式。CI 守卫（AC-CI-01②）用**负向断言**而非只匹配一个变量名的正向 grep：① 禁止声明或调用自由函数 `config::is_production(` / `crates::app::config::is_production(`（基线不存在该函数）；② 禁止把 `APP_ENV` 与 `"production"`/`"prod"` 字面量直接做 `==`/`!=` 比较（环境字符串只能经 `Environment::from_env` 解析后调方法）；③ 不限制 `.is_production()` 的接收者变量名。
- `PUBLIC_BASE_URL` 是**本包新增 env**（基线全仓 Rust 零引用）：生产缺失或非法启动 fail-closed；非生产（`!config.environment.is_production()`）允许由 test-support 注入缺省 **`http://127.0.0.1:8080`**（V31 非阻断：旧稿 `http://127.0.0.1:0` 端口 0 虽能过语法正则但不可作为真实回调 origin，作废；也可用无端口的 `http://127.0.0.1`）仅用于不发外呼的单测；b3 真库集成测试必须显式注入上面的 `https://mall.example.com`。
- **合法 origin 规则（SRE-T4 重写：正则仅初筛，canonical 由 URL 解析器求值；两处必须同口径）**：`PUBLIC_BASE_URL` 与 `notify_url`/`refund_notify_url` 统一走同一个 `canonical_origin()`（新增纯函数，单测覆盖下列正反例）：
  1. 初筛正则：`^https?://[A-Za-z0-9.-]+(:[1-9][0-9]{0,4})?(/)?$`（拒空白/控制字符/userinfo `@`/query `?`/fragment `#`/路径段/IPv6 字面量，路径只允许空或单个根 `/`）；
  2. 解析：用标准 URL 解析器（`url::Url`）解析并逐项拒绝：`username()`/`password()` 非空 → 拒；`query()`/`fragment()` 非 `None` → 拒；`path()` 必须为空或恰为 `/`；`host` 必须为域名（拒 IP 字面量歧义写法；`localhost` 仅非生产白名单）；端口 `port()` 若存在必须 **1–65535**（`url` 解析已拒 0/越界/非数字，并在错误信息中不回显原值以外的敏感上下文）；
  3. 主机规范化与标签校验：`scheme`/`host` 转小写；host 不得为空、不得含空标签（连续点 `..`）、不得以点开头/结尾、每个标签 1–63 字符且仅 `[a-z0-9-]`、不得以连字符 `-` 开头或结尾；总长 ≤253；
  4. **canonical origin 序列化**：`{scheme}://{canonical_host}` + 仅当端口为非默认端口时追加 `:{port}`；**默认端口归一**：`https` 去 `:443`、`http` 去 `:80`（故 `https://mall.example.com:443/`、`https://Mall.Example.com/` 与 `https://mall.example.com` 三者 canonical 完全相等）；**去根 `/`**：canonical 串永不以 `/` 结尾；比较一律比较 canonical origin，不比较原始输入串；
  5. 生产（`Environment::is_production()`）仅允许 `https`；非生产允许 `http` 但 host 仅限 `127.0.0.1` 或 `localhost`（`http://127.0.0.1:8080` 与 `http://127.0.0.1:8080/` 等价）；
  6. `notify_url`/`refund_notify_url` 的规范化与 `PUBLIC_BASE_URL` 比较见 R3.1.4（两端均先 canonical 再比 scheme+host+port，`:443` 与缺省端口等价，**尾 `/` 归一仅对裸 origin 生效**（`PUBLIC_BASE_URL` 根路径）；`notify_url`/`refund_notify_url` 的固定路径必须逐字节等于 `/api/v1/callbacks/wechatpay/order`、`/refund`，带尾 `/`（`.../order/`、`.../refund/`）一律拒绝且唯一码 422 `CALLBACK_URL_NOT_CANONICAL`）；`PUBLIC_BASE_URL` 非法则生产启动 fail-closed（返回 `ConfigError` 且不回显凭据）。
  7. **AC 正反例（并入 AC-RB03-01 子例）**：正例 `https://mall.example.com:443/` ≡ `https://Mall.Example.com` ≡ `https://mall.example.com`；反例 `https://user:pw@mall.example.com`、`https://mall.example.com/?a=1`、`https://mall.example.com/#x`、`https://mall.example.com:0`、`https://mall.example.com:65536`、`https://-bad.example.com`、`https://bad..example.com`、`http://mall.example.com`（生产）、`http://example.com`（非生产）全部拒绝（`PUBLIC_BASE_URL` 启动失败；`notify_url`/`refund_notify_url` 提交 → 唯一 422 `CALLBACK_URL_NOT_CANONICAL`（`details:[{field:"notify_url"|"refund_notify_url",reason:"not_canonical"}]`，不得以 `VALIDATION_FAILED` 替代））。

- `IDEMPOTENCY_HMAC_KEY` 生产缺失/<32 字节启动 fail-closed；测试值仅 CI/本地，不得用于生产。

### R2.6.2 `crates/app/tests/b3_settings_credentials.rs`（3088 行，7 个测试函数）改写清单

| 测试函数（基线行号，V32-06/NB-09 复核为精确值） | 必改点 |
| --- | --- |
| `settings_shop_trade_payment_rw_audit_and_close_timeout_isolation`（L686；审计断言 L1546、旧 PUT L1610、L1700-1810） | ① `group=shop/trade` 非密写入与 `auto_confirm_days` 关单时长断言**保留**（请求体按真实嵌套形状 `{group,values:{...},clear:[]}` 构造，不再用 query `?group=`）；② 支付组直写原 200 断言全部改为 **410 `SETTINGS_LEGACY_WRITE_REMOVED`** 且库值未变，三种真实 body 都要覆盖（`body.group="payment"`+`values`；`body.group="shop"` 但 `values` 内嵌 `wechatpay_*` 键；`body.clear` 含秘密名），并各加一条 query 攻击特征（`?group=payment`）用例；负向判据：同一事务后 `wechat_mch_id`/`notify_url` 等保持原值；③ L1546 审计断言「不含完整 notify_url/mch_id」**反转**为：审计 payload 经白名单 DTO 后**允许**完整 canonical `notify_url` 与完整 `wechat_mch_id`（非秘密），但仍**不得**含 api_v3/私钥/AppSecret 明文或密文；④ `mall.example.com` 改用 `PUBLIC_BASE_URL` 派生 origin，不硬编码拼接 |
| `miniprogram_and_map_secrets_encrypted_masked_and_decryptable`（L1589；map PUT L1830、`confirm:false` 期望 L1832） | ① 两个旧 PUT（miniprogram/map）200/落库断言改为 **410**；② 新链路：E2-D 存草稿（map 两字段与 miniprogram app_secret 各走 5 行闭集）→ 断言 `app_secret_drafts` 密文/nonce/key_version 与 AAD 不可互换 → E2-P 发布 → `app_secrets` active 行可经密钥环解密、GET 掩码；③ `confirm:false` 仍期望 **422 `VALIDATION_FAILED`**（`details[].reason=required`），但请求改打 E2-D；④ 跨 AAD 解密负向：用 `draft:map:amap_key` 的密文以 `amap_key` AAD 解密必须失败（GCM auth failed，映射为解密错误而非 500） |
| `old_key_missing_degrades_reads_writes_and_clear_without_500`（L2048） | 保留「单字段解密失败 `.ok()` 降级 `configured=true,masked=null,decrypt_error=true`、不拖垮其他字段与 clear」语义；clear 改走 E2-D `*_clear` + E2-P；补：该场景 `/health/ready` 仍按 key_version 覆盖裁决（解密失败不导致 503，AC-RB07-02） |
| `password_attempt_rate_limit_returns_429_and_audits_denied`（L2447） | 前 10 次错密码 **422 `VALIDATION_FAILED`**、第 11 次 **429 `RATE_LIMITED`** + `retry_after_seconds`；审计动作统一 `settings.confirm.denied` 且载荷键为 `reason_code`（删除旧动作名/旧 `reason` 键断言）；**V31 非阻断新增**：在窗口内插入一次正确密码（断言 `clear_rate_limit` 生效）后，失败计数归零——随后第 1 次错密码重新为 422 且不再是 429，即「成功后重新计前 10 次」 |
| `settings_manage_forbidden_and_bootstrap_grant`（L2555） | 补：非 Staff 身份持 `settings.credentials.manage` 仍 **403 `FORBIDDEN`** + `access.denied`；向含非 Staff 成员的组委派该码 → **403** + 审计 **`permission.change`（`result="failed"`、`change="grant_delegation_denied"`）**（V32-06-A：旧动作名 `permission.change.denied` 已废弃，不得作为期望审计值）；引导管理员无该码时授予 → 403（RN-01）；迁移后初始无组持码的 SQL 断言 |
| `password_confirm_does_not_trim_leading_or_trailing_spaces`（L2914） | 保留；改打 E2-D/E2-P 敏感操作，口令含首尾空格按原文 Argon2 校验 → 422 `incorrect` |
| `readiness_secrets_check_is_200_when_keyring_covers_all_versions`（L3043；SRE-T3 重写） | 保留并强化：仅 active `app_secrets` 6 名行 `key_version` 全覆盖时 **200**；制造 active 行无覆盖版本 → **503**，响应体仍为基线 `Readiness{status,checks:[{name,status,detail?}]}`（`crates/core/src/health.rs:17-22,52-66`；检查项名 `database`/`schema`/`secrets`/`fence`），**响应体不含 `active_key_version`/`missing_key_versions`**（这两字段只出现在告警日志 `state.rs:1213-1216` 与断言日志捕获，生产响应 `detail` 仅通用串「凭据密钥环不完整」）；`schema_migrations` 无 `dirty` 列，`schema` 判定为 `max(version) >= EXPECTED_SCHEMA_VERSION`（DB 34 上旧镜像期望 30 仍 200，`pg.rs:241-255` 不动）；`fence=rolling`/`rollback` 时 `fence` 项 `status=up`、`/health/ready` 仍 **200**；`schema` 缺版本（如 29）→ 503。 |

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

1. **E2-D 保存草稿**：`expected_draft_revision` 为必带整数 CAS 谓词（首次保存用种子行 `1`）；与库内 **`settings_group_state.draft_revision`（唯一真源，V31-04）** 不符 → **409 `DRAFT_REVISION_CONFLICT`**：`details` 为非行级 FieldError，实际序列化只有两键 `{"field":"expected_draft_revision","reason":"stale"}`（**无 `index` 键**，V32-02；禁止写 `index:null`，禁止在 `details[0]` 内塞 `current` 等白名单外字段）；**库内当前草稿版本号放在信封顶层新增可选键 `current_draft_revision`（整数，V32-02 已登记为 `ErrorBody` 扩展，见 R4.0.1）**。全局 `expected_version` 仅作可选提示，**不阻塞草稿保存、不递增 `shop_settings.version`**（Z-04 非阻断项 3 定稿）。
2. 规范化后 `values + secrets 指纹集合 + clears` 与现存草稿完全相同：返回 **200 `{unchanged:true, draft_revision, draft_dirty}`**（两值读自 `settings_group_state`），不递增 revision、不写审计（幂等键重放走 R1.6 缓存响应，不进用例）。
3. 有实际变化：单事务 upsert `settings_drafts.payload`（仅非密 `values`）与 `updated_by`；**`settings_group_state.draft_revision=draft_revision+1`、`draft_dirty=true`**（`settings_drafts` 无这两列，V31-04）；秘密按 R3.1.3 单独写 `app_secret_drafts`；写审计 `settings.draft.saved`（只含组、revision、变更字段名与秘密指纹，不含值）。
4. **E2-X 丢弃**：必带 `confirm=true`、顶层 `current_password`（敏感组；`sun_code` 组按 R1.1 例外免密码）、`Idempotency-Key`、`expected_version`（全局 CAS 谓词，仅校验不递增）与 `expected_draft_revision`。事务内：删该组 `app_secret_drafts` 行；把该组最近一次 `settings_revisions.payload` 回置到 `settings_drafts.payload` 时**只允许拷贝非密 values 白名单键**（按 R3.1.2 该组键集合逐键过滤），**必须剥离全部秘密引用对象**（revision payload 中的 `{name,key_version,fingerprint,masked_tail}` 结构）——`settings_drafts.payload` 是非密 jsonb，禁止整份回置含秘密引用的 revision payload（V31-04；秘密本体已随 `DELETE app_secret_drafts` 删除，引用对象也不得残留）；从未发布则置 `'{}'`；`settings_group_state` 中 `draft_revision+1`、`draft_dirty=false`；审计 `settings.draft.discarded`。CAS 失败分别返回 409 `CONFIG_VERSION_CONFLICT` / `DRAFT_REVISION_CONFLICT`（同样用顶层 `current_draft_revision`）。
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

### R3.1.4 URL canonical 与 `PUBLIC_BASE_URL`（SRE-T4 合并重写）

1. `notify_url`/`refund_notify_url` 提交值必须先经与 `PUBLIC_BASE_URL` **完全相同**的 canonical origin 规则（R2.6.1 第 1–5 条：正则初筛 + URL 解析器；去根 `/`；默认端口归一 `https:443`/`http:80`；拒 userinfo/query/fragment；主机标签校验；生产仅 `https`、非生产 `http` 仅 `127.0.0.1`/`localhost`），得到 `canonical(origin)` 后再与 `canonical(PUBLIC_BASE_URL)` 比较 scheme+host+port 相等（因此 `https://mall.example.com:443/` 与 `https://mall.example.com` 等价、带/不带尾 `/` 等价）。固定路径以基线 `crates/app/src/router.rs:307-312` 实际注册为唯一真理：支付通知 **`/api/v1/callbacks/wechatpay/order`**、退款通知 **`/api/v1/callbacks/wechatpay/refund`**（路径本身不做尾斜杠容错：带尾 `/` 的 `/api/v1/callbacks/wechatpay/order/`、`/api/v1/callbacks/wechatpay/refund/` 必须拒绝并返回 422 `CALLBACK_URL_NOT_CANONICAL`；query 不允许，`?` 已拒）。不满足 → **422 `CALLBACK_URL_NOT_CANONICAL`**（`details:[{field:"notify_url"|"refund_notify_url",reason:"not_canonical"}]`），不写库；`PUBLIC_BASE_URL` 自身非法 → 生产启动 fail-closed。
2. `PUBLIC_BASE_URL` 规则与测试注入见 R2.6.1；它只用于 canonical 校验与太阳码/链接组装，不进秘密日志。env 模式 `source_mode='env'` 下 `PAYMENT_NOTIFY_URL`（及可选 `PAYMENT_REFUND_NOTIFY_URL`）同样过本规则。
3. 预算/缓存与旧值：公开链接与回调 URL 一律由 canonical origin 拼接；不得在代码其他位置用字符串拼接/正则 `trim_end_matches('/')` 自造第二套规范化（单测对照 R2.6.1 第 7 条正反例）。


### R3.1.5 E2-P 发布事务（跨组原子；唯一推进 `config_version` 的业务动作之一）

`PublishRequest`（R4.2 完整 schema）关键约束：

- **跨组字段唯一契约（Z-04）**：`group?: string`（单组便捷形式）与 `groups?: string[]`（1–2 个组，元素闭集同 CHECK）二选一；两者都缺 → 422 `VALIDATION_FAILED`；同时出现且 `groups !== [group]` → **422 `REQUEST_FIELD_UNKNOWN`**（`details:[{field:"groups",reason:"conflicts_with_group"}]`）。服务端**不做**「自动并入关联支付草稿」的隐式行为；需要同事务发布 miniprogram+payment 时客户端必须显式传 `groups:["miniprogram","payment"]`。
- 必带 `expected_version`（全局 CAS）、`confirm=true`、`Idempotency-Key`；敏感组必带顶层 `current_password`（`sun_code` 例外按 R1.1）；`attestations: string[]` 按 R3.5。
- 可选发布参数：`draft_revisions?: object`（组→期望 draft_revision 的 CAS 映射）、`retire_window_hours?: integer`（默认 24，1–72）、`extended_retire?: boolean`（`retire_window_hours>24` 时必须为 true，否则 **422 `RETIRE_WINDOW_CONFIRM_REQUIRED`**；`>72` 或 `<1` → **422 `RETIRE_WINDOW_OUT_OF_RANGE`**）、`previous_window_hours?: integer`（默认 24，1–24）、`emergency_retire_key_ids?: string[]`、`change_summary?: string`（≤500）。

发布事务固定顺序：

1. `BEGIN`；`SELECT ... FROM shop_settings WHERE id=1 FOR UPDATE`（行锁串行化发布），并 `SELECT pg_advisory_xact_lock(hashtext('config:payment_identity')::bigint)`（与 R3.3.3 下单共享锁互斥）。
2. 读当前 `version`：与 `expected_version` 不符 → **409 `CONFIG_VERSION_CONFLICT`**（响应体顶层带已登记的可选扩展键 `current_version`（整数，V32-02，见 R4.0.1），与 `current_draft_revision` 同为 `ErrorBody` 显式扩展，非 `details` 内字段），回滚。
3. 对每个目标组：锁 `settings_drafts` 与 `settings_group_state` 行；若传 `draft_revisions` 且与 **`settings_group_state.draft_revision`** 不符 → **409 `DRAFT_REVISION_CONFLICT`**。
4. 判定每组是否有变化（canonical payload、秘密指纹集合、clears、公钥差集、发布参数）；**对 payment 组还必须把当前 `shop_settings.payment_source_mode` 纳入判据（V31-04）**：当 `payment_source_mode='env'` 时，即使草稿 canonical payload 与库内值逐字段相同，也判定为「含 source_mode 迁移项的变化」（env→db 回切），**不得返回 `unchanged:true`**——否则 E2-V 后同一草稿将无法经 E2-P 回到 db。**所有目标组均无变化**：提交只读事务，返回 **200 `{unchanged:true, config_version:当前version, groups:[...]}`**，不递增 version、不新增 revision、不写 `settings.draft.published`（Idempotency-Key 重放除外）。
5. 校验：R3.1.2 格式、R3.5 attestations、R3.4.3 公钥差集参数；支付组若执行首次身份绑定，按 R3.3.1 检查全部前置并写锁定列。
6. 秘密落 active：草稿密文解密→active AAD+新 nonce 重加密 upsert `app_secrets`；APIv3 轮换按 R3.4.4；公钥差集按 R3.4.3 写 `wechat_platform_keys`。
7. 非密值 UPDATE `shop_settings` 对应列与 `version=version+1`，**按目标组条件生效（V31-04 互斥修正）**：仅当本次目标组**包含 `payment`** 时，才更新支付列并置 `payment_source_mode='db'`、按发布值写 `online_pay_enabled`（经 E2-V 回切 env 后，支付组成功 E2-P 表示回到 db 模式）；目标组仅为 `miniprogram`/`map`/`sun_code` 时，**严禁触碰 `payment_source_mode` 与 `online_pay_enabled`**（旧稿步骤 7 无条件写两列作废）。
8. **每组插一行 `settings_revisions`（SRE-T5 契约冻结）**：`revision_no = COALESCE((SELECT max(revision_no) FROM settings_revisions WHERE "group" = :g), 0) + 1`（本事务已持 `shop_settings FOR UPDATE` 与组状态行锁，全局串行，**不产生 `UNIQUE("group",revision_no)` 23505**）；`config_version`=本次新版本；`attestations` 为排序去重后的数组；**`payload` 恒为完整非密快照**（该组 R3.1.2 白名单全部非密键的发布值 + 秘密引用 `{name,key_version,fingerprint,masked_tail}`，不足/缺键视为内部错误中止事务）；更新 `settings_group_state`：**`active_revision = 新插入行的 revision_no`**（**删除旧写法 `active_revision=draft_revision`**——`draft_revision` 只是草稿 CAS 计数，与 `revision_no` 不同序列，二者只可并存不可相等绑定）、`draft_dirty=false`、`last_published_config_version=新版本`、`draft_revision` 保持原值不变。
9. 写审计 `settings.draft.published`（R3.6.2）；提交后通过快照持有者 reload（或进程内同步替换）产出新 `ConfigSnapshot`（R3.2），E6 reload 为兜底手动入口。
10. 成功响应 **200**：`{config_version, source_mode:<发布后 shop_settings.payment_source_mode 实际值：payment 组发布为 "db"，否则回显未变的 "env"/"db">, groups:[{group, active_revision, draft_revision, unchanged:false}], attestations_recorded:[...]}`。
- **`settings_revisions` / `active_revision` payload 不变量（SRE-T5；本版按 H-04 更正 E2-R 数据源与 E2-X 表述）**：① `revision_no` 按组从 1 单调递增、只增不改（`UNIQUE("group",revision_no)` 永不由本流程触发 23505）；② `settings_group_state.active_revision` 恒等于该组最新一行 `settings_revisions.revision_no`（E2-P 与 E2-V 均如此；回滚历史指针仅走 E2-R 草稿，不改 `active_revision`，`active_revision` 只指向已发布行）；③ `payload` 恒为该组完整非密闭集 + 允许的秘密引用对象，不得只存本次变更键；**`E2-X`（丢弃草稿）**以 **`active_revision` 指向的完整 `payload` 非密白名单值**重置 `settings_drafts.payload`（不是「还原草稿」）；**`E2-R`（回滚生成草稿）按请求的 `target_revision_no`（或 `target_config_version`，二选一）定位目标 `settings_revisions` 行（目标不存在 → 404 `NOT_FOUND`，R3.1.1-5/R4.1）**，把该**目标行**的完整 `payload` 非密白名单值拷入草稿；两者均不得改读旧的 `settings_drafts.payload` 残片或拼零散键；④ E2-V 作为 payment 组的一次特殊发布，同样遵守 ①～③（见 R5.2 与 R4.2.3）。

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
    pub gateway_disabled: bool,                  // 进程 env PAYMENT_OUTBOUND_BREAKER=on 的全局出站熔断（SRE-T6；本版按 H-02 与 PAYMENT_GATEWAY 三值装配解耦；DB/env 两模式均承载，最高优先；默认 off、不入库、不热改）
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
2. **持有者与跨副本自动收敛（SRE-T5，合并重写）**：`SettingsSnapshotHolder`（arc-swap 或等效 `RwLock<Arc<ConfigSnapshot>>`）在启动、E2-P 提交后、E2-V 提交后、E6 reload 成功后原子替换；**并新增自动收敛机制（不依赖运维调用 E6）**：① 每个运行时消费者在取本次 lease 前做一次轻量版本校验——`SELECT version FROM shop_settings WHERE id=1`，同一实例该检查至多每 **5s** 一次（结果进程内缓存，负缓存不延长）；② 每实例后台刷新任务每 **5s** 轮询一次 `shop_settings.version`，发现 DB 版本 `>` 本地 `config_version` 时经单只读事务重建并**单调替换**（DB 版本不增大绝不回退本地版本）；③ 本实例任意配置写提交（E2-P/E2-V/E6）后立即触发一次同步重建；④ 收敛 SLA：发布/回滚提交后 **≤15s**（3 个轮询周期）全实例生效；⑤ 指标与告警：每实例导出 `config_snapshot_version`、`config_snapshot_lag_seconds`（本机当前时间 − 最近一次成功重建时间）/或等价的 `config_snapshot_db_minus_local_version`、以及 `settings_write_fence{mode}`；`config_snapshot_lag_seconds > 15` 持续 1 分钟告警（值班接入见 R9.1-6）；⑥ 栅栏期间（F1/F2）E6 为 503，配置发布/回滚的副本收敛依赖上述自动收敛或逐实例滚动重启，**不得**以「E6 失败」为由宣称无法收敛；⑦ 每个消费者（E15 回调、E14 查单/同步、退款发起、E9/E10/E11、stable_token、登录、quote、下单、E5 试生成）使用前都受 ① 约束，后续按 R6 双实例用例断言：实例 A 发布后，实例 B 不经 E6 在 15s 内自动切到新版本（EVID-11）。
3. **消费者闭集**（全部只从持有者取快照，禁止旁路 SQL 直读）：`code2Session`、`stable_token`、微信太阳码、报价支付方式计算（`crates/workflows/src/quote.rs:244-245` 对 `crates/adapters/src/repositories/customers.rs:129-145 shop_payment_methods` 的调用改为读快照店铺开关；客户级交集仍用 `crates/modules/src/customer.rs:1517-1523 effective_payment_methods(shop, customer)`）、下单 prepay（`crates/workflows/src/payment.rs`）、支付查单/同步 E14、退款创建/查询、支付与退款回调 E15、高德地图调用。
4. **`source_mode='env'`（回滚桥接，R5.2）**：支付租约字段从基线既有环境变量装配（`crates/app/src/config.rs:408-415`：`PAYMENT_MCH_ID/PAYMENT_APP_ID/PAYMENT_MCH_SERIAL_NO/PAYMENT_PRIVATE_KEY_PATH/PAYMENT_APIV3_KEY/PAYMENT_PLATFORM_PUBLIC_KEY_ID/PAYMENT_PLATFORM_PUBLIC_KEY_PATH/PAYMENT_NOTIFY_URL`，以及 `PAYMENT_GATEWAY/PAYMENT_API_BASE`），`online_pay_enabled` 以 E2-V 同事务写入的 **false** 为准（env 装配不得重新打开它）；小程序/高德仍取 DB active（若旧镜像不消费则不影响）。`source_mode='db'` 为交付目标态，全部从 DB 快照装配。
   - **`refund_notify_url` 的 env 来源（V31 非阻断补齐）**：基线 env 只有订单回调 `PAYMENT_NOTIFY_URL`，没有退款回调变量。env 模式按以下唯一优先级解析：① **本包新增可选 env `PAYMENT_REFUND_NOTIFY_URL`**（若设置则必须通过 R3.1.4 canonical 校验，路径固定 `/api/v1/callbacks/wechatpay/refund`）；② 否则由 `PAYMENT_NOTIFY_URL` 的 origin 与固定退款路径拼接（`origin(PAYMENT_NOTIFY_URL) + /api/v1/callbacks/wechatpay/refund`，即同 origin 替换 path，不保留 `PAYMENT_NOTIFY_URL` 的原 path/query）；③ `PAYMENT_NOTIFY_URL` 缺失时该字段为空，按 R3.4.6 完整性门禁处理（`payment_ready=false`，不得静默用订单回调地址顶替退款路径）。
5. 能力位推导（纯配置完整性，不发网络探测）：`wechat_login_v4a_ready = !miniprogram.app_id.is_empty() && app_secret.is_some()`；`sun_code_ready` 同 + 缓存表可用；`payment_ready` = mch_id/effective_appid/serial/notify_url 非空且私钥/APIv3 可解密且至少一把时间窗内 active 平台公钥。
6. **紧急出站熔断 `gateway_disabled`（SRE-T6；本版按 H-02 重写，最高优先，DB/env 两模式通用）**：`gateway_disabled = (process env PAYMENT_OUTBOUND_BREAKER 去空白且大小写不敏感后等于 `on`)`；`PAYMENT_OUTBOUND_BREAKER` 闭集 **`on/off`**、缺省 `off`，其他取值启动 `ConfigError` fail-closed。在装配 `ConfigSnapshot` 时由**进程 env 直接写入快照**（`source_mode='db'` 时同样生效，不被 DB 发布覆盖；`source_mode='env'` 时与既有一致）；env 变更经**滚动重启**生效（无进程内热加载），运维须逐实例直连确认 `/health/ready` 200 与实例指标/日志显示 `gateway_disabled=true`。**该熔断只拦出站发起，与 `PAYMENT_GATEWAY` 装配解耦**：`PAYMENT_GATEWAY` 维持基线三值 `local/disabled/wechat`（`config.rs:345-359`，生产未设/留空默认 `Disabled`），生产固定显式 `PAYMENT_GATEWAY=wechat`；熔断 `on` 时仍装配真实 `WechatpayClient`，故仅拒新在线支付发起与新渠道退款发起（R3.4.5 最高优先，422 `PAYMENT_CAPABILITY_NOT_READY`），**保留**当前有效凭据下的 E15 支付/退款回调验签解密入账、E14 查单/同步与退款查询/对账。**基线 `DisabledGateway`（`PAYMENT_GATEWAY=disabled`，`server.rs:18-30` L29 装配）是另一开关、不是出站熔断**：其回调验签恒 401（`crates/adapters/src/payment/local.rs:374-380`）、查单不发外呼直接返回伪造 Pending（`local.rs:360-371`）、prepay/退款返回 422 `AppError::PaymentChannelDisabled`（`local.rs:338-355`）；如运维决定在生产使用该完整禁用，须在变更单写入副作用说明、窗口内由 E15 补拉/微信商户平台流水人工对账与恢复条件（R5.2 止血），不得宣称回调与对账不受影响，**不得以 `PAYMENT_GATEWAY=disabled` 代替 `PAYMENT_OUTBOUND_BREAKER=on` 实施出站熔断**。

## R3.3 RB-04：首版身份锁定与「当前同身份快照 lease」（D-拍3 收敛；Z-05）

### R3.3.1 首次绑定的前置集合（排他锁内一次性判定）

锁常量：`const FK_PAYMENT_IDENTITY: i64 = /* SELECT hashtext('config:payment_identity')::bigint 的带符号值，实现时在迁移/代码中各算一次并硬编码交叉断言 */;`（NB-13：PostgreSQL `hashtext` 返回 **int4**，`::bigint` 是**带符号符号扩展**——若结果为负，Rust `i64` 常量必须保持同一负数值，禁止按无符号 `u32 as i64`/零扩展转换，否则 SQL `pg_advisory_xact_lock(bigint)` 与 Rust 侧取锁不在同一把锁上；测试断言 `hashtext('config:payment_identity')::bigint` 与常量逐值相等，并用 `pg_locks` 的 `classid/objid` 会话级比对兜底，避免锁键漂移）。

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
enabled_at = clock.now()   # 经可注入 Clock 端口获取（见本节末；基线端口方法名是 now()，无 now_utc()），禁止业务代码直接 Utc::now()
window     = retire_window_hours（默认 24；范围 1..72；>24 须 extended_retire=true）
FAR_FUTURE = 9999-12-31T23:59:59Z（RETIRED_AFTER_FAR_FUTURE 哨兵，Rust/SQL 同值）

对草稿数组中每个 k：
  - 库中已存在同 key_id：
      * public_key_pem/fingerprint 与库内不一致 → 422 PLATFORM_KEY_CONFLICT
        （同一 key_id/序列号的密钥内容不可变；换密钥必须用新 key_id）
      * 一致 → 该行 not_before/rotated_at/retired_after/status 全部保持不变
        （同 key 重存、无关支付字段发布、重复发布都不得顺延窗口）
  - 库中不存在 → INSERT：status='active'、not_before = k.not_before 或 enabled_at、
      rotated_at = enabled_at、retired_after = FAR_FUTURE、fingerprint 校验一致

old_active_ids = 发布前 status='active' 的 key_id 集合
removed = old_active_ids - 草稿 key_id 集合
对 removed 中每个 key_id（记其既存 not_before 为 nb）：
  - 若 key_id ∈ emergency_retire_key_ids：
      UPDATE status='retired', retired_after=enabled_at, emergency_retired=true
      （立即拒绝旧签名；允许 retired_after < nb，ck_wpk_window 已放宽；
       强密码 + attestations.external_checklist_confirmed + 审计）
  - 否则（草稿省略 ≠ 立即摘除）：
      window_end = enabled_at + make_interval(hours => window)
      若 window_end <= nb：
          # 空有效区间（短窗口叠加较远的未来 not_before）：直接置 retired，
          # 避免 retired_after < not_before 与旧 CHECK 冲突；运行时本就不会验签通过
          UPDATE status='retired', retired_after=window_end
      否则：
          UPDATE retired_after = window_end（status 暂留 active；窗口内回调仍可验；
          到期由惰性判定/定时任务置 retired）
```

- `retired_after` 是 **NOT NULL timestamptz，禁止 NULL**（未排窗口为有限哨兵 `9999-12-31 23:59:59+00`；**禁止 `'infinity'`**——sqlx 解码为 `DateTime<Utc>` 会失败，V31-06）；窗口锚点永远是**新 key 的 `enabled_at` 快照变量**，禁止写成 `old.rotated_at + interval`（旧 key 可能数月前启用，会立即过期）。
- `rotated_at` 仅 INSERT 写入；`b2b_app` 无该列 UPDATE 特权（R2.5），从权限层杜绝顺延。
- 紧急退役后任何用该 key 签名的回调：R3.4.3 运行时选择失败 → 401 `PAYMENT_CALLBACK_SIGNATURE_INVALID`，不得动资金/状态。
- **运行时选 key 双条件（RN-08，唯一伪代码）**：

```text
ts = parse_wechatpay_timestamp(header["Wechatpay-Timestamp"])  # 秒；非法 → 签名无效
candidate = platform_keys.find(key_id == header["Wechatpay-Serial"] && status == "active")
valid = candidate.is_some()
     && candidate.not_before <= ts < candidate.retired_after
     && abs(clock.now().timestamp() - ts) <= 300   # callback_time_window_secs 固定 300；Clock 端口只有 now()，秒级时间戳用 now().timestamp()
# 窗口下界含 not_before、上界不含 retired_after；retired_after=FAR_FUTURE 时上界恒真
```

仅用服务器 `now()` 判窗口或仅用回调时间戳都属错误实现；微信重投的延迟回调只要时间戳仍在 key 窗口且在 300s 容差内即可通过。

- **可注入时钟（V31 非阻断/NB-02，唯一时间来源规则）**：基线端口为 `b2b_core::Clock`（trait `crates/core/src/clock.rs:10-12`、`now()` 声明 L11；`SystemClock` 实现 L14-22；V33-N5 收紧旧区间 10-23），**唯一方法 `fn now(&self) -> DateTime<Utc>`**（`SystemClock` 已实现，内部 `Utc::now()`）；不存在 `now_utc()`/`now_unix_seconds()` 方法，需要 unix 秒时调 `clock.now().timestamp()`。配置/密钥/TTL/窗口相关用例与领域函数（含上述差集、回调时间戳容差、太阳码/令牌 TTL 判定、E2-V 时间戳）必须通过该端口取当前时间。**`MockClock`（可设定起点并 `advance(Duration)`）是本包新增的测试夹具**——基线无 `MockClock` 类型（`crates/workflows/src/order.rs:1101` 的 `FixedClock` 是测试模块私有夹具，不可直接复用为公共端口实现）；生产装配 `SystemClock`。被测逻辑禁止直接调用 `Utc::now()`/`SystemTime::now()`。AC-KEYS-05/08 与太阳码 TTL 边界用新增 `MockClock` 推进 24h/300s/2592000s，不得依赖真实 sleep。

### R3.4.4 APIv3 previous 双解窗口（服务端托管；RN-05）

1. HTTP 契约**不存在** `wechatpay_api_v3_key_previous`、`previous_clear`、`previous_window_hours` 草稿字段（`previous_window_hours` 仅作为 **E2-P 发布操作参数**，默认 24、范围 1–24）；`app_secrets` 中 `wechatpay_api_v3_key_previous` 行只由发布事务写入。
2. 当次发布提交的新 `api_v3_key` 与当前 active 值不同（真实轮换）时，同一发布事务内：把旧 active 值解密后以 AAD=`wechatpay_api_v3_key_previous`、新 nonce 重加密 upsert 到 previous name；新值写 active；在 `shop_settings.apiv3_previous_expires_at`（R2.2.1 追加列，见该节修订）写入 `now() + make_interval(hours => previous_window_hours)`。
3. 运行时仅当 `clock.now() < apiv3_previous_expires_at`（`DateTime<Utc>` 比较）且 previous 行可解密时，把它作为资源解密的后备密钥；到期后忽略并由发布/清理任务删除 previous 行（删除走 `app_secrets` DELETE 特权并审计 `secret.cleared`，载荷键 **`reason_code="previous_window_expired"`**，机器码闭集见 R3.6.2）。
4. 窗口内再次轮换：当前 active（即上一次的新 key）又被重加密为新的 previous，`apiv3_previous_expires_at` **重锚为新 `now()+新窗口`**（不是立即删除旧 previous；旧 previous 被覆盖属于正常轮换替换，其窗口随之被新窗口取代）。
5. 无关发布（未改 api_v3_key）不得重写/顺延 previous 行与到期时间。

### R3.4.5 支付运行时硬门禁（只认 active；删除「草稿或 active」旧文；SRE-T6 熔断最高优先）

下单/发起支付（prepay）前按固定序构造门禁结果（任一失败即拒绝，不进入 prepay、不写 `payments` 行、不外呼）：

1. 全局紧急出站熔断：`snapshot.gateway_disabled=true` → **422 `PAYMENT_CAPABILITY_NOT_READY`**（**最高优先**，先于客户资格/开关/配置/身份检查；`details` 固定单项两键 `[{field:"gateway",reason:"breaker_on"}]`（与店铺开关 `shop_switch_off`、客户支付 `customer_disabled` 区分；本熔断沿用既有 422 `PAYMENT_CAPABILITY_NOT_READY`，不新增错误码）；不泄露配置细节；DB 与 env 两模式一律生效）；
2. 客户会话与资格（R3.8.4）；
3. 快照 `payment.online_pay_enabled=true`（店铺级）**且**客户级 `customers.online_pay_enabled=true`（交集，R3.8.4）；
4. `payment.identity_locked=true` 且身份四元组齐备（未完成首绑时，生产环境拒绝在线收款）；
5. `payment_ready=true`：mch_id/effective_appid/serial/notify_url 非空、私钥与 APIv3 可解密、至少一把满足 R3.4.3 双条件的平台公钥；缺失 → **422 `PAYMENT_CONFIG_INCOMPLETE`**，`details` 为 `FieldError[]`（每项 `{field, reason:"missing"|"undecryptable"}`）；能力位 `payment_ready=false` 但配置齐备时按 R3.8.4 映射；
6. 回调地址 canonical（R3.1.4）。

**渠道退款发起（H-T6：前置到退款写事务/插行/幂等 claim 之前）**：真实渠道退款外呼在 `crates/workflows/src/refund.rs:1267` `submit_online_refund`（基线调用点仅 `:558` 的 `create` 与 `:1152` 的 `retry`；`refund_and_close` 等其它入口凡经 `create`/`retry` 触发者一并覆盖，新增入口必须复用同一前置检查）；**所有触发入口必须在开启退款写事务、插入 `refunds` 行、写入幂等 claim 之前**先做共享前置检查：`snapshot.gateway_disabled=true` → **422 `PAYMENT_CAPABILITY_NOT_READY`**（`details` 固定 `[{field:"gateway",reason:"breaker_on"}]`；**库内零新 `refunds` 行、无 `Unknown` 新记录、零外呼**，不写退款渠道请求、不改退款状态）。**禁止仅在 `workflows/src/payment.rs:248-263`（prepay 构造）或外呼 `submit_online_refund` 之后/之前单点拦截**——届时 `refunds` 行与幂等 claim 已落库，且 `refund.rs:1289-1300` 仅将 `PaymentChannelRejected` 归 `Failed`，其它错误（含 422 业务错误）会落 `Unknown`，直接违反 AC-SNAP-02「不写新行」。退款查询/同步（E14）、退款回调（E15）与人工对账不受 `gateway_disabled` 阻断（SRE-T6）；缓冲队列/异步重试（如有）在出队外呼前同样检查快照 `gateway_disabled`，命中时不创建任何新行。

**草稿、未发布的 `app_secret_drafts`、`settings_drafts.payload` 一律不参与门禁、不参与运行时装配**；v3 R3.8.5「草稿或 active」「422 或 409 二选一」段落作废，唯一映射如上。



### R3.4.6 调试面与日志（RN-07/C2）

- 含密结构禁止 `derive(Debug)`；架构测试 `credential_structures_never_derive_debug`（现码位于 `crates/workflows/tests/architecture.rs`，`AGENTS.md:170` 已指明）词根扩展 `private_key`、`api_v3_key`、`apiv3`（覆盖本包新增 **`PaymentLease`**（R3.2.1，字段含 `mch_private_key_pem/apiv3_key/apiv3_previous_key` 等不含 secret/token/password 子串的名字；V32-06/NB-03：旧稿误写的 `PaymentRuntimeSnapshot` 类型在基线 `crates/` 全量零命中，该名作废，统一为 `PaymentLease`）与 `ConfigSnapshot`）；`PaymentLease`/`ConfigSnapshot` 必须手写 `Debug`，全部秘密字段输出 `<redacted>`。同时架构测试须断言基线既有手写脱敏 `Debug` **不回归**：`PaymentConfig`（`crates/app/src/config.rs:44-66`，V33-N5 更正旧引 44-65；手写 Debug 在 L88-104，注意其字段是 `private_key_path` 而非 PEM 串）与 `WechatpayConfig`（`crates/adapters/src/payment/wechat.rs:52-71`，V33-N5 更正旧引 52-70；手写 Debug 在 L73-87）继续脱敏输出。
- 出站 HTTP 的 URL 经手写 Debug/Display 去除 query（保留 `scheme://host/path`），错误链用 `without_url()` 或等效脱敏；含密请求体（prepay/退款/回调应答）固定记 `<redacted>`，**不做无盐哈希**（哈希本身可被字典验证）。
- 日志/审计/错误响应禁止：凭据明文、PEM 片段、APIv3/AppSecret、签名头、微信原始 `errmsg`（登录场景固定中文文案，R3.8）、完整连接串。

## R3.5 attestations 唯一契约（Z-04：5 个闭集字符串键）

1. 请求字段 `attestations` 类型为**字符串数组**（不是布尔对象；v3 的 `R-PAY-8` 四布尔对象、`merchant_switch` 枚举、`UNKNOWN_ATTESTATION/ATTESTATION_REQUIRED` 码全部废弃）。
2. 合法键闭集恰好 5 个，全文（含 UI 勾选项、审计、AC、修订书）只能使用这些字面量：

| 键 | 必选条件（确定性规则） |
| --- | --- |
| `external_checklist_confirmed` | 任意 `payment` 组 E2-P 发布必选（含公钥紧急退役、密钥轮换） |
| `trial_warning_confirmed` | 非生产环境（`!config.environment.is_production()`，`Environment::is_production` 见 `crates/app/src/config.rs:24-29`）的 payment 发布必选；生产不要求（生产不得出现试用/沙箱提示勾选作为放行条件） |
| `appid_namespace_warning_confirmed` | 发布改变 `miniprogram_app_id` 或 `wechat_pay_app_id`（新值≠active 值），或 `groups` 同时含 `miniprogram` 与 `payment` 时必选 |
| `merchant_identity_initial_bind_confirmed` | 执行 R3.3.1 首次支付身份绑定的那次发布必选（绑定后再发布不再要求） |
| `appsecret_corotation_confirmed` | 同一次发布请求包含 **2 个及以上**秘密写入/轮换（`miniprogram.app_secret`、`payment.api_v3_key`、`payment.mch_private_key` 中任意 ≥2 个发生值变化）时必选；单秘密轮换不要求 |

3. 数组允许重复（服务端排序去重后落库），但出现闭集外键、或必选键缺失：统一 **422 `ATTESTATION_INVALID`**，`details` 为数组：未知键 `{field:"attestations",reason:"unknown_key",index:<i>}`；缺键 `{field:"attestations",reason:"missing:<key>"}`。不再使用 `UNKNOWN_ATTESTATION`/`ATTESTATION_REQUIRED`/`VALIDATION_FAILED` 挂靠（`attestations` 不是普通字段格式错误）。
4. 非数组（如对象/字符串）由 serde 拒绝为 **422 `VALIDATION_FAILED`**，`details:[{field:"attestations",reason:"invalid_type"}]`。
5. 落库：`settings_revisions.attestations` 存排序去重后的字符串数组；审计 `settings.draft.published` 记录键集合（不记勾选人之外的额外内容；操作人由 `actor_identity`/`created_by` 承载）。

## R3.6 审计：唯一动作闭集、版本化 DTO 与 newtype（RN-06/Z-04）

### R3.6.1 表现状与总原则

沿用 `audit_logs`（`migrations/0001_init.sql:1024-1036`）：`action text`（**无长度 CHECK**，但代码侧必须使用 R3.6.2 闭集短码）、`actor_user_id bigint`、`actor_identity text`、`object_type/object_id`、`before_data/after_data jsonb`、`result text CHECK ('ok','failed')`、`request_id text`。`updated_by` 类外键仍引用 `users(id)`，审计 actor 字符串只作冗余展示，不得替代外键。

- 写入：所有配置写、强认证拒绝、权限变更、身份绑定/锁定、登录、回调错配、**已认证 Staff 主体**的旧入口拦截都必须落审计；审计写入与业务事务同事务（业务回滚则失败审计用独立事务，参考现码 denied 审计模式）。**匿名（未认证）或非 Staff 身份命中 E0-1/E0-2/E0-3 收口 410 时不写 `audit_logs`**（V32-04-D 统一审计主体，避免匿名刷接口灌爆审计表；与 R1.1 Staff 双守卫一致），只写结构化访问日志与计数器指标 `settings_legacy_denied_total{route,reason}`，并按来源 IP 走限频/采样；**仅当请求已认证为 Staff 主体**（含 Staff 权限不足/已认证但命中收口的请求）才写 `settings.legacy_write.denied`。
- 读取：E8/管理端读侧使用**版本化白名单投影**（`AuditEventView`：`schema_version=1` + 标签枚举 + 白名单字段）；遇到历史/无法解析的 `before_data/after_data` 行不得 500，投影为 `{kind:"legacy_unparsed", action, result, created_at}` 并保留 `request_id`。
- `notify_url`（canonical 非秘密）与 `wechat_mch_id`（商户标识）**允许完整入审计**；v3/旧 B3 登记中「notify_url 只留 host、mch_id 掩码」要求作废（修订书 §6.4-2 同步删除）。秘密、口令、PEM、签名头、原始微信错误仍禁止。

### R3.6.2 审计动作唯一闭集（废弃多名并存）

| action 字面量 | 触发点 | result | 载荷白名单键（`after_data`/`before_data`，版本化 `payload_version:1`） |
| --- | --- | --- | --- |
| `settings.draft.saved` | E2-D 内容变化保存 | ok | `group, draft_revision, changed_fields:string[], secret_fingerprints?:{field,fingerprint_sha256}[]` |
| `settings.draft.published` | E2-P 发布（含跨组） | ok | `config_version, groups:string[], revisions:object, attestations:string[], retire_window_hours?, emergency_retire_key_ids?` |
| `settings.draft.discarded` | E2-X | ok | `group, draft_revision` |
| `settings.draft.rollback_generated` | E2-R | ok | `group, target_revision_no, target_config_version?, missing_secret_fields:string[]` |
| `settings.config.reverted_env` | **E2-V 唯一动作名**（废弃 `settings.config.source_reverted`、`shop.revert_env`） | ok | `config_version, payment_source_mode:"env", online_pay_enabled:false, reason_code:"rollback_image"/"drill"/"emergency"`（载荷键固定 `reason_code` 机器码，V31 非阻断；对应 E2-V 请求字段同名） |
| `settings.config.gate_blocked` | 运行时门禁拒绝（**唯一动作名**；废弃 `settings.payment.gate_blocked`） | failed | **`reason_code`**（闭集：`config_incomplete/capability_not_ready/identity_locked/customer_disabled/customer_not_approved/openid_not_bound/shop_switch_off/customer_switch_off`）、`config_version?`；载荷键固定 `reason_code`，不得写 `reason` |
| `settings.confirm.denied` | 密码缺失/错误/锁定（R1.2） | failed | `reason_code:"required"/"incorrect"/"locked", retry_after_seconds?`（无口令、无口令长度） |
| `permission.change` | P1 授予/收尾/委派拒绝（**唯一权限动作名**；废弃 `permission.change.denied`、`settings.credential.grant_temporary/revoke_temporary` 作为 action 的用法） | ok/failed | `change:"grant_temporary"/"revoke_temporary"/"grant_delegation_denied"/"revoke_delegation_denied", group_id, permission_code, change_ticket?, before_permissions:string[], after_permissions:string[], target_identity_ids?:number[], customer_owner_group_id?, reason_code?`；拒绝场景 `result="failed"` 且 `change` 取 `*_denied` 枚举 |
| `access.denied` | 端点 Staff/身份守卫失败（含非 Staff 持码访问） | failed | `endpoint_template, required_identity_kind:"staff", permission_code?` |
| `settings.legacy_write.denied` | E0-1/2/3 返回 410（**仅已认证 Staff 主体**；匿名/非 Staff 只进访问日志/指标，见 R3.6.1） | failed | `route_template, group?, rejected_fields:string[], reason_code?:"group_mismatch"/"query_group_present"/"body_group_payment"/"nested_payment_key"/"secret_clear_name"`（不记秘密值；**单请求只记一个主 `reason_code`，多原因同现时按 R3.6.2 末优先级取主码，其余命中字段放 `rejected_fields`**，NB-05） |
| `secret.updated` | 发布重加密写 active 秘密（与 published 同事务的细粒度事件，可选双写） | ok | `name, key_version, fingerprint_sha256, masked_tail` |
| `secret.cleared` | clear 发布或 previous 到期清除 | ok | `name, reason_code:"user_clear"/"previous_window_expired"`（机器码键名统一 `reason_code`，V31 非阻断） |
| `auth.mini_login` | E11 登录成功/失败 | ok/failed | `app_id, identity_id?, user_id_hash?, result_code?:"AUTH_MINI_CODE_INVALID"/"AUTH_MINI_PHONE_LOGIN_DISABLED"/"IDENTITY_DISABLED", rate_bucket?`（不记 code/手机号明文；手机号仅记 SHA-256 摘要或不记） |
| `payment.identity.bound_initial` | R3.3.1 首绑成功 | ok | `config_version, locked_mch_id, locked_effective_appid` |
| `payment.identity.lock_blocked` | 锁定后改身份被拒 | failed | `current_mch_id, attempted_mch_id?, current_effective_appid, attempted_effective_appid?` |
| `payment.callback.identity_mismatch` | E15 mchid/appid 错配 | failed | `callback_serial, callback_timestamp, expected_mch_id, actual_mch_id?`（不记密文报文） |

- **`settings.legacy_write.denied` 主 `reason_code` 单请求优先级（NB-05 定稿）**：`group_mismatch` > `query_group_present` > `body_group_payment` > `nested_payment_key` > `secret_clear_name`。同一请求命中多个特征时，审计载荷只记一个最高优先级主码；全部命中的字段/特征名放入 `rejected_fields:string[]`（如 `["group","query.group","values.wechatpay_api_v3_key","clear[1]"]`，不含秘密值）。注意 `reason_code` 是**审计载荷键**，不是 HTTP `FieldError` 键：响应 `details[]` 内每项的机器原因固定为 `reason="payment_fields_require_draft_publish_flow"`（见 R1.4 与 AC-LEGACY-03），不得把上述审计码写进响应 `details[].reason`，也不设顶层 `reason_code`。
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

1. `salesperson_invites.scene_key` 为 22 字符 base64url（R2.3.1；SRE-T1：0033 列 `DEFAULT` 与回填同公式，旧镜像省略该列 INSERT 仍成功）。**新代码邀请创建持久层/用例**（`crates/adapters/src/repositories/customers.rs:1181-1215`）每次创建邀请**必须同时显式写 `token`（`text NOT NULL UNIQUE`，0003:71，供 E13 旧链接）与新 `scene_key`**（22 字符，禁 `lower()`、禁截短）；`uq_salesperson_invites_scene_key` 冲突 23505 时事务回滚后重新生成并重试，**有界 ≤3 次**，禁止跨客户复用；`token` 缺失直插 23502（负向用例），新代码不得以「列有 DEFAULT」为由省略 `scene_key`。太阳码 `scene` 入参允许裸 22 字符或 `s=<22字符>`（总长 ≤24），服务端统一剥 `s=` 得裸键。
2. **预览常量** `SUN_CODE_PREVIEW_SCENE = "s=probe" + "0"*17`（`s=` 后恰 22 个字符：`probe` 5 + 17 个 `0`；总长 24）。它本身符合 22 字符正则，因此 **E9 必须在正则/查库之前先做常量精确比较（常量时间比较）**：命中立即返回 **404 `INVITE_SCENE_INVALID`** + `Cache-Control: no-store`，不查 `salesperson_invites`、不写 hits、不读写太阳码缓存（修复 AC-SUN2-02 漏判）。
3. 非预览 scene 查不到邀请（含非法/过期/停用）统一 **404 `INVITE_SCENE_INVALID`**（E9 与 E13 归因一致，不区分「不存在/已停用」防枚举）。

### R3.7.2 E9 `POST /api/v1/invites/scene-resolve`

- 请求 `{scene_key: string}`（裸键或带 `s=`）；200 响应与基线 `POST /invites/{token}/resolve`（`router.rs:532`）的 `InviteResolutionResponse` **完全同构、不新增字段**，基线真实字段恰为 `salesperson_id:i64`、`salesperson_name:string|null`、`ownership_changed:bool`、`current_owner_id:i64|null`（`crates/app/src/routes/customer.rs:137-142,360-365`）；`salesperson_invites` 表的 `share_target/share_ref/scene_key` 是库内列，不进入该响应体（E10 路径参数 `{invite_id}` 直接取 `salesperson_invites.id`，无需响应回传）。
- 全部响应（含 200/404/429）加 `Cache-Control: no-store`、`Pragma: no-cache`；限流：同 IP 60/min + 同 scene 失败 30/min，超限 **429 `RATE_LIMITED`** + `Retry-After`。**同 IP 一律取自统一的受信客户端地址提取器**（R3.9-11：`ConnectInfo<SocketAddr>` socket peer + `TRUSTED_PROXY_HOPS` 与右侧可信 CIDR 逐跳取址），不得在该路由自行读取原始 `X-Forwarded-For` 左端。
- 旧 `POST /api/v1/invites/{token}/resolve` 保留为 **E13**；nginx/TraceLayer 日志按**路由模板**记录（`/api/v1/invites/{token}/resolve`），64-hex token/scene 原值不得落访问日志（只记模板与 `request_id`）。

### R3.7.3 缓存键、TTL 与内容类型

1. 归一化参数对象（键排序、数组保序）：`{scene_key_bare, app_id, width, line_color:"#rrggbb"小写, is_hyaline, env_version, page?}`；`line_color` 入哈希字节固定为归一化后的 **7 字节小写 `#rrggbb`**（默认 `#000000`），不使用十进制 RGB 三元组。
2. `cache_key = encode(digest(canonical_params_json, 'sha256'),'hex')`：char(64) 小写 hex，存 `wx_sun_code_cache.cache_key`；`scene_key_hash = encode(digest(scene_key_bare,'sha256'),'hex')` 同为 64 小写 hex（不带 `s=`，首段 canonical 含 `app_id`）。
3. **TTL 固定 `SUN_CODE_TTL_SECONDS = 2592000`（30 天）**；无运营配置、无 DTO 字段、无 UI 控件（D-拍5）；写入时经注入 `Clock`（R3.4.3 末，基线方法为 `now()`）取 `:now = clock.now()`，`created_at=:now`、`expires_at=:now + interval '2592000 seconds'` **在同一条 UPSERT 内同时写入**（V31 非阻断：过期重生成走 `ON CONFLICT (cache_key) DO UPDATE` 时必须同步刷新 `created_at=EXCLUDED.created_at` 与 `expires_at=EXCLUDED.expires_at`，保证 `expires_at - created_at` 恰为 2592000s，禁止只刷 `expires_at` 留下旧 `created_at`）；命中但 `expires_at <= :now` 按 miss 处理并删行。
4. 微信返回 `image/jpeg` 或 `image/png`，按实际 Content-Type 存 `content_type`（CHECK 两值）；E10 成功响应原样透传该 Content-Type 与 `Cache-Control: private, max-age=...`；客户端按类型选 `.jpg/.png` 并校验 magic bytes（PNG `89 50 4E 47`、JPEG `FF D8 FF`），不一致按 `SUN_CODE_UNAVAILABLE` 处理。

### R3.7.4 E10 取图顺序（归属先于冷却；RN-11）

`GET /api/v1/sales/invites/{invite_id}/sun-code`（**本包新增路由，路径唯一冻结（V31 非阻断）**：与基线 `router.rs:626` 的 `/sales/invites` 集合前缀同构；`{invite_id}` 为 `salesperson_invites.id` 数字。**不提供、不兼容** `GET /api/v1/sales/invites/sun-code?invite_id=` query 变体——旧稿「若改用 query 必须同步规格」的二选一表述作废，实现 PR 不得保留两种路由）：

1. 认证 → **严格 `IdentityKind::Salesperson`**（无主管/管理例外；Staff/Admin 不由此端点取图）；
2. 存在性 + 归属：`invite.salesperson_identity_id == view.session.identity_id`（`view.session.identity_id` 真实访问路径，R3.8.3）；不存在或非本人**统一 404 `INVITE_NOT_FOUND`**（不泄露存在性），此步**不扣减**任何冷却/配额；
3. 正缓存命中（未过期）→ 200 图片（异步 `hit_count+1`）；
4. 负缓存/熔断/共享冷却判定（跨副本用 `rate_limit_counters`，键 `suncode:cooldown:<invite_id>`；单邀请外呼冷却 10s；每用户 **30/min** 统一值，废弃 B-09-5 的 60/min 写法）→ 冷却中 **429 `RATE_LIMITED`** + `Retry-After`；
5. 未命中 → 取 stable_token（R3.7.5）→ 外呼微信太阳码接口（5s 超时）→ 成功则 UPSERT 缓存并返回；微信错误/超时 → 记共享冷却与熔断（连续失败阈值 5、熔断 30s，进程内 + PG 计数），返回 **409 `SUN_CODE_UNAVAILABLE`**（可重试，带 `Retry-After`），不透传微信 errmsg。

### R3.7.5 `stable_token` 缓存与 PostgreSQL 单飞（RN-10 三细节）

1. 取令牌先读 `wx_token_cache` 中 `app_id` 行：`secret_fingerprint = sha256(当前 active miniprogram_app_secret)` 必须匹配、`expires_at > clock.now() + Duration::seconds(300)`（`Clock::now()` 返回 `DateTime<Utc>`，NB-02；旧稿 `now_utc()` 方法不存在）、密文可解密；任一不满足按 miss。
2. 单飞路径**首版唯一冻结为事务级咨询锁（V31 非阻断，删除「会话级优先/xact 可选」二选一）**：开启事务后先 `SET LOCAL lock_timeout = '8s'`，再 `SELECT pg_advisory_xact_lock(hashtext(concat('wx_token:',:app_id)))`；锁获取超时按 55P03 走第 5 步回退。该事务持有到 double-check、微信外呼（≤5s）与 UPSERT 全部完成后 COMMIT/ROLLBACK 自动释放，不会泄漏到连接池复用；同 app_id 排队由 PG 锁队列自然限制。
3. 锁内 **double-check**：重新读缓存；仅当「剩余有效期 >300s **且** 缓存令牌 ≠ 本次被判定失效的令牌值」时才直接复用（修复 40001 强刷拿到同一坏 token 再失败）。
4. 微信 `stable_token`（`grant_type=client_credential` 或现码 stable_token 协议）在该持锁事务内完成外呼（外呼期间无打开的语句游标，仅占用一条连接，5s 超时远小于 8s lock_timeout）；成功后 `INSERT INTO wx_token_cache(app_id,cipher_text,nonce,key_version,secret_fingerprint,expires_at,created_at,updated_at) VALUES (...) ON CONFLICT (app_id) DO UPDATE SET cipher_text=EXCLUDED.cipher_text, nonce=EXCLUDED.nonce, key_version=EXCLUDED.key_version, secret_fingerprint=EXCLUDED.secret_fingerprint, expires_at=EXCLUDED.expires_at, updated_at=now()`——**冲突更新保留原 `created_at` 不变（创建锚点），显式列出该列策略**（V31 非阻断；与太阳码缓存「重生成刷新 created_at」语义不同，token 行按 app_id 单行延续）。
5. 锁超时（55P03）回退读旧行时，仍须满足第 1 步指纹匹配与未过期；换密后指纹不匹配的旧 token 不得使用；不满足则本次请求返回 `SUN_CODE_UNAVAILABLE`，不得无锁并发外呼刷爆微信配额。
6. 解不开密文（主密钥轮换缺版本等）一律 cache miss 并走重新获取，不得返回旧明文；PITR 后只允许 `TRUNCATE wx_token_cache` 与 `wx_sun_code_cache`（由属主或 `b2b_migrator` 会话执行；`b2b_ro`/`b2b_app` 无 TRUNCATE 权）。**`idempotency_keys` 是 24h 持久去重记录，不是可重建缓存，严禁 TRUNCATE**；PITR 回退跨过幂等窗口后的重放风险按 R5.2 PITR 顺序阻断与人工对账（SRE-T8）。

### R3.7.6 E5 管理端试生成

太阳码试生成是 **E5 唯一端点 `POST /api/v1/admin/settings/miniprogram/test`** 的 `checks` 分支之一（请求体 `checks:["sun_code_preview"]`；V32-04-C：旧稿独立路径 `POST /admin/settings/miniprogram/sun-code-preview`（缺 `/api/v1` 前缀）**作废删除，不得实现/登记**，R1.1 与 R4.1 端点表只有 E5 一行）：该分支与 E5 其他 check 一致要求 `settings.credentials.manage` + 顶层 `current_password` + `confirm=true` + `Idempotency-Key`（整端点统一，无分支豁免）；同样走 R3.7.3/R3.7.5 的缓存与单飞，但**不落** `wx_sun_code_cache` 的邀请归属键（预览图 `cache_key` 以 `preview=true` 参与哈希且不写表，或写短 TTL 隔离前缀——首版统一不写表）；失败错误码同 E10。

## R3.8 V4-A 小程序登录、身份顺序与客户门禁（Z-08/RN-13）

### R3.8.1 E11 `POST /api/v1/auth/mini/login` 唯一流程

请求（serde 两字段均可选，避免 phone-only 先触发缺 code 的 422）：

```json
{ "code": "<wx.login code，可选 string，1..128>", "phone": "<getPhoneNumber code，可选 string，1..128>" }
```

响应 200：现码会话结构（token/session 视图，字段与基线登录响应同构），会话 `active_identity_id` 指向 customer 身份。

1. **环境判定**统一调用 `Environment::is_production()` 方法（`Environment::is_production(self)` 定义于 `crates/app/src/config.rs:24-29`，`APP_ENV` 解析在 `config.rs:150-159`）；接收者可为 `config.environment`/`state.environment`/`environment`（V32-05-D），不存在 `crates::app::config::is_production()` 自由函数，禁止把 `APP_ENV` 字符串与 `"production"` 字面量直接比较。
2. **`code` 存在**：只走 `code2Session`（非生产 `test:` 前缀 code 走第 3 条桩 provider）；微信返回任何错误（含 invalid code）**不回退** phone 模式，统一 **401 `AUTH_MINI_CODE_INVALID`** + 固定中文文案（如「微信登录凭证无效或已过期，请重新进入小程序」），**不透传**微信 `errmsg/errcode`。
3. **`code` 缺失（空 body 或仅 `phone` 的 phone-only 请求）——所有环境一律拒绝（V32-05-C 安全默认，无需另拍板）**：无论生产还是非生产、即使 test-support 桩 provider 已装配，均返回 **403 `AUTH_MINI_PHONE_LOGIN_DISABLED`**（首版不开放手机号一键登录兜底，也不存在非生产手机号直登分支；联调统一走微信沙箱/固定测试 openid 夹具或 `test:` 前缀 code）。
4. **非生产桩**：仅当 `code` 以显式白名单前缀 `test:` 开头且由 test-support 装配时走桩 provider；不得在生产构建保留桩分支可达性（架构测试断言生产配置下桩 provider 不构造）；桩开启**不**改变第 3 条 phone-only 403。
5. 限频：同一真实客户端 IP **30 次/60s**（XFF 仅在 `TRUSTED_PROXY_HOPS` 跳可信代理时按跳数取最右不可信地址，不信任任意 XFF）；全局 in-flight ≤100；同一 `code` 并发去重（同 code 并发请求合并为一次 code2Session 结果）。超限 **429 `RATE_LIMITED`**。`TRUSTED_PROXY_HOPS` 是**本包新增运行时 env**（`Config::from_env` 新字段，非负整数，**代码缺省 `0`**：不信任任何转发头、真实客户端＝socket peer 地址，**CI b3 step 不需注入、沿用缺省 0 即安全**；生产必须按 P10 拓扑显式配置为 1 或 2，禁止盲用缺省；负数/非整数启动 fail-closed；**`hops>0` 时必须同时配置 `TRUSTED_PROXY_CIDRS` 且长度相等，否则启动 fail-closed 返回 `ConfigError`**，`hops=0` 时 CIDRS 默认空列表且不报错），AC-V4A-05 覆盖伪造 XFF 与非法值（R3.9-11 为唯一权威段）。
6. 写模型顺序（**V31-07 冻结、V32-05-A 消除循环依赖：先事务外换取 openid，再开事务加锁，锁内按「占位 openid → 绑定 → users → identities」三步反查，判分支后最后才允许建 users**；禁止在同一条 SQL 引用尚未查出/生成的 `:derived_user_id`，同时保持 23505 在新事务按约束名恢复）：
   1. **事务外**调 `code2Session`，取得 `openid/unionid/session_key`；微信错误按第 2 步处理。`session_key` 按秘密管理：不返回、不入审计/日志/Debug、首版不落库。**未取得 openid 前不得计算锁键、不得开启写事务、不得写任何 users/绑定行。**
   2. 开启事务，此时才计算并获取锁：`SELECT pg_advisory_xact_lock(hashtext(concat('wx_login:',:app_id,':',:openid))::bigint)`（`:openid` 来自第 1 步返回值，禁止用请求 code 或空串拼键）。
   3. **锁内三步反查（全部在同一 advisory 锁内、不开子事务；先纯计算占位，再依次查库）**：
      - **第 0 步（纯计算，不落库）**：按第 7 条公式算出占位 openid `P`（SQL 内即 `concat('wx:',:app_id,':',encode(digest(concat(:app_id,':',:openid),'sha256'),'hex'))`），后续查询直接绑定 `:placeholder_openid = P`，**不存在未定义的 `:derived_user_id` 参数**；
      - **第一步查绑定（V33-01 更正：`wechat_user_bindings` 无 `status` 列，状态在 `identities`）**：`SELECT b.user_id, b.identity_id, i.status AS identity_status FROM wechat_user_bindings b JOIN identities i ON i.id = b.identity_id WHERE b.app_id=:app_id AND b.openid=:openid`（绑定表实际列以 R2.4 拟议 DDL 为准：`id/app_id/openid/unionid/user_id/identity_id/last_login_at/created_at`，**无 `status`**；`i.status` 来自 `0001_init.sql:112` 的 `identities.status`；禁止再写无 JOIN 的 `SELECT ... status FROM wechat_user_bindings`——必报 **42703 undefined_column**）；命中即得 `user_id/identity_id` 与身份状态，跳到第 4 步分支判定；
      - **第二步查 users（绑定未命中时）**：`SELECT id FROM users WHERE openid=:placeholder_openid`，得到可空 `:user_id`（可能为 NULL，不得假设必有）；
      - **第三步查 identities（仅 `:user_id` 非空时）**：`SELECT id,status FROM identities WHERE user_id=:user_id AND kind='customer'`（**不带 status 过滤**，以便区分 active/disabled；唯一约束为 `identities_user_id_kind_key`，见 `0001_init.sql:108-116`）。
   4. 分支判定（先查后建；`user_id` 复用，禁止重复 INSERT users）：
      - 绑定（第一步 JOIN 所得 `i.status`）或 customer 身份存在且 `status='active'` → 使用该 identity（若仅有 users+identity 而缺绑定，走幂等补绑定）；
      - 存在但 `status='disabled'` → **403 `IDENTITY_DISABLED`**（复用现码 `AppError::IdentityDisabled`→`IDENTITY_DISABLED`，`core/error.rs:69-70,341,405`；事务回滚，不尝试插入，不新造 `ACCOUNT_DISABLED` 码）；
      - **绑定、users（按 P）、customer identity 三者皆无** → 才创建最小写集，顺序为先 `users(openid=P)` 取 `user_id`，再 `identities(kind='customer',status='active',user_id)`，最后 `wechat_user_bindings(app_id,openid,unionid,user_id,identity_id)`；
      - **users 行已存在但缺 identity/binding** → **复用查到的 `user_id`**，只补缺失的 `identities`（若缺）与 `wechat_user_bindings`（锁内先查后插，或 `INSERT ... ON CONFLICT DO NOTHING` 后回查），**绝不再次 INSERT `users`**（否则必撞 `users_openid_key`，V32-05-A）；禁止在分支判定前预先 INSERT users。
   5. **不创建 `customers` 行、不自动 approved**；客户档案由后续资料/审核流程创建（`customers.identity_id` 唯一）。
   6. 提交并签发会话（`sessions.active_identity_id=customer identity_id`）。
7. **派生占位 openid 规则（避免与真实 openid 的 `users.openid UNIQUE` 冲突）**：`P = concat('wx:',:app_id,':',encode(digest(concat(:app_id,':',:openid),'sha256'),'hex'))`（总长 ≤ 64+3+64=131；`users.openid` 为 text 无长度 CHECK，若实现侧有长度校验则截为 `concat('wx:',left(sha256hex,32))` 并在规格实现 PR 固定；SQL 统一 `concat`，不用裸 `||` 连接符）；真实 openid 只存 `wechat_user_bindings.openid`（明文个人数据，`b2b_ro` 无 SELECT，日志按 `o***<末4>` 脱敏）。
8. **23505 并发恢复（V32-05-B：按约束名分流；事务边界外、新事务重查，总尝试 ≤3 次）**：捕获 SQLSTATE **23505** 时必须读取数据库错误的约束名（sqlx `DatabaseError::constraint()`），**先 rollback**（`pg_advisory_xact_lock` 随回滚释放，不存在「原事务锁内重查」），再分流：
   - 约束为 **`wechat_user_bindings_app_id_openid_key`**（R2.4 内联 `UNIQUE(app_id,openid)` 的 PostgreSQL 默认约束名，V33-01 写全；旧稿泛称「绑定唯一约束」）：新事务按 `(app_id,openid)` 以第一步同一 JOIN 语句（`wechat_user_bindings b JOIN identities i ON i.id=b.identity_id`）重查已提交绑定与 `i.status` → 取赢家 `user_id/identity_id` → 若身份 disabled 返回 403，否则补发会话（必要时幂等补建 identity）；
   - 约束为 **`users_openid_key`**（`0001_init.sql:100-106`，`users.openid text NOT NULL UNIQUE` 自动约束名）：新事务按占位 openid `P` 重查已提交 `users` 行及其 customer identity/binding，按第 6.4 条幂等补齐缺失的 identity/binding 后发会话（identity disabled 同样 403）；**不得**把 `users_openid_key` 冲突拿去查绑定表；
   - 约束为 **`identities_user_id_kind_key`**（`0001_init.sql:115`）：新事务按 `(user_id,'customer')` 重查 identity，再补绑定；
   - 其他约束名或非 23505 错误**不进入**该重试分支，按原错误映射返回；
   - 重入补写仍在同一 `(app_id,openid)` advisory 锁语义下执行（新事务重新取锁），同一登录总尝试 **≤3 次**，超限返回 500 `INTERNAL`（不得吞错）。正常情况下锁键正确时同 `(app_id,openid)` 并发已被串行化，上述分支主要防跨实例锁键不一致与历史半写数据。
9. 登录审计 `auth.mini_login`（R3.6.2；phone-only 403 同样落 `result_code=AUTH_MINI_PHONE_LOGIN_DISABLED`）；E11 响应头不携带任何秘密。

### R3.8.2 E11 响应与会话字段

业务代码访问当前客户身份一律 `view.session.identity_id`（真实结构 `SessionView { session: SessionSnapshot, .. }`，见 `crates/modules/src/identity.rs:618-625`、`crates/workflows/src/payment.rs:90-96`）；**禁止** `session.identity_id`（少一层）与 `session.active_identity_id`（SessionSnapshot 无此公开字段；`active_identity_id` 是 sessions 表列/内部快照字段）两种错误写法。

### R3.8.3 客户资格门禁拆分（修 `own_customer_id` 一刀切 Forbidden）

`crates/workflows/src/payment.rs:85-170`（下单/支付编排；prepay 第二段渠道调用在 `payment.rs:252-261`）的 `own_customer_id` 拆为下列确定性分支（保持现码查询，仅改错误映射与新增开关检查）。**客户资格/档案类共 5 个分支**（未认证、无档案、未批准、被停用、客户开关关），加店铺开关与 payer openid 两个运行时分支，完整门禁表共 7 行：

| 情况 | HTTP / code | 说明 |
| --- | --- | --- |
| 会话无 customer 身份（未登录/Staff 会话调 C 端支付） | 401 `AUTH_REQUIRED` | 现码为 Forbidden 的未认证分支修正 |
| 有 identity 但无 `customers` 行（首登未建档） | **422 `CUSTOMER_PROFILE_INCOMPLETE`** | 引导补资料；不是 403 |
| `customers.status` 为 pending/rejected，或 approved 但 `approved_at` 为空 | **403 `CUSTOMER_NOT_APPROVED`** | V31-04：与 disabled 拆开，不得合并为一个码 |
| `customers.status='disabled'`（含审核后被停用） | **403 `CUSTOMER_DISABLED`** | 独立码（R4.0.2 已登记）；与登录侧 `IDENTITY_DISABLED`（身份层）区分：本码是客户档案层停用，`details:[{field:"customers.status",reason:"disabled"}]`（非行级错误无 `index` 键，V32-02） |
| approved 但 `customers.online_pay_enabled=false` | **403 `CUSTOMER_PAY_DISABLED`**（独立 `AppError` 变体，不复用 `FORBIDDEN`；`details:[{field:"customers.online_pay_enabled",reason:"disabled"}]`，无 `index` 键） | 客户级开关，默认 false，需审核/授权（`customers.rs:507-511` 写入路径） |
| 店铺级 `shop_settings.online_pay_enabled=false`（快照） | **422 `PAYMENT_CAPABILITY_NOT_READY`** + reason_code `shop_switch_off` | 与客户级交集；报价侧 `effective_payment_methods` 同步反映 |
| payer openid 未绑定（`wechat_user_bindings` 无当前 identity 对应 app_id/openid） | **422 `PAYMENT_OPENID_NOT_BOUND`** | prepay 需要 payer openid |

报价/支付方式：`crates/modules/src/customer.rs:1517-1523 effective_payment_methods(shop, customer)` 保持「店铺启用 ∩ 客户获准」语义；`shop` 入参的 cod/online 标志改由 `ConfigSnapshot.trade/payment` 提供（替换 `customers.rs:129-145` 直读），调用点 `quote.rs:244-245` 同步。AC 夹具必须同时置 `customers.status='approved'`、`approved_at=now()`、`customers.online_pay_enabled=true` 与店铺开关 true（R2.6.3）。

### R3.8.4 支付发起完整顺序（与 R3.3.3 衔接）

认证 → 客户资格分支（R3.8.3：档案类 5 分支 + 店铺开关/openid 共 7 行）→ payer openid 绑定 → R3.4.5 快照硬门禁（active only）→ R3.3.3 共享锁/版本复核/落 created 单 → 事务外 prepay（`payment.rs:252-261`）。任一前置拒绝均不得创建 `payments` 行、不得外呼微信；拒绝审计统一 `settings.config.gate_blocked` + `reason_code`（R3.6.2）。

## R3.9 `/health/ready` 与 `/health/live`、`/metrics`（Z-01 连带项；SRE-T3/T4 合并重写）

1. `/health/live`：进程存活即可，无依赖检查。
2. `/health/ready`（匿名，无秘密标签）：响应始终为基线 `Readiness` 结构 `{status, checks:[{name, status, detail?}]}`（`crates/core/src/health.rs:17-22,52-66`），**检查项名固定为 `database`、`schema`、`secrets`、`fence`**（不再写旧名 `db`/`migrations`）。
   - `database`：只读 `SELECT 1` 连通性；
   - `schema`：`SELECT max(version) FROM schema_migrations`（表无 `dirty` 列，不得查询或宣称该列）判定 **`max(version) >= EXPECTED_SCHEMA_VERSION`**（逻辑同 `crates/adapters/src/pg.rs:241-255` 不动）；因此 DB 已是 34 时旧镜像（常量 30）仍判 ready 200（回滚桥接依赖，SRE-T3），缺版本（如最大 29）才 503；
   - `secrets`：**仅** `SELECT name,key_version FROM app_secrets` 当前 6 名行的 `key_version` 是否都被主密钥环覆盖（**不解密、不尝试 GCM**）；任一 active 行版本无覆盖 → **503**，生产响应 `detail` 只允许通用串「凭据密钥环不完整」（非生产可带诊断细节），**不得在 HTTP 响应体输出 `active_key_version`/`missing_key_versions`**；
   - `fence`：`status` **恒为 `up`**（SRE-T3：F1/F2 下 ready 必须仍 200），`detail` 仅展示当前 `mode=off/rolling/rollback`（或作为独立非聚合字段），**永不计入 503 聚合**；
   - 聚合：只有 `database`/`schema`/`secrets` 任一 `down` 才整体 503，`fence` 不参与聚合。
3. **`active_key_version`/`missing_key_versions` 的唯一落点（SRE-T3）**：作为结构化告警**日志**字段写在 `secrets` 检查失败/降级日志（`crates/app/src/state.rs:1213-1216` 现有日志打点对齐），并聚合为非秘密计数指标 `settings_secrets_missing_key_versions`（数值计数，标签不含版本值以外的敏感上下文）；HTTP 响应体不含这两个字段；`/metrics` 上可选导出 `settings_secrets_active_key_version`（整数，非秘密）供告警关联。生产日志同样不得输出 AppSecret/私钥/密文。
4. **明确排除**于 secrets 检查：`app_secret_drafts`、`wx_token_cache`、`wechat_platform_keys`、`wechat_user_bindings`、单字段解密结果；**废弃 name 豁免白名单当前为空集**（未来仅能经修订书升版按显式 name 加入）。
5. 单字段读取解密失败保留 `.ok()` 降级（`configured=true,masked=null,decrypt_error=true`），不改变 ready 裁决（AC-RB07-02 唯一期望：解密失败 **200**；key_version 无覆盖 **503**）。
6. 热更新失败、E4 `c1`–`c5` 外呼探测失败（NB-06：小写 `c1–c5` 指 E4 连通性检查项，勿与 R7 条件清单 C1–C8 混淆）、公钥/APIv3 临期、副本未收敛均**不**使 ready 失败（仅状态卡/`/metrics`/告警）；`fence` 模式同样**不**使 ready 失败（见第 2 条）。
7. **`/metrics` 三层断言（SRE-T4 重写，删除「唯一 404」与「无 403 分支」旧文）**：
   - **第一层（应用直连）**：`/metrics` 由独立监听器提供（`build_metrics_router`，`crates/app/src/router.rs:954-959`；`METRICS_BIND_ADDR` 默认回环，`crates/app/src/config.rs:148`），不挂主业务路由。直连应用主端口 `APP_BIND`（8080）`GET /metrics` 命中基线 fallback（`router.rs:940-943,961-963`）→ **404 `NOT_FOUND`** JSON 信封（不返回 Prometheus 文本）；本包不新增应用层 `/metrics` 白名单；
   - **第二层（公网域名/网关/仓库 Nginx）**：`GET https://<公网域名>/metrics` 与直连仓库 Nginx 80 的结果按**冻结网关策略为「非 2xx」**——允许 **403**（仓库 `deploy/nginx/nginx.conf:17-26,36` 现状即对 `/metrics`、`/health` 返回 403，属冻结默认）或 404，二者均合格；必须同时断言：响应**不是** Prometheus 文本、**未**被代理到内网 9090；**禁止为了凑「404」删改 Nginx deny 规则**；证据同时记录原始状态码与响应体前缀；
   - **第三层（内网授权监控源直连 9090）**：从授权内网源直连 `METRICS_BIND_ADDR:9090` 的 `GET /metrics` → **200**，标签名仅允许冻结白名单：基线 `version`、`gateway`、`event_class`、`status`、`window`、`route`、`method` 与本包新增 `mode`（`settings_write_fence{mode}`）、`reason`（`settings_legacy_denied_total{route,reason}`）；`route` 的值仅允许路由模板（`route="/api/v1/..."`），不得出现原始 token/手机号/用户输入；其它标签值仅来自冻结非密枚举；任何未登记标签名或原始 ID 视为失败（测试逐指标断言标签名集合与指标声明一致）；非授权网段不可达（网络策略/安全组，属 P10 部署证据）；
   - 三层证据（三个探测原样状态码/头/响应前缀 + 绑定地址 + 网络策略清单）归 **EVID-13②**（`curl -s -o /dev/null -w '%{http_code}'` 与 `curl -i` 原样留档）。
8. **关系到业务异常的证明（不改变 ready 语义）**：就绪探针不检查密钥环以外的运行态（不查 E4、不探测微信/高德）；业务异常由指标与告警体现（`settings_write_fence{mode}`、`settings_legacy_denied_total{route,reason}`、`settings_secrets_missing_key_versions`、`config_snapshot_version`/`config_snapshot_lag_seconds`、`payment_gateway_disabled` gauge）。
9. **网关层安全头与 HTTPS 责任边界（SRE-T4 恢复）**：默认外部生产网关终止 TLS（443，证书签发/续期/更换为网关团队责任），由网关统一下发 HTTP→HTTPS 跳转（301/308）与 **CSP**（冻结基线 `default-src 'self'; img-src 'self' data: https:; connect-src 'self'; frame-ancestors 'none'`，若 admin 构建核实需内联样式，允许在 P10 以实测调整并记录）、**HSTS**（`max-age=31536000; includeSubDomains`；是否 `preload` 由 P10 决定）、**`X-Content-Type-Options: nosniff`**、`Referrer-Policy: same-origin`；内网从网关/Nginx 到 app 的跳转只在受信私网，禁止公网绕过网关直连 Nginx 80 或 app 8080；若生产改由仓库 Nginx 终止 TLS，则必须修改 `deploy/nginx/nginx.conf` 与 compose 模板（现模板仅 80），不得写「挂载即可」。验证证据：`curl -I https://<域名>/`、`curl -I http://<域名>/`（看跳转）与 `curl -I` 响应头逐项核对，P10 清单落实、原始输出归 EVID-13②。
10. **监控与备份基础设施的边界（SRE 条件边界声明）**：生产 Prometheus/Alertmanager 及告警接收渠道尚未部署（`docs/G5-5-监控与告警运维手册.md:16,32-35,140-144` 仍为 `oncall-placeholder`），物理基础备份 + WAL 归档/托管 PITR 能力目前仅 compose 示例——它们是**上线门禁与证据要求**（R9.1-6、P10：抓取目标 `b2b-app-metrics` → `METRICS_BIND_ADDR:9090/metrics`、指标名清单、rule 与值班接收人替换 `oncall-placeholder` 的实测通知截图；EVID-15：备份/PITR 能力与演练），**不扩为本包编码范围**（应用侧只负责导出上述指标与结构化日志）。
11. **受信客户端地址与 `TRUSTED_PROXY_HOPS`（SRE-T4 冻结，唯一口径）**：① **代理拓扑**：默认生产链路为「外部网关（TLS 终止/安全头/限流外层）→ 仓库 Nginx → app 主端口 `APP_BIND`」，三者为独立网络跳；环境套数与每层地址由 P10 交付并画成拓扑图（R9.1-4）。app 只应接受紧邻上游（Nginx 或直接外层网关）的连接，安全组/Nginx `allow` 仅放行受信上游网段，公网不得直达 Nginx 80 或 app 8080（P10 网络策略证据）。② **配置项**：`TRUSTED_PROXY_HOPS: usize`（**代码缺省值必须为 0**：默认不信任任何转发头、真实客户端＝socket peer，安全失败关闭；生产按 P10 拓扑显式设为 1 或 2，禁止盲用缺省 1；`0` 表示 app 直接面向客户端；**`hops=0` 时 `TRUSTED_PROXY_CIDRS` 默认为空列表，两者皆为缺省时不报错**）；配套 `TRUSTED_PROXY_CIDRS: Vec<IpNet>` 为**从 app 向外数、右侧（紧邻 app 一侧）可信代理网段的有序列表**（如 `Nginx 网段` 或 `Nginx 网段,外层网关网段`），长度必须等于 `TRUSTED_PROXY_HOPS`；**`hops>0` 而列表为空或长度不等则启动 fail-closed 返回 `ConfigError`**；两者仅在受信网络内配置，不暴露给前端。③ **逐跳取址算法**：取连接 socket peer 地址（`ConnectInfo<SocketAddr>`，**基线 `crates/app/src/server.rs:119` 为 `axum::serve(listener, app)`，仓库无任何 `ConnectInfo` 用法，本包改造为 `.into_make_service_with_connect_info::<SocketAddr>()` 并接入统一提取器**）；若 peer 不在右侧可信 CIDR 末位（或 `hops=0`），直接以 peer 为真实客户端、忽略所有 `X-Forwarded-For`；否则解析 `X-Forwarded-For` 为**从右向左**的地址列表，从 peer 起逐跳校验「当前地址属于可信 CIDR 下一项」，越过的可信代理数不得超过 `hops`；超过或遇到不可信地址时立即停止并取该地址为真实客户端（最右侧不可信地址），**永不信任任意最左 XFF**；列表为空/格式非法/跳数不足或越过 `hops` 时**统一失败关闭：记 `client_ip_untrusted` 指标并拒绝该请求（403 `FORBIDDEN`）**，不回落为任意 XFF 值、不采用伪造 IP；IPv4-mapped IPv6 与端口形式先规范化。④ **调用面**：所有同 IP 限流/冷却/审计/风控（含 E9/E10/E11/E12 限流、E9/E10 归属、登录 30/60s、E15 审计来源、`settings.legacy_write.denied` 来源记录、`/metrics` 访问日志）**必须**调用同一个 `ClientIp` 提取器，禁止任何路由自行读取 `X-Forwarded-For` 左端或 `Forwarded` 头；抽取为独立模块并接受 R6 单测（伪造/多级代理/非法配置）。⑤ **AC 与证据**：AC-V4A-05 覆盖单跳与两级真实代理、两真实客户端独立配额、最左 XFF 伪造无效、`hops` 与拓扑不符的失败关闭、公网直连绕过不可达；原始抓包/`curl` 证据与 P10 拓扑/安全组清单归 EVID-09/EVID-13②。

---

# R4. 接口契约

## R4.0 错误信封与唯一错误码目录（Z-04）

### R4.0.1 信封（基线 `ErrorBody` 七字段 + 本包显式登记的两个可选顶层整数扩展；除此之外不得改形，V32-02）

```json
{
  "code": "VALIDATION_FAILED",
  "message": "参数校验失败",
  "request_id": "01J...",
  "details": [ { "field": "current_password", "reason": "required" } ],
  "retry_after_seconds": 60
}
```

- **基线形状**：`crates/app/src/error.rs:29-42`（L29 `#[derive(Debug, Serialize)]`、L30 `struct ErrorBody`、L42 闭合；V33-N5 更正旧引 28-39）的 `ErrorBody` 七字段为 `code/message/request_id/current_status?/allowed_actions?/details?/retry_after_seconds?`。**本包在同一 PR 显式新增两个可选顶层整数键（V32-02 登记的唯一信封扩展）**：**`current_draft_revision?: i64`**（草稿 CAS 冲突时库内当前 revision）与 **`current_version?: i64`**（全局 `expected_version` CAS 冲突时库内当前 config version）；二者均 `#[serde(skip_serializing_if = "Option::is_none")]`，无冲突时省略。实现必须同步修改：① `crates/app/src/error.rs` 的 `ErrorBody` 结构体与 `IntoResponse` 组装；② 对应 `AppError` 变体载荷携带这两个值（或冲突处理层注入）；③ `contracts/openapi.yaml` 的 `Error.properties` 登记为 `type: integer` 可选属性。**除这两个登记键外，顶层不得新增/改名/改类型（删除旧稿「与 ErrorBody 完全一致、不得改形」的绝对表述——它与两个新键自相矛盾）；不采用响应头或把整数版本塞进 `FieldError.details` 的替代方案。**
- **`details` 元素实际可序列化形态（V32-02 统一）**：`details?: FieldError[]` 永远是数组；`FieldError`（`crates/core/src/error.rs:12-20`）为 `{field:string, reason:string}` 两键恒输出，`index?: usize` 带 `#[serde(skip_serializing_if = "Option::is_none")]`——**仅数组/行级错误（如 `clear[2]`）输出整数 `"index":2`；非行级错误 `index=None` 时该键整体省略，响应中绝不出现 `"index":null`**（openapi `contracts/openapi.yaml:12492-12500` 中 `index:{type:integer}` 非 required、不接受 null，省略合法）；禁止 `current` 等白名单外第四字段。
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
| `AUTH_MINI_PHONE_LOGIN_DISABLED` | 403 | **新增** `AppError::MiniPhoneLoginDisabled` | E11 无 `code`（空 body/仅 phone）：**所有环境**（含非生产与桩 provider 开启时）一律 403（V32-05-C） |
| `NOT_FOUND` | 404 | `AppError::NotFound`（现码） | 通用资源不存在 |
| `INVITE_NOT_FOUND` | 404 | **新增** `AppError::InviteNotFound` | E10 邀请不存在或不属于当前 Salesperson（统一不泄露存在性） |
| `INVITE_SCENE_INVALID` | 404 | **新增** `AppError::InviteSceneInvalid` | E9 预览常量命中、scene 非法或查无邀请（统一码） |
| `SETTINGS_LEGACY_WRITE_REMOVED` | 410 | **新增** `AppError::SettingsLegacyWriteRemoved`（路由层收口，不进用例） | E0-1/E0-2 的 **PUT**（GET 保留只读）；E0-3 命中 `body.group`/query group/`body.values` 支付键/`body.clear` 秘密名（R1.4） |
| `VALIDATION_FAILED` | 422 | `AppError::Validation(Vec<FieldError>)`（现码） | 所有字段格式/类型/缺字段；**强认证密码缺失或错误**（details reason=required/incorrect）；attestations 非数组；secrets/clears 同现 |
| `REQUEST_FIELD_UNKNOWN` | 422 | **新增** `AppError::RequestFieldUnknown` | 严格 schema 多余键（含 `groups` 与 `group` 冲突、`c5_active_only`、未知枚举、`wechatpay_` 未知前缀在新端点） |
| `CUSTOMER_PROFILE_INCOMPLETE` | 422 | **新增** `AppError::CustomerProfileIncomplete` | 有 customer identity 但无 `customers` 行（未建档） |
| `PAYMENT_OPENID_NOT_BOUND` | 422 | **新增** `AppError::PaymentOpenidNotBound` | payer 缺有效 `wechat_user_bindings` openid |
| `PAYMENT_CONFIG_INCOMPLETE` | 422 | **新增** `AppError::PaymentConfigIncomplete` | active 支付配置缺必填项或秘密不可解密（details 逐项 missing/undecryptable） |
| `PAYMENT_CAPABILITY_NOT_READY` | 422 | **新增** `AppError::PaymentCapabilityNotReady` | 能力位 false（无时间窗内平台公钥、店铺开关 off 等）；details reason 区分；**SRE-T6 出站熔断复用本码**：`PAYMENT_OUTBOUND_BREAKER=on` 时新 prepay/新渠道退款发起返回本码，details 固定 `[{field:"gateway",reason:"breaker_on"}]`（本版按 H-02 改用既有码，不新增错误码，R4.0.2 保持 39 码） |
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
| E0-1 | `PUT /api/v1/admin/settings/miniprogram`（基线 `router.rs:173-174`（语句 L172-175）→ `update_miniprogram_settings`，扁平 body `{app_id,app_secret,clear,confirm}`）；**`GET` 同路径保留**（掩码只读，`get_miniprogram_settings`） | PUT：**route 层收口中间件最前置，在 `AuthedSession`/权限提取与 body 解析之前直接返回；匿名请求同样 410**（V32-04-D，删除旧稿「Staff 认证后」限定；不进 handler） | GET 200 掩码视图 | PUT 任意请求 **410 `SETTINGS_LEGACY_WRITE_REMOVED`**（V31-03：仅 PUT 410，GET 不 410；未认证也 410）；栅栏 on 时优先 503 `SETTINGS_WRITE_FENCE_ACTIVE`（R1.5） |
| E0-2 | `PUT /api/v1/admin/settings/map`（基线 `router.rs:177-178`（语句 L176-179）→ `update_map_settings`，扁平 body）；**`GET` 同路径保留**（`get_map_settings`） | 同 E0-1：route 中间件最前置，**匿名同样 410** | GET 200 掩码视图 | PUT 同 E0-1（410；栅栏 503）；GET 不 410 |
| E0-3 | `PUT /api/v1/admin/settings/shop`（基线 `router.rs:169-170`（语句 L168-171）→ `update_shop_settings`，嵌套 body `{group,values,clear}`，结构 5 字段见 R1.4）；`GET /shop` 保留 | **收口在 `Json<UpdateShopSettingsBody>` 解析成功之后、handler 用例之前**按 R1.4 三项检查裁决；坏 JSON/类型不符由基线 `JsonRejection` 返回 **400**（NB-04，非 410/非 422 信封）；shop/trade 走现码 Staff+`settings.manage` | shop/trade 非密写入 200（现码结构） | 解析成功的 body 命中 `body.group=payment`/query `group=payment`/`body.values` 含支付键/`body.clear` 含秘密名任一 → **410**（整请求不写，AC-LEGACY-03/04/07/08/09）；栅栏 503；shop/trade 字段校验失败 422 `VALIDATION_FAILED` |
| E1 | `GET /api/v1/admin/settings/state`（**新增**；聚合状态/能力/版本，替代分散 GET 的新读模型；旧三个 GET 保留） | Staff + `settings.manage` 或 `settings.credentials.manage` | 200 `SettingsStateView`（R4.2） | 401 `AUTH_REQUIRED`；403 `FORBIDDEN`（响应 code 唯一；拒绝同时写审计动作 `access.denied`，它是 action 名而非响应 code，见 R3.6.2） |
| E2-D | `PUT /api/v1/admin/settings/drafts/{group}`（**新增**） | R1.1 矩阵（敏感组 credentials.manage+密码；sun_code 仅 manage） | 200 `DraftView`（或 `unchanged:true`） | 401；403；422 `VALIDATION_FAILED`/`REQUEST_FIELD_UNKNOWN`/`CALLBACK_URL_NOT_CANONICAL`/`PLATFORM_KEY_INVALID`/`ATTESTATION_INVALID`（attestations 若随草稿）；409 `DRAFT_REVISION_CONFLICT`/`IDEMPOTENCY_KEY_REUSED`；429；503 栅栏 |
| E2-P | `POST /api/v1/admin/settings/publish`（**新增**） | credentials.manage（sun_code 例外）+密码（例外免）+幂等 | 200 `PublishResult` | 401/403；422 各业务码（见 R3.5/R3.4.3/R4.0.2）；409 `CONFIG_VERSION_CONFLICT`/`DRAFT_REVISION_CONFLICT`/`PAYMENT_MERCHANT_IDENTITY_LOCKED`/`PAYMENT_IDENTITY_BINDING_CONFLICT`/`IDEMPOTENCY_KEY_REUSED`；429；503 |
| E2-X | `POST /api/v1/admin/settings/drafts/{group}/discard`（**新增**） | 同 E2-D 敏感级 | 200 `{draft_revision,draft_dirty:false}` | 同 E2-D，另 409 双 CAS |
| E2-R | `POST /api/v1/admin/settings/drafts/{group}/rollback`（**新增**） | credentials.manage+密码+幂等 | 200 `DraftView`+`missing_secret_fields` | 404 `NOT_FOUND`（target revision 不存在）；409 `DRAFT_REVISION_CONFLICT`/`CONFIG_VERSION_CONFLICT` |
| E2-V | `POST /api/v1/admin/settings/shop/revert-env`（**新增**；F2 唯一写；SRE-T5 契约） | credentials.manage + 密码 + 幂等 + `expected_version`；**请求体闭集恰 4 键** `{expected_version, reason_code, confirm, current_password}`（`Idempotency-Key` 仅请求头，body 无 `group`、无 `idempotency_key`）；`reason_code` 闭集 `rollback_image/drill/emergency` | 200 `{config_version, payment_source_mode:"env", online_pay_enabled:false, active_revision}`；同事务写 `settings_revisions`（payment 完整非密 payload 含 `online_pay_enabled=false` 与秘密引用）+ `active_revision=新 revision_no` + 草稿同步 `online_pay_enabled=false`（`draft_revision+1`、`draft_dirty=true`），详见 R4.2.3/R5.2 | 409 `CONFIG_VERSION_CONFLICT`（读回后 ≤2 次重试，仍冲突停止）/`IDEMPOTENCY_KEY_REUSED`；422 `VALIDATION_FAILED`（`details` 每项 `{field,reason}` 两键：缺/错密码 `current_password`/`required`/`incorrect`；`confirm` 非 true → `{field:"confirm",reason:"required"}`；`reason_code` 非法 → `{field:"reason_code",reason:"invalid"}`）；F1 下 503 `SETTINGS_WRITE_FENCE_ACTIVE`（F2 下放行）；超时/5xx → 停止回滚并读回状态，不盲目重发 |
| E-IMP | `POST /api/v1/admin/settings/env-import`（**新增**；把 env 引导值导入草稿，不直接激活） | credentials.manage+密码+幂等 | 200 `DraftView`（来源标记 `imported_from_env`） | 422 `VALIDATION_FAILED`/`REQUEST_FIELD_UNKNOWN`；409 `DRAFT_REVISION_CONFLICT` |
| E4 | `POST /api/v1/admin/settings/connectivity-test`（**新增**） | R1.1（c5-only 可 manage；其余 credentials.manage） | 200 逐项 `{check,ok,detail_code?}`（不含秘密） | 422 `REQUEST_FIELD_UNKNOWN`（c5+draft）/`SSRF_BLOCKED`；429 `RATE_LIMITED`；503 栅栏 |
| E5 | `POST /api/v1/admin/settings/miniprogram/test`（**新增，太阳码预览唯一端点**；body `checks` 含 `sun_code_preview` 等；不存在 `/miniprogram/sun-code-preview` 第二路径，V32-04-C） | `settings.credentials.manage` + 顶层 `current_password` + `confirm=true` + `Idempotency-Key`（整端点统一，含 `sun_code_preview` 分支，无豁免）+独立限频 | 200 测试结果（sun_code_preview 返回 image/png 或 JSON 探测结果） | 422 `VALIDATION_FAILED`（密码/confirm）；429；409 `SUN_CODE_UNAVAILABLE`；422 微信配置缺失 `PAYMENT_CONFIG_INCOMPLETE`（支付探测）；503 栅栏 |
| E6 | `POST /api/v1/admin/settings/reload`（**新增**） | credentials.manage+幂等 | 200 `{config_version,reloaded:true}` | 409 `IDEMPOTENCY_KEY_REUSED`；503 栅栏；reload 失败 500 `INTERNAL`（旧持有者继续服务） |
| E7 | `GET /api/v1/admin/settings/capabilities`（**新增**；能力位/版本/栅栏只读） | Staff（两权限任一） | 200 `CapabilityView` | 401；403 |
| E8 | `GET /api/v1/admin/audit-logs`、`GET /api/v1/admin/audit-logs/{id}`（基线 L658-659） | Staff + `audit.view` | 200 分页/详情（版本化投影） | 403；404 `NOT_FOUND`（详情不存在）；查询参数 422 `VALIDATION_FAILED` |
| E9 | `POST /api/v1/invites/scene-resolve`（**新增**，与基线 L532 `/invites/{token}/resolve` 同域） | 公开（限流） | 200 同 `InviteResolution` 结构 + `Cache-Control: no-store` | 404 `INVITE_SCENE_INVALID`（含预览常量）；429 `RATE_LIMITED` |
| E10 | `GET /api/v1/sales/invites/{invite_id}/sun-code`（**新增**） | 严格 Salesperson 本人 | 200 `image/png` 或 `image/jpeg`（透传 Content-Type） | 401；**404 `INVITE_NOT_FOUND`**（不存在/非本人，归属先于冷却）；429 `RATE_LIMITED`；409 `SUN_CODE_UNAVAILABLE` |
| E11 | `POST /api/v1/auth/mini/login`（基线 L39） | 公开（限流+in-flight 去重） | 200 现码会话响应 | 401 `AUTH_MINI_CODE_INVALID`；403 `AUTH_MINI_PHONE_LOGIN_DISABLED`/`IDENTITY_DISABLED`；429 |
| E12 | `GET /health/live`、`GET /health/ready`（根路径，基线 L940-941）；`GET /metrics`（独立监听器，L954-959） | live/ready 匿名；metrics 独立端口内网可达（授权内网源） | 200；ready 失败 503 | ready（SRE-T3）：基线 `Readiness` 信封，检查项 `database`/`schema`/`secrets`/`fence`；`secrets` 未覆盖 → 503 且**响应体不含** `active_key_version`/`missing_key_versions`（仅告警日志与计数指标）；`schema` 判 `max(version) >= EXPECTED_SCHEMA_VERSION`（无 `dirty` 列；DB34 上旧镜像 30 仍 200）；`fence` 恒 up、F1/F2 下 ready 仍 200；`/metrics` 三层（SRE-T4）：直连 app 8080 → **404 `NOT_FOUND`** JSON；公网域名/网关/仓库 Nginx → **非 2xx（冻结策略允许 403）**、非 Prometheus 文本、未代理到 9090；内网授权源直连 9090 → **200**（标签名仅冻结白名单 `version/gateway/event_class/status/window/route/method/mode/reason`；`route` 仅路由模板，无原始值）；安全头/HTTPS 跳转网关职责见 R3.9-9 |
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
- `RollbackCreateRequest`：`{target_revision_no?:i64, target_config_version?:i64（二选一）, reason:string(1..500), expected_draft_revision, confirm:true, current_password}`；其中 `reason` 是**人工填写的回滚说明自由文本**（仅存草稿/变更说明，不进 R3.6.2 审计机器码载荷，审计动作仍只写白名单字段）；响应 `DraftView` + `missing_secret_fields:string[]`。
- `RevertEnvRequest`（E2-V，SRE-T5 冻结）：**body 闭集恰四键** `{expected_version:i64, reason_code:"rollback_image"|"drill"|"emergency", confirm:true, current_password:string}`（`deny_unknown_fields`；`reason_code` 为机器码闭集，旧字段名 `reason` 作废；**`Idempotency-Key` 仅请求头**，body 中不得出现 `idempotency_key` 或 `group`，出现按未知字段 → 422 `REQUEST_FIELD_UNKNOWN`）。服务端单事务执行（顺序固定）：① `SELECT ... FROM shop_settings WHERE id=1 FOR UPDATE` 并比 `expected_version`（不符 409 `CONFIG_VERSION_CONFLICT`，带 `current_version`）；② 读 `payment` 组 `settings_group_state` 行锁，取 `revision_no = COALESCE((SELECT max(revision_no) FROM settings_revisions WHERE "group"='payment'), 0) + 1`（按组递增，与 R3.1.5 不变量一致），插入 `settings_revisions`（`group='payment'`、新 `revision_no`、新 `config_version`、`payload` = **完整非密 payment 快照**：R3.1.2 payment 白名单全部非密键按当前生效值 + `online_pay_enabled=false`，秘密项仅允许 `{name,key_version,fingerprint,masked_tail}` 引用对象，`attestations=[]`）；③ `UPDATE shop_settings SET payment_source_mode='env', online_pay_enabled=false, version=version+1`；④ 更新 `settings_group_state`：`active_revision=新 revision_no`、`last_published_config_version=新版本`、`draft_revision=draft_revision+1`、`draft_dirty=true`，并把草稿 `settings_drafts.payload` 中 `online_pay_enabled` 同步为 `false`（R5.2）；⑤ 写审计 `settings.config.reverted_env`（载荷含 `config_version`、`payment_source_mode:"env"`、`online_pay_enabled:false`、`reason_code`、`active_revision`）；⑥ 提交后触发本实例快照重建并经自动收敛（R3.2.2）/滚动重启使全实例生效。**不改 `locked_*` 锁定列、不改 `payments`/`refunds` 历史行**。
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

## R5.1 正向发布顺序（M4 上线；SRE-T5/T7：P10 前置 + 显式开启 + 客户负责人组授权；本版按 H-03 更正取值）

**步骤 0（M1-0 签字 + 合入门禁，编码前置而非部署顺序步；状态更新）**：当前修订书（AGENTS-R9-REV-20261228-01，版本见头部版本常量）与本规格文件完成 LEO/安全/运维三方**一次性**签署（外部签署页/PDF/电子签记录，**签字值不回填 md 正文**，V31-01 未完成前本门禁不放行）。历史事实：LEO 与安全评审负责人曾对早期配对「同意」；运维/SRE 为历史「有条件同意（SRE-T1～T8）」，条件已并入本版配对，但按修订书 §1.2-2 **须三方对本版新字节与新哈希重新「同意」**（含运维补签），此前 C1 未齐备。两份定稿 md 的 SHA-256 写入外部**当前 sidecar（见 §9.3）** 与 EVID-01（旧 sidecar 与旧版 md 原样归档留存、不得覆盖）；随后在**秘密编码开工前**按修订书 §6.4 把全部替换句段（含 R9 正文、`AGENTS.md:396` 局部句、`:397`、`:398` 与追加小节）精确合入仓库 `AGENTS.md`，合入 commit SHA 与 `AGENTS.md` 合入后 blob 哈希记入 EVID-01。未完成签字/合入不得开工 C1 秘密对象代码与执行带外授权（可并行范围见修订书 §1.3）。

**M4 部署前置 P10（SRE-T7 新增；本版按 H-03 更正取值；M1–M3 编码不依赖它，但 R5.1 步骤 1 之前必须完成并归档 EVID-13②）**：运维/SRE 与 LEO 交付 P10 清单全部结果——生产环境套数与 DB/商户号/AppID 隔离、`APP_ENV=production`、正式 `PUBLIC_BASE_URL`（https 443 canonical，R2.6.1）、**`PAYMENT_GATEWAY=wechat` 显式配置（取值闭集仅 `local/disabled/wechat`，严禁写 `off`；生产未设/留空默认 `Disabled`，运维必须确认已显式写入 `wechat`，否则落入 `DisabledGateway`）**、`PAYMENT_OUTBOUND_BREAKER=off`（出站熔断闭集 `on/off`，默认 `off`，与网关取值相互独立）、`PAYMENT_API_BASE` 为微信支付官方生产域名（非 mock/内网地址）、TLS 证书与续期责任、外部网关下发的 HTTP→HTTPS 跳转/CSP/HSTS/`nosniff`（R3.9-9）、公网回调可达且网关不拦 `/api/v1/callbacks/`、服务器出口 IP 白名单（微信平台/高德）、可信代理拓扑与 `TRUSTED_PROXY_HOPS` 取值及「公网不可直达 Nginx 80/app 8080」的网络策略、`/metrics` 公网拦截与内网授权抓取三层证据（R3.9-7）、以及监控接入清单（R9.1-6）。**P10 未完成不得进入步骤 1 消费 `PUBLIC_BASE_URL`、注入生产密钥、开栅栏或发布任何支付配置**；结果与原始命令输出归 EVID-13②。

**唯一部署顺序（V32-04-A 定稿；R7.4-2 与本节逐字一致；本版起步骤 0–11，旧稿「迁移先行（旧 step 2）后开栅栏（旧 step 5）」顺序作废）**：

1. **入口/网关先置 F1 栅栏（SRE-T5 唯一机制）**：运维经变更流程在**入口/网关**原子 reload 生效 `SETTINGS_WRITE_FENCE=rolling`，由网关对配置写返回 **503 `SETTINGS_WRITE_FENCE_ACTIVE`**（新镜像滚动后应用中间件启动读取同一 env 生效——不存在进程内热加载）；旧镜像二进制无应用栅栏中间件，**本步及旧镜像阶段只能由网关执行 F1**。确认旧镜像在栅栏下运行、网关对配置写（旧 E0 PUT 与 E2-* 新端点）返回 503，GET/回调/E9/E10/E11/E13/E14 放行；逐实例核验（网关路由与直连探测）后进入迁移窗口，窗口自此处于写栅栏保护之下。
2. **注入生产密钥与环境并确认**：`APP_SECRETS_MASTER_KEY`/版本（含旧版本用于解密）、`IDEMPOTENCY_HMAC_KEY`（独立 ≥32B）、`PUBLIC_BASE_URL=https://<正式域名>`（必须通过 R2.6.1 正则 + canonical 校验）、`TRUSTED_PROXY_HOPS` 与代理拓扑一致（配套 `TRUSTED_PROXY_CIDRS`）、**`PAYMENT_GATEWAY=wechat` 显式配置（闭集仅 `local/disabled/wechat`，严禁 `off`；生产缺省/留空默认 `Disabled`，必须按 P10 结果显式写入 `wechat`，禁止先设 `disabled` 后忘记恢复）**、`PAYMENT_OUTBOUND_BREAKER=off`（出站熔断闭集 `on/off`，默认 `off`；事故中置 `on` 须按 R5.2 记录）；确认旧镜像 `/health/ready` 的 `secrets` 检查与 env 装配正常（密钥环本身不触发配置写）；逐实例确认 ready 200 且 fence 检查/页面反映 `rolling`（旧镜像无 fence 项时以网关探测为准）。
3. **执行迁移与校验（SRE-T1/T2/T3）**：先由运维只读预检 0033 行数/表大小并确认 `b2b-migrate` **单一执行者部署锁**（变更单唯一执行者；禁止并行）；`b2b-migrate` 升级到 34（0031–0034 顺序执行；执行器真实边界见 R2 序言：文件内 `BEGIN..COMMIT` 后另发台账 INSERT、无 advisory lock，**不是单迁移单事务**；若超时/断连须先只读核对对象与 `schema_migrations` 再处置，禁止盲目重跑非幂等 DDL）。并校验：① `SELECT count(*), max(version) FROM schema_migrations` → **34 / 34**，且版本集合恰为 `1..34` 完整连续（无 `dirty` 列，不得引用该列）；`EXPECTED_SCHEMA_VERSION=34` 常量与 CI 断言一致；② 由 `b2b_migrator`（或属主/DBA）执行全部终态 verify assert 全绿：更新后的 `0025_admin_settings_and_secrets_assert.sql`、**`0003_catalog_pricing_assert.sql` 原样全绿（SRE-T1 回归门禁）**、`0031_settings_credentials_closure_assert.sql`（仅第 1～3 项、无 `SET ROLE`）、`0032/0033/0034` 终态 assert；③ `0031_upgrade_assert.sql` 已在 CI 升级 job 版本 31 阶段执行（含初始无组持码检查），生产不重复执行其无组持码检查（R2.1.4-4）；④ 负向 SQL 证据为**独立脚本/独立会话**（非终态 verify 文件），由超级用户或显式被授 `b2b_ro` 成员资格的受控核验角色 `SET LOCAL ROLE b2b_ro` 执行并只捕获目标语句 42501/42703，结果归 EVID-03（R6.1；`b2b_migrator` 未被授 `b2b_ro`，不得假设可切，也不得由其运行该步骤）。迁移为加性/双写兼容设计，**不要求 F1 解除**；0031–0034 的升级 CI 模板与插入点按 R2.1.6（累积目录 `/tmp/migrations-00NN-real`、非补零 `执行 \[31\]`、展开版本串、四位阶段断言、**`ci.yml:1332` 之后**追加，保留 1..30 段与 `0027/0028/0029_future_upgrade_assert.sql`，无 `0030_future_upgrade_assert.sql`）。
4. **P1 带外授权（目标组幂等；SRE-T2/T7，H-T7 修订）**：名单必须在执行前由 LEO 书面给出（D-拍2）。按 R1.3 由运维带外 SQL/CLI 脚本执行：**环境首次 bootstrap**（全库无任何组持码）时执行一次性前置检查 `NOT EXISTS (SELECT 1 FROM permission_groups WHERE 'settings.credentials.manage' = ANY(permissions))`，通过后给 `IMPL_GROUP` 临时授权；**后续重部署/R5.2 恢复**不要求全库无组持码，按**目标组幂等**判定——`IMPL_GROUP` 未持码→`array_append` 并写审计、对成员 Staff identity_id 做 UPSERT bump；已持码→核验持码、跳过授予与重复 bump，记录 `already_granted`；仅非预期组持码或非纯 Staff 成员时中止排查。SQL 不写 `permission_groups.updated_at`；完成后验证会话 bump 与权限生效。**该脚本直连数据库执行，是带外 SQL、不经 HTTP 配置端点，因此不被第 1 步 HTTP 写栅栏拦截**（不得为此临时解除 F1）。M1-4 只准备/核验组 ID、名单与脚本参数，不执行授权 SQL。
5. **部署新镜像并滚动（SRE-T1/T5）**：在 F1 保持 `rolling` 下部署/滚动到本包新镜像（迁移已先完成且兼容旧镜像）；旧镜像继续可运行、可省略 `scene_key` 写入邀请（列 `DEFAULT` 兜底）；滚动期间配置写继续 503；逐实例确认 `/health/ready` 200、`fence` 项 `up` 且 detail 反映 `rolling`。
6. **冒烟（F1 仍 on；V33-03 顺序保留）**：滚动完成、所有实例 `/health/ready` 200（检查项 `database`/`schema`/`secrets`/`fence`，响应不含 `active_key_version`/`missing_key_versions`）；验证 E15 支付/退款回调、E11 登录、E9/E10 公开链路、新代码创建邀请显式写 `token+scene_key` 正常（DB34）；**栅栏仍 on 时所有配置写（含 E0-1/E0-2/E0-3 旧路由）先验 503 `SETTINGS_WRITE_FENCE_ACTIVE`（与 R1.5「栅栏 on 优先 503」一致）；本步不得要求 E0 未认证 410**——410 与 503 在栅栏 on 时互斥，E0 410 断言统一移到步骤 7 栅栏 off 之后。
7. **解除栅栏并验旧路由 410（V33-03：E0 410 断言位于本步；SRE-T5 机制重写）**：冒烟通过后运维把 `SETTINGS_WRITE_FENCE` 置 `off`：**先在网关原子 reload 生效，再对应用逐实例滚动重启**（新镜像启动读取 env `off`；无进程内热加载），逐实例直连确认配置写不再 503、`/health/ready` 的 `fence` detail=`off`（200）；**off 后立即验证 E0-1/E0-2 未认证 `PUT /miniprogram`、`/map` 即返回 410（匿名也 410），E0-3 解析成功的支付特征 body 返回 410**；此后旧 E0 路由永久 410（不再是 503），新草稿/发布端点开放；另验证 DB34 上旧镜像（如有）ready 仍 200。
8. **配置录入（草稿→发布，首绑保持在线支付关闭）**：E2-D 录 payment/miniprogram/map/sun_code 草稿（含 5 个秘密字段、平台公钥 PEM、canonical 回调 URL）→ E2-P 首绑发布（R3.3.1 前置必须满足；**步骤 8 的发布不得把店铺 `online_pay_enabled=true` 带入生产**：首绑发布保持 `online_pay_enabled=false`，R3.3.1-4）→ E1 核对状态/版本/掩码 → E4 c1–c5 连通性 → E5 太阳码试生成（唯一 `/miniprogram/test` 端点）。
9. **受控开启与 P11 真实商户 0.01 元全链路（SRE-T7；上线门禁）**：P10 已完成（见上）。① **流量隔离**：仅对批准的测试客户 `customers.online_pay_enabled=true`（或进入在线支付维护窗口/公告并隔离非测试客户），确认测试账号已审核 approved、`wechat_user_bindings` 有绑定、`shop_settings.online_pay_enabled` 仍为 false；② **显式开启步骤**：由 LEO/运维在受控窗口内通过 **E2-P（`group=payment`）** 显式发布把 `shop_settings.online_pay_enabled` 置 `true`（密码 + 幂等 + attestations + `expected_version` CAS 与常规发布完全一致，禁止直接改库、禁止借用旧 PUT）；③ **P11 口径（删除「沙箱或小额」稀释，恢复唯一口径）**：使用**真实微信商户号**完成 **0.01 元（1 分）**支付全链路：登录→建档审核+双开关→下单→prepay→真实扣款 0.01 元→E14 查单→E15 支付回调→退款→退款查询/退款回调；核对 `payments.config_version`、验签、幂等与审计；沙箱/桩只用于前置自测，**不得替代 P11**；记录脱敏 `out_trade_no`/`out_refund_no`（掩码）、金额（分=1）、状态流转、`config_version`、回调验签结果归 **EVID-13②**；④ **失败回关**：任一步失败或资金/对账异常，立即经 E2-P 把 `online_pay_enabled=false` 重新发布（若 E2-P 不可用走 R5.2 Step 4 break-glass），验证新支付发起被拒（422 `PAYMENT_CAPABILITY_NOT_READY` reason_code `shop_switch_off`）、保持真实支付关闭，**中止 P1 收尾与上线放行**并转入 R5.2 事故/回滚流程；⑤ 通过后按 LEO 批准范围开放目标客户、结束维护窗口，再进入步骤 10。
10. **P1 客户负责人组授权（目标组幂等；SRE-T7 新增，H-T7 修订；在收尾事务之前）**：P11 通过后、步骤 11 收尾事务前，按与步骤 4 相同的受控带外脚本/工单与审计流程，为 `CUSTOMER_OWNER_GROUP` 授予 `settings.credentials.manage`：**客户组已持码→核验持码且实施组仍持码，跳过授予/不重复 `array_append`，记录 `already_granted/skipped`（恢复/重部署重入场景，不中止）**；未持码→授予并对其 Staff identity_id 做 UPSERT bump；仅非预期组持码或非纯 Staff 成员时中止；验证客户负责人组持码、会话 bump 生效；工单与授权 SQL 输出归 **EVID-13①**。
11. **P1 收尾**：R1.3-4 收尾事务收回 `IMPL_GROUP` 权限并 bump（SQL 不写 `permission_groups.updated_at`、一条 `permission.change` 审计、SQL 复核）；核验仅 `CUSTOMER_OWNER_GROUP` 持码；P1 工单/授权名单/收尾 SQL 审计归 **EVID-13①**，太阳码 TTL、`/health/ready`、metrics 三层探测与 P11 真实 0.01 元运行证据归 **EVID-13②**（V31-02 拆分后 EVID-13 不含签字/hash）。


## R5.2 回滚顺序（F2 + E2-V；Z-02 唯一口径；SRE-T5/T8 合并重写）

触发：新镜像/新配置出现必须回退的缺陷，或 PITR/备份恢复演练。顺序**不可调换**；任何一步无法通过即停止推进并按事故流程处置，禁止跳步。

**Step 0 — 只读预检（SRE-T5 前移；全部先于 F2 栅栏与 E2-V，任一失败只走「关闭在线支付」止血，不启动回滚）**：

1. **止血开关**：若在线支付仍在开启，先在网关/入口层阻断新在线支付发起（配合受控 E2-P 置 `online_pay_enabled=false`，不可用时走 Step 4 break-glass），确认不产生新支付单；
2. **env 商户身份与网关取值**：只读核对 `PAYMENT_MCH_ID`、`PAYMENT_APP_ID`（及 env 解析的 `effective_appid`）与 `shop_settings.locked_mch_id`/`locked_effective_appid` **完全一致**（首版无旧商户已支付单，R3.3.2；不一致则**禁止回切 env**，转事故流程，不得改库绕过锁定）；同时核对 **`PAYMENT_GATEWAY=wechat` 显式取值（取值闭集仅 `local/disabled/wechat`，严禁 `off`；生产未设/留空即默认 `Disabled`，旧镜像将因此装配 `DisabledGateway`，回调 401、查单假 Pending）** 与 `PAYMENT_OUTBOUND_BREAKER` 当前值（闭集 `on/off`，记录在案；不得以 `PAYMENT_GATEWAY=disabled` 替代出站熔断）；
3. **env 凭据完整性**：`PAYMENT_MCH_SERIAL_NO`、`PAYMENT_APIV3_KEY`、`PAYMENT_PLATFORM_PUBLIC_KEY_ID`、`PAYMENT_PLATFORM_PUBLIC_KEY_PATH`、`PAYMENT_PRIVATE_KEY_PATH`、`PAYMENT_NOTIFY_URL`（及可选 `PAYMENT_REFUND_NOTIFY_URL`，缺省按 R3.2.2-4 origin 拼接）齐备且非空，格式/长度满足 R2.6/C6；
4. **PEM 文件可读**：私钥/平台公钥文件在旧镜像运行账号下存在、属主正确、权限 **0400**、非目录、可解析（私钥 PKCS#8/PKCS#1 RSA≥2048 非加密 PEM、平台公钥 SPKI），不合格不得进入回退；
5. **证书序列号与私钥匹配（H-T5：证书来源写死为 `WECHATPAY_MERCHANT_CERT_PATH`）**：由 P10 提供只读**商户证书 PEM 路径** `WECHATPAY_MERCHANT_CERT_PATH`（权限 0400、属主与私钥一致；仅 Step 0 预检输入，应用/旧镜像**不消费**、不改代码）；执行 `openssl x509 -noout -serial -in "$WECHATPAY_MERCHANT_CERT_PATH"`，其十六进制序列号（去前导零、大小写归一后）必须等于 `PAYMENT_MCH_SERIAL_NO`；再 `openssl x509 -noout -pubkey -in "$WECHATPAY_MERCHANT_CERT_PATH"` 与 `openssl pkey -in "$PAYMENT_PRIVATE_KEY_PATH" -pubout` 的 SPKI 公钥逐字节一致（X.509 序列号不能由私钥导出，必须使用该证书文件）；命令与输出留档归 EVID-11；不采用「平台证书下载后反查」替代路径（写死单一来源）。
6. **APIv3 双窗口**：检查当前 `wechatpay_api_v3_key`/`wechatpay_api_v3_key_previous` 状态与 `apiv3_previous_expires_at`（R3.4.4）；若 DB 处于 APIv3 轮换双窗口而 env 只有单一 `PAYMENT_APIV3_KEY`，旧镜像仅能单密钥解密，**禁止直接回切**——须先由运维/安全评估并完成 env APIv3 同步（或等窗口结束/另行批准变更），否则回滚后新密钥回调将验签失败；
7. **回调 URL 核对**：`PAYMENT_NOTIFY_URL`（及如设 `PAYMENT_REFUND_NOTIFY_URL`）经 R2.6.1/R3.1.4 canonical 规则校验且与 `PUBLIC_BASE_URL` canonical origin 一致、路径固定 `/api/v1/callbacks/wechatpay/order`、`/refund`；明知旧镜像仅消费 `PAYMENT_NOTIFY_URL`、不消费 `PAYMENT_REFUND_NOTIFY_URL`（R3.2.2-4），核对退款回调按「新增 env 或 origin 拼接」的实际来源可达；
8. **执行人与权限**：执行 E2-V 的账号为 `CUSTOMER_OWNER_GROUP` 成员（或经批准的临时授权）、持有可用密码、E1 可读当前 `expected_version`；操作单与回滚审批已记录。
9. **以上全部通过**（留存只读输出）才可进入 Step 1；失败项按事故流程修复后重做 Step 0，当前只保持「在线支付关闭」止血。

**Step 1 — 置 F2 栅栏 + 阻断新发起并在有界窗口排空在途外呼（SRE-T5；H-T5 重写）**：

- 网关原子 reload 置 `SETTINGS_WRITE_FENCE=rollback`（应用侧需滚动重启才能加载同一 env；**旧镜像无应用栅栏，F2 期间只由网关执行**）；网关配置写规则：除 `POST /api/v1/admin/settings/shop/revert-env`（E2-V）外所有配置写 503 `SETTINGS_WRITE_FENCE_ACTIVE`（含 E2-P/E2-D）；**新支付/渠道退款发起精确 method+path 阻断（按 `crates/app/src/router.rs` 冻结，`api` 路由前缀）**：`POST /api/v1/orders/{order_no}/payments`（L302）→ 503/维护页；`POST /api/v1/after-sales/{after_sale_no}/refund`（L79→`refunds::create`→`workflows/src/refund.rs:217,558` `submit_online_refund`）与 `POST /api/v1/refunds/{refund_no}/retry`（L83→`refund.rs:899,1152`）→ 503/维护页（`orders/{order_no}/refund-and-close` 如经 `create` 发起渠道外呼同样拦截）；**显式豁免（必须放行）**：E14 `POST /api/v1/payments/{payment_no}/sync`（L304）、`POST /api/v1/refunds/{refund_no}/query`（L82）、E15 `POST /api/v1/callbacks/wechatpay/order|refund`（L311-312）、查询/健康/只读 GET；
- **有界排空在途支付/退款外呼（H-T5：不要求全表非终态归零）**：按上条精确路径阻断新发起后，在**限定排空窗口（默认 60s，可配置但不得无限等待）**内等待**进行中的外部 prepay/渠道退款 HTTP 调用**完成，或超时落清单；同时对存量 `payments`（`created/pending/unknown`）与 `refunds`（`pending/processing/unknown`）做**只读快照登记**（脱敏单号，不修改状态）；**不要求全表非终态计数为 0**（正常未付款 `created` 单在支付超时前长期存在，要求清零会死锁回滚）；窗口结束即记录在途调用清单、存量快照与时间戳，保持新支付/退款发起阻断并推进 Step 2–3，存量与超时单在 Step 5 通过 E14 查询/E15 回调逐笔对账；超时未决外呼逐笔列清单转人工，不得盲目回退；逐实例直连确认 ready 200 且网关 F2 生效；
- 记录此刻 `shop_settings.version`、`payment_source_mode`、在途单号（脱敏）与排空完成时间。

**Step 2 — 执行 E2-V（SRE-T5 契约冻结）**：

- `POST /api/v1/admin/settings/shop/revert-env`：**body 闭集恰四键** `{expected_version, reason_code, confirm, current_password}`（`Idempotency-Key` 仅请求头；`reason_code ∈ {rollback_image, drill, emergency}`；无 `group`、body 内无 `idempotency_key`）；执行人按 Step 0-8；
- 服务端同事务（R4.2.3）：`shop_settings FOR UPDATE` + `payment` 组状态行锁 → 计算 `revision_no = COALESCE((SELECT max(revision_no) FROM settings_revisions WHERE "group"='payment'), 0) + 1` → 插 `settings_revisions`（group=payment、完整非密 payment 快照含 `online_pay_enabled=false` 与秘密引用对象 `{name,key_version,fingerprint,masked_tail}`、`attestations=[]`）→ `UPDATE shop_settings SET payment_source_mode='env', online_pay_enabled=false, version=version+1` → `settings_group_state` 置 `active_revision=新 revision_no`、`last_published_config_version=新版本`、`draft_revision=draft_revision+1`、`draft_dirty=true` 并把 payment 草稿 `payload.online_pay_enabled` 同步为 `false` → 写审计 `settings.config.reverted_env`（含 `reason_code`、`active_revision`）；
- **失败/重试停止条件**：CAS `409 CONFIG_VERSION_CONFLICT` → 仅允许读回最新 `expected_version` 后**重新确认再提交，最多 2 次**，仍冲突即停止并上报；`409 IDEMPOTENCY_KEY_REUSED`（同键异体）→ 停止、核对操作单；`422`（confirm/密码/reason_code）→ 修正输入重试，不换端点；**超时/5xx/网络中断 → 立即停止重试**，先用只读 SQL/接口确认事务是否已提交（`shop_settings.payment_source_mode`、`online_pay_enabled`、`version`、`settings_revisions` 最大 `revision_no` 与指向），已提交则进入 Step 3，未提交则按事故流程决定单次重发（同幂等键）或转 Step 4；**禁止**连续盲目重发；
- 成功后核对：`version = 旧+1`、`payment_source_mode='env'`、`online_pay_enabled=false`、`settings_revisions` 上一行 `revision_no` 与 `active_revision` 一致、`payload` 为完整非密 payment 快照（E2-X/E2-R 仍可安全读取）。

**Step 3 — 退镜像与全实例生效确认（SRE-T3/T5）**：

- 回退到上一稳定镜像固定 digest/tag（不得使用可变 tag）；旧镜像支付租约从 env `PAYMENT_*` 装配（`config.rs:408-415`），旧镜像 env 必须显式 `PAYMENT_GATEWAY=wechat`（闭集 `local/disabled/wechat`，严禁 `off`；未设/留空默认 `Disabled` 会装配 `DisabledGateway`，回调 401、查单假 Pending）且 `PAYMENT_OUTBOUND_BREAKER` 取值按止血需要记录；按 `max(version) >= EXPECTED_SCHEMA_VERSION(30)` 判定 ready（DB 34 下旧镜像 ready **200**，`pg.rs:241-255` 不动）；
- 滚动完成后**逐实例直连**确认：`/health/ready` **200**（检查项 `database`/`schema`/`secrets`；旧镜像无 `fence` 项，以网关 F2 状态为准）、**核 DB 只读值**（`shop_settings.payment_source_mode`、`shop_settings.online_pay_enabled=false`、`shop_settings.version`）、基线旧只读端点 `GET /api/v1/admin/settings/shop` 的支付开关为 false、进程 env 实际取值 `PAYMENT_GATEWAY=wechat`（非 `disabled`）与 `PAYMENT_OUTBOUND_BREAKER` 当前值、并做 E14 查单/E15 回调冒烟；**不得要求旧镜像输出 `source_mode`/`ConfigSnapshot`/自动收敛/`fence` 项（旧二进制没有这些能力）——期望仅限 DB 配置读取 + 基线旧 GET 开关 + 进程 env/网关证据**；核对全实例均未停留在新镜像版本；
- 保持 F2 与在线支付关闭止血直至旧镜像稳定并完成验证。

**Step 4 — break-glass（E2-V 不可用时的受控旁路；SRE-T5）**：

- 适用：E2-V 端点不可用/连续失败/事务无法确认；由运维负责人 + 安全（或事故指挥）口头/工单批准，网关先阻断新在线支付发起入口（Step 1 第一项）；
- 由 DBA/受控运维在**单一事务**执行：`UPDATE shop_settings SET online_pay_enabled = false, version = version + 1 WHERE id = 1`（不改 `payment_source_mode`、不改 `locked_*`、不改 `payments/refunds` 历史行、不改草稿表）；同事务写应急审计（操作人、工单号、原因、旧/新 version；进入 `audit_logs` 或运维应急台账并在事后补录标准审计）；提交后核对 `version` 递增且 `online_pay_enabled=false`；
- 后续：按事故流程修复 E2-V 或按 Step 3 退镜像；如退到旧镜像，旧镜像仅看 env 凭据，DB 中 `payment_source_mode` 仍为 `db` 时**不得**宣称已完成 E2-V——须补做 E2-V（把指针切回 env 并写 revision）或在 LEO/安全/运维书面批准下将稳定态定义为「在线支付保持关闭的旧镜像/维护态」；break-glass 调用、时间线、SQL 输出归 EVID-11，且必须演练一次。

**Step 5 — 回调与在途单（SRE-T5 保留并明确）**：

- E15 回调在 F1/F2 下始终放行；旧镜像按 env 商户身份验签；DB 已首绑时 env 身份必须与 `locked_mch_id/locked_effective_appid` 一致（Step 0-2）；对 Step 1 列出的 `unknown`/在途单逐笔用 E14/微信商户平台对账，退款按 `channel='wechat'` 且在途核对（R3.3.1-3 状态集合，无 `closed`）；差异记入 EVID-11 并人工闭环。

**Step 6 — 缓存与 PITR 恢复顺序（SRE-T8 合并重写）**：

- **普通镜像回滚（无 PITR）**：`wx_token_cache` 可保留（密文与密钥环匹配即可）；若怀疑令牌污染，`TRUNCATE wx_token_cache;`（属主/`b2b_migrator` 会话；`b2b_app` 有 DELETE 但 TRUNCATE 需属主），副本下次取令牌自动重建；**任何情况下都不得 TRUNCATE `idempotency_keys`**（它是 24h 持久防重记录，不是可重建缓存，SRE-T8）；
- **PITR 恢复顺序（固定，C4/EVID-15；H-T8 调整顺序；本版按安全复核更正恢复点 schema 分支与迁移/授权时序）**：
  1. 确认备份/WAL 可用性与 RPO 目标，选恢复点，启动隔离恢复目标（不接生产流量）、告警；
  2. **冻结旧主库连接防双主双写**：应用侧连接串/安全组/防火墙隔离旧库，确认无任何实例、定时任务、outbox/关单/导出/结算进程可写旧库；
  3. 停止全部业务应用实例、outbox 投递、订单超时关单、报表导出等后台 workers 与 cron；并由网关/进程层阻断新支付与渠道退款外呼（优先 `PAYMENT_OUTBOUND_BREAKER=on` 或网关维护精确 method+path 阻断；**不得用 `PAYMENT_GATEWAY=disabled` 代替出站熔断**——其 `DisabledGateway` 会使 E15 回调 401、查单假 Pending；若确以 `PAYMENT_GATEWAY=disabled` 作全量阻断，必须记录该取值；若使用首选 `PAYMENT_OUTBOUND_BREAKER=on`，必须记录该开关取值；二者均须在第 11 步受控验证窗口扣款前按下述子步显式回退（见第 11 步①）并滚动重启全实例逐实例确认）；
  4. **先置 `online_pay_enabled=false` 并 bump，同时强制草稿 false**（按恢复点 schema 分支，根治恢复点 <0032 时 `shop_settings.version` 列/`settings_drafts` 表不存在导致的 42703/42P01）：先以只读查询确认恢复库是否存在 `shop_settings.version` 列与 `settings_drafts` 表；**分支 A：恢复点 ≥0032（`shop_settings.version` 与 `settings_drafts` 已存在，`0032_settings_drafts_payment_identity.sql` 已应用）**——维持现写法：在单一事务执行 `UPDATE shop_settings SET online_pay_enabled=false, version=version+1 WHERE id=1`（不改 `payment_source_mode`、不改 `locked_*`、不改 `payments/refunds` 历史行），并检查 payment 组既有 `settings_drafts.payload`（若有）强制持久化写入 `online_pay_enabled=false`（无草稿则保持无草稿；随后任何 E2-P 发布前必须确认/强制草稿 `online_pay_enabled=false`，且只允许显式发布 false），**禁止草稿残留 `online_pay_enabled=true` 被恢复后的 E2-P 提前发布打开支付**；同事务写应急审计（操作人、工单号、原因、旧/新 version），提交后核对 `version` 递增且 `online_pay_enabled=false`。**分支 B：恢复点 <0032（尚无 `shop_settings.version` 列与 `settings_drafts` 表）**——仅执行 `UPDATE shop_settings SET online_pay_enabled=false WHERE id=1`（`online_pay_enabled` 列自 `0001_init.sql` 起即存在），**不 bump `version`、不触碰 `settings_drafts`**，单事务 + 应急审计并在审计中显式记录「恢复点 <0032，`online_pay_enabled=false` 已置，**待迁移后补 bump**」；迁移与 verify 通过后由 **Step 7b** 统一补一次 `version=version+1` 并把 payment 草稿强制 `online_pay_enabled=false`。**禁止**在恢复点 <0032 时无条件执行含 `version=version+1` 的 UPDATE 或引用 `settings_drafts`；PITR 全链唯一编号清单见 R5.2 Step 6 第 1–12 步（含 Step 7b），本步不另述顺序。
  5. **密钥环恢复（仅迁移前实际存在的表；`app_secret_drafts` 读取加 `to_regclass` 守卫）**：从离线密钥保管补齐恢复库中 `app_secrets` 全部现存 `key_version` 到 `APP_SECRETS_MASTER_KEY`/`APP_SECRETS_OLD_KEYS`（含恢复点之后已轮换掉的旧版本，否则无法解密或触发 readiness 503）；对 `app_secret_drafts` 先判断 `to_regclass('app_secret_drafts') IS NOT NULL`——表存在（恢复点已应用 0032）才读取并补齐其现存 `key_version`，为 NULL（迁移前旧恢复点无该表）则不得查询该表、在审计记录「待迁移后核对」，由 Step 7b 在迁移后复核补齐；**「逐实例确认 `secrets` 覆盖/就绪」从本步移至第 11 步**（实例已启动后的受控验证窗口中执行，见第 11 步①）。
  6. **权限现状只读核对（本步不授予、不撤销任何权限；全部授权统一在 Step 7b）**：只读查询并记录当前恢复库实际 schema 版本 `SELECT max(version) FROM schema_migrations`（仅记录，供 Step 7 判定）与 `permission_groups` 恢复点现状（`settings.credentials.manage` 可能为 `IMPL_GROUP` 持码/已收尾撤销/`CUSTOMER_OWNER_GROUP` 长期持码/尚无组持码；若 `permission_groups` 或相关对象尚未创建/列不匹配则记录「待迁移后 Step 7b 核对」，不得直接报错中止）；本步不写 `permission_groups`、不写 `permission.change` 审计、不授予任何临时或长期权限、不触碰 `audit_logs`；全部受控临时授权或按目标组幂等核验统一在 Step 7b（Step 7 迁移与 verify 之后、Step 8 缓存截断之前）执行；临时授权保留至第 11 步验证结束后、仅在第 12 步按 R1.3-4 一次性收回，禁止提前收回；PITR 全链唯一编号清单见 R5.2 Step 6 第 1–12 步（含 Step 7b）。
  7. **前向迁移与 verify（唯一判定依据为实际 schema 版本）**：在恢复库只读执行 `SELECT max(version) FROM schema_migrations`：① **`max(version) < 34`** → 必须按 R2 单执行者部署锁前向执行 `b2b-migrate` 到 34，并重跑全部终态 verify（含 `0031_settings_credentials_closure_assert.sql` 与 `0003_catalog_pricing_assert`）；② **`max(version) = 34`** → 仅重跑全部终态 verify；**禁止以旧的 0031 门槛推断「无待迁移」**（恢复点 schema 为 0031/0032/0033 时仍有 0032–0034 待迁移，必须实测 `max(version)` 判定）；迁移与 verify 通过后进入 Step 7b 统一授权与补 bump，再进入第 8 步。
  7b. **统一授权 + 迁移后补 bump 与草稿强制 false（Step 7 迁移与 verify 之后、Step 8 缓存截断之前；每子步幂等、支持从 Step 7b 单步重入）**：可仅从 Step 7b 单步重入（无需重跑 Step 1–7；先按现状幂等核对）并按序执行：① **补 bump 与草稿强制 false（仅 Step 4 未 bump 时）**：若 Step 4 因恢复点 <0032 未 bump（当时无 `shop_settings.version` 列），此时 0032 已随 Step 7 迁移应用，在单一事务执行 `UPDATE shop_settings SET online_pay_enabled=false, version=version+1 WHERE id=1`（单事务 + 应急审计，审计注明「Step 4 未 bump，本步补齐」），并把 payment 组既有 `settings_drafts.payload` 强制持久化写入 `online_pay_enabled=false`（无草稿保持无草稿）；**若 Step 4 已 bump 或本子步已执行（恢复点已应用 0032），跳过（幂等，不重复 bump、不重复写草稿）**；同时完成 Step 5 记录的「待迁移后核对」`app_secret_drafts` 现存 `key_version` 与密钥环覆盖复核（表已存在后执行）；② **统一权限恢复（全部授权唯一落点）**：按 Step 6 只读记录的现状，按 R1.3 执行受控临时授权或按目标组幂等核验（已持码核验跳过并记录 `already_granted/skipped`；非预期组或非纯 Staff 中止；不写 `permission_groups.updated_at`、写 `permission.change` 审计）；本次临时授权保留至第 11 步验证结束后、仅在第 12 步按 R1.3-4 一次性收回，禁止提前收回；③ **单步重入与幂等**：重复进入本步时，已完成子步按现状跳过、不重复授予、不重复审计、不重复 bump；本步完成后方可进入第 8 步缓存截断；PITR 全链唯一编号清单见 R5.2 Step 6 第 1–12 步（含 Step 7b），其他位置只引用本清单、不复述箭头链。
  8. **截断指定缓存**：`TRUNCATE wx_token_cache;` 与 `TRUNCATE wx_sun_code_cache;`（仅此两张，属主/`b2b_migrator`；**不得**动 `idempotency_keys`）；
  9. **重录恢复点后变更的凭据（仅由已核验持码账号执行）**：由 Step 7b 确认持码的 `CUSTOMER_OWNER_GROUP` 成员，或本次受控临时授权且仍在有效期内的账号，经 E2-D/E2-P 重录/轮换恢复点之后变更过的凭据（支付商户身份、APIv3、平台公钥、AppSecret、高德）；**每次 E2-P 发布前强制确认 payment 草稿 `online_pay_enabled=false` 并显式发布 `online_pay_enabled=false`**；核对 `config_version`、`payment_source_mode`、`locked_*` 与 active 解密正常；若恢复库 `payment_source_mode='env'`，按步骤 11 明确是否需重做首绑/发布。**锁定边界（本版按 §三-6 增补）**：商户身份（`mchid`/`effective_appid`）受 `locked_mch_id`/`locked_effective_appid` 锁定约束——仅未锁定或与锁定值一致时允许重录；不一致不得改库绕过，走 LEO/安全专项处置；
  10. **微信资金/退款/outbox 对账（SRE-T8 新增硬要求；本版按 H-01 更正表名）**：以微信商户平台流水为准，对恢复点之后发生在旧库但被回退的真实支付/退款逐笔与 `payments`/`refunds` 对账；对 **`outbox_events`**（`migrations/0001_init.sql:1007` 的基线 outbox 表）恢复点后的已投递/未投递事件与下游（订单状态、通知、报表）对账补发；明确 24h `idempotency_keys` 窗口被回退后客户端重放与「同键不同体」处理策略（命中即按现有记录判重；恢复点后已成功的同键请求需人工核对，不自动重执行外呼）；差异清单、处理结论与责任人记入 EVID-15；
  11. **受控验证窗口（H-T8 / C-1：先对账、再开最小测试窗口、双开关显式开启、验证通过后放行）**：第 10 步对账完成且全量阻断仍在时，经 LEO/运维/安全批准开启**仅对批准测试调用方**的最小窗口：① **解除测试调用方受阻的出站阻断**：保持网关维护仅放行批准测试调用路径且非测试客户 `customers.online_pay_enabled=false` 隔离；若第 3 步首选 `PAYMENT_OUTBOUND_BREAKER=on`，显式改为 `PAYMENT_OUTBOUND_BREAKER=off`（且确认 `PAYMENT_GATEWAY=wechat`），滚动重启全实例并逐实例直连确认 `gateway_disabled=false`；**实例已启动后同步逐实例直连确认 `/health/ready` 200 且 `secrets` 检查 `up`**（密钥环覆盖就绪，即第 5 步移入本窗口的确认项）；若全量阻断由 `PAYMENT_GATEWAY=disabled` env 实现，须显式滚动重启摘除该 env 并逐实例确认 `PAYMENT_GATEWAY=wechat` 且 `/health/ready` 200、`secrets` 检查 `up`；② **打开店铺级与测试客户级双开关**：经授权持码账号做受控 **E2-P** 显式发布把店铺 `online_pay_enabled=true`（密码/幂等/`attestations`/CAS 同常规；发布前确认 payment 草稿 `online_pay_enabled=false` 再显式发布 true），同时仅对批准测试客户置 `customers.online_pay_enabled=true`（非测试客户保持/置 false），确认店铺与客户双开关同时 true 后才允许扣款；③ **验证执行**：执行固定签名向量、E15 回调（真实或录制验签向量）、**受控真实 0.01 元支付+退款验证（P11 口径）**；④ **失败即回关**：任一步失败立即经 E2-P 把店铺 `online_pay_enabled=false`（必要时 R5.2 Step 4 break-glass）、同时把 `PAYMENT_OUTBOUND_BREAKER` 恢复 `on`（或恢复原全量阻断取值）并滚动重启全实例、逐实例确认 `gateway_disabled=true`，**恢复全量阻断**，回到第 10 步重新对账与修复，不得进入第 12 步；⑤ 全部通过后由运维 + 业务/LEO 在变更单上签字放行，方可进入第 12 步；
  12. **恢复开启与一次性权限收尾**：仅在第 11 步受控验证全部通过并签字放行后执行；解除全量阻断/撤维护窗口，由授权操作者按 R5.1 步骤 9 同样的**显式 E2-P** 把店铺 `online_pay_enabled` 置回 `true`（测试窗口运行在店铺 true 状态时本步确认/保持 true；或按批准保持 false 走 COD/线下），同时确认 `PAYMENT_OUTBOUND_BREAKER=off` 且 `PAYMENT_GATEWAY=wechat`，撤维护并开放目标流量；**最后在本步按 R1.3-4 一次性完成临时授权收尾**（若已收回则幂等核验跳过），核验仅授权长期组持码；全部证据（含第 11 步受控验证结果）归档 EVID-15；
**Step 7 — 回滚完成收尾（SRE-T5 新增；稳定态与重开条件）**：

- 旧镜像稳定后验证 E15 订单/退款回调正常、E14 查单/对账正常；**恢复栅栏**：网关先原子 reload 置 `SETTINGS_WRITE_FENCE=off`，再对旧镜像/应用逐实例滚动重启确认（旧镜像无应用读取则网关为唯一栅栏层），逐实例直连确认配置写不再 503 且页面/状态正常；
- **验证 shop/trade 写入**：以 Staff 身份经旧 PUT `/api/v1/admin/settings/shop`（真实嵌套 body `{group:"trade"/"shop",values,clear}`，非支付特征）确认 200 且落库读回一致（说明：仅非密 shop/trade，不得测试支付特征）；确认 F2 已撤、无残留 503；
- **稳定态定义**：回滚后的系统稳定态＝**旧镜像 + env 凭据 + 栅栏 off + `online_pay_enabled=false`（在线支付关闭）**；**重开在线支付必须另行审批**（LEO/运维/安全按事故复盘与修复版本给出变更单）；**禁止在旧镜像上直接用旧 PUT 把 `online_pay_enabled` 改回 true**——旧镜像 E0 代码在看到栅栏 `off` 后会恢复旧直写能力（`PUT /shop` 可写 shop/trade 并对支付组按 AC-LEGACY 收口，但旧镜像的直写/旧环境不具备本包 V4-A/草稿/身份锁定约束），任何重开都不得走旧 PUT 绕过；如确需在旧镜像上重开，须先完成 env/微信一致性复核与受控审批，并记录残余风险；否则保持关闭直至修复版本按 R5.1 重新上线；
- 将 Step 0 预检输出、E2-V 审计、逐实例核验、回滚时间线、对账结论、break-glass 记录（如有）归档 EVID-11。
- **恢复正向**：缺陷修复后按 R5.1 唯一顺序重新执行（P10 复核仍有效 → 步骤 1 F1 rolling 逐实例核验 → 步骤 3 确认迁移已在 34 并重跑终态 verify → 步骤 4 按目标组幂等授权（`IMPL_GROUP` 已持码→核验跳过授予，未持→按 R1.3 授予；**不再要求全库无组持码**，仅非预期组/非纯 Staff 中止）→ 步骤 5–8 部署滚动→冒烟→栅栏置 `off` 逐实例核验→录入发布保持开关 false → 步骤 9 受控开启与 P11 → 步骤 10 客户负责人组按目标组幂等授予（已持码→核验跳过，未持→授予）→ 步骤 11 P1 收尾（已收尾则幂等核验跳过）；均不得以「全库无组持码/客户组当前不含该码」的前置失败中止恢复）；E2-P 成功即把 `payment_source_mode` 置回 `'db'`（R3.1.5-7）。


## R5.3 应急：平台公钥泄露

1. 公钥紧急轮换仍走 **E2-P**（无单端点豁免，NB-07 更正旧稿「临时允许/DB 受控脚本」）：若当前为 F1 `rolling`，由运维先把网关 `SETTINGS_WRITE_FENCE` **临时切 `off`**（网关原子 reload 生效，并将应用逐实例滚动重启读取 env）后执行 E2-P，完成并验证后立即恢复 `rolling`/按发布流程置 `off`（同样网关原子 reload + 逐实例滚动重启 + 逐实例直连核验，**无进程内热加载**）；切换与恢复均走运维流程并写运维审计；紧急窗口前先按 R5.2 Step 1 暂停/排空在途支付与退款外呼，完成后放行。F1 不提供后台 API 改栅栏、不提供 E2-P 豁免（与 R1.5 一致）；禁止直接改库绕过栅栏。
2. E2-P 提交新 `platform_keys` 全量数组（含新 key）+ `emergency_retire_key_ids=[泄露 key_id]` + `retire_window_hours`（紧急场景被显式退役的 key 立即失效，窗口参数对其无意义）+ `external_checklist_confirmed` + 强密码 + 幂等。
3. 验证：旧 key 签名回调立即 401 `PAYMENT_CALLBACK_SIGNATURE_INVALID`；新 key 回调 200；审计 `settings.draft.published` 含 emergency 列表，公钥表旧行 `status='retired',retired_after=发布时刻,emergency_retired=true`。
4. 微信侧平台证书轮换由微信平台机制保证；本系统只信任 `wechat_platform_keys` 内时间窗有效行。

---

# R6. 验收标准（AC 全集）与证据

## R6.1 通用测试方法（所有 AC 必须遵守）

1. **真库与执行角色（SRE-T2）**：DB 类 AC 在 CI integration 真库（PostgreSQL，非 sqlx offline 缓存）执行；迁移到 34 后由 `b2b_migrator`（或库属主/DBA 账号）执行终态 verify（含 `0003_catalog_pricing_assert.sql` 原样、`0025` 终态、`0031_settings_credentials_closure_assert.sql`（仅 R2.1.4 第 1～3 项，无 `SET ROLE`）与 `0032/0033/0034` 终态 assert）并校验 `max(version)=34` 与 1..34 完整版本串（无 `dirty` 列）。`0031_upgrade_assert.sql`（含初始无组持码检查）只在版本 31 升级阶段执行，不在已授权库重跑终态时执行。终态 assert 文件由 `b2b_migrator`/属主/DBA 执行；第 5 项 `SET LOCAL ROLE b2b_ro` 负向攻击 SQL 为独立脚本/独立会话，仅由超级用户或显式被授 `b2b_ro` 成员资格的受控核验角色执行并入 EVID-03（H-T2 写死「具备资格会话执行独立脚本」方案，不修改终态文件、不授予 `b2b_migrator` 成员资格）。
2. **角色切换资格（SRE-T2 重写）**：`b2b_ro` 是 NOLOGIN（`0001_init.sql`）。负向特权测试必须在**超级用户**，或**显式被 `GRANT b2b_ro TO <核验角色>` 的受控核验角色**会话内 `SET LOCAL ROLE b2b_ro;`，且 **`SET ROLE` 本身必须成功作为独立前置断言**（失败即测试基础设施错误，不得记作撤权生效）。基线 `b2b_migrator` 为 NOINHERIT、仅被授 `b2b_app`、未被授 `b2b_ro`（`deploy/postgres/10_bootstrap_roles.sh:43-45`），**不得假设属主/迁移角色天然可 `SET ROLE b2b_ro`**；`b2b_login` 不用于 DBA ACL 测试。随后**只执行目标 SQL 并捕获其 SQLSTATE**；每个目标断言使用独立事务或 savepoint，捕获 `42501/42703/23514/23505/23502/55P03` 后立即 rollback，不得把 `25P02` 当作预期。
3. **HTTP 断言**：每条负向 AC 断言且仅断言一个 HTTP 状态与一个顶层 `code`（R4.0.2），并断言 `request_id` 存在、`details` 形态（数组/缺省；非行级错误每项 `{field,reason}` 两键、无 `index` 键；行级错误带整数 `index`）；不得写「422 或 409」二选一。DB 负向 AC 只断言一个 SQLSTATE。栅栏 AC（AC-RB01-*）须补充**逐实例直连**证据：网关层与每个实例直连地址分别探测，不只看负载均衡一次结果。
4. **夹具**：客户支付夹具必须显式 `customers.status='approved'`、`approved_at=now()`、`customers.online_pay_enabled=true`、`shop_settings.online_pay_enabled=true`、`wechat_user_bindings` 行存在；缺任一夹具的「失败」结论无效。
5. **外部依赖**：微信/高德外呼在 CI 使用录制向量或 test-support mock（CI 进程 `APP_ENV=development`，V31-07：`test` 不是合法 `Environment` 值），但加密、CAS、锁、GRANT、SQLSTATE、缓存键/哈希必须走真实代码与真库；时间相关断言统一注入 `MockClock`（R3.4.3），禁止真实 sleep 等边界。
6. **证据编号**：**EVID-01～15**（R6.3）对应复审放行条件（V31-02 新增 EVID-14 rewrap 隔离库演练、EVID-15 PITR 恢复演练）；每条 AC 在测试名或报告中回链 AC 编号。

## R6.2 AC 明细

### A. 旧入口收口与栅栏（AC-LEGACY-01～09、AC-RB01-01～04；V31-03 新增 07/08/09 真实 body 形状）

| AC | 前置/步骤 | 唯一期望 |
| --- | --- | --- |
| AC-LEGACY-01 | 无任何认证，`PUT /api/v1/admin/settings/miniprogram` 带任意合法/非法 body | **410** `SETTINGS_LEGACY_WRITE_REMOVED`；响应在 body 解析前产生；**匿名请求不写 `audit_logs`**（V31 非阻断：仅访问日志/`settings_legacy_denied_total` 指标，断言 `audit_logs` 无新增行）；已认证 **Staff** 主体命中才写 `settings.legacy_write.denied`（V33-N1 主体限定；匿名 410 不写审计） |
| AC-LEGACY-02 | 任意身份 `PUT /api/v1/admin/settings/map` | **410** 同码；`amap_key/amap_security_code` 仅可经 E2-D `group=map` 写入；`GET` 该路径保留只读掩码视图（D8） |
| AC-LEGACY-03 | Staff+manage，`PUT /api/v1/admin/settings/shop?group=payment`（query 攻击特征），body 为合法嵌套形状 `{group:"shop",values:{...},clear:[]}`（query 与 body group 不一致） | **410** `SETTINGS_LEGACY_WRITE_REMOVED`；响应**无顶层 `reason_code`**（V32-06-D/NB-05 收敛）；`details[]` 每项仅 `{field,reason}`，`reason` 固定为 `payment_fields_require_draft_publish_flow`（**不**在 details 内放 `group_mismatch`/`query_group_present` 等审计码，也不出现 `index:null`）；机器主码只出现在审计 `settings.legacy_write.denied.reason_code`，按优先级 `group_mismatch`>`query_group_present`>… 取唯一主码（本例 query+body 不一致取 `group_mismatch`），其余命中入 `rejected_fields`；请求前后 `shop_settings` 全行与 `app_secrets` 哈希一致（零部分写入）；证明 query 双查生效（现码本身不读 query group） |
| AC-LEGACY-04 | 同端点真实 body `{"group":"shop","values":{"shop_name":"x","wechatpay_api_v3_key":"..."}}`（另加一个 `wechatpay_foo` 未知前缀键） | **410** `SETTINGS_LEGACY_WRITE_REMOVED`（优先于 422）；两键均不落库；审计（已认证时）`rejected_fields` 含 `values.wechatpay_api_v3_key`、`values.wechatpay_foo`，`reason_code="nested_payment_key"`；证明检测下钻到 `body.values` 而非只看顶层 |
| AC-LEGACY-05 | 真实 body `{"group":"shop","values":{"shop_name":"新名称","address":"...","logo_key":"..."},"clear":[]}` | **200**（现码响应结构）；GET 回读一致；审计为现码 shop 更新动作（非 legacy denied） |
| AC-LEGACY-06 | 真实 body `{"group":"trade","values":{"auto_confirm_days":7},"clear":[]}`；存在 `pay_timeout_minutes` 内未结订单 | **200**；新值只影响改后新计时，进行中订单关单时间不被回溯（沿用 b3 既有时序断言） |
| AC-LEGACY-07 | 真实 body 形状①：`{"group":"payment","values":{"wechat_mch_id":"1900...","notify_url":"https://mall.example.com/api/v1/callbacks/wechatpay/order","online_pay_enabled":true},"clear":[]}`（无 query） | **410** `SETTINGS_LEGACY_WRITE_REMOVED`；**审计（Staff 已认证时）** `reason_code="body_group_payment"`（响应本身无顶层 `reason_code`，同 AC-LEGACY-03，V33-05 前缀收敛）；`shop_settings` 支付列与 `app_secrets` 前后哈希一致（零部分写入）；审计 `rejected_fields` 列出命中的 `values.*` 键 |
| AC-LEGACY-08 | 真实 body 形状②：`{"group":"shop","values":{"shop_name":"正常店名","wechat_mch_serial_no":"...","wechatpay_private_key":"-----BEGIN ...","refund_notify_url":"https://x/refund"},"clear":[]}`（group 伪装 shop，values 内嵌支付/`wechatpay_` 键） | **410** 同码；**审计（Staff 已认证时）** `reason_code="nested_payment_key"`（响应无顶层 `reason_code`，V33-05）；所有 `values` 键零写入（含本应合法的 `shop_name`——整请求拒绝，不做部分保存）；`details` 用 `values.<键>` 定位 |
| AC-LEGACY-09 | 真实 body 形状③：`{"group":"miniprogram","values":{"miniprogram_app_id":"wx..."},"clear":["app_secret","wechatpay_api_v3_key"]}`（clear 含秘密清理名） | **410** 同码；**审计（Staff 已认证时）** `reason_code="secret_clear_name"`（响应无顶层 `reason_code`，V33-05）；秘密行与草稿均不被清理；`details` 用 `clear[0]/clear[1]` 定位；对照：同 body 的 `clear` 仅含非密未知键时按普通校验路径处理（不产生本码） |
| AC-RB01-01 | `SETTINGS_WRITE_FENCE=rolling`：E2-D/E2-P/E2-V/E6 各发一请求；同时 GET E1、E15 回调、E9；并对网关层与**每个实例直连地址**分别探测 | 四个写均 **503** `SETTINGS_WRITE_FENCE_ACTIVE` + `Retry-After:30`；GET/E15/E9 正常（E15 按验签结果，不因栅栏 503）；逐实例 `/health/ready` 仍 **200** 且 `fence` 项 `status=up`、`detail` 含 `rolling`；网关与全部实例结果一致（无半开半关实例） |
| AC-RB01-02 | F2：先 E2-P（期望 503），再 E2-V 带正确密码/CAS（body 恰四键 `{expected_version,reason_code,confirm,current_password}`；`Idempotency-Key` 仅在头）；逐实例直连核验；E2-V 成功后查 revision/草稿/审计 | E2-P **503**；E2-V **200**；同一事务后查 `payment_source_mode='env'`、`online_pay_enabled=false`、`version=expected+1`；`settings_revisions` 新行 `revision_no = 旧 max+1`、`settings_group_state.active_revision` 指向它、`payload` 含完整 payment 非密闭集键且 `online_pay_enabled=false`、秘密仅引用对象；payment 草稿 `online_pay_enabled=false` 且 `draft_revision` 原值+1、`draft_dirty=true`；审计 action 恰为 `settings.config.reverted_env` 且 `result=ok`；连续两次 E2-V、E2-V→E2-X、E2-V→E2-R→E2-P、E2-V→E2-P 均无 23505（各序列独立子例）；E2-V 后 `409/超时/5xx` 停止条件与 break-glass 见 AC-E2V-01/EVID-11 |
| AC-RB01-03 | 栅栏 `off` 后重放 AC-LEGACY-01/03 | 旧路由恢复 **410**（证明 410 是永久契约、503 只是临时栅栏；两者不互换） |
| AC-RB01-04 | 栅栏中间件在 DB 连接全部不可用时发 E2-P | 仍 **503** `SETTINGS_WRITE_FENCE_ACTIVE`（栅栏判定不查库） |

### B. 迁移、GRANT 与 CI（AC-RB02-01～05、AC-CI-01）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-RB02-01 | 空库迁移到 0034；查 `schema_migrations`、`EXPECTED_SCHEMA_VERSION` 常量、跑全部 verify（执行角色按 R6.1-1） | `SELECT count(*), max(version) FROM schema_migrations` → **34 / 34** 且版本集合恰为 `1..34` 完整连续（表无 `dirty` 列，不查该列）；`EXPECTED_SCHEMA_VERSION=34` 常量与 CI 断言；`0003_catalog_pricing_assert.sql` 原样全过（T4a/T4b/T4c＝00000/23505/23514，SRE-T1 回归）；`0031/0032/0033/0034` 终态 assert 全 0 退出；`0025_admin_settings_and_secrets_assert.sql`（终态版）全过；`0031_upgrade_assert.sql` 只在升级 job 版本 31 阶段执行并含「无组持码」检查，终态 assert 不含该可变检查 |
| AC-RB02-02 | 向 `app_secret_drafts` 插 5 个合法 `(group,field)`；再插 `(sun_code,app_secret)` 与 `(payment,previous)` | 合法行成功；两非法行均 **SQLSTATE 23514**（`ck_asd_group_field`） |
| AC-RB02-03 | `SET LOCAL ROLE b2b_ro`：逐表 SELECT 以下**九张闭集表（V32-06/NB-10 列全，不得增减）**：`app_secrets`、`settings_drafts`、`app_secret_drafts`、`settings_group_state`、`settings_revisions`、`wechat_platform_keys`、`wx_token_cache`、`wx_sun_code_cache`、`wechat_user_bindings`；另查 `app_secrets_meta` 三列与 `cipher_text` | 九表逐表 SELECT 均 **42501**；视图 `SELECT name,key_version,updated_at` 成功；`SELECT cipher_text FROM app_secrets_meta` → **42703**；`SELECT * FROM app_secrets` → **42501**。**`shop_settings` 与 `salesperson_invites` 不在本闭集**：`b2b_ro` 对二者有基线 SELECT（`0001_init.sql`/`0003:194-198`（V33-N5 行号更正）），断言它们可 SELECT（`salesperson_invites` 不得再预期 42501，V32-03-B），但 `salesperson_invites` 的 INSERT/UPDATE/DELETE 仍 **42501** |
| AC-RB02-04 | `b2b_app` 会话：UPDATE `settings_revisions.payload`/DELETE 一行；UPDATE `wechat_platform_keys.rotated_at`；DELETE `wechat_user_bindings`；UPDATE `wechat_user_bindings.openid` | 分别 **42501**；而 INSERT revision、UPDATE `wechat_platform_keys(status,retired_after,emergency_retired)`、UPDATE `wechat_user_bindings(last_login_at,unionid)` 成功 |
| AC-RB02-05 | 升级 job 迁移到 25 后执行 `0025_upgrade_assert.sql`；终态库执行更新后的 `0025_..._assert.sql` | 升级断言验证历史语义（b2b_ro 有 app_secrets SELECT、无 meta 视图）通过；终态断言验证反转语义（无 SELECT、meta 可查）通过；两文件职责不得互换 |
| AC-CI-01 | **M2 门禁项 ①②④（V32-04-B 拆分；SRE-T2 增补模板断言）**：① 检查 ci.yml b3 step env 含 `PUBLIC_BASE_URL/IDEMPOTENCY_HMAC_KEY/APP_ENV`，且 `APP_ENV` 值恰为 `"development"`（V31-07）；② 生产判定守卫用**接收者无关的负向 grep**（V32-05-D）；③ 七函数 `--include-ignored`（M3）；**④ CI 升级 job 断言（SRE-T2）**：确认 `ci.yml:1332` 之后按序新增 0031–0034 四段，每段用累积目录 `/tmp/migrations-00NN-real`（`MIGRATIONS_DIR`，含 `0001..00NN`）、非补零 `grep '执行 \[31\]'`～`grep '执行 \[34\]'`、完整版本串由 `seq -s, 1 NN`（NN=31/32/33/34）与 `psql -Atc "SELECT string_agg(version::text, ',' ORDER BY version) FROM schema_migrations"` 逐值比较（**禁止含省略号的字面量**）、四位 `00NN_upgrade_assert.sql`、二次幂等 `grep '执行 []'`；1..30 既有段与 `0027/0028/0029_future_upgrade_assert.sql` 保留不动、不引用不存在的 `0030_future_upgrade_assert.sql`；授权变异测试（删 REVOKE/GRANT 或加回 SELECT → 断言失败）证据归 EVID-02 | ① env 断言通过且 `APP_ENV` 无 `test`；② 负向 grep 无越界命中、`Environment::is_production()` 调用统一；④ CI 日志可见四段均「仅执行第 NN 个」、版本串完整、二次幂等 `执行 []`、变异测试必红且原状全绿 |

### C. 草稿/发布/版本/attestations/AAD（AC-RB03-01～07、AC-ATTR-01～04、AC-DRAFT-01～04）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-DRAFT-01 | 单测枚举 AAD 常量函数 5 行输出 | 恰为 `draft:payment:api_v3_key`、`draft:payment:mch_private_key`、`draft:miniprogram:app_secret`、`draft:map:amap_key`、`draft:map:amap_security_code`，与修订书 §3.2 逐字节一致 |
| AC-DRAFT-02 | 架构 grep/测试扫描 AAD 构造点 | 不存在 `format!("draft:{}:{}"…)` 动态拼接；所有 AAD 来自闭集常量函数 |
| AC-DRAFT-03 | 用 `draft:map:amap_key` 加密的密文以 `draft:map:amap_security_code` AAD（或 active AAD）解密 | GCM 认证失败并映射为解密错误（不返回明文、不 500 泄漏）；反向同样失败；同 AAD 解密成功 |
| AC-DRAFT-04 | E2-D 存 map 两秘密 → E2-P `groups=["map"]` 发布 → GET E1 | 200；`app_secrets` 出现 `amap_key/amap_security_code` 两行，key_version/掩码正确；草稿 `draft_dirty=false` |
| AC-RB03-01 | E2-D 首次存 payment 草稿（revision=1 谓词）；另分别以 `PUBLIC_BASE_URL` 正反例与 `notify_url` 正反例调用（SRE-T4） | 200；**`settings_group_state.draft_revision=2,draft_dirty=true`**（`settings_drafts` 无 `draft_revision/draft_dirty` 列，SQL 查 `information_schema.columns` 断言不存在）；秘密仅在 `app_secret_drafts`（`settings_drafts.payload` jsonb 不含秘密键也不含秘密引用对象）；同一 E2-D 请求把 `notify_url`/`refund_notify_url` 改为非 `PUBLIC_BASE_URL` origin 或路径不符 → **422 `CALLBACK_URL_NOT_CANONICAL`**（`details:[{field,reason:"not_canonical"}]` 两键）；**canonical origin 子例**：`PUBLIC_BASE_URL` 为 `https://mall.example.com:443/`、`https://Mall.Example.com`、`https://mall.example.com` 三者等价，`notify_url=https://mall.example.com:443/api/v1/callbacks/wechatpay/order` 接受（仅 origin `:443`/根 `/` 归一等价），而 `notify_url`/`refund_notify_url` 路径带尾 `/`（`.../order/`、`.../refund/`）必须 **422 `CALLBACK_URL_NOT_CANONICAL`**（固定路径逐字节比对、不做尾斜杠容错；不得以 `VALIDATION_FAILED` 替代）；userinfo/query/fragment/非法标签/端口越界形式拒绝（`PUBLIC_BASE_URL` 非法启动失败；URL 字段统一 422 `CALLBACK_URL_NOT_CANONICAL`） |
| AC-RB03-02 | 用旧 `expected_draft_revision` 连续两次保存 | 第二次 **409** `DRAFT_REVISION_CONFLICT`；`details` 为单元素数组、元素恰含两键 `{field:"expected_draft_revision",reason:"stale"}`（非行级错误 **`index` 键整体省略**，不出现 `index:null`，V32-02；**无 `current` 等第三/四字段**）；信封**顶层** `current_draft_revision`（R4.0.1 已登记的可选扩展整数键，非 details 内字段）等于库内新 revision；库 revision 不重复递增 |
| AC-RB03-03 | 完整 E2-P payment 发布（密码/attestations 齐全） | 200 且 `config_version=旧+1`；每组一行 revision；`app_secrets` active 行密文/nonce 与草稿不同（重加密）但解密明文一致；草稿 dirty=false；审计 `settings.draft.published` ok |
| AC-RB03-04 | E2-P 带过期 `expected_version` | **409** `CONFIG_VERSION_CONFLICT`，信封**顶层**含已登记可选扩展键 `current_version:<库内当前整数>`（V32-02，R4.0.1；经 `ErrorBody`/`IntoResponse`/openapi 同 PR 落地）；version/revision/秘密/审计均无变化 |
| AC-RB03-05 | 对无变化草稿以相同 `expected_version` 发布 | **200** `unchanged:true` 且 config_version 不变；不插 revision、不写 published 审计（幂等键重放走缓存的另算）。**V31-04 增补 source_mode 判据**：先 E2-V 置 `payment_source_mode='env'`，随后同一 payment 草稿（payload 与库内值相同）E2-P 不得返回 unchanged——必须识别 env→db 迁移项并成功发布，发布后 `payment_source_mode='db'`；仅当 source_mode 已为 db 且其余规范化内容确无变化时才允许 unchanged |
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
| AC-SNAP-02 | 店铺开关与客户开关四象限（shop/customer online 各 true/false）调报价与下单；另构造 active 支付配置缺必填项或秘密不可解密；**SRE-T6 子例（本版按 H-02 改写触发源）**：`PAYMENT_GATEWAY=wechat` 固定，分别在 `PAYMENT_OUTBOUND_BREAKER=on` 且 `payment_source_mode='db'` 与 `'env'` 各发起 prepay 与渠道退款、并同时打 E15 回调与 E14 查单；另以基线 `PAYMENT_GATEWAY=disabled` 作对照 | 双 true 放行在线支付；customer 开关 false → **403 `CUSTOMER_PAY_DISABLED`**；shop 开关 false → **422 `PAYMENT_CAPABILITY_NOT_READY`**（details reason=shop_switch_off）；active 配置缺失/不可解密 → **422 `PAYMENT_CONFIG_INCOMPLETE`**（details 逐项 `missing`/`undecryptable`）；`effective_payment_methods` 交集结果与象限一致；**`PAYMENT_OUTBOUND_BREAKER=on`（DB/env 两模式同样最高优先）**：新 prepay 与新渠道退款发起 → **422 `PAYMENT_CAPABILITY_NOT_READY`**（`details` 固定 `[{field:"gateway",reason:"breaker_on"}]`；**不写 `payments`/`refunds` 新行、无 `Unknown` 新记录、不外呼**；退款熔断在退款写事务/插行/幂等 claim 之前判定，见 R3.4.5 渠道退款段），而 E15 验签回调仍按当前有效凭据真实入账 **200**、E14 查单仍返回微信真实状态（非伪造 Pending）；**对照 `PAYMENT_GATEWAY=disabled`（基线 `DisabledGateway`）**：E15 回调恒 **401**、E14 返回伪造 **Pending**、prepay/渠道退款 **422 `AppError::PaymentChannelDisabled`**（证明该值不是出站熔断，R3.2.2-6）；各负向分支独立断言 |
| AC-SNAP-03 | **架构扫描方向（V31-04 修正：不是「quote/payment/callbacks 之外」，而是「所有运行时配置消费者」）**：扫描 `quote`、`payment`、`callbacks`、`customer`（报价交集）、`sun_code`/`token`、登录等运行时模块，确认不存在对 `shop_settings`/`app_secrets`/`wechat_platform_keys` 的旁路 SELECT；白名单仅：① 迁移与 `migrations/verify` 断言；② E1/E8 管理端读侧与 audit 投影；③ 本规格明确允许的 `wechat_user_bindings`/身份锁查询。 | 核心断言：`crates/adapters/src/repositories/customers.rs:129-145` 的 `shop_payment_methods` 直读**已删除**，`quote.rs:244-245` 与 `modules/src/customer.rs:1517-1523` 的开关/支付方式改由 `ConfigSnapshot`（trade/payment 段）提供；CI grep/架构测试守卫通过；反向检查：白名单外任何新增 `SELECT ... FROM shop_settings/app_secrets/wechat_platform_keys` 均使测试失败 |
| AC-SNAP-04 | F2+E2-V 后触发快照重建；检查支付 lease 来源 | `source_mode="env"`；mchid/serial/私钥/apiv3 来自 `PAYMENT_*` env；`online_pay_enabled` 恒 false；DB 草稿/active 不参与 |
| AC-SNAP-05① | 已存在 1 笔 `channel='wechat',status='succeeded'` 支付时尝试首绑发布 | **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`；锁定列保持未写；审计 `payment.identity.lock_blocked` |
| AC-SNAP-05② | 分别构造：微信 `created/pending/unknown` 支付各 1 笔；微信 `pending/processing/unknown` 退款各 1 笔；线下 `offline` pending 退款 1 笔 | 前三类任一存在均 **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`；首绑四项前置任一不满足时唯一期望同为 **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`（`details` 指明未满足的前置项）；仅 offline pending 退款时允许绑定 |
| AC-SNAP-05③ | 常量测试：迁移与代码分别计算 `hashtext('config:payment_identity')` 与 `hashtext(concat('wx_token:',:app_id))`、`hashtext(concat('wx_login:',:app_id,':',:openid))` 的用法一致性（SQL 统一用 `concat(...)` 函数，**不使用竖线字符串连接运算符**，避免 Markdown 表格转义歧义；Rust 侧用 `format!` 构造同一输入串） | 支付锁常量与 R3.3.1 硬编码值相等；锁命名空间不与其他 advisory key 冲突（`pg_locks` 会话级断言 classid/objid） |
| AC-SNAP-05④ | 下单事务持共享锁期间并发 E2-P 发布；发布等待 → 下单提交后发布完成 | 发布在下单事务提交前不进入临界区（`pg_locks` 可见共享/排他等待）；下单使用锁内复核版本的 lease；无锁外旧 lease prepay |
| **AC-SNAP-05⑤（重写）** | 身份锁定后：(a) 用当前 lease 发起查单/退款/订单回调/退款回调；(b) 构造 mchid 不同、appid 不同的两笔回调；(c) 扫描代码与 DDL | (a) 四类操作均使用**当前同身份快照 lease** 并成功（回调 200 协议应答）；(b) mchid 不符 → **400** `PAYMENT_CALLBACK_IDENTITY_MISMATCH`，appid 不符同码；(c) 不存在「按单历史密钥 lease」代码路径、`payments` 无 mchid/appid/serial/config_revision 身份列（仅允许 0032 的诊断列 `config_version bigint`）；不存在「旧商户回调成功」用例；旧码 `PAYMENT_MERCHANT_SWITCH_BLOCKED` 全仓零引用（CI 禁用词守卫）；(d) 验签通过但 resource 解密失败或报文 JSON 非法 → **400** `PAYMENT_CALLBACK_PAYLOAD_INVALID`（与 (b) 身份错配为不同唯一 code，各自独立用例，不得合并断言） |
| AC-RB04-01 | 满足 R3.3.1 四前置 + 合法首绑发布 | 200；锁定列写入且 `locked_config_version=新版本`；审计 `payment.identity.bound_initial`；`payments.config_version` 后续下单写入同版本；并发首绑的输家在写库瞬间撞绑定形状/唯一约束（测试注入 23505）→ **409** `PAYMENT_IDENTITY_BINDING_CONFLICT`（映射点 R3.3.1；正常 advisory 锁下不出现，出现即告警），事务回滚不留半绑定 |
| AC-RB04-02 | 锁定后：同 mchid/appid 重存（仅轮换 APIv3/公钥）；改 mchid；改 effective_appid | 同身份轮换 **200**；改 mchid 与改 appid 均 **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`（各自独立用例，唯一码） |
| AC-RB04-03 | 首绑前置中 `online_pay_enabled=true`（店铺级）时尝试绑定 | **409** `PAYMENT_MERCHANT_IDENTITY_LOCKED`（前置 4 不满足；先关开关再绑）；错误 details 指明失败前置项但不写库 |
| **AC-RB04-04（重写）** | 退款状态机：(a) 对 `refunds` 插入 `status='closed',channel='wechat'`；(b) 插入 `status='processing',channel='wechat'` 作为阻塞项；(c) 同状态 `channel='offline'` 不阻塞；(d) E15 退款回调把退款置为 `succeeded` | (a) **SQLSTATE 23514**（真实 CHECK 无 closed）；(b) 存在期间首绑 **409**；(c) 首绑 **200**；(d) 更新成功且任何路径不写 closed；回调身份错配按 AC-SNAP-05⑤(b) |
| AC-RB04-05 | 持锁会话不提交，第二会话下单 `lock_timeout=1s` | **503** `DB_LOCK_TIMEOUT`（SQLSTATE 55P03 映射）+ `Retry-After`；不创建 `payments` 行 |
| AC-RB04-06 | 回调时间戳边界（注入 `MockClock`，禁止真实 sleep）：`ts=not_before`、`ts=retired_after-1s`、`ts=retired_after`、`now-ts=300s`、`now-ts=301s`、未来 ts | 前四个（含 300s 边界、窗口下含上不含）验签通过进入后续；`retired_after` 与 301s/超未来均 **401** `PAYMENT_CALLBACK_SIGNATURE_INVALID` |

### E. 平台公钥差集与窗口（AC-KEYS-01～08；修复悬空 05）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-KEYS-01 | 草稿新增 1 把 key 发布；同批另提交不可解析 PEM/非 SPKI/RSA<2048 的公钥；另用同 `key_id` 提交与库内不同的公钥内容 | 合法 key：新行 `status='active',retired_after='9999-12-31 23:59:59+00'`（有限哨兵 `RETIRED_AFTER_FAR_FUTURE`，V31-06；**不得是 `'infinity'`**，sqlx `DateTime<Utc>` 解码成功），`rotated_at=发布时刻,not_before=提交值或发布时刻`，`fingerprint` 为 64 小写 hex；`information_schema.columns` 断言无 `serial` 列；非法 PEM 各分支 → **422** `PLATFORM_KEY_INVALID`；同 key_id 内容冲突 → **422** `PLATFORM_KEY_CONFLICT`；两负向分支均不产生/不变更 key 行（独立用例） |
| AC-KEYS-02 | 同一 key_id 用完全相同 PEM 再发布（无关字段变化） | 该行 `not_before/rotated_at/retired_after/status` 前后逐字段相等（不顺延） |
| AC-KEYS-03 | 草稿数组省略 1 把现存 active key，默认窗口发布 | 旧 key 不被立即摘除：`retired_after=enabled_at+24h`、`status` 仍 active；窗口内回调仍可验；到期后双条件选 key 失败 → 401 |
| AC-KEYS-04 | `retire_window_hours=25` 未带 `extended_retire`；`=73`；`=0`；`=25` 带 `extended_retire=true` | 分别 **422** `RETIRE_WINDOW_CONFIRM_REQUIRED`、**422** `RETIRE_WINDOW_OUT_OF_RANGE`、**422** `RETIRE_WINDOW_OUT_OF_RANGE`；最后一种 **200** 且窗口=25h |
| AC-KEYS-05 | 省略 key 后用注入的 `MockClock` 推进到 `enabled_at+24h` 边界发回调；并直接查 `retired_after` | `t < enabled_at+24h` 验签通过；`t >= enabled_at+24h` **401**；库值精确等于 `enabled_at + interval '24 hours'`（容差 <1s）；`retired_after` 全表无 NULL 且无 `'infinity'` 值；全程不真实 sleep |
| AC-KEYS-06 | `emergency_retire_key_ids=[k]` 发布（含强密码+attestation），构造 `not_before` 晚于 `enabled_at`（即退役行 `retired_after < not_before`） | k 行立即 `status='retired',retired_after=enabled_at,emergency_retired=true` 且 **CHECK 允许该倒置行落库**（V31-06：旧 `ck_wpk_window` 会 23514，新条件 CHECK 放行；直插非紧急 active 倒置行仍被拒 **23514**）；旧签名回调当场 **401**；审计含 emergency 列表；无密码/缺 attestation 时分别 422 `VALIDATION_FAILED`/`ATTESTATION_INVALID` |
| AC-KEYS-07 | 已排 24h 窗口的 key，再发布一次不包含该 key 变化的支付草稿（同全量数组） | 其 `retired_after/rotated_at` 不变（差集按 key_id 内容比较，不重写未变行） |
| AC-KEYS-08 | 运行时双条件表驱动（`MockClock`）：窗口内但 `abs(now-ts)=301s`；300s 整；`retired_after=9999-12-31 23:59:59+00` 哨兵的 active key；`status='retired'` 但窗口未到 | 301s → **401** `PAYMENT_CALLBACK_SIGNATURE_INVALID`；300s → 通过；哨兵 active 且 300s 内 → 通过（上界恒真）；retired 行 → **401** `PAYMENT_CALLBACK_SIGNATURE_INVALID`（status 与时间窗同时满足才选） |

### F. 幂等与密码限流（AC-RB05-01～03）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-RB05-01 | 生产缺 `IDEMPOTENCY_HMAC_KEY`/长度<32 启动；CI 注入固定测试值并计算向量 | 启动 fail-closed（退出码非 0，日志仅提示变量名）；测试向量：固定 body+key 得固定 64hex HMAC，与 `APP_SECRETS_MASTER_KEY`、`IDEMPOTENCY_HMAC_OLD_KEYS` 等其他密钥的派生结果均不同（密钥隔离；**不存在名为 `SETTINGS_MASTER_KEY` 的变量**，V31 自检删除该虚构名，环境变量闭集以 R1.6/R2.6.1/R3.2.2 登记为准） |
| AC-RB05-02 | 插入 `expires_at=now()-1s` 与 `now()+1h` 的同 scope/key 记录后重放 | 过期记录被 claim 清理并重新执行用例；未过期重放首次 `response_code/body`；测试通过调整 `expires_at` 构造过期，**不修改 `created_at`** |
| AC-RB05-03 | 同 `Idempotency-Key` 不同 body hash；密码错误连续 11 次；窗口内先错 N 次（1≤N≤9）再输对一次、随后再错 | 前者 **409** `IDEMPOTENCY_KEY_REUSED` 且不执行业务；密码前 10 次 **422** `VALIDATION_FAILED`（非行级 `details[0]` 恰两键 `{field:"current_password",reason:"incorrect"}`，无 `index` 键/无 `index:null`，V32-02；第 1 次缺密码 reason=`required`），第 11 次 **429** `RATE_LIMITED`+`Retry-After`；密码失败不写幂等 claim；**正确密码经 Argon2 校验通过后必须调用 `clear_rate_limit` 清空 `settings.confirm:<identity_code>` 计数**（V31 非阻断，现码 `settings_admin.rs:1093-1099`）：清空后再错第 1 次重新为 **422** 而非延续 429（计数从零重计）；对照基线 Staff 登录端点 `POST /api/v1/auth/staff/login`（`crates/app/src/router.rs:38`）错误口令仍为 **401** `INVALID_CREDENTIALS`（既有断言 `crates/app/tests/m0_features.rs:299-302`；与本 AC 的配置强认证密码 422 `VALIDATION_FAILED` 属不同端点不同码，不得混用） |

### G. V4-A 登录与客户支付门禁（AC-RB06-01～06、AC-V4A-01～07）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-RB06-01 | 生产桩关闭，E11 带有效 code（mock code2Session 返回固定 openid） | 200 会话；**调用顺序可观测**：code2Session 外呼先于 DB 写/锁（mock 断言 openid 返回前无 `pg_advisory_xact_lock` 调用、无 users INSERT）；库写最小集：`users.openid='wx:<app_id>:<64hex>'`、customer identity active、`wechat_user_bindings` 行；**无 `customers` 行**；会话身份经 `view.session.identity_id` 访问 |
| AC-RB06-02 | code2Session 返回 errcode=40029 | **401** `AUTH_MINI_CODE_INVALID`；message 为固定中文；响应体与审计不含微信原始 errmsg/errcode |
| AC-RB06-03 | **生产与非生产（含 `APP_ENV=development`、test-support 桩 provider 已装配）分别**发 E11 仅 `{phone:"…"}` 与空 body | 两环境下均 **403** `AUTH_MINI_PHONE_LOGIN_DISABLED`（V32-05-C 安全默认，非生产也不开放 phone-only；不先报缺 code 的 422；桩 `test:` 前缀 code 分支不受影响） |
| AC-RB06-04 | 四类预置分别测：① `wechat_user_bindings` 已存在且经 JOIN 得 identity active（**含子例 ①b：绑定行存在但所链 identity `status='disabled'` → 403 `IDENTITY_DISABLED`**，V33-01 补）；② 仅存在 `users.openid=P`（占位 openid）+ customer identity、缺绑定；③ `(user,kind=customer,status=disabled)`；以及「三者皆无」首次登录 | ① 直接走绑定分支（状态取 JOIN 的 `i.status`，绑定表本身无 status 列）；①b 走 disabled 403；② **复用已查到的 `user_id`**，只幂等补 identity（若缺）/绑定，**不重复 INSERT users**（V32-05-A，不得构造撞 `users_openid_key` 的插入）；③ **403** `IDENTITY_DISABLED`，顺序为事务外 code2Session → 事务内按返回 openid 取锁 → 纯计算 P → 查绑定 → 按 P 查 users 得可空 `user_id` → `user_id` 非空才不带 status 查 identities，命中 disabled 回滚；全程不存在未定义的 `:derived_user_id` 参数与「先查身份再派生 user」的循环依赖；不发会话；仅「三者皆无」首次登录才按 users→identities→bindings 顺序出现最小 INSERT 写集 |
| AC-RB06-05 | 注入 23505 并分别令约束名为 `wechat_user_bindings_app_id_openid_key`（写全，V33-01）、`users_openid_key`、`identities_user_id_kind_key`；另测非 23505 错误与两并发事务同 `(app_id,openid)` 首次登录 | 三类 23505 按 `constraint()` 名分流到 R3.8.1-8 对应重查/幂等补齐路径（绑定约束按 `(app_id,openid)` 以 `b JOIN identities i` 重查，V33-01；`users_openid_key` 走按 P 重查 users，**不得误查绑定表**），输家事务均先 rollback 再在**新事务**重查补发会话，总尝试 ≤3；非 23505 不重试；持续注入故障致超限 → **500** `INTERNAL`（`core/error.rs:392,455`；失败事务已 rollback，不残留 25P02）；不存在「锁内重查」代码 |
| AC-RB06-06 | 支付门禁矩阵：无 customer 行；pending；customer 档案 status='disabled'；approved 但客户开关 false；店铺开关 false；无 binding | 依次 **422** `CUSTOMER_PROFILE_INCOMPLETE`、**403** `CUSTOMER_NOT_APPROVED`、**403** `CUSTOMER_DISABLED`（客户档案停用；区别于身份层 `IDENTITY_DISABLED`，见 AC-RB06-04）、**403** `CUSTOMER_PAY_DISABLED`、**422** `PAYMENT_CAPABILITY_NOT_READY`(`reason_code="shop_switch_off"`)、**422** `PAYMENT_OPENID_NOT_BOUND`；均不创建支付单、不外呼；每分支独立用例唯一码 |
| AC-V4A-01 | E7 与 E1 响应能力键命名 | 唯一键 `wechat_login_v4a_ready`；守卫必须用 PCRE 负向后顾 `(?<!wechat_login_)v4a_login_ready`（等价精确匹配带边界的 `v4a_login_ready` 标识符，如 `` `v4a_login_ready` ``、`"v4a_login_ready"`、`v4a_login_ready=`），在 `crates/`、`openapi/`、TS 类型目录扫描**零命中**；裸 grep `v4a_login_ready` 会误命中合法键子串 `wechat_login_v4a_ready`，禁止作为守卫；允许命中的语境仅限废弃说明文档（`docs/`、本规格、评审/修订 md）中的显式「废弃键」声明，CI 代码守卫只扫代码与类型目录 |
| AC-V4A-02 | app_id 空 / secret 缺失 / 二者齐备 | 能力位依次 false/false/true；纯配置推导，无网络探测 |
| AC-V4A-03 | 非生产 `test:` code 登录 | test-support provider 仅在 `!config.environment.is_production()`（即 `Development`）构造；CI 进程 `APP_ENV=development`；生产配置启动架构断言失败若桩可达 |
| AC-V4A-04 | 同 IP 31 次/60s；同 code 10 并发 | 第 31 次 **429** `RATE_LIMITED`；同 code 只产生一次 code2Session 外呼（去重） |
| AC-V4A-05 | XFF 伪造：单跳不可信代理与 `TRUSTED_PROXY_HOPS=1`；**SRE-T4 增补（本版按 H-05 与 R3.9-11 统一）**：两级真实代理链（外层网关→仓库 Nginx→app，`TRUSTED_PROXY_HOPS` 与实际层数一致）、两个真实客户端并发出站、伪造最左 XFF、`hops` 过小/过大、直连 app 8080/Nginx 80 探测 | 限流键取按算法（socket peer + 右侧可信 CIDR 逐跳）得到的真实客户端地址，不信任任意最左 XFF；两级代理下两真实客户端各自独立配额（不共用桶）、同客户端被合并计数；**`hops` 过小**（少于实际受信代理层数）时解析在受信槽位用尽处停止、取到更靠近 app 的代理地址（不取任意最左 XFF）；**`hops` 过大/链长不足/遇到不在下一受信 CIDR 的地址**：遇不可信地址立即停止并取该地址（最右侧不可信地址），对越界、列表为空/格式非法、XFF 链长不足按 R3.9-11 ③ 统一失败关闭（记 `client_ip_untrusted` + **403 `FORBIDDEN`**），断言**任何情形均不采用伪造 XFF 值**；`TRUSTED_PROXY_CIDRS` 长度与 `TRUSTED_PROXY_HOPS` 不等，或 `hops>0` 而 CIDRS 为空 → 启动 `ConfigError` fail-closed（`hops=0` 且 CIDRS 空为合法缺省）；从公网直连 Nginx 80/app 8080 不可达（网络隔离证据 EVID-09/EVID-13②）；`ConnectInfo` 装配见 R3.9-11（基线 `server.rs:119` 为 `axum::serve(listener, app)`，仓库无 ConnectInfo，本包改造） |
| AC-V4A-06 | 登录成功审计 | `auth.mini_login` ok；无 code/手机号明文、无 session_key；手机号仅摘要或缺失 |
| AC-V4A-07 | 端到端夹具：approved+双开关+binding 齐全客户走 quote→下单→prepay mock | 全链路 200；`effective_payment_methods` 含 online；支付单 `config_version` 非空；移除任一夹具后对应 AC-RB06-06 拒绝（证明夹具真实生效而非默认放行） |

### H. readiness、签字前置与运维面（AC-RB07-01～03）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-RB07-01 | 未完成 LEO/安全/运维三方签字（V31-01 外部前置）时尝试合并/执行 C1；签字页齐全且外部 sidecar hash 校验通过；检查被摘要 md 正文 | 未签字：C1 合并检查与带外授权执行被流程阻断（Z-01）；签字在**外部签署页/PDF/电子签记录**完成 + 外部 `.sha256` sidecar 与 `sha256sum -c` 一致 + AGENTS.md 合入 commit（M1-0，秘密编码前）入 EVID-01 后放行；后端/设计知会缺失不阻断；「有条件同意」未升版并入时视为未完成；**被摘要的 spec/revision md 正文中不得出现自身或配对文件的 hash/签字回填值**（V31-02 无循环：回填即改字节，须升版重签）；两份 md 配对关系由头部**版本常量**与外部 release manifest/**当前 sidecar（见 §9.3）** 承载 |
| AC-RB07-02 | ① 制造 active `app_secrets` 行 `key_version` 无密钥环覆盖；② 制造某 active 秘密密文损坏（GCM 解密失败）；③ 仅草稿/令牌/公钥表异常；④ `fence=rolling` 与 `rollback` 下各探 ready | ① `/health/ready` **503**，响应体保持基线 `Readiness{status,checks:[{name,status,detail?}]}` 且**不含 `active_key_version`/`missing_key_versions`**（生产 `detail` 仅通用串「凭据密钥环不完整」），**告警日志**（捕获）含两字段；② **200**（解密失败仅读模型 degraded，不影响 ready）；③ 均 **200**（这些表不进 secrets 检查）；④ `fence` 项 `status=up`、`detail` 含 `mode=rolling/rollback` 且整体 **200**；检查项名恒为 `database`/`schema`/`secrets`/`fence`；`schema` 用 `max(version) >= EXPECTED`（无 `dirty` 列），DB34 上旧镜像期望 30 ready 200 而缺版本 29 → 503 |
| AC-RB07-03 | 匿名 GET ready/live；**三层 metrics 探测（SRE-T4）**：① 直连 app `APP_BIND`（8080）`GET /metrics`；② 公网域名/网关/仓库 Nginx `GET /metrics`；③ 内网授权源直连 `METRICS_BIND_ADDR:9090` `GET /metrics`；另录响应头/HTTPS 跳转（R3.9-9） | live **200**；ready 覆盖齐全 **200**（缺 key_version 覆盖的 503 唯一断言见 AC-RB07-02①）；① → **404 `NOT_FOUND`** JSON（基线 fallback，非 Prometheus 文本）；② → **非 2xx**（冻结策略允许 **403**；仓库 Nginx 现状 403 属默认，未为凑 404 删 deny；允许 404），且响应非 Prometheus 文本、未被代理到 9090；③ → **200** 且指标标签名仅冻结白名单（`version/gateway/event_class/status/window/route/method/mode/reason`；含 `settings_write_fence{mode}`、`settings_legacy_denied_total{route,reason}`），`route` 值仅路由模板，无原始 token/手机号/用户输入；三层原始状态码/头/响应前缀与端口/mTLS/网络策略归 **EVID-13②**；同时录 `curl -I https://<域名>/`（CSP/HSTS/nosniff）与 `curl -I http://<域名>/`（301/308 跳转 HTTPS） |

### I. 太阳码与 scene（AC-SUN2-01～07）

| AC | 步骤 | 唯一期望 |
| --- | --- | --- |
| AC-SUN2-01 | 0033 迁移后校验 `scene_key`：NULL 数、长度、正则、重复、NOT NULL/唯一索引/`DEFAULT`；**SRE-T1 子例**：旧式 INSERT 省略 `scene_key`、显式插入 21/23 字符、显式 NULL、重复键、DB34 上原样跑 `0003_catalog_pricing_assert.sql`、新代码创建邀请 | 全部满足 R2.3.1；旧式省略 `scene_key` 的 INSERT → **00000** 且落库值匹配 `^[A-Za-z0-9_-]{22}$`；21/23 字符 → **23514**；显式 NULL → **23502**；重复合法键 → **23505**；`0003_catalog_pricing_assert.sql` 原样全绿（T4a 00000 / T4b `token` 唯一 23505 / T4c `share_target` CHECK 23514；本版按 H-01 对齐真实文件）；新代码每次创建邀请显式写非空 `token` 与非空 `scene_key`，人工注入同键冲突时 23505 重试 ≤3 次后成功、不跨客户复用；回填/默认串无 `lower()` 痕迹且字符集/长度合规 |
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
| AC-AUDIT-03 | P1 授予+收尾：查 `permission_groups.permissions`、`principal_auth_version`、审计；并实测旧会话在权限变更后的失效时延（NB-14） | array_remove 后权限精确回收；实施组每个 Staff identity 的 version 按 identity_id UPSERT +1（无行则插入 2）；一条 `permission.change`（change=revoke_temporary,result=ok）；旧会话在下一请求即失效——**每请求**经 `SessionView::ensure_usable`（`identity.rs:635-644`；stale 判定 L630-632）实时比对会话快照 `principal_auth_version` 与库内值（会话加载 SQL 每请求 JOIN `identities`/`principal_auth_version`，`sessions.rs:120-135`；或在 bump 时同步失效/删除该 principal 的会话缓存），缓存 TTL 上限 **30s** 仅作兜底，不得出现「bump 后最长 30s 内旧权限仍可用」的窗口；以测试/时钟夹具实测 bump 后**首个请求即 401 `AUTH_REQUIRED`**（stale → `AppError::AuthRequired`，`core/error.rs:338,399`；基线单测 `identity.rs:1482-1485` 已断言；V33-02 更正旧写「首个请求即 403」；身份停用才是 403 `IDENTITY_DISABLED`） |
| AC-DEBUG-01 | 架构测试扫描含密结构 Debug 实现；触发一次含密错误链并捕获日志 | 本包新增 `PaymentLease`/`ConfigSnapshot` 全部秘密字段输出 `<redacted>`（旧稿 `PaymentRuntimeSnapshot` 类型不存在，V32-06）；同时断言基线 `PaymentConfig`（`config.rs:44-66` 手写 Debug L88-104）与 `WechatpayConfig`（`wechat.rs:52-71` 手写 Debug L73-87）既有脱敏 Debug **不回归**；URL 无 query；无无盐哈希令牌；词根覆盖 `private_key/api_v3_key/apiv3` |
| AC-E2V-01 | E2-V 缺密码/错密码/`confirm` 非 true/过期 CAS/重复幂等键/缺或非法 `reason_code`/body 额外键；成功路径后查 revision/草稿/审计；**SRE-T5 子例**：连续两次 E2-V、E2-V→E2-X、E2-V→E2-R→E2-P、E2-V→E2-P、409 重试上限与超时/5xx 停止、break-glass 演练 | 请求体闭集恰四键 `{expected_version,reason_code,confirm,current_password}`，`Idempotency-Key` 仅请求头（body 出现 `idempotency_key`/`group` → 422 `REQUEST_FIELD_UNKNOWN`）；缺/错密码 → **422 `VALIDATION_FAILED`**，`details` 每项仅 `{field,reason}` 两键（`{field:"current_password",reason:"required"/"incorrect"}`）；`confirm` 非 true → `{field:"confirm",reason:"required"}`；缺 `reason_code` 或值不在 `rollback_image/drill/emergency` 闭集 → `{field:"reason_code",reason:"invalid"}`（**不接受自由 `reason` 字段、不得三键/带 `index`/带旧字段**）；CAS → **409 `CONFIG_VERSION_CONFLICT`**（读回后最多重试 2 次仍冲突停止）；同键重放返回首次 200 结果不重复 bump version；成功后同事务断言 `payment_source_mode='env'`、`online_pay_enabled=false`、`version=expected+1`、`settings_revisions` 新行 `revision_no=max+1`、`active_revision` 指向它、`payload` 为完整 payment 非闭集键+`online_pay_enabled=false`+秘密引用对象、草稿同步 `online_pay_enabled=false`/`draft_revision+1`/`draft_dirty=true`、审计 `settings.config.reverted_env` 载荷含 `reason_code`/`active_revision`；连续两次 E2-V 各自 `revision_no` 递增且均无 23505；E2-V→E2-X 得完整非密草稿（含 `online_pay_enabled=false`）；E2-V→E2-R、E2-V→E2-R→E2-P、E2-V→E2-P 全部 200 且无 23505、`active_revision` 始终指向最新插入行；超时/5xx 后先只读确认再决定单次重发（EVID-11 演练）；break-glass 单事务置 `online_pay_enabled=false` 且 `version+1`、不改 `locked_*`/`payment_source_mode`/历史行、带应急审计（EVID-11） |
| AC-E4-01 | E4 `POST /api/v1/admin/settings/connectivity-test` 目标解析到内网/链路本地/云元数据地址，或端口/主机不在批准范围；`target="draft"` 与 `checks` 含 `c5` 同现 | 命中 SSRF 防护 → **422** `SSRF_BLOCKED`（拒绝时不发起真实 TCP/TLS 连接，测试以 DNS/连接桩证明零外呼）；c5+draft 同现 → **422** `REQUEST_FIELD_UNKNOWN`（`details[0].field=checks,reason=c5_active_only`，见 R1.1）；合法探测项 → 200 逐项 `{check,ok,detail_code?}` 且响应不含秘密值 |

## R6.3 证据清单 EVID-01～15（历史版本重编号；提交/放行报告必须附）

> V31-02 校正：历史版本表存在 C3/C4 共用 EVID-08、EVID-13① 与 EVID-01 混用等错位；历史版本把 rewrap 与 PITR 演练拆为独立 EVID-14/15，EVID-13 仅保留 P1 授权收尾与运行证据。所有正文/修订书引用以本表编号为准。

| EVID | 内容 | 对应放行条件 |
| --- | --- | --- |
| EVID-01 | 三方签署记录（外部签署页扫描/PDF/电子签，含编号/版本/日期；**不回填被摘要 md**）——含 LEO 与安全评审负责人历史「同意」、运维/SRE 历史「有条件同意」（SRE-T1～T8，`EVID-01-ops-signoff.md`）与后续复评/残余条件并入（`EVID-01-ops-signoff-v2.md`、`EVID-01-ops-signoff-v3.md`）及对本版配对的重新确认（运维补签「同意」后 C1 方齐备）；外部 `.sha256` sidecar（**当前 sidecar（见 §9.3）**，含本版规格与本版修订书两份；旧 sidecar 与旧版 md 原样归档留存）与 `sha256sum -c` 输出 + release manifest；**M1-0 `AGENTS.md` 合入 commit SHA 与合入后 blob 哈希** | Z-01/V31-01/V31-02/V32/SRE |
| EVID-02 | 0031–0034 迁移与全部 verify assert（含更新后的 0025 终态 assert、0025_upgrade_assert；`actor_identity_id` 按 0002 列存在性 assert；**`0031_settings_credentials_closure_assert.sql` 的 `pg_get_constraintdef` 6 名闭集 DO 块断言；`0031_upgrade_assert.sql` 的无组持码检查；`0003_catalog_pricing_assert.sql` 原样在 DB34 全绿（T4a/T4b/T4c）与 0033 默认值/旧式 INSERT 通过证据（SRE-T1/T2）**）CI 日志；**CI 授权变异测试（删 REVOKE/GRANT 或加回 SELECT → 断言失败）证据；0031–0034 升级阶段 CI 模板证据（累积目录、非补零迁移号、展开版本串、二次幂等、插在 `ci.yml:1332` 之后；SRE-T2）** | Z-03/V31-05/V32-06/SRE-T1/T2 |
| EVID-03 | GRANT 矩阵**真实 SET ROLE 攻击输出**（42501/42703 逐条、0 行结果），**仅攻击/负向手工证据，不含授权变异测试失败证据**（V32-06-C 归属统一；变异证据在 EVID-02） | Z-03/V32-06 |
| EVID-04 | 草稿/发布/CAS/跨组原子/unchanged（含 source_mode 回切）幂等测试报告（AC-RB03 全） | Z-04/V31-04 |
| EVID-05 | attestations 5 键矩阵与错误信封 details 实际序列化形态快照（非行级两键、行级三字段含整数 `index`，无 `index:null`；V32-02）/顶层已登记扩展 `current_draft_revision`（AC-ATTR/AC-RB03-02） | Z-04/V32-02 |
| EVID-06 | 身份锁定四前置、当前 lease 回调、错配拒绝、退款 CHECK 测试（AC-SNAP-05、AC-RB04） | Z-05 |
| EVID-07 | AAD 5 行常量与跨 AAD GCM 失败向量（AC-DRAFT） | Z-06 |
| EVID-08 | 公钥差集/24h/72h/紧急退役（含 `retired_after<not_before` CHECK 放行）/哨兵默认值/双时间边界/MockClock 测试（AC-KEYS-01～08） | Z-07/V31-06 |
| EVID-09 | E11 登录顺序（事务外 code2Session→锁→查→判→建）、23505 新事务恢复、客户门禁矩阵含 `CUSTOMER_DISABLED`（AC-RB06/V4A） | Z-08/V31-04/V31-07 |
| EVID-10 | 旧入口 410 全矩阵（含真实 body 形状 AC-LEGACY-07/08/09 与 query 双查）与 shop/trade 保留写入回归（AC-LEGACY） | Z-02/V31-03 |
| EVID-11 | E2-V 同事务强制关开关 + payment 草稿同步 + 完整非密 payload/`active_revision` 指针 + **连续两次 E2-V、E2-V→E2-X、E2-V→E2-R→E2-P、E2-V→E2-P 无 23505** + F1/F2 栅栏逐实例直连证据 + 普通回滚（镜像/配置回退）演练记录；**SRE-T5/T6 增补（本版按 H-02/H-03 更正 env）**：Step 0 只读预检输出（含 `PAYMENT_GATEWAY=wechat` 显式核对）、Step 1 排空在途支付/退款外呼记录与放行证明、Step 2 的 409/超时/5xx 停止条件演练、Step 4 break-glass 演练（单事务关开关+bump+审计）、Step 7 回滚后 F2=off 与 shop/trade 写入验证、双实例/跨实例 15s 自动收敛实测、`PAYMENT_OUTBOUND_BREAKER=on`（`PAYMENT_GATEWAY=wechat`）DB/env 两模式下 prepay/退款 422 且 E15 回调 200/E14 真实查单（并附 `PAYMENT_GATEWAY=disabled` 401/假 Pending/422 对照） | Z-02/V31-04/SRE-T5/T6 |
| EVID-12 | b3 七函数改写前后 diff 与全绿日志、CI 新增 env 截图（`APP_ENV=development` 实际值）、生产判定 grep 证据 | Z-02/V31-07/非阻断 |
| EVID-13 | **EVID-13①**：P1 临时授权工单（含首次带外授权前给出的组/人员名单）、首次授权前「无组持码」检查输出、步骤 4 授予/步骤 11 收回 SQL 与审计（`permission_groups` 无 `updated_at` 的真实执行输出）、**步骤 10 `CUSTOMER_OWNER_GROUP` 授予及成员 bump 证据**；**EVID-13②**：太阳码 TTL/缓存 UPSERT、`/health/ready`（检查项名与无版本字段响应体）、metrics 三层探测原始输出与端口/网络策略、**`curl -I` 安全头（CSP/HSTS/nosniff）与 HTTP→HTTPS 跳转证据、`config_snapshot_version`/`config_snapshot_lag_seconds`/`settings_write_fence{mode}` 指标导出与 Prometheus 抓取/告警接入上线门禁证据（R9.1-6）**，以及 **P11 真实微信商户号 0.01 元（1 分）支付→查单→支付回调→退款→退款查询/退款回调全链路联调记录**（脱敏单号、金额分=1、状态流转、`config_version`、验签、幂等、审计；**沙箱/桩仅前置自测，不得替代**；V32-06/NB-15 + SRE-T7） | D-拍2/D-拍5/RN/V31-05/SRE-T2/T4/T7 |
| EVID-14 | **C3 隔离库 rewrap 演练（SRE-T8 扩展）**：独立 EVID，不再共用 EVID-08；含演练前置「新主密钥 N 部署为 active 且旧版本入 OLD_KEYS、全实例滚动重启并逐实例确认新环生效」；工具登记（**H-T8 唯一命令**：交付二进制 `b2b-secrets`——`crates/app/Cargo.toml` 注册 `[[bin]] name = "b2b-secrets", path = "src/bin/secrets.rs"`，镜像路径 `/usr/local/bin/b2b-secrets`；唯一 argv `b2b-secrets rewrap --target-key-version N --batch 200 --max-batch 1000 --include-drafts=true／false [--dry-run]`；旧稿 `secrets rewrap`、`b2b-secrets secrets rewrap` 等写法全部作废；运行 env、DB 权限、分批/断点续跑幂等、退出码、`--dry-run` 仅计数以修订书 §4 第 4 项为准）；默认 `--include-drafts=true` 行为；`--include-drafts=false` 仅当 `app_secret_drafts` 行数为 0；双表 `key_version <> :active` 计数为 0 且 `:active` 等于部署 active 版本；每条新 12 字节 nonce 与各自 AAD；旧密钥环解密失败向量、新环加密读写成功、跨实例抽样解密；最后才从 OLD_KEYS 移除旧版本并滚动重启验证 | C3/SRE-T8 |
| EVID-15 | **C4 PITR/备份恢复演练（SRE-T8 扩展）**：独立 EVID，不再共用 EVID-08；按 R5.2 Step 1–12 固定顺序执行并留证（唯一编号清单见 R5.2 Step 6 第 1–12 步，含 Step 7b；本表不复述步骤与箭头链）：含各步命令输出/核验结果、对账清单与结论、演练时间线与签字放行记录；并含备份基础设施（物理基础备份+WAL 归档/托管 PITR，现仅 compose 示例）上线门禁项（范围边界见 R3.9-10） | C4/SRE-T8 |

---

# R7. 交付顺序（M1–M4）与依赖

> 与修订书 §1.3 可并行范围、§7 C1–C8 门禁一一对应；本规格不创建仓库外的新工单系统，仅给顺序与验收物。

## R7.1 M1 — 阻断清零、签字与基线准备

| 步骤 | 内容 | 门禁/产物 |
| --- | --- | --- |
| M1-0 | **P14（唯一外部硬前置，V31-02；本版为残余条件并入配对版）**：当前修订书（AGENTS-R9-REV-20261228-01，版本见头部版本常量）与本规格文件完成 LEO/安全/运维三方对新版**一次性**签署（历史配对仅部分同意或条件未并入前不生效，现已被取代；外部签署不回填 md）；两份定稿 md 的 SHA-256 写入外部**当前 sidecar（见 §9.3）**/release manifest 并 `sha256sum -c` 通过；**在秘密编码开工前**按修订书 §6.4 把全部替换句段（R9 正文、`AGENTS.md:396` 局部句、`:397`、`:398` 与追加小节）精确合入仓库 `AGENTS.md`（M4 仅复核） | 外部签署版 + sidecar + EVID-01 归档；合入 commit SHA 记 EVID-01 |
| M1-1 | 本规格 **本版**（SRE-T1～T8 有条件同意并入配对定稿），逐条落地 `EVID-01-ops-signoff.md` 的 SRE-T1～T8 并保留 V33/V32 全部已闭合结论；与修订书 **本版** §3/§4/§5/§6/§7 对齐；仓库事实与文档断言经 `/tmp/factcheck_v35.py` 与 `/tmp/selfcheck_v35.py` 脚本化校验 | 本文件 + 当前修订书 配对（文件名版本对应 + 外部 manifest） |
| M1-2 | `git fetch origin main` 核对迁移末号（基线 0030，`EXPECTED_SCHEMA_VERSION=30`）；若主干已占 0031+，按 D14 整体顺延并同步所有行号/文件名引用 | 迁移号无冲突 |
| M1-3（签字前可并行，修订书 §1.3） | 纯静态 UI/原型、`shop/trade` 非密链路测试改造、太阳码非密参数与 scene 纯函数、CI env 预置（不合并秘密迁移） | 不触秘密表/端点 |
| M1-4（签字后；SRE-T2/T7 重写） | P1 首次带外授权的**准备与核验**：LEO 在首次执行前给出 `IMPL_GROUP` 具体组 ID/成员名单与 `CUSTOMER_OWNER_GROUP` 组 ID/Staff 名单（D-拍2）；运维**冻结并预演脚本参数**、核对名单、准备工单与审计模板——**本步不执行授权 SQL**；唯一首次实际授权在 **R5.1 步骤 4**（0031 迁移及无组持码前置检查通过后）执行，客户负责人组授予在 R5.1 步骤 10 执行，收尾收回在步骤 11（R1.3-4） | EVID-13①（名单/工单/预演记录；实际授权输出分别在 R5.1 步骤 4/10/11 归档） |

## R7.2 M2 — 数据层（C5/C6）

1. 0031（秘密闭集 6 名 + `app_secrets_meta` + 收权 + 0025 终态断言更新 + 终态 6 名闭集 DO 块断言与「无组持码」移入 `0031_upgrade_assert.sql`）、0032（草稿/版本/身份/公钥/诊断列）、0033（scene 列 `DEFAULT`+回填+两缓存表；不回改 0003）、0034（绑定表）；每迁移配终态 + upgrade 双断言，`EXPECTED_SCHEMA_VERSION=34`。
2. R2.5 GRANT 矩阵逐条落地；CI b3 step 注入 `PUBLIC_BASE_URL/IDEMPOTENCY_HMAC_KEY/APP_ENV`；授权变异测试（AC-CI-01④，变异运行/失败证据归 EVID-02）。
3. 验收（V32-04-B 拆分）：AC-RB02-01～05、**AC-CI-01 仅 ①②④**、AC-SUN2-01、EVID-02/03；**不含 AC-CI-01③（七函数依赖 M3 端点）与 EVID-12**，二者归 M3。

## R7.3 M3 — 领域、端点与前端联调（C2/C7/C8）

1. 快照持有者 + 单只读事务装配（R3.2）；改造 `customers.rs:129-145` 旁路与 `quote.rs:244-245`；下单锁顺序与门禁（R3.3/R3.8）；**跨副本自动收敛（≤5s 版本校验/后台轮询、≤15s SLA、`config_snapshot_version`/`config_snapshot_lag_seconds` 指标）**；**改造基线 `server.rs:119`（`axum::serve(listener, app)`，仓库无 ConnectInfo）为 `.into_make_service_with_connect_info::<SocketAddr>()` 并实现统一受信客户端地址提取器（R3.9-11：`TRUSTED_PROXY_HOPS`+右侧可信 CIDR 逐跳算法，AC-V4A-05）**；`ConfigSnapshot.gateway_disabled`（SRE-T4/T5/T6）。
2. E0 收口中间件（410 优先于认证；E0-3 字段裁决）；F1/F2 栅栏（应用中间件启动读取 env；网关原子 reload + 逐实例核验；无热加载）；E2-D/E2-P/E2-X/E2-R/E2-V（E2-V body 闭集 4 键、完整非密 payload、`active_revision` 指针、details 两键 `{field,reason}`）/E-IMP/E1/E4/E5/E6/E7/E8 与 E9/E10/E11/E14/E15；`PAYMENT_OUTBOUND_BREAKER=on` 最高优先出站熔断（独立 env，写入 `ConfigSnapshot.gateway_disabled`；`PAYMENT_GATEWAY` 保持基线三值）。
3. 草稿 5 行 AAD、attestations 5 键、公钥差集与双时间选 key、APIv3 previous、审计闭集与版本化 DTO、newtype、Debug 架构测试。
4. 太阳码 scene/缓存/单飞/限流；V4-A 登录与 23505 新事务恢复；readiness 边界（检查项 `database`/`schema`/`secrets`/`fence`；`max(version) >= EXPECTED`；secrets 两版本字段仅告警日志、响应体通用串；`fence` 恒 up；`/metrics` 三层）；新邀请恒写 `token+scene_key` 与 23505 有界重试（SRE-T1/T3/T4）。
5. 前端（`admin/`）：草稿/发布页、状态卡、强密码弹窗、attestations 勾选（键名与 R3.5 一致）、旧 `/miniprogram`、`/map` 页面改为新草稿入口或按方案 A 只读提示；`/shop` 支付组表单下线（保留 shop/trade）。
6. 验收：R6 除上线演练外全部 AC（**含 M2 移来的 AC-CI-01③ 七函数 `--include-ignored` 全绿**，V32-04-B；**SRE-T1～T7 增补子例**：AC-SUN2-01/AC-RB02-01/AC-CI-01④、AC-RB07-02/03/E12、AC-V4A-05/AC-RB03-01、AC-RB01-01/02/AC-E2V-01、AC-SNAP-02）+ EVID-04～09、EVID-11（应用侧回滚/栅栏/收敛/熔断自动化）与 **EVID-12**（b3 七函数改写 diff/全绿日志、CI env 截图、接收者无关负向 grep 证据）。
7. **运维工具登记（H-T8：`b2b-secrets` rewrap 唯一命令与落点）**：本包交付 `b2b-secrets` 单一二进制——在 `crates/app/Cargo.toml` 新增 `[[bin]] name = "b2b-secrets", path = "src/bin/secrets.rs"`（基线该文件仅有 `b2b-app`/`b2b-migrate` 两个 bin，`crates/app/Cargo.toml:10-16`，**不存在「既有运维 CLI」可并入**），镜像内路径固定 `/usr/local/bin/b2b-secrets`；**唯一命令**：`b2b-secrets rewrap --target-key-version N --batch 200 --max-batch 1000 --include-drafts=true|false [--dry-run]`（`rewrap` 为唯一子命令；旧稿 `secrets rewrap`、`b2b-secrets secrets rewrap` 等写法全部作废）；运行 env 仅 `DATABASE_URL`（双表 SELECT + 密文/版本列 UPDATE 最小角色）、`APP_SECRETS_MASTER_KEY`/`APP_SECRETS_MASTER_KEY_VERSION=N`/`APP_SECRETS_OLD_KEYS`；不是 Web 端点；分批默认 200/上限 1000、断点续跑幂等、退出码 `0/1/2/3`、`--dry-run` 仅计数，细节以修订书 §4 第 4 项为准，演练证据归 **EVID-14**。

## R7.4 M4 — 联调、迁移上线与收尾（C3/C4）

1. 隔离库 rewrap 演练（先全实例切新 active 环再重加密；含 `--include-drafts` 默认、双表计数归零、工具契约与续跑幂等）→ **EVID-14**；PITR runbook 演练（按 R5.2 Step 1–12 固定顺序执行，不复述步骤）→ **EVID-15**；普通镜像/配置回滚与 F1/F2 栅栏逐实例核验、跨实例自动收敛、break-glass → **EVID-11**。**边界（SRE 条件）**：生产 Prometheus/Alertmanager、告警接收渠道与物理备份/WAL 归档基础设施尚未部署，属运维上线门禁与证据要求（R9.1-6、P10、EVID-13②/15），**不扩为本包编码范围**。
2. 严格按 **R5.1 唯一顺序（历史版本：P10 前置 + 步骤 0–11，与本条逐字一致）**：**P10 已完成并归档 EVID-13②（SRE-T7：先于步骤 1 消费 `PUBLIC_BASE_URL`/注入密钥/解栅栏/发布支付）** → ① 入口/网关先置 `SETTINGS_WRITE_FENCE=rolling`（网关原子 reload；旧镜像仅网关执行）→ ② 注入生产密钥环/独立 HMAC/`PUBLIC_BASE_URL`（canonical 通过）/`TRUSTED_PROXY_HOPS` 并逐实例确认 → ③ 单执行者 `b2b-migrate` 迁移 0031–0034 + 全部终态 verify（含 `0003_catalog_pricing_assert` 原样；`max(version)=34` 且 1..34 完整）→ ④ P1 带外 SQL 首次授权（前置检查无组持码；直连 DB 不经 HTTP 栅栏；M1-4 不执行）→ ⑤ 新镜像滚动（逐实例 ready 200、`fence` detail=rolling）→ ⑥ 冒烟（ready/E11/E15/新邀请写；**栅栏 on 时 E0 等配置写先验 503**）→ ⑦ 栅栏 off（网关原子 reload + 逐实例滚动重启 + 直连核验）并验 **E0 未认证 410**（410 断言在 off 之后）→ ⑧ 录草稿/发布（首绑保持 `online_pay_enabled=false`）→ ⑨ 受控开启（仅批准测试客户/维护窗口）经 E2-P 显式开开关 + P11 真实商户 0.01 元全链路；失败立即回置 false 并中止放行 → ⑩ `CUSTOMER_OWNER_GROUP` 授予（带外脚本+审计+bump）→ ⑪ P1 收尾。旧稿「F1 在迁移之后」「栅栏 on 时先验 410」「P10 可在 R5.1 之后」「P11 沙箱可替代」均作废。
3. **P10 结果复核/留证（SRE-T7 重排）**：P10 清单（R9.1-4：正式域名/证书责任、TLS/CSP/HSTS/nosniff 与 HTTPS 跳转 `curl -I`、回调可达且不被网关拦、出口 IP、可信代理拓扑与直连限制、`/metrics` 三层、环境隔离、`PAYMENT_API_BASE` 官方域名、监控接入）必须在 R5.1 步骤 1 之前完成并归 EVID-13②；本条只做上线前**结果复核与留证**，不得在此首次补做 P10。E2-D/E2-P 录入与首绑（**R5.1 第 8 步**；首绑保持开关 false，不得在此打开 `online_pay_enabled=true`）；E4/E5；**P11 真实 0.01 元全链路、受控开启与失败回关在 R5.1 步骤 9**（真实商户号 0.01 元支付+退款，删「沙箱或小额」稀释，证据归 EVID-13②）。
4. P1 收尾事务（R1.3-4；SRE-T7：客户负责人组授予在第 10 步、收尾在步骤 11）：撤 `IMPL_GROUP` 权限（SQL 不写 `permission_groups.updated_at`）、按 Staff identity_id UPSERT bump、一条 `permission.change` 审计、SQL 复核；客户负责人组持码验证（确认仅 `CUSTOMER_OWNER_GROUP` 持码）；证据归 EVID-13①。
5. **（V31-02：合入动作已提前到 M1-0，本步不再执行合入；V32-06-B 扩大复核面；本版配对见头部版本常量）** M4 复核仓库 `AGENTS.md` 与**当前修订书（版本见头部版本常量）** §6.4 **全部替换项**逐字一致：R9 正文替换、**`AGENTS.md:396` 的 `permission.change.denied` 局部句替换为 `permission.change`（`result="failed"`、`change="grant_delegation_denied"`）**、`:397`、`:398` 整条替换与文末追加小节；并全文件 grep 确认生效条款中**无 `permission.change.denied` 残留**（仅允许在修订书/规格的废弃说明与 CI 守卫语境出现）；合入 commit SHA 与 EVID-01 记录相符。若发现漂移，按差异修正流程另开小提交并在 EVID-01 追加说明，不得在 M4 才首次合入（秘密编码开工前必须完成）。

---

# R8. 决策表 D1–D15（历史版本全部已定或带默认；无「自行猜」项；V31 勘误已并入 D2/D6/D8 与拍板4）

| 决策 | 历史版本状态 | 唯一口径落点 |
| --- | --- | --- |
| D1 权限与首授 | **已定（D-拍2 细化）** | 新码 `settings.credentials.manage` 入权限常量与敏感集合、不入 bootstrap 可授清单、迁移不回填；P1 仅冻结角色/责任人/收尾流程，具体组 ID 与名单首次带外授权前给出（R1.3、R7.1-M1-4）；长期托管须客户书面授权 |
| D2 env/DB 优先级、熔断、导入 | **已定（Z-02 收紧回滚；SRE-T6 明确熔断；本版按 H-02/H-03 更正 env）** | `payment_source_mode` 迁移默认 `'env'`（保护现网）；E2-P 成功置 `'db'`；db 失败不自动回退；手动回切唯一入口 E2-V，**同事务强制 `online_pay_enabled=false`**（R5.2，含完整非密 payload 与 `active_revision` 指针）；**出站熔断由独立 env `PAYMENT_OUTBOUND_BREAKER=on` 触发（闭集 `on/off`，默认 `off`），DB 模式下同样最高优先并写入 `ConfigSnapshot.gateway_disabled`；语义＝拒新 prepay 与新渠道退款发起（422 `PAYMENT_CAPABILITY_NOT_READY`），保留 E15 验签回调/入账与 E14 查单/对账（真实 `WechatpayClient` 仍装配）**；`PAYMENT_GATEWAY` 维持基线三值 `local/disabled/wechat`，生产必须显式 `PAYMENT_GATEWAY=wechat`（未设/留空默认 `Disabled`），`PAYMENT_GATEWAY=disabled` 装配 `DisabledGateway` 的完整禁用副作用（回调 401/查单假 Pending/prepay 与退款 422 `AppError::PaymentChannelDisabled`）按 R3.2.2-6 披露，不得当作出站熔断；E-IMP 只进草稿 |
| D3 生效方式 | **已定** | 不可变 `ConfigSnapshot` + 持有者原子替换 + 每请求 lease；发布/E2-V/reload 后替换；全局版本仅 `shop_settings.version`（R3.1.5/R3.2）；无「保存重启」常规路径 |
| D4 支付 AppID 是否独立 | **已定并被 D15 收敛** | `effective_appid = wechat_pay_app_id 非空 ? 它 : miniprogram_app_id`；仅初始化状态可首绑覆盖，锁定后不可改（R3.3） |
| D5 验签模式与公钥轮换 | **已定（Z-07 重写）** | `wechat_platform_keys` 差集规则（R3.4.3）；双条件选 key（窗口按回调时间戳 + 300s 容差）；默认退役窗口 24h、可缩短、上调硬顶 72h（>24 需 `extended_retire`）；APIv3 previous 服务端托管、窗口 1–24h 默认 24（R3.4.4） |
| D6 token/码图存储 | **已定（RN-10/11；V31 非阻断冻结锁路径）** | `wx_token_cache` PK=app_id + 指纹列 + 密文；单飞唯一采用**事务级 `pg_advisory_xact_lock` + `lock_timeout='8s'`**（不再保留会话级优先的二选一表述）+ 锁内 double-check；token 行 UPSERT 冲突保留原 `created_at`，太阳码重生成同语句刷新 `created_at/expires_at`；`wx_sun_code_cache` bytea 正缓存、双 MIME、键=canonical sha256；两表 b2b_ro 无权（R2.3/R2.5/R3.7.5） |
| D7 连通性测试形态 | **已定（RN-12）** | 存草稿→测草稿（E4）；仅显式 `checks=["c5"]` 允许 `settings.manage` 且仅 active；`target=draft`+c5 → 422 `REQUEST_FIELD_UNKNOWN`；外呼全绿不是发布门禁（R1.1/R4.1） |
| D8 秘密入库合规条件 | **已定（Z-01 闭环；V31-02/V32 勘误配对；历史版本→历史版本）** | 唯一条件清单为 AGENTS-R9-REV-20261228-01 **历史版本** §7 C1–C8（EVID 引用以本规格 R6.3 的 01～15 为准：C3→EVID-14、C4→EVID-15、C5-6→EVID-02（含 CI 授权变异）、C5 攻击证据→EVID-03）；旧「四/六条件」提法全部废止；未签字走该文件 §8（0400 需先完成 §8.5 书面范围决策，专版另行编号；本版配对（见头部）/历史版本版本号已被各勘误配对版占用，0400 专版不得再称这些版本号）；旧 `/miniprogram`、`/map` 入口口径：**GET 保留只读掩码视图、PUT 410 `SETTINGS_LEGACY_WRITE_REMOVED`**（V31-03 文案修正，非「全方法 410」；E0-1/E0-2 未认证也 410，V32-04-D） |
| D9 信息架构 | **已定（默认）** | 增强现有支付/小程序两页 + 页首状态卡，不新建一级总览；统一入口需求另走设计变更，不阻塞本包 |
| D10 多环境策略 | **默认已定，运维确认项不阻塞编码** | 生产独立 DB/商户号/AppID/`PUBLIC_BASE_URL`、显式 `PAYMENT_GATEWAY=wechat`（未设/留空即默认 `Disabled` 的陷阱由 P10 核对）；环境套数、正式域名清单、TLS 责任、出口 IP、CSP/HSTS/nosniff 与 HTTP→HTTPS 跳转、可信代理拓扑与 `TRUSTED_PROXY_HOPS`、`/metrics` 公网拦截与内网抓取、监控接入（R9.1-6）为 **P10 上线前确认（R9.1-4，修正旧错引 R9.2，SRE-T7）**；P10 必须在 R5.1 步骤 1 之前完成；共用商户号回调分流不做 |
| D11 太阳码默认与 scene | **已定（D-拍5 覆盖残余待定）** | 22 字符 base64url + `s=` 前缀 + 预览常量；**TTL 固定 30 天=2592000 秒，无运营配置/DTO/UI**；width 430、黑码不透明、`release`（非生产 trial）；保存相册默认不做 |
| D12 V4-A 排期与账号模型 | **已定（Z-08 修正；SRE-T7 统一 P11 口径）** | 同窗口交付 code2Session+`wechat_user_bindings`+payer；最小写集 users+customer identity+binding，不建 customers、不自动 approved；支付硬门禁只认 active；**0.01 元真实联调为 P11 唯一口径（真实微信商户号 0.01 元支付+退款全链路，R5.1 步骤 9；沙箱仅前置自测不替代）** |
| D13 双人复核/审计外发 | **默认已定** | 单人强密码 + 全量版本化审计 + 指标告警；不做双人审批与 SIEM 外发端点；若 LEO/合规另提，立专项（独立权限与 DTO 评审） |
| D14 迁移编号协调 | **已定** | 0031–0034 顺序；开工 rebase，被占则整体顺延并同步 `EXPECTED_SCHEMA_VERSION`（现 30）、verify 双文件与本规格引用；不与他人迁移合并 |
| D15 商户身份是否允许热切换（RB-04） | **已定（D-拍3 首版收敛）** | 有 succeeded 微信支付即永久锁定（409 `PAYMENT_MERCHANT_IDENTITY_LOCKED`）；初始化四前置 + advisory 锁内一次绑定；**绑定后 query/refund/回调统一当前同身份快照 lease，删除按单历史密钥 lease 与 payments 身份列**；退款集合按真实 CHECK（无 closed）且限 `channel='wechat'`（R3.3、AC-SNAP-05⑤、AC-RB04-04） |
| 拍板1 批准口径 | **已定** | 三方（LEO/安全/运维）签字生效；后端/设计知会不阻断；有条件同意须并入正文升版再确认（修订书 §1.2） |
| 拍板4 旧入口 | **已定（方案 A 标签统一；V31-03 按真实 body 勘误）** | A=写收口（本包实现）：`/miniprogram`、`/map` **GET 保留只读掩码视图、PUT 一律 410**；`/shop` 的 GET 保留，PUT 仅在真实嵌套 body `{group,values,clear}` 为 shop/trade 非密形状时保留直写，命中 `body.group=payment`/query `group=payment`/`body.values` 支付键（含 `wechatpay_` 前缀）/`body.clear` 秘密名任一即 410 且零部分写入；高德两密钥作为独立 `map` 秘密组进草稿闭集（5 行）；B=转调草稿仅历史标签，本包不实现（R1.4、R2.2.2、修订书 §6.1） |
| 拍板6 0025 断言 | **已定（Z-03 选 a）** | 更新终态 `0025_admin_settings_and_secrets_assert.sql` 为新不变量；`0025_upgrade_assert.sql` 保留阶段历史语义；修订书 C5 同步 |

---

# R9. 仍必须 LEO 拍板/行动项（截至 历史版本；V32-01～06、V33-01～05 为工程勘误，SRE-T1～T8 为运维有条件同意并入项，均未新增业务拍板项）

## R9.1 阻断或上线前必须由 LEO（含三方）完成的动作

1. **P14 签字动作（唯一开工硬前置，Z-01/V31-01/V31-02/V32/SRE；本版状态更新）**：组织 LEO/安全/运维在当前修订书 AGENTS-R9-REV-20261228-01 §9.1 的外部签署页/PDF/电子签，对 **本版配对（见头部版本常量）一次性配对签署**。现状：LEO 与安全评审负责人曾对早期配对「同意」；运维/SRE 为「有条件同意」并经历复评（SRE-T1～T8 与 H-T2/H-T4/H-T5/H-T6/H-T7/H-T8，`EVID-01-ops-signoff.md` 与 `EVID-01-ops-signoff-v2.md`），残余 C-1/C-2/N-C1 已并入本版，故须**三方对新版重新确认（运维补签「同意」、LEO/安全对新哈希书面回复或重签）**后 C1 方齐备（修订书 §1.2-2）；**不得回填 md 签字栏或 hash**；完成现行两份 md 的外部**当前 sidecar（见 §9.3）** sidecar/release manifest 归档（EVID-01，旧配对 sidecar 留存），并在**秘密编码开工前（M1-0）**按修订书 §6.4 合入 `AGENTS.md`（M4 仅复核）。后端/设计知会签收并行即可。
2. **P1 名单（D-拍2 的剩余动作，不阻塞编码但阻塞首次带外授权执行）**：在首次带外授权执行前提供 `IMPL_GROUP` 具体组 ID/成员名单与 `CUSTOMER_OWNER_GROUP` 组 ID/Staff 名单、收尾责任人；逾期未给则不得执行授权，编码与 CI 用参数化 `group_id` 继续。
3. **首绑环境事实书面确认（D15 适用前提，运维+LEO；NB-11：本项是首绑上线前检查，不是编码开工前置，M1–M3 编码不得被其阻塞）**：生产首绑执行前以只读 SQL 确认目标环境不存在 `channel='wechat' AND status='succeeded'` 的历史支付（R3.3.1-1）。若**已存在**成功微信交易，则本规格的「初始化首绑 + 无历史密钥 lease」路径不适用，不得自行放宽锁定或新增按单密钥表；须由 LEO 按迁移/事故专项拍板（可能触发数据模型与托管范围升版重签）。
4. **P10 生产环境信息与部署前置（上线门禁，不阻塞 M1–M3 编码；SRE-T7 前移至 R5.1 步骤 1 之前，必须全部完成并归档 EVID-13②；本版按 H-03 更正取值）**：正式 `PUBLIC_BASE_URL` 域名（https、canonical 443）、环境套数与 DB/商户号/AppID 隔离、`APP_ENV=production`、**`PAYMENT_GATEWAY=wechat` 显式取值（闭集 `local/disabled/wechat`，严禁 `off`；未设/留空默认 `Disabled`）与 `PAYMENT_OUTBOUND_BREAKER=off`（闭集 `on/off`）**、`PAYMENT_API_BASE` 官方域名、TLS 证书签发/续期/更换责任、外部网关下发的 HTTP→HTTPS 跳转与 CSP/HSTS/nosniff 响应头（R3.9-9，`curl -I` 留证）、微信/高德回调公网可达且 `/api/v1/callbacks/` 不被网关拦、服务器出口 IP 白名单、可信代理拓扑与 `TRUSTED_PROXY_HOPS` 取值及「公网不可直达 Nginx 80/app 8080」网络策略、`/metrics` 三层探测证据（R3.9-7）、**只读商户证书 PEM 路径 `WECHATPAY_MERCHANT_CERT_PATH`（0400；Step 0 证书序列号/公钥比对输入，应用不消费，H-T5）**。
5. **P11 真实联调窗口（上线门禁；SRE-T7 恢复唯一口径）**：真实微信商户号、平台证书、**真实 0.01 元（1 分）支付+退款全链路联调窗口**（登录→下单→prepay→真实扣款 0.01 元→E14 查单→E15 支付回调→退款→退款查询/退款回调）与微信回调可达性（公网 HTTPS）；受控开启步骤与失败回关见 R5.1 步骤 9；**删除「沙箱或真实/真实或沙箱/小额」稀释——沙箱/桩仅作前置自测，不得替代真实 0.01 元 P11 放行**；证据归 EVID-13②。
6. **监控与备份基础设施上线门禁（SRE 条件边界；不扩为编码范围）**：生产 Prometheus/Alertmanager 与告警接收渠道尚未部署（`docs/G5-5-监控与告警运维手册.md:16,32-35,140-144` 的 `oncall-placeholder`），物理基础备份+WAL 归档/托管 PITR 能力现仅 compose 示例。上线前须作为门禁交付并归档：① 抓取目标 `job=b2b-app-metrics` → 内网 `METRICS_BIND_ADDR:9090/metrics`；② 指标名 `b2b_health_ready`、`settings_write_fence{mode}`、`settings_legacy_denied_total{route,reason}`、`config_snapshot_version`、`config_snapshot_lag_seconds`、`settings_secrets_missing_key_versions`、`payment_gateway_disabled`（标签禁含秘密/个人数据）；③ 告警规则（ready 失败、`config_snapshot_lag_seconds>15`、缺密钥版本、栅栏超时未撤、熔断开启）接入值班渠道并**替换 `oncall-placeholder` 为真实接收人**，附测试告警触达截图；④ 备份/PITR 能力清单与恢复演练见 EVID-15。证据归 EVID-13②/EVID-15；应用侧只负责导出指标与结构化日志，不在本包编码范围内部署 Prometheus/Alertmanager/备份系统。

## R9.2 仅当 P14 未签字而选择 0400 兜底时才需要的 LEO/安全决策（修订书 §8.5）

签字成功路径下**不需要**以下决策；若触发 0400，须先书面拍板并出**另行编号的条件性 0400 专版（例如 历史版本/`0400-spec-v1` 或独立专版号；V33 后 历史版本已被本次勘误配对版占用、本版配对（见头部） 亦为历史号，禁止再出「本版配对（见头部）/历史版本（0400 专版）」造成重号）**再开工：

1. 非密太阳码参数与 scene 解析是否同窗口交付；
2. `shop/trade` 旧写入与高德非密/文件 provider（0400 受控文件挂载，需新增启动只读 provider）的保留范围；
3. V4-A 登录与在线支付是否同窗口交付（否则生产 `online_pay_enabled` 保持 false，走 COD/线下）；
4. 0031–0034 对象保留/延期/合并方式（安全确认）。

## R9.3 已有安全默认、不构成开工前拍板的事项（复审报告 §五-B 核对同意）

P2/P3/P4（密钥轮换周期与告警阈值）、P5（公钥窗口默认 24h/硬顶 72h）、P7（备份保留周期）、P8（审计留存与告警通道）、P9（限流阈值细化，本规格已冻结密码 10+1、E11 30/60s、E9 60/min、E10/E14 30/min 等首版值）、P12（前端视觉走设计评审，不改变契约）、P13（灰度比例与观察时长）；以及 D9/D10/D13 的默认值。实施中若要改变这些默认中的**安全语义**（如延长 72h 硬顶、新增审计外发），必须升版规格/修订书，不得在代码中静默调整。

## R9.4 本规格的未验证项（如实声明）

历史版本基于分支 `trae/agent-54ed5b2027dad13d` 工作区 HEAD `abd9bed` 的静态核验（v32 评审基线 `3ce24e3f3aa9fa65be615c3e56fc79bf8dc57f94` 为其可达 commit；V33 报告沙箱为另一工作区 `FuJiaBio_distributor_Mall_261117-k4ngu4u0`@`3ce24e3`，运维意见沙箱为 `FuJiaBio_distributor_Mall_261117-23lwbzpa`@`c475c02`，三库代码事实经 `/tmp/factcheck_v36.py` 脚本化逐项断言一致；历史版本另按 `config-center-v35-security-check.md` H-01～H-05 与 §三 附注逐项勘误并新增六条自动交叉校验）：未运行 `b2b-migrate`、未做真实 `SET ROLE b2b_ro` ACL 攻击、未跑 `b3_settings_credentials`/全量 `cargo test`、未请求微信/高德接口、未执行 rewrap/PITR/回滚演练。`app_secrets_meta` 的 definer 权限、0025 终态断言必红与改写后转绿、b3 七函数改写点、`principal_auth_version` UPSERT 行为、advisory lock 与 SQLSTATE 映射、`'9999-12-31 23:59:59+00'` 哨兵的 sqlx 解码、紧急退役 CHECK 放行均需在隔离真库以 EVID-02/03/08/12 实测闭环（V31 复审报告 §七同列未验证项）。**历史版本新增未验证项（SRE 条件）**：迁移 0033 的列默认表达式（DEFAULT）在真实 PG 上 `0003_catalog_pricing_assert` 原样通过、`lock_timeout` 行为、文档引用的 `0003_catalog_pricing_assert.sql:113-126`/`customers.rs:1181-1215`/`migrate.rs:27-28,192-210`/`pg.rs:241-255`/`core/health.rs:17-22,52-66`/`state.rs:1172-1224`/`deploy/nginx/nginx.conf:17-26,36`/`10_bootstrap_roles.sh:43-45`/`server.rs:119`/`local.rs:338-380` 行号均只做静态脚本断言，未运行任何迁移、rewrap、PITR、真实支付或生产网关/监控/备份设施验证。

---

# R10. 索引：Z 落点、RN 冻结值与版本对照

## R10.1 Z-01～Z-08 落点章节（回报用）

| 阻断 | 主题 | 本版落点（含 V31/V32/V33 勘误；SRE-T1～T8 增量见 R0.8/R10.8） | 关键 AC/证据 |
| --- | --- | --- | --- |
| Z-01 | 签字前置与几方生效互斥 | R0.2 拍板1；R0.5 V31-01/02；R0.6/R0.7/R0.8 V32/V33/SRE 配对升版；R7.1 M1-0；R8 拍板1；R9.1-1；当前修订书 §1.2/§9 全文（无循环 hash） | AC-RB07-01；EVID-01 |
| Z-02 | 旧路由/回滚开关/测试门禁未闭合 | R1.4（方案 A=写收口，V31-03 真实 body 判定）；R1.5（F1/F2）；R2.6（CI env=`development`+b3 七函数）；R5.2（E2-V 同事务强制关开关+草稿同步）；R4.1 E0/E2-V | AC-LEGACY-01～09、AC-RB01-01～04、AC-CI-01、AC-E2V-01；EVID-10/11/12 |
| Z-03 | 0025 断言互斥与 GRANT 不齐 | R2.1.3/R2.1.5（终态改 + upgrade 保留）；R2.5 唯一矩阵；R8 拍板6；修订书 C5 | AC-RB02-03～05；EVID-02/03 |
| Z-04 | 契约/schema/指针/审计互斥 | R2.2.1/R2.2.3（唯一 `shop_settings.version`+group_state 为 draft 真源+只增 revisions，删三套指针与 `payment_config_meta`，V31-04 删 `settings_drafts` 冗余列）；R3.1.5（`group/groups` 唯一跨组契约）；R3.5（attestations 5 字符串键）；R3.6（审计闭集+版本化 DTO+`reason_code`）；R4.0（一码一 HTTP+details 实际序列化形态：非行级两键、行级整数 `index`、无 `index:null`；顶层 `current_draft_revision`/`current_version` 为 R4.0.1 显式登记的可选扩展键）；R4.2（信封修正） | AC-RB03-01～07、AC-ATTR-01～04、AC-AUDIT；EVID-04/05 |
| Z-05 | 历史密钥 lease 与 DDL 互斥 | R2.2.5（删假列，仅留诊断 `config_version`）；R3.3（四前置首绑+当前同身份 lease+下单锁顺序）；R3.3.4（回调同 lease）；**重写 AC-SNAP-05⑤、AC-RB04-04** | AC-SNAP-05①～⑤、AC-RB04-01～06；EVID-06 |
| Z-06 | 草稿 field/AAD/修订书三方不一致 | R2.2.2（DDL CHECK 闭集 5 行）；R3.1.3（AAD 常量表+禁动态拼接）；R10.2；修订书 §3.2 同表（`"group"` 加引号） | AC-DRAFT-01～04；EVID-07 |
| Z-07 | 公钥差集/窗口锚点/双时间/AC 悬空 | R2.2.4（**V31-06：有限哨兵 `9999-12-31` 替代 infinity、删 serial、放宽 ck_wpk_window**、列级 GRANT 禁改锚点）；R3.4.3（差集伪代码+双条件选 key+注入 Clock）；R3.4.4（previous 锚点） | AC-KEYS-01～08（补齐原悬空 05 与 06/07/08）；EVID-08 |
| Z-08 | 登录身份顺序与 23505 恢复 | R2.4（0034 绑定表 GRANT）；R3.8.1（**V31-07：事务外 code2Session→锁→查→判→建**；disabled 403；23505 新事务重查 ≤3）；R3.8.3（客户门禁 7 行含独立 `CUSTOMER_DISABLED`+双开关）；会话字段统一 `view.session.identity_id` | AC-RB06-01～06、AC-V4A-01～07；EVID-09 |

## R10.2 RN-01～RN-15 冻结位置与首版值

| RN | 冻结结论位置 | 首版唯一值/动作 |
| --- | --- | --- |
| RN-01 双守卫/审计动作 | R1.1、R3.6.2 | Staff + `settings.credentials.manage`；委派非 Staff 写 `permission.change`(failed, grant_delegation_denied)；端点守卫写 `access.denied` |
| RN-02 clear 闭集/confirm | R3.1.2、R4.2.1 | 5 个 `*_clear`（含 `api_v3_key_clear`，删 previous_clear）；敏感写 confirm+密码+幂等 |
| RN-03 草稿名/AAD/重加密 | R2.2.2、R3.1.3 | 5 个 `(group,field)`；固定 AAD；发布解密换新 nonce 以 active AAD 重加密 |
| RN-04 rewrap | 修订书 **当前配对版本 §4 第 4–6 项**（rewrap 顺序前移「新 active 密钥环全实例生效」；SRE-T8） | `--include-drafts` 默认 true；仅 active 模式要求草稿表空；删旧 key 前双表计数为 0 且 `:active`=部署 active 版本；工具契约（bin/权限/分批/续跑/退出码/dry-run）见当前修订书 §4 |
| RN-05 APIv3 previous | R3.4.4 | 服务端托管；无 HTTP previous 字段；窗口 24h（1–24）；轮换重锚 |
| RN-06 审计 newtype/DTO | R3.6 | MaskedTail `^\*{4}[A-Za-z0-9]{4}$`；channel_code 容 `-1`；`settings.config.gate_blocked{reason_code}`；动作闭集 16 行；读侧 legacy_unparsed |
| RN-07 Debug/URL | R3.4.6、AC-DEBUG-01 | 词根扩 `private_key/api_v3_key/apiv3`；快照手写 `<redacted>`；URL 去 query；不做无盐哈希 |
| RN-08 公钥双时间 | R3.4.3、AC-RB04-06/AC-KEYS-08 | `not_before <= ts < retired_after` 且 `abs(now-ts)<=300s`；status='active' |
| RN-09 scene/预览/键 | R2.3.1、R3.7.1-3 | 回填固定 base64url 公式（禁 lower）；0033 列 `DEFAULT` 同公式（旧式 INSERT 仍 00000，SRE-T1）；新代码恒写 `token+scene_key` 与 23505 有界重试；预览常量特判 404 优先；cache_key 64hex；line_color 归一化 7 字节小写 |
| RN-10 token 单飞 | R3.7.5、AC-SUN2-06 | PK app_id；**事务级 `pg_advisory_xact_lock`+`lock_timeout='8s'`（历史版本唯一冻结）**；锁内 double-check 含 token 值不同；指纹不匹配不用；解不开 miss；UPSERT 冲突保留 `created_at` |
| RN-11 E10 归属/MIME | R3.7.4、AC-SUN2-03/04 | 严格 Salesperson 本人；不存在/非本人统一 404 且先于冷却；png/jpeg CHECK 与 magic 校验 |
| RN-12 E4/E5/reload | R1.1、R4.1 | c5 降权且仅 active；`target=draft`+c5 → 422 `REQUEST_FIELD_UNKNOWN`；E6 无阻塞 CAS |
| RN-13 E11 结构/限流 | R3.8.1 | `code?/phone?` 字段均可选但**仅 phone（含空 body）所有环境一律 403 `AUTH_MINI_PHONE_LOGIN_DISABLED`**（V32-05-C）、有 code 坏码 401 不回退；30/60s+in-flight 100+同 code 去重；非生产桩仅认 `test:` 前缀 code，环境判定统一调 `Environment::is_production()`（接收者不限）；顺序：事务外 code2Session→xact 锁→纯计算 P→查绑定→按 P 查 users→查 identity→分支→最小写集；23505 按约束名分流 |
| RN-14 E2-V/E2-R/URL | R3.1.4、R3.1.5、R4.2.3、R5.2 | E2-V body 闭集恰 4 键（`Idempotency-Key` 仅头）+ 强制关开关 + 写 `settings_revisions`（`revision_no=max+1`、完整非密 payload、`active_revision` 指向新行）+ 草稿同步；E2-R 生成草稿不激活；E2-P 不再写 `active_revision=draft_revision`；URL canonical 用解析器（`:443`/尾 `/` 归一）；端口 1–65535 |
| RN-15 信封/限流统一 | R4.0、R3.7.4 | details 数组；密码 422/429；E14/E10 统一 30/min；E9 no-store；E12 metrics 内网 |

## R10.3 v3 → v3.2 主要删除/替换对照（合并重写，非补丁；v3.1→v3.2 的 V31 勘误另见 R0.5/R10.4）

1. 删除 v3 中「按优先级自己猜」的互斥段落：密码错误 403 vs 422（统一 422 `VALIDATION_FAILED`）、`details` 对象 vs 数组（统一数组）、草稿保存是否递增全局版本（统一不递增，仅 `expected_draft_revision` CAS）、发布后草稿行去留（保留 `draft_dirty=false`，重复发布 unchanged 幂等）、E14 60 vs 30/min（统一 30）、TTL 300–2592000 可配 vs 固定 30 天（统一固定）、公钥用 `now()` vs 回调时间戳（统一双条件）、APIv3 previous 手填 vs 服务端托管（统一后者）、attestations 布尔对象 vs 字符串数组（统一 5 键）、`group` 自动并入 vs 显式 `groups`（统一显式）。
2. 删除不存在的引用：`payment_config_meta` 表、`payments` 的 mchid/appid/serial/config_revision 列、`idempotency_records` 表（真实为 `idempotency_keys`）、`crates/workflows/src/payments/customers.rs`（真实旁路为 `crates/adapters/src/repositories/customers.rs:129-145`）、`session.active_identity_id`/`session.identity_id` 直取（统一 `view.session.identity_id`）、`v4a_login_ready` 异名（统一 `wechat_login_v4a_ready`）。
3. 删除被推翻的业务旧文：「按单历史密钥 lease」「旧商户回调验签成功」「`PAYMENT_MERCHANT_SWITCH_BLOCKED`」「`PASSWORD_INCORRECT` 403」「`UNKNOWN_ATTESTATION/ATTESTATION_REQUIRED`」「`settings.payment.gate_blocked{reason}`」「`settings.config.source_reverted`/`shop.revert_env`」「`permission.change.denied` 独立动作」「notify_url 只留 host、mch_id 掩码」「运营可配太阳码 TTL」「0025 assert 保留 true 期望」。
4. 保留并对齐基线事实：迁移末号 0030 与 `EXPECTED_SCHEMA_VERSION=30`（本包到 34）、路由真实路径（`/api/v1/callbacks/wechatpay/order|refund`、`/invites/{token}/resolve`、`/admin/audit-logs`、根 `/health/*`、独立 `/metrics`）、0025 DDL 与 GRANT 现状、`principal_auth_version` 以 identity_id 为 PK 与现码 UPSERT 原语、`refunds` 真实状态 CHECK（无 closed）、`b2b_ro` NOLOGIN。
5. 两个「R9」消歧：仓库规则「AGENTS.md R9（密钥不入库）」的修订文件现行配对版是 **AGENTS-R9-REV-20261228-01 v1.4（SRE-T1～T8 有条件同意并入配对版；v1.3 仅 LEO/安全同意、运维有条件同意未并入，v1.2/v1.1/v1.0 均已被取代）**；本规格章节「R9」是「待 LEO 拍板项」。二者同名异指，引用时必须带文件名或「规格 R9 / 修订书 §x」前缀；v3 草案、AGENTS v0.9/v1.0/v1.1/v1.2/v1.3 与 spec v3.1/v3.2/v3.3/v3.4 均仅作历史追溯，不得作为生效文本引用。

## R10.4 V31-02～V31-07 落点索引（v3.2 历史勘误索引；V32-01～06 增量落点见 R10.5；行号以最终文件 grep 为准）

> 本表记录 V31 勘误在 **v3.2/v1.1** 当时的落点，作为历史映射保留；其中被 V32 修订推翻的表述（如 `index:null`、phone-only 仅生产 403、E0 认证先后、CI grep 写法、EVID-02/03 归属等）一律以 R0.6 总表与 R10.5 的 v3.3/v1.2 落点为准，不得据本表回退；**V33 定向勘误的 v3.4/v1.3 落点见 R0.7/R10.7；SRE-T1～T8 有条件同意并入的 v3.5/v1.4 落点见 R0.8/R10.8**。

| 编号 | 规格 v3.2 当时落点（历史） | 修订书 v1.1 当时落点（历史） | 关键 AC/证据 |
| --- | --- | --- | --- |
| V31-02 | 头部「hash 绑定（无循环）」行；R0.2 拍板1；R0.5 总表；R1.3-2（P1 SQL）；R5.1-1（M1-0 合入）；R5.1-8（EVID-13 拆分）；R6.3（EVID-01～15 重编号，新增 14/15）；R7.1 M1-0/M1-4；R7.4-1/5；R8-D8；R9.1-1；R10.1 | 头部元信息/哈希绑定行；§1.2-1/5（外部签署、M1-0 合入）；§6.4-1/4；§7-C1/C3/C4/C5/C8（EVID-01/14/15/02/03）；§8.5 版本号消歧；§9.1（禁回填注记）；§9.3 全段重写（无循环）；附修订记录 v1.1 行 | AC-RB07-01；EVID-01/13/14/15 |
| V31-03 | R0.5；R1.1 矩阵旧入口行；R1.4 E0-3 全段重写（三项 OR 检查+真实结构）；R4.1 E0-1/2/3 行；R4.0.2 码表适用范围；R6-A 标题与 AC-LEGACY-01～09（新增 07/08/09，改写 03/04）；R8-D8/拍板4 | §6.1 表格 shop 行与支付行、miniprogram/map 行；§7-C7（旧端点收口，EVID-10） | AC-LEGACY-01～09；EVID-10 |
| V31-04 | R0.5；R1.1（miniprogram 整组敏感行）；R2.2.2（删 `settings_drafts` 两列、updated_by NOT NULL）；R2.2.3（group_state 真源注释）；R3.1.1-1/3/4（CAS 顶层键、E2-X 白名单剥离）；R3.1.5 步骤 4/7/8/10；R3.6.1（匿名 410）；R3.8.3（CUSTOMER_DISABLED 拆分+7 行表）；R4.0.1（`current_draft_revision`）；R4.2.3；R5.2-2（草稿同步）；R6 AC-RB03-01/02/05、AC-SNAP-03、AC-RB06-06 | §6.3-1（miniprogram 整组敏感）；§7-C7（reason_code/旧入口收口）；§7-C8（状态机唯一真源、unchanged 含 source_mode、E2-X 白名单、CUSTOMER_DISABLED、登录顺序） | AC-RB03-01～07、AC-SNAP-03、AC-RB06-06；EVID-04/05/09/11 |
| V31-05 | R0.5；R1.3-1/4（两处删 `permission_groups.updated_at`）；R1.6-2（actor_identity_id 归 0002）；R2.2.2（`app_secret_drafts.updated_by`）；R2.5 幂等表行；R6.3 EVID-02/13①；R7.1 M1-4/R7.4-4 | §3.2 SQL 块 `"group"` 双引号；§6.3-4（0002 归属）；§7-C5/C6（EVID-02/03） | AC-RB02、AC-CI-01；EVID-02/13① |
| V31-06 | R0.3 Z-07 行；R0.5；R2.2.4（哨兵/删 serial/放宽 CHECK）；R2.2.6（断言增补）；R2.5 GRANT 行；R3.4.3（伪代码+Clock+空区间）；R6 AC-KEYS-01/05/06/08；R9.4 | §7-C6（删 `serial` 冗余列、有限哨兵 `9999-12-31`、放宽 `ck_wpk_window`、`updated_by` NOT NULL 无 SET NULL）；§7-C3（EVID-14 与 EVID-08 分离） | AC-KEYS-01～08；EVID-08 |
| V31-07 | R0.5；R2.6.1（`APP_ENV=development`、`environment.is_production()`、默认 origin 端口）；R2.6.2（b3 旧入口 body 构造）；R3.5；R3.8.1 步骤 1/5（登录顺序）；R3.8.3；R6.1-5；AC-CI-01、AC-RB06-01/04/05、AC-V4A-03 | §7-C5 第 7 项（`APP_ENV=development`、`config.environment.is_production()`）；§7-C8（事务外 `code2Session` 登录顺序、`CUSTOMER_DISABLED`）；§6.3-4（0002 归属属 V31-05） | AC-CI-01、AC-RB06-01/04/05；EVID-09/12 |
| 非阻断 8 组 | R1.2（清计数+reason_code+FieldError 三字段现状勘误）；R3.1.1-1/4（`current_draft_revision`/白名单剥离）；R3.2.2-4（`refund_notify_url` 来源）；R3.4.3（Clock）；R3.4.4（reason_code）；R3.6.1/2（匿名审计、reason_code）；R3.7.3/5（created_at 同步、咨询锁唯一路径）；R3.7.4（E10 路径唯一）；R3.8.3（payment.rs:252-261）；R4.0.1；R4.2.3；R5.2-3；AC-RB05-03、AC-V4A-01（PCRE 守卫）、AC-SNAP-05③ | §6.1（真实 body 三项 OR 形状）；§6.3-3（成功 `clear_rate_limit` 清计数、`reason_code` 机器码、FieldError 三字段）；§7-C7（审计 `reason_code` 闭集） | 对应 AC 与 EVID-04/05/10/12 |

> **生效声明（v3.6）**：本 **v3.6（v3.5 安全复核 H-01～H-05 勘误配对版）** 与 **AGENTS-R9-REV-20261228-01 v1.5** 构成现行配对文件，配对关系由文件名版本对应（**v3.6 ↔ v1.5**）与外部 release manifest/`config-center-v3.6-pair.sha256` sidecar 承载；**两份 md 正文均不嵌入自身或对方 hash、不代签字**（V31-02 无循环规则）。v3.4/v1.3 曾由 LEO 与安全评审负责人于 2026-12-28 签署「同意」、运维/SRE 为「有条件同意（SRE-T1～T8）」；SRE 条件并入的 v3.5/v1.4 因安全复核 `config-center-v35-security-check.md` 发现 H-01～H-05 硬错未提交三方签署、现已被本版取代；v3.4/v1.3、v3.5/v1.4 及旧 `config-center-v3.4-pair.sha256` 原样归档、不得覆盖，仅作历史追溯；v3.3/v1.2、v3.2/v1.1 及更早版本未经三方签署，仅作历史追溯（其 R10.5/R10.6/R10.7/R10.8 行号映射作为历史索引保留）。在修订书 C1 三方对 **v3.6/v1.5** 重新作出「同意」（LEO/安全/运维三方确认新哈希）、现行 sidecar 归档与 M1-0 `AGENTS.md` 合入完成前，秘密相关迁移与端点编码按修订书 §1.3 保持 blocked。任何与本文件冲突的旧版本段落、草案或口头口径，以本文件与外部签署版修订书 v1.5 为准。

## R10.5 V32-01～V32-06 落点映射（v3.2→v3.3 勘误回报索引；行号为 v3.3 最终 grep 值）

> 本表是 V32 复审六组工程勘误在本文件的最终落点；修订书侧落点见 `AGENTS-R9-revision-v1.2.md` 修订记录与 §6.4/§7。行号在全部编辑定稿后以 `grep -n` 复核。

| V32 编号 | 勘误主题 | spec v3.3 主要落点（章节） | 关键 AC/证据 | 修订书 v1.2 落点 |
| --- | --- | --- | --- | --- |
| V32-01 | `app_secrets.updated_by` 保持可空 + `ON DELETE SET NULL`；仅 `app_secret_drafts.updated_by` NOT NULL | R0.6 第 1 行；R2.1.1（0025:76-85 事实）；R2.2.2 两表注释区分 | AC-RB02-01；EVID-02 | §3.2 SQL 块；§7-C6（拆两句） |
| V32-02 | 信封/字段序列化统一：非行级省略 `index`、无 `index:null`；显式新增 `current_draft_revision`/`current_version` 两个可选顶层整数键并同步 error.rs/openapi | R0.6 第 2 行；R1.2-2；R3.1.1 E2-D；R3.1.5-2；R3.8.3 两表；R4.0.1 全段重写；AC-RB03-02/04；EVID-05 | AC-RB03-02/04、AC-ATTR-01；EVID-05 | §6.3-3（rev v1.2 L149）；§7-C7（L179）；契约同 PR 同步说明见 v1.2 修订记录 L255（V33-N5：旧引「§8 契约同步句」在修订书不存在，§8 为 0400 回退章） |
| V32-03 | SQL/CI 事实：scene CHECK（合法 22 字符，21/23 → 23514）；`b2b_ro` 对 `salesperson_invites` 已有 SELECT；`has_table_privilege` 逐项；CI 升级段 1..30 与 future assert | R0.6 第 3 行；R2.1.4-3；R2.1.6 重写；R2.3.1 具名 CHECK 与说明；R2.3.4 重写；AC-RB02-03；AC-SUN2-01 | AC-RB02-03、AC-SUN2-01；EVID-02/03 | §7-C5（CI 段与授权变异归属） |
| V32-04 | 时序/端点/验收：R5.1 唯一顺序（核心部署八步①–⑧：先栅栏后迁移，另含步骤 0 签署门禁与⑨P11/⑩P1 收尾）；E5 唯一 `/miniprogram/test` 路径 + 密码/幂等；AC-CI-01③ 归 M3 | R0.6 第 4 行；R1.1 E5 行；R3.7.6；R4.1 E0-1/2/3/E5 行；R5.1 步骤 0–10；R5.2-6；R7.2/R7.3（③归 M3）；R7.4-2 | AC-CI-01、AC-LEGACY-01；EVID-10/12 | §6.1；§6.3-1；§7-C7；§8.3 |
| V32-05 | 登录与 CI 断言：三步反查消除 `:derived_user_id` 循环；23505 按约束名分流；phone-only 全环境 403；生产判定负向 grep 接收者无关 | R0.6 第 5 行；R2.6.1；R3.8.1 步骤 1–9 重写；R3.8.2 码表行；AC-CI-01②；AC-RB06-03/04/05；AC-V4A-03 | AC-RB06-03/04/05、AC-CI-01；EVID-09/12 | §7-C5 第 7 项；§7-C8（登录反查/23505/phone-only） |
| V32-06 | 引用/证据/行号：类型名 `PaymentLease`、`Clock::now()`；§4 第 3–5 项；EVID-02/03 归属；`AGENTS.md:396` 替换；E0 未认证 410；`reason_code` 收敛；settings.rs 行号 33–41 | R0.6 第 6 行；R1.4（E0-1/2/3、clear 闭集 NB-12）；R2.3.2 标题；R2.6.2；R3.4.3/R3.4.6；R3.6.1/R3.6.2（NB-05 优先级）；R3.9-5；R4.1；R6.2 AC-LEGACY-03/AC-DEBUG-01；R6.3 EVID-01/02/03/05/13；R7.4-5；R9.1-3（NB-11）；R10.2 RN-04 | AC-LEGACY-01/03、AC-AUDIT-03、AC-DEBUG-01；EVID-02/03/13 | 头部 v1.2；§6.1（行号/clear）；§6.4（新增 :396 替换）；§7-C5/C6/C7/C8；§8.3/§8.5；§9.3；修订记录 v1.2 |

> NB-01～NB-15 的逐项落点已并入上表对应 V32 行与正文标注（NB-01 行号 33–41、NB-02 Clock、NB-03 类型名、NB-04 JsonRejection 400、NB-05 reason_code 优先级、NB-06 c1–c5、NB-07 公钥轮换、NB-08 修订书引用、NB-09 精确行号、NB-10 九表闭集、NB-11 首绑检查定位、NB-12 clear 名单、NB-13 advisory 锁符号扩展、NB-14 权限缓存、NB-15 P11 证据）。

## R10.6 v3.2→v3.3 逐条 diff 行号索引（定稿 `grep -n` 实测；追加本表不影响此前行号）

| 编号 | spec `config-center-spec-v3.3.md` 关键行 | 修订书 `AGENTS-R9-revision-v1.2.md` 关键行 |
| --- | --- | --- |
| V32-01 | R0.6 总表 L80；R2.1.1 L213（0025:76-85，updated_by 在 :85）；R2.2.2 L309 | 头部版本/配对 L6-11；§3.2 L70（updated_by 区分句）；§7-C6 L178 |
| V32-02 | R0.6 L81；R1.2-2（FieldError 序列化）；R3.1.1 E2-D；R4.0.1 L1020；AC-RB03-02 L1307、AC-RB03-04 L1309；EVID-05 L1418 | §6.3 密码/FieldError 项 L149；§6.1 E0-3 响应形状 L136；§7-C7 L179 |
| V32-03 | R0.6 L82；R2.1.4-3（has_table_privilege 逐项）；R2.1.6 L267；R2.3.1 L423（CHECK L442、说明 L447）；R2.3.4 L486；AC-RB02-03 L1293；AC-CI-01 L1296；EVID-02 L1415/EVID-03 L1416 | §7-C5 L170（③ L173、④ L174、⑤ L175、⑥ L176、⑦ L177） |
| V32-04 | R0.6 L83；R3.7.6 L936-938；R4.1 E0/E5 行；R5.1 L1211（唯一顺序步骤 0–10）；R5.2-6；R7.2 验收 L1450；R7.3 验收 L1459；R7.4-2 L1464；AC-CI-01 L1296 | §6.1 L129-136；§6.3-1 L145；§7-C7 L179；§8.3 L193；§8.5 L207 |
| V32-05 | R0.6 L84；R2.6.1 L546；R3.8.1 L942（步骤 1–9）；R3.8.2 码表；AC-CI-01 L1296；AC-RB06-03 L1365、AC-RB06-04 L1366、AC-RB06-05 L1367 | §7-C5-7 L177；§7-C8 L180 |
| V32-06 | R0.6 L85；R1.4 E0 收口；R3.4.3 L753/R3.4.6 L827；R3.6.1 L852/R3.6.2 L860（NB-05 优先级）；AC-LEGACY-03 L1275；AC-DEBUG-01 L1404；EVID-02 L1415、EVID-03 L1416、EVID-13 L1426；R7.4-5 L1467；R9.1-3（NB-11）；R10.2 RN-04 L1547 | 头部 L6-11；§6.1 L129-136（settings.rs:33-41）；§6.4 L152（:396 替换款 L157）；§7-C2 L167、C5/C6/C7 L170-179；§9.3 L232（sha256sum 命令 L238-239）；修订记录 v1.2 L255 |

> 行号为 v3.3/v1.2 定稿时实测；若后续因评审意见再改字节，以重新 `grep -n` 为准并按 §9.3 升版重签。

---

## R10.7 v3.3→v3.4 逐条 diff 行号索引

> 本表为 V33-01～V33-05 与 5 项非阻断事实更正的双文件定稿行号索引，行号为 v3.4/v1.3 定稿 `grep -n` 实测；本表仅在文末追加，不改变 R0.1～R10.6 既有行号。R10.5/R10.6 所引 v3.3/v1.2 旧行号属历史索引，保持原样不改。

| 编号 | spec `config-center-spec-v3.4.md` 关键行 | 修订书 `AGENTS-R9-revision-v1.3.md` 关键行 |
| --- | --- | --- |
| V33-01 | R0.7 总表 L91；R2.4 绑定表 DDL L510（列闭集 `id/app_id/openid/unionid/user_id/identity_id/last_login_at/created_at`，无 `status`）；R3.8.1 第一步 JOIN 登录 SQL L974（含禁写旧 SQL 与 42703 注）；步骤 8 约束全名与 23505 分流 L986；AC-RB06-04（含 ①b 绑定有效但 identity disabled→403）L1378；AC-RB06-05 三约束名 L1379 | 头部版本/配对/校验说明 L6-L11；§7-C8 L180（同一 JOIN SQL、`wechat_user_bindings_app_id_openid_key` 全名、①b 子例）；修订记录 v1.3 L256 |
| V33-02 | R0.7 总表 L92；R1.3 NB-14 L157（stale 首请求 401 `AUTH_REQUIRED`，`ensure_usable` identity.rs:635-644、单测 :1482-1485、core/error.rs:338,399）；AC-AUDIT-03 L1415（含更正旧写「首个请求即 403」引述） | §6 NB-14 段 L148（同一 401 口径与文件行号）；§7-C8 L180；修订记录 v1.3 L256 |
| V33-03 | R0.7 总表 L93；R0.6 V32-04 行再修正注记 L83；R5.1 步骤 6 L1234（F1 on 期间验 503、不得要求 410）、步骤 7 L1235（栅栏 off 后验 E0-1/E0-2/E0-3 410）；R7.4-2 同步顺序行 L1476 | §6.1 栅栏冒烟顺序注记 L139；§7-C7 L179（on 先 503、410 在步骤 7 off 后）；修订记录 v1.3 L256 |
| V33-04 | R0.7 总表 L94；R0.6 V32-03 行 L82（ci.yml:1329-1332 二次幂等与 1332 插入点）；R2.1.6 L283（删肯定式 `(NN-1)_future` 模板、保留禁句、`ci.yml:1332` 之后、实际仅 0027/0028/0029 future）；R5.1 步骤 3 L1231 | §7-C5-4 L174（L1322/L1326/L1327/L1328/L1329-1332 结构、1332 之后插入、禁臆造 `0030_future_upgrade_assert.sql`）；修订记录 v1.3 L256 |
| V33-05 | R0.7 总表 L95；R0.6 V32-06 行 ⑥ 固定单串改写 L85；R1.4 纯 group/query 触发 `details` 条目 L177（`{"field":"group"}`、`{"field":"query.group"}`）；AC-LEGACY-07/08/09 审计前缀分别 L1291/L1292/L1293 | §6.1 三 AC 审计前缀与响应形状分离 L136；§7-C6 L178（`app_secret_drafts` 更正为 0032 新增表，旧「0031 新表」仅存于更正引号）；§7-C7 L179（审计码与 `details[].reason` 不混用）；修订记录 v1.3 L256 |
| 非阻断 N1-N5 | R0.7 非阻断行 L96；「已认证 Staff 主体」L1285（AC-LEGACY-01）；旧「R5.1-6」改「R5.1 第 8 步」L1477；R2.5 矩阵自引用重定基 L503（目标 `salesperson_invites.scene_key` 矩阵行 L547，双坐标保留 v3.3 旧值 L535 说明）；ErrorBody `error.rs:29-42` 更正 L81/L136 与详解 L1044；Clock trait `clock.rs:10-12` L85/L817；0003 SELECT GRANT `0003_customer_catalog_pricing.sql:194-198` L82/L502；PaymentConfig `config.rs:44-66`、WechatpayConfig `wechat.rs:52-71` L85/L841/L1416；R10.5 不存在的「§8 契约同步句」更正 L1603（R10.5 标题 L1596） | C2 类型行号 L167（44-66/52-71）；C5-3 删无据「/恒假」措辞 L173；C5-4 行号锚点 L174；GRANT 194-198 L176；C6 0032 L178；C7 审计前缀 L179；C8 行号与 SQL L180；修订记录 v1.3 L256 |

> 计量与校验：两文件最终行数/字节数/md5 以交付回报与 `config-center-v3.4-pair.sha256`（签署期外部生成；无循环哈希规则见本文件头部「hash 绑定」行、R7-M1-0 与修订书 §9.3）为准；`/tmp/factcheck_v34.py` 的仓库事实断言（迁移列解析、三约束名 grep、verify 文件存在性、ci.yml:1332 段语义、`ensure_usable`/`AuthRequired` 映射、`clock.rs` trait 行号）与 `/tmp/selfcheck_v34.py`（码表双向、AC 族、EVID-01..15、Markdown 表格竖线、无循环哈希）结果随中文回报逐条列出。

---

## R10.8 SRE-T1～T8 行号索引（v3.5 引入，v3.6 定稿 `grep -n` 实测）

> 本表为运维/SRE 有条件同意 SRE-T1～SRE-T8 与「边界」项在 **v3.6 / 修订书 v1.5 的定稿行号索引**（v3.5 引入后因 H-01～H-05 勘误及 R0.9 插入整体重测，以本表为准；不改变 R0.1～R10.7 既有行号，R10.4/R10.5/R10.6/R10.7 所引 v3.1～v3.4 旧行号属历史索引保持不改）。两文件最终行数/字节数/md5 与 `config-center-v3.6-pair.sha256` 以交付回报与签署期外部 sidecar 为准（无循环哈希规则见本文件头部、R7-M1-0 与修订书 §9.3）；若再改任一字节，须重新 `grep -n`、按 §9.3 升版 v1.x/v3.x 并三方重新确认。校验脚本 `/tmp/factcheck_v36.py`（原 factcheck_v34 扩充 SRE-T1～T8 断言）与 `/tmp/selfcheck_v36.py` 结果随中文回报逐条列出。 **（H-T4 注）** 代理/回调/metrics 部署断言的唯一权威段为 spec R3.9-11、R2.6.1、R3.1.4 与 R3.9-7；修订书侧落点已在 v1.6 §7-C5-7 与 C7 补入（修正原表指向的空落点）。

| 编号 | spec `config-center-spec-v3.6.md` 关键行 | 修订书 `AGENTS-R9-revision-v1.5.md` 关键行 |
| --- | --- | --- |
| SRE-T1 | R0.8 总表 L105；R2.3.1 全节重写 L468（DDL `SET LOCAL lock_timeout='3s'` L474、兼容/不回改 0003 证明 L503）；R2.3.4 L549；R3.7.1-1 L983；AC-SUN2-01 L1542 | §3.3 L102；C6 追加 L187；C5-3 注 0003 回归 L182；修订记录 v1.5 L269 |
| SRE-T2 | R0.8 L106；R1.3-5 L193；R2 序言迁移器真实边界 L252；R2.1.4 重写 L297（首条 `pg_get_constraintdef` 6 名闭集；第 4 条移出可变态；第 5 条角色资格）；R2.1.6 L316；R5.1 步骤 3 L1318、步骤 4 L1319；R6.1 L1411（第 1 条 L1413、第 2 条 L1414）；R7.1 M1-4 L1597；AC-RB02-01 L1444；AC-CI-01④ L1449 | C5-3 L182；C5-4 L183；C5-6 L185；§6.3-2 L157；修订记录 L269 |
| SRE-T3 | R0.8 L107；R3.9 全节重写 L1088（`fence` 恒 up L1095；两版本字段仅日志/指标 L1097）；R1.5 栅栏暴露 L224；R2.6.2 readiness 行 L645；R4.1 E12 L1217；AC-RB07-02 L1535；AC-RB07-03 L1536 | §5 第 1–5 项 L129-L133；C8 L189；修订记录 L269 |
| SRE-T4 | R0.8 L108；R2.6.1 合法 origin 规则重写 L624；R3.1.4 全节重写 L692；R3.9-7 `/metrics` 三层 L1101、R3.9-9 网关安全头/HTTPS L1107、R3.9-11 受信客户端地址 L1109；AC-RB03-01 L1459；AC-V4A-05 L1526；D10 L1637；R9.1-4 L1656；R7.3-1（`server.rs:119`）L1607 | C5-7 L186；C7 L188；修订记录 L269 |
| SRE-T5 | R0.8 L109；R1.5 栅栏唯一机制 L217；R3.1.5 步骤 8 L716、payload/`active_revision` 不变量 L719；R3.2.2 持有者/自动收敛 L770；R4.1 E2-V L1207；R4.2.3 `RevertEnvRequest` L1290；R5.1 步骤 1 L1316、步骤 7 L1322；R5.2 全节 L1329（Step 0 L1333、Step 1 L1345、Step 2 L1351、Step 4 L1364、Step 7 L1391）；R5.3-1 L1402；AC-RB01-01 L1435、AC-RB01-02 L1436；AC-E2V-01 L1558；EVID-11 L1577 | §6.1 栅栏注 L148；C7 L188；C8 L189；修订记录 L269 |
| SRE-T6 | R0.8 L110；R3.2.1 `gateway_disabled` 字段 L737；R3.2.2-6 L775；R3.4.5 全节重写 L893；R4.0.2 错误码 `PAYMENT_CAPABILITY_NOT_READY`（熔断 details `gateway/breaker_on`） L1157；AC-SNAP-02 L1476；D2 L1629 | §2 第 5 条熔断语义 L47；§8.1 L195；C7 L188；C8 L189；修订记录 L269 |
| SRE-T7 | R0.8 L111；R5.1 M4 前置 P10 L1312、步骤 9 L1324、步骤 10 L1325、步骤 11 L1326；R7.1 M1-4 L1597；R7.4-2 L1617、R7.4-3 L1618；D10 L1637；D12 L1639；R9.1-4 L1656、R9.1-5 L1657；EVID-13 L1579 | §6.3-2 L157；C1 L175；修订记录 L269 |
| SRE-T8 | R0.8 L112；R3.7.5-6 L1017；R5.2 Step 6 缓存与 PITR 顺序 L1374；EVID-14 L1580；EVID-15 L1581；R7.4-1 L1616 | §3.3 L102；§4 第 4 项工具契约 L111、第 5 项 rewrap 硬顺序 L116；§5-6 PITR L134；C3 L177；C4 L178；修订记录 L269 |
| 边界（监控/备份） | R0.8 边界行 L113；R3.9-10 L1108；R9.1-6 L1658；R7.4-1 L1616；EVID-13② L1579；EVID-15 L1581 | C4 L178；§1.2-1 签署进展 L24；修订记录 L269 |

---

## R10.9 v3.5→v3.6 逐条 diff 行号索引（H-01～H-05 + §三 非阻断；定稿 `grep -n` 实测）

> 本表为 `config-center-v35-security-check.md` 的 H-01～H-05（5 组硬错）与 §三 非阻断附注在 v3.6 / 修订书 v1.5 的定稿行号索引（追加于文末，不改变 R0.1～R10.8 既有文本；R10.5/R10.6/R10.7/R10.8 所引历史行号按各表说明保留）。实际行数/字节/哈希与外部 `config-center-v3.6-pair.sha256` 以交付回报与签署期 sidecar 为准（无循环哈希见头部、R7-M1-0 与修订书 §9.3）；再改任一字节须重新 `grep -n`、按 §9.3 升版并三方重新确认。自动交叉校验（迁移/verify 路径、错误码闭集、SQL 表名、`PAYMENT_GATEWAY` 字面值、0003 断言归属、AC-V4A-05/R3.9-11 互斥词）结果见中文交付回报。

| 编号 | spec `config-center-spec-v3.6.md` 关键行 | 修订书 `AGENTS-R9-revision-v1.5.md` 关键行 |
| --- | --- | --- |
| H-01 | R0.9 总表 L120；R0.8 T1 行 L105；R2.3.1 标题 L468、L478 括注 L492、T4a/T4b/T4c 归属更正 L505、`INTERNAL` L507；R5.2 Step 6 `outbox_events` L1387；AC-SUN2-01 L1542 | 修订记录 v1.5 L269；C5-3 注 0003 回归 L182 |
| H-02 | R0.9 L121；R0.8 T6 行 L110；`ConfigSnapshot.gateway_disabled` L737；R3.2.2-6 L775；R3.4.5 L893；错误码 `PAYMENT_CAPABILITY_NOT_READY`（details `gateway/breaker_on`）L1157；AC-SNAP-02 L1476；EVID-11 L1577；D2 L1629；R7.3-2 L1608；R5.2 Step 6 步骤 3 L1380 | §2 第 5 条 L47；C7 L188；C8 L189；§8.1 L195；修订记录 L269 |
| H-03 | R0.9 L122；R0.8 T7 行 L111；R5.1 前 P10 L1312；R5.1 步骤 2 L1317；R5.2 Step 0-2 L1336；Step 3 L1360、L1361；R9.1-4 L1656；D10 L1637 | §1.2-1 签署进展 L24；§1.2-2 L25；修订记录 L269 |
| H-04 | R0.9 L123；R3.1.5 payload 不变量③ L719；R3.1.1-5 E2-R 定义 L673；R4.1 E2-X L1205、E2-R L1206；AC-E2V-01 L1558；AC-RB01-02 L1436 | 修订记录 L269；C8 L189 |
| H-05 | R0.9 L124；R3.9-11 ②③ L1109；AC-V4A-05 L1526 | 修订记录 L269 |
| 非阻断 | R0.9 非阻断行 L125；R3.4.5 去重后唯一段 L906；L478 括注 L492；Step 0-5 序列号 L1339；Step 1 分表状态集 L1348；Step 2 `revision_no` L1290、L1354；PITR 重录锁定边界 L1386；PITR 对账表 L1387 | 修订记录 L269 |

---

## R10.10 v3.6→v3.7 逐条 diff 行号索引（H-T2/H-T4/H-T5/H-T6/H-T7/H-T8；定稿 `grep -n` 实测）

> 本表为 `EVID-01-ops-signoff-v2.md`（运维/SRE 对 v3.5 复评）6 组残余条件与错误码定案在 v3.7 / 修订书 v1.6 的定稿行号索引（追加于文末，不改变 R0.1～R10.9 既有文本；R10.5/R10.6/R10.7/R10.8/R10.9 所引历史行号按各表说明保留）。实际行数/字节/哈希与外部 `config-center-v3.7-pair.sha256` 以交付回报与签署期 sidecar 为准（无循环哈希见头部、R7-M1-0 与修订书 §9.3）；再改任一字节须重新 `grep -n`、按 §9.3 升版并三方重新确认。自动交叉校验（迁移/verify 路径、错误码 39 码闭集、SQL 表名、`PAYMENT_GATEWAY` 字面值、0003 断言归属、AC-V4A-05 与 R3.9-11 互斥词）与 H-T 专项断言结果见中文交付回报。

| 编号 | spec `config-center-spec-v3.7.md` 关键行 | 修订书 `AGENTS-R9-revision-v1.6.md` 关键行 |
| --- | --- | --- |
| H-T2 | R0.10 总表 L133；R1.3-5 L208；R2.1.4 第 4 项 L315、第 5 项 L316；R2.1.6 ③ L331；R5.1 步骤 3② L1333、④ L1333；R6.1-1 L1427；AC-CI-01④ L1463 | §7-C5-3 L180；C5-4 L181；C5-6 L183；修订记录 v1.6 L268 |
| H-T4 | R0.10 L134；R1.3 限流段 `TRUSTED_PROXY_HOPS` 缺省 0 L1054；R2.6.1 合法 origin 段 L639；R3.1.4 L707；R3.9-7 `/metrics` 三层 L1116；R3.9-11 唯一权威 L1124；AC-RB03-01 L1473；AC-RB07-03 L1550；R10.8 H-T4 注 L1802 | §7-C5-7 L184；C7 L186；修订记录 L268 |
| H-T5 | R0.10 L135；R5.2 全节 L1344；Step 0-5 证书来源 L1354；Step 1 L1360、有界排空 L1363；Step 3 旧镜像期望 L1376；R9.1-4 P10 清单 L1671 | C7 L186；修订记录 L268 |
| H-T6 | R0.10 L136；R3.4.5 渠道退款段 L919；R4.0.2 既有 422 行 L1172；AC-SNAP-02 L1490 | C7 L186；C8 L187；修订记录 L268 |
| H-T7 | R0.10 L137；R1.3-2 授权幂等 L200；R1.3-4 收尾幂等 L202、L203；R5.1 步骤 4 L1334、步骤 10 L1340；R5.2 恢复正向 L1411 | §6.3-2 L155；C8 L187；修订记录 L268 |
| H-T8 | R0.10 L138；R5.2 Step 6 第 4 步 L1396、第 6 步 L1398、第 9 步 L1401、第 11 步 L1403、第 12 步 L1404；R7.3-7 L1627；EVID-14 L1594；EVID-15 L1595 | §4 第 4 项 L111（唯一命令）、第 5 项 L116、第 6 项 L123（无重复编号）；§5-6 L132；C3 L175；C4 L176；修订记录 L268 |

---

## R10.11 v3.7→v3.8 逐条 diff 行号索引（C-1/C-2/N-C1 + 版本常量结构；定稿 `grep -n` 实测）

> 本表为 `EVID-01-ops-signoff-v3.md` 的 C-1、C-2、N-C1 与版本号结构规则在本版规格 / 修订书中的定稿行号索引（追加于文末，不改变 R0.1～R10.10 既有文本；历史索引所引旧行号按各表说明保留）。实际行数/字节/哈希与外部**当前 sidecar（见 §9.3，名称由头部版本常量拼接）** 以交付回报与签署期 sidecar 为准（无循环哈希见头部、R7-M1-0 与修订书 §9.3）；再改任一字节须重新 `grep -n`、按 §9.3 升版并三方重新确认。`factcheck_v38.py` 自动校验（迁移/verify 路径、错误码 39 码闭集、SQL 表名、`PAYMENT_GATEWAY` 字面值、0003 断言归属、AC-V4A-05 与 R3.9-11 互斥词、**版本字面量区外零命中与自测**）结果见中文交付回报。

| 编号 | spec `config-center-spec-v3.8.md` 关键行 | 修订书 `AGENTS-R9-revision-v1.7.md` 关键行 |
| --- | --- | --- |
| C-1 | R0.11 总表 L154；R5.2 Step 6 第 3 步 L1408、第 11 步 L1416、第 12 步 L1417 | §5-6 L133；C4 L177；修订记录 v1.7 L272 |
| C-2 | R0.11 L155（spec 无旧尾段；同步约束见修订书） | §5-6 L133（单链：`从离线密钥保管补齐` 1 次、`临时权限收尾）` 1 次、旧尾段零残留）；C4 L177；修订记录 L272 |
| N-C1 | R0.11 L156；R5.1 步骤 0 L1338；AC-RB07-01 L1561；EVID-01 L1594；M1-0 L1620；R7.4-5 L1648；R9.1 P14 L1681 | §1.2-5 L29；§2 R9 L43、L45；§5-6 L133；C4 L177；§6.4-1 L162、§6.4-5 L166；修订记录 L272 |
| 结构（版本常量） | R0.11 L157；头部版本常量 L5；R10.11（本节） | 头部版本常量 L6；§9.3 命令 L249；修订记录 L272 |

---

## R10.12 v3.8→v3.9 逐条 diff 行号索引（PITR Step 4/6/7b schema 分支与迁移/授权时序；定稿 `grep -n` 实测）

> 本表为安全复核（2026-12-28）一处真错（PITR Step 4 恢复点 <0032 必报 42703；Step 6 权限恢复与 Step 7 迁移先后互斥）在本版规格 / 修订书中的定稿行号索引（追加于文末，不改变 R0.1～R10.11 既有文本；历史索引所引旧行号按各表说明保留）。实际行数/字节/哈希与外部**当前 sidecar（见 §9.3，名称由头部版本常量拼接）** 以交付回报与签署期 sidecar 为准（无循环哈希见头部、R7-M1-0 与修订书 §9.3）；再改任一字节须重新 `grep -n`、按 §9.3 升版并三方重新确认。`factcheck_v39.py` 自动校验（既有六条交叉校验、C-1/C-2/N-C1 与版本字面量区外零命中、**PITR `version=version+1` schema 条件/Step 7b 断言与自测、迁移/授权单一表述断言、Step 6 条件句断言、修订书同步单链断言**）结果见中文交付回报。

| 编号 | spec `config-center-spec-v3.9.md` 关键行 | 修订书 `AGENTS-R9-revision-v1.8.md` 关键行 |
| --- | --- | --- |
| P-01 | R0.12 总表 L166；R5.2 Step 6 第 4 步 L1420、第 7 步 L1423、第 7b 步 L1424；EVID-15 L1620；R7.4-1 L1656 | §5-6 L133；C4 L177；修订记录 v1.8 L273 |
| P-02 | R0.12 总表 L167；R5.2 Step 6 第 6 步 L1422、第 7 步 L1423、第 7b 步 L1424、第 9 步 L1426 | §5-6 L133；C4 L177；修订记录 L273 |
| 同步（单链） | R0.12 总表 L168；R0.12（起始 L160）；头部版本常量 L5；R10.12（本节） | 头部版本常量 L6；§5-6 L133；C4 L177；§9.3 L249；修订记录 L273 |

---

## R10.13 v3.9→v4.0 逐条 diff 行号索引（PITR 迁移判定/只读 Step 6/Step 7b 统一授权/单一编号链；定稿 `grep -n` 实测）

> 本表为运维与安全最后一轮判定（2026-12-28）指出的一组 PITR 真错与一处残留在本版规格 / 修订书中的定稿行号索引（追加于文末，不改变 R0.1～R10.12 既有文本；历史索引所引旧行号按各表说明保留）。实际行数/字节/哈希与外部**当前 sidecar（见 §9.3，名称由头部版本常量拼接）** 以交付回报与签署期 sidecar 为准（无循环哈希见头部、R7-M1-0 与修订书 §9.3）；再改任一字节须重新 `grep -n`、按 §9.3 升版并三方重新确认。`factcheck_v40.py` 自动校验（既有六条交叉校验、C-1/C-2/N-C1 与版本字面量区外零命中、PITR `version=version+1` schema 条件/Step 7b、旧 0031 门槛零命中与自测、单一编号链/箭头链 FAIL 与自测、`to_regclass` 守卫与自测、Step 6 只读/Step 7b 授权断言）结果见中文交付回报。

| 编号 | spec `config-center-spec-v4.0.md` 关键行 | 修订书 `AGENTS-R9-revision-v1.9.md` 关键行 |
| --- | --- | --- |
| Q-01 | R0.13 总表 L177；R5.2 Step 6 第 6 步 L1434、第 7 步 L1435、第 7b 步 L1436、第 9 步 L1438 | §5-6 L133；C4 L177；修订记录 v1.9 L274 |
| Q-02 | R0.13 总表 L178；R5.2 Step 6 第 5 步 L1433、第 7b 步 L1436、第 11 步 L1440 | §5-6 L133；C4 L177；修订记录 L274 |
| Q-03 | R0.13 总表 L179；R0.8 SRE-T8 行 L113；R0.12 起始 L160；EVID-15 L1632；R7.4-1 L1668；R5.2 Step 6 第 4/6/7b 步 L1432/L1434/L1436 | §5-6 L133；C4 L177；修订记录 L274 |
| Q-04 | R0.13 总表 L180；R0.1-1 L24 | §6.4 C1 L174；§6.4 流转状态 L231；修订记录 L274 |
| 修订记录 | R0.13 起始 L171；头部版本常量 L5；R10.13（本节） | 头部版本常量 L6；修订记录 L274 |
