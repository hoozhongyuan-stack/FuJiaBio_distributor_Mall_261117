import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { MapSettings, MiniprogramSettings } from '@/api/settings'

const api = vi.hoisted(() => ({
  fetchMiniprogramSettings: vi.fn(),
  updateMiniprogramSettings: vi.fn(),
  fetchMapSettings: vi.fn(),
  updateMapSettings: vi.fn(),
}))

vi.mock('@/api/settings', () => api)
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn(), info: vi.fn() },
  }
})

import MapSettingsView from './MapSettingsView.vue'
import MiniprogramSettingsView from './MiniprogramSettingsView.vue'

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
  amap_security_code_configured: true,
  amap_security_code_masked: '****bbbb',
  amap_security_code_updated_at: '2026-12-20T02:00:00Z',
}

describe('MiniprogramSettingsView 小程序设置', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    api.fetchMiniprogramSettings.mockResolvedValue({ ...miniprogram })
    api.updateMiniprogramSettings.mockResolvedValue({ ...miniprogram, app_secret_masked: '****wxyz' })
  })

  it('掩码展示 + 重新录入：二次确认 old → new，带幂等键 PUT；文案不暗示已联通支付', async () => {
    const wrapper = mount(MiniprogramSettingsView, {
      global: { plugins: [ElementPlus], stubs: { teleport: true } },
    })
    await flushPromises()
    expect(wrapper.find('[data-test="miniprogram-secret-status"]').text()).toContain('****abcd')
    expect(wrapper.text()).not.toContain('已联通')
    await wrapper.find('[data-test="miniprogram-new-secret"]').setValue('new-app-secret')
    await wrapper.find('[data-test="miniprogram-save"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('已配置 ****abcd')
    expect(changes).toContain('重新录入（只写不回显）')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    const [body, key] = api.updateMiniprogramSettings.mock.calls[0] ?? []
    expect(body).toEqual({ confirm: true, app_secret: 'new-app-secret' })
    expect(key).toContain('settings-miniprogram')
    expect(wrapper.find('[data-test="miniprogram-secret-status"]').text()).toContain('****wxyz')
  })

  it('清除凭据：二次确认显示已清除，提交 clear 数组', async () => {
    api.updateMiniprogramSettings.mockResolvedValue({ ...miniprogram, app_secret_configured: false, app_secret_masked: null })
    const wrapper = mount(MiniprogramSettingsView, {
      global: { plugins: [ElementPlus], stubs: { teleport: true } },
    })
    await flushPromises()
    await wrapper.find('[data-test="miniprogram-clear-secret"] input').setValue(true)
    await wrapper.find('[data-test="miniprogram-save"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('已清除')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    const [body, key] = api.updateMiniprogramSettings.mock.calls[0] ?? []
    expect(body).toEqual({ confirm: true, clear: ['app_secret'] })
    expect(key).toContain('settings-miniprogram')
    expect(wrapper.find('[data-test="miniprogram-secret-status"]').text()).toContain('未配置')
  })
})

describe('MapSettingsView 地图凭据', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    api.fetchMapSettings.mockResolvedValue({ ...map })
    api.updateMapSettings.mockResolvedValue({
      ...map,
      amap_key_masked: '****newk',
      amap_security_code_configured: false,
      amap_security_code_masked: null,
    })
  })

  it('同时重新录入 Key 与清除安全密钥：二次确认列出两项并提交对应载荷', async () => {
    const wrapper = mount(MapSettingsView, {
      global: { plugins: [ElementPlus], stubs: { teleport: true } },
    })
    await flushPromises()
    expect(wrapper.find('[data-test="map-key-status"]').text()).toContain('****aaaa')
    expect(wrapper.find('[data-test="map-code-status"]').text()).toContain('****bbbb')
    await wrapper.find('[data-test="map-key-input"]').setValue('new-amap-key')
    await wrapper.find('[data-test="map-clear-code"] input').setValue(true)
    await wrapper.find('[data-test="map-save"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('高德地图 Key')
    expect(changes).toContain('重新录入（只写不回显）')
    expect(changes).toContain('高德安全密钥')
    expect(changes).toContain('已清除')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    const [body, key] = api.updateMapSettings.mock.calls[0] ?? []
    expect(body).toEqual({
      confirm: true,
      amap_key: 'new-amap-key',
      clear: ['amap_security_code'],
    })
    expect(key).toContain('settings-map')
  })
})
