/**
 * 纸质回单核对页的视图逻辑（可单测，不依赖 DOM）：
 * 空态文案、409 顶层状态解析、金额格式、缺联清单展示与成本可见性双条件。
 */

import { ApiError } from '@/api/http'
import type { PaperReceiptSummary } from '@/api/types'
import { formatCent } from '@/utils/money'
import { copyKindLabel } from '@/utils/status'

export interface ReceiptActionFailure {
  kind: 'conflict' | 'forbidden' | 'unauthenticated' | 'error'
  message: string
  currentStatus?: string
  allowedActions: string[]
  refresh: boolean
}

export function paperReceiptEmptyText(): string {
  return '暂无待交回单'
}

export function paperReceiptForbiddenText(): string {
  return '无回单核对权限'
}

export function formatReceiptAmount(cent: number): string {
  return formatCent(cent)
}

/** 缺联清单展示（联次 + 页码）；与欠款分列，不合并成「异常」。 */
export function missingPagesText(
  missing: PaperReceiptSummary['missing'],
): string {
  if (!missing || missing.length === 0) return '—'
  return missing
    .map((item) => `${copyKindLabel(item.copy_kind)}第 ${item.page_no} 页`)
    .join('、')
}

/** 两联实收进度文案。 */
export function receiptProgressText(summary: PaperReceiptSummary): string {
  return `财务联 ${summary.finance_received_pages}/${summary.expected_pages} · 回单联 ${summary.returned_received_pages}/${summary.expected_pages}`
}

export function describeReceiptError(error: unknown): ReceiptActionFailure {
  if (error instanceof ApiError) {
    if (error.status === 409) {
      return {
        kind: 'conflict',
        message: `状态已变为「${error.currentStatus ?? '未知'}」`,
        currentStatus: error.currentStatus,
        allowedActions: [...error.allowedActions],
        refresh: true,
      }
    }
    if (error.status === 403) {
      return {
        kind: 'forbidden',
        message: paperReceiptForbiddenText(),
        allowedActions: [],
        refresh: false,
      }
    }
    if (error.status === 401) {
      return {
        kind: 'unauthenticated',
        message: '登录已失效，请重新登录',
        allowedActions: [],
        refresh: false,
      }
    }
    return {
      kind: 'error',
      message: `${error.message}（${error.code}）`,
      allowedActions: [],
      refresh: false,
    }
  }
  return {
    kind: 'error',
    message: '请求失败，请稍后重试',
    allowedActions: [],
    refresh: false,
  }
}
