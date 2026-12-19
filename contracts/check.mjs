#!/usr/bin/env node
// 契约结构校验（B4）：不依赖第三方库，直接对 openapi.yaml 做定点断言。
//
// 校验的不是「YAML 语法对不对」，而是「前后端依赖的几条硬约定有没有被改坏」：
//   1. 基路径统一 /api/v1（B5 与路由、Nginx、Vite 三处一致）；
//   2. Error 必须带 request_id；409 字段平铺顶层；details 只放数组；
//   3. 错误码枚举含 INTERNAL，且不得出现内部占位 NOT_IMPLEMENTED。
//
// 用法：node contracts/check.mjs   （失败退出码 1）

import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'

const here = dirname(fileURLToPath(import.meta.url))
const raw = readFileSync(join(here, 'openapi.yaml'), 'utf8')

const failures = []
const check = (condition, message) => {
  if (!condition) failures.push(message)
}

// ---------- 1. 基路径 ----------
const serversMatch = raw.match(/^servers:\n((?:[ \t]+.*\n)+)/m)
check(Boolean(serversMatch), '缺少 servers 段')
if (serversMatch) {
  const urlLine = serversMatch[1].match(/-\s*url:\s*(\S+)/)
  check(Boolean(urlLine), 'servers 缺少 url')
  if (urlLine) {
    check(
      urlLine[1].endsWith('/api/v1'),
      `servers.url 必须以 /api/v1 结尾，实际 ${urlLine[1]}`,
    )
  }
}

// ---------- 2. Error 结构 ----------
const errorBlockStart = raw.indexOf('\n    Error:\n')
check(errorBlockStart >= 0, 'components.schemas 缺少 Error')
const errorBlock = (() => {
  if (errorBlockStart < 0) return ''
  const rest = raw.slice(errorBlockStart + '\n    Error:\n'.length)
  const nextSchema = rest.search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
  return nextSchema < 0 ? rest : rest.slice(0, nextSchema)
})()

if (errorBlock) {
  const requiredLine = errorBlock.match(/required:\s*\[([^\]]*)\]/)
  check(Boolean(requiredLine), 'Error 缺少 required')
  if (requiredLine) {
    const required = requiredLine[1].split(',').map((item) => item.trim())
    for (const field of ['code', 'message', 'request_id']) {
      check(required.includes(field), `Error.required 必须包含 ${field}`)
    }
  }

  check(/^ {8}request_id:/m.test(errorBlock), 'Error 必须定义 request_id 字段')

  // 409 字段必须平铺在顶层 properties 里（8 空格缩进），不能只出现在 details 内
  check(/^ {8}current_status:/m.test(errorBlock), 'Error 缺少顶层 current_status')
  check(/^ {8}allowed_actions:/m.test(errorBlock), 'Error 缺少顶层 allowed_actions')

  // details 必须是数组
  const detailsIndex = errorBlock.search(/^ {8}details:/m)
  check(detailsIndex >= 0, 'Error 缺少 details')
  if (detailsIndex >= 0) {
    const detailsBlock = errorBlock.slice(detailsIndex)
    const detailsType = detailsBlock.match(/type:\s*(\S+)/)
    check(
      detailsType && detailsType[1] === 'array',
      `Error.details 必须是 array，实际 ${detailsType ? detailsType[1] : '未声明'}`,
    )
  }

  // 错误码枚举
  const codeIndex = errorBlock.search(/^ {8}code:/m)
  check(codeIndex >= 0, 'Error 缺少 code')
  if (codeIndex >= 0) {
    const codeBlock = errorBlock.slice(codeIndex)
    const enumStart = codeBlock.indexOf('enum:')
    check(enumStart >= 0, 'Error.code 缺少 enum')
    if (enumStart >= 0) {
      const afterEnum = codeBlock.slice(enumStart)
      const codes = [...afterEnum.matchAll(/^\s*-\s*([A-Z][A-Z0-9_]*)\s*$/gm)].map(
        (m) => m[1],
      )
      check(codes.length > 0, 'Error.code 枚举为空')
      check(codes.includes('INTERNAL'), 'Error.code 枚举必须包含 INTERNAL')
      check(
        !codes.includes('NOT_IMPLEMENTED'),
        'Error.code 枚举不得包含内部占位 NOT_IMPLEMENTED',
      )
      check(new Set(codes).size === codes.length, 'Error.code 枚举存在重复项')
    }
  }
}

// ---------- 3. 全文件不得出现内部占位码 ----------
check(
  !/\bNOT_IMPLEMENTED\b/.test(raw),
  'contracts/openapi.yaml 不得出现 NOT_IMPLEMENTED（内部占位不对外）',
)

