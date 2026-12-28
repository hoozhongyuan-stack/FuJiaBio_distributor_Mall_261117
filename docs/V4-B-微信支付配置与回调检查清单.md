# V4-B · 微信支付（APIv3 公钥模式）配置与回调检查清单

> **文档性质**：只读核对 + 联调计划，**不含真实凭据，不发起任何真实支付**。
> **核对基线**：`main` @ `b7f886d`（M2 已收口、安全复核与 M3-03–M3-08 已合入）。
> **代码落地分支**：`feat/v4b-wechatpay`（只写代码与本地测试，未联真钱、未配置生产）。
> **结论速览**：**代码就绪、配置与联调未就绪**——§0 的代码侧检查项已闭环，第 5/6/8 项
> （域名、商户平台、真实联调）仍需部署侧完成，退款/账单留给 M4。详见 §5。

---

## 0. 一页结论

| # | 检查项 | 状态 | 判定依据 |
|---|---|---|---|
| 1 | 真实 `PaymentGateway` 适配器 | **代码就绪** | `crates/adapters/src/payment/wechat.rs`（`WechatGateway`：下单/查单/验签解密），单测不触网 |
| 2 | 回调入口（路径/头/应答协议） | 就绪 | 路由与契约一致（§1.1）；验签算法已换成真实 RSA-SHA256 + AEAD_AES_256_GCM |
| 3 | 配置项（商户号/证书/APIv3 Key/公钥/回调地址） | **代码就绪** | `PaymentGatewayKind::Wechat` + 八项 `PAYMENT_*`，缺一项启动失败（§2.2） |
| 4 | 密钥与证书注入（文件、权限、挂载） | 部分就绪 | 代码只读路径注入 + `deploy/.env.example` 支付段已补；**只读挂载与权限仍待部署侧** |
| 5 | 回调域名与 HTTPS/Nginx 透传 | **未就绪** | 未配置；且需保证 body 原样、不加鉴权（§2.3） |
| 6 | 商户平台侧配置（AppID 绑定/回调 URL/公钥下载） | **未就绪** | 无记录 |
| 7 | 退款 / 账单接口 | **未就绪（M4）** | `refunds` 表已建（`migrations/0001_init.sql:590`），但无仓库/门面/端点/网关方法；契约无退款路径 |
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
   **本地实现没有这一步**（`local.rs` 只比对摘要）；`WechatGateway` 已按 300s 实现。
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

> 注意：`matches_channel` 在 `merchant()` 双空时**跳过比对**。
> 这只对 `DisabledGateway` 成立；V4-B 已在启动期禁止「真实网关 + 空商户号/AppID」
> （`config.rs::resolve_wechat_config` 缺项即启动失败），不会悄悄放过一致性校验。

---

## 2. 切真实网关需要补齐的环境变量与文件

> **全部为占位，禁止填真实值到仓库**（AGENTS.md R9）。真实值只进 `deploy/.env` 或 secrets。

### 2.1 代码里**已存在**的变量（名字以 `crates/app/src/config.rs` 为准）

| 变量 | 现状取值 | 与 V4-B 的关系 |
|---|---|---|
| `APP_ENV` | `production` / `development` | 切生产必须显式设 `production` |
| `PAYMENT_GATEWAY` | 已接受 `local` / `disabled` / `wechat`（`config.rs::resolve_payment_config`） | 生产默认 `disabled`；`wechat` 必须显式配置且凭据齐全 |
| `PAYMENT_MCH_ID` | 缺省空 / 本地 `LOCALMCHID`（`config.rs:209-211`） | 填商户号（占位 `<商户号>`） |
| `PAYMENT_APP_ID` | 缺省空 / 本地 `LOCALAPPID`（`config.rs:212-214`） | 填 `wxAPPID_PLACEHOLDER`（**由部署注入，不入仓**） |
| `PAYMENT_LOCAL_SECRET` | 仅本地网关用（`config.rs:203-205`） | 生产禁用本地网关，此值留空 |
| `DATABASE_URL` / `APP_BIND` / `SHOP_TZ_OFFSET_MINUTES=480` | 现有 | 业务日按北京时间：`paid_at`、关单时刻都受它影响 |
| `B2B_TRUST_GATEWAY_REQUEST_ID=0` | 现有 | 排障相关：回调日志的 `request_id` 由服务端生成 |

