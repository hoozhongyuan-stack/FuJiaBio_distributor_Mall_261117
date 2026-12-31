#!/usr/bin/env node
// 契约结构校验（B4）：使用标准 YAML 解析库 yaml（contracts/package.json devDependency）
// 解析 openapi.yaml 后做定点断言。
//
// 校验的不是「YAML 语法对不对」，而是「前后端依赖的几条硬约定有没有被改坏」：
//   1. 基路径统一 /api/v1（B5 与路由、Nginx、Vite 三处一致）；
//   2. Error 必须带 request_id；409 字段平铺顶层；details 只放数组；
//   3. 错误码枚举含 INTERNAL，且不得出现内部占位 NOT_IMPLEMENTED。
// YAML 解析严格收口：禁止 anchor/tag/Alias（含别名映射键）与重复键，避免词法绕过伪造 200 $ref。
// 边界：contracts/openapi.yaml 一律使用标准 yaml 库解析；yaml-mini.mjs 仅服务
// scripts/monitoring/verify_alert_rules.mjs 的告警规则解析，不得作为契约解析入口。
//
// 用法：node contracts/check.mjs   （失败退出码 1）

import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join, resolve } from 'node:path'
import { parseDocument, isAlias, isMap, isScalar, isSeq } from 'yaml'

// 拒绝文档级 %YAML / %TAG 指令（标准解析器默认 directives 里 `yaml.explicit=false`，
// `tags` 仅含默认 `!!` 前缀；任何显式 %YAML 或额外/改写 %TAG 都失败）。
function assertNoYamlDirectives(document, raw) {
  const directives = document?.directives
  const problems = []
  const rawDirective = String(raw ?? '').match(/^%(YAML|TAG)\b[^\n]*$/m)
  if (rawDirective) {
    problems.push(rawDirective[0].trim())
  }
  const yamlDirective = directives?.yaml
  if (
    yamlDirective &&
    (yamlDirective.explicit === true ||
      (yamlDirective.version !== undefined && String(yamlDirective.version) !== '1.2'))
  ) {
    const detail = `%YAML ${String(yamlDirective.version ?? '')}`
    if (!problems.includes(detail)) problems.push(detail)
  }
  for (const [handle, prefix] of Object.entries(directives?.tags ?? {})) {
    if (handle !== '!!' || prefix !== 'tag:yaml.org,2002:') {
      const detail = `%TAG ${handle} ${String(prefix)}`
      if (!problems.some((item) => item.startsWith(`%TAG ${handle}`))) problems.push(detail)
    }
  }
  if (problems.length > 0) {
    throw new Error(`禁止 YAML 文档指令（%YAML/%TAG）：${problems.join(', ')}`)
  }
}

// 遍历标准 YAML 解析 AST：任何节点带 anchor/tag，或出现 Alias（含作为映射键）都拒绝；
// 同时约束映射键必须是普通字符串标量，显式拒绝 `<<` 合并键。
function assertNoYamlExtensions(document) {
  const problems = []
  const seen = new Set()
  const walk = (node, path) => {
    if (!node || typeof node !== 'object' || seen.has(node)) return
    seen.add(node)
    if (isAlias(node)) {
      problems.push(`Alias（别名）${path} -> *${String(node.source ?? '')}`)
      return
    }
    if (node.anchor !== undefined && node.anchor !== null && node.anchor !== '') {
      problems.push(`anchor(&) ${path}: ${String(node.anchor)}`)
    }
    if (node.tag !== undefined && node.tag !== null && node.tag !== '') {
      problems.push(`tag(!) ${path}: ${String(node.tag)}`)
    }
    if (isMap(node)) {
      for (const pair of node.items) {
        const keyNode = pair && pair.key
        const keyValue = keyNode && isScalar(keyNode) ? keyNode.value : undefined
        const keySource = keyNode?.source === undefined ? '' : String(keyNode.source)
        const keyIsMerge =
          keyValue === '<<' ||
          keySource === '<<' ||
          (typeof keyValue === 'symbol' && String(keyValue).includes('<<'))
        if (keyIsMerge) {
          problems.push(`禁止 YAML 合并键 << ${path}.key`)
        }
        const keyIsStringScalar =
          Boolean(keyNode) && isScalar(keyNode) && typeof keyValue === 'string'
        if (!keyIsStringScalar) {
          const keyDesc = keyNode
            ? `${keyNode?.constructor?.name ?? typeof keyNode} value=${String(keyValue)} source=${JSON.stringify(keySource)}`
            : 'missing'
          problems.push(`非字符串映射键 ${path}.key（${keyDesc}）`)
        } else if (keyNode.tag && keyNode.tag !== 'tag:yaml.org,2002:str') {
          problems.push(`映射键带非 str 标签 ${path}.key: ${String(keyNode.tag)}`)
        }
        let keyLabel = '?'
        if (keyNode && isScalar(keyNode)) keyLabel = String(keyValue)
        else if (keyNode && isAlias(keyNode)) keyLabel = `*${String(keyNode.source ?? '')}`
        walk(keyNode, `${path}.key(${keyLabel})`)
        walk(pair && pair.value, `${path}[${JSON.stringify(keyLabel)}]`)
      }
      return
    }
    if (isSeq(node)) {
      node.items.forEach((item, index) => walk(item, `${path}[${index}]`))
    }
  }
  walk(document?.contents, '$')
  if (problems.length > 0) {
    throw new Error(`不支持的 YAML 扩展特性（anchor/tag/Alias/非字符串或 << 键）：${problems.join('; ')}`)
  }
}

export function validateContract(raw) {
  // BOM 开头先归一化，避免绕过 `%YAML/%TAG` 行首匹配 / servers 段匹配。
  raw = String(raw ?? '').replace(/^\uFEFF/, '')
  const failures = []
  const check = (condition, message) => {
    if (!condition) failures.push(message)
  }

let doc = null
try {
  const document = parseDocument(raw, { uniqueKeys: true, version: '1.2', schema: 'core' })
  const problems = []
  try {
    assertNoYamlDirectives(document, raw)
  } catch (err) {
    problems.push(err.message)
  }
  try {
    assertNoYamlExtensions(document)
  } catch (err) {
    problems.push(err.message)
  }
  if (document.errors.length > 0) {
    const messages = document.errors.map((err) => String(err.message).split('\n')[0].trim())
    const duplicate = messages.some((message) =>
      /Map keys must be unique|Duplicated mapping key/i.test(message),
    )
    problems.push(
      duplicate
        ? `映射存在重复键（Map keys must be unique）：${messages.join('; ')}`
        : messages.join('; '),
    )
  }
  if (problems.length > 0) {
    throw new Error(problems.join('；'))
  }
  doc = document.toJS()
} catch (err) {
  failures.push(`openapi.yaml 无法按标准 YAML 解析：${err.message}`)
}

// ---------- 1.0 OpenAPI 200 响应结构键收口 ----------
// 200 Response 只允许 description/content/headers + x-*；
// headers 只允许标准标量头（禁止自定义/收件信息头，schema 只允许标量关键字，example 必须标量且匹配 type）；
// 200 Media Type 只允许 schema + x-*；
// 配送员受审端点强制显式 security: [{ miniBearer: [] }]（禁止隐式继承全局），
// 200 必须自有且 content 精确等于 ['application/json']；
// responses/content/media 非普通对象一律 check(false)（不得 continue 跳过）。
{
  const isPlainObject = (value) =>
    value !== null && typeof value === 'object' && !Array.isArray(value)
  const HTTP_METHODS = new Set(['get', 'post', 'put', 'patch', 'delete', 'head', 'options', 'trace'])
  const DELIVERY_MINI_BEARER_ENDPOINTS = new Set([
    'GET /delivery-tasks/{task_no}',
    'GET /delivery-tasks/{task_no}/pool-detail',
    'GET /delivery-tasks',
    'POST /delivery-tasks/{task_no}/grab',
    'GET /couriers/me/transfer-requests',
    'POST /delivery-tasks/{task_no}/sign-preview',
    'POST /delivery-tasks/{task_no}/reject',
    'GET /couriers/me/delivery-fees',
    'GET /couriers/me/cash-collections',
    'POST /delivery-notes/{note_no}/print-jobs',
    'POST /print-jobs/{job_id}/confirm',
    'POST /print-jobs/{job_id}/fail',
    'POST /transfer-requests/{request_id}/accept',
    'POST /transfer-requests/{request_id}/reject',
    'POST /delivery-tasks/{task_no}/start',
    'POST /delivery-tasks/{task_no}/sign',
  ])
  const allowedResponseKeys = new Set(['description', 'content', 'headers'])
  const allowedMediaKeys = new Set(['schema'])
  const standardHeaderNames = new Set([
    'Cache-Control',
    'ETag',
    'Retry-After',
    'Location',
    'Content-Disposition',
    'Content-Length',
    'Content-Encoding',
    'Vary',
    'Date',
  ])
  const allowedHeaderKeys = new Set(['schema', 'description'])
  const allowedHeaderSchemaKeys = new Set(['type', 'format', 'enum', 'description', 'example'])
  const scalarHeaderTypes = new Set(['string', 'integer', 'number', 'boolean'])
  const isExplicitMiniBearerSecurity = (security) =>
    Array.isArray(security) &&
    security.length === 1 &&
    isPlainObject(security[0]) &&
    Object.keys(security[0]).length === 1 &&
    Array.isArray(security[0].miniBearer) &&
    security[0].miniBearer.length === 0
  const headerExampleMatchesType = (example, type) => {
    const types = typeof type === 'string' ? [type] : Array.isArray(type) ? type : []
    if (typeof example === 'string') return types.includes('string')
    if (typeof example === 'boolean') return types.includes('boolean')
    if (typeof example === 'number') {
      if (Number.isInteger(example) && types.includes('integer')) return true
      return types.includes('number')
    }
    return false
  }
  const validateHeaders = (headers, context) => {
    check(isPlainObject(headers), `${context} 200 headers 必须是普通对象`)
    if (!isPlainObject(headers)) return
    for (const [name, header] of Object.entries(headers)) {
      check(
        standardHeaderNames.has(name),
        `${context} 200 headers 仅允许标准标量头，禁止自定义/收件信息头，发现 ${name}`,
      )
      check(isPlainObject(header), `${context} 200 header ${name} 必须是普通对象`)
      if (!isPlainObject(header)) continue
      for (const key of Object.keys(header)) {
        check(
          allowedHeaderKeys.has(key) || key.startsWith('x-'),
          `${context} 200 header ${name} 仅允许 schema/description/x-*，发现 ${key}`,
        )
      }
      if (header.schema === undefined) {
        check(false, `${context} 200 header ${name} 缺少 schema`)
        continue
      }
      check(isPlainObject(header.schema), `${context} 200 header ${name} schema 必须是普通对象`)
      if (!isPlainObject(header.schema)) continue
      for (const key of Object.keys(header.schema)) {
        check(
          allowedHeaderSchemaKeys.has(key),
          `${context} 200 header ${name} schema 仅允许标量关键字 type/format/enum/description/example，发现 ${key}`,
        )
      }
      const type = header.schema.type
      const isScalarType =
        typeof type === 'string'
          ? scalarHeaderTypes.has(type)
          : Array.isArray(type) &&
            type.length > 0 &&
            type.every((item) => scalarHeaderTypes.has(item))
      check(
        isScalarType,
        `${context} 200 header ${name} 只允许标准标量类型（string/integer/number/boolean）`,
      )
      if (header.schema.example !== undefined) {
        check(
          headerExampleMatchesType(header.schema.example, type),
          `${context} 200 header ${name} schema.example 必须是标量且与 type 匹配（禁止对象/数组夹带）`,
        )
      }
    }
  }
  for (const [path, pathItem] of Object.entries(doc?.paths ?? {})) {
    if (!isPlainObject(pathItem)) continue
    for (const [method, operation] of Object.entries(pathItem)) {
      if (!HTTP_METHODS.has(method)) continue
      const context = `${method.toUpperCase()} ${path}`
      if (!isPlainObject(operation)) {
        check(false, `${context} operation 必须是普通对象`)
        continue
      }
      const isDeliveryEndpoint = DELIVERY_MINI_BEARER_ENDPOINTS.has(context)
      const isDeliveryPath =
        /^\/(?:delivery-tasks|couriers\/me|delivery-notes|print-jobs|transfer-requests)(?:\/|$)/.test(
          path,
        )
      const effectiveSecurity = operation.security === undefined ? doc?.security : operation.security
      const effectiveHasMiniBearer =
        Array.isArray(effectiveSecurity) &&
        effectiveSecurity.some(
          (requirement) =>
            isPlainObject(requirement) &&
            Object.prototype.hasOwnProperty.call(requirement, 'miniBearer'),
        )
      if (isDeliveryEndpoint) {
        check(
          operation.security !== undefined,
          `${context} 必须显式声明 security: [{ miniBearer: [] }]（禁止隐式继承全局）`,
        )
        check(
          isExplicitMiniBearerSecurity(operation.security),
          `${context} 必须显式声明 security: [{ miniBearer: [] }]，实际 ${JSON.stringify(operation.security)}`,
        )
      }
      const responses = operation.responses
      check(isPlainObject(responses), `${context} responses 必须是普通对象`)
      if (!isPlainObject(responses)) {
        if (isDeliveryEndpoint) {
          check(false, `${context} 必须声明自有 200 响应`)
        }
        continue
      }
      const hasOwn200 = Object.prototype.hasOwnProperty.call(responses, '200')
      if (isDeliveryEndpoint) {
        check(hasOwn200, `${context} 必须声明自有 200 响应`)
      }
      if (!hasOwn200) continue
      const response = responses['200']
      check(isPlainObject(response), `${context} 200 Response 必须是普通对象`)
      if (!isPlainObject(response)) continue
      for (const key of Object.keys(response)) {
        check(
          allowedResponseKeys.has(key) || key.startsWith('x-'),
          `OpenAPI 200 Response 仅允许 description/content/headers/x-*（${context}），发现 ${key}`,
        )
      }
      // 200 Response 的 headers 全文件统一校验（P-DEL-1）：不限受审端点，
      // 匿名端点（如 /agreements/{code}）的 Cache-Control/ETag 同样必须遵守标准头白名单与 schema/example 口径。
      if (response.headers !== undefined) {
        validateHeaders(response.headers, context)
      }
      const mustBeJsonOnly = isDeliveryEndpoint || (isDeliveryPath && effectiveHasMiniBearer)
      if (mustBeJsonOnly || response.content !== undefined) {
        check(
          isPlainObject(response.content),
          `${context} 200 content 必须是普通对象${mustBeJsonOnly ? "且精确等于 ['application/json']" : ''}`,
        )
        if (isPlainObject(response.content)) {
          const mediaTypes = Object.keys(response.content)
          if (mustBeJsonOnly) {
            check(
              mediaTypes.length === 1 && mediaTypes[0] === 'application/json',
              `${context} 200 content 必须精确等于 ['application/json']，不允许额外 media，实际 ${JSON.stringify(mediaTypes)}`,
            )
          }
          for (const [mediaType, media] of Object.entries(response.content)) {
            check(isPlainObject(media), `${context} 200 Media Type ${mediaType} 必须是普通对象`)
            if (!isPlainObject(media)) continue
            for (const key of Object.keys(media)) {
              check(
                allowedMediaKeys.has(key) || key.startsWith('x-'),
                `OpenAPI 200 Media Type 仅允许 schema/x-*（${context} ${mediaType}），发现 ${key}`,
              )
            }
          }
        }
      }
    }
  }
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

/** 取某个 schema 的属性名（来自解析后的 YAML 结构，不依赖缩进/换行写法）。 */
const schemaProperties = (name) => {
  const props = doc?.components?.schemas?.[name]?.properties
  return new Set(props && typeof props === 'object' ? Object.keys(props) : [])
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
for (const field of ['expected_pages', 'finance_received_pages', 'returned_received_pages', 'missing', 'receipt_ids']) {
  check(
    schemaProperties('PaperReceiptSummary').has(field),
    `PaperReceiptSummary 缺少聚合字段 ${field}（缺口 #11 / P1-1）`,
  )
}
// P2：receipt_ids 必须是整数数组（待核对回单行 id），不能只是「存在」
const receiptIdsSchema = doc?.components?.schemas?.PaperReceiptSummary?.properties?.receipt_ids
check(
  receiptIdsSchema?.type === 'array' && receiptIdsSchema.items?.type === 'integer',
  'PaperReceiptSummary.receipt_ids 必须是 integer 数组（待核对回单行 id，P1-1）',
)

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

// ---------- 3d. M4 逆向与账务：22 个错误码 + 83 条路径 + 关键字段 ----------
const M4_ERROR_CODES = [
  'AFTER_SALE_QTY_EXCEEDS',
  'AFTER_SALE_AMOUNT_EXCEEDS',
  'AFTER_SALE_WINDOW_EXPIRED',
  'REFUND_AMOUNT_EXCEEDS',
  'SUPPLIER_DISABLED',
  'PURCHASE_OVER_RECEIPT',
  'PURCHASE_RETURN_QTY_EXCEEDED',
  'PURCHASE_CANCEL_NOT_ALLOWED',
  'RECEIPT_ALREADY_CONFIRMED',
  'STOCK_COUNT_BOOK_CHANGED',
  'STOCK_COUNT_DISPOSITION_REQUIRED',
  'TRANSFER_SAME_WAREHOUSE',
  'TRANSFER_QTY_EXCEEDED',
  'TRANSFER_VARIANCE_ALREADY_CLOSED',
  'OUTBOUND_LOSS_REASON_REQUIRED',
  'INVOICE_QUOTA_EXCEEDED',
  'INVOICE_TITLE_INVALID',
  'INVOICE_ALREADY_ISSUED',
  'INVOICE_RED_FLUSH_EXCEEDED',
  'INVOICE_ATTACHMENT_REQUIRED',
  'SETTLEMENT_PERIOD_OVERLAP',
  'RECON_AMOUNT_MISMATCH',
]
{
  const codeIndex = errorBlock.search(/^ {8}code:/m)
  if (codeIndex >= 0) {
    const afterEnum = errorBlock.slice(codeIndex)
    const codes = [...afterEnum.matchAll(/^\s*-\s*([A-Z][A-Z0-9_]*)\s*$/gm)].map((m) => m[1])
    for (const code of M4_ERROR_CODES) {
      check(codes.includes(code), `Error.code 枚举缺少 M4 错误码 ${code}`)
    }
  }
}

const M4_PATHS = [
  '/orders/{order_no}/after-sales',
  '/customers/me/after-sales',
  '/after-sales/{after_sale_no}',
  '/after-sales/{after_sale_no}/withdraw',
  '/admin/after-sales',
  '/after-sales/{after_sale_no}/review',
  '/after-sales/{after_sale_no}/receive',
  '/after-sales/{after_sale_no}/refund',
  '/refunds/{refund_no}',
  '/refunds/{refund_no}/confirm',
  '/refunds/{refund_no}/query',
  '/refunds/{refund_no}/retry',
  '/admin/refunds',
  '/callbacks/wechatpay/refund',
  '/files/{file_id}',
  '/admin/payment-notifications',
  '/customers/me/invoice-titles',
  '/customers/me/invoice-titles/{title_id}',
  '/orders/{order_no}/invoice-applications',
  '/customers/me/invoice-applications',
  '/invoice-applications/{application_no}',
  '/admin/invoice-applications',
  '/admin/invoice-applications/{application_no}/review',
  '/invoice-applications/{application_no}/issue',
  '/invoices/{invoice_no}',
  '/invoices/{invoice_no}/red-flush',
  '/admin/invoices',
  '/admin/commission/items',
  '/admin/commission/settlements',
  '/admin/commission/settlements/{settlement_no}',
  '/admin/commission/settlements/{settlement_no}/confirm',
  '/admin/commission/settlements/{settlement_no}/pay',
  '/admin/commission/settlements/{settlement_no}/void',
  '/admin/delivery-fee/items',
  '/admin/delivery-fee/settlements',
  '/admin/delivery-fee/settlements/{settlement_no}',
  '/admin/delivery-fee/settlements/{settlement_no}/confirm',
  '/admin/delivery-fee/settlements/{settlement_no}/pay',
  '/admin/delivery-fee/settlements/{settlement_no}/void',
  '/admin/reconciliations/customers',
  '/admin/reconciliations/couriers',
  '/admin/reconciliations/suppliers',
  '/admin/supplier-settlements',
  '/admin/supplier-settlements/{settlement_id}/confirm',
  '/admin/suppliers',
  '/admin/suppliers/{supplier_id}',
  '/admin/suppliers/{supplier_id}/status',
  '/admin/suppliers/{supplier_id}/ledger',
  '/admin/purchase-orders',
  '/admin/purchase-orders/{po_no}',
  '/admin/purchase-orders/{po_no}/submit',
  '/admin/purchase-orders/{po_no}/close',
  '/admin/purchase-orders/{po_no}/cancel',
  '/admin/purchase-receipts',
  '/admin/purchase-receipts/{receipt_no}',
  '/admin/purchase-receipts/{receipt_no}/confirm',
  '/admin/purchase-returns',
  '/admin/purchase-returns/{return_no}',
  '/admin/purchase-returns/{return_no}/confirm',
  '/admin/supplier-payments',
  '/admin/supplier-payments/{payment_no}/confirm',
  '/admin/stock-counts',
  '/admin/stock-counts/{count_no}',
  '/admin/stock-counts/{count_no}/start',
  '/admin/stock-counts/{count_no}/count',
  '/admin/stock-counts/{count_no}/confirm',
  '/admin/stock-shortage-tickets',
  '/admin/stock-shortage-tickets/{ticket_id}/action',
  '/admin/transfers',
  '/admin/transfers/{transfer_no}',
  '/admin/transfers/{transfer_no}/confirm-out',
  '/admin/transfers/{transfer_no}/receive',
  '/admin/transfers/{transfer_no}/variances',
  '/admin/transfers/in-transit',
  '/admin/stock-outbounds',
  '/admin/stock-outbounds/{outbound_no}',
  '/admin/stock-outbounds/{outbound_no}/confirm',
  '/admin/loss-summary',
  '/admin/commission/settlements/export',
  '/admin/delivery-fee/settlements/export',
]
for (const path of M4_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M4 端点 ${path}（R10 契约先行）`)
}

const M4_REQUIRED_FIELDS = {
  AfterSale: ['initiated_channel', 'is_complaint', 'received_mismatch', 'invoice_check_required', 'closed_at'],
  AfterSaleItem: ['commission_reversal_cent', 'restock_unit_cost', 'restock_value'],
  Refund: ['attempt_no', 'previous_refund_id', 'refund_person', 'payee', 'voucher_file_id', 'confirmed_at'],
  RefundNotification: ['notification_key', 'out_refund_no', 'result'],
  InvoiceApplication: ['amount_requested_cent', 'available_cent', 'status'],
  Invoice: ['red_flushed_cent', 'status', 'file_id'],
  CommissionSettlement: ['accrual_cent', 'reversal_cent', 'paid_cent', 'closing_unpaid_cent'],
  DeliveryFeeSettlement: ['accrual_cent', 'reversal_cent', 'paid_cent', 'closing_unpaid_cent'],
  PurchaseOrder: ['status', 'received_base', 'closed_base', 'open_base'],
  PurchaseReturn: ['price_diff_cent', 'total_cost_value', 'reason'],
  StockCount: ['scope', 'status', 'items'],
  StockShortageTicket: ['shortage_qty', 'status', 'result'],
  Transfer: ['status', 'in_transit_base', 'items'],
  StockOutbound: ['kind', 'status', 'reason'],
  SupplierSettlement: ['opening_balance_cent', 'closing_balance_cent', 'status'],
  ReconciliationCustomer: ['net_paid_cent'],
  ReconciliationCourier: ['outstanding_cent'],
  ReconciliationSupplier: ['balance_cent'],
}
for (const [name, fields] of Object.entries(M4_REQUIRED_FIELDS)) {
  for (const field of fields) {
    check(
      schemaProperties(name).has(field),
      `契约 schema ${name} 缺少 M4 字段 ${field}`,
    )
  }
}

// N2：通用 required ⊆ properties（遍历整份解析后的 YAML，不依赖格式/字面量）
// 支持 required 与 allOf/anyOf/oneOf 同级：合并直接 properties、组合子 schema 与 $ref 目标。
{
  const violations = []
  const collectSchemaProperties = (schema, seen = new Set()) => {
    const props = new Set()
    if (schema?.properties && typeof schema.properties === 'object') {
      for (const key of Object.keys(schema.properties)) props.add(key)
    }
    // 顶层 $ref 可与 required 直接同级：解析目标 schema 的属性集后再校验。
    if (typeof schema?.$ref === 'string') {
      const m = schema.$ref.match(/^#\/components\/schemas\/([A-Za-z0-9_]+)$/)
      const target = m ? doc?.components?.schemas?.[m[1]] : null
      if (m && target && !seen.has(m[1])) {
        seen.add(m[1])
        for (const key of collectSchemaProperties(target, seen)) props.add(key)
      }
    }
    const merge = (items) => {
      if (!Array.isArray(items)) return
      for (const item of items) {
        if (!item || typeof item !== 'object') continue
        if (typeof item.$ref === 'string') {
          const m = item.$ref.match(/^#\/components\/schemas\/([A-Za-z0-9_]+)$/)
          const target = m ? doc?.components?.schemas?.[m[1]] : null
          if (m && target && !seen.has(m[1])) {
            seen.add(m[1])
            for (const key of collectSchemaProperties(target, seen)) props.add(key)
          }
        } else {
          for (const key of collectSchemaProperties(item, seen)) props.add(key)
        }
      }
    }
    merge(schema?.allOf)
    merge(schema?.anyOf)
    merge(schema?.oneOf)
    return props
  }
  const walk = (node, path) => {
    if (Array.isArray(node)) {
      node.forEach((item, index) => walk(item, `${path}[${index}]`))
      return
    }
    if (!node || typeof node !== 'object') return
    if (Array.isArray(node.required)) {
      const hasProperties = node.properties && typeof node.properties === 'object'
      const hasComposition =
        typeof node.$ref === 'string' ||
        ['allOf', 'anyOf', 'oneOf'].some((key) => Array.isArray(node[key]))
      if (hasProperties || hasComposition) {
        const props = collectSchemaProperties(node)
        for (const field of node.required) {
          if (typeof field !== 'string' || !props.has(field)) {
            violations.push(`${path}.required 含未知字段 ${String(field)}`)
          }
        }
      } else {
        violations.push(`${path} 有 required 列表但缺少 properties（且无 $ref/allOf/anyOf/oneOf）`)
      }
    }
    for (const [key, value] of Object.entries(node)) walk(value, `${path}.${key}`)
  }
  walk(doc ?? {}, 'openapi')
  for (const violation of violations) check(false, `required ⊄ properties：${violation}`)

  const refund = doc?.components?.schemas?.Refund
  const refundRequired = Array.isArray(refund?.required) ? refund.required : []
  check(refundRequired.includes('order_no'), 'Refund.required 必须使用 order_no')
  check(!refundRequired.includes('order_id'), 'Refund.required 不得引用不存在的 order_id')
  for (const field of refundRequired) {
    check(
      schemaProperties('Refund').has(field),
      `Refund.required 字段 ${field} 不在 properties 中`,
    )
  }
  check(schemaProperties('Refund').has('notifications'), 'Refund 详情应引用 RefundNotification')
}

// N1：M4 全部 operation 的 2xx 响应必须带 content.schema（解析结构，覆盖多行/缺 content）
for (const path of M4_PATHS) {
  const node = doc?.paths?.[path]
  check(Boolean(node), `契约缺少 M4 路径 ${path}`)
  if (!node) continue
  let operations = 0
  for (const method of ['get', 'post', 'put', 'patch', 'delete']) {
    const op = node[method]
    if (!op) continue
    operations += 1
    const responses = op.responses
    check(
      responses && typeof responses === 'object',
      `M4 ${method.toUpperCase()} ${path} 缺少 responses`,
    )
    const codes = Object.keys(responses ?? {}).filter((code) => /^2\d\d$/.test(code))
    check(codes.length > 0, `M4 ${method.toUpperCase()} ${path} 缺少 2xx 响应`)
    for (const code of codes) {
      const content = responses[code]?.content
      const hasSchema =
        content &&
        typeof content === 'object' &&
        Object.values(content).some(
          (media) =>
            media &&
            typeof media === 'object' &&
            media.schema &&
            typeof media.schema === 'object' &&
            Object.keys(media.schema).length > 0,
        )
      check(
        hasSchema,
        `M4 ${method.toUpperCase()} ${path} ${code} 缺少 2xx 响应 content.schema`,
      )
    }
  }
  check(operations > 0, `M4 ${path} 没有任何操作方法`)
}

// ---------- 3e. M5 增长与经营（M5-00 定向发放批次）：路径 + 台账字段 ----------
const M5_PATHS = [
  '/admin/coupon-batches',
  '/admin/coupon-batches/preview',
  '/admin/coupon-batches/{batch_no}',
  '/coupon-batches/{batch_no}/withdraw',
]
for (const path of M5_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M5 端点 ${path}（R10 契约先行）`)
}
{
  const start = raw.indexOf('\n    CouponBatch:\n')
  check(start >= 0, '契约缺少 M5 schema CouponBatch')
  if (start >= 0) {
    const rest = raw.slice(start)
    const next = rest.slice(1).search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    const batchBlock = next < 0 ? rest : rest.slice(0, next + 1)
    for (const field of [
      'batch_no',
      'coupon_id',
      'target_type',
      'target_ref',
      'target_count',
      'deducted_qty',
      'success_count',
      'fail_count',
      'restored_qty',
      'voided_instances',
      'occupied_skipped',
      'used_untouched',
      'status',
      'withdrawn_at',
    ]) {
      check(
        new RegExp(`^ {8}${field}:`, 'm').test(batchBlock),
        `CouponBatch 缺少 M5 字段 ${field}`,
      )
    }
    check(
      /status: \{ type: string, enum: \[issued, withdrawn\] \}/.test(batchBlock),
      'CouponBatch.status 必须为 issued / withdrawn 闭集',
    )
  }
  for (const marker of [
    'coupon_batch.issue',
    'coupon_batch.withdraw',
    'customers',
    'level',
    'group',
  ]) {
    check(raw.includes(marker), `M5 批次契约缺少口径标记 ${marker}`)
  }
  const previewStart = raw.indexOf('\n    CouponBatchPreview:\n')
  check(previewStart >= 0, '契约缺少 M5 schema CouponBatchPreview')
  if (previewStart >= 0) {
    const rest = raw.slice(previewStart)
    const next = rest.slice(1).search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    const block = next < 0 ? rest : rest.slice(0, next + 1)
    for (const field of [
      'coupon_id',
      'target_type',
      'target_count',
      'expected_issue_count',
      'skip_status_count',
      'skip_level_count',
      'skip_limit_count',
      'skip_total_count',
      'remaining_qty',
      'required_qty',
      'sufficient',
      'shortage_qty',
    ]) {
      check(new RegExp(`^ {8}${field}:`, 'm').test(block), `CouponBatchPreview 缺少字段 ${field}`)
    }
  }
  check(raw.includes('\n  /admin/coupon-batches/preview:\n'), '缺少 M5-00b 只读预览端点')
  check(
    raw.includes('不占名额') && raw.includes('status <> \'void\'') && raw.includes('CouponBatchPreview'),
    'M5-00b 契约缺少只读/void 不计限领口径标记',
  )
}

// ---------- 3f. M5-01 营销装修：微页面/Banner/导航/弹窗 ----------
const M5_DECORATION_PATHS = [
  '/admin/pages',
  '/admin/pages/{page_id}',
  '/admin/pages/{page_id}/publish',
  '/admin/pages/{page_id}/rollback',
  '/admin/pages/{page_id}/offline',
  '/admin/banners',
  '/admin/banners/{slot_id}',
  '/admin/banners/{slot_id}/status',
  '/admin/nav-items',
  '/admin/nav-items/{slot_id}',
  '/admin/nav-items/{slot_id}/status',
  '/admin/popup-ads',
  '/admin/popup-ads/{slot_id}',
  '/admin/popup-ads/{slot_id}/status',
  '/admin/notices',
  '/admin/notices/{slot_id}',
  '/admin/notices/{slot_id}/status',
]
for (const path of M5_DECORATION_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M5-01 装修端点 ${path}（R10 契约先行）`)
}
{
  const schemaFields = {
    Page: [
      'page_id',
      'slug',
      'title',
      'status',
      'latest_version_no',
      'published_version_id',
      'versions',
    ],
    PageVersion: ['version_id', 'page_id', 'version_no', 'status', 'title', 'remark', 'components'],
    PageComponent: ['component_id', 'component_type', 'sort_no', 'title', 'config', 'ref_ids'],
    PageComponentInput: ['component_type', 'sort_no', 'title', 'config', 'ref_ids'],
    DecorationSlot: [
      'id',
      'title',
      'image_file_id',
      'link_type',
      'link_ref',
      'sort_no',
      'status',
      'start_at',
      'end_at',
    ],
  }
  for (const [name, fields] of Object.entries(schemaFields)) {
    const start = raw.indexOf(`\n    ${name}:\n`)
    check(start >= 0, `契约缺少 M5-01 schema ${name}`)
    if (start < 0) continue
    const rest = raw.slice(start)
    const next = rest.slice(1).search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    const block = next < 0 ? rest : rest.slice(0, next + 1)
    for (const field of fields) {
      check(new RegExp(`^ {8}${field}:`, 'm').test(block), `M5-01 ${name} 缺少字段 ${field}`)
    }
  }
  for (const marker of [
    'marketing.decorate',
    'page.publish',
    'page.rollback',
    'components[i]',
    '同页最多一版 published',
    'R12 全店',
    'decoration.draft_superseded',
    "visibility='public'",
    'details[].field=slug',
    '64 KiB',
    'save_draft',
  ]) {
    check(raw.includes(marker), `M5-01 契约缺少口径标记 ${marker}`)
  }
  check(
    raw.includes('status: { type: string, enum: [draft, published, archived, offline] }'),
    'PageVersion.status 必须为 draft/published/archived/offline 闭集',
  )
  check(
    raw.includes('status: { type: string, enum: [enabled, disabled] }'),
    'DecorationSlot.status 必须为 enabled/disabled 闭集',
  )
}

// ---------- 3g. M5-02 营销素材与小程序公开展示 ----------
const M5_02_PATHS = [
  '/admin/materials',
  '/admin/materials/{material_id}',
  '/home-layout',
  '/pages/{slug}',
]
for (const path of M5_02_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M5-02 端点 ${path}（R10 契约先行）`)
}
{
  const schemaFields = {
    Material: [
      'material_id',
      'file_id',
      'name',
      'kind',
      'visibility',
      'mime',
      'size_bytes',
      'sha256',
      'created_by',
      'created_at',
    ],
    HomeLayout: ['banners', 'nav_items', 'popup_ads', 'notices', 'pages'],
    PublishedPage: ['page_id', 'slug', 'title', 'version_id', 'version_no', 'published_at', 'components'],
    PublishedComponent: ['component_type', 'sort_no', 'title', 'config', 'ref_ids'],
    PageRollbackResult: ['superseded_draft_version_ids'],
  }
  for (const [name, fields] of Object.entries(schemaFields)) {
    const start = raw.indexOf(`\n    ${name}:\n`)
    check(start >= 0, `契约缺少 M5-02 schema ${name}`)
    if (start < 0) continue
    const rest = raw.slice(start)
    const next = rest.slice(1).search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    const block = next < 0 ? rest : rest.slice(0, next + 1)
    for (const field of fields) {
      check(new RegExp(`^ +${field}:`, 'm').test(block), `M5-02 ${name} 缺少字段 ${field}`)
    }
  }
  for (const marker of [
    'material.create',
    'material.created',
    'material.updated',
    'material.deleted',
    "visibility='public'",
    '公开营销素材',
    'sanitize 契约',
    '纯文本',
    'pg_column_size(config)',
    'superseded_draft_version_ids',
  ]) {
    check(raw.includes(marker), `M5-02 契约缺少口径标记 ${marker}`)
  }
}

// ---------- 3h. M5-03 通知中心与订阅 ----------
const M5_03_PATHS = [
  '/customers/me/notifications',
  '/customers/me/notifications/{notification_id}/read',
  '/customers/me/subscription-preferences',
  '/admin/notification-templates',
  '/admin/notification-templates/{node}',
  '/admin/notification-settings',
  '/admin/notifications/{notification_id}/resend',
]
for (const path of M5_03_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M5-03 通知端点 ${path}（R10 契约先行）`)
}
{
  const schemaFields = {
    NotificationItem: [
      'notification_id',
      'node',
      'title',
      'body',
      'status',
      'order_id',
      'is_read',
      'read_at',
      'created_at',
    ],
    NotificationPreference: ['node', 'subscribed', 'authorized_at', 'updated_at'],
    NotificationTemplate: ['node', 'title', 'body_template', 'updated_by', 'updated_at', 'custom'],
    NotificationSettings: ['inapp_enabled', 'subscribe_enabled', 'gateway_mode', 'updated_by', 'updated_at'],
    NotificationResendResult: ['notification_id', 'status', 'reason', 'attempt_id'],
  }
  for (const [name, fields] of Object.entries(schemaFields)) {
    const start = raw.indexOf(`\n    ${name}:\n`)
    check(start >= 0, `契约缺少 M5-03 schema ${name}`)
    if (start < 0) continue
    const rest = raw.slice(start)
    const next = rest.slice(1).search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    const block = next < 0 ? rest : rest.slice(0, next + 1)
    for (const field of fields) {
      check(new RegExp(`^ +${field}:`, 'm').test(block), `M5-03 ${name} 缺少字段 ${field}`)
    }
  }
  for (const marker of [
    'notification.manage',
    'notification.read',
    'subscription.preference.update',
    'notification.template.upsert',
    'notification.settings.update',
    'notification.resend',
    'notification.template_updated',
    'notification.settings_updated',
    'notification.resent',
    'subscription.preference_updated',
    'gateway_mode',
    'not_authorized',
    'no_subscription',
    'subscribe_disabled',
    'gateway_disabled',
    'send_failed',
    '9 节点',
  ]) {
    check(raw.includes(marker), `M5-03 契约缺少口径标记 ${marker}`)
  }
}

// ---------- 3i. M5-04 经营报表与异步导出 ----------
const M5_04_PATHS = [
  '/admin/reports/daily-orders',
  '/admin/reports/daily-stock',
  '/admin/reports/rebuild',
  '/admin/reports/snapshots',
  '/admin/export-jobs',
  '/admin/export-jobs/{job_no}',
  '/admin/export-jobs/{job_no}/retry',
]
for (const path of M5_04_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M5-04 报表/导出端点 ${path}（R10 契约先行）`)
}
{
  const schemaFields = {
    DailyOrderReportRow: [
      'business_date',
      'warehouse_id',
      'warehouse_code',
      'warehouse_name',
      'order_count',
      'gross_amount_cent',
      'discount_cent',
      'net_received_cent',
      'refund_cent',
      'sale_cost',
      'gross_profit',
      'rebuilt_at',
    ],
    DailyStockReportRow: [
      'business_date',
      'warehouse_id',
      'warehouse_code',
      'warehouse_name',
      'in_qty',
      'out_qty',
      'net_qty',
      'closing_qty',
      'closing_cost_value',
      'rebuilt_at',
    ],
    ReportRebuildResult: ['report_type', 'date_from', 'date_to', 'row_count', 'rebuilt_at'],
    ReportSnapshot: [
      'snapshot_id',
      'report_type',
      'period_start',
      'period_end',
      'warehouse_id',
      'row_count',
      'total_net_received_cent',
      'total_sale_cost',
      'total_gross_profit',
      'payload',
      'confirmed_by',
      'created_at',
    ],
    ExportJobFilters: [
      'date_from',
      'date_to',
      'warehouse_id',
      'order_no',
      'placed_from',
      'placed_to',
      'company',
      'phone',
      'salesperson_id',
      'payment_method',
      'status',
      'print_status',
      'cod_overdue',
      'ids',
      'subject_id',
      'period_start',
      'period_end',
      'supplier_id',
      'from',
      'to',
      'kind',
      'transfer_no',
      'customer_id',
      'settlement_id',
      'order_id',
      'method',
      'recovery_product_id',
    ],
    ExportJob: [
      'job_no',
      'export_type',
      'filters',
      'status',
      'file_id',
      'row_count',
      'error',
      'attempts',
      'created_at',
      'started_at',
      'finished_at',
      'updated_at',
    ],
    ReportSnapshotList: ['items', 'page'],
    ExportJobList: ['items', 'page'],
  }
  for (const [name, fields] of Object.entries(schemaFields)) {
    const start = raw.indexOf(`\n    ${name}:\n`)
    check(start >= 0, `契约缺少 M5-04 schema ${name}`)
    if (start < 0) continue
    const rest = raw.slice(start)
    const next = rest.slice(1).search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    const block = next < 0 ? rest : rest.slice(0, next + 1)
    for (const field of fields) {
      check(new RegExp(`^ {8}${field}:`, 'm').test(block), `M5-04 ${name} 缺少字段 ${field}`)
    }
  }
  for (const marker of [
    'report.view',
    'report.manage',
    'export.execute',
    'report.rebuild',
    'report.snapshot.confirm',
    'export.job.create',
    'export.job.retry',
    'report.rebuilt',
    'report.snapshot_confirmed',
    'export.created',
    'export.retried',
    'export.reclaimed',
    'export.failed',
    'EXPORT_JOB_STALE_SECONDS',
    'EXPORT_JOB_MAX_ATTEMPTS',
    'processing_at',
    'details[].field=warehouse_id',
    'csv_text',
    '公式注入',
    'amount_delta',
    'cost_visible',
    '成本双条件',
    'R12 全店',
    '已确认期间不可变',
    "visibility='private'",
    'text/csv',
    'numeric(28,8)',
    'C27',
    '10 万行',
  ]) {
    check(raw.includes(marker), `M5-04 契约缺少口径标记 ${marker}`)
  }
  check(
    raw.includes('status: { type: string, enum: [pending, running, succeeded, failed] }'),
    'M5-04 ExportJob.status 必须为 pending/running/succeeded/failed 闭集',
  )
  check(
    raw.includes('report_type: { type: string, enum: [daily_orders, daily_stock] }'),
    'M5-04 report_type 必须为 daily_orders/daily_stock 闭集',
  )
  check(
    raw.includes(
      'export_type: { type: string, enum: [daily_orders, daily_stock, order, order_selected, reconciliation_customers, reconciliation_suppliers, variance_register, sales_receipts, recovery_records] }',
    ),
    'B3/S17 export_type 必须为 9 类闭集',
  )
}

