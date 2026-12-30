// 契约守卫自身的负向回归（标准 YAML 解析器 yaml 见 contracts/package.json）：防 fail-open。
//
// 口径：1 正向 + 12 组负向（展开 152 个变异）。
// 正向：当前 openapi.yaml 必须零失败；
// 负向：逐组改坏契约文本，守卫必须失败且给出可定位信息：
//   1) 路径级 200 绑定（18）：pool-detail 5、delivery-tasks items 1、delivery-tasks
//      根包装 6、任务详情 200 精确 $ref 4 + 缺 401 / 401 改指 Forbidden 2；
//   2) 路径级 200 绑定 inbox（7）：items 改指 DeliveryTask / anyOf/allOf 替换 /
//      items 同级 oneOf / wrapper 同级 anyOf/allOf / 缺 401；
//   3) 鉴权（13）：三个 operation 的 security: [] / 多方案 / 混匿名 / 非空 scope + 任务详情删除 security；
//   4) 闭集关键字白名单与 patternProperties（30）：原有 17 + 非对象属性
//      null/true/[]/字符串（Pool/Courier 各 4）、标量 {}/缺 type/type 含 object、
//      Pool 子树 phone_number 变体、非闭集根缺失 additionalProperties: false；
//   5) IncomingTransferRequest 组合关键字（2）：根 oneOf、属性级 oneOf 夹带手机号/成本；
//   6) N1 大厅列表隐藏手机号说明与类型（2）；
//   7) YAML 标签/重复键伪造 200（12）：三处 200 的 schema/content/application/json
//      标签重复键覆盖（9）+ 普通重复键（3）；
//   8) 标准解析器绕过回归（9）：B1 "sche\u006da" 转义重复键、B2 &k.1 别名键、
//      B3 &a!!str content 邻接，各注入三处 200；
//   9) OpenAPI 200 结构键收口（11）：Response/Media Type/content 额外键、links、headers 自定义/非标量、example/examples 藏身位、
//      非普通对象 response/media、非受审清单 miniBearer（grab）非 JSON；
//   10) 标准解析器文档模型收口（8）：B-1 非字符串键（200 前后顺序/200.0/0xC8）4 + B-2 %YAML/%TAG/合并键 4；
//   11) 继承 miniBearer 与 responses/200/content 强制（35）：7 个继承端点 text/plain、charset、内联手机号/成本 21 +
//      responses null/[]、缺 200、缺 content 4 + P-DEL-1 agreements headers example/type 2 +
//      P-DEL-2 print-jobs confirm/fail、transfer accept/reject 缺 content 4 + PoolTaskDetail items image_key 真字段变异 4。
//   12) B-CONTRACT-1（5）：attribution_blocked_reason enum 去 null / type 退纯 string、
//      attribution_applied 描述删 kept_existing / 幂等 marker、resolve 404 文案回退缺「邀请行已停用」。
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'
import { test } from 'node:test'
import { parseDocument } from 'yaml'
import { validateContract } from './check.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const baseline = readFileSync(join(here, 'openapi.yaml'), 'utf8')

const TASK_PATH = '/delivery-tasks/{task_no}'
const POOL_PATH = '/delivery-tasks/{task_no}/pool-detail'
const INBOX_PATH = '/couriers/me/transfer-requests'

let mutationTotal = 0

function mutatePath(raw, path, mutate) {
  const marker = `\n  ${path}:\n`
  const start = raw.indexOf(marker)
  assert.notEqual(start, -1, `openapi.yaml 缺少路径 ${path}`)
  const bodyStart = start + marker.length
  const rest = raw.slice(bodyStart)
  const next = rest.search(/\n {2}\/[^\n]+:\n/)
  const body = next < 0 ? rest : rest.slice(0, next)
  const suffix = next < 0 ? '' : rest.slice(next)
  return raw.slice(0, bodyStart) + mutate(body) + suffix
}

function mutateSchema(raw, name, mutate) {
  const marker = `\n    ${name}:\n`
  const start = raw.indexOf(marker)
  assert.notEqual(start, -1, `openapi.yaml 缺少 schema ${name}`)
  const bodyStart = start + marker.length
  const rest = raw.slice(bodyStart)
  const next = rest.search(/\n {4}[A-Za-z0-9_]+:\s*\n/)
  const body = next < 0 ? rest : rest.slice(0, next)
  const suffix = next < 0 ? '' : rest.slice(next)
  return raw.slice(0, bodyStart) + mutate(body) + suffix
}

function failuresOf(raw) {
  return validateContract(raw)
}

function expectFailure(raw, label, includes) {
  mutationTotal += 1
  const failures = failuresOf(raw)
  assert.ok(failures.length > 0, `${label}：守卫必须失败（当前未报错，fail-open）`)
  for (const phrase of includes) {
    assert.ok(
      failures.some((item) => item.includes(phrase)),
      `${label}：失败信息应包含「${phrase}」，实际：\n${failures.join('\n')}`,
    )
  }
}

function assertMutationIncludes(block, needle, label) {
  assert.ok(block.includes(needle), `${label}：基线缺少待变异片段`)
  return block
}

const EVIL_200_SCHEMA = [
  '                type: object',
  '                properties:',
  '                  receiver_phone: { type: string }',
  '                  estimated_delivery_fee_cent: { type: integer }',
].join('\n')

// 在三处受审 200 的 schema/content/application/json 层级插入重复键（可带 YAML 标签前缀）。
function duplicate200Key(raw, path, level, keyLabel) {
  return mutatePath(raw, path, (body) => {
    const marker = "        '200':\n"
    const start = body.indexOf(marker)
    assert.notEqual(start, -1, `${path} 缺少 200 响应`)
    const after = body.slice(start + marker.length)
    const nextMatch = after.match(/\n {8}'[0-9]{3}':/)
    const next = nextMatch ? nextMatch.index : -1
    const block = next < 0 ? after : after.slice(0, next)
    const suffix = next < 0 ? '' : after.slice(next)
    const prefix = keyLabel ? `${keyLabel} ` : ''
    let extra
    if (level === 'schema') {
      extra = `\n              ${prefix}schema:\n${EVIL_200_SCHEMA}`
    } else if (level === 'content') {
      extra = `\n          ${prefix}content:\n            application/json:\n              schema:\n${EVIL_200_SCHEMA}`
    } else {
      extra = `\n            ${prefix}application/json:\n              schema:\n${EVIL_200_SCHEMA}`
    }
    return body.slice(0, start + marker.length) + block + extra + suffix
  })
}

// B1/B2/B3：标准解析器绕过注入（旧自研词法 fail-open，标准解析器+AST 审计必须拒绝）。
function injectBypass200(raw, path, kind) {
  return mutatePath(raw, path, (body) => {
    const marker = "        '200':\n"
    const start = body.indexOf(marker)
    assert.notEqual(start, -1, `${path} 缺少 200 响应`)
    const after = body.slice(start + marker.length)
    const nextMatch = after.match(/\n {8}'[0-9]{3}':/)
    const next = nextMatch ? nextMatch.index : -1
    const block = next < 0 ? after : after.slice(0, next)
    const suffix = next < 0 ? '' : after.slice(next)
    let extra
    if (kind === 'B1') {
      const escapedSchemaKey = '"sche' + '\\u006da":'
      extra = `\n              ${escapedSchemaKey}\n${EVIL_200_SCHEMA}`
    } else if (kind === 'B2') {
      extra = "\n              anchor_holder: &k.1 leak\n              *k.1 : 1"
    } else if (kind === 'B3') {
      extra = `\n          &a!!str content:\n            application/json:\n              schema:\n${EVIL_200_SCHEMA}`
    } else {
      throw new Error(`未知注入类型 ${kind}`)
    }
    return body.slice(0, start + marker.length) + block + extra + suffix
  })
}

