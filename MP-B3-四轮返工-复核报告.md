# MP-B3 第四轮返工 · 只读质量复核报告

- **仓库**：FuJiaBio_distributor_Mall_261117，分支 `feat/mp-b3-backend`
- **复核范围**：`67677afc..cf8b3759`（5 个提交：合并 `3ca7149`（main `d3afd652` 已并入）、返工 `0c7a942`、测试修正 `6d07bc4`、`cf8b375`）
- **评审版本**：`cf8b3759b1b0e2fa8785e3b245d9dd515d3407e5`
- **复核方式**：只读（未改代码、未提交、未推送）；证据 = git 对象比对 + CI run `51905167783` 日志 + 本地对 `cf8b3759` 树的测试/契约重跑
- **注**：本报告中的代码坐标均为 `cf8b3759` 版本（`commit:path:line`）；工作区当前检出在 `trae/agent-95b1b365cf865170@d3afd65`，直接点开工作区文件可能与被审版本不同。

---

## 一、CI 与测试证据（复用 + 独立核实）

| 证据 | 结果 |
| --- | --- |
| CI run `51905167783`（push，head=`cf8b3759`） | completed / success，**7 job 全绿**（变更判定、rust 快检、web 快检、PostgreSQL/modules、PostgreSQL/integration、compose+docker、ci-gate），逐 job 结论已通过 GitHub API 核对 |
| `m4_02_after_sale`（modules job，`--include-ignored`） | **8 passed / 0 failed**（含新增 `after_sale_scope_salesperson_and_order_snapshot`） |
| `m3_14_miniprogram`（integration job，`--include-ignored`） | **11 passed** |
| `m2_features`（integration job） | **3 passed**（含新增 U58 代客写路径授权收口块） |
| `m1_features`（U02 所在，integration job「M0+M1」步骤） | passed（U02 交接后原业务员失去代客仍过） |
| 本地对 `cf8b3759` 树独立重跑 | miniprogram `npm test`：**231/231 通过**；`npm run typecheck`：**0 错**；`node contracts/check.mjs`：**通过**（含本轮新增断言）；`node contracts/yaml-mini.test.mjs`：**通过** |

## 二、上轮质量问题闭环

| 上轮问题 | 结论 | 证据 |
| --- | --- | --- |
| 售后后台列表/审核列表漏 `salesperson_scope` 与订单快照 | **已解决** | `after_sale.rs:679-688` 列表注入 `owner_salesperson` + `order_salesperson`；`repositories/after_sales.rs:574-581` 等值过滤（NULL 排除）；m4_02 用例 2b/3/3b 断言 `page.total=0`（跨业务员/快照不匹配/划转后历史快照均排除） |
| 小程序业务员代客结算「去支付」必 403，但影响面只写 PC | **已解决** | `miniprogram/pages/order/result/index.ts`：`staffViewer`→`canPay=false`、`payDisabledHint` 提示、`onPay` 早退不调 `createPayment`；`mpB2Wiring.test.mjs` 新增双身份断言（员工 0 次 `createPayment`、客户 `canPay=true`）；影响面已登记于 `docs/walkthrough/执行批次.md` MP-B3 行（另见 P3-3） |
| 支付身份早退判定缺双身份用例 | **已解决** | `m3_14_miniprogram.rs` 新增双身份用户（员工激活态 + 客户档案）：查支付/发起支付/主动查单均 403；并补「员工无头 create/sync 403」「客户带他人代客头忽略该头」「报价四组合 + 403 无字段泄露」 |

## 三、分级发现

### P0 / P1
无。

### P2

- **P2-1 `m2_features` 新增 U58 安全用例所在夹具仍 fail-open（非本批引入，但与本批自己的标准不一致）**
  - 位置：`cf8b3759:crates/app/tests/m2_features.rs:52-56、413-415`（`database_url()` 缺失时 `eprintln!("跳过…")` 后 `return`，测试记为通过）。
  - 预期：安全关键用例（非归属业务员/零权限 Staff 代客 403）无库时应显式失败，如本批对 `m4_02` 的处理（`m4_02_after_sale.rs:390-393` panic「fail-closed，不得静默跳过」）。
  - 实际：`m2_cart_and_quote` 等 3 测试在无 `B2B_TEST_DATABASE_URL` 时静默假通过。
  - 影响：CI 已显式注入并真实执行（run 51905167783 日志 3 passed），当前证据有效；但本地/环境变量丢失时新安全用例会假通过，属于同一类「静默跳过假通过」风险。
  - 建议：m2_features 三个测试同样改 fail-closed（或仅跳过非安全用例）。
  - 验证方法：本地 unset `B2B_TEST_DATABASE_URL` 跑 `cargo test -p b2b-app --test m2_features`，应失败而非绿。

