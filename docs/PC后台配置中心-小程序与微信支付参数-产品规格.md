# PC 后台配置中心 · 小程序与微信支付参数 — 产品规格（可直接交开发）

> 文档性质：**只读产品规格 + 接口假设**。本次任务不改任何代码；文中「建议/新增」均为待评审方案，不代表已实现。
> 产出角色：Design_UI_UX（界面视觉与交互设计）
> 日期：2026-12-28
> 核对基线：当前工作区（数据库迁移最新 `0030`；契约已有 `/admin/settings/shop|miniprogram|map`；微信支付 V4-B 代码就绪、真实配置与联调未就绪；太阳码 B-11、微信登录 V4-A 未接入）。开工前以最新 `contracts/openapi.yaml`、`AGENTS.md`、`docs/walkthrough/搁置决策.md` 复核。
> 标注约定：**【LEO 拍板】** = 产品/排期/运维决策缺口，汇总见 §10；**【后端评审】** = 接口与实现形态需后端确认；字段标记 **【已有】/【扩展】/【新增】**。

---

## 0. 一页结论

### 0.1 目标

部署完成后，实施/运营人员用 owner 或管理员账号登录 PC 后台，在「设置」中填写小程序与微信支付参数、上传证书私钥、点击「连通性校验」并保存，**即可启用小程序登录、微信支付与邀请太阳码，不需要登录服务器改环境变量、不需要重新发版**（首次部署所需的数据库连接串、凭据主密钥等「引导级环境变量」除外，见 §6.1）。

### 0.2 现状与目标的差距（基于代码核对，非推测）

| 能力 | 现状（已核对） | 本规格目标 |
| --- | --- | --- |
| 小程序 AppID/AppSecret | **已有** `GET/PUT /admin/settings/miniprogram`；AppID 明文、AppSecret 入 `app_secrets` 加密、只回掩码、confirm + 幂等键 + 审计 | 保留并扩展；补连通性校验（拉 access_token） |
| 支付商户号 / 回调 URL / APIv3 密钥 | **已有** 支付分组 `group=payment`：`wechat_mch_id`、`notify_url`、`wechatpay_api_v3_key`（加密）；写入需 `confirm=true` + 当前登录密码 + 幂等键 + 审计 + 429 限频 | 扩展商户证书序列号、商户私钥、微信支付公钥 ID/公钥；补完整校验与状态 |
| 商户证书序列号 + 私钥 | **后台无字段**；仅支持环境变量 `PAYMENT_MCH_SERIAL_NO` + `PAYMENT_PRIVATE_KEY_PATH`（PEM 文件只读挂载），启动期加载 | 后台可录入/上传 PEM，加密落库，支持替换与指纹展示（见 §3.2、§6.3） |
| 微信支付公钥（回调验签） | **后台无字段**；仅 `PAYMENT_PLATFORM_PUBLIC_KEY_ID` + `PAYMENT_PLATFORM_PUBLIC_KEY_PATH`；当前仅支持单个公钥 ID | 后台可配置公钥 ID + PEM；轮换窗口方案 **【LEO 拍板 D5】** |
| 支付网关装配 | 进程启动时由 `crates/app/src/config.rs` 从 `PAYMENT_*` 环境变量一次性装配进 `AppState`（`Arc<dyn PaymentGateway>`），**改配置必须重启**；生产缺项对 `wechat` 启动失败，默认 `disabled` | 配置入库 + 运行时快照 + 热替换（推荐），或明确的「需重启」提示（**【LEO 拍板 D3】**） |
| 连通性校验 | **无任何 test/check 端点**；现有页面明确提示「不探测外部渠道连通性」 | 新增小程序凭据校验、支付证书/密钥校验、回调自检、太阳码试生成（见 §5.4、§7） |
| 太阳码（小程序码） | **B-11 完全缺失**：`POST /sales/invites` 只返回 `sun_code_payload: "invite:<token>"` 文本；小程序端画不可扫码的占位图；后端无 `cgi-bin/token`、无 `wxacode.getUnlimited` | 新增太阳码参数组、access_token 集中缓存、码图生成与缓存、失败降级态（见 §3.3、§6.4） |
| 微信登录 openid | **V4-A 未接入**：`mini_login` 仍是开发期手机号直登（生产 403），无 `code2Session`；真实 JSAPI 下单会因缺 `payer.openid` 被微信拒单（V4-B 清单已记录的已知阻塞） | 本规格覆盖 AppID/AppSecret 配置与校验；`code2Session` 接入与支付端到端验收的排期关系需 **【LEO 拍板 D12】** |
| 权限模型 | 单一授权项 `settings.manage`（读写统一，可授予自定义权限组）；审计日志 `audit.view`；无独立「owner」角色 | 明确 owner/管理员口径：复用引导账号 + `settings.manage`，或新增敏感授权项/保留角色 **【LEO 拍板 D1】** |
| 加密基座 | **已有** `app_secrets` 表（迁移 0025）：AES-256-GCM、随机 nonce、AAD 绑定字段名、`key_version` 主密钥环；主密钥来自 `APP_SECRETS_MASTER_KEY` 环境变量，缺失 fail-closed；`mask_secret` 只露末 4 位 | 直接复用；扩展凭据名闭集；私钥类用「指纹+长度」替代末 4 位掩码（见 §4.2） |
| 审计与脱敏 | **已有** 只追加 `audit_logs`；`settings.updated`/`secret.updated`/`settings.confirm.denied`/`access.denied`；审计写入前经 `mask_audit_secrets` 递归掩码（已覆盖 `app_secret`/`private_key`/`api_key`/`access_token`/`nonce`/`password_hash` 与手机号/银行卡）；支付审计对 `notify_url` 去 query/path、对商户号掩码 | 新字段全部纳入脱敏名单与审计快照；新增校验/重载/导入动作（见 §4.4） |
| 文件能力 | 已有 `POST /api/v1/files`（业务附件，带鉴权与落盘清理），但**不适合**存放商户私钥（可下载、业务可见性模型不同） | 私钥走「文本/PEM → 加密入 `app_secrets`」，不进业务文件表、不提供下载（见 §6.3） |

### 0.3 UX 决策摘要（按 ux-design 模式）

- **核心任务（Job）**：实施/管理员在部署后一次性完成「小程序 + 微信支付 + 太阳码」参数配置，并在不看服务器日志的情况下确认「配得对、能收款、能出码」。
- **用户模式**：低频、高风险、首次实施 + 偶发轮换（证书/密钥一年数次）；操作者是管理员/实施顾问，不是普通运营。
- **风险等级**：**资金与凭据级**（错配导致无法收款/回调失败；泄露导致资金与小程序失控）→ 宁可步骤多、确认重，不可静默放行。
- **模式选择**：**分组设置（Searchable grouped settings）+ 行内校验 + 风险动作二次确认**，不做向导弹窗链（参数可能分批拿到，需可中断、可回来继续）；页首放「配置完整度 + 运行状态」清单充当可恢复的 setup checklist。
- **主操作**：每个分组卡一个「保存」；页首/卡内一个「连通性校验」；危险操作（清除密钥、停用在线支付）单独分区并二次确认。
- **必备状态**：加载骨架、未配置空态（带获取指引）、部分配置、校验中/成功/失败（可读原因）、403 无权限、网络错误重试、保存中防重复提交、保存后「待生效/热生效/需重启」状态、多实例版本不一致提示。

---

## 目录

1. 总体方案与配置分层
2. 页面与信息架构、交互流程
3. 字段清单与校验（小程序 / 微信支付 / 太阳码 / 运行状态）
4. 安全要求
5. 交互细则：保存、二次确认、连通性校验、生效方式与降级
6. 边界：env 关系、多环境、证书存储更新、太阳码与 token 缓存
7. 后端新增/扩展接口假设（路径、字段、权限码）
8. 验收用例
9. 风险清单
10. 需 LEO 拍板项汇总
11. 实施拆解建议（不改代码的交接说明）

---

## 1. 总体方案与配置分层

### 1.1 配置分层与优先级（建议）

系统配置分三层，**引导级环境变量保持不变，业务参数全面入库**：

| 层 | 内容 | 来源 | 运行期可否在后台改 |
| --- | --- | --- | --- |
| L0 引导层（部署必需） | `DATABASE_URL`、`APP_SECRETS_MASTER_KEY`(+`_VERSION`/`_OLD_KEYS`)、`APP_ENV`、`APP_BIND`、`METRICS_BIND_ADDR`、`LOG_FORMAT`、`B2B_TRUST_GATEWAY_REQUEST_ID` | 服务器环境变量 / 密钥挂载 | 否（改后需重启；属部署运维职责） |
| L1 业务配置层（本包主体） | 小程序 AppID/AppSecret、支付商户号/证书序列号/私钥/APIv3 密钥/公钥 ID/公钥/回调 URL、在线支付开关、太阳码全部参数 | **后台写入 PostgreSQL（`shop_settings` + `app_secrets` 扩展）** | 是，保存后按 §5.5 生效 |
| L2 紧急熔断层（建议保留 env） | `PAYMENT_GATEWAY=disabled` 强制关闭真实支付（事故止血） | 环境变量（或后台开关，二选一，**【LEO 拍板 D2】**） | 否（事故时运维可强制覆盖 DB） |

**建议优先级（D2）**：

1. 若显式设置 `PAYMENT_GATEWAY=disabled` 作为运维熔断 → 一律 `disabled`，后台状态条显示「被环境变量熔断，后台配置不生效」（不覆盖、不删除 DB 配置）。
2. 否则，**DB 中存在任一支付/小程序配置行（含历史导入）时，DB 优先于 `PAYMENT_*` 环境变量**；后台状态条逐字段标注来源（DB / 环境变量 / 未配置）。
3. DB 完全未配置时，沿用现有 env 装配作为「迁移过渡期回退」，状态标注「当前来源：服务器环境变量（只读），可在后台保存后迁移」；**不做静默把 env 密钥复制入库**，提供显式按钮「从环境变量导入并加密保存」（需 `settings.manage` + 当前密码 + 审计 `settings.config.imported`）。
4. `APP_ENV=production` 的现有硬守卫继续生效：禁止 local 网关、回调必须 https、禁止改写 `PAYMENT_API_BASE`；后台保存的配置在生产同样受这些规则约束。

> 备选方案（更激进）：本包交付后 `PAYMENT_*` 业务变量全部废弃，仅保留 L0 与熔断。是否保留过渡期 env 回退由 **【LEO 拍板 D2】**；规格按「保留过渡、DB 优先」撰写，两种方案的接口与页面差异仅在「来源标识与导入按钮」。

### 1.2 运行时配置模型（后端实现建议，【后端评审】）

```
PostgreSQL（shop_settings 非密钥列 + app_secrets 密文行 + 配置版本号）
        │  读取/解密（SecretCipher 密钥环，复用 0025）
        ▼
IntegrationConfigService（按 config_revision 缓存不可变快照 Snapshot）
        │  保存后：本实例立即 reload + PG LISTEN/NOTIFY 通知 + 10~15s 轮询兜底
        ▼
DynamicPaymentGateway（实现 PaymentGateway，委托给当前快照构造的 WechatGateway；
        │             替换失败时保留 last-known-good，状态置 error，不半生效）
        ▼
PaymentFacade / PaymentWorkflow / PaymentNotifyWorkflow（调用点不变）
```

要点：

- 现有 `AppState.payment_gateway: Arc<dyn PaymentGateway>` 在启动时一次性注入（见 `crates/app/src/state.rs`、`crates/app/src/server.rs`）。建议引入 `DynamicPaymentGateway`（内部 `arc-swap`/`RwLock<Arc<dyn PaymentGateway>>`），**调用方与 `PaymentFacade` 签名不变**，降低改动面。
- `WechatGateway` 现从文件路径读 PEM（`WechatpayConfig.private_key_path` / `platform_public_key_path`，构造期 `load_private_key/load_public_key`）。需增加「从内存 PEM 构造」的构造方式（或在 reload 时把密文解密到临时 `0600` 文件再加载，推荐内存方式，避免落盘与清理问题）。
- 快照必须整体原子替换：一组参数（商户号+序列号+私钥+密钥+公钥）要么全用旧版、要么全用新版，**禁止请求级混用新旧凭据**。
- 多副本：除 LISTEN/NOTIFY 外必须有轮询兜底（NOTIFY 不保证送达、连接池占用）；状态接口返回 `saved_revision` 与 `active_revision`，前端据此显示「约 10 秒内全实例生效 / 部分实例未更新」。
- 启动行为变更：生产环境 DB 无支付配置时**不再因缺 `PAYMENT_*` 启动失败**，而是以 `DisabledGateway` 启动（现状生产默认即 disabled），由后台引导配置；env 显式 `PAYMENT_GATEWAY=wechat` 但缺项时仍按现有逻辑 fail-fast（保持部署侧严格性）。

---

## 2. 页面与信息架构、交互流程

### 2.1 信息架构（建议增强现有页面，不新增平行入口）

现有「设置」模块已有：店铺信息、交易设置、**支付设置**（`/settings/shop?tab=payment`）、**小程序设置**（`/settings/miniprogram`）、地图凭据、操作日志、子账号与权限组。导航由 `admin/src/layouts/adminNav.ts` 统一驱动，权限 `settings.manage`。

