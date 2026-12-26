# B 批工单（V2-B）：客户主流程功能补口与信息架构收敛

- **派工基线**：`main` @ `efceac90e7a94646e937c17129a1a46c6355885f`（本工单全部行号证据基于该基线；开发开工时若 main 已前进，以当前代码为准并回写差异）。
- **依据文档**：《小程序差距清单 v2》第 5 节 V2-B 批次及 §1/§2/附录 A 明细（`/workspace/小程序差距清单v2.md`，仓库副本 `docs/walkthrough/小程序差距清单v2.md`）。
- **命名澄清**：本工单编号为 **V2-B 批**，与 `docs/walkthrough/执行批次.md` 中**已合并**的历史 MP-B1/B2/B3 无关，请勿重复施工已合并内容。
- **工作方式**：本次为只读派工准备，**未改代码、未提交**。开发执行时按仓库既有分支/提交规范进行；本工单本身不要求提交。
- **派工复核新确认的 4 个事实（影响改动面判定，先读）**：
  1. 商品详情「采购说明」区块**已存在**（`miniprogram/pages/product/detail/index.wxml:80-83`，静态规则文案），v2 初稿「缺失」判断已更正——B 批只做文案核对（V2-B-09）。
  2. 订单列表后端**已返回商品明细行** `items`（`crates/workflows/src/order.rs:866-874`；字段 `order_item_id/product_name/spec_text/unit_name/qty/unit_price_cent/line_amount_cent`），前端类型已声明（`miniprogram/utils/api.ts:332` 附近），但列表页未渲染（现为「N 款 · M 件」摘要，`pages/order/list/index.wxml:110`）。
  3. 订单 `items` 序列化**不含 `product_id`/`sku_unit_id`**（`crates/workflows/src/order.rs:866-874` 全段无 ID 字段，Grep `product_id|sku_id` 在该文件无业务命中），因此「常购清单」无法仅凭现有订单列表数据跳详情/加购；且 `GET /products` 仅支持 `category_id/keyword/page/page_size`（`miniprogram/utils/api.ts:172-179`、`crates/app/src/routes/catalog.rs:20-21`），**无按 ID 批量查询**。
  4. 营销装修**后台已支持** `product_grid` 组件与 `ref_ids` 选品并过滤下架/隐藏商品（`crates/app/tests/m5_01_marketing_decoration.rs:730,:770`；解析逻辑 `crates/adapters/src/repositories/coupons.rs:3058`），但公开页接口 `GET /pages/{slug}` 的组件**只回 `config`/`ref_ids`，不回解析后的商品卡**（`crates/app/tests/m5_02_marketing_display.rs:1088-1103`）；小程序映射层把三类 grid 处理为空块（`miniprogram/utils/marketing.ts:218-233`），微页面仅显示「每行 N 列」占位（`pages/marketing/page/index.wxml:69`）。

---

## 0. 工单总览

| 工单 | 标题 | 设计稿编号 | 页面 / 路由 | 改动面 | 决策前置 | 建议优先级 |
| --- | --- | --- | --- | --- | --- | --- |
| V2-B-01 | 客服中心接入 `GET /shop-info` | MP-M09 / MP-P06 | `pages/profile` | **仅前端**（端点已就绪） | 无 | P1 |
| V2-B-02 | 营销分包游客态请求短路 | V8 | `pages/marketing/home`、`pages/marketing/page` | **仅前端** | 无 | P2 |
| V2-B-03 | 购物车空态按钮文案对齐 | V2（状态规范 C01） | `pages/cart` | 仅前端（1 处文案） | **D1** | P2 |
| V2-B-04 | 首页 × 我的信息架构收敛 | MP-P01 / MP-P06 / C-22 | `pages/index`、`pages/profile` | **仅前端**（不新增页面） | **D7** | P1 |
| V2-B-05 | 常购清单（新页面 + 入口） | MP-P10 | 新页（建议 `pages/frequent/index`）+ `pages/index` | **需接口**（推荐）或后端小改 + 前端 | **D2** | P1 |
| V2-B-06 | 精选专题：`product_grid` 商品渲染打通 | MP-P09 | `pages/marketing/*`、`utils/marketing.ts` | **需接口小改 + 前端**（推荐）；受限纯前端路线见工单 | **D3** | P1 |
| V2-B-07 | 订单列表商品明细行 | MP-P11 | `pages/order/list` | **仅前端**（纯展示） | **D5** | P2 |
| V2-B-08 | 发票摘要 / 发票文件下载 | MP-M06 / MP-P14（B-05） | `pages/invoice/list`、`pages/order/detail` | **需接口**；前端为条件性工作 | **D6** | P2 |
| V2-B-09 | 商品详情采购说明文案核对（**无开发量**） | MP-P03 | `pages/product/detail` | 仅文案 / 0 | **D4** | P2 |

**批次边界**：V2-B-01/02（及决策快速裁决后的 03）属 **B1：无阻塞、可立即开工**；V2-B-04～08 属 **B2：决策门 D1–D7 冻结后开工**；V2-B-09 为核对项。拆分细节与并行可行性见第 4 节。

---

## 1. 逐项工单

### V2-B-01｜客服中心接入公开店铺信息（MP-M09 / MP-P06）

- **页面/路由**：我的 → 联系客服弹层；`miniprogram/pages/profile/index.wxml:166-174`（现状为占位弹层，`:172` 文案「暂未公开客服配置」类降级提示；处理函数在同目录 `index.ts` 的 service 相关方法，行号以当前文件为准）。
- **现状证据**：
  - 全 `miniprogram/` Grep `shop-info`/`shopInfo` **零引用**（v2 §0.3）。
  - 后端端点已就绪且为**匿名只读**：`crates/app/src/router.rs:165-166` 注释「公开店铺信息（B-12）：匿名只读，仅非敏感展示字段」，`GET /shop-info` → `settings::public_shop_info`。
  - 返回字段（序列化见 `crates/workflows/src/settings_admin.rs:186-193`）：`shop_name`、`service_phone`、`service_note`、`business_hours`、`min_order_cent` 等；完整字段以该序列化函数当前代码为准，开发前通读一次。
