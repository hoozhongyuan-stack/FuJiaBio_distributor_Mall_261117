# A 批返工提交复评报告（设计 / UI·UX）

| 项 | 内容 |
| --- | --- |
| 复评对象 | `80fa5a40faa14d2c129bd9f14bb51d0db4569f1d` — `fix(mp): 评审批次返工——拒收成功图/停用权限图、403 图标统一、热区与封面失败回退 [ci-full]` |
| 差异基线 | 父提交 `ac1d82181930af74c17b8423982f83be88f28dd0`（前序链路 `5b1ef96` A 批观感止血 → `ac1d821` 文档登记 → `80fa5a4` 返工） |
| 差异规模 | 33 个文件，+190 / −74（1 个新增 PNG，其余为 WXML/WXSS/TS/测试/文档） |
| CI | GitHub Actions run `52009671780`（head_sha 即 `80fa5a4`，event=push）conclusion=success；7 项 check-run 全部 success（ci-gate、PostgreSQL 全量 integration/modules、compose+docker build、rust、admin+miniprogram typecheck/test/build、变更判定） |
| 复评方式 | 只读差异复评：`git show 80fa5a4` 全量 diff + 导出该 SHA 完整树至 `/tmp` 交叉核验；素材与 `/home/trae/handoff/A批素材` MD5 比对；本地 `node --test tests/v2aAssetsIcons.test.mjs` 复跑；GitHub API 独立核验 CI。未修改工作区任何受版本控制文件 |
| 复评日期 | 2026-12-27 |

---

## 一、总结论：✅ 通过

- **前序 2 个阻断项均确认闭环**，修复方式与设计状态规范（`states-spec` / A 批素材 Manifest §6、§8）口径一致。
- 差异范围内**未发现新的视觉错误、层级/语义错位或阻断级热区问题**；图标资产与交付素材字节一致，热区扩大采用视觉尺寸不变的 `::after` 方案，未引发布局位移。
- 发现 **5 项非阻断建议（S1–S5）**，均为一致性、极端相邻热区与真机验证类，可并入既有 P-V2A-7 后续样式清理批次，不影响本次合并结论。
- 文档登记/关闭与代码实际状态相符。

> 说明：当前沙箱工作树 HEAD 为祖先提交 `588cdcc`，返工提交在远端对象库中，本报告所有行号均对应 **`80fa5a4` 树**（可用 `git show 80fa5a4:<path>` 复核）。前序评审原报告未随任务下发到本沙箱，2 个阻断项依据返工提交说明、`ac1d821` 登记文档、Manifest 修正口径与测试断言还原并逐项验证。

---

## 二、阻断项闭环核验（2/2 关闭）

### 阻断 1：配送拒收「登记成功」结果页误用失败图标 `empty-error`（失败 X）—— ✅ 已闭环

**原问题**：拒收登记成功结果页使用 `empty-error@3x.png`（E6 加载失败/异常结果语义，图形为 X），成功/失败语义颠倒，与同页「登记成功」toast 及成功文案冲突。

**修复证据**：

1. 图标替换：`miniprogram/packages/delivery/pages/reject/index.wxml:27`
   - 现引用 `/packages/delivery/assets/icons/brand/check-circle@3x.png`（品牌蓝圆形对勾），`mode="aspectFit"`，节点仍为原 `.result-icon`，未改结构。
2. 渲染条件确为「成功」：`reject/index.ts:201-216` 中 `result` 仅在 `await rejectTask(...)` 正常返回后 `setData`，随后 `wx.showToast({ title: '登记成功', icon: 'success' })`；异常进入 `catch`（409 冲突等），不会写入 `result`。WXML 结果卡（标题 `已登记整单拒收，退回仓库待验收` / `已登记异常，任务回到待配送`、`status_tone`、`return_inbound_no`）只在该成功分支出现。
3. 资产保真：新增 PNG（1845 B）与素材包 `/home/trae/handoff/A批素材/png/brand/check-circle@3x.png` **MD5 完全一致**（`9784292917a165893817c13750cf4ceb`）；目视检查为品牌蓝 `#2463EB` 圆环 + 对勾，线宽/圆角与线性图标族一致，无模糊、无杂边。
4. 无布局回归：`.result-icon` 沿用 `--empty-icon-size-inline` 尺寸与既有居中、`margin-bottom`（`reject/index.wxss` 未在本提交改动尺寸规则），同尺寸换图不产生位移。
5. 口径一致：与注册页「已通过审核」成功态（`pages/register/index.wxml:55` 主包 `check-circle`）及 Manifest §5.8/§6「成功结果用 `check-circle`，`empty-error` 仅用于失败/取消结果页」一致；测试 `tests/v2aAssetsIcons.test.mjs:563` 锁定「reject 成功页含 check-circle 且不再含 empty-error」，通过。

