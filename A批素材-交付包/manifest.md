# 青屿订货 · A 批小程序素材包 Manifest

- **版本**：v1.0（首版备料）
- **日期**：2026-12-26
- **适用基线**：仓库 `FuJiaBio_distributor_Mall_261117` 分支 `trae/agent-66b1017a7383aa03`，HEAD `efceac9`（B 批施工中，本包仅新增素材，不改动仓库代码）
- **依据文档**：
  - 《青屿订货 · 双端设计 Token 规范 v1.0》
  - 《青屿订货 · 小程序骨架屏与空数据态规范》（E1–E7）
  - `/home/trae/handoff/小程序差距清单v2.md`：§0.4 第 1 件 P0「素材止血」（L64）、§3 素材缺口（L171–205）、§5 V2-A 范围（L259–265）
  - `/home/trae/handoff/B批工单.md`：TabBar 换图标、素材、B-13 购物车封面接线均明确划归 V2-A，B 批不夹带
- **盘点方式**：逐文件核对 `miniprogram/` 38 个含 glyph/空态的 WXML 与对应 WXSS 实测尺寸；下文行号均对应该基线，B 批合并后若漂移，以 class 名与结构为准。
- **导出方式**：手工编写 SVG 源 → `@resvg/resvg-js` 确定性栅格化导出 PNG（非截图、无合成器丢块问题）。

---

## 1. 交付目录与数量

```
A批素材/
├── manifest.md                 # 本文件
├── file-list.csv               # 全部 326 个 PNG 的机器清单（UTF-8 BOM，Excel 可直接打开）
├── svg/                        # 106 个 SVG 设计源（stroke="currentColor"，占位场景除外）
│   ├── tabbar/        8        #   TabBar 4 组 × 选中/未选中
│   ├── icons/        61        #   主线性图标库（48 viewBox，stroke-width 3）
│   ├── empty/        23        #   空态图标（160 标称，#9AA6B8，stroke-width 0.9 等效 3rpx）
│   ├── category/      6        #   一级类目临时图标（3 枚 × 2 态）
│   └── placeholder/   8        #   无文字场景占位（viewBox 即 @2x 像素尺寸）
└── png/                        # 326 个可直接接线 PNG（全部 RGBA）
    ├── tabbar/        8        #   81×81（微信自定义/原生 TabBar 推荐尺寸）
    ├── brand/       122        #   61 图标 × @2x(48×48)/@3x(72×72)，#2463EB
    ├── neutral/     122        #   61 图标 × @2x(48×48)/@3x(72×72)，#4A5668
    ├── empty/        46        #   23 空态 × @2x(160×160)/@3x(240×240)，#9AA6B8
    ├── category/     12        #   3 图标 × 2 态 × @2x(64×64)/@3x(96×96)
    └── placeholder/  16        #   8 场景 × @2x/@3x（不透明场景底，非透明）
```

- 合计 **SVG 106 + PNG 326 + CSV 1**；整包约 **2.1 MB**（`png/` 约 1.6 MB，`svg/` 约 448 KB）。
- `file-list.csv` 列：`file,group,key,scale,width_px,height_px,color_hex`，尺寸/色值以实际 PNG 文件扫描生成，与本 manifest 一致。

---

## 2. 色板与 Token 对照

| 色值 | Token / 用途 | 本包使用位置 |
| --- | --- | --- |
| `#2463EB` | `--color-brand-500` / `--color-text-selected` / `--color-action-primary-bg` | TabBar 选中、`png/brand/`、分类选中态、场景主线条 |
| `#4A5668` | `--color-text-secondary` | `png/neutral/`（入口默认/次级操作） |
| `#5E6C85` | `--color-text-tertiary` | 分类图标默认态 `cat-*-normal` |
| `#9AA6B8` | `--color-text-disabled` / `--empty-icon-color` | TabBar 未选中、全部空态图标 |
| `#F0F4FC` | `--color-bg-selected` | 占位场景浅色坡地/衬底 |
| `#F8F9FB` | `--color-bg-inset` | 占位场景底色 |
| `#EDF1F7` | `--color-border-hairline` | 场景细线 |
| `#E8EDF4` | `--color-border-default` | 场景中性描边 |
| `#DCE7FD` `#B9CFFB` `#8FB2F8` `#1D4ED8` | 品牌蓝阶梯辅助色（仅占位插画内部使用，非新增 Token） | 占位场景装饰圆/器物层次 |

规范要求「图标一律线性，不新增彩色插画」：全部功能图标为单色描边；仅 8 张占位场景为浅底蓝色线性静物，用于无商品/无运营图时的视觉兜底，不属于彩色图标体系。

---

## 3. 命名、倍率与引用规则

