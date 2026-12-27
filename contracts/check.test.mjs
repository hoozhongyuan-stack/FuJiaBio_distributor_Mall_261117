// 契约守卫自身的负向回归（无第三方依赖）：防 fail-open。
//
// 正向：当前 openapi.yaml 必须零失败；
// 负向：针对安全评审指出的绕过手法逐个改坏契约文本，守卫必须失败且给出可定位信息：
//   1) 路径级 200 绑定：pool-detail 200 精确 `{ $ref: PoolTaskDetail }`；inbox 200 为
//      array 且 items 精确 `{ $ref: IncomingTransferRequest }`；同级 oneOf/anyOf/allOf
//      或改指其它 schema（如 DeliveryTask）必须失败；
//   2) 两个 operation 显式 `security: [{ miniBearer: [] }]`；缺省/空数组/匿名/换方案必须失败；
//      inbox 必须声明 401；
//   3) IncomingTransferRequest 禁止根/属性级组合关键字，oneOf 夹带手机号/成本必须失败。
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { validateContract } from './check.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const baseline = readFileSync(join(here, 'openapi.yaml'), 'utf8')

const POOL_PATH = '/delivery-tasks/{task_no}/pool-detail'
const INBOX_PATH = '/couriers/me/transfer-requests'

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
  const failures = failuresOf(raw)
  assert.ok(failures.length > 0, `${label}：守卫必须失败（当前未报错，fail-open）`)
  for (const phrase of includes) {
    assert.ok(
      failures.some((item) => item.includes(phrase)),
      `${label}：失败信息应包含「${phrase}」，实际：\n${failures.join('\n')}`,
    )
  }
}

test('契约守卫正向：当前 openapi.yaml 通过', () => {
  assert.deepEqual(failuresOf(baseline), [])
})

test('路径级 200 绑定：pool-detail 精确 $ref，改指 DeliveryTask 必须失败', () => {
  const mutated = mutatePath(baseline, POOL_PATH, (body) => {
    const target = "$ref: '#/components/schemas/PoolTaskDetail'"
    assert.ok(body.includes(target))
    return body.replace(target, "$ref: '#/components/schemas/DeliveryTask'")
  })
  expectFailure(mutated, 'pool-detail 200 改指 DeliveryTask', ['pool-detail 200', 'PoolTaskDetail'])
})

test('路径级 200 绑定：pool-detail 200 同级 oneOf/anyOf/allOf 或替换 $ref 必须失败', () => {
  for (const key of ['oneOf', 'anyOf', 'allOf']) {
    const mutated = mutatePath(baseline, POOL_PATH, (body) => {
      const target = "                $ref: '#/components/schemas/PoolTaskDetail'"
      assert.ok(body.includes(target))
      return body.replace(
        target,
        `${target}\n                ${key}:\n                  - type: object\n                    properties:\n                      receiver_phone: { type: string }`,
      )
    })
    expectFailure(mutated, `pool-detail 200 同级 ${key}`, ['pool-detail 200', '精确等于'])
  }
  const wrapped = mutatePath(baseline, POOL_PATH, (body) => {
    const target = "                $ref: '#/components/schemas/PoolTaskDetail'"
    assert.ok(body.includes(target))
    return body.replace(
      target,
      "                oneOf:\n                  - $ref: '#/components/schemas/PoolTaskDetail'",
    )
  })
  expectFailure(wrapped, 'pool-detail 200 用 oneOf 替代 $ref', ['pool-detail 200', '精确等于'])
})

test('路径级 200 绑定：inbox 200 必须 array 且 items 精确 $ref，改指 DeliveryTask/组合关键字必须失败', () => {
  const target = "                  $ref: '#/components/schemas/IncomingTransferRequest'"
  const changedRef = mutatePath(baseline, INBOX_PATH, (body) => {
    assert.ok(body.includes(target))
    return body.replace(target, "                  $ref: '#/components/schemas/DeliveryTask'")
  })
  expectFailure(changedRef, 'inbox 200.items 改指 DeliveryTask', [
    'transfer-requests 200.items',
    'IncomingTransferRequest',
  ])

  for (const key of ['oneOf', 'anyOf', 'allOf']) {
    const onItems = mutatePath(baseline, INBOX_PATH, (body) => {
      assert.ok(body.includes(target))
      return body.replace(
        target,
        `${target}\n                  ${key}:\n                    - $ref: '#/components/schemas/DeliveryTask'`,
      )
    })
    expectFailure(onItems, `inbox 200.items 同级 ${key}`, ['transfer-requests 200.items', '精确等于'])

    const onWrapper = mutatePath(baseline, INBOX_PATH, (body) => {
      const wrapper = '                type: array\n                items:'
      assert.ok(body.includes(wrapper))
      return body.replace(
        wrapper,
        `                type: array\n                ${key}:\n                  - type: object\n                items:`,
      )
    })
    expectFailure(onWrapper, `inbox 200 schema 同级 ${key}`, ['transfer-requests 200 schema', key])
  }

  const wrongShape = mutatePath(baseline, INBOX_PATH, (body) => {
    const wrapper = '                type: array\n                items:'
    assert.ok(body.includes(wrapper))
    return body.replace(
      wrapper,
      "                type: object\n                items:",
    )
  })
  expectFailure(wrongShape, 'inbox 200 非 array', ['transfer-requests 200 schema 必须为 type=array'])
})

