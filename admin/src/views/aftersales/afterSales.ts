/**
 * 售后与退款页的视图逻辑（可单测，不依赖 DOM）：
 * 状态文案、空态/无权限文案、409 顶层状态解析与动作可见性。
 */

import { REFUND_AND_CLOSE_ACTION } from '@/api/m4'
import type {
  AfterSale,
  AfterSaleKind,
  CreateAfterSaleBody,
  CreateAfterSaleItemBody,
  Refund,
} from '@/api/m4'
import type { FieldError } from '@/api/http'
import type { OrderDetail } from '@/api/types'
import { formatCent, yuanToFen } from '@/utils/money'
import { actionEnabled, describeActionError, labelOf, money } from '@/views/m4/common'

export const AFTER_SALE_STATUS_LABELS: Record<string, string> = {
  pending_review: '待审核',
  approved: '审核通过',
  awaiting_goods: '待收货',
  refund_pending: '待退款',
  refunding: '退款中',
  refunded: '已退款',
  closed: '已归档',
  rejected: '已驳回',
  cancelled: '已撤回',
}

export const AFTER_SALE_KIND_LABELS: Record<string, string> = {
  refund_only: '仅退款',
  return_refund: '退货退款',
}

export const REFUND_STATUS_LABELS: Record<string, string> = {
  pending: '待渠道受理',
  processing: '渠道处理中',
  succeeded: '退款成功',
  unknown: '结果未知',
  failed: '退款失败',
}

export function afterSaleEmptyText(): string {
  return '暂无售后单'
}

export function afterSaleForbiddenText(): string {
  return '无售后查看权限'
}

export function refundEmptyText(): string {
  return '暂无退款单'
}

export function refundForbiddenText(): string {
  return '无退款执行权限'
}

export function afterSaleStatusLabel(status: string | null | undefined): string {
  return labelOf(AFTER_SALE_STATUS_LABELS, status)
}

export function afterSaleKindLabel(kind: string | null | undefined): string {
  return labelOf(AFTER_SALE_KIND_LABELS, kind)
}

export function refundStatusLabel(status: string | null | undefined): string {
  return labelOf(REFUND_STATUS_LABELS, status)
}

export function describeAfterSaleError(error: unknown) {
  return describeActionError(error, afterSaleForbiddenText())
}

export function describeRefundError(error: unknown) {
  return describeActionError(error, refundForbiddenText())
}

/** 售后单是否可审核：持 `after_sale.manage` + 动作集允许 `review_after_sale`（真正判定仍在后端）。 */
export function canReviewAfterSale(row: AfterSale, hasPermission: boolean): boolean {
  return afterSaleActionEnabled(row, 'review_after_sale', hasPermission)
}

/** 退款单动作是否可点：`allowed_actions` 由状态推导，这里只做授权项 + 状态双判定。 */
export function refundActionEnabled(
  row: Refund,
  action: 'query_refund' | 'confirm_refund' | 'retry_refund',
  hasPermission: boolean,
): boolean {
  const allowed =
    action === 'query_refund'
      ? ['pending', 'processing', 'unknown'].includes(row.status)
      : action === 'confirm_refund'
        ? ['pending', 'processing'].includes(row.status) && row.channel === 'offline'
        : row.status === 'failed'
  return hasPermission && allowed
}

/** 明细行金额（退款额）展示。 */
export function refundAmountText(row: Refund): string {
  return money(row.amount_cent)
}

/** 售后单合计退款额（明细求和，整数分，不做浮点）。 */
export function afterSaleTotalRefundCent(row: AfterSale): number {
  return row.items.reduce((sum, item) => sum + item.refund_cent, 0)
}

/**
 * 售后单状态动作闭集（与后端 `after_sale_allowed_actions` 同口径）。
 *
 * M4-10 起售后响应带 `allowed_actions`，行上有该字段时以行为准；缺失时回退本闭集
 * （旧响应/测试夹具）。最终判定仍在后端。
 */
export const AFTER_SALE_STATUS_ACTIONS: Record<string, string[]> = {
  pending_review: ['withdraw_after_sale', 'review_after_sale'],
  approved: ['initiate_refund'],
  awaiting_goods: ['receive_goods'],
  refund_pending: ['initiate_refund'],
  refunding: ['query_refund', 'confirm_refund'],
}

