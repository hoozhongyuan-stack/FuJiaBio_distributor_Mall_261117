# A 批返工复评报告（工程质量）

- 评审对象：`80fa5a40faa14d2c129bd9f14bb51d0db4569f1d`（`fix(mp): 评审批次返工——拒收成功图/停用权限图、403 图标统一、热区与封面失败回退 [ci-full]`，分支 `feat/v2a-obs-shizhi`）
- 前序提交：`5b1ef96`（A 批观感止血）、`ac1d821`（登记 P-V2A-1~7、关闭 P-V2B2-10）
- 评审范围：仅复评 `80fa5a4` 差异（33 文件：1 文档 + 1 新增 PNG + 31 代码/样式/测试），前序仅作背景核对
- 评审方式：只读。代码在 `/tmp` 副本（`git archive 80fa5a4`）上运行测试与变异注入，工作区仓库零改动
- 行文约定：路径与行号均以 `80fa5a4` 为准（该版本未检出到工作区，故用带 SHA 的纯文本引用，不给会指向旧内容的链接）

---

## 1. 版本与 CI 核验

| 项 | 结果 | 证据 |
| --- | --- | --- |
| 评审版本 | `80fa5a4` = `origin/feat/v2a-obs-shizhi` 头提交 | `git branch -r --contains` |
| CI 对应提交 | ✅ 对应 | GitHub Actions run `52009671780` 的 `head_sha` = `80fa5a40faa14d2c129bd9f14bb51d0db4569f1d`，run_number 508，事件 push |
| CI 结论 | ✅ 全绿 | 7 个 job 全部 success：变更判定、admin+miniprogram typecheck/test/build（快检）、rust fmt/clippy/test、PostgreSQL modules、PostgreSQL integration、compose+docker build、ci-gate；标题含 `[ci-full]` 实际触发全量 |
| 本地测试 | ✅ 272/272 通过 | node v22.23.4，`npm run test`（`node --test tests/*.test.mjs`）：`# tests 272 / # pass 272 / # fail 0` |
| 本地 typecheck | ✅ 0 错误 | `tsc --noEmit` 退出码 0（覆盖 `onCoverError` 新增 `DatasetEvent` 类型用法） |

## 2. 结论

**通过（无需返工）。**

四项返工点（拒收成功图、403 图标统一、热区与封面失败回退、死样式清理）均真实落地，主行为有断言且经变异验证有效；登记完整、无撞号、关闭状态准确；403 无漏页；热区改动不影响布局；死样式无误删、无新增死引用；CI 与所评提交一一对应。发现的 5 项断言覆盖缺口与 2 项文档口径问题均为加固/整洁度建议，不构成阻断。

## 3. 阻断项

**无。**

未发现核心错误、数据风险或验收不符：无功能回归（272 测试全绿且变异验证确认关键断言有效）、无布局破坏（热区扩展全部绝对定位）、无死引用、登记与关闭状态与实现一致。

## 4. 核查明细

### 4.1 登记与关闭（P-V2A-1~7 / P-V2B2-10 / P-V2A-8~10）

- **P-V2A-1~7 完整登记** ✅：`docs/walkthrough/搁置决策.md` §9 七行齐全（:315-321），每行「议题/状态/当前实现与影响/待确认点」四列均有实质内容，关键实现点抽查属实（公告头图占位、`ph-map-route` 静态占位、类目关键词兜底、购物车/代客车 144rpx 封面换链等与代码/测试一致）。
- **关闭状态准确** ✅：
  - `P-V2B2-10`「已修复并关闭，A 批提交 `5b1ef96`」属实——`pages/marketing/page/index.wxss:40/89`、`pages/frequent/index.wxss:39/87` 存在纵向 flex + `margin-top: auto` foot 吸底；`tests/v2aAssetsIcons.test.mjs:531` 用例锁定名称双行、规格恒占位、foot 高度/上间距对齐。
  - `P-V2A-7` 状态更新为「部分清理，已登记（非阻断）」与差异一致：已清理 `*-glyph` 残留字体属性、4 个死样式与过期注释；`*-glyph` 类名未重命名、预留图标未裁剪——待确认点保留改名/裁剪，口径准确。
