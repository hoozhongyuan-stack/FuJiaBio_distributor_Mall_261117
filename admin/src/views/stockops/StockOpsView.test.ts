import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { nextTick } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import StockOpsView from './StockOpsView.vue'

const session = vi.hoisted(() => ({
  permissions: [] as string[],
  canViewCost: false,
}))

const api = vi.hoisted(() => ({
  fetchStockCounts: vi.fn(),
  fetchShortageTickets: vi.fn(),
  fetchTransfers: vi.fn(),
  fetchStockOutbounds: vi.fn(),
  fetchInTransit: vi.fn(),
  fetchLossSummary: vi.fn(),
  fetchStockCountDetail: vi.fn(),
  fetchTransferDetail: vi.fn(),
  fetchStockOutboundDetail: vi.fn(),
  createStockCount: vi.fn(),
  startStockCount: vi.fn(),
  recordStockCount: vi.fn(),
  confirmStockCount: vi.fn(),
  actionShortageTicket: vi.fn(),
  createTransfer: vi.fn(),
  confirmTransferOut: vi.fn(),
  receiveTransfer: vi.fn(),
  closeTransferVariance: vi.fn(),
  createStockOutbound: vi.fn(),
  confirmStockOutbound: vi.fn(),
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

function stockCount(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    count_no: 'PD202612210001',
    warehouse_id: 3,
    scope: 'all',
    status: 'draft',
    snapshot_at: null,
    started_at: null,
    confirmed_at: null,
    remark: null,
    allowed_actions: ['start_count'],
    items: [],
    ...overrides,
  }
}

let routeQuery: Record<string, string> = {}

const TAB_KEYS: Record<string, string> = {
  '盘点单': 'counts',
  '缺货工单': 'tickets',
  '调拨单': 'transfers',
  '报损/其他出库': 'outbounds',
  '在途': 'in-transit',
  '损耗指标': 'loss',
}

async function mountView() {
  const queryRoute = createQueryRoute()
  routeQuery = queryRoute.query
  const wrapper = mount(StockOpsView, {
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
  session.permissions = ['stock.operate']
  session.canViewCost = false
  api.fetchStockCounts.mockResolvedValue(paged([]))
  api.fetchShortageTickets.mockResolvedValue(paged([]))
  api.fetchTransfers.mockResolvedValue(paged([]))
  api.fetchStockOutbounds.mockResolvedValue(paged([]))
  api.fetchInTransit.mockResolvedValue(paged([]))
  api.fetchLossSummary.mockResolvedValue(paged([]))
  api.fetchStockCountDetail.mockResolvedValue(stockCount({ status: 'counting' }))
  api.fetchTransferDetail.mockResolvedValue({
    transfer_no: 'DB202612210001',
    items: [],
    variances: [],
  })
  api.fetchStockOutboundDetail.mockResolvedValue({ outbound_no: 'CK202612210001', items: [] })
})

describe('库存作业页（组件）', () => {
  it('盘点单列表与行内动作按 allowed_actions 渲染', async () => {
    api.fetchStockCounts.mockResolvedValue(
      paged([
        stockCount(),
        stockCount({
          count_no: 'PD202612210002',
          status: 'counting',
          allowed_actions: ['record_count', 'confirm_count', 'restart_count'],
        }),
        stockCount({ count_no: 'PD202612210003', status: 'confirmed', allowed_actions: [] }),
      ]),
    )
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="counts-table"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('PD202612210001')
    expect(wrapper.findAll('[data-test="start-count"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="record-count"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="confirm-count"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-test="restart-count"]')).toHaveLength(1)
  })

  it('无 stock.operate 授权项时不渲染写动作与新建按钮', async () => {
    session.permissions = []
    api.fetchStockCounts.mockResolvedValue(paged([stockCount()]))
    const wrapper = await mountView()

    expect(wrapper.find('[data-test="start-count"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="open-count"]').exists()).toBe(false)
  })

  it('出库单成本列需 can_view_cost 与 cost.view 双条件', async () => {
    api.fetchStockOutbounds.mockResolvedValue(
      paged([
        {
          outbound_no: 'CK202612210001',
          warehouse_id: 3,
          kind: 'loss',
          status: 'draft',
          total_cost: '120.00000000',
          confirmed_at: null,
          reason: '破损',
          allowed_actions: ['confirm_stock_outbound'],
          items: [],
        },
      ]),
    )
    const hidden = await mountView()
    await switchTab(hidden, '报损/其他出库')
    expect(hidden.text()).not.toContain('总成本')

    session.permissions = ['stock.operate', 'cost.view']
    session.canViewCost = true
    const visible = await mountView()
    await switchTab(visible, '报损/其他出库')
    expect(visible.text()).toContain('总成本')
    expect(visible.text()).toContain('120.00000000')
  })

  it('409 读顶层状态提示并刷新列表', async () => {
    api.fetchStockCounts.mockResolvedValue(
      paged([stockCount({ status: 'counting', allowed_actions: ['confirm_count'] })]),
    )
    api.confirmStockCount.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STOCK_COUNT_BOOK_CHANGED',
        message: '账面已变化',
        requestId: 'req-409',
        currentStatus: 'counting',
        allowedActions: ['record_count'],
      }),
    )
    const wrapper = await mountView()
    expect(api.fetchStockCounts).toHaveBeenCalledTimes(1)

    await wrapper.find('[data-test="confirm-count"]').trigger('click')
    await flushPromises()

    expect(api.confirmStockCount).toHaveBeenCalledTimes(1)
    expect(api.fetchStockCounts).toHaveBeenCalledTimes(2)
  })

  it('403 只提示无权限，不刷新', async () => {
    api.fetchStockCounts.mockRejectedValue(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const wrapper = await mountView()

    expect(wrapper.text()).toContain('无库存作业权限')
    expect(api.fetchStockCounts).toHaveBeenCalledTimes(1)
  })

  it('新建盘点单提交契约请求体并带幂等键', async () => {
    api.createStockCount.mockResolvedValue(stockCount())
    const wrapper = await mountView()

    await wrapper.find('[data-test="open-count"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="count-warehouse"]').setValue('3')
    await wrapper.find('[data-test="submit-count"]').trigger('click')
    await flushPromises()

    expect(api.createStockCount).toHaveBeenCalledTimes(1)
    const [body, key] = api.createStockCount.mock.calls[0]
    expect(body).toEqual({
      warehouse_id: 3,
      scope: 'all',
      category_id: null,
      sku_ids: [],
      remark: '',
    })
    expect(typeof key).toBe('string')
  })

  it('录入实盘只提交填了实存的行并带幂等键', async () => {
    api.fetchStockCounts.mockResolvedValue(
      paged([stockCount({ status: 'counting', allowed_actions: ['record_count'] })]),
    )
    api.fetchStockCountDetail.mockResolvedValue(
      stockCount({
        status: 'counting',
        items: [
          {
            sku_id: 5,
            book_qty: 24,
            reserved_qty_snapshot: 4,
            counted_qty: null,
            diff_qty: 0,
            unit_cost: null,
            reason: null,
            disposition: null,
            disposition_warehouse_id: null,
            needs_disposition: false,
          },
          {
            sku_id: 6,
            book_qty: 10,
            reserved_qty_snapshot: 0,
            counted_qty: null,
            diff_qty: 0,
            unit_cost: null,
            reason: null,
            disposition: null,
            disposition_warehouse_id: null,
            needs_disposition: false,
          },
        ],
      }),
    )
    api.recordStockCount.mockResolvedValue(stockCount({ status: 'counting' }))
    const wrapper = await mountView()

    await wrapper.find('[data-test="record-count"]').trigger('click')
    await flushPromises()
    const inputs = wrapper.findAll('[data-test="record-counted"]')
    expect(inputs).toHaveLength(2)
    await inputs[0].setValue('22')
    await wrapper.find('[data-test="submit-record"]').trigger('click')
    await flushPromises()

    expect(api.recordStockCount).toHaveBeenCalledTimes(1)
    const [countNo, items, key] = api.recordStockCount.mock.calls[0]
    expect(countNo).toBe('PD202612210001')
    expect(items).toEqual([
      {
        sku_id: 5,
        counted_qty: 22,
        reason: '',
        unit_cost: null,
        disposition: null,
        disposition_warehouse_id: null,
      },
    ])
    expect(typeof key).toBe('string')
  })

  it('缺货工单处置提交 action / resolution 并带幂等键', async () => {
    api.fetchShortageTickets.mockResolvedValue(
      paged([
        {
          id: 12,
          count_id: 4,
          order_id: 9,
          warehouse_id: 3,
          sku_id: 5,
          shortage_qty: 2,
          status: 'contacting',
          result: null,
          created_at: '2026-12-21T02:00:00Z',
          allowed_actions: ['resolve_ticket', 'close_ticket'],
        },
      ]),
    )
    api.actionShortageTicket.mockResolvedValue({ id: 12, status: 'resolved_reduce' })
    const wrapper = await mountView()
    await switchTab(wrapper, '缺货工单')

    expect(wrapper.find('[data-test="contact-ticket"]').exists()).toBe(false)
    await wrapper.find('[data-test="resolve-ticket"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="ticket-result"]').setValue('客户同意减量')
    await wrapper.find('[data-test="submit-ticket"]').trigger('click')
    await flushPromises()

    expect(api.actionShortageTicket).toHaveBeenCalledTimes(1)
    const [ticketId, body, key] = api.actionShortageTicket.mock.calls[0]
    expect(ticketId).toBe(12)
    expect(body).toEqual({
      action: 'resolve',
      resolution: 'reduce',
      to_warehouse_id: null,
      result: '客户同意减量',
    })
    expect(typeof key).toBe('string')
  })

  it('调拨接收与差异核销提交契约请求体并带幂等键', async () => {
    api.fetchTransfers.mockResolvedValue(
      paged([
        {
          transfer_no: 'DB202612210001',
          from_warehouse_id: 3,
          to_warehouse_id: 4,
          business_date: '2026-12-21',
          status: 'in_transit',
          remark: null,
          in_transit_base: 12,
          allowed_actions: ['receive_transfer', 'close_variance'],
          items: [],
        },
      ]),
    )
    api.fetchTransferDetail.mockResolvedValue({
      transfer_no: 'DB202612210001',
      from_warehouse_id: 3,
      to_warehouse_id: 4,
      business_date: '2026-12-21',
      status: 'in_transit',
      remark: null,
      in_transit_base: 12,
      allowed_actions: ['receive_transfer', 'close_variance'],
      items: [
        {
          sku_id: 5,
          qty: 12,
          unit_cost: null,
          amount: null,
          qty_received: 0,
          qty_variance: 0,
          in_transit_base: 12,
        },
      ],
      variances: [],
    })
    api.receiveTransfer.mockResolvedValue({ transfer_no: 'DB202612210001' })
    api.closeTransferVariance.mockResolvedValue({ transfer_no: 'DB202612210001' })
    const wrapper = await mountView()
    await switchTab(wrapper, '调拨单')

    await wrapper.find('[data-test="receive-transfer"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="submit-receive"]').trigger('click')
    await flushPromises()

    expect(api.receiveTransfer).toHaveBeenCalledTimes(1)
    const [transferNo, lines, receiveKey] = api.receiveTransfer.mock.calls[0]
    expect(transferNo).toBe('DB202612210001')
    expect(lines).toEqual([{ sku_id: 5, qty: 12 }])
    expect(typeof receiveKey).toBe('string')

    await wrapper.find('[data-test="close-variance"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="variance-reason"]').setValue('运输破损')
    await wrapper.find('[data-test="submit-variance"]').trigger('click')
    await flushPromises()

    expect(api.closeTransferVariance).toHaveBeenCalledTimes(1)
    const [varianceNo, body, varianceKey] = api.closeTransferVariance.mock.calls[0]
    expect(varianceNo).toBe('DB202612210001')
    expect(body).toEqual({
      kind: 'loss',
      reason: '运输破损',
      items: [{ sku_id: 5, qty: 12 }],
    })
    expect(typeof varianceKey).toBe('string')
  })

  it('新建报损出库提交契约请求体并带幂等键', async () => {
    api.createStockOutbound.mockResolvedValue({ outbound_no: 'CK202612210002' })
    const wrapper = await mountView()
    await switchTab(wrapper, '报损/其他出库')

    await wrapper.find('[data-test="open-outbound"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="outbound-warehouse"]').setValue('3')
    await wrapper.find('[data-test="outbound-reason"]').setValue('临期报损')
    await wrapper.find('[data-test="outbound-line-sku"]').setValue('5')
    await wrapper.find('[data-test="outbound-line-qty"]').setValue('2')
    await wrapper.find('[data-test="submit-outbound"]').trigger('click')
    await flushPromises()

    expect(api.createStockOutbound).toHaveBeenCalledTimes(1)
    const [body, key] = api.createStockOutbound.mock.calls[0]
    expect(body).toEqual({
      warehouse_id: 3,
      kind: 'loss',
      reason: '临期报损',
      items: [{ sku_id: 5, qty: 2 }],
    })
    expect(typeof key).toBe('string')
  })

  it('列表卡骨架：轻页头 / 块头 / 卡内首行工具栏 / 沉底分页', async () => {
    api.fetchStockCounts.mockResolvedValue(paged([stockCount()]))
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

  it('金额/数量列全部右对齐且带 .num（损耗指标页签）', async () => {
    api.fetchLossSummary.mockResolvedValue(
      paged([
        {
          warehouse_id: 3,
          month: '2026-12',
          doc_count: 2,
          loss_qty_base: 5,
          loss_value: '12.50000000',
        },
      ]),
    )
    const wrapper = await mountView()
    await switchTab(wrapper, '损耗指标')

    const rightCells = wrapper.findAll('td.el-table__cell.is-right')
    expect(rightCells.length).toBeGreaterThan(0)
    for (const cell of rightCells) {
      expect(cell.element.querySelector('.num'), cell.text()).not.toBeNull()
    }
    // 损耗金额是 numeric(18,8) 字符串，按元保留两位，不得原样吐出 8 位小数
    expect(wrapper.find('[data-test="loss-table"]').text()).toContain('12.50')
    expect(wrapper.find('[data-test="loss-table"]').text()).not.toContain('12.50000000')
  })
})
