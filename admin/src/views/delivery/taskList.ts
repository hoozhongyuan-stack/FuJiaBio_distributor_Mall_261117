/**
 * 配送任务列表/详情的视图逻辑（可单测，不依赖 DOM）：
 * 筛选转换、空态文案、409 顶层状态解析、金额格式与配送费成本双条件。
 */

import { ApiError } from '@/api/http'
import type { AdminTaskQuery } from '@/api/types'
import { canViewCost } from '@/utils/access'
import { formatCent } from '@/utils/money'

export interface TaskFilters {
  status: string
  courierId: string
  warehouseId: string
  deliveryAreaId: string
  codOnly: boolean
  abnormalOnly: boolean
}

export interface TaskActionFailure {
  kind: 'conflict' | 'forbidden' | 'unauthenticated' | 'error'
  message: string
  currentStatus?: string
  allowedActions: string[]
  refresh: boolean
}

export function emptyTaskFilters(): TaskFilters {
  return {
    status: '',
    courierId: '',
    warehouseId: '',
    deliveryAreaId: '',
    codOnly: false,
    abnormalOnly: false,
  }
}

export function taskListEmptyText(): string {
  return '没有符合条件的配送任务'
}

export function taskListForbiddenText(): string {
  return '无配送管理权限'
}

export function taskHistoryEmptyText(): string {
  return '出库后自动生成'
}

export function formatTaskAmount(cent: number): string {
  return formatCent(cent)
}

/** 配送费列是否展示：`can_view_cost` 与 `cost.view` 缺一不可（R12 / U102）。 */
export function showTaskFee(
  canViewCostFlag: boolean | undefined,
  hasCostPermission: boolean,
): boolean {
  return canViewCost(canViewCostFlag, hasCostPermission)
}

function positiveInt(raw: string): number | undefined {
  if (!raw.trim()) return undefined
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

/** 筛选 → `GET /admin/delivery-tasks` 查询参数（空值不下发）。 */
export function buildTaskQuery(
  filters: TaskFilters,
  page: number,
  pageSize = 20,
): AdminTaskQuery {
  return {
    status: filters.status || undefined,
    courier_id: positiveInt(filters.courierId),
    warehouse_id: positiveInt(filters.warehouseId),
    delivery_area_id: positiveInt(filters.deliveryAreaId),
    cod_only: filters.codOnly ? true : undefined,
    abnormal_only: filters.abnormalOnly ? true : undefined,
    page,
    page_size: pageSize,
  }
}

export function describeTaskError(error: unknown): TaskActionFailure {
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
        message: taskListForbiddenText(),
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
