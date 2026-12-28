/**
 * 状态与字段的展示口径（枚举 → 中文文案）。
 *
 * 只做映射，不推断状态：客户侧 5 态一律取后端 `customer_status`，
 * 主状态取 `status`；两边都不得在前端拼装或回跳（AGENTS.md 前端约定）。
 */

/** 客户侧 5 态。 */
export type CustomerStatus =
  | 'pending_payment'
  | 'pending_shipment'
  | 'shipping'
  | 'completed'
  | 'cancelled'

/** 主状态（后台可见）。 */
export type OrderStatus =
  | 'pending_payment'
  | 'pending_print'
  | 'pending_outbound'
  | 'pending_assign'
  | 'pending_grab'
  | 'pending_delivery'
  | 'delivering'
  | 'completed'
  | 'cancelled'
  | 'closed'

const CUSTOMER_STATUS_LABELS: Record<CustomerStatus, string> = {
  pending_payment: '待付款',
  pending_shipment: '待发货',
  shipping: '配送中',
  completed: '已完成',
  cancelled: '已取消',
}

const ORDER_STATUS_LABELS: Record<OrderStatus, string> = {
  pending_payment: '待付款',
  pending_print: '待打印',
  pending_outbound: '待出库',
  pending_assign: '待派单',
  pending_grab: '待抢单',
  pending_delivery: '待配送',
  delivering: '配送中',
  completed: '已完成',
  cancelled: '已取消',
  closed: '已关闭',
}

/** Element Plus 标签色：只影响观感，不影响状态判定。 */
const ORDER_STATUS_TYPES: Record<OrderStatus, 'success' | 'info' | 'warning' | 'danger' | 'primary'> = {
  pending_payment: 'warning',
  pending_print: 'primary',
  pending_outbound: 'primary',
  pending_assign: 'primary',
  pending_grab: 'primary',
  pending_delivery: 'primary',
  delivering: 'primary',
  completed: 'success',
  cancelled: 'info',
  closed: 'info',
}

const PAYMENT_METHOD_LABELS: Record<string, string> = {
  online: '在线支付',
  cod: '货到付款',
}

const PRICE_SOURCE_LABELS: Record<string, string> = {
  customer: '客户专属价',
  level_fixed: '等级指定价',
  level_discount: '等级折扣价',
  base: '基础价',
}

const CHANNEL_LABELS: Record<string, string> = {
  self: '客户自购',
  assisted: '业务员代客',
}

/** 未知枚举返回原值，避免把后端新增状态显示成空白。 */
export function customerStatusLabel(status: string): string {
  return CUSTOMER_STATUS_LABELS[status as CustomerStatus] ?? status
}

export function orderStatusLabel(status: string): string {
  return ORDER_STATUS_LABELS[status as OrderStatus] ?? status
}

export function orderStatusType(
  status: string,
): 'success' | 'info' | 'warning' | 'danger' | 'primary' {
  return ORDER_STATUS_TYPES[status as OrderStatus] ?? 'info'
}

export function paymentMethodLabel(method: string): string {
  return PAYMENT_METHOD_LABELS[method] ?? method
}

export function priceSourceLabel(source: string | null | undefined): string {
  if (!source) return '—'
  return PRICE_SOURCE_LABELS[source] ?? source
}

export function channelLabel(channel: string): string {
  return CHANNEL_LABELS[channel] ?? channel
}

/** 券配置状态。 */
export function couponStatusLabel(status: string): string {
  const labels: Record<string, string> = {
    draft: '草稿',
    active: '启用中',
    paused: '已暂停',
    ended: '已结束',
  }
  return labels[status] ?? status
}

/** 券类型。 */
export function couponKindLabel(kind: string): string {
  const labels: Record<string, string> = {
    threshold: '满减',
    no_threshold: '无门槛',
  }
  return labels[kind] ?? kind
}

type TagType = 'success' | 'info' | 'warning' | 'danger' | 'primary'

