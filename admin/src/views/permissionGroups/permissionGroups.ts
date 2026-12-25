/**
 * 子账号与权限组页纯逻辑。
 *
 * 授权项全集只来自后端下发的 `permission_codes`，本文件不出现任何授权项编码常量。
 */

import type { AdminPermissionGroup, PermissionGroupDataScope } from '@/api/settings'
import type { ChangeItem } from '@/utils/changes'

export const PERMISSION_SAVED_NOTE = '组内成员旧会话已失效'

export function scopeText(scope: PermissionGroupDataScope): string {
  const warehouse = scope.all_warehouses
    ? '全部仓库'
    : `仓库 ${scope.warehouse_ids.length > 0 ? scope.warehouse_ids.join('、') : '（无）'}`
  const salesperson =
    scope.salesperson_scope === 'all'
      ? '业务员全部'
      : scope.salesperson_scope === 'assigned'
        ? '业务员已分配'
        : '业务员本人'
  const customer = scope.customer_scope === 'all' ? '客户全部' : '客户本人'
  const months = scope.months_limit === null ? '不限月份' : `近 ${scope.months_limit} 月`
  return `${warehouse}；${salesperson}；${customer}；${months}`
}

export function groupSummary(row: AdminPermissionGroup): string {
  return `成员 ${row.member_count} 人 · 已授权 ${row.permissions.length} 项`
}

export interface PermissionDiff {
  added: string[]
  removed: string[]
}

/** 对比前后授权项集合；顺序以 `before` / `after` 为准。 */
export function diffPermissions(before: string[], after: string[]): PermissionDiff {
  const beforeSet = new Set(before)
  const afterSet = new Set(after)
  return {
    added: after.filter((code) => !beforeSet.has(code)),
    removed: before.filter((code) => !afterSet.has(code)),
  }
}

/** 授权项变更的 old → new 清单（逐项列出，不硬编码编码含义）。 */
export function permissionChanges(before: string[], after: string[]): ChangeItem[] {
  const diff = diffPermissions(before, after)
  return [
    ...diff.added.map((code) => ({ label: '新增授权项', oldValue: '—（未授予）', newValue: code })),
    ...diff.removed.map((code) => ({ label: '移除授权项', oldValue: code, newValue: '—（收回）' })),
  ]
}

/** 已授权项折叠展示：最多显示前 3 个，其余收进「+N」浮层。 */
export function permissionPreview(
  permissions: string[],
  max = 3,
): { visible: string[]; rest: string[] } {
  return {
    visible: permissions.slice(0, max),
    rest: permissions.slice(max),
  }
}

/** 按后端下发顺序归一化勾选结果，避免提交顺序漂移。 */
export function normalizeSelection(selected: string[], permissionCodes: string[]): string[] {
  const selectedSet = new Set(selected)
  const ordered = permissionCodes.filter((code) => selectedSet.has(code))
  const extras = selected.filter((code) => !permissionCodes.includes(code))
  return [...ordered, ...extras]
}
