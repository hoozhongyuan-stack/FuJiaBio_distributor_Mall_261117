import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage, ElMessageBox } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { CustomerDetail, CustomerLevel, CustomerSummary } from '@/api/types'

import CustomerLevelsView from './CustomerLevelsView.vue'
import CustomerListView from './CustomerListView.vue'
import RegistrationReviewView from './RegistrationReviewView.vue'
import { ACCOUNT_STATUS_FILTERS } from './customers'

const api = vi.hoisted(() => ({
  fetchAdminCustomers: vi.fn(),
  fetchAdminCustomerDetail: vi.fn(),
  fetchLevels: vi.fn(),
  upsertCustomerLevel: vi.fn(),
  updateAdminCustomer: vi.fn(),
  setAdminCustomerStatus: vi.fn(),
  setAdminCustomerLevel: vi.fn(),
  reviewAdminCustomer: vi.fn(),
  fetchSalesFollowUps: vi.fn(),
  transferAdminCustomer: vi.fn(),
  replaceCustomerPaymentMethods: vi.fn(),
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

function apiError(status: number, code: string, details: { field: string; reason: string }[] = []) {
  return new ApiError({
    status,
    code,
    message: '请求失败',
    requestId: `req-${status}`,
    details,
    currentStatus: status === 409 ? 'disabled' : undefined,
    allowedActions: status === 409 ? ['enable'] : [],
  })
}

function level(overrides: Partial<CustomerLevel> = {}): CustomerLevel {
  return {
    level_id: 1,
    name: '金牌',
    discount_bps: 900,
    sort_no: 1,
    active: true,
    customer_count: 2,
    level_price_count: 3,
    ...overrides,
  }
}

function customer(overrides: Partial<CustomerSummary> = {}): CustomerSummary {
  return {
    customer_id: 11,
    identity_code: 'KH00011',
    company_name: '甲便利店',
    store_short_name: '一号店',
    group_name: '甲组',
    contact_name: '张三',
    phone: '13700000001',
    status: 'approved',
    level_id: 1,
    level_name: '金牌',
    salesperson_id: 7,
    payment_methods: ['cod', 'online'],
    reject_reason: null,
    first_approved_at: '2026-12-20T02:00:00Z',
    reviewed_by: 1,
    reviewed_by_name: 'admin',
    reviewed_at: '2026-12-20T02:00:00Z',
    created_at: '2026-12-19T02:00:00Z',
    ...overrides,
  }
}

function detailOf(row: CustomerSummary = customer()): CustomerDetail {
  return {
    ...row,
    addresses: [
      {
        address_id: 1,
        receiver: '张三',
        phone: '13700000001',
        province: '福建省',
        city: '厦门市',
        district: '思明区',
        detail: '软件园 1 号',
        area_id: null,
        is_default: true,
      },
    ],
    ownership_changes: [
      {
        from_salesperson_id: null,
        to_salesperson_id: 7,
        reason: '审核通过时分配业务员',
        created_at: '2026-12-20T02:00:00Z',
      },
    ],
  }
}

async function mountView(component: unknown) {
  const wrapper = mount(component as never, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
  await flushPromises()
  return wrapper
}

/** ElSelect 被 stub 后直接驱动 v-model，避免依赖下拉浮层的开合。 */
async function selectStubValue(wrapper: Awaited<ReturnType<typeof mountView>>, test: string, value: unknown) {
  const select = wrapper.findComponent(`[data-test="${test}"]`) as unknown as {
    vm: { $emit: (event: string, payload: unknown) => void }
  }
  select.vm.$emit('update:modelValue', value)
  await flushPromises()
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['customer.view', 'customer.approve', 'customer.edit']
  api.fetchLevels.mockResolvedValue({ items: [level(), level({ level_id: 2, name: '银牌', discount_bps: 950, active: false })] })
  api.fetchAdminCustomers.mockResolvedValue({
    items: [customer()],
    page: { page: 1, page_size: 20, total: 1 },
  })
  api.fetchAdminCustomerDetail.mockResolvedValue(detailOf())
  api.updateAdminCustomer.mockResolvedValue(customer({ contact_name: '李四' }))
  api.setAdminCustomerStatus.mockResolvedValue(customer({ status: 'disabled' }))
  api.setAdminCustomerLevel.mockResolvedValue(customer({ level_id: 2, level_name: '银牌' }))
  api.reviewAdminCustomer.mockResolvedValue({
    customer_id: 11,
    status: 'approved',
    ownership_changed: false,
    before_status: 'pending',
    reviewed_by: 1,
    reviewed_by_name: 'admin',
    reviewed_at: '2026-12-21T02:00:00Z',
  })
  api.upsertCustomerLevel.mockResolvedValue(level())
  api.fetchSalesFollowUps.mockResolvedValue({
    items: [
      {
        follow_up_id: 1,
        customer_id: 11,
        salesperson_id: 7,
        content: '客户反馈需要追加陈列',
        created_at: '2026-12-21T02:00:00Z',
      },
    ],
  })
  api.transferAdminCustomer.mockResolvedValue({ customer_id: 11, salesperson_id: 9 })
  api.replaceCustomerPaymentMethods.mockResolvedValue({
    affected: 1,
    payment_methods: ['cod', 'online'],
  })
  api.fetchCustomerPrices.mockResolvedValue({ items: [], customer_prices: [] })
  api.setCustomerPrice.mockResolvedValue({
    customer_id: 11,
    sku_unit_id: 1,
    amount_cent: 4250,
    price_source: 'customer',
  })
  api.clearCustomerPrice.mockResolvedValue({ removed: true })
  api.previewCustomerBulkPrices.mockResolvedValue({
    customer_id: 11,
    mode: 'discount',
    include_existing: false,
    changed_count: 0,
    skipped_count: 0,
    rows: [],
  })
  api.applyCustomerBulkPrices.mockResolvedValue({
    customer_id: 11,
    mode: 'discount',
    include_existing: false,
    changed_count: 0,
    skipped_count: 0,
    rows: [],
    written_count: 0,
  })
})

describe('CustomerListView 客户管理', () => {
  it('默认只拉取已通过客户，展示列表并按关键词查询', async () => {
    const wrapper = await mountView(CustomerListView)
    expect(api.fetchAdminCustomers).toHaveBeenCalledWith({
      keyword: undefined,
      status: 'approved',
      level_id: undefined,
      page: 1,
      page_size: 20,
    })
    const text = wrapper.text()
    expect(text).toContain('甲便利店')
    expect(text).toContain('一号店')
    expect(text).toContain('金牌')
    expect(text).toContain('货到付款、在线支付')
    expect(text).toContain('正常')

    await wrapper.find('[data-test="customers-keyword"]').setValue('甲')
    await wrapper.find('[data-test="customers-search"]').trigger('click')
    await flushPromises()
    expect(api.fetchAdminCustomers).toHaveBeenLastCalledWith({
      keyword: '甲',
      status: 'approved',
      level_id: undefined,
      page: 1,
      page_size: 20,
    })
  })

  it('账号状态筛选只给正常/已停用两项，待审核与已驳回不出现在客户管理', () => {
    expect(ACCOUNT_STATUS_FILTERS.map((item) => item.value)).toEqual(['approved', 'disabled'])
    expect(ACCOUNT_STATUS_FILTERS.map((item) => item.label)).toEqual(['正常', '已停用'])
  })

  it('待审核/已驳回行不出现启用与调整等级操作', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [
        customer({ customer_id: 31, status: 'pending', level_id: null, level_name: null }),
        customer({ customer_id: 32, status: 'rejected', level_id: null, level_name: null }),
      ],
      page: { page: 1, page_size: 20, total: 2 },
    })
    const wrapper = await mountView(CustomerListView)
    expect(wrapper.findAll('[data-test="customer-detail"]')).toHaveLength(2)
    expect(wrapper.find('[data-test="customer-toggle"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="customer-adjust-level"]').exists()).toBe(false)
  })

  it('详情越权 404 显示范围提示，不显示「资源不存在」', async () => {
    api.fetchAdminCustomerDetail.mockRejectedValueOnce(apiError(404, 'NOT_FOUND'))
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-detail"]').trigger('click')
    await flushPromises()
    expect(ElMessage.error).toHaveBeenCalledWith('客户不存在或已不在你的范围（可刷新列表确认）')
    expect(wrapper.text()).not.toContain('资源不存在')
  })

  it('表格勾选允许已通过与已停用客户（批量调等级/支付方式可用）', async () => {
    const wrapper = await mountView(CustomerListView)
    const selectionColumn = wrapper
      .findAllComponents({ name: 'ElTableColumn' })
      .find((column) => column.props('type') === 'selection')
    const selectable = selectionColumn?.props('selectable') as
      | ((row: CustomerSummary) => boolean)
      | undefined
    expect(selectable).toBeTypeOf('function')
    expect(selectable?.(customer({ status: 'approved' }))).toBe(true)
    expect(selectable?.(customer({ status: 'disabled' }))).toBe(true)
    expect(selectable?.(customer({ status: 'pending' }))).toBe(false)
  })

  it('详情弹窗展示档案、地址与归属变更记录（#id 保留）', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-detail"]').trigger('click')
    await flushPromises()
    expect(api.fetchAdminCustomerDetail).toHaveBeenCalledWith(11)
    const dialog = wrapper.find('[data-test="customer-detail-dialog"]').text()
    expect(dialog).toContain('甲便利店')
    expect(dialog).toContain('admin')
    expect(dialog).toContain('福建省厦门市思明区软件园 1 号')
    expect(dialog).toContain('审核通过时分配业务员')
    expect(dialog).toContain('#7')
  })

  it('编辑资料提交字段；422 定位到字段', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-edit"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-edit-contact"]').setValue('李四')
    await wrapper.find('[data-test="customer-edit-submit"]').trigger('click')
    await flushPromises()
    expect(api.updateAdminCustomer).toHaveBeenCalledWith(11, {
      company_name: '甲便利店',
      store_short_name: '一号店',
      group_name: '甲组',
      contact_name: '李四',
      phone: '13700000001',
    })
    expect(ElMessage.success).toHaveBeenCalled()

    api.updateAdminCustomer.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', [{ field: 'phone', reason: '手机号必须是数字' }]),
    )
    await wrapper.find('[data-test="customer-edit"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-edit-submit"]').trigger('click')
    await flushPromises()
    expect(ElMessage.warning).toHaveBeenCalled()
  })

  it('启停客户：停用二次确认后调用状态接口；409 刷新列表', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-toggle"]').trigger('click')
    await flushPromises()
    expect(ElMessageBox.confirm).toHaveBeenCalled()
    expect(api.setAdminCustomerStatus).toHaveBeenCalledWith(11, 'disabled')
    expect(ElMessage.success).toHaveBeenCalled()

    api.setAdminCustomerStatus.mockRejectedValueOnce(apiError(409, 'STATE_CONFLICT'))
    await wrapper.find('[data-test="customer-toggle"]').trigger('click')
    await flushPromises()
    expect(ElMessage.warning).toHaveBeenCalled()
    expect(api.fetchAdminCustomers.mock.calls.length).toBeGreaterThanOrEqual(3)
  })

  it('调整等级：必须选择等级后提交；成功与 409 各自断言', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-adjust-level"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-level-submit"]').trigger('click')
    await flushPromises()
    expect(api.setAdminCustomerLevel).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="customer-level-error"]').text()).toContain('请选择目标等级')

    await selectStubValue(wrapper, 'customer-level-select', 2)
    await wrapper.find('[data-test="customer-level-submit"]').trigger('click')
    await flushPromises()
    expect(api.setAdminCustomerLevel).toHaveBeenCalledWith(11, 2)
    expect(ElMessage.success).toHaveBeenCalledWith('客户等级已调整')

    api.setAdminCustomerLevel.mockRejectedValueOnce(apiError(409, 'STATE_CONFLICT'))
    await wrapper.find('[data-test="customer-adjust-level"]').trigger('click')
    await flushPromises()
    await selectStubValue(wrapper, 'customer-level-select', 2)
    await wrapper.find('[data-test="customer-level-submit"]').trigger('click')
    await flushPromises()
    expect(api.setAdminCustomerLevel).toHaveBeenLastCalledWith(11, 2)
    expect(wrapper.find('[data-test="customer-level-error"]').text()).toContain('状态已变为')
  })

  it('专属价列：有 price.view 时显示条数徽标，点击进入客户详情「一客一价」页签', async () => {
    session.permissions = ['customer.view', 'customer.edit', 'price.view']
    api.fetchCustomerPrices.mockResolvedValue({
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
      ],
      customer_prices: [
        { sku_unit_id: 1, amount_cent: 4500, coupon_allowed: true },
        { sku_unit_id: 2, amount_cent: 900, coupon_allowed: false },
      ],
    })
    const wrapper = await mountView(CustomerListView)
    const badge = wrapper.find('[data-test="customer-price-badge"]')
    expect(badge.exists()).toBe(true)
    expect(badge.text()).toBe('2')

    await badge.trigger('click')
    await flushPromises()
    expect(api.fetchAdminCustomerDetail).toHaveBeenCalledWith(11)
    expect(wrapper.find('[data-test="customer-price-panel"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="customer-price-table"]').text()).toContain('等级价/折扣')
    // 列表加载 + 页签打开各读取一次
    expect(api.fetchCustomerPrices).toHaveBeenCalledWith(11)
  })

  it('从专属价徽标进入 prices 后切回客户档案：补拉跟进记录且不因 tab 切换重复请求', async () => {
    session.permissions = ['customer.view', 'customer.edit', 'price.view', 'sales.edit']
    api.fetchCustomerPrices.mockResolvedValue({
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
      ],
      customer_prices: [{ sku_unit_id: 1, amount_cent: 4500, coupon_allowed: true }],
    })
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-price-badge"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="customer-price-panel"]').exists()).toBe(true)
    expect(api.fetchSalesFollowUps).not.toHaveBeenCalled()

    const tabs = wrapper.findAll('.detail-tabs .el-tabs__item')
    await tabs[0]!.trigger('click')
    await flushPromises()
    expect(api.fetchSalesFollowUps).toHaveBeenCalledTimes(1)
    expect(api.fetchSalesFollowUps).toHaveBeenCalledWith({ customer_id: 11, limit: 50 })
    expect(wrapper.find('[data-test="customer-detail-followups"]').text()).toContain(
      '客户反馈需要追加陈列',
    )

    // 来回切换 tab 不重复请求
    await tabs[1]!.trigger('click')
    await flushPromises()
    await tabs[0]!.trigger('click')
    await flushPromises()
    expect(api.fetchSalesFollowUps).toHaveBeenCalledTimes(1)
  })

  it('专属价列：无 price.view 时列不渲染且不请求价格接口', async () => {
    const wrapper = await mountView(CustomerListView)
    expect(api.fetchCustomerPrices).not.toHaveBeenCalled()
    expect(wrapper.find('[data-test="customer-price-badge"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="customer-price-none"]').exists()).toBe(false)
    expect(wrapper.find('[data-test="customers-table"]').text()).not.toContain('专属价')
  })

  it('专属价列 N+1 读取：按客户 id 缓存、并发上限 4、筛选时清缓存', async () => {
    session.permissions = ['customer.view', 'price.view']
    const rows = Array.from({ length: 8 }, (_, index) =>
      customer({ customer_id: 100 + index, company_name: `客户${index + 1}` }),
    )
    api.fetchAdminCustomers.mockResolvedValue({
      items: rows,
      page: { page: 1, page_size: 20, total: 8 },
    })
    let active = 0
    let maxActive = 0
    api.fetchCustomerPrices.mockImplementation(async (id: number) => {
      active += 1
      maxActive = Math.max(maxActive, active)
      await new Promise((resolve) => setTimeout(resolve, 5))
      active -= 1
      return {
        items: [],
        customer_prices:
          id === 100 ? [{ sku_unit_id: 1, amount_cent: 100, coupon_allowed: true }] : [],
      }
    })
    const wrapper = await mountView(CustomerListView)
    await new Promise((resolve) => setTimeout(resolve, 100))
    await flushPromises()
    expect(maxActive).toBeLessThanOrEqual(4)
    expect(api.fetchCustomerPrices).toHaveBeenCalledTimes(8)
    expect(wrapper.find('[data-test="customer-price-badge"]').text()).toBe('1')

    // 同页刷新命中缓存，不重复请求
    await wrapper.find('[data-test="customers-refresh"]').trigger('click')
    await flushPromises()
    expect(api.fetchCustomerPrices).toHaveBeenCalledTimes(8)

    // 筛选/翻页清理缓存后重新读取
    await wrapper.find('[data-test="customers-keyword"]').setValue('客户')
    await wrapper.find('[data-test="customers-search"]').trigger('click')
    await new Promise((resolve) => setTimeout(resolve, 100))
    await flushPromises()
    expect(api.fetchCustomerPrices).toHaveBeenCalledTimes(16)
  })

  it('客户详情切到「一客一价」页签：无 price.view 给出可操作提示且不暴露内部码', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-detail"]').trigger('click')
    await flushPromises()
    const tabs = wrapper.findAll('.detail-tabs .el-tabs__item')
    expect(tabs.map((node) => node.text())).toEqual(['客户档案', '一客一价'])
    await tabs[1]!.trigger('click')
    await flushPromises()
    const text = wrapper.find('[data-test="customer-price-no-view"]').text()
    expect(text).toContain('无权查看客户专属价')
    expect(text).not.toContain('price.view')
  })

  it('403 展示无权限提示；空态隐藏分页器', async () => {
    api.fetchAdminCustomers.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    const forbidden = await mountView(CustomerListView)
    expect(forbidden.find('[data-test="customers-forbidden"]').text()).toContain('customer.view')
    expect(forbidden.find('.list-pager').exists()).toBe(false)

    api.fetchAdminCustomers.mockResolvedValueOnce({
      items: [],
      page: { page: 1, page_size: 20, total: 0 },
    })
    const empty = await mountView(CustomerListView)
    expect(empty.find('[data-test="customers-empty"]').exists()).toBe(true)
    expect(empty.find('.list-pager').exists()).toBe(false)
    expect(empty.text()).not.toContain('共 0 条')
  })

  it('空态主操作按有无筛选在刷新/清空筛选条件之间切换', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [],
      page: { page: 1, page_size: 20, total: 0 },
    })
    const wrapper = await mountView(CustomerListView)
    expect(wrapper.find('[data-test="customers-empty"]').text()).toContain('刷新')

    await wrapper.find('[data-test="customers-keyword"]').setValue('不存在')
    await wrapper.find('[data-test="customers-search"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="customers-empty"]').text()).toContain('清空筛选条件')
  })

  it('加载态：卡内 8 行骨架、无表无卡底分页', async () => {
    api.fetchAdminCustomers.mockReturnValueOnce(new Promise(() => {}))
    const wrapper = await mountView(CustomerListView)
    const card = wrapper.find('.el-card.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toBe('客户列表')
    expect(card.find('.card-toolbar').exists()).toBe(true)
    expect(card.find('.table-skeleton').exists()).toBe(true)
    expect(card.findAll('.table-skeleton__row')).toHaveLength(8)
    expect(card.find('.el-table').exists()).toBe(false)
    expect(card.find('.list-pager').exists()).toBe(false)
  })

  it('内容态：卡底分页器在内容态、无文字计数', async () => {
    const wrapper = await mountView(CustomerListView)
    const pager = wrapper.find('.list-pager')
    expect(pager.exists()).toBe(true)
    expect(pager.find('.el-pagination').exists()).toBe(true)
    expect(pager.find('.pager-note').exists()).toBe(false)
    expect(pager.find('.el-pagination__total').text()).toContain('1')
  })

  it('详情内跟进记录：有 sales.edit 时拉取展示；无权限时给出提示且不请求', async () => {
    session.permissions = ['customer.view', 'customer.edit', 'sales.edit']
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-detail"]').trigger('click')
    await flushPromises()
    expect(api.fetchSalesFollowUps).toHaveBeenCalledWith({ customer_id: 11, limit: 50 })
    const dialog = wrapper.find('[data-test="customer-detail-dialog"]')
    expect(dialog.find('[data-test="customer-detail-followups"]').text()).toContain('客户反馈需要追加陈列')

    api.fetchSalesFollowUps.mockClear()
    session.permissions = ['customer.view', 'customer.edit']
    const noPermission = await mountView(CustomerListView)
    await noPermission.find('[data-test="customer-detail"]').trigger('click')
    await flushPromises()
    expect(api.fetchSalesFollowUps).not.toHaveBeenCalled()
    expect(
      noPermission.find('[data-test="customer-followups-no-permission"]').text(),
    ).toContain('sales.edit')
  })

  it('批量调整等级：逐条调用单客等级接口并汇总结果', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [
        customer(),
        customer({ customer_id: 12, company_name: '乙便利店' }),
      ],
      page: { page: 1, page_size: 20, total: 2 },
    })
    const wrapper = await mountView(CustomerListView)
    const table = wrapper.findComponent({ name: 'ElTable' })
    table.vm.$emit('selection-change', [
      customer(),
      customer({ customer_id: 12, company_name: '乙便利店' }),
    ])
    await flushPromises()
    expect(wrapper.find('[data-test="customers-bulk-bar"]').text()).toContain('已选 2 个客户')

    await wrapper.find('[data-test="customers-batch-level"]').trigger('click')
    await flushPromises()
    await selectStubValue(wrapper, 'customer-level-select', 2)
    await wrapper.find('[data-test="customer-level-submit"]').trigger('click')
    await flushPromises()
    expect(api.setAdminCustomerLevel).toHaveBeenCalledTimes(2)
    expect(api.setAdminCustomerLevel).toHaveBeenNthCalledWith(1, 11, 2)
    expect(api.setAdminCustomerLevel).toHaveBeenNthCalledWith(2, 12, 2)
    expect(ElMessage.success).toHaveBeenCalledWith('已为 2 个客户调整等级')
  })

  it('变更归属：详情单客与批量逐条调用 transfer；非法目标 id 拦截', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-detail"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-detail-transfer"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-transfer-target"]').setValue('')
    await wrapper.find('[data-test="customer-transfer-submit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="customer-transfer-error"]').text()).toContain('正整数')
    expect(api.transferAdminCustomer).not.toHaveBeenCalled()

    await wrapper.find('[data-test="customer-transfer-target"]').setValue('9')
    await wrapper.find('[data-test="customer-transfer-reason"]').setValue('区域调整')
    await wrapper.find('[data-test="customer-transfer-submit"]').trigger('click')
    await flushPromises()
    expect(api.transferAdminCustomer).toHaveBeenCalledWith(11, {
      to_salesperson_id: 9,
      reason: '区域调整',
    })
    expect(ElMessage.success).toHaveBeenCalledWith('已变更 1 个客户归属')

    api.transferAdminCustomer.mockClear()
    const batch = await mountView(CustomerListView)
    batch.findComponent({ name: 'ElTable' }).vm.$emit('selection-change', [
      customer(),
      customer({ customer_id: 12, company_name: '乙便利店' }),
    ])
    await flushPromises()
    await batch.find('[data-test="customers-batch-transfer"]').trigger('click')
    await flushPromises()
    await batch.find('[data-test="customer-transfer-target"]').setValue('9')
    await batch.find('[data-test="customer-transfer-submit"]').trigger('click')
    await flushPromises()
    expect(api.transferAdminCustomer).toHaveBeenCalledTimes(2)
  })

  it('批量变更归属过滤停用客户；批量循环非 ApiError 有提示并刷新列表', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [
        customer(),
        customer({ customer_id: 12, company_name: '乙便利店', status: 'disabled' }),
      ],
      page: { page: 1, page_size: 20, total: 2 },
    })
    const wrapper = await mountView(CustomerListView)
    wrapper.findComponent({ name: 'ElTable' }).vm.$emit('selection-change', [
      customer(),
      customer({ customer_id: 12, company_name: '乙便利店', status: 'disabled' }),
    ])
    await flushPromises()
    await wrapper.find('[data-test="customers-batch-transfer"]').trigger('click')
    await flushPromises()
    expect(ElMessage.warning).toHaveBeenCalledWith(
      '已忽略 1 个停用客户（批量变更归属仅支持已通过客户）',
    )
    await wrapper.find('[data-test="customer-transfer-target"]').setValue('9')
    await wrapper.find('[data-test="customer-transfer-submit"]').trigger('click')
    await flushPromises()
    expect(api.transferAdminCustomer).toHaveBeenCalledTimes(1)
    expect(api.transferAdminCustomer).toHaveBeenCalledWith(11, {
      to_salesperson_id: 9,
      reason: '',
    })

    // 全部停用：不得进入批量归属弹窗。
    const onlyDisabled = await mountView(CustomerListView)
    onlyDisabled.findComponent({ name: 'ElTable' }).vm.$emit('selection-change', [
      customer({ customer_id: 12, company_name: '乙便利店', status: 'disabled' }),
    ])
    await flushPromises()
    await onlyDisabled.find('[data-test="customers-batch-transfer"]').trigger('click')
    await flushPromises()
    expect(onlyDisabled.find('[data-test="customer-transfer-target"]').exists()).toBe(false)

    // 非 ApiError：不能静默半提交，汇总失败并刷新列表。
    api.fetchAdminCustomers.mockClear()
    api.setAdminCustomerLevel
      .mockRejectedValueOnce(new Error('网络中断'))
      .mockResolvedValueOnce(customer({ customer_id: 12, level_id: 2 }))
    const levelWrapper = await mountView(CustomerListView)
    levelWrapper.findComponent({ name: 'ElTable' }).vm.$emit('selection-change', [
      customer(),
      customer({ customer_id: 12, company_name: '乙便利店' }),
    ])
    await flushPromises()
    await levelWrapper.find('[data-test="customers-batch-level"]').trigger('click')
    await flushPromises()
    await selectStubValue(levelWrapper, 'customer-level-select', 2)
    await levelWrapper.find('[data-test="customer-level-submit"]').trigger('click')
    await flushPromises()
    expect(api.setAdminCustomerLevel).toHaveBeenCalledTimes(2)
    expect(ElMessage.warning).toHaveBeenCalledWith(
      expect.stringContaining('网络中断'),
    )
    expect(api.fetchAdminCustomers.mock.calls.length).toBeGreaterThanOrEqual(2)
  })

  it('设置支付方式：详情单客预填当前方式；批量取交集；空勾选拦截', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-detail"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-detail-payment"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="customer-payment-submit"]').trigger('click')
    await flushPromises()
    expect(api.replaceCustomerPaymentMethods).toHaveBeenCalledWith({
      customer_ids: [11],
      payment_methods: ['cod', 'online'],
    })
    expect(ElMessage.success).toHaveBeenCalledWith('已更新 1 个客户支付方式')

    api.replaceCustomerPaymentMethods.mockClear()
    api.fetchAdminCustomers.mockResolvedValue({
      items: [
        customer(),
        customer({
          customer_id: 12,
          company_name: '乙便利店',
          payment_methods: ['cod'],
        }),
      ],
      page: { page: 1, page_size: 20, total: 2 },
    })
    const batch = await mountView(CustomerListView)
    batch.findComponent({ name: 'ElTable' }).vm.$emit('selection-change', [
      customer(),
      customer({ customer_id: 12, company_name: '乙便利店', payment_methods: ['cod'] }),
    ])
    await flushPromises()
    await batch.find('[data-test="customers-batch-payment"]').trigger('click')
    await flushPromises()
    await batch.find('[data-test="customer-payment-submit"]').trigger('click')
    await flushPromises()
    expect(api.replaceCustomerPaymentMethods).toHaveBeenCalledWith({
      customer_ids: [11, 12],
      payment_methods: ['cod'],
    })
  })
})

