import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { nextTick } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import type {
  ArchiveBatch,
  ArchiveBatchList,
  ArchivedOrderList,
  ArchivedOrderRow,
  ArchivedStockList,
  ArchivedStockRow,
} from '@/api/types'

import ArchiveView from './ArchiveView.vue'

const api = vi.hoisted(() => ({
  fetchArchiveBatches: vi.fn(),
  createArchiveBatch: vi.fn(),
  fetchArchiveBatch: vi.fn(),
  cancelArchiveBatch: vi.fn(),
  fetchArchivedOrders: vi.fn(),
  fetchArchivedStock: vi.fn(),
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

function apiError(status: number, code: string, currentStatus?: string) {
  return new ApiError({
    status,
    code,
    message: '请求失败',
    requestId: `req-${status}`,
    currentStatus,
  })
}

function batch(overrides: Partial<ArchiveBatch> = {}): ArchiveBatch {
  return {
    batch_no: 'AR202612210001',
    archive_type: 'orders',
    retention_months: 24,
    cutoff_at: '2024-12-21T00:00:00Z',
    status: 'completed',
    row_count: 2,
    amount_cent: 3000,
    qty_total: 0,
    cost_total: '0.00000000',
    cost_visible: true,
    error: null,
    created_by: 1,
    started_at: '2026-12-21T00:00:01Z',
    processing_at: null,
    finished_at: '2026-12-21T00:00:02Z',
    created_at: '2026-12-21T00:00:00Z',
    updated_at: '2026-12-21T00:00:02Z',
    ...overrides,
  }
}

function batchList(items: ArchiveBatch[]): ArchiveBatchList {
  return { items, page: { page: 1, page_size: 20, total: items.length } }
}

function archivedOrder(overrides: Partial<ArchivedOrderRow> = {}): ArchivedOrderRow {
  return {
    order_id: 501,
    order_no: 'XS-OLD-001',
    customer_id: 9,
    customer_name: '老客户',
    salesperson_id: null,
    warehouse_id: 2,
    warehouse_code: 'W2',
    warehouse_name: '二号仓',
    status: 'completed',
    payment_method: 'online',
    goods_amount_cent: 30000,
    discount_cent: 0,
    payable_cent: 30000,
    paid_cent: 25000,
    collected_cent: 0,
    refunded_cent: 5000,
    placed_at: '2024-01-10T02:00:00Z',
    closed_reason: null,
    batch_id: 1,
    archived_at: '2026-12-21T00:00:02Z',
    ...overrides,
  }
}

function orderList(items: ArchivedOrderRow[]): ArchivedOrderList {
  return { items, page: { page: 1, page_size: 20, total: items.length } }
}

function archivedStock(overrides: Partial<ArchivedStockRow> = {}): ArchivedStockRow {
  return {
    movement_id: 8801,
    warehouse_id: 2,
    warehouse_code: 'W2',
    warehouse_name: '二号仓',
    sku_id: 7,
    sku_code: 'SKU-7',
    product_name: '老商品',
    kind: 'purchase_in',
    qty_delta: 10,
    reserved_delta: 0,
    unit_cost: '2.00000000',
    amount_delta: '20.00000000',
    ref_type: null,
    ref_id: null,
    ref_no: null,
    reason: null,
    created_at: '2024-01-10T02:00:00Z',
    batch_id: 2,
    archived_at: '2026-12-21T00:00:02Z',
    ...overrides,
  }
}

function stockList(items: ArchivedStockRow[], costVisible = true): ArchivedStockList {
  return {
    items,
    page: { page: 1, page_size: 20, total: items.length },
    cost_visible: costVisible,
  }
}

let routeQuery: Record<string, string> = {}

const TAB_KEYS: Record<string, string> = {
  '归档批次': 'batches',
  '订单冷表': 'orders',
  '库存流水冷表': 'stock',
}

async function mountView() {
  const queryRoute = createQueryRoute()
  routeQuery = queryRoute.query
  const wrapper = mount(ArchiveView, {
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
  api.fetchArchiveBatches.mockResolvedValue(batchList([]))
  api.fetchArchivedOrders.mockResolvedValue(orderList([]))
  api.fetchArchivedStock.mockResolvedValue(stockList([]))
})

describe('ArchiveView 归档中心（M5-05）', () => {
  it('加载归档批次并创建（带类型与幂等键），创建后刷新列表', async () => {
    api.fetchArchiveBatches.mockResolvedValue(batchList([batch()]))
    const wrapper = await mountView()
    expect(api.fetchArchiveBatches).toHaveBeenCalledWith({ page: 1, page_size: 20 })
    expect(wrapper.text()).toContain('AR202612210001')
    expect(wrapper.text()).toContain('已完成')
    expect(wrapper.text()).toContain('2 单 / 实付合计 3000 分')

    api.createArchiveBatch.mockResolvedValue(
      batch({ batch_no: 'AR202612210002', archive_type: 'stock', status: 'pending', row_count: 0 }),
    )
    await wrapper.find('[data-test="archive-type"]').setValue('stock')
    await wrapper.find('[data-test="create-archive-batch"]').trigger('click')
    await flushPromises()
    expect(api.createArchiveBatch).toHaveBeenCalledTimes(1)
    const [body, key] = api.createArchiveBatch.mock.calls[0] ?? []
    expect(body).toEqual({ archive_type: 'stock' })
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(wrapper.find('[data-test="batch-notice"]').text()).toContain('AR202612210002')
    expect(api.fetchArchiveBatches.mock.calls.length).toBeGreaterThanOrEqual(2)
  })

  it('批次详情调用详情端点；409 展示 current_status 并刷新', async () => {
    api.fetchArchiveBatches.mockResolvedValue(batchList([batch()]))
    api.fetchArchiveBatch.mockResolvedValue(batch())
    const wrapper = await mountView()
    await wrapper.find('[data-test="batch-detail"]').trigger('click')
    await flushPromises()
    expect(api.fetchArchiveBatch).toHaveBeenCalledWith('AR202612210001')

    api.createArchiveBatch.mockRejectedValueOnce(apiError(409, 'STATE_CONFLICT', 'running'))
    await wrapper.find('[data-test="create-archive-batch"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="batch-error"]').text()).toContain('running')
    expect(mockedMessage.error).toHaveBeenCalled()
  })

  it('批次 403 展示 archive.manage 提示', async () => {
    api.fetchArchiveBatches.mockRejectedValue(apiError(403, 'FORBIDDEN'))
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="batch-forbidden"]').text()).toContain('archive.manage')
  })

  it('待执行批次可手工取消（带幂等键）并刷新；成本隐藏时不展示成本值', async () => {
    api.fetchArchiveBatches.mockResolvedValue(
      batchList([
        batch({ batch_no: 'AR202612210003', archive_type: 'stock', status: 'pending', cost_total: null, cost_visible: false }),
      ]),
    )
    api.cancelArchiveBatch.mockResolvedValue(
      batch({ batch_no: 'AR202612210003', archive_type: 'stock', status: 'failed', cost_total: null, cost_visible: false, error: '手工取消归档批次' }),
    )
    const wrapper = await mountView()
    expect(wrapper.text()).toContain('成本已隐藏')
    await wrapper.find('[data-test="batch-cancel"]').trigger('click')
    await flushPromises()
    expect(api.cancelArchiveBatch).toHaveBeenCalledTimes(1)
    const [batchNo, key] = api.cancelArchiveBatch.mock.calls[0] ?? []
    expect(batchNo).toBe('AR202612210003')
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(wrapper.find('[data-test="batch-notice"]').text()).toContain('AR202612210003')
    expect(api.fetchArchiveBatches.mock.calls.length).toBeGreaterThanOrEqual(2)
  })

  it('订单冷表：缺日期本地拦截不发请求；填区间与仓库后查询并展示', async () => {
    api.fetchArchivedOrders.mockResolvedValue(orderList([archivedOrder()]))
    const wrapper = await mountView()
    await switchTab(wrapper, '订单冷表')
    expect(wrapper.find('[data-test="orders-error"]').text()).toContain('必须提供开始与结束日期')
    expect(api.fetchArchivedOrders).not.toHaveBeenCalled()

    await wrapper.find('[data-test="orders-from"]').setValue('2024-01-01')
    await wrapper.find('[data-test="orders-to"]').setValue('2024-12-31')
    await wrapper.find('[data-test="orders-warehouse"]').setValue('2')
    await wrapper.find('[data-test="search-orders"]').trigger('click')
    await flushPromises()
    expect(api.fetchArchivedOrders).toHaveBeenCalledTimes(1)
    expect(api.fetchArchivedOrders.mock.calls[0]?.[0]).toEqual({
      from: '2024-01-01',
      to: '2024-12-31',
      warehouse_id: 2,
      page: 1,
      page_size: 20,
    })
    const text = wrapper.text()
    expect(text).toContain('XS-OLD-001')
    expect(text).toContain('老客户')
    expect(text).toContain('300.00')
    expect(text).toContain('250.00')
    expect(text).toContain('50.00')
  })

  it('订单冷表 403 展示 archive.view 提示', async () => {
    api.fetchArchivedOrders.mockRejectedValue(apiError(403, 'FORBIDDEN'))
    const wrapper = await mountView()
    await switchTab(wrapper, '订单冷表')
    await wrapper.find('[data-test="orders-from"]').setValue('2024-01-01')
    await wrapper.find('[data-test="orders-to"]').setValue('2024-12-31')
    await wrapper.find('[data-test="search-orders"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="orders-forbidden"]').text()).toContain('archive.view')
  })

  it('库存流水冷表：成本可见展示两位小数；成本不可见隐藏并提示', async () => {
    api.fetchArchivedStock.mockResolvedValueOnce(stockList([archivedStock()], true))
    const wrapper = await mountView()
    await switchTab(wrapper, '库存流水冷表')
    await wrapper.find('[data-test="stock-from"]').setValue('2024-01-01')
    await wrapper.find('[data-test="stock-to"]').setValue('2024-12-31')
    await wrapper.find('[data-test="stock-warehouse"]').setValue('2')
    await wrapper.find('[data-test="stock-sku"]').setValue('7')
    await wrapper.find('[data-test="search-stock"]').trigger('click')
    await flushPromises()
    expect(api.fetchArchivedStock.mock.calls[0]?.[0]).toEqual({
      from: '2024-01-01',
      to: '2024-12-31',
      warehouse_id: 2,
      sku_id: 7,
      page: 1,
      page_size: 20,
    })
    let text = wrapper.text()
    expect(text).toContain('SKU-7')
    expect(text).toContain('2.00')
    expect(text).toContain('20.00')
    expect(wrapper.find('[data-test="stock-cost-hidden"]').exists()).toBe(false)

    api.fetchArchivedStock.mockResolvedValueOnce(
      stockList([archivedStock({ unit_cost: null, amount_delta: null })], false),
    )
    await wrapper.find('[data-test="search-stock"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="stock-cost-hidden"]').exists()).toBe(true)
    text = wrapper.find('[data-test="stock-table"]').text()
    expect(text).toContain('—')
  })

  it('库存流水冷表 403 展示 archive.view 提示', async () => {
    api.fetchArchivedStock.mockRejectedValue(apiError(403, 'FORBIDDEN'))
    const wrapper = await mountView()
    await switchTab(wrapper, '库存流水冷表')
    await wrapper.find('[data-test="stock-from"]').setValue('2024-01-01')
    await wrapper.find('[data-test="stock-to"]').setValue('2024-12-31')
    await wrapper.find('[data-test="search-stock"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="stock-forbidden"]').text()).toContain('archive.view')
  })

  it('D 片骨架：首屏加载出 8 行 TableSkeleton（卡内 .list-card/.blockhead/.card-toolbar），加载态不出卡底', async () => {
    api.fetchArchiveBatches.mockReturnValueOnce(new Promise(() => {}))
    const wrapper = await mountView()

    const card = wrapper.find('.el-card.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toBe('归档执行')
    expect(card.find('.card-toolbar').exists()).toBe(true)
    expect(card.find('.table-skeleton').exists()).toBe(true)
    expect(card.findAll('.table-skeleton__row')).toHaveLength(8)
    expect(card.find('.el-table').exists()).toBe(false)
    expect(card.find('.list-pager').exists()).toBe(false)
  })

  it('D 片卡底：内容态保留「共 N 个批次」，空态隐藏卡底（与 B 片一致）', async () => {
    api.fetchArchiveBatches.mockResolvedValue(batchList([batch()]))
    const wrapper = await mountView()
    expect(wrapper.find('.list-pager .pager-note').text()).toBe('共 1 个批次')

    api.fetchArchiveBatches.mockResolvedValue(batchList([]))
    const emptyWrapper = await mountView()
    expect(emptyWrapper.find('.el-empty').exists()).toBe(true)
    expect(emptyWrapper.find('.list-pager').exists()).toBe(false)
  })
})
