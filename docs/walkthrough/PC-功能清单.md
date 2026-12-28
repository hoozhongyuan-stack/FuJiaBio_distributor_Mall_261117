# PC 后台功能清单（批次口径）

> **基线**：`main@bc379b2`（`EXPECTED_SCHEMA_VERSION = 23`）。
> **决策来源**：`docs/walkthrough/搁置决策.md`（2026-12-24 拍板，S1–S18）。
> **施工顺序**：`docs/walkthrough/执行批次.md`（B1–B6）。
> **现状口径**：以 `admin/src/layouts/adminNav.ts`（14 模块页签表）＋ `admin/src/router/index.ts`（路由）＋ `admin/src/views/`（28 个视图）为准；标「已上线」= 页面与端点均在。

## 0. 批次总览

| 批次 | 主题 | 迁移 | 页面增量 |
| --- | --- | --- | --- |
| B1 | 前端零依赖收口 | 无 | 一客一价页签、单据编号规则页；不做项标注 |
| B2 | 后端主线·无迁移段 | 无 | 无（只补端点） |
| B3 | 后端主线·迁移段 | `0024`–`0029` | 无（只补表与端点） |
| B4 | 前端接线一 | 无 | 商品管理、商品分类、业务员档案、子账号与权限组、店铺/交易/支付设置、小程序设置、协议管理 |
| B5 | 前端接线二 | 无 | 素材视频与分组、手工入库单、销售收款、回收记录、差异核对登记、操作日志、批量动作条、导出统一 |
| B6 | 下线与收口 | 无 | 下线三个同步导出入口（已完成，2026-12-26） |

## 1. 本期范围变化（相对旧口径）

| 条目 | 旧口径 | 新口径（2026-12-24） | 批次 |
| --- | --- | --- | --- |
| S1 一客一价 | **后置**（`adminNav.ts:41` 明确「不建占位入口」；`0023` 头部「后置不建」） | **本期补齐**（前端页签，接口零改动） | B1 |
| S2 商品管理/商品分类 | 仅「回收商品」一页 | 一次做全：列表/详情/编辑/批量上下架 + 两级分类 CRUD | B2 端点 → B4 页面 |
| S3 业务员档案 | 无档案维护（仅提成结算/明细） | 复用员工体系，新增 `/admin/salesmen` CRUD | B3（`0024`）→ B4 |
| S4 子账号与权限组 | 只有后端授权项写端点，无页面 | 只开放「配置授权项」 | B2 端点 → B4 |
| S5 单据编号规则 | 无 | 只读静态页（A） | B1 |
| S6 店铺/交易/支付设置 | `shop_settings` 有表无端点 | 全量开放 + 二次确认 + 审计（B）；关单时长只对新单生效 | B3（`0025`）→ B4 |
| S7 小程序/高德凭据 | 无 | 后台可录入、服务端加密、只回掩码 | B3（`0025`）→ B4 |
| S8 装修主题色 | 无 | **不做**（尊重 token） | — |
| S9 视频素材与分组 | `materials` 无视频、无分组 | 方案 3：`kind` 扩 video + 分组表与端点（C） | B3（`0027`）→ B5 |
| S10 协议管理 | 无 | 协议表 + 版本 + 小程序读取端点 | B3（`0026`）→ B4 |
| S11 差异核对登记 | 无 | 只读页（差异线下处理） | B2 端点 → B5 |
| S12 销售收款/回收记录 | 无（易与对账页重复） | 新建两页 + 对账页「按流水展开」抽屉（A/B） | B2 端点 → B5 |
| S13 手工入库单 | `purchase_receipts.po_id` NOT NULL，无法无采购入库 | 新增单据表与端点（C），**成本必填** | B3（`0028`）→ B5 |
| S14 转单记录 | 仅在任务详情 | **维持现状**，不做独立页 | — |
| S15 批量操作 | 无 | 批量派单/批量核对回单/批量导出所选行（端点） | B2（前两项）→ B5；第三项依赖 B3（`0029`） |
| S16 商品/客户维度报表 | 无 | **维持现状**（只做日订单/日库存） | — |
| S17 订单导出 | 3 个同步导出 + 异步任务并存 | 统一到导出任务，**下线同步导出**（B6 已完成，提成/配送费两个同步导出按 P1-1 保留） | B3（`0029`）→ B5 → B6 |
| S18 操作日志 | 无读端点、无内建超管角色 | 只给超管看（新增 `audit.view`，迁移不回填） | B2 端点 → B5 |