### 2.2 新增变量（已落地，名称即代码里的变量名，沿用 `PAYMENT_*` 前缀）

| 建议变量名 | 占位值 | 用途 |
|---|---|---|
| `PAYMENT_GATEWAY` | `wechat` | 新增枚举值（`config.rs` 的 `PaymentGatewayKind`） |
| `PAYMENT_MCH_SERIAL_NO` | `<商户API证书序列号>` | 请求头 `Authorization` 的 `serial_no` |
| `PAYMENT_PRIVATE_KEY_PATH` | `/run/secrets/apiclient_key.pem` | 商户私钥（只读挂载，权限 0400） |
| `PAYMENT_APIV3_KEY` | `<32字节APIv3密钥>` | 回调解密 + 平台证书/公钥下载鉴权 |
| `PAYMENT_PLATFORM_PUBLIC_KEY_ID` | `PUB_KEY_ID_<占位>` | 校验请求头 `Wechatpay-Serial` |
| `PAYMENT_PLATFORM_PUBLIC_KEY_PATH` | `/run/secrets/wechatpay_pub_key.pem` | 验签公钥（公钥模式，不落平台证书） |
| `PAYMENT_NOTIFY_URL` | `https://<域名>/api/v1/callbacks/wechatpay/order` | 下单时下发；`PrepayRequest.notify_url` 由 `PaymentFacade` 用本项补齐 |
| `PAYMENT_API_BASE`（可选） | `https://api.mch.weixin.qq.com` | 联调期防止误指向代理；生产不许改 |
| `PAYMENT_REFUND_NOTIFY_URL`（M4，可缓） | `https://<域名>/api/v1/callbacks/wechatpay/refund` | 退款结果通知，V4-B 不实现 |

### 2.3 需要的文件与仓库外配置

**文件（都不入仓）**
- `deploy/.env`（已被忽略）：填上表变量真实值。
- 商户 API 私钥 `apiclient_key.pem`：只读、仅应用用户可读；不得进镜像层、不得进日志。
- 微信支付公钥 `wechatpay_pub_key.pem`：同上。
- `deploy/.env.example`：**只加占位与注释**（支付段占位已补，默认 `PAYMENT_GATEWAY=disabled`）。

**部署侧**
- HTTPS 证书 + 已备案且有公网可达性 `<域名>`。
- Nginx：`location /api/v1/` 原样转发，**不得**改 body、不得开响应体改写、不得加 Basic Auth/CSRF、
  不得把 `/api/v1/callbacks/` 拦成 404/403；建议单独关闭该路径的访问日志脱敏字段打印。
- 出网：应用机器可访问 `api.mch.weixin.qq.com:443`（下单/查单/退款/公钥下载）。

**商户平台侧**
- 商户号已开通「小程序/JSAPI 支付」，并绑定 AppID `wxAPPID_PLACEHOLDER`
  （与 B2C 商城共用 AppID，靠**回调路径**区分业务域，ADR-004 K4）。
- 设置 APIv3 密钥；下载商户 API 证书；下载微信支付公钥（公钥模式，不落平台证书）。
- 回调地址填 §1.1 的 URL；确认小程序 `appid` 与下单时一致。

---

## 3. 当前缺口与「V4-B 还差哪些文件/接口」

### 3.1 实现现状（逐项核对 · 2026-12-19 更新到 `feat/v4b-wechatpay`）