- **P2-2 工作台「待审核售后」卡片与收紧后的售后列表口径失配（相邻面，dashboard 为既有实现未随批对齐）**
  - 位置：`cf8b3759:crates/adapters/src/repositories/dashboard.rs:19-21`（`SCOPE_SQL`：`o.salesperson_id = $2 OR c.salesperson_id = $2`，OR 口径）与 `crates/workflows/src/dashboard.rs:54-56`（仅 `customer_scope=own` 时注入归属过滤，**不实现 `salesperson_scope`**）。
  - 实际：`customer_scope=all + salesperson_scope=self`（上轮 PoC 配置）下，`GET /admin/dashboard` 的 `after_sale_pending_review` 计数不受业务员范围约束，而 `GET /admin/after-sales` 已按「客户归属 ∩ 订单快照」交集过滤（NULL 快照排除）；`customer_scope=own` 时卡片按 OR 会计入单边匹配与 NULL 快照单，列表则要求双匹配。卡片数字可能大于点进去的行数。
  - 影响：计数级（数量/存在性）泄露面 + M5 D-M5-16/C04「卡片数字 = 点进去明细条数」对 self/assigned 角色失守。dashboard 是 M5-05 既有代码、本批未改（其 M5 文档口径即 OR 语义，见 `docs/M5-方案与验收用例.md:141`），属跨里程碑口径张力而非本批回归。
  - 建议：登记 `搁置决策.md` 或后续批将 `SCOPE_SQL` 对齐交集口径（含 `salesperson_scope` 与 NULL 快照排除）；若认定「审核列表」口径含工作台卡片，则本条应升级处理。
  - 验证方法：构造 `customer_scope=all + salesperson_scope=self` 账号，对比 `GET /admin/dashboard` 与 `GET /admin/after-sales?status=pending_review` 的计数。

### P3

- **P3-1 `ViewerResolver` 代客判定中 `scope_ok` 为恒真分支（死逻辑）**：`cf8b3759:crates/workflows/src/viewer.rs:135-143` 中 `if !owned || !scope_ok`，`owned=true` 时 `scope_ok` 必为 `true`，`salesperson_scope` 匹配实际不产生额外约束。行为与文档口径一致（归属必查、`all` 不豁免），仅可读性问题，建议简化为 `if !owned` 或按语义拆分注释。

- **P3-2 契约 `ActingCustomerId` 说明未同步 `sales.edit` 必备**：`cf8b3759:contracts/openapi.yaml:12120-12122` 仅写「归属当前业务员且 approved」，未写本轮新增的「必须具 `sales.edit`」（实现 `viewer.rs:120-124` 已强校验；`执行批次.md` 已记录）。`sales.edit` 本身在三个清单（`crates/modules/src/identity.rs:249` `PERMISSION_CODES`、`contracts/openapi.yaml`、`docs/M2-方案与验收用例.md:345` S 域定义）均在，且**本范围未新增任何权限码**（`identity.rs` 无 diff）。建议补契约描述与 check.mjs 标记。

- **P3-3 影响面登记自指、小程序清单未同步**：`执行批次.md` MP-B3 行「影响面：…订单详情员工只读不变；**已登记**」中的「已登记」指本行自身；`docs/walkthrough/小程序功能清单.md` C-04（`:595`）与「待付款底部」（`:297`、`:501`）行未同步「员工隐藏去支付/订单详情员工只读」口径。内容与代码一致，仅登记面不完整。

## 四、逐条复核结论（对应复核要点 1–8）

