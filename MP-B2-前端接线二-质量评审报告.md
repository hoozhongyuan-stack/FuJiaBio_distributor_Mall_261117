# MP-B2「前端接线二」只读质量评审报告

- 评审对象：`FuJiaBio_distributor_Mall_261117` 分支 `feat/mp-b2-customer-sales-courier-wiring`
- 评审版本：HEAD `9bfc3f6ad883b2d3c52bbf629fe879d00997537a`（feat(mp-b2): 小程序前端接线二（领券中心/发票/客户详情/业务员/配送员）[ci-full]）
- 基线：`main@f35e5e7a2ef8fc4f4e4ea49a0c4ab3728ef30e9e`
- 评审方式：只读。`git show/diff` 阅读 + `/tmp` 临时 worktree（detached 9bfc3f6）复跑 `npm run typecheck`、`npm test` 与变异验证；工作区与被审分支零改动、零提交、零推送。
- 契约对照：`main` 与 `origin/feat/mp-b3-backend`（tip `a723e6f`）的 `contracts/openapi.yaml`。
- 评审角色分工：本报告只覆盖需求完整性/业务正确性/数据一致性/并发/回归/可维护性；安全专项不在本报告范围。

> 本报告的 `文件:行` 均指评审提交 `9bfc3f6` 内的行号（工作区当前是基线检出，行号可能不同）。

---

## 一、结论：**通过**（无 P0/P1；2 项 P2 建议合并前关闭或明确登记，4 项 P3 随手修/挂账）

| 声称 | 核实结果 |
| --- | --- |
| 只动 `miniprogram/` 与 MP-B2 登记行 | ✅ 68 文件 = `miniprogram/` 67 个 + `docs/walkthrough/执行批次.md` 1 个；无 `crates/`、`contracts/`、`admin/` 夹带 |
| `npm test` 220/220（新增 `tests/mpB2Wiring.test.mjs` 23 条） | ✅ 本地复跑 `npm run typecheck` 通过、`npm test` 220/220 绿；`mpB2Wiring.test.mjs` 恰 23 条 `test(` |
| 23 条测试驱动真实 handler | ✅ 22 条行为测试用 `ts.transpileModule` 载入真实页面/工具模块（stub `wx`/`utils/request`/`utils/session`/`utils/api`），调用真实 `Page()` handler 并断言 `setData` 结果；仅 1 条为字符串静态守卫。API 映射测试直接载入真实 `utils/api.ts` 断言请求参数 |
| 既有 197 条中仅「我的页发票占位」1 条同步断言 | ✅ `tests/mpB1CustomerFlow.test.mjs` 仅 6 行：占位 toast 断言改为直达 `/pages/invoice/list/index` 断言（行为同步，非弱化） |
| CI run `51888924530` 七 job 全绿 | ⚠️ 部分核实：Jobs API 返回 `total_count: 7`、workflow `ci`、`head_branch=feat/mp-b2-customer-sales-courier-wiring`；run 页面标题确认 `head_sha=9bfc3f6`、页面 aria 全部 `completed successfully` 且无 failure/cancel 标记。逐 job 绿结论未能逐一取证（匿名 API 限流），列未验证项 |

---

## 二、问题清单

### P0（阻断）：无

### P1（须返工）：无

### P2（建议合并前关闭）

**P2-1 转单待确认数失败时静默显示 0，误导为「无待确认」**
- 位置：`miniprogram/packages/delivery/pages/home/index.ts:284-290`（`loadTransferCount` catch 直接 `transferCount: 0`）、`miniprogram/packages/delivery/pages/home/index.wxml:120`（`{{transferCount}} 单待确认` 恒展示）
- 预期：接口失败时与同页代收卡（`cashError`）/业绩卡（占位文案，`packages/salesman/pages/home/index.wxml:78`）同口径，展示「—」或错误提示
- 实际：失败显示 0，与真实数据口径冲突；这正是评审重点「显示 0 而非错误」的误导形态（业绩卡已正确占位，此处漏了）
- 变异：M9（catch 置 `-1`）→ **未拦住**（该失败路径无用例）
- 建议：失败时 `transferCount` 置 `-1`/留空并在 wxml 分支处理，或复用 `cashError` 机制；补 1 条失败路径用例
- 影响面：仅工作台角标，不影响资金口径；不阻断入口

