/**
 * 售后纯逻辑：状态文案与进度步骤、动作可用性（`allowed_actions`）、可退量/可退额上限、
 * 表单校验、幂等键复用规则、举证文件类型识别。
 *
 * 规则与 `crates/workflows/src/after_sale.rs` 同口径（前端只做预校验，最终以后端为准）：
 * - 可退量 = 订单行数量 − 已退量 − 处理中占用；可退额 = 行净额 − 已退额 − 处理中占用；
 * - 只有 `approved` / `awaiting_goods` / `refund_pending` / `refunding` 计入占用，`pending_review` 不占量；
 * - 动作可用性优先看响应自带的顶层 `allowed_actions`，缺失时撤回回退到 `pending_review` 状态门禁；
 * - 客户自助申请要求订单已签收且未过 `after_sale_deadline_at`。
 * - 退款金额 `refund_cent` 三处统一为 `>= 1`（至少 1 分）：后端（`item.refund_cent < 1` 即 422）、
 *   契约（`minimum: 1`）与前端校验一致，0 元售后不允许；最终以后端为准。
 *
 * 本模块不发请求、不触碰 `wx`，页面与 `tests/aftersale.test.mjs` 共用。
 */

import type { AfterSale, AfterSaleKind, AfterSaleStatus, Order, OrderItem } from './api'
import { fenToYuan } from './money'

/** 售后类型（后端 `validate_create` 的闭集）。 */
export const AFTER_SALE_KINDS: AfterSaleKind[] = ['refund_only', 'return_refund']

/** 售后状态（后端 `validate_status_filter` 的闭集，`GET /customers/me/after-sales?status=`）。 */
export const AFTER_SALE_STATUSES: AfterSaleStatus[] = [
  'pending_review',
  'approved',
  'rejected',
  'awaiting_goods',
  'refund_pending',
  'refunding',
  'refunded',
  'cancelled',
  'closed',
]

/** 计入可退量/可退额占用的状态（`pending_review` 不占量，审核通过才占用）。 */
export const OCCUPYING_STATUSES: AfterSaleStatus[] = [
  'approved',
  'awaiting_goods',
  'refund_pending',
  'refunding',
]

export const REASON_MAX_LENGTH = 200
export const DESCRIPTION_MAX_LENGTH = 1000

/** 后端上传上限（5 MiB）与白名单 MIME（`POST /files`）。 */
export const MAX_UPLOAD_BYTES = 5 * 1024 * 1024
export type UploadMime = 'image/jpeg' | 'image/png'

const STATUS_TEXT: Record<string, string> = {
  pending_review: '待审核',
  approved: '审核通过',
  rejected: '已驳回',
  awaiting_goods: '待寄回',
  refund_pending: '待退款',
  refunding: '退款中',
  refunded: '已退款',
  cancelled: '已撤回',
  closed: '已关闭',
}

const KIND_TEXT: Record<string, string> = {
  refund_only: '仅退款',
  return_refund: '退货退款',
}

function pick(map: Record<string, string>, key: string): string {
  const text = map[key]
  return text === undefined ? key : text
}

/** 状态 → 中文文案；闭集之外原样显示，便于发现契约漂移。 */
export function afterSaleStatusText(status: string): string {
  return pick(STATUS_TEXT, status)
}

/** 售后状态 → 六语义色 class 后缀（处理中 / 待收货与处理中同档，成功 / 异常 / 已取消）。 */
export function afterSaleStatusTone(status: string): string {
  switch (status) {
    case 'pending_review':
    case 'approved':
    case 'awaiting_goods':
    case 'refund_pending':
    case 'refunding':
      return 'to-ship'
    case 'refunded':
      return 'completed'
    case 'rejected':
      return 'exception'
    case 'cancelled':
    case 'closed':
      return 'cancelled'
    default:
      return 'exception'
  }
}

export function afterSaleKindText(kind: string): string {
  return pick(KIND_TEXT, kind)
}

const REFUND_STATUS_TEXT: Record<string, string> = {
  pending: '待退款',
  processing: '退款处理中',
  succeeded: '退款成功',
  failed: '退款失败',
  unknown: '退款结果未知',
}

/** 退款单状态文案（`GET /refunds/{refund_no}`）。 */
export function refundStatusText(status: string): string {
  return pick(REFUND_STATUS_TEXT, status)
}

/** 发起方文案：后台代客发起的单据会带 `is_complaint`。 */
export function afterSaleInitiatorText(initiatedBy: string, isComplaint: boolean): string {
  if (initiatedBy !== 'customer') return isComplaint ? '客服代发起（客诉）' : '客服代发起'
  return '本人申请'
}

export function isAfterSaleStatus(value: string): value is AfterSaleStatus {
  return AFTER_SALE_STATUSES.indexOf(value as AfterSaleStatus) >= 0
}

