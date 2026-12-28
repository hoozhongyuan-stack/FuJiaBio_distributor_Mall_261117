import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { NotificationSettings, NotificationTemplate } from '@/api/types'

import NotificationSettingsView from './NotificationSettingsView.vue'

vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
  }
})

vi.mock('@/api/endpoints', () => ({
  fetchNotificationTemplates: vi.fn(),
  updateNotificationTemplate: vi.fn(),
  fetchNotificationSettings: vi.fn(),
  updateNotificationSettings: vi.fn(),
  resendNotification: vi.fn(),
}))

import {
  fetchNotificationSettings,
  fetchNotificationTemplates,
  resendNotification,
  updateNotificationSettings,
  updateNotificationTemplate,
} from '@/api/endpoints'

const mockedTemplates = vi.mocked(fetchNotificationTemplates)
const mockedUpdateTemplate = vi.mocked(updateNotificationTemplate)
const mockedSettings = vi.mocked(fetchNotificationSettings)
const mockedUpdateSettings = vi.mocked(updateNotificationSettings)
const mockedResend = vi.mocked(resendNotification)
const mockedMessage = vi.mocked(ElMessage, true)

function apiError(status: number, code: string, message: string, details: { field: string; reason: string }[] = []) {
  return new ApiError({ status, code, message, requestId: `req-${status}`, details })
}

function template(overrides: Partial<NotificationTemplate> = {}): NotificationTemplate {
  return {
    node: 'order_submitted',
    title: '订单已提交',
    body_template: '订单 {{order_no}} 已提交',
    updated_by: null,
    updated_at: null,
    custom: false,
    ...overrides,
  }
}

function settings(overrides: Partial<NotificationSettings> = {}): NotificationSettings {
  return {
    inapp_enabled: true,
    subscribe_enabled: true,
    gateway_mode: 'success',
    updated_by: null,
    updated_at: '2026-12-21T00:00:00Z',
    ...overrides,
  }
}

function mountView() {
  return mount(NotificationSettingsView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
}

describe('NotificationSettingsView 通知设置（M5-03）', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockedTemplates.mockResolvedValue({
      items: [template(), template({ node: 'coupon_arrived', title: '优惠券到账', body_template: '券 {{name}}' })],
    })
    mockedSettings.mockResolvedValue(settings())
  })

  it('加载模板与开关', async () => {
    const wrapper = mountView()
    await flushPromises()
    expect(mockedTemplates).toHaveBeenCalledTimes(1)
    expect(mockedSettings).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('order_submitted')
    expect(wrapper.text()).toContain('优惠券到账')
    expect(wrapper.text()).toContain('内置默认')
  })

  // B 片（PC 轻列表页批）：页头统一 PageHeader；模板表格用卡内块头承载标题与条数（无分页器）
  it('B 片布局：PageHeader + 模板卡片块头（标题 + 共 N 条），已加载模板时不出骨架', async () => {
    const wrapper = mountView()
    await flushPromises()

    expect(wrapper.find('.page-head--light .page-title').text()).toBe('通知设置')
    const card = wrapper.find('.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toContain('通知模板')
    expect(card.find('.blockhead__hint').text()).toContain('共 2 条')
    expect(card.find('.el-card__header').exists()).toBe(false)
    expect(card.find('.table-skeleton').exists()).toBe(false)
  })

  it('编辑模板：带幂等键调用 PUT', async () => {
    mockedUpdateTemplate.mockResolvedValueOnce(
      template({ title: '新标题', body_template: '订单 {{order_no}} 新正文', custom: true }),
    )
    const wrapper = mountView()
    await flushPromises()
    const editButton = wrapper.findAll('button').find((button) => button.text().includes('编辑模板'))
    await editButton?.trigger('click')
    await flushPromises()
    await wrapper.find('input[placeholder="模板标题"]').setValue('新标题')
    const save = wrapper.findAll('button').find((button) => button.text().includes('保存模板'))
    await save?.trigger('click')
    await flushPromises()
    expect(mockedUpdateTemplate).toHaveBeenCalledTimes(1)
    const [node, body, key] = mockedUpdateTemplate.mock.calls[0] ?? []
    expect(node).toBe('order_submitted')
    expect(body?.title).toBe('新标题')
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(mockedMessage.success).toHaveBeenCalledWith('模板已保存')
  })

  it('保存开关：带幂等键提交设置', async () => {
    mockedUpdateSettings.mockResolvedValueOnce(settings({ gateway_mode: 'failure' }))
    const wrapper = mountView()
    await flushPromises()
    const checkboxes = wrapper.findAll('input[type="checkbox"]')
    await checkboxes[0]?.setValue(false)
    const save = wrapper.findAll('button').find((button) => button.text().includes('保存设置'))
    await save?.trigger('click')
    await flushPromises()
    expect(mockedUpdateSettings).toHaveBeenCalledTimes(1)
    const [body, key] = mockedUpdateSettings.mock.calls[0] ?? []
    expect(body?.inapp_enabled).toBe(false)
    expect(body?.gateway_mode).toBe('success')
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(mockedMessage.success).toHaveBeenCalledWith('通知设置已保存')
  })

  it('人工重发：提交通知 ID 并展示结果', async () => {
    mockedResend.mockResolvedValueOnce({
      notification_id: 171,
      status: 'untouched',
      reason: 'not_authorized',
      attempt_id: 9,
    })
    const wrapper = mountView()
    await flushPromises()
    await wrapper.find('input[placeholder="通知 ID"]').setValue('171')
    const resend = wrapper.findAll('button').find((button) => button.text().includes('重发通知'))
    await resend?.trigger('click')
    await flushPromises()
    expect(mockedResend).toHaveBeenCalledTimes(1)
    expect(mockedResend.mock.calls[0]?.[0]).toBe(171)
    expect((mockedResend.mock.calls[0]?.[1] ?? '').length).toBeGreaterThan(0)
    expect(wrapper.text()).toContain('untouched')
    expect(wrapper.text()).toContain('not_authorized')
  })

  it('403 无权限：展示提示；设置 422 展示字段定位', async () => {
    mockedTemplates.mockRejectedValueOnce(apiError(403, 'FORBIDDEN', '无权限'))
    const wrapper = mountView()
    await flushPromises()
    expect(wrapper.text()).toContain('无权限访问通知设置')
    expect(mockedMessage.error).toHaveBeenCalled()

    mockedUpdateSettings.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', '参数校验失败', [
        { field: 'gateway_mode', reason: '只支持 success / failure / disabled' },
      ]),
    )
    const save = wrapper.findAll('button').find((button) => button.text().includes('保存设置'))
    await save?.trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('gateway_mode：只支持 success / failure / disabled')
  })
})