/** 售后单当前可用动作：行带 `allowed_actions` 时以行为准，否则按状态闭集回退。 */
export function afterSaleAllowedActions(
  row: Pick<AfterSale, 'status'> & { allowed_actions?: string[] },
): string[] {
  return Array.isArray(row.allowed_actions)
    ? row.allowed_actions
    : (AFTER_SALE_STATUS_ACTIONS[row.status] ?? [])
}

/** 售后单动作是否可点：`allowed_actions`（缺失回退状态闭集）+ 授权项双判定。 */
export function afterSaleActionEnabled(
  row: Pick<AfterSale, 'status'> & { allowed_actions?: string[] },
  action: string,
  hasPermission: boolean,
): boolean {
  return actionEnabled(afterSaleAllowedActions(row), action, hasPermission)
}

/** 退款渠道文案（契约闭集 wechat / offline）。 */
export const REFUND_CHANNEL_LABELS: Record<string, string> = {
  wechat: '在线（微信）',
  offline: '线下',
}

export function refundChannelLabel(channel: string | null | undefined): string {
  return labelOf(REFUND_CHANNEL_LABELS, channel)
}

/**
 * 「退款并关单」入口是否渲染。
 *
 * M4-09 复评 P1-1：未出库订单发生任何退款后，出库与取消都被拒（409），顶层
 * `allowed_actions=['refund-and-close']`，此时必须给出本入口；
 * 上下文显式给出却不含该动作时不渲染，避免把用户引到无效动作；
 * 尚无上下文（`null`）时按授权项渲染，最终判定仍在后端。
 */
export function refundAndCloseEntryEnabled(
  contextActions: string[] | null | undefined,
  hasPermission: boolean,
): boolean {
  if (!hasPermission) return false
  if (!contextActions) return true
  return contextActions.includes(REFUND_AND_CLOSE_ACTION)
}

/**
 * 409 顶层动作集 → 「退款并关单」上下文。
 *
 * 订单维度动作（`refund-and-close` 本身）的 409 一律以顶层动作为准；
 * 其余动作的 409 只在顶层含 `refund-and-close` 时更新上下文（返回非 `null`），
 * 避免拿售后动作集误判订单动作；无上下文返回 `null`。
 */
export function refundAndCloseContext(
  allowedActions: string[],
  orderDimension: boolean,
): string[] | null {
  if (orderDimension || allowedActions.includes(REFUND_AND_CLOSE_ACTION)) {
    return [...allowedActions]
  }
  return null
}

/** 上下文指向「退款并关单」时的提示文案。 */
export function refundAndCloseHintText(): string {
  return '该订单未出库且已发生退款：出库与取消都会被拒绝，请用「退款并关单」补退剩余金额并整单关闭。'
}

// ---------------------------------------------------------------- 举证附件（M4-10）

/** 售后举证附件 id 列表（只接受正整数，顺序保持后端返回）。 */
export function afterSaleProofFileIds(
  row: Pick<AfterSale, 'proof_file_ids'> | null | undefined,
): number[] {
  const ids = row?.proof_file_ids ?? []
  return ids.filter((id) => Number.isSafeInteger(id) && id > 0)
}

export function afterSaleProofForbiddenText(): string {
  return '无附件下载权限（需售后权限且附件在数据范围内）'
}

export function describeProofDownloadError(error: unknown) {
  return describeActionError(error, afterSaleProofForbiddenText())
}

// ---------------------------------------------------------------- 代客发起（U129）

export function proxyCreateForbiddenText(): string {
  return '无代客发起售后权限（需 after_sale.manage 且客户/仓库/时限在范围内）'
}

export function describeProxyCreateError(error: unknown) {
  return describeActionError(error, proxyCreateForbiddenText())
}

/** 客户列表加载失败（无 `customer.view` 等）时的兜底提示：仍可手输客户 ID。 */
export function proxyCustomerFallbackHint(): string {
  return '客户列表不可用（缺少 customer.view 或加载失败），请直接输入客户 ID'
}

/** 代客发起表单中的一行订单明细（含可退上限与输入框）。 */
export interface ProxyOrderLine {
  orderItemId: number
  productName: string
  specText: string
  unitName: string
  qty: number
  returnedQty: number
  refundedCent: number
  netAmountCent: number
  availableQty: number
  availableAmountCent: number
  qtyInput: string
  refundYuanInput: string
}

/**
 * 订单详情 → 代客发起明细行。
 *
 * 可退量/可退额按订单行口径（数量 − 已退量；净额 − 已退额），处理中占用由后端在审核/提交时
 * 复核（前端不拉占用列表，只做不高于上限的预校验）。
 */
