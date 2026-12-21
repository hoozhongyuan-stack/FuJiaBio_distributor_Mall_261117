import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import type { PageComponent } from '@/api/types'

import {
  appendImageComponent,
  canOfflinePage,
  canPublishPage,
  canRollbackVersion,
  componentsToJson,
  describeApiError,
  editableVersion,
  nextSlotStatus,
  materialSizeText,
  pageStatusLabel,
  parseComponentsJson,
  rollbackSuccessMessage,
  slotStatusLabel,
  versionStatusLabel,
} from './decoration'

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

describe('营销装修页面纯逻辑（M5-01）', () => {
  it('状态标签与未知值回退', () => {
    expect(pageStatusLabel('draft')).toBe('草稿')
    expect(pageStatusLabel('published')).toBe('已发布')
    expect(pageStatusLabel('offline')).toBe('已下线')
    expect(versionStatusLabel('archived')).toBe('已归档')
    expect(slotStatusLabel('enabled')).toBe('已上线')
    expect(pageStatusLabel('mystery')).toBe('mystery')
  })

  it('页面动作判定：草稿可发布、已发布可下线、归档/下线版本可回滚', () => {
    expect(canPublishPage([{ status: 'published' }, { status: 'draft' }])).toBe(true)
    expect(canPublishPage([{ status: 'published' }, { status: 'archived' }])).toBe(false)
    expect(canOfflinePage('published')).toBe(true)
    expect(canOfflinePage('draft')).toBe(false)
    expect(canRollbackVersion('archived')).toBe(true)
    expect(canRollbackVersion('offline')).toBe(true)
    expect(canRollbackVersion('published')).toBe(false)
    expect(canRollbackVersion('draft')).toBe(false)
  })

  it('编辑表单优先回显草稿版本，没有草稿时取最新版本', () => {
    const versions = [
      { version_id: 1, version_no: 1, status: 'archived' },
      { version_id: 2, version_no: 2, status: 'published' },
    ]
    expect(editableVersion(versions)?.version_id).toBe(2)
    const withDraft = [...versions, { version_id: 3, version_no: 3, status: 'draft' }]
    expect(editableVersion(withDraft)?.version_id).toBe(3)
    expect(editableVersion([])).toBeNull()
  })

  it('组件 JSON 序列化与解析往返', () => {
    const components: PageComponent[] = [
      {
        component_id: 11,
        component_type: 'product_grid',
        sort_no: 1,
        title: '热卖',
        config: { columns: 2 },
        ref_ids: [5, 6],
      },
    ]
    const text = componentsToJson(components)
    const parsed = parseComponentsJson(text)
    expect(parsed).toEqual([
      {
        component_type: 'product_grid',
        sort_no: 1,
        title: '热卖',
        config: { columns: 2 },
        ref_ids: [5, 6],
      },
    ])
    expect(parseComponentsJson('[{"component_type":"notice","sort_no":1}]')[0]?.config).toEqual({})
  })

  it('组件 JSON 非法输入给出明确错误', () => {
    expect(() => parseComponentsJson('not-json')).toThrow('组件配置不是合法 JSON')
    expect(() => parseComponentsJson('[]')).toThrow('组件配置必须是非空数组')
    expect(() => parseComponentsJson('[1]')).toThrow('第 1 个组件必须是对象')
    expect(() => parseComponentsJson('[{"sort_no":1}]')).toThrow('缺少 component_type')
    expect(() => parseComponentsJson('[{"component_type":"notice","sort_no":1.5}]')).toThrow(
      'sort_no 必须为整数',
    )
  })

  it('错误翻译：403 无权限 / 409 顶层状态与动作 / 422 字段定位', () => {
    const forbidden = describeApiError(apiError(403, 'FORBIDDEN', '无权限'))
    expect(forbidden.forbidden).toBe(true)
    expect(forbidden.message).toContain('marketing.decorate')

    const conflict = describeApiError(
      apiError(409, 'STATE_CONFLICT', '状态冲突', {
        currentStatus: 'published',
        allowedActions: ['offline'],
      }),
    )
    expect(conflict.conflict).toBe(true)
    expect(conflict.message).toContain('published')
    expect(conflict.message).toContain('offline')

    const invalid = describeApiError(
      apiError(422, 'VALIDATION_FAILED', '参数校验失败', {
        details: [{ field: 'components[0].ref_ids', reason: '商品不存在' }],
      }),
    )
    expect(invalid.fields).toEqual(['components[0].ref_ids'])
    expect(invalid.message).toContain('components[0].ref_ids')
  })

  it('上下线目标状态互为反转', () => {
    expect(nextSlotStatus('enabled')).toBe('disabled')
    expect(nextSlotStatus('disabled')).toBe('enabled')
  })

  it('回滚成功提示显式列出被归档草稿版本', () => {
    const base = {
      page_id: 1,
      slug: 'home',
      title: '首页',
      status: 'published' as const,
      latest_version_no: 4,
      published_version_id: 4,
      created_at: '2026-12-21T00:00:00Z',
      updated_at: '2026-12-21T00:00:00Z',
      versions: [
        {
          version_id: 3,
          page_id: 1,
          version_no: 3,
          status: 'archived' as const,
          title: '草稿',
          remark: '',
          published_at: null,
          created_at: '2026-12-21T00:00:00Z',
          components: [],
        },
        {
          version_id: 4,
          page_id: 1,
          version_no: 4,
          status: 'published' as const,
          title: '历史',
          remark: '',
          published_at: '2026-12-21T00:00:00Z',
          created_at: '2026-12-21T00:00:00Z',
          components: [],
        },
      ],
    }
    expect(rollbackSuccessMessage({ ...base, superseded_draft_version_ids: [3] }, 1)).toBe(
      '已回滚到 v1 并生成新版本（已归档草稿版本：v3）',
    )
    expect(rollbackSuccessMessage({ ...base, superseded_draft_version_ids: [] }, 1)).toBe(
      '已回滚到 v1 并生成新版本',
    )
  })

  it('从素材库插入图片组件：追加组件 JSON 并递增排序', () => {
    const next = appendImageComponent(
      '[{"component_type":"notice","sort_no":2,"title":"公告","config":{},"ref_ids":[]}]',
      { file_id: 77, name: 'Banner图' },
    )
    const list = JSON.parse(next) as Array<Record<string, unknown>>
    expect(list).toHaveLength(2)
    expect(list[1]).toEqual({
      component_type: 'image',
      sort_no: 3,
      title: 'Banner图',
      config: { file_id: 77 },
      ref_ids: [77],
    })
    expect(() => appendImageComponent('not-json', { file_id: 1, name: 'x' })).toThrow(
      '组件配置不是合法 JSON',
    )
  })

  it('素材大小展示', () => {
    expect(materialSizeText(512)).toBe('512 B')
    expect(materialSizeText(2048)).toBe('2.0 KB')
    expect(materialSizeText(2 * 1024 * 1024)).toBe('2.0 MB')
  })
})
