# 代码评审报告：fix/delivery-transfer-reject-auth-order @ b9e5954

- 评审对象：`fix/delivery-transfer-reject-auth-order@b9e5954aa7d08788ac52fb1b710809efe08a9449`
- 基线：`main@2900edd`（merge-base = 2900edd，diff 仅 2 个文件，+128 / -4）
- 评审性质：只读评审（需求完整性、业务正确性、数据一致性、并发、回归覆盖、可维护性）；安全专项不在本报告范围
- CI 证据：GitHub Actions run `52069648961`（workflow `ci`，head_sha = b9e5954，`conclusion=success`，7 个 job 全绿，含 `PostgreSQL 全量 / integration`、`PostgreSQL 全量 / modules`、`ci-gate`），已通过 GitHub API 独立核实，非仅采信口头结论
- **行号基准**：下文行号均按评审提交 `b9e5954` 的文件内容；工作区当前检出（`main@00dfe87`）**不含本修复**（[delivery_transfer.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/workflows/src/delivery_transfer.rs) 仍为旧顺序、[m3_05_delivery.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/tests/m3_05_delivery.rs) 缺新增测试块），链接仅作路径定位，被改块已内联引用

## 1. 变更内容（核心 diff）

[delivery_transfer.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/workflows/src/delivery_transfer.rs) `reject()`（b9e5954:315-431）内把「操作者判定」移到「pending 判定」之前（b9e5954:352-367）：

```rust
352            let request_row = self
353                .delivery
354                .lock_transfer(&mut *tx, request.transfer_request_id)
355                .await?
356                .ok_or(AppError::NotFound)?;
357            let to_status = if courier.courier_id == request_row.to_courier_id {
358                "rejected"
359            } else if courier.courier_id == request_row.from_courier_id {
360                "withdrawn"
361            } else {
362                // 先鉴权再判状态：非接收方/申请人一律 403，不泄露转单或任务状态。
363                return Err(AppError::Forbidden);
364            };
365            if request_row.status != "pending" {
366                return Err(state_conflict(&task));
367            }
```

新增真库用例 `reject_checks_actor_before_transfer_state`（[m3_05_delivery.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/tests/m3_05_delivery.rs)，b9e5954:2057-2179，124 行）。

## 2. 结论

- **阻断项：无。** 验收点全部成立，CI 全量真库绿，可按流程推进合并；合并前建议顺手收口 N2/N3 两条文档同步。
- **非阻断项：6 条（N1–N6）**，其中 N1 为口径歧义，建议报 LEO 确认契约意图，不阻断本次合并。

## 3. 逐条核实（对照验收条件）

### 3.1 `reject` 新顺序与契约「非接收方/申请人 403」一致 —— 成立

- 契约 [openapi.yaml](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/contracts/openapi.yaml) `POST /transfer-requests/{request_id}/reject`（2528-2565）：403 描述为「操作者既不是接收方也不是申请人（`FORBIDDEN`）」（2545-2550）；404 为「转单申请不存在」（2551-2556）；409 复用 `StateConflict`（2557-2558）。
- 实现新顺序（b9e5954:357-367）：先按 `to_courier_id`/`from_courier_id` 判定操作者，非当事人直接 `AppError::Forbidden`，此后才判 `pending`。非当事人对任意状态的申请一律 403，与契约 403 语义一致；与 `accept` 既有顺序对齐（[delivery_transfer.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/workflows/src/delivery_transfer.rs) 209-212 非接收方 403 → 227-229 才判 pending）。
- 旧顺序下非当事人对终态申请会先命中 409（状态泄露）；新用例以 403 断言精确锁住该差异，是有效回归用例（旧代码下必红）。
- 不存在 id → `NotFound`（342-346）发生在鉴权之前，探测 id 存在性得 404；此为契约明文（2551-2556）且非本次引入，不计问题。

### 3.2 非 pending 的当事人仍 409 且带状态 —— 成立（口径见 N1）

- 当事人（接收方或申请人）在非 pending 时命中 `state_conflict`（b9e5954:365-367），映射 `AppError::StateConflict`，响应为 409 + 顶层平铺 `current_status` 与 `allowed_actions[]`（[core/error.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/core/src/error.rs) 82-88、560-577；[app/error.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/src/error.rs) 31-42、74-90），符合 AGENTS.md R6「条件更新 0 行即 409 STATE_CONFLICT、平铺顶层」（[AGENTS.md](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/AGENTS.md) 167）。
- 用例断言 `body["code"]=="STATE_CONFLICT"` 且 `body["current_status"]=="pending_delivery"`（b9e5954:2175-2176），接收方 + 申请人 × 三终态共 6 个组合全覆盖。
- **口径提醒（N1）**：`current_status` 带的是**配送任务状态**（`state_conflict(&task)`，b9e5954:926-931），不是转单申请自身终态（accepted/rejected/withdrawn）。三终态对当事人返回的 409 内容完全相同，调用方无法从响应区分申请终态。