// 在指定 200 的响应/媒体层级追加 JSON 片段（每行按给定缩进），用于结构键收口负向。
function appendTo200(raw, path, lines) {
  return mutatePath(raw, path, (body) => {
    const marker = "        '200':\n"
    const start = body.indexOf(marker)
    assert.notEqual(start, -1, `${path} 缺少 200 响应`)
    const after = body.slice(start + marker.length)
    const nextMatch = after.match(/\n {8}'[0-9]{3}':/)
    const next = nextMatch ? nextMatch.index : -1
    const block = next < 0 ? after : after.slice(0, next)
    const suffix = next < 0 ? '' : after.slice(next)
    const extra = '\n' + lines.join('\n')
    return body.slice(0, start + marker.length) + block + extra + suffix
  })
}

// B-1：在 200 响应旁注入替代数字/十六进制键（非字符串键）的 200 响应块。
function injectAlt200Key(raw, path, keyLiteral, position) {
  return mutatePath(raw, path, (body) => {
    const marker = "        '200':\n"
    const idx = body.indexOf(marker)
    assert.notEqual(idx, -1, `${path} 缺少 200 响应`)
    const after = body.slice(idx + marker.length)
    const nextMatch = after.match(/\n {8}'[0-9]{3}':/)
    const end = nextMatch ? idx + marker.length + nextMatch.index : body.length
    const altLines = [
      `        ${keyLiteral}:`,
      '          description: OK',
      '          content:',
      '            application/json:',
      '              schema:',
      EVIL_200_SCHEMA,
    ].join('\n')
    if (position === 'before') {
      return body.slice(0, idx) + altLines + '\n' + body.slice(idx)
    }
    return body.slice(0, end) + '\n' + altLines + body.slice(end)
  })
}

// 将指定 200 的 application/json 媒体键替换为其它 key（如 text/plain 或带 charset）。
function replace200MediaKey(raw, path, newMediaKeyLiteral) {
  return mutatePath(raw, path, (body) => {
    const marker = "        '200':\n"
    const idx = body.indexOf(marker)
    assert.notEqual(idx, -1, `${path} 缺少 200 响应`)
    const after = body.slice(idx + marker.length)
    const nextMatch = after.match(/\n {8}'[0-9]{3}':/)
    const next = nextMatch ? nextMatch.index : -1
    const block = next < 0 ? after : after.slice(0, next)
    const suffix = next < 0 ? '' : after.slice(next)
    const target = '            application/json:'
    assertMutationIncludes(block, target, `${path} 200 media`)
    const newBlock = block.replace(target, `            ${newMediaKeyLiteral}:`)
    return body.slice(0, idx + marker.length) + newBlock + suffix
  })
}

function remove200Response(raw, path) {
  return mutatePath(raw, path, (body) => {
    const marker = "        '200':\n"
    const idx = body.indexOf(marker)
    assert.notEqual(idx, -1, `${path} 缺少 200 响应`)
    const after = body.slice(idx + marker.length)
    const nextMatch = after.match(/\n {8}'[0-9]{3}':/)
    const end = nextMatch ? idx + marker.length + nextMatch.index : body.length
    const tail = body.slice(end)
    return body.slice(0, idx) + (tail.startsWith('\n') ? tail.slice(1) : tail)
  })
}

function remove200Content(raw, path) {
  return mutatePath(raw, path, (body) => {
    const marker = "        '200':\n"
    const idx = body.indexOf(marker)
    assert.notEqual(idx, -1, `${path} 缺少 200 响应`)
    const after = body.slice(idx + marker.length)
    const nextMatch = after.match(/\n {8}'[0-9]{3}':/)
    const next = nextMatch ? nextMatch.index : -1
    const block = next < 0 ? after : after.slice(0, next)
    const suffix = next < 0 ? '' : after.slice(next)
    const contentIdx = block.indexOf('          content:\n')
    assert.notEqual(contentIdx, -1, `${path} 200 缺少 content`)
    return body.slice(0, idx + marker.length) + block.slice(0, contentIdx) + suffix
  })
}

// P-DEL-1：替换 200 headers 里某个标准头的 schema 行（整行替换）。
function replace200HeaderSchema(raw, path, headerName, newSchemaLine) {
  return mutatePath(raw, path, (body) => {
    const marker = "        '200':\n"
    const idx = body.indexOf(marker)
    assert.notEqual(idx, -1, `${path} 缺少 200 响应`)
    const after = body.slice(idx + marker.length)
    const nextMatch = after.match(/\n {8}'[0-9]{3}':/)
    const next = nextMatch ? nextMatch.index : -1
    const block = next < 0 ? after : after.slice(0, next)
    const suffix = next < 0 ? '' : after.slice(next)
    const headerLine = `            ${headerName}:\n`
    const headerIdx = block.indexOf(headerLine)
    assert.notEqual(headerIdx, -1, `${path} 200 缺少 ${headerName} 头`)
    const rest = block.slice(headerIdx + headerLine.length)
    const schemaLineMatch = rest.match(/^              schema: [^\n]*\n/)
    assert.notEqual(schemaLineMatch, null, `${path} 200 ${headerName} 缺少 schema 行`)
    const schemaLine = schemaLineMatch[0]
    return (
      body.slice(0, idx + marker.length) +
      block.slice(0, headerIdx + headerLine.length) +
      rest.replace(schemaLine, newSchemaLine) +
      suffix
    )
  })
}

function removeSecurityBlock(raw, path) {
  return mutatePath(raw, path, (body) => {
    const target = '      security:\n        - miniBearer: []\n'
    assertMutationIncludes(body, target, `${path} security`)
    return body.replace(target, '')
  })
}

test('正向：当前 openapi.yaml 通过（零失败）+ 纯 $ref 白名单口径 + 标准解析器交叉断言', () => {
  assert.deepEqual(failuresOf(baseline), [])
  // BOM 开头归一化后仍应通过；BOM 不能绕过 %YAML/%TAG 指令拒绝。
  assert.deepEqual(failuresOf('\uFEFF' + baseline), [])
  assert.ok(
    failuresOf('\uFEFF' + '%YAML 1.1\n---\n' + baseline).some((item) =>
      item.includes('禁止 YAML 文档指令'),
    ),
  )

  // 标准解析器交叉断言：同一文件用 yaml 解析出的三处 200 绑定必须保持原样。
  const standardDoc = parseDocument(baseline, { uniqueKeys: true })
  assert.deepEqual(standardDoc.errors, [])
  const standard = standardDoc.toJS()
  assert.deepEqual(
    standard.paths['/delivery-tasks/{task_no}'].get.responses['200'].content['application/json'].schema,
    { $ref: '#/components/schemas/CourierTaskDetail' },
  )
  assert.deepEqual(
    standard.paths['/delivery-tasks/{task_no}/pool-detail'].get.responses['200'].content[
      'application/json'
    ].schema,
    { $ref: '#/components/schemas/PoolTaskDetail' },
  )
  assert.deepEqual(
    standard.paths['/couriers/me/transfer-requests'].get.responses['200'].content[
      'application/json'
    ].schema,
    {
      type: 'array',
      items: { $ref: '#/components/schemas/IncomingTransferRequest' },
    },
  )

  // 白名单 $ref 口径与 assertRefsStrictAndClosed 一致：纯 $ref 属性不得被判为标量多余关键字。
  const pureRef = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target =
      '        remark: { type: string, description: 订单备注（配送备注）；无备注为空串 }'
    assertMutationIncludes(body, target, 'PoolDetail remark')
    return body.replace(
      target,
      "        remark:\n          $ref: '#/components/schemas/DeliveryTask'",
    )
  })
  const refFailures = failuresOf(pureRef)
  assert.ok(refFailures.length > 0, '纯 $ref 改指仍应被字段类型等其它守卫拦截')
  assert.equal(
    refFailures.some(
      (item) =>
        item.includes('纯 $ref 属性') ||
        item.includes('发现多余关键字 $ref'),
    ),
    false,
    `纯 $ref 属性不得被白名单误报：\n${refFailures.join('\n')}`,
  )
})