**P2-2 配送费「旧字段兜底」两分支零测试覆盖，而 B3 合并前主线正走这两条分支**
- 位置：`miniprogram/packages/delivery/pages/fees/index.ts:238-241`（`pending_settle_cent` 缺失时 `total_cent - settled_cent`）、`miniprogram/packages/delivery/pages/fees/index.ts:244`（`pending_sign_count` 缺失时取 `pendingItems.length`）
- 预期：兜底算式有行为用例锁定（旧后端响应 = main 契约，无 B3 新字段）
- 实际：现有用例全部构造带新字段的响应（`makeFees`），两个兜底分支从未执行
- 变异：M6a（`-`→`+`）、M6b（`+1`）→ 均**未拦住**；对照 M6c（`settled` 判定）→ 被拦住，证明仅新字段分支有守卫
- 影响面：B3 合并前真实用户就走兜底分支展示「待结算/待签收」金额，兜底算错无防线；B3 合并后失效
- 建议：补 2 条旧字段响应用例（去掉 `pending_settle_cent`/`pending_sign_count` 各 1 条），这正是登记里「旧字段响应保留兜底计算」承诺的回归保护

### P3（随手修 / 挂账）

**P3-3 客户订单 403 专用文案无用例**
- `miniprogram/packages/salesman/pages/customer/detail/index.ts:422`（`'无权查看该客户订单'`）。变异 M10（去掉专用文案）→ 未拦住。补 1 条 `fetchOrders` 抛 403 的断言即可。

**P3-4 领券 409 未读顶层 `current_status`/`allowed_actions`**
- `miniprogram/pages/coupon/center/index.ts:273-285` 只取 `error.message` + 清键 + 刷新列表。实际行为安全（列表状态来自服务端 `can_claim`/`unavailable_reason`，等于间接同步状态），但与 AGENTS.md 前端约定「409 读顶层 `current_status` + `allowed_actions`」字面不一致（拒收页 `packages/delivery/pages/reject/index.ts:200-215` 是正例）。建议按约定展示或在登记注明偏差。

**P3-5 配送费页文件头注释过时且与实现相反**
- `miniprogram/packages/delivery/pages/fees/index.ts:5` 仍写「`settled_cent` 恒为 0，结算入口暂未开放」，但 B3/B-08 之后 `settled_cent` 有意义、页面也正常展示（`fees/index.ts:248-251`）。数据展示正确，注释误导维护者。

**P3-6 登记引用的 B3 哈希已过时**
- `docs/walkthrough/执行批次.md`（MP-B2 执行登记）写「当前 `origin/feat/mp-b3-backend@93afb21`」，远端 tip 已到 `a723e6f`（+2 提交）。已核实 `93afb21..a723e6f` 之间 `contracts/openapi.yaml` 零变化（仅 `contracts/check.mjs` 与导出用例），契约口径未漂移；登记本身已写「如合并时 B3 契约再变，以合并时为准做一次对齐」，引用更新即可。

**P3-7 `pending_sign_count` 与 `pending_items` 长度一致性无前端守卫**
- `miniprogram/packages/delivery/pages/fees/index.ts:243-252` 直接并列展示服务端 `pending_sign_count` 与 `pending_items`，无一致性校验/告警。契约上两者同源（均为本人 `pending_delivery`/`delivering` 任务）应一致，属 B3 实现偏差才触发的二道防线问题；列入 B3 合并联调核对项（登记「未验证项」已含联调，此处补一个具体核对点）。

**P3-8 发票搜索 422 未映射中文字段**
- `miniprogram/pages/invoice/list/index.ts:259-284` 的 catch 只特判 403，`order_no` 超 64 字符/控制字符（B3 契约 422 `field=order_no`）只展示通用「参数校验失败」+ request_id，与表单页「422 走 `fieldLabel` 中文」口径不一致。低频边界，建议 catch 里加 422 details 映射。

