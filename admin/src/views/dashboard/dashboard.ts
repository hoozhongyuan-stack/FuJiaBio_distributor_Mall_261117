import { ApiError } from '@/api/http'
import type { DashboardScope } from '@/api/types'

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
