#!/usr/bin/env node
/**
 * S3 小程序 CSS 量取 harness 构建脚本（主包余量 + salesman + aftersale 共 11 页，返工版）。
 *
 * 用途：把仓库真实 tokens.wxss / app.wxss / 页面 wxss 按 750rpx = 375px 折算后
 * 放进 Chrome 渲染，量取骨架/内容逐项高度、空态尺寸、状态文字（不加胶囊）、
 * 列表行内控件、消息中心自定义按钮与首页提示条。
 * 这是 CSS 级验证 harness，不冒充微信开发者工具或真机截图。
 *
 * 用法：
 *   node docs/ui-refresh/tools/build-s3-harness.mjs
 * 产物：
 *   docs/ui-refresh/S3/evidence/mini-s3-*.html（HTML 不随库提交）
 */

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const OUT_DIR = path.join(ROOT, 'docs/ui-refresh/S3/evidence')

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
  .harness-phone .tabs--pill { margin: 12px 12px 0; }
  .harness-phone .page-plain > .tabs--pill { margin: 0 0 12px; }
  .harness-phone .tabs--scroll { margin: 0 0 12px; }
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
  <div class="harness-badge">HARNESS · S3 CSS 级量取（真实 WXSS 按 750rpx=375px 折算，Chrome 渲染；非微信开发者工具截图）</div>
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
const e7 = `<div class="notice-bar">
  <div class="notice-bar__text">网络已断开</div>
</div>
<div class="empty">
  ${emptyGlyph('!')}
  <div class="empty__title">网络已断开</div>
  <div class="empty__desc">检查网络后下拉刷新，已加载的内容仍可查看</div>
  <div class="empty__action">重新加载</div>
</div>`

// ---------------- 1. order/detail ----------------

function orderDetailSkeleton() {
  return `<div class="page">
  <div class="skeleton-host skeleton-host--loading">
    <div class="card detail-skeleton" data-measure="s3.orderDetail.skeleton.card1">
      <div class="row">
        <div class="sk-line-wrap sk-status-line"><div class="skeleton sk-status-bar"></div></div>
        <div class="sk-line-wrap sk-meta-line"><div class="skeleton sk-meta-bar"></div></div>
      </div>
      <div class="row-line sk-row-first">
        <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar"></div></div>
        <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar sk-value-bar--1"></div></div>
      </div>
      <div class="row-line">
        <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar"></div></div>
        <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar sk-value-bar--2"></div></div>
      </div>
      <div class="row-line">
        <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar"></div></div>
        <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar sk-value-bar--3"></div></div>
      </div>
    </div>
    <div class="card detail-skeleton" data-measure="s3.orderDetail.skeleton.card2">
      <div class="sk-line-wrap sk-card-title"><div class="skeleton sk-title-bar"></div></div>
      <div class="goods-row">
        <div class="col goods-main">
          <div class="sk-line-wrap sk-goods-name"><div class="skeleton sk-goods-name-bar"></div></div>
          <div class="sk-line-wrap sk-goods-line"><div class="skeleton sk-goods-line-bar"></div></div>
          <div class="sk-line-wrap sk-goods-line"><div class="skeleton sk-goods-line-bar sk-goods-line-bar--short"></div></div>
        </div>
        <div class="col goods-amount">
          <div class="sk-line-wrap sk-goods-amount"><div class="skeleton sk-goods-amount-bar"></div></div>
          <div class="sk-line-wrap sk-goods-amount"><div class="skeleton sk-goods-amount-bar sk-goods-amount-bar--short"></div></div>
          <div class="sk-line-wrap sk-goods-amount"><div class="skeleton sk-goods-amount-bar sk-goods-amount-bar--short"></div></div>
        </div>
      </div>
    </div>
    <div class="card detail-skeleton" data-measure="s3.orderDetail.skeleton.card3">
      ${[1, 2, 3, 4, 5]
        .map(
          (i) => `<div class="row-line ${i === 3 ? 'sk-row-price' : ''}">
        <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar sk-label-bar--short"></div></div>
        <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar"></div></div>
      </div>`,
        )
        .join('')}
    </div>
  </div>
</div>`
}

const orderDetailContent = `<div class="page">
  <div class="card" data-measure="s3.orderDetail.content.card1">
    <div class="row">
      <div class="status status-tone--to-ship" data-measure="s3.orderDetail.status">待发货</div>
      <div class="muted">客户下单 · 在线支付</div>
    </div>
    <div class="row-line order-no"><div class="muted">订单号</div><div class="mono num">XS202612150128（复制）</div></div>
    <div class="row-line"><div class="muted">期望送达</div><div>上午</div></div>
    <div class="row-line"><div class="muted">支付截止</div><div>2026-12-15 14:32</div></div>
  </div>
  <div class="card" data-measure="s3.orderDetail.content.card2">
    <div class="card-title">商品明细</div>
    <div class="goods-row">
      <div class="col goods-main">
        <div class="goods-name">青屿小麦啤酒</div>
        <div class="muted">500ml×12 · 箱 × 2</div>
        <div class="muted">单价 ¥50.00 · 客户专属价</div>
      </div>
      <div class="col goods-amount">
        <div class="num">¥100.00</div>
        <div class="muted discount num">优惠 -¥0.00</div>
        <div class="muted num">实付 ¥100.00</div>
      </div>
    </div>
  </div>
  <div class="card" data-measure="s3.orderDetail.content.card3">
    <div class="row-line"><div>商品合计</div><div class="num">¥128.00</div></div>
    <div class="row-line"><div>优惠</div><div class="discount num">-¥20.00</div></div>
    <div class="row-line"><div class="strong">应付</div><div class="price num">¥108.00</div></div>
    <div class="row-line"><div class="muted">已付</div><div class="num">¥0.00</div></div>
    <div class="row-line"><div class="muted">已退款</div><div class="num">¥0.00</div></div>
  </div>
</div>`