describe('RegistrationReviewView 注册审核', () => {
  const pending = () =>
    customer({
      status: 'pending',
      level_id: null,
      level_name: null,
      reviewed_by: null,
      reviewed_by_name: null,
      reviewed_at: null,
      reject_reason: null,
    })

  it('默认拉取待审核列表并展示提交时间/审核人/审核时间列', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [pending()],
      page: { page: 1, page_size: 20, total: 1 },
    })
    const wrapper = await mountView(RegistrationReviewView)
    expect(api.fetchAdminCustomers).toHaveBeenCalledWith({
      status: 'pending',
      keyword: undefined,
      page: 1,
      page_size: 20,
    })
    expect(wrapper.text()).toContain('待审核')
    expect(wrapper.find('[data-test="review-open"]').exists()).toBe(true)
  })

  it('审核通过只提交等级/支付方式（不再填业务员 ID）', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [pending()],
      page: { page: 1, page_size: 20, total: 1 },
    })
    const wrapper = await mountView(RegistrationReviewView)
    await wrapper.find('[data-test="review-open"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="review-salesperson"]').exists()).toBe(false)
    await wrapper.find('[data-test="review-submit"]').trigger('click')
    await flushPromises()
    expect(api.reviewAdminCustomer).toHaveBeenCalledWith(11, {
      decision: 'approve',
      level_id: 1,
      payment_methods: ['cod'],
    })
    expect(ElMessage.success).toHaveBeenCalledWith(expect.stringContaining('admin'))
  })

  it('驳回必须填原因；409 冲突提示并刷新', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [pending()],
      page: { page: 1, page_size: 20, total: 1 },
    })
    const wrapper = await mountView(RegistrationReviewView)
    await wrapper.find('[data-test="review-open"]').trigger('click')
    await flushPromises()
    const radios = wrapper.findAll('[data-test="review-decision"] input[type="radio"]')
    await radios[1]!.setValue(true)
    await wrapper.find('[data-test="review-submit"]').trigger('click')
    await flushPromises()
    expect(api.reviewAdminCustomer).not.toHaveBeenCalled()

    await wrapper.find('[data-test="review-reason"]').setValue('资料不完整')
    api.reviewAdminCustomer.mockRejectedValueOnce(apiError(409, 'STATE_CONFLICT'))
    await wrapper.find('[data-test="review-submit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="review-conflict"]').exists()).toBe(true)
  })

  it('加载态：与真实表同构的 10 列骨架，无卡底分页', async () => {
    api.fetchAdminCustomers.mockReturnValueOnce(new Promise(() => {}))
    const wrapper = await mountView(RegistrationReviewView)
    const card = wrapper.find('.el-card.list-card')
    expect(card.find('.blockhead__title').text()).toBe('注册申请')
    expect(card.find('.card-toolbar').exists()).toBe(true)
    expect(card.findAll('.table-skeleton__head .table-skeleton__cell')).toHaveLength(10)
    expect(card.findAll('.table-skeleton__row')).toHaveLength(8)
    expect(card.find('.el-table').exists()).toBe(false)
    expect(card.find('.list-pager').exists()).toBe(false)
  })

  it('内容态有卡底分页；空态隐藏分页且主操作按筛选切换', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [pending()],
      page: { page: 1, page_size: 20, total: 1 },
    })
    const wrapper = await mountView(RegistrationReviewView)
    expect(wrapper.find('.list-pager .el-pagination').exists()).toBe(true)

    api.fetchAdminCustomers.mockResolvedValue({
      items: [],
      page: { page: 1, page_size: 20, total: 0 },
    })
    const empty = await mountView(RegistrationReviewView)
    expect(empty.find('[data-test="reviews-empty"]').text()).toContain('刷新')
    expect(empty.find('.list-pager').exists()).toBe(false)

    await empty.find('[data-test="reviews-keyword"]').setValue('不存在')
    await empty.find('[data-test="reviews-search"]').trigger('click')
    await flushPromises()
    expect(empty.find('[data-test="reviews-empty"]').text()).toContain('清空筛选条件')
  })
})

