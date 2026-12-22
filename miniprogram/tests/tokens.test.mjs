/**
 * S1 token 基础层守卫：
 * 1) 小程序 WXSS 中所有 var(--*) 引用必须在 styles/tokens.wxss 定义；
 * 2) 业务样式不得直接引用原始色阶（--color-wx-* / --color-pc-*）；
 * 3) 十六进制色只允许出现在 tokens.wxss 与登记例外的 pages/index/index.wxss；
 * 4) PC theme.css 引用必须在 admin/src/styles/tokens.css 定义，且 rgb 变量不得硬编码。
 */
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const ROOT = path.resolve(__dirname, '../..')
const MINI_ROOT = path.join(ROOT, 'miniprogram')
const MINI_TOKENS = path.join(MINI_ROOT, 'styles/tokens.wxss')
const INDEX_WXSS = 'miniprogram/pages/index/index.wxss'
const ADMIN_TOKENS = path.join(ROOT, 'admin/src/styles/tokens.css')
const ADMIN_THEME = path.join(ROOT, 'admin/src/styles/theme.css')

function walk(dir, suffix, acc = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'node_modules' || entry.name === '.git' || entry.name === 'dist') continue
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) walk(full, suffix, acc)
    else if (entry.name.endsWith(suffix)) acc.push(full)
  }
  return acc
}

function definitions(source) {
  return new Set([...source.matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((m) => m[1]))
}

function references(source) {
  return [...source.matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1])
}

test('小程序 WXSS 的 CSS 变量引用都在 tokens.wxss 定义', () => {
  const defined = definitions(fs.readFileSync(MINI_TOKENS, 'utf8'))
  const missing = []
  for (const file of walk(MINI_ROOT, '.wxss')) {
    if (file === MINI_TOKENS) continue
    const rel = path.relative(ROOT, file)
    for (const name of references(fs.readFileSync(file, 'utf8'))) {
      if (!defined.has(name)) missing.push(`${rel}: ${name}`)
    }
  }
  assert.deepEqual(missing, [], `未定义的变量引用：\n${missing.join('\n')}`)
})

test('小程序业务/基础样式不得引用原始色阶', () => {
  const rawRefs = []
  for (const file of walk(MINI_ROOT, '.wxss')) {
    if (file === MINI_TOKENS) continue
    const rel = path.relative(ROOT, file)
    for (const match of fs.readFileSync(file, 'utf8').matchAll(/var\(\s*(--color-(?:wx|pc)-[a-zA-Z0-9-]+)/g)) {
      rawRefs.push(`${rel}: ${match[1]}`)
    }
  }
  assert.deepEqual(rawRefs, [], `禁止直接引用原始色阶：\n${rawRefs.join('\n')}`)
})

test('小程序十六进制色只允许在 tokens.wxss（pages/index/index.wxss 登记例外，S2 收敛）', () => {
  const offenders = []
  for (const file of walk(MINI_ROOT, '.wxss')) {
    const rel = path.relative(ROOT, file)
    if (rel === 'miniprogram/styles/tokens.wxss' || rel === INDEX_WXSS) continue
    if (/#[0-9a-fA-F]{3,6}/.test(fs.readFileSync(file, 'utf8'))) offenders.push(rel)
  }
  assert.deepEqual(offenders, [], `十六进制色应改为语义变量：\n${offenders.join('\n')}`)
})

test('小程序 tokens.wxss 已补齐 danger / chart / workbench 变量', () => {
  const defined = definitions(fs.readFileSync(MINI_TOKENS, 'utf8'))
  const required = [
    '--color-action-danger-bg',
    '--color-bg-warning-soft',
    '--color-bg-danger-soft',
    '--color-workbench-hero-from',
    '--color-workbench-hero-to',
    '--color-workbench-hero-text',
    '--color-workbench-hero-text-muted',
    '--color-workbench-hero-border',
    '--color-workbench-progress-track',
    '--color-workbench-progress-fill',
    '--color-chart-series-1',
    '--color-chart-series-dark-5',
    '--color-chart-grid',
    '--color-chart-axis',
    '--color-chart-label',
    '--color-chart-plot-bg',
    '--color-chart-tooltip-bg',
    '--color-chart-tooltip-text',
    '--color-chart-status-completed',
    '--color-chart-status-cancelled',
    '--color-chart-status-delivering',
    '--color-chart-status-pending',
    '--color-chart-status-exception',
    '--chart-max-series',
    '--chart-min-contrast-mark',
    '--chart-min-contrast-label',
  ]
  for (const name of required) {
    assert.ok(defined.has(name), `tokens.wxss 缺少 ${name}`)
  }
})

test('PC theme.css 引用都在 admin tokens.css 定义，且 rgb 变量从 token 推导', () => {
  const defined = definitions(fs.readFileSync(ADMIN_TOKENS, 'utf8'))
  const theme = fs.readFileSync(ADMIN_THEME, 'utf8')
  const missing = [...new Set(references(theme).filter((name) => !defined.has(name)))]
  assert.deepEqual(missing, [], `theme.css 引用了未定义的 token：${missing.join(', ')}`)
  assert.ok(
    !/--el-color-primary-rgb\s*:/.test(theme),
    'theme.css 不得硬编码 --el-color-primary-rgb，应从 --color-brand-500 推导',
  )
})