test('鉴权守卫：两个 operation 缺省/security: []/匿名/换方案必须失败；inbox 必须声明 401', () => {
  for (const path of [POOL_PATH, INBOX_PATH]) {
    const empty = mutatePath(baseline, path, (body) => {
      const target = '      security:\n        - miniBearer: []\n'
      assert.ok(body.includes(target), `${path} 基线缺少显式 miniBearer security`)
      return body.replace(target, '      security: []\n')
    })
    expectFailure(empty, `${path} security: []`, [path, 'security'])

    const anonymous = mutatePath(baseline, path, (body) => {
      const target = '      security:\n        - miniBearer: []\n'
      assert.ok(body.includes(target))
      return body.replace(target, '      security:\n        - {}\n')
    })
    expectFailure(anonymous, `${path} security: [{}]`, [path, '匿名'])

    const omitted = mutatePath(baseline, path, (body) => {
      const target = '      security:\n        - miniBearer: []\n'
      assert.ok(body.includes(target))
      return body.replace(target, '')
    })
    expectFailure(omitted, `${path} 缺省 security`, [path, '显式声明非空 security'])

    const wrongScheme = mutatePath(baseline, path, (body) => {
      const target = '      security:\n        - miniBearer: []\n'
      assert.ok(body.includes(target))
      return body.replace(target, '      security:\n        - pcSession: []\n')
    })
    expectFailure(wrongScheme, `${path} security 换方案`, [path, '必须精确为'])
  }

  const no401 = mutatePath(baseline, INBOX_PATH, (body) => {
    const target = "        '401':\n          $ref: '#/components/responses/Unauthorized'\n"
    assert.ok(body.includes(target))
    return body.replace(target, '')
  })
  expectFailure(no401, 'inbox 缺少 401', ['transfer-requests', '401'])
})

test('N1 大厅列表守卫：scope=pool 隐藏手机号说明/类型被改坏必须失败', () => {
  const descBroken = mutatePath(baseline, '/delivery-tasks', (body) => {
    const target = '**抢单前隐藏电话（N1）**：`scope=pool` 大厅列表的 `receiver_phone` 固定返回 `null`'
    assert.ok(body.includes(target))
    return body.replace(target, '**收件资料完整展示**：`scope=pool` 大厅列表的 `receiver_phone` 固定返回 `null`')
  })
  expectFailure(descBroken, 'GET /delivery-tasks 说明去掉 scope=pool 隐藏手机号口径', [
    '/delivery-tasks',
    'scope=pool',
  ])

  const typeBroken = mutateSchema(baseline, 'DeliveryTask', (body) => {
    const target =
      "        receiver_phone:\n          type: [string, 'null']\n          description: 客户手机号；`scope=pool` 大厅列表领取前固定为 null，抢单后本人任务/详情可见"
    assert.ok(body.includes(target))
    return body.replace(
      target,
      '        receiver_phone: { type: string }',
    )
  })
  expectFailure(typeBroken, 'DeliveryTask.receiver_phone 去掉 null 类型', [
    'DeliveryTask.receiver_phone',
    'scope=pool',
  ])
})

test('IncomingTransferRequest 守卫：根/属性级组合关键字与 oneOf 夹带手机号/成本必须失败', () => {
  const rootOneOf = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '      type: object\n      additionalProperties: false\n'
    assert.ok(body.includes(target))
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

  for (const key of ['oneOf', 'anyOf', 'allOf']) {
    const propCombinator = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
      const target = '        task_no: { type: string }'
      assert.ok(body.includes(target))
      return body.replace(
        target,
        `        task_no:\n          type: string\n          ${key}:\n            - type: string\n              properties:\n                receiver_phone: { type: string }\n                cost_price: { type: integer }`,
      )
    })
    expectFailure(propCombinator, `IncomingTransferRequest.task_no ${key}`, [
      'IncomingTransferRequest.properties.task_no',
      key,
      'receiver_phone',
      'cost_price',
    ])
  }

  const directPhone = mutateSchema(baseline, 'IncomingTransferRequest', (body) => {
    const target = '        receivable_cent: { type: integer, format: int64, description: 代收金额（分；在线已付/零元为 0） }'
    assert.ok(body.includes(target))
    return body.replace(
      target,
      `${target}\n        receiver_phone: { type: string }\n        cost_price: { type: integer }`,
    )
  })
  expectFailure(directPhone, 'IncomingTransferRequest 直接夹带手机号/成本', [
    'receiver_phone',
    'cost_price',
  ])
})
