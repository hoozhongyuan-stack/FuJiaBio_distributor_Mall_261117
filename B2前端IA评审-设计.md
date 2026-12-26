# B2 前端 IA 评审报告（设计）— V2-B-04 IA 收敛 + V2-B-07 订单卡口径

- **评审对象**：分支 `feat/v2b-b04-ia-b07-order-summary`，候选提交 `80a1391b7df8ed5f94f695b3d865899e72b3258d`（单提交，父提交 `a7a73806b8001ef491af8071bfb2ff3559ce6182` = `origin/main`，即 B1 合并点）
- **CI**：run `51977725486` 全绿（采用任务给定结论；沙箱 `gh` 无 token，未独立调取 Actions 页面）。本地在候选提交的只读 worktree 复跑等效验证：`npm run typecheck` 0 错误；`npm test` **243/243 通过、0 失败**（含新增 `miniprogram/tests/v2b2IaOrderSummary.test.mjs` 6 条、`aftersalePages.test.mjs` 同步改动）。
- **对照基线**：`/home/trae/handoff/B批工单.md` V2-B-04（`:88-108`）、V2-B-07（`:158-176`）、决策 D5（`:252`）、D7（`:254`）；`/home/trae/design-input/specs/extracted/tokens/design-tokens/states-spec.html`；`miniprogram/styles/tokens.wxss`；设计稿 `/home/trae/design-input/html-mockups/mini-shop.html` P01（`:147`）、P06（`:342-343`）、P11（`:251`）。
- **评审方式**：只读。已 `git fetch` 目标分支并在 `/tmp/review-80a1391` 建 detached worktree 逐行审阅；**未改动候选代码、未移动工作区仓库分支**（工作区仍在本地 `trae/agent-72b91dfeedec7b16` @ `a7a7380`，干净）。
- **行号基准**：本报告所有 `文件:行号` 均对应候选提交 `80a1391`。当前工作区检出的是父提交，同名文件行号会有偏移；在 GitHub 查看时请锁定该 commit。

---

## 一、评审结论

**需返工（轻微）——1 项 P1 决策闭环；无 P0，无功能/死链/测试阻断。**

代码层面，V2-B-04 的「首页 4 主快捷 + 角色卡、重复入口归并『我的』、不删页不删路由」与 V2-B-07 的 D5=A「款/件摘要、不展开 items」均已如实落地，骨架格位、热区、Token、身份显隐、游客 E4 与测试质量达到合并线。唯一阻断项是**已批准 D7 目标 IA 清单之外仍保留 1 个重复入口（P-V2B2-1「去分类选购」），且缺 D7 级别的保留理由**（工单 `:99`「每个入口有唯一归属；确需双入口的，D7 需记录理由」、`:105`「无未说明的重复入口」）。

闭环路径二选一，成本都很低：

1. **追认（无需改码）**：产品/设计（请 LEO 转用户）对 `P-V2B2-1` 给出书面保留结论与唯一归属理由，补进 PR 描述或 `docs/walkthrough/搁置决策.md:287`，本项即关闭，结论可改判**通过**；
2. **移除（约 10 行小返工）**：删除 `miniprogram/pages/profile/index.wxml:161-163` 入口行、仅被该行使用的 `goCategory`（`miniprogram/pages/profile/index.ts:420-422`），并同步 `miniprogram/tests/v2b2IaOrderSummary.test.mjs:293`（9 行计数）、`:354`、`:367`（`goCategory`/`switchTab` 断言）。删除后「分类」仍有底部自定义 TabBar 与首页「快速订货」（`pages/index/index.wxml:170`）两个入口，不产生死链。

> 说明：开发在 `搁置决策.md:287` 将该项自标为「待产品确认（不阻塞）」。设计评审依据 D7 是 V2-B-04 的硬前置（工单 `:95`、`:254`「产品 + 设计」裁决）及验收 `:105` 的唯一归属要求，将其**上调为合并前应闭环的 P1**；是否接受追认由 LEO/产品裁定。

---

## 二、阻断项（P1）

### P1-1 「我的」保留 D7 清单外的「去分类选购」，构成分类页第三入口，唯一归属未闭环

