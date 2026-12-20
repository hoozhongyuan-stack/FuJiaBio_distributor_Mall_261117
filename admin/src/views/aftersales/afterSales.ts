/**
 * 售后与退款页的视图逻辑（可单测，不依赖 DOM）：
 * 状态文案、空态/无权限文案、409 顶层状态解析与动作可见性。
 */

import type { AfterSale, Refund } from '@/api/m4'
import { describeActionError, labelOf, money } from '@/views/m4/common'

export const AFTER_SALE_STATUS_LABELS: Record<string, string> = {
  pending_review: '待审核',
  approved: '审核通过',
  awaiting_goods: '待收货',
  refund_pending: '待退款',
  refunding: '退款中',
  refunded: '已退款',
  closed: '已归档',
  rejected: '已驳回',
  cancelled: '已撤回',
}

export const AFTER_SALE_KIND_LABELS: Record<string, string> = {
  refund_only: '仅退款',
  return_refund: '退货退款',
}

export const REFUND_STATUS_LABELS: Record<string, string> = {
  pending: '待渠道受理',
  processing: '渠道处理中',
  succeeded: '退款成功',
  unknown: '结果未知',
  failed: '退款失败',
}

export function afterSaleEmptyText(): string {
  return '暂无售后单'
}

export function afterSaleForbiddenText(): string {
  return '无售后查看权限'
}

export function refundEmptyText(): string {
  return '暂无退款单'
}

export function refundForbiddenText(): string {
  return '无退款执行权限'
}

export function afterSaleStatusLabel(status: string | null | undefined): string {
  return labelOf(AFTER_SALE_STATUS_LABELS, status)
}

export function afterSaleKindLabel(kind: string | null | undefined): string {
  return labelOf(AFTER_SALE_KIND_LABELS, kind)
}

export function refundStatusLabel(status: string | null | undefined): string {
  return labelOf(REFUND_STATUS_LABELS, status)
}

export function describeAfterSaleError(error: unknown) {
  return describeActionError(error, afterSaleForbiddenText())
}

export function describeRefundError(error: unknown) {
  return describeActionError(error, refundForbiddenText())
}

/** 售后单是否可审核（待审核 + 持 `after_sale.manage`；真正判定仍在后端）。 */
export function canReviewAfterSale(row: AfterSale, hasPermission: boolean): boolean {
  return hasPermission && row.status === 'pending_review'
}

/** 退款单动作是否可点：`allowed_actions` 由状态推导，这里只做授权项 + 状态双判定。 */
export function refundActionEnabled(
  row: Refund,
  action: 'query_refund' | 'confirm_refund' | 'retry_refund',
  hasPermission: boolean,
): boolean {
  const allowed =
    action === 'query_refund'
      ? ['pending', 'processing', 'unknown'].includes(row.status)
      : action === 'confirm_refund'
        ? ['pending', 'processing'].includes(row.status) && row.channel === 'offline'
        : row.status === 'failed'
  return hasPermission && allowed
}

/** 明细行金额（退款额）展示。 */
export function refundAmountText(row: Refund): string {
  return money(row.amount_cent)
}

/** 售后单合计退款额（明细求和，整数分，不做浮点）。 */
export function afterSaleTotalRefundCent(row: AfterSale): number {
  return row.items.reduce((sum, item) => sum + item.refund_cent, 0)
}