const orderDetailHtml = pageHtml({
  title: 'HARNESS · S3 订单详情',
  pageCssList: ['miniprogram/pages/order/detail/index.wxss'],
  frames: [
    {
      title: '订单详情 · 首屏骨架（按真实首屏三卡同构，无 480rpx 无对应主块）',
      html: orderDetailSkeleton(),
      note: '状态卡 = 状态行 + 3 字段行；商品明细卡 = 标题 + 商品行；金额卡 = 5 行；与内容逐项等高（metrics skeleton/content）',
    },
    {
      title: '订单详情 · E6 加载失败 / 8s 超时',
      html: `<div class="page">${e6('s3.orderDetail.e6')}</div>`,
      note: '文案逐字：内容没加载出来 / 网络正常时重试一次通常能恢复 / 重新加载',
    },
    {
      title: '订单详情 · E3 越权访问',
      html: `<div class="page"><div class="empty">
        ${emptyGlyph('单')}
        <div class="empty__title">这单不属于你的订单</div>
        <div class="empty__desc">该订单不在当前账号下，可在订单列表查看自己的订单</div>
        <div class="empty__action">回到订单列表</div>
      </div></div>`,
      note: '403 / 404 统一 E3，不暴露订单存在性',
    },
    {
      title: '订单详情 · 内容态（状态只用 .status-tone--*，无胶囊）',
      html: orderDetailContent,
      note: '状态文字：背景透明 / padding 0 / 无描边；卡片高度与左侧骨架逐项相等',
    },
    {
      title: '订单详情 · 静默刷新失败（notice-bar + 重试）',
      html: `<div class="page">
        <div class="notice-bar" data-measure="s3.orderDetail.noticeBar">
          <div class="notice-bar__text">刷新失败：网络异常</div>
          <div class="notice-bar__action">重试</div>
        </div>
        <div class="card">
          <div class="row">
            <div class="status status-tone--to-ship">待发货</div>
            <div class="muted">客户下单 · 在线支付</div>
          </div>
          <div class="row-line order-no"><div class="muted">订单号</div><div class="mono num">XS202612150128（复制）</div></div>
        </div>
      </div>`,
      note: '有缓存内容时静默刷新失败保留内容 + 顶部提示条（含重试），不整块错误态',
    },
  ],
})

// ---------------- 2. coupon/list ----------------

const couponHtml = pageHtml({
  title: 'HARNESS · S3 优惠券',
  pageCssList: ['miniprogram/pages/coupon/list/index.wxss'],
  frames: [
    {
      title: '优惠券 · 首屏骨架（与真实券卡同方向：左 200rpx 券面块 + 右三行）',
      html: `<div class="page-plain">
        <div class="tabs tabs--pill"><div class="tab tab-active">可用</div><div class="tab">已使用</div><div class="tab">已过期</div></div>
        <div class="skeleton-host skeleton-host--loading">
          ${[1, 2]
            .map(
              () => `<div class="coupon-card coupon-skeleton" data-measure="s3.coupon.skeleton.card">
            <div class="skeleton sk-coupon-face"></div>
            <div class="col coupon-body">
              <div class="sk-line-wrap sk-coupon-name"><div class="skeleton sk-coupon-name-bar"></div></div>
              <div class="sk-line-wrap sk-coupon-meta"><div class="skeleton sk-coupon-meta-bar"></div></div>
              <div class="sk-line-wrap sk-coupon-meta"><div class="skeleton sk-coupon-meta-bar sk-coupon-meta-bar--short"></div></div>
            </div>
          </div>`,
            )
            .join('')}
        </div>
      </div>`,
      note: '仅列表区骨架；骨架高度与真实券卡一致（metrics s3.coupon.skeleton.card / content.card）',
    },
    {
      title: '优惠券 · E1（Tab 文案统一「已使用」）',
      html: `<div class="page-plain">
        <div class="tabs tabs--pill"><div class="tab">可用</div><div class="tab tab-active">已使用</div><div class="tab">已过期</div></div>
        <div class="empty" data-measure="s3.coupon.empty">
          ${emptyGlyph('券')}
          <div class="empty__title">还没有已使用券</div>
          <div class="empty__desc">领取或下单获得的优惠券会显示在这里</div>
          <div class="empty__action">去下单</div>
        </div>
      </div>`,
      note: '可用/已使用/已过期分别「还没有可用券 / 还没有已使用券 / 还没有已过期券」；主操作「去下单」',
    },
    {
      title: '优惠券 · 列表态（券面中性底色，不用 danger；面额 40rpx/600 价格色）',
      html: `<div class="page-plain">
        <div class="tabs tabs--pill"><div class="tab tab-active">可用</div><div class="tab">已使用</div><div class="tab">已过期</div></div>
        <div class="coupon-card" data-measure="s3.coupon.content.card">
          <div class="coupon-face" data-measure="s3.coupon.faceWrap"><div class="face-value num" data-measure="s3.coupon.face">¥20</div><div class="face-threshold">满 500 可用</div></div>
          <div class="col coupon-body">
            <div class="coupon-name">整单满 500 减 20</div>
            <div class="muted">有效期至 2026-12-31 23:59</div>
            <div class="muted">自主领取 · 可用</div>
          </div>
        </div>
        <div class="coupon-card">
          <div class="coupon-face"><div class="face-value num">¥10</div><div class="face-threshold">满 400 可用</div></div>
          <div class="col coupon-body">
            <div class="coupon-name">定向满减券</div>
            <div class="muted">有效期至 2026-12-31 23:59</div>
            <div class="muted">定向发放 · 可用</div>
          </div>
        </div>
      </div>`,
      note: '券面底色 --color-bg-inset（中性），不使用 danger 浅底',
    },
  ],
})

// ---------------- 3. marketing/home ----------------

