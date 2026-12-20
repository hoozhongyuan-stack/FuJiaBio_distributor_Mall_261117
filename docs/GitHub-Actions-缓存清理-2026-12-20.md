# GitHub Actions 缓存清理执行记录（2026-12-20）

- 仓库：`hoozhongyuan-stack/FuJiaBio_distributor_Mall_261117`（private）
- 执行时间：2026-12-20（Asia/Shanghai）
- 执行工具：`gh` 2.46.0 + 仓库令牌（GitHub App 用户令牌 `ghu_*`）
- **结果：未删除任何条目**。两次尝试（首次 2026-12-20 上午、LEO 声称授权后 11:23 重试）均被 GitHub 以 **403** 拒绝；根因是 GitHub App 安装权限仍是 `actions: read`（见第 8 节实测），当前令牌无 `actions:write`。清单、预计释放空间与可直接执行的命令见下文，需由 LEO 完成 App 权限变更并重新签发令牌后执行。

## 1. 现状盘点（清理前）

`GET /repos/{owner}/{repo}/actions/caches?per_page=100`

| 指标 | 数值 |
|---|---|
| cache 条数 | **25** |
| cache 总占用 | **11 021 398 657 B**（10.26 GiB / 11.02 GB） |
| artifact 条数 | **0**（`total_count=0`，无占用） |
| Packages | **403** `Resource not accessible by integration`（只读盘点也被拒，见第 6 节） |

按 ref 分组（清理前）：

| ref | 条数 | 占用 |
|---|---|---|
| `refs/heads/main` | 12 | 4 432 MiB |
| `refs/heads/feat/v4b-wechatpay` | 4 | 2 251 MiB |
| `refs/heads/feat/security-hardening` | 4 | 1 760 MiB |
| `refs/heads/feat/m3-02` | 2 | 852 MiB |
| `refs/heads/feat/m3-08` | 2 | 852 MiB |
| `refs/heads/feat/m0-scaffold` | 1 | 361 MiB |

## 2. 删除规则

1. `v0-rust-rust-*` / `v0-rust-sqlx-*` 按 `<job>-<平台>-<toolchain>-<seed>` 分组，**只保留 `refs/heads/main` 上最新一对**（seed = `23a17436`，2026-12-19T05:51Z 创建、20:07Z 仍被访问）；
2. 同一 seed 在 feature 分支上的副本（`feat/m0-scaffold`、`feat/m3-02`、`feat/m3-08`、`feat/security-hardening`、`feat/v4b-wechatpay`）全部删除——这些分支的提交已合并或已被 main 覆盖；
3. main 上被后一对取代的历史 seed（`c0c7d69d`、`61416131`、`c861b141`、`d1c0bb30`）全部删除；
4. `node-cache-Linux-x64-npm-*` 两条 key 不同（分别对应 admin / miniprogram 的 `package-lock.json` 哈希），不是重复项，**保留**；
5. artifacts 为空，无操作；CI run 记录、分支、代码、Packages 一律不动。

## 3. 可删清单（21 条，预计释放 9 808 183 354 B ≈ 9.13 GiB）

