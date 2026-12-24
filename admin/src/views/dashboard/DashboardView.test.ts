import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { createMemoryHistory, createRouter } from 'vue-router'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { DashboardSummary } from '@/api/types'

import DashboardView from './DashboardView.vue'

const api = vi.hoisted(() => ({
  fetchDashboard: vi.fn(),
  fetchAdminOrders: vi.fn(),
  fetchDailyOrders: vi.fn(),
}))

const session = vi.hoisted(() => ({ permissions: [] as string[] }))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
}))

vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
  }
})

vi.mock('@/api/endpoints', () => api)

const mockedMessage = vi.mocked(ElMessage, true)

let currentRouter: ReturnType<typeof createTestRouter>

function createTestRouter() {
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/', component: { template: '<div />' } },
      { path: '/orders', name: 'orders', component: { template: '<div />' } },
      { path: '/orders/:orderNo', name: 'order-detail', component: { template: '<div />' } },
    ],
  })
}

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
  currentRouter = createTestRouter()
  await currentRouter.push('/')
  await currentRouter.isReady()
  const wrapper = mount(DashboardView, {
    global: { plugins: [ElementPlus, currentRouter], stubs: { teleport: true } },
  })
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = []
  api.fetchDashboard.mockResolvedValue(summary())
  api.fetchAdminOrders.mockResolvedValue({
    items: [],
    page: { page: 1, page_size: 5, total: 0 },
  })
  api.fetchDailyOrders.mockResolvedValue({
    items: [],
    page: { page: 1, page_size: 200, total: 0 },
    cost_visible: true,
  })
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

  it('统计周期切换：昨日走日订单报表按所选日期区间聚合展示', async () => {
    session.permissions = ['order.view', 'report.view']
    api.fetchDailyOrders.mockResolvedValue({
      items: [
        {
          business_date: '2026-12-20',
          warehouse_id: 1,
          warehouse_code: 'W01',
          warehouse_name: '总仓',
          order_count: 4,
          gross_amount_cent: 120_000,
          discount_cent: 0,
          net_received_cent: 100_000,
          refund_cent: 0,
          sale_cost: '300.00000000',
          gross_profit: '700.00000000',
          rebuilt_at: '2026-12-21T00:00:00Z',
        },
      ],
      page: { page: 1, page_size: 200, total: 1 },
      cost_visible: true,
    })
    const wrapper = await mountView()
    const periodGroup = wrapper.findComponent({ name: 'ElRadioGroup' })
    periodGroup.vm.$emit('update:modelValue', 'yesterday')
    await flushPromises()
    expect(api.fetchDailyOrders).toHaveBeenCalledWith({
      date_from: '2026-12-20',
      date_to: '2026-12-20',
      page: 1,
      page_size: 200,
    })
    const metrics = wrapper.find('[data-test="dashboard-metrics"]').text()
    expect(metrics).toContain('昨日订单数：4')
    expect(metrics).toContain('1,000.00 元')
    expect(metrics).toContain('300.00 元')
    expect(metrics).toContain('700.00 元')
  })

  it('统计周期切换：无 report.view 时展示区间权限错误', async () => {
    session.permissions = ['order.view']
    api.fetchDailyOrders.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    const wrapper = await mountView()
    wrapper.findComponent({ name: 'ElRadioGroup' }).vm.$emit('update:modelValue', 'month')
    await flushPromises()
    expect(api.fetchDailyOrders).toHaveBeenCalledWith({
      date_from: '2026-12-01',
      date_to: '2026-12-21',
      page: 1,
      page_size: 200,
    })
    expect(wrapper.find('[data-test="dashboard-period-error"]').text()).toContain('report.view')
  })

  it('无 report.view 时隐藏昨日/本月按钮，仅有今日', async () => {
    session.permissions = ['order.view']
    const wrapper = await mountView()
    const labels = wrapper
      .findAll('[data-test="dashboard-period"] .el-radio-button')
      .map((node) => node.text())
    expect(labels).toEqual(['今日'])

    session.permissions = ['order.view', 'report.view']
    const full = await mountView()
    expect(
      full.findAll('[data-test="dashboard-period"] .el-radio-button').map((node) => node.text()),
    ).toEqual(['今日', '昨日', '本月'])
  })

  it('最新订单列表：有 order.view 时展示并跳转详情', async () => {
    session.permissions = ['order.view']
    api.fetchAdminOrders.mockResolvedValue({
      items: [
        {
          order_no: 'XS202612210001',
          customer_status: 'pending_shipment',
          status: 'pending_outbound',
          channel: 'self',
          company_name: '甲便利店',
          customer_id: 11,
          salesperson_id: 7,
          warehouse_id: 1,
          warehouse_name: '总仓',
          payment_method: 'online',
          goods_amount_cent: 10_000,
          discount_cent: 0,
          payable_cent: 10_000,
          paid_cent: 10_000,
          cod_overdue: false,
          pay_deadline_at: null,
          placed_at: '2026-12-21T02:00:00Z',
        },
      ],
      page: { page: 1, page_size: 5, total: 1 },
    })
    const wrapper = await mountView()
    expect(api.fetchAdminOrders).toHaveBeenCalledWith({ page: 1, page_size: 5 })
    const card = wrapper.find('[data-test="dashboard-latest-orders"]')
    expect(card.exists()).toBe(true)
    expect(card.text()).toContain('XS202612210001')
    expect(card.text()).toContain('甲便利店')

    await wrapper.find('[data-test="dashboard-order-detail"]').trigger('click')
    await flushPromises()
    expect(currentRouter.currentRoute.value.fullPath).toBe('/orders/XS202612210001')
  })

  it('无 order.view 时不请求最新订单，也不展示卡片', async () => {
    const wrapper = await mountView()
    expect(api.fetchAdminOrders).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="dashboard-latest-orders"]').exists()).toBe(false)
  })

  it('最新订单空态：两行文案 + 主操作刷新', async () => {
    session.permissions = ['order.view']
    const wrapper = await mountView()
    const empty = wrapper.find('[data-test="dashboard-orders-empty"]')
    expect(empty.exists()).toBe(true)
    expect(empty.findAll('p')).toHaveLength(2)
    const refresh = empty.find('button')
    expect(refresh.text()).toContain('刷新')
    expect(api.fetchAdminOrders).toHaveBeenCalledTimes(1)
    await refresh.trigger('click')
    await flushPromises()
    expect(api.fetchAdminOrders).toHaveBeenCalledTimes(2)
  })

  it('统计周期切换按请求序号丢弃过期响应', async () => {
    session.permissions = ['order.view', 'report.view']
    let resolveYesterday!: (value: unknown) => void
    let resolveMonth!: (value: unknown) => void
    const yesterday = new Promise((resolve) => {
      resolveYesterday = resolve
    })
    const month = new Promise((resolve) => {
      resolveMonth = resolve
    })
    const report = (count: number) => ({
      items: [
        {
          business_date: '2026-12-20',
          warehouse_id: 1,
          warehouse_code: 'W01',
          warehouse_name: '总仓',
          order_count: count,
          gross_amount_cent: 100_000,
          discount_cent: 0,
          net_received_cent: 100_000,
          refund_cent: 0,
          sale_cost: '100.00000000',
          gross_profit: '900.00000000',
          rebuilt_at: '2026-12-21T00:00:00Z',
        },
      ],
      page: { page: 1, page_size: 200, total: 1 },
      cost_visible: true,
    })
    api.fetchDailyOrders
      .mockImplementationOnce(() => yesterday)
      .mockImplementationOnce(() => month)
    const wrapper = await mountView()
    const periodGroup = wrapper.findComponent({ name: 'ElRadioGroup' })
    periodGroup.vm.$emit('update:modelValue', 'yesterday')
    await flushPromises()
    periodGroup.vm.$emit('update:modelValue', 'month')
    await flushPromises()

    resolveMonth(report(9))
    await flushPromises()
    expect(wrapper.find('[data-test="dashboard-metrics"]').text()).toContain('本月订单数：9')

    resolveYesterday(report(4))
    await flushPromises()
    const metrics = wrapper.find('[data-test="dashboard-metrics"]').text()
    expect(metrics).toContain('本月订单数：9')
    expect(metrics).not.toContain('昨日订单数：4')
  })
})
