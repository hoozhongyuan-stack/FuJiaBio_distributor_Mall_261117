import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { AgreementDetail, AgreementListItem, AgreementVersion, AgreementVersionSummary } from '@/api/agreements'

const api = vi.hoisted(() => ({
  fetchAgreements: vi.fn(),
  fetchAgreementDetail: vi.fn(),
  fetchAgreementVersions: vi.fn(),
  fetchAgreementVersion: vi.fn(),
  createAgreementVersion: vi.fn(),
  publishAgreementVersion: vi.fn(),
  offlineAgreementVersion: vi.fn(),
}))

vi.mock('@/api/agreements', () => api)
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn(), info: vi.fn() },
  }
})

import AgreementsView from './AgreementsView.vue'

function summary(overrides: Partial<AgreementVersionSummary> = {}): AgreementVersionSummary {
  return {
    version_id: 1,
    code: 'register',
    version_no: 1,
    title: '注册协议 v1',
    status: 'published',
    published_at: '2026-12-20T02:00:00Z',
    created_at: '2026-12-19T02:00:00Z',
    ...overrides,
  }
}

function version(overrides: Partial<AgreementVersion> = {}): AgreementVersion {
  return {
    ...summary(),
    content_html: '<p>注册协议正文</p>',
    created_by: 1,
    ...overrides,
  }
}

const listItems: AgreementListItem[] = [
  { code: 'register', name: '注册协议', created_at: '2026-12-19T02:00:00Z', current: summary() },
  { code: 'privacy', name: '隐私政策', created_at: '2026-12-19T02:00:00Z', current: null },
]

let detailState: AgreementDetail

function resetDetail(): void {
  detailState = {
    code: 'register',
    name: '注册协议',
    created_at: '2026-12-19T02:00:00Z',
    current: version(),
    versions: [
      summary({ version_id: 2, version_no: 2, title: '注册协议 v2', status: 'draft', published_at: null }),
      summary(),
    ],
  }
}

function mountView() {
  return mount(AgreementsView, {
    global: { plugins: [ElementPlus], stubs: { teleport: true } },
  })
}

beforeEach(() => {
  vi.clearAllMocks()
  resetDetail()
  api.fetchAgreements.mockImplementation(async () => ({ items: listItems }))
  api.fetchAgreementDetail.mockImplementation(async () => structuredClone(detailState))
  api.fetchAgreementVersion.mockResolvedValue(version())
})