| 项 | 现状 | 依据 |
|---|---|---|
| 真实 `PaymentGateway` | **已实现**：`WechatGateway`（下单/查单/验签解密），与 `LocalGateway`/`DisabledGateway` 并存 | `crates/adapters/src/payment/wechat.rs` |
| 端口能力 | `channel/merchant/prepay/query/verify_and_decrypt` + `adapter`（渠道可区分）+ `ensure_ready`（422 短路口）；**仍无退款、无账单** | `crates/core/src/ports.rs` |
| 退款 | 仅建了 `refunds` 表；无仓库/门面/端点/网关方法；契约无退款路径 → **M4** | `migrations/0001_init.sql:590` |
| 账单下载 | 无（M4） | — |
| 查单状态表达 | `ChannelPaymentState` 增 `Failed`：`PAYERROR` → `failed`（确定未支付），`CLOSED/REVOKED` → `closed`，`NOTPAY/USERPAYING` → `pending`，`SUCCESS/REFUND` → `success` | `ports.rs`、`wechat.rs::map_query` |
| `DisabledGateway` 使用点 | ① `AppState::new` 默认装配；② `PAYMENT_GATEWAY=disabled`（生产默认） | `crates/app/src/state.rs`、`crates/app/src/server.rs` |
| 生产装配本地网关 | 启动即失败（有意为之） | `config.rs::resolve_payment_config` |
| `DisabledGateway` 的回调 | `verify_and_decrypt` 恒 `401`：未接入渠道时拒绝一切回调，不会误入账 | `local.rs` |
| 渠道错误码（两个） | ① 未接入/未配置：建单前 `ensure_ready()` → `422 PAYMENT_CHANNEL_DISABLED`（不落 `unknown`、不占幂等）；② 渠道明确拒绝（4xx）：`422 PAYMENT_CHANNEL_REJECTED`，`details[field=channel]` 只标渠道类别，不回显渠道原始报文/错误码；拒绝路径置 `failed` 并释放幂等占位，同键重试仍 422、不 500 | `workflows/src/payment.rs::create`、`wechat.rs`、`core/src/error.rs`、`app/tests/m2_ops.rs` |
| `notify_url` | `PrepayRequest.notify_url` 已加，由 `PaymentFacade` 用 `PAYMENT_NOTIFY_URL` 补齐；真实渠道缺它直接失败 | `ports.rs`、`modules/src/payment.rs`、`wechat.rs` |
| 通知审计 | `payment_notifications` 仍不记 `Wechatpay-Serial`/签名摘要（公钥轮换排障缺证据）；本轮不加迁移（当前最新迁移为 `0007`，需另开迁移） | `migrations/0001_init.sql:578-588` |
| 通道标识 | `payments.channel` 仍只有 `wechat`/`cod`；「本地/真实」靠 `PaymentGateway::adapter()`（`local`/`disabled`/`wechat`）+ 启动日志区分，不改库列 | `ports.rs`、`server.rs` |
| 真实算法测试 | 已补：测试内生成一次性 RSA 密钥对 + 真实 AEAD 密文，覆盖验签成功/失败、四头缺任一/空串、序列号不匹配、300s 时间窗、密文篡改、`notify_url` 透传、`Authorization` 商户公钥验签、查单 `?mchid=` 拼串、4xx/5xx/`ORDERPAID` 分类、查单状态映射 | `wechat.rs::tests`（10 项，全部不触网；另有 `local.rs::tests` 6 项） |

### 3.2 「要做 V4-B 还差哪些文件/接口」清单（状态：✅ 已落地 / ⬜ 未做）

1. ✅ `crates/adapters/src/payment/wechat.rs`（新）：`WechatGateway` + `WechatpayConfig`；
   `prepay`（`/v3/pay/transactions/jsapi`，带 `notify_url`、`amount.total`、`description`）、
   `query`（`/v3/pay/transactions/out-trade-no/{no}?mchid=`）、`verify_and_decrypt`（§1.3 步骤 1–8）。
2. ✅ `crates/adapters/src/payment/mod.rs`：导出新适配器与传输端口。
3. ✅ `crates/core/src/ports.rs`：`PrepayRequest.notify_url`；`ChannelPaymentState::Failed`；
   `PaymentGateway::adapter()/ensure_ready()`。
