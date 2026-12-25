/**
 * B5 财务只读三页视图逻辑单测（金额、标签、空态/无权限文案）。
 */
import { describe, expect, it } from 'vitest'

import type {
  RecoveryRecordRow,
  SalesReceiptRow,
  VarianceRegisterRow,
} from '@/api/types'
import {
  recoveryAmountText,
  recoveryRecordsEmptyText,
  recoveryRecordsForbiddenText,
  receiptKindLabel,
  receiptMethodLabel,
  receiptAmountText,
  salesReceiptsEmptyText,
  salesReceiptsForbiddenText,
  varianceAmountText,
  varianceKindLabel,
  varianceRegisterEmptyText,
  varianceRegisterForbiddenText,
} from './finance'

function receiptRow(overrides: Partial<SalesReceiptRow> = {}): SalesReceiptRow {
  return {
    entry_id: 1,
    kind: 'payment',
    method: 'online',
    direction: 'in',
    amount_cent: 123456,
    occurred_at: '2026-12-25T10:00:00Z',
    order_id: null,
    order_no: null,
    customer_id: null,
    customer_name: null,
    task_no: null,
    source_type: 'order',
    source_no: null,
    note: '',
    ...overrides,
  }
}

function recoveryRow(overrides: Partial<RecoveryRecordRow> = {}): RecoveryRecordRow {
  return {
    recovery_item_id: 1,
    sign_id: 2,
    order_id: 3,
    order_no: 'SO20261225',
    order_status: 'completed',
    task_no: null,
    customer_id: 4,
    customer_name: '示例客户',
    recovery_product_id: 5,
    product_name: '周转瓶',
    unit_name: '个',
    unit_price_cent: 500,
    qty: 12,
    amount_cent: 6000,
    signed_at: null,
    warehouse_id: 7,
    ...overrides,
  }
}

function varianceRow(overrides: Partial<VarianceRegisterRow> = {}): VarianceRegisterRow {
  return {
    variance_id: 1,
    transfer_id: 2,
    transfer_no: 'TR20261225',
    transfer_item_id: 3,
    kind: 'loss',
    qty: 2,
    amount: '12.50',
    reason: '破损',
    reverse_transfer_id: null,
    reverse_transfer_no: null,
    outbound_id: null,
    outbound_no: null,
    from_warehouse_id: 7,
    to_warehouse_id: 8,
    sku_id: 9,
    sku_code: 'SKU-001',
    product_name: '示例商品',
    created_by: null,
    created_at: '2026-12-25T10:00:00Z',
    ...overrides,
  }
}

describe('销售收款流水标签与金额', () => {
  it('收款/上缴/退款冲抵三种类型文案闭集', () => {
    expect(receiptKindLabel('payment')).toBe('收款')
    expect(receiptKindLabel('remitted')).toBe('上缴')
    expect(receiptKindLabel('refund_offset')).toBe('退款冲抵')
    expect(receiptKindLabel(null)).toBe('—')
  })

  it('在线/货到付款/退款方式文案闭集', () => {
    expect(receiptMethodLabel('online')).toBe('在线')
    expect(receiptMethodLabel('cod')).toBe('货到付款')
    expect(receiptMethodLabel('refund')).toBe('退款')
    expect(receiptMethodLabel(undefined)).toBe('—')
  })

  it('金额走 formatCent 千分位', () => {
    expect(receiptAmountText(receiptRow({ amount_cent: 123456 }))).toBe('1,234.56')
    expect(receiptAmountText(receiptRow({ amount_cent: -123456 }))).toBe('-1,234.56')
  })

  it('无权限/空态文案', () => {
    expect(salesReceiptsForbiddenText()).toContain('finance.receipt.view')
    expect(salesReceiptsEmptyText()).toContain('销售收款流水')
  })
})

describe('回收记录', () => {
  it('金额 = 单价 × 数量的分口径', () => {
    expect(recoveryAmountText(recoveryRow({ unit_price_cent: 500, qty: 12, amount_cent: 6000 }))).toBe('60.00')
  })

  it('无权限/空态文案', () => {
    expect(recoveryRecordsForbiddenText()).toContain('finance.recovery.view')
    expect(recoveryRecordsEmptyText()).toContain('回收记录')
  })
})

describe('差异核对登记', () => {
  it('损耗/退货类型文案闭集', () => {
    expect(varianceKindLabel('loss')).toBe('损耗')
    expect(varianceKindLabel('return')).toBe('退货')
  })

  it('成本金额按字符串元换算为分并千分位', () => {
    expect(varianceAmountText(varianceRow({ amount: '12.50' }))).toBe('12.50')
    expect(varianceAmountText(varianceRow({ amount: '12345.60' }))).toBe('12,345.60')
  })

  it('成本双条件缺失时展示「—」', () => {
    expect(varianceAmountText(varianceRow({ amount: null }))).toBe('—')
  })

  it('无权限/空态文案', () => {
    expect(varianceRegisterForbiddenText()).toContain('finance.variance.view')
    expect(varianceRegisterEmptyText()).toContain('差异核对登记')
  })
})
