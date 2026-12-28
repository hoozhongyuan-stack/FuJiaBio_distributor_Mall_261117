#!/usr/bin/env node
/**
 * S7 小程序 CSS 量取 harness 构建脚本（业务员「我的提成」页 · 返工版）。
 *
 * 用途：把真实 tokens.wxss / app.wxss / 页面 wxss 按 750rpx = 375px 折算后
 * 放进 Chrome 渲染，量取「骨架 vs 内容」逐项高度（汇总卡、列表标题 44rpx、
 * 计提行 198rpx、冲减标题 44rpx、冲减行 240rpx、首屏中性两段式总高 1268rpx 量级），
 * 并校验骨架条与白卡底色对比 ≥ 1.1:1；同时量取切月加载中保留旧汇总/旧列表 + 列表遮罩态。
 * 这是 CSS 级验证 harness，不冒充微信开发者工具或真机截图。
 *
 * 用法：
 *   node docs/ui-refresh/tools/build-s7-harness.mjs
 * 产物：
 *   docs/ui-refresh/S7/evidence/mini-s7-commission.html（HTML 不随库提交）
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const OUT_DIR = path.join(ROOT, 'docs/ui-refresh/S7/evidence')

function read(rel) {
  return fs.readFileSync(path.join(ROOT, rel), 'utf8')
}

function convertWxss(source) {
  return source
    .replace(/(^|\n)\s*page\s*\{/g, '$1:root {')
    .replace(/(-?\d*\.?\d+)rpx/g, (_, value) => `${Number(value) / 2}px`)
}

const HARNESS_CSS = `
  * { box-sizing: border-box; }
  body {
    margin: 0;
    padding: 20px;
    background: #eef1f6;
    color: #122342;
    font-family: -apple-system, BlinkMacSystemFont, "PingFang SC", "Microsoft YaHei", "Noto Sans CJK SC", "Segoe UI", sans-serif;
  }
  .harness-badge {
    display: inline-block;
    margin-bottom: 14px;
    padding: 4px 10px;
    border-radius: 999px;
    background: #122342;
    color: #fff;
    font-size: 11px;
    letter-spacing: 0.04em;
  }
  .harness-grid { display: flex; flex-wrap: wrap; gap: 18px; align-items: flex-start; }
  .harness-item { width: 375px; }
  .harness-cap { margin: 0 0 6px; font-size: 12px; font-weight: 600; color: #4a5668; }
  .harness-note { margin: 4px 0 0; font-size: 11px; color: #5e6c85; line-height: 16px; }
  .harness-phone {
    width: 375px;
    overflow: hidden;
    position: relative;
    background: var(--color-bg-page);
    border-radius: 18px;
    border: 1px solid #d7deea;
    box-shadow: 0 10px 30px rgba(18, 35, 66, 0.08);
  }
`

function metricsScript() {
  return `
<script>
  const PROPS = [
    'display', 'width', 'height', 'minHeight',
    'paddingTop', 'paddingBottom', 'paddingLeft', 'paddingRight',
    'fontSize', 'lineHeight', 'fontWeight', 'color', 'backgroundColor',
    'borderTopColor', 'borderRadius', 'opacity', 'animationName'
  ];
  const out = {};
  document.querySelectorAll('[data-measure]').forEach((el) => {
    const cs = getComputedStyle(el);
    const rec = {};
    for (const prop of PROPS) rec[prop] = cs[prop];
    out[el.dataset.measure] = rec;
  });
  const h = (name) => (out[name] ? Math.round(parseFloat(out[name].height) * 100) / 100 : null);
  const parseRgb = (raw) => (raw.match(/[\\d.]+/g) || []).slice(0, 3).map(Number);
  const lum = (rgb) => {
    const c = rgb.map((v) => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    });
    return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  };
  const contrast = (fg, bg) => {
    const a = lum(parseRgb(fg));
    const b = lum(parseRgb(bg));
    return Math.round(((Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)) * 100) / 100;
  };
  const skeletonBar = document.querySelector('.skeleton-cell .skeleton');
  const skeletonCell = document.querySelector('.skeleton-cell');
  const barBg = skeletonBar ? getComputedStyle(skeletonBar).backgroundColor : '';
  const cellBg = skeletonCell ? getComputedStyle(skeletonCell).backgroundColor : '';
  out.derived = {
    content: {
      summaryCard: h('content.summaryCard'),
      listTitle: h('content.listTitle'),
      row1: h('content.row1'),
      row2: h('content.row2'),
      reversalTitle: h('content.reversalTitle'),
      reversalRow: h('content.reversalRow'),
      page: h('content.root')
    },
    skeleton: {
      summaryCard: h('skeleton.summaryCard'),
      listTitle: h('skeleton.listTitle'),
      row1: h('skeleton.row1'),
      row2: h('skeleton.row2'),
      reversalTitle: h('skeleton.reversalTitle'),
      reversalRow: h('skeleton.reversalRow'),
      page: h('skeleton.root')
    },
    contentNoReversal: {
      summaryCard: h('contentNoReversal.summaryCard'),
      listTitle: h('contentNoReversal.listTitle'),
      row1: h('contentNoReversal.row1'),
      row2: h('contentNoReversal.row2'),
      page: h('contentNoReversal.root')
    },
    monthSwitch: {
      summaryCard: h('monthSwitch.summaryCard'),
      listArea: h('monthSwitch.listArea'),
      page: h('monthSwitch.root')
    },
    contrast: {
      barBg,
      cellBg,
      ratio: contrast(barBg, cellBg),
      threshold: 1.1
    }
  };
  document.getElementById('harness-metrics').textContent = JSON.stringify(out, null, 2);
</script>`
}

function summaryContent(measure) {
  return `<div class="card" data-measure="${measure}.summaryCard">
    <div class="row month-row">
      <div class="card-title month-title">我的提成</div>
      <div class="month-picker"><div class="picker-value num">2026-12 ›</div></div>
    </div>
    <div class="summary-hero">
      <div class="muted">2026-12 净提成</div>
      <div class="summary-total price num">¥1,200.00</div>
    </div>
    <div class="summary-grid">
      <div class="summary-cell"><div class="summary-num num">2</div><div class="summary-label">已签收订单行</div></div>
      <div class="summary-cell"><div class="summary-num num">¥2,000.00</div><div class="summary-label">计提</div></div>
      <div class="summary-cell"><div class="summary-num num">¥800.00</div><div class="summary-label">退货冲减</div></div>
    </div>
    <div class="muted rule-tip">按已签收订单、扣除退货后按月结算；冲减按生效月归属。</div>
  </div>`
}

function summarySkeleton(measure) {
  return `<div class="card" data-measure="${measure}.summaryCard">
    <div class="row month-row">
      <div class="sk-line-wrap sk-month-title"><div class="skeleton sk-month-title-bar"></div></div>
      <div class="sk-line-wrap sk-month-picker"><div class="skeleton sk-month-picker-bar"></div></div>
    </div>
    <div class="sk-line-wrap sk-hero-label"><div class="skeleton sk-hero-label-bar"></div></div>
    <div class="sk-line-wrap sk-hero-value"><div class="skeleton sk-hero-value-bar"></div></div>
    <div class="summary-grid">
      ${[1, 2, 3]
        .map(
          () => `<div class="summary-cell">
        <div class="sk-line-wrap sk-summary-num"><div class="skeleton sk-summary-num-bar"></div></div>
        <div class="sk-line-wrap sk-summary-label"><div class="skeleton sk-summary-label-bar"></div></div>
      </div>`,
        )
        .join('')}
    </div>
    <div class="sk-line-wrap sk-tip-line"><div class="skeleton sk-tip-bar"></div></div>
  </div>`
}

function accrualRow(measure) {
  return `<div class="cell commission-cell" data-measure="${measure}">
    <div class="row">
      <div class="strong mono num order-no">XS20261215001</div>
      <div class="price num">¥1,000.00</div>
    </div>
    <div class="muted product-line">青屿小麦啤酒 · 500ml×12 · 2箱</div>
    <div class="row meta-row">
      <div class="muted">签收 2026-12-15 14:20</div>
      <div class="tag tag--status status-tone--commission-pending">待结算</div>
    </div>
  </div>`
}

function accrualSkeleton(measure) {
  return `<div class="cell commission-cell skeleton-cell" data-measure="${measure}">
    <div class="row sk-row-main">
      <div class="skeleton sk-order"></div>
      <div class="skeleton sk-amount"></div>
    </div>
    <div class="skeleton-line-row product-line"><div class="skeleton sk-product"></div></div>
    <div class="row meta-row">
      <div class="skeleton sk-meta"></div>
      <div class="skeleton sk-tag"></div>
    </div>
  </div>`
}

function reversalRow(measure) {
  return `<div class="cell commission-cell" data-measure="${measure}">
    <div class="row">
      <div class="strong mono num order-no">XS20261215001</div>
      <div class="price num">-¥800.00</div>
    </div>
    <div class="muted product-line">青屿小麦啤酒 · 500ml×12 · 退货 1箱</div>
    <div class="row meta-row">
      <div class="muted">生效 2026-12-18 11:00</div>
      <div class="tag tag--status status-tone--commission-reversal">已冲减</div>
    </div>
    <div class="muted amount-line">售后单 <span class="mono num">AS20261218001</span></div>
  </div>`
}

function reversalSkeleton(measure) {
  return `<div class="cell commission-cell skeleton-cell" data-measure="${measure}">
    <div class="row sk-row-main">
      <div class="skeleton sk-order"></div>
      <div class="skeleton sk-amount"></div>
    </div>
    <div class="skeleton-line-row product-line"><div class="skeleton sk-product"></div></div>
    <div class="row meta-row">
      <div class="skeleton sk-meta"></div>
      <div class="skeleton sk-tag"></div>
    </div>
    <div class="skeleton-line-row amount-line"><div class="skeleton sk-meta sk-meta--short"></div></div>
  </div>`
}

function contentPage(prefix, withReversal) {
  return `<div class="page-plain" data-measure="${prefix}.root">
    ${summaryContent(prefix)}
    <div class="card-title list-title" data-measure="${prefix}.listTitle">提成明细</div>
    ${accrualRow(`${prefix}.row1`)}
    ${accrualRow(`${prefix}.row2`)}
    ${
      withReversal
        ? `<div class="card-title list-title" data-measure="${prefix}.reversalTitle">退货冲减（1 笔）</div>
    ${reversalRow(`${prefix}.reversalRow`)}`
        : ''
    }
  </div>`
}

function skeletonPage(prefix) {
  // 首屏中性两段式：不假设本月是否有冲减，始终渲染计提段 + 冲减标题/一行占位。
  return `<div class="page-plain skeleton-host skeleton-host--loading" data-measure="${prefix}.root">
    ${summarySkeleton(prefix)}
    <div class="card-title list-title skeleton-title-row" data-measure="${prefix}.listTitle"><div class="skeleton sk-title-bar"></div></div>
    ${accrualSkeleton(`${prefix}.row1`)}
    ${accrualSkeleton(`${prefix}.row2`)}
    <div class="card-title list-title skeleton-title-row" data-measure="${prefix}.reversalTitle"><div class="skeleton sk-title-bar"></div></div>
    ${reversalSkeleton(`${prefix}.reversalRow`)}
  </div>`
}

function monthSwitchPage(prefix) {
  // 切月加载中：保留上一月汇总与旧列表，仅列表区遮罩，不显示 0、不出骨架。
  return `<div class="page-plain" data-measure="${prefix}.root">
    ${summaryContent(prefix)}
    <div class="list-area" data-measure="${prefix}.listArea">
      <div class="list-mask"><div class="list-mask__text">加载中…</div></div>
      <div class="card-title list-title">提成明细</div>
      ${accrualRow(`${prefix}.row1`)}
      ${accrualRow(`${prefix}.row2`)}
      <div class="card-title list-title">退货冲减（1 笔）</div>
      ${reversalRow(`${prefix}.reversalRow`)}
    </div>
  </div>`
}

const css = [
  convertWxss(read('miniprogram/styles/tokens.wxss')),
  convertWxss(read('miniprogram/app.wxss')),
  convertWxss(read('miniprogram/packages/salesman/pages/commission/index.wxss')),
  HARNESS_CSS,
].join('\n')

const frames = [
  {
    title: '有冲减 · 内容态（汇总卡 + 标题 44rpx + 2 行计提 + 冲减标题 + 冲减行）',
    html: contentPage('content', true),
    note: '真实 .cell 3/4 行结构；无缩略图；大额金额不截断',
  },
  {
    title: '首屏 · 中性两段式骨架（计提段 + 冲减标题/一行占位；1268rpx 量级）',
    html: skeletonPage('skeleton'),
    note: '不假设本月是否有冲减；与有冲减内容逐项等高；骨架条落在白卡（对比 ≥1.1:1）',
  },
  {
    title: '无冲减 · 内容态（汇总卡 + 标题 + 2 行计提）',
    html: contentPage('contentNoReversal', false),
    note: '无冲减月不渲染冲减标题/冲减行；首屏中性骨架保留冲减占位（避免有冲减月份矮 158px）',
  },
  {
    title: '切月加载中（保留上一月汇总/列表 + 列表遮罩，无骨架、不显示 0）',
    html: monthSwitchPage('monthSwitch'),
    note: '切月不再出骨架；旧汇总与旧列表保持可见，仅列表区遮罩；失败时保留旧内容 + 列表区提示',
  },
]

const body = frames
  .map(
    (frame) => `<div class="harness-item">
  <div class="harness-cap">${frame.title}</div>
  <div class="harness-phone">${frame.html}</div>
  <div class="harness-note">${frame.note}</div>
</div>`,
  )
  .join('\n')

const html = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>HARNESS · S7 我的提成</title>
<style>${css}</style>
</head>
<body>
  <div class="harness-badge">HARNESS · S7 CSS 级量取（真实 WXSS 按 750rpx=375px 折算，Chrome 渲染；非微信开发者工具截图）</div>
  <div class="harness-grid">${body}</div>
  <pre id="harness-metrics" style="display:none"></pre>
  ${metricsScript()}
</body>
</html>`

fs.mkdirSync(OUT_DIR, { recursive: true })
fs.writeFileSync(path.join(OUT_DIR, 'mini-s7-commission.html'), html)
console.log('wrote docs/ui-refresh/S7/evidence/mini-s7-commission.html')
