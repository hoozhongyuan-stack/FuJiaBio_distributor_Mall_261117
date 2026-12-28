import { describe, expect, it } from 'vitest'

import type {
  MapSettings,
  MiniprogramSettings,
  ShopSettingsPayment,
  ShopSettingsShop,
  ShopSettingsTrade,
} from '@/api/settings'
import { truncateText } from '@/utils/changes'
import { buildMapUpdate, buildMiniprogramUpdate, mapFormFrom, miniprogramFormFrom } from './secrets'
import {
  buildPaymentUpdate,
  paymentFormFrom,
  secretStatusText,
  shopChanges,
  shopFormFrom,
  tradeChanges,
  tradeFormFrom,
  validateTradeForm,
} from './settings'

const shop: ShopSettingsShop = {
  shop_name: '青屿订货',
  service_phone: '400-000-0000',
  service_note: '次日达',
  logo_key: '',
  address: '厦门市思明区',
  business_hours: '08:00-20:00',
  notice: '春节放假通知',
}

const trade: ShopSettingsTrade = {
  min_order_cent: 0,
  pay_timeout_minutes: 30,
  after_sale_days: 7,
  auto_confirm_days: 7,
  cod_reminder_days: 1,
}

const payment: ShopSettingsPayment = {
  cod_enabled: true,
  online_pay_enabled: false,
  wechat_mch_id: '1900000001',
  notify_url: 'https://pay.example.com/notify',
  wechatpay_api_v3_key_configured: true,
  wechatpay_api_v3_key_masked: '****abcd',
  wechatpay_api_v3_key_updated_at: '2026-12-20T02:00:00Z',
}

const miniprogram: MiniprogramSettings = {
  app_id: 'wx123456',
  app_secret_configured: true,
  app_secret_masked: '****abcd',
  app_secret_updated_at: '2026-12-20T02:00:00Z',
}

const map: MapSettings = {
  amap_key_configured: true,
  amap_key_masked: '****aaaa',
  amap_key_updated_at: '2026-12-20T02:00:00Z',
  amap_security_code_configured: false,
  amap_security_code_masked: null,
  amap_security_code_updated_at: null,
}

