# EVID-01 运维/SRE 上线前签署核验意见（规格 v3.4 ↔ 修订书 v1.3）

- **记录性质**：EVID-01 运维/SRE 一方书面签署意见与条件清单（对应修订书 `AGENTS-R9-REV-20261228-01` §1.2、§7-C1、§9.1）。本文件不代任何人完成外部签署页正楷签名/电子签，不向两份被摘要 md 回填任何意见、签字或哈希。
- **签署角色**：运维/SRE
- **日期**：**2026-12-28**
- **签署结论**：**有条件同意**
- **条件并入目标版本**：`SRE-T1`～`SRE-T8` 全部并入规格与修订书正文并升版（建议下一未占用配对号 **spec v3.5 ↔ 修订书 v1.4**，最终由规格作者按未占用号分配）；条件并入升版并经三方对新版与新哈希重新确认前，本意见**不作为当前 v3.4/v1.3 的批准**。
- **效力依据**：修订书 §1.2-2（rev:L25）明确「有条件同意」不立即生效，条件未并入正文升版前按未批准处理；§1.2-5（rev:L28）、§7-C1（rev:L166）、§9.1（rev:L221）及 spec:L30、L1393、L1452 同口径。因此当前配对字节仍为 **C1 未满足**：秘密相关编码/迁移合并保持 blocked（非密并行范围按 rev:L30-36、spec:L1455 执行）。若 LEO/安全不推进修订版而改走 0400 兜底，须先按 rev:L201-207 完成 §8.5 书面范围决策并另出独立编号专版（spec:L1452），不能把本条件意见当作自动切换 0400 的指令。
- **非平行清单声明**：`SRE-T1`～`SRE-T8` 仅是修订书 §1.2-2 的**签署前文本修订项**。它们并入正文、升版并经三方重新「同意」后，交付与上线放行条件仍唯一使用修订书 §7 **C1–C8**（rev:L162-164）及规格既有 **P1/P10/P11/P14** 门禁；本文件不另立运行期平行放行清单，也不新增 EVID 编号。

---

## 1. 审阅依据、指纹、基线与只读边界

### 1.1 行号与路径缩写

- `spec:Lx(-Ly)`：`/home/trae/handoff/config-center-spec-v3.4.md`
- `rev:Lx(-Ly)`：`/home/trae/handoff/AGENTS-R9-revision-v1.3.md`
- `安全终验:Lx`：`/home/trae/handoff/config-center-v34-final-verification.md`
- `归档记录:Lx`：`/home/trae/handoff/EVID-01-signoff.md`
- `v2复评:Lx`：`/home/trae/handoff/config-center-v2-security-rereview.md`
- `初审:Lx`：`/home/trae/handoff/config-center-security-review.md`
- 仓库相对路径 `文件:Lx`：本沙箱 `/workspace/FuJiaBio_distributor_Mall_261117-23lwbzpa` 下文件
- 参考资料：`/data/user/resources/FuJiaBio商城-03-契约权限与回归.md`、`/data/user/resources/FuJiaBio商城-04-CI与发布核验.md`

### 1.2 被签署文件只读实测指纹

| 文件 | 行数 | 字节数 | SHA-256 | 核对结果 |
| --- | ---: | ---: | --- | --- |
| `config-center-spec-v3.4.md` | 1640 | 287,130 | `8dd3147a42e3207ec54a549a93599e1788740e8ecf584b6eff09c3871cd4a9f1` | 与任务给定行数/字节、sidecar、安全终验报告完全一致 |
| `AGENTS-R9-revision-v1.3.md` | 256 | 61,906 | `f9d37afc12f36e11a82b745932974a9d0ceae0a2d4d702ce69da729772623757` | 同上 |

- 配对 sidecar `/home/trae/handoff/config-center-v3.4-pair.sha256` 已存在（2 行，186 字节）。在 `/home/trae/handoff/` 下执行 `sha256sum -c config-center-v3.4-pair.sha256`，实测两行均 `OK`。
- 外部三方签署进度：`归档记录:L24-29` 记载 LEO 与安全评审负责人已于 2026-12-28「同意」，运维栏待补；当前 `AGENTS.md` 仍为修订前文本（`AGENTS.md:170` 旧 R9、`:396` `permission.change.denied`、`:397` 旧 readiness、`:398` 旧直写端点），即 **M1-0 合入尚未发生**（与 `spec:L1225`、rev:L28 的状态描述一致）。
- 安全侧结论：`安全终验:L3-10` 为「可签署」，但报告自身限定其范围是 V33-01～V33-05 闭合、8 条基线事实与六组改动及直接引用（`安全终验:L5,L17,L57`），并明确 V31-01 外部签署流程尚未完成（`:9`）。本次运维核验覆盖完整运行/回滚/迁移/备份/网关职责面，发现的问题位于该定向范围之外或跨章节交界处，与安全「定向范围可签署」不矛盾；但按三方批准规则，运维有条件意见同样使当前字节不能生效。

### 1.3 补充审阅依据（关键行）

- 修订书生效、密钥、rewrap、readiness、PITR、条件与归档：rev:L10-12（定稿与哈希绑定）、L24-28（三方/有条件同意/M1-0）、L30-36（并行边界）、L44-47（R9 密钥分层与应急 `PAYMENT_GATEWAY=disabled`）、L99-102（`wx_token_cache` 可丢弃）、L106-116（密钥环/rewrap/备份分离）、L118-125（readiness 与 PITR 摘要）、L162-180（C1–C8）、L213-244（签字栏、sidecar、不可覆盖旧版）。
- 规格部署与配置：spec:L570-572（`PUBLIC_BASE_URL`/HMAC/`APP_ENV`）、L631-634（canonical 回调 URL）、L968（`TRUSTED_PROXY_HOPS`）、L1017-1024（ready/live/metrics）、L1385（AC-V4A-05）、L1515-1516（P10/P11）。
- 栅栏、回滚、E2-V 与演练：spec:L182-192（R1.5）、L1201-1206（E2-V schema）、L1223-1264（R5.1/R5.2/R5.3）、L1294-1297（AC-RB01）、L1337（AC-SNAP-04）、L1417（AC-E2V-01）、L1436-1440（EVID-11/13/14/15）、L1473-1479（M4）、L1488（D2）、L1496-1498（D10/D12）。
- 迁移、断言与 CI：spec:L160（迁移初始权限断言要求）、L219-283（文件头及 0031）、L289-319（0032）、L431-504（0033）、L505-554（0034 与 GRANT 矩阵）、L558-588（CI env 与 b3 改写）、L1299-1308（AC-RB02/AC-CI）、L1452-1462（M1/M2）。
- 历史安全门禁基线（用于判定 CSP/TLS/P11 是否属既有要求而非新造范围）：
  - `初审:L33-37`（Bearer + localStorage 风险模型、仓库 nginx 仅 80 端口且无 TLS/CSP/HSTS/nosniff，明确「HTTPS 终止在外部负载均衡/网关」，生产给出 CSP/nosniff 要求与 L0 反向代理验收证据）、`初审:L316-318`（`curl -I` 验证 HTTPS 跳转、`Content-Security-Policy`、`X-Content-Type-Options: nosniff`）。
  - `v2复评:L178`（B-02 闭合认可：CSP/nosniff/HTTPS 证据一致，P10 外部网关责任仅作上线证据门禁）、`v2复评:L312`（P10 默认外部网关终止 TLS 并发安全头，上线前完成严格 origin、`APP_ENV=production`、官方支付 API base、可信代理 IP、外部 `/metrics` 屏蔽与响应头 `curl -I` 证据）、`v2复评:L313`（P11 作为上线门槛：**正式开放真实收款前必须完成 0.01 元真实支付+退款**及签名/raw_body 证据）。
  - `config-center-spec-v3.md:106`、`:882`、`:1139` 亦保留了上述网关响应头与 `/metrics` 网关拒绝约定；v3.1 合并重写后 CSP/HSTS/nosniff 从正文中消失（v3.4/rev 全文检索均为 0 次）。
- 项目参考资料：`FuJiaBio商城-04-CI与发布核验.md:3-12`（静态摘要不得替代目标提交核对；发布恢复须确认目标环境、制品版本、DB 兼容、备份可恢复性、回滚负责人和停止条件，应用回滚与数据恢复分开）；`FuJiaBio商城-03-契约权限与回归.md:9,12`（迁移不可回改、编号不复用；0025 凭据可能引用旧密钥版本，只检查 active 主密钥版本会漏报，缺所需密钥 readiness 应 503）。

### 1.4 仓库基线核对边界与只读声明

- 本沙箱仓库为 `/workspace/FuJiaBio_distributor_Mall_261117-23lwbzpa`，只读核验前分支为本地有效分支 `refs/heads/trae/agent-6897b33295f1026e`，HEAD `c475c0231ce343a759f7094e2689e7606a36276f`（`origin/main`，grafted 浅克隆），`git status --porcelain` 为空；迁移末号 `0030`，`EXPECTED_SCHEMA_VERSION=30`（`crates/adapters/src/migrate.rs:39`），与规格所述基线关键锚点（`ci.yml:314-319`、`ci.yml:1322-1332`、`AGENTS.md:170,396-399`、`config.rs:150-159`）逐项吻合。
- 规格引用的 commit `3ce24e3f3aa9fa65be615c3e56fc79bf8dc57f94` 在本浅克隆对象库中不存在（`git cat-file` 实测无效对象），故无法在本沙箱执行对该 commit 的 git diff/祖先验证；下文基线代码事实均逐行读取自本地 `c475c02`，其行号与规格引用的基线锚点一致处已标注，不以本地 HEAD 冒充 `3ce24e3` 血缘证明。
- 本次未运行 `b2b-migrate`、未连接数据库执行 SQL、未跑 cargo/前端测试、未请求微信/高德接口、未探测真实公网网关、未执行 rewrap/PITR；与规格自述未验证项（spec:L1531-1533）及项目参考资料的边界一致。
- 受控文件零改动：两份定稿 md、sidecar、`AGENTS.md`、仓库源码/迁移/CI、既有 `EVID-01-signoff.md` 均未修改；未 commit。仅新增本运维意见文件（并按本沙箱交付预览规则在工作区放同字节副本，路径见文末）。

---

## 2. 五项重点核验结论总表

