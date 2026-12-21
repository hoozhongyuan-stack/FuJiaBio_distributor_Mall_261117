/**
 * 结算与对账页的视图逻辑（可单测，不依赖 DOM）：
 * 结算三态与明细类型文案、空态/无权限文案、动作可见性（D-M4-17 两项授权严格分离）。
 */

import { actionEnabled, describeActionError, labelOf, money } from '@/views/m4/common'

export const SETTLEMENT_STATUS_LABELS: Record<string, string> = {
  draft: '草稿',
  confirmed: '已确认',
  paid: '已付款',
}

export const SETTLEMENT_ITEM_KIND_LABELS: Record<string, string> = {
  accrual: '计提',
  refund_reversal: '退款冲减',
  shortage_reversal: '少货冲减',
  manual_adjustment: '手工调整',
}

export type SettlementKind = 'commission' | 'delivery-fee'

/** 两项结算的授权项与列表页签（D-M4-17 / T-06：只授其一不得查看或操作另一项）。 */
export const SETTLEMENT_PERMISSIONS: Record<SettlementKind, string> = {
  commission: 'commission.settle',
  'delivery-fee': 'delivery_fee.settle',
}

export function settlementEmptyText(tab: string): string {
  const names: Record<string, string> = {
    commission: '暂无提成结算单',
    'delivery-fee': '暂无配送费结算单',
    'commission-items': '暂无提成明细',
    'delivery-fee-items': '暂无配送费明细',
    customers: '暂无客户对账数据',
    couriers: '暂无配送员对账数据',
  }
  return names[tab] ?? '暂无数据'
}

export function settlementForbiddenText(kind: SettlementKind): string {
  return kind === 'commission' ? '无提成结算权限' : '无配送费结算权限'
}

export function reconciliationForbiddenText(): string {
  return '无对账查看权限'
}

export function describeSettlementError(error: unknown, kind: SettlementKind) {
  return describeActionError(error, settlementForbiddenText(kind))
}

export function describeReconciliationError(error: unknown) {
  return describeActionError(error, reconciliationForbiddenText())
}

export function settlementStatusLabel(status: string | null | undefined): string {
  return labelOf(SETTLEMENT_STATUS_LABELS, status)
}

export function settlementItemKindLabel(kind: string | null | undefined): string {
  return labelOf(SETTLEMENT_ITEM_KIND_LABELS, kind)
}

/** 结算单动作：状态推导的 `allowed_actions` + 对应授权项双判定。 */
export function settlementActionEnabled(
  status: string,
  action: 'confirm_settlement' | 'pay_settlement' | 'void_settlement',
  hasPermission: boolean,
): boolean {
  const allowed =
    status === 'draft'
      ? ['confirm_settlement', 'void_settlement']
      : status === 'confirmed'
        ? ['pay_settlement']
        : []
  return actionEnabled(allowed, action, hasPermission)
}

/** 结算单待付金额展示（整数分）。 */
export function closingText(row: Record<string, unknown>): string {
  const value = row.closing_unpaid_cent
  return typeof value === 'number' ? money(value) : '—'
}

/**
 * 行内动作：行带 `allowed_actions` 时以行为准，否则按状态闭集 + 授权项。
 *
 * 结算单列表 / 详情响应目前不带 `allowed_actions`（只有 409 平铺），因此默认走状态闭集；
 * 后端一旦补上该字段，页面无需改动即以行为准。
 */
export function settlementRowActionEnabled(
  row: Record<string, unknown>,
  action: 'confirm_settlement' | 'pay_settlement' | 'void_settlement',
  hasPermission: boolean,
): boolean {
  const status = typeof row.status === 'string' ? row.status : ''
  const fromRow = Array.isArray(row.allowed_actions)
    ? row.allowed_actions.filter((item): item is string => typeof item === 'string')
    : null
  if (fromRow) return actionEnabled(fromRow, action, hasPermission)
  return settlementActionEnabled(status, action, hasPermission)
}

/** 结算对象 id：提成看 `salesperson_id`，配送费看 `courier_id`。 */
export function subjectIdOf(row: Record<string, unknown>, kind: SettlementKind): number | null {
  const key = kind === 'commission' ? 'salesperson_id' : 'courier_id'
  const value = row[key]
  return typeof value === 'number' ? value : null
}

/** 导出按钮是否可见：独立授权项 `export.execute`（T-07，未授权后端 403 且不生成文件）。 */
export function exportEnabled(hasExportPermission: boolean, hasViewPermission: boolean): boolean {
  return hasExportPermission && hasViewPermission
}

/** 结算付款方式文案（契约闭集 bank / cash / wechat / alipay / other；`legacy` 为回填行）。 */
export const SETTLEMENT_PAY_METHOD_LABELS: Record<string, string> = {
  bank: '银行转账',
  cash: '现金',
  wechat: '微信',
  alipay: '支付宝',
  other: '其他',
  legacy: '历史回填',
}

export function payMethodLabel(method: string | null | undefined): string {
  return labelOf(SETTLEMENT_PAY_METHOD_LABELS, method)
}

/**
 * 对账响应的台账口径说明（0017 回填起点；历史期间可复现范围如实展示）。
 */
export function ledgerNoteText(
  ledger: { covered_from: string | null; backfilled: boolean; note: string } | null | undefined,
): string {
  if (!ledger) return ''
  const from = ledger.covered_from ? `台账覆盖起点 ${ledger.covered_from}` : '台账无覆盖起点'
  const backfill = ledger.backfilled ? '（含历史回填）' : ''
  return `${from}${backfill}：${ledger.note}`
}
