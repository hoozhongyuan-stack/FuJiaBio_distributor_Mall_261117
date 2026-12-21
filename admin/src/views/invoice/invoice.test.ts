import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import type { Invoice, InvoiceApplication } from '@/api/m4'
import { money } from '@/views/m4/common'
import {
  applicationEmptyText,
  applicationStatusLabel,
  canIssueApplication,
  canRedFlush,
  canReviewApplication,
  describeInvoiceError,
  invoiceNetCent,
  invoiceStatusLabel,
  invoiceTypeLabel,
  redFlushableCent,
} from './invoice'

function application(overrides: Partial<InvoiceApplication> = {}): InvoiceApplication {
  return {
    application_no: 'FP202612210001',
    order_no: 'XS202612210001',
    customer_id: 1,
    title_type: 'company',
    title_name: '测试公司',
    tax_no: '91310000MA1FL0XX9K',
    amount_requested_cent: 48_000,
    status: 'submitted',
    reject_reason: null,
    available_cent: 48_000,
    reviewed_at: null,
    ...overrides,
  }
}

function invoice(overrides: Partial<Invoice> = {}): Invoice {
  return {
    invoice_no: 'INV-001',
    application_no: 'FP202612210001',
    order_no: 'XS202612210001',
    invoice_type: 'normal',
    amount_cent: 48_000,
    red_flushed_cent: 0,
    status: 'issued',
    issued_date: '2026-12-21',
    file_id: 9,
    red_flushes: [],
    ...overrides,
  }
}

describe('发票视图逻辑', () => {
  it('空态文案', () => {
    expect(applicationEmptyText()).toBe('暂无开票申请')
  })

  it('状态文案，未知状态原样回显', () => {
    expect(applicationStatusLabel('accepted')).toBe('已受理')
    expect(applicationStatusLabel('mystery')).toBe('mystery')
    expect(invoiceStatusLabel('fully_red_flushed')).toBe('已红冲')
  })

  it('动作可见性：授权项 + 状态双判定', () => {
    expect(canReviewApplication(application(), true)).toBe(true)
    expect(canReviewApplication(application(), false)).toBe(false)
    expect(canReviewApplication(application({ status: 'accepted' }), true)).toBe(false)
    expect(canIssueApplication(application({ status: 'accepted' }), true)).toBe(true)
    expect(canIssueApplication(application(), true)).toBe(false)
    expect(canRedFlush(invoice(), true)).toBe(true)
    expect(canRedFlush(invoice({ status: 'fully_red_flushed' }), true)).toBe(false)
    expect(canRedFlush(invoice(), false)).toBe(false)
  })

  it('净额与可红冲额为整数分运算', () => {
    const row = invoice({ amount_cent: 48_000, red_flushed_cent: 9_600 })
    expect(invoiceNetCent(row)).toBe(38_400)
    expect(redFlushableCent(row)).toBe(38_400)
    expect(money(invoiceNetCent(row))).toBe('384.00')
    expect(redFlushableCent(invoice({ status: 'fully_red_flushed', red_flushed_cent: 48_000 }))).toBe(0)
  })

  it('409 读顶层状态并刷新', () => {
    const result = describeInvoiceError(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '申请已被并发受理',
        requestId: 'req-inv-409',
        currentStatus: 'accepted',
        allowedActions: ['issue_invoice'],
      }),
    )
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.allowedActions).toEqual(['issue_invoice'])
  })

  it('发票类型文案，未知值原样回显', () => {
    expect(invoiceTypeLabel('special')).toBe('专票')
    expect(invoiceTypeLabel('normal')).toBe('普票')
    expect(invoiceTypeLabel('mystery')).toBe('mystery')
    expect(invoiceTypeLabel(null)).toBe('—')
  })
})
