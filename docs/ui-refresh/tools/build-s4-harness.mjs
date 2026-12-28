#!/usr/bin/env node
/**
 * S4 小程序 CSS 量取 harness 构建脚本（配送分包 8 页 · 返工版）。
 *
 * 用途：把仓库真实 tokens.wxss / app.wxss / 页面 wxss 按 750rpx = 375px 折算后
 * 放进 Chrome 渲染，量取骨架/内容逐项高度（含交接历史 0/1/≥2 条自适应、任务异常行）、
 * 空态尺寸（含 pool 无跳转按钮、fees 切换月份 88rpx 触控区）、状态胶囊 vs 纯文字状态、
 * 签收凭证上传/失败态、表单离线 E7 文案。
 * 这是 CSS 级验证 harness，不冒充微信开发者工具或真机截图。
 *
 * 用法：
 *   node docs/ui-refresh/tools/build-s4-harness.mjs
 * 产物：
 *   docs/ui-refresh/S4/evidence/mini-s4-*.html（HTML 不随库提交）
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const OUT_DIR = path.join(ROOT, 'docs/ui-refresh/S4/evidence')

function read(rel) {
  return fs.readFileSync(path.join(ROOT, rel), 'utf8')
}

/** rpx 按 375px 视口折算为 px；page 选择器改为 :root（小程序 page 作用域转写）。 */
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
    height: 720px;
    overflow: hidden;
    position: relative;
    background: var(--color-bg-page);
    border-radius: 18px;
    border: 1px solid #d7deea;
    box-shadow: 0 10px 30px rgba(18, 35, 66, 0.08);
  }
  .harness-phone--auto { height: auto; min-height: 120px; padding-bottom: 12px; }
  .harness-phone .bar { position: absolute; }
  .harness-phone--auto .bar { position: static; }
  .harness-phone .tabs--pill { margin: 12px 12px 0; }
  .harness-phone .page-plain > .tabs--pill { margin: 0 0 12px; }
  .proof-image--mock {
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--color-text-tertiary);
    font-size: 12px;
  }
  .harness-subcap {
    margin: 10px 0 4px;
    font-size: 11px;
    font-weight: 600;
    color: #4a5668;
  }
`

function metricsScript() {
  return `
<script>
  const PROPS = [
    'display', 'width', 'height', 'minWidth', 'minHeight', 'maxWidth',
    'paddingTop', 'paddingBottom', 'paddingLeft', 'paddingRight', 'gap',
    'fontSize', 'lineHeight', 'fontWeight', 'fontFamily',
    'color', 'backgroundColor', 'borderTopWidth', 'borderTopColor', 'borderRadius',
    'opacity', 'animationName', 'animationDuration', 'animationTimingFunction',
    'boxShadow', 'position'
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
}

function pageHtml({ title, pageCssList, frames, extraCss = '' }) {
  const css = [
    convertWxss(read('miniprogram/styles/tokens.wxss')),
    convertWxss(read('miniprogram/app.wxss')),
    ...(pageCssList || []).map((rel) => convertWxss(read(rel))),
    HARNESS_CSS,
    extraCss,
  ].join('\n')
  const body = frames
    .map(
      (frame) => `
    <div class="harness-item">
      <div class="harness-cap">${frame.title}</div>
      <div class="harness-phone harness-phone--auto">
        ${frame.html}
      </div>
      ${frame.note ? `<div class="harness-note">${frame.note}</div>` : ''}
    </div>`,
    )
    .join('')
  return `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>${title}</title>
<style>${css}</style>
</head>
<body>
  <div class="harness-badge">HARNESS · S4 CSS 级量取（真实 WXSS 按 750rpx=375px 折算，Chrome 渲染；非微信开发者工具截图）</div>
  <div class="harness-grid">${body}</div>
  <pre id="harness-metrics" style="display:none"></pre>
  ${metricsScript()}
</body>
</html>`
}

const emptyGlyph = (glyph) => `<div class="empty__icon empty-glyph">${glyph}</div>`
const e6 = (measure = '') => `<div class="empty"${measure ? ` data-measure="${measure}"` : ''}>
  ${emptyGlyph('!')}
  <div class="empty__title">内容没加载出来</div>
  <div class="empty__desc">网络正常时重试一次通常能恢复</div>
  <div class="empty__action">重新加载</div>
</div>`
const e7 = (measure = '') => `<div class="notice-bar">
  <div class="notice-bar__text">网络已断开</div>
</div>
<div class="empty"${measure ? ` data-measure="${measure}"` : ''}>
  ${emptyGlyph('!')}
  <div class="empty__title">网络已断开</div>
  <div class="empty__desc">检查网络后下拉刷新，已加载的内容仍可查看</div>
  <div class="empty__action">重新加载</div>
</div>`

// ---------------- 1. home ----------------

function homeSkeleton() {
  return `<div class="page-plain">
    <div class="skeleton-host skeleton-host--loading">
      <div class="card" data-measure="s4.home.skeleton.overview">
        <div class="sk-line-wrap sk-card-title"><div class="skeleton sk-title-bar"></div></div>
        <div class="skeleton-card__metrics metrics">
          ${[1, 2, 3, 4]
            .map(
              (i) => `<div class="skeleton-card__metric">
            <div class="skeleton skeleton-card__metric-value" data-measure="s4.metric.value${i === 1 ? '' : i}"></div>
            <div class="skeleton skeleton-card__metric-label" data-measure="s4.metric.label${i === 1 ? '' : i}"></div>
          </div>`,
            )
            .join('')}
        </div>
      </div>
      <div class="card" data-measure="s4.home.skeleton.entries">
        <div class="sk-line-wrap sk-card-title"><div class="skeleton sk-title-bar"></div></div>
        ${[1, 2, 3]
          .map(
            (i) => `<div class="entry-row">
          <div class="col entry-main">
            <div class="sk-line-wrap sk-entry-title"><div class="skeleton sk-entry-title-bar"></div></div>
            <div class="sk-line-wrap sk-entry-desc"><div class="skeleton sk-entry-desc-bar"></div></div>
          </div>
          <div class="skeleton sk-entry-arrow"></div>
        </div>
        ${i < 3 ? '<div class="divider"></div>' : ''}`,
          )
          .join('')}
      </div>
    </div>
  </div>`
}