test('负向 1/11：路径级 200 绑定 pool-detail / delivery-tasks / task detail（18 个变异）', () => {
  const refLine = "                $ref: '#/components/schemas/PoolTaskDetail'"

  const changedRef = mutatePath(baseline, POOL_PATH, (body) => {
    assertMutationIncludes(body, refLine, 'pool 200 $ref')
    return body.replace(refLine, "                $ref: '#/components/schemas/DeliveryTask'")
  })
  expectFailure(changedRef, 'pool-detail 200 改指 DeliveryTask', ['pool-detail 200', 'PoolTaskDetail'])

  for (const key of ['anyOf', 'allOf']) {
    const replaced = mutatePath(baseline, POOL_PATH, (body) => {
      assertMutationIncludes(body, refLine, 'pool 200 $ref')
      return body.replace(
        refLine,
        `                ${key}:\n                  - $ref: '#/components/schemas/PoolTaskDetail'`,
      )
    })
    expectFailure(replaced, `pool-detail 200 用 ${key} 替换 $ref`, ['pool-detail 200', '精确等于'])
  }

  const siblingOneOf = mutatePath(baseline, POOL_PATH, (body) => {
    assertMutationIncludes(body, refLine, 'pool 200 $ref')
    return body.replace(
      refLine,
      `${refLine}\n                oneOf:\n                  - type: object\n                    properties:\n                      receiver_phone: { type: string }`,
    )
  })
  expectFailure(siblingOneOf, 'pool-detail 200 同级 oneOf 夹带', ['pool-detail 200', '精确等于'])

  const no401 = mutatePath(baseline, POOL_PATH, (body) => {
    const target = "        '401':\n          $ref: '#/components/responses/Unauthorized'\n"
    assertMutationIncludes(body, target, 'pool 401')
    return body.replace(target, '')
  })
  expectFailure(no401, 'pool-detail 缺 401', ['pool-detail', '401'])

  const tasksItemsRef = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = "                      $ref: '#/components/schemas/DeliveryTask'"
    assertMutationIncludes(body, target, 'delivery-tasks 200.items.items $ref')
    return body.replace(target, "                      $ref: '#/components/schemas/DeliveryTaskDetail'")
  })
  expectFailure(tasksItemsRef, 'GET /delivery-tasks 200.items 改指带成本/恒真手机号 schema', [
    '/delivery-tasks 200.items',
    'DeliveryTask',
  ])

  const extraRootProp = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = '                properties:\n                  items:'
    assertMutationIncludes(body, target, 'delivery-tasks 200 properties')
    return body.replace(
      target,
      '                properties:\n                  extra: { type: string }\n                  items:',
    )
  })
  expectFailure(extraRootProp, 'GET /delivery-tasks 200 根包装多属性', [
    '/delivery-tasks 200 根包装 properties',
    'items/meta',
  ])

  const missingRequired = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = '                required: [items, meta]'
    assertMutationIncludes(body, target, 'delivery-tasks 200 required')
    return body.replace(target, '                required: [items]')
  })
  expectFailure(missingRequired, 'GET /delivery-tasks 200 根包装 required 缺失 meta', [
    '/delivery-tasks 200 根包装 required',
    'items/meta',
  ])

  const rootOneOf = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = '              schema:\n                type: object\n                required: [items, meta]'
    assertMutationIncludes(body, target, 'delivery-tasks 200 root')
    return body.replace(
      target,
      '              schema:\n                type: object\n                oneOf:\n                  - type: object\n                required: [items, meta]',
    )
  })
  expectFailure(rootOneOf, 'GET /delivery-tasks 200 根包装 oneOf', [
    '/delivery-tasks 200 根包装禁止 oneOf',
  ])

  const rootPattern = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = '              schema:\n                type: object\n                required: [items, meta]'
    assertMutationIncludes(body, target, 'delivery-tasks 200 root')
    return body.replace(
      target,
      '              schema:\n                type: object\n                patternProperties:\n                  x_:\n                    type: object\n                required: [items, meta]',
    )
  })
  expectFailure(rootPattern, 'GET /delivery-tasks 200 根包装 patternProperties', [
    '/delivery-tasks 200 根包装禁止 patternProperties',
  ])

  const metaRef = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = "                  meta:\n                    $ref: '#/components/schemas/PageMeta'"
    assertMutationIncludes(body, target, 'delivery-tasks 200 meta')
    return body.replace(
      target,
      "                  meta:\n                    $ref: '#/components/schemas/DeliveryTask'",
    )
  })
  expectFailure(metaRef, 'GET /delivery-tasks 200.meta 改指 DeliveryTask', [
    '/delivery-tasks 200.meta',
    'PageMeta',
  ])

  const extraRootKeyword = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = '              schema:\n                type: object\n                required: [items, meta]'
    assertMutationIncludes(body, target, 'delivery-tasks 200 root')
    return body.replace(
      target,
      '              schema:\n                type: object\n                nullable: true\n                required: [items, meta]',
    )
  })
  expectFailure(extraRootKeyword, 'GET /delivery-tasks 200 根包装未知关键字', [
    '200 根包装仅允许',
    'nullable',
  ])

  const taskDetailRef = "                $ref: '#/components/schemas/CourierTaskDetail'"
  const taskDetailSiblingProps = mutatePath(baseline, '/delivery-tasks/{task_no}', (body) => {
    assertMutationIncludes(body, taskDetailRef, 'task detail 200 $ref')
    return body.replace(
      taskDetailRef,
      `${taskDetailRef}\n                properties:\n                  estimated_delivery_fee_cent: { type: integer }`,
    )
  })
  expectFailure(taskDetailSiblingProps, '任务详情 200 同级 properties 夹带成本字段', [
    '/delivery-tasks/{task_no} 200',
    'CourierTaskDetail',
  ])

  const taskDetailSiblingDesc = mutatePath(baseline, '/delivery-tasks/{task_no}', (body) => {
    assertMutationIncludes(body, taskDetailRef, 'task detail 200 $ref')
    return body.replace(taskDetailRef, `${taskDetailRef}\n                description: 绕过绑定`)
  })
  expectFailure(taskDetailSiblingDesc, '任务详情 200 同级 description', [
    '/delivery-tasks/{task_no} 200',
    'CourierTaskDetail',
  ])

  for (const key of ['allOf', 'oneOf']) {
    const wrapped = mutatePath(baseline, '/delivery-tasks/{task_no}', (body) => {
      assertMutationIncludes(body, taskDetailRef, 'task detail 200 $ref')
      return body.replace(
        taskDetailRef,
        `                ${key}:\n                  - $ref: '#/components/schemas/CourierTaskDetail'`,
      )
    })
    expectFailure(wrapped, `任务详情 200 用 ${key} 包装`, [
      '/delivery-tasks/{task_no} 200',
      'CourierTaskDetail',
    ])
  }

  const taskNo401 = mutatePath(baseline, TASK_PATH, (body) => {
    const target = "        '401':\n          $ref: '#/components/responses/Unauthorized'\n"
    assertMutationIncludes(body, target, 'task detail 401')
    return body.replace(target, '')
  })
  expectFailure(taskNo401, '任务详情缺 401', ['GET /delivery-tasks/{task_no}', '401'])

  const task401Forbidden = mutatePath(baseline, TASK_PATH, (body) => {
    const target = "        '401':\n          $ref: '#/components/responses/Unauthorized'"
    assertMutationIncludes(body, target, 'task detail 401')
    return body.replace(target, "        '401':\n          $ref: '#/components/responses/Forbidden'")
  })
  expectFailure(task401Forbidden, '任务详情 401 改指 Forbidden', [
    'GET /delivery-tasks/{task_no}',
    '401 Unauthorized',
  ])
})

