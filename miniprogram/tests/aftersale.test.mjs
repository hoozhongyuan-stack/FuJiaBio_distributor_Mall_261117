/**
 * 售后纯逻辑与请求层口径断言（node --test，无额外依赖）。
 *
 * 用 TypeScript 编译器把 `utils/*.ts` 转成 CommonJS 后直接执行；相对依赖走同一套加载器，
 * 需要隔离的模块（`./request`、`./session`）注入桩。
 */

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import test from 'node:test'
import ts from 'typescript'

const baseRequire = createRequire(import.meta.url)

/** 转译并执行一个 TS 模块；`stubs` 按 import 说明符（如 `'./request'`）注入桩。 */
function loadTs(relativePath, stubs = {}) {
  const fileUrl = new URL(relativePath, import.meta.url)
  const source = readFileSync(fileUrl, 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2020,
    },
  })
  const module = { exports: {} }
  const requireFn = (specifier) => {
    if (Object.prototype.hasOwnProperty.call(stubs, specifier)) return stubs[specifier]
    if (specifier.startsWith('.')) {
      return loadTs(new URL(`${specifier}.ts`, fileUrl).href, stubs)
    }
    return baseRequire(specifier)
  }
  new Function('exports', 'require', 'module', outputText)(module.exports, requireFn, module)
  return module.exports
}

const aftersale = loadTs('../utils/aftersale.ts')

// ---------- 夹具 ----------

function makeItem(overrides = {}) {
  return {
    order_item_id: 11,
    product_name: '测试商品',
    spec_text: '500ml×12',
    unit_name: '箱',
    factor_to_base: 12,
    qty: 2,
    refund_cent: 1000,
    received_qty: 0,
    restock_qty: 0,
    damage_qty: 0,
    commission_reversal_cent: 0,
    restock_unit_cost: null,
    restock_value: null,
    ...overrides,
  }
}

function makeAfterSale(overrides = {}) {
  return {
    after_sale_no: 'AS202612210001',
    order_no: 'SO202612210001',
    customer_id: 1,
    company_name: '测试客户',
    kind: 'return_refund',
    status: 'pending_review',
    initiated_by: 'customer',
    initiator_id: 1,
    initiated_channel: 'miniprogram',
    is_complaint: false,
    description: '',
    reason: '破损',
    reject_reason: null,
    reviewed_by: null,
    reviewed_at: null,
    warehouse_id: null,
    received_by: null,
    received_at: null,
    received_mismatch: false,
    received_remark: '',
    invoice_check_required: false,
    items: [makeItem()],
    created_at: '2026-12-21T02:00:00Z',
    cancelled_at: null,
    closed_at: null,
    ...overrides,
  }
}

function makeLine(overrides = {}) {
  return {
    order_item_id: 11,
    product_name: '测试商品',
    spec_text: '500ml×12',
    unit_name: '箱',
    factor_to_base: 12,
    qty: 5,
    unit_price_cent: 1200,
    price_source: 'base',
    line_amount_cent: 6000,
    discount_share_cent: 0,
    net_amount_cent: 6000,
    delivery_fee_cent: 0,
    returned_qty: 1,
    refunded_cent: 500,
    qty_received: 5,
    ...overrides,
  }
}

function makeDraft(overrides = {}) {
  return {
    kind: 'return_refund',
    reason: '破损',
    description: '',
    proof_file_ids: [],
    items: [{ order_item_id: 11, qty: 2, refund_cent: 2000 }],
    ...overrides,
  }
}

function fields(issues) {
  return issues.map((issue) => issue.field)
}

// ---------- 状态文案 / 进度 ----------

