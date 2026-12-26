# B2 前端 IA 评审（工程质量）— V2-B-04 IA 收敛 + V2-B-07 订单卡口径

> 评审人：Engineering Quality（工程质量）｜评审方式：只读（不改被审代码；验证用临时工作树置于 /tmp，完成后清理）
> 所有文件行号均基于**候选提交 `80a1391b7df8ed5f94f695b3d865899e72b3258d`**；基线 `main@a7a73806b8001ef491af8071bfb2ff3559ce6182`（merge-base 与 main HEAD 同一提交）。

## 1. 评审版本与范围

| 项 | 值 |
| --- | --- |
| 分支 | `feat/v2b-b04-ia-b07-order-summary` |
| 候选提交 | `80a1391`（单提交，父提交即基线 `a7a7380`） |
| CI | `51977725486` 全绿（**由任务输入提供，沙箱未独立核验**，见第 9 节） |
| 变更文件 | 10 个：`docs/walkthrough/{小程序功能清单,执行批次,搁置决策}.md`、`miniprogram/pages/{index/index.{ts,wxml},profile/index.{ts,wxml},order/list/index.ts}`、`miniprogram/tests/{aftersalePages.test.mjs,v2b2IaOrderSummary.test.mjs}` |
| 声明范围 | 仅 `miniprogram/` 与文档回填；不改 `crates/`/`contracts/`/`admin/`，不接 V2-B-05/06 新页，不碰 A 批图标素材（`docs/walkthrough/执行批次.md:412`） |
| 复核手段 | 固定 SHA 双工作树取证；`npm run typecheck && npm test` 复跑；7 组变异验证（施加→跑测→还原） |

## 2. 结论

**通过**（无阻断项，不需返工）。

需求完整性、业务正确性、数据一致性与回归覆盖均成立：IA 收敛与 D7 一致、D5=A 订单卡口径守住（渲染零改动）、四身份/游客 E4/未审核客户态无回归、路由无死链且 Tab 全部 `switchTab`、被移除入口处理器清理干净、新增 6 条测试经 7 组变异验证可拦住「入口回退 / 死链 / Tab 用 navigateTo / 订单卡展开 / 显隐回归 / toRow 读明细」六类回归、未越界、文档回写与实测一致。
遗留 5 项均为建议/待办级（第 4 节），其中 **P-V2B2-1~3 编号冲突建议在合并前整理**（第 5 节），不构成代码阻断。

## 3. 阻断项

**无。** 核心错误、数据风险、验收不符三类均未发现。

## 4. 建议与待办（一次汇总、已去重，按严重度排列）

### S1（建议·合并前整理）P-V2B2-1~3 编号与 B2 后端质量评审冲突
- 位置：[搁置决策.md](docs/walkthrough/搁置决策.md)（候选版本 `:287-289`，新增「## 6. 待产品确认（V2-B2 登记）」）、`执行批次.md:421`、`小程序功能清单.md:61`。
- 预期：待产品确认项编号全局唯一、可被产品/评审唯一引用。
- 实际：本分支登记 `P-V2B2-1`（去分类选购保留）/`P-V2B2-2`（优惠券/领券中心单入口路由）/`P-V2B2-3`（未审核客户活动/消息入口可见性）；据任务输入，B2 后端质量评审已用同编号 `P-V2B2-1~3`（常购窗口/价格/时效）。仓库内当前只有一套 P-V2B2（无同文件直接冲突），但两套同号不同题，任一产物回写合并后「P-V2B2-x」指代歧义。
- 影响：产品决策回写错位、跨评审引用歧义；不影响代码与验收。
- 建议：见第 5 节（推荐续号 + 归属标注，三处一次改齐）。
- 验证方法：改号后全仓 `grep -n 'P-V2B2'` 应只剩一套编号、且与后端评审产物对照无重复。

### S2（建议·本提交引入）`aftersalePages.test.mjs` 遗留未使用常量 `INDEX_PAGE`
- 位置：`miniprogram/tests/aftersalePages.test.mjs:391`。
- 预期：被移除入口相关标识随用例改造同步清理。
- 实际：本提交把两个用例（`:1023`、`:1070`）由 `INDEX_PAGE` 改为 `PROFILE_PAGE` 后，`INDEX_PAGE` 在文件内零引用（基线 `a7a7380` 时有 2 处引用）。
- 复现：`grep -n 'INDEX_PAGE' miniprogram/tests/aftersalePages.test.mjs` 仅剩定义行。
- 影响：死代码，误导后续读者以为首页仍被该套件引用；无功能影响。
- 建议：删除该常量，或改名为明确语义（如保留用于首页反向断言时继续使用）。
- 验证方法：删除后 `npm test` 243 条仍全绿。

