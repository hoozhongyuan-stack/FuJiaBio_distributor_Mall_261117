/**
 * 错误展示的统一口径：
 * - 409 冲突只读响应体**顶层** `current_status` 与 `allowed_actions`，用中文业务话术提示；
 * - 422 字段级错误把字段名换成中文标签；
 * - 技术细节（错误码 / 请求号）只放进折叠详情，不拼在主文案里。
 */

import { ApiError } from '@/api/http'
import type { FieldError } from '@/api/http'

export interface ConflictInfo {
  currentStatus?: string
  allowedActions: string[]
  message: string
}

const STATUS_LABELS: Record<string, string> = {
  in_use: '仍被使用',
  processing: '处理中',
  exists: '已存在',
  draft: '草稿',
  published: '已发布',
  archived: '已下线',
  active: '启用中',
  disabled: '已停用',
  pending: '待处理',
  pending_payment: '待付款',
  pending_shipment: '待发货',
  shipping: '配送中',
  completed: '已完成',
  cancelled: '已取消',
  closed: '已关闭',
  approved: '已通过',
  rejected: '已驳回',
  void: '已作废',
  reprint: '补打',
}

const ACTION_LABELS: Record<string, string> = {
  publish: '发布',
  offline: '下线',
  retry: '重试',
  enable: '启用',
  disable: '停用',
  activate: '启用',
  archive: '归档',
  cancel: '取消',
  confirm: '确认',
  withdraw: '撤回',
  edit: '编辑',
  reprint: '补打',
}

const FIELD_LABELS: Record<string, string> = {
  name: '名称',
  code: '编码',
  category_id: '商品分类',
  status: '状态',
  detail_html: '商品详情',
  image_keys: '商品图片',
  skus: '规格与单位',
  parent_id: '上级分类',
  icon_key: '分类图标',
  sort_no: '排序号',
  hidden: '展示状态',
  phone: '手机号',
  region_text: '负责区域',
  remark: '备注',
  permissions: '授权项',
  items: '商品列表',
  group: '设置分组',
  values: '设置内容',
  clear: '清除选项',
  current_password: '当前登录密码',
  notify_url: '支付回调地址',
  wechat_mch_id: '微信商户号',
  cod_enabled: '货到付款开关',
  online_pay_enabled: '在线支付开关',
  min_order_cent: '起送金额',
  pay_timeout_minutes: '关单时长',
  after_sale_days: '售后期',
  auto_confirm_days: '自动确认收货天数',
  cod_reminder_days: '代收未出库提醒天数',
  app_id: '小程序 AppID',
  app_secret: 'AppSecret',
  amap_key: '高德地图 Key',
  amap_security_code: '高德安全密钥',
  title: '标题',
  content_html: '协议正文',
  version_no: '版本号',
  value: '内容',
}

export function fieldLabel(field: string): string {
  return FIELD_LABELS[field] ?? ''
}

/** 把后端原因里的枚举/字段技术词换成中文业务话术（只展示，不改变请求）。 */
export function humanizeReason(reason: string): string {
  const text = reason.trim()
  if (!text) return ''
  const statusMatch = /^status:\s*只支持\s*draft\s*\/\s*on\s*\/\s*off$/i.exec(text)
  if (statusMatch) return '状态只支持草稿、已上架、已下架'
  return text
    .replace(/current_password/g, '当前登录密码')
    .replace(/pending_payment/g, '待付款')
    .replace(/auth_version/g, '登录版本')
    .replace(/draft\s*\/\s*on\s*\/\s*off/g, '草稿 / 已上架 / 已下架')
    .replace(/in_use/g, '仍被使用')
    .replace(/IDEMPOTENCY_KEY_REUSED/g, '重复提交')
}

/** 422 字段错误 → 中文提示（字段名已中文化；原因里已含字段名时不重复前缀）。 */
export function formatFieldErrors(details: FieldError[]): string {
  return details
    .map((item) => {
      const label = fieldLabel(item.field)
      const reason = humanizeReason(item.reason)
      if (!label) return reason
      if (!reason) return label
      return reason.includes(label) ? reason : `${label}：${reason}`
    })
    .filter((text) => text.length > 0)
    .join('；')
}

/** 错误摘要（不含错误码；错误码只放技术详情或页面折叠区）。 */
export function errorSummary(error: ApiError): string {
  const detail = formatFieldErrors(error.details)
  if (detail) return detail
  return humanizeReason(error.message) || '操作失败，请稍后重试'
}

/** 技术详情文本：错误码 + 请求号（折叠区/日志用，不拼在主文案）。 */
export function technicalDetail(error: ApiError): string {
  const parts = [`错误码：${error.code}`]
  if (error.requestId) parts.push(`请求号：${error.requestId}`)
  return parts.join(' · ')
}

export function describeConflict(error: unknown): ConflictInfo | null {
  if (!(error instanceof ApiError) || error.status !== 409) return null
  if (error.code === 'IDEMPOTENCY_KEY_REUSED') {
    return {
      currentStatus: error.currentStatus,
      allowedActions: [],
      message: '提交内容已发生变化，请重新确认后再提交',
    }
  }
  const allowedActions = [...error.allowedActions]
  const actionText = allowedActions
    .map((action) => ACTION_LABELS[action] ?? action)
    .join('、')
  const suffix = actionText ? `，可执行：${actionText}` : ''
  if (!error.currentStatus) {
    return {
      currentStatus: undefined,
      allowedActions,
      message: `当前状态已发生变化，请刷新后重试${suffix}`,
    }
  }
  // 未知状态回显原始值（B5/B6 复用同一口径），不产出无信息量的「已变化」
  const statusLabel = STATUS_LABELS[error.currentStatus] ?? error.currentStatus
  return {
    currentStatus: error.currentStatus,
    allowedActions,
    message: `状态已变为「${statusLabel}」${suffix}`,
  }
}