describe('CustomerLevelsView 客户等级', () => {
  it('展示等级定义与具体计数单元格，卡底为文字计数', async () => {
    const wrapper = await mountView(CustomerLevelsView)
    const firstRowCells = wrapper.findAll('tbody tr')[0]!.findAll('td')
    expect(firstRowCells[1]!.text()).toContain('金牌')
    expect(firstRowCells[2]!.text()).toBe('2')
    expect(firstRowCells[3]!.text()).toContain('9 折')
    expect(firstRowCells[4]!.text()).toContain('3')
    expect(wrapper.find('.list-pager .pager-note').text()).toBe('共 2 个客户等级')
  })

  it('加载态 6 行骨架无卡底；空态无卡底计数', async () => {
    api.fetchLevels.mockReturnValueOnce(new Promise(() => {}))
    const loading = await mountView(CustomerLevelsView)
    const card = loading.find('.el-card.list-card')
    expect(card.find('.blockhead__title').text()).toBe('等级列表')
    expect(card.findAll('.table-skeleton__row')).toHaveLength(6)
    expect(card.find('.list-pager').exists()).toBe(false)

    api.fetchLevels.mockResolvedValueOnce({ items: [] })
    const empty = await mountView(CustomerLevelsView)
    expect(empty.find('[data-test="levels-empty"]').exists()).toBe(true)
    expect(empty.find('.list-pager').exists()).toBe(false)
    expect(empty.text()).not.toContain('共 0')
  })

  it('新增等级提交 payload；422 映射字段错误', async () => {
    const wrapper = await mountView(CustomerLevelsView)
    await wrapper.find('[data-test="level-create"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="level-name"]').setValue('VIP')
    await wrapper.find('[data-test="level-discount"]').setValue('9.5')
    await wrapper.find('[data-test="level-sort"]').setValue('3')
    await wrapper.find('[data-test="level-submit"]').trigger('click')
    await flushPromises()
    expect(api.upsertCustomerLevel).toHaveBeenCalledWith({
      name: 'VIP',
      discount_bps: 950,
      sort_no: 3,
      active: true,
    })

    api.upsertCustomerLevel.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', [{ field: 'name', reason: '等级名称不可重复' }]),
    )
    await wrapper.find('[data-test="level-create"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="level-name"]').setValue('金牌')
    await wrapper.find('[data-test="level-submit"]').trigger('click')
    await flushPromises()
    expect(ElMessage.warning).toHaveBeenCalled()
  })

  it('停用等级二次确认后提交 active=false；403 展示无权限', async () => {
    const wrapper = await mountView(CustomerLevelsView)
    const toggles = wrapper.findAll('[data-test="level-toggle"]')
    await toggles[0]!.trigger('click')
    await flushPromises()
    expect(ElMessageBox.confirm).toHaveBeenCalled()
    expect(api.upsertCustomerLevel).toHaveBeenCalledWith({
      level_id: 1,
      name: '金牌',
      discount_bps: 900,
      sort_no: 1,
      active: false,
    })

    api.fetchLevels.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    const forbidden = await mountView(CustomerLevelsView)
    expect(forbidden.find('[data-test="levels-forbidden"]').text()).toContain('customer.view')
  })
})
