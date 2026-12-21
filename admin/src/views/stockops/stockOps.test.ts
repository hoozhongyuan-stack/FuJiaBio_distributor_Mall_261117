import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import {
  countScopeLabel,
  countStatusLabel,
  describeStockOpsError,
  dispositionLabel,
  inTransitText,
  outboundKindLabel,
  outboundStatusLabel,
  stockActionEnabled,
  stockOpsEmptyText,
  ticketResolutionLabel,
  ticketStatusLabel,
  transferStatusLabel,
  varianceKindLabel,
} from './stockOps'

describe('库存作业视图逻辑', () => {
  it('空态文案按页签', () => {
    expect(stockOpsEmptyText('counts')).toBe('暂无盘点单')
    expect(stockOpsEmptyText('unknown')).toBe('暂无数据')
  })

  it('状态文案，未知状态原样回显', () => {
    expect(countStatusLabel('pending_disposition')).toBe('待处置')
    expect(ticketStatusLabel('resolved_transfer')).toBe('已换仓')
    expect(transferStatusLabel('partially_received')).toBe('部分接收')
    expect(outboundStatusLabel('confirmed')).toBe('已确认')
    expect(outboundKindLabel('loss')).toBe('报损')
    expect(dispositionLabel('shortage_ticket')).toBe('缺货工单')
    expect(countStatusLabel('mystery')).toBe('mystery')
  })

  it('动作可见性读后端 allowed_actions + 授权项', () => {
    expect(stockActionEnabled(['start_count'], 'start_count', true)).toBe(true)
    expect(stockActionEnabled(['start_count'], 'start_count', false)).toBe(false)
    expect(stockActionEnabled(['confirm_count'], 'start_count', true)).toBe(false)
    expect(stockActionEnabled(undefined, 'confirm_count', true)).toBe(false)
  })

  it('在途文案单独标记超期', () => {
    expect(inTransitText({ in_transit_base: 24, days_in_transit: 3, overdue: false })).toBe(
      '24（3 天）',
    )
    expect(inTransitText({ in_transit_base: 24, days_in_transit: 9, overdue: true })).toBe(
      '24（9 天，已超期）',
    )
  })

  it('409 读顶层状态并刷新', () => {
    const result = describeStockOpsError(
      new ApiError({
        status: 409,
        code: 'STOCK_COUNT_BOOK_CHANGED',
        message: '账面已变化',
        requestId: 'req-stock-409',
        currentStatus: 'counting',
        allowedActions: ['record_count', 'confirm_count'],
      }),
    )
    expect(result.kind).toBe('conflict')
    expect(result.refresh).toBe(true)
    expect(result.allowedActions).toEqual(['record_count', 'confirm_count'])
  })

  it('盘点范围 / 工单处置 / 差异核销文案，未知值原样回显', () => {
    expect(countScopeLabel('sku')).toBe('按规格')
    expect(countScopeLabel('mystery')).toBe('mystery')
    expect(ticketResolutionLabel('transfer')).toBe('换仓补货')
    expect(ticketResolutionLabel(null)).toBe('—')
    expect(varianceKindLabel('return')).toBe('退回原仓')
    expect(varianceKindLabel('loss')).toBe('报损')
  })
})
