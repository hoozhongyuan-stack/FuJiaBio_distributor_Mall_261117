import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'

import {
  archiveStatusLabel,
  archiveTypeLabel,
  batchSummaryText,
  describeArchiveError,
  validateArchiveQueryRange,
} from './archiveCenter'

describe('archiveCenter 纯逻辑（M5-05）', () => {
  it('类型/状态文案与批次摘要', () => {
    expect(archiveTypeLabel('orders')).toBe('订单')
    expect(archiveTypeLabel('stock')).toBe('库存流水')
    expect(archiveStatusLabel('pending')).toBe('等待执行')
    expect(archiveStatusLabel('completed')).toBe('已完成')
    expect(archiveStatusLabel('failed')).toBe('失败')
    expect(
      batchSummaryText({
        archive_type: 'orders',
        row_count: 2,
        amount_cent: 3000,
        qty_total: 0,
        cost_total: '0',
      }),
    ).toBe('2 单 / 实付合计 3000 分')
    expect(
      batchSummaryText({
        archive_type: 'stock',
        row_count: 3,
        amount_cent: 0,
        qty_total: 12,
        cost_total: '30.00000000',
      }),
    ).toBe('3 条流水 / 数量 12 / 金额 30.00000000')
  })

  it('冷表区间校验：必填 / 格式 / 倒置 / 超 366 天 / 合法', () => {
    expect(validateArchiveQueryRange('', '2026-12-21')).toContain('必须提供开始与结束日期')
    expect(validateArchiveQueryRange('2026/12/01', '2026-12-21')).toContain('YYYY-MM-DD')
    expect(validateArchiveQueryRange('2026-12-21', '2026-12-01')).toContain('不得早于')
    expect(validateArchiveQueryRange('2024-01-01', '2026-12-31')).toContain('366 天')
    expect(validateArchiveQueryRange('2026-12-01', '2026-12-21')).toBe('')
  })

  it('错误文案：403 区分 archive.manage/archive.view；409 平铺 current_status；422 details', () => {
    const forbidden = new ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权限',
      requestId: 'req-1',
    })
    expect(describeArchiveError(forbidden)).toContain('archive.manage')
    expect(describeArchiveError(forbidden)).toContain('archive.view')
    const conflict = new ApiError({
      status: 409,
      code: 'STATE_CONFLICT',
      message: '冲突',
      requestId: 'req-2',
      currentStatus: 'running',
      allowedActions: [],
    })
    expect(describeArchiveError(conflict)).toContain('running')
    expect(describeArchiveError(conflict)).toContain('活跃批次')
    const invalid = new ApiError({
      status: 422,
      code: 'VALIDATION_FAILED',
      message: '参数校验失败',
      requestId: 'req-3',
      details: [{ field: 'from', reason: '冷表查询必须提供开始日期' }],
    })
    expect(describeArchiveError(invalid)).toContain('from：冷表查询必须提供开始日期')
    const notFound = new ApiError({
      status: 404,
      code: 'NOT_FOUND',
      message: '不存在',
      requestId: 'req-4',
    })
    expect(describeArchiveError(notFound)).toBe('归档批次不存在')
  })
})