**建议（D9）**：

- **不新增**「配置中心」一级菜单，避免与现有「支付设置/小程序设置」重复；把本包作为这两个既有页面的**能力扩展与状态升级**。
- 「小程序设置」页内用页内锚点/Tab 分两组：**① 小程序凭据（AppID/AppSecret/连通性）**、**② 太阳码（小程序码）参数**。
- 「支付设置」Tab 从现在的 4 个字段扩展为完整的「微信支付（APIv3 · 公钥模式）」分组，页内分小节（见 2.2）。
- 两页页首各放一张 **配置状态卡（Setup Checklist）**：完整度、运行状态（当前网关/配置来源/已保存版本 vs 运行版本）、最近校验结果、失败原因摘要、审计入口链接。该卡即「配置中心」的统一心智，后续可在设置首页聚合。
- 备选（若 LEO 要独立「配置中心」）：新增 `/settings/integrations` 总览页，卡片式入口跳转上述两页；**不建议**把所有字段堆到一个长页。**【LEO 拍板 D9】**

### 2.2 支付设置页布局（`/settings/shop?tab=payment` 扩展）

自上而下：

1. **页头**：标题「支付设置」+ 描述；右侧「查看操作日志」（跳 `/settings/audit-logs?action=settings.`，受 `audit.view` 控制，无权限不显示）。
2. **运行状态卡**（只读）：
   - 在线支付：已启用/已停用（`online_pay_enabled`）；当前渠道适配器：`wechat` / `disabled` / `local(仅开发)`；
   - 配置来源：数据库 / 环境变量（只读）/ 未配置；配置版本 `vN`，保存人、保存时间；
   - 生效状态：已热生效 / 等待多实例生效（x/y 实例）/ 需重启 / 最近一次加载失败（保留旧配置运行）；
   - 最近连通性校验：成功/失败 + 时间 + 操作人（不同时展示敏感响应原文）。
3. **开关区**：货到付款 `cod_enabled`【已有】；在线支付 `online_pay_enabled`【已有】。开启在线支付时若必填项缺失，不允许保存为开启态（前端拦截 + 后端 422，见 §3.2 依赖矩阵），开关旁给「还差 N 项」锚点。
4. **小节 A · 商户身份**：微信支付商户号、支付用 AppID（默认复用小程序 AppID，可覆盖，D4）、商户证书序列号。
5. **小节 B · APIv3 与证书密钥**：APIv3 密钥（掩码+重录+清除）、商户私钥（PEM 文本/上传 `.pem`，展示指纹/长度/算法，替换/清除）。
6. **小节 C · 回调验签**：支付回调地址（带「使用当前域名填充」「复制」）、微信支付公钥 ID、微信支付公钥（PEM）、回调自检按钮与结果；退款回调地址只读派生展示（路径已在契约 `/callbacks/wechatpay/refund`）。
7. **小节 D · 连通性校验**：一个「检测已保存配置」主按钮 + 四项分项结果（见 §5.4）；高级区折叠：`api_base`（生产锁定官方域名，只读展示，不提供修改）。
8. **危险操作区**：清除 APIv3 密钥 / 清除商户私钥 / 清除平台公钥 / 停用在线支付；红色文字按钮，逐个二次确认，不与普通保存混用。
9. 页面底部保留现有「保存支付设置」主按钮（sticky action bar 可选）；所有写操作走 `ChangeConfirmDialog`（old → new 变更清单）+ 支付段当前密码框（已有交互，保留）。

### 2.3 小程序设置页布局（`/settings/miniprogram` 扩展）

1. **页头 + 状态卡**：AppID/AppSecret 配置状态、access_token 校验状态（不展示 token 本身）、太阳码能力状态（启用/未启用/最近生成失败）。
2. **Tab 1 小程序凭据**：沿用现有 AppID 输入、AppSecret 状态/重录/清除、保存与二次确认；新增「连通性校验」按钮（校验 AppID/AppSecret：尝试获取 access_token，结果含「IP 白名单」等可读提示）。
3. **Tab 2 太阳码参数**（字段见 §3.3）：启用开关、版本（正式/体验/开发）、默认落地页、码尺寸、线条颜色/透明底、缓存有效期、「试生成一张测试码」按钮与预览（测试图不入库或标记 `test=1`）；未配置 AppSecret 时整组禁用并提示先完成 Tab 1。
4. 空态：从未配置时，状态卡显示三步指引：① 微信公众平台获取 AppID/AppSecret；② 配置服务器 IP 白名单；③ 配置太阳码默认页（附官方文档外链，外链地址由前端常量维护，**不允许后端下发任意跳转 URL**）。

### 2.4 核心用户流程

**流程 P1：首次部署后配置收款（主路径）**

1. owner 登录 → 进入「支付设置」→ 状态卡显示「未完成（缺 5 项）」。
2. 按指引从微信商户平台复制：商户号、APIv3 密钥（自行设置的 32 位串）、商户证书序列号；上传 `apiclient_key.pem`；从微信支付公钥页面复制公钥 ID 与公钥 PEM；回调地址用「使用当前域名填充」得到 `https://<域名>/api/v1/callbacks/wechatpay/order`。
3. 点「连通性校验」（此时可先校验表单草稿，D7；或先保存）→ 分项全绿（证书签名有效、APIv3 可解密平台证书、回调公网可达且验签入口存活）。
4. 点「保存」→ 弹窗展示 old→new 清单（密钥类只显示「重新录入（不回显）」与指纹）→ 输入登录密码 → 确认。
5. 保存成功 → 状态卡：「已保存，配置 v3 已热生效」→ 引导做一笔 0.01 元联调（沿用 V4-B §4 计划，本规格不替代真钱联调）。
6. 若 V4-A 未交付：状态卡与验收报告明确「配置与验签就绪；真实 JSAPI 支付仍受 openid 阻塞（D12）」。

**流程 P2：轮换商户私钥/证书**

1. 微信商户平台申请新证书（新旧证书可并存）→ 后台替换私钥与序列号 → 连通性校验通过 → 保存热生效。
2. 轮换期回调验签不受商户私钥影响（回调使用微信支付平台公钥）；平台公钥轮换走 P3。

**流程 P3：微信支付公钥轮换（依赖 D5 方案）**

- 现状仅支持单个 `PAYMENT_PLATFORM_PUBLIC_KEY_ID`（V4-B 已知限制：轮换窗口无法同时信任新旧 ID）。
- 建议本包至少在数据模型上支持「多把平台公钥（`key_id` + PEM + 生效/失效时间）」，回调头 `Wechatpay-Serial` 命中任一有效公钥即验签通过；后台列表展示两把钥匙与「设为主用/停用」。若排期不允许，则页面明确提示「公钥轮换需在低峰停机窗口操作，保存后约 10 秒内全实例生效，期间回调可能 401，微信会重投」。

**流程 P4：配置太阳码**

1. 完成小程序凭据并校验通过 → 太阳码 Tab 开启 → 选 `release`（正式）/`trial`（体验联调）、填默认页 `pages/index/index` → 保存。
2. 业务员邀请时后端调 `wxacode.getUnlimited` 生成码图并缓存；失败时小程序邀请页显示明确「小程序码暂不可用，请联系管理员」占位（**继续遵守项目既有红线：不伪造可扫码图片**）。

**恢复路径**：任何保存失败保留表单可修正（现有 `fieldErrors` 模式）；校验失败不清空已填密钥（密钥输入框本身不落值到前端状态之外，提交失败后按浏览器密码框策略处理，建议保留在内存态直到离开页面）；配置错误导致热加载失败时，系统继续用旧配置收款，状态卡给错误原因与「重试加载」。

---

## 3. 字段清单与校验

> 校验在**前端行内 + 后端 422 字段级**双重执行；后端校验为最终口径。所有长度/字符规则在 `contracts/openapi.yaml` 与后端 `settings_admin.rs` 已有校验器基础上扩展。错误响应沿用 `422 ValidationFailed` 的 `details[].field/reason` 结构与现有可读 reason 文案映射（前端 `utils/errors.ts` 的 `humanizeReason`）。

### 3.1 小程序基础配置（分组 `miniprogram`，端点已存在需扩展）

| 字段（建议键名） | UI 名称 | 必填 | 格式 / 校验 | 来源 / 获取位置 | 依赖与说明 |
| --- | --- | --- | --- | --- | --- |
| `app_id`【已有】 | 小程序 AppID | 启用登录/太阳码/支付时必填 | 现有：≤64、ASCII 字母数字 `_-`；**建议收紧为微信形态 `^wx[0-9a-zA-Z]{16}$`（D-校验，后端评审；为防微信格式变化，警告但不硬拒的策略需 LEO 确认）** | 微信公众平台 → 开发管理 → 开发设置 | 是 AppSecret、code2Session、access_token、太阳码、支付 AppID（默认）的根依赖；改 AppID 后旧 AppSecret 必然校验失败 |
| `app_secret`【已有，加密】 | 小程序 AppSecret | 同上 | 只写不回显；1–1024 字符（现有上限）；微信实际为 32 位字符串，建议前后端加「长度应为 32」**警告级**提示（不硬拒，避免微信调整格式）；首尾空格按现有密码口径**不自动 trim**（现有测试明确「密码不 trim」，AppSecret 同理保持原样提交，由微信判定） | 微信公众平台 → 开发设置 → AppSecret（仅生成时可见，需管理员扫码） | 与 AppID 配对；重置 AppSecret 后旧值立即失效，需及时更新；写入需 confirm；**建议本包起小程序密钥写入也要求当前密码（现为仅 confirm）—【LEO 拍板 D1】** |
| `app_secret_masked` / `_configured` / `_updated_at`【已有】 | 状态展示 | — | 只读；掩码 `****` + 末 4 位，长度 ≤4 全 `****` | 后端 GET 返回 | 永不返回明文；掩码被视为低敏感但仍不进完整审计快照之外的渠道 |

**小程序凭据交叉规则**

- R-MP-1：仅当 `app_id` 与 `app_secret` 均已配置，才允许开启太阳码、发起「连通性校验」中的 token 校验；否则按钮禁用并提示缺项。
- R-MP-2：连通性校验成功不代表 `code2Session` 已接入（D12）；文案不得写成「小程序登录已可用」，应写「AppID/AppSecret 有效，可获取接口调用凭据」。

### 3.2 微信支付配置（分组建议新增 `wechat_pay` 或扩展 `payment`，见 §7.1）

