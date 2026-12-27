# 复评报告：fix/miniprogram-delivery-p1-pool-transfer @ f94c3fd7

- 评审对象：`fix/miniprogram-delivery-p1-pool-transfer@f94c3fd7d078898a0b9d7f430d4d48dcac432266`
- 基线：`41a5d7a`（区间 10 个提交，30 文件，+3571/-238）
- 本轮口径：严格 YAML 子集、任务详情 200 精确绑定、4 条质量 minor 返工
- 方式：只读审查（不改代码、不合并）；代码位置均以 `f94c3fd7` 版本计，行号见 `/tmp/review-wt` 只读工作树（评审用，非交付物）

## 一、版本与证据

| 证据 | 结果 |
| --- | --- |
| CI run 52126888827（run 549，head_sha=f94c3fd7，push） | conclusion=success，7 job 全绿：变更判定 / admin+miniprogram typecheck/test/build / rust fmt+clippy+test / compose 断言+docker build / PostgreSQL 全量 integration / PostgreSQL 全量 modules / ci-gate |
| `node contracts/check.mjs` | 本地复现通过（契约零失败） |
| `node contracts/check.test.mjs` | 本地复现 7/7 通过，`after()` 精确锁 65 变异 |
| `node contracts/yaml-mini.test.mjs` | 本地复现通过 |
| `node --test tests/*.test.mjs`（miniprogram） | 本地复现 308/308 通过（含 `deliveryP1PoolTransfer.test.mjs` 12 条） |
| 独立变异探针（不走自检脚手架，直接改 `openapi.yaml` 调 `validateContract`） | 任务详情 200 改指 / `task_no: null` / 标量夹带 `example` / 闭集缺 `additionalProperties:false` 四组均被拦截且报文可定位 |

## 二、五个重点逐项结论

### 1) yaml-mini 超子集报错与 `__proto__` 安全 —— 通过（1 个测试缺口 + 1 个解析边缘，见非阻断 N1/N2）

- 报错覆盖块/行内/flow：`contracts/yaml-mini.test.mjs` R-1 六用例（块锚点 `a: &anchor 1`、块别名 `a: *alias`、块合并键 `<<: *base`、flow 锚点 `{ b: &x 1 }`、flow 别名 `[*alias]`、flow 合并键）均断言抛错；独立探针补测块/flow 标签（`!!str foo`、`foo !bar`）、空值锚点（`&x`）同样抛错。检查点覆盖 block 键（L296）、block 纯量值（L326→`parseFlowScalar` L102）、序列项（L371）、flow 键（L181）、flow 标量（L102）；`|`/`>` 块标量内容按 YAML 字面语义不检查，正确。
- 误伤检查：`image/*`、`a&b` 子串（`*`/`&` 非 token 边界）与完整引号文本（`'&kept'`、`"*kept"`）实测放行；现行 `openapi.yaml` 正向零失败，无误伤。
- `__proto__`：`setOwnEntry`（`Object.defineProperty`）已覆盖全部映射写入（block L301/306/310/326、flow L187）；块/嵌套/flow/引号键实测保留自有属性、`Object.prototype` 未污染（含 `{}.polluted === undefined` 断言）。

### 2) 非对象属性 schema 一律失败 —— 通过，无误伤

- `assertPropertyKeywordWhitelist`（check.mjs L2575 起）对 null/布尔/字符串/数组属性 schema 一律 `check(false, '必须是普通对象…')`；标量属性白名单收紧为 `type/format/enum/description`，数组属性 `type/description/items`，`type` 含 object 必须走闭集分支，空 `{}`/缺 `type` 失败。
- 现有契约全绿：`validateContract(baseline) === []`（正向用例 + 本地复现 `check.mjs` 通过）；独立变异（`task_no: null`、`example` 夹带）均被拦截。被审树外的 schema 不受影响，无误伤面。

### 3) `GET /delivery-tasks/{task_no}` 200 精确绑定 —— 通过

- 契约 200 schema 精确为 `{ $ref: '#/components/schemas/CourierTaskDetail' }`；`assertExactRefSchema`（check.mjs，键集必须恰为 `$ref` 且值精确相等）。
- 负向用例 4 个变异（同级 `properties` 夹带成本字段、同级 `description`、`allOf`/`oneOf` 包装）逐一断言失败报文含 `/delivery-tasks/{task_no} 200` 与 `CourierTaskDetail`；独立探针改指 `DeliveryTaskDetail` 同样报“必须精确等于”。等价类覆盖有效；纯改指变体未单列（见 N4）。

### 4) 4 条质量 minor 返工 —— 全部属实