test('状态与类型文案：闭集内给中文，闭集外原样返回', () => {
  assert.equal(aftersale.afterSaleStatusText('pending_review'), '待审核')
  assert.equal(aftersale.afterSaleStatusText('awaiting_goods'), '待寄回')
  assert.equal(aftersale.afterSaleStatusText('refunding'), '退款中')
  assert.equal(aftersale.afterSaleStatusText('cancelled'), '已撤回')
  assert.equal(aftersale.afterSaleStatusText('unknown_status'), 'unknown_status')
  assert.equal(aftersale.afterSaleKindText('refund_only'), '仅退款')
  assert.equal(aftersale.afterSaleKindText('return_refund'), '退货退款')
  assert.equal(aftersale.refundStatusText('succeeded'), '退款成功')
  assert.equal(aftersale.refundStatusText('weird'), 'weird')
  assert.equal(aftersale.afterSaleInitiatorText('customer', false), '本人申请')
  assert.equal(aftersale.afterSaleInitiatorText('staff', true), '客服代发起（客诉）')
  assert.equal(aftersale.afterSaleInitiatorText('staff', false), '客服代发起')
})

test('进度：退货退款多「寄回与收货」一步，当前步骤由状态决定', () => {
  const steps = aftersale.afterSaleProgress(makeAfterSale({ status: 'awaiting_goods' }))
  assert.deepEqual(
    steps.map((step) => [step.key, step.state]),
    [
      ['submitted', 'done'],
      ['review', 'done'],
      ['goods', 'current'],
      ['refund', 'pending'],
      ['done', 'pending'],
    ],
  )
})

test('进度：仅退款没有寄回步骤，审核通过即进入退款', () => {
  const steps = aftersale.afterSaleProgress(
    makeAfterSale({ kind: 'refund_only', status: 'approved' }),
  )
  assert.deepEqual(
    steps.map((step) => step.key),
    ['submitted', 'review', 'refund', 'done'],
  )
  assert.deepEqual(
    steps.map((step) => step.state),
    ['done', 'done', 'current', 'pending'],
  )
})

test('进度：驳回与撤回是终态，后续步骤标跳过', () => {
  const rejected = aftersale.afterSaleProgress(makeAfterSale({ status: 'rejected' }))
  assert.deepEqual(
    rejected.map((step) => step.state),
    ['done', 'failed', 'skipped', 'skipped', 'skipped'],
  )
  const cancelled = aftersale.afterSaleProgress(makeAfterSale({ status: 'cancelled' }))
  assert.deepEqual(
    cancelled.map((step) => step.state),
    ['done', 'skipped', 'skipped', 'skipped', 'skipped'],
  )
})

test('进度：已退款停在完成前，关闭后全部收口', () => {
  const refunded = aftersale.afterSaleProgress(makeAfterSale({ status: 'refunded' }))
  assert.deepEqual(
    refunded.map((step) => step.state),
    ['done', 'done', 'done', 'done', 'current'],
  )
  const closed = aftersale.afterSaleProgress(makeAfterSale({ status: 'closed' }))
  assert.deepEqual(
    closed.map((step) => step.state),
    ['done', 'done', 'done', 'done', 'done'],
  )
})

test('进度：时间戳只取后端字段，退款一步响应未提供时间', () => {
  const steps = aftersale.afterSaleProgress(
    makeAfterSale({
      status: 'refund_pending',
      reviewed_at: '2026-12-21T03:00:00Z',
      received_at: '2026-12-21T04:00:00Z',
      closed_at: null,
    }),
  )
  assert.equal(steps[0].at, '2026-12-21T02:00:00Z')
  assert.equal(steps[1].at, '2026-12-21T03:00:00Z')
  assert.equal(steps[2].at, '2026-12-21T04:00:00Z')
  assert.equal(steps[3].at, null)
  assert.equal(steps[4].at, null)
})

// ---------- 撤回判定 ----------

test('撤回：只有 pending_review 可撤回', () => {
  assert.equal(aftersale.canWithdrawAfterSale('pending_review'), true)
  const others = aftersale.AFTER_SALE_STATUSES.filter((status) => status !== 'pending_review')
  others.forEach((status) => {
    assert.equal(aftersale.canWithdrawAfterSale(status), false, status)
  })
  assert.equal(aftersale.canWithdrawAfterSale(''), false)
})

