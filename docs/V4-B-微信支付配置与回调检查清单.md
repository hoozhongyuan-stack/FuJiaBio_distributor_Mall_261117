# V4-B · 微信支付（APIv3 公钥模式）配置与回调检查清单

> **文档性质**：只读核对 + 联调计划，**不含真实凭据，不发起任何真实支付**，不改代码。
> **核对基线**：`main` @ `39ac0e1`（M2 已收口）。所有结论以仓库现有代码/契约为准，
> 标注「已就绪 / 未就绪」时给出判定依据；**本文不声明任何已联调通过的结论**。
> **结论速览**：整体 **未就绪（0/8）**，唯一「骨架就绪」的是回调入口与入账事务编排。
> 详见 §5。

---

## 0. 一页结论

| # | 检查项 | 状态 | 判定依据 |
|---|---|---|---|
| 1 | 真实 `PaymentGateway` 适配器 | **未就绪** | `crates/adapters/src/payment/` 只有 `local.rs`（`LocalGateway` + `DisabledGateway`），无微信实现 |
| 2 | 回调入口（路径/头/应答协议） | 骨架就绪 | 路由与契约一致，见 §1.1；算法仍是本地摘要 |
| 3 | 配置项（商户号/证书/APIv3 Key/公钥/回调地址） | **未就绪** | 代码只有 `PAYMENT_MCH_ID` / `PAYMENT_APP_ID` 两项目标值，其余见 §2.2 全部缺失 |
| 4 | 密钥与证书注入（文件、权限、挂载） | **未就绪** | 仓库无密钥挂载/只读权限约定，`deploy/.env.example` 无支付段 |
| 5 | 回调域名与 HTTPS/Nginx 透传 | **未就绪** | 未配置；且需保证 body 原样、不加鉴权（§2.3） |
| 6 | 商户平台侧配置（AppID 绑定/回调 URL/公钥下载） | **未就绪** | 无记录 |
| 7 | 退款 / 账单接口 | **未就绪** | `refunds` 表已建（`migrations/0001_init.sql:590`），但无仓库/门面/端点/网关方法；契约无退款路径，属 M4 |
| 8 | 真实支付联调记录 | **无（0 次）** | 无任何 `payments` 真实交易、无 `Wechatpay-*` 验签成功样本 |

---

## 1. 回调入口：精确 URL、方法、请求头、验签与解密

### 1.1 精确入口

| 项 | 值 | 依据 |
|---|---|---|
| 完整 URL | `https://<对外域名>/api/v1/callbacks/wechatpay/order` | `contracts/openapi.yaml` `servers[0].url = https://{host}/api/v1` + 路径 `/callbacks/wechatpay/order`；`crates/app/src/router.rs:27`（`API_PREFIX`）、`:70-71`（路由注册） |
| 方法 | `POST` | 同上 |
| 鉴权 | **无会话**（`security: []`），安全边界只有验签 | `contracts/openapi.yaml:970`；`crates/app/src/routes/callbacks.rs:3-5` |
| Content-Type | `application/json`；body 必须按**原始字节**参与验签 | `callbacks.rs:20`（`Bytes` 提取，未反序列化后重编码） |
| 成功应答 | `200` + `{"code":"SUCCESS","message":"成功"}`；重复/异常通知同样 200（避免渠道重投放大） | `callbacks.rs:36-40` |
| 失败应答 | `401`，**不写任何业务结论** | `callbacks.rs:33`；`AppError::AuthRequired` |

### 1.2 必需请求头（四件套，缺任一即失败）

| 头 | 含义 | 代码读取位置 |
|---|---|---|
| `Wechatpay-Serial` | 微信支付公钥 ID（`PUB_KEY_ID_...`），用于选公钥 | `callbacks.rs:24` |
| `Wechatpay-Signature` | 平台私钥对签名串的 RSA-SHA256 签名（base64） | `callbacks.rs:25` |
| `Wechatpay-Timestamp` | 签名时间戳（秒） | `callbacks.rs:26` |
| `Wechatpay-Nonce` | 签名随机串 | `callbacks.rs:27` |

> 提取时统一 `trim` 且空串视为缺失（`callbacks.rs:43-50`），避免「空头当合法」。
> 头名大小写不敏感（HTTP 语义，`HeaderMap::get` 按小写查）。

### 1.3 验签与解密顺序（V4-B 目标口径）

下面的**顺序即实现顺序**，前一步失败必须立即 `401`，不得继续解析业务字段。

