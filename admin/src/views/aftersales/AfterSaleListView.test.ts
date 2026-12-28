import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { nextTick } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import type { AfterSale, Refund } from '@/api/m4'
import type { CustomerSummary, OrderDetail } from '@/api/types'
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
  createAfterSale: vi.fn(),
  uploadAttachment: vi.fn(),
  downloadAttachment: vi.fn(),
}))

const endpoints = vi.hoisted(() => ({
  fetchOrderDetail: vi.fn(),
  fetchAdminCustomers: vi.fn(),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
  useSession: () => ({ state: { me: { can_view_cost: session.canViewCost } } }),
}))

vi.mock('@/api/m4', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/m4')>()),
  ...api,
}))

vi.mock('@/api/endpoints', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/endpoints')>()),
  ...endpoints,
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

function orderDetail(overrides: Partial<OrderDetail> = {}): OrderDetail {
  return {
    order_no: 'XS202612210001',
    status: 'completed',
    customer_status: 'completed',
    channel: 'self',
    payment_method: 'online',
    warehouse_id: 3,
    goods_amount_cent: 24_000,
    discount_cent: 0,
    payable_cent: 24_000,
    paid_cent: 24_000,
    refunded_cent: 0,
    items: [
      {
        order_item_id: 11,
        product_name: '测试品',
        spec_text: '500ml×12',
        unit_name: '箱',
        factor_to_base: 1,
        qty: 2,
        unit_price_cent: 12_000,
        price_source: 'customer',
        line_amount_cent: 24_000,
        discount_share_cent: 0,
        net_amount_cent: 24_000,
        returned_qty: 0,
        refunded_cent: 0,
      },
      {
        order_item_id: 12,
        product_name: '赠品',
        spec_text: '10ml',
        unit_name: '支',
        factor_to_base: 1,
        qty: 1,
        unit_price_cent: 0,
        price_source: 'customer',
        line_amount_cent: 0,
        discount_share_cent: 0,
        net_amount_cent: 0,
        returned_qty: 0,
        refunded_cent: 0,
      },
    ],
    coupons: [],
    receiver: { name: '张三', phone: '13800000000', address: '测试地址', delivery_area: null },
    expected_slot: null,
    pay_deadline_at: null,
    timeline: [],
    version: 1,
    ...overrides,
  }
}

function customer(overrides: Partial<CustomerSummary> = {}): CustomerSummary {
  return {
    customer_id: 5,
    company_name: '测试客户',
    store_short_name: '测试店',
    group_name: '默认组',
    contact_name: '张三',
    phone: '13800000000',
    status: 'approved',
    level_id: null,
    level_name: null,
    salesperson_id: null,
    payment_methods: ['online'],
    reject_reason: null,
    ...overrides,
  }
}

let routeQuery: Record<string, string> = {}

const TAB_KEYS: Record<string, string> = {
  '售后单': 'after-sales',
  '退款单': 'refunds',
}

async function mountView() {
  const queryRoute = createQueryRoute()
  routeQuery = queryRoute.query
  const wrapper = mount(AfterSaleListView, {
    global: { plugins: [ElementPlus], stubs: { teleport: true }, provide: queryRoute.provide },
  })
  await flushPromises()
  return wrapper
}

/** 订单页带上下文跳入：路由查询里带 `order_no` + `action`。 */
async function mountViewWithQuery(query: Record<string, string>) {
  const queryRoute = createQueryRoute(query)
  routeQuery = queryRoute.query
  const wrapper = mount(AfterSaleListView, {
    global: { plugins: [ElementPlus], stubs: { teleport: true }, provide: queryRoute.provide },
  })
  await flushPromises()
  return wrapper
}

async function switchTab(_wrapper: Awaited<ReturnType<typeof mountView>>, label: string) {
  const key = TAB_KEYS[label]
  if (!key) throw new Error(`页签不存在：${label}`)
  routeQuery.tab = key
  await nextTick()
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
  api.downloadAttachment.mockResolvedValue({
    blob: new Blob(['x']),
    contentType: 'application/pdf',
    fileName: 'file-31.pdf',
  })
  api.uploadAttachment.mockResolvedValue({
    id: 88,
    mime: 'image/png',
    size_bytes: 3,
    sha256: 'abc',
    visibility: 'private',
    created_by: 1,
  })
  api.createAfterSale.mockResolvedValue(afterSale())
  endpoints.fetchOrderDetail.mockResolvedValue(orderDetail())
  endpoints.fetchAdminCustomers.mockResolvedValue(paged([customer()]))
})

