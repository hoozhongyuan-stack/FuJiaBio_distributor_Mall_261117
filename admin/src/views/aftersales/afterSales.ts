/**
 * 售后与退款页的视图逻辑（可单测，不依赖 DOM）：
 * 状态文案、空态/无权限文案、409 顶层状态解析与动作可见性。
 */

import { REFUND_AND_CLOSE_ACTION } from '@/api/m4'
import type { AfterSale, Refund } from '@/api/m4'
import { actionEnabled, describeActionError, labelOf, money } from '@/views/m4/common'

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

/**
 * 售后单状态动作闭集（与后端 `after_sale_allowed_actions` 同口径）。
 *
 * 售后单响应**不带** `allowed_actions`（只有 409 平铺），因此页面按状态闭集渲染；
 * 行上若带该字段则一律以行为准，最终判定仍在后端。
 */
export const AFTER_SALE_STATUS_ACTIONS: Record<string, string[]> = {
  pending_review: ['withdraw_after_sale', 'review_after_sale'],
  approved: ['initiate_refund'],
  awaiting_goods: ['receive_goods'],
  refund_pending: ['initiate_refund'],
  refunding: ['query_refund', 'confirm_refund'],
}

/** 售后单动作是否可点：行带 `allowed_actions` 时以行为准，否则按状态闭集 + 授权项。 */
export function afterSaleActionEnabled(
  row: Pick<AfterSale, 'status'> & { allowed_actions?: string[] },
  action: string,
  hasPermission: boolean,
): boolean {
  const allowed = Array.isArray(row.allowed_actions)
    ? row.allowed_actions
    : (AFTER_SALE_STATUS_ACTIONS[row.status] ?? [])
  return actionEnabled(allowed, action, hasPermission)
}

/** 退款渠道文案（契约闭集 wechat / offline）。 */
export const REFUND_CHANNEL_LABELS: Record<string, string> = {
  wechat: '在线（微信）',
  offline: '线下',
}

export function refundChannelLabel(channel: string | null | undefined): string {
  return labelOf(REFUND_CHANNEL_LABELS, channel)
}

/**
 * 「退款并关单」入口是否渲染。
 *
 * M4-09 复评 P1-1：未出库订单发生任何退款后，出库与取消都被拒（409），顶层
 * `allowed_actions=['refund-and-close']`，此时必须给出本入口；
 * 上下文显式给出却不含该动作时不渲染，避免把用户引到无效动作；
 * 尚无上下文（`null`）时按授权项渲染，最终判定仍在后端。
 */
export function refundAndCloseEntryEnabled(
  contextActions: string[] | null | undefined,
  hasPermission: boolean,
): boolean {
  if (!hasPermission) return false
  if (!contextActions) return true
  return contextActions.includes(REFUND_AND_CLOSE_ACTION)
}

/**
 * 409 顶层动作集 → 「退款并关单」上下文。
 *
 * 订单维度动作（`refund-and-close` 本身）的 409 一律以顶层动作为准；
 * 其余动作的 409 只在顶层含 `refund-and-close` 时更新上下文（返回非 `null`），
 * 避免拿售后动作集误判订单动作；无上下文返回 `null`。
 */
export function refundAndCloseContext(
  allowedActions: string[],
  orderDimension: boolean,
): string[] | null {
  if (orderDimension || allowedActions.includes(REFUND_AND_CLOSE_ACTION)) {
    return [...allowedActions]
  }
  return null
}

/** 上下文指向「退款并关单」时的提示文案。 */
export function refundAndCloseHintText(): string {
  return '该订单未出库且已发生退款：出库与取消都会被拒绝，请用「退款并关单」补退剩余金额并整单关闭。'
}
