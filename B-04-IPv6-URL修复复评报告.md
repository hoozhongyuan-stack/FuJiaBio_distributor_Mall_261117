# B-04（IPv6 URL 重组丢方括号）修复复评报告

- 仓库：FuJiaBio_distributor_Mall_261117，分支 `fix/production-startup`
- 复评范围：`49ee44f..4a3c1d62fc99bf1d959eb753087ec837d4646063`（恰含两文件：`scripts/db/bootstrap_initial_admin.py`、`scripts/db/test_bootstrap_initial_admin.py`，127+/2-）
- 复评 SHA：`4a3c1d62fc99bf1d959eb753087ec837d4646063`
  - 注：`4a3c1d6` 直接父提交为 `97037fe`（B-04 修复本体），其父才是 `49ee44f`；范围内两个提交均已审（`97037fe` fix + `4a3c1d6` 测试隔离）。
- CI 证据：run `52780724670`，head_sha = `4a3c1d62`，7 job 全部 success（GitHub API 核实，含 `PostgreSQL 全量 / integration` 之 `python3 -B scripts/db/test_bootstrap_initial_admin.py` 步骤）。
- 方式：只读差异复评；未改代码/分支/未合并/未部署。独立核实：提取 `4a3c1d6` 与 `49ee44f` 文件在 /tmp 环境复跑测试套件 + 新旧实现差分探测（30+ 绕过向量）。

## 结论：通过（B-04 已修复，无新增阻断）

## 复评明细

