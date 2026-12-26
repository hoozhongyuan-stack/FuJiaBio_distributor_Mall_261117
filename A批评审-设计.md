# A 批分支设计评审报告

- **评审对象**：分支 `feat/v2a-obs-shizhi`，提交 `5b1ef96fe300d041b60c00552f87c13bda84786d`
- **CI**：流水线 `52004112052`（派发信息：全绿；本地未复跑，见"局限"）
- **评审角色**：Design_UI_UX（只读评审，未修改任何业务代码）
- **评审日期**：2026 年
- **评审范围**：素材落位、TabBar PNG、61 枚线性图标、E1–E7 空态、分类临时图标、无文字占位、购物车封面、专题 foot 对齐；图标语义、全仓汉字 glyph / 符号残留、热区 / 层级 / 留白一致性
- **对照基线**：
  - `/home/trae/handoff/A批素材/manifest.md`（素材映射权威表）
  - Token 规范（`/home/trae/design-input/specs/tokens-spec.html` → `miniprogram/styles/tokens.wxss`）
  - 骨架屏与空数据态规范（`/home/trae/design-input/specs/states-spec.html`）

---

## 一、评审结论

# 结论：需返工（局部、轻量）

素材本体质量、尺寸、落位完整性、TabBar、购物车封面链路、专题 foot 对齐、E1–E7 覆盖以及汉字 glyph 清理均**通过**（详见第四节）。但存在 **2 项阻断**，均为图标语义 / 规范一致性问题，改动量很小（1 处换图、1 处需设计裁决后换图或回写规范），不涉及结构返工：

| 编号 | 级别 | 问题 | 位置 |
|---|---|---|---|
| B1 | 阻断 | 配送拒收登记**成功结果页错用失败 X 插画** `empty-error` | `miniprogram/packages/delivery/pages/reject/index.wxml:27` |
| B2 | 阻断 | 注册页「采购账号已停用」使用审核中时钟图 `empty-review`，与 E3 停用/无权限语义及全站锁形图标不一致，且 manifest 与 states 规范相互冲突，需设计裁决 | `miniprogram/pages/register/index.wxml:47` |

另有 **9 项建议（S1–S9，非阻断）**，集中在文字符号残留、个别同类空态图标不统一、热区 slop、死样式与过期注释。

---

## 二、阻断项（必须处理后再合入）

### B1｜拒收登记成功页使用失败 X 插画（图标语义用错，本提交新引入）

**位置**：`miniprogram/packages/delivery/pages/reject/index.wxml:25-39`，图标在 `:27`：

```xml
<block wx:elif="{{result}}">
  <view class="card">
    <image class="result-icon" src="/packages/delivery/assets/empty/empty-error@3x.png" mode="aspectFit" />
    <view class="card-title">{{result.title}}</view>
```

**证据链**：

1. `result` 仅在提交成功后写入。`miniprogram/packages/delivery/pages/reject/index.ts:200-213` 中 `await rejectTask(...)` 成功后 `setData({ result: { title: action === 'return' ? '已登记整单拒收，退回仓库待验收' : '已登记异常，任务回到待配送', ... } })`，紧接着 `wx.showToast({ title: '登记成功', icon: 'success' })`。
2. 失败路径走 `catch`（`index.ts:214` 起，含 409 冲突分支），通过 `errorMessage` / `errorKind` 内联错误态呈现；全目录 grep 确认 `empty-error` 在该页**仅 `index.wxml:27` 一处引用**，且就在成功块内，不存在独立的"失败结果页"。
3. 样式 `.result-icon` 为 112rpx 结果插画（`miniprogram/packages/delivery/pages/reject/index.wxss:64-69`），是该结果卡的主视觉，用户提交成功后第一眼看到的却是红色 X 失败图，语义与"登记成功"标题、成功 toast 直接相反。
4. manifest 自身已对同类风险作出警告：`manifest.md:260` 规定 `empty-error`（失败 x-circle）用于"提交失败、转单/拒收异常结果页"，并特别注明"`order/result/index.wxml:31` 为成功，勿混用"。当前实现恰好构成"成功页混用失败图"。同时需指出：manifest:260 将 `reject/` 描述为"异常结果页"与该页实际交互流（失败走内联 E6、成功才有 result 卡）不符，**manifest 该条描述本身需要修正**。

**修改建议**：

