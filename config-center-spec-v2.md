# PC 后台配置中心 · 小程序 / 微信支付 / 太阳码 / V4-A 登录 — 产品规格 v2（安全评审修订版 · 章节替换包）

> 文档性质：**只读产出，不改代码**。本文件是 `config-center-spec.md`（v1，2026-12-28）的**修订替换包**，不是全新规格。
> 输入：`/home/trae/handoff/config-center-spec.md`（v1）、`/home/trae/handoff/config-center-security-review.md`（安全评审：B-01～B-14 阻断、NB-01～NB-10 非阻断）。
> 代码基线：工作区 `/workspace/FuJiaBio_distributor_Mall_261117-h23kpjrq`，`HEAD=3ce24e3f3aa9fa65be615c3e56fc79bf8dc57f94`（与评审基线同一提交），迁移最新 `0030_visit_photo_unique.sql`，`crates/adapters/src/migrate.rs:39 EXPECTED_SCHEMA_VERSION = 30`。开工前必须 rebase 最新 `origin/main` 重新占号。
> 产出角色：Design_UI_UX。日期：2026-12-28。
>
> **使用方法（章节替换）**：
> 1. 先看 **R0 处置总表**：v1 哪些章节被替换、废止或保留。凡本文件给出替换正文（R3.x）的，开发与验收以 v2 为准；R3 未覆盖的 v1 内容（信息架构大形、视觉规范、通用错误态等）继续有效。
> 2. **R1/R2 逐条回应** B-01～B-14、NB-01～NB-10，每条给出「废止的 v1 表述 → v2 口径 → 落点（R3 章节 / AC 编号）」。
> 3. **R4 为接口假设、R5 为迁移与回滚（0031 起）、R6 为验收用例与证据清单、R7 为交付顺序、R8 为 D1–D14 决策状态表、R9 为仍需 LEO 拍板项（含默认值）、R10 为文末「评审条目 → v2 章节」对照表。**
>
> **LEO 已拍板（本窗口硬约束，优先级高于 v1 一切建议项）**：
> - **L1 整包一次做**：小程序参数、微信支付凭据（商户号、APIv3、证书序列号与私钥、平台公钥）、连通性校验、热更新、太阳码，同一交付窗口。
> - **L2 V4-A 同窗口**：微信登录 `code2Session`、`openid` 绑定表、JSAPI `payer.openid` 链路纳入同一交付窗口；**生产开启在线支付必须由后端硬门禁校验 V4-A 能力就绪**，不是前端提示。
> - **L3 采纳 D1 修订**：新增权限码 `settings.credentials.manage`，**显式禁止加入 `BOOTSTRAP_GRANTABLE_PERMISSIONS`**；所有秘密字段写入统一要求该权限 + `confirm=true` + 当前登录密码 + 幂等键。
> - **L4 采纳 D7 修订**：保存草稿不激活 → 测草稿 → 显式发布（draft / test / publish 状态机）。
> - **L5 采纳 D5 完整双挂**：平台公钥多把（`key_id` + PEM + 生效/退役时间），订单与退款两处验签均按 `Wechatpay-Serial` 选 key；APIv3 支持 `previous` + 过期窗口。
> - **L6 私钥入库按评审条件执行**：批量重加密（rewrap）工具、主密钥环与数据库备份分离保管、`b2b_ro` 不可读密文、明确 PITR 回滚 runbook。
> - **L7 太阳码重写**：`scene_key` 短键 + 小程序端 `scene` 解析全链路；二进制传输与微信 HTTP 200-JSON 错误分类（含 `41030`）按 B-13 落地。

---

## R0. v1 章节处置总表

| v1 章节 | 处置 | v2 对应 | 处置原因 |
| --- | --- | --- | --- |
| §0.1 目标（「保存即可启用…不需要重发版」） | **修订** | R3.1、R3.2、R7 | 目标保留，但「启用在线支付」增加 V4-A 硬门禁与草稿发布流程 |
| §0.2 现状差距表（权限/支付装配/太阳码/V4-A 行） | **修订** | R1 对应条目、R3.8 | 多处「已有字段」实为「已落库未接线」；V4-A 改同窗口 |
| §0.3 UX 决策摘要 | 保留，增补草稿/发布状态 | R3.2、R3.7 | 新增 draft/publish 交互与权限分层 |
| §1.1 配置分层与优先级（D2 推荐 1-4 条） | **整节替换** | R3.2 | 「有行即 DB 优先」被恒存在 `shop_settings id=1` 触发（B-09），改显式状态机 |
| §1.2 运行时配置模型（「签名不变」「ArcSwap 网关」） | **整节替换** | R3.3 | trait 生命周期不成立、跨 await 混快照、`notify_url` 不在网关（B-08） |
| §2.1–2.3 信息架构与页面布局 | 保留布局，修订按钮权限/状态卡字段 | R3.7、R4.1 | 密钥 Tab/按钮按 `settings.credentials.manage` 渲染；状态卡增 draft/active/source_mode/capabilities |
| §2.4 流程 P1–P4 | **修订 P1/P2/P3/P4** | R3.2 状态机、R3.5、R3.7 | 废止「先测表单草稿→全绿→保存热生效」「C2/C4/C5 通过→保存原子切换」；改为存草稿→测草稿→显式发布 |
| §3.1 小程序字段（AppID 正则、AppSecret trim/密码口径） | **替换字段行与规则** | R3.4 | NB-02、B-01、B-14 |
| §3.2 支付字段表与 R-PAY-1～5 | **整节替换/大幅修订** | R3.4 | 校验缺口、canonical 地址、公钥集合、APIv3 窗口、mchid 存量单、V4-A 门禁 |
| §3.3 太阳码字段与 R-SUN-1～4 | **整节替换** | R3.7 | scene 数据流断裂、缓存键缺 app_id、二进制与熔断分类（B-13） |
| §3.4 运行状态只读字段 | **修订** | R3.2、R3.3、R4.2 | 增 `source_mode/draft_revision/active_revision/capabilities`；`master_key` 改鉴权接口直读 |
| §4.1 加密落库 | **整节替换** | R3.6 | rewrap、备份/PITR、`b2b_ro`、token 不入 `app_secrets`、角色授权 |
| §4.2 回显与掩码 | **修订** | R3.6 | 指纹适用范围（低熵密钥禁裸哈希）、公钥非密策略 |
| §4.3 可见性与操作权限（D1 三选一、「建议密码」） | **整节替换** | R3.1 | L3 拍板修订版 D1-B；删除全部「建议/可选密码」表述 |
| §4.4 审计日志脱敏 | **整节替换** | R3.6 | 审计 DTO 白名单为第一道防线；词根扩展；幂等哈希；审计导出不存在 |
| §4.5 降级提示表 | **修订多行** | R3.2、R3.4、R3.5、R3.8 | readiness 单一规则、回调 401/400/500 准确口径、V4-A 门禁文案 |
| §5.1 保存与防重 | 修订（草稿化 + CAS） | R3.2、R4 | 所有写进入草稿；`expected_version` 乐观锁 |
| §5.2 二次确认分级表 | **整节替换** | R3.1 | 秘密字段统一强认证；限频阈值更正 |
| §5.3 保存后生效方式（D3） | **整节替换** | R3.2、R3.3 | 发布才生效；快照 lease；多副本权威收敛 |
| §5.4 连通性校验 C1–C6 | **整节替换** | R3.5 | 五项探测 C1–C5；C5 降级参考信号；C4 收窄；C1 改 POST；试生成独立 |
| §5.5 生效方式汇总 | 修订 | R3.2、R3.3 | 草稿/发布、回调 URL 存量单粘性、mchid 禁热改 |
| §6.1 env 关系 | **修订** | R3.2、R3.4 | 增 `PUBLIC_BASE_URL`（L0）；env 守卫实际强度更正（NB-04） |
| §6.2 多环境 | 保留 + 硬约束 | R3.8 末、R8-D10 | 生产强制独立商户号/AppID |
| §6.3 证书存放更新（D8） | **整节替换** | R3.6 | 入库六条件全部落地；轮换窗口按 R3.4 公钥/APIv3 双挂 |
| §6.4 太阳码与 token 缓存 | **整节替换** | R3.7 | scene_key、二进制、分类熔断、跨副本单飞、取图鉴权 |
| §7 接口假设 E1–E11 与 schema | **整章替换** | R4 | Bearer 真相、草稿/发布、公钥集合、scene resolve、V4-A 登录、invite_id 取图 |
| §8 验收用例 | **修订 + 增补** | R6 | 修订 AC-MP-04、AC-PAY-03/05/06/07、AC-SEC-01～05、AC-CONN-01～05、AC-HOT、AC-SUN；新增 AC-PERM/SSRF/SNAP/REWRAP/KEYS/V4A 与证据 EVID-01～12 |
| §9 风险清单（v1 编号 R1–R17） | 修订 | 本文件 R1 各条、R9（残余/新增风险） | v1 风险 R1（V4-A）由同窗口交付关闭；v1 R4/R5/R10/R11/R15/R17 按 v2 措施降级；残余与新增风险见 R9 |
| §10 D1–D14 决策表 | **整表替换** | R8 | 标注已定/仍待定 + 默认值 |
| §11 实施拆解 | **替换为四批次交付顺序** | R7 | 后端 → 后台前端 → 小程序 → V4-A（同一窗口，V4-A 为生产支付门禁） |

---

# R1. 阻断项逐条回应（B-01 ～ B-14）

> 每条结构：**结论**（采纳/修订）→ **明确废止的 v1 表述** → **v2 执行口径** → **落点与验收**。评审给出的代码行号在基线 `3ce24e3` 已抽查一致，不再重复贴行号。

## B-01 `settings.manage` 可被引导分发；D1-A 与 E2 密码口径矛盾 —— 采纳，按 L3 修订版 D1-B 落地

- **废止表述**：v1 §4.3 方案 A「建议，改动最小」、§4.3-3「若采用 B 则…」的可选语气、§3.1 表内「建议本包起小程序密钥写入也要求当前密码（D1）」、§7.1 E2「`settings.manage`（+建议密码，D1）」、§10 D1 推荐 A、AC-MP-04 无 AppSecret 缺/错密码断言。以上全部作废。
- **v2 口径（已定）**：
  1. 新增权限码常量 `settings.credentials.manage`，加入 `crates/modules/src/identity.rs:230 PERMISSION_CODES` 与 `crates/workflows/src/update_permissions.rs:50 SENSITIVE_PERMISSIONS`；**禁止**加入同文件 `BOOTSTRAP_GRANTABLE_PERMISSIONS`（现有该常量含 `settings.manage`/`audit.view`，不得把新码追加进去）。契约 `permission_codes` 由后端下发，前端不得硬编码。
  2. `settings.credentials.manage` 走「调用者必须自己持有该权限」的严格子集委派分支；任何仅持 `admin.identity`+`admin.permission` 的引导管理员（即使其组可分发 `settings.manage`）向其他纯 Staff 组授予本码必须 **403**。
  3. **敏感操作闭集**（统一要求 `settings.credentials.manage` + `confirm=true` + `current_password` + `Idempotency-Key`，缺/错密码按现有 `settings.confirm.denied` 与限频处理）：
     - 一切秘密字段的写入/替换/清除：`app_secret`、`wechatpay_api_v3_key`（含 previous）、`wechatpay_mch_private_key`、平台公钥集合（PEM/窗口/退役）、`wx_token_cache`（系统自管除外）；
     - `app_id`、`wechat_pay_app_id`、`wechat_mch_id`、`wechat_mch_serial_no`、`notify_url`/`refund_notify_url`（canonical）的变更；
     - `online_pay_enabled=true` 的发布；env 配置导入（E-IMP）；涉秘密的连通性测试（`target=draft|active` 的 C1/C2/C3/C4）；草稿发布与回滚。
  4. 仅 `settings.manage` 可做：读掩码/指纹与状态卡、太阳码非密参数与样式、非敏感展示字段、不触秘密的页面操作。**后端逐端点/逐字段强制，不信前端隐藏**；前端 Tab/按钮按两码分别渲染（NB-10）。
  5. **迁移不回填、不向任何角色授予新码**。首个持有者走带外交付：默认由运维执行受控授予 CLI/一次性变更 SQL，把权限授予实施负责人的**专用 Staff 组**（不得授给含 courier/salesperson 混合身份的组），变更单与执行输出归档；验收用的三个对抗账号按 EVID-01 建立。具体首授身份仍列入 R9 待定。
  6. 权限撤销/调组后旧 Bearer 会话：依赖现有 `principal_auth_version` 机制，补契约测试「撤销后下一次请求即 401/403，而非等 token 过期或前端菜单消失」。
- **落点/验收**：R3.1 权限矩阵、R4 端点表、R6 AC-PERM-01～04、EVID-01。

## B-02 Cookie + CsrfToken 前提不存在，实为 Bearer + localStorage —— 采纳，更正认证模型

- **废止表述**：v1 §7 开头「所有写端点具备 `security: pcSession`、`CsrfToken`」、§7.3「遵循现有 `CsrfToken` 参数」、§4.4 隐含的 CSRF 中间件口径；v1 引用的 OpenAPI `pcSession` Cookie/`CsrfToken` 组件作为运行时要求的表述。
- **v2 口径**：
  1. 运行时事实：管理端会话仅 `Authorization: Bearer <token>`（`crates/app/src/routes/extract.rs`），token 存 `localStorage["b2b_admin_token"]`（`admin/src/api/http.ts`），**无 CSRF 中间件、无 `CorsLayer`、前端不发 `X-CSRF-Token`**。契约本包修正 `/admin/settings/*` 的 `securitySchemes` 为 httpBearer，删除这些端点上运行时不校验的 `CsrfToken` 要求（OpenAPI 组件可标注 deprecated，不得在验收中断言「不带 CSRF 头 → 403」）。
  2. 威胁模型如实书写：经典跨站表单 CSRF 由「自定义 `Authorization` 头触发预检 + 无 CORS 放行 + 敏感操作强制登录密码」缓解；**主要残余风险是 XSS 读取 localStorage token 后在会话有效期内重放**。因此本包不新增 Cookie/CSRF 改造（若未来改 Cookie 会话须另立安全变更包），但必须交付：管理端 CSP 响应头、`X-Content-Type-Options: nosniff`、对外全链路 HTTPS（仓库 `deploy/nginx/nginx.conf` 仅 `listen 80`，TLS 在外部 LB/网关终止）、`localStorage` 不下发第三方脚本的现状复核。
  3. 部署侧（L0 反向代理验收证据，EVID-02）：`curl -I` 留证 HTTPS 跳转/HSTS、CSP（建议默认 `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'`，按前端实际构建修正后固化）、`X-Content-Type-Options: nosniff`。仓库 nginx 若作为最终入口，需在本包或部署手册补齐 443/安全头模板；若外部网关承担，写明责任边界。
  4. 契约测试：仅 Bearer 无 Cookie 无 CSRF 头、凭证正确时可到业务层；伪造 `Cookie: pcSession=...` 无 Bearer → 401。
- **落点/验收**：R4.1 契约安全方案、R6 AC-AUTH-01/02、EVID-02、R9 部署确认项。

## B-03 C5 SSRF 可被 DNS 解析与 302 降级绕过，未满足 AGENTS 硬门禁 —— 采纳

- **废止表述**：v1 §5.4-C5「仅允许已通过 SSRF 校验的 https URL」「收到 401 即证明域名/Nginx/路由/body 透传正常」、AC-CONN-04「内网地址在保存校验阶段即被拒，无法成为探测目标」与「对本地回调入口探测 → 401 pass」的自相矛盾表述。
- **v2 口径（C5 专用探测 client 与保存校验分离强化）**：
  1. 保存期 `validate_notify_url` 维持现有字符串/字面 IP 校验并补：空 URL 拒绝（现码空串 `Ok(())` 必须在本包端点层堵死）、拒绝 `.local`/`.internal`/`.lan` 等非公网后缀与尾点域名。
  2. **每次探测/每次连接前**做 DNS 解析：全部 A/AAAA 记录必须为公网单播地址（拒 loopback/私网/CGNAT/链路本地含 `169.254.169.254`/保留/多播/IPv6 本地段）；连接层把 TCP 连接**钉到已校验 IP**，Host/SNI/证书校验仍用原域名，防 DNS rebinding 的 TOCTOU；多 A/AAAA 中任一为内网即整体拒绝。
  3. C5 client 显式配置：`redirect(Policy::none())`（3xx 一律判 fail，绝不跟随，杜绝 302 跳 `http://127.0.0.1`）、`https_only(true)`、`.no_proxy()`（不默认吃 `HTTP(S)_PROXY`；如需代理须白名单显式配置并评审）、总预算 ≤5s（连接 ≤3s）、响应体流式读取上限 64KB（超出即中断判 fail）。
  4. AC-CONN-04 重写为两类互不相混的测试：①集成测试内直接调用 axum router 验证订单缺头/坏签返回 401（不发起真实出站）；②公网预发域名的端到端探测与 DNS/重定向/代理/大 body 对抗（EVID-03，仅在隔离环境测 rebinding）。删除「本地入口既过 SSRF 又内网被拒」的矛盾写法。
- **落点/验收**：R3.5-C5、R6 AC-SSRF-01～05、EVID-03。

## B-04 401 证明不了 body 透传/入口归属；订单/退款状态码写错；无 trusted origin —— 采纳

- **废止表述**：v1 §5.4-C5 的「证明域名/Nginx/路由/body 透传正常」；v1 §4.5「回调验签失败返回 401（现有协议）」对退款与 500 的笼统写法；v1 R-PAY-4「后台实际对外域名」但 L0 无受信任 origin 配置；v1 §3.2 退款地址「派生展示、本包不实现退款业务」掩盖现网退款派生逻辑已在运行。
- **v2 口径**：
  1. **canonical 地址（新增 L0 环境变量 `PUBLIC_BASE_URL`，仅 env、后台只读、不可由请求 Host 推导）**：`notify_url` 必须**精确等于** `https://<PUBLIC_BASE_URL 主机>/api/v1/callbacks/wechatpay/order`；`refund_notify_url` 必须精确等于 `.../callbacks/wechatpay/refund`。不再允许自定义末段，从根上消除现码 `strip_suffix("/order")` 失败后把退款通知静默发到订单 URL 的 fallback 陷阱（`crates/modules/src/payment.rs:249-262`）。前端「使用当前域名填充」仅 UI 便利，提交以后端 canonical 校验为准。
  2. **C5 降级为参考信号**：C5 只证明「目标 URL 在探测时刻可达、TLS 有效、返回了应用形态的 401/400 信封」，**不证明 body 字节透传、不证明回调入口归属、不证明公钥配对**；任何 HTTPS 站点（含攻击者域名）都可伪造 401 `AUTH_REQUIRED` 信封。C5 结果**不阻断保存草稿、不作为开启在线支付条件、UI 不得出现「回调已验证可用/body 透传正常」字样**，固定文案「参考连通信号；真实验签与 body 透传以微信真实签名回调（0.01 元联调）或固定平台签名向量测试为准」。
  3. 证明 body 透传的唯一自动化证据：测试构建中记录验签器接收到的 `raw_body` SHA-256 与发送端原文哈希一致（仅哈希一致才算），或真实小额联调（EVID-04）。
  4. 协议现状写进契约与状态卡：订单回调缺头/坏签名/资源解密失败 → **HTTP 401 `AUTH_REQUIRED`**（标准错误信封）；退款回调坏签名 → **HTTP 400 `FAIL`**（`{"code":"FAIL","message":"验签失败"}`）；退款验签通过后 JSON/缺 id/算法/base64 错误 → **HTTP 500 `INTERNAL`**。微信对非 2xx 一律重投，401/400 都不是「不会重投」。本包不统一回调协议时不得暗示已统一为微信标准 `FAIL` 包体。
  5. 回调地址变更影响面按 R3.3 写清：新发起支付用新 URL；已下单未支付单沿用其下单时记录的 `notify_url`（微信侧按单记录）；退款 URL 来自快照且必须 canonical。
- **落点/验收**：R3.4 canonical 行、R3.5-C5、R3.3 快照字段、R6 AC-C5-01/02、EVID-04。

## B-05 C1 方法写错（stable_token 是 POST）；错误 Display 与传输结构体 Debug 可泄露秘密 —— 采纳

- **废止表述**：v1 §5.4-C1「`GET .../cgi-bin/stable_token`（推荐…）；或 `cgi-bin/token`」；v1 §4.4 仅要求检查 `{err:?}` 而漏自有 `HttpRequest/HttpResponse` 与 URL query。
- **v2 口径**：
  1. C1 固定 **`POST https://api.weixin.qq.com/cgi-bin/stable_token`**，`Content-Type: application/json`，body `{grant_type:"client_credential", appid, secret, force_refresh:false}`；禁止 GET 形态的 stable_token。旧 `GET /cgi-bin/token` 不得作为带 secret query 的兜底进日志/错误链；如保留仅作受控 fallback，其 URL 在任何格式化前必须剥离 query。
  2. 所有出站 HTTP 错误先 `reqwest::Error::without_url()`（或等价剥离 query 后只留错误类别）再进 `AppError`/tracing；禁止 `format!("{err}")` 直出；上游非 2xx 只回显白名单 `errcode` 数字 + 固定中文文案，禁止拼接原始 `errmsg`/body 进 `Internal` 日志与审计字符串。
  3. 为 `HttpRequest`/`HttpResponse`（含微信支付与微信 API 两类传输结构）手写脱敏 `Debug`：不输出 `Authorization`/`Wechatpay-Signature`/Cookie，`body` 仅输出字节长度 + SHA-256 摘要或固定 `<redacted>`；新增架构/单元测试对含 `access_token`/`session_key`/PEM/`Authorization` 的实例 `format!("{:?}",x)` 断言无原文（EVID-05）。
  4. V4-A 的 `jscode2session` 出站为微信协议规定的 GET（secret 在 query），同样适用 `without_url()` 与 Debug 脱敏；我方 `/auth/mini/login` 入站必须 POST JSON body 传 `code`，禁止 code 出现在我方 URL path/query。
- **落点/验收**：R3.5-C1、R3.8、R6 AC-SEC-02 修订、AC-V4A-05、EVID-05。

## B-06 脱敏词根遮不住 apiv3_key/signature；自由文本放行；审计导出虚构；token 入 URL path —— 采纳