### 3.3 非当事人终态 403 且不泄露状态 —— 成立

- `AppError::Forbidden` 在 `conflict()` 不命中（[core/error.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/core/src/error.rs) 560-577），`ErrorBody` 的 `current_status`/`allowed_actions` 为 `None` 即被 `skip_serializing_if` 省略（[app/error.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/src/error.rs) 34-41、74-90）；消息固定「无权访问」，不含任何状态信息。
- 用例逐终态断言：`code=="FORBIDDEN"`、无 `current_status`、无 `allowed_actions`、无 `status`（b9e5954:2148-2156）。审计/事件均在 403 分支之前无写入，事务回滚（finish，b9e5954:933-949），无残留。

### 3.4 新增真库用例覆盖 accepted/rejected/withdrawn —— 成立

- 真库执行：用例走 `fixture()` + `PgPool`（[m3_05_delivery.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/tests/m3_05_delivery.rs) 39-47、441-448），仅在缺 `B2B_TEST_DATABASE_URL` 时跳过；CI 真库步 `.github/workflows/ci.yml:1311-1319`（`cargo test -p b2b-app -p b2b-adapters --tests` + 注入 `B2B_TEST_DATABASE_URL`）执行未标 `#[ignore]` 的全部用例，本用例（b9e5954:2058 仅 `#[tokio::test]`）在 run 52069648961 的 `M0 + M1 端到端` 步（job `PostgreSQL 全量 / integration`，success）中真实执行。
- 三终态构造真实走 API：accepted=接收方 `accept`（b9e5954:2087-2100）、rejected=接收方 `reject`（2102-2115）、withdrawn=申请人经同一 `reject` 端点撤回（2117-2130）；随后非当事人 403 矩阵（2138-2157）+ 当事人 409 矩阵（2159-2178）。

### 3.5 对 accept、撤回、幂等、并发的回归 —— 无回归，覆盖见 N4/N5

- **accept**：代码未动；既有 `u76_transfer_apply_and_accept_moves_owner`、`u99_transfer_decisions_are_actor_scoped`（1956-2055，含非接收方 403、终态再接受 409）、`transfer_idempotency_is_actor_scoped`、`force_transfer_and_accept_race_has_single_owner` 等用例仍在全量真库步内执行。accept 本身已是「先鉴权后状态」（209-212 / 227-229），本次修改是向其对齐，不存在行为分叉。
- **撤回**：与 reject 同端点同工作流（[routes/delivery.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/src/routes/delivery.rs) 412-428），顺序调整同样生效；u99 撤回成功路径（2039-2054）、u109 接受 vs 撤回竞态（b9e5954:2181-2239）与 [m3_concurrency.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/tests/m3_concurrency.rs) `u108_u109_delivery_races_have_single_winner`（≈906-1030）覆盖撤回；新用例补上撤回方在终态的 403/409。
- **幂等**：`replay_or_claim`（b9e5954:329-340，701-724）位于鉴权/状态检查之前且按 `(scope,key,identity)` 隔离（R7，[AGENTS.md](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/AGENTS.md) 168），重放返回首次响应、失败路径随事务整体回滚不残留占位；本次改动未触及该路径，无回归。但 `transfer.reject` 作用域**无任何用例**（N4）。
- **并发**：reject 仅对申请行加锁（`lock_request ... FOR UPDATE`，[transfer_requests.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/adapters/src/repositories/transfer_requests.rs) 77-100），与 accept 的「任务 → 配送员 → 申请」锁序不构成环（文件头锁序说明 b9e5954:13-15）；终态唯一由条件更新保证（`mark_decided`，同文件 153-180），顺序调整不改变任何加锁点。u109 双竞态用例覆盖「恰一方成功」。

### 3.6 契约 / 文档同步 —— 契约无需强改，两处文档建议补（N2/N3）

- [openapi.yaml](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/contracts/openapi.yaml) 403 描述与新行为一致，无字段/端点变化（R10「契约先行」不触发强制修改）；`contracts/check.mjs` 由 CI `rust` job 校验通过。
- 建议补：① 判定顺序（403 优先于 409）；② 该端点 409 的 `current_status` 口径（N1）。[M3-验收证据.md](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/docs/M3-验收证据.md) 未登记新用例（N2）。
- 小程序端无破坏：[transfer/index.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/miniprogram/packages/delivery/pages/transfer/index.ts) 224/284 与 [task/detail/index.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/miniprogram/packages/delivery/pages/task/detail/index.ts) 480-514 的 409 分支只做「读顶层状态后刷新」，且操作入口仅对当事人渲染（`can_withdraw`，235）；`FORBIDDEN` 按页内业务拒绝提示（[request.ts](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/miniprogram/utils/request.ts) 307-315），非当事人 403 不触发登出。

