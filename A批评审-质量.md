# A 批评审报告（工程质量）——素材落位 / TabBar / 图标空态占位 / 购物车封面 / 专题 foot

- **评审对象**：分支 `feat/v2a-obs-shizhi`，提交 `5b1ef96fe300d041b60c00552f87c13bda84786d`（单提交，父 `588cdcc` = `origin/main` 合并基）
- **评审范围**：素材落位、TabBar、图标/空态/占位、购物车封面（B-13 前端段）、专题卡 foot（P-V2B2-10）
- **改动口径**：`origin/main...5b1ef96` 共 248 文件（177 PNG 新增、40 WXML、22 WXSS、7 TS、1 JSON、1 测试文件），**全部位于 `miniprogram/`**；无 `crates/`、`contracts/`、`migrations/`、`admin/` 改动
- **CI**：run `52004112052`（委托方口径全绿；沙箱 `gh` 未登录，未能独立核验 run 元数据——见「未验证项」）
- **评审方式**：只读。在 `/tmp` 解包副本上执行全量测试、类型检查与 6 组变异验证，被审工作区与分支零改动
- **行号口径**：下文 `文件:行号` 均对应提交 `5b1ef96` 的文件内容

---

## 一、结论：**需返工（仅文档登记，代码本体通过、无代码级阻断）**

| 维度 | 结论 | 依据 |
| --- | --- | --- |
| assets 引用存在性 | 通过 | 95 条本地素材引用（含分类模板 6 文件）全部可解析，0 死引用 |
| 无 SVG 进运行时 | 通过 | 运行时 0 个 `.svg` 文件、0 处 `.svg` 引用；设计源 SVG 未入库 |
| 主包/分包体积 vs 2MB | 通过 | 主包 0.91MB（不含 tests）/ 1.41MB（含 tests）；最大分包 254KB；全包 1.97MB |
| 购物车 cover_key 接线 | 通过 | 主包+代客均经 `resolvePublicFileImage`/`downloadPublicImage`，无裸绑，游客零请求 |
| TabBar 角标/图标/81×81 | 通过 | 角标节点保留，`app.json` 8 图标同步，8 张 PNG 实测均 81×81 |
| 51 个页面改动质量 | 通过（口径差异见建议 4） | 无死引用、无漏改 glyph 节点、占位语义正确、变更 wxss 无样式孤儿、分包路径方向正确 |
| 测试有效性（268 + 11） | 通过 | 268/268 全绿；6 组变异全部被测试捕获 |
| 无后端/契约改动 | 通过 | 248 文件全在 `miniprogram/` |
| **P-V2A-1~5 登记** | **不通过（阻断 1）** | 仓库（含全部分支历史）与共享资料均未检索到任何 `P-V2A` 登记 |
| **P-V2B2-10 状态回填** | **不通过（阻断 2）** | 已修但 `搁置决策.md:305` 登记仍为「本批不改，归 A 批修」，状态失真 |

代码与测试本体质量良好，返工仅需文档登记回填（1–2 处），**不需要改动任何 `miniprogram/` 代码**。登记回填完成即可转为「通过」。

---

## 二、阻断项（合入前必须处理）

### B1. `P-V2A-1~5` 登记缺失，验收项落空

- **预期**：按本项目问题登记惯例（如 `docs/walkthrough/搁置决策.md` 的 `P-V2B2-x` 表），A 批开发过程问题应以 `P-V2A-1`–`P-V2A-5` 编号登记，可核对准确性。
- **实际**：以下范围**均无任何 `P-V2A` 命中**：
  - 提交 `5b1ef96` 本身及其全部 248 个文件；
  - `docs/walkthrough/搁置决策.md`、`执行批次.md`、`小程序功能清单.md`（提交未回填任何 docs，`git diff --name-only` 中 `docs/` 计数为 0）；
  - 仓库全部分支历史（`git log --all -S "P-V2A"` 无命中）；
  - 共享资料 `/data/user/resources/*.md`、`/home/trae/handoff/`（含 `小程序差距清单v2.md`、`B批工单.md`、`A批素材/manifest.md`）。
- **影响**：无法核对「P-V2A-1~5 登记准确性」这一验收条件；问题登记链断裂，后续复评/终审缺少锚点。
- **建议处置**：二选一——① 在 `docs/walkthrough/搁置决策.md` 补登 `P-V2A-1~5`（含状态与处置，参照 `P-V2B2-x` 表格式）；② 若登记在外部工单系统，提供来源位置供核对。
- **验证方法**：补登后全文检索 `P-V2A` 可命中 5 条编号，且每条含「议题/状态/当前实现/待确认点」四列。

### B2. `P-V2B2-10` 已修复但登记未回填，状态失真