const marketingHomeHtml = pageHtml({
  title: 'HARNESS · S3 活动首页',
  pageCssList: ['miniprogram/pages/marketing/home/index.wxss'],
  frames: [
    {
      title: '活动首页 · 首屏骨架（CARD：240rpx 图块 + 4 列宫格）',
      html: `<div class="page-plain">
        <div class="skeleton-host skeleton-host--loading">
          <div class="card marketing-skeleton-card"><div class="skeleton-card">
            <div class="skeleton skeleton--block skeleton-card__block" data-measure="s3.card.block"></div>
            <div class="skeleton-card__grid">${[1, 2, 3, 4].map(() => '<div class="skeleton skeleton--block skeleton-card__cell"></div>').join('')}</div>
          </div></div>
          <div class="card">
            <div class="skeleton skeleton-card__title"></div>
            <div class="skeleton skeleton-list__line"></div>
            <div class="skeleton skeleton-list__line skeleton-list__line--sm"></div>
          </div>
        </div>
      </div>`,
      note: '楼层逐块出（不整页骨架）；CARD 图块 240rpx / 4 列 gap 16rpx',
    },
    {
      title: '活动首页 · E6 加载失败',
      html: `<div class="page-plain">${e6('s3.marketingHome.e6')}</div>`,
      note: '有网但请求失败 / 8s 超时',
    },
    {
      title: '活动首页 · E7 网络断开（同屏仅一个「重新加载」）',
      html: `<div class="page-plain">${e7}</div>`,
      note: '顶部条只保留「网络已断开」文案，动作只在空态出现一次',
    },
    {
      title: '活动首页 · 内容态 + 后台未配置占位',
      html: `<div class="page-plain">
        <div class="banner-list"><div class="banner"><div class="banner-title">会员日满减</div></div></div>
        <div class="entries">
          <div class="entry"><div class="entry-img"></div><div class="entry-name">领券中心</div></div>
          <div class="entry"><div class="entry-img"></div><div class="entry-name">常购清单</div></div>
        </div>
        <div class="card"><div class="card-title">活动页面</div><div class="page-link">会员日</div></div>
        <div class="card placeholder" data-measure="s3.marketingHome.placeholder">
          <div class="placeholder__icon">活</div>
          <div class="placeholder__title">活动内容准备中</div>
          <div class="muted">后台尚未配置活动首页，配置后会显示在这里</div>
        </div>
      </div>`,
      note: '无内容不是空态：后台未配置显示占位图文，不使用「暂无」文案',
    },
  ],
})

// ---------------- 4. marketing/page ----------------

const marketingPageHtml = pageHtml({
  title: 'HARNESS · S3 微页面',
  pageCssList: ['miniprogram/pages/marketing/page/index.wxss'],
  frames: [
    {
      title: '微页面 · 首屏骨架（CARD）',
      html: `<div class="page-plain">
        <div class="skeleton-host skeleton-host--loading">
          <div class="card marketing-skeleton-card" data-measure="s3.marketingPage.skeleton.card"><div class="skeleton-card">
            <div class="skeleton skeleton--block skeleton-card__block" data-measure="s3.marketingPage.skeleton.block"></div>
            <div class="skeleton skeleton-card__title"></div>
            <div class="skeleton skeleton-list__line"></div>
            <div class="skeleton skeleton-list__line skeleton-list__line--sm"></div>
          </div></div>
        </div>
      </div>`,
      note: '骨架只覆盖容器（装修数据驱动，楼层渲染后填充）',
    },
    {
      title: '微页面 · 下线页占位图文（规范未定义，补充）',
      html: `<div class="page-plain">
        <div class="card placeholder" data-measure="s3.marketingPage.placeholder">
          <div class="placeholder__icon">页</div>
          <div class="placeholder__title">页面已下线或不存在</div>
          <div class="muted">可返回活动首页查看其他活动</div>
          <div class="placeholder__link">返回活动首页</div>
        </div>
      </div>`,
      note: '404 降级占位图文，不暴露内部错误',
    },
    {
      title: '微页面 · E7 网络断开（同屏仅一个「重新加载」）',
      html: `<div class="page-plain">${e7}</div>`,
      note: 'E6 与 E7 区分：status=0 走 E7，其余失败走 E6',
    },
    {
      title: '微页面 · 内容态（标题 + 渲染块）',
      html: `<div class="page-plain">
        <div class="card" data-measure="s3.marketingPage.content.card"><div class="card-title">会员日</div></div>
        <div class="card">
          <div class="block-title">公告</div>
          <div class="block-text">早安</div>
        </div>
        <div class="card">
          <div class="block-title">主图</div>
          <div class="block-image" style="height:160px;background:var(--color-bg-inset)"></div>
        </div>
      </div>`,
      note: '仅渲染服务端清洗后的纯文本与图片路径',
    },
  ],
})

// ---------------- 5. notifications ----------------