**结论**：语义、资产、视觉、测试四层均闭环。

---

### 阻断 2：注册「采购账号已停用」误用审核中图标 `empty-review`，且全站 403/越权空态图标不统一 —— ✅ 已闭环

**原问题**：

- 停用态（E3 无权限/停用语义）使用 `empty-review`（E5 审核中时钟语义），状态与插画错配，易让用户误以为「仍在审核」；
- 全站 403 / 越权 / 非本角色分支各自使用业务插画（提成、拜访、邀请、业绩、客户、地址、优惠券、发票等），同类「无权限」体验不统一。

**修复证据**：

1. 停用态改图：`pages/register/index.wxml:46-51`（`state === 'disabled'`）图标改为 `/assets/empty/empty-permission@3x.png`，标题「采购账号已停用」、说明「请联系业务员或商家处理后再下单」、出口「回到我的」均保留；同页 `forbidden`（:23-28）同为 `empty-permission`。
2. E5 审核中语义未被掏空：注册 `pending` 分支（`register/index.wxml:31-43`）为信息卡形态（状态行 + 「查看审核进度」），本就不依赖 `empty-review` 插画；全树 WXML 已无 `empty-review` 引用，该素材按 Manifest §6 作为 E5/售后审核中规范资产保留，不属误删。
3. **全站统一全量枚举（17 个 WXML 文件、18 个图标节点）**，与代码中的权限分支一一对应，无遗漏、无误伤：

| # | 文件（`miniprogram/` 下） | 对应权限分支/文案 |
| --- | --- | --- |
| 1 | `pages/register/index.wxml` | `forbidden` 非采购客户（:24）+ `disabled` 已停用（:47），**一页两节点** |
| 2 | `pages/profile/index.wxml` | `forbidden`（:64，含 courier 专属「配送工作台」动作） |
| 3 | `pages/frequent/index.wxml` | `forbidden`（:70） |
| 4 | `pages/address/list/index.wxml` | `forbidden`（:28） |
| 5 | `pages/coupon/center/index.wxml` | `forbidden`（:48） |
| 6 | `pages/invoice/list/index.wxml` | `forbidden`（:75） |
| 7 | `pages/order/detail/index.wxml` | `forbidden`（:63，越权单） |
| 8 | `packages/delivery/pages/fees/index.wxml` | `forbidden`（:62） |
| 9 | `packages/delivery/pages/home/index.wxml` | `notCourier` 非配送员（:57） |
| 10 | `packages/delivery/pages/task/detail/index.wxml` | `forbidden`（:98，「这单不属于你的配送任务」越权，不暴露任务存在性） |
| 11 | `packages/salesman/pages/home/index.wxml` | `forbidden`（:38） |
| 12 | `packages/salesman/pages/customer/detail/index.wxml` | `forbidden`（:46） |
| 13 | `packages/salesman/pages/commission/index.wxml` | `forbidden`（:78） |
| 14 | `packages/salesman/pages/follow-up/index.wxml` | `forbidden`（:27） |
| 15 | `packages/salesman/pages/invite/index.wxml` | `forbidden`（:41） |
| 16 | `packages/salesman/pages/performance/index.wxml` | `forbidden`（:44） |
| 17 | `packages/salesman/pages/visit/index.wxml` | `forbidden`（:27） |

   - 其中本提交实际改图 **15 个文件 / 16 个节点**；`profile`、`frequent` 两处未在本提交 diff 内，在父提交 `ac1d821` 树（即 `5b1ef96` 基线）已是 `empty-permission`，本次按全站口径一并复核。
   - 逐分支核对：仅替换 `<image src>`，**标题/说明/出口按钮/数据绑定/`wx:if` 条件均未改动**；越权页「不暴露任务存在性」、profile 配送员专属动作等差异化处理保留，统一的是插画语言而非业务文案与出口，层级正确。