- **要补的具体内容**：
  1. `miniprogram/utils/api.ts` 新增 `fetchShopInfo()`（`get<ShopInfo>('/shop-info')`）与 `ShopInfo` 类型（字段全部按后端契约声明，可空字段标 `| null`/可选，**不得臆造字段**）。
  2. 打开客服弹层时加载店铺信息：具备 loading / 失败重试 / 成功三态；建议每次打开重新拉取或带短缓存（缓存策略开发自定，但失败不得缓存成「无配置」）。
  3. 弹层展示：店铺名称、服务时间（`business_hours`）、客服热线（`service_phone`）、服务说明（`service_note`）；**空字段整行隐藏，不留空标题**。
  4. `service_phone` 为非空有效号码时显示「拨打」主按钮，调用 `wx.makePhoneCall({ phoneNumber })`；号码只能来自接口，**禁止在前端硬编码任何电话号码**；拨打取消/失败给轻提示。
  5. `service_phone` 为空或请求失败时，保留现有「暂未公开客服配置」降级文案与关闭按钮；失败态提供「重试」。
  6. 弹层内若已存在反馈输入/提交等既有控件，保持其现有行为，本工单不扩展在线 IM、不新增反馈后端。
- **不做**：店铺 logo 图片（属 A 批素材/图片管线）、在线客服 IM、工单系统。
- **改动面**：**仅前端**（端点已上线）。
- **验收标准**：
  - 未登录（无 token）状态可成功请求 `/shop-info`（验证 `get` 封装不会因无 token 拦截该公开端点；若封装强制鉴权需在调用处显式走公开路径并说明）。
  - 三种数据态各有验证：完整配置 / 部分字段为空（空行隐藏）/ 请求失败（重试 + 降级文案）。
  - 有号码时调起拨号面板；取消与失败有反馈；无号码时不显示拨打按钮。
  - `npm run typecheck` 与全量 `node --test`（命令以 `miniprogram/package.json` 为准）通过；新增弹层逻辑补单测/页面测试（参照 `miniprogram/tests/` 既有 MP-B2 测试风格）。
  - 无新增硬编码 hex、无硬编码电话；文案符合状态规范空态/弹层结构。

### V2-B-02｜营销分包游客态请求短路（V8）

- **页面/路由**：`pages/marketing/home/index`、`pages/marketing/page/index`（分享/scene 可直达的分包页面）。
- **现状证据**：
  - 营销首页 `onLoad`（`pages/marketing/home/index.ts:36`）→ `load()`（`:48`）→ 无条件 `fetchHomeLayout()`（`:79`，定义 `utils/api.ts:1531-1533`），无 `hasToken()` 守卫。
  - 微页面 `onLoad`（`pages/marketing/page/index.ts:32`）→ `fetchPublishedPage(slug)`（`:86`，定义 `utils/api.ts:1536-1538`）。
  - 正确范式已在主包首页落地：游客不请求运营位（`pages/index/index.ts:97-101` `loadGuestContent()` 清空 banners/notices 后只拉商品；`:118-122` `loadBanners()` 内 `if (!hasToken()) return`）。
  - 后端测试显示 `/home-layout` 未登录返回 401（`crates/app/tests/m5_02_marketing_display.rs:1005` 注释「未登录 401」）；`GET /pages/{slug}` 的匿名可读性**待开发实测/查路由层确认**（现有测试 `:1088` 使用客户身份）。
- **要补的具体内容**：
  1. 先确认两个公开/会话端点的匿名契约（无 token 实测或读路由组），把结论写进 PR 描述。
  2. 无 token 时：对确认需要会话的端点（至少 `/home-layout`）**零请求**，页面进入游客降级态（沿用现有 E4/未配置占位样式与「登录后查看」出口，跳转登录聚焦逻辑可参考 `pages/index/index.ts:103-111`）。
  3. 若 `/pages/{slug}` 匿名可 200：允许取页面文本/图片，但图片下载遵守既有「无 token 短路」纪律（`downloadPublicImage` 走 `/files/{id}`，参考 MP-B1 图片换链与无 token 不发请求的测试约束，见 `docs/walkthrough/执行批次.md:310`）；若匿名 401，则同样短路到降级态。
  4. 已登录用户行为、骨架时序（`utils/skeleton.ts`）、E6/E7/下线占位（`pages/marketing/page/index.wxml:42-47`）不得回归。
- **改动面**：**仅前端**。
- **验收标准**：
  - 无 token 以 scene/分享路径直达两页时，Network 面板不出现必然 401 的请求；页面不白屏、有登录/返回出口。
  - 已登录态首页装修、微页面内容、图片换链、下拉刷新（`marketing/home/index.ts:40-45`）保持原行为。
  - 补游客分支测试（参照既有游客零请求测试）；全量测试与 typecheck 通过。

### V2-B-03｜购物车空态主按钮文案对齐（V2 / 状态规范 C01）