test('负向 2/11：路径级 200 绑定 inbox（7 个变异）', () => {
  const itemsRef = "                  $ref: '#/components/schemas/IncomingTransferRequest'"

  const changedRef = mutatePath(baseline, INBOX_PATH, (body) => {
    assertMutationIncludes(body, itemsRef, 'inbox items $ref')
    return body.replace(itemsRef, "                  $ref: '#/components/schemas/DeliveryTask'")
  })
  expectFailure(changedRef, 'inbox 200.items 改指 DeliveryTask', [
    'transfer-requests 200.items',
    'IncomingTransferRequest',
  ])

  for (const key of ['anyOf', 'allOf']) {
    const replaced = mutatePath(baseline, INBOX_PATH, (body) => {
      assertMutationIncludes(body, itemsRef, 'inbox items $ref')
      return body.replace(
        itemsRef,
        `                  ${key}:\n                    - $ref: '#/components/schemas/IncomingTransferRequest'`,
      )
    })
    expectFailure(replaced, `inbox 200.items 用 ${key} 替换 $ref`, [
      'transfer-requests 200.items',
      '精确等于',
    ])
  }

  const siblingOneOf = mutatePath(baseline, INBOX_PATH, (body) => {
    assertMutationIncludes(body, itemsRef, 'inbox items $ref')
    return body.replace(
      itemsRef,
      `${itemsRef}\n                  oneOf:\n                    - $ref: '#/components/schemas/DeliveryTask'`,
    )
  })
  expectFailure(siblingOneOf, 'inbox 200.items 同级 oneOf', [
    'transfer-requests 200.items',
    '精确等于',
  ])

  for (const key of ['anyOf', 'allOf']) {
    const wrapperCombinator = mutatePath(baseline, INBOX_PATH, (body) => {
      const wrapper = '                type: array\n                items:'
      assertMutationIncludes(body, wrapper, 'inbox 200 array wrapper')
      return body.replace(
        wrapper,
        `                type: array\n                ${key}:\n                  - type: object\n                items:`,
      )
    })
    expectFailure(wrapperCombinator, `inbox 200 wrapper 同级 ${key}`, [
      'transfer-requests 200 schema',
      key,
    ])
  }

  const no401 = mutatePath(baseline, INBOX_PATH, (body) => {
    const target = "        '401':\n          $ref: '#/components/responses/Unauthorized'\n"
    assertMutationIncludes(body, target, 'inbox 401')
    return body.replace(target, '')
  })
  expectFailure(no401, 'inbox 缺 401', ['transfer-requests', '401'])
})

test('负向 3/11：鉴权 security（13 个变异：[] / 多方案 / 混匿名 / 非空 scope / 删除回落全局）', () => {
  const secBlock = '      security:\n        - miniBearer: []\n'
  for (const path of [POOL_PATH, INBOX_PATH, TASK_PATH]) {
    const empty = mutatePath(baseline, path, (body) => {
      assertMutationIncludes(body, secBlock, `${path} security`)
      return body.replace(secBlock, '      security: []\n')
    })
    expectFailure(empty, `${path} security: []`, [path, 'security'])

    const multiScheme = mutatePath(baseline, path, (body) => {
      assertMutationIncludes(body, secBlock, `${path} security`)
      return body.replace(
        secBlock,
        '      security:\n        - miniBearer: []\n        - pcSession: []\n',
      )
    })
    expectFailure(multiScheme, `${path} 多方案 security`, [path, '必须精确为'])

    const mixedAnonymous = mutatePath(baseline, path, (body) => {
      assertMutationIncludes(body, secBlock, `${path} security`)
      return body.replace(secBlock, '      security:\n        - miniBearer: []\n        - {}\n')
    })
    expectFailure(mixedAnonymous, `${path} 混匿名 security`, [path, '匿名'])

    const nonEmptyScope = mutatePath(baseline, path, (body) => {
      assertMutationIncludes(body, secBlock, `${path} security`)
      return body.replace(secBlock, '      security:\n        - miniBearer: [read]\n')
    })
    expectFailure(nonEmptyScope, `${path} 非空 scope security`, [path, '必须精确为'])
  }

  const taskSecurityRemoved = removeSecurityBlock(baseline, TASK_PATH)
  expectFailure(taskSecurityRemoved, '任务详情删除 security 回落全局', [
    'GET /delivery-tasks/{task_no} 必须显式声明 security',
    '禁止隐式继承全局',
  ])
})

const PATTERN_BLOCK =
  "      patternProperties:\n        x_:\n          type: object\n          properties:\n            receiver_phone: { type: string }\n            cost_price: { type: integer }\n"
const NESTED_PATTERN_BLOCK =
  "          patternProperties:\n            x_:\n              type: object\n              properties:\n                receiver_phone: { type: string }\n                cost_price: { type: integer }\n"

