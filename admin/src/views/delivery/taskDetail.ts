/**
 * 配送任务详情页的视图逻辑（可单测）：409 顶层状态解析、强制转单标记与缺联文案。
 */

import { ApiError } from '@/api/http'
import { describeConflict } from '@/utils/errors'
import { copyKindLabel } from '@/utils/status'

export interface TaskDetailErrorInfo {
  kind: 'conflict' | 'forbidden' | 'error'
  message: string
  currentStatus?: string
  allowedActions: string[]
  refresh: boolean
}

export function describeTaskDetailError(error: unknown): TaskDetailErrorInfo {
  const conflict = describeConflict(error)
  if (conflict) {
    return {
      kind: 'conflict',
      message: conflict.message,
      currentStatus: conflict.currentStatus,
      allowedActions: conflict.allowedActions,
      refresh: true,
    }
  }
  if (error instanceof ApiError) {
    if (error.status === 403) {
      return {
        kind: 'forbidden',
        message: '无配送管理权限',
        allowedActions: [],
        refresh: false,
      }
    }
    if (error.status === 422) {
      const reason = error.details[0]?.reason ?? error.message
      return {
        kind: 'error',
        message: `${reason}（${error.code}）`,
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

/** 强制转单是否可用：只认后端下发的 `can_force_transfer`，前端不按状态推断。 */
export function canForceTransfer(
  detail: { can_force_transfer?: boolean } | null | undefined,
): boolean {
  return detail?.can_force_transfer === true
}

export function missingPagesLabel(
  missing: { copy_kind: string; page_no: number }[] | null | undefined,
): string {
  if (!missing || missing.length === 0) return '—'
  return missing
    .map((item) => `${copyKindLabel(item.copy_kind)}第 ${item.page_no} 页`)
    .join('、')
}