// ---------- 3j. M5-05 归档冷表与工作台 ----------
const M5_05_PATHS = [
  '/admin/archive-batches',
  '/admin/archive-batches/{batch_no}',
  '/admin/archive-batches/{batch_no}/cancel',
  '/admin/archive-orders',
  '/admin/archive-stock',
  '/admin/dashboard',
]
for (const path of M5_05_PATHS) {
  check(raw.includes(`\n  ${path}:\n`), `缺少 M5-05 归档/工作台端点 ${path}（R10 契约先行）`)
}
{
  const schemaFields = {
    ArchiveBatch: [
      'batch_no',
      'archive_type',
      'retention_months',
      'cutoff_at',
      'status',
      'row_count',
      'amount_cent',
      'qty_total',
      'cost_total',
      'cost_visible',
      'error',
      'created_by',
      'started_at',
      'processing_at',
      'finished_at',
      'created_at',
      'updated_at',
    ],
    ArchiveBatchList: ['items', 'page'],
    ArchivedOrderRow: [
      'order_id',
      'order_no',
      'customer_id',
      'customer_name',
      'salesperson_id',
      'warehouse_id',
      'warehouse_code',
      'warehouse_name',
      'status',
      'payment_method',
      'goods_amount_cent',
      'discount_cent',
      'payable_cent',
      'paid_cent',
      'collected_cent',
      'refunded_cent',
      'placed_at',
      'closed_reason',
      'batch_id',
      'archived_at',
    ],
    ArchivedOrderList: ['items', 'page'],
    ArchivedStockRow: [
      'movement_id',
      'warehouse_id',
      'warehouse_code',
      'warehouse_name',
      'sku_id',
      'sku_code',
      'product_name',
      'kind',
      'qty_delta',
      'reserved_delta',
      'unit_cost',
      'amount_delta',
      'ref_type',
      'ref_id',
      'ref_no',
      'reason',
      'created_at',
      'batch_id',
      'archived_at',
    ],
    ArchivedStockList: ['items', 'page', 'cost_visible'],
    DashboardScope: ['warehouse_ids', 'owner_salesperson', 'months_limit'],
    DashboardCard: ['key', 'label', 'count'],
    DashboardMetrics: [
      'today_order_count',
      'today_net_received_cent',
      'today_sale_cost',
      'today_gross_profit',
    ],
    DashboardSummary: ['as_of', 'scope', 'cost_visible', 'cards', 'metrics'],
  }
  for (const [name, fields] of Object.entries(schemaFields)) {
    const start = raw.indexOf(`\n    ${name}:\n`)
    check(start >= 0, `契约缺少 M5-05 schema ${name}`)
    if (start < 0) continue
    const rest = raw.slice(start)
    const next = rest.slice(1).search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    const block = next < 0 ? rest : rest.slice(0, next + 1)
    for (const field of fields) {
      check(new RegExp(`^ {8}${field}:`, 'm').test(block), `M5-05 ${name} 缺少字段 ${field}`)
    }
  }
  for (const marker of [
    'archive.manage',
    'archive.view',
    'archive.batch.create',
    'archive.batch.cancel',
    'archive.batch_created',
    'archive.batch_completed',
    'archive.batch_failed',
    'archive.batch_cancelled',
    'archive.reclaimed',
    'ARCHIVE_JOB_STALE_SECONDS',
    'processing_at',
    'REPEATABLE READ',
    "cost_total: { type: [string, 'null']",
    '无 `cost.view` 的 `archive.manage` 员工/客户不得见成本',
    'DRILL_CONFIRM=1',
    'b2b_drill*',
    '0021_archive_restore_drill.sql',
    'archived_orders',
    'archived_stock_movements',
    '24 个月',
    '12 个月',
    '冷表只追加',
    '不删除热表数据',
    'fail-closed',
    'COUNT(DISTINCT order_id)',
    '成本双条件',
    'R12 全店',
    'details[].field=from',
    '客户身份 403',
  ]) {
    check(raw.includes(marker), `M5-05 契约缺少口径标记 ${marker}`)
  }
  check(
    raw.includes("status: { type: string, enum: [pending, running, completed, failed] }"),
    'M5-05 ArchiveBatch.status 必须为 pending/running/completed/failed 闭集',
  )
  check(
    raw.includes('archive_type: { type: string, enum: [orders, stock] }'),
    'M5-05 archive_type 必须为 orders/stock 闭集',
  )
}

