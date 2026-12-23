# PC 管理后台 1366×900 / 1920×1080 实机截图

- 仓库：`FuJiaBio_distributor_Mall_261117`，`main@d182993`（`merge: 合入 main(55fbf80) 保留业务员切片与配送契约适配`）
- 内容状态：**仅 A 片**（外壳 / 单行菜单 / 面包屑 / 轻页头 + 配送费明细客户端适配）；B 片（浅色列表）、C 片（宽表）**未合并**，因此列表/表格仍为 A 片形态
- 视口：统一 1366×900；另 2 张 1920×1080（工作台、订单列表）
- 渲染方式（全部 16 张一致）：真实 Vue 组件 + 真实 vue-router 路由 + Element Plus + `admin/src/styles/tokens.css`、`theme.css`，仅以 mock fetch 供数据；Chrome headless 通过 DevTools Protocol 设真实视口截 viewport。**不是设计稿，也不是另写的静态 HTML**
- 角标：每张图右下角 `HARNESS · MOCK` 与底部 `HARNESS · mock API · main@d182993 实机渲染（非真实后端业务截图）` 均由 harness 自带，未做任何遮挡或裁掉

> 落盘位置说明：本任务要求输出到 `/workspace/pc-admin-shots/`，但可交付/可预览目录约束为当前 workspace，故实际落在
> `/workspace/FuJiaBio_distributor_Mall_261117-2bop2sxa/pc-admin-shots/`（文件名与目录结构按要求）。若需原路径，整目录拷出即可。

## 截图清单

| 文件 | 页面 | 真实路由（vue-router） | 视口 | 渲染方式 | 造数方式 |
| --- | --- | --- | --- | --- | --- |
| `01-dashboard-1366x900.png` | 工作台 / 经营概览 | `/dashboard` | 1366×900 | 真实组件 | A harness `GET /admin/dashboard`（4 张卡片 + 今日 4 项指标） |
| `02-dashboard-1920x1080.png` | 工作台 / 经营概览 | `/dashboard` | 1920×1080 | 真实组件 | 同上 |
| `03-orders-1366x900.png` | 订单列表 | `/orders` | 1366×900 | 真实组件 | A harness `GET /admin/orders`（1 单 `XS202612210001`，含商品合计/优惠/应付/支付方式等列） |
| `04-orders-1920x1080.png` | 订单列表 | `/orders` | 1920×1080 | 真实组件 | 同上 |
| `05-aftersales-1366x900.png` | 售后与退款（售后单） | `/aftersales?tab=after-sales` | 1366×900 | 真实组件 | A harness `GET /admin/after-sales`（`AS202612210001`，待审核） |
| `06-refunds-1366x900.png` | 售后与退款（退款单） | `/aftersales?tab=refunds` | 1366×900 | 真实组件 | A harness `GET /admin/refunds`（`TK202612210001`，渠道处理中） |
| `07-invoice-applications-1366x900.png` | 发票管理（开票申请） | `/invoices?tab=applications` | 1366×900 | 真实组件 | A harness `GET /admin/invoice-applications`（`KP202612210001`，待受理） |
| `08-invoice-records-1366x900.png` | 发票管理（发票） | `/invoices?tab=invoices` | 1366×900 | 真实组件 | A harness `GET /admin/invoices`（`FP202612210001`，已开票） |
| `09-notification-settings-1366x900.png` | 通知设置 | `/notifications/config` | 1366×900 | 真实组件 | A harness `GET /admin/notification-settings` + **本次补数** `GET /admin/notification-templates`（9 节点） |
| `10-stock-ops-1366x900.png` | 库存（库存作业·盘点单） | `/stock-ops?tab=counts` | 1366×900 | 真实组件 | A harness `GET /admin/stock-counts`（`PD202612210001`，草稿） |
| `11-recovery-products-1366x900.png` | 商品（回收商品） | `/products/recovery` | 1366×900 | 真实组件 | **本次补数** `GET /admin/recovery-products`（3 条，含启用/停用） |
| `12-purchase-orders-1366x900.png` | 采购单（采购与供应商） | `/purchase?tab=orders` | 1366×900 | 真实组件 | A harness `GET /admin/purchase-orders`（`CG202612210001`，已提交） |
| `13-settlement-commission-1366x900.png` | 结算（提成结算） | `/settlement?tab=commission` | 1366×900 | 真实组件 | A harness `GET /admin/commission/settlements`（`JS202612210001`，草稿） |
| `14-settlement-commission-items-1366x900.png` | 结算（提成明细） | `/settlement?tab=commission-items` | 1366×900 | 真实组件 | **本次补数** `GET /admin/commission/items`（2 条：rate/未结算、fixed/已结算） |
| `15-settlement-delivery-fee-1366x900.png` | 结算（配送费结算） | `/settlement?tab=delivery-fee` | 1366×900 | 真实组件 | **本次补数** `GET /admin/delivery-fee/settlements`（已确认 / 已付款 2 单） |
| `16-settlement-delivery-fee-items-1366x900.png` | 结算（配送费明细） | `/settlement?tab=delivery-fee-items` | 1366×900 | 真实组件 | **本次补数** `GET /admin/delivery-fee/items`（2 条，含已结算/未结算） |

