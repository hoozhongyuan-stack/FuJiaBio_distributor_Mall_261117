#!/usr/bin/env node
/**
 * A 片（PC 后台外壳 + 菜单 + 面包屑 + 轻页头）证据采集：
 * 临时在 admin 下生成入口，用真实 Vue 组件 + Element Plus + tokens.css/theme.css 渲染，
 * 仅以 mock fetch 提供接口数据（无后端）；通过 Chrome DevTools Protocol 以真实视口
 * （1366×900 / 1920×1080）量取 computedStyle 并截图；截图均带 HARNESS · MOCK 角标。
 *
 * 用法：node docs/ui-refresh/A/capture-shell-harness.mjs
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

const DEV_PORT = 5197
const CDP_PORT = 9333
const DEV_URL = `http://127.0.0.1:${DEV_PORT}`
const CDP_URL = `http://127.0.0.1:${CDP_PORT}`

const HARNESS_HTML = path.join(ADMIN, 'pc-shell-harness.html')
const HARNESS_TS = path.join(ADMIN, 'src/pc-shell-harness.ts')
const HARNESS_TS_SOURCE = fs.readFileSync(path.join(__dirname, 'shell-harness-app.ts'), 'utf8')

const HARNESS_HTML_SOURCE = `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>HARNESS · admin A 片外壳</title>
<style>
.pc-harness-badge{position:fixed;left:50%;bottom:12px;transform:translateX(-50%);z-index:9999;background:#122342;color:#fff;font:11px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;padding:4px 10px;border-radius:999px;pointer-events:none;white-space:nowrap}
.pc-harness-corner{position:fixed;right:12px;bottom:12px;z-index:9999;background:#C0324A;color:#fff;font:700 10px/1.4 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;letter-spacing:.6px;padding:4px 8px;border-radius:4px;pointer-events:none;white-space:nowrap}
</style>
</head>
<body>
<div id="app"></div>
<pre id="harness-metrics" style="display:none"></pre>
<div class="pc-harness-badge">HARNESS · mock API · A 片外壳验收（非真实后端业务截图）</div>
<div class="pc-harness-corner">HARNESS · MOCK</div>
<script type="module" src="/src/pc-shell-harness.ts"></script>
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

async function navigateAndWait(cdp, url, timeoutMs = 20000) {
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

const PAGES = [
  { key: 'dashboard', page: 'dashboard', shots: true },
  { key: 'orders', page: 'order-list', shots: true },
  { key: 'decoration', page: 'decoration', shots: true },
  { key: 'decoration-materials', page: 'decoration-materials', shots: true },
  { key: 'settlement', page: 'settlement', shots: true },
]

const VIEWPORTS = [
  { key: '1366x900', width: 1366, height: 900 },
  { key: '1920x1080', width: 1920, height: 1080 },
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
  const chromeProfile = fs.mkdtempSync('/tmp/pc-shell-chrome-')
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
    await waitForHttp(`${DEV_URL}/pc-shell-harness.html`)
    await waitForHttp(`${CDP_URL}/json/version`)
    const cdp = await connectCdp()
    const metrics = {}

    for (const viewport of VIEWPORTS) {
      await setViewport(cdp, viewport.width, viewport.height)
      for (const item of PAGES) {
        const url = `${DEV_URL}/pc-shell-harness.html?page=${encodeURIComponent(item.page)}&state=content`
        await navigateAndWait(cdp, url)
        const key = `${item.key}-${viewport.key}`
        metrics[key] = await readMetrics(cdp)
        if (item.shots && (viewport.key === '1366x900' || viewport.key === '1920x1080')) {
          await screenshot(
            cdp,
            path.join(EVIDENCE, `shell-${key}.png`),
            viewport.width,
            viewport.height,
          )
        }
        console.log(`captured ${key}`)
      }
    }

    // 14 模块 / 46 页签逐一点击可达性 + 路由/高亮/面包屑/页面内容自检（真实 1366×900 视口）
    await setViewport(cdp, 1366, 900)
    await navigateAndWait(cdp, `${DEV_URL}/pc-shell-harness.html?autotest=1`, 90000)
    const navCheck = await readMetrics(cdp)
    fs.writeFileSync(
      path.join(EVIDENCE, 'shell-nav-check.json'),
      JSON.stringify(navCheck, null, 2),
    )
    console.log(`autotest allOk=${navCheck.allOk} modules=${navCheck.moduleCount} tabs=${navCheck.tabCount}`)

    fs.writeFileSync(path.join(EVIDENCE, 'shell-metrics.json'), JSON.stringify(metrics, null, 2))
    console.log('wrote docs/ui-refresh/A/evidence/shell-metrics.json')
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