export function isAfterSaleKind(value: string): value is AfterSaleKind {
  return AFTER_SALE_KINDS.indexOf(value as AfterSaleKind) >= 0
}

/**
 * 撤回的状态门禁：仅 `pending_review` 可撤回（后端 `withdraw` 的状态门禁，
 * 409 带顶层 `current_status` 与 `allowed_actions`）。
 * 页面应优先用 `canPerformAfterSaleAction(afterSale, 'withdraw_after_sale')`。
 */
export function canWithdrawAfterSale(status: string): boolean {
  return status === 'pending_review'
}

const AFTER_SALE_ACTION_TEXT: Record<string, string> = {
  withdraw_after_sale: '撤回申请',
  review_after_sale: '审核',
  initiate_refund: '发起退款',
  receive_goods: '登记收货',
  query_refund: '查询退款',
  confirm_refund: '确认退款',
}

/** 售后动作 → 中文文案；未知动作原样返回，便于发现契约漂移。 */
export function afterSaleActionText(action: string): string {
  return pick(AFTER_SALE_ACTION_TEXT, action)
}

/** 把 409 顶层 `allowed_actions` 拼成可读提示；为空时返回空字符串。 */
export function afterSaleActionsHint(actions: string[] | undefined): string {
  if (actions === undefined || actions.length === 0) return ''
  return actions.map((action) => afterSaleActionText(action)).join('、')
}

/**
 * 动作是否可执行：响应带 `allowed_actions` 时只看该数组（后端为准）；
 * 缺失时仅撤回回退到状态门禁 `canWithdrawAfterSale`，其他动作保守返回 false。
 */
export function canPerformAfterSaleAction(afterSale: AfterSale, action: string): boolean {
  if (afterSale.allowed_actions !== undefined) {
    return afterSale.allowed_actions.indexOf(action) >= 0
  }
  if (action === 'withdraw_after_sale') return canWithdrawAfterSale(afterSale.status)
  return false
}

/** 售后单申请退款合计（分）。 */
export function afterSaleRefundTotalCent(afterSale: AfterSale): number {
  return afterSale.items.reduce((sum, item) => sum + item.refund_cent, 0)
}

// ---------- 进度步骤 ----------

export type AfterSaleStepState = 'done' | 'current' | 'pending' | 'failed' | 'skipped'

export interface AfterSaleStep {
  key: string
  label: string
  state: AfterSaleStepState
  /** 该步骤发生时间（ISO）；售后响应未提供的步骤为 null。 */
  at: string | null
}

interface StepCursor {
  key: string
  /** 整个流程是否已收口（`closed`）。 */
  finished: boolean
  /** 审核被驳回 / 客户撤回：停在当前步骤并把后续步骤标记为跳过。 */
  failed: boolean
}

function stepCursor(status: string, kind: string): StepCursor {
  switch (status) {
    case 'pending_review':
      return { key: 'review', finished: false, failed: false }
    case 'approved':
      // 审核通过：`refund_only` 直接待退款，`return_refund` 待寄回。
      return { key: kind === 'return_refund' ? 'goods' : 'refund', finished: false, failed: false }
    case 'awaiting_goods':
      return { key: 'goods', finished: false, failed: false }
    case 'refund_pending':
    case 'refunding':
      return { key: 'refund', finished: false, failed: false }
    case 'refunded':
      return { key: 'done', finished: false, failed: false }
    case 'closed':
      return { key: 'done', finished: true, failed: false }
    case 'rejected':
      return { key: 'review', finished: true, failed: true }
    case 'cancelled':
      return { key: 'submitted', finished: true, failed: true }
    default:
      return { key: 'submitted', finished: false, failed: false }
  }
}

/**
 * 状态时间线：提交申请 → 审核 →（退货退款：寄回与收货）→ 退款 → 完成。
 * 状态只来自后端字段，不按时间戳推断；响应未提供的时间一律为 null。
 */
export function afterSaleProgress(afterSale: AfterSale): AfterSaleStep[] {
  const definitions: Array<{ key: string; label: string; at: string | null }> = [
    { key: 'submitted', label: '提交申请', at: afterSale.created_at },
    { key: 'review', label: '审核', at: afterSale.reviewed_at },
  ]
  if (afterSale.kind === 'return_refund') {
    definitions.push({ key: 'goods', label: '寄回与收货', at: afterSale.received_at })
  }
  definitions.push({ key: 'refund', label: '退款', at: null })
  definitions.push({ key: 'done', label: '完成', at: afterSale.closed_at })

  const cursor = stepCursor(afterSale.status, afterSale.kind)
  const currentIndex = definitions.findIndex((step) => step.key === cursor.key)
  return definitions.map((step, index) => {
    let state: AfterSaleStepState
    if (cursor.failed) {
      // 驳回/撤回：到达的那一步标失败（或撤回时停在提交），其余跳过。
      state = index < currentIndex ? 'done' : index === currentIndex ? (afterSale.status === 'cancelled' ? 'done' : 'failed') : 'skipped'
    } else if (index < currentIndex) {
      state = 'done'
    } else if (index === currentIndex) {
      state = cursor.finished ? 'done' : 'current'
    } else {
      state = 'pending'
    }
    return { key: step.key, label: step.label, state, at: step.at }
  })
}

