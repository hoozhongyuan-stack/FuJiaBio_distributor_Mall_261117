import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { AdminCategory, AdminProduct } from '@/api/products'

const api = vi.hoisted(() => ({
  fetchAdminCategories: vi.fn(),
  createAdminCategory: vi.fn(),
  updateAdminCategory: vi.fn(),
  deleteAdminCategory: vi.fn(),
  fetchAdminProducts: vi.fn(),
  fetchAdminProduct: vi.fn(),
  updateAdminProduct: vi.fn(),
  batchProductStatus: vi.fn(),
}))

const endpoints = vi.hoisted(() => ({
  fetchLevels: vi.fn(async () => ({ items: [{ level_id: 1, name: '金牌', discount_bps: 900, sort_no: 1, active: true, customer_count: 0, level_price_count: 0 }] })),
}))

vi.mock('@/api/products', () => api)
vi.mock('@/api/endpoints', () => endpoints)
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn(), info: vi.fn() },
  }
})

import ProductListView from './ProductListView.vue'

function category(overrides: Partial<AdminCategory> = {}): AdminCategory {
  return {
    id: 1,
    category_id: 1,
    name: '饮料',
    parent_id: null,
    icon_key: null,
    icon_url: null,
    sort_no: 1,
    hidden: false,
    product_count: 2,
    ...overrides,
  }
}

function product(overrides: Partial<AdminProduct> = {}): AdminProduct {
  return {
    product_id: 11,
    code: 'P000011',
    name: '矿泉水',
    category_id: 1,
    category_name: '饮料',
    status: 'off',
    detail_html: '<p>详情</p>',
    image_keys: ['/api/v1/files/9'],
    skus: [
      {
        sku_id: 21,
        code: 'SKU-1',
        spec_text: '550ml',
        base_unit: '瓶',
        weight_kg_milli: 550,
        on_sale: true,
        units: [
          {
            sku_unit_id: 31,
            unit_name: '瓶',
            factor_to_base: 1,
            base_price_cent: 1200,
            min_order_qty: 1,
            sellable: true,
            on_sale: true,
            level_prices: [{ level_id: 1, amount_cent: 1000, coupon_allowed: true }],
          },
        ],
      },
    ],
    ...overrides,
  }
}

function mountView() {
  return mount(ProductListView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchAdminCategories.mockResolvedValue({ items: [category()] })
  api.fetchAdminProducts.mockResolvedValue({
    items: [product(), product({ product_id: 12, code: 'P000012', name: '苏打水' })],
    meta: { page: 1, page_size: 20, total: 2 },
  })
  api.fetchAdminProduct.mockResolvedValue(product())
})

