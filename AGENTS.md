# AGENTS.md · 工程纪律

本文件约束所有进入本仓库的代码。业务规则以 `migrations/`、`contracts/openapi.yaml`
与设计要求为准；本文件只写「怎么改代码不算违规」。

## 1. 分层与依赖方向

```text
app（HTTP/配置/装配）
  └─ workflows（用例编排，只串门面）
       └─ modules（业务模块门面 + 写入主权）
            └─ core（错误码、金额、单号、状态机基元，无 IO）
adapters（PostgreSQL 等外部依赖实现，只被 app 装配）
```

- 依赖只能向内：`core ← modules ← workflows ← app`。禁止反向引用与循环依赖。
- `modules` 与 `workflows` 不得直接 `use sqlx`；数据库访问只出现在 `adapters`。
- `core` 保持 HTTP 无关（不 `use axum`），响应体渲染在 `app`。

## 2. 硬性规则

| # | 规则 | 违反后果 |
|---|---|---|
| R1 | **HTTP 层不得直接写库存表**。handler 内不得出现 `stock_balances` / `stock_movements` / `reservations` 的 SQL，改库存只能调 `InventoryFacade`。 | 库存与单据脱钩，出现「货没扣、单已出」的假账 |
| R2 | **跨模块调用只走门面**。不得引用其他模块的表、内部结构体或私有函数；需要新能力先在对方模块加门面方法。 | 写入主权被打散，后续无法定位唯一写入口 |
| R3 | **确定性锁序**。既有约定：券 → 批次 → 实例（撤回批次）；订单 → 预留 → 库存行（出库扣减）；单任务单行（抢单/转单）；停用身份：`pg_advisory_xact_lock(0x6232_6200_0000_0001)`（最后管理员守卫，先于身份行写入，到提交释放）。任何新增多行锁必须按同一顺序获取，并在本文件登记。 | 死锁概率随并发上升，且难以复现 |
**M2 锁序登记（2026-12-18，M2-04/05）**：提交订单 = 券实例（`coupon_instance_id` 升序）→ 库存行（`sku_id` 升序）→ 订单（INSERT）→ `order_coupons`；取消/关单 = 订单（`FOR UPDATE`）→ 券实例（id 升序）→ 预留行 → 库存行（`sku_id` 升序）；支付回调入账 = 支付单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）→ 券实例（id 升序）；领券 = 券（`FOR UPDATE`）→ 券实例（INSERT）。抵扣顺序（面额/到期/创建）只决定 `sort_no` 与回退顺序，不改变加锁顺序。

**M2-06 补充登记（2026-12-18）**：提交订单在入口先锁**报价行**（`quotes ... FOR UPDATE`，同一报价的并发提交在此排队，后到者读到 `consumed` 返回 409），随后按上面的顺序继续；券在本单尚未落库时只能先置 `status='occupied'`，落单后同事务用 `attach_order` 回填 `occupied_order_id`（`occupied_order_id` 的外键是立即生效的，不能先于订单行写入），对外不可见中间态。

**M2-07/09/10 锁序登记（2026-12-18）**：
- 取消订单 = 订单（`FOR UPDATE`）→ 券实例（id 升序）→ 预留行 → 库存行（`sku_id` 升序）→ `orders` 条件更新；
- 支付回调入账 = 支付单（`FOR UPDATE`）→ 订单（`FOR UPDATE`）→ 券实例（id 升序）；
- 超时关单 = 订单（`FOR UPDATE`）→ 券实例（id 升序）→ 预留行 → 库存行（`sku_id` 升序）；关单**只读**支付单（不加锁），因此与回调不构成环：回调持支付单锁等订单，关单持订单锁不申请支付单锁；
- 资产入账（余额/预留/订单实付）在同一资金事务内完成，`payments` 与 `orders` 的写入顺序固定为「先核对订单状态、再改支付单」，保证「关单」与「入账」互斥（U09）。

**M3-03 锁序登记（2026-12-18，送货单与版本快照）**：建送货单 = 订单（`FOR UPDATE`）→ 送货单（读 / INSERT）→ 版本（INSERT）；升版次 = 读送货单取订单号（不加锁）→ 订单（`FOR UPDATE`）→ 版本（旧版 `void` UPDATE → 新版 INSERT）。并发建单在订单行上排队，后到者读到已有 `active` 版本直接返回 200，`ux_note_version_active` 兜底「同时只有一版有效」。

**M3-04 锁序登记（2026-12-18，打印任务）**：建打印任务 = 订单（`FOR UPDATE`）→ 送货单/版本（读）→ 打印任务（INSERT）；批量打印先占幂等位（占位事务持有到批量结束），再按**输入顺序逐单独立事务**，每单同序；确认出纸 = 订单（`FOR UPDATE`）→ 打印任务条件更新 → 订单条件更新（`pending_print → pending_outbound`），与取消/关单同向，已消除 M3-09 接入取消后的环；登记失败 = 打印任务条件更新（订单不加写锁）；升版次/订单取消作废纸单 = 订单（`FOR UPDATE`）→ 送货单 → 版本 → 打印任务条件更新（`pending`/`failed → void`）。**待接线**：取消入口当前只允许 `pending_payment`（尚未建纸单），因此「订单取消/超时关单 → 作废纸单」在本切片是幂等空操作；待打印/待出库取消入口属 M3-09，接入时沿用「订单 → 纸单 → 打印任务」顺序即可。

**M3-05 锁序登记（2026-12-18，配送任务生命周期）**：发布/撤销/派单/抢单/开始 = 任务单头（读，不加锁）→ 订单（`FOR UPDATE`）→ 配送任务（`FOR UPDATE` 条件更新）→ 订单条件更新（`pending_assign ↔ pending_grab → pending_delivery → delivering`）；派单与撤销发布在同一语句内让 `transfer_requests` 的 pending 行 `expired`，不另起锁序。订单关闭/取消作废任务（D8）= 订单（`FOR UPDATE`）→ 配送任务条件更新（`非终态 → cancelled`，`collected_cent > 0` 不动）→ pending 转单 `expired`；该链已接到现有取消/超时关单入口（当前只处理 `pending_payment`，故为幂等空操作），出库后取消/拒收验收入口属 M3-08/M3-09，接入时保持同序。大厅/我的/后台列表只读，不加行锁。

**M3-05 评审前置（M3-06 分支，2026-12-18）**：派单在订单与任务锁之后追加 `couriers` 与 `identities` 的 `FOR SHARE` 锁读（`FOR SHARE OF c, i`），锁序 = 订单（`FOR UPDATE`）→ 任务（`FOR UPDATE`）→ `couriers` → `identities` → 任务条件更新，共享锁持有到提交，禁止「校验通过后配送员/身份被停用仍派单」；发布被 pending 转单挡住时返回 409 `TRANSFER_NOT_ALLOWED`，顶层 `current_status` + `allowed_actions=["assign"]`（派单会让待确认申请失效）。

**M3-06 锁序登记（2026-12-18，转单 D9/T1–T5）**：统一方向 = 订单（仅后台强制转单，`FOR UPDATE`）→ 任务（`FOR UPDATE`）→ `couriers`/`identities`（`FOR SHARE`）→ `transfer_requests`（INSERT / `FOR UPDATE` / 条件 UPDATE）。配送员申请 = 任务 → 配送员 → 申请；强制转单 = 订单 → 任务 → 配送员 → 申请（先 `expired` 旧 pending 再插入 accepted）；接受 = 任务 → 配送员 → 申请（**设计表原为「申请 → 任务」，与强制转单的「任务 → 申请」成环，此处统一为任务优先**）；拒绝/撤回只锁申请（不申请任务锁，故与接受不构成环）。同一任务的申请在任务行锁上排队，`ux_transfer_pending` 兜底。

**M3-07 锁序登记（2026-12-19，签收 D7/O13）**：签收 = 读任务单头（不加锁，取订单号并先判责任人，非责任人 403 不占订单锁）→ 订单（`FOR UPDATE`）→ 配送任务（`FOR UPDATE`，以任务行上的责任人复核）→ 订单明细（读，不加锁）→ `sign_records`/`sign_items`/`recovery_items`（INSERT）→ 订单条件更新（`delivering → completed`，累加 `collected_cent`/`recovery_cent`）→ 券实例（`coupon_instance_id` 升序，`occupied → used`）→ 少货退货入库单（可选 INSERT）→ 代收行（`cash_collections`，INSERT）→ 任务条件更新（`completed` + 三项金额）。**与设计 §3.7 初稿相反**：初稿写成「任务 → 订单」，与取消/转单/出库的「订单 → 任务」全局方向相反（签收持任务锁等订单、取消持订单锁等任务），实现统一为**订单优先**，与「订单 → 任务 → 券 → 库存」总规则一致；试算端点（`sign-preview`）只读、不加行锁。并发重复签收由订单/任务行锁串行化，后到者读 `completed` 直接返回首次结果，`sign_records(task_id)` 唯一兜底。

**M3-08 锁序登记（2026-12-19，异常重派 D10 / 整单拒收 O14；验收锁序经 M3-09 评审修订）**：拒收登记 = 只读任务头（取订单号并先判责任人）→ 订单（`FOR UPDATE`）→ 配送任务（`FOR UPDATE`）→ 退货入库单（INSERT，`source='delivery_rejected'`）→ 任务条件更新（`delivering → cancelled`）；`action=retry` 同序，订单与任务条件更新为 `delivering → pending_delivery`（清 `started_at`、写 `abnormal_reason`，责任人保留）；`action=return` 在订单与任务锁内先作废该订单的有效取消单与待验收 RT（订单 → 任务 → 入库单 → 取消单），再建拒收退回单，保证同一订单只留一张待验收 RT。拒收退回验收（M3-09 起统一为**订单优先**）= 订单（`FOR UPDATE`）→ 退货入库单（`FOR UPDATE`）→ 库存行（`sku_id` 严格升序，多 SKU 逐行）→ 回补流水（INSERT，`kind='delivery_rejected_in'`、`ref_type='return_inbound'`，每个 SKU 一条）→ 订单条件更新（`delivering → closed`，`closed_reason='rejected'`）→ 退款待办（可选 INSERT `refunds`）→ 送货单/版本/打印任务作废 → 任务作废（`cancel_for_order`）。**修订说明**：M3-08 初版验收为「入库单 → 订单」，M3-09 要求签收/拒收胜出时同事务作废取消单与 pending RT（签收/拒收为「订单 → 任务 → 入库单 → 取消单」），若验收仍持入库单锁等订单会成环，故取消/拒收验收统一改为订单优先；少货验收仍只走「入库单 → 库存行 → 流水」。**口径（0007 之后）**：拒收未收款，`collected_cent`/代收行都不动；回补按**原出库成本**；`ux_movements_return_in (ref_id, sku_id)` 保证「一张入库单每个 SKU 只回补一次」，验收按 SKU 逐行回补（`restock_return` 强制 `sku_id` 严格升序）；三类来源流水 kind 隔离（`cancel_return_in` / `shortage_return_in` / `delivery_rejected_in`），不得混用。

**M3-10 锁序登记（2026-12-19，代收交款与纸质回单）**：
- 代收交款确认 = 代收行（`cash_collections` `FOR UPDATE`）→ 配送任务（读，随 join）→ 审计（INSERT）→ 幂等响应；资金事务在 `funds.rs` 用 `begin_funds()` 开（D-M3-06），只写 `cash_collections`/`audit_logs`/幂等响应，不写 `orders`、不新增 `payments`；
- 确认出纸生成回单应交行（PJ2）= 订单（`FOR UPDATE`）→ 打印任务（条件更新）→ 送货单版本（读）→ `paper_receipts`（INSERT，`ON CONFLICT (note_id, copy_kind, page_no)`：同版不重复；未收到且版本不同时重建为新版本 `pending`，已收到保留），在打印确认同一事务内完成；
- 回单登记交回 = 回单行（条件更新 `pending → received`）→ 审计（INSERT）→ 幂等响应；回单列表/明细只读、不加行锁；
- 交款确认与回单登记不触碰订单/任务/库存，三轴隔离（U123）；
- 财务四维数据范围：代收列表/回单列表按会话 `DataScope` 过滤（`delivery_tasks.warehouse_id`、`customers.salesperson_id`、签收/下单时间；空仓库集合 fail-closed 空页），确认/明细/登记按资源事实做四维判定，越权 403；日期筛选按 `ShopTimeZone` 业务日换算 UTC 半开区间，不用 DB 会话时区。

**M3-09 锁序登记（2026-12-19，出库后取消与退货验收；评审修订版）**：
- 创建取消单 = 订单（`FOR UPDATE`）→ 取号（`QX`/`RT`，`document_sequence` 行锁；必须在订单锁之后、取消单插入之前）→ 取消单（INSERT，`ux_cancellations_active` 兜底）→ 退货入库单（INSERT，`source='cancel_after_outbound'`，`ux_return_inbounds_cancel` 兜底）；创建前在订单锁内检查有效取消单与任意 `pending` 退货入库单（拒收退回互斥，有则 409 不建单）；
- 撤销取消 = 退货入库单（`FOR UPDATE`）→ 取消单（`FOR UPDATE`），**不锁订单**，订单/库存/任务均不变；
- 退货验收（统一入口）= 订单（`FOR UPDATE`，仅 `cancel_after_outbound`/`delivery_rejected`；`delivery_shortage` 不锁订单）→ 退货入库单（`FOR UPDATE`）→ 库存行（`sku_id` 严格升序，多 SKU 逐行）→ 回补流水（INSERT，`kind` 按来源 `cancel_return_in`/`shortage_return_in`/`delivery_rejected_in`，每 SKU 一条）→ 订单条件更新（取消来源：出库后四态 → `closed`，`closed_reason='cancelled_after_outbound'`；拒收：`delivering → closed`，`closed_reason='rejected'`）→ 取号 `TK`（`document_sequence`，仅已实付订单）与退款待办（INSERT `refunds(status='pending')`，按 `paid_cent - refunded_cent`，执行归 M4）→ 取消单条件更新（仅取消来源 `awaiting_return → completed`）→ 送货单/版本/打印任务作废（沿用 M3-04「订单 → 送货单 → 版本 → 打印任务」）→ 配送任务作废（`cancel_for_order`，沿用「订单 → 任务」）。少货验收只走「退货入库单 → 库存行 → 流水」，不触碰订单/任务/纸单（Q12）；
- 签收/拒收胜出作废取消（P2-5/P2-6）= 订单（`FOR UPDATE`）→ 配送任务（`FOR UPDATE`）→ 退货入库单（`FOR UPDATE`）→ 取消单（`FOR UPDATE`）：签收成功（`delivering → completed`）或拒收退回登记成功（任务 `cancelled`）时，同事务把该订单 `awaiting_return` 取消单置 `cancelled`、其 `pending` RT 置 `cancelled`；与创建取消单（订单优先）互斥，保证同一订单最多一张待验收 RT；
- 未出库取消（`/cancel` 扩展至 `pending_print`/`pending_outbound`）沿用 M2-07 顺序「订单 → 券实例（id 升序；`occupied` 与零元单已核销 `used` 同口径退回 `available`/`expired`，清 `occupied_order_id`/`used_order_id`/`used_at`）→ 预留行 → 库存行 → 订单条件更新」，随后按 M3-04「订单 → 送货单 → 版本 → 打印任务」作废纸单、按 M3-05「订单 → 任务」作废任务（待打印/待出库尚无任务，为幂等空操作）；已出库订单调 `/cancel` 返回 409 `CANCELLATION_NOT_ALLOWED`（`allowed_actions=["create_cancellation"]`），不得释放已消耗库存；
- 验收（取消/拒收）与签收/拒收同以订单为第一把锁（订单 → 入库单 / 订单 → 任务 → 入库单），订单状态条件更新决定胜负（U113），`ux_movements_return_in (ref_id, sku_id)` 保证不二次回补；撤销取消（入库单 → 取消单，不申请订单锁）与签收/验收不构成环。

**M3-11 锁序登记（2026-12-19，配送员与回收商品档案；评审修订版）**：
- 停用/启用配送员 = `couriers`（`FOR UPDATE`）→ 读在途任务计数（`delivery_tasks` 只读，不加锁）→ `couriers` 条件更新；与派单/转单的 `FOR SHARE OF c, i` 互斥（派单持订单/任务锁后等 courier 共享锁，停用持 courier 行锁不申请订单/任务锁，不构成环）；连续设置同一状态不改库、不写 `status_changed` 审计（无变化不写，视为接受）；
- 新建配送员档案（`identity_id` 为空时按手机号确保用户与 `courier` 身份）= `identity` 模块 `IdentityFacade::ensure_courier_identity`（`users` 按 phone upsert → 读该用户全部身份做角色守卫 → `identities` 按 `(user_id, kind)` 补建/复用，并发由 `(user_id, kind)` 唯一约束 `ON CONFLICT DO NOTHING` 收敛）→ `delivery` 模块 `couriers` INSERT（`identity_id` 唯一兜底）；`delivery` 不写 `users`/`identities`（R2）；不触碰任务/库存，不取号；
- 回收商品启停 = `recovery_products` 单行条件更新（`WHERE id = $1 AND status = $2`），不与签收/订单/任务构成环；停用不改历史 `recovery_items` 快照；连续设置同一状态不写 `status_changed` 审计；
- **R12 豁免记录**：配送员档案（§2.1.9）与回收商品档案（§2.1.10）数据范围定义为**全店基础档案**，无仓库/客户归属/时间维度可过滤；列表/新建/启停入口仍分别校验身份与授权项（`delivery.manage` / `catalog.edit`），未授权 403，不依赖前端隐藏；响应不含成本/费用字段。

