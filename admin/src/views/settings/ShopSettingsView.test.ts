import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type {
  ShopSettingsPayment,
  ShopSettingsShop,
  ShopSettingsTrade,
} from '@/api/settings'
import { createQueryRoute } from '@/test/queryRoute'

const api = vi.hoisted(() => ({
  fetchShopSettings: vi.fn(),
  updateShopSettings: vi.fn(),
}))

vi.mock('@/api/settings', () => api)
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn(), info: vi.fn() },
  }
})

import ShopSettingsView from './ShopSettingsView.vue'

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

function mountView(tab: 'shop' | 'trade' | 'payment') {
  const queryRoute = createQueryRoute({ tab })
  return mount(ShopSettingsView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true },
      provide: queryRoute.provide,
    },
  })
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchShopSettings.mockImplementation(async (group: string) => {
    if (group === 'shop') return { group, values: { ...shop }, updated_at: '2026-12-20T02:00:00Z' }
    if (group === 'trade') return { group, values: { ...trade }, updated_at: '2026-12-20T02:00:00Z' }
    return { group, values: { ...payment }, updated_at: '2026-12-20T02:00:00Z' }
  })
  api.updateShopSettings.mockImplementation(async (body: { group: string; values: Record<string, unknown> }) => {
    if (body.group === 'shop') {
      return { group: 'shop', values: { ...shop, shop_name: String(body.values.shop_name) }, updated_at: '2026-12-21T02:00:00Z' }
    }
    if (body.group === 'trade') {
      return { group: 'trade', values: { ...trade, ...body.values }, updated_at: '2026-12-21T02:00:00Z' }
    }
    return { group: 'payment', values: { ...payment, ...body.values }, updated_at: '2026-12-21T02:00:00Z' }
  })
})

describe('ShopSettingsView 店铺/交易/支付设置', () => {
  it('店铺信息：保存前二次确认列出 old → new，带幂等键 PUT', async () => {
    const wrapper = mountView('shop')
    await flushPromises()
    expect(api.fetchShopSettings).toHaveBeenCalledWith('shop')
    const input = wrapper.find('[data-test="shop-name"]')
    await input.setValue('新店名')
    await wrapper.find('[data-test="settings-save-shop"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('店铺名称')
    expect(changes).toContain('青屿订货')
    expect(changes).toContain('新店名')

    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.updateShopSettings).toHaveBeenCalledTimes(1)
    const [body, key] = api.updateShopSettings.mock.calls[0] ?? []
    expect(body).toMatchObject({ group: 'shop', confirm: true })
    expect(body.values.shop_name).toBe('新店名')
    expect(key).toContain('settings-shop')
    expect(ElMessage.success).toHaveBeenCalledWith('店铺信息已保存')
  })

  it('交易设置：校验失败不弹确认；修改关单时长确认显示 old → new 与只对新单生效提示', async () => {
    const wrapper = mountView('trade')
    await flushPromises()
    await wrapper.find('[data-test="trade-pay-timeout"]').setValue('0')
    await wrapper.find('[data-test="settings-save-trade"]').trigger('click')
    await flushPromises()
    await new Promise((resolve) => setTimeout(resolve, 150))
    await flushPromises()
    expect(api.updateShopSettings).not.toHaveBeenCalled()
    expect(wrapper.text()).toContain('关单时长必须在 1 到 1440 分钟之间')

    await wrapper.find('[data-test="trade-pay-timeout"]').setValue('45')
    await wrapper.find('[data-test="settings-save-trade"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('关单时长')
    expect(changes).toContain('30 分钟')
    expect(changes).toContain('45 分钟')
    expect(wrapper.find('[data-test="change-note"]').text()).toContain('只对新单生效')

    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    const [body, key] = api.updateShopSettings.mock.calls[0] ?? []
    expect(body).toMatchObject({ group: 'trade', confirm: true })
    expect(body.values.pay_timeout_minutes).toBe(45)
    expect(key).toContain('settings-trade')
  })

  it('支付回调地址仅 80 字之后变化：确认清单列出并正常提交，不被「没有需要保存的变更」拦住', async () => {
    const longOld = `https://pay.example.com/${'a'.repeat(70)}old-tail`
    const longNew = `https://pay.example.com/${'a'.repeat(70)}new-tail`
    api.fetchShopSettings.mockImplementation(async (group: string) => ({
      group,
      values: { ...payment, notify_url: longOld },
      updated_at: '2026-12-20T02:00:00Z',
    }))
    const wrapper = mountView('payment')
    await flushPromises()
    await wrapper.find('[data-test="payment-notify-url"]').setValue(longNew)
    await wrapper.find('[data-test="settings-save-payment"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('支付回调地址')
    await wrapper.find('[data-test="payment-current-password"]').setValue('login-pass')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.updateShopSettings).toHaveBeenCalledTimes(1)
    const [body] = api.updateShopSettings.mock.calls[0] ?? []
    expect(body.values.notify_url).toBe(longNew)
  })

  it('支付设置：二次确认列出变更；必须输入当前密码后才提交 current_password', async () => {
    const wrapper = mountView('payment')
    await flushPromises()
    expect(wrapper.text()).not.toContain('已联通')
    await wrapper.find('[data-test="payment-mch-id"]').setValue('1900000002')
    await wrapper.find('[data-test="settings-save-payment"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('微信商户号')
    expect(wrapper.find('[data-test="payment-current-password"]').exists()).toBe(true)

    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.updateShopSettings).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="change-error"]').text()).toContain('请输入当前登录密码')

    await wrapper.find('[data-test="payment-current-password"]').setValue('login-pass')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.updateShopSettings).toHaveBeenCalledTimes(1)
    const [body, key] = api.updateShopSettings.mock.calls[0] ?? []
    expect(body).toMatchObject({
      group: 'payment',
      confirm: true,
      current_password: 'login-pass',
    })
    expect(body.values.wechat_mch_id).toBe('1900000002')
    expect(key).toContain('settings-payment')
    expect(ElMessage.success).toHaveBeenCalledWith('支付设置已保存')
  })
})
