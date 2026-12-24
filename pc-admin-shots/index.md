# PC 后台基线截图（main@bc379b2）

- 基线提交：`bc379b2 Merge branch 'feat/pc-customers-rework' into main`（客户模块已合入）
- 采集方式：沿用仓库现有 harness（`docs/ui-refresh/A/shell-harness-app.ts` + `capture-shell-harness.mjs` 的做法）——
  临时在 `admin/` 下生成入口，用**真实 App / Router / Element Plus + tokens.css / theme.css** 渲染，
  `window.fetch` 整体替换为 mock（无后端、无 Rust 服务），通过 Chrome DevTools Protocol 以真实视口截图并量取 computedStyle。
- 只读：未改业务代码、未建分支、未 push、未部署；采集结束后 `admin/pc-baseline-harness.html` 与
  `admin/src/pc-baseline-harness.ts` 已自动删除，业务代码 `git status` 为空（仓库内除本目录外无改动；
  仓库内 `pc-admin-shots/` 是本目录的拷贝，仅为便于在 IDE/预览里点开，可直接删除）。
- 每张图右下角固定 `HARNESS · MOCK` 角标（底部另有「HARNESS · mock API · PC 后台基线截图（非真实后端业务截图）」说明条）。
- 权限 mock：`/auth/me` 返回全量授权项（含 `customer.view/approve/edit`、`order.*`、`stock.operate`、
  `commission.settle`、`delivery_fee.settle`、`report.*`、`marketing.*`、`notification.manage` 等），
  侧栏 14 段全部可见，**「客户」段保留在商品与业务员之间**，无「未上线」占位。

## 一、客户模块（重点，双视口）

| 文件 | 路由 | 视口 | 状态 |
| --- | --- | --- | --- |
| `customer-list-1366x900.png` | `/customers?tab=list` | 1366×900 | 列表态（客户管理，4 行 · 分页 20/页） |
| `customer-list-1920x1080.png` | `/customers?tab=list` | 1920×1080 | 列表态 |
| `customer-list-dialog-detail-1366x900.png` | `/customers?tab=list` + 行内「详情」 | 1366×900 | 弹窗态（客户详情 760px） |
| `customer-list-dialog-detail-1920x1080.png` | 同上 | 1920×1080 | 弹窗态 |
| `customer-review-1366x900.png` | `/customers?tab=review` | 1366×900 | 列表态（待审 4 行） |
| `customer-review-1920x1080.png` | `/customers?tab=review` | 1920×1080 | 列表态 |
| `customer-review-dialog-1366x900.png` | `/customers?tab=review` + 行内「审核」 | 1366×900 | 弹窗态（注册审核 560px，默认「审核通过」分支） |
| `customer-review-dialog-1920x1080.png` | 同上 | 1920×1080 | 弹窗态 |
| `customer-levels-1366x900.png` | `/customers?tab=levels` | 1366×900 | 列表态（4 个等级） |
| `customer-levels-1920x1080.png` | `/customers?tab=levels` | 1920×1080 | 列表态 |
| `customer-levels-dialog-create-1366x900.png` | `/customers?tab=levels` + 页头「新增等级」 | 1366×900 | 弹窗态（新增客户等级 480px） |
| `customer-levels-dialog-create-1920x1080.png` | 同上 | 1920×1080 | 弹窗态 |

## 二、对照页（1366×900）

| 文件 | 路由 | 视口 | 状态 |
| --- | --- | --- | --- |
| `ref-dashboard-1366x900.png` | `/dashboard` | 1366×900 | 工作台（经营概览，4 张指标卡 + 今日指标行） |
| `ref-orders-1366x900.png` | `/orders` | 1366×900 | 列表态（3 单） |
| `ref-products-1366x900.png` | `/products/recovery` | 1366×900 | 列表态（商品模块当前唯一页「回收商品」，3 行） |
| `ref-stock-ops-1366x900.png` | `/stock-ops?tab=counts` | 1366×900 | 列表态（库存作业 · 盘点单 3 行） |
| `ref-delivery-tasks-1366x900.png` | `/delivery/tasks` | 1366×900 | 列表态（提货/配送任务 2 行） |
| `ref-settlement-commission-1366x900.png` | `/settlement?tab=commission` | 1366×900 | 列表态（提成结算 3 行） |
| `ref-settlement-delivery-fee-1366x900.png` | `/settlement?tab=delivery-fee` | 1366×900 | 列表态（配送费结算 3 行） |
| `ref-reports-1366x900.png` | `/reports?tab=reports` | 1366×900 | 列表态（经营报表 · 日订单 2 行，成本列可见） |
| `ref-decoration-1366x900.png` | `/marketing/decoration?tab=pages` | 1366×900 | 列表态（营销装修 · 微页面 1 行） |
| `ref-notification-settings-1366x900.png` | `/notifications/config` | 1366×900 | 表单 + 列表态（通知开关卡 + 模板 9 行） |