| 字段（建议键名） | UI 名称 | 必填 | 格式 / 校验 | 来源 | 依赖与说明 |
| --- | --- | --- | --- | --- | --- |
| `online_pay_enabled`【已有】 | 在线支付开关 | — | 布尔；开启时触发完整性门禁（R-PAY-1） | 商户决策 | 关闭后下单走货到付款/已有路径，发起在线支付仍按现有 `422 PAYMENT_CHANNEL_DISABLED` 短路 |
| `wechat_mch_id`【已有】 | 微信支付商户号 | 开启在线支付必填 | 现有：≤64、ASCII 字母数字 `_-`；**建议收紧为 `^\d{8,20}$`（微信商户号为 10 位左右数字；D-校验）** | 微信支付商户平台 → 账户中心 → 商户信息 | 须与 AppID 在商户平台完成「AppID 账号绑定」（V4-B §2.3），否则下单报 appid/mchid 不匹配 |
| `wechat_pay_app_id`【新增，可空】 | 支付专用 AppID | 否 | 同 AppID 格式；留空时运行时取 `miniprogram_app_id`（D4） | 同小程序 AppID 或已绑定的公众号/其他小程序 AppID | V4-B 现状 env 用独立 `PAYMENT_APP_ID`；代码与文档约定「与 B2C 商城共用 AppID」。**默认复用 + 允许覆盖**，覆盖时状态卡提示「支付 AppID 与小程序 AppID 不一致，确认已在商户平台绑定」 |
| `wechatpay_api_v3_key`【已有，加密】 | APIv3 密钥 | 必填 | **恰好 32 字节/字符**（现有后端已强校验长度=32，沿用）；只写不回显；不 trim 提交 | 商户平台 → 账户中心 → API 安全 → APIv3 密钥（商户自行设置，平台不保存明文，丢失只能重置） | 用于回调解密（AEAD_AES_256_GCM）与 `/v3/certificates` 平台证书下载解密；重置后旧密钥加密的回调资源将无法解密，需在回调重投窗口前完成更新 |
| `wechat_mch_serial_no`【新增，明文标识】 | 商户证书序列号 | 必填 | 建议 `^[0-9A-Fa-f]{40,64}$`（微信证书序列号通常为 40+ 位十六进制大写）；长度 ≤128；规范化为大写存储；非法格式 422 | 商户平台 → API 安全 → 商户 API 证书 → 序列号；或本地 `openssl x509 -in apiclient_cert.pem -noout -serial` | 与商户私钥**必须成对匹配**；连通性校验用私钥签名请求，微信侧按序列号找证书验签，错配返回 `SIGN_ERROR`/401 |
| `wechatpay_mch_private_key`【新增，加密】 | 商户 API 私钥（`apiclient_key.pem`） | 必填 | PEM 文本：必须能被解析为 RSA/PKCS#8 私钥（现有 `ring`/RSA 栈可在保存时做**解析级校验**，不触网）；长度 ≤ 8192 字符（RSA2048 PEM 约 1.7KB，留余量）；必须含 `-----BEGIN ... PRIVATE KEY-----` 与 END 行；支持文件选择（前端 FileReader 读文本，不上传业务文件表）；粘贴/上传二选一；**保存时校验与序列号的配对关系只能靠连通性测试触网确认** | 申请商户 API 证书时下载的 `apiclient_key.pem`（只在申请时可得，丢失需重新申请证书） | 入 `app_secrets`（新 name，见 §4.1）；GET 不回显 PEM 与末 4 位（PEM 尾行无秘密区分度），改回：`configured` + 密钥长度/算法（RSA 2048）+ **公钥指纹 SHA-256(DER)** + `updated_at`；指纹由后端解析私钥推导，用于轮换核对 |
| `notify_url`【已有】 | 支付结果回调地址 | 必填 | 现有强校验直接沿用：≤500、仅 `https://`、合法 URL、禁 userinfo/控制字符/空白、禁内网/回环/链路本地/保留 IP 与 `localhost` 域名；生产必须 https | 固定路径 `https://<对外域名>/api/v1/callbacks/wechatpay/order`（路由已存在，契约 `/callbacks/wechatpay/order`） | 必须与商户平台配置一致；Nginx 须原样透传 body（验签依赖原始字节）、不得加 Basic Auth/改写（V4-B §2.3）；建议 UI 提供「使用当前域名填充」并在保存前做回调自检（§5.4-C3） |
| `wechatpay_platform_public_key_id`【新增，明文标识】 | 微信支付公钥 ID | 必填（公钥模式） | 建议 `^PUB_KEY_ID_[A-Za-z0-9]+$`（微信公钥模式 ID 形态 `PUB_KEY_ID_...`）；≤128；trim | 商户平台 → API 安全 → 微信支付公钥（公钥模式） | 回调头 `Wechatpay-Serial` 必须等于该 ID，否则 401（现有回调逻辑已实现）；多公钥方案见 D5 |
| `wechatpay_platform_public_key`【新增，加密】 | 微信支付公钥（PEM） | 必填（公钥模式） | 必须可解析为 RSA 公钥 PEM（`-----BEGIN PUBLIC KEY-----`）；≤4096 字符；保存时解析校验并展示指纹 | 商户平台下载「微信支付公钥」PEM | 用于回调 RSA-SHA256 验签；**注意与「商户 API 证书/平台证书模式」区分**：现有代码是「微信支付公钥模式」，不是自动下载平台证书模式；是否切换/兼容证书模式 **【LEO 拍板 D5】** |
| `refund_notify_url`【派生/只读或可选新增】 | 退款回调地址 | 否（M4 退款已在演进） | 同 `notify_url` 规则；默认由 `notify_url` 替换末段为 `/callbacks/wechatpay/refund` 派生展示；契约已有 `/callbacks/wechatpay/refund` 路径 | 系统派生 | 退款能力以 M4 交付为准；本包只保证地址展示与未来字段预留，不实现退款业务 |
| `api_base`【已有 env，后台只读】 | 微信支付 API 基址 | — | 生产恒为 `https://api.mch.weixin.qq.com`（现有生产硬锁，禁止改代理）；非生产可由 env 指向 mock | 系统 | 后台不提供编辑；仅在状态卡只读展示，避免误指向代理 |

**完整性依赖矩阵（保存与启用门禁，后端为最终裁决）**

- R-PAY-1：`online_pay_enabled=true` 的保存请求，必须满足：商户号、支付 AppID（含复用来源）、APIv3 密钥、证书序列号、商户私钥、公钥 ID、平台公钥、回调 URL 全部「已配置且通过格式校验」；否则 422，`details` 逐项列出缺失字段，错误码语义 `PAYMENT_CONFIG_INCOMPLETE`（建议 422，字段级；是否新增独立 code 由后端评审）。
- R-PAY-2：允许「先保存不完整草稿但保持在线支付关闭」；草稿保存同样过字段格式校验（格式错不能落库），但不强制完整性。
- R-PAY-3：仅替换单个密钥时，其他密钥保持原值（现有「留空表示不修改」语义）；`clear` 与同字段新值互斥（已有规则）；清除当前在线支付依赖的密钥时，若开关仍为开 → 422 或要求同时关闭开关（建议：弹窗中明确「清除后在线支付将自动停用」，后端在同一事务内把 `online_pay_enabled` 置 false 并在审计 before/after 体现；**【LEO 拍板】** 也可选择直接拒绝，二选一，建议自动停用更顺滑）。
- R-PAY-4：回调 URL 域名必须与后台实际对外域名一致；系统不主动信任请求 Host 头作为安全依据，「使用当前域名填充」仅作前端便利填充，最终以后端校验与自检结果为准。
- R-PAY-5：支付 AppID 与小程序 AppID 不一致时给警告（不阻断），因为存在同商户多 AppID 场景。

### 3.3 太阳码（小程序码）参数（新增分组 `sun_code`，落在小程序设置页 Tab2）

> 背景：邀请太阳码（业务员邀请 MP-P21）当前只有不透明 token 文本（`sun_code_payload="invite:<token>"`，token 30 天有效，见 `migrations/0003` 与 `docs/walkthrough/搁置决策.md` P-INV-5）。太阳码承载 scene，**scene 最大 32 字符**，因此码内只放 `invite=<token缩写>` 或直接放 token（需核 token 长度 ≤ 32；若 token 为 UUID/长串，需用短索引，**【后端评审】**），业务归因仍由 `POST /sales/invites/{token}/resolve` 完成，码本身不含敏感信息。

| 字段（建议键名） | UI 名称 | 必填 | 格式 / 校验 | 默认值建议 | 说明 |
| --- | --- | --- | --- | --- | --- |
| `sun_code_enabled` | 启用太阳码生成 | — | 布尔；开启前置：AppID/AppSecret 已配置且连通性校验通过（R-MP-1） | false | 关闭时邀请接口不返回码图，小程序显示占位说明（不造假码） |
| `sun_code_env_version` | 码版本 | 启用时必填 | 闭集 `release` / `trial` / `develop`（微信 `wxacode.getUnlimited` 的 `env_version`） | `release` | 联调期用 `trial`；**生产环境（`APP_ENV=production`）保存 `trial/develop` 时给强警告并要求勾选确认**（避免正式用户扫到体验码无权限打开） |
| `sun_code_default_page` | 默认落地页 | 启用时必填 | 小程序已发布页面路径，形如 `pages/index/index`（**不带前导 `/`、不带 query**；微信要求 page 不能带参数，参数走 scene）；长度 ≤128；校验必须在小程序 `app.json` pages 清单内（后端可内置一份允许清单或由配置维护，**【后端评审/D11】**） | `pages/index/index` | 邀请分享目标可为 home/product/page（现有 `share_target` 闭集），商品/微页面路径由后端按 token 对应的 share_ref 生成，不全部由本配置决定；本字段只是兜底默认页 |
| `sun_code_scene_prefix` | scene 前缀 | 高级项 | 建议固定 `invite`，长度 ≤8，仅小写字母/数字/`_`；实际 scene=`<prefix>=<token>` 且总长 ≤32，超限由后端改用短键 | `invite` | 一般不暴露给运营，放「高级设置」折叠；是否允许改 **【LEO 拍板 D11】** |
| `sun_code_width` | 码尺寸(px) | 否 | 整数 280–1280（微信取值范围） | 430（微信默认） | 海报印刷建议 ≥430，前端 canvas 可再缩放 |
| `sun_code_auto_color` | 自动主色 | 否 | 布尔；为 true 时 `line_color` 忽略 | false | 对应微信 `auto_color` |
| `sun_code_line_color` | 线条颜色 | 条件必填 | 当 `auto_color=false` 时可配；RGB 三个 0–255 整数或取色器 `#RRGGBB`；默认黑色 `{"r":0,"g":0,"b":0}` | 黑色 | 对应 `line_color:{r,g,b}`；前端取色器 + 数字校验 |
| `sun_code_is_hyaline` | 透明底 | 否 | 布尔；为 true 时返回透明底 PNG | false | 对应 `is_hyaline`；与海报 canvas 合成相关 |
| `sun_code_cache_ttl_seconds` | 码图缓存时长 | 否 | 整数 300–2592000（5 分钟–30 天）；默认与邀请 token 有效期对齐（30 天，P-INV-5 待 LEO 确认是否调整） | 2592000 | 同一 `(scene,page,env_version,样式参数哈希)` 命中缓存不重复调微信；token 失效后 resolve 仍会拦截，缓存图本身不授予权限 |
| `sun_code_rate_limit_per_min`（可选，系统级） | 生成限频 | — | 后端配置项，不建议给运营开放；默认全局限频（如 600 次/分，低于微信接口配额，**【后端评审】**） | — | 防邀请批量生成打爆微信配额 |

**太阳码交叉规则**

- R-SUN-1：AppSecret 更换后，集中缓存的 `access_token` 必须立即失效并强制刷新一次（否则旧 token 在短窗口内可能仍可用，但行为不可预期）。
- R-SUN-2：码图缓存 key 必须包含全部影响出码的参数（scene/page/env_version/width/color/hyaline/接口版本），任一参数变更不得命中旧图。
- R-SUN-3：微信返回错误（如 `41030` 页面不存在、`40164` IP 白名单、`45009` 频控）时，不缓存失败结果（或仅短 TTL 30–60s 防雪崩），并把可读原因回传管理端/日志（脱敏，见 §4.4）。
- R-SUN-4：缓存码图不等于授权：扫码后的 resolve、注册归因、邀请 token 过期判定维持现有后端规则不变。

### 3.4 运行状态与只读字段（GET 聚合，不可编辑）

| 字段 | 含义 |
| --- | --- |
| `config_source`（每分组/每字段） | `db` / `env` / `unset`；来源为 env 时字段只读并提示迁移 |
| `config_revision` / `saved_at` / `updated_by` | 配置版本（每次写 +1）、保存时间、保存人（姓名/ID） |
| `active_revision` / `reload_state` | 当前运行实例已加载版本与状态：`applied` / `pending` / `failed`（保留旧版）；多副本可返回各实例视图（若做不到实例级，至少返回本实例版本 + 轮询预期） |
| `gateway_adapter` | `wechat` / `disabled` / `local`（沿用现有 `PaymentGateway::adapter()`） |
| `checks` | 最近一次连通性校验：每项 `{code, status: pass/fail/skip, message_human, channel_code?, checked_at, request_id?}` |
| `master_key` 状态 | 主密钥环版本集合（现有 readiness 已能检查 `app_secrets.key_version` 覆盖情况）；只显示版本号，不显示密钥 |
| `callback_probe` | 最近一次回调自检结果（HTTP 状态、耗时、是否 401 符合预期、request_id） |

---

## 4. 安全要求

### 4.1 加密落库（复用 0025，不新造算法）

1. 所有密钥/私钥类字段只存 `app_secrets` 密文行（AES-256-GCM + 随机 12B nonce + AAD=凭据名 + `key_version`），**库中无明文列、无明文日志、无明文备份导出**。
2. 需扩展 `app_secrets.name` 的 CHECK 闭集（迁移号 **【后端评审/D14】**：当前最新迁移为 `0030_visit_photo_unique.sql`；`docs/walkthrough/执行批次.md` 记载 MP-B4 迁移「预计 `0031` 起」，但同时注明小程序码/微信登录**预计无迁移**。本包若新增迁移，开工前必须 rebase 最新主干串行占号，并同步 `EXPECTED_SCHEMA_VERSION` 与 `migrations/verify/` 断言）：
   - 新增建议名：`wechatpay_mch_private_key`、`wechatpay_platform_public_key`；
   - 若 access_token 落共享缓存表：`wechat_access_token`（短生命周期，也可仅内存，D6）；
   - 既有 `miniprogram_app_secret`、`wechatpay_api_v3_key` 直接复用。
3. 主密钥仍只来自 `APP_SECRETS_MASTER_KEY` 环境变量/部署密钥环，**不进后台、不入库**；主密钥丢失 = 全部密文不可解密，必须写入运维风险与备份要求（§9-R7）。后台不提供主密钥轮换操作界面（沿用 env 密钥环 + `APP_SECRETS_OLD_KEYS` 流程，见 `config.rs`），但状态卡可展示当前 key version 与 readiness 结果。
4. 私钥/PEM 写入前在服务端完成格式解析（失败 422，不加密垃圾数据）；加密与写库在同一事务；明文只存在于请求内存与加密瞬间，禁止 `tracing`/`Debug`/错误对象携带（所有相关 struct 手写 `Debug` 输出 `<redacted>`，沿用 `PaymentConfig`、`MiniLoginResult` 现有做法，遵守 AGENTS.md R9）。
5. 数据库备份（pg_dump/PITR）包含密文与主密钥分离保管要求：备份文件与主密钥不得存放于同一可访问位置；交付/运维文档需写明。

### 4.2 回显与掩码口径