const homeHtml = pageHtml({
  title: 'HARNESS · S4 配送工作台',
  pageCssList: ['miniprogram/packages/delivery/pages/home/index.wxss'],
  frames: [
    {
      title: '配送工作台 · 首屏骨架（CARD 指标 4 格 40/24 + 入口占位）',
      html: homeSkeleton(),
      note: '指标数字条 40rpx / 标签条 24rpx；与内容卡/入口卡逐项等高（metrics skeleton/content）',
    },
    {
      title: '配送工作台 · E6 加载失败 / 8s 超时',
      html: `<div class="page-plain">${e6('s4.home.e6')}</div>`,
      note: '整页 E6：内容没加载出来 / 网络正常时重试一次通常能恢复 / 重新加载',
    },
    {
      title: '配送工作台 · E3 非配送员 / 无配送权限',
      html: `<div class="page-plain"><div class="empty">
        ${emptyGlyph('配')}
        <div class="empty__title">当前身份不能接单配送</div>
        <div class="empty__desc">仅配送员可进入配送工作台，请切换配送员身份后重试</div>
        <div class="empty__action">回到首页</div>
      </div></div>`,
      note: '整页 E3，不先显示部分内容再报错；「回到工作台」仅任务详情保留一个去向',
    },
    {
      title: '配送工作台 · 内容态（指标数字 36rpx/600 层级加强）',
      html: `<div class="page-plain">
        <div class="card" data-measure="s4.home.content.overview">
          <div class="card-title">今日概览</div>
          <div class="metrics">
            <div class="metric"><div class="metric-value num" data-measure="s4.home.metric.value">2</div><div class="metric-label">今日签收</div></div>
            <div class="metric"><div class="metric-value num">3</div><div class="metric-label">待配送</div></div>
            <div class="metric"><div class="metric-value num">1</div><div class="metric-label">配送中</div></div>
            <div class="metric"><div class="metric-value num">18</div><div class="metric-label">累计签收</div></div>
          </div>
        </div>
        <div class="card" data-measure="s4.home.content.entries">
          <div class="card-title">待办入口</div>
          <div class="entry-row"><div class="col entry-main"><div class="entry-title">抢单大厅</div><div class="muted entry-desc">查看待抢任务，先到先得</div></div><div class="arrow">›</div></div>
          <div class="divider"></div>
          <div class="entry-row"><div class="col entry-main"><div class="entry-title">我的配送</div><div class="muted entry-desc">待配送 / 配送中 / 异常 / 已签收</div></div><div class="arrow">›</div></div>
          <div class="divider"></div>
          <div class="entry-row"><div class="col entry-main"><div class="entry-title">我的配送费</div><div class="muted entry-desc">本月签收单量与逐单计费依据</div></div><div class="arrow">›</div></div>
        </div>
      </div>`,
      note: '数字等宽（.num），卡片 32rpx 圆角 / 30rpx 内边距来自 token；指标数字 36rpx/600',
    },
  ],
})

// ---------------- 2. pool ----------------

function poolToolbar(count, withFee = false, measure = '') {
  const sorts = withFee ? ['综合', '距离近', '配送费高', '送达早'] : ['综合', '距离近', '送达早']
  return `<div class="pool-toolbar"${measure ? ` data-measure="${measure}"` : ''}>
    <div class="row pool-head">
      <div class="pool-count">可抢订单 · <span class="num">${count}</span></div>
      <div class="picker-value">全部仓库 ⌄</div>
    </div>
    <div class="search">
      <input class="input search-input" placeholder="搜索任务号/订单号/门店/地址" />
      <div class="btn btn-primary btn-small">搜索</div>
    </div>
    <div class="sort-tabs">
      ${sorts.map((label, i) => `<div class="sort-tab${i === 0 ? ' sort-tab--active' : ''}">${label}</div>`).join('')}
    </div>
  </div>`
}

function poolSkeleton(withFee = false) {
  return `<div class="page-plain list-page">
    ${poolToolbar(0, withFee, 's4.pool.skeleton.toolbar')}
    <div class="skeleton-host skeleton-host--loading">
      ${[1, 2]
        .map(
          (i) => `<div class="cell task-cell"${i === 1 ? ' data-measure="s4.pool.skeleton.cell"' : ''}>
        <div class="row">
          <div class="sk-line-wrap sk-company"><div class="skeleton sk-company-bar"></div></div>
          <div class="skeleton sk-tag"${i === 1 ? ' data-measure="s4.pool.skeleton.tag"' : ''}></div>
        </div>
        <div class="sk-line-wrap sk-line"><div class="skeleton sk-line-bar"></div></div>
        <div class="sk-line-wrap sk-line"><div class="skeleton sk-line-bar sk-line-bar--short"></div></div>
        <div class="sk-line-wrap sk-line"><div class="skeleton sk-line-bar sk-line-bar--mid"></div></div>
        ${withFee ? '<div class="sk-line-wrap sk-line sk-fee"><div class="skeleton sk-line-bar sk-line-bar--short"></div></div>' : ''}
        <div class="row task-meta">
          <div class="sk-line-wrap sk-meta"><div class="skeleton sk-meta-bar"></div></div>
          <div class="skeleton skeleton--block sk-grab-btn"></div>
        </div>
      </div>`,
        )
        .join('')}
    </div>
  </div>`
}