// ---------- 3k. 契约阻塞四项（公告槽位 / 订单筛选 / 商品详情与加购 / 配送分页与单笔配送费） ----------
{
  const summary = schemaProperties('ProductSummary')
  for (const field of [
    'sku_unit_id',
    'sku_id',
    'unit_name',
    'min_order_qty',
    'can_add_to_cart',
  ]) {
    check(summary.has(field), `契约阻塞四项 ProductSummary 缺少字段 ${field}`)
  }
  const detailBlock = raw.slice(
    raw.indexOf('\n    ProductDetail:\n'),
    raw.indexOf('\n    PricePreview:\n'),
  )
  for (const field of ['category_id', 'category_name', 'status', 'skus']) {
    check(
      new RegExp(`^ {8}${field}:`, 'm').test(detailBlock),
      `契约阻塞四项 ProductDetail 缺少字段 ${field}`,
    )
  }
  for (const field of [
    'sku_unit_id',
    'base_price_cent',
    'min_order_qty',
    'price_cent',
    'price_source',
    'stock_available',
    'can_add_to_cart',
    'estimated_weight_gram',
  ]) {
    check(
      new RegExp(`^ {20}${field}:`, 'm').test(detailBlock),
      `契约阻塞四项 ProductDetail.units 缺少字段 ${field}`,
    )
  }

  const ordersGet = doc?.paths?.['/orders']?.get
  const orderParams = new Set(
    (ordersGet?.parameters ?? []).map((item) => item?.name).filter(Boolean),
  )
  for (const param of ['date_from', 'date_to', 'keyword']) {
    check(orderParams.has(param), `契约阻塞四项 GET /orders 缺少查询参数 ${param}`)
  }
  check(
    raw.includes('SHOP_TZ_OFFSET_MINUTES'),
    '契约阻塞四项 GET /orders 必须声明按 SHOP_TZ_OFFSET_MINUTES 换算下单日期区间',
  )
  check(
    raw.includes('ix_orders_customer_time'),
    '契约阻塞四项 GET /orders 必须声明复用既有客户时间索引（不做全表扫描）',
  )

  const tasksGet = doc?.paths?.['/delivery-tasks']?.get
  const taskParams = new Set(
    (tasksGet?.parameters ?? []).map((item) => item?.name).filter(Boolean),
  )
  for (const param of ['scope', 'status', 'abnormal_only', 'page', 'page_size']) {
    check(taskParams.has(param), `契约阻塞四项 GET /delivery-tasks 缺少查询参数 ${param}`)
  }
  const adminTasksGet = doc?.paths?.['/admin/delivery-tasks']?.get
  const adminTaskParams = new Set(
    (adminTasksGet?.parameters ?? []).map((item) => item?.name).filter(Boolean),
  )
  check(
    adminTaskParams.has('abnormal_only'),
    'GET /admin/delivery-tasks 缺少查询参数 abnormal_only',
  )
  const abnormalOnlyDesc = String(
    (tasksGet?.parameters ?? []).find((item) => item?.name === 'abnormal_only')?.description ?? '',
  )
  check(
    abnormalOnlyDesc.includes('completed') && abnormalOnlyDesc.includes('cancelled'),
    'GET /delivery-tasks abnormal_only 说明必须写明排除终态 completed/cancelled',
  )
  const adminAbnormalDesc = String(
    (adminTasksGet?.parameters ?? []).find((item) => item?.name === 'abnormal_only')?.description ?? '',
  )
  check(
    adminAbnormalDesc.includes('abnormal_reason') && adminAbnormalDesc.includes('不排除'),
    'GET /admin/delivery-tasks abnormal_only 说明必须保持既有口径（不排除终态）',
  )
  const tasksOkSchema = tasksGet?.responses?.['200']?.content?.['application/json']?.schema
  check(
    tasksOkSchema?.type === 'object' &&
      tasksOkSchema?.properties?.items?.type === 'array' &&
      Boolean(tasksOkSchema?.properties?.meta),
    '契约阻塞四项 GET /delivery-tasks 响应必须为 {items, meta} 服务端分页对象',
  )
  const deliveryTask = schemaProperties('DeliveryTask')
  check(
    deliveryTask.has('courier_fee_cent'),
    '契约阻塞四项 DeliveryTask 缺少字段 courier_fee_cent',
  )
  check(
    !deliveryTask.has('courier_fee_estimated'),
    '契约阻塞四项 DeliveryTask 不得再暴露派生字段 courier_fee_estimated',
  )
  const courierDetail = schemaProperties('CourierTaskDetail')
  check(
    courierDetail.has('courier_fee_cent'),
    '契约阻塞四项 CourierTaskDetail 缺少字段 courier_fee_cent',
  )
  for (const marker of [
    '首页公告条',
    'notices',
    'courier_fee_cent',
    '独立来源',
    '不包含成本/毛利/成本价字段',
    '价格可见性结论',
    '不校验库存',
  ]) {
    check(raw.includes(marker), `契约阻塞四项缺少口径标记 ${marker}`)
  }
  const signPreview = raw.slice(
    raw.indexOf('\n    SignPreview:\n'),
    raw.indexOf('\n    DeliveryTask:\n'),
  )
  check(
    signPreview.includes('courier_fee_cent:'),
    '契约阻塞四项 SignPreview 必须返回 courier_fee_cent',
  )
  check(
    !signPreview.includes('unit_delivery_fee_cent') &&
      !signPreview.includes('delivery_fee_configured'),
    '契约阻塞四项 SignPreview 不得再暴露成本口径配送费字段',
  )
  const signResult = raw.slice(
    raw.indexOf('\n    SignResult:\n'),
    raw.indexOf('\n    CashCollection:\n'),
  )
  check(
    signResult.includes('courier_fee_cent:') &&
      !/^ {8}delivery_fee_cent:/m.test(signResult),
    '契约阻塞四项 SignResult 只返回 courier_fee_cent（不得出现 delivery_fee_cent）',
  )
  const feesBlock = raw.slice(
    raw.indexOf('  /couriers/me/delivery-fees:'),
    raw.indexOf('  /delivery-tasks:', raw.indexOf('  /couriers/me/delivery-fees:')),
  )
  check(
    feesBlock.includes('courier_fee_cent') &&
      !/^ {24}delivery_fee_cent:/m.test(feesBlock),
    '契约阻塞四项 /couriers/me/delivery-fees 只返回 courier_fee_cent',
  )
  const adminFeeItems = raw.slice(
    raw.indexOf('  /admin/delivery-fee/items:'),
    raw.indexOf('  /admin/delivery-fee/settlements:'),
  )
  check(
    adminFeeItems.includes('courier_fee_cent') && !adminFeeItems.includes('delivery_fee_cent'),
    '契约阻塞四项 /admin/delivery-fee/items 按 courier_fee_cent 快照取数',
  )
}

// ---------- 3l. PC 后台客户模块（客户管理 / 注册审核 / 客户等级；一客一价后置不建） ----------
{
  for (const path of [
    '/admin/customers/{customer_id}',
    '/admin/customers/{customer_id}/status',
    '/admin/customers/{customer_id}/level',
  ]) {
    check(raw.includes(`\n  ${path}:\n`), `缺少客户模块端点 ${path}（R10 契约先行）`)
  }
  const blockOf = (name) => {
    const start = raw.indexOf(`\n    ${name}:\n`)
    if (start < 0) return ''
    const rest = raw.slice(start + `\n    ${name}:\n`.length)
    const next = rest.search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    return next < 0 ? rest : rest.slice(0, next)
  }
  const summaryBlock = blockOf('CustomerSummary')
  check(Boolean(summaryBlock), '契约缺少 CustomerSummary')
  for (const field of [
    'identity_code',
    'reviewed_by',
    'reviewed_by_name',
    'reviewed_at',
    'first_approved_at',
    'created_at',
  ]) {
    check(
      new RegExp(`^ {8}${field}:`, 'm').test(summaryBlock),
      `客户模块 CustomerSummary 缺少字段 ${field}`,
    )
  }
  const detailBlock = blockOf('CustomerDetail')
  check(Boolean(detailBlock), '契约缺少 CustomerDetail')
  for (const field of ['addresses', 'ownership_changes', 'reviewed_by_name', 'reviewed_at']) {
    check(
      new RegExp(`^ {8}${field}:`, 'm').test(detailBlock),
      `客户模块 CustomerDetail 缺少字段 ${field}`,
    )
  }
  const levelBlock = blockOf('CustomerLevel')
  check(Boolean(levelBlock), '契约缺少 CustomerLevel')
  for (const field of ['customer_count', 'level_price_count']) {
    check(
      new RegExp(`^ {8}${field}:`, 'm').test(levelBlock),
      `客户等级 CustomerLevel 缺少字段 ${field}`,
    )
  }
  for (const marker of [
    '缺少 `customer.view`',
    '缺少 `customer.approve`',
    '缺少 `customer.edit`',
    'approved ↔ disabled',
    '与商品等级价引用同一 customer_levels',
  ]) {
    check(raw.includes(marker), `客户模块契约缺少口径标记 ${marker}`)
  }
}

// ---------- 3m. B2 后端无迁移段（商品/分类、权限组只读、财务只读、操作日志、批量端点） ----------
{
  const B2_PATHS = [
    '/admin/categories/{category_id}',
    '/admin/products/{product_id}',
    '/admin/products/batch-status',
    '/admin/permission-groups',
    '/admin/permission-groups/{group_id}',
    '/admin/finance/variance-register',
    '/admin/finance/sales-receipts',
    '/admin/finance/recovery-records',
    '/admin/audit-logs',
    '/admin/audit-logs/{id}',
    '/admin/delivery-tasks/batch-assign',
    '/paper-receipts/batch-confirm',
  ]
  for (const path of B2_PATHS) {
    check(raw.includes(`\n  ${path}:\n`), `缺少 B2 端点 ${path}（R10 契约先行）`)
  }
  for (const marker of [
    'audit.view',
    'read_only: true',
    'catalog.product.batch_status',
    'delivery.task.batch_assign',
    'receipt.batch_confirm',
  ]) {
    check(raw.includes(marker), `B2 契约缺少口径标记 ${marker}`)
  }
  const b2Schemas = {
    AdminCategory: ['id', 'name', 'parent_id', 'hidden', 'product_count'],
    AdminProduct: ['product_id', 'code', 'status', 'image_keys', 'skus'],
    AdminPermissionGroup: ['group_id', 'permissions', 'data_scope', 'member_count'],
    AuditLog: ['id', 'action', 'before_data', 'after_data', 'result'],
    VarianceRegisterRow: ['variance_id', 'kind', 'amount', 'outbound_no'],
    SalesReceiptRow: ['entry_id', 'kind', 'method', 'amount_cent'],
    RecoveryRecordRow: ['recovery_item_id', 'unit_price_cent', 'amount_cent'],
  }
  for (const [name, fields] of Object.entries(b2Schemas)) {
    for (const field of fields) {
      check(
        schemaProperties(name).has(field),
        `B2 契约 schema ${name} 缺少字段 ${field}`,
      )
    }
  }

  // 批量三端点结构化断言：total/succeeded/failed、上限 200 的 422、Idempotency-Key 必填。
  const batchOps = [
    ['/admin/products/batch-status', 'post'],
    ['/admin/delivery-tasks/batch-assign', 'post'],
    ['/paper-receipts/batch-confirm', 'post'],
  ]
  for (const [path, method] of batchOps) {
    const op = doc?.paths?.[path]?.[method]
    check(Boolean(op), `B2 批量端点缺失：${method.toUpperCase()} ${path}`)
    if (!op) continue
    const desc = String(op.description ?? '')
    check(
      /单次上限\s*200/.test(desc) && desc.includes('422'),
      `B2 批量端点 ${path} 未声明「上限 200 的 422」`,
    )
    const idem = (op.parameters ?? []).find((param) => param.name === 'Idempotency-Key')
    check(
      idem?.required === true,
      `B2 批量端点 ${path} 未把 Idempotency-Key 声明为必填`,
    )
    const okSchema = op.responses?.['200']?.content?.['application/json']?.schema
    const required = okSchema?.required ?? []
    for (const field of ['total', 'succeeded', 'failed']) {
      check(
        required.includes(field) && Boolean(okSchema?.properties?.[field]),
        `B2 批量端点 ${path} 200 响应缺少字段 ${field}`,
      )
    }
    check(
      Boolean(op.responses?.['503']),
      `B2 批量端点 ${path} 未声明 503（DB_LOCK_TIMEOUT / DB_STATEMENT_TIMEOUT + Retry-After）`,
    )
  }
  // 单条派单/回单保留 5s 锁超时口径：同样声明 503 并在契约注释写明。
  for (const [path, method] of [
    ['/delivery-tasks/{task_no}/assign', 'post'],
    ['/paper-receipts/{receipt_id}/receive', 'post'],
  ]) {
    const op = doc?.paths?.[path]?.[method]
    check(Boolean(op), `B2 单条端点缺失：${method.toUpperCase()} ${path}`)
    if (!op) continue
    check(
      Boolean(op.responses?.['503']),
      `B2 单条端点 ${path} 未声明 503（DB_LOCK_TIMEOUT / DB_STATEMENT_TIMEOUT + Retry-After）`,
    )
    const desc = String(op.description ?? '')
    check(
      desc.includes('lock_timeout=5s') && desc.includes('Retry-After'),
      `B2 单条端点 ${path} 契约注释未写明 5s 锁超时与 Retry-After 口径`,
    )
  }

  // 分类删除 409 双分支口径与 audit-logs 未传 from 的 30 天默认窗口。
  const categoryDelete = doc?.paths?.['/admin/categories/{category_id}']?.delete
  check(
    Boolean(categoryDelete?.responses?.['409']) &&
      String(categoryDelete?.description ?? '').includes('current_status=in_use'),
    'B2 分类删除契约未声明 409 current_status=in_use',
  )
  const auditList = doc?.paths?.['/admin/audit-logs']?.get
  check(
    String(auditList?.description ?? '').includes('未传 `from` 时默认近 30 天'),
    'B2 audit-logs 契约未声明未传 from 的 30 天默认窗口',
  )

  // 分类创建响应改为 AdminCategory 且入参声明 hidden。
  const categoryPost = doc?.paths?.['/admin/categories']?.post
  const categoryPostSchema =
    categoryPost?.responses?.['200']?.content?.['application/json']?.schema
  check(
    categoryPostSchema?.$ref === '#/components/schemas/AdminCategory',
    'B2 POST /admin/categories 响应未对齐 AdminCategory',
  )
  check(
    Boolean(
      categoryPost?.requestBody?.content?.['application/json']?.schema?.properties?.hidden,
    ),
    'B2 POST /admin/categories 入参缺少 hidden 声明',
  )

  // AuditLog.before_data/after_data 顶层数组与契约类型对齐。
  const auditBeforeType = doc?.components?.schemas?.AuditLog?.properties?.before_data?.type
  check(
    Array.isArray(auditBeforeType) && auditBeforeType.includes('array'),
    'B2 AuditLog.before_data 类型未允许顶层数组',
  )
}

// ---------- 3n. B3/S3 业务员档案（0024：/admin/salesmen CRUD + salesman.manage） ----------
{
  const SALESMAN_PATHS = [
    '/admin/salesmen',
    '/admin/salesmen/{salesman_id}',
    '/admin/salesmen/{salesman_id}/status',
  ]
  for (const path of SALESMAN_PATHS) {
    check(raw.includes(`\n  ${path}:\n`), `缺少 B3 业务员档案端点 ${path}（R10 契约先行）`)
  }
  for (const marker of [
    'salesman.manage',
    'salesman.created',
    'salesman.updated',
    'salesman.status_changed',
    'salesperson_scope',
    '迁移不回填',
    'BOOTSTRAP_GRANTABLE_PERMISSIONS',
    '仅含 Staff 身份',
  ]) {
    check(raw.includes(marker), `B3 业务员档案契约缺少口径标记 ${marker}`)
  }
  check(
    !raw.includes('由管理组手动授予'),
    'B3 业务员档案契约不得再写「由管理组手动授予」（应说明引导账号受控授予路径）',
  )
  for (const field of [
    'salesperson_id',
    'identity_id',
    'name',
    'phone',
    'region_text',
    'remark',
    'status',
    'identity_status',
    'created_at',
    'updated_at',
  ]) {
    check(
      schemaProperties('Salesperson').has(field),
      `B3 契约 schema Salesperson 缺少字段 ${field}`,
    )
  }
  const salesmenList = doc?.paths?.['/admin/salesmen']?.get
  check(Boolean(salesmenList), 'B3 GET /admin/salesmen 缺失')
  if (salesmenList) {
    const params = new Set(
      (salesmenList.parameters ?? []).map((item) => item?.name).filter(Boolean),
    )
    for (const param of ['status', 'page', 'page_size']) {
      check(params.has(param), `B3 GET /admin/salesmen 缺少查询参数 ${param}`)
    }
    const okSchema = salesmenList.responses?.['200']?.content?.['application/json']?.schema
    check(
      okSchema?.properties?.items?.type === 'array' && Boolean(okSchema?.properties?.meta),
      'B3 GET /admin/salesmen 响应必须为 {items, meta} 分页对象',
    )
  }
  const salesmenCreate = doc?.paths?.['/admin/salesmen']?.post
  check(
    salesmenCreate?.responses?.['409'] !== undefined,
    'B3 POST /admin/salesmen 未声明重复建档 409',
  )
  check(
    salesmenCreate?.responses?.['201'] !== undefined,
    'B3 POST /admin/salesmen 未声明 201',
  )
  const salesmenItem = doc?.paths?.['/admin/salesmen/{salesman_id}']
  check(
    Boolean(salesmenItem?.get) && Boolean(salesmenItem?.put),
    'B3 /admin/salesmen/{salesman_id} 必须支持 GET/PUT',
  )
  check(
    !salesmenItem?.delete,
    'B3 /admin/salesmen/{salesman_id} 不得提供 DELETE（S3 不含删除档案）',
  )
  const salesmenStatus = doc?.paths?.['/admin/salesmen/{salesman_id}/status']?.put
  check(Boolean(salesmenStatus), 'B3 PUT /admin/salesmen/{salesman_id}/status 缺失')
  if (salesmenStatus) {
    const statusSchema =
      salesmenStatus.requestBody?.content?.['application/json']?.schema
    check(
      Array.isArray(statusSchema?.properties?.status?.enum) &&
        statusSchema.properties.status.enum.includes('active') &&
        statusSchema.properties.status.enum.includes('disabled'),
      'B3 业务员启停入参 status 必须为 active/disabled 闭集',
    )
  }
}