## 2. 现有页面盘点（14 模块 × 页签）

> 「现状」列仅描述**页面**；端点缺口见第 3 节。

| 模块 | 页签 | 路由 | 授权项 | 现状 | 本批 |
| --- | --- | --- | --- | --- | --- |
| 工作台 | 经营概览 | `/dashboard` | — | 已上线 | — |
| 商品 | 回收商品 | `/products/recovery` | `catalog.edit` | 已上线 | — |
| 商品 | 商品管理 | `/products` | `catalog.edit` | **未建** | B4 |
| 商品 | 商品分类 | `/products/categories` | `catalog.edit` | **未建** | B4 |
| 客户 | 客户管理 | `/customers?tab=list` | `customer.view` | 已上线 | B1 加「专属价」列 |
| 客户 | 注册审核 | `/customers?tab=review` | `customer.view` | 已上线 | — |
| 客户 | 客户等级 | `/customers?tab=levels` | `customer.view` | 已上线 | — |
| 客户 | 一客一价（客户详情页签） | `/customers/:id?tab=prices` | `price.view`/`price.edit` | **未建**（旧口径后置） | **B1 本期补齐** |
| 业务员 | 提成结算 | `/settlement?tab=commission` | `commission.settle` | 已上线 | — |
| 业务员 | 提成明细 | `/settlement?tab=commission-items` | `commission.settle` | 已上线 | — |
| 业务员 | 业务员档案 | `/salesmen` | `salesman.manage` | **未建** | B4 |
| 采购 | 采购与供应商 | `/purchase?tab=orders` | `purchase.view` | 已上线 | — |
| 采购 | 入库单 | `/purchase?tab=receipts` | `purchase.view` | 已上线（仅采购来源） | B5 增「手工入库」页签 |
| 采购 | 退货单 / 付款 / 供应商对账单 / 供应商档案 / 往来对账 | `/purchase?tab=*` | `purchase.view` | 已上线 | B5 导出改任务 |
| 仓库 | 库存作业 / 缺货工单 / 调拨单 / 报损出库 / 在途 / 损耗指标 | `/stock-ops?tab=*` | `stock.operate` | 已上线 | — |
| 订单 | 订单管理 / 待打印队列 | `/orders(?tab=to_print)` | `order.view` | 已上线（导出改走导出任务；同步导出已下线） | B5 导出改任务；B6 同步导出下线 |
| 订单 | 打印工作台 | `/print/workbench` | `print.execute` | 已上线 | — |
| 订单 | 配送任务 | `/delivery/tasks` | `delivery.manage` | 已上线 | B5 加批量派单 |
| 订单 | 售后与退款 / 退款单 | `/aftersales?tab=*` | `after_sale.view` | 已上线 | — |
| 订单 | 发票管理 / 发票 | `/invoices?tab=*` | `invoice.manage` | 已上线 | — |
| 配送员 | 配送员档案 | `/delivery/couriers` | `delivery.manage` | 已上线 | — |
| 配送员 | 配送费结算 / 明细 | `/settlement?tab=delivery-fee*` | `delivery_fee.settle` | 已上线 | — |
| 财务 | 代收交款 | `/finance/cash-collections` | `collection.confirm` | 已上线 | — |
| 财务 | 纸质回单 | `/finance/paper-receipts` | `receipt.confirm` | 已上线 | B5 加批量核对回单 |
| 财务 | 客户净付款对账 | `/settlement?tab=customers` | `finance.reconcile` | 已上线 | B5 加「按流水展开」抽屉 |
| 财务 | 配送员代收对账 | `/settlement?tab=couriers` | `finance.reconcile` | 已上线 | — |
| 财务 | 销售收款 | `/finance/sales-receipts` | `finance.reconcile` | **未建** | B5 |
| 财务 | 回收记录 | `/finance/recovery-records` | `finance.reconcile` | **未建** | B5 |
| 财务 | 差异核对登记 | `/finance/variance-register` | `finance.reconcile` | **未建**（只读） | B5 |
| 数据 | 经营报表 / 报表快照 / 导出任务 | `/reports?tab=*` | `report.view`/`report.manage`/`export.execute` | 已上线（日订单/日库存） | B5 扩 `export_type` 筛选 |
| 店铺 | 营销装修 / Banner / 导航 / 弹窗广告 | `/marketing/decoration?tab=*` | `marketing.decorate` | 已上线 | — |
| 营销 | 优惠券配置 | `/coupons` | `marketing.view` | 已上线 | — |
| 素材 | 素材库 | `/marketing/decoration?tab=materials` | `marketing.decorate` | 已上线（仅图片/文件） | B5 加视频与分组 |
| 设置 | 打印设置 | `/print/settings` | `print.execute` | 已上线 | — |
| 设置 | 通知设置 | `/notifications/config` | `notification.manage` | 已上线 | — |
| 设置 | 归档中心 / 订单冷表 / 库存流水冷表 | `/archive?tab=*` | `archive.manage`/`archive.view` | 已上线 | — |
| 设置 | 子账号与权限组 | `/permission-groups` | `admin.permission` | **未建** | B4 |
| 设置 | 店铺信息 | `/settings/shop` | `settings.manage` | **未建** | B4 |
| 设置 | 交易设置 | `/settings/trade` | `settings.manage` | **未建** | B4 |
| 设置 | 支付设置 | `/settings/payment` | `settings.manage` | **未建** | B4 |
| 设置 | 小程序设置 | `/settings/miniprogram` | `settings.manage` | **未建** | B4 |
| 设置 | 地图凭据 | `/settings/map` | `settings.manage` | **未建** | B4 |
| 设置 | 协议管理 | `/agreements` | `agreement.manage` | **未建** | B4 |
| 设置 | 单据编号规则（只读） | `/settings/document-numbers` | — | **未建** | **B1** |
| 设置 | 操作日志 | `/audit-logs` | `audit.view` | **未建**（仅超管） | B5 |