- **位置**：`miniprogram/pages/profile/index.wxml:161-163`（`bindtap="goCategory"` → `miniprogram/pages/profile/index.ts:420-422` `wx.switchTab` 到 `/pages/category/index`）。
- **事实**：
  - 工单批准的「我的」单一列表为：订单 4 格 ＋ 优惠券/领券中心、收货地址、我的发票、我的售后、活动首页、消息中心、联系客服、协议（`B批工单.md:99`），**不含「去分类选购」**；设计稿 P06（`mini-shop.html:342-343`）同样无此行（P06 末尾为客服/协议/切换演示身份）。
  - 分类当前已有两个合规入口：底部自定义 TabBar「分类」（`miniprogram/app.json:22-30`，`"custom": true`，list 含 `pages/category/index`）与首页 4 主快捷之首「快速订货」（`pages/index/index.wxml:168-172`，同样 `switchTab` 分类）。「我的」这一行是**第三个同目的地入口**，与本次「收敛重复入口、唯一归属」的目标方向相反。
  - 该行为基线既有、非本次新增；开发未自行删除（符合工单 `:95`「开发不得自行删减入口」的流程约束），并在 `docs/walkthrough/搁置决策.md:287` 登记 `P-V2B2-1`、`docs/walkthrough/执行批次.md:421` 标注待确认——流程留痕正确，但**裁决本身尚未落地**。
- **设计意见**：建议移除（分类是 Tab 级目的地，全局 TabBar 已保证一键可达；「我的」作为个人服务列表保留此行会稀释分组边界）。若产品基于真实埋点/客诉认为确需保留，则按工单 `:99` 末句由 D7 补充书面理由（例如面向未审核客户的唯一逛品出口——但该诉求已由首页游客 E4 文字链「先逛逛分类」承担，见 `pages/index/index.wxml:53`），并在 PR 附「入口 → 路由 → 所属页面」对照表（工单 `:105`）。
- **不涉及**：无死链、无权限漏洞；`goCategory` 跳转方式正确（Tab 页用 `switchTab`，符合工单 `:101`）。

---

## 三、建议项（P2，不阻断合并）