1. **功能图标**：`png/<variant>/<key>@2x.png`、`<key>@3x.png`；SVG 源 `svg/icons/<key>.svg`。
   - `brand/` 品牌蓝：选中态、主操作、需要强调的入口。
   - `neutral/` 次级墨色：默认入口、列表行、非强调操作。
   - SVG 源使用 `stroke="currentColor"` 且根节点带 `color`，可在支持 SVG 的容器中随文本色变色；**小程序 `<image>` 运行时请直接引用 PNG**，不要依赖 CSS 改 PNG 颜色。
2. **TabBar**：`png/tabbar/tab-<home|category|cart|profile>-<normal|active>.png`，固定 **81×81**，不另出倍率（81px 即微信推荐的 3x 资源）。
3. **空态**：`png/empty/empty-<scene>@2x.png`（160×160）/ `@3x.png`（240×240）；对应 Token `--empty-icon-size:160rpx`、行内 `--empty-icon-size-inline:112rpx`、`--empty-icon-stroke:3rpx`、`--empty-icon-color:#9AA6B8`（`styles/tokens.wxss:294-297`）。
4. **分类图标**：`cat-<bottle|cup|category>-<normal|active>`，@2x 64×64 / @3x 96×96，对应 `.cat-tab-icon/.cat-tab-img` 的 64×64rpx 槽（`pages/category/index.wxss:46-62`）。
5. **占位场景**：文件名中的尺寸即 @2x 像素（数值与 rpx 槽 1:1，按 750rpx 设计稿 @2x 换算）；@3x = 宽×1.5 取整。占位图为**不透明 RGBA**，与透明图标不同。
6. 触控纪律：图标视觉盒建议 40–48rpx（瓷贴内），可点热区保持 `--layout-tap-target-min:88rpx`（`tokens.wxss:265`）；首页入口瓷贴现状为 80×80rpx 字形盒（`pages/index/index.wxss:135-137`），图片在其中居中即可。

---

## 4. TabBar 图标（8 个，81×81）

现状：`utils/tabbar.ts:8-13` 定义「首/类/车/我」glyph（index 0–3），渲染于 `custom-tab-bar/index.wxml:9` 的 `.tab-glyph` 文本，购物车角标在 `:11`。临时汉字方案已登记 **MP-M19**（P3 豁免），本批按 **V2-A** 替换为线性图标。

| 文件名（`png/tabbar/`、`svg/tabbar/` 同名） | 用途 | 态 | 色值 | 对应 glyph / 位置 |
| --- | --- | --- | --- | --- |
| `tab-home-normal.png` / `tab-home-active.png` | 首页 | 未选/选中 | `#9AA6B8` / `#2463EB` | 「首」，`custom-tab-bar/index.wxml:9` index 0 |
| `tab-category-normal.png` / `tab-category-active.png` | 分类 | 未选/选中 | `#9AA6B8` / `#2463EB` | 「类」，index 1 |
| `tab-cart-normal.png` / `tab-cart-active.png` | 购物车 | 未选/选中 | `#9AA6B8` / `#2463EB` | 「车」，index 2；角标节点 `:11` 保留 |
| `tab-profile-normal.png` / `tab-profile-active.png` | 我的 | 未选/选中 | `#9AA6B8` / `#2463EB` | 「我」，index 3 |

**接线建议（自定义 TabBar，当前架构）**：

```xml
<!-- custom-tab-bar/index.wxml:9 替换 -->
<image class="tab-icon"
       src="{{index === selected ? item.iconActive : item.iconNormal}}" />
<!-- 原 <view class="tab-glyph">{{item.glyph}}</view> 删除；.tab-badge 角标不动 -->
```

- 在 `utils/tabbar.ts` 的 list 常量（或组件 data）中为四项补 `iconNormal/iconActive` 本地路径，如 `/assets/a-batch/tabbar/tab-home-active.png`。
- 建议 `.tab-icon { width:48rpx; height:48rpx; }`（81px 源在高分屏仍清晰；如设计走 54rpx 盒可直接放大，源图有余量），与 `.tab-text` 间距沿用现状；角标定位需在真机复核（MP-M19 记录过约 12rpx 缝隙问题）。
- 若后续改用**原生 tabBar**（`app.json` 的 `tabBar.list`）：`iconPath/selectedIconPath` 只接受**本地 PNG/JPG**，不支持 SVG/网络图片，直接使用本目录 81×81 PNG；切换架构属独立变更，不在本批素材任务内。

---

## 5. 主线性图标库（61 枚）与页面/工单对照

运行时文件：`png/brand/<key>@2x|@3x.png`（蓝）、`png/neutral/<key>@2x|@3x.png`（墨）；设计源 `svg/icons/<key>.svg`。
下表「替换字符」为当前页面 `.entry-icon/.shortcut-glyph/.cat-cart-glyph/.photo-glyph` 等汉字字形；行号基于 HEAD `efceac9`。

### 5.1 首页 MP-P01（`pages/index/index.wxml`）