---

## 三、变异验证（16 个单点变异，`/tmp` worktree 内注入，跑 `tests/mpB2Wiring.test.mjs`）

| # | 变异 | 目标分支 | 结果 |
| --- | --- | --- | --- |
| M1a | 领取幂等键每次新生成 | 领券幂等 | ✅ KILLED |
| M1b | 409 不清理幂等键 | 领券 409 | ✅ KILLED |
| M1c | 状态推导「已领取→已领完」 | 领券状态 | ✅ KILLED |
| M2a | `status` 恒传空 | 发票筛选 | ✅ KILLED |
| M2b | `order_no` 恒传空 | 发票筛选 | ✅ KILLED |
| M2c | 加载更多恒请求第 1 页 | 发票分页 | ✅ KILLED |
| M3 | 客户订单恒请求第 1 页 | 客户订单分页 | ✅ KILLED |
| M4 | 业绩失败仍置 `perfAvailable` | 业绩降级 | ✅ KILLED |
| M5 | 代收待上交误用应收额展示 | 代收展示 | ✅ KILLED |
| M6a | 待结算兜底 `差→和`（旧字段分支） | 配送费汇总 | ❌ SURVIVED（P2-2） |
| M6b | 待签收条数兜底 `+1`（旧字段分支） | 配送费汇总 | ❌ SURVIVED（P2-2） |
| M6c | 已结算判定恒 false | 配送费汇总 | ✅ KILLED |
| M7 | 退仓跳过二次确认弹窗 | 退仓二次确认 | ✅ KILLED |
| M8 | 拜访打卡跳过定位校验 | 拜访边界 | ✅ KILLED |
| M9 | 转单待确认失败路径置错误值 | 降级口径 | ❌ SURVIVED（P2-1） |
| M10 | 去掉客户订单 403 专用文案 | 403 口径 | ❌ SURVIVED（P3-3） |

12/16 拦住；4 个存活全部对应上文 P2/P3。所有用户点名的关键分支（领券幂等/409、发票筛选、客户订单分页、业绩失败降级、代收展示、配送费汇总核心、退仓二次确认）均被真实拦住。

局限说明：node 测试不渲染 WXML，视图层变异（如把业绩卡 `wx:if="{{perfAvailable}}"` 改恒真）只能靠静态字符串守卫与真机验收兜底，本次未计入变异统计。

---

## 四、五项重点核查明细

### 1. 端点与契约使用（对照 `origin/feat/mp-b3-backend@93afb21..a723e6f` 与 `main`）

| 端点 | 用法位置 | 契约核对 |
| --- | --- | --- |
| `GET /coupons` | `utils/api.ts:679-681` | ✅ `ClaimableCoupon` 13 字段与 B3 schema 逐字段一致（含 `can_claim`/`remaining_qty`/`per_user_limit`/`claimed_count`/`claim_start_at`/`claim_end_at`/`valid_to`/`unavailable_reason`） |
| `POST /coupons/{id}/claim` | `utils/api.ts:684-690` | ✅ `Idempotency-Key` 必填已带；409 顶层 `current_status`（见 P3-4）、422 `details` 处理齐 |
| `GET /customers/me/invoice-applications?status=&order_no=` | `utils/api.ts:1623-1655` | ✅ `status` 闭集 submitted/accepted/rejected/issued、`order_no` trim 后传（契约 ≤64、非法 422）；分页 `page`/`page_size≤50` 合规（用 20） |
| `GET /orders?customer_id=` | `utils/api.ts:432,453` | ✅ `customer_id>0` 才传（避免触发契约 422 `field=customer_id`）；页面 `page_size=10` 合规 |
| `GET /salesman/performance` | `utils/api.ts:900-903` | ✅ `SalespersonPerformance` 8 字段与契约 required 集一致 |
| `GET /couriers/me/cash-collections` | `utils/api.ts:925-930` | ✅ `outstanding_cent`/`items[]`（task_no/order_no/signed_at/receivable/confirmed/outstanding/status 三态枚举）一致 |
| `GET /couriers/me/delivery-fees` | `utils/api.ts:1103-1131` | ✅ `pending_settle_cent`/`pending_sign_cent`/`pending_sign_count`/`items[].settled/customer_company/warehouse_name`/`pending_items[]` 与契约一致；新字段全部按可选 + 兜底处理（兼容 main 契约旧响应） |
| `GET /delivery-tasks/{task_no}` | `utils/api.ts:961-970,1014-1015` | ✅ `items[].image_key`、`history[]{at,event,result,operator}` 一致；取图失败占位由 `utils/catalog.ts:150-163` 内部 catch 返回 `''` |