const notificationsHtml = pageHtml({
  title: 'HARNESS · S3 消息中心',
  pageCssList: ['miniprogram/pages/notifications/index.wxss'],
  frames: [
    {
      title: '消息中心 · 首屏骨架（LIST：152rpx 行高 / 两行文字条）',
      html: `<div class="page-plain">
        <div class="skeleton-host skeleton-host--loading">
          <div class="card notify-skeleton-card" data-measure="s3.notifications.skeleton.card"><div class="skeleton-list">
            ${[1, 2, 3]
              .map(
                () => `<div class="skeleton-list__row" data-measure="s3.notifications.skeleton.row">
              <div class="skeleton-list__main">
                <div class="skeleton skeleton-list__line"></div>
                <div class="skeleton skeleton-list__line skeleton-list__line--sm"></div>
              </div>
              <div class="skeleton skeleton-list__amount"></div>
            </div>`,
              )
              .join('')}
          </div></div>
        </div>
      </div>`,
      note: '仅列表区骨架；行高 152rpx',
    },
    {
      title: '消息中心 · E1 无消息（引导开启订阅消息）',
      html: `<div class="page-plain">
        <div class="card">
          <div class="card-title">我的消息（未读 0）</div>
          <div class="empty empty--inline" data-measure="s3.notifications.empty">
            ${emptyGlyph('信')}
            <div class="empty__title">还没有消息</div>
            <div class="empty__desc">开启订阅消息后，订单与售后进度会第一时间通知</div>
            <div class="empty__action">开启订阅消息</div>
          </div>
        </div>
        <div class="card" id="subscription-settings">
          <div class="card-title">订阅设置（订阅即授权接收对应节点消息）</div>
          <div class="pref-item"><div class="pref-label">订单提交</div><div class="mini-btn mini-btn--plain" data-measure="s3.notifications.btn.plain">取消订阅</div></div>
        </div>
      </div>`,
      note: '主操作滚动到下方订阅设置；不写「暂无通知」',
    },
    {
      title: '消息中心 · E7 网络断开（同屏仅一个「重新加载」）',
      html: `<div class="page-plain">${e7}</div>`,
      note: '顶部条只保留「网络已断开」文案，动作只在空态出现一次',
    },
    {
      title: '消息中心 · 列表态（token 自定义按钮，非微信原生 button）',
      html: `<div class="page-plain">
        <div class="notice-bar" data-measure="s3.notifications.noticeBar"><div class="notice-bar__text">刷新失败：网络异常</div><div class="notice-bar__action">重试</div></div>
        <div class="card">
          <div class="card-title">我的消息（未读 1）</div>
          <div class="notify-item" data-measure="s3.notifications.row">
            <div class="notify-head"><div class="notify-title">订单已提交</div><div class="mini-btn mini-btn--plain" data-measure="s3.notifications.btn.plain">标记已读</div></div>
            <div class="notify-body">订单 XS1 已提交</div>
          </div>
          <div class="notify-item">
            <div class="notify-head"><div class="notify-title">优惠券到账</div><div class="muted">已读</div></div>
            <div class="notify-body">优惠券 A 已到账</div>
          </div>
        </div>
        <div class="card" id="subscription-settings">
          <div class="card-title">订阅设置（订阅即授权接收对应节点消息）</div>
          <div class="pref-item"><div class="pref-label">订单提交</div><div class="mini-btn mini-btn--primary" data-measure="s3.notifications.btn.primary">订阅</div></div>
          <div class="pref-item"><div class="pref-label">优惠券到账</div><div class="mini-btn mini-btn--plain">取消订阅</div></div>
        </div>
      </div>`,
      note: '自定义 .mini-btn：主色/浅底来自 token，胶囊圆角；不用原生 button（微信绿 + 5px 圆角）',
    },
  ],
})

// ---------------- 6. salesman/home ----------------

const salesmanHomeHtml = pageHtml({
  title: 'HARNESS · S3 业务员工作台',
  pageCssList: ['miniprogram/packages/salesman/pages/home/index.wxss'],
  frames: [
    {
      title: '业务员工作台 · 首屏骨架（CARD 指标 4 格 + 入口占位）',
      html: `<div class="page-plain">
        <div class="skeleton-host skeleton-host--loading">
          <div class="card" data-measure="s3.salesman.skeleton.card">
            <div class="row sales-head">
              <div class="sk-line-wrap sk-sales-title"><div class="skeleton sk-sales-title-bar"></div></div>
              <div class="skeleton sk-sales-tag"></div>
            </div>
            <div class="skeleton-card__metrics metrics">
              ${[1, 2, 3, 4]
                .map(
                  () => `<div class="skeleton-card__metric">
                <div class="skeleton skeleton-card__metric-value" data-measure="s3.metric.value"></div>
                <div class="skeleton skeleton-card__metric-label" data-measure="s3.metric.label"></div>
              </div>`,
                )
                .join('')}
            </div>
          </div>
          ${[1, 2]
            .map(
              () => `<div class="entry" data-measure="s3.salesman.skeleton.entry">
            <div class="sk-line-wrap sk-entry-title"><div class="skeleton sk-sales-title-bar"></div></div>
            <div class="sk-line-wrap sk-entry-desc"><div class="skeleton sk-entry-desc-bar"></div></div>
          </div>`,
            )
            .join('')}
        </div>
      </div>`,
      note: '指标 4 个等宽方格：数字条 40rpx + 标签条 24rpx；与内容卡/入口逐项等高',
    },
    {
      title: '业务员工作台 · E3 身份停用 / 无代客权限',
      html: `<div class="page-plain"><div class="empty">
        ${emptyGlyph('客')}
        <div class="empty__title">当前身份不能代客下单</div>
        <div class="empty__desc">该身份已停用或没有代客权限，请切换账号后重试</div>
        <div class="empty__action">回到首页</div>
      </div></div>`,
      note: '主文案 10 字（≤12 字）；整页 E3，不先显示部分内容再报错',
    },
    {
      title: '业务员工作台 · 内容态（单卡指标 4 格，无重复身份卡）',
      html: `<div class="page-plain">
        <div class="card" data-measure="s3.salesman.content.card">
          <div class="row sales-head">
            <div class="sales-title">业务员工作台</div>
            <div class="tag">可代客下单</div>
          </div>
          <div class="metrics">
            <div class="metric"><div class="metric-value">YW0001</div><div class="metric-label">身份编码</div></div>
            <div class="metric"><div class="metric-value">一组</div><div class="metric-label">所属分组</div></div>
            <div class="metric"><div class="metric-value">可代客</div><div class="metric-label">代客权限</div></div>
            <div class="metric"><div class="metric-value">未选择</div><div class="metric-label">当前代客</div></div>
          </div>
        </div>
        <div class="entry" data-measure="s3.salesman.content.entry"><div class="entry-title">代客下单</div><div class="muted">选择客户后以其身份下单，价格、券、地址按客户口径计算</div></div>
        <div class="entry" data-measure="s3.salesman.content.entry2"><div class="entry-title">我的订单</div><div class="muted">查看当前身份（或代客客户）的订单</div></div>
      </div>`,
      note: '身份信息只在指标 4 格出现一次，不再重复身份卡',
    },
  ],
})

// ---------------- 7. salesman/assist/customers ----------------