| key | 用途 | 替换字符 / 位置 | 工单 |
| --- | --- | --- | --- |
| `bag-plus` | 快速订货 | 「订」`:171` | V2-A、P01 |
| `ticket-percent` | 领券中心 | 「券」`:175` | V2-A、P01 |
| `repeat` | 常购清单 | 「常」`:179`（页面 MP-P10 未建，入口仍 Toast） | V2-A、MP-P10 |
| `receipt` | 我的订单 | 「单」`:183` | V2-A、MP-P11/12 |
| `gift` | 活动首页 | 「活」`:192`，落地 `pages/marketing/home` | V2-A、MP-P09 |
| `bell` | 消息中心 | 「信」`:196`，落地 `pages/notifications` | V2-A |
| `ticket` | 我的券 | 「券」`:200`，落地 `pages/coupon/list` | V2-A、MP-P08 |
| `aftersale` | 我的售后 | 「售」`:204`，落地 `packages/aftersale/pages/home` | V2-A、MP-P15 |
| `briefcase` | 业务员工作台 | 「业」`:210` | V2-A、MP-P16 |
| `user-switch` | 代客下单 | 「客」`:214`（`canAssist`） | V2-A、MP-P17/M20 |
| `truck` | 配送工作台 | 「配」`:218`（`isCourier`） | V2-A、MP-P24 |

> 首页二级入口与「我的」功能重复是 **C-22 IA 收敛项（待产品确认，V2-A 只换图标不做归并）**；若后续归并，本包图标可直接随入口迁移复用。

### 5.2 我的 MP-P06（`pages/profile/index.wxml`）

| key | 用途 | 替换字符 / 位置 |
| --- | --- | --- |
| `wallet` | 待付款 | 「付」`:114` |
| `package` | 待发货 | 「发」`:118` |
| `truck` | 配送中 | 「配」`:122` |
| `check-circle` | 已完成 | 「完」`:126` |
| `ticket` | 我的优惠券行 | `:135`（行尾 chevron 用 `chevron-right`） |
| `map-pin` | 收货地址行 | `:138` |
| `file-text` | 我的发票行 | `:141` |
| `aftersale` | 我的售后行 | `:144` |
| `headset` | 联系客服行 | `:151`（客服端点 B-12 未就绪，保持现有降级） |
| `category` | 分类/协议等其余功能行 | `:149-156` 区块 |
| `avatar` | 默认用户头像 | 字符头像 `:81` |
| `lock` | 无权限态主图标 | 「权」`:64`（E3，详见空态表 `empty-permission`） |

### 5.3 分类 MP-P02（`pages/category/index.wxml`）

| key | 用途 | 位置 |
| --- | --- | --- |
| `search` | 搜索入口 / 空结果 | 搜索按钮 `:12`；空结果「搜」`:70`（E2，空态用 `empty-search`） |
| `filter` | 筛选无结果 | 筛选空态（可复用 `empty-filter`） |
| `category` | 一级「全部商品」类目临时图标 | `:24-26`，无 `icon_path` 时替换 `<text>{{item.glyph}}</text>` |
| `bottle` / `cup` | 酒水 / 饮品等一级类目临时统一图标 | 同上；正式类目图由运营经 `icon_path/icon_url` 下发（见 §8） |
| `cart` | 底部购物车条 | 「车」`.cat-cart-glyph` `:153`，工单 MP-M21 |
| `plus` | 列表右侧加购方块 | 加购按钮（与首页 `.product-add` 同款） |
| `image` | 商品图缺省 | `.cat-product-cover` 144rpx 槽（`:165-167`），场景图优先用 `ph-product-square` |

### 5.4 购物车 MP-P04（`pages/cart/index.wxml`，封面接线 B-13）

| key | 用途 | 位置 |
| --- | --- | --- |
| `cart` | 空购物车主图标 | 「车」`:52`（E1，空态文件 `empty-cart`，文案「去下单」属 B 批 V2-B-03） |
| `alert` | 列表加载/操作错误 | 「!」`:35`（E7 用 `empty-network`） |
| `plus` / `minus` | 数量步进器 | 数量控件 |
| `trash` | 删除商品 | 左滑/管理删除 |
| `edit` | 编辑模式 | 管理入口 |
| `check` / `check-circle` | 勾选/选择态 | 行选择、全选 |
| `image` | 缩略图加载前/失败占位 | 新增 `<image>` 缩略图槽 144rpx（Token `--layout-thumb-size`） |

> **B-13 接线边界**：后端 `cover_key` 已就绪，接线属 V2-A/B-13 前端段：`CartItem` 补 `cover_key` → `resolvePublicFileImage`/`downloadPublicImage` 换链 → 购物车行加 `<image>`；遵守无 token 短路、**禁止裸绑 `file_id`** 的既有测试纪律（差距清单 L65、L261）。本包只提供占位与图标，不改代码。

### 5.5 订单 MP-P11 / MP-P12 / 结果页

