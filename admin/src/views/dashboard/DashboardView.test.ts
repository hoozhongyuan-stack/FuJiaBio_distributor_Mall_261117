import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { DashboardSummary } from '@/api/types'

import DashboardView from './DashboardView.vue'

const api = vi.hoisted(() => ({ fetchDashboard: vi.fn() }))

vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
  }
})

vi.mock('@/api/endpoints', () => api)

const mockedMessage = vi.mocked(ElMessage, true)

function summary(overrides: Partial<DashboardSummary> = {}): DashboardSummary {
  return {
    as_of: '2026-12-21',
    scope: { warehouse_ids: null, owner_salesperson: null, months_limit: null },
    cost_visible: true,
    cards: [
      { key: 'pending_print', label: '待打印订单', count: 2 },
      { key: 'pending_outbound', label: '待出库订单', count: 1 },
      { key: 'pending_delivery', label: '待配送订单', count: 1 },
      { key: 'after_sale_pending_review', label: '待审核售后', count: 1 },
      { key: 'refund_pending', label: '待处理退款', count: 1 },
    ],
    metrics: {
      today_order_count: 3,
      today_net_received_cent: 68400,
      today_sale_cost: '312.00000000',
      today_gross_profit: '372.00000000',
    },
    ...overrides,
  }
}

function apiError(status: number, code: string) {
  return new ApiError({ status, code, message: '请求失败', requestId: `req-${status}` })
}

async function mountView() {
  const wrapper = mount(DashboardView, {
    global: { plugins: [ElementPlus], stubs: { teleport: true } },
  })
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchDashboard.mockResolvedValue(summary())
})

describe('DashboardView 工作台（M5-05）', () => {
  it('展示卡片刻度（按订单去重计数）与今日指标（金额分转元、成本/毛利两位小数）', async () => {
    const wrapper = await mountView()
    expect(api.fetchDashboard).toHaveBeenCalledTimes(1)
    const cards = wrapper.findAll('[data-test="dashboard-card"]')
    expect(cards).toHaveLength(5)
    expect(wrapper.text()).toContain('待打印订单')
    expect(wrapper.text()).toContain('待处理退款')
    expect(wrapper.find('[data-test="dashboard-scope"]').text()).toContain('仓库：全店 · 不限时间')
    const metrics = wrapper.find('[data-test="dashboard-metrics"]').text()
    expect(metrics).toContain('今日订单数：3')
    expect(metrics).toContain('684.00 元')
    expect(metrics).toContain('312.00 元')
    expect(metrics).toContain('372.00 元')
    expect(wrapper.find('[data-test="dashboard-cost-hidden"]').exists()).toBe(false)
  })

  it('成本双条件缺一：cost_visible=false 隐藏成本/毛利列并提示', async () => {
    api.fetchDashboard.mockResolvedValue(
      summary({
        cost_visible: false,
        metrics: {
          today_order_count: 3,
          today_net_received_cent: 68400,
          today_sale_cost: null,
          today_gross_profit: null,
        },
      }),
    )
    const wrapper = await mountView()
    const metrics = wrapper.find('[data-test="dashboard-metrics"]').text()
    expect(metrics).toContain('今日净收：684.00 元')
    expect(metrics).not.toContain('今日销售成本')
    expect(metrics).not.toContain('今日毛利')
    expect(wrapper.find('[data-test="dashboard-cost-hidden"]').exists()).toBe(true)
  })

  it('无 order.view：metrics=null 且无卡片时展示提示', async () => {
    api.fetchDashboard.mockResolvedValue(
      summary({
        cards: [],
        metrics: null,
      }),
    )
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="dashboard-no-cards"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="dashboard-no-metrics"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="dashboard-metrics"]').exists()).toBe(false)
  })

  it('刷新失败保留旧摘要与指标，展示 dashboard-error 通知并可重新加载恢复', async () => {
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="dashboard-summary"]').exists()).toBe(true)

    api.fetchDashboard.mockRejectedValueOnce(apiError(500, 'INTERNAL'))
    await wrapper.find('[data-test="dashboard-refresh"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-test="dashboard-summary"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-test="dashboard-card"]')).toHaveLength(5)
    expect(wrapper.find('[data-test="dashboard-metrics"]').text()).toContain('684.00 元')
    expect(wrapper.find('[data-test="dashboard-error"]').text()).toContain('请求失败')

    api.fetchDashboard.mockResolvedValueOnce(summary())
    const retry = wrapper.find('[data-test="dashboard-error"] button')
    expect(retry.text()).toContain('重新加载')
    await retry.trigger('click')
    await flushPromises()
    expect(api.fetchDashboard).toHaveBeenCalledTimes(3)
    expect(wrapper.find('[data-test="dashboard-error"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="dashboard-summary"]').exists()).toBe(true)
  })

  it('403 展示仅登录员工可用提示；刷新重新拉取', async () => {
    api.fetchDashboard.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="dashboard-forbidden"]').text()).toContain('仅登录员工可用')
    expect(mockedMessage.error).toHaveBeenCalled()

    api.fetchDashboard.mockResolvedValueOnce(summary())
    await wrapper.find('[data-test="dashboard-refresh"]').trigger('click')
    await flushPromises()
    expect(api.fetchDashboard).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-test="dashboard-summary"]').exists()).toBe(true)
  })
})