共 **22 张**（客户 12 张 + 对照 10 张）。

## 三、mock 造数来源

全部造数写在 `harness/harness-app.ts` 内（`window.fetch` 拦截 `/api/v1/**`），页面与常量对应：

| 接口 | 造数常量 | 覆盖页面 |
| --- | --- | --- |
| `GET /auth/me` | `me.permissions`（35 项全量授权） | 全部（侧栏 / 按钮权限） |
| `GET /admin/customers?status=approved` | `customers`（5 条，含 1 条已停用） | 客户管理列表 |
| `GET /admin/customers?status=pending` | `reviews`（4 条待审 + 1 条已驳回） | 注册审核列表 |
| `GET /admin/customers/:id` | `detail`（档案 + 2 条地址 + 2 条归属变更） | 客户详情弹窗 |
| `GET /admin/customer-levels` | `levels`（4 个等级，含 1 个停用） | 客户等级列表、审核弹窗等级下拉、客户管理等级筛选 |
| `GET /admin/dashboard` | `dashboard` | 工作台 |
| `GET /admin/orders` | `orders`（3 单：待出库 / 已完成 / 待付款） | 订单列表 |
| `GET /admin/recovery-products` | `recovered`（3 条，返回裸数组） | 商品 · 回收商品 |
| `GET /admin/stock-counts` | `stockCounts`（3 条：草稿 / 盘点中 / 已结束） | 库存作业 |
| `GET /admin/delivery-tasks` | `tasks`（2 条：待配送 / 已签收，`meta` 分页） | 提货/配送 |
| `GET /admin/commission/settlements` | `commissions`（3 条） | 结算 · 提成 |
| `GET /admin/delivery-fee/settlements` | `deliveryFees`（3 条） | 结算 · 配送费 |
| `GET /admin/reports/daily-orders` | `dailyOrders`（2 行，`cost_visible: true`） | 报表 |
| `GET /admin/pages` | `pageItem`（微页面「会员日」） | 营销装修 |
| `GET /admin/notification-templates` | `notificationTemplates`（9 节点） | 通知设置 |
| `GET /admin/notification-settings` | 内联对象（站内/订阅均开、网关 `success`） | 通知设置 |
| 其他 `/admin/**` | 兜底 `paged([])` | — |

弹窗截图不拍过渡中间帧：harness 注入样式把 `.el-overlay / .el-dialog / .dialog-fade-*` 的
`transition / animation` 置 `none` 并锁定 `opacity:1`，点击触发后再等
「`.el-dialog` opacity === '1' 且 overlay opacity ≥ 0.99」，并等弹窗内 loading 结束、静置 180ms 才量取与截图；
`metrics.json` 中每条弹窗图都记录了 `dialogInfo.opacity = "1"`、`overlayOpacity = "1"` 可核。

## 四、客户三页实测量取（computedStyle，DPR=1）

| 页面 | 视口 | 页头高 | 块头高（`.blockhead`） | 表头高 | 行高 | 分页条高 |
| --- | --- | --- | --- | --- | --- | --- |
| 客户管理 · 列表 | 1366×900 | 56 | 65（左右内距 20，无下边框） | 40 | 44 | 56 |
| 客户管理 · 列表 | 1920×1080 | 56 | 65 | 40 | 44 | 56 |
| 客户管理 · 详情弹窗 | 1366×900 | 56 | 65 | 40 | 44 | 56 |
| 客户管理 · 详情弹窗 | 1920×1080 | 56 | 65 | 40 | 44 | 56 |
| 注册审核 · 待审列表 | 1366×900 | 56 | 65 | 40 | 44 | 56 |
| 注册审核 · 待审列表 | 1920×1080 | 56 | 65 | 40 | 44 | 56 |
| 注册审核 · 审核弹窗 | 1366×900 | 56 | 65 | 40 | 44 | 56 |
| 注册审核 · 审核弹窗 | 1920×1080 | 56 | 65 | 40 | 44 | 56 |
| 客户等级 · 列表 | 1366×900 | 56 | 65 | 40 | 44 | 56 |
| 客户等级 · 列表 | 1920×1080 | 56 | 65 | 40 | 44 | 56 |
| 客户等级 · 新增弹窗 | 1366×900 | 56 | 65 | 40 | 44 | 56 |
| 客户等级 · 新增弹窗 | 1920×1080 | 56 | 65 | 40 | 44 | 56 |