| key | 用途 | 位置 |
| --- | --- | --- |
| `wallet` `package` `truck` `check-circle` | 待付款/待发货/配送中/已完成状态 | 列表状态标签与详情进度 |
| `receipt` | 空订单 | 「单」`pages/order/list/index.wxml:85`、`pages/order/detail/index.wxml:63`（`empty-order`） |
| `filter` | 筛选无结果 | `order/list/index.wxml:77`（`empty-filter`） |
| `alert` | 加载失败 | 「!」`order/list/index.wxml:61`、`order/detail/index.wxml:53`（`empty-network`） |
| `search` | 搜索/筛选入口 | 列表顶部 |
| `file-text` | 发票/单据 | 详情与发票入口 |
| `map-pin` / `phone` | 地址、联系收件人 | 订单详情 |
| `refresh` | 重试/再次购买 | 错误态与详情操作 |
| `chevron-right` | 行进箭头 | 所有 `.muted` 行尾「›」 |
| `check-circle` | 支付/提交结果 | `pages/order/result/index.wxml:31` 成功态（「✓」`register/index.wxml:55` 同形） |
| `x-circle` | 失败/取消结果 | E6 类结果页（`empty-error`） |

### 5.6 售后 MP-P15（`packages/aftersale/`）

| key | 用途 | 位置 |
| --- | --- | --- |
| `aftersale` | 售后首页空态/入口 | `pages/home/index.wxml:56`（`empty-aftersale`） |
| `upload` / `camera` / `image` | 举证材料上传、拍照、相册占位 | `pages/detail/index.wxml:111-123` 举证文件行；创建页 `.proof-image` 180rpx 槽（`pages/create/index.wxss:54-57`） |
| `ph-proof`（场景） | 已上传凭证缺失/加载失败兜底 | 180×180rpx，见 §7 |
| `clock` | 审核中/处理中 | E5 与售后进度 |
| `check-circle` | 完成/提交成功 | 详情进度 |

### 5.7 业务员 MP-P16 / P17 / P19 / P21 / P22 / P23（`packages/salesman/pages/`）

工作台首页为**列表行入口**（`home/index.wxml:82-120`，非瓷贴），建议行尾用 `chevron-right`、行首可选 40rpx `neutral/` 图标：

| key | 用途 | 位置 |
| --- | --- | --- |
| `users` | 我的客户 | `home/index.wxml:82`；空态 `home/index.wxml:38`、`assist/customers/index.wxml:53,61`、`customer/detail/index.wxml:46`（`empty-customers`） |
| `visit` | 拜访打卡 | `home/index.wxml:87`；空态 `visit/index.wxml:27,111`（`empty-visit`） |
| `chat` | 跟进记录 | `home/index.wxml:92`；`follow-up/index.wxml:27,92` 复用拜访/跟进空态 |
| `gift` / `user-plus` | 邀请客户 | `home/index.wxml:97`；空态 `invite/index.wxml:41`（`empty-invite`）；`:57` `.poster-glyph` 是海报位，见 §8 未产出项 |
| `chart` | 销售业绩 | `home/index.wxml:102`；空态 `performance/index.wxml:44`（`empty-performance`） |
| `user-switch` | 代客下单（选客户） | `home/index.wxml:107` → `assist/customers`、`assist/cart`（空车 `assist/cart/index.wxml:57` 用 `empty-cart`） |
| `coins` | 我的提成 | `home/index.wxml:112`；空态 `commission/index.wxml:78,141`（`empty-commission`）；筛选空 `:158` 用 `empty-filter` |
| `receipt` | 我的订单 | `home/index.wxml:117`；`customer/detail/index.wxml:203` 用 `empty-order` |
| `camera` | 现场拍照（仅现场） | `visit/index.wxml:78` `.photo-glyph`「拍」 |
| `map-pin` / `navigation` / `map` / `route` | 定位打卡、拜访路线 | 打卡区与未来路线 |
| `phone` / `copy` / `share` | 联系客户、复制邀请口令、分享 | 客户详情/邀请页 |
| `calendar` | 拜访/业绩日期筛选 | 筛选条 |
| `clipboard` | 跟进摘要/客户资料 | 跟进与客户详情 |
| `alert` / `refresh` | 各子页加载失败与重试 | 各页顶部「!」（如 `visit/index.wxml:4,18`） |

### 5.8 配送 MP-P24 / P25 / P28（`packages/delivery/pages/`）

