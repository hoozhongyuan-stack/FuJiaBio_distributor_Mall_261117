#!/usr/bin/env node
/**
 * D 片（配置 / 报表 / 装修 5 页 · 布局对齐）证据采集：
 * 临时在 admin 下生成入口，真实 Vue 页面 + Element Plus + tokens.css / theme.css 渲染，
 * 仅用 mock fetch 提供接口数据（无后端）；通过 Chrome DevTools Protocol 在真实视口
 * （1366×900 / 1920×1080）量取 computedStyle 并截图；截图带 HARNESS · MOCK 角标。
 *
 * 用法：node docs/ui-refresh/D/capture-settings-harness.mjs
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

const DEV_PORT = 5199
const CDP_PORT = 9335
const DEV_URL = `http://127.0.0.1:${DEV_PORT}`
const CDP_URL = `http://127.0.0.1:${CDP_PORT}`

const HARNESS_HTML = path.join(ADMIN, 'pc-settings-harness.html')
const HARNESS_TS = path.join(ADMIN, 'src/pc-settings-harness.ts')
const HARNESS_TS_SOURCE = fs.readFileSync(path.join(__dirname, 'settings-pages-harness-app.ts'), 'utf8')

const HARNESS_HTML_SOURCE = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>HARNESS · admin D 片配置/报表/装修</title>
<style>
.pc-harness-badge{position:fixed;left:50%;bottom:12px;transform:translateX(-50%);z-index:9999;background:#122342;color:#fff;font:11px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;padding:4px 10px;border-radius:999px;pointer-events:none;white-space:nowrap}
.pc-harness-corner{position:fixed;right:12px;bottom:12px;z-index:9999;background:#C0324A;color:#fff;font:700 10px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;letter-spacing:.6px;padding:4px 8px;border-radius:4px;pointer-events:none;white-space:nowrap}
</style>
</head>
<body>
<div id="app"></div>
<pre id="harness-metrics" style="display:none"></pre>
<div class="pc-harness-badge">HARNESS · mock API · D 片配置/报表/装修布局验收（非真实后端业务截图）</div>
<div class="pc-harness-corner">HARNESS · MOCK</div>
<script type="module" src="/src/pc-settings-harness.ts"></script>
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
  await cdp.send('Page.navigate', { url })
  const started = Date.now()
  while (Date.now() - started < timeoutMs) {
    const result = await cdp.send('Runtime.evaluate', {
      expression:
        "JSON.stringify({ ready: document.documentElement.dataset.harnessReady === '1' })",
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

/** 场景：5 页 × 页签态；配置/报表类另给 1920×1080 */
const SCENARIOS = [
  { key: 'reports-orders', page: 'reports', state: 'content', shots: ['1366x900', '1920x1080'] },
  { key: 'reports-stock', page: 'reports', state: 'content', reportType: 'daily_stock', shots: ['1366x900', '1920x1080'] },
  { key: 'reports-snapshots', page: 'reports-snapshots', state: 'content', shots: ['1366x900', '1920x1080'] },
  { key: 'reports-exports', page: 'reports-exports', state: 'content', shots: ['1366x900', '1920x1080'] },
  { key: 'reports-empty', page: 'reports', state: 'empty', shots: ['1366x900'] },
  { key: 'reports-loading', page: 'reports', state: 'loading', shots: ['1366x900'] },
  { key: 'archive-batches', page: 'archive', state: 'content', shots: ['1366x900', '1920x1080'] },
  { key: 'archive-orders', page: 'archive-orders', state: 'content', fill: true, shots: ['1366x900', '1920x1080'] },
  { key: 'archive-stock', page: 'archive-stock', state: 'content', fill: true, shots: ['1366x900', '1920x1080'] },
  { key: 'archive-empty', page: 'archive', state: 'empty', shots: ['1366x900'] },
  { key: 'coupons', page: 'coupons', state: 'content', shots: ['1366x900', '1920x1080'] },
  { key: 'coupons-empty', page: 'coupons', state: 'empty', shots: ['1366x900'] },
  { key: 'coupons-loading', page: 'coupons', state: 'loading', shots: ['1366x900'] },
  { key: 'decoration-pages', page: 'decoration', state: 'content', shots: ['1366x900', '1920x1080'] },
  { key: 'decoration-banners', page: 'decoration', state: 'content', tab: 'banners', shots: ['1366x900', '1920x1080'] },
  { key: 'decoration-materials', page: 'decoration-materials', state: 'content', shots: ['1366x900', '1920x1080'] },
  { key: 'decoration-empty', page: 'decoration', state: 'empty', shots: ['1366x900'] },
  { key: 'print-settings', page: 'print-settings', state: 'content', shots: ['1366x900', '1920x1080'] },
  { key: 'print-settings-loading', page: 'print-settings', state: 'loading', shots: ['1366x900'] },
]

const VIEWPORTS = [
  { key: '1366x900', width: 1366, height: 900 },
  { key: '1920x1080', width: 1920, height: 1080 },
]

function scenarioUrl(item) {
  const query = new URLSearchParams({ page: item.page, state: item.state })
  if (item.tab) query.set('tab', item.tab)
  if (item.reportType) query.set('reportType', item.reportType)
  if (item.fill) query.set('fill', '1')
  return `${DEV_URL}/pc-settings-harness.html?${query.toString()}`
}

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
  const chromeProfile = fs.mkdtempSync('/tmp/pc-settings-chrome-')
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
    await waitForHttp(`${DEV_URL}/pc-settings-harness.html`)
    await waitForHttp(`${CDP_URL}/json/version`)
    const cdp = await connectCdp()
    const metrics = {}

    for (const item of SCENARIOS) {
      for (const viewport of VIEWPORTS) {
        if (!item.shots.includes(viewport.key)) continue
        await setViewport(cdp, viewport.width, viewport.height)
        await navigateAndWait(cdp, scenarioUrl(item))
        const key = `${item.key}-${viewport.key}`
        metrics[key] = await readMetrics(cdp)
        await screenshot(cdp, path.join(EVIDENCE, `settings-${key}.png`), viewport.width, viewport.height)
        console.log(`captured ${key}`)
      }
    }

    fs.writeFileSync(path.join(EVIDENCE, 'settings-pages-metrics.json'), JSON.stringify(metrics, null, 2))
    console.log('wrote docs/ui-refresh/D/evidence/settings-pages-metrics.json')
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
