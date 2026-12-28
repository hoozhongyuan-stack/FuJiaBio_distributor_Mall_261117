import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { Salesperson } from '@/api/salesmen'

const api = vi.hoisted(() => ({
  fetchSalesmen: vi.fn(),
  fetchSalesman: vi.fn(),
  createSalesman: vi.fn(),
  updateSalesman: vi.fn(),
  setSalesmanStatus: vi.fn(),
}))

vi.mock('@/api/salesmen', () => api)
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn(), info: vi.fn() },
  }
})

import SalesmenView from './SalesmenView.vue'

function salesman(overrides: Partial<Salesperson> = {}): Salesperson {
  return {
    salesperson_id: 1,
    identity_id: 101,
    name: '张三',
    phone: '13700000001',
    region_text: '思明区',
    remark: '老业务员',
    status: 'active',
    identity_status: 'active',
    created_at: '2026-12-20T02:00:00Z',
    updated_at: '2026-12-20T02:00:00Z',
    ...overrides,
  }
}

function mountView() {
  return mount(SalesmenView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchSalesmen.mockResolvedValue({
    items: [salesman(), salesman({ salesperson_id: 2, identity_id: 102, name: '李四', status: 'disabled', identity_status: 'disabled' })],
    meta: { page: 1, page_size: 20, total: 2 },
  })
})

describe('SalesmenView 业务员档案', () => {
  it('停用业务员置灰、指派入口置灰并给出原因；无新增账号/重置密码入口', async () => {
    const wrapper = mountView()
    await flushPromises()
    expect(wrapper.find('[data-test="salesman-table"]').text()).toContain('李四')
    expect(wrapper.find('.row-disabled').exists()).toBe(true)

    const disabledAssign = wrapper.find('[data-test="salesman-assign-2"]')
    expect(disabledAssign.attributes('disabled')).toBeDefined()
    expect(wrapper.find('[data-test="salesman-assign-reason-2"]').text()).toContain('业务员已停用，不可指派新客户')
    expect(wrapper.find('[data-test="salesman-assign-1"]').attributes('disabled')).toBeUndefined()

    const buttonTexts = wrapper.findAll('button').map((button) => button.text())
    expect(buttonTexts.some((text) => text.includes('新增账号'))).toBe(false)
    expect(buttonTexts.some((text) => text.includes('重置密码'))).toBe(false)
    expect(buttonTexts.some((text) => text.includes('新建业务员档案'))).toBe(true)
  })

  it('停用动作二次确认列出 old → new，带幂等键调用状态接口', async () => {
    api.setSalesmanStatus.mockResolvedValue(salesman({ status: 'disabled', identity_status: 'disabled' }))
    const wrapper = mountView()
    await flushPromises()
    await wrapper.find('[data-test="salesman-toggle-1"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('启用中')
    expect(changes).toContain('已停用')
    expect(wrapper.find('[data-test="change-note"]').text()).toContain('既有客户归属与历史单据保持不变')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.setSalesmanStatus).toHaveBeenCalledTimes(1)
    const [id, status, key] = api.setSalesmanStatus.mock.calls[0] ?? []
    expect(id).toBe(1)
    expect(status).toBe('disabled')
    expect(key).toContain('salesman-status')
    expect(ElMessage.success).toHaveBeenCalledWith('业务员已停用')
  })

  it('新建档案二次确认并提交；表单校验空姓名/手机号', async () => {
    api.createSalesman.mockResolvedValue(salesman({ salesperson_id: 3, name: '王五', phone: '13700000003' }))
    const wrapper = mountView()
    await flushPromises()
    await wrapper.find('[data-test="salesman-create"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="salesman-form-submit"]').trigger('click')
    await flushPromises()
    await new Promise((resolve) => setTimeout(resolve, 150))
    await flushPromises()
    expect(api.createSalesman).not.toHaveBeenCalled()
    expect(wrapper.text()).toContain('姓名不能为空')

    await wrapper.find('[data-test="salesman-form-name"]').setValue('王五')
    await wrapper.find('[data-test="salesman-form-phone"]').setValue('13700000003')
    await wrapper.find('[data-test="salesman-form-region"]').setValue('湖里区')
    await wrapper.find('[data-test="salesman-form-submit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('王五')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.createSalesman).toHaveBeenCalledWith(
      expect.objectContaining({ name: '王五', phone: '13700000003', region_text: '湖里区' }),
      expect.stringContaining('salesman-save'),
    )
  })
})