1. **合并后单卡 9 行缺少分组视觉边界** — `pages/profile/index.wxml:133-164`：采购类 4 行（`:135-148`，`approved` 门控）与通用类 5 行（`:149-163`）同处一个 `.card`，中间无分隔线/组标题；`.entry-row` 仅设最小热区（`pages/profile/index.wxss:116-118`），全局 `.row-line` 只有纵向 padding、无 hairline（`miniprogram/app.wxss:51-56`）。D7 要求的「单一列表」已满足，但 9 行等权重排列在长列表下扫读层级偏弱。建议在两组之间加 token 色细分隔线或「采购服务 / 通用」轻量组标签，间距/色值复用 `styles/tokens.wxss`（勿新增 hex），并在开发者工具窄屏复核。
2. **券合并入口的标签与路由双轨（`P-V2B2-2`）** — 「我的」行标签为「优惠券/领券中心」（`profile/index.wxml:136-138`）但点击直达「我的优惠券」列表 `pages/coupon/list/index`（`profile/index.ts:271-273`）；首页主快捷「领券中心」却直达 `pages/coupon/center/index`（`index.wxml:174-176`、`index.ts:437-439`）。列表页顶部确有「领券中心 / 去领取」入口（`pages/coupon/list/index.wxml:2-5`），路径可连通，但一个合并标签承诺两个目的地、两处同名入口路由不一致。建议二选一：「我的」行改名「我的优惠券」（副标注领券入口在页首），或统一两处目的地/文案并在对照表说明。
3. **未审核/未建档客户可见活动/消息的口径待产品确认（`P-V2B2-3`）** — `profile/index.wxml:149-154` 两行无 `approved` 门控，任何已登录非禁止身份可见；基线首页二级行同样不门控，属**现状平移、非回归**，且与状态规范「个人中心 E4：未登录不隐藏页面，只锁价格与订单入口」（`states-spec.html:389`）方向一致。工单 `:106` 要求与现状权限模型一致——已满足。建议产品确认审核态口径后在 D7 补记，无需本批改码。
4. **游客「我的」E4 比规范口径偏严（既有问题，非本次回归）** — 未登录时「我的」整页切换为 E4 卡（`profile/index.wxml:44-60`），合并后的功能区（含联系客服、协议、活动/消息）对游客全部不渲染；规范 `states-spec.html:389` 建议「不隐藏页面，只锁价格与订单入口」。本次迁移未改变该行为，首页游客 E4 反而是完整的「主按钮 + 文字链」双出口（`index.wxml:47-54`，符合规范 `:254-258` 结构）。建议列入后续 E4 对齐专项，不阻断 V2-B-04。
5. **首页骨架未含搜索/Banner 楼层（既有偏差）** — 骨架为身份卡 + 4 快捷格（`index.wxml:23-44`），而规范要求首页「楼层逐个出，不整页骨架」（`states-spec.html:377`）。本次仅把格位从 8 改为 4（`index.wxml:39`），未扩大偏差。格位本身与真实 4 快捷同构（见第四节 C），建议后续骨架专项统一楼层策略。
6. **首页 TS 残留 3 个无绑定处理器（基线既有死代码）** — `goCart`（`pages/index/index.ts:429`）、`goProfile`（`:449`）、`goRegister`（`:453`）在 `index.wxml` 已无任何绑定（基线即无）。本次已顺手删除 `goCoupons/goMarketing/goNotifications/goAfterSales` 四个迁移处理器（diff 可见），建议一并清理上述 3 个或注释保留原因；注意 `goCategory/goOrders/goCouponCenter/goSalesman/goDelivery/onComingSoon` 仍有绑定，勿误删。
7. **视觉与真机项沙箱未验证** — 无微信开发者工具/真机，9 行长列表、窄屏（≤360px）、角色卡单/双身份行（`index.wxml:189-203`）的实际行距、按压反馈与误触需截图/真机复核；开发在 `执行批次.md:422` 已自列该项。CSS 静态量取热区达标（见 4.3），但不能替代渲染验收。
8. **流程留痕两项**：
   - 工单 `:105` 要求 PR 描述附「入口 → 路由 → 所属页面」对照表；沙箱无法读 PR 正文（`gh` 无 token），本报告第五节给出实测对照表可直接代用，请交付 Agent 确认 PR 描述已贴。
   - D5/D7 的**用户书面裁决原文**未在 `/home/trae/handoff/` 找到（`B批工单.md:252,:254` 仍为待裁决状态）；分支内回写见 `执行批次.md:410-421`、`搁置决策.md:287-289`、`小程序功能清单.md:61`。建议把用户裁决（评审纪要/聊天记录链接）补进 PR，满足工单 `:95`「书面确认、不接受口头转述」的审计要求。
   - D5=A 原工单写「本工单取消，仅在 v2 附录 A #5 记录」（`B批工单.md:163`）；仓库 `docs/` 内无「附录 A」文档（应为仓库外《小程序差距清单 v2》），其回填由 LEO 侧维护，提醒勿遗漏。分支选择以注释 + 6 条测试锁定口径（`order/list/index.ts:6-9`、`v2b2IaOrderSummary.test.mjs:422-474`），属加强而非超范围实现，设计认可。

---

## 四、重点核验结果

### 4.1 首页：「4 主快捷 + 角色卡」落实，重复入口真正移出首页 ✅

- 4 主快捷与设计稿 P01（`mini-shop.html:147` `shortcuts([bolt 快速订货, ticket 领券中心, clock 常购清单, doc 我的订单])`）逐项对齐：
  - 快速订货 `pages/index/index.wxml:170-172` → `goCategory` `switchTab` 分类（`index.ts:425-427`）
  - 领券中心 `:174-176` → `goCouponCenter` `navigateTo` 领券中心（`index.ts:437-439`）
  - 常购清单 `:178-180` → `onComingSoon` Toast（`index.ts:254-256`），符合工单 `:100`「B-05 未冻结维持 Toast，不摘除、不造假页」
  - 我的订单 `:182-184` → `goOrders`（`index.ts:433-435`）