test('负向 4/11：闭集关键字白名单、属性对象与 patternProperties（30 个变异）', () => {
  const incomingRoot = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '      type: object\n      additionalProperties: false\n'
    assertMutationIncludes(body, target, 'Incoming root')
    return body.replace(target, `${target}${PATTERN_BLOCK}`)
  })
  expectFailure(incomingRoot, 'IncomingTransferRequest 根 patternProperties', [
    'IncomingTransferRequest',
    'patternProperties',
    'receiver_phone',
    'cost_price',
  ])

  const incomingProperty = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '        task_no: { type: string }'
    assertMutationIncludes(body, target, 'Incoming task_no')
    return body.replace(
      target,
      `        task_no:\n          type: string\n${NESTED_PATTERN_BLOCK}`,
    )
  })
  expectFailure(incomingProperty, 'IncomingTransferRequest 标量属性 patternProperties', [
    'IncomingTransferRequest.properties.task_no',
    'patternProperties',
    'receiver_phone',
    'cost_price',
  ])

  const poolRoot = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = '      type: object\n      additionalProperties: false\n'
    assertMutationIncludes(body, target, 'Pool root')
    return body.replace(target, `${target}${PATTERN_BLOCK}`)
  })
  expectFailure(poolRoot, 'PoolTaskDetail 根 patternProperties', [
    'PoolTaskDetail',
    'patternProperties',
    'cost_price',
  ])

  const poolItems = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = '          items:\n            type: object\n            additionalProperties: false\n'
    assertMutationIncludes(body, target, 'Pool items.items')
    const nested =
      "          items:\n            type: object\n            additionalProperties: false\n            patternProperties:\n              x_:\n                type: object\n                properties:\n                  receiver_phone: { type: string }\n                  cost_price: { type: integer }\n"
    return body.replace(target, nested)
  })
  expectFailure(poolItems, 'PoolTaskDetail.items.items 嵌套 patternProperties', [
    'PoolTaskDetail',
    'patternProperties',
    'cost_price',
  ])

  const courierRoot = mutateSchema(baseline, 'CourierTaskDetail', (body) => {
    const target = '      type: object\n      additionalProperties: false\n'
    assertMutationIncludes(body, target, 'Courier root')
    return body.replace(target, `${target}${PATTERN_BLOCK}`)
  })
  expectFailure(courierRoot, 'CourierTaskDetail 根 patternProperties（同类闭集对象）', [
    'CourierTaskDetail',
    'patternProperties',
    'cost_price',
  ])

  const deliveryTaskPattern = mutateSchema(baseline, 'DeliveryTask', (body) => {
    const target = '      type: object\n      properties:\n'
    assertMutationIncludes(body, target, 'DeliveryTask root')
    return body.replace(
      target,
      '      type: object\n      patternProperties:\n        x_:\n          type: object\n      properties:\n',
    )
  })
  expectFailure(deliveryTaskPattern, 'DeliveryTask 根 patternProperties', [
    'DeliveryTask',
    'patternProperties',
  ])

  const schemaNames = ['PoolTaskDetail', 'CourierTaskDetail']
  for (const name of schemaNames) {
    for (const [variant, replacement] of [
      ['type:object', 'items: { type: object }'],
      ['{}', 'items: {}'],
    ]) {
      const mutated = mutateSchema(baseline, name, (body) => {
        const target = '        allowed_actions:\n          type: array\n          items: { type: string }'
        assertMutationIncludes(body, target, `${name} allowed_actions`)
        return body.replace(
          target,
          `        allowed_actions:\n          type: array\n          ${replacement}`,
        )
      })
      expectFailure(mutated, `${name}.allowed_actions.items 改为 ${variant}`, [
        `${name}.allowed_actions.items`,
        'type: string',
      ])
    }
  }

  for (const name of schemaNames) {
    const mutated = mutateSchema(baseline, name, (body) => {
      const target = '        remark: { type: string, description: 订单备注（配送备注）；无备注为空串 }'
      assertMutationIncludes(body, target, `${name} remark`)
      return body.replace(
        target,
        '        remark:\n          type: object\n          properties:\n            receiver_phone: { type: string }\n            cost_price: { type: integer }',
      )
    })
    expectFailure(mutated, `${name}.remark 改为 type:object 夹带手机号/成本`, [
      `${name}.properties.remark`,
      'type 含 object',
      'additionalProperties: false',
    ])
  }

  const poolItemsPhone = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = "              image_key: { type: [string, 'null'] }\n"
    assertMutationIncludes(body, target, 'PoolTaskDetail items image_key')
    return body.replace(
      target,
      `${target}              receiver_phone:\n                type: object\n                additionalProperties: false\n                properties:\n                  value: { type: string }\n`,
    )
  })
  expectFailure(poolItemsPhone, 'PoolTaskDetail.items 嵌套闭集声明 receiver_phone', [
    'PoolTaskDetail.properties.items.items.properties.receiver_phone',
    'receiver_phone',
  ])

  const courierNestedTargets = [
    '            required: [order_item_id, product_name, spec_text, unit_name, qty, image_key]\n',
    '            required: [at, event, result, operator]\n',
    '          items:\n            type: object\n            additionalProperties: false\n            required: [request_id, task_no, from_courier_id, to_courier_id, initiated_by, status,\n',
    '        sign:\n          type: object\n          nullable: true\n          additionalProperties: false\n',
  ]
  for (const [index, target] of courierNestedTargets.entries()) {
    const mutated = mutateSchema(baseline, 'CourierTaskDetail', (body) => {
      assertMutationIncludes(body, target, `Courier nested target ${index}`)
      if (target.startsWith('            required:')) {
        return body.replace(
          target,
          `            if:\n              type: string\n            then:\n              type: string\n${target}`,
        )
      }
      if (target.startsWith('          items:')) {
        const requiredAnchor =
          '            required: [request_id, task_no, from_courier_id, to_courier_id, initiated_by, status,\n                       reason, created_at, decided_at]\n'
        assertMutationIncludes(body, requiredAnchor, 'Courier transfers items required')
        return body.replace(
          requiredAnchor,
          `${requiredAnchor}            if:\n              type: string\n            then:\n              type: string\n`,
        )
      }
      return body.replace(
        target,
        `${target}          if:\n            type: string\n          then:\n            type: string\n`,
      )
    })
    expectFailure(mutated, `CourierTaskDetail 嵌套闭集 if/then #${index}`, [
      'CourierTaskDetail',
      'if',
      'then',
    ])
  }

  for (const name of schemaNames) {
    for (const [label, replacement] of [
      ['null', 'null'],
      ['true', 'true'],
      ['[]', '[]'],
      ['字符串', '"string"'],
    ]) {
      const mutated = mutateSchema(baseline, name, (body) => {
        const target = '        task_no: { type: string }'
        assertMutationIncludes(body, target, `${name} task_no`)
        return body.replace(target, `        task_no: ${replacement}`)
      })
      expectFailure(mutated, `${name}.task_no 根标量改为 ${label}`, [
        `${name}.properties.task_no`,
        '必须是普通对象',
      ])
    }
  }

  const emptyScalar = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '        task_no: { type: string }'
    assertMutationIncludes(body, target, 'Incoming task_no')
    return body.replace(target, '        task_no: {}')
  })
  expectFailure(emptyScalar, '标量属性为空对象 {}', [
    'IncomingTransferRequest.properties.task_no',
    '空 schema',
  ])

  const missingType = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '        task_no: { type: string }'
    assertMutationIncludes(body, target, 'Incoming task_no')
    return body.replace(target, '        task_no: { description: 缺失类型 }')
  })
  expectFailure(missingType, '标量属性缺少 type', [
    'IncomingTransferRequest.properties.task_no',
    '显式声明 type',
  ])

  const objectInTypeArray = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '        task_no: { type: string }'
    assertMutationIncludes(body, target, 'Incoming task_no')
    return body.replace(target, '        task_no: { type: [string, object] }')
  })
  expectFailure(objectInTypeArray, "标量 type: ['string','object']", [
    'IncomingTransferRequest.properties.task_no',
    'type 含 object',
  ])

  const phoneNumberVariant = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = "              image_key: { type: [string, 'null'] }\n"
    assertMutationIncludes(body, target, 'Pool items image_key')
    return body.replace(
      target,
      `${target}              phone_number: { type: string }\n`,
    )
  })
  expectFailure(phoneNumberVariant, 'Pool 子树 phone_number 变体', [
    'PoolTaskDetail.properties.items.items.properties.phone_number',
    '含 phone',
  ])

  const nonClosedFallback = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = '      type: object\n      additionalProperties: false\n'
    assertMutationIncludes(body, target, 'Pool root')
    return body.replace(
      target,
      '      type: object\n      additionalProperties: true\n      if:\n        type: string\n',
    )
  })
  expectFailure(nonClosedFallback, '闭集根缺 additionalProperties:false 且含未知关键字', [
    'PoolTaskDetail 闭集节点必须声明 additionalProperties: false',
    '非闭集回退',
  ])
})

test('负向 5/11：IncomingTransferRequest 组合关键字（2 个变异：根/属性 oneOf 夹带）', () => {
  const rootOneOf = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '      type: object\n      additionalProperties: false\n'
    assertMutationIncludes(body, target, 'Incoming root')
    return body.replace(
      target,
      `${target}      oneOf:\n        - type: object\n          properties:\n            receiver_phone: { type: string }\n            cost_price: { type: integer }\n`,
    )
  })
  expectFailure(rootOneOf, 'IncomingTransferRequest 根 oneOf', [
    'IncomingTransferRequest',
    'oneOf',
    'receiver_phone',
    'cost_price',
  ])

  const propOneOf = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '        task_no: { type: string }'
    assertMutationIncludes(body, target, 'Incoming task_no')
    return body.replace(
      target,
      '        task_no:\n          type: string\n          oneOf:\n            - type: string\n              properties:\n                receiver_phone: { type: string }\n                cost_price: { type: integer }',
    )
  })
  expectFailure(propOneOf, 'IncomingTransferRequest.task_no oneOf', [
    'IncomingTransferRequest.properties.task_no',
    'oneOf',
    'receiver_phone',
    'cost_price',
  ])
})