export function proxyOrderLinesFromOrder(order: OrderDetail): ProxyOrderLine[] {
  return order.items.map((item) => {
    const returnedQty = item.returned_qty ?? 0
    const refundedCent = item.refunded_cent ?? 0
    return {
      orderItemId: item.order_item_id ?? 0,
      productName: item.product_name,
      specText: item.spec_text,
      unitName: item.unit_name,
      qty: item.qty,
      returnedQty,
      refundedCent,
      netAmountCent: item.net_amount_cent,
      availableQty: Math.max(item.qty - returnedQty, 0),
      availableAmountCent: Math.max(item.net_amount_cent - refundedCent, 0),
      qtyInput: '',
      refundYuanInput: '',
    }
  })
}

export interface ProxyCreateInput {
  actingCustomerId: string
  orderNo: string
  kind: string
  reason: string
  description: string
  isComplaint: boolean
  proofFileIds: number[]
  lines: ProxyOrderLine[]
}

export interface BuiltProxyCreate {
  issues: FieldError[]
  body: CreateAfterSaleBody | null
  actingCustomerId: number | null
  /** 上报明细下标 → 表格行下标（422 字段 `items[i].*` 定位回可见行）。 */
  lineIndexes: number[]
}

const PROXY_REASON_MAX = 200
const PROXY_DESCRIPTION_MAX = 1000

function parsePositiveInt(raw: string): number | null {
  const text = raw.trim()
  if (!/^\d+$/.test(text)) return null
  const value = Number(text)
  return Number.isSafeInteger(value) && value > 0 ? value : null
}

/**
 * 代客发起表单 → 契约请求体（`POST /orders/{order_no}/after-sales`）。
 *
 * 字段名与后端 422 同口径（`X-Acting-Customer-Id` / `order_no` / `kind` / `reason` /
 * `description` / `items` / `items[i].qty` / `items[i].refund_cent` / `proof_file_ids`）；
 * 金额由元转整数分走 `utils/money.ts`。只上报填了数量或金额的行。
 */
export function buildProxyCreatePayload(input: ProxyCreateInput): BuiltProxyCreate {
  const issues: FieldError[] = []
  const actingCustomerId = parsePositiveInt(input.actingCustomerId)
  if (actingCustomerId === null) {
    issues.push({ field: 'X-Acting-Customer-Id', reason: '请选择或输入客户 ID（正整数）' })
  }

  const orderNo = input.orderNo.trim()
  if (orderNo === '') {
    issues.push({ field: 'order_no', reason: '订单号不能为空' })
  }

  let kind: AfterSaleKind | null = null
  if (input.kind === 'refund_only' || input.kind === 'return_refund') {
    kind = input.kind
  } else {
    issues.push({ field: 'kind', reason: '售后类型只能是仅退款 / 退货退款' })
  }

  const reason = input.reason.trim()
  if (reason === '') {
    issues.push({ field: 'reason', reason: '售后原因不能为空' })
  } else if (Array.from(reason).length > PROXY_REASON_MAX) {
    issues.push({ field: 'reason', reason: `售后原因不能超过 ${PROXY_REASON_MAX} 字` })
  }

  const description = input.description.trim()
  if (Array.from(description).length > PROXY_DESCRIPTION_MAX) {
    issues.push({ field: 'description', reason: `售后说明不能超过 ${PROXY_DESCRIPTION_MAX} 字` })
  }

  const proofFileIds: number[] = []
  let proofInvalid = false
  input.proofFileIds.forEach((id) => {
    if (Number.isSafeInteger(id) && id > 0) {
      proofFileIds.push(id)
    } else {
      proofInvalid = true
    }
  })
  if (proofInvalid) {
    issues.push({ field: 'proof_file_ids', reason: '举证文件 id 必须为正数' })
  }

  const items: CreateAfterSaleItemBody[] = []
  const lineIndexes: number[] = []
  input.lines.forEach((line, lineIndex) => {
    const qtyRaw = line.qtyInput.trim()
    const refundRaw = line.refundYuanInput.trim()
    if (qtyRaw === '' && refundRaw === '') return
    const itemIndex = items.length
    let qty = 0
    let refundCent = 0

    if (qtyRaw === '') {
      issues.push({ field: `items[${itemIndex}].qty`, reason: '请填写申请数量' })
    } else {
      const parsed = parsePositiveInt(qtyRaw)
      if (parsed === null) {
        issues.push({ field: `items[${itemIndex}].qty`, reason: '申请数量必须为正整数' })
      } else if (parsed > line.availableQty) {
        issues.push({
          field: `items[${itemIndex}].qty`,
          reason: `申请数量 ${parsed} 超过可退数量 ${line.availableQty}`,
        })
      } else {
        qty = parsed
      }
    }

    if (refundRaw === '') {
      issues.push({ field: `items[${itemIndex}].refund_cent`, reason: '请填写退款金额' })
    } else {
      try {
        const parsed = yuanToFen(refundRaw)
        if (parsed < 1) {
          issues.push({
            field: `items[${itemIndex}].refund_cent`,
            reason: '退款金额须 ≥ 0.01 元（至少 1 分）',
          })
        } else if (parsed > line.availableAmountCent) {
          issues.push({
            field: `items[${itemIndex}].refund_cent`,
            reason: `退款金额 ¥${formatCent(parsed)} 超过可退净额 ¥${formatCent(line.availableAmountCent)}`,
          })
        } else {
          refundCent = parsed
        }
      } catch {
        issues.push({
          field: `items[${itemIndex}].refund_cent`,
          reason: '退款金额须 ≥ 0.01 元（至少 1 分，元.角分最多两位小数）',
        })
      }
    }

    items.push({ order_item_id: line.orderItemId, qty, refund_cent: refundCent })
    lineIndexes.push(lineIndex)
  })
  if (items.length === 0) {
    issues.push({ field: 'items', reason: '至少填写一行售后明细' })
  }

  const body: CreateAfterSaleBody | null =
    issues.length === 0 && actingCustomerId !== null && kind !== null
      ? {
          kind,
          reason,
          description,
          is_complaint: input.isComplaint,
          proof_file_ids: proofFileIds,
          items,
        }
      : null

  return { issues, body, actingCustomerId, lineIndexes }
}