非页签页面：登录、无权访问、订单详情 `/orders/:no`、配送任务详情 `/delivery/tasks/:task_no`（均已上线）。

## 3. 端点缺口（现状 → 本批动作）

| 域 | 现状 | 缺口 | 批 | 迁移 |
| --- | --- | --- | --- | --- |
| 一客一价 | 查询/单条设置删除/批量预览/批量应用 4 个端点已存在 | 无 | B1 | 无 |
| 商品与分类 | 分类仅 POST；商品仅 POST、`/{id}/status` | 分类 GET/PUT；商品 GET 列表/详情、PUT 编辑、`batch-status` | B2 | **无**（表结构已够：`image_keys`/`detail_html`/`sku_units`） |
| 业务员档案 | 无 | `GET/POST /admin/salesmen`、`GET/PUT /{id}`、`PUT /{id}/status` | B3 | `0024` 新表 `salespeople` |
| 子账号与权限组 | 仅 `PUT /admin/permission-groups/{id}/permissions` | 组列表/详情 GET | B2 | 无 |
| 设置项 | `shop_settings` 有表无端点 | 店铺/交易/支付三段 GET/PUT（幂等键 + 审计 + 二次确认） | B3 | `0025` 扩列 |
| 小程序/地图凭据 | 无 | GET（掩码）/PUT + 加密存储 | B3 | `0025` `app_secrets` |
| 协议 | 无 | 后台版本 CRUD/发布；小程序 `GET /agreements/{code}` | B3 | `0026` |
| 视频素材/分组 | `/admin/materials` CRUD（仅 image/file） | `kind` 扩 video；分组 CRUD；列表分组筛选 | B3 | `0027` |
| 手工入库 | 无（`purchase_receipts.po_id` NOT NULL） | 单据 CRUD + confirm | B3 | `0028` |
| 批量 | 无 | 批量派单、批量核对回单（批量导出走导出任务） | B2 / B3 | 无（第三项依赖 `0029`） |
| 导出 | 3 个同步导出 + `export-jobs`（2 类型） | 扩 `export_type`（9 类），删三个同步导出（已完成：`GET /admin/orders/export`、`GET /admin/reconciliations/customers/export`、`GET /admin/reconciliations/suppliers/export` 已下线 404；提成/配送费两个同步导出按 P1-1 保留） | B3 → B6（已完成） | `0029` |
| 报表 | 日订单/日库存（现状） | 无（S16 不做商品/客户维度） | — | 无 |
| 差异/收款/回收 | 无读端点 | 3 个只读列表端点 + 抽屉参数 | B2 | 无 |
| 操作日志 | 无读端点 | 列表/详情（`audit.view`） | B2 | 无（索引视 `EXPLAIN` 再定 `0030`） |

