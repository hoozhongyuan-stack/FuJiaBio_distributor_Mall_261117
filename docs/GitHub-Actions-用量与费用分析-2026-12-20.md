# GitHub Actions 用量与费用排查报告

- 仓库：`hoozhongyuan-stack/FuJiaBio_distributor_Mall_261117`（private，个人账号 `hoozhongyuan-stack` 名下，非组织）
- 排查时间：2026-12-20（Asia/Shanghai）
- 数据来源：GitHub REST API（`/actions/runs`、`/actions/runs/{id}/jobs`、`/actions/runs/{id}/timing`、`/actions/caches`、`/actions/artifacts`、`/check-runs/{id}/annotations`、`/users/{u}/settings/billing/actions`、`/orgs/{org}/settings/billing/actions`）+ 仓库内 [ci.yml](file:///workspace/FuJiaBio_distributor_Mall_261117-45qf1tcs/.github/workflows/ci.yml)
- 本次只做只读查询与分析，未修改任何 workflow、仓库配置或分支。

## 0. 结论摘要

1. **费用不是「慢慢涨」，而是在 2.6 天内把额度跑爆了**：仓库从 2026-12-17T05:12Z 起共产生 **154 次 run / 918 个 job**，墙钟合计 **1 848 分钟**，按 GitHub「每个 job 向上取整到分钟」的口径约 **2 401 计费分钟**。
2. **直接证据**：2026-12-19T20:15:39Z 与 20:16:51Z 两次 main 上的 run（#153、#154）全部 6 个 job 在 7 秒内失败、且 `steps` 为空，check-run 注解原文：
   > `The job was not started because recent account payments have failed or your spending limit needs to be increased. Please check the 'Billing & plans' section in your settings`
   说明此时账号的 Actions 分钟数/支出上限已被打满，job 已经无法启动。
3. **主要成本集中在两个 job**：`迁移+断言 / .sqlx 漂移`（784.6 分钟，42.4%）与 `docker build（app 镜像）`（596.9 分钟，32.3%）合计 **74.7%**；`rust fmt / clippy / test` 占 18.2%。
4. **重复消耗来自「每一次 push 都全量跑 6 个 job」**，而不是重跑：154 次 run 的 `run_attempt` 全部为 1（无手动 re-run），但 27 个分支共 154 次 push、平均每天 58.6 次，其中 32 次失败（410 计费分钟）、20 次被 `cancel-in-progress` 取消（234 计费分钟）。
5. **不存在 PR 双触发**：`pull_request:` 已配置但仓库至今 **0 个 PR**，154 次 run 全部是 `push` 事件；该触发器属于潜在（尚未发生）的重复源。
6. 缓存存储 **11.02 GB / 25 条**，已超过单仓库 10 GB 上限；artifact 为 **0**，Packages 无权限查询。

## 1. 数据来源与权限限制（重要）

| 项目 | 结果 | 说明 |
|---|---|---|
| `GET /users/hoozhongyuan-stack/settings/billing/actions` | **403 Forbidden** | 响应头 `X-Accepted-Github-Permissions: plan=read`，当前 token 为 GitHub App 用户令牌（`ghu_`），无 `plan:read`，也无 classic `user` scope |
| `GET /orgs/hoozhongyuan-stack/settings/billing/actions` | **404 Not Found** | `hoozhongyuan-stack` 是个人账号，不是组织，不存在组织级账单端点 |
| `GET /repos/{owner}/{repo}/actions/runs/{id}/timing` | 200，但 `billable.UBUNTU.total_ms` **恒为 0** | 抽样 4 次 run（含 8 秒与 486 秒的 run）全部为 0，无法据此计费；故本次费用改用 jobs 的 `started_at/completed_at` 墙钟 + 分钟向上取整估算 |
| `GET /users/hoozhongyuan-stack/packages?package_type=container` | **403** `Resource not accessible by integration` | 无法读取 Packages 存储占用 |
| `GET /repos/.../actions/artifacts` | 200，`total_count=0` | 无 artifact 存储 |
| `GET /repos/.../actions/caches` | 200 | 25 条，合计 11 022 398 657 B = **11.02 GB** |

因此：**账号级账单页（`/settings/billing/actions`）的真实数字本报告无法读取**，下文费用均为「按 run/job 实测时长 + 官方计费口径」推算，误差主要来自「job 分钟取整」与并发计费口径。

## 2. 时间范围与总量

- 仓库创建：2026-11-17T03:46:56Z；**但 Actions 运行历史只覆盖 2026-12-17T05:12:38Z → 2026-12-19T20:16:51Z**（`total_count=154`，最早一条为 `#1 feat/m0-scaffold`）。即所谓「近 30 天」实际只有 **2.63 天**且已包含仓库全部 run 历史，不存在更早的历史窗口。
- 全部 run 均为 `completed`，`run_attempt` 全为 1；触发事件 `push` 154 / `pull_request` 0；无 `schedule`、无 `workflow_dispatch`。
- 结论分布：success 102、failure 32、cancelled 20。
- 全部 918 个 job 的 runner 标签都是 `ubuntu-latest`（Linux，标准 2 核，计费倍率 1×）。

| 指标 | 数值 |
|---|---|
| run 总数 | 154 |
| job 总数 | 918（平均 5.96 / run） |
| job 墙钟合计 | 1 848.4 分钟（30.8 小时） |
| 计费估算（每 job 向上取整） | **2 401 分钟** |
| 平均每次 run | 墙钟 12.0 分钟 / 计费 **15.6 分钟** |
| 最近 20 次 run（当前 workflow 形态） | 平均计费 **18.9 分钟** / 墙钟 15.4 分钟 |
| 日均 | 58.6 次 run、913 计费分钟 |

按分钟取整的规则意味着「一次 9 秒就失败的 run」也会产生 **6 个 job × 1 分钟 = 6 计费分钟**（#153/#154 即如此）。

## 3. 分 job 明细（最耗时排序）

| job | 次数 | 总分钟（墙钟） | 平均 | 中位 | 最大 | 失败/取消 |
|---|---|---|---|---|---|---|
| 迁移+断言 / .sqlx 漂移（`sqlx`） | 153 | **784.6** | 5.13 | 4.33 | 15.52 | 42 |
| docker build（app 镜像）（`docker`） | 150 | **596.9** | 3.98 | 4.07 | 6.48 | 26 |
| rust fmt / clippy / test（`rust`） | 154 | 336.8 | 2.19 | 2.07 | 6.17 | 34 |
| admin typecheck / test / build（`admin`） | 154 | 81.9 | 0.53 | 0.53 | 0.80 | 4 |
| miniprogram typecheck（早期名，`miniprogram`） | 132 | 22.5 | 0.17 | 0.17 | 0.42 | 0 |
| compose config / 镜像与卷检查（`compose`） | 152 | 21.8 | 0.14 | 0.10 | 5.27 | 2 |
| miniprogram typecheck / test（改名后） | 22 | 3.8 | 0.17 | 0.17 | 0.25 | 2 |

> 最近 20 次 run（workflow 已加入全部 M3-15 真库用例）的 job 占比：`sqlx` 39.3%、`docker` 24.5%、`rust` 20.3%、`compose` 5.3%、`admin` 5.3%、`miniprogram` 5.3%。

### 3.1 最耗时步骤（全部 job 累计）

| 步骤 | 累计 | 次数 | 平均 | 最大 |
|---|---|---|---|---|
| `docker build` 构建镜像（离线 .sqlx + --locked） | **582.0 min** | 148 | 235.9 s | 384 s |
| `M0 + M1 端到端`（真库，`cargo test -p b2b-app -p b2b-adapters --tests`） | **404.3 min** | 140 | 173.3 s | 533 s |
| `cargo test（SQLX_OFFLINE=true）`（`rust` job 全量测试） | 198.5 min | 151 | 78.9 s | 293 s |
| `Swatinem/rust-cache@v2` 恢复缓存 | 117.3 min | 303 | 23.2 s | 42 s |
| `Initialize containers`（postgres:18 service） | 70.9 min | 151 | 28.2 s | 48 s |
| `clippy --workspace --all-targets` | 55.1 min | 152 | 21.8 s | 86 s |
| `迁移执行器`（空库 `cargo build --bin b2b-migrate` + 两次执行） | 53.5 min | 148 | 21.7 s | 101 s |
| `npm run build`（admin） | 29.9 min | 152 | 11.8 s | 18 s |
| `.sqlx 漂移检查`（`cargo sqlx prepare --check`） | 28.4 min | 151 | 11.3 s | 66 s |
| `M2 交易主链入口` | 27.1 min | 134 | 12.1 s | 28 s |
| `适配器真库写路径（预留 / 券）` | 23.7 min | 124 | 11.5 s | 39 s |

要点：`sqlx` job 里串了 **20+ 条独立的 `cargo test` 命令**（每条单独起进程、单独报一次账），单次 job 平均 5.13 分钟，是该仓库最贵的 job；`docker` job 每次都在 runner 上**重新 release 编译整个 Rust workspace（约 3.9 分钟）**，因为 `docker build` 没有配置任何构建缓存（无 `--cache-from` / buildx GHA cache）。

## 4. 分日 / 分支分布

| 日期（UTC） | run 数 | job 分钟 |
|---|---|---|
| 2026-12-17 | 21 | 147.9 |
| 2026-12-18 | 51 | 527.4 |
| 2026-12-19 | 82 | 1 173.2 |
| 2026-12-20（至 09:5x 本地时间） | 0 | 0（额度已封） |

分支维度（TOP，合计 27 个分支，`feat/**` 与 `fix/**` 与 `main` 都会触发）：

| 分支 | run | job 分钟 | 结论 |
|---|---|---|---|
| main | 30 | 385.1 | 27 success / 2 failure / 1 cancelled |
| feat/m3-15 | 11 | 182.3 | 6 success / 5 cancelled |
| feat/m3-09 | 7 | 90.5 | 3 success / 4 failure |
| feat/m3-10 | 6 | 89.5 | 2 success / 4 failure |
| feat/m3-14 | 5 | 77.5 | 3 success / 2 cancelled |
| feat/m3-12 | 5 | 77.1 | 3 success / 1 failure / 1 cancelled |
| fix/m3-15-grab-fastfail | 4 | 73.4 | 4 success |
| feat/m3-13 | 5 | 68.8 | 3 success / 2 cancelled |
| feat/m2-hardening-3 | 4 | 66.4 | 3 success / 1 failure |
| feat/v4b-wechatpay | 5 | 62.5 | 3 success / 2 cancelled |

- main 占 20.8% 分钟；**feature/fix 分支占 79.2%**，即成本主体是开发分支上的「每次 push 全量跑」。
- `trae/agent-*` 共 23 个分支**未**触发 CI（不在 `push.branches` 白名单内），这部分没有成本。

### 4.1 单次最贵 run（前 6）

| run | 分支 | 结论 | job 分钟 |
|---|---|---|---|
| #144 | feat/m3-15 | success | 25.6 |
| #141 | feat/m3-15 | success | 24.5 |
| #133 | feat/m3-14 | success | 21.7 |
| #106 | main | success | 21.7 |
| #111 / #120 | main | success | 21.1 |
| #150 | fix/m3-15-grab-fastfail | success | 20.1 |

## 5. 重复消耗来源（逐条核对）

| # | 现象 | 实测数据 | 是否存在 |
|---|---|---|---|
| 1 | **每次 push 全量跑 6 个 job，无路径过滤** | 154 次 push → 918 个 job；workflow 无 `paths` / `paths-ignore`，纯文档提交（如 `docs(m3-15)`）同样跑满 Rust 编译 + docker build + 真库套件 | 是，主因 |
| 2 | **失败重跑** | `run_attempt` 全为 1，**无手动 re-run**；但 32 次失败 run 仍产生 **410 计费分钟（17.1%）**，失败由新提交再次触发全量 | 是（非 re-run，是「失败也付全价」） |
| 3 | **concurrency cancel-in-progress** | 已配置 `group: ci-${{ github.ref }}` + `cancel-in-progress: true`；实测 **20 次 run 被取消**，仍消耗 **234 计费分钟（9.7%）**（被取消的 job 已跑的部分照样计费，且每个 job 至少按 1 分钟取整） | 机制有效，但无法回收已产生的分钟 |
| 4 | **`pull_request` 与 `push` 双触发** | `on:` 同时声明 `push` 与 `pull_request`；当前 **0 个 PR**，所以暂时没有双跑；一旦开 PR，同一提交会跑两次（`ci-refs/heads/x` 与 `ci-refs/pull/N/merge` 属于不同 concurrency group，不会互相取消） | 潜在，尚未发生 |
| 5 | **`fix/**` 新增触发** | 2026-12-19 新增 `fix/**` 白名单后出现 `fix/m3-15-grab-fastfail` 4 次 run（73.4 分钟），且该分支 4 次全绿后再合并回 main，main 上又跑一遍 | 是（小头） |
| 6 | **同一提交多次 run** | 仅 1 例：`05b11a9c` 在 main（#111）与 feat/m3-12（#112）各跑一次，重复约 10 分钟；其余 153 个 sha 均只 1 次 | 轻微 |
| 7 | **合并即重跑（分支已验证 → main 再全量）** | main 30 次 run / 385 分钟，其中多数提交在 feature 分支已跑过同一套 job | 是 |
| 8 | **重编译重复**：`rust` job 与 `sqlx` job 各自恢复独立缓存 | `rust-cache` key 含 job 名，缓存键为 `v0-rust-rust-*` 与 `v0-rust-sqlx-*`，同一 Cargo.lock 下 **存两份**（见第 6 节） | 是 |
| 9 | **docker 层无缓存** | 148 次 `docker build` 每次 235.9 s，占全部步骤耗时第一（582 分钟），无 buildx GHA cache | 是 |

### 5.1 M3-15 的 run 序列（#135–#145，约 2 小时）

| run | 时间（UTC） | sha | 结论 | 计费分钟 |
|---|---|---|---|---|
| #135 | 16:48:13 | 5725073d | cancelled | 15 |
| #136 | 16:53:01 | 31fabf62 | success | 24 |
| #137 | 17:21:08 | efde8cec | cancelled | 11 |
| #138 | 17:24:26 | 9261e163 | cancelled | 14 |
| #139 | 17:28:32 | 4f717394 | cancelled | 16 |
| #140 | 17:33:31 | 1a568af2 | success | 25 |
| #141 | 17:47:26 | 3bd6009d | success | 28 |
| #142 | 18:12:49 | 9de8b6e4 | cancelled | 15 |
| #143 | 18:16:59 | 52da6e2f | success | 23 |
| #144 | 18:29:05 | 8b629501 | success | 29 |
| #145 | 18:48:56 | 91fba96f | success | 19 |

该分支 11 次 run 共 **182.3 分钟**，其中 5 次是「连续 push 把上一次打断」（#135/#137/#138/#139/#142，共 71 计费分钟纯属被自己的下一次提交取消）。

## 6. 存储占用

| 项目 | 数量 | 占用 |
|---|---|---|
| Actions artifacts | 0 | 0 B |
| Actions caches | 25 条 | **11.02 GB**（超单仓库 10 GB 上限，会触发淘汰抖动） |
| Packages | 不可查（403） | 未知 |

缓存构成：`v0-rust-rust-Linux-x64-<seed>` 与 `v0-rust-sqlx-Linux-x64-<seed>` 成对出现，共 12 个 seed；单条 374 MB ~ 654 MB。因 `rust-cache` 的 key 前缀带 job 名，`rust` 与 `sqlx` 两个 job 无法共享同一份编译产物，导致同一 Cargo.lock 下两份缓存并存并反复重建（`sqlx` 侧还存在 471 MB / 654 MB 两种体积版本，说明缓存内容随 workflow 变化而重写）。

## 7. 费用推算

官方口径（个人账号 Free 计划、private 仓库）：每月含 2 000 分钟 Linux 分钟，超出 0.008 美元/分钟；每个 job 按分钟向上取整。

| 场景 | 计费分钟 | 折算 |
|---|---|---|
| 实测 2.63 天 | 2 401 | 已超 2 000 免费额度约 **401 分钟**（≈ 3.2 美元） |
| 按实测日均 913 分钟外推 30 天 | ≈ 27 400 | 超出 25 400 分钟 ≈ **203 美元/月** |
| 按当前 workflow 形态（18.9 分钟/run × 58.6 run/天）外推 | ≈ 33 200 | 超出 31 200 分钟 ≈ **250 美元/月** |

> `GET /users/hoozhongyuan-stack/repos` 只列出该账号的 **11 个公开仓库**（本私有仓库不在其中），public 仓库 Actions 不计费；若账号下还有其它私有仓库，其分钟消耗无法从 API 确认，可能存在分摊。
>
> 额度被打满的时间点（2026-12-19T20:15Z，累计约 2 400 计费分钟）与「2 000 分钟免费额度」量级吻合，可作为交叉验证。

## 8. 不确定项

1. **账单页真实数字未读到**（`plan=read` 缺失、个人账号无组织端点），本报告的费用为估算；若账号此前在本月已有其他消耗，实际触发上限的时间点会更早。
2. **timing 接口 `billable` 恒为 0**，无法区分「已计费/未计费」，也无法拿到 GitHub 侧精确到分钟的账单口径（尤其并发 job 的计费细则）。
3. **#153/#154 的失败**只在 check-run 注解中读到「payments failed / spending limit」文案，未能下载 job 日志（日志为空/不可用）；不排除同时叠加 runner 侧故障。
4. 缓存 11.02 GB 是否已产生超额存储费无法确认——GitHub 对 cache 超限通常按「淘汰旧缓存」处理而不单独计费，但 Packages/Storage 额度无法查询。
5. 部分步骤（`M3-15 *`）只在 workflow 后期加入，`n` 仅 16~18 次，其占比不代表最初形态。

## 9. 降本建议（仅建议，未做任何改动）

按预期收益排序：

1. **给 `push` 加路径过滤**：`paths-ignore: ['docs/**', '**/*.md', '.sqlx/**' 之外的纯文档]`；文档提交实测每次都跑满 6 个 job，属零收益消耗。
2. **`pull_request` 只保留 PR 事件、`push` 只保留 `main`**：即 feature 分支靠 PR 触发、main 靠 push 触发，避免同一提交两套 group 各跑一遍（当前无 PR 所以尚未暴露，但一旦开 PR 立刻翻倍）。
3. **`docker` job 加构建缓存**（buildx + `cache-from/to: type=gha`）或改为「仅 main 与 release 分支构建」；该 job 占 24.5%~32%，每次 3.9 分钟几乎全是重复 release 编译。
4. **`sqlx` job 拆分与按需化**：把 20+ 条独立 `cargo test` 合并为一次带过滤的调用（减少进程启动与重复链接），并把「真库全量套件/账实核对/延迟门禁」改为 `main` 或 nightly `schedule` 跑，feature 分支只跑受影响子集（如 `cargo test -p <受影响 crate>`）。
5. **`rust` 与 `sqlx` 共用缓存**：给两个 job 设置相同 `shared-key`（或把 rust-cache 的 key 改为基于 Cargo.lock 而不含 job 名），避免 11 GB 双份缓存与重复编译。
6. **让 `cancel-in-progress` 更早生效**：把 `concurrency.group` 保持 per-ref 即可，但可通过「推前本地 `cargo clippy`/`fmt`」减少打断式 push；实测 234 分钟花在被下一次提交取消的 run 上。也可把 `compose`（平均约 8 秒）合并进 `rust` job，减少 job 数——**每减少一个 job，每次 run 至少省 1 分钟取整成本**。
7. **失败快速失败**：当前 `rust`、`sqlx`、`docker` 并行，任一失败其余仍跑完（32 次失败 run 花掉 410 分钟）；把「fmt/clippy/契约校验」放到最轻的 gate job 并让重 job `needs` 它，可让明显失败在 1 分钟内结束。
8. **缓存体积治理**：清理过期 `v0-rust-*` 缓存（保留最近 2~3 个 seed），把 11 GB 压回 10 GB 以内，避免淘汰抖动导致的缓存未命中→重复编译。
9. **额度监控**：在 `Billing & plans` 设预算告警；本次是「跑满额度后 job 直接被拒绝启动」才发现，缺少提前告警。