const customersHtml = pageHtml({
  title: 'HARNESS · S3 代客选客户',
  pageCssList: ['miniprogram/packages/salesman/pages/assist/customers/index.wxss'],
  frames: [
    {
      title: '客户列表 · 首屏骨架（与真实 .cell 同构：72rpx 圆头像 + 4 行，行高 114px）',
      html: `<div class="page-plain">
        <div class="search"><input class="input search-input" placeholder="搜索客户名称/联系人/电话" /><div class="btn btn-primary btn-small">搜索</div></div>
        <div class="skeleton-host skeleton-host--loading">
          ${[1, 2]
            .map(
              () => `<div class="cell customer-cell" data-measure="s3.customers.skeleton.cell">
            <div class="customer-row">
              <div class="skeleton skeleton--block sk-customer-avatar" data-measure="s3.customers.skeleton.avatar"></div>
              <div class="col customer-main">
                <div class="sk-line-wrap sk-customer-name"><div class="skeleton sk-customer-name-bar"></div></div>
                <div class="sk-line-wrap sk-customer-meta"><div class="skeleton sk-customer-meta-bar"></div></div>
                <div class="sk-line-wrap sk-customer-meta"><div class="skeleton sk-customer-meta-bar sk-customer-meta-bar--short"></div></div>
                <div class="sk-line-wrap sk-customer-meta"><div class="skeleton sk-customer-meta-bar sk-customer-meta-bar--mid"></div></div>
              </div>
            </div>
          </div>`,
            )
            .join('')}
        </div>
      </div>`,
      note: '骨架行高与真实 .cell 相等（metrics skeleton.cell / content.cell）',
    },
    {
      title: '客户列表 · E1 正常无数据',
      html: `<div class="page-plain">
        <div class="search"><input class="input search-input" placeholder="搜索客户名称/联系人/电话" /><div class="btn btn-primary btn-small">搜索</div></div>
        <div class="empty">
          ${emptyGlyph('客')}
          <div class="empty__title">还没有客户</div>
          <div class="empty__desc">名下还没有客户，可联系管理员分配或去拓客</div>
          <div class="empty__action">去拓客</div>
        </div>
      </div>`,
      note: 'E1 补充文案（规范未列该页）',
    },
    {
      title: '客户列表 · E2 搜索无结果（清空搜索条件，停留本页）',
      html: `<div class="page-plain">
        <div class="search"><input class="input search-input" value="不存在" /><div class="btn btn-primary btn-small">搜索</div></div>
        <div class="empty">
          ${emptyGlyph('客')}
          <div class="empty__title">没有符合条件的客户</div>
          <div class="empty__desc">试试调整搜索关键词或清空条件</div>
          <div class="empty__action">清空搜索条件</div>
        </div>
      </div>`,
      note: 'E2 与 E1 文案可区分；不改 URL',
    },
    {
      title: '客户列表 · 列表态（72rpx 圆头像 + 当前代客标签）',
      html: `<div class="page-plain">
        <div class="search"><input class="input search-input" placeholder="搜索客户名称/联系人/电话" /><div class="btn btn-primary btn-small">搜索</div></div>
        <div class="muted list-count">共 2 个客户</div>
        <div class="cell customer-cell" data-measure="s3.customers.content.cell">
          <div class="customer-row">
            <div class="customer-avatar" data-measure="s3.customer.avatar">甲</div>
            <div class="col customer-main">
              <div class="row"><div class="customer-name">甲便利店</div><div class="tag">当前代客</div></div>
              <div class="muted customer-meta">张三 · 13800000000</div>
              <div class="muted customer-meta">已通过 · VIP 客户</div>
              <div class="muted customer-meta">可支付：货到付款</div>
            </div>
          </div>
        </div>
        <div class="cell customer-cell">
          <div class="customer-row">
            <div class="customer-avatar">和</div>
            <div class="col customer-main">
              <div class="row"><div class="customer-name">和悦生鲜超市</div></div>
              <div class="muted customer-meta">李女士 · 13900000000</div>
              <div class="muted customer-meta">已通过 · 普通客户</div>
            </div>
          </div>
        </div>
        <div class="muted list-tip">没有更多了</div>
      </div>`,
      note: '头像 72rpx 圆形，与骨架同构',
    },
  ],
})

// ---------------- 8. salesman/assist/cart ----------------

function assistCartSkeleton() {
  return `<div class="page-plain assist-page">
    <div class="customer-bar">
      <div class="col customer-info"><div class="customer-company">甲便利店</div><div class="muted">张三 · 13800000000</div></div>
      <div class="btn btn-plain btn-small">切换客户</div>
    </div>
    <div class="skeleton-host skeleton-host--loading">
      ${[1, 2]
        .map(
          () => `<div class="cell" data-measure="s3.assistCart.skeleton.cell">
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
      </div>`,
        )
        .join('')}
    </div>
  </div>`
}

const assistCartHtml = pageHtml({
  title: 'HARNESS · S3 代客购物车',
  pageCssList: ['miniprogram/packages/salesman/pages/assist/cart/index.wxss'],
  frames: [
    {
      title: '代客购物车 · 首屏骨架（按真实 .cell 分行）',
      html: assistCartSkeleton(),
      note: '与主包购物车同构（无商品图字段，不画缩略图）；骨架/内容行高相等',
    },
    {
      title: '代客购物车 · E1 空态（购物车是空的）',
      html: `<div class="page-plain assist-page">
        <div class="customer-bar">
          <div class="col customer-info"><div class="customer-company">甲便利店</div><div class="muted">张三 · 13800000000</div></div>
          <div class="btn btn-plain btn-small">切换客户</div>
        </div>
        <div class="empty" data-measure="s3.assistCart.empty">
          ${emptyGlyph('车')}
          <div class="empty__title">购物车是空的</div>
          <div class="empty__desc">可切换客户，或让客户先加购商品</div>
          <div class="empty__action">换个客户</div>
        </div>
      </div>`,
      note: '主操作沿用「换个客户」（代客上下文；不跳主包购物车）',
    },
    {
      title: '代客购物车 · 内容态（列表价主文本色 + 底栏合计）',
      html: `<div class="page-plain assist-page">
        <div class="customer-bar">
          <div class="col customer-info"><div class="customer-company">甲便利店</div><div class="muted">张三 · 13800000000</div></div>
          <div class="btn btn-plain btn-small">切换客户</div>
        </div>
        <div class="cell" data-measure="s3.assistCart.content.cell">
          <div class="row">
            <div class="col item-main"><div class="item-name">青屿小麦啤酒</div><div class="muted">500ml × 12 · 箱</div></div>
            <div class="item-price"><div class="price num">¥68.00</div><div class="muted num">单价 ¥50.00</div></div>
          </div>
          <div class="row item-foot">
            <div class="muted">客户专属价</div>
            <div class="row-gap">
              <div class="stepper-btn">−</div><div class="stepper-qty num">2</div><div class="stepper-btn">+</div><div class="remove">删除</div>
            </div>
          </div>
        </div>
        <div class="bar" data-measure="s3.assistCart.bar">
          <div class="bar-total"><div class="muted">合计（不含运费）</div><div class="price total num">¥100.00</div></div>
          <div class="btn btn-primary">去结算</div>
        </div>
      </div>`,
      note: 'C9 列表价主文本色；合计 40rpx/600 价格色',
    },
  ],
})