- **P-V2A-8~10 新增且无撞号** ✅：三行新增于 §9（:322-324）。全文 `P-V2A-1`~`P-V2A-10` 各仅一个登记行，无重复；与 `P-V2B2-8/9/10` 前缀不同不冲突；`P-V2B2-1~3` 撞号历史已按既定口径改为 `P-V2B2-4~6` 并留痕，无活重复行。
- 小瑕疵（建议）：§8 表内行序为 7 → 10 → 8 → 9，非顺序排列。

### 4.2 测试有效性与变异验证

共 272 条测试全绿；本批新增 4 条用例（`tests/v2aAssetsIcons.test.mjs:563` 拒收成功图、`:570` 403 统一、`:610` 热区、`:627` 死样式），并在既有购物车用例内扩展 binderror 回退断言（`:477-482`）。

变异验证（每次只注入 1 处变异，跑 `tests/v2aAssetsIcons.test.mjs`，目标用例必须失败）：

| # | 变异 | 预期 | 实际 | 判定 |
| --- | --- | --- | --- | --- |
| M1 | 拒收成功图换回 `empty-error` | 拒收用例失败 | `not ok 12` | ✅ 有效 |
| M2a | 发票列表 403 图标改回 `empty-invoice` | 403 用例失败 | `not ok 13` | ✅ 有效 |
| M2b | 注册停用态换回 `empty-review` | 403 用例失败 | `not ok 13` | ✅ 有效 |
| M3a | `empty__action::after` 高度改 64rpx | 热区用例失败 | `not ok 14` | ✅ 有效 |
| M3b | `empty__link` min-height 改 64rpx | 热区用例失败 | `not ok 14` | ✅ 有效 |
| M3c | 购物车 `stepper-btn::after` 左右改 -8rpx | 热区用例失败 | `not ok 14` | ✅ 有效 |
| M3d（探针） | 购物车 `stepper-btn::after` 上下改 0（纵向仅 56rpx） | 应失败 | **仍通过** | ⚠️ 断言缺口 |
| M4a | 回加 `.product-cover--empty` 死样式 | 死样式用例失败 | `not ok 15` | ✅ 有效 |
| M4b | `.shortcut-glyph` 回加 `font-size` | 死样式用例失败 | `not ok 15` | ✅ 有效 |
| M4c | 回加「不画缩略图」过期注释 | 死样式用例失败 | `not ok 15` | ✅ 有效 |
| M4d（探针） | `.poster-glyph` 回加 `font-size` | 应失败 | **仍通过** | ⚠️ 断言缺口 |
| M5（探针） | 删除购物车封面 `data-id="{{item.item_id}}"` | 应失败 | **仍通过** | ⚠️ 断言缺口 |
| M6（探针） | `onCoverError` 改为清空所有行（不按 id 匹配） | 应失败 | **仍通过** | ⚠️ 断言缺口 |
| M7（探针） | 删除 `check-circle@3x.png` 新素材 | 应失败 | `not ok 3 + not ok 12` | ✅ 既有素材断言兜底 |
| M8（探针） | 删除代客购物车封面 `binderror`/`data-id` 绑定 | 应失败 | **仍通过** | ⚠️ 断言缺口 |

结论：四个重点领域的**主行为断言均有效**；5 个探针暴露的均为覆盖面缺口（代码本身正确，见 4.4/4.5），列入建议。基线复核（还原全部变异后）15/15 通过，副本身分干净。

### 4.3 403 统一漏页核查