- **位置**：`docs/walkthrough/搁置决策.md:305`——登记仍写「已登记（不阻塞）；父提交遗留，A 批修 | **现状保留，本批不改**……归 A 批（观感止血）统一修复」。
- **实际**：本提交已按登记完成修复（`pages/marketing/page/index.wxss:66-95`：`.product-name` 固定双行、`.product-spec` 恒占位、`.product-foot` `margin-top: auto` 吸底；`pages/marketing/page/index.wxml:94` 规格行去掉 `wx:if`），并有测试锁定（`miniprogram/tests/v2aAssetsIcons.test.mjs:525-553`）。
- **影响**：登记与实现相反，读者会误判该项未修；违反本项目「登记与实现同步」的可追溯纪律。
- **建议处置**：将 `搁置决策.md:305` 状态更新为「已修复（`5b1ef96`）」，注明对齐基线为常购卡（`pages/frequent/index.wxss:86-89`）。
- **验证方法**：登记行状态与 `git log` 修复提交互指一致。

---

## 三、建议项（不阻断，单列待办）

1. **glyph 命名残留与字体属性孤儿（4 处）**：图标容器已换 `<image>`，但类名与字体属性未清——
   - `pages/category/index.wxss:278-290` `.cat-cart-glyph`（残留 `color`、`font-size`，容器内已是 `<image>`，`pages/category/index.wxml:159`）；
   - `pages/profile/index.wxss:104-115` `.shortcut-glyph`（同样残留 `color`、`font-size`）；
   - `pages/marketing/page/index.wxss:167-177` `.placeholder__icon`（残留 `font-size: 48rpx`、`font-weight`、`color`）；
   - `packages/salesman/pages/visit/index.wxss:74` `.photo-glyph`、`packages/salesman/pages/invite/index.wxss:13` `.poster-glyph` 仅命名残留（无字体属性孤儿）。
   影响：零功能影响（`<image>` 不消费字体属性），属可维护性；建议后续统一更名为 `*-icon` 并删除字体属性。测试仅断言 `empty-glyph`/`tab-glyph` 清除（`tests/v2aAssetsIcons.test.mjs:356`），未覆盖这批命名，故不构成漏改拦截。
2. **50 个未引用素材**：`assets/icons/neutral/` 等预留图标库约 50 个 PNG 全库无引用（如 `assets/icons/neutral/lock@3x.png`、`packages/delivery/assets/icons/neutral/banknote@3x.png` 等）。属「线性图标库」整包交付的设计意图，但占用主包体积（主包素材实测 288KB，距 400KB 预算尚有余量）；若后续不再接线可裁剪。
3. **`project.config.json` 无 `packOptions.ignore`（非本批引入，既有风险）**：`miniprogramRoot: "./"` 下的 `tests/`（512KB）会随包上传（主包含 tests 1.41MB，仍在 2MB 内）；本地安装的 `node_modules/`（24.8MB）若被工具打入将远超 2MB 限制。建议补 `"packOptions": {"ignore": ["tests/**", "node_modules/**"]}` 并在 CI 加上传包体积断言。注意 `tests/v2aAssetsIcons.test.mjs:288` 的体积断言已按「不含 tests/node_modules」口径计算，与真实上传口径不一致，建议对齐。
4. **「51 个页面」口径差异**：实测变更页面为 **39 个页面目录 / 63 个页面级文件**（39 `.wxml` + 20 `.wxss` + 4 `.ts`，另有 `custom-tab-bar/`、`app.json`、`app.wxss`、`utils/` 3 文件）。与工单「51 个页面改动」不一致（差异源于计数口径：按目录 39、按文件 63），建议工单/登记统一按目录数或文件数择一表述。
5. **字符串包含型断言偏脆（轻微）**：`tests/v2aAssetsIcons.test.mjs:481-485` 用 `tsSource.includes('resolvePublicFileImage(row.cover_key, downloadPublicImage, authenticated)')` 等整句匹配锁定实现写法，合法重构（改参数顺序/换行）会误报。行为断言（`:488-521` 游客零请求、`:440-486` 登录态换链）已独立覆盖，风险有限。

---

## 四、逐项核查证据

### 1. assets 落位 / SVG / 体积

- **引用存在性**：全库扫描 `*.wxml/*.wxss/*.ts/*.json/*.wxs` 共 95 条 `assets/…png` 引用，全部可解析；动态模板 `pages/category/index.ts:66-67` `cat-${key}-{normal,active}@3x.png` 的取值域 `{bottle, cup, category}`（`pages/category/index.ts:47-52`）与实存 6 文件一一对应。
- **SVG**：`assets/` 四棵树共 177 个文件全为 PNG，运行时代码零 `.svg` 引用；设计源 SVG 保留在交付包 `/home/trae/handoff/A批素材/svg/`，未入库——符合「SVG 不入运行时」。
- **体积实测**（字节）：