| 字段类型 | GET 响应 | 审计 before/after |
| --- | --- | --- |
| AppID、商户号、证书序列号、公钥 ID、回调 URL、开关、太阳码非密参数 | 明文返回（商户号/回调在**审计快照**中按现有规则额外掩码：商户号掩码、notify_url 仅留 host；GET 页面正常显示明文以便核对） | 按现有 `audit_group_values` 掩码规则 |
| AppSecret、APIv3 密钥 | `configured` + `masked`（`****末4`）+ `updated_at`，永不返回明文；任何响应（含校验接口、错误响应、导出）不得带明文 | 只记字段名、操作 `set/replaced/cleared`、掩码 |
| 商户私钥、平台公钥 | **不适用末 4 位掩码**（PEM 尾部是固定 END 行）；返回 `configured`、`pem_kind`、`key_size`、`fingerprint_sha256`（公钥 DER 的 SHA-256，冒号分隔 hex）、`updated_at` | 只记字段名、操作、指纹；指纹可入审计（非秘密，便于轮换核对） |
| access_token | 任何接口/日志/审计不返回；校验成功只回 `token_issued=true, expires_in` | 不记 |
| 当前登录密码 | 仅用于二次确认校验（Argon2），不落审计/日志/响应（现有口径） | `confirmation:"password"`，无密码字段 |

**硬要求**：

- 不新增任何「查看明文/导出密钥」接口；现有 `SettingsAdminWorkflow::reveal_secret_internal` 是**服务端内部解密方法**，禁止为其加 HTTP 路由。
- 浏览器端：密钥输入框 `type=password`、关闭拼写/自动纠正（`autocomplete="new-password"` 用于新录入口）；页面离开/保存成功后清空内存中的新值；不写入 localStorage/sessionStorage（现有 token 存储策略之外不得缓存密钥草稿）。
- 截图/验收证据只允许出现掩码与指纹；测试与文档一律使用占位假证书（现有测试即一次性 RSA 密钥对）。

### 4.3 可见性与操作权限

1. **页面/接口级**：所有本包端点（含 GET 状态、连通性测试、预检）至少要求现有 `settings.manage`；无权限 → 403 `FORBIDDEN` 并写 `access.denied`（现有行为）；前端路由守卫与菜单按权限渲染（现有机制），但**后端必须独立鉴权（R12：前端隐藏不算权限）**。
2. **owner/管理员口径（D1，需 LEO 拍板）**，三选一：
   - 方案 A（**建议，改动最小**）：不引入 owner 角色；「owner/管理员」= 持有 `settings.manage` 的 Staff 权限组（现状迁移不回填，由引导账号 `admin.identity`+`admin.permission` 受控授予，且只能授予仅含 Staff 身份的组）；支付组写入继续强制当前密码（已实现），小程序/证书等新敏感写入对齐为「confirm + 当前密码」。
   - 方案 B（更严格）：新增独立敏感授权项 `settings.credentials.manage`（加入 `PERMISSION_CODES`，可与 `settings.manage` 组合：查看掩码需 `settings.manage`，写密钥/证书/发起连通性测试需 `settings.credentials.manage`），普通设置管理员只能改非密参数。适合「运营可改回调/太阳码，但只有技术负责人能换证书」的分工。
   - 方案 C：新增保留的 `owner` 标志/角色（凌驾权限组），仅 owner 可读写本包；改动涉及身份体系与会话版本，成本最大，不建议在本包做。
3. 即便采用方案 A，也建议把「清除密钥、停用在线支付、导入环境变量配置」列为**仅具备 `settings.manage` 且通过密码二次确认**的动作；连通性测试（会用私钥发起真实签名请求）同样要求 `settings.manage`，若采用 B 则要求 `settings.credentials.manage`。
4. 会话与授权失效同源（AGENTS R11）：权限变更/停用后旧会话按现有 `principal_auth_version` 机制失效，本包不另造会话逻辑。
5. 操作日志查看仍由 `audit.view` 控制（普通员工不可读超管日志，现有验收口径）；审计页支持按动作前缀 `settings.` / `secret.` / 建议新增 `settings.connectivity.` 过滤。

### 4.4 审计、日志与导出脱敏

1. **写操作审计**（沿用只追加 `audit_logs`，R4）：
   - 非密配置变更：复用 `settings.updated`，`object_type=shop_settings`（或新配置表名），`before_data/after_data` 为该分组快照（经 `mask_audit_secrets` + 支付字段专项掩码），含 `group`（建议新增枚举值 `wechat_pay`、`sun_code`）、`confirmation: explicit|password`、`config_revision`。
   - 密钥/证书写入、替换、清除：复用 `secret.updated`（现有 `append_secret_audit`），字段名/操作/掩码或指纹/`configured`，**不记 PEM、不记 APIv3、不记 AppSecret**。
   - 密码二次确认失败：`settings.confirm.denied`（现有，含限频 429：60 秒窗口 10 次）。
   - **新增建议动作**：
     - `settings.connectivity.tested`：记录测试类型（`miniprogram_token`/`wechat_pay_certificate`/`wechat_pay_apiv3`/`callback_probe`/`sun_code_preview`）、结果 `ok|failed`、微信侧错误码（如 `40164`/`SIGN_ERROR`，属可留痕的渠道码，不是敏感数据）、耗时、`request_id`；**不记请求体中的密钥**。
     - `settings.runtime.reloaded`：热加载成功/失败、`from_revision→to_revision`、失败原因（错误消息必须是白名单化后的可读文案，不允许拼接微信原始报文/密钥）。
     - `settings.config.imported`：从环境变量导入（D2 若做），记录导入了哪些字段名，不记值。
2. **日志脱敏**：
   - 复用并补充 `mask_audit_secrets` 的归一化键名匹配：确认 `wechatpay_mch_private_key`、`platform_public_key`、`apiv3_key`、`app_secret`、`private_key_pem`、`authorization`、`Wechatpay-Signature` 等均命中 `***`；现有递归掩码已覆盖 `privatekey/apikey/sessionkey/access_token/nonce/password_hash` 等归一化键，需补测试用例锁定新键名（含 JSON 字符串内嵌场景）。
   - `tracing` 日志：微信网关现有日志只打 `Wechatpay-Serial` 与通知 id（V4-B §4.3 第 6 条要求不出现私钥/APIv3/绝对路径）；新增 reload/test 日志遵守同口径；错误链 `{err:?}` 需检查 `reqwest`/`ring` 错误不含请求头（Authorization）——建议对外错误做白名单映射（§5.4）。
   - Nginx/网关访问日志：`/api/v1/admin/settings/*` 的请求体不落访问日志；对 query 中可能出现的 `invite_token` 等沿用 P-INV-6 的脱敏要求；回调路径日志保留 `Wechatpay-Serial` 头（排障需要）但不记录 Authorization 头。
3. **导出脱敏**：现有报表/结算导出与审计导出走同一审计/脱敏管线；任何「配置导出」需求（若 LEO 提出）**默认导出不含任何密钥/私钥**，只导出非密字段 + 掩码/指纹；本包不提供明文配置导出。
4. **数据导出/备份**：DB 逻辑备份含密文属正常，但需在运维手册注明备份加密与主密钥分离（§4.1-5）。

### 4.5 配置缺失/异常时的降级提示（不允许白屏或静默失败）

| 场景 | 后台表现 | 小程序/交易表现 |
| --- | --- | --- |
| 从未配置小程序凭据 | 状态卡「未配置」+ 三步指引；太阳码 Tab 禁用 | 手机号开发登录仅非生产；生产 `code2Session` 未配置时登录按钮给「登录暂不可用，请联系客服/管理员」（不暴露技术错误），**具体文案与是否保留手机号登录旁路需 D12** |
| AppID/AppSecret 错误（校验 40125/40013） | 校验结果红色项 + 可读原因 + 「去微信公众平台核对」指引 | 太阳码生成走失败占位；不影响浏览 |
| 支付配置不完整但开关开 | 保存即 422 字段清单；状态卡「还差 N 项」锚点定位 | 发起在线支付保持现有 `422 PAYMENT_CHANNEL_DISABLED`，小程序支付页提示「在线支付暂未开通，请选择货到付款或联系客服」（现有错误码已有前端映射，需补文案） |
| 证书/密钥错误（SIGN_ERROR、序列号不匹配、APIv3 解密失败） | 校验分项标红，给出对应排查动作（核对序列号/重新复制私钥/重置 APIv3）；热加载失败时继续运行旧配置并横幅告警 | 回调验签失败返回 401（现有协议），微信重投；下单若网关构造失败按渠道拒绝处理，不产生假成功 |
| 回调地址公网不可达 / Nginx 透传异常 | 回调自检失败：区分 DNS/TLS/超时/非预期状态码；若自检得到非 401（如 404/302/403 Basic Auth），明确提示「请求未到达回调处理，检查 Nginx 与域名」 | 支付成功但不到账时，现有 `POST /payments/{no}/sync` 主动查单可收敛；监控告警沿用 V4-B 前置要求 |
| 主密钥缺失/版本不覆盖密文 | readiness `secrets` down（现有能力）；后台所有密钥读写返回 fail-closed 错误页/错误提示「凭据加密服务不可用，请联系运维检查主密钥」，非密钥设置仍可读取 | 依赖解密的支付/登录不可用；readiness 与告警接入 |
| 微信侧限流（40164/45009） | 校验结果显示「出口 IP 未加白名单（当前出口 IP 可由后端在**受控校验响应**中回显给管理员，便于加白；该 IP 不算敏感）」/「调用过于频繁，请稍后再试」 | 码生成失败占位 + 缓存兜底旧码（若有） |
| 多实例版本不一致 | 状态卡「部分实例尚未生效（x/y）」；超过轮询窗口（建议 60s）未一致给警告与「重试发布」 | 无（支付回调任一副本均可验签，前提是配置最终一致） |

---

## 5. 交互细则

### 5.1 分组、保存与防重复提交

- 沿用现有「按组保存」：小程序组、太阳码组、支付各小节可合并为一次支付组 PUT（推荐，与现有 `group=payment` 一致），避免跨小节事务碎片化；太阳码独立保存（端点独立）。
- 所有 PUT 必须带 `Idempotency-Key`（前端 `newIdempotencyKey('settings-...')`，现有模式）；同键异参 409；保存中按钮 loading + 禁用 + 弹窗 confirm loading，禁止重复提交（覆盖「重复提交」验收项）。
- 前端纯逻辑（参考现有 `admin/src/views/settings/secrets.ts`）：生成 old→new `ChangeItem[]` 变更清单；密钥类 old 显示状态文案（未配置/`****1234`/指纹），new 显示「重新录入（只写不回显）」；无任何变更时主按钮禁用或提交时提示「至少提交一项变更」（现有校验）。
- 字段错误显示在对应 `el-form-item` 下方（`fieldErrors[field]`），顶部汇总 alert；422 details 映射不到字段时走全局错误条 + 技术详情折叠（现有 `confirmError/confirmDetail` 模式）。
- 加载/空/错误/403：直接复用 `PageHeader`、`ErrorState`、`el-alert`、骨架/`v-loading`、Forbidden 文案（现有页面已实现，新页不得退步）。

### 5.2 二次确认（分级）

| 动作 | 确认形式 |
| --- | --- |
| 保存普通非密变更（AppID、回调 URL、太阳码参数、开关） | 现有 `ChangeConfirmDialog` 展示变更清单，点「确认保存」（`confirm=true`） |
| 保存支付组任何变更（含现有 APIv3） | 变更清单 + **当前登录密码**（现有支付组强制，保留；错误 422 字段级、失败审计 + 429 限频） |
| 替换/清除 AppSecret、商户私钥、平台公钥、APIv3 密钥（建议对齐，D1） | 变更清单 + 当前密码；弹窗明确影响（「替换后旧证书立即失效，正在进行的退款/回调验签可能受影响」——按字段给准确影响文案） |
| 清除密钥 / 关闭在线支付 | 危险按钮（`type=danger` 或红色文字），弹窗需勾选「我已知晓影响」或输入「确认」二选一（建议勾选，避免输入成本）；清除与新值互斥（已有） |
| 生产环境保存 `trial/develop` 太阳码版本 | 额外警示勾选 |
| 连通性校验 | **不写配置、不改库**（除非 D7 选择草稿测试），不需确认弹窗，但按钮旁说明「将向微信发起一次真实校验请求」；同一操作者限频（建议 10 次/分钟，**【后端评审】**），并写 `settings.connectivity.tested` 审计 |

### 5.3 保存后生效方式（D3，需 LEO 拍板）

**推荐：热更新（运行时快照 + 网关原子替换）**

1. PUT 事务提交成功 → 本实例 `IntegrationConfigService.reload()`：解密 → 构造新快照与新 `WechatGateway`（内存 PEM）→ 原子 swap；构造/校验失败则保留旧快照，接口仍返回 200 保存成功但响应体 `reload_state=failed` + 可读原因（配置已落库，修正后可点「重新加载」或等下次轮询）。
2. PG `NOTIFY integration_config_changed`（带 revision）通知其他副本；各副本监听 + 10–15s 轮询兜底；状态接口对比 revision。
3. 前端保存成功 toast 区分文案：
   - 本实例与全部副本在阈值内一致：「已保存，配置 vN 已生效」；
   - 等待中：「已保存，约 10 秒内对所有服务实例生效」+ 状态卡轮询刷新；
   - 加载失败：「已保存，但运行时加载失败：\<原因\>；当前继续使用上一版有效配置」+「重试加载」按钮（`POST /admin/settings/runtime/reload`）。