test('负向 6/11：N1 大厅列表隐藏手机号守卫（2 个变异）', () => {
  const descBroken = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = '**抢单前隐藏电话（N1）**：`scope=pool` 大厅列表的 `receiver_phone` 固定返回 `null`'
    assertMutationIncludes(body, target, 'N1 desc')
    return body.replace(target, '**收件资料完整展示**：`scope=pool` 大厅列表的 `receiver_phone` 固定返回 `null`')
  })
  expectFailure(descBroken, 'GET /delivery-tasks 去掉 N1 隐藏手机号口径', ['/delivery-tasks', 'scope=pool'])

  const typeBroken = mutateSchema(baseline, 'DeliveryTask', (body) => {
    const target =
      "        receiver_phone:\n          type: [string, 'null']\n          description: 客户手机号；`scope=pool` 大厅列表领取前固定为 null，抢单后本人任务/详情可见"
    assertMutationIncludes(body, target, 'DeliveryTask receiver_phone')
    return body.replace(target, '        receiver_phone: { type: string }')
  })
  expectFailure(typeBroken, 'DeliveryTask.receiver_phone 去掉 null 类型', [
    'DeliveryTask.receiver_phone',
    'scope=pool',
  ])
})

test('负向 7/11：三处 200 的 schema/content/application/json 标签重复键与普通重复键（12 个变异）', () => {
  const paths = [
    '/delivery-tasks/{task_no}',
    '/delivery-tasks/{task_no}/pool-detail',
    '/couriers/me/transfer-requests',
  ]
  const levels = ['schema', 'content', 'application/json']
  const tags = [
    ['!', '!<tag:yaml.org,2002:str>', '!local'],
    ['!!str', '!', '!<tag:yaml.org,2002:str>'],
    ['!<tag:yaml.org,2002:str>', '!!str', '!local'],
  ]
  for (let p = 0; p < paths.length; p++) {
    for (let l = 0; l < levels.length; l++) {
      const level = levels[l]
      const tag = tags[p][l]
      const mutated = duplicate200Key(baseline, paths[p], level, tag)
      expectFailure(mutated, `${paths[p]} 200 ${level} 标签重复键`, [
        '不支持的 YAML 扩展特性',
      ])
    }
    // 普通重复键：每个路径轮换覆盖一层（schema/content/application/json）
    const level = levels[p]
    const plainMutated = duplicate200Key(baseline, paths[p], level, '')
    expectFailure(plainMutated, `${paths[p]} 200 ${level} 普通重复键`, [
      '映射存在重复键',
    ])
  }

})

test('负向 8/11：B1 转义键 / B2 &k.1 别名键 / B3 &a!!str 邻接注入三处 200（9 个变异）', () => {
  const paths = [
    '/delivery-tasks/{task_no}',
    '/delivery-tasks/{task_no}/pool-detail',
    '/couriers/me/transfer-requests',
  ]
  const cases = [
    ['B1', '"sche\\u006da" 转义重复键', ['映射存在重复键']],
    ['B2', '&k.1 别名键', ['不支持的 YAML 扩展特性', 'Alias', 'anchor']],
    ['B3', '&a!!str content 邻接', ['不支持的 YAML 扩展特性', 'anchor']],
  ]
  for (const path of paths) {
    for (const [kind, label, includes] of cases) {
      const mutated = injectBypass200(baseline, path, kind)
      expectFailure(mutated, `${path} 200 ${label}`, includes)
    }
  }

})

test('负向 9/11：OpenAPI 200 Response / Media Type / content 结构键收口（11 个变异）', () => {
  const extraResponseKey = appendTo200(baseline, '/delivery-tasks/{task_no}', [
    '          schema: { type: object }',
  ])
  expectFailure(extraResponseKey, '200 Response 额外 schema 键', [
    'OpenAPI 200 Response 仅允许 description/content/headers/x-*',
  ])

  const extraMediaType = appendTo200(baseline, '/delivery-tasks/{task_no}/pool-detail', [
    '            text/plain:',
    '              schema: { type: string }',
  ])
  expectFailure(extraMediaType, '受审 200 content 额外 text/plain 媒体类型', [
    "200 content 必须精确等于 ['application/json']",
    'text/plain',
  ])

  const extraMediaKey = appendTo200(baseline, '/couriers/me/transfer-requests', [
    '              bogus: 1',
  ])
  expectFailure(extraMediaKey, '200 Media Type 额外 bogus 键', [
    'OpenAPI 200 Media Type 仅允许 schema/x-*',
  ])

  const extraLinks = appendTo200(baseline, '/delivery-tasks/{task_no}', ['          links: {}'])
  expectFailure(extraLinks, '200 Response 额外 links 键', [
    'OpenAPI 200 Response 仅允许 description/content/headers/x-*',
    'links',
  ])

  const customHeader = appendTo200(baseline, '/delivery-tasks/{task_no}', [
    '          headers:',
    '            X-Receiver-Phone:',
    '              schema: { type: string }',
  ])
  expectFailure(customHeader, '200 headers 自定义收件信息头', [
    '200 headers 仅允许标准标量头',
    'X-Receiver-Phone',
  ])

  const objectHeader = appendTo200(baseline, '/delivery-tasks/{task_no}', [
    '          headers:',
    '            ETag:',
    '              schema:',
    '                type: object',
    '                properties:',
    '                  receiver_phone: { type: string }',
  ])
  expectFailure(objectHeader, '200 headers 非标量 schema', [
    'schema 仅允许标量关键字',
    '只允许标准标量类型',
  ])

  const mediaExample = appendTo200(baseline, '/delivery-tasks/{task_no}', [
    '              example: { receiver_phone: "13800000000" }',
  ])
  expectFailure(mediaExample, '200 Media Type 额外 example', [
    'OpenAPI 200 Media Type 仅允许 schema/x-*',
    'example',
  ])

  const mediaExamples = appendTo200(baseline, '/delivery-tasks/{task_no}', [
    '              examples:',
    '                leak:',
    '                  value: { receiver_phone: "13800000000" }',
  ])
  expectFailure(mediaExamples, '200 Media Type 额外 examples', [
    'OpenAPI 200 Media Type 仅允许 schema/x-*',
    'examples',
  ])

  const mediaNotMap = mutatePath(baseline, '/delivery-tasks/{task_no}', (body) => {
    const target =
      "            application/json:\n              schema:\n                $ref: '#/components/schemas/CourierTaskDetail'"
    assertMutationIncludes(body, target, 'task detail 200 media')
    return body.replace(target, '            application/json: not-a-map')
  })
  expectFailure(mediaNotMap, '200 Media Type 非普通对象', [
    'Media Type application/json 必须是普通对象',
  ])

  const responseNotObject = mutatePath(
    baseline,
    '/delivery-tasks/{task_no}/pool-detail',
    (body) => {
      const target =
        "        '200':\n          description: OK\n          content:\n            application/json:\n              schema:\n                $ref: '#/components/schemas/PoolTaskDetail'"
      assertMutationIncludes(body, target, 'pool detail 200 response')
      return body.replace(target, "        '200': not-a-map")
    },
  )
  expectFailure(responseNotObject, '200 Response 非普通对象', [
    '200 Response 必须是普通对象',
  ])

  const grabTextPlain = mutatePath(baseline, '/delivery-tasks/{task_no}/grab', (body) => {
    const target =
      "          content:\n            application/json:\n              schema:\n                $ref: '#/components/schemas/DeliveryTask'"
    assertMutationIncludes(body, target, 'grab 200 content')
    return body.replace(
      target,
      "          content:\n            text/plain:\n              schema:\n                $ref: '#/components/schemas/DeliveryTask'",
    )
  })
  expectFailure(grabTextPlain, 'miniBearer grab 200 content 非 JSON', [
    "POST /delivery-tasks/{task_no}/grab 200 content 必须精确等于 ['application/json']",
    'text/plain',
  ])

})