4. ✅ `crates/app/src/config.rs`：`PaymentGatewayKind::Wechat` + 八项 `PAYMENT_*` + 启动期强校验
   （缺项 `Missing`、APIv3 密钥非 32 字节、生产非 https 回调、生产改写 API 域名均拒绝）。
5. ✅ `crates/app/src/server.rs`：按 config 装配 `WechatGateway`（PEM 加载失败即启动失败），并打印 adapter 标识。
6. ✅ `crates/workflows/src/payment.rs`：建单前 `ensure_ready()` → `422 PAYMENT_CHANNEL_DISABLED`；
   渠道 4xx 拒绝 → 支付单 `failed` + `422 PAYMENT_CHANNEL_REJECTED`，并**释放幂等占位**
   （同键重试仍 422、不 500）；`NoPrepay` 与 `unknown` 早返回**回填幂等响应**（同型 P1 一并修）；
   `sync` 把 `Failed/Closed` 收敛为终态。
7. ✅ 测试：见 §3.1 最后一行；端到端用例在 `crates/app/tests/m2_ops.rs`：
   未接入 422 短路、渠道拒绝同键重试仍 422、`unknown` 早返回回填幂等响应。
8. ⬜ 运维文件：`deploy/.env.example` 支付段占位**已补**；**compose secrets/只读挂载、Nginx 回调
   location、证书到期与回调 4xx/5xx 告警仍未做**（部署侧，本轮不碰生产）。
9. ⬜（M4）退款：`RefundRepository` + 门面 + `POST /orders/{no}/refunds`（契约先行）+ 退款回调路径。

> **已知阻塞（联调前必须解决，属 V4-A）**：真实 JSAPI 下单的请求体必须带
> `payer.openid`，而当前会话里没有 openid——`mini_login` 尚未接 `code2Session`
> （`crates/workflows/src/mini_login.rs:3`），`users.openid` 只在库里有值。
> 因此真机联调前需要先由 V4-A 提供「客户会话 → openid」的取用路径（门面方法 + 用例透传），
> 否则微信会以 `PARAM_ERROR`（缺少 payer.openid）拒单；本轮不加恒为 `None` 的空字段。

> **`unknown` 收敛口径（本轮明确）**：**不新增自动查单 worker**。`payments.status='unknown'`
> 只能由客户端调用 `POST /api/v1/payments/{payment_no}/sync` 主动查单，或等待渠道回调入账来收敛。
> **监控告警（`unknown` 超时未收敛 / 回调 4xx、5xx 突增）列为部署前置**：告警未接入并演练通过前，
> 不得把 `PAYMENT_GATEWAY` 切到 `wechat`；不要把 `unknown` 描述成「已自动收敛」。

---

## 4. 0.01 元真实支付 + 立即退款联调计划（仅计划，不执行）

### 4.1 前置门禁（任一不满足则**不开始**）

- [ ] §3.2 第 1–6 项已合并；`PAYMENT_GATEWAY=wechat` 可启动且启动期校验通过。
- [ ] `GET /api/v1/health` 200；**无头** `POST /api/v1/callbacks/wechatpay/order` 返回 **401**
      （证明路径通、未被网关拦成 404/403、验签入口生效）。
- [ ] 商户平台：AppID 绑定、APIv3 密钥、商户证书、微信支付公钥、回调 URL 均已配置。
- [ ] 密钥文件只读挂载，`ls -l` 为 0400 且属主是应用用户；`history`/镜像层无密钥。
- [ ] 使用预发库，且 `SELECT count(*) FROM payments WHERE status='unknown'` 的存量已登记（便于对比）。
- [ ] **部署前置**：已配置并演练 `payments.status='unknown'` 超时未收敛的监控告警（本轮无自动查单
      worker，`unknown` 仅靠客户端 `sync` + 回调收敛）；告警未就绪不开始联调。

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
   应当 `422 PAYMENT_CHANNEL_DISABLED`（本分支已实装短路口，不再返回 `200 + payment.unknown`）。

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
- 出现 `unknown` 且客户端 `sync` / 回调 10 分钟内仍未收敛（无自动 worker，需人工介入查单）。
- 同一通知 id 出现两行 `payment_notifications`，或券被重复核销。
- 退款后订单被改写状态（M2 不应有任何退款业务写入）。
- 任何日志/错误响应出现密钥、证书、连接串明文（R9）。

