# 小程序当前 UI 截图集（harness 渲染）

> 重要说明：本项目**没有 H5 构建**，也没有在仓库内找到能执行原生 WXML/页面 TS 的渲染工具。以下 PNG 全部复用仓库既有的 `docs/ui-refresh/S1–S7` CSS 级量取 harness（S2/S3/S4/S7 的 `build-*-harness.mjs` 生成 HTML，真实 `tokens.wxss` / `app.wxss` / 页面 `.wxss` 按 `750rpx = 375px` 折算后由 Chrome 渲染）。
>
> 这些图**不是**微信开发者工具或真机截图，也不是 H5 页面；harness 不执行 WXML 数据绑定、不执行页面 TS，也**没有实际跑通 dev-only mock 登录**。页面里的“开发期 Mock 登录”提示与列表数据均为 harness 脚本内联的示例数据（硬编码在 `docs/ui-refresh/tools/build-*.mjs` 的 frame 标记中），仅用于呈现 UI 现状。

## 截图清单

统一视口：**375 × 812 CSS px @2x**（PNG 实际像素 **750 × 1624**）。  
采集方式：重新执行既有 `build-mini-harness.mjs` / `build-s3-harness.mjs` / `build-s4-harness.mjs` / `build-s7-harness.mjs` 生成 harness HTML；用 Chrome headless（Puppeteer-core 驱动，`/opt/google/chrome/chrome`）逐帧截取 `.harness-phone`；为对齐 375×812 视口，仅在运行时把目标 `.harness-phone` 容器高度设为 812px（原 harness 为 720px 或 auto），未改动 harness 源码/样式/业务代码。生成的临时 HTML 已清理。

| 文件 | 对应路由 | 视口 | 渲染方式 | 造数方式 / harness 源 | 备注 |
|---|---|---|---|---|---|
| `01-home.png` | `/pages/index/index` | 375×812 @2x | harness（S2 `build-mini-harness.mjs`） | harness 内联示例数据：开发期 Mock 登录提示、`KHDEV000001` 客户身份卡、8 个快捷入口；帧标题「首页 · 已登录（身份卡 + shortcuts 宫格）」 | 当前真实首页还包含搜索/Banner/热销（见 `02-product-list.png`）；harness 把首页拆成了两个帧 |
| `02-product-list.png` | `/pages/index/index`（搜索/Banner/热销推荐区块） | 375×812 @2x | harness（S3 `build-s3-harness.mjs`） | harness 内联示例数据：搜索框、`会员日满减` Banner、热销推荐 2 卡（`青屿小麦啤酒 ¥50.00~60.00`、`无价商品 登录查看`）；帧标题「首页 · 搜索 / Banner / 热销推荐（复用 /home-layout 与 /products）」 | **没有独立商品列表路由**，这是首页内的热销商品区；该帧还带有 harness 组合示意用的「商品将在上架后显示在这里」空态卡，真实页面不会与商品网格同屏 |
| `03-cart.png` | `/pages/cart/index` | 375×812 @2x | harness（S2 `build-mini-harness.mjs`） | harness 内联示例数据：2 行「青屿小麦啤酒」¥68.00 ×2、客户专属价、合计 ¥100.00；帧标题「购物车 · 列表态（与骨架同构）」 | 列表数据态 |
| `04-checkout.png` | `/pages/checkout/index` | 375×812 @2x | harness（S2 `build-mini-harness.mjs`） | harness 内联示例数据：深圳仓、张三地址、青屿小麦啤酒 ¥100.00、已选「整单满 500 减 20」券、优惠 -¥20.00、应付 ¥80.00；帧标题「结算 · 内容态（与骨架前 3 卡同构）」 | 展示的是已选券状态；真实页面初始默认未选券 |
| `05-order-list.png` | `/pages/order/list/index` | 375×812 @2x | harness（S2 `build-mini-harness.mjs`） | harness 内联示例数据：6 种语义状态标签 + 1 条订单 `XS202612150128`（甲便利店 · 深圳仓 · 客户下单，待付款，¥128.00，货到付款）；帧标题「订单列表 · 六语义状态标签 + 列表价主文本色」 | 有数据态，但 harness 内容帧只有 1 行订单 + 状态标签示例，不是多行列表 |
| `06-order-detail.png` | `/pages/order/detail/index?orderNo=XS202612150128` | 375×812 @2x | harness（S3 `build-s3-harness.mjs`） | harness 内联示例数据：待发货、客户下单 · 在线支付、青屿小麦啤酒 ¥100.00、优惠 -¥20.00、应付 ¥108.00；帧标题「订单详情 · 内容态（状态只用 .status-tone--*，无胶囊）」 | 状态只用文字色（无胶囊）；未展示支付调起 |
| `07-salesman-commission.png` | `/packages/salesman/pages/commission/index` | 375×812 @2x | harness（S7 `build-s7-harness.mjs`） | harness 内联示例数据：2026-12 净提成 ¥1,200.00、已签收订单行 2、计提 ¥2,000.00、退货冲减 ¥800.00，2 笔计提明细 + 1 笔冲减；帧标题「有冲减 · 内容态（汇总卡 + 标题 44rpx + 2 行计提 + 冲减标题 + 冲减行）」 | 业务员端「我的提成」 |
| `08-delivery-pool.png` | `/packages/delivery/pages/pool/index` | 375×812 @2x | harness（S4 `build-s4-harness.mjs`） | harness 内联示例数据：可抢订单 1、全部仓库、综合/距离近/送达早排序、甲便利店（货到付款 ¥10.00，张三，约 4.2 km · 15 分钟，上午 · 4 件 · 估重 15 kg）；帧标题「抢单大厅 · 列表态（费用全 null：3 排序，无预估配送费行）」 | 配送员「配送池/抢单大厅」 |
| `09-delivery-tasks.png` | `/packages/delivery/pages/tasks/index` | 375×812 @2x | harness（S4 `build-s4-harness.mjs`） | harness 内联示例数据：待配送 Tab、搜索框、甲便利店（待配送胶囊，张三，科技南路 16 号，上午 · 4 件 · 估重 15 kg，¥10.00）；帧标题「我的配送 · 列表态（状态胶囊；费用全 null 隐藏预估配送费行）」 | 配送员「我的配送/任务」 |

