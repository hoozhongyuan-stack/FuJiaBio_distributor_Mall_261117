# 只读安全评审报告 · 配置中心后台页（M2）

## 0. 评审标识

| 项 | 值 |
| --- | --- |
| 仓库 | FuJiaBio_distributor_Mall_261117 |
| 评审 SHA | `27ef568e6ebc81cc21d6e43f0759dbb36e4856e9`（分支 `feat/config-center-admin-m2`） |
| 基线 | `main` `c07ffa761d198be9faae3066cdd0eb0671752d98`（merge-base = 基线本身，待评审提交为其单亲） |
| 提交范围 | 1 个提交，父提交 `c07ffa7`；`git diff --name-status` 共 10 个文件，全部位于 `admin/src/` |
| CI | run `52880936387`：GitHub API 只读核对 `head_branch=feat/config-center-admin-m2`、`head_sha=27ef568e`、`conclusion=success`（job 明细未能核对，见 U1） |
| 评审方式 | 静态只读：待评审树以 `git archive` 导出到临时目录审阅；后端强校验在基线工作树按源码核对。未改代码、未建分支、未合并、未部署、未执行构建/测试 |
| 评审日期 | 2026-12-31 |

## 1. 结论

**通过（无阻断项）。**

权限边界、敏感信息处理、写操作载荷校验、审计与错误处理、范围与外部依赖五个重点均未发现可绕过路径或秘密泄露路径。发现 4 项非阻断观察（N1–N4）与 5 项未验证项（U1–U5）。

## 2. 范围核对（重点 5）

`git diff --name-status c07ffa7 27ef568e`：

- M `admin/src/api/settings.ts`（仅新增类型与 2 个只读 GET 封装，未删除或放宽既有约束）
- M `admin/src/router/index.ts`、`admin/src/layouts/adminNav.ts`
- M `admin/src/router/index.test.ts`、`admin/src/layouts/adminNav.test.ts`、`admin/src/components/layout/ModuleTabs.test.ts`
- A `admin/src/views/settings/ConfigCenterView.vue`、`configCenter.ts` 及各自测试

未触及 `crates/`、`contracts/`、`migrations/`、`miniprogram/`、`deploy/`、`.github/`、依赖清单。**无越界改动，无新增依赖。**

新增/改动文件中未出现 `fetch(`、`XMLHttpRequest`、`window.open`、`<img src>`、外部域名（仅 `https://...` 输入占位符）；全部请求经既有 `request()` 客户端发往同源 `/api/v1`。**无新增外部请求或域。**

## 3. 权限边界（重点 1）

### 3.1 前端（展示层收紧）

- 路由：`router/index.ts` 新增 `meta.permissionsAny`，守卫在 `permission` / `permissionsAll` 之后追加「任一满足」判定，不满足去 `/forbidden`。新增测试覆盖「`order.view` → 403」与「`settings.manage`、`settings.credentials.manage` 各自单独可进入」。
- 页签：`adminNav.ts` 配置中心项 `permission: ['settings.manage','settings.credentials.manage']`；`ModuleTabs.vue` 的 `navVisible` 对数组按「任一满足」处理，与路由口径一致。
- 按钮：`canEditSelected`（`sun_code` → `settings.manage`；其余三组 → `settings.credentials.manage`）、`canRollbackSelected`（`settings.credentials.manage`）、回切 env 与重载快照（`settings.credentials.manage`）；缺权限时显示只读提示并禁用写按钮。
- 「查看配置审计」按钮不设前端权限位，依赖后端 `audit.view`；403 时显示明确提示（fail closed）。

### 3.2 后端强校验（真实存在，非仅前端）

[settings_config.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-xh07af8q/crates/workflows/src/settings_config.rs) 中 `authorize()` 先校验 `IdentityKind::Staff`，再按权限码判定，拒绝落 `access.denied` 审计：

| 端点 | 后端要求 | 位置 |
| --- | --- | --- |
| `GET /state`、`/capabilities`、`/drafts/{group}`、`/drafts/{group}/revisions` | `AnyManageOrCredentials` + Staff | L3098、L3166、L3317、L3395 |
| `PUT /drafts/{group}`（E2-D） | `group_perm_requirement`：`sun_code`=settings.manage，其余=credentials.manage | L1058 |
| `POST /drafts/{group}/discard`（E2-X） | 同上 | L1397 |
| `POST /drafts/{group}/rollback`（E2-R） | 全组 `CredentialsManage` | L1528-L1534 |
| `POST /publish`（E2-P） | 仅 `sun_code` 单组=settings.manage，否则 credentials.manage | L1811-L1816 |
| `POST /shop/revert-env`（E2-V） | `CredentialsManage` | L2830-L2836 |
| `POST /reload`（E6） | `CredentialsManage` | L3023-L3029 |

