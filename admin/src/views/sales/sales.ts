/**
 * 业务员端后台只读页（拜访打卡 / 跟进记录）纯逻辑：
 * 列表筛选、时间/坐标展示；接口字段只有 customer_id / salesperson_id，不虚构姓名。
 */

import type { SalesFollowUp, SalesVisit } from '@/api/types'

export interface VisitFilters {
  customerId: string
  salespersonId: string
  address: string
}

export interface FollowUpFilters {
  customerId: string
  salespersonId: string
  keyword: string
}

export function emptyVisitFilters(): VisitFilters {
  return { customerId: '', salespersonId: '', address: '' }
}

export function emptyFollowUpFilters(): FollowUpFilters {
  return { customerId: '', salespersonId: '', keyword: '' }
}

export function formatSalesDateTime(value: string | null | undefined): string {
  if (!value) return '—'
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return value
  return date.toLocaleString('zh-CN', { hour12: false })
}

export function visitLocationText(visit: SalesVisit): string {
  return visit.address_text.trim() || '—'
}

export function visitCoordinateText(visit: SalesVisit): string {
  return `${visit.latitude.toFixed(6)}, ${visit.longitude.toFixed(6)}`
}

/** 按客户 / 业务员 / 地点筛选打卡记录（接口无分页与地点检索参数，前端本地筛）。 */
export function filterVisits(items: SalesVisit[], filters: VisitFilters): SalesVisit[] {
  const customerId = filters.customerId.trim()
  const salespersonId = filters.salespersonId.trim()
  const address = filters.address.trim().toLowerCase()
  return items.filter((item) => {
    if (customerId && String(item.customer_id) !== customerId) return false
    if (salespersonId && String(item.salesperson_id) !== salespersonId) return false
    if (address) {
      const haystack = `${item.address_text} ${item.latitude} ${item.longitude}`.toLowerCase()
      if (!haystack.includes(address)) return false
    }
    return true
  })
}

/** 按客户 / 业务员 / 内容筛选跟进记录（接口无内容检索参数，前端本地筛）。 */
export function filterFollowUps(
  items: SalesFollowUp[],
  filters: FollowUpFilters,
): SalesFollowUp[] {
  const customerId = filters.customerId.trim()
  const salespersonId = filters.salespersonId.trim()
  const keyword = filters.keyword.trim().toLowerCase()
  return items.filter((item) => {
    if (customerId && String(item.customer_id) !== customerId) return false
    if (salespersonId && String(item.salesperson_id) !== salespersonId) return false
    if (keyword && !item.content.toLowerCase().includes(keyword)) return false
    return true
  })
}

export function describeSalesError(caught: unknown, forbiddenText: string): {
  forbidden: boolean
  message: string
} {
  if (caught instanceof Error) {
    const status = (caught as { status?: unknown }).status
    if (status === 403) return { forbidden: true, message: forbiddenText }
    return { forbidden: false, message: caught.message }
  }
  return { forbidden: false, message: '请求失败' }
}