const poolContentCell = (withFee = false, measure = 's4.pool.content.cell') => `<div class="cell task-cell" data-measure="${measure}">
  <div class="row">
    <div class="company">甲便利店</div>
    <div class="tag num">货到付款 ¥10.00</div>
  </div>
  <div class="muted task-line">张三 · 13800000000</div>
  <div class="muted task-line">科技南路 16 号 · 南山区 · 科技园</div>
  <div class="muted task-line">约 4.2 km · 15 分钟</div>
  ${withFee ? '<div class="muted task-line">预估配送费 ¥24.00</div>' : ''}
  <div class="row task-meta">
    <div class="muted">上午 · 4 件 · 估重 15 kg</div>
    <div class="btn btn-primary btn-small">抢单</div>
  </div>
</div>`

const poolHtml = pageHtml({
  title: 'HARNESS · S4 抢单大厅',
  pageCssList: ['miniprogram/packages/delivery/pages/pool/index.wxss'],
  frames: [
    {
      title: '抢单大厅 · 首屏骨架（工具栏常驻 + LIST 骨架，tag 圆角收敛 8rpx）',
      html: poolSkeleton(false),
      note: '工具栏在 loaded 分支外常驻（骨架/内容同高 138px），首屏列表零位移；费用全 null 隐藏配送费行与「配送费高」',
    },
    {
      title: '抢单大厅 · E1 暂时没有可抢订单（计数行 + 无跳转按钮）',
      html: `<div class="page-plain list-page">
        ${poolToolbar(0, false)}
        <div class="empty" data-measure="s4.pool.empty">
          ${emptyGlyph('抢')}
          <div class="empty__title">暂时没有可抢订单</div>
          <div class="empty__desc">下拉刷新，新任务会出现在这里</div>
        </div>
      </div>`,
      note: 'E1 无 .empty__action 跳转按钮；常驻筛选条与计数行保留',
    },
    {
      title: '抢单大厅 · E2 筛选/搜索无结果（清空筛选条件）',
      html: `<div class="page-plain list-page">
        ${poolToolbar(0, false)}
        <div class="empty" data-measure="s4.pool.e2">
          ${emptyGlyph('抢')}
          <div class="empty__title">没有符合条件的订单</div>
          <div class="empty__desc">试试调整关键词、仓库或排序条件</div>
          <div class="empty__action">清空筛选条件</div>
        </div>
      </div>`,
      note: '仓库筛选/关键词搜索/排序均在前端完成；无结果走 E2，停留本页重置',
    },
    {
      title: '抢单大厅 · E6 加载失败 / 8s 超时',
      html: `<div class="page-plain list-page">${poolToolbar(0, false)}${e6('s4.pool.e6')}</div>`,
      note: '工具栏常驻，有网请求失败走 E6，重试重新进入骨架',
    },
    {
      title: '抢单大厅 · E7 网络断开（顶部条 + 单动作）',
      html: `<div class="page-plain list-page">${poolToolbar(0, false)}${e7('s4.pool.e7')}</div>`,
      note: 'E7 与 E6 区分：status=0（本地无网）走 E7；顶部条只保留文案，动作只出现一次',
    },
    {
      title: '抢单大厅 · 列表态（费用全 null：3 排序，无预估配送费行）',
      html: `<div class="page-plain list-page">
        ${poolToolbar(1, false, 's4.pool.content.toolbar')}
        ${poolContentCell(false, 's4.pool.content.cell')}
      </div>`,
      note: '配送员端费用全为 null：隐藏预估配送费行与「配送费高」排序；与骨架等高（metrics skeleton.cell/content.cell / toolbar）',
    },
    {
      title: '抢单大厅 · 费用可见态（4 排序 + 预估配送费行）',
      html: `<div class="page-plain list-page">
        ${poolToolbar(1, true)}
        ${poolContentCell(true, 's4.pool.content.cellFee')}
      </div>`,
      note: '仅当费用字段非空时展示「配送费高」排序与预估配送费行（R12 双条件满足的后台/成本可见会话）',
    },
  ],
})

// ---------------- 3. tasks ----------------

function tasksSkeleton(withAbnormal = false, withFee = false, measure = 's4.tasks.skeleton.cell') {
  return `<div class="cell task-cell" data-measure="${measure}">
    <div class="row">
      <div class="sk-line-wrap sk-company"><div class="skeleton sk-company-bar"></div></div>
      <div class="skeleton sk-status"></div>
    </div>
    <div class="sk-line-wrap sk-line"><div class="skeleton sk-line-bar"></div></div>
    <div class="sk-line-wrap sk-line"><div class="skeleton sk-line-bar sk-line-bar--short"></div></div>
    <div class="sk-line-wrap sk-line"><div class="skeleton sk-line-bar sk-line-bar--mid"></div></div>
    ${withFee ? '<div class="sk-line-wrap sk-line sk-fee"><div class="skeleton sk-line-bar sk-line-bar--short"></div></div>' : ''}
    ${withAbnormal ? '<div class="sk-line-wrap sk-line sk-abnormal"><div class="skeleton sk-abnormal-bar"></div></div>' : ''}
    <div class="row sk-foot">
      <div class="sk-line-wrap sk-foot-left"><div class="skeleton sk-foot-left-bar"></div></div>
      <div class="sk-line-wrap sk-foot-right"><div class="skeleton sk-foot-right-bar"></div></div>
    </div>
  </div>`
}

function tasksContentCell(withAbnormal = false, withFee = false, measure = 's4.tasks.content.cell') {
  return `<div class="cell task-cell" data-measure="${measure}">
    <div class="row">
      <div class="company">甲便利店</div>
      <div class="task-status tag--status status-tone--delivering" data-measure="s4.tasks.statusPill">待配送</div>
    </div>
    <div class="muted task-line">张三 · 13800000000</div>
    <div class="muted task-line">科技南路 16 号</div>
    <div class="muted task-line">上午 · 4 件 · 估重 15 kg</div>
    ${withFee ? '<div class="muted task-line">预估配送费 ¥24.00</div>' : ''}
    ${withAbnormal ? '<div class="task-line"><span class="tag tag-warn">异常：收货人暂时不在店内</span></div>' : ''}
    <div class="row task-line">
      <div class="muted">任务号 <span class="mono num">SH20261215001</span></div>
      <div class="price num">¥10.00</div>
    </div>
  </div>`
}