| key | 用途 | 位置 |
| --- | --- | --- |
| `zap` | 抢单大厅 | 入口 `home/index.wxml:101-107`；空态「抢」`pool/index.wxml:102,109`（`empty-pool`） |
| `receipt` | 我的配送（任务列表） | 入口 `home/index.wxml:109-115`；空态「单」`tasks/index.wxml:80,88`（`empty-order`） |
| `transfer` | 转单申请 | `home/index.wxml:117-126`；转单/拒收异常页 `transfer/`、`reject/`（`empty-error`） |
| `wallet` / `coins` | 我的配送费 | 入口 `home/index.wxml:128-134`；空态「费」`fees/index.wxml:62,128,157`（建议 `wallet` 或 `empty-commission`）；筛选空 `:174` 用 `empty-filter` |
| `truck` | 配送工作台/配送中空态 | `home/index.wxml:57`、`task/detail/index.wxml:98`（`empty-delivery`） |
| `package` | 货物信息 | `task/detail/index.wxml:161` 货物图槽 `.goods-image` 96×96rpx（`detail.wxss:38-43`），缺图用 `ph-product-square` |
| `route` / `map` / `navigation` | 路线规划/地图（未来） | 当前无地图组件，`ph-map-route` 为预留位 |
| `camera` / `upload` | 签收拍照/凭证 | `sign/index.wxml`；`.proof-image` 180×180rpx（`sign.wxss:98-103`）用 `ph-proof` |
| `banknote` | 代收货款 | 首页货款卡（C-20，已落地真实资金视图） |
| `phone` | 联系收件人 | 任务详情 |
| `check-circle` | 签收完成 | 签收页 |
| `alert` / `x-circle` | 异常/拒收/转单失败 | 各错误态（`empty-network` / `empty-error`） |

### 5.9 通用操作与状态（跨页复用）

`search`、`chevron-right`、`chevron-down`、`plus`、`minus`、`trash`、`edit`、`close`、`filter`、`calendar`、`copy`、`phone`、`camera`、`map-pin`、`image`、`headset`、`refresh`、`check`、`check-circle`、`alert`、`clock`、`upload`、`share`、`more`、`banknote`、`navigation`、`x-circle`、`lock`、`shield`、`avatar`、`clipboard`、`file-text`、`bell`、`ticket`、`gift`、`wallet`、`package`、`users`、`chat`、`chart`、`coins`、`zap`、`route`、`transfer`、`map`、`bottle`、`cup`、`category`、`home`、`cart`、`user` 等均已在上表场景落位；`shield` 用于资质/协议/安全提示，`more` 用于列表「···」操作，`chevron-down` 用于下拉/筛选展开，`close` 用于弹层关闭与输入清除。

---

## 6. 空态图标（23 枚，E1–E7）

文件：`png/empty/empty-<key>@2x.png`（160）/`@3x.png`（240）；SVG `svg/empty/empty-<key>.svg`。统一 `#9AA6B8`、线性、无文字，符合《空数据态规范》「同一套尺寸结构、中性色、不新增彩色插画」。接线时把 `<view class="empty__icon empty-glyph">字</view>` 整体替换为 `<image class="empty__icon" src="..."/>`（`.empty__icon` 尺寸/颜色 Token 已在 `app.wxss`/`tokens.wxss` 定义）；行内紧凑态使用 `--empty-icon-size-inline:112rpx` 槽，可直接缩放引用同一 PNG。

