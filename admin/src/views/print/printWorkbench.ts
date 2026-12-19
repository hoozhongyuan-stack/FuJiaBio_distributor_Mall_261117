/**
 * 打印工作台的视图逻辑（可单测）：空态文案、确认出纸前置条件与 409 顶层状态解析。
 */

import { ApiError } from '@/api/http'
import { describeConflict } from '@/utils/errors'

export function workbenchEmptyText(): string {
  return '选择订单开始打印'
}

/** 仅「待核实出纸 + 已勾选核对 + 未提交中」才允许确认出纸。 */
export function canConfirmPrint(
  status: string | undefined,
  confirmed: boolean,
  confirming: boolean,
): boolean {
  return status === 'pending' && confirmed && !confirming
}

export interface WorkbenchErrorInfo {
  kind: 'conflict' | 'forbidden' | 'error'
  message: string
  currentStatus?: string
  allowedActions: string[]
  refresh: boolean
}

export function describeWorkbenchError(error: unknown): WorkbenchErrorInfo {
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
        message: '无打印权限',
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
