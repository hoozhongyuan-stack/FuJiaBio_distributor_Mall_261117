/**
 * 一客一价页签纯逻辑：来源文案、客户端筛选分页、批量改价表单校验与 payload 拼装。
 *
 * 金额口径：展示走 `utils/money.ts`（分 → 元），输入走 `yuanToFen`（元 → 分）；
 * 折扣折数复用客户模块的 `parseDiscountBps`（9.5 折 = 950）。
 */

import type {
  BulkPriceMode,
  BulkPriceRequest,
  CustomerEffectivePrice,
  CustomerPriceSource,
} from '@/api/types'
import { formatCent, yuanToFen } from '@/utils/money'

import { parseDiscountBps } from './customers'
import type { FieldIssue } from './customers'

/** 当前生效价来源文案：专属价单独标注，其余统一回落为「等级价/折扣」。 */
export function customerPriceSourceText(source: CustomerPriceSource | string | null | undefined): string {
  if (source === 'customer') return '专属价'
  if (!source) return '—'
  return '等级价/折扣'
}

/** 来源标签语义色收敛为两种：专属价 primary（信息蓝），其余 info（中性）。 */
export function customerPriceSourceTagType(
  source: CustomerPriceSource | string | null | undefined,
): 'primary' | 'info' {
  return source === 'customer' ? 'primary' : 'info'
}

export function couponAllowedText(allowed: boolean): string {
  return allowed ? '可用券' : '禁券'
}

/** 整数分 → 表单输入值（元，不带千分位与多余尾零；统一经 `utils/money.ts`）。 */
export function centToYuanInput(cent: number): string {
  const text = formatCent(cent).replace(/,/g, '')
  if (!text.includes('.')) return text
  return text.replace(/0+$/, '').replace(/\.$/, '')
}

// ---------------------------------------------------------------- 客户端筛选 / 分页

export type PriceSourceFilter = 'all' | 'customer' | 'level'
export type PriceStateFilter = 'all' | 'set' | 'unset'

export interface CustomerPriceFilterState {
  keyword: string
  source: PriceSourceFilter
  unit: string
  status: PriceStateFilter
}

export const PRICE_SOURCE_FILTER_OPTIONS: { value: PriceSourceFilter; label: string }[] = [
  { value: 'all', label: '全部来源' },
  { value: 'customer', label: '专属价' },
  { value: 'level', label: '等级价/折扣' },
]

export const PRICE_STATE_FILTER_OPTIONS: { value: PriceStateFilter; label: string }[] = [
  { value: 'all', label: '全部状态' },
  { value: 'set', label: '已设专属价' },
  { value: 'unset', label: '未设专属价' },
]

export function emptyPriceFilters(): CustomerPriceFilterState {
  return { keyword: '', source: 'all', unit: '', status: 'all' }
}

export function hasActivePriceFilters(state: CustomerPriceFilterState): boolean {
  return (
    state.keyword.trim() !== '' ||
    state.source !== 'all' ||
    state.unit !== '' ||
    state.status !== 'all'
  )
}

export function customerPriceUnits(items: readonly CustomerEffectivePrice[]): string[] {
  return [...new Set(items.map((item) => item.unit_name))].sort((a, b) => a.localeCompare(b, 'zh'))
}

/** 前端过滤：关键字（规格编码/单位）、来源分类、单位、价格状态。 */
export function filterCustomerPrices(
  items: readonly CustomerEffectivePrice[],
  filters: CustomerPriceFilterState,
  customerPriceIds: ReadonlySet<number>,
): CustomerEffectivePrice[] {
  const keyword = filters.keyword.trim().toLowerCase()
  return items.filter((item) => {
    const hasExclusive = item.has_customer_price || customerPriceIds.has(item.sku_unit_id)
    if (keyword && !`${item.sku_code} ${item.unit_name}`.toLowerCase().includes(keyword)) {
      return false
    }
    if (filters.source === 'customer' && item.price_source !== 'customer') return false
    if (filters.source === 'level' && item.price_source === 'customer') return false
    if (filters.unit && item.unit_name !== filters.unit) return false
    if (filters.status === 'set' && !hasExclusive) return false
    if (filters.status === 'unset' && hasExclusive) return false
    return true
  })
}

/** 客户端分页：返回当前页行与总页数（页码越界时自动收敛到最后一页）。 */
export function paginatePriceRows<T>(
  rows: readonly T[],
  page: number,
  pageSize: number,
): { rows: T[]; page: number; pageCount: number; total: number } {
  const total = rows.length
  const pageCount = Math.max(1, Math.ceil(total / pageSize))
  const safePage = Math.min(Math.max(1, page), pageCount)
  const start = (safePage - 1) * pageSize
  return {
    rows: rows.slice(start, start + pageSize),
    page: safePage,
    pageCount,
    total,
  }
}

// ---------------------------------------------------------------- 批量改价表单

export interface BulkPriceFormState {
  mode: BulkPriceMode
  value: string
  includeExisting: boolean
}

export const BULK_PRICE_MODE_OPTIONS: { value: BulkPriceMode; label: string; hint: string }[] = [
  { value: 'discount', label: '按等级价打折', hint: '填写折数，如 9.5' },
  { value: 'decrease', label: '按等级价减额', hint: '填写减额（元），如 3' },
  { value: 'fixed', label: '指定专属价', hint: '填写单价（元），如 42.5' },
]

export function bulkPriceModeHint(mode: BulkPriceMode): string {
  return BULK_PRICE_MODE_OPTIONS.find((item) => item.value === mode)?.hint ?? ''
}

/** 批量改价表单校验；合法返回空数组。 */
export function bulkPriceFormIssues(form: BulkPriceFormState): FieldIssue[] {
  const raw = form.value.trim()
  if (!raw) return [{ field: 'value', reason: '请填写批量改价数值' }]

  if (form.mode === 'discount') {
    if (parseDiscountBps(raw) === null) {
      return [{ field: 'value', reason: '折扣须大于 0 且不超过 10，最多两位小数' }]
    }
    return []
  }

  try {
    const cent = yuanToFen(raw)
    if (cent <= 0) {
      return [{ field: 'value', reason: '金额必须大于 0 元' }]
    }
  } catch {
    return [{ field: 'value', reason: '请输入合法金额（元，最多两位小数）' }]
  }
  return []
}

/** 表单 → 后端 BulkPriceRequest；调用前应先通过 `bulkPriceFormIssues`。 */
export function bulkPriceRequest(form: BulkPriceFormState): BulkPriceRequest {
  const raw = form.value.trim()
  const value = form.mode === 'discount' ? (parseDiscountBps(raw) ?? 0) : yuanToFen(raw)
  return {
    mode: form.mode,
    value,
    include_existing: form.includeExisting,
  }
}
