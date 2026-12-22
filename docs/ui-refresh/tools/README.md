# UI Refresh · 量取 Harness（S1 §7 入库）

S1 验收证据 §7 第 1 项要求把用于量取的 CSS 验证 harness 整理进仓库，便于后续切片回归复用量取。
本目录为 S1 / S2 共用的 harness 源文件；它们做的是 **CSS 级量取验证**（真实 token / 样式文件在 Chrome 中渲染并读取 `getComputedStyle`），不冒充微信开发者工具或真机截图。

| 文件 | 用途 |
|---|---|
| `build-mini-harness.mjs` | 读取 `miniprogram/styles/tokens.wxss`、`app.wxss` 与页面 wxss，按 750rpx=375px 折算，生成 S2 五页 + 3 个骨架/内容前后对比 + S1 基础层 harness HTML |
| `capture-mini-harness.mjs` | 调用 Chrome headless 生成 PNG 与 `mini-s2-metrics.json`；截图固定加 `--force-prefers-reduced-motion`，避免骨架呼吸相位导致 PNG 不可复现；metrics dump-dom 不加该参数以保留 animationName/duration |
| `build-admin-theme-harness.mjs` | 读取 `admin/src/styles/tokens.css` + `theme.css`，生成表格/空态/卡片/分页/打印预览例外的量取页 |
| `build-s3-harness.mjs` | 读取真实 `tokens.wxss` / `app.wxss` / 页面 wxss，生成 S3 11 页（骨架/空态/内容态）+ 三页状态文字对照 harness HTML |
| `capture-s3-harness.mjs` | 调用 Chrome headless 生成 `docs/ui-refresh/S3/evidence/` 的 13 张 PNG 与 `mini-s3-metrics.json`（截图固定 `--force-prefers-reduced-motion`，重跑逐字节一致） |
| `build-s4-harness.mjs` | 读取真实 `tokens.wxss` / `app.wxss` / 配送 8 页 wxss，生成 S4 末轮返工 harness（pool 常驻工具栏骨架/内容同高、费用全 null 隐藏配送费行与排序、tasks 异常行/费用行等高、交接历史 0/1/≥2 数组渲染、凭证上传/失败态、表单离线 E7、状态胶囊 vs 纯文字） |
| `capture-s4-harness.mjs` | 调用 Chrome headless 生成 `docs/ui-refresh/S4/evidence/` 的 9 张 PNG 与 `mini-s4-metrics.json`（截图固定 `--force-prefers-reduced-motion`，重跑逐字节一致） |
| `capture-s5-harness.mjs` | PC 后台 S5：真实构建 `vite preview` 截登录页与无令牌访问 `/dashboard` 被路由守卫跳转的页面；临时在 `admin/` 生成入口，用真实 Vue 组件 + Element Plus + tokens/theme 渲染并以 mock fetch 提供数据，生成 `docs/ui-refresh/S5/evidence/` 的 18 张 PNG（实为 17 张不同图，见证据说明）与 `s5-metrics.json`（含骨架表格高度/动画与 reduced-motion 指标；均带 HARNESS 角标，不冒充真实后端截图；脚本结束自动清理临时入口） |

## 复现

```bash
# 小程序 S2 harness（生成 evidence/*.html 到 evidence 目录、PNG 与 metrics；HTML 仅本地产物，不提交）
node docs/ui-refresh/tools/capture-mini-harness.mjs

# 仅重建 HTML（不截图）
node docs/ui-refresh/tools/build-mini-harness.mjs

# 小程序 S3 harness（11 页 + 三页状态文字证明，生成 S3/evidence/*.png 与 mini-s3-metrics.json）
node docs/ui-refresh/tools/capture-s3-harness.mjs
node docs/ui-refresh/tools/build-s3-harness.mjs

# 小程序 S4 harness（配送分包 8 页 + 状态标签证明，生成 S4/evidence/*.png 与 mini-s4-metrics.json）
node docs/ui-refresh/tools/capture-s4-harness.mjs
node docs/ui-refresh/tools/build-s4-harness.mjs

# PC 后台 S5 harness（真实构建登录页 + 组件级 mock API harness；生成 S5/evidence/*.png 与 s5-metrics.json）
# 前置：admin 依赖已安装；脚本会自动 npm run build，结束时清理临时 admin/s5-harness.html 与 admin/src/s5-harness.ts
node docs/ui-refresh/tools/capture-s5-harness.mjs

# PC 后台主题 harness（产物可写到任意临时路径）
node docs/ui-refresh/tools/build-admin-theme-harness.mjs /tmp/admin-theme-harness.html
/opt/google/chrome/chrome --headless=new --no-sandbox --disable-gpu \
  --window-size=1100,900 --screenshot=/tmp/admin-theme-harness.png \
  file:///tmp/admin-theme-harness.html
```

Chrome 默认路径 `/opt/google/chrome/chrome`，可用环境变量 `CHROME_BIN` 覆盖；每个 harness 页面内嵌
`#harness-metrics`（`display:none`），用 `--dump-dom` 可读取全部量取值。
`docs/ui-refresh/S2/evidence/` 只提交 PNG 与 `mini-s2-metrics.json`（< 1 MB）；`docs/ui-refresh/S3/evidence/` 只提交 PNG 与 `mini-s3-metrics.json`（13 张 PNG，约 1.27 MB，含首页提示条截图与 4 页补齐 metrics）；`docs/ui-refresh/S4/evidence/` 只提交 PNG 与 `mini-s4-metrics.json`（9 张 PNG + metrics 共 1,326,230 字节）；`docs/ui-refresh/S5/evidence/` 只提交 PNG 与 `s5-metrics.json`（18 张 PNG + metrics 共 1,127,964 字节；metrics 除骨架呼吸动画 `opacity` 采样字段外逐字节一致，静态值以 `:reduced` 条目为准，PNG 视觉一致，个别文本截图存在极少数像素单通道 ±1 抗锯齿抖动）；生成的 `.html` 均不随库提交。