test('动作：allowed_actions 存在时以其为准，缺失时撤回回退 pending_review', () => {
  const pending = makeAfterSale({ allowed_actions: ['withdraw_after_sale', 'review_after_sale'] })
  assert.equal(aftersale.canPerformAfterSaleAction(pending, 'withdraw_after_sale'), true)
  assert.equal(aftersale.canPerformAfterSaleAction(pending, 'initiate_refund'), false)

  const approved = makeAfterSale({ status: 'approved', allowed_actions: ['initiate_refund'] })
  assert.equal(aftersale.canPerformAfterSaleAction(approved, 'withdraw_after_sale'), false)
  assert.equal(aftersale.canPerformAfterSaleAction(approved, 'initiate_refund'), true)

  // 空数组是明确「没有可执行动作」，不回退状态门禁。
  const noActions = makeAfterSale({ status: 'pending_review', allowed_actions: [] })
  assert.equal(aftersale.canPerformAfterSaleAction(noActions, 'withdraw_after_sale'), false)

  // 未提供 allowed_actions（旧响应）：仅撤回按状态回退。
  const legacy = makeAfterSale({ status: 'pending_review' })
  assert.equal(aftersale.canPerformAfterSaleAction(legacy, 'withdraw_after_sale'), true)
  assert.equal(aftersale.canPerformAfterSaleAction(legacy, 'initiate_refund'), false)
  const legacyApproved = makeAfterSale({ status: 'approved' })
  assert.equal(aftersale.canPerformAfterSaleAction(legacyApproved, 'withdraw_after_sale'), false)

  assert.equal(aftersale.afterSaleActionText('withdraw_after_sale'), '撤回申请')
  assert.equal(aftersale.afterSaleActionText('initiate_refund'), '发起退款')
  assert.equal(aftersale.afterSaleActionText('unknown_action'), 'unknown_action')
  assert.equal(aftersale.afterSaleActionsHint(['withdraw_after_sale', 'review_after_sale']), '撤回申请、审核')
  assert.equal(aftersale.afterSaleActionsHint([]), '')
  assert.equal(aftersale.afterSaleActionsHint(undefined), '')
})

// ---------- 可退量 / 可退额 ----------

test('占用：只有处理中四态占量，pending_review 不占量，且只算本订单', () => {
  const occupied = aftersale.occupiedByOrderItem(
    [
      makeAfterSale({ status: 'pending_review', items: [makeItem({ qty: 3, refund_cent: 300 })] }),
      makeAfterSale({ status: 'approved', items: [makeItem({ qty: 1, refund_cent: 100 })] }),
      makeAfterSale({
        status: 'awaiting_goods',
        items: [makeItem({ qty: 2, refund_cent: 200 })],
      }),
      makeAfterSale({
        status: 'refunding',
        order_no: 'SO-OTHER',
        items: [makeItem({ qty: 9, refund_cent: 900 })],
      }),
      makeAfterSale({ status: 'refunded', items: [makeItem({ qty: 4, refund_cent: 400 })] }),
      makeAfterSale({ status: 'cancelled', items: [makeItem({ qty: 5, refund_cent: 500 })] }),
    ],
    'SO202612210001',
  )
  assert.deepEqual(occupied[11], { qty: 3, refund_cent: 300 })
  assert.equal(Object.keys(occupied).length, 1)
})

test('可退量/可退额：扣除已退与处理中占用，最小为 0', () => {
  const line = makeLine()
  assert.equal(aftersale.availableQty(line), 4)
  assert.equal(aftersale.availableAmountCent(line), 5500)
  assert.equal(aftersale.availableQty(line, { qty: 2, refund_cent: 1000 }), 2)
  assert.equal(aftersale.availableAmountCent(line, { qty: 2, refund_cent: 1000 }), 4500)
  assert.equal(aftersale.availableQty(line, { qty: 99, refund_cent: 0 }), 0)
  assert.equal(aftersale.availableAmountCent(line, { qty: 0, refund_cent: 99999 }), 0)
})

test('申请退款合计按明细求和（整数分）', () => {
  const afterSale = makeAfterSale({
    items: [makeItem({ refund_cent: 1000 }), makeItem({ order_item_id: 12, refund_cent: 250 })],
  })
  assert.equal(aftersale.afterSaleRefundTotalCent(afterSale), 1250)
})