4. 无误伤：原业务插画（`empty-commission`/`empty-delivery`/`empty-visit`/`empty-invite`/`empty-performance`/`empty-address`/`empty-coupon`/`empty-invoice`/`empty-customers` 等）剩余引用全部位于 **E1/E2 列表空态**（如「还没有提成记录」「暂无拜访记录」），语境正确，未被替换成权限锁。
5. 视觉与层级：`empty-permission@3x.png` 为灰蓝（`#5E6C85` 系）锁形插画，与空态插画族同尺寸、同 `aspectFit`、同 `.empty__icon` 槽位；17 处替换不改变任何布局参数。同页并存的不同状态（如注册页 login/forbidden/pending/disabled/approved）图标语义可区分，forbidden 与 disabled 共用锁形但标题、说明不同，符合 Manifest「E3 覆盖无权限/停用」的规定。
6. 规范与测试：Manifest §6 已修正为「`empty-permission` 用于 E3 无权限/停用（含 register 停用态、全站 403/越权/非本角色）」「`empty-review` 仅 E5 审核中」；测试 `v2aAssetsIcons.test.mjs:570` 枚举上述 17 文件断言权限分支必含 `empty-permission` 且不得残留旧业务插画，通过。

**结论**：阻断关闭，且「统一」做了正确的边界控制（只统一权限类分支，未泛化到普通空列表）。

---

## 三、其余差异逐项复核

### 3.1 购物车封面 `binderror` 回退（主购物车 + 代客购物车）—— ✅ 通过

- `pages/cart/index.ts:257`、`packages/salesman/pages/assist/cart/index.ts:167` 新增 `onCoverError(event)`：按 `data-id` 定位行，以不可变 `map` 更新该行 `cover_url = ''`，含 `Number(id)` 守卫，找不到行时安全返回。
- WXML（`pages/cart/index.wxml`、`packages/salesman/pages/assist/cart/index.wxml`）：封面 `<image>` 增加 `binderror="onCoverError"`，并以 `wx:if="{{item.cover_url}}" / wx:else` 回退到本地无文字占位 `/assets/placeholder/ph-product-square@3x.png`（素材存在，144rpx 方形槽位保持不变）。
- 无死循环：出错的远程 `<image>` 节点被 `wx:if` 销毁，替换为包内本地占位（不会再触发同一 error）；行 key 为稳定 `item_id`，`setData` 后不会错位复用。
- 测试 `v2aAssetsIcons.test.mjs:494` 覆盖游客态零图片请求；新增用例覆盖 `onCoverError` 后对应行 `cover_url` 清空并渲染占位，通过。
- 范围说明：本提交仅覆盖两个购物车（本次差异范围）；商品详情/专题等其他远程封面未在本次改动内，不属本次缺陷，是否推广建议见 S5 之外的后续观察。

### 3.2 空态 / 步进器热区 ≥88rpx —— ✅ 通过（附 2 条低风险建议 S2/S3）

统一令牌：`styles/tokens.wxss:265` 新增/明确 `--layout-tap-target-min: 88rpx`。

| 控件 | 视觉尺寸 | 热区实现 | 实际热区 |
| --- | --- | --- | --- |
| 空态主按钮 `.empty__action`（`tokens.wxss:575-602`） | 高 `--empty-action-height: 64rpx`（:309），`min-width:240rpx` + `padding:0 32rpx`（:310、:580-584） | `::after` 绝对定位、`top:50%` + `translateY(-50%)`、高 88rpx（:594-602），垂直方向上下各外扩 12rpx；水平与按钮同宽（≥240rpx） | ≥240 × 88rpx |
| 空态文字链 `.empty__link`（`tokens.wxss:604-615`） | caption 文字 | 改 `inline-flex` 居中 + `min-height:88rpx` + `padding:0 16rpx`，`margin-top:0` | 高度 88rpx，宽度=文字+32rpx（短文案亦≥88rpx 量级，如「复制 request_id」） |
| 购物车步进器 `.stepper-btn`（`pages/cart/index.wxss:155-177`，代客 cart 同构） | 56 × 56rpx（:157-158） | `::after` 四边 `−16rpx`（:169-176） | **恰好 88 × 88rpx** |
| 商品详情/SKU 步进器（`pages/product/detail/index.wxss:218-240`） | 64 × 64rpx（:219-220） | 同上 `−16rpx`（:231-238） | 96 × 96rpx（≥88） |

