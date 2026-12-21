import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessageBox } from 'element-plus'
import { defineComponent, h } from 'vue'
import { createMemoryHistory, createRouter } from 'vue-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { OrderSummary } from '@/api/types'
import OrderListView from './OrderListView.vue'

const session = vi.hoisted(() => ({ permissions: [] as string[] }))

const endpoints = vi.hoisted(() => ({
  fetchAdminOrders: vi.fn(),
  cancelOrder: vi.fn(),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
}))

vi.mock('@/api/endpoints', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/endpoints')>()),
  ...endpoints,
}))

const placeholder = (test: string) =>
  defineComponent({ render: () => h('div', { 'data-test': test }) })

function createTestRouter() {
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/orders', name: 'orders', component: OrderListView },
      { path: '/orders/:orderNo', name: 'order-detail', component: placeholder('order-detail-page') },
      { path: '/aftersales', name: 'aftersales', component: placeholder('aftersales-page') },
      { path: '/forbidden', name: 'forbidden', component: placeholder('forbidden-page') },
    ],
  })
}

function order(overrides: Partial<OrderSummary> = {}): OrderSummary {
  return {
    order_no: 'XS202612210001',
    customer_status: 'pending_shipment',
    status: 'pending_outbound',
    channel: 'mini',
    company_name: '测试客户',
    customer_id: 1,
    salesperson_id: 7,
    warehouse_id: 3,
    warehouse_name: '一号仓',
    payment_method: 'online',
    goods_amount_cent: 12_000,
    discount_cent: 0,
    payable_cent: 12_000,
    paid_cent: 12_000,
    cod_overdue: false,
    pay_deadline_at: null,
    placed_at: '2026-12-21T02:00:00Z',
    allowed_actions: ['outbound', 'cancel'],
    ...overrides,
  }
}

function paged(items: OrderSummary[]) {
  return { items, page: { page: 1, page_size: 20, total: items.length } }
}

async function mountView() {
  const router = createTestRouter()
  await router.push('/orders')
  await router.isReady()
  const wrapper = mount(OrderListView, {
    global: {
      plugins: [ElementPlus, router],
      // 筛选条与本用例无关（el-select 在 happy-dom 下会自触发更新），直接桩掉。
      stubs: { teleport: true, OrderFilterBar: true },
    },
  })
  await flushPromises()
  return { wrapper, router }
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['order.view', 'order.edit', 'refund.execute']
  endpoints.fetchAdminOrders.mockResolvedValue(paged([order()]))
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('订单列表页（组件）', () => {
  it('行内动作按 allowed_actions 渲染：cancel 仅在含 cancel 时展示，refund-and-close 映射为可点击动作', async () => {
    endpoints.fetchAdminOrders.mockResolvedValue(
      paged([
        order(),
        order({ order_no: 'XS202612210002', allowed_actions: ['refund-and-close'] }),
        order({ order_no: 'XS202612210003', allowed_actions: [] }),
      ]),
    )
    const { wrapper } = await mountView()

    expect(wrapper.findAll('[data-test="row-cancel"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="row-refund-and-close"]')).toHaveLength(1)
  })

  it('缺少 refund.execute 授权项时不渲染「退款并关单」', async () => {
    session.permissions = ['order.view', 'order.edit']
    endpoints.fetchAdminOrders.mockResolvedValue(
      paged([order({ allowed_actions: ['refund-and-close'] })]),
    )
    const { wrapper } = await mountView()

    expect(wrapper.find('[data-test="row-refund-and-close"]').exists()).toBe(false)
  })

  it('已支付订单取消被拒 409：读顶层 allowed_actions，刷新后只留「退款并关单」', async () => {
    vi.spyOn(ElMessageBox, 'prompt').mockResolvedValue({
      value: '客户改单',
      action: 'confirm',
    } as unknown as Awaited<ReturnType<typeof ElMessageBox.prompt>>)
    endpoints.cancelOrder.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'CANCELLATION_NOT_ALLOWED',
        message: '已收款订单不可取消',
        requestId: 'req-409',
        currentStatus: 'pending_outbound',
        allowedActions: ['refund-and-close'],
      }),
    )
    const { wrapper } = await mountView()
    expect(endpoints.fetchAdminOrders).toHaveBeenCalledTimes(1)

    await wrapper.find('[data-test="row-cancel"]').trigger('click')
    await flushPromises()

    expect(endpoints.cancelOrder).toHaveBeenCalledTimes(1)
    // 409 读顶层后刷新当前页。
    expect(endpoints.fetchAdminOrders).toHaveBeenCalledTimes(2)
    expect(wrapper.findAll('[data-test="row-cancel"]')).toHaveLength(0)
    expect(wrapper.findAll('[data-test="row-refund-and-close"]')).toHaveLength(1)
  })

  it('点击行内「退款并关单」跳售后页并带订单号与动作上下文', async () => {
    endpoints.fetchAdminOrders.mockResolvedValue(
      paged([order({ allowed_actions: ['refund-and-close'] })]),
    )
    const { wrapper, router } = await mountView()

    await wrapper.find('[data-test="row-refund-and-close"]').trigger('click')
    await flushPromises()

    expect(router.currentRoute.value.name).toBe('aftersales')
    expect(router.currentRoute.value.query).toEqual({
      order_no: 'XS202612210001',
      action: 'refund-and-close',
    })
  })
})