| 项 | 证据 |
| --- | --- |
| 池详情 onUnload 失败路径不 toast/不重拉 | `pool/detail/index.ts` L373-378：catch 首行判 `unloaded` 提前 return（只复位 grabbing，不 toast、不 `load(true)`、不写错误态）；成功路径 L367-368 同样拦截 `redirectTo`。测试 L572-620 对 409/403 双分支锁 `toast` 计数不变、`detailCalls === 1`（不重拉）；L548-570 锁成功回调不跳转 |
| 跳转断言锁次数 | 测试对 `redirectTo.length`/`navigateTo.length` 做精确计数断言（L367-371“抢单成功只允许一次跳转”、L410-411、L515-526 拦截返回、L561-568、L662-667“抢单进行中不得进入详情叠栈”） |
| `$ref` 政策统一 | 白名单纯 `$ref` 属性分支（允许 `$ref/description/title` + 本地纯 schema 名）与 `assertRefsStrictAndClosed`（L2478-2486 siblings 口径）一致；正向回归“纯 `$ref` 放行不误报”锁定；目标存在性由全局 `$ref` 悬空扫描（L289-301）兜底 |
| 非闭集回退死代码收紧 | `assertClosedKeywordWhitelist` 非 `additionalProperties:false` 一律失败（“拒绝非闭集回退”）；注释明示的“seen 预加导致被调方提前 return、嵌套闭集 if/then 漏检”死路径已修；变异 30 组含 `nonClosedFallback` 与 4×嵌套 `if/then` 锁定 |

### 5) 65 变异 / 308 小程序测试真实执行、无回归 —— 属实

- 65 变异：`check.test.mjs` 1 正向 + 6 负向组，分组计数 16+7+8+30+2+2=65 与头注一致；`after()` 断言 `mutationTotal === 65`（漏跑即失败）；`assertMutationIncludes` 防基线漂移使变异空转；每个 `expectFailure` 断言守卫失败且报文含定位短语。本地复现全过 = 65 个变异逐一被拦截。
- 308 小程序测试：本地 `node --test tests/*.test.mjs` 复现 308/308；CI “miniprogram test” 同命令执行。
- 既有链路：CI 7 job 全绿（含 Rust workspace 测试、admin typecheck/test/build、compose+docker、PostgreSQL 两套真库）。`m3_05_delivery` 删除的 `reject_checks_actor_before_transfer_state` 已迁移为 `m3_14_miniprogram` 的 `reject_checks_actor_before_transfer_state_three_terminal_states`（三终态 × 当事人矩阵、403 不泄露 `current_status/allowed_actions/status`、409 带顶层 `current_status` 断言齐备），CI 真库 job 以 `--include-ignored` 执行，覆盖无净损失。后端 N1（`scope=pool` 列表 `receiver_phone` 置 null、mine/详情领取后可见）、盲接 12 字段闭集（SQL 投影不含手机号）、C17 池详情复用字段与契约/DTO/页面三层一致，m3_05 u75 与 m3_14 断言实证。

## 三、阻断项

无。核心错误、数据风险、验收不符均未发现。

## 四、非阻断项（4 条）

| # | 位置 | 预期 / 实际 | 影响 | 建议 |
| --- | --- | --- | --- | --- |
| N1 | `contracts/yaml-mini.test.mjs` R-1 循环 | 锚点/别名/合并键 6 用例有回归锁定，`!` 标签抛错仅实现无用例（实测 `!!str foo`、`foo !bar` 会抛错） | 标签报错路径未来被改坏不会被测试发现 | 补块/flow 标签负向用例各 1 条 |
| N2 | `contracts/yaml-mini.mjs` L96-105 `parseFlowScalar` | 头注承诺“超子集一律抛错”；实际首字符为引号即 `unquote` 返回并跳过检查，`a: 'x' &anchor` 被静默吞为文本（真 YAML 该输入整体报错） | 锚点/别名写在未闭合引号后会 fail-open 静默丢失语义；现行契约无此形态 | 引号形态先用 `isQuotedText` 判完整包裹，否则仍走 `assertPlainTextSupported` |
| N3 | `assertPlainTextSupported` 边界正则 | 真 YAML 合法纯量 `x & y`、`x << y`、`foo !bar`（空格包裹指示符）被拒；`image/*`、`a&b`、引号文本放行 | fail-loud 方向的严格子集取舍，当前契约零误伤 | 注释/文档写明“空格包裹的 `& * << !` 一律拒绝，需引号包裹”，避免后续契约作者困惑 |
| N4 | `contracts/check.test.mjs` 负向 1/6 | 任务详情 200 覆盖 sibling/包装 4 变异，“纯 `$ref` 改指其它 schema”未单列（pool-detail 组有同类用例；exact-equality 必然拦截，独立探针实测通过） | 仅覆盖矩阵不对称，无功能风险 | 补 1 个改指变体凑齐 5，与 pool-detail 组对称 |

## 五、未验证项

- Rust 真库集成用例（m3_05/m3_14 等）未本地复跑（环境无 PostgreSQL），以 CI 全量两 job 绿为证据。
- admin 前端构建与 docker build 未本地复跑，以 CI 为准。
- 小程序真机 UI 视觉表现未验证（wxml/wxss 仅静态审阅 + 静态接线测试 + typecheck）。

## 六、结论

**通过（无阻断项）**。严格 YAML 子集、任务详情 200 精确绑定与 4 条质量 minor 返工均属实且有测试/CI 双重证据；65 变异与 308 条小程序测试真实执行，既有链路无回归。4 条非阻断项（1 测试缺口、1 解析器 fail-open 边缘、1 严格子集取舍说明、1 变异矩阵对称性）建议列入后续待办，不构成合并阻塞。