| # | 运维重点 | 已通过/方向正确的部分（含关键行号） | 阻碍直接签署通过的运维问题 | 单项判定 |
| --- | --- | --- | --- | --- |
| 1 | 部署与环境 | `PUBLIC_BASE_URL` 生产缺失/非法 fail-closed、生产强制 https、回调固定路径绑定（spec:L570-571,L631-634）；metrics 独立监听默认回环、不挂主路由、安全组隔离归部署证据（spec:L1024，仓库 `router.rs:954-959`、`config.rs:324-332`、`server.rs:104-112`）；readiness 的 secrets 检查限定 active 表 `app_secrets`、只比 key_version 环覆盖不解密、排除草稿/缓存/公钥/绑定表、空豁免集（rev:L120-123，spec:L1020-1023,L1394，与 `state.rs:1172-1226`、`settings.rs:278-283` 一致） | ① `PUBLIC_BASE_URL` 尾斜杠/默认端口 canonical 规则不一致（T4）；② `/metrics` 公网 404 断言撞仓库 Nginx 403（T4）；③ CSP/HSTS/nosniff/HTTPS 跳转在外部网关的终止责任与证据在合并重写时丢失，现文 TLS 只写「证书责任」（T4）；④ readiness 响应字段误把日志标签写成响应体、检查项名/`dirty`/`=34` 与现码及回滚要求冲突、`fence` 项状态未定义（T3）；⑤ `TRUSTED_PROXY_HOPS` 缺代理链拓扑/精确取址算法/`ConnectInfo` 管线与防直连绕过（T4） | **部分满足，需 T3/T4 修订后通过** |
| 2 | 滚动升级与回滚 | F1 先栅栏后迁移、栅栏期间配置写 503 优先、E0 410 移到栅栏 off 后（spec:L1227-1235,L1476，rev:L139,L179）；F1/F2 模式分离且 E2-V 为 F2 唯一配置写（spec:L184-191）；E2-V 同事务强制 `payment_source_mode='env'`、`online_pay_enabled=false` 并同步草稿与审计（spec:L1205,L1245-1251，rev:L180） | ① F2/retreat 到旧镜像前未先做 env 商户身份一致性核对（核对写在第 4 步、位于 E2-V 与退镜像之后，spec:L1253）（T5）；② 回滚完成后缺把 F2 恢复 `off` 的步骤，停在旧镜像时网关例外端点 E2-V 在旧镜像上是 404（T5）；③ 未说明 E2-V 失败后/P1 收尾后的授权执行人与应急止血退路、未处理 F2 期间在途支付/退款新建（spec:L188-189,L738-744,L1242-1253）（T5）；④ E2-V 的 `revision_no`/`active_revision`/revision payload 与后续 E2-X/E2-R/E2-P 不变量未闭合，且请求头混入 body、AC details 字段数自相矛盾（T5）；⑤ env fence「热加载」与多副本生效机制未定义，E6 在栅栏下被 503，跨副本快照收敛 SLA 缺失（T5）；⑥ 应急开关 `PAYMENT_GATEWAY=disabled` 的 DB 模式优先级未接入快照/门禁，且基线 `DisabledGateway` 会让回调 401、查单假 Pending（T6） | **现文不可直接执行，须 T5/T6 修订** |
| 3 | 迁移与备份 | 0031–0034 对象/GRANT 矩阵与 CI 插入点原则明确（`ci.yml:1332` 后、不臆造 `0030_future`，spec:L281-283，rev:L173-175）；0025「终态 assert 更新、upgrade assert 保留」双断言方案正确（spec:L272-277，rev:L173，对应现文件 `0025_admin_settings_and_secrets_assert.sql:200-206` 与 `0025_upgrade_assert.sql:16-23`）；`wx_token_cache` 可丢弃、密文失败按 miss、TRUNCATE 需属主/迁移角色均已写清（rev:L102,L114，spec:L463-479,L548,L941-946,L1255）；rewrap 默认含草稿、非空草稿拒仅 active、双表计数归零后删旧钥与 EVID-14/15 独立归档方向正确（rev:L111-115,L168-169，spec:L1439-1440） | ① 0033 `scene_key` 无默认值直接 `SET NOT NULL` 必炸既有终态 `0003_catalog_pricing_assert.sql:113-126`（T4a/b/c 预期 `00000/23505/23514`）、旧镜像插入（`customers.rs:1192-1195`）与测试夹具（`customer_security.rs:2106`），且新邀请持续写入 `token+scene_key` 规则缺失（T1）；② 0031 断言 `count(*)=6` 对单行约束恒假，且把「无组持新权限」可变业务态写进可重跑终态断言，与 M1-4/R5.1-4/P1 收尾冲突（T2）；③ CI 阶段目录累积/`MIGRATIONS_DIR`、文件名/版本串格式、`SET ROLE` 执行角色资格、迁移器伪单事务/无锁说明需修正（T2）；④ rewrap 未先写全实例切新 active key 环的步骤，并发/原子重加密/二进制落点与连接角色未定（T8）；⑤ PITR 未强制先关 `online_pay_enabled`（恢复点可为 true）、未隔离旧库防双写、误将「幂等」写入可重建缓存语境、缺恢复点之后微信真实资金/退款与 outbox 对账（T8）；⑥ readiness schema 检查写不存在的 `dirty`（T3） | **多处确定性失败与资金风险，须 T1/T2/T3/T8** |
| 4 | 上线门禁 P10/P11 | 明确写为**上线门禁、不阻塞 M1–M3 编码**（spec:L1237,L1496,L1498,L1515-1516），P1 名单只在首次带外授权前阻塞执行（spec:L31,L143,L1513），首绑历史交易检查在首绑前做（spec:L1514），与 `v2复评:L312-313` 门禁定位一致 | ① D10 把 P10 错指到 0400 决策节 `R9.2`（spec:L1496，实为 R9.1-4 `spec:L1515`）；② P10 排在 R7.4-3，晚于已消费 `PUBLIC_BASE_URL`、已解栅栏和发布支付的 R5.1 前 8 步（spec:L1230,L1235-1237,L1476-1477）（T7）；③ P11 口径漂移为「沙箱或真实」「小额」，削弱既有「真实商户 0.01 元」上线门禁（spec:L153,L1237,L1438,L1516 vs L1477,L1498，`v2复评:L313`）；④ 首绑 E2-P 前置要求 `online_pay_enabled=false`（spec:L722,L1345），步骤 8 发布后步骤 9 双开关联调却缺显式开启步骤、非测试流量隔离与失败回关步骤，P11 通过后才开真实收款的全局门禁时序未闭环（T7）；⑤ P1 收尾要求客户负责人组已持码（spec:L154-155），R5.1 却只排了 IMPL_GROUP 授权、未排客户负责人组授予步骤（spec:L1232,L1238）；M1-4 又把首次授权放进 M1（spec:L1456 vs L1232） | **门禁定性通过，执行顺序/判据须 T2/T7 修订** |
| 5 | 运维不可执行/需补充步骤 | C1–C8 证据编号与演练拆分已清楚（EVID-11 普通回滚、EVID-14 rewrap、EVID-15 PITR，M4-1 排在生产上线序列 R5.1 之前，spec:L1436-1440,L1475） | 上述不可执行点加上：真实 Prometheus/Alertmanager/告警接收渠道尚未部署（`docs/G5-5-监控与告警运维手册.md:16,32-35,140-144`）、生产物理备份+WAL 归档基础设施需按实际平台落实（仓库 compose 明示为样例且无归档配置，`deploy/docker-compose.yml:1-2,11-29`） | **T1–T8 修文本 + §5 外部执行核对** |

---

## 3. 分项核验详情

### 3.1 部署与环境（对应条件 SRE-T3、SRE-T4）

#### A. `PUBLIC_BASE_URL` 严格 origin

- **已满足**：生产缺失或非法启动 fail-closed（spec:L570），生产强制 `https://`（spec:L571），生产回调强制 https 并与 `PUBLIC_BASE_URL` origin + 基线固定路径 `/api/v1/callbacks/wechatpay/order`、`/refund` 精确一致（spec:L633，基线路由 `router.rs:307-312` 存在），回调不匹配拒写草稿并给 422 `CALLBACK_URL_NOT_CANONICAL`（spec:L633,L1318）；非生产默认改为 `http://127.0.0.1:8080` 而非非法端口 0（spec:L570，CI 显式 `https://mall.example.com` 于 spec:L563）。
- **需修正**（SRE-T4-d）：
  1. spec:L571 正则为 `^https?://[A-Za-z0-9.-]+(:[1-9][0-9]{0,4})?$`，同句 prose 却写「path 仅允许空或 `/`，规范化去尾斜杠」——正则本身不接受 `/`（实测 `https://mall.example.com/` 不匹配）。同时 prose 补充的端口 1–65535、连续点、首尾连字符限制必须写明是正则之后的解析器断言（正则单独会放过 `:65536`、`-bad.example.com`）。
  2. 未规定默认端口等价归一化：P10 要求端口 443（spec:L1515），`https://example.com:443` 与 `https://example.com` 是同一 origin，但若只做字符串拼接比较会产生假不一致。必须统一以 URL 解析器输出 canonical origin（scheme/host 小写、去根 `/`、去 https `:443`/http `:80` 默认端口、拒绝 userinfo/query/fragment、拒绝首尾点/连续点/非法标签，非生产 http 主机白名单与 spec:L633 对齐）。

#### B. `/metrics` 仅内网

- **可落地的网络边界**：独立 `build_metrics_router` 只挂 `/metrics`（`router.rs:954-959`），不挂主路由（`router.rs:939-943`），默认 `METRICS_BIND_ADDR=127.0.0.1:9090`（`config.rs:114-115,324-332`）。若跨容器抓取需改为非回环绑定，则必须同时配置内部网络/安全组且不把 9090 发布到公网——该要求已写在 `deploy/docker-compose.yml:74-76` 与 spec:L1024，运行证据归 EVID-13②（spec:L1438）。
- **硬冲突**：spec:L1024 括号内限定「含网关透传到主应用」时 404，但又绝对写「不存在 403 分支」；E12（spec:L1132）与 AC-RB07-03（spec:L1395）直接写「公网经主端口 `GET /metrics` → 404 `NOT_FOUND`」。仓库实际公网入口 Nginx `deploy/nginx/nginx.conf:17-26` 对 `/metrics` 与 `/metrics/` 显式 `return 403`（外部网关亦可按策略返回 403/404）。按现 AC 走真实域名验收必然拿到 403 而失败，甚至诱导运维删掉 Nginx deny 去凑 404。必须拆成「直连 app `APP_BIND` 8080 = 404 JSON」与「公网域名/网关/Nginx 被拦截 = 非 2xx（按冻结网关策略为 403 或 404，且非 Prometheus 文本）」两层断言，并保留内网监控网段直连 9090=200、非授权来源网络不可达测试（SRE-T4-b）。
- **监控可观测闭环**：仓库手册明确 Prometheus/Alertmanager/日志采集器尚未部署、告警接收人为 `oncall-placeholder`（`docs/G5-5-监控与告警运维手册.md:16,32-35,140-144`）。规格新增 `settings_write_fence{mode}`（spec:L191）目前全 spec 仅此 1 次提及，无导出实现细节/告警规则/抓取目标验收；主密钥缺失版本告警若按 spec:L1024/rev:L124 只靠「状态卡/metrics/告警」，必须在上线门禁中写明指标名与抓取/告警接入证据（见 T3、§5）。

#### C. readiness 仅扫 active 秘密（规则通过，响应契约与版本/dirty 表述须修）

- **术语与口径**：`active 表 app_secrets`（当前生效凭据表，表内没有 `status` 列）不同于「active 主密钥版本」。现码 `SELECT DISTINCT key_version FROM app_secrets`（`settings.rs:278-283`）扫描该表全部现存行，再与整个密钥环版本集合 `known`（含 active + `OLD_KEYS`）比较（`state.rs:1194-1211`）：因此**既只扫 active 表、不扫草稿/缓存表，又不会漏报仍引用旧 `key_version` 的行**，符合参考资料 `FuJiaBio商城-03-契约权限与回归.md:12` 与 AGENTS `:397` B3-3 口径。rev:L120-123、spec:L1020-1023、AC-RB07-02 ②③（spec:L1394）对这一边界写得正确，本意见不要求改动。
- **四处硬错误（SRE-T3）**：
  1. rev:L120 写「响应检查体输出 `active_key_version`/`missing_key_versions`」，spec:L584,L1020,L1132,L1394 写「体含 `active_key_version`/`missing_key_versions`」且声称「与现码 `state.rs:1172-1198` 行为一致」。实测基线这两个键只在 `tracing::warn!` 日志里（`state.rs:1213-1216`），基线测试也只断言**日志**含这两个字符串（`b3_settings_credentials.rs:2076-2090`）。HTTP 响应序列化类型 `Readiness` 是 `{status, checks:[{name,status,detail?}]}`（`crates/core/src/health.rs:17-22,52-66`），生产 `expose_detail=false` 时 secrets down 的 `detail` 固定为通用串「凭据密钥环不完整」（`state.rs:1218-1224`，`health.rs:38-40,79`）。按现 AC 写测试必红。
  2. spec:L1020 检查项名叫 `db`、`migrations`，现码实际名为 `database`、`schema`（`pg.rs:180,205`，`health.rs:42-46`）。
  3. spec:L1020 与 AC-RB02-01（spec:L1303）写「`schema_migrations.version = 34` 且无 dirty」：① 版本表结构为 `(version PRIMARY KEY, checksum, applied_at)`，每个迁移一行，**没有 `dirty` 列**（`migrate.rs:153-157`），写 `dirty` 条件会 SQL `42703`；② 单值/最大版本应写 `max(version)`；③ spec:L281 明确 `pg.rs:248` 版本比较逻辑不动，而该处是 `max(version) >= EXPECTED_SCHEMA_VERSION`（`pg.rs:241-255`）。这正是旧镜像（期望 30）在 DB 已到 34 后仍能 ready=200 完成滚动/回滚的依据（R5.1 步骤 3→5 与 R5.2 步骤 3 要求旧镜像 ready=200，spec:L1231-1233,L1252）。若照 L1020 改成 `=34`，旧镜像在 DB 34 时全部 readiness 503，滚动和回滚同时失效。
  4. spec:L191、L1020 要把栅栏模式放进 `/health/ready` 的 `fence` 检查项，但未定义其 `CheckStatus`。`Readiness::from_checks` 任一 `down` 即整体 down（`core/health.rs:51-66`），而 R5.1 步骤 6 明确要求 F1 仍 `on` 时所有实例 `/health/ready` 200（spec:L1234）。因此 `fence` 必须是**仅展示的 up 检查项（detail 带 mode）或独立非聚合字段**，绝不能因 `rolling`/`rollback` 判 down。

#### D. CSP/TLS 外部网关终止边界

- **结论：当前文本未落地，属于既有 B-02/P10 上线门禁在重写中的遗漏，不是新增范围。** 初审（`初审:L35-37,L316-318`）已确认仓库 Nginx 只 `listen 80`、无安全头、无 TLS 块，并拍板「HTTPS 终止在外部负载均衡/网关，给出 CSP/nosniff 部署要求」；v2 安全复评（`v2复评:L178,L312`）与安全接受方向均确认默认外部网关终止 TLS 并发安全头、只做上线证据门禁。
- 实测 v3.4 与 rev v1.3 全文中 `CSP`、`Content-Security-Policy`、`Strict-Transport-Security`、`HSTS`、`X-Content-Type-Options`、`nosniff`、`HTTPS 跳转`、`安全响应头` 命中均为 **0**。v3.4 只剩 P10 的「TLS 证书责任」（spec:L1515）与 D10 的「TLS 责任」（spec:L1496），没有说明谁下发 CSP/HSTS/nosniff、HTTP 是否 301/308 跳 HTTPS、外部网关到仓库 Nginx 的内网段是否明文及如何防公网直达 Nginx/app，也没有在 EVID-13②（spec:L1438）保留 `curl -I` 安全头证据。按现状签署后，运维在 P10 无法依据规格判定外部网关与仓库 Nginx 的责任分界和放行证据（SRE-T4-c）。

#### E. 可信代理与限流取址

- spec:L968 新增 `TRUSTED_PROXY_HOPS`（默认 `1`），AC-V4A-05（spec:L1385）测「单跳不可信代理与 `TRUSTED_PROXY_HOPS=1`」，E9 又规定「同 IP 60/min」（spec:L919）。
- 基线代码没有 `TRUSTED_PROXY_HOPS`、没有 XFF 限流实现，也没有 `ConnectInfo<SocketAddr>`（全仓 grep 0）；`server.rs:119` 是 `axum::serve(listener, app)`，未用 `into_make_service_with_connect_info` 注入 socket peer。规格 R7/R2 改动清单（spec:L1466-1471）未点名 `server.rs`/peer 提取改造。
- 若生产链是 `客户端 → 外部 TLS 网关 → 仓库 Nginx → app`，仓库 Nginx 用 `$proxy_add_x_forwarded_for`（`deploy/nginx/nginx.conf:36`）在已有 XFF 后追加网关地址，两级代理下固定默认 `HOPS=1` 若只信任直接 peer（Nginx），会把右侧不可信的外层网关 IP 当作限流客户端 IP——所有用户共享网关 IP 触发 30/min 全局拒绝服务；若算法相反又可能信到伪造的最左 XFF。必须在 P10 明确实际代理层数、右侧可信代理 CIDR/IP 列表与逐跳取值示例，配置仅放行上游代理访问 Nginx/app 端口（防绕过网关直连伪造 XFF），并补 `ConnectInfo` 装配（SRE-T4-e）。