1. **合并解冲突无丢改动** ✅
   - 合并基 `d6ef1fe0`：main 侧 115 文件全在 `miniprogram/` + 2 文档；B3 侧 58 文件全在 `crates/`/`contracts/` + 2 文档；两侧唯一重叠 `docs/walkthrough/执行批次.md` 为唯一冲突文件，解法 = main 的 116 行增改 + B3 的 1 行改（merge 与 main 差异恰为 B3 那 1 行，与 B3 父差异恰为 main 的增改），双方内容均保留。
   - `git diff d3afd652 3ca7149 -- miniprogram/` 为空 → 合并未回退 main 侧任何 MP-B2 小程序改动；`app.json`、`utils/api.ts`、`utils/request.ts` 在 HEAD 与 main 完全一致（B3 从未触碰，无从回退）。
   - `git diff 67677afc 3ca7149 -- crates/ contracts/ admin/ migrations/ Cargo.* .sqlx/` 为空 → B3 侧改动无丢失、无夹带。
   - 契约与实现一致：支付三接口 + `GET /quotes/{quote_id}` 契约 403 响应与实现（仅客户本人）一致（m3_14 断言）；`/admin/after-sales` 契约「四维 + NULL 排除 + 空仓 fail-closed + 403 写 access.denied」与实现一致；分页「仅 integer、越界夹紧」与 `clamp_page_size`（≤0→20、>50→50）一致（详见第 6 条）。唯一缺口见 P3-2。

2. **`sales.edit` 校验无误伤** ✅
   - 校验只落在代客分支（`viewer.rs:111-124`）：客户本人分支在其前返回、无代客头走 `StaffBase`，均不受影响；PC 后台唯一带 `X-Acting-Customer-Id` 的入口是售后发起（`admin/src/api/m4.ts:209-214`），走 `after_sale.manage` + `resolve_customer`（`after_sale.rs:1440-1461`），不经 `ViewerResolver`，不受 `sales.edit` 影响。
   - M2 U58（m2_features）与 U02（m1_features）在 CI 均通过；两处业务员组都含 `sales.edit`（`m2_features.rs:473-478`、`m1_features.rs:405-415`）。归属业务员正向链路（加购/报价/下单）断言通过。
   - `sales.edit` 为既有码，三个清单均在，`PERMISSION_CODES` 在本范围零改动（未新增码）。

3. **售后五处口径一致** ✅（口径映射：「售后列表 / 审核列表」= `GET /admin/after-sales`（含 `?status=pending_review`）同一代码路径；「详情/审核/发起」= `detail`/`review`/`create`）
   - 列表（`after_sale.rs:679-688` + `push_admin_filters`）与单据路径（`ensure_staff_scope`，`order.rs:689-729`）同为交集语义：`customer_scope=own` 约束 `c.salesperson_id`；`salesperson_scope=self/assigned` 同时约束 `c.salesperson_id` 与 `o.salesperson_id`；仓库集合与近 N 月一致。
   - `all` 不误伤：`salesperson_scope=all + customer_scope=all` 不注入归属过滤；m4_02 步骤 5（all 范围代客发起/详情/审核 200）与步骤 2b（all 列表 `total=1`）覆盖。
   - NULL 快照：列表等值条件天然排除（200 过滤排除、不写审计，符合 `搁置决策.md` P-MPB3-1 与 `执行批次.md` 统一口径）；单据路径 `Option != Some(viewer)` → 403（fail-closed）。空仓库集合 `Some([])` 早退 `(空页,0)`。
   - `page.total` 与行集一致：count 与 rows 共用 `push_admin_filters`（`repositories/after_sales.rs:223-247`）；m4_02 断言 `total=0/1` 与 items 一致。

4. **测试有效性** ✅（附 P2-1）
   - 真库真 HTTP：三处均 `PgPool`/`PgAdapter` 连真库 + axum `Router::oneshot` 全中间件栈（如 `m2_features.rs:165-185`）；m4_02/m3_14 夹具缺 `B2B_TEST_DATABASE_URL` 直接 panic（真 fail-closed），m4_02 u144 缺 `FILE_STORAGE_DIR` 显式失败；全部 `#[ignore]` + CI `--include-ignored`，日志证实真实执行（8/11/3 passed）。
   - 变异敏感性（断言映射核实，未本地重放变异）：
     - 去掉归属校验 → m2 U58「sales-b/all-self 代客 403」×4 断言失败；m1 U02 原业务员失去代客失败。
     - 去掉 `sales.edit` → m2 U58「零权限归属 Staff 403」失败。
     - 去掉快照条件 → m4_02 步骤 3（`snap_list total=0`）与 3b（`ownself_list total=0`）失败。
     - 去掉审计 → m4_02 `count_after_sale_denied` 的 +2/+1/+4/+2 计数断言失败。
     - 越权无副作用：购物车行/报价/订单计数增量为 0、幂等键不占用（`m2_features.rs:1321-1345`）。
   - 两个测试修正提交（`6d07bc4`、`cf8b375`）仅补地址种子与库存余量，未弱化任何断言。