- 将 `reject/index.wxml:27` 的成功结果图标改为成功 / 完成语义资产（同包 `check-circle@3x.png`，或统一的成功结果插画），并与 `pages/order/result/index.wxml:31` 的成功处理保持一致；
- 若设计确认拒收成功也需要保留"退回仓库待验收"的警示感，可使用中性的包裹 / 单据类图标，但不应使用 X 失败图；
- 同步修订 `manifest.md:260`，把 `reject/` 从"异常结果页"举例中移除或注明"仅失败内联态使用"，避免后续再次误映射。

**验收**：配送员完成整单拒收 / 异常登记后，结果页主视觉为成功语义图标；模拟提交失败（断网 / 409）时出现的是 E6 内联错误态而非该结果卡。

---

### B2｜注册页「账号已停用」使用审核中时钟图，规范与 manifest 冲突，需设计裁决

**位置**：`miniprogram/pages/register/index.wxml:45-51`，图标在 `:47`：

```xml
<!-- 停用 -->
<view class="empty" wx:elif="{{state === 'disabled'}}">
  <image class="empty__icon" src="/assets/empty/empty-review@3x.png" mode="aspectFit" />
  <view class="empty__title">采购账号已停用</view>
  <view class="empty__desc">请联系业务员或商家处理后再下单</view>
```

**冲突点**：

1. **图标语义**：`empty-review` 是时钟图形，按 `manifest.md:263` 与 states 规范对应 **E5 审核中**（进行时、可等待结果）。而"采购账号已停用"是账号被处置后的**无权限 / 不可用终态**，辅助文案为"请联系业务员或商家处理后再下单"，语义属于 E3 无权限 / 受限，不是"审核进行中"。
2. **规范要求**：states 规范明确"身份被停用后进 E3"（`/tmp/states-spec.txt:229`，源自 `states-spec.html` 注册 / 身份态章节）。
3. **全站同类不一致**：同一停用 / 权限语义在其他页面均使用锁形 `empty-permission`：
   - `miniprogram/pages/profile/index.wxml:62-70`（图标 `:64` 为 `empty-permission`）；
   - `miniprogram/pages/frequent/index.wxml:70` 附近的 forbidden 块同样用锁。
   唯独注册页停用态用时钟，跨页认知不连续。
4. **manifest 与规范互相矛盾**：`manifest.md:263` 明确批准 `pages/register/index.wxml:47` 的旧 glyph「停」映射到 `empty-review`（"E5 审核中/停用"），即实现是**按 manifest 落的**；但该映射与 states 规范"停用进 E3"及锁形体系冲突。这是素材映射表与设计规范之间的决策缺口，不应由开发静默承担，也不应在评审中默默通过。

**处理建议（二选一，需设计 / LEO 书面确认）**：

- **推荐**：将 `register/index.wxml:47` 改为 `empty-permission`（锁，与 profile/frequent 停用、forbidden 态统一）；若希望区分"停用"与"从未授权"，可在 E3 体系内用 alert 类资产，但不建议用 E5 时钟；
- 或由设计书面确认"停用复用审核中时钟"为有意决策，并回写 states 规范（在 E3 / 注册章节注明停用态允许复用 E5 时钟）与 manifest 语义说明，消除两份基线的矛盾。

**验收**：`state === 'disabled'` 时图标语义与"停用 / 联系管理员"文案及全站权限态一致；规范与 manifest 描述一致，无悬而未决的冲突。

---

## 三、建议项（非阻断）

### S1｜文字符号未随图标资产全面替换，跨页呈现不一致（对应评审重点"符号残留"）

汉字 glyph 已清零（见第四节），但大量箭头 / 勾选 / 下拉仍以 Unicode 字符渲染，而 profile 等页面已全面改用 PNG 图标，造成同一小程序内两套视觉。专用图标包（`chevron-right`、`check`、`chevron-down`）已随本批交付，建议统一替换。