---

## 5. 结论：分级（代码就绪 / 配置与联调未就绪）

| 等级 | 含义 | 本项判定 |
|---|---|---|
| **A 已就绪** | 代码 + 配置 + 联调证据齐全 | 无（配置与联调证据都还缺） |
| **B 骨架就绪** | 入口/事务/幂等已实现，只差算法与配置 | 无（算法已补齐） |
| **C 代码就绪、待部署** | 实现与单测齐全，只差环境配置与真实联调 | 真实网关适配器（下单/查单/验签解密）、八项 `PAYMENT_*` 配置与启动期强校验、两个渠道错误码（`PAYMENT_CHANNEL_DISABLED` / `PAYMENT_CHANNEL_REJECTED`）与 422 短路、拒绝路径幂等占位释放、早返回幂等响应回填、`notify_url` 透传、`unknown`/`failed` 语义、回调入口与入账编排、验签 fixture 测试、`deploy/.env.example` 支付段 |
| **D 未就绪** | 无实现或无配置 | 回调域名/HTTPS/Nginx、商户平台侧配置、密钥只读挂载与权限、compose secrets、**`unknown` 监控告警（部署前置）**、真实联调记录；**V4-A 阻塞：真实 JSAPI 需要 `payer.openid`，当前会话取不到** |
| **M4** | 本轮明确不做 | 退款（`refunds` 表在，接口/仓库/网关方法全无）、账单下载、退款回调 |

**总判定：代码就绪（`feat/v4b-wechatpay`），配置与联调未就绪**；8 项检查中 0 项达 A。

明确不成立的表述（避免误读）：
- ❌「微信支付已联调通过」——无任何真实交易记录，本分支不触网、不接真钱。
- ❌「生产已可切 wechat」——域名、Nginx、商户平台、密钥挂载、监控告警（§2.3 / §4.1）都还缺。
- ✅「回调已按公钥模式验签」——只在单测里用一次性密钥对与真实 AEAD 密文验证过；
  真实微信报文样本仍需 §4 的联调才能取得。
- ❌「`unknown` 会自动收敛」——本轮无自动查单 worker，仅靠客户端 `sync` + 回调；告警是部署前置。

### 5.1 已知限制（部署/联调前必读）

1. **超时不做幂等重试**：下单请求超时 / 5xx 一律置 `unknown`，不自动重发渠道请求；
   由客户端 `sync` 或回调收敛（另见 `unknown` 监控告警前置）。
2. **单一公钥 ID**：`PAYMENT_PLATFORM_PUBLIC_KEY_ID` 只支持一个公钥 ID，公钥轮换期
   无法同时接受新旧两个 ID；轮换需停机窗口或后续升级为多 ID 配置。
3. **description 截断**：下单 `description` 按 127 字符截断，微信侧更细的长度/字符限制
   未在真实环境校验。
4. **响应未验签**：仅对回调（webhook）做平台公钥验签；对微信 API 的下单/查单响应
   **未验证 `Wechatpay-Signature`**，当前只依赖 TLS。
5. **`unknown` 仅靠客户端 `sync` + 回调**：本轮不新增 worker；监控告警为部署前置。
6. **V4-A 阻塞**：真实 JSAPI 下单需要 `payer.openid`，当前会话取不到（见 §3.2 后注）。

**下一步最小闭环**（按依赖顺序）：
部署与商户平台配置（§2.3）→ `unknown` 监控告警就绪并演练（§4.1）→
按 §4 跑一次 0.01 元联调并留下 §4.3 的 8 项记录 → 才可把状态升到 A。