// ---------- 3b. M2 交易主链：九个错误码 + 多券字段 + 新增端点 ----------
const M2_ERROR_CODES = [
  'STOCK_INSUFFICIENT',
  'MIN_ORDER_NOT_MET',
  'COUPON_UNAVAILABLE',
  'COUPON_DUPLICATE',
  'PAYMENT_AMOUNT_MISMATCH',
  'PAYMENT_CHANNEL_DISABLED',
  'QUOTE_EXPIRED',
  'QUOTE_CHANGED',
  'CANCELLATION_NOT_ALLOWED',
]
{
  const codeIndex = errorBlock.search(/^ {8}code:/m)
  if (codeIndex >= 0) {
    const afterEnum = errorBlock.slice(codeIndex)
    const codes = [...afterEnum.matchAll(/^\s*-\s*([A-Z][A-Z0-9_]*)\s*$/gm)].map(
      (m) => m[1],
    )
    for (const code of M2_ERROR_CODES) {
      check(codes.includes(code), `Error.code 枚举缺少 M2 错误码 ${code}`)
    }
  }
}

// 多券：请求入参是数组，响应逐张返回（D-01 已拍板）
const quoteRequestBlock = (() => {
  const at = raw.indexOf('\n    QuoteRequest:\n')
  if (at < 0) return ''
  const rest = raw.slice(at + '\n    QuoteRequest:\n'.length)
  const next = rest.search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
  return next < 0 ? rest : rest.slice(0, next)
})()
check(Boolean(quoteRequestBlock), '缺少 QuoteRequest')
if (quoteRequestBlock) {
  check(
    /coupon_instance_ids:/.test(quoteRequestBlock),
    'QuoteRequest 必须用 coupon_instance_ids 数组（一单可叠加多张券）',
  )
  check(
    !/coupon_instance_id:/.test(quoteRequestBlock),
    'QuoteRequest 不得再用单券字段 coupon_instance_id',
  )
}

const M2_PATHS = [
  '/admin/orders',
  '/customers/me/coupons',
  '/coupons/{coupon_id}/claim',
  '/admin/coupons',
  '/admin/coupons/{coupon_id}/status',
]
for (const path of M2_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M2 端点 ${path}（R10 契约先行）`)
}

// ---------- 4. paths 必须以 / 开头 ----------
const pathsStart = raw.indexOf('\npaths:\n')
check(pathsStart >= 0, '缺少 paths 段')
if (pathsStart >= 0) {
  const rest = raw.slice(pathsStart + '\npaths:\n'.length)
  // paths 段到下一个顶层键（行首非空白）为止
  const end = rest.search(/\n[A-Za-z]/)
  const pathsBlock = end < 0 ? rest : rest.slice(0, end)
  const pathKeys = [...pathsBlock.matchAll(/^ {2}(\S+):\s*$/gm)]
    .map((m) => m[1])
    .filter((key) => key.startsWith('/'))
  check(pathKeys.length > 0, 'paths 为空')
  for (const key of pathKeys) {
    check(key.startsWith('/'), `path 必须与 /api/v1 基路径拼成完整地址，非法键 ${key}`)
  }
}

// ---------- 3c. M3 履约底座：五个错误码 + 缺口端点 + 结构字段 ----------
const M3_ERROR_CODES = [
  'COURIER_UNAVAILABLE',
  'TRANSFER_NOT_ALLOWED',
  'SIGN_QTY_MISMATCH',
  'SIGN_NO_RECEIVED_QTY',
  'RECOVERY_NOT_ALLOWED',
  'RECOVERY_PRODUCT_DISABLED',
  'NOTE_VERSION_VOID',
]

/** 取某个 components 子段里定义的键（4 空格缩进）。 */
const componentNames = (section) => {
  const at = raw.indexOf(`\n  ${section}:\n`)
  if (at < 0) return new Set()
  const rest = raw.slice(at + `\n  ${section}:\n`.length)
  const end = rest.search(/\n[A-Za-z]/)
  const block = end < 0 ? rest : rest.slice(0, end)
  return new Set([...block.matchAll(/^ {4}([A-Za-z0-9_]+):\s*$/gm)].map((m) => m[1]))
}

/** 取某个 schema 的属性名（8 空格缩进，只看该 schema 段内）。 */
const schemaProperties = (name) => {
  const at = raw.indexOf(`\n    ${name}:\n`)
  if (at < 0) return new Set()
  const rest = raw.slice(at + `\n    ${name}:\n`.length)
  const next = rest.search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
  const block = next < 0 ? rest : rest.slice(0, next)
  return new Set([...block.matchAll(/^ {8}([A-Za-z0-9_]+):/gm)].map((m) => m[1]))
}

{
  const codeIndex = errorBlock.search(/^ {8}code:/m)
  if (codeIndex >= 0) {
    const afterEnum = errorBlock.slice(codeIndex)
    const codes = [...afterEnum.matchAll(/^\s*-\s*([A-Z][A-Z0-9_]*)\s*$/gm)].map((m) => m[1])
    for (const code of M3_ERROR_CODES) {
      check(codes.includes(code), `Error.code 枚举缺少 M3 错误码 ${code}`)
    }
  }
}

// 15 项契约缺口的落点（R10：先改契约再写实现）
const M3_PATHS = [
  '/orders/{order_no}/delivery-note',
  '/delivery-notes/{note_no}',
  '/delivery-notes/{note_no}/reissue',
  '/print-jobs/batch',
  '/admin/print-jobs',
  '/admin/print-settings',
  '/admin/print-settings/test',
  '/admin/delivery-tasks',
  '/delivery-tasks/{task_no}/sign-preview',
  '/delivery-tasks/{task_no}/reject',
  '/admin/couriers',
  '/admin/couriers/{courier_id}/status',
  '/couriers/me/delivery-fees',
  '/admin/recovery-products',
  '/admin/recovery-products/{product_id}/status',
  '/admin/cash-collections',
  '/admin/paper-receipts',
  '/paper-receipts/{note_no}',
  '/delivery-tasks/{task_no}',
  '/couriers/me/transfer-requests',
]
for (const path of M3_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M3 端点 ${path}（R10 契约先行）`)
}