### 3.2 滚动升级与回滚（对应条件 SRE-T5、SRE-T6）

- **可保留的主干**：F1 `rolling` 全配置写阻断、F2 `rollback` 仅放行 E2-V 且两者都不阻断 E15 回调和 GET/health（spec:L186-192）；先 F1 后迁移再滚动（spec:L1227-1233），F1 on 验 503、F1 off 后验 E0 410（spec:L1234-1235）；E2-V 单事务内 CAS `version+1`、置 `payment_source_mode='env'` 与 `online_pay_enabled=false`、同步草稿 `online_pay_enabled=false`、写审计并替换本机 holder（spec:L1245-1250），明确禁止「env 完整就保持 true」（spec:L1251），AC-RB01-02、AC-SNAP-04 覆盖（spec:L1295,L1337）。这些是正确基础。
- **必须修订的执行缺陷（SRE-T5/T6）**：
  1. **env 栅栏生效机制与旧镜像适用面**：`SETTINGS_WRITE_FENCE` 是部署 env，不提供后台 API（spec:L184），但 spec:L1235,L1261 允许「滚动/热加载生效」，全文未定义进程内如何热加载环境变量。R5.1 步骤 1（spec:L1229）在旧镜像尚在跑时就说「应用中间件同步生效」，旧镜像二进制没有栅栏中间件；步骤 7（spec:L1235）「滚动」置 off 期间新老实例/pods 会短暂一部分 on 一部分 off，单次负载均衡请求验 503 消失不能证明所有实例已 off。必须冻结唯一机制（网关原子 reload + 应用启动 env 滚动重启并逐实例直连探测，或明确实现文件/SIGHUP 热加载），明确旧镜像阶段只有网关能执行 F1/F2，并定义按方法+路径匹配的网关配置写闭集（含 E2-V 仅 F2 放行、响应 `Retry-After: 30` 与脱敏信封）和逐实例验证步骤。
  2. **回滚前置核对严重错位**：R5.2 第 1 步置 F2、第 2 步执行 E2-V 切 env、第 3 步退旧镜像（spec:L1244-1252），而「env 商户身份必须与 `locked_mch_id/locked_effective_appid` 相同，不同则禁止回切 env」却写在**第 4 步**（spec:L1253），同时写「回滚前核对」。若 env 身份不同，第 2、3 步已经造成错商户/错密钥回切，回调验签失败、在途单无法按正确身份处理。必须将身份、env 凭据完整性与挂载 PEM 文件可读性、APIv3 当前/previous 双解窗口、商户证书序列号与私钥匹配、回调 URL 检查全部前移到 F2/E2-V 之前的 **Step 0 只读预检**，预检失败不得执行 E2-V，只能走在线支付关闭止血路径。
  3. **旧镜像退款回调 env 误述**：spec:L1252 把 `PAYMENT_REFUND_NOTIFY_URL` 作为旧镜像回滚时的退款回调来源，但基线 `Config`/`PaymentFacade` 只读 `PAYMENT_NOTIFY_URL`（`config.rs:415`，`modules/payment.rs:251-259` 用 `strip_suffix("/order")` 拼 `/refund`，若不匹配则退回原 URL），旧二进制根本不读 `PAYMENT_REFUND_NOTIFY_URL`（它只在 spec:L708 本包新代码 env 模式中定义）。退旧镜像 runbook 必须写 `PAYMENT_NOTIFY_URL` 为规范 `.../wechatpay/order`（从而旧代码推出正确 `/refund`），并说明 `PAYMENT_REFUND_NOTIFY_URL` 仅对新代码 env 模式有效。
  4. **退镜像后收尾缺失与业务后果未写明**：E2-V 持久化 `online_pay_enabled=false`，旧镜像报价/支付方式直接读 `shop_settings.online_pay_enabled`（`customers.rs:129-145`，`quote.rs:244`），因此**回滚到旧镜像后在线支付仍是关闭状态**（仅 COD/线下可继续），规格只解释了不能保持 true（spec:L1251），却未明示「回滚完成的稳定态=在线支付关闭，重开须另走批准步骤」。同时 R5.2 从第 5 步缓存直接跳到第 6 步「缺陷修复后重新按 R5.1」（spec:L1257），缺少**旧镜像稳定后立即把网关/应用栅栏恢复为 `off` 并验证 shop/trade 非密写入**的步骤：若遗留 F2 `rollback`，旧镜像没有 E2-V 路由（404），网关又会按 F2 放行表把其余配置写全 503，等于永久锁死所有配置写。还要提醒：退到旧镜像并 fence=off 后，旧代码的 E0 `/shop` 支付段、`/miniprogram`、`/map` PUT 会恢复旧直写能力（410 收口只在新代码），运维不得未经审批用旧 PUT 重开在线支付。
  5. **E2-V 自身失败与授权人不可用**：回滚触发原因是「新镜像/新配置出现必须回退的缺陷」（spec:L1242），若缺陷恰好导致 E2-V 500、数据库写失败、holder 替换失败或会话鉴权异常，步骤 2 无备选路径。CAS 409（spec:L1246）后如何重读 `expected_version`、重试上限与审计也未写。P1 收尾后 `IMPL_GROUP` 已被撤码，`CUSTOMER_OWNER_GROUP` 持码（spec:L154-160），runbook 未写明回滚时由哪个已授权 Staff 账号执行 E2-V（及如何先查 E1 获取 `expected_version`，E1 权限见 spec:L1117）。需补授权执行人、超时与 409/5xx 停止条件，以及 **E2-V 不可用时的受控 break-glass 方案**（网关先阻断新在线支付发起，DBA/迁移角色单事务仅执行 `online_pay_enabled=false, version=version+1` 并写审计——必须同时 bump `version`，否则新代码 holder 在版本相等时按 spec:L740 继续用旧快照；不得改 `locked_*` 身份锁；随后再按预案退镜像/保持在线支付关闭）。
  6. **在途支付/退款新建未隔离**：F1/F2 只拒绝配置写，放行「业务运行时接口」（spec:L188-189），未明确在 F2 期间是否暂停新支付发起 `/orders/{order_no}/payments` 与渠道退款创建。新代码下单在事务提交后才做事务外 prepay（spec:L743-744），即共享锁已释放、E2-V 已把 `online_pay_enabled` 置 false 后，先前已捕获旧 DB lease 的在途请求仍可外呼 prepay；渠道退款外呼也在资金事务外（`modules/payment.rs:248-263`）。若不要求在 E2-V/退镜像前暂停并排空在途外呼（或在网关/应用设短暂支付发起维护窗口），回滚窗口内会并存新旧两条支付链路调用。需写明暂停、排空（查询/等待在途单进入终态或 unknown 对账）及放行条件。
  7. **E2-V 数据与契约细节互斥/欠定义**：
     - `settings_revisions` 有 `UNIQUE("group","revision_no")` 与 `UNIQUE(config_version,"group")`，`revision_no` 非空且 ≥1，`payload` 语义是完整非密发布值+秘密引用（spec:L373-385，含 L378、L388 约束说明）。E2-P 只写「各自递增的 `revision_no`」并把 `active_revision=draft_revision`（spec:L653）；E2-V 写「插 `settings_revisions`（payload 标记 source_mode=env 与强制关开关）」、把 `draft_revision+1`、`draft_dirty=true`，却**不写插入行的 `revision_no` 取值规则、不更新 `active_revision`、未声明 payload 是否为完整非密快照**（spec:L1247-1248）。后果：E2-V 后再 E2-P 可能撞 `UNIQUE(group,revision_no)`（23505）或出现 `active_revision` 指向与 revision 行不一致；E2-X「取最近一次 `settings_revisions.payload` 回置非密键」（spec:L611）若遇到只含 marker 的 payload 会把其他非密草稿字段丢成缺省。必须固定 `revision_no` 生成与 `active_revision` 指针不变量、完整 payload 形状，并用 AC/EVID-11 覆盖连续两次 E2-V、E2-V→E2-X、E2-V→E2-R→E2-P、E2-V→E2-P 无 23505。
     - `RevertEnvRequest` 在 JSON 花括号内写入 `Idempotency-Key 头`（spec:L1205，全文唯一这样写），易被当成 serde body 字段（与 `deny_unknown_fields`/必填头冲突）。应明确 body 闭集恰为 `expected_version, reason_code, confirm, current_password` 四键，`Idempotency-Key` 仅为 HTTP 请求头。
     - AC-E2V-01（spec:L1417）写「缺/错密码 → 422 `VALIDATION_FAILED`（details 三字段 reason=required/incorrect）」，直接违背 R1.2/V32-02 已冻结的非行级 `FieldError` **两键** `{field,reason}`、无 `index`（spec:L136，rev:L149）。同步修正 `confirm` 非 true 的 422 detail 机器码，使 E2-V 测试可唯一断言。
  8. **跨副本快照收敛与 E6 不可用**：holder 只在启动、本实例处理 E2-P/E2-V 提交后、本实例 E6 后替换（spec:L705）；除下单路径有版本比对重建（spec:L739-741）外，E15 回调、退款/查单、E11 登录、stable_token、报价没有统一的跨副本版本失效检查。spec:L1023/rev:L124 却要求对「多副本未收敛」仅告警而不影响 ready，正文既没有定义副本如何收敛（后台轮询周期/通知/请求前版本检查）、收敛 SLA、收敛指标，也没有告警规则。更关键的是 **E6 在 F1/F2 下被 503 拒绝**（spec:L188-189 明列 E6），栅栏期间运维无法用 E6 手动收敛各副本；P1 收尾后 SRE 本人也未必持 `settings.credentials.manage`。APIv3 轮换后旧 active key 在新代码里进入 previous 行，但其它副本旧 holder 仍拿它当 active，而微信已用新 APIv3 加密的回调打到旧副本就会解密失败。必须定义所有运行时消费者的版本检查/有界后台刷新（独立于 HTTP 栅栏）、单调替换防回退、跨副本收敛 SLA 与指标告警，并在 EVID-11/AC 中做双实例实测（轮换/回切后所有实例在 SLA 内用新快照，SLA 未收敛可告警但 E15 不得静默丢单）。
  9. **应急熔断 `PAYMENT_GATEWAY=disabled` 语义（SRE-T6）**：rev:L47,L186 称它是运维「紧急止血」开关，spec:L1488 D2 称其「最高优先」，但：
     - `PaymentLease`/`ConfigSnapshot`（spec:L664-699）没有 `gateway`/`gateway_kind`/出站熔断字段，`payment_ready`（spec:L709）与支付硬门禁 R3.4.5（spec:L829-835）完全不检查 `PAYMENT_GATEWAY`；它只在 env 模式装配来源列表中出现（spec:L707）。因此 DB 模式下「最高优先」没有落点。
     - 若直接按基线装配换成 `DisabledGateway`（`server.rs:18-30`），它确实让 prepay 返回 422（`local.rs:338-357`），但 `verify_and_decrypt` 恒返回 `AuthRequired` → **回调 401**（`local.rs:374-380`），`query` 返回**伪造的 Pending 且无 transaction_id**（`local.rs:360-371`）。真实用户已付款后回调全部 401、主动查单又假 Pending，会把「停止新收款」扩大成「资金状态无法入账/对账」；且改 env 需要重启进程，未写传播与验证方式。
     - 必须区分**出站收款/退款发起熔断**（阻断新 prepay 与新渠道退款外呼，保留当前有效凭据的 E15 验签解密入账、E14/退款查询与对账能力）与「完整禁用渠道（含回调 401）」，并把最高优先级门禁写进 DB/env 两种 `source_mode` 的统一快照或明确全局配置检查与 R3.4.5/退款发起前置，定义生效方式、指标与回切验证 AC。

### 3.3 迁移、断言、备份与 rewrap/PITR（对应条件 SRE-T1、T2、T3、T8）

#### A. 0031–0034 升级/回退路径与旧镜像兼容