- **`›` 右尖括号 26 处**（应统一为 `chevron-right` 图片；profile 已在 `profile/index.wxml:112-194` 的 9 个功能行换成图片，可作参照），包括：
  - 主包：`pages/index/index.wxml:90`、`:158`（独立箭头节点）、`:213`；`pages/product/detail/index.wxml:71`、`:76`；`pages/checkout/index.wxml:95`、`:104`、`:185`；`pages/coupon/center/index.wxml:4`；`pages/coupon/list/index.wxml:4`；`pages/invoice/list/index.wxml:7`、`:121`；`pages/frequent/index.wxml:96`；
  - 分包：`packages/delivery/pages/transfer/index.wxml:82`、`fees/index.wxml:86`、`task/detail/index.wxml:253`、`:257`、`sign/index.wxml:171`、`home/index.wxml:74`、`tasks/index.wxml:4`；`packages/salesman/pages/customer/detail/index.wxml:173`、`visit/index.wxml:45`、`:123`、`commission/index.wxml:102`、`invite/index.wxml:60`。
- **`✓` 勾选字符 5 处**：`pages/cart/index.wxml:74`（行选）、`:136`（全选）、`pages/address/edit/index.wxml:93`、`pages/register/index.wxml:125`、`pages/order/detail/index.wxml:278`。manifest:161 已要求勾选 / 全选使用 check 图标，建议替换以保证选中态描边、尺寸与品牌色一致。
- **下拉 / 排序符号**：`﹀` 用于 `pages/cart/index.wxml:87`（应使用 `chevron-down`）；排序箭头以 `↑↓` 文本拼接于 `pages/category/index.wxml:107`，建议用双态排序图标。

**经核验不属问题、无需处理的符号（避免误改）**：

- `×` 5 处（`pages/order/detail/index.wxml:113`、`pages/checkout/index.wxml:126`、`packages/delivery/pages/task/detail/index.wxml:165`、`sign/index.wxml:111` 等）为"单位 × 数量"数据文案，非图标；
- `→` 仅出现在 `pages/cart/index.wxml:148` 的注释中，不渲染；
- 配送轨迹 `取 / 送` 单字圆点（`packages/delivery/pages/task/detail/index.wxml:174`、`:181`，`route-dot--pick/--drop`）是语义化地图标记，可接受（如后续有专用轨迹点图标再统一）。

### S2｜配送任务列表 E1 / E2 使用同一插画，视觉未区分

`packages/delivery/pages/tasks/index.wxml`：E1 正常空态在 `:78-83`（图标 `:80` 为 `empty-order`），E2 筛选无结果在 `:85-91`（图标 `:87` 同为 `empty-order`）。文案已按规范区分，但插画未区分；其他列表的 E2 均统一使用 `empty-filter`（`pages/order/list/index.wxml:77`、`pages/invoice/list/index.wxml:83`、`packages/delivery/pages/fees/index.wxml:174`、`packages/salesman/pages/commission/index.wxml:158`）。建议将 `tasks/index.wxml:87` 改为 `empty-filter`，与全站 E2 视觉语言一致（manifest:218 / :258 允许该映射，故仅为建议）。

### S3｜同类 403 无权限态图标不统一

注册页"非客户身份"块 `pages/register/index.wxml:23-28` 使用 `empty-customers`（`:24`，manifest:248 批准），而 profile 的同类 forbidden 态使用 `empty-permission`（`pages/profile/index.wxml:64`）。建议设计确认：身份类 403 是否统一到锁形 `empty-permission`，或保留"客户群"插画但在规范中说明二者的场景区分。注意：address / coupon / invoice / visit / commission 等页的领域空态插画属于 **E1 正确映射**（见 manifest:242-263），不应误判为 E3 错误。

### S4｜首页公告弹层永久挂载占位头图，存在"未完成感"且与标题语义重复

`pages/index/index.wxml:258-260` 公告弹层中 `<image src="/assets/placeholder/ph-notice-header@3x.png">`（`:260`）**无 `wx:if` 条件，恒显示**；样式 `pages/index/index.wxss:218-225`（宽 100%、高 200rpx）。manifest:281 明确该占位图为**可选**资产——现网公告为纯文本弹层、本无图片槽，该图仅在运营决定增加公告头图时使用；manifest:301 将其定位为空位兜底。占位图本身无文字（蓝色喇叭插画），**不构成伪造运营内容**，但在没有正式头图计划时永久展示装饰性占位插画，且与"公告"标题重复，建议产品 / 设计确认：无正式头图排期则移除该 image 节点与固定图槽，待运营素材就位后再按条件渲染。

### S5｜商品图片渲染失败缺少 `binderror` 运行时回退