| # | id | ref | key | 大小(MiB) | created_at | last_accessed_at | 动作 |
|---|---|---|---|---|---|---|---|
| 1 | 12291341545 | `refs/heads/feat/m0-scaffold` | `v0-rust-sqlx-Linux-x64-09fccb12-c0c7d69d` | 361.7 | 2026-12-17T10:28:31Z | 2026-12-17T11:21:19Z | DELETE |
| 2 | 12344855943 | `refs/heads/feat/m3-02` | `v0-rust-rust-Linux-x64-09fccb12-61416131` | 402.6 | 2026-12-18T06:43:07Z | 2026-12-18T07:06:15Z | DELETE |
| 3 | 12345246045 | `refs/heads/feat/m3-02` | `v0-rust-sqlx-Linux-x64-09fccb12-61416131` | 449.6 | 2026-12-18T06:54:57Z | 2026-12-18T07:06:41Z | DELETE |
| 4 | 12394845441 | `refs/heads/feat/m3-08` | `v0-rust-rust-Linux-x64-09fccb12-d1c0bb30` | 402.6 | 2026-12-19T03:31:06Z | 2026-12-19T04:53:00Z | DELETE |
| 5 | 12395084489 | `refs/heads/feat/m3-08` | `v0-rust-sqlx-Linux-x64-09fccb12-d1c0bb30` | 449.6 | 2026-12-19T03:41:13Z | 2026-12-19T04:53:25Z | DELETE |
| 6 | 12294333223 | `refs/heads/main` | `v0-rust-rust-Linux-x64-09fccb12-c0c7d69d` | 356.8 | 2026-12-17T11:28:49Z | 2026-12-18T07:15:19Z | DELETE |
| 7 | 12294488097 | `refs/heads/main` | `v0-rust-sqlx-Linux-x64-09fccb12-c0c7d69d` | 361.7 | 2026-12-17T11:32:05Z | 2026-12-18T07:15:46Z | DELETE |
| 8 | 12346011674 | `refs/heads/main` | `v0-rust-rust-Linux-x64-09fccb12-61416131` | 402.6 | 2026-12-18T07:17:15Z | 2026-12-18T08:36:13Z | DELETE |
| 9 | 12346143637 | `refs/heads/main` | `v0-rust-sqlx-Linux-x64-09fccb12-61416131` | 449.6 | 2026-12-18T07:21:05Z | 2026-12-18T08:36:45Z | DELETE |
| 10 | 12349024676 | `refs/heads/main` | `v0-rust-rust-Linux-x64-09fccb12-c861b141` | 403.1 | 2026-12-18T08:37:53Z | 2026-12-19T05:07:49Z | DELETE |
| 11 | 12349075643 | `refs/heads/main` | `v0-rust-sqlx-Linux-x64-09fccb12-c861b141` | 449.5 | 2026-12-18T08:39:07Z | 2026-12-19T05:08:22Z | DELETE |
| 12 | 12397045839 | `refs/heads/main` | `v0-rust-rust-Linux-x64-09fccb12-d1c0bb30` | 402.6 | 2026-12-19T05:09:55Z | 2026-12-19T05:48:51Z | DELETE |
| 13 | 12397092513 | `refs/heads/main` | `v0-rust-sqlx-Linux-x64-09fccb12-d1c0bb30` | 449.5 | 2026-12-19T05:12:04Z | 2026-12-19T05:49:20Z | DELETE |
| 14 | 12346600055 | `refs/heads/feat/security-hardening` | `v0-rust-rust-Linux-x64-09fccb12-9d182fdd` | 402.6 | 2026-12-18T07:34:36Z | 2026-12-18T07:37:01Z | DELETE |
| 15 | 12346603888 | `refs/heads/feat/security-hardening` | `v0-rust-sqlx-Linux-x64-09fccb12-9d182fdd` | 477.9 | 2026-12-18T07:34:43Z | 2026-12-18T07:37:28Z | DELETE |
| 16 | 12346736548 | `refs/heads/feat/security-hardening` | `v0-rust-rust-Linux-x64-09fccb12-c861b141` | 402.6 | 2026-12-18T07:38:37Z | 2026-12-18T08:20:14Z | DELETE |
| 17 | 12346823656 | `refs/heads/feat/security-hardening` | `v0-rust-sqlx-Linux-x64-09fccb12-c861b141` | 477.9 | 2026-12-18T07:41:05Z | 2026-12-18T08:20:48Z | DELETE |
| 18 | 12350388382 | `refs/heads/feat/v4b-wechatpay` | `v0-rust-rust-Linux-x64-09fccb12-73e008cb` | 502.1 | 2026-12-18T09:10:14Z | 2026-12-19T05:35:07Z | DELETE |
| 19 | 12350595432 | `refs/heads/feat/v4b-wechatpay` | `v0-rust-sqlx-Linux-x64-09fccb12-73e008cb` | 623.5 | 2026-12-18T09:14:58Z | 2026-12-19T05:35:32Z | DELETE |
| 20 | 12397684595 | `refs/heads/feat/v4b-wechatpay` | `v0-rust-rust-Linux-x64-09fccb12-23a17436` | 502.1 | 2026-12-19T05:39:18Z | 2026-12-19T05:39:18Z | DELETE |
| 21 | 12397732570 | `refs/heads/feat/v4b-wechatpay` | `v0-rust-sqlx-Linux-x64-09fccb12-23a17436` | 623.5 | 2026-12-19T05:41:31Z | 2026-12-19T05:41:31Z | DELETE |

**保留 4 条**（合计 1 213 215 303 B ≈ 1.13 GiB）：