describe('店铺/交易/支付设置纯逻辑', () => {
  it('凭据状态口径：掩码 / 已配置但无法解密 / 未配置', () => {
    expect(secretStatusText(false, null)).toBe('未配置')
    expect(secretStatusText(true, '****abcd')).toBe('已配置 ****abcd')
    expect(secretStatusText(true, null)).toBe('已配置（当前密钥环无法解密）')
  })

  it('店铺信息 old → new 只列变化字段', () => {
    const form = shopFormFrom(shop)
    expect(shopChanges(shop, form)).toEqual([])
    form.shop_name = '新店铺'
    form.notice = '新公告'
    expect(shopChanges(shop, form)).toEqual([
      { label: '店铺名称', oldValue: '青屿订货', newValue: '新店铺' },
      { label: '店铺公告', oldValue: '春节放假通知', newValue: '新公告' },
    ])
  })

  it('交易设置校验（0 分钟/负数起送额/越界天数）与 old → new', () => {
    const form = tradeFormFrom(trade)
    expect(validateTradeForm(form).payload).toEqual(trade)
    const invalid = {
      minOrderYuan: '-1',
      payTimeoutMinutes: '0',
      afterSaleDays: '366',
      autoConfirmDays: '-1',
      codReminderDays: '0',
    }
    const result = validateTradeForm(invalid)
    expect(result.payload).toBeUndefined()
    expect(Object.keys(result.errors).sort()).toEqual([
      'after_sale_days',
      'auto_confirm_days',
      'cod_reminder_days',
      'min_order_cent',
      'pay_timeout_minutes',
    ])

    const changed = tradeFormFrom(trade)
    changed.minOrderYuan = '99.5'
    changed.payTimeoutMinutes = '45'
    const changes = tradeChanges(trade, changed)
    expect(changes).toContainEqual({ label: '起送金额', oldValue: '0.00 元', newValue: '99.50 元' })
    expect(changes).toContainEqual({ label: '关单时长', oldValue: '30 分钟', newValue: '45 分钟' })
  })

  it('支付段：重新录入密钥只写不回显；清除仅支持密钥；冲突校验', () => {
    const form = paymentFormFrom(payment)
    form.newSecret = 'v3-secret-new'
    const built = buildPaymentUpdate(payment, form)
    expect(built.errors).toEqual({})
    expect(built.payload).toEqual({
      group: 'payment',
      values: {
        cod_enabled: true,
        online_pay_enabled: false,
        wechat_mch_id: '1900000001',
        notify_url: 'https://pay.example.com/notify',
        wechatpay_api_v3_key: 'v3-secret-new',
      },
      confirm: true,
      clear: undefined,
    })
    expect(built.changes).toContainEqual({
      label: '支付 API v3 密钥',
      oldValue: '已配置 ****abcd',
      newValue: '重新录入（只写不回显）',
    })

    const clearForm = paymentFormFrom(payment)
    clearForm.clearSecret = true
    const cleared = buildPaymentUpdate(payment, clearForm)
    expect(cleared.payload).toMatchObject({ group: 'payment', values: {}, confirm: true, clear: ['wechatpay_api_v3_key'] })

    const both = paymentFormFrom(payment)
    both.newSecret = 'x'
    both.clearSecret = true
    expect(buildPaymentUpdate(payment, both).errors.clear).toContain('不能同时写入与清除')

    const clearPlusEdit = paymentFormFrom(payment)
    clearPlusEdit.clearSecret = true
    clearPlusEdit.wechat_mch_id = '1900000002'
    expect(buildPaymentUpdate(payment, clearPlusEdit).errors.clear).toContain('分两次提交')

    const noChange = buildPaymentUpdate(payment, paymentFormFrom(payment))
    expect(noChange.payload).toBeUndefined()
    expect(noChange.errors.values).toContain('没有需要保存的变更')
  })

  it('支付回调地址差异落在 80 字之后仍列出，且仅长文本变化可正常保存', () => {
    const prefix = `https://pay.example.com/${'a'.repeat(70)}`
    const oldUrl = `${prefix}old-tail`
    const newUrl = `${prefix}new-tail`
    expect(oldUrl.length).toBeGreaterThan(80)
    const before: ShopSettingsPayment = { ...payment, notify_url: oldUrl }
    const form = paymentFormFrom(before)
    form.notify_url = newUrl
    const built = buildPaymentUpdate(before, form)
    expect(built.errors).toEqual({})
    expect(built.changes).toEqual([
      {
        label: '支付回调地址',
        oldValue: truncateText(oldUrl),
        newValue: truncateText(newUrl),
      },
    ])
    expect(built.payload?.values.notify_url).toBe(newUrl)
  })

  it('小程序设置：掩码 + 重新录入 + clear；AppID 变化与凭据变化可分别提交', () => {
    const form = miniprogramFormFrom(miniprogram)
    form.appId = 'wx654321'
    const built = buildMiniprogramUpdate(miniprogram, form)
    expect(built.payload).toEqual({ confirm: true, app_id: 'wx654321' })
    expect(built.changes).toContainEqual({ label: '小程序 AppID', oldValue: 'wx123456', newValue: 'wx654321' })

    const secretForm = miniprogramFormFrom(miniprogram)
    secretForm.newSecret = 'new-secret'
    expect(buildMiniprogramUpdate(miniprogram, secretForm).payload).toEqual({
      confirm: true,
      app_secret: 'new-secret',
    })
    expect(buildMiniprogramUpdate(miniprogram, secretForm).changes[0]).toMatchObject({
      oldValue: '已配置 ****abcd',
      newValue: '重新录入（只写不回显）',
    })

    const clearForm = miniprogramFormFrom(miniprogram)
    clearForm.clearSecret = true
    expect(buildMiniprogramUpdate(miniprogram, clearForm).payload).toEqual({
      confirm: true,
      clear: ['app_secret'],
    })

    const empty = buildMiniprogramUpdate(miniprogram, miniprogramFormFrom(miniprogram))
    expect(empty.payload).toBeUndefined()
    expect(empty.errors.values).toContain('至少提交一项变更')
  })

  it('地图凭据：masked + 重新录入 + clear，同凭据不能同时写入与清除', () => {
    const form = mapFormFrom()
    form.amapKey = 'new-key'
    form.clearSecurityCode = false
    const built = buildMapUpdate(map, form)
    expect(built.payload).toEqual({ confirm: true, amap_key: 'new-key' })
    expect(built.changes).toContainEqual({
      label: '高德地图 Key',
      oldValue: '已配置 ****aaaa',
      newValue: '重新录入（只写不回显）',
    })

    const clearForm = mapFormFrom()
    clearForm.clearAmapKey = true
    expect(buildMapUpdate(map, clearForm).payload).toEqual({
      confirm: true,
      clear: ['amap_key'],
    })

    const conflict = mapFormFrom()
    conflict.amapKey = 'x'
    conflict.clearAmapKey = true
    expect(buildMapUpdate(map, conflict).errors.clear).toContain('amap_key')
  })
})