| 文件 key | 图形 | 状态类型 | 替换的现有汉字点位（文件:行） |
| --- | --- | --- | --- |
| `empty-order` | 单据 receipt | E1 无数据 | 订单列表 `pages/order/list/index.wxml:85`；订单详情 `:63`；客户详情 `packages/salesman/pages/customer/detail/index.wxml:203`；配送任务 `packages/delivery/pages/tasks/index.wxml:80,88` |
| `empty-cart` | 购物车 cart | E1 | 购物车 `pages/cart/index.wxml:52`；代客购物车 `packages/salesman/pages/assist/cart/index.wxml:57` |
| `empty-coupon` | 票券 ticket | E1 | 领券中心 `pages/coupon/center/index.wxml:48,56`；我的券 `pages/coupon/list/index.wxml:50` |
| `empty-address` | 定位 map-pin | E1 | 地址列表 `pages/address/list/index.wxml:28,44` |
| `empty-message` | 铃铛 bell | E1 | 消息中心 `pages/notifications/index.wxml:56` |
| `empty-category` | 分类网格 category | E1 | 分类页无一级分类 `pages/category/index.wxml:139` |
| `empty-customers` | 客户 users | E1 | 业务员首页 `packages/salesman/pages/home/index.wxml:38`；代客客户 `assist/customers/index.wxml:53,61`；客户详情 `customer/detail/index.wxml:46`；注册页 `pages/register/index.wxml:24` |
| `empty-delivery` | 配送 truck | E1 | 配送首页 `packages/delivery/pages/home/index.wxml:57`；任务详情 `task/detail/index.wxml:98` |
| `empty-aftersale` | 售后 aftersale | E1 | 售后首页 `packages/aftersale/pages/home/index.wxml:56` |
| `empty-commission` | 提成 coins | E1 | 提成 `packages/salesman/pages/commission/index.wxml:78,141`；配送费 `packages/delivery/pages/fees/index.wxml:62,128,157`（也可用主库 `wallet`） |
| `empty-invoice` | 发票 file-text | E1 | 发票列表 `pages/invoice/list/index.wxml:75,91,194` |
| `empty-visit` | 拜访 visit | E1 | 拜访打卡 `packages/salesman/pages/visit/index.wxml:27,111`；跟进 `follow-up/index.wxml:27,92` |
| `empty-invite` | 邀请 gift | E1 | 邀请客户 `packages/salesman/pages/invite/index.wxml:41`（`:57` 海报位除外） |
| `empty-performance` | 业绩 chart | E1 | 销售业绩 `packages/salesman/pages/performance/index.wxml:44` |
| `empty-pool` | 抢单 zap | E1 | 抢单大厅 `packages/delivery/pages/pool/index.wxml:102,109` |
| `empty-search` | 搜索 search | E2 无结果 | 分类搜索无结果 `pages/category/index.wxml:70` |
| `empty-filter` | 筛选 filter | E2 筛选无结果 | 订单筛选 `order/list/index.wxml:77`；发票 `invoice/list/index.wxml:83`；提成 `commission/index.wxml:158`；配送费 `fees/index.wxml:174` |
| `empty-network` | 警示 alert（三角感叹） | E7 网络/加载失败 | 全站「!」整页与局部错误：`pages/index/index.wxml:17`、`pages/cart/index.wxml:35`、`order/list/index.wxml:61`、`checkout/index.wxml:56-82`、各分包错误页等（含「重试」CTA） |
| `empty-error` | 失败 x-circle | E6 操作/提交失败 | 提交失败、转单/拒收异常结果页（`packages/delivery/pages/transfer/`、`reject/`）；`order/result/index.wxml:31` 为成功，勿混用 |
| `empty-permission` | 权限 lock | E3 无权限 | 我的 `pages/profile/index.wxml:64`（保留现有归属说明与申请/返回出口） |
| `empty-login` | 未登录 avatar | E4 未登录 | 我的 `pages/profile/index.wxml:55`；首页 `pages/index/index.wxml:49`；注册/登录引导 `pages/register/index.wxml:16` |
| `empty-review` | 审核中 clock | E5 审核中/停用 | 注册审核 `pages/register/index.wxml:47`（「停」）；售后/资质审核中可复用 |
| `empty-image` | 图片 image | 缺图兜底 | 商品详情无主图「商」`pages/product/detail/index.wxml:34`；凭证/相册缺图（另可直接用场景图 `ph-product-square`/`ph-proof`） |

**文案纪律（图标不替代文案）**：E1 与 E2 必须保持不同主文案（如 E1「暂无订单」vs E2「没有符合条件的商品，试试调整关键词/清除筛选」）；每个空态仍按规范保留「线性图标 → 主文案（≤12 字）→ 辅助文案 → 单个主操作」三段式，本包只替换字形。

---

## 7. 占位场景素材（8 个，无文字、浅底线性静物）

文件：`png/placeholder/ph-<id>@2x.png` / `@3x.png`；SVG `svg/placeholder/ph-<id>.svg`。建议 `<image mode="aspectFill">` 填充槽位并加 `binderror` 本地兜底；占位图为不透明底，可直接替代现有 `.product-cover--empty` 的「商」字容器背景。

| id / 文件 | @2x 尺寸 | @3x 尺寸 | 实测槽位与代码证据 | 页面 / 工单 |
| --- | --- | --- | --- | --- |
| `ph-product-square` | 144×144 | 216×216 | 144×144rpx：分类 `.cat-product-cover`（`pages/category/index.wxss:165-167`）、SKU 缩略 `.sku-thumb`（`pages/product/detail/index.wxss:147-149`）、购物车/结算缩略（`--layout-thumb-size:144rpx`，`tokens.wxss:269`）；配送货物 `.goods-image` 96×96rpx（`packages/delivery/pages/task/detail/index.wxss:38-43`）可同图 aspectFill | MP-P02/P03/P04、MP-P25、B-13 |
| `ph-product-card` | **303×240** | 455×360 | 首页双列卡封面：内容宽 702rpx（`.page-plain` padding 24，`app.wxss:17-19`），双列 gap 16（`index.wxss:268-272`），卡 padding 20（`:275-280`）→ 封面盒 `(702-16)/2-40 = 303rpx` 宽、`.product-cover` 高 240rpx（`:282-284`） | MP-P01、V2-A |
| `ph-product-hero` | 702×480 | 1053×720 | 商品详情主图 `.detail-hero-image` 宽 100%、高 `--skeleton-detail-hero-height:480rpx`（`pages/product/detail/index.wxss:47-50`、`tokens.wxss:287`） | MP-P03 |
| `ph-banner-home` | 702×240 | 1053×360 | 首页 `.banner-image` 702×240rpx（`pages/index/index.wxss:191-194`）；外层 `.banner-swiper` 总高 320rpx（`:177-178`，含标题/指示区） | MP-P01、MP-M01 |
| `ph-banner-marketing` | 702×300 | 1053×450 | 营销专题首页 `.banner-image` 高 300rpx（`pages/marketing/home/index.wxss:19-22`） | MP-P09 |
| `ph-notice-header` | 702×200 | 1053×300 | **可选头图**：现网公告为纯文本弹层（`pages/index/index.wxml:268-285`，数据取 `notices`），并无图片槽；仅在运营决定增加公告头图时使用 | MP-M01 |
| `ph-map-route` | 702×240 | 1053×360 | 预留：配送路线/轨迹地图位；当前小程序未接入地图组件与 key，纯占位 | MP-P24/P25 远期 |
| `ph-proof` | 180×180 | 270×270 | 签收凭证 `.proof-image` 180×180rpx（`packages/delivery/pages/sign/index.wxss:98-103`）；售后举证 `.proof-image` 同尺寸（`packages/aftersale/pages/create/index.wxss:54-57`，举证行 `pages/detail/index.wxml:111-123`） | MP-P28、MP-P15 |