test('负向 10/11：B-1 非字符串键与 B-2 指令/合并键文档模型收口（8 个变异）', () => {
  // B-1：200 与 '200' 两种先后顺序、浮点 200.0、十六进制 0xC8
  const intBefore = injectAlt200Key(baseline, '/delivery-tasks/{task_no}', '200', 'before')
  expectFailure(intBefore, '200 整型键在 \'200\' 之前', ['非字符串映射键'])
  const intAfter = injectAlt200Key(baseline, '/delivery-tasks/{task_no}', '200', 'after')
  expectFailure(intAfter, '200 整型键在 \'200\' 之后', ['非字符串映射键'])
  const floatKey = injectAlt200Key(
    baseline,
    '/delivery-tasks/{task_no}/pool-detail',
    '200.0',
    'before',
  )
  expectFailure(floatKey, '200.0 浮点键', ['非字符串映射键', '200.0'])
  const hexKey = injectAlt200Key(
    baseline,
    '/couriers/me/transfer-requests',
    '0xC8',
    'after',
  )
  expectFailure(hexKey, '0xC8 十六进制键', ['非字符串映射键', '0xC8'])

  // B-2：%YAML 1.1 + <<: { headers: ... }、无指令合并键、同一映射两个 <<、%TAG 未使用
  const yaml11Merge = '%YAML 1.1\n---\n' + appendTo200(baseline, '/delivery-tasks/{task_no}', [
    '          <<:',
    '            headers:',
    '              X-Receiver-Phone:',
    '                schema: { type: string }',
  ])
  expectFailure(yaml11Merge, '%YAML 1.1 + << 合并键', [
    '禁止 YAML 文档指令',
    '%YAML',
    '合并键',
  ])

  const mergeNoDirective = appendTo200(
    baseline,
    '/delivery-tasks/{task_no}/pool-detail',
    ['              <<:', '                cost_price: { type: integer }'],
  )
  expectFailure(mergeNoDirective, '无指令 << 合并键', ['合并键', '<<'])

  const doubleMerge = appendTo200(baseline, '/couriers/me/transfer-requests', [
    '              <<:',
    '                a: 1',
    '              <<:',
    '                b: 2',
  ])
  expectFailure(doubleMerge, '同一映射两个 <<', ['合并键'])

  const unusedTag = '%TAG !e! tag:example.com,2000:\n---\n' + baseline
  expectFailure(unusedTag, '%TAG 未使用也必须拒绝', ['禁止 YAML 文档指令', '%TAG'])

})

test('负向 11/11：继承 miniBearer 收口与 responses/200/content 强制（35 个变异）', () => {
  const inheritedPaths = [
    '/delivery-tasks/{task_no}/sign-preview',
    '/delivery-tasks/{task_no}/reject',
    '/couriers/me/delivery-fees',
    '/couriers/me/cash-collections',
    '/delivery-notes/{note_no}/print-jobs',
    '/delivery-tasks/{task_no}/start',
    '/delivery-tasks/{task_no}/sign',
  ]
  for (const path of inheritedPaths) {
    const textPlain = replace200MediaKey(baseline, path, 'text/plain')
    expectFailure(textPlain, `${path} 200 text/plain`, [path, "200 content 必须精确等于 ['application/json']"])

    const charset = replace200MediaKey(baseline, path, "'application/json; charset=utf-8'")
    expectFailure(charset, `${path} 200 charset`, [path, "200 content 必须精确等于 ['application/json']"])

    const inline = appendTo200(baseline, path, [
      '            text/plain:',
      '              schema:',
      '                type: object',
      '                properties:',
      '                  receiver_phone: { type: string }',
      '                  cost_price: { type: integer }',
    ])
    expectFailure(inline, `${path} 200 text/plain 内联手机号/成本`, [
      path,
      "200 content 必须精确等于 ['application/json']",
      'text/plain',
    ])
  }

  const responsesNull = mutatePath(baseline, '/delivery-tasks/{task_no}/reject', (body) => {
    const idx = body.indexOf('      responses:\n')
    assert.notEqual(idx, -1, 'reject responses')
    return body.slice(0, idx) + '      responses: null\n'
  })
  expectFailure(responsesNull, 'reject responses: null', [
    'POST /delivery-tasks/{task_no}/reject responses 必须是普通对象',
  ])

  const responsesArray = mutatePath(baseline, '/delivery-tasks/{task_no}/sign-preview', (body) => {
    const idx = body.indexOf('      responses:\n')
    assert.notEqual(idx, -1, 'sign-preview responses')
    return body.slice(0, idx) + '      responses: []\n'
  })
  expectFailure(responsesArray, 'sign-preview responses: []', [
    'POST /delivery-tasks/{task_no}/sign-preview responses 必须是普通对象',
  ])

  const missing200 = remove200Response(baseline, '/delivery-tasks/{task_no}/start')
  expectFailure(missing200, 'start 缺自有 200', [
    'POST /delivery-tasks/{task_no}/start 必须声明自有 200 响应',
  ])

  const missingContent = remove200Content(baseline, '/couriers/me/cash-collections')
  expectFailure(missingContent, 'cash-collections 200 缺 content', [
    "GET /couriers/me/cash-collections 200 content 必须是普通对象且精确等于 ['application/json']",
  ])

  // P-DEL-1：header example 与 Content-Type 缺失变异（agreements 200 headers）
  const etagExampleNull = replace200HeaderSchema(
    baseline,
    '/agreements/{code}',
    'ETag',
    "              schema: { type: string, example: null }\n",
  )
  expectFailure(etagExampleNull, 'agreements 200 ETag example: null', [
    'GET /agreements/{code}',
    'schema.example 必须是标量且与 type 匹配',
  ])

  const cacheControlTypeBroken = replace200HeaderSchema(
    baseline,
    '/agreements/{code}',
    'Cache-Control',
    "              schema: { type: string, enum: [no-cache], example: 123 }\n",
  )
  expectFailure(cacheControlTypeBroken, 'agreements 200 Cache-Control example 与 type 不匹配', [
    'GET /agreements/{code}',
    'schema.example 必须是标量且与 type 匹配',
  ])

  // P-DEL-2：print-jobs confirm/fail、transfer accept/reject 的 200 缺 content 变异
  // （假 Retry-After 头已摘除，不再凑 header 样本；TransferRequest 是本轮回退的真字段，
  //  用它做 4 个字段级变异，替代原 4 个假头变异）。
  for (const path of [
    '/print-jobs/{job_id}/confirm',
    '/print-jobs/{job_id}/fail',
    '/transfer-requests/{request_id}/accept',
    '/transfer-requests/{request_id}/reject',
  ]) {
    const contentRemoved = remove200Content(baseline, path)
    expectFailure(contentRemoved, `${path} 200 缺 content`, [
      path,
      "200 content 必须是普通对象且精确等于 ['application/json']",
    ])
  }

  // 真字段变异（替代原 4 个假 Retry-After 头变异）：
  //   PoolTaskDetail.items[].image_key 是闭集受审节点，用它做 4 个真实字段变异——
  //   空对象、缺 type、type 含 object、type 改 integer。
  const poolImageEmpty = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = "              image_key: { type: [string, 'null'] }\n"
    assertMutationIncludes(body, target, 'Pool items image_key')
    return body.replace(target, '              image_key: {}\n')
  })
  expectFailure(poolImageEmpty, 'PoolTaskDetail.items[].image_key 标量为空对象 {}', [
    'PoolTaskDetail.properties.items.items.properties.image_key',
    '空 schema',
  ])

  const poolImageMissingType = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = "              image_key: { type: [string, 'null'] }\n"
    assertMutationIncludes(body, target, 'Pool items image_key')
    return body.replace(target, '              image_key: { description: 缺失类型 }\n')
  })
  expectFailure(poolImageMissingType, 'PoolTaskDetail.items[].image_key 标量缺 type', [
    'PoolTaskDetail.properties.items.items.properties.image_key',
    '显式声明 type',
  ])

  const poolImageTypeObject = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = "              image_key: { type: [string, 'null'] }\n"
    assertMutationIncludes(body, target, 'Pool items image_key')
    return body.replace(target, "              image_key: { type: [string, 'object'] }\n")
  })
  expectFailure(poolImageTypeObject, 'PoolTaskDetail.items[].image_key type 含 object', [
    'PoolTaskDetail.properties.items.items.properties.image_key',
    'type 含 object',
  ])

  const poolImageTypeChanged = mutateSchema(baseline, 'PoolTaskDetail', (body) => {
    const target = "              image_key: { type: [string, 'null'] }\n"
    assertMutationIncludes(body, target, 'Pool items image_key')
    return body.replace(target, "              image_key: { type: [integer, 'null'] }\n")
  })
  expectFailure(poolImageTypeChanged, 'PoolTaskDetail.items[].image_key type 改为 integer', [
    'PoolTaskDetail.items[].image_key',
    '类型必须为',
  ])
})