const tasksSearch = `<div class="search">
  <input class="input search-input" placeholder="搜索订单号/任务号/门店/地址" />
  <div class="btn btn-primary btn-small">搜索</div>
</div>`

const tasksTabs = (active = 0) => `<div class="tabs tabs--pill">
  ${['待配送', '配送中', '异常', '已签收'].map((label, i) => `<div class="tab${i === active ? ' tab-active' : ''}">${label}</div>`).join('')}
</div>`

const tasksHtml = pageHtml({
  title: 'HARNESS · S4 我的配送',
  pageCssList: ['miniprogram/packages/delivery/pages/tasks/index.wxss'],
  frames: [
    {
      title: '我的配送 · 首屏骨架（LIST 仅列表区，Tab 与搜索保持可点）',
      html: `<div class="page-plain list-page">${tasksTabs(0)}${tasksSearch}
        <div class="skeleton-host skeleton-host--loading">${tasksSkeleton(false, false, 's4.tasks.skeleton.cell')}${tasksSkeleton(false, false, 's4.tasks.skeleton.cell2')}</div>
      </div>`,
      note: '骨架/内容单行等高（metrics s4.tasks.skeleton.cell / content.cell）；费用全 null 无预估配送费行',
    },
    {
      title: '我的配送 · E1 默认「待配送」无数据',
      html: `<div class="page-plain list-page">${tasksTabs(0)}${tasksSearch}
        <div class="empty" data-measure="s4.tasks.e1">
          ${emptyGlyph('单')}
          <div class="empty__title">还没有待配送任务</div>
          <div class="empty__desc">新派或抢到的任务会显示在这里</div>
          <div class="empty__action">去抢单</div>
        </div>
      </div>`,
      note: 'E1：还没有待配送任务 + 去抢单',
    },
    {
      title: '我的配送 · E2 按状态/关键词筛选无结果',
      html: `<div class="page-plain list-page">${tasksTabs(1)}${tasksSearch}
        <div class="empty" data-measure="s4.tasks.e2">
          ${emptyGlyph('单')}
          <div class="empty__title">没有符合条件的任务</div>
          <div class="empty__desc">试试调整关键词或切换配送状态</div>
          <div class="empty__action">清空筛选条件</div>
        </div>
      </div>`,
      note: 'E2 与 E1 文案可区分；清空筛选停留本页重置回待配送，不改 URL',
    },
    {
      title: '我的配送 · 列表态（状态胶囊；费用全 null 隐藏预估配送费行）',
      html: `<div class="page-plain list-page">${tasksTabs(0)}${tasksSearch}${tasksContentCell(false, false, 's4.tasks.content.cell')}</div>`,
      note: '状态胶囊：配送中 solid 蓝底白字 / 8rpx 圆角；列表价主文本色',
    },
    {
      title: '我的配送 · 异常 Tab 骨架 vs 内容（异常行等高）',
      html: `<div class="page-plain list-page">${tasksTabs(2)}
        <div class="skeleton-host skeleton-host--loading">${tasksSkeleton(true, false, 's4.tasks.skeleton.abnormal')}</div>
        ${tasksContentCell(true, false, 's4.tasks.content.abnormal')}
      </div>`,
      note: '异常 Tab 额外异常行骨架与内容 tag-warn 行等高（metrics skeleton.abnormal / content.abnormal）',
    },
    {
      title: '我的配送 · 费用可见时骨架 vs 内容（预估配送费行等高）',
      html: `<div class="page-plain list-page">${tasksTabs(0)}
        <div class="skeleton-host skeleton-host--loading">${tasksSkeleton(false, true, 's4.tasks.skeleton.fee')}</div>
        ${tasksContentCell(false, true, 's4.tasks.content.fee')}
      </div>`,
      note: '仅当费用字段非空时展示预估配送费行（metrics skeleton.fee / content.fee 等高）',
    },
  ],
})

// ---------------- 4. task/detail ----------------

function detailCardSkeleton(historyRows) {
  const history =
    historyRows === 0
      ? `<div class="sk-line-wrap sk-history-empty"><div class="skeleton sk-history-empty-bar"></div></div>`
      : historyRows === 1
        ? `<div class="sk-history-row"><div class="skeleton sk-history-dot"></div><div class="col history-main"><div class="sk-line-wrap sk-history-text"><div class="skeleton sk-history-text-bar"></div></div><div class="sk-line-wrap sk-history-time"><div class="skeleton sk-history-time-bar"></div></div></div></div>`
        : Array.from({ length: historyRows })
            .map(
              () => `<div class="sk-history-row"><div class="skeleton sk-history-dot"></div><div class="col history-main"><div class="sk-line-wrap sk-history-text"><div class="skeleton sk-history-text-bar"></div></div><div class="sk-line-wrap sk-history-time"><div class="skeleton sk-history-time-bar"></div></div></div></div>`,
            )
            .join('')
  return `<div class="card detail-skeleton">
    <div class="sk-line-wrap sk-card-title"><div class="skeleton sk-title-bar"></div></div>
    ${history}
  </div>`
}

function detailHistoryContent(rows) {
  if (rows === 0) {
    return `<div class="card"><div class="card-title">交接历史</div><div class="empty-inline">等待派单</div></div>`
  }
  return `<div class="card"><div class="card-title">交接历史</div>${Array.from({ length: rows })
    .map(
      () => `<div class="history-row"><div class="history-dot"></div><div class="col history-main"><div>配送员申请 · 已接受 · 车辆故障</div><div class="muted">创建 2026-12-15 10:00 · 决定 2026-12-15 10:10</div></div></div>`,
    )
    .join('')}</div>`
}

