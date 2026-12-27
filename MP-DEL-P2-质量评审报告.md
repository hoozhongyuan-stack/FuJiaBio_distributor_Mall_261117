# 配送员端 P2 体验收尾（fix/miniprogram-delivery-p2-polish）质量评审报告

- 评审对象：`fix/miniprogram-delivery-p2-polish @ a52f7e6cd5c72276100c625f03cfbf092ffe0a14`
- 基线：`origin/main @ 3de21cb`（10 个提交，28 文件，+779/−12）
- CI 佐证：run 52164558714 七 job 全绿
- 评审方式：只读（`git show`/`git diff`）+ 本地复跑可运行的现有测试；未改代码、未建分支（临时 worktree 已清理）
- 行号口径：以下 `文件:行号` 均基于 `a52f7e6`；工作区当前在基线 `3de21cb`，与被审提交内容不同
- 分工边界：需求完整性/业务正确性/数据一致性/并发/回归/可维护性由本报告覆盖；凭证文件归属、越权读取等安全专项移交 Security

## 结论

**不建议合并（1 项阻断）。** 阻断项为契约闭集与实现不一致（`CourierTaskDetail.transfers[]` 漏 `proof_file_id`，且 `check.mjs` 把该闭集钉死为 9 字段）。补齐契约 + 同步契约守卫断言后可合并；其余 15 项为非阻断，可另行排期。

最小修复集（阻断项）：
1. `contracts/openapi.yaml:14465-14485` `CourierTaskDetail.transfers[]` items 增加 `proof_file_id`（并入 `required`）；
2. `contracts/check.mjs:3712-3730` `transferItemFields` 同步为 10 字段，断言文案「必须精确为 9 个字段」→ 10；
3. `crates/app/tests/m3_14_miniprogram.rs:779` 注释写「契约 TransferRequest」，实际生效契约是 `CourierTaskDetail.transfers[]`，需改指正确字段口径。

## 阻断问题（1）

### B1 契约闭集漏字段：`proof_file_id` 出现在实现里、被契约禁止

- 位置与证据：
  - 实现下发：`crates/workflows/src/delivery_task.rs:1883`（`transfer_json` 增加 `"proof_file_id"`，经 `:1212`、`:1578` 进入配送员/后台任务详情 `transfers[]`）；
  - 契约禁止：`contracts/openapi.yaml:14465-14485` `CourierTaskDetail.transfers[]` 为 `additionalProperties: false` 闭集，`required` 与 properties 均无 `proof_file_id`（后台 `DeliveryTaskDetail.transfers[]`，`:14310` 一带，同样未补）；
  - 守卫反向钉死：`contracts/check.mjs:3712-3730` 显式断言 `CourierTaskDetail.transfers[]`「必须精确为 9 个字段」（sameSet + expectExactRequired）——现在补契约会先撞自家守卫，说明契约/守卫/实现三方未同步；
  - 端到端却依赖该字段：`crates/app/tests/m3_14_miniprogram.rs:779-783`、`:3996-4002` 断言运行时响应含 `proof_file_id`。
- 影响：按契约消费（闭集校验/代码生成/客户端类型）会拒绝或丢弃 `proof_file_id`；小程序 `TransferRecord.proof_file_id`（`miniprogram/utils/api.ts:1071`）依赖的正是契约未声明字段；且修复会被 `check.mjs` 9 字段断言拦截，属验收口径（契约=真源）不符。
- 预期：响应字段、契约闭集、契约守卫三者同口径。实际：响应多出闭集外字段，契约与守卫停在 9 字段。
- 验证方法：补契约后跑 `node contracts/check.mjs`（守卫断言同步）+ `cargo test -p b2b-app --test m3_14_miniprogram -- --include-ignored`（真库）。

## 非阻断问题（15）

### ① 迁移 0031 / EXPECTED_SCHEMA_VERSION / 一致性检查 / 升级演练

已核对通过：
- `crates/adapters/src/migrate.rs:39` `EXPECTED_SCHEMA_VERSION = 31`，与 `migrations/0031_transfer_proof_file.sql` 一致；`migrate.rs:335-352` `expected_schema_version_matches_latest_migration_file` 单测强制「常量=目录最大序号」；
- `migrations/0031_transfer_proof_file.sql`：可空列 + `REFERENCES files(id) ON DELETE RESTRICT` + 部分唯一索引 `ux_transfer_request_proof_file WHERE proof_file_id IS NOT NULL`，与 0030 拜访照片同口径；`migrations/verify/0031_transfer_proof_file_assert.sql` 覆盖可空/FK/索引/角色授权 4 组；
- CI：空库断言步骤（`.github/workflows/ci.yml:320`）与升级步骤（`:1327-1350`，版本表 1..31 断言 + 0031 升级断言 + 行为断言）齐备。