- 金额单位：全程整数分（`*_cent`），展示走 `utils/money.ts:10-25` `fenToYuan`（除法只做取整元/余分）、`fenTextOrDash`；求和用整数 reduce（`packages/delivery/pages/home/index.ts:208-213`）。无浮点金额运算。
- 与 main 契约关系：**纯新增、无字段语义冲突**（main 无 `/coupons`、`/salesman/performance`、`/couriers/me/cash-collections`、`orders.customer_id`、delivery-fees 新字段；`InvoiceApplication` 两版逐字段相同）。登记已如实标注「B3 未合并前 main 上这些端点/字段不存在，页面以 E6/降级占位承接，待 B3 合并后联调」「如合并时 B3 契约再变，以合并时为准做一次对齐」——满足「冲突须标明待 B3 合并对齐」的要求（无冲突项，新增项已标待对齐）。
- B3 当前 tip（`a723e6f`）较登记引用（`93afb21`）新增 2 提交但 `openapi.yaml` 零差异（见 P3-6）。

### 2. 测试有效性
- 结论：**真行为测试，非字符串断言**。`tests/mpB2Wiring.test.mjs:27-44` 用 TypeScript 转译后 `new Function` 载入真实模块；`:236-257` `loadPage` 捕获真实 `Page()` 配置并代理 `setData`；断言的是 handler 状态迁移、请求参数（API 映射测试载入真实 `utils/api.ts`）、`wx.navigateTo/switchTab/showModal/setClipboardData` 等副作用。
- 变异验证见第三节：点名分支全部可拦，缺口集中在旧字段兜底与两条降级/文案分支。
- 静态守卫（token-only、无原生 button、无「暂无」、路由与定位权限、骨架/E6/E7 锚点）为字符串断言，属补充层。

### 3. 边界与异常
- 金额求和整数分 ✅（见上）。
- `pending_sign_count` 与列表长度：契约同源应一致，前端未做守卫（P3-7）。
- 分页 total 与展示：发票 `invoice/list/index.ts:248-257`、客户订单 `customer/detail/index.ts:396-406` 均 `finished = rows空 || merged.length >= total`，`total` 直取 `page.total` 展示 ✅。
- 422 中文字段：跟进/拜访/领券/客户编辑/退仓全走 `fieldLabel`（新增标签 `utils/customer.ts:43-55`），用例逐一断言中文标签 ✅；仅发票搜索查询未映射（P3-8）。
- 409：领券清键+刷新（P3-4 提示语口径）、拒收读顶层 `current_status`/`allowed_actions` 并 `syncStatus` ✅。
- 403：业务 403 一律页内提示、不清会话（`utils/request.ts:312-333`）；401/`IDENTITY_DISABLED` 由请求层 `handleAuthFailure`（`utils/request.ts:340-352`）全局清令牌回入口 ✅。
- 空/错误/重试：E1/E2/E3/E6/E7 齐备，8s 骨架 gate、`loadSeq` 竞态守卫（fees/commission）、`customerId` 变更守卫（customer/detail）✅。
- Tab 跳转：`switchTab` 仅指向 4 个 Tab 页（index/category/cart/profile）；新页面全部 `navigateTo`/`reLaunch` 非 Tab 路由，实测全量核对 ✅。
- `wx.getLocation` 失败可重试（`visit/index.ts:306-313`）、`wx.chooseImage` 仅 `sourceType:['camera']` 且失败提示（`:319,334`）、上传 5MB/MIME 魔数/幂等键复用（`:341-410`，422 换键、网络失败同键）✅。变异 M8 被拦。

