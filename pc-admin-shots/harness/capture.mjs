#!/usr/bin/env node
/**
 * PC 后台基线截图采集（main@bc379b2，客户模块已合入）：
 * 沿用 docs/ui-refresh/A/shell-harness-app.ts + capture-shell-harness.mjs 的做法 ——
 * 临时在 admin 下生成入口，用真实 App/Router/Element Plus + tokens.css/theme.css 渲染，
 * 仅以 mock fetch 提供接口数据（无后端），通过 CDP 以真实视口截图并量取 computedStyle。
 * 截图右下方固定带 HARNESS · MOCK 角标。
 *
 * 用法：
 *   node harness/capture.mjs            # 默认输出到上一级目录
 *   OUT=/tmp/shots node harness/capture.mjs
 */

import { spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = process.env.REPO_ROOT || '/workspace/FuJiaBio_distributor_Mall_261117-gppw3yhp'
const ADMIN = path.join(ROOT, 'admin')
// 默认落在脚本上级目录（本目录随截图一起交付，便于就地复现）
const OUT = process.env.OUT || path.resolve(__dirname, '..')
const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  '/opt/google/chrome/chrome',
  '/usr/local/bin/google-chrome',
  '/usr/local/bin/chromium',
].filter(Boolean)
const CHROME = CHROME_CANDIDATES.find((item) => fs.existsSync(item))
const VITE_BIN = path.join(ADMIN, 'node_modules/vite/bin/vite.js')

const DEV_PORT = 5201
const CDP_PORT = 9337
const DEV_URL = `http://127.0.0.1:${DEV_PORT}`
const CDP_URL = `http://127.0.0.1:${CDP_PORT}`

const HARNESS_HTML = path.join(ADMIN, 'pc-baseline-harness.html')
const HARNESS_TS = path.join(ADMIN, 'src/pc-baseline-harness.ts')
const HARNESS_TS_SOURCE = fs.readFileSync(path.join(__dirname, 'harness-app.ts'), 'utf8')

const HARNESS_HTML_SOURCE = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>HARNESS · PC 后台基线截图</title>
<style>
.pc-harness-badge{position:fixed;left:50%;bottom:12px;transform:translateX(-50%);z-index:9999;background:#122342;color:#fff;font:11px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;padding:4px 10px;border-radius:999px;pointer-events:none;white-space:nowrap}
.pc-harness-corner{position:fixed;right:12px;bottom:12px;z-index:9999;background:#C0324A;color:#fff;font:700 10px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;letter-spacing:.6px;padding:4px 8px;border-radius:4px;pointer-events:none;white-space:nowrap}
</style>
</head>
<body>
<div id="app"></div>
<pre id="harness-metrics" style="display:none"></pre>
<div class="pc-harness-badge">HARNESS · mock API · PC 后台基线截图（非真实后端业务截图）</div>
<div class="pc-harness-corner">HARNESS · MOCK</div>
<script type="module" src="/src/pc-baseline-harness.ts"></script>
</body>
</html>
`

async function waitForHttp(url, timeoutMs = 40000) {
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

async function navigateAndWait(cdp, url, timeoutMs = 30000) {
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

const VP = {
  '1366x900': { width: 1366, height: 900 },
  '1920x1080': { width: 1920, height: 1080 },
}

/** 场景：客户三页固定双视口；对照页只出 1366×900。 */
const SCENARIOS = [
  { name: 'customer-list', page: 'customer-list', viewports: ['1366x900', '1920x1080'] },
  { name: 'customer-list-dialog-detail', page: 'customer-list', dialog: 'detail', viewports: ['1366x900', '1920x1080'] },
  { name: 'customer-review', page: 'customer-review', viewports: ['1366x900', '1920x1080'] },
  { name: 'customer-review-dialog', page: 'customer-review', dialog: 'review', viewports: ['1366x900', '1920x1080'] },
  { name: 'customer-levels', page: 'customer-levels', viewports: ['1366x900', '1920x1080'] },
  { name: 'customer-levels-dialog-create', page: 'customer-levels', dialog: 'create', viewports: ['1366x900', '1920x1080'] },
  { name: 'ref-dashboard', page: 'dashboard', viewports: ['1366x900'] },
  { name: 'ref-orders', page: 'orders', viewports: ['1366x900'] },
  { name: 'ref-products', page: 'products', viewports: ['1366x900'] },
  { name: 'ref-stock-ops', page: 'stock-ops', viewports: ['1366x900'] },
  { name: 'ref-delivery-tasks', page: 'delivery-tasks', viewports: ['1366x900'] },
  { name: 'ref-settlement-commission', page: 'settlement-commission', viewports: ['1366x900'] },
  { name: 'ref-settlement-delivery-fee', page: 'settlement-delivery-fee', viewports: ['1366x900'] },
  { name: 'ref-reports', page: 'reports', viewports: ['1366x900'] },
  { name: 'ref-decoration', page: 'decoration', viewports: ['1366x900'] },
  { name: 'ref-notification-settings', page: 'notification-settings', viewports: ['1366x900'] },
]

function scenarioUrl(item) {
  const query = new URLSearchParams({ page: item.page })
  if (item.dialog) query.set('dialog', item.dialog)
  return `${DEV_URL}/pc-baseline-harness.html?${query.toString()}`
}

async function main() {
  if (!CHROME) throw new Error('Chrome not found; set CHROME_BIN')
  if (!fs.existsSync(VITE_BIN)) throw new Error(`vite not installed: ${VITE_BIN}`)
  fs.mkdirSync(OUT, { recursive: true })
  cleanupHarnessFiles()
  fs.writeFileSync(HARNESS_HTML, HARNESS_HTML_SOURCE)
  fs.writeFileSync(HARNESS_TS, HARNESS_TS_SOURCE)

  const dev = spawn(
    process.execPath,
    [VITE_BIN, '--port', String(DEV_PORT), '--strictPort', '--host', '127.0.0.1'],
    { cwd: ADMIN, stdio: 'ignore' },
  )
  const chromeProfile = fs.mkdtempSync('/tmp/pc-baseline-chrome-')
  const chrome = spawn(
    CHROME,
    [
      '--headless=new',
      '--no-sandbox',
      '--disable-gpu',
      '--hide-scrollbars',
      '--force-prefers-reduced-motion',
      '--font-render-hinting=none',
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
    await waitForHttp(`${DEV_URL}/pc-baseline-harness.html`)
    await waitForHttp(`${CDP_URL}/json/version`)
    const cdp = await connectCdp()
    const metrics = {}

    for (const item of SCENARIOS) {
      for (const key of item.viewports) {
        const viewport = VP[key]
        await setViewport(cdp, viewport.width, viewport.height)
        await navigateAndWait(cdp, scenarioUrl(item))
        const file = path.join(OUT, `${item.name}-${key}.png`)
        await screenshot(cdp, file, viewport.width, viewport.height)
        metrics[`${item.name}-${key}`] = await readMetrics(cdp)
        console.log(`captured ${item.name}-${key}`)
      }
    }

    fs.writeFileSync(path.join(OUT, 'metrics.json'), JSON.stringify(metrics, null, 2))
    console.log(`wrote ${path.join(OUT, 'metrics.json')}`)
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