- **废止表述**：v1 §4.4「现有递归掩码已覆盖…需补测试锁定新键名」的乐观表述（现码实际不覆盖 `apiv3key`/`signature`/`platform_public_key`）；v1 §4.4-3「现有报表/结算导出与审计导出走同一管线」（实际无审计导出端点，只有 `/admin/audit-logs` 列表+详情）；v1 E10 `GET /sales/invites/{token}/sun-code` 把 64 位 token 放 path；v1 §4.4「回调路径日志保留 Wechatpay-Serial 头」（现 nginx 根本不记录该头，属新增配置）。
- **v2 口径**：
  1. **第一道防线 = 审计 DTO 白名单**（R3.6 固定 schema）：审计 payload 只允许枚举字段名、枚举 `operation/result/reason_code`、布尔 `configured`、掩码、高熵公钥指纹、耗时与计数；禁止把上游 `errmsg`、HTTP body、PEM 解析器原始报错、URL/query、异常字符串塞进 `message/reason/error_message`。`mask_audit_secrets` 仅为第二道防线，必须扩展 `is_sensitive_key` 词根：新增 `apiv3key`（覆盖 `apiv3_key`/`apiV3Key`/`wechatpay_api_v3_key`）、`signature`（覆盖 `Wechatpay-Signature`）；对 `token_issued` 等布尔元数据加**精确键名白名单**避免误伤；`platform_public_key` 明确为非秘密（审计记指纹或 `configured`，不做 `***` 强制）。
  2. 自由文本（非 JSON 字符串）同样要过值模式扫描（PEM 头尾/base64 块、`secret=`、`Bearer `、`WECHATPAY2-SHA256-RSA2048` 前缀），命中即整体替换为 `[redacted-value-pattern]`；补 JSON 字符串内嵌场景单测。
  3. **本期不提供审计导出 CSV/文件端点**（v1 AC-SEC-02/03 中「导出 CSV/导出文件同样脱敏」删除；如后续单独立项，必须新增真实路由 + `audit.view`/专属权限 + CSV 公式注入防护：`= + - @` 开头单元格加前缀 + 白名单字段）。报表/结算导出沿用各自现有管线，不声称覆盖审计。
  4. **E10 路径去 bearer 化**：太阳码取图改为 `GET /sales/invites/{invite_id}/sun-code`（`invite_id` 为 `salesperson_invites.id` bigint，非 64 位 token），并校验归属该业务员本人；64 位 `token` 与新 `scene_key` 均不得出现在 URL path/query（`scene_key` 走 POST body 解析，见 R3.7）。
  5. **日志脱敏是本包交付物而非「沿用已有」**：新增 nginx `log_format` 白名单（只记 host/path 模板/状态/耗时/`Wechatpay-Serial`（非秘密，可选），**绝不记** `Authorization`、Cookie、`Wechatpay-Signature`、请求体、含 token 的原始 URI）；`TraceLayer` 的 URI span 对 `/invites/`、`/callbacks/` 路径做掩码或改用路由模板；交付 grep 证据：nginx access log 与应用日志中 64-hex token、`scene_key`、`secret=` 零命中（EVID-11）。
  6. `audit.view` 口径更正：它只是「Staff 身份 + 该权限」，且同属 `BOOTSTRAP_GRANTABLE_PERMISSIONS`，**不是「仅超管」硬边界**；规格与验收统一为「被授予审计查看权的 Staff 组」。若 LEO 要求 S18 仅超管，需另立收紧 `ensure_audit_view` 的变更（R9）。
- **落点/验收**：R3.6 审计白名单、R3.7 端点、R4.1 E-SUN-IMG、R6 AC-AUDIT-01～04、EVID-09/11。

## B-07 request_hash 哈希明文秘密形成字典预言机；幂等重放并非无条件 200 —— 采纳

- **废止表述**：v1 §8 AC-MP-04「重放同一幂等键返回同一响应（200 重放）」的无条件表述；v1 §7.2 把 `current_password` 放在 `values` 对象内的 schema 示意（可能被一起哈希）。
- **v2 口径**：
  1. 幂等 `request_hash` 计算材料修订：所有秘密字段值替换为固定标记 `"<present>"`（仅区分「本次是否提交该秘密/是否 clear」），或改用服务端密钥 HMAC；**`current_password` 永不进入 `request_hash`，且在契约结构上位于 `values` 之外**（与现码一致：`current_password` 是请求顶层字段，先 `confirm_current_password` 后 `claim_idempotency`）。
  2. 保留现有安全顺序：先密码校验（Argon2，事务外）后幂等 claim；因此**重放仍必须携带相同且仍有效的当前密码、权限未撤销**：同 Key + 同参 + 有效密码 → 原缓存响应 200（仅一次配置变更/一条成功审计）；密码错误或已改密 → 422/429；权限撤销 → 401/403；同键异参 → 409 `IDEMPOTENCY_KEY_REUSED`（真实错误码，非 v1 泛指）。
  3. 验收加离线预言机断言（EVID-05）：DB `idempotency_keys.request_hash` 用含正确秘密的裸 SHA-256 字典匹配不到；同时保留冲突检测能力（同 Key 同秘密重放 200、同 Key 改秘密 409）。
  4. 失败重放发生在 claim 之前，不依赖幂等键合并失败审计——此现状保留，规格不再承诺「同键重放合并所有响应」。
- **落点/验收**：R4.2 幂等约定、R6 AC-IDEM-01/02、EVID-05/06。

## B-08 动态网关按现 trait 编译不成立；方法级委托混快照；notify_url 不在网关；退款 fallback —— 采纳

- **废止表述**：v1 §1.2「引入 `DynamicPaymentGateway`（内部 ArcSwap/RwLock）…**调用方与 `PaymentFacade` 签名不变**」「`WechatGateway` 从内存 PEM 构造即可」的轻量表述；v1 §3.2 退款 URL「派生/只读展示、本包不实现退款业务」。
- **v2 口径（R3.3 完整替换运行时模型）**：
  1. 定义单一不可变 `PaymentRuntimeSnapshot`：`revision`、`source_mode`、`adapter_kind`、`effective_mchid`、`effective_appid`（D4 覆盖后）、`mch_serial_no`、`mch_private_key_pem`、`apiv3_key`、`apiv3_previous_key`+`previous_expires_at`、`platform_keys: Map<key_id, PlatformKeyMaterial>`、`notify_url`、`refund_notify_url`、`api_base`、`env_fused_disabled`。
  2. 快照持有者 `SnapshotHolder(ArcSwap<Arc<PaymentRuntimeSnapshot>>)`；`WechatGateway` 由快照整体构造（内存 PEM，不落临时文件）。**承认签名变更**：`PaymentGateway::merchant()` 改为返回 owned `(String,String)`，或引入绑定单个快照 lease 的操作上下文（`PaymentOperation`/`SnapshotLease`）；删除「签名完全不变」承诺。
  3. **一次业务操作只捕获一次快照 lease**：回调的 `verify_and_decrypt` 与后续 `matches_channel`（使用 mchid/appid）必须使用同一快照（在同一 lease 内完成验签解密与商户匹配，或在验签前绑定 merchant 上下文）；下单的 `ensure_ready`、落库 `channel`、事务后 `prepay` 绑定同一 `revision`，`payments` 新增 `config_revision` 留痕（R5-0032）。并发交错测试用 barrier 强制热切换发生在两调用之间，断言全操作同一 revision（EVID-07）。
  4. **`notify_url` 纳入快照并移除 `PaymentFacade` 启动期静态字段**：`AppState::payment_facade()` 不再每次克隆 `PAYMENT_NOTIFY_URL`；prepay 与 refund 的通知地址取自当前 lease 快照的 canonical URL；退款 URL 不再使用 `strip_suffix("/order")` 静默 fallback（非法自定义路径在保存期 422，R3.4）。
  5. 端到端证据：env `PAYMENT_NOTIFY_URL=A` 启动，DB 发布 canonical URL `B` 后不重启 prepay，mock 微信收到 body `notify_url=B`，退款取 `.../refund`（EVID-07）。
- **落点/验收**：R3.3、R5-0032、R6 AC-SNAP-01～04、EVID-07。

## B-09 行存在触发 DB 优先；env 回退/readiness 矛盾；热换 mchid 串查串退；无 CAS；readiness 耦合 —— 采纳

- **废止表述**：v1 §1.1 建议优先级第 2 条「DB 中存在任一支付/小程序配置行（含历史导入）时，DB 优先」；v1 §1.2「DB 无支付配置时以 DisabledGateway 启动」与 §4.5「主密钥异常全部 fail-closed」的混用；v1 风险表对热换商户号仅提 notify_url 粘性（漏 mchid/appid 对 query/refund 的粘性）；v1 §7/AC 暗示已有乐观并发（实际 `shop_settings` 无 `version`、更新无条件 `WHERE id=1`）。
- **v2 口径**：
  1. **显式数据源状态机**（新表 `payment_config_meta` 单行，R3.2/R5-0032）：`source_mode ∈ {env, db}`，迁移默认 **`env`**；`shop_settings id=1` 恒存在与历史行**不触发**切换。仅当运营显式「导入 env 到草稿并发布」或「发布 DB 草稿」（均须 B-01 强认证 + 本地硬校验通过）才 `env → db`；`PAYMENT_GATEWAY=disabled` 熔断位在**每次构建快照时强制最高优先**，DB 发布/热更新永远不能覆盖它，状态卡显示 `env_fused_disabled=true`。
  2. **进入 `db` 模式后永不自动回退**：解密/加载/PEM 失败时，有上一有效快照则保留并标 `degraded/stale` + `reload_state=failed`；从无有效快照则 `DisabledGateway`；**任何环境（含非生产）都不得因 DB 故障回退 env 装配或 `LocalGateway`**，删除 v1 中所有「非生产可回 env/local」的模糊表述（防止故障被静默切成内存模拟成功网关）。手动 `db → env` 回切仅作为带审计的高危显式操作保留（R3.2）。
  3. **readiness 单一规则**：进程启动成功后，热更新失败、单个秘密解密异常、C1–C5 外部探测失败、公钥/密钥临期，**一律不改变 `/health/ready`**（仅鉴权状态卡、`/metrics`、告警体现），避免摘全站流量/重启风暴；`/health/ready` 保留现有基础设施检查与 `app_secrets.key_version` 覆盖语义，不做全量解密。状态卡的主密钥版本/不可解密字段由**鉴权后台接口直读 cipher/DB 状态计算**，不引用匿名 ready 端点。
  4. **商户号/AppID 变更边界（首版写死）**：存在非终态支付单（`payments.status ∈ created/pending/unknown`）或未结退款时，**禁止发布 `wechat_mch_id` 与支付 `wechat_pay_app_id` 的变更**（后端 409 `PAYMENT_MERCHANT_SWITCH_BLOCKED`，返回阻塞单据计数与收敛指引：先 sync/关单/退款终结）；同商户下轮换证书序列号、私钥、APIv3（含 previous）、平台公钥不受限。若未来业务必须热换商户号，另立专项：`payments` 加 `mchid/appid/payment_config_revision`，query/refund/`matches_channel` 按单原商户快照执行；本包不实现该方案。
  5. 现有 `WechatGateway::query` 用当前 mchid、404 `ORDER_NOT_EXIST` 被映射为 `Pending` 的行为在禁换 mchid 方案下不会跨商户触发；同时给 `POST /payments/{no}/sync` 补 **per-payment 冷却 + 按用户限流**（复用 `rate_limit_counters`，默认同一支付单 10s 冷却、每用户 60 次/分，后端评审可调），避免无限制外呼。
  6. **乐观并发 CAS**：`shop_settings` 与配置草稿/发布统一新增 `version bigint NOT NULL DEFAULT 1`（或在 `payment_config_meta`/`settings_drafts` 上带 version），更新 SQL 必须 `WHERE ... AND version = $expected` 并 `version = version + 1`；冲突返回 **409 `CONFIG_VERSION_CONFLICT`**；所有写请求携带 `expected_version`。旧代码不带版本的 UPDATE 在滚动部署窗口仍可覆盖 `version` 列但不报错——回滚/部署顺序要求见 R5.4。
- **落点/验收**：R3.2、R3.3、R5-0032、R6 AC-SNAP-05/06、AC-ENV-04、EVID-07。

## B-10 D7「先存后测」与 P1/P2 冲突，未验证私钥会先上线 —— 采纳 L4，草稿/测试/发布分离

- **废止表述**：v1 P1「可先校验表单草稿…分项全绿→点保存→热生效」、P2「连通性校验通过→保存热生效」、§6.3「C2/C4/C5 校验通过→保存原子切换」、D7 推荐「V1 仅测已保存配置（先存后测）」「开启在线支付不强制外部测试全绿」的组合。
- **v2 口径（L4 已定，R3.2 状态机）**：
  1. 所有配置写入（含秘密）先落 **draft revision**：草稿秘密以 `draft:<group>:<name>` 独立 AAD 存 `app_secrets`（R5-0031/0032），**绝不覆盖 active 秘密行**；保存草稿只做本地硬校验（格式、PEM/RSA≥2048、APIv3 32 ASCII 字节、canonical URL、枚举/长度/CAS），格式错 422 不落库。
  2. 测试端点 `POST .../test {target:"draft"}` 只读取草稿构造**临时**客户端/快照执行 C1–C5，不改变 active、不产生真实资金动作；`target:"active"` 测当前已发布版本。**不接收请求体内联明文秘密草稿**（废止 v1 §5.4.2 的 `{draft:{...},current_password}` 形态，缩小密钥暴露面）；测试动作本身仍需 B-01 权限 + 独立限频 + 审计（`source=draft|active`）。
  3. 只有 `POST .../publish {group, draft_revision, expected_version}`（B-01 强认证 + 幂等）成功后，草稿才成为新的 active 快照并触发热替换；发布时把草稿秘密在同一事务复制/重加密到 active 名、切换 `source_mode='db'`（支付组首次）、写修订历史与审计。
  4. **开启在线支付的门禁**：本地硬校验全过 + 完整性矩阵（R3.4）+ `PUBLIC_BASE_URL` canonical + **V4-A 能力就绪硬门禁（L2，R3.8）** + 外部前置人工确认勾选（商户平台 AppID 绑定、回调地址登记、IP 白名单）。C1–C5 外部探测结果（含 C2/C3/C5）**不作为发布或开启的强制前置**（微信不可达不应阻塞落库），但状态卡强提示「外部签名/解密配对尚未验证」；C5 永远只是参考信号。
  5. 关键回归证据 EVID-07：active=凭据 A 且在线支付开，保存凭据 B 草稿后不发布，真实签名下单（mock 微信断言 `serial_no/mchid`）仍为 A；发布后才切 B；B 格式非法保存即 422 且 active 不变。
- **落点/验收**：R3.2、R3.5、R4 端点、R6 AC-DRAFT-01～04、EVID-07。

## B-11 主密钥无 rewrap；备份/PITR 复活旧凭据；私钥/APIv3 校验漏洞；updated_by/权限模型错误 —— 采纳，按 L6 六条件落地

- **废止/更正表述**：v1 §4.1-3「主密钥来自 env…后台不提供轮换界面」但无重加密机制；v1 §4.1-2 把 `wechat_access_token` 列入 `app_secrets.name` CHECK；v1 §3.2 私钥正则会误收 `ENCRYPTED PRIVATE KEY`、未设 RSA 最小位数、公钥仅认 SPKI 与现码回退不一致未说明；APIv3「32 字节/字符」含糊；v1 §8 AC-ENV-01 沿用 0025 风格但未提撤销 `b2b_ro` 既有 SELECT；v1 未区分 `app_secrets.updated_by bigint→users(id)` 与审计 actor UUID。
- **v2 口径**：
  1. **批量重加密工具（交付物，L6）**：提供受控运维 CLI/任务 `secrets rewrap --target-key-version N [--batch N] [--dry-run]`：逐行「用旧版本解密 → 用 active 版本重新加密（新 nonce、同名 AAD）→ 同事务 CAS 更新 `cipher_text/nonce/key_version/updated_at`」；失败行保持原样并输出计数，可重跑（幂等）。**硬性顺序**：`SELECT count(*) FROM app_secrets WHERE key_version <> :active` 为 0、readiness `secrets` up、抽样解密明文一致后，才允许从 `APP_SECRETS_OLD_KEYS` 移除旧版本 key；轮换前先在隔离库做恢复 + rewrap 演练（EVID-08）。
  2. **备份分离与 PITR runbook（L6，R5.5 全文）**：①主密钥环（含所有仍在用的历史版本）与 DB dump/PITR 备份**分介质、分权限、分保管人**，禁止同一对象桶/同一备份包；②PITR/备份恢复后系统必须产生「凭据可能已随回滚复活」告警（恢复流程人工触发或运维任务打标 `recovery_event`），因为恢复出的旧密文 `key_version` 合法、readiness 仍绿；runbook 要求逐项核对并强制重新设置/轮换 AppSecret、APIv3（active+previous）、商户私钥/证书、平台公钥，核对 `config_revision`；③书面写明 GCM AAD 只绑 `name`、防跨名替换与篡改，**不防同名列旧密文被 DBA 回写重放，也不防 DBA**；正常并发误覆盖由 `version` CAS 防，残余 DBA/备份风险由备份管控、审计外发（R9-D13）与 runbook 兜底。
  3. **字段校验修正（R3.4 为最终口径）**：
     - 商户私钥：服务端解析；**显式拒绝 `-----BEGIN ENCRYPTED PRIVATE KEY-----`**（口令加密 PEM 不支持）；接受未加密 PKCS#8（`BEGIN PRIVATE KEY`），兼容 PKCS#1（`BEGIN RSA PRIVATE KEY`，与现码 `from_pkcs8_pem` 失败回退一致）并在 `pem_kind` 明示；**RSA modulus ≥2048 bit（key size ≥256 字节）硬拒绝**（含 RSA-1024）；EC 私钥不支持（微信支付要求 RSA）。
     - 平台公钥：**仅接受 SPKI `-----BEGIN PUBLIC KEY-----` 且 RSA ≥2048 bit**；`BEGIN CERTIFICATE-----`（商户证书/apiclient_cert.pem/平台证书）与 `BEGIN RSA PUBLIC KEY-----`（PKCS#1）一律 422 并给针对性文案（「这是证书文件/旧格式公钥，请从微信支付公钥页面复制 `PUBLIC KEY` PEM」）。
     - APIv3：**恰好 32 字节、全部为 ASCII 可打印非空白字符**（正则 `^[\x21-\x7e]{32}$` 或等价，禁空格/Tab/换行）；含首尾空白直接 **422，不做静默 trim**；长度按字节而非 `chars().count()`。
     - AppSecret：维持微信 32 位形态；本包起端点层**不 trim**（需修改 `validate_optional_secret` 对 app_secret/apiv3 的 `raw.trim()` 行为并补「带空格提交 → 422 而非静默修改」测试，NB-02）；AppID 收紧 `^wx[0-9a-f]{16}$`（小写 hex；微信实际形态），历史大写/不合规值 GET 不阻塞但相关写入须先修正。
  4. **类型与授权**：`app_secrets.updated_by` 绑定 `users.id bigint`，禁止写入审计 actor 的 UUID `identity_id`；审计 actor 仍由 `fill_actor` 处理。
  5. **`access_token` 移出 `app_secrets`**：新表 `wx_token_cache`（主键 `app_id`，密文列 + `nonce/key_version`），加密 AAD 使用复合名 `wechat_access_token:<app_id>`（扩展 cipher 调用或独立 AAD 参数），防 A AppID 密文换到 B 行；不设用户 FK（系统刷新 `updated_by` 可空或用系统主体约定）。
  6. **DB 角色最小权限（迁移显式收口，EVID-08）**：
     - `REVOKE SELECT ON app_secrets FROM b2b_ro`（收回 0025:119 的表级授权，满足 L6「b2b_ro 不可读密文」）；如运维仍需版本诊断，新增**不含密文**视图 `app_secrets_meta(name, key_version, updated_at)`（视图属主授权、仅暴露元数据）并 `GRANT SELECT` 给 `b2b_ro`。
     - 新建 `wx_token_cache`、`wechat_user_bindings`、私钥相关对象一律显式 `REVOKE ALL ... FROM b2b_ro` 后按需授元数据视图；阻止 `ALTER DEFAULT PRIVILEGES`（0001:1070-1079 对新表自动给 `b2b_app` 全权限含 DELETE、给 `b2b_ro` SELECT）带来的默认扩散——每张新表在迁移内显式声明 GRANT/REVOKE。
     - `wechat_platform_keys`：`b2b_app` 仅 SELECT/INSERT 与受控列 UPDATE（`status/retired_after/updated_at`），`REVOKE DELETE` 与不可变列 UPDATE；`settings_revisions`/审计类历史表仅 SELECT/INSERT，`REVOKE UPDATE,DELETE`。
  7. D8 书面条件：本包规格即评审要求的修订件；立项前需 LEO/安全/运维对「AGENTS R9 支付证书只从环境变量注入」的修订签字（R9 归档项），六条件缺一则私钥回退 0400 只读挂载方案。
- **落点/验收**：R3.4、R3.6、R5-0031～0034、R6 AC-SEC-01/07、AC-REWRAP-01、EVID-08。

## B-12 C4 自签自测密码学不成立；多公钥自相矛盾且两处硬编码；APIv3 无 previous 窗口 —— 采纳 L5 完整双挂

- **废止表述**：v1 §5.4-C4「可选地用该公钥对…做验签自测（不触网）」「公钥 ID 与公钥不配对」失败项、§2.4-P3「至少数据模型支持多把」的折中、§4.1-2 单值 `wechatpay_platform_public_key`、§7.2 单对象 schema、§3.2 单个公钥 ID/PEM 字段、§5.2「替换后旧证书立即失效，正在进行的退款/回调验签可能受影响」的混合文案。
- **v2 口径**：
  1. **C4 收窄为「平台公钥本地格式校验」**：仅验证 SPKI RSA≥2048 可解析、`key_id` 形如 `^PUB_KEY_ID_[A-Za-z0-9]+$`、计算 DER 指纹；报告固定 `pairing_verified=false` 与文案「公钥格式有效；key_id 与公钥的配对关系只能由微信真实签名回调验证，本地无法推导（PUB_KEY_ID 不是公钥哈希）」。删除「自签自测通过」「ID 与公钥不配对」判项；C2 响应（平台证书接口）不得当作公钥模式配对验证对象。
  2. **完整多公钥集合（L5）**：新表 `wechat_platform_keys(key_id PK, public_key_pem, fingerprint_sha256, key_size, status[pending|active|retired], not_before, retired_after, 审计列)`；草稿可维护多把，发布后进入快照 `Map<key_id, key>`。**订单（`wechat.rs:731` 附近）与退款（`wechat.rs:636` 附近）两处硬编码 `serial != self.config.platform_public_key_id` 全部删除**，统一为「按回调头 `Wechatpay-Serial` 在快照公钥 Map 中选 key → 用该 key 验签；未命中才 `AuthRequired`（退款 400）」；窗口有效性按回调 `Wechatpay-Timestamp` + 现有 `callback_time_window_secs` 与 key 的 `not_before/retired_after` 判定（统一以微信回调时间戳为准并校验时间窗，降低副本时钟偏差影响）。
  3. 退役公钥：`retired_after` 到期自动不用于验签但保留行；手动退役需 B-01 强认证 + 密码 + 审计；窗口内旧 key 签名的在途回调必须仍验通过。EVID-10 用 K1/K2 两对测试密钥分别签订单与退款回调验证双挂、窗口关闭后 K1 返回 401/400 且不动资金状态。
  4. **APIv3 previous 独立窗口（L5）**：快照含 `apiv3_key`(active) + `apiv3_previous_key` + `previous_expires_at`（默认发布轮换时置 `now()+24h`，可配 1–24h，R9）；回调资源解密顺序 active →（未过期的）previous，previous 命中时解密成功并记指标 `wechat_pay_callback_decrypt_fallback_total{result="old_key_hit"}`（不含密文/序列号）并告警提示尽快完成轮换；过期后拒用，解密失败仍按订单 401/退款 400 重投。若不做双解密的旧方案必须明示「重置后在途旧密文通知无法靠重投恢复，只能主动 sync/对账收敛」——本包按 L5 做双解密。
  5. **影响文案按字段拆准（替换 v1 §5.2 混合句）**：换商户私钥/序列号 → 影响**出站** API 请求签名（下单/查单/退款），不影响回调验签；换平台公钥集合 → 影响**入站回调验签**（双挂窗口内新旧均可）；换 APIv3 → 影响回调资源**解密**（previous 窗口兜底在途旧密文）；换 AppSecret → 影响小程序登录、`access_token` 与太阳码。
  6. 监控补未落库失败：验签/解密失败发生在 `payment_notifications` 落库之前，新增指标 `wechat_pay_callback_verify_failures_total{reason_class}`，`reason_class` 闭集 `missing_header|serial_unknown|timestamp_skew|signature_invalid|decrypt_failed|json_invalid`；标签严禁 serial/out_trade_no/request_id/openid；serial 不匹配的 `warn!` 采样输出，防重投风暴打满日志（NB-06）。
