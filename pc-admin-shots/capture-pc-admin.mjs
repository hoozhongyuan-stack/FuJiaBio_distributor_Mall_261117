#!/usr/bin/env node
/**
 * PC 管理后台真实页面截图（main@d182993，仅含 A 片外壳/菜单/轻页头）。
 *
 * 复用 docs/ui-refresh/A 的 harness：把 A 的 shell-harness-app.ts 原样拷进 admin 作为临时入口，
 * 只做 3 处注入，不另写静态页面：
 *   1. 允许用 ?path=&query= 直达任意真实路由（A 的 pathMap 只覆盖部分页面）；
 *   2. 允许用 ?sel= 指定该页的「已渲染」就绪选择器；
 *   3. 额外补 4 组 mock 接口（配送费结算/明细、通知模板、回收商品），
 *      避免必需页面在 A 的 mock 表里落到空表 or 类型不符。
 * 组件、路由、Element Plus、tokens.css/theme.css 全部走真实代码；数据仅 mock fetch。
 *
 * 用法：node pc-admin-shots/capture-pc-admin.mjs
 */

import { spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '..')
const ADMIN = path.join(ROOT, 'admin')
const OUT = __dirname
const HARNESS_SRC = path.join(ROOT, 'docs/ui-refresh/A/shell-harness-app.ts')

const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  '/opt/google/chrome/chrome',
  '/usr/local/bin/google-chrome',
  '/usr/local/bin/chromium',
].filter(Boolean)
const CHROME = CHROME_CANDIDATES.find((item) => fs.existsSync(item))
const VITE_BIN = path.join(ADMIN, 'node_modules/vite/bin/vite.js')

const DEV_PORT = 5198
const CDP_PORT = 9334
const DEV_URL = `http://127.0.0.1:${DEV_PORT}`
const CDP_URL = `http://127.0.0.1:${CDP_PORT}`

const HARNESS_HTML = path.join(ADMIN, 'pc-admin-shots-harness.html')
const HARNESS_TS = path.join(ADMIN, 'src/pc-admin-shots-harness.ts')

