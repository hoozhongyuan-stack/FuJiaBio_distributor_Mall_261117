import { ApiError } from '@/api/http'
import type { DailyOrderReportRow, DashboardScope } from '@/api/types'

/** 工作台统计周期（今日 / 昨日 / 本月）。 */
export type DashboardPeriod = 'today' | 'yesterday' | 'month'

export const DASHBOARD_PERIOD_OPTIONS: readonly { value: DashboardPeriod; label: string }[] = [
  { value: 'today', label: '今日' },
  { value: 'yesterday', label: '昨日' },
  { value: 'month', label: '本月' },
]

export function dashboardPeriodLabel(period: DashboardPeriod): string {
  return DASHBOARD_PERIOD_OPTIONS.find((item) => item.value === period)?.label ?? period
}

/** 由业务日 `YYYY-MM-DD` 计算周期闭区间；不依赖浏览器时区。 */
export function dashboardPeriodRange(
  period: DashboardPeriod,
  asOf: string,
): { from: string; to: string } {
  if (period === 'month') {
    return { from: `${asOf.slice(0, 8)}01`, to: asOf }
  }
  if (period === 'yesterday') {
    const [year, month, day] = asOf.split('-').map(Number)
    const date = new Date(Date.UTC(year ?? 1970, (month ?? 1) - 1, day ?? 1))
    date.setUTCDate(date.getUTCDate() - 1)
    const previous = date.toISOString().slice(0, 10)
    return { from: previous, to: previous }
  }
  return { from: asOf, to: asOf }
}

const YUAN_SCALE = 8

/** 元金额字符串（numeric(28,8)）→ 以 1e-8 元为单位的整数，避免浮点累加误差。 */
function yuanStringToScaled(raw: string): bigint {
  const text = raw.trim()
  const negative = text.startsWith('-')
  const body = negative || text.startsWith('+') ? text.slice(1) : text
  const [intPart = '0', fracPart = ''] = body.split('.')
  const intDigits = intPart.replace(/^0+(?=\d)/, '') || '0'
  const fracDigits = (fracPart + '0'.repeat(YUAN_SCALE)).slice(0, YUAN_SCALE)
  const scaled = BigInt(intDigits) * 10n ** BigInt(YUAN_SCALE) + BigInt(fracDigits || '0')
  return negative ? -scaled : scaled
}

function scaledToYuanString(value: bigint): string {
  const negative = value < 0n
  const absolute = negative ? -value : value
  const unit = 10n ** BigInt(YUAN_SCALE)
  const intPart = absolute / unit
  const fracPart = (absolute % unit).toString().padStart(YUAN_SCALE, '0')
  return `${negative ? '-' : ''}${intPart}.${fracPart}`
}

/** 累加元金额字符串；任一行缺值（null）则整体返回 null（成本双条件缺一）。 */
export function sumYuanStrings(values: (string | null | undefined)[]): string | null {
  if (values.some((value) => value === null || value === undefined)) return null
  let total = 0n
  for (const value of values) {
    total += yuanStringToScaled(value as string)
  }
  return scaledToYuanString(total)
}

export interface DashboardPeriodMetrics {
  orderCount: number
  netReceivedCent: number
  saleCost: string | null
  grossProfit: string | null
}

/** 将 `GET /admin/reports/daily-orders` 的日×仓行聚合为区间指标（订单数 / 净收 / 销售成本 / 毛利）。 */
export function aggregateDailyOrders(
  rows: DailyOrderReportRow[],
  costVisible: boolean,
): DashboardPeriodMetrics {
  const orderCount = rows.reduce((sum, row) => sum + row.order_count, 0)
  const netReceivedCent = rows.reduce((sum, row) => sum + row.net_received_cent, 0)
  if (!costVisible) {
    return { orderCount, netReceivedCent, saleCost: null, grossProfit: null }
  }
  return {
    orderCount,
    netReceivedCent,
    saleCost: sumYuanStrings(rows.map((row) => row.sale_cost)),
    grossProfit: sumYuanStrings(rows.map((row) => row.gross_profit)),
  }
}

/** 工作台范围文案（四维范围快照）。 */
export function scopeText(scope: DashboardScope): string {
  const warehouse =
    scope.warehouse_ids === null
      ? '全店'
      : scope.warehouse_ids.length === 0
        ? '无授权仓库（空范围）'
        : scope.warehouse_ids.map((id) => `#${id}`).join('、')
  const months = scope.months_limit === null ? '不限时间' : `近 ${scope.months_limit} 个月`
  const owner = scope.owner_salesperson === null ? '' : ` · 客户归属业务员 #${scope.owner_salesperson}`
  return `仓库：${warehouse} · ${months}${owner}`
}

/** numeric(28,8) 元字符串展示为两位小数（字符串拆分，不走浮点）；null/空 → —。 */
export function dashboardYuanText(raw: string | null | undefined): string {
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

/** 工作台错误文案。 */
export function describeDashboardError(caught: unknown): string {
  if (caught instanceof ApiError) {
    if (caught.status === 403) return '无权限访问工作台（仅登录员工可用）'
    if (caught.status === 401) return '登录已失效，请重新登录'
    return caught.message || `请求失败（${caught.status}）`
  }
  return caught instanceof Error ? caught.message : '请求失败'
}

/** 统计周期区间指标错误文案。 */
export function describeDashboardPeriodError(caught: unknown): string {
  if (caught instanceof ApiError) {
    if (caught.status === 403) return '无权限查看区间经营指标（需要 report.view 授权）'
    if (caught.status === 401) return '登录已失效，请重新登录'
    return caught.message || `请求失败（${caught.status}）`
  }
  return caught instanceof Error ? caught.message : '请求失败'
}
