import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  PURCHASE_ORDER_ACTIONS,
  PURCHASE_RECEIPT_ACTIONS,
  SUPPLIER_PAYMENT_ACTIONS,
  actionAllowedForRow,
  canConfirmPayment,
  canConfirmReceipt,
  canConfirmReturn,
  canSubmitOrder,
  describePurchaseError,
  docStatusLabel,
  ledgerKindLabel,
  paymentKindLabel,
  paymentMethodLabel,
  purchaseEmptyText,
  purchaseOrderStatusLabel,
  returnCostVisible,
  rowActions,
  rowCent,
  rowStatus,
  rowText,
  settlementActionEnabled,
  supplierStatusLabel,
} from './purchase'

describe('采购视图逻辑', () => {
  it('空态文案按页签', () => {
    expect(purchaseEmptyText('orders')).toBe('暂无采购单')
    expect(purchaseEmptyText('unknown')).toBe('暂无数据')
  })

  it('状态文案，未知状态原样回显', () => {
    expect(purchaseOrderStatusLabel('partially_received')).toBe('部分入库')
    expect(purchaseOrderStatusLabel('mystery')).toBe('mystery')
    expect(docStatusLabel('confirmed')).toBe('已确认')
    expect(supplierStatusLabel('disabled')).toBe('停用')
    expect(paymentKindLabel('supplier_refund')).toBe('收回退款')
  })

  it('动作可见性：授权项 + 状态双判定', () => {
    expect(canSubmitOrder('draft', true)).toBe(true)
    expect(canSubmitOrder('draft', false)).toBe(false)
    expect(canSubmitOrder('submitted', true)).toBe(false)
    expect(canConfirmReceipt('draft', true)).toBe(true)
    expect(canConfirmReceipt('confirmed', true)).toBe(false)
    expect(canConfirmReturn('draft', true)).toBe(true)
    expect(canConfirmPayment('draft', true)).toBe(true)
    expect(canConfirmPayment('confirmed', true)).toBe(false)
  })

  it('对账单动作读后端 allowed_actions', () => {
    expect(settlementActionEnabled(['confirm_settlement', 'void_settlement'], 'confirm_settlement', true)).toBe(true)
    expect(settlementActionEnabled(['confirm_settlement'], 'confirm_settlement', false)).toBe(false)
    expect(settlementActionEnabled(['void_settlement'], 'confirm_settlement', true)).toBe(false)
    expect(settlementActionEnabled(undefined, 'void_settlement', true)).toBe(false)
  })

  it('退货成本列需双条件且后端返回非空', () => {
    expect(returnCostVisible(true, true, true)).toBe(true)
    expect(returnCostVisible(true, true, false)).toBe(false)
    expect(returnCostVisible(true, false, true)).toBe(false)
    expect(returnCostVisible(false, true, true)).toBe(false)
  })

  it('行数据取值：缺失显示 —，allowed_actions 只取字符串', () => {
    expect(rowText({ po_no: 'CG1' }, 'po_no')).toBe('CG1')
    expect(rowText({ po_no: null }, 'po_no')).toBe('—')
    expect(rowStatus({ status: 'draft' })).toBe('draft')
    expect(rowStatus({})).toBe('')
    expect(rowActions({ allowed_actions: ['void_settlement', 3] })).toEqual(['void_settlement'])
    expect(rowActions({})).toEqual([])
  })

  it('行内金额字段：数字/字符串原样，缺失为 null', () => {
    expect(rowCent({ total_amount_cent: 36000 }, 'total_amount_cent')).toBe(36000)
    expect(rowCent({ total_cost_value: '39.00' }, 'total_cost_value')).toBe('39.00')
    expect(rowCent({ total_cost_value: null }, 'total_cost_value')).toBeNull()
  })

  it('409 读顶层状态并刷新', () => {
    const result = describePurchaseError(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '已被并发确认',
        requestId: 'req-po-409',
        currentStatus: 'confirmed',
        allowedActions: [],
      }),
    )
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.currentStatus).toBe('confirmed')
  })

  it('行内动作：行带 allowed_actions 时以行为准，否则按状态闭集', () => {
    const byRow = actionAllowedForRow(
      { status: 'draft', allowed_actions: ['cancel_purchase'] },
      'submit_purchase',
      true,
      PURCHASE_ORDER_ACTIONS,
    )
    expect(byRow).toBe(false)
    expect(
      actionAllowedForRow(
        { status: 'draft', allowed_actions: [] },
        'submit_purchase',
        true,
        PURCHASE_ORDER_ACTIONS,
      ),
    ).toBe(false)
    expect(actionAllowedForRow({ status: 'draft' }, 'submit_purchase', true, PURCHASE_ORDER_ACTIONS)).toBe(
      true,
    )
    expect(
      actionAllowedForRow({ status: 'draft' }, 'submit_purchase', false, PURCHASE_ORDER_ACTIONS),
    ).toBe(false)
    expect(
      actionAllowedForRow({ status: 'confirmed' }, 'receive_purchase', true, PURCHASE_RECEIPT_ACTIONS),
    ).toBe(false)
    expect(
      actionAllowedForRow({ status: 'draft' }, 'pay_supplier', true, SUPPLIER_PAYMENT_ACTIONS),
    ).toBe(true)
  })

  it('付款方式与往来类型文案，未知值原样回显', () => {
    expect(paymentMethodLabel('offset')).toBe('抵扣')
    expect(paymentMethodLabel('mystery')).toBe('mystery')
    expect(ledgerKindLabel('supplier_refund')).toBe('收回退款')
    expect(ledgerKindLabel(null)).toBe('—')
    expect(purchaseEmptyText('reconciliation')).toBe('暂无供应商往来数据')
  })
})
