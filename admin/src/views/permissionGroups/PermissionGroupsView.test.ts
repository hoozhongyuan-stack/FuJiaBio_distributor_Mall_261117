import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { AdminPermissionGroup, AdminPermissionGroupDetail } from '@/api/settings'

const api = vi.hoisted(() => ({
  fetchPermissionGroups: vi.fn(),
  fetchPermissionGroup: vi.fn(),
  updatePermissionGroupPermissions: vi.fn(),
}))

vi.mock('@/api/settings', () => api)
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn(), info: vi.fn() },
  }
})

import PermissionGroupsView from './PermissionGroupsView.vue'
import { permissionPreview } from './permissionGroups'

// 故意使用非标准编码：证明页面渲染完全来自后端下发，不依赖前端硬编码清单
const CODES = ['omega.custom.code', 'alpha.custom.code', 'beta.custom.code']

function group(overrides: Partial<AdminPermissionGroup> = {}): AdminPermissionGroup {
  return {
    group_id: 5,
    name: '门店运营',
    permissions: ['omega.custom.code'],
    data_scope: {
      warehouse_ids: [1, 2],
      all_warehouses: false,
      salesperson_scope: 'assigned',
      customer_scope: 'own',
      months_limit: 6,
    },
    can_view_cost: true,
    member_count: 3,
    created_at: '2026-12-20T02:00:00Z',
    ...overrides,
  }
}

function mountView() {
  return mount(PermissionGroupsView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true },
    },
  })
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchPermissionGroups.mockResolvedValue({ items: [group()], permission_codes: CODES })
  const detail: AdminPermissionGroupDetail = { ...group(), permission_codes: CODES }
  api.fetchPermissionGroup.mockResolvedValue(detail)
})

describe('PermissionGroupsView 子账号与权限组', () => {
  it('已授权项折叠展示：最多前 3 个，其余收进 +N', () => {
    expect(permissionPreview(['a', 'b', 'c', 'd', 'e'])).toEqual({
      visible: ['a', 'b', 'c'],
      rest: ['d', 'e'],
    })
    expect(permissionPreview(['a'])).toEqual({ visible: ['a'], rest: [] })
  })

  it('授权项由后端 permission_codes 渲染（前端零硬编码）；无新增账号/重置密码按钮', async () => {
    const wrapper = mountView()
    await flushPromises()
    expect(wrapper.find('[data-test="permission-group-table"]').text()).toContain('门店运营')
    expect(wrapper.find('[data-test="permission-group-table"]').text()).toContain('omega.custom.code')
    const buttonTexts = wrapper.findAll('button').map((button) => button.text())
    expect(buttonTexts.some((text) => text.includes('新增账号'))).toBe(false)
    expect(buttonTexts.some((text) => text.includes('重置密码'))).toBe(false)

    await wrapper.find('[data-test="permission-group-config-5"]').trigger('click')
    await flushPromises()
    expect(api.fetchPermissionGroup).toHaveBeenCalledWith(5)
    const list = wrapper.find('[data-test="permission-code-list"]')
    expect(list.exists()).toBe(true)
    for (const code of CODES) expect(list.text()).toContain(code)
    expect(wrapper.findAll('[data-test="permission-code-list"] input[type="checkbox"]')).toHaveLength(CODES.length)
  })

  it('保存授权项：二次确认列出新增/移除，带幂等键提交并提示旧会话失效', async () => {
    api.updatePermissionGroupPermissions.mockResolvedValue({
      group_id: 5,
      permissions: ['omega.custom.code', 'alpha.custom.code'],
      affected_identities: 4,
    })
    const wrapper = mountView()
    await flushPromises()
    await wrapper.find('[data-test="permission-group-config-5"]').trigger('click')
    await flushPromises()
    const inputs = wrapper.findAll('[data-test="permission-code-list"] input[type="checkbox"]')
    // CODES 顺序：omega(已选)、alpha(未选)、beta(未选)
    await inputs[1]!.setValue(true)
    await wrapper.find('[data-test="permission-save"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('新增授权项')
    expect(changes).toContain('alpha.custom.code')
    expect(wrapper.find('[data-test="change-note"]').text()).toContain('组内成员旧会话已失效')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.updatePermissionGroupPermissions).toHaveBeenCalledTimes(1)
    const [groupId, permissions, key] = api.updatePermissionGroupPermissions.mock.calls[0] ?? []
    expect(groupId).toBe(5)
    expect(permissions).toEqual(['omega.custom.code', 'alpha.custom.code'])
    expect(key).toContain('permission-group-update')
    expect(ElMessage.success).toHaveBeenCalledWith(
      expect.stringContaining('组内成员旧会话已失效'),
    )
  })
})
