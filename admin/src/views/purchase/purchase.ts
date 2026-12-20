/**
 * 采购与供应商页的视图逻辑（可单测，不依赖 DOM）：
 * 单据状态文案、空态/无权限文案、动作可见性与成本字段双条件。
 *
 * 动作判定一律只吃「状态 + 授权项」，页面从行数据里取状态后调用，
 * 避免把不同单据的行结构耦合进判定函数。
 */

import { actionEnabled, describeActionError, labelOf } from '@/views/m4/common'

export const PURCHASE_ORDER_STATUS_LABELS: Record<string, string> = {
  draft: '草稿',
  submitted: '已提交',
  partially_received: '部分入库',
  completed: '已入库完',
  closed: '已关闭',
  cancelled: '已取消',
}

export const DOC_STATUS_LABELS: Record<string, string> = {
  draft: '草稿',
  confirmed: '已确认',
}

export const SUPPLIER_STATUS_LABELS: Record<string, string> = {
  active: '启用',
  disabled: '停用',
}

export const PAYMENT_KIND_LABELS: Record<string, string> = {
  payment: '付款',
  supplier_refund: '收回退款',
}

export function purchaseEmptyText(tab: string): string {
  const names: Record<string, string> = {
    suppliers: '暂无供应商',
    orders: '暂无采购单',
    receipts: '暂无入库单',
    returns: '暂无退货单',
    payments: '暂无付款/收回退款单',
    settlements: '暂无供应商对账单',
  }
  return names[tab] ?? '暂无数据'
}

export function purchaseForbiddenText(): string {
  return '无采购查看权限'
}

export function describePurchaseError(error: unknown) {
  return describeActionError(error, purchaseForbiddenText())
}

export function purchaseOrderStatusLabel(status: string | null | undefined): string {
  return labelOf(PURCHASE_ORDER_STATUS_LABELS, status)
}

export function docStatusLabel(status: string | null | undefined): string {
  return labelOf(DOC_STATUS_LABELS, status)
}

export function supplierStatusLabel(status: string | null | undefined): string {
  return labelOf(SUPPLIER_STATUS_LABELS, status)
}

export function paymentKindLabel(kind: string | null | undefined): string {
  return labelOf(PAYMENT_KIND_LABELS, kind)
}

/** 采购单可提交：草稿 + `purchase.manage`。 */
export function canSubmitOrder(status: string, hasPermission: boolean): boolean {
  return hasPermission && status === 'draft'
}

/** 入库单可确认：草稿 + `purchase.manage`。 */
export function canConfirmReceipt(status: string, hasPermission: boolean): boolean {
  return hasPermission && status === 'draft'
}

/** 退货单可确认：草稿 + `purchase.manage`。 */
export function canConfirmReturn(status: string, hasPermission: boolean): boolean {
  return hasPermission && status === 'draft'
}

/** 付款/收回退款可确认：草稿 + `purchase.pay`（独立授权）。 */
export function canConfirmPayment(status: string, hasPermission: boolean): boolean {
  return hasPermission && status === 'draft'
}

/** 对账单动作：后端 `allowed_actions` + `finance.reconcile` 双判定。 */
export function settlementActionEnabled(
  allowedActions: string[] | undefined,
  action: 'confirm_settlement' | 'void_settlement',
  hasPermission: boolean,
): boolean {
  return actionEnabled(allowedActions, action, hasPermission)
}

/**
 * 退货成本/价差列是否渲染：会话 `can_view_cost` 且持 `cost.view`，
 * 且后端确实返回了非空成本字段（后端按同口径裁剪为 `null`）。
 */
export function returnCostVisible(
  hasCostField: boolean,
  canViewCostFlag: boolean | undefined,
  hasCostPermission: boolean,
): boolean {
  return canViewCostFlag === true && hasCostPermission && hasCostField
}

// 行取值工具与其它 M4 页面共用，这里转出以便页面与用例统一从本模块引入。
export { rowActions, rowCent, rowNumber, rowStatus, rowText } from '@/views/m4/common'