- 原二级行 4 个重复入口（活动首页/消息中心/我的券/我的售后）节点与处理器已从首页删除（`index.wxml` 旧 `:188-207` 整块的第一行；`index.ts` 删除 `goCoupons/goMarketing/goNotifications/goAfterSales`），全目录 grep 无残留绑定。
- 角色工作台卡保留并改为**整卡按身份显隐**：`index.wxml:189` `wx:if="{{isSalesman || canAssist || isCourier}}"`，卡内业务员（`:191`）、代客下单（`:195` `wx:elif canAssist`，与业务员互斥不重复）、配送（`:199`）；身份字段映射未改（`index.ts:307-309`：salesperson/staff/courier），权限与既有 Toast 逻辑保持。
- 首页其余楼层（搜索、Banner、公告、热销加购、全部商品）未被误伤：`index.wxml:90` 与 `:208` 仍有「全部商品」→ `goCategory`。

### 4.2 「我的」：单一列表合并完成；身份显隐清晰；游客 E4 成立 ✅（P1-1 除外）

- 基线的两张卡（「更多功能」采购 4 行卡 + 「客服/协议/分类」卡，父提交 `profile/index.wxml:132-162`）合并为**单卡 9 行**（候选 `profile/index.wxml:132-164`），迁移入口活动首页（`:149` → `profile.ts:283-285`）、消息中心（`:152` → `:287-289`）处理器为新增，路由与首页旧去向一致。
- 身份显隐与现状权限模型一致：
  - 采购类 4 行（券/地址/发票/售后）包在 `<block wx:if="{{approved}}">`（`:135-148`），与订单 4 格卡的 `approved` 门控（`:107`）一致；
  - 通用 5 行（活动/消息/客服/协议/分类）对已登录非禁止用户可见（`:149-163`），即 `P-V2B2-3` 待确认的现状口径；
  - 非客户身份 E3 无权限页保留且按身份给工作台出口（`:63-70`）；
  - 游客 E4：未登录走 `wx:elif="{{!loggedIn}}"` 分支（`:44-60`），头像「访」+ 标题「登录后查看专属采购价」+ 辅助文案 + 单一主按钮「立即登录」（`goLogin` → `switchTab` 首页登录区，`profile.ts:254-256`），结构符合状态规范空态四段式（`states-spec.html:254-258`）与 C 系文案口径；测试 `v2b2IaOrderSummary.test.mjs:371-420` 覆盖游客 E4 与四身份显隐。
- 订单 4 格（待付款/待发货/配送中/已完成，`profile/index.wxml:107-130`）及其 `data-status` 跳转未改动。

### 4.3 骨架格位、热区、间距与 Token ✅

- **格位一致**：骨架快捷格由 8 改为 4（`index.wxml:39`），与真实 4 主快捷同容器同样式（复用 `.shortcuts`/`.entry`，`index.wxss:120-132`；网格 `repeat(4, 1fr)`、`gap: 24rpx 16rpx`）；骨架图标 `.sk-entry-icon` 80×80rpx 与真实 `.entry-icon` 同尺寸，骨架名条走 `.entry-name.entry-name-skeleton` 保留 `margin-top`，内容出现时不产生明显跳动（对应规范 S04 行高一致性，`states-spec.html:409`）。
- **圆角/动效 token**：骨架块圆角 `var(--skeleton-radius-block)=24rpx`（`styles/tokens.wxss:280`、`app.wxss:338`），与真实图标 `--radius-input: 24rpx`（`tokens.wxss:245`）一致，不触发 S03「圆角过大像按钮」；呼吸仅动 opacity、时长 `--skeleton-duration: 1100ms`，并支持 `prefers-reduced-motion`（`app.wxss:230-234`）。
- **时序**：沿用 `utils/skeleton.ts:13-15` 的 300ms 最短展示 / 800ms 弱网阈值 / 8000ms 上限（对应规范 `states-spec.html:246` 与 S05），本次未改时序。
- **热区**：首页 `.entry`（`index.wxss:126-132`）、角色卡 `.secondary-entry`（`:232-237`）、我的 `.entry-row`（`profile/index.wxss:116-118`）均设 `min-height: var(--layout-tap-target-min)`（`tokens.wxss:265` = 88rpx，约 44pt），整行/整格 `bindtap`，无只有图标可点的小热区。
- **Token 纪律**：本次 diff **无新增 WXSS**；新增 WXML 全部复用既有 class；新增代码 0 个硬编码 hex、0 内联 style、0 直连 `wx.request`（全量 diff 扫描，唯一命中是测试守卫字符串）；`tests/tokens.test.mjs` 的「hex 只允许出现在 tokens.wxss、变量必须定义、禁引原始色阶」守卫随 243 条全量通过。