- 仓库规则与参考资料规定已合并迁移不回改、编号不复用（`FuJiaBio商城-03-契约权限与回归.md:9`），`b2b-migrate` 也只有 `apply_dir` 前向逻辑（`migrate.rs:108-142`，`bin/migrate.rs:38-44`），没有 down 命令。因此回退路径采用「**DB 留在 34，回退应用镜像/配置**」是合理方向，前提是 0031–0034 对旧二进制真正向后兼容；spec:L1231、L1233 也明确宣称「加性/双写兼容、兼容旧镜像」。逐迁移核验：
  - **0031**：`app_secrets` name CHECK 从 4 名扩为 6 名（旧代码只写原 4 名，兼容）；收回 `b2b_ro` 基表 SELECT 改授 `app_secrets_meta` 视图（spec:L240-258，运行 app 使用继承 `b2b_app` 的 `b2b_login`，不受 `b2b_ro` 收权影响；但 DBA/只读排查手册必须改用 meta 视图查元数据，不能再按旧习惯查 `b2b_ro.app_secrets`）。
  - **0032**：`shop_settings` 新列均有非空默认（spec:L294-311），`payments.config_version` 可空（spec:L422），新表独立，旧代码显式列清单查询不受新列影响，兼容。
  - **0033：不兼容（阻断）**。`scene_key` 先加可空列、回填、随后 `SET NOT NULL`，**没有 `DEFAULT`、没有触发器**（spec:L438-456）：
    - **确定性 CI 必红**：终态 verify 固定列表在 `ci.yml:291` 会于迁移到 34 后执行 `migrations/verify/0003_catalog_pricing_assert.sql`。该文件 T4a/T4b/T4c（`0003_catalog_pricing_assert.sql:113-126`，事务结束 ROLLBACK，见 `:11,18`）三条 INSERT 均只写 `(token, salesperson_identity_id, share_target)` 不写 `scene_key`，分别期望 SQLSTATE `'00000'`、`'23505'`、`'23514'`；在 `scene_key NOT NULL` 无默认值下 T4a 直接 23502（期望 00000），断言整体非零退出。规格只列了改写 `0025` 终态 assert（spec:L272-277），完全没提 `0003` 终态 assert 会因 0033 失败。
    - **旧镜像与新旧混合窗口写失败**：旧代码创建邀请 SQL（`crates/adapters/src/repositories/customers.rs:1192-1195`）也不写 `scene_key`。在 R5.1 步骤 3 已迁 0033、步骤 5 尚未滚动完的旧实例窗口，以及 R5.2 退旧镜像后的长期运行期，任何新建邀请都报 23502。F1 只挡配置写，挡不住业务员邀请创建。
    - **既有 Rust 测试夹具失败**：`crates/app/tests/customer_security.rs:2106-2107` 同样 INSERT 省略 `scene_key`，真库跑旧夹具即失败。
    - **迁移后新邀请写入契约缺失**：0033 只回填迁移时点存量行；新代码后续新建邀请如何生成 22 字符 `scene_key`、如何处理 `uq_salesperson_invites_scene_key` 23505 冲突重试、同时继续生成 `token`（`token text NOT NULL UNIQUE` 在 `0003_customer_catalog_pricing.sql:71`，E13 旧 token 解析入口仍保留，spec:L920,L1133）在 R3.7（spec:L910-950）完全未写。只加 `scene_key` 不写 `token` 会撞 `token` 23502；只照旧写 `token` 会撞 `scene_key` 约束。
  - **0033 锁风险**：`SET NOT NULL`、普通 `ADD CHECK`（非 `NOT VALID`）、非并发 `CREATE UNIQUE INDEX` 在事务内执行（spec:L450-456,L461）。虽然自认「邀请表数据量小」，但上线前没有生产行数阈值、锁等待上限和超时中止动作；F1 又放行邀请业务读写，可能阻塞业务事务。
  - **0034**：新表、独立授权，不影响旧代码，兼容（spec:L505-530）。
- 迁移回退须写明：**不回退/删除已合并迁移文件、不改 `schema_migrations` checksum、不为退镜像执行逆向 DROP**；通过恢复旧代码兼容不变量使 DB 34 可由旧镜像安全读写（SRE-T1）。

#### B. 0031/0025 断言、CI 阶段模板与 SQL 执行角色（SRE-T2）

- **0025 双 assert 方案通过**：终态 `0025_admin_settings_and_secrets_assert.sql` 当前在 `:200-206` 断言 `b2b_ro` 有 `app_secrets` SELECT，整文件 `BEGIN…ROLLBACK`（`:226`），改终态期望为 false + meta 视图断言正确；`0025_upgrade_assert.sql:16-23` 断言 1..25 行与版本串，只在升级到 25 的阶段跑，保留历史语义正确（spec:L276-277，AC-RB02-05 spec:L1307，rev:L173-174）。
- **0031 终态断言伪 SQL 恒假**：spec:L264 写 `SELECT count(*) = 6 FROM pg_constraint WHERE conrelid='app_secrets'::regclass AND conname='app_secrets_name_check' AND ...`。同一关系上同名约束在 `pg_constraint` 至多一行，`count(*)` 结果只能是 0 或 1，**永远不等于 6**；6 个 `LIKE '%...%'` 也只能查子串存在，不能排除额外第 7 个名称。必须改为对唯一行的 `pg_get_constraintdef` 做 6 个精确枚举值的布尔 `AND` 加闭集完整性校验（或规范化后精确等值比较/`CHECK` 解析断言）。
- **把可变权限状态写进可重跑终态不变量（必冲突）**：
  - spec:L160、L267 要求 0031 **终态** assert 包含 `NOT EXISTS (permission_groups 含 settings.credentials.manage)`。
  - 但 runbook 在 R5.1 步骤 4（spec:L1232）就会给 `IMPL_GROUP` 授予该码，R1.3 又允许 `CUSTOMER_OWNER_GROUP` 长期持有（spec:L147,L154-161），R5.1 步骤 3（spec:L1231）、R5.2 步骤 5/6（spec:L1256-1257）要求重跑终态 verify assert。只要授权已发生，终态 assert 必失败。
  - 另外 M1-4（spec:L1456）写「M1-4（签字后）P1 首次带外授权……运维按 R1.3 授予」，把**首次授权执行**放在 M1（远早于 0031 迁移和 M4 R5.1 步骤 4），与 R5.1 步骤 4 直接冲突：若在 M1 真执行了授权 SQL，M4 迁完 0031 跑终态 assert 必红。
  - 修正原则：把「迁移初始不回填权限码」仅放在 **`0031_upgrade_assert.sql`（升级 job 刚迁完 0031 阶段）及生产 P1 首次授权前的一次性前置检查**；可重复执行的终态 assert 只校验 schema/约束/ACL 与「迁移自身不回填」不可混淆的对象不变量（或明确终态 assert 不在带外授权后重跑，但 runbook 已要求重跑，故推荐前一种）。M1-4 改为只准备/核验组 ID、名单与脚本参数，首次 SQL 授权统一在 0031 迁移及预授权检查通过后的 R5.1 步骤 4 执行（或明确唯一时点，禁止两处各自首次）。
- **CI 升级模板落地细节**：`ci.yml` 0030 阶段使用独立目录 `/tmp/migrations-0030-real`（只拷到 `0030_*.sql`，`ci.yml:1300-1303`），0031–0034 插在 `ci.yml:1332` 之后是对的（spec:L283，rev:L174）。但模板只写「只执行对应迁移」，未写明每阶段须建立累积目录 `/tmp/migrations-00NN-real`（包含 `0001..00NN` 迁移 SQL，通过 `MIGRATIONS_DIR` 传入，在同一 `UPGRADE_URL` 前序阶段库上只应用新增的第 NN 个迁移）。若复用 `migrations-0030-real`，0031 输出 `执行 []`；若目录只放 `0031_*.sql`，`schema_migrations` 缺 1..30 行。另需把占位明确为四位文件名 `0031_upgrade_assert.sql`～`0034_upgrade_assert.sql`（安全终验 S-2，`安全终验:L74`）、非补零数字版本 `执行 \[31\]` 与完整逗号串 `'1,2,...,31'`（现 `ci.yml:1322-1326` 格式），不能照字面执行 `'1..NN'`。
- **SET ROLE 生产证据的执行身份**：spec:L1273 写「超级用户/属主会话」执行 `SET LOCAL ROLE b2b_ro` 且 SET ROLE 必须成功（rev:L176 写超级用户会话）。在 PostgreSQL 中，**表属主身份本身不授予切换到另一角色的成员资格**。角色引导脚本把 `b2b_migrator` 设为 `NOINHERIT`，只 `GRANT b2b_app TO b2b_migrator WITH ADMIN OPTION`，没有授予 `b2b_ro`（`deploy/postgres/10_bootstrap_roles.sh:43-45`），因此 `b2b_migrator` 执行 `SET ROLE b2b_ro` 会失败。生产 ACL 负向证据必须指定：由数据库超级用户，或由显式被授予目标角色成员资格的专用受控核验角色（用完回收）执行，并把 `SET ROLE` 单独执行成功作为前置证据（rev:L176 的防误判原则保留）。R5.1 步骤 3 的 verify assert 同理须指定执行账号（含负向 `SET ROLE` 的 assert 需上述角色权限，不能默认拿应用 `DATABASE_URL` 的 `b2b_login` 跑全套迁移 verify；`b2b_login` 只能查 `schema_migrations` 不能做 DBA ACL 测试）。
- **迁移器真实原子性/并发边界**：spec:L219、L461 和 R5.1 spec:L1231 宣称「单迁移单事务」。但 `migrate.rs:192-210` 先 `sqlx::raw_sql(sql)` 执行文件内自带的 `BEGIN;...COMMIT;`，随后**另发一条独立 query** `INSERT INTO schema_migrations`；迁移 DDL 的 COMMIT 与版本台账 INSERT 不在同一事务内，崩溃窗口会留下「DDL 已提交、版本未登记」状态，直接重跑非幂等 DDL 会再失败。且执行器源码明确声明「没有 advisory lock，多实例同时执行靠主键冲突兜底」（`migrate.rs:27-28`）。规格未要求改造执行器却在回滚/恢复中指导重跑（spec:L1256-1257）。需二选一写清：改造迁移器把单迁移 SQL（去掉文件外层 BEGIN/COMMIT）与 `schema_migrations` INSERT 放进同一 `sqlx` 事务并以 `SET LOCAL ROLE` 执行；或明确修正文案、规定生产迁移**单执行者部署锁**及异常中断后先核对对象与 `schema_migrations`、禁止盲目重跑的处置步骤。R5.1 spec:L1231 的「与 `EXPECTED_SCHEMA_VERSION=34`」也应写明是二进制编译常量/CI 单测核对（`migrate.rs:39,350-352`），数据库侧核对 `count(*)=34` 且版本串完整 `1..34`，不是 SQL 里的 `schema_migrations.version` 标量。

#### C. 主密钥 rewrap 与 `wx_token_cache`（SRE-T8 前半）

- **通过项**：rev:L111-115 与 C3（rev:L168）规定 `--include-drafts` 默认开启、只跑 active 时草稿表非空即拒绝、`wx_token_cache` 不需 rewrap、删旧钥前隔离库恢复演练→rewrap→双表非 active `key_version` 计数为 0→readiness secrets up 与抽样解密/功能验证→才从 `OLD_KEYS` 移除旧版本并滚动重启，以及 EVID-14 独立证据（spec:L1439）均正确。`wx_token_cache` 可丢弃、指纹绑定、解不开按 miss（rev:L102，spec:L941-946）、TRUNCATE 只能由表属主/超级用户而 `b2b_app` 仅有 DELETE（spec:L548,L1255）也已写清。
- **需补齐的可执行顺序（rev:L111-115、spec:L1439）**：
  1. **先全实例切新 active key 环再 rewrap**：rev:L115 的删除顺序缺少前置步骤——生成并保管新密钥版本 N，把部署侧 active 设为 `APP_SECRETS_MASTER_KEY=<新钥>` + `APP_SECRETS_MASTER_KEY_VERSION=N`，同时把旧版本密钥保留在 `APP_SECRETS_OLD_KEYS`，并将**所有应用实例滚动重启/确认已加载新密钥环**后再运行 rewrap。若只给工具传 `--target-key-version N` 而运行中的应用仍以旧版本 N-1 为 active，rewrap 后应用继续写出 N-1 密文，「非 active 计数=0」会再次变成非零，删旧钥即解密失败。明确 `:active` 在计数 SQL 中就是参数 N 且断言等于当前部署 active version。
  2. **执行窗口与并发写隔离**：明确 rewrap 在 F1 `rolling`（阻断 E2-D/E2-P/E-IMP 等秘密写，spec:L188）窗口或等价写静默窗口内执行；定义批次事务边界、行级锁/CAS（如 `FOR UPDATE SKIP LOCKED` 或按 `key_version,nonce` 条件更新）、`--batch` 默认值/上限、失败续跑幂等性、单行失败是否整批回滚，确保不覆盖并发新写也不重复加密同一密文。每行重新生成 12 字节随机 nonce，AAD 严格按 active `name` 或草稿 `(group,field)` 固定常量各自保持不变（不得跨域互换，沿用 rev:L84-96）。
  3. **二进制与连接角色**：基线 `crates/app/Cargo.toml:10-16` 只有 `b2b-app` 与 `b2b-migrate` 两个 bin，仓库唯一 bin 源文件是 `src/bin/migrate.rs`，`secrets` 命令尚不存在。规格须把它登记为本包必交付的明确 bin/package/容器路径（如 `b2b-secrets` 或 `secrets` 的 `src/bin` 路径及镜像内安装位置），写明运行所需 env（`DATABASE_URL` 或显式只读/读写连接串来源、密钥环 env，严禁命令行明文参数进 `ps`/shell history）与数据库权限（双表 SELECT/UPDATE 所需列；`--truncate-token-cache` 若用 TRUNCATE 需表属主/`b2b_migrator` 连接，普通 `b2b_app` 不够，见 spec:L548）。`--dry-run` 输出只能含计数/版本分布/可解密性布尔摘要，不含明文、密文或可字典验证哈希。
  4. EVID-14（spec:L1439）补充：全实例 active version 已切 N 的证据、rewrap 运行前后版本分布 SQL、续跑/部分失败幂等用例、旧钥移出 `OLD_KEYS` 后跨实例抽样解密与 E2-D/E2-P 新写功能验证。

#### D. PITR 复原后处理（SRE-T8 后半，资金高风险）