- 全量扫描小程序全部 WXML（含主包与业务员/配送/售后分包）：`wx:elif="{{forbidden}}"` / `state === 'forbidden'` / `wx:elif="{{notCourier}}"` / `state === 'disabled'` 分支共 **18 处 / 17 文件**，图标 **全部** 为 `/assets/empty/empty-permission@3x.png`，与测试硬编码的 17 文件清单一致，**无漏页**。
- 语义边界正确：E4 未登录（`empty-login`）、E5 审核中（`empty-review` 场景）、「活动仅对已登录开放」等非 403 态未被误改；注册页 forbidden 与 disabled 两个分支均进 `empty-permission`（与「停用进 E3」口径一致，仓库内 `docs/ui-refresh/S3` 等对 E3=身份停用/无权限的用法互相印证）。
- 引用合法性：分包页引用主包 `/assets/empty/...`（分包→主包，合法路径）；被替换下来的 `empty-commission`/`empty-visit`/`empty-pool` 在 E1/E2 仍有引用，无因本次统一产生的死引用。
- 备注：`empty-delivery`/`empty-invite`/`empty-performance`/`empty-error`/`empty-review` 现为 0 引用，属「素材随包落位、预留」既有口径（P-V2A-4），非本批引入的问题，建议后续裁剪评估一并处理。

### 4.4 binderror 回退是否真能回退

- **成立** ✅：主包 `pages/cart/index.wxml:76` 与代客 `packages/salesman/pages/assist/cart/index.wxml:73` 均为 `wx:if="{{item.cover_url}}"` 图片加 `binderror="onCoverError" data-id="{{item.item_id}}"`，`wx:else` 走无文字占位；`index.ts:257` / `:167` 的 `onCoverError` 按 `item_id` 精确置空 `cover_url` 并 `setData`，视图立即切换到占位分支，不产生二次 error 事件、不阻断行渲染。用例 `:477` 实测「换链封面置空后回占位」链路成立。
- 局限（不阻断，见建议）：`data-id` 绑定与「只清错误行」的 id 精确匹配未被断言锁死（M5/M6 通过）；代客购物车的 binderror 绑定完全无断言（M8 通过）——代码正确，但后续改动可能无声破坏回退。

### 4.5 热区改动与布局影响

- 实现：`styles/tokens.wxss:594` `.empty__action::after`（高 88rpx、`top:50%`+`translateY(-50%)` 居中，视觉 64rpx 不变）、`:604` `.empty__link`（`min-height:88rpx`、`inline-flex`、`padding:0 16rpx`、`margin-top:0`）；三处 `.stepper-btn::after`（购物车 `pages/cart/index.wxss:169`、代客 `assist/cart/index.wxss:185`、详情 `pages/product/detail/index.wxss:231`，四向 `-16rpx`）。`--layout-tap-target-min: 88rpx` 定义在 `tokens.wxss:265`。
- **不影响布局** ✅：
  - 所有 `::after` 均为绝对定位伪元素，不占文档流；`.stepper-btn`/`.empty__action` 新增 `position: relative` 不移动静态子元素（`stepper-icon` 等仍由 flex 居中）。
  - 购物车步进器 56+32=88rpx、详情 64+32=96rpx，横向扩展恰好填满 `.row-gap` 的 16rpx 间距（`app.wxss:45`，`--space-2`=16rpx），与「删除」按钮/数量格**零重叠**；详情与中间 `input` 仅 4rpx 边界相接（gap 12rpx < 16rpx），可忽略。
  - `.empty__link` 高度增大使文字居中下移约 19rpx、`.empty--inline` 场景块高约 +46rpx；`.empty` 容器 `min-height:480rpx` 远大于内容，常规空态无整体高度变化。属可接受的视觉差异，无遮挡/截断。
  - 边界：伪元素热区在与相邻可点元素的 16rpx 重叠带内按 DOM 顺序由后者命中（下一行/后置按钮优先），热区增强在个别方向被部分遮挡，但不会造成误触发放大。

### 4.6 死样式清理误删与死引用