1. **取头并判缺失**：四个头任一缺失/空串 → `401 AUTH_REQUIRED`。
   （现本地实现同语义：`crates/adapters/src/payment/local.rs:153-160`）
2. **保留原始 body**：验签输入是 webhook 收到的字节序列，禁止「反序列化再序列化」后验签。
3. **序列号匹配**：`Wechatpay-Serial` 必须等于本环境配置的微信支付公钥 ID。
   不匹配 → `401`（不落业务）；公钥轮换期间需支持「新旧两个公钥 ID 同时有效」的窗口。
4. **时间窗校验**：`|now - Wechatpay-Timestamp| ≤ 300s`，超出 → `401`（防重放）。
   **这是当前本地实现没有的一步**（`local.rs` 只比对摘要），V4-B 必须补。
5. **验签**：签名串 = `timestamp + "\n" + nonce + "\n" + body + "\n"`；
   用微信支付公钥 PEM 做 RSA-SHA256 校验 `Wechatpay-Signature`（base64 解码后比对）。
   失败 → `401`。
6. **解密 `resource`**：`AEAD_AES_256_GCM`
   - key = APIv3 密钥（32 字节）
   - nonce = `resource.nonce`（12 字节）
   - associated_data = `resource.associated_data`（可能为空串，仍要作为 AAD 传入）
   - ciphertext = `resource.ciphertext`（base64）
   解出明文 JSON 后取：`out_trade_no`、`transaction_id`、`amount.total`、`mchid`、`appid`、
   `trade_state`、`success_time`。
7. **事件过滤**：只有 `event_type = TRANSACTION.SUCCESS` 置 `success=true`；
   `REFUND.*` 属 M4，V4-B 不写退款业务（可只登记通知行）。
8. **组事实**：`ChannelNotification{ notification_key=通知 id, out_trade_no, amount_cent, mchid,
   appid, success, paid_at }`（`crates/core/src/ports.rs:100-115`）。
9. **入账编排（用例层，已有实现）**，顺序固定：
   `payment_notifications` 插唯一键（`notification_key`）→ 重复直接 `duplicate` →
   `payments` 按 `out_trade_no` 加锁 → 一致性比对（`mchid`+`appid` 相等 **且** 金额相等）→
   已是 `succeeded` 视为重复 → `begin_funds()` 资金事务里入账（支付单 → 订单 → 券）。
   见 `crates/workflows/src/payment.rs:466-571`、`matches_channel` `:566-571`、`settle` `:574+`。
10. **应答**：见 §1.1；异常（金额/商户号不符、迟到到账）也返回 200，只写 `result=anomaly`，
    不重开订单（U56）。

> 注意：`matches_channel` 在 `merchant()` 双空时**跳过比对**（`payment.rs:568`）。
> 这只对 `DisabledGateway` 成立；V4-B 必须在启动期禁止「真实网关 + 空商户号」，否则一致性校验被悄悄放过。

---

## 2. 切真实网关需要补齐的环境变量与文件

> **全部为占位，禁止填真实值到仓库**（AGENTS.md R9）。真实值只进 `deploy/.env` 或 secrets。

### 2.1 代码里**已存在**的变量（名字以 `crates/app/src/config.rs` 为准）

| 变量 | 现状取值 | 与 V4-B 的关系 |
|---|---|---|
| `APP_ENV` | `production` / `development` | 切生产必须显式设 `production` |
| `PAYMENT_GATEWAY` | 目前只接受 `local` / `disabled`（`config.rs:178-195`） | **需扩展第三值 `wechat`**；生产默认 `disabled` |
| `PAYMENT_MCH_ID` | 缺省空 / 本地 `LOCALMCHID`（`config.rs:209-211`） | 填商户号（占位 `<商户号>`） |
| `PAYMENT_APP_ID` | 缺省空 / 本地 `LOCALAPPID`（`config.rs:212-214`） | 填 `wx04619aa796c2188f`（**由部署注入，不入仓**） |
| `PAYMENT_LOCAL_SECRET` | 仅本地网关用（`config.rs:203-205`） | 生产禁用本地网关，此值留空 |
| `DATABASE_URL` / `APP_BIND` / `SHOP_TZ_OFFSET_MINUTES=480` | 现有 | 业务日按北京时间：`paid_at`、关单时刻都受它影响 |
| `B2B_TRUST_GATEWAY_REQUEST_ID=0` | 现有 | 排障相关：回调日志的 `request_id` 由服务端生成 |

