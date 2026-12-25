/**
 * 店铺 / 交易 / 支付设置页纯逻辑：表单 ↔ 载荷、字段校验与 old → new 变更清单。
 *
 * 金额经 `utils/money.ts`（分 ↔ 元）；支付段密钥只写不回显，清除走 clear。
 */

import type {
  ShopSettingsPayment,
  ShopSettingsPaymentInput,
  ShopSettingsShop,
  ShopSettingsTrade,
  UpdateShopSettingsPayload,
} from '@/api/settings'
import type { ChangeItem } from '@/utils/changes'
import { truncateText } from '@/utils/changes'
import { formatCent, yuanToFen } from '@/utils/money'

function centToInput(cent: number): string {
  return formatCent(cent).replace(/,/g, '')
}

/** 凭据状态展示（已配置 + 掩码 / 已配置但密钥环无法解密 / 未配置）。 */
export function secretStatusText(configured: boolean, masked: string | null): string {
  if (!configured) return '未配置'
  if (masked) return `已配置 ${masked}`
  return '已配置（当前密钥环无法解密）'
}

// ---------------------------------------------------------------- 店铺信息（shop）

export interface ShopForm {
  shop_name: string
  service_phone: string
  service_note: string
  logo_key: string
  address: string
  business_hours: string
  notice: string
}

const SHOP_LABELS: Record<keyof ShopForm, string> = {
  shop_name: '店铺名称',
  service_phone: '客服电话',
  service_note: '服务说明',
  logo_key: 'Logo 文件键',
  address: '店铺地址',
  business_hours: '营业时间',
  notice: '店铺公告',
}

export function shopFormFrom(values: ShopSettingsShop): ShopForm {
  return {
    shop_name: values.shop_name,
    service_phone: values.service_phone,
    service_note: values.service_note,
    logo_key: values.logo_key,
    address: values.address,
    business_hours: values.business_hours,
    notice: values.notice,
  }
}

export function shopPayload(form: ShopForm): ShopSettingsShop {
  return {
    shop_name: form.shop_name.trim(),
    service_phone: form.service_phone.trim(),
    service_note: form.service_note.trim(),
    logo_key: form.logo_key.trim(),
    address: form.address.trim(),
    business_hours: form.business_hours.trim(),
    notice: form.notice.trim(),
  }
}

export function shopChanges(before: ShopSettingsShop, form: ShopForm): ChangeItem[] {
  const next = shopPayload(form)
  const changes: ChangeItem[] = []
  for (const key of Object.keys(SHOP_LABELS) as (keyof ShopForm)[]) {
    const oldValue = before[key]
    const newValue = next[key]
    if (oldValue === newValue) continue
    changes.push({
      label: SHOP_LABELS[key],
      oldValue: key === 'shop_name' || key === 'logo_key' ? oldValue || '—' : truncateText(oldValue) || '—',
      newValue: key === 'shop_name' || key === 'logo_key' ? newValue || '—' : truncateText(newValue) || '—',
    })
  }
  return changes
}

// ---------------------------------------------------------------- 交易设置（trade）

export interface TradeForm {
  minOrderYuan: string
  payTimeoutMinutes: string
  afterSaleDays: string
  autoConfirmDays: string
  codReminderDays: string
}

export function tradeFormFrom(values: ShopSettingsTrade): TradeForm {
  return {
    minOrderYuan: centToInput(values.min_order_cent),
    payTimeoutMinutes: String(values.pay_timeout_minutes),
    afterSaleDays: String(values.after_sale_days),
    autoConfirmDays: String(values.auto_confirm_days),
    codReminderDays: String(values.cod_reminder_days),
  }
}

function parseIntStrict(text: string): number | null {
  const trimmed = text.trim()
  if (!/^-?\d+$/.test(trimmed)) return null
  return Number(trimmed)
}

export interface TradeValidation {
  errors: Record<string, string>
  payload?: ShopSettingsTrade
}

export function validateTradeForm(form: TradeForm): TradeValidation {
  const errors: Record<string, string> = {}
  let minOrderCent = 0
  try {
    minOrderCent = yuanToFen(form.minOrderYuan)
    if (minOrderCent < 0) throw new Error('negative')
  } catch {
    errors.min_order_cent = '起送额必须为非负金额，最多两位小数'
  }
  const payTimeout = parseIntStrict(form.payTimeoutMinutes)
  if (payTimeout === null || payTimeout < 1 || payTimeout > 1440) {
    errors.pay_timeout_minutes = '关单时长必须在 1 到 1440 分钟之间'
  }
  const afterSale = parseIntStrict(form.afterSaleDays)
  if (afterSale === null || afterSale < 0 || afterSale > 365) {
    errors.after_sale_days = '售后天数必须在 0 到 365 天之间'
  }
  const autoConfirm = parseIntStrict(form.autoConfirmDays)
  if (autoConfirm === null || autoConfirm < 0 || autoConfirm > 365) {
    errors.auto_confirm_days = '自动确认收货天数必须在 0 到 365 天之间'
  }
  const codReminder = parseIntStrict(form.codReminderDays)
  if (codReminder === null || codReminder < 1 || codReminder > 365) {
    errors.cod_reminder_days = '代收未出库提醒天数必须在 1 到 365 天之间'
  }
  if (Object.keys(errors).length > 0) return { errors }
  return {
    errors,
    payload: {
      min_order_cent: minOrderCent,
      pay_timeout_minutes: payTimeout as number,
      after_sale_days: afterSale as number,
      auto_confirm_days: autoConfirm as number,
      cod_reminder_days: codReminder as number,
    },
  }
}