- **落点/验收**：R3.4 公钥/APIv3 行、R3.5-C4、R3.6 指标、R4.2 schema、R6 AC-KEYS-01～04、EVID-10。

## B-13 太阳码 scene/token/resolve 断裂；缓存漏 app_id；二进制经 String 损坏；熔断误伤；image 带不了 Bearer —— 采纳，按 L7 全链路重写

- **废止表述**：v1 §3.3「scene=`invite=<token缩写>`，超限由后端改用短键」（无 resolve 数据模型配套）、「业务归因由 `POST /sales/invites/{token}/resolve` 完成」（路径与鉴权均错；小程序实际调 `POST /invites/{token}/resolve`）、§6.4 缓存键公式（缺 `app_id`）与 `response.text()` 隐含文本传输、§6.4-4 把 41030 计入连续失败全局熔断、E10 用 `<image src=sun_code_url>` 直连（Bearer 无法附加）、§6.4-1「或接受 stable_token 幂等刷新」的并发后门、v1 提到的 `history.replaceState`（小程序无此 API）。
- **v2 口径（完整链路见 R3.7）**，要点：
  1. **`scene_key` 短键模型**：`salesperson_invites` 新增 `scene_key text UNIQUE NOT NULL`（≥128 bit 熵，base64url 22 字符，迁移回填存量行）；码内 scene 固定 `s=<scene_key>`（≤24 字符，满足微信 32 上限）；完整 64-hex token 绝不进 scene/缓存键/URL 日志。新增客户侧 `POST /api/v1/invites/scene-resolve`（body `{scene_key}`，走现有客户/可选会话鉴权与过期、停用、归因校验，复用 `POST /invites/{token}/resolve` 同一工作流）；**不使用 `/sales/...` 前缀**（未登录客户无业务员会话）。`scene_key` 可解析邀请归属但**不是登录凭据**，审计记 `invite_id` 或其哈希，不记明文全值。
  2. **小程序端新增 scene 解析层（本包必须交付的端侧代码范围）**：`App.onLaunch/onShow` 与落地页 `onLoad(options)` 两处捕获 `options.scene`（微信扫码冷启动/热启动路径差异必须真机实测，不得凭猜写死）→ `decodeURIComponent` → 白名单 `^s=[A-Za-z0-9_-]{22}$` → 调 scene-resolve → 按 `share_target(home/product/page)+share_ref` 映射到 `app.json` 内**已发布**页面（不再一刀切 `pages/index/index`），完成注册/浏览归因后用 `wx.redirectTo`/`reLaunch` 跳干净路由（小程序无 `history.replaceState`；本地残留用 `wx.removeStorageSync` 清理）；分享卡片既有的 `pages/register/index?invite_token=...` query 链路保留兼容。
  3. **缓存键与表**：`wx_sun_code_cache` 唯一键为完整哈希 `sha256(app_id|scene_key|page|env_version|width|auto_color|line_color|is_hyaline|api_version)`（**必须含 `app_id`** 与接口版本）；表内只存哈希键 + `app_id` + 参数哈希 + `image_bytea`，**不存 scene 明文列**；`expires_at` + 定时清理任务分批删除过期行（多副本幂等，`DELETE ... LIMIT` 分批，受 R3.6 角色授权约束）；正图与负缓存分状态/键前缀，负缓存 TTL 30–60s。
  4. **二进制传输与 200-JSON 判别**：新增返回 `bytes::Bytes` + `Content-Type` 的微信传输方法（上限 2MB），禁止图片走 `response.text()`（UTF-8 lossy 会不可逆损坏）；读取后先判 `Content-Type` 为 JSON 或首非空字节为 `{` → 按 JSON 解析 `errcode` 走错误分支；否则校验 PNG magic `\x89PNG\r\n\x1a\n` 或 JPEG magic `\xFF\xD8\xFF` 后才允许写正图缓存/返回；垃圾字节与超限 body 拒绝且不缓存。
  5. **错误分类与熔断**：参数类 `41030`（页面不存在/未发布）等确定性错误**只对该 cache_key 写短负缓存，不刷 token、不计入全局失败桶、不触发熔断**；鉴权类 `40001/42001/40014` 触发**至多 1 次**受控 token 失效刷新重试；`40164/45009/-1/超时/5xx` 才进入 PG 分布式限频/熔断计数（复用 `rate_limit_counters` 或 advisory lock，跨副本全局有效，内存计数不得作为唯一桶）；连续失败熔断默认 10 次/5 分钟 → 60s 占位（仅系统类错误）。
  6. **取图鉴权与客户端机制**：`GET /sales/invites/{invite_id}/sun-code` 仅该邀请归属业务员本人（有效会话）可调用，缓存命中与否都执行同一鉴权；响应固定 `Content-Type: image/png`、`X-Content-Type-Options: nosniff`、`Cache-Control: private, no-store`。小程序用 `wx.request({url, responseType:"arraybuffer", header:{Authorization:"Bearer ..."}})` 取字节 → `wx.getFileSystemManager().writeFile` 写本地临时文件 → `<image src="{{tempFilePath}}">`；不得用 `<image src>` 直连（无法附加 Bearer），也不新建默认的一次性票据端点（如后续要做票据须另立安全设计）。
  7. **access_token 跨副本一致**：`WxTokenProvider` 集中管理，命名空间键含 `(app_id, app_secret_fingerprint_sha256)`（指纹非秘密，换 Secret 后天然新命名空间，旧行 TTL 自然过期）；多副本用 PG `advisory lock` 或 `SELECT ... FOR UPDATE` 保证**跨进程单飞**，删除 v1「或接受 stable_token 幂等刷新」的并发后门；AppSecret 清除/替换后主动 evict 本命名空间。
  8. **预览测试码**：管理端「试生成」使用保留测试 scene（如 `s=probe000000000000000000`，22 字符占位），端侧/resolve 必须识别为非归因预览，不写 `salesperson_invite_hits`、不进正式邀请缓存键空间（独立 preview 缓存或不缓存）。
- **落点/验收**：R3.7 全节、R4.1 E-SUN-*、R5-0033、R6 AC-SUN2-01～08、EVID-11。

## B-14 V4-A 跨角色手机号直登/合成唯一 openid/手机号合并接管；payer 缺失；后置开门禁必拒单 —— 采纳，按 L2 同窗口 + 硬门禁

- **废止表述/更正**：v1 §0.2「V4-A 未接入…D12 拍板排期」的后置口径、v1 R1「V4-A 未交付则端到端无法闭环」的风险表述（L2 已拍同窗口）、v1 §3.1 R-MP-2「校验成功不代表 code2Session 已接入」的阶段化文案（交付后需更新为能力状态）、v1 R-PAY-1 仅校验支付字段即可开启在线支付（**作废，增加 V4-A 能力硬门禁**）；并更正代码事实：`prepay` body 当前**连 `payer` 字段都没有**（不是「缺 openid 值」），`users.openid` 为 `NOT NULL UNIQUE` 且已存 `import:{phone}`、`courier:<uuid>` 合成值。
- **v2 口径（完整模型见 R3.8）**：
  1. **禁止复用手机号分派逻辑**：V4-A 的 `/auth/mini/login` 用 `code` 换 openid 后，**绝不接受客户端提交的 `phone` 来复用现有 `mini_login` 的 courier→salesperson→customer 分派**（攻击者可用自己合法 code + 受害业务员手机号登录员工身份）；`code2Session` 失败（如 `40029 invalid code`）时**不存在回退按 body.phone 直登的路径**；非生产手机号直登保留 `!is_production()` 路由硬守卫，与生产 code2Session 是两条不隐式互通的路径。
  2. **独立绑定表 `wechat_user_bindings`**（R5-0034）：`PRIMARY KEY (app_id, openid)`、`user_id bigint NOT NULL REFERENCES users(id)`、`UNIQUE(app_id,user_id)`、`unionid` 普通索引（非唯一）、`created_at/last_login_at`；不修改、不清洗 `users.openid` 既有合成数据语义。新 customer 用户的 `users.openid` 写命名空间合成占位 `wx:<app_id>:<sha256(app_id|openid)>`（仅满足 NOT NULL UNIQUE，真实 openid 只存绑定表），**不得**把真实 openid 直接 UPDATE 进 `users.openid`（全局唯一无 app_id 维度，换 AppID 即冲突/覆盖）。
  3. **账号合并红线**：不得按客户端手机号或 `users.phone UNIQUE` 把新 openid 绑定到既有 user（知道手机号即可接管）；手机号绑定只能来自微信 `getPhoneNumber` 服务端换号结果或已验证短信码（本窗口默认不做该绑定能力，R9）。默认策略：openid 无绑定 → 在事务内创建**新的 customer 用户**并写绑定（并发同 code/同 openid 由 PK/UPSERT 兜底，第二次请求返回统一失败码而非 500）；C 端小程序登录只建立 customer 主体会话，**不授予 courier/salesperson 身份与 `sales.edit` 数据范围**；员工微信登录/绑定确认流程默认不在本窗口（R9）。
  4. **`payer.openid` 三处改造**：①`PrepayRequest` 增 `payer_openid`；②下单工作流按**下单 effective AppID**（D4：覆盖后的 `wechat_pay_app_id`，否则小程序 AppID）从 `wechat_user_bindings` 取该 user 在该 AppID 下的 openid，缺失 → 422 `PAYMENT_OPENID_NOT_BOUND`（不构造无 payer 支付单）；③`WechatGateway::prepay` body 增 `payer:{openid}`。默认同 AppID 场景即登录绑定的 openid；支付 AppID 覆盖为另一 AppID 时必须在该 AppID 下另有绑定（或该 AppID 就是当前登录小程序），否则拒绝并提示。
  5. **生产开启在线支付硬门禁（L2）**：后端发布 `online_pay_enabled=true` 时在同一校验链检查 V4-A 能力位 `wechat_login_v4a_ready`（= 绑定表迁移已应用 + code2Session 客户端/端点已部署 + payer 链路编译就绪；以版本/能力常量 + DB 迁移版本判定，不依赖外部网络）；未就绪 → **422/409 `PAYMENT_CAPABILITY_NOT_READY`**，DB 开关保持 false，支付发起不得进入无 payer 的微信下单。能力位通过鉴权接口 `GET /admin/settings/integrations/capabilities` 与状态卡展示；前端隐藏不算门禁，必须后端独立裁决。
  6. **AppID 变更同属高危**：`app_id`/`wechat_pay_app_id` 变更走 B-01 权限 + 密码 + 确认弹窗，明示「AppID 变更是 openid 命名空间变更：旧 AppID 下的 openid/绑定与 `payer.openid` 不可在新 AppID 使用，需用户重新登录/绑定」；`effective_appid` 与商户号是否已在微信商户平台绑定，本地**无法验证**，状态卡只能列为「人工确认 + 0.01 元联调」检查项，不得给「已配对」绿灯（对应 B-14 与 NB-07 边界）。
  7. `code`/`session_key` 防护：`code` POST body、一次性短 TTL；按 IP + 全局维度用 `rate_limit_counters` 分布式限频；统一对外错误码，不回微信原始 `errmsg`；`session_key` 按 AppSecret 级秘密管理——不返回前端、不入审计/日志/`Debug`、默认不落库（如确需落库必须加密且 AAD 绑 `(app_id, openid)`）；审计与报告中的 openid 一律哈希脱敏。
- **落点/验收**：R3.8、R4.3、R5-0034、R6 AC-V4A-01～07、EVID-12。

---

# R2. 非阻断项逐条回应（NB-01 ～ NB-10）

## NB-01 密码限频阈值差一、空密码可刷审计 —— 采纳

- **更正**：现码 `LOGIN_FAILURE_LIMIT=10` 且判定为 `hits > 10`，既有测试循环 10 次断言**前 10 次均 422、第 11 次才 429**。v1「连续失败 10 次 → 429」（§5.2、AC-PAY-03）作废，统一为：**60s 窗口内第 1～10 次密码失败返回 422（每次写 `settings.confirm.denied`），第 11 次起返回 429 + `Retry-After`**；或由后端统一改为「≥10 即 429」但必须同步修改现有测试与契约——**默认采纳前者（不改现码语义，规格与现有测试对齐）**。
- 空/缺 `current_password` 现走 `password_required` 直接 422 且不计数、但每次独立写 denied 审计：本包要求**空密码与错误密码统一计入确认尝试限频**（需小改 `confirm_current_password` 调用链）；已处于锁定态的请求直接 429，不再重复插入 denied 审计（或采样记录），避免持有窃取会话者用空密码无限刷 `audit_logs`。AC-PAY-03 按此重写。

## NB-02 AppSecret/AppID 现有校验描述偏差 —— 采纳

- v1 §3.1「AppSecret 按现有密码口径不自动 trim」与现码不符：`validate_optional_secret` 对 AppSecret/APIv3 均 `raw.trim()`。v2 口径见 B-11-3：本包在端点层改为**含空白即 422、不静默 trim**，并补测试；在代码未改前，验收不得把「不 trim」写成现状。
- AppID 正则收紧为 `^wx[0-9a-f]{16}$`（小写 hex）；若后端决定保留大小写宽容，只能作为**警告级**提示且不得在 v2 中声称「微信允许大写」。默认硬校验小写形态。

## NB-03 主密钥版本不覆盖时读降级行为写错 —— 采纳，保留现有 `.ok()` 语义

- 现码 `secret_view` 对解密失败（含旧 `key_version` 移出密钥环）`.ok()` 吞错，返回 `configured:true, masked:null`；这是 AGENTS 固化设计（坏行不拖垮未触碰字段、`clear` 不依赖解密）。废止 v1 §4.5/AC-SEC-01「后台所有密钥读写 fail-closed」的表述。
- v2 口径：状态卡对该字段显式标「存在不可解密凭据（`decrypt_error` 元数据，不含密文/错误细节）」；连通性测试对应项 fail；**未触碰字段的读写与 `clear` 仍允许**；readiness `secrets` 维持仅检查 `key_version` 覆盖（不全量解密）。批量 rewrap/恢复 runbook 负责彻底修复（B-11）。

## NB-04 env notify_url 守卫弱、E9 导入不能免检 —— 采纳

- 更正现状：生产对 env `PAYMENT_NOTIFY_URL` 仅查 `starts_with("https://")`（`config.rs:423` 附近），不查 userinfo/字面内网 IP；`PAYMENT_API_BASE` 生产硬锁属实。v1 §1.1-4/§3.2 把 env 守卫描述成完整 SSRF 强校验的语气作废。
- 「从环境变量导入」（E-IMP）必须把**每个字段**重跑后台同等校验（格式、SSRF 字面规则、canonical `PUBLIC_BASE_URL`、RSA/字节规则），env 来源不是免检理由；导入私钥文件时读取上限 ≤64KB、拒绝跟随符号链接到预期目录外、**文件路径不得来自请求参数**（仅允许部署约定的固定 env 路径），审计只记字段名与脱敏后的路径摘要（不打绝对私钥路径）。

## NB-05 密钥审计缺 before 指纹；低熵密钥裸哈希是字典预言机 —— 采纳

- `append_secret_audit` 现仅 `after_data`；本包扩展为可记 `before_fingerprint_sha256/after_fingerprint_sha256`，但**仅适用于高熵随机 RSA 私钥的公钥派生指纹**（可公开给审计查看者，用于轮换核对）。
- **AppSecret、APIv3（人工低熵）禁止记录裸/无域分离 SHA-256 指纹**（等同于 B-07 的离线字典预言机）；其审计只记固定 DTO 键 `field/operation/masked/configured/updated_at`，`masked` 沿用 `****末4`。
- 审计 DTO 键名固定，避免 `masked` 放在含 `secret` 的子键下被二次递归掩码成 `***` 的打架；审计 before/after 对比通过 `operation=replaced` + 两侧 RSA 指纹表达。

## NB-06 回调失败监控盲区与高基数指标 —— 采纳

- 见 B-12-6：新增 `wechat_pay_callback_verify_failures_total{reason_class}` 与 `wechat_pay_callback_decrypt_fallback_total{result}`；标签闭集、禁高基数标识；`warn!` 采样；状态卡展示近 1h 分类计数（鉴权接口），不展示 serial 原值以外的敏感内容（serial 本身非秘密，可在实施视图展示）。

## NB-07 C2/C3/C4 结果边界文案收窄、测试 fixture 要求 —— 采纳

- C2 成功判据补充：HTTP 200 且 JSON `data` 为非空数组，元素含 `serial_no` 与 `encrypt_certificate{ciphertext,nonce,algorithm}`；响应体受大小上限约束（复用 64KB/2MB 分级）。
- C3 文案边界：APIv3 成功解密 `/v3/certificates` 平台证书密文，**仅证明「当前 APIv3 能解开平台证书」**；平台证书列表与微信支付公钥 `PUB_KEY_ID_...` 属两套体系，不证明公钥 ID/PEM 配对，也不证明回调验签正确。
- 测试 fixture：C3 mock 必须用真实 AES-256-GCM 以指定 APIv3 加密证书 PEM 生成；C4 若使用签名向量，必须由与目标 `key_id` 对应的测试平台私钥签名，**禁止用商户测试私钥自签后拿平台公钥验**；EVID-10 按此执行。

## NB-08 测试限频桶与密码确认桶分离、超时与返回结构 —— 采纳

- 连通性测试使用独立限频 scope：`settings.connectivity:<identity_id>`（默认 10 次/分）+ per-IP 兜底 + per-app_id/per-mchid 全局桶（默认 600 次/分，后端可调）+ 同目标并发单飞；**不得复用 `settings.confirm` 密码失败桶**（避免跑测试锁死密码确认，反之亦然）。
- 单次测试总超时 ≤10s（连接 ≤3s）；非幂等签名 POST 不自动重试；`GET /v3/certificates` 最多 1 次受控重试且计入总预算。
- 返回结构统一：业务探测失败（微信侧 4xx/5xx、格式/配对失败）一律 **HTTP 200 + 分项报告**；仅未登录 401、无权限 403、请求参数非法 422、限频 429、服务自身缺陷 5xx 使用错误状态码；契约 §7.3 与 AC-CONN 按此统一。

## NB-09 太阳码缓存清理、负缓存、预览 scene —— 采纳

- 见 R3.7 与 B-13-8：物理清理执行器（多副本幂等分批 `DELETE WHERE expires_at < now()`，明确 `b2b_app` 对该一次性缓存表有 DELETE，其他历史表无 DELETE）；正图/负缓存分状态，失败响应绝不带 `image/png` 正图 Content-Type 或图片字节；`scene=probe...` 预览不写归因命中、不进正常缓存键空间。

## NB-10 错误码、指标命名、导航权限、nginx 日志格式细节 —— 采纳

- 回调未认证错误码为 **`AUTH_REQUIRED`**（非 v1 写的 `UNAUTHORIZED`）；422 `details[].field/reason` 的 `reason` 必须是固定白名单文案，禁止把 reqwest/rsa/AEAD 原始错误串塞入回显。
- 状态卡 `gateway_adapter` 继续使用 `PaymentGateway::adapter()`（区分 `wechat/local/disabled`），**不要改用 `channel()`**（`LocalGateway` 的 channel 也是 `"wechat"`，会误显示）。
- 前端 `adminNav.ts` 现按 `settings.manage` 过滤：本包需让支付密钥/小程序密钥相关 Tab、按钮、路由元信息同时检查 `settings.credentials.manage`；仅有 `settings.manage` 时可看非密设置与掩码状态，密钥写控件禁用并提示无权限；后端逐字段独立强制。
- 若 nginx 记录 `Wechatpay-Serial`，必须新增独立白名单 `log_format`（该头非秘密可记），默认格式现状并不记录它；新格式不得记录 `Authorization`/Cookie/`Wechatpay-Signature`/请求体。

---

# R3. 替换正文（可执行规格）

> 本章按主题给出完整新口径，直接替换 v1 对应章节。未列出的交互/视觉细节沿用 v1 §2、§5.1 与项目现有组件规范。

## R3.1 权限与操作模型（替换 v1 §4.3、§5.2、§7.3 权限部分）

### R3.1.1 权限码定义

| 权限码 | 处置 | 可授予方式 | 能力边界 |
| --- | --- | --- | --- |
| `settings.manage` | 已有，保留在 `BOOTSTRAP_GRANTABLE_PERMISSIONS` | 引导管理员可分发（现状不变） | 读两页配置（含掩码/指纹/状态卡）、太阳码非密参数与样式草稿、非敏感展示字段、查看连通性报告 |
| `settings.credentials.manage` | **新增**；入 `PERMISSION_CODES` + `SENSITIVE_PERMISSIONS`；**禁止入 `BOOTSTRAP_GRANTABLE_PERMISSIONS`**；迁移不回填 | 仅严格子集委派（授予者本人必须持有）；首个持有者走带外 CLI/变更 SQL（R3.1.4） | 敏感闭集的草稿写入、导入、测试、发布、回滚、公钥窗口/退役、在线支付开关、AppID/mchid/canonical 地址变更（闭集见 B-01-3） |
| `audit.view` | 已有，保持可引导分发；口径为「授权 Staff 审计查看」非超管 | 现状 | 审计列表/详情；审计 DTO 白名单内容 |
| `admin.identity` / `admin.permission` | 已有，不变 | 现状 | 权限组管理；其持有者对新码的委派仍受严格子集约束 |

