import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import type { AfterSale, Refund } from '@/api/m4'
import type { OrderDetail } from '@/api/types'
import {
  afterSaleActionEnabled,
  afterSaleAllowedActions,
  afterSaleEmptyText,
  afterSaleKindLabel,
  afterSaleProofFileIds,
  afterSaleStatusLabel,
  afterSaleTotalRefundCent,
  buildProxyCreatePayload,
  canReviewAfterSale,
  describeAfterSaleError,
  describeProofDownloadError,
  describeProxyCreateError,
  detailItemIndex,
  emptyProxyFieldErrors,
  proxyCustomerFallbackHint,
  proxyFieldErrorsFromDetails,
  proxyOrderLinesFromOrder,
  refundActionEnabled,
  refundAmountText,
  refundAndCloseContext,
  refundAndCloseEntryEnabled,
  refundAndCloseHintText,
  refundChannelLabel,
  refundStatusLabel,
} from './afterSales'

function afterSale(overrides: Partial<AfterSale> = {}): AfterSale {
  return {
    after_sale_no: 'AS202612210001',
    order_no: 'XS202612210001',
    customer_id: 1,
    company_name: '测试客户',
    kind: 'return_refund',
    status: 'pending_review',
    initiated_channel: 'admin',
    is_complaint: false,
    description: null,
    reason: '破损',
    reject_reason: null,
    reviewed_at: null,
    received_mismatch: false,
    invoice_check_required: false,
    created_at: '2026-12-21T02:00:00Z',
    items: [
      {
        order_item_id: 11,
        product_name: '测试品',
        spec_text: '500ml×12',
        unit_name: '箱',
        qty: 2,
        refund_cent: 9600,
        received_qty: 2,
        restock_qty: 2,
        damage_qty: 0,
        commission_reversal_cent: 0,
        restock_unit_cost: null,
        restock_value: null,
      },
    ],
    ...overrides,
  }
}

function refund(overrides: Partial<Refund> = {}): Refund {
  return {
    refund_no: 'TK202612210001',
    order_no: 'XS202612210001',
    amount_cent: 9600,
    channel: 'wechat',
    status: 'unknown',
    out_refund_no: 'B2BTK202612210001',
    refund_id: null,
    fail_reason: null,
    attempt_no: 1,
    refund_person: null,
    payee: null,
    voucher_file_id: null,
    remark: null,
    confirmed_at: null,
    finished_at: null,
    ...overrides,
  }
}

function orderDetail(): OrderDetail {
  return {
    order_no: 'XS202612210001',
    status: 'completed',
    customer_status: 'completed',
    channel: 'self',
    payment_method: 'online',
    warehouse_id: 3,
    goods_amount_cent: 36_000,
    discount_cent: 0,
    payable_cent: 36_000,
    paid_cent: 36_000,
    refunded_cent: 5_000,
    items: [
      {
        order_item_id: 11,
        product_name: '测试品',
        spec_text: '500ml×12',
        unit_name: '箱',
        factor_to_base: 1,
        qty: 3,
        unit_price_cent: 12_000,
        price_source: 'customer',
        line_amount_cent: 36_000,
        discount_share_cent: 0,
        net_amount_cent: 36_000,
        returned_qty: 1,
        refunded_cent: 5_000,
      },
      {
        order_item_id: 12,
        product_name: '赠品',
        spec_text: '10ml',
        unit_name: '支',
        factor_to_base: 1,
        qty: 1,
        unit_price_cent: 0,
        price_source: 'customer',
        line_amount_cent: 0,
        discount_share_cent: 0,
        net_amount_cent: 0,
        returned_qty: 0,
        refunded_cent: 0,
      },
    ],
    coupons: [],
    receiver: { name: '张三', phone: '13800000000', address: '测试地址', delivery_area: null },
    expected_slot: null,
    pay_deadline_at: null,
    timeline: [],
    version: 1,
  }
}

