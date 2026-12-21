import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { DecorationSlot, PageItem } from '@/api/types'

import DecorationView from './DecorationView.vue'

vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
  }
})

vi.mock('@/api/endpoints', () => ({
  fetchPages: vi.fn(),
  createPage: vi.fn(),
  fetchPage: vi.fn(),
  savePageDraft: vi.fn(),
  publishPage: vi.fn(),
  rollbackPage: vi.fn(),
  offlinePage: vi.fn(),
  fetchSlots: vi.fn(),
  createSlot: vi.fn(),
  updateSlot: vi.fn(),
  changeSlotStatus: vi.fn(),
}))

import {
  changeSlotStatus,
  createPage,
  fetchPages,
  fetchSlots,
  offlinePage,
  publishPage,
  rollbackPage,
  savePageDraft,
} from '@/api/endpoints'

const mockedFetchPages = vi.mocked(fetchPages)
const mockedCreatePage = vi.mocked(createPage)
const mockedSavePageDraft = vi.mocked(savePageDraft)
const mockedPublishPage = vi.mocked(publishPage)
const mockedRollbackPage = vi.mocked(rollbackPage)
const mockedOfflinePage = vi.mocked(offlinePage)
const mockedFetchSlots = vi.mocked(fetchSlots)
const mockedChangeSlotStatus = vi.mocked(changeSlotStatus)
const mockedMessage = vi.mocked(ElMessage, true)

function apiError(
  status: number,
  code: string,
  message: string,
  extra: { currentStatus?: string; allowedActions?: string[]; details?: { field: string; reason: string }[] } = {},
): ApiError {
  return new ApiError({
    status,
    code,
    message,
    requestId: `req-${status}`,
    currentStatus: extra.currentStatus,
    allowedActions: extra.allowedActions,
    details: extra.details,
  })
}

function page(overrides: Partial<PageItem> = {}): PageItem {
  return {
    page_id: 9,
    slug: 'member-day',
    title: '会员日',
    status: 'draft',
    latest_version_no: 1,
    published_version_id: null,
    created_at: '2026-12-21T00:00:00Z',
    updated_at: '2026-12-21T00:00:00Z',
    versions: [
      {
        version_id: 31,
        page_id: 9,
        version_no: 1,
        status: 'draft',
        title: '会员日',
        remark: '',
        published_at: null,
        created_at: '2026-12-21T00:00:00Z',
        components: [
          {
            component_id: 101,
            component_type: 'notice',
            sort_no: 1,
            title: '公告',
            config: {},
            ref_ids: [],
          },
        ],
      },
    ],
    ...overrides,
  }
}

function slot(overrides: Partial<DecorationSlot> = {}): DecorationSlot {
  return {
    id: 5,
    title: '首页 Banner',
    image_file_id: null,
    link_type: 'none',
    link_ref: '',
    sort_no: 1,
    status: 'disabled',
    start_at: null,
    end_at: null,
    created_at: '2026-12-21T00:00:00Z',
    updated_at: '2026-12-21T00:00:00Z',
    ...overrides,
  }
}

function paged<T>(items: T[]) {
  return { items, page: { page: 1, page_size: 50, total: items.length } }
}

