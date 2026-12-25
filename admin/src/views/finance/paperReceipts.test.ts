import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import type { PaperReceiptSummary } from '@/api/types'
import {
  describeReceiptError,
  formatReceiptAmount,
  missingPagesText,
  paperReceiptEmptyText,
  receiptProgressText,
} from './paperReceipts'

function summary(overrides: Partial<PaperReceiptSummary> = {}): PaperReceiptSummary {
  return {
    note_no: 'SH202612190001',
    order_no: 'XS202612190001',
    courier_name: '配送员甲',
    signed_at: '2026-12-19T02:00:00Z',
    expected_pages: 2,
    finance_received_pages: 0,
    returned_received_pages: 0,
    missing: [],
    receivable_cent: 4800,
    confirmed_cent: 0,
    diff_cent: 4800,
    status: 'pending',
    receipt_ids: [],
    ...overrides,
  }
}

describe('纸质回单核对视图逻辑', () => {
  it('空态文案', () => {
    expect(paperReceiptEmptyText()).toBe('暂无待交回单')
  })

  it('409 读取顶层状态并刷新', () => {
    const error = new ApiError({
      status: 409,
      code: 'STATE_CONFLICT',
      message: '回单已登记',
      requestId: 'req-receipt-409',
      currentStatus: 'received',
      allowedActions: [],
    })
    const result = describeReceiptError(error)
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.currentStatus).toBe('received')
    expect(result.allowedActions).toEqual([])
  })

  it('金额格式统一走 formatCent', () => {
    expect(formatReceiptAmount(4800)).toBe('48.00')
    expect(formatReceiptAmount(0)).toBe('0.00')
  })

  it('缺联清单与欠款分列：缺联只列联次页码', () => {
    expect(missingPagesText([])).toBe('—')
    expect(
      missingPagesText([
        { copy_kind: 'finance', page_no: 1 },
        { copy_kind: 'returned', page_no: 2 },
      ]),
    ).toBe('财务联第 1 页、回单联第 2 页')
  })

  it('两联实收进度文案', () => {
    expect(receiptProgressText(summary())).toBe('财务联 0/2 · 回单联 0/2')
    expect(
      receiptProgressText(summary({ finance_received_pages: 2, returned_received_pages: 1 })),
    ).toBe('财务联 2/2 · 回单联 1/2')
  })
})
