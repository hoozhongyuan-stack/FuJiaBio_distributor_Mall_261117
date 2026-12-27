/**
 * 展示格式化：时间与各类状态文案。
 *
 * 状态文案只做「后端枚举 → 中文」的映射，不推断状态；后端给的枚举之外一律原样显示，
 * 便于发现契约漂移。
 */

import { fenToYuan } from './money'

const CUSTOMER_STATUS_TEXT: Record<string, string> = {
  pending_payment: '待付款',
  pending_shipment: '待发货',
  shipping: '配送中',
  completed: '已完成',
  cancelled: '已取消',
}

const ORDER_STATUS_TEXT: Record<string, string> = {
  pending_payment: '待付款',
  pending_print: '待打印',
  pending_outbound: '待出库',
  pending_assign: '待分配配送',
  pending_grab: '待抢单',
  pending_delivery: '待配送',
  delivering: '配送中',
  completed: '已完成',
  cancelled: '已取消',
  closed: '已关闭',
}

const PAYMENT_METHOD_TEXT: Record<string, string> = {
  online: '在线支付',
  cod: '货到付款',
}

const CHANNEL_TEXT: Record<string, string> = {
  self: '客户下单',
  assisted: '代客下单',
}

const PRICE_SOURCE_TEXT: Record<string, string> = {
  customer: '客户专属价',
  level_fixed: '等级固定价',
  level_discount: '等级折扣价',
  base: '基础价',
}

const SLOT_TEXT: Record<string, string> = {
  am: '上午',
  pm: '下午',
}

const PAYMENT_STATUS_TEXT: Record<string, string> = {
  created: '待支付',
  pending: '支付确认中',
  succeeded: '支付成功',
  failed: '支付失败',
  unknown: '支付结果未知',
  closed: '已关闭',
}

const COUPON_STATUS_TEXT: Record<string, string> = {
  available: '可用',
  occupied: '已占用',
  used: '已使用',
  void: '已作废',
  expired: '已过期',
}

const IDENTITY_KIND_TEXT: Record<string, string> = {
  customer: '客户',
  salesperson: '业务员',
  courier: '配送员',
  staff: '员工',
}

const CUSTOMER_PROFILE_STATUS_TEXT: Record<string, string> = {
  pending: '待审核',
  approved: '已通过',
  rejected: '已驳回',
  disabled: '已停用',
}

function pick(map: Record<string, string>, key: string): string {
  const text = map[key]
  return text === undefined ? key : text
}

export function customerStatusText(status: string): string {
  return pick(CUSTOMER_STATUS_TEXT, status)
}

/**
 * 订单状态 → 六语义色 class 后缀（色 + 文案，色不单独承载信息）。
 * 见规范 §1.5：待付款 / 待发货 / 配送中 / 已完成 / 已取消 / 异常。
 */
export function customerStatusTone(status: string): string {
  switch (status) {
    case 'pending_payment':
      return 'pending-payment'
    case 'pending_shipment':
    case 'pending_print':
    case 'pending_outbound':
      return 'to-ship'
    case 'shipping':
    case 'pending_assign':
    case 'pending_grab':
    case 'pending_delivery':
    case 'delivering':
      return 'delivering'
    case 'completed':
      return 'completed'
    case 'cancelled':
    case 'closed':
      return 'cancelled'
    default:
      return 'exception'
  }
}

export function orderStatusText(status: string): string {
  return pick(ORDER_STATUS_TEXT, status)
}

export function paymentMethodText(method: string): string {
  return pick(PAYMENT_METHOD_TEXT, method)
}

export function channelText(channel: string): string {
  return pick(CHANNEL_TEXT, channel)
}

export function priceSourceText(source: string): string {
  return pick(PRICE_SOURCE_TEXT, source)
}

export function slotText(slot: string | null | undefined): string {
  if (slot === null || slot === undefined || slot === '') return '不限'
  return pick(SLOT_TEXT, slot)
}

export function paymentStatusText(status: string): string {
  return pick(PAYMENT_STATUS_TEXT, status)
}