function mountView() {
  return mount(DecorationView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
}

function buttonByText(wrapper: ReturnType<typeof mountView>, text: string) {
  const button = wrapper.findAll('button').find((item) => item.text().includes(text))
  if (!button) throw new Error(`找不到按钮：${text}`)
  return button
}

describe('DecorationView 营销装修页面（mount，M5-01）', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockedFetchPages.mockResolvedValue(paged([page()]))
    mockedFetchSlots.mockResolvedValue(paged([slot()]))
  })

  it('加载并渲染微页面列表', async () => {
    const wrapper = mountView()
    await flushPromises()
    expect(mockedFetchPages).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('member-day')
    expect(wrapper.text()).toContain('会员日')
    expect(wrapper.text()).toContain('微页面（共 1 个）')
  })

  it('403 无权限：展示无权限提示并停止操作', async () => {
    mockedFetchPages.mockRejectedValueOnce(apiError(403, 'FORBIDDEN', '无权限'))
    const wrapper = mountView()
    await flushPromises()
    expect(wrapper.text()).toContain('无权限访问装修配置')
    expect(mockedMessage.error).toHaveBeenCalled()
    expect(wrapper.text()).not.toContain('member-day')
  })

  it('新建微页面保存草稿：提交组件 JSON 并刷新列表', async () => {
    const created = page({ page_id: 10, slug: 'new-page', title: '新页面' })
    mockedCreatePage.mockResolvedValueOnce(created)
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '新建微页面').trigger('click')
    await wrapper
      .find('input[placeholder="小写字母/数字/连字符，例如 member-day"]')
      .setValue('new-page')
    await wrapper.find('input[placeholder="页面标题"]').setValue('新页面')
    await buttonByText(wrapper, '保存草稿').trigger('click')
    await flushPromises()

    expect(mockedCreatePage).toHaveBeenCalledTimes(1)
    const payload = mockedCreatePage.mock.calls[0]?.[0]
    expect(payload?.slug).toBe('new-page')
    expect(payload?.title).toBe('新页面')
    expect(payload?.components).toEqual([
      { component_type: 'notice', sort_no: 1, title: '公告', config: {}, ref_ids: [] },
    ])
    expect(wrapper.text()).toContain('new-page')
    expect(mockedMessage.success).toHaveBeenCalledWith('草稿已保存')
  })

  it('编辑微页面保存草稿：调用 PUT 并更新标题', async () => {
    const updated = page({ title: '会员日 2.0' })
    mockedSavePageDraft.mockResolvedValueOnce(updated)
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '编辑/版本').trigger('click')
    await flushPromises()
    const titleInput = wrapper.find('input[placeholder="页面标题"]')
    await titleInput.setValue('会员日 2.0')
    await buttonByText(wrapper, '保存草稿').trigger('click')
    await flushPromises()

    expect(mockedSavePageDraft).toHaveBeenCalledTimes(1)
    expect(mockedSavePageDraft.mock.calls[0]?.[0]).toBe(9)
    expect(mockedSavePageDraft.mock.calls[0]?.[1].title).toBe('会员日 2.0')
    expect(wrapper.text()).toContain('会员日 2.0')
  })

  it('发布成功：带幂等键调用并更新页面状态', async () => {
    const published = page({ status: 'published', published_version_id: 31 })
    mockedPublishPage.mockResolvedValueOnce(published)
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '发布').trigger('click')
    await flushPromises()

    expect(mockedPublishPage).toHaveBeenCalledTimes(1)
    const [pageId, key] = mockedPublishPage.mock.calls[0] ?? []
    expect(pageId).toBe(9)
    expect(typeof key).toBe('string')
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(wrapper.text()).toContain('已发布')
    expect(mockedMessage.success).toHaveBeenCalledWith('已发布')
  })

  it('发布 409：按顶层 current_status/allowed_actions 提示并刷新页面', async () => {
    mockedPublishPage.mockRejectedValueOnce(
      apiError(409, 'STATE_CONFLICT', '状态冲突', {
        currentStatus: 'published',
        allowedActions: ['offline'],
      }),
    )
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '发布').trigger('click')
    await flushPromises()

    expect(mockedFetchPages).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('当前状态 published')
    expect(wrapper.text()).toContain('offline')
    expect(mockedMessage.error).toHaveBeenCalled()
  })

  it('下线：调用 offline 并显示已下线', async () => {
    mockedFetchPages.mockResolvedValueOnce(
      paged([page({ status: 'published', published_version_id: 31 })]),
    )
    mockedOfflinePage.mockResolvedValueOnce(page({ status: 'offline' }))
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '下线').trigger('click')
    await flushPromises()

    expect(mockedOfflinePage).toHaveBeenCalledWith(9)
    expect(wrapper.text()).toContain('已下线')
  })

  it('回滚历史版本：带幂等键调用 rollback', async () => {
    const withHistory = page({
      status: 'published',
      published_version_id: 32,
      latest_version_no: 2,
      versions: [
        {
          version_id: 32,
          page_id: 9,
          version_no: 2,
          status: 'published',
          title: '会员日 v2',
          remark: '',
          published_at: '2026-12-21T00:00:00Z',
          created_at: '2026-12-21T00:00:00Z',
          components: [],
        },
        {
          version_id: 31,
          page_id: 9,
          version_no: 1,
          status: 'archived',
          title: '会员日 v1',
          remark: '',
          published_at: '2026-12-20T00:00:00Z',
          created_at: '2026-12-20T00:00:00Z',
          components: [],
        },
      ],
    })
    mockedFetchPages.mockResolvedValueOnce(paged([withHistory]))
    mockedRollbackPage.mockResolvedValueOnce(
      page({ status: 'published', latest_version_no: 3, published_version_id: 33 }),
    )
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '编辑/版本').trigger('click')
    await flushPromises()
    const rollback = wrapper
      .findAll('button')
      .find((item) => item.text().includes('回滚到此版本') && item.attributes('disabled') === undefined)
    if (!rollback) throw new Error('找不到可用的回滚按钮')
    await rollback.trigger('click')
    await flushPromises()

    expect(mockedRollbackPage).toHaveBeenCalledTimes(1)
    const [pageId, versionId, key] = mockedRollbackPage.mock.calls[0] ?? []
    expect(pageId).toBe(9)
    expect(versionId).toBe(31)
    expect(typeof key).toBe('string')
    expect(mockedMessage.success).toHaveBeenCalled()
  })

  it('切换 Banner 标签并上线运营位', async () => {
    mockedChangeSlotStatus.mockResolvedValueOnce(slot({ status: 'enabled' }))
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, 'Banner').trigger('click')
    await flushPromises()
    expect(mockedFetchSlots).toHaveBeenCalledWith('banners', { page: 1, page_size: 50 })
    expect(wrapper.text()).toContain('首页 Banner')

    await buttonByText(wrapper, '上线').trigger('click')
    await flushPromises()
    expect(mockedChangeSlotStatus).toHaveBeenCalledWith('banners', 5, 'enabled')
    expect(wrapper.text()).toContain('已上线')
  })

  it('保存草稿 422：按 details[].field 提示 components[i].xxx 且保留弹窗', async () => {
    mockedSavePageDraft.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', '参数校验失败', {
        details: [{ field: 'components[0].ref_ids', reason: '引用的商品不存在或未上架' }],
      }),
    )
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '编辑/版本').trigger('click')
    await flushPromises()
    await buttonByText(wrapper, '保存草稿').trigger('click')
    await flushPromises()

    expect(mockedSavePageDraft).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('components[0].ref_ids')
    expect(mockedMessage.error).toHaveBeenCalled()
    // 弹窗保持打开（仍能再次点击保存草稿）
    expect(buttonByText(wrapper, '保存草稿')).toBeTruthy()
  })

  it('新建页面 slug 重复 422：提示 details[].field=slug 与原因', async () => {
    mockedCreatePage.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', '参数校验失败', {
        details: [{ field: 'slug', reason: '页面 slug 已存在' }],
      }),
    )
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '新建微页面').trigger('click')
    await wrapper
      .find('input[placeholder="小写字母/数字/连字符，例如 member-day"]')
      .setValue('member-day')
    await wrapper.find('input[placeholder="页面标题"]').setValue('重复页面')
    await buttonByText(wrapper, '保存草稿').trigger('click')
    await flushPromises()

    expect(mockedCreatePage).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('slug：页面 slug 已存在')
    expect(mockedMessage.error).toHaveBeenCalled()
  })

  it('运营位上下线 409：提示当前状态并刷新列表', async () => {
    mockedFetchSlots.mockResolvedValue(paged([slot({ status: 'enabled' })]))
    mockedChangeSlotStatus.mockRejectedValueOnce(
      apiError(409, 'STATE_CONFLICT', '状态冲突', {
        currentStatus: 'enabled',
        allowedActions: ['disabled'],
      }),
    )
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, 'Banner').trigger('click')
    await flushPromises()
    await buttonByText(wrapper, '停用').trigger('click')
    await flushPromises()

    expect(mockedFetchSlots).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('当前状态 enabled')
    expect(wrapper.text()).toContain('disabled')
  })
})
