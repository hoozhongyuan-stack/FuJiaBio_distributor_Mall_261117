import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'

import {
  decimalYuanText,
  describeExportError,
  describeReportError,
  exportCanDownload,
  exportCanRetry,
  exportStatusLabel,
  reportTypeLabel,
  validateDateRange,
} from './reports'

function apiError(
  status: number,
  code: string,
  options: { currentStatus?: string; allowedActions?: string[]; details?: { field: string; reason: string }[] } = {},
) {
  return new ApiError({
    status,
    code,
    message: '请求失败',
    requestId: 'req-1',
    currentStatus: options.currentStatus,
    allowedActions: options.allowedActions,
    details: options.details,
  })
}

describe('reports 纯逻辑（M5-04）', () => {
  it('numeric(28,8) 元字符串展示为两位小数（字符串拆分，不走浮点）', () => {
    expect(decimalYuanText(null)).toBe('—')
    expect(decimalYuanText('')).toBe('—')
    expect(decimalYuanText('312.00000000')).toBe('312.00')
    expect(decimalYuanText('72.5')).toBe('72.50')
    expect(decimalYuanText('-0.50000000')).toBe('-0.50')
    expect(decimalYuanText('1234567.89000000')).toBe('1,234,567.89')
    expect(decimalYuanText('0')).toBe('0.00')
  })

  it('日期区间校验：必填 / 格式 / 倒置 / 合法', () => {
    expect(validateDateRange('', '2026-12-20')).toContain('必填')
    expect(validateDateRange('2026/12/20', '2026-12-21')).toContain('YYYY-MM-DD')
    expect(validateDateRange('2026-12-21', '2026-12-20', '期间开始', '期间结束')).toBe(
      '期间结束不得早于期间开始',
    )
    expect(validateDateRange('2026-12-20', '2026-12-21')).toBe('')
  })

  it('状态与类型文案 + 重试/下载判定', () => {
    expect(reportTypeLabel('daily_orders')).toBe('每日订单')
    expect(reportTypeLabel('daily_stock')).toBe('每日库存')
    expect(reportTypeLabel('order')).toBe('订单列表')
    expect(reportTypeLabel('order_selected')).toBe('所选订单')
    expect(reportTypeLabel('reconciliation_customers')).toBe('客户对账')
    expect(reportTypeLabel('reconciliation_suppliers')).toBe('供应商对账')
    expect(reportTypeLabel('variance_register')).toBe('差异登记')
    expect(reportTypeLabel('sales_receipts')).toBe('销售收款')
    expect(reportTypeLabel('recovery_records')).toBe('回收记录')
    expect(reportTypeLabel('other')).toBe('other')
    expect(exportStatusLabel('pending')).toBe('等待执行')
    expect(exportStatusLabel('succeeded')).toBe('已完成')
    expect(exportStatusLabel('failed')).toBe('失败')
    expect(exportCanRetry('failed')).toBe(true)
    expect(exportCanRetry('pending')).toBe(false)
    expect(exportCanRetry('succeeded')).toBe(false)
    expect(exportCanDownload({ status: 'succeeded', file_id: 9 })).toBe(true)
    expect(exportCanDownload({ status: 'succeeded', file_id: null })).toBe(false)
    expect(exportCanDownload({ status: 'failed', file_id: 9 })).toBe(false)
  })

  it('错误文案：403 / 409 平铺 / 422 details', () => {
    expect(describeReportError(apiError(403, 'FORBIDDEN'))).toContain('report.view')
    const conflict = describeReportError(
      apiError(409, 'STATE_CONFLICT', { currentStatus: 'confirmed', allowedActions: [] }),
    )
    expect(conflict).toContain('confirmed')
    expect(conflict).toContain('已确认期间不可变')
    const conflictWithActions = describeReportError(
      apiError(409, 'STATE_CONFLICT', { currentStatus: 'confirmed', allowedActions: ['save_draft'] }),
    )
    expect(conflictWithActions).toContain('save_draft')
    const invalid = describeReportError(
      apiError(422, 'VALIDATION_FAILED', {
        details: [{ field: 'date_to', reason: '结束日期不得早于开始日期' }],
      }),
    )
    expect(invalid).toContain('date_to：结束日期不得早于开始日期')

    expect(describeExportError(apiError(403, 'FORBIDDEN'))).toContain('export.execute')
    expect(describeExportError(apiError(404, 'NOT_FOUND'))).toBe('导出任务不存在')
    const exportConflict = describeExportError(
      apiError(409, 'STATE_CONFLICT', { currentStatus: 'succeeded', allowedActions: [] }),
    )
    expect(exportConflict).toContain('succeeded')
    expect(exportConflict).toContain('仅失败任务可重试')
    const attemptsCap = describeExportError(
      apiError(409, 'STATE_CONFLICT', { currentStatus: 'failed', allowedActions: [] }),
    )
    expect(attemptsCap).toContain('最大尝试次数')
    expect(attemptsCap).toContain('重新创建')
    expect(describeExportError(new Error('网络错误'))).toBe('网络错误')
  })
})
