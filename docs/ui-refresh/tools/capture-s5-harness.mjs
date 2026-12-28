#!/usr/bin/env node
/**
 * S5（PC 外壳 + 7 页）证据采集：
 * 1) 真实构建产物 `vite preview` 截登录页与无令牌访问业务路由被守卫拦下的跳转页；
 * 2) 组件级 harness：临时在 admin 下生成入口，用真实 Vue 组件 + Element Plus +
 *    tokens.css/theme.css 渲染，仅以 mock fetch 提供接口数据（无后端），
 *    逐页输出 computedStyle 指标并截图；截图均带 HARNESS 角标，不冒充真实后端页面。
 *
 * 截图固定 --force-prefers-reduced-motion；harness 内禁用动画/过渡保证 PNG 可复现。
 * 用法：node docs/ui-refresh/tools/capture-s5-harness.mjs
 * 前置：admin 依赖已安装；本机有 Chrome（默认 /opt/google/chrome/chrome，可用 CHROME_BIN 覆盖）。
 */

import { spawn, spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const ADMIN = path.join(ROOT, 'admin')
const EVIDENCE = path.join(ROOT, 'docs/ui-refresh/S5/evidence')
const CHROME = process.env.CHROME_BIN || '/opt/google/chrome/chrome'
const VITE_BIN = path.join(ADMIN, 'node_modules/vite/bin/vite.js')

const DEV_PORT = 5199
const PREVIEW_PORT = 4173
const DEV_URL = `http://127.0.0.1:${DEV_PORT}`
const PREVIEW_URL = `http://127.0.0.1:${PREVIEW_PORT}`

const HARNESS_HTML = path.join(ADMIN, 's5-harness.html')
const HARNESS_TS = path.join(ADMIN, 'src/s5-harness.ts')

const HARNESS_HTML_SOURCE = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>HARNESS · admin S5</title>
<style>
.s5-harness-badge{position:fixed;left:50%;bottom:12px;transform:translateX(-50%);z-index:9999;background:#122342;color:#fff;font:11px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;padding:4px 10px;border-radius:999px;pointer-events:none;white-space:nowrap}
</style>
</head>
<body>
<div id="app"></div>
<pre id="harness-metrics" style="display:none"></pre>
<div class="s5-harness-badge">HARNESS · mock API · S5 组件渲染量取（非真实后端业务截图）</div>
<script type="module" src="/src/s5-harness.ts"></script>
</body>
</html>
`

const HARNESS_TS_SOURCE = `import { createApp } from 'vue'
import { createMemoryHistory } from 'vue-router'
import ElementPlus from 'element-plus'
import zhCn from 'element-plus/es/locale/lang/zh-cn'
import 'element-plus/dist/index.css'
import '@/styles/tokens.css'
import '@/styles/theme.css'
import { syncElementRgbTokens } from '@/styles/element-rgb'
import App from '@/App.vue'
import { createAdminRouter } from '@/router'

const params = new URLSearchParams(location.search)
const page = params.get('page') ?? 'dashboard'
const state = params.get('state') ?? 'content'
const requestId = params.get('request_id') ?? ''

localStorage.setItem('b2b_admin_token', 'harness-token')

const me = {
  user_id: 1,
  identity_id: 1,
  identity_code: 'admin',
  identity_kind: 'staff',
  group_name: '超级管理员',
  permissions: [
    'order.view',
    'order.edit',
    'delivery.manage',
    'catalog.edit',
    'notification.manage',
    'print.execute',
    'archive.view',
    'report.view',
    'finance.reconcile',
  ],
  data_scope: {
    warehouse_ids: null,
    all_warehouses: true,
    salesperson_scope: 'all',
    customer_scope: 'all',
    months_limit: null,
  },
  can_view_cost: true,
}

const dashboard = {
  as_of: '2026-12-22',
  scope: { warehouse_ids: null, owner_salesperson: null, months_limit: null },
  cost_visible: state !== 'empty',
  cards:
    state === 'empty'
      ? []
      : [
          { key: 'pending_print', label: '待打印订单', count: 2 },
          { key: 'pending_outbound', label: '待出库订单', count: 1 },
          { key: 'pending_delivery', label: '待配送订单', count: 1 },
          { key: 'after_sale_pending_review', label: '待审核售后', count: 1 },
        ],
  metrics:
    state === 'empty'
      ? null
      : {
          today_order_count: 12,
          today_net_received_cent: 684000,
          today_sale_cost: '3120.00000000',
          today_gross_profit: '3720.00000000',
        },
}

const templates = {
  items:
    state === 'empty'
      ? []
      : [
          {
            node: 'order_submitted',
            title: '订单已提交',
            body_template: '订单 {{order_no}} 已提交，等待处理。',
            updated_by: null,
            updated_at: null,
            custom: false,
          },
          {
            node: 'order_paid',
            title: '订单已付款',
            body_template: '订单 {{order_no}} 已收款 {{amount}} 元。',
            updated_by: null,
            updated_at: null,
            custom: false,
          },
          {
            node: 'courier_assigned',
            title: '配送任务已分配',
            body_template: '配送任务 {{task_no}} 已分配给您。',
            updated_by: null,
            updated_at: null,
            custom: false,
          },
          {
            node: 'coupon_arrived',
            title: '优惠券到账',
            body_template: '优惠券 {{name}} 已到账，有效期至 {{expire_at}}。',
            updated_by: null,
            updated_at: null,
            custom: false,
          },
        ],
}

const notificationSettings = {
  inapp_enabled: true,
  subscribe_enabled: true,
  gateway_mode: 'success',
  updated_by: 1,
  updated_at: '2026-12-22T09:00:00Z',
}

const printSettings = {
  shop_name: '青屿商贸',
  shop_phone: '0755-88888888',
  lines_per_page: 12,
  margin_mm: 12,
  footer_note: '感谢惠顾，请当面清点',
  paper_size: 'A4',
}

const couriers =
  state === 'empty'
    ? []
    : [
        { courier_id: 101, name: '李四', phone: '13800000001', identity_id: 21, status: 'active', identity_status: 'active', active_task_count: 2 },
        { courier_id: 102, name: '王文杰', phone: '13800000002', identity_id: 22, status: 'active', identity_status: 'active', active_task_count: 1 },
        { courier_id: 103, name: '陈曦', phone: '13800000003', identity_id: null, status: 'disabled', identity_status: 'disabled', active_task_count: 0 },
      ]

const recoveryProducts =
  state === 'empty'
    ? []
    : [
        { recovery_product_id: 1, name: '周转箱', unit_name: '个', unit_price_cent: 1000, status: 'on' },
        { recovery_product_id: 2, name: '空酒瓶', unit_name: '瓶', unit_price_cent: 50, status: 'on' },
        { recovery_product_id: 3, name: '旧托盘', unit_name: '块', unit_price_cent: 800, status: 'off' },
      ]

function jsonResponse(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { 'Content-Type': 'application/json', 'x-request-id': 'req-harness' },
  })
}