### 2.2 需要**新增**的变量（当前代码中不存在，名称为建议命名，沿用 `PAYMENT_*` 前缀）

| 建议变量名 | 占位值 | 用途 |
|---|---|---|
| `PAYMENT_GATEWAY` | `wechat` | 新增枚举值（`config.rs` 的 `PaymentGatewayKind`） |
| `PAYMENT_MCH_SERIAL_NO` | `<商户API证书序列号>` | 请求头 `Authorization` 的 `serial_no` |
| `PAYMENT_PRIVATE_KEY_PATH` | `/run/secrets/apiclient_key.pem` | 商户私钥（只读挂载，权限 0400） |
| `PAYMENT_APIV3_KEY` | `<32字节APIv3密钥>` | 回调解密 + 平台证书/公钥下载鉴权 |
| `PAYMENT_PLATFORM_PUBLIC_KEY_ID` | `PUB_KEY_ID_<占位>` | 校验请求头 `Wechatpay-Serial` |
| `PAYMENT_PLATFORM_PUBLIC_KEY_PATH` | `/run/secrets/wechatpay_pub_key.pem` | 验签公钥（公钥模式，不落平台证书） |
| `PAYMENT_NOTIFY_URL` | `https://<域名>/api/v1/callbacks/wechatpay/order` | 下单时下发 `notify_url`；**当前 `PrepayRequest` 无此字段**（`ports.rs:50-58`） |
| `PAYMENT_API_BASE`（可选） | `https://api.mch.weixin.qq.com` | 联调期防止误指向代理；生产不许改 |
| `PAYMENT_REFUND_NOTIFY_URL`（M4，可缓） | `https://<域名>/api/v1/callbacks/wechatpay/refund` | 退款结果通知，V4-B 不实现 |

### 2.3 需要的文件与仓库外配置

**文件（都不入仓）**
- `deploy/.env`（已被忽略）：填上表变量真实值。
- 商户 API 私钥 `apiclient_key.pem`：只读、仅应用用户可读；不得进镜像层、不得进日志。
- 微信支付公钥 `wechatpay_pub_key.pem`：同上。
- `deploy/.env.example`：**只加占位与注释**（当前文件没有支付段）。

**部署侧**
- HTTPS 证书 + 已备案且有公网可达性 `<域名>`。
- Nginx：`location /api/v1/` 原样转发，**不得**改 body、不得开响应体改写、不得加 Basic Auth/CSRF、
  不得把 `/api/v1/callbacks/` 拦成 404/403；建议单独关闭该路径的访问日志脱敏字段打印。
- 出网：应用机器可访问 `api.mch.weixin.qq.com:443`（下单/查单/退款/公钥下载）。

**商户平台侧**
- 商户号已开通「小程序/JSAPI 支付」，并绑定 AppID `wx04619aa796c2188f`
  （与 B2C 商城共用 AppID，靠**回调路径**区分业务域，ADR-004 K4）。
- 设置 APIv3 密钥；下载商户 API 证书；下载微信支付公钥（公钥模式，不落平台证书）。
- 回调地址填 §1.1 的 URL；确认小程序 `appid` 与下单时一致。

---

## 3. 当前缺口与「V4-B 还差哪些文件/接口」

### 3.1 实现现状（逐项核对）

