import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { nextTick } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import PurchaseView from './PurchaseView.vue'

const session = vi.hoisted(() => ({
  permissions: [] as string[],
  canViewCost: false,
}))

const api = vi.hoisted(() => ({
  fetchPurchaseOrders: vi.fn(),
  fetchPurchaseReceipts: vi.fn(),
  fetchPurchaseReturns: vi.fn(),
  fetchSupplierPayments: vi.fn(),
  fetchSuppliers: vi.fn(),
  fetchSupplierSettlements: vi.fn(),
  fetchSupplierReconciliation: vi.fn(),
  fetchPurchaseOrderDetail: vi.fn(),
  fetchPurchaseReceiptDetail: vi.fn(),
  fetchPurchaseReturnDetail: vi.fn(),
  fetchSupplierLedger: vi.fn(),
  createPurchaseOrder: vi.fn(),
  createPurchaseReceipt: vi.fn(),
  createPurchaseReturn: vi.fn(),
  createSupplierPayment: vi.fn(),
  createSupplierSettlement: vi.fn(),
  createSupplier: vi.fn(),
  updateSupplier: vi.fn(),
  setSupplierStatus: vi.fn(),
  submitPurchaseOrder: vi.fn(),
  closePurchaseOrder: vi.fn(),
  cancelPurchaseOrder: vi.fn(),
  confirmPurchaseReceipt: vi.fn(),
  confirmPurchaseReturn: vi.fn(),
  confirmSupplierPayment: vi.fn(),
  confirmSupplierSettlement: vi.fn(),
  voidSupplierSettlement: vi.fn(),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
  useSession: () => ({ state: { me: { can_view_cost: session.canViewCost } } }),
}))

vi.mock('@/api/m4', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/m4')>()),
  ...api,
}))

vi.mock('@/api/endpoints', () => ({
  createExportJob: vi.fn(async () => ({ job_no: 'EX0001' })),
  confirmManualStockIn: vi.fn(),
  createManualStockIn: vi.fn(),
  fetchManualStockIn: vi.fn(),
  fetchManualStockIns: vi.fn(),
}))

function paged<T>(items: T[]): { items: T[]; page: { page: number; page_size: number; total: number } } {
  return { items, page: { page: 1, page_size: 20, total: items.length } }
}

function purchaseOrder(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    po_no: 'CG202612210001',
    supplier_id: 7,
    warehouse_id: 3,
    business_date: '2026-12-21',
    status: 'draft',
    total_amount_cent: 240_000,
    remark: null,
    received_base: 0,
    open_base: 24,
    items: [],
    ...overrides,
  }
}

let routeQuery: Record<string, string> = {}

const TAB_KEYS: Record<string, string> = {
  '采购单': 'orders',
  '入库单': 'receipts',
  '退货单': 'returns',
  '付款/收回退款': 'payments',
  '供应商对账单': 'settlements',
  '供应商档案': 'suppliers',
  '往来对账': 'reconciliation',
}