describe('ProductListView 商品管理', () => {
  it('展示列表与价格区间，打开详情读取详情接口', async () => {
    const wrapper = mountView()
    await flushPromises()
    expect(api.fetchAdminProducts).toHaveBeenCalledWith(expect.objectContaining({ page: 1, page_size: 20 }))
    const table = wrapper.find('[data-test="product-table"]')
    expect(table.text()).toContain('P000011')
    expect(table.text()).toContain('12.00 元')
    expect(table.text()).toContain('已下架')

    const detailButton = wrapper.findAll('button').find((button) => button.text() === '详情')
    await detailButton?.trigger('click')
    await flushPromises()
    expect(api.fetchAdminProduct).toHaveBeenCalledWith(11)
    expect(wrapper.text()).toContain('商品详情 HTML')
    expect(wrapper.text()).toContain('<p>详情</p>')
  })

  it('批量上架：二次确认列出 old → new，带幂等键提交并展示失败明细', async () => {
    api.batchProductStatus.mockResolvedValue({
      total: 2,
      succeeded: [{ product_id: 11, status: 'on' }],
      failed: [{ product_id: 12, code: 'VALIDATION_FAILED', reason: '非法状态' }],
    })
    const wrapper = mountView()
    await flushPromises()
    const rows = [
      product(),
      product({ product_id: 12, code: 'P000012', name: '苏打水', status: 'draft' }),
    ]
    wrapper.findComponent({ name: 'ElTable' }).vm.$emit('selection-change', rows)
    await flushPromises()
    await wrapper.find('[data-test="product-batch-on"]').trigger('click')
    await flushPromises()
    const list = wrapper.find('[data-test="change-list"]').text()
    expect(list).toContain('P000011 矿泉水')
    expect(list).toContain('已下架')
    expect(list).toContain('已上架')
    expect(list).toContain('P000012 苏打水')

    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.batchProductStatus).toHaveBeenCalledTimes(1)
    const [items, key] = api.batchProductStatus.mock.calls[0] ?? []
    expect(items).toEqual([
      { product_id: 11, status: 'on' },
      { product_id: 12, status: 'on' },
    ])
    expect(key).toContain('product-batch-status')
    expect(wrapper.find('[data-test="batch-result-summary"]').text()).toContain('成功 1 条，失败 1 条')
    const resultTable = wrapper.find('[data-test="batch-result-table"]').text()
    expect(resultTable).toContain('P000011 矿泉水')
    expect(resultTable).toContain('P000012 苏打水')
    expect(resultTable).toContain('成功')
    expect(resultTable).toContain('失败')
    expect(resultTable).toContain('非法状态')
    expect(resultTable).not.toContain('VALIDATION_FAILED')
    expect(ElMessage.success).not.toHaveBeenCalled()
  })

  it('筛选无结果显示清空筛选；加载失败显示主文案 + 技术详情折叠 + 重新加载', async () => {
    const wrapper = mountView()
    await flushPromises()
    api.fetchAdminProducts.mockResolvedValueOnce({
      items: [],
      meta: { page: 1, page_size: 20, total: 0 },
    })
    await wrapper.find('[data-test="product-keyword"]').setValue('不存在')
    await wrapper.find('[data-test="product-search"]').trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('没有符合条件的商品')
    expect(wrapper.text()).toContain('清空筛选')
    await wrapper.find('[data-test="product-empty-reset"]').trigger('click')
    await flushPromises()
    expect(api.fetchAdminProducts).toHaveBeenLastCalledWith(
      expect.objectContaining({ keyword: undefined, page: 1 }),
    )

    const { ApiError } = await import('@/api/http')
    api.fetchAdminProducts.mockRejectedValueOnce(
      new ApiError({
        status: 500,
        code: 'INTERNAL',
        message: '服务器内部错误',
        requestId: 'req-500',
      }),
    )
    api.fetchAdminProducts.mockResolvedValueOnce({
      items: [product()],
      meta: { page: 1, page_size: 20, total: 1 },
    })
    await wrapper.find('[data-test="product-reset"]').trigger('click')
    await flushPromises()
    const state = wrapper.find('[data-test="error-state"]')
    expect(state.exists()).toBe(true)
    expect(state.find('.el-alert').text()).toContain('商品列表加载失败')
    expect(state.find('.el-alert').text()).not.toContain('INTERNAL')
    expect(state.find('[data-test="error-details"]').text()).toContain('INTERNAL')
    expect(state.find('[data-test="error-details"]').text()).toContain('req-500')
    await wrapper.find('[data-test="error-retry"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="product-table"]').exists()).toBe(true)
  })

  it('仅长文本详情变化：确认清单列出差异并正常提交，不被「没有需要保存的变更」拦住', async () => {
    const longOld = `${'甲'.repeat(90)}旧尾`
    const longNew = `${'甲'.repeat(90)}新尾`
    const before = product({ detail_html: longOld })
    api.fetchAdminProduct.mockResolvedValue(before)
    api.updateAdminProduct.mockResolvedValue({ ...before, detail_html: longNew })
    const wrapper = mountView()
    await flushPromises()
    const editButton = wrapper.findAll('button').find((button) => button.text() === '编辑')
    await editButton?.trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="edit-product-detail"]').setValue(longNew)
    await wrapper.find('[data-test="edit-product-submit"]').trigger('click')
    await flushPromises()
    expect(ElMessage.warning).not.toHaveBeenCalledWith('没有需要保存的变更')
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('商品详情')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    const [, payload] = api.updateAdminProduct.mock.calls[0] ?? []
    expect(payload.detail_html).toBe(longNew)
  })

  it('编辑商品：二次确认列出旧值 → 新值，带幂等键提交 PUT', async () => {
    api.updateAdminProduct.mockResolvedValue(product({ name: '矿泉水（新）' }))
    const wrapper = mountView()
    await flushPromises()
    const editButton = wrapper.findAll('button').find((button) => button.text() === '编辑')
    await editButton?.trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="edit-product-name"]').setValue('矿泉水（新）')
    await wrapper.find('[data-test="edit-product-submit"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('商品名称')
    expect(changes).toContain('矿泉水')
    expect(changes).toContain('矿泉水（新）')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.updateAdminProduct).toHaveBeenCalledTimes(1)
    const [id, payload, key] = api.updateAdminProduct.mock.calls[0] ?? []
    expect(id).toBe(11)
    expect(payload.name).toBe('矿泉水（新）')
    expect(payload.skus?.[0]?.units[0]?.base_price_cent).toBe(1200)
    expect(key).toContain('product-update')
    expect(ElMessage.success).toHaveBeenCalledWith('商品「矿泉水（新）」已保存')
  })
})