describe('售后与退款视图逻辑', () => {
  it('空态文案', () => {
    expect(afterSaleEmptyText()).toBe('暂无售后单')
  })

  it('状态与类型文案，未知状态原样回显', () => {
    expect(afterSaleStatusLabel('pending_review')).toBe('待审核')
    expect(afterSaleStatusLabel('weird')).toBe('weird')
    expect(afterSaleKindLabel('refund_only')).toBe('仅退款')
    expect(refundStatusLabel('unknown')).toBe('结果未知')
  })

  it('409 读顶层状态并刷新', () => {
    const result = describeAfterSaleError(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '已被并发审核',
        requestId: 'req-as-409',
        currentStatus: 'approved',
        allowedActions: ['initiate_refund'],
      }),
    )
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.currentStatus).toBe('approved')
    expect(result.allowedActions).toEqual(['initiate_refund'])
  })

  it('审核按钮需授权项且状态为待审核', () => {
    expect(canReviewAfterSale(afterSale(), true)).toBe(true)
    expect(canReviewAfterSale(afterSale(), false)).toBe(false)
    expect(canReviewAfterSale(afterSale({ status: 'approved' }), true)).toBe(false)
  })

  it('退款动作按状态与渠道判定', () => {
    expect(refundActionEnabled(refund(), 'query_refund', true)).toBe(true)
    expect(refundActionEnabled(refund({ status: 'succeeded' }), 'query_refund', true)).toBe(false)
    expect(refundActionEnabled(refund({ status: 'pending', channel: 'offline' }), 'confirm_refund', true)).toBe(true)
    expect(refundActionEnabled(refund({ status: 'pending', channel: 'wechat' }), 'confirm_refund', true)).toBe(false)
    expect(refundActionEnabled(refund({ status: 'failed' }), 'retry_refund', true)).toBe(true)
    expect(refundActionEnabled(refund(), 'query_refund', false)).toBe(false)
  })

  it('金额展示统一走 formatCent，合计为整数分求和', () => {
    expect(refundAmountText(refund())).toBe('96.00')
    expect(afterSaleTotalRefundCent(afterSale())).toBe(9600)
  })

  it('售后动作按状态闭集，行带 allowed_actions 时以行为准', () => {
    expect(afterSaleActionEnabled(afterSale(), 'review_after_sale', true)).toBe(true)
    expect(afterSaleActionEnabled(afterSale(), 'review_after_sale', false)).toBe(false)
    expect(afterSaleActionEnabled(afterSale({ status: 'awaiting_goods' }), 'receive_goods', true)).toBe(
      true,
    )
    expect(afterSaleActionEnabled(afterSale({ status: 'approved' }), 'initiate_refund', true)).toBe(
      true,
    )
    expect(afterSaleActionEnabled(afterSale({ status: 'closed' }), 'initiate_refund', true)).toBe(false)
    expect(
      afterSaleActionEnabled(
        { status: 'pending_review', allowed_actions: ['withdraw_after_sale'] },
        'review_after_sale',
        true,
      ),
    ).toBe(false)
    expect(refundChannelLabel('offline')).toBe('线下')
    expect(refundChannelLabel('mystery')).toBe('mystery')
  })

  it('退款并关单入口：授权项 + 上下文动作集（含 refund-and-close 才渲染）', () => {
    expect(refundAndCloseEntryEnabled(['refund-and-close'], true)).toBe(true)
    expect(refundAndCloseEntryEnabled(['cancel'], true)).toBe(false)
    expect(refundAndCloseEntryEnabled([], true)).toBe(false)
    // 尚无上下文：按授权项渲染，最终判定仍在后端。
    expect(refundAndCloseEntryEnabled(null, true)).toBe(true)
    expect(refundAndCloseEntryEnabled(undefined, true)).toBe(true)
    expect(refundAndCloseEntryEnabled(['refund-and-close'], false)).toBe(false)
  })

  it('409 顶层动作集 → 退款并关单上下文', () => {
    // 任一动作的 409 顶层含该动作：必须给入口。
    expect(refundAndCloseContext(['refund-and-close'], false)).toEqual(['refund-and-close'])
    // 售后动作集不含订单动作：不误判。
    expect(refundAndCloseContext(['initiate_refund'], false)).toBeNull()
    // 订单维度动作的 409：以顶层动作为准（不含则不渲染入口）。
    expect(refundAndCloseContext(['outbound', 'cancel'], true)).toEqual(['outbound', 'cancel'])
    expect(refundAndCloseContext([], true)).toEqual([])
    expect(refundAndCloseHintText()).toContain('退款并关单')
  })

  it('allowed_actions 驱动行内动作：优先行上动作集，缺失回退状态闭集', () => {
    expect(afterSaleAllowedActions(afterSale())).toEqual([
      'withdraw_after_sale',
      'review_after_sale',
    ])
    expect(afterSaleAllowedActions(afterSale({ allowed_actions: [] }))).toEqual([])
    // 行上不含 review_after_sale：即使状态待审核也不给审核。
    expect(canReviewAfterSale(afterSale({ allowed_actions: ['withdraw_after_sale'] }), true)).toBe(false)
    expect(canReviewAfterSale(afterSale({ allowed_actions: ['review_after_sale'] }), true)).toBe(true)
    // 状态不是待审核但行上给了 review_after_sale：以行为准。
    expect(
      canReviewAfterSale(afterSale({ status: 'approved', allowed_actions: ['review_after_sale'] }), true),
    ).toBe(true)
    // 行上给了状态的非常规动作（如 approved + receive_goods）：以行为准。
    expect(
      afterSaleActionEnabled(
        { status: 'approved', allowed_actions: ['receive_goods'] },
        'receive_goods',
        true,
      ),
    ).toBe(true)
    expect(
      afterSaleActionEnabled(
        { status: 'approved', allowed_actions: ['receive_goods'] },
        'receive_goods',
        false,
      ),
    ).toBe(false)
    // 终态：行上空数组 → 无动作。
    expect(
      afterSaleActionEnabled({ status: 'awaiting_goods', allowed_actions: [] }, 'receive_goods', true),
    ).toBe(false)
  })

  it('举证附件 id 过滤非法值；403 给下载权限提示', () => {
    expect(afterSaleProofFileIds({ proof_file_ids: [3, 0, -1, 7] })).toEqual([3, 7])
    expect(afterSaleProofFileIds({})).toEqual([])
    expect(afterSaleProofFileIds(null)).toEqual([])
    const forbidden = describeProofDownloadError(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'r-1' }),
    )
    expect(forbidden.kind).toBe('forbidden')
    expect(forbidden.message).toContain('无附件下载权限')
  })

  it('代客发起：订单行可退数量 / 可退净额由订单行扣减已退', () => {
    const lines = proxyOrderLinesFromOrder(orderDetail())
    expect(lines).toHaveLength(2)
    expect(lines[0]).toMatchObject({
      orderItemId: 11,
      qty: 3,
      returnedQty: 1,
      refundedCent: 5_000,
      netAmountCent: 36_000,
      availableQty: 2,
      availableAmountCent: 31_000,
    })
    expect(lines[1]).toMatchObject({
      orderItemId: 12,
      qty: 1,
      availableQty: 1,
      availableAmountCent: 0,
    })
  })

  it('代客发起：构造请求体（元→分、字段校验、明细下标映射）', () => {
    const lines = proxyOrderLinesFromOrder(orderDetail())
    lines[0].qtyInput = '1'
    lines[0].refundYuanInput = '96.50'
    lines[1].qtyInput = '1'
    lines[1].refundYuanInput = '0'
    const built = buildProxyCreatePayload({
      actingCustomerId: '5',
      orderNo: ' XS202612210001 ',
      kind: 'return_refund',
      reason: ' 破损 ',
      description: ' 已拍照 ',
      isComplaint: true,
      proofFileIds: [31],
      lines,
    })
    expect(built.issues).toEqual([])
    expect(built.actingCustomerId).toBe(5)
    expect(built.lineIndexes).toEqual([0, 1])
    expect(built.body).toEqual({
      kind: 'return_refund',
      reason: '破损',
      description: '已拍照',
      is_complaint: true,
      proof_file_ids: [31],
      items: [
        { order_item_id: 11, qty: 1, refund_cent: 9_650 },
        { order_item_id: 12, qty: 1, refund_cent: 0 },
      ],
    })
  })

  it('代客发起：缺失/非法字段按契约 field 报错，不生成请求体', () => {
    const lines = proxyOrderLinesFromOrder(orderDetail())
    lines[0].qtyInput = '5'
    lines[0].refundYuanInput = '999.99'
    const built = buildProxyCreatePayload({
      actingCustomerId: '',
      orderNo: '',
      kind: 'bogus',
      reason: '   ',
      description: '',
      isComplaint: false,
      proofFileIds: [0],
      lines,
    })
    expect(built.body).toBeNull()
    expect(built.issues.map((issue) => issue.field)).toEqual([
      'X-Acting-Customer-Id',
      'order_no',
      'kind',
      'reason',
      'proof_file_ids',
      'items[0].qty',
      'items[0].refund_cent',
    ])
    expect(built.lineIndexes).toEqual([0])

    const empty = buildProxyCreatePayload({
      actingCustomerId: '5',
      orderNo: 'XS1',
      kind: 'refund_only',
      reason: '破损',
      description: '',
      isComplaint: false,
      proofFileIds: [],
      lines: proxyOrderLinesFromOrder(orderDetail()),
    })
    expect(empty.issues.map((issue) => issue.field)).toEqual(['items'])
    expect(empty.body).toBeNull()
  })

  it('代客发起：422 details 按 field 定位到控件与明细行', () => {
    const state = proxyFieldErrorsFromDetails(
      [
        { field: 'reason', reason: '售后原因不能为空' },
        { field: 'items[0].qty', reason: '申请数量超过可申请数量' },
        { field: 'items[0].refund_cent', reason: '退款金额超过可退金额' },
        { field: 'items[0].order_item_id', reason: '订单行不存在' },
        { field: 'proof_file_ids', reason: '举证文件 id 必须为正数' },
        { field: 'X-Acting-Customer-Id', reason: '后台代客发起售后必须指定客户' },
        { field: 'items[2].qty', reason: '越界下标忽略' },
      ],
      [1],
    )
    expect(state.reason).toBe('售后原因不能为空')
    expect(state.proof).toBe('举证文件 id 必须为正数')
    expect(state.customer).toBe('后台代客发起售后必须指定客户')
    expect(state.lines[1]).toEqual({
      qty: '申请数量超过可申请数量',
      refund: '退款金额超过可退金额',
      row: '订单行不存在',
    })
    expect(state.lines[0]).toBeUndefined()
    expect(detailItemIndex('items[12].qty')).toBe(12)
    expect(detailItemIndex('reason')).toBeNull()
    expect(emptyProxyFieldErrors().lines).toEqual({})
  })

  it('代客发起：403 权限提示与客户列表兜底提示', () => {
    const forbidden = describeProxyCreateError(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'r-2' }),
    )
    expect(forbidden.kind).toBe('forbidden')
    expect(forbidden.message).toContain('无代客发起售后权限')
    expect(proxyCustomerFallbackHint()).toContain('customer.view')
  })
})