| 项 | 现状 | 依据 |
|---|---|---|
| 真实 `PaymentGateway` | **未实现**。只有 `LocalGateway`（假签名/十六进制当密文）与 `DisabledGateway` | `crates/adapters/src/payment/local.rs:1-12`、`:207-250` |
| 端口能力 | 只有 `channel/merchant/prepay/query/verify_and_decrypt`；**无退款、无账单** | `crates/core/src/ports.rs:124-149` |
| 退款 | 仅建了 `refunds` 表；无仓库/门面/端点/网关方法；契约无退款路径 → **M4** | `migrations/0001_init.sql:590` |
| 账单下载 | 无 | — |
| 查单状态表达 | `ChannelPaymentState` 只有 `Success / Pending / Closed`，**没有失败态**；`PAYERROR` 无处映射 | `ports.rs:71-80` |
| `DisabledGateway` 使用点 | ① `AppState::new` 默认装配；② `PAYMENT_GATEWAY=disabled`（生产默认） | `crates/app/src/state.rs:177`、`crates/app/src/server.rs:26`、`config.rs:188-195` |
| 生产装配本地网关 | 启动即失败（有意为之） | `config.rs:197-201` |
| `DisabledGateway` 的回调 | `verify_and_decrypt` 恒 `401` → **生产当前所有真实回调都会被拒** | `local.rs:243-249` |
| 「禁用渠道」错误码 | 契约里有 `PAYMENT_CHANNEL_DISABLED`（`openapi.yaml:3698`），但用例层没有短路口：`prepay` 的 `Err` 走 P5 通用分支，支付单被置 `unknown` 并 200 返回 `prepay:null` | `crates/workflows/src/payment.rs:226-241` |
| `notify_url` | `PrepayRequest` 无该字段，适配器无处下发回调地址 | `ports.rs:50-58` |
| 通知审计 | `payment_notifications` 不记 `Wechatpay-Serial`/签名摘要，公钥轮换排障缺证据 | `migrations/0001_init.sql:578-588` |
| 通道标识 | `LocalGateway::channel()` 也返回 `wechat`，**本地假单与真实单在 `payments.channel` 上不可区分** | `local.rs:99-101` |
| 真实算法测试 | 无固定密钥对/固定报文的验签-解密 fixture 测试 | — |

### 3.2 「要做 V4-B 还差哪些文件/接口」清单（只列，不实现）

1. `crates/adapters/src/payment/wechat.rs`（新）：`WechatGateway` + `WechatpayConfig`（§2.2 五项）；
   实现 `prepay`（`/v3/pay/transactions/jsapi`，带 `notify_url`、`amount.total`、`description`）、
   `query`（`/v3/pay/transactions/out-trade-no/{no}?mchid=`）、`verify_and_decrypt`（§1.3 步骤 1–8）。
2. `crates/adapters/src/payment/mod.rs`：导出新适配器。
3. `crates/core/src/ports.rs`：`PrepayRequest` 增 `notify_url`；
   `ChannelPaymentState` 增失败态（或明确 `Closed` 覆盖 `PAYERROR` 的映射规则）。
4. `crates/app/src/config.rs`：`PaymentGatewayKind::Wechat` + 五个新变量 + **生产强校验**
   （真实网关下商户号/AppID/序列号/密钥路径/公钥任一为空即启动失败）。
5. `crates/app/src/server.rs`：按 config 装配 `WechatGateway`。
6. `crates/workflows/src/payment.rs`：`prepay` 前加 `ensure_channel_ready()` → 未就绪直接
   `422 PAYMENT_CHANNEL_DISABLED`（不再落 `unknown`）；`query` 收敛 `unknown` 为终态。
7. 测试：`crates/adapters/src/payment/wechat.rs` 内 `mod tests`（固定密钥对 + 固定报文验签/解密/
   时间窗/序列号不匹配四类用例），不触网。
8. 运维文件：`deploy/.env.example` 支付段占位、compose secrets 或只读挂载、Nginx 回调 location 段、
   证书到期与回调 4xx/5xx 告警项。
9. （M4）退款：`RefundRepository` + 门面 + `POST /orders/{no}/refunds`（契约先行）+ 退款回调路径。

---

## 4. 0.01 元真实支付 + 立即退款联调计划（仅计划，不执行）

### 4.1 前置门禁（任一不满足则**不开始**）

- [ ] §3.2 第 1–6 项已合并；`PAYMENT_GATEWAY=wechat` 可启动且启动期校验通过。
- [ ] `GET /api/v1/health` 200；**无头** `POST /api/v1/callbacks/wechatpay/order` 返回 **401**
      （证明路径通、未被网关拦成 404/403、验签入口生效）。
- [ ] 商户平台：AppID 绑定、APIv3 密钥、商户证书、微信支付公钥、回调 URL 均已配置。
- [ ] 密钥文件只读挂载，`ls -l` 为 0400 且属主是应用用户；`history`/镜像层无密钥。
- [ ] 使用预发库，且 `SELECT count(*) FROM payments WHERE status='unknown'` 的存量已登记（便于对比）。

### 4.2 步骤（每步记录 `request_id`）

1. 造单：测试客户在线支付下单，商品单价 1 分 → 应付 **0.01 元**，订单 `pending_payment`。
2. 发起支付：`POST /orders/{order_no}/payments`（带 `Idempotency-Key`）→ 记录 `payment_no`、
   `out_trade_no`（`B2B` 前缀）；期望 `payment.status=pending`、`prepay` 五个字段齐全。