- **已写清部分**：主密钥环/幂等 HMAC 与 DB 备份/WAL 异介质、异桶、异审批且备份加密（rev:L116,C4 L169）；PITR 后重录恢复点之后变更过的凭据、`TRUNCATE` 令牌缓存、必要时前向迁移 0031–0034、verify、固定签名向量与小额验证后再放流量（rev:L125，spec:L1256,L1440）。`wx_sun_code_cache` 首版统一截断在 spec:L1256 已写明。
- **关键缺口（按现 runbook 执行会产生资金风险或无法执行）**：
  1. **恢复后在线支付可能立即自动打开**：PITR 把 `shop_settings` 恢复到过去时点，若恢复点 `online_pay_enabled=true` 且 `payment_source_mode` 为 db/env，rev:L125 与 spec:L1256 只写「核对 `config_version`/`payment_source_mode`」，**均未要求强制 `online_pay_enabled=false` 和出站支付关闭**。一旦把旧主密钥版本加回 keyring 使 readiness 变 200 并启动应用，流量就会带着回退过的配置直接开放真实支付，早于凭据重录与对账。必须在应用连接恢复库/放流量前就把数据库行置为 `online_pay_enabled=false`（含 version bump）并在网关/进程层保持出站支付维护关闭，直至全部恢复验收通过。
  2. **缺停写、隔离与防双主切换**：未规定恢复期间停止应用实例、outbox worker、超时关单/导出等后台任务，未规定隔离旧主库写入/防止旧连接池继续写旧库造成双主分裂，也未规定 `DATABASE_URL`/连接端点切换与逐实例确认连到恢复库的步骤。
  3. **缺恢复点之后真实微信资金/退款对账（资金红线）**：DB PITR 只能回退数据库，**不能撤销恢复点之后在商户平台已经发生的扣款或退款**。恢复后的 DB 会丢失恢复点后已 `succeeded` 的 `payments` 入账或已完成的 `refunds` 状态，甚至丢失相关 `payments` 行。若在核对商户平台交易/退款流水并修复本地资金账之前重启业务或放客户重试支付/退款，会发生重复扣款、重复退款或漏记已收款。EVID-15 与 runbook 必须加入：按恢复点时间窗从微信支付/退款查询与商户平台账单拉取真实流水，逐笔核对 `out_trade_no`/`out_refund_no`/`transaction_id`，用既有受控资金事务（R5 `synchronous_commit=on` 原则，`AGENTS.md:166`）补记/修复状态；对账完成前保持在线支付与渠道退款发起关闭。同时处理 PITR 回退导致的 `outbox_events` 重复投递风险，确认外部副作用去重后再启动 worker。
  4. **误把「幂等」列入可重建缓存**：rev:L169 写「`TRUNCATE wx_token_cache` 与太阳码/幂等等可重建缓存」，字面上把**幂等**与可重建缓存并列。`idempotency_keys` 是保存 24h 请求摘要与首次响应的持久去重表（spec:L194-213），不是缓存；PITR 本身已经回退了恢复点之后的幂等行，若运维再按这句去 TRUNCATE，会破坏恢复点之前仍有效的去重保护，重放请求可能重复执行退款或配置变更。必须在 rev:L169 与 spec:L1256 明确：**只允许 TRUNCATE `wx_token_cache` 与 `wx_sun_code_cache`（指定属主/迁移角色连接）；严禁 TRUNCATE `idempotency_keys`**，并规定对恢复点之后原始提交的写请求如何阻断客户端盲目重放与人工对账。
  5. **密钥环与权限也被 PITR 回退，导致运维无法自救**：恢复库里的 `app_secrets`/`app_secret_drafts` 行若是恢复点之后的版本不重要，但恢复点时刻存在的 `key_version` 若已从当前 `OLD_KEYS` 移除，readiness 会一直 503；rev:L125 要求 readiness 验通过后才放流量，却没写先从离线密钥备份恢复这些历史主密钥版本进密钥环。同样，PITR 会把 `permission_groups.permissions` 与 `principal_auth_version` 回退，P1 收尾后原本持 `settings.credentials.manage` 的 `CUSTOMER_OWNER_GROUP` 在恢复库里可能又失去该码，导致 E2-D/E2-P 重录凭据返回 403，而 E2-V/E6 也不能代替凭据重录。runbook 必须写明：恢复启动前先把恢复点所需的全部历史 `key_version` 从离线密钥保管恢复进 keyring；检查恢复后的权限组状态，必要时按 R1.3 受控带外 SQL 临时授予运维/客户负责人组并 bump，凭据重录完成后再按 R1.3-4 收回并审计。
  6. **顺序闭环与 AC/EVID**：把步骤固定为「隔离恢复目标与告警 → 阻断旧主写入并停应用/workers/出站支付 → 强制恢复库 `online_pay_enabled=false` + version bump → 恢复完整密钥环与受控权限 → 必要时前向迁移 0031–0034 与 verify（含 T1/T2 修正）→ `TRUNCATE` 两张指定缓存 → 按 E2-D/E2-P 重录恢复点后变更凭据、核对 `config_version`/`payment_source_mode` 与 active 解密 → 微信资金/退款流水与 outbox 对账 → 固定签名向量、E15 回调与受控 0.01 小额验证 → 客户负责人组权限复核与临时权限收回 → 显式审批开启在线支付并撤维护」。以上全部写入 rev §5-6/§7-C4、spec R5.2-5、EVID-15（spec:L1440），演练必须在生产上线窗口前完成（spec:L1475 的 M4-1 位置正确，予以保留）。

### 3.4 上线门禁 P10 / P11（对应条件 SRE-T2、SRE-T7）

- **「门禁而非编码前置」定位：通过。** spec:L1515（P10）与 L1516（P11）明确标「上线门禁，不阻塞 M1–M3 编码」，spec:L1237 步骤 9 标「上线门禁不阻塞编码」，D10（spec:L1496）与 D12（spec:L1498）一致；与 `v2复评:L312-313` 完全同方向。P10/P11 的真实环境参数、域名、出口 IP、证书、商户号、联调窗口**不应**成为本次签署或编码开工的新增前置。
- **但作为上线门禁本身的执行设计需修四处（SRE-T7）**：
  1. **交叉引用错误与 P10 时点倒置**：D10（spec:L1496）把 P10 指向 `R9.2`，而 R9.2（spec:L1518-1525）是 0400 兜底决策；P10 在 R9.1-4（spec:L1515）。R7.4-2（spec:L1476）要求先完整执行 R5.1 顺序①–⑧（含步骤 2 注入正式 `PUBLIC_BASE_URL`、步骤 7 解栅栏、步骤 8 录回调并发布），随后 R7.4-3（spec:L1477）才写「P10 域名/TLS/出口 IP 核对；P11…」。但步骤 2 已经消费正式域名，步骤 8 的 canonical 回调校验又依赖它，解栅栏后配置写也已开放。应把 P10 的**完成时点**定在 M4 生产部署窗口之前（R5.1 步骤 1/2 之前，M1–M3 编码完成后即可并行准备），R7.4-3 只保留结果复核/留证引用。P10 内容还应补齐安全终验/历史基线要求的 `APP_ENV=production`、官方 `PAYMENT_API_BASE`（现码生产只许官方域名，`config.rs:430-445`）、`PAYMENT_GATEWAY` 当前值、可信代理拓扑与 `TRUSTED_PROXY_HOPS`、应用/入口端口直连限制，以及 SRE-T4 的 TLS/CSP/HSTS/nosniff 与 `curl -I` 证据归属 EVID-13②。
  2. **P11 判据被稀释且前后不一**：`v2复评:L313` 与 D12（spec:L1498）、R7.4-3（spec:L1477）的用户目标口径是**真实商户 0.01 元支付与退款**；但 R5.1 步骤 9 写成「沙箱或真实小额」（spec:L1237），R1.3 写「真实或沙箱」（spec:L153），R9.1 写「真实/沙箱…0.01 元」（spec:L1516），EVID-13② 写「沙箱/真实商户小额」（spec:L1438）。沙箱测试或任意金额「小额」不能等价替代真实商户 1 分（0.01 元）资金链路与真实回调联调。须统一为：**P11 正式门禁=真实微信商户号下 0.01 元（1 分）支付→查单（E14）→支付回调（E15）→退款→退款查询/退款回调，核对金额分、`payments.config_version`、交易/退款状态、幂等与审计；沙箱/桩只作前置自测，不替代 P11 正式放行**。未完成 P11 前构建与运行状态必须如实标「真实收款未验证」（`v2复评:L313`）。
  3. **首绑开关前置与 P11 开启步骤断裂、开放顺序倒置**：
     - 首绑 E2-P 的硬前置是 `shop_settings.online_pay_enabled=false`（spec:L722，AC-RB04-03 `spec:L1345`），所以 R5.1 步骤 8 首绑发布必然保持店铺在线支付 `false`。
     - R5.1 步骤 9 P11 却直接写「建档审核+双开关→下单…」（spec:L1237，需要店铺与客户 `online_pay_enabled` 同时为 true，spec:L832,L1011），中间**缺少一次明确的 E2-P payment 发布把店铺 `online_pay_enabled` 改为 `true`**；步骤 7 已把栅栏 off 开放配置写，步骤 8 又发布支付配置，直到步骤 9 才验证真实链路，未写「P11 未通过前不对普通客户开放真实收款」的流量隔离与 P11 失败回关路径。
     - 需改成明确顺序：P10 通过 → F1 发布迁移与滚动 → 首绑发布保持店铺 `online_pay_enabled=false`（spec:L1236）→ 进入受控 P11 窗口（限定专用测试客户 `customers.online_pay_enabled=true` 并确认/暂时隔离非测试客户，或声明在线支付维护窗口）→ 经 E2-P 显式开启店铺 `online_pay_enabled`（密码、幂等、attestations 与版本 CAS 同常规发布）→ 执行真实 0.01 元全链路 P11 → **失败**：立即经 E2-P（若已切 env 则按预案）将 `online_pay_enabled=false` 回关、验证支付发起被拒、保持真实收款关闭并终止 P1 收尾/上线放行，按 R5.2 处理；**通过**：按上线批准范围放开目标客户开关/结束维护窗口，再执行下一步权限收尾。回关操作本身不得依赖被测出故障的 E2-P 单路径（见 T5 受控 break-glass）。
  4. **P1 授权/收尾步骤缺客户负责人组授予**：R1.3 要求先让 `CUSTOMER_OWNER_GROUP` 持码并完成验收，收尾事务第 1 步检查它仍持码，否则中止（spec:L153-155）；但 R5.1 步骤 4 只写了授予 `IMPL_GROUP`（spec:L1232），步骤 10 直接做收尾并写「客户负责人组持码」（spec:L1238），没有在哪一步授予 `CUSTOMER_OWNER_GROUP`。按现步骤若客户组原本未持码，收尾事务会因前置检查直接中止。须在 P11 通过后、R1.3-4 收尾事务之前插入明确的 `CUSTOMER_OWNER_GROUP` 带外授权、成员会话 bump 与持有验证步骤（授权脚本同样单事务、写 `permission.change` 审计，权限字符串与真实组成员核验）。同时按 SRE-T2 消除 M1-4（spec:L1456）与 R5.1-4（spec:L1232）两个「首次授权」时点冲突。

### 3.5 运维侧不可执行或需补充步骤的归纳

除上述已映射到 `SRE-T1`～`SRE-T8` 的文本修订外，以下属于**生产运行环境/组织执行条件**，不要求把真实域名、真实 IP 或密钥写进规格正文，但必须在上线单中逐项打勾留证（详见 §5）：

- 外部网关与仓库 Nginx 的实际链路归属、配置变更权限与回退配置版本（外部网关 TLS/安全头/栅栏路由规则、`deploy/nginx/nginx.conf` 若被穿透时的防绕过）。
- 真实 Prometheus 抓取 `METRICS_BIND_ADDR`、Alertmanager 与值班接收渠道替换 `oncall-placeholder`，以及 DB/日志告警通道（参考资料 `docs/G5-5-监控与告警运维手册.md:16,140-144` 明确当前未接入）。
- 生产物理基础备份 + 连续 WAL 归档与异地保管、保留周期（P7，`spec:L1529` 说默认不阻塞编码）和可恢复性证据；仓库 compose 仅是样例且无 WAL 归档参数（`deploy/docker-compose.yml:1-2,11-29`），不能把样例 compose 当成已具备 PITR。
- 回滚授权人（P1 收尾后为客户负责人组成员或按受控流程临时授权）、数据库 DBA/超级用户联络人、变更窗口、停止条件与业务方知情（退旧镜像期间在线支付为关闭态，见 T5）。

---

## 4. 运维签署条件（全部须并入正文升版；`SRE-T1`～`SRE-T8`）

> 生效规则（再确认）：以下 8 项是修订书 §1.2-2 的签署前置文本修订条件，不是「先签当前 v3.4/v1.3、上线前再补」的运维附注。作者将每一项落入对应 md 正文、升版并生成新 sidecar 后，LEO、安全、运维三方须对新版新哈希重新作出「同意」，再按 §6.4 在 M1-0 合入 `AGENTS.md`。落地验收只挂接既有 AC 与 EVID-01～15（允许在既有 AC 下增加子用例，不新增 EVID 编号，不建平行 C 清单）。

### SRE-T1　0033 `scene_key` expand/contract、新旧代码写入契约与锁保护

- **修订位置**：spec R2.3.1（L435-461）、R2.3.4（L498-503）、R3.7.1（L910-914）、R5.1 步骤 3/5（L1231,L1233）、AC-SUN2-01（L1401）、AC-RB02-01（L1303）。
- **必须写入正文的规则**：
  1. 0033 在保留 `scene_key` 非空与 22 字符 CHECK/唯一索引的同时，对省略 `scene_key` 的旧式 INSERT 必须能自动生成合法 `scene_key`（可选方案：列 `DEFAULT` 使用与 L442 完全相同的 16 随机字节 base64url 去 `=`、`+→-`、`/→_` 的表达式；或 `BEFORE INSERT` 触发器仅在 `NEW.scene_key IS NULL` 时填充）。以「旧代码原样 INSERT 与 `0003_catalog_pricing_assert.sql` T4a/T4b/T4c 原样在 DB 34 上全部通过」为硬不变量；若作者选择延期 `SET NOT NULL` 到后续版本，也须给出同等旧写兼容与阶段 assert 结果，不能只改文字声明兼容。
  2. 明确修改邀请创建持久层/用例（基线 `crates/adapters/src/repositories/customers.rs:1181-1215`）：新代码每次创建邀请**同时**写入既有 `token`（供 E13 旧入口，spec:L920,L1133）与新 `scene_key`；`scene_key` 生成规则与迁移回填一致，`uq_salesperson_invites_scene_key` 23505 冲突有界重试（明确次数上限、事务回滚后重生成，不跨客户复用）；`0003` 终态 assert 与 `customer_security.rs:2106` 等基线夹具要么在 DB 默认生成机制下无需改动即通过，要么明确属「新代码测试夹具适配」并区分不可改的 `0003_upgrade_assert.sql` 历史语义。
  3. 0033 上线前预检 `salesperson_invites` 行数与重复/格式检查耗时；DDL 设置显式 `lock_timeout` 与失败中止处理，超出批准阈值即中止窗口（不得因 F1 就假设邀请表无并发业务写）。EVID-02/EVID-11 记录「0033 后旧镜像二进制 INSERT 邀请成功、新旧混跑及回退旧镜像后邀请创建成功、0003 终态 assert 全绿」真库证据。