**M3-13 评审补充登记（2026-12-19，打印设置与 PC 页面）**：
- **R12 豁免记录**：打印设置（`GET/PUT /admin/print-settings`、`POST /admin/print-settings/test`）读写**全店单行配置**（`shop_settings.id = 1`），无仓库/客户归属/时间维度可过滤；入口仍校验非客户身份与 `print.execute`，未授权 403；保存只影响下一次打印、不回溯修改已打印版本；样张不绑定订单、不落 `delivery_notes`/`print_jobs`；响应不含成本字段。
- 本片全部新增查询为只读（订单详情履约派生段、任务详情、打印设置读取、打印轴筛选），不新增多行锁；后台订单列表的 `print_status` 子查询暂无专用索引，已记入交接说明作为后续性能优化项（不加迁移）。

**M3-14 登记（2026-12-19，小程序配送端）**：
- 本片后端新增均为只读或会话签发，不新增多行锁：`GET /delivery-tasks/{task_no}`（责任人校验，订单行/交接历史/可转单对象）、`GET /couriers/me/transfer-requests`（接收方待确认）、`GET /couriers/me/delivery-fees?month=`（店铺时区自然月，`settled_cent` 恒 0，结算归 M4）、订单详情 `items[].qty_received` 只读派生；
- 小程序登录 `POST /auth/mini/login`：手机号仅绑定 `courier` 身份时激活该 `courier` 身份签发会话（身份或配送员档案停用 403 `IDENTITY_DISABLED`），其余沿用客户身份；`ensure_customer_identity` 与 `ensure_courier_identity` 对称加角色守卫（已有非 customer 身份时拒绝创建/登录，不静默补建或降级）；只读 `users`/`identities`（经 `IdentityFacade`）并写 `sessions`，不触碰业务表；
- 配送员端 `IDENTITY_DISABLED` 统一由 `miniprogram/utils/request.ts` 提示「配送身份已停用」并清令牌回入口页；其余 403（`FORBIDDEN` 等业务拒绝）只清令牌之外留在页面提示并刷新数据，不 `reLaunch` 登录页；抢单/开始配送/签收/转单/拒收的幂等键在同一次重试中复用。

**M3-12 锁序登记（2026-12-19，履约通知节点 4/5/6）**：
- 生产侧：`outbound.confirmed`（出库事务）、`delivery.assigned`（派单/抢单/转单生效）、`delivery.started`（开始配送）、`delivery.transfer_requested` / `delivery.transfer_decided`（转单申请/决定）、`order.signed` / `delivery.signed`（签收事务）均与各自业务状态更新**同事务**入 `outbox_events`，不新增业务行锁，沿用各动作既有锁序；转单**接受**仅只读订单客户（`find_order_detail`，不加订单锁，保持 M3-06「任务 → 配送员 → 申请」锁序）；**强制转单**沿用 M3-06 的「订单 → 任务 → 配送员 → 申请」锁序；
- 消费侧：`OutboxWorker` 先在短事务内 `FOR UPDATE SKIP LOCKED` 认领并提交，事务外分发；通知用例另开事务写 `notifications` / `notification_untouched`，不读写订单/任务/库存业务行（仅 `shop_settings.after_sale_days` 只读），失败只回写 outbox 重试、不回滚业务事务；
- 幂等：`outbox_events.dedupe_key` 兜底重复入队；`notifications.dedupe_key` 与 `notification_untouched (customer_id, node, order_id)` 兜底重复投递；`order.signed` 与 `delivery.signed` 共用节点 6 去重键 `order:{order_id}:signed:customer:{customer_id}`，两事件只落一条通知。

**M4-02 锁序登记（2026-12-20，售后申请与审核）**：提交售后只读订单/签收/占用聚合，不取行锁；撤回只锁售后单（`after_sales FOR UPDATE`，单行）；审核 = 订单（`orders FOR UPDATE`）→ 售后单（`after_sales FOR UPDATE`）→ 售后明细占用聚合读 → 售后单条件更新（`WHERE id=$1 AND status='pending_review'`）+ 状态流水追加。占用口径（D-M4-03）：仅 `approved/awaiting_goods/refund_pending/refunding` 计入占用，`pending_review` 不占量；可退量/可退额 = 原购 − 已退（`returned_qty/refunded_cent`）− 处理中占用。售后单行不反向申请订单锁（撤回），与审核的「订单 → 售后单」不构成环。

**M4-03 锁序登记（2026-12-20，售后收货与退货回库）**：收货登记 = 订单（`orders FOR UPDATE`）→ 售后单（`after_sales FOR UPDATE`）→ 库存行（`stock_balances` 按 `sku_id` 非降序逐行回补）→ 售后明细更新/`stock_movements`（`kind='return_in'`、`ref_type='after_sale_item'`、`ref_id=after_sale_items.id`）/`after_sale_status_logs` 追加；同一售后单并发收货在订单锁与售后单状态条件更新（`WHERE id=$1 AND status='awaiting_goods'`）上串行，后到者读 `refund_pending` 返回 409，`ux_movements_after_sale_item(ref_id, sku_id)` 兜底不二次回补；收货只改 `after_sales`/`after_sale_items`/库存与流水，不修改 `orders` 状态与 `order_items.returned_qty/refunded_cent`（P3-9 留给 M4-04 退款成功同事务更新）。授权：`after_sale.receive` + 仓库范围（空仓库集合 fail-closed 403）；回库金额按原销售出库 `outbound_items.unit_cost × 基础数量`，破损不回库不计金额。

**M4-04 锁序登记（2026-12-20，退款执行）**：
- 发起退款（`POST /after-sales/{no}/refund`，含线下登记）= 订单（`orders FOR UPDATE`）→ 售后单（`after_sales FOR UPDATE`）→ 取号（`document_sequence`，在订单/售后单锁之后、退款单 INSERT 之前）→ `refunds`（INSERT，`pending`）→ 售后单条件更新（`approved|refund_pending → refunding`）+ 状态流水；**硬门禁（P2-2）**：`received_mismatch=true` 或退货退款存在部分/零实收、破损、`restock+damage<received` 一律 409 `STATE_CONFLICT`（`allowed_actions=[]`），禁止自动退款、不得按 `refund_cent` 直退；在线渠道调用（外部 IO）在首次事务提交后、非资金事务内状态回写（`pending → processing|unknown|failed`）之前完成，锁内不做外部 IO；
- 退款成功入账（线下确认 `POST /refunds/{no}/confirm`、查单确认、回调入账复用同一核心）= 退款单（`refunds FOR UPDATE`）→ 订单（`orders FOR UPDATE`）→ 售后单（`after_sales FOR UPDATE`）→ 券实例（`coupon_instances` 按 `coupon_instance_id` 升序 `FOR UPDATE`）→ `order_coupons` 更新 → `order_items`/`orders`/售后单条件更新（`refunding → refunded → closed` 同事务两跳）+ `after_sale_status_logs`/审计；全部在 `funds.rs` 的 `begin_funds()` 资金事务内完成，`refunds` 状态条件更新 `WHERE id=$1 AND status IN ('pending','processing','unknown')`，显式写 `updated_at=now()`（P3-1）；P3-9：同事务累加 `orders.refunded_cent` 与 `order_items.refunded_cent/returned_qty`（return_refund 加退回量，refund_only 只加金额）并追加订单时间线；
- 退款回调（`POST /callbacks/wechatpay/refund`）= 验签 → 资金事务内先 `INSERT refund_notifications(notification_key) ON CONFLICT DO NOTHING` → 退款单（按 `out_refund_no FOR UPDATE`）→ 订单（`FOR UPDATE`）→ 售后单（`FOR UPDATE`）→ 券实例（id 升序）→ 同一成功核心；重复通知只落一行、不二次入账；金额不符/未知单进 `anomaly`；
- 失败重试（`POST /refunds/{no}/retry`）= 旧退款单（`FOR UPDATE`，必须 `failed`）→ 订单（`FOR UPDATE`）→ 售后单（`FOR UPDATE`）→ 取号 → 新 `refunds`（INSERT，`attempt_no+1`、新 `out_refund_no`、`previous_refund_id` 指向旧单），旧单保留；与成功入账同以退款单为第一把锁，不构成环；
- 幂等：`refund.create/confirm/query/retry` 按 `(scope,key,actor_identity_id)` 隔离；`ux_refunds_active_after_sale` 兜底同一售后单最多一笔活跃退款、`ux_refunds_after_sale_attempt` 兜底尝试号唯一；并发退款在订单/售后单锁与状态条件更新上串行，后到者 409；
- 权限与范围：`refund.execute` + 四维范围（仓库/客户归属/近 N 月；空仓库集合 fail-closed 403）；客户仅可查本人订单退款详情。
- **M4-04 评审修复登记（2026-12-20，B1/B2/P2-1/P2-2）**：
  - B1 券归属：`lock_refund_coupons` 读取 `ci.status`/`used_order_id`/`occupied_order_id`；`apply_coupon_restore` 仅当券实例仍绑定本订单（`used_order_id=本单` 且 `occupied_order_id` 为空/本单，或 `occupied_order_id=本单` 且 `used_order_id` 为空）才恢复 `available`/`expired` 并清归属；若被其它订单占用/核销则只累加 `order_coupons.restored_cent`（账务口径）、不改实例并追加 `coupon.restore_skipped` 审计；
  - B2 / D-05 / U138：全额退款成功（`refunded_cent + amount >= 实付/COD 累计代收`）且订单为 `pending_print`/`pending_outbound` 时，同资金事务内按「退款单 → 订单 → 售后单 → 券实例（id 升序）→ 预留行（sku 升序）→ 库存行 → 送货单/版本/打印任务 → 配送任务」收口：订单条件更新 `closed` + `closed_reason='refunded_before_outbound'`、释放预留、`void_note_for_order` 作废纸单/打印任务、`cancel_for_order` 取消配送任务；打印建任务/确认出纸与确认出库均先拒绝 `closed/cancelled` 或已全额退款订单（409）；
  - P2-1：在线发起/重试改用两阶段幂等占位（`TwoPhaseClaimOutcome::InFlight`），跨事务窗口同键同参返回已有退款单 200（重试重放/窗口 200，首次 201），不再 500；查单成功入账失败时释放占位；
  - P2-2：在线 `pending` 退款允许 `query` 收敛（查单结果按 `pending → processing|unknown|failed` 或资金成功推进）；
  - P2-3：`received_mismatch` 人工放行入口登记归 M4-09 后台人工核实（本片不扩围）。

**M4-05 锁序登记（2026-12-20，发票与附件）**：
- 发票申请/登记/红冲统一为「订单（`FOR UPDATE`）→ 发票申请/发票行（`FOR UPDATE`）→ 写入申请/发票/红字票/附件归属」；开票额度（`v_order_invoice_quota`）在订单锁内读取并复核，申请与登记都占用，超额 422 `INVOICE_QUOTA_EXCEEDED`；
- 红冲只追加 `invoice_red_flushes`（库层对 `b2b_app` 收回 UPDATE/DELETE），`invoices.red_flushed_cent` 累加且 `<= amount_cent`，原票金额/发票号/附件不改；
- 附件下载 `GET /files/{file_id}` 只读鉴权（发票所属客户本人或 `invoice.manage` + 四维范围；售后举证按申请人/售后权限 + 四维范围；未识别主体 fail-closed 403），不持有业务行锁；**`public` 附件同样按主体鉴权，不得匿名或无条件放行**（评审 P2-2）；读文件在鉴权事务提交后进行，存储未配置/读失败返回 500、磁盘缺失返回 404，不得空字节 200（P2-3）；
- **附件归属守卫（评审 B1 修复）**：登记/红冲在订单锁与申请/发票行锁内先判重（`owner_type='invoice' AND owner_id IS NOT NULL`、非 `private`、已被其它单据占用一律 422 `INVOICE_ATTACHMENT_REQUIRED`），`claim_file` 条件更新同时守 `owner_type` 与 `owner_id`（`owner_type IS NULL OR (owner_type='invoice' AND owner_id IS NULL)`），同一 `file_id` 不得被第二张发票占用、也不得改写归属；并发登记由该条件更新串行化（0 行即 422）；
- **附件上传 `POST /files`（C26，评审 P2-6）**：单行 `files` INSERT（无多行锁，先落盘再入库），固定 `private`、`created_by` = 上传者、`owner_type/owner_id` 为空；类型白名单（`application/pdf`/`image/png`/`image/jpeg`）+ 内容魔数校验 + 大小上限 5 MiB（超限 422），路由层 `DefaultBodyLimit` 6 MiB；上传不绑定任何单据，绑定只发生在发票登记/红冲（沿用上面的锁序）；
- 退款归档联动（U139）：`funds.rs` 退款成功事务在售后 `refunded → closed` 后读 `invoices` 是否存在（只读），存在则 `after_sales.mark_invoice_check_required`（同事务更新 `invoice_check_required=true`），不新增业务行锁，沿用 M4-04 退款锁序；
- `invoice_titles` 仅客户本人可写/删（他人抬头统一 404）；后台发票列表/申请列表按会话 `DataScope` 注入仓库/客户归属/时间，空仓库集合 fail-closed 空页；本片不触碰签收/出库/退款查询，M4-04 复评 R1–R3 仍登记为 **M4-09 前硬门禁**（`review/m4-04-3891d4e.txt`），不得遗忘。

**M4-06 锁序登记（2026-12-20，提成/配送费结算与对账）**：
- 生成结算单 = 结算对象行锁（提成 `identities`、配送费 `couriers`，均 `FOR UPDATE`）→ 期间重叠检查 → 取号（`JS`/`JZ`，`document_sequence` 行锁）→ 结算单 INSERT → 结算明细 INSERT；同一对象的并发生成在对象行锁上排队，后到者读到重叠期间返回 409 `SETTLEMENT_PERIOD_OVERLAP`（`UNIQUE (对象, period_start, period_end)` 兜底同期唯一）；
- 确认 = 结算单（`FOR UPDATE`）→ 条件更新 `draft → confirmed`；付款 = 结算单（`FOR UPDATE`）→ 条件更新（`confirmed` 且 `paid + amount ≤ accrual − reversal + adjustment`，同语句重算 `closing_unpaid_cent` 并在结清时转 `paid`），0 行即 409，重复付款不产生第二笔；
- 冲减口径：未结算的行在生成时重算（计提扣未结算 `after_sale_items.commission_reversal_cent`），已结算的行追加负向 `refund_reversal` 明细（`source_type='after_sale'`、`source_id=after_sale_items.id`），不覆盖已付记录；配送费按签收任务计提，退货不冲配送费；
- 对账与导出只读、不加行锁：客户净付款走 `v_customer_settlement`，配送员代收/待上交走 `cash_collections`（代收 − 已上交），三轴不写回订单；导出为独立授权项 `export.execute`（T-07），未授权 403 且不生成文件；
- 提成结算（`commission.settle`）与配送费结算（`delivery_fee.settle`）授权严格分离（D-M4-17 / T-06），四维范围沿用 M3-10 的 `finance_scope_of` / 单对象 fail-closed 判定。

**M4-06 评审修复登记（2026-12-20，B1/B2/P2-1/P2-2/P2-3）**：
- 提成冲减写入点（B1 / U156）：退款成功**同一资金事务**内、售后单已持锁后调用 `AfterSaleFacade::apply_commission_reversal`（经 `after_sales` 门面写 `after_sale_items`，R2），锁序沿用 M4-04「退款单 → 订单 → 售后单 → …」，仅追加 `after_sale_items` 条件更新、不新增业务行锁；固定提成 = 单箱提成 × 退回数量，比例提成 = `round(行提成 × 退款额 ÷ 行净额)`（整数分、全程无浮点），同一订单行累计封顶原提成；**按行覆盖为确定性值**，重复回调/重试重算同值、不重复冲减（幂等由退款单状态条件更新 + 覆盖写共同保证）；
- 已结算判定只看 `confirmed`/`paid`（草稿不算已结算）：明细列表的 `settled`、生成时的计提/冲减候选、冲减候选的原单判定全部 JOIN 结算单状态；冲减候选带出原结算单号写入明细 `note`；
- 草稿作废 = 结算单（`FOR UPDATE`）→ 条件删除（`WHERE id=$1 AND status='draft'`，明细随外键 CASCADE 释放）→ 审计 `settlement.voided`；`confirmed`/`paid` 一律 409；作废后该 `(对象, 期间)` 可重新生成；
- 负向/零 closing 允许以 `amount_cent = 0` 结清（`WHERE … AND (($2>0 AND …) OR ($2=0 AND 待付 ≤ 0))`），同语句重算恒等式并转 `paid`，避免「冲减多于计提」的单永久挂死；结转下期抵扣由人工处理并留审计（自动结转登记为后续项）；
- 四维范围（B2）：`SettlementListFilter` 增 `scope_warehouse_ids` / `scope_owner_salesperson` / `scope_after_date`；`list()` 与两个结算导出都取 `finance_scope_of`——空仓库集合列表返回空页、导出 403；提成按 `salesperson_id = 本人` + `period_end ≥ 近 N 月` + 明细关联订单仓库，配送费按 `period_end ≥ 近 N 月` + 明细关联任务仓库 + 客户归属；
- 导出（P2-3）：按请求 `page`/`page_size` 显式分页（缺省 1000、单页上限 1000、超限 422），不再固定 1000 行静默截断；导出写审计 `settlement.exported` / `reconciliation.exported`（筛选条件 + 分页 + 行数）；CSV 文本字段统一转义（首字符 `= + - @` 前置 `'`，含逗号/引号/换行加引号），金额列保持数值；
- 配送员对账 `total` 与行同源（范围内有任务的配送员才可见），`scope_after` 绑定到 `dt.signed_at`；「历史期间不可复现」与「付款无可勾稽流水」两条登记为 **M4-09 前硬门禁**（本片不扩围）。

