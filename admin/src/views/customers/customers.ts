/**
 * PC 后台客户模块纯逻辑（客户管理 / 注册审核 / 客户等级）：
 * 状态与支付方式文案、折扣折数解析、表单校验与错误映射；不依赖 DOM，便于单测。
 *
 * 口径：客户等级与商品等级价共用 `customer_levels`；客户专属价见 `customerPrices.ts` / `CustomerPricePanel.vue`。
 */

import { ApiError } from '@/api/http'
import type { AdminCustomerStatus, CustomerLevel, CustomerSummary } from '@/api/types'

export const CUSTOMER_STATUS_LABELS: Record<AdminCustomerStatus, string> = {
  pending: '待审核',
  approved: '已通过',
  rejected: '已驳回',
  disabled: '已停用',
}

export function customerStatusLabel(status: string | null | undefined): string {
  if (!status) return '—'
  return CUSTOMER_STATUS_LABELS[status as AdminCustomerStatus] ?? status
}

export function customerStatusTagType(
  status: string | null | undefined,
): 'success' | 'warning' | 'danger' | 'info' {
  switch (status) {
    case 'approved':
      return 'success'
    case 'pending':
      return 'warning'
    case 'rejected':
      return 'danger'
    case 'disabled':
      return 'info'
    default:
      return 'info'
  }
}

export function accountStatusText(status: string | null | undefined): string {
  if (status === 'approved') return '正常'
  if (status === 'disabled') return '已停用'
  return customerStatusLabel(status)
}

/** 客户管理账号状态筛选：只给正常/已停用；待审核与已驳回只在注册审核页处理。 */
export const ACCOUNT_STATUS_FILTERS = [
  { value: 'approved', label: '正常' },
  { value: 'disabled', label: '已停用' },
] as const

/** 支付方式展示：cod=货到付款，online=在线支付；空集提示暂无可用方式。 */
export function paymentMethodsText(methods: string[] | null | undefined): string {
  if (!methods || methods.length === 0) return '暂无可用方式'
  const labels: Record<string, string> = { cod: '货到付款', online: '在线支付' }
  return methods.map((method) => labels[method] ?? method).join('、')
}

/** 折扣（折）解析为 bps：9.5 折 → 950，10 折 → 1000；非法返回 null（整数运算，不引入浮点）。 */
export function parseDiscountBps(raw: string): number | null {
  const text = raw.trim()
  if (!/^\d{1,2}(\.\d{1,2})?$/.test(text)) return null
  const [whole, fraction = ''] = text.split('.')
  const wholeValue = Number(whole)
  const fracValue = Number(fraction.padEnd(2, '0'))
  const bps = wholeValue * 100 + fracValue
  if (!Number.isInteger(bps) || bps <= 0 || bps > 1000) return null
  return bps
}

/** bps → 折数展示：1000 → 不打折（10 折）；900 → 9 折；950 → 9.5 折。 */
export function discountText(bps: number): string {
  if (bps === 1000) return '不打折（10 折）'
  const whole = Math.trunc(bps / 100)
  const frac = bps % 100
  const text = frac === 0 ? String(whole) : `${whole}.${String(frac).padStart(2, '0').replace(/0$/, '')}`
  return `${text} 折`
}

/** bps → 表单输入值（9.5 / 10）。 */
export function discountInputValue(bps: number): string {
  const whole = Math.trunc(bps / 100)
  const frac = bps % 100
  if (frac === 0) return String(whole)
  return `${whole}.${String(frac).padStart(2, '0').replace(/0$/, '')}`
}

export function formatDateTime(value: string | null | undefined): string {
  if (!value) return '—'
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return value
  return date.toLocaleString('zh-CN', { hour12: false })
}

export interface ReviewFormState {
  decision: 'approve' | 'reject'
  levelId: number | null
  paymentMethods: string[]
  rejectReason: string
}

export interface FieldIssue {
  field: string
  reason: string
}

/** 审核表单校验：通过与驳回各自必填项（422 由后端最终判定）。 */
export function reviewFormIssues(form: ReviewFormState): FieldIssue[] {
  const issues: FieldIssue[] = []
  if (form.decision === 'approve') {
    if (!form.levelId || !Number.isInteger(form.levelId) || form.levelId <= 0) {
      issues.push({ field: 'level_id', reason: '审核通过必须指定客户等级' })
    }
    if (form.paymentMethods.length === 0) {
      issues.push({ field: 'payment_methods', reason: '至少选择一种支付方式' })
    }
  } else if (!form.rejectReason.trim()) {
    issues.push({ field: 'reject_reason', reason: '驳回必须填写原因' })
  }
  return issues
}

export interface LevelFormState {
  name: string
  discount: string
  sortNo: string
}

/** 等级表单校验：名称非空、折扣 0<折≤10 最多两位小数、排序 0..99999。 */
export function levelFormIssues(form: LevelFormState): FieldIssue[] {
  const issues: FieldIssue[] = []
  if (!form.name.trim()) issues.push({ field: 'name', reason: '等级名称不能为空' })
  if (parseDiscountBps(form.discount) === null) {
    issues.push({ field: 'discount_bps', reason: '折扣须大于 0 且不超过 10，最多两位小数' })
  }
  if (!/^\d{1,5}$/.test(form.sortNo.trim())) {
    issues.push({ field: 'sort_no', reason: '排序须为 0 至 99999 的整数' })
  }
  return issues
}