后端在路由层（提取器/权限依赖）与用例层 `ensure_*` 双层鉴权；所有新增端点默认 `settings.manage`，凡触敏感闭集的端点/字段升级为 `settings.credentials.manage`（逐字段：同一 PUT 中仅改太阳码颜色不要求新码，改 `app_secret` 则要求——实现上在工作流内按变更字段集裁决并在 403 明细中给出缺失权限码）。

### R3.1.2 操作 × 权限 × 确认矩阵

| 操作 | 权限 | confirm | 当前密码 | 幂等键 | 审计动作 |
| --- | --- | --- | --- | --- | --- |
| GET 配置/状态/报告/能力位 | `settings.manage` | 否 | 否 | 否 | 否（403 写 `access.denied`） |
| 太阳码非密参数草稿（样式/版本/落地映射/开关） | `settings.manage` | 是 | 否 | 是 | `settings.config.draft_saved` |
| 支付组/小程序组敏感字段草稿（闭集 B-01-3） | `settings.credentials.manage` | 是 | **是** | 是 | `settings.config.draft_saved` + `secret.updated`（仅秘密字段） |
| 公钥集合草稿（增改 key_id/PEM/窗口） | `settings.credentials.manage` | 是 | 是 | 是 | `settings.config.draft_saved` |
| 连通性测试 `target=draft/active`（C1–C4 涉秘密） | `settings.credentials.manage` | 否（测试不写库） | 否（会话即凭据；独立限频） | 每次新键（防重复提交，不做结果去重） | `settings.connectivity.tested` |
| C5 回调参考探测 | `settings.manage`（仅对已保存 canonical URL） | 否 | 否 | 每次新键 | 同上（`checks=[callback_probe]`） |
| 显式发布 / 丢弃草稿 / 修订回滚 | `settings.credentials.manage` | 是 | **是** | 是 | `settings.config.published`/`discarded` |
| env 导入到草稿（E-IMP） | `settings.credentials.manage` | 是 | 是 | 是 | `settings.config.imported` |
| 手动 `POST /runtime/reload` | `settings.credentials.manage` | 否 | 否 | 是 | `settings.runtime.reloaded` |
| 清除密钥（clear） | `settings.credentials.manage` | 是（危险勾选） | 是 | 是 | `secret.updated(operation=cleared)` |
| 查看审计日志 | `audit.view` | — | — | — | — |
| 业务员取自己邀请太阳码 | 业务员会话 + 归属校验（非后台权限码） | — | — | — | 不记明文 token |

说明：①「当前密码」校验沿用 Argon2 + 事务外校验 + `settings.confirm.denied` 独立事务；按 NB-01 修订计数（第 11 次 429、空密码计入、锁定态不刷审计）。②所有写请求带 `If-Match`/`expected_version` 做 CAS（R3.2.4）。③密码/秘密永不进 query、URL path、`request_hash` 明文（B-07）。

### R3.1.3 会话与前端可见性

- 权限变更/调组/撤销后旧会话按现有 `principal_auth_version` 失效；补测试：撤销 `settings.credentials.manage` 后用同一 Bearer 立即重放原请求 → 401/403 且不返回缓存 200（EVID-01）。
- 前端：`adminNav.ts` 菜单与路由守卫保留 `settings.manage` 入口；支付页密钥小节、小程序 AppSecret 区块、发布/导入/测试按钮以 `settings.credentials.manage` 决定可用态（无码时控件可见但禁用并说明，或按现有权限指令隐藏——以项目既有权限渲染模式为准，**后端强制不依赖该渲染**）。
- 认证传输事实（B-02）：仅 `Authorization: Bearer`，无运行时 CSRF 校验；OpenAPI 本包修正 securitySchemes；生产部署必须 HTTPS + CSP + nosniff（R3.6.5、EVID-02）。

### R3.1.4 首个 `settings.credentials.manage` 持有者（带外交付）

- 迁移与种子**不授予**该权限（`migrations/verify` 断言角色权限表中无新增授予行）。
- 默认方式：运维执行本包交付的受控 CLI（建议 `cargo run -p b2b-app --bin grant-permission -- --user-id <users.id> --permission settings.credentials.manage --reason "<变更单号>"`，具体二进制名以后端工程结构为准；若不提供 CLI，则使用评审认可的一次性参数化 SQL + 变更单），授予实施负责人的**专用 Staff 权限组**；执行记录（操作人、用户/组、时间、变更单号）归档并在交付简报给出证据。
- 首授身份与是否允许客户方自持，仍列 R9 待 LEO/实施确认；在客户未指定前，默认授予交付实施负责人账号，验收后可由引导管理员按严格子集流程改授客户技术负责人。

## R3.2 env/DB 配置状态机、草稿/发布与熔断（替换 v1 §1.1、§5.1、§5.3、§5.5、D2/D7）

### R3.2.1 数据源状态机（支付组 `payment_config_meta` 单行）

```
                         显式「导入 env 到草稿」(E-IMP, 强认证)
                         或在后台填写 DB 草稿
 [env]  ──────────────────── 保存草稿(draft) ───────────────────► [env + draft]
   │                                                                  │
   │  迁移默认；运行时沿用 env 装配（兼容现有测试与部署）                 │ publish（强认证+CAS+本地硬校验+V4-A门禁）
   │                                                                  ▼
   │                                                              [db/active]
   │                                                                  │
   │                            手动高危「回退到 env 来源」（强认证+审计；仅当 env 仍完整）
   └──────────────────────────────────────────────────────────────────┘

 任意 source_mode 下：PAYMENT_GATEWAY=disabled（env 熔断）= 最高优先级，每次构造快照强制 fused-disabled；
 db 模式加载失败：保留 last-known-good（degraded/stale）或 DisabledGateway，永不自动回退 env/local。
```

- 迁移后默认 `source_mode='env'`；`shop_settings id=1` 恒存在、历史空行、历史导入行**均不触发** DB 优先（废止 B-09 所指 v1 规则）。
- `env → db` 唯一路径：存在已发布 DB 版本（publish 事务内把 `source_mode` 置 `db`、记 `activated_at/activated_by`）。
- `db → env` 仅允许显式手动操作（强认证 + 密码 + confirm + 审计 `settings.config.source_reverted`），且 env 配置仍通过完整校验；**不存在自动回退**。
- 小程序组/太阳码组不涉及支付 env 装配，其草稿/发布状态用通用 `settings_drafts/settings_revisions` 管理；历史已直接落库的 miniprogram 配置迁移为一条 active revision（数据搬迁在 0032 内完成，见 R5）。

### R3.2.2 草稿—测试—发布状态机（所有分组统一）

| 状态/动作 | 内容 | 秘密存储 | 是否影响运行时 |
| --- | --- | --- | --- |
| `absent` | 从无草稿/正式值 | — | 否 |
| `draft_saved` | `PUT .../draft` 成功；`draft_revision+1`；本地格式硬校验通过 | 草稿秘密写 `app_secrets` 名 `draft:<group>:<secret_name>`（独立 AAD），**不覆盖 active 同名行** | 否；active 快照不变 |
| `tested_draft` | `POST .../test target=draft` 完成（仅报告，不推进状态枚举；报告挂在草稿版本上） | 读取草稿密文构造临时客户端 | 否 |
| `published` | `POST .../publish` 成功：草稿秘密在同事务复制/重加密到 active 名；写 `settings_revisions`；CAS `version+1`；触发 reload | active 秘密更新；草稿行可保留至丢弃或被下一草稿覆盖 | 是：原子切换 active 快照 |
| `publish_failed` | 事务成功但运行时 reload/构造失败 | 已落库为 active revision | 保留上一有效快照服务，`reload_state=failed`，可修正后 `POST /runtime/reload` 或发布新版本 |
| `discarded` | `POST .../discard` 删除草稿秘密行与草稿载荷 | 删除 `draft:*` 行 | 否 |

规则：
1. **保存草稿即做全部本地硬校验**（R3.4），格式/长度/PEM/RSA/URL canonical 不过则 422，不落任何草稿（含秘密）。
2. 测试只针对服务端已存草稿或 active，**不接受请求体内联秘密**（B-10）。
3. 发布前置：CAS `expected_version` 匹配；支付组还须过完整性矩阵（R3.4.4）、canonical 地址、`online_pay_enabled` 的 V4-A 能力门禁（R3.8.5）与外部前置人工确认位。
4. 发布响应区分：本实例已应用（`active_revision=draft_revision, reload_state=applied`）/ 等待多副本（`pending`）/ 本实例加载失败（`failed`，保存与版本提交仍成功，禁止回滚已提交事务，按 publish_failed 处置）。
5. 修订历史 `settings_revisions` 存非密载荷 JSONB、变更字段枚举、操作人、时间、`config_revision`；**不存秘密明文/密文副本**（秘密历史回滚默认不支持，回滚=重新录入或 PITR，R5.5）。

### R3.2.3 env 熔断与生产守卫

- `PAYMENT_GATEWAY=disabled` 在**每次快照构建**时强制生效（不是仅启动读一次）：即使 DB 已发布完整配置，运行时快照 `adapter_kind=disabled`，状态卡红色「被环境变量熔断，后台配置不生效」；移除该 env 并重启（L0 变量变更需部署侧）后恢复 DB active 快照。
- `APP_ENV=production` 既有守卫保持并补齐：禁止 local 网关、回调必须 https 且 canonical、`PAYMENT_API_BASE` 锁定官方域名（后台只读）、`trial/develop` 太阳码需强确认、V4-A 能力门禁。
- 非生产默认 `env` 模式可继续用 env mock 装配；一旦显式进入 `db` 模式，同样适用「失败不回退 local/env」。

### R3.2.4 乐观并发（CAS）

- `shop_settings.version bigint NOT NULL DEFAULT 1`（0032 新增）；通用草稿/修订表自带 `revision`。
- 所有 draft/publish/discard/reload 请求带 `expected_version`（或 `expected_draft_revision`/`expected_active_revision`）；更新语句带版本谓词并递增；不匹配 → **409 `CONFIG_VERSION_CONFLICT`**，响应回带当前 `version/draft_revision/active_revision`，前端刷新 diff 后重试。
- 并发证据 EVID-06：20 个不同幂等键写同一组 + 1 个旧版本覆盖请求，仅 CAS 匹配者成功，其余 409。

### R3.2.5 状态卡字段（替换 v1 §3.4）

`source_mode(env|db)`、`env_fused_disabled`、`version`、`draft_revision`、`active_revision`、`draft_dirty`、每分组 `state(absent|draft_saved|published|publish_failed)`、`runtime{adapter_kind, instance_active_revision, reload_state(applied|pending|failed|stale), reload_error_code?}`（错误只给白名单 reason code + 固定文案，不给原始错误串）、`capabilities{v4a_login_ready, payer_openid_provider, platform_multi_key, apiv3_previous_window}`、`latest_check`（ConnectivityReport）、`external_checklist`（纯前端/人工勾选状态：商户平台 AppID 绑定、回调 URL 登记、IP 白名单、0.01 元联调）、主密钥元数据（由鉴权接口直读 `app_secrets`/`app_secrets_meta`：版本集合、不可解密字段名列表，不展示密钥）。

## R3.3 运行时快照、热更新与多副本（替换 v1 §1.2、§5.3）

### R3.3.1 单一不可变快照

```rust
// 示意（最终以后端设计为准；本包允许修改 PaymentGateway/PaymentFacade 签名）
struct PaymentRuntimeSnapshot {
    revision: i64,
    source_mode: SourceMode,            // env | db
    env_fused_disabled: bool,
    adapter_kind: AdapterKind,          // wechat | disabled | local(仅非生产 env 装配)
    effective_mchid: String,
    effective_appid: String,            // D4：wechat_pay_app_id 覆盖或小程序 app_id
    mch_serial_no: String,
    mch_private_key_pem: Zeroizing<String>,
    apiv3_key: Zeroizing<String>,
    apiv3_previous_key: Option<Zeroizing<String>>,
    apiv3_previous_expires_at: Option<DateTime<Utc>>,
    platform_keys: HashMap<String, PlatformKeyMaterial>, // key_id -> PEM/指纹/窗口
    notify_url: String,                 // canonical .../order
    refund_notify_url: String,          // canonical .../refund
    api_base: String,
}
```

- 进程内 `SnapshotHolder` 持 `ArcSwap<Arc<PaymentRuntimeSnapshot>>`；`WechatGateway`、`PaymentFacade`、回调工作流、下单/退款/查单全部从同一 lease 取快照；废止「`Arc<dyn PaymentGateway>` 一次性注入 + 方法级各自 load」与「`PaymentFacade` 保留静态 notify_url」。
- `PaymentGateway::merchant()` 改 owned `(String,String)`，或所有需要 merchant/notify 的操作改为接收 `&PaymentRuntimeSnapshot`/`SnapshotLease` 的 operation-bound 方法；调用方签名允许变更（B-08）。
- 快照构造（解密、PEM 解析、公钥 Map、窗口）失败：不 swap，保留旧 `Arc`；从无成功快照则持有 `DisabledGateway` 并在状态接口报 `publish_failed`。

### R3.3.2 操作级一致性（防跨 await 混快照）

- **回调**：在同一快照 lease 内完成「取头 → 按 `Wechatpay-Serial` 选公钥 → 验签 → APIv3(active/previous) 解密 → `matches_channel`（mchid/appid 比对）」；`verify_and_decrypt` 与资金入账的商户匹配不得跨 lease。时间戳窗校验沿用 `Wechatpay-Timestamp` ± 现有容差。
- **下单**：`ensure_ready`、落库 `payments.channel/config_revision`、事务后 `prepay` 使用同一 revision；`payments.config_revision` 记录下单快照（0032 加列）；`prepay` body 含 canonical `notify_url` 与 `payer.openid`（R3.8）。
- **查单/退款**：首版禁止非终态单热换 mchid/appid（B-09-4），因此 query/refund 恒用当前同商户快照；同商户内证书/APIv3/公钥轮换不影响商户标识。退款通知地址取快照 canonical refund URL，删除 `strip_suffix("/order")` 静默 fallback。
- 交错测试：barrier 强制热切换发生在 `verify_and_decrypt`↔`matches_channel` 之间、`ensure_ready`↔`prepay` 之间，断言同一 revision（EVID-07）。

### R3.3.3 多副本收敛

- 权威收敛源 = DB 中各分组 active `revision`（事务提交即可见）；PG `LISTEN/NOTIFY integration_config_changed`（payload 带 group/revision）仅作加速；每副本 **10–15s 轮询**兜底（NOTIFY 不保证送达、连接池占用、PG 重启后 LISTEN 自动重连并触发全量重读）。
- 单调规则：副本只接受**更大** revision，乱序到达的旧 revision（如延迟 NOTIFY N 晚于 N+1）不得回退；快照 swap 为原子指针替换，不存在半新半旧请求。
- 状态接口至少返回本实例 `instance_active_revision/reload_state`；多副本实例清单若不新增心跳表则标记为「尽力视图」，前端文案以「发布后预计 60 秒内全实例生效，超时请点重试或检查副本日志」为准；不虚构 x/y 实例计数（若实现实例心跳表可提供 x/y，须在契约注明来源）。
- 发布后 60s 未收敛：状态卡黄色警告 + 「重试加载」（`POST /admin/settings/runtime/reload`，强认证、幂等、审计）；连续失败接指标告警。
- `/health/ready` 不因此 503（B-09-3）。

## R3.4 字段清单与校验修订（替换 v1 §3.1、§3.2 字段表与 R-PAY 规则）

> 仅列**新增/变更/废止**字段规则；未列出的既有字段（`cod_enabled`、颜色、宽度等）沿用 v1 与现契约。

### R3.4.1 小程序凭据

| 字段 | v2 口径（替换 v1 对应行） |
| --- | --- |
| `app_id` | 硬校验 `^wx[0-9a-f]{16}$`（NB-02）；变更属敏感闭集（`credentials.manage`+密码+发布）；弹窗明示 openid 命名空间变更（B-14）；GET 明文；变更后旧 AppSecret 必失败、token 命名空间按 secret 指纹隔离 |
| `app_secret` | 只写；1–1024 字符上限保留，微信形态 32 字符**警告级**提示；**不 trim**，含首尾空白/换行 → 422（需改 `validate_optional_secret`）；写入/清除/替换统一 `credentials.manage`+confirm+密码+幂等（废止 v1「仅 confirm/建议密码」）；GET 仅 `configured/masked(****末4)/updated_at`；不记裸指纹（NB-05） |

### R3.4.2 商户身份与私钥

| 字段 | v2 口径 |
| --- | --- |
| `wechat_mch_id` | `^\d{8,20}$`；变更属敏感闭集；**存在非终态支付单/未结退款时发布变更 → 409 `PAYMENT_MERCHANT_SWITCH_BLOCKED`**（B-09） |
| `wechat_pay_app_id` | 可空，空=运行时取小程序 `app_id`（D4）；格式同 AppID；变更同 mchid 阻塞规则；与小程序 AppID 不一致给绑定警告，且「已在商户平台绑定」是**本地不可验证的人工确认项**，状态卡不给配对绿灯（B-14） |
| `wechat_mch_serial_no` | `^[0-9A-Fa-f]{40,64}$`，规范化大写存储；敏感闭集（出站签名身份） |
| `wechatpay_mch_private_key_pem` | 只写 ≤8192 字符；**拒绝加密 PEM（`ENCRYPTED PRIVATE KEY`）**；接受未加密 PKCS#8 与 PKCS#1（契约 `pem_kind` 枚举 `rsa_pkcs8`/`rsa_pkcs1`）；**RSA ≥2048 bit 硬校验**；必须含 BEGIN/END 行；GET 仅 `configured/kind/key_size/fingerprint_sha256(公钥 DER)/updated_at`；指纹可入审计（高熵）；入库 `app_secrets`（active 名 + `draft:payment:wechatpay_mch_private_key` 草稿名），`b2b_ro` 不可读（R3.6） |
| `wechatpay_api_v3_key` | **恰好 32 字节、ASCII 可打印非空白（`^[\x21-\x7e]{32}$`）**；含空白 422 不 trim；只写；审计仅掩码不记指纹 |
| `wechatpay_api_v3_key_previous` + `previous_expires_at` | **新增**：轮换时旧 APIv3 保留于 `app_secrets` 独立名，过期时间落 `payment_config_meta`；窗口默认 24h（1–24h 可配，R9）；解密 active 失败且 previous 未过期时试 previous；命中计指标；到期由发布/定时清理清除并审计 |

### R3.4.3 回调地址与平台公钥集合

- **canonical 回调（B-04）**：新增 L0 env `PUBLIC_BASE_URL`（如 `https://pay.example.com`，不带尾斜杠/路径）。`notify_url` 提交值必须**精确等于** `<PUBLIC_BASE_URL>/api/v1/callbacks/wechatpay/order`；`refund_notify_url` 精确等于 `<PUBLIC_BASE_URL>/api/v1/callbacks/wechatpay/refund`。不满足 → 422 `CALLBACK_URL_NOT_CANONICAL`（details 给出期望值）。前端「使用当前域名填充」生成该值但以后端校验为准；R-PAY-4 旧表述（「域名一致即可、不信任 Host」）替换为「精确相等 + 受信任 origin 仅来自 env」。
- **平台公钥集合（替换 v1 单值字段与单对象 schema）**：

| 字段/表 | 口径 |
| --- | --- |
| `wechat_platform_keys` | 独立非密表（R5-0032）：`key_id PK`（`^PUB_KEY_ID_[A-Za-z0-9]+$`）、`public_key_pem`（仅 SPKI `BEGIN PUBLIC KEY`、RSA≥2048、≤4096）、`fingerprint_sha256`、`key_size`、`status(pending/active/retired)`、`not_before`、`retired_after`、审计列；**公钥不是秘密**，PEM 明文存表，完整性靠指纹/审计/历史表防篡改 |
| 草稿公钥集合 | 支付草稿载荷含 `platform_keys: []` 全量集合（新增/改窗口/退役），发布整体切换快照 Map；退役需密码确认 + 影响文案 |
| 运行时选 key | 订单与退款两处验签统一：按回调头 `Wechatpay-Serial` 查快照 Map 且在 `not_before~retired_after` 窗口内 → 用该公钥；未命中/过期 → 订单 401 `AUTH_REQUIRED`、退款 400 `FAIL`；时间戳窗沿用现状 |
| GET 响应 | `platform_keys: [{key_id, fingerprint_sha256, key_size, status, not_before, retired_after, updated_at}]`（不回 PEM 正文，或仅在有权限时回显 PEM？默认**不回 PEM 正文**，只回元数据；PEM 只写不回显，与私钥一致的录入体验） |

### R3.4.4 完整性与启用门禁（替换 R-PAY-1～5）

- **R-PAY-1（草稿完整性）**：`online_pay_enabled=true` 的**发布**必须满足：mch_id、effective_appid、APIv3(active)、序列号、私钥、至少一把处于 active 窗口的平台公钥、canonical order/refund URL 全部已配置且通过本地硬校验；否则 422 `PAYMENT_CONFIG_INCOMPLETE` + 字段级 details。
- **R-PAY-2（草稿可不完整）**：允许保存不完整草稿且开关为 false；格式硬校验始终执行。
- **R-PAY-3（clear 互斥与联动）**：同字段新值与 clear 互斥（422）；清除仍被 active 配置依赖的秘密时，发布事务内自动把 `online_pay_enabled` 置 false（采纳 v1 建议的顺滑方案，已定），审计 before/after 完整体现；clear 本身可在草稿态操作。
- **R-PAY-4（canonical）**：见 R3.4.3，取代旧 R-PAY-4。
- **R-PAY-5（AppID 不一致）**：警告不阻断，但必须勾选「已知晓支付 AppID 与小程序 AppID 不一致且已在商户平台绑定」人工确认位，否则发布在线支付开启态时 422。
- **R-PAY-6（V4-A 硬门禁，L2）**：生产发布 `online_pay_enabled=true` 时，后端校验 `capabilities.v4a_login_ready=true`（R3.8.5），否则 422/409 `PAYMENT_CAPABILITY_NOT_READY`；**C1–C5 外部探测全绿不是门禁**；C5 永远仅参考。
- **R-PAY-7（商户标识变更阻塞）**：见 B-09-4。
- **R-PAY-8（外部前置确认）**：开启在线支付的发布请求必须带 `external_checklist_attestation`（AppID 绑定、回调 URL 已在商户平台登记、出口 IP 白名单三项勾选），缺勾选 422；该确认不代表系统已验证，0.01 元联调仍是上线后/预发必做证据。

## R3.5 连通性五项探测（替换 v1 §5.4；C5 降级；太阳码试生成独立）