test('负向 12/12：B-CONTRACT-1 attribution_blocked_reason 可空枚举/attribution_applied 描述/404 文案（5 个变异）', () => {
  // 1) enum 去掉 null → 可空枚举护栏必须失败（运行时 attributable=true 返回 null 会 AJV 失败）
  const enumDropNull = baseline.replace(
    "                    enum: [inactive_salesperson, null]\n",
    "                    enum: [inactive_salesperson]\n",
  )
  expectFailure(enumDropNull, 'attribution_blocked_reason enum 去掉 null', [
    'attribution_blocked_reason 必须 enum=[inactive_salesperson,null]',
  ])

  // 2) type 退回纯 string（丢 null 类型）→ type 数组护栏必须失败
  const typeDropNull = baseline.replace(
    "                  attribution_blocked_reason:\n                    type: [string, 'null']\n",
    "                  attribution_blocked_reason:\n                    type: string\n",
  )
  expectFailure(typeDropNull, 'attribution_blocked_reason type 退回纯 string', [
    'attribution_blocked_reason 必须 type=[string,"null"]',
  ])

  // 3) attribution_applied 描述删掉 kept_existing marker 字面词 → 负向变异护栏必须失败
  const descDropKept = baseline.replace(
    "`kept_existing`",
    "`already_owned`",
  )
  expectFailure(descDropKept, 'attribution_applied 描述删掉 kept_existing marker', [
    'attribution_applied',
    'kept_existing',
  ])

  // 4) attribution_applied 描述删掉幂等 marker 字面词 → 护栏必须失败
  const descDropIdem = baseline.replace('响应幂等语义', '响应重复提交语义')
  expectFailure(descDropIdem, 'attribution_applied 描述删掉幂等 marker', [
    'attribution_applied',
    '幂等',
  ])

  // 5) 404 文案回退成旧版（缺「邀请行已停用」）→ 404 文案护栏必须失败
  const desc404 = baseline.replaceAll(
    '邀请不存在/邀请行已停用/已过期',
    '邀请不存在/已停用/已过期',
  )
  expectFailure(desc404, 'resolve 404 文案回退缺「邀请行已停用」', ['404'])

  // 计数护栏放在 test() 主体内，避免 Node 22 下 after 钩子失败不改变退出码。
  assert.equal(mutationTotal, 152, '负向回归必须精确展开 152 个变异')
})

test('配置中心读缺口守卫负向回归（10 个变异，独立计数）', () => {
  assert.deepEqual(validateContract(baseline), [], '正向：补齐后的 openapi.yaml 必须零失败')
  let count = 0
  const expectLocal = (raw, label, phrase) => {
    count += 1
    const failures = validateContract(raw)
    assert.ok(failures.length > 0, `${label}：必须失败（当前 fail-open）`)
    assert.ok(
      failures.some((item) => item.includes(phrase)),
      `${label}：失败信息应包含「${phrase}」，实际：\n${failures.join('\n')}`,
    )
  }

  expectLocal(
    mutatePath(baseline, '/admin/settings/drafts/{group}', (body) =>
      body.replace(/ {4}get:\n[\s\S]*?(?= {4}put:\n)/, ''),
    ),
    '删除 GET /admin/settings/drafts/{group}',
    '配置中心新端点缺失：GET /admin/settings/drafts/{group}',
  )
  expectLocal(
    mutatePath(baseline, '/admin/settings/drafts/{group}/revisions', (body) =>
      body.replace('GroupRevisionListView', 'SettingsStateView'),
    ),
    'revisions 200 改指 SettingsStateView',
    '200 必须引用 GroupRevisionListView',
  )
  expectLocal(
    mutateSchema(baseline, 'SettingsStateView', (body) =>
      body.replace(', sun_code, map, payment]', ', map, payment]'),
    ),
    'SettingsStateView.required 缺 sun_code',
    'E1 读缺口守卫',
  )
  expectLocal(
    mutateSchema(baseline, 'SettingsStateView', (body) =>
      body.replace('status, public_key_pem, not_before', 'status, not_before'),
    ),
    'platform_keys.items 缺 public_key_pem required',
    'E1 读缺口守卫',
  )
  expectLocal(
    mutateSchema(baseline, 'SettingsStateView', (body) =>
      body.replace('enum: [production, development]', 'enum: [production, development, staging]'),
    ),
    'E1 environment.enum 扩出闭集',
    'E1 读缺口守卫',
  )
  expectLocal(
    mutateSchema(baseline, 'CapabilityView', (body) =>
      body.replace('environment, required_attestations, capabilities', 'environment, capabilities'),
    ),
    'CapabilityView.required 缺 required_attestations',
    'E7 读缺口守卫',
  )
  expectLocal(
    mutateSchema(baseline, 'DraftDetailView', (body) =>
      body.replace('active_values, effective_values,', 'active_values,'),
    ),
    'DraftDetailView.required 缺 effective_values',
    'DraftDetailView 草稿恢复与差异字段不完整',
  )
  expectLocal(
    mutateSchema(baseline, 'DraftDetailView', (body) =>
      body.replace('#/components/schemas/DraftSecretState', '#/components/schemas/CredentialStateView'),
    ),
    'DraftDetailView secrets_state 改指 CredentialStateView',
    'DraftDetailView 草稿恢复与差异字段不完整',
  )
  expectLocal(
    mutateSchema(baseline, 'GroupRevisionItem', (body) =>
      body.replace('[revision_no, config_version,', '[revision_no,'),
    ),
    'GroupRevisionItem.required 缺 config_version',
    'GroupRevisionListView / GroupRevisionItem 必须含 revision_no/config_version',
  )
  expectLocal(
    mutateSchema(baseline, 'GroupRevisionItem', (body) =>
      body.replace(
        '        revision_no: { type: integer, format: int64 }\n',
        '        revision_no: { type: integer, format: int64 }\n        payload: { type: object }\n',
      ),
    ),
    'GroupRevisionItem 违规下发 payload',
    'GroupRevisionListView / GroupRevisionItem 必须含 revision_no/config_version',
  )
  assert.equal(count, 10, '读缺口守卫负向回归必须展开 10 个变异')
})