补充口径：

- 页头（`.page-head--light`）高 56 = 标题 20/28 单行 + 描述 12/18（`min-height` 生效），双视口一致，无横向溢出。
- 块头（`.blockhead`）65 为标题行 + 内边距，底边不加分隔线（`border-bottom-width: 0`）。
- 表头 40、数据行 44，客户三页与对照页一致（同一套 Element Plus 表格主题）。
- 分页条（`.list-pager`）高 56，`padding: 0 20px`，内部 `.el-pagination` 高 32；
  **客户等级页**的 `.list-pager` 同样 56 高，但内容是「共 4 个客户等级」文案（未渲染 `.el-pagination`）。
- 弹窗实测：客户详情 760×654.7；注册审核 560×386；新增客户等级 480×324；三者 `opacity` 均为 1（非半透明帧）。
- 外壳：顶栏 64、侧栏 198；客户三页在 1366 视口 `document.scrollWidth = 1366`（无横向溢出）。

完整量取数据（含侧栏模块清单、模块页签、面包屑、表格列宽合计等）见 `metrics.json`。

### 表格铺满对照（1366×900，列宽合计 vs 卡主体宽）

| 页面 | 列数 | 列宽合计 | 卡主体宽 | 差值 | 结论 |
| --- | --- | --- | --- | --- | --- |
| 客户管理 / 注册审核 / 客户等级 | 8 / 10 / 7 | 1114 | 1114 | 0 | 列合计正好铺满，无横向溢出 |
| 订单列表 | 13 | 1700 | 1114 | +586 | 表内横向滚动（截图为首屏） |
| 提货/配送任务 | 14 | 1840 | 1114 | +726 | 同上 |
| 结算（提成 / 配送费） | 10 | 1410 | 1114 | +296 | 同上 |
| 报表 | 10 | 1250 | 1114 | +136 | 同上 |
| 商品 · 回收商品 / 库存作业 / 营销装修 / 通知设置 | 5 / 6 / 6 / 5 | 1114 | 1114 | 0 | 铺满 |

客户三页在 1920 视口下列宽合计 1668 = 卡主体宽 1668，同样铺满无溢出。

## 五、本机复现步骤

前置：Node ≥ 20、Chrome/Chromium（或设置 `CHROME_BIN`）、能装 npm 依赖。

```bash
# 1) 拉基线并安装管理端依赖（node_modules 已被 .gitignore 忽略）
cd /workspace/FuJiaBio_distributor_Mall_261117-gppw3yhp
git checkout bc379b2   # 只读核对基线用；已有工作区可跳过
cd admin && npm ci && cd ..

# 2) 跑 harness（脚本会自动写入并随后删除 admin/pc-baseline-harness.html 与 admin/src/pc-baseline-harness.ts）
node harness/capture.mjs          # 在截图目录内执行，默认输出到上一级目录
# 或指定输出与仓库根：
# OUT=/workspace/pc-admin-shots REPO_ROOT=/workspace/FuJiaBio_distributor_Mall_261117-gppw3yhp node harness/capture.mjs
```

脚本行为：起一个 `vite --port 5201` 开发服务（root=`admin/`）+ 一个 headless Chrome（CDP `9337`），
按 `SCENARIOS` 依次设置视口 → 导航 → 等 `data-harness-ready` → 截图 → 读 `#harness-metrics`；
退出时关闭进程、删临时入口文件、清 Chrome 临时 profile。产物为 `*.png` 与 `metrics.json`。

目录说明：

```
pc-admin-shots/
  index.md                 本文件
  metrics.json             22 张图的 computedStyle 量取结果
  customer-*.png           客户模块 12 张（双视口）
  ref-*.png                对照页 10 张（1366×900）
  harness/capture.mjs      CDP 采集脚本（含 SCENARIOS 场景清单）
  harness/harness-app.ts   真实 App/Router/Element Plus + mock fetch 的 harness 入口
```
