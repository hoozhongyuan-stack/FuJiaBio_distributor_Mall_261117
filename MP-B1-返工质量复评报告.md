# MP-B1 返工质量复评报告（只读）

- **评审版本**：`5c04c58..19e85b7d37a6f4d48ff873c9a50173ee73d1a72c`（分支 `feat/mp-b1-customer-flow`，单条返工提交 `19e85b7d`）
- **评审范围**：`miniprogram/`（23 个文件）+ `docs/walkthrough/执行批次.md`
- **评审性质**：只读复评，未修改任何分支、未提交、未推送（变异验证均在 `/tmp` 临时 worktree 副本中进行并已还原）
- **评审日期**：2026-12-26

## 一、交付声称核实

| 声称 | 核实结果 | 证据 |
| --- | --- | --- |
| 改动边界仅 `miniprogram/` + `docs/walkthrough/执行批次.md` | ✅ 属实 | `git diff --name-only 5c04c58..19e85b7d` 共 24 文件，全部落在两处，无后端/配置越界 |
| CI run `51873997456` 七 job 全绿 | ✅ 属实 | run 页面 Status **Success**，对应 commit `19e85b7`、分支 `feat/mp-b1-customer-flow`；7 job：变更判定 / rust 快检 / admin+miniprogram 快检 / PostgreSQL 全量·modules / PostgreSQL 全量·integration / compose 断言+docker build / ci-gate，无失败标记（仅 6 条 Node 20 弃用警告，平台级） |
| `npm test` 193/193（新增 9 条） | ✅ 属实 | 本地 `19e85b7d` 检出运行：**193 tests / 193 pass / 0 fail**，`npm run typecheck` 干净；`mpB1CustomerFlow.test.mjs` 33 条（`5c04c58` 为 24 条，净增 9 条） |

## 二、两项 P2 复评

### P2-1 发票幂等键 —— 已解决

- **实现核实**（[order/detail/index.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-5aap4022/miniprogram/pages/order/detail/index.ts)，`onSubmitInvoice`）：`invoiceKey === ''` 时才 `newIdempotencyKey('invoice')`；失败分支仅 `status === 409` 时 `next.invoiceKey = ''`，其余保留；成功提交后清空；新增抬头成功后清空（参数变化换键）。
- **变异验证（两条均通过）**：
  1. 失败分支改回无条件 `invoiceKey: ''` → 测试「返工：发票提交失败保留幂等键…」**失败**（`失败后必须保留幂等键` 断言命中）✅
  2. 测试桩 `newIdempotencyKey` 改回恒同值 → 同一测试**失败**（`409 后重试应使用新键` 断言命中）✅
- 结论：断言为真实行为断言，锁住「重试复用首次键、409 换键」语义，非字符串噪声。遗留换键边界细节见 P3-1。

### P2-2 商品图公开 file_id —— 已解决

- **裸绑核查（全仓）**：`miniprogram/**/*.wxml` 全部 `<image>` 绑定逐一核过——商品封面（首页游客/登录两处、分类列表、商品详情主图与规格弹层缩图）与分类图标全部经 `resolvePublicFileImage(item.cover_url / detail.images[0] / icon_url, downloadPublicImage)` → `GET /files/{id}`；TS 侧无 `cover_url: item.cover_url` 类裸赋值。其余图片面（运营位 banner `hydrateImages`、售后举证、配送照片）走各自 file 下载管线，非本项范围，也非裸绑。
- **失败/非数字路径**：`publicFileId` 非数字返回 `null` → `''`；下载抛错 `catch → ''`；WXML 均有 `wx:else` 字形占位（商品详情「商」字块、首页 `product-cover--empty`、分类字形回退），**不会静默空图**，但失败无提示/重试，属静默降级为占位（与返工登记口径一致，可接受）。
- **变异验证（附加）**：商品详情主图改回裸绑 `images[0]` → 测试「返工：商品详情主图走公开文件下载…」**失败** ✅。
- 遗留性能细节见 P3-3。

## 三、本轮新增低风险修复核对

