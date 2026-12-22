#!/usr/bin/env node
/**
 * 小程序 CSS 量取 harness 构建脚本（S1 §7 入库项，S2 返工版）。
 *
 * 用途：把真实的 tokens.wxss / app.wxss / 页面 wxss 按 750rpx = 375px 折算后
 * 放进 Chrome 渲染，量取骨架尺寸、空态尺寸、语义状态色、骨架/内容同构高度与页面关键样式。
 * 这是 CSS 级验证 harness，不冒充微信开发者工具或真机截图。
 *
 * 用法：
 *   node docs/ui-refresh/tools/build-mini-harness.mjs
 * 产物：
 *   docs/ui-refresh/S2/evidence/mini-s2-*.html（5 页 + skeleton-compare + foundation）
 * 随后可用 Chrome headless 截图 / --dump-dom 读取 #harness-metrics。
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const OUT_DIR = path.join(ROOT, 'docs/ui-refresh/S2/evidence')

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
    transform: translateZ(0);
    background: var(--color-bg-page);
    border-radius: 18px;
    border: 1px solid #d7deea;
    box-shadow: 0 10px 30px rgba(18, 35, 66, 0.08);
  }
  .harness-phone--tall { height: 980px; }
  .harness-phone--auto { height: auto; min-height: 120px; padding-bottom: 12px; }
  .harness-phone .bar { position: absolute; }
  .harness-phone .tabs--pill { margin: 12px 12px 0; }
  .harness-phone .page-plain > .tabs--pill { margin: 0 0 12px; }
  .harness-compare-row { display: flex; gap: 18px; align-items: flex-start; margin-bottom: 18px; }
`

function metricsScript() {
  return `
<script>
  const PROPS = [
    'display', 'width', 'height', 'minWidth', 'minHeight', 'maxWidth',
    'paddingTop', 'paddingBottom', 'paddingLeft', 'paddingRight', 'gap',
    'fontSize', 'lineHeight', 'fontWeight', 'fontFamily',
    'color', 'backgroundColor', 'backgroundImage', 'borderColor', 'borderWidth', 'borderRadius',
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

function pageHtml({ title, pageCss, frames, extraCss = '' }) {
  const css = [
    convertWxss(read('miniprogram/styles/tokens.wxss')),
    convertWxss(read('miniprogram/app.wxss')),
    pageCss ? convertWxss(read(pageCss)) : '',
    HARNESS_CSS,
    extraCss,
  ].join('\n')
  const body = frames
    .map(
      (frame) => `
    <div class="harness-item">
      <div class="harness-cap">${frame.title}</div>
      <div class="harness-phone ${frame.tall ? 'harness-phone--tall' : ''} ${frame.auto ? 'harness-phone--auto' : ''}">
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
  <div class="harness-badge">HARNESS · CSS 级量取（真实 WXSS 按 750rpx=375px 折算，Chrome 渲染；非微信开发者工具截图）</div>
  <div class="harness-grid">${body}</div>
  <pre id="harness-metrics" style="display:none"></pre>
  ${metricsScript()}
</body>
</html>`
}

function compareHtml({ title, pageCss, rows }) {
  const css = [
    convertWxss(read('miniprogram/styles/tokens.wxss')),
    convertWxss(read('miniprogram/app.wxss')),
    pageCss ? convertWxss(read(pageCss)) : '',
    HARNESS_CSS,
  ].join('\n')
  const body = rows
    .map(
      (row) => `
  <div class="harness-compare-row">
    <div class="harness-item">
      <div class="harness-cap">${row.title} · 骨架（内容出现前）</div>
      <div class="harness-phone harness-phone--auto">${row.skeleton}</div>
    </div>
    <div class="harness-item">
      <div class="harness-cap">${row.title} · 内容（内容出现后）</div>
      <div class="harness-phone harness-phone--auto">${row.content}</div>
    </div>
  </div>`,
    )
    .join('')
  return `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<title>${title}</title>
<style>${css}</style>
</head>
<body>
  <div class="harness-badge">HARNESS · 骨架/内容同构对比（同一 WXSS、同一宽度；非微信开发者工具截图）</div>
  ${body}
  <pre id="harness-metrics" style="display:none"></pre>
  ${metricsScript()}
</body>
</html>`
}

const brand = `<div class="brand"><div class="brand-title">订货</div><div class="brand-sub">客户自助下单与业务员代客下单</div></div>`
const mockNotice = `<div class="dev-mock-notice">开发期 Mock 登录（baseUrl 为空、未连接后端）</div>`

const indexEntries = [
  ['活', '活动首页'],
  ['信', '消息中心'],
  ['车', '购物车'],
  ['单', '我的订单'],
  ['券', '我的券'],
  ['售', '我的售后'],
  ['客', '代客下单'],
  ['配', '配送工作台'],
]

const indexSkeleton = `<div class="page-plain">${brand}${mockNotice}
  <div class="skeleton-host skeleton-host--loading" data-measure="index.skeleton.host">
    <div class="card" data-measure="index.skeleton.card">
      <div class="row">
        <div class="col">
          <div class="sk-line-wrap sk-identity-code"><div class="skeleton sk-identity-code-bar"></div></div>
          <div class="sk-line-wrap sk-identity-meta"><div class="skeleton sk-identity-meta-bar"></div></div>
        </div>
        <div class="skeleton sk-tag"></div>
      </div>
    </div>
    <div class="shortcuts" data-measure="index.skeleton.shortcuts">
      ${Array.from({ length: 8 }, () => `<div class="entry">
        <div class="skeleton skeleton--block sk-entry-icon"></div>
        <div class="entry-name entry-name-skeleton"><div class="skeleton sk-entry-name"></div></div>
      </div>`).join('')}
    </div>
  </div>
</div>`

const indexContent = `<div class="page-plain">${brand}${mockNotice}
  <div class="card" data-measure="index.content.card">
    <div class="row">
      <div class="col">
        <div class="strong">KHDEV000001</div>
        <div class="muted">客户 · 开发期 Mock 客户</div>
      </div>
      <div class="tag">可代客下单</div>
    </div>
  </div>
  <div class="shortcuts" data-measure="index.content.shortcuts">
    ${indexEntries.map(([glyph, name]) => `<div class="entry"><div class="entry-icon">${glyph}</div><div class="entry-name">${name}</div></div>`).join('')}
  </div>
  <div class="logout">退出登录</div>
</div>`

const indexHtml = pageHtml({
  title: 'HARNESS · S2 首页',
  pageCss: 'miniprogram/pages/index/index.wxss',
  frames: [
    {
      title: '首页 · 首屏骨架（身份卡 + 8 个格位）',
      html: indexSkeleton,
      note: '与真实已登录首屏同构：身份卡 2 行（42/34rpx）+ 标签 40rpx + shortcuts 8 格（80rpx 图标 + 34rpx 文案）',
    },
    {
      title: '首页 · E4 未登录整页引导 + 手机号登录',
      html: `<div class="page-plain">${brand}${mockNotice}
        <div class="empty empty--inline login-guide" data-measure="index.e4.guide">
          <div class="empty__icon empty-glyph" data-measure="index.e4.icon">登</div>
          <div class="empty__title" data-measure="index.e4.title">登录后查看专属采购价</div>
          <div class="empty__desc" data-measure="index.e4.desc">采购价与库存仅对已审核客户开放，浏览商品不受影响</div>
        </div>
        <div class="card">
          <div class="card-title">手机号登录</div>
          <input class="input" placeholder="请输入手机号" />
          <div class="muted login-tip">开发期用手机号直接建立客户会话，生产环境由微信授权登录。</div>
          <div class="btn btn-primary login-btn" data-measure="index.e4.login">立即登录</div>
        </div>
      </div>`,
      note: 'E4 文案逐字照抄；未登录无令牌时不经过骨架，直接进入本页',
    },
    {
      title: '首页 · 已登录（身份卡 + shortcuts 宫格）',
      html: indexContent,
      note: '与左侧骨架同构，内容出现时身份卡与宫格位置不位移；onShow 有 loaded 缓存时静默刷新不闪骨架',
    },
  ],
})

function cartSkeletonCell() {
  return `<div class="cell" data-measure="cart.skeleton.cell">
    <div class="row">
      <div class="col item-main">
        <div class="sk-line-wrap sk-cart-name"><div class="skeleton sk-cart-name-bar"></div></div>
        <div class="sk-line-wrap sk-cart-spec"><div class="skeleton sk-cart-spec-bar"></div></div>
      </div>
      <div class="item-price">
        <div class="sk-line-wrap sk-cart-price"><div class="skeleton sk-cart-price-bar"></div></div>
        <div class="sk-line-wrap sk-cart-unit"><div class="skeleton sk-cart-unit-bar"></div></div>
      </div>
    </div>
    <div class="row item-foot">
      <div class="sk-line-wrap sk-cart-source"><div class="skeleton sk-cart-source-bar"></div></div>
      <div class="row-gap">
        <div class="skeleton skeleton--block sk-cart-step"></div>
        <div class="sk-line-wrap sk-cart-qty"><div class="skeleton sk-cart-qty-bar"></div></div>
        <div class="skeleton skeleton--block sk-cart-step"></div>
        <div class="sk-line-wrap sk-cart-remove"><div class="skeleton sk-cart-remove-bar"></div></div>
      </div>
    </div>
  </div>`
}

function cartRealCell(measure = '') {
  return `<div class="cell"${measure ? ` data-measure="${measure}"` : ''}>
    <div class="row">
      <div class="col item-main">
        <div class="item-name">青屿小麦啤酒</div>
        <div class="muted">500ml × 12 · 箱</div>
      </div>
      <div class="item-price">
        <div class="price num">¥68.00</div>
        <div class="muted num">单价 ¥50.00</div>
      </div>
    </div>
    <div class="row item-foot">
      <div class="muted">客户专属价</div>
      <div class="row-gap">
        <div class="stepper-btn">−</div>
        <div class="stepper-qty num">2</div>
        <div class="stepper-btn">+</div>
        <div class="remove">删除</div>
      </div>
    </div>
  </div>`
}

const cartSkeleton = `<div class="page">
  <div class="skeleton-host skeleton-host--loading" data-measure="cart.skeleton.host">
    ${Array.from({ length: 3 }, () => cartSkeletonCell()).join('')}
  </div>
</div>`

const cartContent = `<div class="page">
  ${cartRealCell('cart.content.cell')}
  ${cartRealCell('cart.content.cell2')}
  <div class="bar">
    <div class="bar-total">
      <div class="muted">合计（不含运费）</div>
      <div class="price total num" data-measure="cart.total.price">¥100.00</div>
    </div>
    <div class="btn btn-primary">去结算</div>
  </div>
</div>`

const cartHtml = pageHtml({
  title: 'HARNESS · S2 购物车',
  pageCss: 'miniprogram/pages/cart/index.wxss',
  frames: [
    {
      title: '购物车 · 首屏骨架（按真实 .cell 分行，无商品图）',
      html: cartSkeleton,
      note: '每个 .cell 一行；行高与真实商品行一致（名称 42rpx / 规格 38rpx / 价格 38rpx / 步进器 56rpx）',
    },
    {
      title: '购物车 · E1 空态（购物车是空的 + 去逛逛）',
      html: `<div class="page">
        <div class="empty" data-measure="cart.empty">
          <div class="empty__icon empty-glyph" data-measure="cart.empty.icon">车</div>
          <div class="empty__title" data-measure="cart.empty.title">购物车是空的</div>
          <div class="empty__action" data-measure="cart.empty.action">去逛逛</div>
        </div>
      </div>`,
      note: 'E1 主操作高 64rpx(32px)、最小宽 240rpx(120px)；bindtap=goBrowse 不变',
    },
    {
      title: '购物车 · 列表态（与骨架同构）',
      html: cartContent,
      note: 'C9 列表价主文本色；合计 --font-price 40rpx/52/600 价格色',
    },
  ],
})

function checkoutSkeletonCards() {
  return `
  <div class="card" data-measure="checkout.skeleton.card1">
    <div class="row-line">
      <div class="sk-line-wrap sk-label"><div class="skeleton sk-label-bar"></div></div>
      <div class="sk-line-wrap sk-value"><div class="skeleton sk-value-bar"></div></div>
    </div>
    <div class="divider"></div>
    <div class="row-line">
      <div class="sk-line-wrap sk-label"><div class="skeleton sk-label-bar"></div></div>
      <div class="sk-line-wrap sk-value"><div class="skeleton sk-value-bar sk-value-bar--short"></div></div>
    </div>
    <div class="sk-line-wrap addr-detail sk-addr-detail"><div class="skeleton sk-addr-bar"></div></div>
  </div>
  <div class="card" data-measure="checkout.skeleton.card2">
    <div class="sk-line-wrap sk-card-title"><div class="skeleton sk-title-bar"></div></div>
    <div class="goods-row">
      <div class="col goods-main">
        <div class="sk-line-wrap sk-goods-name"><div class="skeleton sk-goods-name-bar"></div></div>
        <div class="sk-line-wrap sk-goods-spec"><div class="skeleton sk-goods-spec-bar"></div></div>
      </div>
      <div class="sk-line-wrap sk-goods-amount"><div class="skeleton sk-goods-amount-bar"></div></div>
    </div>
  </div>
  <div class="card" data-measure="checkout.skeleton.card3">
    <div class="row" data-measure="checkout.skeleton.card3row">
      <div class="sk-line-wrap sk-card-title" data-measure="checkout.skeleton.card3title"><div class="skeleton sk-title-bar"></div></div>
      <div class="sk-line-wrap sk-coupon-count" data-measure="checkout.skeleton.card3count"><div class="skeleton sk-coupon-count-bar"></div></div>
    </div>
    <div class="coupon" data-measure="checkout.skeleton.coupon">
      <div class="sk-line-wrap sk-coupon-face" data-measure="checkout.skeleton.couponface"><div class="skeleton sk-coupon-face-bar"></div></div>
      <div class="col coupon-main" data-measure="checkout.skeleton.couponmain">
        <div class="sk-line-wrap sk-coupon-name" data-measure="checkout.skeleton.couponname"><div class="skeleton sk-coupon-name-bar"></div></div>
        <div class="sk-line-wrap sk-coupon-meta" data-measure="checkout.skeleton.couponmeta">
          <div class="skeleton sk-coupon-meta-bar"></div>
          <div class="skeleton sk-coupon-meta-bar sk-coupon-meta-bar--short"></div>
        </div>
      </div>
    </div>
  </div>`
}

function checkoutRealCards() {
  return `
  <div class="card" data-measure="checkout.content.card1">
    <div class="row-line"><div class="label">发货仓</div><div class="value">深圳仓 ›</div></div>
    <div class="divider"></div>
    <div class="row-line"><div class="label">收货地址</div><div class="value">张三 138****0000 福田区 ›</div></div>
    <div class="muted addr-detail">深圳市福田区示例路 8 号</div>
  </div>
  <div class="card" data-measure="checkout.content.card2">
    <div class="card-title">商品明细</div>
    <div class="goods-row">
      <div class="col goods-main"><div class="goods-name">青屿小麦啤酒</div><div class="muted">500ml · 箱 × 2</div></div>
      <div class="goods-amount num">¥100.00</div>
    </div>
  </div>
  <div class="card" data-measure="checkout.content.card3">
    <div class="row" data-measure="checkout.content.card3row"><div class="card-title" data-measure="checkout.content.card3title">优惠券</div><div class="muted" data-measure="checkout.content.card3count">已选 1 张</div></div>
    <div class="coupon coupon-selected" data-measure="checkout.content.coupon">
      <div class="coupon-face num" data-measure="checkout.coupon.face">¥20</div>
      <div class="col coupon-main" data-measure="checkout.content.couponmain"><div class="coupon-name" data-measure="checkout.content.couponname">整单满 500 减 20</div><div class="muted" data-measure="checkout.content.couponmeta">满 500 元可用 · 有效期至 2026-12-31 23:59</div></div>
      <div class="tag">已选</div>
    </div>
  </div>`
}

const checkoutHtml = pageHtml({
  title: 'HARNESS · S2 结算',
  pageCss: 'miniprogram/pages/checkout/index.wxss',
  frames: [
    {
      title: '结算 · 首屏骨架（按真实卡片结构，无底部操作条）',
      html: `<div class="page"><div class="skeleton-host skeleton-host--loading" data-measure="checkout.skeleton.host">${checkoutSkeletonCards()}</div></div>`,
      note: '地址卡 / 商品明细卡 / 优惠券卡与真实首屏同构；8s 超时切 E6',
    },
    {
      title: '结算 · E6 网络异常 / 8s 超时',
      html: `<div class="page">
        <div class="empty" data-measure="checkout.e6">
          <div class="empty__icon empty-glyph" data-measure="checkout.e6.icon">!</div>
          <div class="empty__title" data-measure="checkout.e6.title">内容没加载出来</div>
          <div class="empty__desc" data-measure="checkout.e6.desc">网络正常时重试一次通常能恢复</div>
          <div class="empty__action" data-measure="checkout.e6.action">重新加载</div>
          <div class="muted load-error-detail">网络异常，请稍后重试</div>
          <div class="empty__link">复制 request_id：req-123</div>
        </div>
      </div>`,
      note: '仅网络异常 / 8s 超时走 E6；保留真实错误与 request_id',
    },
    {
      title: '结算 · 业务态（无可用仓库 / 不可结算 / 不展示价格）',
      html: `<div class="page">
        <div class="empty empty--inline" data-measure="checkout.business">
          <div class="empty__icon empty-glyph">!</div>
          <div class="empty__title">没有可用仓库</div>
          <div class="empty__desc">没有可用仓库，请联系业务员</div>
          <div class="empty__link">重新加载</div>
        </div>
      </div>`,
      note: '不套用 E6「网络正常时重试一次通常能恢复」；按 loadErrorKind 展示业务标题与原因',
    },
    {
      title: '结算 · 内容态（与骨架前 3 卡同构）',
      tall: true,
      html: `<div class="page">${checkoutRealCards()}
        <div class="card">
          <div class="row-line"><div>商品合计</div><div class="num">¥100.00</div></div>
          <div class="row-line"><div>优惠</div><div class="discount num">-¥20.00</div></div>
          <div class="row-line"><div class="strong">应付</div><div class="price num" data-measure="checkout.summary.price">¥80.00</div></div>
        </div>
        <div class="bar">
          <div class="bar-total"><div class="muted">应付</div><div class="price total price-lg num" data-measure="checkout.bar.price-lg">¥80.00</div></div>
          <div class="btn btn-primary">提交订单</div>
        </div>
      </div>`,
      note: '应付吸底条 --font-price-lg 56/64/600；券面额 --font-price 40/52/600 价格色',
    },
  ],
})

const resultSkeleton = `<div class="page">
  <div class="skeleton-host skeleton-host--loading" data-measure="result.skeleton.host">
    <div class="card result-head result-head-skeleton" data-measure="result.skeleton.head">
      <div class="sk-line-wrap sk-result-status-wrap"><div class="skeleton sk-result-status"></div></div>
      <div class="sk-line-wrap sk-result-amount-wrap"><div class="skeleton sk-result-amount"></div></div>
      <div class="sk-line-wrap sk-result-label-wrap"><div class="skeleton sk-result-label"></div></div>
    </div>
    <div class="card" data-measure="result.skeleton.info">
      <div class="row-line" data-measure="result.skeleton.row1">
        <div class="sk-line-wrap sk-result-label-line"><div class="skeleton sk-result-label-bar"></div></div>
        <div class="sk-line-wrap sk-result-value-line sk-result-value-line--first"><div class="skeleton sk-result-value-bar"></div></div>
      </div>
      ${[2, 3, 4].map((i) => `<div class="row-line" data-measure="result.skeleton.row${i}">
        <div class="sk-line-wrap sk-result-label-line"><div class="skeleton sk-result-label-bar"></div></div>
        <div class="sk-line-wrap sk-result-value-line"><div class="skeleton sk-result-value-bar"></div></div>
      </div>`).join('')}
    </div>
    <div class="actions" data-measure="result.skeleton.actions">
      <div class="skeleton skeleton--block sk-result-action"></div>
      <div class="skeleton skeleton--block sk-result-action"></div>
    </div>
  </div>
</div>`

const resultContent = `<div class="page">
  <div class="card result-head" data-measure="result.content.head">
    <div class="result-status tag--status status-tone--to-ship" data-measure="result.status">待发货</div>
    <div class="result-amount num" data-measure="result.amount">¥128.00</div>
    <div class="result-label">应付金额</div>
  </div>
  <div class="card" data-measure="result.content.info">
    <div class="row-line" data-measure="result.content.row1"><div class="muted">订单号</div><div class="order-no mono num">XS202612150128（复制）</div></div>
    <div class="row-line" data-measure="result.content.row2"><div class="muted">支付方式</div><div>货到付款</div></div>
    <div class="row-line" data-measure="result.content.row3"><div class="muted">已付金额</div><div class="num">¥0.00</div></div>
    <div class="row-line" data-measure="result.content.row4"><div class="muted">下单时间</div><div>2026-12-15 14:32</div></div>
  </div>
  <div class="actions" data-measure="result.content.actions">
    <div class="btn btn-plain">查看订单</div>
    <div class="btn btn-plain">返回首页</div>
  </div>
</div>`

const resultHtml = pageHtml({
  title: 'HARNESS · S2 下单结果',
  pageCss: 'miniprogram/pages/order/result/index.wxss',
  frames: [
    {
      title: '下单结果 · 加载骨架（无头图 DETAIL 同构，非白屏）',
      html: resultSkeleton,
      note: 'loading 期间显示结果头 + 4 字段行 + 操作占位；8s 超时切 E6',
    },
    {
      title: '下单结果 · 内容态（与骨架同构；order 已存在时 loading 不盖回骨架）',
      html: resultContent,
      note: '实际来源 .result-head（深色品牌渐变）；金额 56rpx 白字；状态胶囊 = .tag--status + 全局 .status-tone--*',
    },
  ],
})

const orderTabs = ['待付款', '待发货', '配送中', '已完成', '已取消']
  .map(
    (label, i) =>
      `<div class="tab ${i === 1 ? 'tab-active' : ''}"${i === 1 ? ' data-measure="orderlist.tab.active"' : ''}>${label}</div>`,
  )
  .join('')

const statusCases = [
  ['pending-payment', '待付款', 'XS202612150128', '128.00'],
  ['to-ship', '待发货', 'XS202612150129', '96.00'],
  ['delivering', '配送中', 'XS202612150130', '1,280.00'],
  ['completed', '已完成', 'XS202612150131', '68.00'],
  ['cancelled', '已取消', 'XS202612150132', '50.00'],
  ['exception', '异常', 'XS202612150133', '32.00'],
]

function orderSkeletonCell() {
  return `<div class="cell order-cell" data-measure="orderlist.skeleton.cell">
    <div class="row">
      <div class="sk-line-wrap sk-order-no"><div class="skeleton sk-order-no-bar"></div></div>
      <div class="skeleton sk-order-status"></div>
    </div>
    <div class="sk-line-wrap sk-order-meta"><div class="skeleton sk-order-meta-bar"></div></div>
    <div class="row order-foot">
      <div class="sk-line-wrap sk-order-time"><div class="skeleton sk-order-time-bar"></div></div>
      <div class="col order-amount">
        <div class="sk-line-wrap sk-order-amount"><div class="skeleton sk-order-amount-bar"></div></div>
        <div class="sk-line-wrap sk-order-paid"><div class="skeleton sk-order-paid-bar"></div></div>
      </div>
    </div>
  </div>`
}

function orderRealCell([tone, text, no, amount], measure = '') {
  return `<div class="cell order-cell"${measure ? ` data-measure="${measure}"` : ''}>
    <div class="row">
      <div class="order-no mono num">${no}</div>
      <div class="order-status tag--status status-tone--${tone}" data-measure="orderlist.status.${tone}">${text}</div>
    </div>
    <div class="muted order-meta">甲便利店 · 深圳仓 · 客户下单</div>
    <div class="row order-foot">
      <div class="muted">2026-12-15 14:32</div>
      <div class="col order-amount">
        <div class="price num" data-measure="orderlist.price">¥${amount}</div>
        <div class="muted num">货到付款 · 已付 ¥0.00</div>
      </div>
    </div>
  </div>`
}

const orderSkeleton = `<div class="page-plain list-page">
  <div class="tabs tabs--pill" data-measure="orderlist.tabs">${orderTabs}</div>
  <div class="skeleton-host skeleton-host--loading" data-measure="orderlist.skeleton.host">
    ${Array.from({ length: 3 }, () => orderSkeletonCell()).join('')}
  </div>
</div>`

const orderContent = `<div class="page-plain list-page">
  <div class="tabs tabs--pill">${orderTabs}</div>
  ${orderRealCell(statusCases[0], 'orderlist.content.cell')}
  ${orderRealCell(statusCases[1])}
</div>`

const orderListHtml = pageHtml({
  title: 'HARNESS · S2 订单列表',
  pageCss: 'miniprogram/pages/order/list/index.wxss',
  frames: [
    {
      title: '订单列表 · 首屏骨架（按真实 .cell 分行，无商品图）',
      html: orderSkeleton,
      note: '每个 .cell 一行；Tab 高 88rpx(44px) 可点，仅列表区骨架',
    },
    {
      title: '订单列表 · E1 正常无数据（按 Tab 微调首句）',
      html: `<div class="page-plain list-page">
        <div class="tabs tabs--pill">${orderTabs}</div>
        <div class="empty" data-measure="orderlist.e1">
          <div class="empty__icon empty-glyph" data-measure="orderlist.e1.icon">单</div>
          <div class="empty__title" data-measure="orderlist.e1.title">还没有待发货订单</div>
          <div class="empty__desc" data-measure="orderlist.e1.desc">选好商品提交订单后，进度会显示在这里</div>
          <div class="empty__action" data-measure="orderlist.e1.action">去下单</div>
        </div>
      </div>`,
      note: 'E2 筛选无结果延后到 S3（待筛选条落地），本轮不交付 E2 分支/截图',
    },
    {
      title: '订单列表 · 六语义状态标签 + 列表价主文本色',
      auto: true,
      html: `<div class="page-plain list-page">
        <div class="tabs tabs--pill">${orderTabs}</div>
        <div class="card">
          <div class="row" style="flex-wrap:wrap;gap:8px">
            ${statusCases
              .map(([tone, text]) => `<div class="order-status tag--status status-tone--${tone}" data-measure="orderlist.status.${tone}">${text}</div>`)
              .join('')}
          </div>
        </div>
        ${orderRealCell(statusCases[0], 'orderlist.content.cell')}
      </div>`,
      note: '待付款 solid / 待发货 soft / 配送中 solid / 已完成 soft / 已取消 muted / 异常 outline；胶囊需显式 .tag--status',
    },
    {
      title: 'S3 页面状态文字（无 tag--status，不受胶囊波及）',
      html: `<div class="page-plain list-page">
        <div class="card">
          <div class="row">
            <div class="status status-tone--to-ship" data-measure="s3.status.text" style="font-size:17px;font-weight:700">待发货</div>
            <div class="after-sale-status status-tone--completed" data-measure="s3.aftersale.text" style="font-size:13px">售后已完成</div>
          </div>
        </div>
      </div>`,
      note: 'order/detail、aftersale/home、aftersale/detail 只带 status-tone--*：仅文字色，背景透明 / 无内边距 / 无描边',
    },
  ],
})

const foundationHtml = pageHtml({
  title: 'HARNESS · S1 基础层回归',
  pageCss: null,
  frames: [
    {
      title: 'S1 骨架三形态：LIST / DETAIL / CARD',
      tall: true,
      html: `<div class="page">
        <div class="card" style="padding:0"><div class="skeleton-list">
          <div class="skeleton-list__row" data-measure="foundation.list.row">
            <div class="skeleton skeleton--block skeleton-list__thumb" data-measure="foundation.list.thumb"></div>
            <div class="skeleton-list__main">
              <div class="skeleton skeleton-list__line" data-measure="foundation.skeleton.line"></div>
              <div class="skeleton skeleton-list__line skeleton-list__line--sm"></div>
            </div>
            <div class="skeleton skeleton-list__amount" data-measure="foundation.list.amount"></div>
          </div>
        </div></div>
        <div class="card" style="padding:0"><div class="skeleton-detail">
          <div class="skeleton skeleton--block skeleton-detail__hero" data-measure="foundation.detail.hero"></div>
          <div class="skeleton skeleton-detail__title" data-measure="foundation.detail.title"></div>
          <div class="skeleton-detail__fields">
            <div class="skeleton-detail__field">
              <div class="skeleton skeleton-detail__label" data-measure="foundation.detail.label"></div>
              <div class="skeleton skeleton-detail__value" style="width:60%"></div>
            </div>
          </div>
        </div></div>
        <div class="card" style="padding:0"><div class="skeleton-card">
          <div class="skeleton skeleton--block skeleton-card__block" data-measure="foundation.card.block"></div>
          <div class="skeleton-card__grid">
            ${[1, 2, 3, 4].map(() => '<div class="skeleton skeleton--block skeleton-card__cell"></div>').join('')}
          </div>
        </div></div>
      </div>`,
      note: 'LIST 152/144rpx · DETAIL 480rpx 头图 / 36rpx 标题 / 56rpx 标签 · CARD 240rpx 图块 / 4 列 gap 16rpx',
    },
    {
      title: 'S1 空态（规范示例，非产品页面）+ 语义色 + 步进器禁用 + 胶囊页签',
      tall: true,
      html: `<div class="page">
        <div class="card" style="padding:0">
          <div class="empty" data-measure="foundation.empty">
            <div class="empty__icon empty-glyph" data-measure="foundation.empty.icon" style="font-size:32px;font-weight:500;line-height:1">车</div>
            <div class="empty__title" data-measure="foundation.empty.title">购物车是空的</div>
            <div class="empty__desc" data-measure="foundation.empty.desc">选好商品提交订单后，进度会显示在这里</div>
            <div class="empty__action" data-measure="foundation.empty.action">去逛逛</div>
          </div>
        </div>
        <div class="tabs tabs--pill">
          <div class="tab">待付款</div>
          <div class="tab tab-active" data-measure="foundation.tab.active">待发货</div>
        </div>
        <div class="card">
          <div class="row" style="justify-content:space-between">
            <div class="row-gap">
              <div class="stepper-btn btn-disabled" style="width:28px;height:28px;border-radius:12px;display:flex;align-items:center;justify-content:center" data-measure="foundation.stepper.disabled">−</div>
              <div class="stepper-btn" style="width:28px;height:28px;border-radius:12px;display:flex;align-items:center;justify-content:center" data-measure="foundation.stepper.active">+</div>
            </div>
            <div class="tag">标签</div>
          </div>
        </div>
        <div class="reduce-motion">
          <div class="skeleton" style="width:60%;height:14px" data-measure="foundation.skeleton.reduce"></div>
        </div>
        <div class="skeleton" style="width:60%;height:14px" data-measure="foundation.skeleton.animation"></div>
      </div>`,
      note: '空态 480rpx 最小高 / 图标 160rpx / 主文案 30/44/500 / 操作 64rpx 高；减弱动态 animation:none opacity:1',
    },
  ],
})

// 首页 / 购物车 / 订单列表 的骨架-内容同构对比（同一份 CSS、同一宽度）
const compareIndexHtml = compareHtml({
  title: 'HARNESS · S2 骨架/内容同构对比',
  pageCss: 'miniprogram/pages/index/index.wxss',
  rows: [{ title: '首页', skeleton: indexSkeleton, content: indexContent }],
})
const compareCartHtml = compareHtml({
  title: 'HARNESS · S2 骨架/内容同构对比',
  pageCss: 'miniprogram/pages/cart/index.wxss',
  rows: [{ title: '购物车', skeleton: cartSkeleton, content: cartContent }],
})
const compareOrderHtml = compareHtml({
  title: 'HARNESS · S2 骨架/内容同构对比',
  pageCss: 'miniprogram/pages/order/list/index.wxss',
  rows: [{ title: '订单列表', skeleton: orderSkeleton, content: orderContent }],
})

fs.mkdirSync(OUT_DIR, { recursive: true })
const outputs = {
  'mini-s2-index.html': indexHtml,
  'mini-s2-cart.html': cartHtml,
  'mini-s2-checkout.html': checkoutHtml,
  'mini-s2-result.html': resultHtml,
  'mini-s2-order-list.html': orderListHtml,
  'mini-foundation-harness.html': foundationHtml,
  'mini-s2-compare-index.html': compareIndexHtml,
  'mini-s2-compare-cart.html': compareCartHtml,
  'mini-s2-compare-order-list.html': compareOrderHtml,
}
for (const [name, html] of Object.entries(outputs)) {
  fs.writeFileSync(path.join(OUT_DIR, name), html)
  console.log(`wrote docs/ui-refresh/S2/evidence/${name}`)
}