window.fetch = (async (input: RequestInfo | URL) => {
  const url = new URL(String(input), location.origin)
  const apiPath = url.pathname.replace(/^\\/api\\/v1/, '')
  if (apiPath === '/auth/me') return jsonResponse(me)
  if (state === 'loading') return new Promise<Response>(() => {})
  if (apiPath === '/admin/dashboard') return jsonResponse(dashboard)
  if (apiPath === '/admin/notification-templates') return jsonResponse(templates)
  if (apiPath === '/admin/notification-settings') return jsonResponse(notificationSettings)
  if (apiPath === '/admin/print-settings') return jsonResponse(printSettings)
  if (apiPath === '/admin/couriers') return jsonResponse(couriers)
  if (apiPath === '/admin/recovery-products') return jsonResponse(recoveryProducts)
  return jsonResponse({ code: 'NOT_FOUND', message: 'not found', request_id: 'req-harness' }, 404)
}) as typeof window.fetch

// 截图固定 --force-prefers-reduced-motion（skeleton 媒体查询静止在 opacity 1），避免动画相位导致 PNG 变化；
// metrics dump-dom 不加该参数以保留 animationName / duration；正常态不采集呼吸动画实时 opacity，
// 另单独抓取 reduced 模式指标，静态值以 :reduced 条目为准。
// loading 图标的旋转相位不属于本片验证项，harness 内固定其动画帧（不影响 .skeleton 呼吸）。
const stableIcon = document.createElement('style')
stableIcon.textContent = '.el-icon.is-loading{animation:none!important}'
document.head.appendChild(stableIcon)