5. **小程序结果页** ✅
   - 员工：`staffViewer=true` → `canPay=false`、`payDisabledHint` 提示、按钮 `wx:if` 隐藏、`onPay` 早退 toast，mock `createPayment` 计数断言 0；客户本人 `canPay=true`。
   - `miniprogram/tests` 本地复跑 **231/231 通过**；`tsc --noEmit` 0 错。
   - 订单详情员工只读（`staffReadOnly`）为既有实现，本批未动，与声明一致。

6. **check.mjs / yaml-mini 与分页契约** ✅
   - `node contracts/check.mjs` 与 `node contracts/yaml-mini.test.mjs` 在 `cf8b3759` 树均通过。
   - 新增断言（delivery-fees 根 8 字段精确闭集、禁止根 `$ref`、成本字段变体黑名单、transfers/sign/... 递归类型、四接口 403、page/page_size 无 min/max + 「越界夹紧」描述）为实质断言，不误判。
   - 分页契约（`openapi.yaml:752-757、4515-4519`：`type: integer` 无 min/max，`> 50 按 50`）与实现（`order.rs:891-895 clamp_page_size`、`page.max(1)`）一致；`/admin/after-sales` 为纯 integer + 夹紧（100 上限），无契约冲突。

7. **文档 NULL 口径与 403** ✅（附 P3-2/P3-3）
   - `执行批次.md` 与 `搁置决策.md` P-MPB3-1 统一为「列表（`GET /orders`、`GET /admin/orders`、`GET /admin/after-sales`、订单导出）200 过滤排除、不写 `access.denied`；`/orders/{order_no}`、`cancel`、售后发起/详情/审核/审计/举证下载 403」，两文一致；「客户归属不匹配时 `GET /orders` 404+审计」在两文同义（`执行批次.md` 的「列表 404」即 `GET /orders?customer_id=` 口径，措辞略宽）。
   - 四个接口（支付三接口 + `GET /quotes/{quote_id}`）契约均声明 403 响应对象（check.mjs 结构断言把关）。
   - 影响面登记与代码相符（结果页隐藏支付、订单详情员工只读不变），登记面完整性见 P3-3。

8. **边界** ✅
   - 无迁移：`migrations/` 零 diff，`EXPECTED_SCHEMA_VERSION` 保持 **29**（`migrate.rs` 无 diff）；`Cargo.toml`/`Cargo.lock`/`.sqlx/` 零 diff。
   - 无新增权限码：`PERMISSION_CODES` 零 diff。
   - 无 `admin/` 夹带：`admin/` 在全范围（含合并）与 main 完全一致。
   - CI 七 job 与范围可核实：run `51905167783` head=`cf8b3759`、branch=`feat/mp-b3-backend`，7 job 全绿（API 逐 job 核对）；m4_02 于 modules 套件、m3_14/m2 于 integration 套件真实执行（步骤日志）。

## 五、遗留登记项（非本批新增，随上轮已登记）

- 导出 worker `load_staff_data_scope` 按 `identities.kind='staff'` 回读、同用户双身份取错范围（`执行批次.md` 已登记为待办，本批未改，与 m3_14 新增双身份用例不冲突）。
- 订单 `salesperson_id IS NULL` 对 `self/assigned` 保持 fail-closed 403（`搁置决策.md` P-MPB3-1 待产品确认，不放开）。

## 六、未验证项

- 变异测试为断言映射分析（逐条给出必失败断言），未在本地重放四个变异。
- 微信开发者工具/真机渲染未验（沙箱无微信环境）；小程序 231 测试为 Node 静态/桩测试。
- 生产权限组配置是否给业务员组发 `sales.edit` 属数据配置，不在代码范围（M2 §4.2 S 域定义要求具备）。

---

## 结论：**通过**

上轮 3 项质量问题全部闭环（已解决）；本轮新增问题无 P0/P1，P2 两项（m2 夹具 fail-open、工作台卡片口径相邻失配）不阻断本批、需登记/后续对齐，P3 三项为可读性与文档登记完善。合并解冲突无丢改动、边界干净、CI 七 job 与测试有效性证据成立。
