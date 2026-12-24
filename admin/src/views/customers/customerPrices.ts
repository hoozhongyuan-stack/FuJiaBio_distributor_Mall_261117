/**
 * 一客一价页签纯逻辑：来源文案、批量改价表单校验与 payload 拼装。
 *
 * 金额口径：展示走 `utils/money.ts`（分 → 元），输入走 `yuanToFen`（元 → 分）；
 * 折扣折数复用客户模块的 `parseDiscountBps`（9.5 折 = 950）。
 */

import type { BulkPriceMode, BulkPriceRequest, CustomerPriceSource } from '@/api/types'
import { formatCent, yuanToFen } from '@/utils/money'

import { parseDiscountBps } from './customers'
import type { FieldIssue } from './customers'

/** 当前生效价来源文案：专属价单独标注，其余统一回落为「等级价/折扣」。 */
export function customerPriceSourceText(source: CustomerPriceSource | string | null | undefined): string {
  if (source === 'customer') return '专属价'
  if (!source) return '—'
  return '等级价/折扣'
}

export function customerPriceSourceTagType(
  source: CustomerPriceSource | string | null | undefined,
): 'success' | 'info' | 'warning' {
  if (source === 'customer') return 'warning'
  if (source === 'base') return 'info'
  return 'success'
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

export interface BulkPriceFormState {
  mode: BulkPriceMode
  value: string
  includeExisting: boolean
}

export const BULK_PRICE_MODE_OPTIONS: { value: BulkPriceMode; label: string; hint: string }[] = [
  { value: 'discount', label: '按等级价打折', hint: '填写折数，例如 9.5 表示 9.5 折' },
  { value: 'decrease', label: '按等级价减额', hint: '填写减多少元（最多两位小数）' },
  { value: 'fixed', label: '指定专属价', hint: '填写固定单价（元，最多两位小数）' },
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