function taskDetailSkeleton() {
  return `<div class="page">
    <div class="skeleton-host skeleton-host--loading">
      <div class="card detail-skeleton" data-measure="s4.detail.skeleton.card1">
        <div class="row">
          <div class="sk-line-wrap sk-status-line"><div class="skeleton sk-status-bar"></div></div>
          <div class="skeleton skeleton--block sk-tag"></div>
        </div>
        ${[1, 2, 3, 4, 5, 6, 7, 8]
          .map(
            (i) => `<div class="row-line">
          <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar"></div></div>
          <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar sk-value-bar--${i}"></div></div>
        </div>`,
          )
          .join('')}
      </div>
      <div class="card detail-skeleton" data-measure="s4.detail.skeleton.card2">
        <div class="sk-line-wrap sk-card-title"><div class="skeleton sk-title-bar"></div></div>
        <div class="route8">
          <div class="route-node">
            <div class="skeleton skeleton--block sk-route-dot"></div>
            <div class="col route-main">
              <div class="sk-line-wrap sk-route-title"><div class="skeleton sk-route-title-bar"></div></div>
              <div class="sk-line-wrap sk-route-desc"><div class="skeleton sk-route-desc-bar"></div></div>
            </div>
          </div>
          <div class="route-node">
            <div class="skeleton skeleton--block sk-route-dot"></div>
            <div class="col route-main">
              <div class="sk-line-wrap sk-route-title"><div class="skeleton sk-route-title-bar sk-route-title-bar--short"></div></div>
              <div class="sk-line-wrap sk-route-desc"><div class="skeleton sk-route-desc-bar sk-route-desc-bar--short"></div></div>
            </div>
          </div>
        </div>
        <div class="row-line">
          <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar"></div></div>
          <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar sk-value-bar--2"></div></div>
        </div>
      </div>
      <div class="card detail-skeleton" data-measure="s4.detail.skeleton.card3">
        <div class="sk-line-wrap sk-card-title"><div class="skeleton sk-title-bar"></div></div>
        <div class="sk-line-wrap sk-history-empty">
          <div class="skeleton sk-history-empty-bar"></div>
        </div>
      </div>
    </div>
  </div>`
}

const detailContentCard1 = `<div class="card" data-measure="s4.detail.content.card1">
  <div class="row">
    <div class="status status-tone--delivering" data-measure="s4.detail.statusText">待配送</div>
    <div class="tag tag-warn num">货到付款 ¥10.00</div>
  </div>
  <div class="row-line"><div class="muted">任务号</div><div class="mono num">SH20261215001</div></div>
  <div class="row-line"><div class="muted">订单号</div><div class="mono num">XS20261215001</div></div>
  <div class="row-line"><div class="muted">客户公司</div><div>甲便利店</div></div>
  <div class="row-line"><div class="muted">仓库</div><div>深圳仓</div></div>
  <div class="row-line"><div class="muted">期望时段</div><div>上午</div></div>
  <div class="row-line"><div class="muted">件数 / 估重</div><div>4 件 · 15 kg</div></div>
  <div class="row-line"><div class="muted">开始配送</div><div>—</div></div>
  <div class="row-line"><div class="muted">签收时间</div><div>—</div></div>
</div>`

const detailContentCard2 = `<div class="card" data-measure="s4.detail.content.card2">
  <div class="card-title">收货信息</div>
  <div class="route8">
    <div class="route-node">
      <div class="route-dot route-dot--pick" data-measure="s4.detail.routePick">取</div>
      <div class="col route-main">
        <div class="route-title">深圳仓</div>
        <div class="muted route-desc">约 4.2 km · 15 分钟</div>
      </div>
    </div>
    <div class="route-node">
      <div class="route-dot route-dot--drop" data-measure="s4.detail.routeDrop">送</div>
      <div class="col route-main">
        <div class="route-title">南山区 · 科技园</div>
        <div class="muted route-desc">科技南路 16 号</div>
      </div>
    </div>
  </div>
  <div class="row-line"><div class="muted">收货人</div><div>张三 13800000000</div></div>
</div>`

const adaptiveFrame = `<div class="page">
  <div class="harness-subcap">0 条 · 骨架</div>
  <div data-measure="s4.detail.skeleton.history0">${detailCardSkeleton(0)}</div>
  <div class="harness-subcap">0 条 · 内容（等待派单）</div>
  <div data-measure="s4.detail.content.history0">${detailHistoryContent(0)}</div>
  <div class="harness-subcap">1 条 · 骨架</div>
  <div data-measure="s4.detail.skeleton.history1">${detailCardSkeleton(1)}</div>
  <div class="harness-subcap">1 条 · 内容</div>
  <div data-measure="s4.detail.content.history1">${detailHistoryContent(1)}</div>
  <div class="harness-subcap">2 条（≥2）· 骨架</div>
  <div data-measure="s4.detail.skeleton.history2">${detailCardSkeleton(2)}</div>
  <div class="harness-subcap">2 条（≥2）· 内容</div>
  <div data-measure="s4.detail.content.history2">${detailHistoryContent(2)}</div>
</div>`