| 包 | 大小 | 2MB 限制 |
| --- | --- | --- |
| 主包（不含 tests/node_modules/分包） | 953,690 B ≈ 0.91MB | 余量 1.09MB |
| 主包 + tests（真实上传口径） | 1,477,936 B ≈ 1.41MB | 余量 0.59MB |
| packages/salesman | 232,334 B ≈ 227KB | 通过 |
| packages/delivery | 260,426 B ≈ 254KB | 通过 |
| packages/aftersale | 93,615 B ≈ 91KB | 通过 |
| 全包合计（不含 node_modules） | ≈ 1.97MB | 通过 |

- **分包路径方向**：主包（`pages/`、`utils/`、`custom-tab-bar/`、`app.json`）零 `packages/…assets` 引用；分包引用主包 `/assets/…`（主包常驻，合法）；salesman/delivery/aftersale 三包互不引用对方素材。素材落位与「分包专用图标随分包放置」一致（`tests:262-295` 另有反向断言：`users/visit/chat/chart/zap/transfer/banknote` 等不得进主包）。

### 2. 购物车 cover_key（B-13 前端段）

- 类型：`utils/api.ts:199` `CartItem.cover_key: string | null`（`utils/api.ts:484` 另一处为既有商品类型同名字段）；`utils/cart.ts:18-20,53-54` `CartRowView` 补 `cover_key` 透传 + `cover_url: ''` 默认值，纯函数不发请求。
- 主包购物车：`pages/cart/index.ts:241-253` `hydrateCovers` 经 `resolvePublicFileImage(row.cover_key, downloadPublicImage, authenticated)`，`authenticated = hasToken()`；命中缓存（同 `cover_key` 且已换链）不重复下载（`:243-250`）；勾选/取消勾选保留已换链封面（`:305-310`）。
- 代客购物车：`packages/salesman/pages/assist/cart/index.ts:152-164` 同构实现；`applyCart` 全部改为 async 且调用点均 await（`:204`；主包 `pages/cart/index.ts:185,349,608`）。
- 渲染不裸绑：`pages/cart/index.wxml:76-77` 与 `packages/salesman/pages/assist/cart/index.wxml:73-74` 均为 `wx:if="{{item.cover_url}}"` 换链路径 / `wx:else` `ph-product-square@3x.png` 占位；全库 WXML 无 `cover_key`/`file_id` 图片绑定（`file_id` 仅作 `wx:key`/`data-id`，如 `packages/aftersale/pages/detail/index.wxml:116-117`）。
- 游客零请求：`utils/catalog.ts:150-163` `resolvePublicFileImage` 在 `authenticated=false` 时直接返回空串、不触达 loader（`:155`），失败/非法 id 同样降级空串走占位。
- 换链语义核对：`cover_key` 为公开 file_id 字符串，经 `GET /files/{id}`（挂 `AuthedSession`）换本地临时路径——与 `docs/walkthrough/执行批次.md:310` 纪律一致，未把 file_id 直接当图片地址。

### 3. TabBar

- 角标保留：`custom-tab-bar/index.wxml:15` `<view class="tab-badge num" wx:if="{{index === 2 && cartCount > 0}}">`（仅购物车项且 >0 显示，99+ 封顶）。
- glyph 换图：`custom-tab-bar/index.wxml:9-13` `<image class="tab-icon" src="{{index === selected ? item.iconActive : item.iconNormal}}">`；`utils/tabbar.ts:8-30` 四组 `iconNormal/iconActive`，`glyph` 字段已删；`custom-tab-bar/index.wxss:31-35` `.tab-icon` 替换 `.tab-glyph`（含 `--active` 块）。
- `app.json` 同步：`app.json:29-48` 四项 `iconPath`/`selectedIconPath` 均指向 `assets/tabbar/…`，文件实存。
- 81×81 一致性：8 张 PNG 逐个读取 PNG IHDR 均为 81×81（1,307–1,854 B），与 manifest「微信自定义/原生 TabBar 推荐尺寸」一致；无硬编码色值（测试 `tests:336` 断言）。

### 4. 51 个页面改动质量（实测 39 目录 / 63 文件）