4. 不需要重启；服务器 env 引导变量变更仍需重启（页面对 L0 变量不展示编辑入口，只在帮助文案说明）。

**备选（若热替换排期不做）**：保存仅入库，页面显著黄色横幅「配置已保存，需重启服务后生效（预计中断 \<1 分钟）」，并提供「复制重启命令」（`docker compose restart app` 之类，按部署文档给固定命令，不接受后台执行命令）；状态卡显示 `active_revision < saved_revision` 直到重启。**不允许**出现「保存了但不知道是否生效」的状态。考虑到用户目标明确写了「不用重发版」，重启提示方案只作为降级备选，**【LEO 拍板 D3】**。

> 注意：即使热更新，微信侧商户平台/公网域名/Nginx/IP 白名单等**外部前置条件**仍需运维配置（V4-B §2.3），页面清单必须列出这些「系统外步骤」并提供勾选项/文档链接，但不假装可由后台完成。

### 5.4 连通性校验（核心新增交互）

#### 5.4.1 校验项与实现方式（后端真实探测，不允许前端伪造）

| 编号 | 校验项 | 后端探测建议 | 成功判据 | 典型失败与可读文案（白名单映射） |
| --- | --- | --- | --- | --- |
| C1 | 小程序 AppID/AppSecret 有效 | 服务端调 `GET https://api.weixin.qq.com/cgi-bin/stable_token`（推荐 `stable_token`，`grant_type=client_credential`，`force_refresh=false`；或 `cgi-bin/token`） | 返回 `access_token`（只用于本次/写入缓存，不回传），`expires_in` | `40013` AppID 无效 → 「AppID 格式或取值有误，请核对后重新粘贴（注意不要带空格）」；`40125` AppSecret 无效 → 「AppSecret 不正确或已在微信侧重置」；`40164` → 「服务器出口 IP \<ip\> 不在小程序 IP 白名单，请前往公众平台添加」；超时/网络 → 「服务器无法访问微信接口，请检查出网与代理」 |
| C2 | 商户身份 + 证书私钥 + 序列号 | 用待校验配置构造 `WechatGateway`，调 `GET /v3/certificates`（带 `Authorization: WECHATPAY2-SHA256-RSA2048 ... serial_no` 签名） | HTTP 200 且微信返回证书列表 | `SIGN_ERROR`/401 → 「商户证书序列号与私钥不匹配，或私钥内容有误；请确认上传的是 apiclient_key.pem 且与序列号同一套证书」；`MCH_NOT_EXISTS` → 「商户号不存在或未开通微信支付」；`APPID_MCHID_NOT_MATCH` → 「AppID 与商户号未绑定」 |
| C3 | APIv3 密钥 | 用 C2 响应中的平台证书密文做 `AEAD_AES_256_GCM` 解密尝试（现有算法栈） | 能成功解密出平台证书 | 解密失败 → 「APIv3 密钥不正确（应为商户平台设置的 32 位密钥；重置过请用最新值）」 |
| C4 | 微信支付公钥 ID + 公钥 | 本地校验 PEM 可解析 + 指纹；可选地用该公钥对 C2 响应/或一次沙箱式回调样本做验签自测（不触网） | PEM 解析成功、ID 格式合法；自签自测通过 | 「公钥内容不是有效的 PEM 公钥」「公钥 ID 与公钥不配对（请从商户平台同一页面复制）」；真正的 `Wechatpay-Serial` 匹配只能等真实回调，文案需说明 |
| C5 | 支付回调公网链路自检 | 服务端向 `notify_url` 发一个**不带合法签名的探测 POST**（固定 small JSON，如 `{"_probe":true}`），期望命中现有回调入口并返回 **401**（现有无头/坏头即 401）；严格限频 + 仅允许已通过 SSRF 校验的 https URL | 收到 401 且响应体为标准错误信封（证明域名/Nginx/路由/body 透传正常） | DNS/TLS 失败 → 「回调域名无法解析或证书无效」；超时 → 「回调地址超时，检查 Nginx/安全组」；200/404/302/403 → 「请求未到达微信支付回调处理（状态 \<code\>），检查 Nginx 转发、Basic Auth、路由前缀与 body 改写」；返回 401 即**符合预期**，UI 不得显示为失败 |
| C6 | 太阳码试生成（可选按钮） | 用当前（或已保存）小程序凭据调 `wxacode.getUnlimited` 生成一张 `scene=probe`（或测试 token）小码 | `image/*` 二进制；前端展示预览 + 缓存策略说明 | 复用 R-SUN-3 错误映射；`41030` → 「默认落地页不存在或未发布」；`40164` 同 C1；`45009` 限频 |

#### 5.4.2 交互形态

- 支付页一个主按钮「连通性校验（已保存配置）」：后端用**已保存且解密成功**的配置逐项执行，返回 **200 + 分项结果数组**（校验动作本身执行了，渠道失败不算 HTTP 5xx；仅未登录 401、无权限 403、参数非法 422、限频 429、服务内部异常 5xx 用错误状态码）。
- 每项一行：图标（等待/进行/通过/失败/跳过）+ 名称 + 结果摘要 + 「如何修复」展开；失败项可点击锚点跳到对应表单字段。
- 校验中按钮 loading，允许「取消」仅取消前端等待（后端探测可继续完成并写审计，结果可在状态卡最近记录查看）。
- **草稿校验（D7）**：若支持「保存前测试刚粘贴的密钥」，测试请求需携带表单密钥（同 PUT 级别的 TLS/CSRF/权限/密码要求），后端**不落库、不写业务审计值**，仅写 `settings.connectivity.tested`（标记 `source=draft`，不含密钥）；为缩小密钥暴露面，**建议 V1 只测已保存配置**，用户先保存（保存本身有完整确认与密码）再测；格式级错误在保存前由前端 + 后端校验拦截。
- 校验结果不返回微信原始报文、不返回 Authorization 头；`channel_code` 与 `request_id` 可展示给实施/排障人员（request_id 是 V4-B 规定的排障唯一抓手）。
- 校验成功不替代 V4-B 的「0.01 元真实联调」与 V4-A openid 依赖；状态卡与交付文档必须保留这一限制说明。

### 5.5 生效方式汇总（页面必须明确告知）

| 变更类型 | 生效方式（目标） | 用户可见文案 |
| --- | --- | --- |
| 小程序 AppID/AppSecret、太阳码参数 | 保存后热生效（token 缓存主动失效） | 「已保存并生效；AppSecret 更新后系统会自动重新获取接口凭据」 |
| 支付非密参数（开关、回调 URL、太阳码等） | 热生效（回调 URL 用于下次下单；已创建支付单沿用其下单时 notify_url，由微信侧记录） | 「新发起的支付使用新回调地址；已下单未支付的单子仍用原地址直到关单」 |
| 支付证书/私钥/密钥/公钥 | 快照原子替换，热生效；失败保留旧版 | 见 §5.3 文案 |
| L0 引导环境变量（主密钥、DB、APP_ENV 等） | 需部署侧重启 | 「此项由服务器环境变量管理，如需变更请联系运维」（后台不提供入口） |
| 微信商户平台/公众平台外部配置（绑定、白名单、回调 URL 登记、证书申请） | 外部系统生效，可能有延迟 | 状态卡「系统外前置条件」清单 + 官方指引链接 |

---

## 6. 边界

### 6.1 与现有 env 的关系（最终口径以 D2 为准）

- **保持不变**：`DATABASE_URL`、`APP_SECRETS_MASTER_KEY(_VERSION/_OLD_KEYS)`、`APP_ENV`、绑定/metrics/日志/代理信任等引导变量；`deploy/.env.example` 继续只放占位。
- **逐步让位**：`PAYMENT_MCH_ID`、`PAYMENT_APP_ID`、`PAYMENT_MCH_SERIAL_NO`、`PAYMENT_PRIVATE_KEY_PATH`、`PAYMENT_APIV3_KEY`、`PAYMENT_PLATFORM_PUBLIC_KEY_ID`、`PAYMENT_PLATFORM_PUBLIC_KEY_PATH`、`PAYMENT_NOTIFY_URL` 从「必需启动项」降级为「首次迁移过渡期的可选来源」；`PAYMENT_GATEWAY` 保留（尤其 `disabled` 熔断语义）；`PAYMENT_API_BASE` 生产锁定不变。
- **兼容性**：现有 `crates/app/tests/` 中大量 env 装配测试（`config.rs` 单测、`b3_settings_credentials.rs`、`m2_ops.rs`、V4-B 算法测试）不得因新模型失效；建议以「env 仍可装配 + DB 覆盖」的兼容层过渡，并在同一工作包补齐 DB 快照/reload 测试。
- **主密钥不是业务配置**：即使全部支付参数入库，部署仍必须设置 `APP_SECRETS_MASTER_KEY`（否则现有 fail-closed 启动失败是正确行为，需在部署文档显著说明「首次部署先 `openssl rand -base64 32` 配置主密钥，再进后台填业务参数」）。

### 6.2 多环境如何区分（D10）

现状：一套部署 = 一个 `APP_ENV` + 一个数据库 + 一套主密钥；代码中没有租户/环境列。建议明确：

1. **dev/test/staging/prod 各自独立部署、独立数据库、独立主密钥**；配置不跨环境同步（避免测试证书污染生产）。
2. 微信侧建议：开发/体验使用**独立的测试小程序 AppID** 与（如可申请）微信支付测试商户；若只能共用同一小程序 AppID，用太阳码 `env_version=trial/develop` 区分码版本，用各自回调 URL 区分环境。
3. **微信支付回调 URL 是按商户号/API 配置登记的全局地址**：若多环境共用同一商户号，微信只会回调一个 URL，当前单回调路径无法按环境分流。因此**生产真实收款商户号不与测试环境共用**（强烈建议，列入风险 R9）；如必须共用，需后端在回调入口增加按路径/商户号的多环境分流（超出本包，需 LEO + 后端专项）。
4. 后台状态卡显示当前 `APP_ENV`（生产/开发徽标）与对外回调域名，防止在测试环境误填生产商户号；生产环境的危险操作沿用更严格文案（现有生产守卫）。
5. 太阳码 `env_version` 与 `APP_ENV` 联动建议：非生产默认 `trial`，生产默认 `release`；交叉错配给警告（§3.3）。

### 6.3 微信支付证书文件的存放与更新

**推荐方案：PEM 内容加密入库（`app_secrets`），不使用共享文件卷**

- 管理员在后台粘贴或选择本地 `apiclient_key.pem` / `wechatpay_pub_key.pem`，前端读为文本经 HTTPS 提交；后端解析校验后以现有 AEAD 加密存 `app_secrets`。
- 优点：多副本天然共享、随数据库备份、切换/回滚有审计与版本（配合 `config_revision`）、不依赖容器卷与宿主机文件权限。
- 安全代价与缓解：DB 被拖库时密文可能离线暴破——由「主密钥仅存于部署环境、与 DB 备份分离、AES-256-GCM、主密钥轮换机制」缓解；这与现有 APIv3/AppSecret 的威胁模型完全一致，不引入新类别风险，但需 **【LEO 拍板 D8】** 书面接受「商户私钥入库（加密）」。
- **备选方案**：继续使用 `PAYMENT_PRIVATE_KEY_PATH` 只读挂载（0400、应用用户属主，V4-B §2.3 已要求），后台只更新序列号等非密字段并提示「私钥文件更换需运维替换挂载文件并热加载/重启」；该方案满足「不改环境变量」但不满足「完全后台化」，作为 D8 的保守备选。
- **更新流程**：微信平台允许新旧证书并存 → 后台录入新私钥+新序列号（或新公钥 ID+PEM）→ C2/C4/C5 校验通过 → 保存原子切换 → 旧证书/旧公钥在确认无回调后由管理员在后台「清除」（清除写审计）；平台公钥多密钥窗口见 D5。
- **禁止事项**：私钥入 Git/镜像层/对象存储公开桶/业务文件表（`/files/{id}` 有下载鉴权但模型不匹配，不使用）；禁止后台提供私钥下载；容器临时文件（若实现必须落盘加载）需 `0600`、用完即删、启动清理（参考现有上传临时文件清理模式）。
- **到期管理**：商户 API 证书有有效期（通常 5 年），微信支付公钥也有轮换；状态卡展示后端从 PEM 解析出的证书/公钥过期时间（若 PEM 含证书；纯私钥无有效期，可结合证书序列号/平台证书接口），到期前 30/7 天在后台与（未来）通知中心提醒；本包至少做到状态展示，告警通道复用 G5-5/通知中心 **【LEO 拍板是否本期做提醒】**。

### 6.4 太阳码生成与缓存策略、access_token 管理

1. **access_token 集中管理**（微信规则：token 有效期 7200s，重复/并发刷新可能导致互相顶号）：
   - 建议后端新增 `WxTokenProvider` 端口：优先调微信 `stable_token`（`force_refresh=false`）；集中缓存 `(app_id → token, expires_at)`，提前 300s 过期；刷新加进程内单飞（single-flight）锁；多副本用 DB 行锁/`wx_token_cache` 表（加密存 token）选主刷新，或接受 stable_token 的幂等刷新（**【后端评审/D6】**）。
   - AppSecret 被替换/清除时主动 evict 对应 token；校验接口获取的 token 纳入同一 Provider，不另起旁路。
   - token 绝不返回前端、不入日志/审计（§4.2）。