// ---------------- 9. aftersale/home ----------------

const aftersaleHomeHtml = pageHtml({
  title: 'HARNESS · S3 我的售后',
  pageCssList: ['miniprogram/packages/aftersale/pages/home/index.wxss'],
  frames: [
    {
      title: '我的售后 · 首屏骨架（按真实 .cell 分行，仅列表区）',
      html: `<div class="page-plain list-page">
        <scroll-view class="tabs tabs--pill tabs--scroll"><view class="tab tab-active">全部</view><view class="tab">待审核</view><view class="tab">待寄回</view><view class="tab">已退款</view></scroll-view>
        <div class="skeleton-host skeleton-host--loading">
          ${[1, 2]
            .map(
              () => `<div class="cell after-sale-cell" data-measure="s3.aftersaleHome.skeleton.cell">
            <div class="row">
              <div class="sk-line-wrap sk-as-no"><div class="skeleton sk-as-no-bar"></div></div>
              <div class="sk-line-wrap sk-as-status"><div class="skeleton sk-as-status-bar"></div></div>
            </div>
            <div class="sk-line-wrap sk-as-meta" data-measure="s3.aftersaleHome.skeleton.meta"><div class="skeleton sk-as-meta-bar"></div></div>
            <div class="sk-line-wrap sk-as-items" data-measure="s3.aftersaleHome.skeleton.items"><div class="skeleton sk-as-items-bar"></div></div>
            <div class="row after-sale-foot" data-measure="s3.aftersaleHome.skeleton.foot">
              <div class="sk-line-wrap sk-as-time"><div class="skeleton sk-as-time-bar"></div></div>
              <div class="sk-line-wrap sk-as-amount"><div class="skeleton sk-as-amount-bar"></div></div>
            </div>
            <div class="sk-line-wrap sk-as-apply" data-measure="s3.aftersaleHome.skeleton.applyWrap">
              <div class="skeleton skeleton--block sk-as-apply-bar" data-measure="s3.aftersaleHome.skeleton.apply"></div>
            </div>
          </div>`,
            )
            .join('')}
        </div>
      </div>`,
      note: 'Tab 与「仅看该订单」筛选保持可点；行内不画分隔线；操作位 140×66rpx 右对齐',
    },
    {
      title: '我的售后 · E1 正常无数据（还没有售后申请）',
      html: `<div class="page-plain list-page">
        <scroll-view class="tabs tabs--pill tabs--scroll"><view class="tab tab-active">全部</view><view class="tab">待审核</view></scroll-view>
        <div class="empty">
          ${emptyGlyph('售')}
          <div class="empty__title">还没有售后申请</div>
          <div class="empty__desc">签收后可申请售后，进度会显示在这里</div>
          <div class="empty__action">去我的订单申请</div>
        </div>
      </div>`,
      note: '状态筛选保留；主操作跳订单列表',
    },
    {
      title: '我的售后 · 列表态（行内右对齐次级控件，状态文字无胶囊）',
      html: `<div class="page-plain list-page">
        <scroll-view class="tabs tabs--pill tabs--scroll"><view class="tab tab-active">全部</view><view class="tab">待审核</view><view class="tab">待寄回</view></scroll-view>
        <div class="order-filter"><div class="muted">仅看该订单 SO-1</div><div class="order-filter-clear">查看全部</div></div>
        <div class="cell after-sale-cell" data-measure="s3.aftersaleHome.content.cell">
          <div class="row">
            <div class="after-sale-no mono num">AS202612210001</div>
            <div class="after-sale-status status-tone--to-ship" data-measure="s3.aftersaleHome.status">售后待审核</div>
          </div>
          <div class="muted after-sale-meta" data-measure="s3.aftersaleHome.content.meta">订单 SO-1 · 退货退款</div>
          <div class="after-sale-items" data-measure="s3.aftersaleHome.content.items">青屿小麦啤酒 × 2</div>
          <div class="row after-sale-foot" data-measure="s3.aftersaleHome.content.foot"><div class="muted">2026-12-21 10:00</div><div class="price num">¥20.00</div></div>
          <div class="after-sale-actions" data-measure="s3.aftersaleHome.content.actions">
            <div class="after-sale-apply" data-measure="s3.aftersaleHome.content.apply">申请售后</div>
          </div>
        </div>
      </div>`,
      note: '「申请售后」为行内右对齐次级控件（140rpx 最小宽 / 66rpx 高），整行点击仍是主操作',
    },
  ],
})

// ---------------- 10. aftersale/create ----------------