// ---------- 3o. B3/S6、S7 后台设置与加密凭据（0025：/admin/settings/* + settings.manage） ----------
{
  const SETTINGS_PATHS = [
    '/admin/settings/shop',
    '/admin/settings/miniprogram',
    '/admin/settings/map',
    '/admin/settings/state',
    '/admin/settings/drafts/{group}',
    '/admin/settings/publish',
    '/admin/settings/drafts/{group}/discard',
    '/admin/settings/drafts/{group}/rollback',
    '/admin/settings/shop/revert-env',
    '/admin/settings/reload',
    '/admin/settings/capabilities',
  ]
  for (const path of SETTINGS_PATHS) {
    check(raw.includes(`\n  ${path}:\n`), `缺少 B3 设置/凭据端点 ${path}（R10 契约先行）`)
  }
  for (const marker of [
    'settings.manage',
    'settings.credentials.manage',
    'settings.updated',
    'settings.confirm.denied',
    'secret.updated',
    'BOOTSTRAP_GRANTABLE_PERMISSIONS',
    '迁移不回填',
    '仅含 Staff 身份',
    'confirm=true',
    'current_password',
    'orders.pay_deadline_at',
    '永不返回明文',
    '掩码',
    'wechatpay_api_v3_key',
    'app_secret',
    'amap_key',
    'amap_security_code',
  ]) {
    check(raw.includes(marker), `B3 设置/凭据契约缺少口径标记 ${marker}`)
  }
  for (const field of [
    'shop_name',
    'service_phone',
    'service_note',
    'logo_key',
    'address',
    'business_hours',
    'notice',
  ]) {
    check(
      schemaProperties('ShopSettingsShop').has(field),
      `B3 契约 schema ShopSettingsShop 缺少字段 ${field}`,
    )
  }
  for (const field of [
    'min_order_cent',
    'pay_timeout_minutes',
    'after_sale_days',
    'auto_confirm_days',
    'cod_reminder_days',
  ]) {
    check(
      schemaProperties('ShopSettingsTrade').has(field),
      `B3 契约 schema ShopSettingsTrade 缺少字段 ${field}`,
    )
  }
  for (const field of [
    'cod_enabled',
    'online_pay_enabled',
    'wechat_mch_id',
    'notify_url',
    'wechatpay_api_v3_key_configured',
    'wechatpay_api_v3_key_masked',
  ]) {
    check(
      schemaProperties('ShopSettingsPayment').has(field),
      `B3 契约 schema ShopSettingsPayment 缺少字段 ${field}`,
    )
  }
  check(
    schemaProperties('ShopSettingsPaymentInput').has('wechatpay_api_v3_key'),
    'B3 契约 schema ShopSettingsPaymentInput 缺少只写字段 wechatpay_api_v3_key',
  )
  for (const field of [
    'app_id',
    'app_secret_configured',
    'app_secret_masked',
    'app_secret_updated_at',
  ]) {
    check(
      schemaProperties('MiniprogramSettings').has(field),
      `B3 契约 schema MiniprogramSettings 缺少字段 ${field}`,
    )
  }
  for (const field of [
    'amap_key_configured',
    'amap_key_masked',
    'amap_key_updated_at',
    'amap_security_code_configured',
    'amap_security_code_masked',
    'amap_security_code_updated_at',
  ]) {
    check(
      schemaProperties('MapSettings').has(field),
      `B3 契约 schema MapSettings 缺少字段 ${field}`,
    )
  }

  // v4.0 E0/R1.4/R4：旧直写收口 410、shop/trade 非密保留、配置中心草稿/发布读模型。
  const sortedStrings = (arr) =>
    (Array.isArray(arr) ? arr : []).map((item) => String(item)).sort()
  const sameSet = (actual, expected) =>
    JSON.stringify(sortedStrings(actual)) === JSON.stringify(sortedStrings(expected))
  const collectRefs = (node, out = []) => {
    if (Array.isArray(node)) {
      for (const item of node) collectRefs(item, out)
    } else if (node && typeof node === 'object') {
      if (typeof node.$ref === 'string') out.push(node.$ref)
      for (const value of Object.values(node)) collectRefs(value, out)
    }
    return out
  }
  const hasParam = (op, name) =>
    (op?.parameters ?? []).some(
      (param) =>
        param?.name === name ||
        (typeof param?.$ref === 'string' &&
          param.$ref.endsWith(`/${name === 'Idempotency-Key' ? 'IdempotencyKey' : name}`)),
    )
  const hasRequiredIdem = (op) =>
    (op?.parameters ?? []).some(
      (param) =>
        (param?.name === 'Idempotency-Key' && param.required === true) ||
        param?.$ref === '#/components/parameters/IdempotencyKey',
    )
  const refsError = (response) =>
    response?.content?.['application/json']?.schema?.$ref === '#/components/schemas/Error'

  const shopGet = doc?.paths?.['/admin/settings/shop']?.get
  const shopPut = doc?.paths?.['/admin/settings/shop']?.put
  const miniGet = doc?.paths?.['/admin/settings/miniprogram']?.get
  const miniPut = doc?.paths?.['/admin/settings/miniprogram']?.put
  const mapGet = doc?.paths?.['/admin/settings/map']?.get
  const mapPut = doc?.paths?.['/admin/settings/map']?.put
  check(Boolean(shopGet) && Boolean(shopPut), 'B3 /admin/settings/shop 必须支持 GET/PUT')
  check(Boolean(miniGet) && Boolean(mapGet), 'B3 /admin/settings/miniprogram 与 /map 必须保留只读 GET')
  check(
    miniGet?.responses?.['200']?.content?.['application/json']?.schema?.$ref ===
      '#/components/schemas/MiniprogramSettings' &&
      mapGet?.responses?.['200']?.content?.['application/json']?.schema?.$ref ===
        '#/components/schemas/MapSettings',
    'B3 旧 GET /miniprogram 与 /map 的 200 $ref 结构必须保持原样',
  )
  if (shopGet) {
    const groupParam = (shopGet.parameters ?? []).find(
      (item) => item?.name === 'group' && item?.in === 'query',
    )
    check(Boolean(groupParam), 'B3 GET /admin/settings/shop 缺少 group 查询参数')
    check(
      sameSet(groupParam?.schema?.enum, ['shop', 'trade', 'payment']),
      'B3 GET /admin/settings/shop group 枚举必须保持 shop/trade/payment',
    )
  }

  for (const [path, op] of [
    ['/admin/settings/miniprogram', miniPut],
    ['/admin/settings/map', mapPut],
  ]) {
    check(Boolean(op), `B3 收口 PUT ${path} 缺失`)
    if (!op) continue
    check(!op.responses?.['200'], `B3 收口 PUT ${path} 不得再声明 200`)
    check(
      Boolean(op.responses?.['410']) && refsError(op.responses?.['410']),
      `B3 收口 PUT ${path} 必须声明 410 且引用 Error`,
    )
    check(
      Boolean(op.responses?.['503']) && refsError(op.responses?.['503']),
      `B3 收口 PUT ${path} 必须声明写栅栏 503 且引用 Error`,
    )
    check(!hasRequiredIdem(op), `B3 收口 PUT ${path} 不得声明必填 Idempotency-Key`)
  }

  check(
    Boolean(shopPut?.responses?.['200']) &&
      Boolean(shopPut?.responses?.['410']) &&
      refsError(shopPut?.responses?.['410']) &&
      Boolean(shopPut?.responses?.['422']) &&
      Boolean(shopPut?.responses?.['403']) &&
      Boolean(shopPut?.responses?.['503']) &&
      refsError(shopPut?.responses?.['503']),
    'B3 PUT /admin/settings/shop 必须声明 200/403/410/422/503（410 与 503 引用 Error）',
  )
  check(hasParam(shopPut, 'Idempotency-Key'), 'B3 PUT /admin/settings/shop 须保留 Idempotency-Key header 声明')
  const shopPutBody = shopPut?.requestBody?.content?.['application/json']?.schema
  for (const field of ['group', 'values', 'confirm', 'current_password', 'clear']) {
    check(Boolean(shopPutBody?.properties?.[field]), `B3 PUT /admin/settings/shop 入参缺少字段 ${field}`)
  }
  check(
    doc?.components?.schemas?.ShopSettingsPaymentInput?.properties?.wechatpay_api_v3_key?.maxLength === 1024,
    'B3 ShopSettingsPaymentInput.wechatpay_api_v3_key maxLength 必须为 1024',
  )

  const NEW_SETTINGS_ENDPOINTS = [
    { path: '/admin/settings/state', method: 'get', okSchema: 'SettingsStateView', write: false },
    { path: '/admin/settings/drafts/{group}', method: 'get', okSchema: 'DraftDetailView', write: false },
    { path: '/admin/settings/drafts/{group}', method: 'put', okSchema: 'DraftView', write: true },
    { path: '/admin/settings/drafts/{group}/revisions', method: 'get', okSchema: 'GroupRevisionListView', write: false },
    { path: '/admin/settings/publish', method: 'post', okSchema: 'PublishResult', write: true },
    { path: '/admin/settings/drafts/{group}/discard', method: 'post', okSchema: 'DiscardResult', write: true },
    { path: '/admin/settings/drafts/{group}/rollback', method: 'post', okSchema: 'DraftView', write: true },
    { path: '/admin/settings/shop/revert-env', method: 'post', okSchema: 'RevertEnvResult', write: true },
    { path: '/admin/settings/reload', method: 'post', okSchema: 'ReloadResult', write: true },
    { path: '/admin/settings/capabilities', method: 'get', okSchema: 'CapabilityView', write: false },
  ]
  const newOperationIds = []
  for (const { path, method, okSchema, write } of NEW_SETTINGS_ENDPOINTS) {
    const label = `${method.toUpperCase()} ${path}`
    const op = doc?.paths?.[path]?.[method]
    check(Boolean(op), `配置中心新端点缺失：${label}`)
    if (!op) continue
    check(
      typeof op.operationId === 'string' && /^[a-z][A-Za-z0-9]*$/.test(op.operationId),
      `${label} 必须有 camelCase operationId`,
    )
    if (typeof op.operationId === 'string') newOperationIds.push(op.operationId)
    check(
      JSON.stringify(op.security) === JSON.stringify([{ pcSession: [] }]),
      `${label} security 必须为 [{ pcSession: [] }]`,
    )
    const okSchemaNode = op.responses?.['200']?.content?.['application/json']?.schema
    check(
      Boolean(okSchemaNode) && collectRefs(okSchemaNode).includes(`#/components/schemas/${okSchema}`),
      `${label} 200 必须引用 ${okSchema}`,
    )
    if (write) {
      const idemParam = (op.parameters ?? []).find(
        (param) => param?.name === 'Idempotency-Key' && param?.in === 'header',
      )
      check(
        idemParam?.required === true &&
          idemParam?.schema?.pattern === '^[A-Za-z0-9_-]{8,128}$',
        `${label} 必须声明 required 的 Idempotency-Key header（pattern ^[A-Za-z0-9_-]{8,128}$）`,
      )
      for (const status of ['401', '403', '409', '422', '429', '503']) {
        check(
          Boolean(op.responses?.[status]) && refsError(op.responses?.[status]),
          `${label} 必须声明 ${status} 且引用 Error`,
        )
      }
    } else {
      for (const status of ['401', '403']) {
        check(
          Boolean(op.responses?.[status]) && refsError(op.responses?.[status]),
          `${label} 必须声明 ${status} 且引用 Error`,
        )
      }
    }
    if (path.includes('{group}')) {
      const groupParam = (op.parameters ?? []).find(
        (param) => param?.name === 'group' && param?.in === 'path',
      )
      check(
        groupParam?.required === true &&
          sameSet(groupParam?.schema?.enum, ['payment', 'miniprogram', 'sun_code', 'map']),
        `${label} path 参数 group 必须为四组闭集且 required`,
      )
    }
  }
  check(
    newOperationIds.length === NEW_SETTINGS_ENDPOINTS.length &&
      new Set(newOperationIds).size === newOperationIds.length,
    `配置中心新端点 operationId 数量必须为 ${NEW_SETTINGS_ENDPOINTS.length} 且互不重复`,
  )
  const rollbackOkSchema =
    doc?.paths?.['/admin/settings/drafts/{group}/rollback']?.post?.responses?.['200']?.content
      ?.['application/json']?.schema
  check(
    Boolean(rollbackOkSchema?.properties?.missing_secret_fields) ||
      JSON.stringify(rollbackOkSchema ?? {}).includes('"missing_secret_fields"'),
    'E2-R 200 响应必须包含 missing_secret_fields',
  )

  const schemas = doc?.components?.schemas ?? {}
  const draftEnvelope = schemas.DraftEnvelope
  check(draftEnvelope?.additionalProperties === false, 'DraftEnvelope 必须 additionalProperties: false')
  check(
    sameSet(Object.keys(draftEnvelope?.properties ?? {}), [
      'expected_draft_revision',
      'expected_version',
      'confirm',
      'current_password',
      'values',
      'secrets',
      'clears',
      'attestations',
      'change_summary',
    ]),
    'DraftEnvelope properties 必须精确为 v4.0 九键',
  )
  for (const forbidden of ['previous', 'previous_clear', 'ttl_seconds', 'merchant_switch']) {
    check(
      !Object.prototype.hasOwnProperty.call(draftEnvelope?.properties ?? {}, forbidden),
      `DraftEnvelope 不得包含已删除字段 ${forbidden}`,
    )
  }
  for (const field of ['expected_draft_revision', 'confirm']) {
    check(draftEnvelope?.required?.includes(field), `DraftEnvelope.required 缺少 ${field}`)
  }

  const publishRequest = schemas.PublishRequest
  check(publishRequest?.additionalProperties === false, 'PublishRequest 必须 additionalProperties: false')
  for (const field of ['expected_version', 'confirm']) {
    check(publishRequest?.required?.includes(field), `PublishRequest.required 缺少 ${field}`)
  }
  check(
    !publishRequest?.required?.includes('draft_revisions'),
    'PublishRequest.draft_revisions 应为可选（R3.1.5）',
  )
  check(
    publishRequest?.properties?.draft_revisions?.additionalProperties?.type === 'integer' &&
      publishRequest?.properties?.draft_revisions?.additionalProperties?.format === 'int64' &&
      publishRequest?.properties?.groups?.minItems === 1 &&
      publishRequest?.properties?.groups?.maxItems === 2 &&
      publishRequest?.properties?.groups?.uniqueItems === true,
    'PublishRequest.groups/draft_revisions 约束不符合 v4.0',
  )

  for (const field of [
    'group',
    'draft_revision',
    'draft_dirty',
    'values',
    'secrets_state',
    'clears_pending',
    'updated_at',
  ]) {
    check(schemas.DraftView?.required?.includes(field), `DraftView.required 缺少 ${field}`)
  }

  const discardRequest = schemas.DiscardRequest
  check(
    discardRequest?.additionalProperties === false &&
      sameSet(Object.keys(discardRequest?.properties ?? {}), [
        'expected_draft_revision',
        'expected_version',
        'confirm',
        'current_password',
      ]) &&
      sameSet(discardRequest?.required, [
        'expected_draft_revision',
        'expected_version',
        'confirm',
      ]),
    'DiscardRequest 必须为严格四键闭集且 required 三键正确',
  )

  const rollbackRequest = schemas.RollbackCreateRequest
  check(
    rollbackRequest?.additionalProperties === false &&
      sameSet(Object.keys(rollbackRequest?.properties ?? {}), [
        'target_revision_no',
        'target_config_version',
        'reason',
        'expected_draft_revision',
        'expected_version',
        'confirm',
        'current_password',
      ]) &&
      sameSet(rollbackRequest?.required, ['reason', 'expected_draft_revision', 'confirm']),
    'RollbackCreateRequest 必须为严格七键闭集且 required 正确',
  )

  const revertEnvRequest = schemas.RevertEnvRequest
  const revertEnvKeys = ['expected_version', 'reason_code', 'confirm', 'current_password']
  check(
    revertEnvRequest?.additionalProperties === false &&
      sameSet(Object.keys(revertEnvRequest?.properties ?? {}), revertEnvKeys) &&
      sameSet(revertEnvRequest?.required, revertEnvKeys),
    'RevertEnvRequest 必须为 additionalProperties:false 且 required/properties 恰四键',
  )
  for (const forbidden of ['group', 'idempotency_key', 'reason', 'values']) {
    check(
      !Object.prototype.hasOwnProperty.call(revertEnvRequest?.properties ?? {}, forbidden),
      `RevertEnvRequest 不得包含字段 ${forbidden}`,
    )
  }
  check(
    sameSet(revertEnvRequest?.properties?.reason_code?.enum, ['rollback_image', 'drill', 'emergency']),
    'RevertEnvRequest.reason_code 必须为 rollback_image/drill/emergency 闭集',
  )
  const revertEnvResult = schemas.RevertEnvResult
  check(
    sameSet(revertEnvResult?.required, [
      'config_version',
      'payment_source_mode',
      'online_pay_enabled',
      'active_revision',
    ]) &&
      sameSet(revertEnvResult?.properties?.payment_source_mode?.enum, ['env']) &&
      Array.isArray(revertEnvResult?.properties?.online_pay_enabled?.enum) &&
      revertEnvResult.properties.online_pay_enabled.enum.length === 1 &&
      revertEnvResult.properties.online_pay_enabled.enum[0] === false,
    'RevertEnvResult 四必填字段及 env/false 常量约束不符',
  )
  check(
    sameSet(schemas.ReloadResult?.required, ['config_version', 'reloaded']) &&
      schemas.ReloadResult?.properties?.reloaded?.type === 'boolean',
    'ReloadResult 必须含 config_version/reloaded 必填',
  )
  check(
    schemas.SettingsStateView?.additionalProperties !== false &&
      [
        'config_version',
        'payment_source_mode',
        'fence_mode',
        'groups',
        'shop',
        'trade',
        'miniprogram',
        'map',
        'payment',
      ].every((key) => schemas.SettingsStateView?.required?.includes(key)) &&
      schemas.CapabilityView?.additionalProperties !== false &&
      ['config_version', 'source_mode', 'capabilities', 'callback_urls', 'sun_code_ttl_seconds'].every(
        (key) => schemas.CapabilityView?.required?.includes(key),
      ) &&
      ['wechat_login_v4a_ready', 'sun_code_ready', 'payment_ready'].every((key) =>
        Boolean(schemas.CapabilityView?.properties?.capabilities?.properties?.[key]),
      ),
    'SettingsStateView / CapabilityView 顶层字段与约束不符 v4.0',
  )

  const ATTESTATION_ENUM = [
    'appid_namespace_warning_confirmed',
    'appsecret_corotation_confirmed',
    'external_checklist_confirmed',
    'merchant_identity_initial_bind_confirmed',
    'trial_warning_confirmed',
  ]
  const stateView = schemas.SettingsStateView
  const capView = schemas.CapabilityView
  const pkItem = stateView?.properties?.payment?.properties?.platform_keys?.items
  check(
    ['sun_code', 'environment', 'required_attestations'].every((key) =>
      stateView?.required?.includes(key),
    ) &&
      sameSet(stateView?.properties?.environment?.enum, ['production', 'development']) &&
      sameSet(stateView?.properties?.required_attestations?.items?.enum, ATTESTATION_ENUM) &&
      ['sun_code_width', 'line_color', 'is_hyaline', 'env_version'].every((key) =>
        Boolean(stateView?.properties?.sun_code?.properties?.[key]),
      ) &&
      pkItem?.properties?.public_key_pem?.type === 'string' &&
      pkItem?.required?.includes('public_key_pem'),
    'E1 读缺口守卫：必须含 sun_code/environment/required_attestations 与 platform_keys.public_key_pem',
  )
  check(
    ['environment', 'required_attestations'].every((key) => capView?.required?.includes(key)) &&
      sameSet(capView?.properties?.environment?.enum, ['production', 'development']) &&
      sameSet(capView?.properties?.required_attestations?.items?.enum, ATTESTATION_ENUM),
    'E7 读缺口守卫：必须含 environment 与闭集 required_attestations',
  )
  const draftDetail = schemas.DraftDetailView
  check(
    [
      'group',
      'draft_revision',
      'active_revision',
      'draft_dirty',
      'values',
      'active_values',
      'effective_values',
      'secrets_state',
      'clears_pending',
      'updated_at',
    ].every((key) => draftDetail?.required?.includes(key)) &&
      draftDetail?.properties?.secrets_state?.items?.$ref ===
        '#/components/schemas/DraftSecretState',
    'DraftDetailView 草稿恢复与差异字段不完整',
  )
  const revList = schemas.GroupRevisionListView
  const revItem = schemas.GroupRevisionItem
  check(
    revList?.required?.includes('items') &&
      revList?.properties?.items?.items?.$ref === '#/components/schemas/GroupRevisionItem' &&
      ['revision_no', 'config_version', 'created_at', 'active'].every((key) =>
        revItem?.required?.includes(key),
      ) &&
      !Object.prototype.hasOwnProperty.call(revItem?.properties ?? {}, 'payload'),
    'GroupRevisionListView / GroupRevisionItem 必须含 revision_no/config_version 且不下发原始 payload',
  )

  const errorSchema = doc?.components?.schemas?.Error
  check(
    JSON.stringify(errorSchema?.required) === JSON.stringify(['code', 'message', 'request_id']),
    'Error.required 必须原样保持 [code, message, request_id]',
  )
  for (const field of ['current_version', 'current_draft_revision']) {
    check(
      errorSchema?.properties?.[field]?.type === 'integer' &&
        errorSchema?.properties?.[field]?.format === 'int64',
      `Error.${field} 必须为可选 integer/int64`,
    )
  }
  const errorCodes = Array.isArray(errorSchema?.properties?.code?.enum)
    ? errorSchema.properties.code.enum
    : []
  const V4_NEW_ERROR_CODES = [
    'AUTH_MINI_CODE_INVALID',
    'PAYMENT_CALLBACK_SIGNATURE_INVALID',
    'CUSTOMER_NOT_APPROVED',
    'CUSTOMER_PAY_DISABLED',
    'AUTH_MINI_PHONE_LOGIN_DISABLED',
    'INVITE_NOT_FOUND',
    'INVITE_SCENE_INVALID',
    'SETTINGS_LEGACY_WRITE_REMOVED',
    'REQUEST_FIELD_UNKNOWN',
    'CUSTOMER_PROFILE_INCOMPLETE',
    'PAYMENT_OPENID_NOT_BOUND',
    'PAYMENT_CONFIG_INCOMPLETE',
    'PAYMENT_CAPABILITY_NOT_READY',
    'CALLBACK_URL_NOT_CANONICAL',
    'ATTESTATION_INVALID',
    'PLATFORM_KEY_INVALID',
    'PLATFORM_KEY_CONFLICT',
    'RETIRE_WINDOW_CONFIRM_REQUIRED',
    'RETIRE_WINDOW_OUT_OF_RANGE',
    'SSRF_BLOCKED',
    'PAYMENT_CALLBACK_PAYLOAD_INVALID',
    'PAYMENT_CALLBACK_IDENTITY_MISMATCH',
    'CONFIG_VERSION_CONFLICT',
    'DRAFT_REVISION_CONFLICT',
    'PAYMENT_MERCHANT_IDENTITY_LOCKED',
    'PAYMENT_IDENTITY_BINDING_CONFLICT',
    'SUN_CODE_UNAVAILABLE',
    'SETTINGS_WRITE_FENCE_ACTIVE',
  ]
  for (const code of V4_NEW_ERROR_CODES) {
    check(errorCodes.includes(code), `Error.code.enum 缺少 v4.0 新错误码 ${code}`)
  }
  check(new Set(errorCodes).size === errorCodes.length, 'Error.code.enum 不得有重复项')
  for (const deprecated of [
    'PASSWORD_INCORRECT',
    'PAYMENT_MERCHANT_SWITCH_BLOCKED',
    'UNKNOWN_ATTESTATION',
    'ATTESTATION_REQUIRED',
    'ACCOUNT_DISABLED',
    'PAYMENT_LOCK_BUSY',
  ]) {
    check(!errorCodes.includes(deprecated), `Error.code.enum 不得包含已废弃错误码 ${deprecated}`)
  }
  // `*_masked` 字段必须说明 configured=true 且 masked=null 的含义（旧钥缺失降级）。
  const maskedFields = [
    ['ShopSettingsPayment', 'wechatpay_api_v3_key_masked'],
    ['MiniprogramSettings', 'app_secret_masked'],
    ['MapSettings', 'amap_key_masked'],
    ['MapSettings', 'amap_security_code_masked'],
  ]
  for (const [schema, field] of maskedFields) {
    const desc = doc?.components?.schemas?.[schema]?.properties?.[field]?.description
    check(
      typeof desc === 'string' && desc.includes('configured=true') && desc.includes('masked=null'),
      `B3 契约 ${schema}.${field} 说明缺少「configured=true 且 masked=null 表示密文存在但当前密钥环无法解密」`,
    )
  }
  // notify_url 字段注明仅 https://。
  for (const [schema, field] of [
    ['ShopSettingsPayment', 'notify_url'],
    ['ShopSettingsPaymentInput', 'notify_url'],
  ]) {
    const desc = doc?.components?.schemas?.[schema]?.properties?.[field]?.description
    check(
      typeof desc === 'string' && desc.includes('https://'),
      `B3 契约 ${schema}.${field} 未注明仅允许 https://`,
    )
  }
}

// ---------- 3p. B3/S10 协议管理（0026：/admin/agreements* + 小程序 GET /agreements/{code} + agreement.manage） ----------
{
  const AGREEMENT_PATHS = [
    '/agreements/{code}',
    '/admin/agreements',
    '/admin/agreements/{code}',
    '/admin/agreements/{code}/versions',
    '/admin/agreements/{code}/versions/{version_no}',
    '/admin/agreements/{code}/versions/{version_no}/publish',
    '/admin/agreements/{code}/versions/{version_no}/offline',
  ]
  for (const path of AGREEMENT_PATHS) {
    check(raw.includes(`\n  ${path}:\n`), `缺少 B3 协议端点 ${path}（R10 契约先行）`)
  }
  for (const marker of [
    'agreement.manage',
    'agreement.version_created',
    'agreement.published',
    'agreement.offlined',
    '迁移不回填',
    'BOOTSTRAP_GRANTABLE_PERMISSIONS',
    '仅含 Staff 身份',
    'sanitize_detail_html',
    'sanitize_detail_html_readonly',
    'ux_agreement_published',
    '仅 `status`/`published_at` 可写，正文与标题不可改',
    'current_status="exists"',
    '409 拒绝不写审计',
    'SHA-256',
    '清洗后正文',
    'Cache-Control',
    'ETag',
    '公开表示的版本元数据 + 正文',
    'If-None-Match',
    'draft`/`published`/`archived`',
  ]) {
    check(raw.includes(marker), `B3 协议契约缺少口径标记 ${marker}`)
  }
  check(
    !raw.includes('current_status="changed"') && !raw.includes('current_status: changed'),
    'B3 协议契约不得出现不可达的 current_status=changed',
  )
  for (const field of [
    'version_id',
    'code',
    'version_no',
    'title',
    'content_html',
    'status',
    'published_at',
    'created_at',
  ]) {
    check(
      schemaProperties('AgreementVersion').has(field),
      `B3 契约 schema AgreementVersion 缺少字段 ${field}`,
    )
  }
  for (const field of ['code', 'name', 'version_no', 'title', 'content_html', 'published_at']) {
    check(
      schemaProperties('PublicAgreement').has(field),
      `B3 契约 schema PublicAgreement 缺少字段 ${field}`,
    )
  }
  const publicGet = doc?.paths?.['/agreements/{code}']?.get
  check(Boolean(publicGet), 'B3 GET /agreements/{code} 缺失')
  if (publicGet) {
    check(
      Array.isArray(publicGet.security) && publicGet.security.length === 0,
      'B3 GET /agreements/{code} 必须匿名可读（security: []）',
    )
    const okSchema =
      publicGet.responses?.['200']?.content?.['application/json']?.schema
    check(
      okSchema?.$ref === '#/components/schemas/PublicAgreement',
      'B3 GET /agreements/{code} 响应必须引用 PublicAgreement（只含当前生效版本）',
    )
    check(
      Boolean(publicGet.responses?.['404']),
      'B3 GET /agreements/{code} 未声明无生效版本 404',
    )
    check(
      Boolean(publicGet.responses?.['304']),
      'B3 GET /agreements/{code} 未声明 If-None-Match 304',
    )
  }
  const adminList = doc?.paths?.['/admin/agreements']?.get
  check(Boolean(adminList), 'B3 GET /admin/agreements 缺失')
  const versionsPost = doc?.paths?.['/admin/agreements/{code}/versions']?.post
  check(Boolean(versionsPost), 'B3 POST /admin/agreements/{code}/versions 缺失')
  if (versionsPost) {
    check(
      Boolean(versionsPost.responses?.['201']),
      'B3 POST /admin/agreements/{code}/versions 未声明 201',
    )
    check(
      Boolean(versionsPost.responses?.['409']),
      'B3 POST /admin/agreements/{code}/versions 未声明 409（current_status="exists"）',
    )
    const bodySchema = versionsPost.requestBody?.content?.['application/json']?.schema
    check(
      Boolean(bodySchema?.properties?.title) && Boolean(bodySchema?.properties?.content_html),
      'B3 POST /admin/agreements/{code}/versions 入参缺少 title/content_html',
    )
  }
  const publish = doc?.paths?.['/admin/agreements/{code}/versions/{version_no}/publish']?.post
  const offline = doc?.paths?.['/admin/agreements/{code}/versions/{version_no}/offline']?.post
  check(Boolean(publish) && Boolean(offline), 'B3 协议发布/下线端点缺失')
  for (const [label, op] of [['publish', publish], ['offline', offline]]) {
    if (!op) continue
    check(Boolean(op.responses?.['403']), `B3 协议 ${label} 未声明 403`)
    check(Boolean(op.responses?.['404']), `B3 协议 ${label} 未声明 404`)
    check(Boolean(op.responses?.['409']), `B3 协议 ${label} 未声明 409`)
  }
}

// ---------- 3q. B3/S9 视频素材与素材分组（0027：/admin/material-groups* + material.manage） ----------
{
  const S9_PATHS = [
    '/admin/material-groups',
    '/admin/material-groups/{id}',
    '/admin/materials',
    '/admin/materials/{material_id}',
  ]
  for (const path of S9_PATHS) {
    check(raw.includes(`\n  ${path}:\n`), `缺少 B3/S9 素材端点 ${path}（R10 契约先行）`)
  }
  for (const marker of [
    'material.manage',
    'material.created',
    'material.updated',
    'material.deleted',
    'material_group.created',
    'material_group.updated',
    'material_group.deleted',
    'video/*',
    'video/mp4',
    '仅解绑',
    '不删素材',
    '路径穿越',
    '控制字符',
    'storage_key',
    '不记完整 URL',
    'group_id',
    'ungrouped',
    'MaterialGroup',
    'material_count',
  ]) {
    check(raw.includes(marker), `B3/S9 素材契约缺少口径标记 ${marker}`)
  }
  check(
    raw.includes('kind: { type: string, enum: [image, video, file] }'),
    'B3/S9 Material.kind 必须为 image/video/file 闭集',
  )
  const groupsGet = doc?.paths?.['/admin/material-groups']?.get
  const groupsPost = doc?.paths?.['/admin/material-groups']?.post
  check(Boolean(groupsGet) && Boolean(groupsPost), 'B3/S9 /admin/material-groups 必须支持 GET/POST')
  if (groupsGet) {
    const params = new Set((groupsGet.parameters ?? []).map((p) => p.name ?? p.$ref))
    for (const param of ['page', 'page_size']) {
      check(params.has(param), `B3/S9 GET /admin/material-groups 缺少查询参数 ${param}`)
    }
  }
  check(Boolean(groupsPost?.responses?.['201']), 'B3/S9 POST /admin/material-groups 未声明 201')
  const groupItem = doc?.paths?.['/admin/material-groups/{id}']
  check(
    Boolean(groupItem?.put) && Boolean(groupItem?.delete),
    'B3/S9 /admin/material-groups/{id} 必须支持 PUT/DELETE',
  )
  check(
    Boolean(groupItem?.delete?.responses?.['204']),
    'B3/S9 DELETE /admin/material-groups/{id} 未声明 204',
  )
  const materialsGet = doc?.paths?.['/admin/materials']?.get
  if (materialsGet) {
    const params = new Set((materialsGet.parameters ?? []).map((p) => p.name ?? p.$ref))
    for (const param of ['kind', 'group_id', 'ungrouped', 'page', 'page_size']) {
      check(params.has(param), `B3/S9 GET /admin/materials 缺少查询参数 ${param}`)
    }
  }
  const materialsPost = doc?.paths?.['/admin/materials']?.post
  if (materialsPost) {
    const params = new Set((materialsPost.parameters ?? []).map((p) => p.name ?? p.$ref))
    check(params.has('group_id'), 'B3/S9 POST /admin/materials 缺少查询参数 group_id')
    check(params.has('IdempotencyKey') || params.has('#/components/parameters/IdempotencyKey'), 'B3/S9 POST /admin/materials 缺少 Idempotency-Key')
  }
  const materialPut = doc?.paths?.['/admin/materials/{material_id}']?.put
  const putGroupId = materialPut?.requestBody?.content?.['application/json']?.schema?.properties?.group_id
  check(
    Boolean(putGroupId) && Array.isArray(putGroupId.type) && putGroupId.type.includes('null'),
    'B3/S9 PUT /admin/materials/{material_id} 入参 group_id 必须可空',
  )
  const materialSchema = doc?.components?.schemas?.Material
  const materialRequired = new Set(materialSchema?.required ?? [])
  for (const field of ['group_id', 'kind', 'mime']) {
    check(materialRequired.has(field), `B3/S9 Material 缺少必填字段 ${field}`)
  }
  check(
    Array.isArray(materialSchema?.properties?.kind?.enum)
      && materialSchema.properties.kind.enum.includes('video'),
    'B3/S9 Material.kind 缺少 video',
  )
  check(
    Array.isArray(materialSchema?.properties?.mime?.enum)
      && materialSchema.properties.mime.enum.some((mime) => String(mime).startsWith('video/')),
    'B3/S9 Material.mime 缺少 video/*',
  )
  const groupSchema = doc?.components?.schemas?.MaterialGroup
  check(Boolean(groupSchema), 'B3/S9 契约缺少 schema MaterialGroup')
  if (groupSchema) {
    for (const field of ['group_id', 'id', 'name', 'sort_no', 'material_count', 'created_by', 'created_at']) {
      check(
        new RegExp(`^ +${field}:`, 'm').test(raw.slice(raw.indexOf('\n    MaterialGroup:\n'))),
        `B3/S9 契约 schema MaterialGroup 缺少字段 ${field}`,
      )
    }
  }
}