### 4. 真实数据风险
- 业绩失败降级：**不误导**。`packages/salesman/pages/home/index.ts:87-106` 失败仅置 `perfAvailable:false`，`index.wxml:78` 显示「业绩汇总暂未获取，下拉刷新后重试」占位，非 0 值；销售业绩整页失败走 E6（`performance/index.ts:128-168`）✅。
- 邀请 token 泄露：全 `miniprogram/` 无任何 `console.*`/日志调用；token 仅页面展示与用户主动复制（`invite/index.ts:159-167`）✅。
- 代收金额越权展示：接口 B3/B-06 服务端仅返回本人行，前端仅展示返回项（`delivery/pages/home/index.ts:83-93`），无跨人拉数路径 ✅。
- 配送费混入成本字段：响应类型与展示只用 `courier_fee_cent`/`*_cent` 收益口径（`utils/api.ts:1085-1131`），无 `delivery_fee_cent`/成本字段 ✅。
- 转单待确认失败显示 0：**存在误导**（P2-1）。

### 5. 范围、权限与缺口登记
- 范围边界 ✅：无 `crates/`/`contracts/`/`admin/` 改动（68 文件逐一核对）。
- `app.json` 权限最小化 ✅：`permission` 仅 `scope.userLocation`（中文用途说明）、`requiredPrivateInfos: ["getLocation"]`（`app.json:89-94`），静态守卫断言已锁定。
- 假数据 ✅：新页面无硬编码业务假数据（全量 grep 无样例数据/mock）；缺能力全部显式占位并登记 8 项（发票文件入口、客户 memo、邀请海报/太阳码、提成待确认与计费明细、配送费目标/底薪试算、撤回转单、抢单可抢单数、代收独立交款页），与实现逐一对应（`invoice/list/index.ts:122` 文件占位、`customer/detail/index.wxml:95` memo 占位、`invite/index.ts:180-183` 海报占位、`fees/index.ts:301-303` 结算占位等）。缺端点如实登记，未伪造。

---

## 五、未验证项（如实登记）

1. CI run `51888924530` 逐 job 绿结论（仅核实 7 job、分支、`head_sha=9bfc3f6`、页面无失败标记；匿名 API 限流）。
2. 微信开发者工具/真机：定位与相机授权弹窗、`wx.chooseImage` 实拍、私密文件上传与 `GET /files/{id}` 权限下载、自定义 TabBar 真机渲染、WXSS 真机表现、`wx.getLocation` 频率限制。
3. 与 B3 后端的真实联调（B3 未合并；`/coupons`、`/salesman/performance`、`/couriers/me/cash-collections`、`/orders?customer_id=`、配送费新字段在 main 尚不存在）；联调时补核对 `pending_sign_count == pending_items.length`。
4. WXML 视图层变异（node 测试不渲染），仅静态守卫兜底。
5. 并发/多端并行操作（如两台设备同时领券、同时退仓）未做真库并发用例——本工作包为纯前端，依赖 B3 后端事务口径，归 B3 验收。

## 六、建议处置

| 项 | 建议 | 时机 |
| --- | --- | --- |
| P2-1 转单计数误导 0 | 失败态显示「—」/提示 + 补失败用例 | 合并前（改动极小） |
| P2-2 配送费兜底无用例 | 补 2 条旧字段响应用例 | 合并前（只加测试） |
| P3-3/4/8 | 补 1 条 403 用例；409 口径对齐或登记偏差；发票 422 映射 | 可挂账 MP-B5/联调 |
| P3-5/6/7 | 改注释；更新登记 B3 哈希；联调核对 count 一致性 | 随手修 |

—— 评审版本 `9bfc3f6`，结论：**通过**（P2 两项建议合并前关闭；安全专项由 Security 并行评审另行出具）。