> 总原则：探测由后端真实发起，禁止前端伪造；业务探测失败 HTTP 200 分项报告；鉴权/参数/限频错误才用 4xx/5xx；独立限频桶（NB-08）；审计 DTO 白名单（R3.6.3）。

| 编号 | 名称 | 探测实现（v2 最终口径） | 成功判据 | 失败映射（白名单 reason_code + 固定中文） |
| --- | --- | --- | --- | --- |
| **C1** | 小程序凭据 | **`POST https://api.weixin.qq.com/cgi-bin/stable_token`** JSON body（B-05）；token 纳入 `WxTokenProvider` 同一缓存，不回传、不审计 | `access_token` 签发（仅内部缓存），报告 `token_issued=true, expires_in` | `40013` appid_invalid；`40125` appsecret_invalid；`40164` ip_not_whitelisted（受控响应可回显当前出口 IP，非敏感）；`upstream_timeout/upstream_unreachable`；错误经 `without_url()` 清洗 |
| **C2** | 商户身份 + 私钥 + 序列号（触网配对，不可被 C4 替代） | 用草稿/active 快照构造 `WechatGateway` 调 `GET /v3/certificates`（WECHATPAY2-SHA256-RSA2048 签名）；响应限 64KB | HTTP 200 且 `data[]` 非空，元素含 `serial_no` 与 `encrypt_certificate{nonce,ciphertext,algorithm}`（NB-07） | `SIGN_ERROR`/401 → serial/私钥不配对或私钥有误；`MCH_NOT_EXISTS`；`APPID_MCHID_NOT_MATCH`；`upstream_*`；区分 reason_code，不回原始报文 |
| **C3** | APIv3 密钥 | 用 C2 返回的平台证书密文做真实 AEAD_AES_256_GCM 解密（测试 fixture 用真 GCM 构造，NB-07） | 成功解密出平台证书 PEM | `apiv3_decrypt_failed`（APIv3 不正确或为旧值）；成功文案明示「仅证明可解密平台证书，不证明回调公钥配对」（NB-07） |
| **C4** | 平台公钥**本地格式**（更名，不再叫「公钥配对自检」） | 本地解析 SPKI PEM、RSA≥2048、校验 `key_id` 形态、算 DER 指纹；**不触网、不做自签自测** | 格式合法；报告恒带 `pairing_verified=false` 与固定说明 | `invalid_public_key_pem`/`weak_key`/`certificate_instead_of_public_key`/`bad_key_id_format`；**删除**「ID 与公钥不配对」判项（本地无法判定，B-12） |
| **C5** | 回调公网链路**参考信号**（降级） | 专用加固 client 向**已保存的 canonical** order URL 发无合法签名探测 POST `{"_probe":true}`：DNS 全记录校验 + 连接钉 IP、`redirect(none)`、`https_only`、`no_proxy`、5s/3s 超时、64KB 上限（B-03）；**只测 active 已保存 URL，不接受草稿/任意 URL** | 仅表示「得到应用形态响应（如 401 AUTH_REQUIRED）且传输层安全策略未拦截」；报告标 `evidentiary_value:"reference_only"`；UI 不得显示「回调已验证/body 透传正常」 | dns/tls/timeout/`unexpected_status(<code>)`/`ssrf_blocked(resolved_private_ip|redirect_blocked|proxy_blocked|body_too_large)`；200/404/302/403 等提示「请求可能未到达回调处理器，检查 Nginx/路由/Basic Auth/body 改写」，但**不得据此断言 body 透传失败或成功** |

**独立动作 P-SUN（太阳码试生成，不属于五项）**：`POST /admin/settings/miniprogram/test {checks:["sun_code_preview"]}` 或太阳码 Tab 按钮，用草稿/active 小程序凭据调 `wxacode.getUnlimited` 生成 `s=probe000000000000000000` 预览码；按 R3.7 二进制协议与错误分类处理；预览不写归因、不进正式缓存键（NB-09）。

**证明力边界（必须写入 UI 文案与验收报告）**：C2 是唯一触网验证「私钥↔序列号↔商户号」配对的探测；C3 证明 APIv3 可解平台证书；C4 仅格式；C5 仅参考；回调验签/body 透传/公钥 ID 配对/APIv3 在真实回调中的正确性，只能由 ①预发固定平台签名向量 + `raw_body` SHA-256 比对（EVID-04）或 ②微信真实签名回调（0.01 元联调与在途通知观察）证明。

**探测编排**：`POST /admin/settings/wechat-pay/test` body `{target:"draft"|"active", checks?:[...], idempotency_key}`；`POST /admin/settings/miniprogram/test` 同理。返回 200 `ConnectivityReport{checked_at,target,overall,checks:[{code,status,message_human,reason_code?,channel_code?,request_id?,elapsed_ms,evidentiary_value?}]}`；`channel_code/request_id` 可展示给实施排障（白名单），不含密钥/Authorization/原始 body。

## R3.6 加密存储、审计 DTO 白名单、备份与日志（替换 v1 §4.1、§4.2、§4.4、§6.3）

### R3.6.1 秘密存储闭集与命名

| 存储 | 名称/表 | 秘密性 | 说明 |
| --- | --- | --- | --- |
| `app_secrets`（复用 0025 AES-256-GCM/nonce/AAD/key_version） | `miniprogram_app_secret`、`wechatpay_api_v3_key`、`wechatpay_api_v3_key_previous`、`wechatpay_mch_private_key`，以及草稿名 `draft:<group>:<name>` | 秘密 | 扩展 name CHECK（只扩不缩）；草稿与 active 同名空间隔离靠 AAD 全名 |
| `wechat_platform_keys`（新表） | 平台公钥 PEM | 非秘密 | 独立表 + 指纹 + 窗口 + 受控角色权限（R3.4.3、R5-0032） |
| `wx_token_cache`（新表） | 微信 access_token 密文，PK `app_id` | 秘密（短期） | 不入 `app_secrets` CHECK；AAD=`wechat_access_token:<app_id>`；`b2b_ro` 无权 SELECT |
| `wechat_user_bindings`（新表） | openid/unionid | 个人数据 | 非加密列但 `b2b_ro` 收回 SELECT；报告中哈希脱敏 |

- 写入前服务端完成格式解析（不加密垃圾）；加密与写库同事务；明文仅存于请求内存与加密瞬间；相关 struct 手写 `Debug` 为 `<redacted>`（含 `HttpRequest/HttpResponse`，B-05）。
- `app_secrets.updated_by` 为 `bigint REFERENCES users(id)`，绑 `users.id`；禁止写审计 actor UUID。
- 主密钥仍只来自 `APP_SECRETS_MASTER_KEY(_VERSION/_OLD_KEYS)`，不进后台/DB；后台不提供主密钥轮换 UI，只展示版本与 readiness 元数据。

### R3.6.2 批量重加密（rewrap）工具（L6 交付物）

- 形态：受控运维 CLI 或等价一次性运维任务（参数 `--target-key-version N --batch 100 --dry-run`），在部署运维权限下运行；不暴露 HTTP 端点。
- 算法：分页选取 `key_version <> N` 的行 → 逐行旧版本解密 → active 版本加密（新随机 nonce、AAD=name 不变）→ 单事务 CAS 更新（`WHERE name=? AND key_version=?`）；失败行回滚该行、计数并继续，整任务可重跑；`draft:*` 行同样处理或先丢弃过期草稿（工具提供 `--include-drafts`，默认包含）。
- **删除旧 key 的硬顺序**：①隔离库恢复演练通过；②rewrap 完成；③`SELECT count(*) FROM app_secrets WHERE key_version <> :active` = 0；④readiness `secrets` up 且抽样解密/功能验证通过；⑤才允许从 `APP_SECRETS_OLD_KEYS` 移除旧版本并滚动重启。违反顺序导致旧版本缺失时按 NB-03 降级（字段标不可解密、clear 允许、未触碰字段可写），不得假装全绿。

### R3.6.3 审计 DTO 白名单（第一道防线）

所有配置/密钥/测试/发布/导入审计的 `before_data/after_data` 只允许下列固定 schema（字段名闭集，后端定义 serde 结构并在契约固化，禁止 `serde_json::Value` 自由透传上游错误）：

```text
ConfigAuditDTO {
  group: "payment" | "miniprogram" | "sun_code",
  changed_fields: Array<enum field_name>,        // 闭集，不含值
  change_set: Array<{ field: enum, op: "set"|"replaced"|"cleared"|"unchanged",
                     configured?: bool, masked?: "****1234",
                     fingerprint_sha256?: string }>, // fingerprint 仅高熵 RSA 公钥派生
  revision_before?: i64, revision_after?: i64,
  version_before?: i64, version_after?: i64,
  source_mode_before?: "env"|"db", source_mode_after?: "env"|"db",
  confirmation: "explicit"|"password",
  attestations?: Array<enum>,                    // external_checklist / trial_warning / appid_namespace
  result?: "ok"|"failed", reason_code?: enum,    // 白名单错误码，禁原始串
  counts?: { elapsed_ms?: i64, http_status?: u16, channel_code?: string, request_id?: string }
}
SecretAuditDTO { field: enum, operation: "set"|"replaced"|"cleared",
                 configured: bool, masked?: string,
                 before_fingerprint_sha256?: string, after_fingerprint_sha256?: string } // 仅 RSA 私钥
ConnectivityAuditDTO { target: "draft"|"active", checks: Array<{code: enum, status: enum,
                 reason_code?: enum, channel_code?: string, request_id?: string, elapsed_ms?: i64}> }
```

- **禁止**进入审计字符串字段：PEM 任意片段（含 base64 主体，不只 BEGIN/END）、APIv3/AppSecret/access_token/session_key 原值与裸哈希、`Authorization`/`Wechatpay-Signature` 头、reqwest/ring/AEAD 原始错误、完整 URL query、请求/响应 body。
- `mask_audit_secrets` 第二道防线扩展：词根新增 `apiv3key`、`signature`；保留 `privatekey/apikey/sessionkey/accesskey/secretkey/nonce/token/password/passwd/secret/cipher/credential/authorization`；`token_issued` 等布尔元数据走精确键名白名单；非 JSON 自由文本补值模式扫描（PEM 头、`secret=`、`Bearer `、`WECHATPAY2-`）。审计写入前与读取时双重脱敏保持。
- 审计动作闭集（新增）：`settings.config.draft_saved`、`settings.config.published`、`settings.config.discarded`、`settings.config.source_reverted`、`settings.connectivity.tested`、`settings.runtime.reloaded`、`settings.config.imported`、`settings.confirm.denied`、既有 `settings.updated`/`secret.updated`/`access.denied`。
- **本期无审计导出端点**（B-06）；验收删除「审计导出 CSV」断言。审计列表/详情继续受 `audit.view` 控制；`audit.view` 非超管硬边界（如 LEO 要求 S18 仅超管，见 R9）。

### R3.6.4 备份分离与 PITR 回滚 runbook（L6）

1. **分离保管**：PostgreSQL 逻辑备份/PITR WAL 归档（含 `app_secrets`/`wx_token_cache` 密文）与主密钥环（`APP_SECRETS_MASTER_KEY` 及全部 `OLD_KEYS` 历史版本）必须不同介质、不同对象桶、不同访问审批；备份文件本身加密；主密钥由部署密钥管理/离线密封保管，禁止进入 DB dump、仓库、镜像、工单附件。
2. **恢复后告警**：任何 PITR/备份恢复演练或真实回滚完成后，运维必须在变更单记录 `recovery_event` 并触发后台/监控告警「凭据可能已随备份回滚到旧版本（GCM 校验仍会通过，readiness 仍可能为绿）」。
3. **强制核对/重置 runbook**（恢复后、开放流量前）：
   - 核对 `config_revision`/`payment_config_meta.source_mode` 与预期恢复点；
   - 逐项验证或重新设置：小程序 AppSecret、APIv3 active+previous、商户私钥/证书序列号、平台公钥集合；凡在备份点之后在微信侧轮换/重置过的秘密，一律视为已被回滚复活，必须重新录入并发布；
   - 检查 `wechat_user_bindings`/`salesperson_invites.scene_key` 等新表在恢复点是否存在（PITR 到 0031 之前的时点会缺表，需重新前向迁移到最新）；
   - 用 C1/C2/C3 + 预发签名向量/小额联调验证后再恢复生产流量；
   - 记录恢复点、责任人、重录字段清单、验证证据。
4. **边界声明**：GCM AAD 绑 `name` 防跨名替换/篡改，不防同名行旧密文被 DBA 回写重放，也不防持有备份与密文者的离线攻击；正常并发误覆盖由 `version` CAS 与修订历史防；残余 DBA/备份风险由备份访问管控、主密钥分离、审计与（可选）审计外发告警兜底（D13/R9）。
5. **应用回滚**：本包迁移只增不缩（R5），应用代码回退到旧版本后新增表/列保留且对旧代码无害；但旧代码不识别草稿/发布状态机，回滚窗口内禁止继续使用新后台写配置（部署顺序：先停新写入 → 回滚应用 → 或前向修复）；`b2b_ro` 收回 `app_secrets` SELECT 后若回滚的旧报表任务依赖该读权限，按 R5.4 提供元数据视图或临时 GRANT 变更单（不恢复密文表级 SELECT 为默认）。

### R3.6.5 日志、传输与浏览器侧

- 出站错误 `without_url()`、结构体手写 `Debug`（B-05）；`tracing` 不得记录 Authorization/Cookie/签名/请求体；微信回调日志保留 `Wechatpay-Serial`（非秘密）须用独立白名单 `log_format`（NB-10），默认不记录。
- nginx/TraceLayer 对 `/invites/`、`/sales/invites/` 路径使用路由模板，不记录含 token/scene_key 的原始 URI；交付日志扫描证据（EVID-11）。
- 管理端生产响应头：`Content-Security-Policy`、`X-Content-Type-Options: nosniff`、`Strict-Transport-Security`（HTTPS 网关）、`X-Frame-Options`/`frame-ancestors`（B-02/EVID-02）。
- 浏览器：秘密输入 `type=password`、`autocomplete="new-password"`；不写 localStorage/sessionStorage/URL；离开页面清空内存值；不新增明文查看/导出；截图证据仅掩码/指纹。
- 密钥相关错误响应（422/500/报告）一律不含秘密与原始上游报文；`INTERNAL` 对外固定文案（现码已不回 detail，保持）。

## R3.7 太阳码全链路重写（替换 v1 §3.3、§6.4、§7 E3/E10、§8.6）

### R3.7.1 scene_key 数据模型与 scene 形态

- 迁移 0033 给 `salesperson_invites` 增加 `scene_key text`（回填存量：base64url(16 随机字节)=22 字符）→ `SET NOT NULL` → `CREATE UNIQUE INDEX`；新邀请创建时在同一事务生成，唯一冲突重试（极低概率）。
- 码内 scene **固定** `s=<scene_key>`（前缀 `s=` 2 字符 + 22 = 24 ≤ 32）；不使用 v1 的 `invite=<token缩写>`；完整 64-hex `token` 不进 scene、不进缓存键、不进 nginx 日志。
- `scene_key` 是可解析邀请归属的**能力短键**，不是登录/会话凭据；服务端审计与指标用 `invite_id` 或 `sha256(scene_key)`，不记明文全值；解析端点对限流/枚举攻击使用 IP+全局分布式限频（复用 `rate_limit_counters`）。

### R3.7.2 解析链路（客户端 + 服务端）

- 新增客户侧端点 `POST /api/v1/invites/scene-resolve`，body `{ "scene_key": "s=..." | "<22字符>" }`（兼容带不带前缀，服务端规范化）；鉴权与现有 `POST /invites/{token}/resolve`（`router.rs:532`，客户公开/可选会话）一致，**不是** `/sales/invites/...`（那是业务员 `view.session`，未登录客户会 401）；内部复用同一 resolve 工作流，执行 token/邀请的过期、`status=disabled`、业务员状态与归因校验，返回与 `InviteResolution` 同构（`share_target/share_ref/...`）。
- 小程序端改造范围（本包必须交付）：
  1. `App.onLaunch(options)`/`App.onShow(options)` 与落地页 `onLoad(options)` 捕获 `options.scene`；微信会对 scene 做 URL 编码，统一 `decodeURIComponent`（异常 → 丢弃并走默认首页，不崩）。
  2. 白名单校验 `^s=[A-Za-z0-9_-]{22}$`；不合法（含 `probe` 占位的识别走单独前缀常量 `s=probe`）→ 不当作邀请归因。
  3. 调 `POST /invites/scene-resolve`；按返回的 `share_target`（home/product/page）+ `share_ref` 映射到 `app.json` 已发布页面（商品详情/微页面/注册归因页），不再默认且仅落 `pages/index/index`；需要注册归因时走现有注册页与邀请 storage 逻辑，完成后 `wx.redirectTo/reLaunch` 到不带 scene 的干净路由，并用 `wx.removeStorageSync` 清理暂存（**不使用** 小程序不存在的 `history.replaceState`）。
  4. 分享卡片既有 `?invite_token=<64hex>` query 链路（`packages/salesman/pages/invite/index.ts` 等）保持兼容：注册页现有 `invite_token` 处理不删除；scene 与 query 两条入口归一到同一 resolve/归因工作流。
  5. 冷启动（扫码直接进入）与热启动（小程序在后台被扫码唤起）分别在真机验证 `options.scene` 到达位置；开发者工具模拟 + 真机预览/体验版证据（EVID-11）。
- 预览探测 scene `s=probe000000000000000000` 被 resolve 与生成链路识别为 `preview=true`：不写 `salesperson_invite_hits`、不产生归因、不进正式缓存。

### R3.7.3 access_token 与出码客户端

- `WxTokenProvider`：`POST /cgi-bin/stable_token`（B-05）；缓存命名空间 `(app_id, app_secret_fingerprint_sha256)` 落 `wx_token_cache`（密文，AAD 绑 app_id）；提前 300s 过期；多副本 `pg_advisory_xact_lock` 或 `SELECT ... FOR UPDATE` 单飞刷新（删除幂等并发后门）；AppSecret 更换后新指纹命名空间天然隔离，旧行 TTL 清理；token 不返前端、不审计、不进 Debug/日志。
- 出码：`POST https://api.weixin.qq.com/wxa/getwxacodeunlimit`（`scene,page,env_version,width,auto_color,line_color,is_hyaline,check_path` 按微信协议），使用**二进制传输方法**（`bytes::Bytes` + Content-Type，上限 2MB，禁止 `.text()`）；超时 5s（可配），不自动重试非幂等生成（或仅对网络错误最多 1 次，计入预算）。

### R3.7.4 缓存、二进制判别与错误分类

- 正图缓存表 `wx_sun_code_cache`：`cache_key char(64) PK = sha256(app_id|scene|page|env_version|width|auto_color|line_color|is_hyaline|api_version)`（**首段必须含 app_id**）、`app_id`、`params_hash`、`image_bytea`、`content_type`、`status(ready|negative)`、`negative_reason`、`expires_at`、`created_at`；不存 scene 明文列。默认 TTL 与邀请有效期对齐 30 天（待定 R9）；过期行由后台定时任务多副本幂等分批清理（每批 ≤1000、`DELETE ... WHERE ctid IN (...)` 或等价，避免长事务）。
- 响应判别顺序（HTTP 200 不代表成功）：①读取 ≤2MB；②若 `Content-Type` 含 `application/json` 或 trim 后首字节为 `{` → 解析 `{errcode,errmsg}` 走错误分支；③校验 PNG/JPEG magic bytes；④通过才写 `status=ready` 正图缓存并返回；否则按上游异常处理，**绝不写正图缓存、绝不返回 `image/png` 头给错误体**。
- 错误分类与熔断（替换 v1 §6.4-4 单一失败桶）：

| 类别 | errcode/信号 | 处置 |
| --- | --- | --- |
| 确定性参数错误 | `41030`（page 不存在/未发布）、`40097`（参数非法）等 | 仅该 key 写 `negative` 短缓存（默认 60s）；**不刷 token、不计全局失败桶、不触发熔断**；管理端/小程序给可读文案与修复锚点（page 配置/发布状态） |
| token 鉴权类 | `40001/40014/42001` | 使当前命名空间 token 失效，**至多刷新重试 1 次**；仍失败按系统类计数 |
| 准入/配额/系统类 | `40164`（IP 白名单）、`45009`（频控）、`-1`、超时、5xx、垃圾二进制 | 计入 PG 分布式限频/熔断（默认 10 次/5 分钟 → 熔断 60s，仅此类）；`40164` 文案回显受控出口 IP；熔断期直接失败占位 |

- 限频/计数一律落 `rate_limit_counters` 或 PG 锁，跨副本全局有效；禁止进程内内存作为唯一配额桶（N 副本放大 N 倍）。

### R3.7.5 取图端点与小程序渲染

- `GET /api/v1/sales/invites/{invite_id}/sun-code`：路径参数为 `salesperson_invites.id`（bigint），**不再使用 64 位 token**（B-06）；鉴权 = 业务员会话且 `salesperson_identity_id` 与邀请归属一致（或具备销售管理权限，按现 sales 路由策略）；缓存命中与未命中执行同一鉴权；不允许客户会话/任意 token 触发 cache-miss 出码（防配额穿透）。
- 响应：`200 image/png` + `X-Content-Type-Options: nosniff` + `Cache-Control: private, no-store`；不可用：`200` 或 `409` 统一 JSON `{status:"unavailable", reason_code, message_human}`（前后端约定一种，默认 409），**绝不返回伪造可扫码图**（项目红线）。
- 小程序渲染链路：`wx.request({ url, responseType:"arraybuffer", header:{ Authorization: "Bearer " + token } })` → 校验状态码/Content-Type/magic → `wx.getFileSystemManager().writeFile({ filePath: `${wx.env.USER_DATA_PATH}/sun_<invite_id>.png`, data: res.data, encoding:"binary" })` → `setData({sunPath})` → `<image src="{{sunPath}}">`；失败显示「小程序码暂不可用，请联系管理员」占位与重试；该请求复用小程序 request 合法域名，无需额外 `downloadFile` 域名。
- 业务员端邀请页加载时按需请求（懒生成，不阻塞创建邀请）；同一邀请重复打开命中缓存；海报合成如需 canvas，使用本地临时文件路径；相册保存为既有能力还是新增能力由 R9 确认（默认不新增相册写入，规避新增微信隐私声明）。

### R3.7.6 管理端太阳码配置（替换 v1 §3.3 字段表中与 scene 相关行）