2. **太阳码图片缓存**：
   - 缓存键 `sha256(scene|page|env_version|width|auto_color|line_color|is_hyaline|api_version)`；
   - 存储建议（D6 三选一）：① 新增 `wx_sun_code_cache` 表（`cache_key PK, app_id, scene, page, params_hash, content_type, image_bytea 或 file_key, expires_at, 审计列`）——与现有 PG 单一基础设施一致，推荐；② 复用现有文件存储 + 新 owner 类型（不可走公开匿名）；③ 仅进程内存（多副本重复出码、重启即失，只适合 V1 过渡）。
   - TTL 与邀请 token 30 天对齐（D11/P-INV-5）；过期或参数变更后重新生成；微信返回的错误不长期缓存。
   - 码图读取端点需鉴权（业务员本人/客户会话），建议扩展现有 `POST /sales/invites` 响应增加 `sun_code_url`（指向受控端点，如 `GET /sales/invites/{token}/sun-code`），而不是返回 base64 塞满 JSON；端点鉴权与属主校验 **【后端评审】**。
3. **生成时机**：邀请创建时**不同步阻塞**（微信 API 可能慢/失败），建议「先返回 token + 文本 payload，码图按需懒生成并缓存」：前端 invitation 页加载时请求码图端点，后端缓存未命中则实时生成（短超时，如 3s），失败返回明确占位状态；与现有小程序端「占位、不造假码」的实现衔接。
4. **配额与熔断**：对微信接口调用做全局限频与失败计数；连续失败（如 10 次/5 分钟）时短暂熔断（如 60s）直接走失败占位，避免故障放大；指标接入现有 `/metrics` 与 G5-5 告警（`wx_api_up`、`wx_token_refresh_total`、`sun_code_generate_total{result}`）。
5. **隐私合规**：scene 与码图不含客户手机号/姓名等 PII；邀请 token 为不透明随机串（现有设计）；小程序端隐私协议（S10 已有版本化协议）若新增相册保存海报等能力，需按微信隐私接口要求在小程序后台声明（**【LEO 拍板】** 合规项，非本规格可闭环）。

---

## 7. 后端新增/扩展接口假设（路径、字段、权限码）

> 原则：优先扩展现有端点与错误信封，契约（`contracts/openapi.yaml`）先行；所有写端点具备 `security: pcSession`、`CsrfToken`、`Idempotency-Key`（查询/测试类按表注明）；权限码默认 `settings.manage`，若 D1 选 B 则写/测试类替换为 `settings.credentials.manage`。下列为**建议契约**，需后端评审与契约测试（`contracts/check.mjs`）同步。

### 7.1 端点清单

| # | 方法 & 路径（`/api/v1` 前缀） | 用途 | 权限 | 关键变化 |
| --- | --- | --- | --- | --- |
| E1 | `GET /admin/settings/miniprogram` | 读小程序配置 + 太阳码配置 + 运行/校验状态 | `settings.manage` | 响应扩展 `sun_code` 对象、`runtime`、`checks` 摘要 |
| E2 | `PUT /admin/settings/miniprogram` | 写 AppID/AppSecret（已有）+ 太阳码参数（新增同端点分组或独立 E3） | `settings.manage`（+建议密码，D1） | body 增 `sun_code`；仍 `confirm` + 幂等；AppSecret 只写 |
| E3（可选，推荐） | `GET/PUT /admin/settings/sun-code` | 太阳码独立分组读写 | `settings.manage` | 独立幂等作用域 `settings.sun_code.update`，便于单独审计与前端 Tab 保存 |
| E4 | `GET /admin/settings/wechat-pay` | 读完整支付配置（全掩码/指纹/来源/版本/状态） | `settings.manage` | 替代/聚合现有 `GET /admin/settings/shop?group=payment`；**或**保留旧端点并扩展其 `values` schema（见 7.2 选型） |
| E5 | `PUT /admin/settings/wechat-pay` | 写支付全组（含 PEM 文本字段） | `settings.manage` + `current_password` + `confirm=true` + 幂等 | 新幂等作用域 `settings.wechat_pay.update`；事务内加密落库 + revision+1 + 触发 reload |
| E6 | `POST /admin/settings/wechat-pay/test` | 连通性校验（已保存配置；可选 draft） | `settings.manage`（或 `settings.credentials.manage`）；限频；CSRF | body `{ "use_saved": true }` 或 `{ "draft": {...}, "current_password": "..." }`（D7）；返回 200 分项结果 |
| E7 | `POST /admin/settings/miniprogram/test` | 小程序 token 校验 + 可选太阳码试生成 | 同上 | body `{ "checks": ["token","sun_code"], "draft"? }` |
| E8 | `POST /admin/settings/runtime/reload` | 手动重试热加载（可选；自动失败后的兜底） | `settings.manage` + 幂等 | 返回本实例 `active_revision/reload_state`；写 `settings.runtime.reloaded` |
| E9（D2 可选） | `POST /admin/settings/wechat-pay/import-env` | 显式从服务器 env 导入并加密保存 | `settings.manage` + `current_password` + 幂等 | 仅当 env 存在对应值时可导入；响应只含导入字段名；审计 `settings.config.imported` |
| E10（太阳码业务侧） | `GET /sales/invites/{token}/sun-code` | 取邀请太阳码图片（受控、鉴权、懒生成） | 业务员本人会话/客户会话（按现有 invite 归属与 resolve 规则，**【后端评审】**） | `200 image/png` 或 `202/409 + {status:"unavailable", reason}`；命中缓存；不返回 base64 JSON |
| E11（可选状态聚合） | `GET /admin/settings/integrations/status` | 两页状态卡聚合（完整度、版本、校验摘要、外部前置 checklist 状态由前端静态维护） | `settings.manage` | 若不做聚合则各 GET 自带状态 |

**与现有端点的兼容选型（后端评审）**：

- 方案 i（**推荐前端改动小、契约清晰**）：保留 `GET/PUT /admin/settings/shop?group=payment`，把新字段加进 `ShopSettingsPayment` / `ShopSettingsPaymentInput`（PEM 作为只写字段），`clear` 枚举扩展 `wechatpay_mch_private_key`、`wechatpay_platform_public_key`；连通性测试用新 E6。
- 方案 ii：新增 E4/E5 独立资源，旧 payment 分组保留 cod/online 开关或整体废弃并在契约标注 deprecated 过渡版本。考虑到现有前端 `ShopSettingsView.vue`、`admin/src/api/settings.ts`、契约与 `b3_settings_credentials.rs` 测试都围绕 `group=payment`，**建议选 i**，仅在字段数量导致 schema 臃肿时再拆 E3/E4。

### 7.2 主要 Schema 假设（示意，最终以 OpenAPI 为准）

```yaml
# GET /admin/settings/shop?group=payment 响应 values 扩展（示意）
ShopSettingsPayment:
  type: object
  properties:
    cod_enabled: { type: boolean }
    online_pay_enabled: { type: boolean }
    wechat_mch_id: { type: string }
    wechat_pay_app_id: { type: string, nullable: true }      # 空=复用 miniprogram app_id
    notify_url: { type: string }
    wechat_mch_serial_no: { type: string }
    wechatpay_platform_public_key_id: { type: string }
    wechatpay_api_v3_key_configured: { type: boolean }
    wechatpay_api_v3_key_masked: { type: string, nullable: true }
    wechatpay_api_v3_key_updated_at: { type: string, format: date-time, nullable: true }
    wechatpay_mch_private_key:                               # 只返回元数据，不返回内容
      type: object
      properties:
        configured: { type: boolean }
        kind: { type: string, nullable: true }               # rsa_pkcs8_private_key
        key_size: { type: integer, nullable: true }          # 2048
        fingerprint_sha256: { type: string, nullable: true }
        updated_at: { type: string, format: date-time, nullable: true }
    wechatpay_platform_public_key:
      type: object
      properties:
        configured: { type: boolean }
        fingerprint_sha256: { type: string, nullable: true }
        key_size: { type: integer, nullable: true }
        updated_at: { type: string, format: date-time, nullable: true }
    config_source: { type: string, enum: [db, env, mixed, unset] }
    config_revision: { type: integer, format: int64 }
    runtime:
      type: object
      properties:
        gateway_adapter: { type: string, enum: [wechat, disabled, local] }
        active_revision: { type: integer, format: int64 }
        reload_state: { type: string, enum: [applied, pending, failed, restart_required] }
        reload_error_human: { type: string, nullable: true }
    latest_check: { $ref: '#/components/schemas/ConnectivityReport' }

# PUT 入参（只写；留空=不修改；clear 与同字段值互斥）
ShopSettingsPaymentInput:
  type: object
  properties:
    cod_enabled: { type: boolean }
    online_pay_enabled: { type: boolean }
    wechat_mch_id: { type: string, maxLength: 64 }
    wechat_pay_app_id: { type: string, maxLength: 64 }
    notify_url: { type: string, maxLength: 500 }
    wechat_mch_serial_no: { type: string, maxLength: 128 }
    wechatpay_api_v3_key: { type: string, minLength: 32, maxLength: 32, writeOnly: true }
    wechatpay_mch_private_key_pem: { type: string, maxLength: 8192, writeOnly: true }
    wechatpay_platform_public_key_id: { type: string, maxLength: 128 }
    wechatpay_platform_public_key_pem: { type: string, maxLength: 4096, writeOnly: true }
    current_password: { type: string }
    confirm: { type: boolean }
    clear:
      type: array
      items:
        type: string
        enum: [wechatpay_api_v3_key, wechatpay_mch_private_key, wechatpay_platform_public_key]

ConnectivityReport:
  type: object
  properties:
    checked_at: { type: string, format: date-time }
    source: { type: string, enum: [saved, draft] }
    overall: { type: string, enum: [pass, partial, fail] }
    checks:
      type: array
      items:
        type: object
        required: [code, status]
        properties:
          code: { type: string, enum: [miniprogram_token, mch_identity_sign, apiv3_decrypt, platform_key, callback_probe, sun_code_preview] }
          status: { type: string, enum: [pass, fail, skip, running] }
          message_human: { type: string }
          channel_code: { type: string, nullable: true }
          request_id: { type: string, nullable: true }
          elapsed_ms: { type: integer }
```

太阳码 schema（E2/E3）要点：`sun_code:{enabled, env_version, default_page, scene_prefix, width, auto_color, line_color:{r,g,b}, is_hyaline, cache_ttl_seconds, updated_at}`，写 `confirm` + `Idempotency-Key`，GET 明文返回（非密）。

### 7.3 权限码与错误码

- **权限码**：复用 `settings.manage`（默认建议）；D1 方案 B 新增 `settings.credentials.manage`（需加入 `PERMISSION_CODES`、契约授权说明、权限组页面自动渲染——现有权限组页由后端 `permission_codes` 下发，前端不得硬编码）。`audit.view`、`admin.permission` 维持现状。
- **复用错误码**：`UNAUTHORIZED`(401)、`FORBIDDEN`(403，写 `access.denied`)、`VALIDATION_FAILED`(422，字段级 `details`)、`IDEMPOTENCY_KEY_REUSED`(409)、`RATE_LIMITED`(429，带 `Retry-After`/`retry_after_seconds`，复用支付密码 60s/10 次与测试限频)、`INTERNAL`(500，不泄露明文)。
- **建议新增语义码（后端评审，可只做 reason 不新增 code）**：
  - `PAYMENT_CONFIG_INCOMPLETE`（开启在线支付但缺项，422）；
  - `CONFIG_RELOAD_FAILED`（保存成功但运行时热加载失败，建议 200 体内 `reload_state=failed`，而非错误码，避免「保存到底成没成」歧义）；
  - `CONNECTIVITY_CHECK_FAILED` 不作为 HTTP 错误（结果在 200 报告内）；
  - `WX_UPSTREAM_ERROR`（微信不可达/5xx，502 或 200 报告内 fail，**建议报告内表达**，不把微信错误透传为 5xx 风暴）。
- **CSRF/幂等**：所有写与测试 POST/PUT 遵循现有 `CsrfToken` 参数与 `Idempotency-Key` 约定；测试接口的幂等键可由前端每次点击新生成（测试不做结果去重，仅防重复提交）。

---

## 8. 验收用例

> 编号规则：AC-MP 小程序、AC-PAY 支付字段与保存、AC-SEC 安全、AC-CONN 连通性、AC-HOT 生效与多实例、AC-SUN 太阳码、AC-ENV 环境边界、AC-REG 回归。每条均需按团队参考资料要求记录：需求编号、身份、前置数据、操作、预期、实际、版本、环境、脱敏截图。浏览器/真机/线上证据分别归档到 `docs/walkthrough/` 既有证据目录风格。

### 8.1 小程序配置（AC-MP）