### 4.4 V2-B-07：订单卡确实保持「款/件」摘要，无单品展开 ✅

- 卡片模板 `pages/order/list/index.wxml:98-119` 中唯一的 `wx:for="{{items}}"`（`:100`）是**订单列表自身**（页面 data 的订单数组）；卡内**不存在** `item.items` 商品明细循环、无折叠/展开节点、无商品行点击；摘要仅一行 `:110` `{{item.summary_text}}`，且空串时整行 `wx:if` 隐藏，不会留空块。
- 摘要组装 `pages/order/list/index.ts:84-101`：`item_kind_count`/`total_qty` 缺省按 0 处理，分别拼「N 款」「M 件」，以 ` · ` 连接；两者皆 0 时 `summary_text = ''`（测试 `v2b2IaOrderSummary.test.mjs:440-474` 覆盖：即使订单携带 `items` 数组也只输出摘要；缺字段回退为空串且 WXML 不渲染该行）。
- 整卡点击进详情（`index.wxml:102-103` `data-no` + `goDetail`）保持不变；未新增任何商品点击/加购（符合 D5=A 与工单 `:171`）。
- 文档口径已同步：`docs/walkthrough/小程序功能清单.md:39`（MP-P11）、`:61`（回填说明）明确「后端 items 已具备但无商品/规格 ID，按 D5 选 A 不展开、不点击」。

### 4.5 无删页、无死链、测试可信 ✅

- `git diff --name-status a7a7380 80a1391`：仅 9 个修改 + 1 个新增测试，**无 D（删除）项**；`app.json` 零改动，全部页面/分包路由保留（主包 `pages/marketing/home/index`、`pages/notifications/index`、`pages/coupon/list|center/index`、`pages/order/list/index` 见 `app.json:13-20`；售后分包根 `packages/aftersale` 见 `app.json:74-75`，页面文件实际存在）。
- 事件绑定交叉校验：脚本扫描两页全部 `bind*` 处理器（首页 20 个、我的 22 个），在对应 TS 中**零缺失**。
- 新测试 `tests/v2b2IaOrderSummary.test.mjs` 6 条均为有效断言而非占位：首页静态 IA（`:230`，精确断言主快捷恰 4 个、旧二级行与 4 个迁移入口消失、角色卡三身份节点保留）、我的单一列表（`:274`，断言 9 个 `entry-row` 与迁移入口归属）、路由无死链（`:319`，提取两页全部 `navigateTo/switchTab` 目标并与 `app.json` 注册集核对，且 Tab 页必须 `switchTab`）、身份/E4 行为（`:371`）、订单卡静态（`:422`）与行为（`:440`）。
- 既有测试同步合理：`aftersalePages.test.mjs:1022-1035` 将售后入口断言从首页迁移到「我的」，并保留「首页不得再出现我的售后绑定」的反向断言；全量 243 条本地复跑通过。

---

## 五、入口 → 路由 → 所属页面对照表（候选提交实测，可直接贴 PR）