async function mountView() {
  const queryRoute = createQueryRoute()
  routeQuery = queryRoute.query
  const wrapper = mount(PurchaseView, {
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
  session.permissions = ['purchase.view', 'purchase.manage', 'purchase.pay', 'finance.reconcile']
  session.canViewCost = false
  api.fetchPurchaseOrders.mockResolvedValue(paged([]))
  api.fetchPurchaseReceipts.mockResolvedValue(paged([]))
  api.fetchPurchaseReturns.mockResolvedValue(paged([]))
  api.fetchSupplierPayments.mockResolvedValue(paged([]))
  api.fetchSuppliers.mockResolvedValue(paged([]))
  api.fetchSupplierSettlements.mockResolvedValue(paged([]))
  api.fetchSupplierReconciliation.mockResolvedValue(paged([]))
  api.fetchPurchaseOrderDetail.mockResolvedValue(purchaseOrder())
  api.fetchSupplierLedger.mockResolvedValue(paged([]))
})

describe('采购与供应商页（组件）', () => {
  it('采购单列表与行内动作按 allowed_actions 渲染', async () => {
    api.fetchPurchaseOrders.mockResolvedValue(
      paged([
        purchaseOrder({ allowed_actions: ['submit_purchase'] }),
        purchaseOrder({ po_no: 'CG202612210002', status: 'completed', allowed_actions: [] }),
      ]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="orders-table"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('CG202612210001')
    expect(wrapper.text()).toContain('CG202612210002')
    // 只有第一行带 submit_purchase：提交按钮只出现一次，关闭/取消都不出现。
    expect(wrapper.findAll('[data-test="submit-order"]')).toHaveLength(1)
    expect(wrapper.find('[data-test="close-order"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="cancel-order"]').exists()).toBe(false)
  })

  it('无 purchase.manage 授权项时行内写动作不渲染', async () => {
    session.permissions = ['purchase.view']
    api.fetchPurchaseOrders.mockResolvedValue(
      paged([purchaseOrder({ allowed_actions: ['submit_purchase', 'cancel_purchase'] })]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="submit-order"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="cancel-order"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="open-order"]').exists()).toBe(false)
  })

  it('行不带 allowed_actions 时按契约状态闭集渲染', async () => {
    api.fetchPurchaseOrders.mockResolvedValue(paged([purchaseOrder({ status: 'submitted' })]))
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="submit-order"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="close-order"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="cancel-order"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="receive-order"]').exists()).toBe(true)
  })

  it('成本列需 can_view_cost 与 cost.view 双条件', async () => {
    api.fetchPurchaseReturns.mockResolvedValue(
      paged([
        {
          return_no: 'TH202612210001',
          receipt_no: 'RK202612210001',
          supplier_id: 7,
          warehouse_id: 3,
          business_date: '2026-12-21',
          status: 'draft',
          total_qty_base: 2,
          total_amount_cent: 24_000,
          total_cost_value: '200.00000000',
          price_diff_cent: -4_000,
          reason: '破损',
          evidence_file_id: null,
          confirmed_at: null,
        },
      ]),
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '退货单')

    expect(wrapper.text()).not.toContain('退货成本')
    expect(wrapper.text()).not.toContain('价差')

    session.permissions = [...session.permissions, 'cost.view']
    session.canViewCost = true
    const allowed = await mountView()
    await switchTab(allowed, '退货单')
    expect(allowed.text()).toContain('退货成本')
    expect(allowed.text()).toContain('价差')
  })

  it('409 读顶层状态提示并刷新列表', async () => {
    api.fetchPurchaseOrders.mockResolvedValue(paged([purchaseOrder()]))
    api.submitPurchaseOrder.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '已被并发提交',
        requestId: 'req-409',
        currentStatus: 'submitted',
        allowedActions: ['close_purchase'],
      }),
    )
    const wrapper = await mountView()
    expect(api.fetchPurchaseOrders).toHaveBeenCalledTimes(1)

    await wrapper.find('[data-test="submit-order"]').trigger('click')
    await flushPromises()

    expect(api.submitPurchaseOrder).toHaveBeenCalledTimes(1)
    // 409 → 刷新：列表接口被再次调用。
    expect(api.fetchPurchaseOrders).toHaveBeenCalledTimes(2)
  })

  it('403 只提示无权限，不刷新', async () => {
    api.fetchPurchaseOrders.mockRejectedValue(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const wrapper = await mountView()

    expect(wrapper.text()).toContain('无采购查看权限')
    expect(api.fetchPurchaseOrders).toHaveBeenCalledTimes(1)
  })

  it('新建采购单提交契约请求体并带幂等键', async () => {
    api.createPurchaseOrder.mockResolvedValue(purchaseOrder())
    const wrapper = await mountView()

    await wrapper.find('[data-test="open-order"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="order-supplier"]').setValue('7')
    await wrapper.find('[data-test="order-warehouse"]').setValue('3')
    await wrapper.find('[data-test="order-line-sku"]').setValue('SKU-001')
    await wrapper.find('[data-test="order-line-unit"]').setValue('箱')
    await wrapper.find('[data-test="order-line-qty"]').setValue('2')
    await wrapper.find('[data-test="order-line-price"]').setValue('120.00')
    await wrapper.find('[data-test="submit-order"]').trigger('click')
    await flushPromises()

    expect(api.createPurchaseOrder).toHaveBeenCalledTimes(1)
    const [body, key] = api.createPurchaseOrder.mock.calls[0]
    expect(body).toEqual({
      supplier_id: 7,
      warehouse_id: 3,
      business_date: undefined,
      remark: '',
      items: [{ sku_code: 'SKU-001', unit_name: '箱', qty_ordered: 2, unit_price_cent: 12_000 }],
    })
    expect(typeof key).toBe('string')
    expect(key.length).toBeGreaterThan(8)
  })

  it('关闭采购单剩余必须带原因与幂等键', async () => {
    api.fetchPurchaseOrders.mockResolvedValue(
      paged([purchaseOrder({ status: 'submitted', allowed_actions: ['close_purchase'] })]),
    )
    api.closePurchaseOrder.mockResolvedValue(purchaseOrder({ status: 'closed' }))
    const wrapper = await mountView()

    await wrapper.find('[data-test="close-order"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="close-reason"]').setValue('供应商缺货')
    await wrapper.find('[data-test="submit-close"]').trigger('click')
    await flushPromises()

    expect(api.closePurchaseOrder).toHaveBeenCalledTimes(1)
    const [poNo, reason, key] = api.closePurchaseOrder.mock.calls[0]
    expect(poNo).toBe('CG202612210001')
    expect(reason).toBe('供应商缺货')
    expect(typeof key).toBe('string')
  })

  it('登记供应商付款带方式、凭证与幂等键', async () => {
    api.createSupplierPayment.mockResolvedValue({ payment_no: 'FK202612210001' })
    const wrapper = await mountView()
    await switchTab(wrapper, '付款/收回退款')

    await wrapper.find('[data-test="open-payment"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="payment-supplier"]').setValue('7')
    await wrapper.find('[data-test="payment-amount"]').setValue('1200.00')
    await wrapper.find('[data-test="attachment-id"]').setValue('42')
    await wrapper.find('[data-test="submit-payment"]').trigger('click')
    await flushPromises()

    expect(api.createSupplierPayment).toHaveBeenCalledTimes(1)
    const [body, key] = api.createSupplierPayment.mock.calls[0]
    expect(body).toEqual({
      supplier_id: 7,
      kind: 'payment',
      amount_cent: 120_000,
      business_date: undefined,
      method: 'bank',
      voucher_file_id: 42,
      note: '',
    })
    expect(typeof key).toBe('string')
  })

  it('对账单动作读行内 allowed_actions，导出按钮按 export.execute 显示', async () => {
    api.fetchSupplierSettlements.mockResolvedValue(
      paged([
        {
          id: 9,
          supplier_id: 7,
          period_start: '2026-12-01',
          period_end: '2026-12-15',
          status: 'draft',
          opening_balance_cent: 0,
          receipt_cent: 100_000,
          return_cent: 0,
          payment_cent: 0,
          supplier_refund_cent: 0,
          adjustment_cent: 0,
          closing_balance_cent: 100_000,
          allowed_actions: ['confirm_settlement', 'void_settlement'],
        },
      ]),
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '供应商对账单')

    expect(wrapper.find('[data-test="confirm-settlement"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="void-settlement"]').exists()).toBe(true)

    await switchTab(wrapper, '往来对账')
    expect(wrapper.find('[data-test="export-reconciliation"]').exists()).toBe(false)
    session.permissions = [...session.permissions, 'export.execute']
    const allowed = await mountView()
    await switchTab(allowed, '往来对账')
    expect(allowed.find('[data-test="export-reconciliation"]').exists()).toBe(true)
  })

  it('供应商对账导出走统一入口 createExportJob（reconciliation_suppliers）', async () => {
    session.permissions = [...session.permissions, 'export.execute']
    api.fetchSupplierReconciliation.mockResolvedValue(paged([]))
    const { createExportJob } = await import('@/api/endpoints')
    const wrapper = await mountView()
    await switchTab(wrapper, '往来对账')
    // P2：断言导出 filters.supplier_id 与筛选输入一致（之前只断言 export_type）。
    // 「供应商 id」是共享工具栏第一个 el-input；setValue 触发 v-model 更新。
    const supplierInputs = wrapper.findAll('.card-toolbar input')
    expect(supplierInputs.length).toBeGreaterThan(0)
    await supplierInputs[0].setValue('7')
    await wrapper.find('[data-test="export-reconciliation"]').trigger('click')
    await flushPromises()
    expect(createExportJob).toHaveBeenCalledTimes(1)
    const [body] = (createExportJob as ReturnType<typeof vi.fn>).mock.calls[0] ?? []
    expect(body.export_type).toBe('reconciliation_suppliers')
    expect(body.filters.supplier_id).toBe(7)
  })

  it('采购单详情抽屉渲染明细', async () => {
    api.fetchPurchaseOrders.mockResolvedValue(paged([purchaseOrder()]))
    api.fetchPurchaseOrderDetail.mockResolvedValue(
      purchaseOrder({
        items: [
          {
            id: 11,
            line_no: 1,
            sku_id: 5,
            qty_ordered: 2,
            qty_base_ordered: 24,
            unit_price_cent: 12_000,
            amount_cent: 24_000,
            qty_received_base: 0,
            open_base: 24,
          },
        ],
      }),
    )
    const wrapper = await mountView()

    const detailButton = wrapper.findAll('button').find((node) => node.text() === '详情')
    if (!detailButton) throw new Error('详情按钮不存在')
    await detailButton.trigger('click')
    await flushPromises()

    expect(api.fetchPurchaseOrderDetail).toHaveBeenCalledWith('CG202612210001')
    expect(wrapper.find('[data-test="detail-items"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('采购单号')
  })

  it('列表卡骨架：轻页头 / 块头 / 卡内首行工具栏 / 沉底分页', async () => {
    api.fetchPurchaseOrders.mockResolvedValue(paged([purchaseOrder()]))
    const wrapper = await mountView()

    expect(wrapper.find('.page-head--light').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .blockhead').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .card-toolbar').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .pager').exists()).toBe(false)
    expect(wrapper.find('.el-card.list-card .list-pager').exists()).toBe(true)
    // 块头只留页签名 + 说明，条数只由分页器承担
    expect(wrapper.find('.blockhead__hint').text()).not.toContain('共')
    expect(wrapper.find('.list-pager .el-pagination').exists()).toBe(true)
    // 筛选不再单开一张卡（改为列表卡首行）
    expect(wrapper.find('.el-card.filter-card').exists()).toBe(false)
  })

  it('金额/数量列全部右对齐且带 .num（含抽屉内展示表）', async () => {
    api.fetchPurchaseOrders.mockResolvedValue(paged([purchaseOrder({ open_base: 20 })]))
    api.fetchPurchaseOrderDetail.mockResolvedValue(
      purchaseOrder({
        items: [
          {
            id: 11,
            sku_id: 5,
            qty_ordered: 2,
            qty_base_ordered: 24,
            unit_price_cent: 12_000,
            amount_cent: 24_000,
            qty_received_base: 0,
            open_base: 24,
          },
        ],
      }),
    )
    const wrapper = await mountView()

    const rightCells = wrapper.findAll('td.el-table__cell.is-right')
    expect(rightCells.length).toBeGreaterThan(0)
    for (const cell of rightCells) {
      expect(cell.element.querySelector('.num'), cell.text()).not.toBeNull()
    }

    const detailButton = wrapper.findAll('button').find((node) => node.text() === '详情')
    if (!detailButton) throw new Error('详情按钮不存在')
    await detailButton.trigger('click')
    await flushPromises()

    const drawerRightCells = wrapper.findAll('.el-drawer td.el-table__cell.is-right')
    expect(drawerRightCells.length).toBeGreaterThan(0)
    for (const cell of drawerRightCells) {
      expect(cell.element.querySelector('.num'), cell.text()).not.toBeNull()
    }
  })
})
