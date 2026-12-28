import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { InventoryStockReport } from '@/api/types'
import StockQueryView from './StockQueryView.vue'

const api = vi.hoisted(() => ({ fetchInventoryStock: vi.fn() }))

vi.mock('@/api/endpoints', () => api)

function report(overrides: Partial<InventoryStockReport> = {}): InventoryStockReport {
  return {
    sku_code: 'SKU-001',
    on_hand_total: 30,
    cost_value_cent_total: 9000,
    sales_order_count: 2,
    balances: [
      { warehouse_id: 1, warehouse_name: '总仓', on_hand: 10, reserved: 2, cost_value_cent: 3000 },
      { warehouse_id: 2, warehouse_name: '分仓', on_hand: 20, reserved: 5, cost_value_cent: 6000 },
    ],
    movements: [
      {
        movement_id: 1,
        warehouse_id: 1,
        kind: 'opening',
        qty_delta: 10,
        amount_cent: 3000,
        ref_type: null,
        ref_no: null,
      },
      {
        movement_id: 2,
        warehouse_id: 2,
        kind: 'outbound',
        qty_delta: -3,
        amount_cent: 900,
        ref_type: 'order',
        ref_no: 'XS001',
      },
    ],
    ...overrides,
  }
}

async function mountView() {
  const wrapper = mount(StockQueryView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
  await flushPromises()
  return wrapper
}

async function selectStubValue(
  wrapper: Awaited<ReturnType<typeof mountView>>,
  test: string,
  value: unknown,
) {
  const select = wrapper.findComponent(`[data-test="${test}"]`) as unknown as {
    vm: { $emit: (event: string, payload: unknown) => void }
  }
  select.vm.$emit('update:modelValue', value)
  await flushPromises()
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchInventoryStock.mockResolvedValue(report())
})