- **AC-MP-01 读取掩码**：有权限账号 GET 小程序设置 → 200；`app_id` 明文；`app_secret` 仅有 `configured/masked/updated_at`，响应体与响应头任何位置无明文（契约测试 + 测试断言扫描）。
- **AC-MP-02 保存 AppID/AppSecret**：合法值 + confirm + 幂等键 → 200；DB `app_secrets` 行为密文（`cipher_text` 不含明文、nonce 12B、`key_version` 正确）；审计含 `settings.updated` 与 `secret.updated`（掩码/操作 set）；前端 toast 与状态卡正确。
- **AC-MP-03 校验拦截**：AppID 含空格/非法字符、AppSecret 空串提交、同时录入与 clear、无任何变更 → 前端拦截或 422 字段级错误，定位到字段；错误后表单已填内容可修正重试（密钥框策略按 §4.2）。
- **AC-MP-04 二次确认与取消**：点保存先出确认弹窗，清单正确（旧值掩码→新值「不回显」）；取消不产生任何写入与审计；确认后按钮 loading 防重复点；重放同一幂等键返回同一响应（200 重放），同键异参 409。
- **AC-MP-05 无权限**：仅含其他权限（如 `order.view`）的账号看不到菜单/路由守卫进 403 页；直接 `PUT/GET` URL 返回 403 且写 `access.denied`；不泄露配置。
- **AC-MP-06 未配置空态**：清空 AppSecret（clear）后状态卡显示「未配置」与指引；太阳码 Tab 禁用并说明原因；小程序侧相关功能显示降级占位而非报错白屏。

### 8.2 支付配置（AC-PAY）

- **AC-PAY-01 完整格式校验**：商户号非数字/超长、序列号非 hex/长度异常、公钥 ID 前缀错误、回调 URL 为 `http://`/带 userinfo/`127.0.0.1`/`localhost`/内网 IP/含空格控制符、APIv3 非 32 位、PEM 内容损坏 → 各自 422 且 `details.field` 正确；合法 PEM（测试生成的 RSA 密钥对）可保存。
- **AC-PAY-02 完整性门禁**：`online_pay_enabled=true` 但缺私钥/公钥/序列号等 → 422 `PAYMENT_CONFIG_INCOMPLETE` 风格字段清单，前端状态卡「还差 N 项」锚点可跳转；关闭开关时允许保存不完整草稿。
- **AC-PAY-03 支付密码二次确认**：支付组保存缺 `current_password` → 422；错误密码 → 422 字段级 + `settings.confirm.denied` 审计；连续失败 10 次/60s → 429 + `Retry-After`（沿用 `b3_settings_credentials.rs::password_attempt_rate_limit_returns_429_and_audits_denied`）；密码不出现在审计、日志、响应。
- **AC-PAY-04 密钥只写不回显**：GET 支付配置不含 APIv3/私钥/公钥 PEM；私钥仅回指纹/长度/类型；抓包与浏览器 Network 响应断言无 PEM/密钥片段。
- **AC-PAY-05 清除互斥与联动**：同请求带新私钥 + `clear` 私钥 → 422；清除仍被在线支付依赖的密钥并保存 → 按 D-联动口径（建议自动停用开关，审计 before/after 体现）或被拒绝（以最终决策为准，二选一锁定后补测试）。
- **AC-PAY-06 回调地址规则回归**：现有 `validate_notify_url` 的全部 SSRF 用例（IPv4/IPv6 保留段、CGNAT、6to4/NAT64、尾点域名、控制字符等）对新端点同样生效；生产环境 http 回调被拒。
- **AC-PAY-07 审计脱敏**：保存后查审计详情（`audit.view` 账号），`before_data/after_data` 中 APIv3/私钥/公钥为 `***` 或仅指纹，notify_url 仅 host，mch_id 掩码；无 `authorization`/`Wechatpay-Signature`/PEM；无 `audit.view` 账号访问日志列表 403。

### 8.3 安全（AC-SEC）

- **AC-SEC-01 加密与主密钥**：直连数据库检查全部新增秘密名均为密文；用错误主密钥/错误版本无法解密；`key_version` 不在密钥环时 readiness `secrets` down（沿用现有测试），后台密钥读写得到友好 fail-closed 提示。
- **AC-SEC-02 永不回显明文**：覆盖 GET、PUT 响应、422/500 错误体、连通性报告、审计列表/详情、导出 CSV、`/metrics`、服务日志、request_id 关联日志——自动化扫描测试密钥特征串（参考现有 `b3_settings_credentials` 快照/恢复测试与日志捕获测试）。
- **AC-SEC-03 日志/导出递归脱敏**：构造含 `wechatpay_mch_private_key`、`platform_public_key`、`apiV3Key`、`Authorization`、嵌套 JSON 字符串的审计 payload → `mask_audit_secrets` 后全部 `***`；导出文件同样脱敏（补单测锁定键名归一化）。
- **AC-SEC-04 权限矩阵**：分别用 owner/引导账号、仅 `settings.manage` 管理员、仅 `audit.view`、普通业务员、未登录会话访问 E1–E11 → 结果符合 §4.3 矩阵；若启用方案 B，额外验证「有 settings.manage 无 credentials.manage 可看掩码不可写/不可测试」。
- **AC-SEC-05 测试接口不泄密不滥用**：连通性测试响应无明文密钥/原始 Authorization；draft 测试不落库（DB 快照对比）；超频率 429；测试动作有审计；未授权 403。
- **AC-SEC-06 浏览器侧**：密钥输入不写 localStorage/sessionStorage/URL query；离开页面后内存草稿释放；页面无第三方脚本把密钥外发（CSP 现状复核）；截图证据仅掩码/指纹。
- **AC-SEC-07 备份分离（运维验收）**：按运维文档验证 DB 备份文件不含主密钥（主密钥由 env/密钥挂载持有），恢复演练时密文可在持有主密钥的环境解密。

### 8.4 连通性校验（AC-CONN）

- **AC-CONN-01 小程序成功**：用微信测试凭据（或 mock 服务，开发环境 `PAYMENT_API_BASE`/微信 API mock）C1 返回 pass 且不回显 token；审计 `settings.connectivity.tested=ok`。
- **AC-CONN-02 小程序失败可读**：模拟 40125/40013/40164/超时 → 报告分项 fail + 对应中文修复指引 + `channel_code/request_id`；页面失败项可跳转对应字段；不出现原始异常堆栈给普通管理员（技术详情折叠仅开发/生产按现有错误细节策略）。
- **AC-CONN-03 支付证书与 APIv3**：用一次性 RSA 密钥对 + 构造的 `/v3/certificates` mock（沿用 `crates/adapters/src/payment/wechat.rs` 现有不触网测试风格）验证 C2/C3/C4 全路径：签名构造正确、APIv3 解密成功；错私钥/错序列号/错 APIv3 分别得到可区分的失败项。
- **AC-CONN-04 回调自检**：对本地/预发回调入口探测 → 401 判定 pass；对一个返回 404/302/403 的地址 → fail 且文案指向 Nginx/路由；探测受 SSRF 规则与限频约束（内网地址在保存校验阶段即被拒，无法成为探测目标）。
- **AC-CONN-05 报告不阻塞保存**：微信不可达时保存仍可成功（格式/加密正确前提下），状态卡保留「未校验/校验失败」；不得把「微信暂时不可达」等同于「配置已损坏」。

### 8.5 热更新与多实例（AC-HOT）

- **AC-HOT-01 单实例热生效**：保存新 APIv3/私钥/回调 URL → 不重启进程，新发起支付/下单签名与回调验签使用新快照；`saved_revision=active_revision`，状态「已生效」；审计 `settings.runtime.reloaded`。
- **AC-HOT-02 原子性**：reload 时构造失败（如解密后 PEM 损坏——正常应被保存校验拦截，此处模拟运行时异常）→ 旧网关继续服务，`reload_state=failed` 且错误可读，`POST /runtime/reload` 修复后恢复；期间无「半新半旧」请求（并发下全部走同一 Arc 快照）。
- **AC-HOT-03 多副本一致**：双实例环境保存 → NOTIFY + 轮询后两副本 `active_revision` 一致；在阈值（建议 60s）内状态卡变「已生效」；停掉 NOTIFY 通道时轮询兜底仍收敛（测试可禁用 LISTEN）。
- **AC-HOT-04 重启备选路径（若 D3 选重启提示）**：保存后状态持续 `restart_required` 并显示固定重启指引；重启后 `applied`；不得出现无提示的「待重启」。
- **AC-HOT-05 熔断优先**：设置 `PAYMENT_GATEWAY=disabled` 启动时，即使 DB 有完整配置，网关仍为 disabled，状态卡显示 env 熔断来源；去掉熔断重启后恢复 DB 配置（若 D2 采用该语义）。

### 8.6 太阳码（AC-SUN）

- **AC-SUN-01 参数校验**：scene 超长（前缀+token>32）、page 带前导 `/` 或 `?`/不存在、width 越界、RGB 越界、生产选 trial 未确认 → 422/前端拦截。
- **AC-SUN-02 生成与缓存**：邀请创建后懒生成码图 → 200 图片；相同参数第二次命中缓存（微信调用计数不增/缓存行命中）；改颜色/版本/page 后 key 变化重新生成；TTL 过期后重新生成。
- **AC-SUN-03 token 集中管理**：连续多次校验/出码不产生并发刷新风暴（single-flight/共享缓存验证）；替换 AppSecret 后旧 token 缓存被清除并重新获取。
- **AC-SUN-04 失败降级**：模拟 `41030/40164/45009/超时` → 码端点返回 unavailable 状态，小程序邀请页显示「小程序码暂不可用」占位（**不得出现伪造可扫码图**，沿用 MP-B2 测试红线）；管理端报告可读原因；失败结果不被长缓存。
- **AC-SUN-05 鉴权**：未登录/非归属业务员访问 `GET /sales/invites/{token}/sun-code` 被拒；码图响应不被共享缓存/CDN 公开缓存（`Cache-Control: private/no-store` 按鉴权内容策略）。
- **AC-SUN-06 真机验收（依赖微信环境）**：体验版/正式版分别扫码 → 正确进入对应 page 与 scene 归因；邀请 token 过期后扫码进入但 resolve/注册归因按现有规则处理（不报错崩溃）。

### 8.7 环境/迁移/回归（AC-ENV/AC-REG）

- **AC-ENV-01 迁移升级**：从 `0030` 主干升级到本包迁移 → `app_secrets` 新 name CHECK、新列/新表、角色授权（`b2b_app`/`b2b_ro` 沿用 0025 最小授权风格）、升级断言（`migrations/verify/003x_*_assert.sql`）与 `EXPECTED_SCHEMA_VERSION` 同步；存量 `shop_settings` 行默认值不破坏现有支付/小程序 GET。
- **AC-ENV-02 env 兼容**：不配置任何新 env、仅 DB 配置即可走通；保留 env 配置启动的旧路径测试通过；DB 优先/来源标识正确（按 D2 最终口径）。
- **AC-ENV-03 生产守卫**：`APP_ENV=production` 下 http 回调、local 网关、非官方 api_base、trial 太阳码（未确认）均被拒/强警告；开发环境 mock 能力不受影响。
- **AC-REG-01 支付主链路回归**：货到付款、在线支付下单（mock 网关）、回调入账幂等/重复通知 200、主动 sync、`PAYMENT_CHANNEL_DISABLED/REJECTED` 422 等 M2/V4-B 既有测试全绿。
- **AC-REG-02 设置域回归**：店铺/交易/地图凭据、权限组授予、审计日志页、幂等/限频/readiness 等 `b3_settings_credentials.rs` 既有用例全绿；前端 `ShopSettingsView.test.ts`、`SecretSettingsView.test.ts`、`adminNav.test.ts`、路由测试更新并通过。
- **AC-REG-03 契约一致性**：`contracts/check.mjs` 与 Rust 契约测试通过；OpenAPI 新增端点/字段/枚举/错误码与实现一致。
- **AC-REG-04 小程序回归**：邀请页、注册归因、requestGuard、devMock 相关测试不因太阳码接线失败而红；未配置太阳码时行为与当前占位版本一致。

---

## 9. 风险清单

