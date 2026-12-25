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
  createExportJob: vi.fn(async () => ({ job_no: 'EX0001' })),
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

  // B 片（PC 轻列表页批）：页头 → 卡内筛选 → 块头 → 表 → 分页
  it('B 片布局：PageHeader + 筛选在列表卡首行 + 块头只留列表名与说明（条数只在分页器）', async () => {
    const { wrapper } = await mountView()

    expect(wrapper.find('.page-head--light .page-title').text()).toBe('订单管理')
    const card = wrapper.find('.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.card-toolbar').exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toBe('订单列表')
    expect(card.find('.blockhead__hint').text()).toContain('数据范围由后端注入')
    expect(card.find('.blockhead__hint').text()).not.toContain('共')
    // 计数只在分页器出现一次，块头不再重复
    const pagerTotal = card.find('.list-pager .el-pagination__total')
    expect(pagerTotal.exists()).toBe(true)
    expect(pagerTotal.text()).toContain('1')
    // 旧卡片头已移入卡内块头
    expect(card.find('.el-card__header').exists()).toBe(false)
    expect(card.find('.list-pager').exists()).toBe(true)
  })

  it('B 片骨架：仅首屏（列表为空）出 TableSkeleton，翻页保留表格走 v-loading', async () => {
    let resolveFirst: ((value: unknown) => void) | undefined
    endpoints.fetchAdminOrders.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveFirst = resolve
      }),
    )
    const { wrapper } = await mountView()
    expect(wrapper.find('.table-skeleton').exists()).toBe(true)
    expect(wrapper.find('.el-table').exists()).toBe(false)

    resolveFirst?.({ items: [order()], page: { page: 1, page_size: 20, total: 40 } })
    await flushPromises()
    expect(wrapper.find('.table-skeleton').exists()).toBe(false)
    expect(wrapper.find('.el-table').exists()).toBe(true)

    // 翻页请求挂起：保留当前表格，不出骨架，改出 v-loading 遮罩
    endpoints.fetchAdminOrders.mockReturnValue(new Promise(() => {}))
    await wrapper.find('.el-pagination .btn-next').trigger('click')
    await flushPromises()
    expect(wrapper.find('.table-skeleton').exists()).toBe(false)
    expect(wrapper.find('.el-table').exists()).toBe(true)
    expect(wrapper.find('.el-table .el-loading-mask').exists()).toBe(true)
  })

  // ---- B5 第二批：导出所选行（order_selected） ----

  it('导出所选行：空选时按钮禁用', async () => {
    endpoints.fetchAdminOrders.mockResolvedValue(paged([order()]))
    const { wrapper } = await mountView()
    const btn = wrapper.find('[data-test="export-selected"]')
    expect(btn.exists()).toBe(true)
    expect(btn.attributes('disabled')).toBeDefined()
  })

  it('导出所选行：勾选 N 行 → createExportJob({export_type:order_selected, filters.ids:order_no[]})', async () => {
    endpoints.fetchAdminOrders.mockResolvedValue(
      paged([
        order({ order_no: 'XS202612210001' }),
        order({ order_no: 'XS202612210002' }),
      ]),
    )
    const { wrapper } = await mountView()
    // 模拟勾选两行：直接调组件内部 selection-change 回调不易，改用 el-table 事件
    // 通过找到 selection 列的 checkbox 并触发不现实（happy-dom），改为触发表格 selection-change
    const table = wrapper.findComponent({ name: 'ElTable' })
    expect(table.exists()).toBe(true)
    // 直接 emit selection-change 模拟勾选两行
    table.vm.$emit('selection-change', [
      { order_no: 'XS202612210001' },
      { order_no: 'XS202612210002' },
    ])
    await flushPromises()
    // 按钮已启用
    expect(wrapper.find('[data-test="export-selected"]').attributes('disabled')).toBeUndefined()
    // 点击创建任务
    await wrapper.find('[data-test="export-selected"]').trigger('click')
    await flushPromises()
    expect(endpoints.createExportJob).toHaveBeenCalledTimes(1)
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const body = (endpoints.createExportJob as any).mock.calls[0][0]
    expect(body.export_type).toBe('order_selected')
    expect(body.filters.ids).toEqual(['XS202612210001', 'XS202612210002'])
  })

  it('导出所选行：勾选 >200 行 → 前端拦截，createExportJob 不被调用', async () => {
    endpoints.fetchAdminOrders.mockResolvedValue(paged([order()]))
    const { wrapper } = await mountView()
    const table = wrapper.findComponent({ name: 'ElTable' })
    const rows = Array.from({ length: 201 }, (_, i) => ({ order_no: `XS20261221${String(i + 1).padStart(4, '0')}` }))
    table.vm.$emit('selection-change', rows)
    await flushPromises()
    await wrapper.find('[data-test="export-selected"]').trigger('click')
    await flushPromises()
    expect(endpoints.createExportJob).not.toHaveBeenCalled()
  })

  // P1-2：clearSelection 必须同时清业务 Map 和表格内部勾选（reserve-selection 由 Element 内部按
  // row-key 保留，只清 Map 会让 checkbox 亮着、内部集回吐导致计数条复活）。happy-dom 下
  // 直接断言可观察行为：勾选→条出现；点清空→条消失；再 emit selection-change（模拟内部集回吐）
  // 不应让条复活（说明表格内部 clearSelection 已调，内部集被清空）。
  it('清空选择：计数条消失且不再被内部集回吐', async () => {
    endpoints.fetchAdminOrders.mockResolvedValue(paged([order()]))
    const { wrapper } = await mountView()
    const table = wrapper.findComponent({ name: 'ElTable' })

    table.vm.$emit('selection-change', [{ order_no: 'XS202612210001' }])
    await flushPromises()
    expect(wrapper.find('[data-test="selection-bar"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="selection-bar"]').text()).toContain('已选 1')

    await wrapper.find('[data-test="clear-selection"]').trigger('click')
    await flushPromises()
    // 条消失 = 业务 Map 已清
    expect(wrapper.find('[data-test="selection-bar"]').exists()).toBe(false)
    // 关键点：清空后再 emit 一次空 selection-change（模拟表格内部 clearSelection 后的回吐），
    // 条不应复活。若只清 Map 没调表格 clearSelection，内部集仍按 row-key 保留勾选，
    // 下次任何 selection-change 回吐都会带出行，条复活。
    table.vm.$emit('selection-change', [])
    await flushPromises()
    expect(wrapper.find('[data-test="selection-bar"]').exists()).toBe(false)
  })

  it('查询/重置筛选时清空选择（避免跨筛选保留的歧义）', async () => {
    endpoints.fetchAdminOrders.mockResolvedValue(paged([order()]))
    const { wrapper } = await mountView()
    const table = wrapper.findComponent({ name: 'ElTable' })

    table.vm.$emit('selection-change', [{ order_no: 'XS202612210001' }])
    await flushPromises()
    expect(wrapper.find('[data-test="selection-bar"]').exists()).toBe(true)

    // 触发查询（OrderFilterBar 已桩，直接调组件 search）
    const vm = wrapper.vm as unknown as { search: () => Promise<void> }
    await vm.search()
    await flushPromises()
    // 筛选变化后选择应清空
    expect(wrapper.find('[data-test="selection-bar"]').exists()).toBe(false)
  })
})