- 保留：`sun_code_enabled`、`sun_code_env_version`（默认 `release`，非生产默认 `trial`，生产选 trial/develop 强确认）、`sun_code_width`(280–1280，默认 430)、`sun_code_auto_color`、`sun_code_line_color`、`sun_code_is_hyaline`、`sun_code_cache_ttl_seconds`(300–2592000，默认 2592000)。
- 变更：删除运营可改的 `sun_code_scene_prefix`（前缀固定 `s=`，高级只读展示）；`sun_code_default_page` 不再是单一默认页，改为**按 `share_target` 的落地映射表**（home/product/page 各自映射到 `app.json` 已发布页面，默认 `home→pages/index/index`、`product/page→由 share_ref 解析的既有详情/微页面`，校验页面在已发布清单内）；试生成按钮与 P-SUN 按 R3.5。
- 交叉规则保留 R-SUN-1（Secret 更换 evict）、R-SUN-4（缓存图不等于授权，resolve/过期/停用规则不变）；废止 R-SUN-2 旧公式，替换为 R3.7.4 含 `app_id` 的公式。

## R3.8 V4-A：code2Session、绑定表与 payer.openid（新增整节；关闭 v1 D12 风险 R1）

### R3.8.1 数据模型（迁移 0034）

```sql
CREATE TABLE wechat_user_bindings (
  app_id        text NOT NULL,
  openid        text NOT NULL,
  user_id       bigint NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
  unionid       text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  last_login_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (app_id, openid),
  UNIQUE (app_id, user_id)
);
CREATE INDEX ix_wechat_user_bindings_unionid ON wechat_user_bindings(unionid);
-- 权限：REVOKE ALL FROM b2b_ro（openid 属个人数据）；b2b_app 仅 SELECT/INSERT/UPDATE(last_login_at)
```

- `users.openid`（`NOT NULL UNIQUE`，已存 `import:`/`courier:` 合成值）**不改语义、不回填真实 openid**；新建 customer 用户时该列写派生占位 `wx:<app_id>:<sha256(app_id||':'||openid)>`（长度受 text 无限制约束，唯一性由哈希保证），真实 `(app_id,openid)` 只存绑定表。
- 一个 user 在同一 AppID 下至多一条绑定（`UNIQUE(app_id,user_id)`）；跨 AppID（换小程序/支付 AppID）允许各一条；`unionid` 仅普通索引用于未来同主体多端识别，不做合并依据。

### R3.8.2 登录端点与流程

- 端点：`POST /api/v1/auth/mini/login`（生产由现状 403 改为可用；非生产保留现有手机号直登调试路由但**两条路径不互相回退**）。
- 请求：`{ "code": "<wx.login code>" }`（**只收 code**；不接受 `phone`/`encryptedData` 作为登录分派依据；code 在 POST body，不入 query/path/日志）。
- 服务端流程：
  1. 分布式限频（IP + 全局，复用 `rate_limit_counters`；默认同 IP 30 次/分、同 code 提交串行去重）；
  2. 从 active 小程序快照取 app_id/app_secret，调 `GET https://api.weixin.qq.com/sns/jscode2session?appid=&secret=&js_code=<code>&grant_type=authorization_code`（微信协议为 GET；错误处理 `without_url()`，B-05）；
  3. 得 `{openid, unionid?, session_key}`；`session_key` 仅在本次请求内存中用于必要解密，**默认不落库**（如未来需要解密手机号/运动数据等，单独评审加密落库且 AAD=`(app_id,openid)`）；不返回给小程序；
  4. 绑定事务（UPSERT + 并发保护）：
     - `(app_id,openid)` 已存在 → 更新 `last_login_at`，对其 `user_id` 建立 **customer 主体**会话（即使该 user 记录关联 courier/salesperson 身份，本端点也不签发员工身份/`sales.edit`；员工小程序能力走 R9 待定的独立绑定确认流程）；
     - 不存在 → 新建 `users`（openid 派生占位、phone 为空）+ `customers`（按现有 customer 创建约束）+ 绑定行；并发同 openid 由 PK 冲突捕获后重查，不向客户端 500；
  5. 签发与会话现有机制一致的 bearer token（仅存 hash），响应复用现有 mini login 成功信封；审计 `auth.mini_login`（仅 app_id 前缀/绑定 id/结果，openid 哈希脱敏）。
- 失败：code 无效/过期/复用 → 统一 `401/422 AUTH_MINI_CODE_INVALID`（固定文案「微信登录凭证无效或已过期，请重新登录」），不回微信 `errmsg` 原文；**禁止在 code2Session 失败时回退手机号直登**（B-14 核心后门）；生产环境无有效 code 仅传 phone 调该端点仍 403。

### R3.8.3 手机号与角色红线

- 不得按请求体 `phone` 匹配/复用 `users` 后直接绑定 openid（防「知道手机号接管账号」）；不得复用 `mini_login.rs` 现有 courier→salesperson→customer 分派。
- 手机号绑定的唯一合法来源：微信 `getPhoneNumber` 服务端换号（需小程序按钮 + 接口权限）或已验证短信验证码；本窗口**默认不交付**手机号绑定 UI（R9 默认项），即新用户首登为无手机号 customer；后续补手机号时若该手机号已属于业务员/配送员账号，**不自动合并身份**，走人工/员工绑定确认专项。
- 业务员/配送员继续使用现有后台/非生产调试登录；其在小程序端的员工功能（邀请等）当前由既有业务员会话体系承担，V4-A 不改变其授权来源。

### R3.8.4 payer.openid 链路（三处必改）

1. `PrepayRequest`（`crates/core` 端口层）新增 `payer_openid: String`（或 `payer: { openid }` 结构化）；
2. 下单工作流：按订单/支付的 **effective AppID**（支付快照 `effective_appid`，即 `wechat_pay_app_id` 覆盖值或小程序 app_id）与当前 `user_id` 查 `wechat_user_bindings`；命中取 openid，未命中 → **422 `PAYMENT_OPENID_NOT_BOUND`**（引导重新微信登录/使用对应小程序），不得继续构造无 payer 单；
3. `WechatGateway::prepay` 请求体增加 `"payer": {"openid": ...}`（当前 body 仅 appid/mchid/description/out_trade_no/notify_url/amount，必须改）；openid 归属与 effective AppID 匹配由唯一约束 `(app_id,user_id)` 保证。
- 报告/日志中 openid 一律哈希（如 `oid_<sha256 前 12 位>`），不打印真实 openid（EVID-12 抓包脱敏断言字段存在与归属）。

### R3.8.5 V4-A 能力位与生产支付硬门禁（L2）

- 后端定义并通过 `GET /api/v1/admin/settings/integrations/capabilities`（及各 GET 状态响应内 `capabilities`）下发：
  - `wechat_login_v4a_ready`：本包最终构建中 = 迁移 0034 已应用 + `/auth/mini/login` code2Session 链路已部署 + 绑定表可读写（启动自检/迁移版本判定，不依赖外网）；
  - `payer_openid_provider`：PrepayRequest/工作流/网关三处改造在构建中就绪；
  - `platform_multi_key`、`apiv3_previous_window`：本包数据模型与验签/解密路径就绪（恒 true 于最终构建）。
- **硬门禁**：发布支付配置且 `online_pay_enabled=true`（生产）时，用例层在同一校验事务链断言 `wechat_login_v4a_ready && payer_openid_provider` 且当前小程序 AppID/Secret 草稿或 active 已配置并通过本地校验；不满足 → `422 PAYMENT_CAPABILITY_NOT_READY`（或 409，契约二选一，默认 422 + details.capability），**DB 开关保持 false**，审计 `settings.payment.gate_blocked{reason}`。该裁决在后端，状态卡文案仅为展示；前端绕过无效（EVID-12①）。
- 非生产环境允许在 V4-A 未就绪时用 mock/local 通道联调，但 `APP_ENV=production` 不提供绕过开关（env 熔断 `PAYMENT_GATEWAY=disabled` 是止血不是绕过门禁）。
- V4-A 合入前的中间构建（M1–M3 批次）能力位为 false，生产开支付继续被拒；最终交付窗口以 M4 完成、EVID-12 全绿为验收条件。

### R3.8.6 AppID 命名空间变更风险（本包内即生效）

- `app_id`/`wechat_pay_app_id` 变更走 B-01 强认证 + 发布状态机 + 弹窗逐项明示：openid 按 AppID 隔离、旧绑定与旧 `payer.openid` 不可用于新 AppID、用户需在新小程序重新登录；支付 AppID 变更还受 R-PAY-7 阻塞规则与商户平台绑定人工确认约束（B-14）。

---

# R4. 接口假设（替换 v1 §7；OpenAPI 以本包契约修订为准）

> 约定：基址 `/api/v1`；管理端仅 `Authorization: Bearer <admin token>`（无 CSRF 头要求，B-02）；写请求带 `Idempotency-Key`（UUID，8–128 字符）与 `expected_version`；强认证请求顶层 `current_password` 与 `values` 平级，**不进 `values`、不进 request_hash**。错误信封沿用 `{error:{code,message,details?}}`，状态码以现码映射为准（回调 401 为 `AUTH_REQUIRED`）。下列为契约假设，后端落地时路径命名可与现有路由风格对齐，但方法、鉴权、载荷语义不得弱化。

## R4.1 端点清单（E1–E15）

| 编号 | 方法与路径 | 权限/鉴权 | 说明（替代关系） |
| --- | --- | --- | --- |
| E1 | `GET /admin/settings/integrations/state?group=all\|payment\|miniprogram\|sun_code` | `settings.manage` | 替换 v1 E1：聚合 active/draft/meta/runtime/capabilities/latest_check；秘密仅 `configured/masked/fingerprint?` |
| E2-D | `PUT /admin/settings/shop/draft` | 按变更字段集：含敏感闭集→`settings.credentials.manage`+密码；仅非密→`settings.manage`+confirm | 替换 v1 E2「直接保存」：**只存草稿不激活**；body 见 R4.2；CAS |
| E2-P | `POST /admin/settings/shop/publish` | `settings.credentials.manage` + confirm + 密码 + 幂等 | 发布指定 group 的 draft_revision；支付组过 R-PAY-1～8 门禁；返回新 active_revision 与 reload_state |
| E2-X | `POST /admin/settings/shop/discard` | `settings.credentials.manage` + 密码 + 幂等 | 丢弃指定 group 草稿与 `draft:*` 秘密行 |
| E2-R | `POST /admin/settings/shop/rollback`（可选，默认不做密文回滚） | 同上 | 仅非密字段可从 `settings_revisions` 重新生成草稿再走发布；不恢复秘密明文（R3.2.2-5） |
| E-IMP | `POST /admin/settings/wechat-pay/import-env` | `settings.credentials.manage` + confirm + 密码 + 幂等 | 读进程 env → **同校验链**生成支付草稿（不直接激活）；响应逐字段 imported/skipped/errors，不含秘密值 |
| E4 | `POST /admin/settings/wechat-pay/test` | `settings.credentials.manage`（C5 可降 `settings.manage`，默认同码）+ 独立限频 | body `{target:"draft"|"active", checks?:["c1","c2","c3","c4","c5"]}`；200 报告 |
| E5 | `POST /admin/settings/miniprogram/test` | `settings.credentials.manage`（P-SUN 出码涉凭据）+ 独立限频 | checks 含 `c1`/`sun_code_preview`；预览 scene 固定 probe |
| E6 | `POST /admin/settings/runtime/reload` | `settings.credentials.manage` + 幂等 | 强制本实例从 DB 重读并 swap；返回 revision/reload_state |
| E7 | `GET /admin/settings/integrations/capabilities` | `settings.manage` | 返回 R3.8.5 能力位（亦可并入 E1） |
| E8 | `GET /admin/audit-logs` / `GET /admin/audit-logs/{id}` | `audit.view` | 既有端点不变；DTO 白名单后响应字段收窄（R3.6.3）；无导出端点 |
| E9 | `POST /invites/scene-resolve` | 客户公开/可选会话（同现有 resolve 路由层级）+ 分布式限频 | body `{scene_key}`；返回与现有 InviteResolution 同构；替代错误路径 `/sales/invites/{token}/resolve` |
| E10 | `GET /sales/invites/{invite_id}/sun-code` | 业务员会话 + 归属校验 | **invite_id 为数字主键**；返回 `image/png` 二进制或 409 JSON 不可用；弃用 v1 token-in-path |
| E11 | `POST /auth/mini/login` | 公开 + 限频 | V4-A：body `{code}`；返回现有 mini 登录成功信封（customer 会话） |
| E12 | `GET /health/ready`、`/metrics` | 现状（匿名/内网） | ready 规则不变（B-09-3）；metrics 增回调失败/解密回退/刷新单飞计数 |
| E13 | 现有 `POST /invites/{token}/resolve` | 不变 | 保留兼容分享卡片/旧小程序版本；与 E9 共用工作流 |
| E14 | 现有 `POST /payments/{no}/sync` | 客户会话 + 新增 per-payment 冷却/按用户限流 | B-09-5；错误码 `RATE_LIMITED` + Retry-After |
| E15 | 回调 `POST /callbacks/wechatpay/order`、`/refund` | 微信签名（无 Bearer） | 协议状态码按 B-04-4；canonical URL 精确匹配 |

> 太阳码配置的 GET/PUT 复用 E1/E2-D（`group=sun_code`），不新增并行端点；v1 E3/E11 合并到此模型。

## R4.2 核心 schema 假设

```yaml
DraftEnvelope:
  group: payment | miniprogram | sun_code
  expected_version: integer          # shop_settings.version
  expected_draft_revision: integer?   # 并发编辑草稿时
  confirm: boolean                   # 敏感闭集必须 true
  current_password: string?          # 顶层；敏感闭集必填；不入 request_hash/审计
  values:
    # ---- miniprogram ----
    miniprogram_app_id?: string
    app_secret?: string              # 只写；clear 用 app_secret_clear: true（与值互斥）
    app_secret_clear?: boolean
    # ---- payment（非密 + 只写秘密混合）----
    online_pay_enabled?: boolean
    wechat_mch_id?: string
    wechat_pay_app_id?: string
    wechat_mch_serial_no?: string
    notify_url?: string              # 必须 canonical order
    refund_notify_url?: string       # 必须 canonical refund
    wechatpay_api_v3_key?: string
    wechatpay_api_v3_key_previous?: string
    wechatpay_api_v3_key_previous_clear?: boolean
    previous_window_hours?: integer  # 1..24，默认 24
    wechatpay_mch_private_key_pem?: string
    wechatpay_mch_private_key_clear?: boolean
    platform_keys?:                  # 全量集合；发布整体替换
      - key_id: string               # ^PUB_KEY_ID_[A-Za-z0-9]+$
        public_key_pem: string       # 仅 SPKI，RSA>=2048
        status: pending | active | retired
        not_before?: string(ts)
        retired_after?: string(ts)
    # ---- sun_code（非密）----
    sun_code_enabled?: boolean
    sun_code_env_version?: release | trial | develop
    sun_code_width?: integer
    sun_code_auto_color?: boolean
    sun_code_line_color?: string
    sun_code_is_hyaline?: boolean
    sun_code_page_mapping?: { home: string, product: string, page: string }
  attestations?: [external_checklist | trial_warning | appid_namespace | merchant_switch]

PublishRequest:
  group: payment | miniprogram | sun_code
  draft_revision: integer
  expected_version: integer
  confirm: true
  current_password: string
  attestations?: string[]
# 响应 200：{group, active_revision, version, source_mode, reload_state: applied|pending|failed, capabilities}

ConnectivityReport:
  checked_at: string
  target: draft | active
  overall: pass | fail | partial | reference_only
  checks:
    - code: c1 | c2 | c3 | c4 | c5 | sun_code_preview
      status: pass | fail | skipped | reference
      message_human: string          # 固定中文模板，不含原始上游串
      reason_code?: string           # 闭集，见 R3.5
      channel_code?: string          # 如 40001 / SIGN_ERROR（白名单）
      request_id?: string
      elapsed_ms: integer
      evidentiary_value?: proof | reference_only

Capabilities:
  wechat_login_v4a_ready: boolean
  payer_openid_provider: boolean
  platform_multi_key: boolean
  apiv3_previous_window: boolean

SceneResolveRequest: { scene_key: string }
# 200 与 InviteResolution 同构：{invite_id, share_target, share_ref?, salesperson?, resolved_at}
# 404 INVITE_NOT_FOUND / 410 INVITE_DISABLED_OR_EXPIRED / 429 RATE_LIMITED

MiniLoginRequest: { code: string }
# 200：现有登录信封（token + customer 主体）；401/422 AUTH_MINI_CODE_INVALID；429 RATE_LIMITED
```

错误码增补（契约枚举）：`SETTINGS_CREDENTIAL_PERMISSION_REQUIRED(403)`、`PASSWORD_REQUIRED/PASSWORD_INCORRECT(422)`、`RATE_LIMITED(429)`、`CONFIG_VERSION_CONFLICT(409)`、`DRAFT_REVISION_CONFLICT(409)`、`PAYMENT_CONFIG_INCOMPLETE(422)`、`PAYMENT_CAPABILITY_NOT_READY(422)`、`PAYMENT_MERCHANT_SWITCH_BLOCKED(409)`、`PAYMENT_OPENID_NOT_BOUND(422)`、`CALLBACK_URL_NOT_CANONICAL(422)`、`IDEMPOTENCY_KEY_REUSED(409)`、`AUTH_MINI_CODE_INVALID(401/422)`、`INVITE_SCENE_INVALID(400/404)`、`SUN_CODE_UNAVAILABLE(409)`、`SSRF_BLOCKED(422)`。

## R4.3 与现有 OpenAPI 的兼容性修订点

1. `/admin/settings/shop` 旧 PUT 在本包改为 draft 语义（或保留路径但内部落草稿，响应新增 `draft_revision` 且不触发热更新）；契约版本升级并在变更说明标注 breaking：旧版后台「保存即生效」失效，必须接发布按钮；后端对缺少 `Idempotency-Key`/`expected_version` 的写请求按 400 拒绝（灰度期可对非密字段保留一个版本的宽松，但**敏感闭集无例外**，默认直接严格）。
2. `securitySchemes` 修正为 httpBearer；删除运行时不存在的 CSRF 要求（B-02）。
3. 审计 DTO schema 改为 R3.6.3 白名单结构，`before_data/after_data` 不再是自由 object。
4. E10 路径参数类型由 token 字符串改 integer `invite_id`；旧 `/sales/invites/{token}/sun-code` 不保留（未上线、无外部调用方；若已发体验版，保留一个版本的只读重定向到按 token 查 id 后 302 到新路径，但 302 不得携带 Authorization 到外域——默认不保留，R9 确认）。
5. 新增 `/invites/scene-resolve` 与 `/auth/mini/login` 生产可用声明；`/auth/mini/login` 旧契约的 403「生产禁用」描述删除。

---

# R5. 迁移与回滚规划（编号从 0031 起；main 当前 0030）

> 规则（D14 已定）：开工前 `git fetch origin main` rebase；若主干已合入 0031+，本包编号整体顺延为 `max(origin/main 最新)+1…`，**不占用、不改写他人迁移**；每个迁移配 `migrations/verify/00NN_*_assert.sql` 与 `00NN_*_upgrade_assert.sql`（沿用 0021–0030 双文件惯例），同步 `crates/adapters/src/migrate.rs EXPECTED_SCHEMA_VERSION` 与 `migrations/verify/` 清单。所有迁移只增不缩、单事务 `BEGIN/COMMIT`、显式 GRANT/REVOKE（对抗 `ALTER DEFAULT PRIVILEGES` 与 0001/0025 默认授权扩散）。

## R5.1 `0031_config_credentials_hardening.sql`（秘密闭集 + 角色收口 + 权限种子检查）

内容：
1. 扩 `app_secrets.name` CHECK（现约束自动名 `app_secrets_name_check`，需先 `ALTER TABLE app_secrets DROP CONSTRAINT app_secrets_name_check` 再重建同名约束；实施前用 `\d+ app_secrets` 核对实际约束名）。新闭集：原 4 名 + `wechatpay_mch_private_key`、`wechatpay_api_v3_key_previous`、`draft:miniprogram:app_secret`、`draft:payment:api_v3_key`、`draft:payment:api_v3_key_previous`、`draft:payment:mch_private_key`（草稿名采用固定枚举而非前缀正则，保持闭集审计；如草稿秘密种类扩展需再走迁移）。
2. 角色：`REVOKE SELECT ON app_secrets FROM b2b_ro`（撤销 0025 的显式授权）；新建 `app_secrets_meta` 视图（`SELECT name, key_version, updated_at FROM app_secrets`，视图属主为迁移执行角色）并 `GRANT SELECT ON app_secrets_meta TO b2b_ro`（仅元数据，无 cipher/nonce）。
3. 权限：**不**向 `permission_codes`/角色表插入 `settings.credentials.manage` 的任何授予；若权限码以代码常量下发（现状），迁移仅加注释说明；verify 断言不存在含该码的角色授权行（若存在权限目录表则断言无新行）。
4. 审计动作枚举（若 `audit_logs.action` 有 CHECK）扩展 R3.6.3 新动作；无 CHECK 则仅注释。
5. verify：CHECK 约束定义含新名；`b2b_ro` 对 `app_secrets` 无 SELECT（`has_table_privilege(...,'SELECT')=false`）、对 meta 视图有 SELECT；`b2b_app` 列级 UPDATE 仍仅限密文列。

## R5.2 `0032_payment_config_state_keys.sql`（状态机 + 版本 CAS + 公钥集合 + revision + 支付留痕）

内容：
1. `shop_settings` 增 `version bigint NOT NULL DEFAULT 1`（CAS）、`draft_revision bigint NOT NULL DEFAULT 0`、`active_revision bigint NOT NULL DEFAULT 0`；`online_pay_enabled` 语义保持「active 发布值」。
2. 新表 `payment_config_meta`（单行 `id smallint PRIMARY KEY DEFAULT 1 CHECK (id=1)`）：`source_mode text NOT NULL DEFAULT 'env' CHECK(source_mode IN ('env','db'))`、`env_fused_disabled boolean NOT NULL DEFAULT false`（由发布/快照维护的最近观测，不替代 env 实时熔断）、`active_revision bigint NOT NULL DEFAULT 0`、`draft_revision bigint NOT NULL DEFAULT 0`、`apiv3_previous_expires_at timestamptz`、`activated_at/activated_by bigint REFERENCES users(id)`、`updated_at`。
3. 通用草稿/历史：
   - `settings_drafts(group text PK CHECK(group IN ('payment','miniprogram','sun_code')), revision bigint NOT NULL, payload jsonb NOT NULL DEFAULT '{}', expected_version bigint NOT NULL, updated_by bigint REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now())`；
   - `settings_revisions(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, group text NOT NULL, revision bigint NOT NULL, payload jsonb NOT NULL, change_fields text[] NOT NULL DEFAULT '{}', source_mode text, published_by bigint REFERENCES users(id), published_at timestamptz NOT NULL DEFAULT now(), UNIQUE(group, revision))`；仅 `SELECT/INSERT` 授 `b2b_app`，显式 `REVOKE UPDATE,DELETE`。
   - 数据搬迁：把 0025 以来直接落库的 `shop_settings` 支付/小程序非密值组装为 `group='payment'/'miniprogram'` 的 revision 1（`payload` 仅非密字段；秘密仍在 `app_secrets`，不复制），`payment_config_meta.active_revision=1` 但 **`source_mode` 保持 `'env'`**（历史行不触发 DB 优先，B-09）；`miniprogram` 组无 env 装配概念，其 `source_mode` 不适用，小程序 active revision 直接生效于后台读取（运行时小程序凭据来源规则：DB 有 active 小程序配置即以 DB 为准，因为本就无 env 小程序秘密装配；在规格与代码中明确区分：**env/db 状态机仅约束支付网关装配**，避免再次「有行即切换」误伤小程序）。