describe('AgreementsView 协议管理', () => {
  it('主档未初始化：不请求详情，展示初始化空态与重新加载', async () => {
    api.fetchAgreements.mockResolvedValueOnce({ items: [] })
    const wrapper = mountView()
    await flushPromises()
    expect(api.fetchAgreementDetail).not.toHaveBeenCalled()
    expect(wrapper.text()).toContain('协议主档尚未初始化')
    expect(wrapper.find('[data-test="agreement-empty-reload"]').exists()).toBe(true)

    api.fetchAgreements.mockResolvedValueOnce({ items: listItems })
    await wrapper.find('[data-test="agreement-empty-reload"]').trigger('click')
    await flushPromises()
    expect(api.fetchAgreementDetail).toHaveBeenCalledWith('register')
    expect(wrapper.find('[data-test="agreement-version-table"]').exists()).toBe(true)
  })

  it('加载协议列表与版本历史，展示当前生效版本与状态', async () => {
    const wrapper = mountView()
    await flushPromises()
    expect(api.fetchAgreements).toHaveBeenCalledTimes(1)
    expect(api.fetchAgreementDetail).toHaveBeenCalledWith('register')
    const table = wrapper.find('[data-test="agreement-version-table"]').text()
    expect(table).toContain('v2')
    expect(table).toContain('草稿')
    expect(table).toContain('已发布')
    expect(wrapper.find('[data-test="agreement-current"]').text()).toContain('v1')
  })

  it('发布草稿：二次确认草稿 → 已发布，提交后状态流转为 published/archived', async () => {
    api.publishAgreementVersion.mockImplementation(async () => {
      detailState = {
        ...detailState,
        current: version({ version_id: 2, version_no: 2, title: '注册协议 v2', status: 'published', published_at: '2026-12-21T02:00:00Z' }),
        versions: [
          summary({ version_id: 2, version_no: 2, title: '注册协议 v2', status: 'published', published_at: '2026-12-21T02:00:00Z' }),
          summary({ status: 'archived' }),
        ],
      }
      return detailState.current
    })
    const wrapper = mountView()
    await flushPromises()
    await wrapper.find('[data-test="agreement-publish-2"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('v2')
    expect(changes).toContain('草稿')
    expect(changes).toContain('已发布')
    expect(wrapper.find('[data-test="change-note"]').text()).toContain('原已发布版本将自动归档')

    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.publishAgreementVersion).toHaveBeenCalledTimes(1)
    const [code, versionNo, key] = api.publishAgreementVersion.mock.calls[0] ?? []
    expect(code).toBe('register')
    expect(versionNo).toBe(2)
    expect(key).toContain('agreement-publish')
    const table = wrapper.find('[data-test="agreement-version-table"]').text()
    expect(table).toContain('已发布')
    expect(table).toContain('已下线')
    expect(ElMessage.success).toHaveBeenCalledWith('注册协议 v2 已发布')
  })

  it('下线已发布版本：二次确认已发布 → 已下线', async () => {
    api.offlineAgreementVersion.mockImplementation(async () => {
      detailState = {
        ...detailState,
        current: null,
        versions: [summary({ status: 'archived' })],
      }
      return version({ status: 'archived' })
    })
    const wrapper = mountView()
    await flushPromises()
    await wrapper.find('[data-test="agreement-offline-1"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('已发布')
    expect(changes).toContain('已下线')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.offlineAgreementVersion).toHaveBeenCalledTimes(1)
    const [code, versionNo, key] = api.offlineAgreementVersion.mock.calls[0] ?? []
    expect(code).toBe('register')
    expect(versionNo).toBe(1)
    expect(key).toContain('agreement-offline')
    expect(wrapper.find('[data-test="agreement-current"]').text()).toContain('无生效版本')
  })

  it('新建草稿：校验标题/正文，二次确认后提交草稿并刷新', async () => {
    api.createAgreementVersion.mockResolvedValue(
      version({ version_id: 3, version_no: 3, title: '注册协议 v3', status: 'draft', published_at: null }),
    )
    const wrapper = mountView()
    await flushPromises()
    await wrapper.find('[data-test="agreement-create"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="agreement-draft-submit"]').trigger('click')
    await flushPromises()
    await new Promise((resolve) => setTimeout(resolve, 150))
    await flushPromises()
    expect(api.createAgreementVersion).not.toHaveBeenCalled()
    expect(wrapper.text()).toContain('协议标题不能为空')

    await wrapper.find('[data-test="agreement-draft-title"]').setValue('注册协议 v3')
    await wrapper.find('[data-test="agreement-draft-content"]').setValue('<p>新正文</p>')
    await wrapper.find('[data-test="agreement-draft-submit"]').trigger('click')
    await flushPromises()
    const changes = wrapper.find('[data-test="change-list"]').text()
    expect(changes).toContain('v3 草稿')
    expect(changes).toContain('注册协议 v3')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.createAgreementVersion).toHaveBeenCalledTimes(1)
    const [code, body, key] = api.createAgreementVersion.mock.calls[0] ?? []
    expect(code).toBe('register')
    expect(body).toEqual({ title: '注册协议 v3', content_html: '<p>新正文</p>' })
    expect(key).toContain('agreement-create')
  })

  it('查看版本正文读取版本详情接口', async () => {
    api.fetchAgreementVersion.mockResolvedValue(version({ version_no: 1, content_html: '<p>已清洗正文</p>' }))
    const wrapper = mountView()
    await flushPromises()
    const viewButton = wrapper.findAll('button').find((button) => button.text() === '查看正文')
    await viewButton?.trigger('click')
    await flushPromises()
    expect(api.fetchAgreementVersion).toHaveBeenCalledWith('register', 2)
    expect(wrapper.find('[data-test="agreement-version-content"]').text()).toContain('已清洗正文')
  })
})