const pathMap: Record<string, string> = {
  dashboard: '/dashboard',
  notification: '/notifications/config',
  print: '/print/settings',
  couriers: '/delivery/couriers',
  recovery: '/products/recovery',
  forbidden: '/forbidden',
  login: '/login',
}
const targetPath = pathMap[page] ?? '/dashboard'
const query = page === 'forbidden' && requestId ? { request_id: requestId } : {}

function css(el: Element): CSSStyleDeclaration {
  return getComputedStyle(el)
}
function rect(el: Element): { width: number; height: number } {
  const r = el.getBoundingClientRect()
  return { width: Math.round(r.width * 100) / 100, height: Math.round(r.height * 100) / 100 }
}

function collect(): void {
  const out: Record<string, unknown> = {
    page,
    state,
    viewport: { width: window.innerWidth, height: window.innerHeight },
    overflow: {
      docScrollWidth: document.documentElement.scrollWidth,
      bodyScrollWidth: document.body.scrollWidth,
      horizontalOverflow: document.documentElement.scrollWidth > window.innerWidth,
    },
  }

  const aside = document.querySelector('.aside')
  if (aside) {
    const brand = document.querySelector('.brand')
    const header = document.querySelector('.header')
    const main = document.querySelector('.main')
    const active = document.querySelector('.el-menu-item.is-active')
    const breadcrumb = document.querySelector('.breadcrumb')
    out.shell = {
      asideWidth: rect(aside).width,
      asideBg: css(aside).backgroundColor,
      asideBorderRight: css(aside).borderRightColor,
      brandHeight: brand ? rect(brand).height : null,
      brandFontSize: brand ? css(brand).fontSize : null,
      brandFontWeight: brand ? css(brand).fontWeight : null,
      headerHeight: header ? rect(header).height : null,
      headerBg: header ? css(header).backgroundColor : null,
      mainPadding: main
        ? [css(main).paddingTop, css(main).paddingRight, css(main).paddingBottom, css(main).paddingLeft]
        : null,
      activeMenuBg: active ? css(active).backgroundColor : null,
      activeMenuColor: active ? css(active).color : null,
      activeMenuFontWeight: active ? css(active).fontWeight : null,
      activeMenuText: active ? (active as HTMLElement).innerText.trim() : null,
      breadcrumb: breadcrumb ? (breadcrumb as HTMLElement).innerText.replace(/\\s+/g, ' ').trim() : null,
    }
  }

  const title = document.querySelector('.page-title')
  if (title) {
    out.pageTitle = {
      fontSize: css(title).fontSize,
      lineHeight: css(title).lineHeight,
      fontWeight: css(title).fontWeight,
      color: css(title).color,
      text: (title as HTMLElement).innerText.trim(),
    }
  }

  const card = document.querySelector('.el-card')
  if (card) {
    out.card = {
      borderRadius: css(card).borderTopLeftRadius,
      borderColor: css(card).borderTopColor,
      boxShadow: css(card).boxShadow,
    }
  }

  const metric = document.querySelector('.card-count')
  if (metric) {
    const grid = document.querySelector('.cards')
    const card = metric.closest('.metric-card')
    const label = card?.querySelector('.card-label')
    out.metric = {
      fontSize: css(metric).fontSize,
      lineHeight: css(metric).lineHeight,
      fontWeight: css(metric).fontWeight,
      color: css(metric).color,
      gridColumns: grid ? css(grid).gridTemplateColumns.split(' ').filter(Boolean).length : null,
      cardHeight: card ? rect(card).height : null,
      labelHeight: label ? rect(label).height : null,
      labelLineHeight: label ? css(label).lineHeight : null,
      countHeight: rect(metric).height,
      countLineHeight: css(metric).lineHeight,
    }
  }

  const skeletonCells = document.querySelectorAll('.skeleton-metric')
  if (skeletonCells.length > 0) {
    const label = document.querySelector('.skeleton-label')
    const count = document.querySelector('.skeleton-count')
    out.dashboardSkeleton = {
      cells: skeletonCells.length,
      cardHeight: rect(skeletonCells[0]).height,
      labelHeight: label ? rect(label).height : null,
      countHeight: count ? rect(count).height : null,
    }
  }

  const skeletonEl = document.querySelector('.skeleton')
  if (skeletonEl) {
    const skeletonCss = css(skeletonEl)
    // 呼吸动画运行期间 opacity 是相位相关的实时采样值；正常态不采集，
    // 静态值（减弱动态时静止在 opacity 1）以单独的 :reduced 条目为准。
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    out.skeleton = {
      count: document.querySelectorAll('.skeleton').length,
      backgroundColor: skeletonCss.backgroundColor,
      animationName: skeletonCss.animationName,
      animationDuration: skeletonCss.animationDuration,
      animationTimingFunction: skeletonCss.animationTimingFunction,
      ...(reduced ? { opacity: skeletonCss.opacity } : {}),
      height: rect(skeletonEl).height,
    }
  }

  const tableSkeleton = document.querySelector('.table-skeleton')
  if (tableSkeleton) {
    const head = tableSkeleton.querySelector('.table-skeleton__head')
    const rows = tableSkeleton.querySelectorAll('.table-skeleton__row')
    const firstRow = rows[0]
    const firstBar = tableSkeleton.querySelector('.table-skeleton__bar')
    out.tableSkeleton = {
      height: rect(tableSkeleton).height,
      headerHeight: head ? rect(head).height : null,
      headerBg: head ? css(head).backgroundColor : null,
      headerBoxShadow: head ? css(head).boxShadow : null,
      rowCount: rows.length,
      rowHeight: firstRow ? rect(firstRow).height : null,
      columnCount: head ? head.children.length : null,
      barBackground: firstBar ? css(firstBar).backgroundColor : null,
      barAnimationName: firstBar ? css(firstBar).animationName : null,
      barAnimationDuration: firstBar ? css(firstBar).animationDuration : null,
    }
  }

  const table = document.querySelector('.el-table')
  if (table) {
    const th = table.querySelector('th.el-table__cell')
    const td = table.querySelector('tbody td.el-table__cell')
    const tr = table.querySelector('tbody tr')
    const cell = td?.querySelector('.cell')
    out.table = {
      hasBorderClass: table.classList.contains('el-table--border'),
      hasStripeClass: table.classList.contains('el-table--striped'),
      thBg: th ? css(th).backgroundColor : null,
      thHeight: th ? rect(th).height : null,
      thFontSize: th ? css(th).fontSize : null,
      thFontWeight: th ? css(th).fontWeight : null,
      rowHeight: tr ? rect(tr).height : null,
      tdHeight: td ? rect(td).height : null,
      tdPaddingTop: td ? css(td).paddingTop : null,
      tdPaddingBottom: td ? css(td).paddingBottom : null,
      cellPaddingLeft: cell ? css(cell).paddingLeft : null,
      tdBorderRightWidth: td ? css(td).borderRightWidth : null,
      tdBoxShadow: td ? css(td).boxShadow : null,
    }
  }

  const empty = document.querySelector('.el-empty')
  if (empty) {
    const img = empty.querySelector('.el-empty__image')
    const primary = empty.querySelector('.el-empty__bottom .el-button--primary')
    const ps = empty.querySelectorAll('.el-empty__description p')
    const titleP = ps[0]
    const descP = ps[1]
    out.empty = {
      minHeight: css(empty).minHeight,
      paddingTop: css(empty).paddingTop,
      paddingLeft: css(empty).paddingLeft,
      imageWidth: img ? rect(img).width : null,
      imageHeight: img ? rect(img).height : null,
      imageColor: img ? css(img).color : null,
      titleSize: titleP ? css(titleP).fontSize : null,
      titleLine: titleP ? css(titleP).lineHeight : null,
      titleWeight: titleP ? css(titleP).fontWeight : null,
      descSize: descP ? css(descP).fontSize : null,
      descLine: descP ? css(descP).lineHeight : null,
      descColor: descP ? css(descP).color : null,
      actionHeight: primary ? rect(primary).height : null,
      actionMinWidth: primary ? css(primary).minWidth : null,
      text: (empty as HTMLElement).innerText.replace(/\\s+/g, ' ').trim(),
    }
  }

  const metrics = document.getElementById('harness-metrics')
  if (metrics) metrics.textContent = JSON.stringify(out, null, 2)
}

