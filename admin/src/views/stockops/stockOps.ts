/**
 * 库存作业页的视图逻辑（可单测，不依赖 DOM）：
 * 盘点/工单/调拨/出库状态文案、空态与无权限文案、动作可见性。
 */

import { actionEnabled, describeActionError, labelOf } from '@/views/m4/common'

export const COUNT_STATUS_LABELS: Record<string, string> = {
  draft: '草稿',
  counting: '盘点中',
  pending_disposition: '待处置',
  confirmed: '已确认',
}

export const TICKET_STATUS_LABELS: Record<string, string> = {
  open: '待联系',
  contacting: '联系中',
  resolved_reduce: '已减量',
  resolved_cancel: '已取消订单',
  resolved_transfer: '已换仓',
  closed: '已归档',
}

export const TRANSFER_STATUS_LABELS: Record<string, string> = {
  draft: '草稿',
  in_transit: '在途',
  partially_received: '部分接收',
  received: '已接收',
  closed: '已关闭',
}

export const OUTBOUND_STATUS_LABELS: Record<string, string> = {
  draft: '草稿',
  confirmed: '已确认',
}

export const OUTBOUND_KIND_LABELS: Record<string, string> = {
  loss: '报损',
  other: '其他出库',
}

export const DISPOSITION_LABELS: Record<string, string> = {
  none: '无需处置',
  transfer: '换仓',
  shortage_ticket: '缺货工单',
}

export function stockOpsEmptyText(tab: string): string {
  const names: Record<string, string> = {
    counts: '暂无盘点单',
    tickets: '暂无缺货工单',
    transfers: '暂无调拨单',
    outbounds: '暂无报损/其他出库单',
    'in-transit': '暂无在途',
    loss: '暂无损耗指标',
  }
  return names[tab] ?? '暂无数据'
}

export function stockOpsForbiddenText(): string {
  return '无库存作业权限'
}

export function describeStockOpsError(error: unknown) {
  return describeActionError(error, stockOpsForbiddenText())
}

export function countStatusLabel(status: string | null | undefined): string {
  return labelOf(COUNT_STATUS_LABELS, status)
}

export function ticketStatusLabel(status: string | null | undefined): string {
  return labelOf(TICKET_STATUS_LABELS, status)
}

export function transferStatusLabel(status: string | null | undefined): string {
  return labelOf(TRANSFER_STATUS_LABELS, status)
}

export function outboundStatusLabel(status: string | null | undefined): string {
  return labelOf(OUTBOUND_STATUS_LABELS, status)
}

export function outboundKindLabel(kind: string | null | undefined): string {
  return labelOf(OUTBOUND_KIND_LABELS, kind)
}

export function dispositionLabel(disposition: string | null | undefined): string {
  return labelOf(DISPOSITION_LABELS, disposition)
}

/** 单据动作：后端 `allowed_actions` + `stock.operate` 双判定。 */
export function stockActionEnabled(
  allowedActions: string[] | undefined,
  action: string,
  hasPermission: boolean,
): boolean {
  return actionEnabled(allowedActions, action, hasPermission)
}

/** 盘点范围文案（契约闭集 all / category / sku）。 */
export const COUNT_SCOPE_LABELS: Record<string, string> = {
  all: '全仓',
  category: '按分类',
  sku: '按规格',
}

export function countScopeLabel(scope: string | null | undefined): string {
  return labelOf(COUNT_SCOPE_LABELS, scope)
}

/** 缺货工单处置结论文案（契约闭集 reduce / cancel / transfer）。 */
export const TICKET_RESOLUTION_LABELS: Record<string, string> = {
  reduce: '减量',
  cancel: '取消订单',
  transfer: '换仓补货',
}

export function ticketResolutionLabel(resolution: string | null | undefined): string {
  return labelOf(TICKET_RESOLUTION_LABELS, resolution)
}

/** 调拨差异核销方式文案（契约闭集 loss / return）。 */
export const VARIANCE_KIND_LABELS: Record<string, string> = {
  loss: '报损',
  return: '退回原仓',
}

export function varianceKindLabel(kind: string | null | undefined): string {
  return labelOf(VARIANCE_KIND_LABELS, kind)
}

/** 在途行文案：超期单独标记，不与数量合并。 */
export function inTransitText(row: Record<string, unknown>): string {
  const qty = typeof row.in_transit_base === 'number' ? row.in_transit_base : 0
  const days = typeof row.days_in_transit === 'number' ? row.days_in_transit : 0
  const overdue = row.overdue === true
  return `${qty}（${days} 天${overdue ? '，已超期' : ''}）`
}