// ---------- 可退量 / 可退额 ----------

export interface OccupiedAmount {
  qty: number
  refund_cent: number
}

/**
 * 按订单行汇总「处理中」售后占用的可退量/可退额（`pending_review` 不占量）。
 * 调用方按 `order_no` 过滤售后列表后传入；函数内仍按订单号再筛一次，避免混入其他订单。
 * 后端在审核通过时会在订单锁内再复核一次，前端只是预校验。
 */
export function occupiedByOrderItem(
  afterSales: AfterSale[],
  orderNo: string,
): Record<number, OccupiedAmount> {
  const occupied: Record<number, OccupiedAmount> = {}
  afterSales.forEach((afterSale) => {
    if (afterSale.order_no !== orderNo) return
    if (OCCUPYING_STATUSES.indexOf(afterSale.status) < 0) return
    afterSale.items.forEach((item) => {
      const current = occupied[item.order_item_id]
      occupied[item.order_item_id] = {
        qty: (current === undefined ? 0 : current.qty) + item.qty,
        refund_cent: (current === undefined ? 0 : current.refund_cent) + item.refund_cent,
      }
    })
  })
  return occupied
}

/** 可申请数量：订单行数量 − 已退量 − 处理中占用，最小为 0。 */
export function availableQty(line: OrderItem, occupied?: OccupiedAmount): number {
  const used = occupied === undefined ? 0 : occupied.qty
  return Math.max(line.qty - line.returned_qty - used, 0)
}

/** 可退金额（分）：行净额 − 已退额 − 处理中占用，最小为 0。 */
export function availableAmountCent(line: OrderItem, occupied?: OccupiedAmount): number {
  const used = occupied === undefined ? 0 : occupied.refund_cent
  return Math.max(line.net_amount_cent - line.refunded_cent - used, 0)
}

// ---------- 表单校验 ----------

export interface AfterSaleDraftItem {
  order_item_id: number
  qty: number
  refund_cent: number
}

export interface AfterSaleDraft {
  kind: AfterSaleKind
  reason: string
  description: string
  proof_file_ids: number[]
  items: AfterSaleDraftItem[]
}

/** 字段级问题，`field` 与后端 422 `details[].field` 同名，便于统一映射到控件。 */
export interface FieldIssue {
  field: string
  reason: string
}

/**
 * 提交前校验。字段名与后端一致（`reason` / `description` / `items` / `proof_file_ids` /
 * `items[i].qty` / `items[i].refund_cent` / `items[i].order_item_id`）。
 * 退款金额与后端/契约同口径 `>= 0`（0 元行允许，如赠品/仅退货不退款）；数量的 `>= 1` 亦与后端一致。
 * 可退量/可退额按「已退 + 处理中占用」扣减。
 */
