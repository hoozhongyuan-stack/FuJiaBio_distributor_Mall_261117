import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { nextTick } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import { createQueryRoute } from '@/test/queryRoute'
import type { DecorationSlot, Material, PageItem, PageRollbackResult } from '@/api/types'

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
  fetchMaterials: vi.fn(),
  fetchMaterialPreview: vi.fn(),
  uploadMaterial: vi.fn(),
  fetchMaterial: vi.fn(),
  updateMaterial: vi.fn(),
  deleteMaterial: vi.fn(),
}))

import {
  changeSlotStatus,
  createPage,
  createSlot,
  deleteMaterial,
  fetchMaterialPreview,
  fetchMaterials,
  fetchPages,
  fetchSlots,
  offlinePage,
  publishPage,
  rollbackPage,
  savePageDraft,
  uploadMaterial,
} from '@/api/endpoints'

const mockedFetchPages = vi.mocked(fetchPages)
const mockedCreatePage = vi.mocked(createPage)
const mockedSavePageDraft = vi.mocked(savePageDraft)
const mockedPublishPage = vi.mocked(publishPage)
const mockedRollbackPage = vi.mocked(rollbackPage)
const mockedOfflinePage = vi.mocked(offlinePage)
const mockedFetchSlots = vi.mocked(fetchSlots)
const mockedChangeSlotStatus = vi.mocked(changeSlotStatus)
const mockedFetchMaterials = vi.mocked(fetchMaterials)
const mockedFetchMaterialPreview = vi.mocked(fetchMaterialPreview)
const mockedCreateSlot = vi.mocked(createSlot)
const mockedUploadMaterial = vi.mocked(uploadMaterial)
const mockedDeleteMaterial = vi.mocked(deleteMaterial)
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

function material(overrides: Partial<Material> = {}): Material {
  return {
    material_id: 3,
    file_id: 77,
    name: '首页Banner',
    kind: 'image',
    group_id: null,
    visibility: 'public',
    mime: 'image/png',
    size_bytes: 2048,
    sha256: 'a'.repeat(64),
    created_by: 1,
    created_at: '2026-12-21T00:00:00Z',
    ...overrides,
  }
}

function paged<T>(items: T[]) {
  return { items, page: { page: 1, page_size: 50, total: items.length } }
}

let routeQuery: Record<string, string> = {}

const TAB_KEYS: Record<string, string> = {
  '微页面': 'pages',
  Banner: 'banners',
  '导航': 'nav-items',
  '弹窗广告': 'popup-ads',
  '素材库': 'materials',
}

function mountView(query: Record<string, string> = {}) {
  const queryRoute = createQueryRoute(query)
  routeQuery = queryRoute.query
  return mount(DecorationView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
      provide: queryRoute.provide,
    },
  })
}

