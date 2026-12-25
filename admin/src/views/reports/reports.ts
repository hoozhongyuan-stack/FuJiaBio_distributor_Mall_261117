import { ApiError } from '@/api/http'
import type { ExportJob, ExportJobType } from '@/api/types'

/**
 * 导出类型闭集（S17/0029；9 类）。
 * 与 `ExportJobType` 一一对应：ReportsView 只做前端标签映射。
 */
export type ReportType = ExportJobType
/** 报表类型（S16：日订单/日库存；重算与快照专用，不接 9 类导出）。 */
export type DailyReportType = 'daily_orders' | 'daily_stock'
export type ExportJobStatus = 'pending' | 'running' | 'succeeded' | 'failed'

export const REPORT_TYPE_LABELS: Record<ReportType, string> = {
  daily_orders: '每日订单',
  daily_stock: '每日库存',
  order: '订单列表',
  order_selected: '所选订单',
  reconciliation_customers: '客户对账',
  reconciliation_suppliers: '供应商对账',
  variance_register: '差异登记',
  sales_receipts: '销售收款',
  recovery_records: '回收记录',
}

/**
 * P2：经营报表页签（S16 重算/快照）的类型标签独立成表。
 * 之前借用 `REPORT_TYPE_LABELS`——虽然键名恰好重合，但「报表口径」与「导出任务类型」
 * 是两套语义（后者会扩到 9 类），共用一张表容易在后续导出类型增减时被误改。
 */
export const DAILY_REPORT_TYPE_LABELS: Record<DailyReportType, string> = {
  daily_orders: '日订单',
  daily_stock: '日库存',
}

export const EXPORT_STATUS_LABELS: Record<ExportJobStatus, string> = {
  pending: '等待执行',
  running: '生成中',
  succeeded: '已完成',
  failed: '失败',
}

export function reportTypeLabel(value: string): string {
  return REPORT_TYPE_LABELS[value as ReportType] ?? value
}

export function exportStatusLabel(value: string): string {
  return EXPORT_STATUS_LABELS[value as ExportJobStatus] ?? value
}

/** P2-3：任务状态 tag 语义映射（pending=info / running=warning / succeeded=success / failed=danger）。 */
export function exportStatusTagType(value: string): 'info' | 'warning' | 'success' | 'danger' {
  switch (value) {
    case 'pending':
      return 'info'
    case 'running':
      return 'warning'
    case 'succeeded':
      return 'success'
    case 'failed':
      return 'danger'
    default:
      return 'info'
  }
}

/**
 * numeric(28,8) 元字符串展示为两位小数（纯字符串拆分，不引入浮点运算）。
 * `null`/空串表示无成本查看权限，展示为 `—`。
 */
export function decimalYuanText(raw: string | null | undefined): string {
  if (raw === null || raw === undefined || raw.trim() === '') return '—'
  const text = raw.trim()
  let sign = ''
  let body = text
  if (body.startsWith('-')) {
    sign = '-'
    body = body.slice(1)
  } else if (body.startsWith('+')) {
    body = body.slice(1)
  }
  const [intRaw = '0', fracRaw = ''] = body.split('.')
  const intPart = intRaw.replace(/^0+(?=\d)/, '') || '0'
  const grouped = intPart.replace(/\B(?=(\d{3})+(?!\d))/g, ',')
  let frac = fracRaw.replace(/0+$/, '')
  if (frac.length === 0) frac = '00'
  else if (frac.length === 1) frac = `${frac}0`
  return `${sign}${grouped}.${frac}`
}

/** 校验日期闭区间（YYYY-MM-DD）；返回空串表示通过。后端仍做最终校验。 */
export function validateDateRange(
  from: string,
  to: string,
  fromLabel = '开始日期',
  toLabel = '结束日期',
): string {
  const start = from.trim()
  const end = to.trim()
  if (!start || !end) return `${fromLabel}与${toLabel}必填（YYYY-MM-DD）`
  if (!/^\d{4}-\d{2}-\d{2}$/.test(start) || !/^\d{4}-\d{2}-\d{2}$/.test(end)) {
    return '日期格式须为 YYYY-MM-DD'
  }
  if (end < start) return `${toLabel}不得早于${fromLabel}`
  return ''
}

/** 仅 failed 任务可重试。 */
export function exportCanRetry(status: string): boolean {
  return status === 'failed'
}

/** 仅 succeeded 且已有产物文件的任务可下载。 */
export function exportCanDownload(job: Pick<ExportJob, 'status' | 'file_id'>): boolean {
  return job.status === 'succeeded' && job.file_id !== null && job.file_id !== undefined
}

function detailText(caught: ApiError): string {
  const details = caught.details
    .map((detail) => (detail.field ? `${detail.field}：${detail.reason}` : detail.reason))
    .join('；')
  return `${caught.message || '参数校验失败'}${details ? `（${details}）` : ''}`
}

/** 报表相关错误文案（403/409 平铺 current_status + allowed_actions/422 details）。 */
export function describeReportError(caught: unknown): string {
  if (caught instanceof ApiError) {
    if (caught.status === 403) {
      return '无权限：需要“报表查看/重算”授权（report.view / report.manage）'
    }
    if (caught.status === 409) {
      const actions = caught.allowedActions.length
        ? `；可执行：${caught.allowedActions.join('、')}`
        : ''
      return `状态冲突：当前状态 ${caught.currentStatus ?? '未知'}，已确认期间不可变${actions}`
    }
    if (caught.status === 422) return detailText(caught)
    return caught.message || `请求失败（${caught.status}）`
  }
  return caught instanceof Error ? caught.message : '请求失败'
}

/** 导出相关错误文案。 */
export function describeExportError(caught: unknown): string {
  if (caught instanceof ApiError) {
    if (caught.status === 403) {
      return '无权限：需要“导出执行”授权（export.execute），且仅可操作本人创建的任务'
    }
    if (caught.status === 404) return '导出任务不存在'
    if (caught.status === 409) {
      if (caught.currentStatus === 'failed') {
        return '状态冲突：任务已达到最大尝试次数（当前状态 failed），请重新创建导出任务'
      }
      const actions = caught.allowedActions.length
        ? `；可执行：${caught.allowedActions.join('、')}`
        : ''
      return `状态冲突：当前状态 ${caught.currentStatus ?? '未知'}，仅失败任务可重试${actions}`
    }
    if (caught.status === 422) return detailText(caught)
    return caught.message || `请求失败（${caught.status}）`
  }
  return caught instanceof Error ? caught.message : '请求失败'
}