export function validateAfterSaleDraft(
  draft: AfterSaleDraft,
  lines: OrderItem[],
  occupied: Record<number, OccupiedAmount> = {},
): FieldIssue[] {
  const issues: FieldIssue[] = []
  if (!isAfterSaleKind(draft.kind)) {
    issues.push({ field: 'kind', reason: '售后类型只能是仅退款 / 退货退款' })
  }

  const reason = draft.reason.trim()
  if (reason === '') {
    issues.push({ field: 'reason', reason: '售后原因不能为空' })
  } else if (reason.length > REASON_MAX_LENGTH) {
    issues.push({ field: 'reason', reason: `售后原因不能超过 ${REASON_MAX_LENGTH} 字` })
  }
  if (draft.description.length > DESCRIPTION_MAX_LENGTH) {
    issues.push({ field: 'description', reason: `售后说明不能超过 ${DESCRIPTION_MAX_LENGTH} 字` })
  }

  if (draft.items.length === 0) {
    issues.push({ field: 'items', reason: '售后明细不能为空' })
  }

  const seen: number[] = []
  draft.items.forEach((item, index) => {
    const line = lines.find((candidate) => candidate.order_item_id === item.order_item_id)
    if (line === undefined) {
      issues.push({ field: `items[${index}].order_item_id`, reason: '订单行不存在' })
    } else if (seen.indexOf(item.order_item_id) >= 0) {
      issues.push({ field: `items[${index}].order_item_id`, reason: '同一订单行不得重复上报' })
    } else {
      seen.push(item.order_item_id)
    }

    if (!Number.isSafeInteger(item.qty) || item.qty < 1) {
      issues.push({ field: `items[${index}].qty`, reason: '售后数量必须大于 0' })
    } else if (line !== undefined) {
      const available = availableQty(line, occupied[item.order_item_id])
      if (item.qty > available) {
        issues.push({
          field: `items[${index}].qty`,
          reason: `申请数量 ${item.qty} 超过可申请数量 ${available}`,
        })
      }
    }

    // 与后端/契约同口径 `>= 1`（至少 1 分）：0 元/负数/非整数都拒绝，提交时后端 422 同字段。
    if (!Number.isSafeInteger(item.refund_cent) || item.refund_cent < 1) {
      issues.push({ field: `items[${index}].refund_cent`, reason: '退款金额必须大于 0（至少 1 分）' })
    } else if (line !== undefined) {
      const available = availableAmountCent(line, occupied[item.order_item_id])
      if (item.refund_cent > available) {
        issues.push({
          field: `items[${index}].refund_cent`,
          reason: `申请退款 ¥${fenToYuan(item.refund_cent)} 超过可退金额 ¥${fenToYuan(available)}`,
        })
      }
    }
  })

  if (draft.proof_file_ids.some((id) => !Number.isSafeInteger(id) || id <= 0)) {
    issues.push({ field: 'proof_file_ids', reason: '举证文件 id 必须为正数' })
  }

  return issues
}

/** 把后端 422 的 `details[]` 按 `field` 归到明细行下标（`items[i].xxx` → `i`）。 */
export function detailItemIndex(field: string): number | null {
  const matched = /^items\[(\d+)\]/.exec(field)
  if (matched === null) return null
  const index = Number(matched[1])
  return Number.isSafeInteger(index) ? index : null
}

// ---------- 幂等键 ----------

/** 同一次业务动作（重复点击、网络/5xx 重试）复用同一把键；没有键时才新生成。 */
export function nextSubmitKey(current: string, create: () => string): string {
  return current !== '' ? current : create()
}

/**
 * 失败后是否保留幂等键：网络异常（0）、限频（429）与 5xx 保留，重试重放首次结果；
 * 其余（403 业务拒绝、409 状态冲突/键复用、422 参数错误等）换新键，避免用旧参数重放。
 */
export function keepIdempotencyKey(status: number): boolean {
  return status === 0 || status === 429 || status >= 500
}

export function idempotencyKeyAfterFailure(current: string, status: number): string {
  return keepIdempotencyKey(status) ? current : ''
}

// ---------- 举证文件 ----------

/** 按魔数识别图片类型（后端会复核内容与声明类型是否一致）。 */
export function detectImageMime(bytes: Uint8Array): UploadMime | null {
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return 'image/jpeg'
  }
  if (
    bytes.length >= 8 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47 &&
    bytes[4] === 0x0d &&
    bytes[5] === 0x0a &&
    bytes[6] === 0x1a &&
    bytes[7] === 0x0a
  ) {
    return 'image/png'
  }
  return null
}

/** 空文件与超过 5 MiB 的文件后端一律 422，这里先拦掉。 */
export function isUploadSizeAllowed(size: number): boolean {
  return Number.isSafeInteger(size) && size > 0 && size <= MAX_UPLOAD_BYTES
}

// ---------- 订单侧入口 ----------

function parseTime(value: string | null | undefined): number | null {
  if (value === null || value === undefined || value === '') return null
  const parsed = Date.parse(value)
  return Number.isNaN(parsed) ? null : parsed
}

/**
 * 客户自助申请售后的入口条件（后端 `create` 的客户分支）：
 * 订单已签收完成、存在签收时间，且当前时间未超过 `after_sale_deadline_at`。
 */
export function canApplyAfterSale(order: Order, now: Date): boolean {
  if (order.status !== 'completed') return false
  const delivery = order.delivery
  if (delivery === null || delivery === undefined) return false
  if (parseTime(delivery.signed_at) === null) return false
  const deadline = parseTime(order.after_sale_deadline_at)
  if (deadline === null) return false
  return now.getTime() <= deadline
}

/** 入口不可用时的说明；可用时返回空字符串。 */
export function afterSaleEntryHint(order: Order, now: Date): string {
  if (canApplyAfterSale(order, now)) return ''
  if (order.status !== 'completed') return '订单签收完成后才能申请售后'
  const delivery = order.delivery
  if (delivery === null || delivery === undefined || parseTime(delivery.signed_at) === null) {
    return '订单签收后才能申请售后'
  }
  return '已超过售后时限'
}
