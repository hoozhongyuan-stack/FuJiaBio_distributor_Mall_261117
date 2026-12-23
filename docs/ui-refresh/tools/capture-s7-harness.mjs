#!/usr/bin/env node
/**
 * 构建并截取 S7「我的提成」harness（Chrome headless），导出 computedStyle 指标。
 *
 * 截图固定加 --force-prefers-reduced-motion：骨架静止在 opacity 1，避免呼吸动画相位
 * 导致 PNG 不可复现；指标 dump-dom 不加该参数，保留 animationName。
 *
 * 用法：
 *   node docs/ui-refresh/tools/capture-s7-harness.mjs
 * 前置：本机有 Chrome（默认 /opt/google/chrome/chrome，可用 CHROME_BIN 覆盖）。
 */

import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../../..')
const EVIDENCE = path.join(ROOT, 'docs/ui-refresh/S7/evidence')
const CHROME = process.env.CHROME_BIN || '/opt/google/chrome/chrome'

function run(args) {
  const result = spawnSync(CHROME, args, { encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 })
  if (result.status !== 0) {
    throw new Error(`chrome failed (${result.status}): ${result.stderr}`)
  }
  return result.stdout
}

const build = spawnSync(process.execPath, [path.join(__dirname, 'build-s7-harness.mjs')], {
  encoding: 'utf8',
})
if (build.status !== 0) throw new Error(build.stderr)
process.stdout.write(build.stdout)

const file = path.join(EVIDENCE, 'mini-s7-commission.html')
const png = path.join(EVIDENCE, 'mini-s7-commission.png')
run([
  '--headless=new',
  '--no-sandbox',
  '--disable-gpu',
  '--hide-scrollbars',
  '--force-prefers-reduced-motion',
  '--window-size=1620,1320',
  `--screenshot=${png}`,
  `file://${file}`,
])
const dom = run(['--headless=new', '--no-sandbox', '--disable-gpu', '--dump-dom', `file://${file}`])
const match = dom.match(/<pre id="harness-metrics"[^>]*>([\s\S]*?)<\/pre>/)
if (!match) throw new Error('missing #harness-metrics')
const decoded = match[1]
  .replace(/&quot;/g, '"')
  .replace(/&lt;/g, '<')
  .replace(/&gt;/g, '>')
  .replace(/&amp;/g, '&')
const metrics = JSON.parse(decoded)
fs.writeFileSync(path.join(EVIDENCE, 'mini-s7-metrics.json'), JSON.stringify(metrics, null, 2))
console.log('captured docs/ui-refresh/S7/evidence/mini-s7-commission.png + mini-s7-metrics.json')