碰撞与层级核查（重点防「热区扩大后误触相邻控件」）：

- 购物车：步进器 minus/plus 之间的 `.stepper-qty` 为纯展示 `<view>`（无点击事件），伪元素覆盖其边缘不产生功能冲突；plus 与右侧 `.remove`（`index.wxss:186-188`，`margin-left:20rpx` + `padding-left:20rpx` + 左分隔线）之间至少有 20rpx margin，伪元素右外扩 16rpx **止于删除按钮边框前约 4rpx**，不与「删除」热区重叠。
- 商品详情：`.stepper` 为 `gap:12rpx` 的 flex（`index.wxss:211-215`），伪元素外扩 16rpx 会越过间隙约 **4rpx** 到相邻数量输入框边缘（见 S3，建议真机确认原生 input 聚焦）。
- 空态：`.empty` 为无 `gap` 的 flex column（子项间距由各自 margin 控制）；`.empty__action::after` 下沿外扩 12rpx，当按钮与 `.empty__link` **直接相邻**时（如 `pages/register/index.wxml:10-11` 错误态），会与文字链 88rpx 盒顶部约 12rpx 的纯内边距条带相交，文字本身在盒内居中（顶部留白约 27rpx），不影响点按文字，但两个热区存在透明交叠（见 S2）。
- 事件模型：`bindtap` 仍绑定在原节点（按钮/步进器），`::after` 属于该节点的命中区域，未新增节点、未改变事件委托与 `catchtap` 结构；`submitting`/`disabled` 态的防重复提交逻辑（如 reject 页 `if (this.data.submitting) return`）不受热区影响。
- 测试 `v2aAssetsIcons.test.mjs:610` 静态断言令牌值、`.empty__action::after`/`.empty__link`/两处 `.stepper-btn::after` 的 88rpx 扩展，通过。

### 3.3 死样式与过期注释清理 —— ✅ 通过

- 删除的 4 个死类 `.product-cover--empty`、`.cat-product-cover--empty`、`.detail-hero-empty`、`.sku-thumb--empty`：在 `80fa5a4` 全树 WXML/TS 中**已无任何引用**（仅测试 :627 起以负向断言锁定「不得复活」），删除安全。
- 移除字体属性的节点均已换成 `<image>`，逐一核实无残留文字子节点：
  - `.entry-icon`（`pages/index/index.wxss:121-135`）→ `.entry-icon-img` 图片；
  - `.profile-head .avatar`、`.shortcut-glyph`（`pages/profile/index.wxss:42-51、101-109`）→ `.avatar-img`、`.shortcut-glyph-img` 图片（`profile/index.wxml:117`）；
  - `.cat-cart-glyph`（`pages/category/index.wxss`）→ `.cat-cart-icon` 图片（`category/index.wxml:54`）；
  - `.placeholder__icon`（`pages/marketing/home/index.wxss:89-96`、`marketing/page/index.wxss`）→ `<image class="placeholder__icon">`，无文字。
  因此删除 `color/font-size/font-weight/line-height` 不会造成文字裸奔或默认字号闪烁。
- 注释更新与代码一致：购物车骨架注释改为「缩略图固定 144rpx，骨架同构（含封面位）」，与实际骨架结构相符；`pages/category/index.ts:42` 补充「无 icon_path 时按名称关键词回退临时图标」说明，与 P-V2A-3/P-V2A-10 登记一致。
- 测试 `v2aAssetsIcons.test.mjs:627` 断言死类与过期注释清除，通过。
- 遗留（已在 P-V2A-7 如实登记，非本次返工范围）：4 处 `*-glyph` **类名**尚未重命名为 `*-icon/*-img`，仅清了字体属性，不影响渲染。