// ---------- 表单校验 ----------

test('校验：合法草稿没有问题', () => {
  assert.deepEqual(aftersale.validateAfterSaleDraft(makeDraft(), [makeLine()]), [])
})

test('校验：原因必填且不超过 200 字，说明不超过 1000 字', () => {
  assert.deepEqual(fields(aftersale.validateAfterSaleDraft(makeDraft({ reason: '   ' }), [makeLine()])), [
    'reason',
  ])
  const longReason = 'a'.repeat(201)
  assert.deepEqual(
    fields(aftersale.validateAfterSaleDraft(makeDraft({ reason: longReason }), [makeLine()])),
    ['reason'],
  )
  assert.deepEqual(
    fields(aftersale.validateAfterSaleDraft(makeDraft({ description: 'b'.repeat(1001) }), [makeLine()])),
    ['description'],
  )
})

test('校验：明细不能为空，类型必须在闭集内', () => {
  assert.deepEqual(fields(aftersale.validateAfterSaleDraft(makeDraft({ items: [] }), [makeLine()])), [
    'items',
  ])
  assert.deepEqual(
    fields(aftersale.validateAfterSaleDraft(makeDraft({ kind: 'exchange' }), [makeLine()])),
    ['kind'],
  )
})

test('校验：数量必须大于 0 且不超过可申请数量', () => {
  const zero = aftersale.validateAfterSaleDraft(
    makeDraft({ items: [{ order_item_id: 11, qty: 0, refund_cent: 100 }] }),
    [makeLine()],
  )
  assert.deepEqual(fields(zero), ['items[0].qty'])

  const over = aftersale.validateAfterSaleDraft(
    makeDraft({ items: [{ order_item_id: 11, qty: 5, refund_cent: 100 }] }),
    [makeLine()],
  )
  assert.deepEqual(fields(over), ['items[0].qty'])
  assert.match(over[0].reason, /超过可申请数量 4/)
})

test('校验：退款金额口径 >= 1 分（0 元/负数拒绝）且不超过行净额扣减后的可退额', () => {
  // 与后端 `< 1` 即 422 / 契约 `minimum: 1` 同口径：0 元售后不允许。
  const zero = aftersale.validateAfterSaleDraft(
    makeDraft({ items: [{ order_item_id: 11, qty: 1, refund_cent: 0 }] }),
    [makeLine()],
  )
  assert.deepEqual(fields(zero), ['items[0].refund_cent'])
  assert.match(zero[0].reason, /至少 1 分/)

  const negative = aftersale.validateAfterSaleDraft(
    makeDraft({ items: [{ order_item_id: 11, qty: 1, refund_cent: -1 }] }),
    [makeLine()],
  )
  assert.deepEqual(fields(negative), ['items[0].refund_cent'])
  assert.match(negative[0].reason, /至少 1 分/)

  // 1 分是合法下限。
  const one = aftersale.validateAfterSaleDraft(
    makeDraft({ items: [{ order_item_id: 11, qty: 1, refund_cent: 1 }] }),
    [makeLine()],
  )
  assert.deepEqual(fields(one), [])

  const over = aftersale.validateAfterSaleDraft(
    makeDraft({ items: [{ order_item_id: 11, qty: 1, refund_cent: 5501 }] }),
    [makeLine()],
  )
  assert.deepEqual(fields(over), ['items[0].refund_cent'])
  assert.match(over[0].reason, /超过可退金额 ¥55\.00/)
})

test('校验：处理中占用会压低可申请上限', () => {
  const issues = aftersale.validateAfterSaleDraft(
    makeDraft({ items: [{ order_item_id: 11, qty: 3, refund_cent: 5000 }] }),
    [makeLine()],
    { 11: { qty: 2, refund_cent: 1000 } },
  )
  assert.deepEqual(fields(issues), ['items[0].qty', 'items[0].refund_cent'])
})