3. 真机调起并完成支付（真实输入支付密码，金额 0.01）。
4. 观察回调落库（§4.3 第 1–2 项）。
5. 幂等：让渠道重发同一通知（或按同 `id` 重放）→ 期望仍 200，`payments` 不重复入账，
   `payment_notifications` 仍 1 行、`result=duplicate`。
6. 主动查单：`POST /payments/{payment_no}/sync` → 期望 `succeeded`，金额不变、状态不回退。
7. 退款（**当前无接口**）：在商户平台按 `transaction_id` 手工退款 0.01 元。
   记录：`refunds` 表**无写入**（已知差异）、订单状态不变（M2 不处理退款）、
   后续 `REFUND.SUCCESS` 通知到达本 URL 时被登记为 `anomaly`（验签通过但不写业务）。
8. 回滚验证：把 `PAYMENT_GATEWAY` 改回 `disabled` 重启，再发起支付 →
   改造后应 `422 PAYMENT_CHANNEL_DISABLED`（改造前是 `200 + payment.unknown`，需按实际记录）。

### 4.3 观察点（每次联调固定抄这 8 项）

1. `payment_notifications`：新增一行、`verified=true`、`result=applied`、`payload_sha256` 非空。
2. `payments`：`status=succeeded`、`transaction_id` 非空、`paid_at` 有值且为北京时间业务日正确。
3. `orders`：`pending_payment → pending_print`；`order_status_logs` 新增一条且操作人为系统。
4. 券：本单券实例 `available/occupied → used`（零元单不建支付单，不在本次范围）。
5. 库存：`reserved` 不减、`on_hand` 不变（M2 只锁不扣）。
6. 日志：出现 `Wechatpay-Serial` 与通知 `id`；**不出现**私钥内容、APIv3 Key、证书绝对路径。
7. 应答时延：回调从接收到 200 的耗时（用于判断是否触碰渠道重投窗口）。
8. `request_id` 与渠道通知 id 的对应关系（排障唯一抓手）。

### 4.4 失败即停（命中任一：停止联调、保留现场、不要重试放大）

- 回调连续 **2 次 401**（验签失败）——先核对公钥 ID/时间窗，不要盲改代码。
- 回调 200 但 `result=anomaly`，且原因含 `mchid`/`appid`/金额不一致。
- 支付成功后 **5 分钟**订单仍停在 `pending_payment`。
- 同一 `out_trade_no` 出现两条 `succeeded`，或入账金额 ≠ 应付。
- 出现 `unknown` 且查单 10 分钟仍未收敛。
- 同一通知 id 出现两行 `payment_notifications`，或券被重复核销。
- 退款后订单被改写状态（M2 不应有任何退款业务写入）。
- 任何日志/错误响应出现密钥、证书、连接串明文（R9）。

---

## 5. 结论：未就绪（分级）

| 等级 | 含义 | 本项判定 |
|---|---|---|
| **A 已就绪** | 代码 + 配置 + 联调证据齐全 | 无 |
| **B 骨架就绪** | 入口/事务/幂等已实现，只差算法与配置 | 回调入口与入账编排（§1.1、§1.3 第 9–10 步） |
| **C 部分就绪** | 有表结构或部分代码，缺关键实现 | 退款（`refunds` 表在，接口全无，属 M4）；`disabled` 语义（错误码在契约，短路口未接） |
| **D 未就绪** | 无实现或无配置 | 真实网关适配器、五个配置项、密钥注入、回调域名/HTTPS、商户平台配置、验签 fixture 测试、真实联调记录 |

**总判定：未就绪（8 项检查中 0 项达 A）**。

明确不成立的表述（避免误读）：
- ❌「微信支付已联调通过」——无任何真实交易记录。
- ❌「回调已按公钥模式验签」——当前是本地 SHA-256 摘要，非 RSA 验签、非 AEAD 解密。
- ❌「发起支付失败会返回 422 `PAYMENT_CHANNEL_DISABLED`」——现状是 `unknown` + 200。

**下一步最小闭环**（按依赖顺序，供第三批排期，不含实现）：
配置项与适配器（§3.2 第 1–5）→ 禁用渠道 422 短路口（第 6）→ 验签 fixture 单测（第 7）→
部署与商户平台配置（§2.3）→ 按 §4 跑一次 0.01 元联调并留下 §4.3 的 8 项记录 → 才可把状态升到 A。