const taskDetailHtml = pageHtml({
  title: 'HARNESS · S4 配送任务详情',
  pageCssList: ['miniprogram/packages/delivery/pages/task/detail/index.wxss'],
  frames: [
    {
      title: '任务详情 · 首屏骨架（状态卡 8 字段行 + 路线卡 + 交接历史默认 0 条单行）',
      html: taskDetailSkeleton(),
      note: '三卡与内容逐项相等；费用全 null 隐藏预估配送费行；默认「等待派单」交接历史 91px=91px',
    },
    {
      title: '任务详情 · E6 加载失败 / 8s 超时',
      html: `<div class="page">${e6('s4.detail.e6')}</div>`,
      note: '整页 E6：内容没加载出来 / 网络正常时重试一次通常能恢复 / 重新加载',
    },
    {
      title: '任务详情 · E3 越权（规范原文，唯一「回到工作台」去向）',
      html: `<div class="page"><div class="empty" data-measure="s4.detail.e3">
        ${emptyGlyph('配')}
        <div class="empty__title">这单不属于你的配送任务</div>
        <div class="empty__desc">转单完成后由新配送员负责，可在工作台查看自己的任务</div>
        <div class="empty__action">回到工作台</div>
      </div></div>`,
      note: '403 / 404 统一整页 E3，不暴露任务存在性；操作去向：配送员工作台',
    },
    {
      title: '任务详情 · 内容态（纯文字状态 + route8 + 等待派单；费用全 null 隐藏费用行）',
      html: `<div class="page">
        ${detailContentCard1}
        ${detailContentCard2}
        <div class="card" data-measure="s4.detail.content.card3"><div class="card-title">交接历史</div><div class="empty-inline">等待派单</div></div>
      </div>`,
      note: '状态文字只用 .status-tone--*（无胶囊）；预估配送费受 R12 成本可见性限制，缺失隐藏整行',
    },
    {
      title: '交接历史骨架自适应（0/1/≥2 条骨架与内容等高）',
      html: adaptiveFrame,
      note: '骨架按真实条数渲染：0 条 91=91、1 条 110=110、≥2 条按条数 160=160（metrics s4.detail.*.history*）',
    },
  ],
})

// ---------------- 5. fees ----------------

function feesSkeleton() {
  return `<div class="page-plain">
    <div class="skeleton-host skeleton-host--loading">
      <div class="card" data-measure="s4.fees.skeleton.summary">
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
        <div class="sk-line-wrap sk-tip-line sk-tip-line--next"><div class="skeleton sk-tip-bar sk-tip-bar--short"></div></div>
        <div class="skeleton skeleton--block sk-settle-btn"></div>
      </div>
      <div class="card-title list-title sk-list-title"><div class="skeleton sk-list-title-bar"></div></div>
      ${[1, 2]
        .map(
          (i) => `<div class="cell fee-cell"${i === 1 ? ' data-measure="s4.fees.skeleton.cell"' : ''}>
        <div class="row">
          <div class="sk-line-wrap sk-fee-task"><div class="skeleton sk-fee-task-bar"></div></div>
          <div class="sk-line-wrap sk-fee-amount"><div class="skeleton sk-fee-amount-bar"></div></div>
        </div>
        <div class="sk-line-wrap sk-fee-line"><div class="skeleton sk-fee-line-bar"></div></div>
        <div class="sk-line-wrap sk-fee-line"><div class="skeleton sk-fee-line-bar sk-fee-line-bar--short"></div></div>
      </div>`,
        )
        .join('')}
    </div>
  </div>`
}

const feesSummaryContent = `<div class="card">
  <div class="row month-row">
    <div class="card-title month-title">配送费月汇总</div>
    <picker class="month-picker"><div class="picker-value num">2026-12 ›</div></picker>
  </div>
  <div class="summary-hero">
    <div class="muted">本月配送费</div>
    <div class="summary-total price num">¥24.00</div>
  </div>
  <div class="summary-grid">
    <div class="summary-cell"><div class="summary-num num">1</div><div class="summary-label">本月签收单量</div></div>
    <div class="summary-cell"><div class="summary-num num">¥0.00</div><div class="summary-label">已结</div></div>
    <div class="summary-cell"><div class="summary-num num">¥24.00</div><div class="summary-label">待结</div></div>
  </div>
  <div class="muted settle-tip">当前仅展示配送费计提，结算与提成暂未开放；已结恒为 0。</div>
  <div class="btn btn-plain btn-small btn-disabled">结算入口（即将开放）</div>
</div>`

const feesHtml = pageHtml({
  title: 'HARNESS · S4 我的配送费',
  pageCssList: ['miniprogram/packages/delivery/pages/fees/index.wxss'],
  frames: [
    {
      title: '我的配送费 · 首屏骨架（汇总卡 + 逐单明细卡，逐项同构）',
      html: feesSkeleton(),
      note: '汇总卡/明细卡与内容等高（metrics s4.fees.skeleton.* / content.*）',
    },
    {
      title: '我的配送费 · E6 加载失败 / 8s 超时',
      html: `<div class="page-plain">${e6('s4.fees.e6')}</div>`,
      note: '整页 E6；失败分支不翻 loaded，重试重新进入骨架',
    },
    {
      title: '我的配送费 · E1 本月还没有签收单（切换月份 88rpx 触控区）',
      html: `<div class="page-plain">
        <div class="card">${feesSummaryContent.replace(/^<div class="card">|<\/div>$/g, '')}</div>
        <div class="empty" data-measure="s4.fees.empty">
          ${emptyGlyph('费')}
          <div class="empty__title">本月还没有签收单</div>
          <div class="empty__desc">切换月份查看其他月份的签收与配送费</div>
          <picker class="empty-month-picker" data-measure="s4.fees.monthPicker"><div class="empty__action empty-month-action" data-measure="s4.fees.monthAction">切换月份</div></picker>
        </div>
      </div>`,
      note: '页面文案已去掉 M3/M4 内部术语；外层 picker 44px 触控区，内层空态按钮 32px',
    },
    {
      title: '我的配送费 · 内容态（汇总 + 逐单明细，列表价主文本色）',
      html: `<div class="page-plain">
        <div class="card" data-measure="s4.fees.content.summary">${feesSummaryContent.replace(/^<div class="card">|<\/div>$/g, '')}</div>
        <div class="card-title list-title">逐单计费依据</div>
        <div class="cell fee-cell" data-measure="s4.fees.content.cell">
          <div class="row">
            <div class="strong mono num">SH20261215001</div>
            <div class="price num">¥24.00</div>
          </div>
          <div class="muted fee-line">订单号 <span class="mono num">XS20261215001</span></div>
          <div class="muted fee-line">签收时间 2026-12-15 14:20</div>
        </div>
      </div>`,
      note: '汇总主金额 40rpx/600 价格色；逐单列表价主文本色；与骨架等高',
    },
  ],
})