### SRE-T2　0031/0025/CI 断言、角色权限与 P1 首次授权时点唯一化

- **修订位置**：spec R1.3（L149-160）、R2.1.4（L262-270）、R2.1.5（L272-277）、R2.1.6（L281-283）、R5.1 步骤 3/4（L1231-1232）、R5.2 步骤 5/6（L1256-1257）、R6.1（L1272-1273）、AC-RB02-01/05、AC-CI-01（L1303,L1307-1308）、R7.1 M1-4（L1456）；rev C5（rev:L173-176）。
- **必须写入正文的规则**：
  1. 修正 spec:L264 恒假 `count(*)=6`：对 `app_secrets_name_check` 唯一约束行断言 6 个名称均出现**且闭集外名称不存在**（给出可执行的 DO/`pg_temp` 断言模式，不能只有示意 SQL 字面 `count(*)=6`）。0031–0034 所有终态 assert 保持可重复执行幂等，写清事务 `ROLLBACK` 清理测试行与所需执行角色。
  2. 把「无任何组持 `settings.credentials.manage`」从可重跑的 0031 **终态** assert 移出，仅保留在 `0031_upgrade_assert.sql`（CI 升级 job 在版本 31 刚迁完、未授权时运行）和生产 P1 首次带外授权脚本的前置检查中；终态 assert 只断言对象/约束/ACL 等持久结构不变量。若确需在生产库跑不含权限项的对象终态 assert，写清命令子集。
  3. 统一 P1 首次授权时点：M1-4（spec:L1456）改为只核验/冻结 `IMPL_GROUP`、`CUSTOMER_OWNER_GROUP` 的组 ID/成员名单与受控脚本参数（不执行授权 SQL），首次实际 SQL 授予 `IMPL_GROUP` 只在 R5.1 步骤 4（0031 迁移与升级/预授权检查通过之后）执行；若 LEO 选择其他唯一时点，须同步删除另一处「首次授权」动作，保证终态结构与授权状态不再互斥。
  4. CI 升级阶段模板写明：在第 NN-1 阶段同一 `UPGRADE_URL` 库上建立包含 `0001..00NN` 的累积目录 `/tmp/migrations-00NN-real`（如 0031 阶段为 `/tmp/migrations-0031-real`）并设 `MIGRATIONS_DIR` 执行，使本次只应用第 NN 个迁移；断言使用非补零十进制迁移号，例如 0031 阶段为 `grep '执行 \[31\]'`（0032–0034 对应 `\[32\]`～`\[34\]`）、完整逗号串版本 `'1,2,3,...,31'`（展开写全所有整数）及四位文件名 `migrations/verify/0031_upgrade_assert.sql`～`migrations/verify/0034_upgrade_assert.sql`（禁止臆造 `0030_future_upgrade_assert.sql`）。吸收安全终验 S-1/S-2（`安全终验:L73-74`）提示，修正 spec:L283 段首旧括号行号 `1324-1328`/`1199-1201` 以免 CI 编写误读。
  5. 生产运行 verify 与 `SET ROLE` 证据角色写清：迁移/对象检查由 `b2b_migrator`（或属主/DBA）执行；含 `SET LOCAL ROLE b2b_ro` 等切换的负向脚本只能由**超级用户或显式具有目标角色成员资格的受控核验角色**执行，且把 `SET ROLE` 成功作为独立前置断言；删除「属主会话天然可 SET ROLE」的暗示，注明基线 `b2b_migrator` 未被授 `b2b_ro`（`10_bootstrap_roles.sh:43-45`）。R5.1 步骤 3 把「`EXPECTED_SCHEMA_VERSION=34`」写为候选二进制常量/CI 断言核对，数据库侧写 `SELECT count(*), max(version)`/`string_agg` 验证 `1..34` 完整无缺口，禁止写不存在列 `dirty`（与 T3 同步）。
  6. 对迁移器 `migrate.rs:192-210` 的「文件内 COMMIT 后才 INSERT `schema_migrations`」和 `migrate.rs:27-28`「无 advisory lock」作明确处置：要么在本包修复执行器使 DDL 与版本登记同事务并加迁移互斥锁；要么把 spec:L219/L461/L1231 的「单迁移单事务」改为符合实现的真实边界，并在 R5.1/恢复 runbook 写明生产迁移**单执行者部署锁**、超时/断连后先核对对象与 `schema_migrations`、禁止未核查直接重跑非幂等迁移。EVID-02/EVID-12 收录上述 CI/真库结果。

### SRE-T3　readiness 契约与现码/回滚一致（保留 active secrets 判定规则）

- **修订位置**：rev §5-1（rev:L120）与 §5-5（rev:L124）；spec R1.5（L191）、R2.6.2（L584）、R3.9（L1017-1024）、R4.1 E12（L1132）、AC-RB02-01（L1303）、AC-RB07-02/03（L1394-1395）、EVID-13②（L1438）。
- **必须写入正文的规则**：
  1. 保留 rev:L120-123/spec:L1021-1023 的 secrets 判定本体不变：只查 active 表 `app_secrets` 全部现存行 `key_version` 是否被完整密钥环（含 `OLD_KEYS`）覆盖，不解密、空 name 豁免集，排除草稿/令牌缓存/公钥/绑定表，单字段解密失败仍 200。
  2. 统一缺失版本的观测载体（二选一并改全 rev 与 spec）：
     - 推荐兼容方案：HTTP `/health/ready` 保持基线 `Readiness{status,checks:[{name,status,detail?}]}`（`core/health.rs:17-22,52-66`），生产 detail 不泄露内部细节；断言 secrets down（503）时**结构化告警日志**含 `active_key_version`、`missing_key_versions`（对齐 `state.rs:1213-1216`、`b3_settings_credentials.rs:2086-2090` 与 `AGENTS.md:397`），并可另定义非秘密计数指标（不含敏感标签）供监控抓取；或
     - 若坚持响应体含结构化版本字段：明确这是对 `Readiness`/`Check` JSON 的契约扩展，给出准确字段路径、类型、生产 `APP_ENV=production` 下也返回非密版本号的序列化规则、`contracts/openapi.yaml` 同步改动点及与匿名无秘密标签约束的一致性说明。
     无论选哪种，删除「现码响应体已含这两个字段」的错误陈述，并把 AC-RB07-02① 与 R2.6.2 测试期望改成同一真实载体。
  3. 统一 schema 检查名与版本谓词：检查项沿用现码 `database`、`schema`（或显式声明重命名并同步 `health.rs`/监控），不再写 `db`/`migrations`；`schema` 判定明确为 `SELECT max(version) FROM schema_migrations` 满足 `>= EXPECTED_SCHEMA_VERSION`（`pg.rs:248` 逻辑不动），使旧镜像期望 30 在 DB 34 时 ready 200、新镜像期望 34 在 DB<34 时 503；上线后核对库内版本集合完整 `1..34` 且无缺失迁移行。删除 spec:L1020 与 L1303 的「无 dirty」及 `schema_migrations.version = 34` 谓词。
  4. 定义 `fence` 暴露：若放在 `checks` 中，项名 `fence` 的 `status` 恒为 `up`（在 db/schema 允许组装的条件下），仅在 `detail` 回显 `mode=off|rolling|rollback`（或写独立非聚合响应字段），保证 F1 `rolling` 下 `/health/ready` 仍 200（spec:L1234）；`Readiness` 聚合 503 只由数据库/schema/secrets 检查失败触发（E12 spec:L1132 与 AC-RB07-02/03 同步）。补充 AC 实测 `rolling`/`rollback` 下 ready=200 且可读到 fence 模式，并给 `settings_write_fence{mode}` 指标导出与告警验证落点。

### SRE-T4　网关终止 TLS/CSP、metrics 分层状态码、严格 origin 与可信代理边界

- **修订位置**：spec R2.6.1（L570-571）、R3.1.4（L633-634）、R3.7.2（L919）、R3.8.1 第 5 条（L968）、R3.9-6（L1024）、R4.1 E12（L1132）、AC-RB07-03（L1395）、AC-V4A-05（L1385）、D10（L1496）、P10（L1515）、EVID-13②（L1438）；rev 涉及网关/readiness 表述同步（rev:L124）。
- **必须写入正文的规则**：
  1. **CSP/TLS 责任边界**：在 P10/D10/R3.9 或专设部署条款明确恢复 `初审:L37` 与 `v2复评:L312` 已认可边界：默认**外部生产网关终止 TLS**（443，证书签发/续期/更换责任方写清），下发 HTTP→HTTPS 跳转、`Content-Security-Policy`、`Strict-Transport-Security`、`X-Content-Type-Options: nosniff`、`frame-ancestors`（可与 CSP 合并）安全头；内部跳转路径到仓库 Nginx/app 仅在受信私网，禁止公网绕过外部网关直连仓库 Nginx 80 或 app 8080。若生产实际改为仓库 Nginx 对外终止 TLS，则写明本包必须修改 `deploy/nginx/nginx.conf` 与 compose 端口/TLS 证书挂载模板（现文件 `:1-3` 仅 80），不得写「挂载即生效」。P10 给出冻结后的 CSP 基线（可参考历史建议 `default-src 'self'` 等并按管理端构建实测固化，不误伤合法资源）。
  2. **响应头上线证据**：归入 P10 上线证据与 EVID-13②（不要复用已分配给迁移 CI 的 EVID-02）：外部域名 `curl -I`（及 HTTP 跳转验证）留证 HTTPS、HSTS、CSP、`nosniff`；验收失败不得宣称生产网关合规。注意 spec:L1225 与 §6.4 若引用 EVID 号不得与 R6.3 冲突。
  3. **origin canonical 唯一算法**：用 URL 解析器语义替代单纯正则字符串比较——正则只做初筛，解析后校验端口 1–65535、主机标签合法（无空标签/连续点/首尾点/首尾连字符）、无 userinfo/query/fragment、path 为空或单个 `/`，序列化输出 `scheme://lowercase-host[:非默认端口]`（去根 `/`，https 去 `:443`、http 去 `:80`）；生产仅 `https`，非生产 http 主机白名单与 spec:L633 一致。`notify_url`/`refund_notify_url` 使用同一 origin 规范化规则后再与 `PUBLIC_BASE_URL` canonical origin 比较，补 `:443` 等价与 `/` 输入的 AC 正反例。
  4. **metrics 分层验收**：重写 AC-RB07-03/E12/R3.9-6 为三条独立可执行断言——(i) 内网直连 app 主监听 `APP_BIND`（如 8080）`GET /metrics` → 404 `NOT_FOUND` JSON（基线 `router.rs:943,961-963`）；(ii) 经公网域名/外部网关/仓库 Nginx 请求 `/metrics` → 按冻结入口策略返回非 2xx（允许 403 或 404，若仓库 Nginx 现有策略不改则为 **403**；外部网关自定策略须在 P10 写明具体状态码），且响应体不是 Prometheus exposition、未被代理到 9090；删除「网关路径无 403 分支」的错误绝对句；(iii) 内网授权监控源直连 metrics 独立端口 → 200 且标签仅 route template/非密枚举，非授权网段或公网源直连该端口网络不可达。EVID-13② 同时记录 `METRICS_BIND_ADDR` 实际绑定、三类探测原始状态码与网络策略证据。
  5. **代理链与 `TRUSTED_PROXY_HOPS`**：给出精确定义的取址算法（从 socket peer 起如何计第 1 跳、从 XFF 右端如何逐跳跳过可信代理、遇到不可信代理时取哪个地址）和完整链路实例。明确若链路为外部网关→仓库 Nginx→app，则应用直接 peer 为 Nginx、XFF 右端追加外层网关 IP，须按实际层数配置 hops（不能默认盲用 1），或明确改为外层网关直连 app 的单跳拓扑。要求 `server.rs` 装配 `into_make_service_with_connect_info::<SocketAddr>()`（当前 `server.rs:119` 未装）并在 E11/E9 等所有「同 IP」限流与相关审计使用统一可信客户端 IP 提取器；安全组/NetworkPolicy/Nginx allow 规则保证 app 8080（以及仓库 Nginx 若在外层网关后）只接受受信上游代理连接。AC-V4A-05 增补「真实两级代理链下两个不同真实客户端 IP 不互相共享限流桶、伪造左端 XFF 无效、绕过网关直连端口网络不可达」用例，运行证据归 EVID-09/EVID-13②。

### SRE-T5　F1/F2 生效机制、跨副本收敛与镜像回滚闭环（含 E2-V 契约）