接入示例（首页商品卡，替换 `pages/index/index.wxml:247-248` 的无图分支）：

```xml
<image wx:if="{{item.cover_url}}" class="product-cover"
       src="{{item.cover_url}}" mode="aspectFill" binderror="onCoverError" />
<image wx:else class="product-cover"
       src="/assets/a-batch/placeholder/ph-product-card@3x.png" mode="aspectFill" />
```

> 真实商品图链路不变：列表 `cover_url`、详情/文件 `cover_key` 经 `resolvePublicFileImage` / `downloadPublicImage` 换链；**禁止裸绑 `file_id`**（既有测试纪律，差距清单 L65/L261）。

---

## 8. 本包未产出 / 待运营 / 待确认项（不得用占位冒充实景）

1. **真实商品主图与详情图（P0 运营数据）**：差距清单要求 ≥20 个 SKU 主图（方形 ≥800×800px，JPG/WebP，单图建议 <200KB，浅底统一）与每 SKU 0–N 张详情图（宽 ≥750px）。本包仅提供 3 个比例的默认封面，不能替代实拍/精修图；上线前由运营按 SKU 经后台上传。
2. **首页真实 Banner（1–3 张）与公告文案（至少 1 条）**：属 **MP-M01** 运营配置（`/home-layout` banner、`notices` 公告，代码已接通而运营位为空，见差距清单 L41）。`ph-banner-home`/`ph-notice-header` 仅为空位兜底，不含任何促销文案；正式活动视觉由运营/设计产出。
3. **一级类目彩色/实拍图标**：设计稿仅示意酒水/饮品，本包给 `cat-bottle`、`cat-cup`、`cat-category` 三枚线性统一临时版（正常 `#5E6C85`、选中 `#2463EB`）。正式类目图标建议彩色或实拍、方形透明 PNG，由运营经类目 `icon_path`/`icon_url` 下发（`pages/category/index.wxml:25` 已支持 `<image>`，无图才回退 `item.glyph` 文本）。
4. **品牌/店铺 Logo**：资料中无品牌源文件，本包未臆造；B 批工单 `:49` 将店铺 logo 列入 A 批图片管线，需品牌方提供矢量/高清源后补做。
5. **邀请海报与微信太阳码**：业务员邀请页 `.poster-glyph`（`packages/salesman/pages/invite/index.wxml:57`）的成品海报 + 小程序码属 **N-03 / B-11** 后续批次，不在本素材包；`empty-invite`/`gift` 仅替换空态与入口字形。
6. **配送真实地图/轨迹素材**：`ph-map-route` 为概念占位；落地需接入地图组件与合规 key（远期）。
7. **真实头像**：客户/业务员/客服头像统一以 `avatar` 线性图标兜底，不生成仿真人像。
8. **营销专题正式视觉**：`ph-banner-marketing` 为通用缺省；具体活动 KV 待运营专题配置（MP-P09/N-02）。
9. **骨架屏素材**：现有骨架屏（300ms/800ms/8s 时序与 shimmer）已符合规范，本包不含骨架图，也无需替换。

---

## 9. 开发引用与打包建议