### S3（建议）新增测试的覆盖缺口：Tab 语义未全量断言、路由未做静态全量扫描
- 位置：`miniprogram/tests/v2b2IaOrderSummary.test.mjs:319-369`（「V2-B-04 路由」用例）、`miniprogram/pages/profile/index.ts:254-256`（`goLogin` → `wx.switchTab('/pages/index/index')`）。
- 预期：所有 Tab 页跳转的 `switchTab` 语义与所有跳转 URL 的注册状态都有回归护栏。
- 实际：路由用例只对显式调用的 11 个处理器做断言；`goLogin`（Tab 语义）与 `index.ts` 内 `goCart/goProfile/goRegister` 未被新用例覆盖；若把 `goLogin` 改成 `navigateTo`（对 Tab 页会运行期报错），`v2b2IaOrderSummary.test.mjs` 不会失败（变异 M3 证明现有断言能拦 `goCategory`，但拦不住 `goLogin`）。
- 影响：同类回归存在漏网窗口；本次变更本身的跳转均已正确，非现缺陷。
- 建议：(a) 对两页 TS 中所有 `wx.navigateTo/wx.switchTab` URL 做静态扫描断言（注册表 + Tab 集合二分）；(b) 补 `goLogin`/`goCart` 的 `switchTab` 断言。
- 验证方法：实施后重跑 M3 类变异（逐个把 Tab 跳转改 `navigateTo`）应全数被拦。

### S4（待办·范围外既有）`index.ts` 三个处理器无 UI 绑定（死代码）
- 位置：`miniprogram/pages/index/index.ts:429-431`（`goCart`）、`:449-451`（`goProfile`）、`:453-455`（`goRegister`）。
- 预期：页面处理器与 `index.wxml` 绑定一一对应。
- 实际：三个处理器在 `index.wxml` 无任何绑定；`goCart` 仅被 `tests/mpB1CustomerFlow.test.mjs:1921`、`tests/devMock.test.mjs:237` 调用，`goProfile`/`goRegister` 全仓无调用。**早于本提交存在**（基线 `a7a7380` 同样如此，非本提交引入，属 IA 收敛顺手清理项）。
- 影响：死代码 + 测试在验证无入口的路径，掩盖「入口已移除」事实。
- 建议：随 IA 收敛一并删除三处理器及对应测试调用（`goCart` 测试改断言「无购物车快捷入口」或删除）；如计划恢复底部购物车入口则登记待办。
- 验证方法：删除后 `npm run typecheck && npm test` 全绿；`grep -rn 'goCart\|goProfile\|goRegister' miniprogram/pages/index/` 无残留。

### S5（待办·文档措辞）「V2-B-05 未冻结」表述易与后端已合并事实混淆
- 位置：`docs/walkthrough/执行批次.md:414`（「常购清单维持既有 Toast（V2-B-05 未冻结）」）、`小程序功能清单.md:187`（「常购清单维持 Toast（N-01 / V2-B-05 未冻结）」）。
- 预期：措辞能区分「V2-B-05 后端聚合端点已合并（`e80ffe9`）」与「前端常购清单真实页（N-01 / MP-B5）未交付」。
- 实际：只写「V2-B-05 未冻结」，读者易理解为 V2-B-05 整体未定/未交付，与仓库事实（V2-B-05/06 后端已合并且已经过后端质量评审）不一致。
- 影响：排期/口径误读，无代码影响。
- 建议：改为「前端常购清单真实页（N-01 / MP-B5）未交付，维持 Toast；后端聚合端点已具备」。
- 验证方法：改后与 `执行批次.md` 的 V2-B-05/06 登记、`git log e80ffe9` 对照无矛盾。

## 5. P-V2B2 编号冲突评估与整理建议

**事实核查**：仓库内仅 `搁置决策.md:287-289` 一套 P-V2B2 登记（前端 IA 三题），`执行批次.md:421`、`小程序功能清单.md:61` 为其引用；对侧 B2 后端质量评审的 `P-V2B2-1~3`（常购窗口/价格/时效）**不在本沙箱**，其编号原文依据任务输入，本次未独立核验。冲突性质为**跨产物同号不同题**，一旦任一侧回写/合并即产生引用歧义；代码与验收不受影响，故定级 S1（建议·合并前整理）而非阻断。