export function tradeChanges(before: ShopSettingsTrade, form: TradeForm): ChangeItem[] {
  const validation = validateTradeForm(form)
  const next = validation.payload
  if (!next) return []
  const rows: { label: string; oldValue: string; newValue: string }[] = [
    {
      label: '起送金额',
      oldValue: `${formatCent(before.min_order_cent)} 元`,
      newValue: `${formatCent(next.min_order_cent)} 元`,
    },
    {
      label: '关单时长',
      oldValue: `${before.pay_timeout_minutes} 分钟`,
      newValue: `${next.pay_timeout_minutes} 分钟`,
    },
    {
      label: '售后期',
      oldValue: `${before.after_sale_days} 天`,
      newValue: `${next.after_sale_days} 天`,
    },
    {
      label: '自动确认收货',
      oldValue: `${before.auto_confirm_days} 天`,
      newValue: `${next.auto_confirm_days} 天`,
    },
    {
      label: '代收未出库提醒',
      oldValue: `${before.cod_reminder_days} 天`,
      newValue: `${next.cod_reminder_days} 天`,
    },
  ]
  return rows.filter((row) => row.oldValue !== row.newValue)
}

// ---------------------------------------------------------------- 支付设置（payment）

export interface PaymentForm {
  cod_enabled: boolean
  online_pay_enabled: boolean
  wechat_mch_id: string
  notify_url: string
  /** 只写不回显；非空表示重新录入/替换支付密钥。 */
  newSecret: string
  clearSecret: boolean
}

export function paymentFormFrom(values: ShopSettingsPayment): PaymentForm {
  return {
    cod_enabled: values.cod_enabled,
    online_pay_enabled: values.online_pay_enabled,
    wechat_mch_id: values.wechat_mch_id,
    notify_url: values.notify_url,
    newSecret: '',
    clearSecret: false,
  }
}

export interface PaymentBuildResult {
  errors: Record<string, string>
  changes: ChangeItem[]
  payload?: UpdateShopSettingsPayload
}

/** 校验支付段草稿并组装 PUT 载荷（不含 current_password，由确认弹窗补齐）。 */
export function buildPaymentUpdate(
  before: ShopSettingsPayment,
  form: PaymentForm,
): PaymentBuildResult {
  const errors: Record<string, string> = {}
  const next = {
    cod_enabled: form.cod_enabled,
    online_pay_enabled: form.online_pay_enabled,
    wechat_mch_id: form.wechat_mch_id.trim(),
    notify_url: form.notify_url.trim(),
  }
  if (next.wechat_mch_id.length > 64) errors.wechat_mch_id = '商户号最多 64 位'
  else if (next.wechat_mch_id && !/^[A-Za-z0-9_-]+$/.test(next.wechat_mch_id)) {
    errors.wechat_mch_id = '商户号只允许 ASCII 字母、数字与 _ -'
  }
  if (next.notify_url.length > 500) errors.notify_url = '回调地址最多 500 字'
  else if (next.notify_url && !/^https:\/\//i.test(next.notify_url)) {
    errors.notify_url = '回调地址只允许 https://'
  }
  if (form.newSecret.trim() && form.clearSecret) {
    errors.clear = '同一凭据不能同时写入与清除'
  }
  const nonSecretChanged =
    before.cod_enabled !== next.cod_enabled ||
    before.online_pay_enabled !== next.online_pay_enabled ||
    before.wechat_mch_id !== next.wechat_mch_id ||
    before.notify_url !== next.notify_url
  if (form.clearSecret && nonSecretChanged) {
    errors.clear = '清除密钥时不能同时修改非密钥字段，请分两次提交'
  }

  const changes: ChangeItem[] = []
  const push = (label: string, oldValue: string, newValue: string): void => {
    if (oldValue !== newValue) changes.push({ label, oldValue, newValue })
  }
  push('货到付款', before.cod_enabled ? '开启' : '关闭', next.cod_enabled ? '开启' : '关闭')
  push(
    '在线支付开关',
    before.online_pay_enabled ? '开启' : '关闭',
    next.online_pay_enabled ? '开启' : '关闭',
  )
  push('微信商户号', before.wechat_mch_id || '—', next.wechat_mch_id || '—')
  // 比较用原始值，截断只用于展示：避免差异落在 80 字之后被漏报（载荷仍会提交该变更）
  if (before.notify_url !== next.notify_url) {
    changes.push({
      label: '支付回调地址',
      oldValue: truncateText(before.notify_url) || '—',
      newValue: truncateText(next.notify_url) || '—',
    })
  }
  const keyStatus = secretStatusText(
    before.wechatpay_api_v3_key_configured,
    before.wechatpay_api_v3_key_masked,
  )
  if (form.newSecret.trim()) {
    changes.push({
      label: '支付 API v3 密钥',
      oldValue: keyStatus,
      newValue: '重新录入（只写不回显）',
    })
  } else if (form.clearSecret) {
    changes.push({ label: '支付 API v3 密钥', oldValue: keyStatus, newValue: '已清除' })
  }

  if (Object.keys(errors).length > 0) return { errors, changes }
  if (changes.length === 0) {
    errors.values = '没有需要保存的变更'
    return { errors, changes }
  }

  const values: ShopSettingsPaymentInput = form.clearSecret
    ? {}
    : {
        ...next,
        ...(form.newSecret.trim() ? { wechatpay_api_v3_key: form.newSecret } : {}),
      }
  const payload: UpdateShopSettingsPayload = {
    group: 'payment',
    values: { ...values },
    confirm: true,
    ...(form.clearSecret ? { clear: ['wechatpay_api_v3_key'] as const } : {}),
  }
  return { errors, changes, payload: { ...payload, clear: payload.clear ? [...payload.clear] : undefined } }
}