1. **路径隔离**：小程序运行时不能引用 `/home/trae/handoff/...`。接线时由开发把所需 `png/` 子树复制进仓库，建议 `miniprogram/assets/a-batch/`（本任务按要求**未改动仓库、未复制进仓库、未提交**）；`svg/` 仅作设计源与后续 SVG 组件化备用，原则上不进小程序运行包。
2. **按需取密度**：`<image>` 无 `srcset`，可直接引用 @3x 获得最佳清晰度（图标 @3x 单文件仅数 KB）；对包体敏感时 TabBar 与核心页保留 @3x、低频分包可只带 @2x，或把素材放 CDN 经换链加载（注意 `downloadFile` 合法域名与无 token 短路纪律）。
3. **主包体积**：整包 PNG 约 1.6 MB，而小程序主包上限 2 MB。建议：
   - TabBar + 首页/分类/购物车/我的核心图标与 `ph-product-*`、`ph-banner-home` 放主包；
   - 业务员、配送、售后分包专用图标（`briefcase/user-switch/users/visit/chat/gift/chart/coins/zap/transfer/banknote/route/map` 及对应空态、`ph-proof`、`ph-map-route`）放入各分包自己的 `assets/` 或走 CDN；
   - 用微信开发者工具「代码依赖分析」复核主包/分包体积后再定最终目录。
4. **换色不要用 CSS 滤镜**：选中/未选中请切换 `brand`/中性或 TabBar 两套文件；禁用态优先用 TabBar normal 的 `#9AA6B8` 或整体 `opacity`，不要在 WXSS 里硬编码 hex（项目纪律：颜色只允许消费 `tokens.wxss`）。
5. **热区与布局**：图片只替换字形节点，不改变既有 `bindtap`、`wx:if`、角标与埋点；入口热区保持 ≥88rpx；替换后检查 `.entry-icon`（80rpx 盒）、`.shortcut-glyph`（72rpx 盒）、`.cat-tab-icon`（64rpx 盒）内图片居中与基线。
6. **TabBar 专项**：保留自定义 TabBar 架构时按 §4 注入两套本地 PNG，并在真机核对选中态切换、购物车角标 `:11` 位置与安全区；若改原生 `tabBar`，必须本地 PNG（81×81 可直接用），且角标改用 `wx.setTabBarBadge`。
7. **CSV 用法**：`file-list.csv` 可作为接线 checklist 与批量复制/上传 CDN 的清单（含每个文件的实际像素与色值）。

---

## 10. 质检记录与未验证项

**已完成的质检**：

- 326 个 PNG 全部由同一脚本确定性导出，逐文件扫描：尺寸与 `file-list.csv` 完全一致；全部为 RGBA；透明图标组（tabbar/brand/neutral/empty/category）无空白图、alpha 包围盒距画布边缘 ≥1px（修正了 `headset` 底端 0.5px 贴边与 `ph-product-card` 宽度口径后复扫 0 issue）。
- 占位场景为不透明底，8 张尺寸与页面 rpx 槽位逐一核对（含首页商品卡由 323 修正为实测 **303×240rpx**，@3x 455×360）。
- 已进行多轮 PIL 联系表人工目检：TabBar 四组语义清晰、61 图标风格统一（48 网格、3 描边、圆头圆角）、23 空态与 E1–E7 映射正确、占位场景无文字且器物构图居中安全区。
- 色值全部取自 `styles/tokens.wxss` 并经 grep 复核（L16/56-58/61/69/71/79-80/86 与空态 Token L294-297）。

**未验证（沙箱无微信开发者工具/真机）**：

1. 微信开发者工具编译、`<image>` 实际渲染与各基础库版本兼容性；
2. 真机下自定义 TabBar 81×81 显示尺寸、角标位置、MP-M19 记录的约 12rpx 缝隙与底部安全区；
3. 真机 DPR 下 @2x/@3x 取舍与主包/分包体积、CDN 域名与 `GET /files/{id}` 出图联调（差距清单 V9、L355）；
4. 暗色模式：项目当前无暗色 Token，本包未输出暗色版本；
5. B 批合并后行号/结构可能漂移，接线以 class 与 WXML 结构为准。

**可复现构建**（构建脚本在沙箱临时目录，非交付物）：`/tmp/a-build/icons.mjs`（图标/空态/分类/TabBar 几何）、`scenes.mjs`（8 个占位场景）、`render-resvg.mjs`（`node render-resvg.mjs`，依赖 `@resvg/resvg-js`，输出到 `/home/trae/handoff/A批素材/` 并写 `asset-records.json`）；`file-list.csv` 由实际 PNG 复扫生成。

---

## 11. 交接备注

- 本任务严格限定为备料：未修改 `/workspace/FuJiaBio_distributor_Mall_261117-ry3gi7s9` 仓库任何文件，未执行 git add/commit，未部署、未重启服务。
- 交付物主目录：`/home/trae/handoff/A批素材/`；按团队要求另复制一份到 workspace 内 `A批素材-交付包/`（仅新增未跟踪文件）并打包 zip，便于直接预览/下载。
- 接线工单归属：图标与占位素材接入属 **V2-A（观感止血）**；购物车封面数据接线为 **B-13 前端段**（可与本包 `ph-product-square`/`image` 占位同批）；TabBar 汉字临时方案 **MP-M19** 在图标接入后可关闭；运营素材（商品图/banner/公告/类目图/logo）是独立运营前置项，不阻塞图标接线。
