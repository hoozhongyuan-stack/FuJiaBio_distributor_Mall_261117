import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  describePrintQueueError,
  formatQueueAmount,
  orderPrintStatusText,
  printQueueEmptyText,
  printQueueForbiddenText,
  summarizeBatchResult,
} from './printQueue'

describe('待打印队列视图逻辑', () => {
  it('空态文案明确指向待打印订单', () => {
    expect(printQueueEmptyText()).toBe('当前条件下没有待打印订单')
    expect(printQueueForbiddenText()).toBe('无订单查看权限')
  })

  it('409 读取顶层 current_status 与 allowed_actions 并要求刷新', () => {
    const error = new ApiError({
      status: 409,
      code: 'STATE_CONFLICT',
      message: '状态冲突',
      requestId: 'req-print-409',
      currentStatus: 'pending_outbound',
      allowedActions: ['print', 'confirm_print'],
    })
    const result = describePrintQueueError(error)
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.currentStatus).toBe('pending_outbound')
    expect(result.allowedActions).toEqual(['print', 'confirm_print'])
    expect(result.message).toContain('pending_outbound')
  })

  it('金额统一走 formatCent（分 → 元，不产生浮点误差）', () => {
    expect(formatQueueAmount(780000)).toBe('7,800.00')
    expect(formatQueueAmount(1)).toBe('0.01')
    expect(formatQueueAmount(0)).toBe('0.00')
  })

  it('批量打印结果区分已生成/跳过/失败', () => {
    const summary = summarizeBatchResult({
      results: [
        { order_no: 'XS1', note_no: 'SH1', job_id: 11, skipped: false, error: null },
        { order_no: 'XS2', note_no: null, job_id: null, skipped: true, error: null },
        { order_no: 'XS3', note_no: null, job_id: null, skipped: false, error: 'STATE_CONFLICT' },
      ],
    })
    expect(summary).toEqual({ created: 1, skipped: 1, failed: 1 })
  })

  it('无送货单时打印状态显示「未生成」', () => {
    expect(
      orderPrintStatusText({
        order_no: 'XS1',
        customer_status: 'pending_shipment',
        status: 'pending_print',
        channel: 'self',
        company_name: '甲公司',
        customer_id: 1,
        salesperson_id: null,
        warehouse_id: 1,
        warehouse_name: '主仓',
        payment_method: 'cod',
        goods_amount_cent: 100,
        discount_cent: 0,
        payable_cent: 100,
        paid_cent: 0,
        cod_overdue: false,
        pay_deadline_at: null,
        placed_at: '2026-12-19T00:00:00Z',
        print_status: null,
      }),
    ).toBe('未生成')
  })
})