async function switchTab(label: string) {
  const key = TAB_KEYS[label]
  if (!key) throw new Error(`页签不存在：${label}`)
  routeQuery.tab = key
  await nextTick()
  await flushPromises()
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
    mockedFetchMaterials.mockResolvedValue(paged([material()]))
    mockedFetchMaterialPreview.mockResolvedValue('blob:preview-77')
  })

  it('加载并渲染微页面列表', async () => {
    const wrapper = mountView()
    await flushPromises()
    expect(mockedFetchPages).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('member-day')
    expect(wrapper.text()).toContain('会员日')
    expect(wrapper.text()).toContain('共 1 个微页面')
    expect(wrapper.text()).not.toContain('微页面（共')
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
    const rolled: PageRollbackResult = {
      ...page({ status: 'published', latest_version_no: 3, published_version_id: 33 }),
      superseded_draft_version_ids: [],
    }
    mockedRollbackPage.mockResolvedValueOnce(rolled)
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

    await switchTab('Banner')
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

  it('回滚提示：响应包含被归档的遗留草稿版本号', async () => {
    const withDraft = page({
      status: 'published',
      published_version_id: 32,
      latest_version_no: 3,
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
        {
          version_id: 39,
          page_id: 9,
          version_no: 3,
          status: 'draft',
          title: '回滚前草稿',
          remark: '',
          published_at: null,
          created_at: '2026-12-21T00:00:00Z',
          components: [],
        },
      ],
    })
    mockedFetchPages.mockResolvedValueOnce(paged([withDraft]))
    const rolled: PageRollbackResult = {
      ...withDraft,
      latest_version_no: 4,
      published_version_id: 40,
      superseded_draft_version_ids: [39],
      versions: [
        ...withDraft.versions.map((version) =>
          version.version_id === 39 ? { ...version, status: 'archived' as const } : version,
        ),
        {
          version_id: 40,
          page_id: 9,
          version_no: 4,
          status: 'published',
          title: '会员日 v1',
          remark: '',
          published_at: '2026-12-21T00:00:00Z',
          created_at: '2026-12-21T00:00:00Z',
          components: [],
        },
      ],
    }
    mockedRollbackPage.mockResolvedValueOnce(rolled)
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

    expect(mockedMessage.success).toHaveBeenCalledWith(
      '已回滚到 v1 并生成新版本（已归档草稿版本：v3）',
    )
  })

  it('素材库：切换页签并上传公开素材', async () => {
    mockedUploadMaterial.mockResolvedValueOnce(material({ material_id: 4, file_id: 78, name: '新素材' }))
    const wrapper = mountView()
    await flushPromises()

    await switchTab('素材库')
    expect(mockedFetchMaterials).toHaveBeenCalledTimes(1)
    expect(wrapper.text()).toContain('首页Banner')

    const input = wrapper.find('input[type="file"]')
    const file = new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'new-asset.png', {
      type: 'image/png',
    })
    Object.defineProperty(input.element, 'files', { value: [file], configurable: true })
    await input.trigger('change')
    await buttonByText(wrapper, '上传素材').trigger('click')
    await flushPromises()

    expect(mockedUploadMaterial).toHaveBeenCalledTimes(1)
    const [uploaded, name, kind, key] = mockedUploadMaterial.mock.calls[0] ?? []
    expect((uploaded as File).name).toBe('new-asset.png')
    expect((uploaded as File).type).toBe('image/png')
    expect(name).toBe('new-asset')
    expect(kind).toBe('image')
    expect((key ?? '').length).toBeGreaterThan(0)
    expect(wrapper.text()).toContain('新素材')
    expect(mockedMessage.success).toHaveBeenCalledWith('素材已上传')
  })

  it('删除素材 422：展示 details[].field=material_id 引用原因', async () => {
    mockedDeleteMaterial.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', '参数校验失败', {
        details: [{ field: 'material_id', reason: '素材仍被运营位或页面组件引用，请先解除引用后再删除' }],
      }),
    )
    const wrapper = mountView()
    await flushPromises()

    await switchTab('素材库')
    await buttonByText(wrapper, '删除').trigger('click')
    await flushPromises()

    expect(mockedDeleteMaterial).toHaveBeenCalledWith(3)
    expect(wrapper.text()).toContain('material_id：素材仍被运营位或页面组件引用')
    expect(mockedMessage.error).toHaveBeenCalled()
  })

  it('素材选择器：Banner 图片字段按类型筛选素材、缩略预览、选中回填并提交', async () => {
    mockedCreateSlot.mockResolvedValueOnce(slot({ id: 9, title: '新Banner', image_file_id: 77 }))
    const wrapper = mountView()
    await flushPromises()

    await switchTab('Banner')
    await buttonByText(wrapper, '新建Banner').trigger('click')
    await flushPromises()
    await buttonByText(wrapper, '从素材库选择').trigger('click')
    await flushPromises()

    expect(mockedFetchMaterials).toHaveBeenCalledWith({ kind: 'image', page: 1, page_size: 50 })
    expect(mockedFetchMaterialPreview).toHaveBeenCalledWith(77)
    expect(wrapper.text()).toContain('首页Banner')
    const thumb = wrapper.find('img[alt="素材缩略图"]')
    expect(thumb.exists()).toBe(true)
    expect(thumb.attributes('src')).toBe('blob:preview-77')

    await buttonByText(wrapper, '选用').trigger('click')
    await flushPromises()
    const imageInput = wrapper.find('input[placeholder="可留空；从素材库选择或手填公开文件 id"]')
    expect((imageInput.element as HTMLInputElement).value).toBe('77')
    expect(wrapper.find('img[alt="图片预览"]').attributes('src')).toBe('blob:preview-77')

    await wrapper.find('input[placeholder="运营位标题"]').setValue('新Banner')
    await buttonByText(wrapper, '保存').trigger('click')
    await flushPromises()
    expect(mockedCreateSlot).toHaveBeenCalledTimes(1)
    expect(mockedCreateSlot.mock.calls[0]?.[0]).toBe('banners')
    expect(mockedCreateSlot.mock.calls[0]?.[1].image_file_id).toBe(77)
  })

  it('素材选择器：微页面从素材库插入图片组件（无需手抄 file_id）并随保存草稿提交', async () => {
    mockedSavePageDraft.mockResolvedValueOnce(page())
    const wrapper = mountView()
    await flushPromises()

    await buttonByText(wrapper, '编辑/版本').trigger('click')
    await flushPromises()
    await buttonByText(wrapper, '从素材库插入图片组件').trigger('click')
    await flushPromises()
    expect(mockedFetchMaterials).toHaveBeenCalledWith({ kind: 'image', page: 1, page_size: 50 })
    await buttonByText(wrapper, '选用').trigger('click')
    await flushPromises()

    const textarea = wrapper.find('textarea')
    const components = JSON.parse((textarea.element as HTMLTextAreaElement).value) as Array<{
      component_type: string
      sort_no: number
      config: { file_id?: number }
      ref_ids: number[]
    }>
    const image = components.find((item) => item.component_type === 'image')
    expect(image).toBeTruthy()
    expect(image?.config.file_id).toBe(77)
    expect(image?.ref_ids).toEqual([77])

    await buttonByText(wrapper, '保存草稿').trigger('click')
    await flushPromises()
    expect(mockedSavePageDraft).toHaveBeenCalledTimes(1)
    const savedComponents = mockedSavePageDraft.mock.calls[0]?.[1].components ?? []
    expect(savedComponents.some((item) => item.component_type === 'image' && item.config?.file_id === 77)).toBe(true)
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

    await switchTab('Banner')
    await buttonByText(wrapper, '停用').trigger('click')
    await flushPromises()

    expect(mockedFetchSlots).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('当前状态 enabled')
    expect(wrapper.text()).toContain('disabled')
  })

  it('URL ?tab=materials 真实切到素材库内容（不加载微页面）', async () => {
    const wrapper = mountView({ tab: 'materials' })
    await flushPromises()

    expect(mockedFetchMaterials).toHaveBeenCalledTimes(1)
    expect(mockedFetchPages).not.toHaveBeenCalled()
    // P1-5：素材列表已接 el-pagination，卡底由「共 N 个」改为分页器 total（测试环境为英文 locale：Total 1）
    expect(['共 1 条', 'Total 1']).toContain(wrapper.find('.list-pager .el-pagination__total').text())
    expect(wrapper.text()).not.toContain('共 1 个微页面')
  })

  it('URL ?tab=banners 真实切到 Banner 内容', async () => {
    const wrapper = mountView({ tab: 'banners' })
    await flushPromises()

    expect(mockedFetchSlots).toHaveBeenCalledWith('banners', { page: 1, page_size: 50 })
    expect(wrapper.text()).toContain('首页 Banner')
    expect(mockedFetchPages).not.toHaveBeenCalled()
  })

  it('D 片骨架：素材库首屏加载出 8 行 TableSkeleton，卡底不在加载/空态出现', async () => {
    mockedFetchMaterials.mockReturnValueOnce(new Promise(() => {}))
    const wrapper = mountView({ tab: 'materials' })
    await flushPromises()

    const card = wrapper.find('.el-card.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toBe('素材库')
    expect(card.find('.card-toolbar').exists()).toBe(true)
    expect(card.find('.table-skeleton').exists()).toBe(true)
    expect(card.findAll('.table-skeleton__row')).toHaveLength(8)
    expect(card.find('.el-table').exists()).toBe(false)
    expect(card.find('.list-pager').exists()).toBe(false)
  })

  it('D 片素材上传：原生 file 控件视觉隐藏类 + el-button 触发，卡底计数仅在内容态', async () => {
    const wrapper = mountView({ tab: 'materials' })
    await flushPromises()

    const card = wrapper.find('.el-card.list-card')
    const fileInput = card.find('.card-toolbar input[type="file"]')
    expect(fileInput.exists()).toBe(true)
    expect(fileInput.classes()).toContain('material-file-input')
    expect(card.findAll('button').some((item) => item.text() === '选择文件')).toBe(true)
    // P1-5：素材卡底从 pager-note 计数改为 el-pagination（.list-pager 内渲染 total 文案；测试环境英文 locale）
    expect(['共 1 条', 'Total 1']).toContain(card.find('.list-pager .el-pagination__total').text())

    // 空态隐藏卡底（含计数），与 B 片一致
    mockedFetchMaterials.mockResolvedValueOnce(paged([]))
    const emptyWrapper = mountView({ tab: 'materials' })
    await flushPromises()
    const emptyCard = emptyWrapper.find('.el-card.list-card')
    expect(emptyCard.find('.el-empty').exists()).toBe(true)
    expect(emptyCard.find('.list-pager').exists()).toBe(false)
  })

  it('弹窗广告活动预览：打开预览弹窗并加载图片与文案', async () => {
    mockedFetchSlots.mockResolvedValue(
      paged([
        slot({
          id: 8,
          title: '元旦满减活动',
          image_file_id: 77,
          link_type: 'page',
          link_ref: 'member-day',
          status: 'enabled',
        }),
      ]),
    )
    const wrapper = mountView({ tab: 'popup-ads' })
    await flushPromises()
    expect(wrapper.find('[data-test="popup-ad-preview"]').exists()).toBe(true)
    await wrapper.find('[data-test="popup-ad-preview"]').trigger('click')
    await flushPromises()
    expect(mockedFetchMaterialPreview).toHaveBeenCalledWith(77)
    const dialog = wrapper.find('[data-test="popup-preview-dialog"]')
    expect(dialog.exists()).toBe(true)
    expect(dialog.text()).toContain('元旦满减活动')
    expect(dialog.text()).toContain('page / member-day')
    expect(dialog.find('img').attributes('src')).toBe('blob:preview-77')

    const revoke = vi.fn()
    const originalRevoke = URL.revokeObjectURL
    URL.revokeObjectURL = revoke
    try {
      const closeButton = wrapper.findAll('button').find((node) => node.text() === '关闭')
      expect(closeButton).toBeDefined()
      await closeButton!.trigger('click')
      await flushPromises()
      expect(revoke).toHaveBeenCalledWith('blob:preview-77')
    } finally {
      URL.revokeObjectURL = originalRevoke
    }
  })
})