### 3.4 文档登记 / 关闭 —— ✅ 与代码一致

- `docs/walkthrough/搁置决策.md`：
  - 父提交 `ac1d821`（仅改该文档，+15/−1）新增 §9 并登记 **P-V2A-1～P-V2A-7**，同时在 §8 将 **P-V2B2-10** 标记「已修复并关闭，A 批提交 `5b1ef96`」（含 foot 对齐的具体实现与测试锁定说明）。
  - 本提交 `80fa5a4` 再改该文档 5 行：更新 **P-V2A-7** 为「字体属性已清理、类名未重命名」的真实中间态，新增 **P-V2A-8**（`›`/`✓` 符号未统一）、**P-V2A-9**（配送 E1/E2 共用插画）、**P-V2A-10**（公告头图位与类目关键词误判风险）。
  - 逐条核对：P-V2A-1/2/3/5/6/8/9/10 均标「待确认/已登记（不阻塞）」，现象、当前实现、影响面、待确认点四要素齐全；P-V2A-7 的「部分清理」措辞与代码完全相符（未夸大为全部完成）；P-V2B2-10 关闭证据（双行名称、规格恒占位、foot 吸底、测试）与 `5b1ef96` 及现树一致。
- A 批素材 `manifest.md`（位于共享交接目录，非本仓库跟踪文件）：§5.8/§6 已修正为成功结果 `check-circle`、`empty-error` 仅限失败/取消结果页（明示「不用于登记成功页」）、`empty-permission` 覆盖 E3 停用与全站 403/越权、`empty-review` 仅限 E5 审核中；与本次代码及测试口径一致。

---

## 四、新视觉 / 层级 / 热区问题专项结论

- **视觉**：未发现新问题。两处换图均使用设计交付包内的正确素材（MD5 一致），尺寸槽位、`aspectFit`、间距 token 未变；17 处权限空态共用同一锁形插画，反而消除了同语义多插画的视觉噪音。
- **层级/语义**：未发现新问题。成功/失败、停用/审核中两对易混状态已各归其位；权限统一未越界到 E1/E2 列表空态；差异化文案与出口（越权不暴露存在性、配送员专属动作）保留；结果卡仅在成功分支渲染，条件正确。
- **热区**：主按钮、文字链、两类步进器均达到 ≥88rpx 标准且视觉尺寸不变；已排查与相邻「删除」「数量框」「文字链」的几何关系，无阻断级重叠误触。仅存 2 处低风险透明交叠/原生控件边缘问题（S2、S3），需真机走查确认。
- **只读边界**：复评全程未修改工作区文件（`git status` 干净，HEAD 仍在 `trae/agent-7c0d86600e503fb9`）；所有临时导出与依赖安装均在 `/tmp`。

---

## 五、非阻断建议（建议项，与阻断分开；不影响「通过」结论）