test('校验：订单行不存在与重复上报按 order_item_id 定位', () => {
  const missing = aftersale.validateAfterSaleDraft(
    makeDraft({ items: [{ order_item_id: 99, qty: 1, refund_cent: 100 }] }),
    [makeLine()],
  )
  assert.deepEqual(fields(missing), ['items[0].order_item_id'])

  const duplicated = aftersale.validateAfterSaleDraft(
    makeDraft({
      items: [
        { order_item_id: 11, qty: 1, refund_cent: 100 },
        { order_item_id: 11, qty: 1, refund_cent: 100 },
      ],
    }),
    [makeLine()],
  )
  assert.deepEqual(fields(duplicated), ['items[1].order_item_id'])
})

test('校验：举证文件 id 必须为正数', () => {
  assert.deepEqual(
    fields(aftersale.validateAfterSaleDraft(makeDraft({ proof_file_ids: [0] }), [makeLine()])),
    ['proof_file_ids'],
  )
  assert.deepEqual(
    aftersale.validateAfterSaleDraft(makeDraft({ proof_file_ids: [7, 8] }), [makeLine()]),
    [],
  )
})

test('422 字段映射：items[i].xxx 取下标，其余字段返回 null', () => {
  assert.equal(aftersale.detailItemIndex('items[2].qty'), 2)
  assert.equal(aftersale.detailItemIndex('items[0].refund_cent'), 0)
  assert.equal(aftersale.detailItemIndex('reason'), null)
  assert.equal(aftersale.detailItemIndex('items'), null)
})

// ---------- 幂等键 ----------

test('幂等键：已有键复用，没有键才新生成', () => {
  let created = 0
  const create = () => {
    created += 1
    return `key-${created}`
  }
  assert.equal(aftersale.nextSubmitKey('', create), 'key-1')
  assert.equal(aftersale.nextSubmitKey('key-1', create), 'key-1')
  assert.equal(created, 1)
})

test('幂等键：网络/限频/5xx 保留，其余失败换新键', () => {
  assert.equal(aftersale.keepIdempotencyKey(0), true)
  assert.equal(aftersale.keepIdempotencyKey(429), true)
  assert.equal(aftersale.keepIdempotencyKey(500), true)
  assert.equal(aftersale.keepIdempotencyKey(503), true)
  assert.equal(aftersale.keepIdempotencyKey(401), false)
  assert.equal(aftersale.keepIdempotencyKey(403), false)
  assert.equal(aftersale.keepIdempotencyKey(409), false)
  assert.equal(aftersale.keepIdempotencyKey(422), false)

  assert.equal(aftersale.idempotencyKeyAfterFailure('k', 0), 'k')
  assert.equal(aftersale.idempotencyKeyAfterFailure('k', 500), 'k')
  assert.equal(aftersale.idempotencyKeyAfterFailure('k', 409), '')
  assert.equal(aftersale.idempotencyKeyAfterFailure('k', 422), '')
})

// ---------- 举证文件 ----------

test('举证文件：按魔数识别 JPG / PNG，其他一律拒绝', () => {
  assert.equal(aftersale.detectImageMime(new Uint8Array([0xff, 0xd8, 0xff, 0xe0])), 'image/jpeg')
  assert.equal(
    aftersale.detectImageMime(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])),
    'image/png',
  )
  assert.equal(aftersale.detectImageMime(new Uint8Array([0x25, 0x50, 0x44, 0x46])), null)
  assert.equal(aftersale.detectImageMime(new Uint8Array([0xff, 0xd8])), null)
  assert.equal(aftersale.detectImageMime(new Uint8Array([])), null)
})

test('举证文件：空文件与超过 5MiB 拦在本地', () => {
  assert.equal(aftersale.isUploadSizeAllowed(0), false)
  assert.equal(aftersale.isUploadSizeAllowed(-1), false)
  assert.equal(aftersale.isUploadSizeAllowed(1), true)
  assert.equal(aftersale.isUploadSizeAllowed(aftersale.MAX_UPLOAD_BYTES), true)
  assert.equal(aftersale.isUploadSizeAllowed(aftersale.MAX_UPLOAD_BYTES + 1), false)
})

// ---------- 订单侧入口 ----------