4. 公钥集合表 `wechat_platform_keys`：`key_id text PRIMARY KEY`、`public_key_pem text NOT NULL`、`fingerprint_sha256 text NOT NULL`、`key_size integer NOT NULL CHECK(key_size>=2048)`、`status text NOT NULL DEFAULT 'active' CHECK(status IN ('pending','active','retired'))`、`not_before timestamptz NOT NULL DEFAULT now()`、`retired_after timestamptz`、`created_by bigint REFERENCES users(id)`、`created_at/updated_at`；授权：`b2b_app` SELECT/INSERT + 列级 UPDATE(`status`,`retired_after`,`updated_at`)，`REVOKE DELETE` 与不可变列 UPDATE；`b2b_ro` 默认收回（公钥非密但按最小授权，如排障需要可另行 GRANT SELECT，默认不给）。
5. `payments` 增 `config_revision bigint`（可空，REFERENCES `settings_revisions(id)` 不建强 FK 也可；默认不建 FK 以兼容清理）；不新增 mchid/appid 列（首版禁换商户，B-09）。
6. 回调失败指标不落表（Prometheus）；如需审计计数沿用 `audit_logs`。
7. verify：默认 source_mode='env'；version 列存在且旧行 version=1；revision 搬迁行数；公钥表权限；payments 新列。

## R5.3 `0033_sun_code_scene_cache.sql`（scene_key + 太阳码缓存 + token 缓存）

内容：
1. `ALTER TABLE salesperson_invites ADD COLUMN scene_key text`；回填 `lower(replace(replace(encode(gen_random_bytes(16),'base64'),'+','-'),'/','_'),'=','')`（22 字符 base64url；校验长度 22 与字符集）；`ALTER ... ALTER COLUMN scene_key SET NOT NULL`；`CREATE UNIQUE INDEX ix_salesperson_invites_scene_key ON salesperson_invites(scene_key)`。
2. `wx_sun_code_cache`：`cache_key char(64) PRIMARY KEY`、`app_id text NOT NULL`、`scene_key_hash char(64)`（只存哈希，不存明文）、`params_hash char(64) NOT NULL`、`image_bytea bytea`（负缓存为空，CHECK：ready 时非空）、`content_type text NOT NULL DEFAULT 'image/png'`、`status text NOT NULL CHECK(status IN ('ready','negative'))`、`negative_reason text`、`expires_at timestamptz NOT NULL`、`created_at timestamptz NOT NULL DEFAULT now()`；`CREATE INDEX ix_wx_sun_code_cache_expiry ON wx_sun_code_cache(expires_at)`；授权 `b2b_app` SELECT/INSERT/UPDATE/DELETE（一次性缓存表允许清理），`REVOKE ALL FROM b2b_ro`。
3. `wx_token_cache`：`app_id text PRIMARY KEY`、`secret_fingerprint_sha256 char(64) NOT NULL`、`cipher_text bytea NOT NULL`、`nonce bytea NOT NULL`、`key_version smallint NOT NULL`、`expires_at timestamptz NOT NULL`、`updated_at timestamptz NOT NULL DEFAULT now()`；授权 `b2b_app` SELECT/INSERT/UPDATE/DELETE，`REVOKE ALL FROM b2b_ro`。
4. verify：scene_key 回填无 NULL/无重复、长度 22；缓存表不含 scene 明文字段（查 `information_schema.columns`）；b2b_ro 无权。

## R5.4 `0034_wechat_user_bindings.sql`（V4-A）

- 按 R3.8.1 建表 + 索引 + 授权（`b2b_app` SELECT/INSERT/UPDATE(last_login_at,unionid)；`REVOKE ALL FROM b2b_ro`；显式覆盖默认特权）。
- 不修改 `users.openid`；verify 断言无数据迁移、`users` 表结构未变、PK/UNIQUE 约束存在、`b2b_ro` 无 SELECT。
- 同步 `EXPECTED_SCHEMA_VERSION = 34`（若 rebase 顺延则为实际末号）与 `migrations/verify/0031..0034_*_assert.sql`、`*_upgrade_assert.sql`。

## R5.5 回滚与 PITR（与 R3.6.4 配套的可执行步骤摘要）

- **向前修复优先**：迁移只增不缩，应用/迁移回滚不提供 down SQL；错误迁移用新迁移修正。
- **应用回退**：保留 0031–0034 新表列对旧代码无害；顺序：①后台停止新草稿/发布写入（维护公告或网关层仅放行 GET）；②回退应用镜像到上一版本；③注意旧版本不识别 `source_mode=db` 与草稿表——若已发布 db 支付配置，回退前先在新版本「回退到 env 来源」或保持新版本运行，避免旧代码装配歧义；④`b2b_ro` 旧报表若依赖 `app_secrets` 读，改用 `app_secrets_meta` 或走变更单临时授权（密文表 SELECT 不默认恢复）。
- **PITR**：恢复到 0030 之前时点会丢新表，恢复后必须重新前向应用 0031–0034；恢复后按 R3.6.4 runbook 重录/轮换全部凭据并做 C1/C2/C3 + 签名向量/小额验证；主密钥环不在 DB 备份内，需从分离保管处取回且版本覆盖密文所需全部 `key_version`（含备份时点的旧版本）。
- **密钥轮换回滚**：APIv3/公钥双挂窗口内可直接用旧值/旧 key 维持验签解密；窗口过期后旧 APIv3 密文行删除，回滚只能重新录入或 PITR；私钥轮换出现问题时在同状态机发布旧私钥草稿（需重新录入旧 PEM，系统不保存明文历史），或用 `APP_SECRETS_OLD_KEYS` 中的旧主密钥处理密文版本问题（与微信侧证书回退是两件事：微信侧商户证书/公钥也需在微信后台配合回退）。

---

# R6. 验收用例（增量/修订）与证据清单

> v1 §8 中未在下表标注「重写/废止」的用例继续执行；所有用例按团队规范记录：需求编号、身份、前置数据、操作、预期、实际、版本（commit/镜像/小程序版本）、环境、脱敏截图；浏览器 1366/1920、小程序真机（iOS+Android 各一）、预发与线上证据分目录归档到 `docs/walkthrough/` 既有风格。

## R6.1 v1 旧用例处置

| 旧用例 | 处置 | v2 替代/修订要点 |
| --- | --- | --- |
| AC-MP-01 读取掩码 | 保留 | GET 走 E1 聚合状态；断言仍成立 |
| AC-MP-02 保存 AppID/AppSecret | **修订** | 「保存」改为 `PUT /draft`：DB 仅写 `settings_drafts`/`draft:*` 秘密，active 运行时不变；发布后才有 `secret.updated` active 审计 |
| AC-MP-03 校验拦截 | 保留+加严 | 增 AppID 小写 hex、AppSecret 含空白 422 不 trim、加密 PEM/RSA<2048 拒绝 |
| AC-MP-04 二次确认/重放 | **重写** | 见 AC-IDEM-01/02、AC-DRAFT-01；重放必须带有效密码；删除「无条件 200 重放」 |
| AC-MP-05 无权限 | 修订 | 拆 `settings.manage` 与 `settings.credentials.manage` 两账号矩阵（AC-PERM-01） |
| AC-MP-06 空态 | 保留 | 状态卡区分 draft 未发布/active 未配置 |
| AC-PAY-01 格式校验 | **加严** | 增 R3.4 全部规则（canonical URL、APIv3 字节、公钥仅 SPKI、私钥加密拒绝、RSA 位数） |
| AC-PAY-02 完整性门禁 | 修订 | 门禁时点从「保存」移到「发布且开启」；草稿允许不完整；增 V4-A 门禁（AC-V4A-06） |
| AC-PAY-03 密码确认 | **重写** | NB-01：前 10 次 422、第 11 次 429；空密码计数；锁定态不刷审计 |
| AC-PAY-04 只写不回显 | 保留 | 公钥 PEM 默认也不回正文（R3.4.3） |
| AC-PAY-05 清除互斥/联动 | **锁定为自动停用** | 清除被依赖秘密的发布事务自动 `online_pay_enabled=false`，审计 before/after 完整（R-PAY-3） |
| AC-PAY-06 回调 SSRF | **重写** | 拆保存期校验与探测期加固（AC-SSRF-01～05）；canonical 精确匹配 |
| AC-PAY-07 审计脱敏 | **重写** | 按白名单 DTO 断言；mch_id/notify_url 不再强制掩码（非秘密，可按实施视图展示）；无导出 CSV |
| AC-SEC-01 加密/主密钥 | 修订 | readiness 不全量解密；坏版本字段 `configured:true,masked:null` 且未触碰字段可写（NB-03）；rewrap 证据 AC-REWRAP-01 |
| AC-SEC-02 永不回显 | 保留+扩面 | 扫描面加 `idempotency_keys.request_hash`、`Debug` 输出、`wx_token_cache`、`wechat_user_bindings`、回调指标标签 |
| AC-SEC-03 递归脱敏/导出 | **修订** | 删除导出 CSV 断言；新增 `apiv3key/signature` 词根与自由文本模式扫描用例 |
| AC-SEC-04 权限矩阵 | **重写** | AC-PERM-01～04 三对抗账号 + 委派提升尝试 |
| AC-SEC-05 测试接口 | 修订 | 独立限频桶、`target=draft` 不落 active、不接受内联秘密 |
| AC-SEC-06 浏览器侧 | 保留 | 增 CSP/nosniff/HSTS 响应头证据（EVID-02） |
| AC-SEC-07 备份分离 | **加严** | EVID-08：分离保管核查 + rewrap + PITR 演练 runbook 执行记录 |
| AC-CONN-01/02 | 保留+修订 | C1 改 POST stable_token；错误清洗断言 |
| AC-CONN-03 证书/APIv3 | **修订** | 拆 C2/C3/C4；C4 仅格式且恒 `pairing_verified=false`；fixture 真 GCM/对应私钥签名 |
| AC-CONN-04 回调自检 | **重写** | AC-C5-01/02、AC-SSRF-*；删除「401 即 pass」「本地入口」矛盾 |
| AC-CONN-05 不阻塞保存 | 修订 | 外部探测不阻塞**发布**（格式/完整性/V4-A 门禁除外）；C5 永远参考 |
| AC-HOT-01 热生效 | **重写** | 发布才热生效；同 lease 一致性；`notify_url`/payer 随快照；EVID-07 |
| AC-HOT-02 原子性 | 保留+加强 | 旧快照服务、`reload_state=failed`、barrier 交错用例（AC-SNAP-03） |
| AC-HOT-03 多副本 | 修订 | NOTIFY+10–15s 轮询、乱序不回退、60s 收敛；不虚构实例计数 |
| AC-HOT-04 重启提示 | **废止** | D3 已定热更新；仅保留 reload 失败的手动重试 |
| AC-HOT-05 熔断优先 | 保留 | 每次构建快照强制 `PAYMENT_GATEWAY=disabled` |
| AC-SUN-01 参数校验 | 修订 | scene 规则改为 `s=<22>` 白名单；删自定义前缀 |
| AC-SUN-02 生成与缓存 | **重写** | 缓存键含 app_id 与 api_version；二进制 magic 校验；正负缓存分离 |
| AC-SUN-03 token 管理 | 修订 | PG 单飞 + 命名空间 `(app_id,secret指纹)`；无并发刷新后门 |
| AC-SUN-04 失败降级 | **重写** | 41030 不熔断只负缓存；分类表 R3.7.4；不返回假码 |
| AC-SUN-05 鉴权 | **重写** | `GET /sales/invites/{invite_id}/sun-code` 归属校验；arraybuffer 取图 |
| AC-SUN-06 真机 | **重写** | 冷/热启动 scene 解析、share_target 路由、注册归因、干净路由（EVID-11） |
| AC-ENV-01 迁移升级 | **重写** | 0031–0034 + verify + 角色授权 + schema 34；b2b_ro 撤权 |
| AC-ENV-02 env 兼容 | 修订 | 默认 source_mode=env；显式发布才 db；db 失败不回退 |
| AC-ENV-03 生产守卫 | 保留+增 | V4-A 硬门禁、canonical、`/auth/mini/login` 生产可用 |
| AC-REG-01～04 | 保留 | 增支付回调双公钥/APIv3 previous 回归、scene-resolve 回归、契约 check |

## R6.2 新增验收用例（按组）

**权限（AC-PERM）**
- AC-PERM-01：三账号（引导管理员仅持 `admin.identity/admin.permission/settings.manage/audit.view`、纯 `settings.manage` 运营、持 `settings.credentials.manage` 技术负责人）。引导管理员尝试向纯 Staff 组授予新码 → 403 且审计 `access.denied`；运营 PUT 含 `app_secret`/私钥/公钥/`online_pay_enabled` 发布 → 403，PUT 太阳码颜色草稿 → 200；技术负责人全流程 200。
- AC-PERM-02：新码不在 `BOOTSTRAP_GRANTABLE_PERMISSIONS`（代码审查 + 契约下发的 permission_codes 不含隐式可引导标记）；迁移后无任何角色被授予新码（SQL 证据）。
- AC-PERM-03：技术负责人撤销某会话组新码后，该 Bearer 下一次敏感写立即 401/403（`principal_auth_version`），无需等 token 过期；旧 token 重放不返回缓存 200。
- AC-PERM-04：前端无码账号按钮禁用/隐藏、路由守卫拦截、菜单按码渲染；直接调 API 的 403 与前端无关（后端强制证据）。

**认证传输（AC-AUTH）**：AC-AUTH-01 仅 Bearer（无 Cookie/CSRF 头）写请求成功；伪造 `Cookie: pcSession` 无 Bearer → 401。AC-AUTH-02 生产网关 `curl -I` 证据含 HTTPS 跳转/HSTS/CSP/nosniff（EVID-02）。

**SSRF/C5（AC-SSRF/AC-C5）**
- AC-SSRF-01：保存/导入 `notify_url` 为 http、userinfo、`127.0.0.1`、`localhost`、`169.254.169.254`、`10/172.16/192.168`、IPv6 本地/链路本地、`.local/.internal`、尾点域名、带空格控制符 → 422 `CALLBACK_URL_NOT_CANONICAL`/SSRF 细节。
- AC-SSRF-02：探测目标域名 DNS 解析到内网 IP（测试 DNS 桩）→ `ssrf_blocked(resolved_private_ip)`，连接不发出；多 A 记录混入内网同样拒绝；连接钉 IP 防 rebinding（隔离环境演示）。
- AC-SSRF-03：目标返回 302 跳 `http://127.0.0.1/` → 不跟随，`ssrf_blocked(redirect_blocked)`；显式配置代理环境变量时默认 `no_proxy` 不被绕过。
- AC-SSRF-04：响应超 64KB/超时（连接 3s/总 5s）→ `body_too_large/timeout` 且连接中断。
- AC-C5-01：对预发 canonical URL 探测得 401 `AUTH_REQUIRED` → 报告 status=reference、`evidentiary_value=reference_only`，UI 无「已验证」字样；对任意第三方 401 站点同样可达（证明其非归属证明）。
- AC-C5-02：固定平台签名向量 + 原始 body 哈希：测试构建中回调验签器收到的 `raw_body` SHA-256 与发送原文一致；订单缺头 401、退款坏签 400、退款坏 JSON 500 协议断言。

**审计/幂等（AC-AUDIT/AC-IDEM）**
- AC-AUDIT-01：各动作审计 DTO 反序列化符合白名单 schema；注入 PEM 主体、`apiv3Key`、`Wechatpay-Signature`、嵌套 JSON 字符串、`Bearer ` 文本后，审计落库与 GET 详情扫描零命中（除允许的掩码/指纹）。
- AC-AUDIT-02：`audit.view` 非超管账号可见被授权范围；无 `audit.view` → 403；不存在审计导出路由（404 证据）。
- AC-AUDIT-03：日志（应用+tracing+nginx）扫描 64-hex token、`s=<scene_key>`、`secret=`、`Authorization`、PEM 零命中；nginx 使用白名单 log_format（EVID-11）。
- AC-AUDIT-04：审计 reason_code 全在枚举内；无 reqwest/ring/AEAD 原始错误串。
- AC-IDEM-01：同键同参 + 有效密码重放 → 仅一次变更/一条成功审计并返回缓存响应；同键异参 → 409；`current_password` 错误时即使同键也拒绝且不产生第二次配置变更。
- AC-IDEM-02：`idempotency_keys.request_hash` 离线字典断言：含秘密明文的 SHA-256 不匹配；密码不在 hash 材料中；秘密以 `<present>`/HMAC 表达。

**快照/状态机（AC-DRAFT/AC-SNAP/AC-ENV）**
- AC-DRAFT-01：凭据 A active 且在线支付开；保存凭据 B 草稿（含格式非法用例：非法时 422 且无草稿行）→ active 签名/出码仍用 A；DB 仅 `draft:*` 行；测试 draft 报告基于 B 但不发布。
- AC-DRAFT-02：发布 B 需密码+confirm+匹配 `draft_revision/expected_version`；发布后 active=B、revision+1、审计 published；丢弃后 `draft:*` 行删除、active 不变。
- AC-DRAFT-03：旧 `expected_version` 发布/保存 → 409 `CONFIG_VERSION_CONFLICT`，响应回带当前版本；EVID-06 并发矩阵。
- AC-DRAFT-04：env 默认模式下历史 `shop_settings` 行不触发 DB 优先；`PAYMENT_GATEWAY=disabled` 任意 DB 状态下快照 disabled；db 模式注入坏密文 → 保留旧快照/failed，不回退 env/local。
- AC-SNAP-01：env `PAYMENT_NOTIFY_URL=A` 启动，DB 发布 canonical B 后不重启 prepay，mock 微信收到 `notify_url=B`、退款 URL 为 `.../refund`（无 strip_suffix 回退）。
- AC-SNAP-02：支付单落 `config_revision`；`PrepayRequest` 含 `payer.openid` 与快照版本；同一操作 barrier 交错断言不跨 revision（EVID-07）。
- AC-SNAP-03：热切换失败保留旧 Arc；`POST /runtime/reload` 后恢复；期间无半新半旧。
- AC-SNAP-04：双副本 NOTIFY 禁用时 60s 内轮询收敛；乱序旧 revision 不回退。
- AC-SNAP-05：非终态单存在时发布 mchid/支付 AppID 变更 → 409 `PAYMENT_MERCHANT_SWITCH_BLOCKED` 含计数；同商户证书/APIv3/公钥轮换不受限。
- AC-SNAP-06：`/payments/{no}/sync` 同单 10s 内第二次 → 429 `RATE_LIMITED` + Retry-After；不同单不受同冷却影响。

**重加密/备份（AC-REWRAP）**
- AC-REWRAP-01：隔离库构造多 `key_version` 密文 → `rewrap --dry-run` 计数正确 → 正式执行后全部行 `key_version=active`、明文抽样一致、可重跑幂等；未归零前移除旧 key 的操作被 runbook 检查单阻止；EVID-08 含备份分离核查（DB 备份无主密钥）与一次 PITR 演练记录（恢复点、重录清单、C1/C2/C3 验证）。

**公钥双挂/APIv3 窗口（AC-KEYS）**
- AC-KEYS-01：K1/K2 两把测试公钥同时 active；分别用对应测试平台私钥签订单与退款回调，两入口均验通过；`Wechatpay-Serial` 未命中 → 订单 401/退款 400，且资金状态不变。
- AC-KEYS-02：K1 `retired_after` 过后用 K1 签名回调 → 拒绝；窗口内旧签名仍通过；退役操作需强认证+审计。
- AC-KEYS-03：APIv3 轮换后旧 key 进 previous（24h 窗口）：active 解密失败回退 previous 成功并产生 `decrypt_fallback_old_key_hit` 指标；过期后 previous 失效；新回调正常。
- AC-KEYS-04：C4 对证书 PEM/PKCS#1 公钥/RSA-1024/错误 key_id 分别给针对性 422；合法 SPKI 报告 `pairing_verified=false`。

**太阳码（AC-SUN2）**
- AC-SUN2-01：迁移后存量邀请均有唯一 22 字符 scene_key；新邀请同事务生成；码内 scene 正则 `^s=[A-Za-z0-9_-]{22}$` 且总长 ≤32。
- AC-SUN2-02：`POST /invites/scene-resolve` 正常/过期/停用/非法 scene/限频五类响应正确；该端点不接受业务员路径鉴权；与旧 token resolve 行为一致。
- AC-SUN2-03：小程序冷/热启动扫码（iOS+Android 真机）→ scene 解析 → 按 share_target 进入已发布页面 → 归因/注册 → 路由清理；非法 scene 不崩；旧 invite_token 分享链路仍可用（EVID-11）。
- AC-SUN2-04：出码 mock 返回 PNG 字节 → 端到端 `arraybuffer→writeFile→image` 显示；返回 JSON `{errcode:41030}`（HTTP 200）→ 识别错误分支、仅该 key 负缓存 60s、不刷 token、不熔断；`40001` 触发一次刷新重试；`45009/-1/超时` 进全局熔断；垃圾字节与超 2MB 拒绝。
- AC-SUN2-05：缓存键变化矩阵（改 app_id/scene/page/env/宽度/颜色/透明/版本任一 → 新键）；同参数命中缓存（微信调用计数不增）；TTL 清理任务分批删除过期行。
- AC-SUN2-06：`GET /sales/invites/{id}/sun-code` 未登录 401、非归属业务员 403、归属 200 image/png + nosniff + private/no-store；缓存命中也鉴权；客户 token 不能触发 cache-miss。
- AC-SUN2-07：`WxTokenProvider` 多副本并发刷新仅一次外呼（PG 锁证据/外呼计数）；换 AppSecret 后新命名空间取新 token，旧缓存 TTL 自然失效。
- AC-SUN2-08：probe 预览不写 hits/不进正式缓存；太阳码失败时小程序显示占位无假码；管理端 1366/1920 截图。