**M4-06 复评修复登记（2026-12-20，B3 / P2 比例零净额 / P2 refund_only 口径）**：
- **B3 冲减不得重复捕获**：`pending_commission_reversals` 与 `pending_commission_accruals` 里「已捕获」守卫的 `NOT EXISTS (refund_reversal)` **不看结算单状态**——任何未作废结算单（**含 draft**）捕获过的冲减都不得被后续期间再次捕获；`void` 是物理删除，明细随外键 CASCADE 释放，因此作废后自然可重新捕获。同一业务员并发生成仍在对象行锁（`identities FOR UPDATE`）上串行，后到者读得到先提交的行；生成期间仍先取候选后落明细，候选只取一次；
- **P2 比例零净额**：`apply_commission_reversal` 的比例分支去掉 `NULLIF`，改为显式守卫 `net_amount_cent > 0`，**行净额 ≤ 0 时写 0**（不依赖 NULL 传播，也不会退化成按封顶全额冲减）；
- **P2 refund_only 口径（已确认并落到实现）**：`refund_only`（仅退款不退货）没有「退回数量」，固定与比例提成**一律按退款额占行净额比例**冲减（`round(行提成 × 退款额 ÷ 行净额)`），不再按 `asi.qty` 冲——按 qty 冲会冲掉未退回货物的提成；`return_refund` 仍按「固定 = 单箱提成 × 退回数量 / 比例 = 退款额比例」；两口径都受同订单行累计封顶约束；
- **记录不扩围**：导出 >1000 行需人工翻页且响应无 `total`/下一页提示、CSV 无 UTF-8 BOM、`page_size<0` 静默取 1000（应 422），以及配送费 list/导出跨仓负例缺失、跨仓结算单整单可见（金额级未裁剪）、重叠 409 的 `current_status` 写死 `draft`、`void` 无墓碑——均登记为后续项。

**M4-07 锁序登记（2026-12-20，采购与供应商）**：
- 建单类（采购单 / 入库单 / 退货单 / 付款单）= 供应商（`FOR SHARE`，防「校验通过后被停用」）→ 取号（`document_sequence` 行锁）→ 单据 INSERT → 状态流水（`doc_status_logs` INSERT）；
- 采购单提交 / 关闭 / 取消 = 采购单（`FOR UPDATE`）→ 采购明细（`id` 升序 `FOR UPDATE`，仅关闭用）→ 状态流水；取消只读入库单计数（不加锁），已存在入库单（含草稿）或已部分入库一律 409 `PURCHASE_CANCEL_NOT_ALLOWED`；
- 采购入库确认 = 入库单（`FOR UPDATE`）→ 采购单（`FOR UPDATE`）→ 采购明细（`id` 升序 `FOR UPDATE`）→ 供应商（`FOR SHARE`，B2 与对账单确认互斥）→ 封账判定（读）→ 库存行（`sku_id` 升序，经 `InventoryFacade::purchase_in`）→ 采购明细条件累加已收量 → 入库单条件更新（`draft → confirmed`）→ 采购单条件更新（`submitted|partially_received → partially_received|completed`）→ 往来台账（INSERT）→ 状态流水（INSERT）；**超收判定在采购单行锁内**，`completed` 采购单上的历史/并发草稿一律 422 `PURCHASE_OVER_RECEIPT`（并发确认在此收敛，U183）；
- 采购退货确认 = 退货单（`FOR UPDATE`）→ 入库明细（`id` 升序 `FOR UPDATE`）→ 供应商（`FOR SHARE`，B2 与对账单确认互斥）→ 封账判定（读）→ 库存行（`sku_id` 升序，经 `InventoryFacade::purchase_return_out`，按退货仓**当前均价**）→ 入库明细条件累加已退量 → 退货明细落成本 → 退货单条件更新（`draft → confirmed` + 价差快照）→ 往来台账（INSERT）→ 状态流水（INSERT）；可用库存（`on_hand − reserved`）不足整单失败，由用例层翻译为 422 `PURCHASE_RETURN_QTY_EXCEEDED`；
- 供应商付款 / 收回退款确认（**资金事务**，`funds.rs` 的 `begin_funds()`）= 付款单（`FOR UPDATE`）→ 供应商（`FOR SHARE`，B2 与对账单确认互斥）→ 封账判定（读已确认对账单，不加锁）→ 付款单条件更新 → 往来台账（INSERT，付款负向、收回退款正向）→ 状态流水；凭证 / 应付 / 流水**同事务**提交，任一步失败整体回滚；同键重放返回首次结果，不重复入账；
- 供应商对账单生成 = 供应商（`FOR UPDATE`）→ 期间重叠检查（读）→ 往来聚合（读）→ 对账单 INSERT → 状态流水；确认 = 对账单（`FOR UPDATE`）→ 供应商（`FOR UPDATE`，与生成同锁）→ 台账重算并与快照逐项比对（不符 422 `RECON_AMOUNT_MISMATCH`，要求作废后重新生成）→ 条件更新 → 状态流水；**作废** = 对账单（`FOR UPDATE`）→ 期间内已确认**付款**计数（读，只算 `kind='payment'`，收回退款不计）→ 条件删除（`WHERE id=$1 AND status=$2`）→ 审计；供应商编辑 / 启停 = 供应商（`FOR UPDATE`）单行（启停写 `doc_type='supplier'`、`doc_id=supplier_id`，评审 B1，不得写成对账单流水）；
- **封账（评审 P1-2 / B2）**：已确认对账单覆盖的业务日**冻结**——入库确认 / 退货确认 / 付款确认与三类建单（补录）在写往来前先读「覆盖该业务日的已确认对账单」（只读、不加锁；命中即 409 `STATE_CONFLICT`，平铺 `current_status='confirmed'` + `allowed_actions=['void_settlement']`）；**确认侧在读封账前持供应商 `FOR SHARE`**，与对账单生成 / 确认的供应商 `FOR UPDATE` 互斥，消除「读封账 → 对账确认先提交 → 入账后提交」窗口；作废后期间解冻。
- **B2 快照完整性**：对账单确认在供应商排他锁内按**当前台账**重算 `supplier_period_totals` 并与单据七项（期初/入库/退货/付款/收回退款/其他/期末）逐项比对，不符即 422 `RECON_AMOUNT_MISMATCH`（`details` 指出字段与两侧金额），**不得**把过期快照置为 confirmed。
- **死路径清理（评审 P2-6）**：非资金版 `mark_supplier_payment_confirmed` 已从 trait / 门面 / 适配器三层删除，架构断言 `plain_transaction_supplier_payment_confirm_is_removed` 守住；供应商付款确认只能经 `*_in_funds` 门面方法在 `funds.rs` 里写。`confirmed` 对账单仅在期间内**无已确认付款**时可作废，已付款不可作废（409）；
- **不构成环**：建单持供应商共享锁后只 INSERT 单据（不申请其他行锁）；启停与对账单生成持供应商行锁、不申请单据锁；入库确认（入库单 → 采购单 → 明细）与关闭（采购单 → 明细）方向一致，关闭不申请入库单锁；退货确认只锁退货单与入库明细，不锁入库单头与采购单；作废只锁对账单并读付款计数，不申请单据/库存锁；封账判定只读对账单、不加锁；
- **R12 豁免记录**：供应商档案与供应商往来汇总（时点余额）无仓库/客户归属/时间维度可过滤，入口仍分别校验 `purchase.view` / `finance.reconcile` / `export.execute`（未授权 403，导出未授权不生成文件）；采购退货的成本与价差字段按 `cost_visible()`（`cost.view` + `can_view_cost` 双条件）返回，缺一即 `null`；
- 库存仍只经 `InventoryFacade`（D-M4-14）：`purchase_in` 按 `amount_cent / 100` 进库存金额（**金额必须为正**，零金额入库会破坏「零库存对应零金额」不变式，故采购单价必须 > 0 且能被换算倍数整除）；`purchase_return_out` 按当前均价出库、出清一次结平；
- 往来台账与单据状态流水只追加（库层收回 `UPDATE`/`DELETE`），`ux_sle_source (source_type, source_id, kind)` 兜底「同来源同类型只入账一次」，`ux_movements_purchase_receipt_item` / `ux_movements_purchase_return_item` 兜底过账幂等；
- D-M4-18：采购身份库存/在途全仓只读、写限采购单目标仓（受限仓库集合 fail-closed 403）；列表时间范围默认近 24 个月由后端注入，详情只按权限组显式配置的近 N 月判定；不接触客户与销售接口（无权限 403）。
- **R5 口径（资金事务，评审 P1-1 修订 2026-12-21）**：供应商付款 / 收回退款确认**纳入资金事务**（外部已发生的银行/现金付款的唯一账内凭证，`synchronous_commit=off` 下可能「钱已付、单回 draft、往来消失」）：统一在 `crates/workflows/src/funds.rs` 里用 `begin_funds()` 开（`synchronous_commit=on`），门面写入方法 `PurchaseFacade::mark_supplier_payment_confirmed_in_funds` / `insert_ledger_entry_in_funds` 只接受 `&mut FundsTx`（L10），架构断言已把这两个方法名纳入「只允许在 funds.rs 出现」；**M4-06 结算付款（`SettlementWorkflow::pay_*`）同类问题登记为 M4-09 前门禁，本片不改**。

**M4-08 锁序登记（2026-12-21，库存作业：盘点 / 缺货工单 / 调拨 / 报损与其他出库；2026-12-21 评审修订 B1/B2/P1）**：
- 盘点确认 = 盘点单头（`stock_counts FOR UPDATE`）→ 盘点明细（`id` 升序 `FOR UPDATE`）→ **订单行**（换仓受影响订单，`orders FOR UPDATE`，`order_id` 升序）→ **预留行**（`reservations`，`order_id` 升序、`sku_id` 升序 `FOR UPDATE`；换仓订单取该订单在本仓的全部 active 行，缺货处置取本仓本 SKU 的行）→ **库存行**（`sku_id` 升序，同一 SKU 内按 `warehouse_id` 升序；换仓涉及两仓时在同一次 `lock_balance_rows` 里升序取锁，**先于任何单仓余额锁与写入**）→ 账面复核（与快照不符即 409 `STOCK_COUNT_BOOK_CHANGED`）→ 处置（换仓 / 缺货释放）→ 差异过账（`count_gain` / `count_loss`）→ 缺货工单（INSERT）→ 盘点单条件更新；
- **换仓以订单为单位（评审 B1）**：`transfer` 处置迁移该订单在本仓的**全部** active 预留（所有 SKU）到目标仓，并经 `TradeFacade::set_order_warehouse` 回写 `orders.warehouse_id`（条件更新 `WHERE id=$1 AND warehouse_id=$2`），保持「一单一仓」不变式；目标仓**任一 SKU** 可用量不足即整单 422 `STOCK_INSUFFICIENT`（事务回滚，**不得部分迁移**）；同一订单的换仓目标仓必须一致，否则 422；订单当前出库仓不是盘点仓或订单已出库 → 422/409；
- 缺货工单 `resolved_transfer` 同序（订单行 → 预留行 → 库存行），同样整单换仓 + 回写订单仓；本仓已无 active 预留时 422（不再新建预留，避免撞 `ux_reservations_active`）；
- 调拨调出 / 接收 / 差异核销 / 报损出库确认锁序不变（单据头 → 明细 → 库存行 `sku_id` 升序 → 流水）；确认环节复查停用规格（评审 P3）；
- **与既有链的关系（评审修订）**：本片与取消/关单/出库计划同向（订单 → 预留行 → 库存行）。M3-02 `consume` 的「库存行 → 预留行」只是对 `plan_outbound` **已持锁行**的重复访问，不构成新的加锁顺序，**不与本片成环**（初版登记的「方向相反」表述已按事实改写）；
- **在途与报损口径**：在途只存在于 `transfer_items`（`qty − qty_received − qty_variance`），不建虚拟仓；差异核销 `loss` 不动任何仓余额，但**补一条零数量 `loss_out` 流水**（`ref_type='outbound_item'`，余额行不存在时先建零行），使「报损单 ↔ 流水」可 1:1 勾稽（评审 P2-1），`ux_outbounds_source` 保证一张核销行只挂一张报损单；采购退货与调拨以各自单据明细过账、**永不进 `outbounds`**（`0001` §17，M4-07 N2 对齐结论）；
- `doc_status_logs` 为 0013 声明的「采购 / 库存作业 / 供应商单据共用」只追加流水，本片经 `StockOpsRepository::insert_doc_status_log` 写 `doc_type IN ('stock_count','stock_shortage_ticket','transfer','stock_outbound')`（0014 扩充闭集，历史流水不动）；
- **R1 口径**：库存仍只经 `InventoryFacade`（D-M4-14）；门面方法名刻意避开库存表名（`lock_active_holds` / `lock_order_holds` / `lock_balance_rows` / `move_order_holds_for_order` / `release_order_hold_qty` / `post_variance_loss_marker` / `snapshot_balances` / `count_post` / `transfer_out` / `transfer_in` / `stock_outbound_post`），因为 `app` / `workflows` 的架构断言与 CI B8 按表名子串扫描；订单仓回写只经 `TradeFacade`（R2）；
- **R12 成本可见性（评审 B2）**：调拨明细 / 差异行、报损与其他出库单、盘点明细的成本字段（`unit_cost` / `amount` / `received_amount` / `total_cost`）一律按 `cost_visible()`（`can_view_cost` **且** `cost.view`）返回，缺一即 `null`；损耗指标另需同一双条件（缺一 403）；授权项 `stock.operate` + 仓库范围（空仓库集合 fail-closed：列表空页、单据 403）；
- **停用规格拦截**（M4-07 N3 收口）：`CatalogFacade::sku_statuses` 暴露 `skus.status` / `products.status`，库存作业**建单与确认**、采购建单一律 422；
- 幂等：`stock_count.create/start/count/confirm`、`shortage_ticket.action`、`transfer.create/confirm_out/receive/variance`、`stock_outbound.create/confirm` 按 `(scope,key,actor_identity_id)` 隔离（差异核销摘要含 `reason`）；`ux_movements_stock_count_item` / `ux_movements_outbound_item` / `ux_movements_transfer_out_item` / `ux_movements_transfer_in_item` 兜底不二次过账。

| R4 | **流水只追加**。`order_status_logs`、`stock_movements`、`audit_logs` 只 INSERT；更正走反向流水，不 UPDATE / DELETE（库层已对 `b2b_app` 收回权限）。 | 审计与账实核对失效 |
| R5 | **资金类事务显式 `synchronous_commit=on`**。仅支付入账、退款、结算交款、账户调账四类，**外加供应商付款 / 收回退款确认（M4-07 扩充，见下方「M4-07 锁序登记」的 R5 口径）与结算付款（M4-09 G4 扩充，见下方「M4-09 登记」）**，用 `UnitOfWork::begin_funds()`（用例层持有事务句柄传给门面）；`SET LOCAL` 必须在**第一条写语句之前**且与业务 SQL 同一事务。白名单外不得加 `on`。**退款待办例外（M3-09，2026-12-19）**：已实付订单验收关闭时落 `refunds(status='pending')` 退款待办必须与关单在同一事务（验收的普通事务，不单独开资金事务、不改 `orders.refunded_cent`），渠道退款执行归 M4。**类型约束（L10）**：`begin_funds()` 返回独立的 `FundsTx`，资金写入的门面方法（`PaymentFacade::mark_succeeded_in_funds`、`TradeFacade::mark_paid`、`CouponFacade::consume_in_funds`、`FinanceLiteFacade::confirm_collection_in_funds`）只接受 `&mut FundsTx`；`FundsTx` 只能由适配器的 `begin_funds` 构造（`FundsTx::from_handle` 不许出现在 modules/workflows/app）。资金事务统一在 `crates/workflows/src/funds.rs` 里开：该文件**不得出现 `begin()`**，其余用例不得自己开资金事务（`crates/workflows/tests/architecture.rs` 有静态断言）。**白名单例外（M2-06 / 安全复核 L10 二次结论，2026-12-18）**：「下单核销券」走提交订单本身的普通事务（`submit_order.rs` 里 `CouponFacade::consume`，与报价置 `consumed`、订单落库同一事务），不单独开资金事务——券核销必须与订单落库同事务提交，拆开会出现「单已建、券未核销」的可见中间态；`payments` 入账（`succeeded`）仍只允许在 `funds.rs` 里写，测试按方法名守住这一条。 | 持久性档位失控，资金事务被降级为 `off`，或资金写入混进普通事务 |
| R6 | **状态迁移用条件更新**。`UPDATE ... WHERE id = $1 AND status = $2`，受影响行数为 0 即返回 409 `STATE_CONFLICT`，响应体必须**平铺顶层** `current_status` 与 `allowed_actions[]`（放在 `details` 里算违规）；禁止「先查后写」。 | 并发下出现非法迁移，前端状态回跳 |
| R7 | **幂等三原则**。请求级 `Idempotency-Key`＋参数摘要，且唯一键是 `(scope, key, actor_identity_id)`——**按操作者隔离**，跨用户复用同 key 不得重放他人响应；单据级唯一约束（如 `orders.quote_id`、`reservations(order_id, sku_id) WHERE active`）；异步级 `outbox_events.dedupe_key`。 | 重复提交产生重复单据或重复扣减；跨用户拿到别人的单号/响应 |
| R8 | **金额与数量口径**。金额一律 `bigint` 分（`*_cent`），成本 `numeric(28,8)` 元，数量一律基础单位；前后端均不得引入浮点参与金额运算。 | 对账差额、四舍五入争议 |
| R9 | **密钥不入库**。数据库口令、支付证书、AppSecret 只从环境变量注入；`deploy/.env` 已被忽略，仓库只保留 `.env.example` 占位。日志与错误响应不得回显凭据与连接串。**结构体级（L9 二次复核，2026-12-18）**：新增结构只要含 `token` / `password` / `secret` 字段（含 `token_hash`、`password_hash`、`local_secret` 等变体）就**不得 `derive(Debug)`**，必须手写 `Debug` 并把该字段输出为 `<redacted>`（`crates/workflows/tests/architecture.rs::credential_structures_never_derive_debug` 扫 `app`/`modules`/`workflows`/`adapters` 的 `src`：出现 `derive(Debug)` 或手写实现里直接 `self.<凭据字段>` 都会让 CI 失败）；纯粹不需要 `Debug` 的结构也应保持不 derive，排查用的临时打印同样适用。 | 凭据泄露 |
| R10 | **契约先行**。新增或变更端点先改 `contracts/openapi.yaml`，再改实现；两端类型以契约为来源，不得各写一套。 | 前后端字段漂移，联调返工 |
| R11 | **会话与授权失效同源**。会话校验必须每请求比对 `principal_auth_version`；停用身份、撤销会话、改权限都必须**同事务 bump**（或等价撤销），漏 bump 视为缺陷。401 只表示「未登录/旧会话失效」，停用身份返回 403 `IDENTITY_DISABLED`。 | 停用/改权后旧会话仍可操作，越权窗口不可控 |
| R12 | **四类入口分别校验**。列表、详情、导出、附件必须各自做身份 + 数据范围判定；导出是独立授权项（`export.execute`），未授权时后端返回 403，不得只靠前端隐藏按钮；成本字段要 **`can_view_cost` 列与 `cost.view` 授权项同时满足**才返回（缺一不可）。 | 越权导出、成本泄露，前端隐藏不能算权限 |