const TASK_STATUS_LABELS: Record<string, string> = {
  pending_assign: '待分配',
  pending_grab: '待抢单',
  pending_delivery: '待配送',
  delivering: '配送中',
  completed: '已签收',
  cancelled: '已取消',
}

const TASK_STATUS_TYPES: Record<string, TagType> = {
  pending_assign: 'primary',
  pending_grab: 'warning',
  pending_delivery: 'primary',
  delivering: 'primary',
  completed: 'success',
  cancelled: 'info',
}

export function taskStatusLabel(status: string): string {
  return TASK_STATUS_LABELS[status] ?? status
}

export function taskStatusType(status: string): TagType {
  return TASK_STATUS_TYPES[status] ?? 'info'
}

const PRINT_STATUS_LABELS: Record<string, string> = {
  pending: '未打印',
  printed: '已打印',
  failed: '失败',
  void: '已作废',
  reprint: '补打',
}

const PRINT_STATUS_TYPES: Record<string, TagType> = {
  pending: 'warning',
  printed: 'success',
  failed: 'danger',
  void: 'info',
  reprint: 'primary',
}

export function printStatusLabel(status: string): string {
  return PRINT_STATUS_LABELS[status] ?? status
}

export function printStatusType(status: string): TagType {
  return PRINT_STATUS_TYPES[status] ?? 'info'
}

const RECEIPT_STATUS_LABELS: Record<string, string> = {
  pending: '待交回',
  partial: '部分交回',
  received: '已收齐',
  missing: '缺联',
}

const RECEIPT_STATUS_TYPES: Record<string, TagType> = {
  pending: 'warning',
  partial: 'primary',
  received: 'success',
  missing: 'danger',
}

export function receiptStatusLabel(status: string): string {
  return RECEIPT_STATUS_LABELS[status] ?? status
}

export function receiptStatusType(status: string): TagType {
  return RECEIPT_STATUS_TYPES[status] ?? 'info'
}

const COLLECTION_STATUS_LABELS: Record<string, string> = {
  pending: '待代收',
  partial: '部分上交',
  cleared: '已交清',
}

const COLLECTION_STATUS_TYPES: Record<string, TagType> = {
  pending: 'warning',
  partial: 'primary',
  cleared: 'success',
}

export function collectionStatusLabel(status: string): string {
  return COLLECTION_STATUS_LABELS[status] ?? status
}

export function collectionStatusType(status: string): TagType {
  return COLLECTION_STATUS_TYPES[status] ?? 'info'
}

export function courierStatusLabel(status: string): string {
  const labels: Record<string, string> = { active: '在用', disabled: '已停用' }
  return labels[status] ?? status
}

export function recoveryStatusLabel(status: string): string {
  const labels: Record<string, string> = { on: '启用', off: '停用' }
  return labels[status] ?? status
}

export function copyKindLabel(kind: string): string {
  const labels: Record<string, string> = {
    finance: '财务联',
    returned: '回单联',
    customer: '客户联',
  }
  return labels[kind] ?? kind
}

export function transferStatusLabel(status: string): string {
  const labels: Record<string, string> = {
    pending: '待确认',
    accepted: '已接受',
    rejected: '已拒绝',
    withdrawn: '已撤回',
    expired: '已失效',
  }
  return labels[status] ?? status
}

export function initiatedByLabel(value: string | undefined): string {
  if (value === 'staff') return '后台'
  if (value === 'courier') return '配送员'
  return value ?? '—'
}

export function payChannelLabel(channel: string | null | undefined): string {
  if (!channel) return '—'
  const labels: Record<string, string> = { cash: '现金', wechat: '微信', bank: '银行转账' }
  return labels[channel] ?? channel
}

export function expectedSlotLabel(slot: string | null | undefined): string {
  if (slot === 'am') return '上午'
  if (slot === 'pm') return '下午'
  return '不限'
}
