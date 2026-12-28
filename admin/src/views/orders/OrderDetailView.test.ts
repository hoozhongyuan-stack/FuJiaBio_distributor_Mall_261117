import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessageBox } from 'element-plus'
import { defineComponent, h } from 'vue'
import { createMemoryHistory, createRouter } from 'vue-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { OrderDetail } from '@/api/types'
import OrderDetailView from './OrderDetailView.vue'

const session = vi.hoisted(() => ({
  permissions: [] as string[],
  canViewCost: false,
}))

const endpoints = vi.hoisted(() => ({
  fetchOrderDetail: vi.fn(),
  cancelOrder: vi.fn(),
  confirmOutbound: vi.fn(),
  createCancellation: vi.fn(),
}))

const delivery = vi.hoisted(() => ({
  assignTask: vi.fn(),
  createTransferRequest: vi.fn(),
  fetchCouriers: vi.fn(),
  publishTask: vi.fn(),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
  useSession: () => ({ state: { me: { can_view_cost: session.canViewCost } } }),
}))

vi.mock('@/api/endpoints', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/endpoints')>()),
  ...endpoints,
}))

vi.mock('@/api/delivery', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/delivery')>()),
  ...delivery,
}))

const placeholder = (test: string) =>
  defineComponent({ render: () => h('div', { 'data-test': test }) })

function createTestRouter() {
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/orders/:orderNo', name: 'order-detail', component: OrderDetailView },
      { path: '/aftersales', name: 'aftersales', component: placeholder('aftersales-page') },
      { path: '/print/workbench', name: 'print-workbench', component: placeholder('print-page') },
      { path: '/forbidden', name: 'forbidden', component: placeholder('forbidden-page') },
    ],
  })
}

function orderDetail(overrides: Partial<OrderDetail> = {}): OrderDetail {
  return {
    order_no: 'XS202612210001',
    status: 'pending_outbound',
    customer_status: 'pending_shipment',
    channel: 'mini',
    payment_method: 'online',
    warehouse_id: 3,
    goods_amount_cent: 12_000,
    discount_cent: 0,
    payable_cent: 12_000,
    paid_cent: 12_000,
    refunded_cent: 0,
    items: [],
    coupons: [],
    receiver: { name: '张三', phone: '13800000000', address: '测试地址', delivery_area: null },
    expected_slot: null,
    pay_deadline_at: null,
    timeline: [],
    allowed_actions: ['outbound', 'cancel'],
    version: 1,
    ...overrides,
  }
}

async function mountView(orderNo = 'XS202612210001') {
  const router = createTestRouter()
  await router.push(`/orders/${orderNo}`)
  await router.isReady()
  const wrapper = mount(OrderDetailView, {
    global: { plugins: [ElementPlus, router], stubs: { teleport: true } },
  })
  await flushPromises()
  return { wrapper, router }
}

function buttonTexts(wrapper: Awaited<ReturnType<typeof mountView>>['wrapper']): string[] {
  return wrapper.findAll('button').map((button) => button.text())
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['order.view', 'order.edit', 'outbound.confirm', 'refund.execute']
  session.canViewCost = false
  endpoints.fetchOrderDetail.mockResolvedValue(orderDetail())
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('订单详情页（组件）', () => {
  it('动作按 allowed_actions 渲染：cancel 仅在含 cancel 时展示，refund-and-close 映射为可点击动作', async () => {
    endpoints.fetchOrderDetail.mockResolvedValue(orderDetail({ allowed_actions: ['outbound', 'cancel'] }))
    const cancellable = await mountView()
    expect(buttonTexts(cancellable.wrapper)).toContain('取消订单')
    expect(cancellable.wrapper.find('[data-test="refund-and-close"]').exists()).toBe(false)

    endpoints.fetchOrderDetail.mockResolvedValue(orderDetail({ allowed_actions: ['refund-and-close'] }))
    const refundable = await mountView()
    expect(refundable.wrapper.find('[data-test="refund-and-close"]').exists()).toBe(true)
    expect(buttonTexts(refundable.wrapper)).not.toContain('取消订单')
  })

  it('缺少 refund.execute 授权项时不渲染「退款并关单」', async () => {
    session.permissions = ['order.view', 'order.edit']
    endpoints.fetchOrderDetail.mockResolvedValue(orderDetail({ allowed_actions: ['refund-and-close'] }))
    const { wrapper } = await mountView()

    expect(wrapper.find('[data-test="refund-and-close"]').exists()).toBe(false)
  })

  it('点击「退款并关单」跳售后页并带订单号与动作上下文', async () => {
    endpoints.fetchOrderDetail.mockResolvedValue(orderDetail({ allowed_actions: ['refund-and-close'] }))
    const { wrapper, router } = await mountView()

    await wrapper.find('[data-test="refund-and-close"]').trigger('click')
    await flushPromises()

    expect(router.currentRoute.value.name).toBe('aftersales')
    expect(router.currentRoute.value.query).toEqual({
      order_no: 'XS202612210001',
      action: 'refund-and-close',
    })
  })

  it('已支付订单取消被拒 409：读顶层状态与 allowed_actions，刷新后只留「退款并关单」', async () => {
    vi.spyOn(ElMessageBox, 'prompt').mockResolvedValue({
      value: '客户改单',
      action: 'confirm',
    } as unknown as Awaited<ReturnType<typeof ElMessageBox.prompt>>)
    endpoints.fetchOrderDetail.mockResolvedValue(orderDetail({ allowed_actions: ['outbound', 'cancel'] }))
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

    const cancel = wrapper.findAll('button').find((button) => button.text() === '取消订单')
    if (!cancel) throw new Error('取消订单按钮不存在')
    await cancel.trigger('click')
    await flushPromises()

    expect(endpoints.cancelOrder).toHaveBeenCalledTimes(1)
    // 409 读顶层后刷新详情。
    expect(endpoints.fetchOrderDetail).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-test="refund-and-close"]').exists()).toBe(true)
    expect(buttonTexts(wrapper)).not.toContain('取消订单')
  })

  it('出库被拒 409（已发生退款）：顶层 allowed_actions 指向「退款并关单」', async () => {
    vi.spyOn(ElMessageBox, 'confirm').mockResolvedValue({
      value: '',
      action: 'confirm',
    } as unknown as Awaited<ReturnType<typeof ElMessageBox.confirm>>)
    endpoints.fetchOrderDetail.mockResolvedValue(orderDetail({ allowed_actions: ['outbound', 'cancel'] }))
    endpoints.confirmOutbound.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '未出库订单已发生退款，禁止出库',
        requestId: 'req-409',
        currentStatus: 'pending_outbound',
        allowedActions: ['refund-and-close'],
      }),
    )
    const { wrapper } = await mountView()

    const outbound = wrapper.findAll('button').find((button) => button.text() === '确认出库')
    if (!outbound) throw new Error('确认出库按钮不存在')
    await outbound.trigger('click')
    await flushPromises()

    expect(endpoints.confirmOutbound).toHaveBeenCalledTimes(1)
    expect(endpoints.fetchOrderDetail).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-test="refund-and-close"]').exists()).toBe(true)
    expect(buttonTexts(wrapper)).not.toContain('确认出库')
  })
})