- **页面/路由**：`pages/cart/index`（E1 空购物车）。
- **现状证据**：按钮文案「去逛逛」（`pages/cart/index.wxml:54`，注释 `:49`）；状态规范内部新旧文案并存——旧文「购物车是空的 + 去逛逛」（`/home/trae/design-input/specs/extracted/tokens/design-tokens/states-spec.html:380` 附近）与修订记录 C01「按钮由『去逛逛』改为『**去下单**』」（`states-spec.html:430-432`）；订单/券空态已用「去下单」（`pages/order/list/index.wxml:88`、`pages/coupon/list/index.wxml:53`）。
- **前置决策**：**D1**（产品/设计书面确认以哪版为准；规范文本冲突不能由开发自行裁决）。
- **要补的具体内容**：
  - 若裁决采纳 C01：`pages/cart/index.wxml:54` 按钮文本改「去下单」，同步 `:49` 注释；点击处理与跳转目标（现有 `goBrowse` 去分类/首页）**不改逻辑**。
  - 若裁决保留「去逛逛」：本工单以「维持现状 + 在 v2 附录 A #1 与走查底稿记录裁决」关单，不改代码。
- **改动面**：仅前端，文案 1 处（可能为 0）。
- **验收标准**：裁决记录可追溯；改动后购物车 E1 文案与裁决一致；不改动其他页面空态文案；测试中若有文案断言同步更新并全绿。

### V2-B-04｜首页 × 「我的」信息架构收敛（C-22 / MP-P01 / MP-P06）

- **页面/路由**：`pages/index/index`、`pages/profile/index`（**只调整入口组织，不新增/删除页面与路由**）。
- **现状证据**：
  - 首页：4 主快捷（`pages/index/index.wxml:168-186`：快速订货/领券/常购/我的订单）、二级入口行（`:188-207`：活动/消息/我的券/售后等）、角色入口卡（`:209-217`：业务员/代客/配送，按身份显隐）。
  - 我的：订单 4 格（`pages/profile/index.wxml:112-129`）、更多功能（`:133-147`：优惠券/地址/发票/售后）、客服与协议（`:151` 起，弹层 `:166-191`）。
  - 重复：我的券、我的售后、我的订单等在首页与「我的」各有入口；设计稿首页仅有 4 快捷（`mini-shop.html:147`），功能集合集中在「我的」（`mini-shop.html:342-343`）。
- **前置决策**：**D7**（产品/设计对下方建议目标 IA 书面确认；开发不得自行删减入口）。
- **建议目标 IA（待批准，批准后照做；未批准则本工单不启动）**：
  1. **首页保留**：搜索、banner、公告、4 主快捷；角色工作台入口卡（业务员/代客/配送，保留现有按身份显隐与权限 Toast 逻辑，`pages/index/index.ts` 角色入口处理）。
  2. **首页二级行收敛**：移除与「我的」重复的「我的券」「我的售后」入口；「活动首页」「消息中心」迁入「我的」功能区。若 D7 决定首页仍保留这些入口，则必须合并为**单一「更多服务」分组**，禁止两套同功能宫格并存。
  3. **「我的」功能区收敛为单一列表**：订单 4 格（不动）＋ 优惠券/领券中心、收货地址、我的发票、我的售后、活动首页、消息中心、联系客服、协议；每个入口有唯一归属；确需双入口的，D7 需记录理由并要求统一埋点/来源参数。
  4. 常购清单入口（首页 `index.wxml:178-181`）的去留与 **V2-B-05** 联动：B-05 同期上线则保留并接真实页面；B-05 未冻结则维持现有 Toast，不在本工单摘除（除非 D7 明确要求隐藏）。
  5. 导航跳转正确性：Tab 页用 `wx.switchTab`，普通页 `wx.navigateTo`；不得产生死链；角色不可见入口保持现有 E3/Toast 行为。
- **明确不做**：TabBar 汉字 glyph 换图标（A 批 V1）；M20 统一代客顶部条（默认**不在 B 批**；若 D7 明确纳入，另开工单评估，避免本批膨胀）；不调整视觉风格与 token。
- **改动面**：**仅前端**（wxml 节点迁移/删除、ts 事件处理与跳转、可能的无用样式清理）。
- **验收标准**：
  - PR 描述附「入口 → 路由 → 所属页面」对照表，无死链、无未说明的重复入口。
  - 客户/游客/业务员/配送员四种身份下入口显隐与现状权限模型一致；游客 E4 登录引导不回归。
  - 现有测试中依赖被迁移入口选择器/文案的用例同步更新；`typecheck` 与全量测试通过。
  - 不删除任何页面文件、不移除 `app.json` 路由注册；被移除的仅是重复入口节点（页面仍可从其他入口/分享到达）。

### V2-B-05｜常购清单（MP-P10：新页面 + 首页入口）

- **设计稿依据**：P10 为 `views` 内联视图（`mini-shop.html:896`，内容 `tiles([0,2,1,6])`）；商品卡结构参考 `tiles()`（`mini-shop.html:146` 附近：图/名称/规格/价格/加购）。**`[0,2,1,6]` 与 `assets/p*.svg` 均为演示假数据/假素材，严禁搬入生产代码。**
- **现状证据**：
  - 首页入口「常购清单」仅弹 Toast「常购清单正在准备中，敬请期待」（`pages/index/index.wxml:178-181` → `pages/index/index.ts:254-255` `onComingSoon`）；无对应页面。
  - 后端 `router.rs` 无 `frequent/repurchase/often` 相关路由（已 Grep，0 命中）；全 `crates/` 无常购聚合实现。
  - 订单列表 `items` 无商品/规格 ID（见文首事实 3）；`GET /products` 无 IDs 批量参数（`utils/api.ts:172-179`、`crates/app/src/routes/catalog.rs:20-21`）。