function makeOrder(overrides = {}) {
  return {
    order_no: 'SO202612210001',
    status: 'completed',
    after_sale_deadline_at: '2026-12-28T02:00:00Z',
    delivery: { task_no: 'PS1', task_status: 'completed', signed_at: '2026-12-21T02:00:00Z' },
    ...overrides,
  }
}

test('入口：已签收且未过售后时限才可申请', () => {
  const now = new Date('2026-12-22T00:00:00Z')
  assert.equal(aftersale.canApplyAfterSale(makeOrder(), now), true)
  assert.equal(aftersale.afterSaleEntryHint(makeOrder(), now), '')

  const deadline = new Date('2026-12-28T02:00:00Z')
  assert.equal(aftersale.canApplyAfterSale(makeOrder(), deadline), true)
  assert.equal(
    aftersale.canApplyAfterSale(makeOrder(), new Date('2026-12-28T02:00:01Z')),
    false,
  )
})

test('入口：未签收、未完成或超期时给出说明', () => {
  const now = new Date('2026-12-22T00:00:00Z')
  const expired = makeOrder({ after_sale_deadline_at: '2026-12-21T03:00:00Z' })
  assert.equal(aftersale.canApplyAfterSale(expired, now), false)
  assert.equal(aftersale.afterSaleEntryHint(expired, now), '已超过售后时限')

  const delivering = makeOrder({
    status: 'delivering',
    after_sale_deadline_at: null,
    delivery: { task_no: 'PS1', task_status: 'delivering', signed_at: null },
  })
  assert.equal(aftersale.canApplyAfterSale(delivering, now), false)
  assert.equal(aftersale.afterSaleEntryHint(delivering, now), '订单签收完成后才能申请售后')

  const unsigned = makeOrder({
    delivery: { task_no: 'PS1', task_status: 'completed', signed_at: null },
  })
  assert.equal(aftersale.canApplyAfterSale(unsigned, now), false)
  assert.equal(aftersale.afterSaleEntryHint(unsigned, now), '订单签收后才能申请售后')

  const noDelivery = makeOrder({ delivery: null, after_sale_deadline_at: null })
  assert.equal(aftersale.canApplyAfterSale(noDelivery, now), false)
})

// ---------- api.ts 路径与方法 ----------

const apiCalls = []
const requestStub = {
  get: (path, data, extra) => {
    apiCalls.push({ method: 'GET', path, data, extra })
    return Promise.resolve({})
  },
  post: (path, data, extra) => {
    apiCalls.push({ method: 'POST', path, data, extra })
    return Promise.resolve({})
  },
  patch: (path, data, extra) => {
    apiCalls.push({ method: 'PATCH', path, data, extra })
    return Promise.resolve({})
  },
  del: (path, data, extra) => {
    apiCalls.push({ method: 'DELETE', path, data, extra })
    return Promise.resolve({})
  },
  upload: (path, body, contentType, extra) => {
    apiCalls.push({ method: 'UPLOAD', path, body, contentType, extra })
    return Promise.resolve({})
  },
}
const api = loadTs('../utils/api.ts', { './request': requestStub })

function lastCall() {
  return apiCalls[apiCalls.length - 1]
}

test('api：提交售后走 POST /orders/{order_no}/after-sales 并带幂等键', async () => {
  await api.createAfterSale(
    'SO-1',
    {
      kind: 'return_refund',
      reason: '破损',
      description: '',
      proof_file_ids: [],
      items: [{ order_item_id: 11, qty: 2, refund_cent: 2000 }],
    },
    'key-1',
  )
  const call = lastCall()
  assert.equal(call.method, 'POST')
  assert.equal(call.path, '/orders/SO-1/after-sales')
  assert.deepEqual(call.data, {
    kind: 'return_refund',
    reason: '破损',
    items: [{ order_item_id: 11, qty: 2, refund_cent: 2000 }],
  })
  assert.equal(call.extra.idempotencyKey, 'key-1')
})

test('api：说明与举证文件按需带上，路径参数做转义', async () => {
  await api.createAfterSale(
    'SO 1',
    {
      kind: 'refund_only',
      reason: '少货',
      description: '现场拍照',
      proof_file_ids: [7],
      items: [{ order_item_id: 11, qty: 1, refund_cent: 100 }],
    },
    'key-2',
  )
  const call = lastCall()
  assert.equal(call.path, '/orders/SO%201/after-sales')
  assert.equal(call.data.description, '现场拍照')
  assert.deepEqual(call.data.proof_file_ids, [7])
})

