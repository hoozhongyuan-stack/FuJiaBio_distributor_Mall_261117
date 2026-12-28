import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage, ElMessageBox } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { BulkPricePreview, CustomerPriceOverview } from '@/api/types'

import CustomerPricePanel from './CustomerPricePanel.vue'

const api = vi.hoisted(() => ({
  fetchCustomerPrices: vi.fn(),
  setCustomerPrice: vi.fn(),
  clearCustomerPrice: vi.fn(),
  previewCustomerBulkPrices: vi.fn(),
  applyCustomerBulkPrices: vi.fn(),
}))

const session = vi.hoisted(() => ({ permissions: [] as string[] }))

vi.mock('@/api/endpoints', () => api)
vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
}))
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
    ElMessageBox: { confirm: vi.fn(async () => true) },
  }
})

function overview(): CustomerPriceOverview {
  return {
    items: [
      {
        sku_unit_id: 1,
        sku_code: 'SP001',
        unit_name: '箱',
        amount_cent: 4680,
        price_source: 'level_discount',
        coupon_allowed: true,
        has_customer_price: false,
      },
      {
        sku_unit_id: 2,
        sku_code: 'SP002',
        unit_name: '瓶',
        amount_cent: 900,
        price_source: 'customer',
        coupon_allowed: false,
        has_customer_price: true,
      },
    ],
    customer_prices: [{ sku_unit_id: 2, amount_cent: 900, coupon_allowed: false }],
  }
}

function zeroExclusiveOverview(): CustomerPriceOverview {
  return {
    items: [
      {
        sku_unit_id: 1,
        sku_code: 'SP001',
        unit_name: '箱',
        amount_cent: 4680,
        price_source: 'level_discount',
        coupon_allowed: true,
        has_customer_price: false,
      },
      {
        sku_unit_id: 2,
        sku_code: 'SP002',
        unit_name: '瓶',
        amount_cent: 900,
        price_source: 'level_fixed',
        coupon_allowed: true,
        has_customer_price: false,
      },
    ],
    customer_prices: [],
  }
}

function manyItems(count: number): CustomerPriceOverview {
  return {
    items: Array.from({ length: count }, (_, index) => ({
      sku_unit_id: index + 1,
      sku_code: `SP${String(index + 1).padStart(3, '0')}`,
      unit_name: index % 2 === 0 ? '箱' : '瓶',
      amount_cent: 1000 + index * 100,
      price_source: 'level_discount' as const,
      coupon_allowed: true,
      has_customer_price: false,
    })),
    customer_prices: [],
  }
}

function preview(): BulkPricePreview {
  return {
    customer_id: 11,
    mode: 'discount',
    include_existing: false,
    changed_count: 1,
    skipped_count: 1,
    rows: [
      {
        sku_unit_id: 1,
        sku_code: 'SP001',
        unit_name: '箱',
        original_amount_cent: 5000,
        original_source: 'level_discount',
        new_amount_cent: 4500,
        new_source: 'customer',
        has_customer_price: false,
        skipped: false,
        skip_reason: null,
      },
      {
        sku_unit_id: 2,
        sku_code: 'SP002',
        unit_name: '瓶',
        original_amount_cent: 900,
        original_source: 'customer',
        new_amount_cent: null,
        new_source: null,
        has_customer_price: true,
        skipped: true,
        skip_reason: '已有专属价，默认跳过',
      },
    ],
  }
}

function previewMany(count: number): BulkPricePreview {
  return {
    customer_id: 11,
    mode: 'discount',
    include_existing: false,
    changed_count: count,
    skipped_count: 0,
    rows: Array.from({ length: count }, (_, index) => ({
      sku_unit_id: index + 1,
      sku_code: `SP${String(index + 1).padStart(3, '0')}`,
      unit_name: '箱',
      original_amount_cent: 5000,
      original_source: 'level_discount' as const,
      new_amount_cent: 4500,
      new_source: 'customer' as const,
      has_customer_price: false,
      skipped: false,
      skip_reason: null,
    })),
  }
}

