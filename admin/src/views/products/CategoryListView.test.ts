import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { AdminCategory } from '@/api/products'

const api = vi.hoisted(() => ({
  fetchAdminCategories: vi.fn(),
  createAdminCategory: vi.fn(),
  updateAdminCategory: vi.fn(),
  deleteAdminCategory: vi.fn(),
}))

vi.mock('@/api/products', () => api)
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn(), info: vi.fn() },
  }
})

import CategoryListView from './CategoryListView.vue'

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

function mountView() {
  return mount(CategoryListView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchAdminCategories.mockResolvedValue({
    items: [
      category(),
      category({ id: 2, category_id: 2, name: '水', parent_id: 1, sort_no: 2, product_count: 1 }),
    ],
  })
})

describe('CategoryListView 商品分类', () => {
  it('展示两级树，并新建一级分类（二次确认后提交）', async () => {
    api.createAdminCategory.mockResolvedValue(category({ id: 3, category_id: 3, name: '零食' }))
    const wrapper = mountView()
    await flushPromises()
    const table = wrapper.find('[data-test="category-table"]')
    expect(table.text()).toContain('饮料')
    expect(table.text()).toContain('水')
    expect(wrapper.find('[data-test="category-create"]').exists()).toBe(true)

    await wrapper.find('[data-test="category-create"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="category-form-name"]').setValue('零食')
    await wrapper.find('[data-test="category-form-sort"]').setValue('3')
    await wrapper.find('[data-test="category-form-submit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('零食')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.createAdminCategory).toHaveBeenCalledWith(
      expect.objectContaining({ name: '零食', parent_id: null, sort_no: 3 }),
      expect.stringContaining('category-save'),
    )
    expect(ElMessage.success).toHaveBeenCalledWith('分类已创建')
  })

  it('删除被引用分类时展示 409 当前状态并刷新', async () => {
    api.deleteAdminCategory.mockRejectedValue(
      new ApiError({
        status: 409,
        code: 'STATE_CONFLICT',
        message: '分类仍被引用',
        requestId: 'req-409',
        currentStatus: 'in_use',
        allowedActions: [],
      }),
    )
    const wrapper = mountView()
    await flushPromises()
    const deleteButton = wrapper.findAll('button').find((button) => button.text() === '删除')
    await deleteButton?.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('已删除')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-error"]').text()).toContain('in_use')
    expect(api.fetchAdminCategories).toHaveBeenCalledTimes(2)
  })
})