describe('库存查询页（组件）', () => {
  it('初始为引导空态，输入规格编码后查询并展示汇总/余额/流水', async () => {
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="stock-initial"]').exists()).toBe(true)
    expect(api.fetchInventoryStock).not.toHaveBeenCalled()

    await wrapper.find('[data-test="stock-sku-code"]').setValue('SKU-001')
    await wrapper.find('[data-test="stock-search"]').trigger('click')
    await flushPromises()
    expect(api.fetchInventoryStock).toHaveBeenCalledWith('SKU-001')
    expect(wrapper.find('[data-test="stock-summary"]').text()).toContain('30')
    expect(wrapper.find('[data-test="stock-summary"]').text()).toContain('23')
    expect(wrapper.find('[data-test="stock-summary"]').text()).toContain('90.00')
    expect(wrapper.find('[data-test="stock-order-count"]').text()).toBe('2')
    expect(wrapper.find('[data-test="stock-balances-table"]').text()).toContain('总仓（#1）')
    expect(wrapper.find('[data-test="stock-movements-table"]').text()).toContain('XS001')
    expect(wrapper.find('[data-test="stock-movements-table"]').text()).toContain('期初导入')
    expect(wrapper.find('[data-test="stock-movements-table"]').text()).toContain('销售订单 / XS001')
    expect(wrapper.find('.list-pager').exists()).toBe(true)
  })

  it('仓库切换：汇总、余额与流水按仓库过滤', async () => {
    const wrapper = await mountView()
    await wrapper.find('[data-test="stock-sku-code"]').setValue('SKU-001')
    await wrapper.find('[data-test="stock-search"]').trigger('click')
    await flushPromises()

    await selectStubValue(wrapper, 'stock-warehouse', 2)
    expect(wrapper.find('[data-test="stock-on-hand"]').text()).toBe('20')
    expect(wrapper.find('[data-test="stock-reserved"]').text()).toBe('5')
    expect(wrapper.find('[data-test="stock-available"]').text()).toBe('15')
    expect(wrapper.find('[data-test="stock-cost-value"]').text()).toContain('60.00')
    expect(wrapper.find('[data-test="stock-balances-table"]').text()).toContain('分仓（#2）')
    expect(wrapper.find('[data-test="stock-balances-table"]').text()).not.toContain('总仓')
    expect(wrapper.find('[data-test="stock-movements-table"]').text()).toContain('XS001')
    expect(wrapper.find('[data-test="stock-movements-table"]').text()).not.toContain('期初导入')
  })

  it('历史订单数按所选仓库过滤', async () => {
    api.fetchInventoryStock.mockResolvedValueOnce(
      report({
        sales_order_count: 5,
        sales_order_counts: [
          { warehouse_id: 1, count: 4 },
          { warehouse_id: 2, count: 1 },
        ],
      }),
    )
    const wrapper = await mountView()
    await wrapper.find('[data-test="stock-sku-code"]').setValue('SKU-001')
    await wrapper.find('[data-test="stock-search"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="stock-order-count"]').text()).toBe('5')
    await selectStubValue(wrapper, 'stock-warehouse', 2)
    expect(wrapper.find('[data-test="stock-order-count"]').text()).toBe('1')
  })

  it('余额与流水空态：两行文案 + 有效主操作，空态不渲染分页条', async () => {
    api.fetchInventoryStock.mockResolvedValueOnce(
      report({ balances: [], movements: [] }),
    )
    const wrapper = await mountView()
    await wrapper.find('[data-test="stock-sku-code"]').setValue('SKU-001')
    await wrapper.find('[data-test="stock-search"]').trigger('click')
    await flushPromises()

    const balancesEmpty = wrapper.find('[data-test="stock-balances-empty"]')
    const movementsEmpty = wrapper.find('[data-test="stock-movements-empty"]')
    expect(balancesEmpty.exists()).toBe(true)
    expect(movementsEmpty.exists()).toBe(true)
    expect(balancesEmpty.findAll('p')).toHaveLength(2)
    expect(movementsEmpty.findAll('p')).toHaveLength(2)
    expect(balancesEmpty.find('button').text()).toContain('刷新')
    expect(movementsEmpty.find('button').text()).toContain('刷新')
    expect(wrapper.find('[data-test="stock-balances-table"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="stock-movements-table"]').exists()).toBe(false)
    expect(wrapper.find('.list-pager').exists()).toBe(false)

    await balancesEmpty.find('button').trigger('click')
    await flushPromises()
    expect(api.fetchInventoryStock).toHaveBeenCalledTimes(2)
  })

  it('成本字段隐藏时显示 — 与提示；空规格不请求', async () => {
    api.fetchInventoryStock.mockResolvedValueOnce(
      report({
        cost_value_cent_total: null,
        balances: [
          { warehouse_id: 1, warehouse_name: '总仓', on_hand: 10, reserved: 2, cost_value_cent: null },
        ],
      }),
    )
    const wrapper = await mountView()
    await wrapper.find('[data-test="stock-search"]').trigger('click')
    await flushPromises()
    expect(api.fetchInventoryStock).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="stock-query-error"]').text()).toContain('请输入规格编码')

    await wrapper.find('[data-test="stock-sku-code"]').setValue('SKU-001')
    await wrapper.find('[data-test="stock-search"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="stock-cost-value"]').text()).toBe('—')
    expect(wrapper.find('[data-test="stock-cost-hidden"]').exists()).toBe(true)
  })

  it('403 展示权限提示；轻页头与列表卡骨架', async () => {
    api.fetchInventoryStock.mockRejectedValueOnce(
      new ApiError({ status: 403, code: 'FORBIDDEN', message: '无权', requestId: 'req-403' }),
    )
    const wrapper = await mountView()
    expect(wrapper.find('.page-head--light').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .blockhead').exists()).toBe(true)
    expect(wrapper.find('.el-card.list-card .card-toolbar').exists()).toBe(true)
    await wrapper.find('[data-test="stock-sku-code"]').setValue('SKU-001')
    await wrapper.find('[data-test="stock-search"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="stock-forbidden"]').text()).toContain('cost.view')
  })
})
