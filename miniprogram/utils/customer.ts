/**
 * 客户主流程（注册申请 / 收货地址 / 发票抬头与开票）表单纯校验。
 *
 * 规则对齐后端真实校验（前端只做预校验，最终以后端 422 字段错误为准）：
 * - 注册申请：`company_name/contact_name` 非空，`phone` 为 6–20 位数字（crates/modules/src/customer.rs validate_application）；
 * - 地址：receiver/phone/province/city/district/detail 全部非空；
 * - 发票抬头：`title_type` 为 `personal|company`，抬头名称非空；企业税号必填且 15–20 位数字/大写字母；个人不得填税号。
 * - 金额解析统一走 `yuanToFen`，禁止浮点乘法换元。
 */

import type { AddressInput, InvoiceTitleInput } from './api'
import { yuanToFen } from './money'

export interface FieldIssue {
  field: string
  message: string
}

/** 后端 422 `details[].field` → 用户可读中文字段名（注册/地址/发票/加购等共用）。 */
const FIELD_LABELS: Record<string, string> = {
  company_name: '公司名称',
  store_short_name: '门店简称',
  group_name: '公司分组',
  contact_name: '联系人',
  phone: '手机号',
  receiver: '联系人',
  province: '省份',
  city: '城市',
  district: '区县',
  detail: '详细地址',
  title_type: '抬头类型',
  title_name: '抬头名称',
  tax_no: '纳税人识别号',
  contact_phone: '联系方式',
  amount_cent: '开票金额',
  title_id: '发票抬头',
  sku_unit_id: '规格/单位',
  qty: '数量',
  address_id: '收货地址',
  payment_method: '支付方式',
  expected_slot: '期望时段',
  remark: '备注',
  content: '跟进内容',
  latitude: '纬度',
  longitude: '经度',
  address_text: '拜访地址',
  photo_file_id: '现场照片',
  source: '拍照来源',
  reason: '原因',
  coupon_id: '优惠券',
  order_no: '订单号',
  status: '状态',
  customer_id: '客户',
  salesperson_id: '业务员',
  invite_token: '邀请信息',
}

export function fieldLabel(field: string): string {
  const label = FIELD_LABELS[field]
  return label === undefined ? field : label
}

/** 客户选择页回传结果（拜访/跟进等业务员表单共用）。 */
export interface CustomerPickerSelection {
  customer_id: number
  company_name: string
  contact_name: string
  phone: string
}

const CUSTOMER_PICKER_SELECTION_KEY = 'b2b_customer_picker_selection'

export function writeCustomerPickerSelection(selection: CustomerPickerSelection): void {
  try {
    wx.setStorageSync(CUSTOMER_PICKER_SELECTION_KEY, selection)
  } catch {
    // 本地缓存不可用时忽略
  }
}

/** 读取并消费最近一次客户选择结果（读后即清，避免下一次进入误用旧选择）。 */
export function takeCustomerPickerSelection(): CustomerPickerSelection | null {
  try {
    const stored = wx.getStorageSync(CUSTOMER_PICKER_SELECTION_KEY)
    wx.removeStorageSync(CUSTOMER_PICKER_SELECTION_KEY)
    if (stored === null || typeof stored !== 'object') return null
    const record = stored as Record<string, unknown>
    const customerId = record.customer_id
    if (typeof customerId !== 'number' || customerId <= 0) return null
    return {
      customer_id: customerId,
      company_name: typeof record.company_name === 'string' ? record.company_name : '',
      contact_name: typeof record.contact_name === 'string' ? record.contact_name : '',
      phone: typeof record.phone === 'string' ? record.phone : '',
    }
  } catch {
    return null
  }
}

export interface ApplicationFormInput {
  company_name: string
  store_short_name: string
  contact_name: string
  phone: string
  agreed: boolean
}

export interface AddressFormInput {
  receiver: string
  phone: string
  province: string
  city: string
  district: string
  detail: string
  is_default: boolean
}

export interface InvoiceTitleFormInput {
  title_type: 'personal' | 'company'
  title_name: string
  tax_no: string
  contact_phone: string
}

function trimmed(value: string | null | undefined): string {
  return typeof value === 'string' ? value.trim() : ''
}

/** 6–20 位纯数字电话（与后端申请校验一致；不强制 11 位，因为后端接受 6–20 位）。 */
export function isDigitsPhone(value: string, min = 6, max = 20): boolean {
  const text = trimmed(value)
  return text.length >= min && text.length <= max && /^\d+$/.test(text)
}

export function validateApplicationForm(input: ApplicationFormInput): FieldIssue[] {
  const issues: FieldIssue[] = []
  if (trimmed(input.company_name) === '') {
    issues.push({ field: 'company_name', message: '请填写公司名称' })
  }
  if (trimmed(input.contact_name) === '') {
    issues.push({ field: 'contact_name', message: '请填写联系人' })
  }
  if (!isDigitsPhone(input.phone)) {
    issues.push({ field: 'phone', message: '手机号需为 6–20 位数字' })
  }
  if (!input.agreed) {
    issues.push({ field: 'agreed', message: '请先阅读并勾选注册协议及隐私协议' })
  }
  return issues
}