async function openProxyDialog(wrapper: Awaited<ReturnType<typeof mountView>>) {
  await wrapper.find('[data-test="open-proxy-create"]').trigger('click')
  await flushPromises()
}

async function fillProxyMinimal(
  wrapper: Awaited<ReturnType<typeof mountView>>,
  values: { customerId?: string; qty?: string; refund?: string; reason?: string } = {},
) {
  await wrapper.find('[data-test="proxy-customer-id"]').setValue(values.customerId ?? '5')
  await wrapper.find('[data-test="proxy-order-no"]').setValue('XS202612210001')
  await wrapper.find('[data-test="proxy-load-order"]').trigger('click')
  await flushPromises()
  await wrapper.findAll('[data-test="proxy-line-qty"]')[0].setValue(values.qty ?? '1')
  await wrapper.findAll('[data-test="proxy-line-refund"]')[0].setValue(values.refund ?? '96.00')
  await wrapper.find('[data-test="proxy-reason"]').setValue(values.reason ?? '破损')
}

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
    expect(wrapper.find('[data-test="open-proxy-create"]').exists()).toBe(true)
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
    expect(wrapper.find('[data-test="open-proxy-create"]').exists()).toBe(false)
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

  it('「代客发起」入口受 after_sale.manage 授权项控制', async () => {
    const allowed = await mountView()
    expect(allowed.find('[data-test="open-proxy-create"]').exists()).toBe(true)

    session.permissions = ['after_sale.view']
    const denied = await mountView()
    expect(denied.find('[data-test="open-proxy-create"]').exists()).toBe(false)
  })

  it('详情抽屉展示举证附件并可下载；无附件显示「无」；403 给权限提示', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.fetchAfterSaleDetail.mockResolvedValue(afterSale({ proof_file_ids: [31, 32] }))
    const wrapper = await mountView()
    await wrapper.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-test="detail-proofs"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="detail-proof-empty"]').exists()).toBe(false)
    await wrapper.find('[data-test="detail-proof-download-31"]').trigger('click')
    await flushPromises()
    expect(api.downloadAttachment).toHaveBeenCalledWith(31)

    const warnSpy = vi
      .spyOn(ElMessage, 'warning')
      .mockImplementation(() => ({ close: () => {} }) as never)
    api.downloadAttachment.mockRejectedValueOnce(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-d' }),
    )
    await wrapper.find('[data-test="detail-proof-download-32"]').trigger('click')
    await flushPromises()
    const messages = warnSpy.mock.calls.map((call) => String(call[0]))
    expect(messages.some((text) => text.includes('无附件下载权限'))).toBe(true)
    warnSpy.mockRestore()

    api.fetchAfterSaleDetail.mockResolvedValue(afterSale({ proof_file_ids: [] }))
    const empty = await mountView()
    await empty.find('[data-test="open-detail"]').trigger('click')
    await flushPromises()
    expect(empty.find('[data-test="detail-proof-empty"]').text()).toBe('无')
  })

  it('行带 allowed_actions 时以它为准驱动动作显示/隐藏，缺失回退状态闭集', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(
      paged([
        afterSale({
          after_sale_no: 'AS-1',
          status: 'pending_review',
          allowed_actions: ['withdraw_after_sale'],
        }),
        afterSale({ after_sale_no: 'AS-2', status: 'approved', allowed_actions: ['receive_goods'] }),
        afterSale({
          after_sale_no: 'AS-3',
          status: 'awaiting_goods',
          allowed_actions: ['initiate_refund'],
        }),
        afterSale({ after_sale_no: 'AS-4', status: 'pending_review', allowed_actions: [] }),
      ]),
    )
    const wrapper = await mountView()

    expect(wrapper.findAll('[data-test="approve-after-sale"]')).toHaveLength(0)
    expect(wrapper.findAll('[data-test="reject-after-sale"]')).toHaveLength(0)
    expect(wrapper.findAll('[data-test="receive-after-sale"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="refund-after-sale"]')).toHaveLength(1)

    api.fetchAfterSaleDetail.mockResolvedValue(
      afterSale({
        after_sale_no: 'AS-1',
        status: 'pending_review',
        allowed_actions: ['withdraw_after_sale'],
      }),
    )
    await wrapper.findAll('[data-test="open-detail"]')[0].trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="drawer-approve"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="drawer-reject"]').exists()).toBe(false)
  })

  it('代客发起：加载订单行、上传举证、提交 payload（客户头、幂等键、元→分）并打开新售后详情', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.createAfterSale.mockResolvedValue(
      afterSale({ after_sale_no: 'AS202612210009', proof_file_ids: [31] }),
    )
    api.fetchAfterSaleDetail.mockResolvedValue(
      afterSale({ after_sale_no: 'AS202612210009', proof_file_ids: [31] }),
    )
    const wrapper = await mountView()
    await openProxyDialog(wrapper)

    expect(endpoints.fetchAdminCustomers).toHaveBeenCalled()
    expect(wrapper.find('[data-test="proxy-customer-select"]').exists()).toBe(true)
    await wrapper.find('[data-test="proxy-customer-id"]').setValue('5')
    await wrapper.find('[data-test="proxy-order-no"]').setValue('XS202612210001')
    await wrapper.find('[data-test="proxy-load-order"]').trigger('click')
    await flushPromises()

    expect(endpoints.fetchOrderDetail).toHaveBeenCalledWith('XS202612210001')
    expect(wrapper.find('[data-test="proxy-order-lines"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('可退数量')
    expect(wrapper.text()).toContain('可退净额')
    const qtyInputs = wrapper.findAll('[data-test="proxy-line-qty"]')
    const refundInputs = wrapper.findAll('[data-test="proxy-line-refund"]')
    expect(qtyInputs).toHaveLength(2)
    // 只填第一行：第二行不上报。
    await qtyInputs[0].setValue('1')
    await refundInputs[0].setValue('96.50')
    await wrapper.find('[data-test="proxy-reason"]').setValue('破损')
    await wrapper.find('[data-test="proxy-description"]').setValue('已拍照')

    const checkbox = wrapper.find('[data-test="proxy-is-complaint"]')
    const checkboxInput =
      checkbox.element.tagName === 'INPUT' ? checkbox : checkbox.find('input[type="checkbox"]')
    await checkboxInput.setValue(true)

    const fileInput = wrapper.find('[data-test="proxy-proof-file"]')
    const proof = new File(['png'], 'proof.png', { type: 'image/png' })
    Object.defineProperty(fileInput.element, 'files', { value: [proof], configurable: true })
    await fileInput.trigger('change')
    await flushPromises()
    expect(api.uploadAttachment).toHaveBeenCalledWith(proof, 'image/png', expect.any(String))
    expect(wrapper.find('[data-test="proxy-proof-list"]').exists()).toBe(true)

    const returnRadio = wrapper.findAll('.el-radio-button').find((node) => node.text() === '退货退款')
    if (!returnRadio) throw new Error('缺少退货退款选项')
    await returnRadio.find('input').setValue(true)
    await flushPromises()

    await wrapper.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()

    expect(api.createAfterSale).toHaveBeenCalledTimes(1)
    const [orderNo, body, actingCustomerId, key] = api.createAfterSale.mock.calls[0]
    expect(orderNo).toBe('XS202612210001')
    expect(actingCustomerId).toBe(5)
    expect(typeof key).toBe('string')
    expect(body).toEqual({
      kind: 'return_refund',
      reason: '破损',
      description: '已拍照',
      is_complaint: true,
      proof_file_ids: [88],
      items: [{ order_item_id: 11, qty: 1, refund_cent: 9_650 }],
    })
    // 成功后刷新列表并打开新建售后详情。
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(2)
    expect(api.fetchAfterSaleDetail).toHaveBeenCalledWith('AS202612210009')
    expect(wrapper.find('[data-test="detail-proofs"]').exists()).toBe(true)
  })

  it('代客发起：客户列表不可用时回退手输客户 ID 并明确提示', async () => {
    endpoints.fetchAdminCustomers.mockRejectedValue(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-c' }),
    )
    const wrapper = await mountView()
    await openProxyDialog(wrapper)

    expect(wrapper.find('[data-test="proxy-customer-select"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="proxy-customer-hint"]').text()).toContain('customer.view')
    expect(wrapper.find('[data-test="proxy-customer-id"]').exists()).toBe(true)
  })

  it('代客发起：重复点击只发一次；网络/5xx 失败重试复用同一幂等键', async () => {
    const wrapper = await mountView()
    await openProxyDialog(wrapper)
    await fillProxyMinimal(wrapper)

    let resolveCreate!: (value: AfterSale) => void
    api.createAfterSale.mockReturnValueOnce(
      new Promise<AfterSale>((resolve) => {
        resolveCreate = resolve
      }),
    )
    await wrapper.find('[data-test="proxy-submit"]').trigger('click')
    await wrapper.find('[data-test="proxy-submit"]').trigger('click')
    expect(api.createAfterSale).toHaveBeenCalledTimes(1)
    const pendingKey = api.createAfterSale.mock.calls[0][3]
    resolveCreate(afterSale({ after_sale_no: 'AS202612210010' }))
    await flushPromises()
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(2)

    // 失败重试：500 保留同一把幂等键。
    api.createAfterSale.mockRejectedValueOnce(
      new ApiError({ status: 500, code: 'INTERNAL_ERROR', message: '服务异常', requestId: 'req-500' }),
    )
    api.createAfterSale.mockResolvedValueOnce(afterSale({ after_sale_no: 'AS202612210011' }))
    const retry = await mountView()
    await openProxyDialog(retry)
    await fillProxyMinimal(retry)
    await retry.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()
    expect(api.createAfterSale).toHaveBeenCalledTimes(2)
    const firstKey = api.createAfterSale.mock.calls[1][3]
    expect(typeof firstKey).toBe('string')
    expect(firstKey).not.toBe(pendingKey)
    await retry.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()
    expect(api.createAfterSale).toHaveBeenCalledTimes(3)
    expect(api.createAfterSale.mock.calls[2][3]).toBe(firstKey)
  })

  it('代客发起：422 按 details[].field 定位控件与明细行', async () => {
    api.createAfterSale.mockRejectedValue(
      new ApiError({
        status: 422,
        code: 'VALIDATION_FAILED',
        message: '参数校验失败',
        requestId: 'req-422',
        details: [
          { field: 'reason', reason: '售后原因不能为空' },
          { field: 'items[0].qty', reason: '申请数量 1 超过可申请数量 0' },
          { field: 'items[0].refund_cent', reason: '申请退款 9600 分超过可退金额 0 分' },
          { field: 'proof_file_ids', reason: '举证文件 id 必须为正数' },
          { field: 'X-Acting-Customer-Id', reason: '后台代客发起售后必须指定客户' },
        ],
      }),
    )
    const wrapper = await mountView()
    await openProxyDialog(wrapper)
    await fillProxyMinimal(wrapper)
    await wrapper.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()

    expect(api.createAfterSale).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-test="proxy-reason-error"]').text()).toContain('售后原因不能为空')
    expect(wrapper.find('[data-test="proxy-line-qty-error"]').text()).toContain('超过可申请数量')
    expect(wrapper.find('[data-test="proxy-line-refund-error"]').text()).toContain('超过可退金额')
    expect(wrapper.find('[data-test="proxy-proof-error"]').text()).toContain('举证文件 id 必须为正数')
    expect(wrapper.find('[data-test="proxy-customer-error"]').text()).toContain('必须指定客户')
  })

  it('代客发起：409 读顶层 current_status / allowed_actions 提示并刷新列表', async () => {
    const warnSpy = vi
      .spyOn(ElMessage, 'warning')
      .mockImplementation(() => ({ close: () => {} }) as never)
    api.createAfterSale.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '订单状态不允许',
        requestId: 'req-409',
        currentStatus: 'closed',
        allowedActions: ['initiate_refund'],
      }),
    )
    const wrapper = await mountView()
    await openProxyDialog(wrapper)
    await fillProxyMinimal(wrapper)
    await wrapper.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()

    const messages = warnSpy.mock.calls.map((call) => String(call[0]))
    expect(messages.some((text) => text.includes('closed') && text.includes('initiate_refund'))).toBe(
      true,
    )
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(2)
    warnSpy.mockRestore()
  })

  it('代客发起：客诉勾选框缺省勾选并真正落入请求体；取消勾选传 is_complaint=false', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.createAfterSale.mockResolvedValue(afterSale({ after_sale_no: 'AS202612210012' }))
    api.fetchAfterSaleDetail.mockResolvedValue(afterSale({ after_sale_no: 'AS202612210012' }))
    const wrapper = await mountView()
    await openProxyDialog(wrapper)
    await fillProxyMinimal(wrapper)

    // 缺省勾选 → 请求体 is_complaint=true（后端落 is_complaint=true）。
    await wrapper.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()
    expect(api.createAfterSale).toHaveBeenCalledTimes(1)
    expect(api.createAfterSale.mock.calls[0][1].is_complaint).toBe(true)

    // 取消勾选 → 请求体 is_complaint=false（不是空操作）。
    const second = await mountView()
    await openProxyDialog(second)
    await fillProxyMinimal(second)
    const checkbox = second.find('[data-test="proxy-is-complaint"]')
    const checkboxInput =
      checkbox.element.tagName === 'INPUT' ? checkbox : checkbox.find('input[type="checkbox"]')
    await checkboxInput.setValue(false)
    await second.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()
    expect(api.createAfterSale).toHaveBeenCalledTimes(2)
    expect(api.createAfterSale.mock.calls[1][1].is_complaint).toBe(false)
  })

  it('代客发起：退款金额口径 ≥ 0.01 元（0 元/负数被拒、0.01 元可提交为 1 分）', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.createAfterSale.mockResolvedValue(afterSale({ after_sale_no: 'AS202612210013' }))
    api.fetchAfterSaleDetail.mockResolvedValue(afterSale({ after_sale_no: 'AS202612210013' }))

    // 0 元：前端直接拦截，不发请求，提示至少 1 分（与后端 422 / 契约 minimum: 1 同口径）。
    const zero = await mountView()
    await openProxyDialog(zero)
    await fillProxyMinimal(zero, { refund: '0' })
    await zero.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()
    expect(api.createAfterSale).not.toHaveBeenCalled()
    expect(zero.find('[data-test="proxy-line-refund-error"]').text()).toContain('至少 1 分')

    const negative = await mountView()
    await openProxyDialog(negative)
    await fillProxyMinimal(negative, { refund: '-1' })
    await negative.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()
    expect(api.createAfterSale).not.toHaveBeenCalled()
    expect(negative.find('[data-test="proxy-line-refund-error"]').text()).toContain('≥ 0.01')

    // 0.01 元 = 1 分是合法下限，可提交。
    const wrapper = await mountView()
    await openProxyDialog(wrapper)
    await fillProxyMinimal(wrapper, { refund: '0.01' })
    await wrapper.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()
    expect(api.createAfterSale).toHaveBeenCalledTimes(1)
    expect(api.createAfterSale.mock.calls[0][1].items[0].refund_cent).toBe(1)
  })

  it('代客发起：403 页面提示且不刷新列表', async () => {
    const warnSpy = vi
      .spyOn(ElMessage, 'warning')
      .mockImplementation(() => ({ close: () => {} }) as never)
    api.createAfterSale.mockRejectedValue(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const wrapper = await mountView()
    await openProxyDialog(wrapper)
    await fillProxyMinimal(wrapper)
    await wrapper.find('[data-test="proxy-submit"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-test="proxy-error"]').text()).toContain('无代客发起售后权限')
    expect(warnSpy).toHaveBeenCalled()
    expect(api.fetchAdminAfterSales).toHaveBeenCalledTimes(1)
    warnSpy.mockRestore()
  })

  // B 片（PC 轻列表页批）：页头 → 卡内筛选 → 块头 → 表 → 分页，两个页签同构
  it('B 片布局：PageHeader + 筛选在列表卡首行 + 块头随页签切换', async () => {
    api.fetchAdminAfterSales.mockResolvedValue(paged([afterSale()]))
    api.fetchAdminRefunds.mockResolvedValue(
      paged([
        {
          refund_no: 'TK202612210001',
          order_no: 'XS202612210001',
          amount_cent: 3_000,
          channel: 'wechat',
          status: 'processing',
          out_refund_no: 'WX202612210001',
          refund_id: 'R001',
          fail_reason: null,
          attempt_no: 1,
          refund_person: null,
          payee: null,
          voucher_file_id: null,
          remark: null,
          confirmed_at: null,
          finished_at: null,
          allowed_actions: [],
        },
      ]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('.page-head--light .page-title').text()).toBe('售后与退款')
    const card = wrapper.find('.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.card-toolbar').exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toBe('售后单')
    expect(card.find('.el-card__header').exists()).toBe(false)
    expect(card.find('.list-pager').exists()).toBe(true)

    await switchTab(wrapper, '退款单')
    expect(wrapper.find('.list-card .blockhead__title').text()).toBe('退款单')
  })
})