| 项 | 核实 | 证据 |
| --- | --- | --- |
| 瓶数筛选 fail-open | ✅ | `matchesPack` 对 `packFailed[key]` / `size === undefined` fail-open 保留，`packNotice` 轻提示；变异（去掉 fail-open）被测试杀死 |
| 详情并发 ≤6 | ✅ | `mapWithConcurrency(missing, 6, …)`；变异（放开不限流）被纯逻辑 + 页面两条测试杀死 |
| `skuMaxQty` 按可售库存 | ✅ | `min(99, stock_available)`，零库存/不可加购单位禁用并拦截点击；页面行为断言覆盖 |
| 地址内部 ID 移除 | ✅ | `#{{item.address_id}}` 与 `.address-id` 已删，静态断言锁定 |
| 422 字段标签 | ✅ | 商品详情/购物车改规格统一 `fieldLabel`，行为断言 `/数量：库存不足/` |
| 购物车改规格未命中报错 | ✅ | 移除 `?? details[0]` 回退，报错提示；变异（恢复回退）被行为 + 静态测试杀死 |
| 售后按 `order_no` 匹配 | ✅ | `items.find(order_no === this.data.orderNo)`，`AfterSale.order_no` 类型存在；变异（退回 `items[0]`）被测试杀死 |
| 命中区扩展 | ✅ | 分类排序/订单筛选/结算地址行升至 `--layout-tap-target-min`，加购圆钮 `::after` 扩到 88rpx；真机命中未验（登记为未验证项） |

## 四、新测试有效性

- **9 条新增测试均为有效行为断言**：共执行 7 个变异（发票清键、幂等键恒同桩、主图裸绑、售后 items[0]、购物车回退 details[0]、瓶数 fail-open 移除、并发不限流），**全部被对应行为测试杀死**（各 1–2 条测试失败），证明不是摆设断言。
- **静态守卫段存在噪声（P3-2）**：发票键正则断言 `!/status === 409[\s\S]{0,80}invoiceKey/ || includes("next.invoiceKey = ''")` 恒真（变异 1 下该静态测试仍通过，仅行为测试捕获）；`?? details[0]` 断言重复两遍；`includes('resolvePublicFileImage')` 存在性断言偏弱（好在有行为测试兜底）。

## 五、问题分级

### P0
无。

### P1
无。

### P2
无。

- 发票幂等键（上轮 P2）：**已解决**（变异验证通过，见二·P2-1）。
- 商品图裸绑 file_id（上轮 P2）：**已解决**（全仓绑定核查 + 变异验证通过，见二·P2-2）。

### P3（不阻断，建议后续批次处理）

1. **发票幂等键换键边界与登记口径不完全一致**：`onSelectInvoiceTitle` 对任意抬头点击（含重复点已选中项）都清空 `invoiceKey`，并非「仅 409 或参数变化换键」；反之 `onOpenInvoice` 重开弹层会把选中重置为 `titles[0]` 却保留旧键（参数变了键未换）。若失败重试前用户重新点选抬头，会换新键，理论上仍可能重复开票。建议按 `selectedTitleId` 实际变化才清键。位置：[order/detail/index.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-5aap4022/miniprogram/pages/order/detail/index.ts) `onSelectInvoiceTitle` / `onOpenInvoice`。
2. **静态守卫无效/重复断言**：发票键正则恒真、`?? details[0]` 断言重复两行，属字符串噪声，可能产生虚假安全感。建议删除或改为行为断言。位置：[mpB1CustomerFlow.test.mjs](file:///workspace/FuJiaBio_distributor_Mall_261117-5aap4022/miniprogram/tests/mpB1CustomerFlow.test.mjs) 静态测试第 5 节。
3. **商品图下载无缓存、列表下载不限并发**：`downloadStoredFile` 每次渲染全量 `wx.downloadFile`，分类列表图片 `Promise.all` 全量并发（详情拉取已限 6，图片未限），大列表弱网下重复下载。建议 file_id→路径缓存或复用 `mapWithConcurrency`。位置：[request.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-5aap4022/miniprogram/utils/request.ts) `downloadStoredFile`、[category/index.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-5aap4022/miniprogram/pages/category/index.ts) `loadProducts`（既有行为，取图改造后更明显）。
4. **文案兜底略怪**：库存上限为 0 的兜底路径会提示「最多可购 0 件」（正常已被禁用拦截，仅极端路径）。位置：[cart/index.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-5aap4022/miniprogram/pages/cart/index.ts) / [product/detail/index.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-5aap4022/miniprogram/pages/product/detail/index.ts) `onEditQtyPlus`/`onQtyPlus`。

## 六、未验证项

- 沙箱无微信开发者工具/真机：WXML/WXSS 渲染、TabBar 与固定底条层级、`::after` 扩热区真实点击命中、定位/相机/支付拉起均未真机复核（与返工登记一致，留 MP-B6）。
- CI 核实方式：经 run `51873997456` 页面（Status Success + 7 job 清单 + 无失败标记）确认；GitHub API 匿名限流，未能逐 job 拉取 `conclusion` 字段逐项比对。
- 后端幂等键在 409/同键不同参时的实际语义依赖服务端实现，本次未验证服务端。

## 七、结论

**通过。** 上轮两项 P2 均已解决且经变异验证测试有效；本轮低风险修复全部落地，测试 193/193、typecheck、CI 七 job 声称均可核实；改动边界未越界。遗留 4 项 P3 建议并入后续批次，不阻断合并。
