# MP 配送 P1 池转单 · yaml-mini 收口轮复评（fec8813）

- 评审版本：`fix/miniprogram-delivery-p1-pool-transfer@fec88133fbad1c94a29035a15a25879da1d74947`，基线 `41a5d7a`，CI `[ci-full]` run `52130582310`
- 本轮 delta：`fec8813` 单提交（`.github/workflows/ci.yml`、`contracts/check.test.mjs`、`contracts/yaml-mini.mjs`、`contracts/yaml-mini.test.mjs`）
- 评审性质：只读复评（未改被审代码、未合并）。本地复核分支 `review/miniprogram-delivery-p1-fec8813`

## 结论

**通过，无阻断项。** 五个重点全部核实；3 项低风险语义分歧列为非阻断待办，3 项依赖外部证据的点列为未验证项。

## 重点逐项核实

### 1. yaml-mini 标签 / 重复键 / `__proto__` / 引号与 `image/*` —— 通过
- `!` 全位置抛错：块值（裸 `!`、`!<tag:...>`、`!!str`、`!foo`、局部标签）、块键、块序列项、flow 键/值/序列项、行内值共 19 个用例（`yaml-mini.test.mjs`）+ 实测抽样全部显式抛错；块标量（`|`/`>`）内 `!`、引号内 `'!kept'`/`"!<tag>"` 正确放行。
- 重复键拒绝：块映射、嵌套块映射、flow 映射、seq 内联映射、seq 块映射、引号键与裸键同名（`a` vs `"a"`）均抛「映射存在重复键」，含 `__proto__` 重复键。
- `__proto__` 安全：`setOwnEntry`/`setOwnEntryStrict` 均走 `Object.defineProperty` 自有属性写入；单次 `__proto__` 键保留不丢；实测解析后 `Object.prototype` 干净。
- 不误伤：`image/*`、`2 * 3`、`Tom & Jerry`、引号内 `&`/`*`/`!` 均放行（锚点/别名判定收紧为「≥1 个名称字符 + 定界 lookahead」）；引号残留（`"ok" &x`、`'ok' extra`、`"ok" extra: 1`）与未闭合引号均抛错。

### 2. 77 变异 / `node --test` / 计数护栏 —— 通过
- `node --test contracts/check.test.mjs`：8 test（1 正向 + 7 负向）全过，exit 0。分组展开核算一致：16+7+8+30+2+2+12 = 77，每个变异经 `expectFailure` 真实执行（先计数再断言守卫失败与信息文案）。
- 计数断言已移入 test 7/7 主体（`check.test.mjs` 末尾，`after` 钩子计数已删除）。
- 模拟 78 变异（/tmp 副本注入第 78 个真实变异）：`node --test` **exit=1**，断言报 `78 !== 77`、fail 1；同一副本以裸 `node` 运行同样 exit=1（两种调用方式失败语义均正确）。

### 3. CI 契约步骤 —— 通过
- `ci.yml:146` 已改为 `node --test contracts/check.test.mjs`（rust job「契约校验」步骤：check.mjs → check.test.mjs → yaml-mini.test.mjs 三步齐全）。
- 无遗漏：全仓唯一执行点，无旧式 `node contracts/check.test.mjs` 残留；`yaml-mini.test.mjs` 保持裸 `node`（顶层断言风格，实测失败 exit=1 可靠）。七 job 口径与 `changes / rust / web / sqlx(modules) / sqlx(integration) / docker / gate` 一致，`[ci-full]` 触发 heavy 全量。

### 4. 308 条小程序测试与回归 —— 通过（Rust/admin 依赖 CI 证据）
- `cd miniprogram && npm run test`（`node --test tests/*.test.mjs`，18 文件）：**308/308 全绿**，exit 0（含 `deliveryP1PoolTransfer.test.mjs`）；`npm run typecheck` 通过。
- 首跑 17 fail 为环境缺 `typescript` devDependency（未 `npm ci`），装依赖后全绿，非代码回归。

### 5. 现行契约无误伤 / check.mjs 零失败 —— 通过
- `node contracts/check.mjs` exit 0，全量口径通过（含 `**` 粗体、`image/*` 类文本、`type: [string, 'null']`）。
- `node contracts/yaml-mini.test.mjs` exit 0。

## 阻断项

无。

## 非阻断项（建议单列待办，不卡合并）

| # | 位置 | 问题 | 影响 / 建议 |
|---|------|------|-------------|
| N1 | `contracts/yaml-mini.mjs` `assertPlainTextSupported` 的 `!` 检查 | `a: 5 != 3`、`a: x ! y` 等 YAML 合法纯量被拒（实测）。fail-closed 收紧方向，现行契约无此类文本（check.mjs 零失败证实无误伤） | 低。若未来描述含 ASCII `!` 需引号；可在注释注明该子集口径 |
| N2 | `parseExactQuoted` / flow `parseQuoted` 转义处理 | `\n`→`n`、`\t`→`t` 等单反斜杠转义被吞反斜杠，与 YAML 语义及旧行为（保留字面）均不一致 | 低。现行 openapi.yaml 零反斜杠；建议未支持转义显式抛错 |
| N3 | 锚点/别名判定 lookahead | `a: &file.txt`、`a: *a/b`（YAML 中为锚点/别名）被放行为纯文本（旧版会抛错），与「超子集必须显式抛错」的头部承诺存在漏判缝隙 | 低-中。契约文本受控、下游结构校验兜底，暂无绕过路径；建议节点起始位置的 `&`/`*` 收紧判定 |
| N4 | `check.test.mjs` 计数护栏 | 仅断言总量 77，不校分组数；组间挪动/漏标不会被发现 | 低。每个变异带 label 可定位，记录即可 |

## 未验证项（外部证据覆盖）

1. CI run `52130582310` job 级「七 job 全绿」：匿名 GitHub API 限流（403）未取到 job 明细；已核实 run 页面 head 标题与 `fec8813` 提交一致。按报单证据采信。
2. Rust 全量（`cargo test --workspace --all-targets`）：本地沙箱无 `cc`/root，编译不可行；本轮回合未触及 Rust（`fec8813` 仅 contracts + ci.yml），分支早期 Rust 改动（`crates/` 5 文件）依赖 CI rust/sqlx job 证据。
3. admin（vitest/build）、docker、gate：分支 diff 无 admin 改动，未本地重跑，依赖 CI 证据；小程序 WXML/WXSS 无真机预览（延续既有口径）。

## 证据命令与结果

```
node contracts/check.mjs                      → exit 0（契约校验通过）
node contracts/yaml-mini.test.mjs             → exit 0
node --test contracts/check.test.mjs          → 8/8 pass，exit 0（77 变异全部执行）
/tmp 注入第 78 个变异后 node --test            → exit 1，断言「78 !== 77」（护栏生效）
cd miniprogram && npm run test                → 308/308 pass，exit 0
cd miniprogram && npm run typecheck           → exit 0
```