- **修订位置**：spec R1.5（L184-192）、R3.1.1（L611-612）、R3.1.5 步骤 8（L653）、R3.2.2（L705-707）、R3.3.3（L739-744）、R4.1 E6/E2-V（L1122,L1126）、R4.2.3（L1205）、R5.1（L1227-1235）、R5.2（L1240-1257）、R5.3（L1261）、AC-RB01-02（L1295）、AC-E2V-01（L1417）、EVID-11（L1436）；rev §6.1 注记（rev:L139）与 C7（rev:L179）同步。
- **必须写入正文的规则**：
  1. **栅栏唯一生效机制**：明确 `SETTINGS_WRITE_FENCE` 是进程启动读取（滚动重启生效）还是支持具体文件/SIGHUP 热加载（若热加载须列为本包代码交付项及 AC），删除无实现的「滚动/热加载」二选一模糊话。规定网关栅栏配置与匹配规则表（精确 method+path：F1 全配置写 503；F2 仅 E2-V 放行且仍验网关允许路径；E15 回调与明确放行业务接口不 503；503 响应统一带 `Retry-After: 30`），主开关在网关原子切换；旧镜像没有应用栅栏中间件时 R5.1 步骤 1 只要求**网关拦截生效**（改写 spec:L1229「应用中间件同步生效/旧镜像在应用栅栏下」），新镜像滚动完成后逐实例直连核验应用中间件栅栏。
  2. **逐实例核验而非抽样负载均衡**：F1 on、F1 off、F2 on 与回滚后 F2 off 均要求对**每一个实例直连地址**检查 `/health/ready` fence 模式与配置写探测结果，并核对网关层状态，避免滚动窗口「一半 on 一半 off」被单次 LB 请求掩盖。R5.3 公钥应急切 `off`（spec:L1261）保留安全已批流程的同时，补时间盒、最小执行窗口与全实例切回核验（或优先在维护窗口仅放行受控管理源），严禁遗留 `off`。
  3. **跨副本快照收敛闭环**：定义不依赖 HTTP E6 的副本内自动收敛（例如所有运行时消费者在取 lease 前做轻量 `shop_settings.version` 校验，或固定周期后台版本轮询 + 本地提交触发刷新，给出具体周期上限）与单调替换规则；E15 回调/解密、退款/查单、登录/stable_token、报价全部适用。给出收敛 SLA、每实例 `config_version` 指标与「落后超 SLA」告警（保持 rev:L124「未收敛本身不直接拉低 ready」的安全口径，但告警接收与处置动作入 runbook）；说明栅栏期间 E6 被 503（spec:L188-189）时只能靠自动收敛或逐实例滚动重启收敛。EVID-11/AC 增双实例实测：A 实例发布 APIv3 轮换与小程序 secret 轮换、B 实例在 SLA 内回调解密/登录使用新 lease；E2-V 后所有实例 `source_mode='env'` 且 `online_pay_enabled=false`。
  4. **重排 R5.2 唯一顺序（在任何 E2-V 前完成预检）**：
     - **Step 0（F2 前只读预检，失败即中止回切）**：读库核对 `locked_mch_id`/`locked_effective_appid`（已首绑时）与 env `PAYMENT_MCH_ID`/`PAYMENT_APP_ID` 完全一致；核对 env `PAYMENT_GATEWAY`、`PAYMENT_*` 必需项、挂载 `PAYMENT_PRIVATE_KEY_PATH`/`PAYMENT_PLATFORM_PUBLIC_KEY_PATH` 文件存在/权限 0400/属主/可读、商户证书序列号与私钥匹配；核对 env APIv3 key 与当前微信平台有效密钥状态（若 DB 正处于 APIv3 previous 轮换窗口或商户私钥/证书已轮换而 env 未同步，**禁止回退到单密钥旧 env 链路**，先按应急流程同步凭据或由 LEO/安全/运维批准替代处置，spec:L819-825）；核对 `PAYMENT_NOTIFY_URL` 为规范 `https://<域>/api/v1/callbacks/wechatpay/order`（使旧二进制按 `modules/payment.rs:251-259` 正确推出 `/refund`），明确旧二进制不消费 `PAYMENT_REFUND_NOTIFY_URL`。确认执行 E2-V 的 Staff 账号（P1 收尾后为客户负责人组成员或经 R1.3 临时授权者）持有权限、密码可用，并已通过 E1 读到 `expected_version`。
     - **Step 1–3（栅栏→回切→退镜像）**：置 F2（网关先拦截全部配置写除 E2-V）→ 暂停并排空在途新支付 prepay 与渠道退款外呼（写明维护开关/网关限流或应用开关的具体机制，等待进行中请求结束并记录 `unknown` 单清单）→ 执行 E2-V（指定 CAS 409 重读版本重试上限、超时/5xx 停止条件）→ 核验全实例 env 快照 `online_pay_enabled=false` 后滚动回退到指定上一稳定镜像 digest/tag（不能只写「上一稳定镜像」而不在变更单固定 digest）并逐实例 ready=200。
     - **Step 4（E2-V 不可用时 break-glass）**：明确当新镜像缺陷导致 E2-V 无法成功时的受控退路——网关阻断新在线支付发起，DBA/授权运维单事务仅 `UPDATE shop_settings SET online_pay_enabled=false, version=version+1 WHERE id=1` 并写应急审计（**必须 bump version**，不触碰 `payment_identity_locked/locked_*`），全程保持在线支付关闭并在核验旧镜像接管后按变更审批决定是否恢复 `off`；严禁手工改 `locked_*` 绕过身份锁。
     - **Step 5–7（回调、缓存、收尾解栅栏与重开条件）**：核对 E15 订单/退款回调在 env 密钥下可验签解密、在途单按受控查询对账；按原普通回滚缓存规则处置；**在旧镜像稳定验证后明确把网关与应用栅栏恢复 `off` 并验证 shop/trade 非密写入恢复**（严禁 F2 遗留）。正文明确写出：回滚完成后的稳态 `shop_settings.online_pay_enabled=false`，**在线支付在旧镜像上保持关闭**；旧镜像 E0 旧 PUT 在 fence=off 后恢复旧代码行为，未经运维+业务批准不得用旧 PUT 重开在线支付；如需在旧镜像恢复在线收款，写明 env/微信平台一致性复核后的受控重开审批步骤，否则保持关闭至 R5.2 正向修复重新上线。
  5. **E2-V 状态与接口契约**：规定 `settings_revisions` 插入行的完整非密 payment payload（含 `online_pay_enabled=false` 及按 spec:L378 允许的秘密引用，保证 E2-X/E2-R 不丢字段）、`revision_no` 唯一递增进制公式与 `settings_group_state.active_revision`/`draft_revision` 的一致更新规则，消除与 spec:L653 `active_revision=draft_revision` 及 `UNIQUE(group,revision_no)` 的冲突；明确后续 E2-P 的 `revision_no` 取实际新插入值且 `active_revision` 指向该行。AC-E2V-01（spec:L1417）改为：body JSON 键闭集恰为 `expected_version/reason_code/confirm/current_password`（`Idempotency-Key` 仅在请求头），非行级 `details[]` 元素严格两键 `{field,reason}`（无 `index` 键），冻结 `confirm` 非 true 的 `reason` 字面量；EVID-11 补连续两次 E2-V、E2-V→E2-X、E2-V→E2-R→E2-P、E2-V→E2-P 与 E2-V 不可用 break-glass 演练，验证无 23505、无残留 F2、DB 34 下旧镜像 ready/邀请写/非密设置写正常。

### SRE-T6　应急支付熔断语义（`PAYMENT_GATEWAY=disabled` 与 DB 模式优先级）

- **修订位置**：rev R9 替换文本第 5 点（rev:L47）与 §8.1（rev:L186）；spec R3.2.1（L678-692）、R3.2.2-4/5（L707-709）、R3.4.5（L829-835）、D2（L1488）、R5.2 止血触发说明（L1242-1252）。
- **必须写入正文的规则**：
  1. 明确 `PAYMENT_GATEWAY=disabled` 在 `source_mode='db'` 与 `'env'` 下是否以及如何生效（D2 声称「最高优先」必须在快照或全局运行时门禁有真实读取点）：若保留为最高优先，须在 `ConfigSnapshot`/运行时配置中承载并纳入 R3.4.5 与退款发起硬门禁及 env 模式；写清 env 变更通过滚动重启全实例生效并逐实例验证，不靠未实现的 env 热改。
  2. 区分「**停止新资金发起**」与「**停用整条渠道（含回调）**」：推荐正式应急止血开关仅阻断新 prepay 与新渠道退款发起（返回固定脱敏 422 错误码），**继续使用当前有效密钥/证书装配 `WechatGateway` 验签解密处理 E15 回调、执行 E14/退款查询与对账**，避免已付款单无法入账；若运维确需使用基线 `PAYMENT_GATEWAY=disabled` 完整禁用渠道，必须在 rev:L47/spec:D2 如实写明其已知副作用——基线 `DisabledGateway` 的回调验签恒 401（`local.rs:374-380`）、查单返回假 `Pending`（`local.rs:360-371`）、出站 prepay/退款 422——并规定切换窗口的回调补拉/手工对账措施与恢复条件，禁止把它描述成无副作用的纯收款开关。
  3. 在 AC/EVID-11 增加「DB 模式开启熔断后新 prepay/退款被拒、既有已付款单 E15 回调仍能验签入账（针对出站熔断方案）/或完整禁用方案下的补账流程实测」用例，确保应急操作本身不制造新的资金悬账。

### SRE-T7　P10/P11 保持非编码前置，但落实上线门禁顺序与统一判据

- **修订位置**：spec R1.3-3（L153）、R7.4-2/3（L1476-1478）、D10/D12（L1496-1498）、R9.1-4/5（L1515-1516）、R5.1 步骤 1/2/4/7/8/9/10（L1229-1238）、EVID-13②（L1438），并同步 R1.3-4（L154-159）对 P1 收尾的引用；rev 如引用 P10/P11 位置同步。
- **必须写入正文的规则**：
  1. **保留非编码前置**：在 P10/P11 条目中继续保留「上线门禁，不阻塞 M1–M3 编码」（不删这句）；把 D10 的「（R9.2）」更正为「（R9.1-4）」。
  2. **P10 前移到 M4 部署前置**：明确 P10 全部事实与网关证据在 R5.1 步骤 1/2 之前完成并归档 EVID-13②（可在 M1–M3 编码期间并行准备，故不阻塞编码），R7.4 把它写成 R5.1 之前的 M4 前置门禁，而不是排在 R5.1①–⑧ 之后。P10 清单统一包含：环境套数与 DB/商户号/AppID/`PUBLIC_BASE_URL` 隔离、`APP_ENV=production`、正式 `PUBLIC_BASE_URL`（https 443 canonical）、`PAYMENT_GATEWAY`/`PAYMENT_API_BASE` 官方域名、TLS 证书责任与 CSP/HSTS/nosniff/HTTPS 跳转（SRE-T4）、平台公网回调可达性且 `/api/v1/callbacks/` 不被网关拦 403/404、服务器出口 IP 与微信平台/高德白名单、可信代理链与 `TRUSTED_PROXY_HOPS`/直连限制、`/metrics` 公网拦截与内网抓取证据。
  3. **P11 判据统一为真实 0.01 元**：将 spec:L153、L1237、L1438、L1516 中「沙箱或真实/真实或沙箱/沙箱/真实小额」统一收敛为：P11 上线门禁为**真实微信商户号 0.01 元（1 分）支付、查单（E14）、支付回调（E15）、退款、退款查询/退款回调**全链路（与 D12 L1498、R7.4-3 L1477、`v2复评:L313` 一致）；沙箱/桩只作前置自测，不替代 P11 放行。证据记录 `out_trade_no`/`out_refund_no` 脱敏或后段关联、金额分=`1`、状态流转、`payments.config_version`、回调验签通过、幂等与审计记录。若 LEO 要变更「沙箱可替代」这一产品/范围口径，须 LEO 单独书面拍板，且未完成真实 0.01 前仍不得宣称真实收款闭环验收通过（`v2复评:L313`）。
  4. **首绑后显式开启与流量隔离顺序**：在 R5.1 步骤 8（首绑发布，保持 `online_pay_enabled=false`，spec:L722,L1236）与步骤 9（P11）之间写明显式的受控 E2-P payment 发布将店铺 `online_pay_enabled=true`；写明非测试客户隔离方式（优先用 `customers.online_pay_enabled` 只对批准的测试客户开启并在测试后按上线批准恢复，或明确的在线支付维护窗口，禁止未说明地假定所有客户开关已是 true）。明确「P11 通过前真实收款不对普通客户开放」是上线门禁本体：P11 失败立即将 `online_pay_enabled` 回置 false（E2-P 优先，故障时走 T5 受控 break-glass）并复验支付发起被拒，中止上线收尾与放行；P11 通过后再按批准开放目标客户并执行 P1 权限收尾。
  5. **补齐客户负责人组授权步骤**：在 P11 通过后、R1.3-4 收尾事务之前插入一步：按 R1.3 同一受控带外脚本为 `CUSTOMER_OWNER_GROUP` 授予 `settings.credentials.manage` 并写审计、对相关 Staff `identity_id` 做 `principal_auth_version` UPSERT，查询确认客户组已持码且实施组尚未撤码（双持短暂窗口受控），随后才执行 R1.3-4 的收尾事务（先验证客户组持码→撤 `IMPL_GROUP`→bump→写一条 `change="revoke_temporary"` 审计→提交后 SQL 复核，spec:L154-159）。与 SRE-T2 的 M1-4 改动同步，消除两处首次授权冲突。

### SRE-T8　rewrap 全实例切钥与并发契约、PITR 资金保护与证据闭环

