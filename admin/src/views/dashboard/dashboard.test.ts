import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import type { DailyOrderReportRow } from '@/api/types'

import {
  aggregateDailyOrders,
  dashboardPeriodRange,
  dashboardYuanText,
  describeDashboardError,
  describeDashboardPeriodError,
  scopeText,
  sumYuanStrings,
} from './dashboard'

function reportRow(overrides: Partial<DailyOrderReportRow> = {}): DailyOrderReportRow {
  return {
    business_date: '2026-12-20',
    warehouse_id: 1,
    warehouse_code: 'W01',
    warehouse_name: '总仓',
    order_count: 2,
    gross_amount_cent: 50_000,
    discount_cent: 0,
    net_received_cent: 40_000,
    refund_cent: 0,
    sale_cost: '100.50000000',
    gross_profit: '299.50000000',
    rebuilt_at: '2026-12-21T00:00:00Z',
    ...overrides,
  }
}

describe('dashboard 纯逻辑（M5-05）', () => {
  it('四维范围文案：全仓 / 空范围 fail-closed / 指定仓库 / 近 N 月 / 客户归属', () => {
    expect(scopeText({ warehouse_ids: null, owner_salesperson: null, months_limit: null })).toBe(
      '仓库：全店 · 不限时间',
    )
    expect(
      scopeText({ warehouse_ids: [], owner_salesperson: null, months_limit: null }),
    ).toContain('无授权仓库（空范围）')
    expect(
      scopeText({ warehouse_ids: [2, 5], owner_salesperson: 9, months_limit: 6 }),
    ).toBe('仓库：#2、#5 · 近 6 个月 · 客户归属业务员 #9')
  })

  it('成本/毛利 numeric 字符串展示两位小数；null 为 —', () => {
    expect(dashboardYuanText(null)).toBe('—')
    expect(dashboardYuanText('312.00000000')).toBe('312.00')
    expect(dashboardYuanText('372.5')).toBe('372.50')
    expect(dashboardYuanText('-12.345')).toBe('-12.345')
  })

  it('错误文案：403 提示仅登录员工可用；其他透传 message', () => {
    const forbidden = new ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权限',
      requestId: 'req-1',
    })
    expect(describeDashboardError(forbidden)).toContain('仅登录员工可用')
    expect(describeDashboardError(new Error('网络错误'))).toBe('网络错误')
  })

  it('统计周期区间：今日/昨日/本月由业务日推导（跨月也正确）', () => {
    expect(dashboardPeriodRange('today', '2026-12-01')).toEqual({
      from: '2026-12-01',
      to: '2026-12-01',
    })
    expect(dashboardPeriodRange('yesterday', '2026-12-01')).toEqual({
      from: '2026-11-30',
      to: '2026-11-30',
    })
    expect(dashboardPeriodRange('yesterday', '2026-01-01')).toEqual({
      from: '2025-12-31',
      to: '2025-12-31',
    })
    expect(dashboardPeriodRange('month', '2026-12-21')).toEqual({
      from: '2026-12-01',
      to: '2026-12-21',
    })
  })

  it('日订单行聚合：订单数/净收求和，金额字符串无浮点误差累加', () => {
    const rows = [
      reportRow(),
      reportRow({ order_count: 3, net_received_cent: 60_000, sale_cost: '0.10000000', gross_profit: '0.20000000' }),
    ]
    expect(aggregateDailyOrders(rows, true)).toEqual({
      orderCount: 5,
      netReceivedCent: 100_000,
      saleCost: '100.60000000',
      grossProfit: '299.70000000',
    })
    expect(sumYuanStrings(['-1.00000000', '2.50000000'])).toBe('1.50000000')
    expect(aggregateDailyOrders(rows, false)).toEqual({
      orderCount: 5,
      netReceivedCent: 100_000,
      saleCost: null,
      grossProfit: null,
    })
    expect(sumYuanStrings([null, '1'])).toBeNull()
    expect(aggregateDailyOrders([], true).saleCost).toBe('0.00000000')
  })

  it('周期错误文案：403 提示 report.view', () => {
    const forbidden = new ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权限',
      requestId: 'req-1',
    })
    expect(describeDashboardPeriodError(forbidden)).toContain('report.view')
  })
})