## 4. 授权项变更（`crates/modules/src/identity.rs:230` `PERMISSION_CODES`）

| 授权项 | 用途 | 授予口径 | 批 |
| --- | --- | --- | --- |
| `salesman.manage` | 业务员档案读写 | 手动授予 | B3 |
| `settings.manage` | 店铺/交易/支付/小程序/地图设置读写 | 手动授予 | B3 |
| `agreement.manage` | 协议与版本发布 | 手动授予 | B3 |
| `material.manage` | 素材与素材分组写（视频） | 手动授予 | B3 |
| `audit.view` | 操作日志（仅超管口径：Staff + 指定管理组显式标记） | **迁移不回填**；敏感授权项，禁止授予非 Staff 组；由同时持有 `admin.identity`+`admin.permission` 的引导账号向非本组目标组受控一次性授予，限制转授 | B2 |

复用（不新增）：`price.view`/`price.edit`（S1）、`catalog.edit`（S2）、`admin.permission`（S4）、`finance.reconcile`（S11/S12）、`stock.operate`+`purchase.view`（S13）、`delivery.manage`/`receipt.confirm`/`export.execute`（S15）、`report.view`/`report.manage`（S16/S17）。

## 5. 本期不做 / 维持现状

| 条目 | 结论 | 说明 |
| --- | --- | --- |
| S8 装修主题色 | **不做** | 走设计 token（`admin/src/styles/element-rgb.ts`），不新增字段与入口 |
| S14 转单记录独立页 | **不做** | 保持任务详情内查看（`/delivery/tasks/:task_no`） |
| S16 商品/客户维度报表 | **不做** | 报表只有日订单/日库存（`report_daily_orders`/`report_daily_stock`） |
| S17 同步导出 | **已下线（B6，2026-12-26）** | `GET /admin/orders/export`、`GET /admin/reconciliations/customers/export`、`GET /admin/reconciliations/suppliers/export` 已删除（404），统一走 `export-jobs`；`GET /admin/commission/settlements/export` 与 `GET /admin/delivery-fee/settlements/export` 按 P1-1 拍板保留 |
| S4 子账号管理动作 | **不开放** | 无新建/重置密码/改登录名；停用仍走既有 identity 端点 |
| S5 编号规则编辑 | **不开放** | 只读静态页，规则变更需改代码与迁移 |
| S11 差异登记写入口 | **不开放** | 只读，差异线下处理 |
| S9 视频转码/截帧 | **不做** | 只存原始文件与元数据 |

## 6. 页面与端点验收的共通口径