// ---------------- 6. sign ----------------

const signFormHtml = `<div class="page">
  <div class="card">
    <div class="card-title">签收人</div>
    <input class="input" value="张三" data-measure="s4.sign.input" />
  </div>
  <div class="card">
    <div class="card-title">签收凭证（选填）</div>
    <div class="proofs">
      <div class="proof">
        <div class="proof-image proof-image--mock" data-measure="s4.sign.proofImage">凭证</div>
        <div class="proof-remove">移除</div>
      </div>
    </div>
    <div class="btn btn-plain btn-small">重新选择图片</div>
    <div class="hint">仅支持 JPG / PNG，单张不超过 5MB；上传不等于财务收到原件。</div>
  </div>
  <div class="card">
    <div class="card-title">实收数量</div>
    <div class="item-row">
      <div class="col item-main"><div class="item-name">青屿小麦啤酒</div><div class="muted">500ml×12 · 箱 × 4</div></div>
      <input class="input qty-input" value="4" data-measure="s4.sign.qtyInput" />
    </div>
  </div>
  <div class="card">
    <div class="card-title">回收抵扣（仅货到付款）</div>
    <div class="muted empty-inline">没有可回收商品</div>
  </div>
  <div class="card">
    <div class="card-title">代收与试算</div>
    <div class="row-line"><div class="muted">原应收</div><div class="num">¥10.00</div></div>
    <div class="row-line"><div class="muted">回收抵扣合计</div><div class="num">¥0.00</div></div>
    <div class="row-line"><div class="muted">实收金额（元）</div><input class="input amount-input" value="10.00" /></div>
    <div class="row-line"><div class="muted">支付渠道</div><div class="picker-value">现金 ›</div></div>
    <div class="divider"></div>
    <div class="row-line"><div class="muted">本次计费数量</div><div class="num">4 件</div></div>
    <div class="row-line"><div class="muted">本次计费金额</div><div class="price num">¥8.00</div></div>
  </div>
  <div class="bar" data-measure="s4.sign.bar">
    <div class="bar-total"><div class="muted">本次计费金额</div><div class="price total num">¥8.00</div></div>
    <div class="btn btn-primary">确认签收</div>
  </div>
</div>`

const signHtml = pageHtml({
  title: 'HARNESS · S4 签收',
  pageCssList: ['miniprogram/packages/delivery/pages/sign/index.wxss'],
  frames: [
    {
      title: '签收 · 表单（无骨架，进入即渲染；凭证上传/预览/移除）',
      html: signFormHtml,
      note: 'WXML 无 skeleton 节点；凭证预览 180rpx 圆角 24rpx；提交中仅按钮 loading',
    },
    {
      title: '签收 · 凭证上传失败态（保留图片 + 重试上传）',
      html: `<div class="page-plain">
        <div class="card">
          <div class="card-title">签收凭证（选填）</div>
          <div class="proofs">
            <div class="proof">
              <div class="proof-image proof-image--mock">凭证</div>
              <div class="proof-remove">移除</div>
            </div>
          </div>
          <div class="btn btn-plain btn-small">重新选择图片</div>
          <div class="hint">仅支持 JPG / PNG，单张不超过 5MB；上传不等于财务收到原件。</div>
          <div class="field-error">上传失败</div>
          <div class="empty__link">复制 request_id：req-proof</div>
          <div class="btn btn-plain btn-small retry-proof">重试上传</div>
        </div>
      </div>`,
      note: '上传失败保留同一张图幂等键，重试复用；支持移除后重新选择',
    },
    {
      title: '签收 · E6 加载失败（有网请求失败）',
      html: `<div class="page">${e6('s4.sign.e6')}</div>`,
      note: '整页 E6：内容没加载出来 / 网络正常时重试一次通常能恢复 / 重新加载',
    },
    {
      title: '签收 · E7 网络断开（表单离线不用 E6 文案）',
      html: `<div class="page">${e7('s4.sign.e7')}</div>`,
      note: 'status=0 离线走 E7：网络已断开 / 检查网络后下拉刷新，已加载的内容仍可查看 / 重新加载',
    },
  ],
})

// ---------------- 7. transfer ----------------

const transferFormCards = `<div class="card">
  <div class="card-title">待我确认的转单</div>
  <div class="incoming-row">
    <div class="row"><div class="strong">陈曦 申请转单</div><div class="muted">2026-12-15 10:00</div></div>
    <div class="muted incoming-line">任务号 <span class="mono num">SH20261215001</span></div>
    <div class="muted incoming-line">原因：车辆故障</div>
    <div class="row-gap incoming-actions">
      <div class="btn btn-plain btn-small">拒绝</div>
      <div class="btn btn-primary btn-small">接受</div>
    </div>
  </div>
</div>
<div class="card">
  <div class="card-title">申请转单</div>
  <div class="muted incoming-line">任务号 <span class="mono num">SH20261215001</span></div>
  <div class="row-line"><div class="muted">接收人</div><div class="picker-value">陈曦 ›</div></div>
  <textarea class="textarea reason-input" placeholder="请填写转单原因（必填，最多 200 字）"></textarea>
  <div class="btn btn-primary apply-btn" data-measure="s4.transfer.applyBtn">提交转单申请</div>
</div>`