非阻断：
- **N1**（覆盖声明不实）`migrations/verify/0031_transfer_proof_file_assert.sql:2,14`：头注宣称覆盖「同一凭证重复绑定 23505」，但 `pg_temp.expect_sqlstate` 定义后全程未使用，脚本内无任何 23505 断言；该行为实际只由 `m3_14` 的 409 用例覆盖。建议补真库 23505 断言或修正头注。
- **N2**（断言口径隐患）`migrations/verify/0031_upgrade_assert.sql:60-86` 数据守恒 C 用 `to_jsonb(t)` 全行 md5 前后对比：0031 是加列迁移，升级后 JSON 多 `"proof_file_id": null` 键，只要 `transfer_requests` 有存量行就会误报「数据被 0031 改动」。当前升级演练库该表 0 行（`'0:'` 两侧相等）才通过，属空跑；后续补种夹具会立刻踩雷。建议按显式列清单做哈希。
- **N3**（幂等覆盖缺口）`.github/workflows/ci.yml:1352`：「二次执行仍然全部跳过」仍用 `MIGRATIONS_DIR=/tmp/migrations-0030-real`，0031 的二次幂等未被单独验证（通用跳过机制已由 0030 覆盖，影响小）。
- **N4**（说明）`migrations/0031_transfer_proof_file.sql:31-49`：ADD COLUMN 之后的重复检测 DO 块为死代码（新列全 NULL 不可能重复），迁移内注释已自证，可接受。
- **N15（安全专项转交）**：`proof_file_id` 仅 FK 存在性约束，未校验 `files` 的 owner/visibility/mime，是否与 0030 拜访照片同口径、`GET /files/<id>` 越权面，交 Security 复核。

### ② proof_file_id 全链路

已核对通过：仓储插入/查询/记录映射（`crates/adapters/src/repositories/transfer_requests.rs:117-137,273-278,308`；绑定序 `$5=reason/$6=created_at/$7=proof_file_id` 正确，m3_14 真库回显断言佐证）、唯一冲突翻译（`:151-156,292-300`，`is_pending_conflict`/`is_proof_conflict` 按 constraint 名区分、不互吞）、workflow/路由/请求契约/小程序类型与详情回显均到位；`GET /couriers/me/transfer-requests` 入站投影（`crates/workflows/src/delivery_transfer.rs:113-128`）不含 `proof_file_id`，与 `IncomingTransferRequest` 闭集一致，无违约。

非阻断：
- **B1**（阻断，见上）契约闭集漏字段。
- **N5**（静默丢字段）`crates/workflows/src/delivery_transfer.rs:582-583`：`create_forced`（force=true）把 `request.proof_file_id` 硬编码 `None` 落库——路由（`crates/app/src/routes/delivery.rs:384`）与契约（`contracts/openapi.yaml:2496-2501`）都允许 force 携带凭证，带凭证强转时 201 响应 `proof_file_id=null`，无任何报错。建议 force 时显式校验（拒绝携带或照常落库）。
- **N6**（范围观察）小程序无凭证上传入口：`miniprogram/packages/delivery/pages/transfer/index.ts:267` `createTransfer` 仅 4 参、`proof_file_id` 恒 null（`miniprogram/utils/api.ts:1353` 默认值），仅详情回显。若验收范围含「上传+回显」需补 UI；若只做回显则闭环成立，但 409 `proof_file_in_use`/`upload_new_proof` 路径在现客户端不可达。
- **N7**（错误口径）`crates/adapters/src/repositories/transfer_requests.rs:151-156` 用 `current_status="proof_file_in_use"` 表达「凭证被占用」，该值不是任务状态；小程序 `miniprogram/packages/delivery/pages/transfer/index.ts:279` 会渲染成「任务状态已变为「proof_file_in_use」」（`deliveryTaskStatusText` 无映射）。建议改用 details/专用错误码。
- **N8**（幂等口径）`crates/workflows/src/delivery_transfer.rs:157-161` `quote_version_hash` 不含 `proof_file_id`：同幂等键携带不同凭证重放不会命中 `IDEMPOTENCY_KEY_REUSED`，静默回放旧响应。

### ③ 收入试算器

已核对通过：纯客户端算术（`miniprogram/packages/delivery/pages/fees/index.ts:361-385`），复用现有 `total_cent`/`items[].courier_fee_cent`（后端 `crates/workflows/src/delivery_task.rs:1339-1410`），零服务端改动、零新计费规则；除零已防（`:284-288` `items.length>0` 分支 + `Math.max(1, …)`）；空数据兜底文案（`:290-293`）。

非阻断：
- **N9**（均值口径偏差）`fees/index.ts:284-288`：`avgFeePerOrder = fees.total_cent / items.length`，而 `total_cent` 只累计非空 `courier_fee_cent`（`delivery_task.rs:1368-1371`），`items` 却含「未配置收益规则」的 null-fee 行（`:1392-1400`）→ 分母含 null 行、均值偏低，与提示语「口径=现有 courier_fee_cent」不符。建议分母改「非空 fee 行数」。
- **N10**（展示边界）`:384` `result.toFixed(2)`：输入 ≥1e21 时输出指数串（`¥1e+21`）、极端溢出显示 `¥Infinity`；`预计单量` 允许小数（`type=digit`）。纯展示层，建议限幅/取整。