| # | 风险 | 影响 | 缓解 / 应对 | 责任/决策 |
| --- | --- | --- | --- | --- |
| R1 | **V4-A 未接入 `code2Session`，无 openid** | 即使支付参数全配对，真实 JSAPI 下单仍被微信 `PARAM_ERROR` 拒；端到端「配置完即可收款」无法在本包独立闭环 | 规格明确前置依赖；状态卡/验收报告区分「配置就绪」与「交易联调就绪」；排期上明确 V4-A 是否同包/先行（D12） | LEO/后端排期 |
| R2 | 微信支付真实联调为 0 次（V4-B 结论），回调验签仅单测 fixture 验证 | 证书/公钥/回调格式的真实错误只能在联调暴露 | 本包连通性校验前置暴露 80% 配置错误；保留 V4-B §4 的 0.01 元联调计划与 8 项观察记录；上线门禁不降低 | 实施/后端 |
| R3 | 回调域名/Nginx/HTTPS/body 透传/IP 白名单属系统外配置 | 后台配置正确仍收不到回调；`40164` 等 | 状态卡「系统外前置条件」清单 + C5 自检 + 部署文档；实施交付时逐项勾选 | 运维/实施 |
| R4 | 单平台公钥 ID 不支持轮换窗口（V4-B 已知限制 2） | 公钥轮换期间回调 401、微信重投，可能延迟入账 | 多公钥模型（D5）或低峰停机轮换预案 + 监控 401 突增告警 | LEO/后端 |
| R5 | 商户私钥/公钥加密入库扩大 DB 泄露影响面 | 备份/库被拖后密文可被离线攻击 | 沿用 AES-256-GCM + 主密钥 env 分离 + 备份加密与访问控制；安全评审书面接受（D8）；不提供明文导出 | LEO/安全/运维 |
| R6 | 主密钥丢失或轮换不当 | 全部已存凭据不可解密，支付/登录/太阳码全停 | 主密钥备份与保管制度；`APP_SECRETS_OLD_KEYS` 轮换流程；readiness 版本覆盖检查；恢复演练（AC-SEC-07） | 运维 |
| R7 | 多副本配置不一致 / NOTIFY 丢失 | 部分实例用旧证书，回调或下单随机失败 | 版本号 + NOTIFY + 轮询兜底 + 状态卡实例视图（尽力）+ reload 审计与告警；原子快照替换 | 后端 |
| R8 | 微信 access_token 并发刷新互踢、太阳码接口限频 | 太阳码/小程序接口间歇性失败 | stable_token + 集中缓存 + single-flight/DB 选主 + 全局限频 + 熔断降级占位 | 后端 |
| R9 | 多环境共用商户号/小程序 AppID | 回调只有一个 URL，测试流量污染生产或回调错环境 | 环境独立商户号/AppID 为强建议；共用需专项分流（D10）；状态卡环境徽标与错配警告 | LEO/运维 |
| R10 | 连通性测试/回调自检被滥用（SSRF、频控、用私钥签名外发） | 探测请求打向内网或消耗微信配额/签名能力被滥用 | 复用 notify_url SSRF 强校验、仅 https 公网、限频、CSRF/幂等/权限、审计；draft 测试需密码（D7） | 后端/安全 |
| R11 | 审计/日志意外记录新密钥字段（如 PEM 换行、Authorization 头、微信原始报文） | 密钥经日志/审计/导出泄露 | 复用递归脱敏并补新键名测试；对外错误白名单；日志规范评审；验收 AC-SEC-02/03 全链路扫描 | 后端/测试 |
| R12 | 保存与生效语义不清（以为保存即生效但实际需重启/外部配置） | 实施误判、故障定位慢 | 强制状态卡三态（已生效/等待/需重启）+ 系统外 checklist + 校验报告；文案经设计评审 | 设计/前端 |
| R13 | 证书/密钥到期或微信侧重置（AppSecret、APIv3）后未及时更新 | 支付/登录突然失败 | 指纹与到期时间展示、到期提醒（本期至少状态展示）、G5-5 告警、轮换 SOP 文档 | LEO/运维 |
| R14 | 迁移编号与 MP-B4（预期 0031）冲突；契约/测试串行冲突 | CI 阻塞、返工 | 开工前 rebase 最新主干确认迁移号；契约先行；按 AGENTS 串行迁移要求占号 | 后端 |
| R15 | 太阳码 scene 32 字符限制与 token 长度冲突 | 码生成失败或归因丢失 | 后端短索引/短 token 方案评审；不把完整 token 强塞 scene；归因仍走 resolve | 后端 |
| R16 | 微信小程序隐私/海报保存相册合规 | 小程序审核被拒 | 隐私协议版本化（已有 S10）+ 微信隐私接口声明 + 相册授权文案；需业务/LEO 确认 | LEO/小程序 |
| R17 | 紧急止血能力不足（误配置热更新立即影响全实例） | 错误证书/开关即时扩散 | 保留 env 熔断 `PAYMENT_GATEWAY=disabled`（D2）；reload 失败保留 last-known-good；危险操作密码+确认+审计；后续可考虑「先校验通过再允许保存生效」的门禁（本规格已支持先测后存，是否强制 C2/C3/C4 全绿才能保存开启态由 D7 关联决策） | LEO/后端 |

---

## 10. 需 LEO 拍板项汇总

| 编号 | 决策点 | 选项 | 设计/产品建议 | 影响面 |
| --- | --- | --- | --- | --- |
| **D1** | 权限口径：owner/管理员如何落地 | A 复用 `settings.manage`+支付密码（含小程序/证书写对齐密码）；B 新增 `settings.credentials.manage` 敏感授权项；C 新增 owner 保留角色 | **A 起步，若客户有「运营可见、技术持钥」分工则选 B**；不建议 C | 权限组/契约/前端按钮 |
| **D2** | DB 与 env 优先级、是否保留 env 熔断与一键导入 | DB 优先+env 过渡回退+显式导入；或全面废弃 PAYMENT_*（保留熔断）；熔断用 env 还是后台开关 | **保留 `PAYMENT_GATEWAY=disabled` env 熔断；DB 优先；提供「从 env 导入」按钮但不静默导入** | config.rs/server.rs/部署文档 |
| **D3** | 生效方式 | 运行时热更新（快照+原子替换+NOTIFY/轮询）；或保存后提示重启 | **热更新**（直接满足「不重发版」目标），重启提示仅作降级 | AppState/网关抽象/多副本/前端状态 |
| **D4** | 支付 AppID 是否独立 | 默认复用小程序 AppID + 允许覆盖；或强制同一 AppID；或独立必填 | **复用为主、可覆盖**，覆盖给绑定警告 | 字段/下单/回调一致性 |
| **D5** | 微信支付验签模式与公钥轮换 | 维持公钥模式单钥；升级多公钥窗口；或改/兼容平台证书自动下载模式 | **本期至少数据模型支持多公钥+有效窗口**；若排期紧则单钥+明确停机轮换 SOP | 回调验签/表结构/后台交互 |
| **D6** | access_token 与太阳码图片存储 | 新 PG 缓存表（推荐）；复用 files；仅内存；token 缓存表是否加密 | **PG 新表 + token 加密/短 TTL；码图 bytea 或 file_key**；多副本选主刷新 | 迁移/新模块/端点 |
| **D7** | 连通性测试形态 | 仅测已保存配置（先存后测，V1 推荐）；允许草稿测试（需密码、不落库）；测试是否强制全绿才允许开启在线支付 | **V1 仅测已保存 + 保存前格式校验；开启在线支付不强制外部测试全绿（微信不可达不应阻塞保存），但状态卡强提示** | 安全面/接口/交互步骤 |
| **D8** | 是否接受商户私钥/平台公钥加密入库 | 入库（后台全闭环）；或继续文件挂载（后台只管非密字段） | **入库**（与现有密钥威胁模型一致，体验达成目标），需安全/运维书面接受并落实主密钥备份 | 安全合规/部署/备份 |
| **D9** | 信息架构 | 增强现有支付/小程序两页+状态卡；新增「配置中心」总览页/一级菜单 | **增强现有页**，页首状态卡承担配置中心心智；若销售/实施需要统一入口再做总览页 | 导航/路由/工作量 |
| **D10** | 多环境策略 | 环境独立 DB/商户号/AppID；共用商户号需回调分流；太阳码 env_version 联动规则 | **独立商户号/AppID**；至少生产不与测试共用；确认当前部署共有几套环境 | 部署/域名/微信平台配置 |
| **D11** | 太阳码业务默认值 | 默认 page、scene 前缀与 token 短化方案、缓存 TTL 是否对齐 30 天、颜色/透明底默认、是否允许运营改高级参数 | 默认 `pages/index/index`、`release`（非生产 trial）、黑码不透明、TTL 30 天；前缀折叠为高级只读 | 小程序/后端/邀请流程 |
| **D12** | V4-A（code2Session/openid）排期与本包关系 | 同包交付；先行；后置（本包只保证配置与校验，端到端支付另排） | **明确本包不承诺真实支付端到端**；若目标含「部署后即可真实收款」，V4-A 必须同窗口交付并安排 0.01 元联调 | 排期/验收口径/小程序登录 |
| **D13** | 密钥操作是否需要双人复核/审计外发（如 Webhook 告警） | 单人密码确认即可；或高敏感操作双人审批；审计日志是否对接客户 SIEM | 默认沿用单人 + 全审计；若客户为医药/合规型企业有等保要求，可能需双人/导出留存 | 合规/工作量 |
| **D14** | 迁移编号与 MP-B4 协调（现最新 `0030`；执行批次称 MP-B4「预计 `0031` 起」但小程序码/微信登录预计无迁移） | 本包占 `0031`/后续号视合并顺序；或并入 MP-B4 同一迁移 | 开工前 rebase 最新主干与执行批次，串行占号并同步 `EXPECTED_SCHEMA_VERSION` 与 verify 断言 | 后端/CI |

---

## 11. 实施拆解建议（交接给开发，本规格不含代码改动）

> 仅为工作包拆分与验收顺序建议；具体分支、批次与派单按 LEO/主 Agent 计划执行。

1. **契约与迁移先行（后端）**：OpenAPI 增加/扩展 E1–E11 schema 与枚举；迁移扩展 `app_secrets` CHECK、`shop_settings`（或新表）列、`config_revision`、太阳码缓存/token 缓存表（按 D6）、verify 断言与 schema 版本；契约测试先行（项目已有 `contracts/check.mjs` 与 Rust 契约测试传统）。
2. **配置读取与加密（后端）**：扩展 `SettingsAdminWorkflow` 与 `PgSettings` 仓储；新秘密名加解密、指纹派生、GET 聚合状态；复用现有 confirm/password/idempotency/audit/限频骨架。
3. **运行时与网关（后端，依赖 D3/D5）**：内存 PEM 构造、`DynamicPaymentGateway` 快照替换、`IntegrationConfigService`、LISTEN/NOTIFY+轮询、reload 端点与状态字段；补并发原子性与失败保留旧版测试。
4. **微信客户端（后端）**：`WxTokenProvider`（stable_token + 缓存/single-flight）、`wxacode.getUnlimited` 客户端（不触网单测 + mock 集成）、`/v3/certificates` 校验、回调自检；错误码白名单映射与指标。
5. **管理端（前端）**：扩展 `admin/src/api/settings.ts` 类型与接口；支付页加小节/状态卡/校验报告/PEM 录入（文件读取）/指纹展示；小程序页加太阳码 Tab 与测试；复用 `ChangeConfirmDialog`、`ErrorState`、密码确认、幂等；补 vitest 与 1366/1920 截图证据（沿用 `docs/ui-refresh/` 证据规范）。
6. **小程序端（前端）**：邀请页接码图端点与失败占位（不造假码）；支付失败「在线支付未开通」文案；如 D12 同包则接 `wx.login`→`code2Session`。
7. **联调与验收**：先 mock/不触网全量测试 → 预发 + 测试 AppID/商户凭据（或微信验收环境）连通性 → V4-B §4 的 0.01 元联调（依赖 D12）→ 真机太阳码（release/trial）→ 证据归档与文档回写（含运维 SOP：主密钥备份、证书轮换、回调域名、IP 白名单、告警）。
8. **明确不做**：明文密钥查看/导出；后台执行服务器命令；支付退款新业务（沿用 M4 已建链路与 `/callbacks/wechatpay/refund` 契约）；主密钥后台轮换 UI；多环境回调分流（除非 D10 立项）；伪造太阳码图片。

---

### 附：本规格引用的现有代码与资料（便于开发核对）

- 契约：[openapi.yaml](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/contracts/openapi.yaml)（`/admin/settings/shop` L11035、`/admin/settings/miniprogram` L11163、`/admin/settings/map` L11234、`/callbacks/wechatpay/order` L1163、`/sales/invites` L4221）
- 后端设置用例：[settings_admin.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/crates/workflows/src/settings_admin.rs)（支付/小程序/地图读写、密码确认、审计、校验器）
- 加密基元：[secrets.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/crates/core/src/secrets.rs)（AES-256-GCM、密钥环、`mask_secret`）
- 配置与启动装配：[config.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/crates/app/src/config.rs)、[server.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/crates/app/src/server.rs)、[state.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/crates/app/src/state.rs)
- 微信支付适配器：`crates/adapters/src/payment/wechat.rs`（PEM 路径加载、签名、回调验签解密）
- 迁移：[0025_admin_settings_and_secrets.sql](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/migrations/0025_admin_settings_and_secrets.sql)（`shop_settings` 扩展 + `app_secrets`）
- 前端：[settings.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/admin/src/api/settings.ts)、[MiniprogramSettingsView.vue](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/admin/src/views/settings/MiniprogramSettingsView.vue)、[ShopSettingsView.vue](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/admin/src/views/settings/ShopSettingsView.vue)、[secrets.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/admin/src/views/settings/secrets.ts)、[adminNav.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/admin/src/layouts/adminNav.ts)
- 测试基线：[b3_settings_credentials.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/crates/app/tests/b3_settings_credentials.rs)
- 运维/联调资料：[V4-B-微信支付配置与回调检查清单.md](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/docs/V4-B-微信支付配置与回调检查清单.md)、[.env.example](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/deploy/.env.example)、[小程序功能清单.md](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/docs/walkthrough/小程序功能清单.md)（B-11 太阳码、V4-A 口径）、[搁置决策.md](file:///workspace/FuJiaBio_distributor_Mall_261117-nm3ne6vt/docs/walkthrough/搁置决策.md)（P-INV 系列）