- **前置决策**：**D2**（口径与技术路线，产品 + 后端 + 前端共同确认）。三条候选：
  - **路线 A（推荐，需接口）**：新增只读聚合端点（建议形如 `GET /customers/me/frequent-products`，最终路径/命名以后端路由规范为准），按约定时间窗内的有效订单聚合，返回 `product_id`、`sku_unit_id`、商品名/规格、`cover_key`、最近成交价、累计次数/件数、可售状态；下架/隐藏/不可售由后端过滤或显式标记。**后端端点需另立后端工单；前端工单在响应契约冻结后开工。**
  - **路线 B（过渡方案，需后端小改 + 前端聚合）**：在订单 `items` 序列化补 `product_id`/`sku_unit_id`（`crates/workflows/src/order.rs:866-874`），前端拉取**有限页数**（最大页数/订单数上限必须在 D2 写明，禁止全量翻页）做本地聚合；受分页上限与数据时效约束，仅作过渡，页面需注明数据口径。
  - **路线 C（运营配置）**：后台手工维护常购商品集合（需后台 UI + 接口 + 数据模型），超出 B 批前端范围，若选此路线转后续批次。
  - **D2 未冻结前本工单不启动开发**；首页入口维持 Toast，**禁止用 mock 数据或写死商品索引冒充完成**。
- **前端交付内容（契约冻结后）**：
  1. `app.json` 主包注册新页面（建议目录 `miniprogram/pages/frequent/index.{wxml,wxss,ts,json}`；路由名以项目命名评审为准，需与现有 `coupon/center`、`order/result` 风格一致）。
  2. 页面状态完整：首屏骨架（复用 `utils/skeleton.ts` 的 300ms/800ms/8s 时序与既有骨架类）、E1 空态（线性占位位 + 主文案 ≤12 字 + 单个主 CTA，按钮文案随 **D1** 裁决，跳分类/首页）、E4 游客登录引导、E6 失败重试、E7 弱网提示；若提供分类筛选再补 E2。
  3. 商品卡复用首页/分类现有卡片与加购/SKU 步进交互（参考 `pages/index/index.wxml:111` 附近、`pages/category/index.wxml:117-128`），价格/库存/起订校验走现有加购 API 与 `utils/cart.ts` 规则；图片走 `cover_url/cover_key` + `resolvePublicFileImage`/`downloadPublicImage` 换链，无图用统一线性占位（素材本身属 A 批，本工单只保证接线与占位组件）。
  4. `onShow` 刷新购物车态；加购成功反馈与购物车角标联动（自定义 TabBar 角标逻辑 `custom-tab-bar/index.wxml:11`）。
  5. 首页 `onComingSoon` 入口改为 `wx.navigateTo` 到新页（仅当本工单同期交付；否则不动）。
- **改动面**：**需接口（路线 A/C）或需后端小改（路线 B）＋ 仅前端页面**；不存在「纯前端即可完整闭环」的方案（证据见上）。
- **验收标准**：
  - 列表数据全部来自真实订单/配置；聚合规则（订单状态范围、时间窗、排序权重、同款去重、下架处理、页数上限）在代码注释与 PR 描述中写明，并回写 `docs/walkthrough/小程序功能清单.md` MP-P10。
  - 不允许出现 `mini-shop.html` 固定索引、写死商品或生产 mock；测试夹具仅限 `tests/`。
  - 七态/加购/跳详情/下拉刷新/分页（若有）通过；聚合纯函数（路线 B）必须有单元测试；页面状态测试参照 `miniprogram/tests/` 既有模式。
  - `typecheck` 与全量测试通过；新页面已在 `app.json` 注册且静态守卫（路由注册、无裸 `file_id`、无新增 hex）通过。

### V2-B-06｜精选专题 MP-P09：打通 `product_grid` 商品渲染

- **设计稿依据**：P09 为 `views` 内联视图（`mini-shop.html:896`），由 banner（`banner()` `:141-144`）＋ 三组固定商品索引 `[[0,4],[2,6],[1,5]][ad]` 构成；固定索引与演示文案**禁止照搬**。
- **现状证据**：
  - 已有营销首页 `pages/marketing/home/index`（banner `index.wxml:54-65`、宫格 `:67-79`、活动页入口 `:83-91`、弹窗广告 `:95-107`、未配置占位 `:110-114`）与微页面 `pages/marketing/page/index`（标题/文本/图片块 `index.wxml:58-70`，其中 `:69` 仅渲染「每行 N 列」）。
  - 映射层 `utils/marketing.ts:218-233` 把 `product_grid/category_grid/coupon_grid` 映射为无商品引用的空块（`image_file_ids: []`）。
  - 后端装修配置与选品已具备（`m5_01_marketing_decoration.rs:730,:770`、`crates/modules/src/marketing.rs:1667-1709`、`crates/adapters/src/repositories/coupons.rs:3058-3090`），但公开渲染接口不解析商品卡（`m5_02_marketing_display.rs:1093-1103` 仅断言 `config`/`ref_ids`）；`GET /products` 无 IDs 批量参数。
- **前置决策**：**D3**（产品 + 后端确认路线）：
  - **路线 ①（推荐：需接口小改 + 前端）**：公开接口在 `product_grid` 组件内按 `ref_ids` 解析返回精简商品卡（`product_id`、名称、规格、`cover_key`、价格、可售/下架态），或为 `GET /products` 增加 `ids` 批量参数（受数量上限与可售过滤约束）；小程序改造 `utils/marketing.ts` 类型与映射，渲染真实商品网格。
  - **路线 ②（受限纯前端，不推荐）**：若后端明确不排期，前端按 `ref_ids` 逐个请求商品详情（并发上限与失败占位需定义，复用现有并发纪律）；需先确认商品详情端点对下架/无权限商品的返回形态，接受瀑布请求、限流与状态不一致风险，并在 PR 记录该过渡方案的退役条件。
  - **路线 ③（转出 B 批）**：若产品要独立「专题」模型/专题落地页（N-02）而非复用装修体系，则属**需全新开发**，移出 V2-B，转后续批次；本工单关闭并在 v2 附录 A #3 与底稿登记。
