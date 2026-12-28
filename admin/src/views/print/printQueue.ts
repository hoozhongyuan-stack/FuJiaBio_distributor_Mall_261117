/**
 * 待打印队列的视图逻辑（可单测，不依赖 DOM）：
 * 空态文案、409 顶层状态解析、金额格式与成本可见性双条件。
 */

import { ApiError } from '@/api/http'
import type { OrderSummary, PrintJobBatchResult } from '@/api/types'
import { formatCent } from '@/utils/money'

/** 动作失败的结构化结果：409 只按顶层 `current_status`/`allowed_actions` 刷新。 */
export interface QueueActionFailure {
  kind: 'conflict' | 'forbidden' | 'unauthenticated' | 'error'
  message: string
  currentStatus?: string
  allowedActions: string[]
  refresh: boolean
}

export function printQueueEmptyText(): string {
  return '当前条件下没有待打印订单'
}

export function printQueueForbiddenText(): string {
  return '无订单查看权限'
}

export function formatQueueAmount(cent: number): string {
  return formatCent(cent)
}

export function describePrintQueueError(error: unknown): QueueActionFailure {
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
        message: printQueueForbiddenText(),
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

/** 批量打印结果计数（已生成 / 跳过 / 失败）。 */
export function summarizeBatchResult(result: PrintJobBatchResult): {
  created: number
  skipped: number
  failed: number
} {
  let created = 0
  let skipped = 0
  let failed = 0
  for (const item of result.results) {
    if (item.error) failed += 1
    else if (item.skipped) skipped += 1
    else if (item.job_id !== null) created += 1
  }
  return { created, skipped, failed }
}

/** 列表行打印状态展示值（无送货单为未生成）。 */
export function orderPrintStatusText(order: OrderSummary): string {
  if (!order.print_status) return '未生成'
  const labels: Record<string, string> = {
    pending: '未打印',
    printed: '已打印',
    failed: '失败',
    void: '已作废',
  }
  return labels[order.print_status] ?? order.print_status
}