const aftersaleCreateHtml = pageHtml({
  title: 'HARNESS · S3 申请售后',
  pageCssList: ['miniprogram/packages/aftersale/pages/create/index.wxss'],
  frames: [
    {
      title: '申请售后 · 表单（无骨架，进入即渲染）',
      html: `<div class="page" data-measure="s3.aftersaleCreate.form">
        <div class="card" data-measure="s3.aftersaleCreate.card">
          <div class="card-title">申请售后</div>
          <div class="row-line"><div class="muted">订单号</div><div class="mono num">SO-1</div></div>
          <div class="row-line"><div class="muted">订单状态</div><div>已完成</div></div>
          <div class="row-line"><div class="muted">售后截止</div><div>2026-12-28 23:59</div></div>
        </div>
        <div class="card">
          <div class="card-title">售后类型</div>
          <div class="row-gap"><div class="btn btn-primary btn-small">仅退款</div><div class="btn btn-plain btn-small">退货退款</div></div>
        </div>
        <div class="card">
          <div class="card-title">商品与退款金额</div>
          <div class="line">
            <div class="line-name">青屿小麦啤酒</div>
            <div class="muted">500ml×12 · 箱 · 订购 2 · 已退 0</div>
            <div class="muted">实付 ¥100.00 · 可申请 2 · 可退 ¥100.00</div>
            <div class="field"><div class="field-label">申请数量（箱）</div><div class="input" data-measure="s3.aftersaleCreate.input">1</div></div>
            <div class="field"><div class="field-label">退款金额（元，≥0.01）</div><div class="input" data-measure="s3.aftersaleCreate.input2">50.00</div></div>
          </div>
        </div>
        <div class="card">
          <div class="card-title">举证图片（选填，最多 3 张）</div>
          <div class="proofs"><div class="proof"><div class="proof-image" data-measure="s3.aftersaleCreate.proof"></div><div class="proof-remove">删除</div></div></div>
          <div class="btn btn-plain btn-small" data-measure="s3.aftersaleCreate.choose">选择图片并上传</div>
        </div>
        <div class="bar" data-measure="s3.aftersaleCreate.bar">
          <div class="bar-total"><div class="muted">申请退款</div><div class="price total num">¥50.00</div></div>
          <div class="btn btn-primary btn-small" data-measure="s3.aftersaleCreate.submit">提交售后</div>
        </div>
      </div>`,
      note: '金额/时限/举证三处保留；提交中只给按钮 loading（提交中…）',
    },
  ],
})

// ---------------- 11. aftersale/detail ----------------

function aftersaleDetailSkeleton() {
  return `<div class="page">
  <div class="skeleton-host skeleton-host--loading">
    <div class="card detail-skeleton" data-measure="s3.aftersaleDetail.skeleton.card1">
      <div class="row">
        <div class="sk-line-wrap sk-status-line"><div class="skeleton sk-status-bar"></div></div>
        <div class="sk-line-wrap sk-meta-line"><div class="skeleton sk-meta-bar"></div></div>
      </div>
      <div class="row-line">
        <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar"></div></div>
        <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar sk-value-bar--1"></div></div>
      </div>
      <div class="row-line">
        <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar"></div></div>
        <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar sk-value-bar--2"></div></div>
      </div>
      <div class="row-line">
        <div class="sk-line-wrap sk-label-line"><div class="skeleton sk-label-bar"></div></div>
        <div class="sk-line-wrap sk-value-line"><div class="skeleton sk-value-bar sk-value-bar--3"></div></div>
      </div>
    </div>
    <div class="card detail-skeleton" data-measure="s3.aftersaleDetail.skeleton.card2">
      <div class="sk-line-wrap sk-card-title"><div class="skeleton sk-title-bar"></div></div>
      ${[1, 2, 3, 4, 5]
        .map(
          (i) => `<div class="step sk-step">
        <div class="skeleton skeleton--block sk-step-dot"></div>
        <div class="col step-main">
          <div class="sk-line-wrap sk-step-label"><div class="skeleton sk-step-label-bar"></div></div>
          ${i === 1 ? '<div class="sk-line-wrap sk-step-time"><div class="skeleton sk-step-time-bar"></div></div>' : ''}
        </div>
      </div>`,
        )
        .join('')}
    </div>
  </div>
</div>`
}

const aftersaleDetailHtml = pageHtml({
  title: 'HARNESS · S3 售后详情',
  pageCssList: ['miniprogram/packages/aftersale/pages/detail/index.wxss'],
  frames: [
    {
      title: '售后详情 · 首屏骨架（按真实首屏两卡同构，无 480rpx 无对应主块）',
      html: aftersaleDetailSkeleton(),
      note: '状态卡 = 状态行 + 3 字段行；处理进度卡 = 标题 + 5 步（首步两行）；与内容逐项等高',
    },
    {
      title: '售后详情 · E6 加载失败 / 8s 超时',
      html: `<div class="page">${e6('s3.aftersaleDetail.e6')}</div>`,
      note: '整页 E6；保留真实错误与 request_id',
    },
    {
      title: '售后详情 · 内容态（状态文字带「售后」前缀，无胶囊）',
      html: `<div class="page">
        <div class="card" data-measure="s3.aftersaleDetail.content.card1">
          <div class="row">
            <div class="status status-tone--to-ship" data-measure="s3.aftersaleDetail.status">售后待审核</div>
            <div class="muted">退货退款 · 本人申请</div>
          </div>
          <div class="row-line"><div class="muted">售后单号</div><div class="mono num">AS202612210001</div></div>
          <div class="row-line"><div class="muted">订单号</div><div class="link mono num">SO-1</div></div>
          <div class="row-line"><div class="muted">提交时间</div><div>2026-12-21 10:00</div></div>
        </div>
        <div class="card" data-measure="s3.aftersaleDetail.content.card2">
          <div class="card-title">处理进度</div>
          <div class="step step-done"><div class="step-dot"></div><div class="col step-main"><div class="step-label">提交申请</div><div class="muted">2026-12-21 10:00</div></div></div>
          <div class="step step-current"><div class="step-dot"></div><div class="col step-main"><div class="step-label">审核</div></div></div>
          <div class="step step-pending"><div class="step-dot"></div><div class="col step-main"><div class="step-label">寄回与收货</div></div></div>
          <div class="step step-pending"><div class="step-dot"></div><div class="col step-main"><div class="step-label">退款</div></div></div>
          <div class="step step-pending"><div class="step-dot"></div><div class="col step-main"><div class="step-label">完成</div></div></div>
        </div>
        <div class="card">
          <div class="card-title">举证材料</div>
          <div class="proof-row"><div>举证材料 1</div><div class="link">查看 / 下载</div></div>
        </div>
        <div class="card">
          <div class="card-title">退款进度</div>
          <div class="row-line"><div class="muted">申请退款合计</div><div class="price num">¥20.00</div></div>
        </div>
      </div>`,
      note: '举证区块保留「举证材料」/ data-id / onOpenProof；状态文字背景透明、无描边',
    },
  ],
})