全仓 WXML 未发现 `binderror` 处理（0 处）。购物车封面（`pages/cart/index.wxml:76-77`）目前仅在数据层通过 `resolvePublicFileImage` / try-catch 降级到占位图；若已换出的 `wxfile` 临时路径在 `<image>` 层加载失败（缓存被清理、临时文件失效等），界面会出现空白 / 裂图而不会自动切到 `ph-product-square`。建议为关键封面 `<image>` 增加 `binderror`，在渲染层切换占位 src（属稳健性增强，manifest 未强制）。

### S6｜glyph 移除后遗留无引用的封面修饰类（死样式）

以下 `--empty` 封面修饰类在 WXML 中已无任何引用（grep 0 命中），建议清理，避免后续误用：

- `.product-cover--empty`：`pages/index/index.wxss:314-321`
- `.cat-product-cover--empty`：`pages/category/index.wxss:175` 起
- `.frequent-cover--empty`：`pages/frequent/index.wxss`（封面区块）
- `.detail-hero-empty`：`pages/product/detail/index.wxss`
- `.sku-thumb--empty`：`pages/product/detail/index.wxss` / SKU 相关样式

### S7｜部分可点元素热区不足 88rpx，空态主操作缺少 slop

Token 规范要求可点区域 ≥ 88rpx（`miniprogram/styles/tokens.wxss:265` `--layout-tap-target-min:88rpx`；tokens-spec 交互章节）。

- `.empty__action` 视觉高度为 64rpx（`miniprogram/styles/tokens.wxss:309` `--empty-action-height:64rpx`、`:576-588` 样式定义），**未通过 `::after` 扩展热区**，实际可点高度低于规范；建议参照商品加购钮的 `::after { inset:-16rpx }` 做法补 invisible slop。
- `pages/checkout/index.wxml:65-69`（inline 空态中的「重新加载」文字链，节点 `:69`）与 `:81-85`（「重新试算」，节点 `:85`）把唯一主动作做成 `.empty__link` 文字链，既无按钮形态也无最小热区，与同页整页错误态的实心按钮（`:59`、`:77`）不统一；建议 inline 场景也保证 ≥88rpx 的点击区与一致的动作层级。
- 购物车步进器 56×56rpx（`pages/cart/index.wxss:155-163`）无 `::after` 热区扩展；对比首页 / 专题 / 常购商品卡加购圆钮视觉 56rpx、四向 -16rpx 扩到 88rpx（`pages/index/index.wxss:369-377`、`pages/marketing/page/index.wxss:133-141`、`pages/frequent/index.wxss:96-104`），建议补齐。

### S8｜购物车文件头注释过期，与新增封面逻辑矛盾

`pages/cart/index.wxml:4` 注释仍写"接口无商品图字段，不画缩略图"，但本提交已新增 144rpx 封面骨架（`:12` `.sk-cart-thumb`，样式 `pages/cart/index.wxss:65-71`）与真实封面图节点（`:76-77`）。建议更新注释，避免误导后续开发。

### S9｜分类临时图标的名称启发式规则存在误判风险（已知临时方案，记录跟踪）

`pages/category/index.ts:57-61` 通过正则单字（如「白 / 红 / 水 / 茶 / 果 / 奶」等）猜测分类临时图标。该方案是 manifest:302 已认可的三枚临时分类图（bottle / cup / category 的 normal / active 共 6 个 96×96 PNG），且后端 `icon_path` 优先（`pages/category/index.wxml:26`），可作为上线前临时方案保留。风险：单字匹配可能把不相关类目误配瓶 / 杯图标（例如含"果"的非饮品）。建议：① 与运营确认正式类目图标排期，下发后以 `icon_path` 全量替换并删除启发式；② 在代码中注明该映射为临时兜底并补一组典型类目名的用例。

**观察项（供设计确认，非问题）**：跨页商品封面画幅不统一——专题页 1:1（`pages/marketing/page/index.wxss` `.product-cover-wrap { padding-top:100% }`）、常购卡定高 220rpx（`pages/frequent/index.wxss:46-51`）、首页定高 240rpx（`pages/index/index.wxss:307-312`）。同排 foot 对齐目标已达成（见通过项 P-V2B2-10），跨页比例差异是否需要统一为同一商品图比例，建议结合商品图源比例在视觉走查时确认。

---

## 四、已核验通过项

### 4.1 素材完整性与规格（脚本 + 像素级校验）

