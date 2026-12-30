# fix/production-startup 质量差异复评报告（ec8ccf6..49ee44f）

## 复评对象

- 仓库：FuJiaBio_distributor_Mall_261117，分支 `fix/production-startup`
- 复评 SHA：`49ee44f1689fc2abeca32778df72450a869dbf9a`（父 `ec8ccf6`，基线 main `5fc7f8c`）
- 范围：`ec8ccf6..49ee44f` 六个文件
  - `scripts/db/bootstrap_initial_admin.py`（安全返工 B-01/B-02/B-03/N-01/N-02 主体）
  - `scripts/db/bootstrap_initial_admin.sh`（仅注释/退出码口径更新）
  - `scripts/db/bootstrap_initial_admin.sql`（`initial_status` 默认值、`password_rotated` 字段改名、CSV 正则加 `_`）
  - `crates/app/tests/production_startup.rs`（断言改名 + 新增 `bootstrap_cli_security_rework_real_db` 真库用例）
  - `.github/workflows/ci.yml`（新增 Python 单测步骤与第二真库 `b2b_startup_extra_ci` 准备，+4 行）
  - 新增 `scripts/db/test_bootstrap_initial_admin.py`（12 个纯标准库单测）
- 提交 `49ee44f` 仅为 `cargo fmt` 导入排序（3 行），无行为变化。
- 评审方式：只读。静态审读全部 diff 与新 HEAD 全文；Python 单测在沙箱独立复跑（12/12 通过）；libpq 行为经上游 `fe-connect.c`（REL_16_STABLE）源码核对。未改代码、未动分支、未合并、未部署。

## 结论

**阻断**（1 项）。安全返工目标（B-01/B-02/B-03/N-01/N-02）全部达成且测试覆盖充分，但 URL 重组对 **IPv6 literal 主机**构成连接退化，且相对上轮已认可的 `ec8ccf6` 行为引入回归，需小修后放行。

## 阻断项

### B-04（阻断）URL 重组丢失 IPv6 方括号，IPv6 主机正常连接被破坏（含对上轮认可行为的回归）

- 代码位置：`scripts/db/bootstrap_initial_admin.py` 第 238–247 行（`psql_url_and_env` 的 netloc 重组，`49ee44f`）。
- 预期：URL 重组只剥离口令（userinfo 口令转 PGPASSWORD），不改变连接语义；IPv6 literal 主机（`[::1]`、`[2001:db8::1]`、带 zone-id）应可正常连接。
- 实际（本地复现，Python 3.13）：
  - `postgres://ops_admin:DbPw@[::1]:5432/mydb` → 重组为 `postgres://ops_admin@::1:5432/mydb`（方括号丢失）；
  - `postgres://[::1]/mydb` → `postgres://::1/mydb`；
  - `postgres://[fe80::1%25eth0]:5432/mydb` → `postgres://fe80::1%25eth0:5432/mydb`。
  - 以上输出均违反 RFC 3986（IPv6 主机必须带方括号），Python `urlsplit` 重解析直接报 `Port could not be cast to integer`。
- libpq 影响（源码核对：`fe-connect.c` `conninfo_uri_parse_options`，非方括号分支把首个 `:` 当 host/port 分隔）：`::1:5432` 会被解析成 host=""、port=":1:5432"，port 非法 → 连接必失败（响亮失败，无静默错连、无数据风险）。
- 回归定性：`ec8ccf6` 的旧实现仅在 userinfo 含口令时才重写 netloc，**无口令的 IPv6 URL 原样透传可用**；`49ee44f` 改为无条件重组后该场景从可用退化为必坏。属于对上轮已认可行为的回归，且命中本次复评清单「URL 重组是否影响正常连接（IPv6 主机名）」的否定验收。
- 影响面：仅 DATABASE_URL 主机为 IPv6 literal 时（IPv4/域名、userinfo、`sslmode` 等 query 不受影响）；绕行方案为改用 DNS 名或 IPv4。
- 建议：重组 netloc 时对含 `:` 的 hostname 重新加方括号（`host = f"[{host}]" if ":" in host else host`，zone-id `%25` 原样保留），并在 `test_b03_clean_url_reconstruction_and_env_password` 增加 IPv6 断言（如 clean == `postgres://ops_admin@[::1]:5432/mydb?sslmode=require`）。
- 验证方法：单测断言上述 3 组输入的 clean URL 恒等（除剥离口令）；可选真库 e2e 用 `::1` 连接冒烟。

## 非阻断（待办/备忘，不影响放行判断之外的修复优先级）

1. `.sh` 前置 `command -v psql`/`python3` 检查使未装 psql 的机器上 `--help` 也退出 1，与注释「0 = 成功（含 --help/-h）」口径有细微出入（口径可补一句「缺 psql/python3 时 --help 亦为 1」）。
2. `bootstrap_cli_security_rework_real_db` 收尾只删 `staff_credentials`、保留 `bootstrap.initial_admin` 成功审计；同一残留库重跑会触发一次性守卫失败（CI 每次 DROP/CREATE 新库不受影响，注释已自知）。可选：收尾连审计一并清理，或开头断言含审计计数为 0。
3. `action=disable` 时 `--generate-password-to`/`--password-file` 等口令来源参数被静默忽略（互斥校验亦跳过）；行为合理但文档未说明。
4. 事务已提交后若结果摘要 JSON 解析失败/为空，退出码为 1（不在 .sh 注释「1 = …事务失败回滚」枚举内）；「2 仅限提交后口令文件落盘失败」的承诺成立，但注释枚举可补「或提交后摘要解析异常」。