// ---------- 3r. B3/S13 手工入库单（0028：/admin/manual-stock-ins*） ----------
{
  const S13_PATHS = [
    '/admin/manual-stock-ins',
    '/admin/manual-stock-ins/{doc_no}',
    '/admin/manual-stock-ins/{doc_no}/confirm',
  ]
  for (const path of S13_PATHS) {
    check(raw.includes(`\n  ${path}:\n`), `缺少 B3/S13 手工入库端点 ${path}（R10 契约先行）`)
  }
  for (const marker of [
    'manual_stock_in.created',
    'manual_stock_in.confirmed',
    'stock.operate',
    'purchase.view',
    'S13 不新增授权项',
    'next_document_no',
    'IDEMPOTENCY_KEY_REUSED',
    'RECEIPT_ALREADY_CONFIRMED',
    'current_status="confirmed"',
    '不进供应商往来',
    'purchase_receipts',
    '缺一为 null',
    'cost.view',
    'can_view_cost',
    'ManualStockIn',
    'amount_cent = qty_base × unit_cost_cent',
    'Idempotency-Key',
    'SQLSTATE 22003',
    'VALIDATION_FAILED',
    'U+0000',
    '100000000',
    '1000000000000',
    'on_hand',
    '按当前会话重读',
  ]) {
    check(raw.includes(marker), `B3/S13 手工入库契约缺少口径标记 ${marker}`)
  }
  const listGet = doc?.paths?.['/admin/manual-stock-ins']?.get
  const createPost = doc?.paths?.['/admin/manual-stock-ins']?.post
  check(Boolean(listGet) && Boolean(createPost), 'B3/S13 /admin/manual-stock-ins 必须支持 GET/POST')
  if (listGet) {
    const params = new Set((listGet.parameters ?? []).map((p) => p.name ?? p.$ref))
    for (const param of ['warehouse_id', 'status', 'date_from', 'date_to', 'page', 'page_size']) {
      check(params.has(param), `B3/S13 GET /admin/manual-stock-ins 缺少查询参数 ${param}`)
    }
  }
  if (createPost) {
    const params = new Set((createPost.parameters ?? []).map((p) => p.name ?? p.$ref))
    check(
      params.has('IdempotencyKey') || params.has('#/components/parameters/IdempotencyKey'),
      'B3/S13 POST /admin/manual-stock-ins 缺少 Idempotency-Key',
    )
    check(Boolean(createPost.responses?.['201']), 'B3/S13 POST /admin/manual-stock-ins 未声明 201')
    check(Boolean(createPost.responses?.['200']), 'B3/S13 POST /admin/manual-stock-ins 未声明幂等重放 200')
    check(Boolean(createPost.responses?.['422']), 'B3/S13 POST /admin/manual-stock-ins 未声明 422')
    const itemSchema =
      createPost.requestBody?.content?.['application/json']?.schema?.properties?.items?.items
    check(
      Array.isArray(itemSchema?.required) && itemSchema.required.includes('unit_cost_cent'),
      'B3/S13 POST /admin/manual-stock-ins 明细入参必须要求 unit_cost_cent',
    )
    check(
      itemSchema?.properties?.qty_base?.maximum === 100000000,
      'B3/S13 POST /admin/manual-stock-ins qty_base 必须声明 maximum=100000000',
    )
    check(
      itemSchema?.properties?.unit_cost_cent?.maximum === 100000000,
      'B3/S13 POST /admin/manual-stock-ins unit_cost_cent 必须声明 maximum=100000000',
    )
  }
  const detailGet = doc?.paths?.['/admin/manual-stock-ins/{doc_no}']?.get
  check(Boolean(detailGet), 'B3/S13 GET /admin/manual-stock-ins/{doc_no} 缺失')
  if (detailGet) {
    check(Boolean(detailGet.responses?.['404']), 'B3/S13 手工入库详情未声明 404')
  }
  const confirmPost = doc?.paths?.['/admin/manual-stock-ins/{doc_no}/confirm']?.post
  check(Boolean(confirmPost), 'B3/S13 POST /admin/manual-stock-ins/{doc_no}/confirm 缺失')
  if (confirmPost) {
    const params = new Set((confirmPost.parameters ?? []).map((p) => p.name ?? p.$ref))
    check(
      params.has('IdempotencyKey') || params.has('#/components/parameters/IdempotencyKey'),
      'B3/S13 手工入库确认缺少 Idempotency-Key',
    )
    check(Boolean(confirmPost.responses?.['409']), 'B3/S13 手工入库确认未声明 409')
    check(Boolean(confirmPost.responses?.['200']), 'B3/S13 手工入库确认未声明 200')
  }
  for (const [label, op] of [['detail', detailGet], ['confirm', confirmPost]]) {
    const docParam = (op?.parameters ?? []).find((p) => p.name === 'doc_no')
    check(
      String(docParam?.schema?.pattern ?? '').includes('^SG[0-9]{12,14}$'),
      `B3/S13 手工入库 ${label} doc_no 必须声明格式预检 pattern`,
    )
  }
  for (const path of S13_PATHS) {
    check(
      !doc?.paths?.[path]?.delete,
      `B3/S13 手工入库端点 ${path} 不得声明 DELETE（S13 无删除/作废端点）`,
    )
  }
  const orderSchema = doc?.components?.schemas?.ManualStockIn
  check(Boolean(orderSchema), 'B3/S13 契约缺少 schema ManualStockIn')
  if (orderSchema) {
    for (const field of [
      'id',
      'doc_no',
      'warehouse_id',
      'business_date',
      'status',
      'total_qty_base',
      'total_cost_cent',
      'remark',
      'confirmed_by',
      'confirmed_at',
      'version',
      'items',
    ]) {
      check(
        schemaProperties('ManualStockIn').has(field),
        `B3/S13 契约 schema ManualStockIn 缺少字段 ${field}`,
      )
    }
    check(
      Array.isArray(orderSchema.properties?.status?.enum)
        && orderSchema.properties.status.enum.includes('draft')
        && orderSchema.properties.status.enum.includes('confirmed'),
      'B3/S13 ManualStockIn.status 必须为 draft/confirmed 闭集',
    )
    const totalCost = orderSchema.properties?.total_cost_cent
    check(
      Array.isArray(totalCost?.type) && totalCost.type.includes('null'),
      'B3/S13 ManualStockIn.total_cost_cent 必须可空（成本双条件缺一置 null）',
    )
    const itemProps = orderSchema.properties?.items?.items?.properties
    check(
      Boolean(itemProps?.unit_cost_cent) && Boolean(itemProps?.amount_cent),
      'B3/S13 ManualStockInItem 缺少 unit_cost_cent/amount_cent',
    )
    check(
      Array.isArray(itemProps?.unit_cost_cent?.type) && itemProps.unit_cost_cent.type.includes('null'),
      'B3/S13 ManualStockInItem.unit_cost_cent 必须可空（成本双条件缺一置 null）',
    )
  }
}

// ---------- 3s. B3/S17 导出类型扩集（0029：9 类 + order_selected） ----------
{
  const exportTypes = [
    'daily_orders',
    'daily_stock',
    'order',
    'order_selected',
    'reconciliation_customers',
    'reconciliation_suppliers',
    'variance_register',
    'sales_receipts',
    'recovery_records',
  ]
  const exportEnum = `export_type: { type: string, enum: [${exportTypes.join(', ')}] }`
  const occurrences = raw.split(exportEnum).length - 1
  check(
    occurrences >= 2,
    `B3/S17 export_type 闭集 9 类必须在 POST/ExportJob 声明（实际 ${occurrences} 处）`,
  )
  const listTypeParam = (doc?.paths?.['/admin/export-jobs']?.get?.parameters ?? []).find(
    (param) => param.name === 'export_type',
  )
  check(
    Array.isArray(listTypeParam?.schema?.enum)
      && exportTypes.every((type) => listTypeParam.schema.enum.includes(type)),
    'B3/S17 GET /admin/export-jobs 的 export_type 查询参数必须为 9 类闭集',
  )
  const createBodyType =
    doc?.paths?.['/admin/export-jobs']?.post?.requestBody?.content?.['application/json']?.schema
      ?.properties?.export_type
  check(
    Array.isArray(createBodyType?.enum)
      && exportTypes.every((type) => createBodyType.enum.includes(type)),
    'B3/S17 POST /admin/export-jobs 的 export_type 必须为 9 类闭集',
  )
  const jobSchemaType = doc?.components?.schemas?.ExportJob?.properties?.export_type
  check(
    Array.isArray(jobSchemaType?.enum)
      && exportTypes.every((type) => jobSchemaType.enum.includes(type)),
    'B3/S17 ExportJob.export_type 必须为 9 类闭集',
  )
  for (const path of [
    '/admin/orders/export',
    '/admin/reconciliations/customers/export',
    '/admin/reconciliations/suppliers/export',
  ]) {
    check(
      !raw.includes(path),
      `B6 下线收口：旧同步导出路径 ${path} 必须净删除（契约路径与引用均不得残留）`,
    )
  }
  for (const path of [
    '/admin/commission/settlements/export',
    '/admin/delivery-fee/settlements/export',
  ]) {
    check(
      raw.includes(`\n  ${path}:\n`),
      `B6 保留口径：P1-1 拍板保留的同步导出路径 ${path} 不得删除`,
    )
  }
  const filtersSchema = doc?.components?.schemas?.ExportJobFilters
  check(Boolean(filtersSchema), 'B3/S17 契约缺少 ExportJobFilters')
  if (filtersSchema) {
    check(
      filtersSchema.properties?.ids?.maxItems === 200,
      'B3/S17 ExportJobFilters.ids 必须声明 maxItems=200',
    )
    for (const field of [
      'order_no',
      'placed_from',
      'placed_to',
      'company',
      'phone',
      'salesperson_id',
      'payment_method',
      'status',
      'print_status',
      'cod_overdue',
      'ids',
      'subject_id',
      'period_start',
      'period_end',
      'supplier_id',
      'from',
      'to',
      'kind',
      'transfer_no',
      'customer_id',
      'settlement_id',
      'order_id',
      'method',
      'recovery_product_id',
    ]) {
      check(
        Boolean(filtersSchema.properties?.[field]),
        `B3/S17 ExportJobFilters 缺少来源端点参数 ${field}`,
      )
    }
  }
  for (const marker of [
    'order_selected',
    'reconciliation_customers',
    'reconciliation_suppliers',
    'variance_register',
    'sales_receipts',
    'recovery_records',
    '原样映射',
    'field=ids',
    'worker 无会话不重判权限',
    '不落成本明文',
    'export.downloaded',
    '不按仓库范围过滤',
    'B6',
    'GET /admin/reports/daily-orders',
    'GET /admin/orders',
    'GET /admin/reconciliations/customers',
    'GET /admin/reconciliations/suppliers',
    'GET /admin/finance/variance-register',
    'GET /admin/finance/sales-receipts',
    'GET /admin/finance/recovery-records',
  ]) {
    check(raw.includes(marker), `B3/S17 0029 契约缺少口径标记 ${marker}`)
  }
}

