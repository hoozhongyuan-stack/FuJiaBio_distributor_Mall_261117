#!/usr/bin/env node
/**
 * B 片（PC 后台轻列表页批 · 10 页）证据采集：
 * 临时在 admin 下生成入口，用真实 Vue 视图 + Element Plus + tokens.css/theme.css 渲染，
 * 接口只由 mock fetch 提供（无后端）；通过 Chrome DevTools Protocol 以真实视口
 * （1366×900 / 1920×1080）量取 computedStyle 并截图；截图均带 HARNESS · MOCK 角标。
 *
 * 用法：node docs/ui-refresh/B/capture-light-lists-harness.mjs
 */
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const ADMIN = path.join(ROOT, 'admin')
const EVIDENCE = path.join(__dirname, 'evidence')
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

const HARNESS_HTML = path.join(ADMIN, 'pc-light-list-harness.html')
const HARNESS_TS = path.join(ADMIN, 'src/pc-light-list-harness.ts')
const HARNESS_TS_SOURCE = fs.readFileSync(path.join(__dirname, 'light-list-harness-app.ts'), 'utf8')

const HARNESS_HTML_SOURCE = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>HARNESS · admin B 片轻列表</title>
<style>
.pc-harness-badge{position:fixed;left:50%;bottom:12px;transform:translateX(-50%);z-index:9999;background:#122342;color:#fff;font:11px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;padding:4px 10px;border-radius:999px;pointer-events:none;white-space:nowrap}
.pc-harness-corner{position:fixed;right:12px;bottom:12px;z-index:9999;background:#C0324A;color:#fff;font:700 10px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;letter-spacing:.6px;padding:4px 8px;border-radius:4px;pointer-events:none;white-space:nowrap}
</style>
</head>
<body>
<div id="app"></div>
<pre id="harness-metrics" style="display:none"></pre>
<div class="pc-harness-badge">HARNESS · mock API · B 片轻列表页验收（非真实后端业务截图）</div>
<div class="pc-harness-corner">HARNESS · MOCK</div>
<script type="module" src="/src/pc-light-list-harness.ts"></script>
</body>
</html>
`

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
  for (const file of [HARNESS_HTML, HARNESS_TS]) {
    if (fs.existsSync(file)) fs.unlinkSync(file)
  }
}

class Cdp {
  constructor(ws) {
    this.ws = ws
    this.id = 0
    this.pending = new Map()
    ws.addEventListener('message', (event) => {
      const message = JSON.parse(String(event.data))
      if (!message.id) return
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
  const pageTarget = targets.find((item) => item.type === 'page')
  if (!pageTarget?.webSocketDebuggerUrl) throw new Error('no CDP page target')
  const ws = new WebSocket(pageTarget.webSocketDebuggerUrl)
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
  await cdp.send('Page.navigate', { url })
  const started = Date.now()
  while (Date.now() - started < timeoutMs) {
    const result = await cdp.send('Runtime.evaluate', {
      expression: "JSON.stringify({ ready: document.documentElement.dataset.harnessReady === '1' })",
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
  throw new Error(`harness not ready: ${url}`)
}

async function readMetrics(cdp) {
  const result = await cdp.send('Runtime.evaluate', {
    expression: "document.getElementById('harness-metrics')?.textContent ?? ''",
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

// 10 页（发票与售后各补一个非默认页签，共 12 个页签态）
const PAGES = [
  { key: 'order-list', page: 'order-list' },
  { key: 'print-queue', page: 'print-queue' },
  { key: 'delivery-tasks', page: 'delivery-tasks' },
  { key: 'cash-collections', page: 'cash-collections' },
  { key: 'paper-receipts', page: 'paper-receipts' },
  { key: 'after-sales', page: 'after-sales' },
  { key: 'after-sales-refunds', page: 'after-sales-refunds' },
  { key: 'invoices', page: 'invoices' },
  { key: 'invoices-issued', page: 'invoices-issued' },
  { key: 'couriers', page: 'couriers' },
  { key: 'recovery', page: 'recovery' },
  { key: 'notification-settings', page: 'notification-settings' },
]

const VIEWPORTS = [
  { key: '1366x900', width: 1366, height: 900 },
  { key: '1920x1080', width: 1920, height: 1080 },
]

// 只有首屏（items 为空）才允许出骨架；翻页只出 v-loading 遮罩
const STATE_SHOTS = [
  { state: 'content', shots: true },
  { state: 'empty', shots: true },
  { state: 'loading', shots: true },
  { state: 'refresh', shots: false },
]

// 评审 P1-3：1920 此前只度量没截图 → 工作台 / 订单 / 售后 / 发票补 1920 宽屏图
const WIDE_PAGES = [
  { key: 'dashboard', page: 'dashboard' },
  { key: 'order-list', page: 'order-list' },
  { key: 'after-sales', page: 'after-sales' },
  { key: 'invoices', page: 'invoices' },
]

// 评审 P2：明细弹窗 / 抽屉的 12 行骨架截图（列表已加载，明细请求挂起）
const DETAIL_SHOTS = [
  { key: 'paper-receipts-detail', page: 'paper-receipts', label: '核对明细' },
  { key: 'after-sales-detail', page: 'after-sales', label: '详情' },
  { key: 'invoices-detail', page: 'invoices', label: '详情' },
]

async function main() {
  if (!CHROME) throw new Error('Chrome not found; set CHROME_BIN')
  fs.mkdirSync(EVIDENCE, { recursive: true })
  cleanupHarnessFiles()
  fs.writeFileSync(HARNESS_HTML, HARNESS_HTML_SOURCE)
  fs.writeFileSync(HARNESS_TS, HARNESS_TS_SOURCE)

  const dev = spawn(
    process.execPath,
    [VITE_BIN, '--port', String(DEV_PORT), '--strictPort', '--host', '127.0.0.1'],
    { cwd: ADMIN, stdio: 'ignore' },
  )
  const chromeProfile = fs.mkdtempSync('/tmp/pc-light-list-chrome-')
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

  try {
    await waitForHttp(`${DEV_URL}/pc-light-list-harness.html`)
    await waitForHttp(`${CDP_URL}/json/version`)
    const cdp = await connectCdp()
    const metrics = {}

    for (const viewport of VIEWPORTS) {
      await setViewport(cdp, viewport.width, viewport.height)
      for (const item of PAGES) {
        for (const variant of STATE_SHOTS) {
          const url = `${DEV_URL}/pc-light-list-harness.html?page=${encodeURIComponent(item.page)}&state=${variant.state}`
          await navigateAndWait(cdp, url)
          const key = `${item.key}-${variant.state}-${viewport.key}`
          metrics[key] = await readMetrics(cdp)
          if (variant.shots && viewport.key === '1366x900') {
            await screenshot(cdp, path.join(EVIDENCE, `list-${key}.png`), viewport.width, viewport.height)
          }
          console.log(`captured ${key}`)
        }
      }
    }

    // 1920 宽屏补图（工作台 / 订单 / 售后 / 发票）
    await setViewport(cdp, 1920, 1080)
    for (const item of WIDE_PAGES) {
      const url = `${DEV_URL}/pc-light-list-harness.html?page=${encodeURIComponent(item.page)}&state=content`
      await navigateAndWait(cdp, url)
      metrics[`${item.key}-content-1920x1080`] = await readMetrics(cdp)
      await screenshot(cdp, path.join(EVIDENCE, `list-${item.key}-content-1920x1080.png`), 1920, 1080)
      console.log(`captured wide ${item.key}-1920x1080`)
    }

    // 明细弹窗 / 抽屉 12 行骨架（1366×900）
    await setViewport(cdp, 1366, 900)
    for (const item of DETAIL_SHOTS) {
      const url = `${DEV_URL}/pc-light-list-harness.html?page=${encodeURIComponent(item.page)}&state=detail`
      await navigateAndWait(cdp, url)
      const opened = await cdp.send('Runtime.evaluate', {
        expression: `(async () => {
          const ok = window.__bHarnessOpenDetail(${JSON.stringify(item.label)});
          const started = Date.now();
          while (Date.now() - started < 8000) {
            if (document.querySelector('.el-dialog .table-skeleton, .el-drawer .table-skeleton')) {
              return JSON.stringify({ opened: ok, rows: document.querySelectorAll('.el-dialog .table-skeleton__row, .el-drawer .table-skeleton__row').length });
            }
            await new Promise((resolve) => setTimeout(resolve, 50));
          }
          return JSON.stringify({ opened: ok, rows: 0 });
        })()`,
        awaitPromise: true,
        returnByValue: true,
      })
      const detail = JSON.parse(opened.result.value)
      metrics[`${item.key}-skeleton-1366x900`] = detail
      if (detail.rows > 0) {
        // 等抽屉 / 弹窗的入场动画收尾，避免截到过渡帧（文字重影）
        await new Promise((resolve) => setTimeout(resolve, 400))
        await screenshot(cdp, path.join(EVIDENCE, `list-${item.key}-skeleton-1366x900.png`), 1366, 900)
      }
      console.log(`captured detail ${item.key} rows=${detail.rows}`)
    }

    fs.writeFileSync(path.join(EVIDENCE, 'list-metrics.json'), JSON.stringify(metrics, null, 2))
    console.log('wrote docs/ui-refresh/B/evidence/list-metrics.json')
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