- 对 `/home/trae/handoff/A批素材/png` 母版与仓库落位文件逐枚做 sha256 前 12 位比对：**177/177 完全一致**，尺寸、色型 **0 偏差，全部 RGBA**，无压缩 / 错版 / 被替换文件。
- **TabBar 8 枚**（normal/active × 4）全部 **81×81px**；主包 neutral 49 枚 + 分包副本共 115 文件，**61 个 neutral 键齐全**；brand 13 枚；empty 主包 16 枚 + 分包共 25 文件，**23 个 empty 键齐全**；category 6 枚均 96×96（bottle/cup/category × normal/active）。
- **占位图尺寸全部正确且无文字**：`ph-square` 216²、`ph-product-card` 455×360、`ph-hero` 1053×720、`ph-banner-home` 1053×360、`ph-banner-marketing` 1053×450、`ph-notice-header` 1053×300、`ph-map-route` 1053×360、`ph-proof` 270²。逐张目检：均为无文字、无价格、无伪造促销文案 / 商品 / 运营活动的中性插画或底纹，符合"空位兜底不伪造运营内容"纪律。
- 视觉联系表目检（32/48px 小尺寸、TabBar 实际渲染尺寸）：61 枚线性图标 2px 描边风格统一、端点 / 圆角语言一致，小尺寸下可辨识，无糊化 / 断笔；空态插画语义与场景匹配。

### 4.2 TabBar 实现（规格、角标、对比、安全区）

- `miniprogram/app.json:23-40`：`"custom": true`，且原生 `list` 的 `iconPath` / `selectedIconPath` 也指向同一批 81×81 PNG（保证自定义组件失败时的原生兜底同规格）。
- `miniprogram/custom-tab-bar/index.wxml:9-13`：按 `selected` 切换 normal / active 两态资源；`:15` 角标仅在 `index === 2`（购物车）且 `cartCount > 0` 时渲染，超过 99 显示 `99+` 截断。
- `miniprogram/custom-tab-bar/index.wxss`：图标 48rpx；角标 `:43-57` `top:10rpx; left:calc(50% + 12rpx)`、高 32rpx、红底（危险红 `#C0324A`，`tokens.wxss:95`）白字、胶囊圆角，位置落在图标右上；`:19` item 最小热区 88rpx；`:8` 处理底部安全区。
- 选中蓝 `--color-text-selected:#2463EB`（`tokens.wxss:61`）/ 未选中灰 `#9AA6B8`（`--empty-icon-color` 同色系，`tokens.wxss:297`）对比清晰，满足底部导航可辨识要求；选中 / 未选中除颜色外另有实/线性资源区分。

### 4.3 图标语义抽查（未发现除 B1/B2 外的错用）

- **我的**：订单四格 wallet / package / truck / check-circle（`pages/profile/index.wxml:117`、`:121`、`:125`、`:129`）与待付款 / 待发货 / 待收货 / 已完成一一对应；功能行 ticket（`:141` 优惠券）、map-pin（`:148` 地址）、file-text（`:155` 发票）、aftersale（`:162` 售后）、gift（`:170` 礼品 / 活动）、bell（`:177` 消息）、headset（`:184` 客服）、shield（`:191` 资质 / 安全），行尾 chevron（`:112-194`）语义全部匹配。
- **首页**：bag-plus（`:176` 下单 / 采购）、ticket-percent（`:180` 领券）、repeat（`:184` 常购）、receipt（`:188` 订单）、briefcase（`:197` 业务员入口）、user-switch（`:201` 身份切换）、truck（`:205` 配送入口）与动作相符。
- **业务员工作台**：users / visit / chat / user-plus / chart / user-switch / coins / receipt（`packages/salesman/pages/home/index.wxml:83-146`）分别对应客户、拜访、沟通、新增、业绩、切换、佣金、单据，无语义错位。
- **配送工作台**：zap / receipt / transfer / wallet（`packages/delivery/pages/home/index.wxml:102-132`）对应抢单、配送单、转单 / 交接、配送费，匹配。
- **分类 / 购物车**：search（`pages/category/index.wxml:4`）、plus（`:135` 加购）、cart（`:159`）；步进器 minus / plus 与增减动作一致。
- 全仓 WXML 无 glyph 数据字段绑定（TS grep 0 命中），无 `.empty-glyph` 残留引用；`app.wxss` 中旧 `.empty-glyph` 定义已在本提交删除；WXSS `content:` 属性经 Python 全量扫描无汉字 / 非必要符号残留。