## 4. 非阻断问题清单（按严重程度）

### N1【中 · 口径歧义，建议 LEO 拍板】409 的 `current_status` 是任务状态而非转单申请终态

- 位置：[delivery_transfer.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/workflows/src/delivery_transfer.rs) b9e5954:926-931（`state_conflict` 用 `task.status`）；测试固化该口径 b9e5954:2176；既有同口径断言 [m3_05_delivery.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/tests/m3_05_delivery.rs) 2026、2426。
- 预期/实际：若验收语义是「带（申请）状态」，实际 409 对 accepted/rejected/withdrawn 三种终态返回完全相同的 `current_status="pending_delivery"` + 任务级 `allowed_actions`，调用方无法得知申请终态；若语义只是「响应按契约带状态字段」，则成立。
- 复现：接收方接受后，申请人重发 `POST /transfer-requests/{id}/reject`（新幂等键）→ 409 `STATE_CONFLICT`，body 只见任务状态。
- 影响：客户端需额外 GET 才能分辨终态；与其他端点「`current_status` = 冲突所在状态机」的惯例（如 `PRINT_JOB_INFLIGHT` 给 `pending`、停用配送员给档案状态）不一致。
- 建议：契约明确口径；若定为申请状态，需同步改 `state_conflict` 入参、`Error` 说明与 u99/新用例断言（另开切片，不混入本次修复）。
- 验证：契约评审决议 + 对应断言调整后的真库用例。

### N2【低 · 文档登记】新用例未登记进 M3 验收证据索引

- 位置：[docs/M3-验收证据.md](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/docs/M3-验收证据.md) 88（U99 行按需求号登记测试）。
- 预期/实际：现有惯例逐条登记证据测试；`reject_checks_actor_before_transfer_state` 未登记。
- 建议：在 U99（或本修复对应的验收项）行补登记。验证：文档 diff。

### N3【低 · 契约表述】建议补一句「先鉴权后状态」

- 位置：[openapi.yaml](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/contracts/openapi.yaml) 2545-2558。
- 建议：在 reject 端点 403 描述追加「与 409 同时成立时先返回 403（不泄露状态）」，并随 N1 决议写明 409 `current_status` 口径，避免下轮评审重复争议。

### N4【低 · 覆盖缺口】`transfer.reject` 幂等作用域无用例

- 位置：[m3_05_delivery.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/app/tests/m3_05_delivery.rs) 2286-2355（`transfer_idempotency_is_actor_scoped` 只覆盖 `transfer.create` / `transfer.accept`）。
- 影响：reject/withdraw 的「同键重放 200 首次结果、同键异参 409」未被断言；本次未改重放路径，无回归风险，但缺口长期存在。
- 建议：补一条 reject 作用域重放用例（撤回后同键重放应 200 且不二次落审计/事件）。

### N5【低 · 覆盖缺口】`expired` 终态未入三终态矩阵

- 强制转单会把原 pending 申请置 `expired`（[delivery_transfer.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-a8d55dwu/crates/workflows/src/delivery_transfer.rs) 562-564）；新用例只构造 accepted/rejected/withdrawn。同一代码路径，风险低，可选补。

### N6【低 · 用例强度】新用例缺少量强断言

- b9e5954:2092-2130 三步只断言 200，未断言 body 的 `status` 与落库终态（`fx.transfer_row`）；409 分支未断言 `allowed_actions` 为数组（契约要求 409 顶层带 `allowed_actions[]`）。失败语义由 u99/u109 兜底，建议顺手补强。

## 5. 未验证项与说明

- 本地沙箱无 C 工具链与 PostgreSQL（apt 镜像不可达），**未能本地复跑真库用例**；真库执行证据以 CI run `52069648961` 为准（已核实 run 结论、head_sha 与承载本用例的 `M0 + M1 端到端` 真库步 success；未逐条核对该步日志中本用例的单条输出）。
- 并行已合入的 `fix/miniprogram-transfer-revoke-invite-token`（4d8b9d8）只动 miniprogram/docs，与本次 2 文件无交集，无合并冲突面（本地 main 为浅克隆边界，merge-tree 无法代跑）。
- 本报告不含安全专项（由 Security 并行评审）；不含合并授权。

## 6. 复评建议

复评只看两块：① N1 口径决议落地后的差异（若改实现/契约/断言）；② N2/N3 文档补充。其余路径本次已闭环，无需重复验证。