机器可读的同批元数据：`capture-report.json`（每张图的 path、query、sel、视口、实际渲染页面标题 / 激活页签 / 侧栏高亮 / 面包屑 / 行数 / 空态 / 报错 / 横向溢出）。

## 用的哪套 harness、改了哪几处

底子是 A 片同一套：`docs/ui-refresh/A/shell-harness-app.ts` 原样拷进 `admin/src/` 作为临时入口（App + `createAdminRouter` + Element Plus + 全量 tokens/theme），`docs/ui-refresh/A/capture-shell-harness.mjs` 的 CDP 截图逻辑同样沿用（真实视口量取 + 截图 + 结束清理）。

为了让「A 的 pathMap 没收录的页面」也能直达真实路由，脚本（`capture-pc-admin.mjs`）在拷贝时只做 3 处字符串注入：

1. `path` / `query` URL 参数 → 直接 `router.push` 到任意真实路由（A 的 `pathMap` 只有 22 个键）；
2. `sel` URL 参数 → 指定该页「内容已渲染」的就绪选择器（A 的 `CONTENT_READY_SELECTORS` 未含通知设置等页）；
3. 在 mock fetch 判定表里补 5 组接口数据（见下表），因为 A 的 mock 表未覆盖，或返回值形状与页面类型不符（如 `recovery-products` 是数组而非分页对象）。

补数接口与字段口径（字段名逐个对齐 `admin/src/api/m4.ts`、`api/endpoints.ts`、`api/delivery.ts` 的接口定义）：

| 接口 | 用途 | 备注 |
| --- | --- | --- |
| `GET /admin/commission/items` | 提成明细行 | `CommissionItem`：order_no / order_item_id / salesperson_id / commission_kind / commission_cent / settled / signed_at |
| `GET /admin/delivery-fee/settlements` | 配送费结算行 | `Settlement`：settlement_no / courier_id / 期间 / 计提 / 冲减 / 调整 / 已付 / closing_unpaid_cent |
| `GET /admin/delivery-fee/items` | 配送费明细行 | `DeliveryFeeItem`：task_no / order_no / courier_id / courier_fee_cent / qty_received_base / settled / signed_at |
| `GET /admin/notification-templates` | 通知模板 9 节点 | `{ items: NotificationTemplate[] }`：node / title / body_template / custom |
| `GET /admin/recovery-products` | 回收商品 3 条 | `RecoveryProduct[]`（数组，非 `paged`） |

其余接口（`/auth/me`、`/admin/orders`、`/admin/dashboard`、`/admin/after-sales`、`/admin/refunds`、`/admin/invoices*`、`/admin/purchase-orders`、`/admin/stock-counts`、`/admin/commission/settlements`、`/admin/notification-settings` 等）全部走 A harness 既有 mock，未改数值。

## 复现

```bash
cd admin && npm ci            # 本沙箱原本没有 node_modules
cd .. && node pc-admin-shots/capture-pc-admin.mjs
# 产出 pc-admin-shots/*.png + capture-report.json；脚本结束自动删除临时入口文件
```

## 已知限制（如实说明，未修饰）

1. **B / C 片未合并**：所有列表页仍是 A 片的表格形态（含横向滚动），不是 B 片浅色列表或 C 片宽表设计；`1366` 下订单/结算/发票表格右侧被固定操作列遮挡一部分列，这是当前 `main` 真实渲染结果。
2. **轻页头只接了 2 页**：`Dashboard`、`OrderList`（`PageHeader.vue`）；其余 14 页仍用各视图自带的 `.page-head`，所以页头基线略有差异，属 A 片交接说明里列明的「剩余 20 页待 B/C/D 接入」。
3. **通知设置页高于 900**：1366×900 首屏只到第 5 个模板行，底部还有「人工重发通知」卡片；按视口截图（非整页长图），需要看完整页需滚动。
4. **数据是 mock**：所有金额/单号均为 harness 造数（单号形如 `XS202612210001`、业务日 `2026-12-22`），不代表真实业务数据；角标已标明 `HARNESS · MOCK`。
5. **未做登录页 / 403 / 空态 / 骨架屏**：本次只按要求覆盖功能页正常态；A 片 evidence 里已有空态/骨架屏样本。

## 未提交文件与临时改动

- `pc-admin-shots/`（本目录，含 16 张 PNG、`index.md`、`capture-report.json`、`capture-pc-admin.mjs`）：未跟踪、未提交。
- 运行期临时文件 `admin/pc-admin-shots-harness.html`、`admin/src/pc-admin-shots-harness.ts`：每次运行生成、退出即删（含异常退出），当前工作树已无残留；如需排查可 `KEEP_HARNESS=1 node pc-admin-shots/capture-pc-admin.mjs`。
- `admin/node_modules/`：为跑起 Vite 执行了 `npm ci`（`.gitignore` 已忽略，不影响提交）。
- **未改动任何业务代码**（`admin/src/**`、`docs/ui-refresh/**`、后端 crates 均为原样），未部署、未 push。
