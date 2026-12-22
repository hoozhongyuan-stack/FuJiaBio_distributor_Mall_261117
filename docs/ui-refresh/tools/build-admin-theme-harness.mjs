#!/usr/bin/env node
/**
 * PC 后台主题 CSS 量取 harness（S1 §7 入库项）。
 *
 * 读取真实 admin/src/styles/tokens.css + theme.css，渲染表格 / 空态 / 卡片 / 分页 /
 * 打印预览例外，并输出 computedStyle 指标。仅 CSS 级验证，不冒充业务页面截图。
 *
 * 用法：
 *   node docs/ui-refresh/tools/build-admin-theme-harness.mjs /tmp/admin-theme-harness.html
 * 随后：
 *   /opt/google/chrome/chrome --headless=new --no-sandbox --disable-gpu \
 *     --window-size=1100,900 --screenshot=/tmp/admin-theme-harness.png file:///tmp/admin-theme-harness.html
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const outPath = process.argv[2] || path.join(ROOT, 'docs/ui-refresh/S2/evidence/admin-theme-harness.html')

const tokens = fs.readFileSync(path.join(ROOT, 'admin/src/styles/tokens.css'), 'utf8')
const theme = fs.readFileSync(path.join(ROOT, 'admin/src/styles/theme.css'), 'utf8')

const HARNESS_CSS = `
  * { box-sizing: border-box; }
  html, body { margin: 0; padding: 0; }
  body { padding: 20px; }
  .harness-badge {
    display: inline-block; margin-bottom: 14px; padding: 4px 10px; border-radius: 999px;
    background: #122342; color: #fff; font-size: 11px; letter-spacing: .04em;
  }
  .harness-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 18px; align-items: start; }
  .harness-panel { border: 1px dashed #b9c6db; border-radius: 8px; padding: 12px; background: #fff; }
  .harness-cap { margin: 0 0 8px; font-size: 12px; font-weight: 600; color: #4a5668; }
  table { width: 100%; border-collapse: collapse; }
  th, td { text-align: left; }
  .cell { white-space: nowrap; }
  .el-table { width: 100%; background: var(--el-table-bg-color, #fff); }
  .el-table th.el-table__cell { background: var(--el-table-header-bg-color, #FAFBFD); }
  .el-table td.el-table__cell { background: var(--el-table-tr-bg-color, #fff); }
  .el-card { border: 1px solid var(--el-card-border-color, #e7ebf2); padding: var(--el-card-padding, 20px); background: #fff; }
  .el-empty { display: flex; flex-direction: column; align-items: center; justify-content: center; text-align: center; padding: var(--el-empty-padding, 56px 24px); }
  .el-empty__image { width: var(--el-empty-image-width, 72px); height: var(--el-empty-image-width, 72px); border: 1.5px solid var(--empty-icon-color); border-radius: 50%; display: flex; align-items: center; justify-content: center; color: var(--empty-icon-color); font-size: 24px; }
  .el-empty__description { margin-top: var(--el-empty-description-margin-top, 16px); display: flex; flex-direction: column; align-items: center; }
  .el-empty__bottom { margin-top: var(--el-empty-bottom-margin-top, 20px); }
  .el-button { display: inline-flex; align-items: center; justify-content: center; padding: 0 16px; height: 32px; border: 1px solid var(--el-button-border-color); background: var(--el-button-bg-color); color: var(--el-button-text-color); border-radius: var(--el-border-radius-base, 8px); font-size: 14px; }
  .el-button--primary { border-color: var(--el-button-border-color); background: var(--el-button-bg-color); color: var(--el-button-text-color); }
  .el-pagination { display: flex; gap: 8px; font-size: var(--el-pagination-font-size, 12px); }
  .el-pagination__item { width: var(--el-pagination-button-width, 32px); height: var(--el-pagination-button-height, 32px); display: inline-flex; align-items: center; justify-content: center; border: 1px solid var(--el-border-color, #e7ebf2); border-radius: 4px; }
`

const metricsScript = `
<script>
  const PROPS = [
    'width', 'height', 'minHeight', 'paddingTop', 'paddingBottom', 'paddingLeft', 'paddingRight',
    'fontSize', 'lineHeight', 'fontWeight', 'color', 'backgroundColor', 'borderTopWidth',
    'borderRightWidth', 'borderBottomWidth', 'borderRadius', 'boxShadow', 'maxWidth'
  ];
  const out = {};
  document.querySelectorAll('[data-measure]').forEach((el) => {
    const cs = getComputedStyle(el);
    const rec = {};
    for (const prop of PROPS) rec[prop] = cs[prop];
    out[el.dataset.measure] = rec;
  });
  document.getElementById('harness-metrics').textContent = JSON.stringify(out, null, 2);
</script>`

const html = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>HARNESS · admin theme</title>
<style>${tokens}\n${theme}\n${HARNESS_CSS}</style>
</head>
<body class="app-root" data-platform="admin">
  <div class="harness-badge">HARNESS · admin tokens.css + theme.css 量取（非业务页面截图）</div>
  <div class="harness-grid">
    <div class="harness-panel">
      <div class="harness-cap">表格：44px 行高 / 40px 表头 / 12×12 内边距 / 无竖线 / 无斑马纹</div>
      <div class="el-table el-table--border el-table--striped">
        <table>
          <thead>
            <tr>
              <th class="el-table__cell" data-measure="admin.th"><div class="cell">客户</div></th>
              <th class="el-table__cell" data-measure="admin.th2"><div class="cell">订单号</div></th>
              <th class="el-table__cell" data-measure="admin.th3"><div class="cell">应付金额</div></th>
              <th class="el-table__cell" data-measure="admin.th4"><div class="cell">状态</div></th>
            </tr>
          </thead>
          <tbody>
            <tr class="el-table__row">
              <td class="el-table__cell" data-measure="admin.td1"><div class="cell">甲便利店（科技园店）</div></td>
              <td class="el-table__cell" data-measure="admin.td2"><div class="cell">XS202612150128</div></td>
              <td class="el-table__cell" data-measure="admin.td3"><div class="cell">1,280.00</div></td>
              <td class="el-table__cell" data-measure="admin.td4"><div class="cell">待发货</div></td>
            </tr>
            <tr class="el-table__row el-table__row--striped">
              <td class="el-table__cell" data-measure="admin.td-striped"><div class="cell">乙生活超市</div></td>
              <td class="el-table__cell"><div class="cell">XS202612150129</div></td>
              <td class="el-table__cell"><div class="cell">96.00</div></td>
              <td class="el-table__cell"><div class="cell">配送中</div></td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="harness-cap" style="margin-top:10px">打印预览例外（.preview-table 保留边框/小尺寸）</div>
      <div class="el-table preview-table">
        <table>
          <thead><tr><th class="el-table__cell"><div class="cell">品名</div></th><th class="el-table__cell"><div class="cell">数量</div></th></tr></thead>
          <tbody><tr><td class="el-table__cell"><div class="cell">青屿小麦啤酒</div></td><td class="el-table__cell"><div class="cell">2 箱</div></td></tr></tbody>
        </table>
      </div>
    </div>
    <div class="harness-panel">
      <div class="harness-cap">卡片：12px 圆角 / 1px 边框 / 无阴影</div>
      <div class="el-card" data-measure="admin.card">
        <div style="font-size:16px;font-weight:600;margin-bottom:8px">收货信息</div>
        <div style="color:var(--color-text-secondary);font-size:13px">甲便利店 · 深圳仓 · 2026-12-15 14:32</div>
      </div>
      <div class="harness-cap" style="margin-top:10px">空态：72px 图标 / 主文案 16/24/600 / 辅助 13/20</div>
      <div class="el-empty" data-measure="admin.empty">
        <div class="el-empty__image" data-measure="admin.empty-icon">∅</div>
        <div class="el-empty__description">
          <p data-measure="admin.empty-title">还没有订单</p>
          <p class="el-empty__desc" data-measure="admin.empty-desc">选好商品提交订单后，进度会显示在这里</p>
        </div>
        <div class="el-empty__bottom"><button class="el-button el-button--primary" data-measure="admin.empty-action">去下单</button></div>
      </div>
      <div class="harness-cap" style="margin-top:10px">分页：12px 字号 / 32px 控件 / 56px 条</div>
      <div class="el-pagination" data-measure="admin.pagination">
        <span class="el-pagination__item" data-measure="admin.pagination-item">1</span>
        <span class="el-pagination__item">2</span>
        <span>共 128 条</span>
      </div>
    </div>
  </div>
  <pre id="harness-metrics" style="display:none"></pre>
  ${metricsScript}
</body>
</html>`

fs.mkdirSync(path.dirname(outPath), { recursive: true })
fs.writeFileSync(outPath, html)
console.log(`wrote ${outPath}`)