const HARNESS_HTML_SOURCE = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>HARNESS · PC 管理后台 main@d182993</title>
<style>
.pc-harness-badge{position:fixed;left:50%;bottom:12px;transform:translateX(-50%);z-index:9999;background:#122342;color:#fff;font:11px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;padding:4px 10px;border-radius:999px;pointer-events:none;white-space:nowrap}
.pc-harness-corner{position:fixed;right:12px;bottom:12px;z-index:9999;background:#C0324A;color:#fff;font:700 10px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;letter-spacing:.6px;padding:4px 8px;border-radius:4px;pointer-events:none;white-space:nowrap}
</style>
</head>
<body>
<div id="app"></div>
<pre id="harness-metrics" style="display:none"></pre>
<div class="pc-harness-badge">HARNESS · mock API · main@d182993 实机渲染（非真实后端业务截图）</div>
<div class="pc-harness-corner">HARNESS · MOCK</div>
<script type="module" src="/src/pc-admin-shots-harness.ts"></script>
</body>
</html>
`

/** A 片 harness 的 3 处注入。 */
function buildHarnessSource(source) {
  const patchTargetFrom = "const target = pathMap[page] ?? { path: '/orders' }"
  const patchTargetTo = `const target = params.get('path')
  ? {
      path: params.get('path') as string,
      query: Object.fromEntries(new URLSearchParams(params.get('query') ?? '')),
    }
  : (pathMap[page] ?? { path: '/orders' })`

  const patchSelectorFrom = "    const selector = CONTENT_READY_SELECTORS[page] ?? '.page-title'"
  const patchSelectorTo =
    "    const selector = params.get('sel') ?? CONTENT_READY_SELECTORS[page] ?? '.page-title'"

  const extraMock = `  if (apiPath === '/admin/commission/settlements') return jsonResponse(paged([settlement]))
  // —— 以下 5 组为本次补数（A 的 mock 表未覆盖），字段取自 api/m4.ts / api/endpoints.ts / api/delivery.ts 类型 ——
  if (apiPath === '/admin/commission/items') {
    return jsonResponse(
      paged([
        {
          order_item_id: 1,
          order_no: 'XS202612210001',
          salesperson_id: 7,
          commission_kind: 'rate',
          commission_cent: 900,
          settled: false,
          signed_at: now,
        },
        {
          order_item_id: 2,
          order_no: 'XS202612200014',
          salesperson_id: 7,
          commission_kind: 'fixed',
          commission_cent: 500,
          settled: true,
          signed_at: '2026-12-20T08:30:00Z',
        },
      ]),
    )
  }
  if (apiPath === '/admin/delivery-fee/settlements') {
    return jsonResponse(
      paged([
        {
          settlement_no: 'JS202612220002',
          courier_id: 3,
          period_start: '2026-12-01',
          period_end: '2026-12-15',
          status: 'confirmed',
          accrual_cent: 9600,
          reversal_cent: 800,
          adjustment_cent: 0,
          paid_cent: 5000,
          closing_unpaid_cent: 3800,
          items: [],
          payments: [],
        },
        {
          settlement_no: 'JS202612220003',
          courier_id: 5,
          period_start: '2026-11-16',
          period_end: '2026-11-30',
          status: 'paid',
          accrual_cent: 7200,
          reversal_cent: 0,
          adjustment_cent: 200,
          paid_cent: 7400,
          closing_unpaid_cent: 0,
          items: [],
          payments: [],
        },
      ]),
    )
  }
  if (apiPath === '/admin/delivery-fee/items') {
    return jsonResponse(
      paged([
        {
          task_id: 501,
          task_no: 'PT202612210001',
          order_no: 'XS202612210001',
          courier_id: 3,
          courier_fee_cent: 800,
          qty_received_base: 5,
          settled: false,
          signed_at: now,
        },
        {
          task_id: 502,
          task_no: 'PT202612200007',
          order_no: 'XS202612200014',
          courier_id: 5,
          courier_fee_cent: 1200,
          qty_received_base: 8,
          settled: true,
          signed_at: '2026-12-20T08:30:00Z',
        },
      ]),
    )
  }
  if (apiPath === '/admin/notification-templates') {
    const nodes = [
      ['order_submitted', '订单已提交', '您的订单 {{order_no}} 已提交，等待付款'],
      ['order_paid', '订单已付款', '订单 {{order_no}} 已付款 {{payable}} 元'],
      ['order_outbound', '订单已出库', '订单 {{order_no}} 已出库，配送员 {{courier_name}}'],
      ['delivery_signed', '订单已签收', '订单 {{order_no}} 已签收，实收 {{paid}} 元'],
      ['after_sale_created', '售后已受理', '售后单 {{after_sale_no}} 已受理'],
      ['refund_finished', '退款已完成', '退款 {{refund_no}} 已到账'],
      ['invoice_issued', '发票已开具', '发票 {{invoice_no}} 已开具'],
      ['stock_alert', '库存预警', '商品 {{product_name}} 低于安全库存'],
      ['settlement_paid', '结算已付款', '结算单 {{settlement_no}} 已付款'],
    ]
    return jsonResponse({
      items: nodes.map(([node, title, body], index) => ({
        node,
        title,
        body_template: body,
        updated_by: index === 0 ? 1 : null,
        updated_at: index === 0 ? now : null,
        custom: index === 0,
      })),
    })
  }
  if (apiPath === '/admin/recovery-products') {
    return jsonResponse([
      {
        recovery_product_id: 1,
        name: '青屿酱油空瓶（回收）',
        unit_name: '个',
        unit_price_cent: 50,
        status: 'on',
      },
      {
        recovery_product_id: 2,
        name: '青屿米醋空瓶（回收）',
        unit_name: '个',
        unit_price_cent: 40,
        status: 'on',
      },
      {
        recovery_product_id: 3,
        name: '周转箱（回收）',
        unit_name: '个',
        unit_price_cent: 300,
        status: 'off',
      },
    ])
  }`

  let out = source
  if (!out.includes(patchTargetFrom)) throw new Error('harness patch anchor 1 missing')
  out = out.replace(patchTargetFrom, patchTargetTo)
  if (!out.includes(patchSelectorFrom)) throw new Error('harness patch anchor 2 missing')
  out = out.replace(patchSelectorFrom, patchSelectorTo)
  const anchor3 = "  if (apiPath === '/admin/commission/settlements') return jsonResponse(paged([settlement]))"
  if (!out.includes(anchor3)) throw new Error('harness patch anchor 3 missing')
  out = out.replace(anchor3, extraMock)
  return out
}

const SHOTS = [
  {
    file: '01-dashboard-1366x900.png',
    path: '/dashboard',
    sel: '.metric-card .card-label',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '02-dashboard-1920x1080.png',
    path: '/dashboard',
    sel: '.metric-card .card-label',
    viewport: { width: 1920, height: 1080 },
  },
  {
    file: '03-orders-1366x900.png',
    path: '/orders',
    sel: '.el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '04-orders-1920x1080.png',
    path: '/orders',
    sel: '.el-table tbody tr',
    viewport: { width: 1920, height: 1080 },
  },
  {
    file: '05-aftersales-1366x900.png',
    path: '/aftersales',
    query: { tab: 'after-sales' },
    sel: '.el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '06-refunds-1366x900.png',
    path: '/aftersales',
    query: { tab: 'refunds' },
    sel: '.el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '07-invoice-applications-1366x900.png',
    path: '/invoices',
    query: { tab: 'applications' },
    sel: '.el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '08-invoice-records-1366x900.png',
    path: '/invoices',
    query: { tab: 'invoices' },
    sel: '.el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '09-notification-settings-1366x900.png',
    path: '/notifications/config',
    sel: '.notification-settings-view .el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '10-stock-ops-1366x900.png',
    path: '/stock-ops',
    query: { tab: 'counts' },
    sel: '.el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '11-recovery-products-1366x900.png',
    path: '/products/recovery',
    sel: '.recovery-view .el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '12-purchase-orders-1366x900.png',
    path: '/purchase',
    query: { tab: 'orders' },
    sel: '.el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '13-settlement-commission-1366x900.png',
    path: '/settlement',
    query: { tab: 'commission' },
    sel: '.el-table tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '14-settlement-commission-items-1366x900.png',
    path: '/settlement',
    query: { tab: 'commission-items' },
    sel: '[data-test="commission-items-table"] tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '15-settlement-delivery-fee-1366x900.png',
    path: '/settlement',
    query: { tab: 'delivery-fee' },
    sel: '[data-test="settlements-table"] tbody tr',
    viewport: { width: 1366, height: 900 },
  },
  {
    file: '16-settlement-delivery-fee-items-1366x900.png',
    path: '/settlement',
    query: { tab: 'delivery-fee-items' },
    sel: '[data-test="delivery-fee-items-table"] tbody tr',
    viewport: { width: 1366, height: 900 },
  },
]

async function waitForHttp(url, timeoutMs = 30000) {
  const start = Date.now()
  while (Date.now() - start < timeoutMs) {
    try {
      const response = await fetch(url)
      if (response.ok) return response
    } catch {
      // keep polling
    }
    await new Promise((resolve) => setTimeout(resolve, 150))
  }
  throw new Error(`server not ready: ${url}`)
}

function cleanupHarnessFiles() {
  if (process.env.KEEP_HARNESS === '1') return
  for (const file of [HARNESS_HTML, HARNESS_TS]) {
    if (fs.existsSync(file)) fs.unlinkSync(file)
  }
}

class Cdp {
  constructor(ws) {
    this.ws = ws
    this.id = 0
    this.pending = new Map()
    this.events = []
    ws.addEventListener('message', (event) => {
      const message = JSON.parse(String(event.data))
      if (!message.id) {
        if (message.method === 'Runtime.exceptionThrown') {
          this.events.push(
            `exception: ${message.params?.exceptionDetails?.exception?.description ?? message.params?.exceptionDetails?.text ?? ''}`,
          )
        }
        if (message.method === 'Runtime.consoleAPICalled') {
          this.events.push(
            `console.${message.params?.type}: ${(message.params?.args ?? [])
              .map((arg) => arg.value ?? arg.description ?? '')
              .join(' ')}`,
          )
        }
        return
      }
      const pending = this.pending.get(message.id)
      if (!pending) return
      this.pending.delete(message.id)
      if (message.error) pending.reject(new Error(`${message.error.message}`))
      else pending.resolve(message.result)
    })
  }

  send(method, params = {}) {
    const id = ++this.id
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject })
      this.ws.send(JSON.stringify({ id, method, params }))
    })
  }
}

async function connectCdp() {
  const listResponse = await waitForHttp(`${CDP_URL}/json/list`)
  const targets = await listResponse.json()
  const page = targets.find((item) => item.type === 'page')
  if (!page?.webSocketDebuggerUrl) throw new Error('no CDP page target')
  const ws = new WebSocket(page.webSocketDebuggerUrl)
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true })
    ws.addEventListener('error', () => reject(new Error('CDP websocket error')), { once: true })
  })
  const cdp = new Cdp(ws)
  await cdp.send('Page.enable')
  await cdp.send('Runtime.enable')
  return cdp
}

async function setViewport(cdp, width, height) {
  await cdp.send('Emulation.setDeviceMetricsOverride', {
    width,
    height,
    deviceScaleFactor: 1,
    mobile: false,
  })
}

async function navigateAndWait(cdp, url, timeoutMs = 25000) {
  cdp.events.length = 0
  await cdp.send('Page.navigate', { url })
  const started = Date.now()
  while (Date.now() - started < timeoutMs) {
    const result = await cdp.send('Runtime.evaluate', {
      expression:
        "JSON.stringify({ ready: document.documentElement.dataset.harnessReady === '1', href: location.href })",
      returnByValue: true,
    })
    try {
      const value = JSON.parse(result.result.value)
      if (value.ready) return
    } catch {
      // page still loading
    }
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
  throw new Error(`harness not ready: ${url}\n${cdp.events.slice(-8).join('\n')}`)
}

async function settle(cdp) {
  // 等骨架屏退场、字体与过渡收敛，再截图
  const started = Date.now()
  while (Date.now() - started < 8000) {
    const result = await cdp.send('Runtime.evaluate', {
      expression:
        "JSON.stringify({ loading: !!document.querySelector('.table-skeleton, .skeleton-metric, .el-loading-mask'), fonts: document.fonts.status })",
      returnByValue: true,
    })
    const value = JSON.parse(result.result.value)
    if (!value.loading && value.fonts === 'loaded') break
    await new Promise((resolve) => setTimeout(resolve, 120))
  }
  await new Promise((resolve) => setTimeout(resolve, 260))
}

async function readState(cdp) {
  const result = await cdp.send('Runtime.evaluate', {
    expression: `JSON.stringify({
      route: location.pathname + location.search,
      viewport: [window.innerWidth, window.innerHeight],
      horizontalOverflow: document.documentElement.scrollWidth > window.innerWidth,
      pageTitle: document.querySelector('.page-title')?.innerText?.trim() ?? null,
      moduleTab: document.querySelector('.module-tabs .el-tabs__item.is-active')?.innerText?.trim() ?? null,
      navActive: document.querySelector('.nav-item.is-active .nav-label')?.innerText?.trim() ?? null,
      breadcrumb: document.querySelector('.breadcrumb')?.innerText?.replace(/\\s+/g, ' ').trim() ?? null,
      rows: document.querySelectorAll('.el-table tbody tr').length,
      emptyText: document.querySelector('.el-empty')?.innerText?.replace(/\\s+/g, ' ').trim() ?? null,
      errorText: document.querySelector('.el-alert--error .el-alert__title')?.innerText?.trim() ?? null,
    })`,
    returnByValue: true,
  })
  return JSON.parse(result.result.value)
}

async function screenshot(cdp, file, width, height) {
  const result = await cdp.send('Page.captureScreenshot', {
    format: 'png',
    clip: { x: 0, y: 0, width, height, scale: 1 },
    captureBeyondViewport: false,
  })
  fs.writeFileSync(file, Buffer.from(result.data, 'base64'))
}

async function main() {
  if (!CHROME) throw new Error('Chrome not found; set CHROME_BIN')
  if (!fs.existsSync(VITE_BIN)) throw new Error(`vite not installed: ${VITE_BIN} (run npm ci in admin/)`)
  fs.mkdirSync(OUT, { recursive: true })
  cleanupHarnessFiles()
  fs.writeFileSync(HARNESS_HTML, HARNESS_HTML_SOURCE)
  fs.writeFileSync(HARNESS_TS, buildHarnessSource(fs.readFileSync(HARNESS_SRC, 'utf8')))

  const dev = spawn(
    process.execPath,
    [VITE_BIN, '--port', String(DEV_PORT), '--strictPort', '--host', '127.0.0.1'],
    { cwd: ADMIN, stdio: 'ignore' },
  )
  const chromeProfile = fs.mkdtempSync('/tmp/pc-admin-shots-chrome-')
  const chrome = spawn(
    CHROME,
    [
      '--headless=new',
      '--no-sandbox',
      '--disable-gpu',
      '--hide-scrollbars',
      '--force-prefers-reduced-motion',
      `--remote-debugging-port=${CDP_PORT}`,
      '--remote-allow-origins=*',
      `--user-data-dir=${chromeProfile}`,
      'about:blank',
    ],
    { stdio: 'ignore' },
  )
  const cleanup = () => {
    if (!dev.killed) dev.kill('SIGTERM')
    if (!chrome.killed) chrome.kill('SIGTERM')
    cleanupHarnessFiles()
  }
  process.on('exit', cleanup)

  const report = []
  try {
    await waitForHttp(`${DEV_URL}/pc-admin-shots-harness.html`)
    await waitForHttp(`${CDP_URL}/json/version`)
    const cdp = await connectCdp()

    for (const shot of SHOTS) {
      await setViewport(cdp, shot.viewport.width, shot.viewport.height)
      const query = new URLSearchParams({ path: shot.path, sel: shot.sel })
      if (shot.query) query.set('query', new URLSearchParams(shot.query).toString())
      const url = `${DEV_URL}/pc-admin-shots-harness.html?${query.toString()}`
      await navigateAndWait(cdp, url)
      await settle(cdp)
      const state = await readState(cdp)
      await screenshot(cdp, path.join(OUT, shot.file), shot.viewport.width, shot.viewport.height)
      report.push({ file: shot.file, ...shot, state })
      console.log(
        `captured ${shot.file} route=${state.route} rows=${state.rows} overflow=${state.horizontalOverflow}` +
          (state.emptyText ? ` empty="${state.emptyText.slice(0, 40)}"` : '') +
          (state.errorText ? ` error="${state.errorText}"` : ''),
      )
    }

    fs.writeFileSync(path.join(OUT, 'capture-report.json'), JSON.stringify(report, null, 2))
    cdp.ws.close()
  } finally {
    cleanup()
    await new Promise((resolve) => setTimeout(resolve, 300))
    try {
      fs.rmSync(chromeProfile, { recursive: true, force: true })
    } catch {
      // Chrome 退出时缓存目录可能仍在收尾，忽略临时目录清理失败
    }
  }
}

main().catch((error) => {
  console.error(error)
  cleanupHarnessFiles()
  process.exit(1)
})