### 4.4 E1–E7 空态落地完整、文案三段式合规

- **E1 正常无数据 / E2 筛选无结果**：主包与分包各列表均落地对应插画，且 E1/E2 主文案可区分（符合 states 规范"E1 与 E2 必须保持不同主文案"要求，`states-spec.txt:158` 附近；manifest:266 文案纪律）。代表位置：`pages/order/list/index.wxml:61-77`、`pages/invoice/list/index.wxml:83`、`packages/delivery/pages/fees/index.wxml:174`、`packages/salesman/pages/commission/index.wxml:158`、`packages/delivery/pages/tasks/index.wxml:78-91`（该页 E1/E2 同图问题见 S2，文案本身合规）。
- **E3 无权限**：`pages/profile/index.wxml:62-70`（锁 `empty-permission`，保留归属说明与申请 / 返回出口）、`pages/frequent/index.wxml` forbidden 块、`pages/register/index.wxml:23-28`（非客户身份，见 S3）。
- **E4 未登录**：`pages/profile/index.wxml:43-60`（`:55` 附近 `empty-login`）、`pages/index/index.wxml:44-55`（`:49`）、`pages/frequent/index.wxml:1` 起、`pages/register/index.wxml:14-20`（`:16`）；未登录不隐藏页面、仅锁价格与订单入口的策略与规范一致。
- **E5 审核中**：`pages/register/index.wxml:30-43` 以**页面内容卡**呈现（标题 / 公司 / 联系人 / 手机号 / 状态 / 查看进度），符合规范"注册与审核页是表单……审核进度属于页面内容，不是列表空态"（`states-spec.txt:246`）。
- **E6 加载失败可重试**：主包 + 分包统一使用 `empty-network`（三角感叹警示）+ 规定标题 / 描述 +「重新加载」主动作 + request_id 复制，代表：`pages/index/index.wxml:17`、`pages/cart/index.wxml:35`、`pages/order/list/index.wxml:61`、`pages/checkout/index.wxml:56-82`、`packages/delivery/pages/reject/index.wxml:18-22` 及各分包错误页。
- **E7 断网顶部条**：统一 notice-bar「网络已断开」+ 单一恢复动作，未与整页 E6 混用。
- **购物车 E1**：`pages/cart/index.wxml:51-57` 使用 `empty-cart` +「去下单」；该 CTA 已按 2026-12-26 决策从"去逛逛"改为"去下单"（`pages/cart/index.wxml:50` 注释；与 states 规范购物车章节一致）。
- 空态结构统一为"线性插画图标 → 主文案（≤12 字）→ 辅助文案（≤40 字）→ 单个主操作"，未发现一个空态塞多个并列主按钮的情况；空态图标尺寸 160rpx / inline 112rpx（`tokens.wxss:294-295`）、最小高度 480rpx（`:311`）与 Token 一致。

### 4.5 购物车封面：1:1 槽位、失败占位、游客零请求

- **1:1 槽位**：`pages/cart/index.wxml:76-77` 有图绑定 `cover_url`（`mode="aspectFill"`），无图使用 `/assets/placeholder/ph-product-square@3x.png`；槽位 144×144rpx 正方形（`pages/cart/index.wxss:102-108`；Token `--layout-thumb-size:144rpx`，`tokens.wxss:269`），比例正确无拉伸。
- **骨架屏**：新增加载骨架 `.sk-cart-thumb`（`pages/cart/index.wxml:12`，样式 `pages/cart/index.wxss:65-71`），与真实槽位同尺寸，加载 → 内容不跳动。
- **游客零请求 / token 门控**：`pages/cart/index.ts:245-253` 先 `hasToken()` 判断，再 `resolvePublicFileImage(...)` 换链；无 token 时短路、不发起任何图片下载 / 换链请求。新增测试覆盖：门控与降级（`miniprogram/tests/v2aAssetsIcons.test.mjs:427-438`）、WXML 不裸绑 `cover_key`（`:479`）、游客零请求（`:488-521`）。数据层对解析失败 try/catch 并降级占位，不阻塞列表渲染。
- 注：渲染层 `binderror` 兜底缺失，见 S5（建议，非阻断）。

### 4.6 专题 foot 与常购卡对齐（P-V2B2-10）