| 入口（文案） | 所在页面 | 位置（`80a1391`） | 处理器 | 目标 / 行为 | 方式与门控 |
| --- | --- | --- | --- | --- | --- |
| 快速订货 | 首页 | `pages/index/index.wxml:170-172` | `goCategory` | `/pages/category/index`（Tab） | `switchTab` |
| 领券中心 | 首页 | `index.wxml:174-176` | `goCouponCenter` | `/pages/coupon/center/index` | `navigateTo` |
| 常购清单 | 首页 | `index.wxml:178-180` | `onComingSoon` | Toast「准备中」（V2-B-05 未冻结） | — |
| 我的订单 | 首页 | `index.wxml:182-184` | `goOrders` | `/pages/order/list/index` | `navigateTo` |
| 业务员工作台 | 首页角色卡 | `index.wxml:191-193` | `goSalesman` | `/packages/salesman/pages/home/index` | 仅 `isSalesman`；`navigateTo` |
| 代客下单 | 首页角色卡 | `index.wxml:195-197` | `goSalesman` | 同上 | `canAssist` 且非业务员（`wx:elif`） |
| 配送工作台 | 首页角色卡 | `index.wxml:199-201` | `goDelivery` | `/packages/delivery/pages/tasks/index` | 仅 `isCourier` |
| 全部商品（楼层头） | 首页 | `index.wxml:90`、`:208` | `goCategory` | 分类 Tab | `switchTab` |
| 立即登录（游客 E4） | 首页 | `index.wxml:52` | `onLoginGuide` | 页内登录区/聚焦 | — |
| 先逛逛分类（E4 文字链） | 首页 | `index.wxml:53` | `goCategory` | 分类 Tab | `switchTab` |
| 订单 4 格（待付款/待发货/配送中/已完成） | 我的 | `pages/profile/index.wxml:107-130` | `goOrders`（带 `data-status`） | `/pages/order/list/index?status=...` | 仅 `approved` |
| 优惠券/领券中心 | 我的 | `profile/index.wxml:136-138` | `goCoupons` | `/pages/coupon/list/index`（页首有领券中心入口） | 仅 `approved`；P-V2B2-2 |
| 收货地址 | 我的 | `:139-141` | `goAddressList` | `/pages/address/list/index` | 仅 `approved` |
| 我的发票 | 我的 | `:142-144` | `goInvoice` | `/pages/invoice/list/index` | 仅 `approved` |
| 我的售后 | 我的 | `:145-147` | `goAfterSales` | `/packages/aftersale/pages/home/index` | 仅 `approved` |
| 活动首页 | 我的 | `:149-151` | `goMarketing` | `/pages/marketing/home/index` | 已登录非禁止；游客在 E4 分支不可见 |
| 消息中心 | 我的 | `:152-154` | `goNotifications` | `/pages/notifications/index` | 同上 |
| 联系客服 | 我的 | `:155-157` | `onServiceTap` | 页内客服弹层（`GET /shop-info`，V2-B-01） | 同上 |
| 注册协议与隐私协议 | 我的 | `:158-160` | `openAgreement` | 页内协议弹层 | 同上 |
| 去分类选购 ⚠️ | 我的 | `:161-163` | `goCategory` | 分类 Tab | **D7 清单外，P1-1 / P-V2B2-1** |
| 退出登录 | 我的 | `:166` | `onLogout` | 清会话回游客态 | — |
| 立即登录（游客 E4） | 我的 | `:58` | `goLogin` | 首页 Tab 登录区 | `switchTab`（`profile.ts:254-256`） |
| 业务员/配送工作台（E3） | 我的 | `:67-68` | `goSalesman` / `goDelivery` | 对应工作台 | 仅对应 `forbiddenKind` |

---

## 六、未验证项与评审局限

1. 沙箱无微信开发者工具/真机：未做像素级渲染、按压态、窄屏与长列表性能验收；4.3 的热区/间距/Token 结论基于 WXML/WXSS 静态量取与既有 harness 口径，不替代真机截图（建议合并前由实现方补开发者工具截图：首页四格 + 角色卡三身份态、我的 9 行长列表、游客 E4）。
2. CI run `51977725486` 页面未独立抓取（无 GitHub token）；以候选提交本地 `typecheck` + 全量 `node --test` 243/243 作为等效证据，运行环境为临时 worktree 内 `npm ci`（仅 devDependencies）。
3. 后端/契约零改动（diff 仅 `miniprogram/` 与 `docs/walkthrough/`），未对 `crates/`、`contracts/` 做评审；订单 `items` 字段无 ID 的事实沿用工单 `:161` 与功能清单 `:39` 的既有核查。
4. 报告行号锁定 `80a1391`；若开发按 P1-1 推返工提交，行号需在新提交上重新对齐（届时仅影响 `profile` 三处与测试三处）。

---

## 附：本次复跑命令与结果

```text
# 只读审阅 worktree（仓库外，临时）
git fetch origin feat/v2b-b04-ia-b07-order-summary
git worktree add --detach /tmp/review-80a1391 80a1391b7df8ed5f94f695b3d865899e72b3258d
cd /tmp/review-80a1391/miniprogram && npm ci
npm run typecheck        # 退出码 0，无输出错误
npm test                 # tests 243 / pass 243 / fail 0
```

*报告生成：Design_UI_UX 评审 Agent，2026-12-27。*
