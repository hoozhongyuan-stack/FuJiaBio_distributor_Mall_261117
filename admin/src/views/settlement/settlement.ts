/**
 * 结算与对账页的视图逻辑（可单测，不依赖 DOM）：
 * 结算三态与明细类型文案、空态/无权限文案、动作可见性（D-M4-17 两项授权严格分离）。
 */

import { ApiError } from '@/api/http'
import { yuanToFen } from '@/utils/money'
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

/**
 * B5 对账抽屉「按流水展开」的对平折算（与后端 `list_customer_reconciliation` 的
 * net_paid_cent 同源，crates/adapters/settlements.rs）：
 *   payment(+amount) − remitted(台账存正) + refund_offset(台账存正)。
 * 抽屉把某订单的流水按此口径折算合计，应等于对账行 net_paid_cent。
 */
export function receiptRowNetCent(row: {
  kind: 'payment' | 'remitted' | 'refund_offset' | string
  amount_cent: number
}): number {
  switch (row.kind) {
    case 'payment':
      return row.amount_cent
    case 'remitted':
      return -row.amount_cent
    case 'refund_offset':
      return row.amount_cent
    default:
      return 0
  }
}

/** 抽屉流水合计（按对平口径折算）。 */
export function receiptDrawerSumCent(
  rows: Array<{ kind: 'payment' | 'remitted' | 'refund_offset' | string; amount_cent: number }>,
): number {
  return rows.reduce((acc, row) => acc + receiptRowNetCent(row), 0)
}

/** 抽屉合计与汇总数（对账行 net_paid_cent）的偏差（分）；0 表示对平。 */
export function receiptDrawerDeltaCent(
  rows: Array<{ kind: 'payment' | 'remitted' | 'refund_offset' | string; amount_cent: number }>,
  summaryCent: number,
): number {
  return receiptDrawerSumCent(rows) - summaryCent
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
  // 受限/裁剪视图 `closing_unpaid_cent` 为 null（不返回全单应付）：付款动作不可达，
  // 不得把 null 当 0 或凭未知金额跨仓付款。
  if (action === 'pay_settlement' && row.closing_unpaid_cent === null) return false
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

/**
 * 台账期间覆盖布尔文案（后端显式 `period_covered`；`ledger.note` 仍由 [`ledgerNoteText`] 展示）。
 *
 * true = 请求期间起点落在 `covered_from` 之后（逐事件可复现）；
 * false = 含回填行或未指定期间。
 */
export function ledgerCoverageText(
  ledger: { period_covered?: boolean } | null | undefined,
): string {
  if (!ledger) return ''
  return ledger.period_covered === true ? '期间已被台账逐事件覆盖' : '含回填行/未覆盖'
}

/** 付款金额下限（整数分）：后端 422 + 库层 CHECK `amount_cent > 0`。 */
export const PAY_AMOUNT_MIN_CENT = 1

/** 待付 ≤ 0 的提示（与后端 422 `details[field=amount_cent]` 同口径）。 */
export const PAY_CLOSING_NOT_ALLOWED_TEXT = '待付 ≤ 0 不支持付款结清，请人工结转'

const PAY_AMOUNT_FORMAT_TEXT = '付款金额格式须为 元.角分（最多两位小数）'

/**
 * 付款金额（元）校验文案；`null` 表示可提交。
 *
 * 留空表示按待付全额结清（后端判定）；填了值必须 ≥ 1 分，0 / 负数一律拦住并禁用提交。
 */
export function payAmountError(raw: string): string | null {
  const text = raw.trim()
  if (text === '') return null
  if (text.startsWith('-')) return `付款金额必须不小于 ${PAY_AMOUNT_MIN_CENT} 分（后端要求大于 0）`
  let cent: number
  try {
    cent = yuanToFen(text)
  } catch {
    return PAY_AMOUNT_FORMAT_TEXT
  }
  return cent >= PAY_AMOUNT_MIN_CENT
    ? null
    : `付款金额必须不小于 ${PAY_AMOUNT_MIN_CENT} 分（后端要求大于 0）`
}

/** 结算付款 422 的可见提示：优先取 `details[field=amount_cent]` 的原因，其次取 `message`。 */
export function payValidationText(error: unknown): string {
  if (error instanceof ApiError) {
    const reason =
      error.details.find((item) => item.field === 'amount_cent')?.reason ??
      error.details[0]?.reason
    return reason ?? `${error.message}（${error.code}）`
  }
  return '请求失败，请稍后重试'
}

/** 明细筛选结果合计（提成 / 配送费）；金额整数分，缺失/null 按 0 计入合计。 */
export interface ItemsSummary {
  count: number
  totalCent: number
  settledCent: number
  unsettledCent: number
}

export function summarizeItems(kind: SettlementKind, rows: Record<string, unknown>[]): ItemsSummary {
  const amountKey = kind === 'commission' ? 'commission_cent' : 'courier_fee_cent'
  let totalCent = 0
  let settledCent = 0
  let unsettledCent = 0
  for (const row of rows) {
    const raw = row[amountKey]
    const amount = typeof raw === 'number' && Number.isFinite(raw) ? raw : 0
    totalCent += amount
    if (row.settled === true) settledCent += amount
    else unsettledCent += amount
  }
  return { count: rows.length, totalCent, settledCent, unsettledCent }
}
