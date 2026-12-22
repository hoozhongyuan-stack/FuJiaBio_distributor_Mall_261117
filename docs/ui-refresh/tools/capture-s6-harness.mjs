#!/usr/bin/env node
/**
 * S6（PC 重页面批 18 页 + 收尾项）证据采集：
 * 临时在 admin 下生成入口，用真实 Vue 组件 + Element Plus + tokens.css/theme.css 渲染，
 * 仅以 mock fetch 提供接口数据（无后端），逐页输出 computedStyle 指标并截图；
 * 截图均带 HARNESS 角标，不冒充真实后端页面。
 *
 * 截图固定 --force-prefers-reduced-motion；正常态 metrics 不采集呼吸动画实时 opacity，
 * 减弱动态静态值以 :reduced 条目为准。
 * 用法：node docs/ui-refresh/tools/capture-s6-harness.mjs
 * 前置：admin 依赖已安装；本机有 Chrome（默认 /opt/google/chrome/chrome，可用 CHROME_BIN 覆盖）。
 */

import { spawn, spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const ADMIN = path.join(ROOT, 'admin')
const EVIDENCE = path.join(ROOT, 'docs/ui-refresh/S6/evidence')
const CHROME = process.env.CHROME_BIN || '/opt/google/chrome/chrome'
const VITE_BIN = path.join(ADMIN, 'node_modules/vite/bin/vite.js')

const DEV_PORT = 5198
const DEV_URL = `http://127.0.0.1:${DEV_PORT}`

const HARNESS_HTML = path.join(ADMIN, 's6-harness.html')
const HARNESS_TS = path.join(ADMIN, 'src/s6-harness.ts')
const HARNESS_TS_SOURCE = fs.readFileSync(path.join(__dirname, 's6-harness-app.ts'), 'utf8')

const HARNESS_HTML_SOURCE = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>HARNESS · admin S6</title>
<style>
.s6-harness-badge{position:fixed;left:50%;bottom:12px;transform:translateX(-50%);z-index:9999;background:#122342;color:#fff;font:11px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;padding:4px 10px;border-radius:999px;pointer-events:none;white-space:nowrap}
</style>
</head>
<body>
<div id="app"></div>
<pre id="harness-metrics" style="display:none"></pre>
<div class="s6-harness-badge">HARNESS · mock API · S6 组件渲染量取（非真实后端业务截图）</div>
<script type="module" src="/src/s6-harness.ts"></script>
</body>
</html>
`

const CONTENT_PAGES = [
  { key: 's6-order-list', page: 'order-list', state: 'content' },
  { key: 's6-print-queue', page: 'print-queue', state: 'content' },
  { key: 's6-order-detail', page: 'order-detail', state: 'content' },
  { key: 's6-print-workbench', page: 'print-workbench', state: 'content' },
  { key: 's6-delivery-task-list', page: 'delivery-task-list', state: 'content' },
  { key: 's6-delivery-task-detail', page: 'delivery-task-detail', state: 'content' },
  { key: 's6-cash-collections', page: 'cash-collections', state: 'content' },
  { key: 's6-paper-receipts', page: 'paper-receipts', state: 'content' },
  { key: 's6-after-sales', page: 'after-sales', state: 'content' },
  { key: 's6-invoices', page: 'invoices', state: 'content' },
  { key: 's6-purchase', page: 'purchase', state: 'content' },
  { key: 's6-stock-ops', page: 'stock-ops', state: 'content' },
  { key: 's6-settlement', page: 'settlement', state: 'content' },
  { key: 's6-coupons', page: 'coupons', state: 'content' },
  { key: 's6-decoration', page: 'decoration', state: 'content' },
  { key: 's6-reports', page: 'reports', state: 'content' },
  { key: 's6-archive', page: 'archive', state: 'content' },
]

const LOADING_PAGES = [...CONTENT_PAGES, { key: 's6-dashboard', page: 'dashboard', state: 'loading' }].map(
  (item) => ({ ...item, state: 'loading' }),
)

const EMPTY_PAGES = [
  'order-list',
  'print-queue',
  'delivery-task-list',
  'cash-collections',
  'paper-receipts',
  'after-sales',
  'invoices',
  'purchase',
  'stock-ops',
  'settlement',
  'coupons',
  'decoration',
  'reports',
  'archive',
]

// 截图裁剪：全部内容态 1366；骨架/空态只截代表页（其余仍采集 metrics）
const EXTRA_SCREENSHOTS = new Set([
  's6-order-list-skeleton',
  's6-order-detail-skeleton',
  's6-reports-skeleton',
  's6-archive-skeleton',
  's6-dashboard-skeleton',
  's6-order-list-empty',
  's6-reports-empty',
  's6-archive-empty',
  's6-order-detail-payment-empty',
])

const REDUCED_METRICS = new Set(['s6-order-list-skeleton', 's6-dashboard-skeleton'])
const ONLY = process.env.S6_ONLY ? new Set(process.env.S6_ONLY.split(',')) : null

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
    '--virtual-time-budget=12000',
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
    '--virtual-time-budget=12000',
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

function readMetrics(dom, label) {
  if (!dom.includes('data-harness-ready="1"')) {
    throw new Error(`${label}: harness not ready`)
  }
  const match = dom.match(/<pre id="harness-metrics"[^>]*>([\s\S]*?)<\/pre>/)
  if (!match) throw new Error(`${label}: missing #harness-metrics`)
  return JSON.parse(decodeHtml(match[1]))
}

async function main() {
  fs.mkdirSync(EVIDENCE, { recursive: true })
  cleanupHarnessFiles()
  fs.writeFileSync(HARNESS_HTML, HARNESS_HTML_SOURCE)
  fs.writeFileSync(HARNESS_TS, HARNESS_TS_SOURCE)

  const dev = spawn(process.execPath, [VITE_BIN, '--port', String(DEV_PORT), '--strictPort', '--host', '127.0.0.1'], {
    cwd: ADMIN,
    stdio: 'ignore',
  })
  const killServer = () => {
    if (!dev.killed) dev.kill('SIGTERM')
  }
  process.on('exit', () => {
    killServer()
    cleanupHarnessFiles()
  })

  try {
    await waitForServer(`${DEV_URL}/s6-harness.html`)
    const metrics = {}
    const size1366 = '1366,900'
    const size1920 = '1920,1080'

    const capture = (key, page, state, { shot = false, size = size1366, snapshotKey = key } = {}) => {
      const url = `${DEV_URL}/s6-harness.html?page=${encodeURIComponent(page)}&state=${encodeURIComponent(state)}`
      if (shot) screenshot(url, path.join(EVIDENCE, `${key}.png`), size)
      const dom = dumpDom(url, size)
      metrics[snapshotKey] = readMetrics(dom, snapshotKey)
      console.log(`captured ${snapshotKey}${shot ? ' + png' : ''}`)
      return url
    }

    for (const item of CONTENT_PAGES) {
      if (ONLY && !ONLY.has(item.page)) continue
      const url = capture(item.key, item.page, item.state, { shot: true })
      // 1920 仅采集 metrics（验证无横向溢出，不增加大截图体积）
      metrics[`${item.key}@1920`] = readMetrics(dumpDom(url, size1920), `${item.key}@1920`)
    }

    for (const item of LOADING_PAGES) {
      if (ONLY && !ONLY.has(item.page)) continue
      const key = item.key === 's6-dashboard' ? 's6-dashboard-skeleton' : `${item.key}-skeleton`
      const url = capture(key, item.page, 'loading', { shot: EXTRA_SCREENSHOTS.has(key) })
      if (REDUCED_METRICS.has(key)) {
        metrics[`${key}:reduced`] = readMetrics(
          dumpDom(url, size1366, ['--force-prefers-reduced-motion']),
          `${key}:reduced`,
        )
      }
    }

    // Dashboard 骨架 4×100px 等高卡（与内容卡逐项一致）/ scope 卡外 / 间距 16（S6 复评返工修正）
    if (!ONLY || ONLY.has('dashboard')) {
      const dashboardUrl = `${DEV_URL}/s6-harness.html?page=dashboard&state=content`
      metrics['s6-dashboard'] = readMetrics(dumpDom(dashboardUrl, size1366), 's6-dashboard')
    }

    for (const page of EMPTY_PAGES) {
      if (ONLY && !ONLY.has(page)) continue
      const key = `s6-${page}-empty`
      capture(key, page, 'empty', { shot: EXTRA_SCREENSHOTS.has(key) })
    }

    if (!ONLY || ONLY.has('order-detail-payment-empty')) {
      capture('s6-order-detail-payment-empty', 'order-detail-payment-empty', 'pay-empty', {
        shot: EXTRA_SCREENSHOTS.has('s6-order-detail-payment-empty'),
      })
    }

    // E1/E2 与支付文案状态收口（仅 metrics，不增加 PNG 数量）
    for (const item of [
      { key: 's6-order-list-filtered-empty', page: 'order-list-filtered', state: 'empty' },
      { key: 's6-print-queue-filtered-empty', page: 'print-queue-filtered', state: 'empty' },
      { key: 's6-order-detail-cancelled', page: 'order-detail-cancelled', state: 'cancelled' },
    ]) {
      if (ONLY && !ONLY.has(item.page)) continue
      capture(item.key, item.page, item.state, { shot: false })
    }

    fs.writeFileSync(path.join(EVIDENCE, 's6-metrics.json'), JSON.stringify(metrics, null, 2))
    console.log('wrote docs/ui-refresh/S6/evidence/s6-metrics.json')
  } finally {
    killServer()
    cleanupHarnessFiles()
  }
}

main().catch((error) => {
  console.error(error)
  cleanupHarnessFiles()
  process.exit(1)
})