### 1. netloc 重建保留 IPv6 方括号 / zone-id / 大小写 / 端口段 —— 通过
代码：[bootstrap_initial_admin.py](file:///workspace/FuJiaBio_distributor_Mall_261117-qo8imhdz/scripts/db/bootstrap_initial_admin.py#L243-L260)（`4a3c1d6` 版本行号）。
主机段从 authority（netloc 去 userinfo 后按最后一个 `@` 切）原样切片提取，不经 `parts.hostname`（其会小写化地址段）：

| 输入 | 重建输出（实测） | 保持 |
|---|---|---|
| `postgres://u:p@[::1]:5432/db` | `postgres://u@[::1]:5432/db` | 方括号 + 端口 |
| `postgresql://u:p%21@[2001:db8::1]:6543/mydb?sslmode=require` | `postgresql://u@[2001:db8::1]:6543/mydb?sslmode=require` | 方括号 + 端口 + query |
| `postgres://u:p@[fe80::1%25eth0]:5432/db` | `postgres://u@[fe80::1%25eth0]:5432/db` | zone-id `%25` 原样（不解码） |
| `postgres://u:p@[fe80::1%25Eth0]:5432/db` | `postgres://u@[fe80::1%25Eth0]:5432/db` | zone-id 大小写原样 |
| `postgres://u:p@[FE80::1%25Eth0]:5432/db` | `postgres://u@[FE80::1%25Eth0]:5432/db` | 地址段大小写亦原样 |

端口段由 `parts.port`（整数校验）追加；`[::1]:` 空端口收敛为 `[::1]`（语义一致、可重解析，实测 host/port round-trip 相等）。旧实现对照：`postgres://u@::1:5432/db`（丢括号，即 B-04 本体）已消除。

### 2. 无口令透传 / 带口令拆分 —— 通过
- 无口令 IPv6 URL 原样透传：3 组无口令用例 `assertEqual(clean, raw_url)`，实测成立且 `urlsplit` 可重解析；
- 带口令：URL userinfo 仅含 `quote(unquote(username), safe="")` 重编码用户名（探测含裸 `@`/编码 `%40`/编码 `%3A`/编码 `%2F` 用户名均无口令材料入 URL）；口令 `unquote` 后只进子进程 `env["PGPASSWORD"]`；
- E2E 用例经真实入口 `bootstrap_initial_admin.sh → .py` 断言：psql argv 中 URL 逐字符等于 `postgres://ops_admin@[fe80::1%25eth0]:5432/b2b?sslmode=disable`、argv 连接串不含口令原文与编码形态、fake psql 记录的 `PGPASSWORD` == 解码口令。

### 3. 方括号/端口校验绕过与异常探测 —— 无绕过
30+ 向量差分探测（新旧一致，全部 fail-closed 或行为一致）：未闭合 `[`、多余 `]`、`]` 后垃圾、`[::1]:5432:9999` 双端口段、空括号 `[]`、双层 `[[::1]]`、百分号编码括号 `%5B::1%5D`、端口越界 70000 / 非数字 abc、裸冒号主机 `a:b:80`、未括号 IPv6 `::1:5432`、zone-id 含裸 `@`（`[fe80::1%25a@b]`）→ 均抛 `BootstrapError`（含 urlsplit/port ValueError 兜底），无解析错位、无口令泄漏。带口令 + `?password=` 组合在重建前 fail-closed 且回显不含密（用例断言）。新增的两处显式校验（缺闭合括号、`]` 后非 `:` 段）在 Python 3.13 上多由 urlsplit 先行拒绝，属防御纵深，方向均为拒绝。

### 4. 单测断言真实性与确定性 —— 通过
- [test_bootstrap_initial_admin.py](file:///workspace/FuJiaBio_distributor_Mall_261117-qo8imhdz/scripts/db/test_bootstrap_initial_admin.py#L489-L596)：6 组用例精确断言重建 URL 等值 + 重解析 hostname/port 等值（含 `Eth0` 大小写、`%25` zone-id）；E2E 断言 argv URL 逐字符、`PGPASSWORD` 值、口令原文/编码双形态不泄漏。真断言，非宽松包含检查。
- 父进程 `PGPASSWORD` 隔离（`mock.patch.dict(os.environ, {}, clear=True)`，L538）：仅包住被测调用；本地模拟 CI integration 步骤 `export PGPASSWORD=ci_only_not_a_secret` 后复跑，`4a3c1d6` 14/14 通过；对照隔离前 `97037fe` 同环境 `failures=2` 复现原 CI 失败（run 52779355528）→ 隔离修复有效、必要、确定。外部 `PGPASSWORD`/`PGPASSFILE` 保留行为仍由 `test_b03`（clear=False）显式覆盖，断言消息脱敏不回显口令值。

### 5. 非 IPv6 路径回归 —— 无回归
差分探测 IPv4/域名/编码用户名/编码口令/query user/fragment 丢弃路径，新旧输出逐字节一致；`test_b03_clean_url_reconstruction_and_env_password`（IPv4 + 外部 PGPASSWORD 保留）通过；全套 14 用例通过。

## 阻断项
无。

## 非阻断（待办）
- N-1 [低] `bootstrap_initial_admin.py` L254-L257 防御性兜底 `if ":" in host_for_url: 包 []`：在 Python 3.13 上不可达（未括号含冒号主机在 `parts.port` 即 ValueError 拒绝）；若在更老 urllib 上触发，`[a:b]` 形态重组结果在新解释器重解析可能失败。方向为失败而非放行，建议补注释标明适用边界即可。
- N-2 [低·测试健壮性] `test_b04` 中 `reparsed.netloc == clean.split("//",1)[1].split("/",1)[0]` 在 query 含 `/` 的 URL 上会误切 netloc 边界（当前用例不受影响）；建议改用 `urlsplit(clean).netloc` 自比或按 `?`/`#` 边界切。
- N-3 [低·覆盖补充] 无口令原样透传断言仅覆盖无用户名场景；带用户名无口令（`postgres://u@[::1]/db`）的重编码路径未显式断言（实测行为正确）。

## 未验证项
- 真实 psql/libpq 对重建后 zone-id URL（`[fe80::1%25eth0]` RFC 6874 形态）的连接接受度：本地无真实 PostgreSQL 客户端/库（CI 真库测试走 IPv4 `127.0.0.1`）；URL 层 round-trip 已验证。
- Python < 3.12 环境下 urllib 括号主机校验差异（本地 3.13.5；CI ubuntu-latest python3；旧版本解释器未测）。
- `cargo test -p b2b-app --test production_startup` 真库集成：不在本次两文件差异范围，采信 CI run 52780724670 integration job 绿色证据，未本地复跑。

## 环境与证据留存
- 工作区分支未动（`trae/agent-c9aa17692113eba5`，干净）；仅 git fetch 只读取回 `fix/production-startup` 对象。
- 复跑与探测脚本留存在 /tmp（`/tmp/review_4a3c1d6`、`/tmp/review_old`、`/tmp/review_97037fe`、`/tmp/probe_b04.py`、`/tmp/probe_leak.py`），不属交付物。
