/**
 * 409 冲突的统一解析：只读响应体**顶层** `current_status` 与 `allowed_actions`，
 * 页面据此提示并刷新，不整页报错（AGENTS.md 前端约定）。
 */

import { ApiError } from '@/api/http'

export interface ConflictInfo {
  currentStatus?: string
  allowedActions: string[]
  message: string
}

export function describeConflict(error: unknown): ConflictInfo | null {
  if (!(error instanceof ApiError) || error.status !== 409) return null
  const allowedActions = [...error.allowedActions]
  const suffix = allowedActions.length > 0 ? `，可执行：${allowedActions.join('、')}` : ''
  return {
    currentStatus: error.currentStatus,
    allowedActions,
    message: `状态已变为「${error.currentStatus ?? '未知'}」${suffix}`,
  }
}
