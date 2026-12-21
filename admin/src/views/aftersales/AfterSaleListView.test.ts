import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { routeLocationKey } from 'vue-router'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { AfterSale, Refund } from '@/api/m4'
import AfterSaleListView from './AfterSaleListView.vue'

const session = vi.hoisted(() => ({
  permissions: [] as string[],
  canViewCost: false,
}))

const api = vi.hoisted(() => ({
  fetchAdminAfterSales: vi.fn(),
  fetchAdminRefunds: vi.fn(),
  fetchAfterSaleDetail: vi.fn(),
  fetchRefundDetail: vi.fn(),
  reviewAfterSale: vi.fn(),
  receiveAfterSale: vi.fn(),
  initiateRefund: vi.fn(),
  refundAndCloseOrder: vi.fn(),
  queryRefund: vi.fn(),
  confirmOfflineRefund: vi.fn(),
  retryRefund: vi.fn(),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
  useSession: () => ({ state: { me: { can_view_cost: session.canViewCost } } }),
}))

vi.mock('@/api/m4', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/m4')>()),
  ...api,
}))

function paged<T>(items: T[]): { items: T[]; page: { page: number; page_size: number; total: number } } {
  return { items, page: { page: 1, page_size: 20, total: items.length } }
}

function afterSale(overrides: Partial<AfterSale> = {}): AfterSale {
  return {
    after_sale_no: 'AS202612210001',
    order_no: 'XS202612210001',
    customer_id: 1,
    company_name: '测试客户',
    kind: 'return_refund',
    status: 'pending_review',
    initiated_channel: 'admin',
    is_complaint: false,
    description: null,
    reason: '破损',
    reject_reason: null,
    reviewed_at: null,
    received_mismatch: false,
    invoice_check_required: false,
    created_at: '2026-12-21T02:00:00Z',
    items: [
      {
        order_item_id: 11,
        product_name: '测试品',
        spec_text: '500ml×12',
        unit_name: '箱',
        qty: 2,
        refund_cent: 9_600,
        received_qty: 0,
        restock_qty: 0,
        damage_qty: 0,
        commission_reversal_cent: 0,
        restock_unit_cost: null,
        restock_value: null,
      },
    ],
    ...overrides,
  }
}

function refund(overrides: Partial<Refund> = {}): Refund {
  return {
    refund_no: 'TK202612210001',
    order_no: 'XS202612210001',
    amount_cent: 9_600,
    channel: 'offline',
    status: 'pending',
    out_refund_no: 'B2BTK202612210001',
    refund_id: null,
    fail_reason: null,
    attempt_no: 1,
    refund_person: null,
    payee: null,
    voucher_file_id: null,
    remark: null,
    confirmed_at: null,
    finished_at: null,
    ...overrides,
  }
}

async function mountView() {
  const wrapper = mount(AfterSaleListView, {
    global: { plugins: [ElementPlus], stubs: { teleport: true } },
  })
  await flushPromises()
  return wrapper
}

/** 订单页带上下文跳入：路由查询里带 `order_no` + `action`。 */
async function mountViewWithQuery(query: Record<string, string>) {
  const wrapper = mount(AfterSaleListView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true },
      provide: { [routeLocationKey as symbol]: { query } },
    },
  })
  await flushPromises()
  return wrapper
}

async function switchTab(wrapper: Awaited<ReturnType<typeof mountView>>, label: string) {
  const tab = wrapper.findAll('.el-tabs__item').find((node) => node.text() === label)
  if (!tab) throw new Error(`页签不存在：${label}`)
  await tab.trigger('click')
  await flushPromises()
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['after_sale.view', 'after_sale.manage', 'after_sale.receive', 'refund.execute']
  session.canViewCost = false
  api.fetchAdminAfterSales.mockResolvedValue(paged([]))
  api.fetchAdminRefunds.mockResolvedValue(paged([]))
  api.fetchAfterSaleDetail.mockResolvedValue(afterSale())
  api.fetchRefundDetail.mockResolvedValue(refund())
})

