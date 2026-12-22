#!/usr/bin/env node
/**
 * 构建并截取小程序 harness（Chrome headless），同时导出每页 computedStyle 指标。
 *
 * 截图固定加 --force-prefers-reduced-motion：骨架静止在 opacity 1，避免呼吸动画相位
 * 导致 PNG 不可复现；指标 dump-dom 不加该参数，保留 animationName / duration 量取。
 *
 * 用法：
 *   node docs/ui-refresh/tools/capture-mini-harness.mjs
 * 前置：本机有 Chrome（默认 /opt/google/chrome/chrome，可用 CHROME_BIN 覆盖）。
 */

import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const EVIDENCE = path.join(ROOT, 'docs/ui-refresh/S2/evidence')
const CHROME = process.env.CHROME_BIN || '/opt/google/chrome/chrome'

const PAGES = [
  { name: 'mini-s2-index', size: '1240,940' },
  { name: 'mini-s2-cart', size: '1240,940' },
  { name: 'mini-s2-checkout', size: '1240,1180' },
  { name: 'mini-s2-result', size: '1240,940' },
  { name: 'mini-s2-order-list', size: '1240,1180' },
  { name: 'mini-foundation-harness', size: '1240,1180' },
  { name: 'mini-s2-compare-index', size: '820,900' },
  { name: 'mini-s2-compare-cart', size: '820,900' },
  { name: 'mini-s2-compare-order-list', size: '820,900' },
]

function run(args) {
  const result = spawnSync(CHROME, args, { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 })
  if (result.status !== 0) {
    throw new Error(`chrome failed (${result.status}): ${result.stderr}`)
  }
  return result.stdout
}

const build = spawnSync(process.execPath, [path.join(__dirname, 'build-mini-harness.mjs')], {
  encoding: 'utf8',
})
if (build.status !== 0) throw new Error(build.stderr)
process.stdout.write(build.stdout)

const metrics = {}
for (const page of PAGES) {
  const file = path.join(EVIDENCE, `${page.name}.html`)
  const png = path.join(EVIDENCE, `${page.name}.png`)
  run([
    '--headless=new',
    '--no-sandbox',
    '--disable-gpu',
    '--hide-scrollbars',
    '--force-prefers-reduced-motion',
    `--window-size=${page.size}`,
    `--screenshot=${png}`,
    `file://${file}`,
  ])
  const dom = run(['--headless=new', '--no-sandbox', '--disable-gpu', '--dump-dom', `file://${file}`])
  const match = dom.match(/<pre id="harness-metrics"[^>]*>([\s\S]*?)<\/pre>/)
  if (!match) throw new Error(`${page.name}: missing #harness-metrics`)
  const decoded = match[1]
    .replace(/&quot;/g, '"')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&')
  metrics[page.name] = JSON.parse(decoded)
  console.log(`captured ${page.name}.png + metrics`)
}

fs.writeFileSync(path.join(EVIDENCE, 'mini-s2-metrics.json'), JSON.stringify(metrics, null, 2))
console.log('wrote docs/ui-refresh/S2/evidence/mini-s2-metrics.json')