- **前端交付内容（路线 ①/②）**：
  1. 微页面（必要时含营销首页宫格落地）渲染 `product_grid`：商品图、名称、规格、价格、加购按钮、点击跳商品详情；复用现有商品卡/加购/图片换链与无图占位。
  2. `config.columns` 决定列数（后端已存，测试见 `m5_02:1102`），样式消费 token，不新增硬编码色值。
  3. `ref_ids` 为空或商品全部下架时，显示既有占位体系（`pages/marketing/home/index.wxml:110-114`），不得留空白区块；下架/不可售商品显示不可购态或按后端过滤结果不渲染（与契约一致）。
  4. 骨架/E6/E7/下线页占位沿用；游客策略与 **V2-B-02** 一致（本工单依赖 B-02 的短路结论）。
  5. `category_grid`（跳分类并定位）、`coupon_grid`（复用 `claimCoupon`，`utils/api.ts:684`）**默认不在本工单**：若 D3 明确 P09 只做商品专题，另开小工单或并入；防止范围膨胀。
- **改动面**：**需接口小改 + 仅前端**（路线①）；或受限仅前端（路线②）；不含后台装修选品 UI（已存在，若实测有缺陷另报 bug 工单）。
- **验收标准**：
  - 运营在后台配置并发布 1 个含真实在售商品的专题微页面后，小程序经首页「活动页」入口与分享 `slug` 直达，商品卡渲染、价格正确、可加购、可跳详情。
  - 下架/隐藏商品不出现或呈不可购态，行为与后端过滤测试（`m5_01:730`）一致；空配置显示占位而非白屏。
  - 映射层/渲染补测试（含空 `ref_ids`、全部下架、columns 缺失兜底）；全量测试与 typecheck 通过；无固定索引假数据。

### V2-B-07｜订单列表渲染商品明细行（MP-P11）

- **页面/路由**：`pages/order/list/index`（订单卡 `index.wxml:98-119`，当前摘要行 `:110` 附近 `summary_text`「N 款 · M 件」；数据映射 `index.ts` 中 `summary_text`/`item_kind_count`/`total_qty` 组装处）。
- **现状证据**：后端列表每条订单已返 `items`（`crates/workflows/src/order.rs:866-874`，字段见文首事实 2）；前端 `OrderSummary.items?: OrderSummaryItem[]` 类型已存在（`utils/api.ts:329-332` 附近）；但 items **无商品/规格 ID**，因此明细行只能做文本与金额展示，**不能点击跳商品、不能加购**。
- **前置决策**：**D5**（卡片信息密度）：
  - A. 保持「款/件」摘要：本工单取消，仅在 v2 附录 A #5 记录后端已具备 items。
  - B. 追加轻量明细：每卡最多展示 2–3 行（商品名 + 规格 + `×qty` + 行金额），超出显示「等 N 件商品」。
  - C. 完整逐行（对齐设计稿 `mini-shop.html:251` `bill(o.items)`）：卡片显著变长，需设计确认列表扫读密度与分页 page_size。
- **要补的具体内容（D5 选 B/C 后）**：
  1. 订单卡新增只读商品行模板，字段严格映射 `product_name/spec_text/unit_name/qty/line_amount_cent`；金额格式化复用现有分→元工具与 `.price`/`.num` 样式（**V3 数字字体 token 落地属 D 批，不在本工单扩范围**）。
  2. 方案 B 的折叠/展开：默认折叠，展开集合按订单 id 存页面 data；翻页/下拉刷新后的保持策略在 PR 说明（建议仅当前会话保持）。
  3. `items` 缺失/空数组时回退现有 `summary_text`，不得出现空明细块。
  4. 长名称两行截断、规格弱化色、逾期标（`:118`）与状态标签不被挤压。
  5. **不加商品点击/加购**（缺 ID）；若 D5 要求可点击，转为「后端 items 补 ID」需求，与 V2-B-05 路线 B 的后端改动合并立项。
- **改动面**：**仅前端**（纯展示；无需接口）。
- **验收标准**：
  - 用后端真实/夹具数据覆盖：单商品、多商品折叠、`items=[]`/缺失回退、长名称、金额为 0/退款行等场景；测试断言渲染行数与折叠逻辑。
  - 不新增点击跳转（除非 ID 已由后端补齐并另立契约）；列表滚动性能与 `setData` 数据量经评审无明显退化。
  - 全量测试、typecheck 通过。

### V2-B-08｜发票申请摘要 / 发票文件下载（MP-M06 / MP-P14，B-05）

- **页面/路由**：`pages/invoice/list/index`（详情弹层 `index.wxml:133` 起；文件占位按钮当前仅 Toast，`index.ts:430` 附近）、`pages/order/detail/index`（发票申请弹层 `index.wxml:244-327`）。
- **现状证据**：发票抬头 CRUD 与开票申请已完整（`pages/invoice/list/index.wxml:176-246`；API `fetchInvoiceTitles` `utils/api.ts:1578`、`applyInvoice` `:1609`、`fetchMyInvoiceApplications` `:1635`，路径 `:1651`）；但申请记录无发票号/发票文件字段，详情中文件入口为占位；B-05 在 `docs/walkthrough/执行批次.md:346,:362` 登记为字段/下载待确认。
- **前置决策**：**D6**（本期是否纳入；发票开具依赖人工/外部流程，需产品+后端确认 `invoice_no`、`invoice_file_id`/`file_url`、`issued_at` 等字段来源与下载鉴权）。
- **要补的具体内容（仅当 D6 批准且契约在本批冻结）**：
  1. `utils/api.ts` 按契约补发票申请类型字段与文件下载路径；文件下载优先复用 `wx.downloadFile` + `wx.openDocument`（PDF/图片）或项目既有文件预览通道（先 grep 现有 `openDocument`/`downloadFile` 用法保持一致），鉴权 header 与 `/files/{id}` 纪律沿用现有文件通道。
  2. 发票详情弹层展示：发票号、开具时间、发票文件项（有文件才显示按钮）；下载中 loading、失败重试、`openDocument` 失败提示。
  3. 订单详情发票区域展示申请摘要状态（与现有弹层状态联动），不重复实现申请流程。
  4. **若 D6 决定本期不做**：前端维持现有占位与 Toast，本工单仅完成「契约确认结论」登记，**不得虚构字段或用假 URL/假文件实现下载**；B-05 继续在 `搁置决策.md`/底稿挂账。