describe('售后与退款页（组件）', () => {
  it('售后单列表与动作按状态闭集 + 授权项渲染', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(
      paged([
        afterSale(),
        afterSale({ after_sale_no: 'AS202612210002', status: 'awaiting_goods' }),
        afterSale({ after_sale_no: 'AS202612210003', status: 'approved' }),
      ]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="after-sales-table"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('AS202612210001')
    // 待审核：只有审核动作。
    expect(wrapper.findAll('[data-test="approve-after-sale"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="reject-after-sale"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="receive-after-sale"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="refund-after-sale"]')).toHaveLength(1)
  })

  it('缺少授权项时动作按钮不渲染', async () => {
    session.permissions = ['after_sale.view']
    api.fetchAdminAfterSales.mockResolvedValue(
      paged([afterSale(), afterSale({ after_sale_no: 'AS2', status: 'approved' })]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="approve-after-sale"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="receive-after-sale"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="refund-after-sale"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="open-refund-and-close"]').exists()).toBe(false)
  })

  it('详情抽屉渲染明细，回库成本按双条件渲染', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.fetchAfterSaleDetail.mockResolvedValue(
      afterSale({
        items: [
          {
            order_item_id: 11,
            product_name: '测试品',
            spec_text: '500ml×12',
            unit_name: '箱',
            qty: 2,
            refund_cent: 9_600,
            received_qty: 2,
            restock_qty: 2,
            damage_qty: 0,
            commission_reversal_cent: 0,
            restock_unit_cost: '30.00000000',
            restock_value: '60.00000000',
          },
        ],
      }),
    )
    const hidden = await mountView()
    await hidden.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()
    expect(api.fetchAfterSaleDetail).toHaveBeenCalledWith('AS202612210001')
    expect(hidden.find('[data-test="detail-items"]').exists()).toBe(true)
    expect(hidden.text()).not.toContain('回库成本')

    session.permissions = [...session.permissions, 'cost.view']
    session.canViewCost = true
    const visible = await mountView()
    await visible.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()
    expect(visible.text()).toContain('回库成本')
    expect(visible.text()).toContain('30.00000000')
  })

  it('驳回必须填理由；409 读顶层状态提示并刷新', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.reviewAfterSale.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '已被并发审核',
        requestId: 'req-409',
        currentStatus: 'approved',
        allowedActions: ['initiate_refund'],
      }),
    )
    const wrapper = await mountView()

    // 行内驳回没有理由输入：直接点不提交（走详情抽屉填理由）。
    await wrapper.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="drawer-reject"]').trigger('click')
    await flushPromises()
    expect(api.reviewAfterSale).not.toHaveBeenCalled()

    await wrapper.find('[data-test="review-reason"]').setValue('证据不足')
    await wrapper.find('[data-test="drawer-reject"]').trigger('click')
    await flushPromises()

    expect(api.reviewAfterSale).toHaveBeenCalledTimes(1)
    const [no, decision, reason, key] = api.reviewAfterSale.mock.calls[0]
    expect(no).toBe('AS202612210001')
    expect(decision).toBe('reject')
    expect(reason).toBe('证据不足')
    expect(typeof key).toBe('string')
    // 409 → 刷新列表。
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(2)
  })

  it('登记实收提交契约请求体并带幂等键', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(
      paged([afterSale({ status: 'awaiting_goods' })]),
    )
    api.receiveAfterSale.mockResolvedValue(afterSale({ status: 'refund_pending' }))
    const wrapper = await mountView()

    await wrapper.find('[data-test="receive-after-sale"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="receive-warehouse"]').setValue('3')
    await wrapper.find('[data-test="receive-line-received"]').setValue('2')
    await wrapper.find('[data-test="receive-line-restock"]').setValue('1')
    await wrapper.find('[data-test="receive-line-damage"]').setValue('1')
    await wrapper.find('[data-test="submit-receive"]').trigger('click')
    await flushPromises()

    expect(api.receiveAfterSale).toHaveBeenCalledTimes(1)
    const [no, body, key] = api.receiveAfterSale.mock.calls[0]
    expect(no).toBe('AS202612210001')
    expect(body).toEqual({
      warehouse_id: 3,
      remark: '',
      items: [{ order_item_id: 11, received_qty: 2, restock_qty: 1, damage_qty: 1 }],
    })
    expect(typeof key).toBe('string')
  })

  it('线下发起退款必须三要素齐全并带幂等键', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale({ status: 'approved' })]))
    api.initiateRefund.mockResolvedValue(refund())
    const wrapper = await mountView()

    await wrapper.find('[data-test="refund-after-sale"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="submit-refund"]').trigger('click')
    await flushPromises()
    // 缺退款人/收款方/凭证：不提交。
    expect(api.initiateRefund).not.toHaveBeenCalled()

    await wrapper.find('[data-test="refund-person"]').setValue('张三')
    await wrapper.find('[data-test="refund-payee"]').setValue('测试客户')
    await wrapper.find('[data-test="attachment-id"]').setValue('42')
    await wrapper.find('[data-test="submit-refund"]').trigger('click')
    await flushPromises()

    expect(api.initiateRefund).toHaveBeenCalledTimes(1)
    const [no, body, key] = api.initiateRefund.mock.calls[0]
    expect(no).toBe('AS202612210001')
    expect(body).toEqual({
      channel: 'offline',
      amount_cent: undefined,
      remark: '',
      refund_person: '张三',
      payee: '测试客户',
      voucher_file_id: 42,
    })
    expect(typeof key).toBe('string')
  })

  it('退款并关单提交三要素并带幂等键', async () => {
    api.refundAndCloseOrder.mockResolvedValue({
      order_no: 'XS202612210001',
      status: 'closed',
      closed_reason: 'refunded_before_outbound',
      refund_no: 'TK202612210009',
      refunded_cent: 12_000,
      order_refunded_cent: 12_000,
      order_paid_cent: 12_000,
    })
    const wrapper = await mountView()

    await wrapper.find('[data-test="open-refund-and-close"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="close-order-no"]').setValue('XS202612210001')
    await wrapper.find('[data-test="close-refund-person"]').setValue('张三')
    await wrapper.find('[data-test="close-payee"]').setValue('测试客户')
    await wrapper.find('[data-test="attachment-id"]').setValue('42')
    await wrapper.find('[data-test="submit-refund-and-close"]').trigger('click')
    await flushPromises()

    expect(api.refundAndCloseOrder).toHaveBeenCalledTimes(1)
    const [orderNo, body, key] = api.refundAndCloseOrder.mock.calls[0]
    expect(orderNo).toBe('XS202612210001')
    expect(body).toEqual({
      refund_person: '张三',
      payee: '测试客户',
      voucher_file_id: 42,
      remark: '',
    })
    expect(typeof key).toBe('string')
  })

  it('退款单动作按状态与渠道渲染，重试走新单', async () => {
    api.fetchAdminRefunds.mockResolvedValue(
      paged([
        refund(),
        refund({ refund_no: 'TK202612210002', status: 'failed', channel: 'wechat' }),
        refund({ refund_no: 'TK202612210003', status: 'succeeded' }),
      ]),
    )
    api.retryRefund.mockResolvedValue(refund({ refund_no: 'TK202612210004', attempt_no: 2 }))
    const wrapper = await mountView()
    await switchTab(wrapper, '退款单')

    expect(wrapper.find('[data-test="refunds-table"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-test="query-refund"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="confirm-refund"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="retry-refund"]')).toHaveLength(1)

    await wrapper.find('[data-test="retry-refund"]').trigger('click')
    await flushPromises()
    expect(api.retryRefund).toHaveBeenCalledTimes(1)
    const [refundNo, key] = api.retryRefund.mock.calls[0]
    expect(refundNo).toBe('TK202612210002')
    expect(typeof key).toBe('string')
  })

  it('403 只提示无权限，不刷新', async () => {
    api.fetchAdminAfterSales.mockRejectedValue(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const wrapper = await mountView()

    expect(wrapper.text()).toContain('无售后查看权限')
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(1)
  })

  it('409 顶层 allowed_actions 含 refund-and-close 时必须给入口并刷新', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.reviewAfterSale.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '已被并发审核',
        requestId: 'req-409',
        currentStatus: 'pending_outbound',
        allowedActions: ['refund-and-close'],
      }),
    )
    const wrapper = await mountView()
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(1)

    await wrapper.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="drawer-approve"]').trigger('click')
    await flushPromises()

    expect(api.reviewAfterSale).toHaveBeenCalledTimes(1)
    // 409 读顶层 current_status + allowed_actions 后刷新列表。
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-test="open-refund-and-close"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="refund-and-close-hint"]').exists()).toBe(true)
  })

  it('订单维度 409 顶层不含 refund-and-close 时不渲染入口', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.refundAndCloseOrder.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '订单已出库',
        requestId: 'req-409',
        currentStatus: 'delivering',
        allowedActions: ['sign', 'create_cancellation'],
      }),
    )
    const wrapper = await mountView()

    await wrapper.find('[data-test="open-refund-and-close"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="close-order-no"]').setValue('XS202612210001')
    await wrapper.find('[data-test="close-refund-person"]').setValue('张三')
    await wrapper.find('[data-test="close-payee"]').setValue('测试客户')
    await wrapper.find('[data-test="attachment-id"]').setValue('42')
    await wrapper.find('[data-test="submit-refund-and-close"]').trigger('click')
    await flushPromises()

    expect(api.refundAndCloseOrder).toHaveBeenCalledTimes(1)
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-test="open-refund-and-close"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="refund-and-close-hint"]').exists()).toBe(false)
  })

  it('行带 allowed_actions 含 refund-and-close 时必须给入口', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(
      paged([afterSale({ allowed_actions: ['refund-and-close'] })]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="open-refund-and-close"]').exists()).toBe(true)
  })

  it('订单页带 refund-and-close 上下文跳入：直接开弹窗并预填订单号', async () => {
    const wrapper = await mountViewWithQuery({
      order_no: 'XS202612210009',
      action: 'refund-and-close',
    })

    expect(wrapper.find('[data-test="refund-and-close-hint"]').exists()).toBe(true)
    const orderNo = wrapper.find('[data-test="close-order-no"]')
    expect(orderNo.exists()).toBe(true)
    expect((orderNo.element as HTMLInputElement).value).toBe('XS202612210009')
  })
})