export function couponStatusText(status: string): string {
  return pick(COUPON_STATUS_TEXT, status)
}

/** 主状态与客户侧派生状态共用：先按客户侧 5 态查，再按主状态查，都没有则原样显示。 */
export function statusText(status: string): string {
  const customer = CUSTOMER_STATUS_TEXT[status]
  if (customer !== undefined) return customer
  const order = ORDER_STATUS_TEXT[status]
  return order === undefined ? status : order
}

export function identityKindText(kind: string): string {
  return pick(IDENTITY_KIND_TEXT, kind)
}

export function customerProfileStatusText(status: string): string {
  return pick(CUSTOMER_PROFILE_STATUS_TEXT, status)
}

const DELIVERY_TASK_STATUS_TEXT: Record<string, string> = {
  pending_assign: '待分配',
  pending_grab: '待抢单',
  pending_delivery: '待配送',
  delivering: '配送中',
  completed: '已签收',
  cancelled: '已取消',
}

const TRANSFER_STATUS_TEXT: Record<string, string> = {
  pending: '待确认',
  accepted: '已接受',
  rejected: '已拒绝',
  withdrawn: '已撤回',
  expired: '已失效',
}

const PAY_CHANNEL_TEXT: Record<string, string> = {
  cash: '现金',
  wechat: '微信',
  bank: '银行转账',
}

export function deliveryTaskStatusText(status: string): string {
  return pick(DELIVERY_TASK_STATUS_TEXT, status)
}

const DELIVERY_TASK_ACTION_TEXT: Record<string, string> = {
  publish: '发布抢单',
  unpublish: '撤销发布',
  assign: '派单',
  grab: '抢单',
  start: '开始配送',
  transfer: '转单',
  reject: '异常/拒收',
  sign: '签收',
}

/** 动作枚举 → 中文（409 顶层 allowed_actions 展示用，避免把英文枚举直接拼给用户）。 */
export function deliveryTaskActionText(action: string): string {
  return pick(DELIVERY_TASK_ACTION_TEXT, action)
}

/**
 * 配送任务状态 → 六语义色 class 后缀（色 + 文案，色不单独承载信息）。
 * 配送中覆盖 pending_assign / pending_grab / pending_delivery / delivering。
 */
export function deliveryTaskStatusTone(status: string): string {
  switch (status) {
    case 'pending_assign':
    case 'pending_grab':
    case 'pending_delivery':
    case 'delivering':
      return 'delivering'
    case 'completed':
      return 'completed'
    case 'cancelled':
      return 'cancelled'
    default:
      return 'exception'
  }
}

export function transferStatusText(status: string): string {
  return pick(TRANSFER_STATUS_TEXT, status)
}

const COMMISSION_KIND_TEXT: Record<string, string> = {
  none: '不计提',
  fixed: '固定金额',
  ratio: '按比例',
}

export function commissionKindText(kind: string): string {
  return pick(COMMISSION_KIND_TEXT, kind)
}

export function payChannelText(channel: string | null | undefined): string {
  if (channel === null || channel === undefined || channel === '') return '—'
  return pick(PAY_CHANNEL_TEXT, channel)
}

/** 配送员端计费说明：未配置单位配送费时明确显示 0 元，不按箱折算（C14）。 */
export function deliveryFeeText(cent: number, configured: boolean): string {
  if (!configured) return '未配置（0.00）'
  return fenToYuan(cent)
}

function pad2(value: number): string {
  return value.toString().padStart(2, '0')
}

/** ISO 时间 → `2026-12-18 14:05`；空值显示 `—`，无法解析时原样返回。 */
export function formatDateTime(value: string | null | undefined): string {
  if (value === null || value === undefined || value === '') return '—'
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return value
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(
    date.getMinutes(),
  )}`
}

/** 优惠券门槛文案：0 表示无门槛。 */
export function thresholdText(thresholdCent: number | null | undefined): string {
  if (thresholdCent === null || thresholdCent === undefined || thresholdCent <= 0) return '无门槛'
  return `满 ${fenToYuan(thresholdCent)} 元可用`
}