| 编号 | 级别 | 建议 | 位置/证据 |
| --- | --- | --- | --- |
| S1 | 一致性 / 包体（轻微） | 拒收页新增的分包资产 `packages/delivery/assets/icons/brand/check-circle@3x.png` 与主包 `assets/icons/brand/check-circle@3x.png` **字节完全相同**（同为 1845 B、MD5 `97842929…`）。同提交权限图已统一引用主包 `/assets/empty/...`，建议拒收页也直接引用主包 `/assets/icons/brand/check-circle@3x.png`（与 `register/index.wxml:55`、`profile/index.wxml:129` 一致），消除分包重复；若团队约定「配送分包品牌图自包含」，则请在后续分包素材治理文档中明确该规则并同步测试断言。当前仅多约 1.8 KB，不阻断。 | `packages/delivery/pages/reject/index.wxml:27`；两个 PNG 路径 |
| S2 | 热区细节（低） | `.empty__action::after` 下沿外扩 12rpx，与直接相邻的 `.empty__link`（`min-height:88rpx`、`margin-top:0`）顶部透明内边距条带相交；当前仅覆盖无文字的 padding 条，不影响文字点按。建议给 `.empty__link` 加 `position:relative; z-index:1`，或在按钮/文字链之间保留 ≥12rpx 间距，彻底消除相邻命中区交叠。E6「重新加载 + 复制 request_id」组合在 register、reject、sign、visit、fees 等多页同构，建议统一处理。 | `styles/tokens.wxss:594-615`；`pages/register/index.wxml:10-11` |
| S3 | 真机验证（低） | 商品详情/SKU 步进器 `::after` 外扩 16rpx，越过 `gap:12rpx` 后约 4rpx 覆盖相邻原生数量输入框 `.stepper-input` 的左右边缘。微信原生 `input` 命中与同层渲染在不同基础库表现有差异，建议在微信开发者工具 + 一台真机上验证：点输入框左右缘能正常聚焦、数字录入不被步进器伪元素拦截；如有拦截，给输入框 `position:relative; z-index:1`（或把步进器热区外扩限制为垂直方向）。 | `pages/product/detail/index.wxss:211-240` |
| S4 | 代码整洁（nit） | 三处步进器 WXSS 在 `.stepper-btn::after {}` 规则后残留连续两个空行（`pages/cart/index.wxss`、`packages/salesman/pages/assist/cart/index.wxss`、`pages/product/detail/index.wxss`），建议随 P-V2A-7 样式清理顺手收敛，并在该批次完成 4 处 `*-glyph` 类名重命名。 | 同上 |
| S5 | 设计基线可追溯（流程） | 本次 Manifest 口径修正在共享交接盘 `/home/trae/handoff/A批素材/manifest.md`，不在 Git 仓库内，跨沙箱/后续批次可能丢失版本。建议将该版 Manifest（含 §5.8/§6 修正）归档进仓库 `docs/ui-refresh/` 或在 `搁置决策.md §9` 记录其归档位置与版本号，使「图标—状态」基线可随代码追溯。 | `/home/trae/handoff/A批素材/manifest.md` |

---

## 六、已执行验证与未验证项

**已验证**

- 全量 diff 逐文件审查（33 文件），并在 `80fa5a4` 完整导出树上做引用完整性核查（WXML/TS/WXSS 交叉搜索）。
- 17 个权限分支与 17 个 `empty-permission` 引用文件全量对账；旧业务插画剩余引用逐处确认均为 E1/E2 空态。
- 新增 `check-circle@3x.png` 与设计交付素材 MD5 比对一致；`empty-permission` 目视语义正确。
- 热区几何核算（含与相邻控件的间距/重叠计算）。
- 本地复跑 `node --test tests/v2aAssetsIcons.test.mjs`：**15 个用例全部通过**（在 `/tmp` 导出树临时安装 `typescript` 仅用于测试运行，未触碰工作区）。
- GitHub API 独立核验 CI run `52009671780`：head SHA、success 结论与 7 项 check-run 状态。
- 文档 §8/§9 登记内容与代码现状逐条核对。

**未验证（只读复评的固有限制，不构成阻断）**

- 未启动微信开发者工具/真机做运行时渲染与手势实测；CI 的 miniprogram 快检覆盖 typecheck/test/build，但不覆盖小程序运行时渲染、`binderror` 真实触发与原生 input 命中。建议合并后按 S2/S3 涉及页面做一次轻量真机走查：拒收成功页、注册停用态、购物车断链封面回退、步进器连点与数量输入、错误态「按钮 + request_id 链接」相邻点按。
- 未核验微信上传包体积（P-V2A-6 已登记为后续事项），本次未改 `project.config.json`，与该登记一致。

---

## 七、复评结论

**通过（Approve）**。A 批返工提交 `80fa5a4` 完整关闭前序 2 个设计阻断（成功页图标语义颠倒、停用态错配审核中图标 + 全站权限空态不统一），购物车封面容错、88rpx 热区与死样式清理均按设计规范落地，文档登记真实、关闭有据，无新增视觉/层级/阻断级热区问题。S1–S5 为非阻断建议，建议纳入 P-V2A-7 后续样式/资产治理批次，并安排一次 S2/S3 真机快速走查。
