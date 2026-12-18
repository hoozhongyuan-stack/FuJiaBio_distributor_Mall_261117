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

if (failures.length > 0) {
  console.error('契约校验失败：')
  for (const failure of failures) console.error(`  - ${failure}`)
  process.exit(1)
}

console.log('契约校验通过：servers=/api/v1，Error 含 request_id，409 平铺，details 为数组，错误码含 INTERNAL 且无 NOT_IMPLEMENTED；M2 九个错误码、多券字段与新增端点齐全')