export interface ProxyLineErrors {
  qty: string
  refund: string
  row: string
}

/** 代客发起字段级错误（按控件定位；`lines` 以表格行下标为键）。 */
export interface ProxyFieldErrorState {
  customer: string
  orderNo: string
  kind: string
  reason: string
  description: string
  items: string
  proof: string
  lines: Record<number, ProxyLineErrors>
}

export function emptyProxyFieldErrors(): ProxyFieldErrorState {
  return {
    customer: '',
    orderNo: '',
    kind: '',
    reason: '',
    description: '',
    items: '',
    proof: '',
    lines: {},
  }
}

/** `items[i].xxx` → i；非明细字段返回 null。 */
export function detailItemIndex(field: string): number | null {
  const matched = /^items\[(\d+)\]/.exec(field)
  if (!matched) return null
  const index = Number(matched[1])
  return Number.isSafeInteger(index) ? index : null
}

function firstError(current: string, next: string): string {
  return current === '' ? next : current
}

/**
 * 把 422 `details[]`（或本地校验 issues）按 `field` 落到控件与明细行。
 *
 * `lineIndexes` 是上报明细下标 → 表格行下标的映射（只上报填写过的行时也能定位）。
 */
export function proxyFieldErrorsFromDetails(
  details: FieldError[],
  lineIndexes: number[],
): ProxyFieldErrorState {
  const state = emptyProxyFieldErrors()
  details.forEach((detail) => {
    const itemIndex = detailItemIndex(detail.field)
    if (itemIndex !== null) {
      const lineIndex = lineIndexes[itemIndex]
      if (lineIndex === undefined) return
      const current = state.lines[lineIndex] ?? { qty: '', refund: '', row: '' }
      if (detail.field.endsWith('.refund_cent')) {
        current.refund = firstError(current.refund, detail.reason)
      } else if (detail.field.endsWith('.qty')) {
        current.qty = firstError(current.qty, detail.reason)
      } else {
        current.row = firstError(current.row, detail.reason)
      }
      state.lines[lineIndex] = current
      return
    }
    switch (detail.field) {
      case 'X-Acting-Customer-Id':
        state.customer = firstError(state.customer, detail.reason)
        break
      case 'order_no':
        state.orderNo = firstError(state.orderNo, detail.reason)
        break
      case 'kind':
        state.kind = firstError(state.kind, detail.reason)
        break
      case 'reason':
        state.reason = firstError(state.reason, detail.reason)
        break
      case 'description':
        state.description = firstError(state.description, detail.reason)
        break
      case 'items':
        state.items = firstError(state.items, detail.reason)
        break
      case 'proof_file_ids':
        state.proof = firstError(state.proof, detail.reason)
        break
      default:
        break
    }
  })
  return state
}