- **改动面**：**需接口**（发票字段与文件来源/权限）＋ 条件性前端；无契约则前端开发量为 0。
- **验收标准**：
  - 契约测试覆盖有文件/无文件/无权限三种响应；真机或开发者工具能打开真实发票文件（沙箱无真机，未验证项必须在 PR 与底稿列明，不得伪造截图）。
  - 无文件时不展示下载按钮；不影响抬头管理与申请提交既有测试。

### V2-B-09｜商品详情「采购说明」文案核对（MP-P03，无开发量或仅文案）

- **现状（派工复核更正）**：采购说明区块已实现，为前端静态规则文案（`miniprogram/pages/product/detail/index.wxml:80-83`：起订量、单笔上限、起送、签收提示等；具体文案以当前文件为准）。v2 报告初稿「未见采购说明」系误判，已在 v2 文首统计、P03 行与附录 A #4 更正（17 完整 / 10 部分 / 2 缺失）。
- **要做的事**：
  1. **D4**：产品/运营核对该静态文案是否符合店铺真实规则（起送金额、起订/箱规、运输/冷藏、签收与售后提示），给出「确认可用」或新文案。
  2. 若仅改文案：可作为普通前端文案 PR，建议并入 V2-B-01 或 V2-B-04 同一批次提交，不单独占开发工单。
  3. 若要求按店铺配置/后台字段动态化：属**需接口**，另立工单（可与 `/shop-info` 或店铺设置扩展合并评估），不在 V2-B 承诺。
- **改动面**：仅文案（可能为 0）。
- **验收标准**：产品书面确认记录；文案不得包含设计稿演示商家的虚构规则；改动后商品详情测试快照/断言同步。

---

## 2. 明确不在 V2-B 批范围内（防止越界）

以下项来自 v2 §5 的 **V2-A / V2-C / V2-D** 及挂账决策，**本批一律不做**；如产品要求提前插入，须走工单变更并评估对 B2 并行流的影响。

### 2.1 属于 V2-A（观感止血），不在本批

- **V1 图标线性化全部工作**：TabBar 汉字 glyph（`miniprogram/utils/tabbar.ts:8-13`、`custom-tab-bar/index.wxml:9`）、首页/工作台汉字入口（`pages/index/index.wxml:171-218`）、空态 `.empty-glyph`（`app.wxss:242-247`）替换为线性图标套件。
- **素材与运营数据**：商品主图、详情图、首页 banner、公告、类目图标、默认占位图、品牌 logo 等（v2 §3.2/§3.3 最小素材清单）；运营后台灌数据。
- **购物车商品封面接线（B-13 前端段）**：虽为纯前端且后端 `cover_key` 已就绪（`crates/modules/src/cart.rs:27`、`crates/workflows/src/cart.rs:189`），但在 v2 批次划分中属于 **A 批**（与无图占位统一、素材止血一起验收）；如要提前做，需显式变更，不得在 V2-B-01/04 中夹带。
- **V6 窗口底色对齐**（`app.json:87` `#f5f6f8` → token 页底色 `#F3F6FC`）与 **V5 导航标题「青屿订货」命名**：属 A/D 配置与品牌决策，D1–D7 不含此项。

### 2.2 属于 V2-C（业务员/配送闭环），不在本批

- 抢单池脱敏详情 `GET /delivery-tasks/{task_no}/pool-detail` 接线（`crates/app/src/router.rs:284`、`crates/app/src/routes/delivery.rs:448`；小程序零引用）。
- M16 签收页回收商品添加/移除行、「全额抵扣，确认签收」动作（`packages/delivery/pages/sign/index.wxml:116-196`）。
- 配送任务详情签收凭证图展示；撤回转单端点/交互；抢单计数、代收货款独立交款页等待确认项。
- B-03 客户内部备注 memo（**需数据库迁移 + 接口**，`packages/salesman/pages/customer/detail/index.wxml:95` 占位）。
- M17/M18 提成/配送费目标底薪本地试算（可纯前端但归属 C 批）、B-09/B-10 持久化。
- 配送 P3 收尾（转单计数在途去重、`pending_sign_cent` 兜底、只读 toast 身份措辞，`docs/walkthrough/执行批次.md:387-393`）。

### 2.3 属于 V2-D（规范收尾/外部能力/真机验收），不在本批

- V4 全局断网条 `wx.onNetworkStatusChange`；V3 金额 `--font-money`/数字字体族落地；V7 角标语义色 token；V10 间距 token 全量收敛。
- B-11 邀请海报 canvas（N-03）与微信太阳码/小程序码（需 AppID/secret、后端 `wxacode/getUnlimited`）。
- B-14 生产微信 `code2Session` 登录与手机号绑定（上线前置，但与本批观感/补口无关，不得借机改登录链路）。
- MP-B6 真机回归、24 张截图复拍归档、iOS/Android 授权与支付验证（本批开发自测可在开发者工具进行，但**不得伪造真机证据**）。

