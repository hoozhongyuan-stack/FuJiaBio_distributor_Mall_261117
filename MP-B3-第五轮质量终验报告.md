# MP-B3 第五轮返工 · 质量终验报告（只读）

- 评审对象：`FuJiaBio_distributor_Mall_261117`，分支 `feat/mp-b3-backend`，范围 `cf8b3759..a62282f6`，HEAD `a62282f6e13aeb47923277d26e9d10c630600fc5`
- 提交结构：3 个提交 —— `0ee1af4`（主体返工）、`c39e2cf`（发票用例隔离，1 行）、`a62282f`（回单用例隔离，2 行）
- 评审方式：只读静态走查 + 本机真库实测（含变异验证）；未改被审代码、未提交、未推送
- 与 Security 并行评审：本报告只覆盖工程质量面（需求完整性/业务正确性/数据一致性/并发/回归/可维护性），安全专项不在本报告范围

## 一、结论

**通过**（无 P0 / P1；1 项 P2 为补测覆盖缺口，登记跟进即可，不阻断合并）

## 二、分级

### P0（阻断）
无。

### P1（核心缺陷）
无。

### P2
1. **`/admin/orders` 手工解析补测未覆盖 `status` / `placed_from` / `placed_to`（及非分页键的重复/非法值分支）** —— 位置：[admin_m2.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/app/src/routes/admin_m2.rs#L75-L152)、补测位置 [m2_features.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/app/tests/m2_features.rs#L1461-L1505)。
   - 预期：复核要点要求「其它查询参数（status/order_no/date）行为不变；补测覆盖」。
   - 实际：新增补测只覆盖 `page`/`page_size` 的 422 与越界夹紧；`order_no`/`cod_overdue` 由 m2_ops 既有回归覆盖、`print_status` 由 m3_13 覆盖，但 `status`、`placed_from`、`placed_to` 在全部测试中零覆盖（含既有测试）。
   - 影响：手工解析是新写的分支，`status`/日期映射若写错无断言能发现；本次走查确认映射与原 serde 口径一致（`status` 原样透传、日期同为 RFC3339），未发现实际缺陷。
   - 建议：在 m2_features 的 422 块后补 `status`/`placed_from`/`placed_to` 各一条命中 + 一条非法日期 422 断言。验证方法：补测后跑 `cargo test -p b2b-app --test m2_features -- --include-ignored`。
   - 附注（同源小项）：`salesperson_id`/`warehouse_id` 非整数、`cod_overdue` 非法值、任意已知键重复也走 422，契约仅对 `page`/`page_size` 写明 422 口径（[openapi.yaml](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/contracts/openapi.yaml#L4520-L4531)），建议契约参数说明一并补齐。

### P3
1. **MP-B3 行状态列前缀滞后**：[执行批次.md](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/docs/walkthrough/执行批次.md#L273) 状态列以「二轮评审返工完成、待合并」开头，实际已到「五轮复核返工完成、待终验/待合并」（三/四/五轮描述均已追加在同格，「待合并」正确）。建议把前缀更新为五轮口径。
2. **新范围用例无库时行为不一致**：`m4_04` 范围用例为 `#[ignore]` + `fixture_required`（缺库 panic，fail-closed），而 `m3_10`/`m4_05` 的范围用例用 `fixture()` 缺库静默 return（[m3_10_finance.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/app/tests/m3_10_finance.rs#L2093-L2097)、[m4_05_invoice.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/app/tests/m4_05_invoice.rs#L1724-L1728)）；CI 两处均带库真跑（M0+M1 全量步与 m4_05 专步），仅本地误跑存在假通过风险。另 `m4_04` 文件头注释「未设置时整条测试跳过」与其实际 fail-closed 行为不符（过期注释）。建议统一为 fail-closed 并修注释。

### 上轮 P2 处置
1. `m2_features` 夹具 fail-open → **已解决**：[m2_features.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/app/tests/m2_features.rs#L51-L58) 改 panic（fail-closed）+ 三条用例 `#[ignore]`；[ci.yml](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/.github/workflows/ci.yml#L1286) 该步 `-- --include-ignored`。实测：无库跑 `--include-ignored` 三条全部 panic「fail-closed，不得静默跳过」。
2. 工作台「待审核售后」卡片与列表口径失配（M5-05 既有）→ **按声明登记不修**：登记文本与代码一致（[dashboard.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/adapters/src/repositories/dashboard.rs#L17-L18) `SCOPE_SQL` 用 `o.salesperson_id = $2 OR c.salesperson_id = $2`，未接 `salesperson_scope`/订单快照，`all+self` 下卡片计数大于售后列表行数），转 M5-05 对齐待办。

## 三、逐项核验（证据）

1. **边界与提交结构** ✓ —— 范围恰 3 提交、24 文件；无 `migrations/`、无 `admin/` 夹带、无新增权限码（仅测试夹具使用既有码）；`EXPECTED_SCHEMA_VERSION` 保持 29；`origin/main` 是 HEAD 祖先（`git rev-list --count a62282f6..origin/main` = 0），合并可 fast-forward、无丢失。
2. **快照传递与 SQL 投影** ✓ —— 父提交 `ensure_finance_scope(` 恰 16 处（funds 4 / invoice 2 / receipt 2 / refund 8），全部迁移为 `ensure_finance_scope_with_order` 且传真实快照（`task_scope/locked/record/old/probe/existing.order_salesperson_id`、`order.salesperson_id`）；另 5 处既有调用同样传真实快照（含 `invoice_salesperson_id`/`after_sale_salesperson_id`，来自 `find_file_for_auth` 的 `inv.salesperson_id`/`ao.salesperson_id` 投影）。HEAD 共 21 处调用，无一处传 `None`；旧包装器已删除、无残留引用。三类 finance 记录（`CashCollectionRecord`/`PaperReceiptSummaryRecord`/`RefundRecord`）+ `InvoiceRecord`/`InvoiceApplicationRecord`/`FinanceTaskScope` 的 `order_salesperson_id` 已进全部 SELECT 投影（`REFUND_SELECT`、`COLLECTION_SELECT`、`APPLICATION_SELECT`、`INVOICE_SELECT`、回单 `enriched` CTE 三处、`find_task_scope`），每个结构体仅一个构造点且均经上述映射 → 无 `ColumnNotFound` 路径。`cargo test --workspace --all-targets --no-run` 全量编译通过 → 无遗漏调用点。
3. **三条新真库用例** ✓ —— 均为真 HTTP（`Router.oneshot` 全栈，带认证头/幂等键），`self/assigned/all` 正向 200/201、跨归属 403、空仓 fail-closed 403、快照不符（`self/assigned` 403、`all` 200）均为真断言：[m3_10](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/app/tests/m3_10_finance.rs#L2093)、[m4_04](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/app/tests/m4_04_refund_execution.rs#L4409)、[m4_05](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/app/tests/m4_05_invoice.rs#L1724)。**变异实测**（改 [collection.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/crates/workflows/src/collection.rs#L255-L297) 后跑三条用例，全部检出，随后已还原、工作树干净）：
   - 快照改回 `None` → 3 条全挂（self 正向断言 FORBIDDEN）；
   - 去掉快照条件 → 3 条全挂（快照不符断言，期望 403 实得 200）；
   - 去掉 `salesperson_scope` 范围 → 3 条全挂（跨归属断言，期望 403 实得 200）。
4. **`/admin/orders` 手工解析** ✓（P2 除外）—— `RawQuery` 手工解析，重复键/非整数/空串 JSON 422（`VALIDATION_FAILED` + `field` + `request_id`），`page=0&page_size=999` 夹紧 200（`page.page=1`、`page_size=50`，工作流 `page.max(1)`/`clamp_page_size` 不变）；`order_no`/`cod_overdue`/`print_status` 行为经 m2_ops 7/7、m3_13 4/4 回归确认不变。
5. **契约** ✓ —— `ActingCustomerId`（[openapi.yaml](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/contracts/openapi.yaml#L12123) 四要素：`sales.edit`/归属/`salesperson_scope`/员工无头口径）、`/cart/items`·`/quotes`·`POST /orders` 403、`GET /orders` 客户本人分支/员工分支描述、`/admin/orders` `page`/`page_size` 422 口径，[check.mjs](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/contracts/check.mjs#L3122-L3157) 同步断言。本机实测 `node contracts/check.mjs` 与 `node contracts/yaml-mini.test.mjs` 均通过。
6. **m2_features fail-closed / CI** ✓ —— 见「上轮 P2 处置 1」；workflow 全库命令重跑真库二进制（含 m4_05）注入 `FILE_STORAGE_DIR`，m4_04 步 `--include-ignored`，三条范围用例在 CI 均真跑。
7. **文档** ✓（P3 除外）—— 卡片失配登记准确（见上）；小程序支付口径回写与代码一致（[order/detail/index.wxml](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/miniprogram/pages/order/detail/index.wxml#L219) `order && !staffReadOnly` 隐藏整条操作条、[order/result/index.wxml](file:///workspace/FuJiaBio_distributor_Mall_261117-amdp076z/miniprogram/pages/order/result/index.wxml#L69) `canPay && !staffViewer` 隐藏去支付）；MP-B3 行五轮描述与代码逐条一致（16 调用点/快照读取、`scope_ok` 清理、`/admin/orders` 手工解析、契约项、`m2_features` fail-closed + `--include-ignored`、卡片登记）。
8. **回归（本机真库实测）** ✓ —— PostgreSQL 17.12 空库 → 角色引导（`10_bootstrap_roles.sh`）→ `b2b-migrate` 1..29 幂等两跑 → `b2b_login` 应用角色执行：
   - `m3_10_finance` 4/4（u82 代收、u83 回单正向 + 范围用例）；
   - `m4_05_invoice` 6/6（发票正向/红冲/附件 + 范围用例）；
   - `m4_04_refund_execution` 26/26（`--include-ignored`，退款正向/幂等/并发 + 范围用例）；
   - `m2_features` 3/3（`--include-ignored`，含 `/admin/orders` 422/夹紧）；
   - `m2_ops` 7/7、`m3_13_pc_views` 4/4（`/admin/orders` 既有回归）；
   - 小程序：`npm test` 231/231、`tsc --noEmit` 通过。
   CI run `51914495702`（`feat/mp-b3-backend` @ `a62282f`）七 job 全绿已核实（变更判定、rust 快检、web 快检、sqlx modules、sqlx integration、docker、ci-gate）。

## 四、未验证项

- 本机为 PostgreSQL 17.12，CI 为 postgres:18 服务容器；`migrations/verify/*.sql` 全量断言与 sqlx 漂移检查采信 CI sqlx job，未在本机重跑。
- admin 前端 typecheck/test/build、`cargo fmt/clippy`、docker job 采信 CI（本范围无 `admin/` 改动）。
- m3_fulfillment / m4_02 等非本范围套件未逐套重跑，采信 CI + 本机重点回归。
- GitHub API 限流，CI run 状态经浏览器 DOM 核验；变异验证在工作树内临时修改后已 `git checkout` 还原（`git status` 干净）。

## 五、环境备注

评审工作区已检出本地分支 `feat/mp-b3-backend`（= `a62282f6`，非 detached HEAD），未做任何提交/推送/代码改动；测试构建产物在 `target/`（未跟踪）。