test('api：我的售后列表、详情、撤回与退款详情路径正确', async () => {
  await api.fetchMyAfterSales({ status: 'pending_review', page: 2, page_size: 10 })
  assert.deepEqual(lastCall(), {
    method: 'GET',
    path: '/customers/me/after-sales',
    data: { status: 'pending_review', page: 2, page_size: 10 },
    extra: undefined,
  })

  await api.fetchMyAfterSales({ order_no: 'SO-9', page: 1, page_size: 100 })
  assert.deepEqual(lastCall().data, { order_no: 'SO-9', page: 1, page_size: 100 })

  await api.fetchMyAfterSales({ order_no: '', status: '' })
  assert.deepEqual(lastCall().data, {})

  await api.fetchMyAfterSales({})
  assert.deepEqual(lastCall().data, {})

  await api.fetchAfterSale('AS 1')
  assert.equal(lastCall().method, 'GET')
  assert.equal(lastCall().path, '/after-sales/AS%201')

  await api.withdrawAfterSale('AS-1', 'key-3')
  assert.equal(lastCall().method, 'POST')
  assert.equal(lastCall().path, '/after-sales/AS-1/withdraw')
  assert.equal(lastCall().data, undefined)
  assert.equal(lastCall().extra.idempotencyKey, 'key-3')

  await api.fetchRefund('RF-1')
  assert.equal(lastCall().method, 'GET')
  assert.equal(lastCall().path, '/refunds/RF-1')
})

test('api：举证文件走原始二进制上传出口 POST /files', async () => {
  const body = new Uint8Array([0xff, 0xd8, 0xff]).buffer
  await api.uploadProofFile(body, 'image/jpeg', 'key-4')
  const call = lastCall()
  assert.equal(call.method, 'UPLOAD')
  assert.equal(call.path, '/files')
  assert.equal(call.body, body)
  assert.equal(call.contentType, 'image/jpeg')
  assert.equal(call.extra.idempotencyKey, 'key-4')
})

// ---------- 请求层会话口径 ----------

const sessionState = { cleared: 0, identityKind: '' }
const sessionStub = {
  clearToken: () => {
    sessionState.cleared += 1
  },
  getActingCustomerId: () => null,
  getIdentityKind: () => sessionState.identityKind,
  getToken: () => 'token-1',
  setActingCustomerId: () => {},
}
const requestModule = loadTs('../utils/request.ts', { './session': sessionStub })

const wxState = { toasts: [], relaunches: [], requests: [], responder: null }
globalThis.wx = {
  request: (options) => {
    wxState.requests.push(options)
    const responder = wxState.responder
    if (responder === null) throw new Error('未设置响应')
    responder(options)
  },
  showToast: (options) => wxState.toasts.push(options),
  reLaunch: (options) => wxState.relaunches.push(options),
}
globalThis.getApp = () => ({ globalData: { baseUrl: '' } })

function respondWith(statusCode, data) {
  wxState.responder = (options) => {
    options.success({ statusCode, data, header: { 'x-request-id': 'req-1' } })
  }
}

function resetWx() {
  wxState.toasts = []
  wxState.relaunches = []
  wxState.requests = []
  sessionState.cleared = 0
  sessionState.identityKind = ''
}

test('请求层：403 AFTER_SALE_WINDOW_EXPIRED 只抛错，不清令牌不跳登录', async () => {
  resetWx()
  respondWith(403, {
    code: 'AFTER_SALE_WINDOW_EXPIRED',
    message: '已超过售后时限',
    request_id: 'req-1',
  })
  await assert.rejects(
    () => requestModule.post('/orders/SO-1/after-sales', { kind: 'refund_only' }),
    (error) => {
      assert.equal(error instanceof requestModule.ApiError, true)
      assert.equal(error.status, 403)
      assert.equal(error.code, 'AFTER_SALE_WINDOW_EXPIRED')
      assert.equal(requestModule.isSessionTerminated(error), false)
      return true
    },
  )
  assert.equal(sessionState.cleared, 0)
  assert.equal(wxState.relaunches.length, 0)
  assert.equal(wxState.toasts.length, 0)
})