## 逐项核查结果（全部独立核实）

1. **参数解析与退出码语义**：一致。`BootstrapArgumentParser.error()` 抛 `BootstrapError` 固定文案（绝不回显入参）、`allow_abbrev=False`；argparse/校验/前置/事务错误均退出 1；`return 2` 全文件仅 1 处（`run_bootstrap_main` 提交后 `write_new_password_file` 失败，`bootstrap_initial_admin.py` 第 639–649 行），提交前同名文件预检拒绝为 1、psql 超时为 1（注释明确「绝不误报为 2」）、`--help/-h` 经 `SystemExit(0)` 正常退出 0。与 `.sh` 注释及 docstring 口径一致（仅上述非阻断第 1/4 点的枚举细节）。
2. **action 优先级 / --help / 敏感默认值**：位置参数 > 显式 `--action`（冲突即拒）> 环境变量 `ACTION`，与 docstring 一致；`--help` 不含 `%(default)s`、不回显任何 env 默认值（`ArgumentDefaultsHelpFormatter` 已移除）；DATABASE_URL 等敏感默认值统一在 `parse_args` 完成后由 `resolve_env_defaults` 读取。
3. **query 口令拒绝与 URL 重组**：query `password`（空值、无 `=` 裸键、`pass%77ord`、`PASSWORD`）一律 fail-closed 退出 1 且不触达 psql；`user`（含双重 percent 编码）拒绝 b2b_login/b2b_ro；userinfo 口令只进子进程 PGPASSWORD、argv 无口令材料；`sslmode`/`application_name` 等非口令 query 原样保留、fragment 丢弃（收紧，安全）；`password%00x` 等变异键不构成绕过——libpq `conninfo_uri_decode` 显式拒绝 `%00`，且裸键（无 `=`）libpq 亦拒绝。**唯一否定项为 IPv6 主机（见阻断 B-04）**。
4. **initial_status 默认 disabled 与 password_rotated 三处一致**：SQL 兜底 `\set initial_status 'disabled'`、Python 默认/帮助、`.sh` 注释、Python 单测 N-02、Rust 真库断言五处一致；审计与 `_boot_outcome` 只记事实字段 `password_rotated`（create=false、rotate-password=true、activate=true、disable=false），`password_reset_required` 仅存在于「断言不得出现」的负向检查中，SQL 可执行语句已无残留。
5. **测试与 CI**：新增 12 个 Python 单测覆盖 B-01/B-02/B-03/N-01/N-02（含 11 组 argparse 泄密向量、退出码 0/1/2 语义、46 个允许权限码逐码 CSV、假 psql 记录 argv/-f 文件无口令材料），沙箱独立复跑 12/12 通过；Rust 侧 `bootstrap_python_security_unit_tests_pass` + `bootstrap_cli_security_rework_real_db`（独立第二库 `b2b_startup_extra_ci`，真库端到端含 LAST_ADMIN 守卫、登录 403/401/200 断言）补齐。CI 步骤仅在 `sqlx/integration` job 内新增 `python3 -B …` 与第二库建库/迁移；job 结构仍为 7（changes / rust / web / sqlx-modules / sqlx-integration / docker / gate）；`AC-CI-01` 静态守卫块（`ci.yml` 第 141–242 行，`rust` job）与 `b3_v31_ops.rs` 的标记抽取均未受本区间改动影响。SQL 权限码闭集 47 码与 `crates/modules/src/identity.rs` `PERMISSION_CODES` 逐码同序一致（含 4 个下划线码），`sql_permission_allowlist_matches_module_codes` 防漂移。
6. **对上轮认可行为的回归**：除阻断 B-04（无口令 URL 由透传改为重写导致 IPv6 退化）外，未发现其他回归。行为差异均为文档化的有意收紧：argparse 错误由 2 改 1、`--action` 与位置参数冲突由「--action 覆盖」改「拒绝」、`initial_status` 默认 active→disabled（N-02）、CSV 正则加 `_`（N-01 修复，此前显式传含下划线权限码会被误拒）、`fullmatch` 收紧、口令输出文件 chmod 失败并入退出码 2 语义。

## 未验证项

- CI run `52774194213` 的 7 job 结果未独立查验（无 CI 访问），仅静态核对 job 结构为 7 且改动局部；真库 e2e 依赖该 run 证据（`production_startup.rs` 的 `#[ignore]` 用例未在本沙箱执行：无 psql/真库）。
- libpq 对畸形 IPv6 重组串的解析行为基于上游 `fe-connect.c`（REL_16_STABLE）源码核对，未本地实测 psql；但 Python 侧重解析失败已直接证明重组串非法。
- 交互式 TTY 双次输入路径、`PGPASSFILE` 真实匹配逻辑未实测（沿用上轮结论，本区间未改动）。