syncElementRgbTokens()
const router = createAdminRouter(createMemoryHistory())
const app = createApp(App)
app.use(router)
app.use(ElementPlus, { locale: zhCn })
router.push({ path: targetPath, query }).then(() => {
  app.mount('#app')
  setTimeout(() => {
    collect()
    document.documentElement.dataset.harnessReady = '1'
  }, 300)
})
`

const HARNESS_PAGES = [
  { name: 's5-shell-dashboard-1366', page: 'dashboard', state: 'content', size: '1366,900' },
  { name: 's5-shell-dashboard-1920', page: 'dashboard', state: 'content', size: '1920,1080' },
  { name: 's5-dashboard-skeleton', page: 'dashboard', state: 'loading', size: '1366,900' },
  { name: 's5-dashboard-empty', page: 'dashboard', state: 'empty', size: '1366,900' },
  { name: 's5-forbidden', page: 'forbidden', state: 'content', size: '1366,900', extra: '&request_id=req-harness-403' },
  { name: 's5-notification', page: 'notification', state: 'content', size: '1366,1180' },
  { name: 's5-notification-skeleton', page: 'notification', state: 'loading', size: '1366,900' },
  { name: 's5-notification-empty', page: 'notification', state: 'empty', size: '1366,900' },
  { name: 's5-print-settings', page: 'print', state: 'content', size: '1366,1180' },
  { name: 's5-print-settings-skeleton', page: 'print', state: 'loading', size: '1366,900' },
  { name: 's5-couriers', page: 'couriers', state: 'content', size: '1366,900' },
  { name: 's5-couriers-skeleton', page: 'couriers', state: 'loading', size: '1366,900' },
  { name: 's5-couriers-empty', page: 'couriers', state: 'empty', size: '1366,900' },
  { name: 's5-recovery', page: 'recovery', state: 'content', size: '1366,900' },
  { name: 's5-recovery-skeleton', page: 'recovery', state: 'loading', size: '1366,900' },
  { name: 's5-recovery-empty', page: 'recovery', state: 'empty', size: '1366,900' },
]

function runChrome(args) {
  const result = spawnSync(CHROME, args, { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 })
  if (result.status !== 0) {
    throw new Error(`chrome failed (${result.status}): ${result.stderr}`)
  }
  return result.stdout
}

function screenshot(url, png, size) {
  runChrome([
    '--headless=new',
    '--no-sandbox',
    '--disable-gpu',
    '--hide-scrollbars',
    '--force-prefers-reduced-motion',
    '--virtual-time-budget=3000',
    `--window-size=${size}`,
    `--screenshot=${png}`,
    url,
  ])
}

function dumpDom(url, size, extraArgs = []) {
  return runChrome([
    '--headless=new',
    '--no-sandbox',
    '--disable-gpu',
    '--hide-scrollbars',
    '--virtual-time-budget=3000',
    `--window-size=${size}`,
    ...extraArgs,
    '--dump-dom',
    url,
  ])
}

function decodeHtml(text) {
  return text
    .replace(/&quot;/g, '"')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&')
}

async function waitForServer(url, timeoutMs = 30000) {
  const start = Date.now()
  while (Date.now() - start < timeoutMs) {
    try {
      const response = await fetch(url)
      if (response.ok) return
    } catch {
      // keep polling
    }
    await new Promise((resolve) => setTimeout(resolve, 200))
  }
  throw new Error(`server not ready: ${url}`)
}

function cleanupHarnessFiles() {
  for (const file of [HARNESS_HTML, HARNESS_TS]) {
    if (fs.existsSync(file)) fs.unlinkSync(file)
  }
}

async function main() {
  fs.mkdirSync(EVIDENCE, { recursive: true })
  cleanupHarnessFiles()
  fs.writeFileSync(HARNESS_HTML, HARNESS_HTML_SOURCE)
  fs.writeFileSync(HARNESS_TS, HARNESS_TS_SOURCE)

  // 构建最新产物，供 vite preview 截真实登录页 / 路由守卫跳转
  const build = spawnSync('npm', ['run', 'build'], { cwd: ADMIN, encoding: 'utf8' })
  if (build.status !== 0) {
    throw new Error(`admin build failed:\n${build.stdout}\n${build.stderr}`)
  }

  const dev = spawn(process.execPath, [VITE_BIN, '--port', String(DEV_PORT), '--strictPort', '--host', '127.0.0.1'], {
    cwd: ADMIN,
    stdio: 'ignore',
  })
  const preview = spawn(process.execPath, [VITE_BIN, 'preview', '--port', String(PREVIEW_PORT), '--strictPort', '--host', '127.0.0.1'], {
    cwd: ADMIN,
    stdio: 'ignore',
  })
  const killServers = () => {
    for (const child of [dev, preview]) {
      if (!child.killed) child.kill('SIGTERM')
    }
  }
  process.on('exit', () => {
    killServers()
    cleanupHarnessFiles()
  })

  try {
    await waitForServer(`${DEV_URL}/s5-harness.html`)
    await waitForServer(`${PREVIEW_URL}/login`)

    const metrics = {}

    // 真实构建产物：登录页
    screenshot(`${PREVIEW_URL}/login`, path.join(EVIDENCE, 'admin-login.png'), '1366,900')
    const loginDom = dumpDom(`${PREVIEW_URL}/login`, '1366,900')
    metrics['admin-login'] = {
      title: (loginDom.match(/<title>([\s\S]*?)<\/title>/) ?? [])[1]?.trim() ?? null,
      brandVisible: loginDom.includes('青屿订货'),
      loginFieldVisible: loginDom.includes('账号 + 口令登录'),
    }
    // 真实构建产物：无令牌访问 /dashboard 被路由守卫拦下 → /login?redirect=/dashboard
    screenshot(`${PREVIEW_URL}/dashboard`, path.join(EVIDENCE, 'admin-guard-redirect.png'), '1366,900')
    const guardDom = dumpDom(`${PREVIEW_URL}/dashboard`, '1366,900')
    metrics['admin-guard-redirect'] = {
      guardRedirectedToLogin:
        guardDom.includes('账号 + 口令登录') && guardDom.includes('青屿订货'),
      note: '真实构建产物、无后端、无令牌访问 /dashboard；路由守卫重定向到 /login?redirect=/dashboard，渲染画面与登录页相同，故 PNG 与 admin-login.png 字节一致',
    }

    for (const item of HARNESS_PAGES) {
      const qs = `page=${item.page}&state=${item.state}${item.extra ?? ''}`
      const url = `${DEV_URL}/s5-harness.html?${qs}`
      const png = path.join(EVIDENCE, `${item.name}.png`)
      screenshot(url, png, item.size)
      const dom = dumpDom(url, item.size)
      const ready = dom.includes('data-harness-ready="1"')
      const match = dom.match(/<pre id="harness-metrics"[^>]*>([\s\S]*?)<\/pre>/)
      if (!match) throw new Error(`${item.name}: missing #harness-metrics (ready=${ready})`)
      metrics[item.name] = JSON.parse(decodeHtml(match[1]))
      if (item.state === 'loading') {
        const reducedDom = dumpDom(url, item.size, ['--force-prefers-reduced-motion'])
        const reducedMatch = reducedDom.match(/<pre id="harness-metrics"[^>]*>([\s\S]*?)<\/pre>/)
        if (!reducedMatch) throw new Error(`${item.name}: missing reduced #harness-metrics`)
        metrics[`${item.name}:reduced`] = JSON.parse(decodeHtml(reducedMatch[1]))
      }
      console.log(`captured ${item.name}.png + metrics`)
    }

    fs.writeFileSync(path.join(EVIDENCE, 's5-metrics.json'), JSON.stringify(metrics, null, 2))
    console.log('wrote docs/ui-refresh/S5/evidence/s5-metrics.json')
  } finally {
    killServers()
    cleanupHarnessFiles()
  }
}

main().catch((error) => {
  console.error(error)
  cleanupHarnessFiles()
  process.exit(1)
})
