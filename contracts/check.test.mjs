// 契约守卫自身的负向回归（无第三方依赖）：防 fail-open。
//
// 口径：1 正向 + 6 组负向（展开 30 个变异）。
// 正向：当前 openapi.yaml 必须零失败；
// 负向：逐组改坏契约文本，守卫必须失败且给出可定位信息：
//   1) 路径级 200 绑定 pool-detail / delivery-tasks（6）：改指 DeliveryTask / anyOf/allOf
//      替换 $ref / 同级 oneOf 夹带 / 缺 401 / 大厅列表 items 改指带成本/恒真手机号 schema；
//   2) 路径级 200 绑定 inbox（7）：items 改指 DeliveryTask / anyOf/allOf 替换 /
//      items 同级 oneOf / wrapper 同级 anyOf/allOf / 缺 401；
//   3) 鉴权（8）：两个 operation 的 security: [] / 多方案 / 混匿名 / 非空 scope；
//   4) 闭集关键字白名单与 patternProperties（5）：Incoming 根与标量属性、Pool 根与
//      items.items、CourierTaskDetail 根通过 patternProperties 夹带手机号/成本；
//   5) IncomingTransferRequest 组合关键字（2）：根 oneOf、属性级 oneOf 夹带手机号/成本；
//   6) N1 大厅列表隐藏手机号说明与类型（2）。
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, join } from 'node:path'
import { after, test } from 'node:test'
import { validateContract } from './check.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const baseline = readFileSync(join(here, 'openapi.yaml'), 'utf8')

const POOL_PATH = '/delivery-tasks/{task_no}/pool-detail'
const INBOX_PATH = '/couriers/me/transfer-requests'

let mutationTotal = 0

after(() => {
  assert.equal(mutationTotal, 30, '负向回归必须精确展开 30 个变异')
})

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

test('正向：当前 openapi.yaml 通过（零失败）', () => {
  assert.deepEqual(failuresOf(baseline), [])
})

test('负向 1/6：路径级 200 绑定 pool-detail / delivery-tasks（6 个变异）', () => {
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
})

test('负向 2/6：路径级 200 绑定 inbox（7 个变异）', () => {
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

test('负向 3/6：鉴权 security（8 个变异：[] / 多方案 / 混匿名 / 非空 scope）', () => {
  const secBlock = '      security:\n        - miniBearer: []\n'
  for (const path of [POOL_PATH, INBOX_PATH]) {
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
})

const PATTERN_BLOCK =
  "      patternProperties:\n        x_:\n          type: object\n          properties:\n            receiver_phone: { type: string }\n            cost_price: { type: integer }\n"
const NESTED_PATTERN_BLOCK =
  "          patternProperties:\n            x_:\n              type: object\n              properties:\n                receiver_phone: { type: string }\n                cost_price: { type: integer }\n"

test('负向 4/6：闭集关键字白名单与 patternProperties（5 个变异：根/嵌套夹带手机号与成本）', () => {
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
})

test('负向 5/6：IncomingTransferRequest 组合关键字（2 个变异：根/属性 oneOf 夹带）', () => {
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

test('负向 6/6：N1 大厅列表隐藏手机号守卫（2 个变异）', () => {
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