**整理建议（推荐 A，一次提交改齐三处）**：
- **A（推荐）先到先得续号**：保留后端评审已用的 `P-V2B2-1~3`，本分支三条改为 `P-V2B2-4~6`，并在 `搁置决策.md` 表格加「归属」列（或编号后注明工作包，如 `P-V2B2-4（V2-B-04/07 前端）`）；同步更新 `执行批次.md:421` 与 `小程序功能清单.md:61` 的引用。本分支停在合并前，改动成本最低。
- **B（备选）按工作流加后缀**：前端 `P-V2B2F-1~3`、后端 `P-V2B2B-1~3`（或按需求号 `P-V2B04/07-x`、`P-V2B05/06-x`）；适合两流各自持续登记待确认项的场景，需同样三处同步。
- **不建议**：仅把其中一方并入对方顺延而不加归属标注——主题不同仍会混淆。

**流程**：编号归属属跨评审协调口径，按职责应**报 LEO 确认归属后执行**；若后端侧已对外引用 1~3，则后端不动、前端改号。改号后全仓 `grep P-V2B2` 复核唯一性。

## 6. 重点核查清单（任务关注点逐项）

| # | 关注点 | 结论 | 证据（行号基于 80a1391） |
| --- | --- | --- | --- |
| 1 | 路由无死链 | ✅ 成立 | 变更两页全部跳转目标已注册于 `app.json`（pages + subPackages，含 `packages/{salesman,delivery,aftersale}`）；动态目标（Banner `link.path`、订单详情 `?status=`）属既有逻辑且目标合法；变异 M2（改 `/pages/notifications-old/index`）被拦 |
| 2 | Tab 跳转用 `switchTab` | ✅ 成立 | Tab 集合 = index/category/cart/profile（`app.json` tabBar）；`index.ts:426/430/450`、`profile/index.ts:255/421` 全部 `switchTab`，普通页一律 `navigateTo`；`onLogout` 用 `reLaunch` 到 Tab 页合法；变异 M3/M3b（改 `navigateTo`）被拦 |
| 3 | 被移除入口处理器清理 | ✅ 成立 | `index.ts` 已删 `goMarketing/goNotifications/goCoupons/goAfterSales`，新增归属 `profile/index.ts:283-289` 并绑定 `profile/index.wxml:149-154`；反向断言见 `v2b2IaOrderSummary.test.mjs:251-256`（静态）与 `:339-342`（运行时 `undefined`）、`aftersalePages.test.mjs:1032-1036`。遗留仅 S2/S4 |
| 4 | 未使用代码 | ⚠️ 两处 | S2（`aftersalePages.test.mjs:391` `INDEX_PAGE`，本提交引入）、S4（`index.ts:429-455` 三处理器，既有）。另 `index.ts` `noticeRequestId` 仅写不渲染，早于本提交存在，未单列 |
| 5 | 四身份显隐 | ✅ 成立 | `index.ts:307-309/366-368`：`isSalesman`=salesperson、`canAssist`=salesperson\|staff、`isCourier`=courier；`index.wxml:189` 角色卡 `wx:if="{{isSalesman \|\| canAssist \|\| isCourier}}"`，内含业务员工作台/代客下单/配送工作台三分支；客户与游客无角色卡；「我的」页 `approved` 门控采购类四入口（`profile/index.wxml:135-148`）；变异 M5（恒显）被拦 |
| 6 | 游客 E4 | ✅ 成立 | 首页 `index.wxml:47-123`（E4 引导 + 手机号登录 + 搜索 + 热销，加购降级 `onGuestAdd`，运营位零请求 `loadGuestContent`）；「我的」`profile/index.wxml:43-57`（E4 立即登录 → `goLogin` switchTab 回首页 Tab）；骨架 8→4 格位与新首屏同构（`index.wxml:23-41`），token/时序未动 |
| 7 | 未审核客户态 | ✅ 成立（含已登记待确认） | 未建档 404：`profile/index.wxml:83-95` 访客头部 + 申请采购资格；pending/rejected/disabled：`:96-107` 状态/驳回原因/CTA；订单卡与采购类入口仅 `approved`；活动/消息/客服/协议/分类对所有已登录用户可见（原首页对全量可见，迁入「我的」无可见性回归），该口径已登记 `P-V2B2-3` |
| 8 | 订单卡渲染未改（D5=A） | ✅ 成立 | `order/list/index.wxml` **零改动**（diff 仅 `index.ts:6-8` 注释 +3/-1）；`wxml:110` 仅渲染 `summary_text`；`toRow`（`index.ts:83-104`）只读 `item_kind_count/total_qty`，不读 `items`；契约 `contracts/openapi.yaml:12769-12779` 与后端 `crates/workflows/src/order.rs` `summary_json` 的 `items` 仅 7 个展示字段、确无商品/规格 ID → 文档「items 已具备但无商品/规格 ID」表述准确；变异 M4（wxml 展开明细）/M6（toRow 读 items）均被拦 |
| 9 | 新增测试能拦回归 | ✅ 成立 | 6 条用例（`v2b2IaOrderSummary.test.mjs:230/274/319/371/422/440`），7 组变异全数被拦（第 7 节）；基线复跑 243/243 全绿、`tsc --noEmit` 干净 |
| 10 | 越界（后端/契约/A 批） | ✅ 无越界 | 变更仅 `docs/walkthrough` + `miniprogram/{pages/{index,order/list,profile},tests}`；无 `crates/`/`contracts/`/`admin/`/`migrations/`/`.github/`；无 wxss/图片素材改动（A 批图标未碰）；无新增硬编码 hex/电话 |
| 11 | 文档回写准确 | ✅ 基本准确 | 「243 条」实测一致（= 基线实测 237 + 新增 6；注意旧值「230」在基线时即过期，本次已隐含修正）；「6 条」用例数实测一致；「typecheck+test 通过」复跑属实；「不删页面、不改路由」属实（`app.json` 未动）；P-V2B2 三处引用互相一致；瑕疵见 S1/S5 |