- **修订位置**：rev §3.3（rev:L102）、§4 第 4–5 项（rev:L111-115）、§5-6（rev:L125）、§7-C3/C4（rev:L168-169）；spec R2.5（L548）、R3.7.5 第 6 点（L946）、R5.2 缓存/PITR 段（L1254-1256）、EVID-14/EVID-15（L1439-1440）、M4-1（L1475）。
- **必须写入正文的规则**：
  1. **rewrap 硬顺序前补「全实例切 active 密钥环」**：生成新主密钥 N 并分介质保管 → 配置新 key 为 active（`APP_SECRETS_MASTER_KEY`/`_VERSION=N`），旧版本全部保留进 `APP_SECRETS_OLD_KEYS` → **滚动重启全部应用实例并逐实例确认新 keyring 生效（此后新写密文即 N）** → 在 F1 `rolling` 或等价秘密写静默窗口内执行 `secrets rewrap --target-key-version N`（默认 `--include-drafts=true`；`--include-drafts=false` 仍要求草稿密文表 count=0）→ 双表 `key_version <> N` 均为 0（写明 `:active` 即目标参数 N 并断言等于部署 active version）→ readiness secrets up、跨实例抽样解密与 E2-D/E2-P 新写功能验证通过 → 才从 `APP_SECRETS_OLD_KEYS` 移除旧版本并滚动重启 → 再次确认全实例健康与密文读写。任一阶段失败保留旧钥在 `OLD_KEYS`，不得提前删旧钥。
  2. **rewrap 工具工程契约**：写明 bin/package 名称与构建/镜像内绝对路径（纳入本包交付，不再用未注册裸命令 `secrets`）、运行 env（密钥环 + 独立数据库连接，口令从受控 env/密钥挂载注入，不进 argv/日志）、所需 DB 权限（双表 SELECT/密文与版本列 UPDATE；若 `--truncate-token-cache` 用 TRUNCATE，指定属主/`b2b_migrator` 连接而非 `b2b_app`）。规定按 `(key_version, nonce)` CAS 或行锁分批更新、批次默认/上限、事务粒度、断点续跑幂等与失败退出码；每行新随机 12 字节 nonce，active/draft 各用自身固定 AAD（不跨表复制密文/nonce）；`--dry-run` 与日志只输出版本计数/汇总结果，不输出明文/密文。EVID-14（spec:L1439）包含上述切钥顺序、并发/续跑幂等用例、双表计数归零与删旧钥后新写/解密证据。
  3. **`wx_token_cache` 与缓存截断白名单**：保留 `wx_token_cache` 可丢弃、解不开按 miss（rev:L102，spec:L941-946）与普通镜像回滚可保留可截断策略（spec:L1255）；写明 `TRUNCATE wx_token_cache; TRUNCATE wx_sun_code_cache;` 使用表属主/`b2b_migrator` 连接执行（`b2b_app` 无 TRUNCATE，spec:L548），执行后两表行数为 0。在 rev:C4（rev:L169）删除「幂等等可重建缓存」表述，明确写出 **`idempotency_keys` 是持久去重记录、不是缓存、严禁 TRUNCATE**，并说明 PITR 回退 24h 幂等窗口后的请求防重放控制。
  4. **PITR 停机隔离与强制关支付先行**：runbook 固定为——确认备份/WAL 链路与恢复点目标 RPO → 对恢复目标做隔离与写保护、冻结/隔离旧主库应用连接（防双主）→ 停止应用实例、outbox/关单/导出等全部后台 workers 与定时任务，在网关/进程层阻断新支付与退款外呼 → 在恢复库先把 `online_pay_enabled=false` 持久化并 bump `shop_settings.version`（覆盖恢复点可能为 true 的值）→ 从离线密钥保管把恢复库密文所需的全部历史 `key_version` 恢复进 `APP_SECRETS_OLD_KEYS`/密钥环，核对 `permission_groups` 恢复态并按 R1.3 受控恢复临时重录权限（事后收回）→ 前向迁移 0031–0034 与 verify（在启动业务应用前完成）→ 截断两张指定缓存 → 通过 E2-D/E2-P 重录恢复点之后变更过的全部凭据并核对 `config_version`/`payment_source_mode`/active 解密 → **对账恢复点之后的真实微信资金/退款流水与 outbox 事件** → 固定签名向量、E15 回调与受控 0.01 小额验证（复用 P11 判据）→ 权限复核收尾 → 经运维+业务/LEO 放行签字后显式开启在线支付并撤维护。
  5. **微信外部资金与幂等/outbox 对账具体化**：写明 PITR 不回滚微信支付/退款系统状态，恢复后必须用微信查单/退款查询及商户平台账单核对 `[恢复点时间, 恢复执行时间]` 内全部交易与退款，按 `out_trade_no`/`out_refund_no`/`transaction_id` 去重，用受控资金事务（遵循 R5）补记/修复本地支付、退款、订单/资金账状态并留双人/审批复核记录；对账清零差异前保持 `online_pay_enabled=false` 与出站支付关闭。检查 `outbox_events` 在恢复点前已消费、恢复点后未标记的记录，确认幂等键/外部幂等保护后再启动 workers。EVID-15（spec:L1440）扩展归档：恢复点与备份/WAL 标识、隔离停写证明、强制 `online_pay_enabled=false` 的 SQL/查询输出、恢复的密钥版本号清单（**严禁记录密钥值**）、权限恢复与收尾审计、两张缓存 TRUNCATE 与 0 行证明、迁移/verify 输出、凭据重录版本、微信资金/退款逐笔对账汇总（脱敏单号后段与金额核对结果）、`idempotency_keys`/outbox 处置记录、签名向量/小额验证与最终放行签字。保留 M4-1（spec:L1475）在生产上线前完成演练的硬门禁位置。

---

## 5. 既有非阻断附注处理与签署后的外部执行核对项

### 5.1 对安全终验 S-1～S-5 的运维态度（`安全终验:L69-77`）

- 认可 S-1～S-5 中属于纯历史索引/措辞提示的部分**不作为独立阻断项**：S-3（spec:L177 group/query details 条目实现规则）按 `安全终验:L75` 给出的确定性优先级与去重顺序实现即可；S-4（spec:L83 R0.6 历史箭头串残留）有紧邻 V33-03 作废注记且权威 R5.1 L1234-1235/R7.4-2 L1476 已一致（spec:L1634）；S-5（R10.5/R10.6 历史旧文件名/旧行号，`安全终验:L77`）属历史索引，不属生效引用。
- S-1 中 CI 段旧括号行号与 S-2 中 `NN_upgrade_assert.sql` 文件名占位，本意见已在 **SRE-T2** 中要求同 CI 模板精确写法（四位文件名、累积目录、非补零迁移号与完整版本串）一并澄清，避免运维按字面执行 CI/verify 命令出错；这与安全报告「执行时以真实锚点和四位文件名理解」的附注意图一致，只是把它写进 runbook 模板本身以防误用。

### 5.2 新版本重新签署后、生产放行前必须完成的外部运行核对（不要求再改签署正文字面值）

> 以下各项多数已是规格既有 C1–C8/P/EVID 门禁；除 T1–T8 涉及的正文修订外，真实参数值和外部基础设施状态由执行时证据闭环，不再反过来要求改动签署 md 字节。

1. **C1 / EVID-01 外部签署链闭环**：
   - 在新版定稿字节（不回填任何哈希/签字）生成**新文件名** sidecar（例如 `config-center-v3.5-pair.sha256`，以实际 spec 文件名为准）并运行 `sha256sum -c`；旧版 v3.4/v1.3 文件与旧 `config-center-v3.4-pair.sha256` 按 rev:L244 **原样归档留存，禁止原地覆盖**。
   - LEO、安全、运维三方在外部签署页/PDF/电子签对新版与新哈希全部签「同意」（含本文件 SRE-T1～T8 并入确认），登记外部签署记录编号；后端/设计知会签收按 rev:L26,L225-231 并行，不阻断 C1。
   - 在三方签齐与 sidecar 归档后、任何秘密相关编码开工前完成 M1-0 `AGENTS.md` 精确合入（rev §6.4 全部替换项，含 `:396`/`:397`/`:398` 与 R9 `:170` 和末尾小节），记录合入 commit SHA 与 `AGENTS.md` blob 哈希到 EVID-01（spec:L1426），M4 仅复核（spec:L1479）。
2. **P1 名单与回滚权限可用性**：首次带外授权前 LEO 书面给出 `IMPL_GROUP`/`CUSTOMER_OWNER_GROUP` 的组 ID、纯 Staff 成员名单、到期时间、收尾责任人（spec:L143-148,L1513）；验证收尾后仍有可联络、可登录且知密码的 `CUSTOMER_OWNER_GROUP` 成员（或演练过的临时授权流程）能执行 E2-V/E6（T5/T7 修订后）。
3. **真实监控与告警接入**：部署/接入真实 Prometheus 抓取内网 metrics 端口、Alertmanager/通知渠道与值班人，替换 `oncall-placeholder`（`docs/G5-5-监控与告警运维手册.md:32-35,140-144`）；核验 `up{job="b2b-app-metrics"}`（注意手册 `:190` 提醒 job 名不可随意改）、`b2b_health_ready`、readiness secrets 缺失告警（T3 冻结载体）、`settings_write_fence{mode}`（spec:L191）、跨副本快照落后告警（T5）与高风险配置发布/权限撤销告警（`v2复评:L310`）实际触发到值班渠道。
4. **备份、WAL 归档与密钥分离实配**：生产平台确认物理基础备份调度、连续 WAL 归档（`archive_mode`/`archive_command` 或托管 RDS 等价 PITR 能力）、备份加密、保留周期（P7，spec:L1529）、异桶/异介质与访问审批；离线主密钥环与 `IDEMPOTENCY_HMAC_KEY`/旧 HMAC 版本备份独立保管且保管人可用（rev:L110,L116,C4 L169）。在生产窗口前通过 EVID-14/EVID-15 隔离演练（M4-1，spec:L1475），不接受只写 SQL 而未做恢复演练。
5. **迁移前生产只读预检与备份**：核对 `git fetch origin main` 后迁移号未被占用（M1-2，spec:L1454；若 0031–0034 被占按 D14 `spec:L1500` 整体顺延并同步 `EXPECTED_SCHEMA_VERSION`、verify 文件与正文）；核对生产 `salesperson_invites` 行数、存量 `payments`/`refunds` 微信状态分布与 `shop_settings` 现状；**首绑历史事实 SQL 提前到 M4 窗口前预检**（spec:L1514：无 `channel='wechat' AND status='succeeded'`，并满足 R3.3.1 的未结支付/退款条件，`spec:L719-722`），若已有成功历史微信支付立即停首绑并报 LEO 专项决策，不要等到 F1 已开才首次发现。
6. **上线前即时备份与变更单要素**：执行 0031 前完成一次可恢复的即时数据库备份/快照并验证恢复点可用；生产变更单写明目标镜像 digest、迁移二进制/镜像 digest、回退目标旧镜像 digest、`PUBLIC_BASE_URL` 指纹/非密值、密钥版本号（只写版本号不写值）、变更窗口、停止条件、SRE/DBA/客户负责人三方值班联系方式、在线支付回滚后保持关闭的业务确认。

---

## 6. 未验证项、交付位置与签署声明

1. **本次结论的性质**：这是对配置中心规格与配套修订书「运维可执行性与上线运行安全」的静态签署核验，**不是生产部署、健康检查、真实支付或业务验收合格证明**。构建/CI、真实迁移与 ACL、真实网关探测、rewrap、PITR 与普通回滚演练、P10/P11 业务联调均未在本次执行，须分别以后续 CI run/EVID-02～15 与上线单证据闭环（区分代码、环境、第三方服务与操作问题，不拿重跑成功替代根因，遵循 `FuJiaBio商城-04-CI与发布核验.md:9-12`）。
2. **未验证/未实测清单**（沿用并补充 spec:L1531-1533）：
   - 未运行 `b2b-migrate`、psql 真库迁移/verify/`SET ROLE` ACL 攻击、未跑 `cargo test`（含 `b3_settings_credentials`、`customer_security`、`g5_5_monitoring`）与 CI 授权变异；T1/T2/T3 中关于 23502、约束计数与响应序列化的判断来自静态 DDL/Rust/断言 SQL 与 PostgreSQL 规则推导，须在新版本 CI/隔离真库实测确认。
   - 未在真实外部网关/生产 DNS 验证 TLS、CSP/HSTS、回调整链路、出口 IP 白名单、`/metrics` 公网拦截与 `TRUSTED_PROXY_HOPS` 取址；未接入真实微信/高德接口，P10/P11 真实值均未提供或验证。
   - 未验证 `3ce24e3` git 对象血缘（本沙箱为浅克隆，只有 `c475c02` 及其可达对象）。
3. **文件交付与镜像说明**：主文件按要求写入 `/home/trae/handoff/EVID-01-ops-signoff.md`；为遵守本 Agent 沙箱「最终交付物须在工作区且通过 `computer://` 提供」的交付规则，另在工作区根目录放置逐字节相同副本 `/workspace/FuJiaBio_distributor_Mall_261117-23lwbzpa/EVID-01-ops-signoff.md`。除此之外不创建其他交付文件，不 commit，不改两份定稿 md、sidecar 或任何仓库受控文件。

---

### 运维/SRE 签署栏（对应外部 EVID-01 归档）

| 项 | 内容 |
| --- | --- |
| 角色 | 运维/SRE |
| 决定 | **有条件同意** |
| 条件编号与并入目标版本 | `SRE-T1`～`SRE-T8` 全部并入正文并升版（建议 spec v3.5 ↔ 修订书 v1.4），重新生成新 sidecar 并经 LEO/安全/运维三方重新确认「同意」后生效 |
| 当前 v3.4/v1.3 效力 | 依 rev:L25/L166/L221 按未批准处理，C1 未满足，秘密相关编码保持 blocked |
| 日期 | **2026-12-28** |
| 签署说明 | 本文件为运维/SRE 出具的书面意见原件；若外部签署页/PDF/电子签需要自然人正楷签名或电子签，由运维/SRE 责任人据本文件结论在外部签署载体完成（不在本文件或两份被摘要 md 上伪造姓名/签名图，不回填被摘要 md） |