export function levelPayload(
  form: LevelFormState,
  active: boolean,
  levelId?: number,
): {
  level_id?: number
  name: string
  discount_bps: number
  sort_no: number
  active: boolean
} {
  return {
    ...(levelId ? { level_id: levelId } : {}),
    name: form.name.trim(),
    discount_bps: parseDiscountBps(form.discount) ?? 1000,
    sort_no: Number(form.sortNo.trim() || '0'),
    active,
  }
}

/** 可分配给客户的等级（启用）；客户等级页用全部等级。 */
export function assignableLevels(levels: CustomerLevel[]): CustomerLevel[] {
  return levels.filter((level) => level.active)
}

/** 客户基础资料表单校验。 */
export function profileFormIssues(form: {
  companyName: string
  contactName: string
  phone: string
}): FieldIssue[] {
  const issues: FieldIssue[] = []
  if (!form.companyName.trim()) issues.push({ field: 'company_name', reason: '公司名称不能为空' })
  if (!form.contactName.trim()) issues.push({ field: 'contact_name', reason: '联系人不能为空' })
  const phone = form.phone.trim()
  if (phone.length < 6 || !/^\d+$/.test(phone)) {
    issues.push({ field: 'phone', reason: '手机号必须是数字' })
  }
  return issues
}

/** 把 422 `details` 映射成字段错误表；其它错误返回空对象。 */
export function fieldErrorsOf(error: unknown): Record<string, string> {
  const out: Record<string, string> = {}
  if (error instanceof ApiError && error.status === 422) {
    for (const item of error.details) out[item.field] = item.reason
  }
  return out
}

/** 列表行展示：所属业务员。 */
export function salespersonText(row: Pick<CustomerSummary, 'salesperson_id'>): string {
  return row.salesperson_id ? `#${row.salesperson_id}` : '未分配'
}

/** 账号操作可用性：仅已通过/已停用客户可启停或调等级；待审核/已驳回只在注册审核页处理。 */
export function accountActionable(status: string | null | undefined): boolean {
  return status === 'approved' || status === 'disabled'
}

/** 批量变更归属仅支持已通过客户（停用客户在 openBatchTransfer 中过滤掉）。 */
export function selectableForBulk(status: string | null | undefined): boolean {
  return status === 'approved'
}

/**
 * 客户详情/写操作的错误文案：后端越权与不存在统一 404，
 * 不能直接把「资源不存在」透给用户（看起来像被删）；403 才是缺少授权项。
 */
export function describeCustomerActionError(error: unknown): string {
  if (error instanceof ApiError) {
    if (error.status === 404) return '客户不存在或已不在你的范围（可刷新列表确认）'
    if (error.status === 403) return '无权操作该客户（缺少所需授权项）'
    return `${error.message}（${error.code}）`
  }
  return error instanceof Error ? error.message : '请求失败，请稍后重试'
}

/** 支付方式可选项（与后端闭集 cod/online 对齐）。 */
export const PAYMENT_METHOD_OPTIONS = [
  { value: 'cod', label: '货到付款' },
  { value: 'online', label: '在线支付' },
] as const

/** 批量设置支付方式时的默认勾选：取所选客户现有支付方式的交集。 */
export function commonPaymentMethods(rows: { payment_methods: string[] }[]): string[] {
  if (rows.length === 0) return []
  const first = rows[0]?.payment_methods ?? []
  return PAYMENT_METHOD_OPTIONS.map((option) => option.value).filter(
    (method) =>
      first.includes(method) &&
      rows.every((row) => row.payment_methods.includes(method)),
  )
}

/** 正整数 id 文本解析（交接目标业务员 id 等）；非法返回 null。 */
export function positiveIdText(raw: string): number | null {
  const text = raw.trim()
  if (!/^\d+$/.test(text)) return null
  const value = Number(text)
  return Number.isSafeInteger(value) && value > 0 ? value : null
}

/** 批量单条操作结果摘要：成功 N 条 + 失败原因（最多列前 3 条，避免提示过长）。 */
export function batchOutcomeSummary(
  outcomes: { label: string; ok: boolean; message?: string }[],
): { okCount: number; failures: string[]; text: string } {
  const okCount = outcomes.filter((item) => item.ok).length
  const failures = outcomes
    .filter((item) => !item.ok)
    .map((item) => `${item.label}：${item.message ?? '操作失败'}`)
  if (failures.length === 0) {
    return { okCount, failures, text: `已处理 ${okCount} 个客户` }
  }
  const shown = failures.slice(0, 3)
  const more = failures.length > shown.length ? ` 等 ${failures.length} 条失败` : ''
  return {
    okCount,
    failures,
    text: `成功 ${okCount} 条，失败 ${failures.length} 条：${shown.join('；')}${more}`,
  }
}