function apiError(status: number, code: string, details: { field: string; reason: string }[] = []) {
  return new ApiError({
    status,
    code,
    message: '请求失败',
    requestId: `req-${status}`,
    details,
  })
}

async function mountPanel() {
  const wrapper = mount(CustomerPricePanel, {
    props: { customerId: 11, customerName: '甲便利店' },
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['price.view', 'price.edit']
  api.fetchCustomerPrices.mockResolvedValue(overview())
  api.setCustomerPrice.mockResolvedValue({
    customer_id: 11,
    sku_unit_id: 1,
    amount_cent: 4250,
    price_source: 'customer',
  })
  api.clearCustomerPrice.mockResolvedValue({ removed: true })
  api.previewCustomerBulkPrices.mockResolvedValue(preview())
  api.applyCustomerBulkPrices.mockResolvedValue({ ...preview(), written_count: 1 })
})

describe('CustomerPricePanel 一客一价页签', () => {
  it('展示当前生效价与来源：无专属价显示「等级价/折扣」与「未设」，有专属价显示「专属价」', async () => {
    const wrapper = await mountPanel()
    expect(api.fetchCustomerPrices).toHaveBeenCalledWith(11)
    const text = wrapper.find('[data-test="customer-price-table"]').text()
    expect(text).toContain('SP001')
    expect(text).toContain('46.80')
    expect(text).toContain('等级价/折扣')
    expect(text).toContain('SP002')
    expect(text).toContain('专属价')
    expect(text).toContain('禁券')
    expect(wrapper.find('[data-test="customer-price-exclusive"]').text()).toContain('9.00')
    expect(wrapper.find('[data-test="customer-price-unset"]').text()).toBe('未设')
    expect(wrapper.find('[data-test="customer-price-overview"]').text()).toContain('已设 1/2 项')
  })

  it('无专属价独立呈现：已设 0/N 概览 + 引导 + 设置第一条专属价', async () => {
    api.fetchCustomerPrices.mockResolvedValue(zeroExclusiveOverview())
    const wrapper = await mountPanel()
    expect(wrapper.find('[data-test="customer-price-overview"]').text()).toContain('已设 0/2 项')
    const guide = wrapper.find('[data-test="customer-price-zero-guide"]')
    expect(guide.text()).toContain('已设 0/2 项')
    expect(guide.text()).toContain('尚未设置专属价')
    await wrapper.find('[data-test="customer-price-first-edit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="customer-price-amount"]').exists()).toBe(true)
  })

  it('空态按规范：主文案 + 辅助文案 + 刷新主操作', async () => {
    api.fetchCustomerPrices.mockResolvedValue({ items: [], customer_prices: [] })
    const wrapper = await mountPanel()
    const empty = wrapper.find('[data-test="customer-price-empty"]')
    expect(empty.exists()).toBe(true)
    expect(empty.text()).toContain('暂无可售规格的生效价')
    expect(empty.find('.el-empty__desc').text()).toContain('配置后可刷新重试')
    expect(empty.find('[data-test="customer-price-empty-refresh"]').exists()).toBe(true)
  })

  it('加载失败保留刷新入口且不暴露内部错误码', async () => {
    api.fetchCustomerPrices.mockRejectedValueOnce(apiError(500, 'INTERNAL_ERROR'))
    const wrapper = await mountPanel()
    expect(wrapper.find('[data-test="customer-price-refresh"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="customer-price-retry"]').exists()).toBe(false)
    const error = wrapper.find('[data-test="customer-price-error"]')
    expect(error.text()).toContain('价格加载失败')
    expect(error.text()).not.toContain('INTERNAL_ERROR')
    expect(error.text()).not.toContain('请求失败')

    api.fetchCustomerPrices.mockResolvedValueOnce(overview())
    await wrapper.find('[data-test="customer-price-refresh"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="customer-price-table"]').exists()).toBe(true)
  })

  it('无 price.view 时不请求接口并提示可操作出口；403 仅保留页头刷新入口', async () => {
    session.permissions = []
    const noView = await mountPanel()
    expect(api.fetchCustomerPrices).not.toHaveBeenCalled()
    const noViewText = noView.find('[data-test="customer-price-no-view"]').text()
    expect(noViewText).toContain('无权查看客户专属价')
    expect(noViewText).not.toContain('price.view')

    session.permissions = ['price.view']
    api.fetchCustomerPrices.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    const forbidden = await mountPanel()
    const text = forbidden.find('[data-test="customer-price-forbidden"]').text()
    expect(text).toContain('暂无权限查看该客户价格')
    expect(text).not.toContain('price.view')
    expect(forbidden.find('[data-test="customer-price-refresh"]').exists()).toBe(true)
    expect(forbidden.find('[data-test="customer-price-retry"]').exists()).toBe(false)
  })

  it('客户端筛选与分页：关键字过滤 + 每页 10 条', async () => {
    api.fetchCustomerPrices.mockResolvedValue(manyItems(12))
    const wrapper = await mountPanel()
    expect(wrapper.find('[data-test="customer-price-pager"]').exists()).toBe(true)
    let table = wrapper.find('[data-test="customer-price-table"]').text()
    expect(table).toContain('SP001')
    expect(table).toContain('SP010')
    expect(table).not.toContain('SP011')

    await wrapper.find('[data-test="customer-price-filter-keyword"]').setValue('SP012')
    await flushPromises()
    table = wrapper.find('[data-test="customer-price-table"]').text()
    expect(table).toContain('SP012')
    expect(table).not.toContain('SP001')

    await wrapper.find('[data-test="customer-price-filter-keyword"]').setValue('不存在')
    await flushPromises()
    expect(wrapper.find('[data-test="customer-price-filter-empty"]').text()).toContain('没有符合条件的规格')
  })

  it('单条改价：金额按元输入、分提交；422 定位字段', async () => {
    const wrapper = await mountPanel()
    await wrapper.findAll('[data-test="customer-price-edit"]')[0]!.trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-price-amount"]').setValue('42.5')
    await wrapper.find('[data-test="customer-price-submit"]').trigger('click')
    await flushPromises()
    expect(api.setCustomerPrice).toHaveBeenCalledWith(11, {
      sku_unit_id: 1,
      amount_cent: 4250,
      coupon_allowed: true,
    })
    expect(ElMessage.success).toHaveBeenCalledWith('专属价已保存')

    api.setCustomerPrice.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', [{ field: 'amount_cent', reason: '金额必须大于零' }]),
    )
    await wrapper.findAll('[data-test="customer-price-edit"]')[0]!.trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-price-amount"]').setValue('40')
    await wrapper.find('[data-test="customer-price-submit"]').trigger('click')
    await flushPromises()
    expect(ElMessage.warning).toHaveBeenCalledWith('请检查表单填写')
  })

  it('清除专属价：二次确认后 DELETE；无专属价行不显示清除按钮', async () => {
    const wrapper = await mountPanel()
    expect(wrapper.findAll('[data-test="customer-price-clear"]')).toHaveLength(1)
    await wrapper.find('[data-test="customer-price-clear"]').trigger('click')
    await flushPromises()
    expect(ElMessageBox.confirm).toHaveBeenCalled()
    expect(api.clearCustomerPrice).toHaveBeenCalledWith(11, 2)
    expect(ElMessage.success).toHaveBeenCalledWith('专属价已清除')
  })

  it('无 price.edit 只读：显著只读提示，可批量预览，不显示改价/清除/应用', async () => {
    session.permissions = ['price.view']
    const wrapper = await mountPanel()
    expect(wrapper.find('[data-test="customer-price-readonly"]').text()).toContain('只读模式')
    expect(wrapper.find('[data-test="customer-price-edit"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="customer-price-clear"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="customer-price-bulk"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="customer-price-bulk-preview"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="customer-price-bulk-apply"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="customer-price-table"]').exists()).toBe(true)

    await wrapper.find('[data-test="customer-price-bulk-value"]').setValue('9')
    await wrapper.find('[data-test="customer-price-bulk-preview"]').trigger('click')
    await flushPromises()
    expect(api.previewCustomerBulkPrices).toHaveBeenCalledWith(11, {
      mode: 'discount',
      value: 900,
      include_existing: false,
    })
    expect(wrapper.find('[data-test="customer-price-preview-table"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="customer-price-bulk-apply"]').exists()).toBe(false)
  })

  it('批量预览 → 批量应用两段式：先校验，再预览，应用前二次确认', async () => {
    const wrapper = await mountPanel()
    await wrapper.find('[data-test="customer-price-bulk-preview"]').trigger('click')
    await flushPromises()
    expect(api.previewCustomerBulkPrices).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="customer-price-bulk-error"]').text()).toContain('请填写')

    await wrapper.find('[data-test="customer-price-bulk-value"]').setValue('9')
    await wrapper.find('[data-test="customer-price-bulk-preview"]').trigger('click')
    await flushPromises()
    expect(api.previewCustomerBulkPrices).toHaveBeenCalledWith(11, {
      mode: 'discount',
      value: 900,
      include_existing: false,
    })
    expect(wrapper.find('[data-test="customer-price-preview-summary"]').text()).toContain('变更')
    const previewTable = wrapper.find('[data-test="customer-price-preview-table"]').text()
    expect(previewTable).toContain('45.00')
    expect(previewTable).toContain('已有专属价，默认跳过')

    await wrapper.find('[data-test="customer-price-bulk-apply"]').trigger('click')
    await flushPromises()
    expect(ElMessageBox.confirm).toHaveBeenCalled()
    expect(api.applyCustomerBulkPrices).toHaveBeenCalledWith(11, {
      mode: 'discount',
      value: 900,
      include_existing: false,
    })
    expect(ElMessage.success).toHaveBeenCalledWith('已应用批量改价，写入 1 条')
    expect(wrapper.find('[data-test="customer-price-bulk-applied"]').text()).toContain('写入 1 条')
  })

  it('批量预览客户端分页：10 条/页，可翻到下一页', async () => {
    api.previewCustomerBulkPrices.mockResolvedValueOnce(previewMany(12))
    const wrapper = await mountPanel()
    await wrapper.find('[data-test="customer-price-bulk-value"]').setValue('9')
    await wrapper.find('[data-test="customer-price-bulk-preview"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="customer-price-preview-pager"]').exists()).toBe(true)
    let table = wrapper.find('[data-test="customer-price-preview-table"]').text()
    expect(table).toContain('SP001')
    expect(table).toContain('SP010')
    expect(table).not.toContain('SP011')

    const next = wrapper.find('[data-test="customer-price-preview-pager"] .btn-next')
    await next.trigger('click')
    await flushPromises()
    table = wrapper.find('[data-test="customer-price-preview-table"]').text()
    expect(table).toContain('SP011')
    expect(table).toContain('SP012')
    expect(table).not.toContain('SP001')
  })

  it('批量预览 422 字段错误展示', async () => {
    api.previewCustomerBulkPrices.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', [{ field: 'value', reason: '折扣折数超出范围' }]),
    )
    const wrapper = await mountPanel()
    await wrapper.find('[data-test="customer-price-bulk-value"]').setValue('9')
    await wrapper.find('[data-test="customer-price-bulk-preview"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="customer-price-bulk-error"]').text()).toContain(
      '折扣折数超出范围',
    )
  })
})