前端口径与后端逐条一致（回滚前端要求 credentials.manage、后端对全组要求 credentials.manage，包含 `sun_code`）。

### 3.3 是否存在前端可绕过读取秘密的路径

**未发现。** 前端不含任何秘密材料：无硬编码密钥、无加解密、无本地缓存秘密；秘密只可能来自后端响应，而后端响应只回掩码/指纹（见 §4）。读接口本身受 `AnyManageOrCredentials` + Staff 强校验。

## 4. 敏感信息（重点 2）

- 后端读模型只回状态：`build_secrets_state`（[settings_config.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-xh07af8q/crates/workflows/src/settings_config.rs) L962-L1009）仅输出 `configured` / `masked_tail` / `fingerprint_sha256` / `key_version`；`masked_tail_of`（[core settings_config.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-xh07af8q/crates/core/src/settings_config.rs) L379-L392）只取末 4 位 ASCII 字母数字。
- `values` 经 `filter_value_keys` 组白名单过滤（core L1670-L1680，`map` 组白名单为空），秘密键无法进入 `values`/`effective_values`。
- 页面渲染：秘密输入框 `type="password"`，`editorFormFromDraft` 永不回填明文（`form.secrets` 恒为空串，测试断言）；差异与确认弹窗对重新录入的秘密只显示「重新录入（只写不回显）」，不显示明文；未使用 `v-html` / `innerHTML` / `eval`，全部为转义插值。
- **公钥 PEM 视为公开：合理。** 微信支付平台公钥本身为公开验签材料，页面需原样重提以配合后端指纹不可变校验；同 `key_id` 的 PEM 若被改动，后端以 `PlatformKeyConflict` / `immutable_pem` 拒绝（workflows L2140-L2152）。
- 存储/URL/日志/错误提示：新增文件中 `localStorage`、`sessionStorage`、`console.*`、`debugger` 均 0 命中（token 存取为 `http.ts` 既有实现）；秘密不进 URL（group 走 path 且 `encodeURIComponent`，审计筛选走 query）；错误展示仅「错误码 + 请求号」（`technicalDetail`），后端错误体仅含 `code/message/request_id/details/current_version/current_draft_revision`，内部错误统一为「服务器内部错误」，不回显请求体（[error.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-xh07af8q/crates/app/src/error.rs) L63-L96）。
- 审计抽屉渲染 `before_data` / `after_data`：settings 审计经 `ConfigAuditDTO` 白名单投影（[settings_audit.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-xh07af8q/crates/modules/src/settings_audit.rs)，含「明文不出现」断言），详情接口另需 `audit.view` + Staff（[admin.rs](file:///workspace/FuJiaBio_distributor_Mall_261117-xh07af8q/crates/app/src/routes/admin.rs) L232-L252）。

## 5. 草稿/发布/回滚/丢弃/回切载荷（重点 3）

| 动作 | 前端载荷 | 后端强校验 | 判定 |
| --- | --- | --- | --- |
| 保存草稿 E2-D | `expected_draft_revision`、`expected_version`、`confirm:true`、幂等键、非 sun_code 带 `current_password` | `state.draft_revision != expected` → `DraftRevisionConflict`（L1098-L1102）；非 sun_code 强制 `confirm_password`（L1071-L1074）；幂等键必填 | 不可绕过 |
| 发布 E2-P | `expected_version`、`draft_revisions{group}`、`confirm`、attestations、退役窗口/延长/紧急退役、非 sun_code 带密码 | `shop.version != expected_version` → `ConfigVersionConflict`（L2058-L2062）；`draft_revisions` 逐组比对（L2087-L2095）；**attestation 必选集合由后端独立计算并 `require_attestations` 强校验**（core L1655-L1666；workflows L2409-L2461、L2303-L2310）；窗口 1..72 与 `extended_retire` 强校验（L1844-L1851）；紧急退役仅对被省略的 active key 生效（L2172-L2205） | 不可绕过 |
| 丢弃 E2-X | `expected_draft_revision` + `expected_version` + 密码 | 修订与版本双校验（L1438-L1447） | 不可绕过 |
| 回滚 E2-R | `target_revision_no`、`reason`、`expected_draft_revision`、`expected_version`、密码 | 修订校验（L1594-L1598）；目标修订按组限定 `get_revision_by_no(tx, group, no)`（L1599-L1612），前端只列本组修订，**无跨组回滚**；仅生成草稿不生效 | 不可绕过 |
| 回切 env E2-V | `expected_version`、`reason_code`、密码 | 版本校验（L2884-L2888）+ 密码确认 + 原因码闭集 | 不可绕过 |

**伪造 `draft_revision` / `expected_version_hint` 造成误发布的可能性：不存在。** 这些值仅来自后端响应，且发布前必须通过后端「版本 + 草稿修订 + 必选 attestation」三重校验；任何陈旧或伪造值只会得到 409/422（fail closed）。前端「有未保存表单修改时禁用发布」属防误操作，非安全边界；`openRollbackConfirm` 传入的 `'placeholder'` 仅用于本地预校验，不产生请求。

## 6. 审计与错误处理（重点 4）

- 错误展示复用既有 `errorSummary` / `technicalDetail` / `humanizeReason`，403/409/429 有专门业务话术；`applyServerFieldErrors` 只映射 422 的 `field`/`reason`。
- 未拼装内部结构：无 SQL、堆栈、表名、约束名回显路径（内部错误细节仅进服务端日志）。
- 审计：写操作由后端落审计（含 `access.denied`、`settings.confirm.denied`、发布拦截等），页面仅做只读查看；无 `audit.view` 时后端 403、前端提示，不泄露数据。

## 7. 非阻断项

- **N1（口径确认）**：`settings.manage` 单权限用户可读 payment / miniprogram / map 的秘密掩码尾与 sha256 指纹。这是后端 M1 读接口 `AnyManageOrCredentials` 的既有口径，M2 仅将其可视化。若业务要求「非凭据权限不可见秘密状态」，需在后端改口径，超出本次范围。
- **N2（内存卫生）**：`confirmPublish` / `confirmDiscard` / `confirmRollback` / `confirmRevert` 成功后未清空对应密码 ref；`pendingDraftPayload`（含明文 secrets）在保存成功后未清空。仅内存态、无持久化与日志，建议弹窗关闭时统一清空。
- **N3（只读态体验）**：缺 `settings.credentials.manage` 时表单输入框仍可编辑（仅写按钮禁用 + 提示）。后端强校验兜底，无越权风险。
- **N4（后端既有，非本次引入）**：`save_draft`（L1063）与 `rollback_draft`（L1560）对 `expected_version` 仅解析不校验，而前端发送该字段，草稿保存/回滚上的「CAS 版本」语义实际不生效；发布/丢弃/回切均有强制版本校验，故不构成误发布路径。

## 8. 未验证项

- **U1**：CI run `52880936387` 已核对分支、head_sha 与 run 级 `conclusion=success`；**逐 job（7 个）明细未能核对**（jobs API 返回 403，环境无 token），「七 job 全 success」以任务陈述为准。
- **U2**：未做动态验证。未在隔离环境实际发起越权请求（仅 settings.manage / 仅 credentials.manage / 无 audit.view / 非 Staff）、未验证 409/422 真实响应体、未验证后端 attestation 拒绝路径的运行时行为；本报告基于静态代码与契约核对。
- **U3**：未运行前端单测/lint（保持只读）。新增测试覆盖载荷形状与路由守卫，但测试会话固定为双权限，**「仅单一权限」只读态的按钮禁用与只读提示未被测试覆盖**。
- **U4**：未核对 M1 读接口（`603aa7a`）的独立评审结论，本次仅在基线树上核对其实现。
- **U5**：未做浏览器真实渲染核对（掩码/指纹是否在 DOM 出现明文）；静态核对未见明文渲染路径。

## 9. 评审边界声明

本报告为只读评审产物，未修改任何仓库文件、未创建或切换分支、未合并、未部署、未写入生产或测试数据；仓库工作树保持在基线 `c07ffa7`（分支 `trae/agent-c2ee100ff8a17c21`）。待评审提交内容仅以只读方式（`git fetch` 单提交 + `git archive` 导出至临时目录）审阅。证据均为脱敏静态引用，不含任何密钥或明文凭据。
