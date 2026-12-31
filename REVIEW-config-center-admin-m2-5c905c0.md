# 配置中心 M2 复评报告（27ef568..5c905c0）

- 仓库：FuJiaBio_distributor_Mall_261117，分支 `feat/config-center-admin-m2`
- 复评范围：`27ef568..5c905c0f93142200ed6b4eff686a17954f8be2c3`（单提交 `5c905c0` "fix(admin): 配置中心切组请求代际守卫与 payment 零差异发布 [ci-full]"）
- 差异文件：`admin/src/views/settings/ConfigCenterView.vue`、`admin/src/views/settings/ConfigCenterView.test.ts`（2 文件，+161/-16）
- 评审方式：只读差异复评；未改代码/分支、未合并、未部署。`/tmp` 一次性克隆独立复跑组件测试与 5 组变异验证；CI run 52889507960 经 GitHub API 独立核验（head_sha=5c905c0，7 job 全 success）。

## 结论

**通过（无阻断项）**。上轮要求修的两处（切组请求竞态、payment 零差异发布放开）均正确落地，新增 3 条组件测试经变异验证为有效回归测试，未发现夹具掩盖与其他回归。

## 逐项复评

### 1. loadGroup 代际守卫与 draftLoading 收尾 — 正确

- `groupLoadSeq` 在每次 `loadGroup` 开始时 `++`；成功路径与 catch 路径均先判 `seq !== groupLoadSeq || selectedGroup.value !== group`，过期**成功与失败**响应都丢弃（失败不写 `draftError`/`draftForbidden`、不 rethrow，`return` 后仍走 finally）。
- `finally` 仅 `seq === groupLoadSeq` 时置 `draftLoading=false`：只由最新请求收尾；旧响应后到不再触碰 loading，最新请求先完成也能正确收尾，不会卡 spinner。
- `draft`/`revisions`/`form` 三个写入点全部在守卫之后；`selectedRevisionNo` 等重置发生在请求发起（同步时刻），不受过期响应影响。
- 调用点闭合：`selectGroup` 先写 `selectedGroup` 再 `loadGroup`；`reloadAll` 加载当前 `selectedGroup`；模板 retry 同。`selectedGroup !== group` 第二条件与 seq 守卫冗余但无误伤场景（selectedGroup 变更必伴随新 loadGroup 递增 seq）。
- 变异验证：移除守卫后"切组期间旧响应到达不覆盖当前组表单与修订列表"用例失败 → 真实回归测试。

### 2. canPublishCurrentDraft / 确认弹窗 / 提交载荷 — 符合要求与后端闭集

- 放行条件：无 draft/state 禁用；`formChanges > 0` 禁用（未保存表单修改）；`draft_dirty` 保持旧语义各组可发布；零差异**仅** `payment && payment_source_mode !== 'db'` 放开。来源 `db`、非 payment 组零差异均禁用（模板 `:disabled="!canEditSelected || !canPublishCurrentDraft"`）。
- 后端语义对齐：`crates/workflows/src/settings_config.rs:2236-2241` 的 `unchanged` 判定含 `!(group=="payment" && shop.payment_source_mode != "db")`，即 payment + 来源 env 的零差异发布后端按"有变更"处理（生成新版本，且 `crates/adapters/src/repositories/settings_config.rs:676` 发布事务将 `payment_source_mode` 置回 `'db'`）——弹窗"支付来源 env→db（零差异发布，使用当前生效值）"与实际行为一致。
- 弹窗分支条件与按钮放行条件镜像一致（`!draft_dirty && payment && !=='db'`），savedChanges 优先；脏草稿分支文案不变。
- 载荷闭集：`validateAndBuildPublish` 产出键 {group, expected_version, draft_revisions, confirm, attestations, current_password, retire_window_hours, extended_retire, (emergency_retire_key_ids)} ⊆ 后端 `PUBLISH_BODY_KEYS` 12 键（`crates/workflows/src/settings_config.rs:773`）；attestations ⊆ `ATTESTATION_KEYS` 5 键（`crates/core/src/settings_config.rs:169`）= 前端 `SettingsAttestation` 联合类型。测试断言载荷（expected_version 7、draft_revisions {payment:2}、retire 24/extended false、密码与确认项）与 fixture 及后端校验（confirm 必真、CAS、退役窗口 1~72、>24 需 extended）一致。

### 3. 新增 3 条组件测试 — 覆盖有效，无夹具掩盖

- 切组旧响应：pending promise 精确控时序，覆盖跨组过期成功响应不写表单/修订列表；变异 1（去守卫）→ 该用例失败。
- env 放开：按钮非 disabled + 弹窗"支付来源/env" + 载荷断言；变异 2（回退放开逻辑）→ 失败。夹具 `values:{}`+effective==active 使 formChanges 为零这一点由"按钮 enabled"断言反向证实（若夹具产生隐藏差异按钮即禁用、测试即失败）。
- db/非 payment 禁用：与测试 2 同夹具互证 formChanges 为零，disabled 归因于来源/组条件；权限 mock 双 manage 排除 `canEditSelected` 干扰；变异 3（过度放开）→ 失败。
- nit：测试 2 载荷用 `toMatchObject`（子集匹配），严格全键断言已由旧测试 `toEqual`（测试文件 400 行附近）覆盖，可改 `toEqual` 但非必要。

### 4. 其他回归 — 未发现

- 差异仅上述 2 文件；`canPublishCurrentDraft` 新增 `state.value` 前置对渲染路径无影响（编辑器区域已依赖 `state.payment`）。
- 本地复跑 `ConfigCenterView.test.ts` 11/11 通过（含既有 8 条）；CI 7 job 全 success（已独立核验 run 与 head_sha 匹配）。

## 阻断项

无。

## 非阻断（3 条）

1. 测试缺口：`formChanges > 0` 时禁用发布**无直接断言**——变异 4（移除该拦截）11/11 仍全过；现仅有旧测试断言 `publish-needs-save` 提示存在。建议补一条"修改表单后 publish-draft 为 disabled"断言。实现本身正确（`ConfigCenterView.vue` canPublishCurrentDraft 第 2 行）。
2. 测试缺口：过期**失败**响应丢弃、同组并发刷新（两次 loadGroup 重叠）、`draftLoading` 仅最新请求收尾均无断言——变异 5（仅放开 finally 守卫）11/11 仍全过。实现经代码核对正确，建议补 1 条"旧请求 reject + loading 收尾"用例。
3. 边界对齐（本差异使该路径可达）：payment 零差异 env→db 恢复发布且 `payment_identity_locked=false`、mch 非空时，后端按首次绑定处理（`settings_config.rs:2279`，要求 `merchant_identity_initial_bind_confirmed` 及无在途/成功支付等前置），前端 `requiredAttestationsForPublish` 仅在 `changed`（有已保存差异）时加该必选项。弹窗渲染全部 5 个确认项仅标注"必选"，用户 422 后手动勾选可通过（fail-closed、不损数据），但必选标注少算。建议后续把初始绑定判定对齐"零差异 + 来源切换"的变更语义。

## 未验证项

- 后端 E2-P 端到端实测：本次为代码级闭集/语义核对 + 前端组件测试；Rust 测试由 CI 全量 job 覆盖，未本地复跑。
- `payment_source_mode='env'` 实际部署数据分布（env 模式下 `identity_locked` 是否恒 true）未取生产数据，非阻断 3 的触发概率未量化。
- CI "变更判定" job 的快检/全量路由细节未逐一比对（run 52889507960 结论 7/7 success 已核验，head_sha 与复评 SHA 一致）。