- **死引用**：0。WXML/TS 中本地素材引用全部可解析；变更 WXML 的类名均在 `app.wxss`/`styles/tokens.wxss`（经 `app.wxss:1` `@import`）或同页 `.wxss` 有定义，无悬空 class。
- **漏改 glyph**：0 个汉字字形节点残留（全库单字符图标节点扫描仅剩 `pages/order/list/index.wxml:18`「至」、`packages/delivery/pages/task/detail/index.wxml:174,181`「取/送」——均为语义文字而非图标占位，合理）；`empty-glyph`/`tab-glyph` 类名与其 `.wxss` 样式全部清除。残留仅命名层面（建议 1）。
- **占位语义**：逐处核对无误用——商品方图 `ph-product-square`（购物车缩略/分类/详情 SKU/专题卡/配送货物）、双列卡 `ph-product-card`（首页热销、常购）、详情主图 `ph-product-hero`、banner `ph-banner-home`/`ph-banner-marketing`、公告头图 `ph-notice-header`、地图 `ph-map-route`、凭证 `ph-proof`（`packages/delivery/pages/sign/index.wxml:86`、`packages/aftersale/pages/create/index.wxml:112` 用各自分包副本）；空态图标按语义分配（E6/断网→`empty-network`、空车→`empty-cart`、游客→`empty-login` 等）；占位均为无文字图形，未伪造运营内容。
- **样式孤儿**：变更 22 个 `.wxss` 中定义但全库无引用的选择器 = 0（`frequent-cover--empty`、`product-cover--empty` 等旧块已随 WXML 同步删除）。
- **分包路径**：见上文「分包路径方向」，主包不引分包素材、分包互不引用、分包引主包合法。

### 5. 测试与变异验证

- **总量核对**：`npm test` = **268 通过 / 0 失败**。构成：`origin/main` 基线 257 条 + 本批新增 `tests/v2aAssetsIcons.test.mjs` 11 条 = 268，即「268 条」为含新增的总数（若工单口径为 268 既有 + 11 新增 = 279，则与实测不符；新增 11 条属实，逐条列出：素材存在性/主包分包落位/引用可解析/TabBar/无汉字 glyph/占位落位/cover_key 透传/无 token 短路/登录态换链禁裸绑/游客零请求/P-V2B2-10 foot 对齐）。`npm run typecheck` 通过。
- 基线（`origin/main`）另取全仓解包复跑可全绿；初跑 3 条失败（`salesmanCommission`、`tokens`）为解包缺 `docs/`、`admin/` 的环境差异，非真实缺陷。
- **变异验证**（在 `/tmp` 副本逐项注入、复跑、还原；还原后 268 全绿）：

| # | 变异 | 被捕获（失败用例） | 判定 |
| --- | --- | --- | --- |
| M1 | 删 `assets/empty/empty-cart@3x.png` | 3 条：素材存在性、引用可解析、空态图片断言 | 有效 |
| M2 | 购物车裸绑 `cover_key`（去掉 `cover_url` 换链分支） | 1 条：「登录态按 cover_key 换链…禁止裸绑」 | 有效 |
| M3 | 删 `utils/catalog.ts:155` 无 token 短路 | 7 条：含「游客态封面零图片请求」「无 token 短路」及 MP-B1 既有游客零请求回归 | 有效（游客纪律有双重防线） |
| M4 | 删 `custom-tab-bar` 角标节点 | 1 条：「角标节点保留」 | 有效 |
| M5a | `pages/marketing/page/index.wxss` foot 去 `margin-top: auto` | 1 条：P-V2B2-10 foot 对齐 | 有效 |
| M5b | 专题卡规格行恢复 `wx:if` 显隐 | 1 条：同上（规格恒占位断言） | 有效 |

结论：新增 11 条非装饰性用例，五个重点风险（素材丢失、裸绑、游客请求、角标丢失、foot 不复位）均有断言拦截。

### 6. 无后端/契约改动 & P-V2A-1~5

- `git diff --name-only origin/main...5b1ef96` 全部 248 文件在 `miniprogram/` 下，`crates/`、`contracts/`、`migrations/`、`deploy/`、`admin/` 零改动——「无后端/契约改动」成立。
- `P-V2A-1~5`：见阻断 B1。

---

## 五、未验证项（如实留账）

1. **CI run `52004112052` 元数据**：沙箱 `gh` 未配置 `GH_TOKEN`，未能独立核验该 run 的 commit/结论；本地复跑（268 测试 + typecheck）与「全绿」口径一致。
2. **真机/开发者工具**：TabBar PNG 实际渲染效果、`<image>` 临时路径缓存与过期行为、分包素材按需下载、安全区——沙箱无微信开发者工具与真机，沿用既有 MP-B6 真机复核清单。
3. **真实上传包体积**：本地按目录口径估算（上表），未用 `miniprogram-ci` 实际打包；`node_modules` 是否被工具打包需实测确认（建议 3）。
4. **`P-V2A-1~5` 若存在于外部工单系统**：超出本次可检索范围，需委托方提供来源后补核。

---

## 六、复评要点（供下次聚焦差异）

- 只需复核 `docs/walkthrough/搁置决策.md`（或指定登记载体）的 `P-V2A-1~5` 补登与 `P-V2B2-10:305` 状态回填两处 diff；
- 代码零改动预期；若复评发现 `miniprogram/` 有新改动，需重跑 `npm test`（基线 268）并抽查 M2/M3 变异等价断言仍有效。
