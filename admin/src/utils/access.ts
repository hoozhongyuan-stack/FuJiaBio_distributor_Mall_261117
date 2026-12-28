/**
 * 成本/费用字段可见性（AGENTS.md R12）。
 *
 * 成本类字段（出库成本、配送费等）必须同时满足「会话 `can_view_cost`」与
 * 「持有 `cost.view` 授权项」，缺一不可；前端只负责渲染控制，后端已按同口径裁剪。
 */
export function canViewCost(canViewCostFlag: boolean | undefined, hasCostPermission: boolean): boolean {
  return canViewCostFlag === true && hasCostPermission
}

/** 统一的「按钮是否可见」判断：授权项 + 后端 `allowed_actions` 同时满足。 */
export function canRunAction(
  allowedActions: string[] | undefined,
  action: string,
  hasPermissionFlag: boolean,
): boolean {
  return hasPermissionFlag && (allowedActions ?? []).includes(action)
}
