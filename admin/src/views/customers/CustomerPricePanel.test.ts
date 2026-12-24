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
  it('展示当前生效价与来源：无专属价显示「等级价/折扣」，有专属价显示「专属价」', async () => {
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
  })

  it('无 price.view 时不请求接口并提示；403 展示无权限提示', async () => {
    session.permissions = []
    const noView = await mountPanel()
    expect(api.fetchCustomerPrices).not.toHaveBeenCalled()
    expect(noView.find('[data-test="customer-price-no-view"]').text()).toContain('price.view')

    session.permissions = ['price.view']
    api.fetchCustomerPrices.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    const forbidden = await mountPanel()
    expect(forbidden.find('[data-test="customer-price-forbidden"]').text()).toContain('price.view')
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

  it('无 price.edit 只读：隐藏改价/清除/批量应用，仍可预览', async () => {
    session.permissions = ['price.view']
    const wrapper = await mountPanel()
    expect(wrapper.find('[data-test="customer-price-edit"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="customer-price-clear"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="customer-price-bulk-apply"]').exists()).toBe(false)
    expect(wrapper.text()).toContain('仅可查看')

    await wrapper.find('[data-test="customer-price-bulk-value"]').setValue('9')
    await wrapper.find('[data-test="customer-price-bulk-preview"]').trigger('click')
    await flushPromises()
    expect(api.previewCustomerBulkPrices).toHaveBeenCalledWith(11, {
      mode: 'discount',
      value: 900,
      include_existing: false,
    })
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