1. 路由 `meta.permission` 与页面内 403 提示双保险，**判定以后端为准**（`admin/src/router/index.ts:294-311`）。
2. 金额一律走 `admin/src/utils/money.ts`（分存储、元展示），不手写除法。
3. 409 读顶层 `current_status`/`allowed_actions` 提示后刷新；422 走字段级错误展示。
4. 成本列按 `can_view_cost` 与 `cost.view` 双条件渲染。
5. 写操作必须带 `Idempotency-Key`，重复提交返回首次结果而非报错。
6. 纯文档提交（`docs/**/*.md`）在 `main` 上跳过重 job（`AGENTS.md` CI 段），本套三份文档属 docs-only 变更。

## 7. B2 后端无迁移段实现口径（2026-12-24，分支 feat/b2-pc-admin-no-migration）

- **零迁移**：`migrations/` 与 `EXPECTED_SCHEMA_VERSION = 23` 均未改动。
- **商品与分类（S2，`catalog.edit`）**：`GET/POST /admin/categories`、`PUT/DELETE /admin/categories/{category_id}`；`GET/POST /admin/products`、`GET/PUT /admin/products/{product_id}`、`PUT /admin/products/{product_id}/status`、`POST /admin/products/batch-status`。编号留空生成 `P000001`，仅允许改一次；批量上下架逐条部分成功、上限 200、`Idempotency-Key` 必填；写操作均落 `audit_logs`（带 before/after）。
- **权限组（S4，`admin.permission`）**：`GET /admin/permission-groups`、`GET /admin/permission-groups/{group_id}`，响应下发 `permission_codes`（来源 `PERMISSION_CODES`，前端不硬编码）；不开放成员增删。`audit.view` 已加入 `PERMISSION_CODES` 与 `SENSITIVE_PERMISSIONS`，**不占迁移号、不回填存量权限组**：引导方案为同时持有 `admin.identity`+`admin.permission` 的引导账号对**非本组** Staff 目标组通过权限组写接口受控授予（同事务 bump `auth_version` + 写 `permission.change` 审计 + 投递 `permission.changed` outbox），并限制普通持有者转授、禁止授予含非 Staff 身份的组。
- **财务只读（S11/S12，`finance.reconcile`）**：`GET /admin/finance/variance-register`（`read_only: true`+线下处理说明，金额按 `cost.view`+`can_view_cost` 双条件 null 化）、`GET /admin/finance/sales-receipts`（与客户净付款对账同源，汇总口径对齐 `paid_cent`/`refunded_cent`/`net_paid_cent`，支持 `settlement_id`/期间定位）、`GET /admin/finance/recovery-records`；均无 POST/PUT，沿用财务四维范围。
- **操作日志（S18，`audit.view`）**：`GET /admin/audit-logs`（默认 30 天窗口，筛选/分页，**列表默认不返回 `before_data/after_data`**）、`GET /admin/audit-logs/{id}`（仅详情返回）；仅 Staff 身份 + 显式 `audit.view` 管理组可读，其余 403 并写 `access.denied`；`before_data/after_data` 中密钥类键名归一化匹配（`privatekey`/`apikey`/`sessionkey`/`nonce` 等）并递归解析 JSON 字符串、手机号与付款账户等 PII 脱敏；成本类字段叠加 `cost_visible()` 双条件（不满足置 null）；写入侧同步脱敏。
- **批量端点（S15）**：`POST /admin/delivery-tasks/batch-assign`（`delivery.manage`）、`POST /paper-receipts/batch-confirm`（`receipt.confirm`）、`POST /admin/products/batch-status`（`catalog.edit`）；两阶段短事务占位/回填、逐条独立短事务、部分成功整体 200、`failed[].reason` 只收业务 4xx（`Validation` 给准确字段说明，5xx 固定文案整批上抛并释放占位）、上限 200（超限 422）、`Idempotency-Key` 必填幂等（同键同参重放首次响应且不重复写审计、同键不同参 409）；整批写 `*.batch_*` 审计（操作者、key 摘要、成功/失败计数、失败项 ID 与 code）。
- **契约**：`contracts/openapi.yaml` 与 `contracts/check.mjs` 已同步（含 B2 路径/字段/口径断言）。