- **无误删** ✅：被删 4 类（`.product-cover--empty` / `.cat-product-cover--empty` / `.detail-hero-empty` / `.sku-thumb--empty`）全库（WXML/TS/WXSS/测试）除测试反向断言外零引用。
- 字体属性清理对象（`.entry-icon`、`.profile-head .avatar`、`.shortcut-glyph`、`.cat-cart-glyph`、两处 `.placeholder__icon`）的节点内容**全部是 `<image>`**，`color`/`font-size`/`font-weight` 确属死属性，删除不影响渲染；`.poster-glyph`/`.photo-glyph` 本就无字体属性（P-V2A-7「已清理残留」措辞准确）。
- **无新死引用** ✅：新增 `packages/delivery/assets/icons/brand/check-circle@3x.png` 被拒收页引用且文件存在（删图变异被既有「引用可解析」断言拦截）；`onCoverError` 在两个页面 TS/WXML 成对；`empty-permission` 18 处引用均可解析（既有素材断言覆盖）。
- 注释修正属实：购物车骨架含 `sk-cart-thumb` + 步进占位节点，与新注释「缩略图 + 行内容 + 数量步进」一致，旧注释「接口无商品图字段，不画缩略图」确属过期。

## 5. 建议 / 待办（不阻塞合并）

1. **热区断言补纵向与居中**：`stepper-btn::after` 的 `top/bottom:-16rpx` 未断言（M3d：改成 0 测试仍绿，纵向热区退回 56rpx 无人拦截）；`empty__action::after` 的 `top:50%`+`translateY(-50%)` 居中同样未断言。建议正则补 `top/bottom` 与居中两笔。
2. **glyph 字体属性断言补全 4 处**：现仅锁 `.shortcut-glyph`/`.cat-cart-glyph`（M4d：`.poster-glyph` 回加 `font-size` 测试仍绿）；注释写「4 处」而循环只有 2 项。同批清理的 `.entry-icon`/`.avatar`/`.placeholder__icon` 也无断言。
3. **binderror 接线断言补齐**：补 `data-id="{{item.item_id}}"` 在封面 `<image>` 上的断言与「onCoverError 只清目标行」的行为断言（M5/M6 通过）；代客购物车补 `binderror`/`onCoverError` 断言（M8 通过）。当前代客购物车回退链路零测试覆盖。
4. **403 清单改扫描式**：现为硬编码 17 文件 + 260 字符窗口（marker 后首个图标），新增页面的 403 分支漏登记不会失败、窗口外挪动会误报。建议改为全量扫描 403 marker → 断言分支内图标，白名单仅作兜底。
5. **§8 表行序**：`P-V2B2-7/10/8/9` 调整为 7/8/9/10 顺序（纯整洁度）。
6. **manifest 口径落库**：提交说明称「manifest 修正 empty-error 异常结果页描述与 E3 停用图标口径」，但《青屿订货 · A 批小程序素材包 Manifest》不在本仓库、差异中也没有 manifest 变更，无法从库内核实。建议在 `搁置决策.md` 或交接说明登记 manifest 版本号与修正后的口径（或修正提交说明措辞），避免外部交付物与库内口径脱节。若 manifest 实际未同步修正，则「empty-error=异常结果页」描述与实现（成功页用 `check-circle`）不一致，需补修。

## 6. 未验证项

- 外部 Manifest 文档的实际修正内容（不在仓库，无法核实，见建议 6）。
- 微信开发者工具/真机渲染：88rpx 热区手感、`empty__link` 新视觉间距、封面 `binderror` 真机触发（本次为静态断言 + TS 桩测试，无真机/模拟器证据）。
- 上传包体（P-V2A-6 既有未验证项）延续未验证。
- 前序 `5b1ef96`/`ac1d821` 的既有实现仅按登记口径抽查（P-V2B2-10 修复、P-V2A-1~7 实现点），未逐行复评。

## 7. 复评说明

- 本复评只覆盖 `80fa5a4` 差异及受影响范围；未扩大到未改动页面的存量问题。
- 测试/变异全部在 `/tmp/rev80fa5a4` 副本执行，评审过程未改动被审代码、未触碰工作区 Git 状态，未做任何合并/推送动作。
- 复评聚焦修复差异结论：四项返工点修复真实、断言主行为有效；建议项均为测试加固与文档登记，可在后续小提交中补齐。