test('请求层：403 FORBIDDEN 业务拒绝同样留在页面', async () => {
  resetWx()
  respondWith(403, { code: 'FORBIDDEN', message: '无权查看', request_id: 'req-2' })
  await assert.rejects(() => requestModule.get('/after-sales/AS-1'))
  assert.equal(sessionState.cleared, 0)
  assert.equal(wxState.relaunches.length, 0)
})

test('请求层：401 与 403 IDENTITY_DISABLED 才终止会话', async () => {
  resetWx()
  respondWith(401, { code: 'AUTH_REQUIRED', message: '登录已失效', request_id: 'req-3' })
  await assert.rejects(() => requestModule.get('/customers/me/after-sales'))
  assert.equal(sessionState.cleared, 1)
  assert.deepEqual(wxState.relaunches, [{ url: '/pages/index/index' }])

  resetWx()
  sessionState.identityKind = 'courier'
  respondWith(403, { code: 'IDENTITY_DISABLED', message: '身份已停用', request_id: 'req-4' })
  await assert.rejects(() => requestModule.get('/customers/me/after-sales'))
  assert.equal(sessionState.cleared, 1)
  assert.equal(wxState.relaunches.length, 1)
  assert.equal(wxState.toasts[0].title, '配送身份已停用')

  // 业务员身份停用：文案按 identity_kind 分流，不显示「配送」。
  resetWx()
  sessionState.identityKind = 'salesperson'
  respondWith(403, { code: 'IDENTITY_DISABLED', message: '身份已停用', request_id: 'req-4b' })
  await assert.rejects(() => requestModule.get('/salesman/commission?month=2026-12'))
  assert.equal(sessionState.cleared, 1)
  assert.equal(wxState.relaunches.length, 1)
  assert.equal(wxState.toasts[0].title, '业务员身份已停用')
})

test('请求层：409 顶层 current_status / allowed_actions 与 422 details 可读', async () => {
  resetWx()
  respondWith(409, {
    code: 'STATE_CONFLICT',
    message: '状态已变更',
    request_id: 'req-5',
    current_status: 'awaiting_goods',
    allowed_actions: ['receive_goods'],
  })
  await assert.rejects(
    () => requestModule.post('/after-sales/AS-1/withdraw'),
    (error) => {
      assert.equal(error.current_status, 'awaiting_goods')
      assert.deepEqual(error.allowed_actions, ['receive_goods'])
      return true
    },
  )

  resetWx()
  respondWith(422, {
    code: 'AFTER_SALE_QTY_EXCEEDS',
    message: '参数校验失败',
    request_id: 'req-6',
    details: [{ field: 'items[0].qty', reason: '申请数量 5 超过可申请数量 4' }],
  })
  await assert.rejects(
    () => requestModule.post('/orders/SO-1/after-sales', {}),
    (error) => {
      assert.deepEqual(error.details, [
        { field: 'items[0].qty', reason: '申请数量 5 超过可申请数量 4' },
      ])
      return true
    },
  )
  assert.equal(sessionState.cleared, 0)
})

test('请求层：上传按声明 MIME 发原始字节，不带 application/json', async () => {
  resetWx()
  respondWith(201, { id: 9, mime: 'image/jpeg' })
  const body = new Uint8Array([0xff, 0xd8, 0xff]).buffer
  const uploaded = await requestModule.upload('/files', body, 'image/jpeg')
  assert.deepEqual(uploaded, { id: 9, mime: 'image/jpeg' })
  const sent = wxState.requests[0]
  assert.equal(sent.url, '/api/v1/files')
  assert.equal(sent.method, 'POST')
  assert.equal(sent.header['Content-Type'], 'image/jpeg')
  assert.equal(sent.header.Authorization, 'Bearer token-1')
  assert.equal(sent.data, body)
})