**限频口径（M0，评审 N1 选定方案 b）**：登录限频只按账号维度（`login:<登录名>`，60s 内 10 次）。
来源 IP 维度未接线——`X-Forwarded-For` 还没有可信注入点，因此不保留伪造 `source_ip` 的死代码；
等网关注入可信 XFF 后再加 `ip:<addr>` 计数，并补「只信网关注入」的开关与测试。

## 3. 提交前检查项

在仓库根执行（全部通过才算完成）：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

**检查命令不接管道**（不要 `| grep`、`| tail` 后只看片段）：彩色输出会让过滤条件漏掉
`error[...]` 行，管道还会吞掉真实退出码，必须直接看命令自身的 exit code。

改动前端或小程序时追加：

```bash
cd admin && npm run typecheck && npm run test && npm run build
cd miniprogram && npm run typecheck
```

改动迁移时追加（空库路径，建表只能走执行器）：

```bash
createdb b2b_dev
# 角色引导只需一次；执行器会 SET ROLE b2b_migrator 建对象，角色不存在会 42501
sudo -u postgres env POSTGRES_USER=postgres POSTGRES_DB=b2b_dev \
  B2B_LOGIN_PASSWORD=local_login B2B_MIGRATOR_PASSWORD=local_migrator \
  sh deploy/postgres/10_bootstrap_roles.sh
cargo build --bin b2b-migrate
DATABASE_URL='postgres://b2b_migrator:local_migrator@127.0.0.1:5432/b2b_dev' ./target/debug/b2b-migrate
./target/debug/b2b-migrate                       # 第二次必须全部跳过（幂等）
psql -d b2b_dev -v ON_ERROR_STOP=1 -f migrations/verify/0001_init_assert.sql   # 按退出码判定
psql -d b2b_dev -v ON_ERROR_STOP=1 -f migrations/verify/0002_session_assert.sql   # 新增迁移各自一份断言
```

### CI 分层（2026-12-20 起，成本治理）

`.github/workflows/ci.yml` 分两层，**门禁强度不变，只是不再每次 push 都全量**：

| 层 | 何时跑 | job | 预期计费分钟 |
|---|---|---|---|
| 快检 | 每次 push 到 `main` / `feat/**` / `fix/**` / `chore/**` | `rust`（fmt + clippy + 单测 + 契约校验 + B8 越层检查）、`web`（admin 与 miniprogram 合一个 job） | 实测墙钟 **3 m 28 s ~ 4 m 16 s**；按 job 取整约 **6~7 分钟**（changes 1 + rust 3 + web 1 + gate 1） |
| 全量 | `main` 上**有代码变更**的 push；`workflow_dispatch`（默认 `full=true`）；提交信息**标题行**含 `[ci-full]` | `sqlx`（真库迁移/断言/端到端/升级路径/.sqlx 漂移）、`docker`（compose 断言 + buildx 镜像构建） | 实测墙钟 **9 m 29 s**（冷缓存）；按 job 取整约 **23 分钟** |

- **门禁**：分支保护**应只挂** `ci-gate`（`needs` 汇总全部 job，`if: always()`；这是设置后的应然状态，仓库设置未在本分支改动）。任何 job 失败/取消即红；重 job 被跳过视为通过。新增/调整 job 时同步确认 `ci-gate` 的 `needs` 列表，别让门禁「看不见」新 job。
- **`[ci-full]` 用法**：在提交信息的**标题行**写标记即可强制全量（正文出现该字面量不生效），例如
  `git commit -m "feat(m3-16): ... [ci-full]"`。**每个切片合并前必须在分支上跑一次带 `[ci-full]` 的全量 CI，并把 run id 记进交接说明**；不得用分层或 paths 过滤把真库、`.sqlx`、契约门禁从合并证据里去掉。
- **纯文档提交**：变更文件全是 `*.md` 或 `docs/` 下的非 `.sql` 产物时，`main` 上跳过重 job（`ci-gate` 报成功），其余分支本来就只有快检。`docs/` 下被 CI 直接执行的 `.sql`（如 `docs/m3/账实核对-§5.9.sql`）**不算**纯文档，照常触发全量。
- **缓存**：`Swatinem/rust-cache` 用 `shared-key: cargo-shared`（`rust` 与 `sqlx` 共用一份），且 `save-if` 只在 `main` 回写，feature/fix 分支只读不写；docker 用 buildx `type=gha`（scope `b2b-app`，同样只在 `main` 回写）；npm 缓存按 `admin/` 与 `miniprogram/` 的 `package-lock.json` 一起做 key。
- **不做的事**：不再配 `pull_request` 触发器（当前流程不开 PR，双触发只会重复计费），合并走 fast-forward/squash 后由 `main` 的 push 兜底；`concurrency` 按 `${{ github.ref }}` 取消进行中的旧 run，但 `main` 不参与取消（`cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}`），避免后续文档提交把 main 的全量 run 打断。
- **权限**：workflow 级 `permissions: contents: read`（最小权限，读仓库即可）。
- **跟进项（本轮未做）**：第三方 action（`actions/checkout`、`actions/setup-node`、`dtolnay/rust-toolchain`、`Swatinem/rust-cache`、`docker/setup-buildx-action`、`docker/build-push-action`）目前用浮动的 `@vN`，后续收敛到 commit SHA 固定。
- 本地检查项（上一节）不变；CI 只做补充，不能替代本地 `cargo test`。

人工确认项：

- [ ] 没有把调试用的 `dbg!` / `console.log` / 临时路由留在代码里
- [ ] 新增/修改的结构含 `token` / `password` / `secret` 字段时未 `derive(Debug)`，手写 `Debug` 输出 `<redacted>`（R9）
- [ ] 没有提交 `.env`、证书、真实口令或生产连接串
- [ ] 新增/变更接口已同步 `contracts/openapi.yaml`
- [ ] 新增多行锁已登记到 R3 的锁序表
- [ ] 新增资金类事务若不在四类白名单内，已在 PR/提交说明中给出理由

## 4. 前端与小程序

- **改 JS/TS 必须跑测试**：`npm run test`（admin）。仅通过 typecheck 不算验证行为。
- `admin` 用 Element Plus + Vue 3 组合式 API；金额展示统一走 `src/utils/money.ts`，不要在模板里做除法。
- `miniprogram` 用原生 TS，业务按分包组织（`packages/salesman`、`packages/delivery`、`packages/aftersale`）；
  请求一律经 `utils/request.ts`，禁止页面内直接 `wx.request`。
- 小程序错误分支按后端 `code` 处理：401/403 回登录；409 读响应体**顶层** `current_status` 与
  `allowed_actions` 刷新界面（不在 `details` 里）；`request_id` 用于反馈问题时对日志。不自行猜测状态。

## 5. 迁移纪律

- 文件命名 `NNNN_<描述>.sql`，序号递增且不复用；**已合并的迁移不得修改**，变更走新迁移。
- 每个迁移必须同时验证两条路径：空库执行、上一版升级执行。
- 断言脚本放 `migrations/verify/`，只比对 SQLSTATE，不匹配错误文案（locale 不同会失效）。
- 结构变更同步检查：表数、约束数、外键 `convalidated` 是否与预期一致。

## 6. 分支与协作

- `main` 只接受通过 CI 的合并；开发在 `feat/*` 或 `fix/*` 分支进行。
- 未经要求不要开 PR、不要合并、不要改写他人分支历史。
- 一个提交只做一件事；提交信息写明动机与影响面（迁移/契约/对外行为）。

**M4-09 登记（2026-12-21，累计门禁收口 + PC 后台页面；评审修复版）**：

- **迁移**：`0017_cash_ledger_and_settlement_payments.sql`（主链取 `0017`；非主链财务若再引入顺延为 `0018_finance`，`docs/M4-方案与验收用例.md` §5.4 与 `docs/M2-方案与验收用例.md` §7.4 已同步）。内容：台账扩列（`business_date`/`direction`/主体/关联单据/`event_key`/`backfilled`）+ 历史回填、`settlement_payments`、`cash_ledger_coverage`、`file.upload` 存量权限组补授权；`EXPECTED_SCHEMA_VERSION = 17`，空库/升级/二次幂等断言与 CI 步骤同步。
- **G3（台账真正接入）**：`cash_ledger_entries` 唯一写入口是 `CashLedgerFacade`（`crates/modules/src/cash_ledger.rs`）；签收代收（`sign.rs`，普通事务，与签收同事务）、在线收款（`funds.rs::settle`）、交款（`funds.rs::confirm_collection`）、退款（`funds.rs::settle_refund_success_in_tx`）、结算付款（`funds.rs::pay_settlement`）都在**业务同一事务**内追加一行；资金事务里的追加只能走 `append_in_funds`（只接受 `&mut FundsTx`，架构断言已纳入「只允许在 funds.rs」）。`event_key` 唯一索引 + `ux_cle_collected_task` 兜底不二次追加。
- **G1（对账按台账期间，历史可复现）**：客户与配送员对账改读台账，按 `occurred_at` 期间汇总（不再依赖会变的 `cash_collections.confirmed_cent`）；口径：客户已付 = 在线收款 + COD 已上交（`remitted` 取反），已退 = `refund_offset`；配送员待上交 = 代收 − 已交 − 退款抵扣 **+ 期初 + 调整**，结算付款单列（`settlement_paid_cent`，方向相反不抵减待上交）。0017 之前的行由迁移回填并标 `backfilled=true`，对账响应带 `ledger.covered_from`、**显式布尔 `period_covered`**（期间起点是否落在覆盖起点之后）与口径说明，**不假装全历史逐事件可复现**。
- **G2（结算付款可勾稽）**：`settlement_payments`（只追加）记录结算单、金额、方式、账户、凭证、付款时间、操作人、幂等键，并**外键到结算单**（`commission_settlement_id` / `delivery_fee_settlement_id`，`ON DELETE RESTRICT`，与 `object_type` 互斥绑定）；**付款金额必须 > 0**（接口 422 + 库层 CHECK；待付 ≤ 0 不支持付款结清，由人工结转）。`pay_settlement` 在同一资金事务内取号（`JF` 前缀）→ 条件更新累加 `paid_cent` → 追加付款记录 → 追加台账 `settlement_paid`；`Σ settlement_payments.amount_cent` 与 `paid_cent` 恒等；历史已付结算回填一条 `method='legacy'` 汇总行；同结算单 + 同方式 + 同金额 + 同业务日已有记录时响应与审计标 `duplicate_suspect=true`（提示不阻断）。
- **R2（在途全额退款守卫，覆盖 `pending_delivery`）**：签收、拒收/重派之外，**开始配送**（`delivery_task.rs::start`）也补 `order_is_fully_refunded` 守卫，命中 409 顶层 `current_status` + 空 `allowed_actions`，不开始配送、不改任务状态；锁序不变（订单 → 任务）。
- **R3（口径定稿：未出库发生任何退款即禁止出库，不拆单；复评 P1-1 动作闭环）**：`confirm_outbound.rs` 先判终态、再判「只有 `pending_outbound` 可出库」（保证非待出库状态返回真实可执行动作），最后判 `refunded_cent > 0 || order_is_fully_refunded` → 409 顶层 `current_status` + `allowed_actions=['refund-and-close']`。**已收款订单调 `/cancel` 同样返回 `refund-and-close`**（不再给无法收口的 `cancel`，避免「取消被拒 → 只能退款 → 订单悬空」绕圈）。**本系统不拆单**：部分退款后剩余货物不单独发出，出路由「退款并关单」收口。
- **退款并关单**（`POST /orders/{order_no}/refund-and-close`，`funds.rs::refund_and_close_order`，资金事务）：线下补退剩余可退金额（退款人/收款方/凭证三要素必填，凭证须本人上传）并整单关闭（释放预留、作废纸单/版本/打印任务、取消配送任务、券回退），保证订单不悬空；允许未出库三态（`pending_payment` 已收款 / `pending_print` / `pending_outbound`）。**锁序**：订单（`FOR UPDATE`）→ 取号（`document_sequence`）→ 退款单（INSERT）→ 订单条件更新（`close_refunded_before_outbound`）→ 预留释放（`InventoryFacade::release`）→ 纸单/打印任务 → 配送任务；与「订单 → 任务」总方向一致，不构成环。
- **P2-R1（上传落盘清理）**：`upload_file` 改为「写临时文件 `upload/tmp/*.tmp` → 入库 + 审计 → rename 到最终 key → 提交」，任一步失败都删除临时/最终文件（`finalize_upload` 收口，提交失败与业务失败两分支都有单测）；上传前顺带清理历史孤儿（超过 1 小时的临时文件、无库行且超过 24 小时的落盘文件），失败只告警不阻断。
- **P2-R2（上传授权项 / 限频 / 配额 / 幂等）**：授权项 `file.upload`（员工与业务员必需；客户与配送员自助上传不受限；0017 迁移给存量权限组补授权）；按身份固定窗口 60s 10 次（429）；按上传人 24h 配额 200 个 / 200 MiB（422），**配额判定前对上传人加事务级咨询锁** `pg_advisory_xact_lock(1663002624, user_id)`（上传事务内，先于配额读取，防并发超额）；可选 `Idempotency-Key`（同键同参重放首次结果、不重复落库落盘，同键异参 409）；请求体 > 6 MiB 由路由 body limit 返回 413（已入契约）。
- **P2-3（采购凭证 / 退货证据附件归属）**：建单前校验附件存在、私有、未被其它单据占用且为本人上传（他人附件 403）；建单后经 `InvoiceFacade::claim_file_for_owner` 条件更新归属到本单据，0 行即 422 整体回滚；采购模块不直接写 `files`（R2）。
- **G4（结算付款进资金事务）**：提成/配送费结算付款统一在 `funds.rs` 的 `pay_settlement` 里用 `begin_funds()` 开；门面只暴露 `SettlementFacade::mark_commission_paid_in_funds` / `mark_delivery_fee_paid_in_funds` / `insert_settlement_payment_in_funds`（只接受 `&mut FundsTx`），非资金版已从 trait / 门面 / 适配器三层删除，架构断言守住；锁序沿用 M4-06「结算单（`FOR UPDATE`）→ 取号 → 付款记录 → 审计」。
- **M4-09 PC 页面**：新增 `/aftersales`、`/invoices`、`/purchase`、`/stock-ops`、`/settlement` 五个后台页面（列表 + 详情/状态迁移动作），页面逻辑拆到可单测的 `.ts` 模块；R12 口径落到页面：路由 `meta.permission` + 页面内 403 提示（后端判定为准）、成本列按 `can_view_cost` 且 `cost.view` 双条件渲染、金额一律 `utils/money.ts`、409 读顶层 `current_status`/`allowed_actions` 提示后刷新、导出按钮按 `export.execute` 独立授权显示。

**M4-10 登记（2026-12-21，小程序售后入口 + PC 代客发起 + 举证附件）**：

- **迁移**：零迁移（`EXPECTED_SCHEMA_VERSION = 17` 不变）。
- **跨模块读（R2）**：售后响应回读举证文件 id 经 `InvoiceFacade::list_files_by_owner`（`files` 表写主权归附件/发票模块），`AfterSaleWorkflow` 注入 `InvoiceFacade` 门面，不碰 `files` SQL；售后详情附带退款摘要经 `RefundExecutionFacade::latest_for_after_sale`（只读）；`allowed_actions` 与 409 顶层同源（`after_sale_allowed_actions`）。
- **举证认领（P1-3 / 复评 B1）**：`bind_proof_files` 为**条件更新**（`WHERE id = ANY($1) AND visibility='private' AND (created_by IS NULL OR created_by = ANY($3)) AND (owner_id IS NULL OR (owner_type='after_sale_proof' AND owner_id=$2))`）+ `rows_affected` 必须等于文件数，少一行即 422 整体回滚；`$3` 为允许的上传人 users.id 集合 = acting customer（或客户本人）与当前会话 user（客服代客发起可用自己会话上传的凭证）；并发抢同一文件只成一单（不再先 `SELECT count(*)` 再无条件 `UPDATE`）。
- **客诉代发起（复评 P2-2）**：`is_complaint` 请求缺省（`None`）时员工代客发起按 `true`（U129）、客户恒 `false`；显式 `false` 按 `false` 落库；客户传 `true` 422；PC 勾选框缺省勾选并真正传请求体。
- **U144 附件鉴权**：`GET /files/{id}` 的 `after_sale_proof` 分支沿用既有口径——本人客户 200、他人 403、员工需 `after_sale.view/manage/receive` 之一且命中仓库/客户归属/近 N 月；证据由真库用例覆盖（四向鉴权 + 并发认领）。
- **锁序（R3）**：本片不新增多行锁；提交售后沿用「订单（`FOR UPDATE`）→ 售后单 / 举证文件条件更新」；`files` 认领是单行条件更新，不引入新的锁环。
- **前端约定**：`allowed_actions` 来自售后响应并用于驱动按钮（小程序详情撤回、PC 售后行内动作），缺失时回退状态闭集；`refund_cent` 三处统一 `>= 1` 分（后端 `< 1` 即 422 / 契约 `minimum: 1` / 表单校验 `≥ 0.01 元`，0 元售后不允许，1 分可走完审核/收货/发起退款）；小程序 403 业务码只页面内提示不登出，409 读顶层 `current_status` + `allowed_actions`，422 按 `details[].field` 定位；上传与提交均带 `Idempotency-Key` 并复用（失败重试同键，403/409/422 换键）。
- **归属**：U129（PC 代客发起）与 U144（客户自助 + 举证附件）并入本片；U135 / U137 / U185 留给 M4-11。