**V4-A（AC-V4A）**
- AC-V4A-01：生产 `POST /auth/mini/login` 仅传 `{code}`：mock code2Session 返回新 openid → 新建 customer user + 绑定行 + customer 会话；响应无 session_key；DB `users.openid` 为派生占位，真实 openid 仅在绑定表。
- AC-V4A-02：同 openid 第二次登录（含并发同 code 重放）→ 不产生重复 user/绑定（UPSERT），重放 code 失败返回统一 `AUTH_MINI_CODE_INVALID`，不 500。
- AC-V4A-03：请求体额外带 `phone=<业务员手机号>` 不发生员工分派（仍 customer）；code2Session 失败时无手机号直登回退；生产仅 phone 无 code → 403。
- AC-V4A-04：已有 courier/salesperson 身份的 user 经 V4-A 登录不获得 `sales.edit`/员工会话；员工功能授权来源不变。
- AC-V4A-05：code 仅在 POST body；出站 jscode2session 错误与 Debug 输出不含 secret/session_key（EVID-05）；限频第 31 次/分 → 429。
- AC-V4A-06：能力位 false 时（或模拟迁移未应用）生产发布 `online_pay_enabled=true` → 422 `PAYMENT_CAPABILITY_NOT_READY` 且 DB 保持 false、审计 gate_blocked；仅前端隐藏开关可被直接 API 绕过的尝试失败（EVID-12①）。
- AC-V4A-07：下单工作流按 effective AppID 取绑定：未绑定 → 422 `PAYMENT_OPENID_NOT_BOUND` 且无微信 prepay 外呼；已绑定 → prepay body 含 `payer.openid`（mock 抓包断言，EVID-12）；支付 AppID 覆盖为另一 AppID 且无该 AppID 绑定 → 同样拒绝。

## R6.3 证据清单（EVID-01～12，对应评审 §4）

| 证据 | 内容 | 形式 |
| --- | --- | --- |
| EVID-01 | 三对抗账号矩阵、引导分发 403、撤权即时失效、迁移无授予行 | 集成测试 + SQL + 截图 |
| EVID-02 | 生产网关/预发 HTTPS、HSTS、CSP、nosniff 响应头；Bearer-only 契约 | `curl -I` 归档 + OpenAPI diff |
| EVID-03 | SSRF 对抗（DNS 桩/重定向/代理/大 body/超时）测试报告 | 自动化测试日志（隔离环境） |
| EVID-04 | 固定签名向量订单+退款验签、`raw_body` SHA-256 一致性、401/400/500 协议 | 集成测试 + 哈希比对记录 |
| EVID-05 | 秘密不出现在 `Debug`/错误链/`request_hash`/日志；`without_url` 扫描 | 单测 + 字典预言机脚本输出 |
| EVID-06 | CAS 并发（20 写 + 旧版本覆盖）与幂等重放矩阵 | 并发测试报告 + DB 计数 |
| EVID-07 | 草稿/发布 A→B 不重启切换、快照 lease 交错、notify_url/refund/payer、多副本收敛 | 集成测试 + mock 微信抓包 + 双实例日志 |
| EVID-08 | rewrap 演练、备份/主密钥分离核查、PITR runbook 演练 | 运维变更单 + 演练记录 + 截图 |
| EVID-09 | 审计白名单 DTO 与脱敏扫描（含导出端点不存在） | 契约测试 + 审计 JSON 样例 |
| EVID-10 | K1/K2 双公钥订单+退款验签、窗口过期、APIv3 previous 回退与指标 | 集成测试 + 指标截图 |
| EVID-11 | 太阳码全链路：scene_key 迁移、真机冷热启动、arraybuffer、41030/40001/45009 分类、日志零 token 扫描 | 真机录屏/截图 + 日志 grep |
| EVID-12 | V4-A：能力门禁绕过尝试、绑定表/占位 openid、payer 抓包、手机号攻击用例 | 集成测试 + mock 抓包 + DB 样例（脱敏） |

## R6.4 交付验收门槛

1. `cargo test`（含 `b3_settings_credentials` 与新增组）、`contracts/check.mjs`、`admin` vitest/build、小程序 `tsc`/构建与真机用例全绿；迁移在干净库与 0030 升级库各执行一次 verify 通过。
2. EVID-01～12 归档到 `docs/walkthrough/`（或团队指定证据目录），交付简报列明 commit、迁移末号、环境、未验证项（尤其真实 0.01 元联调、微信真实 41030/40164 行为以微信侧为准）。
3. 任何阻断 AC 未过不得宣称「配置中心可生产收款」；C5 与状态卡文案不得出现「回调已验证」。

---

# R7. 交付顺序（后端 → 后台前端 → 小程序 → V4-A；同一交付窗口）

> 顺序为依赖与联调顺序，不是四个独立可裁剪项目：L1 要求整包一次交付，M4 的生产支付硬门禁未解除前，生产在线支付保持关闭。每个批次自带测试与证据，禁止最后集中补测试。

## M1 后端（先行，契约与迁移冻结）

1. 契约先行：OpenAPI 安全方案修正、E1–E15 schema/枚举/错误码、审计白名单 DTO、契约测试骨架。
2. 迁移 0031–0033（0034 随 M4 编写但号段预留）+ verify + `EXPECTED_SCHEMA_VERSION`；角色收口与 `app_secrets_meta`。
3. 权限：`settings.credentials.manage` 常量/敏感集合/委派限制/首授 CLI 或变更脚本说明；密码限频修正（NB-01）。
4. 状态机：`settings_drafts/revisions`、`payment_config_meta`、CAS、草稿秘密 AAD、发布事务、source_mode 与 env 熔断。
5. 运行时：`PaymentRuntimeSnapshot`/`SnapshotHolder`、网关与 Facade 签名改造、canonical URL、回调双公钥选 key、APIv3 previous、`payments.config_revision`、NOTIFY+轮询、reload、sync 限流。
6. 探测与微信客户端：C1（POST stable_token）/C2/C3/C4/C5 加固 client 与报告、`WxTokenProvider` PG 单飞、太阳码二进制客户端与错误分类、`scene-resolve`、取图端点（invite_id）。
7. 审计/日志/指标/rewrap CLI；单元/集成测试与 EVID-01～10 的后端部分。
- **出口标准**：干净库与 0030 升级库迁移通过；后端 AC-PERM/SSRF/AUDIT/IDEM/SNAP/DRAFT/REWRAP/KEYS/SUN2 服务端部分全绿；契约 check 通过。

## M2 后台前端（依赖 M1 契约）

1. `settings.ts` 类型与 E1/E2-D/E2-P/E2-X/E-IMP/E4/E5/E6/E7 对接；草稿/发布/丢弃三段式交互与版本冲突刷新。
2. 权限渲染：两权限码的菜单/路由/按钮/字段禁用（NB-10）；密码确认、幂等、重复提交、加载/空/错/无权限/409 状态。
3. 支付页：状态卡（source_mode/熔断/revision/reload_state/capabilities/外部 checklist 文案）、公钥集合多把编辑与窗口/退役、APIv3 previous 窗口、canonical URL 填充与只读期望提示、C1–C5 报告（C5 参考样式与免责文案）、密钥/PEM 录入与指纹。
4. 小程序页 + 太阳码 Tab：scene 落地映射、试生成、错误分类可读文案（41030 修复锚点）。
5. 1366/1920 截图与 vitest；EVID-02 前端部分、EVID-09/11 截图。
- **出口标准**：AC-PERM-04、AC-DRAFT 前端交互、AC-SUN2-08 截图通过；无密钥进 localStorage/URL。

## M3 小程序（依赖 M1 的 E9/E10 与太阳码接口）

1. scene 解析层（onLaunch/onShow/onLoad、decode、白名单、scene-resolve、路由映射、干净跳转/清理）；保留 invite_token 旧链路。
2. 业务员邀请页 arraybuffer 取图 → 临时文件 → image 渲染、失败占位/重试；probe 识别。
3. 冷/热启动真机矩阵（iOS/Android）、体验版/开发版 `env_version` 联动；EVID-11 真机证据。
- **出口标准**：AC-SUN2-03/04/06 真机通过；不引入相册新权限（默认）。

## M4 V4-A（同窗收口；生产支付门禁解除条件）

1. 迁移 0034 与绑定表授权；`POST /auth/mini/login` code2Session 全链路、UPSERT/并发、限频、错误清洗。
2. 小程序 `wx.login` 接 V4-A 登录（customer 会话）与过期重登；`payer.openid` 三处改造（PrepayRequest/工作流/网关 body）、effective AppID 绑定查询与 422。
3. 能力位与生产硬门禁（R3.8.5）、gate_blocked 审计；EVID-12 全部。
4. 预发 mock/测试商户凭据联调 → 条件允许时 0.01 元真实联调（订单+退款+回调双公钥/APIv3 窗口观察，沿用 V4-B 观察表）；PITR/rewrap 运维演练与 SOP 归档。
- **出口标准**：AC-V4A-01～07 全绿、EVID-12 归档；**此后**才允许生产发布 `online_pay_enabled=true`；真实 0.01 元联调若因商户资质/窗口未完成，交付简报必须列为未验证项，不得宣称真实收款已验证。

---

# R8. D1–D14 决策状态表（更新 v1 §10）

| 编号 | 决策点 | 状态 | v2 最终口径 / 仍待定项的默认值 |
| --- | --- | --- | --- |
| D1 | 权限口径 | **已定**（LEO L3，采纳评审修订） | 新增 `settings.credentials.manage`，入 `PERMISSION_CODES`+`SENSITIVE_PERMISSIONS`，**禁入 `BOOTSTRAP_GRANTABLE_PERMISSIONS`**，迁移不回填；秘密写入统一强认证；首授走带外（R3.1.4） |
| D2 | env/DB 优先级、熔断、导入 | **已定**（按 B-09 修订） | 显式 `source_mode`，迁移默认 env；仅显式导入并发布/发布 DB 草稿才进 db；`PAYMENT_GATEWAY=disabled` 每次构建最高优先；db 失败不自动回退；手动 db→env 回切为高危显式操作（默认保留该运维逃生口） |
| D3 | 生效方式 | **已定** | 热更新：不可变快照 + ArcSwap + 操作 lease + NOTIFY/10–15s 轮询 + 60s 收敛；无「保存后重启」常规路径，仅 reload 失败手动重试 |
| D4 | 支付 AppID 是否独立 | **已定** | 默认复用小程序 AppID，允许覆盖；覆盖给命名空间/绑定警告与人工确认；非终态单阻塞 mchid/支付 AppID 变更（R-PAY-7） |
| D5 | 验签模式与公钥轮换 | **已定**（LEO L5 完整双挂） | 多公钥表（key_id+PEM+生效/退役窗口），订单/退款两处按 `Wechatpay-Serial` 选 key；APIv3 active+previous（默认 24h 窗口，1–24h 可配） |
| D6 | token/码图存储 | **已定** | `wx_token_cache` 密文表（AAD 绑 app_id，PG 单飞）；`wx_sun_code_cache` bytea 正图+负缓存；均显式收权 `b2b_ro` |
| D7 | 连通性测试形态 | **已定**（LEO L4） | 存草稿（不激活）→ 测草稿（服务端已存草稿，不接受内联秘密）→ 显式发布；外部探测全绿不是发布/开启门禁（完整性+canonical+V4-A+人工确认才是）；C5 仅参考 |
| D8 | 私钥/公钥入库 | **已定（附条件）**（LEO L6） | 入库；条件：rewrap 工具、主密钥环与 DB 备份分离、`b2b_ro` 不可读密文、PITR runbook、校验修正、角色最小授权；缺条件则回退只读挂载 |
| D9 | 信息架构 | **已定（默认）** | 增强现有支付/小程序两页 + 页首状态卡，不新建一级总览页；若实施中确认需要统一入口，另走设计变更，不阻塞本包 |
| D10 | 多环境策略 | **仍待定（给默认）** | 默认：生产强制独立 DB/商户号/小程序 AppID 与独立 `PUBLIC_BASE_URL`，不与测试共用；待运维确认现有环境套数与域名清单（R9-P10）；共用商户号的回调分流本包不做 |
| D11 | 太阳码默认值与 scene 方案 | **部分已定/部分待定** | 已定：`scene_key` 短键 + `s=` 前缀 + 端侧解析重写（L7）；默认：TTL 30 天、宽度 430、黑码不透明、`release`（非生产 `trial`）、落地按 `share_target` 映射；待定：TTL 是否按运营要求调整、是否开放高级参数（默认不开放）、是否新增保存相册（默认不做） |
| D12 | V4-A 排期 | **已定**（LEO L2） | 同窗口交付 code2Session+绑定表+payer；生产开在线支付后端硬门禁校验能力就绪；0.01 元真实联调仍需外部窗口 |
| D13 | 双人复核/审计外发 | **仍待定（给默认）** | 默认：单人密码 + 全量审计 + 指标/告警（含回调失败、解密回退、熔断），**不做**双人审批与 SIEM 外发端点；若 LEO/合规要求，另立专项（审计导出/外发需独立权限与 DTO 评审） |
| D14 | 迁移编号协调 | **已定** | 从 0031 起顺序 0031–0034；开工 rebase `origin/main`，若主干已占 0031+ 则整体顺延并同步 `EXPECTED_SCHEMA_VERSION` 与 verify；不与他人迁移合并 |

---

# R9. 仍需 LEO/实施拍板项（均给默认值，不阻塞按默认开工）

- **P1 首授身份**：首个 `settings.credentials.manage` 持有者具体为谁（客户技术负责人 or 实施负责人）。默认：带外 CLI/变更 SQL 授予实施负责人专用 Staff 组，验收后按严格子集改授（R3.1.4）。
- **P2 员工微信登录**：业务员/配送员是否需要在本窗口用微信登录小程序员工端。默认：不做；V4-A 仅 customer 主体，员工继续现有会话体系（R3.8.3）。
- **P3 新用户手机号策略**：首登无手机号 customer，是否在本窗口交付 `getPhoneNumber` 绑定。默认：不交付，不自动合并既有员工账号（R3.8.3）。
- **P4 APIv3 previous 窗口时长**：默认 24h（可配置 1–24h），到期清旧 key。
- **P5 公钥退役窗口**：默认不自动退役，`retired_after` 由运营按微信重投观察（建议 ≥24h）设置；到期仅停用验签选择并保留行。
- **P6 太阳码高级参数与 TTL**：默认前缀/缓存 TTL/限频阈值不对运营开放（TTL 固定 30 天，限频用后端默认值）；颜色/宽度/版本/落地映射可改。
- **P7 相册保存能力**：默认不新增「保存到相册」，避免新增微信隐私声明；仅页内展示与海报 canvas（如已有）。
- **P8 审计导出/SIEM/双人复核（D13）**：默认不做；审计仅后台列表/详情 + 指标告警。
- **P9 `audit.view` 边界**：默认维持「被授权 Staff 即可」（非超管专属）；若要求 S18 仅超管可见，需追加收紧用例与委派约束。
- **P10 环境清单与部署责任**：待运维给出生产/预发/测试套数、`PUBLIC_BASE_URL` 域名、TLS/CSP 由外部网关还是仓库 nginx 承担、出口 IP（`40164` 白名单）、`PAYMENT_GATEWAY` 现状；默认生产独立商户号/AppID、外部网关终止 TLS 并下发安全头（EVID-02）。
- **P11 真实联调窗口**：测试/正式商户号、小程序 AppID/Secret、0.01 元联调时间与微信支付公钥/证书获取由客户提供；未完成前交付简报保留「真实收款未验证」。
- **P12 旧太阳码路径兼容**：E10 旧 token-in-path 端点默认不保留重定向（功能未上线）；若已有体验版外发，保留一个版本的鉴权内重定向（不带 Authorization 跨域），需确认。
- **P13 多副本实例视图**：默认不新增实例心跳表，状态卡给本实例 revision + 60s 收敛文案；若要 x/y 实例计数需加心跳表（小增量，可在 M1 决定）。

---

# R10. 文末对照表：评审条目 → v2 章节

## R10.1 阻断项 B-01 ～ B-14

| 评审条目 | 一句话结论 | v2 章节 | 主要 AC/证据 |
| --- | --- | --- | --- |
| B-01 权限可被引导分发 + 密码口径矛盾 | 采纳修订版 D1：新权限码禁入引导集，敏感写统一强认证，迁移不回填，首授带外 | R1-B01、R3.1、R4.1(E2/E2-P/E-IMP/E4/E6)、R5.1 | AC-PERM-01～04、EVID-01 |
| B-02 Bearer/Cookie/CSRF 前提错误 | 更正为 Bearer-only，修契约，补 HTTPS/CSP/nosniff 部署证据 | R1-B02、R3.1.3、R3.6.5、R4.3 | AC-AUTH-01/02、EVID-02 |
| B-03 C5 SSRF 绕过 | 采纳：DNS 全记录校验+钉 IP+禁重定向+https-only/no-proxy+限时限长 | R1-B03、R3.5-C5 | AC-SSRF-01～04、EVID-03 |
| B-04 401 证明力/状态码/canonical | 采纳：PUBLIC_BASE_URL canonical、C5 降级参考、订单 401/退款 400/坏 JSON 500、raw_body 证据 | R1-B04、R3.4.3、R3.5-C5、R4.1(E15) | AC-C5-01/02、EVID-04 |
| B-05 stable_token 方法/错误泄密/Debug | 采纳：POST stable_token、without_url、手写脱敏 Debug、code 走 POST | R1-B05、R3.5-C1、R3.7.3、R3.8.2 | AC-SEC-02、AC-V4A-05、EVID-05 |
| B-06 脱敏词根/自由文本/假导出/token-in-path | 采纳：DTO 白名单、词根扩展、删审计导出、E10 改 invite_id、日志白名单 | R1-B06、R3.6.3、R3.6.5、R3.7.5、R4.1(E8/E10) | AC-AUDIT-01～04、EVID-09/11 |
| B-07 request_hash 预言机/重放语义 | 采纳：秘密占位/HMAC、密码不入 hash、重放仍需密码与权限 | R1-B07、R4 约定 | AC-IDEM-01/02、EVID-05/06 |
| B-08 动态网关编译/混快照/notify_url/退款 fallback | 采纳：不可变快照+lease、签名允许变更、notify 入快照、删 strip_suffix 回退 | R1-B08、R3.3、R3.4.3 | AC-SNAP-01～03、EVID-07 |
| B-09 行存在触发 DB 优先/readiness/热换 mchid/无 CAS | 采纳：显式状态机、env 默认、不自动回退、readiness 单一规则、商户变更阻塞+sync 限流、version CAS | R1-B09、R3.2、R3.3.3、R5.2 | AC-DRAFT-03/04、AC-SNAP-04～06、EVID-06/07 |
| B-10 先存后测与未验证私钥上线 | 采纳 L4：草稿不激活→测草稿→显式发布 | R1-B10、R3.2.2、R3.5、R4.1 | AC-DRAFT-01/02、EVID-07 |
| B-11 rewrap/备份 PITR/校验漏洞/类型与角色 | 采纳 L6 六条件：rewrap、密钥环分离、b2b_ro 撤权+meta 视图、PITR runbook、PEM/APIv3 校验、updated_by 类型、token 出表 | R1-B11、R3.4、R3.6、R5.1/5.3/5.5 | AC-SEC-01、AC-REWRAP-01、EVID-08 |
| B-12 C4 伪自测/单公钥矛盾/APIv3 无窗口 | 采纳 L5：C4 仅格式、多公钥双挂两处验签、APIv3 previous 窗口、失败指标 | R1-B12、R3.4.2/3、R3.5-C4、R5.2 | AC-KEYS-01～04、EVID-10 |
| B-13 太阳码 scene/resolve/二进制/熔断/取图全断裂 | 采纳 L7：scene_key 短键+scene-resolve+端侧解析、二进制 magic、41030 分类、invite_id 取图 arraybuffer、PG 单飞 | R1-B13、R3.7、R4.1(E9/E10)、R5.3 | AC-SUN2-01～08、EVID-11 |
| B-14 V4-A 手机号攻击/绑定缺失/payer/后置门禁 | 采纳 L2：独立绑定表、禁手机号分派与回退、payer 三处改造、生产能力硬门禁、AppID 命名空间警示 | R1-B14、R3.8、R4.1(E11)、R5.4 | AC-V4A-01～07、EVID-12 |

## R10.2 非阻断项 NB-01 ～ NB-10

| 评审条目 | 一句话结论 | v2 章节 | 主要 AC |
| --- | --- | --- | --- |
| NB-01 密码限频差一/空密码刷审计 | 采纳：第 11 次才 429、空密码计入、锁定态不重复写审计 | R2-NB01、R3.1.2 | AC-PAY-03 重写 |
| NB-02 AppSecret trim/AppID 正则偏差 | 采纳：端点层不 trim 含空白 422；AppID 收紧小写 hex | R2-NB02、R3.4.1 | AC-MP-03 加严 |
| NB-03 主密钥缺版本时读降级 | 采纳并保留 `.ok()`：字段标不可解密、不拖垮读写、readiness 不全量解密 | R2-NB03、R3.2.5、R3.6.2 | AC-SEC-01 修订 |
| NB-04 env 守卫弱/E9 导入免检 | 采纳：导入重跑全部校验；私钥文件固定路径/限大小/拒跟随链接 | R2-NB04、R3.4.3、R4.1(E-IMP) | AC-ENV 系列 |
| NB-05 before 指纹/低熵裸哈希 | 采纳：仅高熵 RSA 记派生指纹；AppSecret/APIv3 只记掩码与固定 DTO | R2-NB05、R3.6.3 | AC-AUDIT-01 |
| NB-06 回调监控盲区/高基数 | 采纳：`verify_failures{reason_class}` 与解密回退指标，标签闭集、warn 采样 | R2-NB06、R3.4.3、R4.1(E12) | AC-KEYS-03 |
| NB-07 C2/C3/C4 边界与 fixture | 采纳：C2 结构校验、C3 仅证解密平台证书、C4 不证配对；真 GCM/对应密钥 fixture | R2-NB07、R3.5 | AC-CONN-03 修订、AC-KEYS-04 |
| NB-08 测试限频/超时/返回结构 | 采纳：独立 scope 与全局桶、10s/3s 超时、业务失败 200 报告 | R2-NB08、R3.5、R3.1.2 | AC-SEC-05 修订 |
| NB-09 缓存清理/负缓存/probe | 采纳：分批清理、正负状态分离、probe 不归因不进正式缓存 | R2-NB09、R3.7.4 | AC-SUN2-04/08 |
| NB-10 错误码/指标名/导航/日志格式 | 采纳：AUTH_REQUIRED、固定 reason 文案、adapter() 不取 channel()、双权限导航、白名单 log_format | R2-NB10、R3.1.3、R3.6.5、R4.3 | AC-PERM-04、AC-AUDIT-03 |

> 对照表覆盖评审全部 14 个阻断项与 10 个非阻断项，无遗漏；每条均有 v2 落地章节与对应验收/证据。v1 中所有被评审判定错误的表述（CSRF 前提、保存即生效、单公钥、token-in-path、`invite=<token>`、401 证明 body 透传、无条件幂等 200、「建议密码」、审计导出、行存在即 DB 优先等）均已在 R1/R2 标注废止并由 R3/R4/R5 新口径替换。




