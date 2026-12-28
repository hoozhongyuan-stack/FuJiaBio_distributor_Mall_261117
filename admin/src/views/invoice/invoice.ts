/**
 * 发票页的视图逻辑（可单测，不依赖 DOM）：
 * 申请/发票状态文案、空态与无权限文案、动作可见性与红冲净额。
 */

import type { Invoice, InvoiceApplication } from '@/api/m4'
import { actionEnabled, describeActionError, labelOf } from '@/views/m4/common'

export const APPLICATION_STATUS_LABELS: Record<string, string> = {
  submitted: '待受理',
  accepted: '已受理',
  rejected: '已退回',
  issued: '已开票',
}

export const INVOICE_STATUS_LABELS: Record<string, string> = {
  issued: '已开票',
  partially_red_flushed: '部分红冲',
  fully_red_flushed: '已红冲',
}

export function applicationEmptyText(): string {
  return '暂无开票申请'
}

export function invoiceEmptyText(): string {
  return '暂无发票'
}

export function invoiceForbiddenText(): string {
  return '无发票管理权限'
}

export function applicationStatusLabel(status: string | null | undefined): string {
  return labelOf(APPLICATION_STATUS_LABELS, status)
}

export function invoiceStatusLabel(status: string | null | undefined): string {
  return labelOf(INVOICE_STATUS_LABELS, status)
}

export function describeInvoiceError(error: unknown) {
  return describeActionError(error, invoiceForbiddenText())
}

/** 受理/退回：`submitted` 且持 `invoice.manage`。 */
export function canReviewApplication(row: InvoiceApplication, hasPermission: boolean): boolean {
  return hasPermission && row.status === 'submitted'
}

/** 登记开票：`accepted` 且持 `invoice.manage`。 */
export function canIssueApplication(row: InvoiceApplication, hasPermission: boolean): boolean {
  return hasPermission && row.status === 'accepted'
}

/** 红冲：后端 `allowed_actions` 含 `red_flush` 且持 `invoice.manage`。 */
export function canRedFlush(row: Invoice, hasPermission: boolean): boolean {
  const allowed = row.status === 'issued' || row.status === 'partially_red_flushed'
  return actionEnabled(allowed ? ['red_flush'] : [], 'red_flush', hasPermission)
}

/** 发票净额（整数分，不做浮点）：原票金额 − 已红冲。 */
export function invoiceNetCent(row: Invoice): number {
  return row.amount_cent - row.red_flushed_cent
}

/** 剩余可红冲金额（整数分）。 */
export function redFlushableCent(row: Invoice): number {
  return Math.max(0, invoiceNetCent(row))
}

/** 发票类型文案（契约闭集 normal / special）。 */
export const INVOICE_TYPE_LABELS: Record<string, string> = {
  normal: '普票',
  special: '专票',
}

export function invoiceTypeLabel(type: string | null | undefined): string {
  return labelOf(INVOICE_TYPE_LABELS, type)
}