export interface CustomerProfileFormInput {
  company_name: string
  store_short_name: string
  group_name: string
  contact_name: string
  phone: string
}

/** 业务员编辑客户资料前校验（对齐后端 update_profile：必填 + 手机号 6–20 位数字）。 */
export function validateCustomerProfileForm(input: CustomerProfileFormInput): FieldIssue[] {
  const issues: FieldIssue[] = []
  if (trimmed(input.company_name) === '') {
    issues.push({ field: 'company_name', message: '请填写公司名称' })
  }
  if (trimmed(input.contact_name) === '') {
    issues.push({ field: 'contact_name', message: '请填写联系人' })
  }
  if (!isDigitsPhone(input.phone)) {
    issues.push({ field: 'phone', message: '手机号需为 6–20 位数字' })
  }
  return issues
}

export function toAddressInput(input: AddressFormInput): AddressInput {
  return {
    receiver: trimmed(input.receiver),
    phone: trimmed(input.phone),
    province: trimmed(input.province),
    city: trimmed(input.city),
    district: trimmed(input.district),
    detail: trimmed(input.detail),
    is_default: input.is_default,
  }
}

export function validateAddressForm(input: AddressFormInput): FieldIssue[] {
  const issues: FieldIssue[] = []
  if (trimmed(input.receiver) === '') issues.push({ field: 'receiver', message: '请填写联系人' })
  if (trimmed(input.phone) === '') issues.push({ field: 'phone', message: '请填写联系电话' })
  if (trimmed(input.province) === '') issues.push({ field: 'province', message: '请填写省份' })
  if (trimmed(input.city) === '') issues.push({ field: 'city', message: '请填写城市' })
  if (trimmed(input.district) === '') issues.push({ field: 'district', message: '请填写区县' })
  if (trimmed(input.detail) === '') issues.push({ field: 'detail', message: '请填写详细地址' })
  return issues
}

/** 纳税人识别号归一化：去空白并转大写（与后端一致）。 */
export function normalizeTaxNo(value: string): string {
  return trimmed(value).toUpperCase()
}

export function validateInvoiceTitleForm(input: InvoiceTitleFormInput): FieldIssue[] {
  const issues: FieldIssue[] = []
  const name = trimmed(input.title_name)
  const tax = normalizeTaxNo(input.tax_no)
  const contact = trimmed(input.contact_phone)
  if (input.title_type !== 'personal' && input.title_type !== 'company') {
    issues.push({ field: 'title_type', message: '抬头类型只能是个人或企业' })
  }
  if (name === '') {
    issues.push({ field: 'title_name', message: '请填写抬头名称' })
  }
  if (input.title_type === 'company') {
    if (tax === '') {
      issues.push({ field: 'tax_no', message: '企业抬头必须填写税号' })
    } else if (!/^[0-9A-Z]{15,20}$/.test(tax)) {
      issues.push({ field: 'tax_no', message: '企业税号需为 15–20 位数字或大写字母' })
    }
  } else if (tax !== '') {
    issues.push({ field: 'tax_no', message: '个人抬头不得填写税号' })
  }
  if (contact !== '') {
    const phoneLike = /^\d{6,20}$/.test(contact)
    const mailLike = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(contact)
    if (!phoneLike && !mailLike) {
      issues.push({ field: 'contact_phone', message: '联系方式请填写手机号或邮箱' })
    }
  }
  return issues
}

export function toInvoiceTitleInput(input: InvoiceTitleFormInput): InvoiceTitleInput {
  const payload: InvoiceTitleInput = {
    title_type: input.title_type,
    title_name: trimmed(input.title_name),
    contact_phone: trimmed(input.contact_phone),
  }
  if (input.title_type === 'company') payload.tax_no = normalizeTaxNo(input.tax_no)
  return payload
}

/** 解析开票金额（元文本 → 整数分）；失败返回错误文案，不做浮点乘法。 */
export function parseInvoiceAmount(text: string): { cent: number | null; error: string } {
  const raw = trimmed(text)
  if (raw === '') return { cent: null, error: '请填写开票金额' }
  try {
    const cent = yuanToFen(raw)
    if (cent <= 0) return { cent: null, error: '开票金额必须大于 0' }
    return { cent, error: '' }
  } catch (error) {
    return { cent: null, error: error instanceof Error ? error.message : '金额格式不正确' }
  }
}

const INVOICE_APPLICATION_STATUS_TEXT: Record<string, string> = {
  submitted: '已提交',
  accepted: '已受理',
  rejected: '已驳回',
  issued: '已开具',
}

export function invoiceApplicationStatusText(status: string): string {
  const text = INVOICE_APPLICATION_STATUS_TEXT[status]
  return text === undefined ? status : text
}
