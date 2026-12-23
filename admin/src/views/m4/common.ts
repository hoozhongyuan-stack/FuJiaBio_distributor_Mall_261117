/**
 * M4 后台页面共用视图逻辑（可单测，不依赖 DOM）：
 * 409 顶层状态解析、空态/无权限文案、金额格式与成本可见性双条件。
 *
 * 口径（AGENTS.md R6 / R12 / 前端约定）：
 * - 409 只读响应体**顶层** `current_status` 与 `allowed_actions`，提示后刷新列表；
 * - 403 是业务/授权拒绝，页面提示，不跳登录；
 * - 401 由请求层清令牌回登录页；
 * - 成本字段必须 `can_view_cost` 且持 `cost.view` 才渲染（后端同口径裁剪）。
 */

import { ApiError } from '@/api/http'
import { canRunAction, canViewCost } from '@/utils/access'
import { formatCent } from '@/utils/money'
import { decimalYuanText } from '@/views/reports/reports'

export type ActionFailureKind = 'conflict' | 'forbidden' | 'unauthenticated' | 'error'

export interface ActionFailure {
  kind: ActionFailureKind
  message: string
  currentStatus?: string
  allowedActions: string[]
  /** 是否需要刷新当前列表（409 状态被并发推进时）。 */
  refresh: boolean
}

/** 统一错误解析：409 读顶层状态并要求刷新；403 提示无权限；其余按业务错误展示。 */
export function describeActionError(error: unknown, forbiddenText: string): ActionFailure {
  if (error instanceof ApiError) {
    if (error.status === 409) {
      const allowedActions = [...error.allowedActions]
      const suffix = allowedActions.length > 0 ? `，可执行：${allowedActions.join('、')}` : ''
      return {
        kind: 'conflict',
        message: `状态已变为「${error.currentStatus ?? '未知'}」${suffix}`,
        currentStatus: error.currentStatus,
        allowedActions,
        refresh: true,
      }
    }
    if (error.status === 403) {
      return { kind: 'forbidden', message: forbiddenText, allowedActions: [], refresh: false }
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
  return { kind: 'error', message: '请求失败，请稍后重试', allowedActions: [], refresh: false }
}

/** 金额展示：统一走 `formatCent`，空值显示「—」。 */
export function money(cent: number | string | null | undefined): string {
  if (cent === null || cent === undefined) return '—'
  return formatCent(cent)
}

/** 成本/费用字段是否渲染（双条件，缺一不可）。 */
export function costColumnVisible(
  canViewCostFlag: boolean | undefined,
  hasCostPermission: boolean,
): boolean {
  return canViewCost(canViewCostFlag, hasCostPermission)
}

/** 行内动作是否可点：授权项 + 后端 `allowed_actions` 同时满足。 */
export function actionEnabled(
  allowedActions: string[] | undefined,
  action: string,
  hasPermissionFlag: boolean,
): boolean {
  return canRunAction(allowedActions, action, hasPermissionFlag)
}

/** 状态文案：未知状态原样回显，不在前端拼装或回跳。 */
export function labelOf(map: Record<string, string>, status: string | null | undefined): string {
  if (!status) return '—'
  return map[status] ?? status
}

/** 列表行取值：行按 `Record<string, unknown>` 承载（多页签共用一张表）。 */
export function rowText(row: Record<string, unknown>, key: string): string {
  const value = row[key]
  if (value === null || value === undefined || value === '') return '—'
  return String(value)
}

/** 行内金额字段（整数分或后端返回的字符串），缺失返回 `null` 由 `money()` 显示「—」。 */
export function rowCent(row: Record<string, unknown>, key: string): number | string | null {
  const value = row[key]
  if (typeof value === 'number' || typeof value === 'string') return value
  return null
}

export function rowNumber(row: Record<string, unknown>, key: string): string {
  const value = row[key]
  return typeof value === 'number' ? String(value) : '—'
}

/**
 * 行内 `numeric(18,8)` 十进制字符串（如损耗金额 / 成本）按元展示：
 * 两位小数 + 千分位，缺失显示「—」；不引入浮点运算。
 */
export function rowDecimalText(row: Record<string, unknown>, key: string): string {
  const value = row[key]
  if (typeof value === 'number') return decimalYuanText(String(value))
  return decimalYuanText(typeof value === 'string' ? value : null)
}

export function rowStatus(row: Record<string, unknown>): string {
  const value = row.status
  return typeof value === 'string' ? value : ''
}

export function rowActions(row: Record<string, unknown>): string[] {
  const value = row.allowed_actions
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : []
}
