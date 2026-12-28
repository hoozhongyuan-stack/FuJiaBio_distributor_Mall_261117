import { ApiError } from '@/api/http'

export type ArchiveType = 'orders' | 'stock'

export const ARCHIVE_TYPE_LABELS: Record<ArchiveType, string> = {
  orders: '订单',
  stock: '库存流水',
}

export const ARCHIVE_STATUS_LABELS: Record<string, string> = {
  pending: '等待执行',
  running: '执行中',
  completed: '已完成',
  failed: '失败',
}

export function archiveTypeLabel(value: string): string {
  return ARCHIVE_TYPE_LABELS[value as ArchiveType] ?? value
}

export function archiveStatusLabel(value: string): string {
  return ARCHIVE_STATUS_LABELS[value] ?? value
}

/** 冷表查询范围校验：from/to 必填、格式 YYYY-MM-DD、不倒置、≤366 天。 */
export function validateArchiveQueryRange(from: string, to: string): string {
  const start = from.trim()
  const end = to.trim()
  if (!start || !end) return '冷表查询必须提供开始与结束日期（YYYY-MM-DD）'
  if (!/^\d{4}-\d{2}-\d{2}$/.test(start) || !/^\d{4}-\d{2}-\d{2}$/.test(end)) {
    return '日期格式须为 YYYY-MM-DD'
  }
  if (end < start) return '结束日期不得早于开始日期'
  const startMs = Date.parse(`${start}T00:00:00Z`)
  const endMs = Date.parse(`${end}T00:00:00Z`)
  if (Number.isFinite(startMs) && Number.isFinite(endMs)) {
    const days = Math.floor((endMs - startMs) / 86_400_000) + 1
    if (days > 366) return '日期区间不超过 366 天'
  }
  return ''
}

/** 归档相关错误文案（403/409 平铺 current_status/422 details）。 */
export function describeArchiveError(caught: unknown): string {
  if (caught instanceof ApiError) {
    if (caught.status === 403) {
      return '无权限：归档批次需要 archive.manage，冷表查询需要 archive.view'
    }
    if (caught.status === 404) return '归档批次不存在'
    if (caught.status === 409) {
      const actions = caught.allowedActions.length
        ? `；可执行：${caught.allowedActions.join('、')}`
        : ''
      return `状态冲突：当前状态 ${caught.currentStatus ?? '未知'}（同类型已有活跃批次或幂等冲突）${actions}`
    }
    if (caught.status === 422) {
      const details = caught.details
        .map((detail) => (detail.field ? `${detail.field}：${detail.reason}` : detail.reason))
        .join('；')
      return `${caught.message || '参数校验失败'}${details ? `（${details}）` : ''}`
    }
    return caught.message || `请求失败（${caught.status}）`
  }
  return caught instanceof Error ? caught.message : '请求失败'
}

/** 归档批次卡片摘要（作业/库存分别展示金额与数量成本；成本不可见时隐藏）。 */
export function batchSummaryText(batch: {
  archive_type: string
  row_count: number
  amount_cent: number
  qty_total: number
  cost_total: string | null
}): string {
  if (batch.archive_type === 'orders') {
    return `${batch.row_count} 单 / 实付合计 ${batch.amount_cent} 分`
  }
  const cost = batch.cost_total === null ? '成本已隐藏' : batch.cost_total
  return `${batch.row_count} 条流水 / 数量 ${batch.qty_total} / 金额 ${cost}`
}
