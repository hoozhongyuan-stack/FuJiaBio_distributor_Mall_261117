import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import type { AfterSale, Refund } from '@/api/m4'
import {
  afterSaleActionEnabled,
  afterSaleEmptyText,
  afterSaleKindLabel,
  afterSaleStatusLabel,
  afterSaleTotalRefundCent,
  canReviewAfterSale,
  describeAfterSaleError,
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
})
