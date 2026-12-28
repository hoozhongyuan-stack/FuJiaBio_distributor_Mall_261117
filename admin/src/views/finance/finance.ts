/**
 * B5 财务只读三页的视图逻辑（可单测，不依赖 DOM）：
 * 销售收款流水（S12）、回收记录（S12）、差异核对登记（S11）。
 * 三页均只读：列表 + 详情抽屉，无任何写按钮；金额一律走 utils/money.ts。
 */

import type {
  RecoveryRecordRow,
  SalesReceiptRow,
  VarianceRegisterRow,
} from '@/api/types'
import { formatCent } from '@/utils/money'

export const RECEIPT_KIND_LABELS: Record<SalesReceiptRow['kind'], string> = {
  payment: '收款',
  remitted: '上缴',
  refund_offset: '退款冲抵',
}

export const RECEIPT_METHOD_LABELS: Record<SalesReceiptRow['method'], string> = {
  online: '在线',
  cod: '货到付款',
  refund: '退款',
}

export const VARIANCE_KIND_LABELS: Record<VarianceRegisterRow['kind'], string> = {
  loss: '损耗',
  return: '退货',
}

export function receiptKindLabel(kind: SalesReceiptRow['kind'] | null | undefined): string {
  return kind ? RECEIPT_KIND_LABELS[kind] : '—'
}

export function receiptMethodLabel(method: SalesReceiptRow['method'] | null | undefined): string {
  return method ? RECEIPT_METHOD_LABELS[method] : '—'
}

export function varianceKindLabel(kind: VarianceRegisterRow['kind'] | null | undefined): string {
  return kind ? VARIANCE_KIND_LABELS[kind] : '—'
}

/**
 * 差异金额（元）可能为 null（成本双条件缺一）；缺展示「—」。
 * 契约为成本金额字符串（元，后端 numeric 8 位小数）；分口径换算走字符串拆分，
 * 不做 `Number(amount) * 100` 浮点乘法，统一截断到分。
 */
export function varianceAmountText(row: VarianceRegisterRow): string {
  if (row.amount === null || row.amount === undefined) return '—'
  const cent = yuanStringToCent(row.amount)
  if (cent === null) return String(row.amount)
  return formatCent(cent)
}

/**
 * 元字符串 → 整数分（字符串拆分，不走浮点乘法）。
 * 仅支持带最多两位小数的元金额；超出两位的小数截断到分（不四舍五入）。
 * 非法输入返回 null（由调用方回退原样展示）。
 */
export function yuanStringToCent(text: string): number | null {
  const trimmed = text.trim()
  if (!/^-?\d+(\.\d+)?$/.test(trimmed)) return null
  const negative = trimmed.startsWith('-')
  const body = negative ? trimmed.slice(1) : trimmed
  const [yuan, fraction = ''] = body.split('.')
  const fen = Number(fraction.padEnd(2, '0').slice(0, 2) || '0')
  const value = Number(yuan) * 100 + fen
  if (!Number.isFinite(value)) return null
  return negative ? -value : value
}

export function recoveryAmountText(row: RecoveryRecordRow): string {
  return formatCent(row.amount_cent)
}

export function receiptAmountText(row: SalesReceiptRow): string {
  return formatCent(row.amount_cent)
}

export function salesReceiptsForbiddenText(): string {
  return '无销售收款查看权限（需要 finance.reconcile）'
}

export function recoveryRecordsForbiddenText(): string {
  return '无回收记录查看权限（需要 finance.reconcile）'
}

export function varianceRegisterForbiddenText(): string {
  return '无差异核对登记查看权限（需要 finance.reconcile）'
}

export function salesReceiptsEmptyText(): string {
  return '暂无销售收款流水'
}

export function recoveryRecordsEmptyText(): string {
  return '暂无回收记录'
}

export function varianceRegisterEmptyText(): string {
  return '暂无差异核对登记'
}