**M5-00 登记（2026-12-21，方案与契约底座 + 定向发券批次；含复评修复与 M5-00b 预览）**：

- **迁移**：零迁移（`EXPECTED_SCHEMA_VERSION = 17` 不变）；复用 0001 的 `coupon_batches` 与 `coupon_instances(source='directed', batch_id)`；M5 后续切片迁移从 `0018` 起（见 `docs/M5-方案与验收用例.md` D-M5-01）。
- **锁序（R3）**：定向发放 = 取号（`document_sequence` 前缀 `FF`，与其它前缀不共享行锁）→ `coupons`（`FOR UPDATE`）→ `coupon_batches`（INSERT）→ `coupon_instances`（INSERT，成功客户按 id 升序）；撤回 = 无锁读批次取 `coupon_id` → `coupons`（`FOR UPDATE`）→ `coupon_batches`（`FOR UPDATE`）→ `coupon_instances`（`available → void` 条件更新）。与自领（`coupons` → `coupon_instances`）同向，不构成环。
- **业务口径（D-M5-02…D-M5-08）**：目标三选一——`customers`（显式名单，去重后 ≥1，不存在 id 422）、`level`（`target_ref`=等级 id，命中该等级且 `approved`）、`group`（`target_ref`=分组名，命中该分组且 `approved`）；空目标 422；券必须 `active`、未过期且已配置适用等级（未启用 409 顶层券状态 + `coupon_status_actions`，过期/未配等级 422）；容量校验 `remaining_qty >= target_count` 否则 422；**失败枚举（复评 B1）**：非 `approved`、客户等级不在券 `coupon_levels` 适用等级内（含未设等级）、或该券在该客户名下（不含 `void`）已达 `per_user_limit` → 计 `fail_count`（不生成实例）；成功者生成 `directed` 实例；**Q08 ① 整批预扣**：`remaining_qty -= target_count`、`issued_qty += success_count`，`deducted_qty = target_count`；恒等式 `success_count + fail_count = target_count = deducted_qty`；`success_count` 溢出 422 不静默兜底；定向发放不受 `claim_start_at/claim_end_at` 约束（仅自领受领取窗口约束）。
- **撤回 Q08 ①**：`available → void`（写 `void_reason`、计 `voided_instances`）、`occupied` 不动（`occupied_skipped`）、`used` 不动（`used_untouched`）、`expired` 不动且不计数（对账回 `coupon_instances` 按状态聚合）；**只回补失败名额**：`restored_qty = fail_count`、`remaining_qty += restored_qty`（`issued_qty` 不变）；`withdrawn_at` 置位、`status` 派生 `issued|withdrawn`；同键同参重放首次 200；换键重复撤回 409 顶层 `current_status='withdrawn'` + 空 `allowed_actions`（不得二次回补）；全流程同一事务。`void` 不计入每人限领（撤回后同批客户可重发；自领计数同步排除 `void`）。
- **幂等与审计**：`POST /admin/coupon-batches`（`coupon_batch.issue`，201 首次 / 200 重放）与 `POST /coupon-batches/{batch_no}/withdraw`（`coupon_batch.withdraw`，200 重放）均 `Idempotency-Key` 必填，按 `(scope,key,actor_identity_id)` 隔离、同键异参 409；审计 `coupon_batch.issued` / `coupon_batch.withdrawn` 只追加（`object_type='coupon_batch'`，撤回审计含 reason 与四个计数）。
- **R12 授权口径**：复用 `marketing.view`（列表/详情）与 `marketing.edit`（发放/预览/撤回）；营销配置为 **R12 全店，不受仓库维度约束**（无仓库/客户归属/时间四维过滤）；`customer_target` 仅做角色门禁，入口仍逐端点校验授权项、未授权 403，不依赖前端隐藏；响应不含成本字段。**治理提示**：`marketing.edit` 仅授予总部营销角色，不随门店/仓库角色授予；M5-01 装修以 `marketing.decorate` 分离。M5-00 不新增授权项。
- **M5-00b 只读预览（U211）**：`POST /admin/coupon-batches/preview`，入参与发放一致、无幂等键；权限同发放（`marketing.edit`；**R12 全店，不受仓库维度约束；`customer_target` 仅做角色门禁**；无权限 403）；**只读**：不加锁、不取号、不写库/实例/批次、不写业务审计（403 安全审计保留）、不占名额；券不存在 404 / 未启用 409（顶层 `current_status` + `allowed_actions`）/ 过期或未配置适用等级 422（`coupon_id`）/ 目标非法 422 与发放同定位；返回 `target_count`（命中人数）、`expected_issue_count`、`skip_status_count`/`skip_level_count`/`skip_limit_count`/`skip_total_count`（分类优先级：非 approved → 等级不符/未设等级 → 达限领不含 void → 预计发放）、`remaining_qty`、`required_qty=target_count`（整批预扣）、`sufficient`、`shortage_qty`；契约新增路径与 `CouponBatchPreview`，`contracts/check.mjs` 校验；PC 发放对话框先预览展示命中/跳过/预计券量与余量是否足够，未预览或余量不足禁用「确认发放」，403/409/422 按既有口径提示；自领契约注明 `void` 不计每人限领。
- **前端与契约**：契约新增 `GET/POST /admin/coupon-batches`、`GET /admin/coupon-batches/{batch_no}`、`POST /admin/coupon-batches/preview`，沿用 `POST /coupon-batches/{batch_no}/withdraw` 并补 403/404/422；`CouponBatch` 增 `target_ref`；新增 `CouponBatchPreview`；`contracts/check.mjs` 增 M5 路径/字段核对。PC `CouponListView.vue` 增「定向发放批次」区（列表/筛选/新建发放含只读预览门槛/撤回二次确认，表单逻辑拆 `couponBatches.ts` 可单测）；小程序「我的券」已按 `source='directed'` 显示「定向发放」标识（M2 既有实现，本片复核）。
- **验收**：真库 `crates/app/tests/m5_00_coupon_batches.rs`（9 条：U191–U196 + 复评 B1 等级过滤/真实下单核销 + P3 void 不计限领/撤回重发 + M5-00b U211 只读预览（含取号/幂等键快照零消耗）+ P3 等级边界/全部不符；fail-closed，CI `M5-00 定向发券批次（真库）` 单列步骤 `--include-ignored`）；`admin` `couponBatches.test.ts`（8 条）+ `CouponListView.test.ts`（16 条 mount 组件测试，含预览/表单变更失效/预览 403/撤回 403 与空原因 422）；夹具保存并在最后释放时恢复 `shop_settings` 支付开关（P3-3）；M5 方案 §9 上线前门禁与 §10 delivery-plan 对照已登记（发券预览由 M5-00b 实现；名额口径保持 Q08 ① 整批预扣 + 撤回回补失败名额）。

**M5-01 登记（2026-12-21，营销装修：微页面/版本/组件 + Banner/导航/弹窗；含复评修复）**：

- **迁移**：`0018_marketing_decoration.sql`（7 表：`pages`/`page_versions`/`page_components`/`banners`/`nav_items`/`popup_ads`/`materials`；`page_versions` 部分唯一索引 `ux_page_versions_published` 保证同页最多一版 `published`；`page_components` 类型闭集、`(version_id, sort_no)` 唯一、`config` JSON 对象且 `pg_column_size <= 65536`；运营位时间窗/链接 CHECK；`materials.file_id` 唯一）。`EXPECTED_SCHEMA_VERSION = 18`；空库/0017→0018 升级/二次幂等断言、`0018_marketing_decoration_assert.sql` 与 `m5_01_marketing_decoration` 真库步骤已入 CI。`materials` 表本片只建表，`/admin/materials` 接口与 U200 归 M5-02。
- **锁序（R3）**：微页面保存草稿/发布/回滚/下线 = `pages`（`FOR UPDATE`）→ `page_versions`（发布：旧 `published` 置 `archived` → 当前 `draft` 置 `published`；回滚：**先**把旧 `published` 与遗留 `draft` 一并置 `archived`（遗留草稿 superseded），再复制目标版本内容生成新版本 `N+1` 并置 `published`，避免撞部分唯一索引与版本倒退；保存草稿：覆盖或新增 `draft` → 组件 DELETE/INSERT）；组件引用校验在事务内只读 `products`/`categories`/`coupons`；Banner/导航/弹窗 = 单行 `FOR UPDATE` → 条件更新（`WHERE id=$1 AND status=$2`，0 行即 409）；不触碰订单/库存/资金，不取号（发布/回滚幂等键走 `idempotency_keys`）。
- **权限（R12）**：新增授权项 `marketing.decorate`（与 `marketing.view/edit` 分离），覆盖 14 个端点（列表/详情/写）；**R12 全店，不受仓库维度约束；`customer_target` 仅做角色门禁**；未授权 403（含只读列表/详情），不依赖前端隐藏；响应不含成本字段。
- **业务口径**：版本状态 `draft → published → archived/offline`，已发布/归档/下线版本内容只读；保存草稿无草稿时新增版本 `N+1`；发布要求存在 `draft`（无则 409 顶层 `current_status` + `allowed_actions`）；回滚目标须为 `archived`/`offline`（`draft`/`published` 409 平铺），复制为新版本 `N+1` 并发布；下线无 `published` 409；草稿不对外（`/home-layout`、`/pages/{slug}` 小程序只读展示归 M5-02）。组件 1–50 个、类型闭集 `banner/notice/product_grid/category_grid/coupon_grid/rich_text/image`、`sort_no` 版本内唯一且 > 0、`config` 须 JSON 对象且序列化 ≤ 64 KiB；`ref_ids` 每组件 ≤ 100 且去重（升序）后入库；`product_grid`/`category_grid`/`coupon_grid` 的 `ref_ids` 非空且引用对象存在：商品 `status='on'`、分类 `hidden=false`、券 `status='active'` 且 `valid_to > now`；组件内文件引用（`config.file_id`/`config.image_file_id`、`image` 组件 `ref_ids`）仅允许 `visibility='public'` 的公开文件（私有/不存在 422；当前无公共上传路径，提示与契约写明由 M5-02 `/admin/materials` 提供）；错误 422 定位 `details[].field=components[i].xxx` 与 `details[].index=i`。**发布版本号单调（复评 P2-2）**：待发布 `draft` 须为页内最新版本且不低于已发布版本号，否则 409 平铺（`allowed_actions=["save_draft"]`）；回滚归档遗留草稿后再发布旧草稿因无草稿 409。同名 slug 冲突（顺序与并发、含 DB 唯一约束 23505）统一 **422 `VALIDATION_FAILED` + `details[].field=slug`**（不得把非状态值写入 `current_status`）。运营位：`link_type` 闭集 `none/page/product/category/coupon/url`（非 none 必填 `link_ref`，url 须 `http(s)://`）、`sort_no >= 0`、`end_at > start_at`、`enabled` 且 `end_at <= now` 422 `end_at`、`image_file_id` 仅允许 `visibility='public'` 的公开文件（新建/编辑/上线前复核，私有或不存在 422 `image_file_id`；列表/详情读取按同一规则过滤为非公开返回 `null`）；编辑接口只改内容不改状态（夹带状态变更 409 `allowed_actions=["set_status"]`）；`/status` 状态机同状态重复设置 409 顶层 `current_status` + `allowed_actions=[另一状态]`。
- **幂等与审计**：发布 `Idempotency-Key` 必填（`page.publish`）、回滚必填（`page.rollback`），按 `(scope,key,actor_identity_id)` 隔离：同键同参重放首次 200 且不新增版本，同键异参 409；失败回滚不落幂等键。审计只追加：`page.created`/`page.draft_saved`/`page.published`/`page.rolled_back`/`page.offlined`/`decoration.draft_superseded`（`object_type='page'`）与 `banner|nav_item|popup_ad.created/updated/status_changed`。
- **契约与前端**：`contracts/openapi.yaml` 新增 14 条路径与 `Page`/`PageVersion`/`PageComponent`/`PageComponentInput`/`DecorationSlot` schema；`contracts/check.mjs` 校验路径/字段/口径标记。`contracts/check.mjs` 汇总输出纳入 M5-01。PC 新增 `/marketing/decoration`（路由与菜单 `marketing.decorate`）：微页面列表/新建/编辑草稿/发布/下线/回滚版本 + Banner/导航/弹窗列表/新建/编辑/上下线；403 展示无权限提示、409 按顶层 `current_status`/`allowed_actions` 提示并刷新列表、422 按 `details` 定位（含 `components[i].xxx`）；发布/回滚每次生成幂等键。
- **并发（复评 P2-1）**：发布/回滚/下线均以 `pages FOR UPDATE` 串行：同页两个不同幂等键并发发布 → 恰一 200、一 409（`published` 恒 1、版本只 +1）；并发下线 → 恰一 200、一 409；并发回滚 → 串行生成版本号单调的新 `published`（不靠唯一索引 500 兜底）。
- **验收**：真库 `crates/app/tests/m5_01_marketing_decoration.rs` 7 条（U197 版本不可变/同页唯一 published/发布回滚下线/幂等/409 平铺/审计；U197b 回滚归档遗留草稿 `decoration.draft_superseded` 与发布单调；U198 组件闭集/引用存在且启用/排序重复/422 定位/草稿不对外/config 64 KiB/ref_ids 去重与上限/私有图片负例；U199 Banner/导航/弹窗状态机/时间窗/排序/越权 403/停用项过滤/公开图片校验与读取过滤/审计；P2-1 并发发布与并发下线/回滚；P3 并发同名 slug 422）；`admin` `decoration.test.ts` 7 条 + `DecorationView.test.ts` 12 条 mount（含 422 `components[i].xxx` 与 slug 重复 422）；本地 `0018` 行为断言通过。**Out**：`/admin/materials` 与 U200、公共素材上传路径（M5-02）、小程序展示与 U201（M5-02）、微页面乐观锁与 `link_ref` 目标存在性校验（记录到 M5-02，不扩围）；不部署、不接真钱、不接真微信。

**M5-02 登记（2026-12-21，公共营销素材上传 + materials CRUD + 小程序公开展示）**：