## 7. 测试与变异验证记录

基线（`80a1391`，/tmp 临时工作树，`npm ci` 后）：`npm run typecheck` 0 错；`npm test` **243 条 / 0 失败**。对照基线 `a7a7380`：237 条（新增 6 条来源自洽）。

| 变异（逐个施加→跑全量→还原） | 目标回归类 | 拦截用例 | 结果 |
| --- | --- | --- | --- |
| M1 首页加回「活动首页」入口 + `bindtap="goMarketing"` | 入口回退 | V2-B-04 静态（:230） | ✅ 拦住 |
| M2 「我的」消息中心改跳 `/pages/notifications-old/index` | 死链 | V2-B-04 路由（:319） | ✅ 拦住 |
| M3 「我的」`goCategory` 改 `navigateTo` | Tab 用 navigateTo | V2-B-04 路由（:319）+ MP-B1 静态（:125） | ✅ 拦住 |
| M3b 首页 `goCategory` 改 `navigateTo` | Tab 用 navigateTo | V2-B-04 路由（:319）+ MP-B1（:111/:118/:125） | ✅ 拦住 |
| M4 订单卡 wxml 增 `order-items` 明细块（`product_name` 等） | 订单卡展开 | V2-B-07 静态（:422） | ✅ 拦住 |
| M5 角色卡 `wx:if` 改恒显 | 四身份显隐 | V2-B-04 静态（:230） | ✅ 拦住 |
| M6 `toRow` 读取 `summary.items` | 订单卡口径 | V2-B-07 静态/行为（:422/:440）+ 订单列表既有用例（:108） | ✅ 拦住 |

变异全部命中说明护栏有效；未覆盖窗口见 S3。

## 8. 验证器与自核

- 候选问题 C1~C5 交两名独立验证器并行复核：验证器 A 逐条确认（C1/C3/C4/C5「是/部分·建议级」，C2「是·建议级」，误报风险低—中）；**验证器 B 两轮均未按格式返回判定**（仅代码摘录）。按评审纪律：本报告为「单路验证确认 + 主评审直接证据（diff/grep/变异实跑）」定级，**不宣称双路验证完成**。
- 主评审直接证据可独立支撑全部结论：变异实跑（第 7 节）强于静态判定；S2 的零引用、S4 的无绑定均由 grep 复现。

## 9. 未验证项

1. **CI `51977725486`**：全绿结论来自任务输入，沙箱无 GitHub 凭据，run 配置/步骤未独立核验。
2. **视觉与真机**：窄屏/长列表布局、点击热区、「我的」页未审核态行数变化的截图验收（`执行批次.md:420` 已自列）；沙箱无微信开发者工具。
3. **对侧登记原文**：B2 后端质量评审 `P-V2B2-1~3`（常购窗口/价格/时效）的原始登记不在本沙箱，S1 冲突的「对侧先用」顺序依据任务输入。
4. **运行期行为**（如 Tab 页误用 `navigateTo` 的真实报错路径）：以静态推理与桩测试推断，未在真机复现。

## 10. 复核方法（可复现）

```bash
git fetch origin && git worktree add --detach /tmp/review 80a1391b7df8ed5f94f695b3d865899e72b3258d
cd /tmp/review/miniprogram && npm ci && npm run typecheck && npm test   # 期望 243/0
git -c core.quotepath=false diff a7a73806b8001ef491af8071bfb2ff3559ce6182 80a1391 -- miniprogram docs
grep -rn 'goCart\|goProfile\|goRegister\|INDEX_PAGE' miniprogram | head
```
