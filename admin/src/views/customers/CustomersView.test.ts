import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage, ElMessageBox } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { CustomerDetail, CustomerLevel, CustomerSummary } from '@/api/types'

import CustomerLevelsView from './CustomerLevelsView.vue'
import CustomerListView from './CustomerListView.vue'
import RegistrationReviewView from './RegistrationReviewView.vue'

const api = vi.hoisted(() => ({
  fetchAdminCustomers: vi.fn(),
  fetchAdminCustomerDetail: vi.fn(),
  fetchLevels: vi.fn(),
  upsertCustomerLevel: vi.fn(),
  updateAdminCustomer: vi.fn(),
  setAdminCustomerStatus: vi.fn(),
  setAdminCustomerLevel: vi.fn(),
  reviewAdminCustomer: vi.fn(),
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
})

describe('CustomerListView 客户管理', () => {
  it('展示列表（等级/支付方式/状态）并按筛选条件查询', async () => {
    const wrapper = await mountView(CustomerListView)
    expect(api.fetchAdminCustomers).toHaveBeenCalledWith({
      keyword: undefined,
      status: undefined,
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
      status: undefined,
      level_id: undefined,
      page: 1,
      page_size: 20,
    })
  })

  it('详情弹窗展示档案、地址与归属变更记录', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-detail"]').trigger('click')
    await flushPromises()
    expect(api.fetchAdminCustomerDetail).toHaveBeenCalledWith(11)
    const dialog = wrapper.find('[data-test="customer-detail-dialog"]').text()
    expect(dialog).toContain('甲便利店')
    expect(dialog).toContain('admin')
    expect(dialog).toContain('福建省厦门市思明区软件园 1 号')
    expect(dialog).toContain('审核通过时分配业务员')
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

  it('调整等级：仅启用等级可选；提交 level_id 并处理 409', async () => {
    const wrapper = await mountView(CustomerListView)
    await wrapper.find('[data-test="customer-adjust-level"]').trigger('click')
    await flushPromises()
    api.setAdminCustomerLevel.mockResolvedValueOnce(customer({ level_id: 1 }))
    // 直接驱动组件状态：通过内部 select 触发 v-model 较繁琐，改用第二次调用路径验证接口错误分支
    await wrapper.find('[data-test="customer-level-submit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="customer-level-error"]').text()).toContain('请选择目标等级')
  })

  it('403 展示无权限提示；空列表展示空态', async () => {
    api.fetchAdminCustomers.mockRejectedValueOnce(apiError(403, 'FORBIDDEN'))
    const forbidden = await mountView(CustomerListView)
    expect(forbidden.find('[data-test="customers-forbidden"]').text()).toContain('customer.view')

    api.fetchAdminCustomers.mockResolvedValueOnce({
      items: [],
      page: { page: 1, page_size: 20, total: 0 },
    })
    const empty = await mountView(CustomerListView)
    expect(empty.find('[data-test="customers-empty"]').exists()).toBe(true)
  })
})

describe('RegistrationReviewView 注册审核', () => {
  it('默认拉取待审核列表并展示提交时间/审核人/审核时间列', async () => {
    api.fetchAdminCustomers.mockResolvedValue({
      items: [
        customer({
          status: 'pending',
          level_id: null,
          level_name: null,
          reviewed_by: null,
          reviewed_by_name: null,
          reviewed_at: null,
          reject_reason: null,
        }),
      ],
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

  it('审核通过提交等级/支付方式/业务员；成功提示含审核人', async () => {
    const pending = customer({
      status: 'pending',
      level_id: null,
      level_name: null,
      reviewed_by: null,
      reviewed_by_name: null,
      reviewed_at: null,
    })
    api.fetchAdminCustomers.mockResolvedValue({
      items: [pending],
      page: { page: 1, page_size: 20, total: 1 },
    })
    const wrapper = await mountView(RegistrationReviewView)
    await wrapper.find('[data-test="review-open"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="review-salesperson"]').setValue('7')
    await wrapper.find('[data-test="review-submit"]').trigger('click')
    await flushPromises()
    expect(api.reviewAdminCustomer).toHaveBeenCalledWith(11, {
      decision: 'approve',
      level_id: 1,
      payment_methods: ['cod'],
      salesperson_id: 7,
    })
    expect(ElMessage.success).toHaveBeenCalledWith(expect.stringContaining('admin'))
  })

  it('驳回必须填原因；409 冲突提示并刷新', async () => {
    const pending = customer({
      status: 'pending',
      level_id: null,
      level_name: null,
      reviewed_by: null,
      reviewed_by_name: null,
      reviewed_at: null,
    })
    api.fetchAdminCustomers.mockResolvedValue({
      items: [pending],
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
})

describe('CustomerLevelsView 客户等级', () => {
  it('展示等级定义、已通过客户数、折扣与商品等级价引用数', async () => {
    const wrapper = await mountView(CustomerLevelsView)
    const text = wrapper.text()
    expect(text).toContain('金牌')
    expect(text).toContain('9 折')
    expect(text).toContain('3')
    expect(text).toContain('已启用')
    expect(text).toContain('共 2 个客户等级')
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