- **迁移**：零新迁移（复用 `0018` 的 `materials` 与 7 表；已合并的 `0018` 不改；`EXPECTED_SCHEMA_VERSION = 18`）。64 KiB 边界对齐沿用 0018 `page_components.config` CHECK `pg_column_size(config) <= 65536`：模块层仅校验 JSON 对象，适配器在事务内用同一表达式 `SELECT pg_column_size($1::jsonb) <= 65536` 校验并 422（边界 65536 可入、65537 422，不落 500）。
- **锁序（R3）**：素材上传沿用 M4-09 配额咨询锁（`lock_upload_quota(uploader)`，先于配额读取）→ `files` INSERT（public）→ `materials` INSERT（`file_id` 唯一兜底）；素材删除 = `materials`（`FOR UPDATE`）→ `files`（`FOR UPDATE`）→ 引用计数（banners/nav_items/popup_ads 不受 status 限制 + page_components 全部版本，含嵌套 config 任意层级 `file_id`/`image_file_id`/`ref_ids` 的 `jsonb_path_query` 递归扫描）→ 0 引用才 `materials` DELETE → `files` DELETE（仅 `visibility='public'` 且 `owner_type/owner_id` 为空），提交后清理磁盘；绑定侧运营位 `ensure_public_file` 与组件写入校验对 `files` 行加 `FOR KEY SHARE`（按 id 升序）与删除互斥；运营位写入/公开文件删除的 `23503` 统一映射 422（不落 500）；不触碰订单/库存/资金；`/home-layout`、`/pages/{slug}` 只读不加行锁。
- **R2 口径**：`files` 写主权仍在 invoice 模块（`InvoiceFacade::insert_public_file` / `delete_public_file`）；营销只经 `InvoiceFacade` 读写公开文件与配额，不直接写 `files`。
- **权限与审计（R12）**：`/admin/materials` 全部端点校验 `marketing.decorate`（R12 全店，不受仓库维度约束；`customer_target` 仅做角色门禁；未授权 403）；小程序 `/home-layout`、`/pages/{slug}` 仅客户会话可读（匿名 401、非客户 403；公共内容全店只读）。审计只追加：`material.created`（含 file_id/name/kind/mime/size/sha256/visibility=public）、`material.updated`、`material.deleted`。
- **公共素材上传**：`POST /admin/materials?name=&kind=` 请求体为原始字节；`image` 仅 `image/png`/`image/jpeg`，`file` 另允许 `application/pdf`；魔数必须匹配；单文件上限 5 MiB（恰好 5 MiB 可入；请求体 >5 MiB 路由层 `DefaultBodyLimit` 直接 413，用例层 422 兜底）；`uow.begin()` 成功后才写临时文件（begin 失败不留 tmp；既有 `/files` 上传同改）；沿用 `file.upload` 限频（60s 10 次，429）与 24h 配额（200 个 / 200 MiB）；`Idempotency-Key` 必填（`material.create`，按 actor 隔离，首次 201/重放 200/异参 409，失败回滚不落键）；写入 `files.visibility='public'`（归属上传人）+ `materials`；产物可被 M5-01 运营位/组件引用。
- **素材 CRUD 与删除保护**：列表（kind 筛选/倒序分页）、详情、改名/改类型（`kind=image` 须图片文件，否则 422 `kind`）、删除（仍被 Banner/导航/弹窗 `image_file_id` 或页面组件任意层级 `config.file_id`/`config.image_file_id`/`ref_ids`（含嵌套对象/数组）或 `image` 组件顶层 `ref_ids` 引用 → 422 `details[].field=material_id`；成功同事务删 `materials` + 未归属公开 `files` 行并清理磁盘）。嵌套 config 写入同样递归校验公开文件（422 定位 `components[i].config.<path>`）。
- **文件读取**：`GET /files/{id}` 私有附件仍按资源主体 + 四维范围；`visibility='public'` 且未绑定单据主体的公开营销素材任意已认证主体可读（匿名 401）；文件转 private 后立即 fail-closed 403。
- **小程序读取与 sanitize 契约**：`GET /home-layout` 返回启用且 `start_at <= now < end_at` 的 Banner/导航/弹窗（`sort_no,id` 升序；图片仅公开否则 null）+ 已发布微页面摘要；`GET /pages/{slug}` 仅 `pages.status='published'` 且有 published 版本时返回，草稿/下线/归档/不存在 404（不泄露草稿存在性）；**页面标题/摘要标题/组件标题按纯文本清洗（去 HTML 标签）**。服务端按组件类型白名单清洗 config：`rich_text`/`notice` 仅 `text` 纯文本（去 `<...>` 标签/控制字符，≤2000 字符，小程序用纯文本节点渲染、不解析 HTML）；`banner` 仅公开文件引用与 `link_type`/`link_ref`；`image` 仅公开文件引用与 `alt`，`ref_ids` 仅公开文件 id；网格仅 `columns`（1–6）；未知键不返回。组件内非公开文件（含嵌套 config 任意层级 `file_id`/`image_file_id`/`ref_ids`）在后台读取（递归移除/清空引用，不清洗文本）与公共渲染（白名单 + 纯文本）均过滤。
- **M5-01 遗留收口**：回滚响应 PageRollbackResult 增加 `superseded_draft_version_ids`（PC `rollbackSuccessMessage` 提示列出被归档草稿版本）；组件 config 内非公开文件读取过滤；64 KiB 边界精确一致（见上）。
- **契约与前端**：契约新增 `/admin/materials`（GET/POST）、`/admin/materials/{material_id}`（GET/PUT/DELETE）、`/home-layout`、`/pages/{slug}` 与 `Material`/`HomeLayout`/`PublishedPage`/`PublishedComponent`/`PageRollbackResult`；`GET /files/{id}` 增公开素材口径；`contracts/check.mjs` 汇总纳入 M5-02。admin `/marketing/decoration` 增「素材库」页签（上传/列表/编辑/删除，403/409/422 既有口径）、**素材选择器**（装修页 Banner/导航/弹窗图片字段与微页面编辑对话框：按 `kind=image` 筛选、带会话头缩略预览、选中回填 `image_file_id` 或自动追加 `image` 组件 JSON，无需手抄 file_id）与回滚提示；miniprogram 新增 `utils/marketing.ts`、`pages/marketing/home/index`（首页布局/降级）与 `pages/marketing/page/index`（微页面纯文本渲染/404 降级），首页入口「活动首页」。
- **验收**：真库 `crates/app/tests/m5_02_marketing_display.rs` 4 条（U200 上传校验/权限/幂等/公开下载/CRUD/引用删除 422 + 5 MiB 整边界与 >5 MiB 413 + **端到端：公共素材上传 → M5-01 Banner/微页面绑定 → 发布 → 小程序 `/home-layout`+`/pages/{slug}` 可见并可下载**；U201 首页时间窗与停用过滤、草稿不泄漏、sanitize、标题纯文本、401/403、下线/回滚、非公开文件读取/下载过滤；M5-01 遗留：64 KiB 精确边界 `pg_column_size=65536/65537`、回滚响应 `superseded_draft_version_ids` 与 `decoration.draft_superseded` 审计；P2-1 并发绑定 vs 删除恰一成功/一 422/无悬挂 JSON 引用 + 嵌套 config 写入负例/删除扫描/draft·published·archived 与 Banner·导航·弹窗·组件三类字段覆盖/嵌套读过滤）；CI `M5-02 营销素材与小程序展示（真库）` 单列步骤；admin `decoration.test.ts` 10 条 + `DecorationView.test.ts` 17 条 mount（含素材选择器）；miniprogram `tests/marketingPages.test.mjs` 8 条（总计 68 条）；`0018` 断言与契约校验通过。**Out**：通知/报表/归档/工作台（M5-03–M5-05）；微页面乐观锁、`link_ref` 目标存在性校验、素材 CDN/自由拖拽编辑器记录为后续项；不部署、不接真钱、不接真微信。

**M5-03 登记（2026-12-21，通知中心与订阅 · 本地适配器；含 M5-02 两条 P3 前置收口）**：

- **M5-02 P3 前置**：并发「保存草稿绑定 vs 删除素材」改为可控延迟双分支（测试事务占锁 materials/pages 行），断言保存胜出（文件仍在、删除 422 `material_id`）与删除胜出（保存 422、无悬挂 JSON）；补 `config.image_file_id` 专项删除拦截与嵌套私有路径定位。另两条 P3：`config` 保留键（file_id/image_file_id/ref_ids）已在 PC 编辑器提示与方案写明；素材选择器并发缩略图上限/`revokeObjectURL` 记录为后续性能项。
- **迁移**：`0019_notification_center.sql`：`notifications` 节点 CHECK 扩 9 节点 + `read_at` + `ix_notifications_customer_page`；`notification_untouched` 节点 CHECK 9 节点；`notification_templates`（node PK/title 1..100/body 1..500）；`notification_settings`（单例 id=1：inapp_enabled/subscribe_enabled/gateway_mode success|failure|disabled）；`customer_subscription_preferences`（PK customer_id+node，subscribed、authorized_at 授权留痕）；`notification_send_attempts`（notification_id/customer_id/node/order_id/gateway/status sent|failed|untouched/reason/dedupe_key UNIQUE）；`EXPECTED_SCHEMA_VERSION = 19`；CI 空库/0018→0019 升级/二次幂等断言 + 0019 行为断言 + M5-03 真库步骤。
- **节点闭集（9）**：order_submitted、payment_succeeded、outbound_created、delivery_assigned、delivery_started、order_signed、after_sale_updated、refund_result、coupon_arrived；生产者：既有 5 节点 + delivery.assigned（已有事件）+ 售后审核/收货入队 `after_sale.updated` + 退款成功入队 `refund.succeeded` + 领券入队 `coupon.arrived`；`worker.rs` HANDLED_EVENTS 15（日志 5 + 通知 10）。
- **消费与订阅（R3/不阻断；含复评 P2-1/P2-2）**：outbox 认领后独立事务写 `notifications`（站内 `sent`，`inapp_enabled` 开关；重复 `dedupe_key` 早退不重复尝试/留痕）+ `notification_send_attempts`（**无论站内开关，先按 `dedupe_key` 插入 `pending` 占位，`ON CONFLICT DO NOTHING` 失败即重复消费直接跳过网关**，再调用网关并回填 `sent/failed/untouched` + reason；人工重发独立 `resend:{id}:{actor}:{key}` 占位）+ 非 sent 时 `notification_untouched`（NULL order_id 也按客户+节点幂等）；**P2-2（V4 接真网关前硬门禁）**：当前本地适配器无外部 IO，`deliver_node`/`resend` 的网关调用仍在消费事务内（事务提交前），并未做到「事务外发送/不持数据库连接」；接真实微信订阅网关前必须改为事务外发送或二级 outbox（消费事务只写站内/占位，提交后调网关并回填/重试），确保不持 DB 连接、不回滚业务事务；本地适配器不访问外网；`gateway_mode=success/failure/disabled` 驱动本地适配器；未触达原因闭集 `not_authorized`/`no_subscription`/`subscribe_disabled`/`gateway_disabled`/`send_failed`；模板按 `{{payload字段}}` 覆盖内置默认文案；订阅意向订阅时写 `authorized_at`。
- **P3 记录（M5-03 复评，不扩围）**：① 模板字段白名单/二次替换；② `delivery.assigned` 改派后客户因 dedupe_key 收不到新通知；③ `read_at` 上线前历史通知全未读；④ 0019 断言未真实触发发送记录 23505/旧行迁移；⑤ 人工重发只能手输 ID；⑥ 定向发券未产生 `coupon.arrived`；⑦ 小程序消息中心只拉首 50 条。
- **权限与审计（R12）**：新增授权项 `notification.manage`（模板/开关/重发）；**R12 全店，不受仓库维度约束；`customer_target` 仅做角色门禁**；未授权 403。客户通知中心/已读/订阅意向仅客户本人（跨客户已读 403；仅展示 `user_id IS NULL` 站内通知；匿名 401）。写必填幂等键：`notification.read`、`subscription.preference.update`、`notification.template.upsert`、`notification.settings.update`、`notification.resend`（均按 actor 隔离，同键同参重放同响应，同键异参 409）。审计只追加：`subscription.preference_updated`、`notification.template_updated`、`notification.settings_updated`、`notification.resent`；不触碰订单/库存/资金。
- **契约与页面**：契约新增 7 条路径（客户通知中心/已读/订阅意向；后台模板 GET/POST/PUT{node}/开关 GET/PUT/重发）与 `NotificationItem`/`NotificationPreference`/`NotificationTemplate`/`NotificationSettings`/`NotificationResendResult`；`check.mjs` 3h。PC `/notifications/config`（`notification.manage`：开关/本地网关模式/模板编辑/人工重发；菜单「通知设置」）；小程序 `pages/notifications/index`（消息中心：列表/未读/标记已读/9 节点订阅开关）与首页入口「消息中心」。
- **验收**：真库 `crates/app/tests/m5_03_notification_center.rs` 2 条（U202+U203 九节点触发与去重/模板/开关/订阅五路径/发送记录/审计/领券 coupon.arrived outbox 端到端；U204 通知中心分页未读/本人隔离/跨客户 403/已读幂等/订阅留痕/后台 403/模板/开关/重发幂等与失败未授权/审计）；`m3_12_notify.rs` 计数同步 `delivery_assigned`（U73=1、U78=3、U79=4，未触达同增）；`m5_02_marketing_display` 4 条（含双分支并发与 image_file_id 专项）回归；admin `NotificationSettingsView.test.ts` 5 条（全量 28 文件 252 条）、miniprogram `notificationsPage.test.mjs` 4 条（总计 72 条）；`0019` 断言与契约校验通过（P2-1 新增关站内重复消费真库断言）。**Out**：真实微信订阅网关（V4）；通知导出/统计（M5-04）；素材选择器并发缩略图/object URL revoke（后续性能项）；不部署、不接真钱、不接真微信。

**M5-04 登记（2026-12-21，经营报表与异步导出）**：

- **迁移**：`0020_report_daily_and_export.sql` 4 表：`report_daily_orders` / `report_daily_stock`（`UNIQUE (business_date, warehouse_id)`）、`report_snapshots`（只追加；唯一表达式索引 `ux_report_snapshots_period (report_type, period_start, period_end, (COALESCE(warehouse_id, 0)))`；对 `b2b_app` 收回 `UPDATE`/`DELETE`）、`export_jobs`（`job_no` 唯一、`export_type`/`status` 闭集 `pending|running|succeeded|failed`、`status='failed'` 必须非空 `error`、`file_id` 外键 `files`、`processing_at` 处理时间戳与 `ix_export_jobs_running` 部分索引）；`EXPECTED_SCHEMA_VERSION = 20`；CI 增空库/0019→0020 升级/二次幂等断言、0020 行为断言与 `m5_04_reports_export` 真库步骤。0020 于 M5-04 合并前按复评增量修订（未合并前可改，合并后不得再改）。
- **报表口径（D-M5-13/U205）**：日订单按 `(placed_at AT TIME ZONE 'Asia/Shanghai')::date` + 仓库聚合（排除 `cancelled`）：`order_count`、`gross_amount_cent`、`discount_cent`、`net_received_cent = SUM(paid_cent + collected_cent - refunded_cent)`、`refund_cent`；`sale_cost = GREATEST(SUM(已确认销售出库 total_cost) − SUM(售后退款/关闭且 restock_qty>0 的回库 restock_value), 0)`（numeric(28,8) 元）；`gross_profit = net_received_cent/100 − sale_cost`（净收分转元）；日库存按 `(created_at AT TIME ZONE 'Asia/Shanghai')::date` + 仓库聚合 `stock_movements.qty_delta <> 0`：`in_qty = SUM(GREATEST(qty_delta,0))`、`out_qty = SUM(GREATEST(-qty_delta,0))`、`net_qty = SUM(qty_delta)`，`closing_qty` / `closing_cost_value` 为按仓库按日累计（成本金额取权威流水 `COALESCE(amount_delta, unit_cost × qty_delta)`，下限 0；与 `stock_balances.cost_value = SUM(amount_delta)`、`on_hand = SUM(qty_delta)` 恒等，覆盖入库/出库/退货回补/报损），只输出有流水日期；重建同事务覆盖写（可重复执行）；日期区间最大 366 天。
- **快照与不可变（U206）**：`report_snapshots` 只追加；**快照维度与唯一索引统一 = 报表类型 + 仓库（`warehouse_id IS NOT DISTINCT FROM`，`NULL` 为全店独立维度）+ 期间**：不同仓库同期间可各自确认快照，同仓库重叠期间 409 平铺 `current_status='confirmed'` + 空 `allowed_actions`；区间重建覆盖该期间所有仓库，故区间内存在任意仓库（含全店）已确认快照且期间重叠时重建一律 409 平铺；并发确认由按报表类型事务级咨询锁串行化 + 唯一索引 23505 仍兜底同一 409；不存在的 `warehouse_id` 触发 FK 23503 统一映射 422 `VALIDATION_FAILED` + `details[].field=warehouse_id`（不落 500）；同键重放返回同快照；快照保存确认时全量行 `payload` 与汇总（日库存 `total_sale_cost` 为期末成本合计、`total_gross_profit=0`）；幂等 scope `report.rebuild` / `report.snapshot.confirm`（按 `(scope,key,actor)`）；审计 `report.rebuilt` / `report.snapshot_confirmed`。
- **成本双条件与 R12**：成本/毛利字段（报表 `sale_cost`/`gross_profit`/`closing_cost_value` 与快照 `total_sale_cost`/`total_gross_profit`/payload 成本键）仅当 `cost.view` 与权限组 `can_view_cost` **同时满足**时返回字符串，缺一为 `null`（列表带 `cost_visible`，快照 payload 脱敏为 `null`）；授权项独立——`report.view`（报表/快照查询）、`report.manage`（重算/确认快照）、`export.execute`（导出任务与下载）；**R12 全店经营报表**（不受仓库维度约束；`customer_target` 仅做角色门禁），未授权 403；不写订单/库存/资金表。
- **异步导出（D-M5-14/U207）**：`POST /admin/export-jobs` 必填幂等键（`export.job.create`，首次 201 / 重放 200 / 异参 409），`filters` 必填 `date_from`/`date_to`（闭区间）+ 可选 `warehouse_id`；任务 `pending → running → succeeded | failed`；`server.rs` 在配置 DB 时启动 `spawn_export_jobs`（3 秒轮询，`run_export_jobs_once` 每批至多 5 个）；**超时回收与 attempts 上限（复评 P2-3）**：认领时写 `attempts+1`、`started_at`、`processing_at`、`updated_at` 并只认领 `attempts < max_attempts` 的 pending；worker 每轮先 `reclaim_stale_export_jobs`：按 `processing_at`（缺省回退 `updated_at`）超过 `EXPORT_JOB_STALE_SECONDS`（默认 600 秒，env 可配，下限 1）的 `running` 任务，未达 `EXPORT_JOB_MAX_ATTEMPTS`（默认 3，env 可配，下限 1）重置 `pending`（清 `error`/`finished_at`/`processing_at`，写审计 `export.reclaimed`），达到上限转 `failed`（写非空 error + `finished_at`，写终态审计 `export.failed`），回收不重复生成产物；worker 先用短事务 `FOR UPDATE SKIP LOCKED` 认领并提交，再生成 CSV（分页 500 行拉取 + 文本列复用 `crates/workflows/src/csv.rs::csv_text` 防公式注入：首字符 `= + - @`/制表符/回车前置 `'` 再按 RFC4180 引用，数字列原样输出如 `net_qty=-10` 不前置 `'`；成本列按任务创建时 `cost_visible` 决定是否填充），写临时文件后在新事务内 `InvoiceFacade::insert_file`（`files.visibility='private'`、`text/csv`、临时 key `upload/tmp/export-*.tmp`）+ `complete_export_job`（条件更新 `WHERE status='running'`）+ 审计 `export.succeeded` + `promote_stored_file`，提交失败清理临时/最终文件；失败在新事务 `fail_export_job`（`WHERE status IN ('pending','running')`）+ 审计 `export.failed` 并清理文件；`POST /admin/export-jobs/{job_no}/retry` 仅创建人且仅 `failed`（`export.job.retry` 幂等，重置 `pending` 清 `error`/`finished_at`/`processing_at`、`attempts` 保留累加；非 `failed` 或 `attempts` 已达上限的终态 `failed` 返回 409 平铺 `current_status='failed'` + 空 `allowed_actions`，审计 `export.retried`，不产生重复产物）；列表/详情仅本人（非创建人 403/404）；产物下载经 `GET /files/{id}` 仅任务创建人且 `export.execute`（匿名 401、他人 403），`response_mime` 对 `text/csv` 返回 `text/csv; charset=utf-8`；均写审计（`export.created`/`export.reclaimed`/`export.succeeded`/`export.failed`/`export.retried`）。
- **锁序（R3）**：**报表快照期间** = 按报表类型事务级咨询锁 `pg_advisory_xact_lock(1295331380, hashtext(report_type))`（到提交释放，先于重叠检查与写入），串行化同一报表类型的「重叠期间检查 + 快照确认 / 区间重建」，防止不同但重叠期间并发确认绕过唯一索引；同一维度重叠由重叠检查拦截，唯一索引 `ux_report_snapshots_period` 23505 仍兜底映射 409；不新增业务行锁。导出认领/回收 = `export_jobs` 单行 `FOR UPDATE SKIP LOCKED` 条件更新（单任务单行，短事务提交后处理，另开事务写结果）；完成/失败 = `export_jobs` 条件更新 + `files` INSERT（写主权归 invoice 模块，经 `InvoiceFacade::insert_file`，R2）+ 审计，不申请其它业务行锁；导出下载鉴权 `find_file_for_auth` 对 `export_jobs` 只读 `LEFT JOIN`；与既有锁序不构成环。
- **契约与前端**：契约新增 7 条路径（`/admin/reports/daily-orders`、`/admin/reports/daily-stock`、`/admin/reports/rebuild`、`/admin/reports/snapshots` GET/POST、`/admin/export-jobs` GET/POST、`/admin/export-jobs/{job_no}`、`/admin/export-jobs/{job_no}/retry`）与 `ReportPageMeta`/`DailyOrderReportRow`/`DailyOrderReportList`/`DailyStockReportRow`/`DailyStockReportList`/`ReportRebuildResult`/`ReportSnapshot`/`ReportSnapshotList`/`ExportJobFilters`/`ExportJob`/`ExportJobList`；`contracts/check.mjs` 3i。PC 新增 `/reports`（路由不设单一授权项，菜单按 `report.view`/`report.manage`/`export.execute` 任一显示；三页签：报表查询/报表快照/导出任务；`report.manage` 才显示重算/确认快照，成本列按 `cost_visible` 隐藏并提示，409 展示 `current_status`/`allowed_actions` 后刷新，422 定位；导出仅本人列表，失败可重试、成功下载走带会话头 Blob + `saveBlob`）；`reports.test.ts` 4 条 + `ReportsView.test.ts` 9 条 mount + 路由守卫 1 条（admin 全量 31 文件 266 条）。
- **验收**：真库 `crates/app/tests/m5_04_reports_export.rs` 5 条（U205 报表重建/幂等/成本双条件/M4 口径（净收 384.00、销售成本 312.00、毛利 72.00）/日库存累计 + 两 SKU 入库出库退货报损对账 `cost_value = SUM(amount_delta)`；U206 快照只追加/期间唯一/409 平铺/重叠重算 409/非重叠可确认/成本脱敏/审计/不同仓库同期间各自确认/同仓库重叠 409/非法 warehouse_id 422 定位；U207 导出授权 403 不建任务/校验 422/创建幂等/列表详情仅本人/worker 私有 CSV 公式注入转义（`=1+1` 编码、`+A1,` 名称）与成本列隐藏/数字列 `-10` 不前置'/下载鉴权 401·403·200/成功重试 409 不重复产物/失败重试成功与真实失败路径；并发重叠期间快照恰一 200 一 409 且仅落一份；U207b 崩溃 running 超时回收可恢复、600/60 秒阈值可配、attempts 达上限转 failed + 终态审计、超限重试 409、回收不重复产物）；本地 `0020` 空库/升级断言通过；不部署、不接真钱；**P3 记录（不扩围）**：CSV 无 UTF-8 BOM；报表 SQL 时区硬编码 `Asia/Shanghai`（与可配置店铺时区脱节）；已确认期间无更正/重开路径；导出非流式（全量内存 + 只读事务横跨生成）；无产物/任务保留期与取消删除；PC 快照/导出页签无翻页筛选排序且 409 后不刷新快照页签；时区用例判别力/空导出/客户 403 测试缺口；`已取消订单`与 M4 净付款视图理论差异；文档口径（本次已同步修正）；非创建人 403 可枚举、库层未约束 succeeded⇒file_id、重试不清 started_at；日库存 `qty_delta<>0` 漏计纯金额调整流水。**Out/后续**：归档冷表与工作台（M5-05）、G5-4 上线前导出 worker 启停开关、导出排序切换与 C27 10 万行 ≤30s 基准实测、通知数据导出（后续切片）。