### ④ can_transfer 门控 vs 后端 allowed_actions

已核对通过：前端 `miniprogram/packages/delivery/pages/transfer/index.ts:134-137` 与详情页 `can_transfer`（`task/detail/index.ts` 同口径）一致；对「本人已有 pending」场景前后端一致（后端 `create_by_courier` `find_pending_transfer` 全量挡住），**未发现误拦正常申请**。

非阻断：
- **N11**（双重判断非全等价）后端 `validate_task_transferable`（`crates/workflows/src/delivery_transfer.rs:900-908`）还要求 `collected_cent==0`，而 `allowed_actions`（`crates/modules/src/delivery.rs:841-854`）纯按任务状态、不含代收判断：已代收任务仍渲染「转单」表单 → 提交 409。P2 目标「不再以提交后 409 兜底」未完全达成（存量口径缺口，非本片引入）。
- **N12**（stale pending 边界）`expire_pending_transfers` 仅在强制转单调用（`delivery_transfer.rs:568`），异常/拒收重派（`delivery_reject.rs` 无转单处理）会留下 from=旧责任人的 pending：前端 `hasPendingTransfer`（`transfer/index.ts:134`）按 `from_courier_id === detail.courier_id` 判断为 false → 表单展示 → 提交 409 `transfer_blocked`。建议前端改「存在任意 pending 即挡」或后端重派时 expire。

### ⑤ 大厅「待抢任务 · total」

已核对通过：分页口径自洽——`total = meta.total` 与 `hasMore` 同源（`miniprogram/packages/delivery/pages/pool/index.ts:280-281,357-359`），后端 `list_tasks` 返回全量计数（`crates/workflows/src/delivery_task.rs:1084-1116`），无「total=当页条数」问题。

非阻断：
- **N13**（与客户端过滤口径冲突）仓库/关键词筛选是纯客户端过滤（`pool/index.ts:180,268,346`），计数却恒显服务端全量（`pool/index.wxml:14`）：过滤后「待抢任务 · N」与可见行数不一致（如关键词过滤剩 2 行仍显示 12，筛空时计数仍非 0）。建议过滤态改显可见数或双口径展示。

### ⑥ 契约变异 137→147 与 200 headers 校验

已核对通过（本地实测）：变异计数精确（+2 P-DEL-1 + 4 路径×2 P-DEL-2 = 10）；变异辅助函数（`contracts/check.test.mjs:232-279`）带 `assert` 守卫，标记缺失即抛错，无 fail-open；`node contracts/check.test.mjs` 12/12 通过（含 147 计数护栏），`node contracts/check.mjs` 正向零失败（无误报）。

事实澄清 + 非阻断：
- **澄清**：`check.mjs` 本次仅新增注释（`contracts/check.mjs:308-312`），200 headers 校验在基线 `3de21cb` 已是全文件生效——「扩到全文件」实际无行为变更，未引入新的 fail-open/误报面。残留边界：`validateHeaders` 的 `scalarHeaderTypes` 不含 null，未来若写 `type: [string,'null']` 的头会被判违规（当前无此用例）。
- **N14**（契约污染/未实现头）契约为 4 个 POST 200 新增 `Retry-After`（`contracts/openapi.yaml:2168-2171,2211-2214,2545-2548,2589-2592`），但服务端只在 429/503 下发 `Retry-After`（`crates/app/src/error.rs:94`、`crates/core/src/error.rs:51-58`），且「动作成功 200」带 Retry-After 语义存疑——疑似仅为变异测试凑样本。建议删除或改为真实下发。

## 测试证据

| 项 | 结果 |
| --- | --- |
| `node contracts/check.mjs` | 通过（正向零失败） |
| `node --test contracts/check.test.mjs` | 12/12 通过（含 137→147 计数护栏） |
| `miniprogram: npx tsc --noEmit` | 通过 |
| `miniprogram: node --test tests/*.test.mjs` | 309/309 通过（含 `deliveryP2Polish.test.mjs`） |
| Rust 单测/真库用例 | **本地未复跑**：本沙箱无 `cc`、无 root，`cargo` 编译失败（`linker cc not found`）；以 CI run 52164558714（七 job 全绿，含 `m3_14_miniprogram -- --include-ignored` 真库、迁移升级演练）为证据；`EXPECTED_SCHEMA_VERSION` 一致性单测按代码静态核对=31 |

## 未验证项 / 移交

- Rust 编译与测试未本地复跑（环境限制），依赖 CI 证据；本报告未重新执行真库升级演练与 m3/m4 真库用例。
- 凭证文件归属/可见性/越权读取（N5）→ Security 专项。
- 小程序端真机 UI 表现（试算器输入、凭证图回显、门控文案）未做真机/模拟器验证，仅静态与单测核对。