## 缺页与覆盖缺口

| 请求页面 | 状态 | 原因 |
|---|---|---|
| 商品详情 | **缺失** | 仓库没有商品详情页/路由；`miniprogram/pages/index/index.ts` 的 `onProductTap` 只弹 toast「商品详情暂未开放」。harness 也没有对应帧。 |
| 我的 | **缺失** | 仓库没有独立的「我的」页/路由；登录后首页即个人入口（身份卡 + 订单/券/售后等快捷入口）。harness 没有独立「我的」帧，可参考 `01-home.png`。 |
| 商品列表 | **部分覆盖** | 仓库没有独立商品列表页/路由；`02-product-list.png` 是 S3 harness 的首页搜索/Banner/热销推荐帧，只能代表首页内的商品区，且该帧含 harness 组合示意空态卡。 |
| 首页 | **拆分覆盖** | 当前真实首页 WXML 已合并身份卡/快捷入口 + 搜索/Banner/热销；harness 分成 S2（身份卡 + 快捷入口）和 S3（搜索/Banner/热销）两帧，因此拆成 `01-home.png` 与 `02-product-list.png`，没有单一完整首页帧。 |
| 支付/扫码等原生能力 | 未涉及/未展示 | 本轮请求的页面里订单详情只截了「待发货」内容态，没有调起支付；没有扫码页。 |

## 为什么没有用 dev-only mock 登录实跑

- 仓库只有原生小程序（`project.config.json` 为 `compileType: miniprogram`），没有 H5 构建，也没有可执行 WXML/TS 的本地渲染器。
- `docs/ui-refresh` 的 harness 是 **CSS 级量取工具**：只读取真实 WXSS 并在 Chrome 中渲染手写 frame 标记，不执行页面 TS/WXML 数据绑定，所以无法真正触发 `utils/devMock.ts` 的登录流程。
- `devMock` 本身只覆盖 `miniLogin` 与 `fetchMe`；其余接口（`/products`、`/cart`、`/orders`、`/salesman/commission`、`/delivery-tasks` 等）仍会发真实请求，且 devMock 固定为**客户身份**，业务员/配送员页面需要真实身份与后端数据。

## 可行的替代方案：本机微信开发者工具逐页截图

1. 安装微信开发者工具，导入 `miniprogram/` 目录（`project.config.json` 的 `appid` 为 `touristappid`，`miniprogramRoot: ./`）。
2. 保持 `miniprogram/app.ts` 的 `globalData.baseUrl = ''`，在 `develop` 环境编译；这样 `isDevMockEnabled()` 才会生效（`envVersion === 'develop'` 且 `baseUrl === ''`）。
3. 准备本地后端 + 演示数据（或本地代理/mock 接口）：devMock 只覆盖 `/auth/mini/login` 与 `/auth/me`，商品、购物车、订单、提成、配送任务等仍需真实接口返回数据才能看到内容态；否则首页/列表会走 E6 或空态。
4. 模拟器选择 iPhone X（375×812）或自定义 375×812，关闭编辑器缩放跟随，按真机比例截图。
5. 逐页访问：
   - 首页：`/pages/index/index`（开发期手机号登录走 devMock；登录后看首页热销/搜索）
   - 商品列表：无独立路由，首页滚动到「热销推荐」或输入关键词搜索
   - 商品详情：无路由（点击商品仅 toast「商品详情暂未开放」）
   - 购物车：`/pages/cart/index`
   - 结算：`/pages/checkout/index`
   - 订单列表：`/pages/order/list/index`
   - 订单详情：`/pages/order/detail/index?orderNo=<真实订单号>`
   - 我的：无独立路由，首页即个人入口
   - 业务员「我的提成」：`/packages/salesman/pages/commission/index`（需业务员账号；devMock 固定客户身份，无法进入）
   - 配送员「抢单大厅」：`/packages/delivery/pages/pool/index`；「我的配送」：`/packages/delivery/pages/tasks/index`（需配送员账号）
6. 使用开发者工具截图或系统截图工具保存 PNG；建议统一 375×812（或 390×844）。