### 2.4 其他显式排除

- **MP-M11 演示身份切换、MP-M15 模拟接收方处理**：设计稿演示控件（`mini-shop.html:121,:127,:576-584`），永不按演示件实现；真实转单接受/拒绝已在 `packages/delivery/pages/transfer/index.wxml:37-65`。
- **M20 统一代客顶部条**：默认不进 B 批；仅当 D7 明确批准后另开工单。
- **不新建设计稿之外的页面**：V2-B-05 常购、V2-B-06 专题承接的 P09/P10 均为设计稿已有视图；发票/售后/消息/营销等超集页面已存在，本批不为「补功能」擅自新增其他页面。
- **不做后端迁移、不做部署/发布/推送**；后端接口工作（V2-B-05/06/08）另立后端工单，本工单不授权前端自行改 `crates/`（若全栈小队同一责任人，需在工单评论明确拆分后端任务与验收）。
- 历史 **MP-B1/B2/B3 已合并**，不得重复实现（见 `docs/walkthrough/执行批次.md` 尾部登记）。

---

## 3. 需用户/产品先确认的决策点（从 v2 附录 A 15 条中筛出的 B 批相关项）

> 以下 7 项中，**D2、D3、D7 是 B2 开工硬前置**；D1、D4、D5、D6 可异步书面裁决，但未裁决前对应工单保持「阻塞/仅核对」状态。请在工单评论或评审纪要中给出**书面结论 + 选择项编号**，开发不接受口头转述。v2 附录 A 中 #2、#7–#15 属于 A/C/D 批或后端/真机事项，本批不决策、不展开。

| 决策 | 议题 | 可选项（建议仅在以下范围内选择，不新增议题） | 阻塞工单 | 建议责任方 |
| --- | --- | --- | --- | --- |
| **D1** | 购物车 E1 空态主按钮文案：状态规范旧文「去逛逛」（`states-spec.html:380`）与修订 C01「去下单」（`:430-432`）冲突 | ① 采 C01 改「去下单」；② 保留「去逛逛」并回改规范；③ 另定文案（需设计出规范修订） | V2-B-03；间接影响 B-05 空态 CTA 文案 | 产品 + 设计 |
| **D2** | 常购清单数据口径与技术路线（v2 附录 A #3 前半、N-01、底稿疑点 #3） | A 新增常购聚合只读端点（推荐）；B 订单 items 补 ID + 前端有限页聚合（过渡，需定页数上限）；C 后台手工配置（转后续批次）；或本期不做、保留 Toast | **V2-B-05（硬前置）** | 产品 + 后端 + 前端 |
| **D3** | 精选专题实现路线（v2 附录 A #3 后半、N-02） | ① 扩展现有装修：公开接口解析 `ref_ids` 商品卡或 `/products` 增 ids 参数（推荐）；② 前端逐 ID 请求（受限过渡）；③ 独立专题模型/页面（转 C/后续新开发批次） | **V2-B-06（硬前置）** | 产品 + 后端 + 前端 |
| **D4** | 商品详情采购说明：静态文案是否可用；是否要后台可配置（v2 附录 A #4） | ① 确认现有文案（可能给修改文案）；② 要求可配置（另立需接口工单，移出本批） | V2-B-09 | 产品/运营 |
| **D5** | 订单列表卡片信息密度（v2 附录 A #5；后端 items 已就绪但无 ID） | A 保持「款/件」摘要；B 追加 2–3 行 + 折叠；C 完整逐行（需设计确认密度）；若要行可点击则追加「items 补 ID」后端需求 | V2-B-07 | 产品 + 设计 |
| **D6** | 发票摘要/发票文件是否纳入本批（v2 附录 A #6、B-05） | ① 纳入：后端冻结发票号/文件字段与下载鉴权契约；② 不纳入：维持占位，B-05 继续挂账 | V2-B-08 | 产品 + 后端 + 财务流程负责人 |
| **D7** | 首页 × 我的 IA 收敛方案；M20 统一代客条是否纳入；角色底栏口径追认（v2 附录 A #13、底稿疑点 #10） | ① 批准 §V2-B-04 建议目标 IA（首页 4 快捷 + 角色卡，重复入口归「我的」）；② 保留首页二级行但合并为「更多服务」单一分组；③ 维持现状（则 V2-B-04 关单）；另需明确 M20 是否进本批（默认不进）与角色工作台不显示客户 TabBar 的现状是否追认 | **V2-B-04（硬前置）**；影响 B-05/B-06 首页入口接入 | 产品 + 设计 |

---

## 4. 建议执行顺序与 B1/B2 拆分

### 4.1 拆分边界

- **B1（立即开工，零决策/零后端依赖）**：V2-B-01 客服接线、V2-B-02 营销游客短路。二者文件域不重叠（`pages/profile` vs `pages/marketing`），**可并行**。
- **B1 附带快速项**：V2-B-03 仅 1 行文案，D1 一旦书面裁决，可由 B1 任一开发顺带完成，不单独占迭代。
- **决策门 G0（建议 B1 进行中安排一次 30–60 分钟评审）**：集中裁决 D1–D7；D2/D3/D7 未结论前，V2-B-04/05/06 不得开工；D4/D5/D6 可异步在 B2 对应工单启动前给出。
- **B2（决策冻结后）**：V2-B-04（IA）、V2-B-05（常购）、V2-B-06（专题）、V2-B-07（订单明细）、V2-B-08（发票，条件性）、V2-B-09（文案核对）。

### 4.2 推荐顺序与并行可行性