**M5-05 登记（2026-12-21，归档冷表与工作台；含复评修复 B1 + P2-1/P2-2/P2-3 + P3-3）**：

- **迁移**：`0021_archive_and_dashboard.sql` 3 表：`archive_batches`（`batch_no` 唯一、`archive_type` 闭集 `orders|stock`、`retention_months`、`cutoff_at`、`status` 闭集 `pending|running|completed|failed`、`failed` 必填非空 `error`、`completed` 必带 `started_at`/`finished_at`、`running` 必带 `processing_at`（`ck_archive_batches_running_processing`）、部分唯一索引 `ux_archive_batches_active (archive_type) WHERE status IN ('pending','running')`（`failed` 不占槽位）、`ix_archive_batches_running (processing_at) WHERE status='running'`）、`archived_orders`（主键 `order_id`，自包含快照含客户名/仓库码名/金额分）、`archived_stock_movements`（主键 `movement_id`，自包含快照含仓库/规格/商品名与 `amount_delta`）；批次不可删除、冷表只追加（对 `b2b_app` 收回 `DELETE` on 批次、`UPDATE/DELETE` on 冷表）；`EXPECTED_SCHEMA_VERSION = 21`；CI 增空库断言、0020→0021 升级步骤、二次幂等、`m5_05_archive_dashboard` 真库步骤与「恢复演练脚本守卫校验（非破坏性）」（`sh -n 0006/0009` + 0021 演练脚本在未确认/非 `b2b_drill*` 库必须拒绝）；工作台只读复用既有表不新建表/视图。
- **归档口径（D-M5-15/U208）**：保留期订单 24 个月、库存流水 12 个月（`cutoff_at = now - retention_months`）；`POST /admin/archive-batches`（`archive.manage`，`archive.batch.create` 幂等，首次 201/重放 200/异参 409）落 `pending`，同类型活跃批次冲突 409 平铺 `current_status` + 空 `allowed_actions`，未授权 403 且不落批次；`server.rs` 配置 DB 时启动 `spawn_archive_jobs`（5 秒轮询，每批至多 3 个；`ARCHIVE_JOB_STALE_SECONDS` 默认 600、下限 1）；worker 短事务 `FOR UPDATE SKIP LOCKED` 认领 `pending → running`（写 `started_at`/`processing_at`）提交后，在 `UnitOfWork::begin_repeatable_read()` 的 REPEATABLE READ 快照事务内复制冷表（`ON CONFLICT (主键) DO NOTHING`，源表按 `placed_at`/`created_at < cutoff_at`）并**只按本批 `batch_id` 的冷行与对应热行按主键**逐字段 + 行数 + 金额/数量校验一致才置 `completed`（`WHERE id=$1 AND status='running' AND processing_at=$2`；写本批 `row_count`/`amount_cent`（订单实付分）/`qty_total`/`cost_total`（库存流水 `amount_delta` 合计）并审计 `archive.batch_completed`），异常整体回滚本批冷表写入并在新事务置 `failed`（非空 `error` + `finished_at` + 清 `processing_at` + 终态审计 `archive.batch_failed`，不半写）；**P2-1 超时回收与手工取消**：worker 每轮先 `reclaim_stale_archive_batches` 把 `processing_at` 超过策略阈值的 `running` 置 `failed`（error `"归档处理超时，已自动回收为失败"`、审计 `archive.reclaimed`），`POST /admin/archive-batches/{batch_no}/cancel`（`archive.manage`、Idempotency-Key 必填、scope `archive.batch.cancel`、`pending|running → failed` error `"手工取消归档批次"`、审计 `archive.batch_cancelled`、completed/failed 409 平铺 `current_status`、404/403/422，同键重放 200）释放活跃槽位；热表数据不删除；**B1 成本双条件**：批次创建/列表/详情/取消响应的 `cost_total` 按 `cost_visible()`（`cost.view` + `can_view_cost` 双条件）返回，缺一为 `null` 并带 `cost_visible`（worker 完成审计保留实际成本）；恢复演练 `scripts/db/0021_archive_restore_drill.sql` 具库名双守卫（`^b2b_drill` 且不含 prod/b2b_dev/b2b_ci/business）+ 显式 `DRILL_CONFIRM=1`（经 `set_config` 传入 DO 块），只读校验已完成批次的冷表行数/数量/金额与批次台账一致，不做恢复写入/删除。冷表查询（`archive.view`，独立授权；**R12 全店**，`customer_target` 仅做角色门禁）：`GET /admin/archive-orders` / `GET /admin/archive-stock` 必须显式 `from`/`to`（YYYY-MM-DD 闭区间、店铺时区业务日转 UTC 半开、≤366 天；缺参 422 `details[].field=from|to`），可选仓库（库存另可选规格）；库存流水成本字段 `unit_cost`/`amount_delta` 按 `cost.view` + `can_view_cost` 双条件（缺一 `null`，带 `cost_visible`）；`archive.manage` 仅批次管理、`archive.view` 不可管批次（互不代替）。
- **工作台口径（D-M5-16/U209）**：`GET /admin/dashboard` 登录员工只读聚合（客户 403、匿名 401；不写业务表/审计、不返回业务明细）；`cards` 仅返回有模块权限项（`order.view` → `pending_print`/`pending_outbound` 与 `metrics`；`delivery.manage` → `pending_delivery`；`after_sale.view|manage` → `after_sale_pending_review`；`refund.execute` → `refund_pending`；无 `order.view` 时 `metrics=null`）；所有计数按订单去重（`COUNT(DISTINCT order_id)`，与源表同范围口径一致）；四维范围：仓库集合（`all_warehouses=false` 且 `warehouse_ids` 为空 fail-closed 全 0）、客户归属（`customer_scope=own` 收敛 `orders.salesperson_id` 或 `customers.salesperson_id=当前身份`）、近 N 月（`months_limit` 过滤订单 `placed_at`）；今日指标按店铺时区今日半开区间排除 `cancelled`：`today_order_count`、`today_net_received_cent = SUM(paid_cent + collected_cent − refunded_cent)`、`today_sale_cost`（已确认销售出库 `total_cost` − 退款/关闭售后回库 `restock_value`，下限 0，numeric(28,8) 字符串）、`today_gross_profit = 净收分转元 − 销售成本`，成本/毛利按双条件（缺一 `null`）。
- **锁序（R3）**：`archive_batches` 单行 `FOR UPDATE SKIP LOCKED` 认领 `pending → running`（短事务提交后执行；活跃唯一索引 23505 映射 409）；冷表复制 + 按本批 `batch_id` 校验 + `running → completed` 在**同一 REPEATABLE READ 快照事务**（条件含 `processing_at=$2` 防回收/取消后被旧 worker 覆盖；失败整体回滚冷表后新事务置 `failed`）；超时回收 `WHERE status='running' AND processing_at < $1` 与手工取消（`fail_archive_batch WHERE id=$1 AND status IN ('pending','running')`）均为单行条件更新；不申请业务行锁、不删热表；批次不可删、冷表只追加；工作台只读聚合不申请写锁；与既有锁序不构成环。新表/索引登记完成。
- **契约与前端**：契约 6 条路径（`/admin/archive-batches` GET/POST、`/admin/archive-batches/{batch_no}`、`POST /admin/archive-batches/{batch_no}/cancel`、`/admin/archive-orders`、`/admin/archive-stock`、`/admin/dashboard`）与 `ArchiveBatch`/`ArchiveBatchList`/`ArchivedOrderRow`/`ArchivedOrderList`/`ArchivedStockRow`/`ArchivedStockList`/`DashboardScope`/`DashboardCard`/`DashboardMetrics`/`DashboardSummary`；`ArchiveBatch` 增 `cost_visible`、`processing_at` 且 `cost_total` 可空；`check.mjs` 3j。PC 新增 `/dashboard` 工作台（卡片/今日指标/成本隐藏提示/403 提示/刷新）与 `/archive` 归档中心（三页签：归档批次/订单冷表/库存流水冷表；创建批次带幂等键与 409 刷新、详情含认领时间、待执行/执行中批次可手工取消（带幂等键）、冷表显式区间校验、403 提示、成本列与批次成本合计按 `cost_visible`/可空隐藏并提示）；菜单「工作台」（`permission: []` 对所有登录员工显示）与「归档中心」（`archive.manage`/`archive.view` 任一）；`archiveCenter.ts` + `dashboard.ts` 纯逻辑、`ArchiveView.vue` + `DashboardView.vue` 挂载测试与路由守卫 1 条（admin 全量 35 文件 285 条）；miniprogram 未改动（72 条）。
- **验收**：真库 `crates/app/tests/m5_05_archive_dashboard.rs` 5 条（同二进制串行，重复运行通过）：U208（权限/客户 403/缺键 422/非法类型 422/创建幂等/活跃冲突 409/worker completed 且本批 `batch_id` 行数与金额一致/冷表自包含且旧数据入冷、近期不入、热表保留/冷查询 422 定位与权限与成本双条件/库存批次 12 月 completed 与本批 qty/cost 一致/**B1 正负例**：manager 无 cost.view 且 can_view_cost=false 创建·列表·详情 `cost_total=null`/`cost_visible=false`，manager_cost 双条件满足可见，manager_flag 缺 can_view_cost 仍 null，客户 403/**P2-2 失败探针**：先建失败批再插入归属该批 `batch_id` 的错配冷行，失败整体回滚不半写 + 终态审计，不修改热表对齐/批次列表与 404）；U208b（**P2-1** 超时回收：模拟崩溃 running 2 小时 → worker 回收 failed + 审计 `archive.reclaimed` + 冷表零写入，随后同类型新建批次成功 completed；手工取消 pending：缺键 422/viewer 403/客户 403/200 failed + error + 审计 `archive.batch_cancelled`/同键重放 200/终态再取消 409 平铺/404；手工取消 running；取消后可建同类型批次并完成；阈值可配默认 600 不回收 120 秒前 running、`with_archive_policy(60)` 回收）；U208c（**P2-2** 归档后客户/仓库/商品/规格改名、旧订单退款关闭、新增旧订单/旧流水，下一批订单与库存归档仍 completed，新冷行捕获新名称、旧冷行保持原快照、新批次 `row_count` 仅本批新增）；U208d（**P2-3** 并发循环改单下 3 轮订单归档均 completed、无 `archive.batch_failed`、新订单落入本批冷表）；U209（工作台去重/指标/四维范围/成本双条件/模块裁剪/只读）；执行顺序覆盖失败探针不清理冷表脏行与改名后重复运行。**P3/Out 记录（不扩围）**：活跃唯一索引 23505 并发兜底仍硬编码 `current_status='running'`；冷表 `warehouse_id`/`sku_id` 不存在正整数返回空 200 而非 422；PC 批次/冷表仅第 1 页且 `archive.view`-only 首屏批次 403 提示；订单冷表仅表头快照（无订单行/售后/退款/券，热表保留故不影响）；冷表 append-only 断言未实跑 `SET ROLE b2b_app` 42501；`ArchiveView` 无服务端 422 页面断言；契约未逐端点声明 401；失败后同幂等键重试重放旧快照；归档复制单事务全量未分批；归档 worker 常开（G5-4 上线前补开关）；工作台无点击明细端点、今日成本未复用 `report_daily_orders`；无物理清理策略（G5-6 人工审批）；通知统计/导出未含；不部署、不接真钱。

**M5-06 登记（2026-12-22，M5 端到端验收、账实与证据片）**：

- **迁移**：零迁移（`EXPECTED_SCHEMA_VERSION = 21` 不变）；**不改生产逻辑**（仅新增真库验收用例、CI 步骤与证据文档）。
- **新增验收片**：`crates/app/tests/m5_06_acceptance.rs` 4 条（同二进制内 `suite_lock` 串行）：`u210_u215_m5_end_to_end_and_independent_reconciliation`（定向发券→小程序我的券可见（`batch_no` 前缀 `FF` 断言）→真实报价/COD 下单用券（订单行 `commission_cent=400`/`delivery_fee_cent=1500`，夹具种 `commission_rules` 固定 2.00/箱、`delivery_fee_rules` 15.00/箱）→公共素材上传/Banner/微页面发布→小程序 `/home-layout`+`/pages/{slug}` 与公开文件下载→打印/出库/派单/开始配送/签收代收（`delivery_fee_cent=3000` 断言）→退货退款与券回退（冲减 200）→通知 outbox 触发/站内通知/未触达 `not_authorized`→日订单报表重建（净收 40.00/销售成本 39.00/毛利 1.00）与快照→导出任务私有 CSV 下载校验→订单/库存归档批次 completed（两批次 `archive.batch_completed` 审计各 1 断言）与冷表查询；同用例 U215 八类独立 SQL 账实查询全部 0 差异，含提成/配送费/结算闭环：提成结算 accrual=paid=200、配送费结算 accrual=paid=3000、closing_unpaid=0 且明细/付款合计一致）、`u212_cross_role_permission_matrix`（营销编辑/装修/通知管理/报表只读/报表管理/导出/归档管理/归档只读八角色六向越权 403 且无业务副作用，403 按设计写 `access.denied` 安全审计并断言路由级 48 条增量、业务表与业务审计零新增 + 权限通过进入 422 边界 + 客户全 403 + 匿名 401）、`u213_idempotency_cross_actor_matrix`（发券/页面发布/通知模板 upsert/导出任务/归档批次五资源同键跨操作者按 actor 隔离、同人重放 200、同人同键异参 409）、`u214_illegal_transition_matrix_flat_409_and_append_only_evidence`（券批次重复撤回、微页面无草稿发布/回滚 published/重复下线、Banner 重复上线、报表快照重复确认/已确认期间重建、导出 pending/succeeded 重试、归档 completed/failed 取消与活跃冲突 → 409 平铺 `current_status`+`allowed_actions`、`details` 无 current_status、`audit_logs` 不新增；合法动作写审计）。历史归档探针流水与净 0 配平流水成对使「库存余额=流水累计」全表恒等式无例外；报表验收业务日动态选未确认快照覆盖的历史空闲日并归集订单 `placed_at`，避免共享库重复运行被已确认快照 409 阻断。
- **CI 与文档**：`.github/workflows/ci.yml` sqlx job 在 M5-05 步骤后增 `M5-06 验收片：端到端 / 权限 / 幂等 / 非法迁移矩阵（真库）`（`--include-ignored --nocapture`）；新增 `docs/M5-验收证据.md`（U191–U210 证据映射含 U13/U25/U37 对照、M5 七切片真库用例 36 条与页面交付状态、M3/M4 挂账追溯、剩余缺口与复现命令）；回写 `docs/M5-方案与验收用例.md` §6.6/§7.1（清理重复 M5-04 行与已合并切片状态）/§7.2s/§7.3/§9 G5-8/§10。
- **复评修复（2026-12-22，B1 + P2-1/P2-2；P3 记录不扩围）**：
  - B1 证据真实性：证据表 `delivery_fee_cent=3000` 改为真断言（夹具种 `delivery_fee_rules` 15.00/箱 + `commission_rules` 固定 2.00/箱，订单行 400/1500、签收 3000、冲减 200 均断言）；补 stock 归档批次 `archive.batch_completed` 审计 1 与 `batch_no` 前缀 `FF` 断言；
  - P2-1 U212：越权断言业务表（批次/导出/页面/订单/退款/库存流水/通知/快照/结算付款）与业务审计（非 `access.denied`）零新增；403 按安全设计写 `access.denied`，49 个越权请求中路由 `require_permission` 48 条断言增量（客户 `/admin/dashboard` 由用例层拒绝不写）；证据文档同步改为「无业务副作用；安全审计按设计记录」；
  - P2-2 U215：八类账实补佣金/配送费/结算闭环硬断言（提成 400/冲减 200/净结算 200、配送费 3000、两结算单确认+付款 paid、明细与 `settlement_payments` 合计一致）；删除「全链路」偏满表述并在方案/证据写明 U210 为主链、能力全集见 U197–U209；
  - P3 记录（不扩围）：U210 未串联工作台/通知仅 3/9 节点（U209/U202–U204 覆盖）；U213 未含素材上传/通知人工重发；U212/U214 全局表计数在并发跑全部真库套件时可能抖动（CI 单列无此问题）；夹具直接 SQL 归集 `placed_at`/直插旧订单流水；库存探针已配平（原 P3-1 关闭）；§7.1 重复行/陈旧状态已在本次清理。
- **验收**：`m5_06_acceptance` 4 条真库全绿（重复运行通过，默认并发下由 `suite_lock` 串行）；`m5_05_archive_dashboard` 5 条与 M5 其余真库套件无回归；`admin` typecheck/test（35 文件 285 条）/build、`miniprogram` typecheck/test（72 条）、`node contracts/check.mjs`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --offline -- -D warnings`、工作区测试通过；`[ci-full]` 6 job 全绿后建 bundle 交接。
- **剩余缺口 / Out（不扩围）**：见 `docs/M5-验收证据.md` §8——M5 各切片 P3 记录（归档 23505 current_status、冷表不存在仓/规格 200、PC 翻页/422 页面断言、信用/快照等）、M3 验收挂账 5 项、M4-09/11 挂账、小程序 WXML/WXSS 未真机预览、G5-1…G5-8 上线前门禁未关闭项（真实网关/压测/备份恢复/开关/监控）；不部署、不接真钱、不接真微信。

**G5-5 登记（2026-12-22，复评修复后；部分关闭）**：

- **范围与边界**：只读聚合现有表 + 进程计数器 + 结构化日志字段；零迁移（`EXPECTED_SCHEMA_VERSION = 21` 不变）；不部署生产、不接真钱、不接真微信；报告/配置不写真实 IP/密钥/口令/值班人联系方式。
- **独立 metrics 监听**：`GET /metrics`（Prometheus 文本）只挂独立监听 `METRICS_BIND_ADDR`（默认 `127.0.0.1:9090` 仅回环），不挂主业务路由；Nginx 显式 `deny` `/metrics` 与 `/metrics/`；compose/`.env.example`/Prometheus 示例同步（`prometheus.example.yml` 指向 9090）。由 `crates/app/src/server.rs` 启动独立 listener，`crates/app/src/routes/monitoring.rs` + `crates/app/src/monitoring.rs`（渲染/比率/白名单）+ `crates/adapters/src/monitoring.rs`（只读 SQL 快照）组成。
- **readiness 与聚合分离**：`b2b_db_up`/`b2b_schema_version`/`b2b_schema_expected_version`/`b2b_schema_ok`/`b2b_health_ready` 来自轻量 DB 连通+schema 探测；8 条聚合 SQL 任一失败只置 `b2b_metrics_scrape_success 0`，不伪装 readiness 不可用。数据库不可用仍返回 200 并输出对应 down 信号；真实 readiness 仍看 `/health/ready`。
- **查询收敛与抓取限频**：快照收敛为 8 条 SQL（`audit_logs` 仅 1 次窗口聚合），独立分组并发执行；`PgAdapter` 短 TTL 缓存 + 互斥单飞（`METRICS_CACHE_TTL_SECONDS` 默认 10s，0 关闭命中），避免匿名抓取放大查询。HTTP 层仍只经 `AppState::database()` 读取适配器（不暴露连接池/SQL）。
- **覆盖信号**：outbox 积压/失败/租约过期（`event_class=notification|other`）、通知发送成功/失败/未触达（窗口 5m/1h/24h + reason；`gateway` 标签白名单 `local`/`wechat`/`other`）、订阅网关错误率与进程计数（`LocalSubscribeGateway`）、导出失败/重试耗尽窗口/running 超时与阈值、归档失败/超时回收（审计 `archive.reclaimed`）/running 超时、报表重算成功/确认窗口/最新重算年龄（`now() - MAX(rebuilt_at)`，与 timestamp 自洽）/进程失败计数、`access.denied` 审计窗口 + 进程计数、健康/schema 指标。所有指标只含聚合值与固定枚举标签，不含业务明细。
- **结构化日志字段**：`signal` 统一标记（`outbox.event.failed`/`outbox.worker.failed`/`notification.send.failed`/`export.job.failed`/`export.job.retry_exhausted`/`export.job.reclaimed`/`export.job.worker.failed`/`archive.batch.failed`/`archive.batch.reclaimed`/`archive.worker.failed`/`report.rebuild.failed`/`report.rebuild.rejected`/`metrics.scrape.failed`）；`report.rebuild.failed` 复用导出失败脱敏摘要且仅真实故障递增计数器，幂等冲突/已确认期间 409 记 `report.rebuild.rejected` 不计故障。
- **告警规则与配置**：`monitoring/prometheus/rules/g5-5.yml` 31 条（含 `up{job="b2b-app-metrics"} == 0` target-down；warning/critical，阈值可调，`for`/runbook/owner 占位）；`monitoring/prometheus/prometheus.example.yml`、`monitoring/alertmanager/alertmanager.example.yml`（inhibit、值班占位，不含真实联系人/密钥）；运维手册 `docs/G5-5-监控与告警运维手册.md`（数据来源、阈值、级别、值班占位、静默/升级策略、未接入部分；门禁表引用本文件与 AGENTS，不依赖被忽略的 `review/`）。
- **验证**：`monitoring/scenarios/g5-5-scenarios.json` 9 个场景（含 target_down；报表 age 由 timestamp + `now_epoch` 推导，不用外部常量喂 age）+ `scripts/monitoring/verify_alert_rules.mjs`（规则引用指标静态校验 + 场景求值）+ `scripts/monitoring/verify_g5_5.sh`（完整模式缺真库/抓取环境显式 exit 2，仅离线须 `--offline`）；`crates/app/tests/g5_5_monitoring.rs` 含无库路由隔离/抓取失败用例（默认跑）与真库 `metrics_endpoint_exposes_actionable_signals`（`#[ignore]`，制造 outbox/通知/导出/归档/报表最新年龄/403 峰值并断言 `/metrics`，确定性清理 running 归档并断言命中）。CI：`rust` job 增离线规则验证 + `promtool check rules`（`prom/prometheus:v2.55.1`）；`sqlx` job 在 M5-06 后增真库 `g5_5_monitoring`。
- **门禁结论**：**部分关闭**——本地可执行指标端点、规则、场景验证、单测/真库测试与运维文档已交付；真实 Prometheus/Alertmanager/日志采集/值班渠道未部署接入（无现有监控基础设施），真实微信网关错误率仍归 G5-7/V4，`promtool` 容器与真库集成测试由远端 CI 验证。复评前停在独立分支 `feat/g5-5-monitoring-alerts`，不合并 main、不部署。

**契约阻塞四项登记（2026-12-23，feat/contract-unblock-4；返工版）**：

- **范围**：只做契约、迁移与 Rust 后端，不改小程序页面/`admin` 页面；原始基线 `main@49fee96`（已 rebase 到 `main@a9be03d`）；不新增真钱/真微信依赖。`GET /delivery-tasks` 分页为 breaking change，**本分支不得单独合并，必须与小程序适配同批**（清单见 `docs/契约阻塞四项-交接说明.md`）。
- **迁移**：`0022_contract_unblock.sql` 新增 `notices` 表 + `delivery_tasks.courier_fee_cent` 可空列（默认 NULL，非负 CHECK）；`notices` 授权收窄为 `b2b_app` SELECT/INSERT/UPDATE（显式 REVOKE DELETE）、仅 `notices_id_seq` 序列权限，`b2b_ro` 仅 SELECT；`EXPECTED_SCHEMA_VERSION = 22`；空库/`0021→0022` 升级/二次幂等与 `0022_contract_unblock_assert.sql`/`0022_upgrade_assert.sql` 入 CI（含 `b2b_login` 覆盖断言）；不改 `0001–0021`。订单筛选复用既有 `ix_orders_customer_time`，商品零迁移。
- **公告**：`GET /api/v1/home-layout` 新增 `notices: DecorationSlot[]`（无数据返回 `[]`）；后台 `GET/POST /admin/notices`、`GET/PUT /admin/notices/{slot_id}`、`POST /admin/notices/{slot_id}/status`（`marketing.decorate`，审计 `notice.created/updated/status_changed`）；`title`/`link_ref` 写入前纯文本清洗，`link_ref` >500 字 422，`created_by` 记录真实操作者；公告删除端点不在本片范围已登记。
- **订单筛选**：`GET /api/v1/orders` 新增 `date_from`/`date_to`（业务日按 `SHOP_TZ_OFFSET_MINUTES` 换算 `placed_at` UTC 半开区间）与 `keyword`（订单号/收货人/手机号，字面量匹配，`%`/`_` 已转义）；仅客户本人订单，非法参数 422；条件始终叠加 `customer_id`，复用既有 `ix_orders_customer_time`。
- **商品详情与加购**：既有 `GET /api/v1/products/{product_id}` 补齐契约字段；`ProductSummary` 增量补 `sku_unit_id`/`sku_id`/`unit_name`/`min_order_qty`/`can_add_to_cart`。**价格可见性结论**：游客/未审核/驳回/停用不看价——`base_price_cent` 与 `price_cent` 均置 null、不返回 `price_source`/`stock_available`；`can_add_to_cart` 仅配置可加购，不校验库存（下单预占/提交时校验）。
- **配送**：`GET /api/v1/delivery-tasks` 支持 `page`/`page_size`（默认 20、上限 100；0/负数归一、超大 offset 饱和安全空页、计数独立不受截断），响应 `{items, meta}`；配送员侧 pool/detail、`sign-preview`、`sign`、`GET /couriers/me/delivery-fees` 统一只返回独立收益字段 `courier_fee_cent`（来源 `delivery_tasks.courier_fee_cent` 可空业务规则快照：出库时全部行配置 `delivery_fee_rules` 才写入，未配置 null、已取消 0，不复用 `estimated_delivery_fee_cent`/`delivery_fee_cent`）；M4 配送费结算与 `/admin/delivery-fee/items` 同步改用该快照（仅非空 >0 计提）；成本字段仍仅后台 `cost_visible()` 双条件可见，配送员响应不包含成本/毛利/成本价字段；`pool` 非 `pending_grab` 空页，非法 scope/status 422；公告/订单极大 page offset 已饱和修复。
- **测试/门禁**：真库 `crates/app/tests/contract_unblock_4.rs` 5 条（fail-closed，CI 单列 `--include-ignored`，含同一任务 pool/detail/sign-preview/sign/delivery-fees 收益一致）+ `m3_02_outbound_snapshots_courier_fee_from_rule_or_null` + `m4_06_settlement::delivery_fee_settlement_uses_courier_fee_snapshot`；订单日期/关键词、分页归一化、offset 饱和与配送收益纯函数离线单测；`contracts/openapi.yaml` 与 `contracts/check.mjs` 同步断言；公告输出侧再清洗；证据与同批前端清单（含 sign/fees 页面与 admin 结算页）见 `docs/契约阻塞四项-验收证据.md`、`docs/契约阻塞四项-交接说明.md`。

**B3/S6、S7 登记（2026-12-25，0025 后台设置与加密凭据；B3-2 返工版）**：

- **迁移**：`0025_admin_settings_and_secrets.sql`：`shop_settings` 扩列（店铺信息 `logo_key/address/business_hours/notice`；交易 `auto_confirm_days`，复用 `pay_timeout_minutes`；支付非密钥 `wechat_mch_id/notify_url`；小程序 `miniprogram_app_id`）+ `app_secrets(name PK, cipher_text bytea, nonce bytea, key_version smallint, updated_by, updated_at)`（一密一行，仅密文/nonce/版本，无明文列）；`b2b_app` 对 `shop_settings` 显式收回 `DELETE`、对 `app_secrets` 可读写删且 `UPDATE` 收窄为列级（不可改主键 `name`），`b2b_ro` 只读；`EXPECTED_SCHEMA_VERSION = 25`；空库/`0024→0025` 升级/二次幂等 + `0025_admin_settings_and_secrets_assert.sql`/`0025_upgrade_assert.sql` 入 CI（含 bytea 与无明文列断言）。
- **权限**：新增 `settings.manage`（`PERMISSION_CODES`），同时纳入 `BOOTSTRAP_GRANTABLE_PERMISSIONS` 与 `SENSITIVE_PERMISSIONS`；**迁移不回填**，由同时持有 `admin.identity` + `admin.permission` 的引导账号向**仅含 Staff 身份**的目标组经权限组 PUT 受控授予，普通持有者不得转授，非 Staff 组 403 并落 `permission.change.denied`；设置/凭据端点仅允许 `IdentityKind::Staff`（非 Staff 即使组有权限也 403 并写 `access.denied`）；负向真库 E2E 覆盖。
- **加密与密钥**：复用 `ring` 的 AES-256-GCM（随机 12 字节 nonce、AAD 绑定凭据名称），密文行带 `key_version`；主密钥只从环境变量注入（`APP_SECRETS_MASTER_KEY` / `APP_SECRETS_MASTER_KEY_VERSION` / 轮换旧钥 `APP_SECRETS_OLD_KEYS`），缺失/非法启动 fail-closed，不入库/日志/响应；后台接口只回 `****末4位` 掩码或 `configured`；解密失败（旧钥已移除）降级 `configured=true, masked=null` 不 500，clear 不依赖解密，未触碰字段坏行不拖垮另一字段写入；readiness 增 `secrets` 检查（扫 `app_secrets.key_version` 是否都在密钥环内，不解密，缺失即 503）；明文解密仅服务端内部 `reveal_secret_internal` 路径，不挂 HTTP 路由。
- **端点与审计**：`GET/PUT /admin/settings/shop?group=shop|trade|payment`、`GET/PUT /admin/settings/miniprogram`、`GET/PUT /admin/settings/map`；写操作 `Idempotency-Key` 必填 + `confirm=true`，支付段校验 `current_password`（Argon2 在事务外执行；失败复用登录限频 60s/10 次，超限 429，写 `settings.confirm.denied` 脱敏审计，绝不记口令）；成功写 `settings.updated`/`secret.updated`（只记字段名/掩码/操作；支付段审计 `notify_url` 只留 host、`wechat_mch_id` 掩码）；支付段 `clear` 非空且无新密钥时不动非密钥列，`values` 非密钥字段为可选补丁；地图多行凭据在 `shop_settings` 统一锁下按 `name` 字典序操作（防 40P01）；输入校验收紧（`logo_key` 对齐公开 image/* 文件、`notify_url` 仅 https 且预检内网/回环/链路本地、`app_id`/`wechat_mch_id` 字符集、文本拒 U+0000）；关单时长只影响新单（`orders.pay_deadline_at` 下单快照），真库断言既有 `pending_payment` 订单关单扫描 `closed=0` 且状态不变、新单按新时长生成 deadline。
- **测试/取舍**：真库 `b3_settings_credentials` 5 条（设置读写审计与关单隔离、凭据加密/掩码/解密/替换清除与并发反向 clear、旧钥缺失降级与 readiness 密钥环检查、密码试错限频、权限 403 与引导授予/非 Staff 身份负向矩阵）；`b3_salesmen_profile` cleanup 保留迁移器/owner 连接与失败可见；消费点（`wechat_mch_id`/`notify_url`/`auto_confirm_days`/小程序与高德凭据）留待 B4/B5 接线，属有意取舍；其余未扩围 P2 见 `docs/walkthrough/执行批次.md`。