// ---------------- 12. 首页提示条 + 搜索/Banner/热销 ----------------

const indexNoticeHtml = pageHtml({
  title: 'HARNESS · S3 首页提示条与搜索/Banner/热销',
  pageCssList: ['miniprogram/pages/index/index.wxss'],
  frames: [
    {
      title: '首页 · 静默刷新失败保留内容 + 顶部提示条（重试）',
      html: `<div class="page-plain">
        <div class="notice-bar" data-measure="s3.index.noticeBar">
          <div class="notice-bar__text">刷新失败：网络异常</div>
          <div class="notice-bar__action">重试</div>
        </div>
        <div class="card">
          <div class="row">
            <div class="col"><div class="strong">YW0001</div><div class="muted">业务员 · 一组</div></div>
            <div class="tag">可代客下单</div>
          </div>
        </div>
        <div class="shortcuts">
          ${['活', '信', '车', '单', '券', '售', '客', '配']
            .map((g, i) => `<div class="entry"><div class="entry-icon">${g}</div><div class="entry-name">${['活动首页', '消息中心', '购物车', '我的订单', '我的券', '我的售后', '代客下单', '配送工作台'][i]}</div></div>`)
            .join('')}
        </div>
      </div>`,
      note: '静默刷新失败不切 E4：保留身份与入口，顶部 notice-bar 提供重试',
    },
    {
      title: '首页 · 搜索 / Banner / 热销推荐（复用 /home-layout 与 /products）',
      html: `<div class="page-plain">
        <div class="search-bar" data-measure="s3.index.search">
          <input class="input search-input" placeholder="搜索商品名称或规格" />
          <div class="btn btn-primary btn-small">搜索</div>
        </div>
        <div class="banner-list" data-measure="s3.index.banner">
          <div class="banner"><div class="banner-title">会员日满减</div></div>
        </div>
        <div class="section-head"><div class="section-title">热销推荐</div></div>
        <div class="product-grid">
          <div class="product-card" data-measure="s3.index.productCard">
            <div class="product-cover product-cover--empty">商</div>
            <div class="product-name">青屿小麦啤酒</div>
            <div class="product-price num">¥50.00~60.00</div>
          </div>
          <div class="product-card">
            <div class="product-cover product-cover--empty">商</div>
            <div class="product-name">无价商品</div>
            <div class="product-price num">登录查看</div>
          </div>
        </div>
        <div class="card product-empty">
          <div class="muted">商品将在上架后显示在这里</div>
        </div>
      </div>`,
      note: '公告条因契约 /home-layout 无 notice 槽位阻塞，见 S3 证据「与设计稿差异登记」',
    },
  ],
})

// ---------------- 13. 三页状态文字证明（同一页对照） ----------------

const statusToneHtml = pageHtml({
  title: 'HARNESS · S3 三页状态文字（无胶囊）证明',
  pageCssList: [
    'miniprogram/pages/order/detail/index.wxss',
    'miniprogram/packages/aftersale/pages/home/index.wxss',
    'miniprogram/packages/aftersale/pages/detail/index.wxss',
  ],
  frames: [
    {
      title: '订单详情 · status-tone--to-ship（无 .tag--status）',
      html: `<div class="page"><div class="card">
        <div class="row">
          <div class="status status-tone--to-ship" data-measure="s3.status.orderDetail">待发货</div>
          <div class="muted">客户下单 · 在线支付</div>
        </div>
      </div></div>`,
      note: '纯文字：仅颜色来自六语义；无背景、无内边距、无描边、无圆角',
    },
    {
      title: '我的售后 · status-tone--to-ship（无 .tag--status）',
      html: `<div class="page-plain"><div class="cell after-sale-cell">
        <div class="row">
          <div class="after-sale-no mono num">AS202612210001</div>
          <div class="after-sale-status status-tone--to-ship" data-measure="s3.status.aftersaleHome">售后待审核</div>
        </div>
      </div></div>`,
      note: '售后标签带「售后」前缀；纯文字只用 .status-tone--*',
    },
    {
      title: '售后详情 · status-tone--to-ship（无 .tag--status）',
      html: `<div class="page"><div class="card">
        <div class="row">
          <div class="status status-tone--to-ship" data-measure="s3.status.aftersaleDetail">售后待审核</div>
          <div class="muted">退货退款 · 本人申请</div>
        </div>
      </div></div>`,
      note: '三页均无胶囊背景；与 S2 订单列表/结果页的 .tag--status 胶囊互不波及',
    },
  ],
})

fs.mkdirSync(OUT_DIR, { recursive: true })
const outputs = {
  'mini-s3-order-detail.html': orderDetailHtml,
  'mini-s3-coupon.html': couponHtml,
  'mini-s3-marketing-home.html': marketingHomeHtml,
  'mini-s3-marketing-page.html': marketingPageHtml,
  'mini-s3-notifications.html': notificationsHtml,
  'mini-s3-salesman-home.html': salesmanHomeHtml,
  'mini-s3-customers.html': customersHtml,
  'mini-s3-assist-cart.html': assistCartHtml,
  'mini-s3-aftersale-home.html': aftersaleHomeHtml,
  'mini-s3-aftersale-create.html': aftersaleCreateHtml,
  'mini-s3-aftersale-detail.html': aftersaleDetailHtml,
  'mini-s3-index-notice.html': indexNoticeHtml,
  'mini-s3-status-tone.html': statusToneHtml,
}
for (const [name, html] of Object.entries(outputs)) {
  fs.writeFileSync(path.join(OUT_DIR, name), html)
  console.log(`wrote docs/ui-refresh/S3/evidence/${name}`)
}