| id | ref | key | 大小(MiB) |
|---|---|---|---|
| 12397946705 | `refs/heads/main` | `v0-rust-rust-Linux-x64-09fccb12-23a17436` | 502.1 |
| 12398094630 | `refs/heads/main` | `v0-rust-sqlx-Linux-x64-09fccb12-23a17436` | 623.5 |
| 12294214197 | `refs/heads/main` | `node-cache-Linux-x64-npm-399576c3…` | 4.6 |
| 12294227294 | `refs/heads/main` | `node-cache-Linux-x64-npm-f2362505…` | 26.8 |

> 清单同源文件（可直接喂脚本）：[gha-cache-manifest-2026-12-20.json](file:///workspace/FuJiaBio_distributor_Mall_261117-45qf1tcs/docs/gha-cache-manifest-2026-12-20.json)

## 4. 为什么没删成

| 尝试 | 时间 | 结果 |
|---|---|---|
| 首次（清理前探测，id 12291341545） | 2026-12-20 上午 | **403 Forbidden**，`{"message":"Resource not accessible by integration"}`，响应头 `X-Accepted-Github-Permissions: actions=write` |
| 重试（LEO 声称已授予 `actions:write` 后，同一条 id） | 2026-12-20 11:23 | **403 Forbidden**，响应与响应头完全一致；令牌仍是同一个 `ghu_*` |
| 删除后复核（两次尝试后） | 2026-12-20 11:23 | `total_count` 仍为 **25**、总字节仍为 **11 021 398 657**，即**一条都没删掉**（两次探测用的那条也在） |

没有出现「部分删除」的情况：第一次请求就被拒，后续未再发起写请求，因此不需要回滚。

## 5. 需要 LEO 执行的操作（具备 `actions:write` / 仓库 admin）

### 方式 A：网页 UI（最稳，逐条点）

1. 打开 `https://github.com/hoozhongyuan-stack/FuJiaBio_distributor_Mall_261117/settings/actions/caches`
2. 按第 3 节清单核对 key 与 ref（页面支持按 key 搜索），逐条点击右侧 **Delete**（垃圾桶）图标；
3. **不要**点 “Delete all caches”，会连第 3 节要保留的 4 条一起删；
4. 删除后刷新页面，应只剩 4 条、合计约 1.13 GiB。

### 方式 B：CLI（`gh` 需以 LEO 账号登录，或 `GH_TOKEN` 换成带 `actions:write` 的 classic PAT）

先 dry-run 看清将删什么：

```bash
export REPO=hoozhongyuan-stack/FuJiaBio_distributor_Mall_261117
jq -r '.[] | select(.action=="DELETE") | "\(.id)\t\(.size_in_bytes)\t\(.ref)\t\(.key)"' \
  docs/gha-cache-manifest-2026-12-20.json
```

确认无误后按 id 精确删除并累计释放字节：

```bash
export REPO=hoozhongyuan-stack/FuJiaBio_distributor_Mall_261117
freed=0
while IFS=$'\t' read -r id size ref key; do
  if gh api -X DELETE "repos/$REPO/actions/caches/$id" --silent; then
    echo "OK   $id  $((size/1048576)) MiB  $key"
    freed=$((freed+size))
  else
    echo "FAIL $id  $key" >&2
  fi
done < <(jq -r '.[] | select(.action=="DELETE") | [.id,.size_in_bytes,.ref,.key] | @tsv' \
           docs/gha-cache-manifest-2026-12-20.json)
echo "释放合计: $freed 字节 ($((freed/1048576)) MiB)"
```

等价写法（按 key + ref 删，不依赖 id）：

```bash
gh cache delete --repo "$REPO" 'v0-rust-rust-Linux-x64-09fccb12-d1c0bb30' --ref refs/heads/main
```

### 执行后核对（预期值）

```bash
gh api "repos/$REPO/actions/caches?per_page=100" \
  --jq '{n:.total_count, bytes:([.actions_caches[].size_in_bytes]|add)}'
# 预期：{"n":4,"bytes":1213215303}
```

预期：删除 **21** 条、释放 **9 808 183 354 B**（9.13 GiB），剩余 **4** 条 / **1 213 215 303 B**（1.13 GiB）。删除后 main 上的下一次 CI 会因缓存未命中多花约 2~3 分钟（rust-cache 重建），属一次性成本。

## 6. Packages 只读盘点

| 请求 | 结果 |
|---|---|
| `GET /users/hoozhongyuan-stack/packages?package_type=container` | **403** `Resource not accessible by integration` |
| `GET /user/packages?package_type=container` | **403** 同上（令牌为 App 用户令牌） |
| `GET /user/installations` | 显示 App 安装确有 `packages: read`，但上述两个「列出用户 Packages」端点不接受 App 令牌，故仍 403 |

因此**无法列出镜像/标签与大小**，也无法标注疑似无用项。需要 LEO 用带 `read:packages` 的 classic PAT 或直接查看
`https://github.com/hoozhongyuan-stack?tab=packages` 盘点。本次未对 Packages 发起任何写操作。
（CI 中 `docker build` 只在 runner 本地打 tag `b2b/app:ci`，workflow 里没有 `docker push`，因此理论上不存在由 CI 推送的镜像；若 Packages 页面存在 `b2b/app` 相关镜像，则来自人工推送。）

## 7. 边界确认

- 未删除任何 **CI run 记录**（154 条 run 保持不变，见 `GET /actions/runs` `total_count=154`）；
- 未删除/修改任何 **分支**、**代码文件**、workflow 配置；
- 未触碰 **Packages**；
- 两次尝试都只发出 1 个 DELETE（同一条探测缓存），都被 403 拒绝；仓库状态与清理前完全一致。

## 8. 第二次尝试记录（LEO 声称已授予 `actions:write` 后）

### 8.1 重试过程与实测响应

```text
$ curl -X DELETE -H "Authorization: token $GH_TOKEN" \
    https://api.github.com/repos/hoozhongyuan-stack/FuJiaBio_distributor_Mall_261117/actions/caches/12291341545

HTTP/2 403
x-accepted-github-permissions: actions=write
{"message":"Resource not accessible by integration",
 "documentation_url":"https://docs.github.com/rest/actions/cache#delete-a-github-actions-cache-for-a-repository-using-a-cache-id",
 "status":"403"}
```

令牌未变（仍是 `ghu_****`，`/user` 返回 `hoozhongyuan-stack`），环境里也没有第二个 token 变量可切换。
按清单顺序只试探了第 1 条，**没有继续批量删除**，避免出现「删一半」的中间态。

### 8.2 根因：App 安装权限本身仍是只读

`GET /user/installations`（只读端点，反映 GitHub 侧当前安装授权）：

```json
{"app_slug":"trae-ai-cn","id":192827917,"repository_selection":"all",
 "permissions":{"actions":"read","checks":"write","contents":"write","deployments":"read",
  "discussions":"write","issues":"write","metadata":"read","packages":"read","pages":"read",
  "pull_requests":"write","statuses":"read","workflows":"write"}}
```

即 `actions` 仍是 **`read`**。这说明 LEO 的授权要么没有落在「GitHub App 权限」这一层（例如只改了个人设置里的某个开关），
要么改了但安装侧（installation）尚未接受新权限。**只要 installation 权限是 read，无论令牌是否刷新，DELETE 都会 403。**

### 8.3 LEO 需要做的动作（按顺序，缺一不可）

1. **改 App 权限**：`https://github.com/settings/apps/trae-ai-cn/permissions`
   → Repository permissions → **Actions** 改为 **Read and write** → Save changes；
2. **安装侧接受新权限**：`https://github.com/settings/installations/192827917`
   （或 `https://github.com/settings/apps/trae-ai-cn/installations` → Configure）
   → 若出现 “Review request”，点击 **Accept new permissions**；`repository_selection` 保持 `all`；
3. **重新签发令牌**：App 用户令牌是权限快照，旧令牌不会自动升级——
   - 让 Trae 侧重新走一次 App 授权/签发，拿到新的 `ghu_*`；或
   - 等旧令牌过期（App 用户令牌 TTL 约 8 小时）后重新取；
   - 最省事的替代：LEO 直接用 **classic PAT（`repo` scope）** 或 **fine-grained PAT（Actions: Read and write）**，执行第 5 节的脚本。
4. 验证有效的判据（不是看 403 消失，而是看权限字段）：

   ```bash
   gh api /user/installations --jq '.installations[]|{app_slug,actions:.permissions.actions}'
   # 期望：{"app_slug":"trae-ai-cn","actions":"write"}
   ```
   再对任一条 cache 发一次 DELETE，返回 **204 No Content** 才算真正生效。

### 8.4 本次重试对仓库的实际影响

| 项目 | 值 |
|---|---|
| 发出 DELETE 请求数 | 1（清单第 1 条 id 12291341545） |
| 成功删除数 | **0** |
| 释放字节 | **0** |
| 复核 `total_count` | **25**（与清理前一致） |
| 复核总字节 | **11 021 398 657**（与清理前一致） |
| 预期（若权限到位） | 删除 21 条 / 释放 9 808 183 354 B；剩余 4 条 / 1 213 215 303 B |