// 送货单创建语义：GET 只读之外必须有 POST 建单（缺口 #1）
check(
  /\/orders\/\{order_no\}\/delivery-note:\n(?:.*\n)*?    post:\n/.test(raw),
  '缺口 #1：/orders/{order_no}/delivery-note 必须有 POST 建单（幂等）',
)

// PrintView 缺口 #14 的四个字段必须存在
for (const field of ['copies', 'page_total', 'lines_per_page', 'outbound_no']) {
  check(
    schemaProperties('PrintView').has(field),
    `PrintView 缺少 M3 字段 ${field}（缺口 #14）`,
  )
}

// DeliveryTask 已否决 handover_note（复用订单内部备注）
check(
  !schemaProperties('DeliveryTask').has('handover_note'),
  'DeliveryTask 不得再有 handover_note（LEO 2026-12-18 已否决）',
)

// 回单聚合口径：PaperReceiptSummary 必须是按送货单聚合的字段
for (const field of ['expected_pages', 'finance_received_pages', 'returned_received_pages', 'missing']) {
  check(
    schemaProperties('PaperReceiptSummary').has(field),
    `PaperReceiptSummary 缺少聚合字段 ${field}（缺口 #11）`,
  )
}

// 409 的 allowed_actions 取值集合必须在契约里写明（前端只渲染，不推断）
check(
  /^ {8}allowed_actions:\n(?: {10}.*\n)+/m.test(errorBlock) &&
    /取值集合/.test(errorBlock.slice(errorBlock.search(/^ {8}allowed_actions:/m))),
  'Error.allowed_actions 必须写明取值集合（M3 起为闭集）',
)

// $ref 必须可解析：悬空引用会让两端代码生成/联调同时失败
{
  const sections = ['schemas', 'responses', 'parameters', 'securitySchemes']
  const available = Object.fromEntries(sections.map((name) => [name, componentNames(name)]))
  const refs = [...raw.matchAll(/\$ref: '#\/components\/(\w+)\/([A-Za-z0-9_]+)'/g)]
  check(refs.length > 0, '未发现任何 $ref')
  for (const [, section, name] of refs) {
    check(
      Boolean(available[section]) && available[section].has(name),
      `$ref 悬空：components.${section}.${name}`,
    )
  }
}

if (failures.length > 0) {
  console.error('契约校验失败：')
  for (const failure of failures) console.error(`  - ${failure}`)
  process.exit(1)
}

console.log('契约校验通过：servers=/api/v1，Error 含 request_id，409 平铺，details 为数组，错误码含 INTERNAL 且无 NOT_IMPLEMENTED；M2 九个错误码、多券字段与新增端点齐全；M3 五个新错误码、缺口端点与 M3-14 配送端端点、PrintView 四字段与回单聚合口径齐全，$ref 无悬空')