- 专题商品卡 `pages/marketing/page/index.wxml:93-95` 结构固定为 名称 / 规格 / foot 三段；`pages/marketing/page/index.wxss` 中 `.product-name` 固定双行高度并 `line-clamp:2`，`.product-spec` 固定 caption 行高且**不使用 `wx:if`、恒占位**（无规格时保留行高），`.product-foot { margin-top:auto; height:56rpx; padding-top:12rpx; }`，使同排卡片无论名称行数 / 有无规格，foot（价格 + 加购钮）均落在同一基线。
- 常购卡 `pages/frequent/index.wxml:109-113` 与 `pages/frequent/index.wxss` 采用同构结构与同等固定行高 / `margin-top:auto` 方案；首页商品卡同体系。
- 加购圆钮视觉 56rpx，通过 `::after` 四向 -16rpx 扩展至 88rpx 热区（`pages/index/index.wxss:369-377`、`pages/marketing/page/index.wxss:133-141`、`pages/frequent/index.wxss:96-104`）。
- `miniprogram/tests/v2aAssetsIcons.test.mjs:525-553` 对 foot 对齐关键样式 / 结构做了强制断言，防回归。
- 层级、留白：卡片圆角 / 间距 / 分隔线与 Token 卡片体系一致；空态与骨架屏在首页、分类、购物车、订单、我的等主路径无明显跳动或遮挡；TabBar、安全区、底部 CTA 未发现重叠。

---

## 五、测试与验证说明

- 本提交新增 `miniprogram/tests/v2aAssetsIcons.test.mjs`（553 行，11 个用例，起始行 `:240`、`:262`、`:297`、`:319`、`:350`、`:392`、`:411`、`:427`、`:440`、`:488`、`:525`），覆盖：素材键完整性、TabBar 规格、图标引用存在性、空态映射、购物车 token 门控 / 游客零请求、foot 对齐断言等。
- 本地尝试 `node --test` 因只读 worktree 未安装依赖（缺 `typescript` 模块，`ERR_MODULE_NOT_FOUND`）未能复跑；**CI 流水线 `52004112052` 全绿以派发信息为准**。建议返工提交后以 CI 结果 + 下方真机走查为准。

## 六、未验证项 / 局限

1. 本次为**静态代码审查 + 素材像素 / 尺寸脚本校验 + 渲染联系表目检**，未在微信开发者工具与真机中运行：角标在不同机型 TabBar 上的实际像素位置、底部安全区（含横屏 / 小白条机型）、超长文案（商品名、地址、request_id）下的 truncate 与布局稳定性需真机走查。
2. 未验证图片资源在弱网 / 缓存失效下的运行时表现（对应 S5）。
3. 分类临时图标启发式（S9）的实际类目覆盖率需用后端真实类目名称样本验证。
4. 报告行号均对应提交 `5b1ef96fe300d041b60c00552f87c13bda84786d` 的只读 worktree（小程序根目录 `miniprogram/`）；后续返工若改动文件，行号可能小幅漂移，以符号 / 节点描述为准。

## 七、返工建议清单（给开发 / 设计）

**合入前必须完成**

1. `packages/delivery/pages/reject/index.wxml:27` 成功结果图由 `empty-error` 改为成功语义资产，并修正 `manifest.md:260` 对 reject 页的描述。
2. 对 `pages/register/index.wxml:47` 停用态作出设计裁决：换 `empty-permission`（推荐）或书面确认保留 `empty-review` 并同步回写 states 规范与 manifest:263，消除规范冲突。

**可排入紧接的打磨提交（不阻断本批合入）**

3. S1 统一 `›` / `✓` / `﹀` / `↑↓` 文字符号为已交付图标（建议优先购物车勾选与列表箭头，曝光最高）。
4. S2 配送任务 E2 换 `empty-filter`；S3 统一 403 图标语言；S4 确认公告占位头图去留。
5. S5 补图片 `binderror` 回退；S6 清理 dead `--empty` 样式；S7 补空态按钮 / 文字链 / 步进器热区；S8 更新购物车过期注释；S9 跟踪正式类目图标并下线名称启发式。

---

*评审方式：只读 worktree（detached at `5b1ef96`）+ manifest/规范对照 + 177 枚 PNG sha256 与尺寸脚本校验 + 联系表目检 + WXML/WXSS/TS 全量 grep。未对目标仓库执行 checkout/reset/commit，未修改任何被评审代码。*