const transferHtml = pageHtml({
  title: 'HARNESS · S4 转单',
  pageCssList: ['miniprogram/packages/delivery/pages/transfer/index.wxss'],
  frames: [
    {
      title: '转单 · 表单（无骨架）',
      html: `<div class="page-plain">${transferFormCards}</div>`,
      note: '表单页不铺骨架；待我确认空态「还没有待确认的转单申请」；无候选提示「没有可转单的配送员」',
    },
    {
      title: '转单 · 待确认列表失败（内联错误框，不遮表单）',
      html: `<div class="page-plain">
        <div class="error-box">
          <div>网络异常</div>
          <div class="error-actions"><div>重新加载</div><div>复制 request_id：req-test</div></div>
        </div>
        ${transferFormCards}
      </div>`,
      note: '待确认列表失败只做内联错误框，申请转单表单仍可见可操作（不整页 E6）',
    },
    {
      title: '转单 · E6 任务详情加载失败（有网）',
      html: `<div class="page-plain">${e6('s4.transfer.e6')}</div>`,
      note: '仅任务详情加载失败整页 E6',
    },
    {
      title: '转单 · E7 任务详情离线（不用 E6 文案）',
      html: `<div class="page-plain">${e7('s4.transfer.e7')}</div>`,
      note: 'status=0 离线走 E7 文案',
    },
  ],
})

// ---------------- 8. reject ----------------

const rejectHtml = pageHtml({
  title: 'HARNESS · S4 拒收',
  pageCssList: ['miniprogram/packages/delivery/pages/reject/index.wxss'],
  frames: [
    {
      title: '拒收 / 异常登记 · 表单（无骨架）',
      html: `<div class="page-plain">
        <div class="card">
          <div class="row-line"><div class="muted">任务号</div><div class="mono num">SH20261215001</div></div>
          <div class="row-line"><div class="muted">当前状态</div><div class="status-value status-tone--delivering">待配送</div></div>
        </div>
        <div class="card">
          <div class="card-title">处理方式</div>
          <div class="action-item action-active" data-measure="s4.reject.action"><div class="strong">重新配送</div><div class="muted">异常重派：任务回到待配送，责任人保留</div></div>
          <div class="action-item"><div class="strong">退回仓库</div><div class="muted">整单拒收：生成退货入库单，仓库验收后关单，配送费为 0</div></div>
        </div>
        <div class="card">
          <div class="card-title">原因（必填）</div>
          <textarea class="textarea" placeholder="请填写拒收或无法送达原因（最多 200 字）"></textarea>
        </div>
        <div class="btn btn-primary submit-btn" data-measure="s4.reject.submit">提交登记</div>
      </div>`,
      note: '表单页不铺骨架；状态文字只用 .status-tone--*；选中态 brand-500 + brand-50',
    },
    {
      title: '拒收 / 异常登记 · E6 有网加载失败（整页）',
      html: `<div class="page-plain">${e6('s4.reject.e6')}</div>`,
      note: '整页 E6：内容没加载出来 / 网络正常时重试一次通常能恢复 / 重新加载',
    },
    {
      title: '拒收 / 异常登记 · E7 离线（不用 E6 文案）',
      html: `<div class="page-plain">${e7('s4.reject.e7')}</div>`,
      note: 'status=0 离线走 E7 文案',
    },
  ],
})

// ---------------- 9. 状态标签证明 ----------------

const statusLabelHtml = pageHtml({
  title: 'HARNESS · S4 状态标签证明（胶囊 vs 纯文字）',
  pageCssList: [
    'miniprogram/packages/delivery/pages/tasks/index.wxss',
    'miniprogram/packages/delivery/pages/task/detail/index.wxss',
    'miniprogram/packages/delivery/pages/reject/index.wxss',
  ],
  frames: [
    {
      title: '我的配送 · 状态胶囊 .tag--status + .status-tone--*',
      html: `<div class="page-plain list-page">
        <div class="cell task-cell">
          <div class="row">
            <div class="company">甲便利店</div>
            <div class="task-status tag--status status-tone--delivering" data-measure="s4.status.pillDelivering">待配送</div>
          </div>
          <div class="row task-line" style="margin-top:12px">
            <div class="task-status tag--status status-tone--completed" data-measure="s4.status.pillCompleted">已签收</div>
            <div class="task-status tag--status status-tone--cancelled" data-measure="s4.status.pillCancelled">已取消</div>
            <div class="task-status tag--status status-tone--exception" data-measure="s4.status.pillException">异常</div>
          </div>
        </div>
      </div>`,
      note: '胶囊只挂 .tag--status；六语义色 + 文案同时承载信息',
    },
    {
      title: '任务详情 · 纯文字 .status-tone--*（无 .tag--status）',
      html: `<div class="page"><div class="card">
        <div class="row">
          <div class="status status-tone--delivering" data-measure="s4.status.plainDetail">待配送</div>
          <div class="muted">2026-12-15 10:00</div>
        </div>
      </div></div>`,
      note: '背景透明 / padding 0 / 无描边 / 无圆角（metrics s4.status.plainDetail）',
    },
    {
      title: '拒收 · 纯文字 .status-tone--*（无 .tag--status）',
      html: `<div class="page-plain"><div class="card">
        <div class="row-line">
          <div class="muted">当前状态</div>
          <div class="status-value status-tone--delivering" data-measure="s4.status.plainReject">待配送</div>
        </div>
      </div></div>`,
      note: '纯文字状态只引用 .status-tone--*，不被 S2 胶囊样式波及',
    },
  ],
})

fs.mkdirSync(OUT_DIR, { recursive: true })
const outputs = {
  'mini-s4-home.html': homeHtml,
  'mini-s4-pool.html': poolHtml,
  'mini-s4-tasks.html': tasksHtml,
  'mini-s4-task-detail.html': taskDetailHtml,
  'mini-s4-fees.html': feesHtml,
  'mini-s4-sign.html': signHtml,
  'mini-s4-transfer.html': transferHtml,
  'mini-s4-reject.html': rejectHtml,
  'mini-s4-status-label.html': statusLabelHtml,
}
for (const [name, html] of Object.entries(outputs)) {
  fs.writeFileSync(path.join(OUT_DIR, name), html)
  console.log(`wrote docs/ui-refresh/S4/evidence/${name}`)
}
