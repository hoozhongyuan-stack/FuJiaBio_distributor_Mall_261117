/**
 * 订单列表筛选：URL query ↔ 请求参数的唯一转换点。
 *
 * 筛选写入 URL，返回列表时原样恢复（U23 后台侧）。日期按**业务日（北京时间）**换算成
 * 区间端点，避免浏览器时区不同导致「同一天的订单查不到」。
 */

import type { AdminOrderQuery } from '@/api/types'

/** 业务时区固定为北京时间（与后端 `ShopTimeZone` 一致）。 */
const SHOP_OFFSET = '+08:00'

/** 待打印队列的 tab 标识：查询/翻页/清空时必须保留，否则会掉回订单列表。 */
export const PRINT_QUEUE_TAB = 'to_print'

/** 列表筛选条件。 */
export interface OrderFilters {
  orderNo: string
  /** 下单日期区间 `[开始, 结束]`，格式 `YYYY-MM-DD`；空数组表示不限。 */
  dateRange: string[]
  company: string
  phone: string
  salespersonId: string
  warehouseId: string
  paymentMethod: string
  status: string
  /** M3-13：打印轴筛选（待打印队列）。 */
  printStatus: string
  codOverdue: boolean
}

/** 空筛选。 */
export function emptyFilters(): OrderFilters {
  return {
    orderNo: '',
    dateRange: [],
    company: '',
    phone: '',
    salespersonId: '',
    warehouseId: '',
    paymentMethod: '',
    status: '',
    printStatus: '',
    codOverdue: false,
  }
}

/** 待打印队列默认筛选：主状态固定 `pending_print`，打印状态可选。 */
export function defaultPrintQueueFilters(): OrderFilters {
  return { ...emptyFilters(), status: 'pending_print' }
}

/** 当天 00:00:00.000（北京时间）对应的 UTC 时间串。 */
export function dayStartIso(day: string): string {
  return new Date(`${day}T00:00:00.000${SHOP_OFFSET}`).toISOString()
}

/** 当天 23:59:59.999（北京时间）对应的 UTC 时间串。 */
export function dayEndIso(day: string): string {
  return new Date(`${day}T23:59:59.999${SHOP_OFFSET}`).toISOString()
}

function positiveInt(raw: string): number | undefined {
  if (!raw.trim()) return undefined
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

/** 筛选 → `GET /admin/orders` 查询参数（空值不下发）。 */
export function toQuery(filters: OrderFilters, page: number, pageSize = 20): AdminOrderQuery {
  const [from, to] = filters.dateRange
  const query: AdminOrderQuery = {
    order_no: filters.orderNo.trim() || undefined,
    placed_from: from ? dayStartIso(from) : undefined,
    placed_to: to ? dayEndIso(to) : undefined,
    company: filters.company.trim() || undefined,
    phone: filters.phone.trim() || undefined,
    salesperson_id: positiveInt(filters.salespersonId),
    warehouse_id: positiveInt(filters.warehouseId),
    payment_method: filters.paymentMethod || undefined,
    status: filters.status || undefined,
    print_status: filters.printStatus || undefined,
    cod_overdue: filters.codOverdue ? true : undefined,
    page,
    page_size: pageSize,
  }
  return query
}

/** URL query → 筛选与页码（返回列表时恢复现场）。 */
export function fromQuery(query: Record<string, string | string[] | null | undefined>): {
  filters: OrderFilters
  page: number
} {
  const pick = (key: string): string => {
    const value = query[key]
    if (typeof value === 'string') return value
    if (Array.isArray(value)) return value[0] ?? ''
    return ''
  }
  const from = pick('placed_from')
  const to = pick('placed_to')
  const filters: OrderFilters = {
    orderNo: pick('order_no'),
    dateRange: from && to ? [from, to] : [],
    company: pick('company'),
    phone: pick('phone'),
    salespersonId: pick('salesperson_id'),
    warehouseId: pick('warehouse_id'),
    paymentMethod: pick('payment_method'),
    status: pick('status'),
    printStatus: pick('print_status'),
    codOverdue: pick('cod_overdue') === 'true',
  }
  const page = Number(pick('page'))
  return { filters, page: Number.isInteger(page) && page > 0 ? page : 1 }
}

/** 待打印队列筛选 → URL query：保留 `tab=to_print`，避免查询/翻页/清空掉回订单列表。 */
export function toQueueRouteQuery(
  filters: OrderFilters,
  page: number,
): Record<string, string> {
  return { tab: PRINT_QUEUE_TAB, ...toRouteQuery(filters, page) }
}

/** 筛选 → URL query（与 [`fromQuery`] 互逆，分页参数单独给）。 */
export function toRouteQuery(
  filters: OrderFilters,
  page: number,
): Record<string, string> {
  const raw: Record<string, string> = {
    order_no: filters.orderNo.trim(),
    placed_from: filters.dateRange[0] ?? '',
    placed_to: filters.dateRange[1] ?? '',
    company: filters.company.trim(),
    phone: filters.phone.trim(),
    salesperson_id: filters.salespersonId.trim(),
    warehouse_id: filters.warehouseId.trim(),
    payment_method: filters.paymentMethod,
    status: filters.status,
    print_status: filters.printStatus,
    cod_overdue: filters.codOverdue ? 'true' : '',
    page: String(page),
  }
  return Object.fromEntries(Object.entries(raw).filter(([, value]) => value !== ''))
}