// ---------- 3t. MP-B3 小程序后端接口（无迁移段：B-01/02/04/05/06/07/08/12/13/15/16） ----------
{
  const MP_B3_PATHS = [
    '/coupons',
    '/salesman/performance',
    '/couriers/me/cash-collections',
    '/delivery-tasks/{task_no}/pool-detail',
    '/shop-info',
  ]
  for (const path of MP_B3_PATHS) {
    check(raw.includes(`\n  ${path}:\n`), `缺少 MP-B3 端点 ${path}（R10 契约先行）`)
  }
  const sorted = (iter) => [...iter].sort()
  const sameSet = (a, b) => JSON.stringify(sorted(a)) === JSON.stringify(sorted(b))
  const typeOf = (schema) => {
    if (!schema) return null
    return Array.isArray(schema.type) ? sorted(schema.type) : schema.type ?? null
  }
  const expectTypes = (schema, expected, label) => {
    check(Boolean(schema), `MP-B3 ${label} 缺失`)
    if (!schema) return
    const actual = typeOf(schema)
    const want = Array.isArray(expected) ? sorted(expected) : expected
    check(
      JSON.stringify(actual) === JSON.stringify(want),
      `MP-B3 ${label} 类型必须为 ${JSON.stringify(want)}，实际 ${JSON.stringify(actual)}`,
    )
  }
  const expectExactProps = (name, fields) => {
    check(
      sameSet(schemaProperties(name), fields),
      `MP-B3 schema ${name} 字段集合必须精确为 ${sorted(fields).join(',')}`,
    )
  }
  const expectExactRequired = (schema, fields, label) => {
    const required = Array.isArray(schema?.required) ? schema.required : []
    check(
      sameSet(required, fields),
      `MP-B3 ${label}.required 必须精确为 ${sorted(fields).join(',')}（实际 ${sorted(required).join(',')}）`,
    )
  }
  const collectPropertyNames = (node, out = new Set(), seen = new Set()) => {
    if (!node || typeof node !== 'object' || seen.has(node)) return out
    seen.add(node)
    if (Array.isArray(node)) {
      node.forEach((item) => collectPropertyNames(item, out, seen))
      return out
    }
    // 解析本地 `$ref`（带 visited 防环）；只允许纯 schema 名，子路径/悬空一律报错。
    if (typeof node.$ref === 'string') {
      const match = node.$ref.match(/^#\/components\/schemas\/([A-Za-z0-9_]+)$/)
      if (!match) {
        check(false, `MP-B3 仅允许本地纯 schema 名 $ref，禁止子路径/外部引用：${node.$ref}`)
      } else {
        const target = doc?.components?.schemas?.[match[1]]
        if (!target) {
          check(false, `MP-B3 $ref 指向不存在的 schema：${node.$ref}`)
        } else {
          collectPropertyNames(target, out, seen)
        }
      }
    }
    if (node.properties && typeof node.properties === 'object') {
      for (const [key, value] of Object.entries(node.properties)) {
        out.add(key)
        collectPropertyNames(value, out, seen)
      }
    }
    // patternProperties 若被允许也必须递归收集，避免通过正则键漏检隐藏字段/成本字段。
    if (node.patternProperties && typeof node.patternProperties === 'object') {
      for (const [pattern, value] of Object.entries(node.patternProperties)) {
        out.add(pattern)
        collectPropertyNames(value, out, seen)
      }
    }
    for (const key of ['items', 'additionalProperties']) {
      if (node[key] && typeof node[key] === 'object') collectPropertyNames(node[key], out, seen)
    }
    for (const key of ['allOf', 'anyOf', 'oneOf']) {
      if (Array.isArray(node[key])) collectPropertyNames(node[key], out, seen)
    }
    return out
  }
  const forbiddenCostFields = [
    'estimated_delivery_fee_cent',
    'estimated_delivery_fee',
    'estimated_cost',
    'estimated_cost_cent',
    'cost_price',
    'cost_price_cent',
    'delivery_fee',
    'delivery_fee_cent',
    'delivery_cost',
    'delivery_cost_cent',
    'line_delivery_fee',
    'line_delivery_fee_cent',
    'line_delivery_cost',
    'line_delivery_cost_cent',
    'unit_delivery_fee',
    'unit_delivery_fee_cent',
    'unit_delivery_cost',
    'unit_delivery_cost_cent',
    'unit_cost',
    'unit_cost_cent',
    'cost_amount',
    'courier_cost',
    'courier_cost_cent',
    'gross_profit',
    'gross_profit_cent',
    'margin',
    'margin_cent',
    'cost_visible',
    'cost_value',
    'total_cost',
    'total_cost_cent',
    'line_cost',
    'line_cost_cent',
    'cost_total',
    'total_delivery_cost',
    'total_delivery_cost_cent',
    'total_delivery_fee',
    'total_delivery_fee_cent',
  ]
  const assertNoCostFields = (schema, label) => {
    const names = collectPropertyNames(schema)
    for (const field of forbiddenCostFields) {
      check(!names.has(field), `MP-B3 ${label} 不得出现成本/配送费字段 ${field}`)
    }
  }
  // 闭集/受审 schema 的 $ref 策略：禁止子路径与悬空引用；禁止在同级对象上并挂 $ref
  // （否则精确键集只检查本地 properties，可由 $ref 目标偷偷注入成本字段）。
  const assertRefsStrictAndClosed = (node, label, seen = new Set(), path = label) => {
    if (!node || typeof node !== 'object' || seen.has(node)) return
    seen.add(node)
    if (Array.isArray(node)) {
      node.forEach((item, index) =>
        assertRefsStrictAndClosed(item, label, seen, `${path}[${index}]`),
      )
      return
    }
    for (const key of ['oneOf', 'anyOf', 'allOf']) {
      if (Object.prototype.hasOwnProperty.call(node, key)) {
        check(
          false,
          `MP-B3 ${path} 禁止组合关键字 ${key}（防绕过闭集/脱敏/成本守卫）`,
        )
      }
    }
    if (Object.prototype.hasOwnProperty.call(node, 'patternProperties')) {
      check(
        false,
        `MP-B3 ${path} 禁止 patternProperties（根级/任意嵌套均不得出现，防绕过 additionalProperties:false 夹带字段）`,
      )
    }
    if (typeof node.$ref === 'string') {
      const match = node.$ref.match(/^#\/components\/schemas\/([A-Za-z0-9_]+)$/)
      if (!match) {
        check(false, `MP-B3 ${path} 禁止子路径/外部 $ref：${node.$ref}`)
      } else {
        const target = doc?.components?.schemas?.[match[1]]
        if (!target) {
          check(false, `MP-B3 ${path} $ref 指向不存在的 schema：${node.$ref}`)
        }
        const siblings = Object.keys(node).filter(
          (key) => !['$ref', 'description', 'title'].includes(key),
        )
        if (siblings.length > 0) {
          check(
            false,
            `MP-B3 ${path} 闭集对象禁止同级 $ref（同级键：${siblings.join(',')}），防止绕过精确键集`,
          )
        }
      }
    }
    for (const [key, value] of Object.entries(node)) {
      if (value && typeof value === 'object') {
        assertRefsStrictAndClosed(value, label, seen, `${path}.${key}`)
      }
    }
  }
  // 受审闭集节点关键字白名单（防 patternProperties / 任意扩展关键字绕过 additionalProperties:false）：
  // - 闭集根对象仅允许 type/additionalProperties/description/required/properties；
  // - 嵌套闭集对象额外允许 nullable（如 CourierTaskDetail.sign）；
  // - 标量属性仅允许 type/format/enum/description；
  // - 数组属性仅允许 type/description/items；嵌套对象必须 additionalProperties:false 并递归收口；
  // - 根级与任意嵌套显式禁止 patternProperties / oneOf / anyOf / allOf。
  const CLOSED_ROOT_KEYS = new Set([
    'type',
    'additionalProperties',
    'description',
    'required',
    'properties',
  ])
  const CLOSED_NESTED_KEYS = new Set([...CLOSED_ROOT_KEYS, 'nullable'])
  const SCALAR_PROPERTY_KEYS = new Set(['type', 'format', 'enum', 'description'])
  const ARRAY_PROPERTY_KEYS = new Set(['type', 'description', 'items'])
  const SCALAR_TYPES = new Set(['string', 'integer', 'number', 'boolean', 'null'])
  const isScalarTypeDeclaration = (type) => {
    if (Array.isArray(type)) {
      return (
        type.length > 0 &&
        type.every((item) => typeof item === 'string' && SCALAR_TYPES.has(item))
      )
    }
    return typeof type === 'string' && SCALAR_TYPES.has(type)
  }
  const typeHasObject = (type) =>
    type === 'object' || (Array.isArray(type) && type.includes('object'))
  const checkForbiddenSchemaKeywords = (node, path) => {
    if (Object.prototype.hasOwnProperty.call(node, 'patternProperties')) {
      check(
        false,
        `MP-B3 ${path} 禁止 patternProperties（根级/任意嵌套均不得出现，防绕过 additionalProperties:false 夹带字段）`,
      )
    }
    for (const key of ['oneOf', 'anyOf', 'allOf']) {
      if (Object.prototype.hasOwnProperty.call(node, key)) {
        check(false, `MP-B3 ${path} 禁止组合关键字 ${key}（防绕过闭集/脱敏/成本守卫）`)
      }
    }
  }
  const isPlainSchemaObject = (value) =>
    value !== null && typeof value === 'object' && !Array.isArray(value)
  const assertClosedKeywordWhitelist = (node, path, seen = new Set(), isRoot = false) => {
    if (!node || typeof node !== 'object' || seen.has(node)) return
    seen.add(node)
    if (!isPlainSchemaObject(node)) {
      check(
        false,
        `MP-B3 ${path} 闭集 schema 必须是普通对象（禁止 null/布尔/字符串/数组），实际 ${JSON.stringify(node)}`,
      )
      return
    }
    checkForbiddenSchemaKeywords(node, path)
    if (node.additionalProperties === false) {
      const allowed = isRoot ? CLOSED_ROOT_KEYS : CLOSED_NESTED_KEYS
      check(
        node.type === 'object',
        `MP-B3 ${path} 闭集对象必须声明 type: object，实际 ${JSON.stringify(node.type)}`,
      )
      for (const key of Object.keys(node)) {
        check(
          allowed.has(key),
          `MP-B3 ${path} 闭集对象关键字白名单仅允许 ${[...allowed].join('/')}，发现多余关键字 ${key}`,
        )
      }
      const props = node.properties
      check(
        props !== null && typeof props === 'object' && !Array.isArray(props),
        `MP-B3 ${path} 闭集对象必须声明 properties`,
      )
      for (const [field, prop] of Object.entries(props ?? {})) {
        assertPropertyKeywordWhitelist(prop, `${path}.properties.${field}`, seen)
      }
      return
    }
    check(
      false,
      `MP-B3 ${path} 闭集节点必须声明 additionalProperties: false（拒绝非闭集回退，防未知关键字漏检）`,
    )
  }
  const assertPropertyKeywordWhitelist = (node, path, seen = new Set()) => {
    // 受审闭集节点的属性 schema 必须是普通对象；null/布尔/字符串/数组直接失败。
    if (!isPlainSchemaObject(node)) {
      check(
        false,
        `MP-B3 ${path} 属性 schema 必须是普通对象（禁止 null/布尔/字符串/数组），实际 ${JSON.stringify(node)}`,
      )
      return
    }
    // 与 assertRefsStrictAndClosed 的 $ref 口径一致：纯 $ref 属性（可选 description/title）
    // 允许，不按标量未知关键字处理；本地纯 schema 名校验仍保留。
    if (Object.prototype.hasOwnProperty.call(node, '$ref')) {
      const allowedRefKeys = new Set(['$ref', 'description', 'title'])
      const extras = Object.keys(node).filter((key) => !allowedRefKeys.has(key))
      const localRef =
        typeof node.$ref === 'string' &&
        /^#\/components\/schemas\/[A-Za-z0-9_]+$/.test(node.$ref)
      check(
        localRef && extras.length === 0,
        `MP-B3 ${path} 纯 $ref 属性仅允许 $ref（可选 description/title）且必须是本地纯 schema 名，发现 ${extras.join(',') || '非法 $ref'}`,
      )
      return
    }
    // 闭集对象由 assertClosedKeywordWhitelist 内部 seen.add；调用方不得预加，
    // 否则被调用方立即 return 导致嵌套闭集未知关键字（if/then 等）漏检。
    if (node.additionalProperties === false) {
      assertClosedKeywordWhitelist(node, path, seen, false)
      return
    }
    if (seen.has(node)) return
    seen.add(node)
    checkForbiddenSchemaKeywords(node, path)
    if (typeHasObject(node.type)) {
      check(
        false,
        `MP-B3 ${path} type 含 object 时必须声明 additionalProperties: false 并走闭集分支，实际 ${JSON.stringify(node)}`,
      )
      return
    }
    if (Object.prototype.hasOwnProperty.call(node, 'items')) {
      for (const key of Object.keys(node)) {
        check(
          ARRAY_PROPERTY_KEYS.has(key),
          `MP-B3 ${path} 数组属性仅允许 type/description/items，发现多余关键字 ${key}`,
        )
      }
      check(
        node.type === 'array',
        `MP-B3 ${path} 含 items 的数组属性必须声明 type: array，实际 ${JSON.stringify(node.type)}`,
      )
      assertPropertyKeywordWhitelist(node.items, `${path}.items`, seen)
      return
    }
    if (
      ['properties', 'required', 'additionalProperties', 'nullable'].some((key) =>
        Object.prototype.hasOwnProperty.call(node, key),
      )
    ) {
      check(
        false,
        `MP-B3 ${path} 嵌套对象必须声明 type: object 与 additionalProperties: false 并纳入闭集关键字白名单`,
      )
      return
    }
    const keys = Object.keys(node)
    if (keys.length === 0) {
      check(
        false,
        `MP-B3 ${path} 禁止空 schema {}（必须声明标量 type 或闭集对象）`,
      )
      return
    }
    for (const key of keys) {
      check(
        SCALAR_PROPERTY_KEYS.has(key),
        `MP-B3 ${path} 标量属性仅允许 type/format/enum/description，发现多余关键字 ${key}`,
      )
    }
    check(
      Object.prototype.hasOwnProperty.call(node, 'type'),
      `MP-B3 ${path} 标量属性必须显式声明 type（禁止缺省/空 schema）`,
    )
    if (Object.prototype.hasOwnProperty.call(node, 'type')) {
      check(
        isScalarTypeDeclaration(node.type),
        `MP-B3 ${path} 标量属性 type 必须为 string/integer/number/boolean/null（数组时每项均为标量），实际 ${JSON.stringify(node.type)}`,
      )
    }
  }
  const assertStringArrayProperty = (schema, label) => {
    check(schema?.type === 'array', `MP-B3 ${label} 必须为 type=array`)
    const items = schema?.items
    check(
      items !== null && typeof items === 'object' && !Array.isArray(items),
      `MP-B3 ${label}.items 缺失`,
    )
    if (items === null || typeof items !== 'object' || Array.isArray(items)) return
    const keys = Object.keys(items)
    check(
      items.type === 'string',
      `MP-B3 ${label}.items 必须锁定为 { type: string }，实际 ${JSON.stringify(items)}`,
    )
    check(
      keys.every((key) => ['type', 'description'].includes(key)),
      `MP-B3 ${label}.items 仅允许 type/description，发现多余关键字 ${keys.join(',')}`,
    )
  }
  // PoolTaskDetail 子树敏感电话字段扫描：仅根 receiver_phone 允许且 type 必须为 null；
  // 其他任意位置（含 items.items 嵌套闭集）出现 receiver_phone/phone 均失败。
  const assertPoolPhoneFields = (schema, label) => {
    const entries = []
    const walk = (node, path, seen) => {
      if (!node || typeof node !== 'object' || seen.has(node)) return
      seen.add(node)
      if (Array.isArray(node)) {
        node.forEach((item, index) => walk(item, `${path}[${index}]`, seen))
        return
      }
      if (node.properties && typeof node.properties === 'object') {
        for (const [field, sub] of Object.entries(node.properties)) {
          entries.push({ field, path: `${path}.properties.${field}`, schema: sub })
          walk(sub, `${path}.properties.${field}`, seen)
        }
      }
      if (node.items && typeof node.items === 'object') {
        walk(node.items, `${path}.items`, seen)
      }
      if (node.additionalProperties && typeof node.additionalProperties === 'object') {
        walk(node.additionalProperties, `${path}.additionalProperties`, seen)
      }
    }
    walk(schema, label, new Set())
    for (const entry of entries) {
      if (!String(entry.field).toLowerCase().includes('phone')) continue
      if (
        entry.field === 'receiver_phone' &&
        entry.path === `${label}.properties.receiver_phone`
      ) {
        const type = entry.schema?.type
        check(
          type === 'null' ||
            (Array.isArray(type) && type.length === 1 && type[0] === 'null'),
          `MP-B3 ${entry.path} 必须声明为 null（领取前隐藏客户手机号）`,
        )
      } else {
        check(
          false,
          `MP-B3 ${entry.path} 不得出现含 phone 的敏感字段 ${entry.field}（不区分大小写；仅根 receiver_phone: null 例外）`,
        )
      }
    }
  }

  // 路径级 200 schema 精确绑定：只允许精确 `{ $ref: <expectedRef> }`，禁止同级描述
  // 以外的任何键（oneOf/anyOf/allOf、其它 $ref、properties 夹带等）绕过。
  const assertExactRefSchema = (schema, expectedRef, label) => {
    check(
      schema !== null && typeof schema === 'object' && !Array.isArray(schema),
      `${label} 缺少 schema`,
    )
    if (schema === null || typeof schema !== 'object' || Array.isArray(schema)) return
    const keys = Object.keys(schema)
    const exact = keys.length === 1 && keys[0] === '$ref' && schema.$ref === expectedRef
    check(
      exact,
      `${label} 必须精确等于 { $ref: '${expectedRef}' }（禁止 oneOf/anyOf/allOf 或其它 $ref 绕过），实际 ${JSON.stringify(schema)}`,
    )
  }
  // 小程序配送操作显式声明 miniBearer 鉴权：必须非空、不含匿名项、不得回落到全局
  // `[miniBearer, pcSession]` 或 `security: []`。
  const assertExplicitMiniBearerSecurity = (operation, label) => {
    const security = operation?.security
    check(
      Array.isArray(security) && security.length > 0,
      `${label} 必须显式声明非空 security: [{ miniBearer: [] }]（禁止依赖全局或匿名）`,
    )
    if (!Array.isArray(security)) return
    const anonymous = security.some(
      (entry) =>
        entry !== null &&
        typeof entry === 'object' &&
        !Array.isArray(entry) &&
        Object.keys(entry).length === 0,
    )
    check(
      !anonymous && security.length > 0,
      `${label} security 不得包含匿名项（security: [] 或 [{}]）`,
    )
    const exact =
      security.length === 1 &&
      security[0] !== null &&
      typeof security[0] === 'object' &&
      !Array.isArray(security[0]) &&
      Object.keys(security[0]).length === 1 &&
      Array.isArray(security[0].miniBearer) &&
      security[0].miniBearer.length === 0
    check(
      exact,
      `${label} security 必须精确为 [{ miniBearer: [] }]（不得含 pcSession 或匿名项），实际 ${JSON.stringify(security)}`,
    )
  }

  const b3SchemaFields = {
    ClaimableCoupon: [
      'coupon_id',
      'name',
      'kind',
      'face_cent',
      'threshold_cent',
      'total_qty',
      'issued_qty',
      'remaining_qty',
      'per_user_limit',
      'claim_start_at',
      'claim_end_at',
      'valid_from',
      'valid_to',
      'claimed_count',
      'can_claim',
      'unavailable_reason',
    ],
    SalespersonPerformance: [
      'as_of',
      'month',
      'today_sales_cent',
      'today_order_count',
      'today_new_customer_count',
      'month_sales_cent',
      'month_order_count',
      'month_new_customer_count',
    ],
    CourierCashCollections: ['outstanding_cent', 'items'],
    PoolTaskDetail: [
      'task_no',
      'order_no',
      'status',
      'warehouse_name',
      'customer_company',
      'store_short_name',
      'receiver',
      'receiver_phone',
      'receiver_address',
      'delivery_area',
      'expected_slot',
      'box_count',
      'estimated_weight_kg',
      'receivable_cent',
      'courier_fee_cent',
      'remark',
      'allowed_actions',
      'items',
    ],
    PublicShopInfo: [
      'shop_name',
      'service_phone',
      'service_note',
      'logo_key',
      'address',
      'business_hours',
      'notice',
      'min_order_cent',
      'cod_enabled',
      'online_pay_enabled',
    ],
  }
  for (const [name, fields] of Object.entries(b3SchemaFields)) {
    expectExactProps(name, fields)
    const optional = new Set(
      name === 'ClaimableCoupon'
        ? ['claim_start_at', 'claim_end_at', 'unavailable_reason']
        : [],
    )
    expectExactRequired(
      doc?.components?.schemas?.[name],
      fields.filter((field) => !optional.has(field)),
      name,
    )
  }
  // 类型断言（防止把 integer 改成 string/未声明等漂移）。
  const claimable = doc?.components?.schemas?.ClaimableCoupon?.properties ?? {}
  expectTypes(claimable.coupon_id, 'integer', 'ClaimableCoupon.coupon_id')
  expectTypes(claimable.face_cent, 'integer', 'ClaimableCoupon.face_cent')
  expectTypes(claimable.claimed_count, 'integer', 'ClaimableCoupon.claimed_count')
  expectTypes(claimable.can_claim, 'boolean', 'ClaimableCoupon.can_claim')
  expectTypes(claimable.name, 'string', 'ClaimableCoupon.name')
  const perf = doc?.components?.schemas?.SalespersonPerformance?.properties ?? {}
  expectTypes(perf.today_sales_cent, 'integer', 'SalespersonPerformance.today_sales_cent')
  expectTypes(perf.month_order_count, 'integer', 'SalespersonPerformance.month_order_count')
  expectTypes(perf.as_of, 'string', 'SalespersonPerformance.as_of')

  // PublicShopInfo：精确闭集 + 真实字段名/变体负向 + 匿名。
  check(
    doc?.components?.schemas?.PublicShopInfo?.additionalProperties === false,
    'MP-B3 PublicShopInfo 必须声明 additionalProperties: false',
  )
  for (const secret of [
    'wechat_mch_id',
    'notify_url',
    'wechatpay_api_v3_key',
    'wechatpay_api_v3_key_masked',
    'app_secret',
    'app_secret_masked',
    'miniprogram_app_id',
    'app_id',
    'mch_id',
    'callback_url',
    'service_phone_masked',
  ]) {
    check(
      !schemaProperties('PublicShopInfo').has(secret),
      `MP-B3 PublicShopInfo 不得暴露敏感字段或变体 ${secret}`,
    )
  }
  assertClosedKeywordWhitelist(
    doc?.components?.schemas?.PublicShopInfo,
    'PublicShopInfo',
    new Set(),
    true,
  )
  const shopProps = doc?.components?.schemas?.PublicShopInfo?.properties ?? {}
  expectTypes(shopProps.shop_name, 'string', 'PublicShopInfo.shop_name')
  expectTypes(shopProps.min_order_cent, 'integer', 'PublicShopInfo.min_order_cent')
  expectTypes(shopProps.cod_enabled, 'boolean', 'PublicShopInfo.cod_enabled')
  expectTypes(shopProps.online_pay_enabled, 'boolean', 'PublicShopInfo.online_pay_enabled')
  check(
    Array.isArray(doc?.paths?.['/shop-info']?.get?.security) &&
      doc.paths['/shop-info'].get.security.length === 0,
    'MP-B3 GET /shop-info 必须匿名可读（security: []）',
  )

  // N1：大厅列表（scope=pool）同样隐藏手机号；领取后 mine/详情可见（契约说明 + 类型闭集）。
  {
    const tasksGet = doc?.paths?.['/delivery-tasks']?.get
    const tasksDesc = String(tasksGet?.description ?? '').replace(/\s+/g, '')
    check(
      tasksDesc.includes('**抢单前隐藏电话（N1）**') &&
        tasksDesc.includes('`scope=pool`大厅列表的`receiver_phone`固定返回`null`') &&
        tasksDesc.includes('领取后') &&
        tasksDesc.includes('可见手机号'),
      'MP-B3 GET /delivery-tasks 说明必须写明 scope=pool 列表隐藏手机号（receiver_phone=null）、领取后可见',
    )
    check(
      !Object.prototype.hasOwnProperty.call(
        doc?.components?.schemas?.DeliveryTask ?? {},
        'patternProperties',
      ),
      'MP-B3 DeliveryTask 根禁止 patternProperties（后台共用非闭集 schema 不做整体收紧）',
    )
    const taskPhone = doc?.components?.schemas?.DeliveryTask?.properties?.receiver_phone
    check(
      Array.isArray(taskPhone?.type) &&
        sameSet(taskPhone.type, ['string', 'null']) &&
        String(taskPhone?.description ?? '').includes('scope=pool'),
      'MP-B3 DeliveryTask.receiver_phone 必须声明为 [string, null] 并写明 scope=pool 领取前隐藏',
    )
    // 路径级 200 items 精确绑定 DeliveryTask：防改指带成本/恒真手机号的其它 schema。
    const tasksOkSchema =
      tasksGet?.responses?.['200']?.content?.['application/json']?.schema
    check(
      tasksOkSchema !== null &&
        typeof tasksOkSchema === 'object' &&
        !Array.isArray(tasksOkSchema) &&
        tasksOkSchema.type === 'object',
      'MP-B3 GET /delivery-tasks 200 根包装必须为 type=object',
    )
    if (tasksOkSchema !== null && typeof tasksOkSchema === 'object' && !Array.isArray(tasksOkSchema)) {
      for (const key of ['oneOf', 'anyOf', 'allOf', 'patternProperties']) {
        check(
          !Object.prototype.hasOwnProperty.call(tasksOkSchema, key),
          `MP-B3 GET /delivery-tasks 200 根包装禁止 ${key}`,
        )
      }
      const allowedTasksRootKeys = new Set(['type', 'description', 'required', 'properties'])
      check(
        Object.keys(tasksOkSchema).every((key) => allowedTasksRootKeys.has(key)),
        `MP-B3 GET /delivery-tasks 200 根包装仅允许 type/required/properties（description 可选），实际 ${JSON.stringify(Object.keys(tasksOkSchema))}`,
      )
      check(
        sameSet(Object.keys(tasksOkSchema.properties ?? {}), ['items', 'meta']),
        `MP-B3 GET /delivery-tasks 200 根包装 properties 必须精确为 items/meta，实际 ${JSON.stringify(Object.keys(tasksOkSchema.properties ?? {}))}`,
      )
      check(
        Array.isArray(tasksOkSchema.required) &&
          sameSet(tasksOkSchema.required, ['items', 'meta']),
        `MP-B3 GET /delivery-tasks 200 根包装 required 必须精确为 items/meta，实际 ${JSON.stringify(tasksOkSchema.required)}`,
      )
      assertExactRefSchema(
        tasksOkSchema.properties?.meta,
        '#/components/schemas/PageMeta',
        'MP-B3 GET /delivery-tasks 200.meta',
      )
      check(
        Boolean(doc?.components?.schemas?.PageMeta),
        'MP-B3 GET /delivery-tasks 200.meta 引用的 PageMeta schema 不存在',
      )
    }
    const tasksItemsSchema = tasksOkSchema?.properties?.items
    check(
      tasksItemsSchema !== null &&
        typeof tasksItemsSchema === 'object' &&
        !Array.isArray(tasksItemsSchema) &&
        tasksItemsSchema.type === 'array',
      'MP-B3 GET /delivery-tasks 200.items 必须为 type=array',
    )
    if (
      tasksItemsSchema !== null &&
      typeof tasksItemsSchema === 'object' &&
      !Array.isArray(tasksItemsSchema)
    ) {
      for (const key of ['oneOf', 'anyOf', 'allOf', 'patternProperties']) {
        check(
          !Object.prototype.hasOwnProperty.call(tasksItemsSchema, key),
          `MP-B3 GET /delivery-tasks 200.items 禁止同级 ${key}（防绕过路径级绑定）`,
        )
      }
      const allowedTasksItemsKeys = new Set(['type', 'description', 'items'])
      check(
        Object.keys(tasksItemsSchema).every((key) => allowedTasksItemsKeys.has(key)),
        `MP-B3 GET /delivery-tasks 200.items 只允许 type/items（description 可选），实际 ${JSON.stringify(Object.keys(tasksItemsSchema))}`,
      )
      assertExactRefSchema(
        tasksItemsSchema.items,
        '#/components/schemas/DeliveryTask',
        'MP-B3 GET /delivery-tasks 200.items.items',
      )
    }
  }

  // PoolTaskDetail：白名单闭合、C17 裁决（复用任务详情字段 + 隐藏电话）、无配送员/成本字段。
  const poolSchema = doc?.components?.schemas?.PoolTaskDetail
  check(
    poolSchema?.additionalProperties === false,
    'MP-B3 PoolTaskDetail 必须声明 additionalProperties: false',
  )
  {
    const phoneSchema = poolSchema?.properties?.receiver_phone
    check(
      phoneSchema?.type === 'null' ||
        (Array.isArray(phoneSchema?.type) && phoneSchema.type.length === 1 && phoneSchema.type[0] === 'null'),
      'MP-B3 PoolTaskDetail.receiver_phone 必须声明为 null（领取前隐藏客户手机号）',
    )
    for (const field of ['customer_company', 'store_short_name', 'receiver', 'receiver_address', 'remark']) {
      const schema = poolSchema?.properties?.[field]
      check(
        schema?.type === 'string',
        `MP-B3 PoolTaskDetail.${field} 必须声明为 string（C17 复用任务详情展示字段）`,
      )
    }
    const poolScalarTypes = {
      task_no: 'string',
      order_no: 'string',
      status: 'string',
      warehouse_name: 'string',
      customer_company: 'string',
      store_short_name: 'string',
      receiver: 'string',
      receiver_phone: 'null',
      receiver_address: 'string',
      delivery_area: ['string', 'null'],
      expected_slot: ['string', 'null'],
      box_count: 'integer',
      estimated_weight_kg: ['number', 'null'],
      receivable_cent: 'integer',
      courier_fee_cent: ['integer', 'null'],
      remark: 'string',
      allowed_actions: 'array',
      items: 'array',
    }
    for (const [field, expected] of Object.entries(poolScalarTypes)) {
      expectTypes(
        poolSchema?.properties?.[field],
        expected,
        `PoolTaskDetail.${field}`,
      )
    }
  }
  for (const leaked of ['courier_id', 'courier_name', 'courier_phone', 'abnormal_reason']) {
    check(
      !schemaProperties('PoolTaskDetail').has(leaked),
      `MP-B3 PoolTaskDetail 不得输出配送员字段 ${leaked}`,
    )
  }
  assertNoCostFields(poolSchema, 'PoolTaskDetail')
  assertClosedKeywordWhitelist(poolSchema, 'PoolTaskDetail', new Set(), true)
  assertPoolPhoneFields(poolSchema, 'PoolTaskDetail')
  assertStringArrayProperty(
    poolSchema?.properties?.allowed_actions,
    'PoolTaskDetail.allowed_actions',
  )

  const poolItems = poolSchema?.properties?.items?.items
  check(
    poolItems?.additionalProperties === false,
    'MP-B3 PoolTaskDetail.items[] 必须声明 additionalProperties: false',
  )
  expectExactRequired(
    poolItems,
    ['order_item_id', 'product_name', 'spec_text', 'unit_name', 'qty', 'image_key'],
    'PoolTaskDetail.items[]',
  )
  check(
    sameSet(Object.keys(poolItems?.properties ?? {}), [
      'order_item_id',
      'product_name',
      'spec_text',
      'unit_name',
      'qty',
      'image_key',
    ]),
    'MP-B3 PoolTaskDetail.items[] 必须精确含 image_key 等展示字段且不含费用字段',
  )

  // B-04：OrderSummary 必须带商品明细行。
  const summaryItems = doc?.components?.schemas?.OrderSummary?.properties?.items
  check(Boolean(summaryItems), 'MP-B3 OrderSummary 缺少 items（B-04 订单列表商品明细行）')
  if (summaryItems) {
    for (const field of [
      'order_item_id',
      'product_name',
      'spec_text',
      'unit_name',
      'qty',
      'unit_price_cent',
      'line_amount_cent',
    ]) {
      check(
        Boolean(summaryItems.items?.properties?.[field]),
        `MP-B3 OrderSummary.items[] 缺少字段 ${field}`,
      )
    }
  }
  // B-05：Order 必须带发票申请摘要，且 invoice_no 等子字段存在（防嵌套子字段删除）。
  const orderInvoice = doc?.components?.schemas?.Order?.properties?.invoice
  check(Boolean(orderInvoice), 'MP-B3 Order 缺少 invoice 摘要字段（B-05）')
  if (orderInvoice) {
    for (const field of [
      'application_no',
      'status',
      'title_type',
      'title_name',
      'tax_no',
      'amount_requested_cent',
      'reject_reason',
      'reviewed_at',
      'invoice_no',
      'invoice_status',
      'invoice_file_id',
    ]) {
      check(
        Boolean(orderInvoice.properties?.[field]),
        `MP-B3 Order.invoice 缺少字段 ${field}（防嵌套子字段删除）`,
      )
    }
    expectTypes(
      orderInvoice.properties?.invoice_no,
      ['string', 'null'],
      'Order.invoice.invoice_no',
    )
    check(
      String(orderInvoice.description ?? '').includes('invoice.manage'),
      'MP-B3 Order.invoice 说明必须写明非客户本人需 invoice.manage',
    )
  }
  // B-13：购物车行必须带封面键。
  const cartItemProps =
    doc?.components?.schemas?.Cart?.properties?.items?.items?.properties
  check(Boolean(cartItemProps?.cover_key), 'MP-B3 Cart.items[] 缺少 cover_key 缩略图字段（B-13）')
  expectTypes(cartItemProps?.cover_key, ['string', 'null'], 'Cart.items[].cover_key')

  // B-15：GET /orders 必须有 customer_id 查询参数 + 404 声明 + 范围口径标记。
  const ordersGet = doc?.paths?.['/orders']?.get
  const ordersGetParams = new Set(
    (ordersGet?.parameters ?? []).map((item) => item?.name).filter(Boolean),
  )
  check(ordersGetParams.has('customer_id'), 'MP-B3 GET /orders 缺少 customer_id 查询参数（B-15）')
  check(
    Boolean(ordersGet?.responses?.['404']),
    'MP-B3 GET /orders 未声明 404（客户不存在/越范围统一 404）',
  )
  check(
    String(ordersGet?.description ?? '').includes('salesperson_scope') &&
      String(ordersGet?.description ?? '').includes('access.denied') &&
      String(ordersGet?.description ?? '').includes('404'),
    'MP-B3 GET /orders 说明缺少 salesperson_scope/404/access.denied 口径',
  )
  check(
    String(doc?.paths?.['/admin/orders']?.get?.description ?? '').includes('salesperson_scope'),
    'MP-B3 /admin/orders 说明缺少 salesperson_scope 共用范围影响面',
  )
  // B-05：我的发票申请必须支持 order_no/status 查询参数。
  const myInvoiceParams = new Set(
    (doc?.paths?.['/customers/me/invoice-applications']?.get?.parameters ?? [])
      .map((item) => item?.name)
      .filter(Boolean),
  )
  for (const param of ['order_no', 'status']) {
    check(
      myInvoiceParams.has(param),
      `MP-B3 GET /customers/me/invoice-applications 缺少 ${param} 查询参数（B-05）`,
    )
  }
  const invoiceStatusParam = (
    doc?.paths?.['/customers/me/invoice-applications']?.get?.parameters ?? []
  ).find((item) => item?.name === 'status')
  check(
    Array.isArray(invoiceStatusParam?.schema?.enum) &&
      sameSet(invoiceStatusParam.schema.enum, ['submitted', 'accepted', 'rejected', 'issued']),
    'MP-B3 我的发票 status 参数必须为 submitted/accepted/rejected/issued 闭集',
  )
  const invoiceAppsDesc = String(
    doc?.paths?.['/customers/me/invoice-applications']?.get?.description ?? '',
  )
  check(
    invoiceAppsDesc.includes('SQL 下推过滤') && invoiceAppsDesc.includes('422'),
    'MP-B3 我的发票 status 说明必须写明 SQL 下推过滤与 422',
  )

  // B-08：我的配送费响应必须具备结算状态与待签收预估字段（精确 required + 类型）。
  const feesSchema =
    doc?.paths?.['/couriers/me/delivery-fees']?.get?.responses?.['200']?.content?.['application/json']?.schema
  expectExactRequired(
    feesSchema,
    [
      'month',
      'total_cent',
      'settled_cent',
      'pending_settle_cent',
      'pending_sign_cent',
      'pending_sign_count',
      'items',
      'pending_items',
    ],
    'GET /couriers/me/delivery-fees response',
  )
  const feesRootFields = [
    'month',
    'total_cent',
    'settled_cent',
    'pending_settle_cent',
    'pending_sign_cent',
    'pending_sign_count',
    'items',
    'pending_items',
  ]
  check(
    feesSchema?.additionalProperties === false,
    'MP-B3 GET /couriers/me/delivery-fees 根响应必须声明 additionalProperties: false',
  )
  check(
    typeof feesSchema?.$ref === 'undefined',
    'MP-B3 GET /couriers/me/delivery-fees 根响应禁止使用业务 schema $ref',
  )
  check(
    sameSet(Object.keys(feesSchema?.properties ?? {}), feesRootFields),
    'MP-B3 GET /couriers/me/delivery-fees 根响应字段必须精确为 8 个字段',
  )
  assertNoCostFields(feesSchema, 'GET /couriers/me/delivery-fees response')
  assertClosedKeywordWhitelist(feesSchema, 'delivery-fees', new Set(), true)
  const feesProps = feesSchema?.properties ?? {}
  expectTypes(feesProps.pending_sign_count, 'integer', 'delivery-fees.pending_sign_count')
  expectTypes(feesProps.pending_sign_cent, 'integer', 'delivery-fees.pending_sign_cent')
  expectTypes(feesProps.pending_settle_cent, 'integer', 'delivery-fees.pending_settle_cent')
  const feeItemSchema = feesProps?.items?.items
  const feeItemFields = [
    'task_no',
    'order_no',
    'signed_at',
    'courier_fee_cent',
    'settled',
    'customer_company',
    'warehouse_name',
  ]
  check(
    feeItemSchema?.additionalProperties === false,
    'MP-B3 delivery-fees items[] 必须声明 additionalProperties: false',
  )
  expectExactRequired(feeItemSchema, feeItemFields, 'delivery-fees.items[]')
  check(
    sameSet(Object.keys(feeItemSchema?.properties ?? {}), feeItemFields),
    'MP-B3 delivery-fees items[] 必须精确为 7 个字段（不得夹带成本/配送费字段）',
  )
  expectTypes(
    feeItemSchema?.properties?.settled,
    'boolean',
    'delivery-fees.items[].settled',
  )
  const pendingFeeItemSchema = feesProps?.pending_items?.items
  const pendingFeeItemFields = [
    'task_no',
    'order_no',
    'status',
    'courier_fee_cent',
    'customer_company',
    'warehouse_name',
  ]
  check(
    pendingFeeItemSchema?.additionalProperties === false,
    'MP-B3 delivery-fees pending_items[] 必须声明 additionalProperties: false',
  )
  expectExactRequired(
    pendingFeeItemSchema,
    pendingFeeItemFields,
    'delivery-fees.pending_items[]',
  )
  check(
    sameSet(Object.keys(pendingFeeItemSchema?.properties ?? {}), pendingFeeItemFields),
    'MP-B3 delivery-fees pending_items[] 必须精确为 6 个字段（不得夹带成本/配送费字段）',
  )
  assertNoCostFields(feesProps?.items, 'delivery-fees.items[]')
  assertNoCostFields(feesProps?.pending_items, 'delivery-fees.pending_items[]')
  assertRefsStrictAndClosed(feesSchema, 'delivery-fees')

  // B-16：任务详情顶层与 items[] 精确闭集（不含行级费用/成本）+ history。
  const courierDetail = doc?.components?.schemas?.CourierTaskDetail
  assertRefsStrictAndClosed(courierDetail, 'CourierTaskDetail')
  assertRefsStrictAndClosed(poolSchema, 'PoolTaskDetail')
  check(
    courierDetail?.additionalProperties === false,
    'MP-B3 CourierTaskDetail 必须声明 additionalProperties: false',
  )
  const courierDetailFields = [
    'task_no',
    'order_no',
    'status',
    'warehouse_name',
    'customer_company',
    'store_short_name',
    'receiver',
    'receiver_phone',
    'receiver_address',
    'delivery_area',
    'expected_slot',
    'box_count',
    'estimated_weight_kg',
    'distance_km',
    'eta_minutes',
    'receivable_cent',
    'courier_fee_cent',
    'recovery_cent',
    'collected_cent',
    'courier_id',
    'courier_name',
    'courier_phone',
    'abnormal_reason',
    'remark',
    'version',
    'grab_published_at',
    'started_at',
    'signed_at',
    'allowed_actions',
    'items',
    'history',
    'transfers',
    'sign',
    'transfer_candidates',
  ]
  expectExactProps('CourierTaskDetail', courierDetailFields)
  expectExactRequired(courierDetail, courierDetailFields, 'CourierTaskDetail')
  const displayItemFields = [
    'order_item_id',
    'product_name',
    'spec_text',
    'unit_name',
    'qty',
    'image_key',
  ]
  const displayItemTypes = {
    order_item_id: 'integer',
    product_name: 'string',
    spec_text: 'string',
    unit_name: 'string',
    qty: 'integer',
    image_key: ['string', 'null'],
  }
  const courierItems = courierDetail?.properties?.items
  check(Boolean(courierItems), 'MP-B3 CourierTaskDetail 缺少 items（B-16）')
  if (courierItems) {
    check(
      courierItems.items?.additionalProperties === false,
      'MP-B3 CourierTaskDetail.items[] 必须声明 additionalProperties: false',
    )
    expectExactRequired(courierItems.items, displayItemFields, 'CourierTaskDetail.items[]')
    check(
      sameSet(Object.keys(courierItems.items?.properties ?? {}), displayItemFields),
      'MP-B3 CourierTaskDetail.items[] 必须只含展示字段（删除成本/配送费字段）',
    )
    for (const [field, expected] of Object.entries(displayItemTypes)) {
      expectTypes(courierItems.items?.properties?.[field], expected, `CourierTaskDetail.items[].${field}`)
    }
  }
  for (const [field, expected] of Object.entries(displayItemTypes)) {
    expectTypes(poolItems?.properties?.[field], expected, `PoolTaskDetail.items[].${field}`)
  }
  const historySchema = courierDetail?.properties?.history
  check(
    schemaProperties('CourierTaskDetail').has('history'),
    'MP-B3 CourierTaskDetail 缺少 history 状态变更历史（B-16）',
  )
  const historyItemSchema = historySchema?.items
  const historyItemFields = ['at', 'event', 'result', 'operator']
  check(
    historyItemSchema?.additionalProperties === false,
    'MP-B3 CourierTaskDetail.history[] 必须声明 additionalProperties: false',
  )
  expectExactRequired(historyItemSchema, historyItemFields, 'CourierTaskDetail.history[]')
  check(
    sameSet(Object.keys(historyItemSchema?.properties ?? {}), historyItemFields),
    'MP-B3 CourierTaskDetail.history[] 必须精确为 at/event/result/operator',
  )
  expectTypes(historyItemSchema?.properties?.at, 'string', 'CourierTaskDetail.history[].at')
  expectTypes(historyItemSchema?.properties?.event, 'string', 'CourierTaskDetail.history[].event')
  expectTypes(historyItemSchema?.properties?.result, 'string', 'CourierTaskDetail.history[].result')
  expectTypes(
    historyItemSchema?.properties?.operator,
    ['string', 'null'],
    'CourierTaskDetail.history[].operator',
  )

  const transferItemSchema = courierDetail?.properties?.transfers?.items
  const transferItemFields = [
    'request_id',
    'task_no',
    'from_courier_id',
    'to_courier_id',
    'initiated_by',
    'status',
    'reason',
    'created_at',
    'decided_at',
  ]
  check(
    transferItemSchema?.additionalProperties === false,
    'MP-B3 CourierTaskDetail.transfers[] 必须声明 additionalProperties: false',
  )
  expectExactRequired(transferItemSchema, transferItemFields, 'CourierTaskDetail.transfers[]')
  check(
    sameSet(Object.keys(transferItemSchema?.properties ?? {}), transferItemFields),
    'MP-B3 CourierTaskDetail.transfers[] 必须精确为 9 个字段',
  )
  const transferTypes = {
    request_id: 'integer',
    task_no: 'string',
    from_courier_id: 'integer',
    to_courier_id: 'integer',
    initiated_by: 'string',
    status: 'string',
    reason: 'string',
    created_at: 'string',
    decided_at: ['string', 'null'],
  }
  for (const [field, expected] of Object.entries(transferTypes)) {
    expectTypes(
      transferItemSchema?.properties?.[field],
      expected,
      `CourierTaskDetail.transfers[].${field}`,
    )
  }

  const signSchema = courierDetail?.properties?.sign
  const signFields = [
    'signer_name',
    'courier_id',
    'pay_channel',
    'actual_collected_cent',
    'proof_file_id',
    'signed_at',
    'items',
    'recovery_items',
  ]
  check(
    signSchema?.additionalProperties === false,
    'MP-B3 CourierTaskDetail.sign 必须声明 additionalProperties: false',
  )
  expectExactRequired(signSchema, signFields, 'CourierTaskDetail.sign')
  check(
    sameSet(Object.keys(signSchema?.properties ?? {}), signFields),
    'MP-B3 CourierTaskDetail.sign 必须精确为 8 个字段',
  )
  const signTypes = {
    signer_name: 'string',
    courier_id: 'integer',
    pay_channel: ['string', 'null'],
    actual_collected_cent: 'integer',
    proof_file_id: ['integer', 'null'],
    signed_at: 'string',
  }
  for (const [field, expected] of Object.entries(signTypes)) {
    expectTypes(signSchema?.properties?.[field], expected, `CourierTaskDetail.sign.${field}`)
  }
  const signItemSchema = signSchema?.properties?.items?.items
  const signItemFields = ['order_item_id', 'qty_received']
  check(
    signItemSchema?.additionalProperties === false,
    'MP-B3 CourierTaskDetail.sign.items[] 必须声明 additionalProperties: false',
  )
  expectExactRequired(signItemSchema, signItemFields, 'CourierTaskDetail.sign.items[]')
  check(
    sameSet(Object.keys(signItemSchema?.properties ?? {}), signItemFields),
    'MP-B3 CourierTaskDetail.sign.items[] 必须精确为 order_item_id/qty_received',
  )
  expectTypes(
    signItemSchema?.properties?.order_item_id,
    'integer',
    'CourierTaskDetail.sign.items[].order_item_id',
  )
  expectTypes(
    signItemSchema?.properties?.qty_received,
    'integer',
    'CourierTaskDetail.sign.items[].qty_received',
  )
  const recoveryItemSchema = signSchema?.properties?.recovery_items?.items
  const recoveryItemFields = [
    'recovery_product_id',
    'product_name',
    'unit_price_cent',
    'qty',
    'amount_cent',
  ]
  check(
    recoveryItemSchema?.additionalProperties === false,
    'MP-B3 CourierTaskDetail.sign.recovery_items[] 必须声明 additionalProperties: false',
  )
  expectExactRequired(
    recoveryItemSchema,
    recoveryItemFields,
    'CourierTaskDetail.sign.recovery_items[]',
  )
  check(
    sameSet(Object.keys(recoveryItemSchema?.properties ?? {}), recoveryItemFields),
    'MP-B3 CourierTaskDetail.sign.recovery_items[] 必须精确为 5 个字段',
  )
  const recoveryTypes = {
    recovery_product_id: 'integer',
    product_name: 'string',
    unit_price_cent: 'integer',
    qty: 'integer',
    amount_cent: 'integer',
  }
  for (const [field, expected] of Object.entries(recoveryTypes)) {
    expectTypes(
      recoveryItemSchema?.properties?.[field],
      expected,
      `CourierTaskDetail.sign.recovery_items[].${field}`,
    )
  }
  const candidateItemSchema = courierDetail?.properties?.transfer_candidates?.items
  const candidateItemFields = ['courier_id', 'name']
  check(
    candidateItemSchema?.additionalProperties === false,
    'MP-B3 CourierTaskDetail.transfer_candidates[] 必须声明 additionalProperties: false',
  )
  expectExactRequired(
    candidateItemSchema,
    candidateItemFields,
    'CourierTaskDetail.transfer_candidates[]',
  )
  check(
    sameSet(Object.keys(candidateItemSchema?.properties ?? {}), candidateItemFields),
    'MP-B3 CourierTaskDetail.transfer_candidates[] 必须精确为 courier_id/name',
  )
  expectTypes(
    candidateItemSchema?.properties?.courier_id,
    'integer',
    'CourierTaskDetail.transfer_candidates[].courier_id',
  )
  expectTypes(
    candidateItemSchema?.properties?.name,
    'string',
    'CourierTaskDetail.transfer_candidates[].name',
  )
  assertNoCostFields(courierDetail, 'CourierTaskDetail')
  assertNoCostFields(poolSchema?.properties?.items, 'PoolTaskDetail.items[]')
  assertClosedKeywordWhitelist(courierDetail, 'CourierTaskDetail', new Set(), true)
  assertClosedKeywordWhitelist(poolItems, 'PoolTaskDetail.items[]', new Set(), false)
  assertStringArrayProperty(
    courierDetail?.properties?.allowed_actions,
    'CourierTaskDetail.allowed_actions',
  )

  // 转单接收方盲接：精确闭集 + 字段类型 + 禁止手机号/收货人姓名。
  const incomingFields = [
    'request_id',
    'task_no',
    'from_courier_id',
    'from_courier_name',
    'reason',
    'status',
    'created_at',
    'customer_company',
    'store_short_name',
    'receiver_address',
    'box_count',
    'receivable_cent',
  ]
  const incomingSchema = doc?.components?.schemas?.IncomingTransferRequest
  check(
    incomingSchema?.additionalProperties === false,
    'MP-B3 IncomingTransferRequest 必须声明 additionalProperties: false',
  )
  expectExactProps('IncomingTransferRequest', incomingFields)
  expectExactRequired(incomingSchema, incomingFields, 'IncomingTransferRequest')
  assertRefsStrictAndClosed(incomingSchema, 'IncomingTransferRequest')
  assertNoCostFields(incomingSchema, 'IncomingTransferRequest')
  assertClosedKeywordWhitelist(incomingSchema, 'IncomingTransferRequest', new Set(), true)
  for (const key of ['oneOf', 'anyOf', 'allOf']) {
    check(
      !Object.prototype.hasOwnProperty.call(incomingSchema ?? {}, key),
      `MP-B3 IncomingTransferRequest 根不得声明组合关键字 ${key}`,
    )
    for (const [field, prop] of Object.entries(incomingSchema?.properties ?? {})) {
      if (prop !== null && typeof prop === 'object') {
        check(
          !Object.prototype.hasOwnProperty.call(prop, key),
          `MP-B3 IncomingTransferRequest.${field} 不得声明组合关键字 ${key}`,
        )
      }
    }
  }
  const incomingTypes = {
    request_id: 'integer',
    task_no: 'string',
    from_courier_id: 'integer',
    from_courier_name: 'string',
    reason: 'string',
    status: 'string',
    created_at: 'string',
    customer_company: 'string',
    store_short_name: 'string',
    receiver_address: 'string',
    box_count: 'integer',
    receivable_cent: 'integer',
  }
  for (const [field, expected] of Object.entries(incomingTypes)) {
    expectTypes(
      incomingSchema?.properties?.[field],
      expected,
      `IncomingTransferRequest.${field}`,
    )
  }
  const incomingNames = collectPropertyNames(incomingSchema)
  for (const hidden of ['receiver_phone', 'phone', 'receiver']) {
    check(
      !schemaProperties('IncomingTransferRequest').has(hidden) && !incomingNames.has(hidden),
      `MP-B3 IncomingTransferRequest 不得输出盲接隐藏字段 ${hidden}`,
    )
  }
  check(
    String(doc?.paths?.['/couriers/me/transfer-requests']?.get?.description ?? '').includes('隐藏客户手机号'),
    'MP-B3 GET /couriers/me/transfer-requests 说明必须写明隐藏客户手机号',
  )

  // 路径级 200 绑定 + 显式 miniBearer 鉴权（防 200 改指其它 schema、组合关键字夹带、
  // security: [] / 缺省回落全局匿名等 fail-open 绕过）。
  const poolDetailOp = doc?.paths?.['/delivery-tasks/{task_no}/pool-detail']?.get
  const incomingOp = doc?.paths?.['/couriers/me/transfer-requests']?.get
  const taskDetailOp = doc?.paths?.['/delivery-tasks/{task_no}']?.get
  const poolDetailOk =
    poolDetailOp?.responses?.['200']?.content?.['application/json']?.schema
  const incomingOk = incomingOp?.responses?.['200']?.content?.['application/json']?.schema
  assertExactRefSchema(
    poolDetailOk,
    '#/components/schemas/PoolTaskDetail',
    'MP-B3 GET /delivery-tasks/{task_no}/pool-detail 200',
  )
  check(
    incomingOk !== null &&
      typeof incomingOk === 'object' &&
      !Array.isArray(incomingOk) &&
      incomingOk.type === 'array',
    'MP-B3 GET /couriers/me/transfer-requests 200 schema 必须为 type=array',
  )
  if (incomingOk !== null && typeof incomingOk === 'object' && !Array.isArray(incomingOk)) {
    for (const key of ['oneOf', 'anyOf', 'allOf']) {
      check(
        !Object.prototype.hasOwnProperty.call(incomingOk, key),
        `MP-B3 GET /couriers/me/transfer-requests 200 schema 禁止同级 ${key}（防绕过路径级绑定）`,
      )
    }
    const allowedWrapperKeys = new Set(['type', 'items', 'description'])
    check(
      Object.keys(incomingOk).every((key) => allowedWrapperKeys.has(key)),
      `MP-B3 GET /couriers/me/transfer-requests 200 schema 只允许 type/items（description 可选），实际 ${JSON.stringify(Object.keys(incomingOk))}`,
    )
    assertExactRefSchema(
      incomingOk.items,
      '#/components/schemas/IncomingTransferRequest',
      'MP-B3 GET /couriers/me/transfer-requests 200.items',
    )
  } else {
    check(false, 'MP-B3 GET /couriers/me/transfer-requests 200.items 缺失')
  }
  assertExplicitMiniBearerSecurity(
    poolDetailOp,
    'MP-B3 GET /delivery-tasks/{task_no}/pool-detail',
  )
  assertExplicitMiniBearerSecurity(
    incomingOp,
    'MP-B3 GET /couriers/me/transfer-requests',
  )
  assertExplicitMiniBearerSecurity(
    taskDetailOp,
    'MP-B3 GET /delivery-tasks/{task_no}',
  )
  assertExactRefSchema(
    taskDetailOp?.responses?.['200']?.content?.['application/json']?.schema,
    '#/components/schemas/CourierTaskDetail',
    'MP-B3 GET /delivery-tasks/{task_no} 200',
  )
  check(
    poolDetailOp?.responses?.['401']?.$ref === '#/components/responses/Unauthorized',
    'MP-B3 GET /delivery-tasks/{task_no}/pool-detail 必须声明 401 Unauthorized 响应',
  )
  check(
    incomingOp?.responses?.['401']?.$ref === '#/components/responses/Unauthorized',
    'MP-B3 GET /couriers/me/transfer-requests 必须声明 401 Unauthorized 响应',
  )
  check(
    taskDetailOp?.responses?.['401']?.$ref === '#/components/responses/Unauthorized',
    'MP-B3 GET /delivery-tasks/{task_no} 必须声明 401 Unauthorized 响应',
  )
  check(
    doc?.components?.securitySchemes?.miniBearer?.type === 'http' &&
      doc?.components?.securitySchemes?.miniBearer?.scheme === 'bearer',
    'MP-B3 components.securitySchemes 必须声明 miniBearer（http bearer）',
  )

  check(
    String(doc?.paths?.['/orders/{order_no}']?.get?.description ?? '').includes('salesperson_scope') &&
      String(doc?.paths?.['/orders/{order_no}']?.get?.description ?? '').includes('invoice.manage') &&
      String(doc?.paths?.['/orders/{order_no}']?.get?.description ?? '').includes('X-Acting-Customer-Id'),
    'MP-B3 订单详情契约必须写明本人判定、代客头与非本人 salesperson_scope/invoice.manage 口径',
  )
  check(
    String(doc?.paths?.['/orders/{order_no}/cancel']?.post?.description ?? '').includes(
      'salesperson_scope',
    ) &&
      String(doc?.paths?.['/orders/{order_no}/cancel']?.post?.description ?? '').includes(
        'invoice.manage',
      ) &&
      String(doc?.paths?.['/orders/{order_no}/cancel']?.post?.description ?? '').includes(
        'X-Acting-Customer-Id',
      ),
    'MP-B3 取消订单契约必须写明本人判定、代客头与 order.edit/发票摘要口径',
  )
  check(
    String(ordersGet?.description ?? '').includes('X-Acting-Customer-Id') &&
      String(ordersGet?.description ?? '').includes('^[0-9]+$') &&
      String(ordersGet?.description ?? '').includes('重复参数'),
    'MP-B3 GET /orders 说明必须写明代客头员工分支与 customer_id 严格解析/重复参数 422',
  )
  check(
    String(doc?.paths?.['/admin/export-jobs']?.post?.description ?? '').includes('salesperson_scope') &&
      String(doc?.paths?.['/admin/export-jobs']?.post?.description ?? '').includes(
        'customer_scope=all + salesperson_scope=self',
      ),
    'MP-B3 订单导出契约必须写明 salesperson_scope 与订单快照范围口径',
  )
  // 支付/报价详情：仅客户本人，员工与代客头不生效（第三轮安全复核）。
  const paymentDesc = [
    String(doc?.paths?.['/orders/{order_no}/payments']?.post?.description ?? ''),
    String(doc?.paths?.['/payments/{payment_no}']?.get?.description ?? ''),
    String(doc?.paths?.['/payments/{payment_no}/sync']?.post?.description ?? ''),
  ]
  for (const [index, desc] of paymentDesc.entries()) {
    check(
      desc.includes('customer') && desc.includes('X-Acting-Customer-Id') && desc.includes('403'),
      `MP-B3 支付接口[${index}]契约必须写明仅客户本人、代客头不生效与 403`,
    )
  }
  for (const [path, method] of [
    ['/orders/{order_no}/payments', 'post'],
    ['/payments/{payment_no}', 'get'],
    ['/payments/{payment_no}/sync', 'post'],
    ['/quotes/{quote_id}', 'get'],
    ['/cart', 'get'],
    ['/cart/items', 'post'],
    ['/quotes', 'post'],
    ['/orders', 'post'],
  ]) {
    check(
      Boolean(doc?.paths?.[path]?.[method]?.responses?.['403']),
      `MP-B3 ${method.toUpperCase()} ${path} 必须声明 403 响应`,
    )
  }
  // 空白归一：去掉全部空白后比对成句，避免 YAML 重排换行导致期望串误报。
  const compact = (text) => String(text ?? '').replace(/\s+/g, '')
  const hasPhrase = (text, phrase) => compact(text).includes(compact(phrase))
  const actingDesc = doc?.components?.parameters?.ActingCustomerId?.description
  check(
    hasPhrase(
      actingDesc,
      '**携带代客头但校验失败**（缺 `sales.edit`、客户不归属当前业务员、客户状态不可采购、`salesperson_scope` 不符）统一返回 403 且无副作用',
    ) &&
      hasPhrase(
        actingDesc,
        '`GET /cart`、`POST /cart/items` 等购物车读写使用**该员工本人的用户购物车**',
      ) &&
      hasPhrase(actingDesc, '`acting_customer_id` 为 null、`price_visible=false`、不展示客户价格') &&
      hasPhrase(actingDesc, '报价/下单/取价按非客户身份返回 403'),
    'MP-B3 ActingCustomerId 说明必须精确写明：携带头校验失败才 403；员工无头购物车用本人的用户购物车，报价/下单/取价 403',
  )
  check(
    !hasPhrase(actingDesc, '不满足统一返回 403') &&
      !hasPhrase(actingDesc, '读写不使用**该员工本人的用户购物车**'),
    'MP-B3 ActingCustomerId 不得保留旧宽泛口径或语义反写',
  )
  const cartGetDesc = doc?.paths?.['/cart']?.get?.description
  check(
    hasPhrase(cartGetDesc, '时读取**该员工本人的用户购物车**') &&
      hasPhrase(cartGetDesc, '`acting_customer_id` 为 null、`price_visible=false`、不展示客户价格') &&
      hasPhrase(cartGetDesc, '带代客头但校验失败') &&
      hasPhrase(cartGetDesc, '返回 403 且无副作用'),
    'MP-B3 GET /cart 说明必须写明员工无头读本人用户购物车、带代客头校验失败 403 且无副作用',
  )
  const cartItemsDesc = doc?.paths?.['/cart/items']?.post?.description
  check(
    hasPhrase(cartItemsDesc, '时写入**该员工本人的用户购物车**') &&
      hasPhrase(
        cartItemsDesc,
        '`acting_customer_id` 为 null、`price_visible=false`、不展示客户价格',
      ) &&
      hasPhrase(cartItemsDesc, '带代客头但校验失败') &&
      hasPhrase(cartItemsDesc, '返回 403 且不写入'),
    'MP-B3 POST /cart/items 说明必须写明员工无头写本人用户购物车、带代客头校验失败 403 且不写入',
  )
  // 否定反写门禁：即使保留全部关键词，也不得出现「不返回 403」或否定本人用户购物车读写。
  const cartNegations = [
    '不返回 403',
    '不会返回 403',
    '未返回 403',
    '不读取**该员工本人的用户购物车**',
    '不读取该员工本人的用户购物车',
    '不写入**该员工本人的用户购物车**',
    '不写入该员工本人的用户购物车',
    '无法读取**该员工本人的用户购物车**',
    '无法写入**该员工本人的用户购物车**',
  ]
  for (const [label, desc] of [
    ['GET /cart', cartGetDesc],
    ['POST /cart/items', cartItemsDesc],
  ]) {
    for (const bad of cartNegations) {
      check(
        !hasPhrase(desc, bad),
        `MP-B3 ${label} 说明不得出现否定反写：${bad}`,
      )
    }
  }
  const ordersDesc = ordersGet?.description
  check(
    hasPhrase(ordersDesc, '客户本人分支：所有条件叠加在会话客户 `customer_id` 之上') &&
      hasPhrase(
        ordersDesc,
        '员工分支：按下方 B-15 解析目标客户 `customer_id`，并叠加 `scope_of` 四维范围',
      ) &&
      !hasPhrase(ordersDesc, '所有条件都叠加在会话客户 `customer_id` 之上'),
    'MP-B3 GET /orders 说明必须分分支精确表述，不得保留旧的全量叠加口径',
  )
  for (const name of ['page', 'page_size']) {
    const param = (doc?.paths?.['/admin/orders']?.get?.parameters ?? []).find(
      (item) => item?.name === name,
    )
    check(
      String(param?.description ?? '').includes('422'),
      `MP-B3 /admin/orders ${name} 契约必须写明非整数/重复参数 JSON 422`,
    )
  }
  check(
    String(doc?.paths?.['/quotes/{quote_id}']?.get?.description ?? '').includes(
      'X-Acting-Customer-Id',
    ) &&
      String(doc?.paths?.['/quotes/{quote_id}']?.get?.description ?? '').includes('customer'),
    'MP-B3 报价详情契约必须写明仅客户本人、代客头不生效',
  )
  for (const path of ['/orders', '/admin/orders']) {
    const params = doc?.paths?.[path]?.get?.parameters ?? []
    for (const name of ['page', 'page_size']) {
      const param = params.find((item) => item?.name === name)
      check(
        String(param?.description ?? '').includes('越界夹紧'),
        `MP-B3 ${path} ${name} 契约必须写明越界夹紧口径`,
      )
      check(
        param?.schema?.type === 'integer' &&
          typeof param?.schema?.minimum === 'undefined' &&
          typeof param?.schema?.maximum === 'undefined',
        `MP-B3 ${path} ${name} 必须仅声明 integer（删除 minimum/maximum，越界夹紧不 422）`,
      )
    }
  }

  for (const marker of [
    'B-01',
    'B-02',
    'B-05',
    'B-06',
    'B-07',
    'B-08',
    'B-12',
    'B-13',
    'B-15',
    'B-16',
    '不新增权限码',
    '领取前脱敏',
    'access.denied',
    'cost.view',
    'can_view_cost',
    '成本红线',
    '精确闭集',
    'invoice.manage',
    'salesperson_scope',
  ]) {
    check(raw.includes(marker), `MP-B3 契约缺少口径标记 ${marker}`)
  }
}

// ---------- 3k. V2-B-05 常购清单 + V2-B-06 装修商品网格 ids 批量 ----------
{
  check(
    raw.includes('\n  /customers/me/frequent-products:\n'),
    '缺少 V2-B-05 常购清单端点 /customers/me/frequent-products（R10 契约先行）',
  )
  const productsParams = doc?.paths?.['/products']?.get?.parameters ?? []
  const idsParam = productsParams.find((item) => item?.name === 'ids')
  check(Boolean(idsParam), 'V2-B-06 /products 缺少 ids 批量查询参数')
  if (idsParam) {
    const description = String(idsParam.description ?? '')
    check(description.includes('去重后 1..100 个'), 'V2-B-06 /products ids 契约必须写明上限 1..100')
    check(
      description.includes("products.status='on'"),
      'V2-B-06 /products ids 契约必须写明固定只返回上架商品',
    )
    check(
      description.includes('不返回库存字段'),
      'V2-B-06 /products ids 契约必须写明不返回库存字段',
    )
    check(
      description.includes('不返回任何价格字段'),
      'V2-B-06 /products ids 契约必须写明游客/未审核不返回价格',
    )
  }
  const schemaFields = {
    FrequentProductList: ['items', 'page', 'window_days'],
    FrequentProduct: [
      'product_id',
      'sku_id',
      'sku_unit_id',
      'name',
      'spec_text',
      'unit_name',
      'cover_key',
      'min_order_qty',
      'order_count',
      'total_qty',
      'last_unit_price_cent',
      'last_ordered_at',
    ],
  }
  for (const [name, fields] of Object.entries(schemaFields)) {
    const start = raw.indexOf(`\n    ${name}:\n`)
    check(start >= 0, `契约缺少 V2-B-05 schema ${name}`)
    if (start < 0) continue
    const rest = raw.slice(start)
    const next = rest.slice(1).search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
    const block = next < 0 ? rest : rest.slice(0, next + 1)
    for (const field of fields) {
      check(new RegExp(`^ +${field}:`, 'm').test(block), `V2-B-05 ${name} 缺少字段 ${field}`)
    }
  }
  const summary = schemaProperties('ProductSummary')
  check(summary.has('spec_text'), 'V2-B-06 ProductSummary 缺少字段 spec_text')
  const pageDescription = String(doc?.paths?.['/pages/{slug}']?.get?.description ?? '')
  check(
    pageDescription.includes('不返回商品价格或库存字段'),
    'V2-B-06 /pages/{slug} 契约必须写明不返回商品价格或库存字段',
  )
  for (const marker of [
    '仅客户本人',
    '近 365 天',
    'pending_payment',
    'sellable=true',
    'page.total=命中数',
    'product_grid.ref_ids',
    '下架/草稿/停售/停用单位',
  ]) {
    check(raw.includes(marker), `V2-B-05/06 契约缺少口径标记 ${marker}`)
  }
}

// ---------- 3l. V2-B-08 发票号/发票文件字段闭集与下载鉴权契约 ----------
{
  const sortedList = (iter) => [...iter].sort()
  const sameSetV2 = (a, b) =>
    JSON.stringify(sortedList(a)) === JSON.stringify(sortedList(b))
  const typeOfV2 = (schema) => {
    if (!schema) return null
    return Array.isArray(schema.type) ? sortedList(schema.type) : schema.type ?? null
  }
  const expectTypeV2 = (schema, expected, label) => {
    check(Boolean(schema), `V2-B-08 ${label} 缺失`)
    if (!schema) return
    const want = Array.isArray(expected) ? sortedList(expected) : expected
    check(
      JSON.stringify(typeOfV2(schema)) === JSON.stringify(want),
      `V2-B-08 ${label} 类型必须为 ${JSON.stringify(want)}，实际 ${JSON.stringify(typeOfV2(schema))}`,
    )
  }

  const appSchema = doc?.components?.schemas?.InvoiceApplication
  check(Boolean(appSchema), 'V2-B-08 缺少 InvoiceApplication schema')
  const appFields = [
    'application_no',
    'order_no',
    'customer_id',
    'title_type',
    'title_name',
    'tax_no',
    'amount_requested_cent',
    'status',
    'reject_reason',
    'available_cent',
    'reviewed_by',
    'reviewed_at',
    'invoice_no',
    'invoice_status',
    'issued_date',
    'invoice_file_id',
  ]
  check(
    sameSetV2(schemaProperties('InvoiceApplication'), appFields),
    `V2-B-08 InvoiceApplication 字段集合必须精确为 ${sortedList(appFields).join(', ')}（实际 ${sortedList(schemaProperties('InvoiceApplication')).join(', ')}）`,
  )
  check(
    appSchema?.additionalProperties === false,
    'V2-B-08 InvoiceApplication 必须声明 additionalProperties: false（字段闭集）',
  )
  const appProps = appSchema?.properties ?? {}
  expectTypeV2(appProps.invoice_no, ['string', 'null'], 'InvoiceApplication.invoice_no')
  expectTypeV2(appProps.invoice_status, ['string', 'null'], 'InvoiceApplication.invoice_status')
  expectTypeV2(appProps.issued_date, ['string', 'null'], 'InvoiceApplication.issued_date')
  expectTypeV2(
    appProps.invoice_file_id,
    ['integer', 'null'],
    'InvoiceApplication.invoice_file_id',
  )
  check(
    appProps.issued_date?.format === 'date',
    'V2-B-08 InvoiceApplication.issued_date 必须为 format: date',
  )
  check(
    appProps.invoice_file_id?.format === 'int64',
    'V2-B-08 InvoiceApplication.invoice_file_id 必须为 format: int64',
  )
  check(
    Array.isArray(appProps.invoice_status?.enum) &&
      sameSetV2(appProps.invoice_status.enum, [
        'issued',
        'partially_red_flushed',
        'fully_red_flushed',
        null,
      ]),
    'V2-B-08 InvoiceApplication.invoice_status 必须为 issued/partially_red_flushed/fully_red_flushed/null 闭集',
  )
  for (const field of ['invoice_no', 'invoice_status', 'issued_date', 'invoice_file_id']) {
    check(
      (appSchema?.required ?? []).includes(field),
      `V2-B-08 InvoiceApplication.required 必须包含 ${field}（未开票显式 null）`,
    )
    check(
      !Object.prototype.hasOwnProperty.call(appProps, 'file_url'),
      'V2-B-08 InvoiceApplication 不得出现 file_url',
    )
  }

  const invoiceSchema = doc?.components?.schemas?.Invoice
  check(Boolean(invoiceSchema), 'V2-B-08 缺少 Invoice schema')
  const invoiceFields = [
    'invoice_no',
    'application_no',
    'order_no',
    'invoice_type',
    'amount_cent',
    'red_flushed_cent',
    'status',
    'issued_date',
    'file_id',
    'file_version',
    'red_flushes',
  ]
  check(
    sameSetV2(schemaProperties('Invoice'), invoiceFields),
    `V2-B-08 Invoice 字段集合必须精确为 ${sortedList(invoiceFields).join(', ')}（实际 ${sortedList(schemaProperties('Invoice')).join(', ')}）`,
  )
  check(
    invoiceSchema?.additionalProperties === false,
    'V2-B-08 Invoice 必须声明 additionalProperties: false（字段闭集）',
  )
  const invoiceProps = invoiceSchema?.properties ?? {}
  check(
    !Object.prototype.hasOwnProperty.call(invoiceProps, 'file_url'),
    'V2-B-08 Invoice 不得出现 file_url（唯一文件字段为 file_id）',
  )
  check(
    String(invoiceProps.file_id?.description ?? '').includes('GET /files/{file_id}'),
    'V2-B-08 Invoice.file_id 说明必须写明下载走 GET /files/{file_id}',
  )

  const orderInvoice = doc?.components?.schemas?.Order?.properties?.invoice
  check(Boolean(orderInvoice), 'V2-B-08 缺少 Order.invoice 摘要 schema')
  if (orderInvoice) {
    for (const field of [
      'application_no',
      'status',
      'title_type',
      'title_name',
      'tax_no',
      'amount_requested_cent',
      'reject_reason',
      'reviewed_at',
      'invoice_no',
      'invoice_status',
      'issued_date',
      'invoice_file_id',
    ]) {
      check(
        Boolean(orderInvoice.properties?.[field]),
        `V2-B-08 Order.invoice 缺少字段 ${field}`,
      )
    }
    expectTypeV2(
      orderInvoice.properties?.issued_date,
      ['string', 'null'],
      'Order.invoice.issued_date',
    )
    check(
      orderInvoice.properties?.issued_date?.format === 'date',
      'V2-B-08 Order.invoice.issued_date 必须为 format: date',
    )
    expectTypeV2(
      orderInvoice.properties?.invoice_file_id,
      ['integer', 'null'],
      'Order.invoice.invoice_file_id',
    )
    check(
      !Object.prototype.hasOwnProperty.call(
        orderInvoice.properties ?? {},
        'file_url',
      ),
      'V2-B-08 Order.invoice 不得出现 file_url',
    )
    check(
      orderInvoice.additionalProperties === false,
      'V2-B-08 Order.invoice 必须声明 additionalProperties: false（字段闭集）',
    )
    check(
      String(orderInvoice.description ?? '').includes('invoice.manage') &&
        String(orderInvoice.description ?? '').includes('不返回 `file_url`'),
      'V2-B-08 Order.invoice 说明必须写明 invoice.manage 口径与不返回 file_url',
    )
  }

  const filesGet = doc?.paths?.['/files/{file_id}']?.get
  check(Boolean(filesGet), 'V2-B-08 缺少 GET /files/{file_id} 契约')
  if (filesGet) {
    for (const code of ['200', '401', '403', '404', '500']) {
      check(
        Boolean(filesGet.responses?.[code]),
        `V2-B-08 GET /files/{file_id} 缺少 ${code} 响应`,
      )
    }
    const filesDesc = String(filesGet.description ?? '')
    for (const marker of [
      '仅发票所属客户本人',
      'invoice.manage',
      '四维数据范围',
      'salesperson_scope',
      'orders.salesperson_id',
      '统一返回 404',
      '不泄露文件是否存在',
      '404 不可枚举仅限发票附件',
      'request_id',
      'GET /files/0',
      '403 `FORBIDDEN`',
      "visibility='private'",
      'invoice_file_id',
      '不提供 `file_url`',
      'GET /files/{file_id}',
      '拜访打卡照片',
      'customer_visit_checkins.photo_file_id = files.id',
      'files.created_by = 当前会话 user_id',
      '恰好唯一绑定 1 条',
      'POST /sales/visits',
      'ux_visit_checkins_photo_file',
      '422/403',
      'Cache-Control: private, no-store',
      'Content-Disposition: attachment',
      'X-Content-Type-Options: nosniff',
    ]) {
      check(
        filesDesc.includes(marker),
        `V2-B-08 GET /files/{file_id} 鉴权/私有存储说明缺少口径标记：${marker}`,
      )
    }
  }

}

// ---------- 3m. 邀请归因注册（fix/miniprogram-sales-invite-attribution） ----------
{
  const appPost = doc?.paths?.['/customers/applications']?.post
  const props =
    appPost?.requestBody?.content?.['application/json']?.schema?.properties ?? {}
  check(
    Boolean(props.invite_token),
    '邀请归因注册：POST /customers/applications 请求体缺少 invite_token 字段',
  )
  check(
    props.invite_token?.maxLength === 128,
    `邀请归因注册：invite_token 必须声明 maxLength=128（实际 ${props.invite_token?.maxLength}）`,
  )
  const inviteDesc = String(props.invite_token?.description ?? '')
  for (const marker of [
    '最长 128 字符',
    '仅新建申请与驳回重提',
    'kind=salesperson',
    'status=active',
    '驳回重提可按新邀请改归属',
    'pending/approved/disabled 不写归属',
    '无效、过期',
    '邀请行停用或业务员停用一律忽略',
    '不阻断注册',
  ]) {
    check(
      inviteDesc.includes(marker),
      `邀请归因注册：invite_token 契约说明缺少口径标记 ${marker}`,
    )
  }

  const reviewSalesperson =
    doc?.paths?.['/admin/customers/{customer_id}/review']?.post?.requestBody
      ?.content?.['application/json']?.schema?.properties?.salesperson_id
  const reviewSalespersonDesc = String(reviewSalesperson?.description ?? '')
  for (const marker of [
    '显式传入时必须存在、kind=salesperson 且启用',
    '同事务写一条归属变更记录',
    '已有归属（含邀请归因）保留原业务员',
  ]) {
    check(
      reviewSalespersonDesc.includes(marker),
      `邀请归因注册：审核 salesperson_id 描述缺少口径标记 ${marker}`,
    )
  }

  const customerResolve = doc?.paths?.['/invites/{token}/resolve']?.post
  const customerResolveDesc = String(customerResolve?.responses?.['200']?.description ?? '')
  for (const marker of ['不改归属', '注册申请邀请归因', 'salesperson_name']) {
    check(
      customerResolveDesc.includes(marker),
      `邀请归因注册：客户侧 resolve 描述缺少口径标记 ${marker}`,
    )
  }
  // B-CONTRACT-1：resolve 404 文案必须区分「邀请行已停用」与「已过期」，
  // 防止回退成旧版「已停用」含糊表述而丢失行级停用语义。
  const customerResolve404 = String(customerResolve?.responses?.['404']?.description ?? '')
  check(
    customerResolve404.includes('邀请不存在/邀请行已停用/已过期'),
    '邀请归因注册(B-CONTRACT-1)：客户侧 resolve 404 文案必须含「邀请不存在/邀请行已停用/已过期」',
  )
  const customerResolveProps =
    customerResolve?.responses?.['200']?.content?.['application/json']?.schema?.properties ?? {}
  check(
    Boolean(customerResolveProps.salesperson_name),
    '邀请归因注册：客户侧 resolve 响应缺少 salesperson_name',
  )
  // D10：resolve 返回 attributable 布尔 + 不含敏感信息的原因码。
  check(
    customerResolveProps.attributable?.type === 'boolean',
    '邀请归因注册(D10)：客户侧 resolve 响应缺少 attributable(boolean)',
  )
  // B-CONTRACT-1：可空枚举须 type 同时含 string 与 null（可归因时运行时返回 null）。
  check(
    Array.isArray(customerResolveProps.attribution_blocked_reason?.type) &&
      customerResolveProps.attribution_blocked_reason.type.includes('string') &&
      customerResolveProps.attribution_blocked_reason.type.includes('null'),
    '邀请归因注册(D10)：客户侧 attribution_blocked_reason 必须 type=[string,"null"]',
  )
  // B-SEC-1：原因码 enum 精确为 [inactive_salesperson, null]，attributable 描述含 kind=salesperson 且 status=active。
  check(
    Array.isArray(customerResolveProps.attribution_blocked_reason?.enum) &&
      customerResolveProps.attribution_blocked_reason.enum.length === 2 &&
      customerResolveProps.attribution_blocked_reason.enum[0] === 'inactive_salesperson' &&
      customerResolveProps.attribution_blocked_reason.enum[1] === null,
    '邀请归因注册(D10/B-SEC-1)：客户侧 attribution_blocked_reason 必须 enum=[inactive_salesperson,null]',
  )
  check(
    String(customerResolveProps.attributable?.description ?? '')
      .includes('kind=salesperson') &&
      String(customerResolveProps.attributable?.description ?? '').includes('status=active'),
    '邀请归因注册(D10/B-SEC-1)：客户侧 attributable 描述须为「kind=salesperson 且 status=active」',
  )

  const salesResolve = doc?.paths?.['/sales/invites/{token}/resolve']?.post
  const salesResolveDesc = String(salesResolve?.description ?? '')
  for (const marker of ['不改归属', '注册申请邀请归因', 'salesperson_name']) {
    check(
      salesResolveDesc.includes(marker),
      `邀请归因注册：业务员侧 resolve 描述缺少口径标记 ${marker}`,
    )
  }
  const salesResolveProps =
    salesResolve?.responses?.['200']?.content?.['application/json']?.schema?.properties ?? {}
  check(
    Boolean(salesResolveProps.salesperson_name),
    '邀请归因注册：业务员侧 resolve 响应缺少 salesperson_name',
  )
  check(
    salesResolveProps.attributable?.type === 'boolean',
    '邀请归因注册(D10)：业务员侧 resolve 响应缺少 attributable(boolean)',
  )
  // B-CONTRACT-1：业务员侧同口径可空枚举。
  check(
    Array.isArray(salesResolveProps.attribution_blocked_reason?.type) &&
      salesResolveProps.attribution_blocked_reason.type.includes('string') &&
      salesResolveProps.attribution_blocked_reason.type.includes('null'),
    '邀请归因注册(D10)：业务员侧 attribution_blocked_reason 必须 type=[string,"null"]',
  )
  check(
    Array.isArray(salesResolveProps.attribution_blocked_reason?.enum) &&
      salesResolveProps.attribution_blocked_reason.enum.length === 2 &&
      salesResolveProps.attribution_blocked_reason.enum[0] === 'inactive_salesperson' &&
      salesResolveProps.attribution_blocked_reason.enum[1] === null,
    '邀请归因注册(D10/B-SEC-1)：业务员侧 attribution_blocked_reason 必须 enum=[inactive_salesperson,null]',
  )
  // B-CONTRACT-1：业务员侧与顾客侧对称——attributable 描述标记护栏（kind=salesperson 且 status=active）。
  check(
    String(salesResolveProps.attributable?.description ?? '').includes('kind=salesperson') &&
      String(salesResolveProps.attributable?.description ?? '').includes('status=active'),
    '邀请归因注册(B-CONTRACT-1)：业务员侧 attributable 描述须含 kind=salesperson 且 status=active 口径',
  )
  // B-CONTRACT-1：业务员侧 resolve 404 文案护栏（与顾客侧同口径「邀请行已停用」）。
  const salesResolve404 = String(salesResolve?.responses?.['404']?.description ?? '')
  check(
    salesResolve404.includes('邀请不存在/邀请行已停用/已过期'),
    '邀请归因注册(B-CONTRACT-1)：业务员侧 resolve 404 文案须含「邀请不存在/邀请行已停用/已过期」',
  )

  // D10：注册响应新增 attribution_applied。
  const appRespProps =
    appPost?.responses?.['200']?.content?.['application/json']?.schema?.properties ?? {}
  check(
    appRespProps.attribution_applied?.type === 'boolean',
    '邀请归因注册(D10)：POST /customers/applications 200 响应缺少 attribution_applied(boolean)',
  )
  // B-SEC-1 负向变异护栏：attribution_applied 描述必须列明三种 true 情形与幂等语义，
  // 防止有人把口径改回「仅 attributed 为 true」而遗漏 reassigned/kept_existing。
  const appAttrDesc = String(appRespProps.attribution_applied?.description ?? '')
  for (const marker of [
    'reassigned',
    'kept_existing',
    'inactive_salesperson',
    'state_not_eligible',
    '幂等',
  ]) {
    check(
      appAttrDesc.includes(marker),
      `邀请归因注册(D10/B-SEC-1)：attribution_applied 描述缺少口径/幂等标记 ${marker}`,
    )
  }
}

// N3：动态零引用检查（覆盖全部 components.schemas；Session 为 M0 基线已知例外）
{
  const schemas = Object.keys(doc?.components?.schemas ?? {})
  const refsBySchema = new Map(schemas.map((name) => [name, new Set()]))
  const collectRefs = (node, context) => {
    if (Array.isArray(node)) {
      for (const item of node) collectRefs(item, context)
      return
    }
    if (!node || typeof node !== 'object') return
    if (typeof node.$ref === 'string') {
      const m = node.$ref.match(/^#\/components\/schemas\/([A-Za-z0-9_]+)$/)
      if (m && refsBySchema.has(m[1])) refsBySchema.get(m[1]).add(context ?? 'paths')
    }
    for (const value of Object.values(node)) collectRefs(value, context)
  }
  collectRefs(doc?.paths ?? {}, null)
  collectRefs(doc?.components?.responses ?? {}, null)
  collectRefs(doc?.components?.parameters ?? {}, null)
  for (const [name, schema] of Object.entries(doc?.components?.schemas ?? {})) {
    collectRefs(schema, name)
  }
  const BASELINE_UNREFERENCED = new Set(['Session'])
  const unreferenced = schemas.filter((name) => {
    const contexts = refsBySchema.get(name) ?? new Set()
    return ![...contexts].some((context) => context !== name)
  })
  for (const name of BASELINE_UNREFERENCED) {
    check(schemas.includes(name), `基线白名单 schema 不存在：${name}`)
  }
  const unexpected = unreferenced.filter((name) => !BASELINE_UNREFERENCED.has(name))
  check(
    unexpected.length === 0,
    `存在零引用 schema（components.schemas 均需被路径/其它 schema 引用）：${unexpected.join(', ')}`,
  )
}

  return failures
}

function main() {
  const here = dirname(fileURLToPath(import.meta.url))
  const raw = readFileSync(join(here, 'openapi.yaml'), 'utf8')
  const failures = validateContract(raw)
  if (failures.length > 0) {
    console.error('契约校验失败：')
    for (const failure of failures) console.error(`  - ${failure}`)
    process.exit(1)
  }
  console.log('契约校验通过：servers=/api/v1，Error 含 request_id，409 平铺，details 为数组，错误码含 INTERNAL 且无 NOT_IMPLEMENTED；M2 九个错误码、多券字段与新增端点齐全；M3 五个新错误码、缺口端点与 M3-14 配送端端点、PrintView 四字段与回单聚合口径齐全；M4 22 个错误码、83 条路径与关键字段齐全，B3/S13 手工入库 3 条路径与 ManualStockIn 成本双条件/成本必填/幂等口径齐全，M5-00 定向发放批次 3 条路径与 CouponBatch 字段齐全、M5-00b 只读预览路径与 CouponBatchPreview 字段齐全，M5-01 装修 14 条路径与 Page/PageVersion/PageComponent/PageComponentInput/DecorationSlot 字段及版本单调/公开文件/草稿归档口径齐全，M5-02 素材 4 条路径与 Material/HomeLayout/PublishedPage/PublishedComponent/PageRollbackResult 字段及公开上传/sanitize 口径齐全，M5-03 通知 7 条路径与 NotificationItem/Preference/Template/Settings/ResendResult 字段及 9 节点/本地适配器/订阅未触达口径齐全，M5-04 报表/导出 7 条路径与 DailyOrderReportRow/DailyStockReportRow/ReportSnapshot/ExportJob 字段及成本双条件/已确认期间不可变/异步导出与私有文件口径齐全，M5-05 归档/工作台 6 条路径与 ArchiveBatch/ArchivedOrderRow/ArchivedStockRow/DashboardSummary 字段及 24/12 月保留期/冷表只追加/成本双条件 cost_total 可空/超时回收与手工取消/按 batch_id 校验/REPEATABLE READ/工作台按订单去重口径齐全，契约阻塞四项（公告槽位 notices/订单筛选/商品详情与加购/配送分页与收益口径单笔配送费）齐全，PC 后台客户模块（客户详情/编辑/启停/等级调整、审核人/审核时间、等级归属与等级价引用计数）契约齐全，$ref 无悬空')
}

if (
  process.argv[1] !== undefined &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  main()
}
