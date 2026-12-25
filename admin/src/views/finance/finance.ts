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

/** 差异金额（元）可能为 null（成本双条件缺一）；缺展示「—」。 */
export function varianceAmountText(row: VarianceRegisterRow): string {
  if (row.amount === null || row.amount === undefined) return '—'
  // 契约为成本金额字符串（元，8 位小数）；展示按分口径换算走格式化
  const asCent = Number(row.amount) * 100
  if (!Number.isFinite(asCent)) return String(row.amount)
  return formatCent(Math.round(asCent))
}

export function recoveryAmountText(row: RecoveryRecordRow): string {
  return formatCent(row.amount_cent)
}

export function receiptAmountText(row: SalesReceiptRow): string {
  return formatCent(row.amount_cent)
}

export function salesReceiptsForbiddenText(): string {
  return '无销售收款查看权限（需要 finance.receipt.view）'
}

export function recoveryRecordsForbiddenText(): string {
  return '无回收记录查看权限（需要 finance.recovery.view）'
}

export function varianceRegisterForbiddenText(): string {
  return '无差异核对登记查看权限（需要 finance.variance.view）'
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