```text
B1 流（可并行）
 ├─ V2-B-01 客服 /shop-info ─────────────┐
 └─ V2-B-02 营销游客短路 ──┐              │
                           ├─（D1 裁决）V2-B-03 文案（1 行，顺带）
决策门 G0：D1–D7 评审 ─────┘
B2 流（三条并行流，按文件域分工）
 ├─ 流 α · IA：V2-B-04 首页/我的收敛（含 V2-B-09 文案并入）
 ├─ 流 β · 数据/新页：V2-B-05 常购（依赖 D2 + 后端契约）
 │                   V2-B-06 专题 product_grid（依赖 D3 + 后端契约，且复用 B-02 结论）
 └─ 流 γ · 订单/发票：V2-B-07 订单明细行（D5）
                     V2-B-08 发票文件（D6，条件性，依赖后端契约）
```

- **流 α 与流 γ 可完全并行**：文件域分别为 `pages/index`+`pages/profile` 与 `pages/order/list`+`pages/invoice`+`pages/order/detail`。
- **流 β 内部顺序**：建议 V2-B-04 先合并（确立首页入口归属与 `app.json` 改动范式），再做 V2-B-05、V2-B-06 的首页/`app.json` 接入；若并行，需约定 `app.json` 与 `pages/index/index.wxml` 由流 α 统一 rebase/合并，避免同文件冲突。
- **后端依赖并行策略**：D2/D3/D6 若选「需接口」，后端工单应在 G0 后立即启动；前端可先做**不依赖契约的部分**（页面骨架、七态、纯函数与测试夹具、类型草案），但**不得合并 mock 数据或写死响应**作为完成态；契约冻结后替换为真实 API 并联调。
- **V2-B-06 依赖 V2-B-02 的游客策略结论**（同一营销域），建议 B-02 先于 B-06 合入。
- 推荐总体先后：**B-01 ∥ B-02 → G0 → B-04 →（B-05 ∥ B-06 ∥ B-07 ∥ B-08）**；B-03/B-09 作为顺带项插入。

### 4.3 每个工单统一的完工要求

1. 基于最新 `main` 拉分支（基线证据为 `efceac90`，开工前确认 HEAD；若基线前进导致行号漂移，以当前代码为准并在 PR 说明）。
2. 前端改动限制在 `miniprogram/`；后端工作另单（V2-B-05/06/08）。新页面必须在 `miniprogram/app.json` 注册。
3. 复用既有设施：`utils/skeleton.ts` 时序门、统一 request 封装、`hasToken()`、`resolvePublicFileImage`/`downloadPublicImage` 图片换链、`utils/cart.ts` 加购校验、`styles/tokens.wxss` token；禁止裸绑 `file_id`、禁止新增硬编码 hex 色值、禁止硬编码电话/URL。
4. 测试门禁：`cd miniprogram && npm run typecheck` 与 `npm test`（具体脚本以 `miniprogram/package.json` 为准；历史基线 230+ 用例，不得回归）；新增纯逻辑配单测、新页面/改动弹层补渲染或状态测试；静态守卫（路由注册、token 用色、无原生 button 违规、无裸 file_id）必须通过。
5. 状态完整性：改动/新增页面按适用范围覆盖骨架与 E1/E2/E3/E4/E6/E7；空态遵守「线性占位 + 主文案 ≤12 字 + 单一主 CTA」（`states-spec.html:254-255,:347,:349`）；文案冲突按 D1 裁决。
6. 证据回写：完工后在 `docs/walkthrough/小程序功能清单.md`（MP-P09/P10/P11、M06/M09 等）与 `docs/walkthrough/执行批次.md` 新增批次登记（改动文件、测试结果、未验证项、后端工单号）；真机/支付/授权未验证项如实标注，**不得伪造截图或运行结果**。
7. 本批不提交本工单文档与 v2 报告到代码分支（除非用户另行要求）；开发提交按用户/仓库授权执行。

---

## 附录：本工单引用的关键证据索引

- 设计稿：`/home/trae/design-input/html-mockups/mini-shop.html`（P01 `:147`、P09/P10/P14/P15/P19 内联于 `:896`、P11 `:250-251`、P12 `:252-256`、P06 `:342-343`、M09 入口 `:343`）。
- 规范：`states-spec.html:254-255,:347,:349,:380,:430-432`；`tokens-spec.html` 小程序 token 章节。
- 后端：`crates/app/src/router.rs:165-166`（shop-info）、`:284`（pool-detail，C 批）；`crates/workflows/src/settings_admin.rs:186-193`（店铺字段）；`crates/workflows/src/order.rs:866-874`（订单 items）；`crates/app/tests/m5_01_marketing_decoration.rs:730,:770`、`m5_02_marketing_display.rs:1088-1103`（装修契约）。
- 前端：`utils/api.ts:172-179`（商品查询）、`:329-332`（订单 items 类型）、`:684`（领券）、`:1520-1538`（营销页 API）、`:1578-1651`（发票）；`pages/index/index.ts:97-122,:254-255`（游客范式/常购 Toast）；`pages/marketing/home/index.ts:36-89`、`pages/marketing/page/index.ts:32-86`；`utils/marketing.ts:218-233`；`pages/profile/index.wxml:112-191`；`pages/cart/index.wxml:49-54`；`pages/order/list/index.wxml:98-119`；`pages/product/detail/index.wxml:80-83`；`pages/invoice/list/index.ts:430`。
- 底稿：`docs/walkthrough/小程序功能清单.md`（MP 编号与 B-/N-/C- 缺口）、`docs/walkthrough/执行批次.md:298-393`（MP-B1/B2/B3 与 P3 挂账）、`docs/walkthrough/搁置决策.md`（B-03/B-05/B-09/B-10/B-11/B-14）。
